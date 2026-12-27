//! The text that a copy of a result, or of one part of it, has.

use alloc::borrow::ToOwned;

use super::{DisplayBlock, ResultRange, ResultRole};
use crate::display::{Content, DisplayItem};
use crate::parse::start_of;
use crate::{Fragment, Snapshot, Start};

/// A result or one part of it as text, from [`DisplayItem::copied`] and
/// [`DisplayItem::copied_part`].
///
/// ```
/// use kosmo_math_model::Start;
/// use kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
/// use kosmo_math_model::presentation::ResultRange;
/// use kosmo_math_model::version::Versions;
///
/// let item = DisplayItem {
///     versions: Versions::default(),
///     content: Content::Answer(Answer {
///         kind: ValueKind::FunctionValue,
///         text: "1/log(x)".to_string(),
///         condition: Some("x != 0".to_string()),
///         assumptions: None,
///     }),
/// };
/// // The condition belongs to the value, so both together are text alone.
/// let whole = item.copied().unwrap();
/// assert_eq!(whole.text(), "1/log(x)\ncondition: x != 0");
/// assert_eq!(whole.start(), None);
///
/// // The denominator is a formula of its own.
/// let parts = item.parts()?;
/// let tree = parts[0].tree();
/// let below = tree.parts_inside(tree.outermost_parts()[0])[1];
/// let kosmo_math_model::Origin::Fragment(fragment) = below else {
///     unreachable!("a part of the text");
/// };
/// let part = item.copied_part(ResultRange { role: parts[0].role(), fragment }).unwrap();
/// assert_eq!((part.text(), part.start()), ("log(x)", Some(Start::Input)));
/// # Ok::<(), kosmo_math_model::presentation::DisplayBlockError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CopiedText {
    text: String,
    start: Option<Start>,
}

impl CopiedText {
    /// `text`, which is a formula from `start` when a line can hold what is read
    /// from there.
    fn new(text: String, start: Option<Start>) -> CopiedText {
        let start =
            start.filter(|start| matches!(Snapshot::read_templates(&text, *start), Ok(Some(_))));
        CopiedText { text, start }
    }

    /// The text as kalyx writes it, and never less of it than the result has, also
    /// when parts of the result are left out on the screen.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text itself.
    pub fn into_text(self) -> String {
        self.text
    }

    /// The start symbol from which the text is read as the same formula, or `None`
    /// for a text that is no formula by itself or says more than one.
    pub const fn start(&self) -> Option<Start> {
        self.start
    }
}

impl DisplayItem {
    /// The copy of the whole result: its value, with a line for its condition and
    /// one for its assumptions when it has them. Only a value without them, of a kind
    /// that [is read back](crate::display::ValueKind::start), is a formula. `None` for
    /// an item that is no value.
    pub fn copied(&self) -> Option<CopiedText> {
        let text = self.content.copied_text().filter(|text| !text.is_empty())?;
        let start = match &self.content {
            Content::Value(_) => Some(Start::Input),
            // The lines of a condition and of the assumptions are in no formula.
            Content::Answer(answer) => answer.kind.start(),
            _ => None,
        };
        Some(CopiedText::new(text.into_owned(), start))
    }

    /// The copy of the part `range`, or `None` when the item does not have it.
    ///
    /// The whole value is the whole result, as [`DisplayItem::copied`] gives it. Of
    /// a part in it the copy has the characters of its range. They are a formula when
    /// they are one operand of the value, with or without the brackets around it, and
    /// a line can hold them: not a sign, the name of a function, the brackets with its
    /// arguments, some digits of a number or some terms of a sum. A condition and
    /// what is in it are text, and so are assumptions and a part of a value of which
    /// [the block has only the beginning](super::ResultPart::cut_from).
    pub fn copied_part(&self, range: ResultRange) -> Option<CopiedText> {
        let parts = self.parts().ok()?;
        let part = parts.iter().find(|part| part.role() == range.role)?;
        let block = part.block();
        let shown = block.text_of(range.fragment)?;
        if shown.is_empty() {
            return None;
        }
        if shown.len() == block.text().len() {
            return match range.role {
                ResultRole::Value(_) => self.copied(),
                // The block can have only the beginning of a long text.
                role => Some(CopiedText::new(self.detail(role)?.to_owned(), None)),
            };
        }
        let start = match range.role {
            // The block can end in the middle of an operand.
            ResultRole::Value(kind) if part.cut_from().is_none() => kind
                .start()
                .and_then(|start| operand_start(block, start, range.fragment)),
            _ => None,
        };
        Some(CopiedText::new(shown.to_owned(), start))
    }

    /// The whole text of the condition or of the assumptions.
    fn detail(&self, role: ResultRole) -> Option<&str> {
        let Content::Answer(answer) = &self.content else {
            return None;
        };
        match role {
            ResultRole::Condition => answer.condition.as_deref(),
            ResultRole::Assumptions => answer.assumptions.as_deref(),
            ResultRole::Value(_) => None,
        }
    }
}

/// The start symbol from which the operand `fragment` of the formula `block`, which
/// is read from `start`, is read by itself. `None` when it is no operand, or a
/// condition or a binding.
fn operand_start(block: &DisplayBlock, start: Start, fragment: Fragment) -> Option<Start> {
    let tree = crate::parse(&block.items(), start);
    start_of(&tree, start, fragment)
}

#[cfg(test)]
mod tests;
