//! Laying a formula out again after a change.
//!
//! The nodes of the new tree are compared with those of an earlier one, and a
//! node that is the same with all nodes below it takes its shape, and what is
//! drawn for it, from there. Origins are not compared: after a character at
//! the start of a line all others have new ones, and look as they did.

use kosmo_math_model::presentation::NodeKind;

use crate::boxes::{MathBoxes, NodeBox};
use crate::stretch::PlacedPiece;
use crate::tree::{Cell, Drawn, Engine, Shape, TooLarge, growing, is_mark, item_from};

/// What it took to lay out a formula.
#[cfg(feature = "call-probes")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MathWork {
    /// How often a node was looked at to compare it with one of the earlier
    /// layout, and once more for each node to give it its place.
    pub visited: usize,
    /// The nodes whose boxes were computed and not taken from the earlier
    /// layout. The signs of a row that grow, and the rows and error marks in
    /// it that give way to their nodes, belong to the row and do not count.
    pub laid_out: usize,
    /// How often the metrics were asked for a glyph of a character.
    pub glyphs: usize,
}

/// What the nodes of a formula draw and where their characters start.
///
/// The nodes add to the lists from the last one to the root. So what a node
/// and all nodes below it have is one stretch of each list, but for what the
/// row around it adds: the signs that grow and the lines of error marks.
pub(crate) struct Lists {
    /// Where the characters of each token start, from its left end.
    pub(crate) lefts: Vec<i32>,
    pub(crate) parts: Vec<Drawn>,
    pub(crate) pieces: Vec<PlacedPiece>,
    /// How long the lists are after each node, and nothing after the last one.
    filled: Vec<Lengths>,
    #[cfg(feature = "call-probes")]
    pub(crate) work: MathWork,
}

/// How long each of the lists is.
#[derive(Clone, Copy, Default)]
struct Lengths {
    lefts: usize,
    parts: usize,
    pieces: usize,
}

impl Lists {
    /// Empty lists for `nodes` nodes.
    pub(crate) fn of(nodes: usize) -> Lists {
        Lists {
            lefts: Vec::new(),
            parts: Vec::new(),
            pieces: Vec::new(),
            filled: vec![Lengths::default(); nodes + 1],
            #[cfg(feature = "call-probes")]
            work: MathWork::default(),
        }
    }

    fn lengths(&self) -> Lengths {
        Lengths {
            lefts: self.lefts.len(),
            parts: self.parts.len(),
            pieces: self.pieces.len(),
        }
    }

    /// Notes that the node `index` has added what it has.
    pub(crate) fn fill(&mut self, index: usize) {
        self.filled[index] = self.lengths();
    }
}

impl Engine<'_> {
    /// Gives the node `index` and those below it the shapes and the places of
    /// the node `old` of `previous` and those below it, which are the same.
    pub(crate) fn take(
        &mut self,
        index: usize,
        previous: &MathBoxes,
        old: usize,
    ) -> Result<(), TooLarge> {
        let (lists, end) = (&previous.lists, previous.boxes[old].cell.end);
        let (from, to, start) = (lists.filled[end], lists.filled[old], self.lists.lengths());
        // Where something of the old lists is in the new ones.
        let left_at = |place: usize| place - from.lefts + start.lefts;
        let part_at = |place: usize| place - from.parts + start.parts;
        let piece_at = |place: usize| place - from.pieces + start.pieces;
        self.lists
            .lefts
            .extend_from_slice(&lists.lefts[from.lefts..to.lefts]);
        self.lists
            .pieces
            .extend_from_slice(&lists.pieces[from.pieces..to.pieces]);
        for part in &lists.parts[from.parts..to.parts] {
            self.draw(match *part {
                Drawn::Stack {
                    pieces: (first, last),
                    left,
                } => Drawn::Stack {
                    pieces: (piece_at(first), piece_at(last)),
                    left,
                },
                part => part,
            })?;
        }
        for (own, other) in (index..).zip(old..end) {
            let Cell {
                shape, left, rise, ..
            } = previous.boxes[other].cell;
            let (lefts, parts) = (shape.lefts, shape.parts);
            self.place(own, left, rise);
            self.cells[own].shape = Shape {
                parts: (part_at(parts.0), part_at(parts.1)),
                // Only the shape of a token has a stretch of this list.
                lefts: if lefts.0 < lefts.1 {
                    (left_at(lefts.0), left_at(lefts.1))
                } else {
                    (0, 0)
                },
                ..shape
            };
            let filled = lists.filled[other];
            self.lists.filled[own] = Lengths {
                lefts: left_at(filled.lefts),
                parts: part_at(filled.parts),
                pieces: piece_at(filled.pieces),
            };
        }
        Ok(())
    }

    /// The nodes that take their shapes from nodes of `previous`, in reading
    /// order and each with that node. Those below such a node do so with it.
    pub(crate) fn same_nodes(&mut self, previous: &MathBoxes) -> Vec<(usize, usize)> {
        let mut pairs = Pairs {
            new: &self.cells,
            old: &previous.boxes,
            partners: vec![None; self.cells.len()],
            #[cfg(feature = "call-probes")]
            compared: 0,
        };
        pairs.compare();
        let same = pairs.same();
        #[cfg(feature = "call-probes")]
        {
            self.lists.work.visited += pairs.compared;
        }
        same
    }
}

/// The nodes of a new tree while they are compared with those of an old one.
struct Pairs<'a> {
    new: &'a [Cell],
    old: &'a [NodeBox],
    /// For each new node the old one that it is like, but for the nodes below
    /// the two.
    partners: Vec<Option<usize>>,
    #[cfg(feature = "call-probes")]
    compared: usize,
}

impl Pairs<'_> {
    /// Finds a partner for each new node that has one, a node before those
    /// below it.
    fn compare(&mut self) {
        let (new, old) = (self.new, self.old);
        self.align(&[0], &[0]);
        for index in 0..new.len() {
            let Some(other) = self.partners[index] else {
                continue;
            };
            let own = &new[index];
            // What stands alone in a slot has no row around it, and a mark
            // can be new. So the two are not alike, but what is in them is.
            let kind = |cell: &Cell| (cell.is_open(), is_mark(cell));
            if !own.loose && kind(own) != kind(&old[other].cell) {
                self.partners[index] = None;
                self.align(&line_in(new, index), &line_in(old, other));
            }
            let Some(other) = self.partners[index] else {
                continue;
            };
            if !self.are_alike(index, other) {
                self.partners[index] = None;
            } else if !own.loose {
                self.align(&items(new, index), &items(old, other));
            }
        }
    }

    /// Makes partners of the nodes `new` and `old`, which stand side by side:
    /// each of the one after the other when they are as many, and otherwise
    /// from both ends as far as they are the same. How much alike partners are
    /// is still to be seen.
    fn align(&mut self, new: &[usize], old: &[usize]) {
        let least = new.len().min(old.len());
        let (mut front, mut back) = (0, 0);
        if new.len() == old.len() {
            front = least;
        }
        while front < least && self.are_same(new[front], old[front]) {
            front += 1;
        }
        while front + back < least
            && self.are_same(new[new.len() - 1 - back], old[old.len() - 1 - back])
        {
            back += 1;
        }
        let ends = (new.len() - back, old.len() - back);
        let first = new[..front].iter().zip(&old[..front]);
        let last = new[ends.0..].iter().zip(&old[ends.1..]);
        for (new, old) in first.chain(last) {
            let (mut own, mut other) = (*new, *old);
            self.partners[own] = Some(other);
            // The rows and marks that begin with it and give way to it.
            while let (Some(before), Some(old_before)) = (own.checked_sub(1), other.checked_sub(1))
                && self.new[before].loose
                && self.old[old_before].cell.loose
            {
                (own, other) = (before, old_before);
                self.partners[own] = Some(other);
            }
        }
    }

    /// Whether the new node `index` and the old node `other` are the same but
    /// for the nodes below them and for their origins.
    fn are_alike(&mut self, index: usize, other: usize) -> bool {
        #[cfg(feature = "call-probes")]
        {
            self.compared += 1;
        }
        let (own, other) = (&self.new[index], &self.old[other].cell);
        let same_kind = match (own.node.kind(), other.node.kind()) {
            // Without nodes below it in the list, all that it holds counts.
            (one, two) if own.end == index + 1 => one == two,
            (NodeKind::Table(one), NodeKind::Table(two)) => one.columns() == two.columns(),
            (one, two) => one.name() == two.name(),
        };
        same_kind && own.style == other.style
    }

    /// Whether as many nodes are below the new node `index` as below the old
    /// node `other`.
    fn are_as_large(&self, index: usize, other: usize) -> bool {
        self.new[index].end - index == self.old[other].cell.end - other
    }

    /// Whether the two and all nodes below them are the same. Each has to have
    /// as many nodes below it as the other, so rows in them have as many nodes
    /// too, and nothing in them is compared like this once more.
    fn are_same(&mut self, index: usize, other: usize) -> bool {
        (index..self.new[index].end)
            .zip(other..)
            .all(|(own, other)| self.are_as_large(own, other) && self.are_alike(own, other))
    }

    /// The new nodes that are the same as their partners with all nodes below
    /// them, without those below another one.
    fn same(&self) -> Vec<(usize, usize)> {
        let mut same: Vec<bool> = (0..)
            .zip(&self.partners)
            .map(|(index, old)| old.is_some_and(|old| self.are_as_large(index, old)))
            .collect();
        for index in (0..self.new.len()).rev() {
            let Some(parent) = self.new[index].parent else {
                continue;
            };
            // The partner has to stand in the same place below its parent.
            let place = self.partners[parent].map(|old| old + index - parent);
            same[parent] &= same[index] && self.partners[index] == place;
        }
        let mut found = Vec::new();
        let mut index = 0;
        while let Some(own) = self.new.get(index) {
            // Loose nodes and signs that grow get their shapes from their row. A
            // sign that stands alone here can have had one before.
            let is_apart = !own.loose && growing(own).is_none();
            match self.partners[index] {
                Some(old) if same[index] && is_apart => {
                    found.push((index, old));
                    index = own.end;
                }
                _ => index += 1,
            }
        }
        found
    }
}

/// The nodes that stand in the node `index`, which is not loose: in a row
/// those that stand there by themselves, and otherwise the children.
fn items<C: AsRef<Cell>>(cells: &[C], index: usize) -> Vec<usize> {
    let end = cells[index].as_ref().end;
    let first = item_from(cells, index + 1, end);
    core::iter::successors(first, |item| {
        item_from(cells, cells[*item].as_ref().end, end)
    })
    .collect()
}

/// The nodes that stand side by side in the place of the node `index`, which
/// is not loose: those in it when it is open, and otherwise it alone.
fn line_in<C: AsRef<Cell>>(cells: &[C], mut index: usize) -> Vec<usize> {
    while is_mark(cells[index].as_ref()) {
        index += 1;
    }
    if cells[index].as_ref().is_open() {
        items(cells, index)
    } else {
        vec![index]
    }
}
