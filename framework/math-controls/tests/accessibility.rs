//! The accessibility node of the formula editing control in a round's
//! accessibility pass: a text input named by the name that the view gives
//! it, whose value is the text of the line with U+25A1 for each hole and whose
//! description says what is wrong and where the cursor is; that
//! of the result view, a status whose value is the lines of the result; and
//! that of the read-only formula control, a formula named by its text.

mod support;

use kosmo_math_model::display::Content;
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Place, Snapshot, Start};
use kosmo_platform::accesskit::{Invalid, NodeId, Role};
use kosmo_render::Command;
use kosmo_text::MATH;
use kosmo_types::Point;
use support::golden::tree;
use support::results::conditioned;
use support::{Calc, Checked, HEIGHT, Names, Ran, Shows, WIDTH, failed, font_set, keyed};

/// The role, the name and the value of the control's node in the first
/// round over the line `text`.
fn node_over(text: &str) -> Checked<(Role, Option<String>, Option<String>)> {
    node_of(Calc::over(keyed(text)?))
}

/// The role, the name and the value of the control's node in the first
/// round of `app`.
fn node_of(app: Calc) -> Checked<(Role, Option<String>, Option<String>)> {
    node_on(app, WIDTH, HEIGHT)
}

/// The same on a surface of `width` × `height` pixels.
fn node_on(app: Calc, width: u32, height: u32) -> Checked<(Role, Option<String>, Option<String>)> {
    let mut fonts = font_set()?;
    let (ran, output) = Ran::first_on(app, width, height, &mut fonts)?;
    let [(_, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    let widget = if ran.app.math.is_some() {
        ran.math()?.0.widget
    } else {
        ran.formula()?
    };
    let id = NodeId(widget.to_bits());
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
        ..Calc::over(keyed("1+2")?)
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
        ("sin(", "sin(\u{25a1}\u{25a1}"),
        ("rootn(8)", "rootn(8, \u{25a1})"),
        ("piecewise(x,1,2)", "piecewise(x\u{25a1}, 1, 2)"),
        ("", "\u{25a1}"),
        // An invalid line shows its holes too.
        ("1)+", "1)+\u{25a1}"),
    ] {
        let (_, _, found) = node_over(text)?;
        assert_eq!(found.as_deref(), Some(value), "{text:?}");
    }
    Ok(())
}

#[test]
fn a_template_is_written_as_the_characters_that_it_stands_for() -> Checked {
    let fraction = Snapshot::read_templates("(x+1)/2", Start::Input)
        .map_err(failed)?
        .ok_or("the text is complete")?;
    let mut line = keyed("2")?;
    line.insert_fragment(&fraction, fraction.line())
        .map_err(failed)?;
    let (_, _, value) = node_of(Calc::over(line))?;
    // The operator between 2 and the fraction is missing.
    assert_eq!(value.as_deref(), Some("2\u{25a1}((x+1)/2)"));
    // Read as a condition, a value misses a comparison.
    let condition = Calc {
        start: Some(Start::Condition),
        ..Calc::over(keyed("x^2")?)
    };
    assert_eq!(node_of(condition)?.2.as_deref(), Some("x^2\u{25a1}"));
    Ok(())
}

#[test]
fn the_description_says_where_the_cursor_is() -> Checked {
    for (keys, place) in [
        ("x+1", "cursor.in_line"),
        ("1←/2", "cursor.in_numerator"),
        ("1/2", "cursor.in_denominator"),
        ("1/2←←", "cursor.in_numerator"),
        ("x^2", "cursor.in_exponent"),
        ("x^2→", "cursor.in_line"),
        // The innermost slot, and before that a hole.
        ("1/x^2", "cursor.in_exponent"),
        ("1/x^2→", "cursor.in_denominator"),
        ("1/", "cursor.at_hole"),
        ("1/←", "cursor.in_numerator"),
        ("x^", "cursor.at_hole"),
        ("Sx", "cursor.in_radicand"),
        ("Sx→", "cursor.in_line"),
        ("S", "cursor.at_hole"),
        ("Nx", "cursor.in_radicand"),
        ("Nx←←3", "cursor.in_degree"),
        ("Ax", "cursor.in_absolute"),
        ("Px>0", "cursor.in_condition"),
        ("P←x", "cursor.in_value"),
        ("P→x", "cursor.in_otherwise"),
        // A value in the condition misses a comparison at its end.
        ("Px", "cursor.at_hole"),
        ("Px←", "cursor.in_condition"),
        ("Sx^2", "cursor.in_exponent"),
        ("2x←", "cursor.at_hole"),
        ("", "cursor.at_hole"),
    ] {
        let mut fonts = font_set()?;
        let (ran, output) = Ran::first(Calc::over(keyed(keys)?), &mut fonts)?;
        let id = NodeId(ran.formula()?.to_bits());
        let [(_, update)] = output.accessibility.as_slice() else {
            return Err(format!("not one update: {:?}", output.accessibility));
        };
        let node = update.nodes.iter().find(|(node, _)| *node == id);
        let (_, node) = node.ok_or("no node of the control")?;
        assert_eq!(node.description(), Some(place), "{keys}");
        assert_eq!(node.role(), Role::TextInput);
    }
    Ok(())
}

#[test]
fn an_error_makes_the_node_invalid_and_comes_first_in_its_description() -> Checked {
    let mut fonts = font_set()?;
    for (error, invalid, description) in [
        (None, None, "cursor.in_denominator"),
        (
            Some((Place::Line, "DivisionByZero")),
            Some(Invalid::True),
            "DivisionByZero\ncursor.in_denominator",
        ),
    ] {
        let app = Calc {
            error,
            ..Calc::over(keyed("1/0")?)
        };
        let (ran, output) = Ran::first(app, &mut fonts)?;
        let id = NodeId(ran.formula()?.to_bits());
        let updates = output.accessibility.iter();
        let mut nodes = updates.flat_map(|(_, update)| &update.nodes);
        let (_, node) = nodes.find(|(node, _)| *node == id).ok_or("no node")?;
        assert_eq!(node.invalid(), invalid);
        assert_eq!(node.description(), Some(description));
        assert_eq!(node.value(), Some("1/0"));
    }
    Ok(())
}

#[test]
fn a_result_is_a_status_with_the_same_lines_in_two_dimensions_and_as_text() -> Checked {
    let mut fonts = font_set()?;
    // The value is a formula, broken into lines on the narrow surface, and so is
    // the condition with one root. One with 70 nests too deep and is a text.
    for (roots, is_formula) in [(1, true), (70, false)] {
        let condition = format!("{}x{} != 0", "sqrt(".repeat(roots), ")".repeat(roots));
        let mut item = conditioned();
        if let Content::Answer(answer) = &mut item.content {
            answer.condition = Some(condition.clone());
        }
        let lines = format!(
            "function-value (source 0, settings 0): log(x)\n\
             condition (source 0, settings 0): {condition}\n\
             assumptions (source 0, settings 0): x: real"
        );
        let app = || Calc::with_result(item.clone(), Versions::default(), Shows::Result);
        for width in [1_000, 20] {
            let (_, output) = Ran::first_on(app()?, width, 200, &mut fonts)?;
            let [(_, list, _)] = output.frames.as_slice() else {
                return Err(format!("not one frame: {:?}", output.record.lines()));
            };
            let signs = list.commands().iter().map(|command| match command {
                Command::Glyphs { font, glyphs, .. } if *font == MATH => glyphs.len(),
                _ => 0,
            });
            // The six signs of the value are always there.
            assert_eq!(signs.sum::<usize>() > 6, is_formula, "{roots} {width}");
            let (role, name, value) = node_on(app()?, width, 200)?;
            assert_eq!((role, name.as_deref()), (Role::Status, Some("Result")));
            assert_eq!(value.as_deref(), Some(&*lines), "{roots} {width}");
        }
    }
    Ok(())
}

#[test]
fn a_read_only_formula_is_named_by_the_formula_written_in_one_line() -> Checked {
    for (formula, line) in [
        ("quadratic-formula", "(-b + sqrt(b^2 - 4*a*c))/(2*a)"),
        ("piecewise", "piecewise(x > 0, x, -x)"),
    ] {
        let app = Calc::with_math(PresentationTree::new(tree(formula)?), Point::default());
        assert_eq!(node_of(app)?, (Role::Math, Some(line.to_string()), None));
    }
    Ok(())
}
