//! The presentation tree: its kinds of nodes, their origins and how a tree
//! is written in one line.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use std::{fs, thread};

use kosmo_math_model::presentation::{
    Elided, Ellipsis, Form, Identifier, MAX_LEVELS, Node, NodeKind, Notation, Operator,
    PresentationTree, Symbol, Table, TooDeep,
};
use kosmo_math_model::{
    BinaryOp, Completeness, EditBuffer, Fragment, Hole, HoleKind, Item, Items, NodeId, OpId,
    OpKind, OperationTree, Origin, Position, RelationOp, Start, TemplateKind, Writing, linear_text,
    parse,
};
use support::formulas::{
    Binds, FORMULAS, FORMULAS_WITH_FUNCTIONS, LEVELS, Typed, keys_of_formulas, typed,
    typed_formulas,
};

/// The node of `kind` without a source.
fn node(kind: NodeKind) -> Node {
    Node::new(kind, Origin::Frame).unwrap_or_else(|_| leaf(NodeKind::Text("too deep".into())))
}

/// A node without children, which never is too deep.
fn leaf(kind: NodeKind) -> Node {
    match Node::new(kind, Origin::Frame) {
        Ok(node) => node,
        Err(TooDeep) => unreachable!("a node without children has one level"),
    }
}

fn number(digits: &str) -> Node {
    node(NodeKind::Number(digits.into()))
}

fn name(text: &str) -> Node {
    node(NodeKind::Identifier(text.into()))
}

fn text(text: &str) -> Node {
    node(NodeKind::Text(text.into()))
}

fn infix(symbol: Symbol) -> Node {
    node(NodeKind::Operator(Operator::infix(symbol)))
}

fn prefix(symbol: Symbol) -> Node {
    node(NodeKind::Operator(Operator::prefix(symbol)))
}

fn row(nodes: Vec<Node>) -> Node {
    node(NodeKind::Row(nodes))
}

fn fraction(numerator: Node, denominator: Node) -> Node {
    node(NodeKind::Fraction {
        numerator,
        denominator,
    })
}

fn root(radicand: Node) -> Node {
    node(NodeKind::SquareRoot(radicand))
}

fn power(base: Node, exponent: Node) -> Node {
    node(NodeKind::Superscript { base, exponent })
}

fn pair(open: Symbol, inside: Vec<Node>, close: Symbol, origin: Origin) -> Node {
    let sign = |operator| Node::new(NodeKind::Operator(operator), origin);
    let (Ok(open), Ok(close)) = (
        sign(Operator::opening(open)),
        sign(Operator::closing(close)),
    ) else {
        unreachable!("a node without children has one level");
    };
    let mut nodes = vec![open];
    nodes.extend(inside);
    nodes.push(close);
    row(nodes)
}

/// Brackets that are only drawn.
fn added_brackets(inside: Vec<Node>) -> Node {
    pair(
        Symbol::LeftBracket,
        inside,
        Symbol::RightBracket,
        Origin::Frame,
    )
}

/// Brackets that were typed as the item 0 of a block.
fn typed_brackets(inside: Vec<Node>) -> Node {
    let item = Fragment::new(NodeId::new(0), 0..1).map_or(Origin::Frame, Origin::Fragment);
    pair(Symbol::LeftBracket, inside, Symbol::RightBracket, item)
}

fn bars(inside: Vec<Node>) -> Node {
    pair(Symbol::Bar, inside, Symbol::Bar, Origin::Frame)
}

fn table(columns: usize, cells: Vec<Node>) -> Node {
    match Table::new(columns, cells) {
        Some(table) => node(NodeKind::Table(table)),
        None => text("no table"),
    }
}

fn piecewise(cells: Vec<Node>) -> Node {
    let brace = node(NodeKind::Operator(Operator::opening(Symbol::LeftBrace)));
    row(vec![brace, table(2, cells)])
}

fn ellipsis(count: usize, what: Elided) -> Node {
    node(NodeKind::Ellipsis(Ellipsis::new(count, what)))
}

fn relation(left: Node, symbol: Symbol, right: Node) -> Node {
    row(vec![left, infix(symbol), right])
}

/// Whether `written` can be typed and is then a whole expression, condition
/// or binding.
fn reads_back(written: &str) -> bool {
    let mut line = EditBuffer::new();
    if line.insert_text(written).is_err() {
        return false;
    }
    let snapshot = line.snapshot();
    [Start::Input, Start::Condition, Start::Binding]
        .into_iter()
        .any(|start| parse(&snapshot.content(), start).completeness() == Completeness::Complete)
}

/// One tree for each kind of node, with the text it is written as.
fn one_of_each_kind() -> Vec<(Node, &'static str)> {
    vec![
        (number("1.50"), "1.50"),
        (name("pi"), "pi"),
        (infix(Symbol::LessOrEqual), "<="),
        (text("a\u{202e}b"), "a\u{202e}b"),
        (
            row(vec![
                name("a"),
                infix(Symbol::Plus),
                number("2"),
                infix(Symbol::Times),
                name("x"),
            ]),
            "a + 2*x",
        ),
        (fraction(number("1"), number("2")), "1/2"),
        (root(name("x")), "sqrt(x)"),
        (
            node(NodeKind::NthRoot {
                radicand: name("x"),
                degree: number("3"),
            }),
            "rootn(x, 3)",
        ),
        (power(name("x"), number("2")), "x^2"),
        (
            node(NodeKind::Subscript {
                base: name("x"),
                subscript: number("1"),
            }),
            "x_[1]",
        ),
        (
            node(NodeKind::SubSuperscript {
                base: name("x"),
                subscript: number("1"),
                exponent: number("2"),
            }),
            "x_[1]^2",
        ),
        (
            table(2, vec![name("a"), name("b"), name("c"), name("d")]),
            "[a, b; c, d]",
        ),
        (node(NodeKind::Hole(HoleKind::MissingOperand)), "□"),
        (ellipsis(37, Elided::Terms), "... (37 terms)"),
        (
            node(NodeKind::ConditionList(vec![
                relation(name("x"), Symbol::NotEqual, number("0")),
                relation(name("y"), Symbol::NotEqual, number("0")),
            ])),
            "and(x != 0, y != 0)",
        ),
        (node(NodeKind::Badge("stale".into())), "[stale]"),
        (node(NodeKind::ErrorMark(name("x"))), "x"),
    ]
}

#[test]
fn there_are_seventeen_kinds_and_each_is_written_in_a_line() {
    let trees = one_of_each_kind();
    let names: Vec<&str> = trees.iter().map(|(tree, _)| tree.kind().name()).collect();
    assert_eq!(names, NodeKind::NAMES);
    assert_eq!(NodeKind::NAMES.len(), 17);
    for (tree, written) in trees {
        let kind = tree.kind().name();
        assert_eq!(tree.linear_text(), written, "{kind}");
        // A sign or a text alone is no formula, and the others cannot be
        // typed.
        let only_shown = matches!(
            kind,
            "Operator"
                | "Text"
                | "Subscript"
                | "SubSuperscript"
                | "Table"
                | "Hole"
                | "Ellipsis"
                | "Badge"
        );
        assert_eq!(reads_back(written), !only_shown, "{kind}");
        assert_eq!(PresentationTree::new(tree).linear_text(), written);
    }
}

/// The kinds in the table of the page `docs/architecture.md`, in its order.
#[test]
fn the_architecture_page_lists_the_same_kinds() {
    // Read when the test runs: a file outside the workspace is not part of a
    // package.
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/architecture.md");
    let page = fs::read_to_string(page).unwrap();
    let section = page
        .split_once("\n### Presentation tree\n")
        .and_then(|(_, rest)| rest.split_once("\n### "))
        .map(|(section, _)| section)
        .unwrap();
    let listed: Vec<&str> = section
        .lines()
        .filter(|line| line.starts_with("| ") && line.contains('`'))
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .filter(|name| name.starts_with(|c: char| c.is_ascii_uppercase()))
        .collect();
    assert_eq!(listed, NodeKind::NAMES);
}

#[test]
fn a_node_keeps_its_one_origin() {
    let block = NodeId::new(7);
    let items = Fragment::new(block, 2..5).unwrap();
    for origin in [
        Origin::Template(NodeId::new(9)),
        Origin::Fragment(items),
        Origin::Frame,
    ] {
        // Without a wildcard: a fourth origin does not compile here.
        match origin {
            Origin::Template(id) => assert_eq!(id.get(), 9),
            Origin::Fragment(fragment) => assert_eq!(fragment.block(), block),
            Origin::Frame => {}
        }
        let tree = Node::new(NodeKind::Number("125".into()), origin).unwrap();
        assert_eq!(tree.origin(), origin);
        assert_eq!(tree.kind(), &NodeKind::Number("125".into()));
        assert_eq!(PresentationTree::new(tree.clone()).root(), &tree);
    }
    let (here, there) = (Origin::Template(block), Origin::Template(NodeId::new(8)));
    let kind = NodeKind::Number("1".into());
    assert_ne!(
        Node::new(kind.clone(), here).unwrap(),
        Node::new(kind, there).unwrap(),
        "trees that show different sources differ"
    );
}

#[test]
fn trees_are_equal_when_every_part_of_them_is() {
    let (all, again) = (one_of_each_kind(), one_of_each_kind());
    for (i, (one, _)) in all.iter().enumerate() {
        for (j, (two, _)) in again.iter().enumerate() {
            assert_eq!(one == two, i == j, "{one:?}, {two:?}");
        }
    }
    // The same children under another kind, or in other rows.
    let children = || (name("x"), number("2"));
    let (base, exponent) = children();
    let (numerator, denominator) = children();
    assert_ne!(power(base, exponent), fraction(numerator, denominator));
    let cells = || vec![name("a"), name("b"), name("c"), name("d")];
    assert_ne!(table(2, cells()), table(4, cells()));
    // One leaf far inside.
    let deep = |digits: &str| root(root(fraction(number("1"), number(digits))));
    assert_eq!(deep("2"), deep("2"));
    assert_ne!(deep("2"), deep("3"));
    // One child that both share says nothing about the other.
    let shared = deep("2");
    let over = |numerator| fraction(number(numerator), shared.clone());
    assert_eq!(over("1"), over("1"));
    assert_ne!(over("1"), over("2"));
}

#[test]
fn children_come_in_reading_order_and_are_counted() {
    let kinds = |tree: &Node| -> Vec<String> { tree.children().map(Node::linear_text).collect() };
    let tree = node(NodeKind::NthRoot {
        radicand: fraction(name("x"), number("2")),
        degree: number("3"),
    });
    assert_eq!(kinds(&tree), ["3", "x/2"]);
    assert_eq!((tree.count(), tree.levels()), (5, 3));

    let both = node(NodeKind::SubSuperscript {
        base: name("x"),
        subscript: number("1"),
        exponent: number("2"),
    });
    assert_eq!(kinds(&both), ["x", "1", "2"]);

    let cells = ["a", "b", "c", "d", "e", "f"].map(name).to_vec();
    let grid = Table::new(2, cells.clone()).unwrap();
    assert_eq!((grid.rows(), grid.columns()), (3, 2));
    assert_eq!(grid.cell(2, 0).map(Node::linear_text).as_deref(), Some("e"));
    assert_eq!(grid.cell(0, 2), None, "not the first cell of the next row");
    assert_eq!(grid.cell(3, 0), None);
    assert_eq!(grid.cell(usize::MAX, 1), None);
    assert_eq!(
        kinds(&node(NodeKind::Table(grid))),
        ["a", "b", "c", "d", "e", "f"]
    );
    assert_eq!(Table::new(4, cells.clone()), None, "the last row is short");
    assert_eq!(Table::new(0, cells), None);
    assert_eq!(Table::new(2, Vec::new()), None);

    assert_eq!(leaf(NodeKind::Row(Vec::new())).count(), 1);
}

#[test]
fn brackets_are_added_where_the_line_would_read_differently() {
    let times = || infix(Symbol::Times);
    let minus = || prefix(Symbol::Minus);
    let half = || fraction(number("1"), number("2"));
    let square = || power(name("x"), number("2"));
    let sum = || row(vec![name("x"), infix(Symbol::Plus), number("1")]);
    let call = || row(vec![name("sin"), typed_brackets(vec![name("x")])]);
    let cases = [
        (
            row(vec![
                number("2"),
                times(),
                fraction(number("1"), number("3")),
            ]),
            "2*(1/3)",
        ),
        (
            fraction(row(vec![name("a"), times(), name("b")]), name("c")),
            "(a*b)/c",
        ),
        (power(half(), name("x")), "(1/2)^x"),
        (power(added_brackets(vec![half()]), name("x")), "(1/2)^x"),
        (fraction(number("1"), half()), "1/(1/2)"),
        (power(name("x"), square()), "x^(x^2)"),
        (power(square(), number("3")), "(x^2)^3"),
        (
            power(added_brackets(vec![square()]), number("3")),
            "(x^2)^3",
        ),
        (fraction(number("1"), root(name("x"))), "1/sqrt(x)"),
        (fraction(square(), number("3")), "x^2/3"),
        (
            fraction(sum(), row(vec![minus(), name("x")])),
            "(x + 1)/(-x)",
        ),
        (power(name("x"), row(vec![minus(), number("1")])), "x^(-1)"),
        (row(vec![minus(), fraction(name("x"), name("y"))]), "-(x/y)"),
        (row(vec![minus(), square()]), "-x^2"),
        (row(vec![half(), times(), name("x")]), "1/2*x"),
        (row(vec![name("a"), infix(Symbol::Plus), half()]), "a + 1/2"),
        (
            row(vec![name("a"), infix(Symbol::Minus), half()]),
            "a - 1/2",
        ),
        (
            row(vec![name("a"), infix(Symbol::Slash), half()]),
            "a/(1/2)",
        ),
        (
            row(vec![half(), infix(Symbol::Caret), name("x")]),
            "(1/2)^x",
        ),
        (
            row(vec![square(), infix(Symbol::Caret), number("3")]),
            "(x^2)^3",
        ),
        (
            row(vec![
                power(half(), name("x")),
                infix(Symbol::Caret),
                number("3"),
            ]),
            "((1/2)^x)^3",
        ),
        (
            row(vec![name("x"), infix(Symbol::Caret), square()]),
            "x^x^2",
        ),
        (
            row(vec![name("x"), infix(Symbol::Equal), half()]),
            "x == 1/2",
        ),
        (
            row(vec![name("x"), infix(Symbol::Binding), half()]),
            "x = 1/2",
        ),
        (power(call(), number("2")), "sin(x)^2"),
        (
            power(
                node(NodeKind::SubSuperscript {
                    base: name("x"),
                    subscript: number("1"),
                    exponent: number("2"),
                }),
                number("3"),
            ),
            "(x_[1]^2)^3",
        ),
        // Brackets without a partner are no pair.
        (
            power(
                row(vec![
                    prefix(Symbol::LeftBracket),
                    name("x"),
                    node(NodeKind::Operator(Operator::postfix(Symbol::RightBracket))),
                ]),
                number("2"),
            ),
            "((x))^2",
        ),
        (
            row(vec![
                name("f"),
                typed_brackets(vec![name("x"), infix(Symbol::Comma), name("y")]),
            ]),
            "f(x, y)",
        ),
        (fraction(call(), bars(vec![name("x")])), "sin(x)/abs(x)"),
        // A function and its brackets are one operand, a product is not.
        (
            power(
                row(vec![name("f"), added_brackets(vec![name("x")])]),
                number("2"),
            ),
            "f(x)^2",
        ),
        (
            power(
                row(vec![
                    name("f"),
                    infix(Symbol::Application),
                    typed_brackets(vec![name("x")]),
                ]),
                number("2"),
            ),
            "f(x)^2",
        ),
        (
            power(
                row(vec![name("a"), times(), typed_brackets(vec![name("b")])]),
                number("2"),
            ),
            "(a*(b))^2",
        ),
        (power(typed_brackets(vec![sum()]), number("2")), "(x + 1)^2"),
        (power(row(vec![name("x")]), number("2")), "x^2"),
        (root(sum()), "sqrt(x + 1)"),
        (power(name("x"), row(vec![half()])), "x^(1/2)"),
        (
            row(vec![number("2"), times(), row(vec![half()])]),
            "2*(1/2)",
        ),
        (
            row(vec![
                number("2"),
                times(),
                row(vec![half(), times(), name("x")]),
            ]),
            "2*(1/2)*x",
        ),
        (
            row(vec![
                text(" "),
                half(),
                text("  "),
                infix(Symbol::Caret),
                name("x"),
            ]),
            "(1/2)^x",
        ),
        (
            row(vec![
                name("x"),
                text(" "),
                infix(Symbol::Plus),
                text(" "),
                number("1"),
            ]),
            "x + 1",
        ),
        (
            row(vec![infix(Symbol::AlmostEqual), number("3.14")]),
            "~ 3.14",
        ),
    ];
    for (tree, written) in cases {
        assert_eq!(tree.linear_text(), written);
        let typed = !written.contains(['[', '~']);
        assert_eq!(reads_back(written), typed, "{written}");
        let marked = node(NodeKind::ErrorMark(tree));
        assert_eq!(marked.linear_text(), written, "a mark changes nothing");
    }
    // A mark inside does not hide what it marks either.
    let marked = |tree: Node| node(NodeKind::ErrorMark(tree));
    let product = row(vec![number("2"), marked(times()), marked(half())]);
    assert_eq!(product.linear_text(), "2*(1/2)");
    let part = marked(row(vec![half(), times(), name("x")]));
    let product = row(vec![number("2"), times(), part]);
    assert_eq!(product.linear_text(), "2*(1/2)*x");
    assert_eq!(power(marked(half()), name("x")).linear_text(), "(1/2)^x");
}

#[test]
fn conditions_are_written_as_calls_without_the_added_brackets() {
    let zero = |variable| relation(name(variable), Symbol::Equal, number("0"));
    let either = row(vec![zero("a"), infix(Symbol::Or), zero("b")]);
    let both = row(vec![
        added_brackets(vec![either.clone()]),
        infix(Symbol::And),
        zero("c"),
    ]);
    assert_eq!(both.linear_text(), "and(or(a == 0, b == 0), c == 0)");
    let not = row(vec![prefix(Symbol::Not), added_brackets(vec![zero("a")])]);
    assert_eq!(not.linear_text(), "not(a == 0)");
    let three = row(vec![
        zero("a"),
        infix(Symbol::And),
        zero("b"),
        infix(Symbol::And),
        zero("c"),
    ]);
    assert_eq!(three.linear_text(), "and(a == 0, b == 0, c == 0)");
    // Without brackets, `or` binds the loosest.
    let mixed = row(vec![
        zero("a"),
        infix(Symbol::Or),
        zero("b"),
        infix(Symbol::And),
        zero("c"),
    ]);
    assert_eq!(mixed.linear_text(), "or(a == 0, and(b == 0, c == 0))");
    for tree in [both, not, three, mixed] {
        assert!(reads_back(&tree.linear_text()));
    }
    // Brackets that were typed stay.
    let typed = row(vec![
        typed_brackets(vec![zero("a")]),
        infix(Symbol::And),
        zero("b"),
    ]);
    assert_eq!(typed.linear_text(), "and((a == 0), b == 0)");

    // A pair of brackets around a connective is one part of the line, by
    // itself as in a row. Only the brackets that were added go.
    let added = added_brackets(vec![either.clone()]);
    assert_eq!(added.linear_text(), "or(a == 0, b == 0)");
    assert!(reads_back(&added.linear_text()));
    let typed = typed_brackets(vec![either.clone()]);
    assert_eq!(typed.linear_text(), "(or(a == 0, b == 0))");
    let marked = node(NodeKind::ErrorMark(typed.clone()));
    let row_of = |left| row(vec![left, infix(Symbol::And), zero("c")]).linear_text();
    assert_eq!(row_of(typed), "and((or(a == 0, b == 0)), c == 0)");
    assert_eq!(row_of(marked), "and((or(a == 0, b == 0)), c == 0)");
    // Brackets that were added stay where something stands beside them.
    let alone = added_brackets(vec![row(vec![name("x"), infix(Symbol::Plus), number("1")])]);
    assert_eq!(alone.linear_text(), "x + 1");
    let beside = row(vec![number("2"), infix(Symbol::Times), alone]);
    assert_eq!(beside.linear_text(), "2*(x + 1)");
    // A mark on a typed bracket does not make it an added one.
    let open = Fragment::new(NodeId::new(0), 0..1).map_or(Origin::Frame, Origin::Fragment);
    let open = Node::new(
        NodeKind::Operator(Operator::opening(Symbol::LeftBracket)),
        open,
    )
    .unwrap();
    let close = node(NodeKind::Operator(Operator::closing(Symbol::RightBracket)));
    let marked = row(vec![node(NodeKind::ErrorMark(open)), zero("a"), close]);
    assert_eq!(row_of(marked), "and((a == 0), c == 0)");

    // Commas bind looser than connectives and ¬, and a pair holds together
    // what it encloses.
    let not = || row(vec![prefix(Symbol::Not), added_brackets(vec![zero("a")])]);
    let call = |inside| row(vec![name("f"), typed_brackets(inside)]).linear_text();
    let comma = || infix(Symbol::Comma);
    assert_eq!(call(vec![either.clone()]), "f(or(a == 0, b == 0))");
    assert_eq!(
        call(vec![either.clone(), comma(), name("x")]),
        "f(or(a == 0, b == 0), x)"
    );
    assert_eq!(
        call(vec![name("x"), comma(), not(), comma(), either.clone()]),
        "f(x, not(a == 0), or(a == 0, b == 0))"
    );
    assert_eq!(
        bars(vec![either.clone()]).linear_text(),
        "abs(or(a == 0, b == 0))"
    );
    assert_eq!(call(vec![name("x"), comma()]), "f(x,)");
    assert_eq!(call(vec![comma(), comma(), name("x")]), "f(, , x)");

    // As a base each is one operand, whatever it starts with, and a name
    // before bars is no call.
    let square = |base| power(base, number("2")).linear_text();
    let zero_first = relation(number("0"), Symbol::Equal, name("a"));
    let also = row(vec![zero_first, infix(Symbol::Or), zero("b")]);
    assert_eq!(square(also), "or(0 == a, b == 0)^2");
    assert_eq!(square(either.clone()), "or(a == 0, b == 0)^2");
    assert_eq!(square(not()), "not(a == 0)^2");
    assert_eq!(
        square(row(vec![name("f"), bars(vec![name("x")])])),
        "(fabs(x))^2"
    );
    assert_eq!(
        square(row(vec![number("2"), typed_brackets(vec![name("x")])])),
        "(2(x))^2"
    );
    // What a comma parts is no operand.
    assert_eq!(
        square(row(vec![either.clone(), comma(), name("x")])),
        "(or(a == 0, b == 0), x)^2"
    );

    let list = |nodes| node(NodeKind::ConditionList(nodes)).linear_text();
    assert_eq!(
        list(vec![added, zero("c")]),
        "and(or(a == 0, b == 0), c == 0)"
    );
    assert_eq!(list(vec![zero("a")]), "a == 0");
    assert_eq!(
        list(vec![either, zero("c")]),
        "and(or(a == 0, b == 0), c == 0)"
    );
    assert_eq!(
        list(vec![text("x: positive"), text("y: real")]),
        "x: positive, y: real"
    );
}

/// A formula as a presentation shows it, with what it means: its operations
/// written in front of their operands, without brackets that only group.
#[derive(Clone)]
struct Shown {
    tree: Node,
    means: String,
    binds: Binds,
}

fn shown(tree: Node, means: String) -> Shown {
    let binds = Binds::One;
    Shown { tree, means, binds }
}

impl Shown {
    /// The formula in a row beside something that binds as `least` does.
    fn beside(&self, least: Binds) -> Node {
        if self.binds < least {
            typed_brackets(vec![self.tree.clone()])
        } else {
            self.tree.clone()
        }
    }

    /// The formulas made of this one alone.
    fn alone(&self) -> Vec<Shown> {
        let (tree, means) = (|| self.tree.clone(), &self.means);
        vec![
            shown(root(tree()), format!("(sqrt {means})")),
            shown(bars(vec![tree()]), format!("(abs {means})")),
            shown(typed_brackets(vec![tree()]), means.clone()),
            shown(added_brackets(vec![tree()]), means.clone()),
            shown(
                row(vec![name("f"), typed_brackets(vec![tree()])]),
                format!("(f {means})"),
            ),
            Shown {
                tree: row(vec![prefix(Symbol::Minus), self.beside(Binds::Negation)]),
                means: format!("(neg {means})"),
                binds: Binds::Negation,
            },
            Shown {
                tree: node(NodeKind::ErrorMark(tree())),
                ..self.clone()
            },
        ]
    }

    /// The formulas made of this one and `other`.
    fn with(&self, other: &Shown) -> Vec<Shown> {
        let means = |sign: &str| format!("({sign} {} {})", self.means, other.means);
        let joined = |symbol, sign, binds, right| Shown {
            tree: row(vec![self.beside(binds), infix(symbol), other.beside(right)]),
            means: means(sign),
            binds,
        };
        let caret = Shown {
            tree: row(vec![
                self.beside(Binds::One),
                infix(Symbol::Caret),
                other.beside(Binds::Negation),
            ]),
            means: means("^"),
            binds: Binds::Power,
        };
        let (one, two) = (|| self.tree.clone(), || other.tree.clone());
        let third_root = node(NodeKind::NthRoot {
            radicand: one(),
            degree: two(),
        });
        let arguments = typed_brackets(vec![one(), infix(Symbol::Comma), two()]);
        vec![
            joined(Symbol::Plus, "+", Binds::Sum, Binds::Product),
            joined(Symbol::Minus, "-", Binds::Sum, Binds::Product),
            joined(Symbol::Times, "*", Binds::Product, Binds::Negation),
            joined(Symbol::Slash, "/", Binds::Product, Binds::Negation),
            caret,
            shown(fraction(one(), two()), means("/")),
            shown(power(one(), two()), means("^")),
            shown(third_root, means("rootn")),
            shown(row(vec![name("f"), arguments]), means("f")),
        ]
    }

    /// The comparisons of this value with `other`.
    fn compared(&self, other: &Shown) -> Vec<Shown> {
        let signs = [(Symbol::LessOrEqual, "<="), (Symbol::Equal, "==")];
        let compare = |(symbol, sign)| {
            let tree = relation(self.tree.clone(), symbol, other.tree.clone());
            shown(tree, format!("({sign} {} {})", self.means, other.means))
        };
        signs.map(compare).to_vec()
    }
}

/// What a line means that is read from `node` on, as [`Shown`] writes it.
fn meaning(tree: &OperationTree, node: OpId) -> String {
    let head = match tree.kind(node) {
        OpKind::Group => return meaning(tree, tree.children(node)[0]),
        OpKind::Name => return tree.name(node).unwrap_or("?").to_owned(),
        // Each set of formulas has one number, 1 or 2.
        OpKind::Number => return "2".to_owned(),
        OpKind::Call => tree.name(node).unwrap_or("?"),
        OpKind::Negate => "neg",
        OpKind::Binary(BinaryOp::Add) => "+",
        OpKind::Binary(BinaryOp::Subtract) => "-",
        OpKind::Binary(BinaryOp::Multiply) => "*",
        OpKind::Binary(BinaryOp::Divide) => "/",
        OpKind::Binary(BinaryOp::Power) => "^",
        OpKind::Relation(RelationOp::LessOrEqual) => "<=",
        OpKind::Relation(RelationOp::Equal) => "==",
        _ => "?",
    };
    let children = tree.children(node).iter();
    children.fold(format!("({head}"), |text, &child| {
        text + " " + &meaning(tree, child)
    }) + ")"
}

/// The items of the block 0 that `node` shows, if it names some.
fn items_shown(node: &Node) -> (usize, usize) {
    let Origin::Fragment(items) = node.origin() else {
        unreachable!("{node:?} names no items");
    };
    assert_eq!(items.block(), NodeId::new(0));
    (items.start(), items.end())
}

/// The nodes inside `node` that name items, in the order of the line: a node
/// without a source, such as the table of a piecewise value, is looked through.
fn named_inside(node: &Node) -> Vec<&Node> {
    let mut named = Vec::new();
    for child in node.children() {
        match child.origin() {
            Origin::Frame => named.extend(named_inside(child)),
            _ => named.push(child),
        }
    }
    named.sort_by_key(|child| items_shown(child));
    named
}

/// The sign in the row `nodes` that says which call the row shows, if it shows
/// one that is not written with its name.
fn sign_of_a_call(nodes: &[Node]) -> Option<Symbol> {
    nodes.iter().find_map(|node| match node.kind() {
        NodeKind::Operator(sign) => Some(sign.symbol()).filter(|symbol| {
            matches!(
                symbol,
                Symbol::Bar | Symbol::LeftBrace | Symbol::And | Symbol::Or
            )
        }),
        _ => None,
    })
}

/// Writes what `node` shows into the places of `line` that its origin names,
/// from the tree alone: a sign, a name or a number writes itself, and the
/// places that no node inside names are the `/` of a fraction, the `^` of a
/// superscript, and the name, the brackets and the commas of a call that is
/// drawn as a shape. A numerator, a denominator or an exponent, which
/// `is_grouped`, also writes the brackets around it that are not drawn. On the
/// way it checks that the origins of the nodes inside lie inside that of the
/// node, one after the other, and that no other node has the same.
fn write_back(node: &Node, is_grouped: bool, line: &mut Vec<Option<char>>) {
    let (start, end) = items_shown(node);
    // The sign of a connective is at the comma, and that of `not` is the name.
    let written = match node.kind() {
        NodeKind::Number(digits) => digits.as_str(),
        NodeKind::Identifier(name) => name.written(),
        NodeKind::Operator(sign) => match sign.symbol() {
            Symbol::And | Symbol::Or => ",",
            Symbol::Not => "not",
            symbol => symbol.written(),
        },
        NodeKind::Fraction { .. } => "/",
        NodeKind::Superscript { .. } => "^",
        NodeKind::SquareRoot(_) => "sqrt()",
        NodeKind::NthRoot { .. } => "rootn(,)",
        NodeKind::Row(nodes) => match sign_of_a_call(nodes) {
            Some(Symbol::Bar) => "abs()",
            Some(Symbol::LeftBrace) => "piecewise(,,)",
            Some(Symbol::And) => "and()",
            Some(Symbol::Or) => "or()",
            _ => "()",
        },
        other => unreachable!("no {} in these formulas", other.name()),
    };
    let mut left_over: Vec<usize> = Vec::new();
    let mut next = start;
    for child in named_inside(node) {
        let (from, to) = items_shown(child);
        assert!(next <= from && from < to && to <= end, "{node:?}");
        assert_ne!((from, to), (start, end), "{node:?}");
        left_over.extend(next..from);
        next = to;
        let is_grouped = match node.kind() {
            NodeKind::Fraction { .. } => true,
            NodeKind::Superscript { exponent, .. } => child.origin() == exponent.origin(),
            _ => false,
        };
        write_back(child, is_grouped, line);
    }
    left_over.extend(next..end);
    // A row that has brackets has them as nodes.
    if written == "()" && left_over.is_empty() {
        return;
    }
    assert_eq!(left_over.len(), written.chars().count(), "{node:?}");
    if written == "()" {
        let first = node.children().next().map(Node::kind);
        let is_not =
            matches!(first, Some(NodeKind::Operator(sign)) if sign.symbol() == Symbol::Not);
        assert!(is_grouped || is_not, "{node:?}");
        // Those of `not` come after the name, which ¬ has.
        let left = if is_not { start + 3 } else { start };
        assert_eq!(left_over, [left, end - 1], "{node:?}");
    }
    for (place, c) in left_over.into_iter().zip(written.chars()) {
        assert_eq!(line[place].replace(c), None, "{node:?}");
    }
}

/// The tree of `line`, which is made alike twice, whose origins cover the line
/// without a gap, an overlap or a repetition, and from which alone the line is
/// written as it was read.
fn written_back(line: &str, start: Start) -> PresentationTree {
    let Ok(buffer) = support::line(line) else {
        unreachable!("{line} can be typed");
    };
    let snapshot = buffer.snapshot();
    let content = snapshot.content();
    let tree = PresentationTree::of_line(&content, start);
    assert_eq!(tree, PresentationTree::of_line(&content, start));
    assert_eq!(items_shown(tree.root()), (0, line.len()), "{line}");
    let mut written = vec![None; line.len()];
    write_back(tree.root(), false, &mut written);
    let written: Option<String> = written.into_iter().collect();
    assert_eq!(written.as_deref(), Some(line));
    tree
}

#[test]
fn calls_and_conditions_are_written_back_from_their_origins() {
    for (start, line) in [
        (Start::Input, "f(x,y)"),
        (Start::Input, "sqrt(x+1)"),
        (Start::Input, "rootn(x,3)"),
        (Start::Input, "2*abs(x-1)"),
        (Start::Input, "piecewise(x>0,x,-x)"),
        (Start::Condition, "and(x>0,y>0)"),
        (Start::Condition, "and(or(x>0,y>0),not(x==y))"),
    ] {
        written_back(line, start);
    }
}

/// Whether `node`, or a node inside it, is a mark that the line does not have.
fn has_an_added_mark(node: &Node) -> bool {
    node.origin() == Origin::Frame || node.children().any(has_an_added_mark)
}

/// Every formula of at most three levels is written back, and the text of its
/// tree means what the line means.
#[test]
fn every_formula_of_three_levels_is_written_back_from_its_origins() {
    let formulas = typed_formulas(LEVELS);
    assert_eq!(formulas.len(), FORMULAS);
    for Typed { line, means, .. } in &formulas {
        let mut buffer = EditBuffer::new();
        buffer.insert_text(line).unwrap();
        let snapshot = buffer.snapshot();
        let content = snapshot.content();
        let read = parse(&content, Start::Input);
        assert_eq!(&meaning(&read, read.root()), means, "{line}");

        let tree = written_back(line, Start::Input);
        // These lines have all the brackets that they need.
        assert!(!has_an_added_mark(tree.root()), "{line}");
        let mut again = EditBuffer::new();
        again.insert_text(&tree.linear_text()).unwrap();
        let again = parse(&again.snapshot().content(), Start::Input);
        assert_eq!(again.completeness(), Completeness::Complete, "{line}");
        assert_eq!(&meaning(&again, again.root()), means, "{line}");
    }
}

/// Every formula of two operations, one inside the other or beside it, reads
/// back from its line as what its picture means, and so do those of three
/// whose other operands are single. The conditions are made of comparisons of
/// such values, ∧, ∨ and ¬, and stand in piecewise values and in calls too.
#[test]
fn every_small_formula_reads_back_as_what_it_shows() {
    let two = shown(number("2"), "2".to_owned());
    let x = shown(name("x"), "x".to_owned());
    let half = shown(fraction(two.tree.clone(), x.tree.clone()), "(/ 2 x)".into());
    let square = shown(power(x.tree.clone(), two.tree.clone()), "(^ x 2)".into());
    let combine = |left: &[Shown], right: &[Shown]| -> Vec<Shown> {
        let pairs = left.iter().flat_map(|a| right.iter().map(move |b| (a, b)));
        pairs.flat_map(|(a, b)| a.with(b)).collect()
    };
    let single = [two, x, half, square];
    let mut small: Vec<Shown> = single.iter().flat_map(Shown::alone).collect();
    small.extend(combine(&single, &single));
    let mut values = [combine(&small, &single), combine(&single, &small)].concat();
    values.extend(small.iter().flat_map(Shown::alone));
    values.extend(small.clone());

    // Conditions, and what they stand in.
    let compared = |left: &[Shown], right: &[Shown]| -> Vec<Shown> {
        let pairs = left.iter().flat_map(|a| right.iter().map(move |b| (a, b)));
        pairs.flat_map(|(a, b)| a.compared(b)).collect()
    };
    let joined = |left: &Shown, right: &Shown, bracketed: bool| -> Vec<Shown> {
        let operand = |shown: &Shown| match bracketed {
            true => added_brackets(vec![shown.tree.clone()]),
            false => shown.tree.clone(),
        };
        let join = |(symbol, head)| {
            let tree = row(vec![operand(left), infix(symbol), right.tree.clone()]);
            shown(tree, format!("({head} {} {})", left.means, right.means))
        };
        [(Symbol::And, "and"), (Symbol::Or, "or")]
            .map(join)
            .to_vec()
    };
    let negated = |inside: &Shown| {
        let brackets = added_brackets(vec![inside.tree.clone()]);
        let tree = row(vec![prefix(Symbol::Not), brackets]);
        shown(tree, format!("(not {})", inside.means))
    };
    let plain = compared(&single, &single);
    let mut conditions = plain.clone();
    for (left, right) in plain.iter().zip(plain.iter().rev()) {
        conditions.extend(joined(left, right, false));
    }
    conditions.extend(plain.iter().map(negated));
    let nested: Vec<Shown> = conditions
        .iter()
        .flat_map(|inside| [vec![negated(inside)], joined(inside, &plain[0], true)].concat())
        .collect();
    conditions.extend(nested);
    let mut holders = Vec::new();
    for condition in &conditions {
        for value in &single {
            let cells = [&condition.tree, &single[1].tree].map(Node::clone);
            let [condition_cell, last] = cells;
            let table = vec![value.tree.clone(), condition_cell, last, text("otherwise")];
            let means = format!("(piecewise {} {} x)", condition.means, value.means);
            holders.push(shown(piecewise(table), means));
        }
        // No function takes these, but a line can hold them.
        let first = vec![condition.tree.clone(), infix(Symbol::Comma), name("x")];
        let last = vec![name("x"), infix(Symbol::Comma), condition.tree.clone()];
        for (inside, means) in [
            (first, format!("(f {} x)", condition.means)),
            (last, format!("(f x {})", condition.means)),
            (
                vec![condition.tree.clone()],
                format!("(f {})", condition.means),
            ),
        ] {
            holders.push(shown(row(vec![name("f"), typed_brackets(inside)]), means));
        }
    }
    // Beside something, what a condition stands in counts, not which one it is:
    // these are holders of each kind.
    let some: Vec<Shown> = holders.iter().step_by(16).cloned().collect();
    values.extend(combine(&some, &single[1..2]));
    values.extend(combine(&single[1..2], &some));
    values.extend(holders);
    conditions.extend(compared(&small, &single));
    conditions.extend(compared(&single, &small));

    assert_eq!((values.len(), conditions.len()), (21_376, 3_264));
    let mut different = Vec::new();
    for (formulas, start) in [(values, Start::Input), (conditions, Start::Condition)] {
        for formula in formulas {
            let written = formula.tree.linear_text();
            let mut line = EditBuffer::new();
            // A line that cannot be typed stays empty.
            let _ = line.insert_text(&written);
            let snapshot = line.snapshot();
            let tree = parse(&snapshot.content(), start);
            let read = meaning(&tree, tree.root());
            if read != formula.means {
                different.push((written, formula.means, read));
            }
        }
    }
    different.sort_by_key(|(written, ..)| written.len());
    let count = different.len();
    different.truncate(5);
    assert!(count == 0, "{count} differ, such as {different:#?}");
}

#[test]
fn a_piecewise_table_is_written_as_its_call() {
    let positive = |variable| relation(name(variable), Symbol::Greater, number("0"));
    let two = vec![
        name("x"),
        positive("x"),
        row(vec![prefix(Symbol::Minus), name("x")]),
        text("otherwise"),
    ];
    assert_eq!(piecewise(two).linear_text(), "piecewise(x > 0, x, -x)");
    let three = vec![
        name("a"),
        positive("x"),
        name("b"),
        positive("y"),
        name("c"),
        text("otherwise"),
    ];
    let three = piecewise(three);
    assert_eq!(
        three.linear_text(),
        "piecewise(x > 0, a, piecewise(y > 0, b, c))"
    );
    assert_eq!(
        power(three, number("2")).linear_text(),
        "piecewise(x > 0, a, piecewise(y > 0, b, c))^2"
    );
    assert!(reads_back("piecewise(x > 0, a, piecewise(y > 0, b, c))^2"));
    // Any other table after a brace is written as a table: nothing is
    // dropped.
    let braced = |columns, cells| {
        let brace = node(NodeKind::Operator(Operator::opening(Symbol::LeftBrace)));
        row(vec![brace, table(columns, cells)]).linear_text()
    };
    let without_the_word = vec![name("a"), positive("x"), name("b"), positive("y")];
    assert_eq!(braced(2, without_the_word), "{[a, x > 0; b, y > 0]");
    let another_text = vec![name("a"), positive("x"), name("b"), text("y is real")];
    assert_eq!(braced(2, another_text), "{[a, x > 0; b, y is real]");
    let one_row = vec![name("a"), text("otherwise")];
    assert_eq!(braced(2, one_row), "{[a, otherwise]");
    let mut three = ["a", "b", "c", "d", "e"].map(name).to_vec();
    three.push(text("otherwise"));
    assert_eq!(braced(3, three), "{[a, b, c; d, e, otherwise]");
}

#[test]
fn what_cannot_be_typed_is_not_written_as_a_formula() {
    let long = row(vec![
        number("123"),
        ellipsis(30, Elided::Digits),
        number("456"),
    ]);
    assert_eq!(long.linear_text(), "123... (30 digits)456");
    assert_eq!(ellipsis(1, Elided::Factors).linear_text(), "... (1 factor)");
    assert_eq!(ellipsis(2, Elided::Levels).linear_text(), "... (2 levels)");
    let hole = |kind| node(NodeKind::Hole(kind));
    let open = row(vec![
        number("2"),
        hole(HoleKind::MissingOperator),
        fraction(number("1"), hole(HoleKind::MissingOperand)),
    ]);
    assert_eq!(open.linear_text(), "2□(1/□)");
    for written in ["123... (30 digits)456", "... (1 factor)", "2□(1/□)"] {
        assert!(!reads_back(written), "{written}");
    }
}

#[test]
fn a_sign_is_drawn_and_written_each_in_its_own_way() {
    // The sign, drawn in mathematical notation, drawn as it is typed, and
    // written in a line.
    let signs = [
        (Symbol::Plus, "+", "+", "+"),
        (Symbol::Minus, "−", "−", "-"),
        (Symbol::Times, "⋅", "⋅", "*"),
        (Symbol::Cross, "×", "×", "*"),
        (Symbol::Slash, "/", "/", "/"),
        (Symbol::Caret, "^", "^", "^"),
        (Symbol::Equal, "=", "==", "=="),
        (Symbol::NotEqual, "≠", "!=", "!="),
        (Symbol::Less, "<", "<", "<"),
        (Symbol::LessOrEqual, "≤", "<=", "<="),
        (Symbol::Greater, ">", ">", ">"),
        (Symbol::GreaterOrEqual, "≥", ">=", ">="),
        (Symbol::Binding, "=", "=", "="),
        (Symbol::And, "∧", "∧", "∧"),
        (Symbol::Or, "∨", "∨", "∨"),
        (Symbol::Not, "¬", "¬", "¬"),
        (Symbol::Comma, ",", ",", ","),
        (Symbol::LeftBracket, "(", "(", "("),
        (Symbol::RightBracket, ")", ")", ")"),
        (Symbol::LeftBrace, "{", "{", "{"),
        (Symbol::Bar, "|", "|", "|"),
        (Symbol::PlusMinus, "±", "±", "+/-"),
        (Symbol::AlmostEqual, "≈", "≈", "~"),
        (Symbol::Application, "", "", ""),
        (Symbol::InvisibleTimes, "", "", "*"),
    ];
    assert_eq!(signs.map(|(symbol, ..)| symbol), Symbol::ALL);
    for (symbol, drawn, typed, written) in signs {
        let operator = Operator::infix(symbol);
        assert_eq!(operator.drawn(), drawn, "{symbol:?}");
        assert_eq!(operator.typed().drawn(), typed, "{symbol:?}");
        assert_eq!(symbol.written(), written, "{symbol:?}");
        assert_eq!(operator.symbol(), symbol);
        // What looks the same is the same.
        assert_eq!(operator == operator.typed(), drawn == typed, "{symbol:?}");
    }
    let bracket = |operator: Operator| (operator.form(), operator.is_stretchy());
    let (left, right) = (Symbol::LeftBracket, Symbol::RightBracket);
    assert_eq!(bracket(Operator::opening(left)), (Form::Prefix, true));
    assert_eq!(bracket(Operator::closing(right)), (Form::Postfix, true));
    assert_eq!(bracket(Operator::prefix(left)), (Form::Prefix, false));
    assert_eq!(bracket(Operator::postfix(right)), (Form::Postfix, false));
    let open = node(NodeKind::Operator(Operator::postfix(right)));
    assert_eq!(row(vec![number("1"), open]).linear_text(), "1)");

    let pi = |notation| Identifier::new("pi", notation);
    assert_eq!(pi(Notation::Mathematical).drawn(), "π");
    assert_eq!(pi(Notation::Typed).drawn(), "pi");
    assert_eq!(pi(Notation::Mathematical).written(), "pi");
    assert_ne!(pi(Notation::Mathematical), pi(Notation::Typed));
    assert_eq!(Identifier::from("pin").drawn(), "pin");
    assert_eq!(Identifier::from("x"), Identifier::new("x", Notation::Typed));
}

/// `inside` in the denominator of a fraction: one level.
fn under_one(inside: Node) -> Result<Node, TooDeep> {
    let kind = NodeKind::Fraction {
        numerator: number("1"),
        denominator: inside,
    };
    Node::new(kind, Origin::Frame)
}

/// The square of a piecewise value with `inside` as its first value, as the
/// editing structure shows it: five levels.
fn squared_piecewise(inside: Node) -> Result<Node, TooDeep> {
    let new = |kind| Node::new(kind, Origin::Frame);
    let sign = |operator| new(NodeKind::Operator(operator));
    let cells = vec![
        inside,
        relation(name("x"), Symbol::Greater, number("0")),
        number("0"),
        text("otherwise"),
    ];
    let table = Table::new(2, cells).ok_or(TooDeep)?;
    let brace = sign(Operator::opening(Symbol::LeftBrace))?;
    let value = new(NodeKind::Row(vec![brace, new(NodeKind::Table(table))?]))?;
    let brackets = new(NodeKind::Row(vec![
        sign(Operator::opening(Symbol::LeftBracket))?,
        value,
        sign(Operator::closing(Symbol::RightBracket))?,
    ]))?;
    let square = new(NodeKind::Superscript {
        base: brackets,
        exponent: number("2"),
    })?;
    new(NodeKind::Row(vec![square]))
}

/// The number 1 in `times` formulas, each in the next.
fn nested(times: usize, wrap: fn(Node) -> Result<Node, TooDeep>) -> Result<Node, TooDeep> {
    (0..times).try_fold(number("1"), |inside, _| wrap(inside))
}

/// The length of the text of the formula of `make`, after making it twice,
/// comparing, writing and dropping it in a thread with 64 KB of stack, a
/// thirty-second of what a thread has by default. `None` when that fails.
fn length_in_a_small_thread(make: fn() -> Result<Node, TooDeep>) -> Option<usize> {
    let work = move || {
        let (tree, again) = (make()?, make()?);
        let same = tree == again;
        let written = tree.linear_text().len();
        drop((tree, again));
        Ok::<_, TooDeep>((same, written))
    };
    let small = thread::Builder::new().stack_size(64 * 1024);
    let (same, written) = small.spawn(work).ok()?.join().ok()?.ok()?;
    same.then_some(written)
}

#[test]
fn the_deepest_formula_of_an_editing_structure_is_a_tree() {
    // Five levels for each piecewise value, and two for the condition of
    // the innermost one.
    for (depth, levels) in [(64, 322), (65, 327)] {
        let tree = nested(depth, squared_piecewise).unwrap();
        assert_eq!(tree.levels(), levels);
    }
    let written = length_in_a_small_thread(|| nested(64, squared_piecewise));
    let text = 64 * "(piecewise(x > 0, , 0))^2".len() + 1;
    assert_eq!(written, Some(text));
}

#[test]
fn the_deepest_tree_needs_little_stack() {
    let levels = nested(MAX_LEVELS - 1, under_one).map(|tree| tree.levels());
    assert_eq!(levels, Ok(MAX_LEVELS));
    assert_eq!(nested(MAX_LEVELS, under_one), Err(TooDeep));
    assert_eq!(
        TooDeep.to_string(),
        "the formula nests deeper than 512 levels"
    );

    // `1/` and a pair of brackets for each fraction but the innermost, and
    // the last `1`.
    let written = length_in_a_small_thread(|| nested(MAX_LEVELS - 1, under_one));
    assert_eq!(written, Some(4 * (MAX_LEVELS - 1) - 2 + 1));
}

#[test]
fn dropping_a_tree_leaves_what_another_one_shares() {
    let shared = nested(8, squared_piecewise).unwrap();
    let text = shared.linear_text();
    let outer = nested(3, under_one).unwrap();
    let around = fraction(shared.clone(), outer);
    assert!(around.linear_text().starts_with(&text));
    drop(around);
    assert_eq!(shared.linear_text(), text);
    assert_eq!(shared, nested(8, squared_piecewise).unwrap());
}

#[test]
fn a_tree_can_go_to_another_thread() {
    fn moves<T: Send + Sync + 'static>() {}
    moves::<PresentationTree>();
}

/// `root` and the nodes below it, in reading order.
fn nodes_of(root: &Node) -> Vec<&Node> {
    let mut nodes = Vec::new();
    let mut waiting = vec![root];
    while let Some(node) = waiting.pop() {
        nodes.push(node);
        let first = waiting.len();
        waiting.extend(node.children());
        waiting[first..].reverse();
    }
    nodes
}

/// The blocks of a formula, the line first, with the place of each template.
struct Blocks<'a> {
    all: Vec<Items<'a>>,
    templates: BTreeMap<NodeId, Position>,
}

impl<'a> Blocks<'a> {
    fn of(line: Items<'a>) -> Blocks<'a> {
        let mut blocks = Blocks {
            all: vec![line],
            templates: BTreeMap::new(),
        };
        let mut next = 0;
        while let Some(&items) = blocks.all.get(next) {
            for (index, item) in items.items().iter().enumerate() {
                if let Item::Template(template, _) = *item {
                    let block = items.block();
                    blocks.templates.insert(template, Position { block, index });
                    blocks.all.extend(items.slots(template));
                }
            }
            next += 1;
        }
        blocks
    }

    /// The items of its block that `node` shows, a superscript with its base.
    /// `None` for a sign that is only drawn.
    fn shown(&self, node: &Node) -> Option<(NodeId, Range<usize>)> {
        match node.origin() {
            Origin::Fragment(items) => Some((items.block(), items.range())),
            Origin::Template(template) => {
                let Position { block, index } = self.templates[&template];
                let base = match node.kind() {
                    NodeKind::Superscript { base, .. } => self.shown(base),
                    _ => None,
                };
                let start = base.map_or(index, |(_, base)| base.start);
                Some((block, start..index + 1))
            }
            Origin::Frame => None,
        }
    }

    /// What the nodes in `node` show, in reading order. A table, which is only
    /// drawn, is looked through.
    fn shown_inside(&self, node: &Node) -> Vec<(NodeId, Range<usize>)> {
        let mut inside = Vec::new();
        for child in node.children() {
            match self.shown(child) {
                Some(shown) => inside.push(shown),
                None => inside.extend(self.shown_inside(child)),
            }
        }
        inside
    }

    /// The slots of `template`, the item `index` of `block`, with their items in
    /// the order in which they are read. `None` when it is another item.
    fn slots_as_read(
        &self,
        block: NodeId,
        index: usize,
        template: NodeId,
    ) -> Option<Vec<(NodeId, Range<usize>)>> {
        let around = self.all.iter().find(|items| items.block() == block)?;
        let slots: Vec<_> = around
            .slots(template)
            .map(|slot| (slot.block(), 0..slot.items().len()))
            .collect();
        match around.items().get(index)? {
            &Item::Template(id, kind) if id == template => {
                let order = kind.reading_order().iter();
                order.map(|&slot| slots.get(slot).cloned()).collect()
            }
            _ => None,
        }
    }

    /// Checks that the tree below `root` shows every item of every block once
    /// and in order, and the holes of `read` at their places. `text` names the
    /// formula in messages.
    fn check(&self, root: &Node, read: &OperationTree, text: &str) {
        let line = self.all[0];
        assert_eq!(
            self.shown(root),
            Some((line.block(), 0..line.items().len())),
            "{text}"
        );
        let mut holes = Vec::new();
        for node in nodes_of(root) {
            let Some((block, range)) = self.shown(node) else {
                let is_table = matches!(node.kind(), NodeKind::Table(_));
                assert_eq!(node.children().count() > 0, is_table, "{text}");
                continue;
            };
            // The nodes inside that show items of the same block follow each
            // other from the start of the node on, and the others show the
            // slots of the template.
            let mut next = range.start;
            let mut slots = Vec::new();
            for (inside, items) in self.shown_inside(node) {
                if inside == block {
                    assert_eq!(items.start, next, "{text}: {node:?}");
                    next = items.end;
                } else {
                    slots.push((inside, items));
                }
            }
            match (node.kind(), node.origin()) {
                (&NodeKind::Hole(kind), _) => {
                    assert!(range.is_empty(), "{text}: {node:?}");
                    let index = range.start;
                    let position = Position { block, index };
                    holes.push(Hole { kind, position });
                }
                (_, Origin::Template(template)) => {
                    assert_eq!(next + 1, range.end, "{text}: {node:?}");
                    let expected = self.slots_as_read(block, range.end - 1, template);
                    assert_eq!(Some(slots), expected, "{text}: {node:?}");
                }
                (NodeKind::Row(_), _) => assert_eq!(next, range.end, "{text}: {node:?}"),
                _ => assert!(node.children().count() == 0 && !range.is_empty(), "{text}"),
            }
        }
        assert_eq!(holes, read.holes(), "{text}");
    }
}

/// A source of a node: a block with a range of its items, or a template.
type Source = (NodeId, Option<(usize, usize)>);

/// The source that `origin` names. `None` for a part that is only drawn.
fn source_of(origin: Origin) -> Option<Source> {
    match origin {
        Origin::Fragment(part) => Some((part.block(), Some((part.start(), part.end())))),
        Origin::Template(template) => Some((template, None)),
        Origin::Frame => None,
    }
}

/// The sources that have a node of their own in the tree of a formula without
/// holes, spaces and calls: every block and every template, and by the
/// operations of the formula their items, those of their signs and those of a
/// base. The terms of a sum are one row, as the factors of a product are, and
/// so is what a pair of brackets holds.
fn own_sources(blocks: &Blocks<'_>, read: &OperationTree) -> BTreeSet<Source> {
    let whole = |items: &Items<'_>| Fragment::new(items.block(), 0..items.items().len());
    let wholes = blocks.all.iter().filter_map(whole);
    let mut own: Vec<Origin> = wholes.map(Origin::Fragment).collect();
    let chain = |node| match read.kind(node) {
        OpKind::Binary(BinaryOp::Add | BinaryOp::Subtract) => Some(Binds::Sum),
        OpKind::Binary(_) => Some(Binds::Product),
        _ => None,
    };
    let mut waiting = vec![(read.root(), false)];
    while let Some((node, is_joined)) = waiting.pop() {
        if !is_joined {
            own.push(read.origin(node));
        }
        let template = matches!(read.kind(node), OpKind::Template(_));
        let sign = read.sign(node).filter(|_| !template);
        own.extend(sign.map(Origin::Fragment));
        if let Some(brackets) = read.brackets(node) {
            own.push(Origin::Fragment(brackets.left));
            own.extend(brackets.right.map(Origin::Fragment));
        }
        let children = read.children(node);
        waiting.extend(children.iter().enumerate().map(|(count, &child)| {
            let is_joined = match read.kind(node) {
                OpKind::Group => !matches!(
                    read.kind(child),
                    OpKind::Number | OpKind::Name | OpKind::Template(_) | OpKind::Group
                ),
                _ => count == 0 && chain(node).is_some() && chain(node) == chain(child),
            };
            (child, is_joined)
        }));
        if read.kind(node) == OpKind::Template(TemplateKind::Superscript) {
            // Of a base that is a template the brackets have the items, and one
            // without brackets has its own node alone.
            let stands_alone = matches!(
                read.kind(children[0]),
                OpKind::Template(
                    TemplateKind::SquareRoot | TemplateKind::NthRoot | TemplateKind::Absolute
                )
            );
            let base = read.range(children[0]).filter(|_| !stands_alone);
            own.extend(base.map(Origin::Fragment));
        }
    }
    own.into_iter().filter_map(source_of).collect()
}

/// Checks that no two nodes of the tree below `root` have one source, but for
/// holes in one place and for a row that only adds holes to one node.
fn check_sources(root: &Node, text: &str) {
    let mut seen = BTreeSet::new();
    let is_hole = |node: &&Node| matches!(node.kind(), NodeKind::Hole(_));
    for node in nodes_of(root).into_iter().filter(|node| !is_hole(node)) {
        let others: Vec<&Node> = node.children().filter(|child| !is_hole(child)).collect();
        let only_adds_holes = matches!(node.kind(), NodeKind::Row(_))
            && node.children().any(|child| is_hole(&child))
            && matches!(others.as_slice(), [only] if only.origin() == node.origin());
        if let Some(source) = source_of(node.origin()).filter(|_| !only_adds_holes) {
            assert!(seen.insert(source), "{text}: {source:?} has two nodes");
        }
    }
}

/// The nodes of `node`, with those of the block between two bars in the place of
/// its row. In the tree of a line they stand in the row of the bars.
fn nodes_in(node: &Node) -> Vec<&Node> {
    let nodes: Vec<&Node> = node.children().collect();
    let is_bar = |node: &Node| match node.kind() {
        NodeKind::Operator(sign) => sign.symbol() == Symbol::Bar,
        _ => false,
    };
    match nodes[..] {
        [left, block, right] if is_bar(left) && is_bar(right) => {
            let mut inside: Vec<&Node> = block.children().collect();
            // A row of bars or of a brace starts with what is only drawn.
            let is_block = matches!(block.kind(), NodeKind::Row(_))
                && inside
                    .first()
                    .is_some_and(|first| first.origin() != Origin::Frame);
            if !is_block {
                inside = vec![block];
            }
            [vec![left], inside, vec![right]].concat()
        }
        _ => nodes,
    }
}

/// `node` without its brackets, holes and spaces, and without a row that shows
/// one node. Names are compared by their characters.
fn bare(node: &Node) -> Option<String> {
    let children: Vec<String> = nodes_in(node).into_iter().filter_map(bare).collect();
    match node.kind() {
        NodeKind::Hole(_) => None,
        NodeKind::Text(text) if text.chars().all(|c| c == ' ') => None,
        NodeKind::Operator(sign) => match sign.symbol() {
            Symbol::LeftBracket | Symbol::RightBracket => None,
            symbol => Some(format!("{} {:?}", symbol.written(), sign.form())),
        },
        NodeKind::Number(text) | NodeKind::Text(text) => Some(text.clone()),
        NodeKind::Identifier(name) => Some(name.written().to_owned()),
        NodeKind::Row(_) if children.len() < 2 => children.into_iter().next(),
        kind => Some(format!("{}[{}]", kind.name(), children.join(" "))),
    }
}

#[test]
fn each_part_of_a_typed_formula_has_one_node_and_the_nodes_of_its_text() {
    let formulas = keys_of_formulas(LEVELS);
    assert_eq!(formulas.len(), FORMULAS_WITH_FUNCTIONS);
    for Typed { line: keys, .. } in &formulas {
        let snapshot = typed(keys).unwrap().snapshot();
        let content = snapshot.content();
        let read = parse(&content, Start::Input);
        assert_eq!(read.completeness(), Completeness::Complete, "{keys}");
        let tree = PresentationTree::of_structure(&content, Start::Input).unwrap();
        let blocks = Blocks::of(content);
        blocks.check(tree.root(), &read, keys);

        let mut own = BTreeSet::new();
        let nodes = nodes_of(tree.root());
        for source in nodes.iter().filter_map(|node| source_of(node.origin())) {
            assert!(own.insert(source), "{keys}: {source:?} has two nodes");
        }
        assert_eq!(own, own_sources(&blocks, &read), "{keys}");

        let converted = linear_text(&content, Start::Input, Writing::Converted);
        let converted = support::line(converted.text()).unwrap().snapshot();
        let of_line = PresentationTree::of_line(&converted.content(), Start::Input);
        assert_eq!(bare(tree.root()), bare(of_line.root()), "{keys}");
    }
}

/// What is left of each formula when typing it stops, and lines that nobody
/// finishes, read from every start symbol.
#[test]
fn the_tree_of_an_unfinished_formula_shows_all_that_was_typed_and_every_hole() {
    let mut started = BTreeSet::new();
    for Typed { line: keys, .. } in keys_of_formulas(LEVELS) {
        let ends = keys.char_indices().map(|(at, _)| at).chain([keys.len()]);
        started.extend(ends.map(|end| keys[..end].to_owned()));
    }
    let odd = [
        " ",
        "(",
        ")",
        ")(",
        "((x)",
        "x)",
        "1.2.3",
        "1,2",
        "f(,",
        "f(x,,y)",
        "rootn(2",
        "!",
        "x ! 2",
        "x=",
        "=1",
        "x==",
        "x<y<z",
        "2x",
        " x + 1 ",
        "( x ) ^2",
        "( x/ 2 → ^",
        "x^y→z^",
        "^2→^3→^4",
        "true/2→",
        "S x ) → ^2",
        "2S4,1→x",
        "N←(→!",
        "A x+ → A",
        "Px→true→,",
        "P x > → ^2→/",
        "P←x>0→x→ y→(",
        "and(x>0,",
        "and((x",
        "and(x>0,(y",
        "rootn((8+1",
        "rootn(sin(8 ",
        "(1/(2",
    ];
    started.extend(odd.map(str::to_owned));
    let started: Vec<String> = started.into_iter().collect();
    let check = |keys: &str| {
        let snapshot = typed(keys).unwrap().snapshot();
        let content = snapshot.content();
        let blocks = Blocks::of(content);
        for start in [Start::Input, Start::Condition, Start::Binding] {
            let read = parse(&content, start);
            let tree = PresentationTree::of_structure(&content, start).unwrap();
            blocks.check(tree.root(), &read, keys);
            check_sources(tree.root(), keys);
        }
    };
    // Four threads share the work.
    std::thread::scope(|scope| {
        for part in started.chunks(started.len().div_ceil(4)) {
            scope.spawn(|| part.iter().for_each(|keys| check(keys)));
        }
    });
}
