use kosmo_sdk::kosmo_math_model::display::{Answer, ValueKind};
use kosmo_sdk::kosmo_math_model::number_format::NumberNotation;
use kosmo_sdk::kosmo_math_model::version::Versions;

use super::*;

/// The engine writes only printable characters, and whatever else a value, a
/// condition or an assumption has is written as its code point.
#[test]
fn characters_that_cannot_be_seen_are_escaped_in_every_line_of_a_value() {
    let hidden = |text: &str| format!("\u{202e}{text}@\u{7ff}");
    let item = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: hidden("x"),
            condition: Some(hidden("y")),
            assumptions: Some(hidden("z")),
        }),
    };
    let lines = value_lines(&item, true, Locale::En, NumberFormat::DEFAULT).unwrap();
    let lines: Vec<&str> = lines
        .iter()
        .map(|line| match line {
            Line::Formula(formula) => formula.name(),
            Line::Text(text, ..) => text,
        })
        .collect();
    assert_eq!(
        lines,
        [
            r"= \u{202e}x@\u{7ff}",
            r"if \u{202e}y@\u{7ff} assuming \u{202e}z@\u{7ff}"
        ]
    );
}

/// A value that is equal to the formula above stands behind `=`, also in another
/// notation, and a rounded one behind ≈ alone.
#[test]
fn a_rounded_value_is_not_equal_to_the_formula_above() {
    use NumberNotation::{Decimal, Fraction, Scientific};
    let third = "ungef\u{e4}hr 0.3333333333";
    for (text, is_equal, notation, has_sign, name) in [
        ("5/4", true, Fraction, true, "= 5/4"),
        ("5/4", true, Decimal, true, "= 1.25"),
        ("5/4", false, Decimal, false, "1.25"),
        ("1/3", true, Decimal, false, third),
        ("1/3", false, Decimal, false, third),
        (
            "1/3",
            true,
            Scientific,
            false,
            "ungef\u{e4}hr 3.333333333*10^(-1)",
        ),
        ("x/3", true, Decimal, true, "= x/3"),
    ] {
        let item = DisplayItem {
            versions: Versions::default(),
            content: Content::Value(text.to_string()),
        };
        let format = NumberFormat {
            notation,
            ..NumberFormat::DEFAULT
        };
        let tree = item.parts_in(format).unwrap()[0].tree().clone();
        let tree = if has_sign {
            after_equals(&tree).unwrap()
        } else {
            tree
        };
        let expected = MathView::within(tree, name, Locale::De, MOST_OF_FORMULA);
        let lines = value_lines(&item, is_equal, Locale::De, format).unwrap();
        let [Line::Formula(shown)] = &lines[..] else {
            panic!("{lines:?}");
        };
        assert_eq!(*shown, expected, "{text} {notation:?}");
    }
}
