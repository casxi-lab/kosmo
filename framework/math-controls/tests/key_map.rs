//! The keys of the minimal key map that the formula editing control
//! handles, each pressed in an event script that the script runner
//! replays on the headless backend: the command of the key becomes one
//! edit, and the line in the model equals the line built directly with the
//! method of `EditBuffer` that the edit names, field by field.

mod support;

use kosmo_math_controls::Edit;
use kosmo_math_model::EditBuffer;
use support::script::{LineDriver, run};
use support::{Checked, failed, keyed};

/// Runs the script `name` over `line` and checks that the one key press
/// of the script was handled by the formula editing control as `command`,
/// that the application applied `edit` alone, and that its line is then
/// `expected`.
fn presses_to(
    name: &str,
    line: EditBuffer,
    command: &str,
    edit: Edit,
    expected: &EditBuffer,
) -> Checked {
    let (driver, record) = run(name, line)?;
    let LineDriver { shell, .. } = &driver;
    let presses = driver.presses();
    let [press] = presses.as_slice() else {
        return Err(format!("not one press: {presses:?}"));
    };
    assert!(
        press.contains(&format!(" handled {command} by control ")),
        "{press}"
    );
    assert_eq!(shell.app().edits(), [edit]);
    assert_eq!(&shell.app().line, expected);
    assert_eq!(shell.app().line.completeness(), expected.completeness());
    assert_eq!(record.checkpoints().len(), 1);
    Ok(())
}

#[test]
fn left_moves_the_cursor_from_the_end_of_12_to_1() -> Checked {
    let mut expected = keyed("12")?;
    expected.move_left();
    assert_eq!(expected.cursor().index, 1);
    presses_to(
        "left",
        keyed("12")?,
        "kosmo.MoveLeft",
        Edit::MoveLeft,
        &expected,
    )
}

#[test]
fn right_moves_the_cursor_from_the_start_of_12_to_1() -> Checked {
    let mut line = keyed("12")?;
    line.move_to_start();
    let mut expected = line.clone();
    expected.move_right();
    assert_eq!(expected.cursor().index, 1);
    presses_to("right", line, "kosmo.MoveRight", Edit::MoveRight, &expected)
}

#[test]
fn delete_at_the_end_of_12_leaves_1() -> Checked {
    let mut expected = keyed("12")?;
    expected.delete_backward().map_err(failed)?;
    assert_eq!(support::text_of(&expected), "1");
    presses_to(
        "delete",
        keyed("12")?,
        "kosmo.DeleteBackward",
        Edit::DeleteBackward,
        &expected,
    )
}

#[test]
fn a_character_at_the_end_of_1_plus_inserts_one_character() -> Checked {
    let mut expected = keyed("1+")?;
    expected.type_char('7').map_err(failed)?;
    assert_eq!(support::text_of(&expected), "1+7");
    presses_to(
        "character",
        keyed("1+")?,
        "kosmo.InsertText '7'",
        Edit::TypeChar('7'),
        &expected,
    )
}

/// A `(` completes the name of a function to its template, which is a second
/// edit of the line. Behind any other name it is one character.
#[test]
fn a_left_bracket_behind_the_name_of_a_function_makes_its_template() -> Checked {
    for (name, path, edits) in [
        ("sqrt", "0.radicand.0", 2),
        ("rootn", "0.radicand.0", 2),
        ("abs", "0.content.0", 2),
        ("piecewise", "0.condition.0", 2),
        ("absx", "5", 1),
        ("sin", "4", 1),
    ] {
        let mut line = keyed(name)?;
        let version = line.version().get();
        Edit::TypeChar('(').apply(&mut line).map_err(failed)?;
        assert_eq!(line.cursor_path(), path);
        assert_eq!(line.version().get(), version + edits, "{name}");
    }
    Ok(())
}
