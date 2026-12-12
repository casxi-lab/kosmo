//! Bounded exhaustive exploration of `kosmo-indicator` against an independent
//! reference model.
//!
//! Scope: two logical outputs (`o0`, `o1`), three policy states (`Unknown`,
//! `Normal`, `Restricted("7F3A", 42)`), two capture states, three foreground
//! application states (`None`, `a0`, `a1`), two shell health states, two
//! verification-key states, and 18 fixed actions (including invalid short code,
//! empty rectangle, and unknown-output removal negative inputs) explored
//! breadth first from root `A` to depth `STEPS = 8`. Because the longest
//! shortest path from root `A` has length 7, depth 8 reaches the complete
//! closure of the finite graph (`288` states, `5,184` transitions) with zero
//! invariant violations.
//!
//! Regenerate the frozen vectors from the repository root with:
//!
//! ```sh
//! cargo test --locked --manifest-path display/Cargo.toml -p kosmo-indicator --test exhaustive -- --ignored write_vectors
//! ```

mod model;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use kosmo_indicator::{
    AppId, AssetKey, Indicator, Input, Limits, Outcome, OutputKey, PolicyState, PolicyUpdate,
    ReservedRect, ShellHealth,
};

use model::Model;
use record::{Observed, Seen};

/// Result type for exhaustive exploration helpers and tests.
pub type Checked<T = ()> = Result<T, String>;

/// Number of configured output slots in the exhaustive scope (`o0`, `o1`).
pub const OUTPUTS: usize = 2;
/// Number of distinct foreground applications in the scope (`a0`, `a1`).
pub const APPS: usize = 2;
/// Maximum BFS depth (reaches full graph closure at depth 7 and expands every
/// state by depth 8).
pub const STEPS: usize = 8;
/// Number of fixed actions applied at every expanded state.
pub const ACTION_COUNT: usize = 18;
/// Exact reachable state count (4 output sets × 3 policies × 2 capture × 3 fg ×
/// 2 shell × 2 check key).
pub const EXPECTED_STATES: usize = 288;
/// Exact transition count across the complete closure (`288 × 18`).
pub const EXPECTED_TRANSITIONS: usize = 5_184;
/// Maximum permitted frozen vector byte budget (2 MB).
pub const MAX_VECTOR_BYTES: usize = 2_000_000;

/// Limits configured for root `A`.
const LIMITS: Limits = Limits {
    outputs: OUTPUTS,
    max_short_code_len: 8,
};

/// Reserved rectangles for `o0` and `o1` (both valid, distinct geometries).
const OUTPUT_RECTS: [ReservedRect; OUTPUTS] = [
    ReservedRect::new(0, 0, 320, 24),
    ReservedRect::new(16, 8, 64, 16),
];

/// Fixed ordered actions explored at every state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PolicyUnknown,
    PolicyNormal,
    PolicyRestricted,
    PolicyInvalidShortCode,
    PolicyDisconnect,
    CaptureOn,
    CaptureOff,
    ForegroundNone,
    ForegroundApp(usize),
    ShellHealthy,
    ShellUnresponsive,
    CheckHold,
    CheckRelease,
    ConfigOutput(usize),
    ConfigEmptyRect,
    RemoveOutput0,
}

/// Returns the 18 actions in their canonical fixed order.
pub fn actions() -> Vec<Action> {
    vec![
        Action::PolicyUnknown,
        Action::PolicyNormal,
        Action::PolicyRestricted,
        Action::PolicyInvalidShortCode,
        Action::PolicyDisconnect,
        Action::CaptureOn,
        Action::CaptureOff,
        Action::ForegroundNone,
        Action::ForegroundApp(0),
        Action::ForegroundApp(1),
        Action::ShellHealthy,
        Action::ShellUnresponsive,
        Action::CheckHold,
        Action::CheckRelease,
        Action::ConfigOutput(0),
        Action::ConfigOutput(1),
        Action::ConfigEmptyRect,
        Action::RemoveOutput0,
    ]
}

/// Canonical TSV token for `action`.
pub fn action_token(action: Action) -> String {
    match action {
        Action::PolicyUnknown => "policy:unknown".to_string(),
        Action::PolicyNormal => "policy:normal".to_string(),
        Action::PolicyRestricted => "policy:restricted:7F3A:42".to_string(),
        Action::PolicyInvalidShortCode => "policy:invalid-code".to_string(),
        Action::PolicyDisconnect => "policy:disconnect".to_string(),
        Action::CaptureOn => "capture:on".to_string(),
        Action::CaptureOff => "capture:off".to_string(),
        Action::ForegroundNone => "fg:none".to_string(),
        Action::ForegroundApp(app) => format!("fg:a{app}"),
        Action::ShellHealthy => "shell:healthy".to_string(),
        Action::ShellUnresponsive => "shell:unresponsive".to_string(),
        Action::CheckHold => "check:hold".to_string(),
        Action::CheckRelease => "check:release".to_string(),
        Action::ConfigOutput(out) => format!("output:config:o{out}"),
        Action::ConfigEmptyRect => "output:empty:o0".to_string(),
        Action::RemoveOutput0 => "output:remove:o0".to_string(),
    }
}

fn input_for(action: Action) -> Input {
    match action {
        Action::PolicyUnknown => Input::PolicyUpdated(PolicyUpdate::Unknown),
        Action::PolicyNormal => Input::PolicyUpdated(PolicyUpdate::Normal),
        Action::PolicyRestricted => Input::PolicyUpdated(PolicyUpdate::Restricted {
            short_code: b"7F3A".to_vec(),
            elapsed_s: 42,
        }),
        Action::PolicyInvalidShortCode => Input::PolicyUpdated(PolicyUpdate::Restricted {
            short_code: b"7f3a".to_vec(),
            elapsed_s: 42,
        }),
        Action::PolicyDisconnect => Input::PolicyDisconnected,
        Action::CaptureOn => Input::CaptureActiveChanged(true),
        Action::CaptureOff => Input::CaptureActiveChanged(false),
        Action::ForegroundNone => Input::ForegroundAppChanged(None),
        Action::ForegroundApp(app) => Input::ForegroundAppChanged(Some(AppId::new(app as u64 + 1))),
        Action::ShellHealthy => Input::ShellHealthChanged(ShellHealth::Healthy),
        Action::ShellUnresponsive => Input::ShellHealthChanged(ShellHealth::Unresponsive),
        Action::CheckHold => Input::CheckKeyChanged(true),
        Action::CheckRelease => Input::CheckKeyChanged(false),
        Action::ConfigOutput(out) => Input::OutputReservedConfigured {
            output: OutputKey::new(out as u64),
            rect: OUTPUT_RECTS[out],
        },
        Action::ConfigEmptyRect => Input::OutputReservedConfigured {
            output: OutputKey::new(0),
            rect: ReservedRect::new(0, 0, 0, 24),
        },
        Action::RemoveOutput0 => Input::OutputRemoved {
            output: OutputKey::new(0),
        },
    }
}

fn root_core() -> Checked<Indicator> {
    Indicator::new(LIMITS).map_err(|err| format!("root A: {err:?}"))
}

struct Step<'a> {
    before: &'a Indicator,
    action: Action,
    outcome: &'a Outcome,
    after: &'a Indicator,
}

/// P1: Draw plan is a pure deterministic function of trusted state and reserved
/// rectangles; repeated evaluation is identical and outputs are strictly sorted.
fn p1_pure_determinism(step: &Step) -> Checked {
    let plan1 = step.after.draw_plan();
    let plan2 = step.after.draw_plan();
    if plan1 != plan2 {
        return Err("repeated draw_plan() returned different plans".to_string());
    }
    if let Outcome::Accepted(step_plan) = step.outcome
        && *step_plan != plan1
    {
        return Err("Accepted draw plan differs from draw_plan()".to_string());
    }
    if plan1.outputs.len() != step.after.output_count() {
        return Err("draw plan output count differs from output_count()".to_string());
    }
    if plan1
        .outputs
        .windows(2)
        .any(|pair| pair[0].output >= pair[1].output)
    {
        return Err("draw plan outputs are not in strictly ascending OutputKey order".to_string());
    }
    for out_plan in &plan1.outputs {
        if step.after.draw_plan_for(out_plan.output).as_ref() != Some(out_plan) {
            return Err("draw_plan_for() disagrees with draw_plan()".to_string());
        }
    }
    Ok(())
}

/// P2: Fail-closed `Unknown` policy (including after `PolicyDisconnected`)
/// always emits `StatusUnknown` and never emits `StatusNormal`,
/// `StatusRestricted`, or restricted-mode glyphs.
fn p2_fail_closed_unknown(step: &Step) -> Checked {
    if matches!(
        step.action,
        Action::PolicyDisconnect | Action::PolicyUnknown
    ) && step.after.trusted_state().policy != PolicyState::Unknown
    {
        return Err("PolicyDisconnected / Unknown did not enter PolicyState::Unknown".to_string());
    }
    if step.after.trusted_state().policy != PolicyState::Unknown {
        return Ok(());
    }
    let plan = step.after.draw_plan();
    for out_plan in &plan.outputs {
        let has_unknown = out_plan
            .commands
            .iter()
            .any(|c| c.asset == AssetKey::StatusUnknown);
        let has_forbidden = out_plan.commands.iter().any(|c| {
            matches!(
                c.asset,
                AssetKey::StatusNormal
                    | AssetKey::StatusRestricted
                    | AssetKey::ShortCodeGlyph(_)
                    | AssetKey::TimerGlyph(_)
            )
        });
        if !has_unknown || has_forbidden {
            return Err(
                "Unknown policy state emitted non-fail-closed status or glyphs".to_string(),
            );
        }
    }
    Ok(())
}

/// P3: Capture indicator matches `capture_active` if and only if active across
/// every configured output and policy state.
fn p3_capture_indicator_iff(step: &Step) -> Checked {
    let active = step.after.trusted_state().capture_active;
    let plan = step.after.draw_plan();
    for out_plan in &plan.outputs {
        let on_count = out_plan
            .commands
            .iter()
            .filter(|c| c.asset == AssetKey::CaptureActive)
            .count();
        let off_count = out_plan
            .commands
            .iter()
            .filter(|c| c.asset == AssetKey::CaptureInactive)
            .count();
        let expected = if active { (1, 0) } else { (0, 1) };
        if (on_count, off_count) != expected {
            return Err(format!(
                "capture indicator mismatch: active={active}, on={on_count}, off={off_count}"
            ));
        }
    }
    Ok(())
}

/// P4: Shell degradation controls appear if and only if shell is unresponsive,
/// and shell-health transitions do not alter unrelated trusted fields.
fn p4_shell_degradation_controls(step: &Step) -> Checked {
    if matches!(
        step.action,
        Action::ShellHealthy | Action::ShellUnresponsive
    ) {
        let b = step.before.trusted_state();
        let a = step.after.trusted_state();
        if (
            b.policy,
            b.capture_active,
            b.foreground_app,
            b.check_key_held,
        ) != (
            a.policy,
            a.capture_active,
            a.foreground_app,
            a.check_key_held,
        ) {
            return Err("ShellHealthChanged altered unrelated trusted-state fields".to_string());
        }
    }
    let unresponsive = step.after.trusted_state().shell_health == ShellHealth::Unresponsive;
    let plan = step.after.draw_plan();
    for out_plan in &plan.outputs {
        let stop = out_plan
            .commands
            .iter()
            .filter(|c| c.asset == AssetKey::DegradedStop)
            .count();
        let switch = out_plan
            .commands
            .iter()
            .filter(|c| c.asset == AssetKey::DegradedSwitch)
            .count();
        let expected = if unresponsive { (1, 1) } else { (0, 0) };
        if (stop, switch) != expected {
            return Err(format!(
                "degraded controls mismatch: unresponsive={unresponsive}, stop={stop}, switch={switch}"
            ));
        }
    }
    Ok(())
}

/// P5: Verification key reveals authentic foreground owner if and only if held.
fn p5_verification_key_reveal(step: &Step) -> Checked {
    let state = step.after.trusted_state();
    let plan = step.after.draw_plan();
    for out_plan in &plan.outputs {
        let owners: Vec<AssetKey> = out_plan
            .commands
            .iter()
            .map(|c| c.asset)
            .filter(|a| matches!(a, AssetKey::ForegroundOwner(_) | AssetKey::ForegroundNone))
            .collect();
        let expected = if state.check_key_held {
            match state.foreground_app {
                Some(app) => vec![AssetKey::ForegroundOwner(app)],
                None => vec![AssetKey::ForegroundNone],
            }
        } else {
            Vec::new()
        };
        if owners != expected {
            return Err(format!(
                "foreground verification overlay mismatch: got {owners:?}, expected {expected:?}"
            ));
        }
    }
    Ok(())
}

/// P6: Rejections leave state unchanged; every draw command rectangle is
/// non-empty, contained within the stored reserved area, fits `u32` edges, and
/// all foreground commands are pairwise spatially disjoint.
fn p6_bounds_disjointness_and_atomicity(step: &Step) -> Checked {
    if matches!(step.outcome, Outcome::Rejected(_)) && step.after != step.before {
        return Err("rejected input mutated Indicator state".to_string());
    }
    if step.after.output_count() > LIMITS.outputs {
        return Err("output count exceeded Limits::outputs".to_string());
    }
    let plan = step.after.draw_plan();
    for out_plan in &plan.outputs {
        if step.after.output_rect(out_plan.output) != Some(out_plan.reserved) {
            return Err(format!(
                "plan reserved {:?} disagrees with stored output_rect {:?}",
                out_plan.reserved,
                step.after.output_rect(out_plan.output)
            ));
        }
        let Some(first) = out_plan.commands.first() else {
            return Err("configured output produced empty command list".to_string());
        };
        if first.asset != AssetKey::BackgroundStrip || first.rect != out_plan.reserved {
            return Err("first command is not full-area BackgroundStrip".to_string());
        }
        let rx = u64::from(out_plan.reserved.x);
        let ry = u64::from(out_plan.reserved.y);
        let rr = rx + u64::from(out_plan.reserved.width);
        let rb = ry + u64::from(out_plan.reserved.height);
        for cmd in &out_plan.commands {
            let cx = u64::from(cmd.rect.x);
            let cy = u64::from(cmd.rect.y);
            let cr = cx + u64::from(cmd.rect.width);
            let cb = cy + u64::from(cmd.rect.height);
            let contained = cx >= rx && cy >= ry && cr <= rr && cb <= rb;
            if cmd.rect.is_empty()
                || !contained
                || !out_plan.reserved.contains_rect(cmd.rect)
                || !cmd.rect.fits_u32_edges()
            {
                return Err(format!(
                    "command {:?} violated reserved area {:?}",
                    cmd, out_plan.reserved
                ));
            }
        }
        let fg = &out_plan.commands[1..];
        for i in 0..fg.len() {
            for j in (i + 1)..fg.len() {
                let a = fg[i].rect;
                let b = fg[j].rect;
                let disjoint = a.right() <= b.x as u64
                    || b.right() <= a.x as u64
                    || a.bottom() <= b.y as u64
                    || b.bottom() <= a.y as u64;
                if !disjoint {
                    return Err(format!(
                        "foreground commands overlap: {:?} vs {:?}",
                        fg[i], fg[j]
                    ));
                }
            }
        }
    }
    Ok(())
}

const RULES: [fn(&Step) -> Checked; 6] = [
    p1_pure_determinism,
    p2_fail_closed_unknown,
    p3_capture_indicator_iff,
    p4_shell_degradation_controls,
    p5_verification_key_reveal,
    p6_bounds_disjointness_and_atomicity,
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
    states: Vec<Indicator>,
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
        format!("root A, {}: {problem}", tokens.join(" "))
    }
}

fn explore() -> Checked<Exploration> {
    let actions = actions();
    let first = root_core()?;
    let first_model = Model::root();
    if record::observed(&first)? != first_model.observed() {
        return Err("root A: core and model disagree".to_string());
    }
    let mut known = BTreeMap::from([(first.clone(), 0)]);
    let mut known_models = BTreeMap::from([(first_model.clone(), 0)]);
    let mut exploration = Exploration {
        states: vec![first],
        models: vec![first_model],
        reached_by: vec![None],
        transitions: Vec::new(),
    };
    let mut layer = vec![0];
    for _ in 0..STEPS {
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

const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/exhaustive.tsv");
const HEADER: &str = "id\troot\tfrom\tinput\toutputs\tto\tobserved";

fn vectors(exploration: &Exploration) -> Checked<String> {
    let actions = actions();
    let mut text = format!("{HEADER}\n");
    for (index, transition) in exploration.transitions.iter().enumerate() {
        let id = index + 1;
        writeln!(
            text,
            "{id}\tA\t{}\t{}\t{}\t{}\t{}",
            transition.from,
            action_token(actions[transition.action]),
            transition.seen.tokens(),
            transition.to,
            transition.observed.tokens()
        )
        .map_err(|err| err.to_string())?;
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
            "policy:unknown",
            "policy:normal",
            "policy:restricted:7F3A:42",
            "policy:invalid-code",
            "policy:disconnect",
            "capture:on",
            "capture:off",
            "fg:none",
            "fg:a0",
            "fg:a1",
            "shell:healthy",
            "shell:unresponsive",
            "check:hold",
            "check:release",
            "output:config:o0",
            "output:config:o1",
            "output:empty:o0",
            "output:remove:o0",
        ]
    );
}

#[test]
fn exhaustive_closure_satisfies_all_invariants_and_agrees_with_model() -> Checked {
    let exploration = explore()?;
    assert_eq!(exploration.states.len(), EXPECTED_STATES);
    assert_eq!(exploration.transitions.len(), EXPECTED_TRANSITIONS);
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
    assert_eq!(reached.len(), EXPECTED_STATES);
    for state in 0..exploration.states.len() {
        assert!(exploration.path(state).len() < STEPS, "state {state}");
    }
    Ok(())
}

#[test]
fn replaying_every_state_path_matches_exploration_deterministically() -> Checked {
    let actions = actions();
    let first = explore()?;
    let second = explore()?;
    assert_eq!(first.states, second.states);
    assert_eq!(first.transitions, second.transitions);

    for (state, expected_core) in first.states.iter().enumerate() {
        let mut core = root_core()?;
        let mut at = 0;
        for action_idx in first.path(state) {
            let outcome = core.step(input_for(actions[action_idx]));
            let seen = record::seen(&outcome)?;
            let transition = &first.transitions[at * ACTION_COUNT + action_idx];
            assert_eq!(seen, transition.seen, "state {state}");
            at = transition.to;
        }
        assert_eq!(at, state);
        assert_eq!(&core, expected_core, "state {state}");
    }
    Ok(())
}

#[test]
fn frozen_vectors_match_exploration_byte_for_byte_within_budget() -> Checked {
    let computed = vectors(&explore()?)?;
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
    assert_eq!(lines.count(), EXPECTED_TRANSITIONS);
    Ok(())
}

#[test]
#[ignore = "writes the frozen vectors; run after changing kosmo-indicator behavior or scope"]
fn write_vectors() -> Checked {
    let text = vectors(&explore()?)?;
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
