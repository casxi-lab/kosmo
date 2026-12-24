//! Superscripts and subscripts.

use crate::metrics::{Corner, MathConstant};
use crate::sizes::{bound, pixels_up};
use crate::tree::{Edge, Engine, Reach, Shape};

/// The baseline of a script, above that of its base, and the heights at
/// which the kerns between the two are looked up.
struct Meeting {
    shift: i32,
    heights: [i32; 2],
}

impl Engine<'_> {
    /// The node `index` whose base has the subscript `below`, the superscript
    /// `above` or both.
    pub(crate) fn scripts(
        &mut self,
        index: usize,
        below: Option<usize>,
        above: Option<usize>,
    ) -> Shape {
        let size = self.size(index);
        let base = self.cells[index + 1].shape;
        // Of ink that is not there, both edges are on the baseline.
        let edges = |shape: Shape| shape.reach.unwrap_or(Reach { top: 0, bottom: 0 });
        let shape_of = |script: Option<usize>| script.map(|script| self.cells[script].shape);
        let (sub, sup) = (shape_of(below), shape_of(above));

        let mut up = sup.map_or(0, |sup| self.superscript_shift(index, base, edges(sup)));
        let mut down = sub.map_or(0, |sub| self.subscript_shift(index, base, edges(sub)));
        if let (Some(sub), Some(sup)) = (sub, sup) {
            let bottom = up + edges(sup).bottom;
            let gap = bottom - (edges(sub).top - down);
            let least = self.constant(MathConstant::SubSuperscriptGapMin, size);
            let missing = (least - gap).max(0);
            // The superscript makes room first, but only up to a height.
            let highest = self.constant(MathConstant::SuperscriptBottomMaxWithSubscript, size);
            let raised = missing.min((highest - bottom).max(0));
            up = bound(up + raised);
            down = bound(down + missing - raised);
        }
        let (up, down) = (pixels_up(up), pixels_up(down));

        let mut shape = Shape {
            width: base.width,
            reach: base.reach,
            first: base.first,
            boxed: true,
            name: base.name,
            ..Shape::default()
        };
        self.place(index + 1, 0, 0);
        if let (Some(above), Some(sup)) = (above, sup) {
            let meeting = Meeting {
                shift: up,
                heights: [up + edges(sup).bottom, edges(base).top],
            };
            let corners = [Corner::TopRight, Corner::BottomLeft];
            let kern = self.kern_of(base.last, sup.first, corners, &meeting);
            let left = bound(base.width + base.italic + kern).max(0);
            self.attach(&mut shape, above, left, up);
        }
        if let (Some(below), Some(sub)) = (below, sub) {
            let meeting = Meeting {
                shift: -down,
                heights: [edges(sub).top - down, edges(base).bottom],
            };
            let corners = [Corner::BottomRight, Corner::TopLeft];
            let kern = self.kern_of(base.last, sub.first, corners, &meeting);
            let left = bound(base.width + kern).max(0);
            self.attach(&mut shape, below, left, -down);
        }
        let space = self.constant(MathConstant::SpaceAfterScript, size);
        shape.width = bound(shape.width + space).max(0);
        shape
    }

    /// How far a superscript with the ink `script` stands above the baseline
    /// of `base` by itself.
    fn superscript_shift(&self, index: usize, base: Shape, script: Reach) -> i32 {
        let size = self.size(index);
        let shift = if self.cells[index].style.cramped {
            MathConstant::SuperscriptShiftUpCramped
        } else {
            MathConstant::SuperscriptShiftUp
        };
        let least = self.constant(MathConstant::SuperscriptBottomMin, size);
        let shift = self.constant(shift, size).max(least - script.bottom);
        if !base.boxed {
            return shift;
        }
        let drop = self.constant(MathConstant::SuperscriptBaselineDropMax, size);
        shift.max(base.reach.map_or(0, |reach| reach.top) - drop)
    }

    /// How far a subscript with the ink `script` stands below the baseline
    /// of `base` by itself.
    fn subscript_shift(&self, index: usize, base: Shape, script: Reach) -> i32 {
        let size = self.size(index);
        let highest = self.constant(MathConstant::SubscriptTopMax, size);
        let shift = self
            .constant(MathConstant::SubscriptShiftDown, size)
            .max(script.top - highest);
        if !base.boxed {
            return shift;
        }
        let drop = self.constant(MathConstant::SubscriptBaselineDropMin, size);
        shift.max(drop - base.reach.map_or(0, |reach| reach.bottom))
    }

    /// The smaller of the sums of the two kerns, that of the last glyph of a
    /// base and that of the first glyph of a script, at two heights above
    /// the baseline of the base.
    fn kern_of(
        &self,
        base: Option<Edge>,
        script: Option<Edge>,
        [near, far]: [Corner; 2],
        meeting: &Meeting,
    ) -> i32 {
        let sums = meeting.heights.map(|height| {
            let height = bound(height);
            let own = bound(height - meeting.shift);
            self.kern(base, near, height) + self.kern(script, far, own)
        });
        bound(sums[0].min(sums[1]))
    }

    /// Places the script `index` and adds it to `shape`.
    fn attach(&mut self, shape: &mut Shape, index: usize, left: i32, rise: i32) {
        self.place(index, left, rise);
        let script = self.cells[index].shape;
        let right = bound(left + script.width + script.italic);
        shape.width = shape.width.max(right);
        let reach = script.reach.map(|reach| reach.raised(rise));
        shape.reach = Reach::joined(shape.reach, reach);
    }
}
