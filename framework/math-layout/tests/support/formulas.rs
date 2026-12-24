//! The formulas of the goldens, as presentation trees. The file needs the
//! crate `kosmo-math-model` alone, so that a test of another crate can
//! include it and set the same formulas.
//!
//! A tree is made as a reader of its line would make it: the origins are the
//! items of the block 0, which holds the line that the function of the formula
//! names. A tree of an editing structure has the blocks and the templates
//! that it names instead.

use core::ops::Range;

use kosmo_math_model::presentation::{Identifier, Node, NodeKind, Notation, Operator, Symbol};
use kosmo_math_model::{Fragment, HoleKind, NodeId, Origin};

/// A formula of a golden.
pub struct Formula {
    /// The name of the golden.
    pub name: &'static str,
    /// The line that the tree is written as.
    pub line: &'static str,
    /// Makes the tree.
    pub tree: fn() -> Node,
}

const fn formula(name: &'static str, line: &'static str, tree: fn() -> Node) -> Formula {
    Formula { name, line, tree }
}

/// Every formula, in the order of the goldens.
pub const FORMULAS: [Formula; 20] = [
    formula("sum", "a + b - c", sum),
    formula("product", "2*x*y", product),
    formula("scientific", "1.5*10^4", scientific),
    formula("negated-name", "-x", negated_name),
    formula("equals-negative", "a == -b", equals_negative),
    formula("names", "pi*r + x1", names),
    formula("upright-factor", "2*ln*x", upright_factor),
    formula("typed-line", "x <= pi/2^k", typed_line),
    formula("relations", "x != 0, y >= 1", relations),
    formula("half", "1/2", half),
    formula("wide-fraction", "(x + 1)/(x + y + 2)", wide_fraction),
    formula(
        "three-deep-fraction",
        "1/(1 + 1/(1 + 1/x))",
        three_deep_fraction,
    ),
    formula("square", "x^2", square),
    formula("fraction-in-exponent", "x^(1/2)", fraction_in_exponent),
    formula("twice-raised", "x^(2^2)", twice_raised),
    formula("four-levels", "2^(2^(2^2))", four_levels),
    formula("negated-square", "-x^2", negated_square),
    formula("squares-in-fraction", "x^2/y^2", squares_in_fraction),
    formula("holes", "□ + □/□", holes),
    formula("empty-line", "□", empty_line),
];

/// The node of `kind` that shows `origin`. The formulas are far from as deep
/// as a tree can be.
pub fn node(kind: NodeKind, origin: Origin) -> Node {
    match Node::new(kind, origin) {
        Ok(node) => node,
        Err(error) => unreachable!("{error}"),
    }
}

/// The items `range` of the block `block`.
pub fn within(block: u64, range: Range<usize>) -> Origin {
    match Fragment::new(NodeId::new(block), range) {
        Some(items) => Origin::Fragment(items),
        None => Origin::Frame,
    }
}

/// The items `range` of the line.
pub fn at(range: Range<usize>) -> Origin {
    within(0, range)
}

pub fn number(digits: &str, origin: Origin) -> Node {
    node(NodeKind::Number(digits.into()), origin)
}

pub fn name(text: &str, origin: Origin) -> Node {
    node(NodeKind::Identifier(text.into()), origin)
}

pub fn infix(symbol: Symbol, origin: Origin) -> Node {
    node(NodeKind::Operator(Operator::infix(symbol)), origin)
}

pub fn minus_sign(origin: Origin) -> Node {
    node(NodeKind::Operator(Operator::prefix(Symbol::Minus)), origin)
}

pub fn row(nodes: Vec<Node>, origin: Origin) -> Node {
    node(NodeKind::Row(nodes), origin)
}

pub fn fraction(numerator: Node, denominator: Node, origin: Origin) -> Node {
    node(
        NodeKind::Fraction {
            numerator,
            denominator,
        },
        origin,
    )
}

pub fn power(base: Node, exponent: Node, origin: Origin) -> Node {
    node(NodeKind::Superscript { base, exponent }, origin)
}

pub fn hole(kind: HoleKind, origin: Origin) -> Node {
    node(NodeKind::Hole(kind), origin)
}

/// `a+b-c`.
fn sum() -> Node {
    let nodes = vec![
        name("a", at(0..1)),
        infix(Symbol::Plus, at(1..2)),
        name("b", at(2..3)),
        infix(Symbol::Minus, at(3..4)),
        name("c", at(4..5)),
    ];
    row(nodes, at(0..5))
}

/// `2*x*y`.
fn product() -> Node {
    let nodes = vec![
        number("2", at(0..1)),
        infix(Symbol::Times, at(1..2)),
        name("x", at(2..3)),
        infix(Symbol::Times, at(3..4)),
        name("y", at(4..5)),
    ];
    row(nodes, at(0..5))
}

/// `1.5*10^4`, a number in scientific notation.
fn scientific() -> Node {
    let nodes = vec![
        number("1.5", at(0..3)),
        infix(Symbol::Cross, at(3..4)),
        power(number("10", at(4..6)), number("4", at(7..8)), at(4..8)),
    ];
    row(nodes, at(0..8))
}

/// `-x`.
fn negated_name() -> Node {
    let nodes = vec![minus_sign(at(0..1)), name("x", at(1..2))];
    row(nodes, at(0..2))
}

/// `a==-b`, with the negative value as a row inside the row.
fn equals_negative() -> Node {
    let negative = vec![minus_sign(at(3..4)), name("b", at(4..5))];
    let nodes = vec![
        name("a", at(0..1)),
        infix(Symbol::Equal, at(1..3)),
        row(negative, at(3..5)),
    ];
    row(nodes, at(0..5))
}

/// `pi*r+x1`, with the product as a row inside the row.
fn names() -> Node {
    let product = vec![
        name("pi", at(0..2)),
        infix(Symbol::Times, at(2..3)),
        name("r", at(3..4)),
    ];
    let nodes = vec![
        row(product, at(0..4)),
        infix(Symbol::Plus, at(4..5)),
        name("x1", at(5..7)),
    ];
    row(nodes, at(0..7))
}

/// `2*ln*x` with multiplication signs that are not drawn.
fn upright_factor() -> Node {
    let nodes = vec![
        number("2", at(0..1)),
        infix(Symbol::InvisibleTimes, at(1..2)),
        name("ln", at(2..4)),
        infix(Symbol::InvisibleTimes, at(4..5)),
        name("x", at(5..6)),
    ];
    row(nodes, at(0..6))
}

/// `x <= pi/2^k` as it is typed: every character is drawn but the spaces.
fn typed_line() -> Node {
    let space = |range| node(NodeKind::Text(" ".into()), at(range));
    let relation = Operator::infix(Symbol::LessOrEqual).typed();
    let nodes = vec![
        name("x", at(0..1)),
        space(1..2),
        node(NodeKind::Operator(relation), at(2..4)),
        space(4..5),
        node(
            NodeKind::Identifier(Identifier::new("pi", Notation::Typed)),
            at(5..7),
        ),
        infix(Symbol::Slash, at(7..8)),
        number("2", at(8..9)),
        infix(Symbol::Caret, at(9..10)),
        name("k", at(10..11)),
    ];
    row(nodes, at(0..11))
}

/// `x!=0,y>=1`.
fn relations() -> Node {
    let first = vec![
        name("x", at(0..1)),
        infix(Symbol::NotEqual, at(1..3)),
        number("0", at(3..4)),
    ];
    let second = vec![
        name("y", at(5..6)),
        infix(Symbol::GreaterOrEqual, at(6..8)),
        number("1", at(8..9)),
    ];
    let nodes = vec![
        row(first, at(0..4)),
        infix(Symbol::Comma, at(4..5)),
        row(second, at(5..9)),
    ];
    row(nodes, at(0..9))
}

/// The template 1 alone in the line, with the slots 2 and 3.
fn half() -> Node {
    let half = fraction(
        number("1", within(2, 0..1)),
        number("2", within(3, 0..1)),
        Origin::Template(NodeId::new(1)),
    );
    row(vec![half], at(0..1))
}

/// `(x+1)/(x+y+2)`.
fn wide_fraction() -> Node {
    let above = vec![
        name("x", at(1..2)),
        infix(Symbol::Plus, at(2..3)),
        number("1", at(3..4)),
    ];
    let below = vec![
        name("x", at(7..8)),
        infix(Symbol::Plus, at(8..9)),
        name("y", at(9..10)),
        infix(Symbol::Plus, at(10..11)),
        number("2", at(11..12)),
    ];
    fraction(row(above, at(0..5)), row(below, at(6..13)), at(0..13))
}

/// `1/(1+1/(1+1/x))`.
fn three_deep_fraction() -> Node {
    let deepest = fraction(number("1", at(10..11)), name("x", at(12..13)), at(10..13));
    let inner = vec![
        number("1", at(8..9)),
        infix(Symbol::Plus, at(9..10)),
        deepest,
    ];
    let middle = fraction(number("1", at(5..6)), row(inner, at(7..14)), at(5..14));
    let outer = vec![number("1", at(3..4)), infix(Symbol::Plus, at(4..5)), middle];
    fraction(number("1", at(0..1)), row(outer, at(2..15)), at(0..15))
}

/// `x^2`.
fn square() -> Node {
    power(name("x", at(0..1)), number("2", at(2..3)), at(0..3))
}

/// The name x and the template 1 in the line. Its slot 2 holds the template
/// 3 with the slots 4 and 5.
fn fraction_in_exponent() -> Node {
    let half = fraction(
        number("1", within(4, 0..1)),
        number("2", within(5, 0..1)),
        Origin::Template(NodeId::new(3)),
    );
    let raised = power(
        name("x", at(0..1)),
        row(vec![half], within(2, 0..1)),
        Origin::Template(NodeId::new(1)),
    );
    row(vec![raised], at(0..2))
}

/// `x^(2^2)`.
fn twice_raised() -> Node {
    let exponent = power(number("2", at(3..4)), number("2", at(5..6)), at(2..7));
    power(name("x", at(0..1)), exponent, at(0..7))
}

/// `2^(2^(2^2))`.
fn four_levels() -> Node {
    let deepest = power(number("2", at(6..7)), number("2", at(8..9)), at(5..10));
    let middle = power(number("2", at(3..4)), deepest, at(2..11));
    power(number("2", at(0..1)), middle, at(0..11))
}

/// `-x^2`.
fn negated_square() -> Node {
    let square = power(name("x", at(1..2)), number("2", at(3..4)), at(1..4));
    row(vec![minus_sign(at(0..1)), square], at(0..4))
}

/// `x^2/y^2`.
fn squares_in_fraction() -> Node {
    fraction(
        power(name("x", at(0..1)), number("2", at(2..3)), at(0..3)),
        power(name("y", at(4..5)), number("2", at(6..7)), at(4..7)),
        at(0..7),
    )
}

/// `+/`, which misses three operands.
fn holes() -> Node {
    let missing = |index| hole(HoleKind::MissingOperand, at(index..index));
    let nodes = vec![
        missing(0),
        infix(Symbol::Plus, at(0..1)),
        fraction(missing(1), missing(2), at(1..2)),
    ];
    row(nodes, at(0..2))
}

/// The line without items.
fn empty_line() -> Node {
    hole(HoleKind::EmptyLine, at(0..0))
}
