//! Pixel goldens of the pinned strings: the canvas of each string, its
//! drawing through the glyph cache of the font set, the encoding of the
//! drawn buffer, the comparison of a drawing with its golden and the writer
//! of the goldens.
//!
//! The golden `<name>` of a string of [`STRINGS`] is the file
//! `tests/golden/<name>.px`, encoded as the goldens of `kosmo-render` are:
//! the description of the buffer in 16 bytes, its width, height, stride and
//! format code as little-endian `u32`s, followed by the bytes of the buffer.
//! `cargo xtask golden` runs the writers and lists the digests of the files
//! in `tests/golden/MANIFEST`; the other tests only read the goldens.
//!
//! The canvas of a string holds one paragraph for each of its sizes and, at
//! each size, each of its offsets, in that order, laid out without a width:
//! each paragraph lies below the one before, with its origin moved right by
//! its offset. The layout box is the union of the boxes of the paragraphs,
//! each from its origin to its width and height, rounded outwards to whole
//! pixels, and the canvas adds a margin of [`MARGIN`] pixels on each side.
//! It is a tightly packed `Rgba8Premul` buffer of transparent black, into
//! which vello_cpu draws the string in opaque black, from the coverage masks
//! that the glyph cache of the font set fills.
//!
//! The golden [`MATH_GOLDEN`] holds the characters of formulas instead, on
//! the same kind of canvas: those of the file `math-characters.tsv` in the
//! order of its lines, 18 on each line of a grid, at 16 pixels per em, and
//! below them the six characters that stretch, each about 100 pixels high
//! and filled as one path.

use std::fs;

use kosmo_render::{
    Command, DisplayList, Glyph, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_text::{FontSet, MATH};
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point};

use super::{
    BLACK, Checked, STRETCHED, STRINGS, Shaped, failed, font_set, lay_out, math_characters, px,
    stretched,
};

/// The name of the golden of the characters of formulas.
pub const MATH_GOLDEN: &str = "math-characters";

/// The directory of the goldens.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory, in the workspace's default build directory `target/`,
/// into which `cargo xtask golden --verify` draws the goldens again.
pub const REDRAWN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/golden/kosmo-text");

/// The margin of a canvas around the layout box, in pixels.
pub const MARGIN: i32 = 2;

/// The bytes of the encoded description.
pub const HEADER: usize = 16;

/// The format code of `Rgba8Premul` in the encoding.
const RGBA8_PREMUL: u32 = 1;

/// The names of the goldens, in the order in which they are drawn.
pub fn names() -> impl Iterator<Item = &'static str> {
    STRINGS
        .iter()
        .map(|shaped| shaped.name)
        .chain([MATH_GOLDEN])
}

/// The display list of the golden `name` on its canvas with a margin of
/// `margin` pixels, and the description of the canvas.
fn scene(set: &mut FontSet, name: &str, margin: i32) -> Checked<(DisplayList, BufferDesc)> {
    if name == MATH_GOLDEN {
        return characters_of_formulas(set, margin);
    }
    let shaped = STRINGS
        .iter()
        .find(|shaped| shaped.name == name)
        .ok_or_else(|| format!("no string is named {name}"))?;
    string(set, shaped, margin)
}

/// The width and the height in pixels of the layout box of
/// [`MATH_GOLDEN`]: 9 lines of 18 cells, 20 pixels wide and high, and below
/// them 110 pixels for the six stretched characters.
pub const MATH_BOX: (i32, i32) = (18 * 20, 9 * 20 + 110);

/// The scene of [`MATH_GOLDEN`].
fn characters_of_formulas(set: &mut FontSet, margin: i32) -> Checked<(DisplayList, BufferDesc)> {
    let size = px(16)?;
    let math = &mut set.math();
    let mut glyphs = Vec::new();
    let (mut column, mut line) = (0, 0);
    for character in math_characters()? {
        // The baseline is 16 pixels below the top of the cell.
        let (x, y) = (column * 20 + 2, line * 20 + 16);
        let glyph = math.glyph(character, 0);
        assert_eq!((glyph.font, glyph.missing), (MATH, false), "{character}");
        glyphs.push(Glyph {
            id: glyph.id,
            origin: Point::new(px(margin + x)?, px(margin + y)?),
        });
        column += 1;
        if column == 18 {
            (column, line) = (0, line + 1);
        }
    }
    let (width, height) = MATH_BOX;
    let mut builder = ListBuilder::new();
    let run = Command::Glyphs {
        font: MATH,
        size,
        color: BLACK,
        glyphs,
    };
    builder.push(run).map_err(failed)?;
    // 6,250 of 1,000 units per em are 100 pixels.
    let mut x = margin + 2;
    for character in STRETCHED.chars() {
        let corner = Point::new(px(x)?, px(margin + height - 1)?);
        let pieces = stretched(math, character, 6_250, size, corner)?;
        let path = math.assembly_path(&pieces, size);
        builder
            .push(Command::FillPath { path, color: BLACK })
            .map_err(failed)?;
        x += 60;
    }
    let list = builder.finish().map_err(failed)?;
    Ok((list, canvas(width + 2 * margin, height + 2 * margin)?))
}

/// A canvas of `width` by `height` pixels.
fn canvas(width: i32, height: i32) -> Checked<BufferDesc> {
    let (width, height) = (pixels(width)?, pixels(height)?);
    BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)
}

/// The display list of `shaped` on its canvas with a margin of `margin`
/// pixels, and the description of the canvas.
fn string(set: &mut FontSet, shaped: &Shaped, margin: i32) -> Checked<(DisplayList, BufferDesc)> {
    let inset = Fx::from_pixels(margin).ok_or("no margin")?;
    let mut placed = Vec::new();
    let (mut top, mut right) = (Fx::ZERO, Fx::ZERO);
    for &size in shaped.sizes {
        let paragraph = lay_out(set, shaped.text, shaped.font, size, None)?;
        for &offset in shaped.offsets {
            let offset = Fx::from_units(offset);
            let end = offset.checked_add(paragraph.width()).ok_or("too wide")?;
            right = right.max(end);
            placed.push((paragraph.clone(), offset, top));
            top = top.checked_add(paragraph.height()).ok_or("too high")?;
        }
    }
    let mut builder = ListBuilder::new();
    for (paragraph, x, y) in &placed {
        let origin = Point::new(*x, *y)
            .translated(inset, inset)
            .ok_or("no origin")?;
        let run = paragraph.run(origin, BLACK).map_err(failed)?;
        builder.push(run).map_err(failed)?;
    }
    let list = builder.finish().map_err(failed)?;
    let (width, height) = (outwards(right), outwards(top));
    Ok((list, canvas(width + 2 * margin, height + 2 * margin)?))
}

/// `length`, which starts at 0, rounded outwards to whole pixels.
fn outwards(length: Fx) -> i32 {
    (length.units() + 63).div_euclid(64)
}

fn pixels(length: i32) -> Checked<u32> {
    u32::try_from(length).map_err(failed)
}

/// The encoding of the drawing of the golden `name` on its canvas with a
/// margin of `margin` pixels: the glyph masks of its list prepared in `set`
/// through `rasterizer`, which then draws the list from them.
pub fn draw(
    set: &mut FontSet,
    rasterizer: &mut dyn Rasterizer,
    name: &str,
    margin: i32,
) -> Checked<Vec<u8>> {
    let (list, desc) = scene(set, name, margin)?;
    set.prepare(&list, rasterizer).map_err(failed)?;
    let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
    let whole = target.whole();
    rasterizer
        .render(&list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
        .map_err(failed)?;
    Ok(encode(target.desc(), target.bytes()))
}

/// The encoding of an `Rgba8Premul` buffer of `desc` that holds `pixels`.
pub fn encode(desc: BufferDesc, pixels: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + pixels.len());
    for field in [desc.width(), desc.height(), desc.stride(), RGBA8_PREMUL] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(pixels);
    bytes
}

/// The width, height, stride and format code of an encoding.
pub fn description(bytes: &[u8]) -> Option<[u32; 4]> {
    let (words, _) = bytes.get(..HEADER)?.as_chunks::<4>();
    let field = |at: usize| words.get(at).map(|word| u32::from_le_bytes(*word));
    Some([field(0)?, field(1)?, field(2)?, field(3)?])
}

/// Compares the encoding `drawn` with `golden`, the golden `name`, byte
/// for byte. A difference fails with both descriptions when they differ,
/// and otherwise with the first pixel that differs, its position and its
/// bytes in both.
pub fn compare(name: &str, golden: &[u8], drawn: &[u8]) -> Checked {
    if golden == drawn {
        return Ok(());
    }
    let (shown, expected) = (description(drawn), description(golden));
    let Some([_, _, stride, _]) = shown.filter(|_| shown == expected) else {
        return Err(format!(
            "{name}: drawn {shown:?}, but the golden is {expected:?}, as width, height, stride and format code"
        ));
    };
    let (golden, drawn) = (&golden[HEADER..], &drawn[HEADER..]);
    let Some(at) = golden.iter().zip(drawn).position(|(a, b)| a != b) else {
        let (drawn, golden) = (drawn.len(), golden.len());
        return Err(format!(
            "{name}: {drawn} bytes drawn, but the golden has {golden}"
        ));
    };
    let stride = (stride as usize).max(1);
    let (x, y) = ((at % stride) / 4, at / stride);
    let start = y * stride + x * 4;
    let pixel = |bytes: &[u8]| match bytes.get(start..start + 4) {
        Some(pixel) => format!("{pixel:02x?}"),
        None => "cut off".to_string(),
    };
    let (new, old) = (pixel(drawn), pixel(golden));
    Err(format!(
        "{name}: pixel ({x}, {y}) is {new} drawn and {old} in the golden"
    ))
}

/// The encodings of the goldens, by name, drawn in their order through one
/// font set and one vello_cpu rasterizer, so that each finds the glyph
/// cache as those before it left it.
pub fn drawings() -> Checked<Vec<(&'static str, Vec<u8>)>> {
    let mut set = font_set()?;
    let mut rasterizer = VelloRasterizer::new();
    let mut drawings = Vec::new();
    for name in names() {
        drawings.push((name, draw(&mut set, &mut rasterizer, name, MARGIN)?));
    }
    Ok(drawings)
}

/// The drawing of the golden `name` matches its file byte for byte. The
/// goldens step of `cargo xtask check` finds the goldens that the tests refer
/// to by the calls of this function with a string literal.
pub fn matches_golden(name: &str) -> Checked {
    matches_file_in(GOLDENS, name)
}

/// The golden `name`, drawn alone through a new font set and a new
/// vello_cpu rasterizer, matches the file `<dir>/<name>.px` byte for byte.
pub fn matches_file_in(dir: &str, name: &str) -> Checked {
    let mut rasterizer = VelloRasterizer::new();
    let drawn = draw(&mut font_set()?, &mut rasterizer, name, MARGIN)?;
    let path = format!("{dir}/{name}.px");
    let golden = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, &golden, &drawn)
}

/// Writes each golden into `dir`.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for (name, bytes) in drawings()? {
        fs::write(format!("{dir}/{name}.px"), bytes).map_err(failed)?;
    }
    Ok(())
}
