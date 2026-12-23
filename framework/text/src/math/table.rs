//! The `MATH` table of a font, read whole.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use skrifa::raw::tables::layout::CoverageTable;
use skrifa::raw::tables::math::{
    self, MathConstant, MathGlyphConstruction, MathGlyphInfo, MathKern, MathValueRecord,
    MathVariants, PartFlags,
};
use skrifa::raw::types::{GlyphId16, MajorMinor};
use skrifa::raw::{FontData, FontRead, ReadError};

use super::{FontGlyph, GlyphPart, GlyphVariant};

/// Declares [`MathConstants`] with a field for each constant of the table.
macro_rules! math_constants {
    ($($(#[$doc:meta])+ $field:ident = $constant:ident;)+) => {
        /// The 56 constants of the `MATH` table, in its order. All are in
        /// design units except the three percentages.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct MathConstants {
            $($(#[$doc])+ pub $field: i32,)+
        }

        impl MathConstants {
            fn read(table: &math::MathConstants<'_>) -> MathConstants {
                MathConstants {
                    $($field: table.constant(MathConstant::$constant),)+
                }
            }
        }
    };
}

math_constants! {
    /// The size of script level 1, in percent of level 0.
    script_percent_scale_down = ScriptPercentScaleDown;
    /// The size of script level 2, in percent of level 0.
    script_script_percent_scale_down = ScriptScriptPercentScaleDown;
    /// The height of a delimited formula from which it counts as a
    /// subformula of its own.
    delimited_sub_formula_min_height = DelimitedSubFormulaMinHeight;
    /// The least height of a large operator, such as a sum or an integral,
    /// in a formula on its own line.
    display_operator_min_height = DisplayOperatorMinHeight;
    /// The white space between a formula and the lines beside it.
    math_leading = MathLeading;
    /// The height of the axis on which fraction bars, operators and
    /// delimiters are centred.
    axis_height = AxisHeight;
    /// The greatest height of a letter whose accent is not raised.
    accent_base_height = AccentBaseHeight;
    /// The greatest height of a letter whose accent is not flattened.
    flattened_accent_base_height = FlattenedAccentBaseHeight;
    /// The shift down of a subscript.
    subscript_shift_down = SubscriptShiftDown;
    /// The greatest height of the top of a subscript.
    subscript_top_max = SubscriptTopMax;
    /// The least drop of the baseline of a subscript below the bottom of
    /// its base.
    subscript_baseline_drop_min = SubscriptBaselineDropMin;
    /// The shift up of a superscript.
    superscript_shift_up = SuperscriptShiftUp;
    /// The shift up of a superscript in a cramped style, as under a
    /// radical.
    superscript_shift_up_cramped = SuperscriptShiftUpCramped;
    /// The least height of the bottom of a superscript.
    superscript_bottom_min = SuperscriptBottomMin;
    /// The greatest drop of the baseline of a superscript below the top of
    /// its base.
    superscript_baseline_drop_max = SuperscriptBaselineDropMax;
    /// The least gap between a superscript and a subscript.
    sub_superscript_gap_min = SubSuperscriptGapMin;
    /// The greatest height to which the bottom of a superscript is raised
    /// for its gap to a subscript.
    superscript_bottom_max_with_subscript = SuperscriptBottomMaxWithSubscript;
    /// The space after a script.
    space_after_script = SpaceAfterScript;
    /// The least gap between an operator and the limit above it.
    upper_limit_gap_min = UpperLimitGapMin;
    /// The least distance from the top of an operator to the baseline of the
    /// limit above it.
    upper_limit_baseline_rise_min = UpperLimitBaselineRiseMin;
    /// The least gap between an operator and the limit below it.
    lower_limit_gap_min = LowerLimitGapMin;
    /// The least distance from the bottom of an operator to the baseline of
    /// the limit below it.
    lower_limit_baseline_drop_min = LowerLimitBaselineDropMin;
    /// The shift up of the upper element of a stack.
    stack_top_shift_up = StackTopShiftUp;
    /// The shift up of the upper element of a stack in a formula on its own
    /// line.
    stack_top_display_style_shift_up = StackTopDisplayStyleShiftUp;
    /// The shift down of the lower element of a stack.
    stack_bottom_shift_down = StackBottomShiftDown;
    /// The shift down of the lower element of a stack in a formula on its
    /// own line.
    stack_bottom_display_style_shift_down = StackBottomDisplayStyleShiftDown;
    /// The least gap between the elements of a stack.
    stack_gap_min = StackGapMin;
    /// The least gap between the elements of a stack in a formula on its own
    /// line.
    stack_display_style_gap_min = StackDisplayStyleGapMin;
    /// The shift up of the element above a stretched one.
    stretch_stack_top_shift_up = StretchStackTopShiftUp;
    /// The shift down of the element below a stretched one.
    stretch_stack_bottom_shift_down = StretchStackBottomShiftDown;
    /// The least gap between a stretched element and the one above it.
    stretch_stack_gap_above_min = StretchStackGapAboveMin;
    /// The least gap between a stretched element and the one below it.
    stretch_stack_gap_below_min = StretchStackGapBelowMin;
    /// The shift up of a numerator.
    fraction_numerator_shift_up = FractionNumeratorShiftUp;
    /// The shift up of a numerator in a formula on its own line.
    fraction_numerator_display_style_shift_up = FractionNumeratorDisplayStyleShiftUp;
    /// The shift down of a denominator.
    fraction_denominator_shift_down = FractionDenominatorShiftDown;
    /// The shift down of a denominator in a formula on its own line.
    fraction_denominator_display_style_shift_down = FractionDenominatorDisplayStyleShiftDown;
    /// The least gap between a numerator and the fraction bar.
    fraction_numerator_gap_min = FractionNumeratorGapMin;
    /// The least gap between a numerator and the fraction bar in a formula
    /// on its own line.
    fraction_num_display_style_gap_min = FractionNumDisplayStyleGapMin;
    /// The thickness of the fraction bar.
    fraction_rule_thickness = FractionRuleThickness;
    /// The least gap between a denominator and the fraction bar.
    fraction_denominator_gap_min = FractionDenominatorGapMin;
    /// The least gap between a denominator and the fraction bar in a formula
    /// on its own line.
    fraction_denom_display_style_gap_min = FractionDenomDisplayStyleGapMin;
    /// The horizontal gap between the numerator and the denominator of a
    /// skewed fraction.
    skewed_fraction_horizontal_gap = SkewedFractionHorizontalGap;
    /// The vertical gap between the numerator and the denominator of a
    /// skewed fraction.
    skewed_fraction_vertical_gap = SkewedFractionVerticalGap;
    /// The gap between an overbar and what it covers.
    overbar_vertical_gap = OverbarVerticalGap;
    /// The thickness of an overbar.
    overbar_rule_thickness = OverbarRuleThickness;
    /// The white space above an overbar.
    overbar_extra_ascender = OverbarExtraAscender;
    /// The gap between an underbar and what it underlines.
    underbar_vertical_gap = UnderbarVerticalGap;
    /// The thickness of an underbar.
    underbar_rule_thickness = UnderbarRuleThickness;
    /// The white space below an underbar.
    underbar_extra_descender = UnderbarExtraDescender;
    /// The gap between the bar of a radical and what it covers.
    radical_vertical_gap = RadicalVerticalGap;
    /// The gap between the bar of a radical and what it covers in a formula
    /// on its own line.
    radical_display_style_vertical_gap = RadicalDisplayStyleVerticalGap;
    /// The thickness of the bar of a radical.
    radical_rule_thickness = RadicalRuleThickness;
    /// The white space above the bar of a radical.
    radical_extra_ascender = RadicalExtraAscender;
    /// The space before the degree of a radical.
    radical_kern_before_degree = RadicalKernBeforeDegree;
    /// The space from the degree of a radical to its sign, mostly negative.
    radical_kern_after_degree = RadicalKernAfterDegree;
    /// The height of the bottom of the degree of a radical, in percent of
    /// the height of its sign.
    radical_degree_bottom_raise_percent = RadicalDegreeBottomRaisePercent;
}

/// What kosmo uses of a `MATH` table.
#[derive(Debug, PartialEq)]
pub(super) struct MathTable {
    pub(super) constants: MathConstants,
    pub(super) min_connector_overlap: i32,
    /// The italic corrections by glyph.
    pub(super) italics: BTreeMap<u16, i32>,
    /// The kerns by glyph, for each [`Corner`](super::Corner) in its order.
    pub(super) kerns: BTreeMap<u16, [Option<Kern>; 4]>,
    /// The variants and the parts by glyph, for heights.
    pub(super) constructions: BTreeMap<u16, Construction>,
}

/// The kerns at a corner of a glyph.
#[derive(Debug, PartialEq)]
pub(super) struct Kern {
    /// The heights at which the kern changes, none below the one before.
    heights: Vec<i32>,
    /// The kern below each height, and above the last one.
    values: Vec<i32>,
}

impl Kern {
    pub(super) fn at(&self, height: i32) -> i32 {
        let above = self.heights.iter().position(|bound| height < *bound);
        let index = above.unwrap_or(self.heights.len());
        self.values.get(index).copied().unwrap_or(0)
    }
}

/// How a glyph stretches to a height.
#[derive(Debug, PartialEq)]
pub(super) struct Construction {
    pub(super) variants: Vec<GlyphVariant>,
    pub(super) parts: Vec<GlyphPart>,
}

impl MathTable {
    /// Reads the table `data` of a font with `glyphs` glyphs.
    ///
    /// The table is refused when its version is not 1.0, when an offset
    /// leads out of it, when a list is not what the table states or the lists
    /// have too many entries, as [`Limits`] describes, when the heights of a
    /// kern descend, and when a variant or a part is no glyph of the
    /// font. The tables of a glyph that a font may leave out are empty
    /// without them. The places of accents, the extended shapes, the
    /// constructions to a width, the italic correction of an assembly and
    /// the corrections for certain sizes are not read.
    pub(super) fn read(data: FontData<'_>, glyphs: u16) -> Result<MathTable, ReadError> {
        let mut limits = Limits::new(glyphs);
        let table = math::Math::read(data)?;
        if table.version() != MajorMinor::VERSION_1_0 {
            return Err(ReadError::MalformedData("the version is not 1.0"));
        }
        let (info, variants) = (table.math_glyph_info()?, table.math_variants()?);
        Ok(MathTable {
            constants: MathConstants::read(&table.math_constants()?),
            min_connector_overlap: variants.min_connector_overlap().to_u16().into(),
            italics: italics(&info, &mut limits)?,
            kerns: kerns(&info, &mut limits)?,
            constructions: constructions(&variants, &mut limits)?,
        })
    }
}

/// A list that is not what its table states.
pub(super) const LIST: ReadError = ReadError::MalformedData("a list is not what its table states");

/// More entries than [`MAX_ENTRIES`].
pub(super) const ENTRIES: ReadError = ReadError::MalformedData("the lists have too many entries");

/// How many entries the lists of a table may have, each list counted again
/// for every glyph that has it.
///
/// Glyphs may share a list, so a table of a few hundred kilobytes can state
/// more entries than fit in the memory. Fira Math has about 1,000.
pub(super) const MAX_ENTRIES: usize = 1 << 18;

/// What the lists of a table are checked against while it is read.
///
/// The library that reads the tables takes a list that ends before its count
/// for an empty one, so every list is compared with its count here.
pub(super) struct Limits {
    /// How many more entries there may be.
    entries: usize,
    /// The number of glyphs of the font.
    glyphs: u16,
}

impl Limits {
    pub(super) fn new(glyphs: u16) -> Limits {
        Limits {
            entries: MAX_ENTRIES,
            glyphs,
        }
    }

    /// Takes a list of `found` entries, for which its table states `count`.
    pub(super) fn count(&mut self, found: usize, count: usize) -> Result<(), ReadError> {
        self.entries = self.entries.checked_sub(found).ok_or(ENTRIES)?;
        if found == count { Ok(()) } else { Err(LIST) }
    }

    /// `list`, for which its table states `count` entries.
    pub(super) fn list<'a, T>(&mut self, list: &'a [T], count: u16) -> Result<&'a [T], ReadError> {
        self.count(list.len(), count.into())?;
        Ok(list)
    }

    /// The glyphs of `coverage` in the order of their indices, when it covers
    /// `count` glyphs and gives each the index of its place. The formats for
    /// fonts of more than 65,536 glyphs are refused.
    pub(super) fn covered(
        &mut self,
        coverage: &CoverageTable<'_>,
        count: u16,
    ) -> Result<Vec<u16>, ReadError> {
        match coverage {
            CoverageTable::Format1(table) => {
                self.list(table.glyph_array(), table.glyph_count())?;
            }
            CoverageTable::Format2(table) => {
                self.list(table.range_records(), table.range_count())?;
            }
            _ => return Err(LIST),
        }
        let glyphs = coverage
            .iter()
            .zip(0..)
            .take(usize::from(count) + 1)
            .map(|(glyph, index)| match u16::try_from(glyph.to_u32()) {
                Ok(id) if coverage.get(glyph) == Some(index) => Ok(id),
                _ => Err(LIST),
            })
            .collect::<Result<Vec<u16>, ReadError>>()?;
        self.list(&glyphs, count)?;
        Ok(glyphs)
    }

    /// The number of `glyph`, when the font has it.
    pub(super) fn glyph(&self, glyph: GlyphId16) -> Result<u16, ReadError> {
        let id = glyph.to_u16();
        if id < self.glyphs { Ok(id) } else { Err(LIST) }
    }
}

/// The values of `records` in design units.
fn values(records: &[MathValueRecord]) -> Vec<i32> {
    let value = |record: &MathValueRecord| record.value().to_i16().into();
    records.iter().map(value).collect()
}

fn italics(info: &MathGlyphInfo<'_>, limits: &mut Limits) -> Result<BTreeMap<u16, i32>, ReadError> {
    let Some(table) = info.math_italics_correction_info().transpose()? else {
        return Ok(BTreeMap::new());
    };
    let count = table.italics_correction_count();
    let corrections = values(limits.list(table.italics_correction(), count)?);
    let glyphs = limits.covered(&table.coverage()?, count)?;
    Ok(glyphs.into_iter().zip(corrections).collect())
}

fn kerns(
    info: &MathGlyphInfo<'_>,
    limits: &mut Limits,
) -> Result<BTreeMap<u16, [Option<Kern>; 4]>, ReadError> {
    let Some(table) = info.math_kern_info().transpose()? else {
        return Ok(BTreeMap::new());
    };
    let count = table.math_kern_count();
    let records = limits.list(table.math_kern_info_records(), count)?;
    let data = table.offset_data();
    limits
        .covered(&table.math_kern_coverage()?, count)?
        .into_iter()
        .zip(records)
        .map(|(glyph, record)| {
            let corners = [
                kern(record.top_right_math_kern(data), limits)?,
                kern(record.top_left_math_kern(data), limits)?,
                kern(record.bottom_right_math_kern(data), limits)?,
                kern(record.bottom_left_math_kern(data), limits)?,
            ];
            Ok((glyph, corners))
        })
        .collect()
}

fn kern(
    table: Option<Result<MathKern<'_>, ReadError>>,
    limits: &mut Limits,
) -> Result<Option<Kern>, ReadError> {
    let Some(table) = table.transpose()? else {
        return Ok(None);
    };
    // The values follow the heights, so with all of them the heights are
    // there too.
    let kerns = table.kern_values();
    limits.count(kerns.len(), usize::from(table.height_count()) + 1)?;
    let heights = values(table.correction_height());
    if !heights.is_sorted() {
        return Err(LIST);
    }
    Ok(Some(Kern {
        heights,
        values: values(kerns),
    }))
}

fn constructions(
    variants: &MathVariants<'_>,
    limits: &mut Limits,
) -> Result<BTreeMap<u16, Construction>, ReadError> {
    let count = variants.vert_glyph_count();
    let offsets = variants.vert_glyph_constructions();
    limits.count(offsets.len(), count.into())?;
    let glyphs = match variants.vert_glyph_coverage().transpose()? {
        Some(coverage) => limits.covered(&coverage, count)?,
        None if count == 0 => Vec::new(),
        None => return Err(LIST),
    };
    glyphs
        .into_iter()
        .zip(offsets.iter())
        .map(|(glyph, table)| Ok((glyph, construction(&table?, limits)?)))
        .collect()
}

fn construction(
    table: &MathGlyphConstruction<'_>,
    limits: &mut Limits,
) -> Result<Construction, ReadError> {
    let variants = limits
        .list(table.math_glyph_variant_records(), table.variant_count())?
        .iter()
        .map(|record| {
            Ok(GlyphVariant {
                glyph: FontGlyph::math(limits.glyph(record.variant_glyph())?),
                advance: record.advance_measurement().to_u16().into(),
            })
        })
        .collect::<Result<Vec<_>, ReadError>>()?;
    let parts = match table.glyph_assembly().transpose()? {
        Some(assembly) => limits
            .list(assembly.part_records(), assembly.part_count())?
            .iter()
            .map(|record| {
                Ok(GlyphPart {
                    glyph: FontGlyph::math(limits.glyph(record.glyph_id())?),
                    start: record.start_connector_length().to_u16().into(),
                    end: record.end_connector_length().to_u16().into(),
                    advance: record.full_advance().to_u16().into(),
                    extender: record.part_flags().contains(PartFlags::EXTENDER_FLAG),
                })
            })
            .collect::<Result<Vec<_>, ReadError>>()?,
        None => Vec::new(),
    };
    Ok(Construction { variants, parts })
}
