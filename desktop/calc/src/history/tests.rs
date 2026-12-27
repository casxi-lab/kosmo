use kosmo_sdk::kosmo_math_model::display::{Answer, ValueKind};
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
            Line::Text(text, _) => text,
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
