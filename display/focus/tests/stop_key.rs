//! The server's part of the stop key: a press of its device record is one
//! short press, judged at once, which gives a stop decision for the
//! foreground session; its release gives nothing; and nothing of it ever
//! reaches a client.
//!
//! A stand-in for the stop-request port records the stop decisions that
//! the core gives, as the outer layer would pass them on.

mod support;

use kosmo_focus::{DropReason, Focus, Input, Outcome, Output, StopDecision, StopScope};
use kosmo_types::{KeyAction, KeyState};
use support::{
    Checked, K0, LONG, STOP, accept_all, accepted, delivered, focus_on, focused, foreground,
    foreground_none, generation, is_for_a_view, key, press, pressed, record, record_at, release,
    session, stop_of, two_sessions,
};

/// A stand-in for the stop-request port: it records every stop decision
/// that the core gives and keeps the other outputs apart.
#[derive(Default)]
struct StopRecorder {
    decisions: Vec<StopDecision>,
    others: Vec<Output>,
}

impl StopRecorder {
    /// Steps `focus` with `input` and passes the outputs on: stop
    /// decisions to the recorder and the others to their own list.
    fn step(&mut self, focus: &mut Focus, input: Input) -> Checked {
        for output in accepted(focus.step(input))? {
            match output {
                Output::Stop(decision) => self.decisions.push(decision),
                other => self.others.push(other),
            }
        }
        Ok(())
    }
}

#[test]
fn a_stop_key_press_gives_the_recorder_one_stop_decision_for_the_foreground_session() -> Checked {
    // Session 1 is in the foreground, and its view 1 holds focus.
    let mut focus = focused()?;
    let mut recorder = StopRecorder::default();
    recorder.step(&mut focus, record(STOP, KeyState::Press))?;
    assert_eq!(
        recorder.decisions,
        [StopDecision {
            session: session(1),
            scope: StopScope::FocusedJobs,
        }]
    );
    assert_eq!(recorder.others, []);
    Ok(())
}

#[test]
fn the_stop_key_never_reaches_the_holder_and_leaves_its_pressed_keys_and_generation() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    let press_outputs = accepted(focus.step(record(STOP, KeyState::Press)))?;
    let release_outputs = accepted(focus.step(record(STOP, KeyState::Release)))?;
    assert_eq!(press_outputs, [stop_of(1)]);
    assert_eq!(release_outputs, []);
    assert!(!press_outputs.iter().any(is_for_a_view));
    assert_eq!(pressed(&focus), [K0]);
    assert_eq!(focus.generation(), generation(1));
    assert_eq!(focus, before);
    // The key that the holder pressed before still releases as usual.
    assert_eq!(
        focus.step(release(K0)),
        Outcome::Accepted(vec![delivered(1, 1, K0, KeyAction::Release)])
    );
    Ok(())
}

#[test]
fn a_delivered_long_press_of_the_stop_key_is_dropped_without_a_stop_decision() -> Checked {
    // A fault of the key map engine: a delivered key event on the stop
    // key's usage, while session 1 is in the foreground and holds focus.
    let mut focus = focused()?;
    let before = focus.clone();
    for action in [
        KeyAction::LongPress,
        KeyAction::Press,
        KeyAction::Repeat,
        KeyAction::Release,
    ] {
        assert_eq!(
            focus.step(key(STOP, action)),
            Outcome::Dropped(DropReason::Reserved),
            "{action:?}"
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn a_stop_key_held_far_beyond_a_long_press_gives_one_decision_and_a_new_press_another() -> Checked {
    let mut focus = focused()?;
    let before = focus.clone();
    let mut recorder = StopRecorder::default();
    recorder.step(&mut focus, record_at(STOP, KeyState::Press, 0))?;
    assert_eq!(recorder.decisions.len(), 1);
    // The release comes ten times the host's long-press threshold later.
    recorder.step(&mut focus, record_at(STOP, KeyState::Release, LONG))?;
    assert_eq!(recorder.decisions.len(), 1);
    recorder.step(&mut focus, record_at(STOP, KeyState::Press, LONG + 1))?;
    let decision = StopDecision {
        session: session(1),
        scope: StopScope::FocusedJobs,
    };
    assert_eq!(recorder.decisions, [decision, decision]);
    // No event for a client throughout, and so no long press either.
    assert_eq!(recorder.others, []);
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn two_short_presses_in_a_row_give_two_stop_decisions() -> Checked {
    let mut focus = focused()?;
    let mut outputs = Vec::new();
    let millis = 50_000_000;
    for (state, time) in [
        (KeyState::Press, 0),
        (KeyState::Release, millis),
        (KeyState::Press, 2 * millis),
        (KeyState::Release, 3 * millis),
    ] {
        outputs.push(accepted(focus.step(record_at(STOP, state, time)))?);
    }
    assert_eq!(
        outputs,
        [vec![stop_of(1)], vec![], vec![stop_of(1)], vec![]]
    );
    Ok(())
}

#[test]
fn a_stop_key_press_without_a_foreground_session_gives_only_no_foreground() -> Checked {
    // View 1 holds focus, and there is no foreground session.
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [focus_on(1)])?;
    let before = focus.clone();
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![Output::NoForeground])
    );
    assert_eq!(
        focus.step(record(STOP, KeyState::Release)),
        Outcome::Accepted(vec![])
    );
    assert_eq!(focus, before);
    // The same once the policy has taken the foreground session away.
    let mut focus = focused()?;
    accept_all(&mut focus, [foreground_none()])?;
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![Output::NoForeground])
    );
    Ok(())
}

#[test]
fn a_stop_key_press_stops_the_foreground_session_even_when_another_session_holds_focus() -> Checked
{
    // Session 1 is in the foreground while view 2 of session 2 holds
    // focus, as when the shell's switcher has taken it.
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [foreground(1), focus_on(2)])?;
    assert_eq!(focus.holder_session(), Some(session(2)));
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![stop_of(1)])
    );
    Ok(())
}

#[test]
fn a_second_press_without_a_release_between_gives_a_second_stop_decision() -> Checked {
    let mut focus = focused()?;
    let first = accepted(focus.step(record_at(STOP, KeyState::Press, 0)))?;
    let second = accepted(focus.step(record_at(STOP, KeyState::Press, LONG)))?;
    assert_eq!(first, [stop_of(1)]);
    assert_eq!(second, [stop_of(1)]);
    Ok(())
}

#[test]
fn the_time_of_a_stop_key_record_never_changes_its_outcome() -> Checked {
    let focus = focused()?;
    for state in [KeyState::Press, KeyState::Release] {
        let outcomes: Vec<Outcome> = [0, 1, 600_000_000, LONG, u64::MAX]
            .into_iter()
            .map(|time| focus.clone().step(record_at(STOP, state, time)))
            .collect();
        assert!(
            outcomes.windows(2).all(|pair| pair[0] == pair[1]),
            "{outcomes:?}"
        );
    }
    Ok(())
}

#[test]
fn the_stop_decision_follows_the_foreground_session_as_the_policy_changes_it() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [foreground(2)])?;
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![stop_of(2)])
    );
    accept_all(&mut focus, [foreground(1)])?;
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![stop_of(1)])
    );
    Ok(())
}
