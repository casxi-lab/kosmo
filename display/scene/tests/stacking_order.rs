//! Stacking-order decisions: a permutation of the views placed in one
//! layer of one output reorders them; any other order is rejected.

mod support;

use kosmo_scene::{Input, Layer, Outcome, OutputKey, Rect, Rejection, ViewKey};
use support::{
    Checked, FULL, OUTPUT, SECOND, accept_all, app, keys_in_order, keys_in_scene, one_output,
    order, order_on, place, place_on, shell, two_outputs, view,
};

/// Three application views placed in the order 1, 2, 3 and a shell view 4,
/// all on the first output, and an application view 5 that is not placed.
fn three_and_a_shell() -> Checked<kosmo_scene::ViewTree> {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 2),
            shell(4, 3),
            app(5, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, Rect::new(0, 0, 400, 480)),
            place(3, Layer::Application, Rect::new(400, 0, 400, 480)),
            place(4, Layer::Shell, Rect::new(0, 0, 800, 40)),
        ],
    )?;
    Ok(tree)
}

#[test]
fn a_permutation_of_a_layer_reorders_the_scene() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, FULL),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2]);
    assert_eq!(
        tree.step(order(Layer::Application, &[2, 1])),
        Outcome::Accepted
    );
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 1]);
    assert_eq!(
        tree.stacking_order(OUTPUT, Layer::Application),
        Some(&[view(2), view(1)][..])
    );
    assert_eq!(
        tree.hit_test(OUTPUT, kosmo_scene::Point::new(0, 0)),
        Some(view(1))
    );
    Ok(())
}

#[test]
fn a_stacking_order_that_leaves_out_a_placed_view_is_rejected() -> Checked {
    let mut tree = three_and_a_shell()?;
    let before = tree.clone();
    for views in [&[3, 1][..], &[1, 2][..], &[][..]] {
        assert_eq!(
            tree.step(order(Layer::Application, views)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{views:?}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3, 4]);
    Ok(())
}

#[test]
fn every_permutation_of_three_views_is_accepted_and_kept() -> Checked {
    let mut tree = three_and_a_shell()?;
    for views in [
        [1, 2, 3],
        [1, 3, 2],
        [2, 1, 3],
        [2, 3, 1],
        [3, 1, 2],
        [3, 2, 1],
    ] {
        assert_eq!(
            tree.step(order(Layer::Application, &views)),
            Outcome::Accepted
        );
        assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), views);
        // The shell view stays above all of them.
        assert_eq!(keys_in_scene(&tree, OUTPUT), [&views[..], &[4]].concat());
    }
    Ok(())
}

#[test]
fn stacking_orders_with_a_duplicate_an_extra_an_unknown_or_an_unplaced_view_are_rejected() -> Checked
{
    let mut tree = three_and_a_shell()?;
    let before = tree.clone();
    for views in [
        // A duplicate in place of a view, and a duplicate besides all.
        &[1, 1, 3][..],
        &[1, 2, 3, 3][..],
        // A view of another layer, besides all and in place of one.
        &[1, 2, 3, 4][..],
        &[1, 2, 4][..],
        // An unknown view, and a registered view that is not placed.
        &[1, 2, 3, 99][..],
        &[1, 2, 9][..],
        &[1, 2, 5][..],
        &[1, 2, 3, 5][..],
    ] {
        assert_eq!(
            tree.step(order(Layer::Application, views)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{views:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn a_stacking_order_of_the_same_layer_on_another_output_is_rejected() -> Checked {
    let mut tree = two_outputs()?;
    let rect = Rect::new(0, 0, 100, 100);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 2),
            place(1, Layer::Application, rect),
            place(2, Layer::Application, rect),
            place_on(3, SECOND, Layer::Application, rect),
        ],
    )?;
    let before = tree.clone();
    for (output, views) in [
        (SECOND, &[2, 1][..]),
        (SECOND, &[3, 1][..]),
        (OUTPUT, &[3, 1, 2][..]),
        (OUTPUT, &[3, 1][..]),
    ] {
        assert_eq!(
            tree.step(order_on(output, Layer::Application, views)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{views:?} on {output:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn a_stacking_order_for_an_unknown_output_is_rejected() -> Checked {
    let mut tree = three_and_a_shell()?;
    let before = tree.clone();
    for output in [SECOND, OutputKey::new(u64::MAX)] {
        assert_eq!(
            tree.step(order_on(output, Layer::Application, &[1, 2, 3])),
            Outcome::Rejected(Rejection::UnknownOutput)
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn the_current_order_is_accepted_and_changes_nothing() -> Checked {
    let mut tree = three_and_a_shell()?;
    let before = tree.clone();
    assert_eq!(
        tree.step(order(Layer::Application, &[1, 2, 3])),
        Outcome::Accepted
    );
    assert_eq!(tree.step(order(Layer::Shell, &[4])), Outcome::Accepted);
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn a_view_placed_after_a_reorder_goes_on_top_of_its_layer() -> Checked {
    let mut tree = three_and_a_shell()?;
    accept_all(
        &mut tree,
        [
            order(Layer::Application, &[3, 2, 1]),
            place(5, Layer::Application, FULL),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [3, 2, 1, 5, 4]);
    Ok(())
}

#[test]
fn a_long_order_is_rejected_and_changes_nothing() -> Checked {
    let mut tree = three_and_a_shell()?;
    let before = tree.clone();
    let long = Input::StackingOrder {
        output: OUTPUT,
        layer: Layer::Application,
        order: (0..100_000).map(ViewKey::new).collect(),
    };
    assert_eq!(
        tree.step(long),
        Outcome::Rejected(Rejection::NotAPermutation)
    );
    assert_eq!(tree, before);
    Ok(())
}
