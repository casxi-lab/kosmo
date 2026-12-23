//! Client display transport port, deterministic channel transport, Unix socket + shared
//! memory host transport, and stateful [`ClientSession`].
//!
//! The rules of the port and of the host transport are in `docs/architecture.md`
//! under "Client transport port" and "Host transport".

#![deny(unsafe_code)]

extern crate alloc;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod channel;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod conformance;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod host;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod host_sys;
pub mod reconnect;
pub mod session;
pub mod transport;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use channel::{ChannelMemory, ChannelServerEnd, ChannelServerMemory, ChannelTransport};
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use host::{HostClientMemory, HostClientTransport, host_backoff_wait};
pub use kosmo_proto::{
    CallError, DamageRectList, InterfaceId, ObjectId, OutputTransform, RawDamageRect, ReplyStatus,
    SHELL_MANAGER_VERSION, ShellLayer, ShellStopOutcome, ShellStopScope, ShellSurfaceRole,
    ShellViewRole, ViolationReason,
};
pub use reconnect::{
    DEFAULT_HANDSHAKE_TIMEOUT_NS, DEFAULT_INITIAL_BACKOFF_NS, DEFAULT_MAX_ATTEMPTS,
    DEFAULT_MAX_BACKOFF_NS, DEFAULT_MAX_RESTARTS, ReconnectAttemptError, ReconnectError,
    ReconnectLoop, ReconnectOutcome, ReconnectPolicy,
};
pub use session::{
    ClientError, ClientEvent, ClientSession, ClipboardOffer, ClipboardSnapshotPayload,
    ShellExtensionEvent, WelcomeInfo,
};
pub use transport::{ClientTransport, TransportError, WaitEnd};
