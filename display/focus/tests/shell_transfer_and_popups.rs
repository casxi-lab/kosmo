//! Privileged shell focus transfers by generation and popup view
//! registration, cascade removal and focus restoration to the nearest
//! surviving ancestor.

mod support;

use kosmo_focus::{Limits, MAX_POPUP_DEPTH, Outcome, Rejection};
use support::{
    Checked, EPOCH, K0, K1, RESERVED, accept_all, build, close, destroy, enter, focus_on, focused,
    generation, leave, press, register_popup_view, register_session, register_view, shell_transfer,
    stamp, synthetic, two_sessions, two_sessions_at, view,
};

#[test]
fn shell_focus_transfer_moves_focus_with_current_generation_and_releases_keys() -> Checked {
    // Works even when no view holds focus yet.
    let mut focus = two_sessions()?;
    assert_eq!(
        focus.step(shell_transfer(1, 0)),
        Outcome::Accepted(vec![enter(1, 1)])
    );
    assert_eq!(focus.holder(), Some(view(1)));
    assert_eq!(focus.generation(), generation(1));

    // Moves focus across sessions without requiring a requester session,
    // releasing held keys in ascending usage order before Leave and Enter.
    accept_all(&mut focus, [press(K1), press(K0)])?;
    assert_eq!(
        focus.step(shell_transfer(2, 1)),
        Outcome::Accepted(vec![
            synthetic(1, 1, K0),
            synthetic(1, 1, K1),
            leave(1, 1),
            enter(2, 2),
        ])
    );
    assert_eq!(focus.holder(), Some(view(2)));
    assert_eq!(focus.generation(), generation(2));
    assert_eq!(focus.pressed_keys().count(), 0);
    Ok(())
}

#[test]
fn shell_focus_transfer_rejects_stale_unknown_holder_and_exhausted_in_order() -> Checked {
    let mut focus = focused()?;
    accept_all(&mut focus, [register_view(3, 2), destroy(3)])?;
    let before = focus.clone();

    // Check order: GenerationNotCurrent before UnknownView and TargetIsHolder.
    for stale in [0, 2, u64::MAX] {
        assert_eq!(
            focus.step(shell_transfer(9, stale)),
            Outcome::Rejected(Rejection::GenerationNotCurrent)
        );
        assert_eq!(
            focus.step(shell_transfer(1, stale)),
            Outcome::Rejected(Rejection::GenerationNotCurrent)
        );
        assert_eq!(focus, before);
    }

    // Current generation, unknown or destroyed target.
    for target in [3, 9] {
        assert_eq!(
            focus.step(shell_transfer(target, 1)),
            Outcome::Rejected(Rejection::UnknownView)
        );
        assert_eq!(focus, before);
    }

    // Current generation, target already holds focus.
    assert_eq!(
        focus.step(shell_transfer(1, 1)),
        Outcome::Rejected(Rejection::TargetIsHolder)
    );
    assert_eq!(focus, before);

    // Generation exhaustion: next == u64::MAX is rejected; TargetIsHolder and
    // UnknownView are still checked before GenerationExhausted.
    let mut near_max = two_sessions_at(u64::MAX - 2)?;
    accept_all(&mut near_max, [focus_on(1)])?;
    let before_max = near_max.clone();
    assert_eq!(
        near_max.step(shell_transfer(9, u64::MAX - 1)),
        Outcome::Rejected(Rejection::UnknownView)
    );
    assert_eq!(
        near_max.step(shell_transfer(1, u64::MAX - 1)),
        Outcome::Rejected(Rejection::TargetIsHolder)
    );
    assert_eq!(
        near_max.step(shell_transfer(2, u64::MAX - 1)),
        Outcome::Rejected(Rejection::GenerationExhausted)
    );
    assert_eq!(near_max, before_max);
    Ok(())
}

#[test]
fn register_popup_view_accepts_same_session_chain_up_to_max_depth() -> Checked {
    assert_eq!(MAX_POPUP_DEPTH, 4);
    let mut focus = two_sessions()?;
    accept_all(
        &mut focus,
        [
            register_popup_view(3, 1, 1),
            register_popup_view(4, 1, 3),
            register_popup_view(5, 1, 4),
            register_popup_view(6, 1, 5),
        ],
    )?;
    assert_eq!(focus.view_parent(view(1)), None);
    assert_eq!(focus.view_parent(view(3)), Some(view(1)));
    assert_eq!(focus.view_parent(view(4)), Some(view(3)));
    assert_eq!(focus.view_parent(view(5)), Some(view(4)));
    assert_eq!(focus.view_parent(view(6)), Some(view(5)));
    assert_eq!(focus.view_session(view(6)), Some(support::session(1)));
    Ok(())
}

#[test]
fn register_popup_view_rejects_key_session_parent_mismatch_depth_and_limit_in_order() -> Checked {
    let limits = Limits {
        sessions: 2,
        views: 6,
        pressed_keys: 2,
    };
    let mut focus = build(EPOCH, 0, &RESERVED, limits)?;
    accept_all(
        &mut focus,
        [
            register_session(1),
            register_session(2),
            register_view(1, 1),
            register_view(2, 2),
            register_popup_view(3, 1, 1),
            register_popup_view(4, 1, 3),
            register_popup_view(5, 1, 4),
            register_popup_view(6, 1, 5),
        ],
    )?;
    let before = focus.clone();

    // 1. ViewKeyNotGreater beats UnknownSession, UnknownParent, ViewsFull.
    assert_eq!(
        focus.step(register_popup_view(6, 9, 99)),
        Outcome::Rejected(Rejection::ViewKeyNotGreater)
    );
    assert_eq!(
        focus.step(register_popup_view(2, 9, 99)),
        Outcome::Rejected(Rejection::ViewKeyNotGreater)
    );
    // 2. UnknownSession beats UnknownParent and ViewsFull.
    assert_eq!(
        focus.step(register_popup_view(7, 9, 99)),
        Outcome::Rejected(Rejection::UnknownSession)
    );
    // 3. UnknownParent beats ParentSessionMismatch and ViewsFull.
    assert_eq!(
        focus.step(register_popup_view(7, 1, 99)),
        Outcome::Rejected(Rejection::UnknownParent)
    );
    // 4. ParentSessionMismatch beats PopupDepthExceeded and ViewsFull.
    assert_eq!(
        focus.step(register_popup_view(7, 2, 6)),
        Outcome::Rejected(Rejection::ParentSessionMismatch)
    );
    // 5. PopupDepthExceeded beats ViewsFull (parent 6 is at depth 4).
    assert_eq!(
        focus.step(register_popup_view(7, 1, 6)),
        Outcome::Rejected(Rejection::PopupDepthExceeded)
    );
    // 6. ViewsFull when parent depth is valid (parent 1 is depth 0).
    assert_eq!(
        focus.step(register_popup_view(7, 1, 1)),
        Outcome::Rejected(Rejection::ViewsFull)
    );
    assert_eq!(focus, before);
    Ok(())
}

#[test]
fn destroying_focused_popup_returns_focus_to_nearest_surviving_ancestor_with_releases() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(
        &mut focus,
        [
            register_popup_view(3, 1, 1),
            register_popup_view(4, 1, 3),
            focus_on(4),
            press(K1),
            press(K0),
        ],
    )?;
    assert_eq!(focus.holder(), Some(view(4)));
    assert_eq!(focus.generation(), generation(1));

    // Destroying the focused leaf popup returns focus to its immediate parent
    // in the same step after ascending synthetic releases and Leave.
    assert_eq!(
        focus.step(destroy(4)),
        Outcome::Accepted(vec![
            synthetic(4, 1, K0),
            synthetic(4, 1, K1),
            leave(4, 1),
            enter(3, 2),
        ])
    );
    assert_eq!(focus.holder(), Some(view(3)));
    assert_eq!(focus.generation(), generation(2));
    assert_eq!(focus.pressed_keys().count(), 0);
    assert_eq!(focus.view_session(view(4)), None);
    assert_eq!(focus.view_parent(view(4)), None);

    // Re-nest a grandchild popup (5 -> 3 -> 1), focus 5 with a held key, then
    // destroy intermediate parent 3: both 3 and 5 disappear and focus returns
    // to surviving grandparent 1 in one step.
    accept_all(
        &mut focus,
        [register_popup_view(5, 1, 3), focus_on(5), press(K0)],
    )?;
    assert_eq!(focus.generation(), generation(3));
    assert_eq!(
        focus.step(destroy(3)),
        Outcome::Accepted(vec![synthetic(5, 3, K0), leave(5, 3), enter(1, 4)])
    );
    assert_eq!(focus.holder(), Some(view(1)));
    assert_eq!(focus.generation(), generation(4));
    assert_eq!(focus.view_session(view(3)), None);
    assert_eq!(focus.view_session(view(5)), None);
    assert_eq!(focus.view_parent(view(3)), None);
    assert_eq!(focus.view_parent(view(5)), None);
    Ok(())
}

#[test]
fn destroying_root_or_unfocused_popup_or_closing_session_cascades_cleanly() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(
        &mut focus,
        [
            register_popup_view(3, 1, 1),
            register_popup_view(4, 1, 3),
            register_popup_view(5, 2, 2),
            focus_on(4),
            press(K0),
        ],
    )?;

    // Destroying an unfocused popup leaves holder and generation unchanged.
    assert_eq!(focus.step(destroy(5)), Outcome::Accepted(vec![]));
    assert_eq!(focus.holder(), Some(view(4)));
    assert_eq!(focus.generation(), generation(1));
    assert_eq!(focus.view_parent(view(5)), None);

    // Destroying root view 1 while grandchild popup 4 holds focus removes 1, 3, 4
    // with no surviving ancestor, so holder becomes None.
    assert_eq!(
        focus.step(destroy(1)),
        Outcome::Accepted(vec![synthetic(4, 1, K0), leave(4, 1)])
    );
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(2));
    for gone in [1, 3, 4] {
        assert_eq!(focus.view_session(view(gone)), None);
        assert_eq!(focus.view_parent(view(gone)), None);
        assert_eq!(
            focus.step(destroy(gone)),
            Outcome::Rejected(Rejection::UnknownView)
        );
    }

    // Closing session 2 removes its view and popup and drops focus to None.
    accept_all(&mut focus, [register_popup_view(6, 2, 2), focus_on(6)])?;
    assert_eq!(focus.step(close(2)), Outcome::Accepted(vec![leave(6, 3)]));
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(4));
    assert_eq!(focus.view_session(view(2)), None);
    assert_eq!(focus.view_session(view(6)), None);
    assert_eq!(focus.view_parent(view(6)), None);
    Ok(())
}

#[test]
fn destroying_focused_popup_at_u64_max_minus_one_falls_back_to_none() -> Checked {
    let mut focus = two_sessions_at(u64::MAX - 2)?;
    accept_all(
        &mut focus,
        [register_popup_view(3, 1, 1), focus_on(3), press(K0)],
    )?;
    assert_eq!(focus.holder(), Some(view(3)));
    assert_eq!(focus.generation(), generation(u64::MAX - 1));

    // Parent view 1 is still live, but next generation is u64::MAX, so focus
    // must fall back to None with no Enter event.
    assert_eq!(
        focus.step(destroy(3)),
        Outcome::Accepted(vec![synthetic(3, u64::MAX - 1, K0), leave(3, u64::MAX - 1),])
    );
    assert_eq!(focus.holder(), None);
    assert_eq!(focus.generation(), generation(u64::MAX));
    assert_eq!(focus.stamp(), stamp(u64::MAX));
    assert_eq!(focus.view_session(view(1)), Some(support::session(1)));
    assert_eq!(focus.view_session(view(3)), None);

    // No further decision or transfer may change focus at u64::MAX.
    let frozen = focus.clone();
    assert_eq!(
        focus.step(shell_transfer(1, u64::MAX)),
        Outcome::Rejected(Rejection::GenerationExhausted)
    );
    assert_eq!(
        focus.step(focus_on(1)),
        Outcome::Rejected(Rejection::GenerationExhausted)
    );
    assert_eq!(focus, frozen);
    Ok(())
}
