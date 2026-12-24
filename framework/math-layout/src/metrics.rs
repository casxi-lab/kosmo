//! What the engine asks of a math font.

use kosmo_types::{Fx, Rect};

/// The metrics of a math font and of the font of its fallback. Lengths are
/// in design units, of which [`MathMetrics::units_per_em`] make the size of
/// the font, except where they are an [`Fx`].
///
/// The engine takes every value as it is given and puts nothing in the
/// place of one that a font lacks, but a negative thickness of a line, space
/// before a degree or space after a script counts as 0. A glyph without an
/// italic correction or without kerns has 0 for them. The answers for one
/// glyph stay the same.
pub trait MathMetrics {
    /// The design units of the font `font` that make its size. The
    /// constants are in those of the font 0.
    fn units_per_em(&self, font: u8) -> u16;

    /// The value of `constant`, a length or a percentage.
    fn constant(&self, constant: MathConstant) -> i32;

    /// The height of a small letter without an ascender, which the table
    /// `OS/2` of the font 0 has.
    fn x_height(&self) -> i32;

    /// The glyph of `c` at the script level `level`, from 0 to 2, after the
    /// fallback and with the alternate that a script has.
    fn glyph(&self, c: char, level: u8) -> MathGlyph;

    /// The advance width of `glyph`.
    fn advance(&self, glyph: MathGlyph) -> i32;

    /// How far the slant of `glyph` reaches beyond its advance width.
    fn italics_correction(&self, glyph: MathGlyph) -> i32;

    /// How much farther from `glyph` a script at its `corner` stands that
    /// meets it at `height` above its baseline.
    fn kern(&self, glyph: MathGlyph, corner: Corner, height: i32) -> i32;

    /// Puts the glyphs of greater heights for `glyph` in the place of what
    /// `out` holds, from the lowest, which can be `glyph` itself; none for a
    /// glyph that does not grow.
    fn variants(&self, glyph: MathGlyph, out: &mut Vec<Variant>);

    /// Puts the parts of which `glyph` is assembled when no variant is high
    /// enough in the place of what `out` holds, from the bottom; none for a
    /// glyph that has none.
    fn assembly(&self, glyph: MathGlyph, out: &mut Vec<Part>);

    /// The least length by which two parts of an assembly overlap where both
    /// allow it.
    fn min_connector_overlap(&self) -> i32;

    /// The bounds of the outline of `glyph` at the size `size`, from its
    /// origin on the baseline, with `y` growing down.
    fn ink(&mut self, glyph: MathGlyph, size: Fx) -> Rect;
}

/// A glyph as the metrics name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MathGlyph {
    /// 0 for the math font and 1 for the font of its fallback.
    pub font: u8,
    /// The number of the glyph in its font.
    pub id: u16,
    /// Whether no font has the character, so that the glyph stands for a
    /// missing one.
    pub missing: bool,
}

/// One of the heights of a sign that grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Variant {
    /// The glyph.
    pub glyph: MathGlyph,
    /// Its height, which a font can give a unit more than the outline has.
    pub advance: i32,
}

/// A part of a sign that grows to any height. Each part overlaps the one
/// below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Part {
    /// The glyph.
    pub glyph: MathGlyph,
    /// The length of the straight piece at its bottom, which the part below
    /// may overlap.
    pub start: i32,
    /// The length of the straight piece at its top, which the part above may
    /// overlap.
    pub end: i32,
    /// Its height.
    pub advance: i32,
    /// Whether it may be repeated or left out.
    pub extender: bool,
}

/// A corner of a glyph, where a script meets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Corner {
    /// Above on the right, where a base meets its superscript.
    TopRight,
    /// Above on the left, where a subscript meets its base.
    TopLeft,
    /// Below on the right, where a base meets its subscript.
    BottomRight,
    /// Below on the left, where a superscript meets its base.
    BottomLeft,
}

/// Declares [`MathConstant`] and the list of its values.
macro_rules! constants {
    ($($(#[$doc:meta])+ $constant:ident,)+) => {
        /// The constants of a math font that the engine reads, with their
        /// names in the table `MATH`. All are lengths but the three
        /// percentages.
        ///
        /// The engine reads all of them, so whoever provides metrics matches
        /// them without a wildcard and has a value for each.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum MathConstant {
            $($(#[$doc])+ $constant,)+
        }

        impl MathConstant {
            /// Every constant, in the order here.
            pub const ALL: &'static [MathConstant] = &[$(MathConstant::$constant),+];
        }
    };
}

constants! {
    /// The size of script level 1, in percent of level 0.
    ScriptPercentScaleDown,
    /// The size of script level 2, in percent of level 0.
    ScriptScriptPercentScaleDown,
    /// The height of the axis, on which fraction lines are centered.
    AxisHeight,
    /// The shift down of a subscript.
    SubscriptShiftDown,
    /// The greatest height of the top of a subscript.
    SubscriptTopMax,
    /// The least drop of the baseline of a subscript below the bottom of a
    /// base that is a box.
    SubscriptBaselineDropMin,
    /// The shift up of a superscript.
    SuperscriptShiftUp,
    /// The shift up of a superscript in a cramped style.
    SuperscriptShiftUpCramped,
    /// The least height of the bottom of a superscript.
    SuperscriptBottomMin,
    /// The greatest drop of the baseline of a superscript below the top of a
    /// base that is a box.
    SuperscriptBaselineDropMax,
    /// The least gap between a superscript and a subscript.
    SubSuperscriptGapMin,
    /// The greatest height to which the bottom of a superscript is raised
    /// for its gap to a subscript.
    SuperscriptBottomMaxWithSubscript,
    /// The space after a script.
    SpaceAfterScript,
    /// The shift up of a numerator in compact style.
    FractionNumeratorShiftUp,
    /// The shift up of a numerator in display style.
    FractionNumeratorDisplayStyleShiftUp,
    /// The shift down of a denominator in compact style.
    FractionDenominatorShiftDown,
    /// The shift down of a denominator in display style.
    FractionDenominatorDisplayStyleShiftDown,
    /// The least gap between a numerator and the line in compact style.
    FractionNumeratorGapMin,
    /// The least gap between a numerator and the line in display style.
    FractionNumDisplayStyleGapMin,
    /// The thickness of a fraction line.
    FractionRuleThickness,
    /// The least gap between a denominator and the line in compact style.
    FractionDenominatorGapMin,
    /// The least gap between a denominator and the line in display style.
    FractionDenomDisplayStyleGapMin,
    /// The gap between a radicand and the line over it in compact style.
    RadicalVerticalGap,
    /// The gap between a radicand and the line over it in display style.
    RadicalDisplayStyleVerticalGap,
    /// The thickness of the line over a radicand.
    RadicalRuleThickness,
    /// The space above the line over a radicand.
    RadicalExtraAscender,
    /// The space before the degree of a root.
    RadicalKernBeforeDegree,
    /// The space between a degree and the radical sign, mostly below 0.
    RadicalKernAfterDegree,
    /// How high the bottom of a degree is above that of the radical sign, in
    /// percent of the height of the sign.
    RadicalDegreeBottomRaisePercent,
}
