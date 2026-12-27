use kosmo_math_layout::{MathSizes, layout};
use kosmo_math_model::display::{Answer, Content, ValueKind};
use kosmo_math_model::number_format::NumberNotation;
use kosmo_math_model::presentation::{DisplayBlock, Node, NodeKind, Operator, Symbol};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Fragment, Start};
use kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};

use super::*;
use crate::metrics::FontMetrics;

#[path = "../../tests/support/formulas.rs"]
#[allow(dead_code, reason = "the lines of the formulas are not read here")]
mod formulas;

const ROLE: ResultRole = ResultRole::Value(ValueKind::Term);

/// Where the formula of [`parts`] stands.
const AT: Point = Point::new(Fx::from_units(640), Fx::from_units(320));

/// The formula `tree` in one line with nothing selected in it, or with what
/// `reading` has selected.
fn parts(tree: &PresentationTree, reading: &ResultReading) -> LaidParts {
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let mut metrics = FontMetrics(fonts.math());
    let sizes = MathSizes::new([1_024, 737, 594].map(Fx::from_units));
    let boxes = layout(tree, sizes, &mut metrics, None).unwrap();
    let part = LaidPart {
        role: ROLE,
        shown: ShownPart::Formula {
            tree: tree.clone(),
            marks: Vec::new(),
            boxes: Box::new(boxes),
            at: AT,
        },
    };
    LaidParts::new(vec![part], reading, Vec::new())
}

fn boxes(parts: &LaidParts) -> &MathBoxes {
    parts.parts[0].boxes().unwrap()
}

/// Goes from `origin` into each part and back, and adds where it comes to
/// `visits`.
fn walk(parts: &LaidParts, origin: Origin, visits: &mut Vec<Origin>) {
    visits.push(origin);
    let go = |from, step| parts.beside(0, from, step).map(|(_, to)| to);
    let mut before = None;
    let mut inner = go(origin, ReadingStep::Inner);
    while let Some(part) = inner {
        assert_eq!(go(part, ReadingStep::Outer), Some(origin));
        assert_eq!(go(part, ReadingStep::Previous), before);
        walk(parts, part, visits);
        before = inner;
        inner = go(part, ReadingStep::Next);
    }
}

/// Every source that a node of `tree` has, with the first node that has it.
fn sources(tree: &PresentationTree) -> Vec<(Origin, Node)> {
    let mut sources: Vec<(Origin, Node)> = Vec::new();
    let mut waiting = vec![tree.root().clone()];
    while let Some(node) = waiting.pop() {
        let own = node.origin();
        if own != Origin::Frame && sources.iter().all(|(known, _)| *known != own) {
            sources.push((own, node.clone()));
        }
        waiting.extend(node.children().cloned());
    }
    sources
}

/// How many sources more than one node of `tree` has.
fn shared(tree: &PresentationTree) -> usize {
    let mut origins = Vec::new();
    let mut waiting = vec![tree.root()];
    while let Some(node) = waiting.pop() {
        origins.push(node.origin());
        waiting.extend(node.children());
    }
    let times = |own| origins.iter().filter(|origin| **origin == own).count();
    let sources = sources(tree).into_iter();
    sources.filter(|(own, _)| times(*own) > 1).count()
}

#[test]
fn the_steps_reach_each_part_that_is_drawn_of_the_48_formulas_once() {
    let mut passed_over = Vec::new();
    let mut together = Vec::new();
    let mut reached = 0;
    for formula in &formulas::FORMULAS {
        let tree = PresentationTree::new((formula.tree)());
        let parts = parts(&tree, &ResultReading::new());
        let mut visits = Vec::new();
        let first = tree.outermost_parts()[0];
        assert_eq!(parts.beside(0, first, ReadingStep::Previous), None);
        assert_eq!(parts.beside(0, first, ReadingStep::Outer), None);
        let mut outermost = Some((0, first));
        while let Some((_, origin)) = outermost {
            walk(&parts, origin, &mut visits);
            outermost = parts.beside(0, origin, ReadingStep::Next);
        }
        for (origin, node) in sources(&tree) {
            let times = visits.iter().filter(|visited| **visited == origin).count();
            let rects = boxes(&parts).boxes_of(&origin);
            assert!(!rects.is_empty(), "{}: {origin:?}", formula.name);
            // The ground is behind these boxes, where the formula stands.
            let moved = |rect: &Rect| {
                let origin = rect.origin().translated(AT.x, AT.y).unwrap();
                Rect::new(origin, rect.size())
            };
            let expected: Vec<Rect> = rects.iter().map(moved).collect();
            assert_eq!(parts.parts[0].ground(origin), expected, "{}", formula.name);
            let is_drawn = rects.iter().any(|rect| rect.size().width() > Fx::ZERO);
            assert_eq!(times, usize::from(is_drawn), "{}: {node:?}", formula.name);
            if !is_drawn {
                passed_over.push((formula.name, node.kind().clone()));
            }
        }
        reached += visits.len();
        let shared = shared(&tree);
        if shared > 0 {
            together.push((formula.name, shared));
        }
    }
    assert_eq!(formulas::FORMULAS.len(), 48);
    // The signs of products that are written side by side, and typed spaces.
    let product = || NodeKind::Operator(Operator::infix(Symbol::InvisibleTimes));
    let space = || NodeKind::Text(" ".to_owned());
    assert_eq!(
        passed_over,
        [
            ("upright-factor", product()),
            ("upright-factor", product()),
            ("typed-line", space()),
            ("typed-line", space()),
        ]
    );
    // Several nodes with one source are one part, which is reached once. In the 48
    // formulas these are only the two holes at the end of `(x + `: a missing operand
    // and a missing bracket.
    assert_eq!(together, [("unclosed-bracket", 1)]);
    assert_eq!(reached, 360);
}

/// The tree of `text`, and the range of the first `part` in it.
fn read(text: &str, part: &str) -> (PresentationTree, ResultRange) {
    let block = DisplayBlock::new(text).unwrap();
    let tree = PresentationTree::of_line(&block.items(), Start::Input);
    let start = text.find(part).unwrap();
    let fragment = Fragment::new(block.items().block(), start..start + part.len()).unwrap();
    let role = ROLE;
    (tree, ResultRange { role, fragment })
}

/// `tree` with the node that shows `range` written as the number `digits`.
fn rewritten(node: &Node, range: ResultRange, digits: &str) -> Node {
    let origin = node.origin();
    if origin == Origin::Fragment(range.fragment) {
        return Node::new(NodeKind::Number(digits.to_owned()), origin).unwrap();
    }
    let children = |nodes: &[Node]| -> Vec<Node> {
        nodes
            .iter()
            .map(|node| rewritten(node, range, digits))
            .collect()
    };
    match node.kind() {
        NodeKind::Row(nodes) => Node::new(NodeKind::Row(children(nodes)), origin).unwrap(),
        _ => node.clone(),
    }
}

/// What is selected of `tree` when `reading` has selected something.
fn selected(tree: &PresentationTree, reading: &ResultReading) -> Option<Origin> {
    parts(tree, reading)
        .selected
        .map(|selected| selected.origin)
}

#[test]
fn a_number_that_is_written_another_way_is_selected_as_a_whole() {
    // The whole value is the number, or it is a coefficient in a formula.
    for (text, number) in [("1/3", "1/3"), ("x + 1/3", "1/3")] {
        let (tree, whole) = read(text, number);
        let (_, numerator) = read(text, "1");
        let mut reading = ResultReading::new();
        reading.select(ReadingPlace {
            range: numerator,
            omission: None,
        });
        assert_eq!(
            selected(&tree, &reading),
            Some(Origin::Fragment(numerator.fragment))
        );
        let decimal = PresentationTree::new(rewritten(tree.root(), whole, "0.333"));
        assert_ne!(decimal, tree);
        assert_eq!(
            selected(&decimal, &reading),
            Some(Origin::Fragment(whole.fragment)),
            "{text}"
        );
        // Nothing is inside it, and a step goes on from the whole number.
        let shown = parts(&decimal, &reading);
        assert_eq!(shown.step(ReadingStep::Inner), None);
        let next = shown.step(ReadingStep::Previous).map(|place| place.range);
        assert_eq!(next, (text != number).then(|| read(text, "+").1));
        // The way back to the fraction does not lead back to the numerator.
        for tree in [&decimal, &tree] {
            reading.settle(reading.part(), whole.role, tree, &[]);
            assert_eq!(reading.selected(), Some(whole));
        }
        assert_eq!(
            selected(&tree, &reading),
            Some(Origin::Fragment(whole.fragment)),
            "{text}"
        );
    }
}

#[test]
fn a_mark_that_the_view_cannot_open_opens_no_other_one() {
    // A sum of 41 terms, the last of them a product of 30 factors.
    let sum = format!("{} + {}", ["x"; 40].join(" + "), ["a"; 30].join("*"));
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Value(sum),
    };
    let mut reading = ResultReading::new();
    assert!(reading.step(&item, OmissionStep::Next));
    assert!(reading.step(&item, OmissionStep::More));
    let before = reading.clone();
    let mark = ReadingPlace {
        range: reading.selected().unwrap(),
        omission: reading.omission(),
    };
    // Now the sum is open, and only the product has a place. A view without room for
    // that draws the mark of the sum all the same, and gives it for a step to it.
    assert!(reading.step(&item, OmissionStep::More));
    let rest = reading.omissions(&item);
    assert_eq!(rest.len(), 1);
    assert_ne!(Some(rest[0].id()), mark.omission);
    reading.select(mark);
    assert!(reading.step(&item, OmissionStep::More));
    assert_eq!(reading.omissions(&item), rest);
    let selected = |reading: &ResultReading| (reading.selected(), reading.omission());
    assert_eq!(selected(&reading), (Some(mark.range), mark.omission));
    // One step takes back what was too much, and the mark opens again.
    assert!(reading.step(&item, OmissionStep::Less));
    assert_eq!(reading.omissions(&item), before.omissions(&item));
    assert_eq!(selected(&reading), selected(&before));
}

#[test]
fn a_mark_of_many_levels_opens_to_a_part_and_closes_to_the_mark() {
    // Of 17 roots the mark leaves the inner ones out, which are one part.
    let roots = format!("{}x{}", "sqrt(".repeat(17), ")".repeat(17));
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Value(format!("{} + {roots}", ["x"; 41].join(" + "))),
    };
    let left_out = |reading: &ResultReading| -> Vec<usize> {
        let omissions = reading.omissions(&item);
        omissions.iter().map(Omission::count).collect()
    };
    let mut reading = ResultReading::new();
    assert!(reading.step(&item, OmissionStep::Previous));
    let (range, mark) = (reading.selected(), reading.omission());
    assert!(range.is_some() && mark.is_some());
    let closed = left_out(&reading);
    assert_eq!(closed.len(), 2);
    // Each step brings it into view, and the other place stays as it is.
    for (step, omission, rest) in [
        (OmissionStep::More, None, &closed[..1]),
        (OmissionStep::Less, mark, &closed[..]),
        (OmissionStep::More, None, &closed[..1]),
    ] {
        let turn = reading.turn();
        assert!(reading.step(&item, step));
        assert_eq!((reading.selected(), reading.omission()), (range, omission));
        assert_eq!(left_out(&reading), rest);
        assert_eq!(reading.turn(), turn + 1);
    }
}

#[test]
fn a_range_that_is_no_part_selects_the_smallest_part_around_it() {
    let (tree, range) = read("(x + 12)*y", "+ 1");
    let mut reading = ResultReading::new();
    reading.select(ReadingPlace {
        range,
        omission: None,
    });
    let (_, sum) = read("(x + 12)*y", "(x + 12)");
    assert_eq!(
        selected(&tree, &reading),
        Some(Origin::Fragment(sum.fragment))
    );
    // Nothing of another part of the result is selected here.
    reading.select(ReadingPlace {
        range: ResultRange {
            role: ResultRole::Condition,
            ..range
        },
        omission: None,
    });
    assert_eq!(selected(&tree, &reading), None);
    assert_eq!(parts(&tree, &reading).step(ReadingStep::Next), None);
}

#[test]
fn a_selection_in_another_result_is_another_turn() {
    // The views compare the turn alone, so it must not come again.
    let (_, range) = read("x + 1", "x");
    let place = ReadingPlace {
        range,
        omission: None,
    };
    let mut reading = ResultReading::new();
    reading.select(place);
    let before = reading.turn();
    reading.clear();
    assert_eq!(reading.selected(), None);
    reading.select(place);
    assert!(reading.turn() > before);
}

/// The views go by the turn alone, so the result scrolls to what is selected only when
/// that is another part in the new notation, or when a mark is selected with it.
#[test]
fn another_notation_is_another_turn_only_for_another_part_or_a_mark() {
    let format = |notation| NumberFormat {
        notation,
        ..NumberFormat::DEFAULT
    };
    let item = |text: &str| DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text.to_string()),
    };
    use NumberNotation::{Decimal, Fraction, Scientific};
    let short = item("22/7");
    let mut reading = ResultReading::new();
    assert!(reading.select_value(&short));
    let before = (reading.selected(), reading.turn());
    for notation in [Decimal, Scientific, Fraction] {
        reading.set_format(Some(&short), format(notation));
        assert_eq!((reading.selected(), reading.turn()), before, "{notation:?}");
    }
    // The mark in the numerator, and then the one in the number.
    let long = item(&format!("1{}1/3", "0".repeat(44)));
    let mut reading = ResultReading::new();
    assert!(reading.step(&long, OmissionStep::Next));
    let turn = reading.turn();
    reading.set_format(Some(&long), format(Decimal));
    assert!(reading.omission().is_some());
    assert_eq!(reading.turn(), turn + 1);
}

/// A condition with more nodes than are shown makes all of the result a text, in which
/// a part of the number stays selected until it is not there.
#[test]
fn another_notation_of_a_number_that_is_shown_as_text_selects_the_whole_of_it() {
    let role = ResultRole::Value(ValueKind::FunctionValue);
    let of = |part| {
        let (_, range) = read("22/7", part);
        ResultRange { role, ..range }
    };
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: "22/7".to_string(),
            condition: Some(format!("{} != 0", vec!["x"; 5_000].join(" + "))),
            assumptions: None,
        }),
    };
    let mut reading = ResultReading::new();
    assert!(
        reading
            .omissions
            .shortened(&item, reading.format())
            .is_none()
    );
    reading.select(ReadingPlace {
        range: of("22"),
        omission: None,
    });
    for notation in [NumberNotation::Decimal, NumberNotation::Fraction] {
        let format = NumberFormat {
            notation,
            ..NumberFormat::DEFAULT
        };
        reading.set_format(Some(&item), format);
        assert_eq!(reading.selected(), Some(of("22/7")), "{notation:?}");
    }
}

#[test]
fn more_lines_than_there_are_rectangles_have_one_behind_those_in_the_middle() {
    let line = |at: i32| {
        let origin = Point::new(Fx::from_units(at % 3), Fx::from_units(10 * at));
        let size = Size::new(Fx::from_units(100 - at), Fx::from_units(8)).unwrap();
        Rect::new(origin, size)
    };
    for count in [0, 1, 31, 32] {
        let lines: Vec<Rect> = (0..count).map(line).collect();
        assert_eq!(bounded(lines.clone()), lines);
    }
    let bounds = bounded((0..40).map(line).collect());
    assert_eq!(bounds.len(), MAX_GROUND_RECTS);
    assert_eq!(bounds[..30], (0..30).map(line).collect::<Vec<_>>());
    assert_eq!(bounds[31], line(39));
    // The lines 30 to 38: from the left end of the leftmost one to the right end of
    // the widest one.
    let middle = Size::new(Fx::from_units(70), Fx::from_units(88)).unwrap();
    let top = Point::new(Fx::ZERO, Fx::from_units(300));
    assert_eq!(bounds[30], Rect::new(top, middle));
}
