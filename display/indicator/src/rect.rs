//! Integer pixel rectangles for per-output reserved areas and draw commands.
//!
//! Edge calculations widen to `u64` so origins near `u32::MAX` never wrap.

/// Minimum width in pixels of a configured reserved indicator area.
///
/// Guarantees every horizontal slot and bounded restricted-mode glyph sequence
/// receives at least one pixel of width inside the reserved area.
pub const MIN_RESERVED_WIDTH: u32 = 32;

/// Minimum height in pixels of a configured reserved indicator area.
///
/// Guarantees both upper status slots and lower restricted-mode glyph slots
/// receive positive height inside the reserved area.
pub const MIN_RESERVED_HEIGHT: u32 = 8;

/// An integer pixel rectangle `(x, y, width, height)` in output coordinates.
///
/// The rectangle covers pixels `[x, x + width)` horizontally and
/// `[y, y + height)` vertically.
///
/// ```
/// use kosmo_indicator::ReservedRect;
///
/// let area = ReservedRect::new(0, 0, 320, 24);
/// let slot = ReservedRect::new(8, 2, 64, 12);
/// assert!(!area.is_empty());
/// assert!(area.contains_rect(slot));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReservedRect {
    /// Leftmost pixel column.
    pub x: u32,
    /// Topmost pixel row.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl ReservedRect {
    /// Creates a rectangle with top-left `(x, y)` and dimensions
    /// `(width, height)`.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> ReservedRect {
        ReservedRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns the exclusive right edge in `u64` pixels without overflow.
    pub const fn right(self) -> u64 {
        self.x as u64 + self.width as u64
    }

    /// Returns the exclusive bottom edge in `u64` pixels without overflow.
    pub const fn bottom(self) -> u64 {
        self.y as u64 + self.height as u64
    }

    /// Returns `true` when the rectangle has zero width or zero height.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Returns `true` when both exclusive edges stay within `u32::MAX`,
    /// guaranteeing all sub-rectangle coordinates fit in `u32`.
    pub const fn fits_u32_edges(self) -> bool {
        self.right() <= u32::MAX as u64 && self.bottom() <= u32::MAX as u64
    }

    /// Returns `true` when `inner` is non-empty and every pixel of `inner`
    /// lies within `self`, computed in `u64` without overflow.
    pub const fn contains_rect(self, inner: ReservedRect) -> bool {
        if self.is_empty() || inner.is_empty() {
            return false;
        }
        (inner.x as u64) >= (self.x as u64)
            && (inner.y as u64) >= (self.y as u64)
            && inner.right() <= self.right()
            && inner.bottom() <= self.bottom()
    }
}
