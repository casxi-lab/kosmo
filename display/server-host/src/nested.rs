//! Nested display server device ports and root [`ServerHost`].
//!
//! Implements [`DisplayDevice`], [`InputDevice`], and [`ServerHost`] on top of
//! [`HostWindow`]. Presentation timing is driven from the backend's monotonic
//! clock (`refresh_mhz`) rather than host display vsync, panel power off
//! presents an opaque black frame, and canonical pixel digests are recorded
//! before converting scanout formats to `Xrgb8888` for window presentation.

use std::collections::{BTreeMap, VecDeque};

use kosmo_server::{
    CommitId, DEFAULT_STOP_KEY, DeviceEpoch, DeviceError, DisplayCapabilities, DisplayDevice,
    DisplayEvent, DisplayInfo, DisplayMode, HostPartsMut, InputDevice, InputDeviceInfo, InputEvent,
    MAX_COMMIT_RECTS, MAX_OUTPUTS, MAX_PRESSED, OutputId, OutputInfo, PanelPower, PixelFormatSet,
    Scanout, ScanoutId, ScanoutRect, ServerHost, ServerWaitEnd, SessionTransport, StopPort,
    TransformSet,
};
use kosmo_server_headless::{
    DEFAULT_REFRESH_MHZ, HeadlessInputDevice, HeadlessSessionTransport, HeadlessStopPort,
    HostServerTransport, HostStopPort, PixelDigest,
};
use kosmo_types::{BufferDesc, DamageRect, HidUsage, InputRecord, MonoTime, PixelFormat, convert};

use crate::normalize::HostInputNormalizer;
use crate::window::{
    DEFAULT_WINDOW_TITLE, HostEvent, HostFrame, HostWindow, HostWindowError, WindowId, WindowSpec,
};

/// Default nested output width in pixels.
pub const DEFAULT_WIDTH: u32 = 800;

/// Default nested output height in pixels.
pub const DEFAULT_HEIGHT: u32 = 480;

#[allow(
    clippy::expect_used,
    reason = "1 is a compile-time constant non-zero DeviceEpoch"
)]
const DEFAULT_DEVICE_EPOCH: DeviceEpoch = DeviceEpoch::new(1).expect("1 is non-zero");

/// Controls how [`NestedDisplayDevice`] completes submitted commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NestedCommitTiming {
    /// Schedules completion on the backend monotonic clock at each output's
    /// `refresh_mhz` frame period, emitting `Vblank`, `Completed`, and
    /// optional `Released` when [`NestedDisplayDevice::tick_timers`] reaches
    /// the due timestamp.
    TimerDriven,
    /// Leaves commits in flight until [`NestedDisplayDevice::complete_commit`]
    /// is invoked explicitly.
    Deferred,
    /// Completes commits immediately during [`DisplayDevice::commit`], stamped
    /// with the current backend clock.
    Immediate,
}

/// Configuration for one output exposed by [`NestedDisplayDevice`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NestedOutputConfig {
    /// Output identifier and mode/format/transform metadata.
    pub info: OutputInfo,
    /// Integer nearest-neighbor scale factor for the preview window (`>= 1`).
    pub scale: u32,
    /// Preview window title (must include the preview disclaimer).
    pub title: String,
}

impl NestedOutputConfig {
    /// Creates an output configuration with `Xrgb8888` and all four v0 pixel
    /// formats, `TransformSet::IDENTITY`, `DEFAULT_REFRESH_MHZ`, and
    /// [`DEFAULT_WINDOW_TITLE`].
    pub fn new(id: OutputId, width: u32, height: u32, scale: u32) -> Self {
        Self {
            info: OutputInfo {
                id,
                mode: DisplayMode {
                    width,
                    height,
                    refresh_mhz: DEFAULT_REFRESH_MHZ,
                },
                formats: PixelFormatSet::ALL,
                transforms: TransformSet::IDENTITY,
            },
            scale,
            title: DEFAULT_WINDOW_TITLE.to_string(),
        }
    }

    /// Builder helper setting the output refresh rate in millihertz.
    pub const fn with_refresh_mhz(mut self, refresh_mhz: u32) -> Self {
        self.info.mode.refresh_mhz = refresh_mhz;
        self
    }

    /// Builder helper setting the advertised pixel format set.
    pub const fn with_formats(mut self, formats: PixelFormatSet) -> Self {
        self.info.formats = formats;
        self
    }

    /// Builder helper setting the preview window title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
}

/// Configuration for constructing a [`NestedDisplayDevice`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NestedDisplayConfig {
    /// Initial device epoch (`>= 1`).
    pub epoch: DeviceEpoch,
    /// Advertised display capabilities.
    pub capabilities: DisplayCapabilities,
    /// Outputs to expose (`1..=MAX_OUTPUTS`).
    pub outputs: Vec<NestedOutputConfig>,
    /// Commit completion timing strategy.
    pub commit_timing: NestedCommitTiming,
}

impl Default for NestedDisplayConfig {
    fn default() -> Self {
        Self::new(DEFAULT_WIDTH, DEFAULT_HEIGHT, 1)
    }
}

impl NestedDisplayConfig {
    /// Single-output full-capability configuration (`vblank`, `released`,
    /// `max_scanouts = 2`, `panel_power`, `TimerDriven`).
    pub fn new(width: u32, height: u32, scale: u32) -> Self {
        Self {
            epoch: DEFAULT_DEVICE_EPOCH,
            capabilities: DisplayCapabilities {
                vblank: true,
                released: true,
                max_scanouts: 2,
                panel_power: true,
            },
            outputs: vec![NestedOutputConfig::new(OutputId(0), width, height, scale)],
            commit_timing: NestedCommitTiming::TimerDriven,
        }
    }

    /// Builder helper setting the commit timing strategy.
    pub const fn with_commit_timing(mut self, commit_timing: NestedCommitTiming) -> Self {
        self.commit_timing = commit_timing;
        self
    }

    /// Builder helper setting the initial device epoch.
    pub const fn with_epoch(mut self, epoch: DeviceEpoch) -> Self {
        self.epoch = epoch;
        self
    }

    /// Builder helper setting the supported formats on output 0.
    pub fn with_formats(mut self, formats: PixelFormatSet) -> Self {
        if let Some(out) = self.outputs.first_mut() {
            out.info.formats = formats;
        }
        self
    }

    /// Builder helper setting the refresh rate on output 0.
    pub fn with_refresh_mhz(mut self, refresh_mhz: u32) -> Self {
        if let Some(out) = self.outputs.first_mut() {
            out.info.mode.refresh_mhz = refresh_mhz;
        }
        self
    }

    /// Builder helper setting capabilities.
    pub const fn with_capabilities(mut self, capabilities: DisplayCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }
}

#[derive(Clone, Debug)]
struct ScanoutBuffer {
    info: Scanout,
    pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct InFlightCommit {
    commit_id: CommitId,
    scanout_id: ScanoutId,
    due_at: Option<MonoTime>,
}

#[derive(Clone, Debug)]
struct OutputSlot {
    info: OutputInfo,
    window_id: WindowId,
    power: PanelPower,
    next_vblank: Option<MonoTime>,
    xrgb_scratch: Vec<u8>,
}

/// Nested [`DisplayDevice`] backed by a [`HostWindow`].
#[derive(Debug)]
pub struct NestedDisplayDevice<W: HostWindow> {
    window: W,
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    commit_timing: NestedCommitTiming,
    clock_now: MonoTime,
    held: bool,
    outputs: Vec<OutputSlot>,
    scanouts: BTreeMap<ScanoutId, ScanoutBuffer>,
    in_flight: BTreeMap<OutputId, InFlightCommit>,
    committed_scanouts: BTreeMap<OutputId, ScanoutId>,
    committed_digests: BTreeMap<OutputId, PixelDigest>,
    events: VecDeque<DisplayEvent>,
    commit_history: Vec<(OutputId, ScanoutId, Vec<ScanoutRect>, CommitId)>,
    next_scanout_id: u64,
    next_commit_id: u64,
}

impl<W: HostWindow> NestedDisplayDevice<W> {
    /// Opens one preview window per configured output and builds a
    /// [`NestedDisplayDevice`].
    pub fn new(config: NestedDisplayConfig, mut window: W) -> Result<Self, HostWindowError> {
        if config.outputs.is_empty() || config.outputs.len() > MAX_OUTPUTS {
            return Err(HostWindowError::InvalidSpec);
        }
        if config.capabilities.max_scanouts == 0 {
            return Err(HostWindowError::InvalidSpec);
        }

        let mut outputs = Vec::with_capacity(config.outputs.len());
        for (idx, out_cfg) in config.outputs.iter().enumerate() {
            let mode = out_cfg.info.mode;
            if mode.width == 0 || mode.height == 0 || mode.refresh_mhz == 0 {
                close_opened(&mut window, &outputs);
                return Err(HostWindowError::InvalidSpec);
            }
            if out_cfg.info.formats.is_empty()
                || !out_cfg
                    .info
                    .transforms
                    .contains(kosmo_server::Transform::Identity)
            {
                close_opened(&mut window, &outputs);
                return Err(HostWindowError::InvalidSpec);
            }
            if config.outputs[..idx]
                .iter()
                .any(|prev| prev.info.id == out_cfg.info.id)
            {
                close_opened(&mut window, &outputs);
                return Err(HostWindowError::InvalidSpec);
            }
            let spec = match WindowSpec::new(
                mode.width,
                mode.height,
                out_cfg.scale,
                out_cfg.title.clone(),
            ) {
                Ok(spec) => spec,
                Err(err) => {
                    close_opened(&mut window, &outputs);
                    return Err(err);
                }
            };
            let scratch_len = mode
                .width
                .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
                .and_then(|stride| {
                    BufferDesc::new(mode.width, mode.height, stride, PixelFormat::Xrgb8888).ok()
                })
                .and_then(|desc| usize::try_from(desc.byte_len()).ok());
            let Some(scratch_len) = scratch_len else {
                close_opened(&mut window, &outputs);
                return Err(HostWindowError::InvalidSpec);
            };
            let window_id = match window.open(spec) {
                Ok(id) => id,
                Err(err) => {
                    close_opened(&mut window, &outputs);
                    return Err(err);
                }
            };
            let next_vblank = if config.commit_timing == NestedCommitTiming::TimerDriven {
                mode.frame_period_ns().map(MonoTime::from_nanos)
            } else {
                None
            };
            outputs.push(OutputSlot {
                info: out_cfg.info,
                window_id,
                power: PanelPower::On,
                next_vblank,
                xrgb_scratch: vec![0; scratch_len],
            });
        }

        Ok(Self {
            window,
            epoch: config.epoch,
            capabilities: config.capabilities,
            commit_timing: config.commit_timing,
            clock_now: MonoTime::ZERO,
            held: true,
            outputs,
            scanouts: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            committed_scanouts: BTreeMap::new(),
            committed_digests: BTreeMap::new(),
            events: VecDeque::new(),
            commit_history: Vec::new(),
            next_scanout_id: 1,
            next_commit_id: 1,
        })
    }

    /// Read-only access to the underlying [`HostWindow`].
    pub const fn window(&self) -> &W {
        &self.window
    }

    /// Mutable access to the underlying [`HostWindow`].
    pub const fn window_mut(&mut self) -> &mut W {
        &mut self.window
    }

    /// Returns the [`WindowId`] backing `output`, if present.
    pub fn window_id(&self, output: OutputId) -> Option<WindowId> {
        self.outputs
            .iter()
            .find(|slot| slot.info.id == output)
            .map(|slot| slot.window_id)
    }

    /// Drains pending [`HostEvent`]s from the underlying [`HostWindow`].
    pub fn drain_window_events(&mut self, out: &mut Vec<HostEvent>) -> usize {
        self.window.take_events(out)
    }

    /// Closes every preview window owned by this device.
    pub fn close_windows(&mut self) -> Result<(), HostWindowError> {
        let mut first_err = None;
        for slot in &self.outputs {
            if let Err(err) = self.window.close(slot.window_id)
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Dynamically opens a new preview window for `out_cfg`, appends it to the
    /// advertised output list (up to [`MAX_OUTPUTS`]), advances the device
    /// epoch, and queues [`DisplayEvent::EpochChanged`].
    pub fn add_output(&mut self, out_cfg: NestedOutputConfig) -> Result<WindowId, HostWindowError> {
        if self.outputs.len() >= MAX_OUTPUTS {
            return Err(HostWindowError::InvalidSpec);
        }
        let mode = out_cfg.info.mode;
        if mode.width == 0 || mode.height == 0 || mode.refresh_mhz == 0 {
            return Err(HostWindowError::InvalidSpec);
        }
        if out_cfg.info.formats.is_empty()
            || !out_cfg
                .info
                .transforms
                .contains(kosmo_server::Transform::Identity)
        {
            return Err(HostWindowError::InvalidSpec);
        }
        if self
            .outputs
            .iter()
            .any(|slot| slot.info.id == out_cfg.info.id)
        {
            return Err(HostWindowError::InvalidSpec);
        }
        let spec = WindowSpec::new(mode.width, mode.height, out_cfg.scale, out_cfg.title)?;
        let scratch_len = mode
            .width
            .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
            .and_then(|stride| {
                BufferDesc::new(mode.width, mode.height, stride, PixelFormat::Xrgb8888).ok()
            })
            .and_then(|desc| usize::try_from(desc.byte_len()).ok())
            .ok_or(HostWindowError::InvalidSpec)?;
        let window_id = self.window.open(spec)?;
        let next_vblank = if self.commit_timing == NestedCommitTiming::TimerDriven {
            mode.frame_period_ns()
                .map(|p| self.clock_now.saturating_add_nanos(p))
        } else {
            None
        };
        self.outputs.push(OutputSlot {
            info: out_cfg.info,
            window_id,
            power: PanelPower::On,
            next_vblank,
            xrgb_scratch: vec![0; scratch_len],
        });
        let next_ep = DeviceEpoch::new(self.epoch.get().checked_add(1).unwrap_or(1))
            .unwrap_or(DEFAULT_DEVICE_EPOCH);
        self.trigger_epoch_changed(next_ep);
        Ok(window_id)
    }

    /// Dynamically closes the preview window backing `output` (preserving at
    /// least one surviving window), removes it from the advertised output list,
    /// advances the device epoch, and queues [`DisplayEvent::EpochChanged`].
    pub fn remove_output(&mut self, output: OutputId) -> Result<(), HostWindowError> {
        if self.outputs.len() <= 1 {
            return Err(HostWindowError::InvalidSpec);
        }
        let Some(pos) = self.outputs.iter().position(|slot| slot.info.id == output) else {
            return Err(HostWindowError::InvalidSpec);
        };
        let window_id = self.outputs[pos].window_id;
        self.window.close(window_id)?;
        self.outputs.remove(pos);
        self.in_flight.remove(&output);
        self.committed_scanouts.remove(&output);
        self.committed_digests.remove(&output);
        self.scanouts.retain(|_, buf| buf.info.output != output);
        let next_ep = DeviceEpoch::new(self.epoch.get().checked_add(1).unwrap_or(1))
            .unwrap_or(DEFAULT_DEVICE_EPOCH);
        self.trigger_epoch_changed(next_ep);
        Ok(())
    }

    /// Updates the current backend clock reading without firing timers.
    pub const fn set_clock(&mut self, now: MonoTime) {
        self.clock_now = now;
    }

    /// Advances the backend clock to `now` and fires due timer-driven `Vblank`
    /// and `Completed` events (plus optional `Released`).
    pub fn tick_timers(&mut self, now: MonoTime) {
        if now > self.clock_now {
            self.clock_now = now;
        }
        if self.commit_timing != NestedCommitTiming::TimerDriven || !self.held {
            return;
        }
        let clock = self.clock_now;
        for idx in 0..self.outputs.len() {
            let Some((output_id, period_ns, next_vblank)) = self.outputs.get(idx).map(|slot| {
                (
                    slot.info.id,
                    slot.info.mode.frame_period_ns(),
                    slot.next_vblank,
                )
            }) else {
                continue;
            };
            let Some(period_ns) = period_ns else {
                continue;
            };

            let mut fired_vblank_time = None;
            if let Some(due) = next_vblank
                && due <= clock
            {
                let delta = clock.as_nanos().saturating_sub(due.as_nanos());
                let steps = delta / period_ns;
                let last_ns = due
                    .as_nanos()
                    .saturating_add(steps.saturating_mul(period_ns));
                let next_ns = last_ns.saturating_add(period_ns);
                fired_vblank_time = Some(MonoTime::from_nanos(last_ns));
                if let Some(slot) = self.outputs.get_mut(idx) {
                    slot.next_vblank = Some(MonoTime::from_nanos(next_ns));
                }
            }

            let in_flight_due = self
                .in_flight
                .get(&output_id)
                .copied()
                .filter(|entry| entry.due_at.is_some_and(|due| due <= clock));

            if let Some(entry) = in_flight_due {
                self.in_flight.remove(&output_id);
                let completed_time = entry.due_at.unwrap_or(clock);
                let prev = self.committed_scanouts.insert(output_id, entry.scanout_id);
                self.events
                    .push_back(DisplayEvent::completed(entry.commit_id, completed_time));
                if self.capabilities.released
                    && let Some(prev_id) = prev
                    && prev_id != entry.scanout_id
                {
                    self.events.push_back(DisplayEvent::released(prev_id));
                }
            }

            if let Some(vblank_time) = fired_vblank_time
                && self.capabilities.vblank
            {
                self.events
                    .push_back(DisplayEvent::vblank(output_id, vblank_time));
            }
        }
    }

    /// Earliest upcoming timer deadline (in-flight commit completion or
    /// next vblank) across all outputs, if timer-driven.
    pub fn next_timer_deadline(&self) -> Option<MonoTime> {
        if self.commit_timing != NestedCommitTiming::TimerDriven || !self.held {
            return None;
        }
        let mut earliest: Option<MonoTime> = None;
        for entry in self.in_flight.values() {
            if let Some(due) = entry.due_at {
                earliest = Some(earliest.map_or(due, |cur| cur.min(due)));
            }
        }
        if self.capabilities.vblank {
            for slot in &self.outputs {
                if let Some(due) = slot.next_vblank {
                    earliest = Some(earliest.map_or(due, |cur| cur.min(due)));
                }
            }
        }
        earliest
    }

    /// Explicitly completes the in-flight commit on `output` (optionally
    /// matching `expected_commit`), emitting `Completed` and optional
    /// `Released`.
    pub fn complete_commit(
        &mut self,
        output: OutputId,
        expected_commit: Option<CommitId>,
    ) -> Option<CommitId> {
        let entry = self.in_flight.get(&output).copied()?;
        if let Some(expected) = expected_commit
            && entry.commit_id != expected
        {
            return None;
        }
        self.in_flight.remove(&output);
        let prev = self.committed_scanouts.insert(output, entry.scanout_id);
        self.events
            .push_back(DisplayEvent::completed(entry.commit_id, self.clock_now));
        if self.capabilities.released
            && let Some(prev_id) = prev
            && prev_id != entry.scanout_id
        {
            self.events.push_back(DisplayEvent::released(prev_id));
        }
        Some(entry.commit_id)
    }

    /// Toggles whether [`DisplayDevice::set_power`] is supported.
    pub const fn set_panel_power_supported(&mut self, supported: bool) {
        self.capabilities.panel_power = supported;
    }

    /// Simulates scanout ownership loss (`DisplayEvent::HolderLost`).
    pub fn trigger_holder_lost(&mut self) {
        self.held = false;
        self.in_flight.clear();
        self.events.push_back(DisplayEvent::holder_lost());
    }

    /// Simulates a display service epoch transition (`DisplayEvent::EpochChanged`).
    pub fn trigger_epoch_changed(&mut self, new_epoch: DeviceEpoch) {
        self.epoch = new_epoch;
        self.held = true;
        self.in_flight.clear();
        self.committed_scanouts.clear();
        self.committed_digests.clear();
        self.events.clear();
        self.events
            .push_back(DisplayEvent::epoch_changed(new_epoch));
    }

    /// Canonical [`PixelDigest`] recorded before format conversion on the most
    /// recent commit for `output`.
    pub fn committed_digest(&self, output: OutputId) -> Option<PixelDigest> {
        self.committed_digests.get(&output).copied()
    }

    /// Raw committed scanout metadata and pixels for `output` in the active epoch.
    pub fn committed_scanout(&self, output: OutputId) -> Option<(Scanout, &[u8])> {
        let id = self.committed_scanouts.get(&output)?;
        let buf = self.scanouts.get(id)?;
        if buf.info.epoch != self.epoch {
            return None;
        }
        Some((buf.info, &buf.pixels))
    }

    /// Currently active [`PanelPower`] state for `output`.
    pub fn power_state(&self, output: OutputId) -> Option<PanelPower> {
        self.outputs
            .iter()
            .find(|slot| slot.info.id == output)
            .map(|slot| slot.power)
    }

    /// Current device epoch.
    pub const fn epoch(&self) -> DeviceEpoch {
        self.epoch
    }

    /// Whether the server currently holds display ownership.
    pub const fn is_held(&self) -> bool {
        self.held
    }

    /// Number of scanouts currently allocated on `output` in the active epoch.
    pub fn allocated_scanout_count(&self, output: OutputId) -> usize {
        self.scanouts
            .values()
            .filter(|s| s.info.output == output && s.info.epoch == self.epoch)
            .count()
    }

    /// Currently in-flight [`CommitId`] on `output`, if any.
    pub fn in_flight_commit(&self, output: OutputId) -> Option<CommitId> {
        self.in_flight.get(&output).map(|entry| entry.commit_id)
    }

    /// History of accepted commits `(output, scanout, damage, commit_id)`.
    pub fn commit_history(&self) -> &[(OutputId, ScanoutId, Vec<ScanoutRect>, CommitId)] {
        &self.commit_history
    }

    /// Whether any [`DisplayEvent`] is queued for [`DisplayDevice::take_events`].
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }

    fn output_index(&self, id: OutputId) -> Option<usize> {
        self.outputs.iter().position(|slot| slot.info.id == id)
    }

    fn present_black(&mut self, output_idx: usize) -> Result<(), DeviceError> {
        let Some(slot) = self.outputs.get_mut(output_idx) else {
            return Err(DeviceError::InvalidArgument);
        };
        let width = slot.info.mode.width;
        let height = slot.info.mode.height;
        let stride = width
            .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
            .ok_or(DeviceError::InvalidArgument)?;
        for px in slot.xrgb_scratch.as_chunks_mut::<4>().0 {
            *px = [0x00, 0x00, 0x00, 0xFF];
        }
        let full = [ScanoutRect::new(0, 0, width, height)];
        self.window
            .present(
                slot.window_id,
                HostFrame {
                    width,
                    height,
                    stride,
                    pixels: &slot.xrgb_scratch,
                    damage: &full,
                },
            )
            .map_err(|_| DeviceError::Failed)
    }

    fn present_scanout(
        &mut self,
        output_idx: usize,
        scanout_id: ScanoutId,
        damage: &[ScanoutRect],
        power: PanelPower,
    ) -> Result<PixelDigest, DeviceError> {
        let scanout = self
            .scanouts
            .get(&scanout_id)
            .ok_or(DeviceError::StaleHandle)?;
        let src_desc = BufferDesc::new(
            scanout.info.width,
            scanout.info.height,
            scanout.info.stride,
            scanout.info.format,
        )
        .map_err(|_| DeviceError::InvalidArgument)?;
        let digest =
            PixelDigest::of(src_desc, &scanout.pixels).ok_or(DeviceError::InvalidArgument)?;

        let Some(slot) = self.outputs.get_mut(output_idx) else {
            return Err(DeviceError::InvalidArgument);
        };
        let width = slot.info.mode.width;
        let height = slot.info.mode.height;
        let dst_stride = width
            .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
            .ok_or(DeviceError::InvalidArgument)?;

        if power == PanelPower::Off {
            for px in slot.xrgb_scratch.as_chunks_mut::<4>().0 {
                *px = [0x00, 0x00, 0x00, 0xFF];
            }
            let full = [ScanoutRect::new(0, 0, width, height)];
            self.window
                .present(
                    slot.window_id,
                    HostFrame {
                        width,
                        height,
                        stride: dst_stride,
                        pixels: &slot.xrgb_scratch,
                        damage: &full,
                    },
                )
                .map_err(|_| DeviceError::Failed)?;
            return Ok(digest);
        }

        let dst_desc = BufferDesc::new(width, height, dst_stride, PixelFormat::Xrgb8888)
            .map_err(|_| DeviceError::InvalidArgument)?;
        let full_rect = DamageRect::new(0, 0, width, height).ok_or(DeviceError::InvalidArgument)?;
        convert(
            src_desc,
            &scanout.pixels,
            full_rect,
            dst_desc,
            &mut slot.xrgb_scratch,
            0,
            0,
        )
        .map_err(|_| DeviceError::Failed)?;

        self.window
            .present(
                slot.window_id,
                HostFrame {
                    width,
                    height,
                    stride: dst_stride,
                    pixels: &slot.xrgb_scratch,
                    damage,
                },
            )
            .map_err(|_| DeviceError::Failed)?;
        Ok(digest)
    }
}

fn close_opened<W: HostWindow>(window: &mut W, opened: &[OutputSlot]) {
    for slot in opened {
        let _ = window.close(slot.window_id);
    }
}

impl<W: HostWindow> DisplayDevice for NestedDisplayDevice<W> {
    fn info(&self) -> DisplayInfo {
        DisplayInfo {
            epoch: self.epoch,
            capabilities: self.capabilities,
            outputs: self.outputs.iter().map(|slot| slot.info).collect(),
        }
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        if !self.held {
            return Err(DeviceError::NotHolder);
        }
        let idx = self
            .output_index(output)
            .ok_or(DeviceError::InvalidArgument)?;
        let out = self.outputs[idx].info;
        if !out.formats.contains(format) {
            return Err(DeviceError::Unsupported);
        }
        if self.allocated_scanout_count(output) >= self.capabilities.max_scanouts as usize {
            return Err(DeviceError::Exhausted);
        }
        let bpp = format.bytes_per_pixel();
        let stride = out
            .mode
            .width
            .checked_mul(bpp)
            .ok_or(DeviceError::InvalidArgument)?;
        let byte_len = stride
            .checked_mul(out.mode.height)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(DeviceError::InvalidArgument)?;
        let id = ScanoutId(self.next_scanout_id);
        self.next_scanout_id = self.next_scanout_id.saturating_add(1);
        let info = Scanout {
            id,
            output,
            epoch: self.epoch,
            width: out.mode.width,
            height: out.mode.height,
            stride,
            format,
        };
        self.scanouts.insert(
            id,
            ScanoutBuffer {
                info,
                pixels: vec![0; byte_len],
            },
        );
        Ok(info)
    }

    fn write_scanout(
        &mut self,
        scanout: ScanoutId,
        rect: ScanoutRect,
        src: &[u8],
        src_stride: u32,
    ) -> Result<(), DeviceError> {
        if !self.held {
            return Err(DeviceError::NotHolder);
        }
        let slot = self
            .scanouts
            .get_mut(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if slot.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        if !rect.fits_in(slot.info.width, slot.info.height) {
            return Err(DeviceError::InvalidArgument);
        }
        let bpp = slot.info.format.bytes_per_pixel();
        let row_bytes = rect
            .width
            .checked_mul(bpp)
            .ok_or(DeviceError::InvalidArgument)?;
        if src_stride < row_bytes {
            return Err(DeviceError::InvalidArgument);
        }
        let required_src = (rect.height - 1)
            .checked_mul(src_stride)
            .and_then(|v| v.checked_add(row_bytes))
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(DeviceError::InvalidArgument)?;
        if src.len() < required_src {
            return Err(DeviceError::InvalidArgument);
        }

        let row_len = usize::try_from(row_bytes).map_err(|_| DeviceError::InvalidArgument)?;
        let src_stride_us =
            usize::try_from(src_stride).map_err(|_| DeviceError::InvalidArgument)?;
        let dst_stride_us =
            usize::try_from(slot.info.stride).map_err(|_| DeviceError::InvalidArgument)?;
        let x_bytes = rect
            .x
            .checked_mul(bpp)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(DeviceError::InvalidArgument)?;

        for row in 0..rect.height {
            let src_start = usize::try_from(row)
                .ok()
                .and_then(|r| r.checked_mul(src_stride_us))
                .ok_or(DeviceError::InvalidArgument)?;
            let src_end = src_start
                .checked_add(row_len)
                .ok_or(DeviceError::InvalidArgument)?;
            let dst_y = rect
                .y
                .checked_add(row)
                .and_then(|y| usize::try_from(y).ok())
                .ok_or(DeviceError::InvalidArgument)?;
            let dst_start = dst_y
                .checked_mul(dst_stride_us)
                .and_then(|off| off.checked_add(x_bytes))
                .ok_or(DeviceError::InvalidArgument)?;
            let dst_end = dst_start
                .checked_add(row_len)
                .ok_or(DeviceError::InvalidArgument)?;

            let src_slice = src
                .get(src_start..src_end)
                .ok_or(DeviceError::InvalidArgument)?;
            let dst_slice = slot
                .pixels
                .get_mut(dst_start..dst_end)
                .ok_or(DeviceError::InvalidArgument)?;
            dst_slice.copy_from_slice(src_slice);
        }
        Ok(())
    }

    fn commit(
        &mut self,
        output: OutputId,
        scanout: ScanoutId,
        damage: &[ScanoutRect],
    ) -> Result<CommitId, DeviceError> {
        let output_idx = self
            .output_index(output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !self.held {
            return Err(DeviceError::NotHolder);
        }
        let slot = self
            .scanouts
            .get(&scanout)
            .ok_or(DeviceError::StaleHandle)?;
        if slot.info.epoch != self.epoch {
            return Err(DeviceError::StaleHandle);
        }
        if slot.info.output != output {
            return Err(DeviceError::InvalidArgument);
        }
        if damage.len() > MAX_COMMIT_RECTS {
            return Err(DeviceError::InvalidArgument);
        }
        let mode = self.outputs[output_idx].info.mode;
        for rect in damage {
            if !rect.fits_in(mode.width, mode.height) {
                return Err(DeviceError::InvalidArgument);
            }
        }
        if self.in_flight.contains_key(&output) {
            return Err(DeviceError::Busy);
        }

        let power = self.outputs[output_idx].power;
        let digest = self.present_scanout(output_idx, scanout, damage, power)?;
        self.committed_digests.insert(output, digest);

        let commit_id = CommitId(self.next_commit_id);
        self.next_commit_id = self.next_commit_id.saturating_add(1);
        self.commit_history
            .push((output, scanout, damage.to_vec(), commit_id));

        match self.commit_timing {
            NestedCommitTiming::Immediate => {
                let prev = self.committed_scanouts.insert(output, scanout);
                self.events
                    .push_back(DisplayEvent::completed(commit_id, self.clock_now));
                if self.capabilities.released
                    && let Some(prev_id) = prev
                    && prev_id != scanout
                {
                    self.events.push_back(DisplayEvent::released(prev_id));
                }
            }
            NestedCommitTiming::Deferred => {
                self.in_flight.insert(
                    output,
                    InFlightCommit {
                        commit_id,
                        scanout_id: scanout,
                        due_at: None,
                    },
                );
            }
            NestedCommitTiming::TimerDriven => {
                let due_at = mode
                    .frame_period_ns()
                    .map(|period| self.clock_now.saturating_add_nanos(period));
                self.in_flight.insert(
                    output,
                    InFlightCommit {
                        commit_id,
                        scanout_id: scanout,
                        due_at,
                    },
                );
            }
        }
        Ok(commit_id)
    }

    fn set_power(&mut self, output: OutputId, power: PanelPower) -> Result<(), DeviceError> {
        if !self.capabilities.panel_power {
            return Err(DeviceError::Unsupported);
        }
        let idx = self
            .output_index(output)
            .ok_or(DeviceError::InvalidArgument)?;
        match power {
            PanelPower::Off => {
                self.present_black(idx)?;
            }
            PanelPower::On | PanelPower::Standby => {
                let latest_scanout = self
                    .in_flight
                    .get(&output)
                    .map(|entry| entry.scanout_id)
                    .or_else(|| self.committed_scanouts.get(&output).copied());
                if let Some(scanout_id) = latest_scanout
                    && self
                        .scanouts
                        .get(&scanout_id)
                        .is_some_and(|s| s.info.epoch == self.epoch)
                {
                    let mode = self.outputs[idx].info.mode;
                    let full = [ScanoutRect::new(0, 0, mode.width, mode.height)];
                    let _ = self.present_scanout(idx, scanout_id, &full, power)?;
                }
            }
        }
        self.outputs[idx].power = power;
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<DisplayEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }
}

/// Nested keyboard [`InputDevice`] fed by [`HostInputNormalizer`].
#[derive(Clone, Debug)]
pub struct NestedInputDevice {
    info: InputDeviceInfo,
    normalizer: HostInputNormalizer,
    records: VecDeque<InputRecord>,
    events: VecDeque<InputEvent>,
    removed: bool,
    pressed_override: Option<Vec<HidUsage>>,
}

impl NestedInputDevice {
    /// Creates a nested `HOST_US` keyboard device with `stop_key` registered
    /// as its reserved stop key (typically [`DEFAULT_STOP_KEY`], F12).
    pub fn new(stop_key: HidUsage) -> Self {
        let info = HeadlessInputDevice::default_keyboard(stop_key).info();
        Self {
            info,
            normalizer: HostInputNormalizer::new(),
            records: VecDeque::new(),
            events: VecDeque::new(),
            removed: false,
            pressed_override: None,
        }
    }

    /// Creates a nested keyboard with the default `F12` (`0x07:0x0045`) stop key.
    pub fn default_keyboard() -> Self {
        Self::new(DEFAULT_STOP_KEY)
    }

    /// Normalizes a [`HostEvent`] at `now` and enqueues any emitted records.
    ///
    /// Returns `true` when `event` was [`HostEvent::CloseRequested`].
    pub fn ingest_host_event(&mut self, event: HostEvent, now: MonoTime) -> bool {
        if matches!(event, HostEvent::CloseRequested) {
            return true;
        }
        if self.removed {
            return false;
        }
        self.pressed_override = None;
        let mut emitted = Vec::new();
        let outcome = self.normalizer.normalize(event, now, &mut emitted);
        self.records.extend(emitted);
        outcome.close_requested
    }

    /// Enqueues raw [`InputRecord`]s directly (used by port conformance tests).
    pub fn inject_records(&mut self, records: &[InputRecord]) {
        if !self.removed {
            self.records.extend(records.iter().copied());
        }
    }

    /// Simulates an epoch transition, discarding stale queued records.
    pub fn trigger_epoch_changed(&mut self, new_epoch: DeviceEpoch) {
        self.info.epoch = new_epoch;
        self.records.clear();
        self.normalizer.clear();
        self.pressed_override = None;
        self.events.push_back(InputEvent::epoch_changed(new_epoch));
    }

    /// Simulates device removal, discarding queued records.
    pub fn trigger_removed(&mut self) {
        self.removed = true;
        self.records.clear();
        self.normalizer.clear();
        self.pressed_override = None;
        self.events.push_back(InputEvent::removed());
    }

    /// Overrides the raw pressed list returned by [`InputDevice::query_state`]
    /// for boundary conformance checks (`MAX_PRESSED` truncation).
    pub fn set_pressed_override(&mut self, pressed: Vec<HidUsage>) {
        self.pressed_override = Some(pressed);
    }

    /// Access to the underlying [`HostInputNormalizer`].
    pub const fn normalizer(&self) -> &HostInputNormalizer {
        &self.normalizer
    }

    /// Whether records or device events are queued.
    pub fn has_pending_work(&self) -> bool {
        !self.records.is_empty() || !self.events.is_empty()
    }
}

impl InputDevice for NestedInputDevice {
    fn info(&self) -> InputDeviceInfo {
        self.info.clone()
    }

    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize {
        let mut count = 0;
        while let Some(rec) = self.records.pop_front() {
            out.push(rec);
            count += 1;
        }
        count
    }

    fn query_state(&self, out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        if let Some(overridden) = &self.pressed_override {
            let take = overridden.len().min(MAX_PRESSED);
            if let Some(slice) = overridden.get(..take) {
                out.extend_from_slice(slice);
            }
            return Ok(());
        }
        self.normalizer.write_pressed(out);
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<InputEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }
}

/// Non-blocking readiness probe for [`SessionTransport`] implementations paired
/// with [`NestedServerHost`].
pub trait TransportWorkProbe {
    /// Returns whether the transport has pending accepts, ended connections,
    /// calls, or queued requests ready for the server loop.
    fn has_pending_work(&self) -> bool;
}

impl TransportWorkProbe for HeadlessSessionTransport {
    fn has_pending_work(&self) -> bool {
        self.has_pending_server_work()
    }
}

impl TransportWorkProbe for HostServerTransport {
    fn has_pending_work(&self) -> bool {
        self.has_pending_server_work()
    }
}

/// Non-blocking readiness probe for [`StopPort`] implementations paired with
/// [`NestedServerHost`].
pub trait StopWorkProbe {
    /// Returns whether the stop port has pending reports ready for the server loop.
    fn has_pending_reports(&self) -> bool;
}

impl StopWorkProbe for HeadlessStopPort {
    fn has_pending_reports(&self) -> bool {
        HeadlessStopPort::has_pending_reports(self)
    }
}

impl StopWorkProbe for HostStopPort {
    fn has_pending_reports(&self) -> bool {
        HostStopPort::has_pending_reports(self)
    }
}

/// Root [`ServerHost`] pairing [`NestedDisplayDevice`] and
/// [`NestedInputDevice`] with any [`SessionTransport`] and [`StopPort`].
#[derive(Debug)]
pub struct NestedServerHost<W: HostWindow, T: SessionTransport, S: StopPort = HeadlessStopPort> {
    now: MonoTime,
    displays: Vec<NestedDisplayDevice<W>>,
    inputs: Vec<NestedInputDevice>,
    transport: T,
    stop_port: S,
    shutdown_requested: bool,
    forced_work_ready: bool,
}

impl<W: HostWindow, T: SessionTransport, S: StopPort> NestedServerHost<W, T, S> {
    /// Constructs a [`NestedServerHost`] from explicit port instances.
    pub fn new(
        displays: Vec<NestedDisplayDevice<W>>,
        inputs: Vec<NestedInputDevice>,
        transport: T,
        stop_port: S,
    ) -> Self {
        Self {
            now: MonoTime::ZERO,
            displays,
            inputs,
            transport,
            stop_port,
            shutdown_requested: false,
            forced_work_ready: false,
        }
    }

    /// Constructs a single-display, single-keyboard [`NestedServerHost`] with an
    /// explicit [`StopPort`].
    pub fn with_config_and_stop_port(
        display_config: NestedDisplayConfig,
        window: W,
        stop_key: HidUsage,
        transport: T,
        stop_port: S,
    ) -> Result<Self, HostWindowError> {
        let display = NestedDisplayDevice::new(display_config, window)?;
        Ok(Self::new(
            vec![display],
            vec![NestedInputDevice::new(stop_key)],
            transport,
            stop_port,
        ))
    }

    /// Monotonically advances the backend clock to `target` and ticks
    /// timer-driven display vblank/commit deadlines.
    pub fn advance_now(&mut self, target: MonoTime) {
        if target > self.now {
            self.now = target;
        }
        for disp in &mut self.displays {
            disp.tick_timers(self.now);
        }
    }

    /// Drains [`HostEvent`]s from all display windows into the primary input
    /// device and updates [`Self::shutdown_requested`].
    pub fn poll_host_events(&mut self) -> usize {
        let mut raw = Vec::new();
        for disp in &mut self.displays {
            disp.drain_window_events(&mut raw);
        }
        let count = raw.len();
        let now = self.now;
        for event in raw {
            if matches!(event, HostEvent::CloseRequested) {
                self.shutdown_requested = true;
            }
            if let Some(input) = self.inputs.first_mut()
                && input.ingest_host_event(event, now)
            {
                self.shutdown_requested = true;
            }
        }
        count
    }

    /// Whether a preview window requested clean server shutdown.
    pub const fn shutdown_requested(&self) -> bool {
        self.shutdown_requested
    }

    /// Clears the shutdown flag.
    pub const fn clear_shutdown_requested(&mut self) {
        self.shutdown_requested = false;
    }

    /// Explicitly marks host work ready for the next [`ServerHost::wait`] call.
    pub const fn set_forced_work_ready(&mut self, ready: bool) {
        self.forced_work_ready = ready;
    }

    /// Earliest upcoming timer deadline across all display devices.
    pub fn next_display_deadline(&self) -> Option<MonoTime> {
        self.displays
            .iter()
            .filter_map(NestedDisplayDevice::next_timer_deadline)
            .min()
    }

    /// Closes every preview window owned by the display devices.
    pub fn close_windows(&mut self) -> Result<(), HostWindowError> {
        let mut first_err = None;
        for disp in &mut self.displays {
            if let Err(err) = disp.close_windows()
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl<W: HostWindow, T: SessionTransport> NestedServerHost<W, T, HeadlessStopPort> {
    /// Constructs a single-display, single-keyboard [`NestedServerHost`] using
    /// [`HeadlessStopPort`].
    pub fn with_config(
        display_config: NestedDisplayConfig,
        window: W,
        stop_key: HidUsage,
        transport: T,
    ) -> Result<Self, HostWindowError> {
        Self::with_config_and_stop_port(
            display_config,
            window,
            stop_key,
            transport,
            HeadlessStopPort::default(),
        )
    }
}

impl<W: HostWindow, T: SessionTransport + TransportWorkProbe, S: StopPort + StopWorkProbe>
    NestedServerHost<W, T, S>
{
    /// Whether any port has queued work ready to dispatch.
    pub fn has_pending_work(&self) -> bool {
        self.forced_work_ready
            || self.stop_port.has_pending_reports()
            || self
                .displays
                .iter()
                .any(NestedDisplayDevice::has_pending_events)
            || self.inputs.iter().any(NestedInputDevice::has_pending_work)
            || self.transport.has_pending_work()
    }
}

impl<W: HostWindow, T: SessionTransport + TransportWorkProbe, S: StopPort + StopWorkProbe>
    ServerHost for NestedServerHost<W, T, S>
{
    type Display = NestedDisplayDevice<W>;
    type Input = NestedInputDevice;
    type Transport = T;
    type Stop = S;

    fn now(&self) -> MonoTime {
        self.now
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd {
        let _ = self.poll_host_events();
        if self.has_pending_work() {
            self.forced_work_ready = false;
            return ServerWaitEnd::Ready;
        }
        match deadline {
            Some(_) => ServerWaitEnd::Deadline,
            None => ServerWaitEnd::Idle,
        }
    }

    fn displays(&self) -> &[Self::Display] {
        &self.displays
    }

    fn displays_mut(&mut self) -> &mut [Self::Display] {
        &mut self.displays
    }

    fn inputs(&self) -> &[Self::Input] {
        &self.inputs
    }

    fn inputs_mut(&mut self) -> &mut [Self::Input] {
        &mut self.inputs
    }

    fn transport(&self) -> &Self::Transport {
        &self.transport
    }

    fn transport_mut(&mut self) -> &mut Self::Transport {
        &mut self.transport
    }

    fn stop_port(&self) -> &Self::Stop {
        &self.stop_port
    }

    fn stop_port_mut(&mut self) -> &mut Self::Stop {
        &mut self.stop_port
    }

    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop> {
        HostPartsMut {
            displays: &mut self.displays,
            inputs: &mut self.inputs,
            transport: &mut self.transport,
            stop_port: &mut self.stop_port,
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_types::{MAX_BUFFER_BYTES, MAX_BUFFER_SIDE};

    use super::*;
    use crate::window::StandInWindow;

    #[test]
    fn nested_display_rejects_dimensions_exceeding_buffer_desc_limits() {
        // Side exceeding MAX_BUFFER_SIDE (8_192).
        let over_side = NestedDisplayConfig::new(MAX_BUFFER_SIDE + 1, 1, 1);
        assert_eq!(
            NestedDisplayDevice::new(over_side, StandInWindow::new()).unwrap_err(),
            HostWindowError::InvalidSpec
        );

        let over_height = NestedDisplayConfig::new(1, MAX_BUFFER_SIDE + 1, 1);
        assert_eq!(
            NestedDisplayDevice::new(over_height, StandInWindow::new()).unwrap_err(),
            HostWindowError::InvalidSpec
        );

        // Both sides <= MAX_BUFFER_SIDE, but Xrgb8888 bytes exceed MAX_BUFFER_BYTES (64 MiB).
        let max_rows =
            MAX_BUFFER_BYTES / (MAX_BUFFER_SIDE * PixelFormat::Xrgb8888.bytes_per_pixel());
        let mut multi = NestedDisplayConfig::new(16, 16, 1);
        multi.outputs.push(NestedOutputConfig::new(
            OutputId(1),
            MAX_BUFFER_SIDE,
            max_rows + 1,
            1,
        ));
        assert_eq!(
            NestedDisplayDevice::new(multi, StandInWindow::new()).unwrap_err(),
            HostWindowError::InvalidSpec
        );
    }

    #[test]
    fn set_power_is_atomic_on_present_error_and_represents_pending_commit_on_wake() {
        let mut cfg = NestedDisplayConfig::new(2, 1, 1);
        cfg.commit_timing = NestedCommitTiming::TimerDriven;
        let mut dev = NestedDisplayDevice::new(cfg, StandInWindow::new()).unwrap();
        let out = OutputId(0);
        let win_id = dev.window_id(out).unwrap();

        let s1 = dev.alloc_scanout(out, PixelFormat::Xrgb8888).unwrap();
        let s2 = dev.alloc_scanout(out, PixelFormat::Xrgb8888).unwrap();
        let frame1 = [0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0xFF];
        let frame2 = [0xAA, 0xBB, 0xCC, 0xFF, 0xDD, 0xEE, 0x77, 0xFF];
        let black = [0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF];
        let full = ScanoutRect::new(0, 0, 2, 1);

        dev.write_scanout(s1.id, full, &frame1, 8).unwrap();
        dev.write_scanout(s2.id, full, &frame2, 8).unwrap();

        // Commit s1 and complete it so committed_scanouts holds s1.
        dev.commit(out, s1.id, &[full]).unwrap();
        dev.complete_commit(out, None).unwrap();
        assert_eq!(dev.window().last_frame(win_id).unwrap().pixels, frame1);

        // If present fails during set_power(Off), power must stay On.
        dev.window_mut()
            .set_fail_present(Some(HostWindowError::BackendFailed));
        assert_eq!(
            dev.set_power(out, PanelPower::Off),
            Err(DeviceError::Failed)
        );
        assert_eq!(dev.power_state(out), Some(PanelPower::On));
        dev.window_mut().set_fail_present(None);

        // Succeed turning power Off -> window displays black.
        dev.set_power(out, PanelPower::Off).unwrap();
        assert_eq!(dev.power_state(out), Some(PanelPower::Off));
        assert_eq!(dev.window().last_frame(win_id).unwrap().pixels, black);

        // Submit s2 while Off (stays in-flight in TimerDriven mode and presents black).
        dev.commit(out, s2.id, &[full]).unwrap();
        assert!(dev.in_flight_commit(out).is_some());
        assert_eq!(dev.window().last_frame(win_id).unwrap().pixels, black);

        // If present fails during set_power(On), power must stay Off.
        dev.window_mut()
            .set_fail_present(Some(HostWindowError::BackendFailed));
        assert_eq!(dev.set_power(out, PanelPower::On), Err(DeviceError::Failed));
        assert_eq!(dev.power_state(out), Some(PanelPower::Off));
        dev.window_mut().set_fail_present(None);

        // Turning power On before s2 completes must re-present the pending s2 frame.
        dev.set_power(out, PanelPower::On).unwrap();
        assert_eq!(dev.power_state(out), Some(PanelPower::On));
        assert_eq!(dev.window().last_frame(win_id).unwrap().pixels, frame2);
    }
}
