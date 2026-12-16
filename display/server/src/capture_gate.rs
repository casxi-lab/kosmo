//! Outer server integration for [`kosmo_capture::CaptureAuth`].
//!
//! In default and release builds (`cfg(not(feature = "test-capture"))`),
//! [`CaptureGate`] constructs [`CaptureAuth::for_release`], exposes zero
//! grantable roles (`grantable_roles() == 0`), and compiles zero grant,
//! start, stop, masking, or pixel readback entrypoints.
//!
//! Only when the test-only `test-capture` feature is explicitly enabled on
//! the command line does [`CaptureGate`] construct a `BuildProfile::Test`
//! authorization core and enforce all outer-server security contracts:
//! mandatory pre-readback `Tick`, same-origin `StopCapture`/readback
//! ownership checks, fail-closed handling on `UncapturableFull`, level
//! synchronization with `kosmo-indicator`, dual `TimeRegressed` handling,
//! surface/session cleanup, and uniform substitute-color pixel masking.

#[cfg(feature = "test-capture")]
use kosmo_capture::{
    ActiveCapture, BuildProfile, CaptureId, CaptureScope, CaptureTarget, DenyReason, Input,
    Outcome, Output, Rejection, SessionKey, SurfaceKey,
};
use kosmo_capture::{CaptureAuth, ConfigError, Limits};
#[cfg(feature = "test-capture")]
use kosmo_scene::Rect;
#[cfg(feature = "test-capture")]
use kosmo_types::{BufferDesc, MonoTime};

/// Frozen uniform substitute pixel (`Rgba8Premul`) overwriting uncapturable
/// surface rectangles during test-build capture readback.
#[cfg(feature = "test-capture")]
pub const CAPTURE_SUBSTITUTE_RGBA: [u8; 4] = [0x30, 0x38, 0x44, 0xFF];

/// Error returned by test-only outer capture operations.
#[cfg(feature = "test-capture")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// `CaptureAuth` denied `GrantRole` or `StartCapture`.
    Denied(DenyReason),
    /// Caller supplied a monotonic timestamp earlier than `last_time`
    /// (covering both `DenyReason::TimeRegressed` and `Rejection::TimeRegressed`).
    TimeRegressed,
    /// Capture identifier is not currently active (or expired upon pre-readback `Tick`).
    NotActiveOrExpired,
    /// Capture identifier does not exist when stopping.
    UnknownCapture,
    /// Calling session does not own the referenced active `CaptureId`.
    NotOwner,
    /// Requested output or surface does not match the active capture's target.
    ScopeMismatch,
    /// `SetUncapturable` overflowed `Limits::uncapturable_surfaces`; capture failed closed.
    UncapturableFull,
    /// Target output index does not exist.
    OutputNotFound,
    /// Output has no quiescent committed frame presenting `CaptureActive`.
    NoCommittedFrame,
    /// Target output has no configured trusted reserved indicator area.
    NoReservedArea,
    /// Capture limits cannot be replaced while grants, active captures,
    /// uncapturable surfaces, or a fail-closed latch are present.
    LimitsLocked,
    /// Capture limits failed pure-core configuration validation.
    InvalidLimits,
}

/// Outer server gate owning [`CaptureAuth`].
#[cfg_attr(
    not(feature = "test-capture"),
    doc = "\n\nIn ordinary and release builds, capture entrypoints are not compiled:\n\n```rust,compile_fail\nuse kosmo_server::CaptureGate;\nlet mut gate = CaptureGate::new().unwrap();\nlet _ = gate.start_capture(1, kosmo_capture::CaptureTarget::AllOutputs, kosmo_types::MonoTime::ZERO);\n```"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureGate {
    auth: CaptureAuth,
    #[cfg(feature = "test-capture")]
    fail_closed: bool,
}

impl CaptureGate {
    /// Constructs a release-profile gate (`grantable_roles() == 0`).
    #[cfg(not(feature = "test-capture"))]
    pub fn new() -> Result<Self, ConfigError> {
        Ok(Self {
            auth: CaptureAuth::for_release(Limits::DEFAULT)?,
        })
    }

    /// Constructs a test-profile gate with default [`Limits`].
    #[cfg(feature = "test-capture")]
    pub fn new() -> Result<Self, ConfigError> {
        Self::with_limits(Limits::DEFAULT)
    }

    /// Constructs a test-profile gate with explicit [`Limits`].
    #[cfg(feature = "test-capture")]
    pub fn with_limits(limits: Limits) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: CaptureAuth::new(BuildProfile::Test, limits)?,
            fail_closed: false,
        })
    }

    /// Number of grantable capture roles in this build (`0` in release/default builds).
    pub const fn grantable_roles(&self) -> usize {
        self.auth.grantable_roles()
    }

    /// Whether any capture session is currently active (`false` in release/default builds).
    pub fn capture_active(&self) -> bool {
        self.auth.capture_active()
    }

    /// Whether the outer gate has latched fail-closed after `UncapturableFull`.
    #[cfg(feature = "test-capture")]
    pub const fn is_fail_closed(&self) -> bool {
        self.fail_closed
    }

    /// Whether any grant, active capture, uncapturable mark, or fail-closed
    /// latch is currently present.
    #[cfg(feature = "test-capture")]
    pub fn has_state(&self) -> bool {
        self.fail_closed
            || !self.auth.grants().is_empty()
            || !self.auth.active_captures().is_empty()
            || !self.auth.mask_surfaces().is_empty()
    }

    /// Earliest future expiry deadline across active captures and grants
    /// strictly greater than `now`, for event-loop timer scheduling.
    #[cfg(feature = "test-capture")]
    pub fn earliest_expiry(&self, now: MonoTime) -> Option<MonoTime> {
        let active_min = self
            .auth
            .active_captures()
            .values()
            .map(|c| c.expires_at)
            .filter(|&t| t > now)
            .min();
        let grant_min = self
            .auth
            .grants()
            .values()
            .map(|g| g.expires_at)
            .filter(|&t| t > now)
            .min();
        match (active_min, grant_min) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Read-only access to the underlying [`CaptureAuth`] core.
    #[cfg(feature = "test-capture")]
    pub const fn auth(&self) -> &CaptureAuth {
        &self.auth
    }

    /// Clears uncapturable tracking when a surface is destroyed.
    #[cfg(not(feature = "test-capture"))]
    pub fn on_surface_destroyed(&mut self, _surface_key: u64) {}

    /// Clears uncapturable tracking when a surface is destroyed.
    #[cfg(feature = "test-capture")]
    pub fn on_surface_destroyed(&mut self, surface_key: u64) {
        let _ = self.auth.step(Input::SetUncapturable {
            surface: SurfaceKey::new(surface_key),
            uncapturable: false,
        });
    }

    /// Cleans up grants, active captures, and uncapturable marks when a session closes.
    #[cfg(not(feature = "test-capture"))]
    pub fn on_session_closed(&mut self, _session_id: u64, _destroyed_surfaces: &[u64]) {}

    /// Cleans up grants, active captures, and uncapturable marks when a session closes.
    #[cfg(feature = "test-capture")]
    pub fn on_session_closed(&mut self, session_id: u64, destroyed_surfaces: &[u64]) {
        for &sk in destroyed_surfaces {
            let _ = self.auth.step(Input::SetUncapturable {
                surface: SurfaceKey::new(sk),
                uncapturable: false,
            });
        }
        let _ = self.auth.step(Input::SessionClosed {
            session: SessionKey::new(session_id),
        });
    }

    /// Grants or replaces a capture role for `session_id` (test-capture only).
    #[cfg(feature = "test-capture")]
    pub fn grant_role(
        &mut self,
        session_id: u64,
        scope: CaptureScope,
        expires_at: MonoTime,
        now: MonoTime,
    ) -> Result<(), CaptureError> {
        match self.auth.step(Input::GrantRole {
            session: SessionKey::new(session_id),
            scope,
            expires_at,
            now,
        }) {
            Outcome::Accepted(outputs) => {
                for out in outputs {
                    if let Output::CaptureDenied { reason, .. } = out {
                        return if reason == DenyReason::TimeRegressed {
                            Err(CaptureError::TimeRegressed)
                        } else {
                            Err(CaptureError::Denied(reason))
                        };
                    }
                }
                Ok(())
            }
            Outcome::Rejected(Rejection::TimeRegressed) => Err(CaptureError::TimeRegressed),
            Outcome::Rejected(Rejection::UncapturableFull) => Err(CaptureError::UncapturableFull),
            Outcome::Rejected(Rejection::UnknownCapture) => Err(CaptureError::UnknownCapture),
        }
    }

    /// Revokes `session_id`'s capture role and terminates its active captures.
    #[cfg(feature = "test-capture")]
    pub fn revoke_role(&mut self, session_id: u64) {
        let _ = self.auth.step(Input::RevokeRole {
            session: SessionKey::new(session_id),
        });
    }

    /// Marks or unmarks `surface_key` as uncapturable.
    ///
    /// On [`Rejection::UncapturableFull`], fails closed immediately: stops every
    /// active capture, latches `fail_closed = true`, and returns
    /// `Err(CaptureError::UncapturableFull)`.
    #[cfg(feature = "test-capture")]
    pub fn set_uncapturable(
        &mut self,
        surface_key: u64,
        uncapturable: bool,
    ) -> Result<(), CaptureError> {
        match self.auth.step(Input::SetUncapturable {
            surface: SurfaceKey::new(surface_key),
            uncapturable,
        }) {
            Outcome::Accepted(_) => Ok(()),
            Outcome::Rejected(Rejection::UncapturableFull) => {
                self.fail_closed = true;
                let active_ids: Vec<CaptureId> =
                    self.auth.active_captures().keys().copied().collect();
                for capture_id in active_ids {
                    let _ = self.auth.step(Input::StopCapture { capture_id });
                }
                Err(CaptureError::UncapturableFull)
            }
            Outcome::Rejected(Rejection::TimeRegressed) => Err(CaptureError::TimeRegressed),
            Outcome::Rejected(Rejection::UnknownCapture) => Err(CaptureError::UnknownCapture),
        }
    }

    /// Starts a capture for `session_id` targeting `target` at monotonic time `now`.
    #[cfg(feature = "test-capture")]
    pub fn start_capture(
        &mut self,
        session_id: u64,
        target: CaptureTarget,
        now: MonoTime,
    ) -> Result<CaptureId, CaptureError> {
        if self.fail_closed {
            return Err(CaptureError::UncapturableFull);
        }
        match self.auth.step(Input::StartCapture {
            session: SessionKey::new(session_id),
            target,
            now,
        }) {
            Outcome::Accepted(outputs) => {
                for out in outputs {
                    match out {
                        Output::CaptureAllowed { capture_id, .. } => return Ok(capture_id),
                        Output::CaptureDenied { reason, .. } => {
                            return if reason == DenyReason::TimeRegressed {
                                Err(CaptureError::TimeRegressed)
                            } else {
                                Err(CaptureError::Denied(reason))
                            };
                        }
                        _ => {}
                    }
                }
                Err(CaptureError::NotActiveOrExpired)
            }
            Outcome::Rejected(Rejection::TimeRegressed) => Err(CaptureError::TimeRegressed),
            Outcome::Rejected(Rejection::UncapturableFull) => Err(CaptureError::UncapturableFull),
            Outcome::Rejected(Rejection::UnknownCapture) => Err(CaptureError::UnknownCapture),
        }
    }

    /// Stops `capture_id` after verifying same-origin session ownership.
    #[cfg(feature = "test-capture")]
    pub fn stop_capture(
        &mut self,
        caller_session_id: u64,
        capture_id: CaptureId,
    ) -> Result<(), CaptureError> {
        let active = self
            .auth
            .active_capture(capture_id)
            .ok_or(CaptureError::UnknownCapture)?;
        if active.session != SessionKey::new(caller_session_id) {
            return Err(CaptureError::NotOwner);
        }
        match self.auth.step(Input::StopCapture { capture_id }) {
            Outcome::Accepted(_) => Ok(()),
            Outcome::Rejected(Rejection::UnknownCapture) => Err(CaptureError::UnknownCapture),
            Outcome::Rejected(Rejection::TimeRegressed) => Err(CaptureError::TimeRegressed),
            Outcome::Rejected(Rejection::UncapturableFull) => Err(CaptureError::UncapturableFull),
        }
    }

    /// Advances monotonic time in `CaptureAuth` and expires stale grants/captures.
    #[cfg(feature = "test-capture")]
    pub fn tick(&mut self, now: MonoTime) -> Result<(), CaptureError> {
        match self.auth.step(Input::Tick { now }) {
            Outcome::Accepted(_) => Ok(()),
            Outcome::Rejected(Rejection::TimeRegressed) => Err(CaptureError::TimeRegressed),
            Outcome::Rejected(Rejection::UnknownCapture) => Err(CaptureError::UnknownCapture),
            Outcome::Rejected(Rejection::UncapturableFull) => Err(CaptureError::UncapturableFull),
        }
    }

    /// Checks fail-closed state and read-only same-origin ownership BEFORE
    /// running mandatory pre-readback `Tick { now }` (so a non-owner cannot
    /// advance the capture clock to expire or poison another session's capture),
    /// then confirms the capture survived `Tick` and returns `(active, mask_surfaces)`.
    #[cfg(feature = "test-capture")]
    pub fn authorize_readback(
        &mut self,
        caller_session_id: u64,
        capture_id: CaptureId,
        now: MonoTime,
    ) -> Result<(ActiveCapture, Vec<SurfaceKey>), CaptureError> {
        if self.fail_closed {
            return Err(CaptureError::UncapturableFull);
        }
        let pre = self
            .auth
            .active_capture(capture_id)
            .ok_or(CaptureError::NotActiveOrExpired)?;
        if pre.session != SessionKey::new(caller_session_id) {
            return Err(CaptureError::NotOwner);
        }
        self.tick(now)?;
        let active = self
            .auth
            .active_capture(capture_id)
            .ok_or(CaptureError::NotActiveOrExpired)?;
        if active.session != SessionKey::new(caller_session_id) {
            return Err(CaptureError::NotOwner);
        }
        Ok((active, self.auth.mask_surfaces().to_vec()))
    }
}

/// Overwrites every pixel inside each rectangle of `mask_rects` with
/// [`CAPTURE_SUBSTITUTE_RGBA`], explicitly excluding `reserved_rect` so the
/// server-owned trusted presentation strip is never corrupted by surface masks.
#[cfg(feature = "test-capture")]
pub fn apply_uncapturable_mask(
    desc: BufferDesc,
    pixels: &mut [u8],
    mask_rects: &[Rect],
    reserved_rect: Option<Rect>,
) {
    let width = desc.width();
    let height = desc.height();
    let stride = desc.stride() as usize;
    for rect in mask_rects {
        let x0 = rect.x.min(width);
        let y0 = rect.y.min(height);
        let x1 = rect.x.saturating_add(rect.width).min(width);
        let y1 = rect.y.saturating_add(rect.height).min(height);
        for y in y0..y1 {
            for x in x0..x1 {
                if let Some(res) = reserved_rect
                    && x >= res.x
                    && x < res.x.saturating_add(res.width)
                    && y >= res.y
                    && y < res.y.saturating_add(res.height)
                {
                    continue;
                }
                let off = (y as usize)
                    .saturating_mul(stride)
                    .saturating_add((x as usize).saturating_mul(4));
                if let Some(dst) = pixels.get_mut(off..off + 4) {
                    dst.copy_from_slice(&CAPTURE_SUBSTITUTE_RGBA);
                }
            }
        }
    }
}
