//! The incomplete inputs, each built from an empty line by the keys of an
//! event script that the script runner replays on the headless backend through
//! the formula editing control: the line in the model equals the line built
//! directly with the methods of `EditBuffer`, field by field, with the same
//! holes; and two runs of the script write the same record, pixel digests
//! included.

mod support;

use kosmo_math_model::HoleKind::{EmptyLine, MissingOperand, MissingOperator, MissingRightBracket};
use kosmo_math_model::{Completeness, HoleKind};
use support::script::run_twice;
use support::{Checked, keyed, text_of};

/// Runs the script `name` twice and checks that the line of the model equals
/// the one in which `keys` were pressed, whose text is `text` and whose holes
/// are `holes`; every key press of the script was handled by the formula
/// editing control.
fn builds(name: &str, keys: &str, text: &str, holes: &[HoleKind]) -> Checked {
    let expected = keyed(keys)?;
    assert_eq!(text_of(&expected), text);
    let Completeness::Incomplete(found) = expected.completeness() else {
        return Err(format!("{text} is not incomplete"));
    };
    let found: Vec<HoleKind> = found.iter().map(|hole| hole.kind).collect();
    assert_eq!(found, holes, "{text}");
    let driver = run_twice(name)?;
    let line = &driver.shell.app().line;
    assert_eq!(line, &expected);
    assert_eq!(line.completeness(), expected.completeness());
    let presses = driver.presses();
    assert_eq!(presses.len(), keys.chars().count());
    for press in &presses {
        assert!(press.contains(" by control "), "{press}");
    }
    assert_eq!(driver.shell.app().edits.len(), presses.len());
    Ok(())
}

#[test]
fn one_over_a_hole() -> Checked {
    builds("one-over-a-hole", "1/", "1/\u{25a1}", &[MissingOperand])
}

#[test]
fn a_hole_plus_a_hole() -> Checked {
    builds(
        "a-hole-plus-a-hole",
        "+",
        "\u{25a1}+\u{25a1}",
        &[MissingOperand, MissingOperand],
    )
}

#[test]
fn x_to_the_power_of_a_hole() -> Checked {
    builds(
        "x-to-the-power-of-a-hole",
        "x^",
        "x^\u{25a1}",
        &[MissingOperand],
    )
}

#[test]
fn a_left_bracket_before_a_hole() -> Checked {
    builds(
        "a-left-bracket-before-a-hole",
        "(",
        "(\u{25a1}\u{25a1}",
        &[MissingOperand, MissingRightBracket],
    )
}

#[test]
fn an_unclosed_bracket_after_deleting_the_right_one() -> Checked {
    builds(
        "an-unclosed-bracket",
        "(1+2)⌫",
        "(1+2\u{25a1}",
        &[MissingRightBracket],
    )
}

#[test]
fn an_empty_line_after_deleting_its_only_item() -> Checked {
    builds("an-empty-line", "1⌫", "\u{25a1}", &[EmptyLine])
}

#[test]
fn a_number_before_a_name_misses_an_operator() -> Checked {
    builds(
        "a-number-before-a-name",
        "x←2",
        "2\u{25a1}x",
        &[MissingOperator],
    )
}

#[test]
fn a_number_before_a_bracket_misses_an_operator() -> Checked {
    builds(
        "a-number-before-a-bracket",
        "2*(x+1)←←←←←⌫",
        "2\u{25a1}(x+1)",
        &[MissingOperator],
    )
}

#[test]
fn a_unary_minus_before_a_hole() -> Checked {
    builds(
        "a-unary-minus-before-a-hole",
        "-",
        "-\u{25a1}",
        &[MissingOperand],
    )
}

#[test]
fn one_plus_a_unary_minus_before_a_hole() -> Checked {
    builds(
        "one-plus-a-unary-minus-before-a-hole",
        "1+-",
        "1+-\u{25a1}",
        &[MissingOperand],
    )
}

#[test]
fn a_left_bracket_typed_before_a_closed_pair() -> Checked {
    builds(
        "a-left-bracket-before-a-closed-pair",
        "(1)←←←(",
        "((1)\u{25a1}",
        &[MissingRightBracket],
    )
}

#[test]
fn a_function_with_a_template_and_a_left_bracket() -> Checked {
    let hole = MissingOperand;
    for (name, keys, text, holes) in [
        (
            "an-empty-square-root",
            "sqrt(",
            "sqrt(\u{25a1})",
            &[hole][..],
        ),
        (
            "an-empty-nth-root",
            "rootn(",
            "rootn(\u{25a1}, \u{25a1})",
            &[hole; 2],
        ),
        ("an-empty-absolute-value", "abs(", "abs(\u{25a1})", &[hole]),
        (
            "an-empty-piecewise-value",
            "piecewise(",
            "piecewise(\u{25a1}, \u{25a1}, \u{25a1})",
            &[hole; 3],
        ),
    ] {
        builds(name, keys, text, holes)?;
    }
    Ok(())
}
