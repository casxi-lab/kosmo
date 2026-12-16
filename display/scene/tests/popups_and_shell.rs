//! Overlay and popup placement constraints (parentage, same session, nesting
//! depth limit, overlay layer exclusivity, parent and root bounds, cascade
//! removal and unplacement) and shell visibility and role-checked layering.

mod support;

use kosmo_scene::{
    Input, Layer, Limits, MAX_POPUP_DEPTH, Outcome, OutputConfig, Point, Rect, Rejection,
    SessionKey, ViewKey, ViewKind,
};
use support::{
    Checked, FULL, LIMITS, OUTPUT, SECOND, SIZE, accept_all, app, close, destroy, keys_in_order,
    keys_in_scene, one_output, order, place, place_on, popup, session, set_shell_layer,
    set_visible, shell, tree, tree_with_config, two_outputs, view,
};

#[test]
fn register_popup_with_live_application_or_shell_parent_succeeds() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [app(1, 1), shell(2, 2), popup(3, 1, 1), popup(4, 2, 2)],
    )?;
    assert_eq!(tree.parent(view(1)), None);
    assert_eq!(tree.parent(view(2)), None);
    assert_eq!(tree.parent(view(3)), Some(view(1)));
    assert_eq!(tree.parent(view(4)), Some(view(2)));
    assert_eq!(tree.view(view(3)).map(|v| v.kind), Some(ViewKind::Popup));
    assert_eq!(tree.view(view(4)).map(|v| v.kind), Some(ViewKind::Popup));
    assert_eq!(tree.is_visible(view(3)), Some(true));
    Ok(())
}

#[test]
fn register_popup_via_plain_register_or_with_unknown_or_destroyed_parent_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), app(2, 1), destroy(2)])?;
    let before = tree.clone();
    // Plain Input::Register cannot create a Popup.
    assert_eq!(
        tree.step(Input::Register {
            view: view(3),
            session: session(1),
            kind: ViewKind::Popup,
        }),
        Outcome::Rejected(Rejection::MissingParent)
    );
    assert_eq!(tree, before);
    // RegisterPopup with unknown or destroyed parent is rejected.
    for parent in [2, 99] {
        assert_eq!(
            tree.step(popup(3, 1, parent)),
            Outcome::Rejected(Rejection::UnknownParent),
            "parent {parent}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn nested_same_session_popups_up_to_max_depth_succeed() -> Checked {
    assert_eq!(MAX_POPUP_DEPTH, 4);
    let limits = Limits {
        views: 16,
        views_per_session: 8,
    };
    let mut tree = tree(&[SIZE], limits)?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1), // depth 1
            popup(3, 1, 2), // depth 2
            popup(4, 1, 3), // depth 3
            popup(5, 1, 4), // depth 4 == MAX_POPUP_DEPTH
        ],
    )?;
    assert_eq!(tree.view_count(), 5);
    assert_eq!(tree.session_view_count(session(1)), 5);
    assert_eq!(tree.parent(view(5)), Some(view(4)));
    Ok(())
}

#[test]
fn popup_with_other_session_parent_or_depth_beyond_max_is_rejected() -> Checked {
    let limits = Limits {
        views: 7,
        views_per_session: 6,
    };
    let mut tree = tree(&[SIZE], limits)?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            popup(4, 1, 3),
            popup(5, 1, 4),
        ],
    )?;
    let before = tree.clone();

    // Non-increasing view key rejected before parent checks.
    assert_eq!(
        tree.step(popup(5, 1, 1)),
        Outcome::Rejected(Rejection::ViewKeyNotGreater)
    );
    assert_eq!(tree, before);

    // Different session owning parent -> ParentSessionMismatch.
    assert_eq!(
        tree.step(popup(6, 2, 1)),
        Outcome::Rejected(Rejection::ParentSessionMismatch)
    );
    assert_eq!(tree, before);

    // Depth 5 exceeds MAX_POPUP_DEPTH -> PopupDepthExceeded.
    assert_eq!(
        tree.step(popup(6, 1, 5)),
        Outcome::Rejected(Rejection::PopupDepthExceeded)
    );
    assert_eq!(tree, before);

    // Session quota still applies to RegisterPopup.
    accept_all(&mut tree, [popup(6, 1, 1)])?;
    let after_quota = tree.clone();
    assert_eq!(
        tree.step(popup(7, 1, 1)),
        Outcome::Rejected(Rejection::SessionQuotaFull)
    );
    assert_eq!(tree, after_quota);

    // Tree limit still applies to RegisterPopup.
    accept_all(&mut tree, [app(7, 2)])?;
    let after_full = tree.clone();
    assert_eq!(
        tree.step(popup(8, 2, 7)),
        Outcome::Rejected(Rejection::TreeFull)
    );
    assert_eq!(tree, after_full);
    Ok(())
}

#[test]
fn popup_placed_in_overlay_sits_above_application_and_shell_views() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            popup(3, 1, 1),
            place(1, Layer::Application, FULL),
            place(2, Layer::Shell, FULL),
            place(3, Layer::Overlay, Rect::new(50, 50, 100, 100)),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3]);
    assert_eq!(tree.hit_test(OUTPUT, Point::new(80, 80)), Some(view(3)));
    assert_eq!(tree.is_occluded(view(2), Point::new(80, 80)), Some(true));
    assert_eq!(tree.is_occluded(view(3), Point::new(80, 80)), Some(false));
    Ok(())
}

#[test]
fn popup_placed_outside_overlay_layer_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            place(1, Layer::Application, FULL),
        ],
    )?;
    let before = tree.clone();
    for layer in [
        Layer::Background,
        Layer::Application,
        Layer::Shell,
        Layer::Trusted,
    ] {
        assert_eq!(
            tree.step(place(2, layer, Rect::new(10, 10, 50, 50))),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "{layer:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn popup_placed_on_same_output_as_placed_visible_parent_succeeds() -> Checked {
    let mut tree = two_outputs()?;
    accept_all(
        &mut tree,
        [
            shell(1, 1),
            popup(2, 1, 1),
            place_on(1, SECOND, Layer::Shell, Rect::new(0, 0, 300, 200)),
            place_on(2, SECOND, Layer::Overlay, Rect::new(20, 20, 100, 80)),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, SECOND), [1, 2]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), []);
    Ok(())
}

#[test]
fn popup_with_unplaced_hidden_or_other_output_parent_is_rejected() -> Checked {
    let mut tree = two_outputs()?;
    accept_all(&mut tree, [shell(1, 1), popup(2, 1, 1)])?;

    // Unplaced parent -> ParentNotPlaced.
    let before = tree.clone();
    assert_eq!(
        tree.step(place(2, Layer::Overlay, Rect::new(10, 10, 50, 50))),
        Outcome::Rejected(Rejection::ParentNotPlaced)
    );
    assert_eq!(tree, before);

    // Place parent on OUTPUT, then hide it -> ParentNotPlaced.
    accept_all(
        &mut tree,
        [
            place(1, Layer::Shell, Rect::new(0, 0, 400, 300)),
            set_visible(1, false),
        ],
    )?;
    let hidden = tree.clone();
    assert_eq!(
        tree.step(place(2, Layer::Overlay, Rect::new(10, 10, 50, 50))),
        Outcome::Rejected(Rejection::ParentNotPlaced)
    );
    assert_eq!(tree, hidden);

    // Re-show parent on OUTPUT, attempt to place popup on SECOND -> ParentOutputMismatch.
    accept_all(&mut tree, [set_visible(1, true)])?;
    let shown = tree.clone();
    assert_eq!(
        tree.step(place_on(
            2,
            SECOND,
            Layer::Overlay,
            Rect::new(10, 10, 50, 50)
        )),
        Outcome::Rejected(Rejection::ParentOutputMismatch)
    );
    assert_eq!(tree, shown);
    Ok(())
}

#[test]
fn direct_popup_inside_parent_and_submenu_touching_parent_inside_root_succeed() -> Checked {
    let limits = Limits {
        views: 16,
        views_per_session: 8,
    };
    let mut tree = tree(&[SIZE], limits)?;
    let root_rect = Rect::new(100, 50, 500, 350); // x: [100, 600), y: [50, 400)
    let menu1 = Rect::new(150, 100, 100, 120); // x: [150, 250), y: [100, 220)
    let sub_right = Rect::new(250, 120, 80, 100); // touches right edge of menu1, inside root
    let sub_bottom = Rect::new(250, 220, 80, 60); // touches bottom edge of sub_right, inside root
    let sub_overlap = Rect::new(280, 240, 100, 80); // overlaps sub_bottom, inside root

    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            popup(4, 1, 3),
            popup(5, 1, 4),
            place(1, Layer::Application, root_rect),
            place(2, Layer::Overlay, menu1),
            place(3, Layer::Overlay, sub_right),
            place(4, Layer::Overlay, sub_bottom),
            place(5, Layer::Overlay, sub_overlap),
        ],
    )?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [2, 3, 4, 5]);

    // Also test left-edge and top-edge touching submenus.
    accept_all(
        &mut tree,
        [
            place(3, Layer::Overlay, Rect::new(100, 110, 50, 50)), // touches left edge of menu1
            place(3, Layer::Overlay, Rect::new(160, 50, 50, 50)),  // touches top edge of menu1
        ],
    )?;
    Ok(())
}

#[test]
fn direct_popup_beyond_parent_or_detached_submenu_is_rejected() -> Checked {
    let reserved = Rect::new(0, 0, 800, 20);
    let mut tree = tree_with_config(&[OutputConfig::new(SIZE, Some(reserved))], LIMITS, 4)?;
    let root_rect = Rect::new(100, 50, 400, 300); // x: [100, 500), y: [50, 350)
    let menu1 = Rect::new(200, 100, 100, 100); // x: [200, 300), y: [100, 200)
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            place(1, Layer::Application, root_rect),
        ],
    )?;

    // Direct popup extending 1 px beyond each side of parent -> OutsideParentBounds.
    let before = tree.clone();
    for bad in [
        Rect::new(99, 50, 50, 50),   // 1 px left of root
        Rect::new(100, 49, 50, 50),  // 1 px above root
        Rect::new(451, 50, 50, 50),  // 1 px right of root
        Rect::new(100, 301, 50, 50), // 1 px below root
    ] {
        assert_eq!(
            tree.step(place(2, Layer::Overlay, bad)),
            Outcome::Rejected(Rejection::OutsideParentBounds),
            "direct {bad:?}"
        );
        assert_eq!(tree, before);
    }

    // Check order: EmptyRect -> OutsideOutput -> IntersectsReservedArea -> OutsideParentBounds.
    for (bad, reason) in [
        (Rect::new(900, 0, 0, 10), Rejection::EmptyRect),
        (Rect::new(790, 0, 20, 10), Rejection::OutsideOutput),
        (Rect::new(0, 10, 50, 20), Rejection::IntersectsReservedArea),
        (Rect::new(0, 30, 50, 20), Rejection::OutsideParentBounds),
    ] {
        assert_eq!(
            tree.step(place(2, Layer::Overlay, bad)),
            Outcome::Rejected(reason)
        );
        assert_eq!(tree, before);
    }

    // Place menu1, then test submenu rejections.
    accept_all(&mut tree, [place(2, Layer::Overlay, menu1)])?;
    let after_m1 = tree.clone();
    for bad_sub in [
        Rect::new(301, 120, 50, 50),  // detached by 1 px right
        Rect::new(149, 120, 50, 50),  // detached by 1 px left
        Rect::new(220, 201, 50, 50),  // detached by 1 px below
        Rect::new(300, 200, 50, 50),  // corner-only touching (no shared edge)
        Rect::new(300, 120, 201, 50), // touches menu1 but extends 1 px past root right (500)
    ] {
        assert_eq!(
            tree.step(place(3, Layer::Overlay, bad_sub)),
            Outcome::Rejected(Rejection::OutsideParentBounds),
            "submenu {bad_sub:?}"
        );
        assert_eq!(tree, after_m1);
    }
    Ok(())
}

#[test]
fn destroying_parent_or_closing_session_cascade_removes_popups_and_reclaims_quota() -> Checked {
    let limits = Limits {
        views: 4,
        views_per_session: 4,
    };
    let mut tree = tree(&[SIZE], limits)?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            popup(4, 1, 3),
            place(1, Layer::Application, Rect::new(0, 0, 400, 300)),
            place(2, Layer::Overlay, Rect::new(10, 10, 100, 100)),
            place(3, Layer::Overlay, Rect::new(110, 20, 80, 80)),
            place(4, Layer::Overlay, Rect::new(190, 30, 80, 60)),
        ],
    )?;
    assert_eq!(tree.view_count(), 4);
    assert_eq!(tree.session_view_count(session(1)), 4);

    // Destroying root view 1 removes 1, 2, 3, and 4 and frees the full quota.
    assert_eq!(tree.step(destroy(1)), Outcome::Accepted);
    assert_eq!(tree.view_count(), 0);
    assert_eq!(tree.session_view_count(session(1)), 0);
    assert_eq!(keys_in_scene(&tree, OUTPUT), []);
    for k in 1..=4 {
        assert_eq!(tree.view(view(k)), None);
    }

    // Re-registering within reclaimed quota succeeds, then CloseSession cleans all.
    accept_all(
        &mut tree,
        [
            app(5, 1),
            popup(6, 1, 5),
            place(5, Layer::Application, FULL),
            place(6, Layer::Overlay, Rect::new(0, 0, 50, 50)),
        ],
    )?;
    assert_eq!(tree.step(close(1)), Outcome::Accepted);
    assert_eq!(tree.view_count(), 0);
    assert_eq!(keys_in_scene(&tree, OUTPUT), []);
    Ok(())
}

#[test]
fn moving_or_resizing_parent_cascade_unplaces_invalid_descendant_popups() -> Checked {
    let mut tree = two_outputs()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            popup(3, 1, 2),
            place(1, Layer::Application, Rect::new(0, 0, 400, 300)),
            place(2, Layer::Overlay, Rect::new(50, 50, 100, 100)), // x:[50,150)
            place(3, Layer::Overlay, Rect::new(150, 60, 100, 80)), // x:[150,250)
        ],
    )?;

    // Shrink root to x:[0, 200): popup 2 stays inside root, popup 3 exceeds
    // root -> only popup 3 is cascade-unplaced.
    assert_eq!(
        tree.step(place(1, Layer::Application, Rect::new(0, 0, 200, 300))),
        Outcome::Accepted
    );
    assert!(tree.view(view(2)).and_then(|v| v.placement).is_some());
    assert_eq!(tree.view(view(3)).and_then(|v| v.placement), None);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [2]);

    // Re-place popup 3 inside [0,200), then resize popup 2 away from popup 3
    // -> popup 3 becomes detached and is cascade-unplaced.
    accept_all(
        &mut tree,
        [
            place(3, Layer::Overlay, Rect::new(150, 60, 50, 80)),
            place(2, Layer::Overlay, Rect::new(50, 50, 80, 100)), // right=130, detached from 150
        ],
    )?;
    assert!(tree.view(view(2)).and_then(|v| v.placement).is_some());
    assert_eq!(tree.view(view(3)).and_then(|v| v.placement), None);

    // Re-place popup 3 touching popup 2, then move root to SECOND -> both 2
    // and 3 are cascade-unplaced while staying registered.
    accept_all(
        &mut tree,
        [
            place(3, Layer::Overlay, Rect::new(130, 60, 50, 80)),
            place_on(1, SECOND, Layer::Application, Rect::new(0, 0, 300, 200)),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), []);
    assert_eq!(keys_in_scene(&tree, SECOND), [1]);
    assert_eq!(tree.view(view(2)).and_then(|v| v.placement), None);
    assert_eq!(tree.view(view(3)).and_then(|v| v.placement), None);
    assert_eq!(tree.view_count(), 3);
    Ok(())
}

#[test]
fn inputs_naming_cascade_removed_popup_are_rejected_as_unknown() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [app(1, 1), popup(2, 1, 1), popup(3, 1, 2), destroy(1)],
    )?;
    let before = tree.clone();
    for victim in [2, 3] {
        for input in [
            place(victim, Layer::Overlay, Rect::new(0, 0, 50, 50)),
            destroy(victim),
            set_visible(victim, false),
            set_shell_layer(victim, Layer::Overlay),
        ] {
            assert_eq!(
                tree.step(input),
                Outcome::Rejected(Rejection::UnknownView),
                "victim {victim}"
            );
            assert_eq!(tree, before);
        }
    }
    Ok(())
}

#[test]
fn application_view_placed_in_application_layer_succeeds() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            place(1, Layer::Application, Rect::new(10, 10, 200, 150)),
        ],
    )?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1]);
    Ok(())
}

#[test]
fn application_view_in_background_shell_overlay_or_trusted_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    for layer in [
        Layer::Background,
        Layer::Shell,
        Layer::Overlay,
        Layer::Trusted,
    ] {
        assert_eq!(
            tree.step(place(1, layer, FULL)),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "{layer:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn shell_view_places_and_moves_across_background_shell_and_overlay() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            shell(3, 2),
            shell(4, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Background, FULL),
            place(3, Layer::Shell, Rect::new(0, 0, 800, 40)),
            place(4, Layer::Overlay, Rect::new(100, 100, 200, 100)),
        ],
    )?;
    // Scene order: Background (2) < Application (1) < Shell (3) < Overlay (4).
    assert_eq!(keys_in_scene(&tree, OUTPUT), [2, 1, 3, 4]);
    assert_eq!(tree.hit_test(OUTPUT, Point::new(150, 150)), Some(view(4)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(50, 20)), Some(view(3)));
    assert_eq!(tree.hit_test(OUTPUT, Point::new(50, 200)), Some(view(1)));

    // Move shell 2 from Background to Overlay via SetShellLayer -> goes on top
    // of existing Overlay view 4!
    assert_eq!(
        tree.step(set_shell_layer(2, Layer::Overlay)),
        Outcome::Accepted
    );
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Background), []);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [4, 2]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 3, 4, 2]);

    // Same-layer SetShellLayer is a no-op preserving stacking slot.
    let before = tree.clone();
    assert_eq!(
        tree.step(set_shell_layer(4, Layer::Overlay)),
        Outcome::Accepted
    );
    assert_eq!(tree, before);

    // Re-placing shell 4 in Overlay on same output preserves slot below shell 2.
    assert_eq!(
        tree.step(place(4, Layer::Overlay, Rect::new(10, 10, 100, 100))),
        Outcome::Accepted
    );
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [4, 2]);

    // Moving shell 4 via Place into Background moves it to Background.
    assert_eq!(
        tree.step(place(4, Layer::Background, FULL)),
        Outcome::Accepted
    );
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Background), [4]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [2]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [4, 1, 3, 2]);
    Ok(())
}

#[test]
fn shell_view_placed_or_moved_into_application_or_trusted_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [shell(1, 1), place(1, Layer::Shell, FULL)])?;
    let before = tree.clone();
    for layer in [Layer::Application, Layer::Trusted] {
        assert_eq!(
            tree.step(place(1, layer, FULL)),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "Place {layer:?}"
        );
        assert_eq!(tree, before);
        assert_eq!(
            tree.step(set_shell_layer(1, layer)),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "SetShellLayer {layer:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn set_shell_layer_on_placed_shell_view_succeeds() -> Checked {
    let mut tree = one_output()?;
    let rect = Rect::new(10, 20, 300, 100);
    accept_all(&mut tree, [shell(1, 1), place(1, Layer::Shell, rect)])?;
    for target in [Layer::Background, Layer::Overlay, Layer::Shell] {
        assert_eq!(tree.step(set_shell_layer(1, target)), Outcome::Accepted);
        assert_eq!(
            tree.view(view(1))
                .and_then(|v| v.placement)
                .map(|p| (p.layer, p.rect)),
            Some((target, rect))
        );
    }
    Ok(())
}

#[test]
fn set_shell_layer_rejects_non_shell_unknown_and_unplaced_views() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            shell(3, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Overlay, Rect::new(0, 0, 50, 50)),
        ],
    )?;
    let before = tree.clone();
    for (input, reason) in [
        (set_shell_layer(99, Layer::Overlay), Rejection::UnknownView),
        (set_shell_layer(1, Layer::Shell), Rejection::RoleNotAllowed),
        (set_shell_layer(2, Layer::Shell), Rejection::RoleNotAllowed),
        (set_shell_layer(3, Layer::Overlay), Rejection::ViewNotPlaced),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn set_visible_toggles_shell_visibility_preserving_placement_and_slot() -> Checked {
    let mut tree = one_output()?;
    let rect_mid = Rect::new(20, 20, 100, 100);
    accept_all(
        &mut tree,
        [
            shell(1, 1),
            shell(2, 1),
            shell(3, 1),
            shell(4, 1), // unplaced shell view
            place(1, Layer::Shell, FULL),
            place(2, Layer::Shell, rect_mid),
            place(3, Layer::Shell, FULL),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3]);
    assert_eq!(tree.is_visible(view(2)), Some(true));

    // Hide middle shell view 2 and unplaced shell view 4.
    accept_all(&mut tree, [set_visible(2, false), set_visible(4, false)])?;
    assert_eq!(tree.is_visible(view(2)), Some(false));
    assert_eq!(tree.is_visible(view(4)), Some(false));
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 3]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Shell), [1, 2, 3]);
    assert_eq!(
        tree.view(view(2)).and_then(|v| v.placement).map(|p| p.rect),
        Some(rect_mid)
    );

    // Re-show view 2: restored at exact middle slot [1, 2, 3] and rect.
    accept_all(&mut tree, [set_visible(2, true)])?;
    assert_eq!(tree.is_visible(view(2)), Some(true));
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3]);
    assert_eq!(
        tree.view(view(2)).and_then(|v| v.placement).map(|p| p.rect),
        Some(rect_mid)
    );
    Ok(())
}

#[test]
fn set_visible_rejects_application_popup_and_unknown_views() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), popup(2, 1, 1)])?;
    let before = tree.clone();
    for (input, reason) in [
        (set_visible(99, false), Rejection::UnknownView),
        (set_visible(1, false), Rejection::RoleNotAllowed),
        (set_visible(2, false), Rejection::RoleNotAllowed),
        (set_visible(1, true), Rejection::RoleNotAllowed),
    ] {
        assert_eq!(tree.step(input), Outcome::Rejected(reason));
        assert_eq!(tree, before);
    }
    assert_eq!(tree.is_visible(view(99)), None);
    Ok(())
}

#[test]
fn hidden_shell_view_is_omitted_from_scene_unplaces_popups_and_restores_on_show() -> Checked {
    let mut tree = one_output()?;
    let pt = Point::new(50, 50);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            popup(3, 2, 2),
            popup(4, 2, 3),
            place(1, Layer::Application, FULL),
            place(2, Layer::Shell, Rect::new(0, 0, 300, 200)),
            place(3, Layer::Overlay, Rect::new(10, 10, 100, 100)),
            place(4, Layer::Overlay, Rect::new(110, 20, 80, 80)),
        ],
    )?;
    assert_eq!(tree.hit_test(OUTPUT, pt), Some(view(3)));
    assert_eq!(tree.is_occluded(view(1), pt), Some(true));
    assert_eq!(tree.is_occluded(view(2), pt), Some(true));

    // Hide shell 2: omitted from scene, popups 3 and 4 cascade-unplaced.
    assert_eq!(tree.step(set_visible(2, false)), Outcome::Accepted);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1]);
    assert_eq!(tree.view(view(3)).and_then(|v| v.placement), None);
    assert_eq!(tree.view(view(4)).and_then(|v| v.placement), None);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), []);

    // Re-showing shell 2 restores it at its saved placement and stacking slot.
    assert_eq!(tree.step(set_visible(2, true)), Outcome::Accepted);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2]);
    assert_eq!(tree.hit_test(OUTPUT, pt), Some(view(2)));
    assert_eq!(tree.is_occluded(view(1), pt), Some(true));
    assert_eq!(tree.is_occluded(view(2), pt), Some(false));
    Ok(())
}

#[test]
fn hidden_shell_view_is_not_hit_or_occluded_and_blocks_popup_placement() -> Checked {
    let mut tree = one_output()?;
    let pt = Point::new(50, 50);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            popup(3, 2, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Shell, Rect::new(0, 0, 300, 200)),
            set_visible(2, false),
        ],
    )?;
    assert_eq!(tree.hit_test(OUTPUT, pt), Some(view(1)));
    assert_eq!(tree.is_occluded(view(1), pt), Some(false));
    assert_eq!(tree.is_occluded(view(2), pt), None);

    // Placing a popup under a hidden shell parent is rejected with state unchanged.
    let before = tree.clone();
    assert_eq!(
        tree.step(place(3, Layer::Overlay, Rect::new(10, 10, 100, 100))),
        Outcome::Rejected(Rejection::ParentNotPlaced)
    );
    assert_eq!(tree, before);
    Ok(())
}

#[test]
fn overlay_stacking_order_permutes_shell_overlays_and_popups_while_trusted_stays_empty() -> Checked
{
    let mut tree = one_output()?;
    let pt = Point::new(60, 60);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            shell(3, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Overlay, Rect::new(20, 20, 100, 100)),
            place(3, Layer::Overlay, Rect::new(20, 20, 100, 100)),
        ],
    )?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [2, 3]);
    assert_eq!(tree.hit_test(OUTPUT, pt), Some(view(3)));
    assert_eq!(tree.is_occluded(view(2), pt), Some(true));
    assert_eq!(tree.is_occluded(view(3), pt), Some(false));

    // Reorder Overlay so popup 2 sits above shell overlay 3.
    assert_eq!(tree.step(order(Layer::Overlay, &[3, 2])), Outcome::Accepted);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), [3, 2]);
    assert_eq!(tree.hit_test(OUTPUT, pt), Some(view(2)));
    assert_eq!(tree.is_occluded(view(3), pt), Some(true));
    assert_eq!(tree.is_occluded(view(2), pt), Some(false));
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Trusted), []);
    Ok(())
}

#[test]
fn overlay_non_permutation_and_any_view_in_trusted_are_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            popup(2, 1, 1),
            shell(3, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Overlay, Rect::new(20, 20, 100, 100)),
            place(3, Layer::Overlay, Rect::new(20, 20, 100, 100)),
        ],
    )?;
    let before = tree.clone();
    for bad_order in [&[2][..], &[2, 2], &[2, 3, 1], &[1, 3]] {
        assert_eq!(
            tree.step(order(Layer::Overlay, bad_order)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{bad_order:?}"
        );
        assert_eq!(tree, before);
    }
    for key in [1, 2, 3] {
        assert_eq!(
            tree.step(place(key, Layer::Trusted, Rect::new(20, 20, 100, 100))),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "view {key}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(
        tree.step(Input::Register {
            view: ViewKey::new(4),
            session: SessionKey::new(3),
            kind: ViewKind::Application,
        }),
        Outcome::Accepted
    );
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Trusted), []);
    Ok(())
}
