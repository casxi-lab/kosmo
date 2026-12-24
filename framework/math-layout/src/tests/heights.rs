//! How a sign is chosen or assembled for a height.

use super::*;
use crate::sizes::fx;
use crate::stretch::{MAX_PARTS, Tall, stack};
use crate::tree::{Engine, Reach};
use crate::{MathGlyph, Part};

/// What a sign is drawn with.
#[derive(Debug, PartialEq)]
enum By {
    /// Its own glyph.
    Own,
    /// The lower or the higher one of its two taller glyphs.
    Lower,
    Higher,
    /// So many parts, which reach the height or, as they are all that one
    /// sign may have, do not.
    Parts(usize),
    AllParts(usize),
}
use By::{AllParts, Higher, Lower, Own, Parts};

/// What the sign `c` is drawn with at the size 1000 for the height `need`,
/// and its height.
fn tall(c: char, need: i64) -> (By, i32) {
    let mut font = Font::default();
    let sizes = MathSizes::scaled(Fx::from_units(1000), &font);
    let tall = Engine::new(&mut font, sizes, Vec::new()).tall(c, 1000, need);
    let height = tall.reach().top - tall.reach().bottom;
    let by = match tall {
        Tall::Glyph { taller: false, .. } => Own,
        Tall::Glyph { glyph, .. } if glyph.id % 10 == 0 => Lower,
        Tall::Glyph { .. } => Higher,
        Tall::Stack { stack, .. } if stack.short => AllParts(stack.pieces.len()),
        Tall::Stack { stack, .. } => Parts(stack.pieces.len()),
    };
    (by, height)
}

/// The heights are 0, that of the own glyph and 1 more, those of the two
/// taller glyphs and 1 more, that of all parts once and 1 more, one that
/// takes each extender three times, that of as many parts as a sign may have
/// and 1 more, and the largest coordinate.
type Heights = [(i64, By, i32); 12];

#[track_caller]
fn check(c: char, heights: Heights) {
    for (need, by, height) in heights {
        assert_eq!(tall(c, need), (by, height), "{c} at {need}");
    }
}

#[test]
fn a_bracket_grows_with_one_extender_between_its_ends() {
    // The parts have 800, 300 and 800 and overlap by 20 to 100: together
    // 1860, and 280 more for each extender. 1801 takes 49 off at the two
    // joints, and 2300 is 2500 less 50 at four.
    check(
        '(',
        [
            (0, Own, 900),
            (900, Own, 900),
            (901, Lower, 1200),
            (1200, Lower, 1200),
            (1800, Higher, 1800),
            (1801, Parts(3), 1802),
            (1860, Parts(3), 1860),
            (1861, Parts(4), 1900),
            (2300, Parts(5), 2300),
            (287_740, Parts(1024), 287_740),
            (287_741, AllParts(1024), 287_740),
            (1 << 24, AllParts(1024), 287_740),
        ],
    );
    // The right bracket has glyphs of its own with the same heights.
    assert_eq!(tall(')', 2300), (Parts(5), 2300));
}

#[test]
fn a_brace_grows_on_both_sides_of_its_middle() {
    // 500, 200, 700, 200 and 500, less 20 at each of four joints: 2020, and
    // 360 more for two extenders.
    check(
        '{',
        [
            (0, Own, 900),
            (900, Own, 900),
            (901, Lower, 1300),
            (1300, Lower, 1300),
            (1800, Higher, 1800),
            (1801, Parts(5), 1804),
            (2020, Parts(5), 2020),
            (2021, Parts(7), 2026),
            (2560, Parts(9), 2564),
            (185_260, Parts(1023), 185_260),
            (185_261, AllParts(1023), 185_260),
            (1 << 24, AllParts(1023), 185_260),
        ],
    );
}

#[test]
fn a_bar_is_made_of_extenders_alone() {
    // One part has 2000, and each further one adds up to 1980.
    check(
        '|',
        [
            (0, Own, 1100),
            (1100, Own, 1100),
            (1101, Lower, 1400),
            (1400, Lower, 1400),
            (1800, Higher, 1800),
            (1801, Parts(1), 2000),
            (2000, Parts(1), 2000),
            (2001, Parts(2), 2100),
            (5000, Parts(3), 5000),
            (2_027_540, Parts(1024), 2_027_540),
            (2_027_541, AllParts(1024), 2_027_540),
            (1 << 24, AllParts(1024), 2_027_540),
        ],
    );
}

#[test]
fn a_radical_sign_grows_between_its_hook_and_its_corner() {
    // 1200, 250 and 500, less 20 at two joints: 1910, and 230 more.
    check(
        '√',
        [
            (0, Own, 900),
            (900, Own, 900),
            (901, Lower, 1200),
            (1200, Lower, 1200),
            (1800, Higher, 1800),
            (1801, Parts(3), 1830),
            (1910, Parts(3), 1910),
            (1911, Parts(4), 2020),
            (2255, Parts(5), 2258),
            (236_740, Parts(1024), 236_740),
            (236_741, AllParts(1024), 236_740),
            (1 << 24, AllParts(1024), 236_740),
        ],
    );
}

/// A part with the connectors `start` and `end` and the height `advance`.
fn part(start: i32, end: i32, advance: i32, extender: bool) -> Part {
    Part {
        glyph: MathGlyph {
            font: 0,
            id: 1,
            missing: false,
        },
        start,
        end,
        advance,
        extender,
    }
}

/// The extenders used of each kind, the heights at which the first five parts
/// stand, the height of all and whether they are short.
fn stacked(parts: &[Part], least: i64, target: i64) -> (usize, Vec<i64>, i64, bool) {
    stacked_of(MAX_PARTS, parts, least, target)
}

/// The same when a sign may have `limit` parts.
fn stacked_of(
    limit: usize,
    parts: &[Part],
    least: i64,
    target: i64,
) -> (usize, Vec<i64>, i64, bool) {
    let stack = stack(parts, least, target, limit).unwrap();
    let extenders = parts.iter().filter(|part| part.extender).count();
    let others = parts.len() - extenders;
    let bottoms = stack.pieces.iter().map(|piece| piece.bottom);
    (
        (stack.pieces.len() - others) / extenders,
        bottoms.take(5).collect(),
        stack.height,
        stack.short,
    )
}

/// The rows of the table in `docs/architecture.md`.
#[test]
fn parts_are_stacked_as_the_page_says() {
    let ends = [
        part(0, 100, 400, false),
        part(100, 100, 300, true),
        part(100, 0, 400, false),
    ];
    let heights = vec![0, 350, 600, 850, 1100];
    assert_eq!(stacked(&ends, 20, 1500), (3, heights, 1500, false));
    assert_eq!(stacked(&ends, 20, 700), (0, vec![0, 300], 700, false));
    assert_eq!(stacked(&ends, 20, 0), (0, vec![0, 300], 700, false));
    // Without extenders they are at most 780 high, at the least overlap.
    assert_eq!(stacked(&ends, 20, 780), (0, vec![0, 380], 780, false));
    // With at most 8 parts there are 6 extenders: 1060 and 5 times 280. With
    // the 1022 that a sign may have here it is 1021 times 280.
    let heights = vec![0, 380, 660, 940, 1220];
    assert_eq!(
        stacked_of(8, &ends, 20, 1_000_000),
        (6, heights.clone(), 2460, true)
    );
    assert_eq!(
        stacked(&ends, 20, 1_000_000),
        (1022, heights, 286_940, true)
    );
    let square = [
        part(0, 0, 500, false),
        part(0, 0, 200, true),
        part(0, 0, 500, false),
    ];
    let heights = vec![0, 500, 700, 900, 1100];
    assert_eq!(stacked(&square, 50, 1500), (3, heights, 1600, false));
    let brace = [
        part(0, 80, 300, false),
        part(120, 120, 200, true),
        part(80, 80, 500, false),
        part(120, 120, 200, true),
        part(80, 0, 300, false),
    ];
    let heights = vec![0, 230, 360, 490, 620];
    assert_eq!(stacked(&brace, 40, 2000), (4, heights, 2000, false));
    let alone = [part(50, 50, 300, true)];
    assert_eq!(stacked(&alone, 20, 250), (1, vec![0], 300, false));
    // An extender alone is there once, however low the sign may be.
    assert_eq!(stacked(&alone, 20, 0), (1, vec![0], 300, false));
}

#[test]
fn two_parts_overlap_by_the_shorter_connector_and_no_more_than_either() {
    // 800 high together, and 300 too much for the height 500.
    let joined = |lower: Part, upper: Part, target| {
        let (_, bottoms, height, _) = stacked(&[lower, upper], 20, target);
        (bottoms, height)
    };
    let (lower, upper) = (part(0, 100, 400, false), part(30, 0, 400, true));
    assert_eq!(joined(lower, upper, 500), (vec![0, 370], 770));
    let (lower, upper) = (part(0, 30, 400, false), part(100, 0, 400, true));
    assert_eq!(joined(lower, upper, 500), (vec![0, 370], 770));
    // The connectors are longer than the lower of the two parts, of 400 and
    // 450, which may lie wholly in the other, at its bottom or its top.
    let (lower, upper) = (part(0, 500, 400, false), part(500, 0, 450, true));
    assert_eq!(joined(lower, upper, 410), (vec![0, 0], 450));
    let (lower, upper) = (part(0, 500, 450, true), part(500, 0, 400, false));
    assert_eq!(joined(lower, upper, 410), (vec![0, 50], 450));
}

#[test]
fn parts_that_do_not_grow_are_not_stacked() {
    let end = part(0, 100, 400, false);
    let extender = part(100, 100, 300, true);
    assert_eq!(stack(&[], 20, 500, MAX_PARTS), None);
    assert_eq!(stack(&[end, end], 20, 500, MAX_PARTS), None);
    assert_eq!(
        stack(&[part(0, 0, 0, false), extender], 20, 500, MAX_PARTS),
        None
    );
    assert_eq!(
        stack(&[end, part(0, 0, -1, true)], 20, 500, MAX_PARTS),
        None
    );
    // An extender that overlaps itself wholly adds nothing.
    assert_eq!(
        stack(&[part(300, 300, 300, true)], 300, 500, MAX_PARTS),
        None
    );
    // So many other parts leave no room for an extender.
    let mut many = vec![end; 1023];
    many.push(extender);
    assert!(stack(&many, 20, 1 << 24, MAX_PARTS).is_some());
    many.push(end);
    assert_eq!(stack(&many, 20, 1 << 24, MAX_PARTS), None);
    // Their number and that of the extenders is bounded together.
    let two = [extender, end, extender];
    let stack = stack(&two, 20, 1 << 24, MAX_PARTS).unwrap();
    assert_eq!((stack.pieces.len(), stack.short), (1023, true));
}

#[test]
fn a_sign_without_parts_takes_its_largest_glyph() {
    /// The font of the tests with some of its tall glyphs.
    struct Few {
        font: Font,
        variants: usize,
        parts: Vec<Part>,
        /// Whether the sign itself is the first of its taller glyphs, one unit
        /// higher than its ink.
        own_first: bool,
    }
    impl MathMetrics for Few {
        fn units_per_em(&self, font: u8) -> u16 {
            self.font.units_per_em(font)
        }
        fn constant(&self, constant: crate::MathConstant) -> i32 {
            self.font.constant(constant)
        }
        fn x_height(&self) -> i32 {
            self.font.x_height()
        }
        fn glyph(&self, c: char, level: u8) -> MathGlyph {
            self.font.glyph(c, level)
        }
        fn advance(&self, glyph: MathGlyph) -> i32 {
            self.font.advance(glyph)
        }
        fn italics_correction(&self, glyph: MathGlyph) -> i32 {
            self.font.italics_correction(glyph)
        }
        fn kern(&self, glyph: MathGlyph, corner: crate::Corner, height: i32) -> i32 {
            self.font.kern(glyph, corner, height)
        }
        fn variants(&self, glyph: MathGlyph, out: &mut Vec<crate::Variant>) {
            self.font.variants(glyph, out);
            out.truncate(self.variants);
            if self.own_first {
                let advance = 901;
                out.insert(0, crate::Variant { glyph, advance });
            }
        }
        fn assembly(&self, _glyph: MathGlyph, out: &mut Vec<Part>) {
            out.clone_from(&self.parts);
        }
        fn min_connector_overlap(&self) -> i32 {
            self.font.min_connector_overlap()
        }
        fn ink(&mut self, glyph: MathGlyph, size: Fx) -> kosmo_types::Rect {
            self.font.ink(glyph, size)
        }
    }
    let height = |variants: usize, parts: &[Part], need: i64| {
        let mut font = Few {
            font: Font::default(),
            variants,
            parts: parts.to_vec(),
            own_first: false,
        };
        let sizes = MathSizes::new([Fx::from_units(1000); 3]);
        let tall = Engine::new(&mut font, sizes, Vec::new()).tall('(', 1000, need);
        let Reach { top, bottom } = tall.reach();
        (matches!(tall, Tall::Stack { .. }), top - bottom)
    };
    assert_eq!(height(2, &[], 5000), (false, 1800));
    assert_eq!(height(1, &[], 5000), (false, 1200));
    assert_eq!(height(0, &[], 5000), (false, 900));
    // All parts that a sign may have are 1 + 1023 or 2 + 1023 high.
    let low = |height| [part(0, 0, height, true)];
    assert_eq!(height(2, &low(1), 5000), (false, 1800));
    assert_eq!(height(0, &low(1), 5000), (true, 1024));
    // Without a taller glyph the sign itself counts, 900 high. So many
    // different extenders are there once each.
    let once = |count| vec![part(0, 0, 1, true); count];
    assert_eq!(height(0, &once(900), 5000), (false, 900));
    assert_eq!(height(0, &once(901), 5000), (true, 901));
    // Lower parts are of no use beside a glyph that is as high.
    assert_eq!(height(2, &low(2), 5000), (true, 2048));
    let as_high = [part(0, 0, 777, false), part(0, 0, 1, true)];
    assert_eq!(height(2, &as_high, 5000), (false, 1800));
    // A sign that is the first of its own taller glyphs is not taller.
    let taller = |need: i64| {
        let mut font = Few {
            font: Font::default(),
            variants: 2,
            parts: Vec::new(),
            own_first: true,
        };
        let sizes = MathSizes::new([Fx::from_units(1000); 3]);
        let tall = Engine::new(&mut font, sizes, Vec::new()).tall('(', 1000, need);
        matches!(tall, Tall::Glyph { taller: true, .. })
    };
    assert_eq!([900, 901, 902].map(taller), [false, false, true]);
}

#[test]
fn a_sign_as_high_as_it_must_be_but_for_the_rounding_is_too_low() {
    // At the size 333 the bracket is 300 high, and 901 units are 300.033.
    let sizes = MathSizes::new([Fx::from_units(333); 3]);
    let is_own = |need: i64| {
        let mut font = Font::default();
        let tall = Engine::new(&mut font, sizes, Vec::new()).tall('(', 333, need);
        matches!(tall, Tall::Glyph { taller: false, .. })
    };
    assert_eq!([900, 901].map(is_own), [true, false]);
}

#[test]
fn the_last_part_ends_where_its_own_ink_does() {
    // At the size 1001 the last part stands at 1501.5 and is 800.8 high, and
    // the whole is 2302.3 high: all three are rounded.
    let mut font = Font::default();
    let sizes = MathSizes::new([Fx::from_units(1001); 3]);
    let mut engine = Engine::new(&mut font, sizes, Vec::new());
    let tall = engine.tall('(', 1001, 2300);
    assert!(engine.draw_tall(&tall, 1001, 0, 0).is_ok());
    let last = engine.lists.pieces.last().unwrap();
    assert_eq!((last.top, tall.reach().top), (1502 + 801, 2302));
}

#[test]
fn a_sign_of_another_font_has_the_units_of_that_font() {
    // The left bracket is of a font with 2048 units. For the x it is the lower
    // one of its taller glyphs, 380 units wide, and leans by 512.
    let set = |root: Node| {
        let mut font = Font {
            foreign: true,
            ..Font::default()
        };
        set_in(root, &mut font)
    };
    let boxes = set(brackets(vec![name("x")]));
    assert_eq!(place(&boxes, 1).width, 186);
    assert_eq!(place(&boxes, 2).x, 186 + 250);
    // Its parts are 440 units wide, and those of the right one 440 of 1000.
    let boxes = set(brackets(vec![fraction(number("1"), name("x"))]));
    assert_eq!(assemblies(&boxes).len(), 2);
    assert_eq!(place(&boxes, 1).width, 215);
    assert_eq!(place(&boxes, 2).x, 215);
    assert_eq!(place(&boxes, 5).width, 440);
    // At the start of an exponent its kern counts: -90 of 2048 at the size 700.
    let boxes = set(power(name("x"), brackets(vec![name("x")])));
    assert_eq!(place(&boxes, 2).x, 570 - 31);
}

#[test]
fn a_height_beyond_all_numbers_is_the_largest() {
    assert_eq!(fx(i64::MAX, 1 << 24, 1), 1 << 24);
    assert_eq!(fx(i64::MIN, 1 << 24, 1), -(1 << 24));
    assert_eq!(tall('(', i64::MAX), (AllParts(1024), 287_740));
    assert_eq!(tall('(', i64::MIN), (Own, 900));
}
