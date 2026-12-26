//! Results that are more than one line of an expression, end to end: roots, a
//! factorization, a value with its condition, an error with its explanation,
//! values that are drawn in two dimensions, also long ones, of which parts are
//! left out, and the solutions of an inequality.
//!
//! Each script gives its keys to a calculator that is a client of a
//! `kosmo-server-headless` process, where the context menu chooses the
//! operation. A script `tests/scripts/structured-*.script` gives the same input
//! to the line-mode terminal first. kalyx computes the results in the test for
//! both. The expected record in `tests/data/` holds what the terminal writes and,
//! at each checkpoint, what the calculator shows; the digests of the frames,
//! which alone say how a result is drawn, are beside it. Each script runs twice,
//! with the same result.

#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod shell_support;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kosmo::{Ended, job_layer, run};
use kosmo_sdk::kosmo_jobs::controllable::Plan;
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, Operation, OutcomeKind, Request, RequestReport,
    Submission,
};
use kosmo_sdk::kosmo_math_controls::note_of;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_math_model::version::Versions;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;
use kosmo_sdk::kosmo_ui::{Catalog, Locale, MenuItem};

use shell_support::{
    CalcClient, HID_KEY_BACKSPACE, HID_KEY_DOWN, HID_KEY_ENTER, HID_KEY_LEFT, HID_KEY_LEFT_ALT,
    HID_KEY_LEFT_CTRL, HID_KEY_LEFT_SHIFT, HID_KEY_M, HID_KEY_N, HID_KEY_RIGHT, OUTPUT_HEIGHT,
    OUTPUT_WIDTH, ServerProcess, drive_quiescent, inject_key_with, type_expression,
};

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

/// What a run of a script gave.
#[derive(Debug, PartialEq, Eq)]
struct Ran {
    /// What the terminal wrote and what the calculator showed.
    record: String,
    /// The digest of the frame at each checkpoint.
    pixels: String,
}

fn file(directory: &str, stem: &str, extension: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(directory)
        .join(format!("{stem}.{extension}"))
}

/// What the terminal writes for `input`.
fn terminal(input: &str) -> String {
    let mut layer = job_layer(Box::new(Still)).unwrap();
    let session = layer.open_session().unwrap();
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let mut unread = input.as_bytes();
    let ended = run(
        &mut unread,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    String::from_utf8(output).unwrap()
}

/// The request that the fields of the instruction `submits` write: the
/// operation, the variable if the operation reads one, and the text, which can
/// have spaces.
fn request(fields: &str) -> Request {
    let (name, rest) = fields.split_once(' ').expect("an operation and a text");
    let operation = [
        Operation::Eval,
        Operation::Roots,
        Operation::Factor,
        Operation::Expand,
        Operation::Fexpr,
        Operation::Ineq,
    ]
    .into_iter()
    .find(|operation| operation.name() == name)
    .unwrap_or_else(|| panic!("no operation {name:?}"));
    let (variable, text) = if operation.reads_variable() {
        rest.split_once(' ').expect("a variable and a text")
    } else {
        ("", rest)
    };
    Request::new(operation, variable, text)
}

/// A request that the calculator submits, with the versions of its line when
/// the text of the request has been typed.
struct Expected {
    request: Request,
    versions: Versions,
}

impl Expected {
    /// A job that reports the line that kalyx writes for the request.
    fn plan(&self) -> Plan {
        let mut layer = job_layer(Box::new(Still)).unwrap();
        let session = layer.open_session().unwrap();
        let submission = Submission::new(session, self.versions, self.request.clone());
        let id = layer.submit(submission).unwrap();
        let terminal = layer.wait(id).unwrap();
        let [line] = terminal.record().lines() else {
            panic!("not one line: {terminal:?}");
        };
        let (kind, class) = if line.starts_with(b"error") {
            (OutcomeKind::Fault, ErrorClass::Outcome)
        } else {
            (OutcomeKind::Value, ErrorClass::NoError)
        };
        let echoed = EchoedVersions::new(
            self.versions.source.get(),
            self.versions.context.get(),
            self.versions.settings.get(),
        );
        Plan::new().request(RequestReport::new(kind, class, Some(line.clone()), echoed))
    }
}

/// Asserts that `calc` submitted the requests `expected`, in this order, and no
/// other.
fn assert_submitted(calc: &CalcClient, expected: &[Expected]) {
    let backend = calc.shell.port().layer().backend();
    assert_eq!(backend.received(), expected.len());
    for (order, expected) in expected.iter().enumerate() {
        let received = backend.request(order).unwrap();
        assert_eq!(received.requests(), std::slice::from_ref(&expected.request));
        assert_eq!(received.versions(), expected.versions);
    }
}

/// How much is left out at each place of the result that `calc` shows, the
/// selected one in brackets.
fn left_out(calc: &CalcClient) -> Option<String> {
    let app = calc.shell.app();
    let catalog = Catalog::builtin(Locale::En).unwrap();
    let omissions = app.omissions().of(app.shown_result()?);
    let notes = omissions.iter().map(|omission| {
        let note = note_of(omission, &catalog);
        if app.omissions().selected() == Some(omission.id()) {
            format!("[{note}]")
        } else {
            note
        }
    });
    let notes = notes.collect::<Vec<_>>().join(", ");
    (!notes.is_empty()).then_some(notes)
}

/// The operations in the open submenu of `calc`, the highlighted one in
/// brackets.
fn submenu(calc: &CalcClient) -> Option<String> {
    let open = calc.shell.app().active_menu()?.open();
    let (at, highlighted) = open.open_submenu()?;
    let MenuItem::Submenu { items, .. } = open.model().items().get(at)? else {
        return None;
    };
    let labels = items.iter().enumerate().filter_map(|(row, item)| {
        let MenuItem::Action(state) = item else {
            return None;
        };
        Some(if highlighted == Some(row) {
            format!("[{}]", state.label)
        } else {
            state.label.clone()
        })
    });
    Some(labels.collect::<Vec<_>>().join(", "))
}

/// Runs `script`. These instructions are for the terminal and the calculator:
///
/// - `terminal <line>` gives the terminal a line;
/// - `type <text>` types a text into the calculator, and
///   `key <key> [<times>]` presses a key;
/// - `submits <request>` says which request the calculator will submit for the
///   text that is typed next, so that kalyx computes its result;
/// - `submitted <count>` asserts how many requests the calculator has
///   submitted;
/// - `left-out <notes>` asserts what is left out of the result, and nothing is
///   without notes;
/// - `checkpoint <label>` writes what the calculator shows, and `same <label>`
///   asserts that the frame is the one of that checkpoint.
fn execute(script: &str) -> Ran {
    let mut typed = String::new();
    for line in script.lines() {
        if let Some(line) = line.strip_prefix("terminal ") {
            typed.push_str(line);
            typed.push('\n');
        }
    }
    let mut record = String::new();
    let written = terminal(&typed);
    for line in written.lines() {
        let _ = writeln!(record, "terminal {line}");
    }

    let process = ServerProcess::spawn_v2_with_trusted_bar(OUTPUT_WIDTH, OUTPUT_HEIGHT, 1, 0, 0);
    let sock_path = process.sock_path.clone();
    let server = Arc::new(Mutex::new(process));
    let mut calc = CalcClient::connect(&server, &sock_path, Vec::new());
    drive_quiescent(&server, None, &mut [&mut calc], 0);
    let mut announced: Option<Request> = None;
    let mut expected: Vec<Expected> = Vec::new();
    let mut time_ns = 1_000_000;
    let mut pixels = String::new();
    for line in script.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let fields: Vec<&str> = rest.split_whitespace().collect();
        match (word, fields.as_slice()) {
            ("" | "#" | "terminal", _) => {}
            ("submits", _) => {
                let before = announced.replace(request(rest));
                assert_eq!(before, None, "its text was not typed");
            }
            ("submitted", &[count]) => {
                let received = calc.shell.port().layer().backend().received();
                assert_eq!(received, count.parse::<usize>().unwrap(), "{line:?}");
            }
            ("type", _) => {
                time_ns = type_expression(&server, None, &mut [&mut calc], 0, time_ns, rest, false);
                if let Some(request) = announced.take() {
                    let versions = calc.shell.app().scratchpad().versions();
                    let submission = Expected { request, versions };
                    let backend = calc.shell.port_mut().layer_mut().controllable();
                    backend.plan(expected.len(), submission.plan());
                    expected.push(submission);
                }
            }
            ("key", &[key, ref times @ ..]) => {
                let mut keys: Vec<&str> = key.split('+').collect();
                let usage = match keys.pop() {
                    Some("m") => HID_KEY_M,
                    Some("n") => HID_KEY_N,
                    Some("down") => HID_KEY_DOWN,
                    Some("left") => HID_KEY_LEFT,
                    Some("right") => HID_KEY_RIGHT,
                    Some("backspace") => HID_KEY_BACKSPACE,
                    Some("enter") => HID_KEY_ENTER,
                    other => panic!("unsupported key {other:?}"),
                };
                let modifiers = keys.iter().map(|modifier| match *modifier {
                    "ctrl" => HID_KEY_LEFT_CTRL,
                    "alt" => HID_KEY_LEFT_ALT,
                    "shift" => HID_KEY_LEFT_SHIFT,
                    other => panic!("unsupported modifier {other:?}"),
                });
                let modifiers: Vec<u16> = modifiers.collect();
                let times = times.first().map_or(1, |times| times.parse().unwrap());
                for _ in 0..times {
                    time_ns = inject_key_with(
                        &server,
                        None,
                        &mut [&mut calc],
                        0,
                        time_ns,
                        &modifiers,
                        usage,
                    );
                }
            }
            ("checkpoint", &[label]) => {
                drive_quiescent(&server, None, &mut [&mut calc], 0);
                let _ = writeln!(record, "checkpoint {label}");
                for line in calc.shell.app().record() {
                    let _ = writeln!(record, "calculator {line}");
                }
                if let Some(notes) = left_out(&calc) {
                    let _ = writeln!(record, "left out {notes}");
                }
                if let Some(submenu) = submenu(&calc) {
                    let _ = writeln!(record, "submenu {submenu}");
                }
                let _ = writeln!(pixels, "checkpoint {label} {}", frame(&server));
            }
            ("left-out", _) => {
                let notes = left_out(&calc).unwrap_or_default();
                assert_eq!(notes, rest, "{line:?}");
            }
            ("same", &[label]) => {
                drive_quiescent(&server, None, &mut [&mut calc], 0);
                let frame = format!("checkpoint {label} {}", frame(&server));
                assert!(pixels.lines().any(|shown| shown == frame), "{line:?}");
            }
            _ => panic!("unknown instruction {line:?}"),
        }
    }

    assert_eq!(announced, None, "its text was not typed");
    assert_submitted(&calc, &expected);
    // Both frontends show the same lines for the same request. A script without
    // a line for the terminal has nothing to compare.
    let shown = calc.shell.app().record();
    let mut results = shown.iter().filter_map(|line| line.strip_prefix("result "));
    let mut lines = written.lines();
    for line in lines.by_ref().take_while(|line| !line.starts_with("job ")) {
        assert_eq!(results.next(), Some(line));
    }
    calc.shutdown_cleanly();
    drop(calc);
    assert!(server.lock().unwrap().stop().success());
    Ran { record, pixels }
}

/// The size and the digest of the frame that `server` shows.
fn frame(server: &Mutex<ServerProcess>) -> String {
    let frame = server.lock().unwrap().read_back(0, 0).expect("a frame");
    format!(
        "frame {}x{} stride={} xrgb8888 sha256={}",
        frame.width,
        frame.height,
        frame.stride,
        frame.hex()
    )
}

/// The scripts, by the names of their files.
const SCRIPTS: [&str; 9] = [
    "structured-roots",
    "structured-factorization",
    "structured-condition",
    "structured-error",
    "two-dimensional-eval",
    "two-dimensional-conditions",
    "solve-inequality",
    "long-expand",
    "long-scroll",
];

/// Runs the script `stem` twice and compares what it gave with the expected
/// record. A failure prints what the script gave, also when there is no expected
/// record yet.
fn check(stem: &str) -> Ran {
    let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
    let ran = execute(&script);
    assert_eq!(ran, execute(&script), "the second run differs");
    let mut problem = "not the expected record".to_string();
    let mut expected = |extension: &str| {
        let path = file("data", stem, extension);
        fs::read_to_string(&path).unwrap_or_else(|error| {
            problem = format!("{}: {error}", path.display());
            String::new()
        })
    };
    let expected = Ran {
        record: expected("record"),
        pixels: expected("pixels"),
    };
    assert!(
        ran == expected,
        "{stem}: {problem}; the ignored test write_the_expected_records writes it\n{}{}",
        ran.record,
        ran.pixels
    );
    ran
}

/// The lines that `ran` recorded at the checkpoint `label`, each without the
/// word `calculator` in front.
fn shown_at<'a>(ran: &'a Ran, label: &str) -> Vec<&'a str> {
    let checkpoint = format!("checkpoint {label}");
    let after = ran.record.lines().skip_while(|line| *line != checkpoint);
    let lines: Vec<&str> = after
        .skip(1)
        .take_while(|line| !line.starts_with("checkpoint "))
        .map(|line| line.strip_prefix("calculator ").unwrap_or(line))
        .collect();
    assert!(!lines.is_empty(), "no checkpoint {label:?}");
    lines
}

/// The lines of the result that `ran` recorded at the checkpoint `label`.
fn result_at<'a>(ran: &'a Ran, label: &str) -> Vec<&'a str> {
    let shown = shown_at(ran, label).into_iter();
    shown
        .filter_map(|line| line.strip_prefix("result "))
        .collect()
}

#[test]
#[ignore = "writes the expected records of the scripts under tests/data/"]
fn write_the_expected_records() {
    for stem in SCRIPTS {
        let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
        let ran = execute(&script);
        fs::write(file("data", stem, "record"), ran.record).unwrap();
        fs::write(file("data", stem, "pixels"), ran.pixels).unwrap();
    }
}

#[test]
fn the_roots_of_a_polynomial_are_shown_with_their_multiplicities() {
    let ran = check("structured-roots");
    let result = "roots (source 5, settings 0): root(-2 + x^2, (-2, -1)); multiplicity: 1; \
                  root(-2 + x^2, (1, 2)); multiplicity: 1";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :roots x x^2-2 => {result}"),
        "calculator operation roots x".to_string(),
        format!("calculator result {result}"),
        format!("calculator entry 1 job 1: roots x x^2-2 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_factorization_is_shown_as_a_product() {
    let ran = check("structured-factorization");
    let result = "factorization (source 5, settings 0): (-1 + x)*(1 + x)";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :factor x x^2-1 => {result}"),
        "calculator operation factor x".to_string(),
        format!("calculator result {result}"),
        format!("calculator entry 1 job 1: factor x x^2-1 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_value_is_shown_with_its_condition_on_a_line_of_its_own() {
    let ran = check("structured-condition");
    let result = "function-value (source 6, settings 0): log(x)";
    let condition = "condition (source 6, settings 0): x != 0";
    for line in [
        format!("terminal {result}"),
        format!("terminal {condition}"),
        format!("terminal job 1: :fexpr log(x) => {result}"),
        format!("terminal job 1: {condition}"),
        "calculator operation fexpr".to_string(),
        format!("calculator result {result}"),
        format!("calculator result {condition}"),
        format!("calculator entry 1 job 1: fexpr log(x) => {result}"),
        format!("calculator entry 1 {condition}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn an_error_of_an_operation_is_shown_with_its_explanation() {
    let ran = check("structured-error");
    let result = "error (source 1, settings 0): OutsideDomain on the whole line";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :roots x 0 => {result}"),
        "calculator operation roots x".to_string(),
        format!("calculator result {result}"),
        "calculator result A function or the operation is not defined for this input".to_string(),
        format!("calculator entry 1 job 1: roots x 0 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_formula_stays_until_the_next_result_and_an_error_is_a_line_of_text() {
    let ran = check("two-dimensional-eval");
    assert_eq!(
        result_at(&ran, "sum"),
        ["value (source 7, settings 0): 5/6"]
    );
    assert_eq!(
        result_at(&ran, "root"),
        ["value (source 21, settings 0): sqrt(2)"]
    );
    // The line has changed since: the result is still there, and stale.
    let stale = shown_at(&ran, "stale");
    assert!(stale.contains(&"input sqrt(2)+1 cursor 9"), "{stale:?}");
    assert_eq!(
        result_at(&ran, "stale"),
        ["value (source 21, settings 0, stale): sqrt(2)"]
    );
    assert_eq!(
        result_at(&ran, "error"),
        ["error (source 35, settings 0): DivisionByZero at items 0..3"]
    );
}

#[test]
fn functions_are_shown_with_the_conditions_that_they_have() {
    let ran = check("two-dimensional-conditions");
    for label in ["quotient", "cases", "logarithms"] {
        let shown = shown_at(&ran, label);
        assert!(shown.contains(&"operation fexpr"), "{shown:?}");
    }
    // The value keeps the denominator, so kalyx gives the quotient no condition.
    let quotient = result_at(&ran, "quotient");
    let head = "function-value (source 9, settings 0): ";
    assert!(
        matches!(quotient.as_slice(), [value] if value.starts_with(head)),
        "{quotient:?}"
    );
    assert_eq!(
        result_at(&ran, "cases"),
        [
            "function-value (source 41, settings 0): piecewise(x > 0, x, -x)",
            "condition (source 41, settings 0): or(x > 0, not(x > 0))",
        ]
    );
    assert_eq!(
        result_at(&ran, "logarithms"),
        [
            "function-value (source 84, settings 0): log(x) + log(y) + log(z)",
            "condition (source 84, settings 0): and(x != 0, y != 0, z != 0)",
        ]
    );
}

#[test]
fn an_inequality_is_solved_once_its_comparison_is_there() {
    let ran = check("solve-inequality");
    let choose = shown_at(&ran, "choose");
    assert_eq!(
        choose.last(),
        Some(
            &"submenu Evaluate, Differentiate x, Find Roots in x, Factor in x, Expand in x, \
              Show Condition, [Solve Inequality in x]"
        )
    );
    // A comparison is missing behind the power. Execute moves the cursor there
    // from the start of the line, and the script asserts that it submits nothing.
    for (label, cursor) in [("incomplete", 0), ("execute", 3)] {
        assert_eq!(
            shown_at(&ran, label),
            [
                "operation ineq x",
                &format!("input x^2\u{25a1} cursor {cursor}"),
                "result -",
                "history 0",
            ],
            "{label}"
        );
    }
    let result = "relation (source 21, settings 0): completeness=complete; \
                  solutions=union(Iio(1), Ioi(2)); domain=reals()";
    assert_eq!(
        shown_at(&ran, "solved"),
        [
            "operation ineq x",
            "input (x-1)*(x-2) > 0 cursor 15",
            &format!("result {result}"),
            "history 1",
            &format!("entry 1 job 1: ineq x (x-1)*(x-2) > 0 => {result}"),
        ]
    );
}

#[test]
fn a_long_expansion_is_shown_in_lines_and_opens_step_by_step() {
    let ran = check("long-expand");
    // The text has all 41 terms, whatever is left out of the formula.
    let results = ["broken", "whole"].map(|label| result_at(&ran, label));
    assert_eq!(results[0], results[1]);
    let text = results[0][0].strip_prefix("value (source 8, settings 0): ");
    assert_eq!(text.unwrap().split(" + ").count(), 41);
    let left = |label| shown_at(&ran, label).last().copied();
    assert_eq!(left("broken"), Some("left out [31 terms]"));
    assert!(left("whole").unwrap().starts_with("entry 1 job 1: "));
}

#[test]
fn a_number_that_is_wider_than_the_window_is_scrolled_to_its_end() {
    let ran = check("long-scroll");
    let digits = result_at(&ran, "end")[0].rsplit(' ').next().unwrap();
    assert_eq!(digits.len(), 170);
    let left = shown_at(&ran, "end").last().copied();
    assert_eq!(left, Some("left out [90 digits]"));
}
