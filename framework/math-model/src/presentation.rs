//! The presentation tree: what a formula looks like in two dimensions,
//! before it is laid out.
//!
//! A [`PresentationTree`] is made of [`Node`]s. Each node has one
//! [`NodeKind`], such as a fraction with its numerator and denominator, and
//! exactly one [`Origin`], the part of the source that it shows. A layout
//! engine reads the tree and nothing else about the formula. Sizes, spacing
//! and glyphs follow from the kinds and the metrics of a font and are not in
//! the tree.
//!
//! [`Node::new`] is the only way to make a node, and a node keeps the kind,
//! the children and the origin that it was made with. It refuses a node with
//! more than [`MAX_LEVELS`] levels.
//!
//! The origins of one tree are about one source: an editing structure, or
//! the display text of one result. A block identity says nothing across two
//! sources, so the value of a result and its condition are two trees, each
//! with the [`DisplayBlock`] that it is about: see
//! [`DisplayItem::parts`](crate::display::DisplayItem::parts).
//!
//! # Rows and the places in a block
//!
//! A cursor position is a block and an index, and an [`Origin::Template`]
//! names neither the block that the template is in nor its index there. A
//! layout finds them from the row that shows the block, so these hold in
//! every tree that [`PresentationTree::of_structure`] makes from an editing
//! structure:
//!
//! - A block that a single node with a fragment shows, such as one number,
//!   one name or one pair of brackets, is that node, whose origin is all
//!   items of the block. An empty block is its hole. Any other block is a
//!   [`NodeKind::Row`] with the origin of all its items, also when it holds
//!   a single template, or a single sign beside the hole of its operand.
//! - The nodes of the row lie end to end and cover the items. A node with a
//!   fragment covers the items of the fragment, a node with a template one
//!   item, and a node without a source what its children cover. A
//!   superscript that is a template covers its base as well, which is not
//!   in the template.
//! - Typed spaces are a [`NodeKind::Text`] of these spaces. They are not
//!   drawn and take no width, and the spacing goes by what stands before and
//!   after them.
//!
//! A tree made from a line of text or from the text of a result shows less than
//! the text has. These need no node: spaces, the `/` of a fraction, the
//! brackets that a fraction or a superscript makes needless, the name, the
//! brackets and the commas of a call that is drawn as a shape, the name and the
//! brackets of `and` and `or`, the brackets of `not`, and what stands between
//! two conditions or assumptions of a [`NodeKind::ConditionList`]. Such a
//! character belongs to the innermost node whose origin holds it. Needless
//! brackets leave the row that they were around, also when it holds a single
//! node: the numerator of `(x)/2` is a row of the items 0 to 3 with the name
//! `x`, the item 1, in it.
//! [`PresentationTree::of_line`] makes these trees, and
//! [`DisplayItem::parts`](crate::display::DisplayItem::parts) those of results.
//!
//! # Long formulas
//!
//! [`PresentationTree::shortened`] gives a tree in which an
//! [`NodeKind::Ellipsis`] stands for most of the terms of a long sum, of the
//! factors of a long product, of the digits of a long number and of the levels
//! of a deep formula, and [`shorten_value`] does this for a result. The mark
//! has the origin of what it stands for, so the nodes of a row still lie end to
//! end, and the digits of a number on both sides of a mark are a row with the
//! origin of the number. Digits that are none of the text, those of a number in
//! another notation, have no source, and neither has a mark for them.
//!
//! # One node for each origin
//!
//! No two nodes of a tree have the same origin, so that a template and a
//! range of items each name one node, but for two cases:
//!
//! - Holes at the same place.
//! - A row whose items one of its nodes covers alone, beside holes: when only
//!   `-` is typed, the row of the block and the sign are both the item 0. The
//!   origin names the row.
//!
//! Where one node only goes around another and both would show the same, the
//! outer one has the origin and the inner one is [`Origin::Frame`]. Brackets
//! that are added around a piecewise value have the items of the value; its
//! row inside them keeps the template that it comes from, and has no source
//! when it comes from a line of text. An error mark is the other way round:
//! it never has a source, and what it marks keeps its own.
//!
//! A number that [`DisplayItem::parts_in`](crate::display::DisplayItem::parts_in)
//! writes in another notation than its text is one node with the origin of the
//! whole text. When it is a row of a sign, digits and a power of ten, these show no
//! part of the text and have no source, and neither has the ≈ before a rounded
//! number.
//!
//! # What stands side by side
//!
//! Two operands never stand side by side: a missing operator is a
//! [`NodeKind::Hole`]. Only a function and its brackets do, and the parts of
//! a number that an ellipsis cuts.
//!
//! A row directly in a row that is no pair of brackets or bars and no
//! piecewise table is laid out as if its nodes stood in its place, and so is
//! what an [`NodeKind::ErrorMark`] marks: neither changes the spacing or
//! where a line can break.
//!
//! ```
//! use kosmo_math_model::presentation::{Node, NodeKind, Operator, PresentationTree, Symbol};
//! use kosmo_math_model::{Fragment, NodeId, Origin};
//!
//! // `1/2`, read from the three items of block 0.
//! let block = NodeId::new(0);
//! let items = |range| Fragment::new(block, range).map_or(Origin::Frame, Origin::Fragment);
//! let one = Node::new(NodeKind::Number("1".into()), items(0..1))?;
//! let two = Node::new(NodeKind::Number("2".into()), items(2..3))?;
//! let half = Node::new(NodeKind::Fraction { numerator: one, denominator: two }, items(0..3))?;
//! assert_eq!(half.count(), 3);
//!
//! // The operand of a product gets brackets when it is written in one line.
//! let x = Node::new(NodeKind::Identifier("x".into()), Origin::Frame)?;
//! let times = Node::new(NodeKind::Operator(Operator::infix(Symbol::Times)), Origin::Frame)?;
//! let product = Node::new(NodeKind::Row(vec![x, times, half]), Origin::Frame)?;
//! assert_eq!(PresentationTree::new(product).linear_text(), "x*(1/2)");
//! # Ok::<(), kosmo_math_model::presentation::TooDeep>(())
//! ```

use alloc::sync::Arc;
use core::{fmt, mem};

use crate::display::MAX_DISPLAY_BYTES;
use crate::{HoleKind, Origin};

mod block;
mod cells;
mod copy;
mod edit;
mod elide;
mod from_tree;
mod invisible;
mod line_breaks;
mod linear;
mod mark;
mod number;
mod places;
mod result;
mod symbol;

pub use block::{DisplayBlock, DisplayBlockError};
pub use cells::{CharacterGrid, Charset};
pub use copy::CopiedText;
pub use elide::{Bounds, Omission, OmissionId, Opened, Shortened};
pub use invisible::{is_invisible, visible_form};
pub use places::ResultRange;
pub use result::{ResultPart, ResultRole, shorten_value};
pub use symbol::{Form, Identifier, Notation, Operator, Symbol};

/// The most levels of nodes that a tree has, its leaves included.
///
/// The 64 levels that an editing structure nests need 322 of them when the
/// rows are flat: a piecewise value with a superscript in the value of the
/// next takes five levels, its row, the superscript, the added brackets, the
/// row of the brace and the table, and the condition of the innermost one two
/// more. A row of its own for each product and each sum adds to that. A
/// formula with many superscripts one after the other in one block, or a long
/// result, can need more than the bound. Its tree cannot be made, and it is
/// shown as a line of text.
///
/// Making, comparing, writing and dropping a tree take no more of the stack
/// for more levels. The bound is for whoever goes through a tree with calls
/// inside each other, as a layout does and its `Debug` output.
pub const MAX_LEVELS: usize = 512;

/// The most nodes of a tree that [`PresentationTree::of_line`] makes, as many
/// as the bytes of the longest display text. A long text of short parts without
/// spaces, such as a sum of products, can need more. A layout engine can have a
/// lower bound of its own: a tree that is too large for it is still made, so
/// that parts of it can be left out.
pub const MAX_NODES: usize = MAX_DISPLAY_BYTES;

/// A formula as a tree of nodes, ready to be laid out. It is read-only, and
/// a copy of it shares the nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationTree {
    root: Node,
}

impl PresentationTree {
    /// The tree with the node `root` at its top.
    pub const fn new(root: Node) -> PresentationTree {
        PresentationTree { root }
    }

    /// The node at the top.
    pub const fn root(&self) -> &Node {
        &self.root
    }

    /// The tree written in one line, as [`Node::linear_text`] writes it.
    pub fn linear_text(&self) -> String {
        self.root.linear_text()
    }
}

/// A node of a presentation tree: its kind with its children, and its
/// origin. It cannot be changed, and a copy of it is cheap: it shares the
/// children.
#[derive(Clone, Debug)]
pub struct Node(Arc<Parts>);

#[derive(Debug)]
struct Parts {
    kind: NodeKind,
    origin: Origin,
    count: usize,
    levels: usize,
}

/// Drops the nodes below one after the other instead of each inside the one
/// above it.
impl Drop for Parts {
    fn drop(&mut self) {
        // The children of a node of two levels have none to drop.
        if self.levels <= 2 {
            return;
        }
        let mut waiting = self.kind.take_children();
        while let Some(node) = waiting.pop() {
            // Nodes that another tree shares stay.
            if let Some(mut parts) = Arc::into_inner(node.0) {
                waiting.append(&mut parts.kind.take_children());
            }
        }
    }
}

/// Two nodes are equal when their kinds, their origins and their children
/// are. Nodes that share their parts are found equal without a look at the
/// children.
impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        // The pairs that wait are a list, not calls inside each other.
        let mut waiting = vec![(self, other)];
        while let Some((one, two)) = waiting.pop() {
            if Arc::ptr_eq(&one.0, &two.0) {
                continue;
            }
            let same = one.count() == two.count()
                && one.origin() == two.origin()
                && one.kind().is_like(two.kind());
            if !same {
                return false;
            }
            waiting.extend(one.children().zip(two.children()));
        }
        true
    }
}

impl Eq for Node {}

impl Node {
    /// The node of `kind` that shows `origin`, or [`TooDeep`] when it would
    /// have more than [`MAX_LEVELS`] levels. A node without children always
    /// succeeds.
    pub fn new(kind: NodeKind, origin: Origin) -> Result<Node, TooDeep> {
        let (mut count, mut levels) = (1_usize, 0);
        for child in kind.children() {
            count = count.saturating_add(child.count());
            levels = levels.max(child.levels());
        }
        if levels >= MAX_LEVELS {
            return Err(TooDeep);
        }
        Ok(Node(Arc::new(Parts {
            kind,
            origin,
            count,
            levels: levels + 1,
        })))
    }

    /// The [`NodeKind::Text`] of `text`, which has no children and so is never
    /// too deep.
    fn text(text: String, origin: Origin) -> Node {
        Node(Arc::new(Parts {
            kind: NodeKind::Text(text),
            origin,
            count: 1,
            levels: 1,
        }))
    }

    /// What the node is, with its children.
    pub fn kind(&self) -> &NodeKind {
        &self.0.kind
    }

    /// The part of the source that the node shows.
    pub fn origin(&self) -> Origin {
        self.0.origin
    }

    /// The number of nodes of the subtree, this one included.
    pub fn count(&self) -> usize {
        self.0.count
    }

    /// The number of levels of the subtree: 1 for a node without children.
    /// Rows and marks are levels too, so this is not how deep templates and
    /// brackets nest.
    pub fn levels(&self) -> usize {
        self.0.levels
    }

    /// The children, as [`NodeKind::children`] gives them.
    pub fn children(&self) -> impl Iterator<Item = &Node> {
        self.0.kind.children()
    }

    /// The subtree written in one line, in the characters of the input.
    ///
    /// - A symbol is written as it is typed: `*`, `<=` and `pi`, not ⋅, ≤
    ///   and π. An infix sign has a space on each side where something
    ///   stands, except `*`, `/` and `^`, and a comma has one after it. The
    ///   spaces that were typed are left out.
    /// - Roots, bars and a piecewise table are written as the calls `sqrt`,
    ///   `rootn`, `abs` and `piecewise`, and the connectives as `and`, `or`
    ///   and `not`.
    /// - Brackets that were added only to show a part, which are
    ///   [`Origin::Frame`], are left out around the whole subtree and around
    ///   an operand of a connective, an argument of a call here.
    /// - Brackets are added where the line would read differently without
    ///   them: around a numerator, a denominator, an exponent and a base
    ///   that is not one operand, around a base or an exponent that has a
    ///   superscript itself, also when the sign `^` follows it, and around a
    ///   fraction after `*`, `/`, `^` or the minus sign of an operand, or
    ///   before `^`.
    /// - What cannot be typed is written so that it cannot be read back
    ///   either: a hole as `□`, an ellipsis as `... (3 terms)`, a subscript
    ///   as `x_[1]`, a badge as `[text]` and a table that is not piecewise
    ///   as `[a, b; c, d]`.
    /// - An error mark is written as what it marks.
    ///
    /// The names `true` and `false` get no brackets of their own, so a
    /// comparison that starts with one of them as a variable, such as
    /// `true/2 == x`, does not read back.
    ///
    /// The text is a normal form, not the source: `-3/4` read into a tree
    /// is written `(-3)/4`. The source of a node is at its origin.
    pub fn linear_text(&self) -> String {
        linear::text_of(self)
    }
}

/// A node would have more than [`MAX_LEVELS`] levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TooDeep;

impl fmt::Display for TooDeep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the formula nests deeper than {MAX_LEVELS} levels")
    }
}

impl core::error::Error for TooDeep {}

/// What a node is. The kinds only grow; [`NodeKind::NAMES`] lists them.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// A number, by its digits and its point as they are written.
    Number(String),
    /// A name of a variable, a constant or a function.
    Identifier(Identifier),
    /// A sign: an operation, a relation, a bracket or a comma.
    Operator(Operator),
    /// Text that is not read as a formula, such as a result whose kind has
    /// no grammar, typed spaces, or the word `otherwise`. It holds the
    /// characters of the source, one for each item of its origin: whoever
    /// draws it shows an [invisible](is_invisible) character by its
    /// [`visible_form`].
    Text(String),
    /// Nodes side by side. A pair of brackets is one row: a stretchy
    /// prefix operator, what it encloses and a stretchy postfix operator.
    /// The bars of an absolute value are such a pair, and a piecewise table
    /// is a row of a stretchy `{` and a [`NodeKind::Table`]. The
    /// [module](self) says what else holds for rows.
    Row(Vec<Node>),
    /// A fraction.
    Fraction {
        /// Above the line.
        numerator: Node,
        /// Below the line.
        denominator: Node,
    },
    /// A square root.
    SquareRoot(Node),
    /// A root with a degree.
    NthRoot {
        /// Under the root.
        radicand: Node,
        /// The small number in front of the root.
        degree: Node,
    },
    /// A base with a superscript.
    Superscript {
        /// What carries the superscript.
        base: Node,
        /// Raised.
        exponent: Node,
    },
    /// A base with a subscript.
    Subscript {
        /// What carries the subscript.
        base: Node,
        /// Lowered.
        subscript: Node,
    },
    /// A base with a subscript and a superscript.
    SubSuperscript {
        /// What carries both.
        base: Node,
        /// Lowered.
        subscript: Node,
        /// Raised.
        exponent: Node,
    },
    /// A table with rows and columns.
    Table(Table),
    /// A place where the input misses something.
    Hole(HoleKind),
    /// The mark in the place of parts that are left out.
    Ellipsis(Ellipsis),
    /// Conditions or assumptions, one below the other.
    ConditionList(Vec<Node>),
    /// A short note beside a formula, such as that a result is stale.
    Badge(String),
    /// The part of a formula that an error is about. The mark has no source
    /// itself; several nodes of a row are marked as a row of their own.
    ErrorMark(Node),
}

/// Writes the names of the kinds and the kind of each name from one list. The
/// `match` has no wildcard, so a kind that the list lacks does not compile.
macro_rules! name_the_kinds {
    ($($kind:ident,)*) => {
        impl NodeKind {
            /// The names of the kinds, in their order here.
            pub const NAMES: &'static [&'static str] = &[$(stringify!($kind)),*];

            /// The name of the kind, one of [`NodeKind::NAMES`].
            pub const fn name(&self) -> &'static str {
                match self {
                    $(NodeKind::$kind { .. } => stringify!($kind),)*
                }
            }
        }
    };
}

name_the_kinds! {
    Number,
    Identifier,
    Operator,
    Text,
    Row,
    Fraction,
    SquareRoot,
    NthRoot,
    Superscript,
    Subscript,
    SubSuperscript,
    Table,
    Hole,
    Ellipsis,
    ConditionList,
    Badge,
    ErrorMark,
}

impl NodeKind {
    /// The children, which leaves the kind without them.
    fn take_children(&mut self) -> Vec<Node> {
        match mem::replace(self, NodeKind::Row(Vec::new())) {
            NodeKind::Number(_)
            | NodeKind::Identifier(_)
            | NodeKind::Operator(_)
            | NodeKind::Text(_)
            | NodeKind::Hole(_)
            | NodeKind::Ellipsis(_)
            | NodeKind::Badge(_) => Vec::new(),
            NodeKind::Row(nodes) | NodeKind::ConditionList(nodes) => nodes,
            NodeKind::Table(table) => table.cells,
            NodeKind::SquareRoot(child) | NodeKind::ErrorMark(child) => vec![child],
            NodeKind::Fraction {
                numerator: one,
                denominator: two,
            }
            | NodeKind::NthRoot {
                radicand: one,
                degree: two,
            }
            | NodeKind::Superscript {
                base: one,
                exponent: two,
            }
            | NodeKind::Subscript {
                base: one,
                subscript: two,
            } => vec![one, two],
            NodeKind::SubSuperscript {
                base,
                subscript,
                exponent,
            } => vec![base, subscript, exponent],
        }
    }

    /// Whether `other` is of the same kind and equal but for the children,
    /// whose number is the same.
    fn is_like(&self, other: &NodeKind) -> bool {
        // Without a wildcard for `self`: a new kind has to say what it holds.
        match self {
            NodeKind::Number(one) => matches!(other, NodeKind::Number(two) if one == two),
            NodeKind::Identifier(one) => matches!(other, NodeKind::Identifier(two) if one == two),
            NodeKind::Operator(one) => matches!(other, NodeKind::Operator(two) if one == two),
            NodeKind::Text(one) => matches!(other, NodeKind::Text(two) if one == two),
            NodeKind::Badge(one) => matches!(other, NodeKind::Badge(two) if one == two),
            NodeKind::Hole(one) => matches!(other, NodeKind::Hole(two) if one == two),
            NodeKind::Ellipsis(one) => matches!(other, NodeKind::Ellipsis(two) if one == two),
            NodeKind::Row(one) => matches!(other, NodeKind::Row(two) if one.len() == two.len()),
            NodeKind::ConditionList(one) => {
                matches!(other, NodeKind::ConditionList(two) if one.len() == two.len())
            }
            NodeKind::Table(one) => {
                matches!(other, NodeKind::Table(two)
                    if one.columns == two.columns && one.cells.len() == two.cells.len())
            }
            NodeKind::Fraction { .. }
            | NodeKind::SquareRoot(_)
            | NodeKind::NthRoot { .. }
            | NodeKind::Superscript { .. }
            | NodeKind::Subscript { .. }
            | NodeKind::SubSuperscript { .. }
            | NodeKind::ErrorMark(_) => self.name() == other.name(),
        }
    }

    /// The children in reading order: a numerator before its denominator, a
    /// degree before its radicand, a base before its scripts and the cells
    /// of a table row by row.
    pub fn children(&self) -> impl Iterator<Item = &Node> {
        let (list, boxed): (&[Node], [Option<&Node>; 3]) = match self {
            NodeKind::Number(_)
            | NodeKind::Identifier(_)
            | NodeKind::Operator(_)
            | NodeKind::Text(_)
            | NodeKind::Hole(_)
            | NodeKind::Ellipsis(_)
            | NodeKind::Badge(_) => (&[], [None; 3]),
            NodeKind::Row(nodes) | NodeKind::ConditionList(nodes) => (nodes, [None; 3]),
            NodeKind::Table(table) => (table.cells(), [None; 3]),
            NodeKind::SquareRoot(child) | NodeKind::ErrorMark(child) => {
                (&[], [Some(child), None, None])
            }
            NodeKind::Fraction {
                numerator,
                denominator,
            } => (&[], [Some(numerator), Some(denominator), None]),
            NodeKind::NthRoot { radicand, degree } => (&[], [Some(degree), Some(radicand), None]),
            NodeKind::Superscript { base, exponent } => (&[], [Some(base), Some(exponent), None]),
            NodeKind::Subscript { base, subscript } => (&[], [Some(base), Some(subscript), None]),
            NodeKind::SubSuperscript {
                base,
                subscript,
                exponent,
            } => (&[], [Some(base), Some(subscript), Some(exponent)]),
        };
        list.iter().chain(boxed.into_iter().flatten())
    }
}

/// The cells of a table, row by row. Every row has the same number of
/// cells, and there is at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    columns: usize,
    cells: Vec<Node>,
}

impl Table {
    /// The table with `columns` columns and the cells `cells`, or `None`
    /// when they do not fill at least one row or leave the last one short.
    pub fn new(columns: usize, cells: Vec<Node>) -> Option<Table> {
        let full = !cells.is_empty() && cells.len().checked_rem(columns) == Some(0);
        full.then_some(Table { columns, cells })
    }

    /// The number of rows.
    pub const fn rows(&self) -> usize {
        // `new` refuses a table without columns.
        self.cells.len() / self.columns
    }

    /// The number of columns.
    pub const fn columns(&self) -> usize {
        self.columns
    }

    /// All cells, row by row.
    pub fn cells(&self) -> &[Node] {
        &self.cells
    }

    /// The cell in the row `row` and the column `column`, both from 0.
    pub fn cell(&self, row: usize, column: usize) -> Option<&Node> {
        if column >= self.columns {
            return None;
        }
        self.cells
            .get(row.checked_mul(self.columns)?.checked_add(column)?)
    }
}

/// What an ellipsis stands for: parts that are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ellipsis {
    count: usize,
    what: Elided,
}

impl Ellipsis {
    /// The mark for `count` parts of the kind `what`.
    pub const fn new(count: usize, what: Elided) -> Ellipsis {
        Ellipsis { count, what }
    }

    /// How many parts are left out.
    pub const fn count(self) -> usize {
        self.count
    }

    /// What the parts are.
    pub const fn what(self) -> Elided {
        self.what
    }
}

/// The parts that an ellipsis stands for.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elided {
    /// The terms of a sum.
    Terms,
    /// The factors of a product.
    Factors,
    /// The digits of a number.
    Digits,
    /// The levels of a nested formula.
    Levels,
}
