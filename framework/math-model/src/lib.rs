//! The editing structure of formulas, apart from the expressions of the
//! computer algebra library: one line of input with its cursor, selection,
//! holes and source version. Beside it, the [`version`] module holds the
//! three versions of a computation request and judges whether a result is
//! current, and the [`display`] module the display model of exact results,
//! which renders each result as lines of text against the versions it was
//! computed from, with the condition under which it holds. The
//! [`number_format`] module writes an exact number as a decimal or in scientific
//! or engineering notation, for an application that offers them. The
//! [`presentation`] module holds the tree of a formula in two dimensions, which a
//! layout engine sets, leaves out parts of a long one, and draws it in rows of
//! characters.
//!
//! An [`EditBuffer`] holds one line as a root block of characters and
//! two-dimensional templates, such as fractions, whose slots are blocks of
//! their own. Editing operations insert and delete characters and templates,
//! move the cursor, select and copy fragments; each checks its limits first and
//! changes nothing when it is rejected. Holes are not stored: [`parse`] derives them
//! from the line with the grammar of kalyx 0.2.0, so incomplete input such as
//! `1/□` stays representable. It gives the [`OperationTree`] of the line, which
//! says which operation works on which operands and where each of them stands;
//! [`EditBuffer::completeness`] is the state of that tree. A computation
//! receives a [`Snapshot`], never the buffer, so its result cannot change what
//! is being edited; [`Snapshot::tokens`] gives the tokens that the parser
//! reads.
//!
//! [`linear_text`] writes a formula with its templates as one line of
//! characters, for display, for copying and for kalyx, and
//! [`Snapshot::read_templates`] reads such a line back into templates.
//!
//! ```
//! use kosmo_math_model::{Completeness, EditBuffer, HoleKind, Item};
//!
//! // `2*` misses its second operand, at index 2.
//! let mut line = EditBuffer::new();
//! line.insert_text("2*")?;
//! let holes = match line.completeness() {
//!     Completeness::Incomplete(holes) => holes,
//!     _ => Vec::new(),
//! };
//! assert_eq!(holes.len(), 1);
//! assert_eq!(holes[0].kind, HoleKind::MissingOperand);
//! assert_eq!(holes[0].position.index, 2);
//!
//! // Copying the line `x+1` into the hole adds brackets.
//! let mut other = EditBuffer::new();
//! other.insert_text("x+1")?;
//! let snapshot = other.snapshot();
//! line.insert_fragment(&snapshot, snapshot.line())?;
//! let expected: Vec<Item> = "2*(x+1)".chars().map(Item::Char).collect();
//! assert_eq!(line.items(), expected.as_slice());
//! assert_eq!(line.completeness(), Completeness::Complete);
//!
//! // Two edits changed the content, so the source version is 2.
//! assert_eq!(line.version().get(), 2);
//! # Ok::<(), kosmo_math_model::Rejected>(())
//! ```

#![forbid(unsafe_code)]

extern crate alloc;

mod buffer;
mod call;
pub mod display;
mod linear_text;
mod navigation;
pub mod number_format;
mod parse;
pub mod presentation;
mod structure;
mod template;
#[cfg(test)]
mod test_notation;
mod tree;
pub mod version;

pub use buffer::{EditBuffer, EditState, Insertion, Rejected, Snapshot};
pub use call::CallAtCursor;
pub use linear_text::{LinearText, PartKind, TextPart, Writing, linear_text};
pub use parse::parse;
pub use structure::{Fragment, Item, NodeId, Place, Position, Selection, Slot};
pub use template::{SlotRole, TemplateKind};
pub use tree::{BinaryOp, Brackets, Items, OpId, OpKind, OperationTree, Origin, RelationOp, Start};

/// The most items a line holds, those of its slots included. Every character
/// is one item and one byte, and a template is one item beside what its slots
/// hold.
pub const MAX_ITEMS: usize = 4096;

/// The most bytes that one insertion of text or of a fragment holds.
pub const MAX_INSERT_BYTES: usize = 4096;

/// The deepest a line may nest: each slot of a template, each bracket pair and
/// each unary minus sign adds one level for what it encloses, so `((1))` and
/// `--1` have the depth 2, and so has a fraction in a numerator. Exponents
/// that are written as characters and chains of binary operators add none.
pub const MAX_PARSE_DEPTH: usize = 64;

/// Whether a line is complete, incomplete or invalid; every line is exactly
/// one of the three.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completeness {
    /// The line follows the grammar.
    Complete,
    /// The line misses something; filling its holes can complete it. The
    /// holes are in reading order.
    Incomplete(Vec<Hole>),
    /// No filling of holes can complete the line. The invalid part that
    /// starts first is given.
    Invalid(Invalid),
}

/// A place where the line misses something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hole {
    /// What is missing.
    pub kind: HoleKind,
    /// Where it is missing: at the start of the token after it, or at the
    /// end of its block, the line or a slot, when no token follows.
    pub position: Position,
}

/// What a hole misses.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HoleKind {
    /// The line holds no token, only spaces or nothing.
    EmptyLine,
    /// An operand is missing, as in `1/`, `+1`, `()` or an empty slot, or a
    /// whole condition, binding or name, as after the comma of
    /// `substitute(x, )`.
    MissingOperand,
    /// Two operands follow each other without an operator, as in `2x` or
    /// `2(x+1)`, or with a template beside an operand.
    MissingOperator,
    /// A condition is only a value, as in `piecewise(x, 1, 2)`, and misses
    /// its comparison and the right side; or a binding is only a name, as in
    /// `substitute(x, y)`, and misses its `=` and the value.
    MissingRelation,
    /// A call has fewer arguments than its head takes, as in `rootn(8)`;
    /// there is one hole for each missing argument, at the end of the call.
    MissingArgument,
    /// A left bracket is not closed; the hole is at the end of its block.
    MissingRightBracket,
}

/// The first part of a line that makes it invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Invalid {
    /// Why it is invalid.
    pub kind: InvalidKind,
    /// Its items.
    pub fragment: Fragment,
}

/// Why a part of a line is invalid.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InvalidKind {
    /// A run of digits and points that cannot form a number, such as
    /// `1.2.3` or a lone `.`.
    MalformedNumber,
    /// A right bracket without a left bracket before it.
    SurplusRightBracket,
    /// A comma outside the brackets of a call, as in `1, 2`, or after the
    /// last argument that the head takes, as in `sin(x, y)`.
    SurplusComma,
    /// A condition where a value must stand: the comparison sign of `x > 0`
    /// as an input, the second sign of `1 < x < 2`, or the name of a call
    /// such as `not(x > 0)`. Also what follows a condition that is whole, as
    /// the `+` of `true + 1`.
    MisplacedCondition,
    /// An equals sign that does not follow the name of a binding.
    MisplacedEquals,
    /// Something other than one bare name where a name must stand, as in
    /// `derivative(x, x+1, 1)` or `substitute(x, 2 = 1)`.
    NotAName,
    /// The name of a binding that an earlier binding of the same call has,
    /// once both have their `=`.
    RepeatedName,
    /// A character that no formula holds, or a `!` without `=` after it.
    UnreadableCharacter,
    /// A token that the start symbol of a set, a number field or a field
    /// element does not allow where it stands.
    UnexpectedToken,
}

/// A token of a line as the parser reads it, from
/// [`Snapshot::tokens`]. Spaces separate tokens and belong to none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    /// What the token is.
    pub kind: TokenKind,
    /// Its items, never empty.
    pub fragment: Fragment,
}

/// What a token is.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A run of digits and points, such as `12`, `1.5`, `.5` or `1.`. A run
    /// that cannot form a number, such as `1.2.3`, is a number token too,
    /// which makes the line invalid.
    Number,
    /// A letter or `_`, followed by letters, digits and `_`.
    Name,
    /// One of `+`, `-`, `*`, `/` and `^`.
    Operator,
    /// One of `==`, `!=`, `<`, `<=`, `>` and `>=`.
    Relation,
    /// `=`.
    Equals,
    /// `,`.
    Comma,
    /// `(`.
    LeftBracket,
    /// `)`.
    RightBracket,
    /// A two-dimensional template, with all that its slots hold.
    Template,
    /// Any other character, such as a `!` without `=` after it, which makes
    /// the line invalid.
    Unreadable,
}
