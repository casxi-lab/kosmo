//! The sizes of a formula, and the rounding of lengths.

use kosmo_types::Fx;

use crate::metrics::{MathConstant, MathMetrics};

/// The largest layout coordinate, 2^18 pixels in 1/64 pixel. Every length
/// and every coordinate of the engine is cut to it.
pub(crate) const MOST: i32 = 1 << 24;

/// The least size of a script that [`MathSizes::scaled`] gives, 8 pixels.
const LEAST_SCRIPT: i32 = 512;

/// The sizes of a formula at the script levels 0, 1 and 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MathSizes {
    levels: [Fx; 3],
}

impl MathSizes {
    /// The sizes `levels`, for the levels 0, 1 and 2. A size below 1/64
    /// pixel counts as 1/64 pixel and one above 2^18 pixels as 2^18 pixels.
    pub fn new(levels: [Fx; 3]) -> MathSizes {
        MathSizes {
            levels: levels.map(|size| Fx::from_units(size.units().clamp(1, MOST))),
        }
    }

    /// The size `root` for level 0 and the sizes of the scripts by the two
    /// percentages of the font, each taken of `root` and at least 8 pixels.
    pub fn scaled(root: Fx, metrics: &dyn MathMetrics) -> MathSizes {
        let [root, ..] = MathSizes::new([root; 3]).levels;
        let script = |percent| {
            let percent = i64::from(metrics.constant(percent));
            Fx::from_units(fx(percent, root.units(), 100).max(LEAST_SCRIPT))
        };
        MathSizes::new([
            root,
            script(MathConstant::ScriptPercentScaleDown),
            script(MathConstant::ScriptScriptPercentScaleDown),
        ])
    }

    /// The sizes one step smaller, for a formula that is too wide: those of
    /// the levels 1, 2 and 2.
    pub const fn smaller(self) -> MathSizes {
        let [_, first, second] = self.levels;
        MathSizes {
            levels: [first, second, second],
        }
    }

    /// The size at the script level `level`; a greater level counts as 2.
    pub const fn at(self, level: u8) -> Fx {
        let [root, first, second] = self.levels;
        match level {
            0 => root,
            1 => first,
            _ => second,
        }
    }
}

/// `length` of which `units` make an em, at the size `size` in 1/64 pixel:
/// rounded to the nearest 1/64 pixel, with ties towards positive infinity,
/// and cut to [`MOST`]. `units` is positive and below 2^25, so a length for
/// which `i64` is too small is one that is cut.
pub(crate) fn fx(length: i64, size: i32, units: i64) -> i32 {
    let length = length.saturating_mul(2 * i64::from(size));
    let length = length.saturating_add(units).div_euclid(2 * units);
    // Within the range of `i32` after the cut.
    length.clamp(i64::from(-MOST), i64::from(MOST)) as i32
}

/// `length`, a sum of a few lengths, cut to [`MOST`].
pub(crate) fn bound(length: i32) -> i32 {
    length.clamp(-MOST, MOST)
}

/// Half of `twice` rounded to the nearest whole pixel, with ties up.
pub(crate) fn half_in_pixels(twice: i32) -> i32 {
    let pixel = Fx::UNITS_PER_PIXEL;
    (twice + pixel).div_euclid(2 * pixel) * pixel
}

/// `length` rounded up to a whole pixel.
pub(crate) fn pixels_up(length: i32) -> i32 {
    -(-length).div_euclid(Fx::UNITS_PER_PIXEL) * Fx::UNITS_PER_PIXEL
}
