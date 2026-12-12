//! Screenshot authorization pure core of kosmo's display server.
//!
//! Decides whether a session may capture composed screen pixels, tracks
//! time-bounded capture grants and active capture sessions, computes the sorted
//! set of uncapturable surfaces whose pixels must be replaced by substitute
//! content, and couples active capture state with the trusted capture indicator.
//!
//! - **Zero capture in release builds:** under [`BuildProfile::Release`] (or
//!   [`CaptureAuth::for_release`]), [`CaptureAuth::grantable_roles`] is always
//!   `0`, every [`Input::GrantRole`] and [`Input::StartCapture`] returns
//!   [`Output::CaptureDenied`] with [`DenyReason::ReleaseBuildDisabled`], and
//!   [`CaptureAuth::capture_active`] remains `false`.
//! - **Role, scope and expiry checks:** captures require an active grant whose
//!   [`CaptureScope`] covers the requested [`CaptureTarget`] and whose expiry
//!   satisfies `now < expires_at`. Advancing monotonic time via [`Input::Tick`]
//!   (or any accepted time-bearing step) immediately terminates expired active
//!   captures with [`StopReason::Expired`] and prunes expired grants.
//! - **Uncapturable surface masking:** every surface marked uncapturable via
//!   [`Input::SetUncapturable`] appears in the `mask_surfaces` list of
//!   [`Output::CaptureAllowed`] (and in [`Output::MaskUpdated`] when changed
//!   during an active capture) so the outer server layer substitutes its pixels.
//! - **Capture indicator equivalence:** [`CaptureAuth::capture_active`] is
//!   `true` if and only if at least one capture is active; transitioning from
//!   zero to one active capture emits [`Output::IndicatorCaptureActive`] with
//!   `true`, and terminating the last active capture emits
//!   [`Output::IndicatorCaptureActive`] with `false`.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code,
//! interior mutability, clocks, randomness, floating point, or hash
//! containers, depending only on `kosmo-types`, and never panics.
//!
//! ```
//! use kosmo_capture::{
//!     BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, Input, Limits, Outcome,
//!     Output, SessionKey, SurfaceKey,
//! };
//! use kosmo_types::MonoTime;
//!
//! let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
//! let session = SessionKey::new(1);
//! let secret = SurfaceKey::new(9);
//! let t0 = MonoTime::from_nanos(10);
//! let exp = MonoTime::from_nanos(20);
//!
//! let _ = auth.step(Input::SetUncapturable { surface: secret, uncapturable: true });
//! let _ = auth.step(Input::GrantRole {
//!     session,
//!     scope: CaptureScope::AllOutputs,
//!     expires_at: exp,
//!     now: t0,
//! });
//! assert_eq!(
//!     auth.step(Input::StartCapture {
//!         session,
//!         target: CaptureTarget::AllOutputs,
//!         now: t0,
//!     }),
//!     Outcome::Accepted(vec![
//!         Output::CaptureAllowed {
//!             capture_id: CaptureId::FIRST,
//!             mask_surfaces: vec![secret],
//!         },
//!         Output::IndicatorCaptureActive(true),
//!     ])
//! );
//! assert!(auth.capture_active());
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod auth;
mod keys;
mod step;

pub use auth::{
    ActiveCapture, CaptureAuth, ConfigError, DEFAULT_MAX_ACTIVE_CAPTURES, DEFAULT_MAX_GRANTS,
    DEFAULT_MAX_UNCAPTURABLE_SURFACES, Grant, Limits, RELEASE_GRANTABLE_ROLES,
};
pub use keys::{CaptureId, OutputKey, SessionKey, SurfaceKey};
pub use step::{
    BuildProfile, CaptureScope, CaptureTarget, DenyReason, Input, Outcome, Output, Rejection,
    StopReason,
};
