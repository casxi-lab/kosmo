//! The operation tree of a formula: which operation works on which operands,
//! and which items each of them covers.

use crate::structure::{Fragment, Item, NodeId, Position, TemplateKind};
use crate::{Completeness, Hole, HoleKind, Invalid, InvalidKind};

/// The items of one block, as [`parse`](crate::parse) reads them. A snapshot
/// gives those of its line with
/// [`Snapshot::content`](crate::Snapshot::content).
#[derive(Clone, Copy, Debug)]
pub struct Items<'a> {
    pub(crate) block: NodeId,
    pub(crate) items: &'a [Item],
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// A two-dimensional template, with a child for each slot.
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
    /// The characters of its name and the index of the first.
    pub(crate) name: Option<(&'a [char], usize)>,
    pub(crate) sign: Option<Fragment>,
    pub(crate) brackets: Option<Brackets>,
    pub(crate) commas: &'a [Fragment],
    pub(crate) children: &'a [OpId],
}

/// A node as the tree keeps it. The ranges point into the lists of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    kind: OpKind,
    origin: Fragment,
    name: Option<(usize, usize)>,
    children: (usize, usize),
    commas: (usize, usize),
    sign: Option<Fragment>,
    brackets: Option<Brackets>,
}

/// The operation tree of one block, from [`parse`](crate::parse).
///
/// Every line has a tree, an unfinished or a wrong one too. The range of a
/// node runs from the first of its parts to the last, which are its name,
/// sign, brackets, commas and children; the children are in the order of the
/// arguments, and their ranges neither overlap nor leave that of their
/// parent. A missing operand covers no item and stands at its hole, and a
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
    block: NodeId,
    root: OpId,
    nodes: Vec<Node>,
    links: Vec<OpId>,
    commas: Vec<Fragment>,
    names: String,
    unread: Vec<OpId>,
    holes: Vec<Hole>,
    invalid: Option<Invalid>,
    /// The deepest nesting of brackets and unary minus signs.
    depth: usize,
    /// For each missing operand that is a value, the items between the token
    /// before it, or the start of the block, and its hole.
    gaps: Vec<(usize, usize)>,
    /// Whether a comparison, an equals sign or a comma stands outside the
    /// brackets of the block.
    beyond_a_value: bool,
}

impl OperationTree {
    /// A tree of `block` without a node, which the parser fills.
    pub(crate) fn new(block: NodeId) -> OperationTree {
        OperationTree {
            block,
            root: OpId(0),
            nodes: Vec::new(),
            links: Vec::new(),
            commas: Vec::new(),
            names: String::new(),
            unread: Vec::new(),
            holes: Vec::new(),
            invalid: None,
            depth: 0,
            gaps: Vec::new(),
            beyond_a_value: false,
        }
    }

    /// The node of the whole block.
    pub fn root(&self) -> OpId {
        self.root
    }

    /// What `node` is.
    pub fn kind(&self, node: OpId) -> OpKind {
        self.node(node).map_or(OpKind::Missing, |node| node.kind)
    }

    /// The name of a [`OpKind::Name`], a [`OpKind::Call`] or a
    /// [`OpKind::Binding`]. The range of these nodes starts with their name.
    pub fn name(&self, node: OpId) -> Option<&str> {
        let (start, end) = self.node(node)?.name?;
        self.names.get(start..end)
    }

    /// The children of `node`, in the order of the arguments.
    pub fn children(&self, node: OpId) -> &[OpId] {
        self.node(node)
            .and_then(|node| self.links.get(node.children.0..node.children.1))
            .unwrap_or_default()
    }

    /// Where `node` comes from.
    pub fn origin(&self, node: OpId) -> Origin {
        self.node(node)
            .map_or(Origin::Frame, |node| Origin::Fragment(node.origin))
    }

    /// The sign of a unary minus, a binary operation, a comparison or a
    /// binding. A binding without `=` has none.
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
        &self.unread
    }

    /// The holes in reading order, those of an invalid block too.
    pub fn holes(&self) -> &[Hole] {
        &self.holes
    }

    /// Whether the block is complete, incomplete with its holes, or invalid.
    pub fn completeness(&self) -> Completeness {
        match self.invalid {
            Some(invalid) => Completeness::Invalid(invalid),
            None if self.holes.is_empty() => Completeness::Complete,
            None => Completeness::Incomplete(self.holes.clone()),
        }
    }

    /// The parse depth: the deepest nesting of brackets and unary minus
    /// signs, where each bracket pair and each unary minus adds a level for
    /// what it encloses.
    pub(crate) const fn depth(&self) -> usize {
        self.depth
    }

    /// Whether a value is missing at `index`: the place lies between the
    /// tokens around a missing operand.
    pub(crate) fn needs_operand_at(&self, index: usize) -> bool {
        self.gaps
            .iter()
            .any(|&(from, to)| from <= index && index <= to)
    }

    /// Whether the block is one operand: a number, a name, or a call or a
    /// bracketed expression whose bracket is closed, and nothing beside it.
    pub(crate) fn is_single_operand(&self) -> bool {
        let Some(root) = self.node(self.root) else {
            return false;
        };
        let single = match root.kind {
            OpKind::Number | OpKind::Name | OpKind::Invalid => true,
            OpKind::Call | OpKind::Group => root
                .brackets
                .is_some_and(|brackets| brackets.right.is_some()),
            _ => false,
        };
        single
            && self
                .unread
                .iter()
                .filter_map(|&leaf| self.node(leaf))
                .all(|leaf| {
                    root.origin.start() <= leaf.origin.start()
                        && leaf.origin.end() <= root.origin.end()
                })
    }

    /// Whether a comparison, an equals sign or a comma stands outside the
    /// brackets of the block, so that the block is more than a value.
    pub(crate) const fn is_beyond_a_value(&self) -> bool {
        self.beyond_a_value
    }

    fn node(&self, node: OpId) -> Option<&Node> {
        self.nodes.get(node.0)
    }
}

/// What the parser adds to a tree.
impl OperationTree {
    /// The items between two places of the block.
    pub(crate) fn part(&self, start: usize, end: usize) -> Fragment {
        Fragment::between(self.block, start, end)
    }

    /// Adds a node without parts over the items between two places.
    pub(crate) fn leaf(&mut self, kind: OpKind, start: usize, end: usize) -> OpId {
        let origin = self.part(start, end);
        self.add(kind, origin, Parts::default())
    }

    /// Adds the leaf of a name that `text` spells from `start` on.
    pub(crate) fn name_leaf(&mut self, text: &[char], start: usize) -> OpId {
        let origin = self.part(start, start + text.len());
        let parts = Parts {
            name: Some((text, start)),
            ..Parts::default()
        };
        self.add(OpKind::Name, origin, parts)
    }

    /// Adds a node made of `parts`, at least one of which is there. Its range
    /// runs from the first of them to the last.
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
            .for_each(|child| widen(child.origin));
        let origin = self.part(start.min(end), end);
        self.add(kind, origin, parts)
    }

    fn add(&mut self, kind: OpKind, origin: Fragment, parts: Parts<'_>) -> OpId {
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
            origin,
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
        self.unread.push(leaf);
    }

    /// Notes a hole at `index`.
    pub(crate) fn add_hole(&mut self, kind: HoleKind, index: usize) {
        self.holes.push(Hole {
            kind,
            position: Position {
                block: self.block,
                index,
            },
        });
    }

    /// Notes that a value is missing between two places.
    pub(crate) fn add_gap(&mut self, from: usize, to: usize) {
        self.gaps.push((from, to));
    }

    /// Notes an invalid part; the one that starts first is kept.
    pub(crate) fn add_invalid(&mut self, kind: InvalidKind, start: usize, end: usize) {
        let first = self
            .invalid
            .is_none_or(|invalid| start < invalid.fragment.start());
        if first {
            self.invalid = Some(Invalid {
                kind,
                fragment: self.part(start, end),
            });
        }
    }

    /// Notes that brackets and unary minus signs nest `depth` deep.
    pub(crate) fn add_depth(&mut self, depth: usize) {
        self.depth = self.depth.max(depth);
    }

    /// Notes that a comparison, an equals sign or a comma stands outside the
    /// brackets of the block.
    pub(crate) const fn set_beyond_a_value(&mut self) {
        self.beyond_a_value = true;
    }

    /// Makes `root` the node of the whole block.
    pub(crate) fn set_root(&mut self, root: OpId) {
        self.root = root;
    }
}

#[cfg(test)]
mod tests;
