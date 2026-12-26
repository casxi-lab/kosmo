//! The entries of the history list: which entries it shows and the text of
//! each.

use std::fmt::Write as _;

use kosmo_sdk::kosmo_jobs::{StopReason, TerminalState};
use kosmo_sdk::kosmo_math_controls::{
    MAX_INPUT_COMMANDS, MAX_INPUT_ITEMS, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_VIEW_BYTES,
};
use kosmo_sdk::kosmo_math_kalyx::input_start;
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_sdk::kosmo_math_model::{Place, Writing, linear_text};
use kosmo_sdk::kosmo_render::{MAX_COMMANDS, MAX_ITEMS};
use kosmo_sdk::kosmo_scratchpad::{Entry, GroupId};

/// The most entries that the history list shows: the newest of the
/// Scratchpad's history, which holds up to 32.
///
/// With [`MAX_ENTRY_BYTES`] it bounds what the list draws, so that the
/// list, the result view at its bound and the input line at its own fit the
/// items of one display list together.
pub const MAX_SHOWN_ENTRIES: usize = 8;

/// The most bytes of the text of an entry before it is escaped. The texts
/// of the condition and the assumptions of its result take at most half of
/// them, and its first line takes the rest. A longer text keeps its longest
/// beginning that ends on a UTF-8 character boundary within its part,
/// followed by ` ... (L bytes)` with its length `L`, as the result view
/// bounds the texts of its result.
///
/// The bound is 896 bytes so that the largest frame fits one display
/// list: [`MAX_SHOWN_ENTRIES`] entries at this bound, made of characters
/// that the escape writes with the most glyphs for a byte, an input line at
/// the bound of a formula that is edited, and the result view at that of a
/// result in two dimensions draw no more than a display list holds. The build
/// of this crate checks it.
pub const MAX_ENTRY_BYTES: usize = 896;

/// The most glyphs of `bytes` bytes of an escaped text: a character of two
/// bytes that is escaped, such as U+07FF, is seven.
const fn escaped(bytes: usize) -> usize {
    bytes * 7 / 2
}

/// The most items and the most commands of a display list that each part of the
/// window draws, whatever it shows. The page of the calculator has them in a
/// table, which a test compares with these.
pub const LARGEST_PARTS: [[usize; 2]; 4] = [
    // The input line, in two dimensions or as text.
    [MAX_INPUT_ITEMS, MAX_INPUT_COMMANDS],
    // The result, in two dimensions or as text.
    [
        if MAX_MATH_ITEMS > escaped(MAX_VIEW_BYTES) {
            MAX_MATH_ITEMS
        } else {
            escaped(MAX_VIEW_BYTES)
        },
        MAX_MATH_COMMANDS,
    ],
    // The history. The lines that are cut in an entry have at most 100 glyphs
    // more to say so. An entry has at most three lines and a group around them.
    [
        MAX_SHOWN_ENTRIES * (escaped(MAX_ENTRY_BYTES) + 100),
        MAX_SHOWN_ENTRIES * 5,
    ],
    // The reason of a refused edit, the progress bar, what marks the selected
    // place of the result, and all other groups.
    [REST, REST],
];

/// More than all other parts of the window draw together, of each.
const REST: usize = 128;

/// The most items and the most commands of the frame of the window, which are
/// the sums of [`LARGEST_PARTS`]. The build of this crate checks that a display
/// list holds as many.
pub const LARGEST_FRAME: [usize; 2] = {
    let [input, result, history, rest] = LARGEST_PARTS;
    [
        input[0] + result[0] + history[0] + rest[0],
        input[1] + result[1] + history[1] + rest[1],
    ]
};

const _: () = assert!(LARGEST_FRAME[0] <= MAX_ITEMS && LARGEST_FRAME[1] <= MAX_COMMANDS);

/// The entries that the history list shows, newest first, each with the
/// identity of its group and its text.
pub(crate) fn shown_entries(history: &[Entry]) -> Vec<(GroupId, String)> {
    history
        .iter()
        .rev()
        .take(MAX_SHOWN_ENTRIES)
        .map(|entry| (entry.id(), text(entry)))
        .collect()
}

/// The text of `entry` in the history list: the line
/// `job <n>: <operation> <input> => <outcome>`, then the lines of the
/// condition and the assumptions of its result, cut to
/// [`MAX_ENTRY_BYTES`] together, each escaped and separated by line feeds.
fn text(entry: &Entry) -> String {
    let operation = entry.operation();
    let start = input_start(operation);
    let input = linear_text(&entry.input().content(), start, Writing::Shown);
    let operation = if operation.reads_variable() {
        format!("{} {}", operation.name(), entry.variable())
    } else {
        operation.name().to_string()
    };
    let first = format!(
        "{}: {operation} {} => {}",
        entry.id(),
        input.text(),
        outcome(entry)
    );
    let details = shown_item(entry).map_or_else(Vec::new, |item| {
        item.details_within(Freshness::Current, MAX_ENTRY_BYTES / 2)
    });
    let left = MAX_ENTRY_BYTES.saturating_sub(details.iter().map(String::len).sum());
    let mut text = escape(&cut(&first, left));
    for line in &details {
        text.push('\n');
        text.push_str(&escape(line));
    }
    text
}

/// The outcome of `entry`, as the result of its own versions, written as
/// the history of the line-mode terminal of `kosmo` writes it: the first
/// line of its result; for a job that ended without one,
/// `internal error (source S, settings T): ` with its versions and the
/// reason, by its terminal state; or `pending` before its job has ended.
fn outcome(entry: &Entry) -> String {
    let Some(outcome) = entry.outcome() else {
        return "pending".to_string();
    };
    if let Some(item) = shown_item(entry) {
        return item.render(Freshness::Current);
    }
    let reason = if outcome.internal_error() {
        "the job failed with an internal error"
    } else {
        match outcome.state() {
            TerminalState::Cancelled => "the job was cancelled",
            TerminalState::Failed => "the result does not fit the limits of the job",
            TerminalState::ResourceExhausted => "the job was stopped by force",
            _ => "the job ended without a result",
        }
    };
    let versions = entry.versions();
    format!(
        "internal error (source {}, settings {}): {reason}",
        versions.source.get(),
        versions.settings.get()
    )
}

/// The result of the outcome of `entry` as a display item: the item read
/// from its output line, or the error `DeadlineExceeded` on the whole line
/// for a job whose deadline passed before its request ran; `None` while
/// the job has not ended and for a job that ended without a result.
pub(crate) fn shown_item(entry: &Entry) -> Option<DisplayItem> {
    let outcome = entry.outcome()?;
    if let Some(item) = outcome.item() {
        return Some(item.clone());
    }
    (outcome.stop() == Some(StopReason::Deadline)).then(|| DisplayItem {
        versions: entry.versions(),
        content: Content::Error {
            kind: ErrorKind::DeadlineExceeded,
            place: Place::Line,
            characters: None,
        },
    })
}

/// `text` within `bound` bytes: as it is when it fits, or else its longest
/// beginning that ends on a character boundary within `bound` bytes and
/// ` ... (L bytes)` with its length `L`.
fn cut(text: &str, bound: usize) -> String {
    if text.len() <= bound {
        return text.to_string();
    }
    let end = text.floor_char_boundary(bound);
    let shown = text.get(..end).unwrap_or_default();
    format!("{shown} ... ({} bytes)", text.len())
}

/// `text` with every character outside 0x20 to 0x7E written as `\u{h}`,
/// its code point in lowercase hexadecimal digits, as the result view
/// writes its text.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if (' '..='~').contains(&c) {
            escaped.push(c);
        } else {
            // Writing into a `String` does not fail.
            let _ = write!(escaped, "\\u{{{:x}}}", u32::from(c));
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_keeps_its_beginning_on_a_character_boundary() {
        assert_eq!(cut("1234", 4), "1234");
        assert_eq!(cut("12345", 4), "1234 ... (5 bytes)");
        // U+00E9 takes two bytes, so the cut falls before it.
        assert_eq!(cut("123\u{e9}", 4), "123 ... (5 bytes)");
    }

    #[test]
    fn characters_outside_printable_ascii_are_escaped() {
        assert_eq!(
            escape("job 1: eval 1+2 => value"),
            "job 1: eval 1+2 => value"
        );
        assert_eq!(
            escape("a\u{1f}b\u{7f}c\u{e9}\u{7ff}\u{1f600}"),
            "a\\u{1f}b\\u{7f}c\\u{e9}\\u{7ff}\\u{1f600}"
        );
        // The space and `~` are the ends of the printable range, and stay.
        assert_eq!(escape(" "), " ");
        assert_eq!(escape("~"), "~");
    }
}
