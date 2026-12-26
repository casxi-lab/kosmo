//! Long results in a round: in lines, one step smaller or scrolled to the side
//! by the width of the window, with parts left out, opened and closed again,
//! and with the selected place in view.

mod support;

use kosmo_controls::ScrollStep;
use kosmo_math_controls::{MAX_MATH_ITEMS, MAX_MATH_NODES, OmissionStep, Omissions, note_of};
use kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
use kosmo_math_model::presentation::{Elided, Omission, Opened, shorten_value};
use kosmo_math_model::version::{SettingsVersion, Versions};
use kosmo_render::Command;
use kosmo_text::{FontSet, MATH, SANS};
use kosmo_types::{Fx, Point, Rect};
use kosmo_ui::{
    Appearance, Catalog, ColorToken, ContrastMode, FontSize, FontTier, Locale, Output, TOKENS,
    Tokens,
};
use support::{Calc, Checked, Ran, SMALLER, SURFACE, Shows, failed, font_set, keyed};

/// The value `text` of the versions (0, 0, 0).
fn value(text: impl Into<String>) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Value(text.into()),
    }
}

/// The value `text` that holds under `condition`.
fn with_condition(text: &str, condition: &str) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::FunctionValue,
            text: text.to_string(),
            condition: Some(condition.to_string()),
            assumptions: None,
        }),
    }
}

/// The first round of a window of `width` × `height` pixels that shows `item`,
/// scrolling it up and down and to the side.
fn window(
    item: DisplayItem,
    omissions: &Omissions,
    [width, height]: [u32; 2],
    fonts: &mut FontSet,
) -> Checked<(Ran, Output)> {
    let mut app = Calc::with_result(item, Versions::default(), Shows::ResultInScrolls)?;
    app.omissions = omissions.clone();
    Ran::first_on(app, width, height, fonts)
}

/// The commands of the one frame of `output`.
fn commands(output: &Output) -> Checked<&[Command]> {
    let [(_, list, _)] = output.frames.as_slice() else {
        return Err(format!("{} frames", output.frames.len()));
    };
    Ok(list.commands())
}

/// What a frame shows of the formulas of a result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Seen {
    /// The size of the largest glyph of a formula.
    size: Fx,
    /// The baselines of these glyphs, each once, from the top.
    lines: Vec<Fx>,
    /// The number of glyphs of formulas and of the notes in them.
    glyphs: usize,
    /// The right end of the last letter of the text around the formulas.
    text_end: Fx,
}

impl Seen {
    fn of(output: &Output, fonts: &mut FontSet) -> Checked<Seen> {
        let mut seen = Seen::default();
        for command in commands(output)? {
            let Command::Glyphs {
                font, size, glyphs, ..
            } = command
            else {
                continue;
            };
            if *font == SANS {
                for glyph in glyphs {
                    let drawn = kosmo_text::FontGlyph {
                        font: SANS,
                        id: glyph.id,
                        missing: false,
                    };
                    let ink = fonts.math().ink(drawn, *size);
                    let end = glyph.origin.x.units() + ink.origin().x.units();
                    let end = Fx::from_units(end + ink.size().width().units());
                    seen.text_end = seen.text_end.max(end);
                }
            } else if *font == MATH {
                seen.glyphs += glyphs.len();
                if *size > seen.size {
                    seen.size = *size;
                    seen.lines.clear();
                }
                if *size == seen.size {
                    seen.lines.extend(glyphs.iter().map(|glyph| glyph.origin.y));
                }
            }
        }
        seen.lines.sort_unstable();
        seen.lines.dedup();
        Ok(seen)
    }
}

/// The offsets of the two scroll views, up and down and to the side, and how
/// much wider than the window the result is.
fn scrolled(ran: &Ran) -> Checked<(Fx, Fx, Fx)> {
    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
    let [below, aside, result] = laid.boxes() else {
        return Err(format!("{} boxes", laid.boxes().len()));
    };
    let beyond = result.size.width().units() - aside.size.width().units();
    Ok((below.scroll.y, aside.scroll.x, Fx::from_units(beyond)))
}

/// The size of a formula that has room.
const BODY: Fx = TOKENS.font_size(FontSize::Body);

#[test]
fn a_result_is_broken_then_smaller_and_then_scrolled_to_the_side() -> Checked {
    let mut fonts = font_set()?;
    // Twelve numbers of nine digits, one baseline for each line of them.
    let sum: Vec<String> = (1..=12)
        .map(|digit| format!("{}", 123_456_780 + digit))
        .collect();
    let item = value(sum.join(" + "));
    // What was seen at the width before: lines, whether it was smaller and
    // whether it was wider than the window.
    let mut before: Option<(usize, bool, bool)> = None;
    let mut ways = Vec::new();
    for width in (40..=1_400).step_by(5) {
        let shown = window(item.clone(), &Omissions::new(), [width, 400], &mut fonts)?;
        let seen = Seen::of(&shown.1, &mut fonts)?;
        let (_, _, beyond) = scrolled(&shown.0)?;
        assert_eq!(seen.glyphs, 12 * 9 + 11, "{width}");
        assert!(seen.size == BODY || seen.size == SMALLER, "{width}");
        let now = (seen.lines.len(), seen.size == SMALLER, beyond > Fx::ZERO);
        // Only what is one step smaller already is ever wider than the window.
        assert!(now.1 || !now.2, "{width}: {now:?}");
        if let Some((lines, was_smaller, was_beyond)) = before {
            assert!(was_smaller || !now.1, "{width}: smaller with more room");
            assert!(was_beyond || !now.2, "{width}: wider with more room");
            if was_smaller == now.1 {
                assert!(now.0 <= lines, "{width}: more lines with more room");
            }
        }
        let way = (now.1, now.2, now.0 > 1);
        if ways.last() != Some(&way) {
            ways.push(way);
        }
        before = Some(now);
    }
    // To the side, one step smaller, in lines, and in one line.
    assert_eq!(
        ways,
        [
            (true, true, true),
            (true, false, true),
            (false, false, true),
            (false, false, false)
        ]
    );
    Ok(())
}

#[test]
fn the_text_of_a_result_is_broken_at_the_width_of_the_window() -> Checked {
    let mut fonts = font_set()?;
    // The fraction is wider than the window, so there is something to scroll
    // to, but its head stays in view, and so does a factorization, which is
    // text.
    let fraction = value("9".repeat(40) + "/7");
    let shown = window(fraction, &Omissions::new(), [120, 200], &mut fonts)?;
    let seen = Seen::of(&shown.1, &mut fonts)?;
    assert!(scrolled(&shown.0)?.2 > Fx::ZERO);
    assert!(seen.text_end <= Fx::from_units(120 * 64), "{seen:?}");
    let text = DisplayItem {
        versions: Versions::default(),
        content: Content::Answer(Answer {
            kind: ValueKind::Factorization,
            text: vec!["(x-1)"; 30].join(" * "),
            condition: None,
            assumptions: None,
        }),
    };
    let shown = window(text, &Omissions::new(), [120, 200], &mut fonts)?;
    let seen = Seen::of(&shown.1, &mut fonts)?;
    assert_eq!(scrolled(&shown.0)?.2, Fx::ZERO);
    assert_eq!(seen.glyphs, 0);
    assert!(seen.text_end <= Fx::from_units(120 * 64), "{seen:?}");
    Ok(())
}

/// The number of glyphs of the note `text`, whose spaces have none.
fn letters(text: &str) -> usize {
    text.chars().filter(|&letter| letter != ' ').count()
}

/// The note of `omission` in English.
fn note(omission: &Omission) -> Checked<String> {
    let catalog = Catalog::builtin(Locale::En).map_err(failed)?;
    Ok(note_of(omission, &catalog))
}

#[test]
fn a_sum_at_the_bound_of_a_display_text_is_shown_in_part_at_once() -> Checked {
    let mut fonts = font_set()?;
    // 32,600 terms in 65,199 bytes, near the 65,536 of a display text.
    let item = value(vec!["1"; 32_600].join("+"));
    let parts = item.parts().map_err(failed)?;
    let whole = parts[0].tree().root().count();
    assert_eq!(whole, 2 * 32_600);
    let short = shorten_value(&parts, &Opened::new()).ok_or("not shortened")?;
    let nodes = short.with_notes(|_| String::new()).root().count();
    assert!(nodes <= MAX_MATH_NODES, "{nodes}");
    let omissions = Omissions::new();
    let (_, output) = window(item.clone(), &omissions, [600, 200], &mut fonts)?;
    let seen = Seen::of(&output, &mut fonts)?;
    // Ten terms, ten signs around them and the mark: one glyph for each node of
    // the tree that was set but the row, the row of the mark, and the note.
    assert_eq!(nodes, 21 + 3);
    assert_eq!(seen.glyphs, 21 + letters("32590 terms"));

    // Opened as far as it goes, the place says that no more fits, and one more
    // step changes nothing.
    let mut omissions = Omissions::new();
    while !omissions.of(&item)[0].is_full() {
        assert!(omissions.step(&item, OmissionStep::More));
    }
    let full = omissions.of(&item);
    assert_eq!(full.len(), 1);
    assert_eq!(
        note(&full[0])?,
        format!("{} more terms do not fit", 32_600 - 1_280)
    );
    let (_, output) = window(item.clone(), &omissions, [600, 200], &mut fonts)?;
    let seen = Seen::of(&output, &mut fonts)?;
    let note_of_it = letters(&note(&full[0])?);
    assert_eq!(seen.glyphs, 2 * 1_280 + 1 + note_of_it);
    omissions.step(&item, OmissionStep::More);
    assert_eq!(omissions.of(&item), full);
    // One step back shows less again, and says how much is left out.
    omissions.step(&item, OmissionStep::Less);
    let before = omissions.of(&item);
    assert_eq!(note(&before[0])?, format!("{} terms", 32_600 - 1_280));
    Ok(())
}

#[test]
fn a_place_that_is_too_much_to_draw_stays_closed_and_says_so() -> Checked {
    let mut fonts = font_set()?;
    // The condition is always whole. Beside it there is room for the glyphs of
    // forty terms and not of eighty, which are within the nodes, characters and
    // levels of a formula.
    let sum = vec!["7".repeat(40); 100].join("+");
    let item = with_condition(&sum, &format!("{} != 0", "1".repeat(13_500)));
    let mut omissions = Omissions::new();
    let mut shown = Vec::new();
    for _ in 0..5 {
        let (_, output) = window(item.clone(), &omissions, [900, 300], &mut fonts)?;
        let seen = Seen::of(&output, &mut fonts)?;
        assert!(seen.glyphs <= MAX_MATH_ITEMS);
        shown.push(seen.glyphs);
        omissions.step(&item, OmissionStep::More);
    }
    assert_eq!(omissions.of(&item), []);
    // Ten terms are shown, each with its sign, then twenty and forty, and then
    // only the note is another one.
    let more = letters("60 more terms do not fit") - letters("60 terms");
    let steps: Vec<usize> = shown.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(steps, [10 * 41, 20 * 41, more, 0]);
    Ok(())
}

#[test]
fn a_step_with_no_room_for_its_note_either_changes_nothing() -> Checked {
    let mut fonts = font_set()?;
    // As above, with less room: for ten terms, or for forty, but in place of the
    // note not for the longer one.
    let sum = vec!["7".repeat(40); 100].join("+");
    let more = letters("60 more terms do not fit") - letters("60 terms");
    for (steps, digits) in [(0, 15_885), (2, 14_655)] {
        let item = with_condition(&sum, &format!("{} != 0", "1".repeat(digits)));
        let mut omissions = Omissions::new();
        let mut glyphs = |omissions: &Omissions| -> Checked<usize> {
            let (_, output) = window(item.clone(), omissions, [900, 300], &mut fonts)?;
            let texts = commands(&output)?.iter().map(Command::items);
            assert!(Seen::of(&output, &mut fonts)?.glyphs > digits);
            Ok(texts.sum())
        };
        for _ in 0..steps {
            omissions.step(&item, OmissionStep::More);
        }
        let before = glyphs(&omissions)?;
        assert!(before <= MAX_MATH_ITEMS && before + more > MAX_MATH_ITEMS);
        omissions.step(&item, OmissionStep::More);
        assert_eq!(glyphs(&omissions)?, before, "{digits}");
        // Closed again, it is as before the step in any case.
        omissions.step(&item, OmissionStep::Less);
        assert_eq!(glyphs(&omissions)?, before, "{digits}");
    }
    Ok(())
}

#[test]
fn a_place_can_be_opened_after_another_one_that_is_too_much_to_draw() -> Checked {
    let mut fonts = font_set()?;
    // As above, with a product of 30 factors for the last term.
    let numbers = vec!["7".repeat(40); 99].join("+");
    let sum = format!("{numbers}+{}", vec!["a"; 30].join("*"));
    let item = with_condition(&sum, &format!("{} != 0", "1".repeat(13_500)));
    let mut omissions = Omissions::new();
    let mut glyphs = |omissions: &Omissions| -> Checked<usize> {
        let (_, output) = window(item.clone(), omissions, [900, 300], &mut fonts)?;
        Ok(Seen::of(&output, &mut fonts)?.glyphs)
    };
    for _ in 0..2 {
        omissions.step(&item, OmissionStep::More);
    }
    let forty = glyphs(&omissions)?;
    // The third step is too much, so the place says that no more fits.
    omissions.step(&item, OmissionStep::More);
    let refused = glyphs(&omissions)?;
    let more = letters("60 more terms do not fit") - letters("60 terms");
    assert_eq!(refused, forty + more);
    // The product has room: its thirty factors and the signs between them take
    // the place of ten, their signs, the mark and its note.
    omissions.step(&item, OmissionStep::Next);
    omissions.step(&item, OmissionStep::More);
    let factors = 30 + 29 - (10 + 10 + 1 + letters("20 factors"));
    assert_eq!(glyphs(&omissions)?, refused + factors);
    assert!(refused + factors <= MAX_MATH_ITEMS);
    Ok(())
}

#[test]
fn a_step_with_which_a_value_is_too_long_to_be_broken_is_not_shown() -> Checked {
    let mut fonts = font_set()?;
    // Close to as many nodes and characters as there may be. In one line it is
    // longer than the largest coordinate only at twice the font size. The
    // condition is a formula at every size.
    let item = with_condition(&vec!["mmmmm"; 2_040].join("+"), "x != 0");
    let mut omissions = Omissions::new();
    for _ in 0..8 {
        omissions.step(&item, OmissionStep::More);
    }
    assert_eq!(omissions.of(&item), []);
    let mut glyphs = |tier| -> Checked<usize> {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let mut app = Calc::with_result(item.clone(), Versions::default(), Shows::ResultInScrolls)?;
        app.omissions = omissions.clone();
        let (_, output) = Ran::first_with_tokens(app, 900, 300, tokens, &mut fonts)?;
        Ok(Seen::of(&output, &mut fonts)?.glyphs)
    };
    let condition = letters("x≠0");
    assert_eq!(glyphs(FontTier::Standard)?, 2_040 * 5 + 2_039 + condition);
    let note = letters("1400 more terms do not fit");
    assert_eq!(glyphs(FontTier::Double)?, 640 * 6 + 1 + note + condition);
    Ok(())
}

#[test]
fn the_notes_are_in_the_language_of_the_interface() -> Checked {
    let mut fonts = font_set()?;
    let item = value(vec!["1"; 40].join("+"));
    for (locale, note) in [(Locale::En, "30 terms"), (Locale::De, "30 Summanden")] {
        let mut app = Calc::with_result(item.clone(), Versions::default(), Shows::ResultInScrolls)?;
        app.locale = locale;
        let (_, output) = Ran::first_on(app, 900, 300, &mut fonts)?;
        let seen = Seen::of(&output, &mut fonts)?;
        assert_eq!(seen.glyphs, 21 + letters(note), "{note}");
    }
    Ok(())
}

/// The ground of the selected place in the frame of `output`, moved by the
/// clips around it.
fn ground(output: &Output) -> Checked<Option<Rect>> {
    let mut at = vec![Point::default()];
    for command in commands(output)? {
        match command {
            Command::PushClip { offset, .. } => {
                let last = at.last().copied().unwrap_or_default();
                let next = last.translated(offset.x, offset.y).ok_or("an offset")?;
                at.push(next);
            }
            Command::PopClip => {
                at.pop();
            }
            Command::FillRect { rect, color } if *color == TOKENS.color(ColorToken::Selection) => {
                let last = at.last().copied().unwrap_or_default();
                let origin = rect.origin().translated(last.x, last.y).ok_or("a place")?;
                return Ok(Some(Rect::new(origin, rect.size())));
            }
            _ => {}
        }
    }
    Ok(None)
}

#[test]
fn the_selected_place_comes_into_view_once() -> Checked {
    let mut fonts = font_set()?;
    // Three long sums below each other, higher than the window.
    let long = |name: &str| vec![name; 30].join("*");
    let item = value(format!("{} + {} + {}", long("a"), long("b"), long("c")));
    let size = [140, 60];
    let window_of = |ran: &Ran| (ran.width as i32 * 64, ran.height as i32 * 64);
    let is_inside = |rect: Rect, ran: &Ran| {
        let (width, height) = window_of(ran);
        let (x, y) = (rect.origin().x.units(), rect.origin().y.units());
        x >= 0
            && y >= 0
            && x + rect.size().width().units() <= width
            && y + rect.size().height().units() <= height
    };
    let (mut ran, output) = window(item.clone(), &Omissions::new(), size, &mut fonts)?;
    assert_eq!(ground(&output)?, None);
    let step = |ran: &mut Ran, step, fonts: &mut FontSet| {
        assert!(ran.app.omissions.step(&item, step));
        ran.runtime.mark_view_dirty();
        ran.round(Vec::new(), fonts)
    };
    let mut tops = Vec::new();
    for next in [OmissionStep::Next, OmissionStep::Next, OmissionStep::Next] {
        let output = step(&mut ran, next, &mut fonts)?;
        let place = ground(&output)?.ok_or("no ground")?;
        assert!(is_inside(place, &ran), "{place:?}");
        tops.push(scrolled(&ran)?.0);
    }
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "{tops:?}");

    // The reader scrolls to the top, and the place does not come back by
    // itself, also when the window changes.
    ran.app.scrolls[0].push((1, ScrollStep::Start));
    for width in [size[0], size[0] + 20] {
        ran.width = width;
        ran.runtime.mark_view_dirty();
        ran.round(Vec::new(), &mut fonts)?;
        assert_eq!(scrolled(&ran)?.0, Fx::ZERO, "{width}");
    }
    // The first place is the next after the last one, and the one before it is
    // the last one again.
    for (next, is_top) in [(OmissionStep::Next, true), (OmissionStep::Previous, false)] {
        let output = step(&mut ran, next, &mut fonts)?;
        let place = ground(&output)?.ok_or("no ground")?;
        assert!(is_inside(place, &ran), "{place:?}");
        let rest = ran.app.omissions.of(&item);
        let selected = ran.app.omissions.selected();
        let expected = if is_top { rest.first() } else { rest.last() };
        assert_eq!(selected, expected.map(Omission::id));
    }
    Ok(())
}

#[test]
fn the_ground_of_a_place_in_a_formula_beside_its_head_is_behind_the_place() -> Checked {
    let mut fonts = font_set()?;
    let item = value(vec!["a"; 30].join("*"));
    let mut omissions = Omissions::new();
    omissions.step(&item, OmissionStep::Next);
    let (_, output) = window(item, &omissions, [900, 60], &mut fonts)?;
    // The head is drawn first, and the formula begins behind it.
    let runs = commands(&output)?
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs { glyphs, .. } => glyphs.last(),
            _ => None,
        });
    let head = runs.map(|last| last.origin.x).next().ok_or("no head")?;
    let place = ground(&output)?.ok_or("no ground")?;
    assert!(place.origin().x > head, "{place:?} {head:?}");
    Ok(())
}

#[test]
fn a_digit_more_is_counted_in_the_layouts_of_each_control_of_a_formula() -> Checked {
    let mut fonts = font_set()?;
    let mut bytes = |app: Checked<Calc>| -> Checked<usize> {
        let (ran, _) = Ran::first_on(app?, 400, 60, &mut fonts)?;
        Ok(ran.runtime.layout_reading().bytes)
    };
    // In the boxes of the formula it is something to draw, in what its node draws
    // and in the formula, and starts somewhere. The third one of a number has no
    // place for a cursor of its own. It is also a glyph in what the control keeps
    // to draw, and an item of the display list.
    let digit = 64 + 40 + 4 + 16 + 32;
    // The result and the read-only formula keep their text too.
    let result = |text| Calc::with_result(value(text), Versions::default(), Shows::Result);
    assert_eq!(bytes(result("1/234"))? - bytes(result("1/23"))?, digit + 1);
    // The head of a result is a paragraph beside its formula. One more digit
    // there is a glyph of it and an item of the display list.
    let headed = |settings| {
        let versions = Versions {
            settings: SettingsVersion::new(settings),
            ..Versions::default()
        };
        let item = DisplayItem {
            versions,
            ..value("1/23")
        };
        Calc::with_result(item, versions, Shows::Result)
    };
    assert_eq!(bytes(headed(10))? - bytes(headed(1))?, 16 + 32);
    let formula = |text| {
        let parts = value(text).parts().map_err(failed)?;
        Ok(Calc::with_math(parts[0].tree().clone(), Point::default()))
    };
    assert_eq!(
        bytes(formula("1/234"))? - bytes(formula("1/23"))?,
        digit + 1
    );
    // The editing control keeps a cell of its line of text.
    let line = |text| Ok(Calc::over(keyed(text)?));
    assert_eq!(bytes(line("1234"))? - bytes(line("123"))?, digit + 8);
    Ok(())
}

#[test]
fn steps_open_places_one_after_the_other_and_close_them_again() {
    let long = |name: &str, count: usize| vec![name; count].join("*");
    // Two products in a sum: 30 factors open in one step and 50 in two.
    let item = value(format!("{} + {}", long("a", 30), long("b", 50)));
    let counts = |omissions: &Omissions| -> Vec<usize> {
        omissions.of(&item).iter().map(Omission::count).collect()
    };
    let mut omissions = Omissions::new();
    assert_eq!(counts(&omissions), [20, 40]);
    // Nothing is opened, so nothing closes.
    assert!(!omissions.step(&item, OmissionStep::Less));
    assert_eq!(omissions, Omissions::new());
    // The first place opens and is gone, so the one after it is selected.
    assert!(omissions.step(&item, OmissionStep::More));
    assert_eq!(counts(&omissions), [40]);
    assert_eq!(omissions.selected(), Some(omissions.of(&item)[0].id()));
    assert!(omissions.step(&item, OmissionStep::More));
    assert_eq!(counts(&omissions), [30]);
    assert!(omissions.step(&item, OmissionStep::More));
    // Nothing is left out, and there is no place to move to.
    assert_eq!(counts(&omissions), [0; 0]);
    assert_eq!(omissions.selected(), None);
    for step in [
        OmissionStep::More,
        OmissionStep::Next,
        OmissionStep::Previous,
    ] {
        assert!(!omissions.step(&item, step), "{step:?}");
    }
    // Closing goes back the same way and selects what it closed.
    for (rest, selected) in [(vec![30], 0), (vec![40], 0), (vec![20, 40], 0)] {
        assert!(omissions.step(&item, OmissionStep::Less));
        assert_eq!(counts(&omissions), rest);
        assert_eq!(
            omissions.selected(),
            Some(omissions.of(&item)[selected].id())
        );
    }
    // Another value starts from the beginning.
    omissions.step(&item, OmissionStep::More);
    omissions.clear();
    assert_eq!(counts(&omissions), [20, 40]);
    assert_eq!(omissions.selected(), None);
}

#[test]
fn a_place_stays_selected_when_a_step_shows_new_ones_in_front_of_it() {
    // Each of the 100 numbers has a place of its own.
    let item = value(vec!["7".repeat(50); 100].join("+"));
    let mut omissions = Omissions::new();
    for _ in 0..6 {
        omissions.step(&item, OmissionStep::Next);
    }
    let places = omissions.of(&item);
    let sum = &places[5];
    assert_eq!((sum.what(), sum.count()), (Elided::Terms, 90));
    assert_eq!(omissions.selected(), Some(sum.id()));
    // The sum shows five numbers more at each end, and then ten.
    for (count, at) in [(80, 10), (60, 20)] {
        assert!(omissions.step(&item, OmissionStep::More));
        assert_eq!(omissions.selected(), Some(sum.id()));
        let places = omissions.of(&item);
        assert_eq!((places[at].id(), places[at].count()), (sum.id(), count));
    }
    // It is whole now, so the first number that was not there is selected.
    assert!(omissions.step(&item, OmissionStep::More));
    let places = omissions.of(&item);
    assert_eq!(places.len(), 100);
    assert_eq!(places[20].what(), Elided::Digits);
    assert_eq!(omissions.selected(), Some(places[20].id()));
}
