//! What a formula that is laid out answers about cursors, fragments and
//! points.
//!
//! A line here is what stands on one baseline side by side: the nodes of a
//! row, those of the rows in it, and the base of a script. A numerator, an
//! exponent, a radicand, a cell of a table and a condition of a list each have a
//! line of their own.
//! The number of a line is that of its first node. When a formula is broken, the
//! line of its nodes is the one of its lines that they are on.

use alloc::collections::BTreeMap;

use kosmo_math_model::presentation::NodeKind;
use kosmo_math_model::{Fragment, NodeId, Origin, Position};
use kosmo_types::{Fx, Point, Rect};

use crate::boxes::{MathBoxes, NodeBox, point, size_of};
use crate::break_lines::Lines;
use crate::sizes::{MathSizes, bound, fx};
use crate::tree::{Reach, opens_table};

/// A place where a cursor stands, between two items of a block or at an end of
/// it, or all places inside a token of several items.
#[derive(Clone, Copy)]
pub(crate) struct Stop {
    /// The position, or the first of those inside the token.
    at: Position,
    /// The token when these are the places inside it.
    token: Option<usize>,
    /// How far to the right it is. The places inside a token are no farther to
    /// the left than this.
    pub(crate) x: i32,
    /// The number of its line.
    line: usize,
    /// The nodes before and after it that a cursor enters from here.
    beside: [Option<usize>; 2],
}

/// The nodes that decide how far to the right a place is.
#[derive(Clone, Copy, Default)]
struct Around {
    /// The outermost node that ends at the place.
    before: Option<usize>,
    /// The outermost node that starts at the place.
    after: Option<usize>,
    /// The first hole at the place.
    hole: Option<usize>,
    /// The last root or table before the place on its line.
    shape: Option<usize>,
}

/// Finds the places for a cursor in a formula, in reading order. The ends of a
/// list that are not those of its conditions come after the list.
///
/// Only the nodes with a source count. What a node covers of a block follows
/// from its origin or, for a template, from the nodes before it in its row.
struct Finder<'a> {
    boxes: &'a mut [NodeBox],
    broken: &'a Lines,
    places: Vec<(Stop, Around)>,
    /// The numbers of the places that are not inside a token.
    known: BTreeMap<(NodeId, usize), usize>,
    /// Where each node starts, if it is known.
    starts: Vec<Option<Position>>,
    /// Where the next node in each node starts, if it covers items of the same
    /// block.
    next: Vec<Option<Position>>,
    /// For each line, the last root or table on it.
    shapes: Vec<Option<usize>>,
    /// For each root and table, the numbers of the places where its slots end,
    /// and for each list those where its conditions end.
    ends: Vec<Vec<usize>>,
}

/// The places for a cursor in the formula of `boxes`, whose lines and items
/// this finds as well.
pub(crate) fn stops_of(boxes: &mut [NodeBox], broken: &Lines, sizes: MathSizes) -> Vec<Stop> {
    let mut finder = Finder {
        broken,
        places: Vec::with_capacity(2 * boxes.len()),
        known: BTreeMap::new(),
        starts: vec![None; boxes.len()],
        next: vec![None; boxes.len()],
        shapes: vec![None; boxes.len()],
        ends: vec![Vec::new(); boxes.len()],
        boxes,
    };
    let mut open: Vec<usize> = Vec::new();
    for index in 0..finder.boxes.len() {
        while let Some(last) = open.pop_if(|last| finder.boxes[*last].cell.end <= index) {
            finder.leave(last);
        }
        finder.enter(index);
        open.push(index);
    }
    while let Some(last) = open.pop() {
        finder.leave(last);
    }
    finder.finish(sizes)
}

impl Finder<'_> {
    /// Meets the node `index` before the nodes in it.
    fn enter(&mut self, index: usize) {
        let own = &self.boxes[index];
        let parent = own.cell.parent.filter(|parent| {
            let is_base = index == parent + 1;
            let kind = self.boxes[*parent].cell.node.kind();
            is_line(kind) || is_base && is_script(kind)
        });
        let origin = own.cell.node.origin();
        let start = match origin {
            Origin::Fragment(items) => Some(position(items.block(), items.start())),
            _ => parent.and_then(|parent| self.next[parent]),
        };
        let line = parent.map_or(index, |parent| self.boxes[parent].line);
        let line = self.broken.of(line, index);
        self.boxes[index].line = line;
        self.starts[index] = start;
        let kind = self.boxes[index].cell.node.kind();
        self.next[index] = start.filter(|_| !is_shape(&self.boxes[index]));

        let is_hole = matches!(kind, NodeKind::Hole(_));
        let is_token = self.boxes[index].cell.end == index + 1;
        // A script is entered from behind its base, not from before it.
        let entered = holder(self.boxes, index).filter(|_| !is_script(kind));
        let covers = match origin {
            // The conditions of a list cover its items, each on its own line.
            _ if is_list(kind) => 0,
            Origin::Fragment(items) => items.len(),
            Origin::Template(_) => 1,
            Origin::Frame => 0,
        };
        let Some(start) = start.filter(|_| covers > 0 || is_hole && origin != Origin::Frame) else {
            return;
        };
        let number = self.place(start, line);
        let (stop, around) = &mut self.places[number];
        if is_hole {
            // The first one is what the cursor stands at, also in a slot of
            // the node that starts here.
            if around.hole.is_none() {
                self.move_to(number, line);
                self.places[number].1.hole = Some(index);
            }
        } else if stop.line == line {
            around.after.get_or_insert(index);
            // Of several nodes the innermost, such as the base of a script.
            stop.beside[1] = entered;
        }
        if is_token && covers > 1 {
            let stop = Stop {
                at: position(start.block, start.index + 1),
                token: Some(index),
                x: 0,
                line,
                beside: [None; 2],
            };
            self.places.push((stop, self.nothing_on(line)));
        }
    }

    /// Leaves the node `index` after the nodes in it.
    fn leave(&mut self, index: usize) {
        let own = &self.boxes[index];
        // It can end on another line than it starts on.
        let line = self.broken.of(own.line, own.cell.end - 1);
        let parent = own.cell.parent;
        let (kind, origin) = (own.cell.node.kind(), own.cell.node.origin());
        let end = match origin {
            Origin::Fragment(items) => Some(position(items.block(), items.end())),
            Origin::Template(_) if is_script(kind) => self.next[index].map(following),
            Origin::Template(_) => self.starts[index].map(following),
            Origin::Frame if is_line(kind) || is_script(kind) => self.next[index],
            Origin::Frame => None,
        };
        if ends_with_slot(kind) {
            self.shapes[line] = Some(index);
        }
        let entered = holder(self.boxes, index);
        let start = self.starts[index];
        let items = match (start, end) {
            _ if origin == Origin::Frame || is_list(kind) => None,
            (Some(start), Some(end)) if start.block == end.block => {
                Fragment::new(start.block, start.index..end.index)
            }
            _ => None,
        };
        self.boxes[index].items = items;
        self.end_list(index);
        let covered = items.filter(|items| !items.is_empty());
        if let (Some(end), Some(_)) = (end, covered) {
            let number = self.place(end, line);
            // A cursor beside a hole stands before the hole.
            if self.places[number].1.hole.is_none() {
                // The node can end with one of a line in it.
                self.move_to(number, line);
                let (stop, around) = &mut self.places[number];
                around.before = Some(index);
                if entered.is_some() {
                    stop.beside[0] = entered;
                }
            }
        }

        let (Some(parent), Some(end)) = (parent, end) else {
            return;
        };
        let around = &self.boxes[parent];
        let kind = around.cell.node.kind();
        let number = self.known.get(&(end.block, end.index)).copied();
        if is_script(kind) && index == parent + 1 {
            self.next[parent] = Some(end);
            // Not from a hole in a slot of the base.
            if let Some(number) = number.filter(|number| self.places[*number].0.line == line) {
                self.places[number].0.beside[1] = Some(parent);
            }
        } else if ends_with_slot(kind) || is_list(kind) {
            self.ends[parent].extend(number);
        } else if is_line(kind) && !is_shape(around) {
            self.next[parent] = Some(end);
        }
    }

    /// If the node `index` is a list, makes a cursor at an end of it that of
    /// the condition there when the `and(` or the `)` of the list is in between:
    /// the list has no line of its own.
    fn end_list(&mut self, index: usize) {
        let own = &self.boxes[index].cell;
        let (true, Origin::Fragment(items)) = (is_list(own.node.kind()), own.node.origin()) else {
            return;
        };
        // An error mark around the condition does not say where it starts.
        let first = (index + 1..own.end).find_map(|node| self.starts[node]);
        let first = first.and_then(|at| self.known.get(&(at.block, at.index)).copied());
        let last = self.ends[index].last().copied();
        for (end, condition) in [(items.start(), first), (items.end(), last)] {
            let Some(condition) = condition else {
                continue;
            };
            let (stop, around) = self.places[condition];
            let at = position(items.block(), end);
            let places = &mut self.places;
            self.known.entry((at.block, at.index)).or_insert_with(|| {
                places.push((Stop { at, ..stop }, around));
                places.len() - 1
            });
        }
    }

    /// Moves the place with the number `number` to the line `line`, on which
    /// no node is at it yet, unless it is there.
    fn move_to(&mut self, number: usize, line: usize) {
        let nothing = self.nothing_on(line);
        let (stop, around) = &mut self.places[number];
        if stop.line != line {
            stop.line = line;
            stop.beside = [None; 2];
            *around = nothing;
        }
    }

    /// The number of the place `at`, which is on the line `line` unless it was
    /// met before.
    fn place(&mut self, at: Position, line: usize) -> usize {
        let nothing = self.nothing_on(line);
        let places = &mut self.places;
        *self.known.entry((at.block, at.index)).or_insert_with(|| {
            let stop = Stop {
                at,
                token: None,
                x: 0,
                line,
                beside: [None; 2],
            };
            places.push((stop, nothing));
            places.len() - 1
        })
    }

    /// What is around a place on the line `line` that no node is at yet.
    fn nothing_on(&self, line: usize) -> Around {
        Around {
            shape: self.shapes[line],
            ..Around::default()
        }
    }

    /// The places, each as far to the right as the nodes around it say.
    fn finish(self, sizes: MathSizes) -> Vec<Stop> {
        let mut stops: Vec<Stop> = Vec::with_capacity(self.places.len());
        for (mut stop, around) in self.places {
            let left = |index: usize| self.boxes[index].x;
            let right = |index: usize| self.boxes[index].right;
            stop.x = match (stop.token.or(around.hole), around.before, around.after) {
                (Some(own), _, _) => left(own),
                (None, Some(before), Some(after)) => right(before).midpoint(left(after)),
                (None, Some(before), None) => right(before),
                (None, None, Some(after)) => left(after),
                (None, None, None) => 0,
            };
            // A cursor after a root or a table, or after what follows it, is
            // apart from those at the ends of its slots, which were met before.
            let ends = around.shape.into_iter().flat_map(|shape| &self.ends[shape]);
            let inside = ends.filter_map(|number| stops.get(*number));
            if let Some(inside) = inside.map(|stop| stop.x).max() {
                let level = self.boxes[stop.line].cell.style.level;
                let apart = fx(1, sizes.at(level).units(), 18);
                stop.x = stop.x.max(bound(inside + apart));
            }
            stops.push(stop);
        }
        stops
    }
}

/// Whether the nodes in a node of `kind` stand on the line of the node.
fn is_line(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::Row(_) | NodeKind::ErrorMark(_))
}

/// Whether `kind` is a base with scripts. The base is on the line of the node.
fn is_script(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Superscript { .. } | NodeKind::Subscript { .. } | NodeKind::SubSuperscript { .. }
    )
}

fn is_list(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::ConditionList(_))
}

fn is_root(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::SquareRoot(_) | NodeKind::NthRoot { .. })
}

/// Whether nothing is drawn after the last slot of a node of `kind`, which
/// can be as high as the line of the node.
fn ends_with_slot(kind: &NodeKind) -> bool {
    is_root(kind) || matches!(kind, NodeKind::Table(_))
}

/// Whether `own` is a row that is a template, bars or a piecewise value. The
/// nodes in it are in other blocks than the row.
fn is_shape(own: &NodeBox) -> bool {
    let node = &own.cell.node;
    matches!(node.kind(), NodeKind::Row(_)) && matches!(node.origin(), Origin::Template(_))
}

/// The node whose slots a cursor beside the node `index` can enter: the node
/// itself, or the table of a piecewise value.
fn holder(boxes: &[NodeBox], index: usize) -> Option<usize> {
    let kind = boxes[index].cell.node.kind();
    match kind {
        NodeKind::Fraction { .. } | NodeKind::Table(_) => Some(index),
        NodeKind::Row(_) => {
            let brace = boxes.get(index + 1)?;
            let table = brace.cell.end;
            let holds = opens_table(&brace.cell)
                && table < boxes[index].cell.end
                && matches!(boxes[table].cell.node.kind(), NodeKind::Table(_));
            holds.then_some(table)
        }
        _ => (is_script(kind) || is_root(kind)).then_some(index),
    }
}

const fn position(block: NodeId, index: usize) -> Position {
    Position { block, index }
}

/// The position after the item that is after `at`.
const fn following(at: Position) -> Position {
    position(at.block, at.index.saturating_add(1))
}

/// The part of a line that a selection covers.
struct Covered {
    line: usize,
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

impl MathBoxes {
    /// Where the cursor stands at the position `at`: a line of no width, one em
    /// of the size of its line high, three quarters of it above the baseline.
    /// `None` for a position that the formula does not have, and between two
    /// characters of a line of text of which neither is drawn.
    ///
    /// Between two nodes the cursor is in the middle of the space between them
    /// and beside a hole before the hole. Inside a node of several characters
    /// it is between two of them, or, when it draws another number of
    /// characters than it has, at an equal part of its width. After a root or
    /// a table it is at least 1/18 em behind the cursors at the ends of its
    /// slots, so that it is seen whether it is in there.
    pub fn caret(&self, at: Position) -> Option<Rect> {
        let (stop, x) = self.stop_at(at)?;
        let (top, bottom) = self.room(stop.line);
        Some(Rect::new(point(x, top), size_of(0, bottom - top)))
    }

    /// The position whose cursor is closest to `point`. Of two that are as
    /// close, it is the one whose middle is closer in height, and then the
    /// first in reading order, but that of a condition rather than an end of
    /// its list. In a formula without a position it is the start of the block 0.
    pub fn hit(&self, point: Point) -> Position {
        let (x, y) = (i64::from(point.x.units()), i64::from(point.y.units()));
        let distance = |stop: &Stop| {
            let (at, own) = self.closest(stop, x);
            let (top, bottom) = self.room(stop.line);
            let (top, bottom) = (i64::from(top), i64::from(bottom));
            let across = x.abs_diff(own.into());
            let along = y.abs_diff(y.clamp(top, bottom));
            let middle = top + (bottom - top) / 2;
            // Neither square is above 2^63.
            let apart = across * across + along * along;
            (apart, y.abs_diff(middle), at)
        };
        let closest = self
            .stops
            .iter()
            .map(distance)
            .min_by_key(|(apart, middle, _)| (*apart, *middle));
        closest.map_or(position(NodeId::new(0), 0), |(_, _, at)| at)
    }

    /// The rectangles that show the items `fragment` selected, one for each
    /// line that has some of them, in reading order. In a formula of an editing
    /// structure that is at most one. It is as high as the nodes and as a
    /// cursor on that line, and reaches from the cursor at the one end of the
    /// fragment to that at the other, or as far as the nodes do.
    pub fn selection(&self, fragment: Fragment) -> Vec<Rect> {
        let mut lines: Vec<Covered> = Vec::new();
        let mut index = 0;
        while let Some(own) = self.boxes.get(index) {
            index += 1;
            let Some(items) = own.items.filter(|items| items.block() == fragment.block()) else {
                continue;
            };
            let (start, end) = (
                items.start().max(fragment.start()),
                items.end().min(fragment.end()),
            );
            if start >= end {
                continue;
            }
            let is_token = own.cell.end == index;
            if items.len() == end - start {
                for part in self.parts_of(index - 1) {
                    let part = &self.boxes[part];
                    let line = self.lines.of(own.line, part.cell.end - 1);
                    self.cover(&mut lines, line, part, [part.x, part.right]);
                }
                index = own.cell.end;
            } else if is_token {
                let x = |place: usize, edge: i32| {
                    let at = position(items.block(), place);
                    self.stop_at(at).map_or(edge, |(_, x)| x)
                };
                let left = if start == items.start() {
                    own.x
                } else {
                    x(start, own.x)
                };
                let right = if end == items.end() {
                    own.right
                } else {
                    x(end, own.right)
                };
                self.cover(&mut lines, own.line, own, [left, right]);
            } else if end == items.end() && self.is_template_with_a_base(own) {
                // The template of a script without its base is the script.
                let mut script = self.boxes[index].cell.end;
                while script < own.cell.end {
                    let part = &self.boxes[script];
                    self.cover(&mut lines, own.line, part, [part.x, part.right]);
                    script = part.cell.end;
                }
            }
        }
        for (place, is_end) in [(fragment.start(), false), (fragment.end(), true)] {
            let Some((stop, x)) = self.stop_at(position(fragment.block(), place)) else {
                continue;
            };
            if let Some(line) = lines.iter_mut().find(|line| line.line == stop.line) {
                if is_end {
                    line.right = line.right.max(x);
                } else {
                    line.left = line.left.min(x);
                }
            }
        }
        let rect = |line: Covered| {
            let size = size_of(line.right - line.left, line.bottom - line.top);
            Rect::new(point(line.left, line.top), size)
        };
        lines.into_iter().map(rect).collect()
    }

    /// The position to which the cursor moves from `from` when it goes one line
    /// up or down and stays as close to `x` as it can. `None` when no line of
    /// the formula is there: the cursor leaves the formula. It is also `None`
    /// when [`caret`](Self::caret) has no cursor at `from`.
    ///
    /// The cursor enters a fraction, a root, a script or a table right beside
    /// it when one of its slots is on that side, and with one on each side of
    /// it the one with the position closer to `x`. Otherwise it goes from the
    /// slot that it is in to the next one of the same node, or to the line of
    /// that node, or does the same from the slot around it. From a line of a
    /// formula that is broken it goes to the next one of these. Which side
    /// something is on goes by its baseline and that of the line of `from`.
    pub fn vertical(&self, from: Position, x: Fx, up: bool) -> Option<Position> {
        let (from, _) = self.stop_at(from)?;
        let height = self.boxes[from.line].y;
        let x = i64::from(x.units());
        // How far the baseline of a line is on that side.
        let aside = |line: usize| {
            let own = self.boxes[line].y;
            let far = if up { height - own } else { own - height };
            (far > 0).then_some(far)
        };
        let in_slot_of = |node: usize| {
            self.nearest(x, |line| {
                let formula = self.lines.formula_of(line);
                aside(line).filter(|_| self.boxes[formula].cell.parent == Some(node))
            })
        };
        let entered = from.beside.map(|node| node.and_then(in_slot_of));
        let nearest = entered.into_iter().flatten().min_by_key(|(far, _)| *far);
        if let Some((_, at)) = nearest {
            return Some(at);
        }
        let mut line = from.line;
        loop {
            // Another line of the same formula, when it is broken.
            let formula = self.lines.formula_of(line);
            let beside = |other: usize| self.lines.formula_of(other) == formula;
            if let Some((_, at)) = self.nearest(x, |other| aside(other).filter(|_| beside(other))) {
                return Some(at);
            }
            let node = self.boxes[formula].cell.parent?;
            // A degree is not above the radicand but in front of it.
            let is_root = is_root(self.boxes[node].cell.node.kind());
            let slot = (!is_root).then(|| in_slot_of(node)).flatten();
            line = self.boxes[node].line;
            let found =
                slot.or_else(|| self.nearest(x, |other| aside(other).filter(|_| other == line)));
            if let Some((_, at)) = found {
                return Some(at);
            }
        }
    }

    /// The boxes of the nodes that show `origin`: one for a template and for a
    /// range of items, but one for each hole at a place and one for each line
    /// that the node has a part on, and none for [`Origin::Frame`]. A box is as
    /// wide as the node and as high as its ink. A list has one box also when
    /// its conditions are broken.
    pub fn boxes_of(&self, origin: &Origin) -> Vec<Rect> {
        let mut found = Vec::new();
        for (index, own) in self.boxes.iter().enumerate() {
            let node = &own.cell.node;
            if *origin == Origin::Frame || node.origin() != *origin {
                continue;
            }
            // A row and the one node in it can have the same origin, which
            // then names the row. Holes at one place stand side by side.
            if found.is_empty() || matches!(node.kind(), NodeKind::Hole(_)) {
                found.extend(self.outlines(index));
            }
        }
        found
    }

    /// The origin of the innermost node whose box holds `point`, of two that
    /// lie over each other the one that is drawn later. On a part without a
    /// source it is that of the node around it. `None` outside of the box of
    /// the whole formula, and where no node around the point has a source.
    pub fn origin_at(&self, point: Point) -> Option<Origin> {
        // The box of the formula holds all others.
        let holds = |rect: Rect| rect.contains(point) == Some(true);
        let has = |index: &usize| self.outlines(*index).into_iter().any(holds);
        let last = (0..self.boxes.len()).rev().find(has);
        // Between two lines of a formula there is only the formula, or in a list
        // the condition.
        let between = || {
            let firsts = self.lines.iter().map(|line| (line.first, line.formula));
            let mut formulas = firsts.filter_map(|(first, own)| (first == own).then_some(own));
            formulas.find(|formula| around(&self.outlines(*formula)).is_some_and(holds))
        };
        let inner = last.filter(|index| !is_list(self.boxes[*index].cell.node.kind()));
        let mut index = inner.or_else(between).or(last)?;
        loop {
            let cell = &self.boxes[index].cell;
            match cell.node.origin() {
                Origin::Frame => index = cell.parent?,
                origin => return Some(origin),
            }
        }
    }

    /// The node `index`, or, when it is on several lines, the nodes in it that
    /// are on one.
    fn parts_of(&self, index: usize) -> Vec<usize> {
        let end = self.boxes[index].cell.end;
        let mut parts = Vec::new();
        let mut next = index;
        while next < end {
            let after = self.boxes[next].cell.end;
            if self.lines.part(next, after) {
                next += 1;
            } else {
                parts.push(next);
                next = after;
            }
        }
        parts
    }

    /// The boxes of the node `index`, one for each line that it is on. A list
    /// has one.
    fn outlines(&self, index: usize) -> Vec<Rect> {
        let mut outlines: Vec<Rect> = Vec::new();
        let mut last = None;
        for part in self.parts_of(index) {
            let line = self.lines.at(part).map(|line| line.first);
            let own = &self.boxes[part];
            match outlines.last_mut() {
                Some(outline) if last == line => *outline = joined(*outline, own.outline()),
                _ => outlines.push(own.outline()),
            }
            last = line;
        }
        if is_list(self.boxes[index].cell.node.kind()) {
            return around(&outlines).into_iter().collect();
        }
        outlines
    }

    /// The top and the bottom of a cursor on the line `line`.
    fn room(&self, line: usize) -> (i32, i32) {
        let own = &self.boxes[line];
        let size = self.sizes.at(own.cell.style.level).units();
        let top = bound(own.y - fx(3, size, 4));
        (top, bound(top + size))
    }

    /// The place for the cursor at `at`, or those inside the token that it is
    /// in, and how far to the right the cursor is.
    fn stop_at(&self, at: Position) -> Option<(&Stop, i32)> {
        let step_of = |stop: &Stop| {
            let step = at.index.checked_sub(stop.at.index)?;
            (stop.at.block == at.block && step < self.steps(stop)).then_some(step)
        };
        let mut found = self
            .stops
            .iter()
            .filter_map(|stop| Some((stop, step_of(stop)?)));
        let (stop, step) = found.next()?;
        Some((stop, self.x_of(stop, step)))
    }

    /// The number of the positions of `stop`.
    fn steps(&self, stop: &Stop) -> usize {
        let items = stop.token.and_then(|token| self.boxes[token].items);
        items.map_or(1, |items| items.len() - 1)
    }

    /// How far to the right the position of `stop` with the number `step` is.
    fn x_of(&self, stop: &Stop, step: usize) -> i32 {
        let Some(token) = stop.token else {
            return stop.x;
        };
        let own = &self.boxes[token];
        let items = self.steps(stop) + 1;
        let lefts = self.lefts_of(own);
        let left = if lefts.len() == items {
            lefts[step + 1]
        } else {
            let width = own.cell.shape.width;
            let share = u128::from(width.unsigned_abs()) * (step as u128 + 1) / items as u128;
            // It is not more than the width.
            i32::try_from(share).unwrap_or(width)
        };
        stop.x.max(bound(own.x + left))
    }

    /// The position of `stop` that is closest to `x`, the first one of those
    /// that are, and how far to the right it is.
    fn closest(&self, stop: &Stop, x: i64) -> (Position, i32) {
        // The first step, or the last, that is not to the left of `x`.
        let reaching = |x: i64| {
            let (mut from, mut to) = (0, self.steps(stop) - 1);
            while from < to {
                let middle = usize::midpoint(from, to);
                if i64::from(self.x_of(stop, middle)) < x {
                    from = middle + 1;
                } else {
                    to = middle;
                }
            }
            from
        };
        let mut step = reaching(x);
        if step > 0 {
            let (own, before) = (self.x_of(stop, step), self.x_of(stop, step - 1));
            if x.abs_diff(before.into()) <= x.abs_diff(own.into()) {
                step = reaching(before.into());
            }
        }
        let at = position(stop.at.block, stop.at.index + step);
        (at, self.x_of(stop, step))
    }

    /// The position closest to `x` on the lines that are the least far, as
    /// `far` tells of a line, and how far from `x` it is. Of two that are as
    /// close it is the first one, which is the left one.
    fn nearest(&self, x: i64, far: impl Fn(usize) -> Option<i32>) -> Option<(u64, Position)> {
        let found = self.stops.iter().filter_map(|stop| {
            let far = far(stop.line)?;
            let (at, own) = self.closest(stop, x);
            Some(((far, x.abs_diff(own.into())), at))
        });
        found
            .min_by_key(|(key, _)| *key)
            .map(|((_, away), at)| (away, at))
    }

    /// Whether `own` is a base with scripts that are a template, which covers
    /// one item after those of the base.
    fn is_template_with_a_base(&self, own: &NodeBox) -> bool {
        let node = &own.cell.node;
        is_script(node.kind()) && matches!(node.origin(), Origin::Template(_))
    }

    /// Adds what `own` covers of the line `line`, from and to a place, to
    /// `lines`.
    fn cover(&self, lines: &mut Vec<Covered>, line: usize, own: &NodeBox, [left, right]: [i32; 2]) {
        let (mut top, mut bottom) = self.room(line);
        if let Some(Reach {
            top: up,
            bottom: down,
        }) = own.cell.shape.reach
        {
            top = top.min(bound(own.y - up));
            bottom = bottom.max(bound(own.y - down));
        }
        if let Some(covered) = lines.iter_mut().find(|covered| covered.line == line) {
            covered.left = covered.left.min(left);
            covered.right = covered.right.max(right);
            covered.top = covered.top.min(top);
            covered.bottom = covered.bottom.max(bottom);
        } else {
            lines.push(Covered {
                line,
                left,
                right,
                top,
                bottom,
            });
        }
    }
}

/// The smallest rectangle around both.
fn joined(one: Rect, other: Rect) -> Rect {
    let ends = |rect: Rect| {
        let (from, size) = (rect.origin(), rect.size());
        let right = bound(from.x.units() + size.width().units());
        (right, bound(from.y.units() + size.height().units()))
    };
    let left = one.origin().x.min(other.origin().x).units();
    let top = one.origin().y.min(other.origin().y).units();
    let (right, bottom) = (
        ends(one).0.max(ends(other).0),
        ends(one).1.max(ends(other).1),
    );
    Rect::new(point(left, top), size_of(right - left, bottom - top))
}

/// The smallest rectangle around all of them.
fn around(rects: &[Rect]) -> Option<Rect> {
    rects.iter().copied().reduce(joined)
}

impl NodeBox {
    /// The box of the node, which is on one line. It has no height when nothing
    /// of it is drawn.
    fn outline(&self) -> Rect {
        let Reach { top, bottom } = self.cell.shape.reach.unwrap_or(Reach { top: 0, bottom: 0 });
        let [top, bottom] = [top, bottom].map(|edge| bound(self.y - edge));
        let size = size_of(self.right - self.x, bottom - top);
        Rect::new(point(self.x, top), size)
    }
}
