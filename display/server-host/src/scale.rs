//! Integer nearest-neighbor pixel scaling from `Xrgb8888` scanout rows into
//! `softbuffer`'s `0x00RRGGBB` `u32` buffer format.

use std::num::NonZeroU32;

use kosmo_server::ScanoutRect;
use kosmo_types::PixelFormat;

/// Validation error returned by [`scaled_dimensions`] or
/// [`scale_xrgb8888_to_softbuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScaleError {
    /// Scale factor was zero.
    InvalidScale,
    /// Width or height was zero or overflowed integer multiplication.
    InvalidDimensions,
    /// Source row stride was smaller than `width * 4`.
    InvalidStride,
    /// Source byte slice was shorter than required by `(height, src_stride)`.
    SourceTooShort,
    /// Destination pixel slice did not equal `(width * scale) * (height * scale)`.
    DestinationLengthMismatch,
}

/// Computes `(width * scale, height * scale)` with overflow checking.
pub fn scaled_dimensions(width: u32, height: u32, scale: u32) -> Result<(u32, u32), ScaleError> {
    if scale == 0 {
        return Err(ScaleError::InvalidScale);
    }
    if width == 0 || height == 0 {
        return Err(ScaleError::InvalidDimensions);
    }
    let dst_w = width
        .checked_mul(scale)
        .ok_or(ScaleError::InvalidDimensions)?;
    let dst_h = height
        .checked_mul(scale)
        .ok_or(ScaleError::InvalidDimensions)?;
    Ok((dst_w, dst_h))
}

/// Scales a [`ScanoutRect`] by `scale` into a [`softbuffer::Rect`], returning
/// `None` if `scale == 0`, dimensions are zero, or multiplication overflows.
pub fn scale_damage_rect(rect: ScanoutRect, scale: u32) -> Option<softbuffer::Rect> {
    if scale == 0 {
        return None;
    }
    let x = rect.x.checked_mul(scale)?;
    let y = rect.y.checked_mul(scale)?;
    let width = NonZeroU32::new(rect.width.checked_mul(scale)?)?;
    let height = NonZeroU32::new(rect.height.checked_mul(scale)?)?;
    Some(softbuffer::Rect {
        x,
        y,
        width,
        height,
    })
}

/// Scales an `Xrgb8888` (`[B, G, R, X]`) image of size `width x height` and
/// byte stride `src_stride` by integer `scale >= 1` using nearest-neighbor
/// replication into `dst` (`0x00RRGGBB` per pixel).
pub fn scale_xrgb8888_to_softbuffer(
    width: u32,
    height: u32,
    src_stride: u32,
    src: &[u8],
    scale: u32,
    dst: &mut [u32],
) -> Result<(), ScaleError> {
    let (dst_w, dst_h) = scaled_dimensions(width, height, scale)?;
    let bpp = PixelFormat::Xrgb8888.bytes_per_pixel();
    let row_bytes = width.checked_mul(bpp).ok_or(ScaleError::InvalidStride)?;
    if src_stride < row_bytes {
        return Err(ScaleError::InvalidStride);
    }
    let required_src = (height - 1)
        .checked_mul(src_stride)
        .and_then(|v| v.checked_add(row_bytes))
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(ScaleError::SourceTooShort)?;
    if src.len() < required_src {
        return Err(ScaleError::SourceTooShort);
    }

    let expected_dst = usize::try_from(dst_w)
        .ok()
        .and_then(|w| usize::try_from(dst_h).ok().and_then(|h| w.checked_mul(h)))
        .ok_or(ScaleError::InvalidDimensions)?;
    if dst.len() != expected_dst {
        return Err(ScaleError::DestinationLengthMismatch);
    }

    let scale_us = usize::try_from(scale).map_err(|_| ScaleError::InvalidScale)?;
    let src_stride_us = usize::try_from(src_stride).map_err(|_| ScaleError::InvalidStride)?;
    let row_len = usize::try_from(row_bytes).map_err(|_| ScaleError::InvalidStride)?;
    let dst_w_us = usize::try_from(dst_w).map_err(|_| ScaleError::InvalidDimensions)?;

    for sy in 0..usize::try_from(height).map_err(|_| ScaleError::InvalidDimensions)? {
        let src_row_start = sy
            .checked_mul(src_stride_us)
            .ok_or(ScaleError::SourceTooShort)?;
        let src_row_end = src_row_start
            .checked_add(row_len)
            .ok_or(ScaleError::SourceTooShort)?;
        let src_row = src
            .get(src_row_start..src_row_end)
            .ok_or(ScaleError::SourceTooShort)?;

        let first_dst_y = sy
            .checked_mul(scale_us)
            .ok_or(ScaleError::InvalidDimensions)?;
        let first_dst_start = first_dst_y
            .checked_mul(dst_w_us)
            .ok_or(ScaleError::InvalidDimensions)?;
        let first_dst_end = first_dst_start
            .checked_add(dst_w_us)
            .ok_or(ScaleError::InvalidDimensions)?;

        {
            let first_row = dst
                .get_mut(first_dst_start..first_dst_end)
                .ok_or(ScaleError::DestinationLengthMismatch)?;
            for (sx, px) in src_row.as_chunks::<4>().0.iter().enumerate() {
                let packed = (u32::from(px[2]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[0]);
                let dst_x = sx
                    .checked_mul(scale_us)
                    .ok_or(ScaleError::InvalidDimensions)?;
                let dst_x_end = dst_x
                    .checked_add(scale_us)
                    .ok_or(ScaleError::InvalidDimensions)?;
                if let Some(span) = first_row.get_mut(dst_x..dst_x_end) {
                    span.fill(packed);
                }
            }
        }

        for rep in 1..scale_us {
            let copy_start = first_dst_start
                .checked_add(
                    rep.checked_mul(dst_w_us)
                        .ok_or(ScaleError::InvalidDimensions)?,
                )
                .ok_or(ScaleError::InvalidDimensions)?;
            let copy_end = copy_start
                .checked_add(dst_w_us)
                .ok_or(ScaleError::InvalidDimensions)?;
            if copy_end <= dst.len() {
                dst.copy_within(first_dst_start..first_dst_end, copy_start);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_1_converts_bgrx_to_00rrggbb_ignoring_x() {
        // Pixel 0: B=0x11, G=0x22, R=0x33, X=0xAA -> 0x00332211
        // Pixel 1: B=0x44, G=0x55, R=0x66, X=0x00 -> 0x00665544
        // Padded stride: 12 bytes per row (4 bytes padding).
        let src = [
            0x11, 0x22, 0x33, 0xAA, 0x44, 0x55, 0x66, 0x00, 0xDE, 0xAD, 0xBE, 0xEF,
        ];
        let mut dst = [0_u32; 2];
        scale_xrgb8888_to_softbuffer(2, 1, 12, &src, 1, &mut dst).unwrap();
        assert_eq!(dst, [0x0033_2211, 0x0066_5544]);
    }

    #[test]
    fn scale_2_and_3_replicate_pixels_in_both_axes() {
        // 2x2 image: [R, G; B, W]
        let r = [0x00, 0x00, 0xFF, 0xFF];
        let g = [0x00, 0xFF, 0x00, 0xFF];
        let b = [0xFF, 0x00, 0x00, 0xFF];
        let w = [0xFF, 0xFF, 0xFF, 0xFF];
        let mut src = Vec::new();
        src.extend_from_slice(&r);
        src.extend_from_slice(&g);
        src.extend_from_slice(&b);
        src.extend_from_slice(&w);

        let mut dst2 = vec![0_u32; 16];
        scale_xrgb8888_to_softbuffer(2, 2, 8, &src, 2, &mut dst2).unwrap();
        let rr = 0x00FF_0000;
        let gg = 0x0000_FF00;
        let bb = 0x0000_00FF;
        let ww = 0x00FF_FFFF;
        assert_eq!(
            dst2,
            vec![
                rr, rr, gg, gg, // row 0
                rr, rr, gg, gg, // row 1
                bb, bb, ww, ww, // row 2
                bb, bb, ww, ww, // row 3
            ]
        );

        let mut dst3 = vec![0_u32; 36];
        scale_xrgb8888_to_softbuffer(2, 2, 8, &src, 3, &mut dst3).unwrap();
        assert_eq!(dst3[0], rr);
        assert_eq!(dst3[2], rr);
        assert_eq!(dst3[3], gg);
        assert_eq!(dst3[18], bb);
        assert_eq!(dst3[35], ww);
    }

    #[test]
    fn scale_damage_rect_scales_or_rejects_invalid_inputs() {
        let rect = ScanoutRect::new(3, 5, 10, 20);
        let scaled = scale_damage_rect(rect, 2).unwrap();
        assert_eq!(scaled.x, 6);
        assert_eq!(scaled.y, 10);
        assert_eq!(scaled.width.get(), 20);
        assert_eq!(scaled.height.get(), 40);

        assert!(scale_damage_rect(rect, 0).is_none());
        assert!(scale_damage_rect(ScanoutRect::new(0, 0, 0, 4), 2).is_none());
        assert!(scale_damage_rect(ScanoutRect::new(u32::MAX, 0, 1, 1), 2).is_none());
    }

    #[test]
    fn rejects_invalid_scale_stride_and_buffer_lengths() {
        let src = [0_u8; 8];
        let mut dst = [0_u32; 2];
        assert_eq!(
            scale_xrgb8888_to_softbuffer(2, 1, 8, &src, 0, &mut dst),
            Err(ScaleError::InvalidScale)
        );
        assert_eq!(
            scale_xrgb8888_to_softbuffer(0, 1, 8, &src, 1, &mut dst),
            Err(ScaleError::InvalidDimensions)
        );
        assert_eq!(
            scale_xrgb8888_to_softbuffer(2, 1, 4, &src, 1, &mut dst),
            Err(ScaleError::InvalidStride)
        );
        assert_eq!(
            scale_xrgb8888_to_softbuffer(2, 1, 8, &src[..7], 1, &mut dst),
            Err(ScaleError::SourceTooShort)
        );
        assert_eq!(
            scale_xrgb8888_to_softbuffer(2, 1, 8, &src, 1, &mut dst[..1]),
            Err(ScaleError::DestinationLengthMismatch)
        );
    }
}
