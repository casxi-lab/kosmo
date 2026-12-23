//! Safe server-side host transport (`AF_UNIX` `SOCK_STREAM` + `SCM_RIGHTS` +
//! `rustix::event::poll`) implementing [`SessionTransport`] and [`ServerHost`].

use core::mem::MaybeUninit;
use std::collections::{BTreeMap, VecDeque};
use std::io::{Error, ErrorKind, IoSliceMut, Read, Result};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};

use kosmo_proto::{C_R, MAX_FRAME_V2, SessionQuotas};
use kosmo_server::{
    Accepted, Call, ConnId, CopyFault, CopySource, HostPartsMut, PeerId, PolicyTable, ServerHost,
    ServerWaitEnd, SessionTransport, StopError, StopId, StopPort, StopProgress, StopRejected,
    StopReport, StopRequest, StopScope, TransportError,
};
use kosmo_types::{HidUsage, MonoTime};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendFlags, recvmsg, send,
};

use crate::host::{
    DEFAULT_STOP_CAPACITY, DisplayDeviceConfig, HeadlessDisplayDevice, HeadlessInputDevice,
    INBOUND_QUEUED_CAPACITY, OUTBOUND_EVENT_CAPACITY,
};
use crate::host_copy::copy_rows;
use crate::host_mmap::ReadOnlyMapping;

/// Wire transport header length (`[kind: u8, flags: u8, len: u16, count: u64]`).
pub const TRANSPORT_HEADER_LEN: usize = 12;

/// Client -> Server: synchronous call frame (optionally with 1 `SCM_RIGHTS` FD).
const KIND_CALL: u8 = 1;
/// Client -> Server: queued request frame.
const KIND_QUEUED: u8 = 2;
/// Client -> Server: count-only read-cursor acknowledgement (`events_taken`).
const KIND_CLIENT_ACK: u8 = 3;
/// Server -> Client: synchronous reply frame.
const KIND_REPLY: u8 = 4;
/// Server -> Client: outbound event frame.
const KIND_EVENT: u8 = 5;
/// Server -> Client: count-only request acknowledgement (`requests_taken`).
const KIND_SERVER_ACK: u8 = 6;
/// Server -> Client: transport-level session cancel notification.
const KIND_CANCEL: u8 = 7;

/// Wire scope code for [`StopScope::FocusedJobs`].
const STOP_SCOPE_FOCUSED_JOBS: u32 = 1;

fn stop_scope_code(scope: StopScope) -> u32 {
    match scope {
        StopScope::FocusedJobs => STOP_SCOPE_FOCUSED_JOBS,
        _ => STOP_SCOPE_FOCUSED_JOBS,
    }
}

#[derive(Debug, Default)]
struct HostCancelBridge {
    peer_to_conn: BTreeMap<PeerId, ConnId>,
    conn_to_peer: BTreeMap<ConnId, PeerId>,
    pending_cancels: VecDeque<(ConnId, u32)>,
}

/// Host [`StopPort`] paired with [`HostServerTransport`] that translates stop
/// requests into transport-level `KIND_CANCEL` notifications for the target
/// peer's active connection.
#[derive(Debug)]
pub struct HostStopPort {
    bridge: Arc<Mutex<HostCancelBridge>>,
    capacity: usize,
    next_id: u64,
    reports: VecDeque<StopReport>,
}

impl HostStopPort {
    fn from_bridge(bridge: Arc<Mutex<HostCancelBridge>>, capacity: usize) -> Self {
        Self {
            bridge,
            capacity,
            next_id: 1,
            reports: VecDeque::new(),
        }
    }

    /// Reserved request capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Whether any [`StopReport`] is queued for [`StopPort::take_reports`].
    pub fn has_pending_reports(&self) -> bool {
        !self.reports.is_empty()
    }
}

impl StopPort for HostStopPort {
    fn request(&mut self, req: StopRequest) -> core::result::Result<StopId, StopError> {
        if self.reports.len() >= self.capacity {
            return Err(StopError::Full);
        }
        let mut bridge = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
        let id = StopId(self.next_id);
        let progress = if let Some(&conn) = bridge.peer_to_conn.get(&req.peer) {
            if bridge.pending_cancels.len() >= self.capacity {
                return Err(StopError::Full);
            }
            bridge
                .pending_cancels
                .push_back((conn, stop_scope_code(req.scope)));
            StopProgress::Accepted
        } else {
            StopProgress::Rejected(StopRejected::UnknownPeer)
        };
        drop(bridge);
        self.next_id = self.next_id.saturating_add(1);
        self.reports.push_back(StopReport { id, progress });
        Ok(id)
    }

    fn take_reports(&mut self, out: &mut Vec<StopReport>) -> usize {
        let mut count = 0;
        while let Some(report) = self.reports.pop_front() {
            out.push(report);
            count += 1;
        }
        count
    }
}

/// Header flag bit indicating an attached `SCM_RIGHTS` descriptor on `KIND_CALL`.
const FLAG_HAS_FD: u8 = 1;

/// Maximum `PeerId` pairs pre-authorized in [`host_policy_table`].
pub const DEFAULT_HOST_MAX_PEERS: u64 = 1024;

/// Builds a [`PolicyTable`] matching the dynamic `PeerId` encoding assigned by
/// [`HostServerTransport`] (`seq << 1` for applications, `(seq << 1) | 1` for
/// the shell socket).
pub fn host_policy_table(quotas: SessionQuotas, max_peers: u64) -> PolicyTable {
    let mut table = PolicyTable::new(quotas);
    for seq in 1..=max_peers {
        table.insert(
            PeerId(seq << 1),
            kosmo_proto::SessionRole::APPLICATION,
            None,
        );
        table.insert(
            PeerId((seq << 1) | 1),
            kosmo_proto::SessionRole::SHELL,
            None,
        );
    }
    table
}

#[derive(Debug, Default)]
struct MappingAccounting {
    live_count: usize,
    live_bytes: usize,
    dropped_count: u64,
}

/// Client-attached read-only shared memory handle carried over [`HostServerTransport`].
#[derive(Debug)]
pub struct HostMemory {
    mapping: ReadOnlyMapping,
    accounting: Option<Arc<Mutex<MappingAccounting>>>,
}

impl HostMemory {
    fn tracked(mapping: ReadOnlyMapping, accounting: Arc<Mutex<MappingAccounting>>) -> Self {
        let len = mapping.len();
        {
            let mut acc = accounting.lock().unwrap_or_else(|e| e.into_inner());
            acc.live_count = acc.live_count.saturating_add(1);
            acc.live_bytes = acc.live_bytes.saturating_add(len);
        }
        Self {
            mapping,
            accounting: Some(accounting),
        }
    }

    /// Mapped byte length of the shared memory object.
    pub const fn len(&self) -> usize {
        self.mapping.len()
    }

    /// Whether the mapping has zero length.
    pub const fn is_empty(&self) -> bool {
        self.mapping.is_empty()
    }

    pub(crate) const fn mapping(&self) -> &ReadOnlyMapping {
        &self.mapping
    }
}

impl Drop for HostMemory {
    fn drop(&mut self) {
        if let Some(accounting) = &self.accounting {
            let mut acc = accounting.lock().unwrap_or_else(|e| e.into_inner());
            acc.live_count = acc.live_count.saturating_sub(1);
            acc.live_bytes = acc.live_bytes.saturating_sub(self.mapping.len());
            acc.dropped_count = acc.dropped_count.saturating_add(1);
        }
    }
}

/// Cross-thread wake-up handle backed by the writing end of a local socket pair.
///
/// The server has a single blocking wait, so another thread, such as the window
/// thread of the nested backend, ends it by writing one byte to this end; see
/// "Host transport" in `docs/architecture.md`.
#[derive(Clone, Debug)]
pub struct WakeHandle {
    writer: Arc<UnixStream>,
}

impl WakeHandle {
    /// Wakes a blocked [`HostServerHost::wait`] call.
    pub fn wake(&self) {
        let _ = send(&*self.writer, &[1_u8], send_flags());
    }
}

/// Unlinks the application socket (`socket_path`) and companion shell socket
/// (`<socket_path>.shell`), ignoring missing-file errors.
pub fn unlink_socket_pair(socket_path: &str) {
    let _ = rustix::fs::unlink(socket_path);
    let shell_path = format!("{socket_path}.shell");
    let _ = rustix::fs::unlink(shell_path.as_str());
}

/// RAII guard that unlinks a server's Unix socket pair (and optional extra
/// socket paths) on drop.
#[derive(Debug)]
pub struct SocketGuard {
    paths: Vec<String>,
}

impl SocketGuard {
    /// Tracks `socket_path` and `<socket_path>.shell` for cleanup on drop.
    pub fn new(socket_path: impl Into<String>) -> Self {
        let primary = socket_path.into();
        let shell = format!("{primary}.shell");
        Self {
            paths: vec![primary, shell],
        }
    }

    /// Tracks `socket_path`, `<socket_path>.shell`, and one additional socket path.
    pub fn with_extra(socket_path: impl Into<String>, extra: impl Into<String>) -> Self {
        let mut guard = Self::new(socket_path);
        guard.paths.push(extra.into());
        guard
    }

    /// Immediately unlinks every tracked path, ignoring errors.
    pub fn unlink_now(&self) {
        for path in &self.paths {
            let _ = rustix::fs::unlink(path.as_str());
        }
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        self.unlink_now();
    }
}

struct PendingFd {
    chunk_start: u64,
    chunk_end: u64,
    fd: OwnedFd,
}

struct HostConnState {
    stream: UnixStream,
    read_buf: Vec<u8>,
    bytes_received: u64,
    bytes_parsed: u64,
    pending_fds: VecDeque<PendingFd>,
    inbound_calls: VecDeque<(Vec<u8>, Option<HostMemory>)>,
    inbound_queued: VecDeque<Vec<u8>>,
    events_taken: u64,
    requests_taken: u64,
    requests_taken_dirty: bool,
    outbound_reply: Option<Vec<u8>>,
    events_before_reply: usize,
    outbound_events: VecDeque<Vec<u8>>,
    outbound_cancels: VecDeque<u32>,
    outbound_ack: bool,
    write_buf: Vec<u8>,
    write_offset: usize,
    peer_closed: bool,
    server_closed: bool,
    ended_reported: bool,
}

impl HostConnState {
    fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            read_buf: Vec::new(),
            bytes_received: 0,
            bytes_parsed: 0,
            pending_fds: VecDeque::new(),
            inbound_calls: VecDeque::new(),
            inbound_queued: VecDeque::new(),
            events_taken: 0,
            requests_taken: 0,
            requests_taken_dirty: false,
            outbound_reply: None,
            events_before_reply: 0,
            outbound_events: VecDeque::new(),
            outbound_cancels: VecDeque::new(),
            outbound_ack: false,
            write_buf: Vec::new(),
            write_offset: 0,
            peer_closed: false,
            server_closed: false,
            ended_reported: false,
        }
    }

    fn has_pending_write(&self) -> bool {
        self.write_offset < self.write_buf.len()
            || self.outbound_reply.is_some()
            || !self.outbound_events.is_empty()
            || !self.outbound_cancels.is_empty()
            || self.outbound_ack
            || self.requests_taken_dirty
    }

    fn clear_inbound(&mut self) {
        self.read_buf.clear();
        self.pending_fds.clear();
        self.inbound_calls.clear();
        self.inbound_queued.clear();
    }

    fn enqueue_cancel(
        &mut self,
        scope: u32,
        capacity: usize,
    ) -> core::result::Result<(), TransportError> {
        if self.server_closed || self.peer_closed {
            return Err(TransportError::Closed);
        }
        if self.outbound_cancels.len() >= capacity {
            return Err(TransportError::QueueFull);
        }
        self.outbound_cancels.push_back(scope);
        Ok(())
    }
}

/// Server-side host [`SessionTransport`] listening on `<socket_path>` for
/// applications and `<socket_path>.shell` for the privileged shell.
pub struct HostServerTransport {
    app_listener: UnixListener,
    shell_listener: UnixListener,
    wake_read: UnixStream,
    wake_write: Arc<UnixStream>,
    inbound_queued_capacity: usize,
    outbound_event_capacity: usize,
    outbound_cancel_capacity: usize,
    accepts: VecDeque<Accepted>,
    ended: VecDeque<ConnId>,
    conns: BTreeMap<ConnId, HostConnState>,
    cancel_bridge: Arc<Mutex<HostCancelBridge>>,
    mapping_accounting: Arc<Mutex<MappingAccounting>>,
    next_conn_id: u64,
    next_peer_seq: u64,
    total_inbound_msgs: u64,
    total_requests_taken: u64,
    total_events_posted: u64,
}

impl HostServerTransport {
    /// Binds non-blocking application (`socket_path`) and shell
    /// (`<socket_path>.shell`) Unix stream listeners.
    pub fn bind(socket_path: &str) -> Result<Self> {
        let app_listener = UnixListener::bind(socket_path)?;
        app_listener.set_nonblocking(true)?;
        let shell_path = format!("{socket_path}.shell");
        let shell_listener = UnixListener::bind(&shell_path)?;
        shell_listener.set_nonblocking(true)?;
        let (wake_read, wake_write) = UnixStream::pair()?;
        wake_read.set_nonblocking(true)?;
        wake_write.set_nonblocking(true)?;
        configure_nosigpipe(&wake_write);
        Ok(Self {
            app_listener,
            shell_listener,
            wake_read,
            wake_write: Arc::new(wake_write),
            inbound_queued_capacity: INBOUND_QUEUED_CAPACITY,
            outbound_event_capacity: OUTBOUND_EVENT_CAPACITY,
            outbound_cancel_capacity: DEFAULT_STOP_CAPACITY,
            accepts: VecDeque::new(),
            ended: VecDeque::new(),
            conns: BTreeMap::new(),
            cancel_bridge: Arc::new(Mutex::new(HostCancelBridge::default())),
            mapping_accounting: Arc::new(Mutex::new(MappingAccounting::default())),
            next_conn_id: 1,
            next_peer_seq: 1,
            total_inbound_msgs: 0,
            total_requests_taken: 0,
            total_events_posted: 0,
        })
    }

    /// Returns a cloneable cross-thread wake-up handle.
    pub fn wake_handle(&self) -> WakeHandle {
        WakeHandle {
            writer: Arc::clone(&self.wake_write),
        }
    }

    /// Creates a [`HostStopPort`] wired to this transport with
    /// [`DEFAULT_STOP_CAPACITY`].
    pub fn stop_port(&self) -> HostStopPort {
        self.stop_port_with_capacity(DEFAULT_STOP_CAPACITY)
    }

    /// Creates a [`HostStopPort`] wired to this transport with `capacity`
    /// reserved control slots.
    pub fn stop_port_with_capacity(&self, capacity: usize) -> HostStopPort {
        HostStopPort::from_bridge(Arc::clone(&self.cancel_bridge), capacity)
    }

    fn register_cancel_peer(&self, peer: PeerId, conn: ConnId) {
        let mut bridge = self.cancel_bridge.lock().unwrap_or_else(|e| e.into_inner());
        bridge.peer_to_conn.insert(peer, conn);
        bridge.conn_to_peer.insert(conn, peer);
    }

    fn unregister_cancel_conn(&self, conn: ConnId) {
        let mut bridge = self.cancel_bridge.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(peer) = bridge.conn_to_peer.remove(&conn) {
            bridge.peer_to_conn.remove(&peer);
        }
    }

    fn drain_pending_cancels(&mut self) {
        let pending: Vec<(ConnId, u32)> = {
            let mut bridge = self.cancel_bridge.lock().unwrap_or_else(|e| e.into_inner());
            bridge.pending_cancels.drain(..).collect()
        };
        for (conn, scope) in pending {
            let _ = self.send_cancel(conn, scope);
        }
    }

    /// Cumulative client transport messages (`Call | Queued | Ack`) parsed
    /// across all connections.
    pub const fn total_inbound_msgs(&self) -> u64 {
        self.total_inbound_msgs
    }

    /// Cumulative request frames popped by [`SessionTransport::take_call`] and
    /// [`SessionTransport::take_queued`].
    pub const fn total_requests_taken(&self) -> u64 {
        self.total_requests_taken
    }

    /// Cumulative outbound event frames accepted by [`SessionTransport::post`].
    pub const fn total_events_posted(&self) -> u64 {
        self.total_events_posted
    }

    /// Number of connection entries currently held by this transport.
    pub fn live_connection_count(&self) -> usize {
        self.conns.len()
    }

    /// Total queued ancillary file descriptors awaiting parsing across all connections.
    pub fn pending_fd_count(&self) -> usize {
        self.conns.values().map(|c| c.pending_fds.len()).sum()
    }

    /// Total mapped shared-memory handles still sitting in unread inbound call queues.
    pub fn inbound_memory_count(&self) -> usize {
        self.conns
            .values()
            .flat_map(|c| c.inbound_calls.iter())
            .filter(|(_, mem)| mem.is_some())
            .count()
    }

    /// Number of currently live read-only shared-memory mappings created by this transport.
    pub fn active_mapping_count(&self) -> usize {
        self.mapping_accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_count
    }

    /// Total mapped bytes across all currently live shared-memory mappings of this transport.
    pub fn active_mapped_bytes(&self) -> usize {
        self.mapping_accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_bytes
    }

    /// Cumulative number of shared-memory mappings created by this transport that have been dropped.
    pub fn dropped_mapping_count(&self) -> u64 {
        self.mapping_accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dropped_count
    }

    /// Enqueues a bounded transport-level cancel notification on `conn`.
    pub fn send_cancel(
        &mut self,
        conn: ConnId,
        scope: u32,
    ) -> core::result::Result<(), TransportError> {
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        c.enqueue_cancel(scope, self.outbound_cancel_capacity)
    }

    /// Non-blockingly accepts new clients, drains inbound client bytes into
    /// bounded per-connection queues, and flushes pending outbound frames.
    pub fn poll_nonblocking(&mut self) -> Result<()> {
        self.drain_pending_cancels();
        self.drain_wake_pipe();
        self.accept_all();
        self.drain_all_inbound();
        self.flush_all();
        Ok(())
    }

    /// Drains inbound socket buffers without dispatching frames to the server
    /// loop, keeping kernel socket buffers clear while waiting between steps.
    pub fn drain_inbound(&mut self) {
        self.drain_wake_pipe();
        self.accept_all();
        self.drain_all_inbound();
        self.flush_all();
    }

    /// Polls all transport descriptors (and an optional extra descriptor such as
    /// the step-mode control socket) up to `timeout_ns` (`None` blocks until
    /// ready), then services I/O and returns whether the extra descriptor fired.
    pub fn poll_with_extra(
        &mut self,
        extra: Option<BorrowedFd<'_>>,
        timeout_ns: Option<u64>,
    ) -> Result<bool> {
        self.flush_all();
        let conn_ids: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(_, c)| !c.peer_closed && (!c.server_closed || c.has_pending_write()))
            .map(|(&id, _)| id)
            .collect();

        let extra_fired = {
            let mut fds = Vec::with_capacity(3 + conn_ids.len() + usize::from(extra.is_some()));
            if let Some(ref fd) = extra {
                fds.push(PollFd::new(fd, PollFlags::IN));
            }
            fds.push(PollFd::new(&self.app_listener, PollFlags::IN));
            fds.push(PollFd::new(&self.shell_listener, PollFlags::IN));
            fds.push(PollFd::new(&self.wake_read, PollFlags::IN));
            for id in &conn_ids {
                if let Some(c) = self.conns.get(id) {
                    let mut flags = if c.server_closed {
                        PollFlags::empty()
                    } else {
                        PollFlags::IN
                    };
                    if c.has_pending_write() {
                        flags |= PollFlags::OUT;
                    }
                    fds.push(PollFd::new(&c.stream, flags));
                }
            }
            let ts = timeout_ns.map(|ns| Timespec {
                tv_sec: i64::try_from(ns / 1_000_000_000).unwrap_or(i64::MAX),
                tv_nsec: i64::try_from(ns % 1_000_000_000).unwrap_or(999_999_999),
            });
            loop {
                match poll(&mut fds, ts.as_ref()) {
                    Ok(_) => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(Error::from(e)),
                }
            }
            extra.is_some() && fds.first().is_some_and(|p| !p.revents().is_empty())
        };

        self.drain_inbound();
        Ok(extra_fired)
    }

    /// Flushes all pending outbound frames and drops fully-drained closed
    /// connections.
    pub fn flush_all(&mut self) {
        self.drain_pending_cancels();
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        for id in ids {
            let mut remove = false;
            let mut closed = false;
            if let Some(c) = self.conns.get_mut(&id) {
                if c.requests_taken_dirty
                    && c.outbound_reply.is_none()
                    && c.outbound_events.is_empty()
                    && c.outbound_cancels.is_empty()
                {
                    c.outbound_ack = true;
                    c.requests_taken_dirty = false;
                }
                flush_conn_writes(c);
                if c.peer_closed && !c.server_closed && !c.ended_reported {
                    c.ended_reported = true;
                    self.ended.push_back(id);
                }
                closed = c.peer_closed || c.server_closed;
                if (c.server_closed && !c.has_pending_write()) || c.peer_closed {
                    remove = c.server_closed || c.ended_reported;
                }
            }
            if closed {
                self.unregister_cancel_conn(id);
            }
            if remove {
                self.conns.remove(&id);
            }
        }
    }

    fn drain_wake_pipe(&mut self) {
        let mut buf = [0_u8; 64];
        loop {
            match self.wake_read.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    fn accept_all(&mut self) {
        self.accept_from(false);
        self.accept_from(true);
    }

    fn accept_from(&mut self, is_shell: bool) {
        let listener = if is_shell {
            &self.shell_listener
        } else {
            &self.app_listener
        };
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    configure_nosigpipe(&stream);
                    let conn = ConnId(self.next_conn_id);
                    self.next_conn_id = self.next_conn_id.saturating_add(1);
                    let seq = self.next_peer_seq;
                    self.next_peer_seq = self.next_peer_seq.saturating_add(1);
                    let peer = PeerId((seq << 1) | u64::from(is_shell));
                    self.conns.insert(conn, HostConnState::new(stream));
                    self.register_cancel_peer(peer, conn);
                    self.accepts.push_back(Accepted { conn, peer });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    fn drain_all_inbound(&mut self) {
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        for id in ids {
            let Some(c) = self.conns.get_mut(&id) else {
                continue;
            };
            if c.server_closed || c.peer_closed {
                continue;
            }
            let newly_parsed = read_and_parse_conn(
                c,
                self.inbound_queued_capacity,
                Some(&self.mapping_accounting),
            );
            self.total_inbound_msgs = self.total_inbound_msgs.saturating_add(newly_parsed);
            if c.peer_closed && !c.ended_reported {
                c.ended_reported = true;
                self.ended.push_back(id);
                self.unregister_cancel_conn(id);
            }
        }
    }

    /// Whether any accepted connections, peer disconnects, queued cancel
    /// notifications, or inbound requests are waiting for [`kosmo_server::ServerLoop`].
    pub fn has_pending_server_work(&self) -> bool {
        let has_pending_cancels = !self
            .cancel_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_cancels
            .is_empty();
        has_pending_cancels
            || !self.accepts.is_empty()
            || !self.ended.is_empty()
            || self.conns.values().any(|c| {
                !c.server_closed && (!c.inbound_calls.is_empty() || !c.inbound_queued.is_empty())
            })
    }
}

impl SessionTransport for HostServerTransport {
    type Memory = HostMemory;

    fn accept(&mut self) -> Option<Accepted> {
        self.accepts.pop_front()
    }

    fn take_call(&mut self, conn: ConnId, out: &mut [u8]) -> Option<Call<Self::Memory>> {
        let c = self.conns.get_mut(&conn)?;
        if c.server_closed {
            return None;
        }
        while let Some((frame, mem)) = c.inbound_calls.pop_front() {
            if frame.len() > MAX_FRAME_V2 || frame.len() > out.len() {
                drop(mem);
                continue;
            }
            if let Some(dst) = out.get_mut(..frame.len()) {
                dst.copy_from_slice(&frame);
                c.requests_taken = c.requests_taken.saturating_add(1);
                c.requests_taken_dirty = true;
                self.total_requests_taken = self.total_requests_taken.saturating_add(1);
                return Some(Call {
                    len: frame.len(),
                    memory: mem,
                });
            }
        }
        None
    }

    fn take_queued(&mut self, conn: ConnId, out: &mut [u8]) -> Option<usize> {
        let c = self.conns.get_mut(&conn)?;
        if c.server_closed {
            return None;
        }
        while let Some(frame) = c.inbound_queued.pop_front() {
            if frame.len() > MAX_FRAME_V2 || frame.len() > out.len() {
                continue;
            }
            if let Some(dst) = out.get_mut(..frame.len()) {
                dst.copy_from_slice(&frame);
                c.requests_taken = c.requests_taken.saturating_add(1);
                c.requests_taken_dirty = true;
                self.total_requests_taken = self.total_requests_taken.saturating_add(1);
                return Some(frame.len());
            }
        }
        None
    }

    fn reply(&mut self, conn: ConnId, frame: &[u8]) -> core::result::Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.server_closed || c.peer_closed {
            return Err(TransportError::Closed);
        }
        if c.outbound_reply.is_some() {
            return Err(TransportError::QueueFull);
        }
        c.events_before_reply = c.outbound_events.len();
        c.outbound_reply = Some(frame.to_vec());
        flush_conn_writes(c);
        Ok(())
    }

    fn post(&mut self, conn: ConnId, frame: &[u8]) -> core::result::Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let c = self
            .conns
            .get_mut(&conn)
            .ok_or(TransportError::UnknownConn)?;
        if c.server_closed || c.peer_closed {
            return Err(TransportError::Closed);
        }
        if c.outbound_events.len() >= self.outbound_event_capacity {
            return Err(TransportError::QueueFull);
        }
        c.outbound_events.push_back(frame.to_vec());
        self.total_events_posted = self.total_events_posted.saturating_add(1);
        flush_conn_writes(c);
        Ok(())
    }

    fn events_taken(&self, conn: ConnId) -> u64 {
        self.conns.get(&conn).map_or(0, |c| c.events_taken)
    }

    fn close(&mut self, conn: ConnId) {
        self.unregister_cancel_conn(conn);
        let mut remove = false;
        if let Some(c) = self.conns.get_mut(&conn) {
            c.server_closed = true;
            c.clear_inbound();
            flush_conn_writes(c);
            remove = !c.has_pending_write() || c.peer_closed;
        }
        if remove {
            self.conns.remove(&conn);
        }
    }

    fn ended(&mut self) -> Option<ConnId> {
        self.ended.pop_front()
    }

    fn copy_rows(
        &self,
        mem: &Self::Memory,
        src: CopySource,
        dst: &mut [u8],
        dst_stride: u32,
    ) -> core::result::Result<(), CopyFault> {
        copy_rows(mem.mapping(), src, dst, dst_stride)
    }

    fn drop_memory(&mut self, mem: Self::Memory) {
        drop(mem);
    }
}

fn configure_nosigpipe(_stream: &UnixStream) {
    #[cfg(target_os = "macos")]
    {
        let _ = rustix::net::sockopt::set_socket_nosigpipe(_stream, true);
    }
}

const fn send_flags() -> SendFlags {
    #[cfg(target_os = "linux")]
    {
        SendFlags::NOSIGNAL.union(SendFlags::DONTWAIT)
    }
    #[cfg(not(target_os = "linux"))]
    {
        SendFlags::DONTWAIT
    }
}

fn read_and_parse_conn(
    c: &mut HostConnState,
    inbound_queued_capacity: usize,
    mapping_accounting: Option<&Arc<Mutex<MappingAccounting>>>,
) -> u64 {
    let mut parsed_count = 0_u64;
    let mut buf = [0_u8; 4096];
    let mut cmsg_space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4)) + 16];

    loop {
        let mut iov = [IoSliceMut::new(&mut buf)];
        let mut ancillary = RecvAncillaryBuffer::new(&mut cmsg_space);
        match recvmsg(&c.stream, &mut iov, &mut ancillary, RecvFlags::empty()) {
            Ok(msg) => {
                if msg.flags.contains(ReturnFlags::CTRUNC) {
                    for item in ancillary.drain() {
                        drop(item);
                    }
                    c.peer_closed = true;
                    c.clear_inbound();
                    return parsed_count;
                }
                if msg.bytes == 0 {
                    for item in ancillary.drain() {
                        drop(item);
                    }
                    c.peer_closed = true;
                    break;
                }
                let chunk_start = c.bytes_received;
                if let Some(chunk) = buf.get(..msg.bytes) {
                    c.read_buf.extend_from_slice(chunk);
                    c.bytes_received = c
                        .bytes_received
                        .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
                }
                let chunk_end = c.bytes_received;
                for item in ancillary.drain() {
                    if let RecvAncillaryMessage::ScmRights(fds) = item {
                        for fd in fds {
                            c.pending_fds.push_back(PendingFd {
                                chunk_start,
                                chunk_end,
                                fd,
                            });
                        }
                    }
                }
            }
            Err(e) if e == rustix::io::Errno::AGAIN => break,
            Err(e) if e == rustix::io::Errno::INTR => continue,
            Err(_) => {
                c.peer_closed = true;
                break;
            }
        }
    }

    while c.read_buf.len() >= TRANSPORT_HEADER_LEN {
        let Some(hdr) = c.read_buf.get(..TRANSPORT_HEADER_LEN) else {
            break;
        };
        let kind = hdr[0];
        let flags = hdr[1];
        let payload_len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
        let count = u64::from_le_bytes([
            hdr[4], hdr[5], hdr[6], hdr[7], hdr[8], hdr[9], hdr[10], hdr[11],
        ]);

        let valid_kind = matches!(kind, KIND_CALL | KIND_QUEUED | KIND_CLIENT_ACK);
        let valid_flags = match kind {
            KIND_CALL => flags <= FLAG_HAS_FD,
            KIND_QUEUED | KIND_CLIENT_ACK => flags == 0,
            _ => false,
        };
        let valid_len = match kind {
            KIND_CLIENT_ACK => payload_len == 0,
            _ => payload_len <= MAX_FRAME_V2,
        };
        if !valid_kind || !valid_flags || !valid_len {
            c.peer_closed = true;
            c.clear_inbound();
            break;
        }

        let total_len = TRANSPORT_HEADER_LEN + payload_len;
        if c.read_buf.len() < total_len {
            break;
        }

        let frame_start = c.bytes_parsed;
        let frame_end = frame_start.saturating_add(u64::try_from(total_len).unwrap_or(u64::MAX));
        if c.pending_fds
            .front()
            .is_some_and(|pfd| pfd.chunk_end <= frame_start)
        {
            c.peer_closed = true;
            c.clear_inbound();
            break;
        }

        let expects_fd = kind == KIND_CALL && flags == FLAG_HAS_FD;
        let mut frame_fds = Vec::new();
        if expects_fd {
            while let Some(front) = c.pending_fds.front() {
                if front.chunk_start < frame_end && frame_start < front.chunk_end {
                    if let Some(pfd) = c.pending_fds.pop_front() {
                        frame_fds.push(pfd.fd);
                    }
                } else {
                    break;
                }
            }
        }

        let payload = c.read_buf[TRANSPORT_HEADER_LEN..total_len].to_vec();
        c.read_buf.drain(..total_len);
        c.bytes_parsed = frame_end;
        c.events_taken = c.events_taken.max(count);
        parsed_count = parsed_count.saturating_add(1);

        match kind {
            KIND_CALL => {
                if c.inbound_calls.len().saturating_add(c.inbound_queued.len()) >= C_R {
                    c.peer_closed = true;
                    c.clear_inbound();
                    break;
                }
                if flags == FLAG_HAS_FD {
                    if frame_fds.len() != 1 {
                        c.peer_closed = true;
                        c.clear_inbound();
                        break;
                    }
                    let mem = frame_fds
                        .pop()
                        .and_then(|fd| ReadOnlyMapping::from_fd(fd, 1).ok())
                        .map(|mapping| match mapping_accounting {
                            Some(acc) => HostMemory::tracked(mapping, Arc::clone(acc)),
                            None => HostMemory {
                                mapping,
                                accounting: None,
                            },
                        });
                    c.inbound_calls.push_back((payload, mem));
                } else {
                    if !frame_fds.is_empty() {
                        c.peer_closed = true;
                        c.clear_inbound();
                        break;
                    }
                    c.inbound_calls.push_back((payload, None));
                }
            }
            KIND_QUEUED => {
                if !frame_fds.is_empty()
                    || c.inbound_calls.len().saturating_add(c.inbound_queued.len())
                        >= inbound_queued_capacity.min(C_R)
                {
                    c.peer_closed = true;
                    c.clear_inbound();
                    break;
                }
                c.inbound_queued.push_back(payload);
            }
            KIND_CLIENT_ACK if !frame_fds.is_empty() => {
                c.peer_closed = true;
                c.clear_inbound();
                break;
            }
            _ => {}
        }

        if c.pending_fds
            .front()
            .is_some_and(|pfd| pfd.chunk_end <= c.bytes_parsed)
        {
            c.peer_closed = true;
            c.clear_inbound();
            break;
        }
    }

    parsed_count
}

fn encode_transport_frame(kind: u8, count: u64, payload: &[u8], out: &mut Vec<u8>) {
    let len_u16 = u16::try_from(payload.len()).unwrap_or(u16::MAX);
    out.clear();
    out.reserve(TRANSPORT_HEADER_LEN + payload.len());
    out.push(kind);
    out.push(0);
    out.extend_from_slice(&len_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(payload);
}

fn prepare_next_write(c: &mut HostConnState) -> bool {
    if c.write_offset < c.write_buf.len() {
        return true;
    }
    c.write_buf.clear();
    c.write_offset = 0;
    if c.events_before_reply > 0 {
        if let Some(scope) = c.outbound_cancels.pop_front() {
            c.requests_taken_dirty = false;
            c.outbound_ack = false;
            encode_transport_frame(
                KIND_CANCEL,
                c.requests_taken,
                &scope.to_le_bytes(),
                &mut c.write_buf,
            );
            return true;
        }
        if let Some(event) = c.outbound_events.pop_front() {
            c.events_before_reply = c.events_before_reply.saturating_sub(1);
            c.requests_taken_dirty = false;
            c.outbound_ack = false;
            encode_transport_frame(KIND_EVENT, c.requests_taken, &event, &mut c.write_buf);
            return true;
        }
        c.events_before_reply = 0;
    }
    if let Some(reply) = c.outbound_reply.take() {
        c.requests_taken_dirty = false;
        c.outbound_ack = false;
        encode_transport_frame(KIND_REPLY, c.requests_taken, &reply, &mut c.write_buf);
        return true;
    }
    if let Some(scope) = c.outbound_cancels.pop_front() {
        c.requests_taken_dirty = false;
        c.outbound_ack = false;
        encode_transport_frame(
            KIND_CANCEL,
            c.requests_taken,
            &scope.to_le_bytes(),
            &mut c.write_buf,
        );
        return true;
    }
    if let Some(event) = c.outbound_events.pop_front() {
        c.requests_taken_dirty = false;
        c.outbound_ack = false;
        encode_transport_frame(KIND_EVENT, c.requests_taken, &event, &mut c.write_buf);
        return true;
    }
    if c.outbound_ack || c.requests_taken_dirty {
        c.requests_taken_dirty = false;
        c.outbound_ack = false;
        encode_transport_frame(KIND_SERVER_ACK, c.requests_taken, &[], &mut c.write_buf);
        return true;
    }
    false
}

fn flush_conn_writes(c: &mut HostConnState) {
    while prepare_next_write(c) {
        let Some(remaining) = c.write_buf.get(c.write_offset..) else {
            c.write_buf.clear();
            c.write_offset = 0;
            continue;
        };
        match send(&c.stream, remaining, send_flags()) {
            Ok(0) => {
                c.peer_closed = true;
                break;
            }
            Ok(n) => {
                c.write_offset = c.write_offset.saturating_add(n);
                if c.write_offset >= c.write_buf.len() {
                    c.write_buf.clear();
                    c.write_offset = 0;
                }
            }
            Err(e) if e == rustix::io::Errno::AGAIN => break,
            Err(e) if e == rustix::io::Errno::INTR => continue,
            Err(_) => {
                c.peer_closed = true;
                break;
            }
        }
    }
}

/// Server host port combining [`HeadlessDisplayDevice`], [`HeadlessInputDevice`],
/// [`HostServerTransport`], and [`HostStopPort`] for step-mode headless runs.
pub struct HostServerHost {
    now: MonoTime,
    displays: Vec<HeadlessDisplayDevice>,
    inputs: Vec<HeadlessInputDevice>,
    transport: HostServerTransport,
    stop_port: HostStopPort,
    step_mode: bool,
}

impl HostServerHost {
    /// Constructs a [`HostServerHost`] with one display configured by
    /// `display_config`, one default keyboard with `stop_key`, and a bound
    /// [`HostServerTransport`].
    pub fn with_display_config(
        display_config: DisplayDeviceConfig,
        stop_key: HidUsage,
        transport: HostServerTransport,
        step_mode: bool,
    ) -> Self {
        let stop_port = transport.stop_port();
        Self {
            now: MonoTime::ZERO,
            displays: vec![HeadlessDisplayDevice::new(display_config)],
            inputs: vec![HeadlessInputDevice::default_keyboard(stop_key)],
            transport,
            stop_port,
            step_mode,
        }
    }

    /// Advances the virtual clock monotonically to `target` and syncs displays.
    pub fn advance_now(&mut self, target: MonoTime) {
        if target > self.now {
            self.now = target;
        }
        for disp in &mut self.displays {
            disp.set_clock(self.now);
        }
    }

    /// Whether any port currently has pending work.
    pub fn has_pending_work(&self) -> bool {
        self.stop_port.has_pending_reports()
            || self
                .displays
                .iter()
                .any(HeadlessDisplayDevice::has_pending_events)
            || self
                .inputs
                .iter()
                .any(HeadlessInputDevice::has_pending_work)
            || self.transport.has_pending_server_work()
    }
}

impl ServerHost for HostServerHost {
    type Display = HeadlessDisplayDevice;
    type Input = HeadlessInputDevice;
    type Transport = HostServerTransport;
    type Stop = HostStopPort;

    fn now(&self) -> MonoTime {
        self.now
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd {
        let _ = self.transport.poll_nonblocking();
        if self.has_pending_work() {
            return ServerWaitEnd::Ready;
        }
        if self.step_mode {
            return match deadline {
                Some(_) => ServerWaitEnd::Deadline,
                None => ServerWaitEnd::Idle,
            };
        }
        let timeout_ns = deadline.map(|d| d.as_nanos().saturating_sub(self.now.as_nanos()));
        let _ = self.transport.poll_with_extra(None, timeout_ns);
        if self.has_pending_work() {
            ServerWaitEnd::Ready
        } else {
            match deadline {
                Some(_) => ServerWaitEnd::Deadline,
                None => ServerWaitEnd::Idle,
            }
        }
    }

    fn displays(&self) -> &[Self::Display] {
        &self.displays
    }

    fn displays_mut(&mut self) -> &mut [Self::Display] {
        &mut self.displays
    }

    fn inputs(&self) -> &[Self::Input] {
        &self.inputs
    }

    fn inputs_mut(&mut self) -> &mut [Self::Input] {
        &mut self.inputs
    }

    fn transport(&self) -> &Self::Transport {
        &self.transport
    }

    fn transport_mut(&mut self) -> &mut Self::Transport {
        &mut self.transport
    }

    fn stop_port(&self) -> &Self::Stop {
        &self.stop_port
    }

    fn stop_port_mut(&mut self) -> &mut Self::Stop {
        &mut self.stop_port
    }

    fn parts_mut(
        &mut self,
    ) -> HostPartsMut<'_, Self::Display, Self::Input, Self::Transport, Self::Stop> {
        HostPartsMut {
            displays: &mut self.displays,
            inputs: &mut self.inputs,
            transport: &mut self.transport,
            stop_port: &mut self.stop_port,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::IoSlice;
    use std::os::fd::AsFd;

    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, sendmsg};

    use super::*;

    fn encode_client_frame(kind: u8, flags: u8, payload: &[u8], count: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(TRANSPORT_HEADER_LEN + payload.len());
        out.push(kind);
        out.push(flags);
        out.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn send_with_fds(stream: &UnixStream, bytes: &[u8], fds: &[BorrowedFd<'_>]) {
        let iov = [IoSlice::new(bytes)];
        if fds.is_empty() {
            let mut empty = SendAncillaryBuffer::default();
            sendmsg(stream, &iov, &mut empty, SendFlags::empty()).unwrap();
            return;
        }
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
        let mut anc = SendAncillaryBuffer::new(&mut space);
        assert!(anc.push(SendAncillaryMessage::ScmRights(fds)));
        sendmsg(stream, &iov, &mut anc, SendFlags::empty()).unwrap();
    }

    #[test]
    fn pipelined_non_fd_and_fd_frames_associate_by_chunk_span() {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut conn = HostConnState::new(server);

        let (r1, _w1) = UnixStream::pair().unwrap();
        let (r2, _w2) = UnixStream::pair().unwrap();

        let q1 = encode_client_frame(KIND_QUEUED, 0, b"queued-first", 0);
        let c1 = encode_client_frame(KIND_CALL, FLAG_HAS_FD, b"call-fd-1", 0);
        let c2 = encode_client_frame(KIND_CALL, FLAG_HAS_FD, b"call-fd-2", 0);

        send_with_fds(&client, &q1, &[]);
        send_with_fds(&client, &c1, &[r1.as_fd()]);
        send_with_fds(&client, &c2, &[r2.as_fd()]);

        let parsed = read_and_parse_conn(&mut conn, C_R, None);
        assert_eq!(parsed, 3);
        assert!(!conn.peer_closed);
        assert_eq!(conn.inbound_queued.len(), 1);
        assert_eq!(conn.inbound_queued[0], b"queued-first");
        assert_eq!(conn.inbound_calls.len(), 2);
        assert_eq!(conn.inbound_calls[0].0, b"call-fd-1");
        assert_eq!(conn.inbound_calls[1].0, b"call-fd-2");
    }

    #[test]
    fn fd_attached_to_non_fd_frame_closes_connection() {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut conn = HostConnState::new(server);
        let (r1, _w1) = UnixStream::pair().unwrap();

        let q1 = encode_client_frame(KIND_QUEUED, 0, b"bad-queued", 0);
        send_with_fds(&client, &q1, &[r1.as_fd()]);

        let _ = read_and_parse_conn(&mut conn, C_R, None);
        assert!(conn.peer_closed);
        assert!(conn.inbound_queued.is_empty());
        assert!(conn.inbound_calls.is_empty());
    }

    #[test]
    fn flag_has_fd_with_zero_or_multiple_fds_closes_connection() {
        let (client1, server1) = UnixStream::pair().unwrap();
        server1.set_nonblocking(true).unwrap();
        let mut conn1 = HostConnState::new(server1);
        let missing_fd = encode_client_frame(KIND_CALL, FLAG_HAS_FD, b"missing", 0);
        send_with_fds(&client1, &missing_fd, &[]);
        let _ = read_and_parse_conn(&mut conn1, C_R, None);
        assert!(conn1.peer_closed);

        let (client2, server2) = UnixStream::pair().unwrap();
        server2.set_nonblocking(true).unwrap();
        let mut conn2 = HostConnState::new(server2);
        let (r1, _w1) = UnixStream::pair().unwrap();
        let (r2, _w2) = UnixStream::pair().unwrap();
        let two_fds = encode_client_frame(KIND_CALL, FLAG_HAS_FD, b"two", 0);
        send_with_fds(&client2, &two_fds, &[r1.as_fd(), r2.as_fd()]);
        let _ = read_and_parse_conn(&mut conn2, C_R, None);
        assert!(conn2.peer_closed);
    }

    #[test]
    fn inbound_calls_plus_queued_bounded_by_c_r() {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut conn = HostConnState::new(server);

        for i in 0..(C_R / 2) {
            let f = encode_client_frame(KIND_QUEUED, 0, &[u8::try_from(i).unwrap()], 0);
            send_with_fds(&client, &f, &[]);
        }
        for i in 0..(C_R - C_R / 2) {
            let f = encode_client_frame(KIND_CALL, 0, &[u8::try_from(i).unwrap()], 0);
            send_with_fds(&client, &f, &[]);
        }
        let parsed = read_and_parse_conn(&mut conn, C_R, None);
        assert_eq!(parsed, u64::try_from(C_R).unwrap());
        assert!(!conn.peer_closed);

        let extra = encode_client_frame(KIND_CALL, 0, b"overflow", 0);
        send_with_fds(&client, &extra, &[]);
        let _ = read_and_parse_conn(&mut conn, C_R, None);
        assert!(conn.peer_closed);
    }

    #[test]
    fn host_stop_port_accepts_live_peer_rejects_unknown_and_enforces_capacity() {
        let bridge = Arc::new(Mutex::new(HostCancelBridge::default()));
        let mut stop_port = HostStopPort::from_bridge(Arc::clone(&bridge), 2);

        // Unknown peer is rejected immediately.
        let id1 = stop_port
            .request(StopRequest {
                peer: PeerId(999),
                scope: StopScope::FocusedJobs,
            })
            .unwrap();
        let mut reports = Vec::new();
        assert_eq!(stop_port.take_reports(&mut reports), 1);
        assert_eq!(
            reports,
            vec![StopReport {
                id: id1,
                progress: StopProgress::Rejected(StopRejected::UnknownPeer),
            }]
        );

        // Register a live peer and verify Accepted + queued cancel + capacity bound.
        let peer = PeerId(2);
        let conn = ConnId(1);
        {
            let mut locked = bridge.lock().unwrap();
            locked.peer_to_conn.insert(peer, conn);
            locked.conn_to_peer.insert(conn, peer);
        }

        let id2 = stop_port
            .request(StopRequest {
                peer,
                scope: StopScope::FocusedJobs,
            })
            .unwrap();
        let id3 = stop_port
            .request(StopRequest {
                peer,
                scope: StopScope::FocusedJobs,
            })
            .unwrap();
        assert_eq!(
            stop_port.request(StopRequest {
                peer,
                scope: StopScope::FocusedJobs,
            }),
            Err(StopError::Full)
        );
        assert!(stop_port.has_pending_reports());

        reports.clear();
        assert_eq!(stop_port.take_reports(&mut reports), 2);
        assert_eq!(
            reports,
            vec![
                StopReport {
                    id: id2,
                    progress: StopProgress::Accepted,
                },
                StopReport {
                    id: id3,
                    progress: StopProgress::Accepted,
                },
            ]
        );

        let queued: Vec<(ConnId, u32)> = bridge.lock().unwrap().pending_cancels.drain(..).collect();
        assert_eq!(
            queued,
            vec![
                (conn, STOP_SCOPE_FOCUSED_JOBS),
                (conn, STOP_SCOPE_FOCUSED_JOBS),
            ]
        );

        // Unregistering the peer causes subsequent stop requests to report UnknownPeer.
        {
            let mut locked = bridge.lock().unwrap();
            locked.conn_to_peer.remove(&conn);
            locked.peer_to_conn.remove(&peer);
        }
        let id4 = stop_port
            .request(StopRequest {
                peer,
                scope: StopScope::FocusedJobs,
            })
            .unwrap();
        reports.clear();
        assert_eq!(stop_port.take_reports(&mut reports), 1);
        assert_eq!(
            reports,
            vec![StopReport {
                id: id4,
                progress: StopProgress::Rejected(StopRejected::UnknownPeer),
            }]
        );
    }

    #[test]
    fn outbound_cancels_are_prioritized_ahead_of_events_and_bounded() {
        let (_client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut conn = HostConnState::new(server);

        conn.outbound_events.push_back(b"ev-1".to_vec());
        assert_eq!(conn.enqueue_cancel(STOP_SCOPE_FOCUSED_JOBS, 2), Ok(()));
        assert_eq!(conn.enqueue_cancel(2, 2), Ok(()));
        assert_eq!(conn.enqueue_cancel(3, 2), Err(TransportError::QueueFull));
        assert_eq!(conn.outbound_cancels.len(), 2);

        // Reply still takes precedence ahead of cancel and events.
        conn.outbound_reply = Some(b"rep-1".to_vec());
        assert!(prepare_next_write(&mut conn));
        assert_eq!(conn.write_buf[0], KIND_REPLY);
        assert_eq!(&conn.write_buf[TRANSPORT_HEADER_LEN..], b"rep-1");

        // Cancel frames are scheduled ahead of normal outbound events.
        conn.write_offset = conn.write_buf.len();
        assert!(prepare_next_write(&mut conn));
        assert_eq!(conn.write_buf[0], KIND_CANCEL);
        assert_eq!(
            &conn.write_buf[TRANSPORT_HEADER_LEN..],
            &STOP_SCOPE_FOCUSED_JOBS.to_le_bytes()
        );

        conn.write_offset = conn.write_buf.len();
        assert!(prepare_next_write(&mut conn));
        assert_eq!(conn.write_buf[0], KIND_CANCEL);
        assert_eq!(
            &conn.write_buf[TRANSPORT_HEADER_LEN..],
            &2_u32.to_le_bytes()
        );

        conn.write_offset = conn.write_buf.len();
        assert!(prepare_next_write(&mut conn));
        assert_eq!(conn.write_buf[0], KIND_EVENT);
        assert_eq!(&conn.write_buf[TRANSPORT_HEADER_LEN..], b"ev-1");
    }

    #[test]
    fn cancel_preempts_events_before_reply_while_snapshot_precedes_reply() {
        let primary = "../target/ht_cancel_bp.sock";
        unlink_socket_pair(primary);
        let (sock_path, mut transport) = match HostServerTransport::bind(primary) {
            Ok(t) => (primary, t),
            Err(_) => {
                let fallback = ".ht_cancel_bp.sock";
                unlink_socket_pair(fallback);
                (fallback, HostServerTransport::bind(fallback).unwrap())
            }
        };
        let _guard = SocketGuard::new(sock_path);

        let mut stop_port = transport.stop_port();
        let mut client = UnixStream::connect(sock_path).unwrap();
        client.set_nonblocking(true).unwrap();

        let mut accepted = None;
        for _ in 0..1024 {
            let _ = transport.poll_nonblocking();
            if let Some(acc) = transport.accept() {
                accepted = Some(acc);
                break;
            }
        }
        let accepted = accepted.expect("accepted client connection");

        // Saturate AF_UNIX socket buffer so subsequent posts queue behind EAGAIN.
        let filler = [0xEE_u8; MAX_FRAME_V2];
        for _ in 0..48 {
            assert!(transport.post(accepted.conn, &filler).is_ok());
        }
        let snap_marker = b"SNAP_BEFORE_REPLY";
        let reply_marker = b"REPLY_AFTER_SNAP";
        let later_marker = b"EVENT_AFTER_REPLY";

        assert!(transport.post(accepted.conn, snap_marker).is_ok());
        assert!(transport.reply(accepted.conn, reply_marker).is_ok());
        let _ = stop_port
            .request(StopRequest {
                peer: accepted.peer,
                scope: StopScope::FocusedJobs,
            })
            .unwrap();
        transport.drain_pending_cancels();
        assert!(transport.post(accepted.conn, later_marker).is_ok());

        let mut raw_buf: Vec<u8> = Vec::new();
        let mut chunk = [0_u8; 16_384];
        let mut observed: Vec<(u8, Vec<u8>)> = Vec::new();
        let mut done = false;
        for _ in 0..4096 {
            let _ = transport.poll_nonblocking();
            loop {
                match client.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => raw_buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => panic!("unexpected read error: {e}"),
                }
            }
            while raw_buf.len() >= TRANSPORT_HEADER_LEN {
                let kind = raw_buf[0];
                let len = u16::from_le_bytes([raw_buf[2], raw_buf[3]]) as usize;
                let total = TRANSPORT_HEADER_LEN + len;
                if raw_buf.len() < total {
                    break;
                }
                let body = raw_buf[TRANSPORT_HEADER_LEN..total].to_vec();
                raw_buf.drain(..total);
                if kind == KIND_CANCEL
                    || kind == KIND_REPLY
                    || body == snap_marker
                    || body == later_marker
                {
                    if body == later_marker {
                        done = true;
                    }
                    observed.push((kind, body));
                }
            }
            if done {
                break;
            }
        }
        assert!(done, "failed to drain all outbound frames");
        assert_eq!(
            observed,
            vec![
                (KIND_CANCEL, STOP_SCOPE_FOCUSED_JOBS.to_le_bytes().to_vec()),
                (KIND_EVENT, snap_marker.to_vec()),
                (KIND_REPLY, reply_marker.to_vec()),
                (KIND_EVENT, later_marker.to_vec()),
            ],
            "Cancel must preempt queued events while pre-reply SnapshotData still precedes Reply"
        );
    }
}
