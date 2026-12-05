//! Changes of the holder of focus: their three causes, the generation that
//! each adds 1 to, and the synthetic releases, `Leave` and `Enter` that
//! each gives.

mod support;

use kosmo_focus::{DropReason, Outcome, Rejection};
use kosmo_types::{KeyAction, KeyState};
use support::{
    Checked, K0, K1, K2, K3, STOP, SYSTEM, accept_all, accepted, close, delivered, destroy, enter,
    focus_none, focus_on, focused, foreground, generation, key, leave, press, pressed, record,
    register_session, register_view, release, request, session, synthetic, two_sessions, view,
};

#[test]
fn a_decision_of_the_policy_gives_focus_to_a_view() -> Checked {
    let mut focus = two_sessions()?;
    assert_eq!(focus.holder(), None);
    assert_eq!(
        focus.step(focus_on(2)),
        Outcome::Accepted(vec![enter(2, 1)])
    );
    assert_eq!(focus.holder(), Some(view(2)));
    assert_eq!(focus.holder_session(), Some(session(2)));
    assert_eq!(focus.generation(), generation(1));
    Ok(())
}

#[test]
fn a_decision_for_a_view_that_is_not_registered_is_rejected() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 2), destroy(3)])?;
    let before = focus.clone();
    // View 3 was destroyed and view 4 never registered.
    for target in [3, 4] {
        assert_eq!(
            focus.step(focus_on(target)),
            Outcome::Rejected(Rejection::UnknownView)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn inputs_other_than_the_three_causes_never_change_the_holder() -> Checked {
    let mut focus = focused()?;
    let inputs = [
        register_session(3),
        register_view(3, 3),
        register_view(4, 1),
        foreground(2),
        press(K0),
        key(K0, KeyAction::Repeat),
        key(K0, KeyAction::LongPress),
        release(K0),
        press(STOP),
        record(STOP, KeyState::Press),
        record(SYSTEM, KeyState::Press),
        record(K1, KeyState::Press),
        // Requests that are rejected: by a session without focus, and
        // with a generation that is not the current one.
        request(2, 2, 1),
        request(1, 2, 0),
        // The destruction of a view and the close of a session that do
        // not hold focus.
        destroy(4),
        close(3),
    ];
    for input in inputs {
        let _ = focus.step(input);
        assert_eq!(focus.holder(), Some(view(1)), "{input:?}");
        assert_eq!(focus.generation(), generation(1), "{input:?}");
    }
    Ok(())
}

#[test]
fn a_decision_that_keeps_the_holder_changes_nothing() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0)])?;
    let before = focus.clone();
    assert_eq!(focus.step(focus_on(1)), Outcome::Accepted(vec![]));
    assert_eq!(focus, before);
    // No holder stays no holder.
    let mut focus = two_sessions()?;
    let before = focus.clone();
    assert_eq!(focus.step(focus_none()), Outcome::Accepted(vec![]));
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn each_change_of_holder_adds_exactly_one_to_the_generation() -> Checked {
    let mut focus = two_sessions()?;
    let mut generations = Vec::new();
    for input in [
        focus_on(1),
        focus_on(2),
        focus_on(2),
        focus_none(),
        focus_none(),
        focus_on(1),
        request(1, 2, 4),
        destroy(2),
    ] {
        accept_all(&mut focus, [input])?;
        generations.push(focus.generation().get());
    }
    assert_eq!(generations, [1, 2, 2, 3, 3, 4, 5, 6]);
    Ok(())
}

#[test]
fn a_change_releases_the_pressed_keys_in_ascending_order_then_leaves_and_enters() -> Checked {
    let mut focus = focused()?;
    // Pressed out of order, and K3 on a higher usage page.
    accept_all(&mut focus, [press(K3), press(K1), press(K0), press(K2)])?;
    assert_eq!(
        focus.step(focus_on(2)),
        Outcome::Accepted(vec![
            synthetic(1, 1, K0),
            synthetic(1, 1, K1),
            synthetic(1, 1, K2),
            synthetic(1, 1, K3),
            leave(1, 1),
            enter(2, 2),
        ])
    );
    assert_eq!(pressed(&focus), []);
    Ok(())
}

#[test]
fn a_change_to_no_holder_gives_no_enter() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K1)])?;
    assert_eq!(
        focus.step(focus_none()),
        Outcome::Accepted(vec![synthetic(1, 1, K1), leave(1, 1)])
    );
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(2));
    Ok(())
}

#[test]
fn a_change_from_no_holder_gives_only_enter() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [focus_none()])?;
    assert_eq!(
        focus.step(focus_on(1)),
        Outcome::Accepted(vec![enter(1, 3)])
    );
    Ok(())
}

#[test]
fn a_change_without_pressed_keys_gives_leave_and_enter_only() -> Checked {
    let mut focus = focused()?;
    assert_eq!(
        focus.step(focus_on(2)),
        Outcome::Accepted(vec![leave(1, 1), enter(2, 2)])
    );
    Ok(())
}

#[test]
fn destroying_the_holders_view_makes_the_holder_none_with_releases_and_leave() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K2), press(K0)])?;
    assert_eq!(
        focus.step(destroy(1)),
        Outcome::Accepted(vec![synthetic(1, 1, K0), synthetic(1, 1, K2), leave(1, 1)])
    );
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(2));
    assert_eq!(pressed(&focus), []);
    assert_eq!(focus.view_session(view(1)), None);
    Ok(())
}

#[test]
fn closing_the_holders_session_makes_the_holder_none_and_removes_its_views() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 1), press(K1)])?;
    assert_eq!(
        focus.step(close(1)),
        Outcome::Accepted(vec![synthetic(1, 1, K1), leave(1, 1)])
    );
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(2));
    assert_eq!(focus.views().collect::<Vec<_>>(), [(view(2), session(2))]);
    assert!(!focus.is_open(session(1)));
    Ok(())
}

#[test]
fn destroying_another_view_or_closing_another_session_keeps_focus() -> Checked {
    let mut focus = focused()?;
    accept_all(
        &mut focus,
        [
            register_session(3),
            register_view(3, 3),
            register_view(4, 1),
            press(K0),
        ],
    )?;
    for input in [destroy(4), destroy(2), close(3)] {
        assert_eq!(focus.step(input), Outcome::Accepted(vec![]), "{input:?}");
        assert_eq!(focus.holder(), Some(view(1)));
        assert_eq!(focus.generation(), generation(1));
        assert_eq!(pressed(&focus), [K0]);
    }
    Ok(())
}

#[test]
fn keys_pressed_before_a_change_never_reach_the_new_holder() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [press(K0), focus_on(2)])?;
    let before = focus.clone();
    for action in [KeyAction::Repeat, KeyAction::LongPress, KeyAction::Release] {
        assert_eq!(
            focus.step(key(K0, action)),
            Outcome::Dropped(DropReason::NotPressed),
            "{action:?}"
        );
        assert_eq!(focus, before);
    }
    // A new press of the same key goes to the new holder with the new
    // stamp.
    assert_eq!(
        accepted(focus.step(press(K0)))?,
        [delivered(2, 2, K0, KeyAction::Press)]
    );
    Ok(())
}

#[test]
fn every_output_of_a_change_back_and_forth_has_the_stamp_of_its_side() -> Checked {
    let mut focus = focused()?;
    let mut outputs = Vec::new();
    for input in [press(K0), focus_on(2), press(K1), focus_on(1)] {
        outputs.extend(accepted(focus.step(input))?);
    }
    assert_eq!(
        outputs,
        [
            delivered(1, 1, K0, KeyAction::Press),
            synthetic(1, 1, K0),
            leave(1, 1),
            enter(2, 2),
            delivered(2, 2, K1, KeyAction::Press),
            synthetic(2, 2, K1),
            leave(2, 2),
            enter(1, 3),
        ]
    );
    // K1 was released when focus left view 2, and view 1 never pressed
    // it, so its physical release goes nowhere.
    assert_eq!(
        focus.step(release(K1)),
        Outcome::Dropped(DropReason::NotPressed)
    );
    assert_eq!(pressed(&focus), []);
    Ok(())
}
