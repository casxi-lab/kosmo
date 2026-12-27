//! The parts of a formula that a reader goes through and selects.

use alloc::vec::Vec;

use super::{Node, PresentationTree, ResultRole};
use crate::{Fragment, Origin};

/// A part of a result that is selected: a range of the display text of its
/// value, its condition or its assumptions.
///
/// It says what is selected and not which node shows it, so it stays the same
/// when the result is broken into other lines or set in another size. When parts
/// of the result are left out or shown again, [`part_around`](PresentationTree::part_around)
/// gives the part that shows the range then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResultRange {
    /// Which part of the result the range is in.
    pub role: ResultRole,
    /// The items in the [`DisplayBlock`](super::DisplayBlock) of that part.
    pub fragment: Fragment,
}

/// Going through the parts of a formula, as a reader does who selects one of them.
///
/// A part is what one [`Origin`] names: the node that shows it, together with
/// every other node that has the same origin. A node without a source, such as the
/// bars of an absolute value or an added pair of brackets, is no part, and what is
/// inside it counts for the part around it.
///
/// In the tree of a result, and of a line that is read as a whole, the nodes with the
/// same origin are inside or beside each other. In that of a line that is still being
/// typed they need not be: in `sin(` the missing operand and the missing bracket have
/// one origin and are not beside each other, and a reader comes to it twice.
///
/// ```
/// use kosmo_math_model::Origin;
/// use kosmo_math_model::presentation::{DisplayBlock, PresentationTree};
/// use kosmo_math_model::Start;
///
/// let block = DisplayBlock::new("(x + 1)/abs(y)")?;
/// let tree = PresentationTree::of_line(&block.items(), Start::Input);
/// let text = |part: &Origin| match part {
///     Origin::Fragment(range) => block.text_of(*range).unwrap_or_default(),
///     _ => "",
/// };
/// let [whole] = tree.outermost_parts()[..] else {
///     unreachable!("one formula");
/// };
/// let sides = tree.parts_inside(whole);
/// assert_eq!(sides.iter().map(text).collect::<Vec<_>>(), ["(x + 1)", "abs(y)"]);
/// // The bars have no source, so the name comes next.
/// let inner = tree.parts_inside(sides[1]);
/// assert_eq!(inner.iter().map(text).collect::<Vec<_>>(), ["y"]);
/// assert_eq!(tree.part_outside(inner[0]), Some(sides[1]));
/// assert_eq!(tree.part_outside(whole), None);
/// # Ok::<(), kosmo_math_model::presentation::DisplayBlockError>(())
/// ```
impl PresentationTree {
    /// The outermost parts, in reading order: the whole formula, or what a frame
    /// around it holds.
    pub fn outermost_parts(&self) -> Vec<Origin> {
        match self.root().origin() {
            Origin::Frame => parts_below(self.root()),
            origin => vec![origin],
        }
    }

    /// The parts directly inside `part`, in reading order and each once. There
    /// are none for a part without any, for one that the formula does not have
    /// and for [`Origin::Frame`].
    pub fn parts_inside(&self, part: Origin) -> Vec<Origin> {
        self.find(part)
            .map_or_else(Vec::new, |(node, _)| parts_below(node))
    }

    /// The part that `part` is directly inside of. `None` for an outermost one,
    /// for one that the formula does not have and for [`Origin::Frame`].
    pub fn part_outside(&self, part: Origin) -> Option<Origin> {
        self.find(part)?.1
    }

    /// The innermost part that shows all of `range`, or `None` when no part does,
    /// as for a range of another block.
    pub fn part_around(&self, range: Fragment) -> Option<Origin> {
        let shows = |part: &Origin| {
            matches!(part, Origin::Fragment(own) if own.block() == range.block()
                && own.start() <= range.start()
                && range.end() <= own.end())
        };
        let mut found = self.outermost_parts().into_iter().find(shows)?;
        while let Some(inner) = self.parts_inside(found).into_iter().find(shows) {
            found = inner;
        }
        Some(found)
    }

    /// The outermost node that shows `part`, and the part around it.
    fn find(&self, part: Origin) -> Option<(&Node, Option<Origin>)> {
        if part == Origin::Frame {
            return None;
        }
        let mut waiting = vec![(self.root(), None)];
        while let Some((node, outside)) = waiting.pop() {
            let own = node.origin();
            if own == part {
                return Some((node, outside));
            }
            let outside = if own == Origin::Frame {
                outside
            } else {
                Some(own)
            };
            waiting.extend(node.children().map(|child| (child, outside)));
        }
        None
    }
}

/// The nearest parts below `node`, in reading order and each once.
fn parts_below(node: &Node) -> Vec<Origin> {
    let mut parts = Vec::new();
    let mut waiting: Vec<&Node> = node.children().collect();
    waiting.reverse();
    while let Some(next) = waiting.pop() {
        let own = next.origin();
        // A row and the one node in it can show the same.
        if own == Origin::Frame || own == node.origin() {
            let first = waiting.len();
            waiting.extend(next.children());
            waiting[first..].reverse();
        } else if parts.last() != Some(&own) {
            // Holes at the same place show the same, and stand side by side.
            parts.push(own);
        }
    }
    parts
}

#[cfg(test)]
mod tests;
