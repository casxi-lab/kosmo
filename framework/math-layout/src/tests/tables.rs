//! The boxes of tables, lists of conditions, badges, ellipses and error
//! marks, added up by hand.

use kosmo_math_model::HoleKind;
use kosmo_math_model::presentation::{Elided, Ellipsis};

use super::*;
use crate::{Ink, MathConstant};

fn half() -> Node {
    fraction(number("1"), number("2"))
}

fn hole() -> Node {
    node(NodeKind::Hole(HoleKind::MissingOperand))
}

fn positive(variable: &str) -> Node {
    row(vec![name(variable), infix(Symbol::Greater), number("0")])
}

fn list(conditions: Vec<Node>) -> Node {
    node(NodeKind::ConditionList(conditions))
}

fn badge(text: &str) -> Node {
    node(NodeKind::Badge(text.into()))
}

fn dots() -> Node {
    node(NodeKind::Ellipsis(Ellipsis::new(3, Elided::Terms)))
}

/// The ink of each thing that is drawn, but for the frames of holes.
fn inks(boxes: &MathBoxes) -> Vec<Ink> {
    let ink = |draw: &MathDraw| match draw {
        MathDraw::Glyph { ink, .. }
        | MathDraw::Rule { ink, .. }
        | MathDraw::Assembly { ink, .. } => Some(*ink),
        MathDraw::Hole { .. } => None,
    };
    boxes.draws().iter().filter_map(ink).collect()
}

#[test]
fn a_table_has_its_columns_an_em_apart_and_an_x_height_between_its_rows() {
    let cells = vec![name("b"), number("1"), name("y"), text("a")];
    let boxes = set(table(2, cells));
    // The letters are 540 wide and lean 30, and the first column is as wide
    // as that. The digit is wider than the text below it.
    let across = [1, 2, 3, 4].map(|index| place(&boxes, index).x);
    assert_eq!(across, [0, 1570, 0, 1570]);
    assert_eq!(place(&boxes, 0).width, 1570 + 560);
    // From the first baseline 0 + 470 + 500 to a whole pixel is 1024. The ink
    // is 720 high above the first and 210 deep below the second, and its
    // middle 507 below the axis, which is 512.
    let rises = [1, 2, 3, 4].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [512, 512, -512, -512]);
    assert_eq!(place(&boxes, 0).ink, [1232, 722]);

    // Each column has its own width, and the ink of all cells of a row
    // counts: 210 + 470 + 700 are 1408.
    let first = vec![number("1"), name("ab"), name("y")];
    let second = vec![number("12"), name("x"), number("3")];
    let boxes = set(table(3, [first, second].concat()));
    let places = [1, 2, 3, 4, 5, 6].map(|index| place(&boxes, index));
    assert_eq!(places.map(|place| place.x), [0, 2120, 4160, 0, 2120, 4160]);
    let (above, below) = (576, 576 - 1408);
    assert_eq!(
        places.map(|place| place.rise),
        [above, above, above, below, below, below]
    );
    assert_eq!(place(&boxes, 0).width, 4160 + 570);
}

#[test]
fn a_piecewise_value_has_a_brace_as_high_as_its_table_and_no_other_sign() {
    // One row: the brace is 340 wide and 3 of 1/18 em before the table. The
    // letters are 500 high, and their middle is on the axis.
    let boxes = set(cases(vec![name("x"), text("a")]));
    assert_eq!(lefts(&boxes), [0, 507, 507 + 1570]);
    assert_eq!([1, 2].map(|index| place(&boxes, index).rise), [0, 0]);
    assert_eq!(place(&boxes, 1).ink, [686, 214]);
    assert_eq!(place(&boxes, 0).width, 2077 + 520);

    // A hole is 611 wide and 563 high. The rows are 470 + 700 apart, which
    // is 1216, and their middle is 508 below the axis, which is 512. 901 of
    // 1000 parts of 2 * 962 are 1734, and the larger glyph has 1800.
    let boxes = set(cases(vec![hole(), positive("x"), number("1"), text("a")]));
    let rises = [3, 4, 8, 9].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [512, 512, -704, -704]);
    let across = [2, 3, 4, 8, 9].map(|index| place(&boxes, index).x);
    assert_eq!(across, [627, 627, 627 + 1611, 627, 627 + 1611]);
    assert_eq!(place(&boxes, 2).ink, [1212, 704]);
    assert_eq!(place(&boxes, 1).ink, [1122, 678]);
    assert_eq!(glyphs(&boxes)[0].0, 321);

    // A fraction in a cell is compact, 945 above its baseline and 384 below.
    // The next row is 384 + 470 + 700 lower, which is 1600. The brace is made
    // of seven parts, around the axis to a pixel and as high as 901 of 1000
    // parts of 2 * 1274, which are 2296.
    let boxes = set(cases(vec![half(), positive("x"), number("1"), text("a")]));
    let rises = [3, 6, 10, 11].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [576, 576, -1024, -1024]);
    assert_eq!(place(&boxes, 2).ink, [576 + 945, 1024]);
    assert_eq!(assemblies(&boxes), [(7, [0, 1400, -896])]);
    assert_eq!(place(&boxes, 2).x, 480 + 167);
}

#[test]
fn a_piecewise_value_in_an_exponent_has_all_lengths_in_the_size_there() {
    // At the size 700 the brace is 322 wide, after the 570 of the x, and 3 of
    // 1/18 em are 117. The first column is 392 wide with a lean of 21, and the
    // other one starts 700 after it.
    let cells = vec![name("x"), text("a"), number("1"), text("b")];
    let boxes = set(power(name("x"), cases(cells)));
    let across = [4, 5, 6, 7, 8].map(|index| place(&boxes, index).x);
    assert_eq!(across, [1009, 1009, 2122, 1009, 2122]);
    assert_eq!(place(&boxes, 4).width, 413 + 700 + 378);
    // The glyphs for scripts are 10 higher. The b is 511 high, and with the 329
    // of the x height the rows are 896 apart. The axis is at 175, so the first
    // one is (350 - 357 + 896) / 2, or 448, above the baseline of the exponent,
    // which is 576 up.
    let rises = [5, 6, 7, 8].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [1024, 1024, 128, 128]);
}

#[test]
fn a_list_of_conditions_starts_on_the_baseline_and_goes_down() {
    for rows in 1..=8 {
        let conditions = (0..rows).map(|_| positive("x")).collect();
        let boxes = set(list(conditions));
        // 470 + 700 are 1216. A row has four nodes.
        for row in 0..rows {
            let shown = place(&boxes, 1 + 4 * row);
            let below = 1216 * i32::try_from(row).unwrap();
            assert_eq!((shown.x, shown.rise), (0, -below), "{rows}");
        }
        let last = 1216 * (i32::try_from(rows).unwrap() - 1);
        assert_eq!(place(&boxes, 0).ink, [700, last], "{rows}");
        assert_eq!(place(&boxes, 0).width, 2286);
        assert_eq!(boxes.baseline(), Fx::from_units(750));
        assert_eq!(boxes.size().height(), Fx::from_units(1000 + last));
    }
    // A hole, 563 high, and a fraction, 945 high at the compact style: 470 +
    // 563 are 1088, and 470 + 945 are 1472. The fraction makes the list 2372
    // wide.
    let last = row(vec![name("y"), infix(Symbol::Greater), half()]);
    let boxes = set(list(vec![positive("x"), hole(), last]));
    let rises = [1, 5, 6].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [0, -1088, -1088 - 1472]);
    assert_eq!(place(&boxes, 0).width, 1726 + 646);
    assert_eq!(place(&boxes, 0).ink, [700, 2560 + 384]);
    // The width holds the lean of the last glyph.
    assert_eq!(place(&set(list(vec![name("x")])), 0).width, 570);
    // A row without ink takes the x height alone.
    let boxes = set(list(vec![text(" "), text(" "), number("1")]));
    let rises = [1, 2, 3].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [0, -512, -512 - 1216]);
    assert_eq!(place(&boxes, 0).ink, [0, 1728]);
    // Ink that ends above the baseline lets the next row come closer: 470 less
    // 220 and 700 are 950.
    let boxes = set(list(vec![dots(), number("1")]));
    assert_eq!(place(&boxes, 2).rise, -960);
    // A table is centered with a row without ink: (500 - 0 + 1216) / 2 is 858,
    // or 832.
    let cells = vec![text(" "), text(" "), number("1"), number("2")];
    let boxes = set(table(2, cells));
    let rises = [1, 3].map(|index| place(&boxes, index).rise);
    assert_eq!(rises, [832, -384]);
    assert_eq!(place(&boxes, 0).ink, [832, 384]);
}

#[test]
fn a_piecewise_value_is_one_item_of_a_row() {
    let value = || cases(vec![number("1"), text("a")]);
    let line = |inside| {
        let before = vec![number("2"), infix(Symbol::Plus)];
        set(row([before, vec![inside, name("x")]].concat()))
    };
    // 560 + 222 + 600 + 222, and the row of the value ends 507 + 2080 later.
    let boxes = line(value());
    assert_eq!(place(&boxes, 3).x, 1604);
    assert_eq!(place(&boxes, 3).width, 507 + 1560 + 520);
    assert_eq!(place(&boxes, 8).x, 1604 + 2587);
    // Its brace grows with its own table and with nothing beside it.
    let tall = [vec![half(), infix(Symbol::Plus)], vec![value()]].concat();
    assert_eq!(place(&set(row(tall)), 6).ink, [686, 214]);
    // Without a table after it, a brace grows with the whole row that it is
    // in, but with a sign after it that closes it is a pair, one item.
    let brace = || sign(Operator::opening(Symbol::LeftBrace));
    let loose = row(vec![brace(), number("1")]);
    let boxes = set(row(vec![loose, infix(Symbol::Plus), half()]));
    assert_eq!(assemblies(&boxes).len(), 1);
    let closed = pair(Symbol::LeftBrace, Symbol::RightBracket, vec![number("1")]);
    let boxes = set(row(vec![closed, infix(Symbol::Plus), half()]));
    assert!(assemblies(&boxes).is_empty());
    // The space after a brace is there for a table alone, and the one before
    // a table for a brace alone.
    let boxes = set(row(vec![brace(), number("1")]));
    assert_eq!(lefts(&boxes), [0, 340]);
    let boxes = set(row(vec![number("1"), table(1, vec![number("2")])]));
    assert_eq!(lefts(&boxes), [0, 560]);
    let boxes = set(brackets(vec![table(1, vec![number("2")])]));
    assert_eq!(lefts(&boxes), [0, 340, 900]);
}

#[test]
fn a_badge_stands_half_an_em_after_what_it_is_about() {
    // The spaces of a sign before it come on top: 5 and 9 of 1/18 em are 778.
    let boxes = set(row(vec![name("x"), infix(Symbol::Equal), badge("a b")]));
    assert_eq!(lefts(&boxes), [0, 848, 1448 + 778, 2226 + 770]);
    assert_eq!(
        inks(&boxes),
        [Ink::Text, Ink::Text, Ink::Secondary, Ink::Secondary]
    );
    // It is upright, and nothing stands before the first item of a row.
    let boxes = set(row(vec![badge("a"), badge("b")]));
    assert_eq!(glyphs(&boxes), [(100, 0, 1000), (101, 1020, 1000)]);
    // The space stays in a script: 9 of 1/18 of 700 are 350.
    let boxes = set(power(name("x"), row(vec![number("2"), badge("a")])));
    assert_eq!(place(&boxes, 4).x, 570 + 406 + 350);
    // Spaces alone are no badge to see.
    let boxes = set(row(vec![number("2"), badge(" "), number("3")]));
    assert_eq!(lefts(&boxes), [0, 560]);
}

#[test]
fn an_ellipsis_is_three_dots_in_the_ink_of_a_mark() {
    let plus = || infix(Symbol::Plus);
    let first = vec![number("31"), dots(), number("2"), plus()];
    let boxes = set(row([first, vec![dots(), plus(), number("1")]].concat()));
    // The digits stand right beside the dots, 900 wide, and the signs have
    // their 222 on both sides.
    let across = [1, 2, 3, 4, 5, 6, 7].map(|index| place(&boxes, index).x);
    assert_eq!(across, [0, 1120, 2020, 2802, 3624, 4746, 5568]);
    assert_eq!(place(&boxes, 2).ink, [300, -220]);
    let inks = inks(&boxes);
    let secondary = inks.iter().filter(|ink| **ink == Ink::Secondary);
    assert_eq!(secondary.count(), 2);
    assert_eq!([inks[2], inks[5]], [Ink::Secondary; 2]);
}

/// Everything that is drawn, as a letter for what it is and four numbers for
/// where, in 1/64 pixel from the baseline of the formula.
fn drawn(boxes: &MathBoxes) -> Vec<(char, [i32; 4])> {
    let above = |y: Fx| boxes.baseline().units() - y.units();
    let place = |draw: &MathDraw| match draw {
        MathDraw::Glyph {
            glyph,
            size,
            origin,
            ..
        } => {
            let id = i32::from(glyph.id);
            ('g', [origin.x.units(), above(origin.y), id, size.units()])
        }
        MathDraw::Assembly { pieces, .. } => {
            let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
            let count = i32::try_from(pieces.len()).unwrap();
            let left = first.origin.x.units();
            ('a', [left, above(last.top), above(first.bottom), count])
        }
        MathDraw::Hole { rect } | MathDraw::Rule { rect, .. } => {
            let (corner, size) = (rect.origin(), rect.size());
            let (width, height) = (size.width().units(), size.height().units());
            ('r', [corner.x.units(), above(corner.y), width, height])
        }
    };
    boxes.draws().iter().map(place).collect()
}

#[test]
fn an_error_mark_moves_nothing() {
    type Around = fn(Node) -> Node;
    let marks: [Around; 3] = [
        mark,
        |inside| mark(mark(inside)),
        |inside| mark(row(vec![inside])),
    ];
    let plus = || infix(Symbol::Plus);
    let places: [Around; 13] = [
        |inside| inside,
        |inside| row(vec![number("2"), infix(Symbol::Plus), inside]),
        |inside| row(vec![inside, infix(Symbol::Plus), number("2")]),
        |inside| row(vec![number("2"), inside, number("3")]),
        |inside| row(vec![name("ln"), infix(Symbol::InvisibleTimes), inside]),
        |inside| brackets(vec![inside]),
        |inside| power(inside, number("2")),
        |inside| both(name("f"), inside, number("2")),
        |inside| fraction(number("1"), inside),
        |inside| root_of(inside, number("3")),
        |inside| cases(vec![inside, text("a"), number("1"), text("b")]),
        |inside| list(vec![positive("x"), inside, positive("y")]),
        |inside| row(vec![number("2"), row(vec![inside, number("3")])]),
    ];
    let marked: [fn() -> Node; 13] = [
        || name("f"),
        || name("ln"),
        || number("12"),
        half,
        || infix(Symbol::Equal),
        || sign(Operator::prefix(Symbol::Minus)),
        || row(vec![name("a"), infix(Symbol::Equal)]),
        || row(vec![infix(Symbol::Plus), name("b")]),
        || brackets(vec![half()]),
        || cases(vec![number("1"), text("a")]),
        || power(name("f"), number("2")),
        hole,
        || badge("a"),
    ];
    // Only the line of each mark is there besides.
    let same = |one: Node, other: Node| {
        let (one, other) = (set(one), set(other));
        let mut more = drawn(&one);
        for part in drawn(&other) {
            let place = more.iter().position(|one| *one == part);
            more.remove(place.unwrap_or_else(|| panic!("{part:?} is not in {one:?}")));
        }
        let lines = one.text().matches(" kind ErrorMark ").count();
        assert_eq!(more.len(), lines, "{one:?}");
        assert!(more.iter().all(|(what, _)| *what == 'r'), "{one:?}");
        assert_eq!(one.size().width(), other.size().width(), "{one:?}");
        assert_eq!(one.baseline(), other.baseline(), "{one:?}");
    };
    for around in places {
        for inside in marked {
            for mark in marks {
                same(around(mark(inside())), around(inside()));
            }
        }
    }
    // A sign that grows does so with a mark, and the pair stays a pair.
    let open = || sign(Operator::opening(Symbol::LeftBracket));
    let close = || sign(Operator::closing(Symbol::RightBracket));
    for mark in marks {
        let beside = |inside| row(vec![half(), plus(), inside]);
        let pair = |open, close| row(vec![open, number("1"), close]);
        same(
            beside(pair(mark(open()), close())),
            beside(pair(open(), close())),
        );
        same(
            beside(pair(open(), mark(close()))),
            beside(pair(open(), close())),
        );
        let value = |brace, cells| beside(row(vec![brace, cells]));
        let brace = || sign(Operator::opening(Symbol::LeftBrace));
        let cells = || table(1, vec![number("1"), number("2")]);
        same(value(mark(brace()), cells()), value(brace(), cells()));
        same(value(brace(), mark(cells())), value(brace(), cells()));
    }
    // The spaces beside a mark are those of what it holds, 5 and none here.
    let line = row(vec![
        name("a"),
        mark(infix(Symbol::Equal)),
        mark(sign(Operator::prefix(Symbol::Minus))),
        name("b"),
    ]);
    assert_eq!(lefts(&set(line)), [0, 848, 1726, 2326]);
}

#[test]
fn an_error_mark_has_a_line_below_its_ink() {
    // The line starts 50, its own thickness, below the ink of the y, 210
    // deep, and goes from the y to the end of the hole. The formula is as
    // high as before, but its line ends 310 below the baseline.
    let product = row(vec![name("y"), infix(Symbol::Times), hole()]);
    let line = vec![
        name("a"),
        infix(Symbol::Plus),
        mark(product),
        infix(Symbol::Minus),
        number("1"),
    ];
    let boxes = set(row(line));
    let marked = place(&boxes, 3);
    assert_eq!((marked.x, marked.width), (1614, 1795));
    assert_eq!(marked.ink, [563, 210]);
    assert_eq!(rules_of(&boxes), [[1614, -260, 1795, 50]]);
    assert_eq!(place(&boxes, 0).ink, [700, 210]);
    assert_eq!(boxes.size().height(), Fx::from_units(750 + 310));
    // What is marked and the line have the ink of an error.
    let (text, error) = (Ink::Text, Ink::Error);
    assert_eq!(inks(&boxes), [text, text, error, error, error, text, text]);

    // Without ink below the baseline the line is below the baseline.
    let boxes = set(mark(name("b")));
    assert_eq!(rules_of(&boxes), [[0, -50, 540, 50]]);
    assert_eq!(boxes.size().height(), Fx::from_units(1000));
    assert_eq!(rules_of(&set(mark(infix(Symbol::Minus))))[0][1], -50);
    // In a script it is as thin as a fraction line there, 35, and it moves
    // with the script.
    let boxes = set(power(name("x"), mark(number("2"))));
    assert_eq!(rules_of(&boxes), [[570, 384 - 35, 406, 35]]);
    // The line is not thinner than nothing.
    let mut font = Font {
        changed: Some((MathConstant::FractionRuleThickness, -100)),
        ..Font::default()
    };
    let boxes = set_in(mark(name("y")), &mut font);
    assert_eq!(rules_of(&boxes), [[0, -210, 540, 0]]);
    // Signs that are made of parts, the lines of fractions and marks that
    // kosmo adds have the ink of an error too.
    let inside = vec![half(), dots(), badge("a")];
    let boxes = set(mark(brackets(inside)));
    assert_eq!(assemblies(&boxes).len(), 2);
    assert!(inks(&boxes).iter().all(|ink| *ink == Ink::Error));
    // The mark counts for what it holds alone.
    let boxes = set(fraction(mark(number("1")), badge("a")));
    let inks = inks(&boxes);
    let count = |which| inks.iter().filter(|ink| **ink == which).count();
    assert_eq!([Ink::Text, error, Ink::Secondary].map(count), [1, 2, 1]);
}

#[test]
fn a_node_of_every_kind_is_set() {
    let one = || number("1");
    let nodes = [
        (one(), 1),
        (name("x"), 1),
        (infix(Symbol::Plus), 1),
        (text("ab"), 2),
        (row(vec![one(), one()]), 2),
        (fraction(one(), one()), 2),
        (root(one()), 2),
        (root_of(one(), one()), 3),
        (power(one(), one()), 2),
        (indexed(one(), one()), 2),
        (both(one(), one(), one()), 3),
        (table(1, vec![one(), one()]), 2),
        (node(NodeKind::Hole(HoleKind::MissingRightBracket)), 1),
        (dots(), 1),
        (list(vec![one(), one()]), 2),
        (badge("ab"), 2),
        (mark(one()), 1),
    ];
    let names: Vec<&str> = nodes.iter().map(|(node, _)| node.kind().name()).collect();
    assert_eq!(names, NodeKind::NAMES);
    for (node, count) in nodes {
        // Every node has a box, and nothing is drawn as the line of text that
        // the tree is written as.
        let name = node.kind().name();
        let boxes = set(node.clone());
        let text = boxes.text();
        let shown = text.lines().filter(|line| line.contains(" kind "));
        assert_eq!(shown.count(), node.count(), "{name}");
        assert_eq!(glyphs(&boxes).len(), count, "{name}");
    }
}
