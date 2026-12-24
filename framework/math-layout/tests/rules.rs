//! The table of rules in `docs/architecture.md` and the unit tests that are
//! named after them.

use std::fs;
use std::path::Path;

/// The rules that no unit test is named after yet: two about brackets and
/// roots, which the engine does not set, two about signs and accents that no
/// formula has, and one about long lines, which it does not break.
const UNTESTED: [&str; 5] = [
    "delimiter_size",
    "large_operator_axis",
    "radical_excess",
    "accent_placement",
    "line_breaking",
];

#[test]
fn each_rule_of_the_page_has_a_unit_test_with_its_name() {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/architecture.md");
    let page = fs::read_to_string(page).unwrap();
    let table = page
        .split_once("| Rule | What kosmo does |\n| --- | --- |\n")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(table, _)| table)
        .unwrap();
    let rules: Vec<&str> = table
        .lines()
        .filter_map(|line| line.split('`').nth(1))
        .collect();
    assert_eq!(rules.len(), 14);
    let tests = include_str!("../src/tests/rules.rs");
    let untested: Vec<&str> = rules
        .into_iter()
        .filter(|rule| !tests.contains(&format!("#[test]\nfn {rule}() {{")))
        .collect();
    assert_eq!(untested, UNTESTED);
}
