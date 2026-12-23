//! The font set: the two bundled fonts, registered from their bytes for the
//! text stack, without system fonts.

use alloc::string::String;
use core::fmt;

use kosmo_render::{DisplayList, FontId, Rasterizer};
use parley::fontique::{Blob, Collection, CollectionOptions, FamilyId, SourceCache};
use parley::{FontContext, LayoutContext};
use skrifa::outline::OutlineGlyphFormat;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use crate::cache::{GlyphCache, GlyphError, MAX_GLYPH_BYTES, MAX_GLYPH_ENTRIES, Prepared};

/// Fira Sans, the proportional interface font.
pub const SANS: FontId = FontId::new(0);

/// Fira Mono, the monospaced font.
pub const MONO: FontId = FontId::new(1);

/// The file of Fira Sans in the asset manifest, relative to the asset
/// directory, which names the font as a resource of the platform
/// interface.
pub const SANS_FILE: &str = "firasans/FiraSans-Regular.ttf";

/// The file of Fira Mono in the asset manifest, relative to the asset
/// directory, which names the font as a resource of the platform
/// interface.
pub const MONO_FILE: &str = "firamono/FiraMono-Regular.ttf";

/// The bytes of Fira Sans, the file [`SANS_FILE`] of the asset directory,
/// embedded when the crate is compiled. A program or test driver outside
/// this workspace, which cannot embed the file itself, builds the resource
/// table of a backend with them; the framework takes the fonts through the
/// platform interface.
///
/// ```
/// use kosmo_text::{FontSet, MONO, MONO_BYTES, SANS, SANS_BYTES};
///
/// let mut set = FontSet::new(SANS_BYTES, MONO_BYTES).unwrap();
/// assert_eq!(set.family_name(SANS), Some("Fira Sans"));
/// assert_eq!(set.family_name(MONO), Some("Fira Mono"));
/// ```
pub const SANS_BYTES: &[u8] = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");

/// The bytes of Fira Mono, the file [`MONO_FILE`] of the asset directory,
/// embedded when the crate is compiled, as [`SANS_BYTES`] are for Fira
/// Sans.
pub const MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");

/// Why [`FontSet::new`] cannot build a font set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSetError {
    /// The bytes given for the font are not one font with TrueType or CFF
    /// outlines: they are not a font file, hold a collection of fonts, have
    /// other outlines, such as those of a `CFF2` table, or bitmaps only, or
    /// are not registered as one font by fontique, which skips a font without
    /// a `name` table.
    UnsupportedOutlines(FontId),
    /// Both fonts belong to the same family.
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
            FontSetError::SameFamily => f.write_str("both fonts belong to the same family"),
        }
    }
}

impl core::error::Error for FontSetError {}

/// The two fonts of the framework, [`SANS`] and [`MONO`], registered from
/// their bytes, with what lays text out in them and the [`GlyphCache`] of
/// their glyphs.
///
/// The set holds a copy of the bytes and reads no files. Its collection of
/// fonts has system fonts off, no generic families and no fallback, so text
/// that it lays out uses only these two fonts. [`FontSet::layout`] lays a
/// paragraph out, [`FontSet::prepare`] fills the coverage masks that a
/// display list needs, and [`FontSet::glyphs`] hands them to the rasterizer.
pub struct FontSet {
    pub(crate) context: FontContext,
    pub(crate) layout_context: LayoutContext<()>,
    /// The family names of [`SANS`] and [`MONO`], in this order.
    pub(crate) names: [String; 2],
    pub(crate) glyphs: GlyphCache,
    sans: FamilyId,
    mono: FamilyId,
}

impl FontSet {
    /// The font set of Fira Sans with the bytes `sans` and Fira Mono with
    /// the bytes `mono`, the files [`SANS_FILE`] and [`MONO_FILE`] of the
    /// asset directory.
    pub fn new(sans: &[u8], mono: &[u8]) -> Result<FontSet, FontSetError> {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let sans = register(&mut collection, SANS, sans)?;
        let mono = register(&mut collection, MONO, mono)?;
        if sans.family == mono.family {
            return Err(FontSetError::SameFamily);
        }
        Ok(FontSet {
            context: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            layout_context: LayoutContext::new(),
            names: [sans.name, mono.name],
            glyphs: GlyphCache::new([sans.bytes, mono.bytes], MAX_GLYPH_ENTRIES, MAX_GLYPH_BYTES),
            sans: sans.family,
            mono: mono.family,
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
    /// a font other than [`SANS`] and [`MONO`].
    pub fn family_name(&mut self, font: FontId) -> Option<&str> {
        let family = match font {
            SANS => self.sans,
            MONO => self.mono,
            _ => return None,
        };
        self.context.collection.family_name(family)
    }
}

/// A font registered in a collection.
struct Registered {
    family: FamilyId,
    /// The name of the family.
    name: String,
    /// The bytes, shared with the collection.
    bytes: Blob<u8>,
}

/// Registers the bytes of `font` in `collection`, once skrifa takes its
/// outlines from a `glyf` or a `CFF ` table and its units per em are not 0.
fn register(
    collection: &mut Collection,
    font: FontId,
    bytes: &[u8],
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
        family,
        name,
        bytes,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use alloc::vec::Vec;

    use skrifa::Tag;

    use super::*;

    const SANS_BYTES: &[u8] = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");
    const MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");
    const MATH_BYTES: &[u8] = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");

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

    #[test]
    fn the_font_set_has_only_the_two_bundled_families() {
        assert_eq!((SANS.get(), MONO.get()), (0, 1));
        let mut set = FontSet::new(SANS_BYTES, MONO_BYTES).unwrap();
        let mut families: Vec<&str> = set.context.collection.family_names().collect();
        families.sort_unstable();
        assert_eq!(families, ["Fira Mono", "Fira Sans"]);
        assert_eq!(set.family_name(SANS), Some("Fira Sans"));
        assert_eq!(set.family_name(MONO), Some("Fira Mono"));
        assert_eq!(set.family_name(FontId::new(2)), None);
        let collection = &mut set.context.collection;
        assert_eq!(collection.family_ids().count(), 2);
        for family in [set.sans, set.mono] {
            let fonts = collection.family(family).unwrap().fonts().len();
            assert_eq!(fonts, 1);
        }
    }

    #[test]
    fn fonts_with_true_type_and_with_cff_outlines_are_taken() {
        assert_eq!(outlines(SANS_BYTES), Some(OutlineGlyphFormat::Glyf));
        assert_eq!(outlines(MATH_BYTES), Some(OutlineGlyphFormat::Cff));
        for (sans, mono) in [(SANS_BYTES, MATH_BYTES), (MATH_BYTES, MONO_BYTES)] {
            assert!(FontSet::new(sans, mono).is_ok());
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
            assert_eq!(
                FontSet::new(bytes, MONO_BYTES).err(),
                Some(FontSetError::UnsupportedOutlines(SANS))
            );
            assert_eq!(
                FontSet::new(SANS_BYTES, bytes).err(),
                Some(FontSetError::UnsupportedOutlines(MONO))
            );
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
            assert_eq!(
                FontSet::new(bytes, MONO_BYTES).err(),
                Some(FontSetError::UnsupportedOutlines(SANS))
            );
            assert_eq!(
                FontSet::new(SANS_BYTES, bytes).err(),
                Some(FontSetError::UnsupportedOutlines(MONO))
            );
        }
    }

    #[test]
    fn a_font_without_a_name_table_is_not_registered() {
        // skrifa reads the outlines of the font, but fontique skips a font
        // without a `name` table and registers nothing.
        let nameless = with_table(MONO_BYTES, b"name", None);
        assert_eq!(outlines(&nameless), Some(OutlineGlyphFormat::Glyf));
        assert_eq!(
            FontSet::new(SANS_BYTES, &nameless).err(),
            Some(FontSetError::UnsupportedOutlines(MONO))
        );
    }

    #[test]
    fn the_same_family_twice_is_rejected() {
        assert_eq!(
            FontSet::new(SANS_BYTES, SANS_BYTES).err(),
            Some(FontSetError::SameFamily)
        );
    }

    #[test]
    fn the_file_names_are_those_of_the_asset_manifest() {
        let manifest = include_str!("../assets/fonts/MANIFEST.toml");
        for file in [SANS_FILE, MONO_FILE] {
            let line = alloc::format!("file = \"{file}\"\n");
            assert_eq!(manifest.matches(&line).count(), 1, "{file}");
        }
    }
}
