//! Headless display server backend: deterministic in-process device,
//! transport, and stop ports, [`FullscreenPolicy`], canonical [`PixelDigest`],
//! and [`ServerRunner`].

#![forbid(unsafe_code)]

pub mod host;
pub mod pixels;
pub mod policy;
pub mod runner;

pub use host::{
    CommitTimingMode, DEFAULT_REFRESH_MHZ, DEFAULT_STOP_CAPACITY, DisplayDeviceConfig,
    HeadlessConformanceDriver, HeadlessDisplayDevice, HeadlessInputDevice, HeadlessMemory,
    HeadlessServerHost, HeadlessSessionTransport, HeadlessStopPort, INBOUND_QUEUED_CAPACITY,
    OUTBOUND_EVENT_CAPACITY,
};
pub use pixels::{PixelDigest, format_code, format_name, format_named};
pub use policy::FullscreenPolicy;
pub use runner::{DEFAULT_RUN_UNTIL_IDLE_MAX_ROUNDS, ServerRunner};
