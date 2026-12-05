//! Pure safe pixel row copy helper for sealing client buffers into
//! `Rgba8Premul` private copies.

use core::cmp::min;

use alloc::vec;
use kosmo_types::{BufferDesc, Damage, DamageRect, PixelFormat, convert};

/// Why [`copy_rect_rows`] or [`copy_rows`] failed without finishing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CopyError {
    /// `source_bytes` is shorter than `source.byte_len()`.
    SourceLength,
    /// `target_bytes.len()` does not equal `target.byte_len()`.
    TargetLength,
    /// `target.format()` is not [`PixelFormat::Rgba8Premul`].
    UnsupportedTargetFormat,
    /// `damage` does not match `source`'s dimensions or clipped rectangle
    /// representation.
    DamageMismatch,
    /// A rectangle inside `damage` does not fit within `source`.
    OutsideSource,
}

/// Copies the pixels of `rect` from `source_bytes` (described by `source`)
/// into `target_bytes` (an [`PixelFormat::Rgba8Premul`] private copy
/// described by `target`), aligned at `(0, 0)` and clipped to `target`.
///
/// Pixels of `rect` beyond `target` are clipped; pixels of `target`
/// outside `rect` remain untouched. When `source.format()` is
/// `Rgba8Premul`, damaged row segments are copied directly with checked
/// slice indexing; otherwise each damaged row segment is copied into a
/// private staging row and converted through [`kosmo_types::convert`].
pub fn copy_rect_rows(
    source: BufferDesc,
    source_bytes: &[u8],
    rect: DamageRect,
    target: BufferDesc,
    target_bytes: &mut [u8],
) -> Result<(), CopyError> {
    validate_buffers(source, source_bytes, target, target_bytes)?;
    copy_clipped_rect(source, source_bytes, rect, target, target_bytes)
}

/// Copies every rectangle of `damage` from `source_bytes` (described by
/// `source`) into `target_bytes` (an [`PixelFormat::Rgba8Premul`] private
/// copy described by `target`), aligned at `(0, 0)` and clipped to
/// `target`.
///
/// ```
/// use kosmo_surface::copy_rows;
/// use kosmo_types::{BufferDesc, Damage, PixelFormat};
///
/// let src_desc = BufferDesc::new(2, 1, 8, PixelFormat::Rgba8Premul).unwrap();
/// let dst_desc = BufferDesc::new(2, 1, 8, PixelFormat::Rgba8Premul).unwrap();
/// let src = [10_u8, 20, 30, 255, 40, 50, 60, 255];
/// let mut dst = [0_u8, 0, 0, 255, 0, 0, 0, 255];
/// let mut damage = Damage::new(src_desc);
/// damage.add(1, 0, 1, 1);
/// copy_rows(src_desc, &src, &damage, dst_desc, &mut dst).unwrap();
/// assert_eq!(dst, [0, 0, 0, 255, 40, 50, 60, 255]);
/// ```
pub fn copy_rows(
    source: BufferDesc,
    source_bytes: &[u8],
    damage: &Damage,
    target: BufferDesc,
    target_bytes: &mut [u8],
) -> Result<(), CopyError> {
    validate_buffers(source, source_bytes, target, target_bytes)?;
    let mut expected = Damage::new(source);
    for rect in damage.rects() {
        expected.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    if &expected != damage {
        return Err(CopyError::DamageMismatch);
    }
    for &rect in damage.rects() {
        copy_clipped_rect(source, source_bytes, rect, target, target_bytes)?;
    }
    Ok(())
}

fn validate_buffers(
    source: BufferDesc,
    source_bytes: &[u8],
    target: BufferDesc,
    target_bytes: &mut [u8],
) -> Result<(), CopyError> {
    let source_len = usize::try_from(source.byte_len()).map_err(|_| CopyError::SourceLength)?;
    if source_bytes.len() < source_len {
        return Err(CopyError::SourceLength);
    }
    if target.format() != PixelFormat::Rgba8Premul {
        return Err(CopyError::UnsupportedTargetFormat);
    }
    let target_len = usize::try_from(target.byte_len()).map_err(|_| CopyError::TargetLength)?;
    if target_bytes.len() != target_len {
        return Err(CopyError::TargetLength);
    }
    Ok(())
}

fn copy_clipped_rect(
    source: BufferDesc,
    source_bytes: &[u8],
    rect: DamageRect,
    target: BufferDesc,
    target_bytes: &mut [u8],
) -> Result<(), CopyError> {
    let src_right = rect
        .x()
        .checked_add(rect.width())
        .ok_or(CopyError::OutsideSource)?;
    let src_bottom = rect
        .y()
        .checked_add(rect.height())
        .ok_or(CopyError::OutsideSource)?;
    if src_right > source.width() || src_bottom > source.height() {
        return Err(CopyError::OutsideSource);
    }
    if rect.x() >= target.width() || rect.y() >= target.height() {
        return Ok(());
    }
    let clipped_w = min(rect.width(), target.width() - rect.x());
    let clipped_h = min(rect.height(), target.height() - rect.y());
    let Some(clipped) = DamageRect::new(rect.x(), rect.y(), clipped_w, clipped_h) else {
        return Ok(());
    };

    if source.format() == PixelFormat::Rgba8Premul {
        let bpp = usize::try_from(source.format().bytes_per_pixel())
            .map_err(|_| CopyError::OutsideSource)?;
        let row_bytes = usize::try_from(clipped.width())
            .ok()
            .and_then(|w| w.checked_mul(bpp))
            .ok_or(CopyError::OutsideSource)?;
        let x_off = usize::try_from(clipped.x())
            .ok()
            .and_then(|x| x.checked_mul(bpp))
            .ok_or(CopyError::OutsideSource)?;
        let src_stride = usize::try_from(source.stride()).map_err(|_| CopyError::SourceLength)?;
        let dst_stride = usize::try_from(target.stride()).map_err(|_| CopyError::TargetLength)?;
        for row in 0..clipped.height() {
            let y = clipped
                .y()
                .checked_add(row)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(CopyError::OutsideSource)?;
            let src_start = y
                .checked_mul(src_stride)
                .and_then(|base| base.checked_add(x_off))
                .ok_or(CopyError::OutsideSource)?;
            let src_end = src_start
                .checked_add(row_bytes)
                .ok_or(CopyError::OutsideSource)?;
            let dst_start = y
                .checked_mul(dst_stride)
                .and_then(|base| base.checked_add(x_off))
                .ok_or(CopyError::TargetLength)?;
            let dst_end = dst_start
                .checked_add(row_bytes)
                .ok_or(CopyError::TargetLength)?;
            let src_slice = source_bytes
                .get(src_start..src_end)
                .ok_or(CopyError::SourceLength)?;
            let dst_slice = target_bytes
                .get_mut(dst_start..dst_end)
                .ok_or(CopyError::TargetLength)?;
            dst_slice.copy_from_slice(src_slice);
        }
        return Ok(());
    }

    let bpp = source.format().bytes_per_pixel();
    let row_stride = clipped
        .width()
        .checked_mul(bpp)
        .ok_or(CopyError::OutsideSource)?;
    let row_desc = BufferDesc::new(clipped.width(), 1, row_stride, source.format())
        .map_err(|_| CopyError::OutsideSource)?;
    let row_len = usize::try_from(row_stride).map_err(|_| CopyError::OutsideSource)?;
    let mut row_buf = vec![0_u8; row_len];
    let src_stride = usize::try_from(source.stride()).map_err(|_| CopyError::SourceLength)?;
    let x_off = usize::try_from(clipped.x())
        .ok()
        .and_then(|x| usize::try_from(bpp).ok().and_then(|b| x.checked_mul(b)))
        .ok_or(CopyError::OutsideSource)?;
    let unit_rect = DamageRect::new(0, 0, clipped.width(), 1).ok_or(CopyError::OutsideSource)?;
    for row in 0..clipped.height() {
        let y_u32 = clipped
            .y()
            .checked_add(row)
            .ok_or(CopyError::OutsideSource)?;
        let y = usize::try_from(y_u32).map_err(|_| CopyError::OutsideSource)?;
        let src_start = y
            .checked_mul(src_stride)
            .and_then(|base| base.checked_add(x_off))
            .ok_or(CopyError::OutsideSource)?;
        let src_end = src_start
            .checked_add(row_len)
            .ok_or(CopyError::OutsideSource)?;
        let src_slice = source_bytes
            .get(src_start..src_end)
            .ok_or(CopyError::SourceLength)?;
        row_buf.copy_from_slice(src_slice);
        convert(
            row_desc,
            &row_buf,
            unit_rect,
            target,
            target_bytes,
            clipped.x(),
            y_u32,
        )
        .map_err(|_| CopyError::OutsideSource)?;
    }
    Ok(())
}
