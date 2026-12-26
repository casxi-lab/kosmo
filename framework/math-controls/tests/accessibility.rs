//! The accessibility node of the formula editing control in a round's
//! accessibility pass: a text input named by the name that the view gives
//! it, whose value is the text of the line with U+25A1 for each hole; that
//! of the result view, a status whose value is the lines of the result; and
//! that of the read-only formula control, a formula named by its text.

mod support;

use kosmo_math_model::display::Content;
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Snapshot, Start};
use kosmo_platform::accesskit::{NodeId, Role};
use kosmo_render::Command;
use kosmo_text::MATH;
use kosmo_types::Point;
use support::golden::tree;
use support::results::conditioned;
use support::{Calc, Checked, HEIGHT, Names, Ran, Shows, WIDTH, failed, font_set, keyed, typed};

/// The role, the name and the value of the control's node in the first
/// round over the line `text`.
fn node_over(text: &str) -> Checked<(Role, Option<String>, Option<String>)> {
    node_of(Calc::over(typed(text)?))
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
    let mut line = typed("2")?;
    line.insert_fragment(&fraction, fraction.line())
        .map_err(failed)?;
    let (_, _, value) = node_of(Calc::over(line))?;
    // The operator between 2 and the fraction is missing.
    assert_eq!(value.as_deref(), Some("2\u{25a1}((x+1)/2)"));
    Ok(())
}

#[test]
fn a_formula_in_two_dimensions_is_the_same_node() -> Checked {
    for keys in ["", "(1/2x", "x^2→+1/3⇐"] {
        let line = keyed(keys)?;
        let set = node_of(Calc::editing(line.clone()))?;
        assert_eq!(set, node_of(Calc::over(line))?, "{keys}");
    }
    // Read as a condition, the line misses a comparison too.
    let condition = Calc {
        in_two_dimensions: Some(Start::Condition),
        ..Calc::over(keyed("x^2")?)
    };
    assert_eq!(node_of(condition)?.2.as_deref(), Some("x^2\u{25a1}"));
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
