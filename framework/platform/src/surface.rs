//! Surfaces, their buffers, the capabilities of a backend and resource
//! identities.

use core::fmt;

use kosmo_types::{BufferDesc, DamageRect, MAX_BUFFER_SIDE, PixelFormat};

use crate::event::SurfaceId;

/// A size in whole pixels, each side 1 to `MAX_BUFFER_SIDE` of
/// `kosmo-types`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelSize {
    width: u32,
    height: u32,
}

impl PixelSize {
    /// The size `width` by `height`, or `None` when a side is 0 or more
    /// than `MAX_BUFFER_SIDE`.
    pub const fn new(width: u32, height: u32) -> Option<PixelSize> {
        if width == 0 || height == 0 || width > MAX_BUFFER_SIDE || height > MAX_BUFFER_SIDE {
            None
        } else {
            Some(PixelSize { width, height })
        }
    }

    /// The width in pixels.
    pub const fn width(self) -> u32 {
        self.width
    }

    /// The height in pixels.
    pub const fn height(self) -> u32 {
        self.height
    }
}

/// What a surface is for.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceRole {
    /// The main surface of an application.
    Main,
    /// A transient pop-up anchored to a rectangle of a live parent surface.
    Popup {
        /// The live parent surface.
        parent: SurfaceId,
        /// Anchor rectangle in parent surface pixel coordinates.
        anchor: DamageRect,
    },
    /// A dialog surface, optionally attached to a live parent surface.
    ///
    /// Application dialogs may not attach to a [`SurfaceRole::Overlay`]
    /// parent or any surface whose ancestor chain contains an
    /// [`SurfaceRole::Overlay`]. The platform interface exposes no z-order
    /// query; compositor stacking order (keeping application dialogs below
    /// shell, overlay and trusted layers) is enforced by the scene tree and
    /// display server.
    Dialog {
        /// Optional live parent surface.
        parent: Option<SurfaceId>,
        /// Whether the dialog is modal to its parent or application.
        modal: bool,
    },
    /// A shell overlay surface.
    Overlay,
}

/// A request for a surface: its role, its size and the format of its
/// buffer, which is one of the accepted formats of
/// [`Capabilities::caps`](crate::Capabilities::caps).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceRequest {
    /// The role.
    pub role: SurfaceRole,
    /// The size in pixels.
    pub size: PixelSize,
    /// The pixel format of the buffer.
    pub format: PixelFormat,
}

/// The buffer of a surface, borrowed from the backend until the caller
/// presents it, so nothing writes to it after presentation.
#[derive(Debug)]
pub struct PixelBufferMut<'a> {
    /// The description of the buffer: the surface's size and format.
    pub desc: BufferDesc,
    /// The bytes of the buffer, `desc.byte_len()` of them.
    pub bytes: &'a mut [u8],
}

/// Maximum number of distinct pixel formats held inline by [`PlatformCaps`].
///
/// Coupled to the fixed four-variant set of `kosmo_types::PixelFormat`
/// (`Rgba8Premul`, `Xrgb8888`, `Rgb565`, `Argb8888Premul`). If a new
/// `PixelFormat` variant is ever added, this constant must be raised to match.
const MAX_CAP_FORMATS_U8: u8 = 4;
const MAX_CAP_FORMATS: usize = MAX_CAP_FORMATS_U8 as usize;
const _: () = assert!(MAX_CAP_FORMATS == 4 && MAX_CAP_FORMATS == MAX_CAP_FORMATS_U8 as usize);

/// What a backend supports: the accepted pixel formats, in the backend's order
/// of preference, and the output size.
///
/// Formats are stored inline in a fixed-size array of length
/// `MAX_CAP_FORMATS` (`4`, matching the four `PixelFormat` variants) so
/// `PlatformCaps` and [`PlatformEvent`](crate::PlatformEvent) remain `Copy`
/// without heap allocation.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlatformCaps {
    formats: [PixelFormat; MAX_CAP_FORMATS],
    format_count: u8,
    output: PixelSize,
}

impl fmt::Debug for PlatformCaps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformCaps")
            .field("formats", &self.formats())
            .field("output", &self.output)
            .finish()
    }
}

impl PlatformCaps {
    /// The capabilities of accepting `formats`, of which a repeated format
    /// counts once, on an output of `output`.
    ///
    /// At most `4` distinct formats are stored inline (covering every variant
    /// of `kosmo_types::PixelFormat`); any hypothetical distinct formats
    /// beyond that capacity would be truncated.
    pub fn new(formats: Vec<PixelFormat>, output: PixelSize) -> PlatformCaps {
        let mut stored = [PixelFormat::Rgba8Premul; MAX_CAP_FORMATS];
        let mut count = 0_usize;
        for format in formats {
            if !stored[..count].contains(&format) && count < MAX_CAP_FORMATS {
                stored[count] = format;
                count += 1;
            }
        }
        let format_count = u8::try_from(count).unwrap_or(MAX_CAP_FORMATS_U8);
        PlatformCaps {
            formats: stored,
            format_count,
            output,
        }
    }

    /// The accepted pixel formats, the preferred first.
    pub fn formats(&self) -> &[PixelFormat] {
        &self.formats[..usize::from(self.format_count)]
    }

    /// Whether `format` is accepted.
    pub fn accepts(&self, format: PixelFormat) -> bool {
        self.formats().contains(&format)
    }

    /// The size of the output in pixels.
    pub fn output(&self) -> PixelSize {
        self.output
    }
}

/// The identity of a resource that
/// [`ResourceProvider::resource`](crate::ResourceProvider::resource)
/// returns: its file name in the asset manifest of the crate that owns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceId(&'static str);

impl ResourceId {
    /// The resource named `name`.
    pub const fn new(name: &'static str) -> ResourceId {
        ResourceId(name)
    }

    /// The name of the resource.
    pub const fn name(self) -> &'static str {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `PlatformCaps` deduplicates all formats and supports empty capabilities.
    #[test]
    fn platform_caps_empty_and_debug_hide_unused_slots() {
        let size = PixelSize::new(32, 16).unwrap();
        let empty = PlatformCaps::new(vec![], size);
        assert!(empty.formats().is_empty());
        assert!(!empty.accepts(PixelFormat::Rgba8Premul));
        assert!(!format!("{empty:?}").contains("Rgba8Premul"));

        let a = PlatformCaps::new(
            vec![
                PixelFormat::Xrgb8888,
                PixelFormat::Rgba8Premul,
                PixelFormat::Xrgb8888,
            ],
            size,
        );
        let b = PlatformCaps::new(vec![PixelFormat::Xrgb8888, PixelFormat::Rgba8Premul], size);
        assert_eq!(a, b);
        assert_eq!(
            a.formats(),
            &[PixelFormat::Xrgb8888, PixelFormat::Rgba8Premul]
        );
    }

    #[test]
    fn platform_caps_deduplicates_all_four_formats_and_is_copy() {
        let size = PixelSize::new(64, 48).unwrap();
        let all = vec![
            PixelFormat::Rgba8Premul,
            PixelFormat::Xrgb8888,
            PixelFormat::Rgba8Premul,
            PixelFormat::Rgb565,
            PixelFormat::Argb8888Premul,
            PixelFormat::Rgb565,
        ];
        let caps = PlatformCaps::new(all, size);
        let copied = caps;
        assert_eq!(caps, copied);
        assert_eq!(
            caps.formats(),
            &[
                PixelFormat::Rgba8Premul,
                PixelFormat::Xrgb8888,
                PixelFormat::Rgb565,
                PixelFormat::Argb8888Premul,
            ]
        );
        assert_eq!(caps.output(), size);
        for fmt in [
            PixelFormat::Rgba8Premul,
            PixelFormat::Xrgb8888,
            PixelFormat::Rgb565,
            PixelFormat::Argb8888Premul,
        ] {
            assert!(caps.accepts(fmt));
        }

        let single = PlatformCaps::new(vec![PixelFormat::Rgb565], size);
        assert_eq!(single.formats(), &[PixelFormat::Rgb565]);
        assert!(single.accepts(PixelFormat::Rgb565));
        assert!(!single.accepts(PixelFormat::Rgba8Premul));
    }

    #[test]
    fn max_cap_formats_matches_all_known_pixel_formats() {
        const ALL_FORMATS: [PixelFormat; 4] = [
            PixelFormat::Rgba8Premul,
            PixelFormat::Xrgb8888,
            PixelFormat::Rgb565,
            PixelFormat::Argb8888Premul,
        ];
        assert_eq!(MAX_CAP_FORMATS, ALL_FORMATS.len());
        let caps = PlatformCaps::new(ALL_FORMATS.to_vec(), PixelSize::new(8, 8).unwrap());
        assert_eq!(caps.formats().len(), MAX_CAP_FORMATS);
        for fmt in ALL_FORMATS {
            assert!(caps.accepts(fmt));
        }
    }
}
