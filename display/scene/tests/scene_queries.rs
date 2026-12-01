//! The read-only queries: the scene of an output, occlusion and hit tests,
//! which read only rectangles and the order and change nothing.

mod support;

use kosmo_scene::{Layer, Placed, Point, Rect, Size};
use support::{
    Checked, FULL, OUTPUT, SECOND, accept_all, app, keys_in_scene, one_output, place, place_on,
    scene, shell, two_outputs, view,
};

#[test]
fn the_scene_lists_placed_views_bottom_to_top_with_their_rects() -> Checked {
    let mut tree = one_output()?;
    let bar = Rect::new(0, 0, 800, 40);
    let lower = Rect::new(0, 0, 400, 300);
    let upper = Rect::new(200, 100, 600, 380);
    // The order of the scene is neither the order of the keys nor the
    // order of the placements: the shell view, with the lowest key, is
    // placed first and is on top, and the application view with the
    // greater key is placed before the other one and is below it.
    accept_all(
        &mut tree,
        [
            shell(1, 1),
            app(2, 2),
            app(3, 3),
            place(1, Layer::Shell, bar),
            place(3, Layer::Application, lower),
            place(2, Layer::Application, upper),
        ],
    )?;
    assert_eq!(
        scene(&tree, OUTPUT),
        [
            Placed {
                view: view(3),
                layer: Layer::Application,
                rect: lower,
            },
            Placed {
                view: view(2),
                layer: Layer::Application,
                rect: upper,
            },
            Placed {
                view: view(1),
                layer: Layer::Shell,
                rect: bar,
            },
        ]
    );
    Ok(())
}

#[test]
fn a_registered_view_that_is_not_placed_is_not_in_the_scene() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            shell(3, 2),
            place(2, Layer::Application, FULL),
        ],
    )?;
    let before = tree.clone();
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2]);
    for key in [1, 3] {
        assert!(tree.view(view(key)).is_some());
        assert!(tree.scene(OUTPUT).all(|placed| placed.view != view(key)));
        assert_eq!(tree.is_occluded(view(key), Point::new(0, 0)), None);
    }
    assert_eq!(tree.hit_test(OUTPUT, Point::new(0, 0)), Some(view(2)));
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn a_point_under_a_higher_view_is_occluded() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Application, Rect::new(100, 100, 200, 200)),
        ],
    )?;
    for point in [
        Point::new(100, 100),
        Point::new(299, 299),
        Point::new(150, 250),
    ] {
        assert_eq!(tree.is_occluded(view(1), point), Some(true), "{point:?}");
    }
    Ok(())
}

#[test]
fn a_point_covered_only_by_lower_views_or_by_none_is_not_occluded() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            place(1, Layer::Application, Rect::new(0, 0, 400, 480)),
            place(2, Layer::Application, Rect::new(200, 0, 400, 480)),
        ],
    )?;
    let before = tree.clone();
    // View 2 is the highest: below it is view 1 or nothing.
    for point in [
        Point::new(250, 10),
        Point::new(500, 10),
        Point::new(799, 479),
    ] {
        assert_eq!(tree.is_occluded(view(2), point), Some(false), "{point:?}");
    }
    // Where only view 1 is, and where no view is.
    for point in [Point::new(10, 10), Point::new(700, 10)] {
        assert_eq!(tree.is_occluded(view(1), point), Some(false), "{point:?}");
    }
    // At the left edge of view 2's rectangle, which starts at column 200.
    assert_eq!(tree.is_occluded(view(1), Point::new(199, 0)), Some(false));
    assert_eq!(tree.is_occluded(view(1), Point::new(200, 0)), Some(true));
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn a_hit_test_where_two_views_overlap_returns_the_upper_one() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            place(1, Layer::Application, Rect::new(0, 0, 400, 300)),
            place(2, Layer::Application, Rect::new(200, 100, 400, 300)),
        ],
    )?;
    let overlap = Point::new(300, 200);
    assert_eq!(tree.hit_test(OUTPUT, overlap), Some(view(2)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(100, 50)), Some(view(1)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(500, 350)), Some(view(2)));
    Ok(())
}

#[test]
fn a_hit_test_where_no_view_is_or_outside_the_output_finds_none() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            place(1, Layer::Application, Rect::new(0, 0, 400, 300)),
        ],
    )?;
    let before = tree.clone();
    for point in [
        Point::new(400, 0),
        Point::new(0, 300),
        Point::new(799, 479),
        Point::new(800, 0),
        Point::new(0, 480),
        Point::new(u32::MAX, u32::MAX),
    ] {
        assert_eq!(tree.hit_test(OUTPUT, point), None, "{point:?}");
    }
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn hit_tests_hold_the_left_and_top_edges_of_a_rect_and_not_the_right_and_bottom_ones() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            place(1, Layer::Application, Rect::new(10, 20, 30, 40)),
        ],
    )?;
    for (x, y, hit) in [
        (10, 20, true),
        (39, 59, true),
        (39, 20, true),
        (10, 59, true),
        (9, 20, false),
        (10, 19, false),
        (40, 20, false),
        (10, 60, false),
        (40, 60, false),
    ] {
        let found = tree.hit_test(OUTPUT, Point::new(x, y));
        assert_eq!(found == Some(view(1)), hit, "({x}, {y})");
    }
    Ok(())
}

#[test]
fn a_full_view_is_hit_at_the_last_pixel_of_the_output_and_not_beyond() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), place(1, Layer::Application, FULL)])?;
    assert_eq!(tree.hit_test(OUTPUT, Point::new(0, 0)), Some(view(1)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(799, 479)), Some(view(1)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(800, 479)), None);
    assert_eq!(tree.hit_test(OUTPUT, Point::new(799, 480)), None);
    Ok(())
}

#[test]
fn a_shell_view_is_hit_and_occludes_above_application_views() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            shell(1, 1),
            app(2, 2),
            place(1, Layer::Shell, Rect::new(0, 0, 800, 40)),
            place(2, Layer::Application, FULL),
        ],
    )?;
    assert_eq!(tree.hit_test(OUTPUT, Point::new(5, 39)), Some(view(1)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(5, 40)), Some(view(2)));
    assert_eq!(tree.is_occluded(view(2), Point::new(5, 39)), Some(true));
    assert_eq!(tree.is_occluded(view(2), Point::new(5, 40)), Some(false));
    assert_eq!(tree.is_occluded(view(1), Point::new(5, 5)), Some(false));
    Ok(())
}

#[test]
fn views_occlude_and_are_hit_only_on_their_own_output() -> Checked {
    let mut tree = two_outputs()?;
    let rect = Rect::new(0, 0, 100, 100);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 1),
            app(3, 1),
            place(1, Layer::Application, rect),
            place_on(2, SECOND, Layer::Application, rect),
        ],
    )?;
    let point = Point::new(50, 50);
    assert_eq!(tree.is_occluded(view(1), point), Some(false));
    assert_eq!(tree.is_occluded(view(2), point), Some(false));
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(1)));
    assert_eq!(tree.hit_test(SECOND, point), Some(view(2)));
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1]);
    assert_eq!(keys_in_scene(&tree, SECOND), [2]);
    // A higher view on the second output occludes the view below it there,
    // and still not the view on the first output.
    let small = Rect::new(40, 40, 20, 20);
    accept_all(&mut tree, [place_on(3, SECOND, Layer::Application, small)])?;
    assert_eq!(tree.is_occluded(view(2), point), Some(true));
    assert_eq!(tree.is_occluded(view(2), Point::new(10, 10)), Some(false));
    assert_eq!(tree.is_occluded(view(3), point), Some(false));
    assert_eq!(tree.is_occluded(view(1), point), Some(false));
    assert_eq!(tree.hit_test(SECOND, point), Some(view(3)));
    assert_eq!(tree.hit_test(OUTPUT, point), Some(view(1)));
    Ok(())
}

#[test]
fn an_unknown_output_has_an_empty_scene_and_no_hits() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), place(1, Layer::Application, FULL)])?;
    for output in [SECOND, kosmo_scene::OutputKey::new(u64::MAX)] {
        assert_eq!(tree.scene(output).count(), 0);
        assert_eq!(tree.hit_test(output, Point::new(0, 0)), None);
        assert_eq!(tree.stacking_order(output, Layer::Application), None);
        assert_eq!(tree.output_size(output), None);
    }
    assert_eq!(tree.output_size(OUTPUT), Some(Size::new(800, 480)));
    Ok(())
}

#[test]
fn the_same_tree_gives_the_same_scene() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            app(3, 1),
            place(3, Layer::Application, Rect::new(5, 5, 10, 10)),
            place(2, Layer::Shell, Rect::new(0, 0, 800, 40)),
            place(1, Layer::Application, FULL),
        ],
    )?;
    let copy = tree.clone();
    let first = scene(&tree, OUTPUT);
    assert_eq!(scene(&tree, OUTPUT), first);
    assert_eq!(scene(&copy, OUTPUT), first);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [3, 1, 2]);
    let reversed: Vec<Placed> = tree.scene(OUTPUT).rev().collect();
    assert_eq!(reversed, first.iter().rev().copied().collect::<Vec<_>>());
    Ok(())
}
