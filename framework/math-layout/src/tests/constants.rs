//! Every constant is read: a formula for each, of which a number changes as
//! the constant says.

use super::font::constant;
use super::*;
use crate::MathConstant;

fn square() -> Node {
    power(name("x"), number("2"))
}

fn half() -> Node {
    fraction(number("1"), number("2"))
}

/// The cube root of 2. Its nodes are the root, the 3 and the 2.
fn cube_root() -> Node {
    root_of(number("2"), number("3"))
}

/// How far the node `inner` is above the node `outer`.
fn above(boxes: &MathBoxes, inner: usize, outer: usize) -> i32 {
    place(boxes, inner).rise - place(boxes, outer).rise
}

/// A constant with another value, a formula, a number of its boxes and what
/// that is before and after the change.
type Case = (
    MathConstant,
    i32,
    fn() -> Node,
    fn(&MathBoxes) -> i32,
    [i32; 2],
);

/// The numbers are those of the rules by hand. Baselines are rounded up to
/// multiples of 64.
const CASES: [Case; 29] = [
    // A digit of level 1 is 580 wide: 580 * 0.7 and 580 * 0.8.
    (
        MathConstant::ScriptPercentScaleDown,
        80,
        square,
        |boxes| place(boxes, 2).width,
        [406, 464],
    ),
    // One of level 2 is 600 wide.
    (
        MathConstant::ScriptScriptPercentScaleDown,
        60,
        || power(name("x"), square()),
        |boxes| place(boxes, 4).width,
        [330, 360],
    ),
    // The top of the line is half its thickness above the axis.
    (
        MathConstant::AxisHeight,
        300,
        half,
        |boxes| rules_of(boxes)[0][1],
        [275, 325],
    ),
    // max(150, 497 - 340) = 157 and 270.
    (
        MathConstant::SubscriptShiftDown,
        270,
        || indexed(name("x"), number("2")),
        |boxes| place(boxes, 2).rise,
        [-192, -320],
    ),
    // 497 - 200 = 297.
    (
        MathConstant::SubscriptTopMax,
        200,
        || indexed(name("x"), number("2")),
        |boxes| place(boxes, 2).rise,
        [-192, -320],
    ),
    // The denominator is 704 below: 704 + 160 = 864 and 704 + 400 = 1104.
    (
        MathConstant::SubscriptBaselineDropMin,
        400,
        || indexed(half(), number("2")),
        |boxes| place(boxes, 4).rise,
        [-896, -1152],
    ),
    (
        MathConstant::SuperscriptShiftUp,
        460,
        square,
        |boxes| place(boxes, 2).rise,
        [384, 512],
    ),
    // In a denominator.
    (
        MathConstant::SuperscriptShiftUpCramped,
        390,
        || fraction(number("1"), square()),
        |boxes| above(boxes, 4, 2),
        [320, 448],
    ),
    // The fraction reaches 320 below its baseline: 430 and 570.
    (
        MathConstant::SuperscriptBottomMin,
        250,
        || power(name("x"), half()),
        |boxes| place(boxes, 2).rise,
        [448, 576],
    ),
    // The numerator reaches 704 + 700 above: 1174 and 1374.
    (
        MathConstant::SuperscriptBaselineDropMax,
        30,
        || power(half(), name("x")),
        |boxes| place(boxes, 4).rise,
        [1216, 1408],
    ),
    // The gap is 360 - (497 - 157) = 20, and the superscript is higher than
    // 345 already: 157 + 170 = 327 and 157 + 480 = 637.
    (
        MathConstant::SubSuperscriptGapMin,
        500,
        || both(name("x"), number("1"), number("2")),
        |boxes| place(boxes, 2).rise,
        [-384, -640],
    ),
    // It is raised by 60 of the 170 that are missing: 420.
    (
        MathConstant::SuperscriptBottomMaxWithSubscript,
        420,
        || both(name("x"), number("1"), number("2")),
        |boxes| place(boxes, 3).rise,
        [384, 448],
    ),
    // 540 + 30 + 406 and the space.
    (
        MathConstant::SpaceAfterScript,
        95,
        square,
        |boxes| place(boxes, 0).width,
        [1021, 1071],
    ),
    // At level 1, whose fraction is compact: 400 * 0.7 = 280 and 350.
    (
        MathConstant::FractionNumeratorShiftUp,
        500,
        || power(name("x"), half()),
        |boxes| above(boxes, 3, 2),
        [320, 384],
    ),
    (
        MathConstant::FractionNumeratorDisplayStyleShiftUp,
        780,
        half,
        |boxes| place(boxes, 1).rise,
        [704, 832],
    ),
    // -105 + 396 = 291 is more than 380 * 0.7, and less than 580 * 0.7.
    (
        MathConstant::FractionDenominatorShiftDown,
        580,
        || power(name("x"), half()),
        |boxes| above(boxes, 4, 2),
        [-320, -448],
    ),
    (
        MathConstant::FractionDenominatorDisplayStyleShiftDown,
        790,
        half,
        |boxes| place(boxes, 2).rise,
        [-704, -832],
    ),
    // (250 + 25 + 200) * 0.7 = 332.5.
    (
        MathConstant::FractionNumeratorGapMin,
        200,
        || power(name("x"), half()),
        |boxes| above(boxes, 3, 2),
        [320, 384],
    ),
    // 250 + 25 + 500.
    (
        MathConstant::FractionNumDisplayStyleGapMin,
        500,
        half,
        |boxes| place(boxes, 1).rise,
        [704, 832],
    ),
    (
        MathConstant::FractionRuleThickness,
        80,
        half,
        |boxes| rules_of(boxes)[0][3],
        [50, 80],
    ),
    // (25 + 200 - 250) * 0.7 + 396 = 379, after rounding -17.5 up.
    (
        MathConstant::FractionDenominatorGapMin,
        200,
        || power(name("x"), half()),
        |boxes| above(boxes, 4, 2),
        [-320, -384],
    ),
    // 25 + 300 - 250 + 700.
    (
        MathConstant::FractionDenomDisplayStyleGapMin,
        300,
        half,
        |boxes| place(boxes, 2).rise,
        [-704, -832],
    ),
    // In a denominator: 700 + 65 + 40 and 700 + 365 + 40 are needed, and the
    // sign has 900 and 1200.
    (
        MathConstant::RadicalVerticalGap,
        365,
        || fraction(number("1"), root(number("2"))),
        |boxes| rules_of(boxes)[1][1] - place(boxes, 2).rise,
        [892, 1156],
    ),
    // 700 + 155 + 40 and 700 + 455 + 40.
    (
        MathConstant::RadicalDisplayStyleVerticalGap,
        455,
        cube_root,
        |boxes| rules_of(boxes)[0][1],
        [956, 1220],
    ),
    (
        MathConstant::RadicalRuleThickness,
        340,
        cube_root,
        |boxes| rules_of(boxes)[0][3],
        [40, 340],
    ),
    // 956 + 35 is less than the 640 + 396 of the degree, 956 + 135 is more.
    (
        MathConstant::RadicalExtraAscender,
        135,
        cube_root,
        |boxes| place(boxes, 0).ink[0],
        [1036, 1091],
    ),
    // A negative one counts as none.
    (
        MathConstant::RadicalKernBeforeDegree,
        -100,
        cube_root,
        |boxes| place(boxes, 1).x,
        [280, 0],
    ),
    // The degree is 330 wide and the sign 500: 280 + 330 - 420 is less than
    // the 280 where the degree starts, and 280 + 330 - 220 = 390.
    (
        MathConstant::RadicalKernAfterDegree,
        -220,
        cube_root,
        |boxes| place(boxes, 2).x,
        [780, 890],
    ),
    // The sign is 900 high: 558 and 810, and its bottom is 56 high.
    (
        MathConstant::RadicalDegreeBottomRaisePercent,
        90,
        cube_root,
        |boxes| place(boxes, 1).rise,
        [640, 896],
    ),
];

#[test]
fn every_constant_changes_the_formula_that_reads_it() {
    let listed: Vec<MathConstant> = CASES.iter().map(|case| case.0).collect();
    assert_eq!(listed, MathConstant::ALL);
    for (name, value, formula, number, [before, after]) in CASES {
        assert_eq!(number(&set(formula())), before, "{name:?}");
        let mut font = Font {
            changed: Some((name, value)),
            ..Font::default()
        };
        assert_eq!(number(&set_in(formula(), &mut font)), after, "{name:?}");
    }
}

#[test]
fn no_two_constants_of_the_font_are_equal() {
    let mut values: Vec<i32> = MathConstant::ALL.iter().map(|c| constant(*c)).collect();
    values.sort_unstable();
    values.dedup();
    assert_eq!(values.len(), MathConstant::ALL.len());
}
