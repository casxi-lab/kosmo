//! The display text of a result as a block of characters.

use core::fmt;

use crate::display::MAX_DISPLAY_BYTES;
use crate::{Fragment, Item, Items, NodeId};

/// The display text of a result as a block of characters that cannot be
/// edited. The same [`parse`](crate::parse) reads it as reads a line of
/// input, and the same origins name its parts: the block, whose identity is 0
/// in every result, and a range of items.
///
/// Each character is one item. A block takes every character but the control
/// characters, those of the category `Cc`, also one that no line of input can
/// hold and one that [cannot be seen](super::is_invisible).
///
/// ```
/// use kosmo_math_model::presentation::{DisplayBlock, NodeKind, PresentationTree};
/// use kosmo_math_model::{Origin, Start};
///
/// let block = DisplayBlock::new("1/2")?;
/// let tree = PresentationTree::of_line(&block.items(), Start::Input);
/// let NodeKind::Fraction { denominator, .. } = tree.root().kind() else {
///     unreachable!("a division");
/// };
/// let Origin::Fragment(two) = denominator.origin() else {
///     unreachable!("a part of the text");
/// };
/// assert_eq!(two.range(), 2..3);
/// assert_eq!(block.text_of(two), Some("2"));
/// # Ok::<(), kosmo_math_model::presentation::DisplayBlockError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayBlock {
    text: String,
    items: Vec<Item>,
}

/// Why a text is no [`DisplayBlock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayBlockError {
    /// The text is longer than [`MAX_DISPLAY_BYTES`]. Whoever shows it cuts
    /// it first and says how long it is.
    TooLong {
        /// The length of the text.
        bytes: usize,
    },
    /// The text holds a control character. No display text of kalyx does.
    Control {
        /// Where the first one starts in the text.
        byte: usize,
    },
}

impl fmt::Display for DisplayBlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisplayBlockError::TooLong { bytes } => write!(
                f,
                "a display text of {bytes} bytes is longer than {MAX_DISPLAY_BYTES} bytes"
            ),
            DisplayBlockError::Control { byte } => {
                write!(
                    f,
                    "the display text holds a control character at byte {byte}"
                )
            }
        }
    }
}

impl core::error::Error for DisplayBlockError {}

impl DisplayBlock {
    /// The block with the characters of `text`.
    pub fn new(text: &str) -> Result<DisplayBlock, DisplayBlockError> {
        if text.len() > MAX_DISPLAY_BYTES {
            return Err(DisplayBlockError::TooLong { bytes: text.len() });
        }
        if let Some(byte) = text.find(char::is_control) {
            return Err(DisplayBlockError::Control { byte });
        }
        Ok(DisplayBlock {
            text: text.to_owned(),
            items: text.chars().map(Item::Char).collect(),
        })
    }

    /// The whole text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The characters as [`parse`](crate::parse) reads them.
    pub fn items(&self) -> Items<'_> {
        Items {
            block: NodeId::ROOT,
            items: &self.items,
        }
    }

    /// The characters of `fragment` as they are in the text, or `None` when
    /// it names another block or items that the block does not have.
    pub fn text_of(&self, fragment: Fragment) -> Option<&str> {
        if fragment.block() != NodeId::ROOT {
            return None;
        }
        let from = self.byte_of(fragment.start())?;
        self.text.get(from..self.byte_of(fragment.end())?)
    }

    /// Where the item `index` starts in the text, or where the text ends for
    /// the place after the last item.
    fn byte_of(&self, index: usize) -> Option<usize> {
        // Mostly each character is one byte.
        if self.text.len() == self.items.len() {
            return (index <= self.text.len()).then_some(index);
        }
        let starts = self.text.char_indices().map(|(byte, _)| byte);
        starts.chain([self.text.len()]).nth(index)
    }
}

#[cfg(test)]
mod tests;
