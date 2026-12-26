//! Reusing the input or the result of a history entry in the current line.

use core::fmt;

use kosmo_jobs::TerminalState;
use kosmo_math_kalyx::{NotReusable, read_back_in_templates};
use kosmo_math_model::display::{Content, ValueKind};
use kosmo_math_model::{Rejected, Snapshot};

use crate::group::GroupId;
use crate::history::Entry;

/// Which line of an entry a reused range is in: what was submitted or what
/// came back. The lines of the operands beside the input, which
/// [`Entry::lines`] gives, are not reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The submitted line, the entry's input snapshot. The operands beside it
    /// do not come along.
    Input,
    /// The display text of the entry's exact value, read back into a line of
    /// its own with a template for each division, power, root, absolute value
    /// and piecewise value, each of them one item. A condition or assumptions
    /// of the value do not come along: they are no part of the text.
    Result,
}

/// Why nothing was reused. The current line, its cursor, its selection and
/// its source version did not change.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotReused {
    /// No submission that was accepted here and is remembered has the
    /// identity. It is `None` for the latest entry of an empty history.
    NotFound(Option<GroupId>),
    /// The entry was evicted from the history, or the identity is an older
    /// one that never had an entry, such as that of a back-computation.
    Evicted(GroupId),
    /// The entry was deleted from the history, and can still come back.
    Deleted(GroupId),
    /// The entry's exact job has not ended, so it has no result yet.
    NoResultYet,
    /// The entry's exact job ended in this terminal state without an output
    /// line, as a cancelled job does.
    NoLine(TerminalState),
    /// The result is an error.
    Error,
    /// The result is a state.
    State,
    /// The result's output line could not be read, or holds a kind of
    /// content that this version cannot reuse.
    Unreadable,
    /// The value is of a kind whose display text does not go into a line,
    /// such as the roots of a polynomial. The kind decides, also when the
    /// text happens to be an expression.
    NotInput(ValueKind),
    /// The display text of the value does not read back into a complete
    /// line, for example because it is longer than one insertion may be.
    NotReadBack(NotReusable),
    /// The current line rejected the insertion, or the range runs backwards
    /// or does not lie in the reused line, as
    /// [`Rejected::NotInSnapshot`].
    Rejected(Rejected),
}

impl fmt::Display for NotReused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotReused::NotFound(Some(id)) => write!(f, "{id} has no entry in the history"),
            NotReused::NotFound(None) => f.write_str("the history is empty"),
            NotReused::Evicted(id) => write!(f, "{id} was evicted from the history"),
            NotReused::Deleted(id) => write!(f, "{id} was deleted from the history"),
            NotReused::NoResultYet => f.write_str("the entry has no result yet"),
            NotReused::NoLine(_) => f.write_str("the job ended without an output line"),
            NotReused::Error => f.write_str("the result is an error, not a value"),
            NotReused::State => f.write_str("the result is a state, not a value"),
            NotReused::Unreadable => f.write_str("the output line of the result is unreadable"),
            NotReused::NotInput(kind) => {
                write!(f, "a value of the kind {} is not an input", kind.name())
            }
            NotReused::NotReadBack(reason) => write!(f, "{reason}"),
            NotReused::Rejected(rejected) => write!(f, "the line rejected the copy: {rejected}"),
        }
    }
}

impl core::error::Error for NotReused {}

/// The exact value of `entry` read back into a line of its own, with templates.
pub(crate) fn read_result(entry: &Entry) -> Result<Snapshot, NotReused> {
    // Each kind whose text goes into a line is read as an expression.
    read_back_in_templates(ValueKind::Term, value(entry)?).map_err(NotReused::NotReadBack)
}

/// The display text of the exact value of `entry`.
fn value(entry: &Entry) -> Result<&str, NotReused> {
    let outcome = entry.outcome().ok_or(NotReused::NoResultYet)?;
    let item = outcome.item().ok_or(NotReused::NoLine(outcome.state()))?;
    if let Some(text) = item.content.input_text() {
        return Ok(text);
    }
    match &item.content {
        Content::Answer(answer) => Err(NotReused::NotInput(answer.kind)),
        Content::Error { .. } | Content::ErrorAt { .. } => Err(NotReused::Error),
        Content::State(_) => Err(NotReused::State),
        Content::Unreadable(_) => Err(NotReused::Unreadable),
        // A kind of content that a later version of the display model adds.
        _ => Err(NotReused::Unreadable),
    }
}

#[cfg(test)]
mod tests;
