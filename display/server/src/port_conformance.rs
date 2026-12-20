//! Server-side D3 port conformance suite (`DP01`–`DP10`, 10 checks / 20 cases).
//!
//! Each check in [`run_port_conformance`] executes one positive case and one
//! negative/boundary case matching `f08-t03-d3-ports.tsv`.

use kosmo_proto::MAX_FRAME_V2;
use kosmo_types::{HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody};

use crate::ports::{
    CommitId, ConnId, CopyFault, CopySource, DeviceEpoch, DeviceError, DisplayDevice, DisplayEvent,
    InputDevice, InputEvent, MAX_COMMIT_RECTS, MAX_PRESSED, OutputId, PanelPower, PeerId,
    ScanoutRect, ServerHost, ServerWaitEnd, SessionTransport, StopError, StopId, StopPort,
    StopProgress, StopRejected, StopReport, StopRequest, StopScope, Transform, TransportError,
};

/// Total number of numbered D3 port conformance checks (`DP01`–`DP10`).
pub const PORT_CHECK_COUNT: usize = 10;

/// Identifier of each numbered D3 port conformance check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PortCheckId {
    /// `ServerHost` monotonic `now` and non-blocking `wait`.
    Dp01,
    /// `DisplayDevice::info` enumeration, mode, formats, transforms, and invalid output error.
    Dp02,
    /// `DisplayDevice::alloc_scanout` capacity, stride, and unsupported/invalid errors.
    Dp03,
    /// `DisplayDevice::write_scanout` bounds and stale-epoch handle checks.
    Dp04,
    /// `DisplayDevice::commit` atomic submit, `Completed` delivery, and `Busy` backpressure.
    Dp05,
    /// `DisplayDevice::set_power` capability gating and invalid output handling.
    Dp06,
    /// `DisplayDevice` ownership handover (`HolderLost` -> `NotHolder`, `EpochChanged` -> recovery).
    Dp07,
    /// `InputDevice` metadata, non-blocking record queue, epoch/removal flush, and `MAX_PRESSED` cap.
    Dp08,
    /// `SessionTransport` 10-op frame boundary, read cursor, `copy_rows` fault, and `MAX_FRAME_V2` guard.
    Dp09,
    /// `StopPort` reserved capacity (`StopError::Full`) and non-blocking report delivery.
    Dp10,
}

impl PortCheckId {
    /// All 10 checks in order `DP01`..=`DP10`.
    pub const ALL: [PortCheckId; PORT_CHECK_COUNT] = [
        PortCheckId::Dp01,
        PortCheckId::Dp02,
        PortCheckId::Dp03,
        PortCheckId::Dp04,
        PortCheckId::Dp05,
        PortCheckId::Dp06,
        PortCheckId::Dp07,
        PortCheckId::Dp08,
        PortCheckId::Dp09,
        PortCheckId::Dp10,
    ];

    /// Canonical identifier string (`"DP01"`–`"DP10"`).
    pub const fn code(self) -> &'static str {
        match self {
            PortCheckId::Dp01 => "DP01",
            PortCheckId::Dp02 => "DP02",
            PortCheckId::Dp03 => "DP03",
            PortCheckId::Dp04 => "DP04",
            PortCheckId::Dp05 => "DP05",
            PortCheckId::Dp06 => "DP06",
            PortCheckId::Dp07 => "DP07",
            PortCheckId::Dp08 => "DP08",
            PortCheckId::Dp09 => "DP09",
            PortCheckId::Dp10 => "DP10",
        }
    }
}

/// Outcome of the positive and negative cases for one port check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortCheckReport {
    /// Check identifier.
    pub id: PortCheckId,
    /// Result of the positive case.
    pub positive: Result<(), String>,
    /// Result of the negative/boundary case.
    pub negative: Result<(), String>,
}

impl PortCheckReport {
    /// Whether both positive and negative cases passed.
    pub fn passed(&self) -> bool {
        self.positive.is_ok() && self.negative.is_ok()
    }
}

/// Summary report across all 10 port conformance checks (20 cases).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortConformanceReport {
    /// Ordered per-check reports.
    pub checks: Vec<PortCheckReport>,
}

impl PortConformanceReport {
    /// Number of checks executed (`10`).
    pub fn len(&self) -> usize {
        self.checks.len()
    }

    /// Whether no checks were executed.
    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
    }

    /// Total number of cases executed (`20`: 1 positive + 1 negative per check).
    pub fn case_count(&self) -> usize {
        self.checks.len() * 2
    }

    /// Number of checks where both cases passed.
    pub fn passed_checks(&self) -> usize {
        self.checks.iter().filter(|c| c.passed()).count()
    }

    /// Number of individual cases (`0..=20`) that passed.
    pub fn passed_cases(&self) -> usize {
        self.checks
            .iter()
            .map(|c| usize::from(c.positive.is_ok()) + usize::from(c.negative.is_ok()))
            .sum()
    }

    /// Whether all `10` checks (`20` cases) passed.
    pub fn all_passed(&self) -> bool {
        self.checks.len() == PORT_CHECK_COUNT && self.checks.iter().all(PortCheckReport::passed)
    }
}

/// Test-driver adapter allowing [`run_port_conformance`] to inject external
/// device, peer, clock, and fault events without polluting the runtime port traits.
pub trait PortConformanceDriver {
    /// Root [`ServerHost`] implementation under test.
    type Host: ServerHost;

    /// Resets the host and all port implementations to a fresh initial state.
    fn reset(&mut self);

    /// Returns a mutable reference to the [`ServerHost`].
    fn host(&mut self) -> &mut Self::Host;

    /// Advances the host monotonic clock by `delta_ns` nanoseconds.
    fn advance_clock(&mut self, delta_ns: u64);

    /// Injects ready work so the next [`ServerHost::wait`] returns [`ServerWaitEnd::Ready`].
    fn make_host_work_ready(&mut self);

    /// Completes the in-flight display commit on `output` and enqueues `DisplayEvent::Completed`.
    fn complete_display_commit(&mut self, output: OutputId, commit: CommitId);

    /// Simulates scanout ownership loss (`DisplayEvent::HolderLost`).
    fn trigger_holder_lost(&mut self);

    /// Simulates a display device epoch transition (`DisplayEvent::EpochChanged`) and returns the new epoch.
    fn trigger_display_epoch_change(&mut self) -> DeviceEpoch;

    /// Optionally toggles `panel_power` support; returns `true` if updated.
    fn set_panel_power_supported(&mut self, _supported: bool) -> bool {
        false
    }

    /// Appends raw input records to the first input device's outbound queue.
    fn push_input_records(&mut self, records: &[InputRecord]);

    /// Simulates `InputEvent::EpochChanged` on the first input device and discards old-epoch records.
    fn trigger_input_epoch_change(&mut self) -> DeviceEpoch;

    /// Simulates `InputEvent::Removed` on the first input device and discards old records.
    fn trigger_input_removed(&mut self);

    /// Sets the number of currently pressed keys reported by `query_state` on the first input device.
    fn set_input_pressed_count(&mut self, count: usize);

    /// Simulates a peer connecting on `SessionTransport`.
    fn connect_peer(&mut self, peer: PeerId);

    /// Simulates the client queuing a frame on `conn`.
    fn send_client_queued(&mut self, conn: ConnId, frame: &[u8]);

    /// Simulates the client issuing a synchronous call (with optional attached memory) on `conn`.
    fn send_client_call(&mut self, conn: ConnId, frame: &[u8], memory: Option<&[u8]>);

    /// Simulates the client sending an oversized frame (`len > MAX_FRAME_V2`) on `conn`.
    fn send_client_oversized_frame(&mut self, conn: ConnId, len: usize);

    /// Pops the next reply delivered to the client on `conn`.
    fn recv_client_reply(&mut self, conn: ConnId) -> Option<Vec<u8>>;

    /// Pops the next event delivered to the client on `conn` (advancing `events_taken`).
    fn recv_client_event(&mut self, conn: ConnId) -> Option<Vec<u8>>;

    /// Marks `mem` as faulted so subsequent `copy_rows` calls return [`CopyFault`].
    fn fault_memory(
        &mut self,
        mem: &<<Self::Host as ServerHost>::Transport as SessionTransport>::Memory,
    );

    /// Simulates the peer disconnecting `conn`.
    fn disconnect_peer(&mut self, conn: ConnId);

    /// Reserved request capacity of the [`StopPort`].
    fn stop_reserved_capacity(&self) -> usize;

    /// Delivers a [`StopReport`] for `id` with `progress`.
    fn complete_stop(&mut self, id: StopId, progress: StopProgress);
}

/// Runs all 10 D3 port conformance checks (`DP01`–`DP10`, 20 cases total) against `driver`.
pub fn run_port_conformance<D: PortConformanceDriver>(driver: &mut D) -> PortConformanceReport {
    let checks = vec![
        run_check(PortCheckId::Dp01, driver, dp01_pos, dp01_neg),
        run_check(PortCheckId::Dp02, driver, dp02_pos, dp02_neg),
        run_check(PortCheckId::Dp03, driver, dp03_pos, dp03_neg),
        run_check(PortCheckId::Dp04, driver, dp04_pos, dp04_neg),
        run_check(PortCheckId::Dp05, driver, dp05_pos, dp05_neg),
        run_check(PortCheckId::Dp06, driver, dp06_pos, dp06_neg),
        run_check(PortCheckId::Dp07, driver, dp07_pos, dp07_neg),
        run_check(PortCheckId::Dp08, driver, dp08_pos, dp08_neg),
        run_check(PortCheckId::Dp09, driver, dp09_pos, dp09_neg),
        run_check(PortCheckId::Dp10, driver, dp10_pos, dp10_neg),
    ];
    PortConformanceReport { checks }
}

fn run_check<D: PortConformanceDriver>(
    id: PortCheckId,
    driver: &mut D,
    pos: fn(&mut D) -> Result<(), String>,
    neg: fn(&mut D) -> Result<(), String>,
) -> PortCheckReport {
    driver.reset();
    let positive = pos(driver);
    driver.reset();
    let negative = neg(driver);
    PortCheckReport {
        id,
        positive,
        negative,
    }
}

fn check(cond: bool, msg: &str) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg.to_string()) }
}

const ALL_V0_FORMATS: [PixelFormat; 4] = [
    PixelFormat::Rgba8Premul,
    PixelFormat::Xrgb8888,
    PixelFormat::Rgb565,
    PixelFormat::Argb8888Premul,
];

fn first_supported_format(formats: crate::ports::PixelFormatSet) -> Option<PixelFormat> {
    ALL_V0_FORMATS
        .into_iter()
        .find(|fmt| formats.contains(*fmt))
}

fn first_unsupported_format(formats: crate::ports::PixelFormatSet) -> Option<PixelFormat> {
    ALL_V0_FORMATS
        .into_iter()
        .find(|fmt| !formats.contains(*fmt))
}

fn invalid_output_id(info: &crate::ports::DisplayInfo) -> OutputId {
    let mut candidate = u32::MAX;
    while info.outputs.iter().any(|o| o.id.0 == candidate) {
        candidate = candidate.saturating_sub(1);
    }
    OutputId(candidate)
}

fn dp01_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let t0 = driver.host().now();
    driver.advance_clock(1_000);
    let t1 = driver.host().now();
    check(t1 >= t0, "now() must be monotonic non-decreasing")?;

    let idle_end = driver.host().wait(None);
    check(
        idle_end == ServerWaitEnd::Idle,
        "wait(None) with no pending work must return Idle",
    )?;

    let future_deadline = MonoTime::from_nanos(t1.as_nanos().saturating_add(500));
    let deadline_end = driver.host().wait(Some(future_deadline));
    check(
        deadline_end == ServerWaitEnd::Deadline,
        "wait(Some(deadline)) with no pending work must return Deadline",
    )?;

    driver.make_host_work_ready();
    let ready_end = driver.host().wait(Some(future_deadline));
    check(
        ready_end == ServerWaitEnd::Ready,
        "wait(Some(deadline)) with ready work must return Ready",
    )?;
    Ok(())
}

fn dp01_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    driver.advance_clock(2_000);
    let now = driver.host().now();
    let past_deadline = MonoTime::from_nanos(now.as_nanos().saturating_sub(1_000));
    let end_past = driver.host().wait(Some(past_deadline));
    check(
        end_past == ServerWaitEnd::Deadline,
        "wait with expired deadline and no work must return Deadline without hanging",
    )?;

    driver.make_host_work_ready();
    let end_ready = driver.host().wait(Some(past_deadline));
    check(
        end_ready == ServerWaitEnd::Ready,
        "wait with pending work and expired deadline must still report Ready",
    )?;
    Ok(())
}

fn dp02_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays()
        .first()
        .ok_or_else(|| "host must expose at least 1 display".to_string())?;
    let info = disp.info();
    info.validate()
        .map_err(|e| format!("DisplayInfo::validate failed: {e:?}"))?;
    check(info.epoch.get() >= 1, "DeviceEpoch must be >= 1")?;
    for out in &info.outputs {
        check(
            out.transforms.contains(Transform::Identity),
            "output transforms must contain Identity",
        )?;
        check(
            out.mode.frame_period_ns().is_some(),
            "output mode must produce non-zero frame_period_ns",
        )?;
    }
    Ok(())
}

fn dp02_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let bad_out = invalid_output_id(&info);
    let valid_out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    let fmt = first_supported_format(valid_out.formats)
        .ok_or_else(|| "no supported format".to_string())?;

    check(
        disp.alloc_scanout(bad_out, fmt) == Err(DeviceError::InvalidArgument),
        "alloc_scanout with invalid OutputId must return InvalidArgument",
    )?;
    let valid_scanout = disp
        .alloc_scanout(valid_out.id, fmt)
        .map_err(|e| format!("alloc_scanout valid failed: {e:?}"))?;
    let rect = ScanoutRect::new(0, 0, 1, 1);
    check(
        disp.commit(bad_out, valid_scanout.id, &[rect]) == Err(DeviceError::InvalidArgument),
        "commit with invalid OutputId must return InvalidArgument",
    )?;
    let power_res = disp.set_power(bad_out, PanelPower::On);
    if info.capabilities.panel_power {
        check(
            power_res == Err(DeviceError::InvalidArgument),
            "set_power with invalid OutputId must return InvalidArgument",
        )?;
    } else {
        check(
            matches!(
                power_res,
                Err(DeviceError::InvalidArgument | DeviceError::Unsupported)
            ),
            "set_power with invalid OutputId when unsupported must return InvalidArgument or Unsupported",
        )?;
    }
    Ok(())
}

fn dp03_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    let fmt =
        first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
    let cap = info.capabilities.max_scanouts;
    check(cap >= 1, "max_scanouts must be >= 1")?;

    let mut handles = Vec::new();
    for _ in 0..cap {
        let scanout = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc_scanout within capacity failed: {e:?}"))?;
        check(scanout.output == out.id, "scanout output mismatch")?;
        check(scanout.epoch == info.epoch, "scanout epoch mismatch")?;
        check(
            scanout.width == out.mode.width && scanout.height == out.mode.height,
            "scanout dimensions must match current mode",
        )?;
        check(scanout.format == fmt, "scanout format mismatch")?;
        let min_stride = scanout
            .width
            .checked_mul(fmt.bytes_per_pixel())
            .ok_or_else(|| "stride overflow".to_string())?;
        check(
            scanout.stride >= min_stride,
            "scanout stride must be >= width * bpp",
        )?;
        check(
            !handles.contains(&scanout.id),
            "allocated ScanoutId values must be distinct",
        )?;
        handles.push(scanout.id);
    }
    check(
        handles.len() == cap as usize,
        "must allocate max_scanouts handles",
    )?;
    Ok(())
}

fn dp03_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    let fmt =
        first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;

    if let Some(unsup) = first_unsupported_format(out.formats) {
        check(
            disp.alloc_scanout(out.id, unsup) == Err(DeviceError::Unsupported),
            "alloc_scanout with unsupported format must return Unsupported",
        )?;
    }

    for _ in 0..info.capabilities.max_scanouts {
        disp.alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc_scanout fill failed: {e:?}"))?;
    }
    check(
        disp.alloc_scanout(out.id, fmt) == Err(DeviceError::Exhausted),
        "alloc_scanout beyond max_scanouts must return Exhausted",
    )?;
    Ok(())
}

fn dp04_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    let fmt =
        first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
    let scanout = disp
        .alloc_scanout(out.id, fmt)
        .map_err(|e| format!("alloc_scanout failed: {e:?}"))?;

    let w = out.mode.width.min(4);
    let h = out.mode.height.min(4);
    let stride = w * fmt.bytes_per_pixel();
    let src = vec![0xAA_u8; (stride * h) as usize];
    disp.write_scanout(scanout.id, ScanoutRect::new(0, 0, w, h), &src, stride)
        .map_err(|e| format!("in-bounds write_scanout failed: {e:?}"))?;
    Ok(())
}

fn dp04_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let (old_epoch, out_id, mode, fmt, scanout) = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display device".to_string())?;
        let info = disp.info();
        let out = info
            .outputs
            .first()
            .ok_or_else(|| "missing output".to_string())?;
        let fmt =
            first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
        let scanout = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc_scanout failed: {e:?}"))?;
        (info.epoch, out.id, out.mode, fmt, scanout)
    };

    let bpp = fmt.bytes_per_pixel();
    let one_px = vec![0x11_u8; bpp as usize];
    {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display device".to_string())?;
        let oob_x = ScanoutRect::new(mode.width, 0, 1, 1);
        check(
            disp.write_scanout(scanout.id, oob_x, &one_px, bpp)
                == Err(DeviceError::InvalidArgument),
            "write_scanout out-of-bounds X must return InvalidArgument",
        )?;
        let oob_y = ScanoutRect::new(0, mode.height, 1, 1);
        check(
            disp.write_scanout(scanout.id, oob_y, &one_px, bpp)
                == Err(DeviceError::InvalidArgument),
            "write_scanout out-of-bounds Y must return InvalidArgument",
        )?;
    }

    let new_epoch = driver.trigger_display_epoch_change();
    check(new_epoch != old_epoch, "new epoch must differ from old")?;

    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let mut evts = Vec::new();
    let _ = disp.take_events(&mut evts);
    check(
        evts.iter()
            .any(|e| matches!(e, DisplayEvent::EpochChanged { epoch, .. } if *epoch == new_epoch)),
        "expected DisplayEvent::EpochChanged",
    )?;
    check(
        disp.write_scanout(scanout.id, ScanoutRect::new(0, 0, 1, 1), &one_px, bpp)
            == Err(DeviceError::StaleHandle),
        "write_scanout with stale-epoch handle must return StaleHandle",
    )?;
    let _ = out_id;
    Ok(())
}

fn dp05_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let (out_id, scanout, rect) = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display device".to_string())?;
        let info = disp.info();
        let out = info
            .outputs
            .first()
            .ok_or_else(|| "missing output".to_string())?;
        let fmt =
            first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
        let scanout = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc_scanout failed: {e:?}"))?;
        let rect = ScanoutRect::new(0, 0, out.mode.width.min(2), out.mode.height.min(2));
        let stride = rect.width * fmt.bytes_per_pixel();
        let src = vec![0x55_u8; (stride * rect.height) as usize];
        disp.write_scanout(scanout.id, rect, &src, stride)
            .map_err(|e| format!("write_scanout failed: {e:?}"))?;
        (out.id, scanout, rect)
    };

    let commit_id = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?
        .commit(out_id, scanout.id, &[rect])
        .map_err(|e| format!("commit failed: {e:?}"))?;

    driver.complete_display_commit(out_id, commit_id);

    let mut evts = Vec::new();
    let _ = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?
        .take_events(&mut evts);
    check(
        evts.iter()
            .any(|e| matches!(e, DisplayEvent::Completed { commit, .. } if *commit == commit_id)),
        "expected DisplayEvent::Completed for commit",
    )?;

    // Exercise the inclusive MAX_COMMIT_RECTS boundary.
    let max_rects = [rect; MAX_COMMIT_RECTS];
    let commit_id2 = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?
        .commit(out_id, scanout.id, &max_rects)
        .map_err(|e| format!("commit with MAX_COMMIT_RECTS failed: {e:?}"))?;

    driver.complete_display_commit(out_id, commit_id2);
    evts.clear();
    let _ = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?
        .take_events(&mut evts);
    check(
        evts.iter()
            .any(|e| matches!(e, DisplayEvent::Completed { commit, .. } if *commit == commit_id2)),
        "expected DisplayEvent::Completed for MAX_COMMIT_RECTS commit",
    )?;
    Ok(())
}

fn dp05_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    let fmt =
        first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
    let scanout = disp
        .alloc_scanout(out.id, fmt)
        .map_err(|e| format!("alloc_scanout failed: {e:?}"))?;
    let rect = ScanoutRect::new(0, 0, 1, 1);

    let too_many = [rect; MAX_COMMIT_RECTS + 1];
    check(
        disp.commit(out.id, scanout.id, &too_many) == Err(DeviceError::InvalidArgument),
        "commit with > MAX_COMMIT_RECTS must return InvalidArgument",
    )?;

    let _first = disp
        .commit(out.id, scanout.id, &[rect])
        .map_err(|e| format!("first commit failed: {e:?}"))?;
    check(
        disp.commit(out.id, scanout.id, &[rect]) == Err(DeviceError::Busy),
        "concurrent second commit on same output must return Busy",
    )?;
    Ok(())
}

fn dp06_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let _ = driver.set_panel_power_supported(true);
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;
    if info.capabilities.panel_power {
        for state in [PanelPower::On, PanelPower::Standby, PanelPower::Off] {
            disp.set_power(out.id, state)
                .map_err(|e| format!("set_power({state:?}) failed: {e:?}"))?;
        }
    } else {
        check(
            disp.set_power(out.id, PanelPower::On) == Err(DeviceError::Unsupported),
            "set_power when panel_power==false must return Unsupported",
        )?;
    }
    Ok(())
}

fn dp06_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let toggled_off = driver.set_panel_power_supported(false);
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display device".to_string())?;
    let info = disp.info();
    let bad_out = invalid_output_id(&info);
    let valid_out = info
        .outputs
        .first()
        .ok_or_else(|| "missing output".to_string())?;

    if !info.capabilities.panel_power || toggled_off {
        check(
            disp.set_power(valid_out.id, PanelPower::Off) == Err(DeviceError::Unsupported),
            "set_power when panel_power==false must return Unsupported",
        )?;
    }
    if driver.set_panel_power_supported(true) || info.capabilities.panel_power {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display device".to_string())?;
        check(
            disp.set_power(bad_out, PanelPower::On) == Err(DeviceError::InvalidArgument),
            "set_power on invalid OutputId must return InvalidArgument",
        )?;
    }
    Ok(())
}

fn dp07_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    // Active ownership write + commit.
    let (out_id, scanout, rect) = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display".to_string())?;
        let info = disp.info();
        let out = info
            .outputs
            .first()
            .ok_or_else(|| "missing output".to_string())?;
        let fmt =
            first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
        let scanout = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc failed: {e:?}"))?;
        let rect = ScanoutRect::new(0, 0, 1, 1);
        let src = vec![0x22_u8; fmt.bytes_per_pixel() as usize];
        disp.write_scanout(scanout.id, rect, &src, fmt.bytes_per_pixel())
            .map_err(|e| format!("write failed: {e:?}"))?;
        (out.id, scanout, rect)
    };
    let c1 = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?
        .commit(out_id, scanout.id, &[rect])
        .map_err(|e| format!("commit failed: {e:?}"))?;
    driver.complete_display_commit(out_id, c1);

    // Handover out and back under a new epoch, then re-query info and recover.
    driver.trigger_holder_lost();
    let new_epoch = driver.trigger_display_epoch_change();
    let (new_scanout, fmt) = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display".to_string())?;
        let mut evts = Vec::new();
        let _ = disp.take_events(&mut evts);
        check(
            evts.iter().any(
                |e| matches!(e, DisplayEvent::EpochChanged { epoch, .. } if *epoch == new_epoch),
            ),
            "expected EpochChanged after handover recovery",
        )?;
        let info = disp.info();
        check(
            info.epoch == new_epoch,
            "info().epoch must match new epoch after EpochChanged",
        )?;
        let out = info
            .outputs
            .first()
            .ok_or_else(|| "missing output".to_string())?;
        let fmt =
            first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
        let s = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("recovery alloc_scanout failed: {e:?}"))?;
        (s, fmt)
    };

    let src = vec![0x33_u8; fmt.bytes_per_pixel() as usize];
    let c2 = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display".to_string())?;
        disp.write_scanout(new_scanout.id, rect, &src, fmt.bytes_per_pixel())
            .map_err(|e| format!("recovery write_scanout failed: {e:?}"))?;
        disp.commit(out_id, new_scanout.id, &[rect])
            .map_err(|e| format!("recovery commit failed: {e:?}"))?
    };
    driver.complete_display_commit(out_id, c2);
    Ok(())
}

fn dp07_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let (out_id, scanout, fmt) = {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display".to_string())?;
        let info = disp.info();
        let out = info
            .outputs
            .first()
            .ok_or_else(|| "missing output".to_string())?;
        let fmt =
            first_supported_format(out.formats).ok_or_else(|| "no supported format".to_string())?;
        let scanout = disp
            .alloc_scanout(out.id, fmt)
            .map_err(|e| format!("alloc failed: {e:?}"))?;
        (out.id, scanout, fmt)
    };

    driver.trigger_holder_lost();
    let rect = ScanoutRect::new(0, 0, 1, 1);
    let src = vec![0x11_u8; fmt.bytes_per_pixel() as usize];
    {
        let disp = driver
            .host()
            .displays_mut()
            .first_mut()
            .ok_or_else(|| "missing display".to_string())?;
        let mut evts = Vec::new();
        let _ = disp.take_events(&mut evts);
        check(
            evts.iter().any(|e| matches!(e, DisplayEvent::HolderLost)),
            "expected DisplayEvent::HolderLost",
        )?;
        check(
            disp.write_scanout(scanout.id, rect, &src, fmt.bytes_per_pixel())
                == Err(DeviceError::NotHolder),
            "write_scanout after HolderLost must return NotHolder",
        )?;
        check(
            disp.commit(out_id, scanout.id, &[rect]) == Err(DeviceError::NotHolder),
            "commit after HolderLost must return NotHolder",
        )?;
    }

    let _ = driver.trigger_display_epoch_change();
    let disp = driver
        .host()
        .displays_mut()
        .first_mut()
        .ok_or_else(|| "missing display".to_string())?;
    let mut evts = Vec::new();
    let _ = disp.take_events(&mut evts);
    check(
        disp.write_scanout(scanout.id, rect, &src, fmt.bytes_per_pixel())
            == Err(DeviceError::StaleHandle),
        "old-epoch handle after EpochChanged must return StaleHandle",
    )?;
    check(
        disp.commit(out_id, scanout.id, &[rect]) == Err(DeviceError::StaleHandle),
        "commit with old-epoch handle after EpochChanged must return StaleHandle",
    )?;
    Ok(())
}

fn dp08_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    {
        let input = driver
            .host()
            .inputs()
            .first()
            .ok_or_else(|| "host must expose at least 1 input".to_string())?;
        let info = input.info();
        check(info.epoch.get() >= 1, "input epoch must be >= 1")?;
        let _ = (info.kind, info.layout, &info.reserved_keys);
    }

    let rec1 = InputRecord {
        time: MonoTime::from_nanos(10),
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x04),
            state: KeyState::Press,
        },
    };
    let rec2 = InputRecord {
        time: MonoTime::from_nanos(10),
        body: RecordBody::PacketEnd,
    };
    driver.push_input_records(&[rec1, rec2]);
    driver.set_input_pressed_count(1);

    let input = driver
        .host()
        .inputs_mut()
        .first_mut()
        .ok_or_else(|| "missing input device".to_string())?;
    let mut recs = Vec::new();
    let taken = input.take_records(&mut recs);
    check(taken == 2 && recs == [rec1, rec2], "take_records mismatch")?;

    let mut pressed = Vec::new();
    input
        .query_state(&mut pressed)
        .map_err(|e| format!("query_state failed: {e:?}"))?;
    check(
        pressed.len() == 1 && pressed.len() <= MAX_PRESSED,
        "query_state must return pressed keys bounded by MAX_PRESSED",
    )?;
    Ok(())
}

fn dp08_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let stale = InputRecord {
        time: MonoTime::from_nanos(20),
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x05),
            state: KeyState::Press,
        },
    };
    driver.push_input_records(&[stale]);
    let new_epoch = driver.trigger_input_epoch_change();

    {
        let input = driver
            .host()
            .inputs_mut()
            .first_mut()
            .ok_or_else(|| "missing input device".to_string())?;
        let mut evts = Vec::new();
        let _ = input.take_events(&mut evts);
        check(
            evts.iter().any(
                |e| matches!(e, InputEvent::EpochChanged { epoch, .. } if *epoch == new_epoch),
            ),
            "expected InputEvent::EpochChanged",
        )?;
        let mut recs = Vec::new();
        let taken = input.take_records(&mut recs);
        check(
            taken == 0 && recs.is_empty(),
            "old-epoch records must be discarded on EpochChanged",
        )?;
    }

    driver.set_input_pressed_count(MAX_PRESSED + 8);
    {
        let input = driver
            .host()
            .inputs()
            .first()
            .ok_or_else(|| "missing input device".to_string())?;
        let mut pressed = Vec::new();
        let _ = input.query_state(&mut pressed);
        check(
            pressed.len() <= MAX_PRESSED,
            "query_state must enforce <= MAX_PRESSED even under overflow",
        )?;
    }

    driver.push_input_records(&[stale]);
    driver.trigger_input_removed();
    let input = driver
        .host()
        .inputs_mut()
        .first_mut()
        .ok_or_else(|| "missing input device".to_string())?;
    let mut evts = Vec::new();
    let _ = input.take_events(&mut evts);
    check(
        evts.iter().any(|e| matches!(e, InputEvent::Removed)),
        "expected InputEvent::Removed",
    )?;
    let mut recs = Vec::new();
    check(
        input.take_records(&mut recs) == 0 && recs.is_empty(),
        "records must be cleared on InputEvent::Removed",
    )?;
    Ok(())
}

fn dp09_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let peer = PeerId(42);
    driver.connect_peer(peer);
    let accepted = driver
        .host()
        .transport_mut()
        .accept()
        .ok_or_else(|| "expected Accepted connection".to_string())?;
    check(accepted.peer == peer, "Accepted peer mismatch")?;
    let conn = accepted.conn;

    driver.send_client_queued(conn, b"queued_ok");
    driver.send_client_call(conn, b"call_ok", Some(&[1, 2, 3, 4, 5, 6, 7, 8]));

    let mut frame_buf = [0u8; MAX_FRAME_V2];
    let qlen = driver
        .host()
        .transport_mut()
        .take_queued(conn, &mut frame_buf)
        .ok_or_else(|| "expected queued frame".to_string())?;
    let queued_slice = frame_buf
        .get(..qlen)
        .ok_or_else(|| "take_queued length exceeded MAX_FRAME_V2".to_string())?;
    check(queued_slice == b"queued_ok", "queued frame mismatch")?;

    let call = driver
        .host()
        .transport_mut()
        .take_call(conn, &mut frame_buf)
        .ok_or_else(|| "expected call frame".to_string())?;
    let call_slice = frame_buf
        .get(..call.len)
        .ok_or_else(|| "take_call length exceeded MAX_FRAME_V2".to_string())?;
    check(call_slice == b"call_ok", "call frame mismatch")?;
    let mem = call
        .memory
        .ok_or_else(|| "expected attached memory".to_string())?;

    let mut dst = [0u8; 8];
    driver
        .host()
        .transport()
        .copy_rows(
            &mem,
            CopySource {
                offset: 0,
                stride: 4,
                bytes_per_pixel: 4,
                x: 0,
                y: 0,
                width: 1,
                height: 2,
            },
            &mut dst,
            4,
        )
        .map_err(|e| format!("copy_rows failed: {e:?}"))?;
    check(dst == [1, 2, 3, 4, 5, 6, 7, 8], "copy_rows data mismatch")?;
    driver.host().transport_mut().drop_memory(mem);

    driver
        .host()
        .transport_mut()
        .reply(conn, b"reply_ok")
        .map_err(|e| format!("reply failed: {e:?}"))?;
    check(
        driver.recv_client_reply(conn).as_deref() == Some(b"reply_ok"),
        "client reply mismatch",
    )?;

    check(
        driver.host().transport().events_taken(conn) == 0,
        "initial events_taken must be 0",
    )?;
    driver
        .host()
        .transport_mut()
        .post(conn, b"event_ok")
        .map_err(|e| format!("post failed: {e:?}"))?;
    check(
        driver.recv_client_event(conn).as_deref() == Some(b"event_ok"),
        "client event mismatch",
    )?;
    check(
        driver.host().transport().events_taken(conn) == 1,
        "events_taken must advance after client consumes event",
    )?;

    // Exact MAX_FRAME_V2 (8192 B) four-way round-trip (queued, call, reply, post).
    let max_v2 = vec![0x5A_u8; MAX_FRAME_V2];
    driver.send_client_queued(conn, &max_v2);
    let q_v2_len = driver
        .host()
        .transport_mut()
        .take_queued(conn, &mut frame_buf)
        .ok_or_else(|| "expected exact MAX_FRAME_V2 queued frame".to_string())?;
    check(
        frame_buf.get(..q_v2_len) == Some(max_v2.as_slice()),
        "exact MAX_FRAME_V2 queued frame data mismatch",
    )?;
    driver.send_client_call(conn, &max_v2, None);
    let c_v2 = driver
        .host()
        .transport_mut()
        .take_call(conn, &mut frame_buf)
        .ok_or_else(|| "expected exact MAX_FRAME_V2 call frame".to_string())?;
    check(
        frame_buf.get(..c_v2.len) == Some(max_v2.as_slice()),
        "exact MAX_FRAME_V2 call frame data mismatch",
    )?;
    driver
        .host()
        .transport_mut()
        .reply(conn, &max_v2)
        .map_err(|e| format!("reply at exact MAX_FRAME_V2 failed: {e:?}"))?;
    check(
        driver.recv_client_reply(conn).as_deref() == Some(max_v2.as_slice()),
        "exact MAX_FRAME_V2 reply mismatch",
    )?;
    driver
        .host()
        .transport_mut()
        .post(conn, &max_v2)
        .map_err(|e| format!("post at exact MAX_FRAME_V2 failed: {e:?}"))?;
    check(
        driver.recv_client_event(conn).as_deref() == Some(max_v2.as_slice()),
        "exact MAX_FRAME_V2 event mismatch",
    )?;
    check(
        driver.host().transport().events_taken(conn) == 2,
        "events_taken must advance to 2 after MAX_FRAME_V2 event",
    )?;

    driver.disconnect_peer(conn);
    check(
        driver.host().transport_mut().ended() == Some(conn),
        "ended() must report disconnected conn",
    )?;

    // Verify server-initiated close as well.
    driver.connect_peer(PeerId(43));
    let c2 = driver
        .host()
        .transport_mut()
        .accept()
        .ok_or_else(|| "expected second Accepted".to_string())?
        .conn;
    driver.host().transport_mut().close(c2);
    check(
        driver.host().transport_mut().post(c2, b"x") == Err(TransportError::Closed),
        "post after close(c2) must return TransportError::Closed",
    )?;
    Ok(())
}

fn dp09_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    driver.connect_peer(PeerId(7));
    let conn = driver
        .host()
        .transport_mut()
        .accept()
        .ok_or_else(|| "expected Accepted".to_string())?
        .conn;

    driver.send_client_call(conn, b"mem_call", Some(&[9_u8; 16]));
    let mut frame_buf = [0u8; MAX_FRAME_V2];
    let call = driver
        .host()
        .transport_mut()
        .take_call(conn, &mut frame_buf)
        .ok_or_else(|| "expected call with memory".to_string())?;
    let mem = call
        .memory
        .ok_or_else(|| "expected attached memory".to_string())?;

    // Out-of-bounds CopySource must return Err(CopyFault::OutOfBounds).
    let mut dst = [0u8; 16];
    check(
        driver.host().transport().copy_rows(
            &mem,
            CopySource {
                offset: 0,
                stride: 8,
                bytes_per_pixel: 4,
                x: 10,
                y: 0,
                width: 1,
                height: 1,
            },
            &mut dst,
            4,
        ) == Err(CopyFault::OutOfBounds),
        "copy_rows out-of-bounds must return CopyFault::OutOfBounds",
    )?;

    // Faulted memory must return Err(CopyFault::MappingFault).
    driver.fault_memory(&mem);
    check(
        driver.host().transport().copy_rows(
            &mem,
            CopySource {
                offset: 0,
                stride: 8,
                bytes_per_pixel: 4,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            &mut dst,
            4,
        ) == Err(CopyFault::MappingFault),
        "copy_rows on faulted memory must return CopyFault::MappingFault",
    )?;
    driver.host().transport_mut().drop_memory(mem);

    // Oversized outbound post/reply (> MAX_FRAME_V2) must return TooLarge and preserve queue.
    let huge = vec![0xAA_u8; MAX_FRAME_V2 + 1];
    check(
        driver.host().transport_mut().post(conn, &huge) == Err(TransportError::TooLarge),
        "post > MAX_FRAME_V2 must return TooLarge",
    )?;
    check(
        driver.host().transport_mut().reply(conn, &huge) == Err(TransportError::TooLarge),
        "reply > MAX_FRAME_V2 must return TooLarge",
    )?;
    driver
        .host()
        .transport_mut()
        .post(conn, b"valid_evt")
        .map_err(|e| format!("post after TooLarge failed: {e:?}"))?;
    check(
        driver.recv_client_event(conn).as_deref() == Some(b"valid_evt"),
        "queue must remain intact after rejected oversized outbound frame",
    )?;

    // Oversized inbound frame (> MAX_FRAME_V2) must be rejected without corrupting subsequent valid frames.
    driver.send_client_oversized_frame(conn, MAX_FRAME_V2 + 1);
    driver.send_client_queued(conn, b"valid_q");
    let mut delivered = None;
    for _ in 0..4 {
        if let Some(len) = driver
            .host()
            .transport_mut()
            .take_queued(conn, &mut frame_buf)
        {
            let slice = frame_buf
                .get(..len)
                .ok_or_else(|| "transport must never yield > MAX_FRAME_V2".to_string())?;
            check(
                slice == b"valid_q",
                "unexpected or corrupted queued frame after oversized frame",
            )?;
            delivered = Some(len);
            break;
        }
    }
    check(
        delivered.is_some(),
        "valid queued frame after oversized frame must still be delivered intact",
    )?;
    Ok(())
}

fn dp10_pos<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let cap = driver.stop_reserved_capacity();
    check(cap >= 1, "StopPort reserved capacity must be >= 1")?;

    let id = driver
        .host()
        .stop_port_mut()
        .request(StopRequest {
            peer: PeerId(11),
            scope: StopScope::FocusedJobs,
        })
        .map_err(|e| format!("StopPort::request within capacity failed: {e:?}"))?;

    driver.complete_stop(id, StopProgress::Accepted);
    let mut reports = Vec::new();
    let count = driver.host().stop_port_mut().take_reports(&mut reports);
    check(
        count == 1
            && reports
                == [StopReport {
                    id,
                    progress: StopProgress::Accepted,
                }],
        "take_reports must return Accepted StopReport non-blockingly",
    )?;

    let id2 = driver
        .host()
        .stop_port_mut()
        .request(StopRequest {
            peer: PeerId(12),
            scope: StopScope::FocusedJobs,
        })
        .map_err(|e| format!("second StopPort::request within capacity failed: {e:?}"))?;

    let rejected = StopProgress::Rejected(StopRejected::UnknownPeer);
    driver.complete_stop(id2, rejected);
    reports.clear();
    let count2 = driver.host().stop_port_mut().take_reports(&mut reports);
    check(
        count2 == 1
            && reports
                == [StopReport {
                    id: id2,
                    progress: rejected,
                }],
        "take_reports must return Rejected StopReport non-blockingly",
    )?;
    Ok(())
}

fn dp10_neg<D: PortConformanceDriver>(driver: &mut D) -> Result<(), String> {
    let cap = driver.stop_reserved_capacity();
    check(cap >= 1, "StopPort reserved capacity must be >= 1")?;
    for i in 0..cap {
        let _ = driver
            .host()
            .stop_port_mut()
            .request(StopRequest {
                peer: PeerId((i + 1) as u64),
                scope: StopScope::FocusedJobs,
            })
            .map_err(|e| format!("request #{i} within reserved capacity failed: {e:?}"))?;
    }
    let overflow = driver.host().stop_port_mut().request(StopRequest {
        peer: PeerId(999),
        scope: StopScope::FocusedJobs,
    });
    check(
        overflow == Err(StopError::Full),
        "StopPort::request beyond reserved capacity must return StopError::Full",
    )?;
    Ok(())
}
