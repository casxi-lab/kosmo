//! Destroying a view and closing a session: the views leave their stacking
//! orders, the scene, occlusion and hit tests without a trace, and later
//! decisions about them are rejected.

mod support;

use kosmo_scene::{Layer, Limits, Outcome, Point, Rect, Rejection};
use support::{
    Checked, FULL, OUTPUT, SECOND, SECOND_SIZE, SIZE, accept_all, app, close, destroy,
    keys_in_order, keys_in_scene, one_output, order, order_on, place, place_on, session, shell,
    three_reordered, tree, view,
};

#[test]
fn a_destroyed_view_and_the_views_of_a_closed_session_leave_the_scene_and_hit_tests() -> Checked {
    let mut tree = one_output()?;
    let point = Point::new(10, 10);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            app(3, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, FULL),
            place(3, Layer::Application, FULL),
        ],
    )?;
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(3)));

    assert_eq!(tree.step(destroy(3)), Outcome::Accepted);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2]);
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(2)));
    assert_eq!(tree.view(view(3)), None);
    // The destroyed view has left the stacking order too, before any
    // session closes: an order that names it is rejected, and one of the
    // views that remain is accepted.
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1, 2]);
    let before = tree.clone();
    for views in [&[1, 2, 3][..], &[3, 1], &[2, 3]] {
        assert_eq!(
            tree.step(order(Layer::Application, views)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{views:?}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(
        tree.step(order(Layer::Application, &[2, 1])),
        Outcome::Accepted
    );
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 1]);
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(1)));

    // Session 2 now has only view 2 left. It goes back on top, so that its
    // close shows in the hit test.
    assert_eq!(
        tree.step(order(Layer::Application, &[1, 2])),
        Outcome::Accepted
    );
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(2)));
    assert_eq!(tree.step(close(2)), Outcome::Accepted);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1]);
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(1)));
    assert_eq!(tree.view(view(2)), None);
    assert_eq!(tree.session_view_count(session(2)), 0);
    let before = tree.clone();
    assert_eq!(
        tree.step(order(Layer::Application, &[2, 1])),
        Outcome::Rejected(Rejection::NotAPermutation)
    );
    assert_eq!(tree, before);
    assert_eq!(
        tree.step(order(Layer::Application, &[1])),
        Outcome::Accepted
    );
    Ok(())
}

#[test]
fn placing_a_destroyed_view_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            place(1, Layer::Application, FULL),
            destroy(1),
        ],
    )?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(1, Layer::Application, FULL)),
        Outcome::Rejected(Rejection::UnknownView)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn every_decision_about_a_destroyed_view_or_a_view_of_a_closed_session_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            app(3, 3),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, FULL),
            place(3, Layer::Application, FULL),
            destroy(1),
            close(2),
        ],
    )?;
    let before = tree.clone();
    for key in [1, 2] {
        for (input, reason) in [
            (place(key, Layer::Application, FULL), Rejection::UnknownView),
            (destroy(key), Rejection::UnknownView),
            (
                order(Layer::Application, &[key, 3]),
                Rejection::NotAPermutation,
            ),
            (
                order(Layer::Application, &[key]),
                Rejection::NotAPermutation,
            ),
        ] {
            assert_eq!(tree.step(input), Outcome::Rejected(reason), "view {key}");
            assert_eq!(tree, before);
        }
        assert_eq!(tree.is_occluded(view(key), Point::new(0, 0)), None);
    }
    assert_eq!(
        tree.step(order(Layer::Application, &[3])),
        Outcome::Accepted
    );
    Ok(())
}

#[test]
fn destroying_a_view_keeps_the_order_of_the_views_that_remain() -> Checked {
    let mut tree = three_reordered()?;
    accept_all(&mut tree, [destroy(2)])?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [3, 1]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [3, 1]);
    Ok(())
}

#[test]
fn closing_a_session_keeps_the_order_of_the_views_that_remain() -> Checked {
    let mut tree = three_reordered()?;
    // Session 3 has the view in the middle.
    accept_all(&mut tree, [close(3)])?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [2, 1]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 1]);
    Ok(())
}

#[test]
fn destroying_an_unknown_view_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    for key in [0, 2, u64::MAX] {
        assert_eq!(
            tree.step(destroy(key)),
            Outcome::Rejected(Rejection::UnknownView)
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn a_view_that_was_never_placed_can_be_destroyed() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [app(1, 1), app(2, 1), place(2, Layer::Application, FULL)],
    )?;
    assert_eq!(tree.step(destroy(1)), Outcome::Accepted);
    assert_eq!(tree.view(view(1)), None);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2]);
    assert_eq!(tree.view_count(), 1);
    Ok(())
}

#[test]
fn a_destroyed_view_no_longer_occludes_the_views_below_it() -> Checked {
    let mut tree = one_output()?;
    let point = Point::new(50, 50);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, Rect::new(0, 0, 100, 100)),
        ],
    )?;
    assert_eq!(tree.is_occluded(view(1), point), Some(true));
    assert_eq!(tree.step(destroy(2)), Outcome::Accepted);
    assert_eq!(tree.is_occluded(view(1), point), Some(false));
    assert_eq!(tree.is_occluded(view(2), point), None);
    Ok(())
}

#[test]
fn closing_a_session_removes_its_views_on_every_layer_and_output_and_keeps_the_others() -> Checked {
    let limits = Limits {
        views: 16,
        views_per_session: 8,
    };
    let mut tree = tree(&[SIZE, SECOND_SIZE], limits)?;
    let rect = Rect::new(0, 0, 100, 100);
    // Session 1 has views in both layers of both outputs and one that is
    // not placed; session 2 has views between them.
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            app(3, 1),
            shell(4, 1),
            shell(5, 2),
            shell(6, 1),
            app(7, 1),
            app(8, 2),
            place(1, Layer::Application, rect),
            place(2, Layer::Application, rect),
            place(3, Layer::Application, rect),
            place(4, Layer::Shell, rect),
            place(5, Layer::Shell, rect),
            place_on(6, SECOND, Layer::Shell, rect),
            place_on(7, SECOND, Layer::Application, rect),
            place_on(8, SECOND, Layer::Application, rect),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3, 4, 5]);
    assert_eq!(keys_in_scene(&tree, SECOND), [7, 8, 6]);
    accept_all(&mut tree, [app(9, 1)])?;

    assert_eq!(tree.step(close(1)), Outcome::Accepted);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 5]);
    assert_eq!(keys_in_scene(&tree, SECOND), [8]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Shell), [5]);
    assert_eq!(
        keys_in_order(&tree, SECOND, Layer::Shell),
        Vec::<u64>::new()
    );
    for key in [1, 3, 4, 6, 7, 9] {
        assert_eq!(tree.view(view(key)), None, "view {key}");
    }
    assert_eq!(tree.view_count(), 3);
    assert_eq!(tree.session_view_count(session(1)), 0);
    assert_eq!(tree.hit_test(OUTPUT, Point::new(0, 0)), Some(view(5)));
    assert_eq!(tree.hit_test(SECOND, Point::new(0, 0)), Some(view(8)));
    // The remaining orders take only the remaining views.
    accept_all(
        &mut tree,
        [
            order(Layer::Application, &[2]),
            order_on(SECOND, Layer::Application, &[8]),
        ],
    )?;
    Ok(())
}

#[test]
fn closing_a_session_without_views_is_accepted_and_changes_nothing() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), place(1, Layer::Application, FULL)])?;
    let before = tree.clone();
    for key in [0, 2, u64::MAX] {
        assert_eq!(tree.step(close(key)), Outcome::Accepted);
        assert_eq!(tree, before);
    }
    // Closing the same session twice: the second close finds no view.
    assert_eq!(tree.step(close(1)), Outcome::Accepted);
    let closed = tree.clone();
    assert_eq!(tree.step(close(1)), Outcome::Accepted);
    assert_eq!(tree, closed);
    assert_eq!(tree.view_count(), 0);
    Ok(())
}
