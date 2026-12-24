//! How often a font set shapes text and breaks it into lines: once for each
//! paragraph and each caret, whether it was laid out before or not. The
//! counts exist only with the feature `call-probes`.

#![cfg(feature = "call-probes")]

pub mod support;

use kosmo_render::VelloRasterizer;
use kosmo_text::{LayoutCounts, MAX_WIDTH, MONO, SANS, TextError, TextStyle};
use kosmo_types::{Fx, Point};
use support::{Checked, failed, font_set, list, math_glyphs, px, stretched};

fn counts(shaped: u64, broken: u64) -> LayoutCounts {
    LayoutCounts { shaped, broken }
}

#[test]
fn a_paragraph_is_shaped_and_broken_once_for_each_call() -> Checked {
    let mut set = font_set()?;
    let mut other = font_set()?;
    assert_eq!(set.layout_counts(), LayoutCounts::default());
    let sans = TextStyle::new(SANS, px(16)?).map_err(failed)?;
    let mono = TextStyle::new(MONO, px(12)?).map_err(failed)?;
    // Several lines are one paragraph, and the same text again is another.
    for (calls, (style, width)) in [
        (sans, None),
        (sans, Some(px(40)?)),
        (sans, Some(px(40)?)),
        (mono, Some(Fx::ZERO)),
    ]
    .into_iter()
    .enumerate()
    {
        let calls = calls as u64;
        assert_eq!(set.layout_counts(), counts(calls, calls));
        set.layout("one half\nand 1/3", style, width)
            .map_err(failed)?;
        assert_eq!(set.layout_counts(), counts(calls + 1, calls + 1));
    }
    set.layout("", sans, None).map_err(failed)?;
    assert_eq!(set.layout_counts(), counts(5, 5));
    // Each font set counts its own.
    assert_eq!(other.layout_counts(), LayoutCounts::default());
    other.layout("1", sans, None).map_err(failed)?;
    assert_eq!(
        (other.layout_counts(), set.layout_counts()),
        (counts(1, 1), counts(5, 5))
    );
    Ok(())
}

#[test]
fn a_caret_is_shaped_and_broken_once_for_each_call() -> Checked {
    let mut set = font_set()?;
    let style = TextStyle::new(MONO, px(16)?).map_err(failed)?;
    for (calls, offset) in (1..).zip([0, 3, 99]) {
        set.caret_x("1/3 + 1", style, offset).map_err(failed)?;
        assert_eq!(set.layout_counts(), counts(calls, calls));
    }
    Ok(())
}

#[test]
fn an_early_error_and_the_glyphs_of_formulas_count_nothing() -> Checked {
    let mut set = font_set()?;
    let style = TextStyle::new(SANS, px(16)?).map_err(failed)?;
    let wide = Fx::from_units(MAX_WIDTH.units() + 1);
    for width in [Fx::from_units(-1), wide] {
        assert_eq!(
            set.layout("1/3", style, Some(width)),
            Err(TextError::WidthOutOfRange(width))
        );
    }
    math_glyphs(&mut set);
    let corner = Point::new(px(2)?, px(200)?);
    let mut math = set.math();
    let pieces = stretched(&mut math, '(', 6_250, px(16)?, corner)?;
    math.assembly_path(&pieces, px(16)?);
    assert_eq!(set.layout_counts(), LayoutCounts::default());
    // Drawing a paragraph does not lay it out again.
    let paragraph = set.layout("1/3", style, None).map_err(failed)?;
    let list = list(&paragraph, 0, 0)?;
    let mut rasterizer = VelloRasterizer::new();
    set.prepare(&list, &mut rasterizer).map_err(failed)?;
    set.clear_glyphs();
    set.prepare(&list, &mut rasterizer).map_err(failed)?;
    assert_eq!(set.layout_counts(), counts(1, 1));
    Ok(())
}
