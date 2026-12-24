//! Rows: nodes side by side with the spaces between them.

use kosmo_math_model::HoleKind;
use kosmo_math_model::presentation::{Form, NodeKind, Operator, Symbol};

use crate::sizes::{bound, fx};
use crate::tree::{Engine, Reach, Shape, TooLarge, growing, is_mark, item_from, opens_table};

/// The space beside a multiplication sign that is not drawn next to a name
/// of two or more letters, in 1/18 em.
const BESIDE_A_NAME: i64 = 3;

/// The space between the brace of a piecewise value and its table, in 1/18 em.
const BEFORE_A_TABLE: i64 = 3;

/// The space before a badge, in 1/18 em.
const BEFORE_A_BADGE: i64 = 9;

/// The spaces around an item of a row, in 1/18 em, and whether it encloses
/// what stands beside it.
#[derive(Clone, Copy, Default)]
struct Sides {
    left: i64,
    right: i64,
    /// A left bracket or bar, after which there is no space.
    opens: bool,
    /// A right bracket or bar, before which there is no space.
    closes: bool,
}

impl Sides {
    fn of(kind: &NodeKind) -> Sides {
        match kind {
            NodeKind::Operator(sign) => Sides::of_sign(sign),
            NodeKind::Hole(HoleKind::MissingRightBracket) => Sides {
                closes: true,
                ..Sides::default()
            },
            _ => Sides::default(),
        }
    }

    fn of_sign(sign: &Operator) -> Sides {
        let (left, right) = match (sign.form(), sign.symbol()) {
            (
                Form::Infix,
                Symbol::Plus | Symbol::Minus | Symbol::PlusMinus | Symbol::And | Symbol::Or,
            ) => (4, 4),
            (Form::Infix, Symbol::Times | Symbol::Cross) => (3, 3),
            (
                Form::Infix,
                Symbol::Equal
                | Symbol::NotEqual
                | Symbol::Less
                | Symbol::LessOrEqual
                | Symbol::Greater
                | Symbol::GreaterOrEqual
                | Symbol::Binding
                | Symbol::AlmostEqual,
            ) => (5, 5),
            (Form::Infix, Symbol::Comma) => (0, 3),
            _ => (0, 0),
        };
        Sides {
            left,
            right,
            opens: matches!(
                (sign.form(), sign.symbol()),
                (
                    Form::Prefix,
                    Symbol::LeftBracket | Symbol::LeftBrace | Symbol::Bar
                )
            ),
            closes: matches!(
                (sign.form(), sign.symbol()),
                (Form::Postfix, Symbol::RightBracket | Symbol::Bar)
            ),
        }
    }
}

/// The item that was placed last, with the end of its box.
struct Placed {
    index: usize,
    sides: Sides,
    shape: Shape,
    right: i32,
}

impl Engine<'_> {
    /// The row `index`, which is not loose: its items side by side, those of
    /// loose rows among them.
    pub(crate) fn row(&mut self, index: usize) -> Result<Shape, TooLarge> {
        self.grow(index)?;
        let end = self.cells[index].end;
        let size = self.size(index);
        let level = self.cells[index].style.level;
        let mut shape = Shape {
            blank: true,
            ..Shape::default()
        };
        let mut last: Option<Placed> = None;
        // The items since the last one that are not drawn, and whether a
        // multiplication sign is among them.
        let mut blanks: Vec<usize> = Vec::new();
        let mut times = false;
        let mut next = item_from(&self.cells, index + 1, end);
        while let Some(item) = next {
            next = item_from(&self.cells, self.cells[item].end, end);
            let own = self.cells[item].shape;
            let kind = self.cells[item].node.kind();
            if own.blank {
                times |= matches!(
                    kind,
                    NodeKind::Operator(sign)
                        if (sign.form(), sign.symbol()) == (Form::Infix, Symbol::InvisibleTimes)
                );
                blanks.push(item);
                continue;
            }
            let sides = Sides::of(kind);
            let left = match &last {
                None => 0,
                Some(last) => {
                    let mut space = 0;
                    if level == 0 {
                        space += if sides.closes { 0 } else { last.sides.right };
                        space += if last.sides.opens { 0 } else { sides.left };
                    }
                    if times && (last.shape.name || own.name) {
                        space += BESIDE_A_NAME;
                    }
                    space += match kind {
                        NodeKind::Badge(_) => BEFORE_A_BADGE,
                        NodeKind::Table(_) if opens_table(&self.cells[last.index]) => {
                            BEFORE_A_TABLE
                        }
                        _ => 0,
                    };
                    let gap = bound(last.shape.italic + fx(space, size, 18));
                    bound(last.right + gap).max(0)
                }
            };
            // What is not drawn stands in the middle of the gap.
            let middle = last.as_ref().map_or(0, |last| (last.right + left) / 2);
            for blank in blanks.drain(..) {
                self.place(blank, middle, 0);
            }
            times = false;
            self.place(item, left, 0);
            let right = bound(left + own.width);
            shape.width = shape.width.max(right);
            shape.reach = Reach::joined(shape.reach, own.reach);
            if last.is_none() {
                shape.first = own.first;
            }
            last = Some(Placed {
                index: item,
                sides,
                shape: own,
                right,
            });
        }
        if let Some(last) = last {
            shape.blank = false;
            shape.italic = last.shape.italic;
            shape.last = last.shape.last;
            shape.boxed = last.shape.boxed;
        }
        for blank in blanks {
            self.place(blank, shape.width, 0);
        }
        self.fold_loose(index)?;
        Ok(shape)
    }

    /// Gives the signs of the row `index` that grow their shapes, after the
    /// height of everything else in it.
    fn grow(&mut self, index: usize) -> Result<(), TooLarge> {
        let end = self.cells[index].end;
        let mut signs = Vec::new();
        let mut content = None;
        let mut next = item_from(&self.cells, index + 1, end);
        while let Some(item) = next {
            let cell = &self.cells[item];
            next = item_from(&self.cells, cell.end, end);
            match growing(cell) {
                Some(sign) => signs.push((item, *sign)),
                None => content = Reach::joined(content, cell.shape.reach),
            }
        }
        for (item, sign) in signs {
            let from = self.drawn();
            let shape = self.grown(item, sign, content)?;
            self.finish(item, from, shape);
        }
        Ok(())
    }

    /// Gives the loose nodes whose nodes stand in the row `index` their shapes,
    /// around the boxes of their nodes, and measures the places of these from
    /// them instead of from the row `index`.
    fn fold_loose(&mut self, index: usize) -> Result<(), TooLarge> {
        let end = self.cells[index].end;
        // Those below another node than a loose one stand in a row there.
        let mut found = Vec::new();
        let mut next = index + 1;
        while next < end {
            if self.cells[next].loose {
                found.push(next);
                next += 1;
            } else {
                next = self.cells[next].end;
            }
        }
        // From the end, so the nodes of a loose node come before it.
        for loose in found.into_iter().rev() {
            let (from, to) = (loose + 1, self.cells[loose].end);
            // The first node is the leftmost, unless one leans back over it.
            let (mut left, mut right) = (self.cells[from].left, 0);
            let mut shape = Shape::default();
            let mut child = from;
            while child < to {
                let cell = &self.cells[child];
                left = left.min(cell.left);
                right = right.max(cell.left + cell.shape.width);
                shape.reach = Reach::joined(shape.reach, cell.shape.reach);
                child = cell.end;
            }
            shape.width = bound(right - left);
            child = from;
            while child < to {
                self.cells[child].left -= left;
                child = self.cells[child].end;
            }
            let from = self.drawn();
            if is_mark(&self.cells[loose]) {
                self.underline(loose, &shape)?;
            }
            self.finish(loose, from, shape);
            self.place(loose, left, 0);
        }
        Ok(())
    }
}
