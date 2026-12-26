//! The accessibility pass: the AccessKit node of each control, the tree of
//! each surface with a layout, and the update that brings the tree that the
//! platform keeps from the tree last pushed for the surface to the new one.

use std::collections::BTreeMap;

use kosmo_platform::accesskit::{
    Node, NodeId, Rect, Role, TextPosition, TextSelection, TreeId, TreeInfo, TreeUpdate,
};
use kosmo_types::Size;

use crate::app::{App, Control};
use crate::layout::{Axis, LayoutTree, Node as LayoutNode};
use crate::tree::{Tree, WidgetId};

/// Bit set on a [`WidgetId::to_bits`] value to derive the deterministic
/// synthetic [`Role::TextRun`] child [`NodeId`] of a [`Role::TextInput`]
/// control.
///
/// Control slots stay well below `2^31` (capped by
/// [`MAX_WIDGETS`](crate::MAX_WIDGETS)), so bit 63 is always zero for control
/// node identifiers and every synthetic text-run identifier is disjoint from
/// all control identifiers.
pub const TEXT_RUN_NODE_ID_BIT: u64 = 1 << 63;

/// Returns the deterministic synthetic [`Role::TextRun`] child [`NodeId`] for
/// the control `id`.
pub const fn text_run_node_id(id: WidgetId) -> NodeId {
    NodeId(id.to_bits() | TEXT_RUN_NODE_ID_BIT)
}

/// Text-run accessibility data returned by [`Control::accessibility_text_run`].
///
/// When a control whose [`Control::accessibility`] sets `Role::TextInput`
/// returns `Some(TextRunA11y)`, the accessibility pass emits a synthetic
/// [`Role::TextRun`] child carrying `text` as its value and `character_lengths`
/// derived from `grapheme_byte_lengths`, and attaches a [`TextSelection`] on
/// the `Role::TextInput` node pointing at that child.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRunA11y {
    /// Full UTF-8 text exposed as `value` on the synthetic `Role::TextRun` node.
    pub text: String,
    /// UTF-8 byte length of each grapheme cluster in `text`.
    ///
    /// Any cluster longer than `u8::MAX` (255 UTF-8 bytes) is split into
    /// `<= 255`-byte chunks for AccessKit's `u8` `character_lengths`, and
    /// selection indices are adjusted to the corresponding chunk boundaries.
    pub grapheme_byte_lengths: Vec<usize>,
    /// Selection anchor as a grapheme index in `0..=grapheme_byte_lengths.len()`.
    pub selection_anchor: usize,
    /// Selection focus (caret) as a grapheme index in `0..=grapheme_byte_lengths.len()`.
    pub selection_focus: usize,
}

impl TextRunA11y {
    /// Constructs a [`TextRunA11y`] from `text`, per-grapheme UTF-8 byte
    /// lengths, and selection `(anchor, focus)` grapheme indices.
    pub fn new(
        text: impl Into<String>,
        grapheme_byte_lengths: Vec<usize>,
        selection_anchor: usize,
        selection_focus: usize,
    ) -> Self {
        Self {
            text: text.into(),
            grapheme_byte_lengths,
            selection_anchor,
            selection_focus,
        }
    }
}

/// Prepared synthetic `Role::TextRun` child and parent selection before
/// per-surface bounds and node-cap checks are applied.
struct PreparedTextRun {
    id: NodeId,
    node: Node,
    selection: TextSelection,
}

/// Per-control accessibility data built independent of any surface's layout.
struct ControlEntry {
    node: Node,
    /// The axis of a scroll container.
    axis: Option<Axis>,
    /// Whether the layout node is a scroll container or a scroll list, which
    /// clip their children.
    clips: bool,
    text_run: Option<PreparedTextRun>,
}

/// The identifier of the accessibility node of the control `id`: its
/// identity as one `u64`. Each control has one such node, besides the node
/// of the text run that a text input can give. A control keeps its node's
/// identifier while it keeps its identity, and the identifier of a removed
/// control is never used again.
pub(crate) fn node_id(id: WidgetId) -> NodeId {
    NodeId(id.to_bits())
}

/// The node of each control apart from what depends on a surface's layout:
/// the default of its layout node as the control's entry changed it, with
/// its children, the axis of a scroll container, and any synthetic text run
/// for a `Role::TextInput` control.
pub(crate) struct Controls {
    nodes: BTreeMap<WidgetId, ControlEntry>,
}

/// The tree of one surface as the accessibility pass builds it: its root,
/// the focused node and every node, in preorder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Built {
    pub(crate) root: NodeId,
    pub(crate) focus: NodeId,
    pub(crate) nodes: Vec<(NodeId, Node)>,
}

/// What the runtime keeps of the tree that it last gave the platform for a
/// surface: its root, its focus and its nodes, which it reads only to work
/// out the next update.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pushed {
    root: NodeId,
    focus: NodeId,
    nodes: BTreeMap<NodeId, Node>,
}

/// The nodes of the controls of `tree`, calling each control's
/// accessibility entry once.
///
/// A control's node starts from its layout node: a text leaf is a
/// `Role::Label` named by its text, a scroll container a `Role::ScrollView`,
/// a scroll list a `Role::List`, and any other node a `Role::GenericContainer`
/// without a name; a new kind of layout node does not compile before its role
/// is chosen here. The control's entry may change it; then its children are
/// those of the control in the tree, in order, and the transform, the actions
/// and child actions, the tree identifier and every property that the layout of
/// a surface gives are cleared, whatever the entry wrote there.
pub(crate) fn controls<A: App>(tree: &Tree<A>) -> Controls {
    let mut nodes = BTreeMap::new();
    for id in tree.preorder() {
        let Some(entry) = tree.node(id) else {
            continue;
        };
        let (mut node, axis, clips) = match entry.control.layout(&entry.state) {
            LayoutNode::Text(text) => {
                let mut node = Node::new(Role::Label);
                node.set_label(text.text());
                (node, None, false)
            }
            LayoutNode::Scroll(scroll) => (Node::new(Role::ScrollView), Some(scroll.axis()), true),
            LayoutNode::ScrollList(_) => (Node::new(Role::List), None, true),
            LayoutNode::Empty
            | LayoutNode::Fixed(_)
            | LayoutNode::Measured { .. }
            | LayoutNode::Row(_)
            | LayoutNode::Column(_)
            | LayoutNode::Grid(_)
            | LayoutNode::Flex(_)
            | LayoutNode::FixedHeight(_)
            | LayoutNode::Band(_)
            | LayoutNode::Frame(_) => (Node::new(Role::GenericContainer), None, false),
        };
        entry.control.accessibility(&entry.state, &mut node);
        let text_run = if node.role() == Role::TextInput {
            entry
                .control
                .accessibility_text_run(&entry.state)
                .map(|run| prepare_text_run(id, run))
        } else {
            None
        };
        let children: Vec<NodeId> = tree.children(id).iter().map(|&c| node_id(c)).collect();
        node.set_children(children);
        node.clear_transform();
        node.clear_actions();
        node.clear_child_actions();
        node.clear_tree_id();
        node.clear_bounds();
        node.clear_scroll_x();
        node.clear_scroll_x_min();
        node.clear_scroll_x_max();
        node.clear_scroll_y();
        node.clear_scroll_y_min();
        node.clear_scroll_y_max();
        node.clear_clips_children();
        nodes.insert(
            id,
            ControlEntry {
                node,
                axis,
                clips,
                text_run,
            },
        );
    }
    Controls { nodes }
}

/// The tree of the surface laid out as `layout`, from the nodes of the
/// controls of `tree`; `None` for a tree without controls.
///
/// Each node's bounding box is its control's box in the coordinates of the
/// surface: the box's position moved by the positions of its ancestors and
/// back by their scroll offsets, the geometry that hit testing reads,
/// neither clipped nor transformed. Each coordinate, a whole number of
/// 1/64 pixel, is converted exactly. A scroll container's node also has
/// its offset along its axis, the range of the offset from 0 to the length
/// of its content less its own, or 0 when the content is shorter, and
/// clips its children. A scroll list clips its children too, and has no offset
/// and no range, which are not known. The node of a control that the layout
/// skipped has no bounding box. The focus is the control that the view marks as
/// focused, or the root without one.
#[cfg(test)]
pub(crate) fn surface<A: App>(
    tree: &Tree<A>,
    controls: &Controls,
    layout: &LayoutTree,
) -> Option<Built> {
    surface_with_focus(tree, controls, layout, None)
}

/// Builds the surface accessibility tree like [`surface`], overriding the
/// reported focus target with `focused_override` when navigation state is
/// attached to the surface.
pub(crate) fn surface_with_focus<A: App>(
    tree: &Tree<A>,
    controls: &Controls,
    layout: &LayoutTree,
    focused_override: Option<Option<WidgetId>>,
) -> Option<Built> {
    let root = tree.root()?;
    let boxes = layout.boxes();
    // Reserve capacity for all real controls first so synthetic text-run nodes
    // are emitted only while the total surface tree stays within
    // `kosmo_platform::MAX_A11Y_NODES`.
    let widget_count = boxes
        .iter()
        .filter(|laid| controls.nodes.contains_key(&laid.widget))
        .count();
    let mut synthetic_budget = kosmo_platform::MAX_A11Y_NODES.saturating_sub(widget_count);
    // The origin of each box's content in the surface, in 1/64 pixel.
    let mut contents: Vec<(i64, i64)> = Vec::with_capacity(boxes.len());
    let mut nodes = Vec::with_capacity(boxes.len());
    for (index, laid) in boxes.iter().enumerate() {
        let (left, top) = laid
            .parent
            .and_then(|parent| contents.get(parent))
            .copied()
            .unwrap_or((0, 0));
        let x = left + i64::from(laid.position.x.units());
        let y = top + i64::from(laid.position.y.units());
        contents.push((
            x - i64::from(laid.scroll.x.units()),
            y - i64::from(laid.scroll.y.units()),
        ));
        let Some(entry) = controls.nodes.get(&laid.widget) else {
            continue;
        };
        let mut node = entry.node.clone();
        let (width, height) = lengths(laid.size);
        let bounds = Rect {
            x0: pixels(x),
            y0: pixels(y),
            x1: pixels(x + width),
            y1: pixels(y + height),
        };
        if !laid.skipped {
            node.set_bounds(bounds);
        }
        if entry.clips {
            node.set_clips_children();
        }
        if let Some(axis) = entry.axis {
            // The content is the first child, the next box in preorder.
            let content = boxes
                .get(index + 1)
                .filter(|child| child.parent == Some(index))
                .map_or((0, 0), |child| lengths(child.size));
            match axis {
                Axis::X => {
                    node.set_scroll_x(pixels(i64::from(laid.scroll.x.units())));
                    node.set_scroll_x_min(0.0);
                    node.set_scroll_x_max(pixels((content.0 - width).max(0)));
                }
                Axis::Y => {
                    node.set_scroll_y(pixels(i64::from(laid.scroll.y.units())));
                    node.set_scroll_y_min(0.0);
                    node.set_scroll_y_max(pixels((content.1 - height).max(0)));
                }
            }
        }
        if let Some(text_run) = &entry.text_run {
            if synthetic_budget > 0 {
                synthetic_budget -= 1;
                node.push_child(text_run.id);
                node.set_text_selection(text_run.selection);
                let mut run_node = text_run.node.clone();
                if !laid.skipped {
                    run_node.set_bounds(bounds);
                }
                nodes.push((node_id(laid.widget), node));
                nodes.push((text_run.id, run_node));
            } else {
                node.clear_text_selection();
                nodes.push((node_id(laid.widget), node));
            }
        } else {
            nodes.push((node_id(laid.widget), node));
        }
    }
    let root = node_id(root);
    let focus_widget = match focused_override {
        Some(Some(id)) if controls.nodes.contains_key(&id) => Some(id),
        Some(_) => None,
        None => tree.focused(),
    };
    let focus = focus_widget.map_or(root, node_id);
    Some(Built { root, focus, nodes })
}

/// The update that brings the tree that the platform keeps from `last`,
/// the tree last given to it, to `built`, or `None` when nothing changed,
/// and what to keep of `built` for the next update.
///
/// Without `last` the update holds every node and the tree information;
/// otherwise it holds the nodes whose content differs from `last`, new
/// nodes and parents whose children changed among them, and the tree
/// information only when the root changed. The platform drops the nodes
/// that are no longer reachable. Every update holds the focus. When no
/// node and not the focus changed, there is no update. The tree
/// information names no toolkit.
pub(crate) fn update(last: Option<&Pushed>, built: Built) -> (Option<TreeUpdate>, Pushed) {
    let Built { root, focus, nodes } = built;
    let (changed, tree): (Vec<(NodeId, Node)>, Option<TreeInfo>) = match last {
        None => (nodes.clone(), Some(TreeInfo::new(root))),
        Some(last) => (
            nodes
                .iter()
                .filter(|(id, node)| last.nodes.get(id) != Some(node))
                .cloned()
                .collect(),
            (last.root != root).then(|| TreeInfo::new(root)),
        ),
    };
    let same = last.is_some_and(|last| last.focus == focus);
    let update = (!changed.is_empty() || tree.is_some() || !same).then_some(TreeUpdate {
        nodes: changed,
        tree,
        tree_id: TreeId::ROOT,
        focus,
    });
    let kept = Pushed {
        root,
        focus,
        nodes: nodes.into_iter().collect(),
    };
    (update, kept)
}

/// Builds the prepared synthetic `Role::TextRun` child and adjusted
/// `TextSelection` for a `Role::TextInput` control.
fn prepare_text_run(id: WidgetId, run: TextRunA11y) -> PreparedTextRun {
    let (character_lengths, anchor_index, focus_index) = chunk_character_lengths(
        &run.text,
        &run.grapheme_byte_lengths,
        run.selection_anchor,
        run.selection_focus,
    );
    let run_id = text_run_node_id(id);
    let mut node = Node::new(Role::TextRun);
    node.set_value(run.text);
    node.set_character_lengths(character_lengths);
    let selection = TextSelection {
        anchor: TextPosition {
            node: run_id,
            character_index: anchor_index,
        },
        focus: TextPosition {
            node: run_id,
            character_index: focus_index,
        },
    };
    PreparedTextRun {
        id: run_id,
        node,
        selection,
    }
}

/// Converts per-grapheme UTF-8 byte lengths into AccessKit's `Vec<u8>`
/// `character_lengths`, splitting any entry larger than `u8::MAX` (255 bytes)
/// on UTF-8 `char` boundaries into `<= 255`-byte chunks and remapping
/// `(anchor, focus)` grapheme indices to the corresponding chunk indices.
///
/// If `grapheme_byte_lengths` does not partition `text` along valid UTF-8
/// `char` boundaries, falls back safely to per-`char` UTF-8 lengths without
/// panicking. Out-of-range selection indices clamp to the end of the chunked
/// list.
fn chunk_character_lengths(
    text: &str,
    grapheme_byte_lengths: &[usize],
    anchor: usize,
    focus: usize,
) -> (Vec<u8>, usize, usize) {
    let mut valid = true;
    let mut check_offset = 0usize;
    for &byte_len in grapheme_byte_lengths {
        match check_offset.checked_add(byte_len) {
            Some(next) if next <= text.len() && text.is_char_boundary(next) => {
                check_offset = next;
            }
            _ => {
                valid = false;
                break;
            }
        }
    }
    if check_offset != text.len() {
        valid = false;
    }

    if !valid {
        let lengths: Vec<u8> = text.chars().map(|ch| ch.len_utf8() as u8).collect();
        let end = lengths.len();
        return (lengths, anchor.min(end), focus.min(end));
    }

    let mut lengths = Vec::with_capacity(grapheme_byte_lengths.len());
    let mut adjusted_anchor = None;
    let mut adjusted_focus = None;
    let mut pos = 0usize;
    for (grapheme_idx, &byte_len) in grapheme_byte_lengths.iter().enumerate() {
        if grapheme_idx == anchor {
            adjusted_anchor = Some(lengths.len());
        }
        if grapheme_idx == focus {
            adjusted_focus = Some(lengths.len());
        }
        if byte_len == 0 {
            lengths.push(0);
            continue;
        }
        let end_pos = pos + byte_len;
        while pos < end_pos {
            let remaining = end_pos - pos;
            let chunk_len = if remaining <= usize::from(u8::MAX) {
                remaining
            } else {
                let mut split = pos + usize::from(u8::MAX);
                while split > pos && !text.is_char_boundary(split) {
                    split -= 1;
                }
                split - pos
            };
            lengths.push(chunk_len as u8);
            pos += chunk_len;
        }
    }
    let end = lengths.len();
    (
        lengths,
        adjusted_anchor.unwrap_or(end),
        adjusted_focus.unwrap_or(end),
    )
}

/// The width and height of `size` in 1/64 pixel.
fn lengths(size: Size) -> (i64, i64) {
    (
        i64::from(size.width().units()),
        i64::from(size.height().units()),
    )
}

/// `units` of 1/64 pixel as pixels, exactly: every value here is far
/// within the integers that an `f64` holds, and the division by a power of
/// two is exact.
fn pixels(units: i64) -> f64 {
    units as f64 / 64.0
}

#[cfg(test)]
mod tests;
