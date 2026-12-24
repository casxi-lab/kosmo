//! The marks of kosmo itself: the holes of a line that misses something, and
//! the line below an error.

use kosmo_math_model::HoleKind;

use crate::metrics::MathConstant;
use crate::sizes::{bound, fx};
use crate::tree::{Area, Drawn, Engine, Reach, Shape, TooLarge};

impl Engine<'_> {
    /// A hole of the kind `kind`: a frame for an operand and whatever else
    /// has a value, a bar for an operator and the bracket itself for a right
    /// bracket.
    pub(crate) fn hole(&mut self, index: usize, kind: HoleKind) -> Result<Shape, TooLarge> {
        let size = self.size(index);
        // As high as the marks of a line of input, 9/16 em.
        let height = fx(9, size, 16);
        let reach = Some(Reach {
            top: height,
            bottom: 0,
        });
        match kind {
            HoleKind::MissingRightBracket => self.token(index, ")"),
            HoleKind::MissingOperator => {
                let units = self.units(0);
                let thickness = self.metrics.constant(MathConstant::FractionRuleThickness);
                let thickness = i64::from(thickness.max(0));
                self.draw(Drawn::Rule(Area {
                    left: fx(2, size, 18),
                    top: height,
                    width: fx(thickness, size, units),
                    height,
                }))?;
                Ok(Shape {
                    // The thickness and 2/9 em, converted together.
                    width: fx(18 * thickness + 4 * units, size, 18 * units),
                    reach,
                    ..Shape::default()
                })
            }
            _ => {
                // Half an em and 1/18 em on each side, converted together.
                let (width, side) = (fx(11, size, 18), fx(1, size, 18));
                self.draw(Drawn::Hole(Area {
                    left: side,
                    top: height,
                    width: width - 2 * side,
                    height,
                }))?;
                Ok(Shape {
                    width,
                    reach,
                    ..Shape::default()
                })
            }
        }
    }

    /// Draws the line below what the error mark `index` is around, which has
    /// the shape `shape`: as thick as a fraction line and as far below the
    /// ink, or the baseline where no ink is below it. It is not in the shape
    /// of the mark, so a mark moves nothing.
    pub(crate) fn underline(&mut self, index: usize, shape: &Shape) -> Result<(), TooLarge> {
        let thickness = self.constant(MathConstant::FractionRuleThickness, self.size(index));
        let thickness = thickness.max(0);
        let below = shape.reach.map_or(0, |ink| ink.bottom).min(0);
        self.draw(Drawn::Rule(Area {
            left: 0,
            top: bound(below - thickness),
            width: shape.width,
            height: thickness,
        }))
    }
}
