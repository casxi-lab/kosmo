//! The math font: the glyphs of formulas with their fallback, and the values
//! by which they are placed and stretched, in design units.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use kosmo_render::{FontId, GlyphId, Path};
use kosmo_types::{Fx, Point, Rect};
use parley::fontique::Blob;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection};
use skrifa::raw::tables::cmap::Cmap;
use skrifa::raw::{FontRead, Offset, TableProvider};
use skrifa::{FontRef, MetadataProvider, Tag};

use crate::fonts::{FontSet, MATH, SANS};
use crate::layout::{MAX_SIZE, MIN_SIZE};
use outline::{Outline, Side};
use table::{Construction, MathTable};

mod outline;
mod scripts;
mod table;
#[cfg(test)]
mod tests;

pub use table::MathConstants;

/// A glyph of a formula with its font, which [`MathFont::glyph`] chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontGlyph {
    /// The font that has the glyph: [`MATH`], or [`SANS`] after the
    /// fallback.
    pub font: FontId,
    /// The glyph.
    pub id: GlyphId,
    /// Whether neither font has the character, so that the glyph is the
    /// glyph `.notdef` of the math font, number 0.
    pub missing: bool,
}

impl FontGlyph {
    /// The glyph `id` of the math font.
    fn math(id: u16) -> FontGlyph {
        FontGlyph {
            font: MATH,
            id: GlyphId::new(id.into()),
            missing: false,
        }
    }
}

/// A corner of a glyph, for the scripts that [`MathFont::kern`] places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Corner {
    /// Above on the right, of a superscript.
    TopRight,
    /// Above on the left.
    TopLeft,
    /// Below on the right, of a subscript.
    BottomRight,
    /// Below on the left.
    BottomLeft,
}

/// A glyph of a certain height for a character that stretches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphVariant {
    /// The glyph.
    pub glyph: FontGlyph,
    /// Its height.
    pub advance: i32,
}

/// A part of a character that stretches to any height. The parts are joined
/// from the bottom to the top, each overlapping the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphPart {
    /// The glyph.
    pub glyph: FontGlyph,
    /// The length of the straight piece at its bottom, which the part below
    /// may overlap.
    pub start: i32,
    /// The length of the straight piece at its top, which the part above
    /// may overlap.
    pub end: i32,
    /// Its height.
    pub advance: i32,
    /// Whether it may be repeated or left out.
    pub extender: bool,
}

/// A part of a stretched character in its place, cut at two heights. Its
/// coordinates are those of the drawing, in which `y` grows down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphPiece {
    /// The glyph.
    pub glyph: FontGlyph,
    /// The origin of the glyph, on its baseline.
    pub origin: Point,
    /// The height above which nothing of the glyph is kept.
    pub top: Fx,
    /// The height below which nothing of it is kept.
    pub bottom: Fx,
}

/// What the font set reads of the math font and of the font of its fallback
/// when it is built.
pub(crate) struct MathData {
    table: MathTable,
    x_height: i32,
    /// The glyphs at the script levels 1 and 2 by the glyph at level 0, for
    /// those that have others there.
    scripts: BTreeMap<u16, [u16; 2]>,
    math: Face,
    sans: Face,
}

impl MathData {
    /// The data of the math font `font`, whose glyphs are `math`, with the
    /// fallback to the glyphs `sans`, or `None` when the font has no `MATH`
    /// table that can be read, as [`MathTable::read`] states, or no
    /// `sxHeight` above 0 in its `OS/2` table. A feature `ssty` that cannot
    /// be read counts as none.
    pub(crate) fn read(font: &FontRef<'_>, math: Face, sans: Face) -> Option<MathData> {
        let glyphs = font.maxp().ok()?.num_glyphs();
        let table = font.table_data(Tag::new(b"MATH"))?;
        let x_height = font.os2().ok()?.sx_height()?;
        Some(MathData {
            table: MathTable::read(table, glyphs).ok()?,
            x_height: (x_height > 0).then_some(x_height.into())?,
            scripts: scripts::read(font, glyphs).unwrap_or_default(),
            math,
            sans,
        })
    }
}

/// The glyphs of a font and their advance widths.
pub(crate) struct Face {
    units_per_em: u16,
    /// The glyph of each character that the font has, by its code point.
    glyphs: BTreeMap<u32, u16>,
    /// The advance width of each glyph.
    advances: Vec<u16>,
}

impl Face {
    /// The glyphs of `font`, or `None` when it has a glyph without an advance
    /// width, a character map that the file does not hold whole or no glyph
    /// for any character. A character that it maps to its glyph 0, or to a
    /// glyph that it does not have, is not among them. The library that reads
    /// the widths finds none in a table that ends before their count.
    pub(crate) fn read(font: &FontRef<'_>) -> Option<Face> {
        whole_maps(font)?;
        let count = font.maxp().ok()?.num_glyphs();
        let hmtx = font.hmtx().ok()?;
        // The mappings leave out the characters of glyph 0.
        let glyphs: BTreeMap<u32, u16> = font
            .charmap()
            .mappings()
            .filter_map(|(c, glyph)| Some((c, u16::try_from(glyph.to_u32()).ok()?)))
            .filter(|(_, glyph)| *glyph < count)
            .collect();
        Some(Face {
            units_per_em: font.head().ok()?.units_per_em(),
            glyphs: (!glyphs.is_empty()).then_some(glyphs)?,
            advances: (0..count)
                .map(|glyph| hmtx.advance(glyph.into()))
                .collect::<Option<Vec<u16>>>()?,
        })
    }
}

/// `None` when a character map of `font` is not whole: when it is longer, by
/// the length that it states, than what its table has of it, when its offset
/// is 0 or leads out of the table, or when the table reaches out of the file.
/// The maps are in the `cmap` table and in the `DMAP` table, which few fonts
/// have and which comes first. The library that reads them leaves out the
/// characters of the part that is cut, or takes another map, without an error.
fn whole_maps(font: &FontRef<'_>) -> Option<()> {
    let tables = font.table_directory().table_records();
    for tag in [b"cmap", b"DMAP"].map(Tag::new) {
        if !tables.iter().any(|table| table.tag() == tag) {
            continue;
        }
        let data = font.table_data(tag)?;
        let maps = Cmap::read(data).ok()?;
        if maps.encoding_records().len() != usize::from(maps.num_tables()) {
            return None;
        }
        for record in maps.encoding_records() {
            let map = data.split_off(record.subtable_offset().non_null()?)?;
            // The length has 16 bits up to format 7, and 32 bits after a word
            // that is reserved or, from format 14, without one.
            let length = match map.read_at::<u16>(0).ok()? {
                0..=7 => map.read_at::<u16>(2).ok()?.into(),
                8..=13 => map.read_at::<u32>(4).ok()?,
                _ => map.read_at::<u32>(2).ok()?,
            };
            map.slice(..usize::try_from(length).ok()?)?;
        }
    }
    Some(())
}

/// The math font [`MATH`] of a [`FontSet`], with the fallback to the
/// interface font [`SANS`]: the glyphs of formulas and the values of the
/// `MATH` table by which they are placed and stretched.
///
/// Every value is in design units, of which [`MathFont::units_per_em`] make
/// the size of the font, except the three constants that are percentages and
/// where it is an [`Fx`]. The font set reads the values once when it is
/// built, and the outlines when they are asked for; a glyph whose outline
/// cannot be read counts as one that draws nothing. So nothing here fails,
/// and nothing depends on what was asked before. Constants, italic
/// corrections, kerns, variants and parts come from the math font alone: a
/// glyph of the fallback has none.
///
/// ```
/// use kosmo_text::{FontSet, MATH, MATH_BYTES, MONO_BYTES, SANS, SANS_BYTES};
///
/// let mut set = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
/// let math = set.math();
/// assert_eq!(math.constants().axis_height, 280);
/// let x = math.glyph('\u{1d465}', 0);
/// assert_eq!((x.font, x.missing), (MATH, false));
/// assert_eq!(math.glyph('\u{108}', 0).font, SANS);
/// assert!(math.glyph('\u{4e2d}', 0).missing);
/// let parenthesis = math.glyph('(', 0);
/// assert_eq!(math.variants(parenthesis).len(), 16);
/// assert_eq!(math.assembly(parenthesis).len(), 3);
/// ```
pub struct MathFont<'a> {
    data: &'a MathData,
    /// The bytes of the fonts of the set, by their [`FontId`].
    fonts: &'a [Blob<u8>; 3],
    /// The outlines of each of them, read when a glyph first needs them.
    outlines: [Option<OutlineGlyphCollection<'a>>; 3],
}

impl FontSet {
    /// The math font with its fallback.
    ///
    /// With the feature `call-probes`, which only the command line turns
    /// on, each call records the call probe `kosmo-text::math` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn math(&mut self) -> MathFont<'_> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-text::math");
        MathFont {
            data: &self.math_data,
            fonts: self.glyphs.fonts(),
            outlines: [const { None }; 3],
        }
    }
}

impl MathFont<'_> {
    /// The 56 constants of the `MATH` table.
    pub fn constants(&self) -> &MathConstants {
        &self.data.table.constants
    }

    /// The height of the letter x, `sxHeight` of the `OS/2` table.
    pub fn x_height(&self) -> i32 {
        self.data.x_height
    }

    /// The glyph of `c` at the script level `level`: 0 for the line, 1 for a
    /// script and 2 for a script of a script; a greater level counts as 2.
    ///
    /// The math font comes first, then [`SANS`], and a character that
    /// neither has gives the glyph `.notdef` of the math font, marked as
    /// missing. No other font is asked, neither [`MONO`](crate::MONO) nor
    /// one of the system. For the levels 1 and 2 the math font may have
    /// another glyph, in its feature `ssty`; where it has one for level 1
    /// alone, level 2 has it too, and where it has none, or the feature
    /// cannot be read, every level has the glyph of level 0. A character that
    /// stretches is asked for at level 0, as [`MathFont::variants`] knows only
    /// that glyph.
    pub fn glyph(&self, c: char, level: u8) -> FontGlyph {
        let find = |face: &Face| face.glyphs.get(&c.into()).copied();
        if let Some(id) = find(&self.data.math) {
            let scripts = self.data.scripts.get(&id).copied().unwrap_or([id, id]);
            return FontGlyph::math(match level {
                0 => id,
                1 => scripts[0],
                _ => scripts[1],
            });
        }
        match find(&self.data.sans) {
            Some(id) => FontGlyph {
                font: SANS,
                ..FontGlyph::math(id)
            },
            None => FontGlyph {
                missing: true,
                ..FontGlyph::math(0)
            },
        }
    }

    /// The design units of `font` that make its size. A font other than
    /// [`SANS`] counts as the math font here and below, since
    /// [`MathFont::glyph`] gives glyphs of these two alone.
    pub fn units_per_em(&self, font: FontId) -> u16 {
        self.face(font).units_per_em
    }

    /// The advance width of `glyph`, 0 for one that its font does not have,
    /// which [`MathFont::glyph`] never gives.
    pub fn advance(&self, glyph: FontGlyph) -> i32 {
        let advances = &self.face(glyph.font).advances;
        let advance = advances.get(glyph.id.get() as usize);
        advance.copied().unwrap_or(0).into()
    }

    /// How far the slant of `glyph` reaches beyond its advance width at the
    /// top, 0 for a glyph without an italic correction.
    pub fn italics_correction(&self, glyph: FontGlyph) -> i32 {
        let corrections = &self.data.table.italics;
        math_glyph(glyph)
            .and_then(|id| corrections.get(&id).copied())
            .unwrap_or(0)
    }

    /// How much farther from `glyph` a script at its `corner` stands that
    /// meets it at `height` above the baseline; a negative value brings the
    /// script nearer.
    ///
    /// The table of the corner has heights from the lowest and one value
    /// more: a height below the first of them has the first value, one from
    /// a height up to the next the value after it, and one from the last
    /// height on the last value. Without a table it is 0.
    pub fn kern(&self, glyph: FontGlyph, corner: Corner, height: i32) -> i32 {
        let kerns = &self.data.table.kerns;
        math_glyph(glyph)
            .and_then(|id| kerns.get(&id)?[corner as usize].as_ref())
            .map_or(0, |kern| kern.at(height))
    }

    /// The glyphs of greater heights for `glyph`, from the lowest, which is
    /// often `glyph` itself; none for a glyph that does not stretch upwards.
    pub fn variants(&self, glyph: FontGlyph) -> &[GlyphVariant] {
        self.construction(glyph).map_or(&[], |c| &c.variants)
    }

    /// The parts that make `glyph` as high as is wanted, from the bottom;
    /// none for a glyph that has none.
    pub fn assembly(&self, glyph: FontGlyph) -> &[GlyphPart] {
        self.construction(glyph).map_or(&[], |c| &c.parts)
    }

    /// The least length by which two parts of an assembly overlap.
    pub fn min_connector_overlap(&self) -> i32 {
        self.data.table.min_connector_overlap
    }

    /// The smallest rectangle around all control points of the outline of
    /// `glyph` at the size `size`, unhinted, with the origin of the glyph at
    /// (0, 0) and `y` growing down.
    ///
    /// The points are multiples of 1/64 pixel, so the rectangle is exact. It
    /// is empty at the origin for a glyph that draws nothing, such as a space
    /// or one whose outline cannot be read, and for a size that the font set
    /// does not draw, one outside [`MIN_SIZE`](crate::MIN_SIZE) to
    /// [`MAX_SIZE`](crate::MAX_SIZE).
    pub fn ink(&mut self, glyph: FontGlyph, size: Fx) -> Rect {
        self.outline(glyph, size).bounds()
    }

    /// The pieces of a stretched character at the size `size` as one path,
    /// to be filled once.
    ///
    /// Each piece is the part of the unhinted outline of its glyph between
    /// its two heights, where straight edges close it. Two pieces that share
    /// a height within their overlap meet there without a seam, and nothing
    /// is covered twice. A glyph without an outline at this size, as for
    /// [`MathFont::ink`], adds nothing, and a path without a piece is empty
    /// at (0, 0). A coordinate beyond the range of [`Fx`] becomes the nearest
    /// end of that range.
    pub fn assembly_path(&mut self, pieces: &[GlyphPiece], size: Fx) -> Path {
        let mut path = None;
        for piece in pieces {
            let mut outline = self.outline(piece.glyph, size);
            outline.translate(piece.origin);
            outline.keep(Side::Below, piece.top);
            outline.keep(Side::Above, piece.bottom);
            outline.add_to(&mut path);
        }
        path.unwrap_or_else(|| Path::new(Point::default()))
    }

    /// The outline of `glyph` at the size `size`, without a contour when it
    /// has none.
    fn outline(&mut self, glyph: FontGlyph, size: Fx) -> Outline {
        self.drawn(glyph, size).unwrap_or_default()
    }

    fn drawn(&mut self, glyph: FontGlyph, size: Fx) -> Option<Outline> {
        if size < MIN_SIZE || size > MAX_SIZE {
            return None;
        }
        let font = if glyph.font == SANS { SANS } else { MATH };
        let index = font.get() as usize;
        let glyphs = match &mut self.outlines[index] {
            Some(glyphs) => glyphs,
            slot => slot.insert(
                FontRef::new(self.fonts[index].data())
                    .ok()?
                    .outline_glyphs(),
            ),
        };
        // The size is within 2^14 units, so it converts exactly.
        let ppem = Size::new(size.units() as f32 / 64.0);
        let settings = DrawSettings::unhinted(ppem, LocationRef::default());
        let mut outline = Outline::default();
        glyphs
            .get(glyph.id.get().into())?
            .draw(settings, &mut outline)
            .ok()?;
        Some(outline)
    }

    fn construction(&self, glyph: FontGlyph) -> Option<&Construction> {
        self.data.table.constructions.get(&math_glyph(glyph)?)
    }

    fn face(&self, font: FontId) -> &Face {
        if font == SANS {
            &self.data.sans
        } else {
            &self.data.math
        }
    }
}

/// The number of `glyph` in the math font, or `None` for a glyph of the
/// fallback.
fn math_glyph(glyph: FontGlyph) -> Option<u16> {
    if glyph.font == SANS {
        return None;
    }
    u16::try_from(glyph.id.get()).ok()
}
