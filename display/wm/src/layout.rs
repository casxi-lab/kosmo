//! Pure integer geometry and layout derivation for [`crate::FullscreenPolicy`]
//! and stand-in [`crate::WindowPolicy`] implementations.
//!
//! Every function in this module is deterministic, side-effect-free, uses only
//! integer arithmetic (`u64` for edge sums to avoid overflow), and guarantees
//! non-empty, in-bounds rectangles whenever the container bounds are non-empty.

use crate::{PolicyRect, PolicyViewId};

/// Maximum nesting depth of popup views under a non-popup root view.
pub const MAX_POPUP_DEPTH: usize = 4;

/// Maximum nesting depth of task-modal dialogs for a single top-level task.
pub const MAX_MODAL_DEPTH: usize = 2;

/// Maximum number of document-declared application regions per page.
pub const MAX_PAGE_SLOTS: usize = 4;

impl PolicyRect {
    /// Column immediately after the rightmost pixel, computed in `u64` to avoid overflow.
    pub const fn right(self) -> u64 {
        self.x as u64 + self.width as u64
    }

    /// Row immediately after the bottommost pixel, computed in `u64` to avoid overflow.
    pub const fn bottom(self) -> u64 {
        self.y as u64 + self.height as u64
    }

    /// Whether the rectangle covers zero pixels.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether `self` and `other` share at least one pixel.
    ///
    /// Empty rectangles and rectangles touching only along an edge do not intersect.
    pub const fn intersects(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        (self.x as u64) < other.right()
            && (other.x as u64) < self.right()
            && (self.y as u64) < other.bottom()
            && (other.y as u64) < self.bottom()
    }

    /// Whether every pixel of `self` lies inside `outer`.
    pub const fn lies_inside_rect(self, outer: Self) -> bool {
        (self.x as u64) >= (outer.x as u64)
            && (self.y as u64) >= (outer.y as u64)
            && self.right() <= outer.right()
            && self.bottom() <= outer.bottom()
    }

    /// Whether `self` and `other` overlap or share a positive-length edge.
    ///
    /// Corner-only contact and empty rectangles return `false`.
    pub const fn touches_or_intersects(self, other: Self) -> bool {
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

/// Anchor rectangle in parent-view coordinates and requested popup dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupAnchor {
    /// Anchor rectangle relative to the parent view's top-left corner.
    pub anchor: PolicyRect,
    /// Requested popup width in pixels.
    pub width: u32,
    /// Requested popup height in pixels.
    pub height: u32,
}

impl PopupAnchor {
    /// Creates a [`PopupAnchor`] from a parent-relative anchor rectangle and desired size.
    pub const fn new(anchor: PolicyRect, width: u32, height: u32) -> Self {
        Self {
            anchor,
            width,
            height,
        }
    }
}

/// Slot index (`0..MAX_PAGE_SLOTS`) within a document-declared page layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageSlotId(pub u8);

/// Document-declared split arrangement for up to [`MAX_PAGE_SLOTS`] regions
/// inside the application area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageSplit {
    /// Single full-area application region (`1` slot).
    Single,
    /// Two side-by-side regions (`2` slots) with positive horizontal weights.
    Horizontal {
        /// Relative width weight of slot `0` (left).
        left_weight: u16,
        /// Relative width weight of slot `1` (right).
        right_weight: u16,
    },
    /// Two stacked regions (`2` slots) with positive vertical weights.
    Vertical {
        /// Relative height weight of slot `0` (top).
        top_weight: u16,
        /// Relative height weight of slot `1` (bottom).
        bottom_weight: u16,
    },
    /// Full-height left region (slot `0`) and two stacked right regions (slots `1`, `2`).
    LeftAndRightStack {
        /// Relative width weight of the left column.
        left_weight: u16,
        /// Relative width weight of the right column.
        right_weight: u16,
        /// Relative height weight of the upper-right slot (`1`).
        right_top_weight: u16,
        /// Relative height weight of the lower-right slot (`2`).
        right_bottom_weight: u16,
    },
    /// Full-width top region (slot `0`) and two side-by-side bottom regions (slots `1`, `2`).
    TopAndBottomRow {
        /// Relative height weight of the top row.
        top_weight: u16,
        /// Relative height weight of the bottom row.
        bottom_weight: u16,
        /// Relative width weight of the bottom-left slot (`1`).
        bottom_left_weight: u16,
        /// Relative width weight of the bottom-right slot (`2`).
        bottom_right_weight: u16,
    },
    /// Four quadrants (`4` slots: top-left, top-right, bottom-left, bottom-right).
    Grid2x2 {
        /// Relative width weight of the left column.
        left_weight: u16,
        /// Relative width weight of the right column.
        right_weight: u16,
        /// Relative height weight of the top row.
        top_weight: u16,
        /// Relative height weight of the bottom row.
        bottom_weight: u16,
    },
}

impl PageSplit {
    /// Number of declared slots in this split (`1..=MAX_PAGE_SLOTS`).
    pub const fn slot_count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Horizontal { .. } | Self::Vertical { .. } => 2,
            Self::LeftAndRightStack { .. } | Self::TopAndBottomRow { .. } => 3,
            Self::Grid2x2 { .. } => 4,
        }
    }

    /// Whether every split weight is strictly positive.
    pub const fn has_valid_weights(self) -> bool {
        match self {
            Self::Single => true,
            Self::Horizontal {
                left_weight,
                right_weight,
            } => left_weight > 0 && right_weight > 0,
            Self::Vertical {
                top_weight,
                bottom_weight,
            } => top_weight > 0 && bottom_weight > 0,
            Self::LeftAndRightStack {
                left_weight,
                right_weight,
                right_top_weight,
                right_bottom_weight,
            } => {
                left_weight > 0
                    && right_weight > 0
                    && right_top_weight > 0
                    && right_bottom_weight > 0
            }
            Self::TopAndBottomRow {
                top_weight,
                bottom_weight,
                bottom_left_weight,
                bottom_right_weight,
            } => {
                top_weight > 0
                    && bottom_weight > 0
                    && bottom_left_weight > 0
                    && bottom_right_weight > 0
            }
            Self::Grid2x2 {
                left_weight,
                right_weight,
                top_weight,
                bottom_weight,
            } => left_weight > 0 && right_weight > 0 && top_weight > 0 && bottom_weight > 0,
        }
    }
}

/// Document-declared page layout mapping up to [`MAX_PAGE_SLOTS`] application
/// views to non-overlapping slots within the application area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageLayoutSpec {
    /// Split arrangement declared by the active document page.
    pub split: PageSplit,
    /// Optional top-level application view bound to each slot `0..split.slot_count()`.
    pub slots: [Option<PolicyViewId>; MAX_PAGE_SLOTS],
}

impl PageLayoutSpec {
    /// Creates a [`PageLayoutSpec`] with `split` and `slots`.
    pub const fn new(split: PageSplit, slots: [Option<PolicyViewId>; MAX_PAGE_SLOTS]) -> Self {
        Self { split, slots }
    }

    /// Number of declared slots (`1..=MAX_PAGE_SLOTS`).
    pub const fn slot_count(&self) -> usize {
        self.split.slot_count()
    }
}

/// Returns `true` when both right and bottom edges fit inside `u32` address space
/// (`right() <= u32::MAX` and `bottom() <= u32::MAX`).
const fn fits_in_u32_space(rect: PolicyRect) -> bool {
    rect.right() <= u32::MAX as u64 && rect.bottom() <= u32::MAX as u64
}

/// Clamps a requested rectangle into a non-empty `bounds` rectangle so the
/// result is non-empty and lies completely inside `bounds`.
///
/// Returns `None` when `bounds` is empty or its right/bottom edge exceeds `u32::MAX`.
pub const fn clamp_to_bounds(requested: PolicyRect, bounds: PolicyRect) -> Option<PolicyRect> {
    if bounds.is_empty() || !fits_in_u32_space(bounds) {
        return None;
    }
    let width = if requested.width == 0 {
        bounds.width
    } else if requested.width < bounds.width {
        requested.width
    } else {
        bounds.width
    };
    let height = if requested.height == 0 {
        bounds.height
    } else if requested.height < bounds.height {
        requested.height
    } else {
        bounds.height
    };
    let max_x = bounds.x + (bounds.width - width);
    let max_y = bounds.y + (bounds.height - height);
    let x = if requested.x < bounds.x {
        bounds.x
    } else if requested.x > max_x {
        max_x
    } else {
        requested.x
    };
    let y = if requested.y < bounds.y {
        bounds.y
    } else if requested.y > max_y {
        max_y
    } else {
        requested.y
    };
    Some(PolicyRect::new(x, y, width, height))
}

const fn clamp_u64(val: u64, lo: u64, hi: u64) -> u64 {
    if val < lo {
        lo
    } else if val > hi {
        hi
    } else {
        val
    }
}

/// Computes a deterministic, non-empty placement rectangle for a popup.
///
/// - For direct popups (`require_touch_parent == false`), `bounds` equals
///   `parent_rect`, and the popup is positioned below the anchor (or flipped
///   above when below does not fit) then clamped strictly inside `bounds`.
/// - For nested popups (`require_touch_parent == true`), `bounds` is the root
///   non-popup ancestor's rectangle, and the popup is positioned beside its
///   parent (right, then left, then below/above) and clamped so it lies
///   strictly inside `bounds` while touching or intersecting `parent_rect`
///   along a positive-length edge or interior overlap.
///
/// Returns `None` if `bounds` or `parent_rect` is empty, if either rectangle's
/// right/bottom edge exceeds `u32::MAX`, or if `parent_rect` does not lie
/// inside `bounds`.
pub const fn place_popup(
    spec: PopupAnchor,
    parent_rect: PolicyRect,
    bounds: PolicyRect,
    require_touch_parent: bool,
) -> Option<PolicyRect> {
    if bounds.is_empty()
        || parent_rect.is_empty()
        || !fits_in_u32_space(bounds)
        || !fits_in_u32_space(parent_rect)
        || !parent_rect.lies_inside_rect(bounds)
    {
        return None;
    }
    let req_w = if spec.width == 0 { 1 } else { spec.width };
    let req_h = if spec.height == 0 { 1 } else { spec.height };
    let w = if req_w < bounds.width {
        req_w
    } else {
        bounds.width
    };
    let h = if req_h < bounds.height {
        req_h
    } else {
        bounds.height
    };

    let w64 = w as u64;
    let h64 = h as u64;
    let b_left = bounds.x as u64;
    let b_top = bounds.y as u64;
    let b_right = bounds.right();
    let b_bottom = bounds.bottom();
    let max_x = b_right - w64;
    let max_y = b_bottom - h64;

    let p_left = parent_rect.x as u64;
    let p_top = parent_rect.y as u64;
    let p_right = parent_rect.right();
    let p_bottom = parent_rect.bottom();

    // Anchor coordinates in output space, clamped into parent_rect.
    let raw_ax = p_left.saturating_add(spec.anchor.x as u64);
    let ax = clamp_u64(raw_ax, p_left, p_right);
    let raw_ay = p_top.saturating_add(spec.anchor.y as u64);
    let ay = clamp_u64(raw_ay, p_top, p_bottom);
    let a_right = clamp_u64(ax.saturating_add(spec.anchor.width as u64), ax, p_right);
    let a_bottom = clamp_u64(ay.saturating_add(spec.anchor.height as u64), ay, p_bottom);

    let (cand_x, cand_y) = if require_touch_parent {
        // Submenu preference: right of anchor/parent, then left, then below, then above.
        if p_right + w64 <= b_right {
            (p_right, clamp_u64(ay, b_top, max_y))
        } else if p_left >= b_left + w64 {
            (p_left - w64, clamp_u64(ay, b_top, max_y))
        } else if a_bottom + h64 <= b_bottom {
            (clamp_u64(ax, b_left, max_x), a_bottom)
        } else if ay >= b_top + h64 {
            (clamp_u64(ax, b_left, max_x), ay - h64)
        } else {
            (
                clamp_u64(a_right, b_left, max_x),
                clamp_u64(ay, b_top, max_y),
            )
        }
    } else {
        // Root popup preference: below anchor, then above anchor, then clamped.
        let y = if a_bottom + h64 <= b_bottom {
            a_bottom
        } else if ay >= b_top + h64 {
            ay - h64
        } else {
            clamp_u64(ay, b_top, max_y)
        };
        let x = clamp_u64(ax, b_left, max_x);
        (x, y)
    };

    let mut rect = PolicyRect::new(
        clamp_u64(cand_x, b_left, max_x) as u32,
        clamp_u64(cand_y, b_top, max_y) as u32,
        w,
        h,
    );

    if require_touch_parent && !rect.touches_or_intersects(parent_rect) {
        // Guarantee strict y-overlap and x-touch-or-overlap within `bounds`.
        // Because `parent_rect` is non-empty and lies inside `bounds` and
        // `1 <= w <= bounds.width`, `1 <= h <= bounds.height`, both intervals
        // are mathematically non-empty.
        let y_lo = {
            let need = p_top.saturating_sub(h64 - 1);
            if b_top > need { b_top } else { need }
        };
        let y_hi = {
            let need = p_bottom - 1;
            if max_y < need { max_y } else { need }
        };
        let x_lo = {
            let need = p_left.saturating_sub(w64);
            if b_left > need { b_left } else { need }
        };
        let x_hi = if max_x < p_right { max_x } else { p_right };
        let fx = clamp_u64(rect.x as u64, x_lo, x_hi) as u32;
        let fy = clamp_u64(rect.y as u64, y_lo, y_hi) as u32;
        rect = PolicyRect::new(fx, fy, w, h);
    }

    Some(rect)
}

/// Computes a centered, non-empty dialog rectangle strictly inside `container`.
///
/// When `requested` is `Some((rw, rh))` with both dimensions non-zero, those
/// dimensions are clamped to `1..=container.{width,height}`. Otherwise a
/// deterministic default centered footprint (3/4 width by 3/5 height, at least
/// `1x1`) is used.
/// Returns `None` when `container` is empty or its right/bottom edge exceeds `u32::MAX`.
pub const fn place_dialog(
    container: PolicyRect,
    requested: Option<(u32, u32)>,
) -> Option<PolicyRect> {
    if container.is_empty() || !fits_in_u32_space(container) {
        return None;
    }
    let (w, h) = match requested {
        Some((rw, rh)) if rw > 0 && rh > 0 => {
            let cw = if rw < container.width {
                rw
            } else {
                container.width
            };
            let ch = if rh < container.height {
                rh
            } else {
                container.height
            };
            (cw, ch)
        }
        _ => {
            let dw = ((container.width as u64 * 3) / 4) as u32;
            let dh = ((container.height as u64 * 3) / 5) as u32;
            let cw = if dw == 0 { 1 } else { dw };
            let ch = if dh == 0 { 1 } else { dh };
            (cw, ch)
        }
    };
    let x = container.x + (container.width - w) / 2;
    let y = container.y + (container.height - h) / 2;
    Some(PolicyRect::new(x, y, w, h))
}

const fn split_axis(total: u32, weight_a: u16, weight_b: u16) -> Option<(u32, u32)> {
    if total < 2 || weight_a == 0 || weight_b == 0 {
        return None;
    }
    let sum = weight_a as u64 + weight_b as u64;
    let raw_a = ((total as u64) * (weight_a as u64)) / sum;
    let a = if raw_a < 1 {
        1
    } else if raw_a > (total - 1) as u64 {
        total - 1
    } else {
        raw_a as u32
    };
    Some((a, total - a))
}

/// Pure function deriving pairwise-disjoint, non-empty slot rectangles inside
/// `app_rect` for a document-declared [`PageSplit`].
///
/// Returns `Some((rects, count))` where `rects[0..count]` partition `app_rect`
/// exactly without gaps or overlaps, or `None` if `app_rect` is empty, its
/// right/bottom edge exceeds `u32::MAX`, weights are invalid, or `app_rect` is
/// too small (width or height `< 2`) to support a requested split without
/// producing empty rectangles.
pub const fn compute_page_slots(
    app_rect: PolicyRect,
    split: PageSplit,
) -> Option<([PolicyRect; MAX_PAGE_SLOTS], usize)> {
    if app_rect.is_empty() || !fits_in_u32_space(app_rect) || !split.has_valid_weights() {
        return None;
    }
    let zero = PolicyRect::new(0, 0, 0, 0);
    match split {
        PageSplit::Single => Some(([app_rect, zero, zero, zero], 1)),
        PageSplit::Horizontal {
            left_weight,
            right_weight,
        } => {
            let Some((lw, rw)) = split_axis(app_rect.width, left_weight, right_weight) else {
                return None;
            };
            let r0 = PolicyRect::new(app_rect.x, app_rect.y, lw, app_rect.height);
            let r1 = PolicyRect::new(app_rect.x + lw, app_rect.y, rw, app_rect.height);
            Some(([r0, r1, zero, zero], 2))
        }
        PageSplit::Vertical {
            top_weight,
            bottom_weight,
        } => {
            let Some((th, bh)) = split_axis(app_rect.height, top_weight, bottom_weight) else {
                return None;
            };
            let r0 = PolicyRect::new(app_rect.x, app_rect.y, app_rect.width, th);
            let r1 = PolicyRect::new(app_rect.x, app_rect.y + th, app_rect.width, bh);
            Some(([r0, r1, zero, zero], 2))
        }
        PageSplit::LeftAndRightStack {
            left_weight,
            right_weight,
            right_top_weight,
            right_bottom_weight,
        } => {
            let Some((lw, rw)) = split_axis(app_rect.width, left_weight, right_weight) else {
                return None;
            };
            let Some((th, bh)) = split_axis(app_rect.height, right_top_weight, right_bottom_weight)
            else {
                return None;
            };
            let r0 = PolicyRect::new(app_rect.x, app_rect.y, lw, app_rect.height);
            let r1 = PolicyRect::new(app_rect.x + lw, app_rect.y, rw, th);
            let r2 = PolicyRect::new(app_rect.x + lw, app_rect.y + th, rw, bh);
            Some(([r0, r1, r2, zero], 3))
        }
        PageSplit::TopAndBottomRow {
            top_weight,
            bottom_weight,
            bottom_left_weight,
            bottom_right_weight,
        } => {
            let Some((th, bh)) = split_axis(app_rect.height, top_weight, bottom_weight) else {
                return None;
            };
            let Some((lw, rw)) =
                split_axis(app_rect.width, bottom_left_weight, bottom_right_weight)
            else {
                return None;
            };
            let r0 = PolicyRect::new(app_rect.x, app_rect.y, app_rect.width, th);
            let r1 = PolicyRect::new(app_rect.x, app_rect.y + th, lw, bh);
            let r2 = PolicyRect::new(app_rect.x + lw, app_rect.y + th, rw, bh);
            Some(([r0, r1, r2, zero], 3))
        }
        PageSplit::Grid2x2 {
            left_weight,
            right_weight,
            top_weight,
            bottom_weight,
        } => {
            let Some((lw, rw)) = split_axis(app_rect.width, left_weight, right_weight) else {
                return None;
            };
            let Some((th, bh)) = split_axis(app_rect.height, top_weight, bottom_weight) else {
                return None;
            };
            let r0 = PolicyRect::new(app_rect.x, app_rect.y, lw, th);
            let r1 = PolicyRect::new(app_rect.x + lw, app_rect.y, rw, th);
            let r2 = PolicyRect::new(app_rect.x, app_rect.y + th, lw, bh);
            let r3 = PolicyRect::new(app_rect.x + lw, app_rect.y + th, rw, bh);
            Some(([r0, r1, r2, r3], 4))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_geometry_handles_edges_and_high_coordinates() {
        let r = PolicyRect::new(u32::MAX - 10, u32::MAX - 20, 10, 20);
        assert_eq!(r.right(), u64::from(u32::MAX));
        assert_eq!(r.bottom(), u64::from(u32::MAX));
        assert!(!r.is_empty());
        assert!(PolicyRect::new(0, 0, 0, 5).is_empty());
        assert!(PolicyRect::new(0, 0, 5, 0).is_empty());

        let a = PolicyRect::new(10, 20, 30, 40);
        assert!(a.lies_inside_rect(PolicyRect::new(0, 0, 100, 100)));
        assert!(!a.lies_inside_rect(PolicyRect::new(11, 20, 100, 100)));
        assert!(a.intersects(PolicyRect::new(39, 59, 5, 5)));
        assert!(!a.intersects(PolicyRect::new(40, 20, 10, 10)));
        assert!(a.touches_or_intersects(PolicyRect::new(40, 20, 10, 10)));
        // Corner-only contact must return false.
        assert!(!a.touches_or_intersects(PolicyRect::new(40, 60, 10, 10)));
    }

    #[test]
    fn direct_popup_drops_below_flips_above_and_clamps_inside_parent() {
        let parent = PolicyRect::new(0, 24, 320, 216); // y in [24, 240)
        // Fits below anchor.
        let below = place_popup(
            PopupAnchor::new(PolicyRect::new(10, 10, 40, 20), 100, 60),
            parent,
            parent,
            false,
        )
        .unwrap();
        assert_eq!(below, PolicyRect::new(10, 54, 100, 60));
        assert!(below.lies_inside_rect(parent));

        // Near bottom edge -> flips above anchor.
        let flipped = place_popup(
            PopupAnchor::new(PolicyRect::new(10, 180, 40, 20), 100, 60),
            parent,
            parent,
            false,
        )
        .unwrap();
        assert_eq!(flipped, PolicyRect::new(10, 144, 100, 60));
        assert!(flipped.lies_inside_rect(parent));

        // Oversized popup clamps cleanly to parent dimensions.
        let clamped = place_popup(
            PopupAnchor::new(PolicyRect::new(300, 200, 50, 50), 999, 999),
            parent,
            parent,
            false,
        )
        .unwrap();
        assert_eq!(clamped, parent);
    }

    #[test]
    fn nested_popup_always_inside_root_and_touching_parent() {
        let root = PolicyRect::new(0, 48, 320, 192);
        // Parent near right edge -> submenu flips left and shares edge.
        let parent_right = PolicyRect::new(220, 80, 100, 40);
        let child = place_popup(
            PopupAnchor::new(PolicyRect::new(0, 10, 100, 16), 120, 50),
            parent_right,
            root,
            true,
        )
        .unwrap();
        assert_eq!(child, PolicyRect::new(100, 90, 120, 50));
        assert!(child.lies_inside_rect(root));
        assert!(child.touches_or_intersects(parent_right));

        // Tight container where neither side nor below/above fits without overlap.
        let tiny_root = PolicyRect::new(10, 30, 50, 40);
        let tight_parent = PolicyRect::new(15, 35, 40, 30);
        let fallback = place_popup(
            PopupAnchor::new(PolicyRect::new(39, 29, 10, 10), 45, 35),
            tight_parent,
            tiny_root,
            true,
        )
        .unwrap();
        assert!(fallback.lies_inside_rect(tiny_root));
        assert!(fallback.touches_or_intersects(tight_parent));

        // Pathological 1x1 root and parent.
        let one = PolicyRect::new(0, 24, 1, 1);
        let child_one = place_popup(
            PopupAnchor::new(PolicyRect::new(0, 0, 1, 1), 10, 10),
            one,
            one,
            true,
        )
        .unwrap();
        assert_eq!(child_one, one);
        assert!(child_one.touches_or_intersects(one));
    }

    #[test]
    fn page_slots_partition_app_rect_without_overlap_or_gaps() {
        let app = PolicyRect::new(0, 48, 640, 312);
        let splits = [
            PageSplit::Single,
            PageSplit::Horizontal {
                left_weight: 1,
                right_weight: 2,
            },
            PageSplit::Vertical {
                top_weight: 3,
                bottom_weight: 1,
            },
            PageSplit::LeftAndRightStack {
                left_weight: 1,
                right_weight: 1,
                right_top_weight: 2,
                right_bottom_weight: 3,
            },
            PageSplit::TopAndBottomRow {
                top_weight: 1,
                bottom_weight: 2,
                bottom_left_weight: 1,
                bottom_right_weight: 1,
            },
            PageSplit::Grid2x2 {
                left_weight: 1,
                right_weight: 3,
                top_weight: 2,
                bottom_weight: 1,
            },
        ];
        let total_area = u64::from(app.width) * u64::from(app.height);
        for split in splits {
            let (rects, count) = compute_page_slots(app, split).unwrap();
            assert_eq!(count, split.slot_count());
            let mut sum = 0_u64;
            for i in 0..count {
                assert!(!rects[i].is_empty(), "{split:?} slot {i}");
                assert!(rects[i].lies_inside_rect(app), "{split:?} slot {i}");
                sum += u64::from(rects[i].width) * u64::from(rects[i].height);
                for j in (i + 1)..count {
                    assert!(
                        !rects[i].intersects(rects[j]),
                        "{split:?} slots {i} and {j} overlap"
                    );
                }
            }
            assert_eq!(sum, total_area, "{split:?} exact partition");
        }

        // Zero weight and 1px axis are rejected cleanly.
        assert!(
            compute_page_slots(
                app,
                PageSplit::Horizontal {
                    left_weight: 0,
                    right_weight: 1
                }
            )
            .is_none()
        );
        assert!(
            compute_page_slots(
                PolicyRect::new(0, 0, 1, 100),
                PageSplit::Horizontal {
                    left_weight: 1,
                    right_weight: 1
                }
            )
            .is_none()
        );
    }

    #[test]
    fn dialog_centering_clamps_and_stays_inside_container() {
        let app = PolicyRect::new(0, 24, 320, 216);
        let default_rect = place_dialog(app, None).unwrap();
        assert_eq!(default_rect, PolicyRect::new(40, 67, 240, 129));
        assert!(default_rect.lies_inside_rect(app));

        let custom = place_dialog(app, Some((200, 100))).unwrap();
        assert_eq!(custom, PolicyRect::new(60, 82, 200, 100));
        assert!(custom.lies_inside_rect(app));

        let oversized = place_dialog(app, Some((1000, 1000))).unwrap();
        assert_eq!(oversized, app);
    }

    #[test]
    fn high_coordinate_bounds_past_u32_max_return_none_without_overflow() {
        let overflow_x = PolicyRect::new(u32::MAX - 5, 0, 10, 10);
        let overflow_y = PolicyRect::new(0, u32::MAX - 5, 10, 10);
        for bad in [overflow_x, overflow_y] {
            assert_eq!(clamp_to_bounds(PolicyRect::new(0, 0, 5, 5), bad), None);
            assert_eq!(
                place_popup(
                    PopupAnchor::new(PolicyRect::new(0, 0, 2, 2), 4, 4),
                    bad,
                    bad,
                    false,
                ),
                None
            );
            assert_eq!(place_dialog(bad, Some((4, 4))), None);
            assert_eq!(
                compute_page_slots(
                    bad,
                    PageSplit::Horizontal {
                        left_weight: 1,
                        right_weight: 1,
                    },
                ),
                None
            );
        }

        // Exact boundary right() == u32::MAX and bottom() == u32::MAX succeeds safely.
        let exact = PolicyRect::new(u32::MAX - 10, u32::MAX - 10, 10, 10);
        assert_eq!(
            clamp_to_bounds(PolicyRect::new(0, 0, 4, 4), exact),
            Some(PolicyRect::new(u32::MAX - 10, u32::MAX - 10, 4, 4))
        );
        let dlg = place_dialog(exact, Some((4, 4))).unwrap();
        assert!(dlg.lies_inside_rect(exact));
        let pop = place_popup(
            PopupAnchor::new(PolicyRect::new(2, 2, 2, 2), 4, 4),
            exact,
            exact,
            false,
        )
        .unwrap();
        assert!(pop.lies_inside_rect(exact));
        let (slots, count) = compute_page_slots(
            exact,
            PageSplit::Horizontal {
                left_weight: 1,
                right_weight: 1,
            },
        )
        .unwrap();
        assert_eq!(count, 2);
        assert!(slots[0].lies_inside_rect(exact));
        assert!(slots[1].lies_inside_rect(exact));
        assert!(!slots[0].intersects(slots[1]));
    }
}
