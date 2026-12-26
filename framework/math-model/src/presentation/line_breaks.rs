//! Where a long formula may go on in the next line.
//!
//! The layout engine and the character grid both break lines at these places
//! and nowhere else. `docs/architecture.md` has the rule under the name
//! `line_breaking`.

use core::slice;

use super::{Form, Node, NodeKind, Operator, PresentationTree, Symbol};

impl PresentationTree {
    /// The signs before which a line of the formula may end, in reading order,
    /// each as the number of its node: the root is 0, and every other node
    /// follows the one that it is in and the nodes before it there.
    ///
    /// These are the infix signs of relations, additions and multiplications
    /// of the outermost row, or of that of each condition of a list. The nodes
    /// of a row that stands in the outermost row count as if they were in its
    /// place, such as the factors of a term. There is no such place at the start
    /// of a formula, between a pair of brackets or bars or in the parts of any
    /// other node.
    ///
    /// ```
    /// use kosmo_math_model::presentation::{NodeKind, PresentationTree};
    /// use kosmo_math_model::{EditBuffer, Start};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("a - (b + c)*d")?;
    /// let tree = PresentationTree::of_line(&line.snapshot().content(), Start::Input);
    /// // The row, a, −, the product, its brackets with five nodes, ⋅ and d.
    /// assert_eq!(tree.root().count(), 12);
    /// assert_eq!(tree.line_breaks(), [2, 10]);
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    pub fn line_breaks(&self) -> Vec<usize> {
        let mut breaks = Vec::new();
        for (first, formula) in self.formulas() {
            let mut open = vec![Open::new(slice::from_ref(formula))];
            // The number of the node that comes next, and whether a line would
            // have nothing before it.
            let (mut next, mut is_first) = (first, true);
            while let Some(row) = open.last_mut() {
                let Some(node) = row.rest.next() else {
                    open.pop();
                    continue;
                };
                if let (NodeKind::Row(nodes), 0) = (node.kind(), row.pairs) {
                    next += 1;
                    open.push(Open::new(nodes));
                    continue;
                }
                match node.kind() {
                    NodeKind::Operator(sign) if sign.is_stretchy() => match sign.form() {
                        Form::Prefix => row.pairs += 1,
                        _ => row.pairs = row.pairs.saturating_sub(1),
                    },
                    NodeKind::Operator(sign)
                        if row.pairs == 0 && !is_first && starts_a_line(*sign) =>
                    {
                        breaks.push(next);
                    }
                    _ => {}
                }
                next += node.count();
                is_first = false;
            }
        }
        breaks
    }

    /// The formulas that are broken by themselves, the conditions of a list or
    /// else the whole one, each with the number of its node.
    pub(super) fn formulas(&self) -> impl Iterator<Item = (usize, &Node)> {
        let (first, formulas) = match self.root().kind() {
            NodeKind::ConditionList(conditions) => (1, conditions.as_slice()),
            _ => (0, slice::from_ref(self.root())),
        };
        formulas.iter().scan(first, |next, formula| {
            let number = *next;
            *next += formula.count();
            Some((number, formula))
        })
    }
}

/// A row whose nodes are gone through.
struct Open<'a> {
    rest: slice::Iter<'a, Node>,
    /// The number of brackets and bars around the next node.
    pairs: usize,
}

impl<'a> Open<'a> {
    fn new(nodes: &'a [Node]) -> Open<'a> {
        Open {
            rest: nodes.iter(),
            pairs: 0,
        }
    }
}

/// Whether a line may start with the sign.
fn starts_a_line(sign: Operator) -> bool {
    sign.form() == Form::Infix
        && matches!(
            sign.symbol(),
            Symbol::Equal
                | Symbol::NotEqual
                | Symbol::Less
                | Symbol::LessOrEqual
                | Symbol::Greater
                | Symbol::GreaterOrEqual
                | Symbol::Binding
                | Symbol::AlmostEqual
                | Symbol::Plus
                | Symbol::Minus
                | Symbol::PlusMinus
                | Symbol::Times
                | Symbol::Cross
        )
}

#[cfg(test)]
mod tests;
