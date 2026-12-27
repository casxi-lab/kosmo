//! Call relations of the panels that insert templates and functions, and of the
//! line about the argument at the cursor: the two scripts that open a panel reach
//! the public entries that show the panel, insert into the line and say which
//! argument is written. A script that only types reaches no panel and inserts
//! nothing, but the calculator asks about the argument for each of its views.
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

/// The public entry that says which argument is written, by its probe.
const HINT: &str = "kosmo-math-controls::argument_hint";

/// The public entries that show a panel and insert what is chosen there, by their
/// probes.
const INSERTED: [&str; 2] = [
    "kosmo-math-controls::insert_panel",
    "kosmo-math-model::insert",
];

#[test]
fn the_scripts_of_the_panels_reach_their_public_entries() {
    execute("type 1\n");
    let recorded = probes::recorded();
    assert!(recorded.contains(&HINT), "{recorded:?}");
    for entry in INSERTED {
        assert!(!recorded.contains(&entry), "{entry}: {recorded:?}");
    }

    for stem in ["insert-template", "insert-function"] {
        execute(&fs::read_to_string(file("scripts", stem, "script")).unwrap());
    }
    probes::check(&[&[HINT][..], &INSERTED[..]].concat()).unwrap();
}
