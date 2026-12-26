//! The operation tree of a formula: which operation works on which operands,
//! and which items each of them covers.

use alloc::collections::BTreeMap;
use core::ops::Range;

use crate::structure::{Content, Fragment, Item, NodeId, Position};
use crate::template::TemplateKind;
use crate::{Completeness, Hole, HoleKind, Invalid, InvalidKind};

/// The items of one block with the slots of the templates in them, as
/// [`parse`](crate::parse) reads them. A snapshot gives those of its line
/// with [`Snapshot::content`](crate::Snapshot::content).
#[derive(Clone, Copy, Debug)]
pub struct Items<'a> {
    block: NodeId,
    items: &'a [Item],
    /// The formula that holds the slots; none when the items are characters.
    content: Option<&'a Content>,
}

impl<'a> Items<'a> {
    /// Items of `block` that hold no template.
    pub(crate) const fn of_characters(block: NodeId, items: &'a [Item]) -> Items<'a> {
        Items {
            block,
            items,
            content: None,
        }
    }

    /// Items of `block`, whose templates have their slots in `content`.
    pub(crate) const fn of(content: &'a Content, block: NodeId, items: &'a [Item]) -> Items<'a> {
        Items {
            block,
            items,
            content: Some(content),
        }
    }

    /// The block.
    pub const fn block(&self) -> NodeId {
        self.block
    }

    /// The items themselves.
    pub const fn items(&self) -> &'a [Item] {
        self.items
    }

    /// The items of each slot of `template`, in the order of the arguments;
    /// none when the formula does not have the template.
    pub fn slots(&self, template: NodeId) -> impl Iterator<Item = Items<'a>> + use<'a> {
        let content = self.content;
        let slots = content.map_or(&[][..], |content| content.slots(template));
        slots.iter().map(move |&block| Items {
            block,
            items: content
                .and_then(|content| content.block(block))
                .unwrap_or_default(),
            content,
        })
    }
}

/// The start symbol: what a block is read as. The same line can be complete
/// from one start symbol and invalid from another, as `x > 0` is as a
/// condition and as an input.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Start {
    /// An expression: the line of an input, and an operand that is a value.
    Input,
    /// A condition: a comparison, a truth value or a call such as
    /// `and(x > 0, y > 0)`.
    Condition,
    /// A binding, such as `x = 2`.
    Binding,
    /// A set of real numbers, such as `union(Icc(0, 1), Ioi(2))`.
    RealSet,
    /// A number field, such as `field(x^2 - 2, 1)`.
    NumberField,
    /// An element of a number field, such as
    /// `field_element(field(x^2 - 2, 1), 1 + a)`.
    FieldElement,
}

/// A node of an operation tree. It belongs to the tree that gave it: another
/// tree answers for it with what it says about a missing operand, or about a
/// node of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId(usize);

/// What a node of an operation tree is.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpKind {
    /// A number.
    Number,
    /// A name that is not the head of a call; `pi` and `true` are names too.
    Name,
    /// A call: a name and its arguments, which are the children. The
    /// connectives `and`, `or` and `not` are calls.
    Call,
    /// A unary minus and its operand.
    Negate,
    /// A binary operation and its two operands.
    Binary(BinaryOp),
    /// A comparison and its two sides.
    Relation(RelationOp),
    /// A binding: a name, and its value as the only child. It has no name
    /// when the line misses it.
    Binding,
    /// A pair of brackets and what they hold.
    Group,
    /// A two-dimensional template. Its children are what its slots hold, in
    /// the order of the arguments; the base of a superscript, which is no
    /// slot, comes before them.
    Template(TemplateKind),
    /// Something that the line misses: an operand when it has no child, and
    /// what stands between its two children when it has two.
    Missing,
    /// Characters that cannot be read.
    Invalid,
}

/// A binary operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// `+`.
    Add,
    /// `-` between two operands.
    Subtract,
    /// `*`.
    Multiply,
    /// `/`.
    Divide,
    /// `^`.
    Power,
}

/// A comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationOp {
    /// `==`.
    Equal,
    /// `!=`.
    NotEqual,
    /// `<`.
    Less,
    /// `<=`.
    LessOrEqual,
    /// `>`.
    Greater,
    /// `>=`.
    GreaterOrEqual,
}

/// Where in the editing structure a part of a formula comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// A template.
    Template(NodeId),
    /// The items of a block in a range.
    Fragment(Fragment),
    /// No place: a part that a presentation adds itself. No node of an
    /// operation tree has this origin.
    Frame,
}

/// The brackets of a node: the left one, and the right one when the line has
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Brackets {
    /// The left bracket.
    pub left: Fragment,
    /// The right bracket, or `None` when the left one is not closed.
    pub right: Option<Fragment>,
}

/// What a new node is made of.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Parts<'a> {
    /// The characters of its name or number and the index of the first.
    pub(crate) name: Option<(&'a [char], usize)>,
    /// The template that it is.
    pub(crate) template: Option<NodeId>,
    /// Whether it is a template with which a condition starts.
    pub(crate) starts_condition: bool,
    /// What the line misses in its place.
    pub(crate) missing: Option<HoleKind>,
    pub(crate) sign: Option<Fragment>,
    pub(crate) brackets: Option<Brackets>,
    pub(crate) commas: &'a [Fragment],
    pub(crate) children: &'a [OpId],
}

/// A node as the tree keeps it. The ranges point into the lists of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    kind: OpKind,
    /// The items that it covers in its block.
    range: Fragment,
    template: Option<NodeId>,
    starts_condition: bool,
    missing: Option<HoleKind>,
    /// The characters of a name, also that of a call or a binding, or of a
    /// number.
    name: Option<(usize, usize)>,
    children: (usize, usize),
    commas: (usize, usize),
    sign: Option<Fragment>,
    brackets: Option<Brackets>,
}

/// What the parser found in one block, with the templates in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) root: OpId,
    unread: Vec<OpId>,
    holes: Vec<Hole>,
    /// The invalid part that comes first, with the index of its item, or of
    /// the template that it is in, in the block.
    invalid: Option<(usize, Invalid)>,
    /// The deepest nesting of brackets, unary minus signs and slots.
    depth: usize,
    /// Whether a comparison, an equals sign or a comma stands outside the
    /// brackets of the block.
    beyond_a_value: bool,
}

/// The operation tree of one block with the templates in it, from
/// [`parse`](crate::parse).
///
/// Every line has a tree, an unfinished or a wrong one too. The range of a
/// node runs from the first of its parts to the last, which are its name,
/// sign, brackets, commas and children; the children are in the order of the
/// arguments, and their ranges neither overlap nor leave that of their
/// parent. A template is one item of its block, and what its slots hold has
/// ranges in the blocks of the slots; the range of a superscript starts with
/// that of its base. A missing operand covers no item and stands at its hole,
/// at the end of the block when the block is an empty slot, and a
/// bracket that is not closed ends with the last part inside it. A run of
/// digits and points that forms no number is an [`OpKind::Invalid`] leaf in
/// the place of the operand. Any other character that cannot be read is an
/// [`OpKind::Invalid`] leaf outside the tree, which
/// [`unread`](OperationTree::unread) gives. So every item other than a space
/// belongs to exactly one leaf, name, sign, bracket or comma.
///
/// A child has a smaller identity than its parent. The tree of a long line
/// can be as deep as the line is long, so a walk over it must not recurse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationTree {
    /// The block that is being read, and in the end the outermost one.
    block: NodeId,
    /// What is found in that block.
    reading: Reading,
    nodes: Vec<Node>,
    links: Vec<OpId>,
    commas: Vec<Fragment>,
    /// The characters of the names and the numbers.
    names: String,
    /// For each missing operand that is a value, the items between the token
    /// before it, or the start of the block, and its hole. An empty slot has
    /// none: it groups what is put in.
    gaps: Vec<Fragment>,
}

impl OperationTree {
    /// A tree of `block` without a node, which the parser fills.
    pub(crate) fn new(block: NodeId) -> OperationTree {
        OperationTree {
            block,
            reading: Reading::default(),
            nodes: Vec::new(),
            links: Vec::new(),
            commas: Vec::new(),
            names: String::new(),
            gaps: Vec::new(),
        }
    }

    /// The node of the whole block.
    pub fn root(&self) -> OpId {
        self.reading.root
    }

    /// What `node` is.
    pub fn kind(&self, node: OpId) -> OpKind {
        self.node(node).map_or(OpKind::Missing, |node| node.kind)
    }

    /// The name of a [`OpKind::Name`], a [`OpKind::Call`] or a
    /// [`OpKind::Binding`]. The range of these nodes starts with their name.
    pub fn name(&self, node: OpId) -> Option<&str> {
        match self.kind(node) {
            OpKind::Name | OpKind::Call | OpKind::Binding => self.text(node),
            _ => None,
        }
    }

    /// The children of `node`, in the order of the arguments.
    pub fn children(&self, node: OpId) -> &[OpId] {
        self.node(node)
            .and_then(|node| self.links.get(node.children.0..node.children.1))
            .unwrap_or_default()
    }

    /// Where `node` comes from: a template, or the items that it covers.
    pub fn origin(&self, node: OpId) -> Origin {
        match self.node(node) {
            Some(Node {
                template: Some(template),
                ..
            }) => Origin::Template(*template),
            Some(node) => Origin::Fragment(node.range),
            None => Origin::Frame,
        }
    }

    /// The items that `node` covers in its block. Those of a superscript are
    /// its base and the template itself.
    pub fn range(&self, node: OpId) -> Option<Fragment> {
        Some(self.node(node)?.range)
    }

    /// The sign of a unary minus, a binary operation, a comparison or a
    /// binding, or the item of a template in its block. A binding without `=`
    /// has none.
    pub fn sign(&self, node: OpId) -> Option<Fragment> {
        self.node(node)?.sign
    }

    /// The brackets of an [`OpKind::Group`] or an [`OpKind::Call`].
    pub fn brackets(&self, node: OpId) -> Option<Brackets> {
        self.node(node)?.brackets
    }

    /// The commas between the arguments of an [`OpKind::Call`].
    pub fn commas(&self, node: OpId) -> &[Fragment] {
        self.node(node)
            .and_then(|node| self.commas.get(node.commas.0..node.commas.1))
            .unwrap_or_default()
    }

    /// The characters that cannot be read and stand in no operand's place,
    /// in reading order: each is an [`OpKind::Invalid`] leaf outside the
    /// tree.
    pub fn unread(&self) -> &[OpId] {
        &self.reading.unread
    }

    /// The holes in reading order, those of an invalid block too.
    pub fn holes(&self) -> &[Hole] {
        &self.reading.holes
    }

    /// Whether the block is complete, incomplete with its holes, or invalid.
    pub fn completeness(&self) -> Completeness {
        match self.reading.invalid {
            Some((_, invalid)) => Completeness::Invalid(invalid),
            None if self.holes().is_empty() => Completeness::Complete,
            None => Completeness::Incomplete(self.holes().to_vec()),
        }
    }

    /// Whether this tree and `other` have the same operations on the same
    /// operands. Where they stand and brackets are not compared; a fraction
    /// counts as a division, a superscript as a power, each other template as
    /// the call of its function, an empty slot as a missing operand, and a
    /// number as what conversion writes for it, so that `.5` is `0.5`.
    ///
    /// Trees with the same operations can differ in their completeness, which
    /// is not compared: `(x` misses a bracket and `x` nothing.
    pub fn same_operations(&self, other: &OperationTree) -> bool {
        self.compare(other, None)
    }

    /// Whether `other` has the same operations and is complete, incomplete or
    /// invalid like this one, once the template `given_back`, of which only one
    /// slot has content, is what this child of it holds. Both have the same
    /// brackets without a partner; every other hole is part of the operations.
    pub(crate) fn reads_as(
        &self,
        other: &OperationTree,
        given_back: Option<(NodeId, usize)>,
    ) -> bool {
        self.is_invalid() == other.is_invalid() && self.compare(other, given_back)
    }

    /// Whether the trees have the same operations, with the template
    /// `given_back` of this one replaced by a child of it.
    fn compare(&self, other: &OperationTree, given_back: Option<(NodeId, usize)>) -> bool {
        let mut pairs = vec![(self.root(), other.root())];
        while let Some((one, two)) = pairs.pop() {
            let mut one = self.in_brackets(one);
            if let Some((template, child)) = given_back
                && self.template(one) == Some(template)
                && let Some(&child) = self.children(one).get(child)
            {
                one = self.in_brackets(child);
            }
            let two = other.in_brackets(two);
            let (children, others) = (self.children(one), other.children(two));
            if self.operation(one) != other.operation(two)
                || children.len() != others.len()
                || !self.written(one).eq(other.written(two))
            {
                return false;
            }
            pairs.extend(children.iter().copied().zip(others.iter().copied()));
        }
        self.unread().len() == other.unread().len()
    }

    /// What `node` holds when it is a pair of brackets, through all of them,
    /// or else `node` itself.
    fn in_brackets(&self, mut node: OpId) -> OpId {
        while self.kind(node) == OpKind::Group
            && let Some(&inside) = self.children(node).first()
        {
            node = inside;
        }
        node
    }

    pub(crate) fn is_invalid(&self) -> bool {
        self.reading.invalid.is_some()
    }

    /// The kind of `node`, that of its operation for a template.
    fn operation(&self, node: OpId) -> OpKind {
        match self.kind(node) {
            OpKind::Template(kind) => kind.operation(),
            kind => kind,
        }
    }

    /// The name or the number of `node` as conversion writes it. A template
    /// that stands for a function has the name of that.
    fn written(&self, node: OpId) -> impl Iterator<Item = char> {
        let text = match self.kind(node) {
            OpKind::Template(kind) => kind.function(),
            _ => self.text(node),
        };
        let text = text.unwrap_or_default();
        let number = self.kind(node) == OpKind::Number;
        let missing = (number && text.starts_with('.')).then_some('0');
        let text = if number {
            text.strip_suffix('.').unwrap_or(text)
        } else {
            text
        };
        missing.into_iter().chain(text.chars())
    }

    /// The parse depth: the deepest nesting of slots, brackets and unary
    /// minus signs, where each slot, each bracket pair and each unary minus
    /// adds a level for what it encloses.
    pub(crate) const fn depth(&self) -> usize {
        self.reading.depth
    }

    /// Whether a value is missing at `at`: the place lies between the tokens
    /// around a missing operand, in a slot that has something else in it too.
    pub(crate) fn needs_operand_at(&self, at: Position) -> bool {
        self.gaps
            .iter()
            .any(|gap| gap.block() == at.block && gap.start() <= at.index && at.index <= gap.end())
    }

    /// Whether `node` is one operand also when it is written as characters: a
    /// number, a name, a call or a bracketed expression whose bracket is
    /// closed, or a template that stands for a function.
    fn is_primary(&self, node: OpId) -> bool {
        match self.kind(node) {
            OpKind::Number | OpKind::Name | OpKind::Invalid => true,
            OpKind::Template(kind) => kind.function().is_some(),
            OpKind::Call | OpKind::Group => self
                .brackets(node)
                .is_some_and(|brackets| brackets.right.is_some()),
            _ => false,
        }
    }

    /// What stands outside the operations of each block.
    pub(crate) fn strays(&self) -> Strays {
        let mut strays = BTreeMap::new();
        for leaf in self.unread().iter().filter_map(|&leaf| self.node(leaf)) {
            let place = leaf.range;
            let stray = strays.entry(place.block()).or_insert(place.range());
            stray.start = stray.start.min(place.start());
            stray.end = stray.end.max(place.end());
        }
        for hole in self.holes() {
            if hole.kind == HoleKind::MissingRightBracket {
                // No operation reaches over the end of its block.
                strays.insert(hole.position.block, 0..usize::MAX);
            }
        }
        Strays(strays)
    }

    /// Whether nothing stands beside `node` in its block, neither a character
    /// that cannot be read nor the bracket that a left one misses. A character
    /// at the very end of `node` stands beside it: only the hole of a missing
    /// operand comes after it.
    fn stands_alone(&self, node: OpId, strays: &Strays) -> bool {
        let Some(node) = self.node(node) else {
            return false;
        };
        strays
            .0
            .get(&node.range.block())
            .is_none_or(|stray| node.range.start() <= stray.start && stray.end < node.range.end())
    }

    /// How tightly the characters stand together that `node`, which is all
    /// that a slot holds, becomes once the templates in it are characters too.
    /// `strays` are those of the tree.
    pub(crate) fn tightness(&self, node: OpId, strays: &Strays) -> Tightness {
        let operation = self.operation(node);
        if !self.stands_alone(node, strays) {
            Tightness::Loose
        } else if operation == OpKind::Binary(BinaryOp::Power) {
            Tightness::Raised
        } else if self.is_primary(node) {
            Tightness::Single
        } else if operation == OpKind::Missing && self.children(node).is_empty() {
            Tightness::Empty
        } else {
            Tightness::Loose
        }
    }

    /// Every node, a child before its parent.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = OpId> + use<> {
        (0..self.nodes.len()).map(OpId)
    }

    /// The template that `node` is.
    pub(crate) fn template(&self, node: OpId) -> Option<NodeId> {
        self.node(node)?.template
    }

    /// Whether `node` is a template with which a condition starts: its first
    /// characters are the first token of the condition.
    pub(crate) fn starts_condition(&self, node: OpId) -> bool {
        self.node(node).is_some_and(|node| node.starts_condition)
    }

    /// The hole that a [`OpKind::Missing`] `node` stands for: that of an
    /// operand, or between two operands that of the operator. `None` when
    /// something stands between the two that nothing can read, and for the
    /// value and what its condition misses, where the second has the hole.
    pub(crate) fn missing(&self, node: OpId) -> Option<HoleKind> {
        self.node(node)?.missing
    }

    /// The characters of the name or the number of `node`; for a call the name
    /// of the function.
    pub(crate) fn text(&self, node: OpId) -> Option<&str> {
        let (start, end) = self.node(node)?.name?;
        self.names.get(start..end)
    }

    /// Whether the block is one operand: a number, a name, a template with
    /// its base, or a call or a bracketed expression whose bracket is closed,
    /// and nothing beside it.
    pub(crate) fn is_single_operand(&self) -> bool {
        let root = self.root();
        let template = matches!(self.kind(root), OpKind::Template(_));
        (template || self.is_primary(root)) && self.stands_alone(root, &self.strays())
    }

    /// The operand that a block without an open bracket ends with: a number, a
    /// name, a pair of brackets, a call or a template, together with its
    /// exponent but without a minus sign before it. `None` when an operand is
    /// missing at the end.
    pub(crate) fn last_operand(&self) -> Option<OpId> {
        let mut node = self.root();
        let mut raised = None;
        loop {
            let kind = self.kind(node);
            if matches!(kind, OpKind::Template(_)) || self.is_primary(node) {
                return raised.or(Some(node));
            }
            if kind == OpKind::Binary(BinaryOp::Power) {
                raised = raised.or(Some(node));
            }
            node = *self.children(node).last()?;
        }
    }

    /// Whether the characters of the block need brackets as a slot of a
    /// template of `kind` that becomes characters itself. The templates in the
    /// block stay as they are. Those of a function are there already.
    pub(crate) fn needs_brackets_in(&self, kind: TemplateKind) -> bool {
        if kind.function().is_some() {
            return false;
        }
        match self.tightness(self.root(), &self.strays()) {
            Tightness::Empty | Tightness::Single => false,
            Tightness::Raised => kind.has_base(),
            Tightness::Loose => !self.is_single_operand(),
        }
    }

    /// The node that is `template`.
    pub(crate) fn template_node(&self, template: NodeId) -> Option<OpId> {
        self.nodes()
            .find(|&node| self.template(node) == Some(template))
    }

    /// Whether a comparison, an equals sign or a comma stands outside the
    /// brackets of the block, so that the block is more than a value.
    pub(crate) const fn is_beyond_a_value(&self) -> bool {
        self.reading.beyond_a_value
    }

    fn node(&self, node: OpId) -> Option<&Node> {
        self.nodes.get(node.0)
    }
}

/// For each block that has any, from where to where the parts stand that no
/// operation holds: characters that cannot be read, or a bracket that is not
/// closed, which concerns the whole block.
pub(crate) struct Strays(BTreeMap<NodeId, Range<usize>>);

/// How tightly the characters stand together that a slot becomes in linear
/// text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tightness {
    /// There are none.
    Empty,
    /// They are a number, a name, a call or a pair of brackets, where a
    /// template that stands for a function is a call.
    Single,
    /// They are such an operand with an exponent.
    Raised,
    /// They are more than one operand, or their brackets do not pair.
    Loose,
}

/// What the parser adds to a tree.
impl OperationTree {
    /// Goes on with another block: what is noted from now on is about it.
    pub(crate) fn start_block(&mut self, block: NodeId) {
        self.block = block;
    }

    /// Ends the block that is being read and gives what was found in it.
    pub(crate) fn take_reading(&mut self) -> Reading {
        core::mem::take(&mut self.reading)
    }

    /// Adds what was found in a slot of the template at `index`, inside
    /// `depth` brackets and unary minus signs of this block.
    pub(crate) fn add_slot(&mut self, slot: &Reading, index: usize, depth: usize) {
        self.reading.holes.extend_from_slice(&slot.holes);
        self.reading.unread.extend_from_slice(&slot.unread);
        if let Some((_, invalid)) = slot.invalid {
            self.keep_first(index, invalid);
        }
        self.add_depth(depth + 1 + slot.depth);
    }

    /// The items between two places of the block.
    pub(crate) fn part(&self, start: usize, end: usize) -> Fragment {
        Fragment::between(self.block, start, end)
    }

    /// Adds a node without parts over the items between two places.
    pub(crate) fn leaf(&mut self, kind: OpKind, start: usize, end: usize) -> OpId {
        let range = self.part(start, end);
        self.add(kind, range, Parts::default())
    }

    /// Adds the leaf of an operand that is missing at `at`, whose hole is of
    /// the kind `kind`.
    pub(crate) fn missing_leaf(&mut self, kind: HoleKind, at: usize) -> OpId {
        let range = self.part(at, at);
        let parts = Parts {
            missing: Some(kind),
            ..Parts::default()
        };
        self.add(OpKind::Missing, range, parts)
    }

    /// Adds the leaf of a name or a number that `text` spells from `start` on.
    pub(crate) fn spelled_leaf(&mut self, kind: OpKind, text: &[char], start: usize) -> OpId {
        let range = self.part(start, start + text.len());
        let parts = Parts {
            name: Some((text, start)),
            ..Parts::default()
        };
        self.add(kind, range, parts)
    }

    /// Adds a node made of `parts`, at least one of which is there. Its range
    /// runs from the first of them to the last; what a slot holds stands in a
    /// block of its own and does not count.
    pub(crate) fn node_of(&mut self, kind: OpKind, parts: Parts<'_>) -> OpId {
        let (mut start, mut end) = (usize::MAX, 0);
        let mut widen = |part: Fragment| {
            start = start.min(part.start());
            end = end.max(part.end());
        };
        if let Some((text, at)) = parts.name {
            widen(self.part(at, at + text.len()));
        }
        parts.sign.into_iter().for_each(&mut widen);
        if let Some(Brackets { left, right }) = parts.brackets {
            widen(left);
            right.into_iter().for_each(&mut widen);
        }
        parts.commas.iter().copied().for_each(&mut widen);
        parts
            .children
            .iter()
            .filter_map(|&child| self.node(child))
            .filter(|child| child.range.block() == self.block)
            .for_each(|child| widen(child.range));
        let range = self.part(start.min(end), end);
        self.add(kind, range, parts)
    }

    fn add(&mut self, kind: OpKind, range: Fragment, parts: Parts<'_>) -> OpId {
        let name = parts.name.map(|(text, _)| {
            let from = self.names.len();
            self.names.extend(text);
            (from, self.names.len())
        });
        let first_child = self.links.len();
        self.links.extend_from_slice(parts.children);
        let first_comma = self.commas.len();
        self.commas.extend_from_slice(parts.commas);
        self.nodes.push(Node {
            kind,
            range,
            template: parts.template,
            starts_condition: parts.starts_condition,
            missing: parts.missing,
            name,
            children: (first_child, self.links.len()),
            commas: (first_comma, self.commas.len()),
            sign: parts.sign,
            brackets: parts.brackets,
        });
        OpId(self.nodes.len() - 1)
    }

    /// Adds a character that stands in no operand's place.
    pub(crate) fn add_unread(&mut self, start: usize, end: usize) {
        let leaf = self.leaf(OpKind::Invalid, start, end);
        self.reading.unread.push(leaf);
    }

    /// Notes a hole at `index`.
    pub(crate) fn add_hole(&mut self, kind: HoleKind, index: usize) {
        self.reading.holes.push(Hole {
            kind,
            position: Position {
                block: self.block,
                index,
            },
        });
    }

    /// Notes that a value is missing between two places.
    pub(crate) fn add_gap(&mut self, from: usize, to: usize) {
        self.gaps.push(self.part(from, to));
    }

    /// Notes an invalid part; the one that starts first is kept.
    pub(crate) fn add_invalid(&mut self, kind: InvalidKind, start: usize, end: usize) {
        let fragment = self.part(start, end);
        self.keep_first(start, Invalid { kind, fragment });
    }

    /// Keeps `invalid`, which is or lies in the item at `index`, when it comes
    /// before the one that is known.
    fn keep_first(&mut self, index: usize, invalid: Invalid) {
        if self.reading.invalid.is_none_or(|(first, _)| index < first) {
            self.reading.invalid = Some((index, invalid));
        }
    }

    /// Notes that slots, brackets and unary minus signs nest `depth` deep.
    pub(crate) fn add_depth(&mut self, depth: usize) {
        self.reading.depth = self.reading.depth.max(depth);
    }

    /// Notes that a comparison, an equals sign or a comma stands outside the
    /// brackets of the block.
    pub(crate) const fn set_beyond_a_value(&mut self) {
        self.reading.beyond_a_value = true;
    }

    /// Makes `root` the node of the whole block.
    pub(crate) fn set_root(&mut self, root: OpId) {
        self.reading.root = root;
    }
}

#[cfg(test)]
mod tests;
