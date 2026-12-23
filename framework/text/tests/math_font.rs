//! The math font: the values of its `MATH` table compared with a table that
//! another program exported, the characters of formulas with the fallback,
//! and the outlines and pixels of its glyphs at the sizes of formulas.
//!
//! `data/fira-math.tsv` is what fontTools read from the same font file; the
//! program is in `docs/features/framework/text.md`. `data/math-characters.tsv`
//! lists the characters that formulas are made of.

pub mod support;

use std::collections::{BTreeMap, BTreeSet};

use kosmo_render::{
    Command, Glyph, GlyphId, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_text::{FontGlyph, FontSet, GlyphPart, GlyphVariant, MATH, MathConstants, SANS};
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point, round};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use support::{BLACK, Checked, MATH_BYTES, SANS_BYTES, failed, font_set, math_glyphs, math_sizes};

/// The exported table.
const TABLE: &str = include_str!("data/fira-math.tsv");

/// The characters of formulas.
const CHARACTERS: &str = include_str!("data/math-characters.tsv");

/// A row of the exported table: its columns after the first one. An empty
/// column is 0.
struct Row {
    /// The name of a constant, or the character that stretches.
    of: &'static str,
    /// The place in the list of `of`.
    index: usize,
    glyph: FontGlyph,
    start: i32,
    end: i32,
    extender: bool,
    value: i32,
}

/// The rows of the exported table by their first column.
fn rows() -> Checked<BTreeMap<&'static str, Vec<Row>>> {
    let mut lines = TABLE.lines();
    let header = "kind\tof\tindex\tglyph\tname\tstart\tend\textender\tvalue";
    if lines.next() != Some(header) {
        return Err("another header".into());
    }
    let mut rows: BTreeMap<&str, Vec<Row>> = BTreeMap::new();
    for line in lines {
        let columns: Vec<&str> = line.split('\t').collect();
        let [kind, of, index, glyph, _, start, end, extender, value] = columns[..] else {
            return Err(format!("{line:?} has not nine columns"));
        };
        let number = |column: &str| match column {
            "" => Ok(0),
            _ => column.parse::<i32>().map_err(failed),
        };
        rows.entry(kind).or_default().push(Row {
            of,
            index: number(index)?.try_into().map_err(failed)?,
            glyph: math_glyph(number(glyph)?.try_into().map_err(failed)?),
            start: number(start)?,
            end: number(end)?,
            extender: number(extender)? == 1,
            value: number(value)?,
        });
    }
    Ok(rows)
}

/// The glyph `id` of the math font.
fn math_glyph(id: u32) -> FontGlyph {
    FontGlyph {
        font: MATH,
        id: GlyphId::new(id),
        missing: false,
    }
}

/// The character that `code`, such as `U+0041`, names.
fn character(code: &str) -> Checked<char> {
    code.strip_prefix("U+")
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .and_then(char::from_u32)
        .ok_or_else(|| format!("{code:?} names no character"))
}

/// Each constant with its name in the format of the table, in the order of
/// the table.
fn constants(of: &MathConstants) -> [(&'static str, i32); 56] {
    [
        ("ScriptPercentScaleDown", of.script_percent_scale_down),
        (
            "ScriptScriptPercentScaleDown",
            of.script_script_percent_scale_down,
        ),
        (
            "DelimitedSubFormulaMinHeight",
            of.delimited_sub_formula_min_height,
        ),
        ("DisplayOperatorMinHeight", of.display_operator_min_height),
        ("MathLeading", of.math_leading),
        ("AxisHeight", of.axis_height),
        ("AccentBaseHeight", of.accent_base_height),
        ("FlattenedAccentBaseHeight", of.flattened_accent_base_height),
        ("SubscriptShiftDown", of.subscript_shift_down),
        ("SubscriptTopMax", of.subscript_top_max),
        ("SubscriptBaselineDropMin", of.subscript_baseline_drop_min),
        ("SuperscriptShiftUp", of.superscript_shift_up),
        ("SuperscriptShiftUpCramped", of.superscript_shift_up_cramped),
        ("SuperscriptBottomMin", of.superscript_bottom_min),
        (
            "SuperscriptBaselineDropMax",
            of.superscript_baseline_drop_max,
        ),
        ("SubSuperscriptGapMin", of.sub_superscript_gap_min),
        (
            "SuperscriptBottomMaxWithSubscript",
            of.superscript_bottom_max_with_subscript,
        ),
        ("SpaceAfterScript", of.space_after_script),
        ("UpperLimitGapMin", of.upper_limit_gap_min),
        (
            "UpperLimitBaselineRiseMin",
            of.upper_limit_baseline_rise_min,
        ),
        ("LowerLimitGapMin", of.lower_limit_gap_min),
        (
            "LowerLimitBaselineDropMin",
            of.lower_limit_baseline_drop_min,
        ),
        ("StackTopShiftUp", of.stack_top_shift_up),
        (
            "StackTopDisplayStyleShiftUp",
            of.stack_top_display_style_shift_up,
        ),
        ("StackBottomShiftDown", of.stack_bottom_shift_down),
        (
            "StackBottomDisplayStyleShiftDown",
            of.stack_bottom_display_style_shift_down,
        ),
        ("StackGapMin", of.stack_gap_min),
        ("StackDisplayStyleGapMin", of.stack_display_style_gap_min),
        ("StretchStackTopShiftUp", of.stretch_stack_top_shift_up),
        (
            "StretchStackBottomShiftDown",
            of.stretch_stack_bottom_shift_down,
        ),
        ("StretchStackGapAboveMin", of.stretch_stack_gap_above_min),
        ("StretchStackGapBelowMin", of.stretch_stack_gap_below_min),
        ("FractionNumeratorShiftUp", of.fraction_numerator_shift_up),
        (
            "FractionNumeratorDisplayStyleShiftUp",
            of.fraction_numerator_display_style_shift_up,
        ),
        (
            "FractionDenominatorShiftDown",
            of.fraction_denominator_shift_down,
        ),
        (
            "FractionDenominatorDisplayStyleShiftDown",
            of.fraction_denominator_display_style_shift_down,
        ),
        ("FractionNumeratorGapMin", of.fraction_numerator_gap_min),
        (
            "FractionNumDisplayStyleGapMin",
            of.fraction_num_display_style_gap_min,
        ),
        ("FractionRuleThickness", of.fraction_rule_thickness),
        ("FractionDenominatorGapMin", of.fraction_denominator_gap_min),
        (
            "FractionDenomDisplayStyleGapMin",
            of.fraction_denom_display_style_gap_min,
        ),
        (
            "SkewedFractionHorizontalGap",
            of.skewed_fraction_horizontal_gap,
        ),
        ("SkewedFractionVerticalGap", of.skewed_fraction_vertical_gap),
        ("OverbarVerticalGap", of.overbar_vertical_gap),
        ("OverbarRuleThickness", of.overbar_rule_thickness),
        ("OverbarExtraAscender", of.overbar_extra_ascender),
        ("UnderbarVerticalGap", of.underbar_vertical_gap),
        ("UnderbarRuleThickness", of.underbar_rule_thickness),
        ("UnderbarExtraDescender", of.underbar_extra_descender),
        ("RadicalVerticalGap", of.radical_vertical_gap),
        (
            "RadicalDisplayStyleVerticalGap",
            of.radical_display_style_vertical_gap,
        ),
        ("RadicalRuleThickness", of.radical_rule_thickness),
        ("RadicalExtraAscender", of.radical_extra_ascender),
        ("RadicalKernBeforeDegree", of.radical_kern_before_degree),
        ("RadicalKernAfterDegree", of.radical_kern_after_degree),
        (
            "RadicalDegreeBottomRaisePercent",
            of.radical_degree_bottom_raise_percent,
        ),
    ]
}

#[test]
fn the_values_of_the_math_table_are_those_that_another_program_exports() -> Checked {
    let rows = rows()?;
    let counts: Vec<(&str, usize)> = rows
        .iter()
        .map(|(kind, rows)| (*kind, rows.len()))
        .collect();
    assert_eq!(
        counts,
        [
            ("constant", 56),
            ("italics", 244),
            ("overlap", 1),
            ("part", 21),
            ("variant", 96)
        ]
    );
    let mut set = font_set()?;
    let math = set.math();

    let expected: Vec<(&str, i32)> = rows["constant"]
        .iter()
        .map(|row| (row.of, row.value))
        .collect();
    assert_eq!(constants(math.constants()).as_slice(), expected);
    assert!(
        rows["constant"]
            .iter()
            .enumerate()
            .all(|(index, row)| row.index == index)
    );
    assert_eq!(math.min_connector_overlap(), rows["overlap"][0].value);

    // Every glyph that is not in the table has no correction.
    let italics: BTreeMap<u32, i32> = rows["italics"]
        .iter()
        .map(|row| (row.glyph.id.get(), row.value))
        .collect();
    assert_eq!(italics.len(), 244);
    let glyphs = FontRef::new(MATH_BYTES)
        .map_err(failed)?
        .maxp()
        .map_err(failed)?
        .num_glyphs();
    for id in 0..=u32::from(glyphs) {
        let expected = italics.get(&id).copied().unwrap_or(0);
        assert_eq!(
            math.italics_correction(math_glyph(id)),
            expected,
            "glyph {id}"
        );
    }

    for (code, variants, parts) in [
        ("U+0028", 16, 3),
        ("U+0029", 16, 3),
        ("U+007B", 16, 5),
        ("U+007C", 16, 2),
        ("U+007D", 16, 5),
        ("U+221A", 16, 3),
    ] {
        let glyph = math.glyph(character(code)?, 0);
        let of = |kind: &str| -> Vec<&Row> {
            let of: Vec<&Row> = rows[kind].iter().filter(|row| row.of == code).collect();
            assert!(of.iter().enumerate().all(|(index, row)| row.index == index));
            of
        };
        let expected: Vec<GlyphVariant> = of("variant")
            .iter()
            .map(|row| GlyphVariant {
                glyph: row.glyph,
                advance: row.value,
            })
            .collect();
        assert_eq!(expected.len(), variants, "{code}");
        assert_eq!(math.variants(glyph), expected, "{code}");
        assert_eq!(expected[0].glyph, glyph, "{code}");
        let expected: Vec<GlyphPart> = of("part")
            .iter()
            .map(|row| GlyphPart {
                glyph: row.glyph,
                start: row.start,
                end: row.end,
                advance: row.value,
                extender: row.extender,
            })
            .collect();
        assert_eq!(expected.len(), parts, "{code}");
        assert_eq!(math.assembly(glyph), expected, "{code}");
    }
    let letter = math.glyph('x', 0);
    assert!(math.variants(letter).is_empty() && math.assembly(letter).is_empty());
    Ok(())
}

#[test]
fn every_character_of_formulas_is_in_the_math_font() -> Checked {
    let mut set = font_set()?;
    let math = set.math();
    let charmap = FontRef::new(MATH_BYTES).map_err(failed)?.charmap();
    let mut characters = BTreeSet::new();
    let mut missing = 0;
    for line in CHARACTERS.lines().skip(1) {
        let c = character(line.split('\t').next().unwrap_or_default())?;
        characters.insert(c);
        let glyph = math.glyph(c, 0);
        missing += usize::from(glyph.missing);
        let expected = charmap.map(c).map(|id| math_glyph(id.to_u32()));
        assert_eq!(Some(glyph), expected, "{c:?}");
        assert_ne!(glyph.id.get(), 0, "{c:?}");
    }
    assert_eq!((characters.len(), missing), (162, 0));
    Ok(())
}

#[test]
fn a_character_is_taken_from_the_math_font_then_from_the_sans_font() -> Checked {
    let mut set = font_set()?;
    let math = set.math();
    let map = |bytes, c: char| -> Checked<Option<u32>> {
        let charmap = FontRef::new(bytes).map_err(failed)?.charmap();
        Ok(charmap.map(c).map(|id| id.to_u32()))
    };
    // Only the math font has the first character, only the sans font the
    // second one, and neither the third one, which system fonts have.
    let (x, c, middle) = ('\u{1d465}', '\u{108}', '\u{4e2d}');
    let in_math = [x, c, middle].map(|c| map(MATH_BYTES, c));
    let in_sans = [x, c, middle].map(|c| map(SANS_BYTES, c));
    assert_eq!(in_math, [Ok(Some(1226)), Ok(None), Ok(None)]);
    assert_eq!(in_sans, [Ok(None), Ok(Some(50)), Ok(None)]);
    for level in 0..=2 {
        assert_eq!(math.glyph(x, level), math_glyph(1226));
        let fallback = FontGlyph {
            font: SANS,
            ..math_glyph(50)
        };
        assert_eq!(math.glyph(c, level), fallback);
        let missing = FontGlyph {
            missing: true,
            ..math_glyph(0)
        };
        assert_eq!(math.glyph(middle, level), missing);
    }
    // A character that both have is that of the math font.
    assert!(map(SANS_BYTES, 'x')?.is_some());
    assert_eq!(math.glyph('x', 0).font, MATH);

    // The widths are those of the font of the glyph, and only the math font
    // has other values for a glyph.
    let fallback = math.glyph(c, 0);
    assert_eq!(
        (math.advance(math_glyph(1226)), math.advance(fallback)),
        (530, 560)
    );
    assert_eq!(math.advance(math_glyph(9)), 324);
    assert_eq!(
        math.advance(FontGlyph {
            font: SANS,
            ..math_glyph(100_000)
        }),
        0
    );
    assert_eq!(
        (math.units_per_em(MATH), math.units_per_em(SANS)),
        (1000, 1000)
    );
    assert_eq!(math.x_height(), 527);
    let same_number = FontGlyph {
        font: SANS,
        ..math.glyph('(', 0)
    };
    assert!(math.variants(same_number).is_empty() && math.assembly(same_number).is_empty());
    let slanted = FontGlyph {
        font: SANS,
        ..math_glyph(1226)
    };
    assert_ne!(math.italics_correction(math_glyph(1226)), 0);
    assert_eq!(math.italics_correction(slanted), 0);

    // The primes are the characters with glyphs of their own in scripts.
    assert_eq!(
        [0, 1, 2, 3].map(|level| math.glyph('\u{2032}', level)),
        [556, 1567, 1574, 1574].map(math_glyph)
    );
    Ok(())
}

/// The coordinates of an outline.
#[derive(Default)]
struct Coordinates(Vec<f32>);

impl OutlinePen for Coordinates {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.extend([x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.extend([x, y]);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.extend([cx0, cy0, x, y]);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.extend([cx0, cy0, cx1, cy1, x, y]);
    }
    fn close(&mut self) {}
}

#[test]
fn every_coordinate_of_an_outline_is_a_whole_number_of_units() -> Checked {
    let mut set = font_set()?;
    let font = FontRef::new(MATH_BYTES).map_err(failed)?;
    let outlines = font.outline_glyphs();
    let glyphs = math_glyphs(&mut set);
    let sizes = math_sizes();
    assert_eq!((glyphs.len(), sizes.len()), (40, 30));
    for size in &sizes {
        let size = Size::new(size.units() as f32 / 64.0);
        for glyph in &glyphs {
            let outline = outlines.get(glyph.id.get().into()).ok_or("no outline")?;
            let mut coordinates = Coordinates::default();
            let settings = DrawSettings::unhinted(size, LocationRef::default());
            outline.draw(settings, &mut coordinates).map_err(failed)?;
            assert!(!coordinates.0.is_empty(), "{glyph:?}");
            for coordinate in &coordinates.0 {
                let units = coordinate * 64.0;
                assert_eq!(units.trunc(), units, "{glyph:?} at {size:?}");
                let fixed = round(units).ok_or("out of range")?;
                assert_eq!(
                    fixed.units() as f32 / 64.0,
                    *coordinate,
                    "{glyph:?} at {size:?}"
                );
            }
        }
    }
    Ok(())
}

/// The length `d`, in design units of `units` per em, at the size `size`.
fn scaled(d: i32, size: Fx, units: u16) -> Fx {
    let (d, size, units) = (i64::from(d), i64::from(size.units()), i64::from(units));
    Fx::from_units((2 * d * size + units).div_euclid(2 * units) as i32)
}

/// The pixels of the 40 glyphs set one after the other on a baseline for
/// each of the sizes, by their advance widths.
fn page(set: &mut FontSet) -> Checked<Vec<u8>> {
    let glyphs = math_glyphs(set);
    let math = set.math();
    let units = math.units_per_em(MATH);
    let mut builder = ListBuilder::new();
    let mut baseline = Fx::ZERO;
    let mut right = Fx::ZERO;
    for size in math_sizes() {
        baseline = baseline
            .checked_add(scaled(1200, size, units))
            .ok_or("too high")?;
        let row = Fx::from_units((baseline.units() + 63).div_euclid(64) * 64);
        let mut x = Fx::ZERO;
        let mut placed = Vec::new();
        for glyph in &glyphs {
            placed.push(Glyph {
                id: glyph.id,
                origin: Point::new(x, row),
            });
            x = x
                .checked_add(scaled(math.advance(*glyph), size, units))
                .ok_or("too wide")?;
        }
        right = right.max(x);
        let run = Command::Glyphs {
            font: MATH,
            size,
            color: BLACK,
            glyphs: placed,
        };
        builder.push(run).map_err(failed)?;
    }
    let list = builder.finish().map_err(failed)?;
    let side = |length: Fx| u32::try_from(length.units() / 64 + 24).map_err(failed);
    let (width, height) = (side(right)?, side(baseline)?);
    let desc =
        BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    let mut rasterizer = VelloRasterizer::new();
    let prepared = set.prepare(&list, &mut rasterizer).map_err(failed)?;
    assert_eq!(prepared.keys, 40 * 30);
    let mut target = RenderTarget::new(desc).ok_or("no canvas")?;
    let whole = target.whole();
    rasterizer
        .render(&list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
        .map_err(failed)?;
    Ok(target.bytes().to_vec())
}

#[test]
fn the_glyphs_are_set_and_drawn_at_every_size() -> Checked {
    let mut set = font_set()?;
    let first = page(&mut set)?;
    let (pixels, _) = first.as_chunks::<4>();
    let drawn = pixels.iter().filter(|pixel| pixel[3] == 255).count();
    assert!(drawn > 10_000, "{drawn} pixels");
    // The same again from the cache, and from another font set.
    assert_eq!(page(&mut set)?, first);
    assert_eq!(page(&mut font_set()?)?, first);
    Ok(())
}
