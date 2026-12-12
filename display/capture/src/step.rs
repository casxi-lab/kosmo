//! Inputs, outputs, profiles, scopes, targets and outcome types of the
//! screenshot authorization pure core.

use alloc::vec::Vec;

use kosmo_types::MonoTime;

use crate::keys::{CaptureId, OutputKey, SessionKey, SurfaceKey};

/// Build posture governing whether capture roles may ever be granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuildProfile {
    /// Release build configuration: zero grantable capture roles; every grant
    /// and capture attempt is unconditionally denied.
    Release,
    /// Test build configuration: allows bounded grants and captures up to the
    /// configured [`Limits`](crate::Limits).
    Test,
}

/// Scope granted to a session for screen capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CaptureScope {
    /// Permits capturing all outputs or any individual output or surface.
    AllOutputs,
    /// Permits capturing only the specified output.
    Output(OutputKey),
    /// Permits capturing only the specified surface.
    Surface(SurfaceKey),
}

/// Target requested by a [`Input::StartCapture`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CaptureTarget {
    /// Capture the full composed output across all outputs.
    AllOutputs,
    /// Capture one specific output.
    Output(OutputKey),
    /// Capture one specific surface.
    Surface(SurfaceKey),
}

impl CaptureScope {
    /// Returns `true` if and only if this grant scope authorizes `target`.
    pub const fn covers(self, target: CaptureTarget) -> bool {
        match (self, target) {
            (CaptureScope::AllOutputs, _) => true,
            (CaptureScope::Output(granted), CaptureTarget::Output(req)) => {
                granted.get() == req.get()
            }
            (CaptureScope::Surface(granted), CaptureTarget::Surface(req)) => {
                granted.get() == req.get()
            }
            (CaptureScope::Output(_), CaptureTarget::AllOutputs | CaptureTarget::Surface(_))
            | (CaptureScope::Surface(_), CaptureTarget::AllOutputs | CaptureTarget::Output(_)) => {
                false
            }
        }
    }
}

/// Inputs handled by [`CaptureAuth::step`](crate::CaptureAuth::step).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Input {
    /// Grants or replaces a session's capture role with scope and expiry.
    ///
    /// Replacing an existing grant revokes any active captures of that session
    /// no longer covered by `scope` and clamps surviving active captures'
    /// `expires_at` when shortened, without extending existing captures when
    /// lengthened. Denied calls mutate no state (including monotonic time).
    GrantRole {
        /// Recipient session.
        session: SessionKey,
        /// Authorized capture scope.
        scope: CaptureScope,
        /// Exclusive expiry timestamp (`now >= expires_at` is expired).
        expires_at: MonoTime,
        /// Current injected monotonic clock reading.
        now: MonoTime,
    },
    /// Revokes `session`'s capture role and terminates any of its active
    /// captures.
    RevokeRole {
        /// Session whose grant is revoked.
        session: SessionKey,
    },
    /// Requests starting a capture of `target` on behalf of `session`.
    StartCapture {
        /// Requesting session.
        session: SessionKey,
        /// Target to capture.
        target: CaptureTarget,
        /// Current injected monotonic clock reading.
        now: MonoTime,
    },
    /// Explicitly stops one active capture by its [`CaptureId`].
    ///
    /// The core does not bind `StopCapture` to a caller session; the outer
    /// display server must verify session ownership before forwarding a
    /// client-initiated stop request.
    StopCapture {
        /// Identifier of the active capture to terminate.
        capture_id: CaptureId,
    },
    /// Advances logical monotonic time and expires grants and active captures
    /// whose `expires_at <= now`.
    ///
    /// Monotonic time advances only on accepted time-bearing inputs; the outer
    /// server must submit `Tick { now }` before reading back pixels for any
    /// active capture so expired captures terminate prior to readback.
    Tick {
        /// Current injected monotonic clock reading.
        now: MonoTime,
    },
    /// Marks or unmarks `surface` as uncapturable (must be replaced with
    /// uniform substitute pixels in any capture output).
    ///
    /// The outer server must clear uncapturable marks when surfaces are
    /// destroyed and must fail closed (for example by stopping or denying
    /// capture, or applying substitute masking directly) if this step returns
    /// [`Rejection::UncapturableFull`].
    SetUncapturable {
        /// Target surface.
        surface: SurfaceKey,
        /// `true` to mark uncapturable, `false` to clear the mark.
        uncapturable: bool,
    },
    /// Notifies that `session` closed, revoking its grant and terminating all
    /// of its active captures.
    SessionClosed {
        /// Closed session.
        session: SessionKey,
    },
}

/// Why a `GrantRole` or `StartCapture` request was denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DenyReason {
    /// Core is configured in [`BuildProfile::Release`], where grantable roles
    /// are zero.
    ReleaseBuildDisabled,
    /// Session holds no active capture role.
    NoRole,
    /// Session's capture grant has expired (`now >= expires_at`).
    GrantExpired,
    /// Requested target is outside the session's granted [`CaptureScope`].
    ScopeMismatch,
    /// Grant table reached `Limits::grants`.
    GrantsFull,
    /// Active capture table reached `Limits::active_captures`.
    ActiveCapturesFull,
    /// `GrantRole` supplied `expires_at <= now`.
    InvalidExpiry,
    /// Monotonic [`CaptureId`] space reached [`CaptureId::MAX`].
    CaptureIdExhausted,
    /// Supplied `now` was strictly earlier than the core's last accepted
    /// monotonic time (reported via [`Output::CaptureDenied`] for `GrantRole`
    /// and `StartCapture`, and via [`Rejection::TimeRegressed`] for `Tick`).
    TimeRegressed,
}

/// Why an active capture terminated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StopReason {
    /// Stopped explicitly by [`Input::StopCapture`].
    ExplicitStop,
    /// Terminated because monotonic time reached or passed `expires_at`.
    Expired,
    /// Terminated because the owning session's role was revoked or narrowed.
    RoleRevoked,
    /// Terminated because the owning session closed.
    SessionClosed,
}

/// Outputs emitted in order by an accepted [`CaptureAuth::step`](crate::CaptureAuth::step).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Output {
    /// Capture request was authorized; outer layer must substitute pixels for
    /// every surface in `mask_surfaces` (sorted ascending by [`SurfaceKey`]).
    CaptureAllowed {
        /// Newly allocated monotonic capture identifier.
        capture_id: CaptureId,
        /// Sorted list of all currently uncapturable surfaces requiring
        /// pixel substitution.
        mask_surfaces: Vec<SurfaceKey>,
    },
    /// Grant or capture request was denied without mutating state.
    CaptureDenied {
        /// Requesting session.
        session: SessionKey,
        /// Reason for denial.
        reason: DenyReason,
    },
    /// Previously active capture has terminated.
    CaptureStopped {
        /// Identifier of the stopped capture.
        capture_id: CaptureId,
        /// Reason for termination.
        reason: StopReason,
    },
    /// Signal for the trusted indicator core: `true` when active captures
    /// become non-empty, `false` when the last active capture ends.
    IndicatorCaptureActive(bool),
    /// Updated sorted uncapturable mask emitted when `SetUncapturable` modifies
    /// the set while at least one capture is active.
    MaskUpdated {
        /// Current sorted list of all uncapturable surfaces.
        mask_surfaces: Vec<SurfaceKey>,
    },
}

/// Why a non-authorization input (`StopCapture`, `Tick`, `SetUncapturable`) was
/// rejected with state unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// `StopCapture` named a [`CaptureId`] that is not currently active.
    UnknownCapture,
    /// `Tick` supplied a timestamp earlier than the core's last monotonic time.
    TimeRegressed,
    /// `SetUncapturable` would exceed `Limits::uncapturable_surfaces`.
    ///
    /// Because rejecting a new uncapturable mark would otherwise allow real
    /// pixels of that surface to be captured, the outer server must fail
    /// closed on this rejection (deny or stop active captures, or substitute
    /// the surface directly) and prune marks for destroyed surfaces.
    UncapturableFull,
}

/// Outcome of one [`CaptureAuth::step`](crate::CaptureAuth::step).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Input was processed; contains ordered [`Output`] values.
    Accepted(Vec<Output>),
    /// Input violated a precondition; state is completely unchanged.
    Rejected(Rejection),
}
