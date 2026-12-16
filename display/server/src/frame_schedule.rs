//! Server-side frame scheduling simulation, host presentation feedback rules,
//! and bounded zero-allocation server trace points.

use kosmo_types::MonoTime;

/// Per-client bounded frame credit ceiling.
///
/// Newly created `FrameCredit` objects start at `0` credits; each emitted
/// `FrameCredit.Credit` adds `+1` credit up to `MAX_FRAME_CREDITS` without
/// accumulating beyond this cap.
pub const MAX_FRAME_CREDITS: u32 = 2;

/// Maximum simultaneous in-flight `DisplayDevice::commit` operations per output.
pub const MAX_IN_FLIGHT_PER_OUTPUT: usize = 1;

/// Default initial compositing duration estimate (2 ms) used for sync deadline calculation.
pub const DEFAULT_COMP_ESTIMATE_NS: u64 = 2_000_000;

/// Default safety margin (1 ms) reserved ahead of a hardware sync edge.
pub const DEFAULT_SAFETY_MARGIN_NS: u64 = 1_000_000;

/// Default Tear-Effect transfer window (4 ms) for command-mode panel simulation.
pub const DEFAULT_TE_TRANSFER_WINDOW_NS: u64 = 4_000_000;

/// Default ring capacity for [`TraceRing`].
pub const DEFAULT_TRACE_CAPACITY: usize = 256;

/// Default ring capacity for [`HostPresentationRing`].
pub const DEFAULT_HOST_PRESENTATION_CAPACITY: usize = 256;

/// Output synchronization source model for deterministic host frame scheduling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyncSourceKind {
    /// Scan-out output delivering periodic `DisplayEvent::Vblank` notifications.
    Vblank,
    /// Command-mode panel with Tear-Effect (`TE`) pulse edges and bounded transfer window.
    TeSignal {
        /// Window after each TE edge during which a scan-out push may start.
        transfer_window_ns: u64,
    },
    /// Output without hardware sync notification, paced by the injected monotonic timer.
    SoftwareTimer,
}

impl SyncSourceKind {
    /// Default command-mode TE source with [`DEFAULT_TE_TRANSFER_WINDOW_NS`].
    pub const fn default_te() -> Self {
        Self::TeSignal {
            transfer_window_ns: DEFAULT_TE_TRANSFER_WINDOW_NS,
        }
    }
}

/// Per-output scheduling state for sync-source pacing and credit hints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputScheduleState {
    sync_source: SyncSourceKind,
    sync_gated: bool,
    period_ns: u64,
    comp_estimate_ns: u64,
    safety_margin_ns: u64,
    last_sync: Option<MonoTime>,
    te_window_end: Option<MonoTime>,
    next_timer_due: Option<MonoTime>,
    timer_tick_open: bool,
    vblank_slot_consumed: bool,
    last_credit_target: u64,
    input_urgent: bool,
}

impl OutputScheduleState {
    /// Creates an output scheduler for `sync_source` and `period_ns`.
    ///
    /// When `sync_gated` is `false` (default compatibility mode), outputs latch
    /// damage immediately on idle as in earlier baselines while still updating
    /// sync timestamps and credit hints when sync events arrive. When `sync_gated`
    /// is `true`, non-urgent commits wait for the configured sync source's window.
    pub const fn new(sync_source: SyncSourceKind, period_ns: u64, sync_gated: bool) -> Self {
        Self {
            sync_source,
            sync_gated,
            period_ns,
            comp_estimate_ns: DEFAULT_COMP_ESTIMATE_NS,
            safety_margin_ns: DEFAULT_SAFETY_MARGIN_NS,
            last_sync: None,
            te_window_end: None,
            next_timer_due: None,
            timer_tick_open: false,
            vblank_slot_consumed: false,
            last_credit_target: 0,
            input_urgent: false,
        }
    }

    /// Configured synchronization source.
    pub const fn sync_source(&self) -> SyncSourceKind {
        self.sync_source
    }

    /// Whether non-urgent compositing waits for explicit sync edges or timer ticks.
    pub const fn is_sync_gated(&self) -> bool {
        self.sync_gated
    }

    /// Frame period in nanoseconds.
    pub const fn period_ns(&self) -> u64 {
        self.period_ns
    }

    /// Last observed sync timestamp, if any.
    pub const fn last_sync(&self) -> Option<MonoTime> {
        self.last_sync
    }

    /// Marks an input-triggered redraw as urgent so it is prioritized ahead of
    /// animation pacing while still obeying [`MAX_IN_FLIGHT_PER_OUTPUT`].
    pub fn mark_input_urgent(&mut self) {
        self.input_urgent = true;
    }

    /// Clears the urgent input flag once a commit is latched for compositing.
    pub fn clear_input_urgent(&mut self) {
        self.input_urgent = false;
    }

    /// Whether an input-triggered redraw is pending.
    pub const fn is_input_urgent(&self) -> bool {
        self.input_urgent
    }

    /// Updates the sliding compositing duration estimate (in nanoseconds).
    pub fn record_compose_duration(&mut self, elapsed_ns: u64) {
        let clamped = elapsed_ns.min(self.period_ns / 2);
        // Deterministic integer EWMA: 3/4 previous + 1/4 sample.
        self.comp_estimate_ns = (self
            .comp_estimate_ns
            .saturating_mul(3)
            .saturating_add(clamped))
            / 4;
    }

    /// Handles a `DisplayEvent::Vblank` notification at `time`.
    pub fn on_vblank(&mut self, time: MonoTime) {
        self.last_sync = Some(time);
        self.vblank_slot_consumed = false;
        if let SyncSourceKind::TeSignal { transfer_window_ns } = self.sync_source {
            self.te_window_end = Some(time.saturating_add_nanos(transfer_window_ns));
        }
    }

    /// Handles an explicit Tear-Effect (`TE`) pulse at `time` for command-mode panels.
    pub fn on_te_pulse(&mut self, time: MonoTime) {
        self.last_sync = Some(time);
        if let SyncSourceKind::TeSignal { transfer_window_ns } = self.sync_source {
            self.te_window_end = Some(time.saturating_add_nanos(transfer_window_ns));
        }
    }

    /// Arms or advances the software-timer tick at `now`. Returns `true` if a timer
    /// tick fired at or before `now`.
    pub fn poll_software_timer(
        &mut self,
        now: MonoTime,
        has_paced_clients: bool,
        has_damage: bool,
    ) -> bool {
        if !matches!(self.sync_source, SyncSourceKind::SoftwareTimer) {
            return false;
        }
        if !has_paced_clients && !has_damage {
            self.next_timer_due = None;
            self.timer_tick_open = false;
            return false;
        }
        match self.next_timer_due {
            None => {
                self.last_sync = Some(now);
                self.next_timer_due = Some(now.saturating_add_nanos(self.period_ns));
                self.timer_tick_open = true;
                true
            }
            Some(due) if now >= due => {
                self.last_sync = Some(now);
                let mut next = due.saturating_add_nanos(self.period_ns);
                while next <= now {
                    next = next.saturating_add_nanos(self.period_ns);
                }
                self.next_timer_due = Some(next);
                self.timer_tick_open = true;
                true
            }
            Some(_) => false,
        }
    }

    /// Consumes the active sync window once a device commit is issued.
    pub fn consume_sync_slot(&mut self, now: MonoTime) {
        self.input_urgent = false;
        match self.sync_source {
            SyncSourceKind::TeSignal { .. } => {
                self.te_window_end = None;
            }
            SyncSourceKind::SoftwareTimer => {
                self.timer_tick_open = false;
                if self.sync_gated && self.next_timer_due.is_none() {
                    self.next_timer_due = Some(now.saturating_add_nanos(self.period_ns));
                }
            }
            SyncSourceKind::Vblank => {
                self.vblank_slot_consumed = true;
            }
        }
    }

    /// Clears transient sync windows on device handover or reset.
    pub fn reset_transient(&mut self) {
        self.te_window_end = None;
        self.next_timer_due = None;
        self.timer_tick_open = false;
        self.vblank_slot_consumed = false;
        self.input_urgent = false;
    }

    /// Computes the compose start deadline before the next predicted vblank edge.
    pub fn next_vblank_compose_deadline(&self) -> Option<MonoTime> {
        let last = self.last_sync?;
        let next_sync = last.saturating_add_nanos(self.period_ns);
        let lead = self.comp_estimate_ns.saturating_add(self.safety_margin_ns);
        Some(MonoTime::from_nanos(
            next_sync.as_nanos().saturating_sub(lead),
        ))
    }

    /// Whether the output is eligible to latch and composite pending damage at `now`.
    ///
    /// `input_urgent` bypasses vblank and software-timer pacing waits, while `TeSignal`
    /// still enforces the panel's tear-effect transfer window to prevent mid-scanout tearing.
    pub fn can_latch_at(
        &self,
        now: MonoTime,
        has_in_flight: bool,
        has_pending_damage: bool,
    ) -> bool {
        if has_in_flight || !has_pending_damage {
            return false;
        }
        if !self.sync_gated {
            return true;
        }
        match self.sync_source {
            SyncSourceKind::Vblank => {
                if self.input_urgent {
                    true
                } else if self.vblank_slot_consumed {
                    false
                } else {
                    self.next_vblank_compose_deadline()
                        .is_some_and(|deadline| now >= deadline)
                }
            }
            SyncSourceKind::TeSignal { .. } => self
                .te_window_end
                .is_some_and(|window_end| now <= window_end),
            SyncSourceKind::SoftwareTimer => {
                self.input_urgent || self.timer_tick_open || self.next_timer_due.is_none()
            }
        }
    }

    /// Earliest future scheduling deadline for [`ServerLoop::next_deadline`](crate::ServerLoop::next_deadline).
    ///
    /// Returns `None` when idle (zero frames when idle).
    pub fn next_deadline(
        &self,
        now: MonoTime,
        has_in_flight: bool,
        has_pending_damage: bool,
        has_unfilled_paced_clients: bool,
    ) -> Option<MonoTime> {
        if has_in_flight {
            return None;
        }
        match self.sync_source {
            SyncSourceKind::Vblank => {
                if !self.sync_gated || !has_pending_damage || self.vblank_slot_consumed {
                    return None;
                }
                self.next_vblank_compose_deadline().filter(|&d| d > now)
            }
            SyncSourceKind::TeSignal { .. } => None,
            SyncSourceKind::SoftwareTimer => {
                if !has_pending_damage && !has_unfilled_paced_clients {
                    return None;
                }
                self.next_timer_due.filter(|&d| d > now)
            }
        }
    }

    /// Produces a strictly increasing `(target_time, interval_ns)` hint for
    /// `FrameCredit.Credit` events at `now`.
    pub fn next_credit_hint(&mut self, now: MonoTime) -> (u64, u64) {
        let base = self
            .last_sync
            .unwrap_or(now)
            .saturating_add_nanos(self.period_ns)
            .as_nanos();
        let target = if base > self.last_credit_target {
            base
        } else {
            self.last_credit_target.saturating_add(1)
        };
        self.last_credit_target = target;
        (target, self.period_ns)
    }
}

/// Hardware presentation fact flags that are valid only on device display drivers.
///
/// On host runs every flag must remain `false` (software-origin timing only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PresentationHardwareFlags {
    /// Timestamp came from a hardware display clock.
    pub hw_clock: bool,
    /// Completion was confirmed by hardware scan-out.
    pub hw_completion: bool,
    /// Client buffer was scanned out zero-copy.
    pub zero_copy: bool,
    /// Hardware vblank / media stream counter was attached.
    pub hw_msc: bool,
}

impl PresentationHardwareFlags {
    /// Host-only presentation flags: all device-only hardware facts absent.
    pub const HOST_NONE: Self = Self {
        hw_clock: false,
        hw_completion: false,
        zero_copy: false,
        hw_msc: false,
    };

    /// Whether any device-only hardware fact flag is set.
    pub const fn is_any_set(self) -> bool {
        self.hw_clock || self.hw_completion || self.zero_copy || self.hw_msc
    }
}

/// Error returned when a host presentation record attempts to claim device-only hardware facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostFeedbackError {
    /// Device-only hardware presentation flags cannot be set on host runs.
    HardwareFactsForbiddenOnHost,
}

/// Server-side record of a presentation feedback outcome produced on a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostPresentationRecord {
    /// Client surface commit sequence number.
    pub commit_seq: u64,
    /// Presentation timestamp (`Some` for `Presented`, `None` for `Discarded`).
    pub time: Option<MonoTime>,
    /// Input-to-presentation correlation trace identifier (`0` if unlinked).
    pub trace: u64,
    /// Whether the commit was discarded rather than presented.
    pub discarded: bool,
    /// Hardware flags (guaranteed [`PresentationHardwareFlags::HOST_NONE`] on host).
    pub hardware_flags: PresentationHardwareFlags,
}

impl HostPresentationRecord {
    /// Builds a validated host `Presented` record, rejecting any device-only hardware flags.
    pub const fn presented_on_host(
        commit_seq: u64,
        time: MonoTime,
        trace: u64,
        hardware_flags: PresentationHardwareFlags,
    ) -> Result<Self, HostFeedbackError> {
        if hardware_flags.is_any_set() {
            return Err(HostFeedbackError::HardwareFactsForbiddenOnHost);
        }
        Ok(Self {
            commit_seq,
            time: Some(time),
            trace,
            discarded: false,
            hardware_flags: PresentationHardwareFlags::HOST_NONE,
        })
    }

    /// Builds a validated host `Discarded` record, rejecting any device-only hardware flags.
    pub const fn discarded_on_host(
        commit_seq: u64,
        trace: u64,
        hardware_flags: PresentationHardwareFlags,
    ) -> Result<Self, HostFeedbackError> {
        if hardware_flags.is_any_set() {
            return Err(HostFeedbackError::HardwareFactsForbiddenOnHost);
        }
        Ok(Self {
            commit_seq,
            time: None,
            trace,
            discarded: true,
            hardware_flags: PresentationHardwareFlags::HOST_NONE,
        })
    }
}

/// Bounded pre-allocated ring buffer for validated [`HostPresentationRecord`] entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPresentationRing {
    capacity: usize,
    entries: Vec<Option<HostPresentationRecord>>,
    write_pos: usize,
    len: usize,
    dropped: u64,
}

impl HostPresentationRing {
    /// Creates a pre-allocated ring with `capacity` slots (`>= 1`).
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: vec![None; cap],
            write_pos: 0,
            len: 0,
            dropped: 0,
        }
    }

    /// Maximum number of retained records.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of currently stored records (`<= capacity`).
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the ring currently holds no records.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of oldest records overwritten due to ring wrap-around.
    pub const fn dropped_count(&self) -> u64 {
        self.dropped
    }

    /// Appends `record` without heap allocation, overwriting the oldest entry when full.
    #[inline]
    pub fn push(&mut self, record: HostPresentationRecord) {
        if let Some(slot) = self.entries.get_mut(self.write_pos) {
            *slot = Some(record);
        }
        self.write_pos = (self.write_pos + 1) % self.capacity;
        if self.len == self.capacity {
            self.dropped = self.dropped.saturating_add(1);
        } else {
            self.len += 1;
        }
    }

    /// Returns stored records in chronological (FIFO) order.
    pub fn snapshot(&self) -> Vec<HostPresentationRecord> {
        let mut out = Vec::with_capacity(self.len);
        let start = if self.len == self.capacity {
            self.write_pos
        } else {
            0
        };
        for offset in 0..self.len {
            let idx = (start + offset) % self.capacity;
            if let Some(Some(rec)) = self.entries.get(idx) {
                out.push(*rec);
            }
        }
        out
    }

    /// Drains all stored records in chronological order while retaining pre-allocated capacity.
    pub fn drain(&mut self) -> Vec<HostPresentationRecord> {
        let out = self.snapshot();
        self.entries.fill(None);
        self.write_pos = 0;
        self.len = 0;
        out
    }
}

impl Default for HostPresentationRing {
    fn default() -> Self {
        Self::new(DEFAULT_HOST_PRESENTATION_CAPACITY)
    }
}

/// Identifier of one of the three display-server trace points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TracePointKind {
    /// Input routing and key event delivery to the focused client.
    InputRoute,
    /// Compositing completion and `DisplayDevice::commit` submission.
    CompositeSubmit,
    /// Presentation completion or discard feedback emission.
    PresentationFeedback,
}

impl TracePointKind {
    /// Canonical dot-separated name matching the server trace point table.
    pub const fn name(self) -> &'static str {
        match self {
            Self::InputRoute => "server.input_route",
            Self::CompositeSubmit => "server.composite_submit",
            Self::PresentationFeedback => "server.presentation_feedback",
        }
    }
}

/// Static descriptor of one server trace point for 1-to-1 documentation verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TracePointDescriptor {
    /// Trace point kind.
    pub kind: TracePointKind,
    /// Canonical trace point name.
    pub name: &'static str,
    /// Clock domain recorded at this point.
    pub clock: &'static str,
    /// Correlation keys linking driver and session identifiers.
    pub correlation_key: &'static str,
    /// Pipeline stage and `trace: u64` wire field propagation.
    pub stage_and_trace: &'static str,
}

/// Complete list of the three display-server trace points.
pub const SERVER_TRACE_POINTS: [TracePointDescriptor; 3] = [
    TracePointDescriptor {
        kind: TracePointKind::InputRoute,
        name: "server.input_route",
        clock: "ServerHost::now() (MonoTime; host virtual clock in tests, device monotonic clock on target)",
        correlation_key: "input_device_index + InputRecord.time (driver input timestamp) + session_id + surface_id + focus_gen",
        stage_and_trace: "Input routing and key delivery; allocates non-zero monotonic trace: u64 on Keyboard.Key v2",
    },
    TracePointDescriptor {
        kind: TracePointKind::CompositeSubmit,
        name: "server.composite_submit",
        clock: "ServerHost::now() (MonoTime)",
        correlation_key: "display_index + OutputId + CommitId (returned by DisplayDevice::commit) + session_id + surface_id + commit_seq",
        stage_and_trace: "Compositing latch and DisplayDevice::commit submission; carries trace: u64 from Surface.Commit v2 (0 when not input-triggered)",
    },
    TracePointDescriptor {
        kind: TracePointKind::PresentationFeedback,
        name: "server.presentation_feedback",
        clock: "DisplayEvent::Completed.time (MonoTime; software-origin only on host) or ServerHost::now() on Discarded",
        correlation_key: "display_index + OutputId + CommitId (matched from DisplayEvent::Completed.commit, or None when discarded pre-commit) + session_id + surface_id + commit_seq",
        stage_and_trace: "Presentation completion or discard feedback emission; emits same trace: u64 on PresentationFeedback.Presented or PresentationFeedback.Discarded",
    },
];

/// Outcome detail stored in a [`TraceRecord`] at [`TracePointKind::PresentationFeedback`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TraceOutcome {
    /// Normal stage record or `Presented` feedback delivered.
    Normal,
    /// Commit was discarded (`PresentationFeedback.Discarded`).
    Discarded,
    /// Feedback delivery was dropped by outbound ordinary queue overflow.
    OverflowDropped,
}

/// Fixed-size zero-allocation record emitted into [`TraceRing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TraceRecord {
    /// Server trace point kind.
    pub point: TracePointKind,
    /// Server monotonic timestamp recorded at the point.
    pub time: MonoTime,
    /// Driver-origin timestamp (`InputRecord.time` for `InputRoute`; completion/commit time otherwise).
    pub driver_time: MonoTime,
    /// Correlation trace identifier propagated across input, commit, and feedback.
    pub trace: u64,
    /// Owning server session identifier.
    pub session_id: u64,
    /// Surface object identifier (`0` if none).
    pub surface_id: u32,
    /// Client surface commit sequence number (`0` for `InputRoute`).
    pub commit_seq: u64,
    /// Driver-side identifier (`input_device_index` for `InputRoute`, `CommitId.0` for commit/feedback).
    pub driver_id: u64,
    /// Output identifier (`0` for `InputRoute`).
    pub output_id: u32,
    /// Focus generation (`0` outside `InputRoute`).
    pub focus_gen: u64,
    /// Record outcome detail.
    pub outcome: TraceOutcome,
}

/// Bounded pre-allocated ring buffer for server trace records.
///
/// Tracing is disabled by default (`enabled == false`), avoiding writes and
/// performing zero heap allocation and zero string formatting on the hot path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceRing {
    enabled: bool,
    capacity: usize,
    entries: Vec<Option<TraceRecord>>,
    write_pos: usize,
    len: usize,
    dropped: u64,
}

impl TraceRing {
    /// Creates a new trace ring with `capacity` pre-allocated slots, disabled by default.
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            enabled: false,
            capacity: cap,
            entries: vec![None; cap],
            write_pos: 0,
            len: 0,
            dropped: 0,
        }
    }

    /// Whether trace recording is currently enabled.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Enables or disables trace recording without reallocating the ring buffer.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Maximum number of retained records.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of currently stored records (`<= capacity`).
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the ring currently holds no records.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of oldest records overwritten due to ring wrap-around.
    pub const fn dropped_count(&self) -> u64 {
        self.dropped
    }

    /// Clears stored records and dropped counter while retaining pre-allocated capacity.
    pub fn clear(&mut self) {
        self.entries.fill(None);
        self.write_pos = 0;
        self.len = 0;
        self.dropped = 0;
    }

    /// Appends `record` when tracing is enabled. Performs zero allocation and zero formatting.
    #[inline]
    pub fn record(&mut self, record: TraceRecord) {
        if !self.enabled {
            return;
        }
        if let Some(slot) = self.entries.get_mut(self.write_pos) {
            *slot = Some(record);
        }
        self.write_pos = (self.write_pos + 1) % self.capacity;
        if self.len == self.capacity {
            self.dropped = self.dropped.saturating_add(1);
        } else {
            self.len += 1;
        }
    }

    /// Returns stored records in chronological (FIFO) order.
    pub fn snapshot(&self) -> Vec<TraceRecord> {
        let mut out = Vec::with_capacity(self.len);
        let start = if self.len == self.capacity {
            self.write_pos
        } else {
            0
        };
        for offset in 0..self.len {
            let idx = (start + offset) % self.capacity;
            if let Some(Some(rec)) = self.entries.get(idx) {
                out.push(*rec);
            }
        }
        out
    }
}

impl Default for TraceRing {
    fn default() -> Self {
        Self::new(DEFAULT_TRACE_CAPACITY)
    }
}
