//! Single-threaded 4-priority server event loop.
//!
//! The rules are in `docs/architecture.md`: "Execution model" for priorities,
//! slices, rotation and the frame budget, "Minimal frame-buffer subset" for the
//! fallbacks when a display device lacks a capability, and "Holder handover" for
//! losing and regaining one.

use alloc::collections::BTreeMap;

use kosmo_compositor::{
    BudgetError, ComposeOptions, DEFAULT_FRAME_PERIOD_NS, FrameBuffer, FrameError,
    OutputFrameState, OutputScale, OutputTransform as CompositorTransform, SLICE_PX, SliceOutcome,
    ViewId, transform_and_scale_framebuffer,
};
use kosmo_focus::ReservedKey;
use kosmo_indicator::{OutputKey as IndicatorOutputKey, ShellHealth};
use kosmo_proto::{MAX_FRAME_V2, ObjectId, OutputTransform, ServerConfig, ShellStopOutcome};
use kosmo_scene::{OutputConfig, Rect, Size};
use kosmo_types::{BufferDesc, Damage, DamageRect, Epoch, MonoTime, PixelFormat, convert};
use kosmo_wm::WindowPolicy;

use crate::frame_schedule::{
    OutputScheduleState, SyncSourceKind, TraceOutcome, TracePointKind, TraceRecord, TraceRing,
};
use crate::input::{InputPipeline, PipelineAction};
use crate::keymap::{
    DEFAULT_CHECK_KEY, DEFAULT_STOP_KEY, DEFAULT_SWITCH_KEY, InputSettings, Keymap, KeymapError,
    host_us_keymap,
};
use crate::ports::{
    CommitId, ConnId, CopySource, DeviceEpoch, DeviceError, DisplayCapabilities, DisplayDevice,
    DisplayEvent, InputDevice, MAX_COMMIT_RECTS, OutputId, PanelPower, PeerId, PixelFormatSet,
    Scanout, ScanoutId, ScanoutRect, ServerHost, SessionTransport, StopError, StopId, StopPort,
    StopReport, TransportError,
};
use crate::session::{
    DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS, PendingOutputChange, PolicyTable, ReservedRecordOutcome,
    ServerCore, ServerInitError, ServerSessionId,
};

/// Maximum Priority-2 request frames dispatched per connection in one event-loop round.
pub const REQ_PER_ROUND: usize = kosmo_compositor::REQ_PER_ROUND;

/// Default opaque-black compositing background (`[0, 0, 0, 255]`).
pub const DEFAULT_BG: [u8; 4] = [0, 0, 0, 255];

/// Configuration for [`ServerLoop`].
#[derive(Clone, Debug)]
pub struct ServerLoopConfig {
    /// Base protocol configuration (`epoch`, `quotas`, fallback output dimensions).
    pub base_config: ServerConfig,
    /// Maximum concurrent open client sessions.
    pub max_sessions: usize,
    /// Seat-wide reserved keys (combined with per-device `info.reserved_keys`).
    pub reserved_keys: Vec<ReservedKey>,
    /// Keymap used for normal-key and layer resolution.
    pub keymap: Keymap,
    /// Seat-wide key repeat and long-press settings.
    pub input_settings: InputSettings,
    /// Background clear color (`Rgba8Premul`).
    pub bg_color: [u8; 4],
    /// Optional per-output synchronization source overrides (`index == output_idx`).
    /// When empty, outputs infer `Vblank` vs `SoftwareTimer` from `DisplayCapabilities`.
    pub output_sync_sources: Vec<SyncSourceKind>,
    /// When `true`, non-urgent commits pace strictly to each output's [`SyncSourceKind`].
    /// When `false` (default), idle damage latches immediately for baseline compatibility.
    pub sync_gated: bool,
    /// Height in pixels of the server-reserved top trusted presentation bar (`0` disables).
    pub trusted_bar_height: u32,
    /// Virtual-clock ping timeout for detecting an unresponsive graphical shell.
    pub shell_unresponsive_timeout_ns: u64,
    /// Virtual-clock interval for periodic server `Session.Ping` liveness probes
    /// sent to the active graphical shell (`0` disables automatic periodic pings).
    pub shell_ping_interval_ns: u64,
}

impl ServerLoopConfig {
    /// Sets the height in pixels of the top trusted presentation bar reserved on
    /// every output (`0` keeps trusted presentation disabled for compatibility).
    pub const fn with_trusted_bar_height(mut self, height: u32) -> Self {
        self.trusted_bar_height = height;
        self
    }

    /// Sets the virtual-clock timeout after which an unanswered shell ping marks
    /// the graphical shell unresponsive.
    pub const fn with_shell_unresponsive_timeout_ns(mut self, timeout_ns: u64) -> Self {
        self.shell_unresponsive_timeout_ns = timeout_ns;
        self
    }

    /// Enables periodic server `Session.Ping` probes to the active graphical
    /// shell every `interval_ns` nanoseconds (`0` disables automatic probing).
    pub const fn with_shell_ping_interval_ns(mut self, interval_ns: u64) -> Self {
        self.shell_ping_interval_ns = interval_ns;
        self
    }
}

impl Default for ServerLoopConfig {
    fn default() -> Self {
        Self {
            base_config: ServerConfig::v0_default(Epoch::new(1)),
            max_sessions: 16,
            reserved_keys: vec![
                ReservedKey {
                    usage: DEFAULT_STOP_KEY,
                    kind: kosmo_focus::ReservedKind::Stop,
                },
                ReservedKey {
                    usage: DEFAULT_CHECK_KEY,
                    kind: kosmo_focus::ReservedKind::System,
                },
                ReservedKey {
                    usage: DEFAULT_SWITCH_KEY,
                    kind: kosmo_focus::ReservedKind::System,
                },
            ],
            keymap: host_us_keymap(),
            input_settings: InputSettings::default(),
            bg_color: DEFAULT_BG,
            output_sync_sources: Vec::new(),
            sync_gated: false,
            trusted_bar_height: 0,
            shell_unresponsive_timeout_ns: DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS,
            shell_ping_interval_ns: 0,
        }
    }
}

impl ServerLoopConfig {
    /// Enables protocol v2 core (`Session`, `Surface`, `AppView`, `Seat`, `Keyboard`,
    /// `Popup`, `Clipboard`, `Output`, `FrameCredit`, `PresentationFeedback`) and
    /// privileged shell extension v2 (`ShellManager` v2, `ShellSurface` v2) negotiation
    /// while remaining compatible with v1 clients.
    pub fn with_protocol_v2(mut self) -> Self {
        let prev = self.base_config;
        let mut cfg = ServerConfig::v0_v2(prev.epoch);
        cfg.formats = prev.formats;
        cfg.output_width = prev.output_width;
        cfg.output_height = prev.output_height;
        cfg.supports_shell_extension = prev.supports_shell_extension;
        cfg.quotas = prev.quotas;
        self.base_config = cfg;
        self
    }

    /// Enables protocol v2 frame scheduling, presentation feedback, and traced keys/commits
    /// (`Session` v2, `Surface` v2, `Keyboard` v2, `FrameCredit` v1, `PresentationFeedback` v1)
    /// alongside the given synchronization source configuration.
    pub fn with_frame_scheduling(mut self, sync_source: SyncSourceKind, sync_gated: bool) -> Self {
        self.base_config.max_session_version = self.base_config.max_session_version.max(2);
        self.base_config.max_versions[0] = self.base_config.max_versions[0].max(2);
        self.base_config.max_versions[2] = self.base_config.max_versions[2].max(2);
        self.base_config.max_versions[5] = self.base_config.max_versions[5].max(2);
        self.base_config.max_v2_versions[3] = self.base_config.max_v2_versions[3].max(1);
        self.base_config.max_v2_versions[4] = self.base_config.max_v2_versions[4].max(1);
        self.output_sync_sources = vec![sync_source];
        self.sync_gated = sync_gated;
        self
    }

    /// Configures per-output synchronization sources and enables v2 frame/feedback interfaces.
    pub fn with_output_sync_sources(
        mut self,
        sources: Vec<SyncSourceKind>,
        sync_gated: bool,
    ) -> Self {
        self.base_config.max_session_version = self.base_config.max_session_version.max(2);
        self.base_config.max_versions[0] = self.base_config.max_versions[0].max(2);
        self.base_config.max_versions[2] = self.base_config.max_versions[2].max(2);
        self.base_config.max_versions[5] = self.base_config.max_versions[5].max(2);
        self.base_config.max_v2_versions[3] = self.base_config.max_v2_versions[3].max(1);
        self.base_config.max_v2_versions[4] = self.base_config.max_v2_versions[4].max(1);
        self.output_sync_sources = sources;
        self.sync_gated = sync_gated;
        self
    }
}

/// Error returned by [`ServerLoop::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerLoopError {
    /// No display outputs were exposed by `host.displays()`.
    NoOutputs,
    /// A display device returned invalid [`DisplayInfo`](crate::DisplayInfo).
    InvalidDisplayInfo {
        /// Index in `host.displays()`.
        display: usize,
        /// Validation error.
        error: DeviceError,
    },
    /// Allocating an initial scanout buffer failed.
    DisplayAllocFailed {
        /// Index in `host.displays()`.
        display: usize,
        /// Target output ID.
        output: OutputId,
        /// Device error.
        error: DeviceError,
    },
    /// Output mode has `refresh_mhz == 0` or unsupported scanout pixel format.
    UnsupportedMode {
        /// Index in `host.displays()`.
        display: usize,
        /// Target output ID.
        output: OutputId,
    },
    /// Frame budget construction failed.
    FrameBudget(BudgetError),
    /// Framebuffer allocation failed.
    FrameBuffer(FrameError),
    /// Input keymap/settings validation failed.
    Keymap(KeymapError),
    /// Underlying [`ServerCore`] initialization failed.
    ServerInit(ServerInitError),
}

impl From<BudgetError> for ServerLoopError {
    fn from(err: BudgetError) -> Self {
        Self::FrameBudget(err)
    }
}

impl From<FrameError> for ServerLoopError {
    fn from(err: FrameError) -> Self {
        Self::FrameBuffer(err)
    }
}

impl From<KeymapError> for ServerLoopError {
    fn from(err: KeymapError) -> Self {
        Self::Keymap(err)
    }
}

impl From<ServerInitError> for ServerLoopError {
    fn from(err: ServerInitError) -> Self {
        Self::ServerInit(err)
    }
}

/// Summary of work performed during a single [`ServerLoop::step_round`] call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoundReport {
    /// Priority-0 reserved records and stop-port reports processed.
    pub priority0_events: usize,
    /// Priority-1 key events, timer ticks, and display events processed.
    pub priority1_events: usize,
    /// Priority-2 inbound client request frames dispatched.
    pub priority2_frames: usize,
    /// Maximum Priority-2 frames dispatched for any single connection in this round.
    pub max_priority2_frames_per_conn: usize,
    /// Priority-3 client-buffer copy slices executed (`0` or `1`).
    pub priority3_copy_slices: usize,
    /// Priority-3 compositing slices executed (`0` or `1`).
    pub priority3_compose_slices: usize,
    /// Whether any event, connection, frame, or slice made progress.
    pub did_work: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanoutState {
    Free,
    ScanningOut,
    InFlight,
}

#[derive(Clone, Debug)]
struct ScanoutSlot {
    scanout: Scanout,
    state: ScanoutState,
    dirty: Damage,
}

#[derive(Clone, Debug)]
struct DisplayRuntime {
    epoch: DeviceEpoch,
    capabilities: DisplayCapabilities,
    held: bool,
    outputs: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrackedCommit {
    session: ServerSessionId,
    surface: ObjectId,
    commit_seq: u64,
    trace: u64,
}

#[derive(Clone, Debug)]
struct OutputRuntime {
    display_idx: Option<usize>,
    output_id: OutputId,
    logical_output_id: u32,
    scene_key: kosmo_scene::OutputKey,
    transform: CompositorTransform,
    scale: OutputScale,
    scanout_format: PixelFormat,
    scanouts: Vec<ScanoutSlot>,
    frame_state: OutputFrameState,
    schedule: OutputScheduleState,
    framebuffer: FrameBuffer,
    in_flight_commit: Option<(CommitId, usize)>,
    pending_commits: Vec<TrackedCommit>,
    compositing_commits: Vec<TrackedCommit>,
    in_flight_commits: Vec<TrackedCommit>,
    last_committed_scanout: Option<usize>,
    next_scanout_cursor: usize,
    next_frame_due: Option<MonoTime>,
    #[cfg(feature = "test-capture")]
    in_flight_capture_active: bool,
    #[cfg(feature = "test-capture")]
    committed_capture_active: bool,
}

fn is_output_held(displays: &[DisplayRuntime], out: &OutputRuntime) -> bool {
    match out.display_idx {
        Some(d_idx) => displays.get(d_idx).is_some_and(|d| d.held),
        None => true,
    }
}

fn output_has_vblank(displays: &[DisplayRuntime], out: &OutputRuntime) -> bool {
    match out.display_idx {
        Some(d_idx) => displays.get(d_idx).is_some_and(|d| d.capabilities.vblank),
        None => false,
    }
}

const fn proto_to_compositor_transform(transform: OutputTransform) -> CompositorTransform {
    match transform {
        OutputTransform::Normal => CompositorTransform::Normal,
        OutputTransform::Rotate90 => CompositorTransform::Rotate90,
        OutputTransform::Rotate180 => CompositorTransform::Rotate180,
        OutputTransform::Rotate270 => CompositorTransform::Rotate270,
    }
}

#[derive(Clone, Debug)]
struct LatchedCopyJob {
    session: ServerSessionId,
    surface: ObjectId,
    view_key: u64,
    buf_key: kosmo_surface::BufferKey,
    desc: BufferDesc,
    damage: Damage,
    commit_seq: u64,
    trace: u64,
    urgent: bool,
    rect_idx: usize,
    y_off: u32,
    x_off: u32,
    staging: Vec<u8>,
}

/// Single-threaded 4-priority display server event loop.
pub struct ServerLoop<P: WindowPolicy, M> {
    config: ServerLoopConfig,
    core: ServerCore<P>,
    input: InputPipeline,
    displays: Vec<DisplayRuntime>,
    outputs: Vec<OutputRuntime>,
    connections: BTreeMap<ConnId, ServerSessionId>,
    session_to_conn: BTreeMap<ServerSessionId, ConnId>,
    buffer_memories: BTreeMap<kosmo_surface::BufferKey, M>,
    stop_reports: Vec<StopReport>,
    stop_port_full_count: u64,
    rr_cursor: Option<ConnId>,
    copy_rr_cursor: usize,
    output_rr_cursor: usize,
    active_copy: Option<LatchedCopyJob>,
    pending_reclaim: Vec<ServerSessionId>,
    pending_deferred_replies: BTreeMap<ServerSessionId, Vec<u8>>,
    last_shell_ping_sent: Option<(ServerSessionId, MonoTime)>,
    shell_probe_blocked_since: Option<(ServerSessionId, MonoTime)>,
    last_loop_time: MonoTime,
}

impl<P: WindowPolicy, M> ServerLoop<P, M> {
    /// Constructs a [`ServerLoop`] from `host`'s initial displays and inputs.
    pub fn new<H>(
        mut config: ServerLoopConfig,
        policy_table: PolicyTable,
        policy: P,
        host: &mut H,
    ) -> Result<Self, ServerLoopError>
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        config.input_settings.validate()?;

        let input_infos: Vec<_> = host.inputs().iter().map(InputDevice::info).collect();
        let mut merged_reserved_map = BTreeMap::new();
        for rk in &config.reserved_keys {
            merged_reserved_map.entry(rk.usage).or_insert(rk.kind);
        }
        for info in &input_infos {
            for rk in &info.reserved_keys {
                merged_reserved_map.entry(rk.usage).or_insert(rk.kind);
            }
        }
        let merged_reserved: Vec<ReservedKey> = merged_reserved_map
            .into_iter()
            .map(|(usage, kind)| ReservedKey { usage, kind })
            .collect();

        let input = InputPipeline::new(
            config.keymap.clone(),
            config.input_settings,
            &merged_reserved,
            &input_infos,
        )?;

        let mut displays_rt = Vec::new();
        let mut outputs_rt = Vec::new();
        let mut output_sizes = Vec::new();

        for (d_idx, display) in host.displays_mut().iter_mut().enumerate() {
            let info = display.info();
            if let Err(error) = info.validate() {
                return Err(ServerLoopError::InvalidDisplayInfo {
                    display: d_idx,
                    error,
                });
            }
            let mut disp_out_indices = Vec::with_capacity(info.outputs.len());
            for out_info in &info.outputs {
                let out_idx = outputs_rt.len();
                let scene_key = kosmo_scene::OutputKey::new(out_idx as u64);
                let scanout_format = pick_scanout_format(out_info.formats).ok_or(
                    ServerLoopError::UnsupportedMode {
                        display: d_idx,
                        output: out_info.id,
                    },
                )?;
                let period_ns =
                    out_info
                        .mode
                        .frame_period_ns()
                        .ok_or(ServerLoopError::UnsupportedMode {
                            display: d_idx,
                            output: out_info.id,
                        })?;
                let framebuffer =
                    FrameBuffer::new_opaque_black(out_info.mode.width, out_info.mode.height)?;
                let scanouts = alloc_initial_scanouts(
                    display,
                    d_idx,
                    out_info.id,
                    scanout_format,
                    info.capabilities.max_scanouts,
                    framebuffer.desc(),
                )?;
                let frame_state = OutputFrameState::new(framebuffer.desc(), period_ns)?;
                let sync_source = config.output_sync_sources.get(out_idx).copied().unwrap_or(
                    if info.capabilities.vblank {
                        SyncSourceKind::Vblank
                    } else {
                        SyncSourceKind::SoftwareTimer
                    },
                );
                let schedule = OutputScheduleState::new(sync_source, period_ns, config.sync_gated);
                output_sizes.push(Size::new(out_info.mode.width, out_info.mode.height));
                outputs_rt.push(OutputRuntime {
                    display_idx: Some(d_idx),
                    output_id: out_info.id,
                    logical_output_id: out_idx as u32,
                    scene_key,
                    transform: CompositorTransform::Normal,
                    scale: OutputScale::IDENTITY,
                    scanout_format,
                    scanouts,
                    frame_state,
                    schedule,
                    framebuffer,
                    in_flight_commit: None,
                    pending_commits: Vec::new(),
                    compositing_commits: Vec::new(),
                    in_flight_commits: Vec::new(),
                    last_committed_scanout: None,
                    next_scanout_cursor: 0,
                    next_frame_due: None,
                    #[cfg(feature = "test-capture")]
                    in_flight_capture_active: false,
                    #[cfg(feature = "test-capture")]
                    committed_capture_active: false,
                });
                disp_out_indices.push(out_idx);
            }
            displays_rt.push(DisplayRuntime {
                epoch: info.epoch,
                capabilities: info.capabilities,
                held: true,
                outputs: disp_out_indices,
            });
        }

        if output_sizes.is_empty() {
            return Err(ServerLoopError::NoOutputs);
        }

        if let Some(first) = output_sizes.first() {
            config.base_config.output_width = first.width;
            config.base_config.output_height = first.height;
        }

        let mut output_configs = Vec::with_capacity(output_sizes.len());
        for (idx, &size) in output_sizes.iter().enumerate() {
            let reserved = if config.trusted_bar_height > 0 {
                if config.trusted_bar_height >= size.height {
                    return Err(ServerLoopError::ServerInit(ServerInitError::Scene(
                        kosmo_scene::ConfigError::ReservedAreaOutsideOutput(
                            kosmo_scene::OutputKey::new(idx as u64),
                        ),
                    )));
                }
                Some(Rect::new(0, 0, size.width, config.trusted_bar_height))
            } else {
                None
            };
            output_configs.push(OutputConfig::new(size, reserved));
        }

        let mut core = ServerCore::new_with_output_configs(
            config.base_config,
            &output_configs,
            config.max_sessions,
            &merged_reserved,
            policy_table,
            policy,
        )?;
        for (out_idx, out_rt) in outputs_rt.iter().enumerate() {
            if let Some(d_idx) = out_rt.display_idx
                && let Some(disp) = host.displays().get(d_idx)
                && let Some(oinfo) = disp
                    .info()
                    .outputs
                    .iter()
                    .find(|o| o.id == out_rt.output_id)
            {
                core.set_output_refresh_millihz(out_idx as u32, oinfo.mode.refresh_mhz);
            }
        }
        core.set_shell_unresponsive_timeout_ns(config.shell_unresponsive_timeout_ns);

        Ok(Self {
            config,
            core,
            input,
            displays: displays_rt,
            outputs: outputs_rt,
            connections: BTreeMap::new(),
            session_to_conn: BTreeMap::new(),
            buffer_memories: BTreeMap::new(),
            stop_reports: Vec::new(),
            stop_port_full_count: 0,
            rr_cursor: None,
            copy_rr_cursor: 0,
            output_rr_cursor: 0,
            active_copy: None,
            pending_reclaim: Vec::new(),
            pending_deferred_replies: BTreeMap::new(),
            last_shell_ping_sent: None,
            shell_probe_blocked_since: None,
            last_loop_time: host.now(),
        })
    }

    /// Read-only access to the inner [`ServerCore`].
    pub const fn core(&self) -> &ServerCore<P> {
        &self.core
    }

    /// Mutable access to the inner [`ServerCore`].
    pub const fn core_mut(&mut self) -> &mut ServerCore<P> {
        &mut self.core
    }

    /// Read-only access to the [`InputPipeline`].
    pub const fn input(&self) -> &InputPipeline {
        &self.input
    }

    /// Accumulated stop-port reports drained from [`StopPort::take_reports`].
    pub fn stop_reports(&self) -> &[StopReport] {
        &self.stop_reports
    }

    /// Number of times [`StopPort::request`] returned [`StopError::Full`].
    pub const fn stop_port_full_count(&self) -> u64 {
        self.stop_port_full_count
    }

    /// Number of configured outputs across all displays.
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// Read-only access to output `index`'s [`OutputFrameState`].
    pub fn output_frame_state(&self, index: usize) -> Option<&OutputFrameState> {
        self.outputs.get(index).map(|o| &o.frame_state)
    }

    /// Read-only access to output `index`'s [`FrameBuffer`].
    pub fn output_framebuffer(&self, index: usize) -> Option<&FrameBuffer> {
        self.outputs.get(index).map(|o| &o.framebuffer)
    }

    /// Whether display device `display_idx` is currently held by the server.
    pub fn is_display_held(&self, display_idx: usize) -> bool {
        self.displays.get(display_idx).is_some_and(|d| d.held)
    }

    /// Current observed [`DeviceEpoch`] of display device `display_idx`.
    pub fn display_epoch(&self, display_idx: usize) -> Option<DeviceEpoch> {
        self.displays.get(display_idx).map(|d| d.epoch)
    }

    /// Number of active transport connections.
    pub fn live_connection_count(&self) -> usize {
        self.connections.len()
    }

    /// Number of retained client memory-object handles.
    pub fn buffer_memory_count(&self) -> usize {
        self.buffer_memories.len()
    }

    /// Byte length of the in-flight copy staging buffer (`0` when idle).
    pub fn active_copy_staging_bytes(&self) -> usize {
        self.active_copy.as_ref().map_or(0, |job| job.staging.len())
    }

    /// Current Priority-2 round-robin starting-connection cursor.
    pub const fn rr_cursor(&self) -> Option<ConnId> {
        self.rr_cursor
    }

    /// Optionally enqueues a `Session.Ping` stamped at `now` for `peer`, flushes
    /// its outbound queue when connected, and returns `(sent, pending_count, oldest_age_ns)`.
    /// Returns `None` if no live session is registered for `peer` or if flushing
    /// detects a disconnected transport and closes the session.
    pub fn ping_peer<H>(
        &mut self,
        peer: PeerId,
        now: MonoTime,
        send: bool,
        host: &mut H,
    ) -> Option<(bool, usize, u64)>
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let sess = self.core.session_by_peer(peer)?;
        if sess.is_closed() {
            return None;
        }
        let sess_id = sess.id();
        let sent = if send {
            let ok = self.core.send_ping_at(sess_id, now);
            if ok && let Some(&conn) = self.session_to_conn.get(&sess_id) {
                let prev_gen = self.core.focus_generation();
                let dead = self.flush_session_outbound(sess_id, conn, host.transport_mut());
                if dead {
                    self.core.close_session(sess_id);
                    self.abort_active_copy_for(sess_id);
                    self.pending_deferred_replies.remove(&sess_id);
                    // Defer map entry reclamation to the next event-loop round so
                    // immediate post-ping inspection can still observe the closed state.
                    self.pending_reclaim.push(sess_id);
                    host.transport_mut().close(conn);
                    self.connections.remove(&conn);
                    self.session_to_conn.remove(&sess_id);
                    self.drop_pending_memories(host.transport_mut());
                    if self.core.focus_generation() != prev_gen {
                        self.input.on_focus_changed();
                    }
                    return None;
                }
            }
            ok
        } else {
            false
        };
        let (pending_count, oldest_age_ns) = self.core.pending_ping_status(sess_id, now)?;
        let _ = self.core.refresh_shell_health(now);
        Some((sent, pending_count, oldest_age_ns))
    }

    /// Broadcasts a reserved `Session.Lost(epoch)` event to all open,
    /// not-yet-notified v2+ sessions and flushes outbound frames for every live
    /// connection.
    ///
    /// Returns the number of sessions onto which `Session.Lost` was enqueued
    /// (including any connection subsequently found dead and reclaimed during
    /// outbound flush), or `0` when `epoch.get() == 0`, `epoch != core.epoch()`,
    /// or no eligible v2+ session exists.
    pub fn broadcast_session_lost<H>(&mut self, epoch: Epoch, host: &mut H) -> usize
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let notified = self.core.broadcast_session_lost(epoch);
        if notified == 0 {
            return 0;
        }
        let pairs: Vec<(ServerSessionId, ConnId)> = self
            .session_to_conn
            .iter()
            .map(|(&sess_id, &conn)| (sess_id, conn))
            .collect();
        let prev_gen = self.core.focus_generation();
        let mut closed_any = false;
        for (sess_id, conn) in pairs {
            let dead = self.flush_session_outbound(sess_id, conn, host.transport_mut());
            if dead {
                self.core.close_session(sess_id);
                self.abort_active_copy_for(sess_id);
                self.pending_deferred_replies.remove(&sess_id);
                self.pending_reclaim.push(sess_id);
                host.transport_mut().close(conn);
                self.connections.remove(&conn);
                self.session_to_conn.remove(&sess_id);
                closed_any = true;
            }
        }
        if closed_any {
            self.drop_pending_memories(host.transport_mut());
            if self.core.focus_generation() != prev_gen {
                self.input.on_focus_changed();
            }
        }
        notified
    }

    /// Triggers the server-side degraded stop control when the graphical shell
    /// is unresponsive, submitting a Priority-0 [`StopRequest`](crate::StopRequest)
    /// directly to [`StopPort`] for the active foreground application.
    pub fn trigger_degraded_stop<H>(&mut self, host: &mut H) -> Result<Option<StopId>, StopError>
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let Some(req) = self.core.trigger_degraded_stop() else {
            return Ok(None);
        };
        match host.stop_port_mut().request(req) {
            Ok(id) => Ok(Some(id)),
            Err(StopError::Full) => {
                self.stop_port_full_count = self.stop_port_full_count.saturating_add(1);
                Err(StopError::Full)
            }
            Err(err) => Err(err),
        }
    }

    /// Triggers the server-side degraded application switch control when the
    /// graphical shell is unresponsive, cycling focus and foreground via
    /// [`WindowPolicy`] and flushing resulting keyboard focus events.
    pub fn trigger_degraded_switch<H>(&mut self, host: &mut H) -> bool
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let prev_gen = self.core.focus_generation();
        let switched = self.core.trigger_degraded_switch(host.now());
        if self.core.focus_generation() != prev_gen {
            self.input.on_focus_changed();
        }
        if switched {
            self.flush_all_outbound(host);
        }
        switched
    }

    /// Sets panel power on `output_index`, obeying `SB10` (`!panel_power` is a no-op).
    pub fn set_output_power<D: DisplayDevice>(
        &self,
        displays: &mut [D],
        output_index: usize,
        power: PanelPower,
    ) -> Result<(), DeviceError> {
        let Some(out) = self.outputs.get(output_index) else {
            return Err(DeviceError::InvalidArgument);
        };
        let Some(d_idx) = out.display_idx else {
            return Ok(());
        };
        let Some(disp_rt) = self.displays.get(d_idx) else {
            return Err(DeviceError::InvalidArgument);
        };
        if !disp_rt.capabilities.panel_power {
            return Ok(());
        }
        let Some(dev) = displays.get_mut(d_idx) else {
            return Err(DeviceError::InvalidArgument);
        };
        dev.set_power(out.output_id, power)
    }

    /// Returns the monotonic logical output IDs of all live outputs currently hosted by the loop.
    pub fn live_output_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.outputs.iter().map(|o| o.logical_output_id).collect();
        ids.sort_unstable();
        ids
    }

    /// Maps a server-global logical `output_id` to its backing device
    /// `(display_idx, OutputId)`, or `None` for server-hosted virtual outputs
    /// (or unknown IDs).
    pub fn device_backing_for_logical_output(
        &self,
        logical_output_id: u32,
    ) -> Option<(usize, OutputId)> {
        let out = self
            .outputs
            .iter()
            .find(|o| o.logical_output_id == logical_output_id)?;
        Some((out.display_idx?, out.output_id))
    }

    /// Reads back the composited `Rgba8Premul` framebuffer for logical output `output_id`,
    /// applying its configured transform and scale when non-identity.
    pub fn read_back_output(&self, output_id: u32) -> Option<(BufferDesc, Vec<u8>)> {
        let out = self
            .outputs
            .iter()
            .find(|o| o.logical_output_id == output_id)?;
        if out.transform.is_identity() && out.scale.is_identity() {
            Some((out.framebuffer.desc(), out.framebuffer.bytes().to_vec()))
        } else {
            let projected =
                transform_and_scale_framebuffer(&out.framebuffer, out.transform, out.scale).ok()?;
            Some((projected.desc(), projected.into_bytes()))
        }
    }

    /// Reads back the logical top reserved trusted-presentation strip of logical output `output_id`.
    pub fn read_back_output_strip(&self, output_id: u32) -> Option<(BufferDesc, Vec<u8>)> {
        let out = self
            .outputs
            .iter()
            .find(|o| o.logical_output_id == output_id)?;
        let reserved = self
            .core
            .indicator()
            .output_rect(IndicatorOutputKey::new(u64::from(output_id)))?;
        let fb_desc = out.framebuffer.desc();
        let w = reserved.width.min(fb_desc.width());
        let h = reserved.height.min(fb_desc.height());
        let stride = w.checked_mul(4)?;
        let desc = BufferDesc::new(w, h, stride, PixelFormat::Rgba8Premul).ok()?;
        let total = usize::try_from(desc.byte_len()).ok()?;
        let mut bytes = vec![0_u8; total];
        let src = out.framebuffer.bytes();
        let src_stride = fb_desc.stride() as usize;
        let dst_stride = stride as usize;
        for y in 0..(h as usize) {
            let s0 = (reserved.y as usize + y) * src_stride + (reserved.x as usize) * 4;
            let d0 = y * dst_stride;
            if let (Some(sr), Some(dr)) = (
                src.get(s0..s0 + dst_stride),
                bytes.get_mut(d0..d0 + dst_stride),
            ) {
                dr.copy_from_slice(sr);
            }
        }
        Some((desc, bytes))
    }

    /// Enables or disables recording into the bounded server [`TraceRing`].
    pub fn set_trace_enabled(&mut self, enabled: bool) {
        self.core.set_trace_enabled(enabled);
    }

    /// Read-only view of the bounded server [`TraceRing`].
    pub const fn trace_ring(&self) -> &TraceRing {
        self.core.trace_ring()
    }

    /// Mutable access to the bounded server [`TraceRing`].
    pub fn trace_ring_mut(&mut self) -> &mut TraceRing {
        self.core.trace_ring_mut()
    }

    /// Configured [`SyncSourceKind`] for `output_index`, if valid.
    pub fn output_sync_source(&self, output_index: usize) -> Option<SyncSourceKind> {
        self.outputs
            .get(output_index)
            .map(|o| o.schedule.sync_source())
    }

    /// Whether `output_index` currently has an in-flight `DisplayDevice::commit`.
    pub fn output_has_in_flight_commit(&self, output_index: usize) -> bool {
        self.outputs
            .get(output_index)
            .is_some_and(|o| o.in_flight_commit.is_some())
    }

    /// Returns the index of the first currently held output (dynamic primary output).
    fn primary_held_output_index(&self) -> Option<usize> {
        self.outputs
            .iter()
            .position(|o| is_output_held(&self.displays, o))
    }

    /// Delivers a simulated Tear-Effect (`TE`) pulse at `now` for command-mode `output_index`,
    /// opening its transfer window and emitting `FrameCredit.Credit` to paced clients on it.
    pub fn notify_te_pulse(&mut self, output_index: usize, now: MonoTime) -> usize {
        let primary = self.primary_held_output_index();
        let Some((scene_key, target_time, interval_ns)) =
            self.outputs.get_mut(output_index).map(|out| {
                out.schedule.on_te_pulse(now);
                let (t, interval) = out.schedule.next_credit_hint(now);
                (out.scene_key, t, interval)
            })
        else {
            return 0;
        };
        self.core.emit_frame_credits_for_output(
            scene_key,
            primary == Some(output_index),
            target_time,
            interval_ns,
        )
    }

    /// Reads back pixels for an authorized test-only capture session on
    /// `output_idx`.
    ///
    /// Enforces monotonic host clock parity (`now >= last_loop_time`),
    /// ownership verification before mandatory `Tick`, a quiescent committed
    /// scanout frame that has already presented `CaptureActive` inside the
    /// output's reserved trusted strip, and strict target isolation:
    /// - `AllOutputs` / `Output` reads the committed output framebuffer and
    ///   overwrites every placed uncapturable surface rectangle with
    ///   [`CAPTURE_SUBSTITUTE_RGBA`](crate::CAPTURE_SUBSTITUTE_RGBA) while
    ///   leaving the reserved strip untouched;
    /// - `Surface` reads solely from that target surface's sealed private copy
    ///   clipped to its placed dimensions (replacing all pixels with
    ///   `CAPTURE_SUBSTITUTE_RGBA` if marked uncapturable), never disclosing
    ///   other sessions or shell pixels.
    #[cfg(feature = "test-capture")]
    pub fn read_back_capture(
        &mut self,
        caller: ServerSessionId,
        capture_id: kosmo_capture::CaptureId,
        output_idx: usize,
        now: MonoTime,
    ) -> Result<(BufferDesc, Vec<u8>), crate::CaptureError> {
        let scene_key = self
            .outputs
            .get(output_idx)
            .ok_or(crate::CaptureError::OutputNotFound)?
            .scene_key;
        if now < self.last_loop_time {
            return Err(crate::CaptureError::TimeRegressed);
        }
        let plan = self
            .core
            .authorize_capture_readback(caller, capture_id, scene_key, now)?;
        let out = self
            .outputs
            .get(output_idx)
            .ok_or(crate::CaptureError::OutputNotFound)?;
        let disp_held = is_output_held(&self.displays, out);
        let output_dirty = self.active_copy.is_some()
            || !self.core.pending_commit_targets().is_empty()
            || out.frame_state.has_in_flight()
            || out.frame_state.has_pending_damage()
            || out.in_flight_commit.is_some()
            || self.core.has_scene_dirty_output(scene_key)
            || self.core.has_indicator_dirty_output(scene_key);
        if output_dirty || !disp_held || !out.committed_capture_active {
            return Err(crate::CaptureError::NoCommittedFrame);
        }

        match plan {
            crate::session::CaptureReadbackPlan::Output {
                mask_rects,
                reserved_rect,
            } => {
                let desc = out.framebuffer.desc();
                let mut bytes = out.framebuffer.bytes().to_vec();
                crate::capture_gate::apply_uncapturable_mask(
                    desc,
                    &mut bytes,
                    &mask_rects,
                    Some(reserved_rect),
                );
                Ok((desc, bytes))
            }
            crate::session::CaptureReadbackPlan::Surface {
                view_id,
                width,
                height,
                is_uncapturable,
            } => {
                let copy = self
                    .core
                    .private_copies()
                    .get(view_id)
                    .ok_or(crate::CaptureError::NoCommittedFrame)?;
                let copy_desc = copy.desc();
                let out_w = width.min(copy_desc.width());
                let out_h = height.min(copy_desc.height());
                let stride = out_w
                    .checked_mul(4)
                    .ok_or(crate::CaptureError::NoCommittedFrame)?;
                let desc = BufferDesc::new(out_w, out_h, stride, PixelFormat::Rgba8Premul)
                    .map_err(|_| crate::CaptureError::NoCommittedFrame)?;
                let total_bytes = (stride as usize)
                    .checked_mul(out_h as usize)
                    .ok_or(crate::CaptureError::NoCommittedFrame)?;
                let mut bytes = vec![0_u8; total_bytes];
                if is_uncapturable {
                    for px in bytes.as_chunks_mut::<4>().0 {
                        *px = crate::CAPTURE_SUBSTITUTE_RGBA;
                    }
                } else {
                    let src = copy.bytes();
                    let src_stride = copy_desc.stride() as usize;
                    let dst_stride = stride as usize;
                    for y in 0..(out_h as usize) {
                        let s0 = y.saturating_mul(src_stride);
                        let d0 = y.saturating_mul(dst_stride);
                        if let (Some(src_row), Some(dst_row)) = (
                            s0.checked_add(dst_stride).and_then(|s1| src.get(s0..s1)),
                            d0.checked_add(dst_stride)
                                .and_then(|d1| bytes.get_mut(d0..d1)),
                        ) {
                            dst_row.copy_from_slice(src_row);
                        }
                    }
                }
                Ok((desc, bytes))
            }
        }
    }

    /// Earliest scheduled deadline across input timers, active output schedules,
    /// active `!vblank` frame budgets, and configured periodic shell liveness probes.
    pub fn next_deadline(&self, now: MonoTime) -> Option<MonoTime> {
        let input_due = self.input.next_timer_deadline();
        let primary = self.primary_held_output_index();
        let frame_due = self
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(out_idx, o)| {
                let has_in_flight =
                    o.in_flight_commit.is_some() || o.frame_state.is_device_commit_pending();
                let has_damage =
                    o.frame_state.has_pending_damage() || o.frame_state.has_in_flight();
                let has_unfilled_paced = self
                    .core
                    .has_unfilled_paced_clients_on_output(o.scene_key, primary == Some(out_idx));
                let sched_due =
                    o.schedule
                        .next_deadline(now, has_in_flight, has_damage, has_unfilled_paced);
                let legacy_due = (!output_has_vblank(&self.displays, o)
                    && o.in_flight_commit.is_none()
                    && has_damage)
                    .then_some(o.next_frame_due)
                    .flatten()
                    .filter(|&due| due > now);
                match (sched_due, legacy_due) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            })
            .min();
        let shell_ping_due = if self.config.shell_ping_interval_ns > 0 {
            self.core
                .active_shell_session()
                .filter(|&sess| self.core.is_session_established(sess))
                .and_then(|shell_sess| {
                    let blocked_at = self
                        .shell_probe_blocked_since
                        .filter(|&(sess, _)| sess == shell_sess)
                        .map(|(_, at)| at);
                    let earliest_probe =
                        match (self.core.oldest_timed_ping_sent_at(shell_sess), blocked_at) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (Some(a), None) => Some(a),
                            (None, Some(b)) => Some(b),
                            (None, None) => None,
                        };
                    if let Some(sent_at) = earliest_probe {
                        if self.core.shell_health() == ShellHealth::Healthy {
                            let due = sent_at
                                .saturating_add_nanos(self.core.shell_unresponsive_timeout_ns());
                            (due > now).then_some(due)
                        } else {
                            None
                        }
                    } else {
                        self.last_shell_ping_sent
                            .filter(|&(sess, _)| sess == shell_sess)
                            .and_then(|(_, last_at)| {
                                let due = last_at
                                    .saturating_add_nanos(self.config.shell_ping_interval_ns);
                                (due > now).then_some(due)
                            })
                    }
                })
        } else {
            None
        };
        #[cfg(feature = "test-capture")]
        let capture_due = self.core.next_capture_expiry(now);
        #[cfg(not(feature = "test-capture"))]
        let capture_due: Option<MonoTime> = None;
        let clipboard_due = self.core.next_clipboard_timeout(now);
        [
            input_due,
            frame_due,
            shell_ping_due,
            capture_due,
            clipboard_due,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Runs [`Self::step_round`] until a round reports `did_work == false` or `max_rounds` is reached.
    /// Returns the number of rounds executed that performed work.
    pub fn run_until_idle<H>(&mut self, host: &mut H, max_rounds: usize) -> usize
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        for round in 0..max_rounds {
            let report = self.step_round(host);
            if !report.did_work {
                return round;
            }
        }
        max_rounds
    }

    /// Executes one full 4-priority round of the server event loop.
    pub fn step_round<H>(&mut self, host: &mut H) -> RoundReport
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let mut report = RoundReport::default();
        let loop_now = host.now();
        if loop_now > self.last_loop_time {
            self.last_loop_time = loop_now;
        }
        #[cfg(feature = "test-capture")]
        {
            let _ = self.core.tick_capture(loop_now);
        }
        let _ = self.core.tick_clipboard_timeouts(loop_now);

        // Priority 0 & 1 drain at start of round.
        self.drain_priority_0_and_1(host, &mut report);

        // Priority 2: accept/end connections, flush outbound, round-robin client requests.
        self.run_priority_2(host, &mut report);

        // Emit periodic liveness ping to the active graphical shell when configured,
        // then evaluate shell health against the virtual clock before compositing.
        self.maybe_send_periodic_shell_ping(host, &mut report);
        let blocked_since = self
            .shell_probe_blocked_since
            .and_then(|(sess, at)| (self.core.active_shell_session() == Some(sess)).then_some(at));
        let _ = self
            .core
            .refresh_shell_health_with_blocked(host.now(), blocked_since);
        let _ = self.core.refresh_view_liveness(host.now());

        // Priority 3: at most 1 copy slice OR 1 composite slice.
        self.run_priority_3(host, &mut report);

        // Final outbound flush & memory drops.
        self.flush_all_outbound(host);
        self.drop_pending_memories(host.transport_mut());

        report
    }

    fn maybe_send_periodic_shell_ping<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let interval = self.config.shell_ping_interval_ns;
        if interval == 0 {
            return;
        }
        let Some(shell_sess) = self.core.active_shell_session() else {
            self.last_shell_ping_sent = None;
            self.shell_probe_blocked_since = None;
            return;
        };
        if !self.core.is_session_established(shell_sess) {
            return;
        }
        if self
            .last_shell_ping_sent
            .is_some_and(|(sess, _)| sess != shell_sess)
        {
            self.last_shell_ping_sent = None;
        }
        if self
            .shell_probe_blocked_since
            .is_some_and(|(sess, _)| sess != shell_sess)
        {
            self.shell_probe_blocked_since = None;
        }
        if self.core.oldest_timed_ping_sent_at(shell_sess).is_some() {
            return;
        }
        let now = host.now();
        let Some((_, last_at)) = self.last_shell_ping_sent else {
            // Anchor the periodic probe clock when an established shell session is first observed.
            self.last_shell_ping_sent = Some((shell_sess, now));
            return;
        };
        if now.as_nanos().saturating_sub(last_at.as_nanos()) < interval {
            return;
        }
        let effective_sent = self
            .shell_probe_blocked_since
            .filter(|&(sess, _)| sess == shell_sess)
            .map_or(now, |(_, at)| at);
        if !self.core.send_ping_at(shell_sess, effective_sent) {
            // Record the earliest blocked probe timestamp so a frozen shell
            // whose ordinary queue is full or overflowed still times out cleanly.
            self.shell_probe_blocked_since
                .get_or_insert((shell_sess, now));
            return;
        }
        self.shell_probe_blocked_since = None;
        self.last_shell_ping_sent = Some((shell_sess, now));
        report.did_work = true;
        if let Some(&conn) = self.session_to_conn.get(&shell_sess) {
            let prev_gen = self.core.focus_generation();
            let dead = self.flush_session_outbound(shell_sess, conn, host.transport_mut());
            if dead {
                self.core.close_session(shell_sess);
                self.abort_active_copy_for(shell_sess);
                self.pending_deferred_replies.remove(&shell_sess);
                self.pending_reclaim.push(shell_sess);
                host.transport_mut().close(conn);
                self.connections.remove(&conn);
                self.session_to_conn.remove(&shell_sess);
                self.drop_pending_memories(host.transport_mut());
                if self.core.focus_generation() != prev_gen {
                    self.input.on_focus_changed();
                }
                self.last_shell_ping_sent = None;
                self.shell_probe_blocked_since = None;
            }
        }
    }

    fn drain_priority_0_and_1<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let now = host.now();
        self.core.set_trace_now(now);
        let mut cur_focus_gen = self.core.focus_generation();
        let parts = host.parts_mut();

        let mut actions = Vec::new();
        self.input.poll_devices(parts.inputs, now, &mut actions);
        for action in actions {
            report.did_work = true;
            match action {
                PipelineAction::ReservedRecord {
                    instance: _,
                    record,
                } => {
                    report.priority0_events = report.priority0_events.saturating_add(1);
                    if let ReservedRecordOutcome::Stop(req) =
                        self.core.handle_reserved_record(record, now)
                        && let Err(StopError::Full) = parts.stop_port.request(req)
                    {
                        self.stop_port_full_count = self.stop_port_full_count.saturating_add(1);
                    }
                    let next_gen = self.core.focus_generation();
                    if next_gen != cur_focus_gen {
                        self.input.on_focus_changed();
                        cur_focus_gen = next_gen;
                    }
                }
                PipelineAction::KeyEvent { instance, event } => {
                    report.priority1_events = report.priority1_events.saturating_add(1);
                    let _ = self.core.send_key_traced(event, now, instance);
                    let next_gen = self.core.focus_generation();
                    if next_gen != cur_focus_gen {
                        self.input.on_focus_changed();
                        cur_focus_gen = next_gen;
                    }
                }
            }
        }

        let mut reports = Vec::new();
        let stop_cnt = parts.stop_port.take_reports(&mut reports);
        if stop_cnt > 0 {
            report.priority0_events = report.priority0_events.saturating_add(stop_cnt);
            report.did_work = true;
            for &rep in &reports {
                self.core.deliver_stop_report(rep);
            }
            self.stop_reports.extend(reports);
        }

        let mut timer_actions = Vec::new();
        self.input.tick_timers(now, &mut timer_actions);
        for action in timer_actions {
            report.did_work = true;
            if let PipelineAction::KeyEvent { instance, event } = action {
                report.priority1_events = report.priority1_events.saturating_add(1);
                let _ = self.core.send_key_traced(event, now, instance);
            }
        }

        self.drain_display_events(parts.displays, now, report);
        self.poll_software_sync_timers(now, report);

        if self.core.focus_generation() != cur_focus_gen {
            self.input.on_focus_changed();
        }
    }

    fn poll_software_sync_timers(&mut self, now: MonoTime, report: &mut RoundReport) {
        let primary = self.primary_held_output_index();
        let mut fired_credits = Vec::new();
        for (out_idx, out) in self.outputs.iter_mut().enumerate() {
            if !is_output_held(&self.displays, out) {
                continue;
            }
            let is_primary = primary == Some(out_idx);
            let has_unfilled_paced = self
                .core
                .has_unfilled_paced_clients_on_output(out.scene_key, is_primary);
            let has_damage = out.frame_state.has_pending_damage()
                || out.frame_state.has_in_flight()
                || out.frame_state.is_device_commit_pending()
                || out.in_flight_commit.is_some();
            if out
                .schedule
                .poll_software_timer(now, has_unfilled_paced, has_damage)
                && has_unfilled_paced
            {
                let (target_time, interval_ns) = out.schedule.next_credit_hint(now);
                fired_credits.push((out.scene_key, is_primary, target_time, interval_ns));
            }
        }
        for (scene_key, is_primary, target_time, interval_ns) in fired_credits {
            let emitted = self.core.emit_frame_credits_for_output(
                scene_key,
                is_primary,
                target_time,
                interval_ns,
            );
            if emitted > 0 {
                report.did_work = true;
            }
        }
    }

    fn drain_display_events<D: DisplayDevice>(
        &mut self,
        displays: &mut [D],
        now: MonoTime,
        report: &mut RoundReport,
    ) {
        let mut events = Vec::new();
        for (d_idx, dev) in displays.iter_mut().enumerate() {
            events.clear();
            let cnt = dev.take_events(&mut events);
            if cnt == 0 {
                continue;
            }
            report.priority1_events = report.priority1_events.saturating_add(cnt);
            report.did_work = true;

            for &ev in &events {
                match ev {
                    DisplayEvent::Completed { commit, time } => {
                        self.handle_display_completed(d_idx, commit, time);
                    }
                    DisplayEvent::Vblank { output, time } => {
                        self.handle_display_vblank(d_idx, output, time);
                    }
                    DisplayEvent::Released { scanout } => {
                        self.handle_display_released(d_idx, scanout);
                    }
                    DisplayEvent::HolderLost => {
                        self.handle_display_holder_lost(d_idx, now);
                    }
                    DisplayEvent::EpochChanged { epoch } => {
                        self.handle_display_epoch_changed(d_idx, dev, epoch, now);
                    }
                }
            }
        }
    }

    fn handle_display_vblank(&mut self, d_idx: usize, output: OutputId, time: MonoTime) {
        let Some(out_indices) = self.displays.get(d_idx).map(|d| d.outputs.clone()) else {
            return;
        };
        let primary = self.primary_held_output_index();
        let mut to_emit = None;
        for out_idx in out_indices {
            if let Some(out) = self.outputs.get_mut(out_idx)
                && out.output_id == output
            {
                out.schedule.on_vblank(time);
                let (target_time, interval_ns) = out.schedule.next_credit_hint(time);
                to_emit = Some((
                    out.scene_key,
                    primary == Some(out_idx),
                    target_time,
                    interval_ns,
                ));
                break;
            }
        }
        if let Some((scene_key, is_primary, target_time, interval_ns)) = to_emit {
            let _ = self.core.emit_frame_credits_for_output(
                scene_key,
                is_primary,
                target_time,
                interval_ns,
            );
        }
    }

    fn handle_display_completed(&mut self, d_idx: usize, commit: CommitId, time: MonoTime) {
        let Some(disp) = self.displays.get(d_idx) else {
            return;
        };
        let vblank_supported = disp.capabilities.vblank;
        let released_supported = disp.capabilities.released;
        let out_indices = disp.outputs.clone();
        let mut presented = Vec::new();
        let mut presented_output_id = 0_u32;

        for out_idx in out_indices {
            let Some(out) = self.outputs.get_mut(out_idx) else {
                continue;
            };
            let Some((in_flight_id, slot_idx)) = out.in_flight_commit else {
                continue;
            };
            if in_flight_id != commit {
                continue;
            }
            out.in_flight_commit = None;
            presented = core::mem::take(&mut out.in_flight_commits);
            presented_output_id = out.output_id.0;
            out.frame_state.complete_device_commit();
            out.next_frame_due = if !vblank_supported && out.frame_state.has_pending_damage() {
                Some(time.saturating_add_nanos(out.frame_state.period_ns()))
            } else {
                None
            };

            let single_buffer = out.scanouts.len() <= 1;
            let prev_scanning = out.last_committed_scanout;
            if let Some(slot) = out.scanouts.get_mut(slot_idx) {
                slot.state = if single_buffer {
                    // SB09 / SB08 single-buffer: writable immediately after Completed.
                    ScanoutState::Free
                } else {
                    ScanoutState::ScanningOut
                };
            }
            out.last_committed_scanout = Some(slot_idx);
            #[cfg(feature = "test-capture")]
            {
                out.committed_capture_active = out.in_flight_capture_active;
            }

            if !released_supported
                && let Some(prev_idx) = prev_scanning
                && prev_idx != slot_idx
                && let Some(prev_slot) = out.scanouts.get_mut(prev_idx)
            {
                // SB08: n-th Completed releases (n-1)-th scanout buffer.
                prev_slot.state = ScanoutState::Free;
            }
            break;
        }

        for tc in presented {
            self.core.resolve_commit_presented(
                tc.session,
                tc.surface,
                tc.commit_seq,
                tc.trace,
                time,
                presented_output_id,
                commit.0,
            );
        }
    }

    fn handle_display_released(&mut self, d_idx: usize, scanout_id: ScanoutId) {
        let Some(out_indices) = self.displays.get(d_idx).map(|d| d.outputs.clone()) else {
            return;
        };
        for out_idx in out_indices {
            let Some(out) = self.outputs.get_mut(out_idx) else {
                continue;
            };
            for slot in &mut out.scanouts {
                if slot.scanout.id == scanout_id {
                    if slot.state == ScanoutState::ScanningOut {
                        slot.state = ScanoutState::Free;
                    }
                    return;
                }
            }
        }
    }

    fn handle_display_holder_lost(&mut self, d_idx: usize, now: MonoTime) {
        let Some(disp) = self.displays.get_mut(d_idx) else {
            return;
        };
        disp.held = false;
        let out_indices = disp.outputs.clone();
        let mut discarded = Vec::new();
        for out_idx in out_indices {
            if let Some(out) = self.outputs.get_mut(out_idx) {
                let commit_id = out.in_flight_commit.map(|(cid, _)| cid.0);
                let out_id = out.output_id.0;
                out.in_flight_commit = None;
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active = false;
                    out.committed_capture_active = false;
                }
                out.frame_state.complete_device_commit();
                out.schedule.reset_transient();
                out.next_frame_due = None;
                for tc in core::mem::take(&mut out.in_flight_commits) {
                    discarded.push((tc, out_id, commit_id));
                }
                for tc in core::mem::take(&mut out.compositing_commits) {
                    discarded.push((tc, out_id, None));
                }
                for tc in core::mem::take(&mut out.pending_commits) {
                    discarded.push((tc, out_id, None));
                }
            }
        }
        for (tc, out_id, commit_id) in discarded {
            self.core.resolve_commit_discarded(
                tc.session,
                tc.surface,
                tc.commit_seq,
                tc.trace,
                now,
                out_id,
                commit_id,
            );
        }
    }

    fn rebuild_display_output_indices(&mut self) {
        for disp in &mut self.displays {
            disp.outputs.clear();
        }
        for (idx, out) in self.outputs.iter().enumerate() {
            if let Some(d_idx) = out.display_idx
                && let Some(disp) = self.displays.get_mut(d_idx)
            {
                disp.outputs.push(idx);
            }
        }
    }

    fn apply_pending_output_changes(&mut self, now: MonoTime) {
        let changes = self.core.drain_pending_output_changes();
        if changes.is_empty() {
            return;
        }
        let mut removed_any = false;
        for change in changes {
            match change {
                PendingOutputChange::Added(meta) => {
                    let Ok(framebuffer) =
                        FrameBuffer::new_opaque_black(meta.logical_width, meta.logical_height)
                    else {
                        continue;
                    };
                    let desc = framebuffer.desc();
                    let Ok(mut frame_state) = OutputFrameState::new(desc, DEFAULT_FRAME_PERIOD_NS)
                    else {
                        continue;
                    };
                    let whole = framebuffer.whole();
                    let _ = frame_state.queue_damage(&whole);
                    let schedule = OutputScheduleState::new(
                        SyncSourceKind::SoftwareTimer,
                        DEFAULT_FRAME_PERIOD_NS,
                        self.config.sync_gated,
                    );
                    let scale = OutputScale::new(meta.scale_num, meta.scale_den)
                        .unwrap_or(OutputScale::IDENTITY);
                    self.outputs.push(OutputRuntime {
                        display_idx: None,
                        output_id: OutputId(meta.output_id),
                        logical_output_id: meta.output_id,
                        scene_key: kosmo_scene::OutputKey::new(u64::from(meta.output_id)),
                        transform: proto_to_compositor_transform(meta.transform),
                        scale,
                        scanout_format: PixelFormat::Rgba8Premul,
                        scanouts: Vec::new(),
                        frame_state,
                        schedule,
                        framebuffer,
                        in_flight_commit: None,
                        pending_commits: Vec::new(),
                        compositing_commits: Vec::new(),
                        in_flight_commits: Vec::new(),
                        last_committed_scanout: None,
                        next_scanout_cursor: 0,
                        next_frame_due: None,
                        #[cfg(feature = "test-capture")]
                        in_flight_capture_active: false,
                        #[cfg(feature = "test-capture")]
                        committed_capture_active: false,
                    });
                }
                PendingOutputChange::Removed { output_id } => {
                    if let Some(pos) = self
                        .outputs
                        .iter()
                        .position(|o| o.display_idx.is_none() && o.logical_output_id == output_id)
                    {
                        let removed = self.outputs.remove(pos);
                        removed_any = true;
                        for tc in removed
                            .in_flight_commits
                            .into_iter()
                            .chain(removed.compositing_commits)
                            .chain(removed.pending_commits)
                        {
                            self.core.resolve_commit_discarded(
                                tc.session,
                                tc.surface,
                                tc.commit_seq,
                                tc.trace,
                                now,
                                output_id,
                                None,
                            );
                        }
                    }
                }
            }
        }
        if removed_any {
            self.rebuild_display_output_indices();
        }
    }

    fn handle_display_epoch_changed<D: DisplayDevice>(
        &mut self,
        d_idx: usize,
        dev: &mut D,
        epoch: DeviceEpoch,
        now: MonoTime,
    ) {
        let info = dev.info();
        let Some(out_indices) = self.displays.get(d_idx).map(|d| d.outputs.clone()) else {
            return;
        };
        if info.validate().is_err() || info.epoch != epoch {
            self.reset_display_unheld(d_idx, &out_indices);
            return;
        }
        if let Some(disp) = self.displays.get_mut(d_idx) {
            disp.held = false;
        }

        // Map existing device-backed outputs on `d_idx` by their device OutputId.
        let mut existing_by_dev_id: BTreeMap<OutputId, usize> = BTreeMap::new();
        for &out_idx in &out_indices {
            if let Some(out) = self.outputs.get(out_idx) {
                existing_by_dev_id.insert(out.output_id, out_idx);
            }
        }

        struct StagedExisting {
            out_idx: usize,
            output_id: OutputId,
            logical_output_id: u32,
            width: u32,
            height: u32,
            refresh_mhz: u32,
            scanout_format: PixelFormat,
            scanouts: Vec<ScanoutSlot>,
            framebuffer: Option<FrameBuffer>,
            frame_state: OutputFrameState,
        }

        struct StagedAdded {
            output_id: OutputId,
            width: u32,
            height: u32,
            refresh_mhz: u32,
            scanout_format: PixelFormat,
            scanouts: Vec<ScanoutSlot>,
            framebuffer: FrameBuffer,
            frame_state: OutputFrameState,
            schedule: OutputScheduleState,
        }

        let mut existing_infos = Vec::new();
        let mut new_infos = Vec::new();
        let mut seen_existing: Vec<usize> = Vec::new();
        for out_info in &info.outputs {
            if let Some(&out_idx) = existing_by_dev_id.get(&out_info.id) {
                seen_existing.push(out_idx);
                existing_infos.push((out_idx, *out_info));
            } else {
                new_infos.push(*out_info);
            }
        }
        // Deterministic ascending device OutputId order before capping excess additions.
        new_infos.sort_by_key(|o| o.id.0);

        // Existing outputs on `d_idx` no longer present in `info.outputs` are removed.
        let mut removed_indices: Vec<usize> = out_indices
            .iter()
            .copied()
            .filter(|idx| !seen_existing.contains(idx))
            .collect();
        removed_indices.sort_unstable_by(|a, b| b.cmp(a));

        // Count outputs owned outside `d_idx` (virtual outputs + other display devices)
        // plus surviving outputs on `d_idx`. Never drop to 0 total outputs, and cap new
        // device outputs cleanly at MAX_OUTPUTS before allocating scanouts so excess
        // device outputs never unhold the display.
        let other_outputs_count = self.outputs.len().saturating_sub(out_indices.len());
        let surviving_total = other_outputs_count.saturating_add(seen_existing.len());
        if surviving_total == 0 && new_infos.is_empty() {
            self.reset_display_unheld(d_idx, &out_indices);
            return;
        }
        let max_new_allowed = crate::ports::MAX_OUTPUTS.saturating_sub(surviving_total);
        new_infos.truncate(max_new_allowed);

        let mut staged_existing = Vec::new();
        let mut staged_added = Vec::new();

        for (out_idx, out_info) in existing_infos {
            let Some(fmt) = pick_scanout_format(out_info.formats) else {
                self.reset_display_unheld(d_idx, &out_indices);
                return;
            };
            let Some(period_ns) = out_info.mode.frame_period_ns() else {
                self.reset_display_unheld(d_idx, &out_indices);
                return;
            };
            let Some(out) = self.outputs.get(out_idx) else {
                self.reset_display_unheld(d_idx, &out_indices);
                return;
            };
            let framebuffer = if out.framebuffer.desc().width() != out_info.mode.width
                || out.framebuffer.desc().height() != out_info.mode.height
            {
                let Ok(fb) =
                    FrameBuffer::new_opaque_black(out_info.mode.width, out_info.mode.height)
                else {
                    self.reset_display_unheld(d_idx, &out_indices);
                    return;
                };
                Some(fb)
            } else {
                None
            };
            let desc = framebuffer
                .as_ref()
                .map_or_else(|| out.framebuffer.desc(), FrameBuffer::desc);
            let Ok(scanouts) = alloc_initial_scanouts(
                dev,
                d_idx,
                out_info.id,
                fmt,
                info.capabilities.max_scanouts,
                desc,
            ) else {
                self.reset_display_unheld(d_idx, &out_indices);
                return;
            };
            let Ok(mut frame_state) = OutputFrameState::new(desc, period_ns) else {
                self.reset_display_unheld(d_idx, &out_indices);
                return;
            };
            if let Some(whole) = DamageRect::new(0, 0, desc.width(), desc.height()) {
                let mut dmg = Damage::new(desc);
                dmg.add(whole.x(), whole.y(), whole.width(), whole.height());
                let _ = frame_state.queue_damage(&dmg);
            }
            staged_existing.push(StagedExisting {
                out_idx,
                output_id: out_info.id,
                logical_output_id: out.logical_output_id,
                width: out_info.mode.width,
                height: out_info.mode.height,
                refresh_mhz: out_info.mode.refresh_mhz,
                scanout_format: fmt,
                scanouts,
                framebuffer,
                frame_state,
            });
        }

        for out_info in new_infos {
            let Some(fmt) = pick_scanout_format(out_info.formats) else {
                continue;
            };
            let Some(period_ns) = out_info.mode.frame_period_ns() else {
                continue;
            };
            let Ok(framebuffer) =
                FrameBuffer::new_opaque_black(out_info.mode.width, out_info.mode.height)
            else {
                continue;
            };
            let desc = framebuffer.desc();
            let Ok(scanouts) = alloc_initial_scanouts(
                dev,
                d_idx,
                out_info.id,
                fmt,
                info.capabilities.max_scanouts,
                desc,
            ) else {
                continue;
            };
            let Ok(mut frame_state) = OutputFrameState::new(desc, period_ns) else {
                continue;
            };
            let whole = framebuffer.whole();
            let _ = frame_state.queue_damage(&whole);
            let sync_source = if info.capabilities.vblank {
                SyncSourceKind::Vblank
            } else {
                SyncSourceKind::SoftwareTimer
            };
            let schedule = OutputScheduleState::new(sync_source, period_ns, self.config.sync_gated);
            staged_added.push(StagedAdded {
                output_id: out_info.id,
                width: out_info.mode.width,
                height: out_info.mode.height,
                refresh_mhz: out_info.mode.refresh_mhz,
                scanout_format: fmt,
                scanouts,
                framebuffer,
                frame_state,
                schedule,
            });
        }

        if surviving_total == 0 && staged_added.is_empty() {
            self.reset_display_unheld(d_idx, &out_indices);
            return;
        }

        for item in staged_existing {
            if let Some(out) = self.outputs.get_mut(item.out_idx) {
                let resized = item.framebuffer.is_some();
                if let Some(fb) = item.framebuffer {
                    out.framebuffer = fb;
                }
                out.output_id = item.output_id;
                out.scanout_format = item.scanout_format;
                out.scanouts = item.scanouts;
                out.frame_state = item.frame_state;
                out.in_flight_commit = None;
                out.last_committed_scanout = None;
                out.next_scanout_cursor = 0;
                out.next_frame_due = None;
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active = false;
                    out.committed_capture_active = false;
                }
                if resized {
                    let _ = self.core.update_device_output_mode(
                        item.logical_output_id,
                        item.width,
                        item.height,
                        item.refresh_mhz,
                    );
                }
            }
        }

        // Reconcile disappeared vs newly appeared device outputs safely across every cap/swap case:
        // 1. Remove disappeared device outputs first while keeping at least 1 surviving output live
        //    (deferring the sole last old output if `surviving_total == 0`).
        // 2. Register newly appeared device outputs up to MAX_OUTPUTS (deferring any 4th replacement
        //    only if a deferred final old output temporarily holds the 4th slot).
        // 3. Remove any deferred final old output once at least one replacement succeeded, then
        //    register any deferred replacement.
        let mut deferred_last_rem: Option<usize> = None;
        for rem_idx in removed_indices {
            if self.outputs.len() <= 1 {
                deferred_last_rem = Some(rem_idx);
                break;
            }
            if let Some(logical_id) = self.outputs.get(rem_idx).map(|o| o.logical_output_id) {
                if !self.core.remove_device_output(logical_id) {
                    self.rebuild_display_output_indices();
                    let cur_indices = self
                        .displays
                        .get(d_idx)
                        .map(|d| d.outputs.clone())
                        .unwrap_or_default();
                    self.reset_display_unheld(d_idx, &cur_indices);
                    return;
                }
                let removed = self.outputs.remove(rem_idx);
                for tc in removed
                    .in_flight_commits
                    .into_iter()
                    .chain(removed.compositing_commits)
                    .chain(removed.pending_commits)
                {
                    self.core.resolve_commit_discarded(
                        tc.session,
                        tc.surface,
                        tc.commit_seq,
                        tc.trace,
                        now,
                        removed.logical_output_id,
                        None,
                    );
                }
            }
        }

        let mut added_count = 0_usize;
        let mut deferred_added = Vec::new();
        for added in staged_added {
            if self.outputs.len() >= crate::ports::MAX_OUTPUTS {
                deferred_added.push(added);
                continue;
            }
            if let Some(meta) =
                self.core
                    .add_device_output(added.width, added.height, added.refresh_mhz)
            {
                added_count += 1;
                self.outputs.push(OutputRuntime {
                    display_idx: Some(d_idx),
                    output_id: added.output_id,
                    logical_output_id: meta.output_id,
                    scene_key: kosmo_scene::OutputKey::new(u64::from(meta.output_id)),
                    transform: CompositorTransform::Normal,
                    scale: OutputScale::IDENTITY,
                    scanout_format: added.scanout_format,
                    scanouts: added.scanouts,
                    frame_state: added.frame_state,
                    schedule: added.schedule,
                    framebuffer: added.framebuffer,
                    in_flight_commit: None,
                    pending_commits: Vec::new(),
                    compositing_commits: Vec::new(),
                    in_flight_commits: Vec::new(),
                    last_committed_scanout: None,
                    next_scanout_cursor: 0,
                    next_frame_due: None,
                    #[cfg(feature = "test-capture")]
                    in_flight_capture_active: false,
                    #[cfg(feature = "test-capture")]
                    committed_capture_active: false,
                });
            }
        }

        if let Some(rem_idx) = deferred_last_rem {
            if added_count == 0 {
                self.rebuild_display_output_indices();
                let cur_indices = self
                    .displays
                    .get(d_idx)
                    .map(|d| d.outputs.clone())
                    .unwrap_or_default();
                self.reset_display_unheld(d_idx, &cur_indices);
                return;
            }
            if let Some(logical_id) = self.outputs.get(rem_idx).map(|o| o.logical_output_id) {
                if !self.core.remove_device_output(logical_id) {
                    self.rebuild_display_output_indices();
                    let cur_indices = self
                        .displays
                        .get(d_idx)
                        .map(|d| d.outputs.clone())
                        .unwrap_or_default();
                    self.reset_display_unheld(d_idx, &cur_indices);
                    return;
                }
                let removed = self.outputs.remove(rem_idx);
                for tc in removed
                    .in_flight_commits
                    .into_iter()
                    .chain(removed.compositing_commits)
                    .chain(removed.pending_commits)
                {
                    self.core.resolve_commit_discarded(
                        tc.session,
                        tc.surface,
                        tc.commit_seq,
                        tc.trace,
                        now,
                        removed.logical_output_id,
                        None,
                    );
                }
            }
            for added in deferred_added {
                if let Some(meta) =
                    self.core
                        .add_device_output(added.width, added.height, added.refresh_mhz)
                {
                    self.outputs.push(OutputRuntime {
                        display_idx: Some(d_idx),
                        output_id: added.output_id,
                        logical_output_id: meta.output_id,
                        scene_key: kosmo_scene::OutputKey::new(u64::from(meta.output_id)),
                        transform: CompositorTransform::Normal,
                        scale: OutputScale::IDENTITY,
                        scanout_format: added.scanout_format,
                        scanouts: added.scanouts,
                        frame_state: added.frame_state,
                        schedule: added.schedule,
                        framebuffer: added.framebuffer,
                        in_flight_commit: None,
                        pending_commits: Vec::new(),
                        compositing_commits: Vec::new(),
                        in_flight_commits: Vec::new(),
                        last_committed_scanout: None,
                        next_scanout_cursor: 0,
                        next_frame_due: None,
                        #[cfg(feature = "test-capture")]
                        in_flight_capture_active: false,
                        #[cfg(feature = "test-capture")]
                        committed_capture_active: false,
                    });
                }
            }
        }

        self.rebuild_display_output_indices();
        if let Some(disp) = self.displays.get_mut(d_idx) {
            disp.epoch = info.epoch;
            disp.capabilities = info.capabilities;
            disp.held = true;
        }
    }

    fn reset_display_unheld(&mut self, d_idx: usize, out_indices: &[usize]) {
        if let Some(disp) = self.displays.get_mut(d_idx) {
            disp.held = false;
        }
        for &out_idx in out_indices {
            if let Some(out) = self.outputs.get_mut(out_idx) {
                out.scanouts.clear();
                out.in_flight_commit = None;
                out.last_committed_scanout = None;
                out.next_scanout_cursor = 0;
                out.frame_state.complete_device_commit();
                out.next_frame_due = None;
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active = false;
                    out.committed_capture_active = false;
                }
            }
        }
    }

    fn run_priority_2<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        // Reclaim any closed sessions deferred from out-of-band disconnect paths (e.g., ping_peer).
        for sid in self.pending_reclaim.drain(..) {
            self.core.reclaim_closed_session(sid);
        }

        // Accept incoming connections.
        loop {
            let accepted = host.transport_mut().accept();
            let Some(acc) = accepted else {
                break;
            };
            report.did_work = true;
            match self.core.open_session(acc.peer) {
                Ok(sess_id) => {
                    self.connections.insert(acc.conn, sess_id);
                    self.session_to_conn.insert(sess_id, acc.conn);
                }
                Err(_) => {
                    host.transport_mut().close(acc.conn);
                }
            }
        }

        // Handle peer-ended connections.
        let mut prev_focus_gen = self.core.focus_generation();
        loop {
            let ended = host.transport_mut().ended();
            let Some(conn) = ended else {
                break;
            };
            report.did_work = true;
            if let Some(sess_id) = self.connections.remove(&conn) {
                self.session_to_conn.remove(&sess_id);
                self.pending_deferred_replies.remove(&sess_id);
                self.core.close_session(sess_id);
                self.abort_active_copy_for(sess_id);
                self.core.reclaim_closed_session(sess_id);
            }
            host.transport_mut().close(conn);
            self.drop_pending_memories(host.transport_mut());
        }
        let next_gen = self.core.focus_generation();
        if next_gen != prev_focus_gen {
            self.input.on_focus_changed();
            prev_focus_gen = next_gen;
        }
        let _ = prev_focus_gen;

        self.flush_all_outbound(host);

        let ordered_conns = self.round_robin_conn_order();
        self.rr_cursor = ordered_conns.first().copied();
        let mut scratch = [0_u8; MAX_FRAME_V2];

        for conn in ordered_conns {
            let Some(&sess_id) = self.connections.get(&conn) else {
                continue;
            };
            if self.core.session_is_closed(sess_id) {
                continue;
            }

            let mut conn_frames = 0_usize;
            for _ in 0..REQ_PER_ROUND {
                if self.core.session_is_closed(sess_id) {
                    break;
                }
                let has_deferred_reply = self.pending_deferred_replies.contains_key(&sess_id);
                let (len, mem, taken) = {
                    let transport = host.transport_mut();
                    if let Some(len) = transport.take_queued(conn, &mut scratch) {
                        (len, None, transport.events_taken(conn))
                    } else if !has_deferred_reply
                        && let Some(call) = transport.take_call(conn, &mut scratch)
                    {
                        (call.len, call.memory, transport.events_taken(conn))
                    } else {
                        break;
                    }
                };
                self.core.sync_transport_cursor(sess_id, taken);

                conn_frames = conn_frames.saturating_add(1);
                report.priority2_frames = report.priority2_frames.saturating_add(1);
                report.max_priority2_frames_per_conn =
                    report.max_priority2_frames_per_conn.max(conn_frames);
                report.did_work = true;

                let attached_objects = usize::from(mem.is_some());
                let attached_bytes = if mem.is_some() { usize::MAX } else { 0 };
                let safe_len = len.min(scratch.len());
                let frame_slice = scratch.get(..safe_len).unwrap_or(&[]);

                let prev_gen = self.core.focus_generation();
                self.core.set_trace_now(host.now());
                let step =
                    self.core
                        .send_request(sess_id, frame_slice, attached_objects, attached_bytes);

                self.apply_pending_output_changes(host.now());

                let destroyed = self.core.drain_destroyed_surfaces();
                if !destroyed.is_empty() {
                    let now = host.now();
                    for (ds_sess, ds_surf) in destroyed {
                        self.discard_commits_for_surface(ds_sess, ds_surf, now);
                    }
                }
                for (u_sess, u_surf) in self.core.drain_urgent_commit_surfaces() {
                    if let Some(out_key) = self.core.surface_output_key(u_sess, u_surf) {
                        for out in &mut self.outputs {
                            if out.scene_key == out_key {
                                out.schedule.mark_input_urgent();
                            }
                        }
                    }
                }

                let pending_stops = self.core.drain_pending_stop_requests();
                for req in pending_stops {
                    match host.stop_port_mut().request(req) {
                        Ok(_) => {}
                        Err(StopError::Full) => {
                            self.stop_port_full_count = self.stop_port_full_count.saturating_add(1);
                            self.core
                                .deliver_shell_stop_outcome(0, ShellStopOutcome::QueueFull);
                        }
                        Err(StopError::Failed) => {
                            self.core
                                .deliver_shell_stop_outcome(0, ShellStopOutcome::RejectedFailed);
                        }
                    }
                }

                match (self.core.take_last_created_buffer(), mem) {
                    (Some((_, buf_key)), Some(m)) => {
                        self.buffer_memories.insert(buf_key, m);
                    }
                    (_, Some(m)) => {
                        host.transport_mut().drop_memory(m);
                    }
                    _ => {}
                }

                let mut dead = self.flush_session_outbound(sess_id, conn, host.transport_mut());
                if !dead && let Some(reply_bytes) = step.reply {
                    if self.core.session_has_queued_clipboard_delivery(sess_id) {
                        self.pending_deferred_replies.insert(sess_id, reply_bytes);
                    } else {
                        match host.transport_mut().reply(conn, &reply_bytes) {
                            Ok(()) => {}
                            Err(TransportError::QueueFull) => {
                                self.pending_deferred_replies.insert(sess_id, reply_bytes);
                            }
                            Err(_) => {
                                dead = true;
                            }
                        }
                    }
                }
                self.drop_pending_memories(host.transport_mut());

                if dead {
                    self.core.close_session(sess_id);
                    self.abort_active_copy_for(sess_id);
                    self.pending_deferred_replies.remove(&sess_id);
                    self.core.reclaim_closed_session(sess_id);
                    host.transport_mut().close(conn);
                    self.connections.remove(&conn);
                    self.session_to_conn.remove(&sess_id);
                    self.drop_pending_memories(host.transport_mut());
                } else if step.closed || self.core.session_is_closed(sess_id) {
                    self.abort_active_copy_for(sess_id);
                    self.try_close_transport_conn(sess_id, conn, host.transport_mut());
                }

                if self.core.focus_generation() != prev_gen {
                    self.input.on_focus_changed();
                }

                // Preemption checkpoint after EVERY client frame, so that the stop key
                // and other input wait for at most one frame.
                self.drain_priority_0_and_1(host, report);
            }
        }
    }

    fn run_priority_3<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        // Drain scene-dirty outputs into output frame states before latching/slicing.
        let dirty_outputs = self.core.take_scene_dirty_outputs();
        for dirty_key in dirty_outputs {
            for out in &mut self.outputs {
                if out.scene_key == dirty_key && is_output_held(&self.displays, out) {
                    let whole = out.framebuffer.whole();
                    let _ = out.frame_state.queue_damage(&whole);
                }
            }
        }

        // Drain trusted-indicator dirty outputs into their reserved rectangles.
        let indicator_dirty = self.core.take_indicator_dirty_outputs();
        for dirty_key in indicator_dirty {
            let ind_key = IndicatorOutputKey::new(dirty_key.get());
            let Some(reserved) = self.core.indicator().output_rect(ind_key) else {
                continue;
            };
            for out in &mut self.outputs {
                if out.scene_key == dirty_key && is_output_held(&self.displays, out) {
                    let mut dmg = Damage::new(out.framebuffer.desc());
                    dmg.add(reserved.x, reserved.y, reserved.width, reserved.height);
                    let _ = out.frame_state.queue_damage(&dmg);
                }
            }
        }

        if self.active_copy.is_none() {
            let targets = self.core.pending_commit_targets();
            if !targets.is_empty() {
                let start = self.copy_rr_cursor % targets.len();
                // Zero-allocation two-pass scan: pass 0 prioritizes input-urgent commits,
                // pass 1 serves non-urgent commits in round-robin order.
                'latch: for urgent_pass in [true, false] {
                    for offset in 0..targets.len() {
                        let idx = (start + offset) % targets.len();
                        let Some(&(sess, surf)) = targets.get(idx) else {
                            continue;
                        };
                        if self.core.is_pending_commit_urgent(sess, surf) != urgent_pass {
                            continue;
                        }
                        if let Some(latched) = self.core.latch_surface_for_copy(sess, surf) {
                            if !urgent_pass {
                                self.copy_rr_cursor = (idx + 1) % targets.len();
                            }
                            self.active_copy = Some(LatchedCopyJob {
                                session: latched.session,
                                surface: latched.surface,
                                view_key: latched.view_key,
                                buf_key: latched.buffer,
                                desc: latched.desc,
                                damage: latched.damage,
                                commit_seq: latched.commit_seq,
                                trace: latched.trace,
                                urgent: latched.urgent,
                                rect_idx: 0,
                                y_off: 0,
                                x_off: 0,
                                staging: Vec::new(),
                            });
                            break 'latch;
                        }
                    }
                }
            }
        }

        if self.active_copy.is_some() {
            self.step_copy_slice(host, report);
        } else {
            self.step_compose_slice(host, report);
        }
    }

    fn step_copy_slice<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let Some(mut job) = self.active_copy.take() else {
            return;
        };
        report.priority3_copy_slices = 1;
        report.did_work = true;

        if self.core.session_is_closed(job.session) {
            let _ = self
                .core
                .finish_latched_copy(job.session, job.buf_key, false);
            return;
        }
        let Some(target_desc) = self
            .core
            .private_copies()
            .get(ViewId::new(job.view_key))
            .map(FrameBuffer::desc)
        else {
            self.finish_copy_and_flush(job.session, job.buf_key, false, host);
            return;
        };
        let Some(mem) = self.buffer_memories.get(&job.buf_key) else {
            self.finish_copy_and_flush(job.session, job.buf_key, true, host);
            return;
        };

        let rects = job.damage.rects();
        let mut budget = SLICE_PX;
        let mut copy_fault = false;

        while budget > 0 && job.rect_idx < rects.len() {
            let Some(&rect) = rects.get(job.rect_idx) else {
                break;
            };
            let (sub, px) = if job.x_off == 0 && budget >= rect.width() {
                let rows_left = rect.height().saturating_sub(job.y_off);
                let max_rows = (budget / rect.width()).max(1);
                let take_rows = rows_left.min(max_rows);
                let s = DamageRect::new(
                    rect.x(),
                    rect.y().saturating_add(job.y_off),
                    rect.width(),
                    take_rows,
                );
                let px = take_rows.saturating_mul(rect.width());
                job.y_off = job.y_off.saturating_add(take_rows);
                if job.y_off >= rect.height() {
                    job.y_off = 0;
                    job.rect_idx = job.rect_idx.saturating_add(1);
                }
                (s, px)
            } else {
                let row_left = rect.width().saturating_sub(job.x_off);
                let take_cols = row_left.min(budget);
                let s = DamageRect::new(
                    rect.x().saturating_add(job.x_off),
                    rect.y().saturating_add(job.y_off),
                    take_cols,
                    1,
                );
                job.x_off = job.x_off.saturating_add(take_cols);
                if job.x_off >= rect.width() {
                    job.x_off = 0;
                    job.y_off = job.y_off.saturating_add(1);
                    if job.y_off >= rect.height() {
                        job.y_off = 0;
                        job.rect_idx = job.rect_idx.saturating_add(1);
                    }
                }
                (s, take_cols)
            };
            budget = budget.saturating_sub(px);

            let Some(sub) = sub else {
                continue;
            };
            if sub.x() >= target_desc.width() || sub.y() >= target_desc.height() {
                continue;
            }
            let cw = (target_desc.width() - sub.x()).min(sub.width());
            let ch = (target_desc.height() - sub.y()).min(sub.height());
            if cw == 0 || ch == 0 {
                continue;
            }

            let Some(target_buf) = self
                .core
                .private_copies_mut()
                .get_mut(ViewId::new(job.view_key))
            else {
                self.finish_copy_and_flush(job.session, job.buf_key, false, host);
                return;
            };
            let target_bytes = target_buf.bytes_mut();

            if job.desc.format() == PixelFormat::Rgba8Premul {
                let dst_off =
                    sub.y() as usize * target_desc.stride() as usize + sub.x() as usize * 4;
                let Some(dst_slice) = target_bytes.get_mut(dst_off..) else {
                    copy_fault = true;
                    break;
                };
                if host
                    .transport()
                    .copy_rows(
                        mem,
                        CopySource {
                            offset: 0,
                            stride: job.desc.stride(),
                            bytes_per_pixel: 4,
                            x: sub.x(),
                            y: sub.y(),
                            width: cw,
                            height: ch,
                        },
                        dst_slice,
                        target_desc.stride(),
                    )
                    .is_err()
                {
                    copy_fault = true;
                    break;
                }
            } else {
                let bpp = job.desc.format().bytes_per_pixel();
                let Some(row_stride) = cw.checked_mul(bpp) else {
                    copy_fault = true;
                    break;
                };
                let Some(needed) = row_stride.checked_mul(ch).map(|v| v as usize) else {
                    copy_fault = true;
                    break;
                };
                job.staging.resize(needed, 0);
                let Some(staging_slice) = job.staging.get_mut(..needed) else {
                    copy_fault = true;
                    break;
                };
                if host
                    .transport()
                    .copy_rows(
                        mem,
                        CopySource {
                            offset: 0,
                            stride: job.desc.stride(),
                            bytes_per_pixel: bpp,
                            x: sub.x(),
                            y: sub.y(),
                            width: cw,
                            height: ch,
                        },
                        staging_slice,
                        row_stride,
                    )
                    .is_err()
                {
                    copy_fault = true;
                    break;
                }
                let Ok(src_desc) = BufferDesc::new(cw, ch, row_stride, job.desc.format()) else {
                    copy_fault = true;
                    break;
                };
                let Some(src_rect) = DamageRect::new(0, 0, cw, ch) else {
                    copy_fault = true;
                    break;
                };
                if convert(
                    src_desc,
                    staging_slice,
                    src_rect,
                    target_desc,
                    target_bytes,
                    sub.x(),
                    sub.y(),
                )
                .is_err()
                {
                    copy_fault = true;
                    break;
                }
            }
        }

        if copy_fault {
            self.core.resolve_commit_discarded(
                job.session,
                job.surface,
                job.commit_seq,
                job.trace,
                host.now(),
                0,
                None,
            );
            self.finish_copy_and_flush(job.session, job.buf_key, true, host);
            return;
        }

        if job.rect_idx >= job.damage.rects().len() {
            let _ = self
                .core
                .finish_latched_copy(job.session, job.buf_key, false);
            let mut superseded = Vec::new();
            let mut placed_on_output = false;
            if let Some((out_key, view_rect)) = self.core.view_output_rect(job.view_key) {
                for out in &mut self.outputs {
                    if out.scene_key == out_key && is_output_held(&self.displays, out) {
                        placed_on_output = true;
                        let mut out_dmg = Damage::new(out.framebuffer.desc());
                        for &r in job.damage.rects() {
                            if r.x() >= view_rect.width || r.y() >= view_rect.height {
                                continue;
                            }
                            let cw = (view_rect.width - r.x()).min(r.width());
                            let ch = (view_rect.height - r.y()).min(r.height());
                            out_dmg.add(
                                view_rect.x.saturating_add(r.x()),
                                view_rect.y.saturating_add(r.y()),
                                cw,
                                ch,
                            );
                        }
                        let _ = out.frame_state.queue_damage(&out_dmg);
                        if job.commit_seq != 0 {
                            let mut kept = Vec::with_capacity(out.pending_commits.len() + 1);
                            for prev in out.pending_commits.drain(..) {
                                if prev.session == job.session && prev.surface == job.surface {
                                    superseded.push((prev, out.output_id.0));
                                } else {
                                    kept.push(prev);
                                }
                            }
                            kept.push(TrackedCommit {
                                session: job.session,
                                surface: job.surface,
                                commit_seq: job.commit_seq,
                                trace: job.trace,
                            });
                            out.pending_commits = kept;
                        }
                        if job.urgent {
                            out.schedule.mark_input_urgent();
                        }
                    }
                }
            }
            let now = host.now();
            for (old, out_id) in superseded {
                self.core.resolve_commit_discarded(
                    old.session,
                    old.surface,
                    old.commit_seq,
                    old.trace,
                    now,
                    out_id,
                    None,
                );
            }
            if !placed_on_output && job.commit_seq != 0 {
                self.core.resolve_commit_discarded(
                    job.session,
                    job.surface,
                    job.commit_seq,
                    job.trace,
                    now,
                    0,
                    None,
                );
            }
        } else {
            self.active_copy = Some(job);
        }
    }

    fn finish_copy_and_flush<H>(
        &mut self,
        session: ServerSessionId,
        buf_key: kosmo_surface::BufferKey,
        fault: bool,
        host: &mut H,
    ) where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let prev_gen = self.core.focus_generation();
        let _ = self.core.finish_latched_copy(session, buf_key, fault);
        if fault && !self.core.session_is_closed(session) {
            self.core.close_session(session);
        }
        if let Some(&conn) = self.session_to_conn.get(&session) {
            let dead = self.flush_session_outbound(session, conn, host.transport_mut());
            if dead {
                self.core.close_session(session);
                self.abort_active_copy_for(session);
                self.pending_deferred_replies.remove(&session);
                self.core.reclaim_closed_session(session);
                host.transport_mut().close(conn);
                self.connections.remove(&conn);
                self.session_to_conn.remove(&session);
            } else if self.core.session_is_closed(session) {
                self.try_close_transport_conn(session, conn, host.transport_mut());
            }
        }
        self.drop_pending_memories(host.transport_mut());
        if self.core.focus_generation() != prev_gen {
            self.input.on_focus_changed();
        }
    }

    fn step_compose_slice<H>(&mut self, host: &mut H, report: &mut RoundReport)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let total = self.outputs.len();
        if total == 0 {
            return;
        }
        let now = host.now();
        let start = self.output_rr_cursor % total;

        // Prioritize any ready output carrying an input-triggered urgent redraw.
        let mut chosen = None;
        for pass in 0..2 {
            for offset in 0..total {
                let idx = (start + offset) % total;
                let Some(out) = self.outputs.get(idx) else {
                    continue;
                };
                if !is_output_held(&self.displays, out) {
                    continue;
                }
                if pass == 0 && !out.schedule.is_input_urgent() {
                    continue;
                }
                let has_in_flight_device =
                    out.frame_state.is_device_commit_pending() || out.in_flight_commit.is_some();
                let ready = out.frame_state.has_in_flight()
                    || (out.frame_state.has_pending_damage()
                        && !has_in_flight_device
                        && out.schedule.can_latch_at(
                            now,
                            has_in_flight_device,
                            out.frame_state.has_pending_damage(),
                        )
                        && (out.display_idx.is_none() || find_free_scanout(out).is_some()));
                if ready {
                    chosen = Some(idx);
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }

        let Some(idx) = chosen else {
            return;
        };
        self.output_rr_cursor = (idx + 1) % total;

        let Some(out) = self.outputs.get_mut(idx) else {
            return;
        };
        let vblank_supported = output_has_vblank(&self.displays, out);

        if !out.frame_state.has_in_flight() {
            let shell_degraded = self.core.shell_health() == ShellHealth::Unresponsive;
            if !out
                .frame_state
                .latch_with_options(now, ComposeOptions { shell_degraded })
            {
                return;
            }
            out.schedule.clear_input_urgent();
            let latched_commits = core::mem::take(&mut out.pending_commits);
            out.compositing_commits.extend(latched_commits);
            if !vblank_supported {
                out.next_frame_due = out.frame_state.in_flight_deadline();
            }
        }

        let scene: Vec<kosmo_scene::Placed> = self.core.scene().scene(out.scene_key).collect();
        let Ok(outcome) = out.frame_state.step_slice(
            now,
            &scene,
            self.core.private_copies(),
            self.config.bg_color,
            &mut out.framebuffer,
        ) else {
            return;
        };

        if matches!(outcome, SliceOutcome::Idle) {
            return;
        }
        report.priority3_compose_slices = 1;
        report.did_work = true;

        let SliceOutcome::Committed { damage, .. } = outcome else {
            if !vblank_supported {
                out.next_frame_due = advance_frame_due(
                    out.next_frame_due
                        .or_else(|| out.frame_state.in_flight_deadline()),
                    now,
                    out.frame_state.period_ns(),
                );
            }
            return;
        };

        // Blit server-owned trusted presentation strictly inside the output's
        // reserved area on the final frame right before scan-out writes.
        let ind_key = IndicatorOutputKey::new(out.scene_key.get());
        if let Some(plan) = self.core.indicator().draw_plan_for(ind_key) {
            let _ = self
                .core
                .trusted_presentation()
                .render_output(&plan, &mut out.framebuffer);
        }

        // Virtual logical outputs finish compositing directly in `out.framebuffer`
        // without touching a hardware `DisplayDevice`.
        let Some(d_idx) = out.display_idx else {
            out.frame_state.complete_device_commit();
            out.schedule.consume_sync_slot(now);
            out.next_frame_due = None;
            #[cfg(feature = "test-capture")]
            {
                out.in_flight_capture_active = false;
                out.committed_capture_active = self.core.indicator().trusted_state().capture_active;
            }
            let presented_commits = core::mem::take(&mut out.compositing_commits);
            let out_id = out.logical_output_id;
            for tc in presented_commits {
                self.core.resolve_commit_presented(
                    tc.session,
                    tc.surface,
                    tc.commit_seq,
                    tc.trace,
                    now,
                    out_id,
                    0,
                );
            }
            return;
        };

        let fb_desc = out.framebuffer.desc();
        let whole_damage = out.framebuffer.whole();
        let is_full_rect = |r: &DamageRect| {
            r.x() == 0
                && r.y() == 0
                && r.width() == fb_desc.width()
                && r.height() == fb_desc.height()
        };
        for slot_entry in &mut out.scanouts {
            if slot_entry.dirty.rects().iter().any(is_full_rect) {
                continue;
            }
            if damage.rects().iter().any(is_full_rect) {
                slot_entry.dirty = whole_damage;
                continue;
            }
            for &r in damage.rects() {
                if !slot_entry.dirty.rects().contains(&r) {
                    slot_entry.dirty.add(r.x(), r.y(), r.width(), r.height());
                }
            }
        }

        let Some(slot_idx) = find_free_scanout(out) else {
            out.frame_state.complete_device_commit();
            return;
        };
        let Some(slot) = out.scanouts.get(slot_idx).map(|s| s.scanout) else {
            out.frame_state.complete_device_commit();
            return;
        };
        let Some(dev) = host.displays_mut().get_mut(d_idx) else {
            out.frame_state.complete_device_commit();
            return;
        };

        let bpp = slot.format.bytes_per_pixel();
        let mut commit_rects = Vec::with_capacity(MAX_COMMIT_RECTS);
        let mut staging = Vec::new();
        let mut write_err = None;

        let rects_to_write = match out.scanouts.get(slot_idx) {
            Some(entry) if entry.dirty.rects().len() > MAX_COMMIT_RECTS => whole_damage.rects(),
            Some(entry) => entry.dirty.rects(),
            None => &[],
        };

        for &rect in rects_to_write {
            if commit_rects.len() >= MAX_COMMIT_RECTS {
                break;
            }
            let Some(row_stride) = rect.width().checked_mul(bpp) else {
                continue;
            };
            let Some(byte_len) = row_stride.checked_mul(rect.height()).map(|v| v as usize) else {
                continue;
            };
            staging.resize(byte_len, 0);
            let Ok(dst_desc) =
                BufferDesc::new(rect.width(), rect.height(), row_stride, slot.format)
            else {
                continue;
            };
            let Some(staging_slice) = staging.get_mut(..byte_len) else {
                continue;
            };
            if convert(
                fb_desc,
                out.framebuffer.bytes(),
                rect,
                dst_desc,
                staging_slice,
                0,
                0,
            )
            .is_err()
            {
                continue;
            }
            let srect = ScanoutRect::new(rect.x(), rect.y(), rect.width(), rect.height());
            if let Err(err) = dev.write_scanout(slot.id, srect, staging_slice, row_stride) {
                write_err = Some(err);
                break;
            }
            commit_rects.push(srect);
        }

        let out_id = out.output_id.0;
        if let Some(err) = write_err {
            out.frame_state.complete_device_commit();
            out.next_frame_due = None;
            let failed_commits = core::mem::take(&mut out.compositing_commits);
            let lost_display =
                matches!(err, DeviceError::NotHolder | DeviceError::StaleHandle).then_some(d_idx);
            if let Some(d_idx) = lost_display {
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active = false;
                    out.committed_capture_active = false;
                }
                let out_indices = if let Some(disp) = self.displays.get_mut(d_idx) {
                    disp.held = false;
                    disp.outputs.clone()
                } else {
                    Vec::new()
                };
                #[cfg(feature = "test-capture")]
                for other_idx in out_indices {
                    if let Some(other) = self.outputs.get_mut(other_idx) {
                        other.in_flight_capture_active = false;
                        other.committed_capture_active = false;
                    }
                }
                #[cfg(not(feature = "test-capture"))]
                let _ = out_indices;
            }
            for tc in failed_commits {
                self.core.resolve_commit_discarded(
                    tc.session,
                    tc.surface,
                    tc.commit_seq,
                    tc.trace,
                    now,
                    out_id,
                    None,
                );
            }
            return;
        }

        match dev.commit(out.output_id, slot.id, &commit_rects) {
            Ok(commit_id) => {
                if let Some(slot_mut) = out.scanouts.get_mut(slot_idx) {
                    slot_mut.state = ScanoutState::InFlight;
                    slot_mut.dirty = Damage::new(fb_desc);
                }
                out.in_flight_commit = Some((commit_id, slot_idx));
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active =
                        self.core.indicator().trusted_state().capture_active;
                }
                out.schedule.consume_sync_slot(now);
                let submitted_commits = core::mem::take(&mut out.compositing_commits);
                out.in_flight_commits = submitted_commits.clone();
                out.next_scanout_cursor = (slot_idx + 1) % out.scanouts.len().max(1);
                out.next_frame_due = None;
                for tc in submitted_commits {
                    self.core.record_trace(TraceRecord {
                        point: TracePointKind::CompositeSubmit,
                        time: now,
                        driver_time: now,
                        trace: tc.trace,
                        session_id: tc.session.0,
                        surface_id: tc.surface.get(),
                        commit_seq: tc.commit_seq,
                        driver_id: commit_id.0,
                        output_id: out_id,
                        focus_gen: 0,
                        outcome: TraceOutcome::Normal,
                    });
                }
            }
            Err(DeviceError::NotHolder | DeviceError::StaleHandle) => {
                out.frame_state.complete_device_commit();
                out.next_frame_due = None;
                let failed_commits = core::mem::take(&mut out.compositing_commits);
                #[cfg(feature = "test-capture")]
                {
                    out.in_flight_capture_active = false;
                    out.committed_capture_active = false;
                }
                let out_indices = if let Some(disp) = self.displays.get_mut(d_idx) {
                    disp.held = false;
                    disp.outputs.clone()
                } else {
                    Vec::new()
                };
                #[cfg(feature = "test-capture")]
                for other_idx in out_indices {
                    if let Some(other) = self.outputs.get_mut(other_idx) {
                        other.in_flight_capture_active = false;
                        other.committed_capture_active = false;
                    }
                }
                #[cfg(not(feature = "test-capture"))]
                let _ = out_indices;
                for tc in failed_commits {
                    self.core.resolve_commit_discarded(
                        tc.session,
                        tc.surface,
                        tc.commit_seq,
                        tc.trace,
                        now,
                        out_id,
                        None,
                    );
                }
            }
            Err(_) => {
                out.frame_state.complete_device_commit();
                out.next_frame_due = None;
                let failed_commits = core::mem::take(&mut out.compositing_commits);
                for tc in failed_commits {
                    self.core.resolve_commit_discarded(
                        tc.session,
                        tc.surface,
                        tc.commit_seq,
                        tc.trace,
                        now,
                        out_id,
                        None,
                    );
                }
            }
        }
    }

    fn discard_commits_for_surface(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
        now: MonoTime,
    ) {
        let mut to_discard = Vec::new();
        if let Some(job) = self.active_copy.as_ref()
            && job.session == session
            && job.surface == surface
        {
            let job = self.active_copy.take();
            if let Some(j) = job {
                let _ = self.core.finish_latched_copy(j.session, j.buf_key, false);
                if j.commit_seq != 0 {
                    to_discard.push((
                        TrackedCommit {
                            session: j.session,
                            surface: j.surface,
                            commit_seq: j.commit_seq,
                            trace: j.trace,
                        },
                        0_u32,
                        None,
                    ));
                }
            }
        }
        for out in &mut self.outputs {
            let out_id = out.output_id.0;
            let in_flight_id = out.in_flight_commit.map(|(cid, _)| cid.0);
            let mut keep_pending = Vec::with_capacity(out.pending_commits.len());
            for tc in out.pending_commits.drain(..) {
                if tc.session == session && tc.surface == surface {
                    to_discard.push((tc, out_id, None));
                } else {
                    keep_pending.push(tc);
                }
            }
            out.pending_commits = keep_pending;

            let mut keep_comp = Vec::with_capacity(out.compositing_commits.len());
            for tc in out.compositing_commits.drain(..) {
                if tc.session == session && tc.surface == surface {
                    to_discard.push((tc, out_id, None));
                } else {
                    keep_comp.push(tc);
                }
            }
            out.compositing_commits = keep_comp;

            let mut keep_flight = Vec::with_capacity(out.in_flight_commits.len());
            for tc in out.in_flight_commits.drain(..) {
                if tc.session == session && tc.surface == surface {
                    to_discard.push((tc, out_id, in_flight_id));
                } else {
                    keep_flight.push(tc);
                }
            }
            out.in_flight_commits = keep_flight;
        }
        for (tc, out_id, commit_id) in to_discard {
            self.core.resolve_commit_discarded(
                tc.session,
                tc.surface,
                tc.commit_seq,
                tc.trace,
                now,
                out_id,
                commit_id,
            );
        }
    }

    fn round_robin_conn_order(&self) -> Vec<ConnId> {
        let mut ordered = Vec::with_capacity(self.connections.len());
        if let Some(cursor) = self.rr_cursor {
            for &conn in self.connections.keys() {
                if conn > cursor {
                    ordered.push(conn);
                }
            }
            for &conn in self.connections.keys() {
                if conn <= cursor {
                    ordered.push(conn);
                }
            }
        } else {
            ordered.extend(self.connections.keys().copied());
        }
        ordered
    }

    fn flush_all_outbound<H>(&mut self, host: &mut H)
    where
        H: ServerHost<Transport: SessionTransport<Memory = M>>,
    {
        let pairs: Vec<(ConnId, ServerSessionId)> =
            self.connections.iter().map(|(&c, &s)| (c, s)).collect();
        for (conn, sess_id) in pairs {
            let dead = self.flush_session_outbound(sess_id, conn, host.transport_mut());
            if dead {
                self.core.close_session(sess_id);
                self.abort_active_copy_for(sess_id);
                self.pending_deferred_replies.remove(&sess_id);
                self.core.reclaim_closed_session(sess_id);
                host.transport_mut().close(conn);
                self.connections.remove(&conn);
                self.session_to_conn.remove(&sess_id);
            } else if self.core.session_is_closed(sess_id) {
                self.abort_active_copy_for(sess_id);
                self.try_close_transport_conn(sess_id, conn, host.transport_mut());
            }
        }
    }

    /// Flushes queued outbound frames for `session` to `conn`.
    /// Returns `true` if `transport` reported the connection closed/unknown.
    fn flush_session_outbound<T: SessionTransport>(
        &mut self,
        session: ServerSessionId,
        conn: ConnId,
        transport: &mut T,
    ) -> bool {
        let taken = transport.events_taken(conn);
        self.core.sync_transport_cursor(session, taken);

        while let Some(frame) = self.core.peek_outbound_event(session) {
            match transport.post(conn, &frame) {
                Ok(()) => {
                    self.core.commit_outbound_posted(session);
                }
                Err(TransportError::QueueFull) => break,
                Err(_) => return true,
            }
        }
        if !self.core.session_has_queued_clipboard_delivery(session)
            && let Some(reply_bytes) = self.pending_deferred_replies.remove(&session)
        {
            match transport.reply(conn, &reply_bytes) {
                Ok(()) => {}
                Err(TransportError::QueueFull) => {
                    self.pending_deferred_replies.insert(session, reply_bytes);
                }
                Err(_) => return true,
            }
        }
        false
    }

    fn abort_active_copy_for(&mut self, session: ServerSessionId) {
        if self
            .active_copy
            .as_ref()
            .is_some_and(|job| job.session == session)
        {
            self.active_copy = None;
        }
    }

    fn try_close_transport_conn<T: SessionTransport>(
        &mut self,
        session: ServerSessionId,
        conn: ConnId,
        transport: &mut T,
    ) {
        if self.core.peek_outbound_event(session).is_none()
            && !self.pending_deferred_replies.contains_key(&session)
        {
            transport.close(conn);
            self.connections.remove(&conn);
            self.session_to_conn.remove(&session);
            self.pending_deferred_replies.remove(&session);
            self.core.reclaim_closed_session(session);
        }
    }

    fn drop_pending_memories<T: SessionTransport<Memory = M>>(&mut self, transport: &mut T) {
        for bk in self.core.drain_dropped_buffers() {
            if let Some(mem) = self.buffer_memories.remove(&bk) {
                transport.drop_memory(mem);
            }
        }
    }
}

fn advance_frame_due(due: Option<MonoTime>, now: MonoTime, period_ns: u64) -> Option<MonoTime> {
    let due = due?;
    if due > now || period_ns == 0 {
        return Some(due);
    }
    let delta = u128::from(now.as_nanos() - due.as_nanos());
    let period = u128::from(period_ns);
    let steps = delta / period + 1;
    let next_ns = u128::from(due.as_nanos()).saturating_add(steps.saturating_mul(period));
    Some(MonoTime::from_nanos(
        u64::try_from(next_ns).unwrap_or(u64::MAX),
    ))
}

fn pick_scanout_format(formats: PixelFormatSet) -> Option<PixelFormat> {
    const PREFERENCE: [PixelFormat; 4] = [
        PixelFormat::Rgba8Premul,
        PixelFormat::Xrgb8888,
        PixelFormat::Argb8888Premul,
        PixelFormat::Rgb565,
    ];
    PREFERENCE.into_iter().find(|&fmt| formats.contains(fmt))
}

fn alloc_initial_scanouts<D: DisplayDevice>(
    display: &mut D,
    d_idx: usize,
    output: OutputId,
    format: PixelFormat,
    max_scanouts: u32,
    fb_desc: BufferDesc,
) -> Result<Vec<ScanoutSlot>, ServerLoopError> {
    let count = (max_scanouts.min(2) as usize).max(1);
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        let scanout = display.alloc_scanout(output, format).map_err(|error| {
            ServerLoopError::DisplayAllocFailed {
                display: d_idx,
                output,
                error,
            }
        })?;
        let mut dirty = Damage::new(fb_desc);
        dirty.add(0, 0, fb_desc.width(), fb_desc.height());
        slots.push(ScanoutSlot {
            scanout,
            state: ScanoutState::Free,
            dirty,
        });
    }
    Ok(slots)
}

fn find_free_scanout(out: &OutputRuntime) -> Option<usize> {
    let len = out.scanouts.len();
    if len == 0 {
        return None;
    }
    let start = out.next_scanout_cursor % len;
    for offset in 0..len {
        let idx = (start + offset) % len;
        if out
            .scanouts
            .get(idx)
            .is_some_and(|s| s.state == ScanoutState::Free)
        {
            return Some(idx);
        }
    }
    None
}
