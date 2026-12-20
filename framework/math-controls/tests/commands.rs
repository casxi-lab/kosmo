//! Rounds of the formula editing control: the commands that the minimal key
//! map gives `Left`, `Right`, `Delete` and a character become edits of the
//! line in the model; submitting and cancelling go on to the application;
//! repeats move again and releases do nothing; a character outside the
//! character set is an edit that the line rejects; a key without a
//! binding gives no frame; and a command that only bubbles up to the
//! control from a focused child below it is no edit.

mod support;

use kosmo_math_controls::Edit;
use kosmo_math_model::Rejected;
use kosmo_types::{KeyAction, KeyMeaning, NamedKey};
use kosmo_ui::{CANCEL_JOB, EVALUATE_SELECTION, ViewPass};
use support::{Calc, Checked, Ran, Shows, font_set, key, keys, press, text_of, typed};

#[test]
fn the_four_keys_of_the_minimal_key_map_become_edits_of_the_line() -> Checked {
    let mut fonts = font_set()?;
    let (mut ran, _) = Ran::first(Calc::over(typed("12")?), &mut fonts)?;
    let output = ran.round(
        vec![
            press(KeyMeaning::Named(NamedKey::LEFT)),
            press(KeyMeaning::Named(NamedKey::RIGHT)),
            press(KeyMeaning::Named(NamedKey::DELETE)),
            press(KeyMeaning::Char('7')),
        ],
        &mut fonts,
    )?;
    assert_eq!(
        ran.app.edits(),
        [
            Edit::MoveLeft,
            Edit::MoveRight,
            Edit::DeleteBackward,
            Edit::InsertChar('7')
        ]
    );
    assert_eq!(text_of(ran.app.line.items()), "17");
    assert_eq!(ran.app.line.cursor().index, 2);
    let control = ran.formula()?;
    let handled: Vec<String> = keys(&output);
    for (line, command) in handled.iter().zip([
        "kosmo.MoveLeft",
        "kosmo.MoveRight",
        "kosmo.DeleteBackward",
        "kosmo.InsertText '7'",
    ]) {
        assert!(
            line.ends_with(&format!(" handled {command} by control {control}")),
            "{line}"
        );
    }
    assert_eq!(handled.len(), 4);
    // The edit changed the model, so the view was built again and the
    // round drew a frame.
    assert_eq!(output.frames.len(), 1);
    Ok(())
}

#[test]
fn submitting_and_cancelling_go_on_to_the_application() -> Checked {
    let mut fonts = font_set()?;
    let (mut ran, _) = Ran::first(Calc::over(typed("1+2")?), &mut fonts)?;
    let before = ran.app.line.clone();
    let output = ran.round(
        vec![
            press(KeyMeaning::Named(NamedKey::EXECUTE)),
            press(KeyMeaning::Named(NamedKey::CANCEL)),
        ],
        &mut fonts,
    )?;
    assert_eq!(ran.app.commands, [EVALUATE_SELECTION, CANCEL_JOB]);
    assert!(ran.app.edits.is_empty());
    assert_eq!(ran.app.line, before);
    let lines = keys(&output);
    assert!(
        lines[0].ends_with(" handled kosmo.EvaluateSelection by app"),
        "{lines:?}"
    );
    assert!(
        lines[1].ends_with(" handled kosmo.CancelJob by app"),
        "{lines:?}"
    );
    Ok(())
}

#[test]
fn a_repeat_moves_again_and_a_release_does_nothing() -> Checked {
    let mut fonts = font_set()?;
    let (mut ran, _) = Ran::first(Calc::over(typed("123")?), &mut fonts)?;
    let left = KeyMeaning::Named(NamedKey::LEFT);
    let output = ran.round(
        vec![
            key(left, 0, KeyAction::Press),
            key(left, 0, KeyAction::Repeat),
            key(left, 0, KeyAction::Release),
        ],
        &mut fonts,
    )?;
    assert_eq!(ran.app.edits(), [Edit::MoveLeft, Edit::MoveLeft]);
    assert_eq!(ran.app.line.cursor().index, 1);
    let lines = keys(&output);
    assert!(lines[2].ends_with(" unhandled"), "{lines:?}");
    Ok(())
}

#[test]
fn a_character_outside_the_character_set_is_an_edit_that_the_line_rejects() -> Checked {
    let mut fonts = font_set()?;
    let (mut ran, _) = Ran::first(Calc::over(typed("1")?), &mut fonts)?;
    let before = ran.app.line.clone();
    ran.round(vec![press(KeyMeaning::Char(','))], &mut fonts)?;
    assert_eq!(
        ran.app.edits,
        [(Edit::InsertChar(','), Err(Rejected::Character(',')))]
    );
    assert_eq!(ran.app.line, before);
    assert_eq!(ran.app.line.version().get(), 1);
    Ok(())
}

#[test]
fn a_character_with_ctrl_has_no_binding_and_gives_no_frame() -> Checked {
    let mut fonts = font_set()?;
    let (mut ran, first) = Ran::first(Calc::over(typed("x")?), &mut fonts)?;
    assert_eq!(first.frames.len(), 1);
    let before = ran.app.line.clone();
    // Bit 0 of the HID modifiers is the left Ctrl key (`Ctrl+k` has no binding).
    let output = ran.round(
        vec![key(KeyMeaning::Char('k'), 0x0001, KeyAction::Press)],
        &mut fonts,
    )?;
    let lines = keys(&output);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ends_with(" unhandled"), "{lines:?}");
    assert!(ran.app.edits.is_empty());
    assert_eq!(ran.app.line, before);
    assert_eq!(output.view, ViewPass::Skipped);
    assert!(output.frames.is_empty());
    assert!(output.paint_errors.is_empty());
    Ok(())
}

#[test]
fn a_command_that_bubbles_up_from_a_focused_child_is_no_edit() -> Checked {
    let mut fonts = font_set()?;
    let app = Calc {
        shows: Shows::FocusedChild,
        ..Calc::over(typed("12")?)
    };
    let (mut ran, _) = Ran::first(app, &mut fonts)?;
    let formula = ran.formula()?;
    let tree = ran.runtime.tree();
    let child = tree.focused().ok_or("no focused control")?;
    assert_eq!(tree.parent(child), Some(formula));
    let before = ran.app.line.clone();
    // The child handles no command, so `Left` reaches the formula editing
    // control in the bubble phase, which it leaves to the application.
    let output = ran.round(vec![press(KeyMeaning::Named(NamedKey::LEFT))], &mut fonts)?;
    assert!(ran.app.edits.is_empty());
    assert_eq!(ran.app.line, before);
    let lines = keys(&output);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ends_with(" unhandled kosmo.MoveLeft"), "{lines:?}");
    Ok(())
}
