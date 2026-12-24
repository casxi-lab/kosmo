//! Helpers shared by the integration tests, in [`formulas`] every small formula
//! as a line, and in [`reference`] a second reader of lines.

#![allow(dead_code, reason = "each test file uses some of the helpers")]

pub mod formulas;
pub mod reference;
pub mod small_formulas;

use kosmo_math_model::{Completeness, EditBuffer, HoleKind, Item, Rejected};

/// A line with `text` typed into it and the cursor at its end.
pub fn line(text: &str) -> Result<EditBuffer, Rejected> {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(text)?;
    Ok(buffer)
}

/// The characters of `items`, none of which is a template.
#[allow(
    clippy::panic,
    reason = "a template where a test expects a character fails the test"
)]
pub fn text(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| match item {
            Item::Char(c) => *c,
            other => panic!("{other:?} is no character"),
        })
        .collect()
}

/// Puts the cursor of `buffer` at `index`, without a selection.
pub fn put_cursor(buffer: &mut EditBuffer, index: usize) {
    buffer.move_to_start();
    for _ in 0..index {
        buffer.move_right();
    }
}

/// The holes of an incomplete line as (kind, index) pairs, or `None` for a
/// complete or invalid line.
pub fn holes(completeness: &Completeness) -> Option<Vec<(HoleKind, usize)>> {
    match completeness {
        Completeness::Incomplete(holes) => Some(
            holes
                .iter()
                .map(|hole| (hole.kind, hole.position.index))
                .collect(),
        ),
        Completeness::Complete | Completeness::Invalid(_) => None,
    }
}
