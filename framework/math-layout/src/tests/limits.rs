//! The limits on a tree, and lengths that are cut.

use kosmo_types::{Point, Rect, Size};

use super::*;
use crate::{Corner, MAX_DEPTH, MAX_GLYPHS, MAX_NODES, MathConstant, MathGlyph};

fn try_to_set(root: Node) -> Result<MathBoxes, TooLarge> {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), &font);
    lay_out(root, sizes, &mut font)
}

/// Why `root` is not laid out, if it is not.
fn refusal(root: Node) -> Option<TooLarge> {
    try_to_set(root).err()
}

#[test]
fn a_tree_has_at_most_8192_nodes() {
    // The row is a node too.
    let ones = |count| row(vec![number("1"); count]);
    assert_eq!(MAX_NODES, 8192);
    assert_eq!(refusal(ones(8191)), None);
    assert_eq!(refusal(ones(8192)), Some(TooLarge::Nodes));
}

#[test]
fn a_formula_has_at_most_65536_glyphs() {
    assert_eq!(MAX_GLYPHS, 65_536);
    assert_eq!(refusal(text(&"a".repeat(65_536))), None);
    assert_eq!(refusal(text(&"a".repeat(65_537))), Some(TooLarge::Glyphs));
    // The glyphs of all nodes count, and spaces are none.
    let half = "1".repeat(32_768);
    let line = |last: &str| row(vec![number(&half), text("a "), number(last)]);
    assert_eq!(refusal(line(&half[2..])), None);
    assert_eq!(refusal(line(&half[1..])), None);
    assert_eq!(refusal(line(&half)), Some(TooLarge::Glyphs));
    // The line of a fraction is no glyph.
    let digits = number(&"1".repeat(65_535));
    assert_eq!(refusal(fraction(digits, number("2"))), None);
}

/// `inner` below `levels` levels that `wrap` puts around it.
fn nested(levels: usize, inner: Node, wrap: fn(Node) -> Node) -> Node {
    (0..levels).fold(inner, |node, _| wrap(node))
}

#[test]
fn a_formula_nests_at_most_64_deep() {
    let one = || number("1");
    let wraps: [fn(Node) -> Node; 6] = [
        |node| fraction(node, number("1")),
        |node| fraction(number("1"), node),
        |node| power(number("1"), node),
        |node| indexed(number("1"), node),
        |node| both(number("1"), node, number("1")),
        |node| both(number("1"), number("1"), node),
    ];
    assert_eq!(MAX_DEPTH, 64);
    for wrap in wraps {
        assert_eq!(refusal(nested(64, one(), wrap)), None);
        assert_eq!(refusal(nested(65, one(), wrap)), Some(TooLarge::Depth));
    }
    // The base of a script is not deeper than the script, nor is a node of a
    // row deeper than the row.
    let level: [fn(Node) -> Node; 4] = [
        |node| power(node, number("1")),
        |node| indexed(node, number("1")),
        |node| both(node, number("1"), number("1")),
        |node| row(vec![node]),
    ];
    for wrap in level {
        assert_eq!(refusal(nested(200, one(), wrap)), None);
    }
}

#[test]
fn a_prefix_sign_is_a_level_for_its_operand() {
    let minus = || sign(Operator::prefix(Symbol::Minus));
    let not = || sign(Operator::prefix(Symbol::Not));
    let signs = |count: usize| vec![minus(); count];
    let with = |mut nodes: Vec<Node>, more: Vec<Node>| {
        nodes.extend(more);
        row(nodes)
    };
    assert_eq!(refusal(with(signs(64), vec![number("1")])), None);
    let deep = with(signs(65), vec![number("1")]);
    assert_eq!(refusal(deep), Some(TooLarge::Depth));
    let mixed = with(signs(64), vec![not(), number("1")]);
    assert_eq!(refusal(mixed), Some(TooLarge::Depth));
    // The last sign is no deeper than the operand of the one before it.
    assert_eq!(refusal(row(signs(65))), None);
    // What the operand holds is deeper still, and so is a function with its
    // brackets. The operand of a row in the row is the same.
    let half = || fraction(number("1"), number("2"));
    assert_eq!(refusal(with(signs(63), vec![half()])), None);
    assert_eq!(
        refusal(with(signs(64), vec![half()])),
        Some(TooLarge::Depth)
    );
    let call = || vec![name("f"), infix(Symbol::Application), half()];
    assert_eq!(refusal(with(signs(63), call())), None);
    assert_eq!(refusal(with(signs(64), call())), Some(TooLarge::Depth));
    let inner = with(signs(1), vec![number("1")]);
    let folded = with(signs(64), vec![inner]);
    assert_eq!(refusal(folded), Some(TooLarge::Depth));
    // The next operand starts again, and so does one after a sign that
    // stands between operands. Other signs before an operand do not count.
    let next = vec![number("1"), infix(Symbol::Plus), half()];
    assert_eq!(refusal(with(signs(64), next)), None);
    let bracket = || sign(Operator::prefix(Symbol::LeftBracket));
    assert_eq!(refusal(with(vec![bracket(); 65], vec![half()])), None);
}

#[test]
fn each_limit_says_what_it_is() {
    let messages = [TooLarge::Nodes, TooLarge::Glyphs, TooLarge::Depth].map(|why| why.to_string());
    assert_eq!(
        messages,
        [
            "the formula has more than 8192 nodes",
            "the formula has more than 65536 glyphs",
            "the formula nests deeper than 64 levels",
        ]
    );
}

/// A font whose every length is `length`, with ink from there on, but for
/// the advance width of its glyphs.
struct Extreme {
    length: i32,
    advance: i32,
}

impl MathMetrics for Extreme {
    fn units_per_em(&self, _font: u8) -> u16 {
        // A font without units counts as one with a single unit.
        0
    }

    fn constant(&self, _constant: MathConstant) -> i32 {
        self.length
    }

    fn glyph(&self, _c: char, _level: u8) -> MathGlyph {
        MathGlyph {
            font: 0,
            id: 1,
            missing: false,
        }
    }

    fn advance(&self, _glyph: MathGlyph) -> i32 {
        self.advance
    }

    fn italics_correction(&self, _glyph: MathGlyph) -> i32 {
        self.length
    }

    fn kern(&self, _glyph: MathGlyph, _corner: Corner, _height: i32) -> i32 {
        self.length
    }

    fn ink(&mut self, _glyph: MathGlyph, _size: Fx) -> Rect {
        let at = Fx::from_units(self.length);
        let size = Size::new(Fx::MAX, Fx::MAX).unwrap();
        Rect::new(Point::new(at, at), size)
    }
}

#[test]
fn every_coordinate_is_cut_to_the_largest() {
    let most = 1 << 24;
    let formula = || {
        let sum = row(vec![name("a"), infix(Symbol::Plus), text("a b")]);
        let missing = node(NodeKind::Hole(kosmo_math_model::HoleKind::MissingOperator));
        let quotient = fraction(sum, fraction(number("12"), missing));
        both(power(quotient, name("ab")), name("a"), name("b"))
    };
    for length in [i32::MIN, -1, 0, 1, 1 << 20, i32::MAX] {
        for size in [Fx::MIN, Fx::ZERO, Fx::from_units(1024), Fx::MAX] {
            let sizes = MathSizes::new([size; 3]);
            let mut font = Extreme {
                length,
                advance: length,
            };
            let boxes = lay_out(formula(), sizes, &mut font).unwrap();
            let text = boxes.text();
            for word in text.split_whitespace() {
                let Ok(number) = word.parse::<i64>() else {
                    continue;
                };
                assert!((-most..=most).contains(&number), "{length} {size:?} {text}");
            }
            // Nothing starts to the left of the formula or ends before it
            // starts.
            for index in 0..formula().count() {
                let Place { x, width, .. } = place(&boxes, index);
                assert!(x >= 0 && width >= 0, "{length} {size:?} {text}");
            }
        }
    }
    // The sizes are cut as well.
    let sizes = MathSizes::new([Fx::MIN, Fx::ZERO, Fx::MAX]);
    let units = [0, 1, 2].map(|level| sizes.at(level).units());
    assert_eq!(units, [1, 1, 1 << 24]);
}

#[test]
fn a_row_holds_an_item_that_ends_after_the_last_one() {
    // Two glyphs of 640 each that lean back by 6400, and one more.
    let mut font = Extreme {
        length: -100,
        advance: 10,
    };
    let sizes = MathSizes::new([Fx::from_units(64); 3]);
    let line = row(vec![text("ab"), infix(Symbol::Application), name("c")]);
    let boxes = lay_out(line, sizes, &mut font).unwrap();
    assert_eq!([1, 3].map(|index| place(&boxes, index).x), [0, 0]);
    assert_eq!(place(&boxes, 0).width, 1280);
}

#[test]
fn a_length_is_rounded_to_the_nearest_unit_with_ties_up() {
    use crate::sizes::{fx, pixels_up};
    // The examples of `docs/architecture.md`.
    assert_eq!(fx(530, 1024, 1000), 543);
    assert_eq!(fx(1, 500, 1000), 1);
    assert_eq!(fx(-1, 500, 1000), 0);
    assert_eq!(fx(i64::from(i32::MAX), 1 << 24, 1), 1 << 24);
    assert_eq!(fx(i64::from(i32::MIN), 1 << 24, 1), -(1 << 24));
    let pixels = [-65, -64, -63, 0, 1, 64, 65].map(pixels_up);
    assert_eq!(pixels, [-64, -64, 0, 0, 64, 64, 128]);
}
