//! Running out of generations, from a core built at `u64::MAX - 2`: an
//! ordinary change that would take the generation to `u64::MAX` is
//! rejected, the holder's disappearance uses that last value, and focus
//! never changes after it.

mod support;

use kosmo_focus::{DropReason, Focus, Outcome, Rejection};
use kosmo_types::KeyState;
use support::{
    Checked, K0, STOP, accept_all, close, destroy, enter, focus_none, focus_on, foreground,
    generation, leave, press, record, register_view, request, stop_of, synthetic, two_sessions_at,
};

/// The generation that these cores start at.
const START: u64 = u64::MAX - 2;

/// A core at [`START`] with view 1 holding focus at `u64::MAX - 1` and K0
/// pressed.
fn last_holder() -> Checked<Focus> {
    let mut focus = two_sessions_at(START)?;
    accept_all(&mut focus, [focus_on(1), press(K0)])?;
    assert_eq!(focus.generation(), generation(u64::MAX - 1));
    Ok(focus)
}

#[test]
fn a_change_below_the_last_generation_takes_place() -> Checked {
    let mut focus = two_sessions_at(START)?;
    assert_eq!(
        focus.step(focus_on(1)),
        Outcome::Accepted(vec![enter(1, u64::MAX - 1)])
    );
    Ok(())
}

#[test]
fn an_ordinary_change_that_would_reach_the_last_generation_is_rejected() -> Checked {
    let mut focus = last_holder()?;
    let before = focus.clone();
    for input in [focus_on(2), focus_none(), request(1, 2, u64::MAX - 1)] {
        assert_eq!(
            focus.step(input),
            Outcome::Rejected(Rejection::GenerationExhausted),
            "{input:?}"
        );
        assert_eq!(focus, before);
    }
    // A decision that keeps the holder is still accepted.
    assert_eq!(focus.step(focus_on(1)), Outcome::Accepted(vec![]));
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn the_holders_disappearance_uses_the_last_generation() -> Checked {
    let last = u64::MAX - 1;
    for input in [destroy(1), close(1)] {
        let mut focus = last_holder()?;
        assert_eq!(
            focus.step(input),
            Outcome::Accepted(vec![synthetic(1, last, K0), leave(1, last)]),
            "{input:?}"
        );
        assert_eq!(focus.holder(), None);
        assert_eq!(focus.generation(), generation(u64::MAX));
    }
    Ok(())
}

#[test]
fn after_the_last_generation_focus_never_changes() -> Checked {
    let mut focus = last_holder()?;
    accept_all(&mut focus, [register_view(3, 2), foreground(2), destroy(1)])?;
    let before = focus.clone();
    for input in [focus_on(2), focus_on(3)] {
        assert_eq!(
            focus.step(input),
            Outcome::Rejected(Rejection::GenerationExhausted),
            "{input:?}"
        );
        assert_eq!(focus, before);
    }
    // No session holds focus, so no request can move it either.
    assert_eq!(
        focus.step(request(2, 3, u64::MAX)),
        Outcome::Rejected(Rejection::RequesterNotFocused)
    );
    assert_eq!(focus, before);
    // Decisions that keep no holder, key events and records still work,
    // and none of them changes focus.
    assert_eq!(focus.step(focus_none()), Outcome::Accepted(vec![]));
    assert_eq!(
        focus.step(press(K0)),
        Outcome::Dropped(DropReason::NoHolder)
    );
    assert_eq!(
        focus.step(record(STOP, KeyState::Press)),
        Outcome::Accepted(vec![stop_of(2)])
    );
    assert_eq!(focus, before);
    assert_eq!(focus.generation(), generation(u64::MAX));
    Ok(())
}

#[test]
fn a_core_built_at_the_last_generation_never_gives_focus() -> Checked {
    let mut focus = two_sessions_at(u64::MAX)?;
    let before = focus.clone();
    for input in [focus_on(1), focus_on(2)] {
        assert_eq!(
            focus.step(input),
            Outcome::Rejected(Rejection::GenerationExhausted)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}
