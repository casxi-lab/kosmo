//! Bounded exhaustive exploration of activation credential freshness invariants
//! in [`kosmo_server::ActivationTracker`] against an independent reference model.
//!
//! Scope:
//! - Two sessions (`S1`, `S2`) and two views (`V1` owned by `S1`, `V2` owned by `S2`).
//! - `MAX_TOKENS = 2`, `TTL_TICKS = 2`, `MAX_CLOCK = 3`, `MAX_STEPS = 5`.
//! - Initial state: `S1/V1` focused, `gen = 1`, `latest_input_serial = 0`, `now = 0`,
//!   both sessions open, both token slots empty.
//! - Ten atomic actions explored breadth-first from every state at depth `< MAX_STEPS`:
//!   1. `issue:s1->v2` — issue credential from `S1` targeting `V2`
//!   2. `issue:s2->v1` — issue credential from `S2` targeting `V1`
//!   3. `consume:0->v2` — consume slot 0 targeting `V2`
//!   4. `consume:0->v1` — consume slot 0 targeting `V1`
//!   5. `consume:1->v2` — consume slot 1 targeting `V2`
//!   6. `input` — advance `latest_input_serial` by 1
//!   7. `tick` — advance monotonic clock by 1 (capped at `now <= 3`)
//!   8. `focus` — toggle focus `S1/V1 <-> S2/V2` and advance `FocusGen` by 1
//!   9. `close:s1` — close session `S1` (clearing focus if held by `S1` and invalidating its credentials)
//!   10. `revoke:0` — explicitly revoke slot 0
//!
//! Frozen transition vectors live in `tests/vectors/activation_freshness_exhaustive.tsv`
//! (hard cap `<= 2,000,000` bytes). To regenerate intentionally, run from the repository root:
//!
//! ```sh
//! cargo test --manifest-path display/Cargo.toml -p kosmo-server --test activation_vectors -- --ignored write_activation_vectors
//! ```

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "exhaustive verification harness uses deterministic fixtures and diagnostic assertions"
)]

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use kosmo_server::{
    ActivationError, ActivationOutcome, ActivationTokenId, ActivationTokenStatus,
    ActivationTracker, ServerSessionId,
};
use kosmo_types::FocusGen;

const S1: ServerSessionId = ServerSessionId(1);
const S2: ServerSessionId = ServerSessionId(2);
const V1: u64 = 1;
const V2: u64 = 2;

const MAX_TOKENS: usize = 2;
const TTL_TICKS: u64 = 2;
const MAX_CLOCK: u64 = 3;
const MAX_STEPS: usize = 5;
const MAX_VECTOR_BYTES: usize = 2_000_000;
const EXPECTED_STATES: usize = 914;
const EXPECTED_TRANSITIONS: usize = 3_160;

const VECTOR_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/vectors/activation_freshness_exhaustive.tsv"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FocusTarget {
    S1V1,
    S2V2,
}

impl FocusTarget {
    const fn session(self) -> ServerSessionId {
        match self {
            FocusTarget::S1V1 => S1,
            FocusTarget::S2V2 => S2,
        }
    }

    const fn token(self) -> &'static str {
        match self {
            FocusTarget::S1V1 => "s1/v1",
            FocusTarget::S2V2 => "s2/v2",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    IssueS1ToV2,
    IssueS2ToV1,
    ConsumeSlot0V2,
    ConsumeSlot0V1,
    ConsumeSlot1V2,
    UserInput,
    AdvanceClock,
    FocusChange,
    CloseSessionS1,
    RevokeSlot0,
}

const ALL_ACTIONS: [Action; 10] = [
    Action::IssueS1ToV2,
    Action::IssueS2ToV1,
    Action::ConsumeSlot0V2,
    Action::ConsumeSlot0V1,
    Action::ConsumeSlot1V2,
    Action::UserInput,
    Action::AdvanceClock,
    Action::FocusChange,
    Action::CloseSessionS1,
    Action::RevokeSlot0,
];

impl Action {
    const fn token(self) -> &'static str {
        match self {
            Action::IssueS1ToV2 => "issue:s1->v2",
            Action::IssueS2ToV1 => "issue:s2->v1",
            Action::ConsumeSlot0V2 => "consume:0->v2",
            Action::ConsumeSlot0V1 => "consume:0->v1",
            Action::ConsumeSlot1V2 => "consume:1->v2",
            Action::UserInput => "input",
            Action::AdvanceClock => "tick",
            Action::FocusChange => "focus",
            Action::CloseSessionS1 => "close:s1",
            Action::RevokeSlot0 => "revoke:0",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CanonSlot {
    Empty,
    Live {
        issuer: u8,
        target: u8,
        issued_gen: u64,
        issued_serial: u64,
        issued_at: u64,
    },
    Retired(ActivationError),
}

impl CanonSlot {
    fn format_compact(self) -> String {
        match self {
            CanonSlot::Empty => "-".to_string(),
            CanonSlot::Live {
                issuer,
                target,
                issued_gen,
                issued_serial,
                issued_at,
            } => format!("L{issuer}>{target}@{issued_gen}/{issued_serial}/{issued_at}"),
            CanonSlot::Retired(err) => format!("R:{}", err_tag(err)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CanonState {
    focused: Option<FocusTarget>,
    focus_gen: u64,
    latest_input_serial: u64,
    now: u64,
    s1_closed: bool,
    slots: [CanonSlot; MAX_TOKENS],
}

impl CanonState {
    fn initial() -> Self {
        Self {
            focused: Some(FocusTarget::S1V1),
            focus_gen: 1,
            latest_input_serial: 0,
            now: 0,
            s1_closed: false,
            slots: [CanonSlot::Empty; MAX_TOKENS],
        }
    }

    fn live_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, CanonSlot::Live { .. }))
            .count()
    }

    fn observed(&self) -> String {
        let f = self.focused.map_or("none", FocusTarget::token);
        let c = if self.s1_closed { "c1" } else { "open" };
        format!(
            "{f}:g{}/s{}/t{}/{c}:[{}|{}]",
            self.focus_gen,
            self.latest_input_serial,
            self.now,
            self.slots[0].format_compact(),
            self.slots[1].format_compact()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepOutcome {
    Issued(usize),
    IssueDenied(ActivationError),
    FocusGranted(FocusTarget),
    HighlightOnly(ActivationError),
    InputAdvanced(u64),
    ClockAdvanced(u64),
    FocusChanged(Option<FocusTarget>),
    SessionClosed,
    Revoked,
    Noop,
}

impl StepOutcome {
    fn token(self) -> String {
        match self {
            StepOutcome::Issued(slot) => format!("issued:{slot}"),
            StepOutcome::IssueDenied(err) => format!("deny:{}", err_tag(err)),
            StepOutcome::FocusGranted(target) => format!("grant:{}", target.token()),
            StepOutcome::HighlightOnly(err) => format!("hl:{}", err_tag(err)),
            StepOutcome::InputAdvanced(serial) => format!("serial:{serial}"),
            StepOutcome::ClockAdvanced(now) => format!("now:{now}"),
            StepOutcome::FocusChanged(t) => {
                format!("focus:{}", t.map_or("none", FocusTarget::token))
            }
            StepOutcome::SessionClosed => "closed:s1".to_string(),
            StepOutcome::Revoked => "revoked:0".to_string(),
            StepOutcome::Noop => "-".to_string(),
        }
    }
}

const fn err_tag(err: ActivationError) -> &'static str {
    match err {
        ActivationError::RequesterNotFocused => "unfocused",
        ActivationError::TokenTableFull => "full",
        ActivationError::Expired => "expired",
        ActivationError::AlreadyUsed => "used",
        ActivationError::StaleGeneration => "gen",
        ActivationError::StaleInputSerial => "serial",
        ActivationError::TargetMismatch => "target",
        ActivationError::SessionClosed => "closed",
    }
}

/// System-under-test harness wrapping [`ActivationTracker`].
#[derive(Clone, Debug)]
struct SutHarness {
    tracker: ActivationTracker,
    focused: Option<FocusTarget>,
    focus_gen: u64,
    latest_input_serial: u64,
    now: u64,
    s1_closed: bool,
    slot_ids: [Option<ActivationTokenId>; MAX_TOKENS],
}

impl SutHarness {
    fn initial() -> Self {
        Self {
            tracker: ActivationTracker::new(MAX_TOKENS, TTL_TICKS),
            focused: Some(FocusTarget::S1V1),
            focus_gen: 1,
            latest_input_serial: 0,
            now: 0,
            s1_closed: false,
            slot_ids: [None; MAX_TOKENS],
        }
    }

    /// Derives the canonical state directly from [`ActivationTracker::token_status`]
    /// without keeping any mirrored slot metadata in the harness.
    fn canonical(&self) -> CanonState {
        let mut slots = [CanonSlot::Empty; MAX_TOKENS];
        for (idx, maybe_tok) in self.slot_ids.iter().enumerate() {
            if let Some(tok) = *maybe_tok {
                slots[idx] = match self.tracker.token_status(tok) {
                    ActivationTokenStatus::Live(snap) => CanonSlot::Live {
                        issuer: u8::try_from(snap.issuer_session.0).unwrap(),
                        target: u8::try_from(snap.target_view).unwrap(),
                        issued_gen: snap.issued_gen.get(),
                        issued_serial: snap.issued_input_serial,
                        issued_at: snap.issued_at,
                    },
                    ActivationTokenStatus::Retired(reason) => CanonSlot::Retired(reason),
                    ActivationTokenStatus::Unknown => CanonSlot::Empty,
                };
            }
        }
        CanonState {
            focused: self.focused,
            focus_gen: self.focus_gen,
            latest_input_serial: self.latest_input_serial,
            now: self.now,
            s1_closed: self.s1_closed,
            slots,
        }
    }

    fn pick_issue_slot(&self) -> usize {
        if let Some(pos) = self.slot_ids.iter().position(Option::is_none) {
            return pos;
        }
        if let Some(pos) = self
            .slot_ids
            .iter()
            .position(|id| id.is_none_or(|tok| !self.tracker.is_live(tok)))
        {
            return pos;
        }
        0
    }

    fn step(&mut self, action: Action) -> StepOutcome {
        let focused_session = self.focused.map(FocusTarget::session);
        match action {
            Action::IssueS1ToV2 => {
                let res = self.tracker.issue_token(
                    S1,
                    focused_session,
                    S2,
                    true,
                    V2,
                    FocusGen::new(self.focus_gen),
                    self.latest_input_serial,
                    self.now,
                );
                match res {
                    Ok(tok) => {
                        let slot = self.pick_issue_slot();
                        self.slot_ids[slot] = Some(tok);
                        StepOutcome::Issued(slot)
                    }
                    Err(err) => StepOutcome::IssueDenied(err),
                }
            }
            Action::IssueS2ToV1 => {
                let res = self.tracker.issue_token(
                    S2,
                    focused_session,
                    S1,
                    !self.s1_closed,
                    V1,
                    FocusGen::new(self.focus_gen),
                    self.latest_input_serial,
                    self.now,
                );
                match res {
                    Ok(tok) => {
                        let slot = self.pick_issue_slot();
                        self.slot_ids[slot] = Some(tok);
                        StepOutcome::Issued(slot)
                    }
                    Err(err) => StepOutcome::IssueDenied(err),
                }
            }
            Action::ConsumeSlot0V2 => self.consume_slot(0, V2),
            Action::ConsumeSlot0V1 => self.consume_slot(0, V1),
            Action::ConsumeSlot1V2 => self.consume_slot(1, V2),
            Action::UserInput => {
                self.latest_input_serial += 1;
                StepOutcome::InputAdvanced(self.latest_input_serial)
            }
            Action::AdvanceClock => {
                if self.now < MAX_CLOCK {
                    self.now += 1;
                    StepOutcome::ClockAdvanced(self.now)
                } else {
                    StepOutcome::Noop
                }
            }
            Action::FocusChange => match self.focused {
                Some(FocusTarget::S1V1) => {
                    self.focused = Some(FocusTarget::S2V2);
                    self.focus_gen += 1;
                    StepOutcome::FocusChanged(self.focused)
                }
                Some(FocusTarget::S2V2) => {
                    if self.s1_closed {
                        StepOutcome::Noop
                    } else {
                        self.focused = Some(FocusTarget::S1V1);
                        self.focus_gen += 1;
                        StepOutcome::FocusChanged(self.focused)
                    }
                }
                None => {
                    self.focused = Some(FocusTarget::S2V2);
                    self.focus_gen += 1;
                    StepOutcome::FocusChanged(self.focused)
                }
            },
            Action::CloseSessionS1 => {
                if self.s1_closed {
                    return StepOutcome::Noop;
                }
                self.s1_closed = true;
                if self.focused == Some(FocusTarget::S1V1) {
                    self.focused = None;
                    self.focus_gen += 1;
                }
                let _ = self.tracker.on_session_closed(S1);
                StepOutcome::SessionClosed
            }
            Action::RevokeSlot0 => {
                let Some(tok) = self.slot_ids[0] else {
                    return StepOutcome::Noop;
                };
                if self.tracker.revoke_token(tok) {
                    StepOutcome::Revoked
                } else {
                    StepOutcome::Noop
                }
            }
        }
    }

    fn consume_slot(&mut self, slot: usize, target_view: u64) -> StepOutcome {
        let Some(tok) = self.slot_ids[slot] else {
            return StepOutcome::HighlightOnly(ActivationError::AlreadyUsed);
        };
        let out = self.tracker.consume_token(
            tok,
            target_view,
            FocusGen::new(self.focus_gen),
            self.latest_input_serial,
            self.now,
        );
        match out {
            ActivationOutcome::FocusGranted {
                target_view: granted_view,
                target_session: granted_sess,
            } => {
                let next_focus = match (granted_sess, granted_view) {
                    (S1, V1) => FocusTarget::S1V1,
                    (S2, V2) => FocusTarget::S2V2,
                    _ => unreachable!("scope contains only S1/V1 and S2/V2"),
                };
                if self.focused != Some(next_focus) {
                    self.focused = Some(next_focus);
                    self.focus_gen += 1;
                }
                StepOutcome::FocusGranted(next_focus)
            }
            ActivationOutcome::HighlightOnly(err) => StepOutcome::HighlightOnly(err),
        }
    }
}

/// Independent pure specification model checking every transition against [`SutHarness`].
fn reference_step(state: CanonState, action: Action) -> (CanonState, StepOutcome) {
    let mut next = state;
    let focused_session = next.focused.map(FocusTarget::session);
    let outcome = match action {
        Action::IssueS1ToV2 => {
            if focused_session != Some(S1) {
                StepOutcome::IssueDenied(ActivationError::RequesterNotFocused)
            } else {
                for slot in &mut next.slots {
                    if let CanonSlot::Live { issued_at, .. } = *slot
                        && next.now.saturating_sub(issued_at) > TTL_TICKS
                    {
                        *slot = CanonSlot::Retired(ActivationError::Expired);
                    }
                }
                if next.live_count() >= MAX_TOKENS {
                    StepOutcome::IssueDenied(ActivationError::TokenTableFull)
                } else {
                    let idx = next
                        .slots
                        .iter()
                        .position(|s| matches!(s, CanonSlot::Empty))
                        .or_else(|| {
                            next.slots
                                .iter()
                                .position(|s| !matches!(s, CanonSlot::Live { .. }))
                        })
                        .unwrap();
                    next.slots[idx] = CanonSlot::Live {
                        issuer: 1,
                        target: 2,
                        issued_gen: next.focus_gen,
                        issued_serial: next.latest_input_serial,
                        issued_at: next.now,
                    };
                    StepOutcome::Issued(idx)
                }
            }
        }
        Action::IssueS2ToV1 => {
            if focused_session != Some(S2) {
                StepOutcome::IssueDenied(ActivationError::RequesterNotFocused)
            } else if next.s1_closed {
                StepOutcome::IssueDenied(ActivationError::SessionClosed)
            } else {
                for slot in &mut next.slots {
                    if let CanonSlot::Live { issued_at, .. } = *slot
                        && next.now.saturating_sub(issued_at) > TTL_TICKS
                    {
                        *slot = CanonSlot::Retired(ActivationError::Expired);
                    }
                }
                if next.live_count() >= MAX_TOKENS {
                    StepOutcome::IssueDenied(ActivationError::TokenTableFull)
                } else {
                    let idx = next
                        .slots
                        .iter()
                        .position(|s| matches!(s, CanonSlot::Empty))
                        .or_else(|| {
                            next.slots
                                .iter()
                                .position(|s| !matches!(s, CanonSlot::Live { .. }))
                        })
                        .unwrap();
                    next.slots[idx] = CanonSlot::Live {
                        issuer: 2,
                        target: 1,
                        issued_gen: next.focus_gen,
                        issued_serial: next.latest_input_serial,
                        issued_at: next.now,
                    };
                    StepOutcome::Issued(idx)
                }
            }
        }
        Action::ConsumeSlot0V2 => ref_consume(&mut next, 0, 2),
        Action::ConsumeSlot0V1 => ref_consume(&mut next, 0, 1),
        Action::ConsumeSlot1V2 => ref_consume(&mut next, 1, 2),
        Action::UserInput => {
            next.latest_input_serial += 1;
            StepOutcome::InputAdvanced(next.latest_input_serial)
        }
        Action::AdvanceClock => {
            if next.now < MAX_CLOCK {
                next.now += 1;
                StepOutcome::ClockAdvanced(next.now)
            } else {
                StepOutcome::Noop
            }
        }
        Action::FocusChange => match next.focused {
            Some(FocusTarget::S1V1) => {
                next.focused = Some(FocusTarget::S2V2);
                next.focus_gen += 1;
                StepOutcome::FocusChanged(next.focused)
            }
            Some(FocusTarget::S2V2) => {
                if next.s1_closed {
                    StepOutcome::Noop
                } else {
                    next.focused = Some(FocusTarget::S1V1);
                    next.focus_gen += 1;
                    StepOutcome::FocusChanged(next.focused)
                }
            }
            None => {
                next.focused = Some(FocusTarget::S2V2);
                next.focus_gen += 1;
                StepOutcome::FocusChanged(next.focused)
            }
        },
        Action::CloseSessionS1 => {
            if next.s1_closed {
                StepOutcome::Noop
            } else {
                next.s1_closed = true;
                if next.focused == Some(FocusTarget::S1V1) {
                    next.focused = None;
                    next.focus_gen += 1;
                }
                for slot in &mut next.slots {
                    if matches!(
                        slot,
                        CanonSlot::Live { issuer: 1, .. } | CanonSlot::Live { target: 1, .. }
                    ) {
                        *slot = CanonSlot::Retired(ActivationError::SessionClosed);
                    }
                }
                StepOutcome::SessionClosed
            }
        }
        Action::RevokeSlot0 => match next.slots[0] {
            CanonSlot::Live { .. } => {
                next.slots[0] = CanonSlot::Retired(ActivationError::AlreadyUsed);
                StepOutcome::Revoked
            }
            CanonSlot::Empty | CanonSlot::Retired(_) => StepOutcome::Noop,
        },
    };
    (next, outcome)
}

fn ref_consume(state: &mut CanonState, slot: usize, target: u8) -> StepOutcome {
    match state.slots[slot] {
        CanonSlot::Empty => StepOutcome::HighlightOnly(ActivationError::AlreadyUsed),
        CanonSlot::Retired(err) => StepOutcome::HighlightOnly(err),
        CanonSlot::Live {
            target: bound_target,
            issued_gen,
            issued_serial,
            issued_at,
            ..
        } => {
            if target != bound_target {
                state.slots[slot] = CanonSlot::Retired(ActivationError::TargetMismatch);
                return StepOutcome::HighlightOnly(ActivationError::TargetMismatch);
            }
            if state.now.saturating_sub(issued_at) > TTL_TICKS {
                state.slots[slot] = CanonSlot::Retired(ActivationError::Expired);
                return StepOutcome::HighlightOnly(ActivationError::Expired);
            }
            if state.focus_gen != issued_gen {
                state.slots[slot] = CanonSlot::Retired(ActivationError::StaleGeneration);
                return StepOutcome::HighlightOnly(ActivationError::StaleGeneration);
            }
            if state.latest_input_serial != issued_serial {
                state.slots[slot] = CanonSlot::Retired(ActivationError::StaleInputSerial);
                return StepOutcome::HighlightOnly(ActivationError::StaleInputSerial);
            }
            state.slots[slot] = CanonSlot::Retired(ActivationError::AlreadyUsed);
            let next_focus = if bound_target == 1 {
                FocusTarget::S1V1
            } else {
                FocusTarget::S2V2
            };
            if state.focused != Some(next_focus) {
                state.focused = Some(next_focus);
                state.focus_gen += 1;
            }
            StepOutcome::FocusGranted(next_focus)
        }
    }
}

/// Checks all 7 freshness invariants on every single explored transition.
fn assert_transition_invariants(
    before: CanonState,
    action: Action,
    after: CanonState,
    outcome: StepOutcome,
    sut_live_count: usize,
) {
    // Invariant 7 (slot cap + live-count parity): live credentials match model and never exceed MAX_TOKENS.
    assert_eq!(
        sut_live_count,
        after.live_count(),
        "SUT tracker live_count diverged from reference model"
    );
    assert!(
        sut_live_count <= MAX_TOKENS,
        "live credential count exceeded MAX_TOKENS: sut={sut_live_count}"
    );

    // Invariant 5 (unfocused issuer): non-focused session may never issue a credential.
    match action {
        Action::IssueS1ToV2 if before.focused != Some(FocusTarget::S1V1) => {
            assert_eq!(
                outcome,
                StepOutcome::IssueDenied(ActivationError::RequesterNotFocused),
                "unfocused S1 must be denied issuance"
            );
            assert_eq!(after.focused, before.focused);
        }
        Action::IssueS2ToV1 if before.focused != Some(FocusTarget::S2V2) => {
            assert_eq!(
                outcome,
                StepOutcome::IssueDenied(ActivationError::RequesterNotFocused),
                "unfocused S2 must be denied issuance"
            );
            assert_eq!(after.focused, before.focused);
        }
        _ => {}
    }

    // Consume invariants (1, 2, 3, 4, 6).
    let consume_info = match action {
        Action::ConsumeSlot0V2 => Some((0usize, 2u8)),
        Action::ConsumeSlot0V1 => Some((0usize, 1u8)),
        Action::ConsumeSlot1V2 => Some((1usize, 2u8)),
        _ => None,
    };
    if let Some((slot, target)) = consume_info {
        match before.slots[slot] {
            // Invariant 1 (one-shot / no replay) & closed-session retirement.
            CanonSlot::Empty => {
                assert_eq!(
                    outcome,
                    StepOutcome::HighlightOnly(ActivationError::AlreadyUsed)
                );
                assert_eq!(after.focused, before.focused);
            }
            CanonSlot::Retired(reason) => {
                assert_eq!(outcome, StepOutcome::HighlightOnly(reason));
                assert_eq!(after.focused, before.focused);
            }
            CanonSlot::Live {
                issuer,
                target: bound_target,
                issued_gen,
                issued_serial,
                issued_at,
            } => {
                // Invariant 6: closed session must never grant focus.
                assert!(
                    !(before.s1_closed && (issuer == 1 || bound_target == 1)),
                    "live slot must not retain closed session"
                );
                // Invariant 6: wrong target returns HighlightOnly(TargetMismatch) without stealing focus.
                if target != bound_target {
                    assert_eq!(
                        outcome,
                        StepOutcome::HighlightOnly(ActivationError::TargetMismatch)
                    );
                    assert_eq!(after.focused, before.focused);
                    return;
                }
                // Invariant 2: past TTL returns HighlightOnly(Expired) without stealing focus.
                if before.now.saturating_sub(issued_at) > TTL_TICKS {
                    assert_eq!(
                        outcome,
                        StepOutcome::HighlightOnly(ActivationError::Expired)
                    );
                    assert_eq!(after.focused, before.focused);
                    return;
                }
                // Invariant 3: stale FocusGen returns HighlightOnly(StaleGeneration) without stealing focus.
                if before.focus_gen != issued_gen {
                    assert_eq!(
                        outcome,
                        StepOutcome::HighlightOnly(ActivationError::StaleGeneration)
                    );
                    assert_eq!(after.focused, before.focused);
                    return;
                }
                // Invariant 4: newer user input returns HighlightOnly(StaleInputSerial) without stealing focus.
                if before.latest_input_serial != issued_serial {
                    assert_eq!(
                        outcome,
                        StepOutcome::HighlightOnly(ActivationError::StaleInputSerial)
                    );
                    assert_eq!(after.focused, before.focused);
                    return;
                }
                // Fresh credential grants focus once and immediately retires as AlreadyUsed.
                assert!(matches!(outcome, StepOutcome::FocusGranted(_)));
                assert_eq!(
                    after.slots[slot],
                    CanonSlot::Retired(ActivationError::AlreadyUsed)
                );
            }
        }
    }
}

struct ExplorationResult {
    states: usize,
    transitions: usize,
    tsv: String,
    outcome_counts: BTreeMap<String, usize>,
}

fn explore() -> ExplorationResult {
    let init_sut = SutHarness::initial();
    let init_canon = init_sut.canonical();
    assert_eq!(init_canon, CanonState::initial());

    let mut state_ids: BTreeMap<CanonState, usize> = BTreeMap::new();
    let mut queue: VecDeque<(usize, usize, SutHarness)> = VecDeque::new();
    state_ids.insert(init_canon, 0);
    queue.push_back((0, 0, init_sut));

    let mut tsv = String::from("id\tfrom\taction\toutcome\tto\tobserved\n");
    let mut transition_id = 0usize;
    let mut outcome_counts: BTreeMap<String, usize> = BTreeMap::new();

    while let Some((from_id, depth, sut)) = queue.pop_front() {
        if depth >= MAX_STEPS {
            continue;
        }
        let before = sut.canonical();
        for action in ALL_ACTIONS {
            let mut next_sut = sut.clone();
            let sut_outcome = next_sut.step(action);
            let after_sut = next_sut.canonical();

            let (after_ref, ref_outcome) = reference_step(before, action);
            assert_eq!(
                sut_outcome, ref_outcome,
                "outcome mismatch from state {from_id} on {:?}",
                action
            );
            assert_eq!(
                after_sut, after_ref,
                "post-state mismatch from state {from_id} on {:?}",
                action
            );
            assert_transition_invariants(
                before,
                action,
                after_sut,
                sut_outcome,
                next_sut.tracker.live_count(),
            );

            let to_id = if let Some(&existing) = state_ids.get(&after_sut) {
                existing
            } else {
                let id = state_ids.len();
                state_ids.insert(after_sut, id);
                queue.push_back((id, depth + 1, next_sut));
                id
            };

            transition_id += 1;
            let outcome_tok = sut_outcome.token();
            *outcome_counts.entry(outcome_tok.clone()).or_insert(0) += 1;
            let _ = writeln!(
                tsv,
                "{transition_id}\t{from_id}\t{}\t{outcome_tok}\t{to_id}\t{}",
                action.token(),
                after_sut.observed()
            );
        }
    }

    ExplorationResult {
        states: state_ids.len(),
        transitions: transition_id,
        tsv,
        outcome_counts,
    }
}

#[test]
fn activation_freshness_bounded_exhaustive_matches_frozen_vectors() {
    let run1 = explore();
    let run2 = explore();

    // Invariant 7 (determinism): repeated run yields identical counts and byte stream.
    assert_eq!(run1.states, EXPECTED_STATES);
    assert_eq!(run1.transitions, EXPECTED_TRANSITIONS);
    assert_eq!(run1.states, run2.states);
    assert_eq!(run1.transitions, run2.transitions);
    assert_eq!(run1.tsv, run2.tsv);

    assert!(
        run1.tsv.len() <= MAX_VECTOR_BYTES,
        "vector TSV {} B exceeds {MAX_VECTOR_BYTES} B cap",
        run1.tsv.len()
    );

    // Every critical outcome branch must actually be reached in the bounded scope.
    for required in [
        "issued:0",
        "issued:1",
        "deny:unfocused",
        "deny:full",
        "deny:closed",
        "grant:s2/v2",
        "grant:s1/v1",
        "hl:used",
        "hl:expired",
        "hl:gen",
        "hl:serial",
        "hl:target",
        "hl:closed",
        "revoked:0",
        "closed:s1",
    ] {
        assert!(
            run1.outcome_counts.get(required).copied().unwrap_or(0) > 0,
            "expected outcome branch '{required}' to be exercised; counts={:?}",
            run1.outcome_counts
        );
    }

    let frozen = fs::read_to_string(Path::new(VECTOR_PATH)).unwrap_or_else(|err| {
        panic!(
            "missing frozen vector file {VECTOR_PATH} ({err}); regenerate with:\n\
             cargo test --manifest-path display/Cargo.toml -p kosmo-server --test activation_vectors -- --ignored write_activation_vectors"
        )
    });
    assert_eq!(
        run1.tsv, frozen,
        "frozen activation freshness vector file differs from freshly explored transitions"
    );
}

#[test]
#[ignore = "explicit vector regeneration command"]
fn write_activation_vectors() {
    let result = explore();
    assert!(
        result.tsv.len() <= MAX_VECTOR_BYTES,
        "generated vector TSV {} B exceeds {MAX_VECTOR_BYTES} B cap",
        result.tsv.len()
    );
    let path = Path::new(VECTOR_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create vectors directory");
    }
    fs::write(path, result.tsv.as_bytes()).expect("write activation vectors");
    eprintln!(
        "wrote {} ({} bytes, {} states, {} transitions)",
        path.display(),
        result.tsv.len(),
        result.states,
        result.transitions
    );
}
