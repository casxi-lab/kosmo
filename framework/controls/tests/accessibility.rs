//! The accessibility node of each control in the first round's
//! accessibility pass over its scene: the role, and the name, which the
//! default mapping of its layout node or its accessibility entry gives.

mod support;

use kosmo_platform::accesskit::{Node, NodeId, Role, TreeUpdate};
use kosmo_ui::WidgetId;
use support::{Checked, Ran, SURFACE, font_set, scene};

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
