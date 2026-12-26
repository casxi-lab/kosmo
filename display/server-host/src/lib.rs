//! Nested host display server backend.
//!
//! Splits the backend at the internal [`HostWindow`] boundary:
//! - Above [`HostWindow`]: deterministic window specification, input
//!   normalization ([`HostInputNormalizer`]), display and input device ports
//!   ([`NestedDisplayDevice`], [`NestedInputDevice`]), and root
//!   [`NestedServerHost`] that run against [`StandInWindow`] without opening
//!   platform windows.
//! - Below [`HostWindow`]: physical keycode translation ([`keycode`]),
//!   integer nearest-neighbor scaling into `softbuffer` pixel buffers
//!   ([`scale`]), and the `winit` + `softbuffer` window-thread backend
//!   ([`winit_backend`]).

#![forbid(unsafe_code)]

pub mod config;
pub mod keycode;
pub mod nested;
pub mod normalize;
pub mod scale;
pub mod window;
pub mod winit_backend;

pub use config::server_loop_config;
pub use keycode::keycode_to_hid_usage;
pub use nested::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, NestedCommitTiming, NestedDisplayConfig, NestedDisplayDevice,
    NestedInputDevice, NestedOutputConfig, NestedServerHost, StopWorkProbe, TransportWorkProbe,
};
pub use normalize::{HostInputNormalizer, NormalizeOutcome};
pub use scale::{ScaleError, scale_damage_rect, scale_xrgb8888_to_softbuffer, scaled_dimensions};
pub use window::{
    DEFAULT_WINDOW_TITLE, HostEvent, HostFrame, HostWindow, HostWindowError,
    PREVIEW_DISCLAIMER_FRAGMENT, RecordedFrame, StandInWindow, WindowId, WindowSpec,
    has_preview_disclaimer,
};
pub use winit_backend::{
    MAX_PENDING_HOST_EVENTS, UserEvent, WinitBackendError, WinitWindowHandle, run_winit_session,
    run_with_event_loop,
};
