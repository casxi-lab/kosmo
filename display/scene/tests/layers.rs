//! The five layers of an output: views of different layers are ordered
//! only by their layers, each view kind occupies only its allowed layers,
//! and the trusted layer never holds a view of a session.

mod support;

use kosmo_scene::{Layer, Outcome, Point, Rect, Rejection, ViewKind};
use support::{
    Checked, FULL, OUTPUT, accept_all, app, keys_in_order, keys_in_scene, one_output, order, place,
    popup, scene, shell, view,
};

/// An application view and a shell view, both placed on the first output.
fn application_and_shell() -> Checked<kosmo_scene::ViewTree> {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            place(1, Layer::Application, FULL),
            place(2, Layer::Shell, Rect::new(0, 0, 800, 40)),
        ],
    )?;
    Ok(tree)
}

#[test]
fn a_shell_view_placed_first_stays_above_an_application_view_placed_later() -> Checked {
    let mut tree = one_output()?;
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            place(2, Layer::Shell, Rect::new(0, 0, 800, 40)),
            place(1, Layer::Application, FULL),
        ],
    )?;
    let layers: Vec<Layer> = tree.scene(OUTPUT).map(|placed| placed.layer).collect();
    assert_eq!(layers, [Layer::Application, Layer::Shell]);
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2]);
    // Where both are, the shell view is on top.
    assert_eq!(tree.hit_test(OUTPUT, Point::new(10, 10)), Some(view(2)));
    assert_eq!(tree.is_occluded(view(1), Point::new(10, 10)), Some(true));
    Ok(())
}

#[test]
fn a_stacking_order_that_mixes_in_a_view_of_another_layer_is_rejected() -> Checked {
    let mut tree = application_and_shell()?;
    let before = tree.clone();
    // An order that would put the application view above the shell view,
    // given for either layer.
    for layer in [Layer::Application, Layer::Shell] {
        assert_eq!(
            tree.step(order(layer, &[2, 1])),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{layer:?}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(
        tree.step(order(Layer::Application, &[1, 2])),
        Outcome::Rejected(Rejection::NotAPermutation)
    );
    assert_eq!(tree, before);
    // An order of the right length that names the view of the other layer
    // instead of the layer's own view.
    for (layer, views) in [(Layer::Application, [2]), (Layer::Shell, [1])] {
        assert_eq!(
            tree.step(order(layer, &views)),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{layer:?}"
        );
        assert_eq!(tree, before);
    }
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2]);
    Ok(())
}

#[test]
fn the_layers_go_from_the_background_at_the_bottom_to_the_trusted_layer_at_the_top() {
    assert_eq!(
        Layer::ALL,
        [
            Layer::Background,
            Layer::Application,
            Layer::Shell,
            Layer::Overlay,
            Layer::Trusted,
        ]
    );
    // `Ord` follows the same order, so each layer is below the next one and
    // the trusted layer is above every other.
    for (lower, higher) in Layer::ALL.iter().zip(Layer::ALL.iter().skip(1)) {
        assert!(lower < higher, "{lower:?} and {higher:?}");
    }
    for layer in Layer::ALL {
        assert!(layer <= Layer::Trusted, "{layer:?}");
    }
}

#[test]
fn after_placing_application_and_shell_views_the_background_and_overlay_layers_are_empty() -> Checked
{
    let tree = application_and_shell()?;
    assert_eq!(scene(&tree, OUTPUT).len(), 2);
    for placed in tree.scene(OUTPUT) {
        assert_ne!(placed.layer, Layer::Background);
        assert_ne!(placed.layer, Layer::Overlay);
    }
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Background), []);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Overlay), []);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Application), [1]);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Shell), [2]);
    Ok(())
}

#[test]
fn an_application_view_in_the_background_layer_is_rejected() -> Checked {
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1)])?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(1, Layer::Background, FULL)),
        Outcome::Rejected(Rejection::LayerNotAllowed)
    );
    assert_eq!(tree, before);
    assert_eq!(scene(&tree, OUTPUT), []);
    Ok(())
}

#[test]
fn the_trusted_layer_stays_empty_and_the_top_of_the_scene_is_a_shell_view() -> Checked {
    let tree = application_and_shell()?;
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Trusted), []);
    assert!(
        tree.scene(OUTPUT)
            .all(|placed| placed.layer != Layer::Trusted)
    );
    let top = tree.scene(OUTPUT).next_back().ok_or("an empty scene")?;
    assert_eq!(top.layer, Layer::Shell);
    assert_eq!(top.view, view(2));
    Ok(())
}

#[test]
fn a_shell_view_in_the_trusted_layer_is_rejected() -> Checked {
    let mut tree = application_and_shell()?;
    let before = tree.clone();
    assert_eq!(
        tree.step(place(2, Layer::Trusted, FULL)),
        Outcome::Rejected(Rejection::LayerNotAllowed)
    );
    assert_eq!(tree, before);
    assert_eq!(keys_in_order(&tree, OUTPUT, Layer::Trusted), []);
    Ok(())
}

#[test]
fn no_kind_of_view_goes_into_the_trusted_layer_placed_or_not() -> Checked {
    let mut tree = one_output()?;
    // Views 1, 2, 5 are placed; views 3, 4, 6 are not placed.
    accept_all(
        &mut tree,
        [
            app(1, 1),
            shell(2, 2),
            app(3, 1),
            shell(4, 2),
            popup(5, 1, 1),
            popup(6, 1, 1),
            place(1, Layer::Application, FULL),
            place(2, Layer::Shell, FULL),
            place(5, Layer::Overlay, Rect::new(10, 10, 50, 50)),
        ],
    )?;
    let before = tree.clone();
    for key in 1..=6 {
        assert_eq!(
            tree.step(place(key, Layer::Trusted, Rect::new(10, 10, 50, 50))),
            Outcome::Rejected(Rejection::LayerNotAllowed),
            "view {key} in Trusted"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}

#[test]
fn each_kind_of_view_goes_only_into_its_allowed_layers() -> Checked {
    assert_eq!(ViewKind::Application.layer(), Layer::Application);
    assert_eq!(ViewKind::Shell.layer(), Layer::Shell);
    assert_eq!(ViewKind::Popup.layer(), Layer::Overlay);
    let mut tree = one_output()?;
    accept_all(&mut tree, [app(1, 1), shell(2, 2), popup(3, 1, 1)])?;
    let before = tree.clone();
    for (key, kind) in [
        (1, ViewKind::Application),
        (2, ViewKind::Shell),
        (3, ViewKind::Popup),
    ] {
        for layer in Layer::ALL {
            if kind.allows_layer(layer) {
                continue;
            }
            assert_eq!(
                tree.step(place(key, layer, FULL)),
                Outcome::Rejected(Rejection::LayerNotAllowed),
                "{kind:?} in {layer:?}"
            );
            assert_eq!(tree, before);
        }
    }
    accept_all(
        &mut tree,
        [
            place(1, Layer::Application, FULL),
            place(2, Layer::Background, FULL),
            place(2, Layer::Shell, FULL),
            place(2, Layer::Overlay, FULL),
            place(3, Layer::Overlay, Rect::new(10, 10, 100, 100)),
        ],
    )?;
    assert_eq!(keys_in_scene(&tree, OUTPUT), [1, 2, 3]);
    Ok(())
}

#[test]
fn an_empty_stacking_order_of_a_layer_without_views_is_accepted_and_changes_nothing() -> Checked {
    let mut tree = application_and_shell()?;
    let before = tree.clone();
    for layer in [Layer::Background, Layer::Overlay, Layer::Trusted] {
        assert_eq!(tree.step(order(layer, &[])), Outcome::Accepted, "{layer:?}");
        assert_eq!(tree, before);
        assert_eq!(
            tree.step(order(layer, &[1])),
            Outcome::Rejected(Rejection::NotAPermutation),
            "{layer:?}"
        );
        assert_eq!(tree, before);
    }
    Ok(())
}
