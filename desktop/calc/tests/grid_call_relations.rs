//! Call relations for grid layout through the calculator's history view:
//! running `tests/scripts/calls.script` on the headless backend and querying
//! the accessibility tree that it leaves reaches the public framework
//! entries with call probes that `ENTRIES` lists, `kosmo-ui::grid` among
//! them, and no other entry with a probe, and exposes the calculator history
//! inside a scrollable `Role::Grid`.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes and the test hooks, which only the
// command line turns on, as `--features call-probes,test-hooks`; without
// them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]

mod support;

use std::path::Path;

use kosmo_calc::{
    HISTORY_NAME, HISTORY_SCROLL_NAME, INPUT_NAME, RESULT_NAME, RESULT_SCROLL_NAME,
    RESULT_SIDE_SCROLL_NAME, WINDOW_NAME,
};
use kosmo_sdk::kosmo_platform::PlatformTestHooks;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::Script;
use support::{CalcDriver, MAIN, OLD_LINE, backend, reporting};

/// The public framework entries that laying out the calculator's
/// flex/scroll/grid view, evaluating a submission, and querying the
/// accessibility tree reach, in lexicographical order.
const ENTRIES: [&str; 37] = [
    "kosmo-jobs::open_session",
    "kosmo-jobs::poll",
    "kosmo-jobs::submit_group",
    "kosmo-jobs::take",
    "kosmo-math-controls::formula",
    "kosmo-math-controls::result_view",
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
];

/// Expected history entry rendered inside the history grid.
const EXPECTED_ENTRY: &str = "job 1: diff x x^2 => value (source 3, settings 0): 2*x";

#[test]
fn calculator_history_grid_reaches_grid_probe_and_exposes_scrollable_grid() {
    let before = probes::check(&ENTRIES).unwrap_err();
    assert_eq!(before.entries, ENTRIES);

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/calls.script");
    let script = Script::read(&path).unwrap();
    let mut backend = backend().unwrap();
    let mut driver = CalcDriver::new(vec![reporting(OLD_LINE).unwrap()], Vec::new()).unwrap();
    script.run(&mut backend, &mut driver).unwrap();

    let tree = backend.a11y_tree(MAIN).unwrap().unwrap();
    find(tree, Role::Window, WINDOW_NAME).unwrap();
    find(tree, Role::TextInput, INPUT_NAME).unwrap();
    let result_id = find(tree, Role::Status, RESULT_NAME).unwrap();
    let result_scroll_id = find(tree, Role::ScrollView, RESULT_SCROLL_NAME).unwrap();
    let to_the_side = find(tree, Role::ScrollView, RESULT_SIDE_SCROLL_NAME).unwrap();
    for (view, held) in [(result_scroll_id, to_the_side), (to_the_side, result_id)] {
        assert_eq!(
            tree.node(view).unwrap().children(),
            [held],
            "the result must live inside its own scroll viewports"
        );
    }
    let scroll_id = find(tree, Role::ScrollView, HISTORY_SCROLL_NAME).unwrap();
    let grid_id = find(tree, Role::Grid, HISTORY_NAME).unwrap();
    assert!(
        tree.node(scroll_id).unwrap().children().contains(&grid_id),
        "history grid must live inside the vertical history scroll viewport"
    );
    let entry_id = find(tree, Role::ListItem, EXPECTED_ENTRY).unwrap();
    assert!(
        tree.node(grid_id).unwrap().children().contains(&entry_id),
        "history entry must be a child of the history grid"
    );

    assert_eq!(probes::check(&ENTRIES), Ok(()));
    assert_eq!(probes::recorded(), ENTRIES);
}
