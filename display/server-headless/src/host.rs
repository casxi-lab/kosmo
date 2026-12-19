//! Deterministic in-process implementations of the server-side device,
//! session transport, stop, and root host ports, plus [`HeadlessConformanceDriver`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_focus::ReservedKind;
use kosmo_proto::{C_E, C_R, MAX_FRAME_V2};
use kosmo_server::{
    Accepted, Call, CommitId, ConnId, CopyFault, CopySource, DEFAULT_STOP_KEY, DeviceEpoch,
    DeviceError, DisplayCapabilities, DisplayDevice, DisplayEvent, DisplayInfo, DisplayMode,
    HostPartsMut, InputDevice, InputDeviceInfo, InputEvent, InputKind, LayoutHint,
    MAX_COMMIT_RECTS, MAX_PRESSED, OutputId, OutputInfo, PanelPower, PeerId, PixelFormatSet,
    PortConformanceDriver, ReservedKeyEntry, Scanout, ScanoutId, ScanoutRect, ServerHost,
    ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress, StopReport,
    StopRequest, TransformSet, TransportError,
};
use kosmo_surface::DEFAULT_RESERVED_EVENT_SLOTS;
use kosmo_types::{BufferDesc, HidUsage, InputRecord, MonoTime, PixelFormat};

/// Default per-connection inbound queued request capacity (`C_R = 64`).
pub const INBOUND_QUEUED_CAPACITY: usize = C_R;

/// Default per-connection outbound event buffer capacity (`C_E + R = 98`).
pub const OUTBOUND_EVENT_CAPACITY: usize = C_E + DEFAULT_RESERVED_EVENT_SLOTS;

/// Default reserved capacity for [`HeadlessStopPort`].
pub const DEFAULT_STOP_CAPACITY: usize = 16;

/// Default refresh rate in millihertz (`60,000` mHz = 60 Hz).
pub const DEFAULT_REFRESH_MHZ: u32 = 60_000;

#[allow(
    clippy::expect_used,
    reason = "1 is a compile-time constant non-zero DeviceEpoch"
)]
const DEFAULT_DEVICE_EPOCH: DeviceEpoch = DeviceEpoch::new(1).expect("1 is non-zero");

fn next_device_epoch(current: DeviceEpoch) -> DeviceEpoch {
    let next = current.get().checked_add(1).unwrap_or(1);
    DeviceEpoch::new(next).unwrap_or(DEFAULT_DEVICE_EPOCH)
}

/// Controls when [`HeadlessDisplayDevice::commit`] emits [`DisplayEvent::Completed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommitTimingMode {
    /// Emits `Completed` (and `Released` when applicable) immediately during `commit`,
    /// stamped with the host's current virtual clock so `run_until_idle` reaches idle.
    Immediate,
    /// Leaves each commit in flight until completed explicitly via `complete_commit`.
    Deferred,
}

/// Configuration for constructing a [`HeadlessDisplayDevice`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayDeviceConfig {
    /// Initial device service epoch (`>= 1`).
    pub epoch: DeviceEpoch,
    /// Advertised device capabilities.
    pub capabilities: DisplayCapabilities,
    /// Initial outputs (`1..=MAX_OUTPUTS`).
    pub outputs: Vec<OutputInfo>,
    /// Commit completion behavior.
    pub commit_timing: CommitTimingMode,
}

impl DisplayDeviceConfig {
    /// Full-capability single-output configuration (`vblank`, `released`,
    /// `max_scanouts = 2`, `panel_power`, all v0 formats, `Immediate` commit).
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            epoch: DEFAULT_DEVICE_EPOCH,
            capabilities: DisplayCapabilities {
                vblank: true,
                released: true,
                max_scanouts: 2,
                panel_power: true,
            },
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width,
                    height,
                    refresh_mhz: DEFAULT_REFRESH_MHZ,
                },
                formats: PixelFormatSet::ALL,
                transforms: TransformSet::IDENTITY,
            }],
            commit_timing: CommitTimingMode::Immediate,
        }
    }

    /// Minimum framebuffer subset profile configuration
    /// (`DisplayCapabilities::SUBSET_PROFILE`, `Immediate` commit).
    pub fn subset(width: u32, height: u32) -> Self {
        Self {
            epoch: DEFAULT_DEVICE_EPOCH,
            capabilities: DisplayCapabilities::SUBSET_PROFILE,
            outputs: vec![OutputInfo {
                id: OutputId(0),
                mode: DisplayMode {
                    width,
                    height,
                    refresh_mhz: DEFAULT_REFRESH_MHZ,
                },
                formats: PixelFormatSet::ALL,
                transforms: TransformSet::IDENTITY,
            }],
            commit_timing: CommitTimingMode::Immediate,
        }
    }

    /// Builder helper to set the commit timing mode.
    pub const fn with_commit_timing(mut self, commit_timing: CommitTimingMode) -> Self {
        self.commit_timing = commit_timing;
        self
    }

    /// Builder helper to set the supported output pixel formats on output 0.
    pub fn with_formats(mut self, formats: PixelFormatSet) -> Self {
        if let Some(out) = self.outputs.first_mut() {
            out.formats = formats;
        }
        self
    }

    /// Builder helper to set capabilities.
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

/// Deterministic in-process [`DisplayDevice`] implementation.
#[derive(Clone, Debug)]
pub struct HeadlessDisplayDevice {
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    outputs: Vec<OutputInfo>,
    commit_timing: CommitTimingMode,
    clock_now: MonoTime,
    held: bool,
    scanouts: BTreeMap<ScanoutId, ScanoutBuffer>,
    in_flight: BTreeMap<OutputId, (CommitId, ScanoutId)>,
    committed_scanouts: BTreeMap<OutputId, ScanoutId>,
    power_states: BTreeMap<OutputId, PanelPower>,
    events: VecDeque<DisplayEvent>,
    commit_history: Vec<(OutputId, ScanoutId, Vec<ScanoutRect>, CommitId)>,
    set_power_calls: usize,
    not_holder_errors: usize,
    write_scanout_calls: usize,
    commit_calls: usize,
    next_scanout_id: u64,
    next_commit_id: u64,
}

impl HeadlessDisplayDevice {
    /// Creates a [`HeadlessDisplayDevice`] from `config`.
    pub fn new(config: DisplayDeviceConfig) -> Self {
        Self {
            epoch: config.epoch,
            capabilities: config.capabilities,
            outputs: config.outputs,
            commit_timing: config.commit_timing,
            clock_now: MonoTime::ZERO,
            held: true,
            scanouts: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            committed_scanouts: BTreeMap::new(),
            power_states: BTreeMap::new(),
            events: VecDeque::new(),
            commit_history: Vec::new(),
            set_power_calls: 0,
            not_holder_errors: 0,
            write_scanout_calls: 0,
            commit_calls: 0,
            next_scanout_id: 1,
            next_commit_id: 1,
        }
    }

    /// Updates the virtual clock timestamp stamped onto emitted events.
    pub const fn set_clock(&mut self, now: MonoTime) {
        self.clock_now = now;
    }

    /// Toggles whether [`DisplayDevice::set_power`] is advertised and supported.
    pub const fn set_panel_power_supported(&mut self, supported: bool) {
        self.capabilities.panel_power = supported;
    }

    /// Simulates scanout ownership loss: clears in-flight commits, marks unheld,
    /// and queues [`DisplayEvent::HolderLost`].
    pub fn trigger_holder_lost(&mut self) {
        self.held = false;
        self.in_flight.clear();
        self.events.push_back(DisplayEvent::holder_lost());
    }

    /// Simulates a display service epoch transition (and optional new output table),
    /// discarding stale pre-epoch events and queuing [`DisplayEvent::EpochChanged`].
    pub fn trigger_epoch_changed(
        &mut self,
        new_epoch: DeviceEpoch,
        new_outputs: Option<Vec<OutputInfo>>,
    ) {
        self.epoch = new_epoch;
        self.held = true;
        self.in_flight.clear();
        self.committed_scanouts.clear();
        self.events.clear();
        if let Some(outputs) = new_outputs {
            self.outputs = outputs;
        }
        self.events
            .push_back(DisplayEvent::epoch_changed(new_epoch));
    }

    /// Dynamically appends a virtual output (up to [`kosmo_server::MAX_OUTPUTS`]),
    /// advances the device epoch, and queues [`DisplayEvent::EpochChanged`].
    pub fn add_virtual_output(&mut self, info: OutputInfo) -> Result<DeviceEpoch, DeviceError> {
        if self.outputs.len() >= kosmo_server::MAX_OUTPUTS {
            return Err(DeviceError::Exhausted);
        }
        if info.mode.width == 0
            || info.mode.height == 0
            || info.mode.refresh_mhz == 0
            || info.formats.is_empty()
            || !info.transforms.contains(kosmo_server::Transform::Identity)
            || self.outputs.iter().any(|o| o.id == info.id)
        {
            return Err(DeviceError::InvalidArgument);
        }
        let mut next_outputs = self.outputs.clone();
        next_outputs.push(info);
        let next_ep = next_device_epoch(self.epoch);
        self.trigger_epoch_changed(next_ep, Some(next_outputs));
        Ok(next_ep)
    }

    /// Dynamically removes virtual output `output` (preserving at least one
    /// surviving output), advances the device epoch, and queues
    /// [`DisplayEvent::EpochChanged`].
    pub fn remove_virtual_output(&mut self, output: OutputId) -> Result<DeviceEpoch, DeviceError> {
        if self.outputs.len() <= 1 || !self.outputs.iter().any(|o| o.id == output) {
            return Err(DeviceError::InvalidArgument);
        }
        let next_outputs: Vec<OutputInfo> = self
            .outputs
            .iter()
            .copied()
            .filter(|o| o.id != output)
            .collect();
        let next_ep = next_device_epoch(self.epoch);
        self.trigger_epoch_changed(next_ep, Some(next_outputs));
        Ok(next_ep)
    }

    /// Completes the in-flight commit on `output` (or only when its [`CommitId`]
    /// matches `expected_commit`), delivering `Completed` and optional `Released`.
    pub fn complete_commit(
        &mut self,
        output: OutputId,
        expected_commit: Option<CommitId>,
    ) -> Option<CommitId> {
        let (in_flight_id, scanout_id) = self.in_flight.get(&output).copied()?;
        if let Some(expected) = expected_commit
            && in_flight_id != expected
        {
            return None;
        }
        self.in_flight.remove(&output);
        let prev = self.committed_scanouts.insert(output, scanout_id);
        self.events
            .push_back(DisplayEvent::completed(in_flight_id, self.clock_now));
        if self.capabilities.released
            && let Some(prev_id) = prev
            && prev_id != scanout_id
        {
            self.events.push_back(DisplayEvent::released(prev_id));
        }
        Some(in_flight_id)
    }

    /// Queues a [`DisplayEvent::Vblank`] for `output` if `capabilities.vblank` is enabled.
    pub fn emit_vblank(&mut self, output: OutputId) {
        if self.capabilities.vblank && self.output_info(output).is_some() {
            self.events
                .push_back(DisplayEvent::vblank(output, self.clock_now));
        }
    }

    /// Returns metadata and raw pixels for the currently active committed scanout on `output`.
    pub fn committed_scanout(&self, output: OutputId) -> Option<(Scanout, &[u8])> {
        let id = self.committed_scanouts.get(&output)?;
        let buf = self.scanouts.get(id)?;
        if buf.info.epoch != self.epoch {
            return None;
        }
        Some((buf.info, &buf.pixels))
    }

    /// Returns a [`BufferDesc`] and raw pixel slice for the currently active committed
    /// scanout on `output`.
    pub fn committed_scanout_desc_and_bytes(
        &self,
        output: OutputId,
    ) -> Option<(BufferDesc, &[u8])> {
        let (info, bytes) = self.committed_scanout(output)?;
        let desc = BufferDesc::new(info.width, info.height, info.stride, info.format).ok()?;
        Some((desc, bytes))
    }

    /// Number of times [`DisplayDevice::set_power`] was invoked.
    pub const fn set_power_call_count(&self) -> usize {
        self.set_power_calls
    }

    /// Number of times a display call failed with [`DeviceError::NotHolder`].
    pub const fn not_holder_error_count(&self) -> usize {
        self.not_holder_errors
    }

    /// Number of times [`DisplayDevice::write_scanout`] was invoked.
    pub const fn write_scanout_call_count(&self) -> usize {
        self.write_scanout_calls
    }

    /// Number of times [`DisplayDevice::commit`] was invoked.
    pub const fn commit_call_count(&self) -> usize {
        self.commit_calls
    }

    /// History of accepted device commits `(output, scanout, damage, commit_id)`.
    pub fn commit_history(&self) -> &[(OutputId, ScanoutId, Vec<ScanoutRect>, CommitId)] {
        &self.commit_history
    }

    /// Currently in-flight [`CommitId`] on `output`, if any.
    pub fn in_flight_commit(&self, output: OutputId) -> Option<CommitId> {
        self.in_flight.get(&output).map(|&(id, _)| id)
    }

    /// Number of scanouts currently allocated on `output` in the active epoch.
    pub fn allocated_scanout_count(&self, output: OutputId) -> usize {
        self.scanouts
            .values()
            .filter(|s| s.info.output == output && s.info.epoch == self.epoch)
            .count()
    }

    /// Last power state set on `output`, if any.
    pub fn power_state(&self, output: OutputId) -> Option<PanelPower> {
        self.power_states.get(&output).copied()
    }

    /// Whether the server currently holds ownership of this display device.
    pub const fn is_held(&self) -> bool {
        self.held
    }

    /// Current device epoch.
    pub const fn epoch(&self) -> DeviceEpoch {
        self.epoch
    }

    /// Whether any [`DisplayEvent`] is queued for [`DisplayDevice::take_events`].
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }

    fn output_info(&self, id: OutputId) -> Option<OutputInfo> {
        self.outputs.iter().find(|o| o.id == id).copied()
    }
}

impl DisplayDevice for HeadlessDisplayDevice {
    fn info(&self) -> DisplayInfo {
        DisplayInfo {
            epoch: self.epoch,
            capabilities: self.capabilities,
            outputs: self.outputs.clone(),
        }
    }

    fn alloc_scanout(
        &mut self,
        output: OutputId,
        format: PixelFormat,
    ) -> Result<Scanout, DeviceError> {
        if !self.held {
            self.not_holder_errors = self.not_holder_errors.saturating_add(1);
            return Err(DeviceError::NotHolder);
        }
        let out = self
            .output_info(output)
            .ok_or(DeviceError::InvalidArgument)?;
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
        self.write_scanout_calls = self.write_scanout_calls.saturating_add(1);
        if !self.held {
            self.not_holder_errors = self.not_holder_errors.saturating_add(1);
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
        #[cfg(feature = "call-probes")]
        kosmo_server::probe!("kosmo-server-headless::display_commit");
        self.commit_calls = self.commit_calls.saturating_add(1);
        let out = self
            .output_info(output)
            .ok_or(DeviceError::InvalidArgument)?;
        if !self.held {
            self.not_holder_errors = self.not_holder_errors.saturating_add(1);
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
        for rect in damage {
            if !rect.fits_in(out.mode.width, out.mode.height) {
                return Err(DeviceError::InvalidArgument);
            }
        }
        if self.in_flight.contains_key(&output) {
            return Err(DeviceError::Busy);
        }

        let commit_id = CommitId(self.next_commit_id);
        self.next_commit_id = self.next_commit_id.saturating_add(1);
        self.commit_history
            .push((output, scanout, damage.to_vec(), commit_id));

        match self.commit_timing {
            CommitTimingMode::Immediate => {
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
            CommitTimingMode::Deferred => {
                self.in_flight.insert(output, (commit_id, scanout));
            }
        }
        Ok(commit_id)
    }

    fn set_power(&mut self, output: OutputId, power: PanelPower) -> Result<(), DeviceError> {
        self.set_power_calls = self.set_power_calls.saturating_add(1);
        if !self.capabilities.panel_power {
            return Err(DeviceError::Unsupported);
        }
        if self.output_info(output).is_none() {
            return Err(DeviceError::InvalidArgument);
        }
        self.power_states.insert(output, power);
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

/// Deterministic in-process [`InputDevice`] implementation.
#[derive(Clone, Debug)]
pub struct HeadlessInputDevice {
    info: InputDeviceInfo,
    records: VecDeque<InputRecord>,
    events: VecDeque<InputEvent>,
    pressed: Vec<HidUsage>,
    removed: bool,
    discard_records_on_epoch_change: bool,
}

impl HeadlessInputDevice {
    /// Creates a [`HeadlessInputDevice`] from `info`.
    pub fn new(info: InputDeviceInfo) -> Self {
        Self {
            info,
            records: VecDeque::new(),
            events: VecDeque::new(),
            pressed: Vec::new(),
            removed: false,
            discard_records_on_epoch_change: true,
        }
    }

    /// Creates a default [`InputKind::Keyboard`] device with layout hint `1`
    /// and a single reserved [`ReservedKind::Stop`] key `stop_key`.
    pub fn default_keyboard(stop_key: HidUsage) -> Self {
        Self::new(InputDeviceInfo {
            epoch: DEFAULT_DEVICE_EPOCH,
            kind: InputKind::Keyboard,
            layout: LayoutHint(1),
            reserved_keys: vec![ReservedKeyEntry {
                usage: stop_key,
                kind: ReservedKind::Stop,
            }],
        })
    }

    /// Enqueues a single raw [`InputRecord`].
    pub fn inject_record(&mut self, record: InputRecord) {
        if !self.removed {
            self.records.push_back(record);
        }
    }

    /// Enqueues a slice of raw [`InputRecord`]s.
    pub fn inject_records(&mut self, records: &[InputRecord]) {
        if !self.removed {
            self.records.extend(records.iter().copied());
        }
    }

    /// Simulates an epoch transition on this input device, discarding stale
    /// records from the prior epoch and queuing [`InputEvent::EpochChanged`].
    pub fn trigger_epoch_changed(&mut self, new_epoch: DeviceEpoch) {
        self.info.epoch = new_epoch;
        if self.discard_records_on_epoch_change {
            self.records.clear();
        }
        self.pressed.clear();
        self.events.push_back(InputEvent::epoch_changed(new_epoch));
    }

    /// Simulates input device removal, discarding queued records and queuing
    /// [`InputEvent::Removed`].
    pub fn trigger_removed(&mut self) {
        self.removed = true;
        self.records.clear();
        self.pressed.clear();
        self.events.push_back(InputEvent::removed());
    }

    /// Sets the raw pressed key list returned by [`InputDevice::query_state`]
    /// (allowing oversized states for conformance boundary checks).
    pub fn set_pressed_state(&mut self, pressed: Vec<HidUsage>) {
        self.pressed = pressed;
    }

    /// Whether records or device events are queued for reading.
    pub fn has_pending_work(&self) -> bool {
        !self.records.is_empty() || !self.events.is_empty()
    }
}

impl InputDevice for HeadlessInputDevice {
    fn info(&self) -> InputDeviceInfo {
        self.info.clone()
    }

    fn take_records(&mut self, out: &mut Vec<InputRecord>) -> usize {
        #[cfg(feature = "call-probes")]
        kosmo_server::probe!("kosmo-server-headless::input_take_records");
        let mut count = 0;
        while let Some(rec) = self.records.pop_front() {
            out.push(rec);
            count += 1;
        }
        count
    }

    fn query_state(&self, out: &mut Vec<HidUsage>) -> Result<(), DeviceError> {
        let take = self.pressed.len().min(MAX_PRESSED);
        if let Some(slice) = self.pressed.get(..take) {
            out.extend_from_slice(slice);
        }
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

/// Client-attached memory handle carried over [`HeadlessSessionTransport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessMemory {
    id: u64,
    bytes: Vec<u8>,
}

impl HeadlessMemory {
    /// Returns the transport-assigned identifier for this memory object.
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Returns the byte length of the memory object.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the memory object is zero bytes long.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
struct ConnState {
    calls: VecDeque<(Vec<u8>, Option<HeadlessMemory>)>,
    queued: VecDeque<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    events_taken: u64,
    closed: bool,
}

/// Deterministic in-process [`SessionTransport`] with bounded inbound queued
/// slots (`C_R = 64`), bounded outbound event slots (`C_E + R = 98`), `MAX_FRAME_V2`
/// guards, `events_taken` read-cursor tracking, and injectable memory faults.
#[derive(Clone, Debug)]
pub struct HeadlessSessionTransport {
    inbound_queued_capacity: usize,
    outbound_event_capacity: usize,
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, ConnState>,
    live_memories: BTreeMap<u64, usize>,
    faulted_memories: BTreeSet<u64>,
    next_conn_id: u64,
    next_mem_id: u64,
}

impl Default for HeadlessSessionTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadlessSessionTransport {
    /// Creates a [`HeadlessSessionTransport`] with canonical `C_R = 64` inbound
    /// queued capacity and `C_E + R = 98` outbound event capacity.
    pub fn new() -> Self {
        Self::with_capacities(INBOUND_QUEUED_CAPACITY, OUTBOUND_EVENT_CAPACITY)
    }

    /// Creates a [`HeadlessSessionTransport`] with explicit inbound/outbound capacities.
    pub fn with_capacities(inbound_queued_capacity: usize, outbound_event_capacity: usize) -> Self {
        Self {
            inbound_queued_capacity,
            outbound_event_capacity,
            accepts: VecDeque::new(),
            ended: VecDeque::new(),
            conns: BTreeMap::new(),
            live_memories: BTreeMap::new(),
            faulted_memories: BTreeSet::new(),
            next_conn_id: 1,
            next_mem_id: 1,
        }
    }

    /// Opens a client connection authenticated as `peer` and queues it for `accept()`.
    pub fn connect_client(&mut self, peer: PeerId) -> ConnId {
        let conn = ConnId(self.next_conn_id);
        self.next_conn_id = self.next_conn_id.saturating_add(1);
        self.conns.insert(conn, ConnState::default());
        self.accepts.push_back(Accepted { conn, peer });
        conn
    }

    /// Client-side queued send with `MAX_FRAME_V2` and `C_R` (`QueueFull`) enforcement.
    pub fn client_send_queued(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        if c.queued.len() >= self.inbound_queued_capacity {
            return Err(TransportError::QueueFull);
        }
        c.queued.push_back(frame.to_vec());
        Ok(())
    }

    /// Client-side synchronous call send with optional attached memory bytes.
    pub fn client_send_call(
        &mut self,
        conn: ConnId,
        frame: &[u8],
        memory: Option<&[u8]>,
    ) -> Result<Option<u64>, TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        let mem = memory.map(|bytes| {
            let id = self.next_mem_id;
            self.next_mem_id = self.next_mem_id.saturating_add(1);
            self.live_memories.insert(id, bytes.len());
            HeadlessMemory {
                id,
                bytes: bytes.to_vec(),
            }
        });
        let mem_id = mem.as_ref().map(HeadlessMemory::id);
        c.calls.push_back((frame.to_vec(), mem));
        Ok(mem_id)
    }

    /// Injects an oversized queued frame directly onto the wire buffer to test
    /// the server-side `MAX_FRAME_V2` guard in [`SessionTransport::take_queued`].
    pub fn inject_oversized_queued(&mut self, conn: ConnId, len: usize) {
        if let Some(c) = self.conns.get_mut(&conn)
            && !c.closed
        {
            c.queued.push_back(vec![0; len]);
        }
    }

    /// Pops the next reply delivered to the client on `conn`.
    pub fn client_recv_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.conns.get_mut(&conn)?.replies.pop_front()
    }

    /// Pops the next outbound event delivered to the client on `conn`,
    /// advancing the `events_taken` cursor.
    pub fn client_recv_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        let c = self.conns.get_mut(&conn)?;
        let ev = c.events.pop_front()?;
        c.events_taken = c.events_taken.saturating_add(1);
        Some(ev)
    }

    /// Simulates the client disconnecting `conn`.
    pub fn client_disconnect(&mut self, conn: ConnId) {
        if self.conns.get(&conn).is_some_and(|c| !c.closed) {
            self.close(conn);
            self.ended.push_back(conn);
        }
    }

    /// Marks `memory_id` as faulted so subsequent [`SessionTransport::copy_rows`]
    /// calls return `Err(CopyFault::MappingFault)`.
    pub fn fault_memory(&mut self, memory_id: u64) {
        self.faulted_memories.insert(memory_id);
    }

    /// Number of client memory objects not yet released via [`SessionTransport::drop_memory`].
    pub fn live_memory_count(&self) -> usize {
        self.live_memories.len()
    }

    /// Total byte length of live client memory objects not yet released.
    pub fn live_memory_bytes(&self) -> usize {
        self.live_memories.values().copied().sum()
    }

    /// Number of unread outbound events currently buffered for `conn`.
    pub fn outbound_queued_len(&self, conn: ConnId) -> usize {
        self.conns.get(&conn).map_or(0, |c| c.events.len())
    }

    /// Number of unread inbound queued requests currently buffered for `conn`.
    pub fn inbound_queued_len(&self, conn: ConnId) -> usize {
        self.conns.get(&conn).map_or(0, |c| c.queued.len())
    }

    /// Whether `conn` is closed or unknown.
    pub fn is_conn_closed(&self, conn: ConnId) -> bool {
        self.conns.get(&conn).is_none_or(|c| c.closed)
    }

    /// Current cumulative `events_taken` cursor for `conn`.
    pub fn events_taken_cursor(&self, conn: ConnId) -> u64 {
        self.events_taken(conn)
    }

    /// Whether the server side has pending accept/end/call/queued work.
    pub fn has_pending_server_work(&self) -> bool {
        !self.accepts.is_empty()
            || !self.ended.is_empty()
            || self
                .conns
                .values()
                .any(|c| !c.closed && (!c.calls.is_empty() || !c.queued.is_empty()))
    }
}

impl SessionTransport for HeadlessSessionTransport {
    type Memory = HeadlessMemory;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        while let Some((frame, mem)) = c.calls.pop_front() {
            if frame.len() > MAX_FRAME_V2 || frame.len() > out.len() {
                if let Some(m) = mem {
                    self.live_memories.remove(&m.id);
                    self.faulted_memories.remove(&m.id);
                }
                continue;
            }
            if let Some(dst) = out.get_mut(..frame.len()) {
                dst.copy_from_slice(&frame);
                return Some(Call {
                    len: frame.len(),
                    memory: mem,
                });
            }
        }
        None
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        while let Some(frame) = c.queued.pop_front() {
            if frame.len() > MAX_FRAME_V2 || frame.len() > out.len() {
                continue;
            }
            if let Some(dst) = out.get_mut(..frame.len()) {
                dst.copy_from_slice(&frame);
                return Some(frame.len());
            }
        }
        None
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        c.replies.push_back(frame.to_vec());
        Ok(())
    }

    fn post(&mut self, conn: ConnId, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.closed {
            return Err(TransportError::Closed);
        }
        if c.events.len() >= self.outbound_event_capacity {
            return Err(TransportError::QueueFull);
        }
        c.events.push_back(frame.to_vec());
        Ok(())
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.conns.get(&conn).map_or(0, |c| c.events_taken)
    }

    fn close(&mut self, conn: ConnId) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.closed = true;
            while let Some((_, mem)) = c.calls.pop_front() {
                if let Some(m) = mem {
                    self.live_memories.remove(&m.id);
                    self.faulted_memories.remove(&m.id);
                }
            }
            c.queued.clear();
        }
    }

    fn ended(&mut self) -> Option<ConnId> {
        self.ended.pop_front()
    }

    fn copy_rows(
        &self,
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> Result<(), CopyFault> {
        if self.faulted_memories.contains(&mem.id) {
            return Err(CopyFault::MappingFault);
        }
        if src.width == 0 || src.height == 0 || src.bytes_per_pixel == 0 {
            return Err(CopyFault::OutOfBounds);
        }
        let row_bytes = src
            .width
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)?;
        let x_bytes = src
            .x
            .checked_mul(src.bytes_per_pixel)
            .ok_or(CopyFault::OutOfBounds)?;
        let row_end_in_stride = x_bytes
            .checked_add(row_bytes)
            .ok_or(CopyFault::OutOfBounds)?;
        if src.stride < row_end_in_stride || dst_stride < row_bytes {
            return Err(CopyFault::OutOfBounds);
        }

        let row_len = usize::try_from(row_bytes).map_err(|_| CopyFault::OutOfBounds)?;
        let x_off = u64::from(x_bytes);
        let src_stride_u64 = u64::from(src.stride);
        let dst_stride_us = usize::try_from(dst_stride).map_err(|_| CopyFault::OutOfBounds)?;

        for row in 0..src.height {
            let src_y = u64::from(src.y)
                .checked_add(u64::from(row))
                .ok_or(CopyFault::OutOfBounds)?;
            let row_off = src_y
                .checked_mul(src_stride_u64)
                .ok_or(CopyFault::OutOfBounds)?;
            let src_start_u64 = src
                .offset
                .checked_add(row_off)
                .and_then(|v| v.checked_add(x_off))
                .ok_or(CopyFault::OutOfBounds)?;
            let src_start = usize::try_from(src_start_u64).map_err(|_| CopyFault::OutOfBounds)?;
            let src_end = src_start
                .checked_add(row_len)
                .ok_or(CopyFault::OutOfBounds)?;

            let dst_start = usize::try_from(row)
                .ok()
                .and_then(|r| r.checked_mul(dst_stride_us))
                .ok_or(CopyFault::OutOfBounds)?;
            let dst_end = dst_start
                .checked_add(row_len)
                .ok_or(CopyFault::OutOfBounds)?;

            let s = mem
                .bytes
                .get(src_start..src_end)
                .ok_or(CopyFault::OutOfBounds)?;
            let d = dst
                .get_mut(dst_start..dst_end)
                .ok_or(CopyFault::OutOfBounds)?;
            d.copy_from_slice(s);
        }
        Ok(())
    }

    fn drop_memory(&mut self, mem: Self::Memory) {
        self.live_memories.remove(&mem.id);
        self.faulted_memories.remove(&mem.id);
    }
}

/// Deterministic in-process [`StopPort`] with bounded reserved capacity.
#[derive(Clone, Debug)]
pub struct HeadlessStopPort {
    capacity: usize,
    in_flight: usize,
    next_id: u64,
    requests: Vec<(StopId, StopRequest)>,
    reports: VecDeque<StopReport>,
}

impl Default for HeadlessStopPort {
    fn default() -> Self {
        Self::new(DEFAULT_STOP_CAPACITY)
    }
}

impl HeadlessStopPort {
    /// Creates a [`HeadlessStopPort`] with `capacity` reserved control slots.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            in_flight: 0,
            next_id: 1,
            requests: Vec::new(),
            reports: VecDeque::new(),
        }
    }

    /// Delivers a supervisor [`StopReport`] for `id` and frees one in-flight slot.
    pub fn complete_stop(&mut self, id: StopId, progress: StopProgress) {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.reports.push_back(StopReport { id, progress });
    }

    /// All stop requests received by this port.
    pub fn requests(&self) -> &[(StopId, StopRequest)] {
        &self.requests
    }

    /// Reserved request capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of currently uncompleted in-flight stop requests.
    pub const fn in_flight_count(&self) -> usize {
        self.in_flight
    }

    /// Whether any [`StopReport`] is queued for [`StopPort::take_reports`].
    pub fn has_pending_reports(&self) -> bool {
        !self.reports.is_empty()
    }
}

impl StopPort for HeadlessStopPort {
    fn request(&mut self, req: StopRequest) -> Result<StopId, StopError> {
        if self.in_flight >= self.capacity {
            return Err(StopError::Full);
        }
        let id = StopId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.in_flight = self.in_flight.saturating_add(1);
        self.requests.push((id, req));
        Ok(id)
    }

    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize {
        let mut count = 0;
        while let Some(report) = self.reports.pop_front() {
            out.push(report);
            count += 1;
        }
        count
    }
}

/// Deterministic in-process [`ServerHost`] combining virtual monotonic time,
/// non-blocking `wait`, headless display/input devices, session transport, and stop port.
#[derive(Clone, Debug)]
pub struct HeadlessServerHost {
    now: MonoTime,
    displays: Vec<HeadlessDisplayDevice>,
    inputs: Vec<HeadlessInputDevice>,
    transport: HeadlessSessionTransport,
    stop_port: HeadlessStopPort,
    forced_work_ready: bool,
}

impl HeadlessServerHost {
    /// Constructs a [`HeadlessServerHost`] from explicit port instances.
    pub fn new(
        displays: Vec<HeadlessDisplayDevice>,
        inputs: Vec<HeadlessInputDevice>,
        transport: HeadlessSessionTransport,
        stop_port: HeadlessStopPort,
    ) -> Self {
        Self {
            now: MonoTime::ZERO,
            displays,
            inputs,
            transport,
            stop_port,
            forced_work_ready: false,
        }
    }

    /// Constructs a [`HeadlessServerHost`] with one display configured by `display_config`,
    /// one default keyboard device with `stop_key`, a fresh transport, and default stop port.
    pub fn with_display_config(display_config: DisplayDeviceConfig, stop_key: HidUsage) -> Self {
        Self::new(
            vec![HeadlessDisplayDevice::new(display_config)],
            vec![HeadlessInputDevice::default_keyboard(stop_key)],
            HeadlessSessionTransport::new(),
            HeadlessStopPort::default(),
        )
    }

    /// Monotonically advances the virtual clock to `target` (no-op if `target <= now`)
    /// and synchronizes display devices with the updated clock.
    pub fn advance_now(&mut self, target: MonoTime) {
        if target > self.now {
            self.now = target;
        }
        for disp in &mut self.displays {
            disp.set_clock(self.now);
        }
    }

    /// Explicitly marks host work ready for the next [`ServerHost::wait`] call.
    pub const fn set_forced_work_ready(&mut self, ready: bool) {
        self.forced_work_ready = ready;
    }

    /// Whether any port currently has pending work or `forced_work_ready` is set.
    pub fn has_pending_work(&self) -> bool {
        self.forced_work_ready
            || self.stop_port.has_pending_reports()
            || self
                .displays
                .iter()
                .any(HeadlessDisplayDevice::has_pending_events)
            || self
                .inputs
                .iter()
                .any(HeadlessInputDevice::has_pending_work)
            || self.transport.has_pending_server_work()
    }
}

impl ServerHost for HeadlessServerHost {
    type Display = HeadlessDisplayDevice;
    type Input = HeadlessInputDevice;
    type Transport = HeadlessSessionTransport;
    type Stop = HeadlessStopPort;

    fn now(&self) -> MonoTime {
        self.now
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd {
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

/// [`PortConformanceDriver`] driving [`HeadlessServerHost`] through all 10
/// server-side port conformance checks (`DP01`–`DP10`, 20 cases).
#[derive(Clone, Debug)]
pub struct HeadlessConformanceDriver {
    host: HeadlessServerHost,
}

impl Default for HeadlessConformanceDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadlessConformanceDriver {
    /// Creates a fresh [`HeadlessConformanceDriver`] configured with `Deferred`
    /// commits and a proper format subset (`Xrgb8888 | Rgba8Premul`) so both
    /// busy-commit and unsupported-format conformance paths are exercised.
    pub fn new() -> Self {
        Self {
            host: Self::fresh_host(),
        }
    }

    fn fresh_host() -> HeadlessServerHost {
        let disp_cfg = DisplayDeviceConfig::new(64, 48)
            .with_commit_timing(CommitTimingMode::Deferred)
            .with_formats(
                PixelFormatSet::from_format(PixelFormat::Xrgb8888).with(PixelFormat::Rgba8Premul),
            );
        HeadlessServerHost::new(
            vec![HeadlessDisplayDevice::new(disp_cfg)],
            vec![HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY)],
            HeadlessSessionTransport::new(),
            HeadlessStopPort::new(4),
        )
    }
}

impl PortConformanceDriver for HeadlessConformanceDriver {
    type Host = HeadlessServerHost;

    fn reset(&mut self) {
        self.host = Self::fresh_host();
    }

    fn host(&mut self) -> &mut Self::Host {
        &mut self.host
    }

    fn advance_clock(&mut self, delta_ns: u64) {
        let target = self.host.now().saturating_add_nanos(delta_ns);
        self.host.advance_now(target);
    }

    fn make_host_work_ready(&mut self) {
        self.host.set_forced_work_ready(true);
    }

    fn complete_display_commit(&mut self, output: OutputId, commit: CommitId) {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            let _ = disp.complete_commit(output, Some(commit));
        }
    }

    fn trigger_holder_lost(&mut self) {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            disp.trigger_holder_lost();
        }
    }

    fn trigger_display_epoch_change(&mut self) -> DeviceEpoch {
        let Some(disp) = self.host.displays_mut().first_mut() else {
            return DEFAULT_DEVICE_EPOCH;
        };
        let next = next_device_epoch(disp.epoch());
        disp.trigger_epoch_changed(next, None);
        next
    }

    fn set_panel_power_supported(&mut self, supported: bool) -> bool {
        if let Some(disp) = self.host.displays_mut().first_mut() {
            disp.set_panel_power_supported(supported);
            true
        } else {
            false
        }
    }

    fn push_input_records(&mut self, records: &[InputRecord]) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            inp.inject_records(records);
        }
    }

    fn trigger_input_epoch_change(&mut self) -> DeviceEpoch {
        let Some(inp) = self.host.inputs_mut().first_mut() else {
            return DEFAULT_DEVICE_EPOCH;
        };
        let next = next_device_epoch(inp.info().epoch);
        inp.trigger_epoch_changed(next);
        next
    }

    fn trigger_input_removed(&mut self) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            inp.trigger_removed();
        }
    }

    fn set_input_pressed_count(&mut self, count: usize) {
        if let Some(inp) = self.host.inputs_mut().first_mut() {
            let pressed = (0..count)
                .map(|i| {
                    let usage_id = u16::try_from(i.saturating_add(4)).unwrap_or(u16::MAX);
                    HidUsage::new(0x07, usage_id)
                })
                .collect();
            inp.set_pressed_state(pressed);
        }
    }

    fn connect_peer(&mut self, peer: PeerId) {
        let _ = self.host.transport_mut().connect_client(peer);
    }

    fn send_client_queued(&mut self, conn: ConnId, frame: &[u8]) {
        let _ = self.host.transport_mut().client_send_queued(conn, frame);
    }

    fn send_client_call(&mut self, conn: ConnId, frame: &[u8], memory: Option<&[u8]>) {
        let _ = self
            .host
            .transport_mut()
            .client_send_call(conn, frame, memory);
    }

    fn send_client_oversized_frame(&mut self, conn: ConnId, len: usize) {
        self.host.transport_mut().inject_oversized_queued(conn, len);
    }

    fn recv_client_reply(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.host.transport_mut().client_recv_reply(conn)
    }

    fn recv_client_event(&mut self, conn: ConnId) -> Option<Vec<u8>> {
        self.host.transport_mut().client_recv_event(conn)
    }

    fn fault_memory(&mut self, mem: &HeadlessMemory) {
        self.host.transport_mut().fault_memory(mem.id());
    }

    fn disconnect_peer(&mut self, conn: ConnId) {
        self.host.transport_mut().client_disconnect(conn);
    }

    fn stop_reserved_capacity(&self) -> usize {
        self.host.stop_port().capacity()
    }

    fn complete_stop(&mut self, id: StopId, progress: StopProgress) {
        self.host.stop_port_mut().complete_stop(id, progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_disconnect_drops_unread_attached_memory() {
        let mut transport = HeadlessSessionTransport::new();
        let conn = transport.connect_client(PeerId(1));
        assert_eq!(
            transport.accept(),
            Some(Accepted {
                conn,
                peer: PeerId(1),
            })
        );

        let mem_id = transport
            .client_send_call(conn, b"create-buffer", Some(&[0_u8; 64]))
            .expect("call with attached memory should enqueue")
            .expect("attached memory id should be returned");
        transport.fault_memory(mem_id);
        assert_eq!(transport.live_memory_count(), 1);
        assert!(transport.has_pending_server_work());

        transport.client_disconnect(conn);

        assert_eq!(transport.live_memory_count(), 0);
        assert!(transport.is_conn_closed(conn));
        assert_eq!(transport.ended(), Some(conn));
        assert!(!transport.has_pending_server_work());
    }
}
