//! Shared D1 conformance suite (`CT01`–`CT10`) runnable against both
//! [`ChannelTransport`] and [`HostClientTransport`].

use std::collections::VecDeque;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use kosmo_proto::{C_R, MAX_FRAME, MAX_FRAME_V2};
use kosmo_types::{MAX_BUFFER_BYTES, MonoTime};

use crate::channel::{ChannelServerEnd, ChannelServerMemory, ChannelTransport};
use crate::host::HostClientTransport;
use crate::host_sys::{ReadOnlyShmView, configure_socket, recv_chunk_with_fds, send_frame_msg};
use crate::transport::{ClientTransport, TransportError, WaitEnd};

const HEADER_LEN: usize = 12;
const KIND_CALL: u8 = 1;
const KIND_QUEUED: u8 = 2;
const KIND_CLIENT_ACK: u8 = 3;
const KIND_REPLY: u8 = 4;
const KIND_EVENT: u8 = 5;
const KIND_SERVER_ACK: u8 = 6;
const KIND_CANCEL: u8 = 7;
const FLAG_HAS_FD: u8 = 1;

/// Failure message returned by conformance checks without panicking in library code.
pub type ConformanceResult = Result<(), String>;

fn fail(msg: &str) -> ConformanceResult {
    Err(msg.to_owned())
}

fn check(cond: bool, msg: &str) -> ConformanceResult {
    if cond { Ok(()) } else { fail(msg) }
}

/// Abstract server/clock test harness driving a [`ClientTransport`] implementation.
pub trait ConformanceRig {
    /// Transport under test.
    type Client: ClientTransport;
    /// Server-side handle for client-attached memory.
    type ServerMem;

    /// Borrows the client transport.
    fn client_mut(&mut self) -> &mut Self::Client;
    /// Advances the rig's clock by `delta_ns`.
    fn advance_clock(&mut self, delta_ns: u64);
    /// Current clock reading.
    fn now(&self) -> MonoTime;
    /// Pumps socket/channel I/O between client and server without running user handlers.
    fn pump_io(&mut self);
    /// Pops the next synchronous call frame from the server side.
    fn server_take_call(&mut self, out: &mut [u8]) -> Option<(usize, Option<Self::ServerMem>)>;
    /// Pops the next asynchronous queued request frame from the server side.
    fn server_take_queued(&mut self, out: &mut [u8]) -> Option<usize>;
    /// Sends a synchronous reply from the server side.
    fn server_reply(&mut self, frame: &[u8]) -> Result<(), TransportError>;
    /// Posts an asynchronous event from the server side.
    fn server_post(&mut self, frame: &[u8]) -> Result<(), TransportError>;
    /// Cumulative events acknowledged as taken by the client.
    fn server_events_taken(&self) -> u64;
    /// Reads `dst.len()` bytes from client-attached shared memory on the server side.
    fn server_read_memory(
        &mut self,
        mem: &Self::ServerMem,
        len: usize,
        dst: &mut [u8],
    ) -> Result<(), TransportError>;
    /// Releases server memory handle.
    fn server_drop_memory(&mut self, mem: Self::ServerMem);
    /// Closes the server side of the connection.
    fn server_close(&mut self);
}

/// [`ConformanceRig`] backed by [`ChannelTransport`] and [`ChannelServerEnd`].
pub struct ChannelRig {
    client: ChannelTransport,
    server: ChannelServerEnd,
    clock_ns: Arc<AtomicU64>,
}

impl ChannelRig {
    /// Constructs a [`ChannelRig`] with explicit queue capacities (`client_queue_cap`, `server_event_cap`).
    pub fn with_capacities(client_queue_cap: usize, server_event_cap: usize) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(1_000_000));
        let clk = Arc::clone(&clock_ns);
        let (client, server) =
            ChannelTransport::with_capacities(client_queue_cap, server_event_cap, move || {
                MonoTime::from_nanos(clk.load(Ordering::Relaxed))
            });
        Self {
            client,
            server,
            clock_ns,
        }
    }

    /// Installs a step hook invoked during `client.call(...)` and `client.wait(...)`.
    pub fn set_step_hook(&mut self, hook: impl FnMut(&mut ChannelServerEnd) + Send + 'static) {
        self.client.set_step_hook(hook);
    }

    /// Creates an unrelated second [`ChannelTransport`] for foreign-memory negative checks.
    pub fn foreign_transport(&self) -> ChannelTransport {
        let clk = Arc::clone(&self.clock_ns);
        let (client, _) =
            ChannelTransport::new_pair(move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)));
        client
    }
}

impl ConformanceRig for ChannelRig {
    type Client = ChannelTransport;
    type ServerMem = ChannelServerMemory;

    fn client_mut(&mut self) -> &mut Self::Client {
        &mut self.client
    }

    fn advance_clock(&mut self, delta_ns: u64) {
        self.clock_ns.fetch_add(delta_ns, Ordering::Relaxed);
    }

    fn now(&self) -> MonoTime {
        MonoTime::from_nanos(self.clock_ns.load(Ordering::Relaxed))
    }

    fn pump_io(&mut self) {}

    fn server_take_call(&mut self, out: &mut [u8]) -> Option<(usize, Option<Self::ServerMem>)> {
        self.server.take_call(out)
    }

    fn server_take_queued(&mut self, out: &mut [u8]) -> Option<usize> {
        self.server.take_queued(out)
    }

    fn server_reply(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        self.server.reply(frame)
    }

    fn server_post(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        self.server.post(frame)
    }

    fn server_events_taken(&self) -> u64 {
        self.server.events_taken()
    }

    fn server_read_memory(
        &mut self,
        mem: &Self::ServerMem,
        _len: usize,
        dst: &mut [u8],
    ) -> Result<(), TransportError> {
        self.server.read_memory(mem, dst)
    }

    fn server_drop_memory(&mut self, mem: Self::ServerMem) {
        self.server.drop_memory(mem);
    }

    fn server_close(&mut self) {
        self.server.close_server();
    }
}

struct MockPendingFd {
    chunk_start: u64,
    chunk_end: u64,
    fd: OwnedFd,
}

/// Minimal in-process mock server peer over `UnixStream::pair()` driving [`HostClientTransport`].
pub struct HostMockServer {
    stream: Option<UnixStream>,
    read_buf: Vec<u8>,
    bytes_received: u64,
    bytes_parsed: u64,
    pending_fds: VecDeque<MockPendingFd>,
    inbound_calls: VecDeque<(Vec<u8>, Option<OwnedFd>)>,
    inbound_queued: VecDeque<Vec<u8>>,
    events_taken: u64,
    requests_taken: u64,
    outbound_events_in_flight: usize,
    event_cap: usize,
    peer_closed: bool,
}

impl HostMockServer {
    fn new(stream: UnixStream, event_cap: usize) -> Self {
        Self {
            stream: Some(stream),
            read_buf: Vec::new(),
            bytes_received: 0,
            bytes_parsed: 0,
            pending_fds: VecDeque::new(),
            inbound_calls: VecDeque::new(),
            inbound_queued: VecDeque::new(),
            events_taken: 0,
            requests_taken: 0,
            outbound_events_in_flight: 0,
            event_cap,
            peer_closed: false,
        }
    }

    /// Reads and parses any queued client frames from the peer socket.
    pub fn pump(&mut self) {
        let Some(ref stream) = self.stream else {
            return;
        };
        let mut buf = [0_u8; 4096];
        let mut fds = Vec::new();
        loop {
            fds.clear();
            match recv_chunk_with_fds(stream.as_fd(), &mut buf, &mut fds) {
                Ok(Some(0)) => {
                    self.peer_closed = true;
                    break;
                }
                Ok(Some(n)) => {
                    let chunk_start = self.bytes_received;
                    if let Some(chunk) = buf.get(..n) {
                        self.read_buf.extend_from_slice(chunk);
                        self.bytes_received = self
                            .bytes_received
                            .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
                    }
                    let chunk_end = self.bytes_received;
                    for fd in fds.drain(..) {
                        self.pending_fds.push_back(MockPendingFd {
                            chunk_start,
                            chunk_end,
                            fd,
                        });
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    self.peer_closed = true;
                    break;
                }
            }
        }
        while self.read_buf.len() >= HEADER_LEN {
            let kind = self.read_buf[0];
            let flags = self.read_buf[1];
            let len = u16::from_le_bytes([self.read_buf[2], self.read_buf[3]]) as usize;
            let count = u64::from_le_bytes([
                self.read_buf[4],
                self.read_buf[5],
                self.read_buf[6],
                self.read_buf[7],
                self.read_buf[8],
                self.read_buf[9],
                self.read_buf[10],
                self.read_buf[11],
            ]);
            let total_len = HEADER_LEN + len;
            if self.read_buf.len() < total_len {
                break;
            }
            let frame_start = self.bytes_parsed;
            let frame_end =
                frame_start.saturating_add(u64::try_from(total_len).unwrap_or(u64::MAX));
            if self
                .pending_fds
                .front()
                .is_some_and(|pfd| pfd.chunk_end <= frame_start)
            {
                self.peer_closed = true;
                break;
            }
            let mut frame_fds = Vec::new();
            if kind == KIND_CALL && flags == FLAG_HAS_FD {
                while let Some(front) = self.pending_fds.front() {
                    if front.chunk_start < frame_end && frame_start < front.chunk_end {
                        if let Some(pfd) = self.pending_fds.pop_front() {
                            frame_fds.push(pfd.fd);
                        }
                    } else {
                        break;
                    }
                }
            }
            let payload = self.read_buf[HEADER_LEN..total_len].to_vec();
            self.read_buf.drain(..total_len);
            self.bytes_parsed = frame_end;
            if count > self.events_taken {
                let delta = usize::try_from(count - self.events_taken).unwrap_or(usize::MAX);
                self.outbound_events_in_flight =
                    self.outbound_events_in_flight.saturating_sub(delta);
                self.events_taken = count;
            }
            match kind {
                KIND_CALL => {
                    let fd = if flags == FLAG_HAS_FD && frame_fds.len() == 1 {
                        frame_fds.pop()
                    } else if flags == 0 && frame_fds.is_empty() {
                        None
                    } else {
                        self.peer_closed = true;
                        break;
                    };
                    self.inbound_calls.push_back((payload, fd));
                }
                KIND_QUEUED => {
                    if !frame_fds.is_empty() {
                        self.peer_closed = true;
                        break;
                    }
                    self.inbound_queued.push_back(payload);
                }
                KIND_CLIENT_ACK if !frame_fds.is_empty() => {
                    self.peer_closed = true;
                    break;
                }
                _ => {}
            }
            if self
                .pending_fds
                .front()
                .is_some_and(|pfd| pfd.chunk_end <= self.bytes_parsed)
            {
                self.peer_closed = true;
                break;
            }
        }
    }

    fn send_wire(&mut self, kind: u8, payload: &[u8]) -> Result<(), TransportError> {
        let Some(ref stream) = self.stream else {
            return Err(TransportError::Closed);
        };
        let mut hdr = [0_u8; HEADER_LEN];
        hdr[0] = kind;
        let len_u16 = u16::try_from(payload.len()).unwrap_or(u16::MAX);
        hdr[2..4].copy_from_slice(&len_u16.to_le_bytes());
        hdr[4..12].copy_from_slice(&self.requests_taken.to_le_bytes());
        send_frame_msg(stream.as_fd(), &hdr, payload, None, Some(5_000))
            .map_err(|_| TransportError::Closed)
    }

    /// Sends raw header + payload directly on the server stream (for negative framing checks).
    pub fn send_raw_header(
        &mut self,
        kind: u8,
        flags: u8,
        len: u16,
        payload: &[u8],
    ) -> Result<(), TransportError> {
        let Some(ref stream) = self.stream else {
            return Err(TransportError::Closed);
        };
        let mut hdr = [0_u8; HEADER_LEN];
        hdr[0] = kind;
        hdr[1] = flags;
        hdr[2..4].copy_from_slice(&len.to_le_bytes());
        hdr[4..12].copy_from_slice(&self.requests_taken.to_le_bytes());
        send_frame_msg(stream.as_fd(), &hdr, payload, None, Some(5_000))
            .map_err(|_| TransportError::Closed)
    }

    /// Sends a truncated frame (header claiming `claimed_len` with fewer `payload` bytes).
    pub fn send_truncated_frame(
        &mut self,
        kind: u8,
        claimed_len: u16,
        partial_payload: &[u8],
    ) -> Result<(), TransportError> {
        self.send_raw_header(kind, 0, claimed_len, partial_payload)
    }

    /// Pops the next call frame.
    pub fn take_call(&mut self, out: &mut [u8]) -> Option<(usize, Option<OwnedFd>)> {
        self.pump();
        let (frame, fd) = self.inbound_calls.pop_front()?;
        if frame.len() > out.len() {
            return None;
        }
        if let Some(dst) = out.get_mut(..frame.len()) {
            dst.copy_from_slice(&frame);
        }
        self.requests_taken = self.requests_taken.saturating_add(1);
        Some((frame.len(), fd))
    }

    /// Pops the next queued frame.
    pub fn take_queued(&mut self, out: &mut [u8]) -> Option<usize> {
        self.pump();
        let frame = self.inbound_queued.pop_front()?;
        if frame.len() > out.len() {
            return None;
        }
        if let Some(dst) = out.get_mut(..frame.len()) {
            dst.copy_from_slice(&frame);
        }
        self.requests_taken = self.requests_taken.saturating_add(1);
        Some(frame.len())
    }

    /// Sends a synchronous reply.
    pub fn reply(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        self.send_wire(KIND_REPLY, frame)
    }

    /// Sends a server ACK updating `requests_taken`.
    pub fn send_ack(&mut self) -> Result<(), TransportError> {
        self.send_wire(KIND_SERVER_ACK, &[])
    }

    /// Posts an event subject to `event_cap`.
    pub fn post(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        self.pump();
        if self.outbound_events_in_flight >= self.event_cap {
            return Err(TransportError::QueueFull);
        }
        self.send_wire(KIND_EVENT, frame)?;
        self.outbound_events_in_flight += 1;
        Ok(())
    }

    /// Sends a `Cancel` frame.
    pub fn send_cancel(&mut self, scope: u32) -> Result<(), TransportError> {
        self.send_wire(KIND_CANCEL, &scope.to_le_bytes())
    }

    /// Closes the mock server socket.
    pub fn close(&mut self) {
        self.stream = None;
    }

    /// Reads `dst.len()` bytes from an incoming `SCM_RIGHTS` shared-memory descriptor.
    pub fn read_fd(fd: OwnedFd, dst: &mut [u8]) -> Result<(), TransportError> {
        let view =
            ReadOnlyShmView::from_fd(fd, dst.len()).map_err(|_| TransportError::InvalidMemory)?;
        view.read_into(dst)
            .map_err(|_| TransportError::InvalidMemory)
    }
}

/// [`ConformanceRig`] backed by [`HostClientTransport`] and [`HostMockServer`].
pub struct HostPipeRig {
    client: HostClientTransport,
    server: Arc<std::sync::Mutex<HostMockServer>>,
    clock_ns: Arc<AtomicU64>,
}

impl HostPipeRig {
    /// Constructs a [`HostPipeRig`] over `UnixStream::pair()` with `server_event_cap`.
    pub fn with_event_cap(server_event_cap: usize) -> Result<Self, String> {
        let (client_sock, server_sock) =
            UnixStream::pair().map_err(|e| format!("UnixStream::pair failed: {e}"))?;
        configure_socket(&server_sock).map_err(|e| format!("configure server sock failed: {e}"))?;
        let clock_ns = Arc::new(AtomicU64::new(1_000_000));
        let clk = Arc::clone(&clock_ns);
        let client = HostClientTransport::from_stream(client_sock, move || {
            MonoTime::from_nanos(clk.load(Ordering::Relaxed))
        })
        .map_err(|e| format!("HostClientTransport::from_stream failed: {e}"))?;
        let server = Arc::new(std::sync::Mutex::new(HostMockServer::new(
            server_sock,
            server_event_cap,
        )));
        Ok(Self {
            client,
            server,
            clock_ns,
        })
    }

    /// Installs a hook operating on the [`HostMockServer`] during client `call`/`wait`.
    pub fn set_step_hook(&mut self, mut hook: impl FnMut(&mut HostMockServer) + Send + 'static) {
        let srv = Arc::clone(&self.server);
        self.client.set_step_hook(move || {
            if let Ok(mut guard) = srv.lock() {
                hook(&mut guard);
            }
        });
    }

    /// Borrows the underlying [`HostMockServer`] lock.
    pub fn with_server<R>(&self, f: impl FnOnce(&mut HostMockServer) -> R) -> Option<R> {
        self.server.lock().ok().map(|mut g| f(&mut g))
    }

    /// Consumes the rig and returns the inner [`HostClientTransport`] and shared [`HostMockServer`].
    pub fn into_parts(self) -> (HostClientTransport, Arc<std::sync::Mutex<HostMockServer>>) {
        (self.client, self.server)
    }

    /// Creates a separate unconnected-pair client transport for foreign-memory checks.
    pub fn foreign_transport(&self) -> Result<HostClientTransport, String> {
        let (c, _s) = UnixStream::pair().map_err(|e| format!("pair failed: {e}"))?;
        let clk = Arc::clone(&self.clock_ns);
        HostClientTransport::from_stream(c, move || {
            MonoTime::from_nanos(clk.load(Ordering::Relaxed))
        })
        .map_err(|e| format!("from_stream failed: {e}"))
    }
}

impl ConformanceRig for HostPipeRig {
    type Client = HostClientTransport;
    type ServerMem = OwnedFd;

    fn client_mut(&mut self) -> &mut Self::Client {
        &mut self.client
    }

    fn advance_clock(&mut self, delta_ns: u64) {
        self.clock_ns.fetch_add(delta_ns, Ordering::Relaxed);
    }

    fn now(&self) -> MonoTime {
        MonoTime::from_nanos(self.clock_ns.load(Ordering::Relaxed))
    }

    fn pump_io(&mut self) {
        if let Ok(mut srv) = self.server.lock() {
            srv.pump();
        }
    }

    fn server_take_call(&mut self, out: &mut [u8]) -> Option<(usize, Option<Self::ServerMem>)> {
        self.server.lock().ok()?.take_call(out)
    }

    fn server_take_queued(&mut self, out: &mut [u8]) -> Option<usize> {
        self.server.lock().ok()?.take_queued(out)
    }

    fn server_reply(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        let Ok(mut srv) = self.server.lock() else {
            return Err(TransportError::Closed);
        };
        srv.reply(frame)
    }

    fn server_post(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        let Ok(mut srv) = self.server.lock() else {
            return Err(TransportError::Closed);
        };
        srv.post(frame)
    }

    fn server_events_taken(&self) -> u64 {
        self.server
            .lock()
            .map(|mut s| {
                s.pump();
                s.events_taken
            })
            .unwrap_or(0)
    }

    fn server_read_memory(
        &mut self,
        mem: &Self::ServerMem,
        len: usize,
        dst: &mut [u8],
    ) -> Result<(), TransportError> {
        let duped = mem
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| TransportError::InvalidMemory)?;
        let view =
            ReadOnlyShmView::from_fd(duped, len).map_err(|_| TransportError::InvalidMemory)?;
        view.read_into(dst)
            .map_err(|_| TransportError::InvalidMemory)
    }

    fn server_drop_memory(&mut self, mem: Self::ServerMem) {
        drop(mem);
    }

    fn server_close(&mut self) {
        if let Ok(mut srv) = self.server.lock() {
            srv.close();
        }
    }
}

/// `CT01`: `create_memory`/`memory_mut` zero-init + read/write round-trip and negative bounds.
pub fn ct01_memory_allocation_and_view<R: ConformanceRig>(
    rig: &mut R,
    foreign_mem: &mut <R::Client as ClientTransport>::Memory,
) -> ConformanceResult {
    check(
        rig.client_mut().create_memory(0).err() == Some(TransportError::InvalidMemory),
        "ct01 zero-byte memory should return InvalidMemory",
    )?;
    check(
        rig.client_mut()
            .create_memory(usize::try_from(MAX_BUFFER_BYTES).unwrap_or(usize::MAX) + 1)
            .err()
            == Some(TransportError::TooLarge),
        "ct01 oversized memory should return TooLarge",
    )?;
    check(
        rig.client_mut().memory_mut(foreign_mem).err() == Some(TransportError::InvalidMemory),
        "ct01 foreign memory should fail memory_mut",
    )?;

    let mut mem = rig
        .client_mut()
        .create_memory(4096)
        .map_err(|e| format!("ct01 create_memory failed: {e:?}"))?;
    let slice = rig
        .client_mut()
        .memory_mut(&mut mem)
        .map_err(|e| format!("ct01 memory_mut failed: {e:?}"))?;
    check(
        slice.len() == 4096 && slice.iter().all(|&b| b == 0),
        "ct01 created memory must be zero-initialized",
    )?;
    for (idx, b) in slice.iter_mut().enumerate() {
        *b = u8::try_from((idx * 11 + 5) & 0xff).unwrap_or(0);
    }
    let slice_again = rig
        .client_mut()
        .memory_mut(&mut mem)
        .map_err(|e| format!("ct01 second memory_mut failed: {e:?}"))?;
    check(
        slice_again
            .iter()
            .enumerate()
            .all(|(idx, &b)| b == u8::try_from((idx * 11 + 5) & 0xff).unwrap_or(0)),
        "ct01 read/write round-trip mismatch",
    )
}

/// `CT02`: Synchronous `call`/reply without memory, oversized request `TooLarge`, empty/unmatched reply.
pub fn ct02_sync_call_reply_without_memory<R: ConformanceRig>(
    rig: &mut R,
    setup_echo: impl FnOnce(&mut R),
    mut empty_reply_rig: R,
    setup_empty: impl FnOnce(&mut R),
    mut unmatched_rig: R,
) -> ConformanceResult {
    setup_echo(rig);
    let oversized = [0x5A_u8; MAX_FRAME_V2 + 1];
    let mut reply = [0_u8; MAX_FRAME_V2];
    check(
        rig.client_mut()
            .call(&oversized, None, &mut reply, None)
            .err()
            == Some(TransportError::TooLarge),
        "ct02 oversized call must return TooLarge",
    )?;
    rig.pump_io();
    check(
        rig.server_take_call(&mut reply).is_none(),
        "ct02 oversized call must not be sent to server",
    )?;

    let dl = MonoTime::from_nanos(rig.now().as_nanos() + 1_000_000_000);
    let n = rig
        .client_mut()
        .call(b"hello-ct02", None, &mut reply, Some(dl))
        .map_err(|e| format!("ct02 call failed: {e:?}"))?;
    check(
        &reply[..n] == b"reply:hello-ct02",
        "ct02 reply bytes mismatch",
    )?;

    let mut tiny = [0_u8; 4];
    check(
        rig.client_mut()
            .call(b"second", None, &mut tiny, Some(dl))
            .err()
            == Some(TransportError::TooLarge),
        "ct02 small reply buffer should return TooLarge",
    )?;

    setup_empty(&mut empty_reply_rig);
    let empty_n = empty_reply_rig
        .client_mut()
        .call(b"empty", None, &mut reply, Some(dl))
        .map_err(|e| format!("ct02 empty reply call failed: {e:?}"))?;
    check(empty_n == 0, "ct02 empty reply should return Ok(0)")?;

    unmatched_rig.server_close();
    let unmatched_err = unmatched_rig
        .client_mut()
        .call(b"unmatched", None, &mut reply, None)
        .err();
    check(
        unmatched_err == Some(TransportError::Closed),
        "ct02 missing reply on closed peer should return Closed without panic",
    )
}

/// `CT03`: Synchronous `call` with `ClientMemory`, foreign rejection, and closed peer handling.
pub fn ct03_call_with_memory<R: ConformanceRig>(
    rig: &mut R,
    setup_handler: impl FnOnce(&mut R),
    foreign_mem: &<R::Client as ClientTransport>::Memory,
    mut closed_rig: R,
) -> ConformanceResult {
    let mut mem = rig
        .client_mut()
        .create_memory(4096)
        .map_err(|e| format!("ct03 create_memory failed: {e:?}"))?;
    {
        let slice = rig
            .client_mut()
            .memory_mut(&mut mem)
            .map_err(|e| format!("ct03 memory_mut failed: {e:?}"))?;
        for (idx, b) in slice.iter_mut().enumerate() {
            *b = u8::try_from((idx * 7 + 3) & 0xff).unwrap_or(0);
        }
    }

    setup_handler(rig);
    let mut reply = [0_u8; MAX_FRAME];
    check(
        rig.client_mut()
            .call(b"foreign", Some(foreign_mem), &mut reply, None)
            .err()
            == Some(TransportError::InvalidMemory),
        "ct03 call with foreign memory must return InvalidMemory",
    )?;

    let n = rig
        .client_mut()
        .call(b"shm-check", Some(&mem), &mut reply, None)
        .map_err(|e| format!("ct03 call with mem failed: {e:?}"))?;
    check(
        &reply[..n] == b"shm-ok",
        "ct03 server should validate shared bytes",
    )?;

    let slice = rig
        .client_mut()
        .memory_mut(&mut mem)
        .map_err(|e| format!("ct03 post-call memory_mut failed: {e:?}"))?;
    slice[0] = 0xAA;
    check(
        slice[0] == 0xAA,
        "ct03 client retains writable mapping after call",
    )?;

    let closed_mem = closed_rig
        .client_mut()
        .create_memory(256)
        .map_err(|e| format!("ct03 closed_rig create_memory failed: {e:?}"))?;
    closed_rig.server_close();
    let closed_err = closed_rig
        .client_mut()
        .call(b"after-close", Some(&closed_mem), &mut reply, None)
        .err();
    check(
        closed_err == Some(TransportError::Closed),
        "ct03 call with memory on closed peer must return Closed",
    )
}

/// `CT04`: Queued `send` strict FIFO ordering (`<= C_R`) and `QueueFull` at `> C_R`.
pub fn ct04_queued_fifo_and_capacity<R: ConformanceRig>(
    rig: &mut R,
    drain_and_ack: impl FnOnce(&mut R) -> Vec<Vec<u8>>,
) -> ConformanceResult {
    for idx in 0..C_R {
        let mut payload = [0_u8; 8];
        payload[0] = u8::try_from(idx & 0xff).unwrap_or(0);
        payload[7] = u8::try_from((idx ^ 0x5A) & 0xff).unwrap_or(0);
        rig.client_mut()
            .send(&payload)
            .map_err(|e| format!("ct04 send {idx} failed: {e:?}"))?;
    }
    let full = rig.client_mut().send(b"overflow").err();
    check(
        full == Some(TransportError::QueueFull),
        "ct04 65th queued send must return QueueFull",
    )?;

    let drained = drain_and_ack(rig);
    check(
        drained.len() == C_R,
        "ct04 server must receive all C_R queued frames without loss",
    )?;
    for (idx, frame) in drained.iter().enumerate() {
        let mut expected = [0_u8; 8];
        expected[0] = u8::try_from(idx & 0xff).unwrap_or(0);
        expected[7] = u8::try_from((idx ^ 0x5A) & 0xff).unwrap_or(0);
        check(
            frame.as_slice() == expected,
            "ct04 queued frames must arrive in strict FIFO order without overflow frame",
        )?;
    }

    rig.client_mut()
        .send(b"recovered")
        .map_err(|e| format!("ct04 post-drain send failed: {e:?}"))?;
    rig.pump_io();
    let mut buf = [0_u8; MAX_FRAME];
    let rec_len = rig
        .server_take_queued(&mut buf)
        .ok_or_else(|| "ct04 missing recovered frame".to_owned())?;
    check(
        &buf[..rec_len] == b"recovered",
        "ct04 recovered frame mismatch",
    )
}

/// `CT05`: Event FIFO ordering (`take_event`) and `events_taken` advancement rules.
pub fn ct05_event_fifo_and_events_taken<R: ConformanceRig>(
    rig: &mut R,
    setup_echo: impl FnOnce(&mut R),
) -> ConformanceResult {
    setup_echo(rig);
    check(
        rig.server_events_taken() == 0,
        "ct05 initial events_taken must be 0",
    )?;

    for ev in [b"e1".as_slice(), b"e2".as_slice(), b"e3".as_slice()] {
        rig.server_post(ev)
            .map_err(|e| format!("ct05 post failed: {e:?}"))?;
    }

    let dl = MonoTime::from_nanos(rig.now().as_nanos() + 100_000_000);
    let end = rig
        .client_mut()
        .wait(Some(dl))
        .map_err(|e| format!("ct05 wait failed: {e:?}"))?;
    check(end == WaitEnd::Events, "ct05 expected WaitEnd::Events")?;
    check(
        rig.server_events_taken() == 0,
        "ct05 events_taken must remain 0 before take_event",
    )?;

    let mut rep = [0_u8; MAX_FRAME];
    let rn = rig
        .client_mut()
        .call(b"ping", None, &mut rep, Some(dl))
        .map_err(|e| format!("ct05 call failed: {e:?}"))?;
    check(
        &rep[..rn] == b"pong",
        "ct05 call reply mismatch while events buffered",
    )?;
    check(
        rig.server_events_taken() == 0,
        "ct05 events_taken must remain 0 after call/reply without take_event",
    )?;

    let mut buf = [0_u8; MAX_FRAME];
    let mut prev_acked = 0_u64;
    for expected in [b"e1".as_slice(), b"e2".as_slice(), b"e3".as_slice()] {
        let len = rig
            .client_mut()
            .take_event(&mut buf)
            .map_err(|e| format!("ct05 take_event error: {e:?}"))?
            .ok_or_else(|| "ct05 missing event".to_owned())?;
        check(&buf[..len] == expected, "ct05 event FIFO order mismatch")?;
        let now = rig.now();
        let _ = rig.client_mut().wait(Some(now));
        rig.pump_io();
        let acked = rig.server_events_taken();
        check(
            acked > prev_acked,
            "ct05 events_taken must advance monotonically",
        )?;
        prev_acked = acked;
    }

    check(
        rig.client_mut()
            .take_event(&mut buf)
            .map_err(|e| format!("ct05 empty take_event err: {e:?}"))?
            .is_none(),
        "ct05 empty take_event should return Ok(None)",
    )?;
    check(prev_acked == 3, "ct05 final events_taken must equal 3")
}

/// `CT06`: Reply slot vs event queue demux isolation and server event backpressure (`C_E`).
pub fn ct06_reply_event_demux_and_backpressure<R: ConformanceRig>(
    rig: &mut R,
    cap: usize,
    setup_interleaved: impl FnOnce(&mut R),
) -> ConformanceResult {
    let mut buf = [0_u8; MAX_FRAME];
    check(
        rig.client_mut()
            .take_event(&mut buf)
            .map_err(|e| format!("ct06 initial empty take_event err: {e:?}"))?
            .is_none(),
        "ct06 empty take_event must return Ok(None)",
    )?;

    rig.server_post(b"ev-before")
        .map_err(|e| format!("ct06 post ev-before failed: {e:?}"))?;
    setup_interleaved(rig);
    let n = rig
        .client_mut()
        .call(b"sync-req", None, &mut buf, None)
        .map_err(|e| format!("ct06 interleaved call failed: {e:?}"))?;
    check(
        &buf[..n] == b"sync-rep",
        "ct06 call must receive reply without consuming buffered events",
    )?;
    rig.server_post(b"ev-after")
        .map_err(|e| format!("ct06 post ev-after failed: {e:?}"))?;
    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));

    for expected in [
        b"ev-before".as_slice(),
        b"ev-during".as_slice(),
        b"ev-after".as_slice(),
    ] {
        let len = rig
            .client_mut()
            .take_event(&mut buf)
            .map_err(|e| format!("ct06 take_event err: {e:?}"))?
            .ok_or_else(|| "ct06 missing interleaved event".to_owned())?;
        check(&buf[..len] == expected, "ct06 interleaved event mismatch")?;
    }
    check(
        rig.client_mut()
            .take_event(&mut buf)
            .map_err(|e| format!("ct06 empty take_event err: {e:?}"))?
            .is_none(),
        "ct06 extra event after draining interleaved stream",
    )?;
    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    rig.pump_io();

    for idx in 0..cap {
        let msg = [u8::try_from(idx & 0xff).unwrap_or(0); 4];
        rig.server_post(&msg)
            .map_err(|e| format!("ct06 backpressure post {idx} failed: {e:?}"))?;
    }
    check(
        rig.server_post(b"too-many").err() == Some(TransportError::QueueFull),
        "ct06 server post beyond cap must return QueueFull",
    )?;

    let mut drained = 0_usize;
    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    while rig
        .client_mut()
        .take_event(&mut buf)
        .map_err(|e| format!("ct06 drain backpressure err: {e:?}"))?
        .is_some()
    {
        drained += 1;
    }
    check(drained == cap, "ct06 client should take all C_E events")?;

    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    rig.pump_io();
    rig.server_post(b"after-ack")
        .map_err(|e| format!("ct06 post after ack failed: {e:?}"))
}

/// `CT07`: `wait(deadline)` all 3 outcomes (`Events`, `Deadline`, `Idle`).
pub fn ct07_wait_outcomes<R: ConformanceRig>(
    rig: &mut R,
    expect_idle_on_future_and_none: bool,
) -> ConformanceResult {
    let now = rig.now();
    let past_dl = MonoTime::from_nanos(now.as_nanos().saturating_sub(1));
    check(
        rig.client_mut()
            .wait(Some(now))
            .map_err(|e| format!("ct07 wait(now) failed: {e:?}"))?
            == WaitEnd::Deadline,
        "ct07 wait(Some(now)) when empty must return Deadline immediately",
    )?;
    check(
        rig.client_mut()
            .wait(Some(past_dl))
            .map_err(|e| format!("ct07 wait(past) failed: {e:?}"))?
            == WaitEnd::Deadline,
        "ct07 wait(Some(past)) when empty must return Deadline immediately",
    )?;

    let future_dl = MonoTime::from_nanos(now.as_nanos() + 2_000_000);
    if expect_idle_on_future_and_none {
        check(
            rig.client_mut()
                .wait(Some(future_dl))
                .map_err(|e| format!("ct07 wait(future) failed: {e:?}"))?
                == WaitEnd::Idle,
            "ct07 channel wait(Some(future)) when empty must return Idle",
        )?;
        check(
            rig.client_mut()
                .wait(None)
                .map_err(|e| format!("ct07 wait(None) failed: {e:?}"))?
                == WaitEnd::Idle,
            "ct07 channel wait(None) when empty must return Idle",
        )?;
    } else {
        check(
            rig.client_mut()
                .wait(Some(future_dl))
                .map_err(|e| format!("ct07 host wait(future) failed: {e:?}"))?
                == WaitEnd::Deadline,
            "ct07 host wait(Some(future)) with no events must return Deadline",
        )?;
    }

    rig.server_post(b"ping-evt")
        .map_err(|e| format!("ct07 server_post failed: {e:?}"))?;
    let end_ev = rig
        .client_mut()
        .wait(Some(future_dl))
        .map_err(|e| format!("ct07 wait events failed: {e:?}"))?;
    check(end_ev == WaitEnd::Events, "ct07 wait should return Events")
}

/// `CT08`: `MAX_FRAME_V2` exact round-trip + undersized `take_event` `TooLarge` preserving event.
pub fn ct08_frame_bounds_and_undersized_event<R: ConformanceRig>(
    rig: &mut R,
    setup_echo: impl FnOnce(&mut R),
) -> ConformanceResult {
    let oversized = [0x42_u8; MAX_FRAME_V2 + 1];
    check(
        rig.client_mut().send(&oversized).err() == Some(TransportError::TooLarge),
        "ct08 oversized send must return TooLarge",
    )?;
    let mut reply = [0_u8; MAX_FRAME_V2];
    check(
        rig.client_mut()
            .call(&oversized, None, &mut reply, None)
            .err()
            == Some(TransportError::TooLarge),
        "ct08 oversized call must return TooLarge",
    )?;

    setup_echo(rig);
    let exact = [0x7A_u8; MAX_FRAME_V2];
    let n = rig
        .client_mut()
        .call(&exact, None, &mut reply, None)
        .map_err(|e| format!("ct08 MAX_FRAME_V2 call failed: {e:?}"))?;
    check(
        n == MAX_FRAME_V2 && reply == exact,
        "ct08 MAX_FRAME_V2 call/reply round-trip mismatch",
    )?;

    rig.server_post(&exact)
        .map_err(|e| format!("ct08 post MAX_FRAME_V2 event failed: {e:?}"))?;
    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    let mut small = [0_u8; 64];
    check(
        rig.client_mut().take_event(&mut small).err() == Some(TransportError::TooLarge),
        "ct08 undersized take_event must return Err(TooLarge)",
    )?;
    let mut full = [0_u8; MAX_FRAME_V2];
    let ev_len = rig
        .client_mut()
        .take_event(&mut full)
        .map_err(|e| format!("ct08 retry take_event failed: {e:?}"))?
        .ok_or_else(|| "ct08 undersized take_event dropped queued event".to_owned())?;
    check(
        ev_len == MAX_FRAME_V2 && full == exact,
        "ct08 retried MAX_FRAME_V2 event mismatch",
    )
}

/// `CT08` (Host wire guards): Malformed headers (`kind`, `flags`, `payload_len > MAX_FRAME_V2`) and truncated frames.
pub fn ct08_host_wire_guards() -> ConformanceResult {
    let mut rep = [0_u8; MAX_FRAME_V2];

    // 1. Invalid header kind
    let mut bad_kind = HostPipeRig::with_event_cap(kosmo_proto::C_E)?;
    bad_kind.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME_V2];
        if srv.take_call(&mut buf).is_some() {
            let _ = srv.send_raw_header(99, 0, 0, &[]);
        }
    });
    check(
        bad_kind.client_mut().call(b"k", None, &mut rep, None).err()
            == Some(TransportError::Closed),
        "ct08 invalid header kind must close cleanly",
    )?;

    // 2. Invalid header flags on server frame
    let mut bad_flags = HostPipeRig::with_event_cap(kosmo_proto::C_E)?;
    bad_flags.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME_V2];
        if srv.take_call(&mut buf).is_some() {
            let _ = srv.send_raw_header(KIND_REPLY, 1, 2, b"ok");
        }
    });
    check(
        bad_flags
            .client_mut()
            .call(b"f", None, &mut rep, None)
            .err()
            == Some(TransportError::Closed),
        "ct08 invalid header flags must close cleanly",
    )?;

    // 3. Oversized payload_len > MAX_FRAME_V2 in header
    let mut bad_len = HostPipeRig::with_event_cap(kosmo_proto::C_E)?;
    bad_len.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME_V2];
        if srv.take_call(&mut buf).is_some() {
            let len_u16 = u16::try_from(MAX_FRAME_V2 + 1).unwrap_or(u16::MAX);
            let _ = srv.send_raw_header(KIND_REPLY, 0, len_u16, &[]);
        }
    });
    check(
        bad_len.client_mut().call(b"l", None, &mut rep, None).err() == Some(TransportError::Closed),
        "ct08 payload_len > MAX_FRAME_V2 must close cleanly",
    )?;

    // 4. Truncated wire frame followed by peer close
    let mut trunc = HostPipeRig::with_event_cap(kosmo_proto::C_E)?;
    trunc.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME_V2];
        if srv.take_call(&mut buf).is_some() {
            let _ = srv.send_truncated_frame(KIND_REPLY, 32, b"half");
            srv.close();
        }
    });
    check(
        trunc.client_mut().call(b"t", None, &mut rep, None).err() == Some(TransportError::Closed),
        "ct08 truncated frame must close cleanly without panic",
    )
}

/// `CT09`: Peer disconnect drains buffered events then returns `Closed`, and `call` timeout closes connection.
pub fn ct09_disconnect_and_timeout_close<R: ConformanceRig>(
    rig: &mut R,
    mut timeout_rig: R,
) -> ConformanceResult {
    rig.server_post(b"ev-before-close-1")
        .map_err(|e| format!("ct09 post 1 failed: {e:?}"))?;
    rig.server_post(b"ev-before-close-2")
        .map_err(|e| format!("ct09 post 2 failed: {e:?}"))?;
    rig.server_close();

    let now = rig.now();
    let end = rig
        .client_mut()
        .wait(Some(now))
        .map_err(|e| format!("ct09 wait buffered failed: {e:?}"))?;
    check(
        end == WaitEnd::Events,
        "ct09 wait should deliver buffered events before Closed",
    )?;

    let mut buf = [0_u8; MAX_FRAME];
    let n1 = rig
        .client_mut()
        .take_event(&mut buf)
        .map_err(|e| format!("ct09 take_event 1 err: {e:?}"))?
        .ok_or_else(|| "ct09 missing ev1".to_owned())?;
    check(&buf[..n1] == b"ev-before-close-1", "ct09 ev1 mismatch")?;
    let n2 = rig
        .client_mut()
        .take_event(&mut buf)
        .map_err(|e| format!("ct09 take_event 2 err: {e:?}"))?
        .ok_or_else(|| "ct09 missing ev2".to_owned())?;
    check(&buf[..n2] == b"ev-before-close-2", "ct09 ev2 mismatch")?;

    check(
        rig.client_mut().take_event(&mut buf).err() == Some(TransportError::Closed),
        "ct09 take_event after drain + close must return Closed",
    )?;
    check(
        rig.client_mut().wait(None).err() == Some(TransportError::Closed),
        "ct09 wait after drain + close must return Closed",
    )?;
    check(
        rig.client_mut().send(b"after-close").err() == Some(TransportError::Closed),
        "ct09 send after close must return Closed",
    )?;
    check(
        rig.client_mut()
            .call(b"after-close", None, &mut buf, None)
            .err()
            == Some(TransportError::Closed),
        "ct09 call after close must return Closed",
    )?;
    check(
        rig.client_mut().create_memory(64).err() == Some(TransportError::Closed),
        "ct09 create_memory after close must return Closed",
    )?;

    // Part B: call timeout permanently closes connection and rejects late reply
    let dl = MonoTime::from_nanos(timeout_rig.now().as_nanos() + 2_000_000);
    let mut reply = [0_u8; MAX_FRAME];
    check(
        timeout_rig
            .client_mut()
            .call(b"no-reply", None, &mut reply, Some(dl))
            .err()
            == Some(TransportError::Timeout),
        "ct09 call without reply before deadline must return Timeout",
    )?;
    let _ = timeout_rig.server_reply(b"late-reply");
    let _ = timeout_rig.server_post(b"late-event");

    check(
        timeout_rig
            .client_mut()
            .call(b"after-timeout", None, &mut reply, None)
            .err()
            == Some(TransportError::Closed),
        "ct09 subsequent call after Timeout must return Closed",
    )?;
    check(
        timeout_rig.client_mut().send(b"after-timeout").err() == Some(TransportError::Closed),
        "ct09 subsequent send after Timeout must return Closed",
    )?;
    check(
        timeout_rig.client_mut().take_event(&mut buf).err() == Some(TransportError::Closed),
        "ct09 subsequent take_event after Timeout must return Closed",
    )?;
    check(
        timeout_rig.client_mut().wait(None).err() == Some(TransportError::Closed),
        "ct09 subsequent wait after Timeout must return Closed",
    )
}

/// `CT10`: Repeated `create_memory -> write -> call -> drop` lifecycle across descriptors (`64` rounds).
pub fn ct10_repeated_memory_lifecycle<R: ConformanceRig>(
    rig: &mut R,
    setup_mem_echo: impl FnOnce(&mut R),
) -> ConformanceResult {
    setup_mem_echo(rig);
    let mut reply = [0_u8; MAX_FRAME];

    for round in 0_usize..64 {
        let len = 4096 + (round % 4) * 512;
        let mut mem = rig
            .client_mut()
            .create_memory(len)
            .map_err(|e| format!("ct10 round {round} create_memory failed: {e:?}"))?;
        {
            let slice = rig
                .client_mut()
                .memory_mut(&mut mem)
                .map_err(|e| format!("ct10 round {round} memory_mut failed: {e:?}"))?;
            check(
                slice.iter().all(|&b| b == 0),
                "ct10 round memory must be zero-initialized",
            )?;
            for (idx, b) in slice.iter_mut().enumerate() {
                *b = u8::try_from((idx + round * 37 + 1) & 0xff).unwrap_or(0);
            }
        }
        let mut req = [0_u8; 8];
        req[..4].copy_from_slice(&u32::try_from(round).unwrap_or(0).to_le_bytes());
        req[4..8].copy_from_slice(&u32::try_from(len).unwrap_or(0).to_le_bytes());
        let n = rig
            .client_mut()
            .call(&req, Some(&mem), &mut reply, None)
            .map_err(|e| format!("ct10 round {round} call failed: {e:?}"))?;
        check(
            n == 4 && reply[..4] == req[..4],
            "ct10 round reply mismatch",
        )?;
        drop(mem);
    }
    Ok(())
}

/// Extra host wire check: `Cancel` frame callback dispatch during `call`.
pub fn extra_host_cancel_dispatch(rig: &mut HostPipeRig) -> ConformanceResult {
    let cancelled_scope = Arc::new(AtomicU32::new(0));
    let scope_capture = Arc::clone(&cancelled_scope);
    rig.client_mut().set_cancel_handler(move |scope| {
        scope_capture.store(scope, Ordering::Relaxed);
    });
    rig.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME];
        if srv.take_call(&mut buf).is_some() {
            let _ = srv.send_cancel(0x1234_5678);
            let _ = srv.reply(b"after-cancel");
        }
    });
    let mut rep = [0_u8; MAX_FRAME];
    let n = rig
        .client_mut()
        .call(b"req", None, &mut rep, None)
        .map_err(|e| format!("extra cancel call failed: {e:?}"))?;
    check(&rep[..n] == b"after-cancel", "extra cancel reply mismatch")?;
    check(
        cancelled_scope.load(Ordering::Relaxed) == 0x1234_5678,
        "extra cancel handler did not receive exact scope",
    )
}

/// Extra host wire check: pipelined non-FD `send` followed immediately by FD `call`s.
pub fn extra_host_pipelined_non_fd_and_fd(rig: &mut HostPipeRig) -> ConformanceResult {
    rig.client_mut()
        .send(b"queued-before-fd")
        .map_err(|e| format!("extra pipelined send failed: {e:?}"))?;
    let mut mem = rig
        .client_mut()
        .create_memory(1024)
        .map_err(|e| format!("extra pipelined create_memory failed: {e:?}"))?;
    {
        let slice = rig
            .client_mut()
            .memory_mut(&mut mem)
            .map_err(|e| format!("extra pipelined memory_mut failed: {e:?}"))?;
        slice.fill(0xCD);
    }

    rig.set_step_hook(|srv| {
        let mut qbuf = [0_u8; MAX_FRAME];
        let qn = srv.take_queued(&mut qbuf);
        let mut cbuf = [0_u8; MAX_FRAME];
        if let Some((cn, Some(fd))) = srv.take_call(&mut cbuf) {
            let mut view = vec![0_u8; 1024];
            if qn == Some(b"queued-before-fd".len())
                && qbuf[..b"queued-before-fd".len()] == *b"queued-before-fd"
                && &cbuf[..cn] == b"call-with-fd"
                && HostMockServer::read_fd(fd, &mut view).is_ok()
                && view.iter().all(|&b| b == 0xCD)
            {
                let _ = srv.reply(b"pipe-ok");
            }
        }
    });
    let mut rep = [0_u8; MAX_FRAME];
    let n = rig
        .client_mut()
        .call(b"call-with-fd", Some(&mem), &mut rep, None)
        .map_err(|e| format!("extra pipelined call failed: {e:?}"))?;
    check(&rep[..n] == b"pipe-ok", "extra pipelined reply mismatch")
}
