//! Registering views: keys that only grow, the view quota of each session
//! and the view limit of the tree.

mod support;

use kosmo_scene::{Layer, Limits, Outcome, Rejection, Size, View, ViewKind};
use support::{
    Checked, FULL, SIZE, accept_all, app, close, destroy, one_output, place, session, shell, tree,
    view,
};

#[test]
fn a_registered_view_reports_its_session_and_kind_and_is_not_placed() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 7), shell(2, 8)])?;
    assert_eq!(
        tree.view(view(1)),
        Some(View {
            session: session(7),
            kind: ViewKind::Application,
            placement: None,
        })
    );
    assert_eq!(
        tree.view(view(2)),
        Some(View {
            session: session(8),
            kind: ViewKind::Shell,
            placement: None,
        })
    );
    assert_eq!(tree.view_count(), 2);
    assert_eq!(tree.session_view_count(session(7)), 1);
    assert_eq!(tree.view(view(3)), None);
    Ok(())
}

#[test]
fn registering_the_key_of_a_destroyed_view_again_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [app(1, 1), place(1, Layer::Application, FULL), destroy(1)],
    )?;
    let before = tree.clone();
    for input in [app(1, 1), app(1, 2), shell(1, 1)] {
        assert_eq!(
            tree.step(input),
            Outcome::Rejected(Rejection::ViewKeyNotGreater)
        );
        assert_eq!(tree, before);
    }
    assert_eq!(tree.view(view(1)), None);
    Ok(())
}

#[test]
fn a_registration_that_fills_the_session_quota_is_accepted() -> Checked {
    let mut tree = one_output()?;
    // The quota is 4 views for each session. The view of session 2 does
    // not count toward the quota of session 1.
    accept_all(&mut tree, [app(1, 2), app(2, 1), app(3, 1), shell(4, 1)])?;
    assert_eq!(tree.step(app(5, 1)), Outcome::Accepted);
    assert_eq!(tree.session_view_count(session(1)), 4);
    assert_eq!(tree.session_view_count(session(2)), 1);
    assert_eq!(
        tree.view(view(5)).map(|view| view.session),
        Some(session(1))
    );
    Ok(())
}

#[test]
fn a_registration_beyond_the_session_quota_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), shell(3, 1), app(4, 1)])?;
    let before = tree.clone();
    for input in [app(5, 1), shell(5, 1)] {
        assert_eq!(
            tree.step(input),
            Outcome::Rejected(Rejection::SessionQuotaFull)
        );
        assert_eq!(tree, before);
    }
    assert_eq!(tree.session_view_count(session(1)), 4);
    Ok(())
}

#[test]
fn a_live_key_registered_again_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(app(1, 2)),
        Outcome::Rejected(Rejection::ViewKeyNotGreater)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn a_key_below_the_greatest_registered_key_is_rejected_even_if_never_used() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(0, 1), app(5, 1)])?;
    let before = tree.clone();
    for key in [1, 4, 5] {
        assert_eq!(
            tree.step(app(key, 2)),
            Outcome::Rejected(Rejection::ViewKeyNotGreater),
            "{key}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(tree.step(app(6, 2)), Outcome::Accepted);
    Ok(())
}

#[test]
fn after_the_largest_key_no_view_can_be_registered() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(u64::MAX, 1), destroy(u64::MAX)])?;
    let before = tree.clone();
    for key in [0, 1, u64::MAX - 1, u64::MAX] {
        assert_eq!(
            tree.step(app(key, 2)),
            Outcome::Rejected(Rejection::ViewKeyNotGreater),
            "{key}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn quotas_count_the_views_of_each_session_apart() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 1),
            app(4, 1),
            app(5, 2),
            app(6, 2),
            app(7, 2),
            app(8, 2),
        ],
    )?;
    let before = tree.clone();
    assert_eq!(
        tree.step(app(9, 1)),
        Outcome::Rejected(Rejection::SessionQuotaFull)
    );
    assert_eq!(tree, before);
    assert_eq!(tree.step(app(9, 3)), Outcome::Accepted);
    assert_eq!(tree.session_view_count(session(1)), 4);
    assert_eq!(tree.session_view_count(session(3)), 1);
    Ok(())
}

#[test]
fn the_view_limit_of_the_tree_is_a_rejection_of_its_own() -> Checked {
    let limits = Limits {
        views: 3,
        views_per_session: 2,
    };
    let mut tree = tree(&[SIZE], limits)?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), app(3, 2)])?;
    let before = tree.clone();
    assert_eq!(tree.step(app(4, 3)), Outcome::Rejected(Rejection::TreeFull));
    assert_eq!(tree, before);
    // The session quota is checked first.
    assert_eq!(
        tree.step(app(4, 1)),
        Outcome::Rejected(Rejection::SessionQuotaFull)
    );
    assert_eq!(tree, before);
    // A destroyed view makes room again.
    accept_all(&mut tree, [destroy(3), app(4, 3)])?;
    assert_eq!(tree.view_count(), 3);
    Ok(())
}

#[test]
fn destroying_a_view_frees_quota_and_closing_a_session_frees_the_tree() -> Checked {
    let limits = Limits {
        views: 4,
        views_per_session: 4,
    };
    let mut tree = tree(&[SIZE], limits)?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), app(3, 1), app(4, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(app(5, 1)),
        Outcome::Rejected(Rejection::SessionQuotaFull)
    );
    assert_eq!(tree, before);
    // The rejected registration did not use key 5.
    accept_all(&mut tree, [destroy(2), app(5, 1)])?;
    assert_eq!(tree.session_view_count(session(1)), 4);
    let before = tree.clone();
    assert_eq!(tree.step(app(6, 2)), Outcome::Rejected(Rejection::TreeFull));
    assert_eq!(tree, before);
    accept_all(&mut tree, [close(1), app(6, 2)])?;
    assert_eq!(tree.session_view_count(session(1)), 0);
    assert_eq!(tree.view_count(), 1);
    Ok(())
}

#[test]
fn a_rejected_registration_does_not_use_its_key() -> Checked {
    let limits = Limits {
        views: 2,
        views_per_session: 2,
    };
    let mut tree = tree(&[Size::new(10, 10)], limits)?;
    accept_all(&mut tree, [app(1, 1), app(2, 2)])?;
    let before = tree.clone();
    assert_eq!(tree.step(app(9, 3)), Outcome::Rejected(Rejection::TreeFull));
    assert_eq!(tree, before);
    accept_all(&mut tree, [destroy(1), app(9, 3)])?;
    assert_eq!(
        tree.view(view(9)).map(|view| view.session),
        Some(session(3))
    );
    Ok(())
}

#[test]
fn a_view_registered_for_the_key_of_a_closed_session_is_accepted() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), close(1)])?;
    assert_eq!(tree.session_view_count(session(1)), 0);
    // The tree does not remember closed sessions: keeping their keys apart
    // is up to the outer layer.
    assert_eq!(tree.step(app(3, 1)), Outcome::Accepted);
    assert_eq!(tree.session_view_count(session(1)), 1);
    assert_eq!(
        tree.view(view(3)).map(|view| view.session),
        Some(session(1))
    );
    Ok(())
}

#[test]
fn the_key_is_checked_before_the_quota_and_the_quota_before_the_limit() -> Checked {
    let limits = Limits {
        views: 2,
        views_per_session: 1,
    };
    let mut tree = tree(&[Size::new(10, 10)], limits)?;
    accept_all(&mut tree, [app(5, 1), app(6, 2)])?;
    let before = tree.clone();
    for (input, reason) in [
        (app(6, 1), Rejection::ViewKeyNotGreater),
        (app(7, 1), Rejection::SessionQuotaFull),
        (app(7, 3), Rejection::TreeFull),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    Ok(())
}
