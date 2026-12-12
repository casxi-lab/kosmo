//! Trusted indicator pure core of kosmo's display server.
//!
//! Tracks the display server's logical trusted state — restricted-mode policy
//! status, active screen-capture flag, registered foreground application
//! identity, graphical shell health, verification-key press state, and
//! per-output reserved rectangles — and maps that state deterministically to an
//! [`IndicatorDrawPlan`] of fixed asset keys and bounded integer rectangles.
//!
//! - **Pure function of trusted state:** [`Indicator::draw_plan`] reads only
//!   current [`TrustedState`] and configured reserved areas; calling it twice
//!   on equal state always produces identical commands, independent of input
//!   history or client content.
//! - **Fail-closed:** an [`Indicator`] starts in [`PolicyState::Unknown`] and
//!   returns to [`PolicyState::Unknown`] on [`Input::PolicyDisconnected`]; the
//!   `Unknown` state always emits [`AssetKey::StatusUnknown`] and never
//!   [`AssetKey::StatusNormal`].
//! - **Server-only verification key:** [`Input::CheckKeyChanged`] enters only
//!   from the server's reserved-key path; no client-controlled override or
//!   unauthenticated label input exists.
//! - **Zero pixels or bitmaps:** draw commands reference only fixed
//!   [`AssetKey`] values and integer rectangles strictly inside each output's
//!   reserved area. The server's outer trusted-presentation module blits the
//!   corresponding pre-rendered bitmaps.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code,
//! interior mutability, clocks, randomness, floating point, or hash
//! containers, depending only on `kosmo-types`, and never panics.
//!
//! ```
//! use kosmo_indicator::{
//!     AppId, AssetKey, Indicator, Input, Limits, Outcome, OutputKey, PolicyUpdate, ReservedRect,
//! };
//!
//! let mut core = Indicator::new(Limits::DEFAULT).unwrap();
//! let out = OutputKey::new(1);
//! let rect = ReservedRect::new(0, 0, 320, 24);
//!
//! let Outcome::Accepted(plan_unknown) = core.step(Input::OutputReservedConfigured {
//!     output: out,
//!     rect,
//! }) else {
//!     panic!("expected accepted output configuration");
//! };
//! assert_eq!(plan_unknown, core.draw_plan());
//! assert!(plan_unknown.for_output(out).unwrap().commands.iter().any(|c| c.asset == AssetKey::StatusUnknown));
//!
//! let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
//! let _ = core.step(Input::ForegroundAppChanged(Some(AppId::new(7))));
//! let Outcome::Accepted(plan_check) = core.step(Input::CheckKeyChanged(true)) else {
//!     panic!("expected accepted check key");
//! };
//! assert!(plan_check.for_output(out).unwrap().commands.iter().any(|c| c.asset == AssetKey::ForegroundOwner(AppId::new(7))));
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod keys;
mod plan;
mod rect;
mod state;

pub use keys::{AppId, OutputKey};
pub use plan::{AssetKey, DrawCommand, GlyphKey, IndicatorDrawPlan, OutputDrawPlan};
pub use rect::{MIN_RESERVED_HEIGHT, MIN_RESERVED_WIDTH, ReservedRect};
pub use state::{
    ConfigError, DEFAULT_MAX_OUTPUTS, DEFAULT_MAX_SHORT_CODE_LEN, Indicator, Input, Limits,
    MAX_SHORT_CODE_LEN_CAP, Outcome, PolicyState, PolicyUpdate, Rejection, ShellHealth, ShortCode,
    ShortCodeError, TrustedState,
};

impl ReservedRect {
    /// Converts a non-empty [`ReservedRect`] into a [`kosmo_types::DamageRect`],
    /// or returns `None` when the rectangle is empty.
    pub const fn to_damage_rect(self) -> Option<kosmo_types::DamageRect> {
        kosmo_types::DamageRect::new(self.x, self.y, self.width, self.height)
    }
}
