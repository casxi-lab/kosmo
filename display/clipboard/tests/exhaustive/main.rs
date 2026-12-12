//! Bounded exhaustive breadth-first exploration of `kosmo-clipboard` against
//! an independent reference model.
//!
//! Scope: two client sessions (`s0`, `s1`), two media type tags (`t0`, `t1`),
//! narrowed capacity bounds (`max_payload_bytes = 4`,
//! `provider_quota_bytes = 3`, `max_types = 2`, `max_type_len = 32`,
//! `max_pending_reads = 2`), two roots (`A`: epoch 1, version 0; `B`: epoch 2,
//! version `u64::MAX - 1`), and every sequence of up to five steps drawn from
//! twenty-three ordered actions (`2 * 23^5 = 12,872,686` equivalent five-step
//! sequences).
//!
//! At every transition the test verifies six independent properties (`P1`–`P6`)
//! directly on the core and compares the outcome, emitted outputs, observable
//! state and state deduplication against `tests/exhaustive/model.rs`.
//!
//! Regenerate the frozen vector file from the repository root with:
//!
//! ```sh
//! cargo test --locked --manifest-path display/Cargo.toml -p kosmo-clipboard --test exhaustive -- --ignored write_vectors
//! ```
//!
//! Every normal test run recomputes the entire exploration in memory and
//! compares the resulting TSV byte-for-byte against
//! `tests/vectors/exhaustive.tsv`.

mod model;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use kosmo_clipboard::{
    ClearReason, Clipboard, DenyReason, Input, InputSerial, Limits, Outcome, Output, SessionKey,
    SnapshotVersion,
};
use kosmo_types::Epoch;

use model::Model;
use record::{Observed, Seen};

/// Result type used by helpers and tests in this target.
pub type Checked<T = ()> = Result<T, String>;

/// Number of client sessions in the exhaustive scope (`s0`, `s1`).
pub const CLIENTS: usize = 2;
/// Number of media type tags in the exhaustive scope (`t0`, `t1`).
pub const TYPES: usize = 2;
/// Maximum BFS depth (input sequence length).
pub const STEPS: usize = 5;
/// Fixed number of ordered actions explored from every non-frontier state.
pub const ACTION_COUNT: usize = 23;

/// Narrowed payload ceiling in the exhaustive scope (`4 B`).
pub const MAX_PAYLOAD: usize = 4;
/// Narrowed per-provider byte quota (`3 B < 4 B`, separating `QuotaExceeded`
/// from `PayloadTooLarge`).
pub const PROVIDER_QUOTA: usize = 3;
/// Narrowed offered-type-count bound (`2`).
pub const MAX_TYPES: usize = 2;
/// Narrowed type-tag byte-length bound (`32 B`).
pub const MAX_TYPE_LEN: usize = 32;
/// Narrowed global concurrent pending-read cap (`2`).
pub const MAX_PENDING: usize = 2;

/// Media type tags for `t0` and `t1`.
pub const TYPE_TAGS: [&str; TYPES] = ["text/plain", "application/x-kosmo-math"];
/// Third distinct type tag used exclusively to trigger `TooManyTypes`.
const EXTRA_TYPE_TAG: &str = "text/csv";

/// Narrowed limits applied to both roots.
const LIMITS: Limits = Limits {
    max_payload_bytes: MAX_PAYLOAD,
    max_types: MAX_TYPES,
    max_type_len: MAX_TYPE_LEN,
    max_pending_reads: MAX_PENDING,
    provider_quota_bytes: PROVIDER_QUOTA,
};

/// One BFS exploration root.
pub struct Root {
    /// Root identifier written into the vector file (`A` or `B`).
    pub name: &'static str,
    /// Server epoch fixed at construction.
    pub epoch: u64,
    /// Initial snapshot version fixed at construction.
    pub initial_version: u64,
}

/// The two exploration roots:
/// - `A`: normal server start (`epoch = 1`, `version = 0`).
/// - `B`: saturation boundary (`epoch = 2`, `version = u64::MAX - 1`), where
///   the first accepted `SetSnapshot` reaches `u64::MAX` and every subsequent
///   `SetSnapshot` is denied with `VersionExhausted`.
pub static ROOTS: [Root; 2] = [
    Root {
        name: "A",
        epoch: 1,
        initial_version: 0,
    },
    Root {
        name: "B",
        epoch: 2,
        initial_version: u64::MAX - 1,
    },
];

/// States reached from roots `A` and `B` (including each root).
const STATES: [usize; 2] = [273, 98];
/// Total distinct states across both roots.
const ALL_STATES: usize = 371;
/// Transitions walked from roots `A` and `B` (`23` per non-frontier state).
const TRANSITIONS: [usize; 2] = [3_841, 1_955];
/// Total transitions across both roots.
const ALL_TRANSITIONS: usize = 5_796;
/// Equivalent five-step action sequences covered across both roots (`2 * 23^5`).
const EQUIVALENT_SEQUENCES: u64 = 12_872_686;

/// Maximum byte size allowed for `tests/vectors/exhaustive.tsv`.
const MAX_VECTOR_BYTES: usize = 2_000_000;

/// Fresh vs stale input serial selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialKind {
    Fresh,
    Stale,
}

/// Payload and offered-type shape of a `SetSnapshot` action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetSpec {
    SingleT0Len2,
    BothTypesLen3,
    SingleT1Len1,
    SingleT0Len0,
    OverQuotaLen4,
    OverBytesLen5,
    OverTypes3,
}

/// `expected_version` selector for `ReadSnapshot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionExpect {
    Any,
    Current,
    Old,
}

/// One of the twenty-three ordered scope actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Set {
        session: usize,
        focused: Option<usize>,
        serial: SerialKind,
        spec: SetSpec,
    },
    Read {
        session: usize,
        focused: Option<usize>,
        serial: SerialKind,
        wanted: usize,
        expect: VersionExpect,
    },
    CompleteRead(usize),
    ProviderExit(usize),
    ProviderRevoke(usize),
    RestrictedMode(bool),
}

/// Computes an intentionally mismatching version relative to `current`:
/// `1` when `current == 0`, otherwise `current - 1`.
pub const fn old_version(current: u64) -> u64 {
    if current == 0 { 1 } else { current - 1 }
}

/// Returns the 23 scope actions in their fixed canonical order.
pub fn actions() -> Vec<Action> {
    vec![
        // SetSnapshot: valid single/multi-type/cross-session/zero-byte and negative gates/bounds (9).
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len2,
        },
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::BothTypesLen3,
        },
        Action::Set {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT1Len1,
        },
        Action::Set {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len0,
        },
        Action::Set {
            session: 0,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len2,
        },
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Stale,
            spec: SetSpec::SingleT0Len2,
        },
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverQuotaLen4,
        },
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverBytesLen5,
        },
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverTypes3,
        },
        // ReadSnapshot: matching/any/old version, t0/t1 negotiation, unfocused/stale gates (6).
        Action::Read {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Current,
        },
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Any,
        },
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            wanted: 1,
            expect: VersionExpect::Any,
        },
        Action::Read {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Old,
        },
        Action::Read {
            session: 0,
            focused: None,
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Any,
        },
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Stale,
            wanted: 0,
            expect: VersionExpect::Any,
        },
        // CompleteRead (2).
        Action::CompleteRead(0),
        Action::CompleteRead(1),
        // ProviderExit (2).
        Action::ProviderExit(0),
        Action::ProviderExit(1),
        // ProviderRevoke (2).
        Action::ProviderRevoke(0),
        Action::ProviderRevoke(1),
        // RestrictedModeChanged (2).
        Action::RestrictedMode(true),
        Action::RestrictedMode(false),
    ]
}

/// Formats the canonical vector token for `action`.
pub fn action_token(action: Action) -> &'static str {
    match action {
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len2,
        } => "set:s0:t0:2",
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::BothTypesLen3,
        } => "set:s0:t0+t1:3",
        Action::Set {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT1Len1,
        } => "set:s1:t1:1",
        Action::Set {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len0,
        } => "set:s1:t0:0",
        Action::Set {
            session: 0,
            focused: Some(1),
            serial: SerialKind::Fresh,
            spec: SetSpec::SingleT0Len2,
        } => "set:s0:unfocused",
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Stale,
            spec: SetSpec::SingleT0Len2,
        } => "set:s0:stale",
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverQuotaLen4,
        } => "set:s0:over-quota",
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverBytesLen5,
        } => "set:s0:over-bytes",
        Action::Set {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            spec: SetSpec::OverTypes3,
        } => "set:s0:over-types",
        Action::Read {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Current,
        } => "read:s0:t0:cur",
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Any,
        } => "read:s1:t0:any",
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Fresh,
            wanted: 1,
            expect: VersionExpect::Any,
        } => "read:s1:t1:any",
        Action::Read {
            session: 0,
            focused: Some(0),
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Old,
        } => "read:s0:t0:old",
        Action::Read {
            session: 0,
            focused: None,
            serial: SerialKind::Fresh,
            wanted: 0,
            expect: VersionExpect::Any,
        } => "read:s0:unfocused",
        Action::Read {
            session: 1,
            focused: Some(1),
            serial: SerialKind::Stale,
            wanted: 0,
            expect: VersionExpect::Any,
        } => "read:s1:stale",
        Action::CompleteRead(0) => "complete:s0",
        Action::CompleteRead(1) => "complete:s1",
        Action::ProviderExit(0) => "exit:s0",
        Action::ProviderExit(1) => "exit:s1",
        Action::ProviderRevoke(0) => "revoke:s0",
        Action::ProviderRevoke(1) => "revoke:s1",
        Action::RestrictedMode(true) => "restricted:enter",
        Action::RestrictedMode(false) => "restricted:exit",
        _ => "unknown-action",
    }
}

fn session_key(index: usize) -> SessionKey {
    SessionKey::new(index as u64)
}

fn serial_pair(kind: SerialKind) -> (InputSerial, InputSerial) {
    match kind {
        SerialKind::Fresh => (InputSerial::new(10), InputSerial::new(10)),
        SerialKind::Stale => (InputSerial::new(9), InputSerial::new(10)),
    }
}

/// Converts a scope [`Action`] into a concrete [`Input`] for `core`.
fn to_input(action: Action, core: &Clipboard) -> Input {
    match action {
        Action::Set {
            session,
            focused,
            serial,
            spec,
        } => {
            let (input_serial, min_fresh_serial) = serial_pair(serial);
            let (types, payload) = match spec {
                SetSpec::SingleT0Len2 => (vec![TYPE_TAGS[0].to_string()], vec![b'a', b'a']),
                SetSpec::BothTypesLen3 => (
                    vec![TYPE_TAGS[0].to_string(), TYPE_TAGS[1].to_string()],
                    vec![b'a', b'a', b'a'],
                ),
                SetSpec::SingleT1Len1 => (vec![TYPE_TAGS[1].to_string()], vec![b'b']),
                SetSpec::SingleT0Len0 => (vec![TYPE_TAGS[0].to_string()], Vec::new()),
                SetSpec::OverQuotaLen4 => (vec![TYPE_TAGS[0].to_string()], vec![b'a'; 4]),
                SetSpec::OverBytesLen5 => (vec![TYPE_TAGS[0].to_string()], vec![b'a'; 5]),
                SetSpec::OverTypes3 => (
                    vec![
                        TYPE_TAGS[0].to_string(),
                        TYPE_TAGS[1].to_string(),
                        EXTRA_TYPE_TAG.to_string(),
                    ],
                    vec![b'a'],
                ),
            };
            Input::SetSnapshot {
                session: session_key(session),
                focused_session: focused.map(session_key),
                input_serial,
                min_fresh_serial,
                types,
                payload,
            }
        }
        Action::Read {
            session,
            focused,
            serial,
            wanted,
            expect,
        } => {
            let (input_serial, min_fresh_serial) = serial_pair(serial);
            let expected_version = match expect {
                VersionExpect::Any => None,
                VersionExpect::Current => Some(core.version()),
                VersionExpect::Old => Some(SnapshotVersion::new(old_version(core.version().get()))),
            };
            Input::ReadSnapshot {
                session: session_key(session),
                focused_session: focused.map(session_key),
                input_serial,
                min_fresh_serial,
                wanted_type: TYPE_TAGS[wanted].to_string(),
                expected_version,
            }
        }
        Action::CompleteRead(session) => Input::CompleteRead {
            session: session_key(session),
        },
        Action::ProviderExit(session) => Input::ProviderExit {
            session: session_key(session),
        },
        Action::ProviderRevoke(session) => Input::ProviderRevoke {
            session: session_key(session),
        },
        Action::RestrictedMode(entered) => Input::RestrictedModeChanged { entered },
    }
}

fn root_core(root: &Root) -> Checked<Clipboard> {
    Clipboard::with_initial_version(
        Epoch::new(root.epoch),
        SnapshotVersion::new(root.initial_version),
        LIMITS,
    )
    .map_err(|error| {
        format!(
            "root {}: Clipboard::with_initial_version failed: {error:?}",
            root.name
        )
    })
}

struct Step<'a> {
    before: &'a Clipboard,
    action: Action,
    input: &'a Input,
    outcome: &'a Outcome,
    after: &'a Clipboard,
}

/// P1: Focus and fresh-serial gating plus bit-for-bit immutability on denial.
fn p1_focus_serial_and_denial_immutability(step: &Step<'_>) -> Checked {
    if step.after.epoch() != step.before.epoch() || step.after.limits() != step.before.limits() {
        return Err("P1 violated: step mutated fixed epoch or limits".to_string());
    }
    if let Outcome::Denied { .. } = step.outcome
        && step.after != step.before
    {
        return Err("P1 violated: denied input mutated core state".to_string());
    }
    match step.input {
        Input::SetSnapshot {
            session,
            focused_session,
            input_serial,
            min_fresh_serial,
            ..
        }
        | Input::ReadSnapshot {
            session,
            focused_session,
            input_serial,
            min_fresh_serial,
            ..
        } => {
            if *focused_session != Some(*session) {
                if !matches!(
                    step.outcome,
                    Outcome::Denied {
                        session: Some(s),
                        reason: DenyReason::NotFocused
                    } if *s == *session
                ) {
                    return Err(format!(
                        "P1 violated: unfocused request did not yield NotFocused: {:?}",
                        step.outcome
                    ));
                }
            } else if *input_serial < *min_fresh_serial
                && !matches!(
                    step.outcome,
                    Outcome::Denied {
                        session: Some(s),
                        reason: DenyReason::StaleInputSerial
                    } if *s == *session
                )
            {
                return Err(format!(
                    "P1 violated: stale serial did not yield StaleInputSerial: {:?}",
                    step.outcome
                ));
            }
            if matches!(step.outcome, Outcome::Accepted(_))
                && (*focused_session != Some(*session) || *input_serial < *min_fresh_serial)
            {
                return Err(
                    "P1 violated: accepted SetSnapshot/ReadSnapshot failed focus or serial gate"
                        .to_string(),
                );
            }
        }
        _ => {}
    }
    Ok(())
}

/// P2: Eager snapshot immutability, provider-exit survival, and owner-only revoke.
fn p2_immutability_exit_survival_and_revoke(step: &Step<'_>) -> Checked {
    match (step.input, step.outcome) {
        (
            Input::ReadSnapshot {
                session: input_session,
                ..
            },
            Outcome::Accepted(outputs),
        ) => {
            if step.after.snapshot_meta() != step.before.snapshot_meta() {
                return Err("P2 violated: ReadSnapshot altered snapshot metadata".to_string());
            }
            let Some(meta) = step.before.snapshot_meta() else {
                return Err("P2 violated: ReadSnapshot succeeded without snapshot".to_string());
            };
            let [
                Output::SnapshotDelivered {
                    session: delivered_session,
                    version,
                    payload,
                    ..
                },
            ] = outputs.as_slice()
            else {
                return Err(format!(
                    "P2 violated: ReadSnapshot emitted unexpected outputs: {outputs:?}"
                ));
            };
            if *delivered_session != *input_session
                || *version != meta.version
                || payload.len() != meta.byte_len
            {
                return Err(
                    "P2 violated: delivered snapshot session, version or byte length mismatched"
                        .to_string(),
                );
            }
        }
        (Input::ProviderExit { session }, outcome) => {
            if !matches!(outcome, Outcome::Accepted(_)) {
                return Err(format!(
                    "P2 violated: ProviderExit must never be denied: {outcome:?}"
                ));
            }
            if step.after.pending_reads_for(*session) != 0 {
                return Err(
                    "P2 violated: ProviderExit left exiting session pending reads".to_string(),
                );
            }
            for peer_idx in 0..CLIENTS {
                let peer = session_key(peer_idx);
                if peer != *session
                    && step.after.pending_reads_for(peer) != step.before.pending_reads_for(peer)
                {
                    return Err("P2 violated: ProviderExit altered peer pending reads".to_string());
                }
            }
            if step.before.has_snapshot() && !step.after.has_snapshot() {
                return Err("P2 violated: ProviderExit destroyed a sealed snapshot".to_string());
            }
            if let (Some(before_meta), Some(after_meta)) =
                (step.before.snapshot_meta(), step.after.snapshot_meta())
            {
                let expected_provider = if before_meta.provider == Some(*session) {
                    None
                } else {
                    before_meta.provider
                };
                if after_meta.provider != expected_provider
                    || after_meta.version != before_meta.version
                    || after_meta.byte_len != before_meta.byte_len
                    || after_meta.types != before_meta.types
                {
                    return Err("P2 violated: ProviderExit corrupted snapshot metadata".to_string());
                }
            }
        }
        (Input::ProviderRevoke { session }, outcome) => {
            let is_owner = step
                .before
                .snapshot_meta()
                .is_some_and(|meta| meta.provider == Some(*session));
            match (is_owner, outcome) {
                (true, Outcome::Accepted(outputs)) => {
                    if step.after.has_snapshot() {
                        return Err(
                            "P2 violated: accepted ProviderRevoke left snapshot".to_string()
                        );
                    }
                    if outputs.last()
                        != Some(&Output::Cleared {
                            reason: ClearReason::ProviderRevoked,
                        })
                    {
                        return Err(format!(
                            "P2 violated: accepted ProviderRevoke did not end with Cleared(ProviderRevoked): {outputs:?}"
                        ));
                    }
                }
                (
                    false,
                    Outcome::Denied {
                        session: Some(denied_session),
                        reason: DenyReason::NotProvider,
                    },
                ) if *denied_session == *session => {}
                _ => {
                    return Err(format!(
                        "P2 violated: ProviderRevoke owner={is_owner} yielded {outcome:?}"
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// P3: Resource bounds, non-zero ordered `QuotaDelta`, quota conservation, and
/// canonical zero-free `pending_read_sessions`.
fn p3_bounds_and_quota_conservation(step: &Step<'_>) -> Checked {
    if step.after.pending_reads() > MAX_PENDING {
        return Err("P3 violated: pending_reads exceeded MAX_PENDING".to_string());
    }
    let mut sum_pending = 0_usize;
    for (sess, count) in step.after.pending_read_sessions() {
        if count == 0 {
            return Err(format!(
                "P3 violated: zero pending-read entry retained for {sess:?}"
            ));
        }
        if count != step.after.pending_reads_for(sess) {
            return Err(
                "P3 violated: pending_read_sessions disagrees with pending_reads_for".to_string(),
            );
        }
        sum_pending += count;
    }
    if sum_pending != step.after.pending_reads() {
        return Err("P3 violated: pending_reads sum mismatch".to_string());
    }

    if let Some(meta) = step.after.snapshot_meta() {
        if meta.byte_len > MAX_PAYLOAD || meta.byte_len > PROVIDER_QUOTA {
            return Err("P3 violated: stored snapshot exceeded payload or quota bound".to_string());
        }
        if meta.types.is_empty() || meta.types.len() > MAX_TYPES {
            return Err("P3 violated: stored snapshot type count out of bounds".to_string());
        }
    }

    let mut deltas = [0_i64; CLIENTS];
    let mut saw_positive = false;
    if let Outcome::Accepted(outputs) = step.outcome {
        for out in outputs {
            if let Output::QuotaDelta {
                session,
                delta_bytes,
            } = out
            {
                if *delta_bytes == 0 {
                    return Err("P3 violated: zero QuotaDelta emitted".to_string());
                }
                if *delta_bytes < 0 && saw_positive {
                    return Err("P3 violated: refund QuotaDelta emitted after charge".to_string());
                }
                if *delta_bytes > 0 {
                    saw_positive = true;
                }
                let idx = record::session_index(*session)?;
                deltas[idx] += *delta_bytes;
            }
        }
    }
    let mut total_quota = 0_usize;
    for (idx, delta) in deltas.iter().enumerate() {
        let key = session_key(idx);
        let before_q = step.before.provider_quota_used(key) as i64;
        let after_q = step.after.provider_quota_used(key) as i64;
        if before_q + *delta != after_q {
            return Err(format!(
                "P3 violated: quota conservation failed for s{idx}: {before_q} + {delta} != {after_q}"
            ));
        }
        total_quota += step.after.provider_quota_used(key);
    }
    if total_quota != step.after.total_quota_used() {
        return Err("P3 violated: total_quota_used disagrees with session sum".to_string());
    }
    Ok(())
}

/// P4: Restricted-mode bidirectional clearing and same-state idempotence.
fn p4_restricted_mode_clearing(step: &Step<'_>) -> Checked {
    if let Input::RestrictedModeChanged { entered } = *step.input {
        if step.before.is_restricted() == entered {
            if *step.outcome != Outcome::Accepted(Vec::new()) || step.after != step.before {
                return Err(
                    "P4 violated: idempotent RestrictedModeChanged mutated state or emitted output"
                        .to_string(),
                );
            }
        } else {
            if step.after.is_restricted() != entered
                || step.after.has_snapshot()
                || step.after.pending_reads() != 0
                || step.after.pending_read_sessions().count() != 0
                || step.after.total_quota_used() != 0
                || step.after.version() != step.before.version()
            {
                return Err(
                    "P4 violated: RestrictedModeChanged transition failed to clear state cleanly"
                        .to_string(),
                );
            }
            let expected_reason = if entered {
                ClearReason::RestrictedModeEntered
            } else {
                ClearReason::RestrictedModeExited
            };
            let Outcome::Accepted(outputs) = step.outcome else {
                return Err("P4 violated: RestrictedModeChanged was denied".to_string());
            };
            if outputs.last()
                != Some(&Output::Cleared {
                    reason: expected_reason,
                })
            {
                return Err(format!(
                    "P4 violated: RestrictedModeChanged did not end with Cleared({expected_reason:?})"
                ));
            }
        }
    } else if step.after.is_restricted() != step.before.is_restricted() {
        return Err(
            "P4 violated: non-RestrictedModeChanged input mutated restricted_mode".to_string(),
        );
    }
    Ok(())
}

/// P5: Monotonic non-wrapping version tags and declared-type negotiation.
fn p5_monotonic_version_and_type_negotiation(step: &Step<'_>) -> Checked {
    let before_v = step.before.version().get();
    let after_v = step.after.version().get();
    match (step.input, step.outcome) {
        (Input::SetSnapshot { .. }, Outcome::Accepted(_)) => {
            if before_v.checked_add(1) != Some(after_v) {
                return Err(format!(
                    "P5 violated: accepted SetSnapshot did not increment version by 1 ({before_v} -> {after_v})"
                ));
            }
        }
        _ => {
            if after_v != before_v {
                return Err(format!(
                    "P5 violated: non-storing step changed version ({before_v} -> {after_v})"
                ));
            }
        }
    }
    if let Some(meta) = step.after.snapshot_meta()
        && meta.version != step.after.version()
    {
        return Err("P5 violated: snapshot_meta().version != core.version()".to_string());
    }
    if let (
        Input::ReadSnapshot {
            wanted_type,
            expected_version,
            ..
        },
        Outcome::Accepted(outputs),
    ) = (step.input, step.outcome)
    {
        let Some(meta) = step.before.snapshot_meta() else {
            return Err("P5 violated: delivered without snapshot".to_string());
        };
        if let Some(Output::SnapshotDelivered {
            type_tag, version, ..
        }) = outputs.first()
            && (type_tag.as_str() != wanted_type.as_str()
                || !meta.types.contains(type_tag)
                || expected_version.is_some_and(|exp| exp != *version))
        {
            return Err(
                "P5 violated: delivered type tag or version did not satisfy negotiation rules"
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// P6: Exact agreement with the independent reference model.
fn check_step(step: &Step<'_>, model: &mut Model) -> Checked<(Seen, Observed)> {
    p1_focus_serial_and_denial_immutability(step)?;
    p2_immutability_exit_survival_and_revoke(step)?;
    p3_bounds_and_quota_conservation(step)?;
    p4_restricted_mode_clearing(step)?;
    p5_monotonic_version_and_type_negotiation(step)?;

    let seen = record::seen(step.outcome)?;
    let observed = record::observed(step.after)?;
    let model_seen = model.step(step.action)?;
    if seen != model_seen {
        return Err(format!(
            "P6 violated: core outcome {seen:?} != model outcome {model_seen:?}"
        ));
    }
    let model_observed = model.observed();
    if observed != model_observed {
        return Err(format!(
            "P6 violated: core observed {observed:?} != model observed {model_observed:?}"
        ));
    }
    Ok((seen, observed))
}

#[derive(Debug, PartialEq, Eq)]
struct Transition {
    from: usize,
    action: usize,
    seen: Seen,
    to: usize,
    observed: Observed,
}

struct Exploration {
    root: &'static Root,
    states: Vec<Clipboard>,
    models: Vec<Model>,
    reached_by: Vec<Option<(usize, usize)>>,
    transitions: Vec<Transition>,
}

impl Exploration {
    fn path(&self, mut state: usize) -> Vec<usize> {
        let mut actions = Vec::new();
        while let Some((from, action)) = self.reached_by[state] {
            actions.push(action);
            state = from;
        }
        actions.reverse();
        actions
    }

    fn failure(&self, from: usize, action: usize, problem: &str) -> String {
        let all = actions();
        let mut trace: Vec<&str> = self
            .path(from)
            .into_iter()
            .map(|i| action_token(all[i]))
            .collect();
        trace.push(action_token(all[action]));
        format!(
            "root {} after {} steps [{}]: {problem}",
            self.root.name,
            trace.len(),
            trace.join(" -> ")
        )
    }
}

fn explore(root: &'static Root) -> Checked<Exploration> {
    let actions = actions();
    let first = root_core(root)?;
    let first_model = Model::root(root);
    if record::observed(&first)? != first_model.observed() {
        return Err(format!("root {}: initial core and model differ", root.name));
    }
    let mut known = BTreeMap::from([(first.clone(), 0)]);
    let mut known_models = BTreeMap::from([(first_model.clone(), 0)]);
    let mut exploration = Exploration {
        root,
        states: vec![first],
        models: vec![first_model],
        reached_by: vec![None],
        transitions: Vec::new(),
    };
    let mut layer = vec![0];
    for _ in 0..STEPS {
        let mut next = Vec::new();
        for from in layer {
            for (number, &action) in actions.iter().enumerate() {
                let before = exploration.states[from].clone();
                let mut after = before.clone();
                let input = to_input(action, &after);
                let outcome = after.step(input.clone());
                let mut model = exploration.models[from].clone();
                let step = Step {
                    before: &before,
                    action,
                    input: &input,
                    outcome: &outcome,
                    after: &after,
                };
                let (seen, observed) = check_step(&step, &mut model)
                    .map_err(|problem| exploration.failure(from, number, &problem))?;
                let to = match known.get(&after) {
                    Some(&existing) => {
                        if exploration.models[existing] != model {
                            return Err(exploration.failure(
                                from,
                                number,
                                "P6 violated: core reached existing state while model diverged",
                            ));
                        }
                        existing
                    }
                    None => {
                        let to = exploration.states.len();
                        if known_models.insert(model.clone(), to).is_some() {
                            return Err(exploration.failure(
                                from,
                                number,
                                "P6 violated: model reached existing state while core diverged",
                            ));
                        }
                        known.insert(after.clone(), to);
                        exploration.states.push(after);
                        exploration.models.push(model);
                        exploration.reached_by.push(Some((from, number)));
                        next.push(to);
                        to
                    }
                };
                exploration.transitions.push(Transition {
                    from,
                    action: number,
                    seen,
                    to,
                    observed,
                });
            }
        }
        layer = next;
    }
    Ok(exploration)
}

fn explore_all() -> Checked<Vec<Exploration>> {
    ROOTS.iter().map(explore).collect()
}

const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/exhaustive.tsv");
const HEADER: &str = "id\troot\tfrom\tinput\toutputs\tto\tobserved";

fn vectors(explorations: &[Exploration]) -> Checked<String> {
    let actions = actions();
    let mut text = format!("{HEADER}\n");
    let mut id = 0_usize;
    for exploration in explorations {
        for transition in &exploration.transitions {
            id += 1;
            writeln!(
                text,
                "{id}\t{}\t{}\t{}\t{}\t{}\t{}",
                exploration.root.name,
                transition.from,
                action_token(actions[transition.action]),
                transition.seen.tokens(),
                transition.to,
                transition.observed.tokens()
            )
            .map_err(|error| error.to_string())?;
        }
    }
    Ok(text)
}

fn compare(file: &[u8], computed: &str) -> Checked {
    if file == computed.as_bytes() {
        return Ok(());
    }
    let file = String::from_utf8_lossy(file);
    let mut old = file.split_inclusive('\n');
    let mut new = computed.split_inclusive('\n');
    for number in 1.. {
        match (new.next(), old.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                let shown = |line: Option<&str>| {
                    line.map_or("the end".to_string(), |line| format!("{line:?}"))
                };
                return Err(format!(
                    "{VECTORS}: line {number} is {} computed and {} in the file",
                    shown(a),
                    shown(b)
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn scope_actions_match_fixed_order_and_count() {
    let tokens: Vec<&str> = actions().into_iter().map(action_token).collect();
    assert_eq!(tokens.len(), ACTION_COUNT);
    assert_eq!(
        tokens,
        [
            "set:s0:t0:2",
            "set:s0:t0+t1:3",
            "set:s1:t1:1",
            "set:s1:t0:0",
            "set:s0:unfocused",
            "set:s0:stale",
            "set:s0:over-quota",
            "set:s0:over-bytes",
            "set:s0:over-types",
            "read:s0:t0:cur",
            "read:s1:t0:any",
            "read:s1:t1:any",
            "read:s0:t0:old",
            "read:s0:unfocused",
            "read:s1:stale",
            "complete:s0",
            "complete:s1",
            "exit:s0",
            "exit:s1",
            "revoke:s0",
            "revoke:s1",
            "restricted:enter",
            "restricted:exit",
        ]
    );
}

#[test]
fn scope_roots_initialize_expected_epochs_versions_and_limits() -> Checked {
    for root in &ROOTS {
        let core = root_core(root)?;
        assert_eq!(core.epoch(), Epoch::new(root.epoch));
        assert_eq!(core.version(), SnapshotVersion::new(root.initial_version));
        assert_eq!(core.limits(), LIMITS);
        assert!(!core.is_restricted());
        assert!(!core.has_snapshot());
        assert_eq!(core.pending_reads(), 0);
        assert_eq!(core.total_quota_used(), 0);
    }
    Ok(())
}

#[test]
fn every_step_within_five_actions_keeps_all_properties_and_matches_model() -> Checked {
    let explorations = explore_all()?;
    let states: Vec<usize> = explorations.iter().map(|e| e.states.len()).collect();
    let transitions: Vec<usize> = explorations.iter().map(|e| e.transitions.len()).collect();
    assert_eq!(states, STATES, "states from each root");
    assert_eq!(transitions, TRANSITIONS, "transitions from each root");
    assert_eq!(states.iter().sum::<usize>(), ALL_STATES);
    assert_eq!(transitions.iter().sum::<usize>(), ALL_TRANSITIONS);

    for exploration in &explorations {
        let expanded = exploration.transitions.len() / ACTION_COUNT;
        assert_eq!(expanded * ACTION_COUNT, exploration.transitions.len());
        for (index, transition) in exploration.transitions.iter().enumerate() {
            assert_eq!(
                (transition.from, transition.action),
                (index / ACTION_COUNT, index % ACTION_COUNT)
            );
        }
        for state in 0..exploration.states.len() {
            let depth = exploration.path(state).len();
            assert_eq!(depth < STEPS, state < expanded, "state {state}");
        }
    }
    let sequences = (ACTION_COUNT as u64).pow(STEPS as u32) * ROOTS.len() as u64;
    assert_eq!(sequences, EQUIVALENT_SEQUENCES);
    Ok(())
}

#[test]
fn replaying_shortest_path_of_each_state_matches_outcomes_and_state() -> Checked {
    let actions = actions();
    for exploration in explore_all()? {
        for (state, reached) in exploration.states.iter().enumerate() {
            let mut core = root_core(exploration.root)?;
            let mut at = 0;
            for action in exploration.path(state) {
                let input = to_input(actions[action], &core);
                let seen = record::seen(&core.step(input))?;
                let transition = &exploration.transitions[at * ACTION_COUNT + action];
                assert_eq!(seen, transition.seen, "state {state}");
                at = transition.to;
            }
            assert_eq!(at, state);
            assert_eq!(&core, reached, "state {state}");
        }
    }
    Ok(())
}

#[test]
fn exploration_is_identical_across_repeated_runs() -> Checked {
    for root in &ROOTS {
        let (first, second) = (explore(root)?, explore(root)?);
        assert_eq!(first.states, second.states);
        assert_eq!(first.transitions, second.transitions);
    }
    Ok(())
}

#[test]
fn first_transition_reaching_each_state_matches_shortest_path() -> Checked {
    for exploration in explore_all()? {
        let mut reached = BTreeSet::from([0]);
        for transition in &exploration.transitions {
            if reached.insert(transition.to) {
                assert_eq!(transition.to, reached.len() - 1);
                assert_eq!(
                    exploration.reached_by[transition.to],
                    Some((transition.from, transition.action))
                );
            }
        }
        assert_eq!(reached.len(), exploration.states.len());
    }
    Ok(())
}

#[test]
fn frozen_vectors_match_exploration_byte_for_byte_and_stay_within_size_bound() -> Checked {
    let computed = vectors(&explore_all()?)?;
    assert!(
        computed.len() <= MAX_VECTOR_BYTES,
        "computed vector size {} exceeds bound {MAX_VECTOR_BYTES}",
        computed.len()
    );
    let file = fs::read(VECTORS).map_err(|error| {
        format!("{VECTORS}: {error}; run the ignored test write_vectors to generate it")
    })?;
    assert!(
        file.len() <= MAX_VECTOR_BYTES,
        "frozen vector file size {} exceeds bound {MAX_VECTOR_BYTES}",
        file.len()
    );
    compare(&file, &computed)?;
    let text = String::from_utf8(file).map_err(|error| error.to_string())?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));
    let roots: Vec<&str> = lines
        .map(|line| line.split('\t').nth(1).unwrap_or_default())
        .collect();
    assert_eq!(roots.len(), ALL_TRANSITIONS);
    for (root, transitions) in ROOTS.iter().zip(TRANSITIONS) {
        let count = roots.iter().filter(|name| **name == root.name).count();
        assert_eq!(count, transitions, "root {}", root.name);
    }
    Ok(())
}

#[test]
fn frozen_vectors_replay_independently_through_core() -> Checked {
    let text = fs::read_to_string(VECTORS).map_err(|error| format!("{VECTORS}: {error}"))?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));

    let action_map: BTreeMap<&str, Action> = actions()
        .into_iter()
        .map(|action| (action_token(action), action))
        .collect();
    let mut root_states: BTreeMap<&str, Vec<Clipboard>> = BTreeMap::new();
    for root in &ROOTS {
        root_states.insert(root.name, vec![root_core(root)?]);
    }

    let mut expected_id = 0_usize;
    for line in lines {
        expected_id += 1;
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 7 {
            return Err(format!(
                "row {expected_id}: expected 7 columns, got {}",
                cols.len()
            ));
        }
        let id: usize = cols[0]
            .parse()
            .map_err(|error| format!("row {expected_id}: bad id: {error}"))?;
        assert_eq!(id, expected_id);
        let root_name = cols[1];
        let from: usize = cols[2]
            .parse()
            .map_err(|error| format!("row {expected_id}: bad from: {error}"))?;
        let action = *action_map
            .get(cols[3])
            .ok_or_else(|| format!("row {expected_id}: unknown action token `{}`", cols[3]))?;
        let expected_outputs = cols[4];
        let to: usize = cols[5]
            .parse()
            .map_err(|error| format!("row {expected_id}: bad to: {error}"))?;
        let expected_observed = cols[6];

        let states = root_states
            .get_mut(root_name)
            .ok_or_else(|| format!("row {expected_id}: unknown root `{root_name}`"))?;
        let mut core = states
            .get(from)
            .ok_or_else(|| format!("row {expected_id}: unknown state {from} in root {root_name}"))?
            .clone();
        let input = to_input(action, &core);
        let outcome = core.step(input);
        let seen_tok = record::seen(&outcome)?.tokens();
        let obs_tok = record::observed(&core)?.tokens();
        assert_eq!(
            seen_tok, expected_outputs,
            "row {expected_id} outputs mismatch"
        );
        assert_eq!(
            obs_tok, expected_observed,
            "row {expected_id} observed mismatch"
        );

        if to == states.len() {
            states.push(core);
        } else {
            let recorded = states
                .get(to)
                .ok_or_else(|| format!("row {expected_id}: state index jump to {to}"))?;
            assert_eq!(&core, recorded, "row {expected_id} target state mismatch");
        }
    }
    assert_eq!(expected_id, ALL_TRANSITIONS);
    for (root, count) in ROOTS.iter().zip(STATES) {
        assert_eq!(root_states[root.name].len(), count, "root {}", root.name);
    }
    Ok(())
}

fn is_abnf_number(tok: &str) -> bool {
    tok == "0"
        || (tok.starts_with(|c: char| matches!(c, '1'..='9'))
            && tok.bytes().all(|b| b.is_ascii_digit()))
}

fn is_abnf_positive(tok: &str) -> bool {
    tok.starts_with(|c: char| matches!(c, '1'..='9')) && tok.bytes().all(|b| b.is_ascii_digit())
}

fn is_abnf_session(tok: &str) -> bool {
    matches!(tok, "s0" | "s1")
}

fn is_abnf_type_tok(tok: &str) -> bool {
    matches!(tok, "t0" | "t1")
}

fn is_abnf_lhex_payload(tok: &str) -> bool {
    tok == "-"
        || (!tok.is_empty()
            && tok.len().is_multiple_of(2)
            && tok.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn is_abnf_deny_reason(tok: &str) -> bool {
    matches!(
        tok,
        "not-focused"
            | "stale-input-serial"
            | "payload-too-large"
            | "empty-types"
            | "too-many-types"
            | "type-tag-too-long"
            | "invalid-type-tag"
            | "duplicate-type-tag"
            | "quota-exceeded"
            | "version-exhausted"
            | "pending-reads-exceeded"
            | "empty"
            | "version-mismatch"
            | "type-not-offered"
            | "not-provider"
            | "no-pending-read"
    )
}

fn is_abnf_event(tok: &str) -> bool {
    let parts: Vec<&str> = tok.split(':').collect();
    match parts.as_slice() {
        ["stored", version, bytes] => is_abnf_number(version) && is_abnf_number(bytes),
        ["delivered", sess, ty, version, hex] => {
            is_abnf_session(sess)
                && is_abnf_type_tok(ty)
                && is_abnf_number(version)
                && is_abnf_lhex_payload(hex)
        }
        ["quota", sess, delta] => {
            is_abnf_session(sess)
                && delta
                    .strip_prefix('+')
                    .or_else(|| delta.strip_prefix('-'))
                    .is_some_and(is_abnf_positive)
        }
        ["cleared", reason] => matches!(
            *reason,
            "provider-revoked" | "restricted-entered" | "restricted-exited"
        ),
        _ => false,
    }
}

fn is_abnf_observed(tok: &str) -> bool {
    let parts: Vec<&str> = tok.split('/').collect();
    let [version, mode, snap, quota, pending] = parts.as_slice() else {
        return false;
    };
    if !is_abnf_number(version) || !matches!(*mode, "n" | "r") {
        return false;
    }
    let snap_ok = *snap == "none" || {
        let sp: Vec<&str> = snap.split('.').collect();
        matches!(
            sp.as_slice(),
            [owner, types, len]
                if (*owner == "none" || is_abnf_session(owner))
                    && !types.is_empty()
                    && types.split('+').all(is_abnf_type_tok)
                    && is_abnf_number(len)
        )
    };
    let pair_ok = |s: &str| {
        s.split_once('.')
            .is_some_and(|(a, b)| is_abnf_number(a) && is_abnf_number(b))
    };
    snap_ok && pair_ok(quota) && pair_ok(pending)
}

#[test]
fn frozen_vectors_conform_to_documented_abnf() -> Checked {
    let bytes = fs::read(VECTORS).map_err(|error| format!("{VECTORS}: {error}"))?;
    assert!(
        bytes
            .iter()
            .all(|&b| b == b'\n' || b == b'\t' || (0x20..=0x7E).contains(&b)),
        "exhaustive.tsv must be strict LF-only printable ASCII with tabs"
    );
    assert!(bytes.ends_with(b"\n"), "exhaustive.tsv must end with LF");

    let text = String::from_utf8(bytes).map_err(|error| error.to_string())?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));

    let valid_inputs: BTreeSet<&str> = actions().into_iter().map(action_token).collect();
    let mut count = 0_usize;
    for line in lines {
        count += 1;
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 7, "row {count}: expected 7 columns");
        assert!(
            is_abnf_positive(cols[0]),
            "row {count}: bad id `{}`",
            cols[0]
        );
        assert!(
            matches!(cols[1], "A" | "B"),
            "row {count}: bad root `{}`",
            cols[1]
        );
        assert!(
            is_abnf_number(cols[2]),
            "row {count}: bad from `{}`",
            cols[2]
        );
        assert!(
            valid_inputs.contains(cols[3]),
            "row {count}: bad input `{}`",
            cols[3]
        );

        let outs = cols[4];
        let outs_ok = outs == "-" || {
            if let Some(rest) = outs.strip_prefix("denied:") {
                rest.split_once(':').is_some_and(|(s, r)| {
                    (s == "none" || is_abnf_session(s)) && is_abnf_deny_reason(r)
                })
            } else {
                !outs.is_empty() && outs.split(';').all(is_abnf_event)
            }
        };
        assert!(outs_ok, "row {count}: bad outputs `{outs}`");
        assert!(is_abnf_number(cols[5]), "row {count}: bad to `{}`", cols[5]);
        assert!(
            is_abnf_observed(cols[6]),
            "row {count}: bad observed `{}`",
            cols[6]
        );
    }
    assert_eq!(count, ALL_TRANSITIONS);
    Ok(())
}

#[test]
#[ignore = "writes tests/vectors/exhaustive.tsv; run after changing the clipboard core or exhaustive scope"]
fn write_vectors() -> Checked {
    let text = vectors(&explore_all()?)?;
    if text.len() > MAX_VECTOR_BYTES {
        return Err(format!(
            "generated vectors ({} bytes) exceed {MAX_VECTOR_BYTES} byte limit",
            text.len()
        ));
    }
    fs::create_dir_all(VECTOR_DIR).map_err(|error| format!("{VECTOR_DIR}: {error}"))?;
    fs::write(VECTORS, text).map_err(|error| format!("{VECTORS}: {error}"))
}
