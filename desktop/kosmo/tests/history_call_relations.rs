//! Call relations of the history and of the parts of a result. The two scripts that
//! use the entries of the history again, delete them and bring them back reach the
//! public entries that submit a group of jobs and deliver its result, those that reuse
//! a part of an entry, bring back its input, delete, clear and undo, the question
//! whether an entry can be reused, the list that lays out only what is in view and the
//! drawing of a formula that is only read. A script that only types reaches none of
//! those that use an entry.
//!
//! The script that puts parts of results into a new line reaches both questions to the
//! layout of a formula: which boxes a part has, and which part is at a point. The
//! scripts before it ask neither.
//!
//! No script asks for a second column of an entry, such as an approximation,
//! because the calculator has no command for it yet.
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

/// The public entries that show the history, by their probes, and those behind a
/// submission.
const SHOWN: [&str; 6] = [
    "kosmo-jobs::submit_group",
    "kosmo-math-controls::math_view",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::prepare",
    "kosmo-ui::scroll_list",
];

/// The public entries that use an entry of the history, by their probes.
const USED: [&str; 6] = [
    "kosmo-scratchpad::can_reuse",
    "kosmo-scratchpad::clear_history",
    "kosmo-scratchpad::delete_entry",
    "kosmo-scratchpad::recall",
    "kosmo-scratchpad::reuse",
    "kosmo-scratchpad::undo",
];

/// The public entries that find the parts of a result, by their probes.
const READ: [&str; 2] = [
    "kosmo-math-layout::boxes_of",
    "kosmo-math-layout::origin_at",
];

#[test]
fn the_scripts_of_the_history_and_of_the_result_reach_their_public_entries() {
    execute("type 1\n");
    let recorded = probes::recorded();
    assert!(
        USED.iter().all(|entry| !recorded.contains(entry)),
        "{recorded:?}"
    );

    for stem in ["history-reuse", "history-undo"] {
        execute(&fs::read_to_string(file("scripts", stem, "script")).unwrap());
    }
    probes::check(&[&SHOWN[..], &USED[..]].concat()).unwrap();
    let recorded = probes::recorded();
    assert!(
        READ.iter().all(|entry| !recorded.contains(entry)),
        "{recorded:?}"
    );

    execute(&fs::read_to_string(file("scripts", "result-reuse", "script")).unwrap());
    probes::check(&READ).unwrap();
}
