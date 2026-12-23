//! The same text gives the same glyphs and lines, the characters of formulas
//! the same glyphs of the same fonts, and 40 of these glyphs the same masks
//! at 30 sizes: laid out twice by one font set, by two font sets and in two
//! processes. The hash containers inside parley and its dependencies take
//! seeds that change from process to process, so the second process is a run
//! of this test binary of its own, which writes what it laid out to its
//! standard output.

pub mod support;

use std::fmt::Write;
use std::process::Command;

use kosmo_render::{
    Command as Drawing, Glyph, GlyphCoverage, GlyphKey, ListBuilder, Step, VelloRasterizer,
};
use kosmo_text::{FontSet, MATH};
use kosmo_types::Point;
use support::{
    BLACK, BREAKS, Checked, STRINGS, failed, font_set, lay_out, math_characters, math_glyphs,
    math_sizes, runs,
};

/// The line that starts what [`this_process_writes_its_layout`] writes.
const BEGIN: &str = "--- the layout of this process ---\n";

/// The line that ends it.
const END: &str = "--- end of the layout ---\n";

/// The glyphs that `set` chooses at each script level for the characters of
/// formulas and for one of Fira Math, one that Fira Math lacks and Fira Sans
/// has and one that no font has, as text: for each of them its font, its
/// number and whether it is missing.
fn choices(set: &mut FontSet) -> Checked<String> {
    let mut text = String::new();
    let math = set.math();
    let others = ['\u{1d465}', '\u{108}', '\u{4e2d}'];
    for c in math_characters()?.into_iter().chain(others) {
        for level in 0..=2 {
            let glyph = math.glyph(c, level);
            let (font, id) = (glyph.font.get(), glyph.id.get());
            writeln!(text, "{c:?} {level} {font} {id} {}", glyph.missing).map_err(failed)?;
        }
    }
    Ok(text)
}

/// The masks of the glyphs of formulas at each of their sizes, as `set`
/// fills them, as text: for each mask its place, its sides and its bytes. It
/// is an error when nothing is drawn for one of them.
fn masks(set: &mut FontSet) -> Checked<String> {
    let glyphs = math_glyphs(set);
    let mut builder = ListBuilder::new();
    for size in math_sizes() {
        let placed = glyphs.iter().map(|glyph| Glyph {
            id: glyph.id,
            origin: Point::default(),
        });
        let run = Drawing::Glyphs {
            font: MATH,
            size,
            color: BLACK,
            glyphs: placed.collect(),
        };
        builder.push(run).map_err(failed)?;
    }
    let list = builder.finish().map_err(failed)?;
    set.prepare(&list, &mut VelloRasterizer::new())
        .map_err(failed)?;
    let mut text = String::new();
    for size in math_sizes() {
        for glyph in &glyphs {
            let key = GlyphKey {
                font: MATH,
                size,
                glyph: glyph.id,
                step: Step::Whole,
            };
            let mask = set.glyphs().coverage(key).ok_or("no mask")?;
            if mask.coverage().iter().all(|value| *value == 0) {
                return Err("an empty mask".into());
            }
            let place = (mask.left(), mask.top(), mask.width(), mask.height());
            write!(text, "{} {} {place:?} ", glyph.id.get(), size.units()).map_err(failed)?;
            for value in mask.coverage() {
                write!(text, "{value:02x}").map_err(failed)?;
            }
            text.push('\n');
        }
    }
    Ok(text)
}

/// The runs of every string and the lines of every case of line breaking,
/// laid out by `set`, as text: the display lists of the runs, and for each
/// line its bytes, its baseline and its glyphs; then the [`choices`] and the
/// [`masks`].
fn layout(set: &mut FontSet) -> Checked<String> {
    let mut text = String::new();
    for shaped in &STRINGS {
        for run in runs(set, shaped)? {
            write!(text, "{} {run}", shaped.name).map_err(failed)?;
        }
    }
    for case in &BREAKS {
        let paragraph = lay_out(set, case.text, case.font, 16, case.width)?;
        writeln!(
            text,
            "{} {}x{}",
            case.name,
            paragraph.width().units(),
            paragraph.height().units()
        )
        .map_err(failed)?;
        for line in paragraph.lines() {
            write!(
                text,
                "  {:?} baseline {}:",
                line.text(),
                line.baseline().units()
            )
            .map_err(failed)?;
            for glyph in line.glyphs() {
                write!(
                    text,
                    " {}@{},{}",
                    glyph.id.get(),
                    glyph.origin.x.units(),
                    glyph.origin.y.units()
                )
                .map_err(failed)?;
            }
            text.push('\n');
        }
    }
    let (choices, masks) = (choices(set)?, masks(set)?);
    if choices.lines().count() != 165 * 3 {
        return Err("not 165 characters at 3 levels".into());
    }
    if masks.lines().count() != 40 * 30 {
        return Err("not 40 glyphs at 30 sizes".into());
    }
    Ok(text + &choices + &masks)
}

#[test]
fn one_font_set_lays_the_same_text_out_alike_twice() -> Checked {
    let mut set = font_set()?;
    let first = layout(&mut set)?;
    assert_eq!(layout(&mut set)?, first);
    assert_eq!(layout(&mut font_set()?)?, first);
    for case in &BREAKS {
        let once = lay_out(&mut set, case.text, case.font, 16, case.width)?;
        let again = lay_out(&mut font_set()?, case.text, case.font, 16, case.width)?;
        assert_eq!(once, again, "{}", case.name);
    }
    Ok(())
}

/// The test that the second process runs: it writes the layout between
/// [`BEGIN`] and [`END`]. Run in this process, its output is captured.
#[test]
fn this_process_writes_its_layout() -> Checked {
    let layout = layout(&mut font_set()?)?;
    print!("{BEGIN}{layout}{END}");
    Ok(())
}

#[test]
fn another_process_lays_the_same_text_out_alike() -> Checked {
    let ours = layout(&mut font_set()?)?;
    let binary = std::env::current_exe().map_err(failed)?;
    let output = Command::new(binary)
        .args([
            "this_process_writes_its_layout",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .map_err(failed)?;
    let stdout = String::from_utf8(output.stdout).map_err(failed)?;
    assert!(output.status.success(), "{stdout}");
    let start = stdout
        .find(BEGIN)
        .ok_or("no layout from the other process")?
        + BEGIN.len();
    let end = stdout[start..].find(END).ok_or("no end of the layout")? + start;
    assert_eq!(&stdout[start..end], ours);
    Ok(())
}
