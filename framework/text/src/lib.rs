//! Text of kosmo's framework: the fonts that kosmo bundles, the shaping and
//! line breaking of paragraphs, the glyphs of formulas with the values of the
//! math font, and the glyph cache.
//!
//! The crate holds the fonts in its asset directory `assets/fonts/`, each in
//! a directory of its own with its original license file:
//!
//! - `firasans/FiraSans-Regular.ttf`, Fira Sans 4.203, the proportional
//!   interface font for labels, results and the status area;
//! - `firamono/FiraMono-Regular.ttf`, Fira Mono 3.206, the monospaced font
//!   for a formula that is written as a line of text while it is edited and for
//!   aligned columns of numbers;
//! - `firamath/FiraMath-Regular.otf`, Fira Math 0.3.4, the math font.
//!
//! All are unmodified OFL-1.1 files, without subsetting, and keep their own
//! license. The asset manifest `assets/fonts/MANIFEST.toml` records the
//! size, the SHA-256 digest, the source, the license and the reserved names
//! of each font and the source and the digest of its license file, and the
//! goldens step of `cargo xtask check` checks that the directory holds
//! exactly the files that it lists, unmodified.
//!
//! The crate takes the fonts only as bytes, which the framework obtains
//! through the platform interface, and reads no files. [`FontSet::new`]
//! takes the bytes of the three fonts and registers only them with parley's
//! font collection, fontique, with system fonts off; it checks with skrifa
//! that each is one font with TrueType or CFF outlines. [`SANS`], [`MONO`]
//! and [`MATH`] are the fonts of the set, and [`SANS_FILE`], [`MONO_FILE`]
//! and [`MATH_FILE`] their files in the asset manifest, which name them as
//! resources of the platform interface:
//!
//! ```
//! use kosmo_text::{FontSet, MATH, MATH_FILE, MONO, MONO_FILE, SANS, SANS_FILE};
//!
//! assert_eq!(SANS_FILE, "firasans/FiraSans-Regular.ttf");
//! assert_eq!(MONO_FILE, "firamono/FiraMono-Regular.ttf");
//! assert_eq!(MATH_FILE, "firamath/FiraMath-Regular.otf");
//! let sans = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");
//! let mono = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");
//! let math = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");
//! let mut set = FontSet::new(sans, mono, math).unwrap();
//! assert_eq!(set.family_name(SANS), Some("Fira Sans"));
//! assert_eq!(set.family_name(MONO), Some("Fira Mono"));
//! assert_eq!(set.family_name(MATH), Some("Fira Math"));
//! ```
//!
//! [`SANS_BYTES`], [`MONO_BYTES`] and [`MATH_BYTES`] hold the bytes of the
//! three files, embedded when the crate is compiled, for programs and test
//! drivers outside this workspace that build the resource table of a backend.
//!
//! [`FontSet::layout`] lays out a paragraph with parley, in the
//! [`TextStyle`] of an interface font at a size in 1/64 pixel: shaped by
//! harfrust and broken into lines by the Unicode line breaking algorithm,
//! with the data of icu_segmenter compiled in, from left to right, without
//! fallback and without bidirectional text. The [`Paragraph`] holds each
//! [`Line`] with the bytes of the text that it holds, its baseline and its
//! glyphs, every position rounded once from parley's `f32` into the 26.6
//! fixed point of `kosmo-types`, and [`Paragraph::run`] makes a glyph
//! command of a display list of them:
//!
//! ```
//! use kosmo_text::{FontSet, SANS, TextStyle};
//! use kosmo_types::Fx;
//!
//! let sans = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");
//! let mono = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");
//! let math = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");
//! let mut set = FontSet::new(sans, mono, math).unwrap();
//! let style = TextStyle::new(SANS, Fx::from_units(16 * 64)).unwrap();
//! let text = "The result is 1/3 and the error is 0";
//! let paragraph = set.layout(text, style, Some(Fx::from_units(160 * 64))).unwrap();
//! let lines: Vec<&str> = paragraph.lines().iter().map(|line| &text[line.text()]).collect();
//! assert_eq!(lines, ["The result is 1/3 and ", "the error is 0"]);
//! ```
//!
//! [`FontSet::prepare`] fills the coverage masks of the glyphs of a display
//! list through the rasterizer of `kosmo-render`, from the unhinted outlines
//! that skrifa reads, into the [`GlyphCache`] of the font set, which holds
//! at most [`MAX_GLYPH_ENTRIES`] masks of [`MAX_GLYPH_BYTES`] coverage
//! values, and [`FontSet::glyphs`] hands the cache to the rasterizer as the
//! glyph coverage of the list:
//!
//! ```
//! use kosmo_render::{
//!     Color, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
//! };
//! use kosmo_text::{FontSet, SANS, TextStyle};
//! use kosmo_types::{BufferDesc, Fx, PixelFormat, Point};
//!
//! let sans = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");
//! let mono = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");
//! let math = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");
//! let mut set = FontSet::new(sans, mono, math).unwrap();
//! let style = TextStyle::new(SANS, Fx::from_units(16 * 64)).unwrap();
//! let paragraph = set.layout("1 + 2 = 3", style, None).unwrap();
//! assert_eq!(paragraph.lines().len(), 1);
//! let run = paragraph.run(Point::default(), Color::opaque(0, 0, 0)).unwrap();
//! let mut builder = ListBuilder::new();
//! builder.push(run).unwrap();
//! let list = builder.finish().unwrap();
//!
//! let mut rasterizer = VelloRasterizer::new();
//! set.prepare(&list, &mut rasterizer).unwrap();
//! let desc = BufferDesc::new(80, 20, 320, PixelFormat::Rgba8Premul).unwrap();
//! let mut target = RenderTarget::new(desc).unwrap();
//! let whole = target.whole();
//! rasterizer
//!     .render(&list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
//!     .unwrap();
//! assert!(target.bytes().chunks(4).any(|pixel| pixel == [0, 0, 0, 255]));
//! ```
//!
//! [`FontSet::math`] gives the [`MathFont`] of the set for formulas, which
//! are not laid out as paragraphs: the glyph of a character with the
//! fallback to Fira Sans, and the constants, the italic corrections, the
//! variants for greater heights and the other values of the `MATH` table
//! that typesetting uses, all read when the font set is built. It also gives
//! the box of a glyph's outline, [`MathFont::ink`], and a stretched character
//! of several parts as one path, [`MathFont::assembly_path`].
//!
//! The crate also exposes replaceable text seams: [`TextBuffer`] (with default
//! [`StringBuffer`]), [`GraphemeSegmenter`] (with default
//! [`IcuGraphemeSegmenter`] backed by `icu_segmenter` compiled UAX 29 data),
//! and [`TextShaper`] (with default [`FontSet`]), owning both shaping and line
//! breaking through [`TextShaper::shape_paragraph`].
//!
//! The crate is `no_std` with `alloc` and without unsafe code. It depends
//! on `icu_segmenter` 2.3.0, parley 0.13.0 and skrifa 0.49.0 without their
//! default features and without `std`, with `compiled_data` for
//! `icu_segmenter` and `libm` for parley and skrifa: parley's system font back
//! end `system` is not built, and the transcendental functions inside parley
//! and skrifa come from the same `libm` as those of `kosmo-render`. Only the feature
//! `call-probes`, off by default and turned on only from the command line,
//! adds a dependency that uses `std`, the test support `kosmo-testkit`: with
//! it, [`FontSet::prepare`] records the call probe `kosmo-text::prepare` and
//! [`FontSet::math`] the call probe `kosmo-text::math` for tests of call
//! relations, and `FontSet::layout_counts` gives how often the font set shaped
//! text and broke it into lines. Ordinary builds and tests compile no probe
//! code and do not depend on `kosmo-testkit`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod cache;
mod fonts;
mod layout;
mod math;
mod seams;

pub use cache::{GlyphCache, GlyphError, MAX_GLYPH_BYTES, MAX_GLYPH_ENTRIES, Prepared};
pub use fonts::{
    FontSet, FontSetError, MATH, MATH_BYTES, MATH_FILE, MONO, MONO_BYTES, MONO_FILE, SANS,
    SANS_BYTES, SANS_FILE,
};
#[cfg(feature = "call-probes")]
pub use layout::LayoutCounts;
pub use layout::{Line, MAX_SIZE, MAX_WIDTH, MIN_SIZE, Paragraph, TextError, TextStyle};
pub use math::{Corner, FontGlyph, GlyphPart, GlyphPiece, GlyphVariant, MathConstants, MathFont};
pub use seams::{
    GraphemeSegmenter, IcuGraphemeSegmenter, StringBuffer, TextBuffer, TextBufferError, TextShaper,
};
