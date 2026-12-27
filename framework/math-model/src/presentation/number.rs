//! The presentation tree of a number that is not shown as its exact text.

use super::{Node, NodeKind, Operator, PresentationTree, Symbol};
use crate::Origin;
use crate::number_format::DecimalNumber;

/// The tree of `number`, which shows the exact number at `origin`: after ≈ when
/// it is rounded.
///
/// One node has `origin`, that of all digits with their sign and their power of
/// ten. What is in it shows no part of the exact text, and neither does the ≈
/// before it, so they are [`Origin::Frame`].
pub(super) fn tree_of(number: &DecimalNumber, origin: Origin) -> Option<PresentationTree> {
    let mut nodes = Vec::new();
    if number.is_negative() {
        nodes.push(sign(Operator::prefix(Symbol::Minus))?);
    }
    nodes.push(frame(NodeKind::Number(number.significand().to_owned()))?);
    if let Some(exponent) = number.exponent() {
        nodes.push(sign(Operator::infix(Symbol::Cross))?);
        nodes.push(frame(NodeKind::Superscript {
            base: frame(NodeKind::Number("10".to_owned()))?,
            exponent: integer(exponent)?,
        })?);
    }
    let shown = match nodes.as_slice() {
        [one] => one.kind().clone(),
        _ => NodeKind::Row(nodes),
    };
    let shown = Node::new(shown, origin).ok()?;
    if !number.is_rounded() {
        return Some(PresentationTree::new(shown));
    }
    let row = vec![sign(Operator::infix(Symbol::AlmostEqual))?, shown];
    frame(NodeKind::Row(row)).map(PresentationTree::new)
}

/// The integer `value`, a row of its minus sign and its digits when it has one.
fn integer(value: i64) -> Option<Node> {
    let digits = frame(NodeKind::Number(value.unsigned_abs().to_string()))?;
    if value >= 0 {
        return Some(digits);
    }
    let minus = sign(Operator::prefix(Symbol::Minus))?;
    frame(NodeKind::Row(vec![minus, digits]))
}

fn sign(operator: Operator) -> Option<Node> {
    frame(NodeKind::Operator(operator))
}

/// A node that shows no part of the exact text. A number nests a few levels, so
/// it is never too deep.
fn frame(kind: NodeKind) -> Option<Node> {
    Node::new(kind, Origin::Frame).ok()
}

#[cfg(test)]
mod tests;
