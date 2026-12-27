//! The terminal loop on the host stub with the kalyx runner: each line of
//! the syntax, lines that are entered, incomplete, invalid, outside the
//! character set or too long, results and errors with their versions,
//! formulas in two dimensions up to the largest one that is drawn, and how the
//! terminal ends. The clock always reads 0, so no test sleeps or
//! reads the wall clock.

use std::io::{self, Write};

use kosmo::{Ended, MAX_LINE_BYTES, enter, job_layer, run};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, Operation, OutcomeKind, RequestReport,
    SerializeFailure, StopReason, TerminalState,
};
use kosmo_sdk::kosmo_math_controls::OPERATIONS;
use kosmo_sdk::kosmo_math_kalyx::convert;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_math_model::{Completeness, EditBuffer, Item, Position};
use kosmo_sdk::kosmo_scratchpad::{Entry, Scratchpad};

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A clock that always reads 0.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// A run of the terminal on a new Scratchpad and a new job layer.
struct Ran {
    output: Vec<u8>,
    ended: Ended,
    pad: Scratchpad,
    live_threads: usize,
    live_jobs: usize,
    /// The input that the terminal did not read.
    unread: Vec<u8>,
}

impl Ran {
    fn output(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }
}

/// What the terminal writes for `1/3+1/6` as the first line.
const HALF: &str = " 1\n---\n 2\nvalue (source 7, settings 0): 1/2\n";

/// Runs the terminal on `input` with `time_limit` for every submission,
/// writing to `output`.
fn run_into(input: &[u8], output: &mut dyn Write, time_limit: Option<u64>) -> Checked<Ran> {
    let mut layer = job_layer(Box::new(Still))?;
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut unread = input;
    let ended = run(
        &mut unread,
        output,
        &mut pad,
        &mut layer,
        session,
        time_limit,
        Charset::Ascii,
    );
    Ok(Ran {
        output: Vec::new(),
        ended,
        pad,
        live_threads: layer.backend().live_threads(),
        live_jobs: layer.live_jobs(),
        unread: unread.to_vec(),
    })
}

/// Runs the terminal on `input` without a time limit.
fn run_on(input: &[u8]) -> Checked<Ran> {
    run_limited(input, None)
}

/// Runs the terminal on `input` with `time_limit` for every submission.
fn run_limited(input: &[u8], time_limit: Option<u64>) -> Checked<Ran> {
    let mut output = Vec::new();
    let mut ran = run_into(input, &mut output, time_limit)?;
    ran.output = output;
    Ok(ran)
}

/// Asserts that the terminal ended at the end of its input or at `:quit`
/// with its job layer shut down.
fn assert_done(ran: &Ran) {
    assert_eq!(ran.ended, Ended::Done);
    assert_eq!(ran.ended.exit_code(), 0);
    assert_eq!(ran.live_threads, 0);
    assert_eq!(ran.live_jobs, 0);
}

/// The items of `text`, one character each.
fn chars(text: &str) -> Vec<Item> {
    text.chars().map(Item::Char).collect()
}

/// Asserts that `entry` holds `operation`, `variable` and the expression
/// `expression`.
fn assert_entry(entry: &Entry, operation: Operation, variable: &str, expression: &str) {
    assert_eq!(entry.operation(), operation);
    assert_eq!(entry.variable(), variable);
    assert_eq!(entry.input().items(), chars(expression).as_slice());
}

#[test]
fn the_terminal_ends_at_the_end_of_input_with_its_worker_thread_ended() {
    // The last line has no line feed, and is computed all the same.
    let ran = run_on(b"1/3+1/6").unwrap();
    assert_eq!(ran.output(), HALF);
    assert_done(&ran);
    assert_eq!(ran.pad.history().len(), 1);
}

/// Every test of this file submits through the terminal, so an entry that
/// any of them reached, the terminal reached.
#[cfg(feature = "call-probes")]
#[test]
fn a_line_reaches_the_job_layer_as_a_group() {
    use kosmo_sdk::kosmo_testkit::probes;

    let ran = run_on(b"1/3+1/6\n").unwrap();
    assert_done(&ran);
    assert_eq!(probes::check(&["kosmo-jobs::submit_group"]), Ok(()));
    assert!(!probes::recorded().contains(&"kosmo-jobs::submit"));
}

#[test]
fn an_expression_line_is_submitted_as_eval() {
    let ran = run_on(b"1/3+1/6\n").unwrap();
    assert_eq!(ran.output(), HALF);
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry: {:?}", ran.pad.history());
    };
    assert_entry(entry, Operation::Eval, "", "1/3+1/6");
}

#[test]
fn expand_submits_its_expression_in_its_variable() {
    let ran = run_on(b":expand x (x+1)^2\n").unwrap();
    assert_eq!(
        ran.output(),
        "           2\n1 + 2*x + x\nvalue (source 7, settings 0): 1 + 2*x + x^2\n"
    );
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry: {:?}", ran.pad.history());
    };
    // The command word and the variable are not entered into the line.
    assert_entry(entry, Operation::Expand, "x", "(x+1)^2");
}

#[test]
fn diff_differentiates_in_the_variable_it_names() {
    let ran = run_on(b":diff y 2*y^3\n").unwrap();
    assert_eq!(
        ran.output(),
        "   2\n6*y\nvalue (source 5, settings 0): 6*y^2\n"
    );
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry: {:?}", ran.pad.history());
    };
    assert_entry(entry, Operation::Diff, "y", "2*y^3");
}

#[test]
fn roots_factor_and_fexpr_submit_their_expressions() {
    let ran = run_on(b":roots x x^2-2\n:factor t t^2-1\n:fexpr log(x)\n:history\n").unwrap();
    let results = [
        "roots (source 5, settings 0): root(-2 + x^2, (-2, -1)); multiplicity: 1; \
         root(-2 + x^2, (1, 2)); multiplicity: 1",
        "factorization (source 11, settings 0): (-1 + t)*(1 + t)",
        "function-value (source 18, settings 0): log(x)",
    ];
    let condition = "condition (source 18, settings 0): x != 0";
    assert_eq!(
        ran.output().lines().collect::<Vec<_>>(),
        [
            results[0],
            results[1],
            results[2],
            condition,
            &format!("job 1: :roots x x^2-2 => {}", results[0]),
            &format!("job 2: :factor t t^2-1 => {}", results[1]),
            &format!("job 3: :fexpr log(x) => {}", results[2]),
            &format!("job 3: {condition}"),
        ]
    );
    assert_done(&ran);
    let [roots, factor, fexpr] = ran.pad.history() else {
        panic!("not three entries: {:?}", ran.pad.history());
    };
    assert_entry(roots, Operation::Roots, "x", "x^2-2");
    assert_entry(factor, Operation::Factor, "t", "t^2-1");
    assert_entry(fexpr, Operation::Fexpr, "", "log(x)");
}

#[test]
fn history_lists_each_entry_with_its_line_and_result() {
    let ran = run_on(b"1/3+1/6\n:diff x x^2\n:history\n").unwrap();
    // The history has a line for each entry, without the formulas.
    assert_eq!(
        ran.output(),
        HALF.to_string()
            + "value (source 11, settings 0): 2*x\n\
               job 1: 1/3+1/6 => value (source 7, settings 0): 1/2\n\
               job 2: :diff x x^2 => value (source 11, settings 0): 2*x\n"
    );
    assert_done(&ran);
    assert_eq!(ran.pad.history().len(), 2);
    // 7 characters, a clear, 3 characters and a clear: listing the history
    // changes neither the line nor its source version.
    assert!(ran.pad.line().items().is_empty());
    assert_eq!(ran.pad.line().version().get(), 12);
}

#[test]
fn history_without_entries_writes_nothing() {
    let ran = run_on(b":history\n").unwrap();
    assert_eq!(ran.output(), "");
    assert_done(&ran);
}

#[test]
fn quit_ends_the_terminal_without_reading_further() {
    let ran = run_on(b":quit\n1/3+1/6\n").unwrap();
    assert_eq!(ran.output(), "");
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
    assert_eq!(ran.unread, b"1/3+1/6\n");
}

#[test]
fn an_unknown_command_is_written_as_an_error_and_not_submitted() {
    let ran = run_on(b":dif x x^2\n1/3+1/6\n").unwrap();
    // The second line starts from source version 0: the first one entered
    // nothing into the line.
    assert_eq!(ran.output(), format!("input error: UnknownCommand\n{HALF}"));
    assert_done(&ran);
    assert_eq!(ran.pad.history().len(), 1);
}

#[test]
fn commands_with_fields_that_do_not_fit_are_malformed() {
    let ran = run_on(":diff x\n:history 1\n:diff  x x^2\n:quit now\n:diff α x^2\n:\n".as_bytes())
        .unwrap();
    assert_eq!(
        ran.output(),
        "input error: MalformedCommand\n\
         input error: MalformedCommand\n\
         input error: MalformedCommand\n\
         input error: MalformedCommand\n\
         input error: MalformedCommand\n\
         input error: UnknownCommand\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
    assert_eq!(ran.pad.line().version().get(), 0);
}

#[test]
fn kalyx_judges_the_variable() {
    let ran = run_on(b":diff 2 x^2\n:expand pi x\n").unwrap();
    assert_eq!(
        ran.output(),
        "error (source 3, settings 0): Syntax on the whole line\n\
         error (source 5, settings 0): Unsupported on the whole line\n"
    );
    assert_done(&ran);
    assert_eq!(ran.pad.history().len(), 2);
}

/// A line of 148 characters with all 77 characters of the character set, a
/// space first, two spaces in a row, a unary minus, brackets in brackets,
/// calls with several arguments, comparisons and a binding.
const ENTERED: &str = concat!(
    " -(x^2 - .5)*(y/3) +  0.123456789",
    " + abcdefghijklmnopqrstuvwxyz_ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    " + piecewise(or(x<1, x>2, x != 3), substitute(y, y = 2), 4)",
);

#[test]
fn an_entered_line_has_the_structure_written_out_directly() {
    assert_eq!(ENTERED.len(), 148);
    let mut set: Vec<char> = ENTERED.chars().collect();
    set.sort_unstable();
    set.dedup();
    assert_eq!(set.len(), 77);

    // The function that the terminal enters each expression with.
    let mut pad = Scratchpad::new();
    assert_eq!(pad.line().version().get(), 0);
    enter(&mut pad, ENTERED.as_bytes()).unwrap();
    let line = pad.line();
    let root = EditBuffer::new().root();
    assert_eq!(root.get(), 0);
    assert_eq!(line.items(), chars(ENTERED).as_slice());
    assert_eq!(
        line.cursor(),
        Position {
            block: root,
            index: 148
        }
    );
    assert_eq!(line.selection(), None);
    assert_eq!(line.completeness(), Completeness::Complete);
    // One edit for each character, where one insertion of the text would
    // be one edit.
    assert_eq!(line.version().get(), 148);
    assert_eq!(
        convert(&line.snapshot()).unwrap(),
        ENTERED.replace(" .5", " 0.5")
    );

    // The same line through the terminal: the entry keeps the snapshot of
    // the line before it was cleared.
    let ran = run_on(format!("{ENTERED}\n").as_bytes()).unwrap();
    assert_eq!(
        ran.output(),
        "error (source 148, settings 0): UnknownSymbol on the whole line\n"
    );
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry: {:?}", ran.pad.history());
    };
    assert_entry(entry, Operation::Eval, "", ENTERED);
    assert_eq!(entry.input().completeness(), Completeness::Complete);
    assert_eq!(entry.input().version().get(), 148);
    assert_eq!(entry.versions().source.get(), 148);
}

#[test]
fn an_incomplete_line_writes_its_holes_and_is_not_submitted() {
    let ran = run_on(b"(1/\n").unwrap();
    assert_eq!(
        ran.output(),
        "input error: MissingOperand at position 3, MissingRightBracket at position 3\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
}

#[test]
fn empty_lines_and_lines_of_spaces_give_the_empty_line_hole() {
    let ran = run_on(b"\n   \n1/\n").unwrap();
    assert_eq!(
        ran.output(),
        "input error: EmptyLine at position 0\n\
         input error: EmptyLine at position 3\n\
         input error: MissingOperand at position 2\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
}

#[test]
fn an_invalid_line_writes_its_first_invalid_part() {
    let ran = run_on(b"1.2.3\n1)\n2x\n").unwrap();
    assert_eq!(
        ran.output(),
        "input error: MalformedNumber at items 0..5\n\
         input error: SurplusRightBracket at items 1..2\n\
         input error: MissingOperator at position 1\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
}

#[test]
fn calls_and_conditions_write_their_holes_and_invalid_parts() {
    let ran = run_on(b"rootn(8)\npiecewise(x, 1, 2)\nsin(x, y)\nx > 0\nx = 1\n").unwrap();
    assert_eq!(
        ran.output(),
        "input error: MissingArgument at position 7\n\
         input error: MissingRelation at position 11\n\
         input error: SurplusComma at items 5..6\n\
         input error: MisplacedCondition at items 2..3\n\
         input error: MisplacedEquals at items 2..3\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
}

#[test]
fn a_character_outside_the_character_set_is_an_error() {
    let ran = run_on("x²+1\n".as_bytes()).unwrap();
    // The `x` before it was entered; the character itself is not echoed.
    assert_eq!(
        ran.output(),
        "input error: OutsideCharacterSet at position 1\n"
    );
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
    // The line was cleared after the error.
    assert!(ran.pad.line().items().is_empty());

    let ran = run_on(b"\xff1\n;\n").unwrap();
    assert_eq!(
        ran.output(),
        "input error: OutsideCharacterSet at position 0\n\
         input error: OutsideCharacterSet at position 0\n"
    );
    assert_done(&ran);
}

#[test]
fn nesting_deeper_than_the_limit_is_an_error() {
    let ran = run_on(format!("{}\n", "(".repeat(70)).as_bytes()).unwrap();
    assert_eq!(ran.output(), "input error: TooDeep at position 64\n");
    assert_done(&ran);
    assert!(ran.pad.history().is_empty());
    assert!(ran.pad.line().items().is_empty());
}

#[test]
fn an_over_long_line_is_an_error_and_the_next_line_runs() {
    let input = format!("{}\n1/3+1/6\n", "1".repeat(MAX_LINE_BYTES + 1));
    let ran = run_on(input.as_bytes()).unwrap();
    assert_eq!(ran.output(), format!("input error: LineTooLong\n{HALF}"));
    assert_done(&ran);
    assert_eq!(ran.pad.history().len(), 1);
}

#[test]
fn a_line_of_exactly_the_limit_is_submitted() {
    let input = format!("{}1\n", " ".repeat(MAX_LINE_BYTES - 1));
    let ran = run_on(input.as_bytes()).unwrap();
    assert_eq!(ran.output(), "value (source 4096, settings 0): 1\n");
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry");
    };
    // The spaces are kept.
    assert_eq!(entry.input().items().len(), MAX_LINE_BYTES);
}

#[test]
fn one_carriage_return_before_the_line_feed_is_dropped() {
    let ran = run_on(b"1/3+1/6\r\n").unwrap();
    assert_eq!(ran.output(), HALF);
    assert_done(&ran);
}

#[test]
fn an_error_with_a_span_is_written_with_its_items() {
    let ran = run_on(b"1/0\n").unwrap();
    assert_eq!(
        ran.output(),
        "error (source 3, settings 0): DivisionByZero at items 0..3\n"
    );
    assert_done(&ran);
}

#[test]
fn a_job_past_its_deadline_writes_deadline_exceeded() {
    // The clock reads 0 and the time limit is 0, so the deadline has
    // passed before the request runs.
    let ran = run_limited(b"1/3+1/6\n", Some(0)).unwrap();
    assert_eq!(
        ran.output(),
        "error (source 7, settings 0): DeadlineExceeded on the whole line\n"
    );
    assert_done(&ran);
    let [entry] = ran.pad.history() else {
        panic!("not one entry");
    };
    let outcome = entry.outcome().unwrap();
    assert_eq!(outcome.state(), TerminalState::ResourceExhausted);
    assert_eq!(outcome.stop(), Some(StopReason::Deadline));
    assert_eq!(outcome.item(), None);
}

#[test]
fn jobs_that_end_without_a_line_write_an_internal_error_with_their_versions() {
    // The controllable backend ends the first three jobs with a stop and no
    // request report, as the host stub with the kalyx runner never does. The
    // request of the last one has a value whose output line does not fit
    // the limits of the job.
    let mut backend = ControllableBackend::new();
    backend.plan(0, Plan::new().stop(StopReason::Cancellation));
    backend.plan(1, Plan::new().stop(StopReason::BackendInternalError));
    backend.plan(2, Plan::new().stop(StopReason::ForcedStop));
    backend.plan(
        3,
        Plan::new().request(RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::Serialize(SerializeFailure::ResourceLimit),
            None,
            EchoedVersions::new(13, 0, 0),
        )),
    );
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session().unwrap();
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let input = b"1/3+1/6\n2\n3\n4\n";
    let ended = run(
        &mut &input[..],
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "internal error (source 7, settings 0): the job was cancelled\n\
         internal error (source 9, settings 0): the job failed with an internal error\n\
         internal error (source 11, settings 0): the job was stopped by force\n\
         internal error (source 13, settings 0): the result does not fit the limits of the job\n"
    );
    assert!(layer.backend().is_shut_down());
    assert_eq!(pad.history().len(), 4);
}

/// What the terminal writes, with the characters of `charset`, for a line
/// whose value of the kind `function-value` has the text `text`, whatever kalyx
/// would compute.
fn written_for(text: &str, charset: Charset) -> Checked<String> {
    written_for_answer([text, "-", "-"], b"1\n", charset)
}

/// What the terminal writes, with the characters of `charset`, for `input`,
/// whose first line is one character long, when its value of the kind
/// `function-value` has the text, the condition and the assumptions of `answer`,
/// whatever kalyx would compute.
fn written_for_answer(answer: [&str; 3], mut input: &[u8], charset: Charset) -> Checked<String> {
    let mut backend = ControllableBackend::new();
    let line = format!("answer\t1\t0\t0\tfunction-value\t{}\n", answer.join("\t"));
    let report = RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(line.into_bytes()),
        EchoedVersions::new(1, 0, 0),
    );
    backend.plan(0, Plan::new().request(report));
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let ended = run(
        &mut input,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        charset,
    );
    assert_eq!(ended, Ended::Done);
    Ok(String::from_utf8(output)?)
}

#[test]
fn a_formula_with_more_than_one_row_stands_above_its_line() {
    let line = |text: &str| format!("function-value (source 1, settings 0): {text}\n");
    for (text, ascii, unicode) in [
        ("x*y/2", " x*y\n-----\n  2\n", " x⋅y\n─────\n  2\n"),
        ("abs(x^2)", "| 2|\n|x |\n", "| 2|\n|x |\n"),
        // One row is what the line says already.
        ("abs(x) - pi*y", "", ""),
        ("sin(x) + root(-2 + x, 0)", "", ""),
    ] {
        assert_eq!(
            written_for(text, Charset::Ascii).unwrap(),
            format!("{ascii}{}", line(text))
        );
        assert_eq!(
            written_for(text, Charset::Unicode).unwrap(),
            format!("{unicode}{}", line(text))
        );
    }
}

#[test]
fn a_value_its_condition_and_its_assumptions_stand_each_above_its_own_line() {
    let answer = ["x/2", "and(1 + x^2 != 0, y != 0)", "x: real, y: positive"];
    let lines = [
        "function-value (source 1, settings 0): x/2",
        "condition (source 1, settings 0): and(1 + x^2 != 0, y != 0)",
        "assumptions (source 1, settings 0): x: real, y: positive",
    ];
    // Two conditions of which one has two rows have an empty row between them.
    for (charset, value, condition) in [
        (
            Charset::Ascii,
            " x\n---\n 2\n",
            "     2\n1 + x  != 0\n\ny != 0\n",
        ),
        (
            Charset::Unicode,
            " x\n───\n 2\n",
            "     2\n1 + x  ≠ 0\n\ny ≠ 0\n",
        ),
    ] {
        assert_eq!(
            written_for_answer(answer, b"1\n:history\n", charset).unwrap(),
            format!(
                "{value}{}\n{condition}{}\nx: real\ny: positive\n{}\n\
                 job 1: 1 => {}\njob 1: {}\njob 1: {}\n",
                lines[0], lines[1], lines[2], lines[0], lines[1], lines[2]
            )
        );
    }
}

#[test]
fn a_formula_of_eighty_columns_is_drawn_and_a_wider_one_is_not() {
    for (columns, is_drawn) in [(79, true), (80, true), (81, false)] {
        // The exponent stands in the last column.
        let name = "a".repeat(columns - 1);
        let ran = run_on(format!(":simplify {name}^2\n").as_bytes()).unwrap();
        let grid = format!("{}2\n{name}\n", " ".repeat(columns - 1));
        let line = format!("value (source {}, settings 0): {name}^2\n", columns + 1);
        let expected = if is_drawn { grid + &line } else { line };
        assert_eq!(ran.output(), expected, "{columns}");
        // One row of the same width is written once.
        let ran = run_on(format!(":simplify {name}a\n").as_bytes()).unwrap();
        assert_eq!(
            ran.output(),
            format!("value (source {columns}, settings 0): {name}a\n")
        );
    }
}

#[test]
fn a_formula_of_forty_rows_is_drawn_and_a_taller_one_is_not() {
    for (rows, is_drawn) in [(39, true), (40, true), (41, false)] {
        // Each condition has one row, and none is ever left out.
        let conditions: Vec<String> = (1..=rows).map(|row| format!("x != {row}")).collect();
        let text = format!("and({})", conditions.join(", "));
        let written = written_for_answer(["1", &text, "-"], b"1\n", Charset::Ascii).unwrap();
        let lines: Vec<&str> = written.lines().collect();
        let (last, before) = lines.split_last().unwrap();
        assert_eq!(*last, format!("condition (source 1, settings 0): {text}"));
        assert_eq!(before[0], "function-value (source 1, settings 0): 1");
        let grid: &[String] = if is_drawn { &conditions } else { &[] };
        assert_eq!(before[1..], *grid, "{rows}");
    }
}

/// The rows of the grid above the line of `text`, a value of the kind
/// `function-value` that kalyx would not have to compute.
fn grid_above(text: &str, charset: Charset) -> Checked<Vec<String>> {
    let written = written_for(text, charset)?;
    let mut lines: Vec<String> = written.lines().map(str::to_string).collect();
    let line = format!("function-value (source 1, settings 0): {text}");
    assert_eq!(lines.pop(), Some(line));
    Ok(lines)
}

#[test]
fn a_formula_with_many_levels_shows_the_outer_ones() {
    // Each exponent is one row higher and one column further. Sixteen levels of
    // them are drawn, and of more the outer eight with the number of the others.
    let tower = |exponents: usize| {
        let text = "a".to_string() + &"^a".repeat(exponents);
        grid_above(&text, Charset::Ascii).unwrap()
    };
    let row = |column: usize, text: &str| " ".repeat(column) + text;
    let rows = |from: usize| (0..from).rev().map(move |column| row(column, "a"));
    assert_eq!(tower(16), rows(17).collect::<Vec<_>>());
    for (exponents, note) in [(17, "... [9 levels]"), (40, "... [32 levels]")] {
        let expected: Vec<String> = [row(8, note)].into_iter().chain(rows(8)).collect();
        assert_eq!(tower(exponents), expected);
    }
}

#[test]
fn a_long_expansion_shows_its_ends_in_lines_above_all_of_it() {
    let ran = run_on(b":expand x (x+1)^40\n").unwrap();
    let output = ran.output();
    let mut lines: Vec<&str> = output.lines().collect();
    let line = lines.pop().unwrap();
    assert_eq!(
        lines,
        [
            "                2         3          4                           36         37",
            "1 + 40*x + 780*x  + 9880*x  + 91390*x  + ... [31 terms] + 91390*x   + 9880*x",
            "",
            "         38       39    40",
            "  + 780*x   + 40*x   + x",
        ]
    );
    // The line has all 41 terms.
    let whole = line.strip_prefix("value (source 8, settings 0): ").unwrap();
    assert_eq!(whole.split(" + ").count(), 41);
    assert_eq!(whole.matches("137846528820*x^20").count(), 1);
}

#[test]
fn a_long_product_shows_its_ends_in_lines() {
    let factors: Vec<String> = (1..=30).map(|index| format!("factor{index}")).collect();
    let text = factors.join("*");
    assert_eq!(
        grid_above(&text, Charset::Ascii).unwrap(),
        [
            "factor1*factor2*factor3*factor4*factor5*... [20 factors]*factor26*factor27",
            "  *factor28*factor29*factor30",
        ]
    );
    assert_eq!(
        grid_above(&text, Charset::Unicode).unwrap(),
        [
            "factor1⋅factor2⋅factor3⋅factor4⋅factor5⋅⋯ [20 factors]⋅factor26⋅factor27",
            "  ⋅factor28⋅factor29⋅factor30",
        ]
    );
}

#[test]
fn a_value_beside_a_condition_with_too_many_nodes_is_still_drawn() {
    // The condition takes all the nodes that a result may have.
    let conditions: Vec<String> = (1..=1_100).map(|row| format!("x != {row}")).collect();
    let condition = format!("and({})", conditions.join(", "));
    let written = written_for_answer(["x^2/2", &condition, "-"], b"1\n", Charset::Ascii);
    let written = written.unwrap();
    let lines = [
        "  2",
        " x",
        "----",
        " 2",
        "function-value (source 1, settings 0): x^2/2",
        &format!("condition (source 1, settings 0): {condition}"),
    ];
    assert_eq!(written.lines().collect::<Vec<_>>(), lines);
}

#[test]
fn a_long_integer_is_shortened_and_a_long_condition_only_broken() {
    let digits = "1234567890".repeat(9);
    let terms: Vec<String> = (1..=30).map(|index| format!("x{index}")).collect();
    let condition = format!("{} != 0", terms.join(" + "));
    let written = written_for_answer([&digits, &condition, "-"], b"1\n", Charset::Ascii);
    let written = written.unwrap();
    let lines = [
        "1234567890... [70 digits]1234567890",
        &format!("function-value (source 1, settings 0): {digits}"),
        "x1 + x2 + x3 + x4 + x5 + x6 + x7 + x8 + x9 + x10 + x11 + x12 + x13 + x14 + x15",
        "  + x16 + x17 + x18 + x19 + x20 + x21 + x22 + x23 + x24 + x25 + x26 + x27 + x28",
        "  + x29 + x30 != 0",
        &format!("condition (source 1, settings 0): {condition}"),
    ];
    assert_eq!(written.lines().collect::<Vec<_>>(), lines);
    // A number of 80 digits is left as it is, since one row says nothing new.
    let digits = &digits[..80];
    assert_eq!(
        grid_above(digits, Charset::Ascii).unwrap(),
        Vec::<String>::new()
    );
    let digits = digits.to_string() + "1";
    let grid = grid_above(&digits, Charset::Ascii).unwrap();
    assert_eq!(grid, ["1234567890... [61 digits]2345678901"]);
}

#[test]
fn a_condition_and_assumptions_are_written_on_lines_of_their_own() {
    let mut backend = ControllableBackend::new();
    for (order, fields) in [
        "answer\t6\t0\t0\tfunction-value\tlog(x)\tx != 0\tx: real",
        "answer\t8\t0\t0\troots\t[]\t-\t-",
    ]
    .into_iter()
    .enumerate()
    {
        let source = [6, 8][order];
        backend.plan(
            order,
            Plan::new().request(RequestReport::new(
                OutcomeKind::Value,
                ErrorClass::NoError,
                Some(format!("{fields}\n").into_bytes()),
                EchoedVersions::new(source, 0, 0),
            )),
        );
    }
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session().unwrap();
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let input = b"log(x)\n1\n:history\n";
    let ended = run(
        &mut &input[..],
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "function-value (source 6, settings 0): log(x)\n\
         condition (source 6, settings 0): x != 0\n\
         assumptions (source 6, settings 0): x: real\n\
         roots (source 8, settings 0): []\n\
         job 1: log(x) => function-value (source 6, settings 0): log(x)\n\
         job 1: condition (source 6, settings 0): x != 0\n\
         job 1: assumptions (source 6, settings 0): x: real\n\
         job 2: 1 => roots (source 8, settings 0): []\n"
    );
}

#[test]
fn a_job_without_a_terminal_state_writes_the_same_internal_error_in_the_history() {
    // The controllable backend holds the job at its start and is never
    // released, so the job layer has no report to come for it, which the
    // host stub with the kalyx runner never does.
    let mut backend = ControllableBackend::new();
    backend.plan(0, Plan::new().gate(Gate::Started, Release::Manual));
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session().unwrap();
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let input = b"1/3+1/6\n:history\n";
    let ended = run(
        &mut &input[..],
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "internal error: the job layer gave no terminal state for job 1\n\
         job 1: 1/3+1/6 => internal error: the job layer gave no terminal state for job 1\n"
    );
    assert!(layer.backend().is_shut_down());
}

/// An output that fails every write and flush.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the output failed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("the output failed"))
    }
}

#[test]
fn a_failed_write_stops_the_terminal_with_exit_code_one() {
    let ran = run_into(b"1/3+1/6\n2\n", &mut Broken, None).unwrap();
    assert_eq!(ran.ended, Ended::Failed);
    assert_eq!(ran.ended.exit_code(), 1);
    assert_eq!(ran.live_threads, 0);
    // It read no line after the one whose answer it could not write.
    assert_eq!(ran.unread, b"2\n");
    assert_eq!(ran.pad.history().len(), 1);
}

/// An output that keeps what is written to it and fails every flush.
struct Unflushable(Vec<u8>);

impl Write for Unflushable {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("the output failed"))
    }
}

#[test]
fn a_failed_flush_stops_the_terminal_with_exit_code_one() {
    let mut output = Unflushable(Vec::new());
    let ran = run_into(b"1/3+1/6\n2\n", &mut output, None).unwrap();
    assert_eq!(ran.ended, Ended::Failed);
    assert_eq!(ran.live_threads, 0);
    // The line was written, but the terminal read no line after it.
    assert_eq!(output.0, HALF.as_bytes());
    assert_eq!(ran.unread, b"2\n");
    assert_eq!(ran.pad.history().len(), 1);
}

/// An input that fails after its first line.
struct FailingInput {
    first: Option<&'static [u8]>,
}

impl io::Read for FailingInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(first) = self.first.take() else {
            return Err(io::Error::other("the input failed"));
        };
        buf[..first.len()].copy_from_slice(first);
        Ok(first.len())
    }
}

#[test]
fn a_failed_read_stops_the_terminal_with_exit_code_one() {
    let mut layer = job_layer(Box::new(Still)).unwrap();
    let session = layer.open_session().unwrap();
    let mut pad = Scratchpad::new();
    let mut input = io::BufReader::new(FailingInput {
        first: Some(b"1/3+1/6\n"),
    });
    let mut output = Vec::new();
    let charset = Charset::Ascii;
    let ended = run(
        &mut input,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        charset,
    );
    assert_eq!(ended, Ended::Failed);
    assert_eq!(output, HALF.as_bytes());
    assert_eq!(layer.backend().live_threads(), 0);
}

/// The panel of functions shows each command as the table of the documentation has
/// it.
#[test]
fn the_documentation_has_each_command_that_the_panel_of_functions_shows() {
    let page = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/features/desktop/line-mode-terminal.md"
    );
    let page = std::fs::read_to_string(page).unwrap();
    let forms = OPERATIONS.iter().filter_map(|row| row.terminal);
    let commands: Vec<&str> = forms.filter(|form| form.starts_with(':')).collect();
    assert_eq!(commands.len(), 11);
    for form in commands {
        assert!(page.contains(&format!("\n| `{form}` |")), "{form}");
    }
}
