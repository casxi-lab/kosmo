//! Call relations of a formula that is typed in two dimensions: the script that
//! types, edits and evaluates one reaches the editing structure, its operation
//! tree and its presentation tree, the layout of formulas and the questions
//! about the cursor, the lines above and below it and the selection, the math
//! font and the measured leaf. The step of the script before the first key
//! reaches none of the questions about a selection or a line.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes, which only the command line turns on, as
// `--features call-probes,test-hooks`; without them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod shell_support;

use std::fs;

use kosmo_sdk::kosmo_testkit::probes;
use shell_support::script::{execute, file};

/// The public entries that show and edit a formula, by their probes.
const ENTRIES: [&str; 9] = [
    "kosmo-math-layout::caret",
    "kosmo-math-layout::layout",
    "kosmo-math-layout::selection",
    "kosmo-math-layout::vertical",
    "kosmo-math-model::edit",
    "kosmo-math-model::of_structure",
    "kosmo-math-model::parse",
    "kosmo-text::math",
    "kosmo-ui::measured_leaf",
];

#[test]
fn a_formula_typed_in_two_dimensions_reaches_the_engine_and_its_questions() {
    // Without a key up or down and without a selection neither is asked for.
    execute("type 1\n");
    let recorded = probes::recorded();
    for entry in ENTRIES {
        let only_asked = ["selection", "vertical"]
            .iter()
            .any(|end| entry.ends_with(end));
        assert_eq!(
            recorded.contains(&entry),
            !only_asked,
            "{entry}: {recorded:?}"
        );
    }

    // The calculator asks about the argument at the cursor for each of its views, and
    // typing opens no panel and inserts nothing from one.
    for (entry, is_reached) in [
        ("kosmo-math-controls::argument_hint", true),
        ("kosmo-math-controls::insert_panel", false),
        ("kosmo-math-model::insert", false),
    ] {
        let found = recorded.contains(&entry);
        assert_eq!(found, is_reached, "{entry}: {recorded:?}");
    }

    let script = fs::read_to_string(file("scripts", "two-dimensional-input", "script")).unwrap();
    execute(&script);
    probes::check(&ENTRIES).unwrap();
}
