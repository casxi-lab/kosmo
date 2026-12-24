//! The presentation tree: its kinds of nodes, their origins and how a tree
//! is written in one line.

use std::path::Path;
use std::{fs, thread};

use kosmo_math_model::presentation::{
    Elided, Ellipsis, Form, Identifier, MAX_LEVELS, Node, NodeKind, Notation, Operator,
    PresentationTree, Symbol, Table, TooDeep,
};
use kosmo_math_model::{
    Completeness, EditBuffer, Fragment, HoleKind, NodeId, Origin, Start, parse,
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
    let alone = added_brackets(vec![zero("a")]);
    assert_eq!(alone.linear_text(), "(a == 0)");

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
