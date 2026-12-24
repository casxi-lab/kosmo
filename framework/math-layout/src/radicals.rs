//! Roots.

use crate::metrics::MathConstant;
use crate::sizes::{bound, fx, pixels_up};
use crate::tree::{Area, Drawn, Engine, Reach, Shape, TooLarge};

/// How far the line over a radicand reaches into the radical sign, 1/4 pixel,
/// so that no gap is between the two.
const INTO_THE_SIGN: i32 = 16;

impl Engine<'_> {
    /// The root `index` of the radicand `radicand`, with the degree `degree`
    /// if it has one.
    pub(crate) fn root(
        &mut self,
        index: usize,
        radicand: usize,
        degree: Option<usize>,
    ) -> Result<Shape, TooLarge> {
        let size = self.size(index);
        let units = self.units(0);
        let gap = if self.cells[index].style.compact {
            MathConstant::RadicalVerticalGap
        } else {
            MathConstant::RadicalDisplayStyleVerticalGap
        };
        let value = |constant| i64::from(self.metrics.constant(constant));
        let thickness = value(MathConstant::RadicalRuleThickness).max(0);
        // The gap and the line, converted together.
        let above = fx(value(gap) + thickness, size, units);
        let inside = self.cells[radicand].shape;
        let ink = inside.reach.unwrap_or(Reach { top: 0, bottom: 0 });
        let need = ink.top - ink.bottom + above;
        // In design units, rounded up.
        let wanted = -(-i64::from(need) * units).div_euclid(size.into());
        let sign = self.tall('√', size, wanted);
        let own = sign.reach();
        let height = own.top - own.bottom;
        // Half of what the sign is too high goes above the radicand.
        let excess = (height - need).max(0) / 2;
        let rise = pixels_up(bound(ink.top + above + excess - own.top));
        let (top, bottom) = (bound(own.top + rise), bound(own.bottom + rise));

        let mut ascent = bound(top + self.constant(MathConstant::RadicalExtraAscender, size));
        let mut left = 0;
        // Where the degree ends, which can be behind the radicand.
        let mut degree_end = 0;
        if let Some(degree) = degree {
            let shape = self.cells[degree].shape;
            let width = shape.leaning_width();
            let before = self.constant(MathConstant::RadicalKernBeforeDegree, size);
            let after = self.constant(MathConstant::RadicalKernAfterDegree, size);
            let before = before.max(0);
            degree_end = bound(before + width);
            left = bound(degree_end + after.max(-width));
            let raise = self
                .metrics
                .constant(MathConstant::RadicalDegreeBottomRaisePercent);
            let raise = fx(raise.into(), height, 100);
            let below = shape.reach.map_or(0, |ink| ink.bottom);
            let up = pixels_up(bound(bottom + raise - below));
            self.place(degree, before, up);
            if let Some(ink) = shape.reach {
                ascent = ascent.max(bound(ink.top + up));
            }
        }

        let sign = self.draw_tall(&sign, size, left, rise)?;
        let start = bound(left + sign.width);
        let width = inside.leaning_width();
        self.place(radicand, start, 0);
        self.draw(Drawn::Rule(Area {
            left: bound(start - INTO_THE_SIGN),
            top,
            width: bound(width + INTO_THE_SIGN),
            height: fx(thickness, size, units),
        }))?;
        Ok(Shape {
            width: bound(start + width).max(degree_end),
            reach: Some(Reach {
                top: ascent,
                bottom: bottom.min(ink.bottom),
            }),
            boxed: true,
            ..Shape::default()
        })
    }
}
