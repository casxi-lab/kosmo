//! The rules of the table in `docs/architecture.md`, each tested by the
//! function with its name, as `tests/golden.rs` checks.

use kosmo_math_model::HoleKind;
use kosmo_types::Rect;

use super::*;
use crate::{Corner, MathConstant, MathGlyph};

#[test]
fn operator_spacing() {
    // Each letter is 540 wide and leans 30, and each sign is 600 wide but
    // the comma, of 240. In 1/18 em, 4 are 222, 5 are 278 and 3 are 167.
    let line = row(vec![
        name("a"),
        infix(Symbol::Plus),
        name("b"),
        infix(Symbol::Equal),
        name("c"),
        infix(Symbol::Comma),
        name("d"),
    ]);
    let boxes = set(line);
    assert_eq!(lefts(&boxes), [0, 792, 1614, 2462, 3340, 3910, 4317]);
    // The last letter leans beyond the row and widens the formula.
    assert_eq!(place(&boxes, 0).width, 4857);
    assert_eq!(boxes.size().width(), Fx::from_units(4887));

    // The spaces of two signs beside each other are added before they are
    // converted: 8 are 444, while 3 and 5 by themselves are 167 and 278.
    let line = row(vec![
        name("a"),
        infix(Symbol::Comma),
        infix(Symbol::AlmostEqual),
        number("3"),
    ]);
    assert_eq!(lefts(&set(line)), [0, 570, 1254, 2132]);
}

#[test]
fn every_sign_between_two_operands_has_the_spaces_of_the_table() {
    let spaces = |symbol| match symbol {
        Symbol::Plus | Symbol::Minus | Symbol::PlusMinus | Symbol::And | Symbol::Or => (222, 222),
        Symbol::Times | Symbol::Cross => (167, 167),
        Symbol::Equal
        | Symbol::NotEqual
        | Symbol::Less
        | Symbol::LessOrEqual
        | Symbol::Greater
        | Symbol::GreaterOrEqual
        | Symbol::Binding
        | Symbol::AlmostEqual => (278, 278),
        Symbol::Comma => (0, 167),
        _ => (0, 0),
    };
    for symbol in Symbol::ALL {
        let boxes = set(row(vec![number("1"), infix(*symbol), number("2")]));
        let (left, right) = spaces(*symbol);
        let shown = place(&boxes, 2);
        assert_eq!(shown.x, 560 + left, "{symbol:?}");
        let after = shown.x + shown.width + right;
        assert_eq!(place(&boxes, 3).x, after, "{symbol:?}");
        // Before or after its operand no sign has a space.
        for operator in [Operator::prefix(*symbol), Operator::postfix(*symbol)] {
            let boxes = set(row(vec![number("1"), sign(operator), number("2")]));
            let shown = place(&boxes, 2);
            assert_eq!(shown.x, 560, "{symbol:?}");
            assert_eq!(place(&boxes, 3).x, 560 + shown.width, "{symbol:?}");
        }
    }
}

#[test]
fn minus_form() {
    let minus = |operator: Operator| {
        let line = vec![name("a"), infix(Symbol::Equal), sign(operator), name("b")];
        lefts(&set(row(line)))
    };
    // `a = -b`: 5, 5 and 0. The sign says itself that it is a prefix.
    assert_eq!(minus(Operator::prefix(Symbol::Minus)), [0, 848, 1726, 2326]);
    // The same signs with a minus between two operands: 5, 9 and 4.
    assert_eq!(minus(Operator::infix(Symbol::Minus)), [0, 848, 1948, 2770]);
}

#[test]
fn script_operator_spacing() {
    // At level 1 the letters are 392 wide and lean 21, and the sign is 434
    // wide. The a has a kern of 7.
    let sum = row(vec![name("a"), infix(Symbol::Plus), name("b")]);
    let boxes = set(power(name("x"), sum));
    assert_eq!(lefts(&boxes), [0, 577, 577 + 413, 577 + 413 + 434]);

    // The space beside a name of two letters stays: 3 of 1/18 of 700.
    let factor = row(vec![number("2"), infix(Symbol::InvisibleTimes), name("ln")]);
    let boxes = set(power(name("x"), factor));
    assert_eq!(place(&boxes, 5).x, 570 + 406 + 117);
}

#[test]
fn row_edge_spacing() {
    // Before the first item of a row and after its last there is no space.
    let boxes = set(row(vec![infix(Symbol::AlmostEqual), number("3")]));
    assert_eq!(lefts(&boxes), [0, 600 + 278]);
    let boxes = set(row(vec![name("x"), infix(Symbol::Comma)]));
    assert_eq!(boxes.size().width(), Fx::from_units(570 + 240));

    // Nor is there any after a left bracket and before a right one.
    let boxes = set(row(vec![
        sign(Operator::prefix(Symbol::LeftBracket)),
        infix(Symbol::Equal),
        name("x"),
        infix(Symbol::Equal),
        sign(Operator::postfix(Symbol::RightBracket)),
    ]));
    assert_eq!(lefts(&boxes), [0, 340, 1218, 2066, 2666]);
    // Other signs before an operand are no brackets.
    let minus = sign(Operator::prefix(Symbol::Minus));
    let boxes = set(row(vec![minus, infix(Symbol::Plus)]));
    assert_eq!(lefts(&boxes), [0, 600 + 222]);
    // Bars are brackets, and a brace is a left one: `|= x =|` and `{=`.
    let boxes = set(row(vec![
        sign(Operator::prefix(Symbol::Bar)),
        infix(Symbol::Equal),
        name("x"),
        infix(Symbol::Equal),
        sign(Operator::postfix(Symbol::Bar)),
    ]));
    assert_eq!(lefts(&boxes), [0, 200, 1078, 1926, 2526]);
    let brace = sign(Operator::prefix(Symbol::LeftBrace));
    let boxes = set(row(vec![brace, infix(Symbol::Equal)]));
    assert_eq!(lefts(&boxes), [0, 340]);
    // A right bracket opens nothing, and a left one closes nothing.
    let right = sign(Operator::prefix(Symbol::RightBracket));
    let boxes = set(row(vec![right, infix(Symbol::Equal)]));
    assert_eq!(lefts(&boxes), [0, 340 + 278]);
    let left = sign(Operator::postfix(Symbol::LeftBracket));
    let boxes = set(row(vec![infix(Symbol::Equal), left]));
    assert_eq!(lefts(&boxes), [0, 600 + 278]);
    // A right bracket that is missing counts as one.
    let missing = node(NodeKind::Hole(HoleKind::MissingRightBracket));
    let boxes = set(row(vec![name("x"), infix(Symbol::Equal), missing]));
    assert_eq!(lefts(&boxes), [0, 848, 1448]);
}

/// The script level and the style of each node, in reading order.
fn styles(boxes: &MathBoxes) -> Vec<String> {
    let text = boxes.text();
    let style = |line: &str| {
        let (_, rest) = line.split_once(" level ")?;
        rest.split_once(" at ").map(|(style, _)| style.to_string())
    };
    text.lines().filter_map(style).collect()
}

#[test]
fn math_style() {
    let one = || number("1");
    // A numerator is compact, and one level deeper if its fraction is
    // compact; a denominator is also cramped, with all below it.
    let nested = fraction(one(), fraction(one(), fraction(one(), one())));
    assert_eq!(
        styles(&set(nested)),
        [
            "0 display",
            "0 compact",
            "0 compact cramped",
            "1 compact cramped",
            "1 compact cramped",
            "2 compact cramped",
            "2 compact cramped",
        ]
    );
    let nested = fraction(fraction(one(), one()), one());
    assert_eq!(
        styles(&set(nested)),
        [
            "0 display",
            "0 compact",
            "1 compact",
            "1 compact cramped",
            "0 compact cramped",
        ]
    );
    // A superscript is compact and one level deeper, a subscript cramped as
    // well; the base keeps the style, and no level is deeper than 2.
    let scripts = both(one(), one(), power(one(), power(one(), one())));
    assert_eq!(
        styles(&set(scripts)),
        [
            "0 display",
            "0 display",
            "1 compact cramped",
            "1 compact",
            "1 compact",
            "2 compact",
            "2 compact",
            "2 compact",
        ]
    );
    assert_eq!(
        styles(&set(indexed(one(), one()))),
        ["0 display", "0 display", "1 compact cramped"]
    );
    // A row keeps the style of what it stands in.
    let cramped = fraction(one(), row(vec![one()]));
    assert_eq!(styles(&set(cramped))[2..], ["0 compact cramped"; 2]);

    // The sizes are parts of the root size, not of each other.
    let units = |sizes: MathSizes| [0, 1, 2, 3].map(|level| sizes.at(level).units());
    let scaled = |root| MathSizes::scaled(Fx::from_units(root), &Font::default());
    assert_eq!(units(scaled(1024)), [1024, 717, 563, 563]);
    // No script is smaller than 8 pixels.
    assert_eq!(units(scaled(800)), [800, 560, 512, 512]);
    assert_eq!(units(scaled(600)), [600, 512, 512, 512]);
    assert_eq!(units(scaled(1024).smaller()), [717, 563, 563, 563]);
    let given = MathSizes::new([3, 2, 1].map(Fx::from_units));
    assert_eq!(units(given), [3, 2, 1, 1]);
}

#[test]
fn superscript_shift() {
    let rise = |root: Node, index: usize| place(&set(root), index).rise;
    // 360 up to a whole pixel.
    assert_eq!(rise(power(name("x"), number("2")), 2), 384);
    // A fraction of level 1 reaches 320 below its baseline: 110 + 320.
    let half = || fraction(number("1"), number("2"));
    assert_eq!(rise(power(name("x"), half()), 2), 448);
    // On a box the drop below its top counts: 704 + 700 - 230 = 1174.
    assert_eq!(rise(power(half(), name("x")), 4), 1216);
    // A row is a box when its last item is one.
    let ends_in_a_box = row(vec![name("a"), half()]);
    assert_eq!(rise(power(ends_in_a_box, name("x")), 6), 1216);
    let ends_in_a_name = row(vec![half(), name("a")]);
    assert_eq!(rise(power(ends_in_a_name, name("x")), 6), 384);
    let after_a_box = power(row(vec![half(), text(" ")]), name("x"));
    assert_eq!(rise(after_a_box, 6), 1216);
    // Something with a superscript is a box: its top is 881, and it drops
    // by 230 to 651. A high name alone is none: 720 - 230 is above 384.
    let raised = power(power(name("x"), number("2")), number("3"));
    assert_eq!(rise(raised, 4), 704);
    assert_eq!(rise(power(name("b"), number("2")), 2), 384);
    // So is something with a subscript alone, for either script: 720 - 230 =
    // 490 is above 384 here,
    let below = |base| indexed(base, number("1"));
    assert_eq!(rise(power(below(name("b")), number("2")), 4), 512);
    // the top of the fraction counts again,
    assert_eq!(rise(power(below(half()), number("2")), 6), 1216);
    // and the first subscript is 192 below the baseline: 192 + 160 = 352.
    assert_eq!(rise(indexed(below(name("x")), number("2")), 4), -384);
}

#[test]
fn script_horizontal_fit() {
    let left = |root: Node, index: usize| place(&set(root), index).x;
    // After the width of the base and its italic correction. The width ends
    // with the correction of the exponent and the space after a script:
    // 540 + 30 + 392 + 21 + 45.
    let boxes = set(power(name("x"), name("y")));
    assert_eq!((place(&boxes, 2).x, place(&boxes, 0).width), (570, 1028));
    // The f has the kern 20 at 384, the bottom of the a, which has 10 at its
    // own baseline, 7 at its size. At the top of the f, 720, they are 90
    // and 7.
    assert_eq!(left(power(name("f"), name("a")), 2), 570 + 27);
    // The y reaches 147 below its baseline, where the f has -80.
    assert_eq!(left(power(name("f"), name("y")), 2), 570 - 80);
    // The kern of the exponent is looked up in its own units: -147 is below
    // its baseline, where the a has -40, 28 at its size.
    let below = row(vec![name("a"), name("y")]);
    assert_eq!(left(power(name("f"), below), 2), 570 - 80 - 28);
    // The base is looked up in its own units too: the f of 700 has 20 at
    // 256 above its baseline, 14 at its size, and not -80.
    let deeper = power(number("1"), power(name("f"), name("x")));
    assert_eq!(left(deeper, 4), 560 + 392 + 21 + 14);
    // The fallback has 2048 units in its em. It leans 256 and has a kern of
    // 128 at 384 above the baseline, which are 786 of its units.
    assert_eq!(left(power(text("é"), number("2")), 2), 500 + 125 + 63);
    // The first glyph of the exponent meets the last one of the base, also
    // when there are more of them,
    assert_eq!(left(power(name("f"), text("\u{1d44e}1")), 2), 570 + 27);
    let raised = power(name("a"), number("2"));
    assert_eq!(left(power(name("f"), raised), 2), 570 + 27);
    let sum = row(vec![name("a"), infix(Symbol::Plus), name("f")]);
    assert_eq!(left(power(sum, name("a")), 5), 1614 + 570 + 27);
    // and a side without a glyph has no kern: neither a fraction as the base,
    let half = || fraction(number("1"), number("2"));
    assert_eq!(left(power(half(), name("a")), 4), 800 + 7);
    // nor one as the exponent, whose bottom is 448 - 320 = 128 high.
    assert_eq!(left(power(name("f"), half()), 2), 570 - 80);
    // Something with a script has none on its right side.
    let raised = power(name("f"), number("2"));
    assert_eq!(left(power(raised, name("a")), 4), 1041 + 7);
    // The heights are measured after the shift is rounded to a whole pixel:
    // the bottom of the slash is 384 - 70 = 314 high and not 290.
    let slash = power(name("f"), infix(Symbol::Slash));
    assert_eq!(left(slash, 2), 570 + 20);
    // A height becomes the nearest whole design unit. The 2 is 320 above the
    // baseline: 299.6 units at the size 1068, and 299.3 at 1069.
    let left_at = |size: i32| {
        let mut font = Font::default();
        let sizes = MathSizes::scaled(Fx::from_units(size), &font);
        let root = fraction(number("1"), power(name("f"), number("2")));
        place(&lay_out(root, sizes, &mut font).unwrap(), 4).x
    };
    assert_eq!([1068, 1069].map(left_at), [758, 651]);
}

#[test]
fn script_glyph_alternates() {
    // The number of a glyph of the font grows by 1000 with each level, and
    // so do its width by 20 and its height by 10.
    let one = || number("1");
    let scripts = power(one(), power(one(), power(one(), one())));
    let boxes = set(scripts);
    let shown: Vec<(u16, i32)> = glyphs(&boxes)
        .into_iter()
        .map(|(id, _, size)| (id, size))
        .collect();
    assert_eq!(shown, [(51, 1000), (1051, 700), (2051, 550), (2051, 550)]);
    // Width and ink are those of the alternate: 580 and 710 at 700.
    let exponent = place(&set(power(one(), one())), 2);
    assert_eq!((exponent.width, exponent.ink), (406, [497, 0]));
    // Signs have alternates as well: 620 at 700.
    let sign = place(&set(power(one(), infix(Symbol::Plus))), 2);
    assert_eq!((sign.width, sign.ink), (434, [357, 0]));
}

#[test]
fn missing_font_constants() {
    // A value of 0 is taken as it is, and nothing stands in for it.
    struct Bare(Font);
    impl MathMetrics for Bare {
        fn units_per_em(&self, font: u8) -> u16 {
            self.0.units_per_em(font)
        }
        fn constant(&self, _constant: MathConstant) -> i32 {
            0
        }
        fn glyph(&self, c: char, level: u8) -> MathGlyph {
            self.0.glyph(c, level)
        }
        fn advance(&self, glyph: MathGlyph) -> i32 {
            self.0.advance(glyph)
        }
        fn italics_correction(&self, _glyph: MathGlyph) -> i32 {
            0
        }
        fn kern(&self, _glyph: MathGlyph, _corner: Corner, _height: i32) -> i32 {
            0
        }
        fn ink(&mut self, glyph: MathGlyph, size: Fx) -> Rect {
            self.0.ink(glyph, size)
        }
    }
    let sizes = MathSizes::new([1000, 700, 550].map(Fx::from_units));
    let mut bare = Bare(Font::default());
    let boxes = lay_out(power(name("f"), name("a")), sizes, &mut bare).unwrap();
    // On the baseline, right after the width of the base.
    assert_eq!((place(&boxes, 2).x, place(&boxes, 2).rise), (540, 0));
    assert_eq!(place(&boxes, 0).width, 540 + 392);
    // A line without height on the baseline, with the denominator as far
    // below as it is high.
    let half = fraction(number("1"), number("2"));
    let boxes = lay_out(half, sizes, &mut bare).unwrap();
    assert_eq!(rules_of(&boxes), [[120, 0, 560, 0]]);
    assert_eq!([1, 2].map(|part| place(&boxes, part).rise), [0, -704]);
}
