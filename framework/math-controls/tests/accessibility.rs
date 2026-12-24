//! The accessibility node of the formula editing control in a round's
//! accessibility pass: a text input named by the name that the view gives
//! it, whose value is the text of the line with U+25A1 for each hole.

mod support;

use kosmo_platform::accesskit::{NodeId, Role};
use support::{Calc, Checked, Names, Ran, font_set, typed};

/// The role, the name and the value of the control's node in the first
/// round over the line `text`.
fn node_over(text: &str) -> Checked<(Role, Option<String>, Option<String>)> {
    node_of(Calc::over(typed(text)?))
}

/// The role, the name and the value of the control's node in the first
/// round of `app`.
fn node_of(app: Calc) -> Checked<(Role, Option<String>, Option<String>)> {
    let mut fonts = font_set()?;
    let (ran, output) = Ran::first(app, &mut fonts)?;
    let [(_, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    let id = NodeId(ran.formula()?.to_bits());
    let (_, node) = update
        .nodes
        .iter()
        .find(|(node, _)| *node == id)
        .ok_or_else(|| format!("no node {id:?} in the update"))?;
    Ok((
        node.role(),
        node.label().map(str::to_string),
        node.value().map(str::to_string),
    ))
}

#[test]
fn the_control_is_a_text_input_named_by_its_name() -> Checked {
    assert_eq!(
        node_over("1+2")?,
        (
            Role::TextInput,
            Some("Input".to_string()),
            Some("1+2".to_string())
        )
    );
    Ok(())
}

#[test]
fn the_node_takes_the_name_that_the_view_gives_the_control() -> Checked {
    let app = Calc {
        names: Names {
            formula: "Expression",
            ..Names::default()
        },
        ..Calc::over(typed("1+2")?)
    };
    let (_, name, _) = node_of(app)?;
    assert_eq!(name.as_deref(), Some("Expression"));
    Ok(())
}

#[test]
fn each_hole_is_written_as_a_white_square_in_the_value() -> Checked {
    for (text, value) in [
        ("1/", "1/\u{25a1}"),
        ("+", "\u{25a1}+\u{25a1}"),
        ("(", "(\u{25a1}\u{25a1}"),
        ("2x", "2\u{25a1}x"),
        ("rootn(8)", "rootn(8\u{25a1})"),
        ("piecewise(x,1,2)", "piecewise(x\u{25a1},1,2)"),
        ("", "\u{25a1}"),
    ] {
        let (_, _, found) = node_over(text)?;
        assert_eq!(found.as_deref(), Some(value), "{text:?}");
    }
    Ok(())
}
