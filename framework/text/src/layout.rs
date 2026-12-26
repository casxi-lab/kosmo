//! Shaping and line breaking: a paragraph of an interface font, laid out
//! by parley and rounded once into the 26.6 fixed point of `kosmo-types`.

use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use kosmo_render::{Color, Command, FontId, Glyph, GlyphId};
use kosmo_types::{Fx, Point, round};
use parley::{
    Affinity, BaseDirection, Cursor, FontFamily, Layout, PositionedLayoutItem, StyleProperty,
};

use crate::fonts::{FontSet, MONO, SANS};

/// The smallest size of a font: 1 pixel per em, 64 units.
pub const MIN_SIZE: Fx = Fx::from_units(64);

/// The largest size of a font: 256 pixels per em, 16,384 units, which
/// bounds the coverage mask of one glyph.
pub const MAX_SIZE: Fx = Fx::from_units(16_384);

/// The largest width of a paragraph: 2^18 pixels, 2^24 units, within which
/// a width converts to `f32` exactly.
pub const MAX_WIDTH: Fx = Fx::from_units(1 << 24);

/// How often a font set shaped text and broke it into lines, by which tests
/// see what a frame lays out again. It exists only with the feature
/// `call-probes`, which only the command line turns on.
#[cfg(feature = "call-probes")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutCounts {
    /// How often the font set shaped the text of a paragraph.
    pub shaped: u64,
    /// How often it broke one into lines.
    pub broken: u64,
}

/// The style of a paragraph: an interface font, [`SANS`] or [`MONO`], at a
/// size from [`MIN_SIZE`] to [`MAX_SIZE`].
///
/// ```
/// use kosmo_text::{MAX_SIZE, SANS, TextError, TextStyle};
/// use kosmo_types::Fx;
///
/// let style = TextStyle::new(SANS, Fx::from_units(1024)).unwrap();
/// assert_eq!((style.font(), style.size().units()), (SANS, 1024));
/// let large = Fx::from_units(MAX_SIZE.units() + 1);
/// assert_eq!(TextStyle::new(SANS, large), Err(TextError::SizeOutOfRange(large)));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextStyle {
    font: FontId,
    size: Fx,
}

impl TextStyle {
    /// The style of `font` at `size`, its pixels per em, or an error for a
    /// font other than [`SANS`] and [`MONO`] or a size outside
    /// [`MIN_SIZE`] to [`MAX_SIZE`].
    pub fn new(font: FontId, size: Fx) -> Result<TextStyle, TextError> {
        if font != SANS && font != MONO {
            return Err(TextError::UnknownFont(font));
        }
        if size < MIN_SIZE || size > MAX_SIZE {
            return Err(TextError::SizeOutOfRange(size));
        }
        Ok(TextStyle { font, size })
    }

    /// The font.
    pub fn font(self) -> FontId {
        self.font
    }

    /// The size: the pixels per em.
    pub fn size(self) -> Fx {
        self.size
    }
}

/// Why text cannot be laid out or drawn.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextError {
    /// The font is neither [`SANS`] nor [`MONO`].
    UnknownFont(FontId),
    /// The size lies outside [`MIN_SIZE`] to [`MAX_SIZE`].
    SizeOutOfRange(Fx),
    /// The width is negative or larger than [`MAX_WIDTH`].
    WidthOutOfRange(Fx),
    /// A position or length of the layout, or a glyph origin moved to where
    /// it is drawn, does not fit in an [`Fx`].
    OutOfRange,
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextError::UnknownFont(font) => {
                write!(f, "font {} is not an interface font", font.get())
            }
            TextError::SizeOutOfRange(size) => write!(
                f,
                "size {} is outside {} to {} units",
                size.units(),
                MIN_SIZE.units(),
                MAX_SIZE.units()
            ),
            TextError::WidthOutOfRange(width) => write!(
                f,
                "width {} is outside 0 to {} units",
                width.units(),
                MAX_WIDTH.units()
            ),
            TextError::OutOfRange => f.write_str("a position does not fit in the fixed point"),
        }
    }
}

impl core::error::Error for TextError {}

/// A laid-out paragraph: its lines, each with its glyphs, in the
/// coordinates of the paragraph, whose top-left corner is (0, 0), with `x`
/// growing to the right and `y` growing down.
///
/// Every position and length is an [`Fx`]: parley's `f32` value multiplied
/// by 64, which is exact, and rounded once by [`kosmo_types::round`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Paragraph {
    style: TextStyle,
    width: Fx,
    height: Fx,
    lines: Vec<Line>,
}

/// What a paragraph, a line and a glyph count in [`Paragraph::bytes`].
const PARAGRAPH_BYTES: usize = 64;
const LINE_BYTES: usize = 64;
const GLYPH_BYTES: usize = 16;
const _: () = assert!(size_of::<Paragraph>() <= PARAGRAPH_BYTES);
const _: () = assert!(size_of::<Line>() <= LINE_BYTES);
const _: () = assert!(size_of::<Glyph>() <= GLYPH_BYTES);

impl Paragraph {
    /// Builds a paragraph from precomputed layout fields.
    ///
    /// Custom [`crate::TextShaper`] implementations use this constructor to
    /// return laid-out lines and dimensions without going through [`FontSet`].
    pub fn new(style: TextStyle, width: Fx, height: Fx, lines: Vec<Line>) -> Paragraph {
        Paragraph {
            style,
            width,
            height,
            lines,
        }
    }

    /// The style that laid the paragraph out.
    pub fn style(&self) -> TextStyle {
        self.style
    }

    /// The width: the advance of the longest line, without the spaces that
    /// hang at the ends of lines.
    pub fn width(&self) -> Fx {
        self.width
    }

    /// The height: the line heights of the font added together.
    pub fn height(&self) -> Fx {
        self.height
    }

    /// The lines, from the top.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// The bytes that the paragraph counts where layouts are kept: a fixed size
    /// for itself, each line and each glyph, no smaller than what they take up.
    pub fn bytes(&self) -> usize {
        let lines = self.lines.iter();
        let lines = lines.map(|line| LINE_BYTES + GLYPH_BYTES * line.glyphs.len());
        PARAGRAPH_BYTES + lines.sum::<usize>()
    }

    /// The glyphs of every line, as one [`Command::Glyphs`] run of the
    /// paragraph's font and size in `color`, with each origin moved by
    /// `origin`, or [`TextError::OutOfRange`] when a moved origin does not
    /// fit.
    pub fn run(&self, origin: Point, color: Color) -> Result<Command, TextError> {
        let glyphs = self
            .lines
            .iter()
            .flat_map(|line| &line.glyphs)
            .map(|glyph| {
                let moved = glyph.origin.translated(origin.x, origin.y);
                moved
                    .map(|origin| Glyph {
                        id: glyph.id,
                        origin,
                    })
                    .ok_or(TextError::OutOfRange)
            })
            .collect::<Result<Vec<Glyph>, TextError>>()?;
        Ok(Command::Glyphs {
            font: self.style.font,
            size: self.style.size,
            color,
            glyphs,
        })
    }
}

/// A line of a [`Paragraph`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    text: Range<usize>,
    baseline: Fx,
    glyphs: Vec<Glyph>,
}

impl Line {
    /// Builds a line from its byte range, baseline offset, and positioned glyphs.
    pub fn new(text: Range<usize>, baseline: Fx, glyphs: Vec<Glyph>) -> Line {
        Line {
            text,
            baseline,
            glyphs,
        }
    }

    /// The bytes of the paragraph's text that the line holds, the spaces
    /// and the line break at its end included.
    pub fn text(&self) -> Range<usize> {
        self.text.clone()
    }

    /// The baseline, from the top of the paragraph.
    pub fn baseline(&self) -> Fx {
        self.baseline
    }

    /// The glyphs, in visual order, each with its origin on the baseline.
    pub fn glyphs(&self) -> &[Glyph] {
        &self.glyphs
    }
}

impl FontSet {
    fn build_parley_layout(
        &mut self,
        text: &str,
        style: TextStyle,
        max_advance: Option<f32>,
    ) -> Result<Layout<()>, TextError> {
        let family = self
            .names
            .get(style.font.get() as usize)
            .ok_or(TextError::UnknownFont(style.font))?;
        let mut builder = self
            .layout_context
            .ranged_builder(&mut self.context, text, 1.0, false);
        builder.set_base_direction(BaseDirection::Ltr);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named(family)));
        builder.push_default(StyleProperty::FontSize(exact(style.size)));
        let mut layout: Layout<()> = builder.build(text);
        #[cfg(feature = "call-probes")]
        {
            self.layout_counts.shaped += 1;
        }
        layout.break_all_lines(max_advance);
        #[cfg(feature = "call-probes")]
        {
            self.layout_counts.broken += 1;
        }
        Ok(layout)
    }

    /// How often this font set shaped text and broke it into lines, for
    /// [`FontSet::layout`] and [`FontSet::caret_x`] together. A call that
    /// returns an error before it shapes counts nothing, and neither do the
    /// glyphs of the math font, which are not shaped.
    #[cfg(feature = "call-probes")]
    pub fn layout_counts(&self) -> LayoutCounts {
        self.layout_counts
    }

    /// Lays out `text` in `style`, from left to right, breaking lines at
    /// `width`, or only at line breaks of the text without a width.
    ///
    /// parley shapes the text with harfrust and breaks lines by the Unicode
    /// line breaking algorithm, with the data of icu_segmenter compiled into
    /// the program. The font is the style's font alone: there is no fallback,
    /// so a character that it lacks becomes its glyph `.notdef`. The base
    /// direction of the paragraph is left to right whatever its first
    /// character. Neither interface font has right-to-left letters, which
    /// become `.notdef`; Fira Sans maps only the right-to-left mark U+200F,
    /// which shaping draws as a glyph without advance. parley still orders a
    /// run of right-to-left characters by the Unicode bidirectional algorithm.
    /// The size and the width reach parley as exact `f32` values, its alignment
    /// to pixels is off, and each position it gives is rounded once into an
    /// [`Fx`]. The width is between 0 and [`MAX_WIDTH`]; a word longer than
    /// it stays on a line of its own.
    pub fn layout(
        &mut self,
        text: &str,
        style: TextStyle,
        width: Option<Fx>,
    ) -> Result<Paragraph, TextError> {
        let max_advance = match width {
            None => None,
            Some(width) if width >= Fx::ZERO && width <= MAX_WIDTH => Some(exact(width)),
            Some(width) => return Err(TextError::WidthOutOfRange(width)),
        };
        let layout = self.build_parley_layout(text, style, max_advance)?;
        let mut lines = Vec::with_capacity(layout.len());
        for line in layout.lines() {
            let mut glyphs = Vec::new();
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                for glyph in run.positioned_glyphs() {
                    glyphs.push(Glyph {
                        id: GlyphId::new(glyph.id),
                        origin: Point::new(units(glyph.x)?, units(glyph.y)?),
                    });
                }
            }
            lines.push(Line {
                text: line.text_range(),
                baseline: units(line.metrics().baseline)?,
                glyphs,
            });
        }
        Ok(Paragraph {
            style,
            width: units(layout.width())?,
            height: units(layout.height())?,
            lines,
        })
    }

    /// Computes the horizontal caret position in paragraph coordinates for
    /// `byte_offset` within single-line `text` laid out in `style`.
    ///
    /// Offsets beyond `text.len()` clamp to the end of `text`; offsets that
    /// fall inside a UTF-8 code point snap backward to the preceding character
    /// boundary, and parley snaps offsets inside a shaping cluster (such as
    /// `"e\u{0301}x"` at byte offsets 1 and 2) to the start of that shaping
    /// cluster. Each call shapes the single-line paragraph for `text`.
    pub fn caret_x(
        &mut self,
        text: &str,
        style: TextStyle,
        byte_offset: usize,
    ) -> Result<Fx, TextError> {
        let layout = self.build_parley_layout(text, style, None)?;
        let mut offset = byte_offset.min(text.len());
        while offset > 0 && !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let cursor = Cursor::from_byte_index(&layout, offset, Affinity::Downstream);
        let rect = cursor.geometry(&layout, 0.0);
        units(rect.x0 as f32)
    }
}

/// `value` in pixels as an `f32`: exact, since `value` is within 2^24 units
/// and a division by 64 only changes the exponent.
fn exact(value: Fx) -> f32 {
    value.units() as f32 / 64.0
}

/// A value of parley in pixels as an [`Fx`]: multiplied by 64, which is
/// exact, and rounded once.
fn units(pixels: f32) -> Result<Fx, TextError> {
    round(pixels * 64.0).ok_or(TextError::OutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_widths_reach_parley_exactly() {
        for units in [
            64,
            1000,
            1024,
            16_384,
            MAX_WIDTH.units() - 1,
            MAX_WIDTH.units(),
        ] {
            let value = exact(Fx::from_units(units));
            assert_eq!(value * 64.0, units as f32);
            assert_eq!(super::units(value), Ok(Fx::from_units(units)));
        }
        assert_eq!(super::units(0.5 / 64.0), Ok(Fx::from_units(1)));
        assert_eq!(super::units(-0.5 / 64.0), Ok(Fx::ZERO));
        assert_eq!(super::units(f32::INFINITY), Err(TextError::OutOfRange));
        assert_eq!(super::units(f32::NAN), Err(TextError::OutOfRange));
    }
}
