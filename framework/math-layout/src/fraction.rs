//! Fractions.

use crate::metrics::MathConstant;
use crate::sizes::{bound, fx, pixels_up};
use crate::tree::{Area, Engine, Part, Reach, Shape, TooLarge};

impl Engine<'_> {
    /// The fraction `index`: the numerator above the line and the
    /// denominator below it, both centered.
    pub(crate) fn fraction(&mut self, index: usize) -> Result<Shape, TooLarge> {
        let size = self.size(index);
        let numerator = index + 1;
        let denominator = self.cells[numerator].end;
        let [shift_up, gap_above, shift_down, gap_below] = if self.cells[index].style.compact {
            [
                MathConstant::FractionNumeratorShiftUp,
                MathConstant::FractionNumeratorGapMin,
                MathConstant::FractionDenominatorShiftDown,
                MathConstant::FractionDenominatorGapMin,
            ]
        } else {
            [
                MathConstant::FractionNumeratorDisplayStyleShiftUp,
                MathConstant::FractionNumDisplayStyleGapMin,
                MathConstant::FractionDenominatorDisplayStyleShiftDown,
                MathConstant::FractionDenomDisplayStyleGapMin,
            ]
        };
        let value = |constant| i64::from(self.metrics.constant(constant));
        let axis = value(MathConstant::AxisHeight);
        let thickness = value(MathConstant::FractionRuleThickness);
        // Sums with half the thickness, in halves of a design unit.
        let halves = 2 * self.units(0);
        let above = fx(2 * axis + thickness + 2 * value(gap_above), size, halves);
        let below = fx(thickness + 2 * value(gap_below) - 2 * axis, size, halves);
        let top = fx(2 * axis + thickness, size, halves);
        let bottom = fx(2 * axis - thickness, size, halves);

        let (over, under) = (self.cells[numerator].shape, self.cells[denominator].shape);
        let descent = over.reach.map_or(0, |reach| -reach.bottom);
        let ascent = under.reach.map_or(0, |reach| reach.top);
        let up = self.constant(shift_up, size).max(bound(above + descent));
        let down = self.constant(shift_down, size).max(bound(below + ascent));
        let (up, down) = (pixels_up(up), pixels_up(down));

        // The line is as wide as the wider part, with 0.12 em on each side.
        let side = fx(3, size, 25);
        let over_width = bound(over.width + over.italic).max(0);
        let under_width = bound(under.width + under.italic).max(0);
        let width = over_width.max(under_width);
        self.place(numerator, bound(side + (width - over_width) / 2), up);
        self.place(denominator, bound(side + (width - under_width) / 2), -down);
        self.draw(Part::Rule(Area {
            left: side,
            top,
            width,
            height: bound(top - bottom).max(0),
        }))?;
        let parts = Reach::joined(
            over.reach.map(|reach| reach.raised(up)),
            under.reach.map(|reach| reach.raised(-down)),
        );
        Ok(Shape {
            width: bound(width + 2 * side),
            reach: Reach::joined(parts, Some(Reach { top, bottom })),
            boxed: true,
            ..Shape::default()
        })
    }
}
