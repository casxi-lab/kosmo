//! Independent reference model for bounded exhaustive exploration of
//! `kosmo-clipboard`.
//!
//! Written directly from the specification rules using independent state
//! representations (fixed-size arrays for per-session pending counts,
//! independently maintained quota ledgers updated strictly from emitted
//! `QuotaDelta` events, and boolean type-offer masks) without sharing any
//! logic with `display/clipboard/src/`.

use crate::record::{ClearKind, Event, Observed, ObservedSnap, ScopeType, Seen};
use crate::{
    Action, CLIENTS, Checked, MAX_PAYLOAD, MAX_PENDING, MAX_TYPES, PROVIDER_QUOTA, Root,
    SerialKind, SetSpec, TYPES, VersionExpect, old_version,
};

/// Sealed snapshot tracked by the reference model.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ModelSnap {
    version: u64,
    owner: Option<usize>,
    /// Offered types in ascending scope index order (exact mask for `TYPES = 2`).
    offers: [bool; TYPES],
    payload: Vec<u8>,
}

/// Independent reference state machine for the clipboard scope.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    epoch: u64,
    version: u64,
    restricted: bool,
    snap: Option<ModelSnap>,
    /// Independent per-session quota ledger updated strictly from emitted
    /// `QuotaDelta` outputs so quota conservation is cross-checked on every
    /// transition.
    quota_ledger: [usize; CLIENTS],
    /// Fixed-size array of per-session pending read counts.
    pending: [usize; CLIENTS],
}

impl Model {
    /// Builds the reference model for `root`.
    pub fn root(root: &Root) -> Model {
        Model {
            epoch: root.epoch,
            version: root.initial_version,
            restricted: false,
            snap: None,
            quota_ledger: [0; CLIENTS],
            pending: [0; CLIENTS],
        }
    }

    /// Projects the model's current state into [`Observed`].
    pub fn observed(&self) -> Observed {
        let snapshot = self.snap.as_ref().map(|snap| {
            let mut types = Vec::new();
            for (idx, &offered) in snap.offers.iter().enumerate() {
                if offered {
                    types.push(ScopeType(idx));
                }
            }
            ObservedSnap {
                version: snap.version,
                provider: snap.owner,
                types,
                byte_len: snap.payload.len(),
            }
        });
        Observed {
            version: self.version,
            restricted: self.restricted,
            snapshot,
            quota: self.quota_ledger,
            pending: self.pending,
        }
    }

    /// Total pending reads across all scope sessions.
    fn total_pending(&self) -> usize {
        self.pending.iter().sum()
    }

    /// Applies a signed `QuotaDelta` to the independent ledger, rejecting any
    /// negative balance or overflow.
    fn apply_quota_delta(&mut self, session: usize, delta_bytes: i64) -> Checked {
        if delta_bytes == 0 {
            return Err("reference model emitted a zero QuotaDelta".to_string());
        }
        let current = i64::try_from(self.quota_ledger[session])
            .map_err(|_| "quota ledger exceeds i64".to_string())?;
        let next = current
            .checked_add(delta_bytes)
            .ok_or_else(|| "quota ledger arithmetic overflow".to_string())?;
        if next < 0 {
            return Err(format!(
                "quota ledger underflow for s{session}: {current} + {delta_bytes}"
            ));
        }
        self.quota_ledger[session] =
            usize::try_from(next).map_err(|_| "quota ledger conversion failed".to_string())?;
        Ok(())
    }

    /// Executes one scope action according to the clipboard mediation rules.
    pub fn step(&mut self, action: Action) -> Checked<Seen> {
        match action {
            Action::Set {
                session,
                focused,
                serial,
                spec,
            } => self.step_set(session, focused, serial, spec),
            Action::Read {
                session,
                focused,
                serial,
                wanted,
                expect,
            } => self.step_read(session, focused, serial, wanted, expect),
            Action::CompleteRead(session) => self.step_complete_read(session),
            Action::ProviderExit(session) => self.step_provider_exit(session),
            Action::ProviderRevoke(session) => self.step_provider_revoke(session),
            Action::RestrictedMode(entered) => self.step_restricted_mode(entered),
        }
    }

    fn step_set(
        &mut self,
        session: usize,
        focused: Option<usize>,
        serial: SerialKind,
        spec: SetSpec,
    ) -> Checked<Seen> {
        // Gate 1: focus.
        if focused != Some(session) {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "not-focused",
            });
        }
        // Gate 2: fresh input serial.
        if serial == SerialKind::Stale {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "stale-input-serial",
            });
        }

        let (offers, payload, type_count): ([bool; TYPES], Vec<u8>, usize) = match spec {
            SetSpec::SingleT0Len2 => ([true, false], vec![b'a', b'a'], 1),
            SetSpec::BothTypesLen3 => ([true, true], vec![b'a', b'a', b'a'], 2),
            SetSpec::SingleT1Len1 => ([false, true], vec![b'b'], 1),
            SetSpec::SingleT0Len0 => ([true, false], Vec::new(), 1),
            SetSpec::OverQuotaLen4 => ([true, false], vec![b'a'; 4], 1),
            SetSpec::OverBytesLen5 => ([true, false], vec![b'a'; 5], 1),
            SetSpec::OverTypes3 => ([true, true], vec![b'a'], 3),
        };

        // Bounds: payload length, non-empty types, type count, provider quota.
        if payload.len() > MAX_PAYLOAD {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "payload-too-large",
            });
        }
        if type_count == 0 {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "empty-types",
            });
        }
        if type_count > MAX_TYPES {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "too-many-types",
            });
        }
        if payload.len() > PROVIDER_QUOTA {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "quota-exceeded",
            });
        }

        // Monotonic non-wrapping version.
        let Some(next_version) = self.version.checked_add(1) else {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "version-exhausted",
            });
        };

        let mut events = Vec::new();
        // Refund old live owner strictly before charging new owner.
        if let Some(old) = self.snap.take()
            && let Some(old_owner) = old.owner
            && !old.payload.is_empty()
        {
            let refund = -(old.payload.len() as i64);
            self.apply_quota_delta(old_owner, refund)?;
            events.push(Event::QuotaDelta {
                session: old_owner,
                delta_bytes: refund,
            });
        }
        if !payload.is_empty() {
            let charge = payload.len() as i64;
            self.apply_quota_delta(session, charge)?;
            events.push(Event::QuotaDelta {
                session,
                delta_bytes: charge,
            });
        }

        let charged_bytes = payload.len() as u64;
        self.version = next_version;
        self.snap = Some(ModelSnap {
            version: next_version,
            owner: Some(session),
            offers,
            payload,
        });
        events.push(Event::SnapshotStored {
            version: next_version,
            charged_bytes,
        });
        Ok(Seen::Accepted(events))
    }

    fn step_read(
        &mut self,
        session: usize,
        focused: Option<usize>,
        serial: SerialKind,
        wanted: usize,
        expect: VersionExpect,
    ) -> Checked<Seen> {
        if focused != Some(session) {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "not-focused",
            });
        }
        if serial == SerialKind::Stale {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "stale-input-serial",
            });
        }
        if self.total_pending() >= MAX_PENDING {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "pending-reads-exceeded",
            });
        }
        let Some(snap) = &self.snap else {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "empty",
            });
        };
        let expected_ver = match expect {
            VersionExpect::Any => None,
            VersionExpect::Current => Some(self.version),
            VersionExpect::Old => Some(old_version(self.version)),
        };
        if let Some(expected) = expected_ver
            && expected != snap.version
        {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "version-mismatch",
            });
        }
        if !snap.offers[wanted] {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "type-not-offered",
            });
        }

        self.pending[session] += 1;
        Ok(Seen::Accepted(vec![Event::SnapshotDelivered {
            session,
            type_tag: ScopeType(wanted),
            version: snap.version,
            payload: snap.payload.clone(),
        }]))
    }

    fn step_complete_read(&mut self, session: usize) -> Checked<Seen> {
        if self.pending[session] == 0 {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "no-pending-read",
            });
        }
        self.pending[session] -= 1;
        Ok(Seen::Accepted(Vec::new()))
    }

    fn step_provider_exit(&mut self, session: usize) -> Checked<Seen> {
        self.pending[session] = 0;
        let mut events = Vec::new();
        if let Some(snap) = &mut self.snap
            && snap.owner == Some(session)
        {
            snap.owner = None;
            if !snap.payload.is_empty() {
                let refund = -(snap.payload.len() as i64);
                self.apply_quota_delta(session, refund)?;
                events.push(Event::QuotaDelta {
                    session,
                    delta_bytes: refund,
                });
            }
        }
        Ok(Seen::Accepted(events))
    }

    fn step_provider_revoke(&mut self, session: usize) -> Checked<Seen> {
        let Some(snap) = &self.snap else {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "not-provider",
            });
        };
        if snap.owner != Some(session) {
            return Ok(Seen::Denied {
                session: Some(session),
                reason: "not-provider",
            });
        }
        let len = snap.payload.len();
        self.snap = None;

        let mut events = Vec::new();
        if len > 0 {
            let refund = -(len as i64);
            self.apply_quota_delta(session, refund)?;
            events.push(Event::QuotaDelta {
                session,
                delta_bytes: refund,
            });
        }
        events.push(Event::Cleared(ClearKind::ProviderRevoked));
        Ok(Seen::Accepted(events))
    }

    fn step_restricted_mode(&mut self, entered: bool) -> Checked<Seen> {
        if self.restricted == entered {
            return Ok(Seen::Accepted(Vec::new()));
        }
        self.restricted = entered;
        self.pending = [0; CLIENTS];

        let mut events = Vec::new();
        if let Some(cleared) = self.snap.take()
            && let Some(owner) = cleared.owner
            && !cleared.payload.is_empty()
        {
            let refund = -(cleared.payload.len() as i64);
            self.apply_quota_delta(owner, refund)?;
            events.push(Event::QuotaDelta {
                session: owner,
                delta_bytes: refund,
            });
        }
        let kind = if entered {
            ClearKind::RestrictedEntered
        } else {
            ClearKind::RestrictedExited
        };
        events.push(Event::Cleared(kind));
        Ok(Seen::Accepted(events))
    }
}
