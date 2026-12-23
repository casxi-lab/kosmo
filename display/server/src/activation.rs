//! Deterministic, bounded activation credential tracker enforcing freshness
//! invariants across focus transfers.
//!
//! Credentials bind an issuing session, target view/session, focus generation,
//! input serial, and monotonic timestamp. A credential grants focus at most
//! once and only while unexpired, unrevoked, owned by open sessions, matching
//! the requested target view, and matching both the current [`FocusGen`] and
//! latest user input serial. Any failure degrades to
//! [`ActivationOutcome::HighlightOnly`] without stealing keyboard focus.

use alloc::collections::{BTreeMap, VecDeque};

use kosmo_types::FocusGen;

use crate::session::ServerSessionId;

/// Default maximum number of live activation credentials retained concurrently.
pub const DEFAULT_MAX_ACTIVATION_TOKENS: usize = 32;

/// Default monotonic time-to-live (`5 s` in nanoseconds) for activation credentials.
pub const DEFAULT_ACTIVATION_TTL_NS: u64 = 5_000_000_000;

/// Monotonic server-assigned activation credential identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActivationTokenId(pub u64);

/// Typed reason an activation credential could not be issued or could not grant focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActivationError {
    /// Issuing session does not currently hold keyboard focus.
    RequesterNotFocused,
    /// Active credential table reached its configured capacity bound.
    TokenTableFull,
    /// Credential age strictly exceeded the configured time-to-live.
    Expired,
    /// Credential was already consumed, explicitly revoked, or never issued.
    AlreadyUsed,
    /// Focus generation changed after credential issuance.
    StaleGeneration,
    /// Newer user input arrived after credential issuance.
    StaleInputSerial,
    /// Consumption targeted a view other than the view bound to the credential.
    TargetMismatch,
    /// Issuing or target session closed before consumption.
    SessionClosed,
}

/// Result of attempting to consume an activation credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivationOutcome {
    /// Credential satisfied every freshness check and authorizes focus transfer.
    FocusGranted {
        /// Target view authorized to receive focus.
        target_view: u64,
        /// Owning session of `target_view`.
        target_session: ServerSessionId,
    },
    /// Credential failed freshness or scope validation; caller must not steal
    /// focus and may only surface a non-intrusive attention cue.
    HighlightOnly(ActivationError),
}

/// Read-only metadata snapshot of a live activation credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivationTokenSnapshot {
    pub issuer_session: ServerSessionId,
    pub target_session: ServerSessionId,
    pub target_view: u64,
    pub issued_gen: FocusGen,
    pub issued_input_serial: u64,
    pub issued_at: u64,
}

/// Read-only status of an [`ActivationTokenId`] queried directly from
/// [`ActivationTracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationTokenStatus {
    /// Credential is currently live in the tracker.
    Live(ActivationTokenSnapshot),
    /// Credential was retired with the recorded terminal error.
    Retired(ActivationError),
    /// Credential ID has never been observed (or its retirement record was evicted).
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TokenRecord {
    issuer_session: ServerSessionId,
    target_session: ServerSessionId,
    target_view: u64,
    issued_gen: FocusGen,
    issued_input_serial: u64,
    issued_at: u64,
}

/// Bounded, deterministic activation credential state machine.
///
/// Memory usage is strictly bounded by `max_tokens` live credentials plus a
/// fixed-cap ring of retired credential statuses so repeated connect/close
/// cycles never grow unboundedly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivationTracker {
    max_tokens: usize,
    max_retired: usize,
    ttl_ticks: u64,
    next_token_id: u64,
    live_tokens: BTreeMap<ActivationTokenId, TokenRecord>,
    retired_status: BTreeMap<ActivationTokenId, ActivationError>,
    retired_order: VecDeque<ActivationTokenId>,
}

impl Default for ActivationTracker {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ACTIVATION_TOKENS, DEFAULT_ACTIVATION_TTL_NS)
    }
}

impl ActivationTracker {
    /// Creates an empty tracker capped at `max_tokens.max(1)` live credentials
    /// with time-to-live `ttl_ticks` (in monotonic clock units).
    pub fn new(max_tokens: usize, ttl_ticks: u64) -> Self {
        let cap = max_tokens.max(1);
        let max_retired = cap.saturating_mul(8).max(32);
        Self {
            max_tokens: cap,
            max_retired,
            ttl_ticks,
            next_token_id: 1,
            live_tokens: BTreeMap::new(),
            retired_status: BTreeMap::new(),
            retired_order: VecDeque::new(),
        }
    }

    /// Configured maximum number of simultaneously live credentials.
    pub const fn max_tokens(&self) -> usize {
        self.max_tokens
    }

    /// Configured credential time-to-live in monotonic clock units.
    pub const fn ttl_ticks(&self) -> u64 {
        self.ttl_ticks
    }

    /// Updates the credential time-to-live for subsequent expiry checks.
    pub const fn set_ttl_ticks(&mut self, ttl_ticks: u64) {
        self.ttl_ticks = ttl_ticks;
    }

    /// Number of currently live (unconsumed, unrevoked, unretired) credentials.
    pub fn live_count(&self) -> usize {
        self.live_tokens.len()
    }

    /// Whether `token` is still present in the live credential table.
    pub fn is_live(&self, token: ActivationTokenId) -> bool {
        self.live_tokens.contains_key(&token)
    }

    /// Read-only status of `token` directly from the tracker's internal state.
    pub fn token_status(&self, token: ActivationTokenId) -> ActivationTokenStatus {
        if let Some(&rec) = self.live_tokens.get(&token) {
            return ActivationTokenStatus::Live(ActivationTokenSnapshot {
                issuer_session: rec.issuer_session,
                target_session: rec.target_session,
                target_view: rec.target_view,
                issued_gen: rec.issued_gen,
                issued_input_serial: rec.issued_input_serial,
                issued_at: rec.issued_at,
            });
        }
        if let Some(&reason) = self.retired_status.get(&token) {
            return ActivationTokenStatus::Retired(reason);
        }
        ActivationTokenStatus::Unknown
    }

    /// Issues a one-shot activation credential from `issuer_session` for
    /// `(target_session, target_view)` stamped with `(current_gen, latest_input_serial, now)`.
    ///
    /// Rejects with:
    /// - [`ActivationError::RequesterNotFocused`] if `focused_session != Some(issuer_session)`.
    /// - [`ActivationError::SessionClosed`] if `target_session_open == false`.
    /// - [`ActivationError::TokenTableFull`] if `max_tokens` unexpired credentials are live.
    #[allow(
        clippy::too_many_arguments,
        reason = "binds issuer, focus state, target identity, generation, input serial, and clock"
    )]
    pub fn issue_token(
        &mut self,
        issuer_session: ServerSessionId,
        focused_session: Option<ServerSessionId>,
        target_session: ServerSessionId,
        target_session_open: bool,
        target_view: u64,
        current_gen: FocusGen,
        latest_input_serial: u64,
        now: u64,
    ) -> Result<ActivationTokenId, ActivationError> {
        if focused_session != Some(issuer_session) {
            return Err(ActivationError::RequesterNotFocused);
        }
        if !target_session_open {
            return Err(ActivationError::SessionClosed);
        }
        self.prune_expired(now);
        if self.live_tokens.len() >= self.max_tokens {
            return Err(ActivationError::TokenTableFull);
        }
        let id = ActivationTokenId(self.next_token_id);
        self.next_token_id = self.next_token_id.saturating_add(1).max(1);
        self.live_tokens.insert(
            id,
            TokenRecord {
                issuer_session,
                target_session,
                target_view,
                issued_gen: current_gen,
                issued_input_serial: latest_input_serial,
                issued_at: now,
            },
        );
        Ok(id)
    }

    /// Validates and consumes `token` for `target_view` against the current
    /// `(current_gen, latest_input_serial, now)`.
    ///
    /// On success, the credential is permanently retired as used and
    /// [`ActivationOutcome::FocusGranted`] is returned. On any validation failure,
    /// [`ActivationOutcome::HighlightOnly`] is returned and focus must remain
    /// unchanged.
    pub fn consume_token(
        &mut self,
        token: ActivationTokenId,
        target_view: u64,
        current_gen: FocusGen,
        latest_input_serial: u64,
        now: u64,
    ) -> ActivationOutcome {
        let Some(&record) = self.live_tokens.get(&token) else {
            let reason = self
                .retired_status
                .get(&token)
                .copied()
                .unwrap_or(ActivationError::AlreadyUsed);
            return ActivationOutcome::HighlightOnly(reason);
        };
        if target_view != record.target_view {
            self.live_tokens.remove(&token);
            self.record_retired(token, ActivationError::TargetMismatch);
            return ActivationOutcome::HighlightOnly(ActivationError::TargetMismatch);
        }
        if now.saturating_sub(record.issued_at) > self.ttl_ticks {
            self.live_tokens.remove(&token);
            self.record_retired(token, ActivationError::Expired);
            return ActivationOutcome::HighlightOnly(ActivationError::Expired);
        }
        if current_gen != record.issued_gen {
            self.live_tokens.remove(&token);
            self.record_retired(token, ActivationError::StaleGeneration);
            return ActivationOutcome::HighlightOnly(ActivationError::StaleGeneration);
        }
        if latest_input_serial != record.issued_input_serial {
            self.live_tokens.remove(&token);
            self.record_retired(token, ActivationError::StaleInputSerial);
            return ActivationOutcome::HighlightOnly(ActivationError::StaleInputSerial);
        }
        self.live_tokens.remove(&token);
        self.record_retired(token, ActivationError::AlreadyUsed);
        ActivationOutcome::FocusGranted {
            target_view: record.target_view,
            target_session: record.target_session,
        }
    }

    /// Explicitly revokes a live credential so subsequent consumption attempts
    /// degrade to [`ActivationOutcome::HighlightOnly`] with [`ActivationError::AlreadyUsed`].
    pub fn revoke_token(&mut self, token: ActivationTokenId) -> bool {
        if self.live_tokens.remove(&token).is_some() {
            self.record_retired(token, ActivationError::AlreadyUsed);
            true
        } else {
            false
        }
    }

    /// Invalidates every live credential issued by or targeting `session`,
    /// retiring each with [`ActivationError::SessionClosed`].
    pub fn on_session_closed(&mut self, session: ServerSessionId) -> usize {
        let victims: Vec<ActivationTokenId> = self
            .live_tokens
            .iter()
            .filter_map(|(&id, rec)| {
                (rec.issuer_session == session || rec.target_session == session).then_some(id)
            })
            .collect();
        let count = victims.len();
        for id in victims {
            self.live_tokens.remove(&id);
            self.record_retired(id, ActivationError::SessionClosed);
        }
        count
    }

    /// Invalidates every live credential bound to a destroyed `view_id`,
    /// retiring each with [`ActivationError::SessionClosed`].
    pub fn on_view_destroyed(&mut self, view_id: u64) -> usize {
        let victims: Vec<ActivationTokenId> = self
            .live_tokens
            .iter()
            .filter_map(|(&id, rec)| (rec.target_view == view_id).then_some(id))
            .collect();
        let count = victims.len();
        for id in victims {
            self.live_tokens.remove(&id);
            self.record_retired(id, ActivationError::SessionClosed);
        }
        count
    }

    /// Removes expired live credentials as of `now`, retiring each with
    /// [`ActivationError::Expired`].
    pub fn prune_expired(&mut self, now: u64) -> usize {
        let expired: Vec<ActivationTokenId> = self
            .live_tokens
            .iter()
            .filter_map(|(&id, rec)| {
                (now.saturating_sub(rec.issued_at) > self.ttl_ticks).then_some(id)
            })
            .collect();
        let count = expired.len();
        for id in expired {
            self.live_tokens.remove(&id);
            self.record_retired(id, ActivationError::Expired);
        }
        count
    }

    fn record_retired(&mut self, token: ActivationTokenId, reason: ActivationError) {
        if self.retired_status.insert(token, reason).is_none() {
            if self.retired_order.len() >= self.max_retired
                && let Some(evicted) = self.retired_order.pop_front()
            {
                self.retired_status.remove(&evicted);
            }
            self.retired_order.push_back(token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_freshness_negatives() {
        let s1 = ServerSessionId(1);
        let s2 = ServerSessionId(2);
        let v1 = 1_u64;
        let v2 = 2_u64;

        // 1. Unfocused requester cannot issue a credential.
        let mut tracker = ActivationTracker::new(2, 2);
        assert_eq!(
            tracker.issue_token(s2, Some(s1), s1, true, v1, FocusGen::new(1), 0, 0),
            Err(ActivationError::RequesterNotFocused)
        );
        assert_eq!(
            tracker.issue_token(s1, None, s2, true, v2, FocusGen::new(1), 0, 0),
            Err(ActivationError::RequesterNotFocused)
        );
        assert_eq!(tracker.live_count(), 0);

        // 2. Fresh credential succeeds once and refuses replay (AlreadyUsed).
        let tok1 = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(1), 0, 0)
            .expect("focused issuer succeeds");
        assert_eq!(
            tracker.consume_token(tok1, v2, FocusGen::new(1), 0, 2),
            ActivationOutcome::FocusGranted {
                target_view: v2,
                target_session: s2,
            }
        );
        assert_eq!(
            tracker.consume_token(tok1, v2, FocusGen::new(1), 0, 2),
            ActivationOutcome::HighlightOnly(ActivationError::AlreadyUsed)
        );

        // 3. Expired credential (age > TTL_TICKS) degrades to HighlightOnly(Expired).
        let tok_exp = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("issue for expiry check");
        assert_eq!(
            tracker.consume_token(tok_exp, v2, FocusGen::new(2), 1, 13),
            ActivationOutcome::HighlightOnly(ActivationError::Expired)
        );

        // 4. Stale focus generation degrades to HighlightOnly(StaleGeneration) and retires slot.
        let tok_gen = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("issue for generation check");
        assert_eq!(
            tracker.consume_token(tok_gen, v2, FocusGen::new(3), 1, 10),
            ActivationOutcome::HighlightOnly(ActivationError::StaleGeneration)
        );
        assert_eq!(tracker.live_count(), 0);
        assert_eq!(
            tracker.token_status(tok_gen),
            ActivationTokenStatus::Retired(ActivationError::StaleGeneration)
        );

        // 5. Newer user input serial degrades to HighlightOnly(StaleInputSerial) and retires slot.
        let tok_ser = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("issue for serial check");
        assert_eq!(
            tracker.consume_token(tok_ser, v2, FocusGen::new(2), 2, 10),
            ActivationOutcome::HighlightOnly(ActivationError::StaleInputSerial)
        );
        assert_eq!(tracker.live_count(), 0);

        // 6. Target view mismatch degrades to HighlightOnly(TargetMismatch) and retires slot.
        let tok_tgt = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("issue for target check");
        assert_eq!(
            tracker.consume_token(tok_tgt, v1, FocusGen::new(2), 1, 10),
            ActivationOutcome::HighlightOnly(ActivationError::TargetMismatch)
        );
        assert_eq!(tracker.live_count(), 0);

        // 7. Capacity bound enforced at MAX_TOKENS = 2.
        let tok_live = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("first live slot succeeds");
        let tok_cap = tracker
            .issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10)
            .expect("second live slot succeeds");
        assert_eq!(tracker.live_count(), 2);
        assert_eq!(
            tracker.issue_token(s1, Some(s1), s2, true, v2, FocusGen::new(2), 1, 10),
            Err(ActivationError::TokenTableFull)
        );
        assert!(tracker.revoke_token(tok_cap));
        assert_eq!(
            tracker.consume_token(tok_cap, v2, FocusGen::new(2), 1, 10),
            ActivationOutcome::HighlightOnly(ActivationError::AlreadyUsed)
        );

        // 8. Closed session invalidates live credentials with SessionClosed.
        assert_eq!(tracker.on_session_closed(s1), 1);
        assert_eq!(
            tracker.consume_token(tok_live, v2, FocusGen::new(2), 1, 10),
            ActivationOutcome::HighlightOnly(ActivationError::SessionClosed)
        );
        assert_eq!(
            tracker.issue_token(s2, Some(s2), s1, false, v1, FocusGen::new(3), 1, 10),
            Err(ActivationError::SessionClosed)
        );
    }
}
