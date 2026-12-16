//! Helpers shared by the integration tests: cores with two sessions and
//! their views, inputs written briefly, and readings of the state.

#![allow(dead_code, reason = "each test file uses some of the helpers")]

use kosmo_focus::{
    Focus, Input, Limits, Outcome, Output, ReservedKey, ReservedKind, SessionKey, Stamp,
    StopDecision, StopScope, ViewKey,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning, KeyState, ModSet,
    MonoTime, RecordBody,
};

/// The result of a helper or a test.
pub type Checked<T = ()> = Result<T, String>;

/// The epoch of the cores of these helpers.
pub const EPOCH: Epoch = Epoch::new(1);
/// The stop key: F12, the default stop key of a host.
pub const STOP: HidUsage = HidUsage::new(0x07, 0x45);
/// A system key other than the stop key: Home.
pub const SYSTEM: HidUsage = HidUsage::new(0x07, 0x4a);
/// An ordinary key: A.
pub const K0: HidUsage = HidUsage::new(0x07, 0x04);
/// An ordinary key: B.
pub const K1: HidUsage = HidUsage::new(0x07, 0x05);
/// An ordinary key: C.
pub const K2: HidUsage = HidUsage::new(0x07, 0x06);
/// An ordinary key on another usage page, above every key of page 0x07.
pub const K3: HidUsage = HidUsage::new(0x0c, 0x01);
/// The reserved key table of these helpers, in ascending order of usage:
/// the stop key and one system key.
pub const RESERVED: [ReservedKey; 2] = [
    ReservedKey {
        usage: STOP,
        kind: ReservedKind::Stop,
    },
    ReservedKey {
        usage: SYSTEM,
        kind: ReservedKind::System,
    },
];
/// The limits of these helpers: 4 sessions, 8 views and 4 pressed keys.
pub const LIMITS: Limits = Limits {
    sessions: 4,
    views: 8,
    pressed_keys: 4,
};
/// Six seconds in nanoseconds, ten times the long-press threshold of a
/// host: far beyond any long press.
pub const LONG: u64 = 6_000_000_000;

/// A core of [`EPOCH`] at the generation `generation`, with [`RESERVED`]
/// and [`LIMITS`].
pub fn core_at(generation: u64) -> Checked<Focus> {
    build(EPOCH, generation, &RESERVED, LIMITS)
}

/// A core of [`EPOCH`] at generation 0, with [`RESERVED`] and [`LIMITS`].
pub fn core() -> Checked<Focus> {
    core_at(0)
}

/// A core of `epoch` at `generation` with `reserved` and `limits`.
pub fn build(
    epoch: Epoch,
    generation: u64,
    reserved: &[ReservedKey],
    limits: Limits,
) -> Checked<Focus> {
    Focus::new(epoch, FocusGen::new(generation), reserved, limits)
        .map_err(|error| format!("{error:?}"))
}

/// [`two_sessions_at`] generation 0.
pub fn two_sessions() -> Checked<Focus> {
    two_sessions_at(0)
}

/// A core at `generation` with the sessions 1 and 2 and their views 1 and
/// 2, no holder and no foreground session.
pub fn two_sessions_at(generation: u64) -> Checked<Focus> {
    let mut focus = core_at(generation)?;
    accept_all(
        &mut focus,
        [
            register_session(1),
            register_session(2),
            register_view(1, 1),
            register_view(2, 2),
        ],
    )?;
    Ok(focus)
}

/// [`two_sessions`] with view 1 holding focus, at generation 1, and
/// session 1 in the foreground.
pub fn focused() -> Checked<Focus> {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [focus_on(1), foreground(1)])?;
    Ok(focus)
}

/// The session key `n`.
pub fn session(n: u64) -> SessionKey {
    SessionKey::new(n)
}

/// The view key `n`.
pub fn view(n: u64) -> ViewKey {
    ViewKey::new(n)
}

/// The generation `n`.
pub fn generation(n: u64) -> FocusGen {
    FocusGen::new(n)
}

/// The stamp of [`EPOCH`] and the generation `n`.
pub fn stamp(n: u64) -> Stamp {
    Stamp {
        epoch: EPOCH,
        generation: FocusGen::new(n),
    }
}

/// The registration of the session `session`.
pub fn register_session(session: u64) -> Input {
    Input::RegisterSession {
        session: SessionKey::new(session),
    }
}

/// The registration of the view `view` of `session`.
pub fn register_view(view: u64, session: u64) -> Input {
    Input::RegisterView {
        view: ViewKey::new(view),
        session: SessionKey::new(session),
    }
}

/// The registration of the popup view `view` of `session` anchored to
/// `parent`.
pub fn register_popup_view(view: u64, session: u64, parent: u64) -> Input {
    Input::RegisterPopupView {
        view: ViewKey::new(view),
        session: SessionKey::new(session),
        parent: ViewKey::new(parent),
    }
}

/// The destruction of `view`.
pub fn destroy(view: u64) -> Input {
    Input::DestroyView {
        view: ViewKey::new(view),
    }
}

/// The close of `session`.
pub fn close(session: u64) -> Input {
    Input::CloseSession {
        session: SessionKey::new(session),
    }
}

/// The window policy's decision to give focus to `view`.
pub fn focus_on(view: u64) -> Input {
    Input::FocusDecision {
        view: Some(ViewKey::new(view)),
    }
}

/// The window policy's decision that no view holds focus.
pub fn focus_none() -> Input {
    Input::FocusDecision { view: None }
}

/// The window policy's decision to make `session` the foreground session.
pub fn foreground(session: u64) -> Input {
    Input::ForegroundDecision {
        session: Some(SessionKey::new(session)),
    }
}

/// The window policy's decision that there is no foreground session.
pub fn foreground_none() -> Input {
    Input::ForegroundDecision { session: None }
}

/// The request of `session` to move focus to `view`, carrying
/// `generation`.
pub fn request(session: u64, view: u64, generation: u64) -> Input {
    Input::FocusRequest {
        session: SessionKey::new(session),
        view: ViewKey::new(view),
        generation: FocusGen::new(generation),
    }
}

/// A privileged shell transfer of focus to `view`, carrying `generation`.
pub fn shell_transfer(view: u64, generation: u64) -> Input {
    Input::ShellFocusTransfer {
        view: ViewKey::new(view),
        generation: FocusGen::new(generation),
    }
}

/// The delivered key event of `usage` with `action`, a character meaning,
/// no modifiers and the time 0.
pub fn event(usage: HidUsage, action: KeyAction) -> KeyEvent {
    KeyEvent {
        usage,
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action,
        time: MonoTime::ZERO,
        synthetic: false,
    }
}

/// The delivered key event of `usage` with `action` as an input.
pub fn key(usage: HidUsage, action: KeyAction) -> Input {
    Input::Key(event(usage, action))
}

/// The delivered press of `usage`.
pub fn press(usage: HidUsage) -> Input {
    key(usage, KeyAction::Press)
}

/// The delivered release of `usage`.
pub fn release(usage: HidUsage) -> Input {
    key(usage, KeyAction::Release)
}

/// The device record of `usage` in `state` at `nanos` nanoseconds.
pub fn record_at(usage: HidUsage, state: KeyState, nanos: u64) -> Input {
    Input::Record(InputRecord {
        time: MonoTime::from_nanos(nanos),
        body: RecordBody::Key { usage, state },
    })
}

/// The device record of `usage` in `state` at the time 0.
pub fn record(usage: HidUsage, state: KeyState) -> Input {
    record_at(usage, state, 0)
}

/// The output of a delivered key event of `usage` with `action`, as
/// [`event`] makes it, for `view` with the stamp of generation `n`.
pub fn delivered(view: u64, n: u64, usage: HidUsage, action: KeyAction) -> Output {
    Output::Key {
        view: ViewKey::new(view),
        stamp: stamp(n),
        event: event(usage, action),
    }
}

/// The synthetic release of `usage` for `view` with the stamp of
/// generation `n`.
pub fn synthetic(view: u64, n: u64, usage: HidUsage) -> Output {
    Output::SyntheticRelease {
        view: ViewKey::new(view),
        stamp: stamp(n),
        usage,
    }
}

/// `Leave` for `view` with the stamp of generation `n`.
pub fn leave(view: u64, n: u64) -> Output {
    Output::Leave {
        view: ViewKey::new(view),
        stamp: stamp(n),
    }
}

/// `Enter` for `view` with the stamp of generation `n`.
pub fn enter(view: u64, n: u64) -> Output {
    Output::Enter {
        view: ViewKey::new(view),
        stamp: stamp(n),
    }
}

/// The decision to stop the jobs in focus of `session`.
pub fn stop_of(session: u64) -> Output {
    Output::Stop(StopDecision {
        session: SessionKey::new(session),
        scope: StopScope::FocusedJobs,
    })
}

/// The outputs of `outcome`, or an error when it is not accepted.
pub fn accepted(outcome: Outcome) -> Checked<Vec<Output>> {
    match outcome {
        Outcome::Accepted(outputs) => Ok(outputs),
        other => Err(format!("not accepted: {other:?}")),
    }
}

/// Steps `focus` through `inputs`, which must all be accepted; the first
/// one that is not is an error.
pub fn accept_all(focus: &mut Focus, inputs: impl IntoIterator<Item = Input>) -> Checked {
    for input in inputs {
        let outcome = focus.step(input);
        if !matches!(outcome, Outcome::Accepted(_)) {
            return Err(format!("{input:?} gave {outcome:?}"));
        }
    }
    Ok(())
}

/// The keys that the holder has pressed, in ascending order.
pub fn pressed(focus: &Focus) -> Vec<HidUsage> {
    focus.pressed_keys().collect()
}

/// Whether `output` goes to a view: a synthetic release, `Leave`, `Enter`
/// or a key event.
pub fn is_for_a_view(output: &Output) -> bool {
    matches!(
        output,
        Output::SyntheticRelease { .. }
            | Output::Leave { .. }
            | Output::Enter { .. }
            | Output::Key { .. }
    )
}
