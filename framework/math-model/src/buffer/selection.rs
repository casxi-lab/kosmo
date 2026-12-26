//! Selecting across the slots of templates, and the way from hole to hole.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use super::{EditBuffer, line_tree, tree_of};
use crate::structure::{Content, NodeId, Position};
use crate::tree::{OpKind, Start};

impl EditBuffer {
    /// Moves the active end of the selection one item to the left; without a
    /// selection, starts one at the cursor.
    ///
    /// At the start of a slot the selection becomes the whole template in the
    /// block around it, with the anchor behind the template. A selection never
    /// holds a superscript without its base, so it can grow by more than one
    /// item. At the start of the line it changes nothing.
    pub fn extend_left(&mut self) {
        let Some(to) = self.cursor.index.checked_sub(1) else {
            if let Some((start, end)) = self.template_around() {
                self.cursor = start;
                self.anchor = Some(end.index);
            }
            return;
        };
        let anchor = self.anchor.unwrap_or(self.cursor.index);
        // From the right it can shrink to the base alone: no item lies between
        // `to` and an anchor before it.
        self.select(anchor, self.bases().cover(to, anchor));
    }

    /// Moves the active end of the selection one item to the right; without
    /// a selection, starts one at the cursor.
    ///
    /// At the end of a slot the selection becomes the whole template in the
    /// block around it, with the anchor before the template. A selection never
    /// holds a superscript without its base: the anchor moves to the left when
    /// the selection reaches a superscript, and a base that leaves the
    /// selection takes its superscripts along. At the end of the line it
    /// changes nothing.
    pub fn extend_right(&mut self) {
        if self.cursor.index >= self.block().len() {
            if let Some((start, end)) = self.template_around() {
                self.cursor = end;
                self.anchor = Some(start.index);
            }
            return;
        }
        let anchor = self.anchor.unwrap_or(self.cursor.index);
        let bases = self.bases();
        let mut to = self.cursor.index + 1;
        if to > anchor {
            self.select(bases.cover(anchor, to), to);
        } else {
            while bases.cover(to, anchor) != to {
                to += 1;
            }
            self.select(anchor, to);
        }
    }

    /// Moves the cursor to the nearest hole after it in reading order, in
    /// whichever block it is, and ends the selection. The holes are those that
    /// the line has when it is read from `start`, and those at the cursor do
    /// not count. Without a hole after it nothing changes and the answer is
    /// `false`.
    pub fn move_to_next_hole(&mut self, start: Start) -> bool {
        let content = self.structure.content();
        let holes = holes(content, start);
        let places = content.positions().into_iter();
        let hole = places
            .skip_while(|&place| place != self.cursor)
            .skip(1)
            .find(|&place| holes.contains(&key(place)));
        self.go_to(hole)
    }

    /// Moves the cursor to the nearest hole before it in reading order, as
    /// [`move_to_next_hole`](EditBuffer::move_to_next_hole) does to the one
    /// after it.
    pub fn move_to_previous_hole(&mut self, start: Start) -> bool {
        let content = self.structure.content();
        let holes = holes(content, start);
        let before = content.positions().into_iter();
        let hole = before
            .take_while(|&place| place != self.cursor)
            .filter(|&place| holes.contains(&key(place)))
            .last();
        self.go_to(hole)
    }

    /// Moves the cursor to the first hole that the line has when it is read
    /// from `start`, and ends the selection. Without a hole nothing changes and
    /// the answer is `false`.
    pub fn move_to_first_hole(&mut self, start: Start) -> bool {
        let tree = line_tree(self.structure.content(), start);
        self.go_to(tree.holes().first().map(|hole| hole.position))
    }

    fn go_to(&mut self, place: Option<Position>) -> bool {
        if let Some(place) = place {
            self.cursor = place;
            self.anchor = None;
        }
        place.is_some()
    }

    fn select(&mut self, anchor: usize, active: usize) {
        self.cursor.index = active;
        self.anchor = (anchor != active).then_some(anchor);
    }

    /// The start and the end of the template around the cursor, with the base
    /// of a superscript, in the block around it; `None` in the root.
    fn template_around(&self) -> Option<(Position, Position)> {
        let content = self.structure.content();
        let (place, _) = content.around(self.cursor.block)?;
        let end = place.index + 1;
        let start = Bases::of(content, place.block).cover(place.index, end);
        Some((
            Position {
                index: start,
                ..place
            },
            Position {
                index: end,
                ..place
            },
        ))
    }

    fn bases(&self) -> Bases {
        Bases::of(self.structure.content(), self.cursor.block)
    }
}

/// The superscripts of a block: the index of each and that at which its base
/// starts, which is its own when it has none.
struct Bases(Vec<(usize, usize)>);

impl Bases {
    fn of(content: &Content, block: NodeId) -> Bases {
        let items = content.block(block).unwrap_or_default();
        let tree = tree_of(content, block, items);
        let superscripts = tree.nodes().filter_map(|node| {
            let OpKind::Template(kind) = tree.kind(node) else {
                return None;
            };
            let at = tree.range(node)?.end() - 1;
            let base = tree.range(*tree.children(node).first()?)?;
            (kind.has_base() && base.block() == block).then_some((at, base))
        });
        let mut bases: Vec<(usize, usize)> = Vec::new();
        for (at, base) in superscripts {
            let start = match bases.last() {
                // A surplus bracket can stand between a missing base and the
                // superscript.
                _ if base.is_empty() => at,
                // The base is a superscript, which starts where its own base
                // does.
                Some(&(last, start)) if last + 1 == base.end() => start,
                _ => base.start(),
            };
            bases.push((at, start));
        }
        Bases(bases)
    }

    /// Where the items from `start` to `end` start once every superscript
    /// among them has its base. A superscript in a base has its own base there
    /// too, so none is missing afterwards.
    fn cover(&self, start: usize, end: usize) -> usize {
        let among = self.0.iter().filter(|(at, _)| (start..end).contains(at));
        among.map(|&(_, base)| base).fold(start, usize::min)
    }
}

/// The places of the holes of a line that is read from `start`.
fn holes(content: &Content, start: Start) -> BTreeSet<(NodeId, usize)> {
    let tree = line_tree(content, start);
    tree.holes().iter().map(|hole| key(hole.position)).collect()
}

const fn key(place: Position) -> (NodeId, usize) {
    (place.block, place.index)
}
