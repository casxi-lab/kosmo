//! Pure-integer output rotation and rational nearest-neighbor scaling.
//!
//! Converts a composited logical output [`FrameBuffer`] into its physical
//! scan-out pixel layout for any combination of `(resolution, transform, scale)`
//! without floating-point arithmetic.

use crate::buffer::{FrameBuffer, FrameError};

/// Clockwise output rotation applied during scan-out projection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OutputTransform {
    /// Upright orientation (`0` degrees).
    #[default]
    Normal = 0,
    /// Rotated `90` degrees clockwise (swaps physical width and height).
    Rotate90 = 1,
    /// Rotated `180` degrees.
    Rotate180 = 2,
    /// Rotated `270` degrees clockwise (swaps physical width and height).
    Rotate270 = 3,
}

impl OutputTransform {
    /// Decodes a canonical `0..=3` rotation code.
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Normal),
            1 => Some(Self::Rotate90),
            2 => Some(Self::Rotate180),
            3 => Some(Self::Rotate270),
            _ => None,
        }
    }

    /// Encodes the transform as its canonical `0..=3` rotation code.
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    /// Returns `true` for [`Self::Normal`].
    pub const fn is_identity(self) -> bool {
        matches!(self, Self::Normal)
    }

    /// Returns `true` when the transform swaps horizontal and vertical axes.
    pub const fn swaps_axes(self) -> bool {
        matches!(self, Self::Rotate90 | Self::Rotate270)
    }
}

/// Positive rational output scale factor `num / den`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputScale {
    num: u32,
    den: u32,
}

impl Default for OutputScale {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl OutputScale {
    /// Unit `1/1` scale factor.
    pub const IDENTITY: Self = Self { num: 1, den: 1 };

    /// Constructs a validated positive rational scale `num / den`.
    pub const fn new(num: u32, den: u32) -> Result<Self, TransformError> {
        if num == 0 || den == 0 {
            return Err(TransformError::InvalidScale);
        }
        Ok(Self { num, den })
    }

    /// Scale numerator (`>= 1`).
    pub const fn num(self) -> u32 {
        self.num
    }

    /// Scale denominator (`>= 1`).
    pub const fn den(self) -> u32 {
        self.den
    }

    /// Returns `true` when `num == den` (exact `1:1` scaling).
    pub const fn is_identity(self) -> bool {
        self.num == self.den
    }

    /// Computes upright scaled dimensions `ceil(logical * num / den)` using
    /// exact integer arithmetic.
    pub fn scaled_dimensions(
        self,
        logical_width: u32,
        logical_height: u32,
    ) -> Result<(u32, u32), TransformError> {
        if logical_width == 0 || logical_height == 0 {
            return Err(TransformError::EmptyDimensions);
        }
        let sw = scale_axis_ceil(logical_width, self.num, self.den)?;
        let sh = scale_axis_ceil(logical_height, self.num, self.den)?;
        Ok((sw, sh))
    }
}

/// Error returned while computing or applying an output transform and scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransformError {
    /// Scale numerator or denominator was zero.
    InvalidScale,
    /// Logical width or height was zero.
    EmptyDimensions,
    /// Scaled or physical dimensions overflowed `u32` or buffer limits.
    DimensionOverflow,
    /// Allocating the projected physical framebuffer failed.
    Frame(FrameError),
}

impl From<FrameError> for TransformError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

fn scale_axis_ceil(len: u32, num: u32, den: u32) -> Result<u32, TransformError> {
    if num == 0 || den == 0 {
        return Err(TransformError::InvalidScale);
    }
    let prod = u64::from(len)
        .checked_mul(u64::from(num))
        .ok_or(TransformError::DimensionOverflow)?;
    let num_rounded = prod
        .checked_add(u64::from(den) - 1)
        .ok_or(TransformError::DimensionOverflow)?;
    let scaled = num_rounded / u64::from(den);
    if scaled == 0 {
        return Err(TransformError::EmptyDimensions);
    }
    u32::try_from(scaled).map_err(|_| TransformError::DimensionOverflow)
}

/// Computes physical scan-out `(width, height)` for a logical resolution after
/// applying `scale` and `transform`.
pub fn physical_dimensions(
    logical_width: u32,
    logical_height: u32,
    transform: OutputTransform,
    scale: OutputScale,
) -> Result<(u32, u32), TransformError> {
    let (sw, sh) = scale.scaled_dimensions(logical_width, logical_height)?;
    if transform.swaps_axes() {
        Ok((sh, sw))
    } else {
        Ok((sw, sh))
    }
}

/// Projects a composited logical [`FrameBuffer`] into its physical pixel layout
/// using exact pure-integer rational nearest-neighbor scaling and clockwise
/// rotation.
///
/// The identity pair `(OutputTransform::Normal, num == den)` returns an exact
/// clone of `logical` without re-sampling.
pub fn transform_and_scale_framebuffer(
    logical: &FrameBuffer,
    transform: OutputTransform,
    scale: OutputScale,
) -> Result<FrameBuffer, TransformError> {
    let desc = logical.desc();
    let lw = desc.width();
    let lh = desc.height();
    if lw == 0 || lh == 0 {
        return Err(TransformError::EmptyDimensions);
    }
    if transform.is_identity() && scale.is_identity() {
        return Ok(logical.clone());
    }

    let (sw, sh) = scale.scaled_dimensions(lw, lh)?;
    let (pw, ph) = if transform.swaps_axes() {
        (sh, sw)
    } else {
        (sw, sh)
    };
    let mut out = FrameBuffer::new_opaque_black(pw, ph)?;
    let dst_stride = out.desc().stride() as usize;
    let src_stride = desc.stride() as usize;
    let src_bytes = logical.bytes();
    let dst_bytes = out.bytes_mut();

    let num_u64 = u64::from(scale.num);
    let den_u64 = u64::from(scale.den);
    let max_lx = u64::from(lw - 1);
    let max_ly = u64::from(lh - 1);

    for py in 0..ph {
        let dst_row = (py as usize) * dst_stride;
        for px in 0..pw {
            let (sx, sy) = match transform {
                OutputTransform::Normal => (px, py),
                OutputTransform::Rotate90 => (py, sh - 1 - px),
                OutputTransform::Rotate180 => (sw - 1 - px, sh - 1 - py),
                OutputTransform::Rotate270 => (sw - 1 - py, px),
            };
            let lx = ((u64::from(sx) * den_u64) / num_u64).min(max_lx) as usize;
            let ly = ((u64::from(sy) * den_u64) / num_u64).min(max_ly) as usize;
            let src_off = ly * src_stride + lx * 4;
            let dst_off = dst_row + (px as usize) * 4;
            if let (Some(src_px), Some(dst_px)) = (
                src_bytes.get(src_off..src_off + 4),
                dst_bytes.get_mut(dst_off..dst_off + 4),
            ) {
                dst_px.copy_from_slice(src_px);
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_validation_and_ratio_equivalence() {
        assert_eq!(OutputScale::new(0, 1), Err(TransformError::InvalidScale));
        assert_eq!(OutputScale::new(1, 0), Err(TransformError::InvalidScale));
        assert_eq!(OutputScale::new(0, 0), Err(TransformError::InvalidScale));

        let s_3_2 = OutputScale::new(3, 2).unwrap_or(OutputScale::IDENTITY);
        let s_180_120 = OutputScale::new(180, 120).unwrap_or(OutputScale::IDENTITY);
        assert_eq!(
            s_3_2.scaled_dimensions(80, 48),
            s_180_120.scaled_dimensions(80, 48)
        );
        assert_eq!(s_3_2.scaled_dimensions(80, 48), Ok((120, 72)));

        let s_2_1 = OutputScale::new(2, 1).unwrap_or(OutputScale::IDENTITY);
        let s_240_120 = OutputScale::new(240, 120).unwrap_or(OutputScale::IDENTITY);
        assert_eq!(
            physical_dimensions(96, 64, OutputTransform::Rotate270, s_2_1),
            Ok((128, 192))
        );
        assert_eq!(
            physical_dimensions(96, 64, OutputTransform::Rotate270, s_240_120),
            Ok((128, 192))
        );
        assert_eq!(
            OutputScale::new(u32::MAX, 1)
                .unwrap_or(OutputScale::IDENTITY)
                .scaled_dimensions(u32::MAX, 1),
            Err(TransformError::DimensionOverflow)
        );
    }

    #[test]
    fn rotation_maps_top_left_corner_clockwise() {
        let mut fb = FrameBuffer::new_opaque_black(4, 2).unwrap_or_else(|_| unreachable!());
        fb.bytes_mut()[0..4].copy_from_slice(&[255, 0, 0, 255]); // (0, 0) red

        let r90 =
            transform_and_scale_framebuffer(&fb, OutputTransform::Rotate90, OutputScale::IDENTITY)
                .unwrap_or_else(|_| unreachable!());
        assert_eq!((r90.desc().width(), r90.desc().height()), (2, 4));
        assert_eq!(r90.pixel_or_black(1, 0), [255, 0, 0, 255]);

        let r180 =
            transform_and_scale_framebuffer(&fb, OutputTransform::Rotate180, OutputScale::IDENTITY)
                .unwrap_or_else(|_| unreachable!());
        assert_eq!((r180.desc().width(), r180.desc().height()), (4, 2));
        assert_eq!(r180.pixel_or_black(3, 1), [255, 0, 0, 255]);

        let r270 =
            transform_and_scale_framebuffer(&fb, OutputTransform::Rotate270, OutputScale::IDENTITY)
                .unwrap_or_else(|_| unreachable!());
        assert_eq!((r270.desc().width(), r270.desc().height()), (2, 4));
        assert_eq!(r270.pixel_or_black(0, 3), [255, 0, 0, 255]);
    }

    #[test]
    fn unreduced_rational_scales_produce_identical_pixels() {
        let mut fb = FrameBuffer::new_opaque_black(8, 6).unwrap_or_else(|_| unreachable!());
        for y in 0..6_u32 {
            for x in 0..8_u32 {
                let off = ((y * 8 + x) * 4) as usize;
                fb.bytes_mut()[off..off + 4].copy_from_slice(&[
                    (x * 30) as u8,
                    (y * 40) as u8,
                    128,
                    255,
                ]);
            }
        }
        let a = transform_and_scale_framebuffer(
            &fb,
            OutputTransform::Rotate90,
            OutputScale::new(3, 2).unwrap_or(OutputScale::IDENTITY),
        )
        .unwrap_or_else(|_| unreachable!());
        let b = transform_and_scale_framebuffer(
            &fb,
            OutputTransform::Rotate90,
            OutputScale::new(180, 120).unwrap_or(OutputScale::IDENTITY),
        )
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(a, b);
    }
}
