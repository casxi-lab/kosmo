//! Headless display server backend: deterministic in-process device,
//! transport, and stop ports, [`FullscreenPolicy`], canonical [`PixelDigest`],
//! and [`ServerRunner`].

#![deny(unsafe_code)]

pub mod host;
pub mod host_copy;
pub mod host_mmap;
pub mod host_transport;
pub mod pixels;
pub mod policy;
pub mod runner;

pub use host::{
    CommitTimingMode, DEFAULT_REFRESH_MHZ, DEFAULT_STOP_CAPACITY, DisplayDeviceConfig,
    HeadlessConformanceDriver, HeadlessDisplayDevice, HeadlessInputDevice, HeadlessMemory,
    HeadlessServerHost, HeadlessSessionTransport, HeadlessStopPort, INBOUND_QUEUED_CAPACITY,
    OUTBOUND_EVENT_CAPACITY,
};
pub use host_mmap::{MmapReject, ReadOnlyMapping};
pub use host_transport::{
    DEFAULT_HOST_MAX_PEERS, HostMemory, HostServerHost, HostServerTransport, HostStopPort,
    SocketGuard, TRANSPORT_HEADER_LEN, WakeHandle, host_policy_table, unlink_socket_pair,
};
pub use pixels::{PixelDigest, format_code, format_name, format_named};
pub use policy::FullscreenPolicy;
pub use runner::{DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS, ServerRunner, VirtualClockHost};
