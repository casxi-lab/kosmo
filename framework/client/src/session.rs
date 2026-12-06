//! High-level stateful [`ClientSession`] over a [`ClientTransport`].

use std::collections::{BTreeMap, VecDeque};

use kosmo_proto::{
    CLIENT_ID_MAX, CLIENT_ID_MIN, DamageRectList, EncodeError, Event, FormatSet, FrameHeader,
    HEADER_LEN, InterfaceId, InterfaceList, MAX_FRAME, ObjectId, ObjectTable, PROTOCOL_MAJOR,
    ReplyStatus, Request, ViolationReason, decode_event, encode_request,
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
    /// Keyboard input queue overflowed; client should re-query pressed state on next `Enter`.
    KeyboardOverflow,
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
    seat: Option<ObjectId>,
    keyboard: Option<ObjectId>,
    events: VecDeque<ClientEvent>,
    extension_hook: Option<ExtensionEventHook>,
    closed: bool,
}

impl<T: ClientTransport> ClientSession<T> {
    /// Performs the synchronous `Session.Hello` handshake and constructs a connected [`ClientSession`].
    pub fn connect(
        mut transport: T,
        requested_session_version: u32,
        deadline: Option<MonoTime>,
    ) -> Result<Self, ClientError> {
        let initial_table = ObjectTable::with_session(1)?;
        let req = Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: requested_session_version,
        };
        let mut req_buf = [0_u8; MAX_FRAME];
        let req_len = encode_request(ObjectId::SESSION, &req, &mut req_buf)?;
        let mut rep_buf = [0_u8; MAX_FRAME];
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
                    next_id: CLIENT_ID_MIN,
                    queued_sent: 0,
                    commit_seq: 1,
                    buffers: BTreeMap::new(),
                    surfaces: BTreeMap::new(),
                    views: BTreeMap::new(),
                    seat: None,
                    keyboard: None,
                    events: VecDeque::new(),
                    extension_hook: None,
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
        if self.closed {
            return Err(ClientError::Closed);
        }
        let mut req_buf = [0_u8; MAX_FRAME];
        let req_len = encode_request(target, req, &mut req_buf)?;
        let mut rep_buf = [0_u8; MAX_FRAME];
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
                ..
            } => Ok(()),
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
        let mut req_buf = [0_u8; MAX_FRAME];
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
        }
        Ok(new_id)
    }

    /// Acquires the `Keyboard` child object for `seat`.
    pub fn get_keyboard(
        &mut self,
        seat: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
        let new_id = self.alloc_id()?;
        let seat_ver = self
            .table
            .get(seat)
            .map(|entry| entry.1)
            .ok_or(ClientError::InvalidState)?;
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

    /// Creates a `Surface` object on the server.
    pub fn create_surface(&mut self, deadline: Option<MonoTime>) -> Result<ObjectId, ClientError> {
        let new_id = self.alloc_id()?;
        let req = Request::CreateSurface {
            queued_before: self.queued_sent,
            new_id,
            version: 1,
        };
        self.call_expect_ok(ObjectId::SESSION, &req, None, deadline)?;
        self.table.insert_client(new_id, InterfaceId::Surface, 1)?;
        self.surfaces.insert(new_id, true);
        Ok(new_id)
    }

    /// Creates an `AppView` role object bound to `surface`.
    pub fn create_app_view(
        &mut self,
        surface: ObjectId,
        deadline: Option<MonoTime>,
    ) -> Result<ObjectId, ClientError> {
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

    /// Queues an atomic `Surface.Commit` referencing `buffer` and `damage`, returning the commit sequence number.
    pub fn commit(
        &mut self,
        surface: ObjectId,
        buffer: ObjectId,
        damage: DamageRectList,
    ) -> Result<u64, ClientError> {
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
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
        let seq = self.commit_seq;
        let req = Request::SurfaceCommit {
            seq,
            buffer,
            damage,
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
        self.buffers.remove(&buffer);
        Ok(())
    }

    /// Queues `AppView.Destroy`.
    pub fn destroy_app_view(&mut self, view: ObjectId) -> Result<(), ClientError> {
        if !self.views.contains_key(&view) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(view, &Request::AppViewDestroy)?;
        let _ = self.table.remove(view);
        self.views.remove(&view);
        Ok(())
    }

    /// Queues `Surface.Destroy`.
    pub fn destroy_surface(&mut self, surface: ObjectId) -> Result<(), ClientError> {
        if !self.surfaces.contains_key(&surface) {
            return Err(ClientError::InvalidState);
        }
        self.send_queued(surface, &Request::SurfaceDestroy)?;
        let _ = self.table.remove(surface);
        self.surfaces.remove(&surface);
        Ok(())
    }

    /// Queues `Keyboard.Destroy`.
    pub fn destroy_keyboard(&mut self, keyboard: ObjectId) -> Result<(), ClientError> {
        self.send_queued(keyboard, &Request::KeyboardDestroy)?;
        let _ = self.table.remove(keyboard);
        if self.keyboard == Some(keyboard) {
            self.keyboard = None;
        }
        Ok(())
    }

    /// Queues `Seat.Destroy`.
    pub fn destroy_seat(&mut self, seat: ObjectId) -> Result<(), ClientError> {
        self.send_queued(seat, &Request::SeatDestroy)?;
        let _ = self.table.remove(seat);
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
        let mut frame = [0_u8; MAX_FRAME];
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
            match decode_event(wire, &self.table) {
                Ok(decoded) => {
                    if let Some(ev) = self.handle_core_event(decoded.object, decoded.event)? {
                        self.events.push_back(ev);
                        added = added.saturating_add(1);
                    }
                }
                Err(ViolationReason::UnknownOperation) => {
                    self.forward_extension_event(wire)?;
                }
                Err(reason) => return Err(ClientError::Decode(reason)),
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
            Event::KeyboardOverflow => Ok(Some(ClientEvent::KeyboardOverflow)),
            Event::Welcome { .. } | Event::Reply { .. } => Ok(None),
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
}
