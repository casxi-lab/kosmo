use super::*;
use crate::{Start, test_notation};

/// The selection of `line`, in the notation of `test_notation`, as the place of
/// an error, or its cursor when nothing is selected.
fn place_in(line: &test_notation::Written) -> Place {
    let cursor = line.cursor.unwrap();
    let Some(anchor) = line.anchor else {
        return Place::Position(cursor);
    };
    let (one, other) = (anchor.index, cursor.index);
    Place::Fragment(Fragment::between(cursor.block, one, other))
}

/// Every mark in the subtree of `node`, by what it is around: the name of its
/// kind, the items that it shows and its text.
fn marks(node: &Node, found: &mut Vec<String>) {
    if let NodeKind::ErrorMark(inside) = node.kind() {
        assert_eq!(node.origin(), Origin::Frame);
        let source = match inside.origin() {
            Origin::Fragment(items) => {
                format!("{}:{}..{}", items.block().get(), items.start(), items.end())
            }
            Origin::Template(id) => format!("t{}", id.get()),
            Origin::Frame => "none".to_owned(),
        };
        found.push(format!(
            "{} {source} {}",
            inside.kind().name(),
            inside.linear_text()
        ));
    }
    for child in node.children() {
        marks(child, found);
    }
}

/// `tree` without its marks and the rows that only they are around.
fn unmarked(node: &Node, original: &Node) -> bool {
    let inside = match node.kind() {
        NodeKind::ErrorMark(inside) => inside,
        _ => node,
    };
    let mut bare: Vec<&Node> = Vec::new();
    for child in inside.children() {
        match child.kind() {
            NodeKind::ErrorMark(row) if original.children().all(|own| own != row) => {
                bare.extend(row.children());
            }
            _ => bare.push(child),
        }
    }
    let own: Vec<&Node> = original.children().collect();
    inside.origin() == original.origin()
        && inside.kind().name() == original.kind().name()
        && bare.len() == own.len()
        && bare
            .iter()
            .zip(own)
            .all(|(one, other)| unmarked(one, other))
}

/// Marks each line at its selection or its cursor and checks what is marked, and
/// that everything else is as it was.
fn check(start: Start, lines: &[(&str, &str)]) {
    for &(line, expected) in lines {
        let written = test_notation::read(line);
        let tree = PresentationTree::of_structure(&written.items(), start).unwrap();
        let marked = tree.marked(place_in(&written)).unwrap();
        let mut found = Vec::new();
        marks(marked.root(), &mut found);
        assert_eq!(found, [expected], "{line}");
        assert!(unmarked(marked.root(), tree.root()), "{line}");
        assert_eq!(marked.linear_text(), tree.linear_text(), "{line}");
    }
}

#[test]
fn a_fragment_is_marked_by_the_smallest_part_that_shows_it() {
    check(
        Start::Input,
        &[
            ("{x|#{1|0}@}", "Fraction t4 1/0"),
            ("{sqrt:#{1|0}@}", "Fraction t3 1/0"),
            ("{piecewise:#{1|0}@ > 1|1|2}", "Fraction t5 1/0"),
            ("{rootn:8|#{1|0}@}", "Fraction t4 1/0"),
            ("2+#{rootn:8|0}@", "NthRoot t1 rootn(8, 0)"),
            // The brackets that are only drawn around a base are not marked.
            ("#{1|0}@[2]", "Fraction t1 1/0"),
            ("#{sqrt:x}@[2]", "SquareRoot t1 sqrt(x)"),
            // The item of a superscript stands for its base too.
            ("2+x#[2]@", "Superscript t1 x^2"),
            ("x#[2]@[3]", "Superscript t1 x^2"),
            ("x[2]#[3]@", "Superscript t3 (x^2)^3"),
            // An absolute value and a piecewise value are rows themselves.
            ("1+#{abs:x}@", "Row t1 abs(x)"),
            ("#{piecewise:x > 0|1|2}@*2", "Row t1 piecewise(x > 0, 1, 2)"),
            ("1+{abs:#undefined@}", "Identifier 2:0..9 undefined"),
            // One sign.
            ("{sqrt:4#,@1}", "Operator 2:1..2 ,"),
            ("{piecewise:true|x #>@ 0|1}", "Operator 3:2..3 >"),
            ("1+#)@", "Operator 0:2..3 )"),
            // Several nodes of a row are marked as a row of their own.
            ("2*(#1+x@)", "Row 0:3..6 1 + x"),
            ("sin(#x, y@)", "Row 0:4..8 x, y"),
            ("1+2#*x@+3", "Row 0:3..5 *x"),
            // A pair of brackets, and all of a slot.
            ("2*#(1+x)@", "Row 0:2..7 (1 + x)"),
            ("2{1|#x+1@}", "Row 3:0..3 x + 1"),
            // A part of a token marks the token.
            ("12#3@4+1", "Number 0:0..4 1234"),
            ("12#34+@1", "Row 0:0..5 1234 +"),
            // All of the line.
            ("#1+x@", "Row 0:0..3 1 + x"),
        ],
    );
}

#[test]
fn a_position_marks_what_stands_after_it_and_at_the_end_what_stands_before_it() {
    check(
        Start::Input,
        &[
            ("1@+x", "Operator 0:1..2 +"),
            ("1+@x", "Identifier 0:2..3 x"),
            ("1+x@", "Identifier 0:2..3 x"),
            ("12@34", "Number 0:0..4 1234"),
            ("2+@{1|2}", "Fraction t1 1/2"),
            ("{1|2@}+x", "Number 3:0..1 2"),
            ("{@1|2}+x", "Number 2:0..1 1"),
            // Nothing stands in an empty slot.
            ("{1|@}+x", "Row 0:0..3 1/\u{25a1} + x"),
            ("@", "Hole 0:0..0 \u{25a1}"),
        ],
    );
}

#[test]
fn the_whole_line_and_a_place_that_is_not_there_mark_everything() {
    let written = test_notation::read("{sqrt:x}");
    let tree = PresentationTree::of_structure(&written.items(), Start::Input).unwrap();
    let elsewhere = NodeId::new(99);
    let far = Fragment::between(elsewhere, 0, 1);
    let position = Position {
        block: elsewhere,
        index: 0,
    };
    for place in [
        Place::Line,
        Place::Fragment(far),
        Place::Position(position),
        Place::Fragment(Fragment::between(NodeId::ROOT, 0, 7)),
    ] {
        let mut found = Vec::new();
        marks(tree.marked(place).unwrap().root(), &mut found);
        assert_eq!(found, ["Row 0:0..1 sqrt(x)"], "{place:?}");
    }
    // All items of a line are the line, without another row around them.
    let sum = test_notation::read("1+x");
    let tree = PresentationTree::of_structure(&sum.items(), Start::Input).unwrap();
    let all = Place::Fragment(Fragment::between(NodeId::ROOT, 0, 3));
    assert_eq!(tree.marked(all), tree.marked(Place::Line));
}

/// Every item of every formula of the table of cases, marked alone.
#[test]
fn every_item_of_a_formula_can_be_marked() {
    let mut count = 0;
    for formula in test_notation::formulas().chain(test_notation::results()) {
        let written = test_notation::read(formula);
        let Some(tree) = PresentationTree::of_structure(&written.items(), Start::Input) else {
            continue;
        };
        let content = written.structure.content();
        for position in content.positions() {
            let items = content.block(position.block).unwrap();
            if position.index == items.len() {
                continue;
            }
            let item = Fragment::between(position.block, position.index, position.index + 1);
            let marked = tree.marked(Place::Fragment(item)).unwrap();
            let mut found = Vec::new();
            marks(marked.root(), &mut found);
            assert_eq!(found.len(), 1, "{formula}: {position:?}");
            assert!(
                unmarked(marked.root(), tree.root()),
                "{formula}: {position:?}"
            );
            // The same as the position before it.
            assert_eq!(
                tree.marked(Place::Position(position)),
                Some(marked),
                "{formula}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 5_923);
}

#[test]
fn a_mark_that_makes_a_tree_too_deep_is_not_made() {
    let mut node = Node::new(NodeKind::Number("1".into()), Origin::Frame).unwrap();
    while node.levels() < super::super::MAX_LEVELS {
        node = Node::new(NodeKind::SquareRoot(node), Origin::Frame).unwrap();
    }
    assert_eq!(PresentationTree::new(node).marked(Place::Line), None);
}
