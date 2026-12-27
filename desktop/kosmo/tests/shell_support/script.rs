//! The scripts that give a line-mode terminal and a calculator, which is a
//! client of a `kosmo-server-headless` process, their input, and write what both
//! show. kalyx computes the results of both.

use std::fmt::Write as _;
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

use super::{
    CalcClient, HID_KEY_BACKSPACE, HID_KEY_DOWN, HID_KEY_E, HID_KEY_ENTER, HID_KEY_ESC, HID_KEY_F,
    HID_KEY_LEFT, HID_KEY_LEFT_ALT, HID_KEY_LEFT_CTRL, HID_KEY_LEFT_SHIFT, HID_KEY_M, HID_KEY_N,
    HID_KEY_P, HID_KEY_RIGHT, HID_KEY_T, HID_KEY_UP, HID_KEY_Y, HID_KEY_Z, OUTPUT_HEIGHT,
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
pub struct Ran {
    /// What the terminal wrote and what the calculator showed.
    pub record: String,
    /// The digest of the frame at each checkpoint.
    pub pixels: String,
}

/// The file `stem` with `extension` in a directory of the tests.
pub fn file(directory: &str, stem: &str, extension: &str) -> PathBuf {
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
        Operation::Diff,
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
    let omissions = app.result_reading().omissions(app.shown_result()?);
    let notes = omissions.iter().map(|omission| {
        let note = note_of(omission, &catalog);
        if app.result_reading().omission() == Some(omission.id()) {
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

/// What the open panel of templates or of functions of `calc` shows: the query,
/// how many entries match it, and the selected one with the reason why it cannot
/// be chosen, if there is one.
fn panel(calc: &CalcClient) -> Option<String> {
    let panel = calc.shell.app().active_panel()?.panel();
    let (query, count) = (panel.query().text(), panel.matches().len());
    let mut shown = format!("{query:?} matches={count}");
    if let Some(entry) = panel.selected() {
        let _ = write!(shown, " selected={}", entry.title());
        if let Some(reason) = entry.reason() {
            let _ = write!(shown, " ({reason})");
        }
    }
    Some(shown)
}

/// Runs `script`. These instructions are for the terminal and the calculator:
///
/// - `terminal <line>` gives the terminal a line;
/// - `type <text>` types a text into the calculator, and
///   `key <key> [<times>]` presses a key;
/// - `submits <request>` says which request the calculator will submit for the
///   text that is typed next, so that kalyx computes its result; a `type` without
///   a text is enough when the line is there already;
/// - `submitted <count>` asserts how many requests the calculator has
///   submitted;
/// - `left-out <notes>` asserts what is left out of the result, and nothing is
///   without notes;
/// - `checkpoint <label>` writes what the calculator shows, with the error that
///   the node of the input line gives while a part of the formula is marked, and
///   `same <label>` asserts that the frame is the one of that checkpoint.
///
/// Every node of every accessibility tree of the calculator, also of a menu, has
/// a role and a name, but for the pieces of a text, the containers that only
/// place others, and separators.
pub fn execute(script: &str) -> Ran {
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
                    Some("e") => HID_KEY_E,
                    Some("f") => HID_KEY_F,
                    Some("m") => HID_KEY_M,
                    Some("n") => HID_KEY_N,
                    Some("p") => HID_KEY_P,
                    Some("t") => HID_KEY_T,
                    Some("y") => HID_KEY_Y,
                    Some("z") => HID_KEY_Z,
                    Some("up") => HID_KEY_UP,
                    Some("down") => HID_KEY_DOWN,
                    Some("left") => HID_KEY_LEFT,
                    Some("right") => HID_KEY_RIGHT,
                    Some("backspace") => HID_KEY_BACKSPACE,
                    Some("enter") => HID_KEY_ENTER,
                    Some("escape") => HID_KEY_ESC,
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
                if let Some(error) = &calc.input_error {
                    let _ = writeln!(record, "marked {error}");
                }
                if let Some(notes) = left_out(&calc) {
                    let _ = writeln!(record, "left out {notes}");
                }
                if let Some(submenu) = submenu(&calc) {
                    let _ = writeln!(record, "submenu {submenu}");
                }
                if let Some(panel) = panel(&calc) {
                    let _ = writeln!(record, "panel {panel}");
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
    assert_eq!(
        calc.unnamed,
        [] as [String; 0],
        "nodes without a role or a name"
    );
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
