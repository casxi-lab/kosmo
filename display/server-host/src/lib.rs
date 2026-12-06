//! Nested host display server backend.
//!
//! Splits the backend at the internal [`HostWindow`] boundary:
//! - Above [`HostWindow`]: deterministic window specification, input
//!   normalization ([`HostInputNormalizer`]), display and input device ports
//!   ([`NestedDisplayDevice`], [`NestedInputDevice`]), and root
//!   [`NestedServerHost`] that run against [`StandInWindow`] without opening
//!   platform windows.
//! - Below [`HostWindow`]: physical keycode translation ([`keycode`]) and
//!   integer nearest-neighbor scaling into `softbuffer` pixel buffers
//!   ([`scale`]).

#![forbid(unsafe_code)]

pub mod keycode;
pub mod nested;
pub mod normalize;
pub mod scale;
pub mod window;

pub use keycode::keycode_to_hid_usage;
pub use nested::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, NestedCommitTiming, NestedDisplayConfig, NestedDisplayDevice,
    NestedInputDevice, NestedOutputConfig, NestedServerHost, TransportWorkProbe,
};
pub use normalize::{HostInputNormalizer, NormalizeOutcome};
pub use scale::{ScaleError, scale_damage_rect, scale_xrgb8888_to_softbuffer, scaled_dimensions};
pub use window::{
    DEFAULT_WINDOW_TITLE, HostEvent, HostFrame, HostWindow, HostWindowError,
    PREVIEW_DISCLAIMER_FRAGMENT, RecordedFrame, StandInWindow, WindowId, WindowSpec,
    has_preview_disclaimer,
};
