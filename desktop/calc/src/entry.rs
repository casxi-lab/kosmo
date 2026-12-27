//! The entries of the history list: which entries it shows and the text of
//! each.

use std::fmt::Write as _;

use kosmo_sdk::kosmo_jobs::{StopReason, TerminalState};
use kosmo_sdk::kosmo_math_controls::{
    MAX_INPUT_COMMANDS, MAX_INPUT_ITEMS, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_VIEW_BYTES,
    item_in, say_rounded,
};
use kosmo_sdk::kosmo_math_kalyx::input_start;
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_sdk::kosmo_math_model::number_format::NumberFormat;
use kosmo_sdk::kosmo_math_model::{Place, Writing, linear_text};
use kosmo_sdk::kosmo_render::{MAX_COMMANDS, MAX_ITEMS};
use kosmo_sdk::kosmo_scratchpad::{Entry, MAX_HISTORY_ENTRIES};

/// The most items of a display list that an entry of the history draws, its
/// formulas, the ground of the selected one and all groups together.
///
/// With [`MAX_ENTRY_COMMANDS`] it bounds what the history draws: all entries at
/// these bounds, the input line at that of a formula that is edited, and the
/// result view at that of a result draw no more than one display list holds. The
/// build of this crate checks it.
pub const MAX_ENTRY_ITEMS: usize = 808;

/// The most commands of a display list that an entry of the history draws.
pub const MAX_ENTRY_COMMANDS: usize = 100;

/// The most bytes of the text of an entry, which names it and stands in the
/// record, before it is escaped. The texts
/// of the condition and the assumptions of its result take at most half of
/// them, and its first line takes the rest. In that line what was asked and its
/// outcome each have half of it, and more when the other needs less, so neither
/// hides the other. A longer text keeps its longest beginning that ends on a UTF-8
/// character boundary within its part, followed by ` ... (L bytes)` with its length
/// `L`, as the result view bounds the texts of its result. The word before a rounded
/// number counts too, and is never cut.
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
    // The history.
    [
        MAX_HISTORY_ENTRIES * MAX_ENTRY_ITEMS,
        MAX_HISTORY_ENTRIES * MAX_ENTRY_COMMANDS,
    ],
    // The line of text below the input, the progress bar, what marks the selected
    // place of the result, the line of the settings, and all other groups.
    [REST_ITEMS, REST_COMMANDS],
];

/// More items than all other parts of the window draw together. Most of them are
/// the glyphs of the line of text below the input and of that of the settings.
const REST_ITEMS: usize = 384;

/// More commands than they draw together.
const REST_COMMANDS: usize = 128;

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

/// The text of `entry`, which names it and stands in the record: the line
/// `job <n>: <operation> <input> => <outcome>`, then the lines of the
/// condition and the assumptions of its result, cut to
/// [`MAX_ENTRY_BYTES`] together, each escaped and separated by line feeds. A result
/// that is a number is written in `format`, after `word` when it is rounded, which is
/// not escaped.
pub(crate) fn text(entry: &Entry, format: NumberFormat, word: &str) -> String {
    let operation = entry.operation();
    let start = input_start(operation);
    let input = linear_text(&entry.input().content(), start, Writing::Shown);
    let operation = if operation.reads_variable() {
        format!("{} {}", operation.name(), entry.variable())
    } else {
        operation.name().to_string()
    };
    let asked = format!("{}: {operation} {}", entry.id(), input.text());
    let details = shown_item(entry).map_or_else(Vec::new, |item| {
        item.details_within(Freshness::Current, MAX_ENTRY_BYTES / 2)
    });
    let (outcome, is_rounded) = outcome(entry, format);
    let of_details: usize = details.iter().map(String::len).sum();
    // The word stands before the number with a space.
    let of_word = if is_rounded { word.len() + 1 } else { 0 };
    let left = MAX_ENTRY_BYTES.saturating_sub(of_details + of_word);
    let [asked, mut outcome] = line_within(&asked, &outcome, left).map(|part| escape(&part));
    if is_rounded {
        outcome = say_rounded(&outcome, word);
    }
    let mut text = format!("{asked}{ARROW}{outcome}");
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
/// reason, by its terminal state; or `pending` before its job has ended. A result that
/// is a number is written in `format`, which the terminal does not do, and the second
/// value says whether it is rounded, for whoever shows it to say so.
pub(crate) fn outcome(entry: &Entry, format: NumberFormat) -> (String, bool) {
    let Some(outcome) = entry.outcome() else {
        return ("pending".to_string(), false);
    };
    if let Some(item) = shown_item(entry) {
        let (item, is_rounded) = item_in(&item, format).unwrap_or((item, false));
        return (item.render(Freshness::Current), is_rounded);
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
    let text = format!(
        "internal error (source {}, settings {}): {reason}",
        versions.source.get(),
        versions.settings.get()
    );
    (text, false)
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

/// What stands between what was asked and its outcome.
const ARROW: &str = " => ";

/// The two parts of the line `asked => outcome` within `bound` bytes: each of them is
/// [`cut`] to half of what `=>` leaves, or to what the other does not need when
/// that is more.
fn line_within(asked: &str, outcome: &str, bound: usize) -> [String; 2] {
    let bound = bound.saturating_sub(ARROW.len());
    let of_asked = (bound / 2).max(bound.saturating_sub(outcome.len()));
    let of_outcome = bound - asked.len().min(of_asked);
    [cut(asked, of_asked), cut(outcome, of_outcome)]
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
pub(crate) fn escape(text: &str) -> String {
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
    fn what_was_asked_and_its_outcome_each_have_a_share_of_the_line() {
        let shown = |asked: usize, outcome: usize| {
            let line = line_within(&"a".repeat(asked), &"b".repeat(outcome), 24).join(ARROW);
            let count = |c: char| line.chars().take_while(|found| *found == c).count();
            let (_, after) = line.split_once(" => ").unwrap();
            let after = after.chars().take_while(|found| *found == 'b').count();
            (count('a'), after, line.contains("bytes"))
        };
        // Twenty bytes are left for both.
        assert_eq!(shown(10, 10), (10, 10, false));
        assert_eq!(shown(17, 3), (17, 3, false));
        assert_eq!(shown(3, 17), (3, 17, false));
        // The one that is too long gets what the other does not need.
        assert_eq!(shown(30, 3), (17, 3, true));
        assert_eq!(shown(3, 30), (3, 17, true));
        // Neither gets less than half.
        assert_eq!(shown(30, 30), (10, 10, true));
        assert_eq!(shown(11, 10), (10, 10, true));
        assert_eq!(
            line_within("abc", "d", 0),
            [" ... (3 bytes)", " ... (1 bytes)"]
        );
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
