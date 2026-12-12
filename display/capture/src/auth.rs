//! Core state machine and configuration limits of screenshot authorization.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;

use kosmo_types::MonoTime;

use crate::keys::{CaptureId, SessionKey, SurfaceKey};
use crate::step::{
    BuildProfile, CaptureScope, CaptureTarget, DenyReason, Input, Outcome, Output, Rejection,
    StopReason,
};

/// Number of capture roles grantable in a release build configuration: always
/// zero.
pub const RELEASE_GRANTABLE_ROLES: usize = 0;

/// Default maximum concurrent session grants in test builds.
pub const DEFAULT_MAX_GRANTS: usize = 4;

/// Default maximum concurrent active captures in test builds.
pub const DEFAULT_MAX_ACTIVE_CAPTURES: usize = 4;

/// Default maximum tracked uncapturable surfaces.
pub const DEFAULT_MAX_UNCAPTURABLE_SURFACES: usize = 64;

/// Why constructing [`CaptureAuth`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigError {
    /// `Limits::grants` was zero.
    ZeroGrantsLimit,
    /// `Limits::active_captures` was zero.
    ZeroActiveCapturesLimit,
    /// `Limits::uncapturable_surfaces` was zero.
    ZeroUncapturableLimit,
    /// Initial capture identifier was zero.
    ZeroInitialCaptureId,
}

/// Capacity bounds of a [`CaptureAuth`] instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Limits {
    /// Maximum simultaneous session grants (`>= 1`; effective grantable count
    /// in [`BuildProfile::Release`] is still `0`).
    pub grants: usize,
    /// Maximum simultaneous active captures (`>= 1`).
    pub active_captures: usize,
    /// Maximum tracked uncapturable surfaces (`>= 1`).
    pub uncapturable_surfaces: usize,
}

impl Limits {
    /// Default bounds (`4` grants, `4` active captures, `64` uncapturable
    /// surfaces).
    pub const DEFAULT: Limits = Limits {
        grants: DEFAULT_MAX_GRANTS,
        active_captures: DEFAULT_MAX_ACTIVE_CAPTURES,
        uncapturable_surfaces: DEFAULT_MAX_UNCAPTURABLE_SURFACES,
    };

    /// Validates that every bound is at least 1.
    pub const fn validate(self) -> Result<(), ConfigError> {
        if self.grants == 0 {
            return Err(ConfigError::ZeroGrantsLimit);
        }
        if self.active_captures == 0 {
            return Err(ConfigError::ZeroActiveCapturesLimit);
        }
        if self.uncapturable_surfaces == 0 {
            return Err(ConfigError::ZeroUncapturableLimit);
        }
        Ok(())
    }
}

/// Active capture role held by one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Grant {
    /// Authorized scope.
    pub scope: CaptureScope,
    /// Exclusive expiry timestamp (`now >= expires_at` is expired).
    pub expires_at: MonoTime,
}

/// Metadata of one currently running capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActiveCapture {
    /// Owning session.
    pub session: SessionKey,
    /// Authorized target being captured.
    pub target: CaptureTarget,
    /// Exclusive expiry timestamp (`now >= expires_at` stops the capture).
    pub expires_at: MonoTime,
}

/// Pure core state machine governing screenshot and screen-capture
/// authorization.
///
/// Enforces build-profile zero-role isolation, role/scope/expiry checks on
/// injected [`MonoTime`], uncapturable surface masking, iff active-capture
/// indicator signaling, session-close cleanup, and bounded capacity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureAuth {
    profile: BuildProfile,
    limits: Limits,
    last_time: MonoTime,
    next_capture_id: u64,
    grants: BTreeMap<SessionKey, Grant>,
    active: BTreeMap<CaptureId, ActiveCapture>,
    uncapturable: BTreeSet<SurfaceKey>,
}

impl CaptureAuth {
    /// Constructs a new [`CaptureAuth`] with `profile` and validated `limits`,
    /// starting at [`MonoTime::ZERO`] and [`CaptureId::FIRST`].
    pub fn new(profile: BuildProfile, limits: Limits) -> Result<CaptureAuth, ConfigError> {
        CaptureAuth::with_initial_capture_id(profile, limits, CaptureId::FIRST)
    }

    /// Constructs a release-profile [`CaptureAuth`] with zero grantable roles.
    pub fn for_release(limits: Limits) -> Result<CaptureAuth, ConfigError> {
        CaptureAuth::new(BuildProfile::Release, limits)
    }

    /// Constructs a [`CaptureAuth`] starting with `initial_capture_id`
    /// (`>= 1`) for deterministic [`CaptureId::MAX`] exhaustion testing.
    ///
    /// Production callers should construct instances with [`CaptureAuth::new`]
    /// or [`CaptureAuth::for_release`].
    #[doc(hidden)]
    pub fn with_initial_capture_id(
        profile: BuildProfile,
        limits: Limits,
        initial_capture_id: CaptureId,
    ) -> Result<CaptureAuth, ConfigError> {
        limits.validate()?;
        if initial_capture_id.get() == 0 {
            return Err(ConfigError::ZeroInitialCaptureId);
        }
        Ok(CaptureAuth {
            profile,
            limits,
            last_time: MonoTime::ZERO,
            next_capture_id: initial_capture_id.get(),
            grants: BTreeMap::new(),
            active: BTreeMap::new(),
            uncapturable: BTreeSet::new(),
        })
    }

    /// Processes one [`Input`] atomically, returning [`Outcome::Accepted`] with
    /// ordered outputs or [`Outcome::Rejected`] with state unchanged.
    pub fn step(&mut self, input: Input) -> Outcome {
        match input {
            Input::GrantRole {
                session,
                scope,
                expires_at,
                now,
            } => self.step_grant_role(session, scope, expires_at, now),
            Input::RevokeRole { session } => self.step_revoke_role(session),
            Input::StartCapture {
                session,
                target,
                now,
            } => self.step_start_capture(session, target, now),
            Input::StopCapture { capture_id } => self.step_stop_capture(capture_id),
            Input::Tick { now } => self.step_tick(now),
            Input::SetUncapturable {
                surface,
                uncapturable,
            } => self.step_set_uncapturable(surface, uncapturable),
            Input::SessionClosed { session } => self.step_session_closed(session),
        }
    }

    fn step_grant_role(
        &mut self,
        session: SessionKey,
        scope: CaptureScope,
        expires_at: MonoTime,
        now: MonoTime,
    ) -> Outcome {
        if self.profile == BuildProfile::Release {
            return denied(session, DenyReason::ReleaseBuildDisabled);
        }
        if now < self.last_time {
            return denied(session, DenyReason::TimeRegressed);
        }
        if expires_at <= now {
            return denied(session, DenyReason::InvalidExpiry);
        }
        let other_live_grants = self
            .grants
            .iter()
            .filter(|&(&existing_session, grant)| {
                existing_session != session && grant.expires_at > now
            })
            .count();
        if other_live_grants >= self.limits.grants {
            return denied(session, DenyReason::GrantsFull);
        }

        let was_active = !self.active.is_empty();
        let mut outputs = Vec::new();
        self.last_time = now;
        self.expire_at(now, &mut outputs);

        let revoked_ids: Vec<CaptureId> = self
            .active
            .iter()
            .filter(|(_, capture)| capture.session == session && !scope.covers(capture.target))
            .map(|(&id, _)| id)
            .collect();
        for capture_id in revoked_ids {
            self.active.remove(&capture_id);
            outputs.push(Output::CaptureStopped {
                capture_id,
                reason: StopReason::RoleRevoked,
            });
        }
        for capture in self.active.values_mut() {
            if capture.session == session && capture.expires_at > expires_at {
                capture.expires_at = expires_at;
            }
        }

        self.grants.insert(session, Grant { scope, expires_at });

        if was_active && self.active.is_empty() {
            outputs.push(Output::IndicatorCaptureActive(false));
        }
        Outcome::Accepted(outputs)
    }

    fn step_revoke_role(&mut self, session: SessionKey) -> Outcome {
        let was_active = !self.active.is_empty();
        self.grants.remove(&session);
        let mut outputs = Vec::new();
        self.stop_session_captures(session, StopReason::RoleRevoked, &mut outputs);
        if was_active && self.active.is_empty() {
            outputs.push(Output::IndicatorCaptureActive(false));
        }
        Outcome::Accepted(outputs)
    }

    fn step_start_capture(
        &mut self,
        session: SessionKey,
        target: CaptureTarget,
        now: MonoTime,
    ) -> Outcome {
        if self.profile == BuildProfile::Release {
            return denied(session, DenyReason::ReleaseBuildDisabled);
        }
        if now < self.last_time {
            return denied(session, DenyReason::TimeRegressed);
        }
        let Some(&grant) = self.grants.get(&session) else {
            return denied(session, DenyReason::NoRole);
        };
        if now >= grant.expires_at {
            return denied(session, DenyReason::GrantExpired);
        }
        if !grant.scope.covers(target) {
            return denied(session, DenyReason::ScopeMismatch);
        }
        let live_active = self
            .active
            .values()
            .filter(|capture| capture.expires_at > now)
            .count();
        if live_active >= self.limits.active_captures {
            return denied(session, DenyReason::ActiveCapturesFull);
        }
        if self.next_capture_id == u64::MAX {
            return denied(session, DenyReason::CaptureIdExhausted);
        }

        let was_active = !self.active.is_empty();
        let mut outputs = Vec::new();
        self.last_time = now;
        self.expire_at(now, &mut outputs);

        let capture_id = CaptureId::new(self.next_capture_id);
        self.next_capture_id += 1;
        self.active.insert(
            capture_id,
            ActiveCapture {
                session,
                target,
                expires_at: grant.expires_at,
            },
        );
        outputs.push(Output::CaptureAllowed {
            capture_id,
            mask_surfaces: self.mask_surfaces(),
        });
        if !was_active {
            outputs.push(Output::IndicatorCaptureActive(true));
        }
        Outcome::Accepted(outputs)
    }

    fn step_stop_capture(&mut self, capture_id: CaptureId) -> Outcome {
        if self.active.remove(&capture_id).is_none() {
            return Outcome::Rejected(Rejection::UnknownCapture);
        }
        let mut outputs = vec![Output::CaptureStopped {
            capture_id,
            reason: StopReason::ExplicitStop,
        }];
        if self.active.is_empty() {
            outputs.push(Output::IndicatorCaptureActive(false));
        }
        Outcome::Accepted(outputs)
    }

    fn step_tick(&mut self, now: MonoTime) -> Outcome {
        if now < self.last_time {
            return Outcome::Rejected(Rejection::TimeRegressed);
        }
        let was_active = !self.active.is_empty();
        let mut outputs = Vec::new();
        self.last_time = now;
        self.expire_at(now, &mut outputs);
        if was_active && self.active.is_empty() {
            outputs.push(Output::IndicatorCaptureActive(false));
        }
        Outcome::Accepted(outputs)
    }

    fn step_set_uncapturable(&mut self, surface: SurfaceKey, uncapturable: bool) -> Outcome {
        let changed = if uncapturable {
            if self.uncapturable.contains(&surface) {
                false
            } else {
                if self.uncapturable.len() >= self.limits.uncapturable_surfaces {
                    return Outcome::Rejected(Rejection::UncapturableFull);
                }
                self.uncapturable.insert(surface)
            }
        } else {
            self.uncapturable.remove(&surface)
        };

        if changed && !self.active.is_empty() {
            Outcome::Accepted(vec![Output::MaskUpdated {
                mask_surfaces: self.mask_surfaces(),
            }])
        } else {
            Outcome::Accepted(Vec::new())
        }
    }

    fn step_session_closed(&mut self, session: SessionKey) -> Outcome {
        let was_active = !self.active.is_empty();
        self.grants.remove(&session);
        let mut outputs = Vec::new();
        self.stop_session_captures(session, StopReason::SessionClosed, &mut outputs);
        if was_active && self.active.is_empty() {
            outputs.push(Output::IndicatorCaptureActive(false));
        }
        Outcome::Accepted(outputs)
    }

    fn expire_at(&mut self, now: MonoTime, outputs: &mut Vec<Output>) {
        let expired_ids: Vec<CaptureId> = self
            .active
            .iter()
            .filter(|(_, capture)| capture.expires_at <= now)
            .map(|(&id, _)| id)
            .collect();
        for capture_id in expired_ids {
            self.active.remove(&capture_id);
            outputs.push(Output::CaptureStopped {
                capture_id,
                reason: StopReason::Expired,
            });
        }
        let expired_grants: Vec<SessionKey> = self
            .grants
            .iter()
            .filter(|(_, grant)| grant.expires_at <= now)
            .map(|(&session, _)| session)
            .collect();
        for session in expired_grants {
            self.grants.remove(&session);
        }
    }

    fn stop_session_captures(
        &mut self,
        session: SessionKey,
        reason: StopReason,
        outputs: &mut Vec<Output>,
    ) {
        let matching_ids: Vec<CaptureId> = self
            .active
            .iter()
            .filter(|(_, capture)| capture.session == session)
            .map(|(&id, _)| id)
            .collect();
        for capture_id in matching_ids {
            self.active.remove(&capture_id);
            outputs.push(Output::CaptureStopped { capture_id, reason });
        }
    }

    /// Returns the build profile configured for this instance.
    pub const fn profile(&self) -> BuildProfile {
        self.profile
    }

    /// Returns the maximum number of grantable capture roles in the current
    /// build profile (`0` in [`BuildProfile::Release`], `limits.grants` in
    /// [`BuildProfile::Test`]).
    pub const fn grantable_roles(&self) -> usize {
        match self.profile {
            BuildProfile::Release => RELEASE_GRANTABLE_ROLES,
            BuildProfile::Test => self.limits.grants,
        }
    }

    /// Returns `true` if and only if at least one capture is currently active.
    pub fn capture_active(&self) -> bool {
        !self.active.is_empty()
    }

    /// Returns the configured [`Limits`].
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Returns the last monotonic timestamp accepted by this core.
    pub const fn last_time(&self) -> MonoTime {
        self.last_time
    }

    /// Returns the next monotonic [`CaptureId`] that will be allocated.
    pub const fn next_capture_id(&self) -> CaptureId {
        CaptureId::new(self.next_capture_id)
    }

    /// Returns the active grant held by `session`, if any.
    pub fn grant(&self, session: SessionKey) -> Option<Grant> {
        self.grants.get(&session).copied()
    }

    /// Returns all currently stored grants in ascending [`SessionKey`] order.
    pub const fn grants(&self) -> &BTreeMap<SessionKey, Grant> {
        &self.grants
    }

    /// Returns the active capture metadata for `capture_id`, if active.
    pub fn active_capture(&self, capture_id: CaptureId) -> Option<ActiveCapture> {
        self.active.get(&capture_id).copied()
    }

    /// Returns all active captures in ascending [`CaptureId`] order.
    pub const fn active_captures(&self) -> &BTreeMap<CaptureId, ActiveCapture> {
        &self.active
    }

    /// Returns whether `surface` is currently marked uncapturable.
    pub fn is_uncapturable(&self, surface: SurfaceKey) -> bool {
        self.uncapturable.contains(&surface)
    }

    /// Returns the sorted set of all currently uncapturable surfaces.
    pub const fn uncapturable_surfaces(&self) -> &BTreeSet<SurfaceKey> {
        &self.uncapturable
    }

    /// Returns the sorted vector of surfaces requiring pixel substitution.
    pub fn mask_surfaces(&self) -> Vec<SurfaceKey> {
        self.uncapturable.iter().copied().collect()
    }
}

fn denied(session: SessionKey, reason: DenyReason) -> Outcome {
    Outcome::Accepted(vec![Output::CaptureDenied { session, reason }])
}
