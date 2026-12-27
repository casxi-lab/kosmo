//! A resubmitted line in the calculator, replayed from checked-in event
//! scripts on the headless backend. Both scripts switch the operation to
//! differentiating with respect to `x` with `Ctrl+D`, type `x^2` and submit
//! it with Execute as job 1, then change the line to `x^3` and submit it
//! again as job 2:
//!
//! - in `tests/scripts/cancel.script`, job 1 waits at a gate before its
//!   request while the line is changed, and Cancel cancels it there, before
//!   job 2 is submitted. Job 1 ends cancelled without running its request,
//!   and the result view never shows a result of it;
//! - in `tests/scripts/late.script`, job 1 runs its request at once, but its
//!   end is held until a press of Shift after job 2 has ended. Its result
//!   arrives late, is judged stale and goes only to its own history entry.
//!   Job 2 is submitted with the cursor one place left of the end of the
//!   line, and neither result changes the line or its cursor.
//!
//! The jobs run on the controllable backend of `kosmo-jobs`. The plan of
//! each job, by its submission order, reports the output line of kalyx 0.2.0
//! that the tests of the Scratchpad record, and the release plan of each
//! test opens the gate of job 1 once a number of key events has been
//! handled. Neither plan looks at virtual time, so the scripts hold only the
//! presses and releases of keys, times and checkpoints.
//!
//! Each script runs twice, each time with a new calculator, shell, headless
//! backend and job layer, and both records equal the checked-in expected
//! record byte for byte, `tests/data/cancel.record` or
//! `tests/data/late.record`: at each checkpoint the view model record, the
//! display list of the main surface and the digest of its pixels. No test
//! writes the expected records.
//!
//! Two more tests run each script once and query the accessibility tree
//! that the headless backend kept for the main surface. They find each
//! control of the calculator only by its role and name, with the query of
//! `kosmo-testkit`, in the tree at the end of the run, the tree at the last
//! checkpoint, and in the late order also around the rounds that deliver
//! the two results; and they check that every node of every tree that the
//! run left, those at the checkpoints among them, has a role and a name.

// The script runner needs the test hooks, and the facade re-exports
// `kosmo-testkit` only with the call probes; only the command line turns
// both on, as `--features call-probes,test-hooks`, and without them this
// file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]

mod support;

use std::path::Path;

use kosmo_calc::{HISTORY_NAME, INPUT_NAME, RESULT_NAME, WINDOW_NAME, main_surface};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{JobId, Report, StopReason};
use kosmo_sdk::kosmo_platform::accesskit::{Node, NodeId, Role};
use kosmo_sdk::kosmo_platform::{AccessibilityTree, PlatformTestHooks};
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::{Line, Record, Script};
use kosmo_sdk::kosmo_types::{KeyAction, KeyEvent, KeyMeaning, NamedKey};
use support::{CalcDriver, MAIN, NEW_LINE, OLD_LINE, Released, Step, backend, reporting};

/// The expected record of `tests/scripts/cancel.script`.
const CANCEL_RECORD: &[u8] = include_bytes!("data/cancel.record");

/// The expected record of `tests/scripts/late.script`.
const LATE_RECORD: &[u8] = include_bytes!("data/late.record");

/// The key events after which the release plan of `cancel.script` opens the
/// gate of job 1 before its request: the 19th is the press of Cancel.
const CANCEL_PRESSED: usize = 19;

/// The key events after which the release plan of `late.script` lets job 1
/// end: the 23rd is the press of Shift, after job 2 has ended.
const SHIFT_PRESSED: usize = 23;

/// What the calculator shows at the two checkpoints of `cancel.script`:
/// after Cancel, job 1 has ended cancelled and the result view is empty;
/// after Execute, the result view shows the derivative of `x^3` from job 2.
const CANCEL_VIEWS: [&[&str]; 2] = [
    &[
        "operation diff x",
        "input x^3 cursor 1.exponent.1",
        "result -",
        "history 1",
        "entry 1 job 1: diff x x^2 => internal error (source 3, settings 0): the job was cancelled",
    ],
    &[
        "operation diff x",
        "input x^3 cursor 1.exponent.1",
        "result value (source 5, settings 0): 3*x^2",
        "history 2",
        "entry 1 job 2: diff x x^3 => value (source 5, settings 0): 3*x^2",
        "entry 2 job 1: diff x x^2 => internal error (source 3, settings 0): the job was cancelled",
    ],
];

/// What the calculator shows at the three checkpoints of `late.script`:
/// job 1 runs; job 2 has ended and the result view shows its result while
/// job 1 has not ended; job 1 has ended late, and only its entry changed.
const LATE_VIEWS: [&[&str]; 3] = [
    &[
        "operation diff x",
        "input x^2 cursor 1.exponent.1",
        "result pending (source 3, settings 0)",
        "history 1",
        "entry 1 job 1: diff x x^2 => pending",
    ],
    &[
        "operation diff x",
        "input x^3 cursor 1.exponent.0",
        "result value (source 5, settings 0): 3*x^2",
        "history 2",
        "entry 1 job 2: diff x x^3 => value (source 5, settings 0): 3*x^2",
        "entry 2 job 1: diff x x^2 => pending",
    ],
    &[
        "operation diff x",
        "input x^3 cursor 1.exponent.0",
        "result value (source 5, settings 0): 3*x^2",
        "history 2",
        "entry 1 job 2: diff x x^3 => value (source 5, settings 0): 3*x^2",
        "entry 2 job 1: diff x x^2 => value (source 3, settings 0): 2*x",
    ],
];

/// The value of the input line at the end of both scripts, and in
/// `late.script` around the rounds that deliver the two results.
const INPUT: &str = "x^3";

/// The value of the result view at the end of both scripts: the result of
/// job 2.
const RESULT: &str = "value (source 5, settings 0): 3*x^2";

/// The text of the entry of job 1 at the end of `cancel.script`, which
/// names its list item.
const CANCELLED_ENTRY: &str =
    "job 1: diff x x^2 => internal error (source 3, settings 0): the job was cancelled";

/// The text of the entry of job 1 at the end of `late.script`, which names
/// its list item: the input `x^2` and its result at the source version 3.
const LATE_ENTRY: &str = "job 1: diff x x^2 => value (source 3, settings 0): 2*x";

/// A run of the script `name` of `tests/scripts/` with a new calculator,
/// shell, headless backend and job layer, whose jobs follow `plans` by
/// submission order and are released as `release` says: its record, its
/// driver and its backend.
fn run(
    name: &str,
    plans: Vec<Plan>,
    release: Vec<Step>,
) -> Result<(Record, CalcDriver, HeadlessBackend), String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(name);
    let script = Script::read(&path).map_err(|error| error.to_string())?;
    // The script is for the calculator's main surface, which `kosmo calc`
    // creates: its size and pixel format.
    let surface = main_surface().ok_or("the main surface has no valid size")?;
    let header = script.header();
    if (header.size, header.format) != (surface.size, surface.format) {
        return Err(format!("{name} is not for the main surface {surface:?}"));
    }
    let mut backend = backend()?;
    let mut driver = CalcDriver::new(plans, release).map_err(|error| error.to_string())?;
    let record = script
        .run(&mut backend, &mut driver)
        .map_err(|error| error.to_string())?;
    Ok((record, driver, backend))
}

/// The key event of the `n`th key line of the script `name` of
/// `tests/scripts/`, counting from 1.
fn key_event(name: &str, n: usize) -> Option<KeyEvent> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(name);
    let script = Script::read(&path).ok()?;
    script
        .lines()
        .iter()
        .filter_map(|(_, line)| match line {
            Line::Key { event, .. } => Some(*event),
            _ => None,
        })
        .nth(n.checked_sub(1)?)
}

/// A run of `cancel.script`: job 1 waits before its request until the press
/// of Cancel has been handled, and job 2 ends at once.
fn cancel_run() -> Result<(Record, CalcDriver, HeadlessBackend), String> {
    let plans = vec![
        reporting(OLD_LINE)?.gate(Gate::Between(0), Release::Manual),
        reporting(NEW_LINE)?,
    ];
    let release = vec![Step {
        job: 0,
        gate: Gate::Between(0),
        keys: CANCEL_PRESSED,
    }];
    run("cancel.script", plans, release)
}

/// A run of `late.script`: job 1 runs its request and waits before it ends
/// until the press of Shift has been handled, and job 2 ends at once.
fn late_run() -> Result<(Record, CalcDriver, HeadlessBackend), String> {
    let plans = vec![
        reporting(OLD_LINE)?.gate(Gate::Finished, Release::Manual),
        reporting(NEW_LINE)?,
    ];
    let release = vec![Step {
        job: 0,
        gate: Gate::Finished,
        keys: SHIFT_PRESSED,
    }];
    run("late.script", plans, release)
}

/// `Ok` when the text of `record` equals `expected` byte for byte, or else
/// the number of the first line that differs and the whole text.
fn same(record: &Record, expected: &[u8]) -> Result<(), String> {
    let text = record.text();
    if text.as_bytes() == expected {
        return Ok(());
    }
    let expected = String::from_utf8_lossy(expected);
    let first = text
        .lines()
        .zip(expected.lines())
        .position(|(line, wanted)| line != wanted)
        .unwrap_or_else(|| text.lines().count().min(expected.lines().count()));
    Err(format!(
        "the record differs from the expected record at line {}:\n{text}",
        first + 1
    ))
}

/// The view model record of each checkpoint of `record`: the lines that
/// follow `view <count>` in its section.
fn views(record: &Record) -> Vec<Vec<&str>> {
    record
        .checkpoints()
        .iter()
        .map(|section| {
            let mut lines = section.lines().skip(1);
            let count = lines
                .next()
                .and_then(|line| line.strip_prefix("view "))
                .and_then(|count| count.parse().ok())
                .unwrap_or(0);
            lines.take(count).collect()
        })
        .collect()
}

/// The identity of the job of submission order `order`, if it arrived.
fn job(driver: &CalcDriver, order: usize) -> Option<JobId> {
    driver
        .layer()
        .backend()
        .request(order)
        .map(|request| request.id())
}

/// The ends of jobs that the controllable backend reported, in order: each
/// job with the number of reports of requests that it ran and its stop.
fn ends(driver: &CalcDriver) -> Vec<(JobId, usize, Option<StopReason>)> {
    driver
        .layer()
        .backend()
        .sent()
        .iter()
        .filter_map(|report| match report {
            Report::Finished(end) => Some((end.id(), end.requests().len(), end.stop())),
            _ => None,
        })
        .collect()
}

/// The one node of `tree` with the role `role` and the name `name`, as the
/// query of `kosmo-testkit` finds it, with its identifier.
fn found<'t>(
    tree: &'t AccessibilityTree,
    role: Role,
    name: &str,
) -> Result<(NodeId, &'t Node), String> {
    let id = find(tree, role, name).map_err(|error| error.to_string())?;
    let node = tree
        .node(id)
        .ok_or_else(|| format!("the tree has no node {id:?}"))?;
    Ok((id, node))
}

/// The number of entries that the history list of the calculator shows, as
/// its view model record states it.
fn shown_entries(driver: &CalcDriver) -> usize {
    driver
        .app()
        .record()
        .iter()
        .filter(|line| line.starts_with("entry "))
        .count()
}

/// The nodes of `trees` that lack a role or a name, each with the index of
/// its tree: a node whose role is `Role::Unknown`, or whose name, its
/// label, is missing or empty. One walk visits every node of every tree.
fn unnamed(trees: &[AccessibilityTree]) -> Vec<(usize, NodeId)> {
    trees
        .iter()
        .enumerate()
        .flat_map(|(at, tree)| {
            tree.nodes()
                .filter(|(_, node)| {
                    node.role() == Role::Unknown || node.label().is_none_or(str::is_empty)
                })
                .map(move |(id, _)| (at, id))
        })
        .collect()
}

#[test]
fn a_job_cancelled_at_its_gate_ends_cancelled_and_never_shows_a_result() {
    for _ in 0..2 {
        let (record, driver, _) = cancel_run().unwrap();
        same(&record, CANCEL_RECORD).unwrap();
        assert_eq!(views(&record), CANCEL_VIEWS);

        // Job 1 waited at its gate until the press of Cancel had been
        // handled, and Cancel cancelled it, so the backend saw the
        // cancellation before the request: job 1 ran no request and
        // stopped for the cancellation, and job 2 ran its request.
        let cancel = key_event("cancel.script", CANCEL_PRESSED).unwrap();
        assert_eq!(
            (cancel.action, cancel.meaning),
            (KeyAction::Press, KeyMeaning::Named(NamedKey::CANCEL))
        );
        assert_eq!(
            driver.releases(),
            [Some(Released {
                keys: CANCEL_PRESSED,
                waiting: Some(Gate::Between(0)),
            })]
        );
        assert!(driver.layer().backend().was_cancelled(0));
        let (one, two) = (job(&driver, 0).unwrap(), job(&driver, 1).unwrap());
        assert_eq!(
            ends(&driver),
            [(one, 0, Some(StopReason::Cancellation)), (two, 1, None)]
        );
    }
}

#[test]
fn a_late_result_goes_only_to_its_entry_and_no_result_changes_the_line() {
    for _ in 0..2 {
        let (record, driver, _) = late_run().unwrap();
        same(&record, LATE_RECORD).unwrap();
        assert_eq!(views(&record), LATE_VIEWS);

        // Job 1 ran its request at once and waited before its end until
        // the press of Shift had been handled, after job 2 had ended.
        let shift = key_event("late.script", SHIFT_PRESSED).unwrap();
        assert_eq!(
            (shift.action, shift.meaning),
            (KeyAction::Press, KeyMeaning::Named(NamedKey::MOD_SHIFT))
        );
        assert_eq!(
            driver.releases(),
            [Some(Released {
                keys: SHIFT_PRESSED,
                waiting: Some(Gate::Finished),
            })]
        );
        let (one, two) = (job(&driver, 0).unwrap(), job(&driver, 1).unwrap());
        assert_eq!(ends(&driver), [(two, 1, None), (one, 1, None)]);

        // The current line of the Scratchpad, its items and its cursor
        // one place left of its end, is the same after each of the two
        // rounds that delivered a result as before it: first that of
        // job 2, then that of job 1.
        let deliveries = driver.deliveries();
        let delivered: Vec<Vec<JobId>> = deliveries
            .iter()
            .map(|delivery| delivery.entries.iter().map(|entry| entry.first()).collect())
            .collect();
        assert_eq!(delivered, [[two], [one]]);
        for delivery in deliveries {
            assert!(delivery.kept_the_line(), "{delivery:?}");
            // The base and the exponent, in which the cursor is.
            assert_eq!(delivery.before.items().len(), 2);
            assert_eq!(delivery.before.cursor_path(), "1.exponent.0");
        }
    }
}

#[test]
fn after_a_cancelled_job_each_control_is_found_by_its_role_and_name() {
    let (_, driver, backend) = cancel_run().unwrap();
    let tree = backend.a11y_tree(MAIN).unwrap().unwrap();

    // The window is the root of the tree.
    let (window, _) = found(tree, Role::Window, WINDOW_NAME).unwrap();
    assert_eq!(window, tree.root());
    // The input line holds the line and has the focus.
    let (input, line) = found(tree, Role::TextInput, INPUT_NAME).unwrap();
    assert_eq!(line.value(), Some(INPUT));
    assert_eq!(tree.focus(), input);
    // The result view shows the result of job 2.
    let (_, result) = found(tree, Role::Status, RESULT_NAME).unwrap();
    assert_eq!(result.value(), Some(RESULT));
    // The history is a list with an item for each entry.
    let (_, history) = found(tree, Role::List, HISTORY_NAME).unwrap();
    assert_eq!(shown_entries(&driver), 2);
    assert_eq!(history.children().len(), shown_entries(&driver));
    // The entry of job 1 is one of them, named by its text.
    let (entry, _) = found(tree, Role::ListItem, CANCELLED_ENTRY).unwrap();
    assert!(history.children().contains(&entry));

    // Every node of every tree of the run, the trees at both checkpoints
    // among them, has a role and a name.
    assert_eq!(driver.trees().last(), Some(tree));
    let lacking = unnamed(driver.trees());
    assert!(
        lacking.is_empty(),
        "nodes without a role or a name: {lacking:?}"
    );
}

#[test]
fn after_a_late_result_each_control_is_found_by_its_role_and_name() {
    let (_, driver, backend) = late_run().unwrap();
    let tree = backend.a11y_tree(MAIN).unwrap().unwrap();

    // The window is the root of the tree.
    let (window, _) = found(tree, Role::Window, WINDOW_NAME).unwrap();
    assert_eq!(window, tree.root());
    // The input line holds the line and has the focus, and it held the
    // same line before and after each of the two rounds that delivered a
    // result.
    let (input, line) = found(tree, Role::TextInput, INPUT_NAME).unwrap();
    assert_eq!(line.value(), Some(INPUT));
    assert_eq!(tree.focus(), input);
    let deliveries = driver.deliveries();
    assert_eq!(deliveries.len(), 2);
    for delivery in deliveries {
        for around in [&delivery.tree_before, &delivery.tree_after] {
            let around = around.as_ref().unwrap();
            let (_, line) = found(around, Role::TextInput, INPUT_NAME).unwrap();
            assert_eq!(line.value(), Some(INPUT));
        }
    }
    // The result view shows the result of job 2, although that of job 1
    // arrived later.
    let (_, result) = found(tree, Role::Status, RESULT_NAME).unwrap();
    assert_eq!(result.value(), Some(RESULT));
    // The history is a list with an item for each entry.
    let (_, history) = found(tree, Role::List, HISTORY_NAME).unwrap();
    assert_eq!(shown_entries(&driver), 2);
    assert_eq!(history.children().len(), shown_entries(&driver));
    // Exactly one item is named by the text of the entry of job 1, with its
    // input `x^2` and its source version 3, and it is one of them.
    let (entry, _) = found(tree, Role::ListItem, LATE_ENTRY).unwrap();
    assert!(history.children().contains(&entry));

    // Every node of every tree of the run, the trees at the three
    // checkpoints among them, has a role and a name.
    assert_eq!(driver.trees().last(), Some(tree));
    // The trees include that of the first checkpoint, before job 2 was
    // submitted: the input line holds `x^2` and the entry of job 1 is
    // pending.
    assert!(driver.trees().iter().any(|kept| {
        found(kept, Role::TextInput, INPUT_NAME).is_ok_and(|(_, line)| line.value() == Some("x^2"))
            && found(kept, Role::ListItem, "job 1: diff x x^2 => pending").is_ok()
    }));
    let lacking = unnamed(driver.trees());
    assert!(
        lacking.is_empty(),
        "nodes without a role or a name: {lacking:?}"
    );
}
