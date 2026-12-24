//! Tables and lists of conditions.

use crate::metrics::MathConstant;
use crate::sizes::{bound, fx, half_in_pixels, pixels_up};
use crate::tree::{Engine, Reach, Shape};

impl Engine<'_> {
    /// The node `index`, whose children are the cells of a table with
    /// `columns` columns: flush left, the columns an em apart, and between
    /// the ink of two rows the height of an x. A table is `centered` on the
    /// axis; the baseline of a list is that of its first row.
    pub(crate) fn table(&mut self, index: usize, columns: usize, centered: bool) -> Shape {
        let size = self.size(index);
        let cells = self.children(index);
        let mut widths = vec![0; columns];
        for row in cells.chunks(columns) {
            for (width, cell) in widths.iter_mut().zip(row) {
                let shape = &self.cells[*cell].shape;
                *width = shape.leaning_width().max(*width);
            }
        }
        let between = fx(self.metrics.x_height().into(), size, self.units(0));
        // How far the baseline of each row is below that of the first.
        let mut drops = Vec::new();
        let mut whole: Option<Reach> = None;
        let mut last: Option<(i32, Reach)> = None;
        for row in cells.chunks(columns) {
            let ink = row
                .iter()
                .fold(None, |ink, cell| {
                    Reach::joined(ink, self.cells[*cell].shape.reach)
                })
                .unwrap_or(Reach { top: 0, bottom: 0 });
            let drop = last.map_or(0, |(drop, above)| {
                bound(drop + pixels_up(bound(ink.top - above.bottom + between)))
            });
            drops.push(drop);
            whole = Reach::joined(whole, Some(ink.raised(-drop)));
            last = Some((drop, ink));
        }
        let Reach { top, bottom } = whole.unwrap_or(Reach { top: 0, bottom: 0 });
        let rise = if centered {
            let axis = self.constant(MathConstant::AxisHeight, size);
            half_in_pixels(2 * axis - top - bottom)
        } else {
            0
        };
        let mut width = 0;
        for (row, drop) in cells.chunks(columns).zip(drops) {
            let mut left = 0;
            for (cell, own) in row.iter().zip(&widths) {
                self.place(*cell, left, bound(rise - drop));
                width = bound(left + own).max(width);
                left = bound(left + own + size);
            }
        }
        Shape {
            width,
            reach: whole.map(|ink| ink.raised(rise)),
            boxed: true,
            ..Shape::default()
        }
    }

    /// The children of the node `index`.
    fn children(&self, index: usize) -> Vec<usize> {
        let mut children = Vec::new();
        let mut next = index + 1;
        while next < self.cells[index].end {
            children.push(next);
            next = self.cells[next].end;
        }
        children
    }
}
