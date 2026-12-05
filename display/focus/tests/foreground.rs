//! The foreground session: only the window policy's decision sets it, it
//! becomes none when its session closes, and changes of focus leave it as
//! it is.

mod support;

use kosmo_focus::{Outcome, Rejection};
use support::{
    Checked, accept_all, close, destroy, focus_none, focus_on, focused, foreground,
    foreground_none, register_session, register_view, request, session, two_sessions,
};

#[test]
fn a_decision_of_the_policy_sets_and_clears_the_foreground_session() -> Checked {
    let mut focus = two_sessions()?;
    assert_eq!(focus.foreground(), None);
    assert_eq!(focus.step(foreground(2)), Outcome::Accepted(vec![]));
    assert_eq!(focus.foreground(), Some(session(2)));
    assert_eq!(focus.step(foreground(1)), Outcome::Accepted(vec![]));
    assert_eq!(focus.foreground(), Some(session(1)));
    assert_eq!(focus.step(foreground(1)), Outcome::Accepted(vec![]));
    assert_eq!(focus.foreground(), Some(session(1)));
    assert_eq!(focus.step(foreground_none()), Outcome::Accepted(vec![]));
    assert_eq!(focus.foreground(), None);
    // The foreground session needs no view.
    accept_all(&mut focus, [register_session(3)])?;
    assert_eq!(focus.step(foreground(3)), Outcome::Accepted(vec![]));
    assert_eq!(focus.foreground(), Some(session(3)));
    Ok(())
}

#[test]
fn a_decision_for_a_session_that_is_not_open_is_rejected() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_session(3), close(3)])?;
    let before = focus.clone();
    // Session 3 has closed, and session 4 never registered.
    for key in [3, 4] {
        assert_eq!(
            focus.step(foreground(key)),
            Outcome::Rejected(Rejection::UnknownSession)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn the_foreground_session_becomes_none_when_it_closes() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [foreground(1), focus_on(2)])?;
    // Closing another session leaves it.
    accept_all(&mut focus, [close(2)])?;
    assert_eq!(focus.foreground(), Some(session(1)));
    accept_all(&mut focus, [close(1)])?;
    assert_eq!(focus.foreground(), None);
    Ok(())
}

#[test]
fn changes_of_focus_leave_the_foreground_session() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 1)])?;
    for input in [
        focus_on(2),
        focus_none(),
        focus_on(1),
        request(1, 3, 4),
        // The foreground session's views go, but it stays open.
        destroy(3),
        destroy(1),
    ] {
        accept_all(&mut focus, [input])?;
        assert_eq!(focus.foreground(), Some(session(1)), "{input:?}");
    }
    assert_eq!(focus.holder(), None);
    assert!(focus.is_open(session(1)));
    Ok(())
}
