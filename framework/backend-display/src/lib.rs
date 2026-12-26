//! The display server backend of kosmo's platform interface: implements the
//! [`kosmo_platform`] traits by driving [`ClientSession`] over any
//! [`ClientTransport`].
//!
//! - [`DisplayBackend::from_transport`] wraps any [`ClientTransport`] (such as
//!   the deterministic in-process [`ChannelTransport`](kosmo_client::ChannelTransport)
//!   or a connected [`HostClientTransport`]),
//!   performs the `Session.Hello` / `Welcome` handshake, and binds `Seat` and
//!   `Keyboard` when advertised by the server.
//! - On Linux and macOS, [`DisplayBackend::connect`] opens a
//!   [`HostClientTransport`] to a display
//!   server Unix domain socket and injects the caller's monotonic clock.
//! - Surface creation allocates shared memory via `ClientTransport::create_memory`,
//!   creates the wire `Buffer`, `Surface`, and `AppView` objects, and assigns a
//!   monotonic [`SurfaceId`] starting from `1`.
//! - [`Presenter::buffer`] lends the writable shared-memory slice directly while
//!   the buffer is not in flight; [`Presenter::present`] sends `Surface.Commit`
//!   with the validated damage rectangles and holds the buffer [`PlatformError::Busy`]
//!   until [`EventSource::wait`] delivers [`PlatformEvent::Released`].
//! - [`EventSource::wait`] drains and translates wire `Configure`,
//!   `Buffer.Released`, `Keyboard.Enter`, `Keyboard.Leave`, and `Keyboard.Key`
//!   events (carrying the active epoch and focus generation as [`Stamp`]),
//!   turns `Keyboard.Overflow` into a `FocusOut` and a redraw of every surface,
//!   enforces `MAX_EVENTS_PER_WAIT`, automatically reconnects via
//!   [`DisplayBackend::reconnect`] on `Session.Lost` or transport closure when
//!   a reconnect factory is configured (emitting [`PlatformEvent::SurfaceLost`]
//!   for rebuild), and maps unconfigured or exhausted disconnects to
//!   [`PlatformError::Disconnected`].
//! - [`AccessibilitySink`] tracks and validates each surface's
//!   [`AccessibilityTree`] locally, enforcing the whole-first-update and
//!   `MAX_A11Y_NODES` contracts.
//! - With the feature `test-hooks` (enabled only in test builds), it implements
//!   `kosmo_platform::PlatformTestHooks` so the platform
//!   conformance suite runs unchanged against [`DisplayBackend`].

#![forbid(unsafe_code)]

#[cfg(feature = "test-hooks")]
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kosmo_client::{
    ClientError, ClientEvent, ClientSession, ClientTransport, ReconnectLoop, ReconnectOutcome,
    ReconnectPolicy, ShellExtensionEvent, TransportError, WaitEnd as ClientWaitEnd, WelcomeInfo,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use kosmo_client::{HostClientTransport, host_backoff_wait};
use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{
    AccessibilitySink, AccessibilityTree, Capabilities, ClipboardData, ClipboardPort,
    ClipboardSnapshot, Clock, EventSource, FrameHint, MAX_EVENTS_PER_WAIT, MAX_RECTS_PER_PRESENT,
    MAX_SURFACES, PixelBufferMut, Platform, PlatformCaps, PlatformError, PlatformEvent,
    PresentationOutcome, Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort,
    SurfaceRequest, SurfaceRole, WaitEnd, validate_clipboard_type,
};
#[cfg(feature = "test-hooks")]
use kosmo_platform::{FaultPort, MAX_INJECTED, PlatformTestHooks, ReadBack};
use kosmo_proto::{
    CallError, DamageRectList, InterfaceId, ObjectId, RawDamageRect, ReplyStatus, ShellLayer,
    ShellSurfaceRole,
};
use kosmo_types::{BufferDesc, DamageRect, Epoch, MAX_BUFFER_BYTES, MonoTime, PixelFormat};

const PROTOCOL_SESSION_VERSION: u32 = 2;
const MAX_LOCAL_FRAME_CREDITS: u32 = 2;
const FALLBACK_FRAME_INTERVAL_NS: u64 = 16_666_667;
/// The commit number of a `Discarded` that is about no one commit. A surface
/// numbers its commits from 1.
const NO_COMMIT: u64 = 0;

const CANONICAL_FORMATS: [PixelFormat; 4] = [
    PixelFormat::Rgba8Premul,
    PixelFormat::Xrgb8888,
    PixelFormat::Rgb565,
    PixelFormat::Argb8888Premul,
];

enum ClockSource {
    Injected(Box<dyn Fn() -> MonoTime + Send>),
    Virtual(Arc<AtomicU64>),
}

impl ClockSource {
    fn now(&self) -> MonoTime {
        match self {
            Self::Injected(f) => f(),
            Self::Virtual(atom) => MonoTime::from_nanos(atom.load(Ordering::Relaxed)),
        }
    }

    #[cfg(feature = "test-hooks")]
    fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
        if time < self.now() {
            return Err(PlatformError::InvalidArgument);
        }
        match self {
            Self::Virtual(atom) => {
                atom.store(time.as_nanos(), Ordering::Relaxed);
            }
            Self::Injected(_) => {
                *self = Self::Virtual(Arc::new(AtomicU64::new(time.as_nanos())));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    #[cfg(feature = "test-hooks")]
    Injected,
    Server(SurfaceId),
    Release(SurfaceId),
    Frame(SurfaceId),
    SurfaceLost(SurfaceId),
    CapsChanged,
}

type TransportConnector<T> = Box<dyn FnMut() -> Result<T, TransportError> + Send>;
type BackoffWaiter = Box<dyn FnMut(u64) + Send>;

#[derive(Debug)]
struct Queued {
    event: PlatformEvent,
    origin: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WireViewKind {
    AppView(ObjectId),
    Popup(ObjectId),
    ShellOverlay(ObjectId),
}

struct DisplaySurface {
    surface_obj: ObjectId,
    view_kind: WireViewKind,
    role: SurfaceRole,
    parent: Option<SurfaceId>,
    buffer_obj: ObjectId,
    desc: BufferDesc,
    in_flight: bool,
    release_queued: bool,
    close_queued: bool,
    view_destroyed: bool,
    surface_destroyed: bool,
    frame_credit_obj: Option<ObjectId>,
    local_credits: u32,
    local_emit_budget: u32,
    last_credit_hint: Option<FrameHint>,
    frame_requested: bool,
    frame_pending_in_queue: bool,
    last_frame_target: MonoTime,
    last_input_trace: Option<u64>,
    /// The number of its next commit in `PlatformEvent::PresentationFeedback`,
    /// from 1. The wire numbers the commits of the whole session instead.
    next_commit_seq: u64,
    /// The feedback objects without an answer, by the surface's own number of
    /// their commit.
    pending_feedbacks: BTreeMap<u64, ObjectId>,
    tree: Option<AccessibilityTree>,
    #[cfg(feature = "test-hooks")]
    presented: Option<(Vec<u8>, Vec<DamageRect>)>,
}

/// Display server backend implementing [`kosmo_platform`] traits over [`ClientTransport`].
pub struct DisplayBackend<T: ClientTransport> {
    session: ClientSession<T>,
    reconnect_loop: ReconnectLoop,
    connector: Option<TransportConnector<T>>,
    backoff_waiter: BackoffWaiter,
    caps: PlatformCaps,
    resources: BTreeMap<ResourceId, Vec<u8>>,
    clock: ClockSource,
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    output_global: Option<ObjectId>,
    output_updates_subscribed: bool,
    primary_seed_pending: bool,
    known_outputs: BTreeMap<u32, kosmo_platform::PixelSize>,
    staged_output_updates: BTreeMap<u32, Option<kosmo_platform::PixelSize>>,
    caps_changed_delivered: u64,
    clipboard: Option<ObjectId>,
    shell_manager: Option<ObjectId>,
    focused_surface: Option<SurfaceId>,
    /// The surface and stamp of the latest `Keyboard.Enter` that no
    /// `Keyboard.Leave` has followed on the wire. `focused_surface` is what
    /// `wait` has told the caller, so it lags behind by the queued events.
    entered: Option<(SurfaceId, Stamp)>,
    last_input_trace: u64,
    clipboard_offer: Option<(u64, Vec<String>)>,
    surfaces: BTreeMap<SurfaceId, DisplaySurface>,
    lost_surfaces: BTreeSet<SurfaceId>,
    surface_by_obj: BTreeMap<ObjectId, SurfaceId>,
    surface_by_view: BTreeMap<ObjectId, SurfaceId>,
    surface_by_popup: BTreeMap<ObjectId, SurfaceId>,
    surface_by_shell_surface: BTreeMap<ObjectId, SurfaceId>,
    surface_by_buffer: BTreeMap<ObjectId, SurfaceId>,
    surface_by_credit: BTreeMap<ObjectId, SurfaceId>,
    /// The surface of a feedback object and its own number of the commit.
    surface_by_feedback: BTreeMap<ObjectId, (SurfaceId, u64)>,
    retired_buffers: BTreeSet<ObjectId>,
    next_surface: u32,
    queue: VecDeque<Queued>,
    #[cfg(feature = "test-hooks")]
    injected: usize,
    session_lost_received: bool,
    peer_closed: bool,
    shut_down: bool,
    #[cfg(feature = "test-hooks")]
    faults: BTreeMap<FaultPort, PlatformError>,
    #[cfg(feature = "test-hooks")]
    resource_fault: Cell<Option<PlatformError>>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl DisplayBackend<HostClientTransport> {
    /// Connects to a display server at `socket_path` via [`HostClientTransport`],
    /// sharing `clock` between the transport and [`Clock::now`], and configures
    /// default reconnect retries ([`ReconnectPolicy::host_default`], bounded
    /// within `<= 400 ms` total backoff) on the same socket path.
    pub fn connect(
        socket_path: &str,
        clock: impl Fn() -> MonoTime + Send + Sync + 'static,
        resources: BTreeMap<ResourceId, Vec<u8>>,
    ) -> Result<Self, PlatformError> {
        let shared = Arc::new(clock);
        let transport_clock = Arc::clone(&shared);
        let transport = HostClientTransport::connect(socket_path, move || transport_clock())
            .map_err(|_| PlatformError::Disconnected)?;
        let owned_path = socket_path.to_owned();
        let reconnect_clock = Arc::clone(&shared);
        Self::from_transport_with_reconnect(
            transport,
            move || shared(),
            resources,
            ReconnectPolicy::host_default(),
            move || {
                let c = Arc::clone(&reconnect_clock);
                HostClientTransport::connect(&owned_path, move || c())
                    .map_err(|_| TransportError::Closed)
            },
            host_backoff_wait,
        )
    }
}

impl<T: ClientTransport> DisplayBackend<T> {
    /// Constructs a [`DisplayBackend`] over an already-connected `transport` with an
    /// injected monotonic clock and read-only resource table.
    pub fn from_transport(
        transport: T,
        clock: impl Fn() -> MonoTime + Send + 'static,
        resources: BTreeMap<ResourceId, Vec<u8>>,
    ) -> Result<Self, PlatformError> {
        Self::init(
            transport,
            ClockSource::Injected(Box::new(clock)),
            resources,
            ReconnectPolicy::host_default(),
            None,
            Box::new(|_| {}),
        )
    }

    /// Constructs a [`DisplayBackend`] over `transport` backed by a shared nanosecond
    /// virtual clock (`Arc<AtomicU64>`).
    pub fn from_transport_with_virtual_clock(
        transport: T,
        clock: Arc<AtomicU64>,
        resources: BTreeMap<ResourceId, Vec<u8>>,
    ) -> Result<Self, PlatformError> {
        Self::init(
            transport,
            ClockSource::Virtual(clock),
            resources,
            ReconnectPolicy::host_default(),
            None,
            Box::new(|_| {}),
        )
    }

    /// Constructs a [`DisplayBackend`] over `transport` with an external reconnect
    /// transport factory closure, deterministic backoff [`ReconnectPolicy`], and
    /// injected backoff waiter callback.
    pub fn from_transport_with_reconnect(
        transport: T,
        clock: impl Fn() -> MonoTime + Send + 'static,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        policy: ReconnectPolicy,
        connector: impl FnMut() -> Result<T, TransportError> + Send + 'static,
        wait: impl FnMut(u64) + Send + 'static,
    ) -> Result<Self, PlatformError> {
        Self::init(
            transport,
            ClockSource::Injected(Box::new(clock)),
            resources,
            policy,
            Some(Box::new(connector)),
            Box::new(wait),
        )
    }

    /// Constructs a [`DisplayBackend`] over `transport` backed by a shared nanosecond
    /// virtual clock (`Arc<AtomicU64>`) with an external reconnect transport factory
    /// closure, deterministic backoff [`ReconnectPolicy`], and injected backoff waiter.
    pub fn from_transport_with_virtual_clock_and_reconnect(
        transport: T,
        clock: Arc<AtomicU64>,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        policy: ReconnectPolicy,
        connector: impl FnMut() -> Result<T, TransportError> + Send + 'static,
        wait: impl FnMut(u64) + Send + 'static,
    ) -> Result<Self, PlatformError> {
        Self::init(
            transport,
            ClockSource::Virtual(clock),
            resources,
            policy,
            Some(Box::new(connector)),
            Box::new(wait),
        )
    }

    fn init(
        transport: T,
        clock: ClockSource,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        policy: ReconnectPolicy,
        connector: Option<TransportConnector<T>>,
        backoff_waiter: BackoffWaiter,
    ) -> Result<Self, PlatformError> {
        let mut session = ClientSession::connect(transport, PROTOCOL_SESSION_VERSION, None)
            .map_err(map_client_error)?;
        let (caps, seat, keyboard, shell_manager) = setup_session_globals(&mut session)?;
        let reconnect_loop = ReconnectLoop::new(
            session.welcome().epoch,
            PROTOCOL_SESSION_VERSION,
            session.next_id(),
            policy,
        );

        Ok(Self {
            session,
            reconnect_loop,
            connector,
            backoff_waiter,
            caps,
            resources,
            clock,
            seat,
            keyboard,
            output_global: None,
            output_updates_subscribed: false,
            primary_seed_pending: false,
            known_outputs: BTreeMap::new(),
            staged_output_updates: BTreeMap::new(),
            caps_changed_delivered: 0,
            clipboard: None,
            shell_manager,
            focused_surface: None,
            entered: None,
            last_input_trace: 0,
            clipboard_offer: None,
            surfaces: BTreeMap::new(),
            lost_surfaces: BTreeSet::new(),
            surface_by_obj: BTreeMap::new(),
            surface_by_view: BTreeMap::new(),
            surface_by_popup: BTreeMap::new(),
            surface_by_shell_surface: BTreeMap::new(),
            surface_by_buffer: BTreeMap::new(),
            surface_by_credit: BTreeMap::new(),
            surface_by_feedback: BTreeMap::new(),
            retired_buffers: BTreeSet::new(),
            next_surface: 1,
            queue: VecDeque::new(),
            #[cfg(feature = "test-hooks")]
            injected: 0,
            session_lost_received: false,
            peer_closed: false,
            shut_down: false,
            #[cfg(feature = "test-hooks")]
            faults: BTreeMap::new(),
            #[cfg(feature = "test-hooks")]
            resource_fault: Cell::new(None),
        })
    }

    /// Borrows the underlying [`ClientSession`].
    pub const fn session(&self) -> &ClientSession<T> {
        &self.session
    }

    /// Returns negotiated [`WelcomeInfo`] from the server handshake.
    pub const fn welcome(&self) -> &WelcomeInfo {
        self.session.welcome()
    }

    /// Active server display epoch of the current session.
    pub const fn current_epoch(&self) -> Epoch {
        self.session.welcome().epoch
    }

    /// Number of successful server reconnects completed by this backend.
    pub const fn reconnect_count(&self) -> u32 {
        self.reconnect_loop.restart_count()
    }

    /// Number of live surfaces currently tracked on the active session.
    pub fn live_surface_count(&self) -> usize {
        self.surfaces.len()
    }

    /// Number of live client shared-memory buffers held by the active session.
    pub fn live_buffer_count(&self) -> usize {
        self.session.live_buffer_count()
    }

    /// Number of retired buffers awaiting `Buffer.Released` on the active session.
    pub fn retired_buffer_count(&self) -> usize {
        self.retired_buffers.len()
    }

    /// Number of unretired `PresentationFeedback` objects currently tracked across surfaces.
    pub fn pending_feedback_count(&self) -> usize {
        self.surface_by_feedback.len()
    }

    /// Number of [`PlatformEvent::CapsChanged`] events delivered through [`EventSource::wait`].
    pub const fn caps_changed_delivered(&self) -> u64 {
        self.caps_changed_delivered
    }

    /// Number of live logical outputs currently tracked by the active `Output` subscription.
    pub fn known_output_count(&self) -> usize {
        self.known_outputs.len()
    }

    /// Offered MIME type tags cached from the server's latest
    /// `Clipboard.OfferAvailable` while a surface on this backend holds focus.
    ///
    /// Returns an empty slice when no surface is focused or the clipboard is empty.
    pub fn clipboard_offer_types(&self) -> &[String] {
        if self.focused_surface.is_none() {
            return &[];
        }
        self.clipboard_offer
            .as_ref()
            .map_or(&[], |(_, types)| types.as_slice())
    }

    /// Subscribes to dynamic logical output capability updates
    /// ([`PlatformEvent::CapsChanged`]) by binding `InterfaceId::Output` v1.
    ///
    /// Idempotent while already subscribed on the active session, re-subscribes
    /// automatically across [`Self::reconnect`], returns
    /// [`PlatformError::Unsupported`] on peers that do not advertise
    /// `InterfaceId::Output` (keeping the session live), and returns
    /// [`PlatformError::Disconnected`] after [`Platform::shutdown`] or transport
    /// closure.
    pub fn subscribe_output_updates(&mut self) -> Result<(), PlatformError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-backend-display::subscribe_output_updates");
        self.live()?;
        if self.output_global.is_some() {
            return Ok(());
        }
        if self.session.welcome().has_output().is_none() {
            return Err(PlatformError::Unsupported);
        }
        let obj = match self.session.bind_output(None) {
            Ok(id) => id,
            Err(err) => {
                let mapped = self.handle_session_err(err);
                if mapped == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                    if self.output_global.is_some() {
                        return Ok(());
                    }
                    if self.session.welcome().has_output().is_none() {
                        return Err(PlatformError::Unsupported);
                    }
                    self.session
                        .bind_output(None)
                        .map_err(|e| self.handle_session_err(e))?
                } else {
                    return Err(mapped);
                }
            }
        };
        self.output_global = Some(obj);
        self.output_updates_subscribed = true;
        self.known_outputs.clear();
        self.known_outputs.insert(0, self.caps.output());
        self.primary_seed_pending = true;
        self.staged_output_updates.clear();
        Ok(())
    }

    /// Reconnects to the display server via the configured transport factory
    /// closure, advancing to a strictly newer server epoch with non-regressing
    /// client object identifiers, rebinding `Seat`/`Keyboard`, silently
    /// refreshing `caps()`, clearing all stale objects and non-`SurfaceLost`
    /// queued events, and enqueuing [`PlatformEvent::SurfaceLost`] for every
    /// surface that was live prior to reconnect (as well as preserving any
    /// still-undelivered `SurfaceLost` from an earlier reconnect with the new
    /// epoch).
    ///
    /// Returns [`PlatformError::Disconnected`] without poisoning a healthy
    /// session if [`Platform::shutdown`] has been called, no reconnect factory
    /// was configured, or the active session is still open and has not
    /// received `Session.Lost`. If the `Hello` / `Welcome` handshake succeeds
    /// and a subsequent setup step fails, that attempt still counts against the
    /// reconnect loop's restart limit.
    pub fn reconnect(&mut self) -> Result<(), PlatformError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-backend-display::reconnect");

        if self.shut_down {
            return Err(PlatformError::Disconnected);
        }
        if self.connector.is_none() {
            return Err(PlatformError::Disconnected);
        }
        // Probe the transport non-blockingly so explicit callers invoking
        // `reconnect()` right after a server crash detect EOF / `Session.Lost`,
        // while calls on a genuinely healthy live session return `Disconnected`
        // without poisoning `peer_closed` or opening spurious connections.
        if !self.peer_closed && !self.session_lost_received && !self.session.is_closed() {
            let _ = self.drain_wire_nonblocking();
        }
        if !self.peer_closed && !self.session_lost_received && !self.session.is_closed() {
            return Err(PlatformError::Disconnected);
        }
        let Some(connector) = self.connector.as_mut() else {
            return Err(PlatformError::Disconnected);
        };

        let clock = &self.clock;
        let waiter = &mut self.backoff_waiter;
        let outcome = match self.reconnect_loop.reconnect_from(
            &self.session,
            connector,
            || clock.now(),
            waiter,
        ) {
            Ok(outcome) => outcome,
            Err(_) => {
                self.peer_closed = true;
                return Err(PlatformError::Disconnected);
            }
        };

        let ReconnectOutcome {
            session: mut new_session,
            new_epoch,
            ..
        } = outcome;

        let (new_caps, new_seat, new_keyboard, new_shell_manager) =
            match setup_session_globals(&mut new_session) {
                Ok(setup) => setup,
                Err(err) => {
                    self.reconnect_loop.sync_from_session(&new_session);
                    self.peer_closed = true;
                    return Err(err);
                }
            };
        let new_output_global =
            if self.output_updates_subscribed && new_session.welcome().has_output().is_some() {
                match new_session.bind_output(None) {
                    Ok(id) => Some(id),
                    Err(err) => {
                        self.reconnect_loop.sync_from_session(&new_session);
                        self.peer_closed = true;
                        return Err(map_client_error(err));
                    }
                }
            } else {
                None
            };
        self.reconnect_loop.sync_from_session(&new_session);

        // Preserve both currently live surfaces AND any still-undelivered
        // `SurfaceLost` handles from an earlier mid-round reconnect so a second
        // crash before `wait()` never drops `SurfaceLost`.
        let mut lost_to_deliver: BTreeSet<SurfaceId> = self.surfaces.keys().copied().collect();
        for queued in &self.queue {
            if let Origin::SurfaceLost(sid) = queued.origin {
                lost_to_deliver.insert(sid);
            }
        }

        // Dropping the previous `ClientSession` immediately unmaps all prior-epoch
        // client shared-memory buffer mappings.
        self.session = new_session;
        self.caps = new_caps;
        self.seat = new_seat;
        self.keyboard = new_keyboard;
        self.output_global = new_output_global;
        self.known_outputs.clear();
        if new_output_global.is_some() {
            self.known_outputs.insert(0, new_caps.output());
            self.primary_seed_pending = true;
        } else {
            self.primary_seed_pending = false;
        }
        self.staged_output_updates.clear();
        self.clipboard = None;
        self.shell_manager = new_shell_manager;
        self.focused_surface = None;
        self.entered = None;
        self.last_input_trace = 0;
        self.clipboard_offer = None;
        self.surfaces.clear();
        self.surface_by_obj.clear();
        self.surface_by_view.clear();
        self.surface_by_popup.clear();
        self.surface_by_shell_surface.clear();
        self.surface_by_buffer.clear();
        self.surface_by_credit.clear();
        self.surface_by_feedback.clear();
        self.retired_buffers.clear();
        self.queue.clear();
        #[cfg(feature = "test-hooks")]
        {
            self.injected = 0;
        }
        self.session_lost_received = false;
        self.peer_closed = false;

        for sid in lost_to_deliver {
            self.lost_surfaces.insert(sid);
            self.queue.push_back(Queued {
                event: PlatformEvent::SurfaceLost {
                    surface: sid,
                    new_epoch,
                },
                origin: Origin::SurfaceLost(sid),
            });
        }
        Ok(())
    }

    fn live(&self) -> Result<(), PlatformError> {
        if self.shut_down || self.peer_closed {
            Err(PlatformError::Disconnected)
        } else {
            Ok(())
        }
    }

    #[cfg(feature = "test-hooks")]
    fn fault(&mut self, port: FaultPort) -> Result<(), PlatformError> {
        self.faults.remove(&port).map_or(Ok(()), Err)
    }

    fn handle_session_err(&mut self, err: ClientError) -> PlatformError {
        let mapped = map_client_error(err);
        if mapped == PlatformError::Disconnected {
            self.peer_closed = true;
        }
        mapped
    }

    fn handle_clipboard_err(&mut self, err: ClientError) -> PlatformError {
        if matches!(
            err,
            ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::PermissionDenied),
                ..
            }
        ) {
            return PlatformError::InvalidArgument;
        }
        self.handle_session_err(err)
    }

    /// Pure local check verifying that the negotiated session supports `Clipboard` v1.
    fn require_clipboard_supported(&self) -> Result<(), PlatformError> {
        if self.session.welcome().session_version < 2
            || self.session.welcome().has_clipboard().is_none()
        {
            return Err(PlatformError::Unsupported);
        }
        Ok(())
    }

    /// Binds the singleton `Clipboard` global on `Session` v2+ when advertised,
    /// returning `PlatformError::Unsupported` on `Session` v1 peers.
    ///
    /// Deferred until first surface creation (or first validated `ClipboardPort`
    /// call) so initial session setup preserves the baseline
    /// `Seat`/`Keyboard`/`Buffer` client object ID layout while still ensuring
    /// `Clipboard.OfferAvailable` arrives immediately upon focus.
    fn ensure_clipboard_bound(&mut self) -> Result<ObjectId, PlatformError> {
        if let Some(clip) = self.clipboard {
            return Ok(clip);
        }
        self.require_clipboard_supported()?;
        let clip = self
            .session
            .bind_clipboard(None)
            .map_err(|err| self.handle_clipboard_err(err))?;
        self.clipboard = Some(clip);
        Ok(clip)
    }

    fn collect_descendant_popups(&self, ancestor: SurfaceId) -> Vec<SurfaceId> {
        let mut children: Vec<(usize, SurfaceId)> = Vec::new();
        for (&sid, entry) in &self.surfaces {
            if !matches!(entry.role, SurfaceRole::Popup { .. }) {
                continue;
            }
            let mut cur = entry.parent;
            for depth in 1..=MAX_SURFACES {
                let Some(parent_id) = cur else {
                    break;
                };
                if parent_id == ancestor {
                    children.push((depth, sid));
                    break;
                }
                let Some(parent_entry) = self.surfaces.get(&parent_id) else {
                    break;
                };
                if !matches!(parent_entry.role, SurfaceRole::Popup { .. }) {
                    break;
                }
                cur = parent_entry.parent;
            }
        }
        // Deepest descendants first, deterministic SurfaceId tie-break.
        children.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        children.into_iter().map(|(_, sid)| sid).collect()
    }

    fn translate_session_events(&mut self) {
        while let Some(ev) = self.session.pop_event() {
            match ev {
                ClientEvent::Configure {
                    view,
                    width,
                    height,
                } => {
                    while let Some(serial) = self.session.take_configure_serial(view) {
                        if !self.peer_closed {
                            let _ = self.session.ack_configure(view, serial);
                        }
                    }
                    if let Some(&surface) = self.surface_by_view.get(&view)
                        && let Some(size) = kosmo_platform::PixelSize::new(width, height)
                    {
                        self.queue.push_back(Queued {
                            event: PlatformEvent::Configure { surface, size },
                            origin: Origin::Server(surface),
                        });
                    }
                }
                ClientEvent::PopupConfigure {
                    popup,
                    width,
                    height,
                    ..
                } => {
                    if let Some(&surface) = self.surface_by_popup.get(&popup)
                        && let Some(size) = kosmo_platform::PixelSize::new(width, height)
                    {
                        self.queue.push_back(Queued {
                            event: PlatformEvent::Configure { surface, size },
                            origin: Origin::Server(surface),
                        });
                    }
                }
                ClientEvent::PopupDismissed { popup } => {
                    if let Some(&surface) = self.surface_by_popup.get(&popup)
                        && let Some(entry) = self.surfaces.get_mut(&surface)
                        && !entry.close_queued
                    {
                        entry.close_queued = true;
                        self.queue.push_back(Queued {
                            event: PlatformEvent::SurfaceClosed { surface },
                            origin: Origin::Server(surface),
                        });
                    }
                }
                ClientEvent::BufferReleased { buffer, .. } => {
                    if !self.retired_buffers.contains(&buffer)
                        && let Some(&surface) = self.surface_by_buffer.get(&buffer)
                    {
                        self.queue.push_back(Queued {
                            event: PlatformEvent::Released { surface },
                            origin: Origin::Release(surface),
                        });
                        // If a paced frame request was deferred while `in_flight == true`
                        // and local mirrored credits are positive, grant 1 local emit permit
                        // and queue `Frame` strictly after `Released`.
                        let now = self.clock.now();
                        if let Some(entry) = self.surfaces.get_mut(&surface) {
                            entry.release_queued = true;
                            if entry.local_credits > 0 {
                                entry.local_emit_budget = 1;
                                if entry.frame_requested && !entry.frame_pending_in_queue {
                                    let interval_ns = entry
                                        .last_credit_hint
                                        .map_or(FALLBACK_FRAME_INTERVAL_NS, |h| h.interval_ns);
                                    let step_ns = if interval_ns > 0 {
                                        interval_ns
                                    } else {
                                        FALLBACK_FRAME_INTERVAL_NS
                                    };
                                    let target = now
                                        .saturating_add_nanos(step_ns)
                                        .max(entry.last_frame_target);
                                    entry.last_frame_target = target;
                                    entry.frame_requested = false;
                                    entry.frame_pending_in_queue = true;
                                    entry.local_emit_budget = 0;
                                    self.queue.push_back(Queued {
                                        event: PlatformEvent::Frame {
                                            surface,
                                            hint: FrameHint {
                                                target_time: target,
                                                interval_ns,
                                            },
                                        },
                                        origin: Origin::Frame(surface),
                                    });
                                }
                            }
                        }
                    }
                }
                ClientEvent::KeyboardEnter {
                    surface,
                    epoch,
                    focus_gen,
                } => {
                    if let Some(&sid) = self.surface_by_obj.get(&surface) {
                        let stamp = Stamp::new(epoch, focus_gen);
                        self.entered = Some((sid, stamp));
                        self.queue.push_back(Queued {
                            event: PlatformEvent::FocusIn {
                                surface: sid,
                                stamp,
                            },
                            origin: Origin::Server(sid),
                        });
                    }
                }
                ClientEvent::KeyboardLeave {
                    surface,
                    epoch,
                    focus_gen,
                } => {
                    self.clipboard_offer = None;
                    if let Some(&sid) = self.surface_by_obj.get(&surface) {
                        let stamp = Stamp::new(epoch, focus_gen);
                        if self.entered == Some((sid, stamp)) {
                            self.entered = None;
                        }
                        self.queue.push_back(Queued {
                            event: PlatformEvent::FocusOut {
                                surface: sid,
                                stamp,
                            },
                            origin: Origin::Server(sid),
                        });
                    }
                }
                ClientEvent::KeyboardKey {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                } => {
                    if let Some(&sid) = self.surface_by_obj.get(&surface) {
                        self.queue.push_back(Queued {
                            event: PlatformEvent::Key {
                                surface: sid,
                                stamp: Stamp::new(epoch, focus_gen),
                                event,
                            },
                            origin: Origin::Server(sid),
                        });
                    }
                }
                ClientEvent::KeyboardKeyV2 {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                    trace,
                } => {
                    if trace != 0 {
                        self.last_input_trace = trace;
                    }
                    if let Some(&sid) = self.surface_by_obj.get(&surface) {
                        if trace != 0
                            && let Some(entry) = self.surfaces.get_mut(&sid)
                        {
                            entry.last_input_trace = Some(trace);
                        }
                        self.queue.push_back(Queued {
                            event: PlatformEvent::Key {
                                surface: sid,
                                stamp: Stamp::new(epoch, focus_gen),
                                event,
                            },
                            origin: Origin::Server(sid),
                        });
                    }
                }
                ClientEvent::ClipboardOfferAvailable {
                    clipboard,
                    version,
                    types,
                } => {
                    if self.clipboard == Some(clipboard) {
                        self.clipboard_offer = if types.is_empty() {
                            None
                        } else {
                            Some((version, types))
                        };
                    }
                }
                ClientEvent::FrameCredit {
                    credit,
                    target_time,
                    interval_ns,
                } => {
                    if let Some(&sid) = self.surface_by_credit.get(&credit)
                        && let Some(surface) = self.surfaces.get_mut(&sid)
                    {
                        surface.local_credits = surface
                            .local_credits
                            .saturating_add(1)
                            .min(MAX_LOCAL_FRAME_CREDITS);
                        surface.last_credit_hint = Some(FrameHint {
                            target_time: MonoTime::from_nanos(target_time),
                            interval_ns,
                        });
                        if surface.frame_requested
                            && !surface.frame_pending_in_queue
                            && (!surface.in_flight || surface.release_queued)
                        {
                            let now = self.clock.now();
                            let step_ns = if interval_ns > 0 {
                                interval_ns
                            } else {
                                FALLBACK_FRAME_INTERVAL_NS
                            };
                            let wire_target = MonoTime::from_nanos(target_time).max(now);
                            let target = if surface.last_frame_target >= wire_target {
                                surface.last_frame_target.saturating_add_nanos(step_ns)
                            } else {
                                wire_target
                            };
                            surface.last_frame_target = target;
                            surface.frame_requested = false;
                            surface.frame_pending_in_queue = true;
                            surface.local_emit_budget = 0;
                            self.queue.push_back(Queued {
                                event: PlatformEvent::Frame {
                                    surface: sid,
                                    hint: FrameHint {
                                        target_time: target,
                                        interval_ns,
                                    },
                                },
                                origin: Origin::Frame(sid),
                            });
                        } else {
                            // Unconsumed wire credit grants at most 1 local fast-path emit
                            // once the surface becomes ready (prevents idle-saturation stall
                            // while bounding local emission to 1 frame per vblank).
                            surface.local_emit_budget = 1;
                        }
                    }
                }
                ClientEvent::PresentationPresented { feedback, time, .. } => {
                    if let Some((sid, commit_seq)) = self.surface_by_feedback.remove(&feedback) {
                        self.reclaim_older_feedbacks(sid, commit_seq);
                        if self.surfaces.contains_key(&sid) {
                            self.queue.push_back(Queued {
                                event: PlatformEvent::PresentationFeedback {
                                    surface: sid,
                                    commit_seq,
                                    outcome: PresentationOutcome::Presented {
                                        time: MonoTime::from_nanos(time),
                                    },
                                },
                                origin: Origin::Server(sid),
                            });
                        }
                    }
                }
                ClientEvent::PresentationDiscarded { feedback, .. } => {
                    if let Some((sid, commit_seq)) = self.surface_by_feedback.remove(&feedback) {
                        // Do NOT reclaim older feedbacks on `Discarded`: a zero-credit
                        // backpressure discard for commit `N+1` may arrive before
                        // `Presented` for an earlier latched commit `N`.
                        if let Some(surface) = self.surfaces.get_mut(&sid) {
                            surface.pending_feedbacks.remove(&commit_seq);
                            self.queue.push_back(Queued {
                                event: PlatformEvent::PresentationFeedback {
                                    surface: sid,
                                    commit_seq,
                                    outcome: PresentationOutcome::Discarded,
                                },
                                origin: Origin::Server(sid),
                            });
                        }
                    }
                }
                ClientEvent::OutputGeometry {
                    output,
                    output_id,
                    logical_width,
                    logical_height,
                    ..
                } if self.output_global == Some(output) => {
                    if let Some(size) =
                        kosmo_platform::PixelSize::new(logical_width, logical_height)
                    {
                        self.staged_output_updates.insert(output_id, Some(size));
                    }
                }
                ClientEvent::OutputModeChanged {
                    output,
                    output_id,
                    logical_width,
                    logical_height,
                    ..
                } if self.output_global == Some(output) => {
                    if let Some(size) =
                        kosmo_platform::PixelSize::new(logical_width, logical_height)
                    {
                        self.staged_output_updates.insert(output_id, Some(size));
                    }
                }
                ClientEvent::OutputRemoved { output, output_id }
                    if self.output_global == Some(output) =>
                {
                    if output_id == 0 {
                        self.primary_seed_pending = false;
                    }
                    self.staged_output_updates.insert(output_id, None);
                }
                ClientEvent::OutputDone { output, output_id }
                    if self.output_global == Some(output) =>
                {
                    if let Some(staged) = self.staged_output_updates.remove(&output_id) {
                        let mut dropped_seed = false;
                        if self.primary_seed_pending {
                            if output_id > 0 {
                                dropped_seed = self.known_outputs.remove(&0).is_some();
                            }
                            self.primary_seed_pending = false;
                        }
                        let committed = match staged {
                            Some(size) => self.known_outputs.insert(output_id, size) != Some(size),
                            None => self.known_outputs.remove(&output_id).is_some(),
                        };
                        if dropped_seed || committed {
                            let bounding = self
                                .known_outputs
                                .values()
                                .copied()
                                .reduce(|acc, sz| {
                                    kosmo_platform::PixelSize::new(
                                        acc.width().max(sz.width()),
                                        acc.height().max(sz.height()),
                                    )
                                    .unwrap_or(acc)
                                })
                                .unwrap_or_else(|| self.caps.output());
                            let formats = self
                                .queue
                                .iter()
                                .rev()
                                .find_map(|q| match q.event {
                                    PlatformEvent::CapsChanged { caps } => {
                                        Some(caps.formats().to_vec())
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| self.caps.formats().to_vec());
                            let next_caps = PlatformCaps::new(formats, bounding);
                            self.queue.push_back(Queued {
                                event: PlatformEvent::CapsChanged { caps: next_caps },
                                origin: Origin::CapsChanged,
                            });
                        }
                    }
                }
                ClientEvent::SessionLost { .. } => {
                    self.clipboard_offer = None;
                    self.session_lost_received = true;
                    self.peer_closed = true;
                }
                ClientEvent::KeyboardOverflow => self.assume_after_overflow(),
                _ => {}
            }
        }
        while let Some(sev) = self.session.pop_shell_event() {
            if let ShellExtensionEvent::Configure {
                shell_surface,
                width,
                height,
            } = sev
                && let Some(&surface) = self.surface_by_shell_surface.get(&shell_surface)
                && let Some(size) = kosmo_platform::PixelSize::new(width, height)
            {
                self.queue.push_back(Queued {
                    event: PlatformEvent::Configure { surface, size },
                    origin: Origin::Server(surface),
                });
            }
        }
        self.flush_retired_buffers();
    }

    fn flush_retired_buffers(&mut self) {
        if self.peer_closed || self.retired_buffers.is_empty() {
            return;
        }
        let candidates: Vec<ObjectId> = self.retired_buffers.iter().copied().collect();
        for buffer in candidates {
            if self.session.is_buffer_busy(buffer) {
                continue;
            }
            match self.session.destroy_buffer(buffer) {
                Ok(()) | Err(ClientError::InvalidState) => {
                    self.retired_buffers.remove(&buffer);
                }
                Err(ClientError::BufferBusy) => {}
                Err(ClientError::Transport(TransportError::QueueFull)) => {
                    break;
                }
                Err(err) => {
                    if self.handle_session_err(err) == PlatformError::Disconnected {
                        self.retired_buffers.clear();
                        break;
                    }
                }
            }
        }
    }

    fn reclaim_older_feedbacks(&mut self, sid: SurfaceId, delivered_seq: u64) {
        let stale: Vec<ObjectId> = if let Some(surface) = self.surfaces.get_mut(&sid) {
            surface.pending_feedbacks.remove(&delivered_seq);
            let old_seqs: Vec<u64> = surface
                .pending_feedbacks
                .range(..delivered_seq)
                .map(|(&seq, _)| seq)
                .collect();
            let mut objs = Vec::with_capacity(old_seqs.len());
            for seq in old_seqs {
                if let Some(fb) = surface.pending_feedbacks.remove(&seq) {
                    objs.push(fb);
                }
            }
            objs
        } else {
            Vec::new()
        };
        for fb in stale {
            self.surface_by_feedback.remove(&fb);
            if !self.peer_closed {
                let _ = self.session.destroy_feedback(fb);
            }
        }
    }

    fn remove_local_surface(&mut self, s: SurfaceId) {
        if let Some(surface) = self.surfaces.remove(&s) {
            self.surface_by_obj.remove(&surface.surface_obj);
            match surface.view_kind {
                WireViewKind::AppView(view_obj) => {
                    self.surface_by_view.remove(&view_obj);
                }
                WireViewKind::Popup(popup_obj) => {
                    self.surface_by_popup.remove(&popup_obj);
                }
                WireViewKind::ShellOverlay(shell_surface_obj) => {
                    self.surface_by_shell_surface.remove(&shell_surface_obj);
                }
            }
            self.surface_by_buffer.remove(&surface.buffer_obj);
            if let Some(credit) = surface.frame_credit_obj {
                self.surface_by_credit.remove(&credit);
            }
            self.surface_by_feedback.retain(|_, &mut (sid, _)| sid != s);
            self.queue.retain(|queued| match queued.origin {
                #[cfg(feature = "test-hooks")]
                Origin::Injected => true,
                Origin::CapsChanged => true,
                Origin::Server(of)
                | Origin::Release(of)
                | Origin::Frame(of)
                | Origin::SurfaceLost(of) => of != s,
            });
            for entry in self.surfaces.values_mut() {
                if entry.parent == Some(s) && matches!(entry.role, SurfaceRole::Dialog { .. }) {
                    entry.parent = None;
                }
            }
            if self.focused_surface == Some(s) {
                self.focused_surface = None;
                self.clipboard_offer = None;
            }
            if self.entered.is_some_and(|(entered, _)| entered == s) {
                self.entered = None;
            }
        }
    }

    /// Queues what the client has to assume after `Keyboard.Overflow`: focus
    /// has left, and no surface is known to show its latest frame. The held
    /// keys need no event of their own, because the caller releases them when
    /// focus leaves.
    fn assume_after_overflow(&mut self) {
        self.clipboard_offer = None;
        if let Some((surface, stamp)) = self.entered.take() {
            self.queue.push_back(Queued {
                event: PlatformEvent::FocusOut { surface, stamp },
                origin: Origin::Server(surface),
            });
        }
        for (&surface, entry) in &self.surfaces {
            // The queue already tells the caller that this one is closed.
            if entry.close_queued {
                continue;
            }
            self.queue.push_back(Queued {
                event: PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq: NO_COMMIT,
                    outcome: PresentationOutcome::Discarded,
                },
                origin: Origin::Server(surface),
            });
        }
    }

    fn drain_wire_nonblocking(&mut self) -> Result<(), PlatformError> {
        match self.session.drain_events() {
            Ok(_) => {
                self.translate_session_events();
                if self.session_lost_received
                    || (self.session.is_closed() && self.connector.is_some())
                {
                    self.peer_closed = true;
                    Err(PlatformError::Disconnected)
                } else {
                    Ok(())
                }
            }
            Err(err) => {
                self.translate_session_events();
                let mapped = self.handle_session_err(err);
                if self.connector.is_none()
                    && !self.queue.is_empty()
                    && mapped == PlatformError::Disconnected
                    && !self.session_lost_received
                {
                    Ok(())
                } else {
                    Err(mapped)
                }
            }
        }
    }

    fn pop_queued_into(&mut self, out: &mut Vec<PlatformEvent>) -> usize {
        let mut returned = 0;
        while returned < MAX_EVENTS_PER_WAIT {
            let Some(queued) = self.queue.pop_front() else {
                break;
            };
            match queued.origin {
                #[cfg(feature = "test-hooks")]
                Origin::Injected => {
                    self.injected = self.injected.saturating_sub(1);
                }
                Origin::Server(_) | Origin::SurfaceLost(_) | Origin::CapsChanged => {}
                Origin::Frame(sid) => {
                    if let Some(surface) = self.surfaces.get_mut(&sid) {
                        surface.frame_pending_in_queue = false;
                    }
                }
                Origin::Release(sid) => {
                    if let Some(surface) = self.surfaces.get_mut(&sid) {
                        surface.in_flight = false;
                        surface.release_queued = false;
                    }
                }
            }
            match &queued.event {
                PlatformEvent::CapsChanged { caps } => {
                    self.caps = *caps;
                    self.caps_changed_delivered = self.caps_changed_delivered.saturating_add(1);
                }
                PlatformEvent::FocusIn { surface, .. } if self.surfaces.contains_key(surface) => {
                    self.focused_surface = Some(*surface);
                }
                PlatformEvent::FocusOut { surface, .. }
                    if self.focused_surface == Some(*surface) =>
                {
                    self.focused_surface = None;
                    #[cfg(feature = "test-hooks")]
                    if matches!(queued.origin, Origin::Injected) {
                        self.clipboard_offer = None;
                    }
                }
                PlatformEvent::SurfaceLost { surface, .. }
                    if self.focused_surface == Some(*surface) =>
                {
                    self.focused_surface = None;
                    self.clipboard_offer = None;
                }
                _ => {}
            }
            out.push(queued.event);
            returned += 1;
        }
        returned
    }
}

type SessionGlobals = (
    PlatformCaps,
    Option<ObjectId>,
    Option<ObjectId>,
    Option<ObjectId>,
);

fn setup_session_globals<T: ClientTransport>(
    session: &mut ClientSession<T>,
) -> Result<SessionGlobals, PlatformError> {
    let welcome = session.welcome().clone();
    let output = kosmo_platform::PixelSize::new(welcome.output_width, welcome.output_height)
        .ok_or(PlatformError::Backend)?;
    let formats: Vec<PixelFormat> = CANONICAL_FORMATS
        .into_iter()
        .filter(|fmt| welcome.formats.contains(*fmt))
        .collect();
    let caps = PlatformCaps::new(formats, output);

    let seat_req_ver = if welcome.session_version >= 2 { 2 } else { 1 };
    let (seat, keyboard) = if welcome
        .interfaces
        .as_slice()
        .iter()
        .any(|offer| offer.interface == InterfaceId::Seat)
    {
        let seat_id = session
            .bind_global(InterfaceId::Seat, seat_req_ver, None)
            .map_err(map_client_error)?;
        let kb_id = session
            .get_keyboard(seat_id, None)
            .map_err(map_client_error)?;
        (Some(seat_id), Some(kb_id))
    } else {
        (None, None)
    };
    let shell_manager = if welcome.session_version >= 2
        && welcome.has_shell_manager().is_some_and(|ver| ver >= 2)
    {
        Some(
            session
                .bind_shell_manager(2, None)
                .map_err(map_client_error)?,
        )
    } else {
        None
    };
    Ok((caps, seat, keyboard, shell_manager))
}

fn map_client_error(err: ClientError) -> PlatformError {
    match err {
        ClientError::Closed
        | ClientError::Transport(TransportError::Closed | TransportError::Timeout)
        | ClientError::ServerViolation { .. } => PlatformError::Disconnected,
        ClientError::BufferBusy => PlatformError::Busy,
        ClientError::Transport(TransportError::QueueFull | TransportError::Exhausted) => {
            PlatformError::Exhausted
        }
        ClientError::Transport(TransportError::TooLarge | TransportError::InvalidMemory)
        | ClientError::Encode(_) => PlatformError::InvalidArgument,
        ClientError::UnsupportedInterface => PlatformError::Unsupported,
        ClientError::CallRejected {
            status: ReplyStatus::Error(call_err),
            ..
        } => match call_err {
            CallError::Unsupported => PlatformError::Unsupported,
            CallError::QuotaExceeded | CallError::OutOfMemory => PlatformError::Exhausted,
            CallError::InvalidArgument => PlatformError::InvalidArgument,
            CallError::VersionMismatch => PlatformError::Disconnected,
            CallError::PermissionDenied => PlatformError::Backend,
        },
        ClientError::CallRejected {
            status: ReplyStatus::Ok,
            ..
        }
        | ClientError::Decode(_)
        | ClientError::InvalidState
        | _ => PlatformError::Backend,
    }
}

impl<T: ClientTransport> Platform for DisplayBackend<T> {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Shutdown)?;

        if !self.shut_down && !self.peer_closed {
            let surfaces: Vec<(
                WireViewKind,
                ObjectId,
                ObjectId,
                Option<ObjectId>,
                bool,
                bool,
            )> = self
                .surfaces
                .values()
                .map(|s| {
                    (
                        s.view_kind,
                        s.surface_obj,
                        s.buffer_obj,
                        s.frame_credit_obj,
                        s.view_destroyed,
                        s.surface_destroyed,
                    )
                })
                .collect();
            for (view_kind, surf, buf, credit, view_destroyed, surface_destroyed) in surfaces {
                if let Some(credit_obj) = credit {
                    let _ = self.session.destroy_frame_credit(credit_obj);
                }
                if !view_destroyed {
                    match view_kind {
                        WireViewKind::AppView(view) => {
                            let _ = self.session.destroy_app_view(view);
                        }
                        WireViewKind::Popup(popup) => {
                            let _ = self.session.destroy_popup(popup);
                        }
                        WireViewKind::ShellOverlay(ss) => {
                            let _ = self.session.destroy_shell_surface(ss);
                        }
                    }
                }
                if !surface_destroyed {
                    let _ = self.session.destroy_surface(surf);
                }
                if !self.session.is_buffer_busy(buf) {
                    let _ = self.session.destroy_buffer(buf);
                }
            }
            let retired: Vec<ObjectId> = self.retired_buffers.iter().copied().collect();
            for buf in retired {
                if !self.session.is_buffer_busy(buf) {
                    let _ = self.session.destroy_buffer(buf);
                }
            }
            if let Some(mgr) = self.shell_manager.take() {
                let _ = self.session.destroy_shell_manager(mgr);
            }
            if let Some(out_obj) = self.output_global.take() {
                let _ = self.session.destroy_output(out_obj);
            }
            if let Some(clip) = self.clipboard.take() {
                let _ = self.session.destroy_clipboard(clip);
            }
            if let Some(kb) = self.keyboard.take() {
                let _ = self.session.destroy_keyboard(kb);
            }
            if let Some(seat) = self.seat.take() {
                let _ = self.session.destroy_seat(seat);
            }
        }

        self.output_global = None;
        self.output_updates_subscribed = false;
        self.primary_seed_pending = false;
        self.known_outputs.clear();
        self.staged_output_updates.clear();
        self.focused_surface = None;
        self.entered = None;
        self.last_input_trace = 0;
        self.clipboard_offer = None;
        self.surfaces.clear();
        self.lost_surfaces.clear();
        self.surface_by_obj.clear();
        self.surface_by_view.clear();
        self.surface_by_popup.clear();
        self.surface_by_shell_surface.clear();
        self.surface_by_buffer.clear();
        self.surface_by_credit.clear();
        self.surface_by_feedback.clear();
        self.retired_buffers.clear();
        self.queue.clear();
        self.connector = None;
        #[cfg(feature = "test-hooks")]
        {
            self.injected = 0;
        }
        self.session_lost_received = false;
        self.shut_down = true;
        Ok(())
    }
}

impl<T: ClientTransport> EventSource for DisplayBackend<T> {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        if self.shut_down {
            return Err(PlatformError::Disconnected);
        }
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Wait)?;

        if !self.peer_closed {
            if let Err(err) = self.drain_wire_nonblocking() {
                if err == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                } else {
                    return Err(err);
                }
            }
        } else if self.connector.is_some() && self.queue.is_empty() {
            self.reconnect()?;
        }

        if !self.queue.is_empty() {
            let _ = self.pop_queued_into(out);
            return Ok(WaitEnd::Events);
        }

        if self.peer_closed {
            return Err(PlatformError::Disconnected);
        }

        loop {
            let wait_res = if self.shell_manager.is_some() {
                self.session.wait_any_events(deadline)
            } else {
                self.session.wait_events(deadline)
            };
            let end = match wait_res {
                Ok(end) => end,
                Err(err) => {
                    self.translate_session_events();
                    let mapped = self.handle_session_err(err);
                    if mapped == PlatformError::Disconnected && self.connector.is_some() {
                        self.reconnect()?;
                        if !self.queue.is_empty() {
                            let _ = self.pop_queued_into(out);
                            return Ok(WaitEnd::Events);
                        }
                        continue;
                    }
                    if !self.queue.is_empty() && mapped == PlatformError::Disconnected {
                        let _ = self.pop_queued_into(out);
                        return Ok(WaitEnd::Events);
                    }
                    return Err(mapped);
                }
            };
            self.translate_session_events();
            if self.session_lost_received {
                if self.connector.is_some() {
                    self.reconnect()?;
                    if !self.queue.is_empty() {
                        let _ = self.pop_queued_into(out);
                        return Ok(WaitEnd::Events);
                    }
                    continue;
                }
                return Err(PlatformError::Disconnected);
            }
            if !self.queue.is_empty() {
                let _ = self.pop_queued_into(out);
                return Ok(WaitEnd::Events);
            }
            match end {
                ClientWaitEnd::Events => {
                    if deadline.is_some_and(|dl| dl <= self.clock.now()) {
                        return Ok(WaitEnd::Deadline);
                    }
                }
                ClientWaitEnd::Deadline => return Ok(WaitEnd::Deadline),
                ClientWaitEnd::Idle => {
                    return Ok(if deadline.is_some_and(|dl| dl <= self.clock.now()) {
                        WaitEnd::Deadline
                    } else {
                        WaitEnd::Idle
                    });
                }
            }
        }
    }
}

impl<T: ClientTransport> Clock for DisplayBackend<T> {
    fn now(&self) -> MonoTime {
        self.clock.now()
    }
}

enum ValidatedRole {
    Main,
    Popup {
        parent_id: SurfaceId,
        parent_surface_obj: ObjectId,
        anchor: DamageRect,
    },
    Dialog {
        parent_id: Option<SurfaceId>,
        parent_view_obj: Option<ObjectId>,
        modal: bool,
    },
    Overlay {
        shell_manager: ObjectId,
    },
}

impl<T: ClientTransport> SurfacePort for DisplayBackend<T> {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::CreateSurface)?;
        let validated = self.validate_surface_role(&req)?;
        if !self.caps.accepts(req.format) {
            return Err(PlatformError::Unsupported);
        }
        if self.surfaces.len() >= MAX_SURFACES {
            return Err(PlatformError::Exhausted);
        }
        let (width, height) = (req.size.width(), req.size.height());
        let stride = width
            .checked_mul(req.format.bytes_per_pixel())
            .ok_or(PlatformError::InvalidArgument)?;
        let desc = BufferDesc::new(width, height, stride, req.format)
            .map_err(|_| PlatformError::InvalidArgument)?;
        if desc.byte_len() > MAX_BUFFER_BYTES {
            return Err(PlatformError::InvalidArgument);
        }
        let _len = usize::try_from(desc.byte_len()).map_err(|_| PlatformError::InvalidArgument)?;
        let next = self
            .next_surface
            .checked_add(1)
            .ok_or(PlatformError::Exhausted)?;

        let (buffer_obj, surface_obj, view_kind, parent) =
            match self.create_surface_objects(desc, validated) {
                Ok(objs) => objs,
                Err(PlatformError::Disconnected) if self.connector.is_some() => {
                    self.reconnect()?;
                    if !self.caps.accepts(req.format) {
                        return Err(PlatformError::Unsupported);
                    }
                    if self.surfaces.len() >= MAX_SURFACES {
                        return Err(PlatformError::Exhausted);
                    }
                    let revalidated = self.validate_surface_role(&req)?;
                    self.create_surface_objects(desc, revalidated)?
                }
                Err(err) => return Err(err),
            };

        let id = SurfaceId::new(self.next_surface);
        self.next_surface = next;
        self.surfaces.insert(
            id,
            DisplaySurface {
                surface_obj,
                view_kind,
                role: req.role,
                parent,
                buffer_obj,
                desc,
                in_flight: false,
                release_queued: false,
                close_queued: false,
                view_destroyed: false,
                surface_destroyed: false,
                frame_credit_obj: None,
                local_credits: 0,
                local_emit_budget: 0,
                last_credit_hint: None,
                frame_requested: false,
                frame_pending_in_queue: false,
                last_frame_target: MonoTime::ZERO,
                last_input_trace: None,
                next_commit_seq: 1,
                pending_feedbacks: BTreeMap::new(),
                tree: None,
                #[cfg(feature = "test-hooks")]
                presented: None,
            },
        );
        self.surface_by_obj.insert(surface_obj, id);
        match view_kind {
            WireViewKind::AppView(view_obj) => {
                self.surface_by_view.insert(view_obj, id);
            }
            WireViewKind::Popup(popup_obj) => {
                self.surface_by_popup.insert(popup_obj, id);
            }
            WireViewKind::ShellOverlay(shell_surface_obj) => {
                self.surface_by_shell_surface.insert(shell_surface_obj, id);
            }
        }
        self.surface_by_buffer.insert(buffer_obj, id);
        if self.clipboard.is_none()
            && self.session.welcome().session_version >= 2
            && self.session.welcome().has_clipboard().is_some()
        {
            let _ = self.ensure_clipboard_bound();
        }
        Ok(id)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::DestroySurface)?;
        // A surface lost across a server reconnect has already been invalidated on
        // the new epoch; reclaim its local handle without emitting any wire request.
        if self.lost_surfaces.remove(&s) {
            self.queue
                .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
            return Ok(());
        }
        if !self.surfaces.contains_key(&s) {
            return Err(PlatformError::StaleHandle);
        }

        if let Err(err) = self.drain_wire_nonblocking() {
            if err == PlatformError::Disconnected && self.connector.is_some() {
                self.reconnect()?;
                self.lost_surfaces.remove(&s);
                self.queue
                    .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
                return Ok(());
            }
            return Err(err);
        }
        self.live()?;

        let (view_kind, surface_obj, buffer_obj, credit_obj, view_destroyed, surface_destroyed) = {
            let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
            (
                surface.view_kind,
                surface.surface_obj,
                surface.buffer_obj,
                surface.frame_credit_obj,
                surface.view_destroyed,
                surface.surface_destroyed,
            )
        };

        if let Some(credit) = credit_obj {
            if let Err(err) = self.session.destroy_frame_credit(credit) {
                let mapped = self.handle_session_err(err);
                if mapped == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                    self.lost_surfaces.remove(&s);
                    self.queue
                        .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
                    return Ok(());
                }
                return Err(mapped);
            }
            self.surface_by_credit.remove(&credit);
            if let Some(surface) = self.surfaces.get_mut(&s) {
                surface.frame_credit_obj = None;
            }
        }

        if !view_destroyed {
            let res = match view_kind {
                WireViewKind::AppView(view_obj) => self.session.destroy_app_view(view_obj),
                WireViewKind::Popup(popup_obj) => self.session.destroy_popup(popup_obj),
                WireViewKind::ShellOverlay(ss_obj) => self.session.destroy_shell_surface(ss_obj),
            };
            if let Err(err) = res {
                let mapped = self.handle_session_err(err);
                if mapped == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                    self.lost_surfaces.remove(&s);
                    self.queue
                        .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
                    return Ok(());
                }
                return Err(mapped);
            }
            if let Some(surface) = self.surfaces.get_mut(&s) {
                surface.view_destroyed = true;
            }
        }
        if !surface_destroyed {
            if let Err(err) = self.session.destroy_surface(surface_obj) {
                let mapped = self.handle_session_err(err);
                if mapped == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                    self.lost_surfaces.remove(&s);
                    self.queue
                        .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
                    return Ok(());
                }
                return Err(mapped);
            }
            if let Some(surface) = self.surfaces.get_mut(&s) {
                surface.surface_destroyed = true;
            }
        }

        let descendant_popups = self.collect_descendant_popups(s);
        if self.session.is_buffer_busy(buffer_obj) {
            self.retired_buffers.insert(buffer_obj);
        } else {
            match self.session.destroy_buffer(buffer_obj) {
                Ok(()) => {}
                Err(
                    ClientError::BufferBusy | ClientError::Transport(TransportError::QueueFull),
                ) => {
                    self.retired_buffers.insert(buffer_obj);
                }
                Err(err) => {
                    let mapped = self.handle_session_err(err);
                    if mapped == PlatformError::Disconnected && self.connector.is_some() {
                        self.reconnect()?;
                        self.lost_surfaces.remove(&s);
                        self.queue
                            .retain(|q| !matches!(q.origin, Origin::SurfaceLost(of) if of == s));
                        return Ok(());
                    }
                    self.remove_local_surface(s);
                    return Err(mapped);
                }
            }
        }

        self.remove_local_surface(s);
        for child in descendant_popups {
            if let Some(entry) = self.surfaces.get_mut(&child)
                && !entry.close_queued
            {
                entry.close_queued = true;
                self.queue.push_back(Queued {
                    event: PlatformEvent::SurfaceClosed { surface: child },
                    origin: Origin::Server(child),
                });
            }
        }
        Ok(())
    }
}

impl<T: ClientTransport> DisplayBackend<T> {
    fn validate_surface_role(&self, req: &SurfaceRequest) -> Result<ValidatedRole, PlatformError> {
        match req.role {
            SurfaceRole::Main => Ok(ValidatedRole::Main),
            SurfaceRole::Popup { parent, anchor } => {
                if self.session.welcome().session_version < 2 {
                    return Err(PlatformError::Unsupported);
                }
                let parent_entry = self
                    .surfaces
                    .get(&parent)
                    .ok_or(PlatformError::StaleHandle)?;
                let anchor_fits = u64::from(anchor.x()) + u64::from(anchor.width())
                    <= u64::from(parent_entry.desc.width())
                    && u64::from(anchor.y()) + u64::from(anchor.height())
                        <= u64::from(parent_entry.desc.height());
                if !anchor_fits {
                    return Err(PlatformError::InvalidArgument);
                }
                Ok(ValidatedRole::Popup {
                    parent_id: parent,
                    parent_surface_obj: parent_entry.surface_obj,
                    anchor,
                })
            }
            SurfaceRole::Dialog { parent, modal } => {
                if self.session.welcome().session_version < 2 {
                    return Err(PlatformError::Unsupported);
                }
                let parent_view_obj = if let Some(parent_id) = parent {
                    let parent_entry = self
                        .surfaces
                        .get(&parent_id)
                        .ok_or(PlatformError::StaleHandle)?;
                    // Only Main and Dialog surfaces hold AppView roles; rejecting
                    // Popup and ShellOverlay parents inductively prevents any Dialog
                    // from having an Overlay or Popup ancestor.
                    let WireViewKind::AppView(view_obj) = parent_entry.view_kind else {
                        return Err(PlatformError::InvalidArgument);
                    };
                    Some(view_obj)
                } else {
                    None
                };
                Ok(ValidatedRole::Dialog {
                    parent_id: parent,
                    parent_view_obj,
                    modal,
                })
            }
            SurfaceRole::Overlay => {
                if self.session.welcome().session_version < 2 {
                    return Err(PlatformError::Unsupported);
                }
                if let Some(shell_manager) = self.shell_manager {
                    Ok(ValidatedRole::Overlay { shell_manager })
                } else if self.session.welcome().has_shell_manager().is_some() {
                    // Server advertised only ShellManager v1 on a v2 session.
                    Err(PlatformError::Unsupported)
                } else {
                    Err(PlatformError::Backend)
                }
            }
            _ => Err(PlatformError::Unsupported),
        }
    }

    fn create_surface_objects(
        &mut self,
        desc: BufferDesc,
        validated: ValidatedRole,
    ) -> Result<(ObjectId, ObjectId, WireViewKind, Option<SurfaceId>), PlatformError> {
        let buffer_obj = self
            .session
            .create_buffer(desc, None)
            .map_err(|err| self.handle_session_err(err))?;
        let surface_obj = match self.session.create_surface(None) {
            Ok(id) => id,
            Err(err) => {
                let _ = self.session.destroy_buffer(buffer_obj);
                return Err(self.handle_session_err(err));
            }
        };
        let (width, height) = (desc.width(), desc.height());
        let (view_kind, parent) = match validated {
            ValidatedRole::Main => match self.session.create_app_view(surface_obj, None) {
                Ok(view_obj) => (WireViewKind::AppView(view_obj), None),
                Err(err) => {
                    let _ = self.session.destroy_surface(surface_obj);
                    let _ = self.session.destroy_buffer(buffer_obj);
                    return Err(self.handle_session_err(err));
                }
            },
            ValidatedRole::Popup {
                parent_id,
                parent_surface_obj,
                anchor,
            } => match self.session.create_popup(
                surface_obj,
                parent_surface_obj,
                anchor.x(),
                anchor.y(),
                anchor.width(),
                anchor.height(),
                width,
                height,
                None,
            ) {
                Ok(popup_obj) => (WireViewKind::Popup(popup_obj), Some(parent_id)),
                Err(err) => {
                    let _ = self.session.destroy_surface(surface_obj);
                    let _ = self.session.destroy_buffer(buffer_obj);
                    return Err(self.handle_session_err(err));
                }
            },
            ValidatedRole::Dialog {
                parent_id,
                parent_view_obj,
                modal,
            } => match self
                .session
                .create_dialog(surface_obj, parent_view_obj, modal, None)
            {
                Ok(dialog_obj) => (WireViewKind::AppView(dialog_obj), parent_id),
                Err(err) => {
                    let _ = self.session.destroy_surface(surface_obj);
                    let _ = self.session.destroy_buffer(buffer_obj);
                    return Err(self.handle_session_err(err));
                }
            },
            ValidatedRole::Overlay { shell_manager } => {
                let ss_obj = match self.session.create_shell_surface(
                    shell_manager,
                    surface_obj,
                    ShellSurfaceRole::Overlay,
                    None,
                ) {
                    Ok(id) => id,
                    Err(err) => {
                        let _ = self.session.destroy_surface(surface_obj);
                        let _ = self.session.destroy_buffer(buffer_obj);
                        return Err(self.handle_session_err(err));
                    }
                };
                let place_w = width.min(self.caps.output().width());
                let place_h = height.min(self.caps.output().height());
                let place_res = self.session.set_shell_surface_placement_v2(
                    ss_obj,
                    ShellLayer::Overlay,
                    0,
                    0,
                    place_w,
                    place_h,
                    0,
                    None,
                );
                if let Err(err) = place_res {
                    let retry_y = self.caps.output().height().saturating_sub(place_h);
                    let is_invalid = matches!(
                        err,
                        ClientError::CallRejected {
                            status: ReplyStatus::Error(CallError::InvalidArgument),
                            ..
                        }
                    );
                    let final_res = if is_invalid && retry_y > 0 {
                        self.session.set_shell_surface_placement_v2(
                            ss_obj,
                            ShellLayer::Overlay,
                            0,
                            retry_y,
                            place_w,
                            place_h,
                            0,
                            None,
                        )
                    } else {
                        Err(err)
                    };
                    if let Err(final_err) = final_res {
                        let _ = self.session.destroy_shell_surface(ss_obj);
                        let _ = self.session.destroy_surface(surface_obj);
                        let _ = self.session.destroy_buffer(buffer_obj);
                        return Err(self.handle_session_err(final_err));
                    }
                }
                (WireViewKind::ShellOverlay(ss_obj), None)
            }
        };
        Ok((buffer_obj, surface_obj, view_kind, parent))
    }
}

impl<T: ClientTransport> Presenter for DisplayBackend<T> {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Buffer)?;
        // A surface lost mid-round before the caller receives `SurfaceLost`
        // returns `Busy`. Single-surface rounds do not call `buffer()` again
        // in the same round after `present()` reconnects; multi-surface callers
        // drawing another lost surface in that round receive `Busy` and exit
        // unless handled, until the next `wait()` delivers `SurfaceLost`.
        if self.lost_surfaces.contains(&s) {
            return Err(PlatformError::Busy);
        }
        let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
        if surface.in_flight {
            return Err(PlatformError::Busy);
        }
        let desc = surface.desc;
        let buffer_obj = surface.buffer_obj;
        let bytes = self
            .session
            .buffer_pixels_mut(buffer_obj)
            .map_err(map_client_error)?;
        Ok(PixelBufferMut { desc, bytes })
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-backend-display::present");
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Present)?;
        // A surface already invalidated by a mid-round reconnect stays inert
        // (zero wire frames) until the caller processes `SurfaceLost` and calls
        // `destroy_surface`.
        if self.lost_surfaces.contains(&s) {
            return Ok(());
        }
        let (surface_obj, buffer_obj, desc, in_flight, commit_seq) = {
            let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
            (
                surface.surface_obj,
                surface.buffer_obj,
                surface.desc,
                surface.in_flight,
                surface.next_commit_seq,
            )
        };
        if in_flight {
            return Err(PlatformError::Busy);
        }
        if damage.len() > MAX_RECTS_PER_PRESENT {
            return Err(PlatformError::Exhausted);
        }
        let (width, height) = (desc.width(), desc.height());
        let outside = |rect: &DamageRect| {
            u64::from(rect.x()) + u64::from(rect.width()) > u64::from(width)
                || u64::from(rect.y()) + u64::from(rect.height()) > u64::from(height)
        };
        if damage.iter().any(outside) {
            return Err(PlatformError::InvalidArgument);
        }
        let next_commit_seq = commit_seq.checked_add(1).ok_or(PlatformError::Exhausted)?;

        let mut wire_damage = DamageRectList::new();
        for rect in damage {
            wire_damage
                .push(RawDamageRect::from(*rect))
                .map_err(|_| PlatformError::Exhausted)?;
        }

        #[cfg(feature = "test-hooks")]
        let snapshot = self
            .session
            .buffer_pixels_mut(buffer_obj)
            .map_err(map_client_error)?
            .to_vec();

        if self.session.welcome().session_version >= 2 {
            let wire_seq = self.session.next_commit_seq();
            let fb_obj = match self.session.request_feedback(surface_obj, wire_seq, None) {
                Ok(id) => id,
                Err(err) => {
                    let mapped = self.handle_session_err(err);
                    if mapped == PlatformError::Disconnected && self.connector.is_some() {
                        self.reconnect()?;
                        return Ok(());
                    }
                    return Err(mapped);
                }
            };
            self.surface_by_feedback.insert(fb_obj, (s, commit_seq));
            if let Some(surface) = self.surfaces.get_mut(&s) {
                surface.pending_feedbacks.insert(commit_seq, fb_obj);
            }
            let trace = self
                .surfaces
                .get_mut(&s)
                .and_then(|surface| surface.last_input_trace.take())
                .unwrap_or(0);
            if let Err(err) = self
                .session
                .commit_v2(surface_obj, buffer_obj, wire_damage, trace)
            {
                self.surface_by_feedback.remove(&fb_obj);
                if let Some(surface) = self.surfaces.get_mut(&s) {
                    surface.pending_feedbacks.remove(&commit_seq);
                }
                let _ = self.session.destroy_feedback(fb_obj);
                let mapped = self.handle_session_err(err);
                if mapped == PlatformError::Disconnected && self.connector.is_some() {
                    self.reconnect()?;
                    return Ok(());
                }
                return Err(mapped);
            }
            // Mirror server per-surface credit consumption: non-input paced commits
            // consume one credit while input-traced commits bypass credit consumption.
            if trace == 0
                && let Some(surface) = self.surfaces.get_mut(&s)
                && surface.frame_credit_obj.is_some()
            {
                surface.local_credits = surface.local_credits.saturating_sub(1);
            }
        } else if let Err(err) = self.session.commit(surface_obj, buffer_obj, wire_damage) {
            let mapped = self.handle_session_err(err);
            if mapped == PlatformError::Disconnected && self.connector.is_some() {
                self.reconnect()?;
                return Ok(());
            }
            return Err(mapped);
        }

        if let Some(surface) = self.surfaces.get_mut(&s) {
            surface.in_flight = true;
            surface.next_commit_seq = next_commit_seq;
            #[cfg(feature = "test-hooks")]
            {
                surface.presented = Some((snapshot, damage.to_vec()));
            }
        }
        Ok(())
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::RequestFrame)?;
        // Ignore frame requests for a surface already lost in a mid-round
        // reconnect; the queued `SurfaceLost` will rebuild it on the next wait.
        if self.lost_surfaces.contains(&s) {
            return Ok(());
        }
        let (surface_obj, already_waiting, has_credit_obj) = {
            let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
            (
                surface.surface_obj,
                surface.frame_requested || surface.frame_pending_in_queue,
                surface.frame_credit_obj.is_some(),
            )
        };
        if self.session.welcome().session_version < 2 {
            return Err(PlatformError::Unsupported);
        }
        if already_waiting {
            return Ok(());
        }
        // Drain any credits already sitting in the transport before deciding
        // whether local balance is positive or we must wait for the next sync.
        if let Err(err) = self.drain_wire_nonblocking() {
            if err == PlatformError::Disconnected && self.connector.is_some() {
                self.reconnect()?;
                return Ok(());
            }
            return Err(err);
        }
        self.live()?;

        if !has_credit_obj {
            let credit = match self.session.request_frame(surface_obj, None) {
                Ok(credit) => credit,
                Err(err) => {
                    let mapped = self.handle_session_err(err);
                    if mapped == PlatformError::Disconnected && self.connector.is_some() {
                        self.reconnect()?;
                        return Ok(());
                    }
                    return Err(mapped);
                }
            };
            if let Some(surface) = self.surfaces.get_mut(&s) {
                surface.frame_credit_obj = Some(credit);
            }
            self.surface_by_credit.insert(credit, s);
        }

        let now = self.clock.now();
        if let Some(surface) = self.surfaces.get_mut(&s) {
            if surface.frame_requested || surface.frame_pending_in_queue {
                return Ok(());
            }
            // Never emit locally while a committed buffer is still in flight on
            // the server; if `Buffer.Released` is already queued ahead in
            // `self.queue`, the frame may safely follow it.
            if surface.in_flight && !surface.release_queued {
                surface.frame_requested = true;
                return Ok(());
            }
            let clock_reached_last_target =
                surface.last_frame_target > MonoTime::ZERO && now >= surface.last_frame_target;
            if surface.local_credits > 0
                && (surface.local_emit_budget > 0 || clock_reached_last_target)
            {
                let interval_ns = surface
                    .last_credit_hint
                    .map_or(FALLBACK_FRAME_INTERVAL_NS, |h| h.interval_ns);
                let step_ns = if interval_ns > 0 {
                    interval_ns
                } else {
                    FALLBACK_FRAME_INTERVAL_NS
                };
                let target = now
                    .saturating_add_nanos(step_ns)
                    .max(surface.last_frame_target);
                surface.last_frame_target = target;
                surface.frame_pending_in_queue = true;
                surface.local_emit_budget = surface.local_emit_budget.saturating_sub(1);
                self.queue.push_back(Queued {
                    event: PlatformEvent::Frame {
                        surface: s,
                        hint: FrameHint {
                            target_time: target,
                            interval_ns,
                        },
                    },
                    origin: Origin::Frame(s),
                });
            } else {
                surface.frame_requested = true;
            }
        }
        Ok(())
    }
}

impl<T: ClientTransport> Capabilities for DisplayBackend<T> {
    fn caps(&self) -> PlatformCaps {
        self.caps
    }
}

impl<T: ClientTransport> ResourceProvider for DisplayBackend<T> {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        if let Some(error) = self.resource_fault.take() {
            return Err(error);
        }
        self.resources
            .get(&id)
            .map(Vec::as_slice)
            .ok_or(PlatformError::NotFound)
    }
}

impl<T: ClientTransport> AccessibilitySink for DisplayBackend<T> {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::Update)?;
        // Drop accessibility updates targeting a surface already lost mid-round
        // until the caller handles `SurfaceLost` and rebuilds the surface.
        if self.lost_surfaces.contains(&surface) {
            return Ok(());
        }
        let surface = self
            .surfaces
            .get_mut(&surface)
            .ok_or(PlatformError::StaleHandle)?;
        match &mut surface.tree {
            Some(tree) => tree.apply(update),
            None => {
                surface.tree = Some(AccessibilityTree::new(update)?);
                Ok(())
            }
        }
    }
}

impl<T: ClientTransport> ClipboardPort for DisplayBackend<T> {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-backend-display::set_clipboard");
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::SetClipboard)?;
        self.require_clipboard_supported()?;
        let surface_obj = self
            .surfaces
            .get(&surface)
            .ok_or(PlatformError::StaleHandle)?
            .surface_obj;
        if self.focused_surface != Some(surface) {
            return Err(PlatformError::InvalidArgument);
        }
        snapshot.validate()?;
        let clip_obj = self.ensure_clipboard_bound()?;
        self.session
            .clipboard_set_snapshot(
                clip_obj,
                surface_obj,
                self.last_input_trace,
                &snapshot.types,
                &snapshot.bytes,
                None,
            )
            .map_err(|err| self.handle_clipboard_err(err))?;
        Ok(())
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-backend-display::get_clipboard");
        self.live()?;
        #[cfg(feature = "test-hooks")]
        self.fault(FaultPort::GetClipboard)?;
        self.require_clipboard_supported()?;
        let surface_obj = self
            .surfaces
            .get(&surface)
            .ok_or(PlatformError::StaleHandle)?
            .surface_obj;
        if self.focused_surface != Some(surface) {
            return Err(PlatformError::InvalidArgument);
        }
        validate_clipboard_type(wanted_type)?;
        let clip_obj = self.ensure_clipboard_bound()?;
        let res = self.session.clipboard_read_snapshot(
            clip_obj,
            surface_obj,
            self.last_input_trace,
            0,
            wanted_type,
            None,
        );
        self.translate_session_events();
        let data = res.map_err(|err| self.handle_clipboard_err(err))?;
        Ok(data
            .filter(|snap| snap.type_tag == wanted_type)
            .map(|snap| ClipboardData::new(snap.type_tag, snap.payload)))
    }
}

#[cfg(feature = "test-hooks")]
impl<T: ClientTransport> PlatformTestHooks for DisplayBackend<T> {
    fn inject(&mut self, e: PlatformEvent) -> Result<(), PlatformError> {
        self.live()?;
        if self.injected >= MAX_INJECTED {
            return Err(PlatformError::Exhausted);
        }
        self.queue.push_back(Queued {
            event: e,
            origin: Origin::Injected,
        });
        self.injected += 1;
        Ok(())
    }

    fn advance_to(&mut self, time: MonoTime) -> Result<(), PlatformError> {
        self.live()?;
        self.clock.advance_to(time)
    }

    fn read_back(&self, s: SurfaceId) -> Result<Option<ReadBack<'_>>, PlatformError> {
        let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
        Ok(surface.presented.as_ref().map(|(bytes, damage)| ReadBack {
            desc: surface.desc,
            bytes,
            damage,
        }))
    }

    fn inject_fault(&mut self, port: FaultPort, error: PlatformError) -> Result<(), PlatformError> {
        self.live()?;
        if port == FaultPort::Resource {
            if self.resource_fault.get().is_some() {
                return Err(PlatformError::Busy);
            }
            self.resource_fault.set(Some(error));
        } else {
            if self.faults.contains_key(&port) {
                return Err(PlatformError::Busy);
            }
            self.faults.insert(port, error);
        }
        Ok(())
    }

    fn a11y_tree(&self, s: SurfaceId) -> Result<Option<&AccessibilityTree>, PlatformError> {
        let surface = self.surfaces.get(&s).ok_or(PlatformError::StaleHandle)?;
        Ok(surface.tree.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use kosmo_client::ChannelTransport;
    use kosmo_platform::{PixelSize, SurfaceRole};
    use kosmo_proto::{
        Event, FormatSet, InterfaceList, MAX_FRAME, ObjectTable, Request, decode_request,
        encode_event,
    };
    use kosmo_types::{Epoch, PixelFormat};

    use super::*;

    #[test]
    fn map_client_error_preserves_class_a_call_errors() {
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::Unsupported),
                detail: 0,
            }),
            PlatformError::Unsupported
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::QuotaExceeded),
                detail: 4,
            }),
            PlatformError::Exhausted
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::OutOfMemory),
                detail: 0,
            }),
            PlatformError::Exhausted
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::InvalidArgument),
                detail: 0,
            }),
            PlatformError::InvalidArgument
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::VersionMismatch),
                detail: 1,
            }),
            PlatformError::Disconnected
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::PermissionDenied),
                detail: 0,
            }),
            PlatformError::Backend
        );
        assert_eq!(
            map_client_error(ClientError::CallRejected {
                status: ReplyStatus::Ok,
                detail: 0,
            }),
            PlatformError::Backend
        );
    }

    #[test]
    fn destroy_surface_surfaces_disconnect_even_with_queued_events() {
        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, mut server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let mut table = ObjectTable::with_session(1).expect("initial object table");

        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME];
            let mut reply = [0_u8; MAX_FRAME];
            while let Some((len, _shm)) = srv.take_call(&mut buf) {
                let decoded = decode_request(&buf[..len], &table).expect("decode request");
                match decoded.request {
                    Request::Hello { .. } => {
                        let formats = FormatSet::EMPTY.with(PixelFormat::Rgba8Premul);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats,
                                output_width: 32,
                                output_height: 32,
                                session_version: 1,
                                interfaces: InterfaceList::new(),
                            },
                            &mut reply,
                        )
                        .expect("encode Welcome");
                        srv.reply(&reply[..n]).expect("send Welcome");
                    }
                    Request::CreateBuffer { new_id, .. } => {
                        table
                            .insert_client(new_id, InterfaceId::Buffer, 1)
                            .expect("insert buffer");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut reply,
                        )
                        .expect("encode reply");
                        srv.reply(&reply[..n]).expect("send reply");
                    }
                    Request::CreateSurface { new_id, .. } => {
                        table
                            .insert_client(new_id, InterfaceId::Surface, 1)
                            .expect("insert surface");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut reply,
                        )
                        .expect("encode reply");
                        srv.reply(&reply[..n]).expect("send reply");
                    }
                    Request::CreateAppView { new_id, .. } => {
                        table
                            .insert_client(new_id, InterfaceId::AppView, 1)
                            .expect("insert view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut reply,
                        )
                        .expect("encode reply");
                        srv.reply(&reply[..n]).expect("send reply");
                        let cfg = encode_event(
                            new_id,
                            &Event::AppViewConfigure {
                                width: 32,
                                height: 32,
                            },
                            &mut reply,
                        )
                        .expect("encode configure");
                        srv.post(&reply[..cfg]).expect("post configure");
                    }
                    _ => {}
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");
        let surface = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(8, 8).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create_surface");

        // Close the server side while a Configure event is still buffered.
        server.close_server();

        assert_eq!(
            backend.destroy_surface(surface),
            Err(PlatformError::Disconnected)
        );
    }

    #[test]
    fn idle_credit_saturation_at_two_serves_second_animation_without_stall() {
        use std::sync::Mutex;

        use kosmo_proto::MAX_FRAME_V2;

        #[derive(Default)]
        struct PeerState {
            table: Option<ObjectTable>,
            credit_obj: Option<ObjectId>,
            request_frame_calls: u32,
            server_credits: u32,
            feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
        }

        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, mut server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let peer = Arc::new(Mutex::new(PeerState {
            table: Some(ObjectTable::with_session(1).expect("table")),
            ..PeerState::default()
        }));
        let peer_cb = Arc::clone(&peer);

        transport.set_step_hook(move |srv| {
            let mut st = peer_cb.lock().expect("lock peer");
            let mut buf = [0_u8; MAX_FRAME_V2];
            let mut out = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode queued")
                };
                match decoded.request {
                    Request::SurfaceCommitV2 {
                        seq, buffer, trace, ..
                    } => {
                        if trace == 0 {
                            st.server_credits = st.server_credits.saturating_sub(1);
                        }
                        let n = encode_event(
                            buffer,
                            &Event::BufferReleased { commit_seq: seq },
                            &mut out,
                        )
                        .expect("encode release");
                        srv.post(&out[..n]).expect("post release");
                        if let Some(fb) = st.feedbacks.remove(&(decoded.object, seq)) {
                            let _ = st.table.as_mut().expect("table").remove(fb);
                            let n = encode_event(
                                fb,
                                &Event::PresentationPresented {
                                    commit_seq: seq,
                                    time: 16_666_667,
                                    trace,
                                },
                                &mut out,
                            )
                            .expect("encode presented");
                            srv.post(&out[..n]).expect("post presented");
                        }
                    }
                    Request::BufferDestroy
                    | Request::AppViewDestroy
                    | Request::SurfaceDestroy
                    | Request::FrameCreditDestroy
                    | Request::PresentationFeedbackDestroy => {
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode call")
                };
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match decoded.request {
                    Request::Hello {
                        session_version, ..
                    } => {
                        let neg = session_version.min(2);
                        st.table = Some(ObjectTable::with_session(neg).expect("v2 table"));
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 16,
                                output_height: 16,
                                session_version: neg,
                                interfaces: InterfaceList::new(),
                            },
                            &mut out,
                        )
                        .expect("encode welcome");
                        srv.reply(&out[..n]).expect("reply welcome");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFrame {
                        new_id, version, ..
                    } => {
                        st.request_frame_calls += 1;
                        st.credit_obj = Some(new_id);
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::FrameCredit, version)
                            .expect("fc");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFeedback {
                        new_id,
                        version,
                        commit_seq,
                        ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                            .expect("fb");
                        st.feedbacks.insert((decoded.object, commit_seq), new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    _ => {}
                }
            }
        });

        let post_credit = |srv: &mut kosmo_client::ChannelServerEnd,
                           peer: &Arc<Mutex<PeerState>>,
                           target_ns: u64| {
            let mut st = peer.lock().expect("lock");
            if st.server_credits < MAX_LOCAL_FRAME_CREDITS {
                st.server_credits += 1;
                let credit = st.credit_obj.expect("credit obj");
                let mut ev = [0_u8; MAX_FRAME_V2];
                let n = encode_event(
                    credit,
                    &Event::FrameCredit {
                        target_time: target_ns,
                        interval_ns: FALLBACK_FRAME_INTERVAL_NS,
                    },
                    &mut ev,
                )
                .expect("encode credit");
                srv.post(&ev[..n]).expect("post credit");
            }
        };

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(4, 4).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create_surface");

        // Animation 1: request_frame creates the single persistent FrameCredit.
        backend.request_frame(s).expect("req 1");
        post_credit(&mut server, &peer, 16_666_667);
        let mut events = Vec::new();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, PlatformEvent::Frame { .. }))
        );
        backend
            .present(s, &[DamageRect::new(0, 0, 4, 4).unwrap()])
            .expect("present 1");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));

        // Surface is now idle. Two vblanks fire on server, saturating server credits at 2.
        post_credit(&mut server, &peer, 33_333_334);
        post_credit(&mut server, &peer, 50_000_001);
        assert_eq!(peer.lock().expect("lock").server_credits, 2);
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Idle));
        assert!(events.is_empty(), "idle surface must receive zero Frames");

        // Animation 2 starts while server is saturated at 2 (cannot send a 3rd Credit):
        // DisplayBackend serves Frame immediately from local mirrored credits without stall,
        // and does NOT create a second FrameCredit object.
        backend.request_frame(s).expect("req 2");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, PlatformEvent::Frame { surface, .. } if *surface == s)),
            "second animation must receive Frame when server credits saturated at 2"
        );
        assert_eq!(peer.lock().expect("lock").request_frame_calls, 1);
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn overflow_dropped_older_feedback_is_reclaimed_when_newer_feedback_arrives() {
        use std::sync::Mutex;

        use kosmo_proto::MAX_FRAME_V2;

        #[derive(Default)]
        struct PeerState {
            table: Option<ObjectTable>,
            feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
            destroyed_feedbacks: Vec<ObjectId>,
        }

        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, _server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let peer = Arc::new(Mutex::new(PeerState {
            table: Some(ObjectTable::with_session(1).expect("table")),
            ..PeerState::default()
        }));
        let peer_cb = Arc::clone(&peer);

        transport.set_step_hook(move |srv| {
            let mut st = peer_cb.lock().expect("lock peer");
            let mut buf = [0_u8; MAX_FRAME_V2];
            let mut out = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode queued")
                };
                match decoded.request {
                    Request::SurfaceCommitV2 {
                        seq, buffer, trace, ..
                    } => {
                        let n = encode_event(
                            buffer,
                            &Event::BufferReleased { commit_seq: seq },
                            &mut out,
                        )
                        .expect("release");
                        srv.post(&out[..n]).expect("post release");
                        // Simulate overflow dropping commit 1's feedback while delivering commit 2's.
                        if seq == 2
                            && let Some(fb) = st.feedbacks.remove(&(decoded.object, seq))
                        {
                            let _ = st.table.as_mut().expect("table").remove(fb);
                            let n = encode_event(
                                fb,
                                &Event::PresentationPresented {
                                    commit_seq: seq,
                                    time: 33_333_334,
                                    trace,
                                },
                                &mut out,
                            )
                            .expect("presented");
                            srv.post(&out[..n]).expect("post presented");
                        }
                    }
                    Request::PresentationFeedbackDestroy => {
                        st.destroyed_feedbacks.push(decoded.object);
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    Request::BufferDestroy | Request::AppViewDestroy | Request::SurfaceDestroy => {
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode call")
                };
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match decoded.request {
                    Request::Hello {
                        session_version, ..
                    } => {
                        let neg = session_version.min(2);
                        st.table = Some(ObjectTable::with_session(neg).expect("v2 table"));
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 16,
                                output_height: 16,
                                session_version: neg,
                                interfaces: InterfaceList::new(),
                            },
                            &mut out,
                        )
                        .expect("welcome");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFeedback {
                        new_id,
                        version,
                        commit_seq,
                        ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                            .expect("fb");
                        st.feedbacks.insert((decoded.object, commit_seq), new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    _ => {}
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(4, 4).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create_surface");
        let dmg = [DamageRect::new(0, 0, 4, 4).unwrap()];

        // Commit 1: released, but its feedback is dropped by simulated overflow.
        backend.present(s, &dmg).expect("present 1");
        let mut events = Vec::new();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert_eq!(backend.pending_feedback_count(), 1);

        // Commit 2: its Presented feedback arrives and must reclaim commit 1's lost feedback.
        backend.present(s, &dmg).expect("present 2");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert_eq!(backend.pending_feedback_count(), 0);
        // Pump queued PresentationFeedback.Destroy to peer.
        let _ = backend.wait(None, &mut events);
        assert_eq!(
            peer.lock().expect("lock").destroyed_feedbacks.len(),
            1,
            "lost older feedback must be explicitly destroyed on newer feedback delivery"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn discarded_newer_commit_does_not_reclaim_older_pending_feedback() {
        use std::sync::Mutex;

        use kosmo_proto::MAX_FRAME_V2;

        #[derive(Default)]
        struct PeerState {
            table: Option<ObjectTable>,
            feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
            destroyed_feedbacks: Vec<ObjectId>,
            commit1_fb: Option<ObjectId>,
        }

        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, mut server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let peer = Arc::new(Mutex::new(PeerState {
            table: Some(ObjectTable::with_session(1).expect("table")),
            ..PeerState::default()
        }));
        let peer_cb = Arc::clone(&peer);

        transport.set_step_hook(move |srv| {
            let mut st = peer_cb.lock().expect("lock peer");
            let mut buf = [0_u8; MAX_FRAME_V2];
            let mut out = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode queued")
                };
                match decoded.request {
                    Request::SurfaceCommitV2 {
                        seq, buffer, trace, ..
                    } => {
                        let n = encode_event(
                            buffer,
                            &Event::BufferReleased { commit_seq: seq },
                            &mut out,
                        )
                        .expect("release");
                        srv.post(&out[..n]).expect("post release");
                        // Commit 1 stays latched awaiting presentation; commit 2 is immediately
                        // Discarded due to zero-credit backpressure BEFORE commit 1 presents.
                        if seq == 1 {
                            st.commit1_fb = st.feedbacks.remove(&(decoded.object, seq));
                        } else if seq == 2
                            && let Some(fb2) = st.feedbacks.remove(&(decoded.object, seq))
                        {
                            let _ = st.table.as_mut().expect("table").remove(fb2);
                            let n = encode_event(
                                fb2,
                                &Event::PresentationDiscarded {
                                    commit_seq: seq,
                                    trace,
                                },
                                &mut out,
                            )
                            .expect("discarded");
                            srv.post(&out[..n]).expect("post discarded");
                        }
                    }
                    Request::PresentationFeedbackDestroy => {
                        st.destroyed_feedbacks.push(decoded.object);
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    Request::BufferDestroy | Request::AppViewDestroy | Request::SurfaceDestroy => {
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode call")
                };
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match decoded.request {
                    Request::Hello {
                        session_version, ..
                    } => {
                        let neg = session_version.min(2);
                        st.table = Some(ObjectTable::with_session(neg).expect("v2 table"));
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 16,
                                output_height: 16,
                                session_version: neg,
                                interfaces: InterfaceList::new(),
                            },
                            &mut out,
                        )
                        .expect("welcome");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFeedback {
                        new_id,
                        version,
                        commit_seq,
                        ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                            .expect("fb");
                        st.feedbacks.insert((decoded.object, commit_seq), new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    _ => {}
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(4, 4).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create_surface");
        let dmg = [DamageRect::new(0, 0, 4, 4).unwrap()];

        backend.present(s, &dmg).expect("present 1");
        let mut events = Vec::new();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert_eq!(backend.pending_feedback_count(), 1);

        // Commit 2 receives Discarded BEFORE commit 1 presents: commit 1's feedback must survive!
        backend.present(s, &dmg).expect("present 2");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert!(events.contains(&PlatformEvent::PresentationFeedback {
            surface: s,
            commit_seq: 2,
            outcome: PresentationOutcome::Discarded,
        }));
        assert_eq!(
            backend.pending_feedback_count(),
            1,
            "Discarded(2) must not reclaim earlier latched commit 1's feedback"
        );
        assert!(peer.lock().expect("lock").destroyed_feedbacks.is_empty());

        // Now server finishes presenting commit 1: client receives Presented(1) cleanly.
        let fb1 = peer.lock().expect("lock").commit1_fb.expect("fb1");
        let mut enc = [0_u8; MAX_FRAME_V2];
        let n = encode_event(
            fb1,
            &Event::PresentationPresented {
                commit_seq: 1,
                time: 16_666_667,
                trace: 0,
            },
            &mut enc,
        )
        .expect("presented 1");
        server.post(&enc[..n]).expect("post presented 1");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert!(events.contains(&PlatformEvent::PresentationFeedback {
            surface: s,
            commit_seq: 1,
            outcome: PresentationOutcome::Presented {
                time: MonoTime::from_nanos(16_666_667),
            },
        }));
        assert_eq!(backend.pending_feedback_count(), 0);
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn request_frame_after_saturated_traced_commit_release_delivers_frame() {
        use std::sync::Mutex;

        use kosmo_proto::MAX_FRAME_V2;
        use kosmo_types::{FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet};

        #[derive(Default)]
        struct PeerState {
            table: Option<ObjectTable>,
            surface_obj: Option<ObjectId>,
            keyboard_obj: Option<ObjectId>,
            credit_obj: Option<ObjectId>,
            server_credits: u32,
            feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
        }

        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, mut server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let peer = Arc::new(Mutex::new(PeerState {
            table: Some(ObjectTable::with_session(1).expect("table")),
            ..PeerState::default()
        }));
        let peer_cb = Arc::clone(&peer);

        transport.set_step_hook(move |srv| {
            let mut st = peer_cb.lock().expect("lock peer");
            let mut buf = [0_u8; MAX_FRAME_V2];
            let mut out = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode queued")
                };
                match decoded.request {
                    Request::SurfaceCommitV2 {
                        seq, buffer, trace, ..
                    } => {
                        if trace == 0 {
                            st.server_credits = st.server_credits.saturating_sub(1);
                        }
                        let n = encode_event(
                            buffer,
                            &Event::BufferReleased { commit_seq: seq },
                            &mut out,
                        )
                        .expect("release");
                        srv.post(&out[..n]).expect("post release");
                        if let Some(fb) = st.feedbacks.remove(&(decoded.object, seq)) {
                            let _ = st.table.as_mut().expect("table").remove(fb);
                            let n = encode_event(
                                fb,
                                &Event::PresentationPresented {
                                    commit_seq: seq,
                                    time: 50_000_001,
                                    trace,
                                },
                                &mut out,
                            )
                            .expect("presented");
                            srv.post(&out[..n]).expect("post presented");
                        }
                    }
                    Request::BufferDestroy
                    | Request::AppViewDestroy
                    | Request::SurfaceDestroy
                    | Request::FrameCreditDestroy
                    | Request::PresentationFeedbackDestroy
                    | Request::KeyboardDestroy
                    | Request::SeatDestroy => {
                        let _ = st.table.as_mut().expect("table").remove(decoded.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let decoded = {
                    let table = st.table.as_ref().expect("table");
                    decode_request(&buf[..len], table).expect("decode call")
                };
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match decoded.request {
                    Request::Hello {
                        session_version, ..
                    } => {
                        let neg = session_version.min(2);
                        st.table = Some(ObjectTable::with_session(neg).expect("v2 table"));
                        let mut interfaces = InterfaceList::new();
                        let _ = interfaces.push(kosmo_proto::InterfaceOffer {
                            interface: InterfaceId::Seat,
                            version: neg,
                        });
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 16,
                                output_height: 16,
                                session_version: neg,
                                interfaces,
                            },
                            &mut out,
                        )
                        .expect("welcome");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::Bind {
                        interface,
                        version,
                        new_id,
                        ..
                    } => {
                        let iface = InterfaceId::from_raw(interface).expect("iface");
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, iface, version)
                            .expect("bind");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SeatGetKeyboard {
                        new_id, version, ..
                    } => {
                        st.keyboard_obj = Some(new_id);
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Keyboard, version)
                            .expect("kb");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        st.surface_obj = Some(new_id);
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFrame {
                        new_id, version, ..
                    } => {
                        st.credit_obj = Some(new_id);
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::FrameCredit, version)
                            .expect("fc");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    Request::SurfaceRequestFeedback {
                        new_id,
                        version,
                        commit_seq,
                        ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                            .expect("fb");
                        st.feedbacks.insert((decoded.object, commit_seq), new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("send");
                    }
                    _ => {}
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");
        let s = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(4, 4).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create_surface");
        let dmg = [DamageRect::new(0, 0, 4, 4).unwrap()];

        // Establish persistent FrameCredit and saturate server + local credits to 2.
        backend.request_frame(s).expect("req 1");
        let (credit_obj, surf_obj, kb_obj) = {
            let mut st = peer.lock().expect("lock");
            st.server_credits = 2;
            (
                st.credit_obj.expect("credit"),
                st.surface_obj.expect("surface"),
                st.keyboard_obj.expect("kb"),
            )
        };
        let mut enc = [0_u8; MAX_FRAME_V2];
        for t in [16_666_667_u64, 33_333_334_u64] {
            let n = encode_event(
                credit_obj,
                &Event::FrameCredit {
                    target_time: t,
                    interval_ns: FALLBACK_FRAME_INTERVAL_NS,
                },
                &mut enc,
            )
            .expect("credit");
            server.post(&enc[..n]).expect("post credit");
        }
        let mut events = Vec::new();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));

        // Deliver a traced KeyboardKeyV2 so the next commit carries `trace != 0`
        // (leaving server credits saturated at 2 with no new wire Credit forthcoming).
        let n = encode_event(
            kb_obj,
            &Event::KeyboardKeyV2 {
                surface: surf_obj,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Char('a'),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(40_000_000),
                    synthetic: false,
                },
                trace: 777,
            },
            &mut enc,
        )
        .expect("key v2");
        server.post(&enc[..n]).expect("post key v2");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));

        // Present traced commit (`in_flight = true`); server immediately posts
        // BufferReleased (and does NOT decrement server_credits from 2) when stepped,
        // without the client having popped Released via wait() yet.
        backend.present(s, &dmg).expect("traced present");
        // Simulate server stepping and posting BufferReleased before request_frame().
        let _ = backend.wait(Some(MonoTime::ZERO), &mut Vec::new());
        // Now present a second traced commit so `in_flight = true`, let the server
        // post BufferReleased onto the transport, and call `request_frame(s)` BEFORE
        // `wait()` pops `Released`: `drain_wire_nonblocking()` sets `release_queued = true`
        // while `in_flight` is still `true`, and `request_frame` must still emit `Frame`.
        backend.present(s, &dmg).expect("second traced present");
        {
            let st = peer.lock().expect("lock");
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = server.take_queued(&mut buf) {
                let decoded =
                    decode_request(&buf[..len], st.table.as_ref().expect("table")).expect("decode");
                if let Request::SurfaceCommitV2 { seq, buffer, .. } = decoded.request {
                    let n =
                        encode_event(buffer, &Event::BufferReleased { commit_seq: seq }, &mut enc)
                            .expect("release");
                    server.post(&enc[..n]).expect("post release");
                }
            }
            assert_eq!(st.server_credits, 2);
        }

        backend
            .request_frame(s)
            .expect("request_frame with release queued");
        events.clear();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        let rel_idx = events
            .iter()
            .position(|e| matches!(e, PlatformEvent::Released { surface } if *surface == s))
            .expect("Released must arrive");
        let frame_idx = events
            .iter()
            .position(|e| matches!(e, PlatformEvent::Frame { surface, .. } if *surface == s))
            .expect("Frame must arrive without stalling when credits are saturated at 2");
        assert!(
            rel_idx < frame_idx,
            "Released must precede Frame in event order"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn non_shell_v2_overlay_returns_backend_and_dialog_auto_acks_configure_serial() {
        use std::sync::Mutex;

        use kosmo_proto::MAX_FRAME_V2;

        #[derive(Default)]
        struct PeerState {
            table: Option<ObjectTable>,
            acked_serials: Vec<(ObjectId, u32)>,
        }

        let clock = Arc::new(AtomicU64::new(0));
        let t_clock = Arc::clone(&clock);
        let (mut transport, _srv) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(t_clock.load(Ordering::Relaxed))
        });
        let peer = Arc::new(Mutex::new(PeerState {
            table: Some(ObjectTable::with_session(1).expect("table")),
            acked_serials: Vec::new(),
        }));
        let peer_cb = Arc::clone(&peer);

        transport.set_step_hook(move |srv| {
            let mut st = peer_cb.lock().expect("lock peer");
            let mut buf = [0_u8; MAX_FRAME_V2];
            let mut out = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let dec =
                    decode_request(&buf[..len], st.table.as_ref().expect("table")).expect("decode");
                match dec.request {
                    Request::AppViewAckConfigure { serial } => {
                        st.acked_serials.push((dec.object, serial));
                    }
                    Request::AppViewDestroy
                    | Request::SurfaceDestroy
                    | Request::BufferDestroy
                    | Request::PopupDestroy => {
                        let _ = st.table.as_mut().expect("table").remove(dec.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let dec =
                    decode_request(&buf[..len], st.table.as_ref().expect("table")).expect("decode");
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match dec.request {
                    Request::Hello {
                        session_version, ..
                    } => {
                        let neg = session_version.min(2);
                        st.table = Some(ObjectTable::with_session(neg).expect("v2 table"));
                        // Ordinary app session: Welcome intentionally omits ShellManager.
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 64,
                                output_height: 48,
                                session_version: neg,
                                interfaces: InterfaceList::new(),
                            },
                            &mut out,
                        )
                        .expect("welcome");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("reply");
                    }
                    Request::CreateDialog {
                        new_id, version, ..
                    } => {
                        st.table
                            .as_mut()
                            .expect("table")
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("dlg");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut out,
                        )
                        .expect("reply");
                        srv.reply(&out[..n]).expect("reply");
                        let cfg = encode_event(
                            new_id,
                            &Event::AppViewConfigureV2 {
                                width: 48,
                                height: 32,
                                serial: 42,
                            },
                            &mut out,
                        )
                        .expect("cfg v2");
                        srv.post(&out[..cfg]).expect("post cfg v2");
                    }
                    other => panic!("unexpected call: {other:?}"),
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect");

        // Ordinary app session requesting Overlay gets PlatformError::Backend (never Unsupported).
        assert_eq!(
            backend.create_surface(SurfaceRequest {
                role: SurfaceRole::Overlay,
                size: PixelSize::new(16, 16).unwrap(),
                format: PixelFormat::Rgba8Premul,
            }),
            Err(PlatformError::Backend)
        );

        // Session stays healthy: Dialog succeeds and automatically acks v2 Configure serial 42.
        let dlg = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Dialog {
                    parent: None,
                    modal: true,
                },
                size: PixelSize::new(48, 32).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create Dialog");
        let mut events = Vec::new();
        assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
        assert_eq!(
            events,
            vec![PlatformEvent::Configure {
                surface: dlg,
                size: PixelSize::new(48, 32).unwrap(),
            }]
        );
        // Pump the peer step hook via a zero-deadline wait so queued AppViewAckConfigure(42) is decoded.
        events.clear();
        let _ = backend.wait(Some(MonoTime::ZERO), &mut events);
        let acked = peer.lock().expect("lock").acked_serials.clone();
        assert_eq!(acked.len(), 1);
        assert_eq!(acked[0].1, 42);
        backend.destroy_surface(dlg).expect("destroy Dialog");
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn v2_shell_v1_unsupported_overlay_placement_cleanup_and_dialog_popup_cascade() {
        use std::sync::Mutex;

        use kosmo_proto::{InterfaceOffer, MAX_FRAME_V2, ShellRequest};

        // Part 1: v2 session advertising ShellManager v1 only -> Overlay returns Unsupported.
        {
            let clock = Arc::new(AtomicU64::new(0));
            let t_clock = Arc::clone(&clock);
            let (mut transport, _srv) = ChannelTransport::new_pair(move || {
                MonoTime::from_nanos(t_clock.load(Ordering::Relaxed))
            });
            let table = Arc::new(Mutex::new(ObjectTable::with_session(1).expect("table")));
            let table_cb = Arc::clone(&table);
            transport.set_step_hook(move |srv| {
                let mut tbl = table_cb.lock().expect("lock");
                let mut buf = [0_u8; MAX_FRAME_V2];
                let mut out = [0_u8; MAX_FRAME_V2];
                while let Some((len, mem)) = srv.take_call(&mut buf) {
                    let dec = decode_request(&buf[..len], &tbl).expect("decode");
                    if let Some(m) = mem {
                        srv.drop_memory(m);
                    }
                    if let Request::Hello {
                        session_version, ..
                    } = dec.request
                    {
                        let neg = session_version.min(2);
                        *tbl = ObjectTable::with_session(neg).expect("v2 table");
                        let mut ifaces = InterfaceList::new();
                        ifaces
                            .push(InterfaceOffer {
                                interface: InterfaceId::ShellManager,
                                version: 1,
                            })
                            .expect("push");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 64,
                                output_height: 48,
                                session_version: neg,
                                interfaces: ifaces,
                            },
                            &mut out,
                        )
                        .expect("welcome");
                        srv.reply(&out[..n]).expect("reply");
                    }
                }
            });
            let mut backend = DisplayBackend::from_transport_with_virtual_clock(
                transport,
                clock,
                BTreeMap::new(),
            )
            .expect("connect v1 shell manager");
            assert_eq!(
                backend.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(16, 16).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::Unsupported)
            );
            backend.shutdown().expect("shutdown");
        }

        // Part 2: Overlay placement rejection cleans up all wire objects & returns InvalidArgument,
        // and destroying Main does not cascade-close a Popup whose parent is a surviving Dialog.
        {
            struct State {
                table: ObjectTable,
                destroyed_shell_surfaces: u32,
                destroyed_surfaces: u32,
                destroyed_buffers: u32,
            }
            let clock = Arc::new(AtomicU64::new(0));
            let t_clock = Arc::clone(&clock);
            let (mut transport, _srv) = ChannelTransport::new_pair(move || {
                MonoTime::from_nanos(t_clock.load(Ordering::Relaxed))
            });
            let state = Arc::new(Mutex::new(State {
                table: ObjectTable::with_session(1).expect("table"),
                destroyed_shell_surfaces: 0,
                destroyed_surfaces: 0,
                destroyed_buffers: 0,
            }));
            let st_cb = Arc::clone(&state);
            transport.set_step_hook(move |srv| {
                let mut st = st_cb.lock().expect("lock");
                let mut buf = [0_u8; MAX_FRAME_V2];
                let mut out = [0_u8; MAX_FRAME_V2];
                let ok_reply = |srv: &mut kosmo_client::ChannelServerEnd,
                                out: &mut [u8; MAX_FRAME_V2]| {
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        out,
                    )
                    .expect("reply");
                    srv.reply(&out[..n]).expect("reply");
                };
                while let Some(len) = srv.take_queued(&mut buf) {
                    let dec = decode_request(&buf[..len], &st.table).expect("decode queued");
                    match dec.request {
                        Request::SurfaceDestroy => {
                            st.destroyed_surfaces += 1;
                            let _ = st.table.remove(dec.object);
                        }
                        Request::BufferDestroy => {
                            st.destroyed_buffers += 1;
                            let _ = st.table.remove(dec.object);
                        }
                        Request::Shell(ShellRequest::DestroySurface) => {
                            st.destroyed_shell_surfaces += 1;
                            let _ = st.table.remove(dec.object);
                        }
                        Request::AppViewDestroy
                        | Request::PopupDestroy
                        | Request::Shell(ShellRequest::DestroyManager) => {
                            let _ = st.table.remove(dec.object);
                        }
                        _ => {}
                    }
                }
                while let Some((len, mem)) = srv.take_call(&mut buf) {
                    if let Some(m) = mem {
                        srv.drop_memory(m);
                    }
                    let dec = decode_request(&buf[..len], &st.table).expect("decode call");
                    match dec.request {
                        Request::Hello {
                            session_version, ..
                        } => {
                            let neg = session_version.min(2);
                            st.table = ObjectTable::with_session(neg).expect("v2 table");
                            let mut ifaces = InterfaceList::new();
                            ifaces
                                .push(InterfaceOffer {
                                    interface: InterfaceId::ShellManager,
                                    version: 2,
                                })
                                .expect("push");
                            let n = encode_event(
                                ObjectId::SESSION,
                                &Event::Welcome {
                                    epoch: Epoch::new(1),
                                    formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                    output_width: 64,
                                    output_height: 48,
                                    session_version: neg,
                                    interfaces: ifaces,
                                },
                                &mut out,
                            )
                            .expect("welcome");
                            srv.reply(&out[..n]).expect("reply");
                        }
                        Request::Bind {
                            version, new_id, ..
                        } => {
                            st.table
                                .insert_client(new_id, InterfaceId::ShellManager, version)
                                .expect("bind");
                            ok_reply(srv, &mut out);
                        }
                        Request::CreateBuffer {
                            new_id, version, ..
                        } => {
                            st.table
                                .insert_client(new_id, InterfaceId::Buffer, version)
                                .expect("buf");
                            ok_reply(srv, &mut out);
                        }
                        Request::CreateSurface {
                            new_id, version, ..
                        } => {
                            st.table
                                .insert_client(new_id, InterfaceId::Surface, version)
                                .expect("surf");
                            ok_reply(srv, &mut out);
                        }
                        Request::CreateAppView {
                            new_id, version, ..
                        }
                        | Request::CreateDialog {
                            new_id, version, ..
                        } => {
                            st.table
                                .insert_client(new_id, InterfaceId::AppView, version)
                                .expect("view");
                            ok_reply(srv, &mut out);
                        }
                        Request::CreatePopup {
                            new_id, version, ..
                        } => {
                            st.table
                                .insert_client(new_id, InterfaceId::Popup, version)
                                .expect("popup");
                            ok_reply(srv, &mut out);
                        }
                        Request::Shell(ShellRequest::CreateShellSurface {
                            new_id,
                            version,
                            ..
                        }) => {
                            st.table
                                .insert_client(new_id, InterfaceId::ShellSurface, version)
                                .expect("shell surface");
                            ok_reply(srv, &mut out);
                        }
                        Request::Shell(ShellRequest::SetPlacementV2 { .. }) => {
                            // Simulate a server rejecting placement (e.g. encroaches reserved strip).
                            let n = encode_event(
                                ObjectId::SESSION,
                                &Event::Reply {
                                    status: ReplyStatus::Error(CallError::InvalidArgument),
                                    detail: 0,
                                },
                                &mut out,
                            )
                            .expect("reject");
                            srv.reply(&out[..n]).expect("reply");
                        }
                        other => panic!("unexpected call: {other:?}"),
                    }
                }
            });
            let mut backend = DisplayBackend::from_transport_with_virtual_clock(
                transport,
                clock,
                BTreeMap::new(),
            )
            .expect("connect");

            // Both full-height (retry_y == 0) and partial-height (retry rejected) must fail cleanly.
            assert_eq!(
                backend.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(64, 48).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::InvalidArgument)
            );
            assert_eq!(
                backend.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(64, 40).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::InvalidArgument)
            );
            assert_eq!(backend.live_surface_count(), 0);
            assert_eq!(backend.live_buffer_count(), 0);
            // Pump queued destroy requests and confirm both failed overlays cleaned up wire objects.
            let mut evs = Vec::new();
            let _ = backend.wait(Some(MonoTime::ZERO), &mut evs);
            {
                let st = state.lock().expect("lock");
                assert_eq!(st.destroyed_shell_surfaces, 2);
                assert_eq!(st.destroyed_surfaces, 2);
                assert_eq!(st.destroyed_buffers, 2);
            }

            // Main -> Dialog -> Popup: destroying Main must NOT locally cascade-close Popup,
            // while destroying Dialog MUST locally cascade-close Popup.
            let main_s = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: PixelSize::new(64, 48).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("main");
            let dlg_s = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Dialog {
                        parent: Some(main_s),
                        modal: true,
                    },
                    size: PixelSize::new(48, 32).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("dialog");
            let pop_s = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Popup {
                        parent: dlg_s,
                        anchor: DamageRect::new(4, 4, 8, 8).unwrap(),
                    },
                    size: PixelSize::new(16, 12).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("popup");

            backend.destroy_surface(main_s).expect("destroy main");
            evs.clear();
            let _ = backend.wait(Some(MonoTime::ZERO), &mut evs);
            assert!(
                !evs.iter().any(
                    |e| matches!(*e, PlatformEvent::SurfaceClosed { surface } if surface == pop_s)
                ),
                "destroying Main must not cascade-close Popup parented to surviving Dialog"
            );

            backend.destroy_surface(dlg_s).expect("destroy dialog");
            evs.clear();
            let _ = backend.wait(Some(MonoTime::ZERO), &mut evs);
            assert!(
                evs.iter().any(
                    |e| matches!(*e, PlatformEvent::SurfaceClosed { surface } if surface == pop_s)
                ),
                "destroying Dialog must cascade-close its direct child Popup"
            );
            backend.destroy_surface(pop_s).expect("destroy popup");
            backend.shutdown().expect("shutdown");
        }
    }

    #[test]
    fn subscribe_output_updates_v2_delivers_caps_changed_and_resubscribes_on_reconnect() {
        use std::sync::Mutex;

        use kosmo_client::ChannelServerEnd;
        use kosmo_proto::{InterfaceOffer, OutputTransform};

        #[derive(Default)]
        struct PeerState {
            epoch: u64,
            bind_output_count: usize,
            output_obj: Option<ObjectId>,
            server_ends: Vec<ChannelServerEnd>,
        }

        let state = Arc::new(Mutex::new(PeerState::default()));
        let clock = Arc::new(AtomicU64::new(0));

        let make_transport = {
            let state = Arc::clone(&state);
            let clock = Arc::clone(&clock);
            move || -> Result<ChannelTransport, TransportError> {
                let clk = Arc::clone(&clock);
                let (mut transport, srv_end) = ChannelTransport::new_pair(move || {
                    MonoTime::from_nanos(clk.load(Ordering::Relaxed))
                });
                let epoch = {
                    let mut st = state.lock().unwrap();
                    st.epoch += 1;
                    st.server_ends.push(srv_end);
                    st.epoch
                };
                let hook_state = Arc::clone(&state);
                let mut table = ObjectTable::with_session(1).expect("table");
                transport.set_step_hook(move |srv| {
                    let mut frame = [0_u8; MAX_FRAME];
                    while let Some(len) = srv.take_queued(&mut frame) {
                        let dec = decode_request(&frame[..len], &table).expect("decode queued");
                        match dec.request {
                            Request::OutputDestroy
                            | Request::KeyboardDestroy
                            | Request::SeatDestroy => {
                                let _ = table.remove(dec.object);
                            }
                            _ => {}
                        }
                    }
                    while let Some((len, mem)) = srv.take_call(&mut frame) {
                        if let Some(m) = mem {
                            srv.drop_memory(m);
                        }
                        let dec = decode_request(&frame[..len], &table).expect("decode call");
                        let mut rep = [0_u8; MAX_FRAME];
                        match dec.request {
                            Request::Hello { .. } => {
                                table = ObjectTable::with_session(2).expect("v2 table");
                                let mut ifaces = InterfaceList::new();
                                let _ = ifaces.push(InterfaceOffer {
                                    interface: InterfaceId::Seat,
                                    version: 2,
                                });
                                let _ = ifaces.push(InterfaceOffer {
                                    interface: InterfaceId::Output,
                                    version: 1,
                                });
                                let n = encode_event(
                                    ObjectId::SESSION,
                                    &Event::Welcome {
                                        epoch: Epoch::new(epoch),
                                        formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                        output_width: 320,
                                        output_height: 200,
                                        session_version: 2,
                                        interfaces: ifaces,
                                    },
                                    &mut rep,
                                )
                                .unwrap();
                                srv.reply(&rep[..n]).unwrap();
                            }
                            Request::Bind {
                                interface,
                                version,
                                new_id,
                                ..
                            } => {
                                let iface = InterfaceId::from_raw(interface).unwrap();
                                table.insert_client(new_id, iface, version).unwrap();
                                let n = encode_event(
                                    ObjectId::SESSION,
                                    &Event::Reply {
                                        status: ReplyStatus::Ok,
                                        detail: 0,
                                    },
                                    &mut rep,
                                )
                                .unwrap();
                                srv.reply(&rep[..n]).unwrap();
                                if iface == InterfaceId::Output {
                                    let mut st = hook_state.lock().unwrap();
                                    st.bind_output_count += 1;
                                    st.output_obj = Some(new_id);
                                    for ev in [
                                        Event::OutputGeometry {
                                            output_id: 0,
                                            x: 0,
                                            y: 0,
                                            logical_width: 320,
                                            logical_height: 200,
                                            transform: OutputTransform::Normal,
                                            scale_num: 1,
                                            scale_den: 1,
                                        },
                                        Event::OutputModeChanged {
                                            output_id: 0,
                                            logical_width: 320,
                                            logical_height: 200,
                                            refresh_millihz: 60_000,
                                        },
                                        Event::OutputDone { output_id: 0 },
                                    ] {
                                        let en = encode_event(new_id, &ev, &mut rep).unwrap();
                                        srv.post(&rep[..en]).unwrap();
                                    }
                                }
                            }
                            Request::SeatGetKeyboard {
                                new_id, version, ..
                            } => {
                                table
                                    .insert_client(new_id, InterfaceId::Keyboard, version)
                                    .unwrap();
                                let n = encode_event(
                                    ObjectId::SESSION,
                                    &Event::Reply {
                                        status: ReplyStatus::Ok,
                                        detail: 0,
                                    },
                                    &mut rep,
                                )
                                .unwrap();
                                srv.reply(&rep[..n]).unwrap();
                            }
                            other => panic!("unexpected call: {other:?}"),
                        }
                    }
                });
                Ok(transport)
            }
        };

        let initial_transport = make_transport().unwrap();
        let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
            initial_transport,
            Arc::clone(&clock),
            BTreeMap::new(),
            ReconnectPolicy::host_default(),
            make_transport,
            |_| {},
        )
        .expect("connect v2 backend");

        assert_eq!(backend.caps().output(), PixelSize::new(320, 200).unwrap());
        // Subscribe twice (idempotent: binds InterfaceId::Output exactly once).
        backend.subscribe_output_updates().expect("subscribe");
        backend
            .subscribe_output_updates()
            .expect("idempotent subscribe");
        assert_eq!(state.lock().unwrap().bind_output_count, 1);

        // Initial matching single-output snapshot produces no spurious CapsChanged.
        let mut evs = Vec::new();
        assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Idle));
        assert!(evs.is_empty());
        assert_eq!(backend.caps_changed_delivered(), 0);
        assert_eq!(backend.known_output_count(), 1);

        // Server adds output 1 (640x480): caps stays 320x200 until wait() delivers CapsChanged.
        let out_obj1 = state.lock().unwrap().output_obj.unwrap();
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[0];
            let mut enc = [0_u8; MAX_FRAME];
            for ev in [
                Event::OutputGeometry {
                    output_id: 1,
                    x: 320,
                    y: 0,
                    logical_width: 640,
                    logical_height: 480,
                    transform: OutputTransform::Normal,
                    scale_num: 1,
                    scale_den: 1,
                },
                Event::OutputModeChanged {
                    output_id: 1,
                    logical_width: 640,
                    logical_height: 480,
                    refresh_millihz: 60_000,
                },
                Event::OutputDone { output_id: 1 },
            ] {
                let n = encode_event(out_obj1, &ev, &mut enc).unwrap();
                srv.post(&enc[..n]).unwrap();
            }
        }
        assert_eq!(backend.caps().output(), PixelSize::new(320, 200).unwrap());
        evs.clear();
        assert_eq!(
            backend.wait(Some(MonoTime::ZERO), &mut evs),
            Ok(WaitEnd::Events)
        );
        let expected_640 = PlatformCaps::new(
            vec![PixelFormat::Rgba8Premul],
            PixelSize::new(640, 480).unwrap(),
        );
        assert_eq!(evs, vec![PlatformEvent::CapsChanged { caps: expected_640 }]);
        assert_eq!(backend.caps(), expected_640);
        assert_eq!(backend.caps_changed_delivered(), 1);
        assert_eq!(backend.known_output_count(), 2);

        // Server removes output 1 -> bounding size shrinks back to 320x200.
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[0];
            let mut enc = [0_u8; MAX_FRAME];
            for ev in [
                Event::OutputRemoved { output_id: 1 },
                Event::OutputDone { output_id: 1 },
            ] {
                let n = encode_event(out_obj1, &ev, &mut enc).unwrap();
                srv.post(&enc[..n]).unwrap();
            }
        }
        evs.clear();
        assert_eq!(
            backend.wait(Some(MonoTime::ZERO), &mut evs),
            Ok(WaitEnd::Events)
        );
        let expected_320 = PlatformCaps::new(
            vec![PixelFormat::Rgba8Premul],
            PixelSize::new(320, 200).unwrap(),
        );
        assert_eq!(evs, vec![PlatformEvent::CapsChanged { caps: expected_320 }]);
        assert_eq!(backend.caps(), expected_320);
        assert_eq!(backend.caps_changed_delivered(), 2);
        assert_eq!(backend.known_output_count(), 1);

        // Emit Session.Lost -> reconnect() must automatically re-subscribe InterfaceId::Output!
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[0];
            let mut enc = [0_u8; MAX_FRAME];
            let n = encode_event(
                ObjectId::SESSION,
                &Event::SessionLost {
                    epoch: Epoch::new(1),
                },
                &mut enc,
            )
            .unwrap();
            srv.post(&enc[..n]).unwrap();
        }
        backend.reconnect().expect("reconnect");
        assert_eq!(backend.current_epoch(), Epoch::new(2));
        assert_eq!(
            state.lock().unwrap().bind_output_count,
            2,
            "reconnect must automatically re-bind InterfaceId::Output"
        );
        let out_obj2 = state.lock().unwrap().output_obj.unwrap();
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[1];
            let mut enc = [0_u8; MAX_FRAME];
            for ev in [
                Event::OutputGeometry {
                    output_id: 1,
                    x: 320,
                    y: 0,
                    logical_width: 800,
                    logical_height: 480,
                    transform: OutputTransform::Normal,
                    scale_num: 1,
                    scale_den: 1,
                },
                Event::OutputDone { output_id: 1 },
            ] {
                let n = encode_event(out_obj2, &ev, &mut enc).unwrap();
                srv.post(&enc[..n]).unwrap();
            }
        }
        evs.clear();
        assert_eq!(
            backend.wait(Some(MonoTime::ZERO), &mut evs),
            Ok(WaitEnd::Events)
        );
        let expected_800 = PlatformCaps::new(
            vec![PixelFormat::Rgba8Premul],
            PixelSize::new(800, 480).unwrap(),
        );
        assert_eq!(evs, vec![PlatformEvent::CapsChanged { caps: expected_800 }]);
        assert_eq!(backend.caps(), expected_800);

        // Post-shutdown returns Disconnected.
        backend.shutdown().expect("shutdown");
        assert_eq!(
            backend.subscribe_output_updates(),
            Err(PlatformError::Disconnected)
        );
    }

    #[test]
    fn subscribe_output_updates_v1_peer_returns_unsupported_and_keeps_session_live() {
        let clock = Arc::new(AtomicU64::new(0));
        let clk = Arc::clone(&clock);
        let (mut transport, _srv) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)));
        let mut table = ObjectTable::with_session(1).expect("v1 table");
        transport.set_step_hook(move |srv| {
            let mut frame = [0_u8; MAX_FRAME];
            while srv.take_queued(&mut frame).is_some() {}
            while let Some((len, mem)) = srv.take_call(&mut frame) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let dec = decode_request(&frame[..len], &table).expect("decode v1 call");
                let mut rep = [0_u8; MAX_FRAME];
                match dec.request {
                    Request::Hello { .. } => {
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 64,
                                output_height: 48,
                                session_version: 1,
                                interfaces: InterfaceList::new(),
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .unwrap();
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .unwrap();
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .unwrap();
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                    }
                    other => panic!("unexpected v1 call: {other:?}"),
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect v1 backend");
        assert_eq!(
            backend.subscribe_output_updates(),
            Err(PlatformError::Unsupported)
        );
        // Session stays live after Unsupported: creating a surface still succeeds,
        // and v2-only request_frame / clipboard ports also return Unsupported cleanly.
        let sid = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(32, 24).unwrap(),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("v1 session stays live after Unsupported");
        assert_eq!(backend.request_frame(sid), Err(PlatformError::Unsupported));
        assert_eq!(
            backend.set_clipboard(
                sid,
                ClipboardSnapshot::new(vec!["text/plain".into()], b"v1".to_vec()),
            ),
            Err(PlatformError::Unsupported)
        );
        assert_eq!(
            backend.get_clipboard(sid, "text/plain"),
            Err(PlatformError::Unsupported)
        );
        backend.destroy_surface(sid).expect("destroy surface");
        backend.shutdown().expect("shutdown");
        assert_eq!(
            backend.subscribe_output_updates(),
            Err(PlatformError::Disconnected)
        );
    }

    #[test]
    fn subscribe_output_updates_drops_unconfirmed_seed_when_snapshot_omits_output_zero() {
        use kosmo_proto::{InterfaceOffer, OutputTransform};

        let clock = Arc::new(AtomicU64::new(0));
        let clk = Arc::clone(&clock);
        let (mut transport, _srv) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)));
        let mut table = ObjectTable::with_session(1).expect("table");
        transport.set_step_hook(move |srv| {
            let mut frame = [0_u8; MAX_FRAME];
            while srv.take_queued(&mut frame).is_some() {}
            while let Some((len, mem)) = srv.take_call(&mut frame) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let dec = decode_request(&frame[..len], &table).expect("decode call");
                let mut rep = [0_u8; MAX_FRAME];
                match dec.request {
                    Request::Hello { .. } => {
                        table = ObjectTable::with_session(2).expect("v2 table");
                        let mut ifaces = InterfaceList::new();
                        let _ = ifaces.push(InterfaceOffer {
                            interface: InterfaceId::Output,
                            version: 1,
                        });
                        // Stale Welcome advertises deleted output 0's 640x480 dimensions.
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 640,
                                output_height: 480,
                                session_version: 2,
                                interfaces: ifaces,
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                    }
                    Request::Bind {
                        interface,
                        version,
                        new_id,
                        ..
                    } => {
                        let iface = InterfaceId::from_raw(interface).unwrap();
                        table.insert_client(new_id, iface, version).unwrap();
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut rep,
                        )
                        .unwrap();
                        srv.reply(&rep[..n]).unwrap();
                        if iface == InterfaceId::Output {
                            // Snapshot contains ONLY output 1 (480x200); output 0 was deleted.
                            for ev in [
                                Event::OutputGeometry {
                                    output_id: 1,
                                    x: 0,
                                    y: 0,
                                    logical_width: 480,
                                    logical_height: 200,
                                    transform: OutputTransform::Normal,
                                    scale_num: 1,
                                    scale_den: 1,
                                },
                                Event::OutputModeChanged {
                                    output_id: 1,
                                    logical_width: 480,
                                    logical_height: 200,
                                    refresh_millihz: 60_000,
                                },
                                Event::OutputDone { output_id: 1 },
                            ] {
                                let en = encode_event(new_id, &ev, &mut rep).unwrap();
                                srv.post(&rep[..en]).unwrap();
                            }
                        }
                    }
                    other => panic!("unexpected call: {other:?}"),
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect v2 backend");
        assert_eq!(backend.caps().output(), PixelSize::new(640, 480).unwrap());
        backend.subscribe_output_updates().expect("subscribe");

        let mut evs = Vec::new();
        assert_eq!(
            backend.wait(Some(MonoTime::ZERO), &mut evs),
            Ok(WaitEnd::Events)
        );
        let expected_480 = PlatformCaps::new(
            vec![PixelFormat::Rgba8Premul],
            PixelSize::new(480, 200).unwrap(),
        );
        assert_eq!(evs, vec![PlatformEvent::CapsChanged { caps: expected_480 }]);
        assert_eq!(backend.known_output_count(), 1);
        assert_eq!(backend.caps().output(), PixelSize::new(480, 200).unwrap());
        assert_eq!(backend.caps_changed_delivered(), 1);
    }

    #[test]
    fn subscribe_output_updates_reconnect_clears_live_outputs_and_auto_reconnects_on_bind() {
        use std::sync::Mutex;

        use kosmo_client::ChannelServerEnd;
        use kosmo_proto::{InterfaceOffer, OutputTransform};

        #[derive(Default)]
        struct PeerState {
            epoch: u64,
            bind_output_count: usize,
            output_obj: Option<ObjectId>,
            server_ends: Vec<ChannelServerEnd>,
        }

        let state = Arc::new(Mutex::new(PeerState::default()));
        let clock = Arc::new(AtomicU64::new(0));

        let make_transport = {
            let state = Arc::clone(&state);
            let clock = Arc::clone(&clock);
            move || -> Result<ChannelTransport, TransportError> {
                let clk = Arc::clone(&clock);
                let (mut transport, srv_end) = ChannelTransport::new_pair(move || {
                    MonoTime::from_nanos(clk.load(Ordering::Relaxed))
                });
                let epoch = {
                    let mut st = state.lock().unwrap();
                    st.epoch += 1;
                    st.server_ends.push(srv_end);
                    st.epoch
                };
                let hook_state = Arc::clone(&state);
                let mut table = ObjectTable::with_session(1).expect("table");
                transport.set_step_hook(move |srv| {
                    let mut frame = [0_u8; MAX_FRAME];
                    while srv.take_queued(&mut frame).is_some() {}
                    while let Some((len, mem)) = srv.take_call(&mut frame) {
                        if let Some(m) = mem {
                            srv.drop_memory(m);
                        }
                        let dec = decode_request(&frame[..len], &table).expect("decode call");
                        let mut rep = [0_u8; MAX_FRAME];
                        match dec.request {
                            Request::Hello { .. } => {
                                table = ObjectTable::with_session(2).expect("v2 table");
                                let mut ifaces = InterfaceList::new();
                                let _ = ifaces.push(InterfaceOffer {
                                    interface: InterfaceId::Output,
                                    version: 1,
                                });
                                let n = encode_event(
                                    ObjectId::SESSION,
                                    &Event::Welcome {
                                        epoch: Epoch::new(epoch),
                                        formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                        output_width: 320,
                                        output_height: 200,
                                        session_version: 2,
                                        interfaces: ifaces,
                                    },
                                    &mut rep,
                                )
                                .unwrap();
                                srv.reply(&rep[..n]).unwrap();
                            }
                            Request::Bind {
                                interface,
                                version,
                                new_id,
                                ..
                            } => {
                                let iface = InterfaceId::from_raw(interface).unwrap();
                                table.insert_client(new_id, iface, version).unwrap();
                                let n = encode_event(
                                    ObjectId::SESSION,
                                    &Event::Reply {
                                        status: ReplyStatus::Ok,
                                        detail: 0,
                                    },
                                    &mut rep,
                                )
                                .unwrap();
                                srv.reply(&rep[..n]).unwrap();
                                if iface == InterfaceId::Output {
                                    let mut st = hook_state.lock().unwrap();
                                    st.bind_output_count += 1;
                                    st.output_obj = Some(new_id);
                                    for ev in [
                                        Event::OutputGeometry {
                                            output_id: 0,
                                            x: 0,
                                            y: 0,
                                            logical_width: 320,
                                            logical_height: 200,
                                            transform: OutputTransform::Normal,
                                            scale_num: 1,
                                            scale_den: 1,
                                        },
                                        Event::OutputDone { output_id: 0 },
                                    ] {
                                        let en = encode_event(new_id, &ev, &mut rep).unwrap();
                                        srv.post(&rep[..en]).unwrap();
                                    }
                                }
                            }
                            other => panic!("unexpected call: {other:?}"),
                        }
                    }
                });
                Ok(transport)
            }
        };

        // Part 1: Auto-reconnect inside subscribe_output_updates() when epoch 1 closes before bind.
        let initial = make_transport().unwrap();
        let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
            initial,
            Arc::clone(&clock),
            BTreeMap::new(),
            ReconnectPolicy::host_default(),
            make_transport,
            |_| {},
        )
        .expect("connect epoch 1");
        assert_eq!(backend.current_epoch(), Epoch::new(1));
        state.lock().unwrap().server_ends[0].close_server();
        backend
            .subscribe_output_updates()
            .expect("subscribe_output_updates must auto-reconnect on closed transport");
        assert_eq!(backend.current_epoch(), Epoch::new(2));
        assert_eq!(backend.reconnect_count(), 1);
        assert_eq!(state.lock().unwrap().bind_output_count, 1);

        let mut evs = Vec::new();
        assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Idle));
        assert_eq!(backend.known_output_count(), 1);
        assert_eq!(backend.caps().output(), PixelSize::new(320, 200).unwrap());

        // Part 2: Add output 1 (640x480) on epoch 2 and keep it LIVE across Session.Lost.
        let out_obj2 = state.lock().unwrap().output_obj.unwrap();
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[1];
            let mut enc = [0_u8; MAX_FRAME];
            for ev in [
                Event::OutputGeometry {
                    output_id: 1,
                    x: 320,
                    y: 0,
                    logical_width: 640,
                    logical_height: 480,
                    transform: OutputTransform::Normal,
                    scale_num: 1,
                    scale_den: 1,
                },
                Event::OutputDone { output_id: 1 },
            ] {
                let n = encode_event(out_obj2, &ev, &mut enc).unwrap();
                srv.post(&enc[..n]).unwrap();
            }
        }
        evs.clear();
        assert_eq!(
            backend.wait(Some(MonoTime::ZERO), &mut evs),
            Ok(WaitEnd::Events)
        );
        assert_eq!(backend.known_output_count(), 2);
        assert_eq!(backend.caps().output(), PixelSize::new(640, 480).unwrap());

        // Emit Session.Lost while output 1 is STILL LIVE -> epoch 3 snapshot has ONLY output 0 (320x200).
        {
            let mut st = state.lock().unwrap();
            let srv = &mut st.server_ends[1];
            let mut enc = [0_u8; MAX_FRAME];
            let n = encode_event(
                ObjectId::SESSION,
                &Event::SessionLost {
                    epoch: Epoch::new(2),
                },
                &mut enc,
            )
            .unwrap();
            srv.post(&enc[..n]).unwrap();
        }
        backend.reconnect().expect("reconnect to epoch 3");
        assert_eq!(backend.current_epoch(), Epoch::new(3));
        assert_eq!(state.lock().unwrap().bind_output_count, 2);
        evs.clear();
        assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Idle));
        assert_eq!(
            backend.known_output_count(),
            1,
            "live output 1 from prior epoch must be cleared on reconnect"
        );
        assert_eq!(backend.caps().output(), PixelSize::new(320, 200).unwrap());
    }

    #[test]
    fn clipboard_focus_serial_offer_sync_and_permission_mapping() {
        use std::sync::Mutex;

        use kosmo_proto::{ClipboardPayload, ClipboardTypeList, InterfaceOffer, MAX_FRAME_V2};
        use kosmo_types::{FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet};

        #[derive(Default)]
        struct PeerState {
            keyboard_obj: Option<ObjectId>,
            clipboard_obj: Option<ObjectId>,
            surface_objs: Vec<ObjectId>,
            seen_set_serials: Vec<u64>,
            seen_read_serials: Vec<u64>,
            reject_next_set: Option<CallError>,
            reject_next_read: Option<CallError>,
            version: u64,
            types: ClipboardTypeList,
            payload: ClipboardPayload,
            has_snapshot: bool,
        }

        let state = Arc::new(Mutex::new(PeerState::default()));
        let state_cb = Arc::clone(&state);
        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, mut server) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let mut table = ObjectTable::with_session(2).expect("v2 table");

        transport.set_step_hook(move |srv| {
            let mut frame = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut frame) {
                let dec = decode_request(&frame[..len], &table).expect("decode queued");
                match dec.request {
                    Request::BufferDestroy
                    | Request::SurfaceDestroy
                    | Request::AppViewDestroy
                    | Request::ClipboardDestroy
                    | Request::KeyboardDestroy
                    | Request::SeatDestroy => {
                        let _ = table.remove(dec.object);
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut frame) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let dec = decode_request(&frame[..len], &table).expect("decode call");
                let mut enc = [0_u8; MAX_FRAME_V2];
                match dec.request {
                    Request::Hello { .. } => {
                        let mut interfaces = InterfaceList::new();
                        let _ = interfaces.push(InterfaceOffer {
                            interface: InterfaceId::Seat,
                            version: 2,
                        });
                        let _ = interfaces.push(InterfaceOffer {
                            interface: InterfaceId::Clipboard,
                            version: 1,
                        });
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Welcome {
                                epoch: Epoch::new(1),
                                formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                output_width: 64,
                                output_height: 48,
                                session_version: 2,
                                interfaces,
                            },
                            &mut enc,
                        )
                        .expect("encode welcome");
                        srv.reply(&enc[..n]).expect("reply welcome");
                    }
                    Request::Bind {
                        interface,
                        version,
                        new_id,
                        ..
                    } => {
                        let iface = InterfaceId::from_raw(interface).expect("iface");
                        table.insert_client(new_id, iface, version).expect("bind");
                        if iface == InterfaceId::Clipboard {
                            state_cb.lock().expect("lock").clipboard_obj = Some(new_id);
                        }
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut enc,
                        )
                        .expect("encode reply");
                        srv.reply(&enc[..n]).expect("reply");
                    }
                    Request::SeatGetKeyboard {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::Keyboard, version)
                            .expect("kbd");
                        state_cb.lock().expect("lock").keyboard_obj = Some(new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut enc,
                        )
                        .expect("encode reply");
                        srv.reply(&enc[..n]).expect("reply");
                    }
                    Request::CreateBuffer {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::Buffer, version)
                            .expect("buf");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut enc,
                        )
                        .expect("encode reply");
                        srv.reply(&enc[..n]).expect("reply");
                    }
                    Request::CreateSurface {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::Surface, version)
                            .expect("surf");
                        state_cb.lock().expect("lock").surface_objs.push(new_id);
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut enc,
                        )
                        .expect("encode reply");
                        srv.reply(&enc[..n]).expect("reply");
                    }
                    Request::CreateAppView {
                        new_id, version, ..
                    } => {
                        table
                            .insert_client(new_id, InterfaceId::AppView, version)
                            .expect("view");
                        let n = encode_event(
                            ObjectId::SESSION,
                            &Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            },
                            &mut enc,
                        )
                        .expect("encode reply");
                        srv.reply(&enc[..n]).expect("reply");
                    }
                    Request::ClipboardSetSnapshot {
                        input_serial,
                        types,
                        payload,
                        ..
                    } => {
                        let mut st = state_cb.lock().expect("lock");
                        st.seen_set_serials.push(input_serial);
                        let reply = if let Some(err) = st.reject_next_set.take() {
                            Event::Reply {
                                status: ReplyStatus::Error(err),
                                detail: 0,
                            }
                        } else {
                            st.version = st.version.saturating_add(1);
                            st.types = types;
                            st.payload = payload;
                            st.has_snapshot = true;
                            let offer = Event::ClipboardOfferAvailable {
                                version: st.version,
                                types: st.types,
                            };
                            let n = encode_event(dec.object, &offer, &mut enc).expect("offer");
                            srv.post(&enc[..n]).expect("post offer");
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            }
                        };
                        let rlen =
                            encode_event(ObjectId::SESSION, &reply, &mut enc).expect("reply");
                        srv.reply(&enc[..rlen]).expect("send reply");
                    }
                    Request::ClipboardReadSnapshot {
                        input_serial,
                        wanted_type,
                        ..
                    } => {
                        let mut st = state_cb.lock().expect("lock");
                        st.seen_read_serials.push(input_serial);
                        let reply = if let Some(err) = st.reject_next_read.take() {
                            Event::Reply {
                                status: ReplyStatus::Error(err),
                                detail: 0,
                            }
                        } else {
                            if st.has_snapshot && st.types.as_slice().contains(&wanted_type) {
                                let data = Event::ClipboardSnapshotData {
                                    version: st.version,
                                    type_tag: wanted_type,
                                    payload: st.payload,
                                };
                                let n = encode_event(dec.object, &data, &mut enc).expect("data");
                                srv.post(&enc[..n]).expect("post data");
                            }
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            }
                        };
                        let rlen =
                            encode_event(ObjectId::SESSION, &reply, &mut enc).expect("reply");
                        srv.reply(&enc[..rlen]).expect("send reply");
                    }
                    other => panic!("unexpected call: {other:?}"),
                }
            }
        });

        let mut backend =
            DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
                .expect("connect v2");
        let main = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(64, 48).expect("size"),
                format: PixelFormat::Rgba8Premul,
            })
            .expect("create main");

        let (kbd_obj, surf_obj, clip_obj) = {
            let st = state.lock().expect("lock");
            (
                st.keyboard_obj.expect("kbd"),
                st.surface_objs[0],
                st.clipboard_obj.expect("clip"),
            )
        };

        // Before FocusIn, clipboard ops fail with InvalidArgument and offer types are empty.
        assert!(backend.clipboard_offer_types().is_empty());
        assert_eq!(
            backend.set_clipboard(
                main,
                ClipboardSnapshot::new(vec!["text/plain".into()], b"early".to_vec()),
            ),
            Err(PlatformError::InvalidArgument)
        );
        assert_eq!(
            backend.get_clipboard(main, "text/plain"),
            Err(PlatformError::InvalidArgument)
        );

        // Deliver FocusIn + Press (trace=10) -> Release (trace=11).
        let mut enc = [0_u8; MAX_FRAME_V2];
        let enter_len = encode_event(
            kbd_obj,
            &Event::KeyboardEnter {
                surface: surf_obj,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            },
            &mut enc,
        )
        .expect("enter");
        server.post(&enc[..enter_len]).expect("post enter");
        for (action, trace) in [(KeyAction::Press, 10_u64), (KeyAction::Release, 11_u64)] {
            let len = encode_event(
                kbd_obj,
                &Event::KeyboardKeyV2 {
                    surface: surf_obj,
                    epoch: Epoch::new(1),
                    focus_gen: FocusGen::new(1),
                    event: KeyEvent {
                        usage: HidUsage::new(0x07, 0x06),
                        meaning: KeyMeaning::Char('c'),
                        mods: ModSet::EMPTY,
                        action,
                        time: MonoTime::from_nanos(trace),
                        synthetic: false,
                    },
                    trace,
                },
                &mut enc,
            )
            .expect("key");
            server.post(&enc[..len]).expect("post key");
        }
        let mut evs = Vec::new();
        let _ = backend.wait(Some(MonoTime::ZERO), &mut evs).expect("wait");
        assert!(
            evs.iter()
                .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == main))
        );

        // SetSnapshot uses session last_input_trace == 11 (from Release) and updates offer types.
        backend
            .set_clipboard(
                main,
                ClipboardSnapshot::new(
                    vec!["application/x-kosmo-math;v=1".into(), "text/plain".into()],
                    b"42".to_vec(),
                ),
            )
            .expect("set_clipboard");
        evs.clear();
        let _ = backend
            .wait(Some(MonoTime::ZERO), &mut evs)
            .expect("wait offer");
        assert_eq!(
            backend.clipboard_offer_types(),
            &[
                "application/x-kosmo-math;v=1".to_owned(),
                "text/plain".to_owned()
            ]
        );

        let data = backend
            .get_clipboard(main, "text/plain")
            .expect("get_clipboard")
            .expect("some data");
        assert_eq!(
            data,
            ClipboardData::new("text/plain".into(), b"42".to_vec())
        );
        {
            let st = state.lock().expect("lock");
            assert_eq!(st.seen_set_serials, vec![11]);
            assert_eq!(st.seen_read_serials, vec![11]);
        }

        // PermissionDenied maps to InvalidArgument and QuotaExceeded maps to Exhausted without closing.
        state.lock().expect("lock").reject_next_set = Some(CallError::PermissionDenied);
        assert_eq!(
            backend.set_clipboard(
                main,
                ClipboardSnapshot::new(vec!["text/plain".into()], b"denied".to_vec()),
            ),
            Err(PlatformError::InvalidArgument)
        );
        state.lock().expect("lock").reject_next_set = Some(CallError::QuotaExceeded);
        assert_eq!(
            backend.set_clipboard(
                main,
                ClipboardSnapshot::new(vec!["text/plain".into()], b"quota".to_vec()),
            ),
            Err(PlatformError::Exhausted)
        );
        state.lock().expect("lock").reject_next_read = Some(CallError::PermissionDenied);
        assert_eq!(
            backend.get_clipboard(main, "text/plain"),
            Err(PlatformError::InvalidArgument)
        );

        // Empty OfferAvailable clears cached offer types.
        let clear_len = encode_event(
            clip_obj,
            &Event::ClipboardOfferAvailable {
                version: 2,
                types: ClipboardTypeList::new(),
            },
            &mut enc,
        )
        .expect("clear offer");
        server.post(&enc[..clear_len]).expect("post clear offer");
        evs.clear();
        let _ = backend
            .wait(Some(MonoTime::ZERO), &mut evs)
            .expect("wait clear");
        assert!(backend.clipboard_offer_types().is_empty());

        // KeyboardLeave clears focus and cached offer types.
        let mut non_empty = ClipboardTypeList::new();
        non_empty
            .push(kosmo_proto::ClipboardTypeTag::from_str_checked("text/plain").expect("tag"))
            .expect("push");
        let repop_len = encode_event(
            clip_obj,
            &Event::ClipboardOfferAvailable {
                version: 3,
                types: non_empty,
            },
            &mut enc,
        )
        .expect("offer");
        server.post(&enc[..repop_len]).expect("post");
        let _ = backend.wait(Some(MonoTime::ZERO), &mut evs).expect("wait");
        assert_eq!(backend.clipboard_offer_types(), &["text/plain".to_owned()]);

        let leave_len = encode_event(
            kbd_obj,
            &Event::KeyboardLeave {
                surface: surf_obj,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(2),
            },
            &mut enc,
        )
        .expect("leave");
        server.post(&enc[..leave_len]).expect("post leave");
        evs.clear();
        let _ = backend
            .wait(Some(MonoTime::ZERO), &mut evs)
            .expect("wait leave");
        assert!(backend.clipboard_offer_types().is_empty());
        assert_eq!(
            backend.get_clipboard(main, "text/plain"),
            Err(PlatformError::InvalidArgument)
        );

        backend.shutdown().expect("shutdown");
    }

    /// What `Keyboard.Overflow` makes of the focus, the clipboard offer and
    /// the surfaces. Each case compares every event of the backend, so that no
    /// made-up key event goes unseen.
    mod overflow {
        use std::sync::Mutex;

        use kosmo_client::ChannelServerEnd;
        use kosmo_proto::{ClipboardTypeList, ClipboardTypeTag, InterfaceOffer, MAX_FRAME_V2};
        use kosmo_types::{FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet};

        use super::*;

        /// The objects that the client has made, in the order it made them.
        #[derive(Default)]
        struct Objects {
            keyboard: Option<ObjectId>,
            clipboard: Option<ObjectId>,
            surfaces: Vec<ObjectId>,
            popups: Vec<ObjectId>,
        }

        /// A backend, and the server end that accepts each of its calls and
        /// sends only what a case posts.
        struct Peer {
            backend: DisplayBackend<ChannelTransport>,
            server: ChannelServerEnd,
            objects: Arc<Mutex<Objects>>,
        }

        fn stamp(generation: u64) -> Stamp {
            Stamp::new(Epoch::new(1), FocusGen::new(generation))
        }

        fn key_down() -> KeyEvent {
            KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning: KeyMeaning::Char('a'),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::ZERO,
                synthetic: false,
            }
        }

        fn focus_in(surface: SurfaceId, generation: u64) -> PlatformEvent {
            let stamp = stamp(generation);
            PlatformEvent::FocusIn { surface, stamp }
        }

        fn focus_out(surface: SurfaceId, generation: u64) -> PlatformEvent {
            let stamp = stamp(generation);
            PlatformEvent::FocusOut { surface, stamp }
        }

        /// The event that has the shell draw `surface` whole.
        fn redraw(surface: SurfaceId) -> PlatformEvent {
            PlatformEvent::PresentationFeedback {
                surface,
                commit_seq: 0,
                outcome: PresentationOutcome::Discarded,
            }
        }

        impl Peer {
            fn new() -> Self {
                let objects = Arc::new(Mutex::new(Objects::default()));
                let made = Arc::clone(&objects);
                let clock = Arc::new(AtomicU64::new(0));
                let (mut transport, server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
                let mut table = ObjectTable::with_session(2).expect("v2 table");
                transport.set_step_hook(move |srv| {
                    let mut frame = [0_u8; MAX_FRAME_V2];
                    while let Some(len) = srv.take_queued(&mut frame) {
                        let queued = decode_request(&frame[..len], &table).expect("queued");
                        if matches!(
                            queued.request,
                            Request::BufferDestroy
                                | Request::SurfaceDestroy
                                | Request::AppViewDestroy
                                | Request::PopupDestroy
                                | Request::ClipboardDestroy
                                | Request::KeyboardDestroy
                                | Request::SeatDestroy
                        ) {
                            let _ = table.remove(queued.object);
                        }
                    }
                    while let Some((len, memory)) = srv.take_call(&mut frame) {
                        if let Some(memory) = memory {
                            srv.drop_memory(memory);
                        }
                        let call = decode_request(&frame[..len], &table).expect("call");
                        let mut answer = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        let mut made = made.lock().expect("objects");
                        let object = match call.request {
                            Request::Hello { .. } => {
                                let mut interfaces = InterfaceList::new();
                                for (interface, version) in
                                    [(InterfaceId::Seat, 2), (InterfaceId::Clipboard, 1)]
                                {
                                    let offer = InterfaceOffer { interface, version };
                                    interfaces.push(offer).expect("offer");
                                }
                                answer = Event::Welcome {
                                    epoch: Epoch::new(1),
                                    formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                                    output_width: 64,
                                    output_height: 48,
                                    session_version: 2,
                                    interfaces,
                                };
                                None
                            }
                            Request::Bind {
                                interface,
                                version,
                                new_id,
                                ..
                            } => {
                                let interface = InterfaceId::from_raw(interface).expect("global");
                                if interface == InterfaceId::Clipboard {
                                    made.clipboard = Some(new_id);
                                }
                                Some((new_id, interface, version))
                            }
                            Request::SeatGetKeyboard {
                                new_id, version, ..
                            } => {
                                made.keyboard = Some(new_id);
                                Some((new_id, InterfaceId::Keyboard, version))
                            }
                            Request::CreateBuffer {
                                new_id, version, ..
                            } => Some((new_id, InterfaceId::Buffer, version)),
                            Request::CreateSurface {
                                new_id, version, ..
                            } => {
                                made.surfaces.push(new_id);
                                Some((new_id, InterfaceId::Surface, version))
                            }
                            Request::CreateAppView {
                                new_id, version, ..
                            } => Some((new_id, InterfaceId::AppView, version)),
                            Request::CreatePopup {
                                new_id, version, ..
                            } => {
                                made.popups.push(new_id);
                                Some((new_id, InterfaceId::Popup, version))
                            }
                            other => panic!("unexpected call: {other:?}"),
                        };
                        if let Some((id, interface, version)) = object {
                            table.insert_client(id, interface, version).expect("object");
                        }
                        let len =
                            encode_event(ObjectId::SESSION, &answer, &mut frame).expect("answer");
                        srv.reply(&frame[..len]).expect("reply");
                    }
                });
                let backend = DisplayBackend::from_transport_with_virtual_clock(
                    transport,
                    clock,
                    BTreeMap::new(),
                )
                .expect("connect");
                Self {
                    backend,
                    server,
                    objects,
                }
            }

            /// Creates a surface and returns it with its object.
            fn surface(&mut self, role: SurfaceRole) -> (SurfaceId, ObjectId) {
                let surface = self
                    .backend
                    .create_surface(SurfaceRequest {
                        role,
                        size: PixelSize::new(64, 48).expect("size"),
                        format: PixelFormat::Rgba8Premul,
                    })
                    .expect("surface");
                let objects = self.objects.lock().expect("objects");
                (surface, *objects.surfaces.last().expect("made"))
            }

            fn post(&mut self, object: ObjectId, event: &Event) {
                let mut frame = [0_u8; MAX_FRAME_V2];
                let len = encode_event(object, event, &mut frame).expect("event");
                self.server.post(&frame[..len]).expect("post");
            }

            fn keyboard(&mut self, event: &Event) {
                let keyboard = self.objects.lock().expect("objects").keyboard;
                self.post(keyboard.expect("keyboard"), event);
            }

            fn enter(&mut self, surface: ObjectId, generation: u64) {
                self.keyboard(&Event::KeyboardEnter {
                    surface,
                    epoch: Epoch::new(1),
                    focus_gen: FocusGen::new(generation),
                });
            }

            fn leave(&mut self, surface: ObjectId, generation: u64) {
                self.keyboard(&Event::KeyboardLeave {
                    surface,
                    epoch: Epoch::new(1),
                    focus_gen: FocusGen::new(generation),
                });
            }

            fn press(&mut self, surface: ObjectId, generation: u64) {
                self.keyboard(&Event::KeyboardKeyV2 {
                    surface,
                    epoch: Epoch::new(1),
                    focus_gen: FocusGen::new(generation),
                    event: key_down(),
                    trace: 1,
                });
            }

            fn overflow(&mut self) {
                self.keyboard(&Event::KeyboardOverflow);
            }

            /// Offers `text/plain`.
            fn offer(&mut self) {
                let clipboard = self.objects.lock().expect("objects").clipboard;
                let mut types = ClipboardTypeList::new();
                types
                    .push(ClipboardTypeTag::from_str_checked("text/plain").expect("type"))
                    .expect("types");
                self.post(
                    clipboard.expect("clipboard"),
                    &Event::ClipboardOfferAvailable { version: 1, types },
                );
            }

            /// Every event that the backend has, until a wait gives none.
            fn events(&mut self) -> Vec<PlatformEvent> {
                let mut events = Vec::new();
                while self
                    .backend
                    .wait(Some(MonoTime::ZERO), &mut events)
                    .expect("wait")
                    == WaitEnd::Events
                {}
                events
            }
        }

        #[test]
        fn a_focused_surface_loses_the_focus_once_and_gets_it_back_with_the_next_enter() {
            let mut peer = Peer::new();
            let (main, object) = peer.surface(SurfaceRole::Main);
            peer.enter(object, 1);
            peer.offer();
            peer.press(object, 1);
            let pressed = PlatformEvent::Key {
                surface: main,
                stamp: stamp(1),
                event: key_down(),
            };
            assert_eq!(peer.events(), [focus_in(main, 1), pressed]);
            assert_eq!(peer.backend.clipboard_offer_types(), ["text/plain"]);

            peer.overflow();
            assert_eq!(peer.events(), [focus_out(main, 1), redraw(main)]);
            assert!(peer.backend.clipboard_offer_types().is_empty());

            // The server sends the current focus again, with the same stamp.
            // Until it sends its offer too, the one from before is not back.
            peer.enter(object, 1);
            assert_eq!(peer.events(), [focus_in(main, 1)]);
            assert!(peer.backend.clipboard_offer_types().is_empty());
            peer.offer();
            assert!(peer.events().is_empty());
            assert_eq!(peer.backend.clipboard_offer_types(), ["text/plain"]);
        }

        #[test]
        fn a_focus_that_does_not_come_back_leaves_no_focus_and_no_offer() {
            let mut peer = Peer::new();
            let (main, object) = peer.surface(SurfaceRole::Main);
            peer.enter(object, 1);
            peer.offer();
            peer.press(object, 1);
            assert_eq!(peer.events().len(), 2);
            assert!(peer.backend.clipboard_offer.is_some());

            peer.overflow();
            assert_eq!(peer.events(), [focus_out(main, 1), redraw(main)]);
            assert!(peer.events().is_empty());
            // Without focus the types are empty anyway, so look at the field.
            assert_eq!(peer.backend.clipboard_offer, None);
            assert!(peer.backend.clipboard_offer_types().is_empty());
            assert_eq!(
                peer.backend.get_clipboard(main, "text/plain"),
                Err(PlatformError::InvalidArgument)
            );
        }

        #[test]
        fn a_client_that_never_had_the_focus_loses_none() {
            let mut peer = Peer::new();
            let (main, _) = peer.surface(SurfaceRole::Main);
            peer.offer();
            assert!(peer.events().is_empty());
            assert!(peer.backend.clipboard_offer.is_some());

            peer.overflow();
            assert_eq!(peer.events(), [redraw(main)]);
            assert_eq!(peer.backend.clipboard_offer, None);
        }

        #[test]
        fn a_focus_that_left_before_the_overflow_does_not_leave_again() {
            let mut peer = Peer::new();
            let (main, object) = peer.surface(SurfaceRole::Main);
            peer.enter(object, 1);
            assert_eq!(peer.events(), [focus_in(main, 1)]);

            peer.leave(object, 1);
            peer.overflow();
            assert_eq!(peer.events(), [focus_out(main, 1), redraw(main)]);

            // A leave with another stamp than the latest enter does not end
            // that focus, as the framework reads it too.
            peer.enter(object, 3);
            peer.leave(object, 2);
            peer.overflow();
            assert_eq!(
                peer.events(),
                [
                    focus_in(main, 3),
                    focus_out(main, 2),
                    focus_out(main, 3),
                    redraw(main)
                ]
            );
        }

        #[test]
        fn a_focus_that_moved_without_a_leave_leaves_where_it_moved_to() {
            // The server sends no leave for a popup that it closes.
            let mut peer = Peer::new();
            let (first, first_object) = peer.surface(SurfaceRole::Main);
            let (second, second_object) = peer.surface(SurfaceRole::Main);
            peer.enter(first_object, 1);
            peer.enter(second_object, 2);
            peer.overflow();
            assert_eq!(
                peer.events(),
                [
                    focus_in(first, 1),
                    focus_in(second, 2),
                    focus_out(second, 2),
                    redraw(first),
                    redraw(second)
                ]
            );
        }

        #[test]
        fn a_destroyed_surface_loses_no_focus() {
            let mut peer = Peer::new();
            let (main, object) = peer.surface(SurfaceRole::Main);
            let (second, second_object) = peer.surface(SurfaceRole::Main);
            peer.enter(object, 1);
            assert_eq!(peer.events(), [focus_in(main, 1)]);
            peer.backend.destroy_surface(main).expect("destroy");
            peer.overflow();
            assert_eq!(peer.events(), [redraw(second)]);

            // The same when the overflow has arrived and is not taken yet.
            let (third, _) = peer.surface(SurfaceRole::Main);
            peer.enter(second_object, 2);
            assert_eq!(peer.events(), [focus_in(second, 2)]);
            peer.overflow();
            peer.backend.destroy_surface(second).expect("destroy");
            assert_eq!(peer.events(), [redraw(third)]);
        }

        #[test]
        fn a_focus_that_arrives_with_the_overflow_enters_and_then_leaves() {
            let mut peer = Peer::new();
            let (main, object) = peer.surface(SurfaceRole::Main);
            peer.enter(object, 1);
            peer.overflow();
            assert_eq!(
                peer.events(),
                [focus_in(main, 1), focus_out(main, 1), redraw(main)]
            );
        }

        #[test]
        fn every_live_surface_is_drawn_again_and_a_closed_one_is_not() {
            let mut peer = Peer::new();
            let (main, _) = peer.surface(SurfaceRole::Main);
            let (closed, _) = peer.surface(SurfaceRole::Popup {
                parent: main,
                anchor: DamageRect::new(0, 0, 8, 8).expect("anchor"),
            });
            let (second, _) = peer.surface(SurfaceRole::Main);
            let popup = peer.objects.lock().expect("objects").popups[0];
            peer.post(popup, &Event::PopupDismissed);
            peer.overflow();
            assert_eq!(
                peer.events(),
                [
                    PlatformEvent::SurfaceClosed { surface: closed },
                    redraw(main),
                    redraw(second)
                ]
            );
        }
    }
}
