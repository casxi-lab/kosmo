//! The formulas of the goldens, as presentation trees. The file needs the
//! crate `kosmo-math-model` alone, so that a test of another crate can
//! include it and set the same formulas.
//!
//! A tree is made as a reader of its line would make it: the origins are the
//! items of the block 0, which holds the line that the function of the formula
//! names. A tree of an editing structure has the blocks and the templates
//! that it names instead.

use core::ops::Range;

use kosmo_math_model::presentation::{
    Elided, Ellipsis, Identifier, Node, NodeKind, Notation, Operator, Symbol, Table,
};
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
pub const FORMULAS: [Formula; 48] = [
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
    formula("brackets", "(a + b)*c", brackets),
    formula("negative-base", "(-x)^2", negative_base),
    formula("fraction-base", "(1/2)^x", fraction_base),
    formula("nested-brackets", "((a + b)*c)^2", nested_brackets),
    formula("call", "f(x, y)", call),
    formula("absolute", "abs(x - 1)", absolute),
    formula("absolute-fraction", "abs(a/b)", absolute_fraction),
    formula("tall-brackets", "(1/(1 + 1/(1 + 1/x)))^2", tall_brackets),
    formula("unclosed-bracket", "(x + □□", unclosed_bracket),
    formula("missing-operator", "2□x", missing_operator),
    formula("square-root", "sqrt(2)", square_root),
    formula(
        "degree-over-fraction",
        "rootn((x + 1)/2, n)",
        degree_over_fraction,
    ),
    formula("nested-roots", "sqrt(1 + sqrt(1 + sqrt(x)))", nested_roots),
    formula("cube-root", "rootn(x + 1, 3)", cube_root),
    formula("piecewise", "piecewise(x > 0, x, -x)", piecewise),
    formula("piecewise-holes", "piecewise(□, x^2, □)", piecewise_holes),
    formula(
        "piecewise-tall",
        "piecewise(x > 0, 1/(1 + 1/x), 0)",
        piecewise_tall,
    ),
    formula("one-condition", "x != 0", one_condition),
    formula(
        "three-conditions",
        "and(x > 0, y != 0, x^2 <= 2)",
        three_conditions,
    ),
    formula(
        "connectives",
        "and(or(a == 0, b == 0), not(c == 0))",
        connectives,
    ),
    formula("elided-sum", "x + ... (37 terms) + 1", elided_sum),
    formula("elided-digits", "31415... (90 digits)2653", elided_digits),
    formula("stale-badge", "1/2[stale]", stale_badge),
    formula("marked-denominator", "x/(y - 1)", marked_denominator),
    formula(
        "quadratic-formula",
        "(-b + sqrt(b^2 - 4*a*c))/(2*a)",
        quadratic_formula,
    ),
    formula(
        "piecewise-power",
        "(piecewise(x > 0, x, 0))^2",
        piecewise_power,
    ),
    formula("marked-operator", "a + b[error]", marked_operator),
    formula("continued-text", "a b\u{202e}cx", continued_text),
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

pub fn root(radicand: Node, origin: Origin) -> Node {
    node(NodeKind::SquareRoot(radicand), origin)
}

pub fn root_of(radicand: Node, degree: Node, origin: Origin) -> Node {
    node(NodeKind::NthRoot { radicand, degree }, origin)
}

pub fn hole(kind: HoleKind, origin: Origin) -> Node {
    node(NodeKind::Hole(kind), origin)
}

pub fn ellipsis(count: usize, what: Elided, origin: Origin) -> Node {
    node(NodeKind::Ellipsis(Ellipsis::new(count, what)), origin)
}

/// The value `value` where `condition` holds and `other` everywhere else.
pub fn cases(value: Node, condition: Node, other: Node, origin: Origin) -> Node {
    let word = node(NodeKind::Text("otherwise".into()), Origin::Frame);
    let table = match Table::new(2, vec![value, condition, other, word]) {
        Some(table) => node(NodeKind::Table(table), Origin::Frame),
        None => unreachable!("four cells fill two rows"),
    };
    let brace = Operator::opening(Symbol::LeftBrace);
    row(
        vec![node(NodeKind::Operator(brace), Origin::Frame), table],
        origin,
    )
}

/// The relation `symbol` between `left` and `right`, whose items the row has:
/// the first of the line is `start`.
fn relation(left: Node, symbol: Symbol, right: Node, origin: Origin) -> Node {
    let sign = match (left.origin(), right.origin()) {
        (Origin::Fragment(left), Origin::Fragment(right)) => at(left.end()..right.start()),
        _ => Origin::Frame,
    };
    row(vec![left, infix(symbol, sign), right], origin)
}

/// `inside` in brackets that are the items `range` of the line. The brackets
/// are the first and the last of them.
pub fn bracketed(inside: Vec<Node>, range: Range<usize>) -> Node {
    let (first, last) = (range.start, range.end - 1);
    let left = Operator::opening(Symbol::LeftBracket);
    let right = Operator::closing(Symbol::RightBracket);
    let mut nodes = vec![node(NodeKind::Operator(left), at(first..first + 1))];
    nodes.extend(inside);
    nodes.push(node(NodeKind::Operator(right), at(last..range.end)));
    row(nodes, at(range))
}

/// `inside` between bars, which have no source.
fn between_bars(inside: Vec<Node>, origin: Origin) -> Node {
    let bar = |sign| node(NodeKind::Operator(sign), Origin::Frame);
    let mut nodes = vec![bar(Operator::opening(Symbol::Bar))];
    nodes.extend(inside);
    nodes.push(bar(Operator::closing(Symbol::Bar)));
    row(nodes, origin)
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

/// `a+b` of which the `a` is the item `from`.
fn sum_from(from: usize) -> Vec<Node> {
    vec![
        name("a", at(from..from + 1)),
        infix(Symbol::Plus, at(from + 1..from + 2)),
        name("b", at(from + 2..from + 3)),
    ]
}

/// `(a+b)*c`.
fn brackets() -> Node {
    let nodes = vec![
        bracketed(sum_from(1), 0..5),
        infix(Symbol::Times, at(5..6)),
        name("c", at(6..7)),
    ];
    row(nodes, at(0..7))
}

/// `(-x)^2`.
fn negative_base() -> Node {
    let negative = vec![minus_sign(at(1..2)), name("x", at(2..3))];
    power(bracketed(negative, 0..4), number("2", at(5..6)), at(0..6))
}

/// The template 4, whose base is the template 1 before it. The brackets
/// around the base are added.
fn fraction_base() -> Node {
    let half = fraction(
        number("1", within(2, 0..1)),
        number("2", within(3, 0..1)),
        Origin::Template(NodeId::new(1)),
    );
    let bracket = |sign| node(NodeKind::Operator(sign), Origin::Frame);
    let base = vec![
        bracket(Operator::opening(Symbol::LeftBracket)),
        half,
        bracket(Operator::closing(Symbol::RightBracket)),
    ];
    let raised = power(
        row(base, at(0..1)),
        name("x", within(5, 0..1)),
        Origin::Template(NodeId::new(4)),
    );
    row(vec![raised], at(0..2))
}

/// `((a+b)*c)^2`.
fn nested_brackets() -> Node {
    let product = vec![
        bracketed(sum_from(2), 1..6),
        infix(Symbol::Times, at(6..7)),
        name("c", at(7..8)),
    ];
    power(bracketed(product, 0..9), number("2", at(10..11)), at(0..11))
}

/// `f(x,y)`.
fn call() -> Node {
    let arguments = vec![
        name("x", at(2..3)),
        infix(Symbol::Comma, at(3..4)),
        name("y", at(4..5)),
    ];
    let nodes = vec![
        name("f", at(0..1)),
        infix(Symbol::Application, Origin::Frame),
        bracketed(arguments, 1..6),
    ];
    row(nodes, at(0..6))
}

/// `abs(x-1)`.
fn absolute() -> Node {
    let difference = vec![
        name("x", at(4..5)),
        infix(Symbol::Minus, at(5..6)),
        number("1", at(6..7)),
    ];
    between_bars(difference, at(0..8))
}

/// The template 1 in the line. Its slot 2 holds the template 3 with the slots
/// 4 and 5.
fn absolute_fraction() -> Node {
    let quotient = fraction(
        name("a", within(4, 0..1)),
        name("b", within(5, 0..1)),
        Origin::Template(NodeId::new(3)),
    );
    let inside = vec![row(vec![quotient], within(2, 0..1))];
    let absolute = between_bars(inside, Origin::Template(NodeId::new(1)));
    row(vec![absolute], at(0..1))
}

/// `(1/(1+1/(1+1/x)))^2`.
fn tall_brackets() -> Node {
    let deepest = fraction(number("1", at(11..12)), name("x", at(13..14)), at(11..14));
    let inner = vec![
        number("1", at(9..10)),
        infix(Symbol::Plus, at(10..11)),
        deepest,
    ];
    let middle = fraction(number("1", at(6..7)), row(inner, at(8..15)), at(6..15));
    let outer = vec![number("1", at(4..5)), infix(Symbol::Plus, at(5..6)), middle];
    let whole = fraction(number("1", at(1..2)), row(outer, at(3..16)), at(1..16));
    power(
        bracketed(vec![whole], 0..17),
        number("2", at(18..19)),
        at(0..19),
    )
}

/// `(x+`, which misses an operand and the right bracket.
fn unclosed_bracket() -> Node {
    let left = Operator::prefix(Symbol::LeftBracket);
    let nodes = vec![
        node(NodeKind::Operator(left), at(0..1)),
        name("x", at(1..2)),
        infix(Symbol::Plus, at(2..3)),
        hole(HoleKind::MissingOperand, at(3..3)),
        hole(HoleKind::MissingRightBracket, at(3..3)),
    ];
    row(nodes, at(0..3))
}

/// `2x`.
fn missing_operator() -> Node {
    let nodes = vec![
        number("2", at(0..1)),
        hole(HoleKind::MissingOperator, at(1..1)),
        name("x", at(1..2)),
    ];
    row(nodes, at(0..2))
}

/// `sqrt(2)`.
fn square_root() -> Node {
    root(number("2", at(5..6)), at(0..7))
}

/// The template 1 in the line. Its slot 2 holds the degree and its slot 3 the
/// template 4 with the slots 5 and 6.
fn degree_over_fraction() -> Node {
    let sum = vec![
        name("x", within(5, 0..1)),
        infix(Symbol::Plus, within(5, 1..2)),
        number("1", within(5, 2..3)),
    ];
    let quotient = fraction(
        row(sum, within(5, 0..3)),
        number("2", within(6, 0..1)),
        Origin::Template(NodeId::new(4)),
    );
    let whole = root_of(
        row(vec![quotient], within(3, 0..1)),
        name("n", within(2, 0..1)),
        Origin::Template(NodeId::new(1)),
    );
    row(vec![whole], at(0..1))
}

/// `sqrt(1+sqrt(1+sqrt(x)))`.
fn nested_roots() -> Node {
    let deepest = root(name("x", at(19..20)), at(14..21));
    let inner = vec![
        number("1", at(12..13)),
        infix(Symbol::Plus, at(13..14)),
        deepest,
    ];
    let middle = root(row(inner, at(12..21)), at(7..22));
    let outer = vec![number("1", at(5..6)), infix(Symbol::Plus, at(6..7)), middle];
    root(row(outer, at(5..22)), at(0..23))
}

/// `rootn(x+1,3)`.
fn cube_root() -> Node {
    let sum = vec![
        name("x", at(6..7)),
        infix(Symbol::Plus, at(7..8)),
        number("1", at(8..9)),
    ];
    root_of(row(sum, at(6..9)), number("3", at(10..11)), at(0..12))
}

/// `piecewise(x>0,x,-x)`.
fn piecewise() -> Node {
    let positive = relation(
        name("x", at(10..11)),
        Symbol::Greater,
        number("0", at(12..13)),
        at(10..13),
    );
    let negated = vec![minus_sign(at(16..17)), name("x", at(17..18))];
    cases(
        name("x", at(14..15)),
        positive,
        row(negated, at(16..18)),
        at(0..19),
    )
}

/// The template 1 in the line, with an empty condition in its slot 2, the
/// value in its slot 3 and an empty slot 4. The template 5 in the value has
/// the slot 6.
fn piecewise_holes() -> Node {
    let square = power(
        name("x", within(3, 0..1)),
        number("2", within(6, 0..1)),
        Origin::Template(NodeId::new(5)),
    );
    let table = cases(
        row(vec![square], within(3, 0..2)),
        hole(HoleKind::MissingOperand, within(2, 0..0)),
        hole(HoleKind::MissingOperand, within(4, 0..0)),
        Origin::Template(NodeId::new(1)),
    );
    row(vec![table], at(0..1))
}

/// `piecewise(x>0,1/(1+1/x),0)`.
fn piecewise_tall() -> Node {
    let positive = relation(
        name("x", at(10..11)),
        Symbol::Greater,
        number("0", at(12..13)),
        at(10..13),
    );
    let inner = fraction(number("1", at(19..20)), name("x", at(21..22)), at(19..22));
    let below = vec![
        number("1", at(17..18)),
        infix(Symbol::Plus, at(18..19)),
        inner,
    ];
    let tall = fraction(number("1", at(14..15)), row(below, at(16..23)), at(14..23));
    cases(tall, positive, number("0", at(24..25)), at(0..26))
}

/// `x!=0`. The list has the items that its only condition has.
fn one_condition() -> Node {
    let only = relation(
        name("x", at(0..1)),
        Symbol::NotEqual,
        number("0", at(3..4)),
        Origin::Frame,
    );
    node(NodeKind::ConditionList(vec![only]), at(0..4))
}

/// `and(x>0,y!=0,x^2<=2)`.
fn three_conditions() -> Node {
    let positive = relation(
        name("x", at(4..5)),
        Symbol::Greater,
        number("0", at(6..7)),
        at(4..7),
    );
    let other = relation(
        name("y", at(8..9)),
        Symbol::NotEqual,
        number("0", at(11..12)),
        at(8..12),
    );
    let square = power(name("x", at(13..14)), number("2", at(15..16)), at(13..16));
    let small = relation(
        square,
        Symbol::LessOrEqual,
        number("2", at(18..19)),
        at(13..19),
    );
    let conditions = vec![positive, other, small];
    node(NodeKind::ConditionList(conditions), at(0..20))
}

/// `and(or(a==0,b==0),not(c==0))`. The brackets are added and have the items
/// of what they enclose; ∧ and ∨ have the comma in their place, and ¬ the name
/// `not`.
fn connectives() -> Node {
    let bracket = |operator| node(NodeKind::Operator(operator), Origin::Frame);
    let added = |inside: Vec<Node>, origin| {
        let mut nodes = vec![bracket(Operator::opening(Symbol::LeftBracket))];
        nodes.extend(inside);
        nodes.push(bracket(Operator::closing(Symbol::RightBracket)));
        row(nodes, origin)
    };
    let zero = |variable, start: usize| {
        relation(
            name(variable, at(start..start + 1)),
            Symbol::Equal,
            number("0", at(start + 3..start + 4)),
            at(start..start + 4),
        )
    };
    let either = vec![zero("a", 7), infix(Symbol::Or, at(11..12)), zero("b", 12)];
    let equal = vec![
        name("c", at(22..23)),
        infix(Symbol::Equal, at(23..25)),
        number("0", at(25..26)),
    ];
    let denied = vec![
        node(
            NodeKind::Operator(Operator::prefix(Symbol::Not)),
            at(18..21),
        ),
        added(equal, at(22..26)),
    ];
    let nodes = vec![
        added(vec![row(either, Origin::Frame)], at(4..17)),
        infix(Symbol::And, at(17..18)),
        row(denied, at(18..27)),
    ];
    row(nodes, at(0..28))
}

/// A sum of 39 terms, of which the first and the last are shown.
fn elided_sum() -> Node {
    let nodes = vec![
        name("x", at(0..1)),
        infix(Symbol::Plus, at(1..2)),
        ellipsis(37, Elided::Terms, at(2..150)),
        infix(Symbol::Plus, at(150..151)),
        number("1", at(151..152)),
    ];
    row(nodes, at(0..152))
}

/// A number of 99 digits, of which the ends are shown.
fn elided_digits() -> Node {
    let nodes = vec![
        number("31415", at(0..5)),
        ellipsis(90, Elided::Digits, at(5..95)),
        number("2653", at(95..99)),
    ];
    row(nodes, at(0..99))
}

/// `1/2` and a note beside it, which is no part of the line.
fn stale_badge() -> Node {
    let half = fraction(number("1", at(0..1)), number("2", at(2..3)), at(0..3));
    let note = node(NodeKind::Badge("stale".into()), Origin::Frame);
    row(vec![half, note], Origin::Frame)
}

/// `x/(y-1)` with an error in the denominator.
fn marked_denominator() -> Node {
    let difference = vec![
        name("y", at(3..4)),
        infix(Symbol::Minus, at(4..5)),
        number("1", at(5..6)),
    ];
    let marked = NodeKind::ErrorMark(row(difference, at(2..7)));
    fraction(name("x", at(0..1)), node(marked, Origin::Frame), at(0..7))
}

/// `(-b+sqrt(b^2-4*a*c))/(2*a)`.
fn quadratic_formula() -> Node {
    let product = vec![
        number("4", at(13..14)),
        infix(Symbol::Times, at(14..15)),
        name("a", at(15..16)),
        infix(Symbol::Times, at(16..17)),
        name("c", at(17..18)),
    ];
    let inside = vec![
        power(name("b", at(9..10)), number("2", at(11..12)), at(9..12)),
        infix(Symbol::Minus, at(12..13)),
        row(product, at(13..18)),
    ];
    let negated = vec![minus_sign(at(1..2)), name("b", at(2..3))];
    let above = vec![
        row(negated, at(1..3)),
        infix(Symbol::Plus, at(3..4)),
        root(row(inside, at(9..18)), at(4..19)),
    ];
    let below = vec![
        number("2", at(22..23)),
        infix(Symbol::Times, at(23..24)),
        name("a", at(24..25)),
    ];
    fraction(row(above, at(0..20)), row(below, at(21..26)), at(0..26))
}

/// `piecewise(x>0,x,0)^2`. The brackets around the base are added and have the
/// items of the value.
fn piecewise_power() -> Node {
    let positive = relation(
        name("x", at(10..11)),
        Symbol::Greater,
        number("0", at(12..13)),
        at(10..13),
    );
    let bracket = |sign| node(NodeKind::Operator(sign), Origin::Frame);
    let base = vec![
        bracket(Operator::opening(Symbol::LeftBracket)),
        cases(
            name("x", at(14..15)),
            positive,
            number("0", at(16..17)),
            Origin::Frame,
        ),
        bracket(Operator::closing(Symbol::RightBracket)),
    ];
    power(row(base, at(0..18)), number("2", at(19..20)), at(0..20))
}

/// `a+b` with an error in the sign and what follows it, and a note beside it,
/// which is no part of the line.
fn marked_operator() -> Node {
    let marked = vec![infix(Symbol::Plus, at(1..2)), name("b", at(2..3))];
    let marked = node(NodeKind::ErrorMark(row(marked, at(1..3))), Origin::Frame);
    let sum = row(vec![name("a", at(0..1)), marked], at(0..3));
    let note = node(NodeKind::Badge("error".into()), Origin::Frame);
    row(vec![sum, note], Origin::Frame)
}

/// A text of five characters, of which the fourth cannot be seen, and a name.
fn continued_text() -> Node {
    let text = node(NodeKind::Text("a b\u{202e}c".into()), at(0..5));
    row(vec![text, name("x", at(5..6))], at(0..6))
}
