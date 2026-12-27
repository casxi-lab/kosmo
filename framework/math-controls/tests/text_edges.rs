//! The right edge of a line of text: the last glyph is drawn whole where the box
//! of the text ends with its advance, in the box itself and in a scroll view of its
//! width, at every font size, also when only the pixels behind the box are drawn
//! again; and a text that does not fit is cut at the box.

mod support;

use kosmo_math_model::display::{Content, DisplayItem, ErrorKind};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{EditBuffer, Fragment, Place};
use kosmo_render::{Command, RenderTarget};
use kosmo_text::FontSet;
use kosmo_types::{BufferDesc, Damage, Fx, PixelFormat, Rect};
use kosmo_ui::{Appearance, ContrastMode, FontTier, TOKENS, Tokens, TreeBox};
use support::golden::{compare, draw_commands, on_background, render};
use support::results::{division_by_zero, error};
use support::{Calc, Checked, Ran, SURFACE, Shows, failed, font_set};

/// The size of the surface in pixels: wide enough for each text on one line.
const WIDTH: u32 = 1_200;

/// The bytes of a row of pixels of that width.
const ROW: usize = WIDTH as usize * 4;
const HEIGHT: u32 = 64;

/// The result view in a box that is as wide as its text.
const IN_FLEX: Shows = Shows::ResultInFlex { scrolls: false };

/// The states whose texts are tested: those of kalyx, and texts that end with a
/// letter that reaches beyond its advance, with a bracket and with wide letters.
const STATES: [&str; 10] = [
    "Unsolved",
    "Undefined",
    "IterationLimit",
    "Unknown",
    "Indeterminate",
    "f",
    "(x)",
    "WWW",
    "j",
    "k",
];

fn state(name: &str) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: Content::State(name.to_string()),
    }
}

/// Five errors, two of them at a place, and the states, each with its name.
fn lines() -> Checked<Vec<(String, DisplayItem)>> {
    let root = EditBuffer::new().root();
    let fragment = Fragment::new(root, 0..4).ok_or("no fragment 0..4")?;
    let not_polynomial = Content::Error {
        kind: ErrorKind::NotPolynomial,
        place: Place::Fragment(fragment),
        characters: None,
    };
    let not_polynomial = DisplayItem {
        versions: Versions::default(),
        content: not_polynomial,
    };
    let mut lines = vec![
        ("division at a place".to_string(), division_by_zero()?),
        ("polynomial at a place".to_string(), not_polynomial),
    ];
    for kind in [
        ErrorKind::OutsideDomain,
        ErrorKind::DeadlineExceeded,
        ErrorKind::DivisionByZero,
    ] {
        lines.push((kind.name().to_string(), error(kind)));
    }
    lines.extend(STATES.map(|name| (name.to_string(), state(name))));
    Ok(lines)
}

/// The commands of the first frame of `item` on a surface `width` pixels wide, and
/// the box of its text.
fn frame(
    item: &DisplayItem,
    shows: Shows,
    width: u32,
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<(Vec<Command>, TreeBox)> {
    let app = Calc::with_result(item.clone(), Versions::default(), shows)?;
    let (ran, output) = Ran::first_with_tokens(app, width, HEIGHT, tokens, fonts)?;
    let [(_, frame, _)] = output.frames.as_slice() else {
        return Err(format!("no one frame: {:?}", output.record.lines()));
    };
    let laid = ran.runtime.layout(SURFACE).ok_or("no layout")?;
    let text = laid.boxes().last().filter(|last| last.text.is_some());
    let text = text.ok_or("the last box has no text")?;
    Ok((frame.commands().to_vec(), text.clone()))
}

/// `commands` with every clip that has the place and the height of `text`, but
/// reaches beyond it, cut to its width again, and how many there were.
fn cut_to_the_box(commands: &[Command], text: &TreeBox) -> Checked<(Vec<Command>, usize)> {
    let mut cut = 0;
    let commands = commands.iter().map(|command| match command {
        Command::PushClip { rect, offset }
            if rect.origin() == text.position
                && rect.size().height() == text.size.height()
                && rect.size().width() > text.size.width() =>
        {
            cut += 1;
            let rect = Rect::new(rect.origin(), text.size);
            Command::PushClip {
                rect,
                offset: *offset,
            }
        }
        command => command.clone(),
    });
    let commands = commands.collect();
    Ok((commands, cut))
}

#[test]
fn a_line_of_text_is_whole_in_a_box_of_its_width_at_every_font_size() -> Checked {
    let mut fonts = font_set()?;
    let mut drawn = 0;
    for tier in FontTier::ALL {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        for (name, item) in lines()? {
            let mut pixels = |shows| -> Checked<(Vec<u8>, TreeBox)> {
                let (commands, text) = frame(&item, shows, WIDTH, tokens, &mut fonts)?;
                let pixels = draw_commands(&commands, WIDTH, HEIGHT, tokens, &mut fonts)?;
                Ok((pixels, text))
            };
            let (whole, wide) = pixels(Shows::Result)?;
            assert_eq!(wide.size.width(), width_of(WIDTH)?, "{name}");
            for scrolls in [false, true] {
                let (in_flex, text) = pixels(Shows::ResultInFlex { scrolls })?;
                let what = format!("{name} at {tier:?}, scrolls {scrolls}");
                // The box did not get wider, so nothing beside it moves.
                let laid = text.text.as_ref().ok_or("no text")?;
                assert_eq!(text.size.width(), laid.paragraph.width(), "{what}");
                compare(&what, WIDTH, &whole, &in_flex)?;
                drawn += 1;
            }
        }
    }
    assert_eq!(drawn, 15 * 2 * 4);
    Ok(())
}

#[test]
fn a_clip_at_the_box_would_dim_the_last_glyph() -> Checked {
    let mut fonts = font_set()?;
    let mut dimmed = Vec::new();
    for (name, item) in lines()? {
        let (commands, text) = frame(&item, IN_FLEX, WIDTH, TOKENS, &mut fonts)?;
        let (cut, clips) = cut_to_the_box(&commands, &text)?;
        assert_eq!(clips, 1, "{name}");
        let [whole, cut] =
            [commands, cut].map(|list| draw_commands(&list, WIDTH, HEIGHT, TOKENS, &mut fonts));
        if whole? != cut? {
            dimmed.push(name);
        }
    }
    let expected = [
        "division at a place",
        "polynomial at a place",
        "IterationLimit",
        "f",
        "k",
    ];
    assert_eq!(dimmed, expected);
    Ok(())
}

#[test]
fn a_text_that_does_not_fit_is_cut_at_its_box() -> Checked {
    const NARROW: u32 = 40;
    let mut fonts = font_set()?;
    let (commands, text) = frame(
        &state("IterationLimit"),
        IN_FLEX,
        NARROW,
        TOKENS,
        &mut fonts,
    )?;
    let laid = text.text.as_ref().ok_or("no text")?;
    assert!(laid.paragraph.width() > text.size.width());
    assert_eq!(text.size.width(), width_of(NARROW)?);
    let clips = commands.iter().filter_map(|command| match command {
        Command::PushClip { rect, .. } => Some(rect.size().width()),
        _ => None,
    });
    assert_eq!(clips.max(), Some(text.size.width()));
    // On a wider canvas nothing is drawn beside the box.
    let drawn = draw_commands(&commands, WIDTH, HEIGHT, TOKENS, &mut fonts)?;
    let empty = draw_commands(&[], WIDTH, HEIGHT, TOKENS, &mut fonts)?;
    let beside = |pixels: &[u8]| -> Vec<u8> {
        let rows = pixels[support::golden::HEADER..].as_chunks::<ROW>().0;
        rows.iter()
            .flat_map(|row| row[NARROW as usize * 4..].to_vec())
            .collect()
    };
    assert_eq!(beside(&drawn), beside(&empty));
    assert_ne!(drawn, empty);
    Ok(())
}

#[test]
fn the_pixels_behind_the_box_are_drawn_again_alone() -> Checked {
    let mut fonts = font_set()?;
    for scrolls in [false, true] {
        let shows = Shows::ResultInFlex { scrolls };
        let (commands, text) = frame(&state("f"), shows, WIDTH, TOKENS, &mut fonts)?;
        let list = on_background(&commands, WIDTH, HEIGHT, TOKENS)?;
        let desc =
            BufferDesc::new(WIDTH, HEIGHT, WIDTH * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
        let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
        let whole = target.whole();
        render(&list, &whole, &mut target, &mut fonts)?;
        let expected = target.bytes().to_vec();

        // From the pixel in which the box ends.
        let end = text
            .position
            .x
            .checked_add(text.size.width())
            .ok_or("no end")?;
        let end = u32::try_from(end.units().div_euclid(Fx::UNITS_PER_PIXEL)).map_err(failed)?;
        let mut behind = Damage::new(desc);
        behind.add(end, 0, 8, HEIGHT);
        for row in target.bytes_mut().as_chunks_mut::<ROW>().0 {
            row[end as usize * 4..(end as usize + 8) * 4].fill(0);
        }
        assert!(target.bytes() != expected);
        render(&list, &behind, &mut target, &mut fonts)?;
        assert!(target.bytes() == expected, "scrolls {scrolls}");
    }
    Ok(())
}

/// `pixels` as a length.
fn width_of(pixels: u32) -> Checked<Fx> {
    let length = i32::try_from(pixels).ok().and_then(Fx::from_pixels);
    length.ok_or_else(|| format!("{pixels} pixels do not fit"))
}
