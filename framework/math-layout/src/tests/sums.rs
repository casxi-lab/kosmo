//! The boxes of tokens, holes, rows, fractions and scripts, added up by
//! hand.

use kosmo_math_model::HoleKind;
use kosmo_types::{Point, Rect, Size};

use super::*;
use crate::{Ink, MathConstant, MathGlyph};

fn half() -> Node {
    fraction(number("1"), number("2"))
}

fn hole(kind: HoleKind) -> Node {
    node(NodeKind::Hole(kind))
}

/// The rectangle with the corner `x` and `y` and the size `width` by
/// `height`.
fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    let size = Size::new(Fx::from_units(width), Fx::from_units(height));
    Rect::new(
        Point::new(Fx::from_units(x), Fx::from_units(y)),
        size.unwrap(),
    )
}

#[test]
fn a_line_has_one_em_with_three_quarters_above_its_baseline() {
    // The minus sign reaches 280 above its baseline and starts above it, but
    // a line has room for the cursor: 750 above and 250 below. The baseline
    // of the formula is not rounded to a whole pixel.
    let boxes = set(infix(Symbol::Minus));
    assert_eq!(place(&boxes, 0).ink, [280, -220]);
    assert_eq!(boxes.baseline(), Fx::from_units(750));
    let size = Size::new(Fx::from_units(600), Fx::from_units(1000));
    assert_eq!(boxes.size(), size.unwrap());

    // The line of the exponent, 384 higher and of the size 700, has 525 above
    // its baseline, and its b reaches 511.
    let boxes = set(power(name("x"), name("b")));
    assert_eq!(place(&boxes, 0).ink, [895, 0]);
    assert_eq!(boxes.baseline(), Fx::from_units(909));
    // The denominator is 704 lower at the size 1000.
    let boxes = set(half());
    assert_eq!(boxes.baseline(), Fx::from_units(704 + 750));
    assert_eq!(boxes.size().height(), Fx::from_units(1454 + 704 + 250));
    // Ink that reaches farther than the line counts, as that of a bar does.
    let boxes = set(infix(Symbol::Bar));
    assert_eq!(boxes.baseline(), Fx::from_units(800));
    assert_eq!(boxes.size().height(), Fx::from_units(800 + 300));
}

#[test]
fn names_of_one_letter_are_in_math_italic() {
    let shown = |text: &str| {
        let glyphs = glyphs(&set(name(text)));
        glyphs.into_iter().map(|(id, ..)| id).collect::<Vec<u16>>()
    };
    // The letters of the font in math italic start at 200.
    assert_eq!(shown("a"), [200]);
    assert_eq!(shown("h"), [207]);
    assert_eq!(shown("z"), [225]);
    assert_eq!(shown("A"), [226]);
    assert_eq!(shown("Z"), [251]);
    assert_eq!(shown("pi"), [252]);
    // Longer names are upright, and so is a name of one other character.
    assert_eq!(shown("ab"), [100, 101]);
    assert_eq!(shown("x1"), [123, 51]);
    assert_eq!(shown("1"), [51]);
    // Only a name is in italics.
    let boxes = set(text("a"));
    assert_eq!(glyphs(&boxes)[0].0, 100);
}

#[test]
fn a_token_is_as_wide_as_its_glyphs_and_leans_like_its_last() {
    let boxes = set(number("1.5"));
    assert_eq!(lefts(&boxes), [0, 560, 800]);
    assert_eq!(place(&boxes, 0).width, 1360);
    assert_eq!(place(&boxes, 0).ink, [700, 0]);
    // The ink of all its glyphs counts.
    assert_eq!(place(&set(name("by")), 0).ink, [720, 210]);
    // `x` leans 30 and `x1` does not.
    let width = |root: Node| set(root).size().width().units();
    assert_eq!([width(name("x")), width(name("x1"))], [570, 1080]);
}

#[test]
fn text_shows_what_can_be_seen_and_leaves_room_for_spaces() {
    let boxes = set(text("a b"));
    assert_eq!(glyphs(&boxes), [(100, 0, 1000), (101, 770, 1000)]);
    // The fallback has 2048 units in its em, and a character that no font
    // has is counted.
    let boxes = set(text("é 1?"));
    assert_eq!(lefts(&boxes), [0, 750, 1310]);
    assert_eq!(place(&boxes, 0).ink, [750, 0]);
    assert_eq!(boxes.missing_glyphs(), 1);
    assert_eq!(boxes.draws()[2], {
        let glyph = MathGlyph {
            font: 0,
            id: 0,
            missing: true,
        };
        MathDraw::Glyph {
            glyph,
            size: Fx::from_units(1000),
            origin: Point::new(Fx::from_units(1310), boxes.baseline()),
            ink: Ink::Text,
        }
    });
    // A character that cannot be seen is written as its code point.
    let shown = glyphs(&set(text("a\u{202e}b")));
    let written = glyphs(&set(text("a\\u{202e}b")));
    assert_eq!(shown, written);
    assert_eq!(shown.len(), 10);
}

#[test]
fn typed_spaces_take_no_room_and_stand_in_the_middle_of_the_gap() {
    let spaced = row(vec![
        text(" "),
        number("2"),
        text(" "),
        infix(Symbol::Plus),
        text("  "),
        number("3"),
        text(" "),
    ]);
    let boxes = set(spaced);
    let tight = set(row(vec![number("2"), infix(Symbol::Plus), number("3")]));
    assert_eq!(boxes.draws(), tight.draws());
    assert_eq!(boxes.size(), tight.size());
    // The gap from 560 to 782, that from 1382 to 1604, and both ends.
    let places = [1, 3, 5, 7].map(|index| place(&boxes, index));
    assert_eq!(places.map(|place| place.x), [0, 671, 1493, 2164]);
    assert_eq!(places.map(|place| place.width), [0; 4]);
    // At the end that is before the lean of the last glyph.
    let boxes = set(row(vec![name("x"), text(" ")]));
    assert_eq!(place(&boxes, 2).x, 540);
    // Rows of spaces and empty rows have a place there too.
    let line = row(vec![
        number("2"),
        row(vec![]),
        infix(Symbol::Plus),
        number("3"),
        row(vec![]),
    ]);
    let boxes = set(line);
    assert_eq!([2, 5].map(|index| place(&boxes, index).x), [671, 2164]);
    for empty in [row(vec![text(" "), text(" ")]), row(vec![]), text("")] {
        let line = row(vec![number("2"), empty, infix(Symbol::Plus), number("3")]);
        assert_eq!(set(line).draws(), tight.draws());
    }
}

#[test]
fn a_multiplication_sign_that_is_not_drawn_parts_only_longer_names() {
    let product = |factors: Vec<Node>| {
        let mut nodes = Vec::new();
        for factor in factors {
            if !nodes.is_empty() {
                nodes.push(infix(Symbol::InvisibleTimes));
            }
            nodes.push(factor);
        }
        lefts(&set(row(nodes)))
    };
    assert_eq!(product(vec![number("2"), name("x")]), [0, 560]);
    // 3 of 1/18 em on either side of the name: 560 + 167, and after its two
    // letters of 520 the same.
    let line = vec![number("2"), name("ln"), name("x")];
    assert_eq!(product(line), [0, 727, 1247, 1934]);
    // The name counts below a script as well, not in the script.
    let line = vec![number("2"), power(name("ln"), number("2")), name("x")];
    assert_eq!(product(line), [0, 727, 1247, 1767, 2385]);
    let line = vec![power(number("2"), name("ln")), number("3")];
    assert_eq!(product(line)[3], 560 + 378 + 378 + 45);
    // The sign parts only the two that stand beside it.
    let line = row(vec![name("ln"), infix(Symbol::Application), name("x")]);
    assert_eq!(lefts(&set(line)), [0, 520, 1040]);
    let line = row(vec![
        number("2"),
        infix(Symbol::InvisibleTimes),
        name("x"),
        name("ln"),
    ]);
    assert_eq!(lefts(&set(line)), [0, 560, 1130, 1650]);
    // Only a sign between two factors parts them.
    for operator in [Operator::prefix, Operator::postfix] {
        let times = sign(operator(Symbol::InvisibleTimes));
        let line = row(vec![number("2"), times, name("ln")]);
        assert_eq!(lefts(&set(line)), [0, 560, 1080]);
    }
}

#[test]
fn a_row_in_a_row_changes_nothing_but_has_a_box() {
    let flat = row(vec![
        name("a"),
        infix(Symbol::Plus),
        name("b"),
        infix(Symbol::Equal),
        name("c"),
    ]);
    let nested = row(vec![
        row(vec![name("a"), infix(Symbol::Plus)]),
        row(vec![row(vec![name("b")]), infix(Symbol::Equal), name("c")]),
    ]);
    let boxes = set(nested);
    assert_eq!(boxes.draws(), set(flat).draws());
    // Each box goes from the left end of its first node to the right end of
    // its last, with the ink of its own nodes.
    let of = |index| {
        let Place { x, width, ink, .. } = place(&boxes, index);
        (x, width, ink)
    };
    assert_eq!(of(0), (0, 3880, [720, 0]));
    assert_eq!(of(1), (0, 1392, [500, 0]));
    assert_eq!(of(4), (1614, 2266, [720, 0]));
    assert_eq!(of(5), (1614, 540, [720, 0]));
    assert_eq!([6, 7, 8].map(|index| of(index).0), [1614, 2462, 3340]);
    // Its place does not depend on what the row around it stands in: the
    // numerator starts at 1614 + 120.
    let product = row(vec![name("b"), infix(Symbol::Times), name("c")]);
    let sum = row(vec![name("a"), infix(Symbol::Plus), product]);
    let line = vec![name("x"), infix(Symbol::Plus), fraction(sum, number("2"))];
    let boxes = set(row(line));
    let x = |index| place(&boxes, index).x;
    assert_eq!([4, 5, 6, 7].map(x), [1734, 1734, 2526, 3348]);
    assert_eq!([8, 9, 10].map(x), [3348, 4085, 4532]);
    assert_eq!(place(&boxes, 7).width, 1724);
}

#[test]
fn a_frame_a_bar_and_a_bracket_mark_what_is_missing() {
    // 11/18 em are 611 and 1/18 em is 56: the frame is what is left between
    // the two sides, half an em but for the rounding. It is 9/16 em high.
    for kind in [
        HoleKind::EmptyLine,
        HoleKind::MissingOperand,
        HoleKind::MissingRelation,
        HoleKind::MissingArgument,
    ] {
        let boxes = set(hole(kind));
        let frame = MathDraw::Hole {
            rect: rect(56, 750 - 563, 611 - 2 * 56, 563),
        };
        assert_eq!(boxes.draws(), [frame], "{kind:?}");
        assert_eq!(place(&boxes, 0).width, 611);
        assert_eq!(place(&boxes, 0).ink, [563, 0]);
    }
    // The bar has the thickness of a fraction line, and 1/9 em on each side.
    let line = row(vec![
        number("2"),
        hole(HoleKind::MissingOperator),
        name("x"),
    ]);
    let boxes = set(line);
    let bar = MathDraw::Rule {
        rect: rect(560 + 111, 750 - 563, 50, 563),
        ink: Ink::Secondary,
    };
    assert_eq!(boxes.draws()[1], bar);
    assert_eq!(place(&boxes, 2).width, 272);
    assert_eq!(place(&boxes, 2).ink, [563, 0]);
    assert_eq!(place(&boxes, 3).x, 560 + 272);
    // The bracket itself, in the color of a mark.
    let boxes = set(hole(HoleKind::MissingRightBracket));
    let [MathDraw::Glyph { glyph, ink, .. }] = boxes.draws() else {
        panic!("{boxes:?}");
    };
    let bracket = glyphs(&set(infix(Symbol::RightBracket)))[0].0;
    assert_eq!((glyph.id, *ink), (bracket, Ink::Secondary));
}

#[test]
fn a_fraction_centers_its_parts_over_a_line_around_the_axis() {
    // The denominator leans 30 and is the wider one: 540 + 30. The digit
    // is 5 farther in. Each side has 0.12 em.
    let boxes = set(fraction(number("1"), name("y")));
    assert_eq!(rules_of(&boxes), [[120, 275, 570, 50]]);
    let [over, under] = [1, 2].map(|index| place(&boxes, index));
    assert_eq!((over.x, over.rise), (125, 704));
    // -85 + 500 is less than 690.
    assert_eq!((under.x, under.rise), (120, -704));
    let all = place(&boxes, 0);
    assert_eq!((all.width, all.ink), (810, [1404, 704 + 210]));
    // The other way round it leans over the line as well, and its descent
    // counts: 250 + 25 + 130 + 210 = 615 is less than 680 here,
    let boxes = set(fraction(name("y"), number("1")));
    assert_eq!(rules_of(&boxes), [[120, 275, 570, 50]]);
    let [over, under] = [1, 2].map(|index| place(&boxes, index));
    assert_eq!([over.x, under.x, over.rise], [120, 125, 704]);
    // but the lower half of a fraction reaches farther down: 384 from its
    // baseline to that of its denominator, so 405 + 384 = 789.
    let boxes = set(fraction(half(), half()));
    assert_eq!(place(&boxes, 1).rise, 832);
    // The numerator below: 448 up and 497 high, 945 high in all, and
    // 945 - 85 = 860.
    assert_eq!(place(&boxes, 4).rise, -896);
}

#[test]
fn the_lengths_of_a_shift_are_added_before_they_are_converted() {
    let rise = |root: Node, size: i32, index: usize| {
        let mut font = Font::default();
        let sizes = MathSizes::scaled(Fx::from_units(size), &font);
        place(&lay_out(root, sizes, &mut font).unwrap(), index).rise
    };
    // The denominator is 989 high at the size 1088, and 140 + 25 - 250 = -85
    // units are -92: 897 is above 14 pixels. By themselves -225 and 140 are
    // -245 and 152, which leaves 896. At the size 512 it is 620 high, and -85
    // units are -44: 576 is 9 pixels, while -115 and 72 would leave 577.
    let below = || fraction(number("1"), half());
    assert_eq!([1088, 512].map(|size| rise(below(), size, 2)), [-960, -576]);
    // The numerator reaches 320 below its baseline at both sizes, and 250 +
    // 25 + 130 = 405 units are 257 and 320: 577 is above 9 pixels, and 640 is
    // 10. By themselves 275 and 130 are 174 and 82, or 218 and 103.
    let above = || fraction(half(), number("1"));
    assert_eq!([634, 791].map(|size| rise(above(), size, 1)), [640, 640]);
}

#[test]
fn a_fraction_line_is_not_thinner_than_nothing() {
    let mut font = Font {
        changed: Some((MathConstant::FractionRuleThickness, -100)),
        ..Font::default()
    };
    let boxes = set_in(fraction(text(" "), text(" ")), &mut font);
    assert_eq!(rules_of(&boxes), [[120, 250, 0, 0]]);
    assert_eq!(place(&boxes, 0).ink, [250, -250]);
}

#[test]
fn the_line_of_a_fraction_is_ink_by_itself() {
    let boxes = set(fraction(text(" "), text(" ")));
    assert_eq!(rules_of(&boxes), [[120, 275, 0, 50]]);
    assert_eq!(place(&boxes, 0).ink, [275, -225]);
    // A glyph without an outline has none.
    let boxes = set(row(vec![infix(Symbol::Minus), text("☐")]));
    assert_eq!(place(&boxes, 0).ink, [280, -220]);
}

#[test]
fn a_subscript_stands_below_and_makes_room_for_a_superscript() {
    // max(150, 497 - 340) = 157, at the width of the base without its
    // italic correction.
    let boxes = set(indexed(name("x"), number("1")));
    let below = place(&boxes, 2);
    assert_eq!((below.x, below.rise), (540, -192));
    assert_eq!(place(&boxes, 0).width, 540 + 406 + 45);
    assert_eq!(place(&boxes, 0).ink, [500, 192]);
    // The bottom of a glyph does not count, only that of a box.
    let boxes = set(indexed(name("y"), number("1")));
    assert_eq!(place(&boxes, 2).rise, -192);
    // The f has the kern -70 at both heights. The a has 18 at the height of
    // its top, and 4 at the baseline of the f, 274 units above its own.
    let boxes = set(indexed(name("f"), name("a")));
    assert_eq!(place(&boxes, 2).x, 540 - 70 + 4);
    // A base that reaches 210 below the baseline is met there as well: -30
    // and 4 are more than the -70 and 18 at the top of the a.
    let boxes = set(indexed(row(vec![name("y"), name("f")]), name("a")));
    assert_eq!(place(&boxes, 4).x, 1110 - 70 + 18);

    // With both, 190 are asked for between 360 and 497 - 157 = 340.
    let boxes = set(both(name("x"), number("1"), number("2")));
    let [below, above] = [2, 3].map(|index| place(&boxes, index));
    assert_eq!((below.x, below.rise), (540, -384));
    assert_eq!((above.x, above.rise), (570, 384));
    assert_eq!(place(&boxes, 0).width, 570 + 406 + 45);
    // The wider script counts.
    let boxes = set(both(name("x"), number("11"), number("2")));
    assert_eq!(place(&boxes, 0).width, 540 + 812 + 45);
    // The bottom of a low superscript is raised to 345 before the subscript
    // gives way: the y reaches 147 below 360, so 213, and 190 are asked for
    // above 340. 132 of the 317 are gained by raising it.
    let boxes = set(both(name("x"), number("1"), name("y")));
    let [below, above] = [2, 3].map(|index| place(&boxes, index));
    assert_eq!((above.rise, below.rise), (512, -384));
    // Two that are far enough from each other stay where they are.
    let boxes = set(both(half(), number("1"), number("2")));
    let [below, above] = [4, 5].map(|index| place(&boxes, index));
    assert_eq!((above.rise, below.rise), (1216, -896));
}

#[test]
fn a_pair_of_brackets_is_one_item_with_its_own_box() {
    let boxes = set(row(vec![
        name("a"),
        infix(Symbol::Plus),
        brackets(vec![name("b")]),
        infix(Symbol::Equal),
        name("c"),
    ]));
    assert_eq!(lefts(&boxes), [0, 792, 1614, 1954, 2524, 3142, 4020]);
    let inside = place(&boxes, 3);
    assert_eq!((inside.x, inside.width), (1614, 1250));
    assert_eq!(inside.ink, [720, 214]);
    // Typed spaces stand beside the brackets.
    let boxes = set(brackets(vec![text(" "), name("a"), text(" ")]));
    assert_eq!([2, 4].map(|index| place(&boxes, index).x), [340, 895]);
    assert_eq!(place(&boxes, 0).width, 1250);
    // A row in the brackets changes nothing.
    let sum = || vec![name("a"), infix(Symbol::Plus), half()];
    let nested = set(brackets(vec![row(sum())]));
    assert_eq!(nested.draws(), set(brackets(sum())).draws());
    // The highest of the nodes counts, wherever it stands: the a after the
    // fraction leaves the brackets as high as that needs.
    let boxes = set(brackets(vec![half(), infix(Symbol::Plus), name("a")]));
    assert_eq!(
        assemblies(&boxes),
        [(4, [0, 1312, -768]), (4, [2854, 1312, -768])]
    );
    // A brace and the table after it are one item as well, so the brace does
    // not grow with what stands beside them.
    let brace = sign(Operator::opening(Symbol::LeftBrace));
    let value = row(vec![brace, table(1, vec![number("1")])]);
    let boxes = set(row(vec![half(), infix(Symbol::Plus), value]));
    assert!(assemblies(&boxes).is_empty());
}

#[test]
fn a_root_puts_a_line_over_its_radicand_from_the_radical_sign_on() {
    // The leaning x ends the line: 540 + 30, and 16 into the sign.
    let boxes = set(root(name("x")));
    assert_eq!(rules_of(&boxes), [[484, 828, 586, 40]]);
    assert_eq!(place(&boxes, 0).width, 500 + 570);
    assert_eq!(place(&boxes, 1).x, 500);
    // The sign reaches below the x: 828 - 900.
    assert_eq!(place(&boxes, 0).ink, [828 + 35, 72]);
    // An assembled sign is as wide as its widest part, and the radicand
    // reaches down as far as the sign.
    let boxes = set(root(half()));
    assert_eq!(assemblies(&boxes), [(5, [0, 1602, -704])]);
    assert_eq!(rules_of(&boxes)[0], [684, 1602, 816, 40]);
    assert_eq!(place(&boxes, 1).x, 700);
    assert_eq!(place(&boxes, 0).ink, [1637, 704]);
    // A line that is thinner than nothing is one without height, also where
    // it is added to the gap: 700 + 155 and 22 of the 45 more are less than
    // the 892 that the sign has.
    let line = |thickness| {
        let mut font = Font {
            changed: Some((MathConstant::RadicalRuleThickness, thickness)),
            ..Font::default()
        };
        rules_of(&set_in(root(number("2")), &mut font))
    };
    assert_eq!(
        [-100, 0].map(line),
        [[[484, 892, 576, 0]], [[484, 892, 576, 0]]]
    );
}

#[test]
fn a_root_is_high_enough_for_a_letter_a_fraction_and_three_levels() {
    // The gap and the line are 195. The x with them is 695 high and the sign
    // 900; the fraction needs 1404 + 704 + 195 = 2303 and gets five parts of
    // 2306 in all, and the three levels need 1777 + 1728 + 195 = 3700 and get
    // eleven parts of just that.
    let three = fraction(half(), fraction(half(), number("3")));
    let cases = [
        (name("x"), None, [484, 828, 586, 40]),
        (half(), Some((5, [0, 1602, -704])), [684, 1602, 816, 40]),
        (three, Some((11, [0, 1972, -1728])), [684, 1972, 994, 40]),
    ];
    for (inside, parts, line) in cases {
        let plain = set(root(inside.clone()));
        assert_eq!(rules_of(&plain)[0], line);
        assert_eq!(assemblies(&plain).first().copied(), parts);
        // A degree moves the sign and what is under it to the right: 280 + 330
        // less 330, since the -420 after it take no more than its width.
        let cubic = set(root_of(inside, number("3")));
        let [left, top, width, height] = line;
        assert_eq!(rules_of(&cubic)[0], [left + 280, top, width, height]);
        let moved =
            |(count, [left, top, bottom]): (usize, [i32; 3])| (count, [left + 280, top, bottom]);
        assert_eq!(assemblies(&cubic).first().copied(), parts.map(moved));
        assert_eq!(
            [&plain, &cubic].map(|boxes| glyphs(boxes)[0].0 == 31),
            [parts.is_none(); 2]
        );
    }
}

#[test]
fn a_degree_stands_in_the_corner_of_the_radical_sign() {
    // It is 330 wide, 280 are before it and 420 are taken back after it, but
    // no more than its width. The sign ends 56 above the baseline, and 62 of
    // 100 parts of its 900 are 558: 614.
    let boxes = set(root_of(number("2"), number("3")));
    let degree = place(&boxes, 1);
    assert_eq!((degree.x, degree.rise), (280, 640));
    assert_eq!(rules_of(&boxes), [[764, 956, 576, 40]]);
    assert_eq!(place(&boxes, 0).width, 280 + 500 + 560);
    // The degree is 640 + 396 high, more than the line and 35.
    assert_eq!(place(&boxes, 0).ink, [1036, 0]);
    // A wider one moves the sign: 280 + 990 - 420.
    let boxes = set(root_of(name("x"), number("333")));
    assert_eq!(place(&boxes, 1).width, 990);
    assert_eq!(place(&boxes, 2).x, 850 + 500);
    // One that leans takes its lean as well: 655 and 17.
    let wide = row(vec![name("n"), name("n")]);
    let boxes = set(root_of(name("x"), wide));
    assert_eq!(place(&boxes, 1).width, 655);
    assert_eq!(place(&boxes, 4).x, 280 + 672 - 420 + 500);
    // The bottom of its ink counts and not its baseline: the sign of the x
    // ends 72 below the baseline, and the y reaches 115 below its own, so
    // 558 - 72 + 115 = 601. A digit takes 486.
    let rise = |degree| place(&set(root_of(name("x"), degree)), 1).rise;
    assert_eq!([rise(name("y")), rise(number("2"))], [640, 512]);
    // One without ink leaves the root as high as its line and 35, also at
    // 56 + 1080 above the baseline.
    let raise = MathConstant::RadicalDegreeBottomRaisePercent;
    let mut font = Font {
        changed: Some((raise, 120)),
        ..Font::default()
    };
    let boxes = set_in(root_of(number("2"), text(" ")), &mut font);
    assert_eq!(place(&boxes, 1).rise, 1152);
    assert_eq!(place(&boxes, 0).ink, [956 + 35, 0]);
    // 62 of 100 parts are taken to the nearest: 301 of the 485 of this sign,
    // which ends 20 above the baseline, are one more than five pixels.
    let sizes = MathSizes::scaled(Fx::from_units(538), &Font::default());
    let boxes = lay_out(
        root_of(number("2"), number("3")),
        sizes,
        &mut Font::default(),
    );
    assert_eq!(place(&boxes.unwrap(), 1).rise, 384);
    // One that reaches beyond the radicand is still in the box of the root.
    let mut font = Font {
        changed: Some((MathConstant::RadicalKernAfterDegree, -600)),
        ..Font::default()
    };
    let boxes = set_in(root_of(text(" "), number("333")), &mut font);
    assert_eq!(place(&boxes, 2).x, 280 + 990 - 600 + 500);
    assert_eq!(place(&boxes, 0).width, 280 + 990);
}

#[test]
fn a_script_beside_a_root_has_no_kern_of_the_sign() {
    // The root is a box: 991 - 230 = 761, and the x has no kern.
    let boxes = set(power(root(number("2")), name("x")));
    let exponent = place(&boxes, 3);
    assert_eq!((exponent.x, exponent.rise), (1060, 768));
    // Its bottom is 384 - 12 high, where the f has 20, and at its top 90.
    let mut font = Font {
        kerned: true,
        ..Font::default()
    };
    let boxes = set_in(power(name("f"), root(number("2"))), &mut font);
    assert_eq!(place(&boxes, 2).x, 570 + 20);
}

#[test]
fn a_script_of_spaces_stands_on_its_own_baseline() {
    let boxes = set(power(name("x"), text(" ")));
    assert_eq!(boxes.draws().len(), 1);
    let exponent = place(&boxes, 2);
    assert_eq!((exponent.x, exponent.rise), (570, 384));
    assert_eq!((exponent.width, exponent.ink), (0, [0, 0]));
}

#[test]
fn the_text_of_the_boxes_has_every_detail_of_what_is_drawn() {
    // A glyph of the fallback, one that no font has, and a mark.
    let bracket = hole(HoleKind::MissingRightBracket);
    let boxes = set(row(vec![text("é 1?"), bracket]));
    assert_eq!(
        boxes.text(),
        "math-boxes 1
size 2150 1000 baseline 750
0 parent - kind Row origin - level 0 display at 0 750 width 2150 ink 750 150
1 parent 0 kind Text origin - level 0 display at 0 750 width 1810 ink 750 0
2 parent 0 kind Hole origin - level 0 display at 1810 750 width 340 ink 750 150
glyph 1:7 size 1000 at 0 750 text
glyph 0:51 size 1000 at 750 750 text
glyph 0:0! size 1000 at 1310 750 text
glyph 0:24 size 1000 at 1810 750 secondary
"
    );
}
