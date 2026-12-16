//! Bounded exhaustive exploration of the focus core against a reference
//! model.
//!
//! The scope: two client sessions, each with one application view (`v0` of
//! `s0` and `v1` of `s1`), one popup view (`p0` of `s0`, parent `v0`), two
//! ordinary keys, a reserved key table of the stop key and one system key,
//! and every sequence of up to six inputs drawn from thirty-six actions,
//! from each of two roots. The exploration goes breadth first: every state
//! reached in fewer than six steps takes each action once, and a successor
//! joins the next layer unless the core is equal to a state reached before.
//! So the transitions walked are exactly those of every sequence of up to
//! six actions; there are 2 × 36⁶ = 4,353,564,672 sequences of six
//! actions.
//!
//! At every step the test checks the rules of focus on the core's step,
//! each in a function of its own below, and compares the outcome and the
//! observable state with those of a reference model, which keeps a small
//! state of its own and is written from the rules, not from the core's
//! code. A violation fails with the path of actions that reaches it.
//!
//! The vectors: `tests/vectors/exhaustive.tsv` holds one row for each
//! transition, in the order in which the exploration walks them, with the
//! tokens of its action, of its outcome and of the observable state that it
//! reaches, so that the run can be replayed without this code, as
//! [`vectors`] describes. The ignored test `write_vectors` writes the file;
//! run from the repository root:
//!
//! ```sh
//! cargo test --locked --manifest-path display/Cargo.toml -p kosmo-focus --test exhaustive -- --ignored write_vectors
//! ```
//!
//! Every other run of the test computes the vectors again in memory and
//! compares them with the file byte for byte, and fails when the file is
//! missing.
//!
//! The test uses no threads and no clock, and the number of cases comes
//! from the named constants of the scope.

mod model;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use kosmo_focus::{
    Focus, Input, Limits, Outcome, Output, ReservedKey, ReservedKind, SessionKey, StopDecision,
    StopScope, ViewKey,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning, KeyState, ModSet,
    MonoTime, RecordBody,
};

use model::Model;
use record::{Act, Edge, Observed, Seen};

/// The result of a helper or a test.
pub type Checked<T = ()> = Result<T, String>;

/// The number of client sessions. Each has one application view (`v0` of
/// `s0` and `v1` of `s1`), and `s0` also has one popup view (`p0`, parent
/// `v0`).
pub const SESSIONS: usize = 2;
/// The index of the popup view `p0` (`ViewKey(2)`).
pub const POPUP_VIEW: usize = 2;
/// The index of `p0`'s parent view `v0` (`ViewKey(0)`).
pub const POPUP_PARENT: usize = 0;
/// The number of views in the scope: `v0`, `v1`, and `p0`.
pub const VIEWS: usize = 3;
/// The number of ordinary keys.
pub const KEYS: usize = 2;
/// The length of the longest input sequence.
pub const STEPS: usize = 6;
/// The number of actions: 4 focus decisions (`v0`, `v1`, `p0`, `none`),
/// 3 foreground decisions, 8 client focus requests, 4 privileged shell
/// transfers (`v0`/`v1` with `current`/`old`), 3 view destructions, 2
/// session closes, 8 delivered key events, and 4 reserved device records.
pub const ACTION_COUNT: usize = 36;

/// The ordinary keys `k0` and `k1`: A and B, in ascending order of usage.
pub const KEY_USAGES: [HidUsage; KEYS] = [HidUsage::new(0x07, 0x04), HidUsage::new(0x07, 0x05)];
/// The characters of the ordinary keys' delivered key events.
const KEY_CHARS: [char; KEYS] = ['a', 'b'];
/// The stop key `stop`: F12, the default stop key of a host.
pub const STOP: HidUsage = HidUsage::new(0x07, 0x45);
/// The system key `sys`, a reserved key other than the stop key: Home.
pub const SYSTEM: HidUsage = HidUsage::new(0x07, 0x4a);
/// The reserved key table.
const RESERVED: [ReservedKey; 2] = [
    ReservedKey {
        usage: STOP,
        kind: ReservedKind::Stop,
    },
    ReservedKey {
        usage: SYSTEM,
        kind: ReservedKind::System,
    },
];
/// The limits: as many sessions and views as the scope has, and as many
/// pressed keys as there are ordinary keys, so no action reaches a limit.
/// The tests of registration and key routing check the rejections at the
/// limits.
const LIMITS: Limits = Limits {
    sessions: SESSIONS,
    views: VIEWS,
    pressed_keys: KEYS,
};

/// A root of the exploration.
pub struct Root {
    /// The root's name in the vectors: `A` or `B`.
    pub name: &'static str,
    /// The epoch of the core.
    pub epoch: u64,
    /// The generation that the core starts at.
    pub generation: u64,
}

/// The two roots: a server's start at generation 0, and a core at
/// `u64::MAX - 2`, from which a decision may still change the holder once,
/// a second change by a decision is rejected, and the disappearance of the
/// holder takes the generation to `u64::MAX`, after which focus never
/// changes.
pub static ROOTS: [Root; 2] = [
    Root {
        name: "A",
        epoch: 1,
        generation: 0,
    },
    Root {
        name: "B",
        epoch: 2,
        generation: u64::MAX - 2,
    },
];

/// The number of states reached from the roots A and B, the roots
/// included: 575 of 766 states from A and 192 of 195 states from B are
/// reached in fewer than six steps.
const STATES: [usize; 2] = [766, 195];
/// The number of states reached from both roots.
const ALL_STATES: usize = 961;
/// The number of transitions walked from the roots A and B: 36 for each
/// state reached in fewer than six steps.
const TRANSITIONS: [usize; 2] = [20_700, 6_912];
/// The number of transitions walked from both roots.
const ALL_TRANSITIONS: usize = 27_612;
/// Maximum permitted size of the frozen vector file in bytes (2 MB).
const MAX_VECTOR_BYTES: usize = 2_000_000;
/// The number of sequences of six actions from the two roots, whose
/// transitions the exploration walks: 2 × 36⁶.
const EQUIVALENT_SEQUENCES: u64 = 4_353_564_672;

/// The generation that a request carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carried {
    /// The current generation.
    Current,
    /// An old generation: 1 when the current one is 0, and otherwise the
    /// current one less 1.
    Old,
}

/// A reserved key of the scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserved {
    Stop,
    System,
}

/// One of the actions. Views and sessions are named by their index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The window policy's decision to give focus to a view, or to none.
    Focus(Option<usize>),
    /// The window policy's decision on the foreground session.
    Foreground(Option<usize>),
    /// A session's request to move focus to a view, carrying a generation.
    Request {
        session: usize,
        view: usize,
        generation: Carried,
    },
    /// A privileged shell transfer to a view, carrying a generation.
    ShellTransfer { view: usize, generation: Carried },
    /// A view goes.
    Destroy(usize),
    /// A session closes.
    Close(usize),
    /// A delivered key event of an ordinary key.
    Key { key: usize, act: Act },
    /// A device record of a reserved key.
    Record { key: Reserved, edge: Edge },
}

/// The value of the generation `carried` when the current one is
/// `current`.
pub fn carried(carried: Carried, current: u64) -> u64 {
    match carried {
        Carried::Current => current,
        Carried::Old if current == 0 => 1,
        Carried::Old => current - 1,
    }
}

/// The actions in their fixed order: the focus decisions for each view and
/// for none; the foreground decisions for each session and for none; the
/// requests of each session for each application view with the current and
/// an old generation; the privileged shell focus transfers for each
/// application view with the current and an old generation; the destruction
/// of each view; the close of each session; the delivered press, release,
/// repeat and long press of each ordinary key; the press and release
/// records of the stop key; and those of the system key.
pub fn actions() -> Vec<Action> {
    let mut actions = Vec::new();
    actions.extend((0..VIEWS).map(|view| Action::Focus(Some(view))));
    actions.push(Action::Focus(None));
    actions.extend((0..SESSIONS).map(|session| Action::Foreground(Some(session))));
    actions.push(Action::Foreground(None));
    for session in 0..SESSIONS {
        for view in 0..SESSIONS {
            for generation in [Carried::Current, Carried::Old] {
                actions.push(Action::Request {
                    session,
                    view,
                    generation,
                });
            }
        }
    }
    for view in 0..SESSIONS {
        for generation in [Carried::Current, Carried::Old] {
            actions.push(Action::ShellTransfer { view, generation });
        }
    }
    actions.extend((0..VIEWS).map(Action::Destroy));
    actions.extend((0..SESSIONS).map(Action::Close));
    for key in 0..KEYS {
        for act in [Act::Press, Act::Release, Act::Repeat, Act::LongPress] {
            actions.push(Action::Key { key, act });
        }
    }
    for key in [Reserved::Stop, Reserved::System] {
        for edge in [Edge::Press, Edge::Release] {
            actions.push(Action::Record { key, edge });
        }
    }
    actions
}

/// The token of an action:
///
/// - `focus:<view>` and `focus:none`
/// - `foreground:<session>` and `foreground:none`
/// - `request:<session>:<view>:current` and `request:<session>:<view>:old`
/// - `shell:<view>:current` and `shell:<view>:old`
/// - `destroy:<view>`
/// - `close:<session>`
/// - `key:<key>:<action>`, the action being `press`, `release`, `repeat` or
///   `long-press`
/// - `record:<key>:<edge>`, the key being `stop` or `sys` and the edge
///   `press` or `release`
pub fn action_token(action: Action) -> String {
    match action {
        Action::Focus(view) => {
            format!(
                "focus:{}",
                view.map_or("none".to_string(), record::view_token)
            )
        }
        Action::Foreground(session) => format!(
            "foreground:{}",
            session.map_or("none".to_string(), |index| format!("s{index}"))
        ),
        Action::Request {
            session,
            view,
            generation,
        } => {
            let generation = match generation {
                Carried::Current => "current",
                Carried::Old => "old",
            };
            format!(
                "request:s{session}:{}:{generation}",
                record::view_token(view)
            )
        }
        Action::ShellTransfer { view, generation } => {
            let generation = match generation {
                Carried::Current => "current",
                Carried::Old => "old",
            };
            format!("shell:{}:{generation}", record::view_token(view))
        }
        Action::Destroy(view) => format!("destroy:{}", record::view_token(view)),
        Action::Close(session) => format!("close:s{session}"),
        Action::Key { key, act } => format!("key:k{key}:{}", record::act_token(act)),
        Action::Record { key, edge } => {
            let key = match key {
                Reserved::Stop => "stop",
                Reserved::System => "sys",
            };
            format!("record:{key}:{}", record::edge_token(edge))
        }
    }
}

fn view_key(view: usize) -> ViewKey {
    ViewKey::new(view as u64)
}

fn session_key(session: usize) -> SessionKey {
    SessionKey::new(session as u64)
}

/// The delivered key event of the ordinary key `key` with `act`: its usage,
/// its character, no modifiers, the time 0, not synthetic.
fn key_event(key: usize, act: Act) -> KeyEvent {
    KeyEvent {
        usage: KEY_USAGES[key],
        meaning: KeyMeaning::Char(KEY_CHARS[key]),
        mods: ModSet::EMPTY,
        action: match act {
            Act::Press => KeyAction::Press,
            Act::Release => KeyAction::Release,
            Act::Repeat => KeyAction::Repeat,
            Act::LongPress => KeyAction::LongPress,
        },
        time: MonoTime::ZERO,
        synthetic: false,
    }
}

/// The input of `action` for `core`; a request's generation is taken from
/// the core's current one.
fn input(action: Action, core: &Focus) -> Input {
    match action {
        Action::Focus(view) => Input::FocusDecision {
            view: view.map(view_key),
        },
        Action::Foreground(session) => Input::ForegroundDecision {
            session: session.map(session_key),
        },
        Action::Request {
            session,
            view,
            generation,
        } => Input::FocusRequest {
            session: session_key(session),
            view: view_key(view),
            generation: FocusGen::new(carried(generation, core.generation().get())),
        },
        Action::ShellTransfer { view, generation } => Input::ShellFocusTransfer {
            view: view_key(view),
            generation: FocusGen::new(carried(generation, core.generation().get())),
        },
        Action::Destroy(view) => Input::DestroyView {
            view: view_key(view),
        },
        Action::Close(session) => Input::CloseSession {
            session: session_key(session),
        },
        Action::Key { key, act } => Input::Key(key_event(key, act)),
        Action::Record { key, edge } => Input::Record(InputRecord {
            time: MonoTime::ZERO,
            body: RecordBody::Key {
                usage: match key {
                    Reserved::Stop => STOP,
                    Reserved::System => SYSTEM,
                },
                state: match edge {
                    Edge::Press => KeyState::Press,
                    Edge::Release => KeyState::Release,
                },
            },
        }),
    }
}

/// The core at `root`, reached through the public interface: built with the
/// root's epoch and generation, the reserved key table and the limits, and
/// then given the registrations of the sessions `s0` and `s1`, of the view
/// `v0` of `s0` and of the view `v1` of `s1`, which it accepts without
/// outputs. No view holds focus, there is no foreground session and no key
/// is pressed.
fn root_core(root: &Root) -> Checked<Focus> {
    let mut core = Focus::new(
        Epoch::new(root.epoch),
        FocusGen::new(root.generation),
        &RESERVED,
        LIMITS,
    )
    .map_err(|error| format!("root {}: {error:?}", root.name))?;
    let registrations = (0..SESSIONS)
        .map(|session| Input::RegisterSession {
            session: session_key(session),
        })
        .chain((0..SESSIONS).map(|view| Input::RegisterView {
            view: view_key(view),
            session: session_key(view),
        }))
        .chain([Input::RegisterPopupView {
            view: view_key(POPUP_VIEW),
            session: session_key(POPUP_PARENT),
            parent: view_key(POPUP_PARENT),
        }]);
    for input in registrations {
        let outcome = core.step(input);
        if outcome != Outcome::Accepted(Vec::new()) {
            return Err(format!("root {}: {input:?} gave {outcome:?}", root.name));
        }
    }
    Ok(core)
}

/// One step of the core, on which the rules are checked.
struct Step<'a> {
    root: &'a Root,
    before: &'a Focus,
    action: Action,
    input: Input,
    outcome: &'a Outcome,
    after: &'a Focus,
}

impl Step<'_> {
    /// The outputs of an accepted input, and none otherwise.
    fn outputs(&self) -> &[Output] {
        match self.outcome {
            Outcome::Accepted(outputs) => outputs,
            Outcome::Dropped(_) | Outcome::Rejected(_) => &[],
        }
    }

    fn accepted(&self) -> bool {
        matches!(self.outcome, Outcome::Accepted(_))
    }

    /// Whether the holder changed.
    fn changed(&self) -> bool {
        self.after.holder() != self.before.holder()
    }
}

/// Whether `output` goes to a view.
fn is_for_a_view(output: &Output) -> bool {
    matches!(
        output,
        Output::SyntheticRelease { .. }
            | Output::Leave { .. }
            | Output::Enter { .. }
            | Output::Key { .. }
    )
}

/// A rejected input or a dropped key event leaves the core as it was, and a
/// step gives at most two outputs more than the limit of pressed keys.
fn rejections_change_nothing(step: &Step) -> Checked {
    if !step.accepted() && step.after != step.before {
        return Err("a rejected input or dropped key event changed the core".to_string());
    }
    if step.outputs().len() > LIMITS.pressed_keys + 2 {
        return Err("a step gave more outputs than its bound".to_string());
    }
    Ok(())
}

/// The holder changes only for an accepted decision of the window policy,
/// an accepted request, an accepted privileged shell transfer, and the
/// disappearance of the holder; when focused `p0` is destroyed while `v0`
/// survives and the new generation is below `u64::MAX`, focus returns to
/// `v0`; otherwise disappearance leaves no holder.
fn focus_changes_only_for_its_causes(step: &Step) -> Checked {
    let holder = step.before.holder();
    let disappears = match step.action {
        Action::Destroy(view) => {
            holder == Some(view_key(view))
                || (holder == Some(view_key(POPUP_VIEW)) && view == POPUP_PARENT)
        }
        Action::Close(session) => step.before.holder_session() == Some(session_key(session)),
        _ => false,
    };
    if disappears && step.accepted() {
        let expected_holder = if matches!(step.action, Action::Destroy(view) if view == POPUP_VIEW)
            && holder == Some(view_key(POPUP_VIEW))
            && step.before.view_session(view_key(POPUP_PARENT)).is_some()
            && step.after.generation().get() < u64::MAX
        {
            Some(view_key(POPUP_PARENT))
        } else {
            None
        };
        if step.after.holder() != expected_holder {
            return Err(format!(
                "the holder disappeared and focus moved to {:?} instead of {expected_holder:?}",
                step.after.holder()
            ));
        }
    }
    if !step.changed() {
        return Ok(());
    }
    let cause = matches!(
        step.action,
        Action::Focus(_) | Action::Request { .. } | Action::ShellTransfer { .. }
    ) || disappears;
    if !step.accepted() || !cause {
        return Err(format!(
            "the holder changed from {holder:?} to {:?}",
            step.after.holder()
        ));
    }
    Ok(())
}

/// When the holder changes the generation grows by exactly 1, and
/// otherwise it stays; only the disappearance of the holder uses
/// `u64::MAX`, after which the holder is none and never changes again.
fn each_change_adds_one_to_the_generation(step: &Step) -> Checked {
    let before = step.before.generation().get();
    let after = step.after.generation().get();
    let grown = before.checked_add(1) == Some(after);
    if step.changed() != grown || (!grown && after != before) {
        return Err(format!(
            "the generation went from {before} to {after} with the holder from {:?} to {:?}",
            step.before.holder(),
            step.after.holder()
        ));
    }
    if after == u64::MAX {
        if step.after.holder().is_some() {
            return Err("a view holds focus at the generation u64::MAX".to_string());
        }
        if before != u64::MAX && !matches!(step.action, Action::Destroy(_) | Action::Close(_)) {
            return Err("a change other than a disappearance used u64::MAX".to_string());
        }
    }
    if before == u64::MAX && step.changed() {
        return Err("the holder changed after the generation u64::MAX".to_string());
    }
    Ok(())
}

/// On a change, each key that the leaving holder has pressed gets exactly
/// one synthetic release with the old stamp, in ascending order of usage,
/// then the leaving holder gets `Leave` with the old stamp, and then the
/// new holder gets `Enter` with the new stamp; no key is then pressed.
/// There is no release and no `Leave` when no view held focus, and no
/// `Enter` when no view holds it.
fn a_change_releases_the_keys_of_the_leaving_view(step: &Step) -> Checked {
    let change_outputs = step
        .outputs()
        .iter()
        .filter(|output| !matches!(output, Output::Key { .. }) && is_for_a_view(output))
        .count();
    if !step.changed() {
        if change_outputs > 0 {
            return Err("outputs of a change without a change".to_string());
        }
        return Ok(());
    }
    let pressed: Vec<HidUsage> = step.before.pressed_keys().collect();
    if pressed.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("the pressed keys are not in ascending order of usage".to_string());
    }
    let old = step.before.stamp();
    let mut expected = Vec::new();
    if let Some(from) = step.before.holder() {
        expected.extend(pressed.iter().map(|usage| Output::SyntheticRelease {
            view: from,
            stamp: old,
            usage: *usage,
        }));
        expected.push(Output::Leave {
            view: from,
            stamp: old,
        });
    }
    if let Some(to) = step.after.holder() {
        expected.push(Output::Enter {
            view: to,
            stamp: step.after.stamp(),
        });
    }
    if step.outputs() != expected.as_slice() {
        return Err(format!("the change gave {:?}", step.outputs()));
    }
    if step.after.pressed_keys().next().is_some() {
        return Err("keys stayed pressed after a change".to_string());
    }
    Ok(())
}

/// A key event for a view goes only to the holder at the time, with the
/// current epoch and generation; after a change no event carries an old
/// stamp; and the release, repeat or long press of a key that the old
/// holder did not release does not reach the new holder.
///
/// Only the releases and the `Leave` of a change carry the stamp from
/// before it, and only for the view that focus leaves; the generation never
/// decreases, so no later event carries an older stamp.
fn key_events_reach_only_the_holder(step: &Step) -> Checked {
    let epoch = Epoch::new(step.root.epoch);
    for output in step.outputs() {
        match output {
            Output::Key { view, stamp, event } => {
                if step.before.holder() != Some(*view) || step.after.holder() != Some(*view) {
                    return Err("a key event for a view that does not hold focus".to_string());
                }
                if *stamp != step.after.stamp() || stamp.epoch != epoch {
                    return Err("a key event without the current stamp".to_string());
                }
                if Input::Key(*event) != step.input {
                    return Err("the delivered key event is not the input's".to_string());
                }
                if event.action != KeyAction::Press && !step.before.is_pressed(event.usage) {
                    return Err("a key event of a key that the holder has not pressed".to_string());
                }
            }
            Output::Enter { stamp, .. } => {
                if *stamp != step.after.stamp() || stamp.epoch != epoch {
                    return Err("an Enter without the current stamp".to_string());
                }
            }
            Output::SyntheticRelease { view, stamp, .. } | Output::Leave { view, stamp } => {
                if step.before.holder() != Some(*view) || *stamp != step.before.stamp() {
                    return Err("a release or Leave not for the leaving holder".to_string());
                }
                if stamp.epoch != epoch {
                    return Err("a release or Leave of another epoch".to_string());
                }
            }
            Output::Stop(_)
            | Output::NoForeground
            | Output::GlobalKey { .. }
            | Output::NotReserved => {}
        }
    }
    Ok(())
}

/// Each input gives at most one key event for a view.
fn at_most_one_key_event(step: &Step) -> Checked {
    let keys = step
        .outputs()
        .iter()
        .filter(|output| matches!(output, Output::Key { .. }))
        .count();
    if keys > 1 {
        return Err(format!("one input gave {keys} key events"));
    }
    Ok(())
}

/// No key stays stuck: each press that a view receives at a generation has
/// exactly one release, delivered or synthetic, or is still among the
/// pressed keys.
///
/// The step keeps the pressed keys equal to the presses that the holder
/// has received at the current generation without a release: a delivered
/// press adds its key, which was not pressed; a delivered release removes
/// its key, which was pressed; a change releases each pressed key once, as
/// the rule of changes checks, and leaves none pressed; every other step
/// leaves the pressed keys as they are. The roots have no key pressed, so
/// by induction this holds on every path of the exploration, and with it
/// the rule. In every reached state, no key is pressed when no view holds
/// focus, and only ordinary keys are pressed.
fn no_key_stays_stuck(step: &Step) -> Checked {
    let before: BTreeSet<HidUsage> = step.before.pressed_keys().collect();
    let after: BTreeSet<HidUsage> = step.after.pressed_keys().collect();
    let mut expected = if step.changed() {
        BTreeSet::new()
    } else {
        before.clone()
    };
    for output in step.outputs() {
        if let Output::Key { event, .. } = output {
            let kept = match event.action {
                KeyAction::Press => expected.insert(event.usage),
                KeyAction::Release => expected.remove(&event.usage),
                _ => expected.contains(&event.usage),
            };
            if !kept {
                return Err(format!(
                    "the key event {event:?} does not match the pressed keys"
                ));
            }
        }
    }
    if after != expected {
        return Err(format!(
            "the pressed keys went from {before:?} to {after:?}"
        ));
    }
    if step.after.holder().is_none() && !after.is_empty() {
        return Err("keys are pressed while no view holds focus".to_string());
    }
    if after.iter().any(|usage| !KEY_USAGES.contains(usage)) {
        return Err("a key other than an ordinary key is pressed".to_string());
    }
    Ok(())
}

/// Records of reserved keys, and delivered key events of reserved usages,
/// give no event for a view; the press record of the stop key gives exactly
/// one stop decision when there is a foreground session, and exactly one
/// no-foreground output when there is none. No action delivers a key event
/// of a reserved usage: the tests of the stop key check that the core
/// drops one. Records change nothing, and only records give stop
/// decisions and global key reports.
fn reserved_keys_never_reach_a_view(step: &Step) -> Checked {
    let Action::Record { key, edge } = step.action else {
        if step.outputs().iter().any(|output| !is_for_a_view(output)) {
            return Err("an input other than a record gave a record's output".to_string());
        }
        return Ok(());
    };
    if step.after != step.before {
        return Err("a record changed the core".to_string());
    }
    let expected = match (key, edge) {
        (Reserved::Stop, Edge::Press) => vec![match step.before.foreground() {
            Some(session) => Output::Stop(StopDecision {
                session,
                scope: StopScope::FocusedJobs,
            }),
            None => Output::NoForeground,
        }],
        (Reserved::Stop, Edge::Release) => Vec::new(),
        (Reserved::System, Edge::Press) => vec![Output::GlobalKey {
            usage: SYSTEM,
            state: KeyState::Press,
        }],
        (Reserved::System, Edge::Release) => vec![Output::GlobalKey {
            usage: SYSTEM,
            state: KeyState::Release,
        }],
    };
    if *step.outcome != Outcome::Accepted(expected) {
        return Err(format!("the record gave {:?}", step.outcome));
    }
    Ok(())
}

/// The rules of focus that every step of the core keeps.
const RULES: [fn(&Step) -> Checked; 8] = [
    rejections_change_nothing,
    focus_changes_only_for_its_causes,
    each_change_adds_one_to_the_generation,
    a_change_releases_the_keys_of_the_leaving_view,
    key_events_reach_only_the_holder,
    at_most_one_key_event,
    no_key_stays_stuck,
    reserved_keys_never_reach_a_view,
];

/// Checks the rules on `step` and compares it with the model's step from
/// `model` with the same action: the core and the model give equal
/// outcomes, outputs included, and equal observable states. Gives what the
/// core's step shows.
fn check_step(step: &Step, model: &mut Model) -> Checked<(Seen, Observed)> {
    for rule in RULES {
        rule(step)?;
    }
    let seen = record::seen(step.outcome)?;
    let observed = record::observed(step.after)?;
    let expected = model.step(step.action)?;
    if seen != expected {
        return Err(format!(
            "the core gave {} and the model {}",
            seen.tokens(),
            expected.tokens()
        ));
    }
    if observed != model.observed() {
        return Err(format!(
            "the core is at {} and the model at {}",
            observed.tokens(),
            model.observed().tokens()
        ));
    }
    Ok((seen, observed))
}

/// One transition of the exploration.
#[derive(Debug, PartialEq, Eq)]
pub struct Transition {
    /// The number of the state that it starts from.
    pub from: usize,
    /// The index of the action.
    pub action: usize,
    /// What the step showed.
    pub seen: Seen,
    /// The number of the successor.
    pub to: usize,
    /// The observable state of the successor.
    pub observed: Observed,
}

/// The exploration from one root.
pub struct Exploration {
    /// The root.
    pub root: &'static Root,
    /// The reached states, numbered in the order in which they were
    /// reached, the root as 0.
    pub states: Vec<Focus>,
    /// The model at each reached state.
    models: Vec<Model>,
    /// For each state but the root, the state and action of the transition
    /// that reached it first.
    reached_by: Vec<Option<(usize, usize)>>,
    /// The transitions in the order in which they were walked: by the
    /// number of the state they start from, and then in the order of the
    /// actions.
    pub transitions: Vec<Transition>,
}

impl Exploration {
    /// The actions that reach the state `state` first, from the root.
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

    /// The failure `problem` of the action of index `action` from the state
    /// `from`, with the path of actions that reaches it.
    fn failure(&self, from: usize, action: usize, problem: &str) -> String {
        let actions = actions();
        let tokens: Vec<String> = self
            .path(from)
            .into_iter()
            .chain([action])
            .map(|index| action_token(actions[index]))
            .collect();
        format!("root {}, {}: {problem}", self.root.name, tokens.join(" "))
    }
}

/// Explores the states of the core from `root` to the depth of the scope,
/// checking every step.
pub fn explore(root: &'static Root) -> Checked<Exploration> {
    let actions = actions();
    let first = root_core(root)?;
    let first_model = Model::root(root);
    if record::observed(&first)? != first_model.observed() {
        return Err(format!("root {}: the core and the model differ", root.name));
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
            for (number, action) in actions.iter().enumerate() {
                let before = exploration.states[from].clone();
                let mut after = before.clone();
                let input = input(*action, &after);
                let outcome = after.step(input);
                let mut model = exploration.models[from].clone();
                let step = Step {
                    root,
                    before: &before,
                    action: *action,
                    input,
                    outcome: &outcome,
                    after: &after,
                };
                let (seen, observed) = check_step(&step, &mut model)
                    .map_err(|problem| exploration.failure(from, number, &problem))?;
                let to = match known.get(&after) {
                    Some(to) => {
                        if exploration.models[*to] != model {
                            let problem = "the core is at a state reached before, the model not";
                            return Err(exploration.failure(from, number, problem));
                        }
                        *to
                    }
                    None => {
                        let to = exploration.states.len();
                        if known_models.insert(model.clone(), to).is_some() {
                            let problem = "the core is at a new state, the model not";
                            return Err(exploration.failure(from, number, problem));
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

/// The explorations from both roots.
fn explore_all() -> Checked<Vec<Exploration>> {
    ROOTS.iter().map(explore).collect()
}

/// The directory of the vectors.
const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
/// The file of the vectors.
const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/exhaustive.tsv");
/// The header line of the vectors.
const HEADER: &str = "id\troot\tfrom\tinput\toutputs\tto\tobserved";

/// The vectors of `explorations`: UTF-8 text with LF line ends and no
/// comments, the header line and then one line for each transition, those
/// of each root in the order in which the exploration walks them and the
/// roots in their order. A line has seven columns separated by tabs:
///
/// - `id`: the line's number among the transitions, from 1;
/// - `root`: the root's name, `A` or `B`;
/// - `from`: the number of the state that the transition starts from,
///   within its root, the root being 0;
/// - `input`: the token of the action, as [`action_token`] writes it;
/// - `outputs`: the tokens of the outcome, as `Seen::tokens` writes them;
/// - `to`: the number of the state that the transition reaches;
/// - `observed`: the observable state that it reaches, read through the
///   core's queries, as `Observed::tokens` writes it.
///
/// States are numbered within each root in the order in which they are
/// first reached, so the first line of a root whose `to` is a state is the
/// line that reaches it first, and following `from` back through such lines
/// gives the path of actions that reaches the state from the root.
fn vectors(explorations: &[Exploration]) -> Checked<String> {
    let actions = actions();
    let mut text = format!("{HEADER}\n");
    let mut id = 0;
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

/// Compares the file `file` with the vectors `computed` byte for byte. A
/// difference fails with the first line that differs, its number from 1
/// and the line in both.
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
fn the_actions_are_the_thirty_six_of_the_scope_in_their_fixed_order() {
    let tokens: Vec<String> = actions().into_iter().map(action_token).collect();
    assert_eq!(
        2 * SESSIONS * SESSIONS + 4 * SESSIONS + 2 * VIEWS + 4 * KEYS + 6,
        ACTION_COUNT
    );
    assert_eq!(
        tokens,
        [
            "focus:v0",
            "focus:v1",
            "focus:p0",
            "focus:none",
            "foreground:s0",
            "foreground:s1",
            "foreground:none",
            "request:s0:v0:current",
            "request:s0:v0:old",
            "request:s0:v1:current",
            "request:s0:v1:old",
            "request:s1:v0:current",
            "request:s1:v0:old",
            "request:s1:v1:current",
            "request:s1:v1:old",
            "shell:v0:current",
            "shell:v0:old",
            "shell:v1:current",
            "shell:v1:old",
            "destroy:v0",
            "destroy:v1",
            "destroy:p0",
            "close:s0",
            "close:s1",
            "key:k0:press",
            "key:k0:release",
            "key:k0:repeat",
            "key:k0:long-press",
            "key:k1:press",
            "key:k1:release",
            "key:k1:repeat",
            "key:k1:long-press",
            "record:stop:press",
            "record:stop:release",
            "record:sys:press",
            "record:sys:release",
        ]
    );
    assert_eq!(tokens.len(), ACTION_COUNT);
}

#[test]
fn the_scope_has_two_roots_with_their_epochs_and_generations() -> Checked {
    // The ordinary keys ascend and are not reserved, as the model assumes.
    assert!(KEY_USAGES.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(
        KEY_USAGES
            .iter()
            .all(|usage| RESERVED.iter().all(|key| key.usage != *usage))
    );
    for root in &ROOTS {
        let core = root_core(root)?;
        assert_eq!(core.epoch(), Epoch::new(root.epoch));
        assert_eq!(core.generation(), FocusGen::new(root.generation));
        assert_eq!(core.holder(), None);
        assert_eq!(core.foreground(), None);
        assert_eq!(core.pressed_keys().count(), 0);
        let views: Vec<(ViewKey, SessionKey)> = core.views().collect();
        assert_eq!(
            views,
            [
                (view_key(0), session_key(0)),
                (view_key(1), session_key(1)),
                (view_key(POPUP_VIEW), session_key(POPUP_PARENT)),
            ]
        );
        assert_eq!(core.view_parent(view_key(0)), None);
        assert_eq!(core.view_parent(view_key(1)), None);
        assert_eq!(
            core.view_parent(view_key(POPUP_VIEW)),
            Some(view_key(POPUP_PARENT))
        );
        assert_eq!(
            core.sessions().collect::<Vec<_>>(),
            [session_key(0), session_key(1)]
        );
    }
    Ok(())
}

#[test]
fn every_step_within_six_actions_keeps_the_rules_and_agrees_with_the_model() -> Checked {
    let explorations = explore_all()?;
    let states: Vec<usize> = explorations.iter().map(|e| e.states.len()).collect();
    let transitions: Vec<usize> = explorations.iter().map(|e| e.transitions.len()).collect();
    assert_eq!(states, STATES, "states from each root");
    assert_eq!(transitions, TRANSITIONS, "transitions from each root");
    assert_eq!(states.iter().sum::<usize>(), ALL_STATES);
    assert_eq!(transitions.iter().sum::<usize>(), ALL_TRANSITIONS);
    for exploration in &explorations {
        // Every state reached in fewer than six steps takes every action:
        // those are the states numbered before the first one reached in
        // six steps.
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
fn replaying_the_path_of_each_state_gives_the_same_outcomes_and_state() -> Checked {
    let actions = actions();
    for exploration in explore_all()? {
        for (state, reached) in exploration.states.iter().enumerate() {
            let mut core = root_core(exploration.root)?;
            let mut at = 0;
            for action in exploration.path(state) {
                let input = input(actions[action], &core);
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
fn the_exploration_is_the_same_twice() -> Checked {
    for root in &ROOTS {
        let (first, second) = (explore(root)?, explore(root)?);
        assert_eq!(first.states, second.states);
        assert_eq!(first.transitions, second.transitions);
    }
    Ok(())
}

#[test]
fn the_first_line_that_reaches_a_state_is_the_end_of_its_path() -> Checked {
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
fn the_vectors_are_those_of_the_exploration_byte_for_byte() -> Checked {
    let computed = vectors(&explore_all()?)?;
    let file = fs::read(VECTORS).map_err(|error| {
        format!("{VECTORS}: {error}; the ignored test write_vectors writes the file")
    })?;
    compare(&file, &computed)?;
    assert!(
        file.len() <= MAX_VECTOR_BYTES,
        "{VECTORS}: {} bytes exceeds {MAX_VECTOR_BYTES}",
        file.len()
    );
    // The file has the header and one line for each transition of each
    // root.
    let text = String::from_utf8(file).map_err(|error| error.to_string())?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));
    let roots: Vec<&str> = lines
        .map(|line| line.split('\t').nth(1).unwrap_or_default())
        .collect();
    assert_eq!(roots.len(), ALL_TRANSITIONS);
    for (root, transitions) in ROOTS.iter().zip(TRANSITIONS) {
        let lines = roots.iter().filter(|name| **name == root.name).count();
        assert_eq!(lines, transitions, "root {}", root.name);
    }
    Ok(())
}

#[test]
#[ignore = "writes the vectors; run it after a change of the focus core's behaviour or of the scope"]
fn write_vectors() -> Checked {
    let text = vectors(&explore_all()?)?;
    fs::create_dir_all(VECTOR_DIR).map_err(|error| format!("{VECTOR_DIR}: {error}"))?;
    fs::write(VECTORS, text).map_err(|error| format!("{VECTORS}: {error}"))
}
