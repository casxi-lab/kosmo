//! Call relations for local undo and redo through the calculator: running
//! `tests/scripts/undo.script` on the headless backend and querying the
//! accessibility tree that it leaves reaches the public framework entries with
//! call probes that `ENTRIES` lists, among them the undo and redo of
//! `kosmo-scratchpad` and `kosmo-ui` and `kosmo-math-model::restore`, and no
//! other entry with a probe.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes and the test hooks, which only the
// command line turns on, as `--features call-probes,test-hooks`; without
// them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]

mod support;

use std::path::Path;

use kosmo_calc::{INPUT_NAME, RESULT_NAME, WINDOW_NAME};
use kosmo_sdk::kosmo_platform::PlatformTestHooks;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::Script;
use support::{CalcDriver, MAIN, backend, reporting};

/// The output line of kalyx for `1+2+3` evaluated at source version 9
/// (5 character inserts, 2 undos, 2 redos).
const SUM_LINE: &str = "value\t9\t0\t0\t6";

/// The public framework entries that typing, undoing, redoing,
/// submitting and querying reach, in lexicographical order.
const ENTRIES: [&str; 46] = [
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
    "kosmo-math-model::restore",
    "kosmo-math-model::shorten",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::edit",
    "kosmo-scratchpad::prepare",
    "kosmo-scratchpad::redo",
    "kosmo-scratchpad::undo",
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
    "kosmo-ui::redo",
    "kosmo-ui::run_round",
    "kosmo-ui::scroll_list",
    "kosmo-ui::undo",
];

/// What the calculator shows at the final checkpoint of `undo.script`.
const FINAL_VIEW: [&str; 5] = [
    "operation eval",
    "input 1+2+3 cursor 5",
    "result value (source 9, settings 0): 6",
    "history 1",
    "entry 1 job 1: eval 1+2+3 => value (source 9, settings 0): 6",
];

#[test]
fn typing_undo_redo_and_submitting_reach_exactly_the_listed_framework_probes() {
    let before = probes::check(&ENTRIES).unwrap_err();
    assert_eq!(before.entries, ENTRIES);

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/undo.script");
    let script = Script::read(&path).unwrap();
    let mut backend = backend().unwrap();
    let mut driver = CalcDriver::new(vec![reporting(SUM_LINE).unwrap()], Vec::new()).unwrap();
    script.run(&mut backend, &mut driver).unwrap();

    assert_eq!(driver.app().record(), FINAL_VIEW);
    let tree = backend.a11y_tree(MAIN).unwrap().unwrap();
    find(tree, Role::Window, WINDOW_NAME).unwrap();
    let input_id = find(tree, Role::TextInput, INPUT_NAME).unwrap();
    assert_eq!(tree.node(input_id).unwrap().value(), Some("1+2+3"));
    let result_id = find(tree, Role::Status, RESULT_NAME).unwrap();
    assert_eq!(
        tree.node(result_id).unwrap().value(),
        Some("value (source 9, settings 0): 6")
    );

    assert_eq!(probes::check(&ENTRIES), Ok(()));
    assert_eq!(probes::recorded(), ENTRIES);
}
