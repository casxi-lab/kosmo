//! High-level stateful [`ClientSession`] over a [`ClientTransport`].

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

use kosmo_proto::{
    CLIENT_ID_MAX, CLIENT_ID_MIN, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag,
    DamageRectList, EncodeError, Event, FormatSet, FrameHeader, HEADER_LEN, InterfaceId,
    InterfaceList, MAX_FRAME_V2, ObjectId, ObjectTable, OutputTransform, PROTOCOL_MAJOR,
    ReplyStatus, Request, ShellEvent, ShellLayer, ShellRequest, ShellStopOutcome, ShellStopScope,
    ShellSurfaceRole, ShellViewRole, ViolationReason, decode_event, encode_request, session_evt,
};
use kosmo_types::{BufferDesc, Epoch, FocusGen, KeyEvent, MonoTime};

use crate::transport::{ClientTransport, TransportError, WaitEnd};

/// Negotiated session parameters returned by the server's `Welcome` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WelcomeInfo {
    /// Active server display epoch.
    pub epoch: Epoch,
    /// Pixel formats supported by the server.
    pub formats: FormatSet,
    /// Initial primary output width in pixels.
    pub output_width: u32,
    /// Initial primary output height in pixels.
    pub output_height: u32,
    /// Negotiated `Session` interface version.
    pub session_version: u32,
    /// Global interfaces offered by the server.
    pub interfaces: InterfaceList,
}

impl WelcomeInfo {
    /// Returns the offered `ShellManager` version if this session holds the shell extension.
    pub fn has_shell_manager(&self) -> Option<u32> {
        self.interfaces.version_of(InterfaceId::ShellManager)
    }

    /// Returns the offered `Output` global version if the server advertises logical outputs.
    pub fn has_output(&self) -> Option<u32> {
        self.interfaces.version_of(InterfaceId::Output)
    }

    /// Returns the offered `Clipboard` version if this session advertises clipboard mediation.
    pub fn has_clipboard(&self) -> Option<u32> {
        self.interfaces.version_of(InterfaceId::Clipboard)
    }
}

/// Advertised clipboard offer metadata delivered via `Clipboard.OfferAvailable`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardOffer {
    /// Monotonic server-assigned snapshot version (`0` before any snapshot is published).
    pub version: u64,
    /// Advertised MIME type tags in preference order (empty when cleared).
    pub types: Vec<String>,
}

/// Sealed clipboard snapshot payload delivered via `Clipboard.SnapshotData`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSnapshotPayload {
    /// Server-assigned snapshot version.
    pub version: u64,
    /// Matched MIME type tag.
    pub type_tag: String,
    /// Immutable payload bytes (`<= MAX_CLIPBOARD_BYTES`).
    pub payload: Vec<u8>,
}

/// Shell-extension event received by a privileged shell session.
///
/// Delivered separately from [`ClientEvent`] so standard application event
/// queues never receive shell-extension frames.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellExtensionEvent {
    /// A view appeared in the display server.
    ViewAppeared {
        /// Server-assigned view identifier.
        view_id: u64,
        /// Owning server session identifier.
        session_id: u64,
        /// Whether the view belongs to an application or the shell.
        role: ShellViewRole,
    },
    /// A view disappeared from the display server.
    ViewDisappeared {
        /// Server-assigned view identifier.
        view_id: u64,
        /// Owning server session identifier.
        session_id: u64,
    },
    /// The active keyboard focus holder changed (`0, 0` when cleared).
    ActiveViewChanged {
        /// Focused view identifier, or `0` if focus is cleared.
        view_id: u64,
        /// Owning session identifier, or `0` if focus is cleared.
        session_id: u64,
        /// Current monotonic focus generation.
        focus_gen: u64,
    },
    /// Outcome reported asynchronously for a stop request.
    StopReported {
        /// Supervisor stop identifier (`0` on immediate queue-full or failure).
        stop_id: u64,
        /// Reported stop outcome.
        outcome: ShellStopOutcome,
    },
    /// Server configured a `ShellSurface` logical size.
    Configure {
        /// Target `ShellSurface` object identifier.
        shell_surface: ObjectId,
        /// Configured width in pixels.
        width: u32,
        /// Configured height in pixels.
        height: u32,
    },
    /// A view latched its first committed frame (`ShellManager` v2).
    ViewReady {
        /// Server-assigned view identifier.
        view_id: u64,
        /// Owning server session identifier.
        session_id: u64,
    },
    /// A view's owning session exceeded the server liveness ping timeout (`ShellManager` v2).
    ViewUnresponsive {
        /// Server-assigned view identifier.
        view_id: u64,
        /// Owning server session identifier.
        session_id: u64,
    },
    /// A previously unresponsive view's owning session acknowledged all overdue pings (`ShellManager` v2).
    ViewRecovered {
        /// Server-assigned view identifier.
        view_id: u64,
        /// Owning server session identifier.
        session_id: u64,
    },
    /// An application session created a dialog view (`ShellManager` v2).
    AppDialogRequested {
        /// Server-assigned dialog view identifier.
        view_id: u64,
        /// Server-authenticated owning session identifier.
        session_id: u64,
        /// Parent view identifier, or `0` for a standalone dialog.
        parent_view_id: u64,
        /// Whether the dialog is task-modal.
        modal: bool,
    },
}

/// Application-facing session event after internal protocol handling (`Ping`/`Pong`,
/// `Buffer.Released` state updates, and stale-epoch filtering).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientEvent {
    /// Server configured an `AppView` surface size.
    Configure {
        /// Target `AppView` object id.
        view: ObjectId,
        /// Configured width in pixels.
        width: u32,
        /// Configured height in pixels.
        height: u32,
    },
    /// Server released a previously committed buffer back to the client.
    BufferReleased {
        /// Released `Buffer` object id.
        buffer: ObjectId,
        /// Commit sequence number that finished reading this buffer.
        commit_seq: u64,
    },
    /// Keyboard focus entered `surface` under the active epoch and `focus_gen`.
    KeyboardEnter {
        /// Target `Surface` object id.
        surface: ObjectId,
        /// Active display epoch.
        epoch: Epoch,
        /// Monotonic focus generation.
        focus_gen: FocusGen,
    },
    /// Keyboard focus left `surface`.
    KeyboardLeave {
        /// Target `Surface` object id.
        surface: ObjectId,
        /// Active display epoch.
        epoch: Epoch,
        /// Monotonic focus generation.
        focus_gen: FocusGen,
    },
    /// Key state change delivered to `surface`.
    KeyboardKey {
        /// Target `Surface` object id.
        surface: ObjectId,
        /// Active display epoch.
        epoch: Epoch,
        /// Monotonic focus generation.
        focus_gen: FocusGen,
        /// Key event payload.
        event: KeyEvent,
    },
    /// Key state change delivered to `surface` with an end-to-end trace identifier (`Keyboard` v2).
    KeyboardKeyV2 {
        /// Target `Surface` object id.
        surface: ObjectId,
        /// Active display epoch.
        epoch: Epoch,
        /// Monotonic focus generation.
        focus_gen: FocusGen,
        /// Key event payload.
        event: KeyEvent,
        /// End-to-end latency correlation token (`0` when unattributed).
        trace: u64,
    },
    /// The server dropped ordinary events because the client had left too many
    /// of them untaken. Until the next `KeyboardEnter` the client treats every
    /// key as released and focus as left. The feedback of a commit or a
    /// `Configure` may be among the dropped events, so it also draws its
    /// surfaces whole again. The server then sends the current `Configure` to
    /// each application view that lost one, and `KeyboardEnter` if focus is on
    /// a view of the session.
    KeyboardOverflow,
    /// Server granted a frame credit on a `FrameCredit` object (`Surface` v2).
    FrameCredit {
        /// Source `FrameCredit` object id.
        credit: ObjectId,
        /// Suggested presentation target time in nanoseconds.
        target_time: u64,
        /// Nominal display refresh interval in nanoseconds (`0` when unknown).
        interval_ns: u64,
    },
    /// Server presented the commit tracked by `feedback` (`PresentationFeedback`).
    PresentationPresented {
        /// One-shot `PresentationFeedback` object id (retired on delivery).
        feedback: ObjectId,
        /// Commit sequence number presented.
        commit_seq: u64,
        /// Server presentation timestamp in nanoseconds.
        time: u64,
        /// End-to-end latency correlation token carried by the commit.
        trace: u64,
    },
    /// Server discarded or superseded the commit tracked by `feedback` (`PresentationFeedback`).
    PresentationDiscarded {
        /// One-shot `PresentationFeedback` object id (retired on delivery).
        feedback: ObjectId,
        /// Commit sequence number discarded.
        commit_seq: u64,
        /// End-to-end latency correlation token carried by the commit.
        trace: u64,
    },
    /// Server configured a `Popup` surface geometry (`Popup` v1 on `Session` v2+).
    PopupConfigure {
        /// Target `Popup` object id.
        popup: ObjectId,
        /// Configured x position in output pixels.
        x: u32,
        /// Configured y position in output pixels.
        y: u32,
        /// Configured width in pixels.
        width: u32,
        /// Configured height in pixels.
        height: u32,
    },
    /// Server dismissed a `Popup` surface (`Popup` v1 on `Session` v2+).
    PopupDismissed {
        /// Dismissed `Popup` object id.
        popup: ObjectId,
    },
    /// Server reported logical geometry, transform, and scale for a logical output (`Output` v1).
    OutputGeometry {
        /// Target `Output` object id.
        output: ObjectId,
        /// Server-assigned logical output identifier.
        output_id: u32,
        /// Logical desktop origin x coordinate.
        x: u32,
        /// Logical desktop origin y coordinate.
        y: u32,
        /// Logical output width in pixels.
        logical_width: u32,
        /// Logical output height in pixels.
        logical_height: u32,
        /// Clockwise output transform.
        transform: OutputTransform,
        /// Rational scale numerator (`>= scale_den`).
        scale_num: u32,
        /// Rational scale denominator (`> 0`).
        scale_den: u32,
    },
    /// Server reported a logical output mode update (`Output` v1).
    OutputModeChanged {
        /// Target `Output` object id.
        output: ObjectId,
        /// Server-assigned logical output identifier.
        output_id: u32,
        /// Logical output width in pixels.
        logical_width: u32,
        /// Logical output height in pixels.
        logical_height: u32,
        /// Refresh rate in millihertz.
        refresh_millihz: u32,
    },
    /// Server reported that a logical output was removed (`Output` v1).
    OutputRemoved {
        /// Target `Output` object id.
        output: ObjectId,
        /// Removed logical output identifier.
        output_id: u32,
    },
    /// Server completed an atomic batch of events for `output_id` (`Output` v1).
    OutputDone {
        /// Target `Output` object id.
        output: ObjectId,
        /// Logical output identifier whose staged state is now committed.
        output_id: u32,
    },
    /// Server advertised a new or cleared clipboard offer (`Clipboard` v1 on `Session` v2+).
    ClipboardOfferAvailable {
        /// Target `Clipboard` object id.
        clipboard: ObjectId,
        /// Monotonic server-assigned snapshot version (`0` before any snapshot is published).
        version: u64,
        /// Advertised MIME type tags in preference order (empty when cleared).
        types: Vec<String>,
    },
    /// Server emitted a reserved `Session.Lost(epoch)` notice on `Session` v2+;
    /// the session is now closed and the caller should reconnect on a strictly newer epoch.
    SessionLost {
        /// Epoch reported in `Session.Lost` (non-zero).
        epoch: Epoch,
    },
}

/// Error returned by [`ClientSession`] operations.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// Underlying [`ClientTransport`] error.
    Transport(TransportError),
    /// Request failed wire encoding.
    Encode(EncodeError),
    /// Server frame failed wire decoding.
    Decode(ViolationReason),
    /// Synchronous server call returned a non-`Ok` status.
    CallRejected {
        /// Server reply status code.
        status: ReplyStatus,
        /// Protocol-defined detail field.
        detail: u32,
    },
    /// Server terminated the session with a `Violation` event.
    ServerViolation {
        /// Protocol violation reason.
        reason: ViolationReason,
        /// Offending request opcode.
        opcode: u16,
        /// Offending target object id.
        object: u32,
    },
    /// Invalid client-side protocol state or unknown handle.
    InvalidState,
    /// Attempted to write or destroy a `Buffer` still awaiting `Buffer.Released`.
    BufferBusy,
    /// Server rejected or did not advertise the requested interface/version.
    UnsupportedInterface,
    /// Session has closed.
    Closed,
}

impl From<TransportError> for ClientError {
    fn from(value: TransportError) -> Self {
        match value {
            TransportError::Closed => Self::Closed,
            other => Self::Transport(other),
        }
    }
}

impl From<EncodeError> for ClientError {
    fn from(value: EncodeError) -> Self {
        Self::Encode(value)
    }
}

impl From<ViolationReason> for ClientError {
    fn from(value: ViolationReason) -> Self {
        Self::Decode(value)
    }
}

const fn violation_to_encode_error(reason: ViolationReason) -> ClientError {
    match reason {
        ViolationReason::TooLong => ClientError::Encode(EncodeError::TooLong),
        other => ClientError::Encode(EncodeError::InvalidField(other)),
    }
}

/// Maximum retired object IDs retained to drop late server events cleanly without `UnknownObject`.
const MAX_RETIRED_OBJECTS: usize = 256;

#[derive(Default)]
struct RetiredObjects {
    order: VecDeque<ObjectId>,
    set: BTreeSet<ObjectId>,
}

impl RetiredObjects {
    fn record(&mut self, id: ObjectId) {
        if self.set.insert(id) {
            self.order.push_back(id);
            while self.order.len() > MAX_RETIRED_OBJECTS {
                if let Some(evicted) = self.order.pop_front() {
                    self.set.remove(&evicted);
                }
            }
        }
    }

    fn contains(&self, id: ObjectId) -> bool {
        self.set.contains(&id)
    }
}

struct ClientBuffer<M> {
    mem: M,
    desc: BufferDesc,
    busy_seq: Option<u64>,
}

type ExtensionEventHook = Box<dyn FnMut(ObjectId, u16, &[u8]) + Send>;

/// Stateful display protocol client managing `ObjectTable`, `queued_before`,
/// buffer release tracking, automatic `Pong` replies, and epoch filtering.
pub struct ClientSession<T: ClientTransport> {
    transport: T,
    table: ObjectTable,
    welcome: WelcomeInfo,
    next_id: u32,
    queued_sent: u64,
    commit_seq: u64,
    buffers: BTreeMap<ObjectId, ClientBuffer<T::Memory>>,
    surfaces: BTreeMap<ObjectId, bool>,
    views: BTreeMap<ObjectId, ObjectId>,
    popups: BTreeMap<ObjectId, ObjectId>,
    pending_configure_serials: BTreeMap<ObjectId, VecDeque<u32>>,
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    outputs: BTreeSet<ObjectId>,
    clipboard: Option<ObjectId>,
    clipboard_offer: Option<ClipboardOffer>,
    pending_clipboard_snapshot: Option<ClipboardSnapshotPayload>,
    shell_manager: Option<ObjectId>,
    shell_surfaces: BTreeMap<ObjectId, ObjectId>,
    frame_credits: BTreeMap<ObjectId, ObjectId>,
    feedbacks: BTreeMap<ObjectId, ObjectId>,
    retired: RetiredObjects,
    events: VecDeque<ClientEvent>,
    shell_events: VecDeque<ShellExtensionEvent>,
    extension_hook: Option<ExtensionEventHook>,
    lost_epoch: Option<Epoch>,
    closed: bool,
}

impl<T: ClientTransport> ClientSession<T> {
    /// Performs the synchronous `Session.Hello` handshake and constructs a connected [`ClientSession`].
    pub fn connect(
        transport: T,
        requested_session_version: u32,
        deadline: Option<MonoTime>,
    ) -> Result<Self, ClientError> {
        Self::connect_with_next_id(
            transport,
            requested_session_version,
            CLIENT_ID_MIN,
            None,
            deadline,
        )
    }

    /// Performs the synchronous `Session.Hello` handshake on `transport`,
    /// preserving a non-regressing client object identifier sequence starting at
    /// `min_next_id.max(CLIENT_ID_MIN)` and optionally enforcing that
    /// `Welcome.epoch` is strictly greater than `prev_epoch`.
    ///
    /// Rejects `min_next_id > CLIENT_ID_MAX` before sending `Hello`, as well as
    /// `Welcome.epoch == 0` and equal or regressed epochs when `prev_epoch` is
    /// `Some`, returning [`ClientError::InvalidState`] without adopting the
    /// stale epoch.
    pub fn connect_with_next_id(
        mut transport: T,
        requested_session_version: u32,
        min_next_id: u32,
        prev_epoch: Option<Epoch>,
        deadline: Option<MonoTime>,
    ) -> Result<Self, ClientError> {
        if min_next_id > CLIENT_ID_MAX {
            return Err(ClientError::InvalidState);
        }
        let initial_table = ObjectTable::with_session(1)?;
        let req = Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: requested_session_version,
        };
        let mut req_buf = [0_u8; MAX_FRAME_V2];
        let req_len = encode_request(ObjectId::SESSION, &req, &mut req_buf)?;
        let mut rep_buf = [0_u8; MAX_FRAME_V2];
        let rep_len = transport.call(&req_buf[..req_len], None, &mut rep_buf, deadline)?;
        let decoded = decode_event(&rep_buf[..rep_len], &initial_table)?;

        match decoded.event {
            Event::Welcome {
                epoch,
                formats,
                output_width,
                output_height,
                session_version,
                interfaces,
            } => {
                if epoch.get() == 0 {
                    return Err(ClientError::InvalidState);
                }
                if let Some(prev) = prev_epoch
                    && epoch.get() <= prev.get()
                {
                    return Err(ClientError::InvalidState);
                }
                let table = ObjectTable::with_session(session_version)?;
                Ok(Self {
                    transport,
                    table,
                    welcome: WelcomeInfo {
                        epoch,
                        formats,
                        output_width,
                        output_height,
                        session_version,
                        interfaces,
                    },
                    next_id: min_next_id.max(CLIENT_ID_MIN),
                    queued_sent: 0,
                    commit_seq: 1,
                    buffers: BTreeMap::new(),
                    surfaces: BTreeMap::new(),
                    views: BTreeMap::new(),
                    popups: BTreeMap::new(),
                    pending_configure_serials: BTreeMap::new(),
                    seat: None,
                    keyboard: None,
                    outputs: BTreeSet::new(),
                    clipboard: None,
                    clipboard_offer: None,
                    pending_clipboard_snapshot: None,
                    shell_manager: None,
                    shell_surfaces: BTreeMap::new(),
                    frame_credits: BTreeMap::new(),
                    feedbacks: BTreeMap::new(),
                    retired: RetiredObjects::default(),
                    events: VecDeque::new(),
                    shell_events: VecDeque::new(),
                    extension_hook: None,
                    lost_epoch: None,
                    closed: false,
                })
            }
            Event::Violation {
                reason,
                opcode,
                object,
            } => Err(ClientError::ServerViolation {
                reason,
                opcode,
                object,
            }),
            Event::Reply { status, detail } => Err(ClientError::CallRejected { status, detail }),
            _ => Err(ClientError::InvalidState),
        }
    }

    /// Whether this session has closed (due to `Session.Lost`, disconnect, timeout, or violation).
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Epoch observed in `Session.Lost`, if the session transitioned to lost/closed via `Session.Lost`.
    pub const fn lost_epoch(&self) -> Option<Epoch> {
        self.lost_epoch
    }

    /// Next client object identifier that will be allocated on this session (or carried into a
    /// subsequent reconnected session so client IDs never regress across epochs).
    pub const fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Returns negotiated `Welcome` metadata.
    pub const fn welcome(&self) -> &WelcomeInfo {
        &self.welcome
    }

    /// Borrows the underlying transport.
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably borrows the underlying transport.
    pub const fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Unwraps and returns the underlying transport.
    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Cumulative `Queued` requests transmitted on this session.
    pub const fn queued_sent(&self) -> u64 {
        self.queued_sent
    }

    /// Registers a sink invoked when an unknown or extension opcode arrives on an active object.
    pub fn set_extension_event_hook(
        &mut self,
        hook: impl FnMut(ObjectId, u16, &[u8]) + Send + 'static,
    ) {
        self.extension_hook = Some(Box::new(hook));
    }

    /// Allocates the next client-assigned object identifier (`CLIENT_ID_MIN..=CLIENT_ID_MAX`).
    fn alloc_id(&mut self) -> Result<ObjectId, ClientError> {
        if self.next_id > CLIENT_ID_MAX {
            return Err(ClientError::InvalidState);
        }
        let id = ObjectId::new(self.next_id).map_err(|_| ClientError::InvalidState)?;
        self.next_id = self.next_id.saturating_add(1);
        Ok(id)
    }

    fn call_expect_ok(
        &mut self,
        target: ObjectId,
        req: &Request,
        mem: Option<&T::Memory>,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        self.call_expect_ok_detail(target, req, mem, deadline)
            .map(|_| ())
    }

    fn call_expect_ok_detail(
        &mut self,
        target: ObjectId,
        req: &Request,
        mem: Option<&T::Memory>,
        deadline: Option<MonoTime>,
    ) -> Result<u32, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mut req_buf = [0_u8; MAX_FRAME_V2];
        let req_len = encode_request(target, req, &mut req_buf)?;
        let mut rep_buf = [0_u8; MAX_FRAME_V2];
        let rep_len = match self
            .transport
            .call(&req_buf[..req_len], mem, &mut rep_buf, deadline)
        {
            Ok(len) => len,
            Err(err) => {
                if matches!(err, TransportError::Closed | TransportError::Timeout) {
                    self.closed = true;
                }
                return Err(ClientError::from(err));
            }
        };
        let decoded = decode_event(&rep_buf[..rep_len], &self.table)?;
        match decoded.event {
            Event::Reply {
                status: ReplyStatus::Ok,
                detail,
            } => Ok(detail),
            Event::Reply { status, detail } => Err(ClientError::CallRejected { status, detail }),
            Event::Violation {
                reason,
                opcode,
                object,
            } => {
                self.closed = true;
                Err(ClientError::ServerViolation {
                    reason,
                    opcode,
                    object,
                })
            }
            _ => Err(ClientError::InvalidState),
        }
    }

    fn send_queued(&mut self, target: ObjectId, req: &Request) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mut req_buf = [0_u8; MAX_FRAME_V2];
        let req_len = encode_request(target, req, &mut req_buf)?;
        match self.transport.send(&req_buf[..req_len]) {
            Ok(()) => {
                self.queued_sent = self.queued_sent.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                if matches!(err, TransportError::Closed) {
                    self.closed = true;
                }
                Err(ClientError::from(err))
            }
        }
    }

    fn send_pong(&mut self, serial: u32) -> Result<(), ClientError> {
        self.send_queued(ObjectId::SESSION, &Request::Pong { serial })
    }

    /// Binds a global interface advertised in `Welcome` (such as `InterfaceId::Seat`).
    pub fn bind_global(
        &mut self,
        interface: InterfaceId,
        version: u32,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if interface == InterfaceId::Clipboard && self.clipboard.is_some() {
            return Err(ClientError::InvalidState);
        }
        let offered = self
            .welcome
            .interfaces
            .as_slice()
            .iter()
            .find(|offer| offer.interface == interface)
            .ok_or(ClientError::UnsupportedInterface)?;
        let negotiated = version.min(offered.version);
        if negotiated == 0 {
            return Err(ClientError::UnsupportedInterface);
        }
        let new_id = self.alloc_id()?;
        let req = Request::Bind {
            queued_before: self.queued_sent,
            interface: interface.number(),
            version: negotiated,
            new_id,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, interface, negotiated)?;
        if interface == InterfaceId::Seat {
            self.seat = Some(new_id);
        } else if interface == InterfaceId::Output {
            self.outputs.insert(new_id);
        } else if interface == InterfaceId::Clipboard {
            self.clipboard = Some(new_id);
        } else if interface == InterfaceId::ShellManager {
            self.shell_manager = Some(new_id);
        }
        Ok(new_id)
    }

    /// Binds an `Output` v1 global subscription handle when advertised in `Welcome`.
    ///
    /// Returns [`ClientError::UnsupportedInterface`] on servers that do not advertise
    /// `InterfaceId::Output` (for example `Session` v1 peers).
    pub fn bind_output(&mut self, deadline: Option<MonoTime>) -> Result<ObjectId, ClientError> {
        self.bind_global(InterfaceId::Output, 1, deadline)
    }

    /// Queues `Output.Destroy` to unsubscribe a bound `Output` global handle.
    pub fn destroy_output(&mut self, output: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.outputs.contains(&output)
            || self.table.get_kind(output, InterfaceId::Output).is_err()
        {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(output, &Request::OutputDestroy)?;
        let _ = self.table.remove(output);
        self.retired.record(output);
        self.outputs.remove(&output);
        Ok(())
    }

    /// Requests creating a new logical output via `ShellManager.AddLogicalOutput` (`ShellManager` v2).
    ///
    /// Returns the server-assigned monotonic logical output identifier from `Reply::Ok.detail`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors ShellManager.AddLogicalOutput wire arguments directly"
    )]
    pub fn add_logical_output(
        &mut self,
        manager: ObjectId,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
        deadline: Option<MonoTime>,
    ) -> Result<u32, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mgr_ver = self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .map_err(|_| ClientError::InvalidState)?;
        if mgr_ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::add_logical_output");
        let req = Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: self.queued_sent,
            x,
            y,
            width,
            height,
            transform,
            scale_num,
            scale_den,
        });
        self.call_expect_ok_detail(manager, &req, None, deadline)
    }

    /// Requests removing a non-primary logical output via `ShellManager.RemoveLogicalOutput` (`ShellManager` v2).
    pub fn remove_logical_output(
        &mut self,
        manager: ObjectId,
        output_id: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mgr_ver = self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .map_err(|_| ClientError::InvalidState)?;
        if mgr_ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::remove_logical_output");
        let req = Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: self.queued_sent,
            output_id,
        });
        self.call_expect_ok(manager, &req, None, deadline)
    }

    /// Binds the singleton `Clipboard` global (v1) when advertised in `Welcome`.
    ///
    /// Returns [`ClientError::UnsupportedInterface`] on `Session` v1 servers that do
    /// not advertise `Clipboard`, and [`ClientError::InvalidState`] if a `Clipboard`
    /// object is already bound on this session.
    pub fn bind_clipboard(&mut self, deadline: Option<MonoTime>) -> Result<ObjectId, ClientError> {
        self.bind_global(InterfaceId::Clipboard, 1, deadline)
    }

    /// Returns the currently bound singleton `Clipboard` object id, if any.
    pub const fn clipboard(&self) -> Option<ObjectId> {
        self.clipboard
    }

    /// Returns the latest clipboard offer advertised on the bound `Clipboard` object, if any.
    pub fn clipboard_offer(&self) -> Option<&ClipboardOffer> {
        self.clipboard_offer.as_ref()
    }

    /// Sends `Clipboard.SetSnapshot` to publish an eager immutable clipboard snapshot.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Clipboard.SetSnapshot wire arguments directly"
    )]
    pub fn clipboard_set_snapshot<S: AsRef<str>>(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        types: &[S],
        payload: &[u8],
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .is_err()
            || !self.surfaces.contains_key(&focus_surface)
        {
            return Err(ClientError::InvalidState);
        }
        let mut wire_types = ClipboardTypeList::new();
        for tag in types {
            let wire_tag = ClipboardTypeTag::from_str_checked(tag.as_ref())
                .map_err(violation_to_encode_error)?;
            wire_types
                .push(wire_tag)
                .map_err(violation_to_encode_error)?;
        }
        let wire_payload =
            ClipboardPayload::from_slice(payload).map_err(violation_to_encode_error)?;
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::clipboard_set");
        let req = Request::ClipboardSetSnapshot {
            queued_before: self.queued_sent,
            focus_surface,
            input_serial,
            types: wire_types,
            payload: wire_payload,
        };
        self.call_expect_ok(clipboard, &req, None, deadline)
    }

    /// Sends `Clipboard.ReadSnapshot` and consumes the reserved `Clipboard.SnapshotData`
    /// delivered immediately before `Reply(Ok)`, returning `Ok(None)` when absent or unmatched.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Clipboard.ReadSnapshot wire arguments directly"
    )]
    pub fn clipboard_read_snapshot(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        expected_version: u64,
        wanted_type: &str,
        deadline: Option<MonoTime>,
    ) -> Result<Option<ClipboardSnapshotPayload>, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .is_err()
            || !self.surfaces.contains_key(&focus_surface)
        {
            return Err(ClientError::InvalidState);
        }
        let wire_tag =
            ClipboardTypeTag::from_str_checked(wanted_type).map_err(violation_to_encode_error)?;
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::clipboard_read");
        let req = Request::ClipboardReadSnapshot {
            queued_before: self.queued_sent,
            focus_surface,
            input_serial,
            expected_version,
            wanted_type: wire_tag,
        };
        self.pending_clipboard_snapshot = None;
        self.call_expect_ok(clipboard, &req, None, deadline)?;
        self.drain_events()?;
        Ok(self.pending_clipboard_snapshot.take())
    }

    /// Sends `Clipboard.Clear` to clear the server clipboard when this session owns the snapshot.
    pub fn clipboard_clear(
        &mut self,
        clipboard: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        let req = Request::ClipboardClear {
            queued_before: self.queued_sent,
        };
        self.call_expect_ok(clipboard, &req, None, deadline)
    }

    /// Queues `Clipboard.Destroy` and retires the local singleton `Clipboard` handle.
    pub fn destroy_clipboard(&mut self, clipboard: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(clipboard, InterfaceId::Clipboard)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(clipboard, &Request::ClipboardDestroy)?;
        let _ = self.table.remove(clipboard);
        self.retired.record(clipboard);
        if self.clipboard == Some(clipboard) {
            self.clipboard = None;
            self.clipboard_offer = None;
        }
        self.pending_clipboard_snapshot = None;
        Ok(())
    }

    /// Binds the privileged `ShellManager` global when advertised in `Welcome`.
    pub fn bind_shell_manager(
        &mut self,
        version: u32,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        self.bind_global(InterfaceId::ShellManager, version, deadline)
    }

    /// Creates a `ShellSurface` role object bound to `surface` via `manager`
    /// (negotiating `ShellSurface` v2 when `manager` is bound at v2+, else v1).
    pub fn create_shell_surface(
        &mut self,
        manager: ObjectId,
        surface: ObjectId,
        role: ShellSurfaceRole,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mgr_ver = self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .map_err(|_| ClientError::InvalidState)?;
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        let version = mgr_ver.min(2);
        let new_id = self.alloc_id()?;
        let req = Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: self.queued_sent,
            new_id,
            version,
            surface,
            role,
        });
        self.call_expect_ok(manager, &req, None, deadline)?;
        self.table
            .insert_client(new_id, InterfaceId::ShellSurface, version)?;
        self.shell_surfaces.insert(new_id, surface);
        Ok(new_id)
    }

    /// Requests privileged keyboard focus transfer to `view_id` (`ShellManager` v2).
    pub fn focus_view(
        &mut self,
        manager: ObjectId,
        view_id: u64,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mgr_ver = self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .map_err(|_| ClientError::InvalidState)?;
        if mgr_ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let req = Request::Shell(ShellRequest::FocusView {
            queued_before: self.queued_sent,
            view_id,
        });
        self.call_expect_ok(manager, &req, None, deadline)
    }

    /// Requests that the window policy activate and focus `view_id`.
    pub fn activate_view(
        &mut self,
        manager: ObjectId,
        view_id: u64,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        let req = Request::Shell(ShellRequest::ActivateView {
            queued_before: self.queued_sent,
            view_id,
        });
        self.call_expect_ok(manager, &req, None, deadline)
    }

    /// Requests stopping running jobs of `session_id` (`0` targets the foreground session).
    pub fn request_stop(
        &mut self,
        manager: ObjectId,
        session_id: u64,
        scope: ShellStopScope,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        let req = Request::Shell(ShellRequest::RequestStop {
            queued_before: self.queued_sent,
            session_id,
            scope,
        });
        self.call_expect_ok(manager, &req, None, deadline)
    }

    /// Requests placing `shell_surface` in `layer` at `(x, y, width, height)`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors ShellSurface.SetPlacement wire arguments directly"
    )]
    pub fn set_shell_surface_placement(
        &mut self,
        shell_surface: ObjectId,
        layer: ShellLayer,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.shell_surfaces.contains_key(&shell_surface) {
            return Err(ClientError::InvalidState);
        }
        let ver = self
            .table
            .get_kind(shell_surface, InterfaceId::ShellSurface)
            .map_err(|_| ClientError::InvalidState)?;
        let req = if ver >= 2 {
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: self.queued_sent,
                layer,
                x,
                y,
                width,
                height,
                output_id: 0,
            })
        } else {
            Request::Shell(ShellRequest::SetPlacement {
                queued_before: self.queued_sent,
                layer,
                x,
                y,
                width,
                height,
            })
        };
        self.call_expect_ok(shell_surface, &req, None, deadline)
    }

    /// Requests placing `shell_surface` in `layer` on `output_id` at `(x, y, width, height)` (`ShellSurface` v2).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors ShellSurface.SetPlacementV2 wire arguments directly"
    )]
    pub fn set_shell_surface_placement_v2(
        &mut self,
        shell_surface: ObjectId,
        layer: ShellLayer,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        output_id: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let ver = self
            .table
            .get_kind(shell_surface, InterfaceId::ShellSurface)
            .map_err(|_| ClientError::InvalidState)?;
        if ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let req = Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: self.queued_sent,
            layer,
            x,
            y,
            width,
            height,
            output_id,
        });
        self.call_expect_ok(shell_surface, &req, None, deadline)
    }

    /// Toggles visibility of `shell_surface` (`ShellSurface` v2).
    pub fn set_shell_surface_visible(
        &mut self,
        shell_surface: ObjectId,
        visible: bool,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let ver = self
            .table
            .get_kind(shell_surface, InterfaceId::ShellSurface)
            .map_err(|_| ClientError::InvalidState)?;
        if ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let req = Request::Shell(ShellRequest::SetVisible {
            queued_before: self.queued_sent,
            visible,
        });
        self.call_expect_ok(shell_surface, &req, None, deadline)
    }

    /// Switches stacking layer of `shell_surface` (`ShellSurface` v2).
    pub fn set_shell_surface_layer(
        &mut self,
        shell_surface: ObjectId,
        layer: ShellLayer,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let ver = self
            .table
            .get_kind(shell_surface, InterfaceId::ShellSurface)
            .map_err(|_| ClientError::InvalidState)?;
        if ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let req = Request::Shell(ShellRequest::SetLayer {
            queued_before: self.queued_sent,
            layer,
        });
        self.call_expect_ok(shell_surface, &req, None, deadline)
    }

    /// Queues `ShellSurface.Destroy`.
    pub fn destroy_shell_surface(&mut self, shell_surface: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.shell_surfaces.contains_key(&shell_surface) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(shell_surface, &Request::Shell(ShellRequest::DestroySurface))?;
        let _ = self.table.remove(shell_surface);
        self.retired.record(shell_surface);
        self.shell_surfaces.remove(&shell_surface);
        Ok(())
    }

    /// Queues `ShellManager.Destroy` without removing existing `ShellSurface` objects.
    pub fn destroy_shell_manager(&mut self, manager: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(manager, InterfaceId::ShellManager)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(manager, &Request::Shell(ShellRequest::DestroyManager))?;
        let _ = self.table.remove(manager);
        self.retired.record(manager);
        if self.shell_manager == Some(manager) {
            self.shell_manager = None;
        }
        Ok(())
    }

    /// Acquires the `Keyboard` child object for `seat`.
    pub fn get_keyboard(
        &mut self,
        seat: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let seat_ver = self
            .table
            .get_kind(seat, InterfaceId::Seat)
            .map_err(|_| ClientError::InvalidState)?;
        let new_id = self.alloc_id()?;
        let req = Request::SeatGetKeyboard {
            queued_before: self.queued_sent,
            new_id,
            version: seat_ver,
        };
        self.call_expect_ok(seat, &req, None, deadline)?;
        self.table
            .insert_client(new_id, InterfaceId::Keyboard, seat_ver)?;
        self.keyboard = Some(new_id);
        Ok(new_id)
    }

    /// Allocates shared memory and registers a `Buffer` object on the server.
    pub fn create_buffer(
        &mut self,
        desc: BufferDesc,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mem = self
            .transport
            .create_memory(usize::try_from(desc.byte_len()).unwrap_or(usize::MAX))?;
        let new_id = self.alloc_id()?;
        let req = Request::CreateBuffer {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
            width: desc.width(),
            height: desc.height(),
            stride: desc.stride(),
            format: desc.format(),
        };
        self.call_expect_ok(ObjectId::SESSION, &req, Some(&mem), deadline)?;
        self.table.insert_client(new_id, InterfaceId::Buffer, 1)?;
        self.buffers.insert(
            new_id,
            ClientBuffer {
                mem,
                desc,
                busy_seq: None,
            },
        );
        Ok(new_id)
    }

    /// Grants mutable access to the pixel memory backing `buffer` when not busy.
    pub fn buffer_pixels_mut(&mut self, buffer: ObjectId) -> Result<&mut [u8], ClientError> {
        let entry = self
            .buffers
            .get_mut(&buffer)
            .ok_or(ClientError::InvalidState)?;
        if entry.busy_seq.is_some() {
            return Err(ClientError::BufferBusy);
        }
        Ok(self.transport.memory_mut(&mut entry.mem)?)
    }

    /// Descriptor of a registered client buffer.
    pub fn buffer_desc(&self, buffer: ObjectId) -> Option<BufferDesc> {
        self.buffers.get(&buffer).map(|b| b.desc)
    }

    /// Whether `buffer` is still held busy awaiting `Buffer.Released`.
    pub fn is_buffer_busy(&self, buffer: ObjectId) -> bool {
        self.buffers
            .get(&buffer)
            .is_some_and(|b| b.busy_seq.is_some())
    }

    /// Number of client shared-memory buffers currently held by this session.
    pub fn live_buffer_count(&self) -> usize {
        self.buffers.len()
    }

    /// Creates a `Surface` object on the server (version 2 when negotiated on `Session` v2+, else 1).
    pub fn create_surface(&mut self, deadline: Option<MonoTime>) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let new_id = self.alloc_id()?;
        let version = if self.welcome.session_version >= 2 {
            2
        } else {
            1
        };
        let req = Request::CreateSurface {
            queued_before: self.queued_sent,
            new_id,
            version,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table
            .insert_client(new_id, InterfaceId::Surface, version)?;
        self.surfaces.insert(new_id, true);
        Ok(new_id)
    }

    /// Returns the commit sequence number that the next commit will use.
    pub const fn next_commit_seq(&self) -> u64 {
        self.commit_seq
    }

    /// Creates a `FrameCredit` pacing object for `surface` (`Surface` v2).
    pub fn request_frame(
        &mut self,
        surface: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let surface_ver = self
            .table
            .get_kind(surface, InterfaceId::Surface)
            .map_err(|_| ClientError::InvalidState)?;
        if surface_ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let new_id = self.alloc_id()?;
        let req = Request::SurfaceRequestFrame {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
        };
        self.call_expect_ok(surface, &req, None, deadline)?;
        self.table
            .insert_client(new_id, InterfaceId::FrameCredit, 1)?;
        self.frame_credits.insert(new_id, surface);
        Ok(new_id)
    }

    /// Queues `FrameCredit.Destroy`.
    pub fn destroy_frame_credit(&mut self, credit: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.frame_credits.contains_key(&credit) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(credit, &Request::FrameCreditDestroy)?;
        let _ = self.table.remove(credit);
        self.retired.record(credit);
        self.frame_credits.remove(&credit);
        Ok(())
    }

    /// Creates a one-shot `PresentationFeedback` object tracking `commit_seq` on `surface` (`Surface` v2).
    pub fn request_feedback(
        &mut self,
        surface: ObjectId,
        commit_seq: u64,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let surface_ver = self
            .table
            .get_kind(surface, InterfaceId::Surface)
            .map_err(|_| ClientError::InvalidState)?;
        if surface_ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        let new_id = self.alloc_id()?;
        let req = Request::SurfaceRequestFeedback {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
            commit_seq,
        };
        self.call_expect_ok(surface, &req, None, deadline)?;
        self.table
            .insert_client(new_id, InterfaceId::PresentationFeedback, 1)?;
        self.feedbacks.insert(new_id, surface);
        Ok(new_id)
    }

    /// Queues `PresentationFeedback.Destroy` for an unretired feedback object.
    pub fn destroy_feedback(&mut self, feedback: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.feedbacks.contains_key(&feedback) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(feedback, &Request::PresentationFeedbackDestroy)?;
        let _ = self.table.remove(feedback);
        self.retired.record(feedback);
        self.feedbacks.remove(&feedback);
        Ok(())
    }

    /// Creates an `AppView` role object bound to `surface`.
    pub fn create_app_view(
        &mut self,
        surface: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        let new_id = self.alloc_id()?;
        let req = Request::CreateAppView {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
            surface,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, InterfaceId::AppView, 1)?;
        self.views.insert(new_id, surface);
        Ok(new_id)
    }

    /// Creates a v2 `AppView` role object bound to `surface` (`Session` v2+).
    pub fn create_app_view_v2(
        &mut self,
        surface: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.welcome.session_version < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        let new_id = self.alloc_id()?;
        let req = Request::CreateAppView {
            queued_before: self.queued_sent,
            new_id,
            version: 2,
            surface,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, InterfaceId::AppView, 2)?;
        self.views.insert(new_id, surface);
        Ok(new_id)
    }

    /// Creates a `Dialog` role (`AppView` v2) bound to `surface` (`Session` v2+).
    pub fn create_dialog(
        &mut self,
        surface: ObjectId,
        parent: Option<ObjectId>,
        modal: bool,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.welcome.session_version < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        if let Some(parent_view) = parent
            && !self.views.contains_key(&parent_view)
        {
            return Err(ClientError::InvalidState);
        }
        let new_id = self.alloc_id()?;
        let req = Request::CreateDialog {
            queued_before: self.queued_sent,
            new_id,
            version: 2,
            surface,
            parent: parent.map_or(0, ObjectId::get),
            modal,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, InterfaceId::AppView, 2)?;
        self.views.insert(new_id, surface);
        Ok(new_id)
    }

    /// Queues `AppView.AckConfigure(serial)` for a v2 `AppView` or `Dialog`.
    pub fn ack_configure(&mut self, view: ObjectId, serial: u32) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let ver = self
            .table
            .get_kind(view, InterfaceId::AppView)
            .map_err(|_| ClientError::InvalidState)?;
        if ver < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        if serial == 0 {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(view, &Request::AppViewAckConfigure { serial })
    }

    /// Pops the oldest pending `AppView.Configure` v2 serial received for `view`.
    pub fn take_configure_serial(&mut self, view: ObjectId) -> Option<u32> {
        let q = self.pending_configure_serials.get_mut(&view)?;
        let serial = q.pop_front();
        if q.is_empty() {
            self.pending_configure_serials.remove(&view);
        }
        serial
    }

    /// Creates a `Popup` role object anchored on `parent` surface (`Session` v2+).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Session.CreatePopup wire arguments directly"
    )]
    pub fn create_popup(
        &mut self,
        surface: ObjectId,
        parent: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.welcome.session_version < 2 {
            return Err(ClientError::UnsupportedInterface);
        }
        if !self.surfaces.contains_key(&surface) || !self.surfaces.contains_key(&parent) {
            return Err(ClientError::InvalidState);
        }
        let new_id = self.alloc_id()?;
        let req = Request::CreatePopup {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
            surface,
            parent,
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, InterfaceId::Popup, 1)?;
        self.popups.insert(new_id, surface);
        Ok(new_id)
    }

    /// Repositions a live `Popup` object (`Popup.Reposition`).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Popup.Reposition wire arguments directly"
    )]
    pub fn reposition_popup(
        &mut self,
        popup: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.popups.contains_key(&popup) {
            return Err(ClientError::InvalidState);
        }
        let req = Request::PopupReposition {
            queued_before: self.queued_sent,
            anchor_x,
            anchor_y,
            anchor_width,
            anchor_height,
            width,
            height,
        };
        self.call_expect_ok(popup, &req, None, deadline)
    }

    /// Queues `Popup.Destroy`.
    pub fn destroy_popup(&mut self, popup: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.popups.contains_key(&popup) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(popup, &Request::PopupDestroy)?;
        let _ = self.table.remove(popup);
        self.retired.record(popup);
        self.popups.remove(&popup);
        Ok(())
    }

    /// Queues an atomic `Surface.Commit` referencing `buffer` and `damage`, returning the commit sequence number.
    pub fn commit(
        &mut self,
        surface: ObjectId,
        buffer: ObjectId,
        damage: DamageRectList,
    ) -> Result<u64, ClientError> {
        self.commit_v2(surface, buffer, damage, 0)
    }

    /// Queues an atomic `Surface.Commit` (v2 with `trace` when `surface` is v2+, else v1),
    /// returning the commit sequence number.
    pub fn commit_v2(
        &mut self,
        surface: ObjectId,
        buffer: ObjectId,
        damage: DamageRectList,
        trace: u64,
    ) -> Result<u64, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let surface_ver = self
            .table
            .get_kind(surface, InterfaceId::Surface)
            .map_err(|_| ClientError::InvalidState)?;
        let is_busy = self
            .buffers
            .get(&buffer)
            .ok_or(ClientError::InvalidState)?
            .busy_seq
            .is_some();
        if is_busy {
            return Err(ClientError::BufferBusy);
        }
        let seq = self.commit_seq;
        let req = if surface_ver >= 2 {
            Request::SurfaceCommitV2 {
                seq,
                buffer,
                damage,
                trace,
            }
        } else {
            Request::SurfaceCommit {
                seq,
                buffer,
                damage,
            }
        };
        self.send_queued(surface, &req)?;
        self.commit_seq = self.commit_seq.saturating_add(1);
        if let Some(buf) = self.buffers.get_mut(&buffer) {
            buf.busy_seq = Some(seq);
        }
        Ok(seq)
    }

    /// Queues `Buffer.Destroy` for an unbusy buffer.
    pub fn destroy_buffer(&mut self, buffer: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let is_busy = self
            .buffers
            .get(&buffer)
            .ok_or(ClientError::InvalidState)?
            .busy_seq
            .is_some();
        if is_busy {
            return Err(ClientError::BufferBusy);
        }
        self.send_queued(buffer, &Request::BufferDestroy)?;
        let _ = self.table.remove(buffer);
        self.retired.record(buffer);
        self.buffers.remove(&buffer);
        Ok(())
    }

    /// Queues `AppView.Destroy`.
    pub fn destroy_app_view(&mut self, view: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.views.contains_key(&view) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(view, &Request::AppViewDestroy)?;
        let _ = self.table.remove(view);
        self.retired.record(view);
        self.views.remove(&view);
        self.pending_configure_serials.remove(&view);
        Ok(())
    }

    /// Queues `Surface.Destroy`.
    pub fn destroy_surface(&mut self, surface: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(surface, &Request::SurfaceDestroy)?;
        let _ = self.table.remove(surface);
        self.retired.record(surface);
        self.surfaces.remove(&surface);
        let cascaded_shell: Vec<ObjectId> = self
            .shell_surfaces
            .iter()
            .filter_map(|(&ss_id, &surf_id)| (surf_id == surface).then_some(ss_id))
            .collect();
        for ss_id in cascaded_shell {
            self.shell_surfaces.remove(&ss_id);
            let _ = self.table.remove(ss_id);
            self.retired.record(ss_id);
        }
        let cascaded_popups: Vec<ObjectId> = self
            .popups
            .iter()
            .filter_map(|(&pop_id, &surf_id)| (surf_id == surface).then_some(pop_id))
            .collect();
        for pop_id in cascaded_popups {
            self.popups.remove(&pop_id);
            let _ = self.table.remove(pop_id);
            self.retired.record(pop_id);
        }
        let cascaded_credits: Vec<ObjectId> = self
            .frame_credits
            .iter()
            .filter_map(|(&fc_id, &surf_id)| (surf_id == surface).then_some(fc_id))
            .collect();
        for fc_id in cascaded_credits {
            self.frame_credits.remove(&fc_id);
            let _ = self.table.remove(fc_id);
            self.retired.record(fc_id);
        }
        // In-flight PresentationFeedback objects stay in `self.table` and
        // `self.feedbacks` until the server delivers `Presented`/`Discarded`
        // (e.g. `Discarded` triggered by `Surface.Destroy`) or the caller
        // explicitly calls `destroy_feedback`.
        Ok(())
    }

    /// Queues `Keyboard.Destroy`.
    pub fn destroy_keyboard(&mut self, keyboard: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self
            .table
            .get_kind(keyboard, InterfaceId::Keyboard)
            .is_err()
        {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(keyboard, &Request::KeyboardDestroy)?;
        let _ = self.table.remove(keyboard);
        self.retired.record(keyboard);
        if self.keyboard == Some(keyboard) {
            self.keyboard = None;
        }
        Ok(())
    }

    /// Queues `Seat.Destroy`.
    pub fn destroy_seat(&mut self, seat: ObjectId) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.table.get_kind(seat, InterfaceId::Seat).is_err() {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(seat, &Request::SeatDestroy)?;
        let _ = self.table.remove(seat);
        self.retired.record(seat);
        if self.seat == Some(seat) {
            self.seat = None;
        }
        Ok(())
    }

    /// Drains all buffered wire events from the transport, handles `Ping` / `Buffer.Released` /
    /// stale-epoch filtering, and returns the count of newly queued [`ClientEvent`]s.
    pub fn drain_events(&mut self) -> Result<usize, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mut frame = [0_u8; MAX_FRAME_V2];
        let mut added = 0_usize;

        loop {
            let len = match self.transport.take_event(&mut frame) {
                Ok(Some(len)) => len,
                Ok(None) => break,
                Err(err) => {
                    if matches!(err, TransportError::Closed | TransportError::Timeout) {
                        self.closed = true;
                    }
                    if added > 0 && matches!(err, TransportError::Closed) {
                        return Ok(added);
                    }
                    return Err(ClientError::from(err));
                }
            };
            let wire = &frame[..len];
            if let Ok(hdr) = FrameHeader::parse(wire)
                && let Ok(obj) = ObjectId::new(hdr.object)
                && self.table.get(obj).is_none()
                && self.retired.contains(obj)
            {
                continue;
            }
            match decode_event(wire, &self.table) {
                Ok(decoded) => match decoded.event {
                    Event::Shell(shell_evt) => {
                        let mapped = match shell_evt {
                            ShellEvent::ViewAppeared {
                                view_id,
                                session_id,
                                role,
                            } => ShellExtensionEvent::ViewAppeared {
                                view_id,
                                session_id,
                                role,
                            },
                            ShellEvent::ViewDisappeared {
                                view_id,
                                session_id,
                            } => ShellExtensionEvent::ViewDisappeared {
                                view_id,
                                session_id,
                            },
                            ShellEvent::ActiveViewChanged {
                                view_id,
                                session_id,
                                focus_gen,
                            } => ShellExtensionEvent::ActiveViewChanged {
                                view_id,
                                session_id,
                                focus_gen,
                            },
                            ShellEvent::StopReported { stop_id, outcome } => {
                                ShellExtensionEvent::StopReported { stop_id, outcome }
                            }
                            ShellEvent::Configure { width, height } => {
                                ShellExtensionEvent::Configure {
                                    shell_surface: decoded.object,
                                    width,
                                    height,
                                }
                            }
                            ShellEvent::ViewReady {
                                view_id,
                                session_id,
                            } => ShellExtensionEvent::ViewReady {
                                view_id,
                                session_id,
                            },
                            ShellEvent::ViewUnresponsive {
                                view_id,
                                session_id,
                            } => ShellExtensionEvent::ViewUnresponsive {
                                view_id,
                                session_id,
                            },
                            ShellEvent::ViewRecovered {
                                view_id,
                                session_id,
                            } => ShellExtensionEvent::ViewRecovered {
                                view_id,
                                session_id,
                            },
                            ShellEvent::AppDialogRequested {
                                view_id,
                                session_id,
                                parent_view_id,
                                modal,
                            } => ShellExtensionEvent::AppDialogRequested {
                                view_id,
                                session_id,
                                parent_view_id,
                                modal,
                            },
                        };
                        self.shell_events.push_back(mapped);
                        if self.extension_hook.is_some() {
                            self.forward_extension_event(wire)?;
                        }
                    }
                    other => {
                        if let Some(ev) = self.handle_core_event(decoded.object, other)? {
                            self.events.push_back(ev);
                            added = added.saturating_add(1);
                            if self.closed {
                                break;
                            }
                        }
                    }
                },
                Err(ViolationReason::UnknownOperation) => {
                    if let Ok(hdr) = FrameHeader::parse(wire)
                        && hdr.object == ObjectId::SESSION.get()
                        && hdr.opcode == session_evt::LOST
                    {
                        self.closed = true;
                        return Err(ClientError::Decode(ViolationReason::UnknownOperation));
                    }
                    self.forward_extension_event(wire)?;
                }
                Err(reason) => {
                    self.closed = true;
                    return Err(ClientError::Decode(reason));
                }
            }
        }

        Ok(added)
    }

    fn handle_core_event(
        &mut self,
        object: ObjectId,
        event: Event,
    ) -> Result<Option<ClientEvent>, ClientError> {
        match event {
            Event::Ping { serial } => {
                self.send_pong(serial)?;
                Ok(None)
            }
            Event::Violation {
                reason,
                opcode,
                object,
            } => {
                self.closed = true;
                Err(ClientError::ServerViolation {
                    reason,
                    opcode,
                    object,
                })
            }
            Event::BufferReleased { commit_seq } => {
                if let Some(buf) = self.buffers.get_mut(&object)
                    && buf.busy_seq == Some(commit_seq)
                {
                    buf.busy_seq = None;
                }
                Ok(Some(ClientEvent::BufferReleased {
                    buffer: object,
                    commit_seq,
                }))
            }
            Event::AppViewConfigure { width, height } => Ok(Some(ClientEvent::Configure {
                view: object,
                width,
                height,
            })),
            Event::AppViewConfigureV2 {
                width,
                height,
                serial,
            } => {
                if serial != 0 {
                    let q = self.pending_configure_serials.entry(object).or_default();
                    if q.len() >= 64 {
                        q.pop_front();
                    }
                    q.push_back(serial);
                }
                Ok(Some(ClientEvent::Configure {
                    view: object,
                    width,
                    height,
                }))
            }
            Event::KeyboardEnter {
                surface,
                epoch,
                focus_gen,
            } => {
                if epoch != self.welcome.epoch {
                    return Ok(None);
                }
                Ok(Some(ClientEvent::KeyboardEnter {
                    surface,
                    epoch,
                    focus_gen,
                }))
            }
            Event::KeyboardLeave {
                surface,
                epoch,
                focus_gen,
            } => {
                if epoch != self.welcome.epoch {
                    return Ok(None);
                }
                Ok(Some(ClientEvent::KeyboardLeave {
                    surface,
                    epoch,
                    focus_gen,
                }))
            }
            Event::KeyboardKey {
                surface,
                epoch,
                focus_gen,
                event,
            } => {
                if epoch != self.welcome.epoch {
                    return Ok(None);
                }
                Ok(Some(ClientEvent::KeyboardKey {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                }))
            }
            Event::KeyboardKeyV2 {
                surface,
                epoch,
                focus_gen,
                event,
                trace,
            } => {
                if epoch != self.welcome.epoch {
                    return Ok(None);
                }
                Ok(Some(ClientEvent::KeyboardKeyV2 {
                    surface,
                    epoch,
                    focus_gen,
                    event,
                    trace,
                }))
            }
            Event::KeyboardOverflow => Ok(Some(ClientEvent::KeyboardOverflow)),
            Event::FrameCredit {
                target_time,
                interval_ns,
            } => Ok(Some(ClientEvent::FrameCredit {
                credit: object,
                target_time,
                interval_ns,
            })),
            Event::PresentationPresented {
                commit_seq,
                time,
                trace,
            } => {
                self.feedbacks.remove(&object);
                let _ = self.table.remove(object);
                self.retired.record(object);
                Ok(Some(ClientEvent::PresentationPresented {
                    feedback: object,
                    commit_seq,
                    time,
                    trace,
                }))
            }
            Event::PresentationDiscarded { commit_seq, trace } => {
                self.feedbacks.remove(&object);
                let _ = self.table.remove(object);
                self.retired.record(object);
                Ok(Some(ClientEvent::PresentationDiscarded {
                    feedback: object,
                    commit_seq,
                    trace,
                }))
            }
            Event::SessionLost { epoch } => {
                if self.welcome.session_version < 2 {
                    self.closed = true;
                    return Err(ClientError::Decode(ViolationReason::UnknownOperation));
                }
                if epoch.get() == 0 {
                    self.closed = true;
                    return Err(ClientError::Decode(ViolationReason::OutOfRange));
                }
                if epoch != self.welcome.epoch {
                    return Ok(None);
                }
                self.lost_epoch = Some(epoch);
                self.closed = true;
                Ok(Some(ClientEvent::SessionLost { epoch }))
            }
            Event::PopupConfigure {
                x,
                y,
                width,
                height,
            } => Ok(Some(ClientEvent::PopupConfigure {
                popup: object,
                x,
                y,
                width,
                height,
            })),
            Event::PopupDismissed => Ok(Some(ClientEvent::PopupDismissed { popup: object })),
            Event::OutputGeometry {
                output_id,
                x,
                y,
                logical_width,
                logical_height,
                transform,
                scale_num,
                scale_den,
            } => Ok(Some(ClientEvent::OutputGeometry {
                output: object,
                output_id,
                x,
                y,
                logical_width,
                logical_height,
                transform,
                scale_num,
                scale_den,
            })),
            Event::OutputModeChanged {
                output_id,
                logical_width,
                logical_height,
                refresh_millihz,
            } => Ok(Some(ClientEvent::OutputModeChanged {
                output: object,
                output_id,
                logical_width,
                logical_height,
                refresh_millihz,
            })),
            Event::OutputRemoved { output_id } => Ok(Some(ClientEvent::OutputRemoved {
                output: object,
                output_id,
            })),
            Event::OutputDone { output_id } => Ok(Some(ClientEvent::OutputDone {
                output: object,
                output_id,
            })),
            Event::ClipboardOfferAvailable { version, types } => {
                let offer_types: Vec<String> = types
                    .as_slice()
                    .iter()
                    .map(|tag| tag.as_str().to_owned())
                    .collect();
                if self.clipboard == Some(object) {
                    self.clipboard_offer = Some(ClipboardOffer {
                        version,
                        types: offer_types.clone(),
                    });
                }
                Ok(Some(ClientEvent::ClipboardOfferAvailable {
                    clipboard: object,
                    version,
                    types: offer_types,
                }))
            }
            Event::ClipboardSnapshotData {
                version,
                type_tag,
                payload,
            } => {
                if self.clipboard == Some(object) {
                    self.pending_clipboard_snapshot = Some(ClipboardSnapshotPayload {
                        version,
                        type_tag: type_tag.as_str().to_owned(),
                        payload: payload.as_slice().to_vec(),
                    });
                }
                Ok(None)
            }
            Event::Welcome { .. }
            | Event::Reply { .. }
            | Event::SeatCapabilities { .. }
            | Event::Shell(_)
            | Event::Reserved(_) => Ok(None),
        }
    }

    fn forward_extension_event(&mut self, wire: &[u8]) -> Result<(), ClientError> {
        let hdr = FrameHeader::parse(wire)?;
        let obj = ObjectId::new(hdr.object)?;
        let payload = wire.get(HEADER_LEN..).unwrap_or(&[]);
        if let Some(mut hook) = self.extension_hook.take() {
            hook(obj, hdr.opcode, payload);
            if self.extension_hook.is_none() {
                self.extension_hook = Some(hook);
            }
        }
        Ok(())
    }

    /// Waits for new application-facing events up to `deadline`.
    pub fn wait_events(&mut self, deadline: Option<MonoTime>) -> Result<WaitEnd, ClientError> {
        if !self.closed
            && let Err(err) = self.drain_events()
        {
            if !self.events.is_empty() {
                return Ok(WaitEnd::Events);
            }
            return Err(err);
        }
        if !self.events.is_empty() {
            return Ok(WaitEnd::Events);
        }
        if self.closed {
            return Err(ClientError::Closed);
        }

        loop {
            let end = match self.transport.wait(deadline) {
                Ok(end) => end,
                Err(err) => {
                    if !self.closed {
                        let _ = self.drain_events();
                    }
                    if !self.events.is_empty() {
                        return Ok(WaitEnd::Events);
                    }
                    if matches!(err, TransportError::Closed | TransportError::Timeout) {
                        self.closed = true;
                    }
                    return Err(ClientError::from(err));
                }
            };
            if let Err(err) = self.drain_events() {
                if !self.events.is_empty() {
                    return Ok(WaitEnd::Events);
                }
                return Err(err);
            }
            if !self.events.is_empty() {
                return Ok(WaitEnd::Events);
            }
            match end {
                WaitEnd::Events => continue,
                WaitEnd::Deadline => return Ok(WaitEnd::Deadline),
                WaitEnd::Idle => return Ok(WaitEnd::Idle),
            }
        }
    }

    /// Pops the next queued application-facing event.
    pub fn pop_event(&mut self) -> Option<ClientEvent> {
        self.events.pop_front()
    }

    /// Pops the next queued shell-extension event.
    pub fn pop_shell_event(&mut self) -> Option<ShellExtensionEvent> {
        self.shell_events.pop_front()
    }

    /// Whether any shell-extension events are queued locally.
    pub fn has_shell_events(&self) -> bool {
        !self.shell_events.is_empty()
    }

    /// Waits for either core [`ClientEvent`]s or [`ShellExtensionEvent`]s up to `deadline`.
    pub fn wait_any_events(&mut self, deadline: Option<MonoTime>) -> Result<WaitEnd, ClientError> {
        if !self.closed
            && let Err(err) = self.drain_events()
        {
            if !self.events.is_empty() || !self.shell_events.is_empty() {
                return Ok(WaitEnd::Events);
            }
            return Err(err);
        }
        if !self.events.is_empty() || !self.shell_events.is_empty() {
            return Ok(WaitEnd::Events);
        }
        if self.closed {
            return Err(ClientError::Closed);
        }

        loop {
            let end = match self.transport.wait(deadline) {
                Ok(end) => end,
                Err(err) => {
                    if !self.closed {
                        let _ = self.drain_events();
                    }
                    if !self.events.is_empty() || !self.shell_events.is_empty() {
                        return Ok(WaitEnd::Events);
                    }
                    if matches!(err, TransportError::Closed | TransportError::Timeout) {
                        self.closed = true;
                    }
                    return Err(ClientError::from(err));
                }
            };
            if let Err(err) = self.drain_events() {
                if !self.events.is_empty() || !self.shell_events.is_empty() {
                    return Ok(WaitEnd::Events);
                }
                return Err(err);
            }
            if !self.events.is_empty() || !self.shell_events.is_empty() {
                return Ok(WaitEnd::Events);
            }
            match end {
                WaitEnd::Events => continue,
                WaitEnd::Deadline => return Ok(WaitEnd::Deadline),
                WaitEnd::Idle => return Ok(WaitEnd::Idle),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use kosmo_proto::{
        DispatchOutcome, EncodeError, Event, MAX_FRAME, ObjectId, ServerConfig, SessionNegotiator,
        SessionRole, ShellEvent, ShellLayer, ShellSurfaceRole, ShellViewRole, ViolationReason,
        encode_event, shell_manager_evt, shell_surface_evt,
    };
    use kosmo_types::{Epoch, MonoTime};

    use super::*;
    use crate::channel::{ChannelServerEnd, ChannelTransport};

    fn encode_evt(object: ObjectId, event: &Event) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_event(object, event, &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn connect_shell_channel() -> (ClientSession<ChannelTransport>, ChannelServerEnd) {
        let (mut transport, server) = ChannelTransport::new_pair(|| MonoTime::from_nanos(100));
        let cfg = ServerConfig::v0_default(Epoch::new(1));
        let neg = Arc::new(Mutex::new(SessionNegotiator::new(cfg, SessionRole::SHELL)));
        let neg_hook = Arc::clone(&neg);
        transport.set_step_hook(move |srv| {
            let mut n = neg_hook.lock().unwrap();
            let mut buf = [0_u8; MAX_FRAME];
            while let Some(len) = srv.take_queued(&mut buf) {
                match n.handle_raw_request(&buf[..len], 0, 0) {
                    DispatchOutcome::Accepted => {}
                    DispatchOutcome::Violation(ev) => {
                        let _ = srv.post(&encode_evt(ObjectId::SESSION, &ev));
                        srv.close_server();
                        return;
                    }
                    _ => {}
                }
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let (att_objs, att_bytes) = match mem {
                    Some(m) => {
                        let b = m.len();
                        srv.drop_memory(m);
                        (1, b)
                    }
                    None => (0, 0),
                };
                match n.handle_raw_request(&buf[..len], att_objs, att_bytes) {
                    DispatchOutcome::Welcome(ev) => {
                        let _ = srv.reply(&encode_evt(ObjectId::SESSION, &ev));
                    }
                    DispatchOutcome::Reply {
                        event,
                        close_connection,
                    } => {
                        let _ = srv.reply(&encode_evt(ObjectId::SESSION, &event));
                        if close_connection {
                            srv.close_server();
                            return;
                        }
                    }
                    DispatchOutcome::Violation(ev) => {
                        let _ = srv.post(&encode_evt(ObjectId::SESSION, &ev));
                        srv.close_server();
                        return;
                    }
                    DispatchOutcome::Accepted => {}
                }
            }
        });
        let session = ClientSession::connect(transport, 1, None).unwrap();
        (session, server)
    }

    #[test]
    fn shell_client_helpers_cascade_manager_destroy_and_local_errors() {
        let (mut session, mut server) = connect_shell_channel();
        assert_eq!(session.welcome().has_shell_manager(), Some(1));
        assert!(!session.has_shell_events());

        // bind_shell_manager(0, ...) returns UnsupportedInterface without closing session.
        assert_eq!(
            session.bind_shell_manager(0, None),
            Err(ClientError::UnsupportedInterface)
        );
        assert!(!session.closed);

        let mgr = session.bind_shell_manager(1, None).unwrap();

        // activate_view with view_id == 0 fails local wire encode without closing session.
        assert_eq!(
            session.activate_view(mgr, 0, None),
            Err(ClientError::Encode(EncodeError::InvalidField(
                ViolationReason::OutOfRange,
            )))
        );
        assert!(!session.closed);

        // Create two surfaces and two shell surfaces.
        let s1 = session.create_surface(None).unwrap();
        let sh1 = session
            .create_shell_surface(mgr, s1, ShellSurfaceRole::StatusBar, None)
            .unwrap();
        let s2 = session.create_surface(None).unwrap();
        let sh2 = session
            .create_shell_surface(mgr, s2, ShellSurfaceRole::Overlay, None)
            .unwrap();

        // destroy_surface cascades removal of its bound ShellSurface (s1 -> sh1).
        session.destroy_surface(s1).unwrap();
        assert_eq!(
            session.set_shell_surface_placement(sh1, ShellLayer::Shell, 0, 0, 800, 24, None),
            Err(ClientError::InvalidState)
        );
        assert_eq!(
            session.destroy_shell_surface(sh1),
            Err(ClientError::InvalidState)
        );

        // destroy_shell_manager keeps existing shell_surfaces (sh2) live and usable.
        session.destroy_shell_manager(mgr).unwrap();
        let s3 = session.create_surface(None).unwrap();
        assert_eq!(
            session.create_shell_surface(mgr, s3, ShellSurfaceRole::Overlay, None),
            Err(ClientError::InvalidState)
        );
        session
            .set_shell_surface_placement(sh2, ShellLayer::Shell, 0, 0, 800, 24, None)
            .unwrap();

        // Post a ShellSurface.Configure event and verify has_shell_events() transitions false -> true -> false.
        server
            .post(&encode_evt(
                sh2,
                &Event::Shell(ShellEvent::Configure {
                    width: 800,
                    height: 24,
                }),
            ))
            .unwrap();
        assert!(!session.has_shell_events());
        assert_eq!(session.wait_any_events(None), Ok(WaitEnd::Events));
        assert!(session.has_shell_events());
        assert_eq!(session.pop_event(), None);
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::Configure {
                shell_surface: sh2,
                width: 800,
                height: 24,
            })
        );
        assert!(!session.has_shell_events());
    }

    #[test]
    fn shell_extension_hook_and_wait_any_events_drain_on_close() {
        let (mut session, mut server) = connect_shell_channel();
        let mgr = session.bind_shell_manager(1, None).unwrap();
        let surf = session.create_surface(None).unwrap();
        let sh = session
            .create_shell_surface(mgr, surf, ShellSurfaceRole::StatusBar, None)
            .unwrap();

        let hook_log: Arc<Mutex<Vec<(ObjectId, u16, usize)>>> = Arc::new(Mutex::new(Vec::new()));
        let hook_log_cb = Arc::clone(&hook_log);
        session.set_extension_event_hook(move |obj, op, raw| {
            hook_log_cb.lock().unwrap().push((obj, op, raw.len()));
        });

        // Queue two shell events and then close the server side.
        let appeared = Event::Shell(ShellEvent::ViewAppeared {
            view_id: 7,
            session_id: 3,
            role: ShellViewRole::Application,
        });
        let configure = Event::Shell(ShellEvent::Configure {
            width: 800,
            height: 24,
        });
        server.post(&encode_evt(mgr, &appeared)).unwrap();
        server.post(&encode_evt(sh, &configure)).unwrap();

        // wait_events ignores shell-only events (returns Idle) while wait_any_events wakes on them.
        assert_eq!(session.wait_events(None), Ok(WaitEnd::Idle));
        assert!(session.has_shell_events());
        assert_eq!(session.pop_event(), None);

        // Extension hook was invoked with the body payload for both Event::Shell frames.
        assert_eq!(
            *hook_log.lock().unwrap(),
            vec![
                (mgr, shell_manager_evt::VIEW_APPEARED, 20),
                (sh, shell_surface_evt::CONFIGURE, 8),
            ]
        );

        // Close the server while shell events are still queued: wait_any_events must
        // keep returning Ok(WaitEnd::Events) until queued shell events are drained,
        // and only then return Err(ClientError::Closed).
        server.close_server();
        assert_eq!(session.wait_any_events(None), Ok(WaitEnd::Events));
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::ViewAppeared {
                view_id: 7,
                session_id: 3,
                role: ShellViewRole::Application,
            })
        );
        assert_eq!(session.wait_any_events(None), Ok(WaitEnd::Events));
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::Configure {
                shell_surface: sh,
                width: 800,
                height: 24,
            })
        );
        assert!(!session.has_shell_events());
        assert_eq!(session.wait_any_events(None), Err(ClientError::Closed));
    }

    #[test]
    fn v2_frame_credit_feedback_and_traced_commit_roundtrip() {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let negotiator = Arc::new(Mutex::new(SessionNegotiator::new(
            cfg,
            SessionRole::APPLICATION,
        )));
        let neg_cb = Arc::clone(&negotiator);
        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        transport.set_step_hook(move |srv| {
            let mut n = neg_cb.lock().unwrap();
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let _ = n.handle_raw_request(&buf[..len], 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let (objs, bytes) = match mem {
                    Some(m) => {
                        let byte_len = m.len();
                        srv.drop_memory(m);
                        (1, byte_len)
                    }
                    None => (0, 0),
                };
                match n.handle_raw_request(&buf[..len], objs, bytes) {
                    DispatchOutcome::Welcome(ev)
                    | DispatchOutcome::Reply {
                        event: ev,
                        close_connection: _,
                    }
                    | DispatchOutcome::Violation(ev) => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        assert_eq!(session.welcome().session_version, 2);
        let desc =
            BufferDesc::new(4, 4, 16, kosmo_types::PixelFormat::Rgba8Premul).expect("buffer desc");
        let buf = session.create_buffer(desc, None).unwrap();
        let surf = session.create_surface(None).unwrap();
        let _view = session.create_app_view(surf, None).unwrap();
        let credit = session.request_frame(surf, None).unwrap();
        let seq = session.next_commit_seq();
        let fb = session.request_feedback(surf, seq, None).unwrap();
        let committed = session
            .commit_v2(surf, buf, DamageRectList::new(), 42)
            .unwrap();
        assert_eq!(committed, seq);

        let mut enc = [0_u8; MAX_FRAME_V2];
        let n1 = encode_event(
            credit,
            &Event::FrameCredit {
                target_time: 16_666_667,
                interval_ns: 16_666_667,
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..n1]).unwrap();
        let n2 = encode_event(
            fb,
            &Event::PresentationPresented {
                commit_seq: seq,
                time: 16_666_667,
                trace: 42,
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..n2]).unwrap();

        assert_eq!(session.drain_events().unwrap(), 2);
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::FrameCredit {
                credit,
                target_time: 16_666_667,
                interval_ns: 16_666_667,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::PresentationPresented {
                feedback: fb,
                commit_seq: seq,
                time: 16_666_667,
                trace: 42,
            })
        );
        // One-shot feedback object was retired automatically upon delivery.
        assert_eq!(session.destroy_feedback(fb), Err(ClientError::InvalidState));
        session.destroy_frame_credit(credit).unwrap();
    }

    #[test]
    fn late_discarded_after_destroy_surface_decodes_cleanly_without_unknown_object() {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let negotiator = Arc::new(Mutex::new(SessionNegotiator::new(
            cfg,
            SessionRole::APPLICATION,
        )));
        let neg_cb = Arc::clone(&negotiator);
        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        transport.set_step_hook(move |srv| {
            let mut n = neg_cb.lock().unwrap();
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let _ = n.handle_raw_request(&buf[..len], 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let (objs, bytes) = match mem {
                    Some(m) => {
                        let byte_len = m.len();
                        srv.drop_memory(m);
                        (1, byte_len)
                    }
                    None => (0, 0),
                };
                match n.handle_raw_request(&buf[..len], objs, bytes) {
                    DispatchOutcome::Welcome(ev)
                    | DispatchOutcome::Reply {
                        event: ev,
                        close_connection: _,
                    } => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        let surf = session.create_surface(None).unwrap();
        let _view = session.create_app_view(surf, None).unwrap();
        let fb = session.request_feedback(surf, 1, None).unwrap();

        // Client destroys surface before server's `PresentationDiscarded` arrives.
        session.destroy_surface(surf).unwrap();

        let mut enc = [0_u8; MAX_FRAME_V2];
        let n = encode_event(
            fb,
            &Event::PresentationDiscarded {
                commit_seq: 1,
                trace: 99,
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..n]).unwrap();
        // A second late event after one-shot retirement is silently dropped via retired set.
        server.post(&enc[..n]).unwrap();

        assert_eq!(session.drain_events().unwrap(), 1);
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::PresentationDiscarded {
                feedback: fb,
                commit_seq: 1,
                trace: 99,
            })
        );
        assert_eq!(session.pop_event(), None);
    }

    #[test]
    fn late_frame_credit_after_destroy_frame_credit_is_dropped_without_unknown_object() {
        let cfg = ServerConfig::v0_v2(Epoch::new(1));
        let negotiator = Arc::new(Mutex::new(SessionNegotiator::new(
            cfg,
            SessionRole::APPLICATION,
        )));
        let neg_cb = Arc::clone(&negotiator);
        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        transport.set_step_hook(move |srv| {
            let mut n = neg_cb.lock().unwrap();
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let _ = n.handle_raw_request(&buf[..len], 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let (objs, bytes) = match mem {
                    Some(m) => {
                        let byte_len = m.len();
                        srv.drop_memory(m);
                        (1, byte_len)
                    }
                    None => (0, 0),
                };
                match n.handle_raw_request(&buf[..len], objs, bytes) {
                    DispatchOutcome::Welcome(ev)
                    | DispatchOutcome::Reply {
                        event: ev,
                        close_connection: _,
                    } => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        let surf = session.create_surface(None).unwrap();
        let _view = session.create_app_view(surf, None).unwrap();
        let credit = session.request_frame(surf, None).unwrap();
        session.destroy_frame_credit(credit).unwrap();

        let mut enc = [0_u8; MAX_FRAME_V2];
        let n = encode_event(
            credit,
            &Event::FrameCredit {
                target_time: 16_666_667,
                interval_ns: 16_666_667,
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..n]).unwrap();

        // Late FrameCredit for destroyed object is dropped cleanly (no UnknownObject error).
        assert_eq!(session.drain_events().unwrap(), 0);
        assert_eq!(session.pop_event(), None);
    }

    #[test]
    fn v2_popup_dialog_ack_configure_and_shell_v2_roundtrip() {
        use std::sync::atomic::{AtomicU64, Ordering};

        use kosmo_proto::decode_request;

        let clock = Arc::new(AtomicU64::new(0));
        let (mut transport, mut server) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)));
        let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
        cfg.output_width = 160;
        cfg.output_height = 120;
        let mut neg = SessionNegotiator::new(
            cfg,
            SessionRole {
                application: true,
                shell: true,
            },
        );
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                let _ = neg.handle_request(dec.object, dec.request, 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match neg.handle_request(dec.object, dec.request, 0, 0) {
                    DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        let mgr = session.bind_shell_manager(2, None).unwrap();
        let main_s = session.create_surface(None).unwrap();
        let main_v = session.create_app_view_v2(main_s, None).unwrap();
        let dlg_s = session.create_surface(None).unwrap();
        let dlg_v = session
            .create_dialog(dlg_s, Some(main_v), true, None)
            .unwrap();
        let pop_s = session.create_surface(None).unwrap();
        let pop = session
            .create_popup(pop_s, main_s, 4, 4, 10, 10, 40, 30, None)
            .unwrap();
        session
            .reposition_popup(pop, 8, 8, 10, 10, 40, 30, None)
            .unwrap();

        let ov_s = session.create_surface(None).unwrap();
        let ov_ss = session
            .create_shell_surface(mgr, ov_s, ShellSurfaceRole::Overlay, None)
            .unwrap();
        session
            .set_shell_surface_placement_v2(ov_ss, ShellLayer::Overlay, 0, 0, 160, 40, 0, None)
            .unwrap();
        session
            .set_shell_surface_visible(ov_ss, false, None)
            .unwrap();
        session
            .set_shell_surface_layer(ov_ss, ShellLayer::Background, None)
            .unwrap();
        session.focus_view(mgr, 1, None).unwrap();

        let mut enc = [0_u8; MAX_FRAME_V2];
        for (obj, ev) in [
            (
                dlg_v,
                Event::AppViewConfigureV2 {
                    width: 120,
                    height: 72,
                    serial: 7,
                },
            ),
            (
                pop,
                Event::PopupConfigure {
                    x: 8,
                    y: 18,
                    width: 40,
                    height: 30,
                },
            ),
            (pop, Event::PopupDismissed),
            (
                mgr,
                Event::Shell(ShellEvent::ViewReady {
                    view_id: 1,
                    session_id: 2,
                }),
            ),
            (
                mgr,
                Event::Shell(ShellEvent::ViewUnresponsive {
                    view_id: 1,
                    session_id: 2,
                }),
            ),
            (
                mgr,
                Event::Shell(ShellEvent::ViewRecovered {
                    view_id: 1,
                    session_id: 2,
                }),
            ),
            (
                mgr,
                Event::Shell(ShellEvent::AppDialogRequested {
                    view_id: 2,
                    session_id: 2,
                    parent_view_id: 1,
                    modal: true,
                }),
            ),
        ] {
            let n = encode_event(obj, &ev, &mut enc).unwrap();
            server.post(&enc[..n]).unwrap();
        }

        assert_eq!(session.drain_events().unwrap(), 3);
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::Configure {
                view: dlg_v,
                width: 120,
                height: 72,
            })
        );
        assert_eq!(session.take_configure_serial(dlg_v), Some(7));
        session.ack_configure(dlg_v, 7).unwrap();
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::PopupConfigure {
                popup: pop,
                x: 8,
                y: 18,
                width: 40,
                height: 30,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::PopupDismissed { popup: pop })
        );
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::ViewReady {
                view_id: 1,
                session_id: 2,
            })
        );
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::ViewUnresponsive {
                view_id: 1,
                session_id: 2,
            })
        );
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::ViewRecovered {
                view_id: 1,
                session_id: 2,
            })
        );
        assert_eq!(
            session.pop_shell_event(),
            Some(ShellExtensionEvent::AppDialogRequested {
                view_id: 2,
                session_id: 2,
                parent_view_id: 1,
                modal: true,
            })
        );
        session.destroy_popup(pop).unwrap();
        session.destroy_app_view(dlg_v).unwrap();
        session.destroy_shell_surface(ov_ss).unwrap();
    }

    #[test]
    fn output_bind_events_logical_output_rpcs_and_v1_compat() {
        use std::sync::atomic::{AtomicU64, Ordering};

        use kosmo_proto::decode_request;

        // 1. v2 shell session: bind_output, Output events, add/remove logical output, destroy_output.
        let clock = Arc::new(AtomicU64::new(0));
        let (mut transport, mut server) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)));
        let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
        cfg.output_width = 320;
        cfg.output_height = 200;
        let mut neg = SessionNegotiator::new(
            cfg,
            SessionRole {
                application: true,
                shell: true,
            },
        );
        let mut next_assigned_id = 1_u32;
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                let _ = neg.handle_request(dec.object, dec.request, 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let is_add = matches!(
                    dec.request,
                    Request::Shell(ShellRequest::AddLogicalOutput { .. })
                );
                match neg.handle_request(dec.object, dec.request, 0, 0) {
                    DispatchOutcome::Welcome(ev) => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    DispatchOutcome::Reply { mut event, .. } => {
                        if is_add
                            && let Event::Reply {
                                status: ReplyStatus::Ok,
                                detail,
                            } = &mut event
                        {
                            *detail = next_assigned_id;
                            next_assigned_id += 1;
                        }
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &event, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        assert_eq!(session.welcome().has_output(), Some(1));
        let mgr = session.bind_shell_manager(2, None).unwrap();
        let out_obj = session.bind_output(None).unwrap();
        let assigned = session
            .add_logical_output(mgr, 320, 0, 480, 200, OutputTransform::Rotate90, 3, 2, None)
            .unwrap();
        assert_eq!(assigned, 1);
        session.remove_logical_output(mgr, assigned, None).unwrap();

        let mut enc = [0_u8; MAX_FRAME_V2];
        for ev in [
            Event::OutputGeometry {
                output_id: 1,
                x: 320,
                y: 0,
                logical_width: 480,
                logical_height: 200,
                transform: OutputTransform::Rotate90,
                scale_num: 3,
                scale_den: 2,
            },
            Event::OutputModeChanged {
                output_id: 1,
                logical_width: 480,
                logical_height: 200,
                refresh_millihz: 60_000,
            },
            Event::OutputDone { output_id: 1 },
            Event::OutputRemoved { output_id: 1 },
            Event::OutputDone { output_id: 1 },
        ] {
            let n = encode_event(out_obj, &ev, &mut enc).unwrap();
            server.post(&enc[..n]).unwrap();
        }
        assert_eq!(session.drain_events().unwrap(), 5);
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::OutputGeometry {
                output: out_obj,
                output_id: 1,
                x: 320,
                y: 0,
                logical_width: 480,
                logical_height: 200,
                transform: OutputTransform::Rotate90,
                scale_num: 3,
                scale_den: 2,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::OutputModeChanged {
                output: out_obj,
                output_id: 1,
                logical_width: 480,
                logical_height: 200,
                refresh_millihz: 60_000,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::OutputDone {
                output: out_obj,
                output_id: 1,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::OutputRemoved {
                output: out_obj,
                output_id: 1,
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::OutputDone {
                output: out_obj,
                output_id: 1,
            })
        );
        session.destroy_output(out_obj).unwrap();
        assert_eq!(
            session.destroy_output(out_obj),
            Err(ClientError::InvalidState)
        );

        // 2. v1 peer compat: bind_output and v1 ShellManager add/remove return UnsupportedInterface.
        let v1_clock = Arc::new(AtomicU64::new(0));
        let (mut v1_transport, _v1_srv) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(v1_clock.load(Ordering::Relaxed))
        });
        let mut v1_neg = SessionNegotiator::new(
            ServerConfig::v0_default(Epoch::new(1)),
            SessionRole {
                application: true,
                shell: true,
            },
        );
        v1_transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let dec = decode_request(&buf[..len], v1_neg.object_table()).unwrap();
                let _ = v1_neg.handle_request(dec.object, dec.request, 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let dec = decode_request(&buf[..len], v1_neg.object_table()).unwrap();
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                match v1_neg.handle_request(dec.object, dec.request, 0, 0) {
                    DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected v1 outcome: {other:?}"),
                }
            }
        });
        let mut v1_sess = ClientSession::connect(v1_transport, 2, None).unwrap();
        assert_eq!(v1_sess.welcome().has_output(), None);
        assert_eq!(
            v1_sess.bind_output(None),
            Err(ClientError::UnsupportedInterface)
        );
        let v1_mgr = v1_sess.bind_shell_manager(1, None).unwrap();
        assert_eq!(
            v1_sess.add_logical_output(
                v1_mgr,
                320,
                0,
                320,
                200,
                OutputTransform::Normal,
                1,
                1,
                None
            ),
            Err(ClientError::UnsupportedInterface)
        );
        assert_eq!(
            v1_sess.remove_logical_output(v1_mgr, 1, None),
            Err(ClientError::UnsupportedInterface)
        );
    }

    #[test]
    fn logical_output_rpcs_propagate_rejections_and_validate_handles() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Mutex};

        use kosmo_proto::{CallError, decode_request};

        let clock = Arc::new(AtomicU64::new(0));
        let (mut transport, _server) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)));
        let mut cfg = ServerConfig::v0_v2(Epoch::new(1));
        cfg.output_width = 320;
        cfg.output_height = 200;
        let mut neg = SessionNegotiator::new(
            cfg,
            SessionRole {
                application: true,
                shell: true,
            },
        );
        let next_reply: Arc<Mutex<Option<(ReplyStatus, u32)>>> = Arc::new(Mutex::new(None));
        let reply_ctl = Arc::clone(&next_reply);
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                let _ = neg.handle_request(dec.object, dec.request, 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                let dec = decode_request(&buf[..len], neg.object_table()).unwrap();
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let is_output_rpc = matches!(
                    dec.request,
                    Request::Shell(
                        ShellRequest::AddLogicalOutput { .. }
                            | ShellRequest::RemoveLogicalOutput { .. }
                    )
                );
                if is_output_rpc && let Some((status, detail)) = reply_ctl.lock().unwrap().take() {
                    let ev = Event::Reply { status, detail };
                    let mut rep = [0_u8; MAX_FRAME_V2];
                    let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                    srv.reply(&rep[..rlen]).unwrap();
                    continue;
                }
                match neg.handle_request(dec.object, dec.request, 0, 0) {
                    DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } => {
                        let mut rep = [0_u8; MAX_FRAME_V2];
                        let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                        srv.reply(&rep[..rlen]).unwrap();
                    }
                    other => panic!("unexpected call outcome: {other:?}"),
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        let mgr = session.bind_shell_manager(2, None).unwrap();
        let out_obj = session.bind_output(None).unwrap();

        // Non-ShellManager handles return InvalidState before sending a request.
        for bad_handle in [out_obj, ObjectId::SESSION] {
            assert_eq!(
                session.add_logical_output(
                    bad_handle,
                    320,
                    0,
                    320,
                    200,
                    OutputTransform::Normal,
                    1,
                    1,
                    None
                ),
                Err(ClientError::InvalidState)
            );
            assert_eq!(
                session.remove_logical_output(bad_handle, 1, None),
                Err(ClientError::InvalidState)
            );
        }

        // Non-Output handles return InvalidState on destroy_output.
        assert_eq!(session.destroy_output(mgr), Err(ClientError::InvalidState));
        assert_eq!(
            session.destroy_output(ObjectId::SESSION),
            Err(ClientError::InvalidState)
        );

        // AddLogicalOutput propagates QuotaExceeded(detail=14), InvalidArgument, PermissionDenied.
        for (status, detail) in [
            (ReplyStatus::Error(CallError::QuotaExceeded), 14),
            (ReplyStatus::Error(CallError::InvalidArgument), 0),
            (ReplyStatus::Error(CallError::PermissionDenied), 0),
        ] {
            *next_reply.lock().unwrap() = Some((status, detail));
            assert_eq!(
                session.add_logical_output(
                    mgr,
                    320,
                    0,
                    320,
                    200,
                    OutputTransform::Normal,
                    1,
                    1,
                    None
                ),
                Err(ClientError::CallRejected { status, detail })
            );
        }

        // RemoveLogicalOutput propagates InvalidArgument and PermissionDenied.
        for (status, detail) in [
            (ReplyStatus::Error(CallError::InvalidArgument), 0),
            (ReplyStatus::Error(CallError::PermissionDenied), 0),
        ] {
            *next_reply.lock().unwrap() = Some((status, detail));
            assert_eq!(
                session.remove_logical_output(mgr, 1, None),
                Err(ClientError::CallRejected { status, detail })
            );
        }

        // Valid Output handle destroys once, then rejects double-destroy via live outputs set.
        session.destroy_output(out_obj).unwrap();
        assert_eq!(
            session.destroy_output(out_obj),
            Err(ClientError::InvalidState)
        );
    }

    #[test]
    fn clipboard_bind_singleton_v1_unsupported_and_destroy_retirement() {
        use kosmo_proto::{ClipboardTypeList, ClipboardTypeTag};

        // Session v1 server does not advertise Clipboard -> UnsupportedInterface without closing.
        let (mut v1_transport, _v1_srv) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        let mut v1_neg = SessionNegotiator::new(
            ServerConfig::v0_default(Epoch::new(1)),
            SessionRole::APPLICATION,
        );
        v1_transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                if let DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } =
                    v1_neg.handle_raw_request(&buf[..len], 0, 0)
                {
                    let mut rep = [0_u8; MAX_FRAME_V2];
                    let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                    srv.reply(&rep[..rlen]).unwrap();
                }
            }
        });
        let mut v1_session = ClientSession::connect(v1_transport, 2, None).unwrap();
        assert_eq!(v1_session.welcome().session_version, 1);
        assert_eq!(v1_session.welcome().has_clipboard(), None);
        assert_eq!(
            v1_session.bind_clipboard(None),
            Err(ClientError::UnsupportedInterface)
        );
        assert!(!v1_session.is_closed());
        assert_eq!(v1_session.clipboard(), None);

        // Session v2 server advertises Clipboard v1; singleton bind, offer, destroy, late events, rebind.
        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        let mut neg =
            SessionNegotiator::new(ServerConfig::v0_v2(Epoch::new(1)), SessionRole::APPLICATION);
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let _ = neg.handle_raw_request(&buf[..len], 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                if let DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } =
                    neg.handle_raw_request(&buf[..len], 0, 0)
                {
                    let mut rep = [0_u8; MAX_FRAME_V2];
                    let rlen = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                    srv.reply(&rep[..rlen]).unwrap();
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        assert_eq!(session.welcome().has_clipboard(), Some(1));
        assert_eq!(session.clipboard(), None);
        assert_eq!(session.clipboard_offer(), None);

        let clip = session.bind_clipboard(None).unwrap();
        assert_eq!(session.clipboard(), Some(clip));
        assert_eq!(session.bind_clipboard(None), Err(ClientError::InvalidState));
        assert!(!session.is_closed());

        let mut offer_types = ClipboardTypeList::new();
        offer_types
            .push(ClipboardTypeTag::from_str_checked("text/plain").unwrap())
            .unwrap();
        let mut enc = [0_u8; MAX_FRAME_V2];
        let offer_len = encode_event(
            clip,
            &Event::ClipboardOfferAvailable {
                version: 1,
                types: offer_types,
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..offer_len]).unwrap();
        assert_eq!(session.drain_events().unwrap(), 1);
        assert_eq!(
            session.clipboard_offer(),
            Some(&ClipboardOffer {
                version: 1,
                types: vec!["text/plain".to_owned()],
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::ClipboardOfferAvailable {
                clipboard: clip,
                version: 1,
                types: vec!["text/plain".to_owned()],
            })
        );

        session.destroy_clipboard(clip).unwrap();
        assert_eq!(session.clipboard(), None);
        assert_eq!(session.clipboard_offer(), None);
        assert_eq!(
            session.destroy_clipboard(clip),
            Err(ClientError::InvalidState)
        );

        // Late offer & snapshot events targeting retired handle are dropped cleanly.
        server.post(&enc[..offer_len]).unwrap();
        let snap_len = encode_event(
            clip,
            &Event::ClipboardSnapshotData {
                version: 1,
                type_tag: ClipboardTypeTag::from_str_checked("text/plain").unwrap(),
                payload: ClipboardPayload::from_slice(b"stale").unwrap(),
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..snap_len]).unwrap();
        assert_eq!(session.drain_events().unwrap(), 0);
        assert_eq!(session.pop_event(), None);

        // Rebind succeeds cleanly after retirement.
        let clip2 = session.bind_clipboard(None).unwrap();
        assert!(clip2.get() > clip.get());
        assert_eq!(session.clipboard(), Some(clip2));
    }

    #[test]
    fn clipboard_max_bounds_roundtrip_and_unmatched_rejections() {
        use kosmo_proto::{
            CallError, ClipboardPayload, ClipboardTypeList, MAX_CLIPBOARD_BYTES,
            MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, decode_request,
        };

        struct StubClipboard {
            version: u64,
            types: ClipboardTypeList,
            payload: ClipboardPayload,
            has_snapshot: bool,
        }

        let state = Arc::new(Mutex::new(StubClipboard {
            version: 0,
            types: ClipboardTypeList::new(),
            payload: ClipboardPayload::EMPTY,
            has_snapshot: false,
        }));
        let state_cb = Arc::clone(&state);

        let (mut transport, mut server) = ChannelTransport::new_pair(|| MonoTime::ZERO);
        let mut neg =
            SessionNegotiator::new(ServerConfig::v0_v2(Epoch::new(1)), SessionRole::APPLICATION);
        transport.set_step_hook(move |srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            while let Some(len) = srv.take_queued(&mut buf) {
                let _ = neg.handle_raw_request(&buf[..len], 0, 0);
            }
            while let Some((len, mem)) = srv.take_call(&mut buf) {
                if let Some(m) = mem {
                    srv.drop_memory(m);
                }
                let decoded = decode_request(&buf[..len], neg.object_table()).unwrap();
                let mut enc = [0_u8; MAX_FRAME_V2];
                match decoded.request {
                    Request::ClipboardSetSnapshot {
                        input_serial,
                        types,
                        payload,
                        ..
                    } => {
                        let _ = neg.handle_request(decoded.object, decoded.request, 0, 0);
                        let reply = if input_serial == 999 {
                            Event::Reply {
                                status: ReplyStatus::Error(CallError::PermissionDenied),
                                detail: 0,
                            }
                        } else if input_serial == 888 {
                            Event::Reply {
                                status: ReplyStatus::Error(CallError::QuotaExceeded),
                                detail: 0,
                            }
                        } else {
                            let mut st = state_cb.lock().unwrap();
                            st.version = st.version.saturating_add(1);
                            st.types = types;
                            st.payload = payload;
                            st.has_snapshot = true;
                            let offer = Event::ClipboardOfferAvailable {
                                version: st.version,
                                types: st.types,
                            };
                            let n = encode_event(decoded.object, &offer, &mut enc).unwrap();
                            srv.post(&enc[..n]).unwrap();
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            }
                        };
                        let rlen = encode_event(ObjectId::SESSION, &reply, &mut enc).unwrap();
                        srv.reply(&enc[..rlen]).unwrap();
                    }
                    Request::ClipboardReadSnapshot {
                        input_serial,
                        expected_version,
                        wanted_type,
                        ..
                    } => {
                        let _ = neg.handle_request(decoded.object, decoded.request, 0, 0);
                        let reply = if input_serial == 999 {
                            Event::Reply {
                                status: ReplyStatus::Error(CallError::PermissionDenied),
                                detail: 0,
                            }
                        } else {
                            let st = state_cb.lock().unwrap();
                            let version_ok =
                                expected_version == 0 || expected_version == st.version;
                            if st.has_snapshot
                                && version_ok
                                && st.types.as_slice().contains(&wanted_type)
                            {
                                let data_ev = Event::ClipboardSnapshotData {
                                    version: st.version,
                                    type_tag: wanted_type,
                                    payload: st.payload,
                                };
                                let n = encode_event(decoded.object, &data_ev, &mut enc).unwrap();
                                srv.post(&enc[..n]).unwrap();
                            }
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                detail: 0,
                            }
                        };
                        let rlen = encode_event(ObjectId::SESSION, &reply, &mut enc).unwrap();
                        srv.reply(&enc[..rlen]).unwrap();
                    }
                    Request::ClipboardClear { .. } => {
                        let _ = neg.handle_request(decoded.object, decoded.request, 0, 0);
                        let mut st = state_cb.lock().unwrap();
                        st.types = ClipboardTypeList::new();
                        st.payload = ClipboardPayload::EMPTY;
                        st.has_snapshot = false;
                        let offer = Event::ClipboardOfferAvailable {
                            version: st.version,
                            types: ClipboardTypeList::new(),
                        };
                        let n = encode_event(decoded.object, &offer, &mut enc).unwrap();
                        srv.post(&enc[..n]).unwrap();
                        let reply = Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        };
                        let rlen = encode_event(ObjectId::SESSION, &reply, &mut enc).unwrap();
                        srv.reply(&enc[..rlen]).unwrap();
                    }
                    other => match neg.handle_request(decoded.object, other, 0, 0) {
                        DispatchOutcome::Welcome(ev) | DispatchOutcome::Reply { event: ev, .. } => {
                            let rlen = encode_event(ObjectId::SESSION, &ev, &mut enc).unwrap();
                            srv.reply(&enc[..rlen]).unwrap();
                        }
                        unexpected => panic!("unexpected call outcome: {unexpected:?}"),
                    },
                }
            }
        });

        let mut session = ClientSession::connect(transport, 2, None).unwrap();
        let seat = session.bind_global(InterfaceId::Seat, 2, None).unwrap();
        let kbd = session.get_keyboard(seat, None).unwrap();
        let surf = session.create_surface(None).unwrap();
        let clip = session.bind_clipboard(None).unwrap();

        // Local bounds checks fail cleanly before transport without closing session.
        assert_eq!(
            session.clipboard_set_snapshot::<&str>(clip, surf, 1, &[], b"x", None),
            Err(ClientError::Encode(EncodeError::InvalidField(
                ViolationReason::OutOfRange,
            )))
        );
        let too_many_types: Vec<String> = (0..=MAX_CLIPBOARD_TYPES)
            .map(|i| format!("text/t{i}"))
            .collect();
        assert_eq!(
            session.clipboard_set_snapshot(clip, surf, 1, &too_many_types, b"x", None),
            Err(ClientError::Encode(EncodeError::TooLong))
        );
        let long_tag = "a".repeat(MAX_CLIPBOARD_TYPE_LEN + 1);
        assert_eq!(
            session.clipboard_set_snapshot(clip, surf, 1, &[long_tag.as_str()], b"x", None),
            Err(ClientError::Encode(EncodeError::TooLong))
        );
        let over_payload = vec![0x5a_u8; MAX_CLIPBOARD_BYTES + 1];
        assert_eq!(
            session.clipboard_set_snapshot(clip, surf, 1, &["text/plain"], &over_payload, None),
            Err(ClientError::Encode(EncodeError::TooLong))
        );
        assert_eq!(
            session.clipboard_read_snapshot(clip, surf, 1, 0, "", None),
            Err(ClientError::Encode(EncodeError::InvalidField(
                ViolationReason::OutOfRange,
            )))
        );
        assert!(!session.is_closed());

        // Reading when clipboard is empty returns Ok(None).
        assert_eq!(
            session
                .clipboard_read_snapshot(clip, surf, 1, 0, "text/plain", None)
                .unwrap(),
            None
        );

        // Exact max-bounds round-trip: 8 tags of 64 bytes + 4096-byte payload.
        let max_tags: Vec<String> = (0..MAX_CLIPBOARD_TYPES)
            .map(|i| {
                let prefix = format!("application/x-kosmo-tag-{i}-");
                format!(
                    "{prefix}{}",
                    "z".repeat(MAX_CLIPBOARD_TYPE_LEN - prefix.len())
                )
            })
            .collect();
        assert!(max_tags.iter().all(|t| t.len() == MAX_CLIPBOARD_TYPE_LEN));
        let max_payload: Vec<u8> = (0..MAX_CLIPBOARD_BYTES)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();

        session
            .clipboard_set_snapshot(clip, surf, 1, &max_tags, &max_payload, None)
            .unwrap();
        assert_eq!(session.drain_events().unwrap(), 1);
        assert_eq!(
            session.clipboard_offer(),
            Some(&ClipboardOffer {
                version: 1,
                types: max_tags.clone(),
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::ClipboardOfferAvailable {
                clipboard: clip,
                version: 1,
                types: max_tags.clone(),
            })
        );

        // Interleaved ordinary event before ReadSnapshot is preserved while SnapshotData is consumed.
        let mut enc = [0_u8; MAX_FRAME_V2];
        let enter_len = encode_event(
            kbd,
            &Event::KeyboardEnter {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            },
            &mut enc,
        )
        .unwrap();
        server.post(&enc[..enter_len]).unwrap();

        let wanted = &max_tags[MAX_CLIPBOARD_TYPES - 1];
        let got = session
            .clipboard_read_snapshot(clip, surf, 1, 1, wanted, None)
            .unwrap()
            .expect("matching snapshot payload");
        assert_eq!(got.version, 1);
        assert_eq!(got.type_tag, *wanted);
        assert_eq!(got.payload, max_payload);
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::KeyboardEnter {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            })
        );

        // Unmatched MIME type and version mismatch both return Ok(None).
        assert_eq!(
            session
                .clipboard_read_snapshot(clip, surf, 1, 0, "text/unmatched", None)
                .unwrap(),
            None
        );
        assert_eq!(
            session
                .clipboard_read_snapshot(clip, surf, 1, 99, wanted, None)
                .unwrap(),
            None
        );

        // CallRejected errors propagate without closing session.
        assert_eq!(
            session.clipboard_set_snapshot(clip, surf, 999, &["text/plain"], b"x", None),
            Err(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::PermissionDenied),
                detail: 0,
            })
        );
        assert_eq!(
            session.clipboard_set_snapshot(clip, surf, 888, &["text/plain"], b"x", None),
            Err(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::QuotaExceeded),
                detail: 0,
            })
        );
        assert_eq!(
            session.clipboard_read_snapshot(clip, surf, 999, 0, wanted, None),
            Err(ClientError::CallRejected {
                status: ReplyStatus::Error(CallError::PermissionDenied),
                detail: 0,
            })
        );
        assert!(!session.is_closed());

        // Clear updates offer to empty types without advancing version, and subsequent read returns Ok(None).
        session.clipboard_clear(clip, None).unwrap();
        assert_eq!(session.drain_events().unwrap(), 1);
        assert_eq!(
            session.clipboard_offer(),
            Some(&ClipboardOffer {
                version: 1,
                types: Vec::new(),
            })
        );
        assert_eq!(
            session.pop_event(),
            Some(ClientEvent::ClipboardOfferAvailable {
                clipboard: clip,
                version: 1,
                types: Vec::new(),
            })
        );
        assert_eq!(
            session
                .clipboard_read_snapshot(clip, surf, 1, 0, wanted, None)
                .unwrap(),
            None
        );
    }
}
