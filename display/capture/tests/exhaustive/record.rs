//! Canonical representation and tokenization of `kosmo-capture` outcomes and
//! observable states for bounded exhaustive verification and frozen vectors.
//!
//! Tokens use only fixed domain names, never `Debug` output, so vectors remain
//! deterministic and replayable outside Rust.

use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureScope, CaptureTarget, DenyReason, Outcome, Output, Rejection,
    SessionKey, StopReason, SurfaceKey,
};

use crate::{Checked, SESSIONS, SURFACES};

/// Build profile reduced to the finite scope's tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopeProfile {
    Release,
    Test,
}

/// Scope or target kind within the finite exhaustive domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopeTarget {
    AllOutputs,
    Surface(usize),
}

/// One canonical output emitted by an accepted `CaptureAuth::step`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    CaptureAllowed {
        capture_id: u64,
        mask_surfaces: Vec<usize>,
    },
    CaptureDenied {
        session: usize,
        reason: &'static str,
    },
    CaptureStopped {
        capture_id: u64,
        reason: &'static str,
    },
    IndicatorCaptureActive(bool),
    MaskUpdated {
        mask_surfaces: Vec<usize>,
    },
}

/// Canonical outcome of one `CaptureAuth::step`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Accepted(Vec<Event>),
    Rejected(&'static str),
}

/// Canonical projection of a stored session grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedGrant {
    pub session: usize,
    pub scope: ScopeTarget,
    pub expires_at: u64,
}

/// Canonical projection of an active capture entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedCapture {
    pub capture_id: u64,
    pub session: usize,
    pub target: ScopeTarget,
    pub expires_at: u64,
}

/// Canonical observable state read through `CaptureAuth`'s public queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub profile: ScopeProfile,
    pub last_time: u64,
    pub next_capture_id: u64,
    pub capture_active: bool,
    pub grants: Vec<ObservedGrant>,
    pub active: Vec<ObservedCapture>,
    pub uncapturable: Vec<usize>,
}

/// Maps a session key to its index in `0..SESSIONS`.
pub fn session_index(key: SessionKey) -> Checked<usize> {
    usize::try_from(key.get())
        .ok()
        .filter(|idx| *idx < SESSIONS)
        .ok_or_else(|| format!("session key {key:?} is outside the exhaustive scope"))
}

/// Maps a surface key to its index in `0..SURFACES`.
pub fn surface_index(key: SurfaceKey) -> Checked<usize> {
    usize::try_from(key.get())
        .ok()
        .filter(|idx| *idx < SURFACES)
        .ok_or_else(|| format!("surface key {key:?} is outside the exhaustive scope"))
}

/// Canonical token name for a [`DenyReason`].
pub fn deny_name(reason: DenyReason) -> &'static str {
    match reason {
        DenyReason::ReleaseBuildDisabled => "release-build-disabled",
        DenyReason::NoRole => "no-role",
        DenyReason::GrantExpired => "grant-expired",
        DenyReason::ScopeMismatch => "scope-mismatch",
        DenyReason::GrantsFull => "grants-full",
        DenyReason::ActiveCapturesFull => "active-captures-full",
        DenyReason::InvalidExpiry => "invalid-expiry",
        DenyReason::CaptureIdExhausted => "capture-id-exhausted",
        DenyReason::TimeRegressed => "time-regressed",
    }
}

/// Canonical token name for a [`StopReason`].
pub fn stop_name(reason: StopReason) -> &'static str {
    match reason {
        StopReason::ExplicitStop => "explicit-stop",
        StopReason::Expired => "expired",
        StopReason::RoleRevoked => "role-revoked",
        StopReason::SessionClosed => "session-closed",
    }
}

/// Canonical token name for a [`Rejection`].
pub fn rejection_name(rejection: Rejection) -> &'static str {
    match rejection {
        Rejection::UnknownCapture => "unknown-capture",
        Rejection::TimeRegressed => "time-regressed",
        Rejection::UncapturableFull => "uncapturable-full",
    }
}

fn scope_target_from_scope(scope: CaptureScope) -> Checked<ScopeTarget> {
    match scope {
        CaptureScope::AllOutputs => Ok(ScopeTarget::AllOutputs),
        CaptureScope::Surface(u) => Ok(ScopeTarget::Surface(surface_index(u)?)),
        CaptureScope::Output(o) => Err(format!(
            "output scope {o:?} is outside the exhaustive scope"
        )),
    }
}

fn scope_target_from_target(target: CaptureTarget) -> Checked<ScopeTarget> {
    match target {
        CaptureTarget::AllOutputs => Ok(ScopeTarget::AllOutputs),
        CaptureTarget::Surface(u) => Ok(ScopeTarget::Surface(surface_index(u)?)),
        CaptureTarget::Output(o) => Err(format!(
            "output target {o:?} is outside the exhaustive scope"
        )),
    }
}

fn event(output: &Output) -> Checked<Event> {
    match output {
        Output::CaptureAllowed {
            capture_id,
            mask_surfaces,
        } => {
            let mut mask = Vec::with_capacity(mask_surfaces.len());
            for &surface in mask_surfaces {
                mask.push(surface_index(surface)?);
            }
            Ok(Event::CaptureAllowed {
                capture_id: capture_id.get(),
                mask_surfaces: mask,
            })
        }
        Output::CaptureDenied { session, reason } => Ok(Event::CaptureDenied {
            session: session_index(*session)?,
            reason: deny_name(*reason),
        }),
        Output::CaptureStopped { capture_id, reason } => Ok(Event::CaptureStopped {
            capture_id: capture_id.get(),
            reason: stop_name(*reason),
        }),
        Output::IndicatorCaptureActive(active) => Ok(Event::IndicatorCaptureActive(*active)),
        Output::MaskUpdated { mask_surfaces } => {
            let mut mask = Vec::with_capacity(mask_surfaces.len());
            for &surface in mask_surfaces {
                mask.push(surface_index(surface)?);
            }
            Ok(Event::MaskUpdated {
                mask_surfaces: mask,
            })
        }
    }
}

/// Projects a core outcome into canonical [`Seen`].
pub fn seen(outcome: &Outcome) -> Checked<Seen> {
    match outcome {
        Outcome::Accepted(outputs) => {
            let mut events = Vec::with_capacity(outputs.len());
            for out in outputs {
                events.push(event(out)?);
            }
            Ok(Seen::Accepted(events))
        }
        Outcome::Rejected(rejection) => Ok(Seen::Rejected(rejection_name(*rejection))),
    }
}

/// Projects a core's queryable state into canonical [`Observed`].
pub fn observed(core: &CaptureAuth) -> Checked<Observed> {
    let profile = match core.profile() {
        BuildProfile::Release => ScopeProfile::Release,
        BuildProfile::Test => ScopeProfile::Test,
    };
    let mut grants = Vec::with_capacity(core.grants().len());
    for (&session, &grant) in core.grants() {
        grants.push(ObservedGrant {
            session: session_index(session)?,
            scope: scope_target_from_scope(grant.scope)?,
            expires_at: grant.expires_at.as_nanos(),
        });
    }
    let mut active = Vec::with_capacity(core.active_captures().len());
    for (&capture_id, &cap) in core.active_captures() {
        active.push(ObservedCapture {
            capture_id: capture_id.get(),
            session: session_index(cap.session)?,
            target: scope_target_from_target(cap.target)?,
            expires_at: cap.expires_at.as_nanos(),
        });
    }
    let mut uncapturable = Vec::with_capacity(core.uncapturable_surfaces().len());
    for &surface in core.uncapturable_surfaces() {
        uncapturable.push(surface_index(surface)?);
    }
    Ok(Observed {
        profile,
        last_time: core.last_time().as_nanos(),
        next_capture_id: core.next_capture_id().get(),
        capture_active: core.capture_active(),
        grants,
        active,
        uncapturable,
    })
}

fn mask_token(surfaces: &[usize]) -> String {
    if surfaces.is_empty() {
        "none".to_string()
    } else {
        surfaces
            .iter()
            .map(|u| format!("u{u}"))
            .collect::<Vec<_>>()
            .join("+")
    }
}

fn target_token(target: ScopeTarget) -> String {
    match target {
        ScopeTarget::AllOutputs => "all".to_string(),
        ScopeTarget::Surface(u) => format!("u{u}"),
    }
}

impl Event {
    /// Formats one output event into its canonical TSV token.
    pub fn token(&self) -> String {
        match self {
            Event::CaptureAllowed {
                capture_id,
                mask_surfaces,
            } => format!("allowed:c{capture_id}:{}", mask_token(mask_surfaces)),
            Event::CaptureDenied { session, reason } => format!("denied:s{session}:{reason}"),
            Event::CaptureStopped { capture_id, reason } => {
                format!("stopped:c{capture_id}:{reason}")
            }
            Event::IndicatorCaptureActive(true) => "ind:on".to_string(),
            Event::IndicatorCaptureActive(false) => "ind:off".to_string(),
            Event::MaskUpdated { mask_surfaces } => {
                format!("mask-updated:{}", mask_token(mask_surfaces))
            }
        }
    }
}

impl Seen {
    /// Serializes the step outcome into its canonical TSV column string.
    pub fn tokens(&self) -> String {
        match self {
            Seen::Accepted(events) if events.is_empty() => "-".to_string(),
            Seen::Accepted(events) => events
                .iter()
                .map(Event::token)
                .collect::<Vec<_>>()
                .join(";"),
            Seen::Rejected(reason) => format!("rejected:{reason}"),
        }
    }
}

impl Observed {
    /// Serializes observable state as
    /// `<profile>/<last_time>/<next_id>/<ind>/<grants>/<active>/<uncapturable>`.
    pub fn tokens(&self) -> String {
        let profile = match self.profile {
            ScopeProfile::Release => "rel",
            ScopeProfile::Test => "test",
        };
        let ind = if self.capture_active { "on" } else { "off" };
        let grants = if self.grants.is_empty() {
            "none".to_string()
        } else {
            self.grants
                .iter()
                .map(|g| format!("s{}:{}.{}", g.session, target_token(g.scope), g.expires_at))
                .collect::<Vec<_>>()
                .join("+")
        };
        let active = if self.active.is_empty() {
            "none".to_string()
        } else {
            self.active
                .iter()
                .map(|c| {
                    format!(
                        "c{}:s{}.{}.{}",
                        c.capture_id,
                        c.session,
                        target_token(c.target),
                        c.expires_at
                    )
                })
                .collect::<Vec<_>>()
                .join("+")
        };
        let mask = mask_token(&self.uncapturable);
        format!(
            "{profile}/{}/{}/{ind}/{grants}/{active}/{mask}",
            self.last_time, self.next_capture_id
        )
    }
}
