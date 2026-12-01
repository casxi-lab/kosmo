//! Geometry in whole pixels of an output: sizes, points and rectangles.
//!
//! The origin is the top-left pixel of an output, `x` grows to the right
//! and `y` grows down. A rectangle covers the pixels from its left and top
//! edges up to, but not including, its right and bottom edges. The edges
//! are computed in `u64`, where the sum of two `u32` values always fits,
//! so no rectangle overflows, however close to `u32::MAX` it lies.

/// The size of an output in pixels.
///
/// ```
/// use kosmo_scene::Size;
///
/// let size = Size::new(800, 480);
/// assert_eq!((size.width, size.height), (800, 480));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Size {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
}

impl Size {
    /// The size of `width` by `height` pixels.
    pub const fn new(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    /// Whether the size has no pixel: its width or its height is 0.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether `point` is a pixel of an output of this size.
    ///
    /// ```
    /// use kosmo_scene::{Point, Size};
    ///
    /// let size = Size::new(800, 480);
    /// assert!(size.contains(Point::new(799, 479)));
    /// assert!(!size.contains(Point::new(800, 0)));
    /// ```
    pub const fn contains(self, point: Point) -> bool {
        point.x < self.width && point.y < self.height
    }
}

/// A pixel of an output: its column `x` and its row `y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Point {
    /// The column, from 0 at the left edge.
    pub x: u32,
    /// The row, from 0 at the top edge.
    pub y: u32,
}

impl Point {
    /// The pixel in column `x` and row `y`.
    pub const fn new(x: u32, y: u32) -> Point {
        Point { x, y }
    }
}

/// A rectangle of pixels of an output: its top-left pixel (`x`, `y`) and
/// its width and height.
///
/// Any four values make a rectangle; whether a placement may use it is
/// decided by the view tree, which rejects an empty rectangle and one that
/// does not lie entirely inside its output.
///
/// ```
/// use kosmo_scene::{Point, Rect, Size};
///
/// let rect = Rect::new(10, 20, 30, 40);
/// assert!(rect.contains(Point::new(10, 20)));
/// assert!(rect.contains(Point::new(39, 59)));
/// assert!(!rect.contains(Point::new(40, 59)));
/// assert!(rect.lies_inside(Size::new(40, 60)));
/// assert!(!rect.lies_inside(Size::new(39, 60)));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    /// The column of the leftmost pixels.
    pub x: u32,
    /// The row of the top pixels.
    pub y: u32,
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
}

impl Rect {
    /// The rectangle of `width` by `height` pixels whose top-left pixel is
    /// (`x`, `y`).
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// The column after the rightmost pixels, which may not fit in a `u32`.
    pub const fn right(self) -> u64 {
        // Both are below 2^32, so the sum fits in a u64.
        self.x as u64 + self.width as u64
    }

    /// The row after the bottom pixels, which may not fit in a `u32`.
    pub const fn bottom(self) -> u64 {
        // Both are below 2^32, so the sum fits in a u64.
        self.y as u64 + self.height as u64
    }

    /// Whether the rectangle has no pixel: its width or its height is 0.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether `point` is one of the rectangle's pixels: at or right of its
    /// left edge and left of its right edge, at or below its top edge and
    /// above its bottom edge.
    pub const fn contains(self, point: Point) -> bool {
        let (x, y) = (point.x as u64, point.y as u64);
        self.x as u64 <= x && x < self.right() && self.y as u64 <= y && y < self.bottom()
    }

    /// Whether every pixel of the rectangle is a pixel of an output of
    /// `size`: its right edge is at most the output's width and its bottom
    /// edge at most its height. An empty rectangle with such edges lies
    /// inside too.
    pub const fn lies_inside(self, size: Size) -> bool {
        self.right() <= size.width as u64 && self.bottom() <= size.height as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_near_the_largest_coordinate_do_not_overflow() {
        let rect = Rect::new(u32::MAX, u32::MAX, u32::MAX, 1);
        assert_eq!(rect.right(), 2 * u64::from(u32::MAX));
        assert_eq!(rect.bottom(), u64::from(u32::MAX) + 1);
        assert!(rect.contains(Point::new(u32::MAX, u32::MAX)));
        assert!(!rect.lies_inside(Size::new(u32::MAX, u32::MAX)));
        let last = Rect::new(u32::MAX - 1, u32::MAX - 1, 1, 1);
        assert!(last.lies_inside(Size::new(u32::MAX, u32::MAX)));
        assert!(last.contains(Point::new(u32::MAX - 1, u32::MAX - 1)));
        assert!(!last.contains(Point::new(u32::MAX, u32::MAX - 1)));
    }

    #[test]
    fn a_rectangle_holds_its_left_and_top_edges_and_not_its_right_and_bottom_edges() {
        let rect = Rect::new(2, 3, 4, 5);
        for (x, y, inside) in [
            (2, 3, true),
            (5, 7, true),
            (1, 3, false),
            (2, 2, false),
            (6, 3, false),
            (2, 8, false),
            (6, 8, false),
        ] {
            assert_eq!(rect.contains(Point::new(x, y)), inside, "({x}, {y})");
        }
    }

    #[test]
    fn an_empty_rectangle_holds_no_pixel() {
        for rect in [
            Rect::new(5, 5, 0, 3),
            Rect::new(5, 5, 3, 0),
            Rect::new(0, 0, 0, 0),
        ] {
            assert!(rect.is_empty());
            for x in 0..10 {
                for y in 0..10 {
                    assert!(!rect.contains(Point::new(x, y)));
                }
            }
        }
        assert!(!Rect::new(0, 0, 1, 1).is_empty());
        assert!(Size::new(0, 1).is_empty() && Size::new(1, 0).is_empty());
        assert!(!Size::new(1, 1).is_empty());
    }
}
