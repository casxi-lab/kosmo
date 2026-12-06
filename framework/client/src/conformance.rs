//! Shared D1 conformance suite (`CT01`–`CT10`) runnable against both
//! [`ChannelTransport`] and [`HostClientTransport`].

use std::collections::VecDeque;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use kosmo_proto::{C_E, C_R, MAX_FRAME};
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

/// Minimal in-process mock server peer over `UnixStream::pair()` driving [`HostClientTransport`].
pub struct HostMockServer {
    stream: Option<UnixStream>,
    read_buf: Vec<u8>,
    pending_fds: VecDeque<OwnedFd>,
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
                    for fd in fds.drain(..) {
                        self.pending_fds.push_back(fd);
                    }
                    if let Some(chunk) = buf.get(..n) {
                        self.read_buf.extend_from_slice(chunk);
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
            if self.read_buf.len() < HEADER_LEN + len {
                break;
            }
            let payload = self.read_buf[HEADER_LEN..HEADER_LEN + len].to_vec();
            self.read_buf.drain(..HEADER_LEN + len);
            if count > self.events_taken {
                let delta = usize::try_from(count - self.events_taken).unwrap_or(usize::MAX);
                self.outbound_events_in_flight =
                    self.outbound_events_in_flight.saturating_sub(delta);
                self.events_taken = count;
            }
            match kind {
                KIND_CALL => {
                    let fd = if flags == FLAG_HAS_FD {
                        self.pending_fds.pop_front()
                    } else {
                        None
                    };
                    self.inbound_calls.push_back((payload, fd));
                }
                KIND_QUEUED => {
                    self.inbound_queued.push_back(payload);
                }
                KIND_CLIENT_ACK => {}
                _ => {}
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
        send_frame_msg(stream.as_fd(), &hdr, payload, None).map_err(|_| TransportError::Closed)
    }

    /// Sends raw bytes directly on the server stream (for negative framing checks).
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
        send_frame_msg(stream.as_fd(), &hdr, payload, None).map_err(|_| TransportError::Closed)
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

/// `CT01`: Synchronous `call`/`reply` round-trip and small-reply-buffer `TooLarge` check.
pub fn ct01_sync_call_reply<R: ConformanceRig>(
    rig: &mut R,
    setup_echo: impl FnOnce(&mut R),
) -> ConformanceResult {
    setup_echo(rig);
    let mut reply = [0_u8; MAX_FRAME];
    let dl = MonoTime::from_nanos(rig.now().as_nanos() + 1_000_000_000);
    let n = rig
        .client_mut()
        .call(b"hello-ct01", None, &mut reply, Some(dl))
        .map_err(|e| format!("ct01 call failed: {e:?}"))?;
    check(
        &reply[..n] == b"reply:hello-ct01",
        "ct01 reply bytes mismatch",
    )?;

    let mut tiny = [0_u8; 4];
    let err = rig
        .client_mut()
        .call(b"second", None, &mut tiny, Some(dl))
        .err();
    check(
        err == Some(TransportError::TooLarge),
        "ct01 small reply buffer should return TooLarge",
    )
}

/// `CT02`: Shared memory `create_memory`, `memory_mut`, `call` attachment, server read, and foreign/empty rejection.
pub fn ct02_shared_memory_attachment<R: ConformanceRig>(
    rig: &mut R,
    setup_handler: impl FnOnce(&mut R),
    mut foreign_mem: <R::Client as ClientTransport>::Memory,
) -> ConformanceResult {
    check(
        rig.client_mut().create_memory(0).err() == Some(TransportError::InvalidMemory),
        "ct02 zero-byte memory should return InvalidMemory",
    )?;
    check(
        rig.client_mut()
            .create_memory(usize::try_from(MAX_BUFFER_BYTES).unwrap_or(usize::MAX) + 1)
            .err()
            == Some(TransportError::TooLarge),
        "ct02 oversized memory should return TooLarge",
    )?;
    check(
        rig.client_mut().memory_mut(&mut foreign_mem).err() == Some(TransportError::InvalidMemory),
        "ct02 foreign memory should fail memory_mut",
    )?;

    let mut mem = rig
        .client_mut()
        .create_memory(4096)
        .map_err(|e| format!("ct02 create_memory failed: {e:?}"))?;
    {
        let slice = rig
            .client_mut()
            .memory_mut(&mut mem)
            .map_err(|e| format!("ct02 memory_mut failed: {e:?}"))?;
        for (idx, b) in slice.iter_mut().enumerate() {
            *b = u8::try_from((idx * 7 + 3) & 0xff).unwrap_or(0);
        }
    }

    setup_handler(rig);
    let mut reply = [0_u8; MAX_FRAME];
    let n = rig
        .client_mut()
        .call(b"shm-check", Some(&mem), &mut reply, None)
        .map_err(|e| format!("ct02 call with mem failed: {e:?}"))?;
    check(
        &reply[..n] == b"shm-ok",
        "ct02 server should validate shared bytes",
    )?;

    let slice = rig
        .client_mut()
        .memory_mut(&mut mem)
        .map_err(|e| format!("ct02 post-call memory_mut failed: {e:?}"))?;
    slice[0] = 0xAA;
    check(
        slice[0] == 0xAA,
        "ct02 client retains writable mapping after call",
    )
}

/// `CT03`: Asynchronous `send`, server `take_queued`, `post` FIFO events, `take_event`, and `events_taken` Ack.
pub fn ct03_async_send_and_fifo_events<R: ConformanceRig>(rig: &mut R) -> ConformanceResult {
    rig.client_mut()
        .send(b"q1")
        .map_err(|e| format!("ct03 send q1 failed: {e:?}"))?;
    rig.client_mut()
        .send(b"q2")
        .map_err(|e| format!("ct03 send q2 failed: {e:?}"))?;
    rig.pump_io();

    let mut buf = [0_u8; MAX_FRAME];
    let n1 = rig
        .server_take_queued(&mut buf)
        .ok_or_else(|| "ct03 missing q1".to_owned())?;
    check(&buf[..n1] == b"q1", "ct03 q1 mismatch")?;
    let n2 = rig
        .server_take_queued(&mut buf)
        .ok_or_else(|| "ct03 missing q2".to_owned())?;
    check(&buf[..n2] == b"q2", "ct03 q2 mismatch")?;
    check(
        rig.server_take_queued(&mut buf).is_none(),
        "ct03 extra queued",
    )?;

    rig.server_post(b"e1")
        .map_err(|e| format!("ct03 post e1 failed: {e:?}"))?;
    rig.server_post(b"e2")
        .map_err(|e| format!("ct03 post e2 failed: {e:?}"))?;

    let dl = MonoTime::from_nanos(rig.now().as_nanos() + 100_000_000);
    let end = rig
        .client_mut()
        .wait(Some(dl))
        .map_err(|e| format!("ct03 wait failed: {e:?}"))?;
    check(end == WaitEnd::Events, "ct03 expected WaitEnd::Events")?;

    let e1 = rig
        .client_mut()
        .take_event(&mut buf)
        .ok_or_else(|| "ct03 missing e1".to_owned())?;
    check(&buf[..e1] == b"e1", "ct03 e1 mismatch")?;
    let e2 = rig
        .client_mut()
        .take_event(&mut buf)
        .ok_or_else(|| "ct03 missing e2".to_owned())?;
    check(&buf[..e2] == b"e2", "ct03 e2 mismatch")?;
    check(
        rig.client_mut().take_event(&mut buf).is_none(),
        "ct03 extra event",
    )?;

    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    rig.pump_io();
    check(
        rig.server_events_taken() == 2,
        "ct03 server should observe events_taken == 2 after Ack",
    )
}

/// `CT04`: Bounded client outbound queue returns `QueueFull` at `C_R` (`64`) without closing.
pub fn ct04_client_send_queue_full<R: ConformanceRig>(
    rig: &mut R,
    drain_and_ack: impl FnOnce(&mut R),
) -> ConformanceResult {
    for idx in 0..C_R {
        let payload = [u8::try_from(idx & 0xff).unwrap_or(0); 8];
        rig.client_mut()
            .send(&payload)
            .map_err(|e| format!("ct04 send {idx} failed: {e:?}"))?;
    }
    let full = rig.client_mut().send(b"overflow").err();
    check(
        full == Some(TransportError::QueueFull),
        "ct04 65th queued send must return QueueFull",
    )?;

    drain_and_ack(rig);
    rig.client_mut()
        .send(b"recovered")
        .map_err(|e| format!("ct04 post-drain send failed: {e:?}"))
}

/// `CT05`: Server event backpressure (`QueueFull`) clears once client calls `take_event` + `wait`.
pub fn ct05_server_event_backpressure<R: ConformanceRig>(
    rig: &mut R,
    cap: usize,
) -> ConformanceResult {
    for idx in 0..cap {
        let msg = [u8::try_from(idx & 0xff).unwrap_or(0); 4];
        rig.server_post(&msg)
            .map_err(|e| format!("ct05 post {idx} failed: {e:?}"))?;
    }
    check(
        rig.server_post(b"too-many").err() == Some(TransportError::QueueFull),
        "ct05 server post beyond cap must return QueueFull",
    )?;

    let mut buf = [0_u8; MAX_FRAME];
    let mut drained = 0_usize;
    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    while rig.client_mut().take_event(&mut buf).is_some() {
        drained += 1;
    }
    check(drained == cap, "ct05 client should take all posted events")?;

    let now = rig.now();
    let _ = rig.client_mut().wait(Some(now));
    rig.pump_io();
    rig.server_post(b"after-ack")
        .map_err(|e| format!("ct05 post after ack failed: {e:?}"))
}

/// `CT06`: `wait` returns `Events` when buffered, `Deadline` on elapsed timeout, `Idle` when non-blocking.
pub fn ct06_wait_outcomes<R: ConformanceRig>(
    rig: &mut R,
    expect_idle_on_none: bool,
) -> ConformanceResult {
    let past = rig.now();
    let dl = MonoTime::from_nanos(past.as_nanos() + 2_000_000);
    let end_dl = rig
        .client_mut()
        .wait(Some(dl))
        .map_err(|e| format!("ct06 wait deadline failed: {e:?}"))?;
    check(
        end_dl == WaitEnd::Deadline,
        "ct06 wait with no events should return Deadline",
    )?;

    if expect_idle_on_none {
        let end_idle = rig
            .client_mut()
            .wait(None)
            .map_err(|e| format!("ct06 wait idle failed: {e:?}"))?;
        check(
            end_idle == WaitEnd::Idle,
            "ct06 non-blocking channel wait(None) should return Idle",
        )?;
    }

    rig.server_post(b"ping-evt")
        .map_err(|e| format!("ct06 server_post failed: {e:?}"))?;
    let end_ev = rig
        .client_mut()
        .wait(Some(dl))
        .map_err(|e| format!("ct06 wait events failed: {e:?}"))?;
    check(end_ev == WaitEnd::Events, "ct06 wait should return Events")
}

/// `CT07`: Timeout in `call` returns `Timeout` and permanently marks connection closed.
pub fn ct07_call_timeout_closes<R: ConformanceRig>(rig: &mut R) -> ConformanceResult {
    let dl = MonoTime::from_nanos(rig.now().as_nanos() + 2_000_000);
    let mut reply = [0_u8; MAX_FRAME];
    let err = rig
        .client_mut()
        .call(b"no-reply", None, &mut reply, Some(dl))
        .err();
    check(
        err == Some(TransportError::Timeout),
        "ct07 call without reply should return Timeout",
    )?;

    check(
        rig.client_mut()
            .call(b"after", None, &mut reply, None)
            .err()
            == Some(TransportError::Closed),
        "ct07 subsequent call must return Closed",
    )?;
    check(
        rig.client_mut().send(b"after").err() == Some(TransportError::Closed),
        "ct07 subsequent send must return Closed",
    )?;
    check(
        rig.client_mut().wait(None).err() == Some(TransportError::Closed),
        "ct07 subsequent wait must return Closed",
    )
}

/// `CT08`: Oversized outbound frames (`> MAX_FRAME`) return `TooLarge` without corrupting stream.
pub fn ct08_frame_bounds<R: ConformanceRig>(
    rig: &mut R,
    setup_echo: impl FnOnce(&mut R),
) -> ConformanceResult {
    let oversized = [0x42_u8; MAX_FRAME + 1];
    check(
        rig.client_mut().send(&oversized).err() == Some(TransportError::TooLarge),
        "ct08 oversized send must return TooLarge",
    )?;
    let mut reply = [0_u8; MAX_FRAME];
    check(
        rig.client_mut()
            .call(&oversized, None, &mut reply, None)
            .err()
            == Some(TransportError::TooLarge),
        "ct08 oversized call must return TooLarge",
    )?;

    setup_echo(rig);
    let exact = [0x7A_u8; MAX_FRAME];
    let n = rig
        .client_mut()
        .call(&exact, None, &mut reply, None)
        .map_err(|e| format!("ct08 MAX_FRAME call failed: {e:?}"))?;
    check(n == 2 && &reply[..2] == b"ok", "ct08 follow-up call failed")
}

/// `CT09`: Peer close preserves buffered events for `take_event`, then reports `Closed`.
pub fn ct09_peer_close_drains_then_closed<R: ConformanceRig>(rig: &mut R) -> ConformanceResult {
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
        .ok_or_else(|| "ct09 missing ev1".to_owned())?;
    check(&buf[..n1] == b"ev-before-close-1", "ct09 ev1 mismatch")?;
    let n2 = rig
        .client_mut()
        .take_event(&mut buf)
        .ok_or_else(|| "ct09 missing ev2".to_owned())?;
    check(&buf[..n2] == b"ev-before-close-2", "ct09 ev2 mismatch")?;

    check(
        rig.client_mut().wait(None).err() == Some(TransportError::Closed),
        "ct09 wait after drain + close must return Closed",
    )?;
    check(
        rig.client_mut().send(b"after-close").err() == Some(TransportError::Closed),
        "ct09 send after close must return Closed",
    )
}

/// `CT10` (Channel): Closing disables further memory creation and `MAX_FRAME` edge works.
pub fn ct10_channel_edge_checks(rig: &mut ChannelRig) -> ConformanceResult {
    let max = [0x11_u8; MAX_FRAME];
    rig.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME];
        if let Some((n, None)) = srv.take_call(&mut buf)
            && n == MAX_FRAME
        {
            let _ = srv.reply(b"max-ok");
        }
    });
    let mut rep = [0_u8; MAX_FRAME];
    let n = rig
        .client_mut()
        .call(&max, None, &mut rep, None)
        .map_err(|e| format!("ct10 channel max frame failed: {e:?}"))?;
    check(&rep[..n] == b"max-ok", "ct10 channel max-ok mismatch")?;

    rig.server_close();
    check(
        rig.client_mut().wait(None).err() == Some(TransportError::Closed),
        "ct10 channel wait after close should return Closed",
    )?;
    check(
        rig.client_mut().create_memory(64).err() == Some(TransportError::Closed),
        "ct10 channel create_memory after close should return Closed",
    )
}

/// `CT10` (Host): Cancel frame dispatch during `call`, plus malformed server header rejection.
pub fn ct10_host_wire_checks(rig: &mut HostPipeRig) -> ConformanceResult {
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
        .map_err(|e| format!("ct10 cancel call failed: {e:?}"))?;
    check(
        &rep[..n] == b"after-cancel",
        "ct10 reply after cancel mismatch",
    )?;
    check(
        cancelled_scope.load(Ordering::Relaxed) == 0x1234_5678,
        "ct10 cancel handler did not receive exact scope",
    )?;

    let mut bad_rig = HostPipeRig::with_event_cap(C_E)?;
    bad_rig.set_step_hook(|srv| {
        let mut buf = [0_u8; MAX_FRAME];
        if srv.take_call(&mut buf).is_some() {
            let _ = srv.send_raw_header(99, 0, 0, &[]);
        }
    });
    let err = bad_rig
        .client_mut()
        .call(b"bad", None, &mut rep, None)
        .err();
    check(
        err == Some(TransportError::Closed),
        "ct10 malformed wire header must close connection cleanly",
    )
}
