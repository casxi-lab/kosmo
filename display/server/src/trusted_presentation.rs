//! Server-side trusted presentation bitmap blitter.
//!
//! Draws [`kosmo_indicator::OutputDrawPlan`] commands directly into the
//! reserved strip of an output [`FrameBuffer`] right before scan-out write,
//! using only pre-generated pure-MIT `.px` bitmaps embedded from
//! `display/server/assets/trusted/` and optional server-registered application
//! identity bitmaps in [`AppBitmapRegistry`].
//!
//! No font shaping, outline rasterization, hardware overlay plane, or
//! client-supplied text enters this module. Every pixel write is strictly
//! clipped to the intersection of the command rectangle, the output's reserved
//! rectangle, and the framebuffer bounds, guaranteeing zero writes outside the
//! reserved area.

use alloc::collections::BTreeMap;

use kosmo_compositor::FrameBuffer;
use kosmo_indicator::{AppId, AssetKey, GlyphKey, OutputDrawPlan, ReservedRect};

use crate::ports::PeerId;

/// High-bit namespace tag set on fallback [`AppId`]s synthesized from raw
/// [`PeerId`] values when no explicit server-trusted `AppId` mapping exists.
///
/// Leaving the low 24 bits untouched preserves the 6-digit hexadecimal fallback
/// presentation while guaranteeing fallback IDs can never collide with or look
/// up explicitly registered bitmaps in [`AppBitmapRegistry`].
pub const FALLBACK_APP_ID_TAG: u64 = 1 << 63;

/// Error returned when an explicit registration attempts to use an [`AppId`]
/// carrying [`FALLBACK_APP_ID_TAG`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FallbackAppIdRejected(pub AppId);

/// Returns `true` when `app` carries [`FALLBACK_APP_ID_TAG`].
pub const fn is_fallback_app_id(app: AppId) -> bool {
    (app.get() & FALLBACK_APP_ID_TAG) != 0
}

/// Synthesizes a namespaced fallback [`AppId`] for `peer` that is disjoint
/// from explicitly registered application identities.
pub const fn fallback_app_id(peer: PeerId) -> AppId {
    AppId::new(peer.0 | FALLBACK_APP_ID_TAG)
}

const PX_HEADER_BYTES: usize = 16;
const FORMAT_RGBA8_PREMUL: u32 = 1;
const FG_OWNER_PREFIX_WIDTH: u32 = 32;
const HEX_GLYPH_ADVANCE: u32 = 8;
const HEX_DIGIT_COUNT: u32 = 6;

const RAW_BG_STRIP: &[u8] = include_bytes!("../assets/trusted/bg-strip.px");
const RAW_STATUS_UNKNOWN: &[u8] = include_bytes!("../assets/trusted/status-unknown.px");
const RAW_STATUS_NORMAL: &[u8] = include_bytes!("../assets/trusted/status-normal.px");
const RAW_STATUS_RESTRICTED: &[u8] = include_bytes!("../assets/trusted/status-restricted.px");
const RAW_CAPTURE_ACTIVE: &[u8] = include_bytes!("../assets/trusted/capture-active.px");
const RAW_CAPTURE_INACTIVE: &[u8] = include_bytes!("../assets/trusted/capture-inactive.px");
const RAW_DEGRADED_STOP: &[u8] = include_bytes!("../assets/trusted/degraded-stop.px");
const RAW_DEGRADED_SWITCH: &[u8] = include_bytes!("../assets/trusted/degraded-switch.px");
const RAW_FG_NONE: &[u8] = include_bytes!("../assets/trusted/fg-none.px");
const RAW_FG_OWNER_PREFIX: &[u8] = include_bytes!("../assets/trusted/fg-owner-prefix.px");
const RAW_GLYPH_0: &[u8] = include_bytes!("../assets/trusted/glyph-0.px");
const RAW_GLYPH_1: &[u8] = include_bytes!("../assets/trusted/glyph-1.px");
const RAW_GLYPH_2: &[u8] = include_bytes!("../assets/trusted/glyph-2.px");
const RAW_GLYPH_3: &[u8] = include_bytes!("../assets/trusted/glyph-3.px");
const RAW_GLYPH_4: &[u8] = include_bytes!("../assets/trusted/glyph-4.px");
const RAW_GLYPH_5: &[u8] = include_bytes!("../assets/trusted/glyph-5.px");
const RAW_GLYPH_6: &[u8] = include_bytes!("../assets/trusted/glyph-6.px");
const RAW_GLYPH_7: &[u8] = include_bytes!("../assets/trusted/glyph-7.px");
const RAW_GLYPH_8: &[u8] = include_bytes!("../assets/trusted/glyph-8.px");
const RAW_GLYPH_9: &[u8] = include_bytes!("../assets/trusted/glyph-9.px");
const RAW_GLYPH_A: &[u8] = include_bytes!("../assets/trusted/glyph-a.px");
const RAW_GLYPH_B: &[u8] = include_bytes!("../assets/trusted/glyph-b.px");
const RAW_GLYPH_C: &[u8] = include_bytes!("../assets/trusted/glyph-c.px");
const RAW_GLYPH_D: &[u8] = include_bytes!("../assets/trusted/glyph-d.px");
const RAW_GLYPH_E: &[u8] = include_bytes!("../assets/trusted/glyph-e.px");
const RAW_GLYPH_F: &[u8] = include_bytes!("../assets/trusted/glyph-f.px");
const RAW_GLYPH_COLON: &[u8] = include_bytes!("../assets/trusted/glyph-colon.px");

/// Error returned when decoding a `.px` trusted bitmap fails validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrustedAssetError {
    /// Input buffer was shorter than the 16-byte `.px` header.
    TruncatedHeader,
    /// Bitmap width or height was zero.
    EmptyDimensions,
    /// Pixel format code in the header was not `Rgba8Premul` (`1`).
    UnsupportedFormat(u32),
    /// Row stride was smaller than `width * 4` or overflowed.
    InvalidStride,
    /// Pixel payload length was shorter than required by `(height, stride)`.
    TruncatedPixels,
}

/// Borrowed immutable view of an `Rgba8Premul` bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitmapRef<'a> {
    width: u32,
    height: u32,
    stride: u32,
    pixels: &'a [u8],
}

impl<'a> BitmapRef<'a> {
    /// Decodes and validates a `.px`-encoded `Rgba8Premul` bitmap slice.
    pub fn from_px_bytes(bytes: &'a [u8]) -> Result<Self, TrustedAssetError> {
        let header = bytes
            .get(..PX_HEADER_BYTES)
            .ok_or(TrustedAssetError::TruncatedHeader)?;
        let (chunks, _) = header.as_chunks::<4>();
        let width = u32::from_le_bytes(*chunks.first().ok_or(TrustedAssetError::TruncatedHeader)?);
        let height = u32::from_le_bytes(*chunks.get(1).ok_or(TrustedAssetError::TruncatedHeader)?);
        let stride = u32::from_le_bytes(*chunks.get(2).ok_or(TrustedAssetError::TruncatedHeader)?);
        let format = u32::from_le_bytes(*chunks.get(3).ok_or(TrustedAssetError::TruncatedHeader)?);
        if format != FORMAT_RGBA8_PREMUL {
            return Err(TrustedAssetError::UnsupportedFormat(format));
        }
        let pixels = bytes
            .get(PX_HEADER_BYTES..)
            .ok_or(TrustedAssetError::TruncatedPixels)?;
        Self::from_raw(width, height, stride, pixels)
    }

    /// Validates raw `Rgba8Premul` pixel dimensions, stride, and byte length.
    pub fn from_raw(
        width: u32,
        height: u32,
        stride: u32,
        pixels: &'a [u8],
    ) -> Result<Self, TrustedAssetError> {
        if width == 0 || height == 0 {
            return Err(TrustedAssetError::EmptyDimensions);
        }
        let min_stride = width
            .checked_mul(4)
            .ok_or(TrustedAssetError::InvalidStride)?;
        if stride < min_stride {
            return Err(TrustedAssetError::InvalidStride);
        }
        let needed = (height - 1)
            .checked_mul(stride)
            .and_then(|v| v.checked_add(min_stride))
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(TrustedAssetError::InvalidStride)?;
        if pixels.len() < needed {
            return Err(TrustedAssetError::TruncatedPixels);
        }
        Ok(Self {
            width,
            height,
            stride,
            pixels,
        })
    }

    /// Width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Row stride in bytes.
    pub const fn stride(&self) -> u32 {
        self.stride
    }

    /// Raw pixel slice.
    pub const fn pixels(&self) -> &'a [u8] {
        self.pixels
    }

    /// Reads the `Rgba8Premul` pixel at `(x, y)`, falling back to opaque black
    /// if coordinates are out of bounds.
    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 255];
        }
        let offset = (y as usize)
            .saturating_mul(self.stride as usize)
            .saturating_add((x as usize).saturating_mul(4));
        match self.pixels.get(offset..offset + 4) {
            Some(&[r, g, b, a]) => [r, g, b, a],
            _ => [0, 0, 0, 255],
        }
    }
}

/// Owned `Rgba8Premul` bitmap stored in [`AppBitmapRegistry`] for registered
/// foreground application badges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedBitmap {
    width: u32,
    height: u32,
    stride: u32,
    pixels: Vec<u8>,
}

impl OwnedBitmap {
    /// Decodes a `.px`-encoded `Rgba8Premul` bitmap into an owned copy.
    pub fn from_px_bytes(bytes: &[u8]) -> Result<Self, TrustedAssetError> {
        let view = BitmapRef::from_px_bytes(bytes)?;
        Ok(Self {
            width: view.width,
            height: view.height,
            stride: view.stride,
            pixels: view.pixels.to_vec(),
        })
    }

    /// Constructs a tightly packed `Rgba8Premul` bitmap from raw pixels.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, TrustedAssetError> {
        let stride = width
            .checked_mul(4)
            .ok_or(TrustedAssetError::InvalidStride)?;
        let _ = BitmapRef::from_raw(width, height, stride, &pixels)?;
        Ok(Self {
            width,
            height,
            stride,
            pixels,
        })
    }

    /// Borrows this bitmap as a [`BitmapRef`].
    pub fn as_ref(&self) -> BitmapRef<'_> {
        BitmapRef {
            width: self.width,
            height: self.height,
            stride: self.stride,
            pixels: &self.pixels,
        }
    }
}

/// Server-owned registry mapping trusted [`AppId`]s to pre-approved stand-in
/// identity bitmaps revealed while the verification key is held.
///
/// Clients have no protocol request to populate or alter this registry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppBitmapRegistry {
    bitmaps: BTreeMap<AppId, OwnedBitmap>,
}

impl AppBitmapRegistry {
    /// Creates an empty registry.
    pub const fn new() -> Self {
        Self {
            bitmaps: BTreeMap::new(),
        }
    }

    /// Registers or replaces the server-trusted identity bitmap for `app`.
    ///
    /// Rejects values carrying [`FALLBACK_APP_ID_TAG`] so unmapped fallback
    /// peer identities can never resolve to a registered stand-in bitmap.
    pub fn register(
        &mut self,
        app: AppId,
        bitmap: OwnedBitmap,
    ) -> Result<Option<OwnedBitmap>, FallbackAppIdRejected> {
        if is_fallback_app_id(app) {
            return Err(FallbackAppIdRejected(app));
        }
        Ok(self.bitmaps.insert(app, bitmap))
    }

    /// Removes the registered bitmap for `app`, if present.
    pub fn remove(&mut self, app: AppId) -> Option<OwnedBitmap> {
        self.bitmaps.remove(&app)
    }

    /// Looks up the registered bitmap for `app`, if any.
    ///
    /// Fallback IDs carrying [`FALLBACK_APP_ID_TAG`] never match registered
    /// entries.
    pub fn get(&self, app: AppId) -> Option<BitmapRef<'_>> {
        if is_fallback_app_id(app) {
            return None;
        }
        self.bitmaps.get(&app).map(OwnedBitmap::as_ref)
    }

    /// Whether `app` has a registered identity bitmap.
    pub fn contains(&self, app: AppId) -> bool {
        self.bitmaps.contains_key(&app)
    }

    /// Number of registered application bitmaps.
    pub fn len(&self) -> usize {
        self.bitmaps.len()
    }

    /// Whether no application bitmaps are registered.
    pub fn is_empty(&self) -> bool {
        self.bitmaps.is_empty()
    }
}

/// Validated set of all 27 embedded static `.px` bitmaps for trusted
/// presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustedAssets {
    bg_strip: BitmapRef<'static>,
    status_unknown: BitmapRef<'static>,
    status_normal: BitmapRef<'static>,
    status_restricted: BitmapRef<'static>,
    capture_active: BitmapRef<'static>,
    capture_inactive: BitmapRef<'static>,
    degraded_stop: BitmapRef<'static>,
    degraded_switch: BitmapRef<'static>,
    fg_none: BitmapRef<'static>,
    fg_owner_prefix: BitmapRef<'static>,
    glyphs: [BitmapRef<'static>; 17],
}

impl TrustedAssets {
    /// Decodes and validates all 27 embedded pure-MIT `.px` assets.
    pub fn embedded() -> Result<Self, TrustedAssetError> {
        Ok(Self {
            bg_strip: BitmapRef::from_px_bytes(RAW_BG_STRIP)?,
            status_unknown: BitmapRef::from_px_bytes(RAW_STATUS_UNKNOWN)?,
            status_normal: BitmapRef::from_px_bytes(RAW_STATUS_NORMAL)?,
            status_restricted: BitmapRef::from_px_bytes(RAW_STATUS_RESTRICTED)?,
            capture_active: BitmapRef::from_px_bytes(RAW_CAPTURE_ACTIVE)?,
            capture_inactive: BitmapRef::from_px_bytes(RAW_CAPTURE_INACTIVE)?,
            degraded_stop: BitmapRef::from_px_bytes(RAW_DEGRADED_STOP)?,
            degraded_switch: BitmapRef::from_px_bytes(RAW_DEGRADED_SWITCH)?,
            fg_none: BitmapRef::from_px_bytes(RAW_FG_NONE)?,
            fg_owner_prefix: BitmapRef::from_px_bytes(RAW_FG_OWNER_PREFIX)?,
            glyphs: [
                BitmapRef::from_px_bytes(RAW_GLYPH_0)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_1)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_2)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_3)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_4)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_5)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_6)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_7)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_8)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_9)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_A)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_B)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_C)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_D)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_E)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_F)?,
                BitmapRef::from_px_bytes(RAW_GLYPH_COLON)?,
            ],
        })
    }

    /// Returns the embedded bitmap for `glyph`.
    pub const fn glyph(&self, glyph: GlyphKey) -> BitmapRef<'static> {
        let index = match glyph {
            GlyphKey::Digit0 => 0,
            GlyphKey::Digit1 => 1,
            GlyphKey::Digit2 => 2,
            GlyphKey::Digit3 => 3,
            GlyphKey::Digit4 => 4,
            GlyphKey::Digit5 => 5,
            GlyphKey::Digit6 => 6,
            GlyphKey::Digit7 => 7,
            GlyphKey::Digit8 => 8,
            GlyphKey::Digit9 => 9,
            GlyphKey::HexA => 10,
            GlyphKey::HexB => 11,
            GlyphKey::HexC => 12,
            GlyphKey::HexD => 13,
            GlyphKey::HexE => 14,
            GlyphKey::HexF => 15,
            GlyphKey::Colon => 16,
        };
        self.glyphs[index]
    }

    /// Returns the background strip tile bitmap (`bg-strip.px`).
    pub const fn bg_strip(&self) -> BitmapRef<'static> {
        self.bg_strip
    }

    /// Returns the `ForegroundOwner` prefix bitmap (`fg-owner-prefix.px`).
    pub const fn fg_owner_prefix(&self) -> BitmapRef<'static> {
        self.fg_owner_prefix
    }
}

/// Summary returned by [`blit_output_plan`] and [`TrustedPresentation::render_output`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlitReport {
    /// Total pixel writes performed inside the reserved rectangle.
    pub pixels_written: usize,
    /// Reserved rectangle enforced as the hard clipping boundary.
    pub reserved: ReservedRect,
}

/// Server-side trusted presentation renderer owning the embedded static bitmap
/// table and the server-trusted [`AppBitmapRegistry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedPresentation {
    assets: TrustedAssets,
    app_bitmaps: AppBitmapRegistry,
}

impl TrustedPresentation {
    /// Constructs a [`TrustedPresentation`] from the embedded pure-MIT assets
    /// and an empty [`AppBitmapRegistry`].
    pub fn new() -> Result<Self, TrustedAssetError> {
        Ok(Self {
            assets: TrustedAssets::embedded()?,
            app_bitmaps: AppBitmapRegistry::new(),
        })
    }

    /// Read-only access to the embedded [`TrustedAssets`].
    pub const fn assets(&self) -> &TrustedAssets {
        &self.assets
    }

    /// Read-only access to the [`AppBitmapRegistry`].
    pub const fn app_bitmaps(&self) -> &AppBitmapRegistry {
        &self.app_bitmaps
    }

    /// Mutable access to the [`AppBitmapRegistry`].
    pub const fn app_bitmaps_mut(&mut self) -> &mut AppBitmapRegistry {
        &mut self.app_bitmaps
    }

    /// Executes `plan` by blitting fixed bitmaps strictly inside `plan.reserved`
    /// onto `target`.
    pub fn render_output(&self, plan: &OutputDrawPlan, target: &mut FrameBuffer) -> BlitReport {
        blit_output_plan(plan, &self.assets, &self.app_bitmaps, target)
    }
}

const fn hex_nibble_glyph(nibble: u8) -> GlyphKey {
    match nibble & 0x0F {
        0x0 => GlyphKey::Digit0,
        0x1 => GlyphKey::Digit1,
        0x2 => GlyphKey::Digit2,
        0x3 => GlyphKey::Digit3,
        0x4 => GlyphKey::Digit4,
        0x5 => GlyphKey::Digit5,
        0x6 => GlyphKey::Digit6,
        0x7 => GlyphKey::Digit7,
        0x8 => GlyphKey::Digit8,
        0x9 => GlyphKey::Digit9,
        0xA => GlyphKey::HexA,
        0xB => GlyphKey::HexB,
        0xC => GlyphKey::HexC,
        0xD => GlyphKey::HexD,
        0xE => GlyphKey::HexE,
        _ => GlyphKey::HexF,
    }
}

/// Exclusive clipping box `[x0, x1) x [y0, y1)` in framebuffer pixel coordinates.
#[derive(Clone, Copy)]
struct ClipBox {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl ClipBox {
    fn from_reserved(rect: ReservedRect, fb_w: u32, fb_h: u32) -> Option<Self> {
        let x0 = rect.x.min(fb_w);
        let y0 = rect.y.min(fb_h);
        let x1 = u32::try_from(rect.right().min(u64::from(fb_w))).unwrap_or(fb_w);
        let y1 = u32::try_from(rect.bottom().min(u64::from(fb_h))).unwrap_or(fb_h);
        if x0 < x1 && y0 < y1 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }

    fn intersect_rect(self, rect: ReservedRect) -> Option<Self> {
        let x0 = rect.x.max(self.x0);
        let y0 = rect.y.max(self.y0);
        let x1 = u32::try_from(rect.right().min(u64::from(self.x1))).unwrap_or(self.x1);
        let y1 = u32::try_from(rect.bottom().min(u64::from(self.y1))).unwrap_or(self.y1);
        if x0 < x1 && y0 < y1 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }
}

fn tile_clipped_bitmap(
    bitmap: BitmapRef<'_>,
    origin_x: u32,
    origin_y: u32,
    clip: ClipBox,
    target: &mut FrameBuffer,
) -> usize {
    if bitmap.width == 0 || bitmap.height == 0 {
        return 0;
    }
    debug_assert!(clip.y0 >= origin_y && clip.x0 >= origin_x);
    let dst_stride = target.desc().stride() as usize;
    let src_stride = bitmap.stride as usize;
    let dst_bytes = target.bytes_mut();
    let mut written = 0_usize;
    for y in clip.y0..clip.y1 {
        let sy = (y.saturating_sub(origin_y) % bitmap.height) as usize;
        let src_row_off = sy.saturating_mul(src_stride);
        let dst_row_off = (y as usize).saturating_mul(dst_stride);
        let mut x = clip.x0;
        while x < clip.x1 {
            let sx = x.saturating_sub(origin_x) % bitmap.width;
            let span_px = (bitmap.width - sx).min(clip.x1 - x);
            let span_bytes = (span_px as usize).saturating_mul(4);
            let s0 = src_row_off.saturating_add((sx as usize).saturating_mul(4));
            let d0 = dst_row_off.saturating_add((x as usize).saturating_mul(4));
            if let (Some(src), Some(dst)) = (
                s0.checked_add(span_bytes)
                    .and_then(|s1| bitmap.pixels.get(s0..s1)),
                d0.checked_add(span_bytes)
                    .and_then(|d1| dst_bytes.get_mut(d0..d1)),
            ) {
                dst.copy_from_slice(src);
                written = written.saturating_add(span_px as usize);
            }
            x = x.saturating_add(span_px);
        }
    }
    written
}

fn blit_clipped_bitmap(
    bitmap: BitmapRef<'_>,
    origin_x: u32,
    origin_y: u32,
    clip: ClipBox,
    target: &mut FrameBuffer,
) -> usize {
    let x0 = origin_x.max(clip.x0);
    let y0 = origin_y.max(clip.y0);
    let x1 = u32::try_from(
        u64::from(origin_x)
            .saturating_add(u64::from(bitmap.width))
            .min(u64::from(clip.x1)),
    )
    .unwrap_or(clip.x1);
    let y1 = u32::try_from(
        u64::from(origin_y)
            .saturating_add(u64::from(bitmap.height))
            .min(u64::from(clip.y1)),
    )
    .unwrap_or(clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return 0;
    }
    debug_assert!(y0 >= origin_y && x0 >= origin_x);
    let dst_stride = target.desc().stride() as usize;
    let src_stride = bitmap.stride as usize;
    let dst_bytes = target.bytes_mut();
    let span_px = (x1 - x0) as usize;
    let span_bytes = span_px.saturating_mul(4);
    let sx_bytes = (x0.saturating_sub(origin_x) as usize).saturating_mul(4);
    let dx_bytes = (x0 as usize).saturating_mul(4);
    let mut written = 0_usize;
    for y in y0..y1 {
        let sy = y.saturating_sub(origin_y) as usize;
        let s0 = sy.saturating_mul(src_stride).saturating_add(sx_bytes);
        let d0 = (y as usize)
            .saturating_mul(dst_stride)
            .saturating_add(dx_bytes);
        if let (Some(src), Some(dst)) = (
            s0.checked_add(span_bytes)
                .and_then(|s1| bitmap.pixels.get(s0..s1)),
            d0.checked_add(span_bytes)
                .and_then(|d1| dst_bytes.get_mut(d0..d1)),
        ) {
            dst.copy_from_slice(src);
            written = written.saturating_add(span_px);
        }
    }
    written
}

/// Deterministically blits every command of `plan` into `target` using the
/// frozen trusted-presentation rules:
///
/// 1. [`AssetKey::BackgroundStrip`] tiles `bg-strip.px` (`16x24`) by
///    `(dx % 16, dy % 24)` across its destination rectangle.
/// 2. Static labels and fixed glyphs align to the top-left corner of
///    `cmd.rect` and copy only the intersection of the asset with
///    `cmd.rect ∩ plan.reserved ∩ framebuffer`.
/// 3. [`AssetKey::ForegroundOwner`] looks up `AppId` in `registry` first
///    (top-left clipped); otherwise it blits `fg-owner-prefix.px` (`32x24`) at
///    `(cmd.rect.x, cmd.rect.y)` followed by the low 6 uppercase hexadecimal
///    digits of `AppId` at `cmd.rect.x + 32 + i * 8` (`8 px` advance).
///
/// Pixels outside `plan.reserved` are never modified.
pub fn blit_output_plan(
    plan: &OutputDrawPlan,
    assets: &TrustedAssets,
    registry: &AppBitmapRegistry,
    target: &mut FrameBuffer,
) -> BlitReport {
    let desc = target.desc();
    let Some(reserved_clip) = ClipBox::from_reserved(plan.reserved, desc.width(), desc.height())
    else {
        return BlitReport {
            pixels_written: 0,
            reserved: plan.reserved,
        };
    };

    let mut total_written = 0_usize;
    for cmd in &plan.commands {
        let Some(clip) = reserved_clip.intersect_rect(cmd.rect) else {
            continue;
        };
        let written = match cmd.asset {
            AssetKey::BackgroundStrip => {
                tile_clipped_bitmap(assets.bg_strip, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::StatusUnknown => {
                blit_clipped_bitmap(assets.status_unknown, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::StatusNormal => {
                blit_clipped_bitmap(assets.status_normal, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::StatusRestricted => blit_clipped_bitmap(
                assets.status_restricted,
                cmd.rect.x,
                cmd.rect.y,
                clip,
                target,
            ),
            AssetKey::CaptureActive => {
                blit_clipped_bitmap(assets.capture_active, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::CaptureInactive => blit_clipped_bitmap(
                assets.capture_inactive,
                cmd.rect.x,
                cmd.rect.y,
                clip,
                target,
            ),
            AssetKey::DegradedStop => {
                blit_clipped_bitmap(assets.degraded_stop, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::DegradedSwitch => {
                blit_clipped_bitmap(assets.degraded_switch, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::ForegroundNone => {
                blit_clipped_bitmap(assets.fg_none, cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::ShortCodeGlyph(glyph) | AssetKey::TimerGlyph(glyph) => {
                blit_clipped_bitmap(assets.glyph(glyph), cmd.rect.x, cmd.rect.y, clip, target)
            }
            AssetKey::ForegroundOwner(app_id) => {
                if let Some(custom) = registry.get(app_id) {
                    blit_clipped_bitmap(custom, cmd.rect.x, cmd.rect.y, clip, target)
                } else {
                    let mut count = blit_clipped_bitmap(
                        assets.fg_owner_prefix,
                        cmd.rect.x,
                        cmd.rect.y,
                        clip,
                        target,
                    );
                    let raw = app_id.get();
                    for idx in 0..HEX_DIGIT_COUNT {
                        let shift = (HEX_DIGIT_COUNT - 1 - idx) * 4;
                        let nibble = ((raw >> shift) & 0x0F) as u8;
                        let glyph = assets.glyph(hex_nibble_glyph(nibble));
                        if let Some(gx) = cmd
                            .rect
                            .x
                            .checked_add(FG_OWNER_PREFIX_WIDTH + idx * HEX_GLYPH_ADVANCE)
                        {
                            count = count.saturating_add(blit_clipped_bitmap(
                                glyph, gx, cmd.rect.y, clip, target,
                            ));
                        }
                    }
                    count
                }
            }
        };
        total_written = total_written.saturating_add(written);
    }

    BlitReport {
        pixels_written: total_written,
        reserved: plan.reserved,
    }
}

#[cfg(test)]
mod tests {
    use kosmo_indicator::{DrawCommand, Indicator, Input, Limits, OutputKey, PolicyUpdate};

    use super::*;

    #[test]
    fn embedded_assets_decode_with_exact_dimensions_and_opaque_alpha() {
        let assets = TrustedAssets::embedded().unwrap();
        assert_eq!(
            (assets.bg_strip.width(), assets.bg_strip.height()),
            (16, 24)
        );
        assert_eq!(
            (
                assets.status_unknown.width(),
                assets.status_unknown.height()
            ),
            (80, 24)
        );
        assert_eq!(
            (assets.status_normal.width(), assets.status_normal.height()),
            (80, 24)
        );
        assert_eq!(
            (
                assets.status_restricted.width(),
                assets.status_restricted.height()
            ),
            (80, 12)
        );
        assert_eq!(
            (
                assets.capture_active.width(),
                assets.capture_active.height()
            ),
            (80, 24)
        );
        assert_eq!(
            (
                assets.capture_inactive.width(),
                assets.capture_inactive.height()
            ),
            (80, 24)
        );
        assert_eq!(
            (assets.degraded_stop.width(), assets.degraded_stop.height()),
            (40, 24)
        );
        assert_eq!(
            (
                assets.degraded_switch.width(),
                assets.degraded_switch.height()
            ),
            (40, 24)
        );
        assert_eq!((assets.fg_none.width(), assets.fg_none.height()), (80, 24));
        assert_eq!(
            (
                assets.fg_owner_prefix.width(),
                assets.fg_owner_prefix.height()
            ),
            (32, 24)
        );
        for g in [
            GlyphKey::Digit0,
            GlyphKey::Digit1,
            GlyphKey::Digit2,
            GlyphKey::Digit3,
            GlyphKey::Digit4,
            GlyphKey::Digit5,
            GlyphKey::Digit6,
            GlyphKey::Digit7,
            GlyphKey::Digit8,
            GlyphKey::Digit9,
            GlyphKey::HexA,
            GlyphKey::HexB,
            GlyphKey::HexC,
            GlyphKey::HexD,
            GlyphKey::HexE,
            GlyphKey::HexF,
            GlyphKey::Colon,
        ] {
            let bmp = assets.glyph(g);
            assert_eq!((bmp.width(), bmp.height()), (8, 12));
        }
        assert_ne!(
            assets.status_unknown.pixels(),
            assets.status_normal.pixels()
        );
        assert_ne!(
            assets.capture_active.pixels(),
            assets.capture_inactive.pixels()
        );
    }

    #[test]
    fn blit_never_writes_outside_reserved_rect_even_on_oversized_or_offset_commands() {
        let presentation = TrustedPresentation::new().unwrap();
        let sentinel = [0xAA_u8, 0x55, 0x33, 0xFF];
        let mut fb = FrameBuffer::new_opaque_black(120, 64).unwrap();
        for px in fb.bytes_mut().as_chunks_mut::<4>().0 {
            *px = sentinel;
        }

        let reserved = ReservedRect::new(8, 8, 96, 16);
        let plan = OutputDrawPlan {
            output: OutputKey::new(0),
            reserved,
            commands: vec![
                // Deliberately oversized command extending past reserved on all sides.
                DrawCommand {
                    rect: ReservedRect::new(0, 0, 120, 64),
                    asset: AssetKey::BackgroundStrip,
                },
                DrawCommand {
                    rect: ReservedRect::new(8, 8, 80, 24),
                    asset: AssetKey::StatusUnknown,
                },
                DrawCommand {
                    rect: ReservedRect::new(24, 8, 80, 24),
                    asset: AssetKey::ForegroundOwner(AppId::new(0x001A_2B3C)),
                },
            ],
        };

        let report = presentation.render_output(&plan, &mut fb);
        assert!(report.pixels_written > 0);
        for y in 0..64 {
            for x in 0..120 {
                let inside = (8..104).contains(&x) && (8..24).contains(&y);
                let px = fb.pixel_or_black(x, y);
                if !inside {
                    assert_eq!(px, sentinel, "pixel ({x}, {y}) outside reserved modified");
                } else {
                    assert_ne!(px, sentinel, "pixel ({x}, {y}) inside reserved untouched");
                }
            }
        }
    }

    #[test]
    fn foreground_owner_prefers_app_bitmap_registry_then_falls_back_to_prefix_plus_hex() {
        let mut presentation = TrustedPresentation::new().unwrap();
        let mut indicator = Indicator::new(Limits::DEFAULT).unwrap();
        let out = OutputKey::new(0);
        let reserved = ReservedRect::new(0, 0, 320, 24);
        let _ = indicator.step(Input::OutputReservedConfigured {
            output: out,
            rect: reserved,
        });
        let _ = indicator.step(Input::PolicyUpdated(PolicyUpdate::Normal));
        let app = AppId::new(0xDEAD_00AB_CDEF);
        let _ = indicator.step(Input::ForegroundAppChanged(Some(app)));
        let _ = indicator.step(Input::CheckKeyChanged(true));
        let plan = indicator.draw_plan_for(out).unwrap();

        let mut fb_fallback = FrameBuffer::new_opaque_black(320, 48).unwrap();
        presentation.render_output(&plan, &mut fb_fallback);

        // Fallback renders fg-owner-prefix at x=240..272 and low 6 hex digits "ABCDEF" at x=272..320.
        let assets = presentation.assets();
        for y in 0..24 {
            for x in 0..32 {
                assert_eq!(
                    fb_fallback.pixel_or_black(240 + x, y),
                    assets.fg_owner_prefix().pixel(x, y)
                );
            }
        }
        let expected_glyphs = [
            GlyphKey::HexA,
            GlyphKey::HexB,
            GlyphKey::HexC,
            GlyphKey::HexD,
            GlyphKey::HexE,
            GlyphKey::HexF,
        ];
        for (i, glyph) in expected_glyphs.iter().enumerate() {
            let bmp = assets.glyph(*glyph);
            let gx = 272 + (i as u32) * 8;
            for y in 0..12 {
                for x in 0..8 {
                    assert_eq!(
                        fb_fallback.pixel_or_black(gx + x, y),
                        bmp.pixel(x, y),
                        "digit {i} mismatch at ({x}, {y})"
                    );
                }
            }
        }

        // Fallback-tagged IDs are rejected from explicit registration and never resolve in registry.
        let tagged = fallback_app_id(PeerId(app.get()));
        let rejected_bmp =
            OwnedBitmap::from_rgba(80, 24, [0x44_u8, 0x55, 0x66, 0xFF].repeat(80 * 24)).unwrap();
        assert_eq!(
            presentation
                .app_bitmaps_mut()
                .register(tagged, rejected_bmp),
            Err(FallbackAppIdRejected(tagged))
        );
        assert!(presentation.app_bitmaps().get(tagged).is_none());

        // Register a server-trusted stand-in bitmap for `app` and confirm it overrides fallback.
        let custom_px = [0x11_u8, 0x88, 0xCC, 0xFF];
        let custom_bmp = OwnedBitmap::from_rgba(80, 24, custom_px.repeat(80 * 24)).unwrap();
        assert_eq!(
            presentation.app_bitmaps_mut().register(app, custom_bmp),
            Ok(None)
        );

        let mut fb_custom = FrameBuffer::new_opaque_black(320, 48).unwrap();
        presentation.render_output(&plan, &mut fb_custom);
        assert_ne!(fb_custom.bytes(), fb_fallback.bytes());
        for y in 0..24 {
            for x in 240..320 {
                assert_eq!(fb_custom.pixel_or_black(x, y), custom_px);
            }
        }
    }
}
