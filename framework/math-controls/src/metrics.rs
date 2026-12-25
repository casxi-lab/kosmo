//! The math font of a font set as the layout engine asks for it.

use kosmo_math_layout::{Corner, MathConstant, MathGlyph, MathMetrics, Part, Variant};
use kosmo_render::{FontId, GlyphId};
use kosmo_text::{self as text, FontGlyph, MATH, MathFont, SANS};
use kosmo_types::{Fx, Rect};

/// The metrics of a [`MathFont`] and of the font of its fallback, which the
/// engine calls the fonts 0 and 1.
pub(crate) struct FontMetrics<'a>(pub(crate) MathFont<'a>);

/// The font of `glyph` in a display list.
pub(crate) const fn font_of(glyph: MathGlyph) -> FontId {
    font(glyph.font)
}

const fn font(number: u8) -> FontId {
    if number == 0 { MATH } else { SANS }
}

/// `glyph` as the font set names it.
pub(crate) const fn in_font(glyph: MathGlyph) -> FontGlyph {
    FontGlyph {
        font: font_of(glyph),
        id: GlyphId::new(glyph.id as u32),
        missing: glyph.missing,
    }
}

/// `glyph` as the engine names it.
fn in_engine(glyph: FontGlyph) -> MathGlyph {
    MathGlyph {
        font: u8::from(glyph.font != MATH),
        // The glyphs of a font are numbered in 16 bits.
        id: u16::try_from(glyph.id.get()).unwrap_or(0),
        missing: glyph.missing,
    }
}

impl MathMetrics for FontMetrics<'_> {
    fn units_per_em(&self, font_number: u8) -> u16 {
        self.0.units_per_em(font(font_number))
    }

    fn constant(&self, constant: MathConstant) -> i32 {
        let all = self.0.constants();
        match constant {
            MathConstant::ScriptPercentScaleDown => all.script_percent_scale_down,
            MathConstant::ScriptScriptPercentScaleDown => all.script_script_percent_scale_down,
            MathConstant::AxisHeight => all.axis_height,
            MathConstant::SubscriptShiftDown => all.subscript_shift_down,
            MathConstant::SubscriptTopMax => all.subscript_top_max,
            MathConstant::SubscriptBaselineDropMin => all.subscript_baseline_drop_min,
            MathConstant::SuperscriptShiftUp => all.superscript_shift_up,
            MathConstant::SuperscriptShiftUpCramped => all.superscript_shift_up_cramped,
            MathConstant::SuperscriptBottomMin => all.superscript_bottom_min,
            MathConstant::SuperscriptBaselineDropMax => all.superscript_baseline_drop_max,
            MathConstant::SubSuperscriptGapMin => all.sub_superscript_gap_min,
            MathConstant::SuperscriptBottomMaxWithSubscript => {
                all.superscript_bottom_max_with_subscript
            }
            MathConstant::SpaceAfterScript => all.space_after_script,
            MathConstant::FractionNumeratorShiftUp => all.fraction_numerator_shift_up,
            MathConstant::FractionNumeratorDisplayStyleShiftUp => {
                all.fraction_numerator_display_style_shift_up
            }
            MathConstant::FractionDenominatorShiftDown => all.fraction_denominator_shift_down,
            MathConstant::FractionDenominatorDisplayStyleShiftDown => {
                all.fraction_denominator_display_style_shift_down
            }
            MathConstant::FractionNumeratorGapMin => all.fraction_numerator_gap_min,
            MathConstant::FractionNumDisplayStyleGapMin => all.fraction_num_display_style_gap_min,
            MathConstant::FractionRuleThickness => all.fraction_rule_thickness,
            MathConstant::FractionDenominatorGapMin => all.fraction_denominator_gap_min,
            MathConstant::FractionDenomDisplayStyleGapMin => {
                all.fraction_denom_display_style_gap_min
            }
            MathConstant::RadicalVerticalGap => all.radical_vertical_gap,
            MathConstant::RadicalDisplayStyleVerticalGap => all.radical_display_style_vertical_gap,
            MathConstant::RadicalRuleThickness => all.radical_rule_thickness,
            MathConstant::RadicalExtraAscender => all.radical_extra_ascender,
            MathConstant::RadicalKernBeforeDegree => all.radical_kern_before_degree,
            MathConstant::RadicalKernAfterDegree => all.radical_kern_after_degree,
            MathConstant::RadicalDegreeBottomRaisePercent => {
                all.radical_degree_bottom_raise_percent
            }
        }
    }

    fn x_height(&self) -> i32 {
        self.0.x_height()
    }

    fn glyph(&self, c: char, level: u8) -> MathGlyph {
        in_engine(self.0.glyph(c, level))
    }

    fn advance(&self, glyph: MathGlyph) -> i32 {
        self.0.advance(in_font(glyph))
    }

    fn italics_correction(&self, glyph: MathGlyph) -> i32 {
        self.0.italics_correction(in_font(glyph))
    }

    fn kern(&self, glyph: MathGlyph, corner: Corner, height: i32) -> i32 {
        let corner = match corner {
            Corner::TopRight => text::Corner::TopRight,
            Corner::TopLeft => text::Corner::TopLeft,
            Corner::BottomRight => text::Corner::BottomRight,
            Corner::BottomLeft => text::Corner::BottomLeft,
        };
        self.0.kern(in_font(glyph), corner, height)
    }

    fn variants(&self, glyph: MathGlyph, out: &mut Vec<Variant>) {
        out.clear();
        let variants = self.0.variants(in_font(glyph)).iter();
        out.extend(variants.map(|variant| Variant {
            glyph: in_engine(variant.glyph),
            advance: variant.advance,
        }));
    }

    fn assembly(&self, glyph: MathGlyph, out: &mut Vec<Part>) {
        out.clear();
        let parts = self.0.assembly(in_font(glyph)).iter();
        out.extend(parts.map(|part| Part {
            glyph: in_engine(part.glyph),
            start: part.start,
            end: part.end,
            advance: part.advance,
            extender: part.extender,
        }));
    }

    fn min_connector_overlap(&self) -> i32 {
        self.0.min_connector_overlap()
    }

    fn ink(&mut self, glyph: MathGlyph, size: Fx) -> Rect {
        self.0.ink(in_font(glyph), size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};

    #[test]
    fn each_constant_is_the_one_of_its_name() {
        let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
        let metrics = FontMetrics(fonts.math());
        // The font set writes each constant as `name: value`, with the name of
        // its field.
        let written = format!("{:?}", metrics.0.constants());
        let fields: Vec<&str> = written.split(&['{', ',', '}']).map(str::trim).collect();
        for constant in MathConstant::ALL {
            let mut name = String::new();
            for c in format!("{constant:?}").chars() {
                if c.is_uppercase() && !name.is_empty() {
                    name.push('_');
                }
                name.push(c.to_ascii_lowercase());
            }
            let field = format!("{name}: {}", metrics.constant(*constant));
            assert!(fields.contains(&field.as_str()), "{field} in {written}");
        }
    }
}
