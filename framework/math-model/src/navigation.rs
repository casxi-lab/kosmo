//! Where the cursor goes from a place: through every position of a formula, a
//! slot in the place of its template.

use crate::structure::{Content, Item, NodeId, Position};

impl Content {
    /// The position after `from` in reading order; `None` at the end of the
    /// line. Before a template that is the start of its first slot, and at the
    /// end of a slot the start of the next one or, after the last, the
    /// position after the template.
    pub(crate) fn next(&self, from: Position) -> Option<Position> {
        match self.block(from.block)?.get(from.index) {
            Some(&Item::Template(template, kind)) => {
                let first = *kind.reading_order().first()?;
                Some(start(*self.slots(template).get(first)?))
            }
            Some(Item::Char(_)) => Some(Position {
                index: from.index + 1,
                ..from
            }),
            None => {
                let (around, slot) = self.around(from.block)?;
                let next = self.neighbour(around, slot, 1);
                Some(next.map_or(
                    Position {
                        index: around.index + 1,
                        ..around
                    },
                    start,
                ))
            }
        }
    }

    /// The position before `from` in reading order; `None` at the start of
    /// the line.
    pub(crate) fn previous(&self, from: Position) -> Option<Position> {
        let Some(before) = from.index.checked_sub(1) else {
            let (around, slot) = self.around(from.block)?;
            let previous = self.neighbour(around, slot, -1);
            return Some(previous.map_or(around, |slot| self.end(slot)));
        };
        match self.block(from.block)?.get(before) {
            Some(&Item::Template(template, kind)) => {
                let last = *kind.reading_order().last()?;
                Some(self.end(*self.slots(template).get(last)?))
            }
            _ => Some(Position {
                index: before,
                ..from
            }),
        }
    }

    /// Every position in reading order.
    pub(crate) fn positions(&self) -> Vec<Position> {
        let mut positions = Vec::new();
        let mut left = vec![start(NodeId::ROOT)];
        while let Some(at) = left.pop() {
            positions.push(at);
            let Some(item) = self.block(at.block).and_then(|items| items.get(at.index)) else {
                continue;
            };
            left.push(Position {
                index: at.index + 1,
                ..at
            });
            if let Item::Template(template, kind) = *item {
                // The slot that is read first is taken first, so it is put on
                // the stack last.
                let slots = self.slots(template);
                let order = kind.reading_order().iter().rev();
                left.extend(order.filter_map(|&slot| slots.get(slot).copied().map(start)));
            }
        }
        positions
    }

    /// The position after the last item of `block`.
    pub(crate) fn end(&self, block: NodeId) -> Position {
        Position {
            block,
            index: self.block(block).map_or(0, <[Item]>::len),
        }
    }

    /// The slot that the cursor visits `steps` after `slot` in the template at
    /// `place`.
    fn neighbour(&self, place: Position, slot: usize, steps: isize) -> Option<NodeId> {
        let Some(&Item::Template(template, kind)) = self.block(place.block)?.get(place.index)
        else {
            return None;
        };
        let order = kind.reading_order();
        let at = order.iter().position(|&other| other == slot)?;
        let next = *order.get(at.checked_add_signed(steps)?)?;
        self.slots(template).get(next).copied()
    }
}

const fn start(block: NodeId) -> Position {
    Position { block, index: 0 }
}
