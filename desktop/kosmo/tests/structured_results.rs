//! Results that are more than one expression, end to end: roots, a
//! factorization, a value with its condition and an error with its
//! explanation, each in the line-mode terminal and in the calculator.
//!
//! Each script in `tests/scripts/structured-*.script` gives lines to the
//! terminal, and then the same input to a calculator that is a client of a
//! `kosmo-server-headless` process, where the context menu chooses the
//! operation. kalyx computes the result in the test for both. The expected
//! record in `tests/data/` holds what the terminal writes and, at each
//! checkpoint, what the calculator shows; the digests of the frames are beside
//! it. Each script runs twice, with the same result.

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

use kosmo::{Ended, enter, job_layer, run};
use kosmo_sdk::kosmo_jobs::controllable::Plan;
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, Operation, OutcomeKind, Request, RequestReport,
    Submission,
};
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_math_model::version::Versions;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;
use kosmo_sdk::kosmo_ui::MenuItem;

use shell_support::{
    CalcClient, HID_KEY_DOWN, HID_KEY_ENTER, HID_KEY_LEFT_CTRL, HID_KEY_M, HID_KEY_RIGHT,
    OUTPUT_HEIGHT, OUTPUT_WIDTH, ServerProcess, drive_quiescent, inject_key_chord, type_expression,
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
        .join(format!("structured-{stem}.{extension}"))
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

/// The request that the calculator submits for `text`, typed one character at
/// a time into its empty line.
struct Expected {
    request: Request,
    versions: Versions,
}

impl Expected {
    /// The request of the fields of the instruction `submits`: the operation,
    /// the variable if the operation reads one, and the text.
    fn new(fields: &[&str]) -> Expected {
        let named = |name: &str| {
            [Operation::Roots, Operation::Factor, Operation::Fexpr]
                .into_iter()
                .find(|operation| operation.name() == name)
                .unwrap_or_else(|| panic!("no operation {name:?}"))
        };
        let (operation, variable, text) = match *fields {
            [operation, variable, text] => (named(operation), variable, text),
            [operation, text] => (named(operation), "", text),
            _ => panic!("not a request: {fields:?}"),
        };
        assert_eq!(operation.reads_variable(), !variable.is_empty());
        let mut pad = Scratchpad::new();
        enter(&mut pad, text.as_bytes()).unwrap();
        Expected {
            request: Request::new(operation, variable, text),
            versions: Versions {
                source: pad.line().version(),
                ..Versions::default()
            },
        }
    }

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

    /// Asserts that `calc` submitted this request and no other.
    fn assert_submitted(&self, calc: &CalcClient) {
        let backend = calc.shell.port().layer().backend();
        assert_eq!(backend.received(), 1);
        let received = backend.request(0).unwrap();
        assert_eq!(received.requests(), std::slice::from_ref(&self.request));
        assert_eq!(received.versions(), self.versions);
    }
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

/// Runs `script`: `terminal <line>` gives the terminal a line, `submits
/// <request>` starts the calculator and says which request it will submit,
/// `type <text>` and `key <key> [<times>]` give it keys, and `checkpoint
/// <label>` writes what it shows.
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
    let mut client: Option<(Expected, CalcClient)> = None;
    let mut time_ns = 1_000_000;
    let mut pixels = String::new();
    for line in script.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((&word, fields)) = words.split_first() else {
            continue;
        };
        if word == "terminal" || word.starts_with('#') {
            continue;
        }
        if word == "submits" {
            assert!(client.is_none(), "one calculator for each script");
            let expected = Expected::new(fields);
            let calc = CalcClient::connect(&server, &sock_path, vec![expected.plan()]);
            client = Some((expected, calc));
        }
        let (_, calc) = client.as_mut().expect("`submits` comes first");
        match (word, fields) {
            ("submits", _) => drive_quiescent(&server, None, &mut [calc], 0),
            ("type", &[text]) => {
                time_ns = type_expression(&server, None, &mut [calc], 0, time_ns, text, false);
            }
            ("key", &[key, ref times @ ..]) => {
                let (modifier, usage) = match key {
                    "ctrl+m" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_M),
                    "down" => (None, HID_KEY_DOWN),
                    "right" => (None, HID_KEY_RIGHT),
                    "enter" => (None, HID_KEY_ENTER),
                    other => panic!("unsupported key {other:?}"),
                };
                let times = times.first().map_or(1, |times| times.parse().unwrap());
                for _ in 0..times {
                    time_ns = inject_key_chord(
                        &server,
                        None,
                        &mut [&mut *calc],
                        0,
                        time_ns,
                        modifier,
                        usage,
                    );
                }
            }
            ("checkpoint", &[label]) => {
                drive_quiescent(&server, None, &mut [&mut *calc], 0);
                let _ = writeln!(record, "checkpoint {label}");
                for line in calc.shell.app().record() {
                    let _ = writeln!(record, "calculator {line}");
                }
                if let Some(submenu) = submenu(calc) {
                    let _ = writeln!(record, "submenu {submenu}");
                }
                let frame = server.lock().unwrap().read_back(0, 0).expect("a frame");
                let _ = writeln!(
                    pixels,
                    "checkpoint {label} frame {}x{} stride={} xrgb8888 sha256={}",
                    frame.width,
                    frame.height,
                    frame.stride,
                    frame.hex()
                );
            }
            _ => panic!("unknown instruction {line:?}"),
        }
    }

    let (expected, mut calc) = client.expect("a calculator");
    expected.assert_submitted(&calc);
    // Both frontends show the same lines for the same request.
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

/// Runs the script `stem` twice and compares what it gave with the expected
/// record.
fn check(stem: &str) -> Ran {
    let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
    let ran = execute(&script);
    assert_eq!(ran, execute(&script), "the second run differs");
    let expected = Ran {
        record: fs::read_to_string(file("data", stem, "record")).unwrap(),
        pixels: fs::read_to_string(file("data", stem, "pixels")).unwrap(),
    };
    assert!(
        ran == expected,
        "{stem}: not the expected record\n{}{}",
        ran.record,
        ran.pixels
    );
    ran
}

#[test]
#[ignore = "writes the expected records of the scripts under tests/data/"]
fn write_the_expected_records() {
    for stem in ["roots", "factorization", "condition", "error"] {
        let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
        let ran = execute(&script);
        fs::write(file("data", stem, "record"), ran.record).unwrap();
        fs::write(file("data", stem, "pixels"), ran.pixels).unwrap();
    }
}

#[test]
fn the_roots_of_a_polynomial_are_shown_with_their_multiplicities() {
    let ran = check("roots");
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
    let ran = check("factorization");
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
    let ran = check("condition");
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
    let ran = check("error");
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
