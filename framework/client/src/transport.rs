//! Client-side display transport port trait and error types (ADR-0051 Decision 48).
//!
//! `ClientTransport` defines the 6-method OS-neutral interface shared between
//! the deterministic in-process `ChannelTransport` and the production Unix
//! socket + shared memory `HostClientTransport`.

use kosmo_types::MonoTime;

/// Outcome of [`ClientTransport::wait`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WaitEnd {
    /// At least one server event is ready to be read with [`ClientTransport::take_event`].
    Events,
    /// The requested deadline elapsed before any event arrived.
    Deadline,
    /// The connection is closed or no further events can arrive.
    Idle,
}

/// Errors returned by [`ClientTransport`] methods.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransportError {
    /// Outbound queued request capacity (`C_R`) is full; no frame was sent.
    QueueFull,
    /// Synchronous [`ClientTransport::call`] exceeded its deadline; the connection is closed.
    Timeout,
    /// The connection has been closed by the client, server, or peer transport.
    Closed,
    /// Frame exceeds the negotiated ceiling (`MAX_FRAME` / `MAX_FRAME_V2`), reply slice is too small, or memory size exceeds limits.
    TooLarge,
    /// Transport resource or memory-object limit was reached.
    Exhausted,
    /// Memory handle is zero-sized, corrupted, or owned by a different transport instance.
    InvalidMemory,
}

/// Client-side display transport port (ADR-0051 Decision 48).
pub trait ClientTransport {
    /// Opaque handle to a client-allocated shared memory object.
    type Memory;

    /// Sends a synchronous request frame (optionally attaching `mem`) and blocks
    /// until the server's reply frame arrives or `deadline` expires.
    ///
    /// On [`TransportError::Timeout`], the implementation marks the connection closed.
    fn call(
        &mut self,
        frame: &[u8],
        mem: Option<&Self::Memory>,
        reply: &mut [u8],
        deadline: Option<MonoTime>,
    ) -> Result<usize, TransportError>;

    /// Non-blockingly queues an asynchronous request frame (`KIND_QUEUED`).
    ///
    /// Returns [`TransportError::QueueFull`] without closing the connection when
    /// `C_R` (`64`) queued frames are already in flight awaiting server consumption.
    fn send(&mut self, frame: &[u8]) -> Result<(), TransportError>;

    /// Non-blockingly pops the next queued server event frame into `out`.
    ///
    /// Returns `Ok(Some(len))` if an event was copied, `Ok(None)` if no
    /// buffered event is available, `Err(TransportError::TooLarge)` without
    /// consuming the queued event if `out` is smaller than the next event, or
    /// `Err(TransportError::Closed)` after disconnect or timeout.
    fn take_event(&mut self, out: &mut [u8]) -> Result<Option<usize>, TransportError>;

    /// Waits until at least one server event is readable, `deadline` expires, or
    /// the peer closes.
    fn wait(&mut self, deadline: Option<MonoTime>) -> Result<WaitEnd, TransportError>;

    /// Allocates a new writable shared memory object of `len` bytes.
    fn create_memory(&mut self, len: usize) -> Result<Self::Memory, TransportError>;

    /// Returns mutable access to the bytes backing `mem`.
    fn memory_mut<'a>(
        &'a mut self,
        mem: &'a mut Self::Memory,
    ) -> Result<&'a mut [u8], TransportError>;
}
