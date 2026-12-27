//! The call relations of the calculator: a run of the checked-in script
//! `tests/scripts/calls.script` on the headless backend, and a query of the
//! accessibility tree that it leaves, reach the public entries with call
//! probes that `ENTRIES` lists, and no other entry with a probe.
//!
//! The script switches the operation to differentiating with respect to
//! `x` with `Ctrl+D`, types `x^2` and submits it with Execute. The plan of
//! its job reports the derivative `2*x` and closes no gate, so the job ends
//! at once and its result goes to the result slot. The record of call
//! probes holds the calls of the whole process, so this test owns its test
//! binary: it is the only test in this file.

// The test needs the call probes and the test hooks, which only the
// command line turns on, as `--features call-probes,test-hooks`; without
// them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]

mod support;

use std::path::Path;

use kosmo_calc::WINDOW_NAME;
use kosmo_sdk::kosmo_platform::PlatformTestHooks;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::Script;
use support::{CalcDriver, MAIN, OLD_LINE, backend, reporting};

/// The public entries that the run and the query reach, in the order of
/// their names: in `kosmo-jobs` the opening of the session and the
/// submission, polling and taking of the job; in `kosmo-math-controls` the
/// drawing of both controls; in `kosmo-math-kalyx` the conversion of the
/// line and the reading of the output line; in `kosmo-math-layout` the
/// layout of the result as a formula and its fitting into the width of the
/// window; in `kosmo-math-model` the edits of the line, its linear text, the
/// judgement of the result, its rendering, its parts, the presentation tree
/// of its value and what is left out of it; in `kosmo-render` the end of a
/// display list and the rasterizer; in `kosmo-scratchpad` the edits and the
/// preparation, acceptance and delivery of the submission; in
/// `kosmo-testkit` the query by role and name and the script runner; in
/// `kosmo-text` the math font and the preparation of glyph masks; and in
/// `kosmo-ui` the delivery into a result slot, the second step of a round
/// with its layout pass, the check of the focus that a key names, grid
/// layout computation, the measuring of the result as a leaf and the
/// single-round entry.
///
/// The controllable backend runs no kalyx, the output line is a value and
/// so has no span to map, and the job layer is still in use when the record
/// is read, so the runner, `map_span` and `shutdown` are not among them.
const ENTRIES: [&str; 41] = [
    "kosmo-jobs::open_session",
    "kosmo-jobs::poll",
    "kosmo-jobs::submit_group",
    "kosmo-jobs::take",
    "kosmo-math-controls::argument_hint",
    "kosmo-math-controls::formula",
    "kosmo-math-controls::math_view",
    "kosmo-math-controls::result_view",
    "kosmo-math-controls::settings_line",
    "kosmo-math-kalyx::convert",
    "kosmo-math-kalyx::read_output_line",
    "kosmo-math-layout::caret",
    "kosmo-math-layout::fit",
    "kosmo-math-layout::layout",
    "kosmo-math-model::edit",
    "kosmo-math-model::judge",
    "kosmo-math-model::linear_text",
    "kosmo-math-model::of_line",
    "kosmo-math-model::of_structure",
    "kosmo-math-model::parse",
    "kosmo-math-model::parts",
    "kosmo-math-model::render",
    "kosmo-math-model::shorten",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::edit",
    "kosmo-scratchpad::prepare",
    "kosmo-testkit::find",
    "kosmo-testkit::run",
    "kosmo-text::math",
    "kosmo-text::prepare",
    "kosmo-ui::deliver",
    "kosmo-ui::finish_with",
    "kosmo-ui::focus_check",
    "kosmo-ui::grid",
    "kosmo-ui::l10n_format",
    "kosmo-ui::measured_leaf",
    "kosmo-ui::run_round",
    "kosmo-ui::scroll_list",
];

/// What the calculator shows at the checkpoint: the derivative of the line
/// in the result view and in the entry of the submission.
const VIEW: [&str; 5] = [
    "operation diff x",
    "input x^2 cursor 1.exponent.1",
    "result value (source 3, settings 0): 2*x",
    "history 1",
    "entry 1 job 1: diff x x^2 => value (source 3, settings 0): 2*x",
];

#[test]
fn a_calculation_and_a_query_reach_exactly_the_listed_entries_with_probes() {
    let before = probes::check(&ENTRIES).unwrap_err();
    assert_eq!(before.entries, ENTRIES);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/calls.script");
    let script = Script::read(&path).unwrap();
    let mut backend = backend().unwrap();
    let mut driver = CalcDriver::new(vec![reporting(OLD_LINE).unwrap()], Vec::new()).unwrap();
    script.run(&mut backend, &mut driver).unwrap();
    assert_eq!(driver.app().record(), VIEW);
    let tree = backend.a11y_tree(MAIN).unwrap().unwrap();
    find(tree, Role::Window, WINDOW_NAME).unwrap();
    assert_eq!(probes::check(&ENTRIES), Ok(()));
    assert_eq!(probes::recorded(), ENTRIES);
}
