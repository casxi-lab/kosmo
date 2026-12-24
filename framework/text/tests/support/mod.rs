//! Support of the integration tests: the font set of the bundled fonts,
//! the strings whose glyphs the tests pin, the cases of line breaking and
//! the pixel goldens of the strings and of the characters of formulas.
//! Each test file declares it `pub`, so the parts that it does not use are
//! not reported as unused.

pub mod golden;

use kosmo_render::{Color, DisplayList, FontId, ListBuilder};
use kosmo_text::{
    FontGlyph, FontSet, GlyphPart, GlyphPiece, MATH, MONO, MathFont, Paragraph, SANS, TextStyle,
};
use kosmo_types::{Fx, Point};

/// The result of a helper; the error says what went wrong.
pub type Checked<T = ()> = Result<T, String>;

/// `error` as the error of a helper.
pub fn failed(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

/// The bytes of Fira Sans from the asset directory.
pub const SANS_BYTES: &[u8] = include_bytes!("../../assets/fonts/firasans/FiraSans-Regular.ttf");

/// The bytes of Fira Mono from the asset directory.
pub const MONO_BYTES: &[u8] = include_bytes!("../../assets/fonts/firamono/FiraMono-Regular.ttf");

/// The bytes of Fira Math from the asset directory.
pub const MATH_BYTES: &[u8] = include_bytes!("../../assets/fonts/firamath/FiraMath-Regular.otf");

/// The font set of the bundled fonts.
pub fn font_set() -> Checked<FontSet> {
    FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).map_err(failed)
}

/// Opaque black, the color in which the tests draw text.
pub const BLACK: Color = Color::opaque(0, 0, 0);

/// A string whose glyphs a test pins: it is laid out in `font` at each of
/// `sizes`, in pixels per em, without a width, and drawn with its origin
/// moved right by each of `offsets`, in 1/64 pixel.
pub struct Shaped {
    /// The name of the case.
    pub name: &'static str,
    /// The string.
    pub text: &'static str,
    /// The font.
    pub font: FontId,
    /// The sizes in pixels per em.
    pub sizes: &'static [i32],
    /// The offsets of the origin to the right, in 1/64 pixel.
    pub offsets: &'static [i32],
}

/// The strings: ASCII letters and punctuation, digits and ASCII operators,
/// kerning and ligatures, the operators of the calculator, mathematical
/// values and symbols, Greek letters, combining characters in both
/// interface fonts, monospaced input and operators, the four quarter-pixel
/// steps and three sizes.
pub const STRINGS: [Shaped; 13] = [
    shaped(
        "text-ascii",
        "The quick brown fox jumps over the lazy dog.",
        SANS,
    ),
    shaped("text-digits", "0123456789 + - * / ^ ( ) = . , : ! ?", SANS),
    shaped("text-kerning-ligatures", "AVA Ta To Ty Wa fi ffi fl", SANS),
    shaped(
        "text-operators",
        "\u{2212}3 \u{d7} 4 \u{f7} 2 \u{b1} 0.5 = \u{2212}5.5 \u{2260} 7",
        SANS,
    ),
    shaped(
        "text-math-values",
        "\u{221a}2 \u{2248} 1.414, \u{3c0} \u{2248} 3.142, \u{221e}, 10\u{b3}, x\u{b2}, 45\u{b0}",
        SANS,
    ),
    shaped(
        "text-math-symbols",
        "a \u{2264} b \u{2265} c, \u{2211} \u{222b} \u{2202} \u{2206} \u{22c5} \u{2192} \u{2190} \u{2191} \u{2193} \u{2215}",
        SANS,
    ),
    shaped(
        "text-greek",
        "\u{3b1}\u{3b2}\u{3b3}\u{3b4}\u{3b5}\u{3b6}\u{3b7}\u{3b8}\u{3b9}\u{3ba}\u{3bb}\u{3bc}\
         \u{3bd}\u{3be}\u{3bf}\u{3c0}\u{3c1}\u{3c3}\u{3c4}\u{3c5}\u{3c6}\u{3c7}\u{3c8}\u{3c9} \
         \u{391}\u{392}\u{393}\u{394}\u{3a3}\u{3a6}\u{3a8}\u{3a9}",
        SANS,
    ),
    shaped(
        "text-combining",
        "e\u{301} \u{e9} n\u{303} a\u{308} x\u{304} y\u{307}",
        SANS,
    ),
    shaped("mono-input", "f(x) = 3*x^2 - 1/2", MONO),
    shaped(
        "mono-operators",
        "\u{2212}12.5 \u{d7} 4 = \u{2212}50 \u{2264} \u{3c0}\u{221a}2",
        MONO,
    ),
    shaped("mono-combining", "e\u{301} \u{e9} x\u{304} a\u{308}", MONO),
    Shaped {
        offsets: &[0, 16, 32, 48],
        ..shaped("text-steps", "Aa1", SANS)
    },
    Shaped {
        sizes: &[12, 24, 32],
        ..shaped("text-sizes", "Aa1", SANS)
    },
];

/// A string at 16 pixels per em with its origin not moved.
const fn shaped(name: &'static str, text: &'static str, font: FontId) -> Shaped {
    Shaped {
        name,
        text,
        font,
        sizes: &[16],
        offsets: &[0],
    }
}

/// A case of line breaking: a string laid out in `font` at 16 pixels per
/// em, at `width` pixels or without a width.
pub struct Break {
    /// The name of the case.
    pub name: &'static str,
    /// The string.
    pub text: &'static str,
    /// The font.
    pub font: FontId,
    /// The width in pixels, or `None` for none.
    pub width: Option<i32>,
}

/// The cases: a break at a space, a line feed, a word longer than the
/// width, a minus sign kept with its number, a no-break space, a combining
/// mark at the end of a line, spaces that hang at the end of a line, no
/// width, and the monospaced font with a fraction.
pub const BREAKS: [Break; 9] = [
    broken(
        "break-at-space",
        "The result is 1/3 and the error is 0",
        SANS,
        Some(160),
    ),
    broken("line-feed", "1 + 2\n= 3", SANS, None),
    broken(
        "long-word",
        "Supercalifragilistic expression",
        SANS,
        Some(100),
    ),
    broken("minus-sign", "x = \u{2212}3.14159 + 2", SANS, Some(66)),
    broken("no-break-space", "Mass 10\u{a0}kg total", SANS, Some(60)),
    broken("combining-mark", "cafe\u{301} au lait", SANS, Some(40)),
    broken("hanging-spaces", "1 + 2 = 3   4", SANS, Some(60)),
    broken(
        "no-width",
        "The result is 1/3 and the error is 0",
        SANS,
        None,
    ),
    broken("mono-fraction", "f(x) = 3*x^2 - 1/2", MONO, Some(100)),
];

const fn broken(name: &'static str, text: &'static str, font: FontId, width: Option<i32>) -> Break {
    Break {
        name,
        text,
        font,
        width,
    }
}

/// The 40 characters of formulas whose glyphs the tests draw: digits,
/// operators and delimiters, the first ten letters in math italic, and
/// signs of operators, relations, the root and the ellipsis.
pub const MATH_CHARACTERS: &str = "0123456789+=<>(){|,.\
    \u{1d44e}\u{1d44f}\u{1d450}\u{1d451}\u{1d452}\u{1d453}\u{1d454}\u{210e}\u{1d456}\u{1d457}\
    \u{2212}\u{d7}\u{22c5}\u{b1}\u{2248}\u{2260}\u{2264}\u{2265}\u{221a}\u{22ef}";

/// The 162 characters that formulas are made of, in the order of
/// `data/math-characters.tsv`.
pub fn math_characters() -> Checked<Vec<char>> {
    include_str!("../data/math-characters.tsv")
        .lines()
        .skip(1)
        .map(|line| character(line.split('\t').next().unwrap_or_default()))
        .collect()
}

/// The character that `code`, such as `U+0041`, names.
pub fn character(code: &str) -> Checked<char> {
    code.strip_prefix("U+")
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .and_then(char::from_u32)
        .ok_or_else(|| format!("{code:?} names no character"))
}

/// The glyphs of [`MATH_CHARACTERS`].
pub fn math_glyphs(set: &mut FontSet) -> Vec<FontGlyph> {
    let math = set.math();
    MATH_CHARACTERS.chars().map(|c| math.glyph(c, 0)).collect()
}

/// The 30 sizes of formulas: the ten sizes of the body text over all text
/// sizes and scales, each with those of its scripts, 72% and 58% of it but
/// at least 8 pixels.
pub fn math_sizes() -> Vec<Fx> {
    [12, 15, 16, 18, 20, 24, 30, 32, 36, 48]
        .into_iter()
        .flat_map(|pixels| {
            let script = |percent: i32| ((2 * percent * pixels * 64 + 100) / 200).max(512);
            [pixels * 64, script(72), script(58)].map(Fx::from_units)
        })
        .collect()
}

/// The length `d`, in design units of `units` per em, at the size `size`.
pub fn scaled(d: i32, size: Fx, units: u16) -> Fx {
    let (d, size, units) = (i64::from(d), i64::from(size.units()), i64::from(units));
    Fx::from_units((2 * d * size + units).div_euclid(2 * units) as i32)
}

/// The six characters that stretch: delimiters and the root.
pub const STRETCHED: &str = "(){}|\u{221a}";

/// The pieces of `character` stretched to `height` design units or a little
/// more, at the size `size`, with the origins on the left and the bottom of
/// the ink at `corner`.
///
/// Every part that may be repeated is used as often as is needed to reach
/// the height with the least overlaps; then all of them overlap by one
/// length, as far as their straight ends allow. Two parts are cut in the
/// middle of their overlap.
pub fn stretched(
    math: &mut MathFont<'_>,
    character: char,
    height: i32,
    size: Fx,
    corner: Point,
) -> Checked<Vec<GlyphPiece>> {
    let units = math.units_per_em(MATH);
    let parts = math.assembly(math.glyph(character, 0)).to_vec();
    let least = math.min_connector_overlap();
    let most = |pair: &[GlyphPart]| {
        let [below, above] = pair else { return 0 };
        let straight = below.end.min(above.start);
        straight.min(below.advance).min(above.advance)
    };
    let length = |parts: &[GlyphPart], overlap: i32| {
        let sum: i32 = parts.iter().map(|part| part.advance).sum();
        sum - parts.windows(2).map(|p| most(p).min(overlap)).sum::<i32>()
    };
    let repeated = |times: usize| -> Vec<GlyphPart> {
        let times = |part: &GlyphPart| if part.extender { times } else { 1 };
        let parts = parts.iter();
        parts
            .flat_map(|p| std::iter::repeat_n(*p, times(p)))
            .collect()
    };
    let parts = (0..100)
        .map(repeated)
        .find(|parts| length(parts, least) >= height)
        .ok_or_else(|| format!("{character} has no parts of this height"))?;
    let joints = i32::try_from(parts.len()).map_err(failed)? - 1;
    let overlap = least.max((length(&parts, 0) - height) / joints.max(1));

    let up = |corner: Fx, height: Fx| corner.checked_sub(height).ok_or("too high");
    let mut pieces = Vec::new();
    let (mut y, mut bottom) = (0, corner.y);
    for (index, part) in parts.iter().enumerate() {
        let ink = math.ink(part.glyph, size);
        let (start, extent) = (ink.origin().y, ink.size().height());
        let below = start.checked_add(extent).ok_or("too low")?;
        let baseline = up(up(corner.y, scaled(y, size, units))?, below)?;
        y += part.advance;
        let top = match parts.get(index..index + 2) {
            Some(pair) => {
                y -= most(pair).min(overlap);
                let middle = y + most(pair).min(overlap) / 2;
                up(corner.y, scaled(middle, size, units))?
            }
            None => baseline.checked_add(start).ok_or("too high")?,
        };
        pieces.push(GlyphPiece {
            glyph: part.glyph,
            origin: Point::new(corner.x, baseline),
            top,
            bottom,
        });
        bottom = top;
    }
    Ok(pieces)
}

/// `pixels` whole pixels as an [`Fx`].
pub fn px(pixels: i32) -> Checked<Fx> {
    Fx::from_pixels(pixels).ok_or_else(|| format!("{pixels} pixels do not fit"))
}

/// `text` laid out in `font` at `size` pixels per em, at `width` pixels or
/// without a width.
pub fn lay_out(
    set: &mut FontSet,
    text: &str,
    font: FontId,
    size: i32,
    width: Option<i32>,
) -> Checked<Paragraph> {
    let style = TextStyle::new(font, px(size)?).map_err(failed)?;
    let width = width.map(px).transpose()?;
    set.layout(text, style, width).map_err(failed)
}

/// The display list of `paragraph` in black, with its origin at (`x`, `y`)
/// in 1/64 pixel: one glyph run.
pub fn list(paragraph: &Paragraph, x: i32, y: i32) -> Checked<DisplayList> {
    let origin = Point::new(Fx::from_units(x), Fx::from_units(y));
    let mut builder = ListBuilder::new();
    builder
        .push(paragraph.run(origin, BLACK).map_err(failed)?)
        .map_err(failed)?;
    builder.finish().map_err(failed)
}

/// The text of the display list of each size and offset of `shaped`, in
/// the order of its sizes and then of its offsets.
pub fn runs(set: &mut FontSet, shaped: &Shaped) -> Checked<Vec<String>> {
    let mut runs = Vec::new();
    for &size in shaped.sizes {
        let paragraph = lay_out(set, shaped.text, shaped.font, size, None)?;
        for &offset in shaped.offsets {
            runs.push(list(&paragraph, offset, 0)?.text());
        }
    }
    Ok(runs)
}

/// The text of each line of `case`, laid out at 16 pixels per em.
pub fn lines(set: &mut FontSet, case: &Break) -> Checked<Vec<String>> {
    let paragraph = lay_out(set, case.text, case.font, 16, case.width)?;
    paragraph
        .lines()
        .iter()
        .map(|line| {
            case.text
                .get(line.text())
                .map(String::from)
                .ok_or_else(|| format!("{}: a line is not text of the string", case.name))
        })
        .collect()
}
