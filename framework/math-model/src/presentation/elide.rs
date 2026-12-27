//! Leaving out parts of a long formula, and opening them again.
//!
//! What is left out follows from the tree, from the [`Bounds`] and from what
//! the reader opened, never from a width: a formula has the same parts in a
//! wide window, in a narrow one and in a terminal. `docs/architecture.md` has
//! the rules under "What a long formula leaves out".
//!
//! The nodes that wait are a list, not calls inside each other, because the
//! conditions of a tree are kept whole and can nest as deep as a tree may.

use alloc::sync::Arc;
use core::iter;

use super::{Elided, Ellipsis, Form, Node, NodeKind, PresentationTree, Symbol, Table};
use crate::{Fragment, Origin};

/// What a formula may take up when parts of it are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bounds {
    /// The most nodes, with the two that a note beside each mark takes.
    pub nodes: usize,
    /// The most characters of the numbers, the names and the signs.
    pub characters: usize,
    /// The most levels that parts nest, each prefix sign − or ¬ counted as a
    /// level too.
    pub levels: usize,
}

impl Bounds {
    /// The bounds of a formula on a screen or in a terminal: 4,096 nodes,
    /// 12,288 characters and 64 levels.
    pub const SHOWN: Bounds = Bounds {
        nodes: 4_096,
        characters: 12_288,
        levels: 64,
    };
}

/// The name of a place where parts of a formula are left out. It stays the
/// same while other places, or this one, are opened and closed. In another
/// formula it names nothing, or another place by chance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OmissionId {
    /// The number, in the whole tree and in reading order, of the number of
    /// which digits are left out, or of the first node of what is long.
    node: usize,
    what: Elided,
}

/// A place where parts of a formula are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Omission {
    id: OmissionId,
    count: usize,
    origin: Origin,
    /// The node that stands for the parts.
    mark: Node,
    is_full: bool,
}

impl Omission {
    /// The name of the place.
    pub const fn id(&self) -> OmissionId {
        self.id
    }

    /// What the parts are.
    pub const fn what(&self) -> Elided {
        self.id.what
    }

    /// How many parts are left out.
    pub const fn count(&self) -> usize {
        self.count
    }

    /// What the parts show of the source, which is also the origin of the
    /// [`NodeKind::Ellipsis`] in their place. The digits of a number in [another
    /// notation](crate::number_format) are none of its text, so the mark for them
    /// has no source, and this is what the whole number shows.
    pub const fn origin(&self) -> Origin {
        self.origin
    }

    /// Whether a step that opens the place is not applied, since the formula
    /// would be too large with it and the steps before it, so that whoever shows
    /// the formula says that no more fits.
    pub const fn is_full(&self) -> bool {
        self.is_full
    }
}

/// The places that a reader opened, in the order in which they did.
///
/// They are places of one formula: whoever shows another one, such as the next
/// result, starts again with [`Opened::new`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Opened {
    steps: Vec<Opening>,
}

/// A step that opens a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Opening {
    place: OmissionId,
    /// Whether what it shows was too large where the formula is shown.
    is_refused: bool,
}

impl Opened {
    /// Nothing is opened.
    pub const fn new() -> Opened {
        Opened { steps: Vec::new() }
    }

    /// Opens `place` one step further.
    pub fn open(&mut self, place: OmissionId) {
        self.steps.push(Opening {
            place,
            is_refused: false,
        });
    }

    /// Takes back the last step and gives the place that it opened, or `None`
    /// when nothing is opened.
    pub fn close(&mut self) -> Option<OmissionId> {
        self.steps.pop().map(|step| step.place)
    }

    /// The number of steps, with those that are not applied.
    pub fn steps(&self) -> usize {
        self.steps.len()
    }

    /// The first `steps` of the steps.
    pub fn first(&self, steps: usize) -> Opened {
        Opened {
            steps: self.steps.iter().take(steps).copied().collect(),
        }
    }

    /// The same steps for when `shown`, which was made with them or with the
    /// [first](Opened::first) of them, does not fit where the formula is shown,
    /// although it is within the bounds: the last step that is applied there is
    /// refused from now on, and what is opened later is not. `None` when `shown`
    /// has no step applied.
    pub fn refusing_last(&self, shown: &Shortened) -> Option<Opened> {
        let mut opened = self.clone();
        opened.steps.get_mut(shown.last?)?.is_refused = true;
        Some(opened)
    }
}

/// A formula of which parts may be left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortened {
    tree: PresentationTree,
    omissions: Vec<Omission>,
    /// The number of the last step of what the reader opened that is applied.
    last: Option<usize>,
}

impl Shortened {
    /// `tree` as a whole.
    pub(super) const fn whole(tree: PresentationTree) -> Shortened {
        Shortened {
            tree,
            omissions: Vec::new(),
            last: None,
        }
    }

    /// The formula with a [`NodeKind::Ellipsis`] in each place where parts are
    /// left out, or the whole formula.
    pub const fn tree(&self) -> &PresentationTree {
        &self.tree
    }

    /// The places where parts are left out, in reading order.
    pub fn omissions(&self) -> &[Omission] {
        &self.omissions
    }

    /// The formula with a [`NodeKind::Badge`] behind the mark of each
    /// omission, which holds what `note` gives for it, such as the number of
    /// parts and the word for them. The mark and its note are a row that shows
    /// what the mark does, so its box is that of both.
    pub fn with_notes(&self, mut note: impl FnMut(&Omission) -> String) -> PresentationTree {
        let mut omissions = self.omissions.iter().peekable();
        let noted = rewritten(self.tree.root(), |node| {
            let omission = omissions.next_if(|omission| is_same(&omission.mark, node))?;
            let note = leaf(NodeKind::Badge(note(omission)), Origin::Frame)?;
            Node::new(NodeKind::Row(vec![node.clone(), note]), node.origin()).ok()
        });
        noted.map_or_else(|| self.tree.clone(), PresentationTree::new)
    }
}

impl PresentationTree {
    /// The formula with parts of what is long left out, as far as `opened`
    /// does not show them, or `None` when it is beyond `bounds` also with as
    /// little as can be shown.
    ///
    /// A sum of more than 20 terms, a product of more than 20 factors and a
    /// number of more than 40 digits show half as many, those at both ends,
    /// and a formula that nests more than 16 levels shows the outer 8. Each
    /// step of `opened` doubles both numbers of a sum, a product or a number at
    /// its place, and shows a nested part as if it were a formula of its own.
    ///
    /// The tree is one of a value. The conditions of a [list] and those beside
    /// the values of a piecewise value are shown whole, and their levels do not
    /// count towards the 16, but they go with a part that is left out. A single
    /// condition looks like a value, so whoever has the parts of a result calls
    /// [`shorten_value`] instead.
    ///
    /// When the formula is beyond `bounds` without anything opened, all four
    /// numbers are halved, up to three times, but terms and factors not below 4
    /// and digits not below 8. A step of `opened` with which the formula would
    /// be beyond them, after the steps before it, is not applied, and the
    /// omission at its place is [full](Omission::is_full). It stays full when a
    /// number that is opened later makes room. The steps after it at other places
    /// are applied when they fit.
    ///
    /// [list]: NodeKind::ConditionList
    /// [`shorten_value`]: super::shorten_value
    ///
    /// ```
    /// use kosmo_math_model::presentation::{Bounds, Opened, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text(&["x"; 30].join("+"))?;
    /// let tree = PresentationTree::of_line(&line.snapshot().content(), Start::Input);
    /// let mut opened = Opened::new();
    ///
    /// let short = tree.shortened(&opened, Bounds::SHOWN).expect("a short sum");
    /// let text = "x + x + x + x + x + ... (20 terms) + x + x + x + x + x";
    /// assert_eq!(short.tree().linear_text(), text);
    ///
    /// opened.open(short.omissions()[0].id());
    /// let whole = tree.shortened(&opened, Bounds::SHOWN).expect("a short sum");
    /// assert_eq!(whole.tree(), &tree);
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    ///
    /// [`shortenings`](PresentationTree::shortenings) gives the ones with less.
    pub fn shortened(&self, opened: &Opened, bounds: Bounds) -> Option<Shortened> {
        let outline = Outline::of(self.root());
        let build = |limits, applied: &[OmissionId]| {
            Builder::new(&outline, limits, applied)
                .build()
                .filter(|short| short.is_within(bounds))
        };
        let (limits, mut shown) = Limits::ALL
            .into_iter()
            .find_map(|limits| Some((limits, build(limits, &[])?)))?;
        // After a step at a place that is not applied, no other one is applied there.
        let mut refused = Vec::new();
        let mut steps = Vec::new();
        for (number, step) in opened.steps.iter().enumerate() {
            if step.is_refused || refused.contains(&step.place) {
                refused.push(step.place);
            } else {
                steps.push((number, step.place));
            }
        }
        // Whether a step fits is up to the steps before it. Every step shows more,
        // but a number that is opened can take fewer nodes than its mark and its
        // note did. So each step fits in its turn when all of them fit together,
        // and also without those that open a number.
        let mut applied: Vec<OmissionId> = steps.iter().map(|(_, place)| *place).collect();
        let is_number = |place: &OmissionId| place.what == Elided::Digits;
        let mut others = applied.clone();
        others.retain(|place| !is_number(place));
        let can_fit = others.len() == applied.len() || build(limits, &others).is_some();
        let all = can_fit.then(|| build(limits, &applied)).flatten();
        if let Some(all) = all {
            shown = all;
            shown.last = steps.last().map(|(number, _)| *number);
        } else {
            applied.clear();
            let mut beyond = Vec::new();
            for (number, place) in steps {
                if beyond.contains(&place) {
                    continue;
                }
                applied.push(place);
                if let Some(short) = build(limits, &applied) {
                    shown = short;
                    shown.last = Some(number);
                } else {
                    applied.pop();
                    beyond.push(place);
                }
            }
            refused.extend(beyond);
        }
        for omission in &mut shown.omissions {
            omission.is_full = refused.contains(&omission.id);
        }
        Some(shown)
    }

    /// The formula with parts of what is long left out, as
    /// [`shortened`](PresentationTree::shortened) gives it with nothing opened, and
    /// then with more and more left out: with all four numbers halved once, twice
    /// and three times. Each is within `bounds`, and none is the same as the one
    /// before it.
    ///
    /// It is for whoever shows the formula in a place with bounds of its own, which
    /// takes the first one that fits there. One with more left out can have more
    /// nodes, because a number is one node, and a mark in it makes that several.
    pub fn shortenings(&self, bounds: Bounds) -> impl Iterator<Item = Shortened> + use<'_> {
        let outline = Outline::of(self.root());
        let mut before = None;
        Limits::ALL.into_iter().filter_map(move |limits| {
            let short = Builder::new(&outline, limits, &[]).build();
            let short =
                short.filter(|short| short.is_within(bounds) && before.as_ref() != Some(short))?;
            before = Some(short.clone());
            Some(short)
        })
    }
}

/// How much of a formula is shown before parts of it are left out.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// The most terms of a sum and factors of a product.
    operands: usize,
    digits: usize,
    levels: usize,
}

impl Limits {
    /// The limits, from the ones that show the most. A sum of more parts than
    /// there may be shows some at both ends, so there may be at least 4.
    const ALL: [Limits; 4] = [
        Limits::new(20, 40, 16),
        Limits::new(10, 20, 8),
        Limits::new(5, 10, 4),
        Limits::new(4, 8, 2),
    ];

    const fn new(operands: usize, digits: usize, levels: usize) -> Limits {
        Limits {
            operands,
            digits,
            levels,
        }
    }

    /// The most parts of the kind `what`.
    const fn of(self, what: Elided) -> usize {
        match what {
            Elided::Terms | Elided::Factors => self.operands,
            Elided::Digits => self.digits,
            Elided::Levels => self.levels,
        }
    }
}

/// A node of the whole tree in its place in the list.
struct Entry<'a> {
    node: &'a Node,
    parent: Option<usize>,
    /// The place in the list after the last node below this one.
    end: usize,
    /// Whether it is one level deeper than its parent.
    is_deeper: bool,
    /// Whether it is a condition, which is shown whole.
    is_condition: bool,
    /// How many levels nest in it, but for those in the conditions beside the
    /// values of a piecewise value.
    levels: usize,
}

/// All nodes of a tree in reading order.
struct Outline<'a> {
    entries: Vec<Entry<'a>>,
}

impl<'a> Outline<'a> {
    fn of(root: &'a Node) -> Outline<'a> {
        let mut outline = Outline {
            entries: Vec::with_capacity(root.count()),
        };
        let mut waiting = vec![(root, None, false, false)];
        while let Some((node, parent, is_deeper, is_condition)) = waiting.pop() {
            let index = outline.entries.len();
            outline.entries.push(Entry {
                node,
                parent,
                end: index + 1,
                is_deeper,
                is_condition,
                levels: 0,
            });
            let first = waiting.len();
            waiting.extend(node.children().enumerate().map(|(slot, child)| {
                let is_deeper = nests(node.kind(), slot);
                (
                    child,
                    Some(index),
                    is_deeper,
                    outline.has_condition(index, slot),
                )
            }));
            if let Some(children) = waiting.get_mut(first..) {
                children.reverse();
            }
        }
        let entries = &mut outline.entries;
        for index in (0..entries.len()).rev() {
            let Entry {
                parent: Some(parent),
                end,
                is_deeper,
                is_condition,
                levels,
                ..
            } = entries[index]
            else {
                continue;
            };
            let around = &mut entries[parent];
            around.end = around.end.max(end);
            if !is_condition {
                around.levels = around.levels.max(levels + usize::from(is_deeper));
            }
        }
        outline
    }

    /// The numbers of the children of the node `index`, in reading order.
    fn children(&self, index: usize) -> Vec<usize> {
        let mut children = Vec::new();
        let mut next = index + 1;
        while next < self.entries[index].end {
            children.push(next);
            next = self.entries[next].end;
        }
        children
    }

    fn kind(&self, index: usize) -> &'a NodeKind {
        self.entries[index].node.kind()
    }

    /// Whether the child number `slot` of the node `index` is a condition: one of
    /// a list, or one in the last column of a piecewise value.
    fn has_condition(&self, index: usize, slot: usize) -> bool {
        match self.kind(index) {
            NodeKind::ConditionList(_) => true,
            NodeKind::Table(table) => {
                let columns = table.columns();
                columns > 1 && slot % columns == columns - 1 && self.is_piecewise(index)
            }
            _ => false,
        }
    }

    /// Whether the table `index` is that of a piecewise value.
    fn is_piecewise(&self, index: usize) -> bool {
        let first = self.entries[index].parent.map(|parent| parent + 1);
        first.is_some_and(|first| {
            matches!(self.kind(first), NodeKind::Operator(sign)
                if sign.is_stretchy() && sign.symbol() == Symbol::LeftBrace)
        })
    }

    /// What the node `index` shows of the source, or without a source of its own
    /// the nearest node around it that has one.
    fn source_of(&self, index: usize) -> Origin {
        let outwards = iter::successors(Some(index), |&index| self.entries[index].parent);
        let mut origins = outwards.map(|index| self.entries[index].node.origin());
        origins
            .find(|origin| *origin != Origin::Frame)
            .unwrap_or(Origin::Frame)
    }
}

/// Whether the child number `slot` of a node of the kind `kind` is one level
/// deeper than the node: the parts of a fraction, what stands under a root and
/// its degree, scripts, the cells of a table, and what bars or brackets hold.
/// Brackets that were added around a part do not count.
fn nests(kind: &NodeKind, slot: usize) -> bool {
    match kind {
        NodeKind::Fraction { .. }
        | NodeKind::SquareRoot(_)
        | NodeKind::NthRoot { .. }
        | NodeKind::Table(_) => true,
        NodeKind::Superscript { .. }
        | NodeKind::Subscript { .. }
        | NodeKind::SubSuperscript { .. } => slot > 0,
        NodeKind::Row(nodes) => held(nodes).is_some_and(|held| held.contains(&slot)),
        _ => false,
    }
}

/// The places of the nodes that the brackets or bars at both ends of a row
/// hold, or `None` when it has none that count as a level.
fn held(nodes: &[Node]) -> Option<core::ops::Range<usize>> {
    let [first, .., last] = nodes else {
        return None;
    };
    let grows = |node: &Node, form| match node.kind() {
        NodeKind::Operator(sign) if sign.is_stretchy() && sign.form() == form => {
            Some(sign.symbol())
        }
        _ => None,
    };
    let counts = match grows(first, Form::Prefix)? {
        Symbol::Bar => true,
        Symbol::LeftBracket => first.origin() != Origin::Frame,
        _ => false,
    };
    (counts && grows(last, Form::Postfix).is_some()).then_some(1..nodes.len() - 1)
}

/// The formula with parts left out while it is built.
struct Builder<'o, 'a> {
    outline: &'o Outline<'a>,
    limits: Limits,
    applied: &'o [OmissionId],
    omissions: Vec<Omission>,
}

/// What is still to be built.
enum Step {
    /// The node of this number, with its children before it. The second number
    /// is how many levels deep it is in the formula, or in the part of it that
    /// was opened.
    Enter(usize, usize),
    /// The node of this number as it is.
    Whole(usize),
    /// The mark for what is left out.
    Omit(OmissionId, usize, Origin),
    /// The node of this number from its children, which are the nodes that
    /// were built from this place on.
    Leave(usize, usize),
}

impl<'o, 'a> Builder<'o, 'a> {
    const fn new(
        outline: &'o Outline<'a>,
        limits: Limits,
        applied: &'o [OmissionId],
    ) -> Builder<'o, 'a> {
        Builder {
            outline,
            limits,
            applied,
            omissions: Vec::new(),
        }
    }

    /// `None` when a node would have too many levels.
    fn build(mut self) -> Option<Shortened> {
        let mut built: Vec<Node> = Vec::new();
        let mut steps = vec![Step::Enter(0, 0)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(index, depth) => {
                    if let Some(number) = self.number(index) {
                        built.push(number);
                        continue;
                    }
                    steps.push(Step::Leave(index, built.len()));
                    let first = steps.len();
                    self.enter(index, depth, &mut steps);
                    if let Some(children) = steps.get_mut(first..) {
                        children.reverse();
                    }
                }
                Step::Whole(index) => built.push(self.outline.entries[index].node.clone()),
                Step::Omit(id, count, origin) => built.push(self.omit(id, count, origin)?),
                Step::Leave(index, first) => {
                    let children = built.split_off(first);
                    built.push(with_children(self.outline.entries[index].node, children)?);
                }
            }
        }
        Some(Shortened {
            tree: PresentationTree::new(built.pop()?),
            omissions: self.omissions,
            last: None,
        })
    }

    /// How many parts the place `id` shows at most before any are left out.
    fn limit(&self, id: OmissionId) -> usize {
        let steps = self.applied.iter().filter(|place| **place == id).count();
        let doubled = u32::try_from(steps)
            .ok()
            .and_then(|steps| 1_usize.checked_shl(steps));
        let limit = self.limits.of(id.what);
        doubled.map_or(usize::MAX, |times| limit.saturating_mul(times))
    }

    /// The mark for `count` parts, which show `origin`.
    fn omit(&mut self, id: OmissionId, count: usize, origin: Origin) -> Option<Node> {
        let mark = leaf(NodeKind::Ellipsis(Ellipsis::new(count, id.what)), origin)?;
        self.omissions.push(Omission {
            id,
            count,
            origin,
            mark: mark.clone(),
            is_full: false,
        });
        Some(mark)
    }

    /// The node `index` with digits left out, if it is a long number. A number
    /// with a point is not one.
    fn number(&mut self, index: usize) -> Option<Node> {
        let node = self.outline.entries[index].node;
        let NodeKind::Number(text) = node.kind() else {
            return None;
        };
        if !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let id = OmissionId {
            node: index,
            what: Elided::Digits,
        };
        let hidden = left_out(text.len(), self.limit(id))?;
        let part = |from: usize, to: usize| match node.origin() {
            Origin::Fragment(all) if all.len() == text.len() => {
                let start = all.start();
                Origin::Fragment(Fragment::between(all.block(), start + from, start + to))
            }
            _ => Origin::Frame,
        };
        let digits = |from: usize, to: usize| {
            let digits = text.get(from..to)?.to_owned();
            leaf(NodeKind::Number(digits), part(from, to))
        };
        let mark = self.omit(id, hidden.len(), part(hidden.start, hidden.end))?;
        if let Some(own) = self
            .omissions
            .last_mut()
            .filter(|_| mark.origin() == Origin::Frame)
        {
            own.origin = self.outline.source_of(index);
        }
        let nodes = vec![
            digits(0, hidden.start)?,
            mark,
            digits(hidden.end, text.len())?,
        ];
        // A row of three leaves is never too deep.
        Node::new(NodeKind::Row(nodes), node.origin()).ok()
    }

    /// Adds the steps for the children of the node `index`, which is `depth`
    /// levels deep, in reading order.
    fn enter(&self, index: usize, depth: usize, steps: &mut Vec<Step>) {
        let children = self.outline.children(index);
        match self.outline.kind(index) {
            NodeKind::Row(nodes) => {
                let held = held(nodes);
                let is_deeper = held.is_some();
                let held = held.unwrap_or(0..children.len());
                let (Some(before), Some(inside), Some(after)) = (
                    children.get(..held.start),
                    children.get(held.clone()),
                    children.get(held.end..),
                ) else {
                    return;
                };
                steps.extend(before.iter().map(|&child| Step::Whole(child)));
                self.inside(inside, depth, is_deeper, steps);
                steps.extend(after.iter().map(|&child| Step::Whole(child)));
            }
            _ => steps.extend(children.into_iter().map(|child| self.child(child, depth))),
        }
    }

    /// The step for `child`, a part that has its place alone, of a node that is
    /// `depth` levels deep.
    fn child(&self, child: usize, depth: usize) -> Step {
        let entry = &self.outline.entries[child];
        // What a condition says is never left out.
        if entry.is_condition {
            return Step::Whole(child);
        }
        if !entry.is_deeper {
            return Step::Enter(child, depth);
        }
        match self.depth_of(child, depth + 1, entry.levels) {
            Ok(depth) => Step::Enter(child, depth),
            Err(id) => Step::Omit(id, entry.levels, entry.node.origin()),
        }
    }

    /// How deep the part that starts with the node `first` is, when it is
    /// `depth` levels deep and `levels` levels nest in it, or the place where
    /// it is left out.
    fn depth_of(&self, first: usize, depth: usize, levels: usize) -> Result<usize, OmissionId> {
        let shown = self.limits.levels / 2;
        if depth != shown || levels <= shown {
            return Ok(depth);
        }
        let id = OmissionId {
            node: first,
            what: Elided::Levels,
        };
        // What was opened is like a formula of its own.
        if self.applied.contains(&id) {
            Ok(0)
        } else {
            Err(id)
        }
    }

    /// Adds the steps for the nodes `inside` of a row: all of them, or those
    /// that its brackets hold, which then are a level deeper.
    fn inside(&self, inside: &[usize], depth: usize, is_deeper: bool, steps: &mut Vec<Step>) {
        let entry = |index: usize| &self.outline.entries[index];
        let (Some(&first), Some(&last)) = (inside.first(), inside.last()) else {
            return;
        };
        let mut depth = depth;
        if is_deeper {
            let levels = inside.iter().map(|&child| entry(child).levels);
            let levels = levels.max().unwrap_or(0);
            match self.depth_of(first, depth + 1, levels) {
                Ok(inner) => depth = inner,
                Err(id) => {
                    let origin = between(entry(first).node, entry(last).node);
                    steps.push(Step::Omit(id, levels, origin));
                    return;
                }
            }
        }
        // A sum ends at a relation, a comma or a connective in the same row.
        for operand in inside.split_inclusive(|child| self.is_infix(*child, ends_a_sum)) {
            self.operand(operand, depth, steps);
        }
    }

    /// Whether the node `index` is an infix sign with a symbol for which `of`
    /// holds.
    fn is_infix(&self, index: usize, of: fn(Symbol) -> bool) -> bool {
        matches!(self.outline.kind(index), NodeKind::Operator(sign)
            if sign.form() == Form::Infix && of(sign.symbol()))
    }

    /// Adds the steps for the nodes `inside`, which are a sum, a product or
    /// anything else that stands in a row, `depth` levels deep.
    fn operand(&self, inside: &[usize], depth: usize, steps: &mut Vec<Step>) {
        let entry = |index: usize| &self.outline.entries[index];
        let Some(&first) = inside.first() else {
            return;
        };
        // The signs between the terms of a sum, or else between the factors of
        // a product.
        let signs = |of: fn(Symbol) -> bool| -> Vec<usize> {
            let places = inside.iter().enumerate();
            places
                .filter(|(_, child)| self.is_infix(**child, of))
                .map(|(place, _)| place)
                .collect()
        };
        let mut what = Elided::Terms;
        let mut signs_between = signs(|sign| matches!(sign, Symbol::Plus | Symbol::Minus));
        if signs_between.is_empty() {
            what = Elided::Factors;
            signs_between = signs(|sign| {
                matches!(sign, Symbol::Times | Symbol::Cross | Symbol::InvisibleTimes)
            });
        }
        let id = OmissionId { node: first, what };
        let hidden = left_out(signs_between.len() + 1, self.limit(id));
        let Some(hidden) = hidden else {
            steps.extend(inside.iter().map(|&child| Step::Enter(child, depth)));
            return;
        };
        // The sign before the first part that is left out and the one before
        // the next part that is shown stay.
        let from = signs_between[hidden.start - 1] + 1;
        let to = signs_between[hidden.end - 1];
        for (place, &child) in inside.iter().enumerate() {
            if place < from || place >= to {
                steps.push(Step::Enter(child, depth));
            } else if place == from {
                let origin = between(entry(child).node, entry(inside[to - 1]).node);
                steps.push(Step::Omit(id, hidden.len(), origin));
            }
        }
    }
}

/// Whether the infix sign ends a sum before it, since it holds less together.
fn ends_a_sum(symbol: Symbol) -> bool {
    matches!(
        symbol,
        Symbol::Equal
            | Symbol::NotEqual
            | Symbol::Less
            | Symbol::LessOrEqual
            | Symbol::Greater
            | Symbol::GreaterOrEqual
            | Symbol::Binding
            | Symbol::AlmostEqual
            | Symbol::Comma
            | Symbol::And
            | Symbol::Or
    )
}

/// Which of `count` parts are left out when at most `limit` are shown without
/// that: all but half of the limit, of which the odd one is at the start.
fn left_out(count: usize, limit: usize) -> Option<core::ops::Range<usize>> {
    let shown = limit / 2;
    let tail = shown / 2;
    (count > limit).then(|| shown - tail..count - tail)
}

impl Shortened {
    /// Whether the formula, with a note beside each mark, is within `bounds`.
    fn is_within(&self, bounds: Bounds) -> bool {
        let root = self.tree.root();
        if root.count() + 2 * self.omissions.len() > bounds.nodes {
            return false;
        }
        let mut characters = 0_usize;
        let mut waiting = vec![(root, 0)];
        while let Some((node, depth)) = waiting.pop() {
            characters += match node.kind() {
                NodeKind::Number(text) | NodeKind::Text(text) | NodeKind::Badge(text) => {
                    text.chars().count()
                }
                NodeKind::Identifier(name) => name.drawn().chars().count(),
                NodeKind::Operator(sign) => sign.drawn().chars().count(),
                _ => 0,
            };
            if depth > bounds.levels || characters > bounds.characters {
                return false;
            }
            let is_row = matches!(node.kind(), NodeKind::Row(_));
            // The prefix signs whose operand comes next.
            let mut signs = 0;
            for (slot, child) in node.children().enumerate() {
                let deeper = usize::from(nests(node.kind(), slot));
                waiting.push((child, depth + deeper + signs));
                if let (true, NodeKind::Operator(sign)) = (is_row, child.kind()) {
                    signs = match (sign.form(), sign.symbol()) {
                        (Form::Prefix, Symbol::Minus | Symbol::Not) => signs + 1,
                        (Form::Infix, Symbol::Application | Symbol::Caret) => signs,
                        (Form::Infix, _) => 0,
                        _ => signs,
                    };
                }
            }
        }
        true
    }
}

/// A node without children.
fn leaf(kind: NodeKind, origin: Origin) -> Option<Node> {
    Node::new(kind, origin).ok()
}

/// What the nodes from `first` to `last` of a row show together.
fn between(first: &Node, last: &Node) -> Origin {
    match (first.origin(), last.origin()) {
        (Origin::Fragment(first), Origin::Fragment(last)) if first.block() == last.block() => {
            Origin::Fragment(Fragment::between(first.block(), first.start(), last.end()))
        }
        _ => Origin::Frame,
    }
}

fn is_same(one: &Node, other: &Node) -> bool {
    Arc::ptr_eq(&one.0, &other.0)
}

/// `node` with the children `children` in reading order, and the node itself
/// when these are its own. `None` when it would have too many levels.
pub(super) fn with_children(node: &Node, children: Vec<Node>) -> Option<Node> {
    let is_own = node.children().count() == children.len()
        && node
            .children()
            .zip(&children)
            .all(|(one, other)| is_same(one, other));
    if is_own {
        return Some(node.clone());
    }
    let mut own = children.into_iter();
    let kind = match node.kind() {
        NodeKind::Row(_) => NodeKind::Row(own.collect()),
        NodeKind::ConditionList(_) => NodeKind::ConditionList(own.collect()),
        NodeKind::Table(table) => NodeKind::Table(Table::new(table.columns(), own.collect())?),
        NodeKind::SquareRoot(_) => NodeKind::SquareRoot(own.next()?),
        NodeKind::ErrorMark(_) => NodeKind::ErrorMark(own.next()?),
        NodeKind::Fraction { .. } => NodeKind::Fraction {
            numerator: own.next()?,
            denominator: own.next()?,
        },
        NodeKind::NthRoot { .. } => NodeKind::NthRoot {
            degree: own.next()?,
            radicand: own.next()?,
        },
        NodeKind::Superscript { .. } => NodeKind::Superscript {
            base: own.next()?,
            exponent: own.next()?,
        },
        NodeKind::Subscript { .. } => NodeKind::Subscript {
            base: own.next()?,
            subscript: own.next()?,
        },
        NodeKind::SubSuperscript { .. } => NodeKind::SubSuperscript {
            base: own.next()?,
            subscript: own.next()?,
            exponent: own.next()?,
        },
        // These have no children.
        NodeKind::Number(_)
        | NodeKind::Identifier(_)
        | NodeKind::Operator(_)
        | NodeKind::Text(_)
        | NodeKind::Hole(_)
        | NodeKind::Ellipsis(_)
        | NodeKind::Badge(_) => return Some(node.clone()),
    };
    Node::new(kind, node.origin()).ok()
}

/// The tree under `root` with what `replace` gives in the place of a node. It
/// is asked for each node in reading order, and not for those below one that it
/// replaced. `None` when a node would have too many levels.
fn rewritten(root: &Node, mut replace: impl FnMut(&Node) -> Option<Node>) -> Option<Node> {
    enum Step<'a> {
        Enter(&'a Node),
        Leave(&'a Node, usize),
    }
    let mut built: Vec<Node> = Vec::new();
    let mut steps = vec![Step::Enter(root)];
    while let Some(step) = steps.pop() {
        match step {
            Step::Enter(node) => {
                if let Some(node) = replace(node) {
                    built.push(node);
                    continue;
                }
                steps.push(Step::Leave(node, built.len()));
                let first = steps.len();
                steps.extend(node.children().map(Step::Enter));
                if let Some(children) = steps.get_mut(first..) {
                    children.reverse();
                }
            }
            Step::Leave(node, first) => {
                let children = built.split_off(first);
                built.push(with_children(node, children)?);
            }
        }
    }
    built.pop()
}

#[cfg(test)]
mod tests;
