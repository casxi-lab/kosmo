//! Placement decisions: the layer of each kind of view, rectangles that
//! are not empty and lie inside their output, and where a placed view goes
//! in the stacking order.

mod support;

use kosmo_scene::{Layer, Limits, Outcome, OutputKey, Placement, Rect, Rejection, Size};
use support::{
    Checked, FULL, OUTPUT, SECOND, accept_all, app, destroy, keys_in_order, keys_in_scene,
    one_output, place, place_on, scene, shell, three_reordered, tree, two_outputs, view,
};

#[test]
fn an_application_view_is_placed_in_the_application_layer() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let rect = Rect::new(10, 20, 300, 200);
    assert_eq!(
        tree.step(place(1, Layer::Application, rect)),
        Outcome::Accepted
    );
    assert_eq!(
        tree.view(view(1)).and_then(|view| view.placement),
        Some(Placement {
            output: OUTPUT,
            layer: Layer::Application,
            rect,
        })
    );
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1]);
    Ok(())
}

#[test]
fn an_application_view_in_the_shell_layer_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(1, Layer::Shell, FULL)),
        Outcome::Rejected(Rejection::LayerNotAllowed)
    );
    assert_eq!(tree, before);
    assert_eq!(tree.view(view(1)).and_then(|view| view.placement), None);
    Ok(())
}

#[test]
fn a_shell_view_in_the_application_layer_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [shell(1, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(1, Layer::Application, FULL)),
        Outcome::Rejected(Rejection::LayerNotAllowed)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn a_rect_that_ends_at_the_right_and_bottom_edges_of_the_output_is_accepted() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), app(2, 1)])?;
    // The output is 800 by 480 pixels: the last column is 799, the last row
    // 479.
    let corner = Rect::new(700, 400, 100, 80);
    assert_eq!(
        tree.step(place(1, Layer::Application, corner)),
        Outcome::Accepted
    );
    assert_eq!(
        tree.step(place(2, Layer::Application, FULL)),
        Outcome::Accepted
    );
    let rects: Vec<Rect> = tree.scene(OUTPUT).map(|placed| placed.rect).collect();
    assert_eq!(rects, [corner, FULL]);
    Ok(())
}

#[test]
fn a_rect_one_pixel_beyond_the_output_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    for rect in [
        Rect::new(700, 400, 101, 80),
        Rect::new(700, 400, 100, 81),
        Rect::new(0, 0, 801, 480),
        Rect::new(0, 0, 800, 481),
    ] {
        assert_eq!(
            tree.step(place(1, Layer::Application, rect)),
            Outcome::Rejected(Rejection::OutsideOutput),
            "{rect:?}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(scene(&tree, OUTPUT), []);
    Ok(())
}

#[test]
fn a_rect_of_zero_width_or_height_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), place(1, Layer::Application, FULL)])?;
    let before = tree.clone();
    for rect in [
        Rect::new(10, 10, 0, 10),
        Rect::new(10, 10, 10, 0),
        Rect::new(0, 0, 0, 0),
        // Empty at the right edge, where a pixel would be outside.
        Rect::new(800, 0, 0, 480),
    ] {
        assert_eq!(
            tree.step(place(1, Layer::Application, rect)),
            Outcome::Rejected(Rejection::EmptyRect),
            "{rect:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn rects_near_the_largest_coordinate_are_judged_without_overflow() -> Checked {
    let side = u32::MAX;
    let limits = Limits {
        views: 4,
        views_per_session: 4,
    };
    let mut tree = tree(&[Size::new(800, 480), Size::new(side, side)], limits)?;
    let largest = OutputKey::new(1);
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    for rect in [
        Rect::new(side, side, side, side),
        Rect::new(1, 0, side, 1),
        Rect::new(0, 1, 1, side),
        Rect::new(side, 0, 1, 1),
    ] {
        for output in [OUTPUT, largest] {
            assert_eq!(
                tree.step(place_on(1, output, Layer::Application, rect)),
                Outcome::Rejected(Rejection::OutsideOutput),
                "{rect:?} on {output:?}"
            );
            assert_eq!(tree, before);
        }
    }
    for rect in [
        Rect::new(side - 1, side - 1, 1, 1),
        Rect::new(0, 0, side, side),
    ] {
        assert_eq!(
            tree.step(place_on(1, largest, Layer::Application, rect)),
            Outcome::Accepted,
            "{rect:?}"
        );
        assert_eq!(keys_in_scene(&tree, largest), [1]);
    }
    Ok(())
}

#[test]
fn a_rect_that_starts_outside_the_output_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    for rect in [Rect::new(800, 0, 1, 1), Rect::new(0, 480, 1, 1)] {
        assert_eq!(
            tree.step(place(1, Layer::Application, rect)),
            Outcome::Rejected(Rejection::OutsideOutput),
            "{rect:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn placing_again_in_the_same_layer_keeps_the_place_in_the_stacking_order() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 1),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, FULL),
            place(3, Layer::Application, FULL),
        ],
    )?;
    let moved = Rect::new(5, 5, 50, 50);
    assert_eq!(
        tree.step(place(1, Layer::Application, moved)),
        Outcome::Accepted
    );
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3]);
    assert_eq!(
        tree.view(view(1))
            .and_then(|view| view.placement)
            .map(|placement| placement.rect),
        Some(moved)
    );
    // The same placement once more changes nothing.
    let before = tree.clone();
    assert_eq!(
        tree.step(place(1, Layer::Application, moved)),
        Outcome::Accepted
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn placing_again_in_the_same_layer_keeps_a_place_in_the_middle_or_at_the_top() -> Checked {
    // Ordered 2, 3, 1 from the bottom: view 3 is in the middle and view 1
    // on top.
    let mut tree = three_reordered()?;
    let moved = Rect::new(5, 5, 50, 50);
    for key in [3, 1] {
        assert_eq!(
            tree.step(place(key, Layer::Application, moved)),
            Outcome::Accepted
        );
        assert_eq!(
            keys_in_order(&tree, OUTPUT, Layer::Application),
            [2, 3, 1],
            "view {key}"
        );
        assert_eq!(
            tree.view(view(key))
                .and_then(|view| view.placement)
                .map(|placement| placement.rect),
            Some(moved)
        );
    }
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 3, 1]);
    Ok(())
}

#[test]
fn moving_a_view_to_another_output_puts_it_on_top_there() -> Checked {
    let mut tree = two_outputs()?;
    let small = Rect::new(0, 0, 100, 100);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 1),
            place(1, Layer::Application, small),
            place(2, Layer::Application, small),
            place_on(3, SECOND, Layer::Application, small),
        ],
    )?;
    assert_eq!(
        tree.step(place_on(1, SECOND, Layer::Application, small)),
        Outcome::Accepted
    );
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2]);
    assert_eq!(keys_in_scene(&tree, SECOND), [3, 1]);
    // And back: on top of the first output.
    accept_all(
        &mut tree,
        [
            place(3, Layer::Application, small),
            place(1, Layer::Application, small),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 3, 1]);
    assert_eq!(keys_in_scene(&tree, SECOND), []);
    Ok(())
}

#[test]
fn moving_a_view_to_another_output_keeps_the_order_of_the_views_that_remain() -> Checked {
    let mut tree = three_reordered()?;
    let rect = Rect::new(0, 0, 100, 100);
    accept_all(&mut tree, [place_on(2, SECOND, Layer::Application, rect)])?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [3, 1]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [3, 1]);
    assert_eq!(keys_in_scene(&tree, SECOND), [2]);
    Ok(())
}

#[test]
fn a_rect_is_judged_against_the_output_it_is_placed_on() -> Checked {
    let mut tree = two_outputs()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    // Inside the first output of 800 by 480, outside the second of 640 by
    // 400.
    assert_eq!(
        tree.step(place_on(1, SECOND, Layer::Application, FULL)),
        Outcome::Rejected(Rejection::OutsideOutput)
    );
    assert_eq!(tree, before);
    assert_eq!(
        tree.step(place_on(
            1,
            SECOND,
            Layer::Application,
            Rect::new(0, 0, 640, 400)
        )),
        Outcome::Accepted
    );
    Ok(())
}

#[test]
fn placing_an_unknown_view_or_on_an_unknown_output_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), destroy(2)])?;
    let before = tree.clone();
    for (input, reason) in [
        (place(3, Layer::Application, FULL), Rejection::UnknownView),
        (place(2, Layer::Application, FULL), Rejection::UnknownView),
        (
            place_on(1, SECOND, Layer::Application, FULL),
            Rejection::UnknownOutput,
        ),
        (
            place_on(1, OutputKey::new(u64::MAX), Layer::Application, FULL),
            Rejection::UnknownOutput,
        ),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn the_reason_of_a_rejected_placement_follows_the_order_of_the_checks() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    let empty_outside = Rect::new(900, 900, 0, 0);
    for (input, reason) in [
        // Unknown view, unknown output, wrong layer and an empty rectangle.
        (
            place_on(2, SECOND, Layer::Trusted, empty_outside),
            Rejection::UnknownView,
        ),
        (
            place_on(1, SECOND, Layer::Trusted, empty_outside),
            Rejection::UnknownOutput,
        ),
        (
            place(1, Layer::Trusted, empty_outside),
            Rejection::LayerNotAllowed,
        ),
        (
            place(1, Layer::Application, empty_outside),
            Rejection::EmptyRect,
        ),
        (
            place(1, Layer::Application, Rect::new(900, 900, 1, 1)),
            Rejection::OutsideOutput,
        ),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    Ok(())
}
