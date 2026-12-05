//! Registering sessions and views: keys that only grow, the limits of the
//! core, and destroying views and closing sessions.

mod support;

use kosmo_focus::{Limits, Outcome, Rejection};
use support::{
    Checked, EPOCH, LIMITS, RESERVED, accept_all, build, close, core, destroy, register_session,
    register_view, session, two_sessions, view,
};

#[test]
fn registered_sessions_and_views_are_reported_with_their_sessions() -> Checked {
    let mut focus = core()?;
    accept_all(
        &mut focus,
        [
            register_session(3),
            register_session(5),
            register_view(2, 5),
            register_view(4, 3),
            register_view(9, 5),
        ],
    )?;
    assert_eq!(
        focus.sessions().collect::<Vec<_>>(),
        [session(3), session(5)]
    );
    assert!(focus.is_open(session(3)));
    assert!(!focus.is_open(session(4)));
    assert_eq!(
        focus.views().collect::<Vec<_>>(),
        [
            (view(2), session(5)),
            (view(4), session(3)),
            (view(9), session(5)),
        ]
    );
    assert_eq!(focus.view_session(view(4)), Some(session(3)));
    assert_eq!(focus.view_session(view(5)), None);
    Ok(())
}

#[test]
fn a_session_key_not_greater_than_every_earlier_one_is_rejected() -> Checked {
    let mut focus = core()?;
    accept_all(
        &mut focus,
        [register_session(3), register_session(5), close(5)],
    )?;
    let before = focus.clone();
    // The key of an open session, of a closed one, and a lower key never
    // used.
    for key in [3, 5, 4, 0] {
        assert_eq!(
            focus.step(register_session(key)),
            Outcome::Rejected(Rejection::SessionKeyNotGreater),
            "{key}"
        );
        assert_eq!(focus, before);
    }
    assert_eq!(focus.step(register_session(6)), Outcome::Accepted(vec![]));
    Ok(())
}

#[test]
fn a_view_key_not_greater_than_every_earlier_one_is_rejected() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [register_view(5, 1), destroy(5)])?;
    let before = focus.clone();
    // The key of a live view, of a destroyed one, and a lower key never
    // used.
    for key in [1, 5, 4] {
        assert_eq!(
            focus.step(register_view(key, 2)),
            Outcome::Rejected(Rejection::ViewKeyNotGreater),
            "{key}"
        );
        assert_eq!(focus, before);
    }
    assert_eq!(focus.step(register_view(6, 2)), Outcome::Accepted(vec![]));
    Ok(())
}

#[test]
fn a_view_of_a_session_that_is_not_open_is_rejected() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [close(2)])?;
    let before = focus.clone();
    // Session 2 has closed, and session 3 never registered.
    for owner in [2, 3] {
        assert_eq!(
            focus.step(register_view(7, owner)),
            Outcome::Rejected(Rejection::UnknownSession)
        );
        assert_eq!(focus, before);
    }
    // A rejected registration does not use its key.
    assert_eq!(focus.step(register_view(7, 1)), Outcome::Accepted(vec![]));
    Ok(())
}

#[test]
fn a_session_beyond_the_limit_is_rejected_until_one_closes() -> Checked {
    let limits = Limits {
        sessions: 2,
        ..LIMITS
    };
    let mut focus = build(EPOCH, 0, &RESERVED, limits)?;
    accept_all(&mut focus, [register_session(1), register_session(2)])?;
    let before = focus.clone();
    // The key is checked before the limit.
    assert_eq!(
        focus.step(register_session(2)),
        Outcome::Rejected(Rejection::SessionKeyNotGreater)
    );
    assert_eq!(focus, before);
    assert_eq!(
        focus.step(register_session(3)),
        Outcome::Rejected(Rejection::SessionsFull)
    );
    assert_eq!(focus, before);
    accept_all(&mut focus, [close(1)])?;
    assert_eq!(focus.step(register_session(3)), Outcome::Accepted(vec![]));
    Ok(())
}

#[test]
fn a_view_beyond_the_limit_is_rejected_until_one_goes() -> Checked {
    let limits = Limits { views: 3, ..LIMITS };
    let mut focus = build(EPOCH, 0, &RESERVED, limits)?;
    accept_all(
        &mut focus,
        [
            register_session(1),
            register_session(2),
            register_view(1, 1),
            register_view(2, 2),
            register_view(3, 2),
        ],
    )?;
    let before = focus.clone();
    // Over all sessions.
    for owner in [1, 2] {
        assert_eq!(
            focus.step(register_view(4, owner)),
            Outcome::Rejected(Rejection::ViewsFull)
        );
        assert_eq!(focus, before);
    }
    // The key is checked first, then the session, then the limit.
    assert_eq!(
        focus.step(register_view(3, 9)),
        Outcome::Rejected(Rejection::ViewKeyNotGreater)
    );
    assert_eq!(focus, before);
    assert_eq!(
        focus.step(register_view(4, 9)),
        Outcome::Rejected(Rejection::UnknownSession)
    );
    assert_eq!(focus, before);
    accept_all(&mut focus, [close(2)])?;
    assert_eq!(focus.step(register_view(4, 1)), Outcome::Accepted(vec![]));
    Ok(())
}

#[test]
fn destroying_a_view_that_is_not_registered_is_rejected() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [destroy(2)])?;
    let before = focus.clone();
    for key in [2, 3] {
        assert_eq!(
            focus.step(destroy(key)),
            Outcome::Rejected(Rejection::UnknownView)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn closing_a_session_that_is_not_open_is_rejected() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [close(2)])?;
    let before = focus.clone();
    for key in [2, 3] {
        assert_eq!(
            focus.step(close(key)),
            Outcome::Rejected(Rejection::UnknownSession)
        );
        assert_eq!(focus, before);
    }
    Ok(())
}

#[test]
fn closing_a_session_removes_its_views_and_keeps_the_others() -> Checked {
    let mut focus = two_sessions()?;
    accept_all(&mut focus, [register_view(3, 1), register_view(4, 2)])?;
    assert_eq!(focus.step(close(1)), Outcome::Accepted(vec![]));
    assert_eq!(
        focus.views().collect::<Vec<_>>(),
        [(view(2), session(2)), (view(4), session(2))]
    );
    assert_eq!(focus.sessions().collect::<Vec<_>>(), [session(2)]);
    // A session without views closes too.
    accept_all(&mut focus, [register_session(3)])?;
    assert_eq!(focus.step(close(3)), Outcome::Accepted(vec![]));
    assert!(!focus.is_open(session(3)));
    Ok(())
}
