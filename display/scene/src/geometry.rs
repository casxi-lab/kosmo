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

    /// The number of pixels covered by the rectangle.
    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// Whether `self` and `other` share at least one pixel. Empty rectangles
    /// never intersect, and rectangles that only touch along an edge do not
    /// intersect.
    pub const fn intersects(self, other: Rect) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        (self.x as u64) < other.right()
            && (other.x as u64) < self.right()
            && (self.y as u64) < other.bottom()
            && (other.y as u64) < self.bottom()
    }

    /// Whether every pixel of `self` lies inside `outer`.
    pub const fn lies_inside_rect(self, outer: Rect) -> bool {
        (self.x as u64) >= (outer.x as u64)
            && (self.y as u64) >= (outer.y as u64)
            && self.right() <= outer.right()
            && self.bottom() <= outer.bottom()
    }

    /// Whether `self` and `other` intersect or share a positive-length edge.
    /// Empty rectangles and rectangles that meet only at a corner return
    /// `false`.
    pub const fn touches_or_intersects(self, other: Rect) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        let x_overlap = (self.x as u64) < other.right() && (other.x as u64) < self.right();
        let y_overlap = (self.y as u64) < other.bottom() && (other.y as u64) < self.bottom();
        let x_touch = self.right() == other.x as u64 || other.right() == self.x as u64;
        let y_touch = self.bottom() == other.y as u64 || other.bottom() == self.y as u64;
        (x_overlap && y_overlap) || (x_touch && y_overlap) || (y_touch && x_overlap)
    }
}

/// The largest axis-aligned non-empty rectangle inside an output of `size`
/// that does not intersect `reserved`.
///
/// When `reserved` is `None`, the entire output is returned. When `reserved`
/// covers the entire output, `None` is returned. Equal areas break ties in
/// fixed order: below, right, above, then left of `reserved`.
pub(crate) const fn largest_safe_rect(size: Size, reserved: Option<Rect>) -> Option<Rect> {
    if size.is_empty() {
        return None;
    }
    let Some(res) = reserved else {
        return Some(Rect::new(0, 0, size.width, size.height));
    };
    let width = size.width as u64;
    let height = size.height as u64;

    let mut best: Option<Rect> = None;
    let mut best_area = 0_u64;

    // Candidate 1: below reserved.
    if res.bottom() < height {
        let cand = Rect::new(
            0,
            res.bottom() as u32,
            size.width,
            (height - res.bottom()) as u32,
        );
        let area = cand.area();
        if area > best_area {
            best = Some(cand);
            best_area = area;
        }
    }
    // Candidate 2: right of reserved.
    if res.right() < width {
        let cand = Rect::new(
            res.right() as u32,
            0,
            (width - res.right()) as u32,
            size.height,
        );
        let area = cand.area();
        if area > best_area {
            best = Some(cand);
            best_area = area;
        }
    }
    // Candidate 3: above reserved.
    if res.y > 0 {
        let cand = Rect::new(0, 0, size.width, res.y);
        let area = cand.area();
        if area > best_area {
            best = Some(cand);
            best_area = area;
        }
    }
    // Candidate 4: left of reserved.
    if res.x > 0 {
        let cand = Rect::new(0, 0, res.x, size.height);
        let area = cand.area();
        if area > best_area {
            best = Some(cand);
        }
    }
    best
}

/// Fits a non-empty rectangle `old` deterministically into a non-empty `safe`
/// rectangle by clamping its dimensions to `safe` and clamping its origin so
/// the result lies completely inside `safe`.
pub(crate) const fn fit_into_safe(old: Rect, safe: Rect) -> Rect {
    let width = if old.width < safe.width {
        old.width
    } else {
        safe.width
    };
    let height = if old.height < safe.height {
        old.height
    } else {
        safe.height
    };
    let max_x = safe.x + (safe.width - width);
    let max_y = safe.y + (safe.height - height);
    let x = if old.x < safe.x {
        safe.x
    } else if old.x > max_x {
        max_x
    } else {
        old.x
    };
    let y = if old.y < safe.y {
        safe.y
    } else if old.y > max_y {
        max_y
    } else {
        old.y
    };
    Rect::new(x, y, width, height)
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

    #[test]
    fn intersects_and_touching_edges_behave_accurately() {
        let a = Rect::new(10, 20, 30, 40); // x: [10, 40), y: [20, 60)
        // 1-pixel overlap on each corner.
        assert!(a.intersects(Rect::new(39, 59, 10, 10)));
        assert!(a.intersects(Rect::new(0, 0, 11, 21)));
        // Edge-touching does not intersect, but does touch_or_intersect.
        let right_edge = Rect::new(40, 25, 10, 10);
        let left_edge = Rect::new(0, 25, 10, 10);
        let bottom_edge = Rect::new(15, 60, 10, 10);
        let top_edge = Rect::new(15, 10, 10, 10);
        for neighbor in [right_edge, left_edge, bottom_edge, top_edge] {
            assert!(!a.intersects(neighbor), "{neighbor:?}");
            assert!(a.touches_or_intersects(neighbor), "{neighbor:?}");
        }
        // Corner-only touching, 1-pixel separation, and empty rects (both on
        // the edge and strictly inside `a`) return false.
        for detached in [
            Rect::new(40, 60, 10, 10),
            Rect::new(41, 25, 10, 10),
            Rect::new(15, 61, 10, 10),
            Rect::new(10, 20, 0, 10),
            Rect::new(10, 20, 10, 0),
            Rect::new(15, 25, 0, 10),
            Rect::new(15, 25, 10, 0),
        ] {
            assert!(!a.intersects(detached), "{detached:?}");
            assert!(!detached.intersects(a), "{detached:?}");
            assert!(!a.touches_or_intersects(detached), "{detached:?}");
            assert!(!detached.touches_or_intersects(a), "{detached:?}");
        }
    }

    #[test]
    fn largest_safe_rect_follows_area_and_tie_order() {
        // Symmetric centered reserved rect in 100x100: all 4 strips have
        // equal area (100*40 = 4000 vs 40*100 = 4000). Tie order: below first.
        let size = Size::new(100, 100);
        let centered = Rect::new(40, 40, 20, 20);
        assert_eq!(
            largest_safe_rect(size, Some(centered)),
            Some(Rect::new(0, 60, 100, 40))
        );
        // Reserved touching bottom: below is empty; right (40x100), above
        // (100x40), and left (40x100) tie at 4000 -> right wins.
        let bottom = Rect::new(40, 40, 20, 60);
        assert_eq!(
            largest_safe_rect(size, Some(bottom)),
            Some(Rect::new(60, 0, 40, 100))
        );
        // Reserved touching bottom and right: above vs left tie at 4000 -> above wins.
        let bottom_right = Rect::new(40, 40, 60, 60);
        assert_eq!(
            largest_safe_rect(size, Some(bottom_right)),
            Some(Rect::new(0, 0, 100, 40))
        );
        // Only left strip remains.
        let right_full = Rect::new(30, 0, 70, 100);
        assert_eq!(
            largest_safe_rect(size, Some(right_full)),
            Some(Rect::new(0, 0, 30, 100))
        );
        // 100% reserved returns None.
        assert_eq!(
            largest_safe_rect(size, Some(Rect::new(0, 0, 100, 100))),
            None
        );
        // No reserved area returns full output.
        assert_eq!(
            largest_safe_rect(size, None),
            Some(Rect::new(0, 0, 100, 100))
        );
        // Empty output size returns None.
        assert_eq!(largest_safe_rect(Size::new(0, 100), None), None);
        assert_eq!(largest_safe_rect(Size::new(100, 0), None), None);
    }

    #[test]
    fn fit_into_safe_clamps_dimensions_and_origin_without_overflow() {
        let safe = Rect::new(20, 30, 100, 80); // x: [20, 120), y: [30, 110)
        // Larger than safe -> shrinks to safe exactly.
        assert_eq!(fit_into_safe(Rect::new(0, 0, 800, 480), safe), safe);
        // Origin before safe -> pushed into safe preserving smaller dimensions.
        assert_eq!(
            fit_into_safe(Rect::new(5, 10, 40, 25), safe),
            Rect::new(20, 30, 40, 25)
        );
        // Origin beyond safe -> pulled back so right/bottom align with safe.
        assert_eq!(
            fit_into_safe(Rect::new(200, 200, 40, 25), safe),
            Rect::new(80, 85, 40, 25)
        );
        // Origin inside safe and fits -> preserved exactly.
        assert_eq!(
            fit_into_safe(Rect::new(35, 45, 40, 25), safe),
            Rect::new(35, 45, 40, 25)
        );
        // Near u32::MAX without overflow.
        let high = Rect::new(u32::MAX - 10, u32::MAX - 10, 10, 10);
        assert_eq!(
            fit_into_safe(Rect::new(u32::MAX - 2, u32::MAX - 2, 2, 2), high),
            Rect::new(u32::MAX - 2, u32::MAX - 2, 2, 2)
        );
    }
}
