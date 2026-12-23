//! Production [`ClientTransport`] implementation over Unix domain sockets and OS shared memory.

use core::ffi::c_int;
use std::collections::VecDeque;
use std::io::{ErrorKind, Result as IoResult};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use kosmo_proto::{C_R, MAX_FRAME_V2};
use kosmo_types::{MAX_BUFFER_BYTES, MonoTime};

use crate::host_sys::{
    POLL_ERR, POLL_HUP, POLL_IN, SharedMemoryMapping, configure_socket, poll_fd, recv_nonblocking,
    send_frame_msg,
};
use crate::transport::{ClientTransport, TransportError, WaitEnd};

const TRANSPORT_HEADER_LEN: usize = 12;

const KIND_CALL: u8 = 1;
const KIND_QUEUED: u8 = 2;
const KIND_CLIENT_ACK: u8 = 3;
const KIND_REPLY: u8 = 4;
const KIND_EVENT: u8 = 5;
const KIND_SERVER_ACK: u8 = 6;
const KIND_CANCEL: u8 = 7;

const FLAG_HAS_FD: u8 = 1;
const DEFAULT_BLOCKING_SEND_TIMEOUT_MS: c_int = 5_000;

/// Blocks the calling host thread for `delay_ns` nanoseconds using
/// `Condvar::wait_timeout_while` so spurious wakeups cannot truncate the
/// backoff interval.
///
/// Confined to `kosmo-client`'s host transport module as the single shared
/// host-side reconnect backoff helper used by `DisplayBackend::connect` and
/// `kosmo calc --display`, keeping core libraries free of direct host waits
/// while tests inject deterministic virtual-clock callbacks.
pub fn host_backoff_wait(delay_ns: u64) {
    if delay_ns == 0 {
        return;
    }
    let gate = (Mutex::new(()), Condvar::new());
    let guard = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = gate
        .1
        .wait_timeout_while(guard, Duration::from_nanos(delay_ns), |_| true);
}

static NEXT_HOST_TRANSPORT_ID: AtomicU64 = AtomicU64::new(1);

/// OS shared memory handle owned by a [`HostClientTransport`].
#[derive(Debug)]
pub struct HostClientMemory {
    transport_id: u64,
    mapping: SharedMemoryMapping,
}

impl HostClientMemory {
    /// Byte length of the underlying shared memory mapping.
    pub const fn len(&self) -> usize {
        self.mapping.len()
    }

    /// Whether the memory object has zero length.
    pub const fn is_empty(&self) -> bool {
        self.mapping.len() == 0
    }
}

type ClockFn = Box<dyn FnMut() -> MonoTime + Send>;
type CancelFn = Box<dyn FnMut(u32) + Send>;
type StepFn = Box<dyn FnMut() + Send>;

/// Unix-socket + `SCM_RIGHTS` + shared-memory [`ClientTransport`], the client end
/// of the host transport.
pub struct HostClientTransport {
    id: u64,
    stream: UnixStream,
    clock: ClockFn,
    cancel_handler: Option<CancelFn>,
    step_hook: Option<StepFn>,
    read_buf: Vec<u8>,
    pending_reply: Option<Vec<u8>>,
    inbound_events: VecDeque<Vec<u8>>,
    requests_sent: u64,
    requests_taken: u64,
    events_taken: u64,
    last_acked_events_taken: u64,
    messages_sent: u64,
    peer_eof: bool,
    closed: bool,
    cancel_received: bool,
}

impl HostClientTransport {
    /// Connects to a server Unix domain socket at `socket_path`.
    pub fn connect(
        socket_path: &str,
        clock: impl FnMut() -> MonoTime + Send + 'static,
    ) -> IoResult<Self> {
        let stream = UnixStream::connect(socket_path)?;
        Self::from_stream(stream, clock)
    }

    /// Wraps an already-connected `UnixStream` (for example from `UnixStream::pair()` in tests).
    pub fn from_stream(
        stream: UnixStream,
        clock: impl FnMut() -> MonoTime + Send + 'static,
    ) -> IoResult<Self> {
        configure_socket(&stream)?;
        Ok(Self {
            id: NEXT_HOST_TRANSPORT_ID.fetch_add(1, Ordering::Relaxed),
            stream,
            clock: Box::new(clock),
            cancel_handler: None,
            step_hook: None,
            read_buf: Vec::new(),
            pending_reply: None,
            inbound_events: VecDeque::new(),
            requests_sent: 0,
            requests_taken: 0,
            events_taken: 0,
            last_acked_events_taken: 0,
            messages_sent: 0,
            peer_eof: false,
            closed: false,
            cancel_received: false,
        })
    }

    /// Registers a callback invoked synchronously whenever the server sends a `Cancel` frame.
    pub fn set_cancel_handler(&mut self, handler: impl FnMut(u32) + Send + 'static) {
        self.cancel_handler = Some(Box::new(handler));
    }

    /// Registers a single-process test step hook invoked after writing a `Call` or during `wait`.
    pub fn set_step_hook(&mut self, hook: impl FnMut() + Send + 'static) {
        self.step_hook = Some(Box::new(hook));
    }

    /// Cumulative client transport messages (`Call | Queued | Ack`) sent on this connection.
    ///
    /// Useful for coordinating deterministic `kosmo-server-headless` step-mode counts.
    pub const fn messages_sent(&self) -> u64 {
        self.messages_sent
    }

    /// Latest `requests_taken` cursor reported by the server.
    pub const fn requests_taken(&self) -> u64 {
        self.requests_taken
    }

    /// Cumulative number of events taken via [`ClientTransport::take_event`].
    pub const fn events_taken(&self) -> u64 {
        self.events_taken
    }

    fn run_step_hook(&mut self) {
        if let Some(mut hook) = self.step_hook.take() {
            hook();
            if self.step_hook.is_none() {
                self.step_hook = Some(hook);
            }
        }
    }

    fn encode_header(kind: u8, flags: u8, payload_len: usize, count: u64) -> [u8; 12] {
        let mut hdr = [0_u8; 12];
        hdr[0] = kind;
        hdr[1] = flags;
        let len_u16 = u16::try_from(payload_len).unwrap_or(u16::MAX);
        hdr[2..4].copy_from_slice(&len_u16.to_le_bytes());
        hdr[4..12].copy_from_slice(&count.to_le_bytes());
        hdr
    }

    fn try_send_client_ack_if_needed(&mut self) -> Result<(), TransportError> {
        if self.events_taken <= self.last_acked_events_taken || self.peer_eof {
            return Ok(());
        }
        let hdr = Self::encode_header(KIND_CLIENT_ACK, 0, 0, self.events_taken);
        match send_frame_msg(self.stream.as_fd(), &hdr, &[], None, None) {
            Ok(()) => {
                self.last_acked_events_taken = self.events_taken;
                self.messages_sent = self.messages_sent.saturating_add(1);
                Ok(())
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => Ok(()),
            Err(_) => {
                self.peer_eof = true;
                if self.inbound_events.is_empty() {
                    self.closed = true;
                    Err(TransportError::Closed)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn drain_inbound_nonblocking(&mut self) {
        if self.peer_eof {
            return;
        }
        let mut buf = [0_u8; MAX_FRAME_V2];
        loop {
            match recv_nonblocking(self.stream.as_fd(), &mut buf) {
                Ok(Some(0)) => {
                    self.peer_eof = true;
                    break;
                }
                Ok(Some(n)) => {
                    if let Some(chunk) = buf.get(..n) {
                        self.read_buf.extend_from_slice(chunk);
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    self.peer_eof = true;
                    break;
                }
            }
        }
        self.parse_buffered_frames();
    }

    fn parse_buffered_frames(&mut self) {
        while self.read_buf.len() >= TRANSPORT_HEADER_LEN {
            let Some(hdr) = self.read_buf.get(..TRANSPORT_HEADER_LEN) else {
                break;
            };
            let kind = hdr[0];
            let flags = hdr[1];
            let payload_len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
            let count = u64::from_le_bytes([
                hdr[4], hdr[5], hdr[6], hdr[7], hdr[8], hdr[9], hdr[10], hdr[11],
            ]);

            let valid_kind = matches!(
                kind,
                KIND_REPLY | KIND_EVENT | KIND_SERVER_ACK | KIND_CANCEL
            );
            let valid_flags = flags == 0;
            let valid_len = match kind {
                KIND_SERVER_ACK => payload_len == 0,
                KIND_CANCEL => payload_len == 4,
                KIND_REPLY | KIND_EVENT => payload_len <= MAX_FRAME_V2,
                _ => false,
            };
            if !valid_kind || !valid_flags || !valid_len {
                self.closed = true;
                self.peer_eof = true;
                self.read_buf.clear();
                break;
            }

            let total_len = TRANSPORT_HEADER_LEN + payload_len;
            if self.read_buf.len() < total_len {
                break;
            }

            let payload = self.read_buf[TRANSPORT_HEADER_LEN..total_len].to_vec();
            self.read_buf.drain(..total_len);
            self.requests_taken = self.requests_taken.max(count);

            match kind {
                KIND_REPLY => {
                    if self.pending_reply.is_some() {
                        self.closed = true;
                        self.peer_eof = true;
                        self.read_buf.clear();
                        break;
                    }
                    self.pending_reply = Some(payload);
                }
                KIND_EVENT => {
                    self.inbound_events.push_back(payload);
                }
                KIND_SERVER_ACK => {}
                KIND_CANCEL => {
                    self.cancel_received = true;
                    let scope =
                        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    if let Some(mut handler) = self.cancel_handler.take() {
                        handler(scope);
                        if self.cancel_handler.is_none() {
                            self.cancel_handler = Some(handler);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn timeout_ms_until(&mut self, deadline: Option<MonoTime>) -> Option<c_int> {
        let Some(dl) = deadline else {
            return Some(-1);
        };
        let now = (self.clock)();
        if now >= dl {
            return None;
        }
        let rem_ns = dl.as_nanos().saturating_sub(now.as_nanos());
        let rem_ms = rem_ns.saturating_add(999_999) / 1_000_000;
        let clamped = rem_ms.clamp(1, u64::try_from(c_int::MAX).unwrap_or(1));
        Some(c_int::try_from(clamped).unwrap_or(1))
    }
}

impl ClientTransport for HostClientTransport {
    type Memory = HostClientMemory;

    fn call(
        &mut self,
        frame: &[u8],
        mem: Option<&Self::Memory>,
        reply: &mut [u8],
        deadline: Option<MonoTime>,
    ) -> Result<usize, TransportError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-client::call");
        if self.closed {
            return Err(TransportError::Closed);
        }
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let attach_fd = match mem {
            Some(m) => {
                if m.transport_id != self.id || m.mapping.len() == 0 {
                    return Err(TransportError::InvalidMemory);
                }
                Some(m.mapping.as_fd())
            }
            None => None,
        };
        let send_wait_ms = match deadline {
            Some(dl) => match self.timeout_ms_until(Some(dl)) {
                Some(ms) => ms,
                None => {
                    self.closed = true;
                    return Err(TransportError::Timeout);
                }
            },
            None => DEFAULT_BLOCKING_SEND_TIMEOUT_MS,
        };

        let flags = if attach_fd.is_some() { FLAG_HAS_FD } else { 0 };
        let hdr = Self::encode_header(KIND_CALL, flags, frame.len(), self.events_taken);
        if let Err(err) = send_frame_msg(
            self.stream.as_fd(),
            &hdr,
            frame,
            attach_fd,
            Some(send_wait_ms),
        ) {
            self.closed = true;
            return Err(if err.kind() == ErrorKind::TimedOut {
                TransportError::Timeout
            } else {
                TransportError::Closed
            });
        }
        self.last_acked_events_taken = self.events_taken;
        self.requests_sent = self.requests_sent.saturating_add(1);
        self.messages_sent = self.messages_sent.saturating_add(1);

        if self.step_hook.is_some() {
            self.run_step_hook();
        }

        loop {
            self.drain_inbound_nonblocking();
            if let Some(rep) = self.pending_reply.take() {
                if rep.len() > reply.len() {
                    return Err(TransportError::TooLarge);
                }
                if let Some(dst) = reply.get_mut(..rep.len()) {
                    dst.copy_from_slice(&rep);
                }
                return Ok(rep.len());
            }
            if self.peer_eof {
                self.closed = true;
                return Err(TransportError::Closed);
            }
            if self.step_hook.is_some() {
                self.closed = true;
                if deadline.is_some() {
                    return Err(TransportError::Timeout);
                }
                return Err(TransportError::Closed);
            }

            let Some(timeout_ms) = self.timeout_ms_until(deadline) else {
                self.closed = true;
                return Err(TransportError::Timeout);
            };
            match poll_fd(self.stream.as_fd(), POLL_IN, timeout_ms) {
                Ok(0) => {
                    self.closed = true;
                    return Err(TransportError::Timeout);
                }
                Ok(revents) => {
                    if (revents & (POLL_ERR | POLL_HUP)) != 0 && (revents & POLL_IN) == 0 {
                        self.drain_inbound_nonblocking();
                        if let Some(rep) = self.pending_reply.take() {
                            if rep.len() > reply.len() {
                                return Err(TransportError::TooLarge);
                            }
                            if let Some(dst) = reply.get_mut(..rep.len()) {
                                dst.copy_from_slice(&rep);
                            }
                            return Ok(rep.len());
                        }
                        self.closed = true;
                        return Err(TransportError::Closed);
                    }
                }
                Err(_) => {
                    self.closed = true;
                    return Err(TransportError::Closed);
                }
            }
        }
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        self.drain_inbound_nonblocking();
        if self.peer_eof {
            self.closed = true;
            return Err(TransportError::Closed);
        }
        let in_flight = self.requests_sent.saturating_sub(self.requests_taken);
        if in_flight >= u64::try_from(C_R).unwrap_or(64) {
            return Err(TransportError::QueueFull);
        }

        let hdr = Self::encode_header(KIND_QUEUED, 0, frame.len(), self.events_taken);
        if let Err(err) = send_frame_msg(self.stream.as_fd(), &hdr, frame, None, None) {
            if err.kind() == ErrorKind::WouldBlock {
                return Err(TransportError::QueueFull);
            }
            self.closed = true;
            return Err(if err.kind() == ErrorKind::TimedOut {
                TransportError::Timeout
            } else {
                TransportError::Closed
            });
        }
        self.last_acked_events_taken = self.events_taken;
        self.requests_sent = self.requests_sent.saturating_add(1);
        self.messages_sent = self.messages_sent.saturating_add(1);
        Ok(())
    }

    fn take_event(&mut self, out: &mut [u8]) -> Result<Option<usize>, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        self.drain_inbound_nonblocking();
        if self.closed {
            return Err(TransportError::Closed);
        }
        let Some(next_len) = self.inbound_events.front().map(Vec::len) else {
            if self.peer_eof {
                self.closed = true;
                return Err(TransportError::Closed);
            }
            return Ok(None);
        };
        if next_len > out.len() {
            return Err(TransportError::TooLarge);
        }
        let Some(ev) = self.inbound_events.pop_front() else {
            return Ok(None);
        };
        if let Some(dst) = out.get_mut(..ev.len()) {
            dst.copy_from_slice(&ev);
        }
        self.events_taken = self.events_taken.saturating_add(1);
        Ok(Some(ev.len()))
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> Result<WaitEnd, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if !self.inbound_events.is_empty() {
            let _ = self.try_send_client_ack_if_needed();
            return Ok(WaitEnd::Events);
        }
        self.drain_inbound_nonblocking();
        if self.closed {
            return Err(TransportError::Closed);
        }
        if !self.inbound_events.is_empty() {
            let _ = self.try_send_client_ack_if_needed();
            return Ok(WaitEnd::Events);
        }
        if self.cancel_received {
            self.cancel_received = false;
            let _ = self.try_send_client_ack_if_needed();
            return Ok(WaitEnd::Idle);
        }
        if self.peer_eof {
            self.closed = true;
            return Err(TransportError::Closed);
        }

        self.try_send_client_ack_if_needed()?;

        if self.step_hook.is_some() {
            self.run_step_hook();
            self.drain_inbound_nonblocking();
            if self.closed {
                return Err(TransportError::Closed);
            }
            if !self.inbound_events.is_empty() {
                return Ok(WaitEnd::Events);
            }
            if self.cancel_received {
                self.cancel_received = false;
                return Ok(WaitEnd::Idle);
            }
            if self.peer_eof {
                self.closed = true;
                return Err(TransportError::Closed);
            }
            return match deadline {
                Some(dl) if (self.clock)() >= dl => Ok(WaitEnd::Deadline),
                Some(_) | None => Ok(WaitEnd::Idle),
            };
        }

        loop {
            let Some(timeout_ms) = self.timeout_ms_until(deadline) else {
                return Ok(WaitEnd::Deadline);
            };
            match poll_fd(self.stream.as_fd(), POLL_IN, timeout_ms) {
                Ok(0) => return Ok(WaitEnd::Deadline),
                Ok(revents) => {
                    self.drain_inbound_nonblocking();
                    if self.closed {
                        return Err(TransportError::Closed);
                    }
                    if !self.inbound_events.is_empty() {
                        return Ok(WaitEnd::Events);
                    }
                    if self.cancel_received {
                        self.cancel_received = false;
                        return Ok(WaitEnd::Idle);
                    }
                    if self.peer_eof
                        || ((revents & (POLL_ERR | POLL_HUP)) != 0 && (revents & POLL_IN) == 0)
                    {
                        self.closed = true;
                        return Err(TransportError::Closed);
                    }
                }
                Err(_) => {
                    self.closed = true;
                    return Err(TransportError::Closed);
                }
            }
        }
    }

    fn create_memory(&mut self, len: usize) -> Result<Self::Memory, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if len == 0 {
            return Err(TransportError::InvalidMemory);
        }
        if len > usize::try_from(MAX_BUFFER_BYTES).unwrap_or(usize::MAX) {
            return Err(TransportError::TooLarge);
        }
        let mapping = SharedMemoryMapping::create(len).map_err(|err| match err.kind() {
            ErrorKind::InvalidInput => TransportError::InvalidMemory,
            ErrorKind::OutOfMemory => TransportError::Exhausted,
            _ => TransportError::Exhausted,
        })?;
        Ok(HostClientMemory {
            transport_id: self.id,
            mapping,
        })
    }

    fn memory_mut<'a>(
        &'a mut self,
        mem: &'a mut Self::Memory,
    ) -> Result<&'a mut [u8], TransportError> {
        if mem.transport_id != self.id || mem.mapping.len() == 0 {
            return Err(TransportError::InvalidMemory);
        }
        Ok(mem.mapping.as_slice_mut())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    use kosmo_proto::{Event, FormatSet, InterfaceList, ObjectId, encode_event};
    use kosmo_types::{Epoch, PixelFormat};

    use super::*;
    use crate::session::ClientSession;

    fn send_coalesced_frames(server: &UnixStream, frames: &[(u8, &[u8])]) {
        let mut bytes = Vec::new();
        for &(kind, payload) in frames {
            let hdr = HostClientTransport::encode_header(kind, 0, payload.len(), 0);
            bytes.extend_from_slice(&hdr);
            bytes.extend_from_slice(payload);
        }
        let first_hdr: [u8; 12] = bytes[..12].try_into().unwrap();
        send_frame_msg(server.as_fd(), &first_hdr, &bytes[12..], None, Some(1_000)).unwrap();
    }

    #[test]
    fn coalesced_event_and_cancel_wakes_followup_wait_and_resets() {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let mut transport =
            HostClientTransport::from_stream(client_stream, || MonoTime::ZERO).unwrap();
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let last_scope = Arc::new(AtomicU32::new(0));
        let count_cb = Arc::clone(&cancel_count);
        let scope_cb = Arc::clone(&last_scope);
        transport.set_cancel_handler(move |scope| {
            scope_cb.store(scope, Ordering::Release);
            count_cb.fetch_add(1, Ordering::Release);
        });

        let scope_bytes = 1_u32.to_le_bytes();
        send_coalesced_frames(
            &server_stream,
            &[
                (KIND_EVENT, b"coalesced-event"),
                (KIND_CANCEL, &scope_bytes),
            ],
        );

        let far_deadline = MonoTime::from_nanos(5_000_000_000);
        assert_eq!(transport.wait(Some(far_deadline)), Ok(WaitEnd::Events));
        assert_eq!(cancel_count.load(Ordering::Acquire), 1);
        assert_eq!(last_scope.load(Ordering::Acquire), 1);

        let mut buf = [0_u8; 64];
        let len = transport.take_event(&mut buf).unwrap().unwrap();
        assert_eq!(&buf[..len], b"coalesced-event");
        assert_eq!(transport.take_event(&mut buf), Ok(None));

        // Follow-up wait must still wake immediately for the coalesced cancel
        // rather than blocking until `far_deadline`.
        assert_eq!(transport.wait(Some(far_deadline)), Ok(WaitEnd::Idle));

        // Once consumed, `cancel_received` is reset so a subsequent wait does
        // not spin and instead waits until its deadline.
        let short_deadline = MonoTime::from_nanos(15_000_000);
        assert_eq!(transport.wait(Some(short_deadline)), Ok(WaitEnd::Deadline));
    }

    #[test]
    fn client_session_wait_events_wakes_on_ping_coalesced_with_cancel() {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let mut transport =
            HostClientTransport::from_stream(client_stream, || MonoTime::ZERO).unwrap();
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&cancel_count);
        transport.set_cancel_handler(move |_scope| {
            count_cb.fetch_add(1, Ordering::Release);
        });

        let formats = FormatSet::EMPTY.with(PixelFormat::Xrgb8888);
        let welcome = Event::Welcome {
            epoch: Epoch::new(1),
            formats,
            output_width: 480,
            output_height: 200,
            session_version: 1,
            interfaces: InterfaceList::new(),
        };
        let mut welcome_buf = [0_u8; MAX_FRAME_V2];
        let welcome_len = encode_event(ObjectId::SESSION, &welcome, &mut welcome_buf).unwrap();
        send_coalesced_frames(&server_stream, &[(KIND_REPLY, &welcome_buf[..welcome_len])]);

        let mut session =
            ClientSession::connect(transport, 1, Some(MonoTime::from_nanos(5_000_000_000)))
                .unwrap();

        let ping = Event::Ping { serial: 42 };
        let mut ping_buf = [0_u8; MAX_FRAME_V2];
        let ping_len = encode_event(ObjectId::SESSION, &ping, &mut ping_buf).unwrap();
        let scope_bytes = 1_u32.to_le_bytes();
        send_coalesced_frames(
            &server_stream,
            &[
                (KIND_EVENT, &ping_buf[..ping_len]),
                (KIND_CANCEL, &scope_bytes),
            ],
        );

        let far_deadline = MonoTime::from_nanos(5_000_000_000);
        assert_eq!(session.wait_events(Some(far_deadline)), Ok(WaitEnd::Idle));
        assert_eq!(cancel_count.load(Ordering::Acquire), 1);
        assert_eq!(session.pop_event(), None);

        let short_deadline = MonoTime::from_nanos(15_000_000);
        assert_eq!(
            session.wait_events(Some(short_deadline)),
            Ok(WaitEnd::Deadline)
        );
    }
}
