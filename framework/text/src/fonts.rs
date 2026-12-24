//! The font set: the bundled fonts, registered from their bytes for the text
//! stack, without system fonts.

use alloc::string::String;
use core::fmt;

use kosmo_render::{DisplayList, FontId, Rasterizer};
use parley::fontique::{Blob, Collection, CollectionOptions, FamilyId, SourceCache};
use parley::{FontContext, LayoutContext};
use skrifa::outline::OutlineGlyphFormat;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use crate::cache::{GlyphCache, GlyphError, MAX_GLYPH_BYTES, MAX_GLYPH_ENTRIES, Prepared};
use crate::math::{Face, MathData};

/// Fira Sans, the proportional interface font.
pub const SANS: FontId = FontId::new(0);

/// Fira Mono, the monospaced font.
pub const MONO: FontId = FontId::new(1);

/// Fira Math, the math font.
pub const MATH: FontId = FontId::new(2);

/// The file of Fira Sans in the asset manifest, relative to the asset
/// directory, which names the font as a resource of the platform
/// interface.
pub const SANS_FILE: &str = "firasans/FiraSans-Regular.ttf";

/// The file of Fira Mono in the asset manifest, relative to the asset
/// directory, which names the font as a resource of the platform
/// interface.
pub const MONO_FILE: &str = "firamono/FiraMono-Regular.ttf";

/// The file of Fira Math in the asset manifest, relative to the asset
/// directory, which names the font as a resource of the platform
/// interface.
pub const MATH_FILE: &str = "firamath/FiraMath-Regular.otf";

/// The bytes of Fira Sans, the file [`SANS_FILE`] of the asset directory,
/// embedded when the crate is compiled. A program or test driver outside
/// this workspace, which cannot embed the file itself, builds the resource
/// table of a backend with them; the framework takes the fonts through the
/// platform interface.
///
/// ```
/// use kosmo_text::{FontSet, MATH, MATH_BYTES, MONO, MONO_BYTES, SANS, SANS_BYTES};
///
/// let mut set = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
/// assert_eq!(set.family_name(SANS), Some("Fira Sans"));
/// assert_eq!(set.family_name(MONO), Some("Fira Mono"));
/// assert_eq!(set.family_name(MATH), Some("Fira Math"));
/// ```
pub const SANS_BYTES: &[u8] = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");

/// The bytes of Fira Mono, the file [`MONO_FILE`] of the asset directory,
/// embedded when the crate is compiled, as [`SANS_BYTES`] are for Fira
/// Sans.
pub const MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");

/// The bytes of Fira Math, the file [`MATH_FILE`] of the asset directory,
/// embedded when the crate is compiled, as [`SANS_BYTES`] are for Fira
/// Sans.
pub const MATH_BYTES: &[u8] = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");

/// Why [`FontSet::new`] cannot build a font set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSetError {
    /// The bytes given for the font are not one font with TrueType or CFF
    /// outlines: they are not a font file, hold a collection of fonts, have
    /// other outlines, such as those of a `CFF2` table, or bitmaps only,
    /// state 0 units per em, have a glyph without an advance width, as when
    /// the `hmtx` table is cut, a character map that the file does not hold
    /// whole or no glyph for any character, or are not registered as one font
    /// by fontique, which skips a font without a `name` table.
    UnsupportedOutlines(FontId),
    /// The font cannot be the math font: it has no `MATH` table that can be
    /// read whole, or no `sxHeight` above 0 in its `OS/2` table. A `MATH`
    /// table is refused when it is not of version 1.0, has an offset out of
    /// the table, a list that is not what its count and its coverage state,
    /// heights of a kern that descend, or a variant or a part that is
    /// no glyph of the font, and when its lists have more than 262,144
    /// entries, a list that glyphs share counted for each of them.
    NoMathTable(FontId),
    /// Two of the fonts belong to the same family.
    SameFamily,
}

impl fmt::Display for FontSetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontSetError::UnsupportedOutlines(font) => write!(
                f,
                "the bytes of font {} are not one font with TrueType or CFF outlines",
                font.get()
            ),
            FontSetError::NoMathTable(font) => write!(
                f,
                "font {} has no MATH table that can be read or no x-height",
                font.get()
            ),
            FontSetError::SameFamily => f.write_str("two fonts belong to the same family"),
        }
    }
}

impl core::error::Error for FontSetError {}

/// The three fonts of the framework, the interface fonts [`SANS`] and
/// [`MONO`] and the math font [`MATH`], registered from their bytes, with
/// what lays text out in the interface fonts and the [`GlyphCache`] of the
/// glyphs of all three.
///
/// The set holds a copy of the bytes and reads no files. Its collection of
/// fonts has system fonts off, no generic families and no fallback, so text
/// that it lays out uses only the two interface fonts. [`FontSet::math`]
/// gives the glyphs of formulas, with their fallback, [`FontSet::layout`]
/// lays a paragraph out, [`FontSet::prepare`] fills the coverage masks that a
/// display list needs, and [`FontSet::glyphs`] hands them to the rasterizer.
pub struct FontSet {
    pub(crate) context: FontContext,
    pub(crate) layout_context: LayoutContext<()>,
    /// The family names of [`SANS`] and [`MONO`], in this order.
    pub(crate) names: [String; 2],
    pub(crate) glyphs: GlyphCache,
    pub(crate) math_data: MathData,
    /// The families of [`SANS`], [`MONO`] and [`MATH`], in this order.
    families: [FamilyId; 3],
    #[cfg(feature = "call-probes")]
    pub(crate) layout_counts: crate::layout::LayoutCounts,
}

impl FontSet {
    /// The font set of Fira Sans with the bytes `sans`, Fira Mono with the
    /// bytes `mono` and Fira Math with the bytes `math`, the files
    /// [`SANS_FILE`], [`MONO_FILE`] and [`MATH_FILE`] of the asset
    /// directory.
    pub fn new(sans: &[u8], mono: &[u8], math: &[u8]) -> Result<FontSet, FontSetError> {
        FontSet::registered([(SANS, sans), (MONO, mono), (MATH, math)])
    }

    /// The font set of the three fonts `fonts`, registered in this order,
    /// which changes nothing of the set.
    pub(crate) fn registered(fonts: [(FontId, &[u8]); 3]) -> Result<FontSet, FontSetError> {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let [first, second, third] = fonts;
        let mut fonts = [
            register(&mut collection, first)?,
            register(&mut collection, second)?,
            register(&mut collection, third)?,
        ];
        fonts.sort_by_key(|registered| registered.font);
        let [sans, mono, math] = fonts;
        let families = [sans.family, mono.family, math.family];
        if sans.family == mono.family || math.family == sans.family || math.family == mono.family {
            return Err(FontSetError::SameFamily);
        }
        let math_data = FontRef::new(math.bytes.data())
            .ok()
            .and_then(|font| MathData::read(&font, math.face, sans.face))
            .ok_or(FontSetError::NoMathTable(MATH))?;
        Ok(FontSet {
            context: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            layout_context: LayoutContext::new(),
            names: [sans.name, mono.name],
            glyphs: GlyphCache::new(
                [sans.bytes, mono.bytes, math.bytes],
                MAX_GLYPH_ENTRIES,
                MAX_GLYPH_BYTES,
            ),
            math_data,
            families,
            #[cfg(feature = "call-probes")]
            layout_counts: Default::default(),
        })
    }

    /// Fills the coverage masks that `list` needs, through `rasterizer`, as
    /// the next frame of the glyph cache, which [`GlyphCache`] describes.
    /// Afterwards [`FontSet::glyphs`] gives every mask of the list until the
    /// next preparation.
    ///
    /// With the feature `call-probes`, which only the command line turns
    /// on, each call records the call probe `kosmo-text::prepare` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn prepare(
        &mut self,
        list: &DisplayList,
        rasterizer: &mut dyn Rasterizer,
    ) -> Result<Prepared, GlyphError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-text::prepare");
        self.glyphs.prepare(list, rasterizer)
    }

    /// The glyph cache, to hand to the rasterizer as the glyph coverage of
    /// a prepared display list.
    pub fn glyphs(&self) -> &GlyphCache {
        &self.glyphs
    }

    /// Drops every entry of the glyph cache. Preparing a frame fills them
    /// again with the same bytes.
    pub fn clear_glyphs(&mut self) {
        self.glyphs.clear();
    }

    /// The family name of `font`, as its font file names it, or `None` for
    /// a font other than [`SANS`], [`MONO`] and [`MATH`].
    pub fn family_name(&mut self, font: FontId) -> Option<&str> {
        let family = *self.families.get(font.get() as usize)?;
        self.context.collection.family_name(family)
    }
}

/// A font registered in a collection.
struct Registered {
    font: FontId,
    family: FamilyId,
    /// The name of the family.
    name: String,
    /// The bytes, shared with the collection.
    bytes: Blob<u8>,
    face: Face,
}

/// Registers the bytes `bytes` of `font` in `collection`, once skrifa takes
/// its outlines from a `glyf` or a `CFF ` table, its units per em are not 0
/// and its glyphs can be read.
fn register(
    collection: &mut Collection,
    (font, bytes): (FontId, &[u8]),
) -> Result<Registered, FontSetError> {
    let unsupported = FontSetError::UnsupportedOutlines(font);
    let parsed = FontRef::new(bytes).map_err(|_| unsupported)?;
    let outlines = parsed.outline_glyphs().format();
    if !matches!(
        outlines,
        Some(OutlineGlyphFormat::Glyf | OutlineGlyphFormat::Cff)
    ) || parsed.head().map_or(0, |head| head.units_per_em()) == 0
    {
        return Err(unsupported);
    }
    let face = Face::read(&parsed).ok_or(unsupported)?;
    let bytes = Blob::from(bytes.to_vec());
    let family = match collection.register_fonts(bytes.clone(), None).as_slice() {
        [(family, fonts)] if fonts.len() == 1 => *family,
        _ => return Err(unsupported),
    };
    let name = collection
        .family_name(family)
        .map(String::from)
        .ok_or(unsupported)?;
    Ok(Registered {
        font,
        family,
        name,
        bytes,
        face,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use alloc::vec::Vec;

    use skrifa::Tag;

    use super::*;

    /// The font file `bytes` with its table `tag` replaced by `data`, added
    /// when it has none, or left out when `data` is `None`.
    pub(crate) fn with_table(bytes: &[u8], tag: &[u8; 4], data: Option<&[u8]>) -> Vec<u8> {
        let font = FontRef::new(bytes).unwrap();
        let mut tables: Vec<(Tag, &[u8])> = font
            .table_directory()
            .table_records()
            .iter()
            .map(|record| (record.tag(), font.table_data(record.tag()).unwrap()))
            .map(|(tag, data)| (tag, data.as_bytes()))
            .filter(|(other, _)| *other != Tag::new(tag))
            .collect();
        tables.extend(data.map(|data| (Tag::new(tag), data)));
        tables.sort_by_key(|(tag, _)| *tag);
        let mut file = bytes[..4].to_vec();
        file.extend((tables.len() as u16).to_be_bytes());
        file.extend([0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            file.extend(tag.to_be_bytes());
            file.extend([0; 4]);
            file.extend((offset as u32).to_be_bytes());
            file.extend((data.len() as u32).to_be_bytes());
            offset += data.len().next_multiple_of(4);
        }
        for (_, data) in tables {
            file.extend(data);
            file.resize(file.len().next_multiple_of(4), 0);
        }
        file
    }

    /// A collection that holds the font file `bytes` alone.
    fn collection(bytes: &[u8]) -> Vec<u8> {
        let mut file = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        let start = file.len();
        file.extend(bytes);
        let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        for index in 0..tables {
            let at = start + 12 + 16 * index + 8;
            let offset = u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
            file[at..at + 4].copy_from_slice(&(offset + start as u32).to_be_bytes());
        }
        file
    }

    /// A `CFF2` table with one glyph without contours.
    const CFF2: &[u8] = &[
        2, 0, 5, 0, 13, // the header, with the length of the top DICT
        29, 0, 0, 0, 22, 17, // CharStrings at 22
        29, 0, 0, 0, 29, 12, 36, // FDArray at 29
        0, 0, 0, 0, // no global subroutines
        0, 0, 0, 1, 1, 1, 1, // one empty charstring
        0, 0, 0, 1, 1, 1, 4, 139, 139, 18, // one font DICT with an empty Private DICT
    ];

    /// The format of the outlines that skrifa reads from the font file
    /// `bytes`.
    fn outlines(bytes: &[u8]) -> Option<OutlineGlyphFormat> {
        FontRef::new(bytes).unwrap().outline_glyphs().format()
    }

    /// Checks that a font set with `bytes` in the place of each font is
    /// refused with the outlines of that font.
    fn refused_by_font(bytes: &[u8]) {
        for (set, font) in [
            (FontSet::new(bytes, MONO_BYTES, MATH_BYTES), SANS),
            (FontSet::new(SANS_BYTES, bytes, MATH_BYTES), MONO),
            (FontSet::new(SANS_BYTES, MONO_BYTES, bytes), MATH),
        ] {
            assert_eq!(set.err(), Some(FontSetError::UnsupportedOutlines(font)));
        }
    }

    #[test]
    fn the_font_set_has_only_the_three_bundled_families() {
        assert_eq!((SANS.get(), MONO.get(), MATH.get()), (0, 1, 2));
        let mut set = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
        let mut families: Vec<&str> = set.context.collection.family_names().collect();
        families.sort_unstable();
        assert_eq!(families, ["Fira Math", "Fira Mono", "Fira Sans"]);
        assert_eq!(set.family_name(SANS), Some("Fira Sans"));
        assert_eq!(set.family_name(MONO), Some("Fira Mono"));
        assert_eq!(set.family_name(MATH), Some("Fira Math"));
        assert_eq!(set.family_name(FontId::new(3)), None);
        let collection = &mut set.context.collection;
        assert_eq!(collection.family_ids().count(), 3);
        for family in set.families {
            let fonts = collection.family(family).unwrap().fonts().len();
            assert_eq!(fonts, 1);
        }
    }

    #[test]
    fn fonts_with_true_type_and_with_cff_outlines_are_taken() {
        assert_eq!(outlines(SANS_BYTES), Some(OutlineGlyphFormat::Glyf));
        assert_eq!(outlines(MATH_BYTES), Some(OutlineGlyphFormat::Cff));
        for (sans, mono, math) in [
            (SANS_BYTES, MONO_BYTES, MATH_BYTES),
            (MONO_BYTES, SANS_BYTES, MATH_BYTES),
        ] {
            assert!(FontSet::new(sans, mono, math).is_ok());
        }
    }

    #[test]
    fn bytes_that_are_not_one_font_with_outlines_name_their_font() {
        let license = include_bytes!("../assets/fonts/firamono/OFL.txt");
        let without_outlines = with_table(MONO_BYTES, b"glyf", None);
        assert_eq!(outlines(&without_outlines), None);
        let units = 18..20;
        let mut head = FontRef::new(MONO_BYTES)
            .unwrap()
            .table_data(Tag::new(b"head"))
            .unwrap()
            .as_bytes()
            .to_vec();
        assert_eq!(head[units.clone()], 1000_u16.to_be_bytes());
        head[units].fill(0);
        let without_units = with_table(MONO_BYTES, b"head", Some(&head));
        for bytes in [&b""[..], license, &without_outlines, &without_units] {
            refused_by_font(bytes);
        }
        assert_eq!(
            alloc::format!("{}", FontSetError::UnsupportedOutlines(MONO)),
            "the bytes of font 1 are not one font with TrueType or CFF outlines"
        );
    }

    #[test]
    fn cff2_outlines_bitmaps_alone_and_collections_are_refused_by_font() {
        let without_cff = with_table(MATH_BYTES, b"CFF ", None);
        let cff2 = with_table(&without_cff, b"CFF2", Some(CFF2));
        assert_eq!(outlines(&cff2), Some(OutlineGlyphFormat::Cff2));
        let both = with_table(MATH_BYTES, b"CFF2", Some(CFF2));
        assert_eq!(outlines(&both), Some(OutlineGlyphFormat::Cff2));
        // Version 2.0 of both tables, without a size of bitmaps.
        let bitmaps = with_table(&without_cff, b"EBDT", Some(&[0, 2, 0, 0]));
        let bitmaps = with_table(&bitmaps, b"EBLC", Some(&[0, 2, 0, 0, 0, 0, 0, 0]));
        assert_eq!(outlines(&bitmaps), None);
        let collection = collection(MATH_BYTES);
        let fonts: Vec<_> = FontRef::fonts(&collection).collect();
        assert_eq!(fonts.len(), 1);
        let first = fonts[0].as_ref().unwrap().outline_glyphs().format();
        assert_eq!(first, Some(OutlineGlyphFormat::Cff));
        for bytes in [&cff2, &both, &bitmaps, &collection] {
            refused_by_font(bytes);
        }
    }

    /// A `cmap` table with a map of format 12 that has no group.
    const NO_CHARACTERS: &[u8] =
        b"\0\0\0\x01\0\x03\0\x0a\0\0\0\x0c\0\x0c\0\0\0\0\0\x10\0\0\0\0\0\0\0\0";

    #[test]
    fn a_font_without_advance_widths_or_without_characters_is_refused() {
        for (font, bytes) in [(SANS, SANS_BYTES), (MONO, MONO_BYTES), (MATH, MATH_BYTES)] {
            let parsed = FontRef::new(bytes).unwrap();
            let table = |tag| parsed.table_data(Tag::new(tag)).unwrap().as_bytes();
            let widths = 4 * usize::from(parsed.hhea().unwrap().number_of_h_metrics());
            let maps = table(b"cmap");
            for (tag, data) in [
                (b"hmtx", &table(b"hmtx")[..widths - 1]),
                (b"cmap", &maps[..maps.len() - 1]),
                (b"cmap", NO_CHARACTERS),
            ] {
                let changed = with_table(bytes, tag, Some(data));
                assert!(outlines(&changed).is_some());
                let mut fonts = [(SANS, SANS_BYTES), (MONO, MONO_BYTES), (MATH, MATH_BYTES)];
                fonts[font.get() as usize].1 = &changed;
                assert_eq!(
                    FontSet::registered(fonts).err(),
                    Some(FontSetError::UnsupportedOutlines(font)),
                    "{tag:?} of {} bytes",
                    data.len()
                );
            }
        }
    }

    #[test]
    fn a_font_without_a_name_table_is_not_registered() {
        // skrifa reads the outlines of the font, but fontique skips a font
        // without a `name` table and registers nothing.
        let nameless = with_table(MONO_BYTES, b"name", None);
        assert_eq!(outlines(&nameless), Some(OutlineGlyphFormat::Glyf));
        refused_by_font(&nameless);
    }

    #[test]
    fn the_same_family_twice_is_rejected() {
        for (sans, mono, math) in [
            (SANS_BYTES, SANS_BYTES, MATH_BYTES),
            (SANS_BYTES, MONO_BYTES, SANS_BYTES),
            (SANS_BYTES, MONO_BYTES, MONO_BYTES),
        ] {
            assert_eq!(
                FontSet::new(sans, mono, math).err(),
                Some(FontSetError::SameFamily)
            );
        }
        assert_eq!(
            alloc::format!("{}", FontSetError::SameFamily),
            "two fonts belong to the same family"
        );
    }

    #[test]
    fn the_order_of_registration_changes_nothing() {
        let fonts = [(SANS, SANS_BYTES), (MONO, MONO_BYTES), (MATH, MATH_BYTES)];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut set = FontSet::registered(order.map(|index| fonts[index])).unwrap();
            for (font, name) in [
                (SANS, "Fira Sans"),
                (MONO, "Fira Mono"),
                (MATH, "Fira Math"),
            ] {
                assert_eq!(set.family_name(font), Some(name), "{order:?}");
            }
            assert_eq!(set.names, ["Fira Sans", "Fira Mono"], "{order:?}");
            for (blob, (_, bytes)) in set.glyphs.fonts().iter().zip(fonts) {
                assert_eq!(blob.data(), bytes, "{order:?}");
            }
        }
    }

    #[test]
    fn the_file_names_are_those_of_the_asset_manifest() {
        let manifest = include_str!("../assets/fonts/MANIFEST.toml");
        for file in [SANS_FILE, MONO_FILE, MATH_FILE] {
            let line = alloc::format!("file = \"{file}\"\n");
            assert_eq!(manifest.matches(&line).count(), 1, "{file}");
        }
    }
}
