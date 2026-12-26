use super::*;
use crate::presentation::{Notation, Table, TooDeep};
use crate::{EditBuffer, HoleKind, Origin, Start};

/// The node of `kind` without a source.
fn node(kind: NodeKind) -> Node {
    match Node::new(kind, Origin::Frame) {
        Ok(node) => node,
        Err(TooDeep) => unreachable!("only a few levels"),
    }
}

fn name(text: &str) -> Node {
    node(NodeKind::Identifier(text.into()))
}

fn text(text: &str) -> Node {
    node(NodeKind::Text(text.into()))
}

fn sign(operator: Operator) -> Node {
    node(NodeKind::Operator(operator))
}

fn row(nodes: Vec<Node>) -> Node {
    node(NodeKind::Row(nodes))
}

/// The rows of `node` in ASCII within 80 columns and 40 rows, and its
/// baseline.
fn grid(node: Node) -> (Vec<String>, usize) {
    let tree = PresentationTree::new(node);
    let grid = CharacterGrid::draw(&tree, Charset::Ascii, 80, 40).unwrap();
    assert!(grid.rows().iter().all(|row| row.len() == grid.columns()));
    (grid.rows().to_vec(), grid.baseline())
}

fn rows(rows: &[&str]) -> Vec<String> {
    rows.iter().map(|row| (*row).to_owned()).collect()
}

/// The only row of `node`.
fn one_row(node: Node) -> String {
    let (rows, baseline) = grid(node);
    assert_eq!((rows.len(), baseline), (1, 0));
    rows.concat()
}

fn read(line: &str) -> PresentationTree {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(line).unwrap();
    PresentationTree::of_line(&buffer.snapshot().content(), Start::Input)
}

#[test]
fn a_grid_of_exactly_the_size_is_drawn_and_a_larger_one_is_not() {
    let draw = |line: &str, columns, rows| {
        let grid = CharacterGrid::draw(&read(line), Charset::Ascii, columns, rows)?;
        Some((grid.columns(), grid.rows().len()))
    };
    // One row that is too long, and lines, roots and scripts that are.
    assert_eq!(draw("x + 1234", 8, 1), Some((8, 1)));
    assert_eq!(draw("x + 1234", 7, 1), None);
    assert_eq!(draw("x", 1, 0), None);
    assert_eq!(draw("1/234", 5, 3), Some((5, 3)));
    assert_eq!(draw("1/234", 4, 3), None);
    assert_eq!(draw("1/234", 5, 2), None);
    assert_eq!(draw("rootn(x, 12)", 5, 2), Some((5, 2)));
    assert_eq!(draw("rootn(x, 12)", 4, 2), None);
    assert_eq!(draw("rootn(x, 12)", 5, 1), None);
    assert_eq!(draw("x^2", 2, 2), Some((2, 2)));
    assert_eq!(draw("x^2", 1, 2), None);
    assert_eq!(draw("x^2", 2, 1), None);
    let table = "piecewise(x > 0, x, 1)";
    assert_eq!(draw(table, 14, 3), Some((14, 3)));
    assert_eq!(draw(table, 13, 3), None);
    assert_eq!(draw(table, 14, 2), None);
    let conditions = |rows| {
        let list = node(NodeKind::ConditionList(["x", "y", "z"].map(name).to_vec()));
        CharacterGrid::draw(&PresentationTree::new(list), Charset::Ascii, 1, rows)
    };
    assert_eq!(conditions(3).map(|grid| grid.rows().len()), Some(3));
    assert_eq!(conditions(2), None);
    // A sum of 2,000 terms.
    assert_eq!(draw(&vec!["1"; 2_000].join("+"), 80, 40), None);
}

#[test]
fn a_character_outside_ascii_is_shown_by_its_code_point() {
    let shown = text("a\u{e9}\u{202e}\t\\");
    let expected = "a\\u{e9}\\u{202e}\\u{9}\\";
    assert_eq!(one_row(shown.clone()), expected);
    let tree = PresentationTree::new(shown);
    let unicode = CharacterGrid::draw(&tree, Charset::Unicode, 80, 40).unwrap();
    assert_eq!(unicode.rows(), [expected]);
    // The whole code point counts.
    assert_eq!(CharacterGrid::draw(&tree, Charset::Unicode, 20, 1), None);
    assert!(CharacterGrid::draw(&tree, Charset::Unicode, 21, 1).is_some());
    assert_eq!(one_row(node(NodeKind::Badge("\u{e9}".into()))), "[\\u{e9}]");
}

#[test]
fn signs_are_parted_from_what_stands_beside_them_only() {
    let plus = || sign(Operator::infix(Symbol::Plus));
    let comma = || sign(Operator::infix(Symbol::Comma));
    let about = sign(Operator::infix(Symbol::AlmostEqual));
    let x = || name("x");
    let badge = || node(NodeKind::Badge("old".into()));
    assert_eq!(one_row(row(vec![x(), plus(), x()])), "x + x");
    // At the start and at the end of a row nothing stands beside them.
    assert_eq!(one_row(row(vec![about, x()])), "~ x");
    assert_eq!(one_row(row(vec![x(), plus()])), "x +");
    assert_eq!(one_row(row(vec![x(), comma(), x(), comma()])), "x, x,");
    // One space is enough for two that ask for it.
    assert_eq!(one_row(row(vec![x(), plus(), badge()])), "x + [old]");
    assert_eq!(one_row(row(vec![x(), badge()])), "x [old]");
    assert_eq!(one_row(row(vec![badge(), x()])), "[old]x");
    // What is not drawn is not there, and a row in a row changes nothing.
    let nothing = || {
        vec![
            text("  "),
            sign(Operator::infix(Symbol::Application)),
            row(Vec::new()),
        ]
    };
    let mut nodes = nothing();
    nodes.extend([x(), row(vec![plus()])]);
    nodes.extend(nothing());
    nodes.push(row(vec![x(), comma()]));
    nodes.push(x());
    assert_eq!(one_row(row(nodes)), "x + x, x");
    let mut nodes = nothing();
    nodes.push(plus());
    nodes.extend(nothing());
    assert_eq!(one_row(row(nodes)), "+");
    let marked = node(NodeKind::ErrorMark(plus()));
    assert_eq!(grid(row(vec![x(), marked, x()])).0, ["x + x", "  ^  "]);
}

#[test]
fn what_draws_nothing_has_no_rows() {
    for nothing in [
        row(Vec::new()),
        text(""),
        text(" "),
        node(NodeKind::ErrorMark(text(""))),
        node(NodeKind::ConditionList(Vec::new())),
    ] {
        assert_eq!(grid(nothing), (Vec::new(), 0));
    }
}

#[test]
fn a_typed_sign_is_drawn_as_it_is_typed() {
    let compare = |operator: Operator| row(vec![name("x"), sign(operator), name("y")]);
    let pi = |notation| node(NodeKind::Identifier(Identifier::new("pi", notation)));
    for charset in [Charset::Ascii, Charset::Unicode] {
        let draw = |node: Node| {
            let grid = CharacterGrid::draw(&PresentationTree::new(node), charset, 80, 40);
            grid.unwrap().rows().concat()
        };
        for (symbol, typed) in [
            (Symbol::Equal, "x == y"),
            (Symbol::NotEqual, "x != y"),
            (Symbol::LessOrEqual, "x <= y"),
            (Symbol::GreaterOrEqual, "x >= y"),
        ] {
            assert_eq!(draw(compare(Operator::infix(symbol).typed())), typed);
        }
        assert_eq!(draw(pi(Notation::Typed)), "pi");
        assert_eq!(
            draw(pi(Notation::Mathematical)),
            charset.pick("pi", "\u{3c0}")
        );
    }
}

#[test]
fn a_bracket_is_as_tall_as_what_it_encloses() {
    // The part above the baseline and the one below it differ.
    let power = |levels: usize| {
        (0..levels).fold(name("x"), |base, _| {
            let exponent = name("n");
            node(NodeKind::Superscript { base, exponent })
        })
    };
    let enclosed = |charset: Charset, levels: usize| {
        let left = sign(Operator::opening(Symbol::LeftBracket));
        let right = sign(Operator::closing(Symbol::RightBracket));
        let tree = PresentationTree::new(row(vec![left, power(levels), right, name("y")]));
        let grid = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
        assert_eq!(grid.baseline(), levels);
        grid.rows().join("\n")
    };
    assert_eq!(enclosed(Charset::Ascii, 0), "(x)y");
    assert_eq!(enclosed(Charset::Ascii, 1), "/ n\\ \n\\x /y");
    assert_eq!(enclosed(Charset::Ascii, 2), "/  n\\ \n| n | \n\\x  /y");
    assert_eq!(enclosed(Charset::Unicode, 1), "⎛ n⎞ \n⎝x ⎠y");
    assert_eq!(enclosed(Charset::Unicode, 2), "⎛  n⎞ \n⎜ n ⎟ \n⎝x  ⎠y");

    // A bracket without a partner, as while a line is typed, does not grow.
    let alone = sign(Operator::prefix(Symbol::LeftBracket));
    assert_eq!(grid(row(vec![alone, power(1)])).0, ["  n", "(x "]);
    // The point of a brace is at the baseline.
    let brace = |(above, below)| {
        let strokes = Charset::Unicode.strokes(Symbol::LeftBrace).unwrap();
        String::from_iter(strokes.drawn(above, below).rows.concat())
    };
    assert_eq!(
        [(0, 0), (0, 1), (1, 1), (1, 2), (3, 1)].map(brace),
        ["{", "⎧⎩", "⎧⎨⎩", "⎧⎨⎪⎩", "⎧⎪⎪⎨⎩"]
    );
}

#[test]
fn what_follows_a_piecewise_value_is_parted_from_its_conditions() {
    let cases: [(&str, &[&str]); 14] = [
        (
            "piecewise(x > 100000, 1, 2) + 1",
            &["{ 1  x > 100000", "{                 + 1", "{ 2  otherwise"],
        ),
        (
            "2*piecewise(z > 0, x, y)*x",
            &["  { x  z > 0", "2*{                *x", "  { y  otherwise"],
        ),
        (
            "(piecewise(x > 0, 1, 2) - y)/2",
            &[
                " { 1  x > 0",
                " {                - y",
                " { 2  otherwise",
                "----------------------",
                "          2",
            ],
        ),
        // The inner table is the last value, with `otherwise` to its right.
        (
            "piecewise(x > 0, 1, piecewise(y > 0, 2, 3)) + z",
            &[
                "{ 1                x > 0",
                "{                              + z",
                "{ { 2  y > 0",
                "{ {                otherwise",
                "{ { 3  otherwise",
            ],
        ),
        // Parts of more than one row reach into the rows of the conditions.
        (
            "piecewise(x > 100000, 1, 2)*rootn(y, 3)",
            &[
                "{ 1  x > 100000    3  _",
                r"{                 * \/y",
                "{ 2  otherwise",
            ],
        ),
        (
            "piecewise(x > 100000, 1, 2)*(1/3)",
            &[
                r"{ 1  x > 100000    / 1 \",
                "{                 *|---|",
                r"{ 2  otherwise     \ 3 /",
            ],
        ),
        (
            "sqrt(piecewise(x > 100000, 1, 2))*y^2",
            &[
                "  _______________",
                " |{ 1  x > 100000     2",
                " |{                 *y",
                r"\/{ 2  otherwise",
            ],
        ),
        (
            "piecewise(x > 100000, 1, 2)/3*y^2",
            &[
                " { 1  x > 100000",
                " {",
                " { 2  otherwise       2",
                "-----------------   *y",
                "        3",
            ],
        ),
        (
            "7/piecewise(x > 100000, 1, 2)*rootn(y, 3)",
            &[
                "        7            3  _",
                r"-----------------   * \/y",
                " { 1  x > 100000",
                " {",
                " { 2  otherwise",
            ],
        ),
        (
            "y^piecewise(x > 100000, 1, 2)*rootn(y, 3)",
            &[
                " { 1  x > 100000",
                " {",
                " { 2  otherwise     3  _",
                r"y                  * \/y",
            ],
        ),
        // An exponent stands above the root, and what follows beside it.
        (
            "sqrt(piecewise(x > 100000, 1, 2))^2*rootn(y, 3)",
            &[
                "                 2",
                "  _______________",
                " |{ 1  x > 100000     3  _",
                r" |{                  * \/y",
                r"\/{ 2  otherwise",
            ],
        ),
        (
            "rootn(y, piecewise(x > 100000, 1, 2))",
            &[
                "{ 1  x > 100000",
                "{",
                "{ 2  otherwise      _",
                r"                  \/y",
            ],
        ),
        // Nothing stands to the right of a condition.
        (
            "piecewise(x > piecewise(y > 0, 1, 2), 3, 4)",
            &[
                "{        { 1  y > 0",
                "{ 3  x > {",
                "{        { 2  otherwise",
                "{",
                "{ 4  otherwise",
            ],
        ),
        // A bracket parts them already.
        (
            "(piecewise(x > 100000, 1, 2))*y^2",
            &[
                r"/{ 1  x > 100000\  2",
                "|{              |*y",
                r"\{ 2  otherwise /",
            ],
        ),
    ];
    for (line, expected) in cases {
        let grid = CharacterGrid::draw(&read(line), Charset::Ascii, 80, 40).unwrap();
        let rows: Vec<&str> = grid.rows().iter().map(|row| row.trim_end()).collect();
        assert_eq!(rows, expected, "{line}");
        let widest = rows.iter().map(|row| row.len()).max();
        assert_eq!(widest, Some(grid.columns()), "{line}");
    }

    // However tall the values and the conditions are, nothing but the brace
    // stands in the row of the baseline.
    let shapes = ["x", "1/x", "x^2", "sqrt(x)", "2^(1/x)", "(x^2)/y"];
    for value in shapes {
        for other in shapes {
            for condition in shapes {
                let line = format!("piecewise({condition} > 0, {value}, {other})");
                let grid = CharacterGrid::draw(&read(&line), Charset::Ascii, 80, 40).unwrap();
                assert_eq!(grid.rows()[grid.baseline()].trim_end(), "{", "{line}");
            }
        }
    }
}

#[test]
fn what_follows_a_marked_piecewise_value_or_one_in_a_subscript_is_parted_too() {
    let piecewise = || {
        let cells = ["a", "b", "c", "d"].map(name).to_vec();
        let table = node(NodeKind::Table(Table::new(2, cells).unwrap()));
        row(vec![sign(Operator::opening(Symbol::LeftBrace)), table])
    };
    let followed = |part| grid(row(vec![part, name("x")])).0;
    assert_eq!(
        followed(node(NodeKind::ErrorMark(piecewise()))),
        ["{ a  b    ", "{        x", "{ c  d    ", "^^^^^^    "]
    );
    let (base, subscript) = (name("y"), piecewise());
    assert_eq!(
        followed(node(NodeKind::Subscript { base, subscript })),
        ["y         x", " { a  b    ", " {         ", " { c  d    "]
    );
    // In the last column of a table without a brace, in any of its rows, and
    // in a list of conditions.
    let table = |last: [Node; 2]| {
        let [first, second] = last;
        let cells = vec![name("p"), first, name("q"), second];
        node(NodeKind::Table(Table::new(2, cells).unwrap()))
    };
    assert_eq!(
        followed(table([piecewise(), name("r")])),
        [
            "   { a  b    ",
            "p  {         ",
            "   { c  d    ",
            "            x",
            "q  r         "
        ]
    );
    assert_eq!(
        followed(table([name("r"), piecewise()])),
        [
            "p  r         ",
            "            x",
            "   { a  b    ",
            "q  {         ",
            "   { c  d    "
        ]
    );
    assert_eq!(
        followed(table([name("r"), name("s")])),
        ["p  r ", "    x", "q  s "]
    );
    assert_eq!(
        followed(node(NodeKind::ConditionList(vec![piecewise(), name("r")]))),
        [
            "{ a  b    ",
            "{        x",
            "{ c  d    ",
            "          ",
            "r         "
        ]
    );
}

#[test]
fn a_table_with_an_odd_number_of_rows_has_the_baseline_of_the_middle_one() {
    let (base, exponent) = (name("x"), name("n"));
    let tall = node(NodeKind::Superscript { base, exponent });
    let cells = vec![name("a"), name("b"), tall, name("c"), name("d"), name("e")];
    let table = Table::new(2, cells).unwrap();
    assert_eq!(
        grid(node(NodeKind::Table(table))),
        (
            rows(&["a   b", "     ", " n   ", "x   c", "     ", "d   e"]),
            3
        )
    );
}

#[test]
fn conditions_are_parted_by_a_blank_row_when_one_of_them_is_tall() {
    let (base, exponent) = (name("y"), name("n"));
    let tall = node(NodeKind::Superscript { base, exponent });
    let list = |conditions| grid(node(NodeKind::ConditionList(conditions)));
    assert_eq!(list(vec![name("x"), name("z")]), (rows(&["x", "z"]), 0));
    assert_eq!(
        list(vec![name("x"), tall]),
        (rows(&["x ", "  ", " n", "y "]), 0)
    );
}

#[test]
fn a_fraction_keeps_its_line_beside_other_parts() {
    let half = || {
        node(NodeKind::Fraction {
            numerator: name("x"),
            denominator: name("y"),
        })
    };
    let minus = || sign(Operator::prefix(Symbol::Minus));
    // A minus sign would look like a part of the line, however far inside the
    // fraction is and also when something that is not drawn is between them.
    let table = Table::new(1, vec![half()]).unwrap();
    for nodes in [
        vec![minus(), half()],
        vec![minus(), row(vec![row(vec![half()])])],
        vec![minus(), text(""), half()],
        vec![minus(), node(NodeKind::ConditionList(vec![half()]))],
        vec![minus(), node(NodeKind::Table(table))],
    ] {
        assert_eq!(grid(row(nodes)).0, ["   x ", "- ---", "   y "]);
    }
    // The degree of a root can have its line in the row of the baseline too.
    let tree = read("-rootn(x/sqrt(y), n/2)");
    for (charset, expected) in [
        (
            Charset::Ascii,
            [
                "       _____",
                "   n  |  x  ",
                "- --- |-----",
                "   2  |   _ ",
                r"     \/ \/y ",
            ],
        ),
        (
            Charset::Unicode,
            [
                "     ┌────",
                "   n │ x  ",
                "− ───│────",
                "   2 │ ┌─ ",
                "     √ √y ",
            ],
        ),
    ] {
        let grid = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
        assert_eq!(grid.rows(), expected);
    }
    let marked = |part| node(NodeKind::ErrorMark(part));
    assert_eq!(
        grid(row(vec![minus(), marked(half())])).0,
        ["   x ", "- ---", "   y ", "  ^^^"]
    );
    assert_eq!(
        grid(row(vec![
            row(vec![marked(minus())]),
            row(vec![text(" "), half()])
        ]))
        .0,
        ["   x ", "- ---", "^  y "]
    );
    let power = |base| {
        let exponent = name("n");
        node(NodeKind::Superscript { base, exponent })
    };
    assert_eq!(
        grid(row(vec![minus(), power(half())])).0,
        ["     n", "   x  ", "- --- ", "   y  "]
    );
    // The minus sign can end a part that starts with something else, and it is
    // the part right before the line that counts, not the first one.
    for nodes in [
        vec![row(vec![name("z"), minus()]), half()],
        vec![name("z"), minus(), half()],
    ] {
        assert_eq!(grid(row(nodes)).0, ["    x ", "z- ---", "    y "]);
    }
    // Only a line that starts the part does so.
    assert_eq!(
        grid(row(vec![minus(), row(vec![name("z"), half()])])).0,
        ["   x ", "-z---", "   y "]
    );
    assert_eq!(one_row(row(vec![minus(), minus(), name("x")])), "--x");
    // The mark is as long as the marked part, whose baseline it keeps.
    let marked = |part| grid(node(NodeKind::ErrorMark(part)));
    assert_eq!(marked(half()), (rows(&[" x ", "---", " y ", "^^^"]), 1));
    // A subscript is under the whole base, and at its right side.
    let (base, subscript, exponent) = (half(), name("i"), name("10"));
    assert_eq!(
        grid(node(NodeKind::SubSuperscript {
            base,
            subscript,
            exponent
        })),
        (rows(&["   10", " x   ", "---  ", " y   ", "   i "]), 2)
    );
}

#[test]
fn a_degree_stands_beside_the_hook_and_reaches_above_the_root() {
    let degree = |degree: Node| {
        let radicand = name("x");
        grid(node(NodeKind::NthRoot { radicand, degree }))
    };
    assert_eq!(degree(name("n")).0, ["n  _", " \\/x"]);
    let half = node(NodeKind::Fraction {
        numerator: node(NodeKind::Hole(HoleKind::EmptyLine)),
        denominator: name("n"),
    });
    assert_eq!(
        degree(half),
        (
            [" []    ", "----   ", " n    _", "    \\/x"]
                .map(String::from)
                .to_vec(),
            3
        )
    );
}

/// The rows of `tree` in ASCII, broken into lines of at most `columns`
/// columns.
fn lines(tree: &PresentationTree, columns: usize) -> Option<Vec<String>> {
    let grid = CharacterGrid::draw_lines(tree, Charset::Ascii, columns, 40)?;
    assert!(grid.rows().iter().all(|row| row.len() == grid.columns()));
    assert!(grid.columns() <= columns);
    let rows = grid.rows().iter();
    Some(rows.map(|row| row.trim_end().to_owned()).collect())
}

#[test]
fn a_line_takes_the_last_sign_that_it_has_room_for() {
    let tree = read("aa + bb*cc - dd");
    let broken = |columns| lines(&tree, columns);
    assert_eq!(broken(15), Some(rows(&["aa + bb*cc - dd"])));
    assert_eq!(broken(14), Some(rows(&["aa + bb*cc", "  - dd"])));
    assert_eq!(broken(10), Some(rows(&["aa + bb*cc", "  - dd"])));
    assert_eq!(broken(9), Some(rows(&["aa + bb", "  *cc", "  - dd"])));
    assert_eq!(broken(7), Some(rows(&["aa + bb", "  *cc", "  - dd"])));
    assert_eq!(broken(6), Some(rows(&["aa", "  + bb", "  *cc", "  - dd"])));
    // Two columns of the lines after the first are for the indent.
    assert_eq!(broken(5), None);
}

#[test]
fn a_broken_line_is_drawn_as_that_part_of_the_whole_line() {
    // The brackets are as high as what they hold, and not as the fraction
    // beside them, also when the line can end after them.
    assert_eq!(
        lines(&read("1/x + (a + b)*c - 345"), 17),
        Some(rows(&[" 1", "--- + (a + b)*c", " x", "", "  - 345"]))
    );
}

/// What never grows is the number of lines. In these formulas the rows do not
/// become more either. In others they can, when a high part and a deep one
/// come into the same line.
#[test]
fn more_columns_never_need_more_lines() {
    for line in [
        "aa + bb*cc - dd + f(x + 1)*g(y) - 12345",
        "1/(x + 1) + x^2 - sqrt(2)*3 + 1/2",
        "a*b*c*d*e + 1",
    ] {
        let tree = read(line);
        let mut last = usize::MAX;
        for columns in 1..=80 {
            let height = lines(&tree, columns).map_or(usize::MAX, |rows| rows.len());
            assert!(height <= last, "{line} in {columns} columns");
            last = height;
        }
        assert_eq!(
            lines(&tree, 80),
            Some(
                grid(tree.root().clone())
                    .0
                    .iter()
                    .map(|row| row.trim_end().to_owned())
                    .collect()
            )
        );
    }
}

#[test]
fn tall_lines_are_parted_by_a_blank_row() {
    let expected = [
        " 1", "--- + 23", " x", "", "       2", "  + 4*y", "", "  - 567",
    ];
    assert_eq!(
        lines(&read("1/x + 23 + 4*y^2 - 567"), 10),
        Some(rows(&expected))
    );
}

#[test]
fn a_condition_that_is_too_wide_is_broken_by_itself() {
    let condition = |line: &str| {
        let mut buffer = EditBuffer::new();
        buffer.insert_text(line).unwrap();
        PresentationTree::of_line(&buffer.snapshot().content(), Start::Condition)
            .root()
            .clone()
    };
    let list = ["x != 0", "aa + bb + cc > 0", "y > 0"].map(condition);
    let tree = PresentationTree::new(node(NodeKind::ConditionList(list.to_vec())));
    assert_eq!(
        lines(&tree, 10),
        Some(rows(&["x != 0", "aa + bb", "  + cc > 0", "y > 0"]))
    );
}

#[test]
fn lines_that_are_too_many_are_not_drawn() {
    let tree = read("a + b + c + d");
    let draw = |rows| CharacterGrid::draw_lines(&tree, Charset::Unicode, 5, rows);
    assert_eq!(draw(3).map(|grid| grid.rows().len()), Some(3));
    assert_eq!(draw(2), None);
}
