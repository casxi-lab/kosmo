//! Deterministic in-process [`ClientTransport`] implementation for testing and simulation.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kosmo_proto::{C_E, C_R, MAX_FRAME_V2};
use kosmo_types::{MAX_BUFFER_BYTES, MonoTime};

use crate::transport::{ClientTransport, TransportError, WaitEnd};

/// Default server outbound event buffer capacity (`C_E + R`).
pub const DEFAULT_SERVER_EVENT_CAPACITY: usize = C_E + 34;

const MAX_CHANNEL_MEMORIES: usize = 256;

static NEXT_TRANSPORT_ID: AtomicU64 = AtomicU64::new(1);

/// Shared memory handle owned by [`ChannelTransport`] clients.
#[derive(Debug)]
pub struct ChannelMemory {
    transport_id: u64,
    id: u64,
    len: usize,
}

impl ChannelMemory {
    /// Byte length of the allocated memory object.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the memory object has zero length.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Server-side handle to a client memory object passed over [`ChannelTransport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelServerMemory {
    id: u64,
    len: usize,
}

impl ChannelServerMemory {
    /// Byte length of the memory object.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the memory object has zero length.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Debug)]
struct SharedState {
    client_queue_cap: usize,
    server_event_cap: usize,
    inbound_calls: VecDeque<(Vec<u8>, Option<ChannelServerMemory>)>,
    inbound_queued: VecDeque<Vec<u8>>,
    outbound_reply: Option<Vec<u8>>,
    outbound_events: VecDeque<Vec<u8>>,
    memories: BTreeMap<u64, Vec<u8>>,
    requests_taken: u64,
    events_taken_acked: u64,
    server_closed: bool,
    client_closed: bool,
}

impl SharedState {
    fn new(client_queue_cap: usize, server_event_cap: usize) -> Self {
        Self {
            client_queue_cap,
            server_event_cap,
            inbound_calls: VecDeque::new(),
            inbound_queued: VecDeque::new(),
            outbound_reply: None,
            outbound_events: VecDeque::new(),
            memories: BTreeMap::new(),
            requests_taken: 0,
            events_taken_acked: 0,
            server_closed: false,
            client_closed: false,
        }
    }
}

type ClockFn = Box<dyn FnMut() -> MonoTime + Send>;
type StepHook = Box<dyn FnMut(&mut ChannelServerEnd) + Send>;

/// In-process [`ClientTransport`] implementation backed by bounded FIFO queues.
pub struct ChannelTransport {
    id: u64,
    shared: Arc<Mutex<SharedState>>,
    server_mirror: ChannelServerEnd,
    clock: ClockFn,
    step_hook: Option<StepHook>,
    memories: BTreeMap<u64, Vec<u8>>,
    next_mem_id: u64,
    inbound_events: VecDeque<Vec<u8>>,
    requests_sent: u64,
    requests_taken: u64,
    events_taken: u64,
    closed: bool,
    client_queue_cap: usize,
}

/// Server endpoint paired with a [`ChannelTransport`].
#[derive(Clone)]
pub struct ChannelServerEnd {
    shared: Arc<Mutex<SharedState>>,
}

impl ChannelTransport {
    /// Creates a connected `(client, server)` pair with default capacities (`C_R = 64`, `C_E + 34 = 98`).
    pub fn new_pair(clock: impl FnMut() -> MonoTime + Send + 'static) -> (Self, ChannelServerEnd) {
        Self::with_capacities(C_R, DEFAULT_SERVER_EVENT_CAPACITY, clock)
    }

    /// Creates a connected `(client, server)` pair with explicit queue bounds.
    pub fn with_capacities(
        client_queue_cap: usize,
        server_event_cap: usize,
        clock: impl FnMut() -> MonoTime + Send + 'static,
    ) -> (Self, ChannelServerEnd) {
        let shared = Arc::new(Mutex::new(SharedState::new(
            client_queue_cap,
            server_event_cap,
        )));
        let client = Self {
            id: NEXT_TRANSPORT_ID.fetch_add(1, Ordering::Relaxed),
            shared: Arc::clone(&shared),
            server_mirror: ChannelServerEnd {
                shared: Arc::clone(&shared),
            },
            clock: Box::new(clock),
            step_hook: None,
            memories: BTreeMap::new(),
            next_mem_id: 1,
            inbound_events: VecDeque::new(),
            requests_sent: 0,
            requests_taken: 0,
            events_taken: 0,
            closed: false,
            client_queue_cap,
        };
        let server = ChannelServerEnd { shared };
        (client, server)
    }

    /// Installs a synchronous driver hook invoked during [`ClientTransport::call`]
    /// and [`ClientTransport::wait`] to advance the paired [`ChannelServerEnd`].
    pub fn set_step_hook(&mut self, hook: impl FnMut(&mut ChannelServerEnd) + Send + 'static) {
        self.step_hook = Some(Box::new(hook));
    }

    /// Drops an unattached or no-longer-needed client memory allocation.
    pub fn release_memory(&mut self, mem: ChannelMemory) -> Result<(), TransportError> {
        if mem.transport_id != self.id || !self.memories.contains_key(&mem.id) {
            return Err(TransportError::InvalidMemory);
        }
        self.memories.remove(&mem.id);
        Ok(())
    }

    fn sync_and_pull(&mut self) -> Result<bool, TransportError> {
        let Ok(mut st) = self.shared.lock() else {
            self.closed = true;
            return Err(TransportError::Closed);
        };
        for (&id, buf) in &self.memories {
            st.memories.insert(id, buf.clone());
        }
        st.events_taken_acked = st.events_taken_acked.max(self.events_taken);
        self.requests_taken = self.requests_taken.max(st.requests_taken);
        while let Some(ev) = st.outbound_events.pop_front() {
            self.inbound_events.push_back(ev);
        }
        Ok(st.server_closed)
    }

    fn run_step_hook(&mut self) {
        if let Some(mut hook) = self.step_hook.take() {
            hook(&mut self.server_mirror);
            if self.step_hook.is_none() {
                self.step_hook = Some(hook);
            }
        }
    }
}

impl Drop for ChannelTransport {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.lock() {
            st.client_closed = true;
        }
    }
}

impl ClientTransport for ChannelTransport {
    type Memory = ChannelMemory;

    fn call(
        &mut self,
        frame: &[u8],
        mem: Option<&Self::Memory>,
        reply: &mut [u8],
        deadline: Option<MonoTime>,
    ) -> Result<usize, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let server_mem = match mem {
            Some(m) => {
                if m.transport_id != self.id || !self.memories.contains_key(&m.id) {
                    return Err(TransportError::InvalidMemory);
                }
                Some(ChannelServerMemory {
                    id: m.id,
                    len: m.len,
                })
            }
            None => None,
        };

        let server_closed = self.sync_and_pull()?;
        if server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }

        if let Some(dl) = deadline
            && (self.clock)() >= dl
        {
            self.closed = true;
            return Err(TransportError::Timeout);
        }

        {
            let Ok(mut st) = self.shared.lock() else {
                self.closed = true;
                return Err(TransportError::Closed);
            };
            if st.server_closed {
                self.closed = true;
                return Err(TransportError::Closed);
            }
            if st.inbound_calls.len() >= self.client_queue_cap {
                return Err(TransportError::QueueFull);
            }
            st.inbound_calls.push_back((frame.to_vec(), server_mem));
            self.requests_sent = self.requests_sent.saturating_add(1);
        }

        self.run_step_hook();
        let server_closed = self.sync_and_pull()?;

        let maybe_reply = {
            let Ok(mut st) = self.shared.lock() else {
                self.closed = true;
                return Err(TransportError::Closed);
            };
            self.requests_taken = self.requests_taken.max(st.requests_taken);
            st.outbound_reply.take()
        };

        if let Some(rep) = maybe_reply {
            if rep.len() > reply.len() {
                return Err(TransportError::TooLarge);
            }
            if let Some(dst) = reply.get_mut(..rep.len()) {
                dst.copy_from_slice(&rep);
            }
            return Ok(rep.len());
        }

        if server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }
        if deadline.is_some() {
            self.closed = true;
            return Err(TransportError::Timeout);
        }
        self.closed = true;
        Err(TransportError::Closed)
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let server_closed = self.sync_and_pull()?;
        if server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }
        let in_flight = self.requests_sent.saturating_sub(self.requests_taken);
        if in_flight >= u64::try_from(self.client_queue_cap).unwrap_or(u64::MAX) {
            return Err(TransportError::QueueFull);
        }

        let Ok(mut st) = self.shared.lock() else {
            self.closed = true;
            return Err(TransportError::Closed);
        };
        if st.server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }
        if st.inbound_queued.len() >= st.client_queue_cap {
            return Err(TransportError::QueueFull);
        }
        st.inbound_queued.push_back(frame.to_vec());
        self.requests_sent = self.requests_sent.saturating_add(1);
        Ok(())
    }

    fn take_event(&mut self, out: &mut [u8]) -> Result<Option<usize>, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        let server_closed = self.sync_and_pull()?;
        let Some(next_len) = self.inbound_events.front().map(Vec::len) else {
            if server_closed {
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
        if let Ok(mut st) = self.shared.lock() {
            st.events_taken_acked = st.events_taken_acked.max(self.events_taken);
        }
        Ok(Some(ev.len()))
    }

    fn wait(&mut self, deadline: Option<MonoTime>) -> Result<WaitEnd, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        let server_closed = self.sync_and_pull()?;
        if !self.inbound_events.is_empty() {
            return Ok(WaitEnd::Events);
        }
        if server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }

        self.run_step_hook();
        let server_closed = self.sync_and_pull()?;
        if !self.inbound_events.is_empty() {
            return Ok(WaitEnd::Events);
        }
        if server_closed {
            self.closed = true;
            return Err(TransportError::Closed);
        }

        match deadline {
            Some(dl) if (self.clock)() >= dl => Ok(WaitEnd::Deadline),
            Some(_) | None => Ok(WaitEnd::Idle),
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
        if self.memories.len() >= MAX_CHANNEL_MEMORIES {
            return Err(TransportError::Exhausted);
        }
        let id = self.next_mem_id;
        self.next_mem_id = self.next_mem_id.saturating_add(1);
        self.memories.insert(id, vec![0_u8; len]);
        Ok(ChannelMemory {
            transport_id: self.id,
            id,
            len,
        })
    }

    fn memory_mut<'a>(
        &'a mut self,
        mem: &'a mut Self::Memory,
    ) -> Result<&'a mut [u8], TransportError> {
        if mem.transport_id != self.id || mem.len == 0 {
            return Err(TransportError::InvalidMemory);
        }
        let Some(buf) = self.memories.get_mut(&mem.id) else {
            return Err(TransportError::InvalidMemory);
        };
        if buf.len() != mem.len {
            return Err(TransportError::InvalidMemory);
        }
        Ok(buf.as_mut_slice())
    }
}

impl ChannelServerEnd {
    /// Pops the next synchronous call frame and optional memory handle into `out`.
    pub fn take_call(&mut self, out: &mut [u8]) -> Option<(usize, Option<ChannelServerMemory>)> {
        let mut st = self.shared.lock().ok()?;
        if st.server_closed {
            return None;
        }
        let next_len = st.inbound_calls.front()?.0.len();
        if next_len > out.len() || next_len > MAX_FRAME_V2 {
            return None;
        }
        let (frame, mem) = st.inbound_calls.pop_front()?;
        if let Some(dst) = out.get_mut(..frame.len()) {
            dst.copy_from_slice(&frame);
        }
        st.requests_taken = st.requests_taken.saturating_add(1);
        Some((frame.len(), mem))
    }

    /// Pops the next asynchronous queued request frame into `out`.
    pub fn take_queued(&mut self, out: &mut [u8]) -> Option<usize> {
        let mut st = self.shared.lock().ok()?;
        if st.server_closed {
            return None;
        }
        let next_len = st.inbound_queued.front()?.len();
        if next_len > out.len() || next_len > MAX_FRAME_V2 {
            return None;
        }
        let frame = st.inbound_queued.pop_front()?;
        if let Some(dst) = out.get_mut(..frame.len()) {
            dst.copy_from_slice(&frame);
        }
        st.requests_taken = st.requests_taken.saturating_add(1);
        Some(frame.len())
    }

    /// Sends a synchronous reply frame back to the client.
    pub fn reply(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let mut st = self.shared.lock().map_err(|_| TransportError::Closed)?;
        if st.server_closed || st.client_closed {
            return Err(TransportError::Closed);
        }
        if st.outbound_reply.is_some() {
            return Err(TransportError::QueueFull);
        }
        st.outbound_reply = Some(frame.to_vec());
        Ok(())
    }

    /// Posts an asynchronous event frame to the client.
    pub fn post(&mut self, frame: &[u8]) -> Result<(), TransportError> {
        if frame.len() > MAX_FRAME_V2 {
            return Err(TransportError::TooLarge);
        }
        let mut st = self.shared.lock().map_err(|_| TransportError::Closed)?;
        if st.server_closed || st.client_closed {
            return Err(TransportError::Closed);
        }
        if st.outbound_events.len() >= st.server_event_cap {
            return Err(TransportError::QueueFull);
        }
        st.outbound_events.push_back(frame.to_vec());
        Ok(())
    }

    /// Cumulative event count acknowledged as taken by the client.
    pub fn events_taken(&self) -> u64 {
        self.shared
            .lock()
            .map(|st| st.events_taken_acked)
            .unwrap_or(0)
    }

    /// Cumulative request frames consumed by [`Self::take_call`] and [`Self::take_queued`].
    pub fn requests_taken(&self) -> u64 {
        self.shared.lock().map(|st| st.requests_taken).unwrap_or(0)
    }

    /// Closes the server side of the channel.
    pub fn close_server(&mut self) {
        if let Ok(mut st) = self.shared.lock() {
            st.server_closed = true;
        }
    }

    /// Whether the client endpoint has dropped or closed.
    pub fn is_client_closed(&self) -> bool {
        self.shared
            .lock()
            .map(|st| st.client_closed)
            .unwrap_or(true)
    }

    /// Reads a snapshot of the client memory object's bytes.
    pub fn read_memory(
        &self,
        mem: &ChannelServerMemory,
        dst: &mut [u8],
    ) -> Result<(), TransportError> {
        let st = self.shared.lock().map_err(|_| TransportError::Closed)?;
        let Some(src) = st.memories.get(&mem.id) else {
            return Err(TransportError::InvalidMemory);
        };
        if dst.len() > src.len() {
            return Err(TransportError::InvalidMemory);
        }
        if let Some(slice) = src.get(..dst.len()) {
            dst.copy_from_slice(slice);
        }
        Ok(())
    }

    /// Releases the server's snapshot of a client memory object.
    pub fn drop_memory(&mut self, mem: ChannelServerMemory) {
        if let Ok(mut st) = self.shared.lock() {
            st.memories.remove(&mem.id);
        }
    }
}
