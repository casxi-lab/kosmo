//! The incomplete inputs of one-line editing, each built from an empty
//! line by the keys of an event script that the script runner replays on
//! the headless backend through the formula editing control: the line in
//! the model equals the line built directly with the methods of
//! `EditBuffer`, field by field, with the same holes; and two runs of the
//! script write the same record, pixel digests included.
//!
//! "To the start of the line" has no key in the minimal key map, so the
//! scripts press `Left` as often instead, and the lines built directly use
//! `EditBuffer::move_to_start`.

mod support;

use kosmo_math_model::HoleKind::{EmptyLine, MissingOperand, MissingOperator, MissingRightBracket};
use kosmo_math_model::{Completeness, EditBuffer, HoleKind, Rejected};
use support::script::run_twice;
use support::{Checked, failed, text_of};

/// Types each character of `keys` at the cursor of `line`.
fn type_keys(line: &mut EditBuffer, keys: &str) -> Result<(), Rejected> {
    keys.chars().try_for_each(|c| line.insert_char(c))
}

/// The holes of `line` as (kind, index) pairs; none for a complete or
/// invalid line.
fn holes(line: &EditBuffer) -> Vec<(HoleKind, usize)> {
    match line.completeness() {
        Completeness::Incomplete(holes) => holes
            .iter()
            .map(|hole| (hole.kind, hole.position.index))
            .collect(),
        Completeness::Complete | Completeness::Invalid(_) => Vec::new(),
    }
}

/// Runs the script `name` twice and checks that the line of the model
/// equals `expected`, built directly, whose items are `items` and whose
/// holes are `expected_holes`; every key press of the script was handled
/// by the formula editing control.
fn builds(
    name: &str,
    expected: &EditBuffer,
    items: &str,
    expected_holes: &[(HoleKind, usize)],
) -> Checked {
    assert_eq!(text_of(expected.items()), items);
    assert_eq!(holes(expected), expected_holes);
    let driver = run_twice(name)?;
    let line = &driver.shell.app().line;
    assert_eq!(line, expected);
    assert_eq!(line.completeness(), expected.completeness());
    let presses = driver.presses();
    assert!(!presses.is_empty());
    for press in &presses {
        assert!(press.contains(" by control "), "{press}");
    }
    assert_eq!(driver.shell.app().edits.len(), presses.len());
    Ok(())
}

#[test]
fn one_over_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "1/").map_err(failed)?;
    builds("one-over-a-hole", &line, "1/", &[(MissingOperand, 2)])
}

#[test]
fn a_hole_plus_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "+").map_err(failed)?;
    builds(
        "a-hole-plus-a-hole",
        &line,
        "+",
        &[(MissingOperand, 0), (MissingOperand, 1)],
    )
}

#[test]
fn x_to_the_power_of_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "x^").map_err(failed)?;
    builds(
        "x-to-the-power-of-a-hole",
        &line,
        "x^",
        &[(MissingOperand, 2)],
    )
}

#[test]
fn a_left_bracket_before_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "(").map_err(failed)?;
    builds(
        "a-left-bracket-before-a-hole",
        &line,
        "(",
        &[(MissingOperand, 1), (MissingRightBracket, 1)],
    )
}

#[test]
fn an_unclosed_bracket_after_deleting_the_right_one() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "(1+2)").map_err(failed)?;
    line.delete_backward().map_err(failed)?;
    builds(
        "an-unclosed-bracket",
        &line,
        "(1+2",
        &[(MissingRightBracket, 4)],
    )
}

#[test]
fn an_empty_line_after_deleting_its_only_item() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "1").map_err(failed)?;
    line.delete_backward().map_err(failed)?;
    builds("an-empty-line", &line, "", &[(EmptyLine, 0)])
}

#[test]
fn a_number_before_a_name_misses_an_operator() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "x").map_err(failed)?;
    line.move_to_start();
    type_keys(&mut line, "2").map_err(failed)?;
    builds(
        "a-number-before-a-name",
        &line,
        "2x",
        &[(MissingOperator, 1)],
    )
}

#[test]
fn a_number_before_a_bracket_misses_an_operator() -> Checked {
    // The cursor after `*`: to the start of the line, and two to the right.
    let mut line = EditBuffer::new();
    type_keys(&mut line, "2*(x+1)").map_err(failed)?;
    line.move_to_start();
    line.move_right();
    line.move_right();
    line.delete_backward().map_err(failed)?;
    builds(
        "a-number-before-a-bracket",
        &line,
        "2(x+1)",
        &[(MissingOperator, 1)],
    )
}

#[test]
fn a_unary_minus_before_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "-").map_err(failed)?;
    builds(
        "a-unary-minus-before-a-hole",
        &line,
        "-",
        &[(MissingOperand, 1)],
    )
}

#[test]
fn one_plus_a_unary_minus_before_a_hole() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "1+-").map_err(failed)?;
    builds(
        "one-plus-a-unary-minus-before-a-hole",
        &line,
        "1+-",
        &[(MissingOperand, 3)],
    )
}

#[test]
fn a_left_bracket_typed_before_a_closed_pair() -> Checked {
    let mut line = EditBuffer::new();
    type_keys(&mut line, "(1)").map_err(failed)?;
    line.move_to_start();
    type_keys(&mut line, "(").map_err(failed)?;
    builds(
        "a-left-bracket-before-a-closed-pair",
        &line,
        "((1)",
        &[(MissingRightBracket, 4)],
    )
}
