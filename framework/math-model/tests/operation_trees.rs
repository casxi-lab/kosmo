//! The operation trees of lines: a table of use cases, written by hand; what
//! happens to its lines while they are typed and when their holes are
//! filled; and the rules for the ranges of the nodes, on every short line.

#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "a helper that cannot read or write a line of the table fails its test"
)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::ops::Range;

use kosmo_math_model::{
    BinaryOp, Completeness, EditBuffer, Fragment, HoleKind, Item, OpId, OpKind, OperationTree,
    Origin, RelationOp, Snapshot, Start, parse,
};

const TABLE: &str = include_str!("data/operation-trees.tsv");

/// The number of lines in the table.
const LINES: usize = 138;

/// The most parts of a line whose ranges are checked, of all lines of so
/// many parts.
const MAX_PARTS: usize = 4;

struct Case {
    start: Start,
    line: &'static str,
    state: &'static str,
    place: &'static str,
    tree: &'static str,
}

fn cases() -> Vec<Case> {
    let mut rows = TABLE.lines();
    assert_eq!(rows.next(), Some("start\tline\tstate\tplace\ttree"));
    rows.map(|row| {
        let cells: Vec<&str> = row.split('\t').collect();
        let &[start, line, state, place, tree] = cells.as_slice() else {
            panic!("{row:?} has not five cells");
        };
        let start = match start {
            "input" => Start::Input,
            "condition" => Start::Condition,
            "binding" => Start::Binding,
            "set" => Start::RealSet,
            "field" => Start::NumberField,
            "element" => Start::FieldElement,
            other => panic!("{other:?} is no start symbol"),
        };
        Case {
            start,
            line,
            state,
            place,
            tree,
        }
    })
    .collect()
}

/// The line typed one character at a time.
fn typed(line: &str) -> Snapshot {
    let mut buffer = EditBuffer::new();
    for c in line.chars() {
        buffer.insert_char(c).unwrap();
    }
    buffer.snapshot()
}

fn text(line: &Snapshot, range: Range<usize>) -> String {
    let characters = line.items()[range].iter().map(|item| match item {
        Item::Char(c) => *c,
        other => panic!("{other:?} is no character"),
    });
    characters.collect()
}

fn range(tree: &OperationTree, node: OpId) -> Range<usize> {
    match tree.origin(node) {
        Origin::Fragment(fragment) => fragment.range(),
        other => panic!("a node of a line comes from {other:?}"),
    }
}

/// The state and the place as the table writes them.
fn problem(completeness: &Completeness) -> (&'static str, String) {
    match completeness {
        Completeness::Complete => ("complete", "-".to_string()),
        Completeness::Incomplete(holes) => {
            let holes: Vec<String> = holes
                .iter()
                .map(|hole| format!("{:?}@{}", hole.kind, hole.position.index))
                .collect();
            ("incomplete", holes.join(" "))
        }
        Completeness::Invalid(invalid) => {
            let range = invalid.fragment.range();
            (
                "invalid",
                format!("{:?}@{}..{}", invalid.kind, range.start, range.end),
            )
        }
    }
}

/// The tree as the table writes it.
fn written(line: &Snapshot, tree: &OperationTree) -> String {
    let mut out = String::new();
    write_node(line, tree, tree.root(), &mut out);
    for &leaf in tree.unread() {
        let range = range(tree, leaf);
        write!(out, " ?{}..{}", range.start, range.end).unwrap();
    }
    out
}

fn write_node(line: &Snapshot, tree: &OperationTree, node: OpId, out: &mut String) {
    let children = tree.children(node);
    let head = match tree.kind(node) {
        OpKind::Number => return out.push_str(&text(line, range(tree, node))),
        OpKind::Name => return out.push_str(tree.name(node).unwrap()),
        OpKind::Invalid => return out.push('?'),
        OpKind::Missing if children.is_empty() => return out.push('_'),
        OpKind::Call => {
            out.push_str(tree.name(node).unwrap());
            out.push('[');
            for (index, &child) in children.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                write_node(line, tree, child, out);
            }
            return out.push(']');
        }
        OpKind::Binding => format!("= {}", tree.name(node).unwrap_or("_")),
        OpKind::Missing => "_".to_string(),
        OpKind::Group => "group".to_string(),
        OpKind::Negate | OpKind::Binary(BinaryOp::Subtract) => "-".to_string(),
        OpKind::Binary(BinaryOp::Add) => "+".to_string(),
        OpKind::Binary(BinaryOp::Multiply) => "*".to_string(),
        OpKind::Binary(BinaryOp::Divide) => "/".to_string(),
        OpKind::Binary(BinaryOp::Power) => "^".to_string(),
        OpKind::Relation(RelationOp::Equal) => "==".to_string(),
        OpKind::Relation(RelationOp::NotEqual) => "!=".to_string(),
        OpKind::Relation(RelationOp::Less) => "<".to_string(),
        OpKind::Relation(RelationOp::LessOrEqual) => "<=".to_string(),
        OpKind::Relation(RelationOp::Greater) => ">".to_string(),
        OpKind::Relation(RelationOp::GreaterOrEqual) => ">=".to_string(),
        other => panic!("the table has no writing for {other:?}"),
    };
    write!(out, "({head}").unwrap();
    for &child in children {
        out.push(' ');
        write_node(line, tree, child, out);
    }
    out.push(')');
}

#[test]
fn every_line_of_the_table_reads_as_it_says() {
    let cases = cases();
    assert_eq!(cases.len(), LINES);
    for case in cases {
        let line = typed(case.line);
        let tree = parse(&line.content(), case.start);
        let (state, place) = problem(&tree.completeness());
        let read = (state, place.as_str(), written(&line, &tree));
        assert_eq!(
            read,
            (case.state, case.place, case.tree.to_string()),
            "{:?} from {:?}",
            case.line,
            case.start
        );
    }
}

/// The table has a complete line for each function and constant that kosmo
/// knows and for each comparison, and for each start symbol a complete line
/// and one that is not.
#[test]
fn the_table_covers_the_grammar() {
    let complete: Vec<Case> = cases()
        .into_iter()
        .filter(|case| case.state == "complete")
        .collect();
    let calls: BTreeSet<&str> = complete
        .iter()
        .flat_map(|case| {
            let tree = case.tree;
            tree.match_indices('[').map(move |(at, _)| &tree[..at])
        })
        .filter_map(|before| before.rsplit([' ', '(', '[']).next())
        .collect();
    for call in [
        "sin",
        "cos",
        "tan",
        "asin",
        "acos",
        "atan",
        "exp",
        "log",
        "sqrt",
        "abs",
        "rootn",
        "piecewise",
        "derivative",
        "substitute",
        "root",
        "croot",
        "and",
        "or",
        "not",
    ] {
        assert!(calls.contains(call), "{call}: {calls:?}");
    }
    for constant in ["pi", "i"] {
        assert!(complete.iter().any(|case| case.tree == constant));
    }
    for comparison in ["(== ", "(!= ", "(< ", "(<= ", "(> ", "(>= "] {
        assert!(
            complete.iter().any(|case| case.tree.contains(comparison)),
            "{comparison}"
        );
    }
    for start in [
        Start::Input,
        Start::Condition,
        Start::Binding,
        Start::RealSet,
        Start::NumberField,
        Start::FieldElement,
    ] {
        let has = |state: bool| {
            cases()
                .iter()
                .any(|case| case.start == start && (case.state == "complete") == state)
        };
        assert!(has(true) && has(false), "{start:?}");
    }
}

fn state(line: &str, start: Start) -> Completeness {
    parse(&typed(line).content(), start).completeness()
}

/// A line that is still being typed is not invalid, except for a token of
/// which only the first character is there.
#[test]
fn every_beginning_of_a_complete_line_can_be_finished() {
    let mut beginnings = 0;
    for case in cases() {
        let results = [Start::RealSet, Start::NumberField, Start::FieldElement];
        if case.state != "complete" || results.contains(&case.start) {
            continue;
        }
        for end in 0..case.line.len() {
            let beginning = &case.line[..end];
            if let Completeness::Invalid(invalid) = state(beginning, case.start) {
                assert_eq!(invalid.fragment.range(), end - 1..end, "{beginning:?}");
                assert!(beginning.ends_with(['.', '!', '=']), "{beginning:?}");
            }
            beginnings += 1;
        }
    }
    assert!(beginnings > 500, "{beginnings}");
}

/// What can fill a hole; which of them does follows from its place.
fn fillings(kind: HoleKind) -> &'static [&'static str] {
    match kind {
        HoleKind::EmptyLine | HoleKind::MissingOperand => &["1", "z", "z > 0", "z = 1"],
        HoleKind::MissingOperator => &["*"],
        // The last one goes on with a name that a binding has already.
        HoleKind::MissingRelation => &["> 1", "= 1", "1 = 1"],
        HoleKind::MissingArgument => &[", 1", ", z", ", z > 0", ", z = 1"],
        HoleKind::MissingRightBracket => &[")"],
        other => panic!("nothing fills {other:?}"),
    }
}

/// Filling the holes from the last to the first takes them away one at a
/// time, until the line is complete.
#[test]
fn filling_every_hole_completes_the_line() {
    let kinds = |line: &str, start| match state(line, start) {
        Completeness::Complete => Some(Vec::new()),
        Completeness::Incomplete(holes) => Some(holes.iter().map(|hole| hole.kind).collect()),
        Completeness::Invalid(_) => None,
    };
    let mut incomplete = 0;
    for case in cases() {
        let mut line = case.line.to_string();
        incomplete += usize::from(case.state == "incomplete");
        while let Completeness::Incomplete(holes) = state(&line, case.start) {
            let (last, rest) = holes.split_last().unwrap();
            let rest: Vec<HoleKind> = rest.iter().map(|hole| hole.kind).collect();
            let filled = fillings(last.kind).iter().find_map(|filling| {
                let mut filled = line.clone();
                filled.insert_str(last.position.index, filling);
                (kinds(&filled, case.start).as_ref() == Some(&rest)).then_some(filled)
            });
            line = filled.unwrap_or_else(|| panic!("nothing fills {last:?} of {line:?}"));
        }
    }
    assert!(incomplete > 25, "{incomplete}");
}

/// Checks the ranges of a tree: every item other than a space belongs to
/// exactly one leaf, name, sign, bracket, comma or character outside the
/// tree; the children of a node lie in it, in order and apart; and a child
/// comes before its parent.
fn check_ranges(line: &Snapshot, tree: &OperationTree) {
    let mut owners = vec![0usize; line.items().len()];
    let mut own = |range: Range<usize>| {
        for owner in &mut owners[range] {
            *owner += 1;
        }
    };
    let mut open = vec![tree.root()];
    while let Some(node) = open.pop() {
        let whole = range(tree, node);
        let children = tree.children(node);
        let mut parts: Vec<Range<usize>> = Vec::new();
        if children.is_empty() && tree.kind(node) != OpKind::Call {
            parts.push(whole.clone());
        } else if let Some(name) = tree.name(node) {
            parts.push(whole.start..whole.start + name.len());
        }
        let brackets = tree.brackets(node);
        parts.extend(tree.sign(node).map(Fragment::range));
        parts.extend(brackets.map(|brackets| brackets.left.range()));
        parts.extend(
            brackets
                .and_then(|brackets| brackets.right)
                .map(Fragment::range),
        );
        parts.extend(tree.commas(node).iter().map(|comma| comma.range()));
        parts.iter().cloned().for_each(&mut own);
        let mut end = whole.start;
        for &child in children {
            let part = range(tree, child);
            assert!(end <= part.start && part.end <= whole.end, "{whole:?}");
            assert!(child < node);
            end = part.end;
            parts.push(part);
            open.push(child);
        }
        // The range is no wider than its parts.
        assert_eq!(parts.iter().map(|part| part.start).min(), Some(whole.start));
        assert_eq!(parts.iter().map(|part| part.end).max(), Some(whole.end));
    }
    for &leaf in tree.unread() {
        own(range(tree, leaf));
    }
    for (owner, item) in owners.iter().zip(line.items()) {
        assert_eq!(*owner, usize::from(*item != Item::Char(' ')));
    }
}

#[test]
fn every_item_belongs_to_one_part_of_the_tree() {
    for case in cases() {
        let line = typed(case.line);
        check_ranges(&line, &parse(&line.content(), case.start));
    }
    // Every sequence of at most `MAX_PARTS` of these parts.
    let parts = [
        "x",
        "2",
        "1.2.3",
        "+",
        "-",
        "^",
        "(",
        ")",
        ",",
        "=",
        ">",
        "!",
        " ",
        "true",
        "f(",
        "rootn(",
        "and(",
        "substitute(",
        "reals(",
    ];
    let mut lines = vec![String::new()];
    let mut from = 0;
    for _ in 0..MAX_PARTS {
        let to = lines.len();
        for index in from..to {
            for part in parts {
                lines.push(format!("{}{part}", lines[index]));
            }
        }
        from = to;
    }
    assert_eq!(lines.len(), 1 + 19 + 361 + 6_859 + 130_321);
    for text in lines {
        let mut buffer = EditBuffer::new();
        buffer.insert_text(&text).unwrap();
        let line = buffer.snapshot();
        for start in [
            Start::Input,
            Start::Condition,
            Start::Binding,
            Start::RealSet,
        ] {
            check_ranges(&line, &parse(&line.content(), start));
        }
    }
}
