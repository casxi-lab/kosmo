//! Dynamic logical outputs: adding and removing outputs, deterministic view
//! migration to surviving outputs with reserved-area safe fitting, unplacing
//! transient popups on output removal, and maintaining an empty trusted layer
//! on every logical output.

mod support;

use kosmo_scene::{
    DEFAULT_MAX_OUTPUTS, Layer, Limits, Outcome, OutputConfig, OutputKey, Placement, Point, Rect,
    Rejection, Size, ViewTree,
};
use support::{
    Checked, LIMITS, OUTPUT, SECOND, SECOND_SIZE, SIZE, accept_all, add_output, app, keys_in_order,
    keys_in_scene, place, place_on, popup, remove_output, session, set_visible, shell,
    tree_with_config, view,
};

#[test]
fn add_output_with_monotonic_key_and_reserved_area_succeeds() -> Checked {
    let mut tree = tree_with_config(
        &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 800, 24)))],
        LIMITS,
        4,
    )?;
    let out1 = OutputKey::new(1);
    let out5 = OutputKey::new(5);
    let res1 = Rect::new(0, 0, 640, 20);
    accept_all(
        &mut tree,
        [
            add_output(out1, Size::new(640, 400), Some(res1)),
            add_output(out5, Size::new(320, 240), None),
        ],
    )?;
    let live: Vec<OutputKey> = tree.outputs().collect();
    assert_eq!(live, [OUTPUT, out1, out5]);
    assert_eq!(tree.output_count(), 3);
    assert_eq!(tree.output_size(out1), Some(Size::new(640, 400)));
    assert_eq!(tree.reserved_area(out1), Some(res1));
    assert_eq!(tree.reserved_area(out5), None);
    for out in [OUTPUT, out1, out5] {
        for layer in Layer::ALL {
            assert_eq!(tree.stacking_order(out, layer), Some(&[][..]));
        }
    }

    // Non-intersecting placement succeeds; Trusted and reserved-overlapping fail.
    accept_all(&mut tree, [app(1, 1)])?;
    assert_eq!(
        tree.step(place_on(
            1,
            out1,
            Layer::Application,
            Rect::new(0, 20, 200, 100)
        )),
        Outcome::Accepted
    );
    let before = tree.clone();
    assert_eq!(
        tree.step(place_on(
            1,
            out1,
            Layer::Trusted,
            Rect::new(0, 20, 200, 100)
        )),
        Outcome::Rejected(Rejection::LayerNotAllowed)
    );
    assert_eq!(tree, before);
    assert_eq!(
        tree.step(place_on(
            1,
            out1,
            Layer::Application,
            Rect::new(0, 19, 200, 100)
        )),
        Outcome::Rejected(Rejection::IntersectsReservedArea)
    );
    assert_eq!(tree, before);
    assert_eq!(tree.stacking_order(out1, Layer::Trusted), Some(&[][..]));
    Ok(())
}

#[test]
fn default_tree_uses_default_max_outputs_bound() -> Checked {
    assert_eq!(DEFAULT_MAX_OUTPUTS, 4);
    let mut tree = ViewTree::new(&[SIZE], LIMITS).map_err(|e| format!("{e:?}"))?;
    assert_eq!(tree.max_outputs(), DEFAULT_MAX_OUTPUTS);
    accept_all(
        &mut tree,
        [
            add_output(OutputKey::new(1), SECOND_SIZE, None),
            add_output(OutputKey::new(2), SECOND_SIZE, None),
            add_output(OutputKey::new(3), SECOND_SIZE, None),
        ],
    )?;
    assert_eq!(tree.output_count(), 4);
    let before = tree.clone();
    assert_eq!(
        tree.step(add_output(OutputKey::new(4), SECOND_SIZE, None)),
        Outcome::Rejected(Rejection::OutputsFull)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn add_output_rejects_invalid_key_capacity_size_or_reserved_area() -> Checked {
    let mut tree = tree_with_config(
        &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 800, 24)))],
        LIMITS,
        2,
    )?;
    let before = tree.clone();
    // Non-increasing output key, empty size, empty reserved, outside reserved.
    for (input, reason) in [
        (
            add_output(OUTPUT, Size::new(320, 240), None),
            Rejection::OutputKeyNotGreater,
        ),
        (
            add_output(OutputKey::new(1), Size::new(0, 240), None),
            Rejection::EmptyOutput,
        ),
        (
            add_output(OutputKey::new(1), Size::new(320, 0), None),
            Rejection::EmptyOutput,
        ),
        (
            add_output(
                OutputKey::new(1),
                Size::new(320, 240),
                Some(Rect::new(0, 0, 0, 20)),
            ),
            Rejection::EmptyRect,
        ),
        (
            add_output(
                OutputKey::new(1),
                Size::new(320, 240),
                Some(Rect::new(0, 0, 321, 20)),
            ),
            Rejection::OutsideOutput,
        ),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }

    // Add output 1 (the rejected AddOutput calls above with key 1 did not
    // consume key 1), reaching max_outputs == 2; further additions fail with
    // OutputsFull.
    let out1 = OutputKey::new(1);
    accept_all(&mut tree, [add_output(out1, SECOND_SIZE, None)])?;
    let full = tree.clone();
    assert_eq!(
        tree.step(add_output(OutputKey::new(2), Size::new(320, 240), None)),
        Outcome::Rejected(Rejection::OutputsFull)
    );
    assert_eq!(tree, full);
    // Key check runs before capacity check.
    assert_eq!(
        tree.step(add_output(out1, Size::new(320, 240), None)),
        Outcome::Rejected(Rejection::OutputKeyNotGreater)
    );
    assert_eq!(tree, full);

    // Removing output 1 frees capacity, yet its key 1 cannot be reused.
    accept_all(&mut tree, [remove_output(out1, None)])?;
    let after_remove = tree.clone();
    assert_eq!(
        tree.step(add_output(out1, SECOND_SIZE, None)),
        Outcome::Rejected(Rejection::OutputKeyNotGreater)
    );
    assert_eq!(tree, after_remove);
    // Strictly greater key 2 succeeds now that capacity is free (the rejected
    // OutputsFull call with key 2 did not consume key 2).
    assert_eq!(
        tree.step(add_output(OutputKey::new(2), SECOND_SIZE, None)),
        Outcome::Accepted
    );
    assert_eq!(tree.stacking_order(OUTPUT, Layer::Trusted), Some(&[][..]));
    assert_eq!(
        tree.stacking_order(OutputKey::new(2), Layer::Trusted),
        Some(&[][..])
    );
    Ok(())
}

#[test]
fn remove_secondary_output_migrates_views_to_lowest_surviving_output() -> Checked {
    let limits = Limits {
        views: 16,
        views_per_session: 8,
    };
    let mut tree = tree_with_config(
        &[
            OutputConfig::unreserved(SIZE),
            OutputConfig::unreserved(SECOND_SIZE),
        ],
        limits,
        4,
    )?;
    let r = Rect::new(10, 10, 200, 150);
    accept_all(
        &mut tree,
        [
            app(1, 1),   // stays on OUTPUT
            app(2, 1),   // on SECOND (lower)
            app(3, 1),   // on SECOND (higher)
            shell(4, 2), // stays on OUTPUT (Shell)
            shell(5, 2), // on SECOND (Shell, visible)
            shell(6, 2), // on SECOND (Shell, hidden)
            shell(7, 2), // on SECOND (Background)
            place(1, Layer::Application, r),
            place(4, Layer::Shell, r),
            place_on(2, SECOND, Layer::Application, r),
            place_on(3, SECOND, Layer::Application, r),
            place_on(5, SECOND, Layer::Shell, r),
            place_on(6, SECOND, Layer::Shell, r),
            place_on(7, SECOND, Layer::Background, r),
            set_visible(6, false),
        ],
    )?;

    assert_eq!(tree.step(remove_output(SECOND, None)), Outcome::Accepted);
    // Removed output returns None for size, stacking_order, and reserved_area.
    assert_eq!(tree.output_size(SECOND), None);
    assert_eq!(tree.stacking_order(SECOND, Layer::Application), None);
    assert_eq!(tree.reserved_area(SECOND), None);
    assert_eq!(tree.outputs().collect::<Vec<_>>(), [OUTPUT]);

    // Migrated views appended on top of each destination layer preserving order
    // and visibility flags.
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Background), [7]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1, 2, 3]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Shell), [4, 5, 6]);
    assert_eq!(tree.is_visible(view(5)), Some(true));
    assert_eq!(tree.is_visible(view(6)), Some(false));
    // Hidden shell view 6 stays omitted from scene.
    assert_eq!(keys_in_scene(&tree, OUTPUT), [7, 1, 2, 3, 4, 5]);
    assert_eq!(tree.stacking_order(OUTPUT, Layer::Trusted), Some(&[][..]));
    Ok(())
}

#[test]
fn remove_primary_output_migrates_to_explicit_or_default_lowest_target() -> Checked {
    let out2 = OutputKey::new(2);
    let r = Rect::new(0, 0, 200, 150);
    let configs = [
        OutputConfig::new(SIZE, Some(Rect::new(0, 456, 800, 24))),
        OutputConfig::new(SECOND_SIZE, Some(Rect::new(0, 380, 640, 20))),
        OutputConfig::new(Size::new(500, 400), Some(Rect::new(0, 380, 500, 20))),
    ];

    // Variant A: remove primary output 0 with explicit migrate_to = Some(2).
    let mut explicit = tree_with_config(&configs, LIMITS, 4)?;
    accept_all(
        &mut explicit,
        [
            app(1, 1),
            shell(2, 2),
            place(1, Layer::Application, r),
            place(2, Layer::Shell, r),
        ],
    )?;
    assert_eq!(
        explicit.step(remove_output(OUTPUT, Some(out2))),
        Outcome::Accepted
    );
    assert_eq!(explicit.output_size(OUTPUT), None);
    assert_eq!(keys_in_scene(&explicit, SECOND), []);
    assert_eq!(keys_in_scene(&explicit, out2), [1, 2]);
    assert_eq!(
        explicit.step(place(1, Layer::Application, r)),
        Outcome::Rejected(Rejection::UnknownOutput)
    );
    for (surviving, expected_reserved) in [
        (SECOND, Rect::new(0, 380, 640, 20)),
        (out2, Rect::new(0, 380, 500, 20)),
    ] {
        assert_eq!(
            explicit.stacking_order(surviving, Layer::Trusted),
            Some(&[][..])
        );
        assert_eq!(explicit.reserved_area(surviving), Some(expected_reserved));
    }

    // Variant B: remove primary output 0 with migrate_to = None -> lowest surviving (1).
    let mut default_target = tree_with_config(&configs, LIMITS, 4)?;
    accept_all(
        &mut default_target,
        [
            app(1, 1),
            shell(2, 2),
            place(1, Layer::Application, r),
            place(2, Layer::Shell, r),
        ],
    )?;
    assert_eq!(
        default_target.step(remove_output(OUTPUT, None)),
        Outcome::Accepted
    );
    assert_eq!(keys_in_scene(&default_target, SECOND), [1, 2]);
    assert_eq!(keys_in_scene(&default_target, out2), []);
    for (surviving, expected_reserved) in [
        (SECOND, Rect::new(0, 380, 640, 20)),
        (out2, Rect::new(0, 380, 500, 20)),
    ] {
        assert_eq!(
            default_target.stacking_order(surviving, Layer::Trusted),
            Some(&[][..])
        );
        assert_eq!(
            default_target.reserved_area(surviving),
            Some(expected_reserved)
        );
    }
    Ok(())
}

#[test]
fn remove_output_fits_oversized_or_conflicting_views_into_largest_safe_rect() -> Checked {
    // Destination is 320x240 with top reserved bar (0,0,320,24) -> safe rect
    // is (0,24,320,216).
    let dest_size = Size::new(320, 240);
    let dest_reserved = Rect::new(0, 0, 320, 24);
    let mut tree = tree_with_config(
        &[
            OutputConfig::unreserved(SIZE), // 800x480 (removed)
            OutputConfig::new(dest_size, Some(dest_reserved)),
        ],
        LIMITS,
        4,
    )?;
    accept_all(
        &mut tree,
        [
            app(1, 1),   // full 800x480 -> clamped to safe rect (0,24,320,216)
            shell(2, 2), // small bar (10,5,100,40) overlapping top reserved -> shifted to (10,24,100,40)
            app(3, 1),   // already fits safely at (20,50,100,80) -> kept unchanged
            place(1, Layer::Application, Rect::new(0, 0, 800, 480)),
            place(2, Layer::Shell, Rect::new(10, 5, 100, 40)),
            place(3, Layer::Application, Rect::new(20, 50, 100, 80)),
        ],
    )?;

    assert_eq!(tree.step(remove_output(OUTPUT, None)), Outcome::Accepted);
    assert_eq!(
        tree.view(view(1)).and_then(|v| v.placement),
        Some(Placement {
            output: SECOND,
            layer: Layer::Application,
            rect: Rect::new(0, 24, 320, 216),
        })
    );
    assert_eq!(
        tree.view(view(2)).and_then(|v| v.placement),
        Some(Placement {
            output: SECOND,
            layer: Layer::Shell,
            rect: Rect::new(10, 24, 100, 40),
        })
    );
    assert_eq!(
        tree.view(view(3)).and_then(|v| v.placement),
        Some(Placement {
            output: SECOND,
            layer: Layer::Application,
            rect: Rect::new(20, 50, 100, 80),
        })
    );
    // Zero intersection with reserved area, hit_test inside reserved is None.
    for placed in tree.scene(SECOND) {
        assert!(!placed.rect.intersects(dest_reserved));
        assert!(placed.rect.lies_inside(dest_size));
    }
    assert_eq!(tree.hit_test(SECOND, Point::new(50, 10)), None);
    assert_eq!(tree.stacking_order(SECOND, Layer::Trusted), Some(&[][..]));

    // Verify tie-breaking order (below > right > above > left) during migration.
    let tie_cases = [
        // Centered 20x20 in 100x100: all 4 strips have area 4000 -> below wins.
        (Rect::new(40, 40, 20, 20), Rect::new(0, 60, 100, 40)),
        // Reserved touches bottom: right/above/left tie at 4000 -> right wins.
        (Rect::new(40, 40, 20, 60), Rect::new(60, 0, 40, 100)),
        // Reserved touches bottom & right: above/left tie at 4000 -> above wins.
        (Rect::new(40, 40, 60, 60), Rect::new(0, 0, 100, 40)),
        // Only left strip remains -> left wins.
        (Rect::new(40, 0, 60, 100), Rect::new(0, 0, 40, 100)),
    ];
    for (res, expected_safe) in tie_cases {
        let mut tie_tree = tree_with_config(
            &[
                OutputConfig::unreserved(Size::new(200, 200)),
                OutputConfig::new(Size::new(100, 100), Some(res)),
            ],
            LIMITS,
            4,
        )?;
        accept_all(
            &mut tie_tree,
            [
                app(1, 1),
                place(1, Layer::Application, Rect::new(0, 0, 200, 200)),
                remove_output(OUTPUT, None),
            ],
        )?;
        assert_eq!(
            tie_tree
                .view(view(1))
                .and_then(|v| v.placement)
                .map(|p| p.rect),
            Some(expected_safe),
            "reserved {res:?}"
        );
    }
    Ok(())
}

#[test]
fn remove_output_unplaces_views_when_destination_is_fully_reserved() -> Checked {
    let full_res = Rect::new(0, 0, 320, 240);
    let mut tree = tree_with_config(
        &[
            OutputConfig::unreserved(SIZE),
            OutputConfig::new(Size::new(320, 240), Some(full_res)),
        ],
        LIMITS,
        4,
    )?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            place(1, Layer::Application, Rect::new(0, 0, 200, 100)),
            place(2, Layer::Shell, Rect::new(0, 0, 200, 40)),
        ],
    )?;

    assert_eq!(tree.step(remove_output(OUTPUT, None)), Outcome::Accepted);
    // Views remain registered and counted in quotas, yet cleanly unplaced.
    assert_eq!(tree.view_count(), 2);
    assert_eq!(tree.session_view_count(session(1)), 1);
    assert_eq!(tree.session_view_count(session(2)), 1);
    assert_eq!(tree.view(view(1)).and_then(|v| v.placement), None);
    assert_eq!(tree.view(view(2)).and_then(|v| v.placement), None);
    assert_eq!(keys_in_scene(&tree, SECOND), []);
    for layer in Layer::ALL {
        assert_eq!(tree.stacking_order(SECOND, layer), Some(&[][..]));
    }
    Ok(())
}

#[test]
fn remove_output_migrates_parent_and_unplaces_transient_popups() -> Checked {
    let mut tree = tree_with_config(
        &[
            OutputConfig::unreserved(SIZE),
            OutputConfig::new(Size::new(400, 300), Some(Rect::new(0, 0, 400, 20))),
        ],
        LIMITS,
        4,
    )?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            shell(4, 2), // Shell view in Overlay DOES migrate!
            place(1, Layer::Application, Rect::new(0, 0, 400, 300)),
            place(2, Layer::Overlay, Rect::new(20, 20, 100, 100)),
            place(3, Layer::Overlay, Rect::new(120, 30, 80, 60)),
            place(4, Layer::Overlay, Rect::new(10, 40, 100, 50)),
        ],
    )?;

    assert_eq!(tree.step(remove_output(OUTPUT, None)), Outcome::Accepted);
    // Parent app 1 and shell overlay 4 migrated cleanly; popups 2 and 3 unplaced.
    assert_eq!(
        tree.view(view(1)).and_then(|v| v.placement),
        Some(Placement {
            output: SECOND,
            layer: Layer::Application,
            rect: Rect::new(0, 20, 400, 280),
        })
    );
    assert_eq!(
        tree.view(view(4)).and_then(|v| v.placement),
        Some(Placement {
            output: SECOND,
            layer: Layer::Overlay,
            rect: Rect::new(10, 40, 100, 50),
        })
    );
    assert_eq!(tree.view(view(2)).and_then(|v| v.placement), None);
    assert_eq!(tree.view(view(3)).and_then(|v| v.placement), None);
    assert_eq!(tree.view_count(), 4);
    assert_eq!(keys_in_scene(&tree, SECOND), [1, 4]);
    assert_eq!(tree.stacking_order(SECOND, Layer::Trusted), Some(&[][..]));
    Ok(())
}

#[test]
fn remove_output_rejects_last_unknown_or_invalid_target() -> Checked {
    // Sole remaining output cannot be removed.
    let mut single = tree_with_config(
        &[OutputConfig::new(SIZE, Some(Rect::new(0, 0, 800, 24)))],
        LIMITS,
        4,
    )?;
    let single_before = single.clone();
    assert_eq!(
        single.step(remove_output(OUTPUT, None)),
        Outcome::Rejected(Rejection::LastOutputCannotBeRemoved)
    );
    assert_eq!(single, single_before);
    // Sole-output guard runs before migration-target validation.
    assert_eq!(
        single.step(remove_output(OUTPUT, Some(SECOND))),
        Outcome::Rejected(Rejection::LastOutputCannotBeRemoved)
    );
    assert_eq!(single, single_before);
    assert_eq!(
        single.step(remove_output(SECOND, None)),
        Outcome::Rejected(Rejection::UnknownOutput)
    );
    assert_eq!(single, single_before);
    assert_eq!(single.stacking_order(OUTPUT, Layer::Trusted), Some(&[][..]));

    // With two outputs, invalid migrate_to targets fail without mutation.
    let mut two = tree_with_config(
        &[
            OutputConfig::unreserved(SIZE),
            OutputConfig::unreserved(SECOND_SIZE),
        ],
        LIMITS,
        4,
    )?;
    let two_before = two.clone();
    for (input, reason) in [
        (
            remove_output(OutputKey::new(9), None),
            Rejection::UnknownOutput,
        ),
        (
            remove_output(SECOND, Some(SECOND)),
            Rejection::InvalidMigrationTarget,
        ),
        (
            remove_output(SECOND, Some(OutputKey::new(9))),
            Rejection::InvalidMigrationTarget,
        ),
    ] {
        assert_eq!(two.step(input), Outcome::Rejected(reason));
        assert_eq!(two, two_before);
    }

    // Removing SECOND twice rejects the second call as UnknownOutput.
    assert_eq!(two.step(remove_output(SECOND, None)), Outcome::Accepted);
    let after = two.clone();
    assert_eq!(
        two.step(remove_output(SECOND, None)),
        Outcome::Rejected(Rejection::UnknownOutput)
    );
    assert_eq!(two, after);
    Ok(())
}
