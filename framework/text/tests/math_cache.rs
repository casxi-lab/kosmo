//! The glyph cache with the glyphs of formulas: how much of it the formulas
//! of a screen take at every size of the body text, and what happens at its
//! real limits.
//!
//! `data/formulas.tsv` lists 24 formulas, inputs and results of a
//! calculator, each with its glyphs: runs separated by spaces, each a script
//! level, a colon and characters. `#` and a number after a character stand
//! for that variant of it, counted from 1. Rules and characters made of parts
//! are paths, which the cache does not hold.

pub mod support;

use kosmo_render::{
    Command, CoverageMask, DisplayList, Glyph, GlyphCoverage, GlyphId, GlyphKey, ImageStore,
    ListBuilder, Rasterizer, RenderTarget, Step, VelloRasterizer,
};
use kosmo_text::{FontGlyph, FontSet, GlyphError, MATH, MAX_GLYPH_BYTES, MAX_GLYPH_ENTRIES};
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point};
use support::{BLACK, Checked, failed, font_set, math_sizes, px, scaled};

const FORMULAS: &str = include_str!("data/formulas.tsv");

/// The glyphs of the runs `runs` of a formula with their script levels, in
/// their order. A variant is one of the glyph for level 0.
fn glyphs(set: &mut FontSet, runs: &str) -> Checked<Vec<(usize, FontGlyph)>> {
    let math = set.math();
    let mut glyphs = Vec::new();
    for run in runs.split(' ') {
        let (level, characters) = run.split_once(':').ok_or("a run without a level")?;
        let level: u8 = level.parse().map_err(failed)?;
        let mut rest = characters.chars().peekable();
        while let Some(character) = rest.next() {
            let stretched = rest.next_if_eq(&'#').is_some();
            let mut glyph = math.glyph(character, if stretched { 0 } else { level });
            assert!(!glyph.missing, "{character:?}");
            if stretched {
                let mut variant = 0;
                while let Some(digit) = rest.next_if(char::is_ascii_digit) {
                    variant = 10 * variant + digit.to_digit(10).ok_or("no digit")? as usize;
                }
                let variants = math.variants(glyph);
                glyph = variants.get(variant - 1).ok_or("no such variant")?.glyph;
            }
            glyphs.push((level.into(), glyph));
        }
    }
    Ok(glyphs)
}

/// The formulas at the size of the body text and of its two script levels
/// `sizes`: each on a line of its own, the glyphs one after the other from
/// the left by their advance widths.
fn screen(set: &mut FontSet, sizes: &[Fx]) -> Checked<DisplayList> {
    let mut builder = ListBuilder::new();
    for (line, formula) in (1..).zip(FORMULAS.lines().skip(1)) {
        let (_, runs) = formula.split_once('\t').ok_or("a formula without runs")?;
        let mut x = Fx::ZERO;
        for (level, glyph) in glyphs(set, runs)? {
            let size = *sizes.get(level).ok_or("no such level")?;
            let math = set.math();
            let advance = scaled(math.advance(glyph), size, math.units_per_em(glyph.font));
            let run = Command::Glyphs {
                font: glyph.font,
                size,
                color: BLACK,
                glyphs: vec![Glyph {
                    id: glyph.id,
                    origin: Point::new(x, px(line * 64)?),
                }],
            };
            builder.push(run).map_err(failed)?;
            x = x.checked_add(advance).ok_or("too wide")?;
        }
    }
    builder.finish().map_err(failed)
}

/// The glyphs of [`screen`], each at every step, so with all the masks that
/// it can have at its size wherever it stands.
fn every_step(set: &mut FontSet, sizes: &[Fx]) -> Checked<DisplayList> {
    let mut builder = ListBuilder::new();
    for formula in FORMULAS.lines().skip(1) {
        let (_, runs) = formula.split_once('\t').ok_or("a formula without runs")?;
        for (level, glyph) in glyphs(set, runs)? {
            let run = Command::Glyphs {
                font: glyph.font,
                size: *sizes.get(level).ok_or("no such level")?,
                color: BLACK,
                glyphs: Step::ALL
                    .map(|step| Glyph {
                        id: glyph.id,
                        origin: Point::new(step.offset(), Fx::ZERO),
                    })
                    .to_vec(),
            };
            builder.push(run).map_err(failed)?;
        }
    }
    builder.finish().map_err(failed)
}

/// The entries and the bytes that the formulas take at each size of the
/// body text, in pixels per em.
const TAKEN: [(i32, usize, usize); 10] = [
    (12, 103, 5_077),
    (15, 103, 7_360),
    (16, 100, 8_181),
    (18, 100, 9_717),
    (20, 102, 12_311),
    (24, 101, 16_951),
    (30, 102, 25_998),
    (32, 101, 29_166),
    (36, 101, 37_016),
    (48, 103, 63_599),
];

#[test]
fn the_formulas_of_a_screen_at_every_size_take_less_than_half_of_the_cache() -> Checked {
    let mut set = font_set()?;
    let mut rasterizer = VelloRasterizer::new();
    let mut taken = Vec::new();
    for sizes in math_sizes().chunks(3) {
        let list = screen(&mut set, sizes)?;
        let before = (set.glyphs().entries(), set.glyphs().bytes());
        let prepared = set.prepare(&list, &mut rasterizer).map_err(failed)?;
        let entries = set.glyphs().entries() - before.0;
        // No size shares a mask with another one, and nothing is evicted.
        assert_eq!((prepared.keys, prepared.filled), (entries, entries));
        assert_eq!(prepared.evicted, 0);
        let bytes = set.glyphs().bytes() - before.1;
        taken.push((sizes[0].units() / 64, entries, bytes));
    }
    assert_eq!(taken, TAKEN);
    let (entries, bytes) = (set.glyphs().entries(), set.glyphs().bytes());
    assert_eq!((entries, bytes), (1_016, 215_376));
    // A limit of less than twice what they take would be raised.
    assert!(2 * entries <= MAX_GLYPH_ENTRIES && 2 * bytes <= MAX_GLYPH_BYTES);

    // Other places of the glyphs take other steps, at most all four of them.
    let mut set = font_set()?;
    for sizes in math_sizes().chunks(3) {
        let list = every_step(&mut set, sizes)?;
        let prepared = set.prepare(&list, &mut rasterizer).map_err(failed)?;
        assert_eq!(prepared.evicted, 0);
    }
    let (entries, bytes) = (set.glyphs().entries(), set.glyphs().bytes());
    assert_eq!((entries, bytes), (2_320, 546_511));
    assert!(entries <= MAX_GLYPH_ENTRIES && bytes <= MAX_GLYPH_BYTES);
    Ok(())
}

/// The key of the glyph `index` of the frames at the limits: each glyph of
/// the math font from number 1 on at each step.
fn key(index: usize) -> Checked<GlyphKey> {
    let step = Step::ALL[index % 4];
    let glyph = u32::try_from(index / 4 + 1).map_err(failed)?;
    Ok(GlyphKey {
        font: MATH,
        size: px(8)?,
        glyph: GlyphId::new(glyph),
        step,
    })
}

/// The glyphs `indices` in a grid of 64 cells of 16 pixels in each line.
fn grid(indices: std::ops::Range<usize>) -> Checked<DisplayList> {
    let mut glyphs = Vec::new();
    for (place, index) in indices.enumerate() {
        let (column, line) = (place % 64, place / 64);
        let pixels = |cells: usize| px(i32::try_from(cells * 16).map_err(failed)?);
        let key = key(index)?;
        let x = pixels(column)?.checked_add(key.step.offset());
        glyphs.push(Glyph {
            id: key.glyph,
            origin: Point::new(x.ok_or("too wide")?, pixels(line + 1)?),
        });
    }
    let mut builder = ListBuilder::new();
    let run = Command::Glyphs {
        font: MATH,
        size: px(8)?,
        color: BLACK,
        glyphs,
    };
    builder.push(run).map_err(failed)?;
    builder.finish().map_err(failed)
}

/// The masks of the glyphs `indices` that the cache of `set` holds.
fn masks(set: &FontSet, indices: std::ops::Range<usize>) -> Checked<Vec<CoverageMask>> {
    indices
        .map(|index| {
            let mask = set.glyphs().coverage(key(index)?);
            mask.cloned().ok_or_else(|| format!("no mask of {index}"))
        })
        .collect()
}

/// The pixels of `list` in 1,024 by 1,040 pixels, drawn from the cache of
/// `set`.
fn pixels(set: &FontSet, list: &DisplayList) -> Checked<Vec<u8>> {
    let format = PixelFormat::Rgba8Premul;
    let desc = BufferDesc::new(1_024, 1_040, 1_024 * 4, format).map_err(failed)?;
    let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
    let whole = target.whole();
    let mut rasterizer = VelloRasterizer::new();
    rasterizer
        .render(list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
        .map_err(failed)?;
    Ok(target.into_parts().1)
}

#[test]
fn a_frame_of_all_entries_is_drawn_and_one_glyph_more_is_refused() -> Checked {
    let mut set = font_set()?;
    let mut rasterizer = VelloRasterizer::new();
    let full = grid(0..MAX_GLYPH_ENTRIES)?;
    type Done = Result<(usize, usize, usize), GlyphError>;
    let mut prepare = |set: &mut FontSet, list: &DisplayList| -> Done {
        let prepared = set.prepare(list, &mut rasterizer)?;
        Ok((prepared.keys, prepared.filled, prepared.evicted))
    };
    let all = (MAX_GLYPH_ENTRIES, MAX_GLYPH_ENTRIES, 0);
    assert_eq!(prepare(&mut set, &full), Ok(all));
    let bytes = set.glyphs().bytes();
    let first = masks(&set, 0..MAX_GLYPH_ENTRIES)?;
    let drawn = pixels(&set, &full)?;
    assert!(drawn.contains(&255));

    let refused = GlyphError::FrameTooLarge {
        entries: MAX_GLYPH_ENTRIES + 1,
        bytes: 0,
    };
    let more = grid(0..MAX_GLYPH_ENTRIES + 1)?;
    assert_eq!(prepare(&mut set, &more), Err(refused));
    let held = |set: &FontSet| (set.glyphs().entries(), set.glyphs().bytes());
    assert_eq!(held(&set), (MAX_GLYPH_ENTRIES, bytes));
    assert_eq!(masks(&set, 0..MAX_GLYPH_ENTRIES)?, first);

    // Other glyphs take the places of some, which are then filled again.
    let others = grid(MAX_GLYPH_ENTRIES..MAX_GLYPH_ENTRIES + 400)?;
    assert_eq!(prepare(&mut set, &others), Ok((400, 400, 400)));
    assert!(masks(&set, 0..MAX_GLYPH_ENTRIES).is_err());
    assert_eq!(prepare(&mut set, &full), Ok((MAX_GLYPH_ENTRIES, 400, 400)));
    assert_eq!(held(&set), (MAX_GLYPH_ENTRIES, bytes));
    assert_eq!(masks(&set, 0..MAX_GLYPH_ENTRIES)?, first);
    assert_eq!(pixels(&set, &full)?, drawn);

    set.clear_glyphs();
    assert_eq!(held(&set), (0, 0));
    assert_eq!(prepare(&mut set, &full), Ok(all));
    assert_eq!(masks(&set, 0..MAX_GLYPH_ENTRIES)?, first);
    assert_eq!(pixels(&set, &full)?, drawn);
    Ok(())
}
