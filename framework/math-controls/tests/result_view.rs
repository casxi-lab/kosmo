//! The result view in a round: the text that it has of each kind of result,
//! what it draws of it and in which colour token, a value in two dimensions
//! with its condition and its assumptions below it, where a formula stands
//! when there is little room or at the edge of a scroll view, and the bounds
//! beyond which a result is text;
//! the explanation of an error in both languages, the bound of a long
//! result, the escape of control characters, an empty slot, a stale error
//! beside the formula editing control, and its accessibility node, named by
//! the name that the view gives it.

mod support;

use std::path::Path;

use kosmo_math_controls::{
    MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_MATH_NODES, MAX_VIEW_BYTES, ResultView, explanation_of,
};
use kosmo_math_model::display::{
    Answer, Content, DisplayItem, ErrorKind, Location, TextPlace, Unreadable, ValueKind,
};
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_platform::accesskit::{NodeId, Role};
use kosmo_render::{Color, Command, FontId};
use kosmo_text::{FontGlyph, FontSet, MATH, SANS};
use kosmo_types::Fx;
use kosmo_ui::{Catalog, ColorToken, FontSize, Locale, Output, Shown, TOKENS, Tagged};
use support::results::{
    after_one_insertion, conditioned, control_characters, division_by_zero, error, iteration_limit,
    long_value, long_value_shown, one_half,
};
use support::{Calc, Checked, Names, Ran, SMALLER, Shows, font_set, golden, keyed};

/// The width of the surface of the rounds, in pixels: wide enough for each
/// result but the long ones on one line.
const WIDTH: u32 = 1_000;

/// The height of the surface of the rounds, in pixels: high enough for the
/// formula editing control and the result view of an error in a column. A
/// result that is higher is drawn beyond the surface.
const HEIGHT: u32 = 48;

/// The first round of `app` on a surface of [`WIDTH`] × [`HEIGHT`]
/// pixels.
fn first_of(app: Calc, fonts: &mut FontSet) -> Checked<(Ran, Output)> {
    Ran::first_on(app, WIDTH, HEIGHT, fonts)
}

/// The first round of a view that shows `shows` over a slot that holds
/// `item`, after the region's versions became `current`.
fn first(
    item: DisplayItem,
    current: Versions,
    shows: Shows,
    fonts: &mut FontSet,
) -> Checked<(Ran, Output)> {
    first_of(Calc::with_result(item, current, shows)?, fonts)
}

/// The commands of the one frame of `output`.
fn commands(output: &Output) -> Checked<&[Command]> {
    if !output.paint_errors.is_empty() {
        return Err(format!(
            "the drawing pass failed: {:?}",
            output.paint_errors
        ));
    }
    match output.frames.as_slice() {
        [(_, list, _)] => Ok(list.commands()),
        _ => Err(format!("not one frame: {:?}", output.record.lines())),
    }
}

/// The colour token of `color`.
fn token(color: Color) -> Option<ColorToken> {
    [
        ColorToken::Text,
        ColorToken::TextSecondary,
        ColorToken::Accent,
        ColorToken::Error,
        ColorToken::Background,
    ]
    .into_iter()
    .find(|token| TOKENS.color(*token) == color)
}

/// The glyph runs of `commands`, each as its colour token and its number
/// of glyphs.
fn runs(commands: &[Command]) -> Vec<(Option<ColorToken>, usize)> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs { color, glyphs, .. } => Some((token(*color), glyphs.len())),
            _ => None,
        })
        .collect()
}

/// The glyph runs of `commands` in the font `font`, each as its number of
/// glyphs and the place of its first glyph in 1/64 pixel.
fn runs_in(commands: &[Command], font: FontId) -> Vec<(usize, i32, i32)> {
    let runs = commands.iter().filter_map(|command| match command {
        Command::Glyphs {
            font: own, glyphs, ..
        } if *own == font => glyphs.first().map(|first| (glyphs.len(), first.origin)),
        _ => None,
    });
    runs.map(|(count, origin)| (count, origin.x.units(), origin.y.units()))
        .collect()
}

/// The role, the name and the value of the result view's node in the
/// round of `output`.
fn node(ran: &Ran, output: &Output) -> Checked<(Role, Option<String>, Option<String>)> {
    let [(_, update)] = output.accessibility.as_slice() else {
        return Err(format!("not one update: {:?}", output.accessibility));
    };
    let id = NodeId(ran.result()?.to_bits());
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
fn each_result_is_shown_in_the_colour_token_of_its_kind() -> Checked {
    let one = after_one_insertion(0, 0)?;
    let cases = [
        (
            one_half()?,
            one,
            "value (source 1, settings 0): 1/2",
            ColorToken::Text,
        ),
        (
            division_by_zero()?,
            Versions::default(),
            "error (source 0, settings 0): DivisionByZero at items 3..6",
            ColorToken::Error,
        ),
        (
            one_half()?,
            after_one_insertion(0, 1)?,
            "value (source 1, settings 0, stale): 1/2",
            ColorToken::TextSecondary,
        ),
        (
            iteration_limit()?,
            after_one_insertion(2, 3)?,
            "state (source 1, settings 3): IterationLimit",
            ColorToken::Text,
        ),
        (
            DisplayItem {
                versions: Versions::default(),
                content: Content::Unreadable(Unreadable::UnknownKind),
            },
            Versions::default(),
            "internal error (source 0, settings 0): the output line is of an unknown kind",
            ColorToken::Error,
        ),
        (
            DisplayItem {
                versions: Versions::default(),
                content: Content::ErrorAt {
                    kind: ErrorKind::Syntax,
                    location: Location {
                        operand: 1,
                        frames: Vec::new(),
                    },
                    place: TextPlace::Operand(Some(0..1)),
                    characters: None,
                },
            },
            Versions::default(),
            "error (source 0, settings 0): Syntax at bytes 0..1 (location 1)",
            ColorToken::Error,
        ),
        (
            division_by_zero()?,
            one,
            "error (source 0, settings 0, stale): DivisionByZero at items 3..6",
            ColorToken::TextSecondary,
        ),
    ];
    let mut fonts = font_set()?;
    for (item, current, text, color) in cases {
        let (ran, output) = first(item, current, Shows::Result, &mut fonts)?;
        let Some(support::Part::Result(view)) = ran.runtime.tree().control(ran.result()?) else {
            return Err("the root is not the result view".to_string());
        };
        assert_eq!(view.text(), Some(text));
        assert_eq!(view.color(), Some(color), "{text}");
        // One glyph for each character, spaces included.
        let glyphs = text.chars().count();
        let drawn = commands(&output)?;
        let Some(head) = text.strip_suffix(" 1/2") else {
            assert_eq!(runs(drawn), [(Some(color), glyphs)], "{text}");
            continue;
        };
        // A value is a head and a formula: the two numbers of the fraction
        // and the line between them.
        assert_eq!(runs(drawn), [(Some(color), head.len()), (Some(color), 2)]);
        let lines: Vec<_> = drawn
            .iter()
            .filter_map(|command| match command {
                Command::FillRect { color, .. } => Some(token(*color)),
                _ => None,
            })
            .collect();
        assert_eq!(lines, [Some(color)], "{text}");
    }
    Ok(())
}

#[test]
fn a_condition_and_assumptions_are_shown_below_the_value() -> Checked {
    let expected = "function-value (source 0, settings 0): log(x)\n\
                    condition (source 0, settings 0): x != 0\n\
                    assumptions (source 0, settings 0): x: real";
    let mut fonts = font_set()?;
    let (ran, output) = first(
        conditioned(),
        Versions::default(),
        Shows::Result,
        &mut fonts,
    )?;
    let drawn = commands(&output)?;
    let text = Some(ColorToken::Text);
    assert!(runs(drawn).iter().all(|(color, _)| *color == text));
    // The value and the condition are formulas behind their heads. One
    // assumption is a text, so its line is drawn as it is.
    let heads = runs_in(drawn, SANS);
    let lengths: Vec<usize> = heads.iter().map(|(count, ..)| *count).collect();
    let characters = [
        "function-value (source 0, settings 0):",
        "condition (source 0, settings 0):",
        "assumptions (source 0, settings 0): x: real",
    ];
    assert_eq!(lengths, characters.map(str::len));
    assert!(!runs_in(drawn, MATH).is_empty());
    // The lines start at the left edge, one below the other, and their
    // baselines are whole pixels apart.
    let [first, second, third] = heads.as_slice() else {
        return Err(format!("not three lines: {heads:?}"));
    };
    assert!([first, second, third].iter().all(|(_, x, _)| *x == 0));
    for (above, below) in [(first, second), (second, third)] {
        let apart = below.2 - above.2;
        assert!(apart > 0 && apart % 64 == 0, "{heads:?}");
    }
    // The accessibility node reads the same lines.
    assert_eq!(
        node(&ran, &output)?,
        (
            Role::Status,
            Some("Result".to_string()),
            Some(expected.to_string())
        )
    );
    let item = conditioned();
    let stale = ResultView::new("Result", Shown::Stale(&item));
    let shown = stale.text().ok_or("nothing shown")?;
    assert!(shown.lines().all(|line| line.contains(", stale): ")));
    assert_eq!(stale.color(), Some(ColorToken::TextSecondary));
    Ok(())
}

/// The value `text` of the versions (0, 0, 0).
fn value(text: impl Into<String>) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text.into()),
    }
}

/// How many glyphs the head of a value of the versions (0, 0, 0) has.
const HEAD: usize = "value (source 0, settings 0):".len();

#[test]
fn a_formula_stands_behind_its_head_or_below_it_or_is_smaller() -> Checked {
    let mut fonts = font_set()?;
    let mut at_width = |width: u32| -> Checked<Vec<Command>> {
        let app = Calc::with_result(value("111111111111/2"), Versions::default(), Shows::Result)?;
        let (_, output) = Ran::first_on(app, width, HEIGHT, &mut fonts)?;
        Ok(commands(&output)?.to_vec())
    };
    // The top left corner of the fraction line, in 1/64 pixel.
    let corner = |drawn: &[Command]| {
        drawn.iter().find_map(|command| match command {
            Command::FillRect { rect, .. } => Some(rect.origin()),
            _ => None,
        })
    };
    // With room beside the head, the line is above the baseline of the head,
    // through the middle of its digits.
    let drawn = at_width(WIDTH)?;
    let heads = runs_in(&drawn, SANS);
    let &[(HEAD, 0, baseline)] = heads.as_slice() else {
        return Err(format!("not the head alone: {heads:?}"));
    };
    let line = corner(&drawn).ok_or("no fraction line")?;
    let em = TOKENS.font_size(FontSize::Body).units();
    assert!(line.x > Fx::ZERO);
    assert!(
        (baseline - em..baseline).contains(&line.y.units()),
        "{line:?}"
    );
    // With room for each alone, the formula starts at the left edge below
    // the head.
    let drawn = at_width(240)?;
    let heads = runs_in(&drawn, SANS);
    let &[(HEAD, 0, baseline)] = heads.as_slice() else {
        return Err(format!("not the head alone: {heads:?}"));
    };
    let line = corner(&drawn).ok_or("no fraction line")?;
    assert!(line.x < Fx::from_units(em), "{line:?}");
    assert!(line.y.units() > baseline + em, "{line:?}");
    // A fraction is not broken, so with less room it is one step smaller.
    let size = |drawn: &[Command]| {
        drawn.iter().find_map(|command| match command {
            Command::Glyphs { font, size, .. } if *font == MATH => Some(*size),
            _ => None,
        })
    };
    let body = TOKENS.font_size(FontSize::Body);
    assert_eq!(size(&drawn), Some(body));
    let drawn = at_width(90)?;
    assert_eq!(size(&drawn), Some(SMALLER));
    assert!(corner(&drawn).is_some_and(|line| line.x < Fx::from_units(em)));
    Ok(())
}

/// Where a view with one formula draws it, in 1/64 pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Placed {
    /// The width of the view.
    width: i32,
    /// The baseline of each line of the head, and where its last glyph starts.
    head: Vec<(i32, i32)>,
    /// The baseline of the formula.
    baseline: i32,
    /// The left end of the ink of the formula.
    start: i32,
    /// The right end of its ink.
    end: i32,
}

impl Placed {
    /// How the view shows the value `text` on a surface that is `width` pixels
    /// wide, or in a row, which gives it as much width as it takes. `None` when
    /// it has no formula.
    fn of(text: &str, width: Option<u32>, fonts: &mut FontSet) -> Checked<Option<Placed>> {
        let shows = width.map_or(Shows::ResultInRow, |_| Shows::Result);
        let app = Calc::with_result(value(text), Versions::default(), shows)?;
        let (ran, output) = Ran::first_on(app, width.unwrap_or(WIDTH), HEIGHT, fonts)?;
        let mut placed = Placed {
            width: ran.math()?.0.size.width().units(),
            head: Vec::new(),
            baseline: 0,
            start: i32::MAX,
            end: i32::MIN,
        };
        for command in commands(&output)? {
            let Command::Glyphs {
                font, size, glyphs, ..
            } = command
            else {
                continue;
            };
            for glyph in glyphs {
                let (x, y) = (glyph.origin.x.units(), glyph.origin.y.units());
                if *font == SANS {
                    match placed.head.last_mut() {
                        Some((baseline, last)) if *baseline == y => *last = x,
                        _ => placed.head.push((y, x)),
                    }
                    continue;
                }
                let drawn = FontGlyph {
                    font: *font,
                    id: glyph.id,
                    missing: false,
                };
                let ink = fonts.math().ink(drawn, *size);
                let left = x + ink.origin().x.units();
                placed.baseline = y;
                placed.start = placed.start.min(left);
                placed.end = placed.end.max(left + ink.size().width().units());
            }
        }
        Ok((placed.start < placed.end).then_some(placed))
    }

    /// The left edge of the place of the formula, the whole pixel in which its
    /// ink starts.
    fn left(&self) -> i32 {
        self.start - self.start.rem_euclid(64)
    }

    /// Whether the formula is below the head, at the left edge, with all of its
    /// ink in the view and a whole number of pixels below the first baseline.
    fn is_below_its_head(&self) -> bool {
        let lines = self.head.first().zip(self.head.last());
        self.left() == 0
            && self.end <= self.width
            && lines.is_some_and(|(first, last)| {
                self.baseline > last.0 && (self.baseline - first.0) % 64 == 0
            })
    }
}

/// How many pixels wide a surface has to be to hold `length` in 1/64 pixel.
fn pixels(length: i32) -> Checked<u32> {
    u32::try_from((length + 63) / 64).map_err(support::failed)
}

#[test]
fn one_pixel_decides_where_a_formula_stands_and_whether_it_is_broken() -> Checked {
    let mut fonts = font_set()?;
    // The ink of the first letter reaches beyond the left end of the formula,
    // and that of the last one ends close to the right end. The formula alone
    // is wider than the head.
    let text = format!("j+{}+f", "1".repeat(24));
    let mut at_width = |width| Placed::of(&text, width, &mut fonts);
    let free = at_width(None)?.ok_or("no formula in a row")?;
    assert!(
        free.end <= free.width && free.width - free.end < 64,
        "{free:?}"
    );
    let (beside, alone) = (pixels(free.width)?, pixels(free.width - free.left())?);

    let shown = at_width(Some(beside))?.ok_or("no formula beside the head")?;
    assert_eq!((shown.start, &shown.head), (free.start, &free.head));
    assert_eq!(shown.head[0].0, shown.baseline);
    let mut one_line = 0;
    for width in [beside - 1, alone] {
        let shown = at_width(Some(width))?.ok_or("no formula below the head")?;
        assert!(shown.is_below_its_head(), "{width}: {shown:?}");
        assert_eq!(shown.head.len(), 1, "{width}");
        one_line = shown.baseline;
    }
    // The last line of the formula is lower, and nothing of it is cut.
    let shown = at_width(Some(alone - 1))?.ok_or("no broken formula")?;
    assert!(shown.is_below_its_head(), "{shown:?}");
    assert!(shown.baseline > one_line, "{shown:?}");

    // A formula in several lines stands below its head also where its longest
    // line has room beside it.
    let number = "1".repeat(40);
    let line = Placed::of(&number, None, &mut fonts)?.ok_or("no number")?;
    let em = TOKENS.font_size(FontSize::Body).units();
    let width = pixels(line.width + 3 * em)?;
    let sum = format!("{number}+{number}");
    let free = Placed::of(&sum, None, &mut fonts)?.ok_or("no sum in a row")?;
    assert!(width < pixels(free.width)?);
    let shown = Placed::of(&sum, Some(width), &mut fonts)?.ok_or("no sum")?;
    let (baseline, end) = shown.head[0];
    assert!(shown.baseline > baseline && shown.start < end, "{shown:?}");
    assert!(pixels(line.left() + shown.end)? <= width, "{shown:?}");
    Ok(())
}

#[test]
fn a_formula_stands_below_a_head_of_two_lines() -> Checked {
    let mut fonts = font_set()?;
    let mut at_width = |width| Placed::of("x", width, &mut fonts);
    let free = at_width(None)?.ok_or("no formula in a row")?;
    // One pixel less than the head takes, so it is broken into two lines.
    let em = TOKENS.font_size(FontSize::Body).units();
    let width = pixels(free.left() - em / 4)? - 1;
    let shown = at_width(Some(width))?.ok_or("no formula")?;
    let [(_, space), _] = shown.head.as_slice() else {
        return Err(format!("not two lines: {shown:?}"));
    };
    // The first line ends with a space. With a quarter of an em for it, the
    // same room before the formula and a pixel for the rounding, the formula
    // would fit beside that line.
    let formula = free.width - free.left();
    assert!(pixels(space + em / 2 + 64 + formula)? <= width, "{shown:?}");
    assert!(shown.is_below_its_head(), "{shown:?}");
    Ok(())
}

#[test]
fn a_part_that_is_not_set_is_text_and_the_other_stays_a_formula() -> Checked {
    let mut fonts = font_set()?;
    // Each division is a fraction one level deeper than the next, which has it
    // as its numerator. The engine sets 64 levels.
    let head = "condition (source 0, settings 0):";
    for (levels, is_set) in [(64, true), (65, false)] {
        let condition = "1".to_string() + &"/2".repeat(levels) + " != 0";
        let item = with_condition("x", &condition);
        let (_, output) = first(item, Versions::default(), Shows::ResultInRow, &mut fonts)?;
        let drawn = commands(&output)?;
        let lengths = runs_in(drawn, SANS).into_iter().map(|(count, ..)| count);
        let value = "function-value (source 0, settings 0):".len();
        let below = if is_set {
            head.len()
        } else {
            head.len() + 1 + condition.len()
        };
        assert_eq!(lengths.collect::<Vec<_>>(), [value, below], "{levels}");
        let formulas = runs_in(drawn, MATH).into_iter().map(|(count, ..)| count);
        let digits = if is_set {
            levels + 1 + "≠0".chars().count()
        } else {
            0
        };
        assert_eq!(formulas.sum::<usize>(), "x".len() + digits, "{levels}");
    }
    Ok(())
}

/// What a frame draws besides its clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drawn {
    /// The commands.
    commands: usize,
    /// The glyphs and the elements of paths.
    items: usize,
    /// Whether a formula is in it.
    formulas: bool,
}

/// The value `text` of a function that holds under `condition`.
fn with_condition(text: &str, condition: &str) -> DisplayItem {
    let mut item = conditioned();
    if let Content::Answer(answer) = &mut item.content {
        answer.text = text.to_string();
        answer.condition = Some(condition.to_string());
        answer.assumptions = None;
    }
    item
}

/// What the result view draws of `item` in a row, which gives it as much width
/// as it takes.
fn drawn(item: DisplayItem, fonts: &mut FontSet) -> Checked<Drawn> {
    let (_, output) = first(item, Versions::default(), Shows::ResultInRow, fonts)?;
    let mut drawn = Drawn {
        commands: 0,
        items: 0,
        formulas: false,
    };
    for command in commands(&output)? {
        drawn.items += match command {
            Command::PushClip { .. } | Command::PopClip => continue,
            Command::Glyphs { font, glyphs, .. } => {
                drawn.formulas |= *font == MATH;
                glyphs.len()
            }
            Command::FillPath { path, .. } => path.elements().len(),
            Command::FillRect { .. } => 0,
            other => return Err(format!("not drawn by a result: {other:?}")),
        };
        drawn.commands += 1;
    }
    Ok(drawn)
}

/// How many nodes the trees of the parts of `item` have together.
fn nodes(item: &DisplayItem) -> Checked<usize> {
    let parts = item.parts().map_err(support::failed)?;
    Ok(parts.iter().map(|part| part.tree().root().count()).sum())
}

#[test]
fn a_result_whose_condition_leaves_no_room_for_its_value_is_text() -> Checked {
    let mut fonts = font_set()?;
    // A condition is always whole. Its nodes are one for each number and each
    // sign, and one for the row.
    let condition = vec!["1"; 2_045].join("+") + " != 0";
    let most = with_condition("sqrt(sqrt(x))", &condition);
    assert_eq!(nodes(&most)?, MAX_MATH_NODES);
    assert!(drawn(most, &mut fonts)?.formulas);
    let beyond = with_condition("sqrt(sqrt(sqrt(x)))", &condition);
    assert_eq!(nodes(&beyond)?, MAX_MATH_NODES + 1);
    let text = drawn(beyond, &mut fonts)?;
    assert!(!text.formulas);
    // The text is cut at its own bound.
    assert!(text.items <= 4_196, "{text:?}");
    Ok(())
}

/// The characters of the heads of a value of a function and of its condition.
const HEADS: usize =
    "function-value (source 0, settings 0):".len() + "condition (source 0, settings 0):".len();

#[test]
fn a_result_that_draws_more_items_than_the_bound_is_text() -> Checked {
    let mut fonts = font_set()?;
    // A glyph for each digit and for each character of the heads.
    let digits = |more: usize| {
        let others = HEADS + "x".len() + "≠0".chars().count();
        "1".repeat(MAX_MATH_ITEMS - others + more) + " != 0"
    };
    let most = drawn(with_condition("x", &digits(0)), &mut fonts)?;
    assert_eq!((most.items, most.formulas), (MAX_MATH_ITEMS, true));
    assert!(!drawn(with_condition("x", &digits(1)), &mut fonts)?.formulas);
    Ok(())
}

#[test]
fn a_result_that_draws_more_commands_than_the_bound_is_text() -> Checked {
    let mut fonts = font_set()?;
    // A root is a node with a line above its number, so roots in each other
    // have as many commands as nodes, and more where a radical sign is
    // assembled from parts. Such a sign has many items: with deeper roots the
    // items reach their bound first, and with flatter ones the nodes.
    let roots = format!("{}2{}", "sqrt(".repeat(18), ")".repeat(18));
    let base = vec![format!("{roots}/{roots}"); 99].join("+");
    let with = |more: usize| {
        let condition = base.clone() + &"+sqrt(2)".repeat(more) + " != 0";
        with_condition("x", &condition)
    };
    let least = drawn(with(0), &mut fonts)?;
    assert!(least.formulas);
    let more = MAX_MATH_COMMANDS
        .checked_sub(least.commands)
        .ok_or_else(|| format!("too many commands: {least:?}"))?;
    let most = drawn(with(more), &mut fonts)?;
    assert_eq!((most.commands, most.formulas), (MAX_MATH_COMMANDS, true));
    // One more root is within the two other bounds.
    let beyond = with(more + 1);
    assert!(nodes(&beyond)? <= MAX_MATH_NODES);
    assert!(
        most.items + "+√2".chars().count() <= MAX_MATH_ITEMS,
        "{most:?}"
    );
    assert!(!drawn(beyond, &mut fonts)?.formulas);
    Ok(())
}

#[test]
fn a_scroll_view_between_whole_pixels_cuts_nothing_off_a_formula() -> Checked {
    // The letter is as high as a line of text goes, and nothing is above it.
    let mut fonts = font_set()?;
    let mut drawn = |above: i32| -> Checked<Vec<u8>> {
        let shows = Shows::ResultBelow(Fx::from_units(above));
        let app = Calc::with_result(value("b/2"), Versions::default(), shows)?;
        let (_, output) = Ran::first_on(app, WIDTH, HEIGHT, &mut fonts)?;
        golden::draw(&output, WIDTH, HEIGHT, TOKENS, &mut fonts)
    };
    let whole = [drawn(128)?, drawn(192)?, drawn(256)?];
    assert!(whole[0] != whole[1] && whole[1] != whole[2] && whole[0] != whole[2]);
    // The formula is moved onto whole pixels, but the edge of the scroll view
    // stays where it is, and dims what is in the pixels that it goes through.
    for above in (129..256).step_by(9) {
        assert!(whole.contains(&drawn(above)?), "{above}");
    }
    Ok(())
}

#[test]
fn a_scroll_view_as_wide_as_the_result_dims_nothing_at_its_right_edge() -> Checked {
    // Both end with ink that reaches into the pixel in which their width ends.
    // The first is a formula, the second is text.
    let mut fonts = font_set()?;
    for (kind, text) in [
        (ValueKind::FunctionValue, "log(x)"),
        (ValueKind::Factorization, "(x-1)*(x+1)"),
    ] {
        let mut drawn = |shows| -> Checked<Vec<u8>> {
            let content = Content::Answer(Answer {
                kind,
                text: text.to_string(),
                condition: None,
                assumptions: None,
            });
            let item = DisplayItem {
                versions: Versions::default(),
                content,
            };
            let (_, output) = first(item, Versions::default(), shows, &mut fonts)?;
            golden::draw(&output, WIDTH, HEIGHT, TOKENS, &mut fonts)
        };
        // As the root of the window the view has room to the right.
        let with_room = drawn(Shows::Result)?;
        assert!(drawn(Shows::ResultBelow(Fx::ZERO))? == with_room, "{text}");
    }
    Ok(())
}

#[test]
fn a_value_after_another_is_drawn_as_it_is_alone() -> Checked {
    // The layout of a formula can take over parts of the one that was in its
    // place, here the denominator.
    let list = |output: &Output| commands(output).map(<[Command]>::to_vec);
    let mut fonts = font_set()?;
    let (before, after) = ("(x+1)/(x^2+1)", "sqrt(2)/(x^2+1)");
    let versions = Versions::default();
    let (mut ran, _) = first(value(before), versions, Shows::Result, &mut fonts)?;
    let result = Tagged {
        value: value(after),
        versions,
        submission: 2,
    };
    ran.app.latest = Some(2);
    let latest = ran.app.latest;
    let delivered = ran.app.results.deliver(result, versions, latest.as_ref());
    assert_eq!(delivered.judgement, Judgement::Current);
    ran.runtime.mark_view_dirty();
    let output = ran.round(Vec::new(), &mut fonts)?;
    let (_, alone) = first(value(after), versions, Shows::Result, &mut fonts)?;
    assert_eq!(list(&output)?, list(&alone)?);
    Ok(())
}

/// The kinds of errors that have an explanation.
const EXPLAINED: [ErrorKind; 5] = [
    ErrorKind::OutsideDomain,
    ErrorKind::VariableMismatch,
    ErrorKind::InvalidInterval,
    ErrorKind::ContradictoryAssumptions,
    ErrorKind::InvalidBinding,
];

/// The explanation of `kind` in the language `locale`.
fn explanation(kind: &ErrorKind, locale: Locale) -> Checked<String> {
    let id = explanation_of(kind).ok_or_else(|| format!("{} has none", kind.name()))?;
    let catalog = Catalog::builtin(locale).map_err(support::failed)?;
    catalog.format(id, &[]).map_err(support::failed)
}

#[test]
fn each_error_with_an_explanation_shows_it_in_both_languages() -> Checked {
    let mut texts = Vec::new();
    for kind in EXPLAINED {
        for locale in [Locale::En, Locale::De] {
            let catalog = Catalog::builtin(locale).map_err(support::failed)?;
            let item = error(kind.clone());
            let view = ResultView::new("Result", Shown::Current(&item))
                .explained(|id| catalog.format(id, &[]).unwrap_or_default());
            let explanation = explanation(&kind, locale)?;
            assert_eq!(
                view.text(),
                Some(
                    format!(
                        "error (source 0, settings 0): {} on the whole line\n{explanation}",
                        kind.name()
                    )
                    .as_str()
                )
            );
            assert_eq!(view.color(), Some(ColorToken::Error));
            texts.push(explanation);
        }
    }
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), 10);

    // No other result has one.
    for item in [
        division_by_zero()?,
        one_half()?,
        conditioned(),
        error(ErrorKind::Other("Later".to_string())),
    ] {
        let view = ResultView::new("Result", Shown::Current(&item));
        assert_eq!(view.clone().explained(|_| "?".to_string()), view);
    }
    Ok(())
}

#[test]
fn the_table_of_explained_errors_is_that_of_the_catalogs() -> Checked {
    let page = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/features/math/formula-conversion.md"),
    )
    .map_err(support::failed)?;
    let (_, rows) = page
        .split_once("| Kind | English | German | Checked by |\n| --- | --- | --- | --- |\n")
        .ok_or("no table of explained errors")?;
    let rows: Vec<&str> = rows.lines().take_while(|row| !row.is_empty()).collect();
    let mut expected = Vec::new();
    for kind in EXPLAINED {
        expected.push(format!(
            "| `{}` | {} | {} |",
            kind.name(),
            explanation(&kind, Locale::En)?,
            explanation(&kind, Locale::De)?
        ));
    }
    assert_eq!(rows.len(), expected.len());
    for (row, expected) in rows.into_iter().zip(expected) {
        let test = row
            .strip_prefix(&expected)
            .and_then(|cell| cell.strip_prefix(" `result_view.rs`: `"))
            .and_then(|cell| cell.strip_suffix("` |"))
            .ok_or(format!("{row}\nis not\n{expected}"))?;
        let test = format!("#[test]\nfn {test}()");
        assert!(include_str!("result_view.rs").contains(&test), "{row}");
    }
    Ok(())
}

#[test]
fn a_long_result_is_cut_at_the_bound_of_the_view_and_states_its_length() -> Checked {
    assert_eq!(MAX_VIEW_BYTES, 4_096);
    let expected = long_value_shown()?;
    assert_eq!(
        expected.len(),
        "value (source 0, settings 0): ".len() + 4_096 + " ... (82958 bytes)".len()
    );
    let mut fonts = font_set()?;
    let (ran, output) = first(
        long_value()?,
        Versions::default(),
        Shows::Result,
        &mut fonts,
    )?;
    // The round draws one frame without an error of the drawing pass, in
    // one run of at most 4,146 glyphs, the bound of the view and 50 more.
    let runs = runs(commands(&output)?);
    let [(Some(ColorToken::Text), glyphs)] = runs.as_slice() else {
        return Err(format!("not one run of text: {runs:?}"));
    };
    assert!(*glyphs <= 4_146, "{glyphs} glyphs");
    assert_eq!(
        node(&ran, &output)?,
        (Role::Status, Some("Result".to_string()), Some(expected))
    );
    Ok(())
}

#[test]
fn control_characters_are_escaped_and_the_leaf_holds_none() -> Checked {
    let mut fonts = font_set()?;
    let (ran, output) = first(
        control_characters(),
        Versions::default(),
        Shows::Result,
        &mut fonts,
    )?;
    let expected = "error (source 0, settings 0): ResourceLimit (parameter n\\u{85}\\u{202e}k, \
                    allowed 1, required 2) on the whole line";
    let Some(support::Part::Result(view)) = ran.runtime.tree().control(ran.result()?) else {
        return Err("the root is not the result view".to_string());
    };
    assert_eq!(view.text(), Some(expected));
    assert!(expected.chars().all(|c| (' '..='~').contains(&c)));
    let (_, _, value) = node(&ran, &output)?;
    assert_eq!(value.as_deref(), Some(expected));
    let glyphs = expected.chars().count();
    assert_eq!(
        runs(commands(&output)?),
        [(Some(ColorToken::Error), glyphs)]
    );
    Ok(())
}

#[test]
fn an_empty_slot_draws_nothing_and_its_node_has_no_value() -> Checked {
    let app = Calc {
        shows: Shows::Result,
        ..Calc::default()
    };
    let mut fonts = font_set()?;
    let (ran, output) = first_of(app, &mut fonts)?;
    assert_eq!(commands(&output)?, []);
    assert_eq!(
        node(&ran, &output)?,
        (Role::Status, Some("Result".to_string()), None)
    );
    let view = ResultView::new("Result", Shown::Empty);
    assert_eq!((view.text(), view.color()), (None, None));
    Ok(())
}

#[test]
fn a_stale_error_is_shown_only_in_the_result_view() -> Checked {
    // The line `0*(1/0)` changed since the error of its items 3..6 was
    // computed at the source version 0.
    let line = keyed("0*(1/0)")?;
    let current = Versions {
        source: line.version(),
        ..Versions::default()
    };
    let mut stale = Calc::with_result(division_by_zero()?, current, Shows::Both)?;
    stale.line = line.clone();
    let mut fonts = font_set()?;
    let (ran, output) = first_of(stale, &mut fonts)?;
    let shown = commands(&output)?;
    let (_, without) = first_of(
        Calc {
            shows: Shows::Both,
            ..Calc::over(line)
        },
        &mut fonts,
    )?;
    let alone = commands(&without)?;
    // The formula editing control draws what it draws without a result,
    // inside the clip of the column, and the result view adds its own clip
    // with one run in the secondary colour before the column's clip ends.
    let (end, before) = alone.split_last().ok_or("nothing drawn")?;
    let result = shown
        .strip_prefix(before)
        .and_then(|rest| rest.strip_suffix(std::slice::from_ref(end)))
        .ok_or_else(|| format!("the formula editing control drew otherwise: {shown:?}"))?;
    assert!(
        matches!(
            result,
            [
                Command::PushClip { .. },
                Command::Glyphs { .. },
                Command::PopClip
            ]
        ),
        "{result:?}"
    );
    let expected = "error (source 0, settings 0, stale): DivisionByZero at items 3..6";
    let glyphs = expected.chars().count();
    assert_eq!(runs(result), [(Some(ColorToken::TextSecondary), glyphs)]);
    let (_, _, value) = node(&ran, &output)?;
    assert_eq!(value.as_deref(), Some(expected));
    Ok(())
}

#[test]
fn the_view_is_a_status_named_by_its_name_with_the_text_as_its_value() -> Checked {
    let mut fonts = font_set()?;
    let (ran, output) = first(
        one_half()?,
        after_one_insertion(0, 0)?,
        Shows::Result,
        &mut fonts,
    )?;
    assert_eq!(
        node(&ran, &output)?,
        (
            Role::Status,
            Some("Result".to_string()),
            Some("value (source 1, settings 0): 1/2".to_string())
        )
    );
    Ok(())
}

#[test]
fn the_node_takes_the_name_that_the_view_gives_the_result_view() -> Checked {
    let mut app = Calc::with_result(one_half()?, after_one_insertion(0, 0)?, Shows::Result)?;
    app.names = Names {
        result: "Answer",
        ..Names::default()
    };
    let mut fonts = font_set()?;
    let (ran, output) = first_of(app, &mut fonts)?;
    let (role, name, _) = node(&ran, &output)?;
    assert_eq!((role, name.as_deref()), (Role::Status, Some("Answer")));
    Ok(())
}
