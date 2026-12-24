//! What the formula editing control draws: every character of the
//! character set as one glyph of Fira Mono, one advance apart on a line;
//! the marks of holes and the cursor in their colour tokens; a hole and the
//! cursor on the second line of a line broken in two drawn on that line;
//! and the same line drawn twice as the same display list.

mod support;

use kosmo_render::{Command, DisplayList, PathElement};
use kosmo_types::Fx;
use kosmo_ui::{ColorToken, Output, TOKENS};
use support::{Calc, Checked, Ran, font_set, typed};

/// The 77 characters of the character set of a line.
const CHARACTER_SET: &str =
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_.,+-*/^=<>!() ";

/// The one frame of `output`.
fn frame(output: &Output) -> Checked<&DisplayList> {
    match output.frames.as_slice() {
        [(_, list, _)] => Ok(list),
        _ => Err(format!("not one frame: {:?}", output.record.lines())),
    }
}

/// The commands of `list`.
fn drawn(list: &DisplayList) -> Vec<&Command> {
    list.commands().iter().collect()
}

/// The glyph runs of `commands` in the colour token `token`, each as the
/// x origins of its glyphs.
fn runs(commands: &[&Command], token: ColorToken) -> Vec<Vec<Fx>> {
    let color = TOKENS.color(token);
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs {
                color: c, glyphs, ..
            } if *c == color => Some(glyphs.iter().map(|glyph| glyph.origin.x).collect()),
            _ => None,
        })
        .collect()
}

/// The commands of `commands` other than glyph runs, as their colour
/// tokens and kinds.
fn shapes(commands: &[&Command]) -> Vec<(&'static str, Option<ColorToken>)> {
    let token = |color| {
        [
            ColorToken::Text,
            ColorToken::TextSecondary,
            ColorToken::Accent,
        ]
        .into_iter()
        .find(|token| TOKENS.color(*token) == color)
    };
    commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRect { color, .. } => Some(("fill", token(*color))),
            Command::StrokePath { color, .. } => Some(("stroke", token(*color))),
            _ => None,
        })
        .collect()
}

#[test]
fn every_character_of_the_character_set_is_one_glyph() -> Checked {
    // The line is longer than the surface, so the text is broken into
    // lines, and each character is still one glyph, spaces included.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed(CHARACTER_SET)?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    let text = runs(&commands, ColorToken::Text);
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].len(), 77);
    // The line is invalid and shows its holes too, before the cursor at its
    // end.
    let shapes = shapes(&commands);
    let Some(((_, cursor), holes)) = shapes.split_last() else {
        return Err("no cursor".to_string());
    };
    assert_eq!(*cursor, Some(ColorToken::Accent));
    assert!(!holes.is_empty());
    assert!(
        holes
            .iter()
            .all(|(_, color)| *color == Some(ColorToken::TextSecondary))
    );
    Ok(())
}

#[test]
fn the_glyphs_of_a_line_on_one_line_are_one_advance_apart() -> Checked {
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("x^2 + (y_1)")?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    let text = runs(&commands, ColorToken::Text);
    let [xs] = text.as_slice() else {
        return Err(format!("not one run: {text:?}"));
    };
    assert_eq!(xs.len(), 11);
    assert_eq!(xs[0], Fx::ZERO);
    // The advance of Fira Mono, 0.6 em, is 9.6 pixels at 16 pixels, 614.4
    // units, and each origin is rounded once.
    for pair in xs.windows(2) {
        let step = pair[1].units() - pair[0].units();
        assert!(step == 614 || step == 615, "{xs:?}");
    }
    Ok(())
}

#[test]
fn holes_draw_their_marks_and_the_cursor_its_rectangle() -> Checked {
    // `(2x` misses an operator at 2 and a right bracket at the end, and
    // `1/` an operand at the end.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("(2x")?), &mut fonts)?;
    let list = frame(&output)?;
    let commands = drawn(list);
    assert_eq!(runs(&commands, ColorToken::Text).concat().len(), 3);
    assert_eq!(runs(&commands, ColorToken::TextSecondary).concat().len(), 1);
    assert_eq!(
        shapes(&commands),
        [
            ("fill", Some(ColorToken::TextSecondary)),
            ("fill", Some(ColorToken::Accent))
        ]
    );

    let (_, output) = Ran::first(Calc::over(typed("1/")?), &mut fonts)?;
    let commands = drawn(frame(&output)?);
    assert_eq!(runs(&commands, ColorToken::Text).concat().len(), 2);
    assert!(runs(&commands, ColorToken::TextSecondary).is_empty());
    assert_eq!(
        shapes(&commands),
        [
            ("stroke", Some(ColorToken::TextSecondary)),
            ("fill", Some(ColorToken::Accent))
        ]
    );
    Ok(())
}

#[test]
fn a_hole_and_the_cursor_on_the_second_line_are_drawn_on_that_line() -> Checked {
    // The line is longer than the surface, so the text is broken after
    // the space in front of `5`: the missing operand at the end, and the
    // cursor in front of it, are on the second line.
    let mut fonts = font_set()?;
    let (_, output) = Ran::first(Calc::over(typed("1 + 2 + 3 + 4 + 5 +")?), &mut fonts)?;
    let commands = drawn(frame(&output)?);
    let mut baselines: Vec<Fx> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs { glyphs, .. } => Some(glyphs.iter().map(|glyph| glyph.origin.y)),
            _ => None,
        })
        .flatten()
        .collect();
    baselines.dedup();
    let &[first, second] = baselines.as_slice() else {
        return Err(format!("not two lines: {baselines:?}"));
    };
    assert!(first < second, "{baselines:?}");
    // The outline of the missing operand lies between the two baselines,
    // down to the second.
    let outlines: Vec<Vec<Fx>> = commands
        .iter()
        .filter_map(|command| match command {
            Command::StrokePath { path, .. } => Some(
                path.elements()
                    .iter()
                    .filter_map(|element| match element {
                        PathElement::MoveTo(point) | PathElement::LineTo(point) => Some(point.y),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    let [outline] = outlines.as_slice() else {
        return Err(format!("not one outline: {outlines:?}"));
    };
    assert!(
        outline.iter().all(|y| first < *y && *y <= second),
        "{outline:?} not between {first:?} and {second:?}"
    );
    // The cursor starts below the first baseline and reaches across the
    // second.
    let accent = TOKENS.color(ColorToken::Accent);
    let cursors: Vec<(Fx, Fx)> = commands
        .iter()
        .filter_map(|command| match command {
            Command::FillRect { rect, color } if *color == accent => {
                let top = rect.origin().y;
                Some((top, top.checked_add(rect.size().height())?))
            }
            _ => None,
        })
        .collect();
    let &[(top, bottom)] = cursors.as_slice() else {
        return Err(format!("not one cursor: {cursors:?}"));
    };
    assert!(
        first < top && top <= second && second < bottom,
        "the cursor from {top:?} to {bottom:?} is not on the line of {second:?}"
    );
    Ok(())
}

#[test]
fn one_line_drawn_twice_gives_the_same_display_list() -> Checked {
    let mut fonts = font_set()?;
    let (_, first) = Ran::first(Calc::over(typed("2(x+")?), &mut fonts)?;
    let (_, second) = Ran::first(Calc::over(typed("2(x+")?), &mut font_set()?)?;
    assert_eq!(frame(&first)?.text(), frame(&second)?.text());
    Ok(())
}
