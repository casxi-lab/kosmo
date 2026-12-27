//! Call relations for grid and list layout through the calculator's history:
//! running `tests/scripts/calls.script` on the headless backend and querying
//! the accessibility tree that it leaves reaches the public framework
//! entries with call probes that `ENTRIES` lists, `kosmo-ui::grid` and
//! `kosmo-ui::scroll_list` among them, and no other entry with a probe, and
//! exposes the history as a `Role::List` with an item for each entry, in which
//! its formula and its value are.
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
    HISTORY_NAME, INPUT_NAME, RESULT_NAME, RESULT_SCROLL_NAME, RESULT_SIDE_SCROLL_NAME, WINDOW_NAME,
};
use kosmo_sdk::kosmo_platform::PlatformTestHooks;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::Script;
use support::{CalcDriver, MAIN, OLD_LINE, backend, reporting};

/// The public framework entries that laying out the calculator's view,
/// evaluating a submission, and querying the accessibility tree reach, in lexicographical order.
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

/// The name of the entry in the history.
const EXPECTED_ENTRY: &str = "job 1: diff x x^2 => value (source 3, settings 0): 2*x";

#[test]
fn the_history_reaches_the_grid_and_the_list_and_is_a_list_of_its_entries() {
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
    let list = find(tree, Role::List, HISTORY_NAME).unwrap();
    let entry = find(tree, Role::ListItem, EXPECTED_ENTRY).unwrap();
    let list = tree.node(list).unwrap();
    assert_eq!(
        (list.children(), list.size_of_set()),
        (&[entry][..], Some(1))
    );
    let entry = tree.node(entry).unwrap();
    assert_eq!(entry.position_in_set(), Some(0));
    let lines = [
        find(tree, Role::Math, "x^2").unwrap(),
        find(tree, Role::Math, "2*x").unwrap(),
    ];
    // The name of the operation stands above them.
    assert_eq!(entry.children()[1..], lines);

    assert_eq!(probes::check(&ENTRIES), Ok(()));
    assert_eq!(probes::recorded(), ENTRIES);
}
