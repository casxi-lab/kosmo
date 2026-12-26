//! Marking the part of a formula that an error is about.

use super::elide::with_children;
use super::{Node, NodeKind, PresentationTree};
use crate::{Fragment, NodeId, Origin, Place, Position};

impl PresentationTree {
    /// This tree with a [`NodeKind::ErrorMark`] around the smallest part that
    /// shows `place`.
    ///
    /// - A fragment is marked by the one node that shows it, or by those nodes of
    ///   a row that do so together. A part of a token marks the token, and the
    ///   item of a superscript marks its base too.
    /// - A position marks what stands after it, or before it at the end of its
    ///   block.
    /// - The whole line, and a place that the formula does not have, mark
    ///   everything.
    ///
    /// The tree is that of an editing structure, as
    /// [`of_structure`](PresentationTree::of_structure) makes it. It is `None`
    /// when the mark would make the tree nest deeper than
    /// [`MAX_LEVELS`](super::MAX_LEVELS) levels.
    ///
    /// ```
    /// use kosmo_math_model::presentation::{NodeKind, PresentationTree};
    /// use kosmo_math_model::{Fragment, NodeId, Place, Snapshot, Start};
    ///
    /// let line = Snapshot::read_templates("x+1/0", Start::Input)?.ok_or("no formula")?;
    /// let tree = PresentationTree::of_structure(&line.content(), Start::Input);
    /// // The fraction is the item after the sign.
    /// let fraction = Fragment::new(NodeId::ROOT, 2..3).ok_or("no fragment")?;
    /// let marked = tree.and_then(|tree| tree.marked(Place::Fragment(fraction)));
    /// let marked = marked.ok_or("too deep")?;
    /// let last = marked.root().children().last().map(|node| node.kind());
    /// let Some(NodeKind::ErrorMark(inside)) = last else {
    ///     return Err("nothing is marked".into());
    /// };
    /// assert!(matches!(inside.kind(), NodeKind::Fraction { .. }));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn marked(&self, place: Place) -> Option<PresentationTree> {
        let shown = shown(&self.root);
        let part = items_of_place(&shown, place).and_then(|items| {
            // Those that show the items are around each other, so the last one
            // is the innermost.
            let number = shown.iter().rposition(|one| one.covers(items))?;
            Some((number, items))
        });
        let (mut number, mut node) = match part {
            None => (0, mark(self.root.clone())?),
            Some((number, items)) => (number, shown.get(number)?.marked(items)?),
        };
        // The nodes around it hold the marked one instead.
        while let Some((around, child)) = shown.get(number)?.parent {
            let parent = shown.get(around)?.node;
            let mut children: Vec<Node> = parent.children().cloned().collect();
            *children.get_mut(child)? = node;
            node = with_children(parent, children)?;
            number = around;
        }
        Some(PresentationTree::new(node))
    }
}

/// An error mark around `node`.
fn mark(node: Node) -> Option<Node> {
    Node::new(NodeKind::ErrorMark(node), Origin::Frame).ok()
}

/// A node of a tree and the items that it shows.
struct Shown<'a> {
    node: &'a Node,
    /// The number of the node around it and which of its children it is.
    parent: Option<(usize, usize)>,
    /// `None` for a node that a presentation adds itself.
    items: Option<Fragment>,
}

impl Shown<'_> {
    fn covers(&self, items: Fragment) -> bool {
        self.items.is_some_and(|own| {
            own.block() == items.block() && own.start() <= items.start() && items.end() <= own.end()
        })
    }

    /// The node with a mark around those of its children that show `items`, or
    /// around itself when these are all or it is no row.
    fn marked(&self, items: Fragment) -> Option<Node> {
        let whole = || mark(self.node.clone());
        let (NodeKind::Row(nodes), Origin::Fragment(own)) = (self.node.kind(), self.node.origin())
        else {
            return whole();
        };
        let block = own.block();
        let mut start = own.start();
        // The first and the last of the nodes, and where they start and end.
        let mut run: Option<(usize, usize, usize, usize)> = None;
        for (number, node) in nodes.iter().enumerate() {
            let Some(shown) = items_of(
                node,
                Some(Position {
                    block,
                    index: start,
                }),
            ) else {
                continue;
            };
            if shown.start() < items.end() && items.start() < shown.end() {
                let (first, from) = run.map_or((number, shown.start()), |run| (run.0, run.2));
                run = Some((first, number, from, shown.end()));
            }
            start = shown.end();
        }
        let (first, last, from, to) = run?;
        if (from, to) == (own.start(), own.end()) {
            return whole();
        }
        let marked = nodes.get(first..=last)?.to_vec();
        let origin = Origin::Fragment(Fragment::between(block, from, to));
        let marked = mark(Node::new(NodeKind::Row(marked), origin).ok()?)?;
        let mut row = nodes.get(..first)?.to_vec();
        row.push(marked);
        row.extend_from_slice(nodes.get(last + 1..)?);
        Node::new(NodeKind::Row(row), self.node.origin()).ok()
    }
}

/// The items that `node` shows, which starts at `start` of its block when it
/// stands in a row.
fn items_of(node: &Node, start: Option<Position>) -> Option<Fragment> {
    match node.origin() {
        Origin::Fragment(items) => Some(items),
        Origin::Frame => None,
        Origin::Template(_) => {
            let Position { block, index } = start?;
            // The item of a superscript stands behind its base, which has the
            // origin of its items when it is a superscript itself.
            let item = match node.kind() {
                NodeKind::Superscript { base, .. } => items_of(base, start)?.end(),
                _ => index,
            };
            Some(Fragment::between(block, index, item + 1))
        }
    }
}

/// The nodes of the tree with the root `root`, each before those in it.
fn shown(root: &Node) -> Vec<Shown<'_>> {
    let mut shown: Vec<Shown<'_>> = Vec::with_capacity(root.count());
    let mut waiting = vec![(root, None, None)];
    while let Some((node, parent, start)) = waiting.pop() {
        let items = items_of(node, start);
        let number = shown.len();
        shown.push(Shown {
            node,
            parent,
            items,
        });
        // Where the next child starts, for the children in the same block.
        let mut next = match (node.kind(), node.origin()) {
            (NodeKind::Row(_), Origin::Fragment(items)) => Some(start_of(items)),
            (NodeKind::Superscript { .. }, _) => start,
            _ => None,
        };
        let first = waiting.len();
        for (child, inside) in node.children().enumerate() {
            waiting.push((inside, Some((number, child)), next));
            let after = items_of(inside, next).map(|items| Position {
                block: items.block(),
                index: items.end(),
            });
            next = after.or(next);
        }
        if let Some(children) = waiting.get_mut(first..) {
            children.reverse();
        }
    }
    shown
}

fn start_of(items: Fragment) -> Position {
    Position {
        block: items.block(),
        index: items.start(),
    }
}

/// The items that `place` is about, at least one. `None` for the whole line and
/// for a place in a block that is empty or not there.
fn items_of_place(shown: &[Shown<'_>], place: Place) -> Option<Fragment> {
    let position = match place {
        Place::Line => return None,
        Place::Fragment(items) if items.start() < items.end() => return Some(items),
        Place::Fragment(items) => start_of(items),
        Place::Position(position) => position,
    };
    let last = last_item(shown, position.block)?;
    let item = position.index.min(last);
    Some(Fragment::between(position.block, item, item + 1))
}

/// The last item of the block `block`.
fn last_item(shown: &[Shown<'_>], block: NodeId) -> Option<usize> {
    let items = shown.iter().filter_map(|one| one.items);
    let ends = items
        .filter(|items| items.block() == block)
        .map(Fragment::end);
    ends.max()?.checked_sub(1)
}

#[cfg(test)]
mod tests;
