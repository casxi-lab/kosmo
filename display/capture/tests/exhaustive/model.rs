//! Independent reference model of the screenshot authorization pure core.
//!
//! Written directly from the authorization specification rules over plain
//! integers and ordered sets/maps, without sharing implementation code with
//! `kosmo_capture`.

use std::collections::{BTreeMap, BTreeSet};

use crate::record::{
    Event, Observed, ObservedCapture, ObservedGrant, ScopeProfile, ScopeTarget, Seen,
};
use crate::{Action, LIMITS, RootKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ModelGrant {
    scope: ScopeTarget,
    expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ModelCapture {
    session: usize,
    target: ScopeTarget,
    expires_at: u64,
}

/// Independent reference state machine for bounded exhaustive verification.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    profile: ScopeProfile,
    last_time: u64,
    next_id: u64,
    grants: BTreeMap<usize, ModelGrant>,
    active: BTreeMap<u64, ModelCapture>,
    uncapturable: BTreeSet<usize>,
}

impl Model {
    /// Constructs the initial reference state for `kind`.
    pub fn root(kind: RootKind) -> Model {
        match kind {
            RootKind::ReleaseEmpty => Model {
                profile: ScopeProfile::Release,
                last_time: 0,
                next_id: 1,
                grants: BTreeMap::new(),
                active: BTreeMap::new(),
                uncapturable: BTreeSet::new(),
            },
            RootKind::TestEmpty => Model {
                profile: ScopeProfile::Test,
                last_time: 0,
                next_id: 1,
                grants: BTreeMap::new(),
                active: BTreeMap::new(),
                uncapturable: BTreeSet::new(),
            },
            RootKind::TestSeeded => {
                let mut grants = BTreeMap::new();
                grants.insert(
                    0,
                    ModelGrant {
                        scope: ScopeTarget::AllOutputs,
                        expires_at: 20,
                    },
                );
                grants.insert(
                    1,
                    ModelGrant {
                        scope: ScopeTarget::Surface(0),
                        expires_at: 30,
                    },
                );
                let mut uncapturable = BTreeSet::new();
                uncapturable.insert(0);
                Model {
                    profile: ScopeProfile::Test,
                    last_time: 10,
                    next_id: 1,
                    grants,
                    active: BTreeMap::new(),
                    uncapturable,
                }
            }
        }
    }

    fn covers(scope: ScopeTarget, target: ScopeTarget) -> bool {
        match (scope, target) {
            (ScopeTarget::AllOutputs, _) => true,
            (ScopeTarget::Surface(a), ScopeTarget::Surface(b)) => a == b,
            (ScopeTarget::Surface(_), ScopeTarget::AllOutputs) => false,
        }
    }

    fn expire(&mut self, now: u64, events: &mut Vec<Event>) {
        let mut expired_caps = Vec::new();
        for (&cid, cap) in &self.active {
            if cap.expires_at <= now {
                expired_caps.push(cid);
            }
        }
        for cid in expired_caps {
            self.active.remove(&cid);
            events.push(Event::CaptureStopped {
                capture_id: cid,
                reason: "expired",
            });
        }
        let mut expired_grants = Vec::new();
        for (&sess, grant) in &self.grants {
            if grant.expires_at <= now {
                expired_grants.push(sess);
            }
        }
        for sess in expired_grants {
            self.grants.remove(&sess);
        }
    }

    fn stop_session(&mut self, session: usize, reason: &'static str, events: &mut Vec<Event>) {
        let mut ids = Vec::new();
        for (&cid, cap) in &self.active {
            if cap.session == session {
                ids.push(cid);
            }
        }
        for cid in ids {
            self.active.remove(&cid);
            events.push(Event::CaptureStopped {
                capture_id: cid,
                reason,
            });
        }
    }

    fn mask_vec(&self) -> Vec<usize> {
        self.uncapturable.iter().copied().collect()
    }

    /// Applies `action` according to the specification rules and returns the
    /// expected canonical outcome.
    pub fn step(&mut self, action: Action) -> Seen {
        match action {
            Action::Grant {
                session,
                scope,
                expires_at,
                now,
            } => {
                if self.profile == ScopeProfile::Release {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "release-build-disabled",
                    }]);
                }
                if now < self.last_time {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "time-regressed",
                    }]);
                }
                if expires_at <= now {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "invalid-expiry",
                    }]);
                }
                let other_live = self
                    .grants
                    .iter()
                    .filter(|&(&s, g)| s != session && g.expires_at > now)
                    .count();
                if other_live >= LIMITS.grants {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "grants-full",
                    }]);
                }

                let was_active = !self.active.is_empty();
                let mut events = Vec::new();
                self.last_time = now;
                self.expire(now, &mut events);

                let mut uncovered = Vec::new();
                for (&cid, cap) in &self.active {
                    if cap.session == session && !Self::covers(scope, cap.target) {
                        uncovered.push(cid);
                    }
                }
                for cid in uncovered {
                    self.active.remove(&cid);
                    events.push(Event::CaptureStopped {
                        capture_id: cid,
                        reason: "role-revoked",
                    });
                }
                for cap in self.active.values_mut() {
                    if cap.session == session && cap.expires_at > expires_at {
                        cap.expires_at = expires_at;
                    }
                }
                self.grants
                    .insert(session, ModelGrant { scope, expires_at });
                if was_active && self.active.is_empty() {
                    events.push(Event::IndicatorCaptureActive(false));
                }
                Seen::Accepted(events)
            }
            Action::Revoke(session) => {
                let was_active = !self.active.is_empty();
                self.grants.remove(&session);
                let mut events = Vec::new();
                self.stop_session(session, "role-revoked", &mut events);
                if was_active && self.active.is_empty() {
                    events.push(Event::IndicatorCaptureActive(false));
                }
                Seen::Accepted(events)
            }
            Action::Start {
                session,
                target,
                now,
            } => {
                if self.profile == ScopeProfile::Release {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "release-build-disabled",
                    }]);
                }
                if now < self.last_time {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "time-regressed",
                    }]);
                }
                let Some(&grant) = self.grants.get(&session) else {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "no-role",
                    }]);
                };
                if now >= grant.expires_at {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "grant-expired",
                    }]);
                }
                if !Self::covers(grant.scope, target) {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "scope-mismatch",
                    }]);
                }
                let live_active = self
                    .active
                    .values()
                    .filter(|cap| cap.expires_at > now)
                    .count();
                if live_active >= LIMITS.active_captures {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "active-captures-full",
                    }]);
                }
                if self.next_id == u64::MAX {
                    return Seen::Accepted(vec![Event::CaptureDenied {
                        session,
                        reason: "capture-id-exhausted",
                    }]);
                }

                let was_active = !self.active.is_empty();
                let mut events = Vec::new();
                self.last_time = now;
                self.expire(now, &mut events);

                let capture_id = self.next_id;
                self.next_id += 1;
                self.active.insert(
                    capture_id,
                    ModelCapture {
                        session,
                        target,
                        expires_at: grant.expires_at,
                    },
                );
                events.push(Event::CaptureAllowed {
                    capture_id,
                    mask_surfaces: self.mask_vec(),
                });
                if !was_active {
                    events.push(Event::IndicatorCaptureActive(true));
                }
                Seen::Accepted(events)
            }
            Action::Stop(capture_id) => {
                if self.active.remove(&capture_id).is_none() {
                    return Seen::Rejected("unknown-capture");
                }
                let mut events = vec![Event::CaptureStopped {
                    capture_id,
                    reason: "explicit-stop",
                }];
                if self.active.is_empty() {
                    events.push(Event::IndicatorCaptureActive(false));
                }
                Seen::Accepted(events)
            }
            Action::Tick(now) => {
                if now < self.last_time {
                    return Seen::Rejected("time-regressed");
                }
                let was_active = !self.active.is_empty();
                let mut events = Vec::new();
                self.last_time = now;
                self.expire(now, &mut events);
                if was_active && self.active.is_empty() {
                    events.push(Event::IndicatorCaptureActive(false));
                }
                Seen::Accepted(events)
            }
            Action::SetUncapturable {
                surface,
                uncapturable,
            } => {
                let changed = if uncapturable {
                    if self.uncapturable.contains(&surface) {
                        false
                    } else {
                        if self.uncapturable.len() >= LIMITS.uncapturable_surfaces {
                            return Seen::Rejected("uncapturable-full");
                        }
                        self.uncapturable.insert(surface)
                    }
                } else {
                    self.uncapturable.remove(&surface)
                };
                if changed && !self.active.is_empty() {
                    Seen::Accepted(vec![Event::MaskUpdated {
                        mask_surfaces: self.mask_vec(),
                    }])
                } else {
                    Seen::Accepted(Vec::new())
                }
            }
            Action::Close(session) => {
                let was_active = !self.active.is_empty();
                self.grants.remove(&session);
                let mut events = Vec::new();
                self.stop_session(session, "session-closed", &mut events);
                if was_active && self.active.is_empty() {
                    events.push(Event::IndicatorCaptureActive(false));
                }
                Seen::Accepted(events)
            }
        }
    }

    /// Projects the reference state into canonical [`Observed`].
    pub fn observed(&self) -> Observed {
        let grants = self
            .grants
            .iter()
            .map(|(&session, &g)| ObservedGrant {
                session,
                scope: g.scope,
                expires_at: g.expires_at,
            })
            .collect();
        let active = self
            .active
            .iter()
            .map(|(&capture_id, &c)| ObservedCapture {
                capture_id,
                session: c.session,
                target: c.target,
                expires_at: c.expires_at,
            })
            .collect();
        Observed {
            profile: self.profile,
            last_time: self.last_time,
            next_capture_id: self.next_id,
            capture_active: !self.active.is_empty(),
            grants,
            active,
            uncapturable: self.mask_vec(),
        }
    }
}
