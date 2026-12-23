//! Output framebuffers, private view backing copies and sliced copy sealing.

use alloc::collections::BTreeMap;

use kosmo_surface::{CopyError, copy_rect_rows, copy_rows};
use kosmo_types::{BufferDesc, ConvertError, Damage, DamageRect, PixelFormat, convert};

use crate::budget::SLICE_PX;

/// An opaque-black premultiplied pixel `[0, 0, 0, 255]`.
pub(crate) const OPAQUE_BLACK: [u8; 4] = [0, 0, 0, 255];

/// A fully transparent premultiplied pixel `[0, 0, 0, 0]`.
#[cfg(test)]
const TRANSPARENT: [u8; 4] = [0, 0, 0, 0];

/// Errors returned when constructing, wrapping or converting a [`FrameBuffer`],
/// or managing [`PrivateCopies`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameError {
    /// The buffer description is invalid.
    InvalidBuffer(kosmo_types::BufferError),
    /// A framebuffer or private copy must use [`PixelFormat::Rgba8Premul`].
    UnsupportedFormat(PixelFormat),
    /// The supplied byte slice does not match `desc.byte_len()`.
    ByteLengthMismatch,
    /// The damage region does not match the framebuffer's dimensions.
    DamageMismatch,
    /// Pixel conversion failed while writing a scan-out buffer.
    Convert(ConvertError),
    /// No private copy is registered for the requested view.
    UnknownView(ViewId),
}

impl From<kosmo_types::BufferError> for FrameError {
    fn from(error: kosmo_types::BufferError) -> Self {
        Self::InvalidBuffer(error)
    }
}

impl From<ConvertError> for FrameError {
    fn from(error: ConvertError) -> Self {
        Self::Convert(error)
    }
}

/// Identifies a view across [`kosmo_scene::ViewKey`] and
/// [`kosmo_surface::ViewKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewId(pub u64);

impl ViewId {
    /// Wraps a raw `u64` view identifier.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the raw `u64` identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<kosmo_scene::ViewKey> for ViewId {
    fn from(key: kosmo_scene::ViewKey) -> Self {
        Self(key.get())
    }
}

impl From<kosmo_surface::ViewKey> for ViewId {
    fn from(key: kosmo_surface::ViewKey) -> Self {
        Self(key.get())
    }
}

/// A compositor-owned [`PixelFormat::Rgba8Premul`] pixel buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameBuffer {
    desc: BufferDesc,
    bytes: Vec<u8>,
}

impl FrameBuffer {
    /// Allocates a zeroed [`PixelFormat::Rgba8Premul`] buffer matching `desc`.
    pub fn new(desc: BufferDesc) -> Result<Self, FrameError> {
        if desc.format() != PixelFormat::Rgba8Premul {
            return Err(FrameError::UnsupportedFormat(desc.format()));
        }
        let len = usize::try_from(desc.byte_len()).map_err(|_| FrameError::ByteLengthMismatch)?;
        Ok(Self {
            desc,
            bytes: vec![0_u8; len],
        })
    }

    /// Allocates a tightly packed `width` by `height`
    /// [`PixelFormat::Rgba8Premul`] buffer filled with opaque black
    /// `[0, 0, 0, 255]`.
    pub fn new_opaque_black(width: u32, height: u32) -> Result<Self, FrameError> {
        let mut buffer = Self::new_transparent(width, height)?;
        buffer.fill(OPAQUE_BLACK);
        Ok(buffer)
    }

    /// Allocates a tightly packed `width` by `height`
    /// [`PixelFormat::Rgba8Premul`] buffer filled with fully transparent
    /// `[0, 0, 0, 0]`.
    pub fn new_transparent(width: u32, height: u32) -> Result<Self, FrameError> {
        let stride = width
            .checked_mul(PixelFormat::Rgba8Premul.bytes_per_pixel())
            .ok_or(FrameError::InvalidBuffer(
                kosmo_types::BufferError::TooManyBytes,
            ))?;
        let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)?;
        Self::new(desc)
    }

    /// Wraps existing [`PixelFormat::Rgba8Premul`] bytes matching `desc`.
    pub fn from_bytes(desc: BufferDesc, bytes: Vec<u8>) -> Result<Self, FrameError> {
        if desc.format() != PixelFormat::Rgba8Premul {
            return Err(FrameError::UnsupportedFormat(desc.format()));
        }
        let len = usize::try_from(desc.byte_len()).map_err(|_| FrameError::ByteLengthMismatch)?;
        if bytes.len() != len {
            return Err(FrameError::ByteLengthMismatch);
        }
        Ok(Self { desc, bytes })
    }

    /// Fills every pixel inside `0..width` by `0..height` with `rgba`,
    /// leaving any trailing row padding untouched.
    pub fn fill(&mut self, rgba: [u8; 4]) {
        let width = self.desc.width() as usize;
        let height = self.desc.height() as usize;
        let stride = self.desc.stride() as usize;
        for y in 0..height {
            let row_start = y * stride;
            for x in 0..width {
                let offset = row_start + x * 4;
                if let Some(pixel) = self.bytes.get_mut(offset..offset + 4) {
                    pixel.copy_from_slice(&rgba);
                }
            }
        }
    }

    /// Returns the buffer description.
    pub const fn desc(&self) -> BufferDesc {
        self.desc
    }

    /// Returns an immutable slice of the backing bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns a mutable slice of the backing bytes.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    /// Consumes the buffer and returns its backing bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Returns a [`Damage`] covering the entire buffer.
    pub fn whole(&self) -> Damage {
        let mut damage = Damage::new(self.desc);
        damage.add(0, 0, self.desc.width(), self.desc.height());
        damage
    }

    /// Reads the premultiplied `[r, g, b, a]` pixel at `(x, y)`, or returns
    /// [`OPAQUE_BLACK`] if `(x, y)` lies outside the buffer.
    pub fn pixel_or_black(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.desc.width() || y >= self.desc.height() {
            return OPAQUE_BLACK;
        }
        let offset = y as usize * self.desc.stride() as usize + x as usize * 4;
        match self.bytes.get(offset..offset + 4) {
            Some(&[r, g, b, a]) => [r, g, b, a],
            _ => OPAQUE_BLACK,
        }
    }

    /// Writes `rgba` at `(x, y)` if it lies within the buffer.
    pub(crate) fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.desc.width() || y >= self.desc.height() {
            return;
        }
        let offset = y as usize * self.desc.stride() as usize + x as usize * 4;
        if let Some(pixel) = self.bytes.get_mut(offset..offset + 4) {
            pixel.copy_from_slice(&rgba);
        }
    }

    /// Converts every rectangle of `damage` into `target_bytes` described by
    /// `target_desc` solely through [`kosmo_types::convert`], without
    /// dithering.
    pub fn convert_into(
        &self,
        damage: &Damage,
        target_desc: BufferDesc,
        target_bytes: &mut [u8],
    ) -> Result<(), FrameError> {
        validate_damage(self.desc, damage)?;
        if damage.is_empty() {
            return Ok(());
        }
        for &rect in damage.rects() {
            convert(
                self.desc,
                &self.bytes,
                rect,
                target_desc,
                target_bytes,
                rect.x(),
                rect.y(),
            )?;
        }
        Ok(())
    }
}

/// Validates that `damage` was built for a buffer with `desc`'s dimensions.
pub(crate) fn validate_damage(desc: BufferDesc, damage: &Damage) -> Result<(), FrameError> {
    let mut expected = Damage::new(desc);
    for rect in damage.rects() {
        expected.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    if &expected != damage {
        return Err(FrameError::DamageMismatch);
    }
    Ok(())
}

/// Stores one private [`PixelFormat::Rgba8Premul`] backing buffer per live
/// view.
///
/// Newly allocated application views start filled with opaque black
/// (`[0, 0, 0, 255]`) via [`PrivateCopies::allocate`], while translucent roles
/// (such as pop-ups, dialogs, overlays and shell surfaces) start filled with
/// fully transparent pixels (`[0, 0, 0, 0]`) via
/// [`PrivateCopies::allocate_transparent`] so uncommitted margins do not show
/// black blocks. Client commits are sealed into these private copies via
/// [`kosmo_surface::copy_rows`] or [`kosmo_surface::copy_rect_rows`], aligned
/// at the top-left corner `(0, 0)` and clipped to the view's dimensions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivateCopies {
    views: BTreeMap<ViewId, FrameBuffer>,
}

impl PrivateCopies {
    /// Creates an empty store of private view copies.
    pub const fn new() -> Self {
        Self {
            views: BTreeMap::new(),
        }
    }

    /// Allocates or reallocates an opaque-black private copy for `view` with
    /// logical dimensions `width` by `height`.
    pub fn allocate(
        &mut self,
        view: impl Into<ViewId>,
        width: u32,
        height: u32,
    ) -> Result<(), FrameError> {
        let buffer = FrameBuffer::new_opaque_black(width, height)?;
        self.views.insert(view.into(), buffer);
        Ok(())
    }

    /// Allocates or reallocates a fully transparent (`[0, 0, 0, 0]`) private
    /// copy for `view` with logical dimensions `width` by `height`.
    ///
    /// Intended for translucent surface roles (pop-ups, dialogs, overlays and
    /// shell surfaces) so pixels outside a first or partial commit remain
    /// transparent instead of showing opaque black.
    pub fn allocate_transparent(
        &mut self,
        view: impl Into<ViewId>,
        width: u32,
        height: u32,
    ) -> Result<(), FrameError> {
        let buffer = FrameBuffer::new_transparent(width, height)?;
        self.views.insert(view.into(), buffer);
        Ok(())
    }

    /// Allocates a private copy for `view` initialized according to `kind`:
    /// opaque black (`[0, 0, 0, 255]`) for [`kosmo_scene::ViewKind::Application`]
    /// and fully transparent (`[0, 0, 0, 0]`) for
    /// [`kosmo_scene::ViewKind::Popup`] and [`kosmo_scene::ViewKind::Shell`].
    ///
    /// Translucent dialog surfaces backed by [`kosmo_scene::ViewKind::Application`]
    /// must call [`PrivateCopies::allocate_transparent`] explicitly rather than
    /// this helper.
    pub fn allocate_for_kind(
        &mut self,
        view: impl Into<ViewId>,
        kind: kosmo_scene::ViewKind,
        width: u32,
        height: u32,
    ) -> Result<(), FrameError> {
        match kind {
            kosmo_scene::ViewKind::Application => self.allocate(view, width, height),
            kosmo_scene::ViewKind::Popup | kosmo_scene::ViewKind::Shell => {
                self.allocate_transparent(view, width, height)
            }
        }
    }

    /// Inserts a pre-built [`FrameBuffer`] as `view`'s private copy.
    pub fn insert(&mut self, view: impl Into<ViewId>, buffer: FrameBuffer) {
        self.views.insert(view.into(), buffer);
    }

    /// Removes `view`'s private copy when the view is detached or destroyed.
    pub fn remove(&mut self, view: impl Into<ViewId>) -> Option<FrameBuffer> {
        self.views.remove(&view.into())
    }

    /// Returns `view`'s private copy, if present.
    pub fn get(&self, view: impl Into<ViewId>) -> Option<&FrameBuffer> {
        self.views.get(&view.into())
    }

    /// Returns a mutable reference to `view`'s private copy, if present.
    pub fn get_mut(&mut self, view: impl Into<ViewId>) -> Option<&mut FrameBuffer> {
        self.views.get_mut(&view.into())
    }

    /// Returns the number of live private copies held by the store.
    pub fn len(&self) -> usize {
        self.views.len()
    }

    /// Returns `true` if no private copies are stored.
    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    /// Returns the combined byte length of all live private copies.
    pub fn total_bytes(&self) -> usize {
        self.views.values().map(|fb| fb.bytes().len()).sum()
    }

    /// Seals a latched commit into `view`'s private copy by calling
    /// [`kosmo_surface::copy_rows`].
    ///
    /// Client pixels are aligned at `(0, 0)`, clipped to the view's private
    /// copy size, converted to [`PixelFormat::Rgba8Premul`] when needed, and
    /// uncovered pixels keep their previous contents.
    pub fn seal_commit(
        &mut self,
        view: impl Into<ViewId>,
        source_desc: BufferDesc,
        source_bytes: &[u8],
        damage: &Damage,
    ) -> Result<(), SealError> {
        let id = view.into();
        let target = self.views.get_mut(&id).ok_or(SealError::UnknownView(id))?;
        let target_desc = target.desc();
        copy_rows(
            source_desc,
            source_bytes,
            damage,
            target_desc,
            target.bytes_mut(),
        )?;
        Ok(())
    }
}

/// Errors returned while sealing a latched client commit into a private copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SealError {
    /// No private copy exists for the target view.
    UnknownView(ViewId),
    /// Copying or converting from the client buffer failed.
    Copy(CopyError),
}

impl From<CopyError> for SealError {
    fn from(error: CopyError) -> Self {
        Self::Copy(error)
    }
}

/// Outcome of advancing a [`CopySliceCursor`] by one [`SLICE_PX`] slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CopySliceOutcome {
    /// More rectangles or rows remain to be copied.
    InProgress {
        /// Pixels copied in this slice.
        pixels_copied: u32,
    },
    /// Every pixel of the latched damage region has been copied.
    Completed {
        /// Pixels copied in this final slice.
        pixels_copied: u32,
    },
}

/// Incremental copy cursor that seals a latched commit into a private copy
/// in bounded slices of at most [`SLICE_PX`] pixels via
/// [`kosmo_surface::copy_rect_rows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopySliceCursor {
    source_desc: BufferDesc,
    damage: Damage,
    rect_idx: usize,
    y_off: u32,
    x_off: u32,
}

impl CopySliceCursor {
    /// Creates a slice cursor for copying `damage` from a source buffer of
    /// `source_desc`.
    pub fn new(source_desc: BufferDesc, damage: Damage) -> Result<Self, CopyError> {
        validate_damage(source_desc, &damage).map_err(|_| CopyError::DamageMismatch)?;
        Ok(Self {
            source_desc,
            damage,
            rect_idx: 0,
            y_off: 0,
            x_off: 0,
        })
    }

    /// Returns `true` when all damaged rectangles have been copied.
    pub fn is_finished(&self) -> bool {
        self.rect_idx >= self.damage.rects().len()
    }

    /// Copies up to [`SLICE_PX`] pixels from `source_bytes` into `view`'s
    /// private copy in `copies`.
    pub fn step_slice(
        &mut self,
        view: impl Into<ViewId>,
        source_bytes: &[u8],
        copies: &mut PrivateCopies,
    ) -> Result<CopySliceOutcome, SealError> {
        let id = view.into();
        let target = copies.get_mut(id).ok_or(SealError::UnknownView(id))?;
        let target_desc = target.desc();
        let target_bytes = target.bytes_mut();

        let source_len =
            usize::try_from(self.source_desc.byte_len()).map_err(|_| CopyError::SourceLength)?;
        if source_bytes.len() < source_len {
            return Err(SealError::Copy(CopyError::SourceLength));
        }

        let rects = self.damage.rects();
        if self.rect_idx >= rects.len() {
            return Ok(CopySliceOutcome::Completed { pixels_copied: 0 });
        }

        let mut budget = SLICE_PX;
        let mut copied = 0_u32;
        while budget > 0 && self.rect_idx < rects.len() {
            let Some(&rect) = rects.get(self.rect_idx) else {
                break;
            };
            if self.x_off == 0 && budget >= rect.width() {
                let rows_left = rect.height().saturating_sub(self.y_off);
                let max_rows = budget / rect.width();
                let take_rows = rows_left.min(max_rows);
                if take_rows > 0 {
                    if let Some(sub) = DamageRect::new(
                        rect.x(),
                        rect.y().saturating_add(self.y_off),
                        rect.width(),
                        take_rows,
                    ) {
                        copy_rect_rows(
                            self.source_desc,
                            source_bytes,
                            sub,
                            target_desc,
                            target_bytes,
                        )?;
                    }
                    let px = take_rows.saturating_mul(rect.width());
                    budget = budget.saturating_sub(px);
                    copied = copied.saturating_add(px);
                    self.y_off = self.y_off.saturating_add(take_rows);
                    if self.y_off >= rect.height() {
                        self.y_off = 0;
                        self.rect_idx = self.rect_idx.saturating_add(1);
                    }
                    continue;
                }
            }

            let row_left = rect.width().saturating_sub(self.x_off);
            let take_cols = row_left.min(budget);
            if take_cols > 0 {
                if let Some(sub) = DamageRect::new(
                    rect.x().saturating_add(self.x_off),
                    rect.y().saturating_add(self.y_off),
                    take_cols,
                    1,
                ) {
                    copy_rect_rows(
                        self.source_desc,
                        source_bytes,
                        sub,
                        target_desc,
                        target_bytes,
                    )?;
                }
                budget = budget.saturating_sub(take_cols);
                copied = copied.saturating_add(take_cols);
                self.x_off = self.x_off.saturating_add(take_cols);
                if self.x_off >= rect.width() {
                    self.x_off = 0;
                    self.y_off = self.y_off.saturating_add(1);
                    if self.y_off >= rect.height() {
                        self.y_off = 0;
                        self.rect_idx = self.rect_idx.saturating_add(1);
                    }
                }
            } else {
                self.rect_idx = self.rect_idx.saturating_add(1);
                self.y_off = 0;
                self.x_off = 0;
            }
        }

        if self.rect_idx >= rects.len() {
            Ok(CopySliceOutcome::Completed {
                pixels_copied: copied,
            })
        } else {
            Ok(CopySliceOutcome::InProgress {
                pixels_copied: copied,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_scene::ViewKind;

    use super::*;

    #[test]
    fn transparent_private_copy_preserves_transparent_uncommitted_margin() {
        let mut copies = PrivateCopies::new();
        let app = ViewId::new(1);
        let popup = ViewId::new(2);
        let shell = ViewId::new(3);

        copies
            .allocate_for_kind(app, ViewKind::Application, 4, 4)
            .unwrap();
        copies
            .allocate_for_kind(popup, ViewKind::Popup, 4, 4)
            .unwrap();
        copies
            .allocate_for_kind(shell, ViewKind::Shell, 4, 4)
            .unwrap();

        assert_eq!(copies.get(app).unwrap().pixel_or_black(0, 0), OPAQUE_BLACK);
        assert_eq!(copies.get(popup).unwrap().pixel_or_black(0, 0), TRANSPARENT);
        assert_eq!(copies.get(shell).unwrap().pixel_or_black(3, 3), TRANSPARENT);

        // Partial commit (2x2) into 4x4 transparent popup leaves the margin
        // fully transparent `[0, 0, 0, 0]`.
        let src_desc = BufferDesc::new(2, 2, 8, PixelFormat::Rgba8Premul).unwrap();
        let src = [100_u8, 40, 20, 160].repeat(4);
        let mut damage = Damage::new(src_desc);
        damage.add(0, 0, 2, 2);
        copies.seal_commit(popup, src_desc, &src, &damage).unwrap();

        let buf = copies.get(popup).unwrap();
        assert_eq!(buf.pixel_or_black(1, 1), [100, 40, 20, 160]);
        assert_eq!(buf.pixel_or_black(2, 0), TRANSPARENT);
        assert_eq!(buf.pixel_or_black(0, 2), TRANSPARENT);
        assert_eq!(buf.pixel_or_black(3, 3), TRANSPARENT);
    }

    #[test]
    fn transparent_allocation_validates_bounds_and_resets_existing_copy() {
        assert_eq!(
            FrameBuffer::new_transparent(0, 4),
            Err(FrameError::InvalidBuffer(kosmo_types::BufferError::Empty))
        );
        assert_eq!(
            FrameBuffer::new_transparent(4, 0),
            Err(FrameError::InvalidBuffer(kosmo_types::BufferError::Empty))
        );
        assert_eq!(
            FrameBuffer::new_transparent(u32::MAX, 1),
            Err(FrameError::InvalidBuffer(
                kosmo_types::BufferError::TooManyBytes
            ))
        );

        let mut copies = PrivateCopies::new();
        let popup = ViewId::new(9);
        copies.allocate_transparent(popup, 4, 4).unwrap();
        let src_desc = BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).unwrap();
        let src = [80_u8, 120, 160, 200].repeat(16);
        let mut damage = Damage::new(src_desc);
        damage.add(0, 0, 4, 4);
        copies.seal_commit(popup, src_desc, &src, &damage).unwrap();
        assert_eq!(
            copies.get(popup).unwrap().pixel_or_black(2, 2),
            [80, 120, 160, 200]
        );

        // Failed transparent reallocations leave the existing copy untouched.
        assert_eq!(
            copies.allocate_transparent(popup, 0, 4),
            Err(FrameError::InvalidBuffer(kosmo_types::BufferError::Empty))
        );
        assert_eq!(
            copies.allocate_transparent(popup, u32::MAX, 1),
            Err(FrameError::InvalidBuffer(
                kosmo_types::BufferError::TooManyBytes
            ))
        );
        assert_eq!(
            copies.get(popup).unwrap().pixel_or_black(2, 2),
            [80, 120, 160, 200]
        );

        // Successful reallocation resets every pixel back to transparent.
        copies.allocate_transparent(popup, 4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(copies.get(popup).unwrap().pixel_or_black(x, y), TRANSPARENT);
            }
        }
    }
}
