//! Requests that carry an input generation: a session that holds focus
//! may move it to another live view, if the request carries the current
//! generation; every other request is rejected and changes nothing.

mod support;

use kosmo_focus::{Outcome, Rejection};
use kosmo_types::KeyAction;
use support::{
    Checked, K0, accept_all, delivered, destroy, enter, focus_none, focus_on, focused, generation,
    leave, press, register_view, request, synthetic, two_sessions, view,
};

#[test]
fn a_request_of_the_holders_session_with_the_current_generation_moves_focus() -> Checked {
    // View 1 of session 1 holds focus at generation 1; view 2 belongs to
    // session 2.
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    assert_eq!(
        focus.step(request(1, 2, 1)),
        Outcome::Accepted(vec![synthetic(1, 1, K0), leave(1, 1), enter(2, 2)])
    );
    assert_eq!(focus.holder(), Some(view(2)));
    assert_eq!(focus.generation(), generation(2));
    Ok(())
}

#[test]
fn a_request_may_move_focus_to_another_view_of_the_same_session() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 1)])?;
    assert_eq!(
        focus.step(request(1, 3, 1)),
        Outcome::Accepted(vec![leave(1, 1), enter(3, 2)])
    );
    // The new holder's session asks next, with the new generation.
    assert_eq!(
        focus.step(request(1, 1, 2)),
        Outcome::Accepted(vec![leave(3, 2), enter(1, 3)])
    );
    Ok(())
}

#[test]
fn a_request_of_a_session_that_does_not_hold_focus_is_rejected() -> Checked {
    // Session 2 asks while session 1 holds focus.
    let mut focus = focused()?;
    let before = focus.clone();
    assert_eq!(
        focus.step(request(2, 2, 1)),
        Outcome::Rejected(Rejection::RequesterNotFocused)
    );
    assert_eq!(focus, before);
    // A session that never registered.
    assert_eq!(
        focus.step(request(7, 2, 1)),
        Outcome::Rejected(Rejection::RequesterNotFocused)
    );
    assert_eq!(focus, before);
    // Nobody holds focus.
    let mut focus = two_sessions()?;
    let before = focus.clone();
    for session in [1, 2] {
        assert_eq!(
            focus.step(request(session, 1, 0)),
            Outcome::Rejected(Rejection::RequesterNotFocused)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn a_request_with_another_generation_is_rejected() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    // Generation 1 is current: an older one and a newer one.
    for carried in [0, 2, u64::MAX] {
        assert_eq!(
            focus.step(request(1, 2, carried)),
            Outcome::Rejected(Rejection::GenerationNotCurrent),
            "{carried}"
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn a_request_for_a_view_that_is_not_registered_is_rejected() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 2), destroy(3)])?;
    let before = focus.clone();
    for target in [3, 9] {
        assert_eq!(
            focus.step(request(1, target, 1)),
            Outcome::Rejected(Rejection::UnknownView)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn a_request_for_the_view_that_holds_focus_is_rejected() -> Checked {
    let mut focus = focused()?;
    let before = focus.clone();
    assert_eq!(
        focus.step(request(1, 1, 1)),
        Outcome::Rejected(Rejection::TargetIsHolder)
    );
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn a_request_with_an_old_generation_after_a_change_is_rejected() -> Checked {
    // Session 1 had focus at generation 1, lost it and got it back at
    // generation 3; a request that carries generation 1 is too old.
    let mut focus = focused()?;
    accept_all(&mut focus, [focus_none(), focus_on(1)])?;
    assert_eq!(focus.generation(), generation(3));
    let before = focus.clone();
    assert_eq!(
        focus.step(request(1, 2, 1)),
        Outcome::Rejected(Rejection::GenerationNotCurrent)
    );
    assert_eq!(focus, before);
    assert_eq!(
        focus.step(request(1, 2, 3)),
        Outcome::Accepted(vec![leave(1, 3), enter(2, 4)])
    );
    Ok(())
}

#[test]
fn the_reasons_of_a_request_are_checked_in_order() -> Checked {
    let mut focus = focused()?;
    let before = focus.clone();
    // Everything is wrong: the requester holds no focus first.
    assert_eq!(
        focus.step(request(2, 1, 0)),
        Outcome::Rejected(Rejection::RequesterNotFocused)
    );
    // Then the generation, before the target.
    assert_eq!(
        focus.step(request(1, 9, 0)),
        Outcome::Rejected(Rejection::GenerationNotCurrent)
    );
    // Then whether the target is registered.
    assert_eq!(
        focus.step(request(1, 9, 1)),
        Outcome::Rejected(Rejection::UnknownView)
    );
    assert_eq!(focus, before);
    // Key events still go to the holder with the unchanged stamp.
    assert_eq!(
        focus.step(press(K0)),
        Outcome::Accepted(vec![delivered(1, 1, K0, KeyAction::Press)])
    );
    Ok(())
}
