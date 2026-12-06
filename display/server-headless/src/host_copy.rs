//! Bounds-checked pixel copy from a read-only shared-memory mapping into
//! server-private buffers.

#![allow(
    unsafe_code,
    reason = "reads validated read-only client shared-memory mappings into server-private destination slices"
)]

use kosmo_server::{CopyFault, CopySource};

use crate::host_mmap::ReadOnlyMapping;

/// Copies `src.height` rows of `src.width * src.bytes_per_pixel` bytes from
/// `mapping` into `dst`, checking every offset and length before reading.
pub fn copy_rows(
    mapping: &ReadOnlyMapping,
    src: CopySource,
    dst: &mut [u8],
    dst_stride: u32,
) -> Result<(), CopyFault> {
    if src.width == 0 || src.height == 0 || src.bytes_per_pixel == 0 {
        return Err(CopyFault::OutOfBounds);
    }
    let row_bytes = src
        .width
        .checked_mul(src.bytes_per_pixel)
        .ok_or(CopyFault::OutOfBounds)?;
    let x_bytes = src
        .x
        .checked_mul(src.bytes_per_pixel)
        .ok_or(CopyFault::OutOfBounds)?;
    let row_end_in_stride = x_bytes
        .checked_add(row_bytes)
        .ok_or(CopyFault::OutOfBounds)?;
    if src.stride < row_end_in_stride || dst_stride < row_bytes {
        return Err(CopyFault::OutOfBounds);
    }

    let row_len = usize::try_from(row_bytes).map_err(|_| CopyFault::OutOfBounds)?;
    let x_off = u64::from(x_bytes);
    let src_stride_u64 = u64::from(src.stride);
    let dst_stride_us = usize::try_from(dst_stride).map_err(|_| CopyFault::OutOfBounds)?;
    let map_len = mapping.len();

    for row in 0..src.height {
        let src_y = u64::from(src.y)
            .checked_add(u64::from(row))
            .ok_or(CopyFault::OutOfBounds)?;
        let row_off = src_y
            .checked_mul(src_stride_u64)
            .ok_or(CopyFault::OutOfBounds)?;
        let src_start_u64 = src
            .offset
            .checked_add(row_off)
            .and_then(|v| v.checked_add(x_off))
            .ok_or(CopyFault::OutOfBounds)?;
        let src_start = usize::try_from(src_start_u64).map_err(|_| CopyFault::OutOfBounds)?;
        let src_end = src_start
            .checked_add(row_len)
            .ok_or(CopyFault::OutOfBounds)?;
        if src_end > map_len {
            return Err(CopyFault::OutOfBounds);
        }

        let dst_start = usize::try_from(row)
            .ok()
            .and_then(|r| r.checked_mul(dst_stride_us))
            .ok_or(CopyFault::OutOfBounds)?;
        let dst_end = dst_start
            .checked_add(row_len)
            .ok_or(CopyFault::OutOfBounds)?;
        let dst_slice = dst
            .get_mut(dst_start..dst_end)
            .ok_or(CopyFault::OutOfBounds)?;

        // SAFETY: `src_start + row_len <= mapping.len()`, `mapping` is a valid
        // read-only shared-memory mapping, `dst_slice` is a server-private
        // mutable slice of length `row_len`, and the two regions do not overlap.
        unsafe {
            let src_ptr = mapping.as_ptr().add(src_start);
            core::ptr::copy_nonoverlapping(src_ptr, dst_slice.as_mut_ptr(), row_len);
        }
    }
    Ok(())
}
