use std::collections::BTreeMap;

use super::*;
use crate::presentation::{Bounds, DisplayBlock, NodeKind, Opened};
use crate::{EditBuffer, Start, TemplateKind};

/// The tree of the text `text` of a value, with its block.
fn read(text: &str) -> (DisplayBlock, PresentationTree) {
    let block = DisplayBlock::new(text).unwrap();
    let tree = PresentationTree::of_line(&block.items(), Start::Input);
    (block, tree)
}

/// What the parts `parts` show of `block`.
fn shown<'a>(block: &'a DisplayBlock, parts: &[Origin]) -> Vec<&'a str> {
    let text = |part: &Origin| match part {
        Origin::Fragment(range) => block.text_of(*range).unwrap(),
        other => panic!("{other:?}"),
    };
    parts.iter().map(text).collect()
}

/// How often going through `tree` from the outermost parts, into each part and
/// back, comes to each part.
fn visits(tree: &PresentationTree) -> Vec<(Origin, usize)> {
    let mut visits: Vec<(Origin, usize)> = Vec::new();
    let mut waiting: Vec<(Origin, Option<Origin>)> = Vec::new();
    waiting.extend(tree.outermost_parts().into_iter().map(|part| (part, None)));
    while let Some((part, outside)) = waiting.pop() {
        assert_eq!(tree.part_outside(part), outside);
        match visits.iter_mut().find(|(known, _)| *known == part) {
            Some((_, count)) => *count += 1,
            None => visits.push((part, 1)),
        }
        let inside = tree.parts_inside(part);
        waiting.extend(inside.into_iter().map(|inner| (inner, Some(part))));
    }
    visits
}

/// Asserts that going through `tree` comes to every source of a node once.
fn assert_each_once(tree: &PresentationTree) {
    let visits = visits(tree);
    assert!(visits.iter().all(|(_, count)| *count == 1), "{visits:?}");
    let mut nodes = vec![tree.root()];
    let mut sources = 0;
    let mut seen: Vec<Origin> = Vec::new();
    while let Some(node) = nodes.pop() {
        nodes.extend(node.children());
        let own = node.origin();
        if own != Origin::Frame && !seen.contains(&own) {
            seen.push(own);
            sources += 1;
            assert!(visits.iter().any(|(part, _)| *part == own), "{own:?}");
        }
    }
    assert_eq!(visits.len(), sources);
}

#[test]
fn the_parts_of_a_formula_are_what_its_nodes_show() {
    let (block, tree) = read("(1 + x)/abs(y) - root(x^2, 0)");
    let whole = tree.outermost_parts();
    assert_eq!(shown(&block, &whole), [block.text()]);
    let terms = tree.parts_inside(whole[0]);
    let expected = ["(1 + x)/abs(y)", "-", "root(x^2, 0)"];
    assert_eq!(shown(&block, &terms), expected);
    // The brackets of a numerator are not drawn, and belong to it.
    let sides = tree.parts_inside(terms[0]);
    assert_eq!(shown(&block, &sides), ["(1 + x)", "abs(y)"]);
    let sum = tree.parts_inside(sides[0]);
    assert_eq!(shown(&block, &sum), ["1", "+", "x"]);
    // The bars have no source, so the name is directly inside.
    let y = tree.parts_inside(sides[1]);
    assert_eq!(shown(&block, &y), ["y"]);
    assert_eq!(tree.parts_inside(y[0]), []);
    assert_each_once(&tree);
}

#[test]
fn a_piecewise_value_has_its_cells_as_parts_row_by_row() {
    let (block, tree) = read("piecewise(x > 0, x + y, 1)");
    let whole = tree.outermost_parts();
    let cells = tree.parts_inside(whole[0]);
    // The value of a case comes before its condition, and the word `otherwise`
    // is no part.
    assert_eq!(shown(&block, &cells), ["x + y", "x > 0", "1"]);
    assert_each_once(&tree);
}

#[test]
fn nodes_that_show_the_same_are_one_part() {
    // A row and the sign in it show the item 0, beside the hole of the operand.
    let mut line = EditBuffer::new();
    line.insert_char('-').unwrap();
    // A fraction with two holes, one in each slot.
    let mut fraction = EditBuffer::new();
    fraction.insert_template(TemplateKind::Fraction).unwrap();
    for (line, parts) in [(line, 2), (fraction, 4)] {
        let snapshot = line.snapshot();
        let tree = PresentationTree::of_structure(&snapshot.content(), Start::Input).unwrap();
        assert_each_once(&tree);
        assert_eq!(visits(&tree).len(), parts, "{tree:?}");
    }
}

#[test]
fn a_frame_around_a_formula_is_no_part() {
    let (block, tree) = read("1/2");
    let sign = Node::new(NodeKind::Badge("so".to_owned()), Origin::Frame).unwrap();
    let row = NodeKind::Row(vec![sign, tree.root().clone()]);
    let framed = PresentationTree::new(Node::new(row, Origin::Frame).unwrap());
    let whole = framed.outermost_parts();
    assert_eq!(shown(&block, &whole), ["1/2"]);
    assert_eq!(framed.part_outside(whole[0]), None);
    assert_eq!(framed.parts_inside(Origin::Frame), []);
    assert_eq!(framed.part_outside(Origin::Frame), None);
}

#[test]
fn a_range_has_the_innermost_part_that_shows_it() {
    let (block, tree) = read("1/(x + 12)");
    let around = |range: core::ops::Range<usize>| {
        let range = Fragment::new(block.items().block(), range).unwrap();
        let part = tree.part_around(range)?;
        shown(&block, &[part]).pop()
    };
    assert_eq!(around(0..1), Some("1"));
    assert_eq!(around(3..4), Some("x"));
    // The `x +` alone is no part, and a digit of a number neither.
    assert_eq!(around(3..6), Some("(x + 12)"));
    assert_eq!(around(8..9), Some("12"));
    assert_eq!(around(1..2), Some("1/(x + 12)"));
    assert_eq!(around(9..11), None);
    let other = Fragment::new(crate::NodeId::new(7), 0..1).unwrap();
    assert_eq!(tree.part_around(other), None);
}

#[test]
fn a_mark_is_the_part_around_what_it_leaves_out() {
    let terms: Vec<String> = (1..=30).map(|k| format!("x_{k}")).collect();
    let (block, tree) = read(&terms.join(" + "));
    let short = tree.shortened(&Opened::new(), Bounds::SHOWN).unwrap();
    let noted = short.with_notes(|_| "20 terms".to_owned());
    // The mark, its note and the row of both are one part.
    let mark = short.omissions()[0].origin();
    let whole = noted.outermost_parts()[0];
    let inside = noted.parts_inside(whole);
    assert_eq!(inside.iter().filter(|part| **part == mark).count(), 1);
    assert_eq!(noted.parts_inside(mark), []);
    assert_each_once(&noted);
    // A term that is left out is shown by the mark, and one at an end by itself.
    let at = |name: &str| {
        let start = block.text().find(name).unwrap();
        Fragment::new(block.items().block(), start..start + name.len()).unwrap()
    };
    assert_eq!(noted.part_around(at("x_15")), Some(mark));
    let last = noted.part_around(at("x_30")).unwrap();
    assert_eq!(shown(&block, &[last]), ["x_30"]);
    // What the mark stood for is in no part but the whole sum when all is shown.
    let Origin::Fragment(left_out) = mark else {
        panic!("{mark:?}");
    };
    assert_eq!(tree.part_around(left_out), Some(whole));
}

#[test]
fn every_part_of_many_formulas_is_reached_once() {
    let mut counts = BTreeMap::new();
    for text in [
        "x",
        "-2/3",
        "2*x*y",
        "sqrt(1 + sqrt(x))/rootn(y, 3)",
        "((x + 1))^2^3",
        "z*(-1 + x)^(-1)*(x + y)",
        "piecewise(and(x > 0, y < 1), piecewise(x > 1, 1, 2), 3)",
        "root(-2 + x^2, 0)",
        "not reads",
    ] {
        let (_, tree) = read(text);
        assert_each_once(&tree);
        counts.insert(text, visits(&tree).len());
    }
    assert_eq!(counts["x"], 1);
    // The fraction, `-2` with its sign and number, and `3`.
    assert_eq!(counts["-2/3"], 5);
    assert_eq!(counts["not reads"], 1);
    // The inner piecewise value is a part with its own cells.
    assert!(counts["piecewise(and(x > 0, y < 1), piecewise(x > 1, 1, 2), 3)"] > 15);
}
