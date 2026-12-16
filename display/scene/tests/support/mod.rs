//! Helpers shared by the integration tests: trees with one or two outputs,
//! inputs written briefly, and readings of the scene.

#![allow(dead_code, reason = "each test file uses some of the helpers")]

use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputConfig, OutputKey, Placed, Rect, SessionKey, Size,
    ViewKey, ViewKind, ViewTree,
};

/// The result of a helper or a test.
pub type Checked<T = ()> = Result<T, String>;

/// The first output: 800 by 480 pixels.
pub const OUTPUT: OutputKey = OutputKey::new(0);
/// The size of the first output.
pub const SIZE: Size = Size::new(800, 480);
/// The second output of [`two_outputs`]: 640 by 400 pixels.
pub const SECOND: OutputKey = OutputKey::new(1);
/// The size of the second output.
pub const SECOND_SIZE: Size = Size::new(640, 400);
/// The limits of the trees of these helpers: 16 views, 4 for each session.
pub const LIMITS: Limits = Limits {
    views: 16,
    views_per_session: 4,
};
/// The whole first output.
pub const FULL: Rect = Rect::new(0, 0, 800, 480);

/// A tree with the first output and [`LIMITS`].
pub fn one_output() -> Checked<ViewTree> {
    tree(&[SIZE], LIMITS)
}

/// A tree with both outputs and [`LIMITS`].
pub fn two_outputs() -> Checked<ViewTree> {
    tree(&[SIZE, SECOND_SIZE], LIMITS)
}

/// A tree with `outputs` and `limits`.
pub fn tree(outputs: &[Size], limits: Limits) -> Checked<ViewTree> {
    ViewTree::new(outputs, limits).map_err(|error| format!("{error:?}"))
}

/// A tree with explicit output configurations, `limits`, and `max_outputs`.
pub fn tree_with_config(
    outputs: &[OutputConfig],
    limits: Limits,
    max_outputs: usize,
) -> Checked<ViewTree> {
    ViewTree::new_with_config(outputs, limits, max_outputs).map_err(|error| format!("{error:?}"))
}

/// The view key `n`.
pub fn view(n: u64) -> ViewKey {
    ViewKey::new(n)
}

/// The session key `n`.
pub fn session(n: u64) -> SessionKey {
    SessionKey::new(n)
}

/// The registration of the application view `view` of `session`.
pub fn app(view: u64, session: u64) -> Input {
    Input::Register {
        view: ViewKey::new(view),
        session: SessionKey::new(session),
        kind: ViewKind::Application,
    }
}

/// The registration of the shell view `view` of `session`.
pub fn shell(view: u64, session: u64) -> Input {
    Input::Register {
        view: ViewKey::new(view),
        session: SessionKey::new(session),
        kind: ViewKind::Shell,
    }
}

/// The registration of the popup view `view` of `session` anchored to `parent`.
pub fn popup(view: u64, session: u64, parent: u64) -> Input {
    Input::RegisterPopup {
        view: ViewKey::new(view),
        session: SessionKey::new(session),
        parent: ViewKey::new(parent),
    }
}

/// Moving a placed shell view to `layer`.
pub fn set_shell_layer(view: u64, layer: Layer) -> Input {
    Input::SetShellLayer {
        view: ViewKey::new(view),
        layer,
    }
}

/// Toggling visibility of a shell view.
pub fn set_visible(view: u64, visible: bool) -> Input {
    Input::SetVisible {
        view: ViewKey::new(view),
        visible,
    }
}

/// Setting or clearing the reserved area on `output`.
pub fn set_reserved(output: OutputKey, rect: Option<Rect>) -> Input {
    Input::SetReservedArea { output, rect }
}

/// Adding a logical output.
pub fn add_output(output: OutputKey, size: Size, reserved: Option<Rect>) -> Input {
    Input::AddOutput {
        output,
        size,
        reserved,
    }
}

/// Removing a logical output.
pub fn remove_output(output: OutputKey, migrate_to: Option<OutputKey>) -> Input {
    Input::RemoveOutput { output, migrate_to }
}

/// The placement of `view` in `layer` of the first output at `rect`.
pub fn place(view: u64, layer: Layer, rect: Rect) -> Input {
    place_on(view, OUTPUT, layer, rect)
}

/// The placement of `view` in `layer` of `output` at `rect`.
pub fn place_on(view: u64, output: OutputKey, layer: Layer, rect: Rect) -> Input {
    Input::Place {
        view: ViewKey::new(view),
        output,
        layer,
        rect,
    }
}

/// The stacking order `views`, from the bottom, of `layer` of the first
/// output.
pub fn order(layer: Layer, views: &[u64]) -> Input {
    order_on(OUTPUT, layer, views)
}

/// The stacking order `views`, from the bottom, of `layer` of `output`.
pub fn order_on(output: OutputKey, layer: Layer, views: &[u64]) -> Input {
    Input::StackingOrder {
        output,
        layer,
        order: views.iter().copied().map(ViewKey::new).collect(),
    }
}

/// The destruction of `view`.
pub fn destroy(view: u64) -> Input {
    Input::Destroy {
        view: ViewKey::new(view),
    }
}

/// The close of `session`.
pub fn close(session: u64) -> Input {
    Input::CloseSession {
        session: SessionKey::new(session),
    }
}

/// A tree with both outputs and the application views 1, 2 and 3, of the
/// sessions 1, 2 and 3, placed in this order on the first output at the
/// same rectangle and then ordered 2, 3, 1 from the bottom: neither the
/// order of the keys nor the order of the placements.
pub fn three_reordered() -> Checked<ViewTree> {
    let mut tree = two_outputs()?;
    let rect = Rect::new(0, 0, 100, 100);
    accept_all(
        &mut tree,
        [
            app(1, 1),
            app(2, 2),
            app(3, 3),
            place(1, Layer::Application, rect),
            place(2, Layer::Application, rect),
            place(3, Layer::Application, rect),
            order(Layer::Application, &[2, 3, 1]),
        ],
    )?;
    Ok(tree)
}

/// Steps `tree` through `inputs`, which must all be accepted; the first
/// one that is not is an error.
pub fn accept_all(tree: &mut ViewTree, inputs: impl IntoIterator<Item = Input>) -> Checked {
    for input in inputs {
        let shown = format!("{input:?}");
        let outcome = tree.step(input);
        if outcome != Outcome::Accepted {
            return Err(format!("{shown} gave {outcome:?}"));
        }
    }
    Ok(())
}

/// The scene of `output`, from the bottom.
pub fn scene(tree: &ViewTree, output: OutputKey) -> Vec<Placed> {
    tree.scene(output).collect()
}

/// The values of the keys of the views in the scene of `output`, from the
/// bottom.
pub fn keys_in_scene(tree: &ViewTree, output: OutputKey) -> Vec<u64> {
    tree.scene(output).map(|placed| placed.view.get()).collect()
}

/// The values of the keys in the stacking order of `layer` of `output`,
/// empty for an unknown output.
pub fn keys_in_order(tree: &ViewTree, output: OutputKey, layer: Layer) -> Vec<u64> {
    tree.stacking_order(output, layer)
        .unwrap_or_default()
        .iter()
        .map(|view| view.get())
        .collect()
}
