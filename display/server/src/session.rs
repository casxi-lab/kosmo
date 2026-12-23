//! Server assembly: policy grants, per-session quotas, view-tree integration
//! under per-session view quotas, protocol dispatch, and conformance adapter.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

#[cfg(feature = "test-capture")]
use kosmo_capture::{CaptureId, CaptureScope, CaptureTarget};
use kosmo_clipboard::{
    ClearReason, Clipboard, DenyReason as ClipboardDenyReason, Input as ClipboardInput,
    InputSerial as ClipboardInputSerial, Limits as ClipboardLimits, Outcome as ClipboardOutcome,
    Output as ClipboardOutput, SessionKey as ClipboardSessionKey, SnapshotVersion,
};
use kosmo_compositor::{
    OutputScale, OutputTransform as CompositorTransform, PrivateCopies, ViewId, physical_dimensions,
};
use kosmo_focus::{Focus, ReservedKey};
use kosmo_indicator::{
    AppId, DEFAULT_MAX_SHORT_CODE_LEN, Indicator, IndicatorDrawPlan, MIN_RESERVED_HEIGHT,
    MIN_RESERVED_WIDTH, PolicyUpdate, ReservedRect, ShellHealth, TrustedState,
};
use kosmo_proto::{
    C_E, CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList,
    DispatchOutcome, Event, FrameHeader, InterfaceId, MAX_FRAME_V2, ObjectId, ObjectTable,
    OutputTransform, QuotaKind, RawDamageRect, ReplyStatus, Request, ServerConfig,
    SessionNegotiator, SessionPhase, SessionQuotas, SessionRole, ShellEvent, ShellLayer,
    ShellRequest, ShellStopOutcome, ShellStopScope, ShellSurfaceRole, ShellViewRole,
    ViolationReason, decode_request, degrade_key_event_for_version, encode_event,
};
use kosmo_scene::{Layer, OutputConfig, OutputKey, Rect, Size, ViewKind, ViewTree};
use kosmo_surface::Surfaces;
use kosmo_types::{
    BufferDesc, Damage, Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning,
    KeyState, ModSet, MonoTime,
};
use kosmo_wm::{
    DialogModality, NavigationAction, NoopPolicy, PageLayoutSpec, PolicyDecision, PolicyEvent,
    PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect, PolicyRejectionReason, PolicyRole,
    PolicySessionId, PolicyViewId, PopupAnchor, RegionTarget, WindowPolicy,
};

use crate::activation::{
    ActivationError, ActivationOutcome, ActivationTokenId, ActivationTokenStatus, ActivationTracker,
};

#[cfg(feature = "test-capture")]
use crate::capture_gate::CaptureError;
use crate::capture_gate::CaptureGate;
use crate::frame_schedule::{
    HostPresentationRecord, HostPresentationRing, MAX_FRAME_CREDITS, PresentationHardwareFlags,
    TraceOutcome, TracePointKind, TraceRecord, TraceRing,
};
use crate::keymap::{DEFAULT_CHECK_KEY, DEFAULT_SWITCH_KEY};
use crate::ports::{
    MAX_OUTPUTS, MAX_PRESSED, PeerId, StopProgress, StopRejected, StopReport, StopRequest,
    StopScope,
};
use crate::trusted_presentation::{
    FallbackAppIdRejected, TrustedAssetError, TrustedPresentation, fallback_app_id,
    is_fallback_app_id,
};

/// Default virtual-clock ping timeout (`2 s`) after which an unresponsive
/// graphical shell triggers server degradation controls and untrusted shell
/// bar dimming.
pub const DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS: u64 = 2_000_000_000;

/// Default refresh rate (`60 Hz` in millihertz) assigned to server-hosted virtual logical outputs.
pub const DEFAULT_VIRTUAL_REFRESH_MILLIHZ: u32 = 60_000;

/// Metadata tracked by [`ServerCore`] for each live logical output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogicalOutputMeta {
    /// Monotonic protocol logical output identifier (`0` is the initial primary output).
    pub output_id: u32,
    /// Horizontal layout origin in logical desktop coordinates.
    pub x: u32,
    /// Vertical layout origin in logical desktop coordinates.
    pub y: u32,
    /// Logical output width in pixels.
    pub logical_width: u32,
    /// Logical output height in pixels.
    pub logical_height: u32,
    /// Clockwise scan-out rotation transform.
    pub transform: OutputTransform,
    /// Rational scale numerator (`>= 1`).
    pub scale_num: u32,
    /// Rational scale denominator (`>= 1`).
    pub scale_den: u32,
    /// Nominal refresh rate in millihertz.
    pub refresh_millihz: u32,
    /// Height in pixels of the server-reserved trusted presentation strip (`0` when disabled).
    pub reserved_height: u32,
    /// `true` when created dynamically via `ShellManager.AddLogicalOutput` (server-hosted virtual output).
    pub is_virtual: bool,
}

/// Pending logical-output lifecycle event queued by [`ServerCore`] for [`crate::ServerLoop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingOutputChange {
    /// A new server-hosted virtual logical output was added.
    Added(LogicalOutputMeta),
    /// A logical output was removed and its views were migrated.
    Removed {
        /// Removed logical output identifier.
        output_id: u32,
    },
}

/// Virtual-clock delivery timeout (`5 s`) after which an undelivered or
/// unconsumed `Clipboard.SnapshotData` for a stalled reader is abandoned and
/// its global pending-read slot is returned to [`Clipboard`].
pub const CLIPBOARD_DELIVERY_TIMEOUT_NS: u64 = 5_000_000_000;

/// Protocol error detail code (`13`, matching `InterfaceId::Clipboard`) used on
/// clipboard `PermissionDenied`, `QuotaExceeded`, `InvalidArgument`, and
/// `OutOfMemory` replies so clipboard quota errors stay disjoint from
/// [`QuotaKind`] (`1..=4`).
const CLIPBOARD_ERROR_DETAIL: u32 = InterfaceId::Clipboard.number() as u32;

/// Monotonic server-assigned session identifier within one server epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServerSessionId(pub u64);

/// Error returned when constructing [`ServerCore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerInitError {
    /// View-tree configuration failed.
    Scene(kosmo_scene::ConfigError),
    /// Focus-core configuration failed.
    Focus(kosmo_focus::ConfigError),
    /// Surface-core configuration failed.
    Surfaces(kosmo_surface::ConfigError),
    /// Indicator-core configuration failed.
    IndicatorConfig(kosmo_indicator::ConfigError),
    /// Indicator-core rejected an initial reserved area configuration.
    IndicatorRejection(kosmo_indicator::Rejection),
    /// Embedded trusted-presentation bitmap decoding failed.
    TrustedAssets(TrustedAssetError),
    /// Screenshot-authorization core configuration failed.
    Capture(kosmo_capture::ConfigError),
    /// Clipboard-mediation core configuration failed.
    Clipboard(kosmo_clipboard::ConfigError),
}

/// Error returned when opening a session on [`ServerCore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerError {
    /// Maximum open session capacity was reached.
    SessionsFull,
    /// One of the pure cores rejected session registration.
    CoreRejected,
}

/// Per-peer authorization record stored in [`PolicyTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerPolicy {
    /// Granted session role flags.
    pub role: SessionRole,
    /// Optional quota override; `None` uses the table's default quotas.
    pub quotas: Option<SessionQuotas>,
}

/// Trusted policy table mapping authenticated [`PeerId`]s to [`SessionRole`]s
/// and per-session [`SessionQuotas`] (D1).
///
/// Enforces the singleton shell-role slot: at most one live session may hold
/// `SessionRole::shell == true` at a time. When a second shell-entitled peer
/// connects while a shell session is alive, `shell` is withheld until the first
/// shell session closes. Unknown peers receive [`SessionRole::RESTRICTED`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyTable {
    default_quotas: SessionQuotas,
    grants: BTreeMap<PeerId, PeerPolicy>,
    app_ids: BTreeMap<PeerId, AppId>,
    active_shell: Option<ServerSessionId>,
}

impl Default for PolicyTable {
    fn default() -> Self {
        Self::new(SessionQuotas::default())
    }
}

impl PolicyTable {
    /// Creates an empty policy table with `default_quotas` for authorized and fallback peers.
    pub fn new(default_quotas: SessionQuotas) -> Self {
        Self {
            default_quotas,
            grants: BTreeMap::new(),
            app_ids: BTreeMap::new(),
            active_shell: None,
        }
    }

    /// Inserts or replaces the policy entry for `peer`.
    pub fn insert(&mut self, peer: PeerId, role: SessionRole, quotas: Option<SessionQuotas>) {
        self.grants.insert(peer, PeerPolicy { role, quotas });
    }

    /// Builder-style helper inserting `peer` and returning `self`.
    pub fn with_peer(
        mut self,
        peer: PeerId,
        role: SessionRole,
        quotas: Option<SessionQuotas>,
    ) -> Self {
        self.insert(peer, role, quotas);
        self
    }

    /// Associates a server-trusted [`AppId`] with `peer` for verification-key
    /// identity reveal.
    ///
    /// Rejects values carrying [`FALLBACK_APP_ID_TAG`](crate::FALLBACK_APP_ID_TAG)
    /// so explicit identities stay strictly disjoint from fallback peer IDs.
    pub fn set_peer_app_id(
        &mut self,
        peer: PeerId,
        app_id: AppId,
    ) -> Result<(), FallbackAppIdRejected> {
        if is_fallback_app_id(app_id) {
            return Err(FallbackAppIdRejected(app_id));
        }
        self.app_ids.insert(peer, app_id);
        Ok(())
    }

    /// Builder-style helper setting a server-trusted [`AppId`] for `peer`.
    pub fn with_peer_app_id(
        mut self,
        peer: PeerId,
        app_id: AppId,
    ) -> Result<Self, FallbackAppIdRejected> {
        self.set_peer_app_id(peer, app_id)?;
        Ok(self)
    }

    /// Resolves the server-trusted [`AppId`] for `peer`, returning a namespaced
    /// fallback ID carrying [`FALLBACK_APP_ID_TAG`](crate::FALLBACK_APP_ID_TAG)
    /// when no explicit identity was registered.
    pub fn app_id_for(&self, peer: PeerId) -> AppId {
        self.app_ids
            .get(&peer)
            .copied()
            .unwrap_or_else(|| fallback_app_id(peer))
    }

    /// Returns the default quotas of this table.
    pub const fn default_quotas(&self) -> SessionQuotas {
        self.default_quotas
    }

    /// Returns the session currently holding the singleton `shell` slot, if any.
    pub const fn active_shell_session(&self) -> Option<ServerSessionId> {
        self.active_shell
    }

    /// Derives the component-wise ceiling [`kosmo_surface::SessionQuotas`] across
    /// the default quotas and every registered peer entry.
    ///
    /// The pure cores are built with this ceiling, so that they have room for the
    /// largest quotas that the table grants to any session.
    pub fn max_quotas(&self) -> kosmo_surface::SessionQuotas {
        let mut surfaces = self.default_quotas.max_surfaces;
        let mut views = self.default_quotas.max_views;
        let mut buffers = self.default_quotas.max_buffers;
        let mut buffer_bytes = self.default_quotas.max_buffer_bytes;

        for entry in self.grants.values() {
            if let Some(q) = entry.quotas {
                surfaces = surfaces.max(q.max_surfaces);
                views = views.max(q.max_views);
                buffers = buffers.max(q.max_buffers);
                buffer_bytes = buffer_bytes.max(q.max_buffer_bytes);
            }
        }

        kosmo_surface::SessionQuotas {
            surfaces: (surfaces as usize).max(1),
            views: (views as usize).max(1),
            buffers: (buffers as usize).max(1),
            buffer_bytes: buffer_bytes.max(1),
        }
    }

    /// Authorizes `peer` for `session`, enforcing singleton shell ownership.
    pub fn authorize(
        &mut self,
        peer: PeerId,
        session: ServerSessionId,
    ) -> (SessionRole, SessionQuotas) {
        let Some(entry) = self.grants.get(&peer).copied() else {
            return (SessionRole::RESTRICTED, self.default_quotas);
        };
        let mut role = entry.role;
        let quotas = entry.quotas.unwrap_or(self.default_quotas);
        if role.shell {
            if self.active_shell.is_none() {
                self.active_shell = Some(session);
            } else {
                role.shell = false;
            }
        }
        (role, quotas)
    }

    /// Releases the singleton shell slot if `session` held it.
    pub fn release_session(&mut self, session: ServerSessionId) {
        if self.active_shell == Some(session) {
            self.active_shell = None;
        }
    }
}

fn to_surface_quotas(q: SessionQuotas) -> kosmo_surface::SessionQuotas {
    kosmo_surface::SessionQuotas {
        surfaces: (q.max_surfaces as usize).max(1),
        views: (q.max_views as usize).max(1),
        buffers: (q.max_buffers as usize).max(1),
        buffer_bytes: q.max_buffer_bytes.max(1),
    }
}

const fn to_scene_layer(layer: PolicyLayer) -> Layer {
    match layer {
        PolicyLayer::Background => Layer::Background,
        PolicyLayer::Application => Layer::Application,
        PolicyLayer::Shell => Layer::Shell,
        PolicyLayer::Overlay => Layer::Overlay,
        PolicyLayer::Trusted => Layer::Trusted,
    }
}

const fn to_compositor_transform(transform: OutputTransform) -> CompositorTransform {
    match transform {
        OutputTransform::Normal => CompositorTransform::Normal,
        OutputTransform::Rotate90 => CompositorTransform::Rotate90,
        OutputTransform::Rotate180 => CompositorTransform::Rotate180,
        OutputTransform::Rotate270 => CompositorTransform::Rotate270,
    }
}

const fn to_scene_shell_layer(layer: ShellLayer) -> Option<Layer> {
    match layer {
        ShellLayer::Background => Some(Layer::Background),
        ShellLayer::Shell => Some(Layer::Shell),
        ShellLayer::Overlay => Some(Layer::Overlay),
        ShellLayer::Application | ShellLayer::Trusted => None,
    }
}

const fn to_scene_rect(rect: PolicyRect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

#[derive(Clone, Copy, Debug)]
struct QueuedEvent {
    object: ObjectId,
    event: Event,
    reserved: bool,
    release_buffer: Option<ObjectId>,
    is_overflow: bool,
    clipboard_delivery: Option<(u64, MonoTime)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerViewKind {
    AppView,
    Dialog {
        parent_view_key: Option<u64>,
        root_task_view_key: u64,
        modal: bool,
    },
    Popup {
        parent_view_key: u64,
    },
    Shell(ShellSurfaceRole),
}

/// Maximum number of queued reserved shell-extension events retained per session
/// in [`ServerCore`] so a stalled shell cannot accumulate unbounded notifications.
pub const MAX_RESERVED_SHELL_EVENTS: usize = 64;

#[derive(Clone, Copy, Debug)]
struct ViewRecord {
    surface_obj: ObjectId,
    surface_key: kosmo_surface::SurfaceKey,
    view_key: u64,
    width: u32,
    height: u32,
    accounted_copy_bytes: u64,
    kind: ServerViewKind,
    is_shell_owned: bool,
    version: u32,
    ready_emitted: bool,
    dismissed: bool,
    last_configure_serial: u32,
    acked_configure_serial: u32,
}

impl ViewRecord {
    const fn is_shell(self) -> bool {
        matches!(self.kind, ServerViewKind::Shell(_))
    }

    const fn is_policy_shell_overlay(self) -> bool {
        self.version >= 2
            && self.is_shell_owned
            && matches!(self.kind, ServerViewKind::Shell(ShellSurfaceRole::Overlay))
    }

    const fn is_popup(self) -> bool {
        matches!(self.kind, ServerViewKind::Popup { .. })
    }

    const fn is_dialog(self) -> bool {
        matches!(self.kind, ServerViewKind::Dialog { .. })
    }

    const fn dialog_parent_root(self) -> Option<u64> {
        match self.kind {
            ServerViewKind::AppView => Some(self.view_key),
            ServerViewKind::Dialog {
                root_task_view_key, ..
            } => Some(root_task_view_key),
            ServerViewKind::Popup { .. } | ServerViewKind::Shell(_) => None,
        }
    }

    const fn uses_transparent_copy(self) -> bool {
        match self.kind {
            ServerViewKind::AppView => false,
            ServerViewKind::Dialog { .. } | ServerViewKind::Popup { .. } => true,
            ServerViewKind::Shell(_) => self.version >= 2,
        }
    }

    const fn popup_parent(self) -> Option<u64> {
        match self.kind {
            ServerViewKind::Popup { parent_view_key } => Some(parent_view_key),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingPing {
    serial: u32,
    sent_at: MonoTime,
    timed: bool,
}

/// Per-surface commit metadata awaiting latch/copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingCommitMeta {
    seq: u64,
    trace: u64,
    urgent: bool,
}

/// Per-`FrameCredit` object state inside a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameCreditEntry {
    /// `Some(surface)` for `Surface.RequestFrame`; `None` for session-wide `Session.Bind(15)`.
    surface: Option<ObjectId>,
    /// Last delivered `target_time` (only advanced after `enqueue_ordinary` succeeds).
    last_time: u64,
}

/// Lifecycle state of a live `PresentationFeedback` object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedbackStatus {
    /// Waiting for commit presentation or discard.
    Pending,
    /// Ordinary feedback delivery was dropped by outbound overflow; stays live for
    /// client `Destroy` and never emits any late `Presented` or `Discarded`.
    OverflowDropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeedbackEntry {
    surface: ObjectId,
    commit_seq: u64,
    status: FeedbackStatus,
}

/// Maximum number of recently resolved commits retained per session so a
/// `Surface.RequestFeedback` immediately following a discard or presentation resolves cleanly.
const MAX_RECENT_RESOLVED: usize = 32;

/// Maximum number of server-routed input `trace` IDs retained per session for urgent validation.
const MAX_ROUTED_INPUT_TRACES: usize = 32;

/// Maximum number of recently retired `PresentationFeedback` IDs retained per session.
const MAX_RETIRED_FEEDBACKS: usize = 64;

/// Per-session state held inside [`ServerCore`].
#[derive(Clone, Debug)]
pub struct SessionState {
    id: ServerSessionId,
    peer: PeerId,
    role: SessionRole,
    quotas: SessionQuotas,
    supports_shell_extension: bool,
    negotiator: SessionNegotiator,
    empty_table: ObjectTable,
    closed: bool,
    queued_count: u64,
    next_ping_serial: u32,
    pending_pings: VecDeque<PendingPing>,
    events: VecDeque<QueuedEvent>,
    queued_shell_events: usize,
    shell_events_overflowed: bool,
    in_overflow: bool,
    lost_sent: bool,
    overflow_lost_configures: BTreeSet<ObjectId>,
    surfaces: BTreeMap<ObjectId, kosmo_surface::SurfaceKey>,
    surface_views: BTreeMap<ObjectId, ObjectId>,
    surface_pending_damage: BTreeMap<ObjectId, DamageRectList>,
    surface_pending_commit: BTreeMap<ObjectId, PendingCommitMeta>,
    reading_buffers: BTreeSet<kosmo_surface::BufferKey>,
    buffers: BTreeMap<ObjectId, kosmo_surface::BufferKey>,
    views: BTreeMap<ObjectId, ViewRecord>,
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    clipboard_obj: Option<ObjectId>,
    clipboard_quota_bytes: u64,
    last_routed_input_serial: u64,
    shell_manager: Option<ObjectId>,
    shell_manager_version: u32,
    outputs: BTreeSet<ObjectId>,
    unresponsive: bool,
    next_configure_serial: u32,
    pending_configure_serials: BTreeMap<ObjectId, VecDeque<u32>>,
    frame_credits: BTreeMap<ObjectId, FrameCreditEntry>,
    surface_credits: BTreeMap<ObjectId, u32>,
    session_credits: u32,
    feedbacks: BTreeMap<ObjectId, FeedbackEntry>,
    retired_feedbacks: VecDeque<ObjectId>,
    recent_discarded_commits: VecDeque<(ObjectId, u64, u64)>,
    recent_presented_commits: VecDeque<(ObjectId, u64, MonoTime, u64)>,
    routed_input_traces: VecDeque<u64>,
    rejected_zero_credit_commits: u64,
    pending_releases: usize,
    transport_posted_total: u64,
    transport_events_taken: u64,
    transport_unconsumed_ordinary: VecDeque<u64>,
    transport_pending_releases: VecDeque<(u64, ObjectId)>,
    transport_pending_clipboard_reads: VecDeque<(u64, u64, MonoTime)>,
    transport_overflow_seq: Option<u64>,
}

impl SessionState {
    fn new(
        id: ServerSessionId,
        peer: PeerId,
        role: SessionRole,
        quotas: SessionQuotas,
        config: ServerConfig,
    ) -> Self {
        let mut empty_table = ObjectTable::new_connected();
        empty_table.remove(ObjectId::SESSION);
        Self {
            id,
            peer,
            role,
            quotas,
            supports_shell_extension: config.supports_shell_extension,
            negotiator: SessionNegotiator::new(config, role),
            empty_table,
            closed: false,
            queued_count: 0,
            next_ping_serial: 1,
            pending_pings: VecDeque::new(),
            events: VecDeque::new(),
            queued_shell_events: 0,
            shell_events_overflowed: false,
            in_overflow: false,
            lost_sent: false,
            overflow_lost_configures: BTreeSet::new(),
            surfaces: BTreeMap::new(),
            surface_views: BTreeMap::new(),
            surface_pending_damage: BTreeMap::new(),
            surface_pending_commit: BTreeMap::new(),
            reading_buffers: BTreeSet::new(),
            buffers: BTreeMap::new(),
            views: BTreeMap::new(),
            seat: None,
            keyboard: None,
            clipboard_obj: None,
            clipboard_quota_bytes: 0,
            last_routed_input_serial: 0,
            shell_manager: None,
            shell_manager_version: 0,
            outputs: BTreeSet::new(),
            unresponsive: false,
            next_configure_serial: 1,
            pending_configure_serials: BTreeMap::new(),
            frame_credits: BTreeMap::new(),
            surface_credits: BTreeMap::new(),
            session_credits: 0,
            feedbacks: BTreeMap::new(),
            retired_feedbacks: VecDeque::new(),
            recent_discarded_commits: VecDeque::new(),
            recent_presented_commits: VecDeque::new(),
            routed_input_traces: VecDeque::new(),
            rejected_zero_credit_commits: 0,
            pending_releases: 0,
            transport_posted_total: 0,
            transport_events_taken: 0,
            transport_unconsumed_ordinary: VecDeque::new(),
            transport_pending_releases: VecDeque::new(),
            transport_pending_clipboard_reads: VecDeque::new(),
            transport_overflow_seq: None,
        }
    }

    /// Server-assigned session identifier.
    pub const fn id(&self) -> ServerSessionId {
        self.id
    }

    /// Authenticated peer identity.
    pub const fn peer(&self) -> PeerId {
        self.peer
    }

    /// Effective role granted to this session.
    pub const fn role(&self) -> SessionRole {
        self.role
    }

    /// Effective resource quotas for this session.
    pub const fn quotas(&self) -> SessionQuotas {
        self.quotas
    }

    /// Whether this session is offered the privileged shell extension (`0x0100..=0x01FF`).
    pub const fn offers_shell_extensions(&self) -> bool {
        self.role.shell && self.supports_shell_extension
    }

    /// Whether the session is closed.
    pub fn is_closed(&self) -> bool {
        self.closed || self.negotiator.phase() == SessionPhase::Closed
    }

    /// Current protocol lifecycle phase.
    pub const fn phase(&self) -> SessionPhase {
        if self.closed {
            SessionPhase::Closed
        } else {
            self.negotiator.phase()
        }
    }

    /// Live object table (`empty` once closed).
    pub fn object_table(&self) -> &ObjectTable {
        if self.closed {
            &self.empty_table
        } else {
            self.negotiator.object_table()
        }
    }

    /// Number of live child objects owned by this session (`0` once closed).
    pub fn live_child_objects(&self) -> usize {
        if self.closed {
            return 0;
        }
        self.surfaces.len()
            + self.views.len()
            + self.buffers.len()
            + self.outputs.len()
            + usize::from(self.seat.is_some())
            + usize::from(self.keyboard.is_some())
            + usize::from(self.clipboard_obj.is_some())
            + usize::from(self.shell_manager.is_some())
    }

    /// Number of outbound events waiting in the queue.
    pub fn queued_events(&self) -> usize {
        self.events.len()
    }

    /// Allocated slot capacity of the outbound event queue.
    pub fn events_capacity(&self) -> usize {
        self.events.capacity()
    }

    /// Number of queued requests processed so far.
    pub const fn queued_request_count(&self) -> u64 {
        self.queued_count
    }

    /// Pending buffer-release obligations (`0` once closed):
    /// pending `Committed` surfaces + latched `Reading` buffers + unread `Buffer.Released` events.
    pub fn pending_release_obligations(&self) -> usize {
        if self.closed {
            0
        } else {
            self.surface_pending_damage
                .len()
                .saturating_add(self.reading_buffers.len())
                .saturating_add(self.pending_releases)
        }
    }

    /// Pending merged damage rectangles for `surface`, if any.
    pub fn pending_surface_damage(&self, surface: ObjectId) -> Option<DamageRectList> {
        self.surface_pending_damage.get(&surface).copied()
    }

    /// Scene key corresponding to this session.
    pub const fn scene_key(&self) -> kosmo_scene::SessionKey {
        kosmo_scene::SessionKey::new(self.id.0)
    }

    /// Focus key corresponding to this session.
    pub const fn focus_key(&self) -> kosmo_focus::SessionKey {
        kosmo_focus::SessionKey::new(self.id.0)
    }

    /// Surface key corresponding to this session.
    pub const fn surface_key(&self) -> kosmo_surface::SessionKey {
        kosmo_surface::SessionKey::new(self.id.0)
    }

    fn ordinary_queued_count(&self) -> usize {
        self.events
            .iter()
            .filter(|ev| !ev.reserved)
            .count()
            .saturating_add(self.transport_unconsumed_ordinary.len())
    }

    /// Whether `surface` is credit-paced (has a live per-surface or session-wide `FrameCredit`).
    pub fn surface_has_live_frame_credit(&self, surface: ObjectId) -> bool {
        self.frame_credits
            .values()
            .any(|fc| fc.surface.is_none() || fc.surface == Some(surface))
    }

    /// Effective frame credit balance available to `surface`, capped at [`MAX_FRAME_CREDITS`]
    /// regardless of how many `FrameCredit` objects the client created.
    pub fn surface_frame_credits(&self, surface: ObjectId) -> u32 {
        let per_surface = self.surface_credits.get(&surface).copied().unwrap_or(0);
        per_surface
            .saturating_add(self.session_credits)
            .min(MAX_FRAME_CREDITS)
    }

    /// Total current frame credits across all surfaces and session-wide buckets in this session.
    pub fn total_frame_credits(&self) -> u32 {
        let per_surface_sum = self
            .surface_credits
            .values()
            .copied()
            .fold(0_u32, u32::saturating_add);
        per_surface_sum.saturating_add(self.session_credits)
    }

    /// Number of live `FrameCredit` objects in this session.
    pub fn live_frame_credit_count(&self) -> usize {
        self.frame_credits.len()
    }

    /// Number of live `PresentationFeedback` objects in this session.
    pub fn live_feedback_count(&self) -> usize {
        self.feedbacks.len()
    }

    /// Number of paced commits rejected due to zero frame credits.
    pub const fn rejected_zero_credit_commits(&self) -> u64 {
        self.rejected_zero_credit_commits
    }

    /// Whether `credit_obj` can accept another credit grant without exceeding [`MAX_FRAME_CREDITS`].
    ///
    /// For session-wide `FrameCredit` (`None`), checks against the highest per-surface credit
    /// balance in this session so `per_surface + session_credits <= MAX_FRAME_CREDITS` holds
    /// for every surface when mixing surface-bound and session-wide `FrameCredit` objects.
    fn credit_target_needs_grant(&self, surface: Option<ObjectId>) -> bool {
        match surface {
            Some(surf) => self.surface_frame_credits(surf) < MAX_FRAME_CREDITS,
            None => {
                let max_per_surface = self.surface_credits.values().copied().max().unwrap_or(0);
                self.session_credits.saturating_add(max_per_surface) < MAX_FRAME_CREDITS
            }
        }
    }

    fn grant_credit_for_target(&mut self, surface: Option<ObjectId>) {
        if !self.credit_target_needs_grant(surface) {
            return;
        }
        match surface {
            Some(surf) => {
                let slot = self.surface_credits.entry(surf).or_insert(0);
                *slot = (*slot).saturating_add(1).min(MAX_FRAME_CREDITS);
            }
            None => {
                self.session_credits = self
                    .session_credits
                    .saturating_add(1)
                    .min(MAX_FRAME_CREDITS);
            }
        }
    }

    fn try_consume_frame_credit(&mut self, surface: ObjectId) -> bool {
        if let Some(bal) = self.surface_credits.get_mut(&surface)
            && *bal > 0
        {
            *bal -= 1;
            return true;
        }
        if self.session_credits > 0 {
            self.session_credits -= 1;
            return true;
        }
        false
    }

    fn record_routed_input_trace(&mut self, trace: u64) {
        if trace == 0 {
            return;
        }
        if self.routed_input_traces.len() >= MAX_ROUTED_INPUT_TRACES {
            self.routed_input_traces.pop_front();
        }
        self.routed_input_traces.push_back(trace);
    }

    fn consume_routed_input_trace(&mut self, trace: u64) -> bool {
        if trace == 0 {
            return false;
        }
        let Some(pos) = self.routed_input_traces.iter().position(|&t| t == trace) else {
            return false;
        };
        self.routed_input_traces.remove(pos);
        true
    }

    fn record_retired_feedback(&mut self, fb_id: ObjectId) {
        if self.retired_feedbacks.len() >= MAX_RETIRED_FEEDBACKS {
            self.retired_feedbacks.pop_front();
        }
        self.retired_feedbacks.push_back(fb_id);
    }

    fn record_recent_discarded(&mut self, surface: ObjectId, commit_seq: u64, trace: u64) {
        if self.recent_discarded_commits.len() >= MAX_RECENT_RESOLVED {
            self.recent_discarded_commits.pop_front();
        }
        self.recent_discarded_commits
            .push_back((surface, commit_seq, trace));
    }

    fn take_recent_discarded(&mut self, surface: ObjectId, commit_seq: u64) -> Option<u64> {
        let pos = self
            .recent_discarded_commits
            .iter()
            .position(|&(s, seq, _)| s == surface && seq == commit_seq)?;
        self.recent_discarded_commits
            .remove(pos)
            .map(|(_, _, trace)| trace)
    }

    fn record_recent_presented(
        &mut self,
        surface: ObjectId,
        commit_seq: u64,
        time: MonoTime,
        trace: u64,
    ) {
        if self.recent_presented_commits.len() >= MAX_RECENT_RESOLVED {
            self.recent_presented_commits.pop_front();
        }
        self.recent_presented_commits
            .push_back((surface, commit_seq, time, trace));
    }

    fn alloc_configure_serial(&mut self, view: ObjectId) -> u32 {
        let serial = self.next_configure_serial;
        self.next_configure_serial = self.next_configure_serial.wrapping_add(1).max(1);
        let queue = self.pending_configure_serials.entry(view).or_default();
        if queue.len() >= MAX_RETIRED_FEEDBACKS {
            queue.pop_front();
        }
        queue.push_back(serial);
        serial
    }

    fn ack_configure_serial(&mut self, view: ObjectId, serial: u32) -> bool {
        if serial == 0 {
            return false;
        }
        let Some(rec) = self.views.get_mut(&view) else {
            return false;
        };
        if rec.is_shell() || rec.is_popup() || rec.version < 2 {
            return false;
        }
        if serial <= rec.acked_configure_serial {
            return false;
        }
        let Some(queue) = self.pending_configure_serials.get_mut(&view) else {
            return false;
        };
        let Some(pos) = queue.iter().position(|&s| s == serial) else {
            return false;
        };
        for _ in 0..=pos {
            queue.pop_front();
        }
        rec.acked_configure_serial = serial;
        true
    }

    fn take_recent_presented(
        &mut self,
        surface: ObjectId,
        commit_seq: u64,
    ) -> Option<(MonoTime, u64)> {
        let pos = self
            .recent_presented_commits
            .iter()
            .position(|&(s, seq, _, _)| s == surface && seq == commit_seq)?;
        self.recent_presented_commits
            .remove(pos)
            .map(|(_, _, time, trace)| (time, trace))
    }

    fn enqueue_ordinary(
        &mut self,
        object: ObjectId,
        event: Event,
        affected_view: Option<ObjectId>,
    ) -> bool {
        if self.closed {
            return false;
        }
        if self.in_overflow {
            if let Some(view) = affected_view {
                self.overflow_lost_configures.insert(view);
            }
            return false;
        }
        if self.ordinary_queued_count() >= C_E {
            self.in_overflow = true;
            if let Some(view) = affected_view {
                self.overflow_lost_configures.insert(view);
            }
            // `KeyboardOverflow` is a `Keyboard` event and only meaningful once a `Keyboard` is
            // bound; if overflow triggers before `Seat.GetKeyboard`, fall back to `ObjectId::SESSION`
            // (matching `LoopbackServer` behavior for pre-keyboard `C_E` overflow).
            let overflow_obj = self.keyboard.unwrap_or(ObjectId::SESSION);
            self.events.push_back(QueuedEvent {
                object: overflow_obj,
                event: Event::KeyboardOverflow,
                reserved: true,
                release_buffer: None,
                is_overflow: true,
                clipboard_delivery: None,
            });
            return false;
        }
        self.events.push_back(QueuedEvent {
            object,
            event,
            reserved: false,
            release_buffer: None,
            is_overflow: false,
            clipboard_delivery: None,
        });
        true
    }

    fn enqueue_reserved(
        &mut self,
        object: ObjectId,
        event: Event,
        release_buffer: Option<ObjectId>,
    ) {
        if let Event::Shell(ref shell_evt) = event {
            if self.queued_shell_events >= MAX_RESERVED_SHELL_EVENTS {
                self.shell_events_overflowed = true;
                if matches!(shell_evt, ShellEvent::Configure { .. }) {
                    // Preserve ShellSurface.Configure by evicting the oldest non-Configure
                    // shell notification so the queue stays strictly bounded.
                    if let Some(pos) = self.events.iter().position(|q| {
                        matches!(q.event, Event::Shell(ref se) if !matches!(se, ShellEvent::Configure { .. }))
                    }) {
                        self.events.remove(pos);
                        self.queued_shell_events = self.queued_shell_events.saturating_sub(1);
                    } else {
                        return;
                    }
                } else {
                    return;
                }
            }
            self.queued_shell_events = self.queued_shell_events.saturating_add(1);
        }
        if release_buffer.is_some() {
            self.pending_releases = self.pending_releases.saturating_add(1);
        }
        self.events.push_back(QueuedEvent {
            object,
            event,
            reserved: true,
            release_buffer,
            is_overflow: false,
            clipboard_delivery: None,
        });
    }

    fn enqueue_reserved_clipboard(
        &mut self,
        object: ObjectId,
        event: Event,
        generation: u64,
        enqueued_at: MonoTime,
    ) {
        self.events.push_back(QueuedEvent {
            object,
            event,
            reserved: true,
            release_buffer: None,
            is_overflow: false,
            clipboard_delivery: Some((generation, enqueued_at)),
        });
    }
}

/// Readback plan returned by [`ServerCore::authorize_capture_readback`].
#[cfg(feature = "test-capture")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureReadbackPlan {
    /// Whole-output readback (`AllOutputs` or `Output`) with placed
    /// uncapturable surface rectangles and the output's reserved strip.
    Output {
        mask_rects: Vec<Rect>,
        reserved_rect: Rect,
    },
    /// Isolated single-surface readback (`CaptureTarget::Surface`): reads
    /// solely from that surface's private copy clipped to `(width, height)`,
    /// never exposing other sessions or shell surfaces.
    Surface {
        view_id: ViewId,
        width: u32,
        height: u32,
        is_uncapturable: bool,
    },
}

/// Result of dispatching one inbound client frame on [`ServerCore::send_request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceStep {
    /// Encoded `Welcome` or `Reply` frame for synchronous calls, if any.
    pub reply: Option<Vec<u8>>,
    /// Whether the session is now closed.
    pub closed: bool,
}

/// Outcome of dispatching a raw device record through [`ServerCore::handle_reserved_record`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservedRecordOutcome {
    /// Record did not match the reserved key table; pass to [`crate::InputPipeline`].
    NotReserved,
    /// Stop key pressed with an active foreground session; submit [`StopRequest`] immediately.
    Stop(StopRequest),
    /// Reserved key handled internally (release, no foreground session, or global key).
    Handled,
}

/// Latched surface copy job metadata returned by [`ServerCore::latch_surface_for_copy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatchedSurfaceCopy {
    /// Owning session identifier.
    pub session: ServerSessionId,
    /// Surface object identifier.
    pub surface: ObjectId,
    /// Associated view key in [`ViewTree`] / [`PrivateCopies`].
    pub view_key: u64,
    /// Latched client buffer key in [`Surfaces`].
    pub buffer: kosmo_surface::BufferKey,
    /// Client buffer description.
    pub desc: BufferDesc,
    /// Merged damage region to copy into the view's private copy.
    pub damage: Damage,
    /// Commit sequence number of the latched commit (`0` if unrecorded).
    pub commit_seq: u64,
    /// Input correlation trace identifier (`0` if unlinked).
    pub trace: u64,
    /// Whether this commit was authorized by a server-routed input `trace`.
    pub urgent: bool,
}

/// Display server core assembling [`PolicyTable`], [`Surfaces`], [`ViewTree`],
/// [`Focus`], [`PrivateCopies`], and a [`WindowPolicy`].
pub struct ServerCore<P: WindowPolicy> {
    base_config: ServerConfig,
    max_sessions: usize,
    core_max_quotas: kosmo_surface::SessionQuotas,
    policy_table: PolicyTable,
    policy: P,
    scene: ViewTree,
    focus: Focus,
    surfaces: Surfaces,
    indicator: Indicator,
    trusted_presentation: TrustedPresentation,
    capture: CaptureGate,
    clipboard: Clipboard,
    clipboard_generation: u64,
    clipboard_min_fresh_serial: u64,
    shell_unresponsive_timeout_ns: u64,
    view_unresponsive_timeout_ns: u64,
    last_liveness_now: MonoTime,
    shell_ping_timed_out: bool,
    activation: ActivationTracker,
    latest_input_serial: u64,
    pre_shell_focus: Option<u64>,
    navigation_actions: VecDeque<NavigationAction>,
    cascade_dismissed_popups: BTreeSet<u64>,
    copies: PrivateCopies,
    sessions: BTreeMap<ServerSessionId, SessionState>,
    view_to_session: BTreeMap<u64, (ServerSessionId, ObjectId, ObjectId)>,
    surface_to_session: BTreeMap<u64, (ServerSessionId, ObjectId)>,
    buffer_to_session: BTreeMap<u64, (ServerSessionId, ObjectId)>,
    pressed_key_details: BTreeMap<HidUsage, KeyEvent>,
    next_session_key: u64,
    next_surface_key: u64,
    next_buffer_key: u64,
    next_view_key: u64,
    next_trace_id: u64,
    policy_rejections: u64,
    stop_no_foreground_count: u64,
    scene_dirty_outputs: BTreeSet<kosmo_scene::OutputKey>,
    indicator_dirty_outputs: BTreeSet<kosmo_scene::OutputKey>,
    logical_outputs: BTreeMap<u32, LogicalOutputMeta>,
    next_logical_output_id: u32,
    trusted_bar_height: u32,
    pending_output_changes: VecDeque<PendingOutputChange>,
    last_created_buffer: Option<(ServerSessionId, kosmo_surface::BufferKey)>,
    dropped_buffer_keys: Vec<kosmo_surface::BufferKey>,
    pending_shell_stops: VecDeque<StopRequest>,
    destroyed_surfaces: Vec<(ServerSessionId, ObjectId)>,
    urgent_commit_surfaces: Vec<(ServerSessionId, ObjectId)>,
    trace_ring: TraceRing,
    trace_now: MonoTime,
    host_presentation_records: HostPresentationRing,
    host_hardware_violation_count: u64,
}

impl<P: WindowPolicy> ServerCore<P> {
    /// Builds a [`ServerCore`] with a single output sized from `base_config`
    /// whose pure cores are bounded by `max_sessions` and [`PolicyTable::max_quotas`].
    pub fn new(
        base_config: ServerConfig,
        max_sessions: usize,
        reserved_keys: &[ReservedKey],
        policy_table: PolicyTable,
        policy: P,
    ) -> Result<Self, ServerInitError> {
        if base_config.output_width == 0 || base_config.output_height == 0 {
            return Err(ServerInitError::Scene(
                kosmo_scene::ConfigError::EmptyOutput(kosmo_scene::OutputKey::new(0)),
            ));
        }
        Self::new_with_outputs(
            base_config,
            &[Size::new(
                base_config.output_width,
                base_config.output_height,
            )],
            max_sessions,
            reserved_keys,
            policy_table,
            policy,
        )
    }

    /// Builds a [`ServerCore`] with explicit `output_sizes`, notifying `policy`
    /// for each output `0..output_sizes.len()`.
    pub fn new_with_outputs(
        base_config: ServerConfig,
        output_sizes: &[Size],
        max_sessions: usize,
        reserved_keys: &[ReservedKey],
        policy_table: PolicyTable,
        policy: P,
    ) -> Result<Self, ServerInitError> {
        let configs: Vec<OutputConfig> = output_sizes
            .iter()
            .copied()
            .map(OutputConfig::unreserved)
            .collect();
        Self::new_with_output_configs(
            base_config,
            &configs,
            max_sessions,
            reserved_keys,
            policy_table,
            policy,
        )
    }

    /// Builds a [`ServerCore`] with explicit [`OutputConfig`] entries (including
    /// optional per-output trusted reserved areas), initializing both
    /// [`ViewTree`] and [`Indicator`] atomically.
    pub fn new_with_output_configs(
        base_config: ServerConfig,
        output_configs: &[OutputConfig],
        max_sessions: usize,
        reserved_keys: &[ReservedKey],
        policy_table: PolicyTable,
        policy: P,
    ) -> Result<Self, ServerInitError> {
        let ceiling = policy_table.max_quotas();
        let default_sq = to_surface_quotas(policy_table.default_quotas());
        let surfaces = Surfaces::new(kosmo_surface::Limits {
            sessions: max_sessions,
            default_quotas: default_sq,
            max_quotas: ceiling,
        })
        .map_err(ServerInitError::Surfaces)?;

        let total_views = max_sessions.saturating_mul(ceiling.views);
        let max_outputs = output_configs.len().max(kosmo_scene::DEFAULT_MAX_OUTPUTS);
        let scene = ViewTree::new_with_config(
            output_configs,
            kosmo_scene::Limits {
                views: total_views,
                views_per_session: ceiling.views,
            },
            max_outputs,
        )
        .map_err(ServerInitError::Scene)?;

        let focus = Focus::new(
            base_config.epoch,
            FocusGen::new(0),
            reserved_keys,
            kosmo_focus::Limits {
                sessions: max_sessions,
                views: total_views,
                pressed_keys: MAX_PRESSED,
            },
        )
        .map_err(ServerInitError::Focus)?;

        let mut indicator = Indicator::new(kosmo_indicator::Limits {
            outputs: max_outputs,
            max_short_code_len: DEFAULT_MAX_SHORT_CODE_LEN,
        })
        .map_err(ServerInitError::IndicatorConfig)?;
        let trusted_presentation =
            TrustedPresentation::new().map_err(ServerInitError::TrustedAssets)?;
        let capture = CaptureGate::new().map_err(ServerInitError::Capture)?;
        let clipboard = Clipboard::new(base_config.epoch, ClipboardLimits::DEFAULT)
            .map_err(ServerInitError::Clipboard)?;

        let mut scene_dirty_outputs = BTreeSet::new();
        let mut indicator_dirty_outputs = BTreeSet::new();
        let mut logical_outputs = BTreeMap::new();
        let mut cursor_x = 0_u32;
        for (idx, cfg) in output_configs.iter().enumerate() {
            let output_id = u32::try_from(idx)
                .map_err(|_| ServerInitError::Scene(kosmo_scene::ConfigError::NoOutput))?;
            let reserved_height = cfg.reserved.map_or(0, |r| r.height);
            logical_outputs.insert(
                output_id,
                LogicalOutputMeta {
                    output_id,
                    x: cursor_x,
                    y: 0,
                    logical_width: cfg.size.width,
                    logical_height: cfg.size.height,
                    transform: OutputTransform::Normal,
                    scale_num: 1,
                    scale_den: 1,
                    refresh_millihz: DEFAULT_VIRTUAL_REFRESH_MILLIHZ,
                    reserved_height,
                    is_virtual: false,
                },
            );
            cursor_x = cursor_x.saturating_add(cfg.size.width);
            if let Some(res) = cfg.reserved {
                let out_u64 = idx as u64;
                let ind_out = kosmo_indicator::OutputKey::new(out_u64);
                let rect = ReservedRect::new(res.x, res.y, res.width, res.height);
                if let kosmo_indicator::Outcome::Rejected(rej) =
                    indicator.step(kosmo_indicator::Input::OutputReservedConfigured {
                        output: ind_out,
                        rect,
                    })
                {
                    return Err(ServerInitError::IndicatorRejection(rej));
                }
                let scene_out = kosmo_scene::OutputKey::new(out_u64);
                scene_dirty_outputs.insert(scene_out);
                indicator_dirty_outputs.insert(scene_out);
            }
        }
        let next_logical_output_id = u32::try_from(output_configs.len())
            .map_err(|_| ServerInitError::Scene(kosmo_scene::ConfigError::NoOutput))?;
        let trusted_bar_height = output_configs
            .first()
            .and_then(|c| c.reserved)
            .map_or(0, |r| r.height);

        let mut core = Self {
            base_config,
            max_sessions,
            core_max_quotas: ceiling,
            policy_table,
            policy,
            scene,
            focus,
            surfaces,
            indicator,
            trusted_presentation,
            capture,
            clipboard,
            clipboard_generation: 0,
            clipboard_min_fresh_serial: 0,
            shell_unresponsive_timeout_ns: DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS,
            view_unresponsive_timeout_ns: DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS,
            last_liveness_now: MonoTime::ZERO,
            shell_ping_timed_out: false,
            activation: ActivationTracker::default(),
            latest_input_serial: 0,
            pre_shell_focus: None,
            navigation_actions: VecDeque::new(),
            cascade_dismissed_popups: BTreeSet::new(),
            copies: PrivateCopies::new(),
            sessions: BTreeMap::new(),
            view_to_session: BTreeMap::new(),
            surface_to_session: BTreeMap::new(),
            buffer_to_session: BTreeMap::new(),
            pressed_key_details: BTreeMap::new(),
            next_session_key: 1,
            next_surface_key: 1,
            next_buffer_key: 1,
            next_view_key: 1,
            next_trace_id: 1,
            policy_rejections: 0,
            stop_no_foreground_count: 0,
            scene_dirty_outputs,
            indicator_dirty_outputs,
            logical_outputs,
            next_logical_output_id,
            trusted_bar_height,
            pending_output_changes: VecDeque::new(),
            last_created_buffer: None,
            dropped_buffer_keys: Vec::new(),
            pending_shell_stops: VecDeque::new(),
            destroyed_surfaces: Vec::new(),
            urgent_commit_surfaces: Vec::new(),
            trace_ring: TraceRing::default(),
            trace_now: MonoTime::ZERO,
            host_presentation_records: HostPresentationRing::default(),
            host_hardware_violation_count: 0,
        };

        let mut decisions = Vec::new();
        for (idx, cfg) in output_configs.iter().enumerate() {
            let output_id = u32::try_from(idx)
                .map_err(|_| ServerInitError::Scene(kosmo_scene::ConfigError::NoOutput))?;
            core.policy.handle(
                PolicyEvent::OutputConfigured {
                    output: PolicyOutputId(output_id),
                    width: cfg.size.width,
                    height: cfg.size.height,
                },
                &mut decisions,
            );
        }
        core.apply_policy_decisions(&decisions);
        Ok(core)
    }

    /// Opens a new session authenticated as `peer`, applying [`PolicyTable`] grants.
    pub fn open_session(&mut self, peer: PeerId) -> Result<ServerSessionId, ServerError> {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-server::open_session");
        let live_sessions = self.sessions.values().filter(|s| !s.closed).count();
        if live_sessions >= self.max_sessions {
            return Err(ServerError::SessionsFull);
        }
        let session_id = ServerSessionId(self.next_session_key);
        let (role, quotas) = self.policy_table.authorize(peer, session_id);
        let surf_sess = kosmo_surface::SessionKey::new(session_id.0);
        let focus_sess = kosmo_focus::SessionKey::new(session_id.0);

        let surf_quotas = to_surface_quotas(quotas);
        if !matches!(
            self.surfaces.step(kosmo_surface::Input::CreateSession {
                session: surf_sess,
                quotas: Some(surf_quotas),
            }),
            kosmo_surface::Outcome::Accepted(_)
        ) {
            self.policy_table.release_session(session_id);
            return Err(ServerError::CoreRejected);
        }
        // Advance immediately once Surfaces accepted `session_id` (`last_session` updated).
        self.next_session_key = self.next_session_key.saturating_add(1);

        if !matches!(
            self.focus.step(kosmo_focus::Input::RegisterSession {
                session: focus_sess
            }),
            kosmo_focus::Outcome::Accepted(_)
        ) {
            let _ = self
                .surfaces
                .step(kosmo_surface::Input::CloseSession { session: surf_sess });
            self.policy_table.release_session(session_id);
            return Err(ServerError::CoreRejected);
        }

        let mut sess_cfg = self.base_config;
        sess_cfg.quotas = quotas;
        let state = SessionState::new(session_id, peer, role, quotas, sess_cfg);
        self.sessions.insert(session_id, state);
        Ok(session_id)
    }

    /// Read-only access to the [`ViewTree`].
    pub const fn scene(&self) -> &ViewTree {
        &self.scene
    }

    /// Read-only access to the [`Focus`] core.
    pub const fn focus(&self) -> &Focus {
        &self.focus
    }

    /// Read-only access to the [`Surfaces`] core.
    pub const fn surfaces(&self) -> &Surfaces {
        &self.surfaces
    }

    /// Read-only access to the trusted [`Indicator`] pure core.
    pub const fn indicator(&self) -> &Indicator {
        &self.indicator
    }

    /// Current logical [`TrustedState`] held by the trusted indicator core.
    pub const fn trusted_state(&self) -> TrustedState {
        self.indicator.trusted_state()
    }

    /// Read-only access to the outer [`TrustedPresentation`] blitter and
    /// server-trusted [`AppBitmapRegistry`](crate::AppBitmapRegistry).
    pub const fn trusted_presentation(&self) -> &TrustedPresentation {
        &self.trusted_presentation
    }

    /// Mutable access to [`TrustedPresentation`] (e.g. to register server-approved
    /// foreground application identity bitmaps).
    pub const fn trusted_presentation_mut(&mut self) -> &mut TrustedPresentation {
        &mut self.trusted_presentation
    }

    /// Physical HID usage treated as the server-reserved foreground verification key.
    pub const fn check_key(&self) -> HidUsage {
        DEFAULT_CHECK_KEY
    }

    /// Physical HID usage used for degraded application switching.
    pub const fn switch_key(&self) -> HidUsage {
        DEFAULT_SWITCH_KEY
    }

    /// Associates a server-trusted [`AppId`] with `peer` and synchronizes the
    /// foreground indicator identity if `peer` is currently foreground.
    pub fn set_peer_app_id(
        &mut self,
        peer: PeerId,
        app_id: AppId,
    ) -> Result<(), FallbackAppIdRejected> {
        self.policy_table.set_peer_app_id(peer, app_id)?;
        self.sync_indicator_foreground();
        Ok(())
    }

    /// Whether `session` exists, is open, and has completed handshake.
    pub fn is_session_established(&self, session: ServerSessionId) -> bool {
        self.sessions.get(&session).is_some_and(|sess| {
            !sess.closed && sess.negotiator.phase() == SessionPhase::Established
        })
    }

    /// Send timestamp of the oldest unacknowledged timed `Session.Ping`
    /// recorded via [`Self::send_ping_at`] on `session`.
    pub fn oldest_timed_ping_sent_at(&self, session: ServerSessionId) -> Option<MonoTime> {
        let sess = self.sessions.get(&session)?;
        sess.pending_pings
            .iter()
            .find(|p| p.timed)
            .map(|p| p.sent_at)
    }

    /// Virtual-clock ping timeout after which an unresponsive shell enters
    /// [`ShellHealth::Unresponsive`].
    pub const fn shell_unresponsive_timeout_ns(&self) -> u64 {
        self.shell_unresponsive_timeout_ns
    }

    /// Sets the virtual-clock ping timeout for graphical shell liveness monitoring.
    pub const fn set_shell_unresponsive_timeout_ns(&mut self, timeout_ns: u64) {
        self.shell_unresponsive_timeout_ns = timeout_ns;
    }

    /// Current graphical shell health tracked by the trusted indicator core.
    pub const fn shell_health(&self) -> ShellHealth {
        self.indicator.trusted_state().shell_health
    }

    fn mark_indicator_outputs_dirty(&mut self) {
        for &ind_key in self.indicator.outputs().keys() {
            self.indicator_dirty_outputs
                .insert(kosmo_scene::OutputKey::new(ind_key.get()));
        }
    }

    fn mark_shell_outputs_dirty(&mut self) {
        let outputs: Vec<kosmo_scene::OutputKey> = self.scene.outputs().collect();
        for out in outputs {
            if self
                .scene
                .stacking_order(out, Layer::Shell)
                .is_some_and(|views| !views.is_empty())
            {
                self.scene_dirty_outputs.insert(out);
            }
        }
    }

    /// Applies a server-trusted policy status update to [`Indicator`].
    ///
    /// If the indicator core rejects the update, fails closed immediately to
    /// [`PolicyState::Unknown`](kosmo_indicator::PolicyState::Unknown) and
    /// marks all trusted indicator outputs dirty.
    pub fn update_policy(
        &mut self,
        update: PolicyUpdate,
    ) -> Result<IndicatorDrawPlan, kosmo_indicator::Rejection> {
        let prev = self.indicator.trusted_state().policy;
        match self
            .indicator
            .step(kosmo_indicator::Input::PolicyUpdated(update))
        {
            kosmo_indicator::Outcome::Accepted(plan) => {
                let now_policy = self.indicator.trusted_state().policy;
                if now_policy != prev {
                    self.mark_indicator_outputs_dirty();
                }
                match now_policy {
                    kosmo_indicator::PolicyState::Restricted { .. } => {
                        if !self.clipboard.is_restricted() {
                            self.set_restricted_mode(true);
                        }
                    }
                    kosmo_indicator::PolicyState::Normal => {
                        if self.clipboard.is_restricted() {
                            self.set_restricted_mode(false);
                        }
                    }
                    // Fail-closed: preserve current restricted state while policy is Unknown.
                    kosmo_indicator::PolicyState::Unknown => {}
                }
                Ok(plan)
            }
            kosmo_indicator::Outcome::Rejected(rej) => {
                let _ = self.disconnect_policy();
                Err(rej)
            }
        }
    }

    /// Signals that the trusted policy channel disconnected, forcing fail-closed
    /// [`PolicyState::Unknown`](kosmo_indicator::PolicyState::Unknown).
    ///
    /// Clipboard restricted mode is preserved fail-closed across policy
    /// disconnect so restricted-domain clipboard contents cannot carry into
    /// normal mode without an explicit `PolicyUpdate::Normal` transition.
    pub fn disconnect_policy(&mut self) -> IndicatorDrawPlan {
        let prev = self.indicator.trusted_state().policy;
        let _ = self
            .indicator
            .step(kosmo_indicator::Input::PolicyDisconnected);
        if self.indicator.trusted_state().policy != prev {
            self.mark_indicator_outputs_dirty();
        }
        self.indicator.draw_plan()
    }

    /// Convenience helper transitioning trusted policy state to `Normal`
    /// without requiring callers to import `kosmo-indicator` types directly.
    pub fn set_policy_normal(&mut self) -> bool {
        self.update_policy(PolicyUpdate::Normal).is_ok()
    }

    /// Number of screenshot-capture roles grantable in this build configuration.
    ///
    /// Always `0` in default and release builds (`cfg(not(feature = "test-capture"))`).
    pub const fn capture_grantable_roles(&self) -> usize {
        self.capture.grantable_roles()
    }

    /// Whether any screenshot capture is currently active (`false` in default
    /// and release builds).
    pub fn capture_active(&self) -> bool {
        self.capture.capture_active()
    }

    #[cfg(feature = "test-capture")]
    fn sync_indicator_capture_active(&mut self) {
        let active = self.capture.capture_active();
        if self.indicator.trusted_state().capture_active != active {
            let _ = self
                .indicator
                .step(kosmo_indicator::Input::CaptureActiveChanged(active));
            self.mark_indicator_outputs_dirty();
        }
    }

    /// Replaces the test-build capture core with explicit capacity limits.
    ///
    /// Rejects replacement with [`CaptureError::LimitsLocked`] whenever any
    /// grant, active capture, uncapturable mark, or fail-closed latch exists.
    #[cfg(feature = "test-capture")]
    pub fn set_capture_limits(
        &mut self,
        limits: kosmo_capture::Limits,
    ) -> Result<(), CaptureError> {
        if self.capture.has_state() {
            return Err(CaptureError::LimitsLocked);
        }
        self.capture = CaptureGate::with_limits(limits).map_err(|_| CaptureError::InvalidLimits)?;
        self.sync_indicator_capture_active();
        Ok(())
    }

    /// Earliest future capture or grant expiry deadline strictly greater than `now`.
    #[cfg(feature = "test-capture")]
    pub fn next_capture_expiry(&self, now: MonoTime) -> Option<MonoTime> {
        self.capture.earliest_expiry(now)
    }

    /// Whether `output_key` has pending scene dirtiness awaiting recomposition.
    pub fn has_scene_dirty_output(&self, output_key: OutputKey) -> bool {
        self.scene_dirty_outputs.contains(&output_key)
    }

    /// Whether `output_key` has pending trusted-indicator dirtiness awaiting redraw.
    pub fn has_indicator_dirty_output(&self, output_key: OutputKey) -> bool {
        self.indicator_dirty_outputs.contains(&output_key)
    }

    /// Whether the outer capture gate has latched fail-closed after `UncapturableFull`.
    #[cfg(feature = "test-capture")]
    pub const fn capture_is_fail_closed(&self) -> bool {
        self.capture.is_fail_closed()
    }

    /// Resolves the internal surface key assigned to `(session, surface_obj)`.
    #[cfg(feature = "test-capture")]
    pub fn surface_key_for(&self, session: ServerSessionId, surface_obj: ObjectId) -> Option<u64> {
        self.sessions
            .get(&session)
            .filter(|s| !s.closed)?
            .surfaces
            .get(&surface_obj)
            .map(|k| k.get())
    }

    /// Grants or replaces a capture role for `session` (test-capture builds only).
    #[cfg(feature = "test-capture")]
    pub fn grant_capture_role(
        &mut self,
        session: ServerSessionId,
        scope: CaptureScope,
        expires_at: MonoTime,
        now: MonoTime,
    ) -> Result<(), CaptureError> {
        if !self.sessions.get(&session).is_some_and(|s| !s.closed) {
            return Err(CaptureError::Denied(kosmo_capture::DenyReason::NoRole));
        }
        let res = self.capture.grant_role(session.0, scope, expires_at, now);
        self.sync_indicator_capture_active();
        res
    }

    /// Revokes `session`'s capture role and terminates its active captures.
    #[cfg(feature = "test-capture")]
    pub fn revoke_capture_role(&mut self, session: ServerSessionId) {
        self.capture.revoke_role(session.0);
        self.sync_indicator_capture_active();
    }

    /// Marks or unmarks a client surface object as uncapturable.
    #[cfg(feature = "test-capture")]
    pub fn set_surface_uncapturable(
        &mut self,
        session: ServerSessionId,
        surface_obj: ObjectId,
        uncapturable: bool,
    ) -> Result<(), CaptureError> {
        let sk = self
            .surface_key_for(session, surface_obj)
            .ok_or(CaptureError::ScopeMismatch)?;
        self.set_surface_key_uncapturable(sk, uncapturable)
    }

    /// Marks or unmarks an internal surface key as uncapturable, failing closed
    /// on `UncapturableFull`, dirtying any output holding that surface, and
    /// level-syncing `CaptureActiveChanged`.
    #[cfg(feature = "test-capture")]
    pub fn set_surface_key_uncapturable(
        &mut self,
        surface_key: u64,
        uncapturable: bool,
    ) -> Result<(), CaptureError> {
        let res = self.capture.set_uncapturable(surface_key, uncapturable);
        if let Some(out) = self.surface_placed_output(surface_key) {
            self.scene_dirty_outputs.insert(out);
        }
        self.sync_indicator_capture_active();
        res
    }

    /// Starts a screen capture for `session` at monotonic time `now` and level-syncs
    /// `CaptureActiveChanged` to [`Indicator`].
    ///
    /// Rejects with [`CaptureError::NoReservedArea`] when the target output
    /// (or all outputs for `AllOutputs`) lacks a configured reserved trusted
    /// indicator area.
    #[cfg(feature = "test-capture")]
    pub fn start_capture(
        &mut self,
        session: ServerSessionId,
        target: CaptureTarget,
        now: MonoTime,
    ) -> Result<CaptureId, CaptureError> {
        let has_reserved = match target {
            CaptureTarget::AllOutputs => self.indicator.output_count() > 0,
            CaptureTarget::Output(out) => self
                .indicator
                .draw_plan_for(kosmo_indicator::OutputKey::new(out.get()))
                .is_some(),
            CaptureTarget::Surface(surf) => {
                self.surface_placed_output(surf.get()).is_some_and(|out| {
                    self.indicator
                        .draw_plan_for(kosmo_indicator::OutputKey::new(out.get()))
                        .is_some()
                })
            }
        };
        if !has_reserved {
            return Err(CaptureError::NoReservedArea);
        }
        let res = self.capture.start_capture(session.0, target, now);
        self.sync_indicator_capture_active();
        res
    }

    /// Stops `capture_id` after verifying same-origin ownership by `caller`,
    /// level-syncing `CaptureActiveChanged` to [`Indicator`].
    #[cfg(feature = "test-capture")]
    pub fn stop_capture(
        &mut self,
        caller: ServerSessionId,
        capture_id: CaptureId,
    ) -> Result<(), CaptureError> {
        let res = self.capture.stop_capture(caller.0, capture_id);
        self.sync_indicator_capture_active();
        res
    }

    /// Advances monotonic time in `CaptureAuth` and level-syncs `CaptureActiveChanged`.
    #[cfg(feature = "test-capture")]
    pub fn tick_capture(&mut self, now: MonoTime) -> Result<(), CaptureError> {
        let res = self.capture.tick(now);
        self.sync_indicator_capture_active();
        res
    }

    /// Runs read-only ownership pre-check, mandatory pre-readback `Tick`,
    /// reserved-area verification, and target scope validation for `output_key`,
    /// returning an isolated [`CaptureReadbackPlan`].
    #[cfg(feature = "test-capture")]
    pub fn authorize_capture_readback(
        &mut self,
        caller: ServerSessionId,
        capture_id: CaptureId,
        output_key: OutputKey,
        now: MonoTime,
    ) -> Result<CaptureReadbackPlan, CaptureError> {
        let ind_key = kosmo_indicator::OutputKey::new(output_key.get());
        let (Some(_), Some(reserved_rect)) = (
            self.indicator.draw_plan_for(ind_key),
            self.scene.reserved_area(output_key),
        ) else {
            return Err(CaptureError::NoReservedArea);
        };

        let auth_res = self.capture.authorize_readback(caller.0, capture_id, now);
        self.sync_indicator_capture_active();
        let (active, mask_surfaces) = auth_res?;

        match active.target {
            CaptureTarget::AllOutputs => {
                let mut mask_rects = Vec::new();
                for surf in mask_surfaces {
                    if let Some(rect) = self.surface_placement_on_output(surf.get(), output_key) {
                        mask_rects.push(rect);
                    }
                }
                Ok(CaptureReadbackPlan::Output {
                    mask_rects,
                    reserved_rect,
                })
            }
            CaptureTarget::Output(target_out) => {
                if target_out.get() != output_key.get() {
                    return Err(CaptureError::ScopeMismatch);
                }
                let mut mask_rects = Vec::new();
                for surf in mask_surfaces {
                    if let Some(rect) = self.surface_placement_on_output(surf.get(), output_key) {
                        mask_rects.push(rect);
                    }
                }
                Ok(CaptureReadbackPlan::Output {
                    mask_rects,
                    reserved_rect,
                })
            }
            CaptureTarget::Surface(target_surf) => {
                let (view_id, rect) = self
                    .surface_view_and_placement_on_output(target_surf.get(), output_key)
                    .ok_or(CaptureError::ScopeMismatch)?;
                let is_uncapturable = mask_surfaces.contains(&target_surf);
                Ok(CaptureReadbackPlan::Surface {
                    view_id,
                    width: rect.width,
                    height: rect.height,
                    is_uncapturable,
                })
            }
        }
    }

    #[cfg(feature = "test-capture")]
    fn surface_placed_output(&self, surface_key: u64) -> Option<OutputKey> {
        let &(sess_id, surf_obj) = self.surface_to_session.get(&surface_key)?;
        let sess = self.sessions.get(&sess_id)?;
        let view_obj = sess.surface_views.get(&surf_obj)?;
        let view_rec = sess.views.get(view_obj)?;
        let placement = self
            .scene
            .view(kosmo_scene::ViewKey::new(view_rec.view_key))?
            .placement?;
        Some(placement.output)
    }

    #[cfg(feature = "test-capture")]
    fn surface_view_and_placement_on_output(
        &self,
        surface_key: u64,
        output_key: OutputKey,
    ) -> Option<(ViewId, Rect)> {
        let &(sess_id, surf_obj) = self.surface_to_session.get(&surface_key)?;
        let sess = self.sessions.get(&sess_id)?;
        let view_obj = sess.surface_views.get(&surf_obj)?;
        let view_rec = sess.views.get(view_obj)?;
        let placement = self
            .scene
            .view(kosmo_scene::ViewKey::new(view_rec.view_key))?
            .placement?;
        (placement.output == output_key).then_some((ViewId::new(view_rec.view_key), placement.rect))
    }

    #[cfg(feature = "test-capture")]
    fn surface_placement_on_output(&self, surface_key: u64, output_key: OutputKey) -> Option<Rect> {
        self.surface_view_and_placement_on_output(surface_key, output_key)
            .map(|(_, rect)| rect)
    }

    /// Explicitly updates graphical shell health (`Healthy` or `Unresponsive`),
    /// dirtying both trusted indicator strips and any output containing
    /// [`Layer::Shell`] views so Tier B dimming updates immediately.
    pub fn set_shell_health(&mut self, health: ShellHealth) -> IndicatorDrawPlan {
        if self.indicator.trusted_state().shell_health != health {
            let _ = self
                .indicator
                .step(kosmo_indicator::Input::ShellHealthChanged(health));
            self.mark_indicator_outputs_dirty();
            self.mark_shell_outputs_dirty();
        }
        self.indicator.draw_plan()
    }

    /// Evaluates the active graphical shell session's oldest timed
    /// `Session.Ping` age against [`Self::shell_unresponsive_timeout_ns`] at
    /// virtual time `now` and transitions [`ShellHealth`] automatically between
    /// `Healthy` and `Unresponsive`.
    ///
    /// Untimed probes enqueued via legacy [`Self::send_ping`] are ignored so
    /// they never trigger false-positive degradation.
    pub fn refresh_shell_health(&mut self, now: MonoTime) -> ShellHealth {
        self.refresh_shell_health_with_blocked(now, None)
    }

    /// Evaluates shell liveness at `now` considering both the oldest timed
    /// pending `Session.Ping` and an optional `probe_blocked_since` timestamp
    /// recorded when the shell's ordinary outbound queue rejected periodic
    /// liveness probes (full or overflow).
    pub fn refresh_shell_health_with_blocked(
        &mut self,
        now: MonoTime,
        probe_blocked_since: Option<MonoTime>,
    ) -> ShellHealth {
        let earliest = self
            .policy_table
            .active_shell_session()
            .and_then(|shell_sess| {
                let ping_at = self.oldest_timed_ping_sent_at(shell_sess);
                match (ping_at, probe_blocked_since) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            });
        let timed_out = earliest.is_some_and(|sent_at| {
            now.as_nanos().saturating_sub(sent_at.as_nanos()) >= self.shell_unresponsive_timeout_ns
        });
        if timed_out && !self.shell_ping_timed_out {
            self.shell_ping_timed_out = true;
            let _ = self.set_shell_health(ShellHealth::Unresponsive);
        } else if !timed_out && self.shell_ping_timed_out {
            self.shell_ping_timed_out = false;
            let _ = self.set_shell_health(ShellHealth::Healthy);
        }
        self.shell_health()
    }

    fn set_check_key_held(&mut self, held: bool) {
        if self.indicator.trusted_state().check_key_held != held {
            let _ = self
                .indicator
                .step(kosmo_indicator::Input::CheckKeyChanged(held));
            self.mark_indicator_outputs_dirty();
        }
    }

    fn sync_indicator_foreground(&mut self) {
        let next_app = self.focus.foreground().and_then(|sess_key| {
            let sess = self.sessions.get(&ServerSessionId(sess_key.get()))?;
            if sess.closed {
                None
            } else {
                Some(self.policy_table.app_id_for(sess.peer))
            }
        });
        if self.indicator.trusted_state().foreground_app != next_app {
            let _ = self
                .indicator
                .step(kosmo_indicator::Input::ForegroundAppChanged(next_app));
            self.mark_indicator_outputs_dirty();
        }
    }

    /// Triggers the server-side degraded stop control while the graphical shell
    /// is [`ShellHealth::Unresponsive`], producing a Priority-0 [`StopRequest`]
    /// targeting the active foreground application session without touching the
    /// frozen shell.
    pub fn trigger_degraded_stop(&mut self) -> Option<StopRequest> {
        if self.shell_health() != ShellHealth::Unresponsive {
            return None;
        }
        if let Some(fg_key) = self.focus.foreground()
            && let Some(sess) = self.sessions.get(&ServerSessionId(fg_key.get()))
            && !sess.closed
        {
            return Some(StopRequest {
                peer: sess.peer,
                scope: StopScope::FocusedJobs,
            });
        }
        self.stop_no_foreground_count = self.stop_no_foreground_count.saturating_add(1);
        None
    }

    /// Triggers the server-side degraded application switch control while the
    /// graphical shell is [`ShellHealth::Unresponsive`], forwarding a
    /// `PolicyEvent::GlobalKey(Switch)` decision through [`WindowPolicy`].
    pub fn trigger_degraded_switch(&mut self, now: MonoTime) -> bool {
        if self.shell_health() != ShellHealth::Unresponsive {
            return false;
        }
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::GlobalKey {
                usage: DEFAULT_SWITCH_KEY,
                kind: PolicyGlobalKey::Switch,
                time: now,
            },
            &mut decisions,
        );
        if decisions.is_empty() {
            return false;
        }
        self.apply_policy_decisions(&decisions);
        true
    }

    /// Drains outputs whose trusted indicator strip changed and requires redraw.
    pub fn take_indicator_dirty_outputs(&mut self) -> BTreeSet<kosmo_scene::OutputKey> {
        core::mem::take(&mut self.indicator_dirty_outputs)
    }

    /// Read-only access to the [`PrivateCopies`] store.
    pub const fn private_copies(&self) -> &PrivateCopies {
        &self.copies
    }

    /// Mutable access to the [`PrivateCopies`] store.
    pub const fn private_copies_mut(&mut self) -> &mut PrivateCopies {
        &mut self.copies
    }

    /// Current [`FocusGen`] of the [`Focus`] core.
    pub fn focus_generation(&self) -> FocusGen {
        self.focus.generation()
    }

    /// View key currently holding focus, if any.
    pub fn focus_holder(&self) -> Option<kosmo_focus::ViewKey> {
        self.focus.holder()
    }

    /// Count of reserved stop-key presses observed while no foreground session was active.
    pub const fn stop_no_foreground_count(&self) -> u64 {
        self.stop_no_foreground_count
    }

    /// Drains outputs dirtied by scene layout/stacking/teardown changes.
    pub fn take_scene_dirty_outputs(&mut self) -> BTreeSet<kosmo_scene::OutputKey> {
        core::mem::take(&mut self.scene_dirty_outputs)
    }

    /// Takes the `(session, buffer_key)` of the most recently created client buffer, if any.
    pub fn take_last_created_buffer(
        &mut self,
    ) -> Option<(ServerSessionId, kosmo_surface::BufferKey)> {
        self.last_created_buffer.take()
    }

    /// Drains [`kosmo_surface::BufferKey`]s whose backing memory handles should be dropped.
    pub fn drain_dropped_buffers(&mut self) -> Vec<kosmo_surface::BufferKey> {
        core::mem::take(&mut self.dropped_buffer_keys)
    }

    /// Drains supervisor [`StopRequest`]s submitted via `ShellManager.RequestStop`.
    pub fn drain_pending_stop_requests(&mut self) -> Vec<StopRequest> {
        self.pending_shell_stops.drain(..).collect()
    }

    /// Delivers a supervisor [`StopReport`] as a reserved `ShellManager.StopReported` event.
    pub fn deliver_stop_report(&mut self, report: StopReport) {
        let outcome = match report.progress {
            StopProgress::Accepted => ShellStopOutcome::Accepted,
            StopProgress::Rejected(StopRejected::UnknownPeer) => {
                ShellStopOutcome::RejectedUnknownPeer
            }
            StopProgress::Rejected(StopRejected::Denied) => ShellStopOutcome::RejectedDenied,
            StopProgress::Rejected(StopRejected::Failed) => ShellStopOutcome::RejectedFailed,
        };
        self.deliver_shell_stop_outcome(report.id.0, outcome);
    }

    /// Delivers a shell stop outcome directly as a reserved `ShellManager.StopReported` event.
    pub fn deliver_shell_stop_outcome(&mut self, stop_id: u64, outcome: ShellStopOutcome) {
        self.emit_shell_manager_event(ShellEvent::StopReported { stop_id, outcome });
    }

    fn emit_shell_manager_event(&mut self, event: ShellEvent) {
        let Some(shell_sess_id) = self.policy_table.active_shell_session() else {
            return;
        };
        if let Some(sess) = self.sessions.get_mut(&shell_sess_id)
            && !sess.closed
            && let Some(mgr_id) = sess.shell_manager
        {
            sess.enqueue_reserved(mgr_id, Event::Shell(event), None);
        }
    }

    fn emit_shell_manager_v2_event(&mut self, event: ShellEvent) {
        let Some(shell_sess_id) = self.policy_table.active_shell_session() else {
            return;
        };
        if let Some(sess) = self.sessions.get_mut(&shell_sess_id)
            && !sess.closed
            && sess.shell_manager_version >= 2
            && let Some(mgr_id) = sess.shell_manager
        {
            sess.enqueue_reserved(mgr_id, Event::Shell(event), None);
        }
    }

    fn maybe_emit_view_ready(&mut self, session: ServerSessionId, surface: ObjectId) {
        let ready_view_key = self.sessions.get_mut(&session).and_then(|sess| {
            if sess.closed {
                return None;
            }
            let &view_obj = sess.surface_views.get(&surface)?;
            let rec = sess.views.get_mut(&view_obj)?;
            if rec.dismissed || rec.ready_emitted {
                return None;
            }
            rec.ready_emitted = true;
            Some(rec.view_key)
        });
        if let Some(view_id) = ready_view_key {
            self.emit_shell_manager_v2_event(ShellEvent::ViewReady {
                view_id,
                session_id: session.0,
            });
        }
    }

    /// Sets the virtual-clock timeout for non-shell view liveness reporting
    /// (`ShellManager.ViewUnresponsive`).
    pub const fn set_view_unresponsive_timeout_ns(&mut self, timeout_ns: u64) {
        self.view_unresponsive_timeout_ns = timeout_ns;
    }

    /// Evaluates timed `Session.Ping` probes across live non-shell sessions at
    /// monotonic time `now`, emitting reserved `ShellManager.ViewUnresponsive`
    /// events to any live v2 shell when a session exceeds its liveness timeout.
    pub fn refresh_view_liveness(&mut self, now: MonoTime) -> usize {
        self.last_liveness_now = now;
        let timeout = self.view_unresponsive_timeout_ns;
        let mut newly_unresponsive: Vec<(ServerSessionId, Vec<u64>)> = Vec::new();
        for (&sess_id, sess) in &mut self.sessions {
            if sess.closed || sess.role.shell || sess.unresponsive {
                continue;
            }
            let oldest_timed = sess
                .pending_pings
                .iter()
                .find(|p| p.timed)
                .map(|p| p.sent_at);
            if let Some(sent_at) = oldest_timed
                && now.as_nanos().saturating_sub(sent_at.as_nanos()) >= timeout
            {
                sess.unresponsive = true;
                let mut view_ids: Vec<u64> = sess
                    .views
                    .values()
                    .filter(|v| !v.dismissed && !v.is_shell())
                    .map(|v| v.view_key)
                    .collect();
                view_ids.sort_unstable();
                newly_unresponsive.push((sess_id, view_ids));
            }
        }
        let mut emitted = 0_usize;
        for (sess_id, view_ids) in newly_unresponsive {
            for view_id in view_ids {
                self.emit_shell_manager_v2_event(ShellEvent::ViewUnresponsive {
                    view_id,
                    session_id: sess_id.0,
                });
                emitted = emitted.saturating_add(1);
            }
        }
        emitted
    }

    /// Updates [`PolicyTable`] grants for future sessions of `peer` without
    /// altering the pinned role of any already-open session or the active
    /// singleton shell slot.
    ///
    /// Any custom `quotas` are clamped to the core-initialization ceiling
    /// (`max_quotas`) so subsequent [`Self::open_session`] calls remain bounded
    /// within the allocated `Surfaces` and `ViewTree` capacities.
    pub fn update_peer_policy(
        &mut self,
        peer: PeerId,
        role: SessionRole,
        quotas: Option<SessionQuotas>,
    ) {
        let clamped = quotas.map(|q| SessionQuotas {
            max_surfaces: q
                .max_surfaces
                .min(u32::try_from(self.core_max_quotas.surfaces).unwrap_or(u32::MAX)),
            max_views: q
                .max_views
                .min(u32::try_from(self.core_max_quotas.views).unwrap_or(u32::MAX)),
            max_buffers: q
                .max_buffers
                .min(u32::try_from(self.core_max_quotas.buffers).unwrap_or(u32::MAX)),
            max_buffer_bytes: q.max_buffer_bytes.min(self.core_max_quotas.buffer_bytes),
        });
        self.policy_table.insert(peer, role, clamped);
    }

    /// Read-only access to the bounded [`ActivationTracker`].
    pub const fn activation_tracker(&self) -> &ActivationTracker {
        &self.activation
    }

    /// Configures the time-to-live (in nanoseconds) for activation credentials.
    pub const fn set_activation_ttl_ns(&mut self, ttl_ns: u64) {
        self.activation.set_ttl_ticks(ttl_ns);
    }

    /// Latest monotonic user-input serial tracked for activation freshness.
    pub const fn latest_input_serial(&self) -> u64 {
        self.latest_input_serial
    }

    /// Issues a one-shot activation credential from `requester` targeting
    /// `target_view` stamped at monotonic time `now`.
    pub fn issue_activation_token(
        &mut self,
        requester: ServerSessionId,
        target_view: u64,
        now: MonoTime,
    ) -> Result<ActivationTokenId, ActivationError> {
        let focused_session = self
            .focus
            .holder_session()
            .map(|sk| ServerSessionId(sk.get()));
        let (target_session, target_open) = match self.view_to_session.get(&target_view) {
            Some(&(owner, _, _)) => (owner, self.sessions.get(&owner).is_some_and(|s| !s.closed)),
            None => (ServerSessionId(0), false),
        };
        self.activation.issue_token(
            requester,
            focused_session,
            target_session,
            target_open,
            target_view,
            self.focus.generation(),
            self.latest_input_serial,
            now.as_nanos(),
        )
    }

    fn set_foreground_if_app(&mut self, session: ServerSessionId) {
        let is_app_session = self
            .sessions
            .get(&session)
            .is_some_and(|s| !s.closed && s.role.application);
        if !is_app_session {
            return;
        }
        let _ = self.focus.step(kosmo_focus::Input::ForegroundDecision {
            session: Some(kosmo_focus::SessionKey::new(session.0)),
        });
        self.sync_indicator_foreground();
    }

    /// Consumes `token` targeting `target_view` at monotonic time `now`.
    ///
    /// When fresh, valid, and targeting an eligible visible view, transfers
    /// keyboard focus via [`kosmo_focus::Input::ShellFocusTransfer`] and returns
    /// [`ActivationOutcome::FocusGranted`]. Otherwise leaves focus unchanged
    /// and returns [`ActivationOutcome::HighlightOnly`].
    pub fn consume_activation_token(
        &mut self,
        token: ActivationTokenId,
        target_view: u64,
        now: MonoTime,
    ) -> ActivationOutcome {
        // Verify view focus eligibility BEFORE burning a live credential.
        let Some((target_owner, target_is_shell)) = self.eligible_focus_view_info(target_view)
        else {
            return match self.activation.token_status(token) {
                ActivationTokenStatus::Retired(reason) => ActivationOutcome::HighlightOnly(reason),
                ActivationTokenStatus::Unknown => {
                    ActivationOutcome::HighlightOnly(ActivationError::AlreadyUsed)
                }
                ActivationTokenStatus::Live(_) => {
                    ActivationOutcome::HighlightOnly(ActivationError::TargetMismatch)
                }
            };
        };

        let outcome = self.activation.consume_token(
            token,
            target_view,
            self.focus.generation(),
            self.latest_input_serial,
            now.as_nanos(),
        );
        let ActivationOutcome::FocusGranted {
            target_view: granted_view,
            target_session,
        } = outcome
        else {
            return outcome;
        };

        let (
            effective_view,
            effective_owner,
            effective_is_shell,
            policy_tracks_shell_focus,
            extra_decisions,
        ) = self.resolve_policy_focus_target(granted_view, target_owner, target_is_shell);
        let focus_view = kosmo_focus::ViewKey::new(effective_view);
        if self.focus.holder() != Some(focus_view) {
            let prev_holder = self.focus.holder();
            #[cfg(feature = "call-probes")]
            crate::probe!("kosmo-focus::step");
            match self.focus.step(kosmo_focus::Input::ShellFocusTransfer {
                view: focus_view,
                generation: self.focus.generation(),
            }) {
                kosmo_focus::Outcome::Accepted(outputs) => {
                    if effective_is_shell && !policy_tracks_shell_focus {
                        if let Some(prev) = prev_holder
                            && self
                                .eligible_focus_view_info(prev.get())
                                .is_some_and(|(_, prev_is_shell)| !prev_is_shell)
                        {
                            self.pre_shell_focus = Some(prev.get());
                        }
                    } else {
                        self.pre_shell_focus = None;
                    }
                    self.dispatch_focus_outputs(&outputs);
                    self.maybe_emit_active_view_changed(prev_holder);
                }
                kosmo_focus::Outcome::Rejected(_) | kosmo_focus::Outcome::Dropped(_) => {
                    return ActivationOutcome::HighlightOnly(ActivationError::SessionClosed);
                }
            }
        }
        if !effective_is_shell {
            self.set_foreground_if_app(effective_owner);
        }
        if !extra_decisions.is_empty() {
            self.apply_policy_decisions(&extra_decisions);
        }
        ActivationOutcome::FocusGranted {
            target_view: effective_view,
            target_session: if effective_view == granted_view {
                target_session
            } else {
                effective_owner
            },
        }
    }

    /// Explicitly revokes an activation credential.
    pub fn revoke_activation_token(&mut self, token: ActivationTokenId) -> bool {
        self.activation.revoke_token(token)
    }

    fn topmost_modal_for_view(
        &self,
        owner_sess: ServerSessionId,
        requested_view: u64,
    ) -> Option<u64> {
        let &(_, view_obj, _) = self.view_to_session.get(&requested_view)?;
        let sess = self.sessions.get(&owner_sess)?;
        let rec = sess.views.get(&view_obj)?;
        let root_task = rec.dialog_parent_root()?;
        sess.views
            .values()
            .filter(|r| {
                !r.dismissed
                    && matches!(
                        r.kind,
                        ServerViewKind::Dialog {
                            root_task_view_key,
                            modal: true,
                            ..
                        } if root_task_view_key == root_task
                    )
                    && self.eligible_focus_view_info(r.view_key).is_some()
            })
            .map(|r| r.view_key)
            .max()
    }

    fn is_policy_shell_overlay_view(&self, view_key: u64) -> bool {
        let Some(&(owner_sess, view_obj, _)) = self.view_to_session.get(&view_key) else {
            return false;
        };
        self.sessions
            .get(&owner_sess)
            .filter(|s| !s.closed && s.role.shell)
            .and_then(|s| s.views.get(&view_obj))
            .copied()
            .is_some_and(ViewRecord::is_policy_shell_overlay)
    }

    fn resolve_policy_focus_target(
        &mut self,
        requested_view: u64,
        owner_sess: ServerSessionId,
        is_shell: bool,
    ) -> (u64, ServerSessionId, bool, bool, Vec<PolicyDecision>) {
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::FocusTransferred {
                view: Some(PolicyViewId(requested_view)),
            },
            &mut decisions,
        );
        if is_shell {
            let is_overlay = self.is_policy_shell_overlay_view(requested_view);
            let policy_tracks_shell_focus = is_overlay
                && decisions.iter().any(|d| {
                    matches!(
                        d,
                        PolicyDecision::SetFocus { view: Some(v) } if v.0 == requested_view
                    )
                });
            let shell_decisions: Vec<PolicyDecision> = decisions
                .into_iter()
                .filter(|d| {
                    matches!(
                        d,
                        PolicyDecision::Dismiss { .. } | PolicyDecision::Raise { .. }
                    ) || (!is_overlay && matches!(d, PolicyDecision::SetForeground { .. }))
                })
                .collect();
            return (
                requested_view,
                owner_sess,
                true,
                policy_tracks_shell_focus,
                shell_decisions,
            );
        }
        let mut effective_view = requested_view;
        let mut effective_owner = owner_sess;
        let mut effective_is_shell = false;
        if let Some(modal_vk) = self.topmost_modal_for_view(owner_sess, requested_view)
            && modal_vk != requested_view
            && let Some((modal_owner, modal_is_shell)) = self.eligible_focus_view_info(modal_vk)
        {
            effective_view = modal_vk;
            effective_owner = modal_owner;
            effective_is_shell = modal_is_shell;
        } else if let Some(redirected) = decisions.iter().rev().find_map(|d| match *d {
            PolicyDecision::SetFocus { view: Some(v) } => Some(v.0),
            _ => None,
        }) && redirected != requested_view
            && let Some((redir_owner, redir_is_shell)) = self.eligible_focus_view_info(redirected)
        {
            effective_view = redirected;
            effective_owner = redir_owner;
            effective_is_shell = redir_is_shell;
        }
        let non_focus_override: Vec<PolicyDecision> = decisions
            .into_iter()
            .filter(|d| {
                !matches!(
                    d,
                    PolicyDecision::SetFocus { .. } | PolicyDecision::SetForeground { .. }
                )
            })
            .collect();
        (
            effective_view,
            effective_owner,
            effective_is_shell,
            false,
            non_focus_override,
        )
    }

    /// Executes a privileged shell focus transfer to `view_id` checked against
    /// `expected_generation` through [`kosmo_focus::Input::ShellFocusTransfer`].
    pub fn transfer_focus_from_shell(
        &mut self,
        view_id: u64,
        expected_generation: FocusGen,
    ) -> Result<(), kosmo_focus::Rejection> {
        let Some((owner_sess, is_shell)) = self.eligible_focus_view_info(view_id) else {
            return Err(kosmo_focus::Rejection::UnknownView);
        };
        // Reject stale generation before consulting policy or mutating pre_shell_focus.
        if expected_generation != self.focus.generation() {
            return Err(kosmo_focus::Rejection::GenerationNotCurrent);
        }
        let (
            effective_view,
            effective_owner,
            effective_is_shell,
            policy_tracks_shell_focus,
            extra_decisions,
        ) = self.resolve_policy_focus_target(view_id, owner_sess, is_shell);
        if effective_is_shell && !policy_tracks_shell_focus && !extra_decisions.is_empty() {
            self.apply_policy_decisions(&extra_decisions);
        }
        let focus_view = kosmo_focus::ViewKey::new(effective_view);
        let prev_holder = self.focus.holder();
        match self.focus.step(kosmo_focus::Input::ShellFocusTransfer {
            view: focus_view,
            generation: expected_generation,
        }) {
            kosmo_focus::Outcome::Accepted(outputs) => {
                if effective_is_shell && !policy_tracks_shell_focus {
                    if let Some(prev) = prev_holder
                        && self
                            .eligible_focus_view_info(prev.get())
                            .is_some_and(|(_, prev_is_shell)| !prev_is_shell)
                    {
                        self.pre_shell_focus = Some(prev.get());
                    }
                } else {
                    self.pre_shell_focus = None;
                }
                self.dispatch_focus_outputs(&outputs);
                self.maybe_emit_active_view_changed(prev_holder);
                if !effective_is_shell {
                    self.set_foreground_if_app(effective_owner);
                }
                if (!effective_is_shell || policy_tracks_shell_focus) && !extra_decisions.is_empty()
                {
                    self.apply_policy_decisions(&extra_decisions);
                }
                Ok(())
            }
            kosmo_focus::Outcome::Rejected(rej) => Err(rej),
            kosmo_focus::Outcome::Dropped(_) => Err(kosmo_focus::Rejection::UnknownView),
        }
    }

    /// Last acknowledged `AppView.Configure` v2 serial for `(session, view)`,
    /// or `None` if no valid serial has been acknowledged.
    pub fn last_acked_configure_serial(
        &self,
        session: ServerSessionId,
        view: ObjectId,
    ) -> Option<u32> {
        let rec = self.sessions.get(&session)?.views.get(&view)?;
        (rec.acked_configure_serial != 0).then_some(rec.acked_configure_serial)
    }

    /// Number of unacknowledged `AppView.Configure` v2 serials pending for `(session, view)`.
    pub fn pending_configure_serial_count(
        &self,
        session: ServerSessionId,
        view: ObjectId,
    ) -> usize {
        self.sessions
            .get(&session)
            .and_then(|s| s.pending_configure_serials.get(&view))
            .map_or(0, VecDeque::len)
    }

    /// Sets or clears (`None`) the document-declared page layout via [`WindowPolicy`].
    pub fn set_page_layout(
        &mut self,
        layout: Option<PageLayoutSpec>,
    ) -> Result<(), PolicyRejectionReason> {
        let mut decisions = Vec::new();
        self.policy
            .handle(PolicyEvent::PageLayoutSet { layout }, &mut decisions);
        if let Some(reason) = decisions.iter().find_map(|d| match *d {
            PolicyDecision::Reject { reason, .. } => Some(reason),
            _ => None,
        }) {
            return Err(reason);
        }
        self.apply_policy_decisions(&decisions);
        Ok(())
    }

    /// Switches keyboard focus among document-declared page slots via [`WindowPolicy`].
    pub fn switch_region(&mut self, target: RegionTarget) {
        let mut decisions = Vec::new();
        self.policy
            .handle(PolicyEvent::SwitchRegion { target }, &mut decisions);
        self.apply_policy_decisions(&decisions);
    }

    /// Updates the in-view navigation depth reported for `view_key`.
    pub fn set_navigation_depth(&mut self, view_key: u64, depth: u32) {
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::NavigationDepthSet {
                view: PolicyViewId(view_key),
                depth,
            },
            &mut decisions,
        );
        self.apply_policy_decisions(&decisions);
    }

    /// Dispatches a reserved global key classification through [`WindowPolicy`]
    /// and applies its resulting decisions.
    pub fn trigger_policy_global_key(
        &mut self,
        usage: HidUsage,
        kind: PolicyGlobalKey,
        now: MonoTime,
    ) {
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::GlobalKey {
                usage,
                kind,
                time: now,
            },
            &mut decisions,
        );
        self.apply_policy_decisions(&decisions);
    }

    /// Drains semantic [`NavigationAction`] decisions emitted by [`WindowPolicy`].
    pub fn drain_navigation_actions(&mut self) -> Vec<NavigationAction> {
        self.navigation_actions.drain(..).collect()
    }

    fn eligible_focus_view_info(&self, view_id: u64) -> Option<(ServerSessionId, bool)> {
        let &(owner_sess, view_obj, _) = self.view_to_session.get(&view_id)?;
        let sess = self.sessions.get(&owner_sess)?;
        if sess.closed {
            return None;
        }
        let rec = sess.views.get(&view_obj)?;
        if rec.dismissed
            || matches!(
                rec.kind,
                ServerViewKind::Shell(ShellSurfaceRole::Background)
            )
        {
            return None;
        }
        let scene_view = kosmo_scene::ViewKey::new(view_id);
        if self.scene.is_visible(scene_view) != Some(true) {
            return None;
        }
        if self
            .scene
            .view(scene_view)
            .and_then(|v| v.placement)
            .is_some_and(|p| p.layer == Layer::Background)
        {
            return None;
        }
        Some((owner_sess, rec.is_shell_owned))
    }

    fn maybe_emit_active_view_changed(&mut self, prev_holder: Option<kosmo_focus::ViewKey>) {
        let cur_holder = self.focus.holder();
        if cur_holder == prev_holder {
            return;
        }
        let focus_gen = self.focus.generation().get();
        let (view_id, session_id) = match cur_holder {
            Some(vk) => {
                if let Some(&(sess_id, _, _)) = self.view_to_session.get(&vk.get()) {
                    (vk.get(), sess_id.0)
                } else if let Some(sess_key) = self.focus.holder_session() {
                    (vk.get(), sess_key.get())
                } else {
                    (0, 0)
                }
            }
            None => (0, 0),
        };
        self.emit_shell_manager_event(ShellEvent::ActiveViewChanged {
            view_id,
            session_id,
            focus_gen,
        });
    }

    /// Returns all currently open session IDs in ascending order.
    pub fn open_session_ids(&self) -> Vec<ServerSessionId> {
        self.sessions
            .iter()
            .filter(|(_, s)| !s.closed)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Whether `session` is unknown or closed.
    pub fn session_is_closed(&self, session: ServerSessionId) -> bool {
        self.sessions
            .get(&session)
            .is_none_or(SessionState::is_closed)
    }

    /// Returns `(output_key, rect)` where `view_key` is currently placed, if any.
    pub fn view_output_rect(
        &self,
        view_key: u64,
    ) -> Option<(kosmo_scene::OutputKey, kosmo_scene::Rect)> {
        self.scene
            .view(kosmo_scene::ViewKey::new(view_key))?
            .placement
            .map(|p| (p.output, p.rect))
    }

    /// Read-only access to [`PolicyTable`].
    pub const fn policy_table(&self) -> &PolicyTable {
        &self.policy_table
    }

    /// Read-only access to the [`WindowPolicy`].
    pub const fn policy(&self) -> &P {
        &self.policy
    }

    /// Mutable access to the [`WindowPolicy`].
    pub const fn policy_mut(&mut self) -> &mut P {
        &mut self.policy
    }

    /// Count of policy decisions rejected by [`ViewTree`] or [`Focus`].
    pub const fn policy_rejections(&self) -> u64 {
        self.policy_rejections
    }

    /// Returns the state of `session`, if registered.
    pub fn session(&self, session: ServerSessionId) -> Option<&SessionState> {
        self.sessions.get(&session)
    }

    /// Returns the most recent session registered for `peer`, if any.
    pub fn session_by_peer(&self, peer: PeerId) -> Option<&SessionState> {
        self.sessions.values().rfind(|s| s.peer == peer)
    }

    /// Dispatches one encoded client frame to `session`.
    pub fn send_request(
        &mut self,
        session: ServerSessionId,
        frame: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Some(is_closed) = self.sessions.get(&session).map(SessionState::is_closed) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        if is_closed {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        }

        let decoded = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            if let Ok(header) = FrameHeader::parse(frame)
                && let Ok(target_id) = ObjectId::new(header.object)
                && sess.retired_feedbacks.contains(&target_id)
            {
                return self.emit_violation(
                    session,
                    ViolationReason::UnknownObject,
                    header.opcode,
                    header.object,
                );
            }
            match decode_request(frame, sess.negotiator.object_table()) {
                Ok(d) => d,
                Err(_) => {
                    let outcome = sess.negotiator.handle_raw_request(
                        frame,
                        attached_memory_objects,
                        attached_memory_bytes,
                    );
                    return self.finish_raw_outcome(session, outcome);
                }
            }
        };

        self.handle_decoded_request(
            session,
            decoded.object,
            decoded.request,
            attached_memory_objects,
            attached_memory_bytes,
        )
    }

    fn finish_raw_outcome(
        &mut self,
        session: ServerSessionId,
        outcome: DispatchOutcome,
    ) -> ConformanceStep {
        match outcome {
            DispatchOutcome::Violation(event) => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.enqueue_reserved(ObjectId::SESSION, event, None);
                }
                self.close_session_internal(session, false);
                ConformanceStep {
                    reply: None,
                    closed: true,
                }
            }
            DispatchOutcome::Reply {
                event,
                close_connection,
            } => {
                if close_connection {
                    self.close_session_internal(session, false);
                }
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &event)),
                    closed: close_connection,
                }
            }
            _ => ConformanceStep {
                reply: None,
                closed: false,
            },
        }
    }

    fn handle_decoded_request(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        if let Request::Pong { serial } = request {
            return self.handle_pong(session, target, serial, attached_memory_objects);
        }

        // Probe first on a clone of SessionNegotiator so quota / core rejections
        // leave SessionNegotiator completely untouched.
        let (probe_outcome, count_as_queued) = {
            let Some(sess) = self.sessions.get(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            let count_q = sess.negotiator.phase() == SessionPhase::Established
                && !matches!(request, Request::Hello { .. })
                && !request.is_call()
                && attached_memory_objects == 0
                && sess
                    .negotiator
                    .object_table()
                    .get_kind(target, request.interface())
                    .is_ok();
            let mut probe = sess.negotiator;
            let out = probe.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            );
            (out, count_q)
        };

        // If the protocol-level probe fails or violates, apply directly and stop.
        match probe_outcome {
            DispatchOutcome::Violation(event) => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    let _ = sess.negotiator.handle_request(
                        target,
                        request,
                        attached_memory_objects,
                        attached_memory_bytes,
                    );
                    sess.enqueue_reserved(ObjectId::SESSION, event, None);
                }
                self.close_session_internal(session, false);
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            }
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Error(_),
                        ..
                    },
                close_connection,
            } => {
                let Some(sess) = self.sessions.get_mut(&session) else {
                    return ConformanceStep {
                        reply: None,
                        closed: true,
                    };
                };
                let real_out = sess.negotiator.handle_request(
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                );
                if close_connection {
                    self.close_session_internal(session, false);
                }
                let reply_evt = match real_out {
                    DispatchOutcome::Reply { event, .. } => event,
                    other => return self.finish_raw_outcome(session, other),
                };
                return ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply_evt)),
                    closed: close_connection,
                };
            }
            _ => {}
        }

        // Execute core-level checks & transitions before committing negotiator state.
        match request {
            Request::CreateBuffer { .. } => self.handle_create_buffer(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::CreateSurface { .. } => self.handle_create_surface(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::CreateAppView { .. } => self.handle_create_app_view(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::CreatePopup { .. } => self.handle_create_popup(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::PopupReposition { .. } => self.handle_popup_reposition(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::CreateDialog { .. } => self.handle_create_dialog(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::CreateShellSurface { .. }) => self
                .handle_create_shell_surface(
                    session,
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                ),
            Request::Shell(
                ShellRequest::SetPlacement { .. } | ShellRequest::SetPlacementV2 { .. },
            ) => self.handle_set_placement(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::SetVisible { .. }) => self.handle_set_visible(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::SetLayer { .. }) => self.handle_set_layer(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::ActivateView { .. }) => self.handle_activate_view(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::FocusView { .. }) => self.handle_focus_view(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::RequestStop { .. }) => self.handle_request_stop(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::Shell(ShellRequest::AddLogicalOutput { .. }) => self
                .handle_add_logical_output(
                    session,
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                ),
            Request::Shell(ShellRequest::RemoveLogicalOutput { .. }) => self
                .handle_remove_logical_output(
                    session,
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                ),
            Request::ClipboardSetSnapshot { .. } => self.handle_clipboard_set_snapshot(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::ClipboardReadSnapshot { .. } => self.handle_clipboard_read_snapshot(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            Request::ClipboardClear { .. } => self.handle_clipboard_clear(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            ),
            // `Surfaces::commit` requires `seq > last_seq` (initially `0`, so first `seq >= 1`).
            // Reject `seq == 0` as `StateViolation` before mutating `SessionNegotiator`.
            Request::SurfaceCommit { seq: 0, .. } | Request::SurfaceCommitV2 { seq: 0, .. } => self
                .emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                ),
            _ => self.commit_standard_request(
                session,
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
                count_as_queued,
            ),
        }
    }

    fn handle_pong(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        serial: u32,
        attached_memory_objects: usize,
    ) -> ConformanceStep {
        let (valid, recovered_views) = if let Some(sess) = self.sessions.get_mut(&session) {
            if sess.negotiator.phase() != SessionPhase::Established
                || target != ObjectId::SESSION
                || attached_memory_objects != 0
            {
                (false, Vec::new())
            } else if let Some(pos) = sess.pending_pings.iter().position(|p| p.serial == serial) {
                sess.pending_pings.remove(pos);
                sess.queued_count = sess.queued_count.saturating_add(1);
                let _ = sess.negotiator.handle_request(
                    target,
                    Request::Pong { serial },
                    attached_memory_objects,
                    0,
                );
                let has_overdue_ping = sess.pending_pings.iter().any(|p| {
                    p.timed
                        && self
                            .last_liveness_now
                            .as_nanos()
                            .saturating_sub(p.sent_at.as_nanos())
                            >= self.view_unresponsive_timeout_ns
                });
                let recovered = if sess.unresponsive && !has_overdue_ping {
                    sess.unresponsive = false;
                    let mut ids: Vec<u64> = sess
                        .views
                        .values()
                        .filter(|v| !v.dismissed && !v.is_shell_owned)
                        .map(|v| v.view_key)
                        .collect();
                    ids.sort_unstable();
                    ids
                } else {
                    Vec::new()
                };
                (true, recovered)
            } else {
                (false, Vec::new())
            }
        } else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };

        if !valid {
            self.emit_violation(
                session,
                ViolationReason::StateViolation,
                Request::Pong { serial }.opcode(),
                target.get(),
            )
        } else {
            for view_id in recovered_views {
                self.emit_shell_manager_v2_event(ShellEvent::ViewRecovered {
                    view_id,
                    session_id: session.0,
                });
            }
            ConformanceStep {
                reply: None,
                closed: false,
            }
        }
    }

    fn handle_create_buffer(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::CreateBuffer {
            new_id,
            width,
            height,
            stride,
            format,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let Ok(desc) = BufferDesc::new(width, height, stride, format) else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let buf_key_raw = self.next_buffer_key;
        let buf_key = kosmo_surface::BufferKey::new(buf_key_raw);
        let surf_sess = kosmo_surface::SessionKey::new(session.0);

        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-surface::step");
        match self.surfaces.step(kosmo_surface::Input::CreateBuffer {
            session: surf_sess,
            buffer: buf_key,
            desc,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {
                self.next_buffer_key = self.next_buffer_key.saturating_add(1);
            }
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(_) => {
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                sess.buffers.insert(new_id, buf_key);
                self.buffer_to_session
                    .insert(buf_key_raw, (session, new_id));
                self.last_created_buffer = Some((session, buf_key));
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                let _ = self.surfaces.step(kosmo_surface::Input::DestroyBuffer {
                    session: surf_sess,
                    buffer: buf_key,
                });
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn handle_create_surface(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::CreateSurface { new_id, .. } = request else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let surf_key_raw = self.next_surface_key;
        let surf_key = kosmo_surface::SurfaceKey::new(surf_key_raw);
        let surf_sess = kosmo_surface::SessionKey::new(session.0);

        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-surface::step");
        match self.surfaces.step(kosmo_surface::Input::CreateSurface {
            session: surf_sess,
            surface: surf_key,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {
                self.next_surface_key = self.next_surface_key.saturating_add(1);
            }
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(_) => {
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                sess.surfaces.insert(new_id, surf_key);
                self.surface_to_session
                    .insert(surf_key_raw, (session, new_id));
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                let _ = self.surfaces.step(kosmo_surface::Input::DestroySurface {
                    session: surf_sess,
                    surface: surf_key,
                });
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn handle_create_app_view(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::CreateAppView {
            new_id,
            version,
            surface: surface_obj,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let (surf_key, quotas) = {
            let Some(sess) = self.sessions.get(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            let Some(&sk) = sess.surfaces.get(&surface_obj) else {
                return self.emit_violation(
                    session,
                    ViolationReason::UnknownObject,
                    request.opcode(),
                    target.get(),
                );
            };
            (sk, sess.quotas)
        };

        // Enforce the session's own view quota BEFORE Register: ViewTree's limit is
        // the ceiling over all sessions, which may be higher.
        let scene_sess = kosmo_scene::SessionKey::new(session.0);
        if self.scene.session_view_count(scene_sess) >= quotas.max_views as usize {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }

        // Pre-validate Surfaces preconditions read-only so failures never require
        // `DetachAppView` (which would transition the surface to `RoleLost`).
        let surf_sess = kosmo_surface::SessionKey::new(session.0);
        let width = self.base_config.output_width;
        let height = self.base_config.output_height;
        let Some(surf_info) = self.surfaces.surface(surf_key) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        match surf_info.role {
            kosmo_surface::SurfaceRoleKind::NoRole => {}
            kosmo_surface::SurfaceRoleKind::AppView { .. }
            | kosmo_surface::SurfaceRoleKind::RoleLost => {
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
        }
        let Some(view_stride) = width.checked_mul(4) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(view_desc) = BufferDesc::new(
            width,
            height,
            view_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let private_copy_bytes = u64::from(view_desc.byte_len());
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(private_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        let view_key_raw = self.next_view_key;
        if self
            .copies
            .allocate(ViewId::new(view_key_raw), width, height)
            .is_err()
        {
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let scene_view = kosmo_scene::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        if self.scene.step(kosmo_scene::Input::Register {
            view: scene_view,
            session: scene_sess,
            kind: ViewKind::Application,
        }) != kosmo_scene::Outcome::Accepted
        {
            self.copies.remove(ViewId::new(view_key_raw));
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        // Advance immediately once ViewTree accepted `view_key_raw` (`last_view` updated).
        self.next_view_key = self.next_view_key.saturating_add(1);

        let focus_sess = kosmo_focus::SessionKey::new(session.0);
        let focus_view = kosmo_focus::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-focus::step");
        if !matches!(
            self.focus.step(kosmo_focus::Input::RegisterView {
                view: focus_view,
                session: focus_sess,
            }),
            kosmo_focus::Outcome::Accepted(_)
        ) {
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            self.copies.remove(ViewId::new(view_key_raw));
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let surf_view = kosmo_surface::ViewKey::new(view_key_raw);
        match self.surfaces.step(kosmo_surface::Input::AttachAppView {
            session: surf_sess,
            surface: surf_key,
            view: surf_view,
            width,
            height,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {}
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(
                kosmo_surface::Rejection::SurfaceAlreadyHasRole
                | kosmo_surface::Rejection::SurfaceRoleLost,
            ) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
            kosmo_surface::Outcome::Rejected(_) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                let initial_serial = if version >= 2 {
                    sess.alloc_configure_serial(new_id)
                } else {
                    0
                };
                sess.views.insert(
                    new_id,
                    ViewRecord {
                        surface_obj,
                        surface_key: surf_key,
                        view_key: view_key_raw,
                        width,
                        height,
                        accounted_copy_bytes: private_copy_bytes,
                        kind: ServerViewKind::AppView,
                        is_shell_owned: !sess.role.application,
                        version,
                        ready_emitted: false,
                        dismissed: false,
                        last_configure_serial: initial_serial,
                        acked_configure_serial: 0,
                    },
                );
                sess.surface_views.insert(surface_obj, new_id);
                self.view_to_session
                    .insert(view_key_raw, (session, new_id, surface_obj));
                // Enqueue initial AppView.Configure (v1 or v2) BEFORE delivering Reply.
                let cfg_event = if version >= 2 {
                    Event::AppViewConfigureV2 {
                        width,
                        height,
                        serial: initial_serial,
                    }
                } else {
                    Event::AppViewConfigure { width, height }
                };
                let _ = sess.enqueue_ordinary(new_id, cfg_event, Some(new_id));
                // Emit ViewAppeared before policy decisions so it strictly precedes ActiveViewChanged.
                self.emit_shell_manager_event(ShellEvent::ViewAppeared {
                    view_id: view_key_raw,
                    session_id: session.0,
                    role: ShellViewRole::Application,
                });
                let mut decisions = Vec::new();
                self.policy.handle(
                    PolicyEvent::ViewCreated {
                        session: PolicySessionId(session.0),
                        view: PolicyViewId(view_key_raw),
                        role: PolicyRole::Application,
                    },
                    &mut decisions,
                );
                self.apply_policy_decisions(&decisions);

                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                let _ = self.surfaces.step(kosmo_surface::Input::DetachAppView {
                    session: surf_sess,
                    surface: surf_key,
                });
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn handle_create_popup(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::CreatePopup {
            new_id,
            version,
            surface: surface_obj,
            parent: parent_surface_obj,
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if anchor_width == 0 || anchor_height == 0 || width == 0 || height == 0 {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        let (surf_key, parent_rec, quotas, is_shell_sess) = {
            let Some(sess) = self.sessions.get(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            let Some(&sk) = sess.surfaces.get(&surface_obj) else {
                return self.emit_violation(
                    session,
                    ViolationReason::UnknownObject,
                    request.opcode(),
                    target.get(),
                );
            };
            let Some(&parent_view_obj) = sess.surface_views.get(&parent_surface_obj) else {
                return self.reply_error(CallError::InvalidArgument, 0);
            };
            let Some(&p_rec) = sess.views.get(&parent_view_obj) else {
                return self.reply_error(CallError::InvalidArgument, 0);
            };
            if p_rec.dismissed {
                return self.reply_error(CallError::InvalidArgument, 0);
            }
            let popup_is_shell_owned = p_rec.is_shell_owned || !sess.role.application;
            (sk, p_rec, sess.quotas, popup_is_shell_owned)
        };

        let parent_scene_view = kosmo_scene::ViewKey::new(parent_rec.view_key);
        let Some(parent_placement) = self.scene.view(parent_scene_view).and_then(|v| v.placement)
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if self.scene.is_visible(parent_scene_view) != Some(true) {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        if anchor_x
            .checked_add(anchor_width)
            .is_none_or(|r| r > parent_placement.rect.width)
            || anchor_y
                .checked_add(anchor_height)
                .is_none_or(|b| b > parent_placement.rect.height)
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let scene_sess = kosmo_scene::SessionKey::new(session.0);
        if self.scene.session_view_count(scene_sess) >= quotas.max_views as usize {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }

        let surf_sess = kosmo_surface::SessionKey::new(session.0);
        let Some(surf_info) = self.surfaces.surface(surf_key) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        match surf_info.role {
            kosmo_surface::SurfaceRoleKind::NoRole => {}
            kosmo_surface::SurfaceRoleKind::AppView { .. }
            | kosmo_surface::SurfaceRoleKind::RoleLost => {
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
        }

        let view_key_raw = self.next_view_key;
        let scene_view = kosmo_scene::ViewKey::new(view_key_raw);
        // Pre-validate conservative upper-bound view/byte quotas BEFORE consulting WindowPolicy
        // so quota/OOM failures can never roll back after WM has dismissed sibling popups.
        let Some(req_stride) = width.checked_mul(4) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(req_desc) = BufferDesc::new(
            width,
            height,
            req_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let req_copy_bytes = u64::from(req_desc.byte_len());
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(req_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        match self.scene.step(kosmo_scene::Input::RegisterPopup {
            view: scene_view,
            session: scene_sess,
            parent: parent_scene_view,
        }) {
            kosmo_scene::Outcome::Accepted => {
                self.next_view_key = self.next_view_key.saturating_add(1);
            }
            kosmo_scene::Outcome::Rejected(
                kosmo_scene::Rejection::SessionQuotaFull | kosmo_scene::Rejection::TreeFull,
            ) => {
                return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
            }
            kosmo_scene::Outcome::Rejected(_) => {
                return self.reply_error(CallError::InvalidArgument, 0);
            }
        }

        let focus_sess = kosmo_focus::SessionKey::new(session.0);
        let focus_view = kosmo_focus::ViewKey::new(view_key_raw);
        let parent_focus_view = kosmo_focus::ViewKey::new(parent_rec.view_key);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-focus::step");
        if !matches!(
            self.focus.step(kosmo_focus::Input::RegisterPopupView {
                view: focus_view,
                session: focus_sess,
                parent: parent_focus_view,
            }),
            kosmo_focus::Outcome::Accepted(_)
        ) {
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        // Consult WindowPolicy BEFORE attaching surface role or committing SessionNegotiator
        // so policy rejections leave surface NoRole and client object IDs completely untouched.
        let anchor = PopupAnchor {
            anchor: PolicyRect::new(anchor_x, anchor_y, anchor_width, anchor_height),
            width,
            height,
        };
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::PopupCreated {
                session: PolicySessionId(session.0),
                view: PolicyViewId(view_key_raw),
                parent: PolicyViewId(parent_rec.view_key),
                anchor,
            },
            &mut decisions,
        );
        if decisions
            .iter()
            .any(|d| matches!(d, PolicyDecision::Reject { .. }))
        {
            let _ = self
                .focus
                .step(kosmo_focus::Input::DestroyView { view: focus_view });
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let placed_from_policy = decisions.iter().rev().find_map(|d| match *d {
            PolicyDecision::Place { view, rect, .. } if view.0 == view_key_raw => Some(rect),
            _ => None,
        });
        let final_w = placed_from_policy.map_or(width, |r| r.width);
        let final_h = placed_from_policy.map_or(height, |r| r.height);

        let Some(view_stride) = final_w.checked_mul(4) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(view_desc) = BufferDesc::new(
            final_w,
            final_h,
            view_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let final_copy_bytes = u64::from(view_desc.byte_len());
        let (attach_w, attach_h, accounted_copy_bytes) = if final_copy_bytes > req_copy_bytes {
            (final_w, final_h, final_copy_bytes)
        } else {
            (width, height, req_copy_bytes)
        };
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(accounted_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        if self
            .copies
            .allocate_transparent(ViewId::new(view_key_raw), final_w, final_h)
            .is_err()
        {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let surf_view = kosmo_surface::ViewKey::new(view_key_raw);
        match self.surfaces.step(kosmo_surface::Input::AttachAppView {
            session: surf_sess,
            surface: surf_key,
            view: surf_view,
            width: attach_w,
            height: attach_h,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {}
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(
                kosmo_surface::Rejection::SurfaceAlreadyHasRole
                | kosmo_surface::Rejection::SurfaceRoleLost,
            ) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
            kosmo_surface::Outcome::Rejected(_) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                sess.views.insert(
                    new_id,
                    ViewRecord {
                        surface_obj,
                        surface_key: surf_key,
                        view_key: view_key_raw,
                        width: final_w,
                        height: final_h,
                        accounted_copy_bytes,
                        kind: ServerViewKind::Popup {
                            parent_view_key: parent_rec.view_key,
                        },
                        is_shell_owned: is_shell_sess,
                        version,
                        ready_emitted: false,
                        dismissed: false,
                        last_configure_serial: 0,
                        acked_configure_serial: 0,
                    },
                );
                sess.surface_views.insert(surface_obj, new_id);
                self.view_to_session
                    .insert(view_key_raw, (session, new_id, surface_obj));

                self.emit_shell_manager_event(ShellEvent::ViewAppeared {
                    view_id: view_key_raw,
                    session_id: session.0,
                    role: if is_shell_sess {
                        ShellViewRole::Shell
                    } else {
                        ShellViewRole::Application
                    },
                });
                self.apply_policy_decisions(&decisions);

                let (cfg_x, cfg_y, cfg_w, cfg_h) = self
                    .scene
                    .view(scene_view)
                    .and_then(|v| v.placement)
                    .map_or((anchor_x, anchor_y, final_w, final_h), |p| {
                        (p.rect.x, p.rect.y, p.rect.width, p.rect.height)
                    });
                if let Some(sess_mut) = self.sessions.get_mut(&session) {
                    if let Some(rec) = sess_mut.views.get_mut(&new_id) {
                        rec.width = cfg_w;
                        rec.height = cfg_h;
                    }
                    let _ = sess_mut.enqueue_ordinary(
                        new_id,
                        Event::PopupConfigure {
                            x: cfg_x,
                            y: cfg_y,
                            width: cfg_w,
                            height: cfg_h,
                        },
                        None,
                    );
                }

                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                self.copies.remove(ViewId::new(view_key_raw));
                let _ = self.surfaces.step(kosmo_surface::Input::DetachAppView {
                    session: surf_sess,
                    surface: surf_key,
                });
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn rollback_popup_policy_and_cores(&mut self, session: ServerSessionId, view_key: u64) {
        let mut ignored = Vec::new();
        self.policy.handle(
            PolicyEvent::ViewDestroyed {
                session: PolicySessionId(session.0),
                view: PolicyViewId(view_key),
            },
            &mut ignored,
        );
        let _ = self.focus.step(kosmo_focus::Input::DestroyView {
            view: kosmo_focus::ViewKey::new(view_key),
        });
        let _ = self.scene.step(kosmo_scene::Input::Destroy {
            view: kosmo_scene::ViewKey::new(view_key),
        });
    }

    fn handle_popup_reposition(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::PopupReposition {
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if anchor_width == 0 || anchor_height == 0 || width == 0 || height == 0 {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        // Verify ownership through both session ObjectTable / views and server view_to_session.
        let Some(rec) = self
            .sessions
            .get(&session)
            .filter(|s| {
                s.negotiator
                    .object_table()
                    .get_kind(target, InterfaceId::Popup)
                    .is_ok()
            })
            .and_then(|s| s.views.get(&target).copied())
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let Some(parent_view_key) = rec.popup_parent() else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if rec.dismissed
            || !self
                .view_to_session
                .get(&rec.view_key)
                .is_some_and(|&(owner, obj, _)| owner == session && obj == target)
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        let parent_scene_view = kosmo_scene::ViewKey::new(parent_view_key);
        let Some(parent_placement) = self.scene.view(parent_scene_view).and_then(|v| v.placement)
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if self.scene.is_visible(parent_scene_view) != Some(true) {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        if anchor_x
            .checked_add(anchor_width)
            .is_none_or(|r| r > parent_placement.rect.width)
            || anchor_y
                .checked_add(anchor_height)
                .is_none_or(|b| b > parent_placement.rect.height)
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        // Enforce private-copy byte quota BEFORE consulting WindowPolicy so enlargement
        // past the accounted creation budget fails cleanly without mutating WM or scene.
        let Some(req_stride) = width.checked_mul(4) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(req_desc) = BufferDesc::new(
            width,
            height,
            req_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if u64::from(req_desc.byte_len()) > rec.accounted_copy_bytes {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        let anchor = PopupAnchor {
            anchor: PolicyRect::new(anchor_x, anchor_y, anchor_width, anchor_height),
            width,
            height,
        };
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::PopupRepositioned {
                view: PolicyViewId(rec.view_key),
                anchor,
            },
            &mut decisions,
        );
        if decisions
            .iter()
            .any(|d| matches!(d, PolicyDecision::Reject { .. }))
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                self.apply_policy_decisions(&decisions);
                let scene_view = kosmo_scene::ViewKey::new(rec.view_key);
                let (cfg_x, cfg_y, cfg_w, cfg_h) = self
                    .scene
                    .view(scene_view)
                    .and_then(|v| v.placement)
                    .map_or((anchor_x, anchor_y, width, height), |p| {
                        (p.rect.x, p.rect.y, p.rect.width, p.rect.height)
                    });
                if let Some(sess_mut) = self.sessions.get_mut(&session) {
                    if let Some(view_mut) = sess_mut.views.get_mut(&target) {
                        view_mut.width = cfg_w;
                        view_mut.height = cfg_h;
                    }
                    let _ = sess_mut.enqueue_ordinary(
                        target,
                        Event::PopupConfigure {
                            x: cfg_x,
                            y: cfg_y,
                            width: cfg_w,
                            height: cfg_h,
                        },
                        None,
                    );
                }
                // Notify any repositioned child popups of their updated geometry.
                for decision in &decisions {
                    if let PolicyDecision::Place { view, rect, .. } = *decision
                        && view.0 != rec.view_key
                        && let Some(&(child_sess, child_obj, _)) = self.view_to_session.get(&view.0)
                        && let Some(sess_mut) = self.sessions.get_mut(&child_sess)
                        && sess_mut
                            .views
                            .get(&child_obj)
                            .is_some_and(|v| v.is_popup() && !v.dismissed)
                    {
                        let _ = sess_mut.enqueue_ordinary(
                            child_obj,
                            Event::PopupConfigure {
                                x: rect.x,
                                y: rect.y,
                                width: rect.width,
                                height: rect.height,
                            },
                            None,
                        );
                    }
                }
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_create_dialog(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::CreateDialog {
            new_id,
            version,
            surface: surface_obj,
            parent: parent_raw,
            modal,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let (surf_key, parent_view_key, parent_root_task, quotas, dialog_is_shell_owned) = {
            let Some(sess) = self.sessions.get(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            let Some(&sk) = sess.surfaces.get(&surface_obj) else {
                return self.emit_violation(
                    session,
                    ViolationReason::UnknownObject,
                    request.opcode(),
                    target.get(),
                );
            };
            let (parent_vk, root_vk) = if parent_raw == 0 {
                (None, None)
            } else {
                let Ok(parent_obj) = ObjectId::new(parent_raw) else {
                    return self.reply_error(CallError::InvalidArgument, 0);
                };
                let Some(&p_rec) = sess.views.get(&parent_obj) else {
                    return self.reply_error(CallError::InvalidArgument, 0);
                };
                if p_rec.dismissed {
                    return self.reply_error(CallError::InvalidArgument, 0);
                }
                let Some(root) = p_rec.dialog_parent_root() else {
                    return self.reply_error(CallError::InvalidArgument, 0);
                };
                (Some(p_rec.view_key), Some(root))
            };
            (sk, parent_vk, root_vk, sess.quotas, !sess.role.application)
        };

        let scene_sess = kosmo_scene::SessionKey::new(session.0);
        if self.scene.session_view_count(scene_sess) >= quotas.max_views as usize {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }

        let surf_sess = kosmo_surface::SessionKey::new(session.0);
        let Some(surf_info) = self.surfaces.surface(surf_key) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        match surf_info.role {
            kosmo_surface::SurfaceRoleKind::NoRole => {}
            kosmo_surface::SurfaceRoleKind::AppView { .. }
            | kosmo_surface::SurfaceRoleKind::RoleLost => {
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
        }

        // Pre-validate conservative upper-bound view/byte quotas (output size) BEFORE
        // consulting WindowPolicy so quota/OOM failures never roll back WM state.
        let Some(max_stride) = self.base_config.output_width.checked_mul(4) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(max_desc) = BufferDesc::new(
            self.base_config.output_width,
            self.base_config.output_height,
            max_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let max_copy_bytes = u64::from(max_desc.byte_len());
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(max_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        let view_key_raw = self.next_view_key;
        let scene_view = kosmo_scene::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        if self.scene.step(kosmo_scene::Input::Register {
            view: scene_view,
            session: scene_sess,
            kind: ViewKind::Application,
        }) != kosmo_scene::Outcome::Accepted
        {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        self.next_view_key = self.next_view_key.saturating_add(1);

        let focus_sess = kosmo_focus::SessionKey::new(session.0);
        let focus_view = kosmo_focus::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-focus::step");
        if !matches!(
            self.focus.step(kosmo_focus::Input::RegisterView {
                view: focus_view,
                session: focus_sess,
            }),
            kosmo_focus::Outcome::Accepted(_)
        ) {
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let modality = if modal {
            DialogModality::TaskModal
        } else {
            DialogModality::Modeless
        };
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::DialogCreated {
                session: PolicySessionId(session.0),
                view: PolicyViewId(view_key_raw),
                parent: parent_view_key.map(PolicyViewId),
                modality,
                requested_size: None,
            },
            &mut decisions,
        );
        if let Some(reason) = decisions.iter().find_map(|d| match *d {
            PolicyDecision::Reject { reason, .. } => Some(reason),
            _ => None,
        }) {
            let _ = self
                .focus
                .step(kosmo_focus::Input::DestroyView { view: focus_view });
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            return match reason {
                PolicyRejectionReason::ModalDepthExceeded => {
                    self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code())
                }
                _ => self.reply_error(CallError::InvalidArgument, 0),
            };
        }

        let placed_from_policy = decisions.iter().rev().find_map(|d| match *d {
            PolicyDecision::Place { view, rect, .. } if view.0 == view_key_raw => Some(rect),
            _ => None,
        });
        let width = placed_from_policy.map_or(self.base_config.output_width, |r| r.width);
        let height = placed_from_policy.map_or(self.base_config.output_height, |r| r.height);

        let Some(view_stride) = width.checked_mul(4) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(view_desc) = BufferDesc::new(
            width,
            height,
            view_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let placed_copy_bytes = u64::from(view_desc.byte_len());
        let (attach_w, attach_h, accounted_copy_bytes) = if placed_copy_bytes > max_copy_bytes {
            (width, height, placed_copy_bytes)
        } else {
            (
                self.base_config.output_width,
                self.base_config.output_height,
                max_copy_bytes,
            )
        };
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(accounted_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        if self
            .copies
            .allocate_transparent(ViewId::new(view_key_raw), width, height)
            .is_err()
        {
            self.rollback_popup_policy_and_cores(session, view_key_raw);
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let surf_view = kosmo_surface::ViewKey::new(view_key_raw);
        match self.surfaces.step(kosmo_surface::Input::AttachAppView {
            session: surf_sess,
            surface: surf_key,
            view: surf_view,
            width: attach_w,
            height: attach_h,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {}
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(
                kosmo_surface::Rejection::SurfaceAlreadyHasRole
                | kosmo_surface::Rejection::SurfaceRoleLost,
            ) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
            kosmo_surface::Outcome::Rejected(_) => {
                self.copies.remove(ViewId::new(view_key_raw));
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                let serial = sess.alloc_configure_serial(new_id);
                let root_task_view_key = parent_root_task.unwrap_or(view_key_raw);
                sess.views.insert(
                    new_id,
                    ViewRecord {
                        surface_obj,
                        surface_key: surf_key,
                        view_key: view_key_raw,
                        width,
                        height,
                        accounted_copy_bytes,
                        kind: ServerViewKind::Dialog {
                            parent_view_key,
                            root_task_view_key,
                            modal,
                        },
                        is_shell_owned: dialog_is_shell_owned,
                        version,
                        ready_emitted: false,
                        dismissed: false,
                        last_configure_serial: serial,
                        acked_configure_serial: 0,
                    },
                );
                sess.surface_views.insert(surface_obj, new_id);
                self.view_to_session
                    .insert(view_key_raw, (session, new_id, surface_obj));
                // Enqueue initial 20-byte AppView.Configure v2 with serial BEFORE Reply.
                let _ = sess.enqueue_ordinary(
                    new_id,
                    Event::AppViewConfigureV2 {
                        width,
                        height,
                        serial,
                    },
                    Some(new_id),
                );
                self.emit_shell_manager_event(ShellEvent::ViewAppeared {
                    view_id: view_key_raw,
                    session_id: session.0,
                    role: ShellViewRole::Application,
                });
                // Stamp authenticated ServerSessionId when notifying privileged shell v2.
                self.emit_shell_manager_v2_event(ShellEvent::AppDialogRequested {
                    view_id: view_key_raw,
                    session_id: session.0,
                    parent_view_id: parent_view_key.unwrap_or(0),
                    modal,
                });
                self.apply_policy_decisions(&decisions);

                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                self.copies.remove(ViewId::new(view_key_raw));
                let _ = self.surfaces.step(kosmo_surface::Input::DetachAppView {
                    session: surf_sess,
                    surface: surf_key,
                });
                self.rollback_popup_policy_and_cores(session, view_key_raw);
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn handle_create_shell_surface(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::CreateShellSurface {
            new_id,
            version,
            surface: surface_obj,
            role,
            ..
        }) = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let (surf_key, quotas, is_shell_sess) = {
            let Some(sess) = self.sessions.get(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            if !sess.role.shell {
                return self.reply_error(
                    CallError::PermissionDenied,
                    u32::from(InterfaceId::ShellSurface.number()),
                );
            }
            let Some(&sk) = sess.surfaces.get(&surface_obj) else {
                return self.emit_violation(
                    session,
                    ViolationReason::UnknownObject,
                    request.opcode(),
                    target.get(),
                );
            };
            (sk, sess.quotas, sess.role.shell)
        };

        let scene_sess = kosmo_scene::SessionKey::new(session.0);
        if self.scene.session_view_count(scene_sess) >= quotas.max_views as usize {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }

        let surf_sess = kosmo_surface::SessionKey::new(session.0);
        let width = self.base_config.output_width;
        let height = self.base_config.output_height;
        let Some(surf_info) = self.surfaces.surface(surf_key) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        match surf_info.role {
            kosmo_surface::SurfaceRoleKind::NoRole => {}
            kosmo_surface::SurfaceRoleKind::AppView { .. }
            | kosmo_surface::SurfaceRoleKind::RoleLost => {
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
        }
        let Some(view_stride) = width.checked_mul(4) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let Ok(view_desc) = BufferDesc::new(
            width,
            height,
            view_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        ) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        let private_copy_bytes = u64::from(view_desc.byte_len());
        let Some(surf_usage) = self.surfaces.session_usage(surf_sess) else {
            return self.reply_error(CallError::OutOfMemory, 0);
        };
        if surf_usage.views >= surf_usage.quotas.views {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        if surf_usage
            .buffer_bytes
            .checked_add(private_copy_bytes)
            .is_none_or(|bytes| bytes > surf_usage.quotas.buffer_bytes)
        {
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::BufferBytes.code());
        }

        let view_key_raw = self.next_view_key;
        let use_transparent = version >= 2;
        let alloc_res = if use_transparent {
            self.copies
                .allocate_transparent(ViewId::new(view_key_raw), width, height)
        } else {
            self.copies
                .allocate(ViewId::new(view_key_raw), width, height)
        };
        if alloc_res.is_err() {
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let scene_view = kosmo_scene::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        if self.scene.step(kosmo_scene::Input::Register {
            view: scene_view,
            session: scene_sess,
            kind: ViewKind::Shell,
        }) != kosmo_scene::Outcome::Accepted
        {
            self.copies.remove(ViewId::new(view_key_raw));
            return self.reply_error(CallError::QuotaExceeded, QuotaKind::Views.code());
        }
        self.next_view_key = self.next_view_key.saturating_add(1);

        let focus_sess = kosmo_focus::SessionKey::new(session.0);
        let focus_view = kosmo_focus::ViewKey::new(view_key_raw);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-focus::step");
        if !matches!(
            self.focus.step(kosmo_focus::Input::RegisterView {
                view: focus_view,
                session: focus_sess,
            }),
            kosmo_focus::Outcome::Accepted(_)
        ) {
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            self.copies.remove(ViewId::new(view_key_raw));
            return self.reply_error(CallError::OutOfMemory, 0);
        }

        let surf_view = kosmo_surface::ViewKey::new(view_key_raw);
        match self.surfaces.step(kosmo_surface::Input::AttachAppView {
            session: surf_sess,
            surface: surf_key,
            view: surf_view,
            width,
            height,
        }) {
            kosmo_surface::Outcome::Accepted(_) => {}
            kosmo_surface::Outcome::Rejected(kosmo_surface::Rejection::QuotaExceeded(kind)) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.reply_error(CallError::QuotaExceeded, kind.code());
            }
            kosmo_surface::Outcome::Rejected(
                kosmo_surface::Rejection::SurfaceAlreadyHasRole
                | kosmo_surface::Rejection::SurfaceRoleLost,
            ) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.emit_violation(
                    session,
                    ViolationReason::StateViolation,
                    request.opcode(),
                    target.get(),
                );
            }
            kosmo_surface::Outcome::Rejected(_) => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                return self.reply_error(CallError::OutOfMemory, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                sess.views.insert(
                    new_id,
                    ViewRecord {
                        surface_obj,
                        surface_key: surf_key,
                        view_key: view_key_raw,
                        width,
                        height,
                        accounted_copy_bytes: private_copy_bytes,
                        kind: ServerViewKind::Shell(role),
                        is_shell_owned: true,
                        version,
                        ready_emitted: false,
                        dismissed: false,
                        last_configure_serial: 0,
                        acked_configure_serial: 0,
                    },
                );
                sess.surface_views.insert(surface_obj, new_id);
                self.view_to_session
                    .insert(view_key_raw, (session, new_id, surface_obj));
                // Enqueue initial ShellSurface.Configure on reserved slots BEFORE Reply.
                sess.enqueue_reserved(
                    new_id,
                    Event::Shell(ShellEvent::Configure { width, height }),
                    None,
                );
                self.emit_shell_manager_event(ShellEvent::ViewAppeared {
                    view_id: view_key_raw,
                    session_id: session.0,
                    role: ShellViewRole::Shell,
                });
                // Gate v2 Overlay/Background auto-placement strictly on ShellSurface v2+;
                // v1 ShellSurface preserves 0.1 ViewCreated(Shell) semantics for all roles.
                if version < 2 {
                    let mut decisions = Vec::new();
                    self.policy.handle(
                        PolicyEvent::ViewCreated {
                            session: PolicySessionId(session.0),
                            view: PolicyViewId(view_key_raw),
                            role: PolicyRole::Shell,
                        },
                        &mut decisions,
                    );
                    self.apply_policy_decisions(&decisions);
                } else {
                    match role {
                        ShellSurfaceRole::StatusBar => {
                            let mut decisions = Vec::new();
                            self.policy.handle(
                                PolicyEvent::ViewCreated {
                                    session: PolicySessionId(session.0),
                                    view: PolicyViewId(view_key_raw),
                                    role: PolicyRole::Shell,
                                },
                                &mut decisions,
                            );
                            self.apply_policy_decisions(&decisions);
                        }
                        ShellSurfaceRole::Overlay if is_shell_sess => {
                            let mut decisions = Vec::new();
                            self.policy.handle(
                                PolicyEvent::ShellOverlayCreated {
                                    session: PolicySessionId(session.0),
                                    view: PolicyViewId(view_key_raw),
                                    rect: None,
                                },
                                &mut decisions,
                            );
                            self.apply_policy_decisions(&decisions);
                        }
                        ShellSurfaceRole::Overlay | ShellSurfaceRole::Background => {
                            let output = self.primary_output_key();
                            if let Some(out_size) = self.scene.output_size(output) {
                                let reserved_bottom = self
                                    .scene
                                    .reserved_area(output)
                                    .map_or(0, |r| r.y.saturating_add(r.height))
                                    .min(out_size.height);
                                let avail_h = out_size.height.saturating_sub(reserved_bottom);
                                if out_size.width > 0 && avail_h > 0 {
                                    let rect =
                                        Rect::new(0, reserved_bottom, out_size.width, avail_h);
                                    if self.scene.step(kosmo_scene::Input::Place {
                                        view: scene_view,
                                        output,
                                        layer: Layer::Background,
                                        rect,
                                    }) == kosmo_scene::Outcome::Accepted
                                    {
                                        self.scene_dirty_outputs.insert(output);
                                    }
                                }
                            }
                        }
                    }
                }

                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => {
                let _ = self
                    .focus
                    .step(kosmo_focus::Input::DestroyView { view: focus_view });
                let _ = self
                    .scene
                    .step(kosmo_scene::Input::Destroy { view: scene_view });
                self.copies.remove(ViewId::new(view_key_raw));
                let _ = self.surfaces.step(kosmo_surface::Input::DetachAppView {
                    session: surf_sess,
                    surface: surf_key,
                });
                self.finish_raw_outcome(session, other)
            }
        }
    }

    fn handle_set_placement(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let (is_v2, layer, x, y, width, height, output_id) = match request {
            Request::Shell(ShellRequest::SetPlacement {
                layer,
                x,
                y,
                width,
                height,
                ..
            }) => (false, layer, x, y, width, height, 0_u32),
            Request::Shell(ShellRequest::SetPlacementV2 {
                layer,
                x,
                y,
                width,
                height,
                output_id,
                ..
            }) => (true, layer, x, y, width, height, output_id),
            _ => return self.reply_error(CallError::InvalidArgument, 0),
        };
        let Some((is_shell_sess, rec)) = self
            .sessions
            .get(&session)
            .and_then(|s| s.views.get(&target).copied().map(|r| (s.role.shell, r)))
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if !is_shell_sess || !rec.is_shell() || rec.dismissed {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellSurface.number()),
            );
        }
        let scene_layer = if is_v2 {
            let Some(l) = to_scene_shell_layer(layer) else {
                return self.reply_error(
                    CallError::PermissionDenied,
                    u32::from(InterfaceId::ShellSurface.number()),
                );
            };
            l
        } else if layer == ShellLayer::Shell {
            Layer::Shell
        } else {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellSurface.number()),
            );
        };
        if width == 0 || height == 0 {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        let output = OutputKey::new(u64::from(output_id));
        let Some(out_size) = self.scene.output_size(output) else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if x.checked_add(width).is_none_or(|r| r > out_size.width)
            || y.checked_add(height).is_none_or(|b| b > out_size.height)
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let resized = width != rec.width || height != rec.height;
        let pending_copy = if resized {
            let fb_res = if rec.uses_transparent_copy() {
                kosmo_compositor::FrameBuffer::new_transparent(width, height)
            } else {
                kosmo_compositor::FrameBuffer::new_opaque_black(width, height)
            };
            match fb_res {
                Ok(copy) => Some(copy),
                Err(_) => return self.reply_error(CallError::OutOfMemory, 0),
            }
        } else {
            None
        };

        let scene_view = kosmo_scene::ViewKey::new(rec.view_key);
        let prev_output = self
            .scene
            .view(scene_view)
            .and_then(|v| v.placement)
            .map(|p| p.output);
        let rect = Rect::new(x, y, width, height);
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        match self.scene.step(kosmo_scene::Input::Place {
            view: scene_view,
            output,
            layer: scene_layer,
            rect,
        }) {
            kosmo_scene::Outcome::Accepted => {
                if let Some(copy) = pending_copy {
                    self.copies.insert(ViewId::new(rec.view_key), copy);
                }
                if let Some(prev) = prev_output {
                    self.scene_dirty_outputs.insert(prev);
                }
                self.scene_dirty_outputs.insert(output);
            }
            kosmo_scene::Outcome::Rejected(kosmo_scene::Rejection::LayerNotAllowed) => {
                return self.reply_error(
                    CallError::PermissionDenied,
                    u32::from(InterfaceId::ShellSurface.number()),
                );
            }
            kosmo_scene::Outcome::Rejected(_) => {
                return self.reply_error(CallError::InvalidArgument, 0);
            }
        }

        let Some(sess) = self.sessions.get_mut(&session) else {
            return ConformanceStep {
                reply: None,
                closed: true,
            };
        };
        let outcome = sess.negotiator.handle_request(
            target,
            request,
            attached_memory_objects,
            attached_memory_bytes,
        );
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                if let Some(view_mut) = sess.views.get_mut(&target) {
                    view_mut.width = width;
                    view_mut.height = height;
                    view_mut.accounted_copy_bytes = u64::from(width)
                        .saturating_mul(u64::from(height))
                        .saturating_mul(4);
                }
                sess.enqueue_reserved(
                    target,
                    Event::Shell(ShellEvent::Configure { width, height }),
                    None,
                );
                if scene_layer == Layer::Background {
                    self.drop_shell_view_focus_and_popups(session, rec.view_key);
                } else if matches!(rec.kind, ServerViewKind::Shell(ShellSurfaceRole::StatusBar))
                    && scene_layer == Layer::Shell
                    && output == self.primary_output_key()
                    && x == 0
                    && y == self
                        .scene
                        .reserved_area(output)
                        .map_or(0, |r| r.y.saturating_add(r.height))
                        .min(out_size.height)
                    && width == out_size.width
                {
                    let mut decisions = Vec::new();
                    self.policy.handle(
                        PolicyEvent::ShellStatusBarHeightChanged { height },
                        &mut decisions,
                    );
                    let layout_decisions: Vec<PolicyDecision> = decisions
                        .into_iter()
                        .filter(|d| {
                            matches!(
                                d,
                                PolicyDecision::Place { .. } | PolicyDecision::Raise { .. }
                            )
                        })
                        .collect();
                    if !layout_decisions.is_empty() {
                        self.apply_policy_decisions(&layout_decisions);
                    }
                }
                if prev_output != Some(output) {
                    let mut out_decisions = Vec::new();
                    self.policy.handle(
                        PolicyEvent::ViewOutputChanged {
                            view: PolicyViewId(rec.view_key),
                            output: PolicyOutputId(output_id),
                        },
                        &mut out_decisions,
                    );
                    // Preserve the caller's explicit validated placement for `rec.view_key`
                    // while letting dependent views adjust to bar occupancy changes.
                    let dep_decisions: Vec<PolicyDecision> = out_decisions
                        .into_iter()
                        .filter(|d| {
                            !matches!(d, PolicyDecision::Place { view, .. } if view.0 == rec.view_key)
                        })
                        .collect();
                    if !dep_decisions.is_empty() {
                        self.apply_policy_decisions(&dep_decisions);
                    }
                }
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_set_visible(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::SetVisible { visible, .. }) = request else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let Some((is_shell_sess, rec)) = self
            .sessions
            .get(&session)
            .and_then(|s| s.views.get(&target).copied().map(|r| (s.role.shell, r)))
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if !is_shell_sess || !rec.is_shell() || rec.dismissed {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellSurface.number()),
            );
        }
        let scene_view = kosmo_scene::ViewKey::new(rec.view_key);
        let placed_output = self
            .scene
            .view(scene_view)
            .and_then(|v| v.placement.map(|p| p.output));
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        if self.scene.step(kosmo_scene::Input::SetVisible {
            view: scene_view,
            visible,
        }) != kosmo_scene::Outcome::Accepted
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                if let Some(out) = placed_output {
                    self.scene_dirty_outputs.insert(out);
                }
                if !visible {
                    self.drop_shell_view_focus_and_popups(session, rec.view_key);
                }
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_set_layer(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::SetLayer { layer, .. }) = request else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let Some((is_shell_sess, rec)) = self
            .sessions
            .get(&session)
            .and_then(|s| s.views.get(&target).copied().map(|r| (s.role.shell, r)))
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if !is_shell_sess || !rec.is_shell() || rec.dismissed {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellSurface.number()),
            );
        }
        let Some(scene_layer) = to_scene_shell_layer(layer) else {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellSurface.number()),
            );
        };
        let scene_view = kosmo_scene::ViewKey::new(rec.view_key);
        let placed_output = self
            .scene
            .view(scene_view)
            .and_then(|v| v.placement.map(|p| p.output));
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        match self.scene.step(kosmo_scene::Input::SetShellLayer {
            view: scene_view,
            layer: scene_layer,
        }) {
            kosmo_scene::Outcome::Accepted => {
                if let Some(out) = placed_output {
                    self.scene_dirty_outputs.insert(out);
                }
            }
            kosmo_scene::Outcome::Rejected(kosmo_scene::Rejection::LayerNotAllowed) => {
                return self.reply_error(
                    CallError::PermissionDenied,
                    u32::from(InterfaceId::ShellSurface.number()),
                );
            }
            kosmo_scene::Outcome::Rejected(_) => {
                return self.reply_error(CallError::InvalidArgument, 0);
            }
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                if scene_layer == Layer::Background {
                    self.drop_shell_view_focus_and_popups(session, rec.view_key);
                }
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn restore_fallback_focus_after_shell(&mut self, dropped_view: u64) {
        if self.focus.holder().is_some() {
            return;
        }
        let candidate = self
            .pre_shell_focus
            .take()
            .filter(|&v| {
                v != dropped_view
                    && self
                        .eligible_focus_view_info(v)
                        .is_some_and(|(_, is_sh)| !is_sh)
            })
            .or_else(|| {
                self.scene
                    .stacking_order(self.primary_output_key(), Layer::Application)
                    .and_then(|order| {
                        order.iter().rev().map(|vk| vk.get()).find(|&v| {
                            v != dropped_view
                                && self
                                    .eligible_focus_view_info(v)
                                    .is_some_and(|(_, is_sh)| !is_sh)
                        })
                    })
            })
            .or_else(|| {
                self.view_to_session.keys().rev().copied().find(|&v| {
                    v != dropped_view
                        && self
                            .eligible_focus_view_info(v)
                            .is_some_and(|(_, is_sh)| !is_sh)
                })
            });
        if let Some(fallback) = candidate
            && let Some(&(owner_sess, _, _)) = self.view_to_session.get(&fallback)
        {
            let fallback = self
                .topmost_modal_for_view(owner_sess, fallback)
                .unwrap_or(fallback);
            #[cfg(feature = "call-probes")]
            crate::probe!("kosmo-focus::step");
            if let kosmo_focus::Outcome::Accepted(outputs) =
                self.focus.step(kosmo_focus::Input::FocusDecision {
                    view: Some(kosmo_focus::ViewKey::new(fallback)),
                })
            {
                self.dispatch_focus_outputs(&outputs);
                self.maybe_emit_active_view_changed(None);
            }
            self.set_foreground_if_app(owner_sess);
        }
    }

    fn drop_shell_view_focus_and_popups(&mut self, session: ServerSessionId, view_key: u64) {
        let focus_view = kosmo_focus::ViewKey::new(view_key);
        let holder_before = self.focus.holder();
        let victims = self.dismiss_descendant_popups(session, view_key);
        let was_holder = holder_before == Some(focus_view)
            || holder_before.is_some_and(|h| victims.contains(&h.get()));

        if !was_holder {
            if !victims.is_empty() {
                self.cascade_dismissed_popups
                    .extend(victims.iter().copied());
                let mut decisions = Vec::new();
                for vk in victims {
                    self.policy.handle(
                        PolicyEvent::ViewDestroyed {
                            session: PolicySessionId(session.0),
                            view: PolicyViewId(vk),
                        },
                        &mut decisions,
                    );
                }
                self.apply_policy_decisions(&decisions);
                self.cascade_dismissed_popups.clear();
            }
            return;
        }

        self.cascade_dismissed_popups
            .extend(victims.iter().copied());
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::FocusHolderLost {
                previous: PolicyViewId(view_key),
            },
            &mut decisions,
        );
        for vk in victims {
            let already_dismissed = decisions
                .iter()
                .any(|d| matches!(*d, PolicyDecision::Dismiss { view } if view.0 == vk));
            if !already_dismissed {
                self.policy.handle(
                    PolicyEvent::ViewDestroyed {
                        session: PolicySessionId(session.0),
                        view: PolicyViewId(vk),
                    },
                    &mut decisions,
                );
            }
        }
        let policy_set_focus = decisions
            .iter()
            .any(|d| matches!(d, PolicyDecision::SetFocus { .. }));
        self.apply_policy_decisions(&decisions);
        self.cascade_dismissed_popups.clear();
        if self.focus.holder() == Some(focus_view) {
            let prev_holder = self.focus.holder();
            #[cfg(feature = "call-probes")]
            crate::probe!("kosmo-focus::step");
            if let kosmo_focus::Outcome::Accepted(outputs) = self
                .focus
                .step(kosmo_focus::Input::FocusDecision { view: None })
            {
                self.dispatch_focus_outputs(&outputs);
                self.maybe_emit_active_view_changed(prev_holder);
            }
        }
        // Preserve an explicit policy `SetFocus { view: None }` when no fallback
        // view should be restored after the shell view loses focus.
        if !policy_set_focus {
            self.restore_fallback_focus_after_shell(view_key);
        }
    }

    fn handle_focus_view(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::FocusView { view_id, .. }) = request else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let is_shell_sess = self
            .sessions
            .get(&session)
            .is_some_and(|s| !s.closed && s.role.shell);
        if !is_shell_sess {
            return self.reply_error(
                CallError::PermissionDenied,
                u32::from(InterfaceId::ShellManager.number()),
            );
        }
        let Some((owner_sess, target_is_shell)) = self.eligible_focus_view_info(view_id) else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                let (
                    effective_view,
                    effective_owner,
                    effective_is_shell,
                    policy_tracks_shell_focus,
                    extra_decisions,
                ) = self.resolve_policy_focus_target(view_id, owner_sess, target_is_shell);
                if effective_is_shell && !policy_tracks_shell_focus && !extra_decisions.is_empty() {
                    self.apply_policy_decisions(&extra_decisions);
                }
                let focus_view = kosmo_focus::ViewKey::new(effective_view);
                if self.focus.holder() != Some(focus_view) {
                    let prev_holder = self.focus.holder();
                    #[cfg(feature = "call-probes")]
                    crate::probe!("kosmo-focus::step");
                    if let kosmo_focus::Outcome::Accepted(outputs) =
                        self.focus.step(kosmo_focus::Input::ShellFocusTransfer {
                            view: focus_view,
                            generation: self.focus.generation(),
                        })
                    {
                        if effective_is_shell && !policy_tracks_shell_focus {
                            if let Some(prev) = prev_holder
                                && self
                                    .eligible_focus_view_info(prev.get())
                                    .is_some_and(|(_, prev_is_shell)| !prev_is_shell)
                            {
                                self.pre_shell_focus = Some(prev.get());
                            }
                        } else {
                            self.pre_shell_focus = None;
                        }
                        self.dispatch_focus_outputs(&outputs);
                        self.maybe_emit_active_view_changed(prev_holder);
                    }
                }
                if !effective_is_shell {
                    self.set_foreground_if_app(effective_owner);
                }
                if (!effective_is_shell || policy_tracks_shell_focus) && !extra_decisions.is_empty()
                {
                    self.apply_policy_decisions(&extra_decisions);
                }

                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_activate_view(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::ActivateView { view_id, .. }) = request else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let is_live_non_shell = self
            .view_to_session
            .get(&view_id)
            .and_then(|&(owner_sess, view_obj, _)| {
                self.sessions
                    .get(&owner_sess)
                    .filter(|s| !s.closed)
                    .and_then(|s| s.views.get(&view_obj))
            })
            .is_some_and(|rec| !rec.is_shell_owned && !rec.dismissed);
        if !is_live_non_shell {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                let mut decisions = Vec::new();
                self.policy.handle(
                    PolicyEvent::ShellActivateView {
                        view: PolicyViewId(view_id),
                    },
                    &mut decisions,
                );
                self.apply_policy_decisions(&decisions);
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    /// Returns all currently live logical outputs keyed by monotonic `output_id`.
    pub fn logical_outputs(&self) -> &BTreeMap<u32, LogicalOutputMeta> {
        &self.logical_outputs
    }

    /// Returns metadata for live logical output `output_id`, if present.
    pub fn logical_output(&self, output_id: u32) -> Option<LogicalOutputMeta> {
        self.logical_outputs.get(&output_id).copied()
    }

    /// Updates the advertised refresh rate (in millihertz) of initial output `output_id`.
    pub fn set_output_refresh_millihz(&mut self, output_id: u32, refresh_millihz: u32) {
        if let Some(meta) = self.logical_outputs.get_mut(&output_id) {
            meta.refresh_millihz = refresh_millihz;
        }
    }

    /// Drains pending virtual logical-output additions and removals queued for [`crate::ServerLoop`].
    pub fn drain_pending_output_changes(&mut self) -> Vec<PendingOutputChange> {
        self.pending_output_changes.drain(..).collect()
    }

    fn primary_output_key(&self) -> OutputKey {
        self.logical_outputs
            .keys()
            .next()
            .map_or(OutputKey::new(0), |&id| OutputKey::new(u64::from(id)))
    }

    /// Assigns an existing live view `view_key` onto live output `output_id` via
    /// [`PolicyEvent::ViewOutputChanged`], applying policy decisions and sending
    /// `Configure` if the view's placed dimensions changed.
    ///
    /// Integration-test helper for staging multi-output view placement prior to
    /// exercising output removal and migration.
    #[doc(hidden)]
    pub fn assign_view_output(&mut self, view_key: u64, output_id: u32) -> bool {
        if !self.logical_outputs.contains_key(&output_id)
            || !self.view_to_session.contains_key(&view_key)
        {
            return false;
        }
        let before = self.snapshot_placed_view_sizes();
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::ViewOutputChanged {
                view: PolicyViewId(view_key),
                output: PolicyOutputId(output_id),
            },
            &mut decisions,
        );
        self.apply_policy_decisions(&decisions);
        self.emit_migrated_configures(&before);
        true
    }

    /// Registers a dynamically attached device-backed output (e.g., from a
    /// display `EpochChanged` event) into [`ViewTree`], [`Indicator`],
    /// [`WindowPolicy`], and subscribed `Output` protocol handles.
    ///
    /// Returns the assigned monotonic [`LogicalOutputMeta`] on success.
    pub fn add_device_output(
        &mut self,
        width: u32,
        height: u32,
        refresh_millihz: u32,
    ) -> Option<LogicalOutputMeta> {
        if width == 0 || height == 0 || self.logical_outputs.len() >= MAX_OUTPUTS {
            return None;
        }
        let next_x = self
            .logical_outputs
            .values()
            .map(|m| m.x.saturating_add(m.logical_width))
            .max()
            .unwrap_or(0);
        self.commit_new_logical_output(
            next_x,
            0,
            width,
            height,
            OutputTransform::Normal,
            1,
            1,
            refresh_millihz,
            false,
        )
        .ok()
    }

    /// Updates a device-backed output's advertised mode after a display
    /// `EpochChanged` event and broadcasts `OutputGeometry` / `OutputModeChanged`
    /// / `OutputDone` to subscribed `Output` handles.
    pub fn update_device_output_mode(
        &mut self,
        output_id: u32,
        width: u32,
        height: u32,
        refresh_millihz: u32,
    ) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        let Some(prev) = self.logical_outputs.get(&output_id).copied() else {
            return false;
        };
        let mut updated = prev;
        updated.logical_width = width;
        updated.logical_height = height;
        updated.refresh_millihz = refresh_millihz;
        self.logical_outputs.insert(output_id, updated);
        let before = self.snapshot_placed_view_sizes();
        if prev.logical_width != width || prev.logical_height != height {
            let mut decisions = Vec::new();
            self.policy.handle(
                PolicyEvent::OutputConfigured {
                    output: PolicyOutputId(output_id),
                    width,
                    height,
                },
                &mut decisions,
            );
            self.apply_policy_decisions(&decisions);
            self.emit_migrated_configures(&before);
        }
        self.broadcast_output_added(updated);
        true
    }

    /// Removes a device-backed output (e.g., closed nested window or removed
    /// headless virtual output), migrating views to the lowest surviving output
    /// and broadcasting `OutputRemoved` + `OutputDone`.
    pub fn remove_device_output(&mut self, output_id: u32) -> bool {
        if self.logical_outputs.len() <= 1 || !self.logical_outputs.contains_key(&output_id) {
            return false;
        }
        self.commit_remove_logical_output(output_id, false)
    }

    fn compute_reserved_for_new_output(
        &self,
        width: u32,
        height: u32,
    ) -> Result<Option<Rect>, CallError> {
        if self.trusted_bar_height == 0 {
            return Ok(None);
        }
        if height <= 1 {
            return Err(CallError::InvalidArgument);
        }
        let reserved_h = self.trusted_bar_height.min(height - 1);
        if width < MIN_RESERVED_WIDTH || reserved_h < MIN_RESERVED_HEIGHT || reserved_h >= height {
            return Err(CallError::InvalidArgument);
        }
        Ok(Some(Rect::new(0, 0, width, reserved_h)))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors logical output geometry and transform fields directly"
    )]
    fn commit_new_logical_output(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
        refresh_millihz: u32,
        is_virtual: bool,
    ) -> Result<LogicalOutputMeta, CallError> {
        if width == 0
            || height == 0
            || scale_num == 0
            || scale_den == 0
            || scale_num < scale_den
            || u64::from(scale_num) > u64::from(scale_den).saturating_mul(4)
        {
            return Err(CallError::InvalidArgument);
        }
        if self.logical_outputs.len() >= MAX_OUTPUTS {
            return Err(CallError::QuotaExceeded);
        }
        let scale =
            OutputScale::new(scale_num, scale_den).map_err(|_| CallError::InvalidArgument)?;
        let c_transform = to_compositor_transform(transform);
        let (phys_w, phys_h) = physical_dimensions(width, height, c_transform, scale)
            .map_err(|_| CallError::InvalidArgument)?;
        // Guard against absurd physical allocation sizes that cannot fit in an Rgba8Premul FrameBuffer.
        let stride = phys_w.checked_mul(4).ok_or(CallError::InvalidArgument)?;
        let _ = BufferDesc::new(
            phys_w,
            phys_h,
            stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        )
        .map_err(|_| CallError::InvalidArgument)?;
        let logical_stride = width.checked_mul(4).ok_or(CallError::InvalidArgument)?;
        let _ = BufferDesc::new(
            width,
            height,
            logical_stride,
            kosmo_types::PixelFormat::Rgba8Premul,
        )
        .map_err(|_| CallError::InvalidArgument)?;

        let reserved = self.compute_reserved_for_new_output(width, height)?;
        let new_id = self.next_logical_output_id;
        let scene_out = OutputKey::new(u64::from(new_id));

        // Pre-validate Indicator before mutating ViewTree so both pure cores stay atomic.
        if let Some(res) = reserved {
            let ind_out = kosmo_indicator::OutputKey::new(u64::from(new_id));
            let rect = ReservedRect::new(res.x, res.y, res.width, res.height);
            match self
                .indicator
                .step(kosmo_indicator::Input::OutputReservedConfigured {
                    output: ind_out,
                    rect,
                }) {
                kosmo_indicator::Outcome::Accepted(_) => {}
                kosmo_indicator::Outcome::Rejected(kosmo_indicator::Rejection::OutputsFull) => {
                    return Err(CallError::QuotaExceeded);
                }
                kosmo_indicator::Outcome::Rejected(_) => {
                    return Err(CallError::InvalidArgument);
                }
            }
        }

        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        match self.scene.step(kosmo_scene::Input::AddOutput {
            output: scene_out,
            size: Size::new(width, height),
            reserved,
        }) {
            kosmo_scene::Outcome::Accepted => {}
            kosmo_scene::Outcome::Rejected(rej) => {
                if reserved.is_some() {
                    let _ = self.indicator.step(kosmo_indicator::Input::OutputRemoved {
                        output: kosmo_indicator::OutputKey::new(u64::from(new_id)),
                    });
                }
                return Err(match rej {
                    kosmo_scene::Rejection::OutputsFull => CallError::QuotaExceeded,
                    _ => CallError::InvalidArgument,
                });
            }
        }

        self.next_logical_output_id = self.next_logical_output_id.saturating_add(1);
        let meta = LogicalOutputMeta {
            output_id: new_id,
            x,
            y,
            logical_width: width,
            logical_height: height,
            transform,
            scale_num,
            scale_den,
            refresh_millihz,
            reserved_height: reserved.map_or(0, |r| r.height),
            is_virtual,
        };
        self.logical_outputs.insert(new_id, meta);
        self.scene_dirty_outputs.insert(scene_out);
        if reserved.is_some() {
            self.indicator_dirty_outputs.insert(scene_out);
        }

        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::OutputConfigured {
                output: PolicyOutputId(new_id),
                width,
                height,
            },
            &mut decisions,
        );
        self.apply_policy_decisions(&decisions);

        if is_virtual {
            self.pending_output_changes
                .push_back(PendingOutputChange::Added(meta));
        }
        self.broadcast_output_added(meta);
        Ok(meta)
    }

    fn commit_remove_logical_output(&mut self, output_id: u32, queue_for_loop: bool) -> bool {
        if self.logical_outputs.len() <= 1 || !self.logical_outputs.contains_key(&output_id) {
            return false;
        }
        let Some(meta) = self.logical_outputs.get(&output_id).copied() else {
            return false;
        };
        let scene_out = OutputKey::new(u64::from(output_id));
        let before_sizes = self.snapshot_placed_view_sizes();

        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-scene::step");
        if self.scene.step(kosmo_scene::Input::RemoveOutput {
            output: scene_out,
            migrate_to: None,
        }) != kosmo_scene::Outcome::Accepted
        {
            return false;
        }

        if meta.reserved_height > 0 {
            let _ = self.indicator.step(kosmo_indicator::Input::OutputRemoved {
                output: kosmo_indicator::OutputKey::new(u64::from(output_id)),
            });
        }

        self.logical_outputs.remove(&output_id);
        self.scene_dirty_outputs.remove(&scene_out);
        self.indicator_dirty_outputs.remove(&scene_out);

        // Mark lowest surviving output dirty for the migrated views.
        if let Some(&dest_id) = self.logical_outputs.keys().next() {
            self.scene_dirty_outputs
                .insert(OutputKey::new(u64::from(dest_id)));
        }

        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::OutputRemoved {
                output: PolicyOutputId(output_id),
            },
            &mut decisions,
        );
        self.apply_policy_decisions(&decisions);
        self.emit_migrated_configures(&before_sizes);

        if queue_for_loop {
            self.pending_output_changes
                .push_back(PendingOutputChange::Removed { output_id });
        }
        self.broadcast_output_removed(output_id);
        true
    }

    fn snapshot_placed_view_sizes(&self) -> BTreeMap<u64, (u32, u32)> {
        let mut out = BTreeMap::new();
        for &view_key in self.view_to_session.keys() {
            if let Some(info) = self.scene.view(kosmo_scene::ViewKey::new(view_key))
                && let Some(placement) = info.placement
            {
                out.insert(view_key, (placement.rect.width, placement.rect.height));
            }
        }
        out
    }

    fn emit_migrated_configures(&mut self, before_sizes: &BTreeMap<u64, (u32, u32)>) {
        let mut changed = Vec::new();
        for (&view_key, &(old_w, old_h)) in before_sizes {
            if let Some(info) = self.scene.view(kosmo_scene::ViewKey::new(view_key))
                && let Some(placement) = info.placement
                && (placement.rect.width != old_w || placement.rect.height != old_h)
            {
                changed.push((view_key, placement.rect.width, placement.rect.height));
            }
        }
        for (view_key, new_w, new_h) in changed {
            let Some(&(owner_sess, view_obj, _)) = self.view_to_session.get(&view_key) else {
                continue;
            };
            let Some(rec) = self
                .sessions
                .get(&owner_sess)
                .filter(|s| !s.closed)
                .and_then(|s| s.views.get(&view_obj).copied())
            else {
                continue;
            };
            if rec.is_popup() || rec.dismissed {
                continue;
            }
            if let Ok(copy) = if rec.uses_transparent_copy() {
                kosmo_compositor::FrameBuffer::new_transparent(new_w, new_h)
            } else {
                kosmo_compositor::FrameBuffer::new_opaque_black(new_w, new_h)
            } {
                self.copies.insert(ViewId::new(view_key), copy);
            }
            if let Some(sess) = self.sessions.get_mut(&owner_sess) {
                if let Some(v_mut) = sess.views.get_mut(&view_obj) {
                    v_mut.width = new_w;
                    v_mut.height = new_h;
                }
                if rec.is_shell() {
                    sess.enqueue_reserved(
                        view_obj,
                        Event::Shell(ShellEvent::Configure {
                            width: new_w,
                            height: new_h,
                        }),
                        None,
                    );
                } else {
                    let ev = if rec.version >= 2 {
                        let serial = sess.alloc_configure_serial(view_obj);
                        if let Some(v_mut) = sess.views.get_mut(&view_obj) {
                            v_mut.last_configure_serial = serial;
                        }
                        Event::AppViewConfigureV2 {
                            width: new_w,
                            height: new_h,
                            serial,
                        }
                    } else {
                        Event::AppViewConfigure {
                            width: new_w,
                            height: new_h,
                        }
                    };
                    let _ = sess.enqueue_ordinary(view_obj, ev, Some(view_obj));
                }
            }
        }
    }

    fn emit_output_added_to(
        &mut self,
        session: ServerSessionId,
        output_obj: ObjectId,
        meta: LogicalOutputMeta,
    ) {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return;
        };
        if sess.closed {
            return;
        }
        let _ = sess.enqueue_ordinary(
            output_obj,
            Event::OutputGeometry {
                output_id: meta.output_id,
                x: meta.x,
                y: meta.y,
                logical_width: meta.logical_width,
                logical_height: meta.logical_height,
                transform: meta.transform,
                scale_num: meta.scale_num,
                scale_den: meta.scale_den,
            },
            None,
        );
        let _ = sess.enqueue_ordinary(
            output_obj,
            Event::OutputModeChanged {
                output_id: meta.output_id,
                logical_width: meta.logical_width,
                logical_height: meta.logical_height,
                refresh_millihz: meta.refresh_millihz,
            },
            None,
        );
        let _ = sess.enqueue_ordinary(
            output_obj,
            Event::OutputDone {
                output_id: meta.output_id,
            },
            None,
        );
    }

    fn broadcast_output_added(&mut self, meta: LogicalOutputMeta) {
        let targets: Vec<(ServerSessionId, ObjectId)> = self
            .sessions
            .iter()
            .filter(|(_, s)| !s.closed)
            .flat_map(|(&sid, s)| s.outputs.iter().map(move |&obj| (sid, obj)))
            .collect();
        for (sid, obj) in targets {
            self.emit_output_added_to(sid, obj, meta);
        }
    }

    fn broadcast_output_removed(&mut self, output_id: u32) {
        let targets: Vec<(ServerSessionId, ObjectId)> = self
            .sessions
            .iter()
            .filter(|(_, s)| !s.closed)
            .flat_map(|(&sid, s)| s.outputs.iter().map(move |&obj| (sid, obj)))
            .collect();
        for (sid, obj) in targets {
            if let Some(sess) = self.sessions.get_mut(&sid)
                && !sess.closed
            {
                let _ = sess.enqueue_ordinary(obj, Event::OutputRemoved { output_id }, None);
                let _ = sess.enqueue_ordinary(obj, Event::OutputDone { output_id }, None);
            }
        }
    }

    fn handle_add_logical_output(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-server::add_logical_output");
        let Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before,
            x,
            y,
            width,
            height,
            transform,
            scale_num,
            scale_den,
        }) = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };

        // Let protocol negotiator handle non-shell privilege, v1 opcodes, bad target,
        // queued_before violation, or zero width/height/scale before checking quota.
        let valid_shell_v2 = self.sessions.get(&session).is_some_and(|s| {
            !s.closed
                && s.role.shell
                && s.shell_manager == Some(target)
                && s.shell_manager_version >= 2
                && s.queued_count == queued_before
                && attached_memory_objects == 0
        });
        if !valid_shell_v2 || width == 0 || height == 0 || scale_num == 0 || scale_den == 0 {
            let outcome = {
                let Some(sess) = self.sessions.get_mut(&session) else {
                    return ConformanceStep {
                        reply: None,
                        closed: true,
                    };
                };
                sess.negotiator.handle_request(
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                )
            };
            return self.finish_raw_outcome(session, outcome);
        }

        if self.logical_outputs.len() >= MAX_OUTPUTS {
            return self.reply_error(
                CallError::QuotaExceeded,
                u32::from(InterfaceId::Output.number()),
            );
        }
        // Pre-validate reserved strip and physical dimensions before mutating negotiator or cores.
        if self.compute_reserved_for_new_output(width, height).is_err() {
            return self.reply_error(CallError::InvalidArgument, 0);
        }
        let Ok(scale) = OutputScale::new(scale_num, scale_den) else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let Ok((phys_w, phys_h)) =
            physical_dimensions(width, height, to_compositor_transform(transform), scale)
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if phys_w
            .checked_mul(4)
            .and_then(|st| {
                BufferDesc::new(phys_w, phys_h, st, kosmo_types::PixelFormat::Rgba8Premul).ok()
            })
            .is_none()
            || width
                .checked_mul(4)
                .and_then(|st| {
                    BufferDesc::new(width, height, st, kosmo_types::PixelFormat::Rgba8Premul).ok()
                })
                .is_none()
        {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => match self.commit_new_logical_output(
                x,
                y,
                width,
                height,
                transform,
                scale_num,
                scale_den,
                DEFAULT_VIRTUAL_REFRESH_MILLIHZ,
                true,
            ) {
                Ok(meta) => {
                    let reply = Event::Reply {
                        status: ReplyStatus::Ok,
                        detail: meta.output_id,
                    };
                    ConformanceStep {
                        reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                        closed: false,
                    }
                }
                Err(CallError::QuotaExceeded) => self.reply_error(
                    CallError::QuotaExceeded,
                    u32::from(InterfaceId::Output.number()),
                ),
                Err(err) => self.reply_error(err, 0),
            },
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_remove_logical_output(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-server::remove_logical_output");
        let Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before,
            output_id,
        }) = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };

        let valid_shell_v2 = self.sessions.get(&session).is_some_and(|s| {
            !s.closed
                && s.role.shell
                && s.shell_manager == Some(target)
                && s.shell_manager_version >= 2
                && s.queued_count == queued_before
                && attached_memory_objects == 0
        });
        if !valid_shell_v2 || output_id == 0 {
            let outcome = {
                let Some(sess) = self.sessions.get_mut(&session) else {
                    return ConformanceStep {
                        reply: None,
                        closed: true,
                    };
                };
                sess.negotiator.handle_request(
                    target,
                    request,
                    attached_memory_objects,
                    attached_memory_bytes,
                )
            };
            return self.finish_raw_outcome(session, outcome);
        }

        let Some(meta) = self.logical_outputs.get(&output_id).copied() else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        if self.logical_outputs.len() <= 1 || !meta.is_virtual {
            return self.reply_error(CallError::InvalidArgument, 0);
        }

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                if self.commit_remove_logical_output(output_id, true) {
                    let reply = Event::Reply {
                        status: ReplyStatus::Ok,
                        detail: 0,
                    };
                    ConformanceStep {
                        reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                        closed: false,
                    }
                } else {
                    self.reply_error(CallError::InvalidArgument, 0)
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn handle_request_stop(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::Shell(ShellRequest::RequestStop {
            session_id, scope, ..
        }) = request
        else {
            return self.reply_error(CallError::InvalidArgument, 0);
        };
        let target_sess_id = if session_id == 0 {
            let Some(fg) = self.focus.foreground() else {
                return self.reply_error(CallError::InvalidArgument, 0);
            };
            ServerSessionId(fg.get())
        } else {
            ServerSessionId(session_id)
        };
        let target_peer = {
            let Some(target_sess) = self.sessions.get(&target_sess_id) else {
                return self.reply_error(CallError::InvalidArgument, 0);
            };
            if target_sess.closed {
                return self.reply_error(CallError::InvalidArgument, 0);
            }
            if target_sess_id == session
                || (target_sess.role.shell && !target_sess.role.application)
            {
                return self.reply_error(
                    CallError::PermissionDenied,
                    u32::from(InterfaceId::ShellManager.number()),
                );
            }
            target_sess.peer
        };

        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            )
        };
        match outcome {
            DispatchOutcome::Reply {
                event:
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    },
                ..
            } => {
                let stop_scope = match scope {
                    ShellStopScope::FocusedJobs => StopScope::FocusedJobs,
                };
                self.pending_shell_stops.push_back(StopRequest {
                    peer: target_peer,
                    scope: stop_scope,
                });
                let reply = Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                };
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                    closed: false,
                }
            }
            other => self.finish_raw_outcome(session, other),
        }
    }

    fn commit_standard_request(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
        count_as_queued: bool,
    ) -> ConformanceStep {
        let outcome = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return ConformanceStep {
                    reply: None,
                    closed: true,
                };
            };
            let out = sess.negotiator.handle_request(
                target,
                request,
                attached_memory_objects,
                attached_memory_bytes,
            );
            if count_as_queued {
                sess.queued_count = sess.queued_count.saturating_add(1);
            }
            out
        };

        match outcome {
            DispatchOutcome::Welcome(event) => ConformanceStep {
                reply: Some(encode_event_frame(ObjectId::SESSION, &event)),
                closed: false,
            },
            DispatchOutcome::Reply {
                event,
                close_connection,
            } => {
                let ok = matches!(
                    event,
                    Event::Reply {
                        status: ReplyStatus::Ok,
                        ..
                    }
                );
                if ok {
                    self.apply_accepted_standard_call(session, target, request);
                }
                if close_connection {
                    self.close_session_internal(session, false);
                }
                ConformanceStep {
                    reply: Some(encode_event_frame(ObjectId::SESSION, &event)),
                    closed: close_connection,
                }
            }
            DispatchOutcome::Accepted => {
                let closed = self.apply_accepted_queued(session, target, request);
                ConformanceStep {
                    reply: None,
                    closed,
                }
            }
            DispatchOutcome::Violation(event) => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.enqueue_reserved(ObjectId::SESSION, event, None);
                }
                self.close_session_internal(session, false);
                ConformanceStep {
                    reply: None,
                    closed: true,
                }
            }
        }
    }

    fn apply_accepted_standard_call(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
    ) {
        match request {
            Request::Bind {
                interface, new_id, ..
            } if interface == InterfaceId::Seat.number() => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.seat = Some(new_id);
                }
            }
            Request::Bind {
                interface, new_id, ..
            } if interface == InterfaceId::Output.number() => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.outputs.insert(new_id);
                }
                let snapshot: Vec<LogicalOutputMeta> =
                    self.logical_outputs.values().copied().collect();
                for meta in snapshot {
                    self.emit_output_added_to(session, new_id, meta);
                }
            }
            Request::Bind {
                interface, new_id, ..
            } if interface == InterfaceId::Clipboard.number() => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.clipboard_obj = Some(new_id);
                }
                if self.focused_session_id() == Some(session)
                    && (self.clipboard.has_snapshot() || self.clipboard.version().get() > 0)
                {
                    self.emit_focused_clipboard_offer();
                }
            }
            Request::Bind {
                interface, new_id, ..
            } if interface == InterfaceId::FrameCredit.number() => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.frame_credits.insert(
                        new_id,
                        FrameCreditEntry {
                            surface: None,
                            last_time: 0,
                        },
                    );
                }
            }
            Request::SurfaceRequestFrame { new_id, .. } => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.frame_credits.insert(
                        new_id,
                        FrameCreditEntry {
                            surface: Some(target),
                            last_time: 0,
                        },
                    );
                }
            }
            Request::SurfaceRequestFeedback {
                new_id, commit_seq, ..
            } => {
                let late_event = self.sessions.get_mut(&session).and_then(|sess| {
                    sess.feedbacks.insert(
                        new_id,
                        FeedbackEntry {
                            surface: target,
                            commit_seq,
                            status: FeedbackStatus::Pending,
                        },
                    );
                    if let Some((time, trace)) = sess.take_recent_presented(target, commit_seq) {
                        Some(Event::PresentationPresented {
                            commit_seq,
                            time: time.as_nanos(),
                            trace,
                        })
                    } else {
                        sess.take_recent_discarded(target, commit_seq)
                            .map(|trace| Event::PresentationDiscarded { commit_seq, trace })
                    }
                });
                if let Some(event) = late_event {
                    self.replay_late_feedback(session, new_id, event);
                }
            }
            Request::Bind {
                interface,
                version,
                new_id,
                ..
            } if interface == InterfaceId::ShellManager.number() => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.shell_manager = Some(new_id);
                    sess.shell_manager_version = version;
                    sess.shell_events_overflowed = false;
                }
                let snapshot: Vec<(u64, u64, ShellViewRole)> = self
                    .view_to_session
                    .iter()
                    .map(|(&view_key, &(owner_sess, view_obj, _))| {
                        let is_shell = self
                            .sessions
                            .get(&owner_sess)
                            .and_then(|s| s.views.get(&view_obj))
                            .is_some_and(|rec| rec.is_shell_owned);
                        let role = if is_shell {
                            ShellViewRole::Shell
                        } else {
                            ShellViewRole::Application
                        };
                        (view_key, owner_sess.0, role)
                    })
                    .collect();
                for (view_id, session_id, role) in snapshot {
                    self.emit_shell_manager_event(ShellEvent::ViewAppeared {
                        view_id,
                        session_id,
                        role,
                    });
                }
                if let Some(holder) = self.focus.holder()
                    && let Some(&(holder_sess, _, _)) = self.view_to_session.get(&holder.get())
                {
                    self.emit_shell_manager_event(ShellEvent::ActiveViewChanged {
                        view_id: holder.get(),
                        session_id: holder_sess.0,
                        focus_gen: self.focus.generation().get(),
                    });
                }
            }
            Request::SeatGetKeyboard { new_id, .. } => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.keyboard = Some(new_id);
                }
                if let Some(holder) = self.focus.holder()
                    && let Some(&(holder_sess, _, surf_obj)) =
                        self.view_to_session.get(&holder.get())
                    && holder_sess == session
                    && let Some(sess) = self.sessions.get_mut(&session)
                {
                    let stamp = self.focus.stamp();
                    let _ = sess.enqueue_ordinary(
                        new_id,
                        Event::KeyboardEnter {
                            surface: surf_obj,
                            epoch: stamp.epoch,
                            focus_gen: stamp.generation,
                        },
                        None,
                    );
                }
            }
            _ => {}
        }
    }

    fn apply_accepted_queued(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
    ) -> bool {
        match request {
            Request::BufferDestroy => {
                let buf_key = self
                    .sessions
                    .get_mut(&session)
                    .and_then(|s| s.buffers.remove(&target));
                if let Some(bk) = buf_key {
                    self.buffer_to_session.remove(&bk.get());
                    self.dropped_buffer_keys.push(bk);
                    let _ = self.surfaces.step(kosmo_surface::Input::DestroyBuffer {
                        session: kosmo_surface::SessionKey::new(session.0),
                        buffer: bk,
                    });
                }
            }
            Request::SurfaceCommit {
                seq,
                buffer,
                damage,
            }
            | Request::SurfaceCommitV2 {
                seq,
                buffer,
                damage,
                trace: _,
            } => {
                let trace = match request {
                    Request::SurfaceCommitV2 { trace, .. } => trace,
                    _ => 0,
                };
                let (surf_key, buf_key) = {
                    let Some(sess) = self.sessions.get(&session) else {
                        return true;
                    };
                    let (Some(&sk), Some(&bk)) =
                        (sess.surfaces.get(&target), sess.buffers.get(&buffer))
                    else {
                        return self
                            .emit_violation(
                                session,
                                ViolationReason::StateViolation,
                                request.opcode(),
                                target.get(),
                            )
                            .closed;
                    };
                    (sk, bk)
                };
                // Validate surface role, commit sequence, and buffer state BEFORE applying
                // zero-credit backpressure so malformed or invalid-state commits still report
                // protocol violations rather than being silently discarded.
                let Some(surf_info) = self.surfaces.surface(surf_key) else {
                    return self
                        .emit_violation(
                            session,
                            ViolationReason::StateViolation,
                            request.opcode(),
                            target.get(),
                        )
                        .closed;
                };
                if !matches!(
                    surf_info.role,
                    kosmo_surface::SurfaceRoleKind::AppView { .. }
                ) || seq <= surf_info.last_seq
                {
                    return self
                        .emit_violation(
                            session,
                            ViolationReason::StateViolation,
                            request.opcode(),
                            target.get(),
                        )
                        .closed;
                }
                let Some(buf_info) = self.surfaces.buffer(buf_key) else {
                    return self
                        .emit_violation(
                            session,
                            ViolationReason::StateViolation,
                            request.opcode(),
                            target.get(),
                        )
                        .closed;
                };
                if buf_info.status != kosmo_surface::BufferStatus::Writable {
                    return self
                        .emit_violation(
                            session,
                            ViolationReason::StateViolation,
                            request.opcode(),
                            target.get(),
                        )
                        .closed;
                }
                let clipped = damage.to_damage(buf_info.desc);
                let (is_urgent_input, credit_rejected) = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return true;
                    };
                    let valid_input_trace = sess.consume_routed_input_trace(trace);
                    let rejected =
                        if sess.surface_has_live_frame_credit(target) && !valid_input_trace {
                            !sess.try_consume_frame_credit(target)
                        } else {
                            false
                        };
                    (valid_input_trace, rejected)
                };
                if credit_rejected {
                    if let Some(sess) = self.sessions.get_mut(&session) {
                        sess.rejected_zero_credit_commits =
                            sess.rejected_zero_credit_commits.saturating_add(1);
                        sess.enqueue_reserved(
                            buffer,
                            Event::BufferReleased { commit_seq: seq },
                            Some(buffer),
                        );
                    }
                    let now = self.trace_now;
                    self.resolve_commit_discarded(session, target, seq, trace, now, 0, None);
                    return false;
                }
                #[cfg(feature = "call-probes")]
                crate::probe!("kosmo-surface::step");
                let out = self.surfaces.step(kosmo_surface::Input::Commit {
                    session: kosmo_surface::SessionKey::new(session.0),
                    surface: surf_key,
                    seq,
                    buffer: buf_key,
                    damage: clipped,
                });
                match out {
                    kosmo_surface::Outcome::Accepted(outputs) => {
                        let superseded = if let Some(sess) = self.sessions.get_mut(&session) {
                            let prev = sess.surface_pending_damage.remove(&target);
                            let merged = match prev {
                                Some(old) => merge_damage_list(buf_info.desc, &old, &damage),
                                None => damage_to_list(&clipped),
                            };
                            sess.surface_pending_damage.insert(target, merged);
                            sess.surface_pending_commit.insert(
                                target,
                                PendingCommitMeta {
                                    seq,
                                    trace,
                                    urgent: is_urgent_input,
                                },
                            )
                        } else {
                            None
                        };
                        if is_urgent_input {
                            self.urgent_commit_surfaces.push((session, target));
                        }
                        if let Some(old_meta) = superseded {
                            let now = self.trace_now;
                            self.resolve_commit_discarded(
                                session,
                                target,
                                old_meta.seq,
                                old_meta.trace,
                                now,
                                0,
                                None,
                            );
                        }
                        self.dispatch_surface_outputs(outputs);
                    }
                    kosmo_surface::Outcome::Rejected(_) => {
                        return self
                            .emit_violation(
                                session,
                                ViolationReason::StateViolation,
                                request.opcode(),
                                target.get(),
                            )
                            .closed;
                    }
                }
            }
            Request::SurfaceDestroy => {
                let (surf_key, view_obj, view_record, pending_meta) = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return true;
                    };
                    let sk = sess.surfaces.remove(&target);
                    sess.surface_pending_damage.remove(&target);
                    let pm = sess.surface_pending_commit.remove(&target);
                    sess.frame_credits
                        .retain(|_, fc| fc.surface != Some(target));
                    sess.surface_credits.remove(&target);
                    let vo = sess.surface_views.remove(&target);
                    if let Some(v) = vo {
                        sess.pending_configure_serials.remove(&v);
                    }
                    let vr = vo.and_then(|v| sess.views.remove(&v));
                    (sk, vo, vr, pm)
                };
                if let Some(meta) = pending_meta {
                    let now = self.trace_now;
                    self.resolve_commit_discarded(
                        session, target, meta.seq, meta.trace, now, 0, None,
                    );
                }
                self.destroyed_surfaces.push((session, target));
                if let Some(sk) = surf_key {
                    self.surface_to_session.remove(&sk.get());
                    self.capture.on_surface_destroyed(sk.get());
                    let out = self.surfaces.step(kosmo_surface::Input::DestroySurface {
                        session: kosmo_surface::SessionKey::new(session.0),
                        surface: sk,
                    });
                    if let kosmo_surface::Outcome::Accepted(outputs) = out {
                        self.dispatch_surface_outputs(outputs);
                    }
                }
                if let (Some(_), Some(vr)) = (view_obj, view_record)
                    && !vr.dismissed
                {
                    self.teardown_view(session, vr);
                }
            }
            Request::AppViewDestroy
            | Request::PopupDestroy
            | Request::Shell(ShellRequest::DestroySurface) => {
                let view_record = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return true;
                    };
                    sess.pending_configure_serials.remove(&target);
                    let vr = sess.views.remove(&target);
                    if let Some(rec) = vr {
                        sess.surface_views.remove(&rec.surface_obj);
                        sess.surface_pending_damage.remove(&rec.surface_obj);
                    }
                    vr
                };
                if let Some(vr) = view_record {
                    let out = self.surfaces.step(kosmo_surface::Input::DetachAppView {
                        session: kosmo_surface::SessionKey::new(session.0),
                        surface: vr.surface_key,
                    });
                    if let kosmo_surface::Outcome::Accepted(outputs) = out {
                        self.dispatch_surface_outputs(outputs);
                    }
                    if !vr.dismissed {
                        self.teardown_view(session, vr);
                    }
                }
            }
            Request::AppViewAckConfigure { serial } => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    let _ = sess.ack_configure_serial(target, serial);
                }
            }
            Request::Shell(ShellRequest::DestroyManager) => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.shell_manager = None;
                    sess.shell_manager_version = 0;
                }
            }
            Request::SeatDestroy => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.seat = None;
                    sess.keyboard = None;
                }
            }
            Request::KeyboardDestroy => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.keyboard = None;
                }
            }
            Request::OutputDestroy => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.outputs.remove(&target);
                }
            }
            Request::ClipboardDestroy => {
                let mut dropped_gens = Vec::new();
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.clipboard_obj = None;
                    let mut idx = 0;
                    while idx < sess.events.len() {
                        if sess.events.get(idx).is_some_and(|ev| {
                            ev.object == target && ev.clipboard_delivery.is_some()
                        }) {
                            if let Some(removed) = sess.events.remove(idx)
                                && let Some((gen_id, _)) = removed.clipboard_delivery
                            {
                                dropped_gens.push(gen_id);
                            }
                        } else {
                            idx = idx.saturating_add(1);
                        }
                    }
                }
                for gen_id in dropped_gens {
                    if gen_id == self.clipboard_generation {
                        self.complete_clipboard_read(session);
                    }
                }
            }
            Request::FrameCreditDestroy => {
                if let Some(sess) = self.sessions.get_mut(&session)
                    && let Some(removed) = sess.frame_credits.remove(&target)
                {
                    match removed.surface {
                        Some(surf) => {
                            if !sess
                                .frame_credits
                                .values()
                                .any(|fc| fc.surface == Some(surf))
                            {
                                sess.surface_credits.remove(&surf);
                            }
                        }
                        None => {
                            if !sess.frame_credits.values().any(|fc| fc.surface.is_none()) {
                                sess.session_credits = 0;
                            }
                        }
                    }
                }
            }
            Request::PresentationFeedbackDestroy => {
                if let Some(sess) = self.sessions.get_mut(&session) {
                    sess.feedbacks.remove(&target);
                }
            }
            _ => {}
        }
        false
    }

    fn collect_descendant_popups(
        &self,
        session: ServerSessionId,
        root_view_key: u64,
    ) -> Vec<(ObjectId, u64)> {
        let Some(sess) = self.sessions.get(&session) else {
            return Vec::new();
        };
        let mut by_key: BTreeMap<u64, (ObjectId, Option<u64>)> = BTreeMap::new();
        for (&obj, rec) in &sess.views {
            if !rec.dismissed {
                by_key.insert(rec.view_key, (obj, rec.popup_parent()));
            }
        }
        let mut descendants: Vec<(usize, ObjectId, u64)> = Vec::new();
        for (&vk, &(obj, parent_opt)) in &by_key {
            let Some(mut cur) = parent_opt else {
                continue;
            };
            let mut depth = 1_usize;
            for _ in 0..=kosmo_wm::MAX_POPUP_DEPTH {
                if cur == root_view_key {
                    descendants.push((depth, obj, vk));
                    break;
                }
                if let Some(&(_, Some(next))) = by_key.get(&cur) {
                    cur = next;
                    depth = depth.saturating_add(1);
                } else {
                    break;
                }
            }
        }
        // Deepest-first, then newest-first.
        descendants.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.cmp(&a.2)));
        descendants
            .into_iter()
            .map(|(_, obj, vk)| (obj, vk))
            .collect()
    }

    fn dismiss_descendant_popups(
        &mut self,
        session: ServerSessionId,
        root_view_key: u64,
    ) -> Vec<u64> {
        let victims = self.collect_descendant_popups(session, root_view_key);
        let mut dismissed_keys = Vec::with_capacity(victims.len());
        for (obj, vk) in victims {
            if let Some(sess) = self.sessions.get_mut(&session) {
                if let Some(rec) = sess.views.get_mut(&obj) {
                    rec.dismissed = true;
                }
                if !sess.closed {
                    let _ = sess.enqueue_ordinary(obj, Event::PopupDismissed, None);
                }
            }
            self.copies.remove(ViewId::new(vk));
            self.view_to_session.remove(&vk);
            self.activation.on_view_destroyed(vk);
            let scene_view = kosmo_scene::ViewKey::new(vk);
            if let Some(placement) = self.scene.view(scene_view).and_then(|v| v.placement) {
                self.scene_dirty_outputs.insert(placement.output);
            }
            let _ = self
                .scene
                .step(kosmo_scene::Input::Destroy { view: scene_view });
            let focus_view = kosmo_focus::ViewKey::new(vk);
            let prev_holder = self.focus.holder();
            if let kosmo_focus::Outcome::Accepted(outputs) = self
                .focus
                .step(kosmo_focus::Input::DestroyView { view: focus_view })
            {
                self.dispatch_focus_outputs(&outputs);
            }
            self.emit_shell_manager_event(ShellEvent::ViewDisappeared {
                view_id: vk,
                session_id: session.0,
            });
            self.maybe_emit_active_view_changed(prev_holder);
            dismissed_keys.push(vk);
        }
        dismissed_keys
    }

    fn dismiss_popup_view(&mut self, view_key: u64) -> bool {
        let Some(&(owner_sess, view_obj, _)) = self.view_to_session.get(&view_key) else {
            return self.cascade_dismissed_popups.remove(&view_key);
        };
        let is_live_popup = self
            .sessions
            .get(&owner_sess)
            .and_then(|s| s.views.get(&view_obj))
            .is_some_and(|rec| rec.is_popup() && !rec.dismissed);
        if !is_live_popup {
            return false;
        }
        // Cascade-dismiss any nested child popups first.
        let _ = self.dismiss_descendant_popups(owner_sess, view_key);
        if let Some(sess) = self.sessions.get_mut(&owner_sess) {
            if let Some(rec) = sess.views.get_mut(&view_obj) {
                rec.dismissed = true;
            }
            if !sess.closed {
                let _ = sess.enqueue_ordinary(view_obj, Event::PopupDismissed, None);
            }
        }
        self.copies.remove(ViewId::new(view_key));
        self.view_to_session.remove(&view_key);
        self.activation.on_view_destroyed(view_key);
        let scene_view = kosmo_scene::ViewKey::new(view_key);
        if let Some(placement) = self.scene.view(scene_view).and_then(|v| v.placement) {
            self.scene_dirty_outputs.insert(placement.output);
        }
        let _ = self
            .scene
            .step(kosmo_scene::Input::Destroy { view: scene_view });
        let focus_view = kosmo_focus::ViewKey::new(view_key);
        let prev_holder = self.focus.holder();
        if let kosmo_focus::Outcome::Accepted(outputs) = self
            .focus
            .step(kosmo_focus::Input::DestroyView { view: focus_view })
        {
            self.dispatch_focus_outputs(&outputs);
        }
        self.emit_shell_manager_event(ShellEvent::ViewDisappeared {
            view_id: view_key,
            session_id: owner_sess.0,
        });
        self.maybe_emit_active_view_changed(prev_holder);
        true
    }

    fn teardown_view(&mut self, session: ServerSessionId, destroyed: ViewRecord) {
        let view_key = destroyed.view_key;
        // Verify session ownership before mutating cores or forwarding ViewDestroyed to WindowPolicy.
        let Some(&(owner, _, _)) = self.view_to_session.get(&view_key) else {
            return;
        };
        if owner != session {
            return;
        }
        let was_shell_view = destroyed.is_shell_owned;
        let reparent_to = match destroyed.kind {
            ServerViewKind::Dialog {
                parent_view_key, ..
            } => parent_view_key,
            _ => None,
        };
        if let Some(sess) = self.sessions.get_mut(&session) {
            for rec in sess.views.values_mut() {
                if let ServerViewKind::Dialog {
                    parent_view_key, ..
                } = &mut rec.kind
                    && *parent_view_key == Some(view_key)
                {
                    *parent_view_key = reparent_to;
                }
            }
            let dialog_parents: Vec<(u64, Option<u64>)> = sess
                .views
                .values()
                .filter_map(|r| match r.kind {
                    ServerViewKind::Dialog {
                        parent_view_key, ..
                    } => Some((r.view_key, parent_view_key)),
                    _ => None,
                })
                .collect();
            let len = dialog_parents.len();
            for rec in sess.views.values_mut() {
                if let ServerViewKind::Dialog {
                    root_task_view_key, ..
                } = &mut rec.kind
                {
                    let mut cur = rec.view_key;
                    for _ in 0..=len {
                        if let Some(&(_, Some(p))) =
                            dialog_parents.iter().find(|&&(vk, _)| vk == cur)
                        {
                            cur = p;
                            continue;
                        }
                        break;
                    }
                    *root_task_view_key = cur;
                }
            }
        }
        if self.pre_shell_focus == Some(view_key) {
            self.pre_shell_focus = None;
        }
        let prev_holder = self.focus.holder();
        let cascade_victims = self.dismiss_descendant_popups(session, view_key);
        let focus_was_descendant = prev_holder.is_some_and(|h| cascade_victims.contains(&h.get()));
        self.copies.remove(ViewId::new(view_key));
        self.activation.on_view_destroyed(view_key);
        let scene_view = kosmo_scene::ViewKey::new(view_key);
        if let Some(placement) = self.scene.view(scene_view).and_then(|v| v.placement) {
            self.scene_dirty_outputs.insert(placement.output);
        }
        let _ = self
            .scene
            .step(kosmo_scene::Input::Destroy { view: scene_view });
        let focus_view = kosmo_focus::ViewKey::new(view_key);
        let holder_before_self = self.focus.holder();
        let was_holder = holder_before_self == Some(focus_view) || focus_was_descendant;
        if let kosmo_focus::Outcome::Accepted(outputs) = self
            .focus
            .step(kosmo_focus::Input::DestroyView { view: focus_view })
        {
            self.dispatch_focus_outputs(&outputs);
        }
        self.view_to_session.remove(&view_key);
        self.emit_shell_manager_event(ShellEvent::ViewDisappeared {
            view_id: view_key,
            session_id: session.0,
        });
        self.maybe_emit_active_view_changed(holder_before_self);
        self.cascade_dismissed_popups.extend(cascade_victims);
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::ViewDestroyed {
                session: PolicySessionId(session.0),
                view: PolicyViewId(view_key),
            },
            &mut decisions,
        );
        if was_holder {
            self.policy.handle(
                PolicyEvent::FocusHolderLost {
                    previous: PolicyViewId(view_key),
                },
                &mut decisions,
            );
        }
        let policy_set_focus = decisions
            .iter()
            .any(|d| matches!(d, PolicyDecision::SetFocus { .. }));
        self.apply_policy_decisions(&decisions);
        // Preserve an explicit policy `SetFocus { view: None }` when no fallback
        // view should be restored after a focused shell view is destroyed.
        if was_holder && was_shell_view && !policy_set_focus {
            self.restore_fallback_focus_after_shell(view_key);
        }
        self.cascade_dismissed_popups.clear();
    }

    fn dispatch_surface_outputs(&mut self, outputs: Vec<kosmo_surface::Output>) {
        for out in outputs {
            match out {
                kosmo_surface::Output::Released {
                    session,
                    buffer,
                    seq,
                } => {
                    let sess_id = ServerSessionId(session.get());
                    if let Some(&(_, buf_obj)) = self.buffer_to_session.get(&buffer.get())
                        && let Some(sess) = self.sessions.get_mut(&sess_id)
                        && !sess.closed
                    {
                        sess.enqueue_reserved(
                            buf_obj,
                            Event::BufferReleased { commit_seq: seq },
                            Some(buf_obj),
                        );
                    }
                }
                kosmo_surface::Output::BufferFault {
                    session,
                    buffer,
                    code: _,
                } => {
                    let sess_id = ServerSessionId(session.get());
                    if let Some(&(_, buf_obj)) = self.buffer_to_session.get(&buffer.get()) {
                        let viol = self
                            .sessions
                            .get_mut(&sess_id)
                            .map(|s| s.negotiator.report_buffer_fault(buf_obj));
                        if let (Some(viol), Some(sess)) = (viol, self.sessions.get_mut(&sess_id)) {
                            sess.enqueue_reserved(ObjectId::SESSION, viol, None);
                        }
                        self.close_session_internal(sess_id, false);
                    }
                }
                kosmo_surface::Output::CopyTask { .. }
                | kosmo_surface::Output::CopyCompleted { .. } => {}
            }
        }
    }

    fn enqueue_focus_keyboard_event_with_version(
        &mut self,
        view: kosmo_focus::ViewKey,
        make_event: impl FnOnce(ObjectId, u32) -> Event,
    ) -> Option<(ServerSessionId, ObjectId)> {
        if let Some(&(sess_id, _, surf_obj)) = self.view_to_session.get(&view.get())
            && let Some(sess) = self.sessions.get_mut(&sess_id)
            && !sess.closed
            && sess.surfaces.contains_key(&surf_obj)
            && let Some(kb) = sess.keyboard
        {
            let version = sess
                .negotiator
                .object_table()
                .get(kb)
                .map_or(1, |(_, ver)| ver);
            let event = make_event(surf_obj, version);
            let _ = sess.enqueue_ordinary(kb, event, None);
            return Some((sess_id, surf_obj));
        }
        None
    }

    fn dispatch_focus_outputs(&mut self, outputs: &[kosmo_focus::Output]) {
        self.dispatch_focus_outputs_traced(outputs, 0, self.trace_now, 0);
    }

    fn dispatch_focus_outputs_traced(
        &mut self,
        outputs: &[kosmo_focus::Output],
        trace: u64,
        now: MonoTime,
        input_device_idx: usize,
    ) {
        for out in outputs {
            match *out {
                kosmo_focus::Output::SyntheticRelease { view, stamp, usage } => {
                    let details = self.pressed_key_details.remove(&usage);
                    let mut event = details.unwrap_or(KeyEvent {
                        usage,
                        meaning: KeyMeaning::Char('\0'),
                        mods: ModSet::EMPTY,
                        action: KeyAction::Release,
                        time: MonoTime::ZERO,
                        synthetic: true,
                    });
                    event.usage = usage;
                    event.action = KeyAction::Release;
                    event.synthetic = true;
                    let _ =
                        self.enqueue_focus_keyboard_event_with_version(view, |surface, version| {
                            if version >= 2 {
                                Event::KeyboardKeyV2 {
                                    surface,
                                    epoch: stamp.epoch,
                                    focus_gen: stamp.generation,
                                    event,
                                    trace: 0,
                                }
                            } else {
                                Event::KeyboardKey {
                                    surface,
                                    epoch: stamp.epoch,
                                    focus_gen: stamp.generation,
                                    event: degrade_key_event_for_version(event, version),
                                }
                            }
                        });
                }
                kosmo_focus::Output::Leave { view, stamp } => {
                    self.pressed_key_details.clear();
                    let _ = self.enqueue_focus_keyboard_event_with_version(view, |surface, _| {
                        Event::KeyboardLeave {
                            surface,
                            epoch: stamp.epoch,
                            focus_gen: stamp.generation,
                        }
                    });
                }
                kosmo_focus::Output::Enter { view, stamp } => {
                    let _ = self.enqueue_focus_keyboard_event_with_version(view, |surface, _| {
                        Event::KeyboardEnter {
                            surface,
                            epoch: stamp.epoch,
                            focus_gen: stamp.generation,
                        }
                    });
                    if (self.clipboard.has_snapshot() || self.clipboard.version().get() > 0)
                        && let Some(&(sess_id, _, _)) = self.view_to_session.get(&view.get())
                    {
                        self.emit_clipboard_offer_to_session(sess_id);
                    }
                }
                kosmo_focus::Output::Key { view, stamp, event } => {
                    let mut delivered_v2 = false;
                    if let Some((sess_id, surf_obj)) = self
                        .enqueue_focus_keyboard_event_with_version(view, |surface, version| {
                            if version >= 2 {
                                delivered_v2 = true;
                                Event::KeyboardKeyV2 {
                                    surface,
                                    epoch: stamp.epoch,
                                    focus_gen: stamp.generation,
                                    event,
                                    trace,
                                }
                            } else {
                                Event::KeyboardKey {
                                    surface,
                                    epoch: stamp.epoch,
                                    focus_gen: stamp.generation,
                                    event: degrade_key_event_for_version(event, version),
                                }
                            }
                        })
                    {
                        if delivered_v2
                            && trace != 0
                            && let Some(sess) = self.sessions.get_mut(&sess_id)
                        {
                            sess.record_routed_input_trace(trace);
                            sess.last_routed_input_serial = trace;
                        }
                        self.trace_ring.record(TraceRecord {
                            point: TracePointKind::InputRoute,
                            time: now,
                            driver_time: event.time,
                            trace,
                            session_id: sess_id.0,
                            surface_id: surf_obj.get(),
                            commit_seq: 0,
                            driver_id: input_device_idx as u64,
                            output_id: 0,
                            focus_gen: stamp.generation.get(),
                            outcome: TraceOutcome::Normal,
                        });
                    }
                }
                kosmo_focus::Output::Stop(_)
                | kosmo_focus::Output::NoForeground
                | kosmo_focus::Output::GlobalKey { .. }
                | kosmo_focus::Output::NotReserved => {}
            }
        }
    }

    fn apply_policy_decisions(&mut self, decisions: &[PolicyDecision]) {
        for decision in decisions {
            match *decision {
                PolicyDecision::Place {
                    view,
                    output,
                    layer,
                    rect,
                } => {
                    // For Dialog/Popup resizes, pre-validate against accounted copy bytes and
                    // allocate the new FrameBuffer BEFORE mutating ViewTree so quota/OOM errors
                    // never leave ViewTree and PrivateCopies out of sync.
                    let resized_copy = if let Some(&(owner_sess, view_obj, _)) =
                        self.view_to_session.get(&view.0)
                        && let Some(rec) = self
                            .sessions
                            .get(&owner_sess)
                            .and_then(|s| s.views.get(&view_obj))
                            .copied()
                        && (rec.is_dialog() || rec.is_popup())
                        && (rec.width != rect.width || rec.height != rect.height)
                    {
                        let Some(new_bytes) = u64::from(rect.width)
                            .checked_mul(u64::from(rect.height))
                            .and_then(|px| px.checked_mul(4))
                        else {
                            self.policy_rejections = self.policy_rejections.saturating_add(1);
                            continue;
                        };
                        if new_bytes > rec.accounted_copy_bytes {
                            self.policy_rejections = self.policy_rejections.saturating_add(1);
                            continue;
                        }
                        let Ok(copy) =
                            kosmo_compositor::FrameBuffer::new_transparent(rect.width, rect.height)
                        else {
                            self.policy_rejections = self.policy_rejections.saturating_add(1);
                            continue;
                        };
                        Some((owner_sess, view_obj, copy))
                    } else {
                        None
                    };

                    let scene_view = kosmo_scene::ViewKey::new(view.0);
                    let prev_output = self
                        .scene
                        .view(scene_view)
                        .and_then(|v| v.placement.map(|p| p.output));
                    let target_output = kosmo_scene::OutputKey::new(u64::from(output.0));
                    #[cfg(feature = "call-probes")]
                    crate::probe!("kosmo-scene::step");
                    let res = self.scene.step(kosmo_scene::Input::Place {
                        view: scene_view,
                        output: target_output,
                        layer: to_scene_layer(layer),
                        rect: to_scene_rect(rect),
                    });
                    if res != kosmo_scene::Outcome::Accepted {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                    } else {
                        if let Some(prev) = prev_output {
                            self.scene_dirty_outputs.insert(prev);
                        }
                        self.scene_dirty_outputs.insert(target_output);
                        if let Some((owner_sess, view_obj, copy)) = resized_copy {
                            self.copies.insert(ViewId::new(view.0), copy);
                            if let Some(sess) = self.sessions.get_mut(&owner_sess)
                                && let Some(rec) = sess.views.get_mut(&view_obj)
                            {
                                rec.width = rect.width;
                                rec.height = rect.height;
                            }
                        }
                    }
                }
                PolicyDecision::SetFocus { view } => {
                    if let Some(v) = view
                        && self.eligible_focus_view_info(v.0).is_none()
                    {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                        continue;
                    }
                    let fk = view.map(|v| kosmo_focus::ViewKey::new(v.0));
                    let prev_holder = self.focus.holder();
                    #[cfg(feature = "call-probes")]
                    crate::probe!("kosmo-focus::step");
                    match self
                        .focus
                        .step(kosmo_focus::Input::FocusDecision { view: fk })
                    {
                        kosmo_focus::Outcome::Accepted(outputs) => {
                            if view.is_none_or(|v| {
                                self.is_policy_shell_overlay_view(v.0)
                                    || self
                                        .eligible_focus_view_info(v.0)
                                        .is_some_and(|(_, is_sh)| !is_sh)
                            }) {
                                self.pre_shell_focus = None;
                            }
                            self.dispatch_focus_outputs(&outputs);
                            self.maybe_emit_active_view_changed(prev_holder);
                        }
                        kosmo_focus::Outcome::Rejected(_) | kosmo_focus::Outcome::Dropped(_) => {
                            self.policy_rejections = self.policy_rejections.saturating_add(1);
                        }
                    }
                }
                PolicyDecision::SetForeground { session } => {
                    if let Some(s) = session
                        && !self
                            .sessions
                            .get(&ServerSessionId(s.0))
                            .is_some_and(|st| !st.closed && st.role.application)
                    {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                        continue;
                    }
                    let fs = session.map(|s| kosmo_focus::SessionKey::new(s.0));
                    match self
                        .focus
                        .step(kosmo_focus::Input::ForegroundDecision { session: fs })
                    {
                        kosmo_focus::Outcome::Accepted(_) => {
                            self.sync_indicator_foreground();
                        }
                        kosmo_focus::Outcome::Rejected(_) | kosmo_focus::Outcome::Dropped(_) => {
                            self.policy_rejections = self.policy_rejections.saturating_add(1);
                        }
                    }
                }
                PolicyDecision::Raise { view } => {
                    let scene_view = kosmo_scene::ViewKey::new(view.0);
                    let Some(info) = self.scene.view(scene_view) else {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                        continue;
                    };
                    let Some(placement) = info.placement else {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                        continue;
                    };
                    let Some(current) =
                        self.scene.stacking_order(placement.output, placement.layer)
                    else {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                        continue;
                    };
                    let mut order: Vec<kosmo_scene::ViewKey> = current
                        .iter()
                        .copied()
                        .filter(|&v| v != scene_view)
                        .collect();
                    order.push(scene_view);
                    let res = self.scene.step(kosmo_scene::Input::StackingOrder {
                        output: placement.output,
                        layer: placement.layer,
                        order,
                    });
                    if res != kosmo_scene::Outcome::Accepted {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                    } else {
                        self.scene_dirty_outputs.insert(placement.output);
                    }
                }
                PolicyDecision::Dismiss { view } => {
                    if !self.dismiss_popup_view(view.0) {
                        self.policy_rejections = self.policy_rejections.saturating_add(1);
                    }
                }
                PolicyDecision::Navigate { action } => {
                    if self.navigation_actions.len() >= MAX_RETIRED_FEEDBACKS {
                        self.navigation_actions.pop_front();
                    }
                    self.navigation_actions.push_back(action);
                }
                PolicyDecision::Reject { .. } => {}
                _ => {
                    self.policy_rejections = self.policy_rejections.saturating_add(1);
                }
            }
        }
    }

    fn reply_error(&self, err: CallError, detail: u32) -> ConformanceStep {
        let reply = Event::Reply {
            status: ReplyStatus::Error(err),
            detail,
        };
        ConformanceStep {
            reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
            closed: false,
        }
    }

    fn emit_violation(
        &mut self,
        session: ServerSessionId,
        reason: ViolationReason,
        opcode: u16,
        object: u32,
    ) -> ConformanceStep {
        if let Some(sess) = self.sessions.get_mut(&session) {
            sess.enqueue_reserved(
                ObjectId::SESSION,
                Event::Violation {
                    reason,
                    opcode,
                    object,
                },
                None,
            );
        }
        self.close_session_internal(session, false);
        ConformanceStep {
            reply: None,
            closed: true,
        }
    }

    /// Pops the next outbound event frame for `session`, advancing the read cursor.
    pub fn pop_event(&mut self, session: ServerSessionId) -> Option<Vec<u8>> {
        let queued = {
            let sess = self.sessions.get_mut(&session)?;
            let queued = sess.events.pop_front()?;
            if matches!(queued.event, Event::Shell(_)) {
                sess.queued_shell_events = sess.queued_shell_events.saturating_sub(1);
            }
            if let Some(buf_id) = queued.release_buffer {
                let _ = sess.negotiator.release_buffer(buf_id);
                sess.pending_releases = sess.pending_releases.saturating_sub(1);
            }
            queued
        };
        let frame = encode_event_frame(queued.object, &queued.event);
        if let Some((gen_id, _)) = queued.clipboard_delivery
            && gen_id == self.clipboard_generation
        {
            self.complete_clipboard_read(session);
        }
        if queued.is_overflow {
            self.requeue_overflow_recovery(session);
        }

        Some(frame)
    }

    fn requeue_overflow_recovery(&mut self, session: ServerSessionId) {
        if let Some(sess) = self.sessions.get_mut(&session) {
            sess.in_overflow = false;
            let lost: Vec<ObjectId> = sess.overflow_lost_configures.iter().copied().collect();
            sess.overflow_lost_configures.clear();
            for view_id in &lost {
                if let Some(view) = sess.views.get(view_id).copied() {
                    if view.dismissed || view.is_popup() {
                        continue;
                    }
                    if view.is_shell() {
                        sess.enqueue_reserved(
                            *view_id,
                            Event::Shell(ShellEvent::Configure {
                                width: view.width,
                                height: view.height,
                            }),
                            None,
                        );
                    } else if view.version >= 2 {
                        let serial = sess.alloc_configure_serial(*view_id);
                        if let Some(v_mut) = sess.views.get_mut(view_id) {
                            v_mut.last_configure_serial = serial;
                        }
                        let _ = sess.enqueue_ordinary(
                            *view_id,
                            Event::AppViewConfigureV2 {
                                width: view.width,
                                height: view.height,
                                serial,
                            },
                            Some(*view_id),
                        );
                    } else {
                        let _ = sess.enqueue_ordinary(
                            *view_id,
                            Event::AppViewConfigure {
                                width: view.width,
                                height: view.height,
                            },
                            Some(*view_id),
                        );
                    }
                }
            }
        }

        if let Some(holder) = self.focus.holder()
            && let Some(&(holder_sess, _, surf_obj)) = self.view_to_session.get(&holder.get())
            && holder_sess == session
        {
            if let Some(sess) = self.sessions.get_mut(&session)
                && !sess.closed
                && let Some(kb) = sess.keyboard
            {
                let stamp = self.focus.stamp();
                let _ = sess.enqueue_ordinary(
                    kb,
                    Event::KeyboardEnter {
                        surface: surf_obj,
                        epoch: stamp.epoch,
                        focus_gen: stamp.generation,
                    },
                    None,
                );
            }
            if self.clipboard.has_snapshot() || self.clipboard.version().get() > 0 {
                self.emit_clipboard_offer_to_session(session);
            }
        }
    }

    /// Peeks the next encoded outbound event frame for `session` without removing it.
    pub fn peek_outbound_event(&self, session: ServerSessionId) -> Option<Vec<u8>> {
        let sess = self.sessions.get(&session)?;
        let queued = sess.events.front()?;
        Some(encode_event_frame(queued.object, &queued.event))
    }

    /// Commits the front outbound event of `session` as posted to [`crate::SessionTransport`],
    /// deferring `BufferReleased` / `KeyboardOverflow` recovery until [`Self::sync_transport_cursor`]
    /// observes `events_taken >= posted_seq`.
    pub fn commit_outbound_posted(&mut self, session: ServerSessionId) {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return;
        };
        let Some(queued) = sess.events.pop_front() else {
            return;
        };
        if matches!(queued.event, Event::Shell(_)) {
            sess.queued_shell_events = sess.queued_shell_events.saturating_sub(1);
        }
        sess.transport_posted_total = sess.transport_posted_total.saturating_add(1);
        let seq = sess.transport_posted_total;
        if !queued.reserved {
            sess.transport_unconsumed_ordinary.push_back(seq);
        }
        if let Some(buf_id) = queued.release_buffer {
            sess.transport_pending_releases.push_back((seq, buf_id));
        }
        if let Some((gen_id, enqueued_at)) = queued.clipboard_delivery {
            sess.transport_pending_clipboard_reads
                .push_back((seq, gen_id, enqueued_at));
        }
        if queued.is_overflow {
            sess.transport_overflow_seq = Some(seq);
        }
    }

    /// Advances transport read-cursor tracking for `session`, releasing completed
    /// `BufferReleased` obligations, completing delivered clipboard reads, and
    /// recovering from `KeyboardOverflow` once consumed.
    pub fn sync_transport_cursor(&mut self, session: ServerSessionId, events_taken: u64) {
        let (overflow_consumed, completed_clipboard_gens) = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return;
            };
            let clamped = events_taken.min(sess.transport_posted_total);
            if clamped <= sess.transport_events_taken {
                return;
            }
            sess.transport_events_taken = clamped;
            while sess
                .transport_unconsumed_ordinary
                .front()
                .is_some_and(|&seq| seq <= clamped)
            {
                sess.transport_unconsumed_ordinary.pop_front();
            }
            while sess
                .transport_pending_releases
                .front()
                .is_some_and(|&(seq, _)| seq <= clamped)
            {
                if let Some((_, buf_id)) = sess.transport_pending_releases.pop_front() {
                    let _ = sess.negotiator.release_buffer(buf_id);
                    sess.pending_releases = sess.pending_releases.saturating_sub(1);
                }
            }
            let mut clip_gens = Vec::new();
            while sess
                .transport_pending_clipboard_reads
                .front()
                .is_some_and(|&(seq, _, _)| seq <= clamped)
            {
                if let Some((_, gen_id, _)) = sess.transport_pending_clipboard_reads.pop_front() {
                    clip_gens.push(gen_id);
                }
            }
            let overflow = if sess
                .transport_overflow_seq
                .is_some_and(|seq| seq <= clamped)
            {
                sess.transport_overflow_seq = None;
                true
            } else {
                false
            };
            (overflow, clip_gens)
        };

        for gen_id in completed_clipboard_gens {
            if gen_id == self.clipboard_generation {
                self.complete_clipboard_read(session);
            }
        }
        if overflow_consumed {
            self.requeue_overflow_recovery(session);
        }
    }

    /// Enqueues an untimed legacy `Session.Ping` on `session` stamped at
    /// [`MonoTime::ZERO`].
    pub fn send_ping(&mut self, session: ServerSessionId) -> bool {
        self.send_ping_inner(session, MonoTime::ZERO, false)
    }

    /// Enqueues a timed `Session.Ping` on `session`, recording `now` as its
    /// send timestamp for liveness timeout evaluation.
    ///
    /// Returns `false` without advancing `next_ping_serial` or enqueuing an event
    /// when `session` is unknown, closed, not yet established, already holds `C_E`
    /// unacknowledged pings, or its ordinary outbound queue is full or in overflow.
    pub fn send_ping_at(&mut self, session: ServerSessionId, now: MonoTime) -> bool {
        self.send_ping_inner(session, now, true)
    }

    fn send_ping_inner(&mut self, session: ServerSessionId, now: MonoTime, timed: bool) -> bool {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return false;
        };
        if sess.closed || sess.negotiator.phase() != SessionPhase::Established {
            return false;
        }
        if sess.pending_pings.len() >= C_E {
            return false;
        }
        let serial = sess.next_ping_serial;
        if sess.enqueue_ordinary(ObjectId::SESSION, Event::Ping { serial }, None) {
            sess.next_ping_serial = sess.next_ping_serial.saturating_add(1);
            sess.pending_pings.push_back(PendingPing {
                serial,
                sent_at: now,
                timed,
            });
            true
        } else {
            false
        }
    }

    /// Returns `(pending_count, oldest_age_ns)` for unacknowledged `Session.Ping`
    /// probes on `session` relative to `now`, or `None` if `session` is unknown.
    ///
    /// `oldest_age_ns` is computed from the FIFO queue head (`pending_pings.front()`),
    /// assuming callers pass monotonic `now` timestamps to [`Self::send_ping_at`];
    /// any non-monotonic `now < sent_at` saturates to `0`.
    pub fn pending_ping_status(
        &self,
        session: ServerSessionId,
        now: MonoTime,
    ) -> Option<(usize, u64)> {
        let sess = self.sessions.get(&session)?;
        let count = sess.pending_pings.len();
        let oldest_age_ns = sess
            .pending_pings
            .front()
            .map_or(0, |p| now.as_nanos().saturating_sub(p.sent_at.as_nanos()));
        Some((count, oldest_age_ns))
    }

    /// Configured non-zero display epoch adopted by this server instance.
    ///
    /// The server compares epochs strictly by equality and never increments
    /// the epoch itself; a restarted server instance receives its new epoch
    /// from its launcher.
    pub const fn epoch(&self) -> Epoch {
        self.base_config.epoch
    }

    /// Enqueues a reserved `Session.Lost(epoch)` event on `session`.
    ///
    /// `Session.Lost` carries the server's current non-zero instance epoch
    /// (`epoch == self.epoch()`) and is emitted at most once per session so the
    /// reserved outbound slot budget stays bounded. Returns `false` without
    /// enqueuing anything when `epoch.get() == 0`, when `epoch != self.epoch()`,
    /// when `session` is unknown, closed, or already notified, or when its
    /// negotiated `Session` version is `< 2` (including unestablished sessions).
    pub fn emit_session_lost(&mut self, session: ServerSessionId, epoch: Epoch) -> bool {
        if epoch.get() == 0 || epoch != self.epoch() {
            return false;
        }
        let Some(sess) = self.sessions.get_mut(&session) else {
            return false;
        };
        if sess.closed || sess.lost_sent || sess.negotiator.phase() != SessionPhase::Established {
            return false;
        }
        if sess.negotiator.session_version().unwrap_or(1) < 2 {
            return false;
        }
        sess.lost_sent = true;
        sess.enqueue_reserved(ObjectId::SESSION, Event::SessionLost { epoch }, None);
        true
    }

    /// Broadcasts a reserved `Session.Lost(epoch)` event to every open,
    /// established, not-yet-notified `Session` v2+ session (skipping v1,
    /// unestablished, closed, and already-notified sessions), returning the
    /// number of sessions onto which `Session.Lost` was enqueued.
    ///
    /// `epoch` must be non-zero and equal to [`Self::epoch`]; otherwise returns
    /// `0` without enqueuing anything.
    pub fn broadcast_session_lost(&mut self, epoch: Epoch) -> usize {
        if epoch.get() == 0 || epoch != self.epoch() {
            return 0;
        }
        let mut notified = 0_usize;
        for sess in self.sessions.values_mut() {
            if sess.closed || sess.lost_sent || sess.negotiator.phase() != SessionPhase::Established
            {
                continue;
            }
            if sess.negotiator.session_version().unwrap_or(1) < 2 {
                continue;
            }
            sess.lost_sent = true;
            sess.enqueue_reserved(ObjectId::SESSION, Event::SessionLost { epoch }, None);
            notified = notified.saturating_add(1);
        }
        notified
    }

    /// Returns `(session, surface)` pairs for live sessions with pending commits.
    pub fn pending_commit_targets(&self) -> Vec<(ServerSessionId, ObjectId)> {
        let mut targets = Vec::new();
        for (&sess_id, sess) in &self.sessions {
            if sess.closed {
                continue;
            }
            for &surf_obj in sess.surface_pending_damage.keys() {
                targets.push((sess_id, surf_obj));
            }
        }
        targets
    }

    /// Latches `surface` on `session` for sliced copy into the view's private copy.
    pub fn latch_surface_for_copy(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
    ) -> Option<LatchedSurfaceCopy> {
        let (surf_key, is_closed) = self.sessions.get(&session).map_or((None, true), |s| {
            (s.surfaces.get(&surface).copied(), s.closed)
        });
        if is_closed {
            return None;
        }
        let surf_key = surf_key?;
        let latch_out = self
            .surfaces
            .step(kosmo_surface::Input::Latch { surface: surf_key });
        let kosmo_surface::Outcome::Accepted(outputs) = latch_out else {
            return None;
        };
        let mut task = None;
        let mut other_outputs = Vec::new();
        for out in outputs {
            if let kosmo_surface::Output::CopyTask {
                view,
                buffer,
                desc,
                damage,
                ..
            } = out
            {
                task = Some((view, buffer, desc, damage));
            } else {
                other_outputs.push(out);
            }
        }
        let pending_meta = if let Some(sess) = self.sessions.get_mut(&session) {
            sess.surface_pending_damage.remove(&surface);
            if let Some((_, bk, _, _)) = task {
                sess.reading_buffers.insert(bk);
            }
            sess.surface_pending_commit.remove(&surface)
        } else {
            None
        };
        if !other_outputs.is_empty() {
            self.dispatch_surface_outputs(other_outputs);
        }
        let (view, buffer, desc, damage) = task?;
        self.maybe_emit_view_ready(session, surface);
        let (commit_seq, trace, urgent) =
            pending_meta.map_or((0, 0, false), |m| (m.seq, m.trace, m.urgent));
        Some(LatchedSurfaceCopy {
            session,
            surface,
            view_key: view.get(),
            buffer,
            desc,
            damage,
            commit_seq,
            trace,
            urgent,
        })
    }

    /// Completes (`fault == false`) or fails (`fault == true`) a latched copy for `buf_key`.
    pub fn finish_latched_copy(
        &mut self,
        session: ServerSessionId,
        buf_key: kosmo_surface::BufferKey,
        fault: bool,
    ) -> bool {
        let input = if fault {
            kosmo_surface::Input::FailCopy { buffer: buf_key }
        } else {
            kosmo_surface::Input::CompleteCopy { buffer: buf_key }
        };
        let step_out = self.surfaces.step(input);
        if let kosmo_surface::Outcome::Accepted(done) = step_out {
            if let Some(sess) = self.sessions.get_mut(&session) {
                sess.reading_buffers.remove(&buf_key);
            }
            self.dispatch_surface_outputs(done);
            true
        } else {
            false
        }
    }

    /// Processes a raw [`InputRecord`] through [`Focus`] before the keymap engine.
    pub fn handle_reserved_record(
        &mut self,
        record: InputRecord,
        now: MonoTime,
    ) -> ReservedRecordOutcome {
        let kosmo_focus::Outcome::Accepted(outputs) =
            self.focus.step(kosmo_focus::Input::Record(record))
        else {
            return ReservedRecordOutcome::NotReserved;
        };
        for out in outputs {
            match out {
                kosmo_focus::Output::NotReserved => return ReservedRecordOutcome::NotReserved,
                kosmo_focus::Output::Stop(dec) => {
                    self.latest_input_serial = self.latest_input_serial.saturating_add(1);
                    let target_sess = ServerSessionId(dec.session.get());
                    if let Some(sess) = self.sessions.get(&target_sess)
                        && !sess.closed
                    {
                        return ReservedRecordOutcome::Stop(StopRequest {
                            peer: sess.peer,
                            scope: StopScope::FocusedJobs,
                        });
                    }
                    self.stop_no_foreground_count = self.stop_no_foreground_count.saturating_add(1);
                    return ReservedRecordOutcome::Handled;
                }
                kosmo_focus::Output::NoForeground => {
                    self.stop_no_foreground_count = self.stop_no_foreground_count.saturating_add(1);
                    return ReservedRecordOutcome::Handled;
                }
                kosmo_focus::Output::GlobalKey { usage, state } => {
                    if usage == DEFAULT_CHECK_KEY {
                        let held = state == KeyState::Press;
                        self.set_check_key_held(held);
                        return ReservedRecordOutcome::Handled;
                    }
                    if state == KeyState::Press {
                        self.latest_input_serial = self.latest_input_serial.saturating_add(1);
                        let mut decisions = Vec::new();
                        self.policy.handle(
                            PolicyEvent::GlobalKey {
                                usage,
                                kind: PolicyGlobalKey::Switch,
                                time: now,
                            },
                            &mut decisions,
                        );
                        self.apply_policy_decisions(&decisions);
                    }
                    return ReservedRecordOutcome::Handled;
                }
                _ => {}
            }
        }
        ReservedRecordOutcome::Handled
    }

    fn latch_surface(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
    ) -> Option<kosmo_surface::BufferKey> {
        let surf_key = self
            .sessions
            .get(&session)
            .and_then(|s| s.surfaces.get(&surface).copied())?;
        let latch_out = self
            .surfaces
            .step(kosmo_surface::Input::Latch { surface: surf_key });
        let kosmo_surface::Outcome::Accepted(outputs) = latch_out else {
            return None;
        };
        let mut buf_key = None;
        for out in outputs {
            if let kosmo_surface::Output::CopyTask { buffer, .. } = out {
                buf_key = Some(buffer);
            }
        }
        if let Some(sess) = self.sessions.get_mut(&session) {
            sess.surface_pending_damage.remove(&surface);
            if let Some(bk) = buf_key {
                sess.reading_buffers.insert(bk);
            }
        }
        if buf_key.is_some() {
            self.maybe_emit_view_ready(session, surface);
        }
        buf_key
    }

    fn latch_and_finish(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
        fault: bool,
    ) -> bool {
        let Some(bk) = self.latch_surface(session, surface) else {
            return false;
        };
        let input = if fault {
            kosmo_surface::Input::FailCopy { buffer: bk }
        } else {
            kosmo_surface::Input::CompleteCopy { buffer: bk }
        };
        let step_out = self.surfaces.step(input);
        if let kosmo_surface::Outcome::Accepted(done) = step_out {
            if let Some(sess) = self.sessions.get_mut(&session) {
                sess.reading_buffers.remove(&bk);
            }
            self.dispatch_surface_outputs(done);
            true
        } else {
            false
        }
    }

    /// Latches `surface` in `Surfaces` without completing the copy (`Reading` state).
    pub fn latch_only(&mut self, session: ServerSessionId, surface: ObjectId) -> bool {
        self.latch_surface(session, surface).is_some()
    }

    /// Latches `surface` and completes the copy, enqueuing `Buffer.Released`.
    pub fn latch_and_complete(&mut self, session: ServerSessionId, surface: ObjectId) -> bool {
        self.latch_and_finish(session, surface, false)
    }

    /// Latches `surface` and fails the copy (`BufferFault(72)`), closing the session.
    pub fn latch_with_fault(&mut self, session: ServerSessionId, surface: ObjectId) -> bool {
        self.latch_and_finish(session, surface, true)
    }

    /// Moves focus to `view` (`None` clears focus), dispatching synthetic releases, `Leave`, and `Enter`.
    pub fn set_focus(&mut self, view: Option<(ServerSessionId, ObjectId)>) {
        let view_key = view.and_then(|(sess_id, view_obj)| {
            self.sessions.get(&sess_id).and_then(|s| {
                s.views
                    .get(&view_obj)
                    .map(|v| kosmo_focus::ViewKey::new(v.view_key))
            })
        });
        if view.is_some() && view_key.is_none() {
            return;
        }
        let prev_holder = self.focus.holder();
        if let kosmo_focus::Outcome::Accepted(outputs) = self
            .focus
            .step(kosmo_focus::Input::FocusDecision { view: view_key })
        {
            self.dispatch_focus_outputs(&outputs);
            self.maybe_emit_active_view_changed(prev_holder);
        }
    }

    /// Delivers a resolved `KeyEvent` through [`Focus`] to the current focus holder,
    /// allocating a monotonic non-zero `trace: u64` and recording `server.input_route`.
    pub fn send_key_traced(
        &mut self,
        key: KeyEvent,
        now: MonoTime,
        input_device_idx: usize,
    ) -> Option<u64> {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-focus::step");
        if let kosmo_focus::Outcome::Accepted(outputs) =
            self.focus.step(kosmo_focus::Input::Key(key))
        {
            match key.action {
                KeyAction::Press => {
                    if !key.synthetic {
                        self.latest_input_serial = self.latest_input_serial.saturating_add(1);
                    }
                    self.pressed_key_details.insert(key.usage, key);
                }
                KeyAction::Release => {
                    self.pressed_key_details.remove(&key.usage);
                }
                _ => {}
            }
            let has_key_output = outputs
                .iter()
                .any(|o| matches!(o, kosmo_focus::Output::Key { .. }));
            let trace = if has_key_output {
                let id = self.next_trace_id;
                self.next_trace_id = self.next_trace_id.wrapping_add(1).max(1);
                if !key.synthetic && key.action == KeyAction::Press {
                    self.clipboard_min_fresh_serial = self.clipboard_min_fresh_serial.max(id);
                }
                id
            } else {
                0
            };
            self.dispatch_focus_outputs_traced(&outputs, trace, now, input_device_idx);
            if has_key_output { Some(trace) } else { None }
        } else {
            None
        }
    }

    /// Delivers a resolved `KeyEvent` through [`Focus`] to the current focus holder.
    pub fn send_key(&mut self, key: KeyEvent) {
        let _ = self.send_key_traced(key, key.time, 0);
    }

    /// Updates the current server monotonic timestamp used when recording trace points.
    pub fn set_trace_now(&mut self, now: MonoTime) {
        self.trace_now = now;
    }

    /// Enables or disables recording into the bounded server [`TraceRing`].
    pub fn set_trace_enabled(&mut self, enabled: bool) {
        self.trace_ring.set_enabled(enabled);
    }

    /// Read-only view of the bounded server [`TraceRing`].
    pub const fn trace_ring(&self) -> &TraceRing {
        &self.trace_ring
    }

    /// Mutable access to the bounded server [`TraceRing`].
    pub fn trace_ring_mut(&mut self) -> &mut TraceRing {
        &mut self.trace_ring
    }

    /// Appends a [`TraceRecord`] into the bounded server [`TraceRing`].
    #[inline]
    pub fn record_trace(&mut self, record: TraceRecord) {
        self.trace_ring.record(record);
    }

    /// Returns a chronological snapshot of host-validated presentation feedback records
    /// from the bounded [`HostPresentationRing`].
    pub fn host_presentation_records(&self) -> Vec<HostPresentationRecord> {
        self.host_presentation_records.snapshot()
    }

    /// Drains all records from the bounded [`HostPresentationRing`] in chronological order.
    pub fn drain_host_presentation_records(&mut self) -> Vec<HostPresentationRecord> {
        self.host_presentation_records.drain()
    }

    /// Read-only reference to the bounded [`HostPresentationRing`].
    pub const fn host_presentation_ring(&self) -> &HostPresentationRing {
        &self.host_presentation_records
    }

    /// Number of rejected attempts to record device-only hardware flags on host.
    pub const fn host_hardware_violation_count(&self) -> u64 {
        self.host_hardware_violation_count
    }

    /// Whether `(session, surface)` currently has a pending commit marked input-urgent.
    pub fn is_pending_commit_urgent(&self, session: ServerSessionId, surface: ObjectId) -> bool {
        self.sessions
            .get(&session)
            .and_then(|s| s.surface_pending_commit.get(&surface))
            .is_some_and(|m| m.urgent)
    }

    /// Drains `(session, surface)` pairs destroyed since the last call.
    pub fn drain_destroyed_surfaces(&mut self) -> Vec<(ServerSessionId, ObjectId)> {
        core::mem::take(&mut self.destroyed_surfaces)
    }

    /// Drains `(session, surface)` pairs that received an input-triggered (`trace != 0`) commit.
    pub fn drain_urgent_commit_surfaces(&mut self) -> Vec<(ServerSessionId, ObjectId)> {
        core::mem::take(&mut self.urgent_commit_surfaces)
    }

    /// Looks up the output key currently hosting `(session, surface)`, if placed.
    pub fn surface_output_key(
        &self,
        session: ServerSessionId,
        surface: ObjectId,
    ) -> Option<OutputKey> {
        let sess = self.sessions.get(&session)?;
        let view_obj = sess.surface_views.get(&surface)?;
        let view_rec = sess.views.get(view_obj)?;
        self.scene
            .view(kosmo_scene::ViewKey::new(view_rec.view_key))
            .and_then(|v| v.placement.map(|p| p.output))
    }

    /// Returns the deterministic primary output key hosting any placed surface of `sess_id`.
    fn session_primary_output_key(&self, sess_id: ServerSessionId) -> Option<OutputKey> {
        let sess = self.sessions.get(&sess_id)?;
        for &surf in sess.surfaces.keys() {
            if let Some(k) = self.surface_output_key(sess_id, surf) {
                return Some(k);
            }
        }
        None
    }

    /// Whether any live session has a live `FrameCredit` on `output_key` whose credit balance
    /// is still below [`MAX_FRAME_CREDITS`]. Session-wide `FrameCredit` follows the session's
    /// placed output and falls back to `is_primary_output` only when no surface is placed.
    pub fn has_unfilled_paced_clients_on_output(
        &self,
        output_key: OutputKey,
        is_primary_output: bool,
    ) -> bool {
        for (&sess_id, sess) in &self.sessions {
            if sess.closed || sess.frame_credits.is_empty() {
                continue;
            }
            for fc in sess.frame_credits.values() {
                let matches_output = match fc.surface {
                    None => match self.session_primary_output_key(sess_id) {
                        Some(k) => k == output_key,
                        None => is_primary_output,
                    },
                    Some(surf) => match self.surface_output_key(sess_id, surf) {
                        Some(k) => k == output_key,
                        None => is_primary_output,
                    },
                };
                if matches_output && sess.credit_target_needs_grant(fc.surface) {
                    return true;
                }
            }
        }
        false
    }

    /// Emits `FrameCredit.Credit { target_time, interval_ns }` to live `FrameCredit` objects
    /// on `output_key` whose target balance is below [`MAX_FRAME_CREDITS`]. Session-wide
    /// `FrameCredit` objects follow the session's placed output (falling back to
    /// `is_primary_output` when unplaced) so they never double-credit across outputs.
    pub fn emit_frame_credits_for_output(
        &mut self,
        output_key: OutputKey,
        is_primary_output: bool,
        target_time: u64,
        interval_ns: u64,
    ) -> usize {
        let targets: Vec<(ServerSessionId, ObjectId)> = {
            let mut list = Vec::new();
            for (&sess_id, sess) in &self.sessions {
                if sess.closed {
                    continue;
                }
                for (&fc_obj, fc) in &sess.frame_credits {
                    let matches_output = match fc.surface {
                        None => match self.session_primary_output_key(sess_id) {
                            Some(k) => k == output_key,
                            None => is_primary_output,
                        },
                        Some(surf) => match self.surface_output_key(sess_id, surf) {
                            Some(k) => k == output_key,
                            None => is_primary_output,
                        },
                    };
                    if matches_output {
                        list.push((sess_id, fc_obj));
                    }
                }
            }
            list
        };
        let mut emitted = 0_usize;
        for (sess_id, fc_obj) in targets {
            if self.emit_frame_credit_to(sess_id, fc_obj, target_time, interval_ns) {
                emitted = emitted.saturating_add(1);
            }
        }
        emitted
    }

    /// Emits a single `FrameCredit.Credit` to `(session, credit_obj)` with saturation and
    /// overflow-safe ordering: skips when target credits are already at [`MAX_FRAME_CREDITS`],
    /// and checks `enqueue_ordinary` before advancing `last_time` or crediting.
    pub fn emit_frame_credit_to(
        &mut self,
        session: ServerSessionId,
        credit_obj: ObjectId,
        target_time: u64,
        interval_ns: u64,
    ) -> bool {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return false;
        };
        if sess.closed {
            return false;
        }
        let Some(&entry) = sess.frame_credits.get(&credit_obj) else {
            return false;
        };
        if target_time <= entry.last_time {
            return false;
        }
        if !sess.credit_target_needs_grant(entry.surface) {
            return false;
        }
        if !sess.enqueue_ordinary(
            credit_obj,
            Event::FrameCredit {
                target_time,
                interval_ns,
            },
            None,
        ) {
            return false;
        }
        if let Some(slot) = sess.frame_credits.get_mut(&credit_obj) {
            slot.last_time = target_time;
        }
        sess.grant_credit_for_target(entry.surface);
        true
    }

    /// Resolves any pending `PresentationFeedback` for `(session, surface, commit_seq)` as
    /// `Presented`, validating zero host hardware flags and preserving overflow-dropped liveness.
    #[allow(
        clippy::too_many_arguments,
        reason = "carries commit identity, presentation time, trace id, and output/driver correlation"
    )]
    pub fn resolve_commit_presented(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
        commit_seq: u64,
        trace: u64,
        time: MonoTime,
        output_id: u32,
        commit_id: u64,
    ) {
        match HostPresentationRecord::presented_on_host(
            commit_seq,
            time,
            trace,
            PresentationHardwareFlags::HOST_NONE,
        ) {
            Ok(record) => self.host_presentation_records.push(record),
            Err(_) => {
                self.host_hardware_violation_count =
                    self.host_hardware_violation_count.saturating_add(1);
                debug_assert!(
                    false,
                    "host presentation record must never carry hardware flags"
                );
            }
        }
        let had_matching = self.sessions.get(&session).is_some_and(|s| {
            s.feedbacks
                .values()
                .any(|f| f.surface == surface && f.commit_seq == commit_seq)
        });
        let outcome = self.deliver_feedback_for_commit(
            session,
            surface,
            commit_seq,
            Event::PresentationPresented {
                commit_seq,
                time: time.as_nanos(),
                trace,
            },
            false,
        );
        if !had_matching
            && let Some(sess) = self.sessions.get_mut(&session)
            && !sess.closed
        {
            sess.record_recent_presented(surface, commit_seq, time, trace);
        }
        self.trace_ring.record(TraceRecord {
            point: TracePointKind::PresentationFeedback,
            time,
            driver_time: time,
            trace,
            session_id: session.0,
            surface_id: surface.get(),
            commit_seq,
            driver_id: commit_id,
            output_id,
            focus_gen: 0,
            outcome,
        });
    }

    /// Resolves any pending `PresentationFeedback` for `(session, surface, commit_seq)` as
    /// `Discarded`, validating zero host hardware flags and preserving overflow-dropped liveness.
    #[allow(
        clippy::too_many_arguments,
        reason = "carries commit identity, discard time, trace id, and optional output/driver correlation"
    )]
    pub fn resolve_commit_discarded(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
        commit_seq: u64,
        trace: u64,
        time: MonoTime,
        output_id: u32,
        commit_id: Option<u64>,
    ) {
        match HostPresentationRecord::discarded_on_host(
            commit_seq,
            trace,
            PresentationHardwareFlags::HOST_NONE,
        ) {
            Ok(record) => self.host_presentation_records.push(record),
            Err(_) => {
                self.host_hardware_violation_count =
                    self.host_hardware_violation_count.saturating_add(1);
                debug_assert!(
                    false,
                    "host presentation record must never carry hardware flags"
                );
            }
        }
        let had_matching = self.sessions.get(&session).is_some_and(|s| {
            s.feedbacks
                .values()
                .any(|f| f.surface == surface && f.commit_seq == commit_seq)
        });
        let outcome = self.deliver_feedback_for_commit(
            session,
            surface,
            commit_seq,
            Event::PresentationDiscarded { commit_seq, trace },
            true,
        );
        if !had_matching
            && let Some(sess) = self.sessions.get_mut(&session)
            && !sess.closed
        {
            sess.record_recent_discarded(surface, commit_seq, trace);
        }
        self.trace_ring.record(TraceRecord {
            point: TracePointKind::PresentationFeedback,
            time,
            driver_time: time,
            trace,
            session_id: session.0,
            surface_id: surface.get(),
            commit_seq,
            driver_id: commit_id.unwrap_or(0),
            output_id,
            focus_gen: 0,
            outcome,
        });
    }

    /// Replays a wire `Presented`/`Discarded` event for a late `RequestFeedback` targeting an
    /// already-resolved commit without emitting duplicate `TraceRing` or `HostPresentationRing` entries.
    fn replay_late_feedback(&mut self, session: ServerSessionId, fb_id: ObjectId, event: Event) {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return;
        };
        if sess.closed {
            return;
        }
        if sess.enqueue_ordinary(fb_id, event, None) {
            sess.feedbacks.remove(&fb_id);
            sess.negotiator
                .retire_server_object(fb_id, InterfaceId::PresentationFeedback);
            sess.record_retired_feedback(fb_id);
        } else if let Some(entry) = sess.feedbacks.get_mut(&fb_id) {
            entry.status = FeedbackStatus::OverflowDropped;
        }
    }

    fn deliver_feedback_for_commit(
        &mut self,
        session: ServerSessionId,
        surface: ObjectId,
        commit_seq: u64,
        event: Event,
        is_discarded: bool,
    ) -> TraceOutcome {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return if is_discarded {
                TraceOutcome::Discarded
            } else {
                TraceOutcome::Normal
            };
        };
        if sess.closed {
            return if is_discarded {
                TraceOutcome::Discarded
            } else {
                TraceOutcome::Normal
            };
        }
        let matching_ids: Vec<ObjectId> = sess
            .feedbacks
            .iter()
            .filter_map(|(&fb_id, entry)| {
                (entry.surface == surface
                    && entry.commit_seq == commit_seq
                    && entry.status == FeedbackStatus::Pending)
                    .then_some(fb_id)
            })
            .collect();
        let mut any_overflow_dropped = false;
        for fb_id in matching_ids {
            if sess.enqueue_ordinary(fb_id, event, None) {
                sess.feedbacks.remove(&fb_id);
                sess.negotiator
                    .retire_server_object(fb_id, InterfaceId::PresentationFeedback);
                sess.record_retired_feedback(fb_id);
            } else if let Some(entry) = sess.feedbacks.get_mut(&fb_id) {
                // Overflow-dropped: keep object live for client Destroy and suppress
                // any late Presented/Discarded on subsequent paths.
                entry.status = FeedbackStatus::OverflowDropped;
                any_overflow_dropped = true;
            }
        }
        if any_overflow_dropped {
            TraceOutcome::OverflowDropped
        } else if is_discarded {
            TraceOutcome::Discarded
        } else {
            TraceOutcome::Normal
        }
    }

    /// Queues an `AppView.Configure` (for application views) or reserved
    /// `ShellSurface.Configure` (for shell views) event for `(session, view)`.
    pub fn configure_view(
        &mut self,
        session: ServerSessionId,
        view: ObjectId,
        width: u32,
        height: u32,
    ) -> bool {
        let Some(sess) = self.sessions.get_mut(&session) else {
            return false;
        };
        if sess.closed {
            return false;
        }
        let Some(rec) = sess.views.get_mut(&view) else {
            return false;
        };
        if rec.dismissed || rec.is_popup() {
            return false;
        }
        let view_key = rec.view_key;
        let is_shell = rec.is_shell();
        let version = rec.version;
        let transparent = rec.uses_transparent_copy();
        if width > 0 && height > 0 {
            let Some(new_bytes) = u64::from(width)
                .checked_mul(u64::from(height))
                .and_then(|px| px.checked_mul(4))
            else {
                return false;
            };
            let copy = if transparent {
                kosmo_compositor::FrameBuffer::new_transparent(width, height)
            } else {
                kosmo_compositor::FrameBuffer::new_opaque_black(width, height)
            };
            let Ok(copy) = copy else {
                return false;
            };
            self.copies.insert(ViewId::new(view_key), copy);
            if !rec.is_dialog() {
                rec.accounted_copy_bytes = new_bytes;
            }
        }
        rec.width = width;
        rec.height = height;
        if is_shell {
            sess.enqueue_reserved(
                view,
                Event::Shell(ShellEvent::Configure { width, height }),
                None,
            );
            true
        } else if version >= 2 {
            let serial = sess.alloc_configure_serial(view);
            if let Some(v_mut) = sess.views.get_mut(&view) {
                v_mut.last_configure_serial = serial;
            }
            sess.enqueue_ordinary(
                view,
                Event::AppViewConfigureV2 {
                    width,
                    height,
                    serial,
                },
                Some(view),
            )
        } else {
            sess.enqueue_ordinary(view, Event::AppViewConfigure { width, height }, Some(view))
        }
    }

    /// Closes `session`, clearing all child objects, release obligations,
    /// policy shell slot, and notifying [`WindowPolicy`] for focus fallback (`CL01`).
    pub fn close_session(&mut self, session: ServerSessionId) {
        self.close_session_internal(session, true);
    }

    /// Removes a closed session record from the session map once its outbound
    /// queue is empty, preventing unbounded map growth across connect/kill cycles.
    pub fn reclaim_closed_session(&mut self, session: ServerSessionId) -> bool {
        let removable = self
            .sessions
            .get(&session)
            .is_some_and(|s| s.closed && s.events.is_empty());
        if removable {
            self.sessions.remove(&session);
            true
        } else {
            false
        }
    }

    /// Number of session state entries currently retained in [`ServerCore`].
    pub fn retained_session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Total byte length of live view private copies held by [`ServerCore`].
    pub fn private_copy_bytes(&self) -> usize {
        self.copies.total_bytes()
    }

    /// Whether `session` is currently in outbound event-queue overflow.
    pub fn is_session_in_overflow(&self, session: ServerSessionId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|s| !s.closed && s.in_overflow)
    }

    /// Whether the bounded reserved shell-event queue for `session` dropped or
    /// coalesced notifications because the shell stopped draining events.
    pub fn shell_events_overflowed(&self, session: ServerSessionId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|s| !s.closed && s.shell_events_overflowed)
    }

    /// Number of queued outbound events currently buffered for `session`.
    pub fn queued_event_count(&self, session: ServerSessionId) -> usize {
        self.sessions.get(&session).map_or(0, |s| s.events.len())
    }

    /// Active singleton privileged shell session, if one is open.
    pub const fn active_shell_session(&self) -> Option<ServerSessionId> {
        self.policy_table.active_shell_session()
    }

    fn close_session_internal(&mut self, session: ServerSessionId, clear_outbound_events: bool) {
        let (view_keys, popup_view_keys, shell_view_keys, surf_keys, buf_keys) = {
            let Some(sess) = self.sessions.get_mut(&session) else {
                return;
            };
            if sess.closed {
                if clear_outbound_events {
                    sess.events = VecDeque::new();
                    sess.queued_shell_events = 0;
                    sess.shell_events_overflowed = false;
                }
                return;
            }
            sess.closed = true;
            let mut vk: Vec<u64> = sess
                .views
                .values()
                .filter(|v| !v.dismissed)
                .map(|v| v.view_key)
                .collect();
            vk.sort_unstable();
            let popup_vks: Vec<u64> = sess
                .views
                .values()
                .filter(|v| v.is_popup())
                .map(|v| v.view_key)
                .collect();
            let shell_vks: Vec<u64> = sess
                .views
                .values()
                .filter(|v| v.is_shell_owned)
                .map(|v| v.view_key)
                .collect();
            let sk: Vec<u64> = sess.surfaces.values().map(|s| s.get()).collect();
            let bk: Vec<u64> = sess.buffers.values().map(|b| b.get()).collect();
            sess.surfaces = BTreeMap::new();
            sess.surface_views = BTreeMap::new();
            sess.surface_pending_damage = BTreeMap::new();
            sess.surface_pending_commit = BTreeMap::new();
            sess.reading_buffers = BTreeSet::new();
            sess.buffers = BTreeMap::new();
            sess.views = BTreeMap::new();
            sess.seat = None;
            sess.keyboard = None;
            sess.clipboard_obj = None;
            sess.last_routed_input_serial = 0;
            sess.shell_manager = None;
            sess.shell_manager_version = 0;
            sess.outputs = BTreeSet::new();
            sess.unresponsive = false;
            sess.pending_configure_serials = BTreeMap::new();
            sess.frame_credits = BTreeMap::new();
            sess.surface_credits = BTreeMap::new();
            sess.session_credits = 0;
            sess.feedbacks = BTreeMap::new();
            sess.retired_feedbacks = VecDeque::new();
            sess.recent_discarded_commits = VecDeque::new();
            sess.recent_presented_commits = VecDeque::new();
            sess.routed_input_traces = VecDeque::new();
            sess.rejected_zero_credit_commits = 0;
            sess.pending_releases = 0;
            sess.pending_pings = VecDeque::new();
            sess.in_overflow = false;
            sess.overflow_lost_configures = BTreeSet::new();
            sess.transport_unconsumed_ordinary = VecDeque::new();
            sess.transport_pending_releases = VecDeque::new();
            sess.transport_pending_clipboard_reads = VecDeque::new();
            sess.transport_overflow_seq = None;
            if clear_outbound_events {
                sess.events = VecDeque::new();
                sess.queued_shell_events = 0;
                sess.shell_events_overflowed = false;
            } else {
                sess.events.retain(|ev| ev.clipboard_delivery.is_none());
            }
            (vk, popup_vks, shell_vks, sk, bk)
        };

        if let Some(saved) = self.pre_shell_focus
            && view_keys.contains(&saved)
        {
            self.pre_shell_focus = None;
        }

        self.policy_table.release_session(session);
        let _ = self.activation.on_session_closed(session);
        if self.shell_ping_timed_out && self.policy_table.active_shell_session().is_none() {
            self.shell_ping_timed_out = false;
            let _ = self.set_shell_health(ShellHealth::Healthy);
        }
        for vk in &view_keys {
            self.view_to_session.remove(vk);
            self.copies.remove(ViewId::new(*vk));
            if let Some(placement) = self
                .scene
                .view(kosmo_scene::ViewKey::new(*vk))
                .and_then(|v| v.placement)
            {
                self.scene_dirty_outputs.insert(placement.output);
            }
        }
        for sk in &surf_keys {
            self.surface_to_session.remove(sk);
        }
        self.capture.on_session_closed(session.0, &surf_keys);
        #[cfg(feature = "test-capture")]
        self.sync_indicator_capture_active();
        let clip_out = self.step_clipboard(ClipboardInput::ProviderExit {
            session: ClipboardSessionKey::new(session.0),
        });
        if let ClipboardOutcome::Accepted(outputs) = clip_out {
            self.apply_clipboard_quota_deltas(&outputs);
        }
        for bk in &buf_keys {
            self.buffer_to_session.remove(bk);
            self.dropped_buffer_keys
                .push(kosmo_surface::BufferKey::new(*bk));
        }

        let surf_sess = kosmo_surface::SessionKey::new(session.0);
        if self.surfaces.is_open(surf_sess) {
            let _ = self
                .surfaces
                .step(kosmo_surface::Input::CloseSession { session: surf_sess });
        }

        let scene_sess = kosmo_scene::SessionKey::new(session.0);
        let _ = self.scene.step(kosmo_scene::Input::CloseSession {
            session: scene_sess,
        });

        let focus_sess = kosmo_focus::SessionKey::new(session.0);
        let prev_holder = self.focus.holder();
        let lost_holder = if self.focus.holder_session() == Some(focus_sess) {
            prev_holder.map(|v| PolicyViewId(v.get()))
        } else {
            None
        };
        if self.focus.is_open(focus_sess)
            && matches!(
                self.focus.step(kosmo_focus::Input::CloseSession {
                    session: focus_sess,
                }),
                kosmo_focus::Outcome::Accepted(_)
            )
            && lost_holder.is_some()
        {
            self.pressed_key_details.clear();
        }
        for &vk in &view_keys {
            self.emit_shell_manager_event(ShellEvent::ViewDisappeared {
                view_id: vk,
                session_id: session.0,
            });
        }
        self.maybe_emit_active_view_changed(prev_holder);

        self.cascade_dismissed_popups.extend(popup_view_keys);
        let mut decisions = Vec::new();
        self.policy.handle(
            PolicyEvent::SessionClosed {
                session: PolicySessionId(session.0),
            },
            &mut decisions,
        );
        if let Some(previous) = lost_holder {
            self.policy
                .handle(PolicyEvent::FocusHolderLost { previous }, &mut decisions);
        }
        let policy_set_focus = decisions
            .iter()
            .any(|d| matches!(d, PolicyDecision::SetFocus { .. }));
        self.apply_policy_decisions(&decisions);
        // Preserve an explicit policy `SetFocus { view: None }` when no fallback
        // view should be restored after a shell session closes.
        if let Some(previous) = lost_holder
            && shell_view_keys.contains(&previous.0)
            && !policy_set_focus
        {
            self.restore_fallback_focus_after_shell(previous.0);
        }
        self.cascade_dismissed_popups.clear();
        self.sync_indicator_foreground();
    }

    /// Number of views registered in `ViewTree` for `session`.
    pub fn session_view_count(&self, session: ServerSessionId) -> usize {
        self.scene
            .session_view_count(kosmo_scene::SessionKey::new(session.0))
    }

    /// Live `Surfaces` usage for `session`, or `None` once closed.
    pub fn session_usage(&self, session: ServerSessionId) -> Option<kosmo_surface::SessionUsage> {
        self.surfaces
            .session_usage(kosmo_surface::SessionKey::new(session.0))
    }

    /// Buffer writability according to protocol read-cursor gating.
    pub fn is_buffer_writable(&self, session: ServerSessionId, buffer: ObjectId) -> bool {
        let Some(sess) = self.sessions.get(&session) else {
            return false;
        };
        if sess.closed {
            return false;
        }
        let Some(&bk) = sess.buffers.get(&buffer) else {
            return false;
        };
        let Some(info) = self.surfaces.buffer(bk) else {
            return false;
        };
        if !matches!(info.status, kosmo_surface::BufferStatus::Writable) {
            return false;
        }
        // Read-cursor gating: BufferReleased still queued in outbound events or unconsumed on
        // transport keeps buffer non-writable.
        !sess
            .events
            .iter()
            .any(|ev| ev.release_buffer == Some(buffer))
            && !sess
                .transport_pending_releases
                .iter()
                .any(|&(_, id)| id == buffer)
    }

    /// Number of live views charged in `Surfaces` for `session`.
    pub fn used_view_count(&self, session: ServerSessionId) -> u32 {
        self.session_usage(session).map_or(0, |u| u.views as u32)
    }

    /// Number of live buffers charged in `Surfaces` for `session`.
    pub fn used_buffer_count(&self, session: ServerSessionId) -> u32 {
        self.session_usage(session).map_or(0, |u| u.buffers as u32)
    }

    /// Total buffer bytes (client buffers + private copies) charged in `Surfaces` for `session`.
    pub fn used_buffer_bytes(&self, session: ServerSessionId) -> u64 {
        self.session_usage(session).map_or(0, |u| u.buffer_bytes)
    }

    // -------------------------------------------------------------------------
    // Clipboard mediation (delegated exclusively to `kosmo-clipboard` pure core)
    // -------------------------------------------------------------------------

    /// Replaces the internal [`Clipboard`] pure core with one configured using
    /// `limits` (validated against the hard protocol ceilings).
    ///
    /// Preserves the current restricted-mode state and minimum fresh input
    /// serial so security invariants remain fail-closed even if invoked on an
    /// active core. Intended for construction-time configuration and
    /// bounded-quota tests.
    pub fn with_clipboard_limits(
        mut self,
        limits: ClipboardLimits,
    ) -> Result<Self, ServerInitError> {
        let was_restricted = self.clipboard.is_restricted();
        let mut next =
            Clipboard::new(self.base_config.epoch, limits).map_err(ServerInitError::Clipboard)?;
        if was_restricted {
            let _ = next.step(ClipboardInput::RestrictedModeChanged { entered: true });
        }
        self.clipboard = next;
        self.clipboard_generation = self.clipboard_generation.saturating_add(1);
        for sess in self.sessions.values_mut() {
            sess.clipboard_quota_bytes = 0;
            sess.events.retain(|ev| ev.clipboard_delivery.is_none());
            sess.transport_pending_clipboard_reads.clear();
        }
        Ok(self)
    }

    /// Transitions clipboard mediation into or out of restricted mode.
    ///
    /// Every actual transition (`false -> true` or `true -> false`) clears the
    /// sealed snapshot, refunds any live provider's clipboard quota, advances
    /// the outer clipboard generation counter, purges all queued
    /// `Clipboard.SnapshotData` deliveries so pre-boundary data can never cross
    /// the boundary or issue stale `CompleteRead` calls, and announces an empty
    /// offer exclusively to the currently focused session. Repeated calls with
    /// the same `entered` state are idempotent no-ops.
    pub fn set_restricted_mode(&mut self, entered: bool) {
        let outcome = self.step_clipboard(ClipboardInput::RestrictedModeChanged { entered });
        if let ClipboardOutcome::Accepted(outputs) = outcome {
            self.apply_clipboard_quota_deltas(&outputs);
            let cleared_boundary = outputs.iter().any(|out| {
                matches!(
                    out,
                    ClipboardOutput::Cleared {
                        reason: ClearReason::RestrictedModeEntered
                            | ClearReason::RestrictedModeExited,
                    }
                )
            });
            if cleared_boundary {
                self.clipboard_generation = self.clipboard_generation.saturating_add(1);
                for sess in self.sessions.values_mut() {
                    sess.events.retain(|ev| ev.clipboard_delivery.is_none());
                    sess.transport_pending_clipboard_reads.clear();
                }
                self.emit_focused_clipboard_offer();
            }
        }
    }

    /// Expires queued or unconsumed `Clipboard.SnapshotData` deliveries whose
    /// age at `now` has reached [`CLIPBOARD_DELIVERY_TIMEOUT_NS`], forwarding
    /// `CompleteRead` once per abandoned delivery so a stalled reader cannot
    /// starve the global pending-read limit.
    ///
    /// Returns the number of timed-out pending reads completed.
    pub fn tick_clipboard_timeouts(&mut self, now: MonoTime) -> usize {
        let mut expired: Vec<(ServerSessionId, u64)> = Vec::new();
        for (&sess_id, sess) in &mut self.sessions {
            if sess.closed {
                continue;
            }
            let mut idx = 0;
            while idx < sess.events.len() {
                let is_expired = sess.events.get(idx).is_some_and(|ev| {
                    ev.clipboard_delivery.is_some_and(|(_, enqueued_at)| {
                        now.as_nanos().saturating_sub(enqueued_at.as_nanos())
                            >= CLIPBOARD_DELIVERY_TIMEOUT_NS
                    })
                });
                if is_expired {
                    if let Some(removed) = sess.events.remove(idx)
                        && let Some((gen_id, _)) = removed.clipboard_delivery
                    {
                        expired.push((sess_id, gen_id));
                    }
                } else {
                    idx = idx.saturating_add(1);
                }
            }
            let mut t_idx = 0;
            while t_idx < sess.transport_pending_clipboard_reads.len() {
                let is_expired = sess
                    .transport_pending_clipboard_reads
                    .get(t_idx)
                    .is_some_and(|&(_, _, enqueued_at)| {
                        now.as_nanos().saturating_sub(enqueued_at.as_nanos())
                            >= CLIPBOARD_DELIVERY_TIMEOUT_NS
                    });
                if is_expired {
                    if let Some((_, gen_id, _)) =
                        sess.transport_pending_clipboard_reads.remove(t_idx)
                    {
                        expired.push((sess_id, gen_id));
                    }
                } else {
                    t_idx = t_idx.saturating_add(1);
                }
            }
        }

        let mut completed = 0_usize;
        for (sess_id, gen_id) in expired {
            if gen_id == self.clipboard_generation {
                self.complete_clipboard_read(sess_id);
                completed = completed.saturating_add(1);
            }
        }
        completed
    }

    /// Earliest virtual-clock deadline at which an in-flight clipboard delivery
    /// will time out, if any is pending.
    pub fn next_clipboard_timeout(&self, now: MonoTime) -> Option<MonoTime> {
        let mut earliest: Option<MonoTime> = None;
        for sess in self.sessions.values() {
            if sess.closed {
                continue;
            }
            for ev in &sess.events {
                if let Some((_, enqueued_at)) = ev.clipboard_delivery {
                    let due = enqueued_at.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS);
                    if due > now {
                        earliest = Some(earliest.map_or(due, |cur| cur.min(due)));
                    } else {
                        return Some(now);
                    }
                }
            }
            for &(_, _, enqueued_at) in &sess.transport_pending_clipboard_reads {
                let due = enqueued_at.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS);
                if due > now {
                    earliest = Some(earliest.map_or(due, |cur| cur.min(due)));
                } else {
                    return Some(now);
                }
            }
        }
        earliest
    }

    /// Clipboard payload bytes currently charged to `session`.
    pub fn clipboard_quota_bytes(&self, session: ServerSessionId) -> u64 {
        self.sessions
            .get(&session)
            .map_or(0, |s| s.clipboard_quota_bytes)
    }

    /// Total concurrent in-flight clipboard reads tracked across all sessions.
    pub fn clipboard_pending_reads(&self) -> usize {
        self.clipboard.pending_reads()
    }

    /// Latest monotonically assigned clipboard snapshot version (`0` when fresh).
    pub const fn clipboard_version(&self) -> u64 {
        self.clipboard.version().get()
    }

    /// Whether the clipboard core is currently in restricted mode.
    pub const fn clipboard_is_restricted(&self) -> bool {
        self.clipboard.is_restricted()
    }

    /// Whether a sealed clipboard snapshot is currently stored.
    pub const fn clipboard_has_snapshot(&self) -> bool {
        self.clipboard.has_snapshot()
    }

    /// Minimum fresh input serial currently required for clipboard requests.
    pub const fn clipboard_min_fresh_serial(&self) -> u64 {
        self.clipboard_min_fresh_serial
    }

    /// Whether `session` still holds at least one unposted `Clipboard.SnapshotData`
    /// frame in its outbound event queue.
    pub fn session_has_queued_clipboard_delivery(&self, session: ServerSessionId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|s| s.events.iter().any(|ev| ev.clipboard_delivery.is_some()))
    }

    fn step_clipboard(&mut self, input: ClipboardInput) -> ClipboardOutcome {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-clipboard::step");
        self.clipboard.step(input)
    }

    fn complete_clipboard_read(&mut self, session: ServerSessionId) {
        let _ = self.step_clipboard(ClipboardInput::CompleteRead {
            session: ClipboardSessionKey::new(session.0),
        });
    }

    fn focused_session_id(&self) -> Option<ServerSessionId> {
        let holder = self.focus.holder()?;
        self.view_to_session
            .get(&holder.get())
            .map(|&(sess_id, _, _)| sess_id)
    }

    fn focused_clipboard_session(
        &self,
        caller: ServerSessionId,
        focus_surface: ObjectId,
    ) -> Option<ClipboardSessionKey> {
        let holder = self.focus.holder()?;
        let &(holder_sess, _, holder_surf) = self.view_to_session.get(&holder.get())?;
        if holder_sess == caller && holder_surf != focus_surface {
            // Caller owns the focused session, but named a non-focused auxiliary surface.
            return None;
        }
        Some(ClipboardSessionKey::new(holder_sess.0))
    }

    fn effective_clipboard_input_serial(
        &self,
        session: ServerSessionId,
        client_serial: u64,
    ) -> ClipboardInputSerial {
        let last_routed = self
            .sessions
            .get(&session)
            .map_or(0, |s| s.last_routed_input_serial);
        if self.clipboard_min_fresh_serial > 0 && client_serial > last_routed {
            ClipboardInputSerial::new(0)
        } else {
            ClipboardInputSerial::new(client_serial)
        }
    }

    fn apply_clipboard_quota_deltas(&mut self, outputs: &[ClipboardOutput]) {
        for out in outputs {
            if let ClipboardOutput::QuotaDelta {
                session: clip_sess,
                delta_bytes,
            } = *out
            {
                let sid = ServerSessionId(clip_sess.get());
                if let Some(sess) = self.sessions.get_mut(&sid) {
                    if delta_bytes >= 0 {
                        sess.clipboard_quota_bytes = sess
                            .clipboard_quota_bytes
                            .saturating_add(delta_bytes.unsigned_abs());
                    } else {
                        sess.clipboard_quota_bytes = sess
                            .clipboard_quota_bytes
                            .saturating_sub(delta_bytes.unsigned_abs());
                    }
                }
            }
        }
    }

    fn build_clipboard_offer_event(&self) -> Event {
        if let Some(meta) = self.clipboard.snapshot_meta() {
            let mut types = ClipboardTypeList::new();
            for tag in meta.types {
                if let Ok(proto_tag) = ClipboardTypeTag::from_str_checked(tag.as_str()) {
                    let _ = types.push(proto_tag);
                }
            }
            Event::ClipboardOfferAvailable {
                version: meta.version.get(),
                types,
            }
        } else {
            Event::ClipboardOfferAvailable {
                version: self.clipboard.version().get(),
                types: ClipboardTypeList::new(),
            }
        }
    }

    fn emit_clipboard_offer_to_session(&mut self, session: ServerSessionId) {
        let offer = self.build_clipboard_offer_event();
        if let Some(sess) = self.sessions.get_mut(&session)
            && !sess.closed
            && let Some(clip_obj) = sess.clipboard_obj
        {
            let _ = sess.enqueue_ordinary(clip_obj, offer, None);
        }
    }

    fn emit_focused_clipboard_offer(&mut self) {
        if let Some(focused_sess) = self.focused_session_id() {
            self.emit_clipboard_offer_to_session(focused_sess);
        }
    }

    fn map_clipboard_deny_error(reason: ClipboardDenyReason) -> CallError {
        match reason {
            ClipboardDenyReason::NotFocused
            | ClipboardDenyReason::StaleInputSerial
            | ClipboardDenyReason::NotProvider => CallError::PermissionDenied,
            ClipboardDenyReason::QuotaExceeded | ClipboardDenyReason::PendingReadsExceeded => {
                CallError::QuotaExceeded
            }
            ClipboardDenyReason::VersionExhausted => CallError::OutOfMemory,
            ClipboardDenyReason::PayloadTooLarge
            | ClipboardDenyReason::EmptyTypes
            | ClipboardDenyReason::TooManyTypes
            | ClipboardDenyReason::TypeTagTooLong
            | ClipboardDenyReason::InvalidTypeTag
            | ClipboardDenyReason::DuplicateTypeTag
            | ClipboardDenyReason::Empty
            | ClipboardDenyReason::VersionMismatch
            | ClipboardDenyReason::TypeNotOffered
            | ClipboardDenyReason::NoPendingRead => CallError::InvalidArgument,
        }
    }

    fn handle_clipboard_set_snapshot(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::ClipboardSetSnapshot {
            focus_surface,
            input_serial,
            types,
            payload,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, CLIPBOARD_ERROR_DETAIL);
        };

        let focused_session = self.focused_clipboard_session(session, focus_surface);
        let eff_serial = self.effective_clipboard_input_serial(session, input_serial);
        let min_fresh = ClipboardInputSerial::new(self.clipboard_min_fresh_serial);
        let type_strings: Vec<String> = types
            .as_slice()
            .iter()
            .map(|t| t.as_str().to_owned())
            .collect();
        let payload_vec = payload.as_slice().to_vec();

        let step_out = self.step_clipboard(ClipboardInput::SetSnapshot {
            session: ClipboardSessionKey::new(session.0),
            focused_session,
            input_serial: eff_serial,
            min_fresh_serial: min_fresh,
            types: type_strings,
            payload: payload_vec,
        });

        match step_out {
            ClipboardOutcome::Accepted(outputs) => {
                self.apply_clipboard_quota_deltas(&outputs);
                let neg_out = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return ConformanceStep {
                            reply: None,
                            closed: true,
                        };
                    };
                    sess.negotiator.handle_request(
                        target,
                        request,
                        attached_memory_objects,
                        attached_memory_bytes,
                    )
                };
                match neg_out {
                    DispatchOutcome::Reply {
                        event:
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            },
                        ..
                    } => {
                        self.emit_focused_clipboard_offer();
                        let reply = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        ConformanceStep {
                            reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        }
                    }
                    other => self.finish_raw_outcome(session, other),
                }
            }
            ClipboardOutcome::Denied { reason, .. } => self.reply_error(
                Self::map_clipboard_deny_error(reason),
                CLIPBOARD_ERROR_DETAIL,
            ),
        }
    }

    fn handle_clipboard_read_snapshot(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        let Request::ClipboardReadSnapshot {
            focus_surface,
            input_serial,
            expected_version,
            wanted_type,
            ..
        } = request
        else {
            return self.reply_error(CallError::InvalidArgument, CLIPBOARD_ERROR_DETAIL);
        };

        let focused_session = self.focused_clipboard_session(session, focus_surface);
        let eff_serial = self.effective_clipboard_input_serial(session, input_serial);
        let min_fresh = ClipboardInputSerial::new(self.clipboard_min_fresh_serial);
        let expected = if expected_version == 0 {
            None
        } else {
            Some(SnapshotVersion::new(expected_version))
        };

        let step_out = self.step_clipboard(ClipboardInput::ReadSnapshot {
            session: ClipboardSessionKey::new(session.0),
            focused_session,
            input_serial: eff_serial,
            min_fresh_serial: min_fresh,
            wanted_type: wanted_type.as_str().to_owned(),
            expected_version: expected,
        });

        match step_out {
            ClipboardOutcome::Accepted(outputs) => {
                let generation = self.clipboard_generation;
                let now = self.trace_now;
                let mut delivered_event: Option<Event> = None;
                for out in outputs {
                    if let ClipboardOutput::SnapshotDelivered {
                        type_tag,
                        version,
                        payload,
                        ..
                    } = out
                        && let (Ok(proto_tag), Ok(proto_payload)) = (
                            ClipboardTypeTag::from_str_checked(type_tag.as_str()),
                            ClipboardPayload::from_slice(&payload),
                        )
                    {
                        delivered_event = Some(Event::ClipboardSnapshotData {
                            version: version.get(),
                            type_tag: proto_tag,
                            payload: proto_payload,
                        });
                    }
                }
                let had_delivery = delivered_event.is_some();
                let neg_out = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return ConformanceStep {
                            reply: None,
                            closed: true,
                        };
                    };
                    let out = sess.negotiator.handle_request(
                        target,
                        request,
                        attached_memory_objects,
                        attached_memory_bytes,
                    );
                    if let Some(ev) = delivered_event
                        && matches!(
                            out,
                            DispatchOutcome::Reply {
                                event: Event::Reply {
                                    status: ReplyStatus::Ok,
                                    ..
                                },
                                ..
                            }
                        )
                    {
                        sess.enqueue_reserved_clipboard(target, ev, generation, now);
                    }
                    out
                };
                match neg_out {
                    DispatchOutcome::Reply {
                        event:
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            },
                        ..
                    } => {
                        if !had_delivery {
                            self.complete_clipboard_read(session);
                        }
                        let reply = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        ConformanceStep {
                            reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        }
                    }
                    other => {
                        if had_delivery {
                            self.complete_clipboard_read(session);
                        }
                        self.finish_raw_outcome(session, other)
                    }
                }
            }
            ClipboardOutcome::Denied {
                reason:
                    ClipboardDenyReason::Empty
                    | ClipboardDenyReason::VersionMismatch
                    | ClipboardDenyReason::TypeNotOffered,
                ..
            } => {
                let neg_out = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return ConformanceStep {
                            reply: None,
                            closed: true,
                        };
                    };
                    sess.negotiator.handle_request(
                        target,
                        request,
                        attached_memory_objects,
                        attached_memory_bytes,
                    )
                };
                match neg_out {
                    DispatchOutcome::Reply {
                        event:
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            },
                        ..
                    } => {
                        let reply = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        ConformanceStep {
                            reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        }
                    }
                    other => self.finish_raw_outcome(session, other),
                }
            }
            ClipboardOutcome::Denied { reason, .. } => self.reply_error(
                Self::map_clipboard_deny_error(reason),
                CLIPBOARD_ERROR_DETAIL,
            ),
        }
    }

    fn handle_clipboard_clear(
        &mut self,
        session: ServerSessionId,
        target: ObjectId,
        request: Request,
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        if !matches!(request, Request::ClipboardClear { .. }) {
            return self.reply_error(CallError::InvalidArgument, CLIPBOARD_ERROR_DETAIL);
        }
        let step_out = self.step_clipboard(ClipboardInput::ProviderRevoke {
            session: ClipboardSessionKey::new(session.0),
        });
        match step_out {
            ClipboardOutcome::Accepted(outputs) => {
                self.apply_clipboard_quota_deltas(&outputs);
                let neg_out = {
                    let Some(sess) = self.sessions.get_mut(&session) else {
                        return ConformanceStep {
                            reply: None,
                            closed: true,
                        };
                    };
                    sess.negotiator.handle_request(
                        target,
                        request,
                        attached_memory_objects,
                        attached_memory_bytes,
                    )
                };
                match neg_out {
                    DispatchOutcome::Reply {
                        event:
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            },
                        ..
                    } => {
                        // `ProviderRevoked` intentionally does NOT bump `clipboard_generation`
                        // and does NOT clear in-flight `SnapshotData` deliveries, so queued
                        // deliveries complete and forward `CompleteRead` without leaking slots.
                        self.emit_focused_clipboard_offer();
                        let reply = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        ConformanceStep {
                            reply: Some(encode_event_frame(ObjectId::SESSION, &reply)),
                            closed: false,
                        }
                    }
                    other => self.finish_raw_outcome(session, other),
                }
            }
            ClipboardOutcome::Denied { reason, .. } => self.reply_error(
                Self::map_clipboard_deny_error(reason),
                CLIPBOARD_ERROR_DETAIL,
            ),
        }
    }
}

/// Single-session conformance wrapper around [`ServerCore<NoopPolicy>`] used by
/// `kosmo-proto-conformance` (`tests/server_conformance.rs`).
pub struct ConformanceServer {
    core: ServerCore<NoopPolicy>,
    session_id: ServerSessionId,
}

impl ConformanceServer {
    /// Creates a fresh single-session server with `config` and `role`.
    pub fn try_new_session(
        config: ServerConfig,
        role: SessionRole,
    ) -> Result<Self, ServerInitError> {
        let safe_quotas = SessionQuotas {
            max_surfaces: config.quotas.max_surfaces.max(1),
            max_views: config.quotas.max_views.max(1),
            max_buffers: config.quotas.max_buffers.max(1),
            max_buffer_bytes: config.quotas.max_buffer_bytes.max(1),
        };
        let mut safe_cfg = config;
        if safe_cfg.epoch.get() == 0 {
            safe_cfg.epoch = Epoch::new(1);
        }
        safe_cfg.output_width = safe_cfg.output_width.max(1);
        safe_cfg.output_height = safe_cfg.output_height.max(1);

        let peer = PeerId(1);
        let mut policy_table = PolicyTable::new(safe_quotas);
        policy_table.insert(peer, role, Some(safe_quotas));

        let mut core = match ServerCore::new(safe_cfg, 1, &[], policy_table, NoopPolicy) {
            Ok(c) => c,
            Err(_) => {
                let fallback_cfg = ServerConfig::v0_default(Epoch::new(1));
                let mut pt = PolicyTable::new(fallback_cfg.quotas);
                pt.insert(peer, role, Some(fallback_cfg.quotas));
                ServerCore::new(fallback_cfg, 1, &[], pt, NoopPolicy)?
            }
        };
        let session_id = match core.open_session(peer) {
            Ok(id) => id,
            Err(_) => ServerSessionId(1),
        };
        Ok(Self { core, session_id })
    }

    /// Feeds one client wire frame to the session.
    pub fn send_request(
        &mut self,
        frame: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ConformanceStep {
        self.core.send_request(
            self.session_id,
            frame,
            attached_memory_objects,
            attached_memory_bytes,
        )
    }

    /// Pops the next outbound event frame.
    pub fn pop_event(&mut self) -> Option<Vec<u8>> {
        self.core.pop_event(self.session_id)
    }

    /// Number of outbound events waiting in the queue.
    pub fn queued_events(&self) -> usize {
        self.core
            .session(self.session_id)
            .map_or(0, SessionState::queued_events)
    }

    /// Emits a `Session.Ping`.
    pub fn send_ping(&mut self) -> bool {
        self.core.send_ping(self.session_id)
    }

    /// Latches and completes the pending commit on `surface`.
    pub fn latch_and_complete(&mut self, surface: ObjectId) -> bool {
        self.core.latch_and_complete(self.session_id, surface)
    }

    /// Latches `surface` and injects a `BufferFault(72)`.
    pub fn latch_with_fault(&mut self, surface: ObjectId) -> bool {
        self.core.latch_with_fault(self.session_id, surface)
    }

    /// Returns the pending merged damage rectangles for `surface`.
    pub fn pending_surface_damage(&self, surface: ObjectId) -> Option<DamageRectList> {
        self.core
            .session(self.session_id)
            .and_then(|s| s.pending_surface_damage(surface))
    }

    /// Moves focus to `view`.
    pub fn set_focus(&mut self, view: Option<ObjectId>) {
        self.core.set_focus(view.map(|v| (self.session_id, v)));
    }

    /// Delivers a key event to the focused view.
    pub fn send_key(&mut self, key: KeyEvent) {
        self.core.send_key(key);
    }

    /// Queues an `AppView.Configure` (for application views) or reserved
    /// `ShellSurface.Configure` (for shell views) event for `view`.
    pub fn configure_view(&mut self, view: ObjectId, width: u32, height: u32) -> bool {
        self.core
            .configure_view(self.session_id, view, width, height)
    }

    /// Closes the session.
    pub fn close(&mut self) {
        self.core.close_session(self.session_id);
    }

    /// Whether the session is closed.
    pub fn is_closed(&self) -> bool {
        self.core
            .session(self.session_id)
            .is_none_or(SessionState::is_closed)
    }

    /// Count of live child objects (`0` once closed).
    pub fn live_child_objects(&self) -> usize {
        self.core
            .session(self.session_id)
            .map_or(0, SessionState::live_child_objects)
    }

    /// Count of pending buffer-release obligations (`0` once closed).
    pub fn pending_release_obligations(&self) -> usize {
        self.core
            .session(self.session_id)
            .map_or(0, SessionState::pending_release_obligations)
    }

    /// Whether `buffer` is currently `Writable` (considering read-cursor gating).
    pub fn is_buffer_writable(&self, buffer: ObjectId) -> bool {
        self.core.is_buffer_writable(self.session_id, buffer)
    }

    /// Count of queued requests processed so far.
    pub fn queued_request_count(&self) -> u64 {
        self.core
            .session(self.session_id)
            .map_or(0, SessionState::queued_request_count)
    }

    /// Live view count charged to the session.
    pub fn used_view_count(&self) -> u32 {
        self.core.used_view_count(self.session_id)
    }

    /// Live buffer count charged to the session.
    pub fn used_buffer_count(&self) -> u32 {
        self.core.used_buffer_count(self.session_id)
    }

    /// Total buffer bytes (client buffers + private copies) charged to the session.
    pub fn used_buffer_bytes(&self) -> u64 {
        self.core.used_buffer_bytes(self.session_id)
    }

    /// Direct access to the underlying [`ServerCore`].
    pub const fn core(&self) -> &ServerCore<NoopPolicy> {
        &self.core
    }
}

fn encode_event_frame(object: ObjectId, event: &Event) -> Vec<u8> {
    let mut buf = [0u8; MAX_FRAME_V2];
    match encode_event(object, event, &mut buf) {
        Ok(len) => {
            let frame = buf.get(..len).unwrap_or(&[]).to_vec();
            debug_assert!(!frame.is_empty(), "encoded event frame must be non-empty");
            frame
        }
        Err(_) => {
            debug_assert!(false, "encode_event failed for valid server event");
            Vec::new()
        }
    }
}

fn damage_to_list(damage: &Damage) -> DamageRectList {
    let mut list = DamageRectList::new();
    for &rect in damage.rects() {
        let _ = list.push(RawDamageRect::from(rect));
    }
    list
}

fn merge_damage_list(
    desc: BufferDesc,
    old: &DamageRectList,
    new: &DamageRectList,
) -> DamageRectList {
    let mut merged = Damage::new(desc);
    for rect in old.as_slice().iter().chain(new.as_slice().iter()) {
        rect.apply_to(&mut merged);
    }
    damage_to_list(&merged)
}

#[cfg(test)]
mod tests {
    use kosmo_proto::{
        Direction, MAX_FRAME, Message, PROTOCOL_MAJOR, decode_with_interface, encode_message,
    };

    use super::*;

    fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn decode_event(bytes: &[u8]) -> Event {
        let (_, msg) =
            decode_with_interface(bytes, InterfaceId::Session, 1, Direction::Event).unwrap();
        match msg {
            Message::Event(ev) => ev,
            other => panic!("expected Event, got {other:?}"),
        }
    }

    fn established_core() -> (ServerCore<NoopPolicy>, ServerSessionId) {
        let cfg = ServerConfig::v0_default(Epoch::new(1));
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(2), SessionRole::APPLICATION, None);
        let mut core = ServerCore::new(cfg, 8, &[], pt, NoopPolicy).unwrap();
        let sess = core.open_session(PeerId(2)).unwrap();
        let hello = encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        );
        let step = core.send_request(sess, &hello, 0, 0);
        assert!(!step.closed);
        assert!(step.reply.is_some());
        (core, sess)
    }

    #[test]
    fn pending_ping_status_tracks_age_and_clears_on_pong() {
        let (mut core, sess) = established_core();
        assert_eq!(
            core.pending_ping_status(ServerSessionId(999), MonoTime::from_nanos(100)),
            None
        );
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100)),
            Some((0, 0))
        );

        assert!(core.send_ping_at(sess, MonoTime::from_nanos(1_000)));
        let frame = core.pop_event(sess).expect("Ping frame");
        let serial = match decode_event(&frame) {
            Event::Ping { serial } => serial,
            other => panic!("expected Ping, got {other:?}"),
        };

        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(1_000)),
            Some((1, 0))
        );
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(2_000_001_000)),
            Some((1, 2_000_000_000))
        );

        let pong = encode_req(ObjectId::SESSION, Request::Pong { serial });
        let step = core.send_request(sess, &pong, 0, 0);
        assert!(!step.closed);
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(2_500_000_000)),
            Some((0, 0))
        );
    }

    #[test]
    fn pending_ping_status_reports_oldest_unanswered_ping() {
        let (mut core, sess) = established_core();
        assert!(core.send_ping_at(sess, MonoTime::from_nanos(10_000)));
        let first_frame = core.pop_event(sess).expect("first Ping");
        let first_serial = match decode_event(&first_frame) {
            Event::Ping { serial } => serial,
            other => panic!("expected Ping, got {other:?}"),
        };

        assert!(core.send_ping_at(sess, MonoTime::from_nanos(50_000)));
        let _second_frame = core.pop_event(sess).expect("second Ping");

        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100_000)),
            Some((2, 90_000))
        );

        // Answering the oldest ping shifts oldest_age_ns to the second ping.
        let pong = encode_req(
            ObjectId::SESSION,
            Request::Pong {
                serial: first_serial,
            },
        );
        let step = core.send_request(sess, &pong, 0, 0);
        assert!(!step.closed);
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100_000)),
            Some((1, 50_000))
        );

        // Backward-compatible send_ping stamps at MonoTime::ZERO.
        assert!(core.send_ping(sess));
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100_000)),
            Some((2, 50_000))
        );
    }

    #[test]
    fn send_ping_at_enforces_c_e_pending_ping_cap() {
        let (mut core, sess) = established_core();
        let mut first_serial = 0_u32;
        let mut last_serial = 0_u32;
        for i in 0..C_E {
            let t = MonoTime::from_nanos(u64::try_from(i + 1).unwrap() * 1_000);
            assert!(core.send_ping_at(sess, t), "ping {i} must succeed");
            // Simulate a peer that consumes transport events without sending Pong.
            let frame = core.pop_event(sess).expect("ping event enqueued");
            let serial = match decode_event(&frame) {
                Event::Ping { serial } => serial,
                other => panic!("expected Ping, got {other:?}"),
            };
            if i == 0 {
                first_serial = serial;
            }
            last_serial = serial;
        }
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100_000)),
            Some((C_E, 99_000))
        );

        // Once C_E pings are unacknowledged, send_ping_at must fail without
        // enqueuing an event or advancing next_ping_serial.
        assert!(!core.send_ping_at(sess, MonoTime::from_nanos(100_000)));
        assert!(core.pop_event(sess).is_none());
        assert_eq!(
            core.pending_ping_status(sess, MonoTime::from_nanos(100_000)),
            Some((C_E, 99_000))
        );

        // Answering one ping frees a slot and the next ping uses last_serial + 1.
        let pong = encode_req(
            ObjectId::SESSION,
            Request::Pong {
                serial: first_serial,
            },
        );
        assert!(!core.send_request(sess, &pong, 0, 0).closed);
        assert!(core.send_ping_at(sess, MonoTime::from_nanos(200_000)));
        let next_frame = core.pop_event(sess).expect("next ping after pong");
        let next_serial = match decode_event(&next_frame) {
            Event::Ping { serial } => serial,
            other => panic!("expected Ping, got {other:?}"),
        };
        assert_eq!(next_serial, last_serial + 1);
    }

    #[test]
    fn zero_credit_backpressure_does_not_swallow_seq_or_role_violations() {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(2), SessionRole::APPLICATION, None);
        let mut core = ServerCore::new(cfg, 8, &[], pt, NoopPolicy).unwrap();
        let desc =
            kosmo_types::BufferDesc::new(4, 4, 16, kosmo_types::PixelFormat::Xrgb8888).unwrap();

        let assert_state_violation = |core: &mut ServerCore<NoopPolicy>,
                                      sess: ServerSessionId,
                                      step: ConformanceStep,
                                      label: &str| {
            assert!(step.closed, "{label}: must close session");
            let mut found = None;
            if let Some(reply) = step.reply
                && let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                    decode_with_interface(&reply, InterfaceId::Session, 2, Direction::Event)
            {
                found = Some(reason);
            }
            while found.is_none() {
                let Some(frame) = core.pop_event(sess) else {
                    break;
                };
                if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                    decode_with_interface(&frame, InterfaceId::Session, 2, Direction::Event)
                {
                    found = Some(reason);
                }
            }
            assert_eq!(
                found,
                Some(ViolationReason::StateViolation),
                "{label}: must emit Event::Violation(StateViolation)"
            );
        };

        // Case 1: Surface without an AppView role (`NoRole`) + zero live frame credits
        // must fail with ViolationReason::StateViolation rather than Discarded backpressure.
        let s_role = core.open_session(PeerId(2)).unwrap();
        let hello_v2 = encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            },
        );
        assert!(!core.send_request(s_role, &hello_v2, 0, 0).closed);
        let surf_id = ObjectId::new(10).unwrap();
        let fc_id = ObjectId::new(11).unwrap();
        let buf_id = ObjectId::new(12).unwrap();
        assert!(
            !core
                .send_request(
                    s_role,
                    &encode_req(
                        ObjectId::SESSION,
                        Request::CreateSurface {
                            queued_before: 0,
                            new_id: surf_id,
                            version: 2,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        // Bind session-wide FrameCredit with 0 credits granted (live credit-paced, balance = 0)
        // so `surface_has_live_frame_credit(surf_id)` is true while `surf_id` still has `NoRole`.
        assert!(
            !core
                .send_request(
                    s_role,
                    &encode_req(
                        ObjectId::SESSION,
                        Request::Bind {
                            queued_before: 0,
                            interface: kosmo_proto::InterfaceId::FrameCredit.number(),
                            new_id: fc_id,
                            version: 1,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        assert!(
            !core
                .send_request(
                    s_role,
                    &encode_req(
                        ObjectId::SESSION,
                        Request::CreateBuffer {
                            queued_before: 0,
                            new_id: buf_id,
                            version: 1,
                            width: desc.width(),
                            height: desc.height(),
                            stride: desc.stride(),
                            format: kosmo_types::PixelFormat::Xrgb8888,
                        },
                    ),
                    1,
                    usize::try_from(desc.byte_len()).unwrap(),
                )
                .closed
        );
        assert_eq!(
            core.sessions
                .get(&s_role)
                .expect("s_role live")
                .surface_frame_credits(surf_id),
            0
        );
        let commit_no_role = encode_req(
            surf_id,
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: buf_id,
                damage: kosmo_proto::DamageRectList::new(),
                trace: 0,
            },
        );
        let step_no_role = core.send_request(s_role, &commit_no_role, 0, 0);
        assert_state_violation(
            &mut core,
            s_role,
            step_no_role,
            "SurfaceCommit on NoRole surface with zero credits",
        );

        // Case 2: Surface with AppView role, first commit seq=1 accepted, then zero credits
        // left and client sends non-increasing seq=1 -> must emit StateViolation, not Discarded.
        let s_seq = core.open_session(PeerId(2)).unwrap();
        assert!(!core.send_request(s_seq, &hello_v2, 0, 0).closed);
        let surf2 = ObjectId::new(20).unwrap();
        let view2 = ObjectId::new(21).unwrap();
        let buf2a = ObjectId::new(22).unwrap();
        let buf2b = ObjectId::new(23).unwrap();
        let fc2 = ObjectId::new(24).unwrap();
        assert!(
            !core
                .send_request(
                    s_seq,
                    &encode_req(
                        ObjectId::SESSION,
                        Request::CreateSurface {
                            queued_before: 0,
                            new_id: surf2,
                            version: 2,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        assert!(
            !core
                .send_request(
                    s_seq,
                    &encode_req(
                        ObjectId::SESSION,
                        Request::CreateAppView {
                            queued_before: 0,
                            new_id: view2,
                            version: 1,
                            surface: surf2,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        for &bid in &[buf2a, buf2b] {
            assert!(
                !core
                    .send_request(
                        s_seq,
                        &encode_req(
                            ObjectId::SESSION,
                            Request::CreateBuffer {
                                queued_before: 0,
                                new_id: bid,
                                version: 1,
                                width: desc.width(),
                                height: desc.height(),
                                stride: desc.stride(),
                                format: kosmo_types::PixelFormat::Xrgb8888,
                            },
                        ),
                        1,
                        usize::try_from(desc.byte_len()).unwrap(),
                    )
                    .closed
            );
        }
        // Commit seq=1 before attaching FrameCredit so last_seq becomes 1.
        assert!(
            !core
                .send_request(
                    s_seq,
                    &encode_req(
                        surf2,
                        Request::SurfaceCommitV2 {
                            seq: 1,
                            buffer: buf2a,
                            damage: kosmo_proto::DamageRectList::new(),
                            trace: 0,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        // Attach FrameCredit with 0 credits remaining (1 one-way SurfaceCommitV2 preceded this call).
        assert!(
            !core
                .send_request(
                    s_seq,
                    &encode_req(
                        surf2,
                        Request::SurfaceRequestFrame {
                            queued_before: 1,
                            new_id: fc2,
                            version: 1,
                        },
                    ),
                    0,
                    0,
                )
                .closed
        );
        // Re-committing with seq=1 (<= last_seq) on writable buf2b must fail with StateViolation.
        assert_eq!(
            core.sessions
                .get(&s_seq)
                .expect("s_seq live")
                .surface_frame_credits(surf2),
            0
        );
        let step_seq = core.send_request(
            s_seq,
            &encode_req(
                surf2,
                Request::SurfaceCommitV2 {
                    seq: 1,
                    buffer: buf2b,
                    damage: kosmo_proto::DamageRectList::new(),
                    trace: 0,
                },
            ),
            0,
            0,
        );
        assert_state_violation(
            &mut core,
            s_seq,
            step_seq,
            "SurfaceCommit with seq <= last_seq under zero credits",
        );
    }
}
