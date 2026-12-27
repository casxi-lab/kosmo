//! The accessibility node of each control in the first round's
//! accessibility pass over its scene: the role, and the name, which the
//! default mapping of its layout node or its accessibility entry gives; and
//! the description that the reason of a disabled command gives its row.

mod support;

use kosmo_controls::{Label, MenuRow, PaletteOption};
use kosmo_platform::accesskit::{Node, NodeId, Role, TreeUpdate};
use kosmo_ui::{CommandState, UNDO, WidgetId};
use support::{
    Checked, HEIGHT, Piece, Ran, SURFACE, WIDTH, font_set, menu_row_view, palette_option_view,
    scene,
};

/// The scene of `kind` after its first round and the round's one
/// accessibility update, which holds the whole tree.
fn first_update(kind: &str) -> Checked<(Ran, TreeUpdate)> {
    let case = scene(kind)?;
    let mut fonts = font_set()?;
    let (ran, output) = Ran::first(
        (case.view)(),
        case.width,
        case.height,
        Vec::new(),
        &mut fonts,
    )?;
    let [(surface, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    assert_eq!(*surface, SURFACE);
    assert!(
        update.tree.is_some(),
        "the first update holds the whole tree"
    );
    let update = update.clone();
    Ok((ran, update))
}

/// The node of the control `id` in `update`: its identifier is the
/// control's identity.
fn node_of(update: &TreeUpdate, id: WidgetId) -> Checked<&Node> {
    let id = NodeId(id.to_bits());
    update
        .nodes
        .iter()
        .find(|(node, _)| *node == id)
        .map(|(_, node)| node)
        .ok_or_else(|| format!("no node {id:?} in the update"))
}

#[test]
fn a_label_is_a_label_named_by_its_text() -> Checked {
    let (ran, update) = first_update("label")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::Label);
    assert_eq!(node.label(), Some("1+2 = 3"));
    // Also when only its first line is shown.
    let text = "sin(x): The sine of an angle in radians, which can be any real number";
    let view = support::node(0, Piece::Label(Label::new(text).first_line()));
    let (ran, output) = Ran::first(view, WIDTH, HEIGHT, Vec::new(), &mut font_set()?)?;
    let update = &output.accessibility.first().ok_or("no update")?.1;
    assert_eq!(node_of(update, ran.control(&[])?)?.label(), Some(text));
    Ok(())
}

#[test]
fn a_list_is_a_list_named_by_its_name() -> Checked {
    let (ran, update) = first_update("list")?;
    let list = ran.control(&[])?;
    let node = node_of(&update, list)?;
    assert_eq!(node.role(), Role::List);
    assert_eq!(node.label(), Some("History"));
    let items = [ran.control(&[0])?, ran.control(&[1])?];
    assert_eq!(node.children(), items.map(|item| NodeId(item.to_bits())));
    Ok(())
}

#[test]
fn a_list_item_is_a_list_item_named_by_its_text_under_a_list() -> Checked {
    let (ran, update) = first_update("list-item")?;
    let (list, item) = (ran.control(&[])?, ran.control(&[0])?);
    let node = node_of(&update, item)?;
    assert_eq!(node.role(), Role::ListItem);
    assert_eq!(node.label(), Some("1+2 = 3"));
    let parent = node_of(&update, list)?;
    assert_eq!(parent.role(), Role::List);
    assert_eq!(parent.children(), [NodeId(item.to_bits())]);
    Ok(())
}

#[test]
fn a_scroll_view_is_a_scroll_view_named_by_its_name() -> Checked {
    let (ran, update) = first_update("scroll")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::ScrollView);
    assert_eq!(node.label(), Some("History"));
    // The pass gives the container its offset, the request of 30 pixels,
    // in pixels.
    assert_eq!(node.scroll_y(), Some(30.0));
    Ok(())
}

#[test]
fn a_stack_is_a_generic_container_without_a_name() -> Checked {
    let (ran, update) = first_update("stack")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::GenericContainer);
    assert_eq!(node.label(), None);
    Ok(())
}

#[test]
fn a_grid_is_a_grid_named_by_its_name() -> Checked {
    let (ran, update) = first_update("grid")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::Grid);
    assert_eq!(node.label(), Some("History"));
    // An unnamed Grid still exposes Role::Grid with no label.
    let mut fonts = font_set()?;
    let unnamed = support::node(0, support::Piece::Grid(kosmo_controls::Grid::columns(2))).child(
        support::node(0, support::Piece::Label(kosmo_controls::Label::new("a"))),
    );
    let (ran, output) = Ran::first(unnamed, 120, 80, Vec::new(), &mut fonts)?;
    let [(_, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    let node = node_of(update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::Grid);
    assert_eq!(node.label(), None);
    Ok(())
}

#[test]
fn a_flex_is_a_generic_container_without_a_name() -> Checked {
    let (ran, update) = first_update("flex")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::GenericContainer);
    assert_eq!(node.label(), None);
    Ok(())
}

#[test]
fn a_fixed_box_is_a_generic_container_without_a_name() -> Checked {
    let (ran, update) = first_update("fixed-box")?;
    let node = node_of(&update, ran.control(&[1])?)?;
    assert_eq!(node.role(), Role::GenericContainer);
    assert_eq!(node.label(), None);
    Ok(())
}

#[test]
fn a_button_exposes_role_button_name_and_disabled_state() -> Checked {
    let (ran, update) = first_update("button")?;
    let ok = node_of(&update, ran.control(&[0, 0])?)?;
    assert_eq!(ok.role(), Role::Button);
    assert_eq!(ok.label(), Some("OK"));
    assert!(!ok.is_disabled());
    let cancel = node_of(&update, ran.control(&[0, 1])?)?;
    assert_eq!(cancel.role(), Role::Button);
    assert_eq!(cancel.label(), Some("Cancel"));
    assert!(!cancel.is_disabled());
    let reset = node_of(&update, ran.control(&[1, 0])?)?;
    assert_eq!(reset.role(), Role::Button);
    assert_eq!(reset.label(), Some("Reset"));
    assert!(!reset.is_disabled());
    let clear = node_of(&update, ran.control(&[1, 1])?)?;
    assert_eq!(clear.role(), Role::Button);
    assert_eq!(clear.label(), Some("Clear"));
    assert!(clear.is_disabled());
    Ok(())
}

#[test]
fn a_separator_is_an_unnamed_splitter() -> Checked {
    let (ran, update) = first_update("separator")?;
    let node = node_of(&update, ran.control(&[1])?)?;
    assert_eq!(node.role(), Role::Splitter);
    assert_eq!(node.label(), None);
    assert_eq!(
        node.orientation(),
        Some(kosmo_platform::accesskit::Orientation::Horizontal)
    );

    let mut fonts = font_set()?;
    let vertical = support::node(
        0,
        support::Piece::Separator(kosmo_controls::Separator::vertical()),
    );
    let (ran, output) = Ran::first(vertical, 40, 40, Vec::new(), &mut fonts)?;
    let [(_, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    let vnode = node_of(update, ran.control(&[])?)?;
    assert_eq!(vnode.role(), Role::Splitter);
    assert_eq!(vnode.label(), None);
    assert_eq!(
        vnode.orientation(),
        Some(kosmo_platform::accesskit::Orientation::Vertical)
    );
    Ok(())
}

#[test]
fn a_group_box_is_a_group_named_by_its_title() -> Checked {
    let (ran, update) = first_update("group-box")?;
    let node = node_of(&update, ran.control(&[])?)?;
    assert_eq!(node.role(), Role::Group);
    assert_eq!(node.label(), Some("Options"));
    Ok(())
}

#[test]
fn a_progress_indicator_exposes_role_name_and_determinate_or_indeterminate_value() -> Checked {
    let (ran, update) = first_update("progress-indicator")?;
    let det = node_of(&update, ran.control(&[0])?)?;
    assert_eq!(det.role(), Role::ProgressIndicator);
    assert_eq!(det.label(), Some("Evaluating"));
    assert_eq!(det.min_numeric_value(), Some(0.0));
    assert_eq!(det.max_numeric_value(), Some(100.0));
    assert_eq!(det.numeric_value(), Some(60.0));

    let indet = node_of(&update, ran.control(&[1])?)?;
    assert_eq!(indet.role(), Role::ProgressIndicator);
    assert_eq!(indet.label(), Some("Working"));
    assert_eq!(indet.numeric_value(), None);
    assert_eq!(indet.min_numeric_value(), None);
    assert_eq!(indet.max_numeric_value(), None);

    // Step-based determinate progress reports current/total bounds, and clamps
    // out-of-range percent and step inputs.
    let mut fonts = font_set()?;
    let cases = [
        (
            kosmo_controls::ProgressIndicator::steps("Job", 2, 5),
            0.0,
            5.0,
            2.0,
        ),
        (
            kosmo_controls::ProgressIndicator::steps("Over", 9, 5),
            0.0,
            5.0,
            5.0,
        ),
        (
            kosmo_controls::ProgressIndicator::steps("Empty", 3, 0),
            0.0,
            0.0,
            0.0,
        ),
        (
            kosmo_controls::ProgressIndicator::determinate("Clamped", 200),
            0.0,
            100.0,
            100.0,
        ),
    ];
    for (ctrl, min_v, max_v, val) in cases {
        let name = ctrl.name().to_string();
        let view = support::node(0, support::Piece::Progress(ctrl));
        let (ran, output) = Ran::first(view, 140, 40, Vec::new(), &mut fonts)?;
        let [(_, update)] = output.accessibility.as_slice() else {
            return Err(format!("not one update: {:?}", output.accessibility));
        };
        let node = node_of(update, ran.control(&[])?)?;
        assert_eq!(node.role(), Role::ProgressIndicator);
        assert_eq!(node.label(), Some(name.as_str()));
        assert_eq!(node.min_numeric_value(), Some(min_v));
        assert_eq!(node.max_numeric_value(), Some(max_v));
        assert_eq!(node.numeric_value(), Some(val));
    }
    Ok(())
}

#[test]
fn the_reason_of_a_disabled_command_describes_its_row_and_leaves_its_name() -> Checked {
    const REASON: &str = "Nothing to undo";
    let undo = CommandState::new(UNDO, "Undo");
    let cases = [
        (undo.clone().disabled_because(REASON), Some(REASON)),
        // An enabled command keeps its reason and does not show it.
        (undo.clone().disabled_because(REASON).enabled(true), None),
        (undo.clone().enabled(false), None),
        (undo, None),
    ];
    let mut fonts = font_set()?;
    for (state, description) in &cases {
        let row = menu_row_view(0, MenuRow::from_command_state(state));
        let option = palette_option_view(0, PaletteOption::from_command_state(state));
        for (view, role) in [(row, Role::MenuItem), (option, Role::ListBoxOption)] {
            let (ran, output) = Ran::first(view, 200, 80, Vec::new(), &mut fonts)?;
            let [(_, update)] = output.accessibility.as_slice() else {
                return Err(format!("not one update: {:?}", output.accessibility));
            };
            let node = node_of(update, ran.control(&[])?)?;
            assert_eq!(node.role(), role);
            assert_eq!(node.label(), Some("Undo"), "{role:?} {state:?}");
            assert_eq!(node.is_disabled(), !state.enabled, "{role:?} {state:?}");
            assert_eq!(node.description(), *description, "{role:?} {state:?}");
            if let Some(reason) = description {
                // The second line is a label of its own, named by its text.
                let line = node_of(update, ran.control(&[0, 1])?)?;
                assert_eq!(line.role(), Role::Label);
                assert_eq!(line.label(), Some(*reason));
            }
        }
    }
    Ok(())
}
