# Text

The library `kosmo-text` in the `framework/` workspace holds the fonts that
kosmo bundles, the interface fonts Fira Sans and Fira Mono and the math font
Fira Math, with their license files and their asset manifest; the font set
`FontSet`, which registers their bytes for the text stack parley, without
system fonts; the layout of paragraphs into lines and glyph runs of display
lists; the glyphs of formulas with their fallback, the values of the math
font's `MATH` table and the paths of stretched characters; and the glyph
cache `GlyphCache`, which holds the coverage masks that the rasterizer of
`kosmo-render` draws glyphs from. The same text in the same style gives the
same glyphs, the same lines and the same pixels on every run and every host,
and the tests pin them as text and as pixel goldens.

The shell of `kosmo-ui` fetches the three fonts through the platform interface
before its first round, builds its font set from their bytes, and prepares
the glyph runs of each frame in the glyph cache before the rasterizer draws
it, as [the shell](runtime.md#the-shell) describes; the layout pass of
each round lays text out with that font set. `kosmo-text` depends on
`kosmo-types`, `kosmo-render`, parley 0.13.0 and skrifa 0.49.0, and with the
feature `call-probes` only, on `kosmo-testkit` for its call probes, and it is
a core library on the deterministic path. The SDK facade `kosmo-sdk`
re-exports it as `kosmo_sdk::kosmo_text`. The design rules that it
follows are in the [glyphs](../../architecture.md#glyphs),
[text stack](../../architecture.md#text-stack),
[fonts](../../architecture.md#fonts),
[math font](../../architecture.md#math-font),
[numeric representation](../../architecture.md#numeric-representation) and
[determinism rules](../../architecture.md#determinism-rules) sections of the
architecture.

## Using it

`FontSet::new` takes the bytes of the three fonts. `FontSet::layout` lays a
paragraph out, `Paragraph::run` makes a glyph command of it,
`FontSet::prepare` fills the coverage masks of a display list, and
`FontSet::glyphs` hands them to the rasterizer. This is an example of the
crate documentation, which `cargo test` runs: it lays out `1 + 2 = 3` in Fira
Sans at 16 pixels per em and draws it in black.

```rust
use kosmo_render::{
    Color, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_text::{FontSet, SANS, TextStyle};
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point};

let sans = include_bytes!("../assets/fonts/firasans/FiraSans-Regular.ttf");
let mono = include_bytes!("../assets/fonts/firamono/FiraMono-Regular.ttf");
let math = include_bytes!("../assets/fonts/firamath/FiraMath-Regular.otf");
let mut set = FontSet::new(sans, mono, math).unwrap();
let style = TextStyle::new(SANS, Fx::from_units(16 * 64)).unwrap();
let paragraph = set.layout("1 + 2 = 3", style, None).unwrap();
assert_eq!(paragraph.lines().len(), 1);
let run = paragraph.run(Point::default(), Color::opaque(0, 0, 0)).unwrap();
let mut builder = ListBuilder::new();
builder.push(run).unwrap();
let list = builder.finish().unwrap();

let mut rasterizer = VelloRasterizer::new();
set.prepare(&list, &mut rasterizer).unwrap();
let desc = BufferDesc::new(80, 20, 320, PixelFormat::Rgba8Premul).unwrap();
let mut target = RenderTarget::new(desc).unwrap();
let whole = target.whole();
rasterizer
    .render(&list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
    .unwrap();
assert!(target.bytes().chunks(4).any(|pixel| pixel == [0, 0, 0, 255]));
```

The paths of `include_bytes!` are relative to `framework/text/src/lib.rs`.
Code in another crate of `framework/` takes the files of the same asset
directory; a backend gets them from whoever builds it, as the
[fonts](../../architecture.md#fonts) rules state.

## The fonts and the asset manifest

The asset directory `framework/text/assets/fonts/` holds each font in a
directory of its own beside its original license file:

| File | Font | Role |
| --- | --- | --- |
| `firasans/FiraSans-Regular.ttf` | Fira Sans 4.203 | The proportional interface font, for labels, results and the status area |
| `firamono/FiraMono-Regular.ttf` | Fira Mono 3.206 | The monospaced font, for a formula that is too large to be edited in two dimensions and for aligned columns of numbers |
| `firamath/FiraMath-Regular.otf` | Fira Math 0.3.4 | The math font, for the characters, the stretched glyphs and the constants of formulas |

The interface fonts are the static Regular styles from google/fonts at commit
`29b4ec6`, and the math font is the file of the release `v0.3.4` of
firamath/firamath. All are copied byte for byte, without subsetting, and
distributed under the SIL Open Font License 1.1 with their license files,
each stored as `OFL.txt`; the crate's license is `MIT AND OFL-1.1`. No
license file reserves a font name. The asset manifest `MANIFEST.toml` records
for each font its file, its size, its SHA-256 digest, its source and upstream
commit, its version, its role, its license, the path, digest and source of
its license file and the font names that this file reserves. The goldens step
of `cargo xtask check` compares the directory with the manifest and rejects a
changed or missing file, a file that the manifest does not list and a font
file outside the directory, as [the font
assets](../../../CONTRIBUTING.md#the-font-assets) describes. There is no CJK
font; adding, removing or replacing a font is a design change.

`SANS_FILE`, `MONO_FILE` and `MATH_FILE` are the files of the fonts in the
manifest, such as `"firasans/FiraSans-Regular.ttf"`, which name them as
resources of the platform interface. `SANS_BYTES`, `MONO_BYTES` and
`MATH_BYTES` are the bytes of the three files, which the crate embeds with
`include_bytes!` when it is compiled, for a program or test driver outside
`framework/` that builds the resource table of a backend: such a crate
cannot embed the files itself, since the literal path of `include_bytes!`
stays inside its own workspace.

## The font set

`FontSet::new(sans, mono, math)` copies the bytes of Fira Sans, Fira Mono and
Fira Math and registers only them with parley's font collection, fontique, in
a collection with system fonts off, without generic families and without
fallback. Paragraphs are laid out in the two interface fonts alone; formulas
take their glyphs from [the math font](#the-math-font). `SANS`, `MONO` and
`MATH` are the `FontId`s of the three fonts, 0, 1 and 2, and
`FontSet::family_name` gives their family names, `Fira Sans`, `Fira Mono` and
`Fira Math`. `FontSet::new` refuses bytes with a `FontSetError`:

| Error | When |
| --- | --- |
| `UnsupportedOutlines(font)` | The bytes of `font` are not one font with TrueType or CFF outlines: not a font file, a collection of fonts, outlines that skrifa takes from another table than `glyf` or `CFF `, such as `CFF2`, no outlines, as in a font with bitmaps only, 0 units per em, a glyph without an advance width, as when the `hmtx` table is cut, a character map that its table, `cmap` or `DMAP`, or the file does not hold whole, no glyph for any character, or not registered as one font by fontique, which skips a font without a `name` table |
| `SameFamily` | Two of the fonts belong to the same family |
| `NoMathTable(font)` | The font given as the math font has no `MATH` table that can be read whole, as [the math font](#the-math-font) describes, or no `sxHeight` above 0 in its `OS/2` table |

The font set does not check which fonts the bytes are, nor does it take
digests: the asset manifest and the tests of whoever builds a font set keep
its bytes those of the bundled files.

## The math font

`FontSet::math` gives a `MathFont`, which has the glyphs of formulas and the
values by which they are placed and stretched. This example of its
documentation finds an italic x, a letter that Fira Math lacks and Fira Sans
has, a character that no bundled font has, and the glyphs of a parenthesis
for greater heights:

```rust
let math = set.math();
assert_eq!(math.constants().axis_height, 280);
let x = math.glyph('\u{1d465}', 0);
assert_eq!((x.font, x.missing), (MATH, false));
assert_eq!(math.glyph('\u{108}', 0).font, SANS);
assert!(math.glyph('\u{4e2d}', 0).missing);
let parenthesis = math.glyph('(', 0);
assert_eq!(math.variants(parenthesis).len(), 16);
assert_eq!(math.assembly(parenthesis).len(), 3);
```

- `glyph(c, level)` takes the glyph of a character from Fira Math, then from
  Fira Sans, and is otherwise the glyph `.notdef` of Fira Math with the mark
  `missing`. It asks neither Fira Mono nor a font of the system, and the
  answer does not depend on what was asked before or on the order in which
  the fonts were registered. The levels 1 and 2 are those of a script and of
  a script in a script, for which the feature `ssty` of a font may have other
  glyphs; in Fira Math only the primes do. The 162 characters that formulas
  can contain,
  [`framework/text/tests/data/math-characters.tsv`](../../../framework/text/tests/data/math-characters.tsv),
  are all in Fira Math.
- `advance` is the advance width of a glyph, and `units_per_em` the design
  units that make the size of its font, 1,000 for both fonts. `constants` has
  the 56 constants of the `MATH` table, by the names of the OpenType
  specification, `x_height` the height of the letter x and
  `min_connector_overlap` the least overlap of two parts. Every value is in
  design units, except the three constants that are percentages.
- `italics_correction` and `kern` are 0 for a glyph without one. Fira Math has
  244 italic corrections and no kerns.
- `variants` has the glyphs of a character that stretches upwards, from the
  lowest, each with its height, and `assembly` the parts that make it as high
  as is wanted, from the bottom.
- `ink(glyph, size)` is the smallest rectangle around the control points of a
  glyph's outline at a size, an `Fx`, with the origin of the glyph at (0, 0)
  and `y` growing down. It is empty for a glyph that draws nothing.
- `assembly_path(pieces, size)` is the path of a stretched character, to be
  filled once with `Command::FillPath`. A `GlyphPiece` is a part in its place:
  the glyph, its origin, and the two heights between which it is drawn. Each
  outline is cut at both and closed there by straight edges, with integers
  alone. The parts of an assembly overlap; two pieces that share a height
  within their overlap meet there without a gap, and nothing is covered
  twice, whereas parts drawn one over the other would be darker at the edges
  of their overlap. Whoever sets the formula chooses the parts, their places
  and the heights.

`FontSet::new` reads the values once, and the outlines are read when `ink` or
`assembly_path` needs them. A glyph whose outline cannot be read counts there
as one that draws nothing, so a `MathFont` never fails.

A character that a font maps to its glyph 0, or to a glyph that it does not
have, is not in that font. `FontSet::new` refuses a `MATH` table:

- whose version is not 1.0;
- with an offset out of the table;
- with a list that is not what the table states: of fewer entries than its
  count, which read-fonts, the library that reads the fonts, takes for an
  empty list, or whose coverage does not have one glyph for each entry, in
  order;
- with heights of a kern that descend;
- with a variant or a part that is no glyph of the font;
- whose lists have more than 262,144 entries, where a list that glyphs share
  counts for each of them. Fira Math has about 1,000. Without this limit, a
  table of a few hundred kilobytes could state more than fits in the memory.

The feature `ssty` is read by the same rules, with a limit of its own and from
a `GSUB` table of the major version 1, but a feature that breaks one is not
refused: every level then has the glyph of level 0. What nothing uses is not
read, and errors in it are not noticed: the places of accents
(`MathTopAccentAttachment`), the extended shapes (`ExtendedShapeCoverage`), the
constructions to a width (`HorizGlyphConstruction`), the italic correction of
an assembly and the corrections for certain sizes (the `Device` tables).

The outlines of Fira Math are CFF outlines. Unhinted, their points are
multiples of 1/64 pixel at every size, as those of TrueType outlines are, so
they enter the fixed point of `kosmo-types` unchanged.

A test compares these values with
[`framework/text/tests/data/fira-math.tsv`](../../../framework/text/tests/data/fira-math.tsv),
418 rows that another program, fontTools 4.55.0, read from the same file: the
56 constants, the least overlap, the 244 italic corrections, and the 96
variants and 21 parts of `(`, `)`, `{`, `|`, `}` and `√`, six of the 40 glyphs
of the font that stretch upwards. This program, given the path of the font,
writes the file to its standard output:

```python
import sys
from fontTools.ttLib import TTFont

font = TTFont(sys.argv[1])
math = font["MATH"].table
info, variants, cmap = math.MathGlyphInfo, math.MathVariants, font.getBestCmap()


def row(kind, value, of="", index="", glyph=None, start="", end="", extender=""):
    number = "" if glyph is None else font.getGlyphID(glyph)
    print(kind, of, index, number, glyph or "", start, end, extender, value, sep="\t")


print("kind", "of", "index", "glyph", "name", "start", "end", "extender", "value", sep="\t")
constants = math.MathConstants
for index, field in enumerate(constants.getConverters()):
    value = getattr(constants, field.name)
    row("constant", getattr(value, "Value", value), field.name, index)
row("overlap", variants.MinConnectorOverlap)
italics = info.MathItalicsCorrectionInfo
for glyph, value in zip(italics.Coverage.glyphs, italics.ItalicsCorrection):
    row("italics", value.Value, glyph=glyph)
of_glyph = dict(zip(variants.VertGlyphCoverage.glyphs, variants.VertGlyphConstruction))
for character in "(){|}√":
    construction = of_glyph[cmap[ord(character)]]
    of = f"U+{ord(character):04X}"
    for index, variant in enumerate(construction.MathGlyphVariantRecord):
        row("variant", variant.AdvanceMeasurement, of, index, variant.VariantGlyph)
    for index, part in enumerate(construction.GlyphAssembly.PartRecords):
        start, end = part.StartConnectorLength, part.EndConnectorLength
        extender = part.PartFlags & 1
        row("part", part.FullAdvance, of, index, part.glyph, start, end, extender)
```

## Layout and line breaking

`TextStyle::new(font, size)` is the style of a paragraph: `SANS` or `MONO`
at a size in pixels per em, an `Fx` from `MIN_SIZE`, 1 pixel (64 units), to
`MAX_SIZE`, 256 pixels (16,384 units). `FontSet::layout(text, style, width)`
lays the text out with parley, breaking lines at `width`, an `Fx` from 0 to
`MAX_WIDTH`, $2^{18}$ pixels, or, with `None`, only at the line breaks of
the text:

- harfrust shapes the text, with the font's kerning and ligatures, and
  lines break by the Unicode line breaking algorithm with the data of
  icu_segmenter compiled into the program. A word longer than the width
  stays whole on a line of its own, and spaces at the end of a line hang
  beyond it.
- The paragraph runs from left to right whatever its first character. Only
  the style's font is used: a character that it lacks becomes the font's
  `.notdef` glyph.
- The size and the width reach parley as exact `f32` values, its alignment
  to pixels is off, and each position and length that it gives is
  multiplied by 64 and rounded once into an `Fx` by the rounding function of
  `kosmo-types`.

The `Paragraph` has the style, its width, the advance of its longest line
without the spaces that hang at the ends of lines, its height, the line
heights of the font added together, and its lines from the top, in the
coordinates of the paragraph, whose top-left corner is (0, 0). A `Line` has
the byte range of the text that it holds, with the spaces and the line break
at its end, its baseline from the top of the paragraph and its glyphs in
visual order, each a glyph identifier and an origin on the baseline. The
example of line breaking of the crate documentation, after it builds the font
set as above, breaks a sentence at 160 pixels:

```rust
let style = TextStyle::new(SANS, Fx::from_units(16 * 64)).unwrap();
let text = "The result is 1/3 and the error is 0";
let paragraph = set.layout(text, style, Some(Fx::from_units(160 * 64))).unwrap();
let lines: Vec<&str> = paragraph.lines().iter().map(|line| &text[line.text()]).collect();
assert_eq!(lines, ["The result is 1/3 and ", "the error is 0"]);
```

`Paragraph::run(origin, color)` makes the glyphs of every line one
`Command::Glyphs` of a display list, in the paragraph's font and size and in
`color`, each origin moved by `origin`. `TextError` reports a font other
than the two interface fonts (`UnknownFont`), a size or a width out of range
(`SizeOutOfRange`, `WidthOutOfRange`) and a position, or an origin moved by
`run`, that does not fit in an `Fx` (`OutOfRange`).

With the feature `call-probes`, which only the command line turns on,
`FontSet::layout_counts` gives how often the font set shaped text and how
often it broke a paragraph into lines, as `LayoutCounts`, so that a test can
see what a frame lays out again. Each call of `layout`, and of `caret_x` for
the place of a caret, counts one of each, whether the text was laid out
before or not; a call that is refused before it shapes counts none, and
neither do the glyphs of the math font, which are not shaped.
`Shell::layout_counts` of `kosmo-ui` gives the counts of the shell's font
set, as [the shell](runtime.md#the-shell) describes.

## The glyph cache

Each font set holds a `GlyphCache` for its three fonts, built with the set and
dropped with it. Its key is the `GlyphKey` of `kosmo-render`: the font, the
size, the glyph identifier and the horizontal step of 0, 1/4, 1/2 or 3/4
pixel at which the rasterizer places the glyph. The `FontId` of a key stands
for the bytes of that font in this font set alone; a font set built from
other bytes starts with an empty cache of its own.

The cache holds at most `MAX_GLYPH_ENTRIES`, 4,096, entries, each step of a
glyph an entry of its own, and at most `MAX_GLYPH_BYTES`, 4 MiB (4,194,304
bytes), of coverage values, one byte for each pixel of a mask, the widths
times the heights of its masks added together. It counts its entries and
bytes itself, without the statistics of the global allocator.

A test measures what formulas take of it. The 24 formulas of
[`framework/text/tests/data/formulas.tsv`](../../../framework/text/tests/data/formulas.tsv),
inputs and results of a calculator, stand for a screen of its history. At a
size of the body text they use that size and the sizes of the two script
levels, 72% and 58% of it but at least 8 pixels per em. This crate does not set
formulas, so the test puts the glyphs of each formula one after the other from
the left by their advance widths. Rules and characters made of parts are paths,
which take nothing of the cache:

| Body text in pixels per em | Entries | Bytes |
| --- | --- | --- |
| 12 | 103 | 5,077 |
| 15 | 103 | 7,360 |
| 16 | 100 | 8,181 |
| 18 | 100 | 9,717 |
| 20 | 102 | 12,311 |
| 24 | 101 | 16,951 |
| 30 | 102 | 25,998 |
| 32 | 101 | 29,166 |
| 36 | 101 | 37,016 |
| 48 | 103 | 63,599 |
| All ten in one cache | 1,016 | 215,376 |

Both sums are less than half of their limit, so going through all the sizes
of the text and scales of the interface evicts nothing, with as much room
again for the interface text. If a sum came to exceed half of its limit, the
limit would become the least power of two that is at least twice the sum.
Glyphs in other places take other quarter-pixel steps: with all four steps of
every glyph, the most that these formulas can take, there would be 2,320
entries of 546,511 bytes, which the cache holds as well.

`FontSet::prepare(list, rasterizer)` prepares the masks of every glyph run of
a display list, with the offsets of the groups that the run lies in, as the
next frame:

- Each preparation is a frame whose number is one greater than the last. It
  first marks every key of the list as used in the frame.
- A mask is the unhinted outline of the glyph that skrifa reads at the size,
  moved right by the step and filled through the rasterizer's
  `fill_coverage`, so dropping masks and filling them again gives the same
  bytes, and what is drawn does not depend on what the cache held before.
- When a new mask would bring the cache beyond either limit, the cache
  evicts entries that the frame does not use, in ascending order of the
  frame that last used them and then of their key, until the mask fits.
- A frame whose own masks exceed a limit is refused with
  `GlyphError::FrameTooLarge` before any mask is allocated: a frame with
  more keys than entries before any outline is read, and otherwise a frame
  whose masks exceed the bytes, counting the masks of its keys that the
  cache already holds and measuring the others from the bounds of the points
  of their outlines.

`prepare` returns a `Prepared` with the keys of the list, the masks that it
filled and the entries that it evicted. Its other errors are `UnknownFont`
and `SizeOutOfRange` for a run that the set cannot have laid out,
`NoOutline` for a glyph without an outline, `OutOfRange` for an origin or a
point that does not fit in an `Fx` or a mask larger than a buffer, and
`Render` for an error of the rasterizer; after any error the cache is as it
was. `FontSet::glyphs` gives the cache, read only, as the `GlyphCoverage` of
the list for `Rasterizer::render`; a glyph whose mask it does not hold is a
missing glyph there. `FontSet::clear_glyphs` drops every entry and keeps
the number of the frame; the shell calls it when [the font sizes
change](runtime.md#what-is-kept-between-rounds). `entries`, `bytes`,
`most_entries`, `most_bytes`, `frame` and `contains` read the state of the cache.

## The coverage of the interface strings

The interface strings are listed in
[`framework/text/tests/data/interface-strings.txt`](../../../framework/text/tests/data/interface-strings.txt),
grouped by the bundled font that shows them: the characters that the
interface may use, by Unicode block, and the strings that it shows. The
comments at the start of the file describe its format. The test
`tests/coverage.rs` of `kosmo-text` reads both interface fonts from the asset
directory and checks, with skrifa's character map, that the font of each
group maps every character of the strings of that group. If a font lacks a
character, the test fails and lists every missing character with its
string, its font and its code point, such as
`firasans/FiraSans-Regular.ttf: hole: U+25A1 '□'`.

| Group | Fira Sans | Fira Mono |
| --- | --- | --- |
| `ascii` | U+0020 to U+007E | U+0020 to U+007E |
| `latin-1` | U+00A0 to U+00FF | U+00A0 to U+00FF |
| `greek` | U+0391 to U+03A9 without U+03A2, and U+03B1 to U+03C9 | The same |
| `operators-and-arrows` | `−∕√∞∑∫∂∆≈≠≤≥⋅←↑→↓` | `−∕√∞∑∫∂≈≠≤≥←↑→↓` |

The Fira Sans group also holds the names of the kinds of errors that a job
reports, the annotation of a stale result, the reasons why the calculator
refuses an edit, and the lifecycle states of an application with the stop and
switch entries of the graphical shell, whose wording the planned crate
`kosmo-shell` fixes. The Fira Sans group holds 257
distinct characters and the Fira Mono group 255. The test also fails when the
group of a font lacks one of the four strings by Unicode block or holds fewer
distinct characters than these, so one of the four strings that is removed or
cut short is reported. The other strings of the Fira Sans group hold only
characters of its `ascii` and `latin-1` strings, so removing one of them, or
cutting it short, is not reported.

A change that adds a string to the interface, or a character to a string,
also adds the string to the group of the font that shows it in this file,
in the same change. The [texts about
functions](localization.md#texts-about-functions) are not listed one by one: a unit
test of `kosmo-ui` checks that they use only characters of the `ascii` and `latin-1`
strings. Text has no fallback, so a character that the font
lacks would be drawn as the font's `.notdef` glyph. Fira Sans has no `□`
(U+25A1), so no interface string contains `□`; the formula editing control
draws its own mark for each hole, never
the glyph of U+25A1. Fira Mono has no `∆` (U+2206) and no `⋅` (U+22C5), so
monospaced strings do not use them. A string that needs a character that
its font lacks is worded without that character. Adding or replacing a font
is a design change.

## Pixel goldens

The 14 pixel goldens of `kosmo-text` are in `framework/text/tests/golden/`,
one for each string whose glyphs `tests/shaping.rs` pins and one for the
characters of formulas:

| Golden | Content |
| --- | --- |
| `text-ascii` | ASCII letters and punctuation |
| `text-digits` | Digits and ASCII operators |
| `text-kerning-ligatures` | Kerned pairs and the ligatures `fi`, `ffi` and `fl` |
| `text-operators` | The operators of the calculator, such as `−`, `×`, `÷` and `±` |
| `text-math-values` | Values with `√`, `≈`, `π`, `∞` and superscripts |
| `text-math-symbols` | Relations, sums, integrals, arrows and the division slash |
| `text-greek` | Greek letters |
| `text-combining` | Letters with combining marks beside precomposed ones |
| `mono-input` | One-line input in Fira Mono |
| `mono-operators` | Operators in Fira Mono |
| `mono-combining` | Combining marks in Fira Mono |
| `text-steps` | `Aa1` at each of the four steps |
| `text-sizes` | `Aa1` at 12, 24 and 32 pixels per em |
| `math-characters` | The 162 characters of formulas in Fira Math, and below them `(`, `)`, `{`, `}`, `\|` and `√` stretched to about 100 pixels |

Each string is laid out at 16 pixels per em unless the table says
otherwise, without a width, prepared through `FontSet::prepare` and drawn by
`VelloRasterizer` in opaque black, `#000000ff`, on transparent black, into
a tightly packed `Rgba8Premul` canvas of its layout box rounded outwards to
whole pixels with a margin of 2 pixels on each side; `text-steps` and
`text-sizes` stack one paragraph for each step or size from the top. The
characters of formulas are drawn in the same way at 16 pixels per em, in the
order of `math-characters.tsv`, 18 in each line of a grid of cells of 20
pixels, and each stretched character is filled as one path. The files are
encoded as those of [rendering](rendering.md#pixel-goldens) are
and listed in `MANIFEST`, and a test compares each drawing with its file
byte for byte, without tolerance. The glyphs of the strings are pinned as
the text form of their display lists, and the 9 cases of line breaking of
`tests/line_breaking.rs` are pinned as the text of their lines, without
goldens.

These commands, from the repository root, write the goldens of every
crate with goldens, `kosmo-render`, `kosmo-text`, `kosmo-ui`,
`kosmo-controls` and `kosmo-math-controls`, and their manifests again, and
draw them again into `framework/target/golden/<package>/` and compare each
digest with `MANIFEST`, changing no tracked file:

```sh
cargo xtask golden
cargo xtask golden --verify
```

Goldens are written only by `cargo xtask golden`, the check on GitHub-hosted
runners is authoritative, and both commands, like `cargo xtask check`, fail
first when the environment variable `ICU4X_DATA_DIR` is set, since it
changes the Unicode data of line breaking, as [golden images and
determinism](../../../CONTRIBUTING.md#golden-images-and-determinism) states.

## Determinism and the platform boundary

`kosmo-text` is a core library with `#![forbid(unsafe_code)]`, `no_std`
with `alloc`. It takes the fonts only as bytes, reads no files and does not
depend on `kosmo-platform`, and its `src/` uses none of the interfaces that
the [platform boundary](../../architecture.md#platform-boundary) forbids,
which the layout step of `cargo xtask check` checks. Clippy rejects the hash
containers and the floating-point methods that [the determinism
lints](../../../CONTRIBUTING.md#the-determinism-lints) list in all its
targets, as in every crate of the product workspaces, and since the layout
table marks it as a crate of the deterministic path, the layout step rejects
any attribute in it that turns these lints off. The glyph cache keeps its
entries in ordered containers. parley and skrifa are built without
their default features and without `std`, with `libm`, so parley's system
font back end `system` is not built and the transcendental functions inside
them come from the same `libm` as those of `kosmo-render`. The deps step
compares their features with the allow entries of `kosmo-text` and the
allowlist of `framework/`, so a change that turns on `std` or `system`
fails until those entries record it. A test lays the strings out, chooses the
glyphs of the characters of formulas and fills the masks of 40 glyphs of the
math font at 30 sizes again in a process of its own and compares the results
with those of the first process, which covers the hash containers inside the
text stack.

## Limits

- Paragraphs have no font fallback and no bidirectional text: a paragraph
  runs from left to right in one font, and a character that the font lacks is
  drawn as its `.notdef` glyph. Neither interface font has right-to-left
  letters; Fira Sans maps only the right-to-left mark U+200F, which shaping
  draws as a glyph without advance, and parley still orders a run of
  right-to-left characters by the Unicode bidirectional algorithm.
- parley's feature `complex-scripts`, which adds dictionary-based line
  breaking for scripts written without spaces between words, such as Thai
  or Chinese, is off; no bundled font has those scripts.
- Paragraphs are set in the two interface fonts only, at sizes from 1 to
  256 pixels per em. The math font gives the glyphs and the measures with which
  the [result view](controls.md#the-result-view) and the [read-only formula
  control](controls.md#the-read-only-formula-control) set formulas.
- Glyphs are not hinted; vertically a glyph has one position, and
  horizontally four steps.
- parley's hit testing is not offered yet, and of its caret geometry only
  the horizontal place of a caret in a single line, `caret_x`; the rest comes
  with the controls that use it.
- Rounds lay text out and draw it with the shell's font set. A frame that
  a driver hands straight to the shell's presentation, with text laid out
  by a font set of its own, matches the shell's glyph cache only when that
  font set holds the same three fonts in the same places, as the
  [limits](runtime.md#limits) of the framework runtime state.
- Each font set holds a copy of the three fonts, 811,432 bytes, besides its
  glyph cache and what it reads of the math font and of Fira Sans, its
  fallback; the time of layout and of filling masks has not been measured.

## Requirements

The tests are in `framework/text`: the unit tests in the `tests` modules
under `src/` (named here with their module, such as `fonts::tests::…`), the
integration tests in `tests/` (named with their file), which share the
strings, the cases of line breaking and the helpers in `tests/support/`, and
the examples of the crate documentation; those of the checks are in
`xtask`, and those of the shell are in `framework/ui` and
`framework/backend-headless`, as [the framework
runtime](runtime.md#requirements) lists them.

1. The font set has only the three bundled families, whatever the order in
   which they are registered, takes fonts with TrueType and with CFF
   outlines, refuses bytes that are not one such font, a font without
   advance widths, without characters or without a `name` table, one with a
   character map that the file does not hold whole and the same family twice,
   its file names are those of the asset manifest, and the bytes that the
   crate embeds are the three fonts.
   Tests:
   `fonts::tests::`
   `the_font_set_has_only_the_three_bundled_families`,
   `fonts_with_true_type_and_with_cff_outlines_are_taken`,
   `bytes_that_are_not_one_font_with_outlines_name_their_font`,
   `cff2_outlines_bitmaps_alone_and_collections_are_refused_by_font`,
   `a_font_without_advance_widths_or_without_characters_is_refused`,
   `a_font_without_a_name_table_is_not_registered`,
   `the_same_family_twice_is_rejected`,
   `the_order_of_registration_changes_nothing`,
   `the_file_names_are_those_of_the_asset_manifest`;
   `math::tests::a_character_map_that_is_cut_is_refused`; the example of
   `SANS_BYTES`.
2. Each of the 13 strings shapes into its pinned glyphs: ASCII, digits and
   operators, kerning and ligatures, the operators of the calculator,
   mathematical values and symbols, Greek letters, combining characters in
   both interface fonts, monospaced input and operators, the four steps and
   three sizes. Tests: `tests/shaping.rs`: `ascii_letters_and_punctuation`,
   `digits_and_ascii_operators`, `kerning_and_ligatures`,
   `operators_of_the_calculator`, `mathematical_values`,
   `mathematical_symbols`, `greek_letters`, `combining_characters`,
   `monospaced_input`, `monospaced_operators`,
   `monospaced_combining_characters`, `the_four_quarter_pixel_steps`,
   `three_sizes`, `every_string_is_pinned`.
3. Layout runs from left to right, places the first glyph at each step,
   shapes a combining acute accent as the precomposed letter, spaces
   monospaced glyphs 9.6 pixels apart, takes sizes between whole pixels
   exactly, and makes runs of the glyphs of every line in order with the
   font, size and color of the call, refusing one moved beyond the fixed
   point. Tests: `tests/shaping.rs`:
   `a_paragraph_runs_left_to_right_whatever_its_first_character`,
   `the_first_glyph_lies_at_each_step`,
   `a_combining_acute_accent_shapes_as_the_precomposed_letter`,
   `monospaced_glyphs_lie_9_6_pixels_apart`,
   `a_size_between_whole_pixels_reaches_parley_exactly`,
   `a_run_holds_the_glyphs_of_every_line_in_order`,
   `a_run_has_the_font_size_and_color_of_its_call`,
   `a_run_moved_beyond_the_fixed_point_is_refused`;
   `layout::tests::sizes_and_widths_reach_parley_exactly`.
4. The 9 cases of line breaking give their pinned lines: a break at a
   space, a line feed, a word longer than the width, a minus sign kept with
   its number, a no-break space, a combining mark kept with its letter,
   hanging spaces, no width and a fraction in Fira Mono; lines lie one line
   height apart, and widths outside 0 to `MAX_WIDTH` are refused. Tests:
   `tests/line_breaking.rs`: `a_line_breaks_at_a_space`,
   `a_line_feed_breaks_the_line`, `a_word_longer_than_the_width_stays_whole`,
   `a_minus_sign_stays_with_its_number`, `a_no_break_space_does_not_break`,
   `a_combining_mark_stays_with_its_letter`,
   `spaces_at_the_end_of_a_line_hang`, `without_a_width_the_text_is_one_line`,
   `a_fraction_does_not_break_after_its_slash`, `every_case_is_pinned`,
   `a_word_longer_than_the_width_overflows_it`,
   `lines_lie_one_line_height_apart`,
   `widths_outside_0_to_the_largest_are_refused`.
5. Each of the 13 strings, on a canvas of its layout box, and the characters
   of formulas with the stretched ones, on a canvas of a box of 360 by 290
   pixels, match their pixel golden byte for byte. A margin of 2 pixels around
   the box holds every glyph, so the canvas of the formulas is 364 by 294
   pixels, and a drawing one byte off or of another canvas fails. Tests:
   `tests/golden.rs`: the 13 tests
   `ascii_letters_and_punctuation_match_their_golden` to
   `three_sizes_match_their_golden`,
   `the_characters_of_formulas_match_their_golden`,
   `each_golden_is_its_layout_box_rounded_outwards_with_a_margin`,
   `the_margin_holds_every_glyph_of_each_golden`,
   `a_golden_file_one_byte_off_its_drawing_fails`,
   `a_drawing_of_another_canvas_or_length_fails_with_both`,
   `the_helper_of_the_comparisons_fails_without_a_string`.
6. One font set lays the same text out alike twice, chooses the same glyphs
   for the characters of formulas and fills the same masks of 40 of them at
   30 sizes, and so does another process. Tests:
   `tests/determinism.rs`:
   `one_font_set_lays_the_same_text_out_alike_twice`,
   `this_process_writes_its_layout`,
   `another_process_lays_the_same_text_out_alike`.
7. The glyph cache holds 4,096 entries and 4 MiB; a new key evicts exactly
   the key that the frame does not use, by the frame that last used it and
   then by key, for entries and for bytes; a frame at the capacity evicts
   nothing, and one beyond it is refused before its masks are allocated or
   filled; a drawing rebuilt after evictions and after clearing has the
   same pixels. The formulas of a screen take less than half of it at all
   ten sizes of the body text together. Tests: `tests/math_cache.rs`:
   `the_formulas_of_a_screen_at_every_size_take_less_than_half_of_the_cache`,
   `a_frame_of_all_entries_is_drawn_and_one_glyph_more_is_refused`;
   `cache::tests::`
   `the_capacity_is_4096_entries_and_4_mib`,
   `a_new_key_evicts_the_one_key_that_the_frame_does_not_use`,
   `entries_are_evicted_by_the_frame_that_last_used_them_and_then_by_key`,
   `an_older_frame_goes_first_whatever_its_key`,
   `the_order_matches_the_entries_after_clearing`,
   `bytes_beyond_the_capacity_evict_too`,
   `held_masks_count_towards_a_frame_beyond_the_bytes`,
   `a_frame_at_the_capacity_evicts_nothing`,
   `a_mask_that_fills_the_bytes_exactly_evicts_nothing`,
   `a_frame_beyond_the_capacity_is_refused_before_filling`,
   `a_frame_beyond_the_capacity_is_refused_before_its_masks_are_allocated`,
   `masks_are_measured_from_the_bounds_of_their_points`,
   `a_cubic_curve_is_drawn_and_measured_by_all_its_points`,
   `a_drawing_rebuilt_after_evictions_has_the_same_pixels`,
   `clearing_keeps_the_number_of_the_frame`.
8. Keys take the steps of origins with the offsets of their groups; masks
   are the unhinted outlines at each step and at sizes between whole pixels;
   sizes and fonts outside the set, an error of a key and a mask that the
   rasterizer cannot fill leave the cache as it was. Tests:
   `cache::tests::`
   `keys_take_the_steps_of_origins_with_the_offsets_of_their_groups`,
   `keys_take_the_offsets_of_nested_groups_until_each_pops`,
   `masks_are_the_unhinted_outlines_at_each_step`,
   `a_mask_between_whole_pixels_is_drawn_at_its_exact_size`,
   `sizes_and_fonts_outside_the_set_are_refused`,
   `an_error_of_a_key_comes_before_any_fill_and_before_the_bytes`,
   `a_mask_that_the_rasterizer_cannot_fill_leaves_the_cache_as_it_was`.
9. The interface fonts cover every interface string, and the group of each
   font holds the four strings by Unicode block and at least 257 distinct
   characters for Fira Sans and 255 for Fira Mono; a hole `□` in a string
   of Fira Sans fails the check, which lists every missing character once
   for each string; the file's format groups strings by font, reads
   escapes and rejects what it does not define. No glyph of these fonts that has
   an advance reaches half an em beyond it. Tests: `tests/coverage.rs`:
   `the_bundled_fonts_cover_every_interface_string`,
   `a_hole_in_the_proportional_font_fails_the_check`,
   `the_check_lists_every_missing_character_once_for_each_string`,
   `the_format_groups_strings_by_font_and_reads_escapes`,
   `the_format_rejects_what_it_does_not_define`,
   `no_glyph_reaches_half_an_em_beyond_its_advance`.
10. The goldens step passes the fonts of this repository, which are those
    of their upstream sources, takes the fonts and their number from the
    manifest alone, and reports a font changed by one byte, a changed or
    missing license file, a font that the manifest does not list, a reserved
    name that only one of the manifest and the license file has and a font
    outside the asset directory, among other problems. Tests in `xtask`:
    `assets::tests::`
    `the_font_assets_of_this_repository_pass`,
    `the_manifest_of_this_repository_lists_the_unmodified_fonts_of_their_sources`,
    `a_third_font_that_the_manifest_lists_passes`,
    `each_bundled_font_changed_by_one_byte_is_reported_with_both_digests`,
    `a_changed_license_file_is_reported`,
    `a_listed_file_that_is_missing_is_reported`,
    `a_file_that_the_manifest_does_not_list_is_reported`,
    `reserved_names_are_those_of_the_copyright_notice`,
    `a_font_outside_the_asset_directory_is_reported`, and the other tests
    of `xtask/src/assets/tests.rs`.
11. The deps step reports parley's default features, which turn on its
    system font back end, against the allow entry of `kosmo-text`, and
    `cargo xtask check` and `cargo xtask golden` fail first when
    `ICU4X_DATA_DIR` is set. Tests in `xtask`:
    `deps::tests::the_allow_entry_detects_system_font_discovery_turned_on_for_the_text_stack`,
    `tests::check_and_golden_fail_first_when_icu_data_is_set`.
12. Replaceable editing and shaping seams — `TextBuffer` (default
    `StringBuffer`), `GraphemeSegmenter` (default `IcuGraphemeSegmenter` over
    `icu_segmenter = "=2.3.0"` using compiled UAX #29 data), and `TextShaper`
    (default `impl TextShaper for FontSet`, owning both shaping and line
    breaking through `shape_paragraph(text, style, max_width)`, with
    single-line `TextInput` passing `max_width = None`) — work
    deterministically across multi-byte, combining-mark, ZWJ emoji,
    regional-indicator flag, and math corpora, and support custom injected
    implementations. Tests: `kosmo-text` unit tests in
    `framework/text/src/seams.rs`, `framework/text/tests/text_seams.rs`, and
    `framework/ui/tests/text_model.rs`.
13. The constants, the least overlap, the italic corrections, the variants
    and the parts of the math font are those that another program exported,
    in the same order; a table that is cut, has an offset out of it, a list
    that is not what it states, a glyph that the font does not have or too
    many entries, or is of another version, and a font without the table or
    without the height of the letter x, are refused as the math font; a table
    cut at any length is refused or gives the values of the whole table; and
    the kerns, which the bundled font does not have, are those of the corner
    and the height.
    Tests: `tests/math_font.rs`:
    `the_values_of_the_math_table_are_those_that_another_program_exports`;
    `math::tests::`
    `a_cut_table_a_wrong_offset_and_another_version_are_refused`,
    `a_font_without_a_math_table_or_an_x_height_is_refused`,
    `a_table_cut_at_any_length_is_refused_or_read_whole`,
    `the_tables_of_a_font_set_name_glyphs_of_their_font`,
    `a_list_that_is_not_what_its_table_states_is_an_error`,
    `a_list_that_glyphs_share_counts_for_each_of_them`,
    `every_constant_is_read_from_its_place`,
    `kerns_are_those_of_the_corner_and_the_height`.
14. Every one of the 162 characters of formulas is in the math font; a
    character comes from it, then from Fira Sans, and is otherwise marked as
    missing, for each order in which the fonts are registered and in another
    process; a character mapped to glyph 0 or to a glyph that the font does
    not have is not in it; the glyphs of the script levels are those of the
    feature `ssty`, read whole or not at all; and a glyph has the values of
    its own font. Tests:
    `tests/math_font.rs`:
    `every_character_of_formulas_is_in_the_math_font`,
    `a_character_is_taken_from_the_math_font_then_from_the_sans_font`;
    `tests/determinism.rs`: `another_process_lays_the_same_text_out_alike`;
    `math::tests::`
    `the_order_of_registration_changes_no_glyph`,
    `the_glyphs_and_their_advances_are_those_of_the_character_maps`,
    `a_character_mapped_to_glyph_0_or_beyond_the_glyphs_is_not_in_the_font`,
    `the_values_of_a_glyph_are_those_of_its_font`,
    `script_glyphs_are_those_of_the_feature_by_the_kind_of_its_lookups`,
    `script_glyphs_are_glyphs_of_the_font_within_the_limit`,
    `a_list_of_the_feature_with_fewer_entries_than_its_count_is_an_error`,
    `a_script_level_gives_the_glyph_of_the_feature`.
15. Every coordinate of the outlines of 40 glyphs of formulas at 30 sizes is
    a multiple of 1/64 pixel and enters the fixed point unchanged, and the
    glyphs are drawn at each of these sizes with the same pixels each time.
    Tests: `tests/math_font.rs`:
    `every_coordinate_of_an_outline_is_a_whole_number_of_units`,
    `the_glyphs_are_set_and_drawn_at_every_size`.
16. The ink of a glyph is the box of the control points of its outline, and
    empty for a glyph without one and at a size that the font set does not
    draw. An outline is cut at a height with integers alone, a curve where it
    crosses the height, and what only touches the height from the other side
    is left out, a part of a contour or all of it. The pieces of a stretched
    bar have the pixels of one rectangle, those of the six stretched
    characters meet without a seam, and a piece without an outline, or with
    one that cannot be read to its end, adds nothing. Tests: `tests/math_font.rs`:
    `the_ink_of_a_glyph_is_the_box_of_its_points`,
    `a_bar_of_several_pieces_has_the_pixels_of_one_rectangle`,
    `the_pieces_of_a_stretched_character_meet_without_a_seam`,
    `a_piece_without_an_outline_adds_nothing`;
    `math::tests::a_glyph_whose_outline_breaks_off_draws_nothing`;
    `math::outline::tests::`
    `a_triangle_is_cut_by_a_straight_edge`,
    `the_ends_of_a_tall_edge_lie_at_the_height`,
    `a_segment_that_ends_at_the_height_leaves_no_empty_part`,
    `a_curve_that_crosses_the_height_twice_is_cut_in_three`,
    `a_cubic_curve_is_cut_at_its_parameter`,
    `a_polynomial_changes_its_sign_where_bisection_finds_it`,
    `a_contour_with_nothing_on_the_side_is_dropped`,
    `bounds_and_moves_are_those_of_the_points`,
    `a_glyph_cut_at_a_pixel_edge_has_the_pixels_of_the_whole_glyph`.
17. With the feature `call-probes`, a font set counts one shaping and one
    line breaking for each call of `layout` and of `caret_x`, and none for a
    call that is refused first, for the glyphs of formulas or for drawing;
    the shell gives the counts of its font set. Tests:
    `tests/layout_counts.rs`:
    `a_paragraph_is_shaped_and_broken_once_for_each_call`,
    `a_caret_is_shaped_and_broken_once_for_each_call`,
    `an_early_error_and_the_glyphs_of_formulas_count_nothing`;
    `the_shell_gives_the_layout_counts_of_its_font_set` in
    `framework/ui/tests/frame_clock.rs`.

These commands, from the repository root, run the tests of the text crate,
those of its counts among them, draw its goldens again and compare their
digests, and run the repository checks:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-text
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-text \
    --features kosmo-text/call-probes --test layout_counts
cargo xtask golden --verify
cargo xtask check
```
