//! Bounded exhaustive exploration of `kosmo-capture` against an independent
//! reference model.
//!
//! Scope: two client sessions (`s0`, `s1`), two surfaces (`u0`, `u1`),
//! `Limits { grants: 2, active_captures: 2, uncapturable_surfaces: 2 }`, and
//! 17 fixed actions explored breadth first across three roots recorded in one
//! frozen TSV vector file:
//!
//! - Root `R`: `BuildProfile::Release` empty root (`STEPS = 3`), verifying
//!   zero grantable roles and unconditional denial across every reachable path.
//! - Root `T`: `BuildProfile::Test` empty root (`STEPS = 4`), covering cold
//!   start grants, no-role denial, invalid expiry, uncapturable marking, and
//!   first capture lifecycle.
//! - Root `C`: `BuildProfile::Test` seeded root (`s0` holding `AllOutputs`
//!   expiring at `20`, `s1` holding `Surface(u0)` expiring at `30`, `u0`
//!   marked uncapturable, `now = 10`; `STEPS = 4`), covering concurrent
//!   captures, scope mismatches, the active-capture limit, partial and final indicator
//!   transitions, expiry ticks at `20` and `30`, regressed time, live mask
//!   updates, role revocation, and session close.
//!
//! Regenerate the frozen vectors from the repository root with:
//!
//! ```sh
//! cargo test --locked --manifest-path display/Cargo.toml -p kosmo-capture --test exhaustive -- --ignored write_vectors
//! ```

mod model;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, DenyReason, Input, Limits,
    Outcome, Output, SessionKey, SurfaceKey,
};
use kosmo_types::MonoTime;

use model::Model;
use record::{Observed, ScopeTarget, Seen};

/// Result type for exhaustive exploration helpers and tests.
pub type Checked<T = ()> = Result<T, String>;

/// Number of client sessions in the exhaustive scope (`s0`, `s1`).
pub const SESSIONS: usize = 2;
/// Number of surfaces in the exhaustive scope (`u0`, `u1`).
pub const SURFACES: usize = 2;
/// Number of fixed actions applied at every expanded state.
pub const ACTION_COUNT: usize = 17;
/// Exact reachable states from roots `R`, `T`, and `C`.
pub const STATES: [usize; 3] = [8, 56, 97];
/// Exact combined reachable states across all three roots.
pub const ALL_STATES: usize = 161;
/// Exact transitions walked from roots `R`, `T`, and `C`.
pub const TRANSITIONS: [usize; 3] = [136, 544, 1_037];
/// Exact combined transitions across all three roots.
pub const ALL_TRANSITIONS: usize = 1_717;
/// Maximum combined transitions budget across all three roots.
pub const MAX_COMBINED_TRANSITIONS: usize = 25_000;
/// Maximum frozen vector byte budget (2 MB).
pub const MAX_VECTOR_BYTES: usize = 2_000_000;

/// Bounds configured for every root.
pub const LIMITS: Limits = Limits {
    grants: SESSIONS,
    active_captures: 2,
    uncapturable_surfaces: SURFACES,
};

/// Which of the three exploration roots to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    ReleaseEmpty,
    TestEmpty,
    TestSeeded,
}

/// Configuration of one exploration root.
pub struct Root {
    pub name: &'static str,
    pub kind: RootKind,
    pub steps: usize,
}

/// Three roots explored in fixed order into `tests/vectors/exhaustive.tsv`.
pub static ROOTS: [Root; 3] = [
    Root {
        name: "R",
        kind: RootKind::ReleaseEmpty,
        steps: 3,
    },
    Root {
        name: "T",
        kind: RootKind::TestEmpty,
        steps: 4,
    },
    Root {
        name: "C",
        kind: RootKind::TestSeeded,
        steps: 4,
    },
];

/// Fixed ordered actions explored at every state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Grant {
        session: usize,
        scope: ScopeTarget,
        expires_at: u64,
        now: u64,
    },
    Revoke(usize),
    Start {
        session: usize,
        target: ScopeTarget,
        now: u64,
    },
    Stop(u64),
    Tick(u64),
    SetUncapturable {
        surface: usize,
        uncapturable: bool,
    },
    Close(usize),
}

/// Returns the 17 fixed actions in canonical order.
pub fn actions() -> Vec<Action> {
    vec![
        Action::Grant {
            session: 0,
            scope: ScopeTarget::AllOutputs,
            expires_at: 20,
            now: 10,
        },
        Action::Grant {
            session: 1,
            scope: ScopeTarget::Surface(0),
            expires_at: 30,
            now: 10,
        },
        Action::Grant {
            session: 0,
            scope: ScopeTarget::AllOutputs,
            expires_at: 10,
            now: 10,
        },
        Action::Revoke(0),
        Action::Revoke(1),
        Action::Start {
            session: 0,
            target: ScopeTarget::AllOutputs,
            now: 10,
        },
        Action::Start {
            session: 0,
            target: ScopeTarget::AllOutputs,
            now: 20,
        },
        Action::Start {
            session: 1,
            target: ScopeTarget::Surface(0),
            now: 10,
        },
        Action::Start {
            session: 1,
            target: ScopeTarget::Surface(1),
            now: 10,
        },
        Action::Stop(1),
        Action::Stop(2),
        Action::Tick(5),
        Action::Tick(20),
        Action::Tick(30),
        Action::SetUncapturable {
            surface: 0,
            uncapturable: true,
        },
        Action::SetUncapturable {
            surface: 0,
            uncapturable: false,
        },
        Action::Close(0),
    ]
}

/// Canonical TSV token for `action`.
pub fn action_token(action: Action) -> String {
    let target = |t: ScopeTarget| match t {
        ScopeTarget::AllOutputs => "all".to_string(),
        ScopeTarget::Surface(u) => format!("u{u}"),
    };
    match action {
        Action::Grant {
            session,
            scope,
            expires_at,
            now,
        } => {
            if expires_at <= now {
                format!("grant:s{session}:bad-exp@{now}")
            } else {
                format!("grant:s{session}:{}:{expires_at}@{now}", target(scope))
            }
        }
        Action::Revoke(session) => format!("revoke:s{session}"),
        Action::Start {
            session,
            target: req,
            now,
        } => format!("start:s{session}:{}@{now}", target(req)),
        Action::Stop(id) => format!("stop:c{id}"),
        Action::Tick(now) => format!("tick:{now}"),
        Action::SetUncapturable {
            surface,
            uncapturable,
        } => {
            let flag = if uncapturable { "on" } else { "off" };
            format!("mask:u{surface}:{flag}")
        }
        Action::Close(session) => format!("close:s{session}"),
    }
}

fn input_for(action: Action) -> Input {
    match action {
        Action::Grant {
            session,
            scope,
            expires_at,
            now,
        } => Input::GrantRole {
            session: SessionKey::new(session as u64),
            scope: match scope {
                ScopeTarget::AllOutputs => CaptureScope::AllOutputs,
                ScopeTarget::Surface(u) => CaptureScope::Surface(SurfaceKey::new(u as u64)),
            },
            expires_at: MonoTime::from_nanos(expires_at),
            now: MonoTime::from_nanos(now),
        },
        Action::Revoke(session) => Input::RevokeRole {
            session: SessionKey::new(session as u64),
        },
        Action::Start {
            session,
            target,
            now,
        } => Input::StartCapture {
            session: SessionKey::new(session as u64),
            target: match target {
                ScopeTarget::AllOutputs => CaptureTarget::AllOutputs,
                ScopeTarget::Surface(u) => CaptureTarget::Surface(SurfaceKey::new(u as u64)),
            },
            now: MonoTime::from_nanos(now),
        },
        Action::Stop(id) => Input::StopCapture {
            capture_id: CaptureId::new(id),
        },
        Action::Tick(now) => Input::Tick {
            now: MonoTime::from_nanos(now),
        },
        Action::SetUncapturable {
            surface,
            uncapturable,
        } => Input::SetUncapturable {
            surface: SurfaceKey::new(surface as u64),
            uncapturable,
        },
        Action::Close(session) => Input::SessionClosed {
            session: SessionKey::new(session as u64),
        },
    }
}

fn root_core(root: &Root) -> Checked<CaptureAuth> {
    match root.kind {
        RootKind::ReleaseEmpty => {
            CaptureAuth::for_release(LIMITS).map_err(|err| format!("root {}: {err:?}", root.name))
        }
        RootKind::TestEmpty => CaptureAuth::new(BuildProfile::Test, LIMITS)
            .map_err(|err| format!("root {}: {err:?}", root.name)),
        RootKind::TestSeeded => {
            let mut auth = CaptureAuth::new(BuildProfile::Test, LIMITS)
                .map_err(|err| format!("root {}: {err:?}", root.name))?;
            let seed_inputs = [
                Input::SetUncapturable {
                    surface: SurfaceKey::new(0),
                    uncapturable: true,
                },
                Input::GrantRole {
                    session: SessionKey::new(0),
                    scope: CaptureScope::AllOutputs,
                    expires_at: MonoTime::from_nanos(20),
                    now: MonoTime::from_nanos(10),
                },
                Input::GrantRole {
                    session: SessionKey::new(1),
                    scope: CaptureScope::Surface(SurfaceKey::new(0)),
                    expires_at: MonoTime::from_nanos(30),
                    now: MonoTime::from_nanos(10),
                },
            ];
            for inp in seed_inputs {
                let outcome = auth.step(inp);
                if outcome != Outcome::Accepted(Vec::new()) {
                    return Err(format!("root {}: seed {inp:?} gave {outcome:?}", root.name));
                }
            }
            Ok(auth)
        }
    }
}

struct Step<'a> {
    before: &'a CaptureAuth,
    action: Action,
    outcome: &'a Outcome,
    after: &'a CaptureAuth,
}

impl Step<'_> {
    fn outputs(&self) -> &[Output] {
        match self.outcome {
            Outcome::Accepted(out) => out,
            Outcome::Rejected(_) => &[],
        }
    }

    fn is_denied(&self) -> bool {
        matches!(self.outputs(), [Output::CaptureDenied { .. }])
    }
}

/// P1: Under `BuildProfile::Release`, grantable roles stay 0, grants and
/// active captures stay empty, indicator stays off, and every grant/start
/// request is unconditionally denied with `ReleaseBuildDisabled`.
fn p1_release_build_zero_roles(step: &Step) -> Checked {
    if step.after.profile() != BuildProfile::Release {
        return Ok(());
    }
    if step.after.grantable_roles() != 0 {
        return Err("Release profile reported non-zero grantable_roles()".to_string());
    }
    if !step.after.grants().is_empty()
        || !step.after.active_captures().is_empty()
        || step.after.capture_active()
    {
        return Err("Release profile held grants or active captures".to_string());
    }
    if let Action::Grant { session, .. } | Action::Start { session, .. } = step.action {
        let expected = Outcome::Accepted(vec![Output::CaptureDenied {
            session: SessionKey::new(session as u64),
            reason: DenyReason::ReleaseBuildDisabled,
        }]);
        if *step.outcome != expected || step.after != step.before {
            return Err("Release profile failed to deny Grant/Start atomically".to_string());
        }
    }
    Ok(())
}

/// P2: Monotonic time never regresses; every active capture is backed by a
/// same-session grant covering its target with `capture.expires_at <= grant.expires_at`
/// and `capture.expires_at > last_time`.
fn p2_authorization_expiry_and_monotonic_time(step: &Step) -> Checked {
    if step.after.last_time() < step.before.last_time() {
        return Err("last_time regressed".to_string());
    }
    for (&cid, cap) in step.after.active_captures() {
        let Some(grant) = step.after.grant(cap.session) else {
            return Err(format!("active capture {cid:?} has no owning grant"));
        };
        if !grant.scope.covers(cap.target) {
            return Err(format!("active capture {cid:?} target escapes grant scope"));
        }
        if cap.expires_at > grant.expires_at {
            return Err(format!(
                "active capture {cid:?} expires after its owning grant"
            ));
        }
        if cap.expires_at <= step.after.last_time() {
            return Err(format!(
                "active capture {cid:?} remained live at or past last_time"
            ));
        }
    }
    if matches!(
        step.action,
        Action::Tick(_) | Action::Grant { .. } | Action::Start { .. }
    ) && matches!(step.outcome, Outcome::Accepted(_))
        && !step.is_denied()
    {
        for (&sess, grant) in step.after.grants() {
            if grant.expires_at <= step.after.last_time() {
                return Err(format!(
                    "expired grant for {sess:?} survived accepted time-bearing step"
                ));
            }
        }
    }
    Ok(())
}

/// P3: Uncapturable surfaces stay sorted and appear identically in every
/// `CaptureAllowed.mask_surfaces` and `MaskUpdated.mask_surfaces`; `MaskUpdated`
/// fires iff `SetUncapturable` changed the set while captures are active.
fn p3_uncapturable_masking(step: &Step) -> Checked {
    let expected_mask = step.after.mask_surfaces();
    if !expected_mask
        .iter()
        .copied()
        .eq(step.after.uncapturable_surfaces().iter().copied())
    {
        return Err("mask_surfaces disagrees with uncapturable_surfaces".to_string());
    }
    if expected_mask.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("mask_surfaces is not strictly ascending".to_string());
    }
    let mut mask_updated_count = 0_usize;
    for output in step.outputs() {
        match output {
            Output::CaptureAllowed { mask_surfaces, .. } => {
                if *mask_surfaces != expected_mask {
                    return Err(
                        "CaptureAllowed.mask_surfaces differs from uncapturable set".to_string()
                    );
                }
            }
            Output::MaskUpdated { mask_surfaces } => {
                mask_updated_count += 1;
                if *mask_surfaces != expected_mask {
                    return Err(
                        "MaskUpdated.mask_surfaces differs from uncapturable set".to_string()
                    );
                }
            }
            _ => {}
        }
    }
    let set_changed = step.after.uncapturable_surfaces() != step.before.uncapturable_surfaces();
    let expect_update = set_changed && !step.after.active_captures().is_empty();
    if (mask_updated_count == 1) != expect_update || mask_updated_count > 1 {
        return Err(format!(
            "MaskUpdated mismatch: count={mask_updated_count}, expected={expect_update}"
        ));
    }
    Ok(())
}

/// P4: `capture_active()` is equivalent to `!active_captures().is_empty()` and
/// `IndicatorCaptureActive` fires exclusively on exact `0->1` and `1->0` edges.
fn p4_capture_indicator_equivalence(step: &Step) -> Checked {
    let before_active = !step.before.active_captures().is_empty();
    let after_active = !step.after.active_captures().is_empty();
    if step.after.capture_active() != after_active {
        return Err("capture_active() disagrees with !active_captures().is_empty()".to_string());
    }
    let ind_events: Vec<bool> = step
        .outputs()
        .iter()
        .filter_map(|o| match *o {
            Output::IndicatorCaptureActive(v) => Some(v),
            _ => None,
        })
        .collect();
    let expected = match (before_active, after_active) {
        (false, true) => vec![true],
        (true, false) => vec![false],
        _ => Vec::new(),
    };
    if ind_events != expected {
        return Err(format!(
            "IndicatorCaptureActive mismatch: got {ind_events:?}, expected {expected:?}"
        ));
    }
    Ok(())
}

/// P5: `CaptureStopped` outputs are strictly ordered by ascending `CaptureId`;
/// `RevokeRole` and `SessionClosed` remove the target session's grant and
/// captures without disturbing peer sessions.
fn p5_stop_ordering_and_session_cleanup(step: &Step) -> Checked {
    let stopped_ids: Vec<CaptureId> = step
        .outputs()
        .iter()
        .filter_map(|o| match *o {
            Output::CaptureStopped { capture_id, .. } => Some(capture_id),
            _ => None,
        })
        .collect();
    if stopped_ids.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("CaptureStopped outputs are not in ascending CaptureId order".to_string());
    }
    if let Action::Revoke(session) | Action::Close(session) = step.action {
        let key = SessionKey::new(session as u64);
        if step.after.grant(key).is_some() {
            return Err("RevokeRole / SessionClosed left target session grant behind".to_string());
        }
        if step
            .after
            .active_captures()
            .values()
            .any(|cap| cap.session == key)
        {
            return Err("RevokeRole / SessionClosed left active capture behind".to_string());
        }
        for (&other_sess, &before_grant) in step.before.grants() {
            if other_sess != key && step.after.grant(other_sess) != Some(before_grant) {
                return Err("RevokeRole / SessionClosed altered peer session grant".to_string());
            }
        }
        for (&cid, &before_cap) in step.before.active_captures() {
            if before_cap.session != key && step.after.active_capture(cid) != Some(before_cap) {
                return Err("RevokeRole / SessionClosed altered peer active capture".to_string());
            }
        }
    }
    Ok(())
}

/// P6: Capacity bounds hold, `CaptureId` grows strictly monotonically by 1 iff
/// `CaptureAllowed` is emitted, and every rejection or denial leaves state
/// completely unchanged.
fn p6_bounds_monotonic_id_and_atomicity(step: &Step) -> Checked {
    if step.after.grants().len() > LIMITS.grants
        || step.after.active_captures().len() > LIMITS.active_captures
        || step.after.uncapturable_surfaces().len() > LIMITS.uncapturable_surfaces
    {
        return Err("core exceeded configured Limits".to_string());
    }
    if (matches!(step.outcome, Outcome::Rejected(_)) || step.is_denied())
        && step.after != step.before
    {
        return Err("rejected or denied step mutated CaptureAuth state".to_string());
    }
    let allowed: Vec<CaptureId> = step
        .outputs()
        .iter()
        .filter_map(|o| match *o {
            Output::CaptureAllowed { capture_id, .. } => Some(capture_id),
            _ => None,
        })
        .collect();
    if allowed.len() > 1 {
        return Err("single step emitted more than one CaptureAllowed".to_string());
    }
    let before_next = step.before.next_capture_id().get();
    let after_next = step.after.next_capture_id().get();
    if let Some(&cid) = allowed.first() {
        if cid.get() != before_next || before_next.checked_add(1) != Some(after_next) {
            return Err(
                "CaptureAllowed did not allocate and advance monotonic CaptureId".to_string(),
            );
        }
    } else if after_next != before_next {
        return Err("next_capture_id changed without CaptureAllowed".to_string());
    }
    Ok(())
}

const RULES: [fn(&Step) -> Checked; 6] = [
    p1_release_build_zero_roles,
    p2_authorization_expiry_and_monotonic_time,
    p3_uncapturable_masking,
    p4_capture_indicator_equivalence,
    p5_stop_ordering_and_session_cleanup,
    p6_bounds_monotonic_id_and_atomicity,
];

fn check_step(step: &Step, model: &mut Model) -> Checked<(Seen, Observed)> {
    for rule in RULES {
        rule(step)?;
    }
    let seen = record::seen(step.outcome)?;
    let observed = record::observed(step.after)?;
    let expected = model.step(step.action);
    if seen != expected {
        return Err(format!(
            "core outcome {} differs from model {}",
            seen.tokens(),
            expected.tokens()
        ));
    }
    if observed != model.observed() {
        return Err(format!(
            "core state {} differs from model {}",
            observed.tokens(),
            model.observed().tokens()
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
    states: Vec<CaptureAuth>,
    models: Vec<Model>,
    reached_by: Vec<Option<(usize, usize)>>,
    transitions: Vec<Transition>,
}

impl Exploration {
    fn path(&self, state: usize) -> Vec<usize> {
        let mut path = Vec::new();
        let mut at = state;
        while let Some(Some((from, action))) = self.reached_by.get(at) {
            path.push(*action);
            at = *from;
        }
        path.reverse();
        path
    }

    fn failure(&self, from: usize, action: usize, problem: &str) -> String {
        let actions = actions();
        let tokens: Vec<String> = self
            .path(from)
            .into_iter()
            .chain([action])
            .map(|idx| action_token(actions[idx]))
            .collect();
        format!("root {}, {}: {problem}", self.root.name, tokens.join(" "))
    }
}

fn explore(root: &'static Root) -> Checked<Exploration> {
    let actions = actions();
    let first = root_core(root)?;
    let first_model = Model::root(root.kind);
    if record::observed(&first)? != first_model.observed() {
        return Err(format!("root {}: core and model disagree", root.name));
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
    for _ in 0..root.steps {
        if layer.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for from in layer {
            for (action_idx, &action) in actions.iter().enumerate() {
                let before = exploration.states[from].clone();
                let mut after = before.clone();
                let outcome = after.step(input_for(action));
                let mut model = exploration.models[from].clone();
                let step = Step {
                    before: &before,
                    action,
                    outcome: &outcome,
                    after: &after,
                };
                let (seen, observed) = check_step(&step, &mut model)
                    .map_err(|problem| exploration.failure(from, action_idx, &problem))?;
                let to = match known.get(&after) {
                    Some(&existing) => {
                        if exploration.models[existing] != model {
                            return Err(exploration.failure(
                                from,
                                action_idx,
                                "core matched existing state but model did not",
                            ));
                        }
                        existing
                    }
                    None => {
                        let new_id = exploration.states.len();
                        if known_models.insert(model.clone(), new_id).is_some() {
                            return Err(exploration.failure(
                                from,
                                action_idx,
                                "core reached new state but model matched existing state",
                            ));
                        }
                        known.insert(after.clone(), new_id);
                        exploration.states.push(after);
                        exploration.models.push(model);
                        exploration.reached_by.push(Some((from, action_idx)));
                        next.push(new_id);
                        new_id
                    }
                };
                exploration.transitions.push(Transition {
                    from,
                    action: action_idx,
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
            .map_err(|err| err.to_string())?;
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
    for line_no in 1.. {
        match (new.next(), old.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                return Err(format!(
                    "{VECTORS}: line {line_no} differs: computed {a:?} vs file {b:?}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn scope_actions_match_fixed_order_and_count() {
    let tokens: Vec<String> = actions().into_iter().map(action_token).collect();
    assert_eq!(tokens.len(), ACTION_COUNT);
    assert_eq!(
        tokens,
        [
            "grant:s0:all:20@10",
            "grant:s1:u0:30@10",
            "grant:s0:bad-exp@10",
            "revoke:s0",
            "revoke:s1",
            "start:s0:all@10",
            "start:s0:all@20",
            "start:s1:u0@10",
            "start:s1:u1@10",
            "stop:c1",
            "stop:c2",
            "tick:5",
            "tick:20",
            "tick:30",
            "mask:u0:on",
            "mask:u0:off",
            "close:s0",
        ]
    );
}

#[test]
fn exhaustive_three_roots_satisfy_all_invariants_and_agree_with_model() -> Checked {
    let explorations = explore_all()?;
    let states: Vec<usize> = explorations.iter().map(|e| e.states.len()).collect();
    let transitions: Vec<usize> = explorations.iter().map(|e| e.transitions.len()).collect();
    assert_eq!(states, STATES, "states per root");
    assert_eq!(transitions, TRANSITIONS, "transitions per root");
    assert_eq!(states.iter().sum::<usize>(), ALL_STATES);
    let total_transitions: usize = transitions.iter().sum();
    assert_eq!(total_transitions, ALL_TRANSITIONS);
    assert!(
        total_transitions <= MAX_COMBINED_TRANSITIONS,
        "combined transitions {total_transitions} exceeded cap {MAX_COMBINED_TRANSITIONS}"
    );
    for exploration in &explorations {
        let expanded = exploration.transitions.len() / ACTION_COUNT;
        assert_eq!(expanded * ACTION_COUNT, exploration.transitions.len());
        for (idx, transition) in exploration.transitions.iter().enumerate() {
            assert_eq!(
                (transition.from, transition.action),
                (idx / ACTION_COUNT, idx % ACTION_COUNT)
            );
        }
        let mut reached = BTreeSet::from([0]);
        for transition in &exploration.transitions {
            if reached.insert(transition.to) {
                assert_eq!(transition.to, reached.len() - 1);
            }
        }
        assert_eq!(reached.len(), exploration.states.len());
        for state in 0..exploration.states.len() {
            let depth = exploration.path(state).len();
            assert_eq!(
                depth < exploration.root.steps,
                state < expanded,
                "root {} state {state}",
                exploration.root.name
            );
        }
    }
    Ok(())
}

#[test]
fn replaying_every_state_path_matches_exploration_deterministically() -> Checked {
    let actions = actions();
    let first = explore_all()?;
    let second = explore_all()?;
    for (a, b) in first.iter().zip(&second) {
        assert_eq!(a.states, b.states);
        assert_eq!(a.transitions, b.transitions);
    }
    for exploration in &first {
        for (state, expected_core) in exploration.states.iter().enumerate() {
            let mut core = root_core(exploration.root)?;
            let mut at = 0;
            for action_idx in exploration.path(state) {
                let outcome = core.step(input_for(actions[action_idx]));
                let seen = record::seen(&outcome)?;
                let transition = &exploration.transitions[at * ACTION_COUNT + action_idx];
                assert_eq!(
                    seen, transition.seen,
                    "root {} state {state}",
                    exploration.root.name
                );
                at = transition.to;
            }
            assert_eq!(at, state);
            assert_eq!(
                &core, expected_core,
                "root {} state {state}",
                exploration.root.name
            );
        }
    }
    Ok(())
}

#[test]
fn frozen_vectors_match_exploration_byte_for_byte_within_budget() -> Checked {
    let explorations = explore_all()?;
    let computed = vectors(&explorations)?;
    assert!(
        computed.len() <= MAX_VECTOR_BYTES,
        "vector size {} exceeds {} bytes",
        computed.len(),
        MAX_VECTOR_BYTES
    );
    let file = fs::read(VECTORS).map_err(|err| {
        format!("{VECTORS}: {err}; run the ignored write_vectors test to generate it")
    })?;
    compare(&file, &computed)?;
    let text = String::from_utf8(file).map_err(|err| err.to_string())?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));
    let roots: Vec<&str> = lines
        .map(|line| line.split('\t').nth(1).unwrap_or_default())
        .collect();
    assert_eq!(roots.len(), ALL_TRANSITIONS);
    for (root, expected) in ROOTS.iter().zip(TRANSITIONS) {
        let count = roots.iter().filter(|name| **name == root.name).count();
        assert_eq!(count, expected, "root {}", root.name);
    }
    Ok(())
}

#[test]
#[ignore = "writes the frozen vectors; run after changing kosmo-capture behavior or scope"]
fn write_vectors() -> Checked {
    let text = vectors(&explore_all()?)?;
    if text.len() > MAX_VECTOR_BYTES {
        return Err(format!(
            "vector size {} exceeds {} bytes",
            text.len(),
            MAX_VECTOR_BYTES
        ));
    }
    fs::create_dir_all(VECTOR_DIR).map_err(|err| format!("{VECTOR_DIR}: {err}"))?;
    fs::write(VECTORS, text).map_err(|err| format!("{VECTORS}: {err}"))
}
