//! The character grid: 24 formulas in both character sets, which
//! `tests/data/character-grids-ascii.txt` and `character-grids-unicode.txt`
//! hold as they were written down from the rules, the size of every small
//! formula, and the characters that both tables of `docs/architecture.md` list.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{fs, thread};

use kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
use kosmo_math_model::presentation::{
    CharacterGrid, Charset, Elided, Ellipsis, MAX_LEVELS, Node, NodeKind, Operator,
    PresentationTree, Symbol, Table, TooDeep,
};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{HoleKind, Origin, Start};
use support::formulas::{FORMULAS, LEVELS, typed_formulas};
use support::line;

const FROZEN: [(Charset, &str); 2] = [
    (
        Charset::Ascii,
        include_str!("data/character-grids-ascii.txt"),
    ),
    (
        Charset::Unicode,
        include_str!("data/character-grids-unicode.txt"),
    ),
];

/// The node of `kind` without a source.
fn node(kind: NodeKind) -> Node {
    match Node::new(kind, Origin::Frame) {
        Ok(node) => node,
        Err(TooDeep) => unreachable!("only a few levels"),
    }
}

fn number(digits: &str) -> Node {
    node(NodeKind::Number(digits.into()))
}

fn name(text: &str) -> Node {
    node(NodeKind::Identifier(text.into()))
}

fn sign(operator: Operator) -> Node {
    node(NodeKind::Operator(operator))
}

fn infix(symbol: Symbol) -> Node {
    sign(Operator::infix(symbol))
}

fn row(nodes: Vec<Node>) -> Node {
    node(NodeKind::Row(nodes))
}

/// The two formulas that are made of nodes: an approximation with its error
/// bound, terms that are left out and a note, and one with subscripts, a hole,
/// a table without a brace and an error mark.
fn from_nodes(formula: &str) -> Option<Node> {
    let nodes = if formula.starts_with('≈') {
        let (base, exponent) = (number("10"), number("20"));
        vec![
            infix(Symbol::AlmostEqual),
            number("1.5"),
            infix(Symbol::Cross),
            node(NodeKind::Superscript { base, exponent }),
            infix(Symbol::PlusMinus),
            number("2"),
            infix(Symbol::Plus),
            node(NodeKind::Ellipsis(Ellipsis::new(3, Elided::Terms))),
            node(NodeKind::Badge("stale".into())),
        ]
    } else if formula.starts_with("x_[1]") {
        let cells = ["a", "b", "c", "d"].map(name).to_vec();
        let (base, subscript, exponent) = (name("y"), number("1"), number("2"));
        vec![
            node(NodeKind::Subscript {
                base: name("x"),
                subscript: number("1"),
            }),
            infix(Symbol::Plus),
            node(NodeKind::SubSuperscript {
                base,
                subscript,
                exponent,
            }),
            infix(Symbol::Plus),
            node(NodeKind::Hole(HoleKind::MissingOperand)),
            infix(Symbol::Plus),
            node(NodeKind::Table(Table::new(2, cells)?)),
            infix(Symbol::Equal),
            node(NodeKind::ErrorMark(name("z"))),
        ]
    } else {
        return None;
    };
    Some(row(nodes))
}

/// The tree of the condition that `text` is of a result.
fn condition_of_a_result(text: &str) -> Option<PresentationTree> {
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: "x".to_owned(),
            condition: Some(text.to_owned()),
            assumptions: None,
        }),
    };
    let parts = item.parts().ok()?;
    parts.get(1).map(|part| part.tree().clone())
}

/// The tree of a formula as the files name it.
fn tree_of(from: &str, formula: &str) -> Option<PresentationTree> {
    match from {
        "input" => {
            let snapshot = line(formula).ok()?.snapshot();
            Some(PresentationTree::of_line(&snapshot.content(), Start::Input))
        }
        "condition" => condition_of_a_result(formula),
        "nodes" => from_nodes(formula).map(PresentationTree::new),
        _ => None,
    }
}

/// A grid as the files write it: its size and its baseline, then its rows,
/// each with a `$` that shows where it ends.
fn written(grid: &CharacterGrid) -> String {
    let (rows, columns) = (grid.rows().len(), grid.columns());
    let size = format!(
        "{rows} rows, {columns} columns, baseline {}",
        grid.baseline()
    );
    grid.rows()
        .iter()
        .fold(size, |text, row| text + "\n" + row + "$")
}

/// Whether the size of a grid is right: the rows are as long as it says, the
/// first and the last row and column hold something, the baseline is one of the
/// rows, and a grid in ASCII has its printable characters only.
fn has_the_right_size(grid: &CharacterGrid, charset: Charset) -> bool {
    let rows: Vec<Vec<char>> = grid
        .rows()
        .iter()
        .map(|row| row.chars().collect())
        .collect();
    // The first and the last column, then the first and the last row.
    let mut edges: Vec<Vec<char>> = vec![
        rows.iter().filter_map(|row| row.first().copied()).collect(),
        rows.iter().filter_map(|row| row.last().copied()).collect(),
    ];
    edges.extend(rows.first().cloned());
    edges.extend(rows.last().cloned());
    let printable = |byte: u8| (0x20..=0x7e).contains(&byte);
    rows.iter().all(|row| row.len() == grid.columns())
        && grid.baseline() < rows.len()
        && edges.iter().all(|edge| edge.iter().any(|&c| c != ' '))
        && (charset == Charset::Unicode || grid.rows().iter().all(|row| row.bytes().all(printable)))
}

#[test]
fn twenty_four_formulas_are_drawn_as_they_were_written_down() {
    let mut kinds = BTreeSet::new();
    let mut formulas = Vec::new();
    for (charset, file) in FROZEN {
        let mut listed = Vec::new();
        for (k, expected) in file.trim_end().split("\n\n").enumerate() {
            let (heading, grid) = expected.split_once('\n').unwrap();
            let mut heading = heading.splitn(3, ' ');
            let mut next = || heading.next().unwrap();
            assert_eq!(next(), (k + 1).to_string());
            let (from, formula) = (next(), next());
            let tree = tree_of(from, formula).unwrap();
            let drawn = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
            assert_eq!(written(&drawn), grid, "{charset:?}: {formula}");
            assert!(has_the_right_size(&drawn, charset), "{formula}");
            listed.push(formula);

            let mut waiting = vec![tree.root().clone()];
            while let Some(node) = waiting.pop() {
                kinds.insert(node.kind().name());
                waiting.extend(node.children().cloned());
            }
        }
        formulas.push(listed);
    }
    assert_eq!(formulas[0].len(), 24);
    assert_eq!(formulas[0], formulas[1]);
    // Text stands in them as the word `otherwise`, and every kind is drawn.
    let all: BTreeSet<&str> = NodeKind::NAMES.iter().copied().collect();
    assert_eq!(kinds, all);
}

#[test]
fn every_formula_of_three_levels_fills_its_grid() {
    let formulas = typed_formulas(LEVELS);
    assert_eq!(formulas.len(), FORMULAS);
    for charset in [Charset::Ascii, Charset::Unicode] {
        // Two formulas that differ by more than needless brackets look
        // different: these have none, and no two of them mean the same.
        let mut seen = BTreeMap::new();
        for formula in &formulas {
            let tree = tree_of("input", &formula.line).unwrap();
            let grid = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
            assert!(has_the_right_size(&grid, charset), "{}", formula.line);
            let columns = grid.columns();
            let rows = grid.rows().len();
            let same = CharacterGrid::draw(&tree, charset, columns, rows);
            assert_eq!(same.as_ref(), Some(&grid));
            assert_eq!(CharacterGrid::draw(&tree, charset, columns - 1, rows), None);
            assert_eq!(CharacterGrid::draw(&tree, charset, columns, rows - 1), None);
            let other = seen.insert(grid.rows().join("\n"), &formula.line);
            assert_eq!(other, None, "{}", formula.line);
        }
    }
}

/// The text of the section `name` of the architecture page.
fn section(name: &str) -> String {
    // Read when the test runs: a file outside the workspace is not part of a
    // package.
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/architecture.md");
    let page = fs::read_to_string(page).unwrap_or_default();
    let (_, rest) = page
        .split_once(&format!("\n### {name}\n"))
        .unwrap_or_default();
    rest.split_once("\n### ")
        .map_or("", |(section, _)| section)
        .to_owned()
}

/// The cells of each row of the table with the heading `heading` in a section
/// of the architecture page.
fn listed(section: &str, heading: &str) -> Vec<Vec<String>> {
    let table = section.split_once(heading).map_or("", |(_, table)| table);
    // The first line parts the heading from the rows.
    let rows = table
        .lines()
        .skip(1)
        .take_while(|line| line.starts_with('|'));
    rows.map(|line| {
        // A bar in a cell is written `\|`.
        let line = line.replace("\\|", "\u{1}");
        let cells = line.trim_matches('|').split('|');
        let plain = |cell: &str| cell.trim().replace('\u{1}', "|");
        cells.map(plain).collect()
    })
    .collect()
}

/// `symbol` between two names, or before a name, as it is drawn in one row.
fn between_names(symbol: Symbol, charset: Charset) -> Option<String> {
    let operator = match symbol {
        Symbol::Not => Operator::prefix(symbol),
        Symbol::LeftBracket | Symbol::LeftBrace | Symbol::Bar => Operator::opening(symbol),
        Symbol::RightBracket => Operator::closing(symbol),
        _ => Operator::infix(symbol),
    };
    let tree = PresentationTree::new(row(vec![name("a"), sign(operator), name("b")]));
    let grid = CharacterGrid::draw(&tree, charset, 80, 40)?;
    Some(grid.rows().join("\n"))
}

#[test]
fn the_signs_are_those_that_the_architecture_page_lists() {
    let mut signs = listed(
        &section("Character grid"),
        "| Sign | Unicode | ASCII | Spaces |\n",
    );
    for cell in signs.iter_mut().flatten() {
        *cell = cell.trim_matches('`').to_owned();
    }
    let names: Vec<&str> = signs.iter().map(|cells| cells[0].as_str()).collect();
    let all: Vec<String> = Symbol::ALL.iter().map(|sign| format!("{sign:?}")).collect();
    assert_eq!(names, all);
    for (cells, &symbol) in signs.iter().zip(Symbol::ALL) {
        for (charset, character) in [(Charset::Unicode, &cells[1]), (Charset::Ascii, &cells[2])] {
            let is_word = character.len() > 1 && character.is_ascii();
            let expected = match cells[3].as_str() {
                "None" => format!("a{character}b"),
                "After" => format!("a{character} b"),
                "After the word" if is_word => format!("a{character} b"),
                "After the word" => format!("a{character}b"),
                "Not drawn" => "ab".to_owned(),
                sides => {
                    assert!(sides.starts_with("Both sides"), "{sides}");
                    format!("a {character} b")
                }
            };
            let drawn = between_names(symbol, charset);
            assert_eq!(drawn, Some(expected), "{symbol:?}");
        }
    }
    // Before a single operand a minus sign has no space.
    let negative = row(vec![sign(Operator::prefix(Symbol::Minus)), name("a")]);
    for (charset, expected) in [(Charset::Unicode, "\u{2212}a"), (Charset::Ascii, "-a")] {
        let tree = PresentationTree::new(negative.clone());
        let grid = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
        assert_eq!(grid.rows(), [expected]);
    }

    // The characters that the layout engine has spaces for are all there.
    let mut drawn: BTreeSet<char> = signs
        .iter()
        .flat_map(|cells| cells[1].chars())
        .filter(|&c| c != '\u{2014}')
        .collect();
    let ellipsis = PresentationTree::new(node(NodeKind::Ellipsis(Ellipsis::new(1, Elided::Terms))));
    let ellipsis = CharacterGrid::draw(&ellipsis, Charset::Unicode, 80, 40).unwrap();
    drawn.extend(ellipsis.rows().concat().chars());
    let operators = listed(
        &section("Operators"),
        "| Characters | Form | Left, right |\n",
    );
    let is_sign = |c: &char| !c.is_ascii_alphanumeric() && !" `+,(){}=<>.".contains(*c);
    let spaced: BTreeSet<char> = operators
        .iter()
        .filter(|cells| !cells[0].contains("not drawn"))
        .flat_map(|cells| cells[0].chars())
        .filter(is_sign)
        .collect();
    let expected = "\u{b1}\u{d7}\u{ac}\u{2212}\u{2227}\u{2228}\u{2248}\u{2260}\u{2264}\u{2265}\u{22c5}\u{22ef}";
    assert_eq!(spaced, expected.chars().collect::<BTreeSet<char>>());
    assert!(spaced.is_subset(&drawn), "{drawn:?}");
    assert!("+,(){|=<>".chars().all(|c| drawn.contains(&c)), "{drawn:?}");
    // With `/` and `^`, which only a line that is being typed has.
    assert_eq!(drawn.len(), 21 + 2);
}

/// One node for each row of the table of parts, with how the row starts and
/// the characters that are drawn beside those of the part.
fn parts() -> Option<Vec<(&'static str, Node, &'static str)>> {
    let power = |base| {
        let exponent = name("x");
        node(NodeKind::Superscript { base, exponent })
    };
    let pair = |inside| {
        row(vec![
            sign(Operator::opening(Symbol::LeftBracket)),
            inside,
            sign(Operator::closing(Symbol::RightBracket)),
        ])
    };
    let cells = vec![power(power(name("x"))), name("x")];
    let table = node(NodeKind::Table(Table::new(1, cells)?));
    Some(vec![
        ("The constant", name("pi"), ""),
        (
            "Line of a fraction",
            node(NodeKind::Fraction {
                numerator: name("x"),
                denominator: name("x"),
            }),
            "x",
        ),
        ("Root", node(NodeKind::SquareRoot(power(name("x")))), "x"),
        ("Brackets", pair(power(power(name("x")))), "x"),
        (
            "Brace",
            row(vec![sign(Operator::opening(Symbol::LeftBrace)), table]),
            "x",
        ),
        ("Hole", node(NodeKind::Hole(HoleKind::MissingOperand)), ""),
        (
            "Ellipsis",
            node(NodeKind::Ellipsis(Ellipsis::new(1, Elided::Terms))),
            "",
        ),
        ("Error mark", node(NodeKind::ErrorMark(name("x"))), "x"),
        ("Badge", node(NodeKind::Badge("text".into())), ""),
        // The page writes `h` for the number of the character.
        ("Any other", node(NodeKind::Text("\u{e9}".into())), "e9"),
    ])
}

#[test]
fn the_parts_are_those_that_the_architecture_page_lists() {
    let listed = listed(&section("Character grid"), "| Part | Unicode | ASCII |\n");
    let parts = parts().unwrap();
    assert_eq!(listed.len(), parts.len());
    for (cells, (start, node, beside)) in listed.iter().zip(parts) {
        assert!(cells[0].starts_with(start), "{start}: {cells:?}");
        let tree = PresentationTree::new(node);
        for (charset, cell) in [(Charset::Unicode, &cells[1]), (Charset::Ascii, &cells[2])] {
            // The characters between code marks, and those of the drawing.
            let marked = cell.split('`').skip(1).step_by(2);
            let mut expected: BTreeSet<char> = marked.flat_map(str::chars).collect();
            if start == "Any other" {
                assert!(expected.remove(&'h'), "{cell}");
            }
            let grid = CharacterGrid::draw(&tree, charset, 80, 40).unwrap();
            let drawn: BTreeSet<char> = grid
                .rows()
                .iter()
                .flat_map(|row| row.chars())
                .filter(|&c| c != ' ' && !beside.contains(c))
                .collect();
            assert_eq!(drawn, expected, "{start}: {charset:?}");
        }
    }
}

#[test]
fn the_deepest_tree_is_drawn_in_a_thread_with_a_stack_of_one_megabyte() {
    type Around = fn(Node) -> NodeKind;
    let nested = |around: Around| {
        (1..MAX_LEVELS).try_fold(name("x"), |inside, _| {
            Node::new(around(inside), Origin::Frame)
        })
    };
    // Rows in rows take no more space, and every other kind is soon too large.
    let shapes: [(Around, Option<&str>); 4] = [
        (|inside| NodeKind::Row(vec![inside]), Some("x")),
        (NodeKind::SquareRoot, None),
        (NodeKind::ErrorMark, None),
        (
            |denominator| NodeKind::Fraction {
                numerator: number("1"),
                denominator,
            },
            None,
        ),
    ];
    for (around, expected) in shapes {
        let deepest = PresentationTree::new(nested(around).unwrap());
        assert_eq!(deepest.root().levels(), MAX_LEVELS);
        let work = move || {
            let grid = CharacterGrid::draw(&deepest, Charset::Ascii, 80, 40)?;
            Some(grid.rows().concat())
        };
        let small = thread::Builder::new().stack_size(1024 * 1024);
        let drawn = small.spawn(work).unwrap().join().unwrap();
        assert_eq!(drawn.as_deref(), expected);
    }
}
