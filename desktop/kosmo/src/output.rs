//! The lines that the terminal writes.

use std::fmt::Write as _;
use std::io::{self, Write};

use kosmo_sdk::kosmo_jobs::{Operation, StopReason, TerminalState};
use kosmo_sdk::kosmo_math_controls::note_of;
use kosmo_sdk::kosmo_math_kalyx::{NotConverted, input_start};
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_sdk::kosmo_math_model::presentation::{
    CharacterGrid, Charset, Opened, PresentationTree, ResultPart, ResultRole, Shortened,
    shorten_value,
};
use kosmo_sdk::kosmo_math_model::version::Versions;
use kosmo_sdk::kosmo_math_model::{
    HoleKind, InvalidKind, Place, Snapshot, Start, Writing, linear_text,
};
use kosmo_sdk::kosmo_scratchpad::{Entry, GroupId, NotPrepared};
use kosmo_sdk::kosmo_ui::{Catalog, Locale};

use crate::enter::NotEntered;

/// The most columns of a grid, as many as the line of a terminal has at least
/// by custom. The width that the host's terminal has is not read.
const MAX_COLUMNS: usize = 80;

/// The most rows of a grid.
const MAX_ROWS: usize = 40;

/// What the terminal writes for a line that it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Written {
    /// A formula in two dimensions.
    Grid(CharacterGrid),
    /// A line of text.
    Line(String),
}

impl Written {
    /// Writes a grid or a line to `output`.
    pub(crate) fn write(&self, output: &mut dyn Write) -> io::Result<()> {
        match self {
            Written::Grid(grid) => write_grid(output, grid),
            Written::Line(line) => write_line(output, line),
        }
    }
}

/// Writes the rows of `grid` to `output`, each without the spaces at its end
/// and with a line feed. A grid holds only the characters of its character
/// set, whatever its formula is made of, so nothing in it can act on the
/// host's terminal.
fn write_grid(output: &mut dyn Write, grid: &CharacterGrid) -> io::Result<()> {
    for row in grid.rows() {
        output.write_all(row.trim_end_matches(' ').as_bytes())?;
        output.write_all(b"\n")?;
    }
    Ok(())
}

/// Writes `line` and a line feed to `output`, with every character outside
/// 0x20 to 0x7E written as `\u{h}`, `h` its code point in lower-case
/// hexadecimal, so the bytes written are only 0x20 to 0x7E and the line
/// feed. Every line that the terminal writes, except the rows of a grid, goes
/// through it.
pub(crate) fn write_line(output: &mut dyn Write, line: &str) -> io::Result<()> {
    output.write_all(escape(line).as_bytes())?;
    output.write_all(b"\n")
}

/// `line` with every character outside 0x20 to 0x7E written as `\u{h}`.
fn escape(line: &str) -> String {
    let mut escaped = String::with_capacity(line.len());
    for c in line.chars() {
        if (' '..='~').contains(&c) {
            escaped.push(c);
        } else {
            // Writing into a `String` does not fail.
            let _ = write!(escaped, "\\u{{{:x}}}", u32::from(c));
        }
    }
    escaped
}

/// The line for an expression that was not entered whole.
pub(crate) fn not_entered(not: NotEntered) -> String {
    format!("input error: {} at position {}", not.name(), not.position)
}

/// `line` about operand `operand` beside the expression, counted from 1.
pub(crate) fn of_operand(line: String, operand: usize) -> String {
    format!("{line} of operand {operand}")
}

/// The line for a line that was not prepared: every hole of an incomplete
/// line in reading order, or the first invalid part of an invalid line, and
/// the operand when it is not the expression.
pub(crate) fn not_prepared(not: &NotPrepared) -> String {
    match not {
        NotPrepared::NotConverted(reason) => not_converted(reason),
        NotPrepared::Operand(line) => of_operand(not_converted(&line.reason), line.operand),
        NotPrepared::VariableTooLong { .. } => "input error: VariableTooLong".to_string(),
        other => format!("internal error: {other}"),
    }
}

fn not_converted(reason: &NotConverted) -> String {
    match reason {
        NotConverted::Incomplete(holes) => {
            let holes: Vec<String> = holes
                .iter()
                .map(|hole| {
                    format!(
                        "{} at position {}",
                        hole_name(hole.kind),
                        hole.position.index
                    )
                })
                .collect();
            format!("input error: {}", holes.join(", "))
        }
        NotConverted::Invalid(invalid) => {
            let items = invalid.fragment.range();
            format!(
                "input error: {} at items {}..{}",
                invalid_name(invalid.kind),
                items.start,
                items.end
            )
        }
        other => format!("internal error: {other}"),
    }
}

fn hole_name(kind: HoleKind) -> &'static str {
    match kind {
        HoleKind::EmptyLine => "EmptyLine",
        HoleKind::MissingOperand => "MissingOperand",
        HoleKind::MissingOperator => "MissingOperator",
        HoleKind::MissingRelation => "MissingRelation",
        HoleKind::MissingArgument => "MissingArgument",
        HoleKind::MissingRightBracket => "MissingRightBracket",
        _ => "Hole",
    }
}

fn invalid_name(kind: InvalidKind) -> &'static str {
    match kind {
        InvalidKind::MalformedNumber => "MalformedNumber",
        InvalidKind::SurplusRightBracket => "SurplusRightBracket",
        InvalidKind::SurplusComma => "SurplusComma",
        InvalidKind::MisplacedCondition => "MisplacedCondition",
        InvalidKind::MisplacedEquals => "MisplacedEquals",
        InvalidKind::NotAName => "NotAName",
        InvalidKind::RepeatedName => "RepeatedName",
        InvalidKind::UnreadableCharacter => "UnreadableCharacter",
        InvalidKind::UnexpectedToken => "UnexpectedToken",
        _ => "Invalid",
    }
}

/// The line for the group `id` when the job layer gives no terminal state
/// for a job of it, at submission and in the history alike.
pub(crate) fn undelivered(id: GroupId) -> String {
    format!("internal error: the job layer gave no terminal state for {id}")
}

/// The lines for the outcome of `entry`, shown with `freshness`.
///
/// A job with an output line writes the lines of its display item: one, and
/// one more each for a condition and for assumptions of its value. A job
/// whose deadline passed before its request ran has no line and writes
/// the error `DeadlineExceeded` on the whole line. Any other job without a
/// line writes an internal error with its versions and the reason, and a
/// job without a terminal state the line of [`undelivered`].
pub(crate) fn outcome(entry: &Entry, freshness: Freshness) -> Vec<String> {
    let versions = entry.versions();
    let Some(outcome) = entry.outcome() else {
        return vec![undelivered(entry.id())];
    };
    if let Some(item) = outcome.item() {
        return item.lines(freshness);
    }
    if outcome.stop() == Some(StopReason::Deadline) {
        let item = DisplayItem {
            versions,
            content: Content::Error {
                kind: ErrorKind::DeadlineExceeded,
                place: Place::Line,
                characters: None,
            },
        };
        return item.lines(freshness);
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
    vec![internal(versions, reason)]
}

/// What is written for `entry` once its job has ended: the lines of
/// [`outcome`], and before the line of a value, a condition or assumptions
/// their formula in the characters of `charset`, if [`drawn`] draws it.
pub(crate) fn result(entry: &Entry, freshness: Freshness, charset: Charset) -> Vec<Written> {
    let item = entry.outcome().and_then(|outcome| outcome.item());
    let mut grids = item
        .map_or_else(Vec::new, |item| grids(item, charset))
        .into_iter();
    let mut written = Vec::new();
    for line in outcome(entry, freshness) {
        written.extend(grids.next().flatten().map(Written::Grid));
        written.push(Written::Line(line));
    }
    written
}

/// For each line of `item` the grid that stands before it, if there is one.
fn grids(item: &DisplayItem, charset: Charset) -> Vec<Option<CharacterGrid>> {
    // A text with a control character in it has no parts. kalyx writes none,
    // and the line shows it escaped.
    let parts = item.parts().unwrap_or_default();
    // The terminal has no command that opens what is left out: the line below
    // a grid says all of it.
    let value = shorten_value(&parts, &Opened::new());
    let value = value.as_ref().map(noted);
    // Beside a condition with too many nodes nothing can be left out of the
    // value, which is then drawn whole if it fits.
    let tree_of = |part: &ResultPart| match (part.role(), &value) {
        (ResultRole::Value(_), Some(value)) => value.clone(),
        _ => part.tree().clone(),
    };
    parts
        .iter()
        .map(|part| drawn(&tree_of(part), part.block().text(), charset))
        .collect()
}

/// `value` with how much is left out beside each mark, in English like every
/// line of the terminal.
fn noted(value: &Shortened) -> PresentationTree {
    if value.omissions().is_empty() {
        return value.tree().clone();
    }
    // The built-in catalogs are whole, which their tests check.
    Catalog::builtin(Locale::En).map_or_else(
        |_| value.tree().clone(),
        |catalog| value.with_notes(|omission| note_of(omission, &catalog)),
    )
}

/// The grid of `tree`, which shows `text`, in lines of at most [`MAX_COLUMNS`]
/// columns, if it has at most [`MAX_ROWS`] rows. One row says what `text` does,
/// so it is drawn only when `text` alone does not fit into a line.
fn drawn(tree: &PresentationTree, text: &str, charset: Charset) -> Option<CharacterGrid> {
    let grid = CharacterGrid::draw_lines(tree, charset, MAX_COLUMNS, MAX_ROWS)?;
    let is_wide = text.chars().nth(MAX_COLUMNS).is_some();
    (grid.rows().len() > 1 || is_wide).then_some(grid)
}

fn internal(versions: Versions, reason: &str) -> String {
    format!(
        "internal error (source {}, settings {}): {reason}",
        versions.source.get(),
        versions.settings.get()
    )
}

/// The lines for `entry` in the history, each after its job: the line as it
/// was typed with its outcome, which is current for its own versions, and
/// the other lines of the outcome.
pub(crate) fn history_entry(entry: &Entry) -> Vec<String> {
    let id = entry.id();
    let mut before = format!("{} => ", typed(entry));
    outcome(entry, Freshness::Current)
        .iter()
        .map(|line| format!("{id}: {}{line}", std::mem::take(&mut before)))
        .collect()
}

/// The line as it was typed: the expression alone for an evaluation, and
/// otherwise the command with its variable, if the operation reads one, the
/// expression and the operands.
fn typed(entry: &Entry) -> String {
    let mut typed = String::new();
    if entry.operation() != Operation::Eval {
        typed.push_str(&format!(":{} ", entry.operation().name()));
    }
    if entry.operation().reads_variable() {
        typed.push_str(&format!("{} ", entry.variable()));
    }
    typed.push_str(&characters(entry.input(), input_start(entry.operation())));
    for (_, operand) in entry.lines().operands() {
        typed.push(';');
        typed.push_str(&characters(operand, Start::Input));
    }
    typed
}

/// The characters of a line that is read from `start`, with its templates as
/// the characters that they stand for.
fn characters(line: &Snapshot, start: Start) -> String {
    linear_text(&line.content(), start, Writing::Copied).into_text()
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
    use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer, Limits};
    use kosmo_sdk::kosmo_math_model::display::{LimitAmount, LimitExceeded, LimitId};
    use kosmo_sdk::kosmo_scratchpad::Scratchpad;
    use kosmo_sdk::kosmo_types::MonoTime;

    use super::*;

    fn written(line: &str) -> Vec<u8> {
        let mut output = Vec::new();
        write_line(&mut output, line).unwrap();
        output
    }

    #[test]
    fn printable_ascii_is_written_as_it_is() {
        let all: String = (' '..='~').collect();
        assert_eq!(written(&all), format!("{all}\n").into_bytes());
    }

    #[test]
    fn every_other_character_is_escaped() {
        assert_eq!(
            written("\t\r\u{1b}[31m\u{7f}\u{85}\u{9b}\u{2028}\u{2029}"),
            b"\\u{9}\\u{d}\\u{1b}[31m\\u{7f}\\u{85}\\u{9b}\\u{2028}\\u{2029}\n"
        );
        assert_eq!(
            written("\u{61c}\u{200e}\u{200f}\u{202a}\u{202e}\u{2066}\u{2069}"),
            b"\\u{61c}\\u{200e}\\u{200f}\\u{202a}\\u{202e}\\u{2066}\\u{2069}\n"
        );
        assert_eq!(written("x\u{b2} \u{3b1}"), b"x\\u{b2} \\u{3b1}\n");
        assert_eq!(written("\n"), b"\\u{a}\n");
    }

    #[test]
    fn a_text_with_a_control_character_is_not_drawn() {
        let drawn = |text: &str| {
            let item = DisplayItem {
                versions: Versions::default(),
                content: Content::Value(text.to_string()),
            };
            grids(&item, Charset::Ascii).iter().flatten().count()
        };
        assert_eq!(drawn("x^2"), 1);
        assert_eq!(drawn("x^2 + \u{9b}"), 0);
    }

    #[test]
    fn a_parameter_name_with_control_characters_is_written_escaped() {
        let item = DisplayItem {
            versions: Versions::default(),
            content: Content::Error {
                kind: ErrorKind::ResourceLimit(LimitExceeded {
                    limit: LimitId::Parameter("n\u{9b}31m\u{202e}x".to_string()),
                    scope: None,
                    allowed: 10,
                    amount: LimitAmount::Used(11),
                }),
                place: Place::Line,
                characters: None,
            },
        };
        let rendered = item.render(Freshness::Current);
        assert_eq!(
            rendered,
            "error (source 0, settings 0): ResourceLimit (parameter n\u{9b}31m\u{202e}x, allowed 10, used 11) on the whole line",
            "the rendering itself keeps the characters"
        );
        let output = written(&rendered);
        assert_eq!(
            output,
            b"error (source 0, settings 0): ResourceLimit (parameter n\\u{9b}31m\\u{202e}x, allowed 10, used 11) on the whole line\n"
        );
        assert!(
            output
                .iter()
                .all(|&byte| (0x20..=0x7E).contains(&byte) || byte == b'\n')
        );
    }

    #[test]
    fn a_line_with_templates_is_written_as_characters() {
        for text in [
            "2*((x+1)/3)^2",
            "sqrt(1/2)+rootn(8, 3)",
            "piecewise(x > 0, abs(x), x^2)",
        ] {
            let line = Snapshot::read_templates(text, Start::Input);
            assert_eq!(characters(&line.unwrap().unwrap(), Start::Input), text);
        }
    }

    #[test]
    fn a_line_in_the_history_is_written_as_its_operation_reads_it() {
        struct StillClock;
        impl JobClock for StillClock {
            fn now(&mut self) -> u64 {
                0
            }
            fn fork(&self) -> Box<dyn JobClock> {
                Box::new(StillClock)
            }
        }

        // At the start of a condition the word `true` is the whole condition.
        // Here it is a name in the numerator of a fraction, so brackets around
        // the fraction keep it from being one.
        let fraction = Snapshot::read_templates("true/(x+1)", Start::Input);
        let fraction = fraction.unwrap().unwrap();
        let mut pad = Scratchpad::new();
        pad.insert_fragment_at(&fraction, fraction.line(), MonoTime::ZERO)
            .unwrap();
        pad.insert_text(" > 0").unwrap();
        let mut layer = JobLayer::new(ControllableBackend::new(), Box::new(StillClock));
        let session = layer.open_session().unwrap();
        let prepared = pad
            .prepare(session, Operation::Ineq, "x", Limits::new(), None)
            .unwrap();
        let submitted = prepared.group.submit(&mut layer).unwrap();
        let id = pad.accept(prepared.pending, Ok(submitted.group)).unwrap();
        let entry = pad.entry(id).unwrap();
        assert_eq!(typed(entry), ":ineq x (true/(x+1)) > 0");
    }

    #[test]
    fn holes_and_invalid_parts_are_written_by_their_kind() {
        assert_eq!(hole_name(HoleKind::EmptyLine), "EmptyLine");
        assert_eq!(hole_name(HoleKind::MissingOperator), "MissingOperator");
        assert_eq!(hole_name(HoleKind::MissingRelation), "MissingRelation");
        assert_eq!(hole_name(HoleKind::MissingArgument), "MissingArgument");
        assert_eq!(
            invalid_name(InvalidKind::MalformedNumber),
            "MalformedNumber"
        );
        for (kind, name) in [
            (InvalidKind::SurplusComma, "SurplusComma"),
            (InvalidKind::MisplacedCondition, "MisplacedCondition"),
            (InvalidKind::MisplacedEquals, "MisplacedEquals"),
            (InvalidKind::NotAName, "NotAName"),
            (InvalidKind::RepeatedName, "RepeatedName"),
            (InvalidKind::UnreadableCharacter, "UnreadableCharacter"),
            (InvalidKind::UnexpectedToken, "UnexpectedToken"),
        ] {
            assert_eq!(invalid_name(kind), name);
        }
        assert_eq!(
            not_prepared(&NotPrepared::VariableTooLong { bytes: 4097 }),
            "input error: VariableTooLong"
        );
    }
}
