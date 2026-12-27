//! Results that are more than one line of an expression, end to end: roots, a
//! factorization, a value with its condition, an error with its explanation,
//! values that are drawn in two dimensions, also long ones, of which parts are
//! left out, the solutions of an inequality, a formula that is typed and edited in
//! two dimensions, the entries of the history, which are used again, deleted
//! and brought back, the parts of a result that go into a new line, the panels that
//! insert templates and functions, and a number in the notations that the user chooses.
//!
//! Each script gives its keys to a calculator that is a client of a
//! `kosmo-server-headless` process, where the context menu chooses the
//! operation. A script `tests/scripts/structured-*.script` gives the same input
//! to the line-mode terminal first. kalyx computes the results in the test for
//! both. The expected record in `tests/data/` holds what the terminal writes and,
//! at each checkpoint, what the calculator shows; the digests of the frames,
//! which alone say how a result is drawn, are beside it. Each script runs twice,
//! with the same result.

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

use shell_support::script::{Ran, execute, file};

/// The scripts, by the names of their files.
const SCRIPTS: [&str; 17] = [
    "structured-roots",
    "structured-factorization",
    "structured-condition",
    "structured-error",
    "two-dimensional-eval",
    "two-dimensional-conditions",
    "two-dimensional-root",
    "two-dimensional-error",
    "solve-inequality",
    "long-expand",
    "long-scroll",
    "two-dimensional-input",
    "history-reuse",
    "history-undo",
    "result-reuse",
    "insert-template",
    "insert-function",
    "display-settings",
];

/// Runs the script `stem` twice and compares what it gave with the expected
/// record. A failure prints what the script gave, also when there is no expected
/// record yet.
fn check(stem: &str) -> Ran {
    let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
    let ran = execute(&script);
    assert_eq!(ran, execute(&script), "the second run differs");
    let mut problem = "not the expected record".to_string();
    let mut expected = |extension: &str| {
        let path = file("data", stem, extension);
        fs::read_to_string(&path).unwrap_or_else(|error| {
            problem = format!("{}: {error}", path.display());
            String::new()
        })
    };
    let expected = Ran {
        record: expected("record"),
        pixels: expected("pixels"),
    };
    assert!(
        ran == expected,
        "{stem}: {problem}; the ignored test write_the_expected_records writes it\n{}{}",
        ran.record,
        ran.pixels
    );
    ran
}

/// The lines that `ran` recorded at the checkpoint `label`, each without the
/// word `calculator` in front.
fn shown_at<'a>(ran: &'a Ran, label: &str) -> Vec<&'a str> {
    let checkpoint = format!("checkpoint {label}");
    let after = ran.record.lines().skip_while(|line| *line != checkpoint);
    let lines: Vec<&str> = after
        .skip(1)
        .take_while(|line| !line.starts_with("checkpoint "))
        .map(|line| line.strip_prefix("calculator ").unwrap_or(line))
        .collect();
    assert!(!lines.is_empty(), "no checkpoint {label:?}");
    lines
}

/// The lines of the result that `ran` recorded at the checkpoint `label`.
fn result_at<'a>(ran: &'a Ran, label: &str) -> Vec<&'a str> {
    let shown = shown_at(ran, label).into_iter();
    shown
        .filter_map(|line| line.strip_prefix("result "))
        .collect()
}

#[test]
#[ignore = "writes the expected records of the scripts under tests/data/"]
fn write_the_expected_records() {
    for stem in SCRIPTS {
        let script = fs::read_to_string(file("scripts", stem, "script")).unwrap();
        let ran = execute(&script);
        fs::write(file("data", stem, "record"), ran.record).unwrap();
        fs::write(file("data", stem, "pixels"), ran.pixels).unwrap();
    }
}

#[test]
fn the_roots_of_a_polynomial_are_shown_with_their_multiplicities() {
    let ran = check("structured-roots");
    let result = "roots (source 5, settings 0): root(-2 + x^2, (-2, -1)); multiplicity: 1; \
                  root(-2 + x^2, (1, 2)); multiplicity: 1";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :roots x x^2-2 => {result}"),
        "calculator operation roots x".to_string(),
        format!("calculator result {result}"),
        format!("calculator entry 1 job 1: roots x x^2-2 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_factorization_is_shown_as_a_product() {
    let ran = check("structured-factorization");
    let result = "factorization (source 5, settings 0): (-1 + x)*(1 + x)";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :factor x x^2-1 => {result}"),
        "calculator operation factor x".to_string(),
        format!("calculator result {result}"),
        format!("calculator entry 1 job 1: factor x x^2-1 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_value_is_shown_with_its_condition_on_a_line_of_its_own() {
    let ran = check("structured-condition");
    let result = "function-value (source 6, settings 0): log(x)";
    let condition = "condition (source 6, settings 0): x != 0";
    for line in [
        format!("terminal {result}"),
        format!("terminal {condition}"),
        format!("terminal job 1: :fexpr log(x) => {result}"),
        format!("terminal job 1: {condition}"),
        "calculator operation fexpr".to_string(),
        format!("calculator result {result}"),
        format!("calculator result {condition}"),
        format!("calculator entry 1 job 1: fexpr log(x) => {result}"),
        format!("calculator entry 1 {condition}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn an_error_of_an_operation_is_shown_with_its_explanation() {
    let ran = check("structured-error");
    let result = "error (source 1, settings 0): OutsideDomain on the whole line";
    for line in [
        format!("terminal {result}"),
        format!("terminal job 1: :roots x 0 => {result}"),
        "calculator operation roots x".to_string(),
        format!("calculator result {result}"),
        "calculator result A function or the operation is not defined for this input".to_string(),
        format!("calculator entry 1 job 1: roots x 0 => {result}"),
    ] {
        assert!(ran.record.lines().any(|shown| shown == line), "{line}");
    }
}

#[test]
fn a_formula_stays_until_the_next_result_and_an_error_is_a_line_of_text() {
    let ran = check("two-dimensional-eval");
    assert_eq!(
        result_at(&ran, "sum"),
        ["value (source 7, settings 0): 5/6"]
    );
    assert_eq!(
        result_at(&ran, "root"),
        ["value (source 21, settings 0): sqrt(2)"]
    );
    // The line has changed since: the result is still there, and stale.
    let stale = shown_at(&ran, "stale");
    assert!(stale.contains(&"input sqrt(2)+1 cursor 3"), "{stale:?}");
    assert_eq!(
        result_at(&ran, "stale"),
        ["value (source 21, settings 0, stale): sqrt(2)"]
    );
    assert_eq!(
        result_at(&ran, "error"),
        ["error (source 30, settings 0): DivisionByZero at items 0..3"]
    );
}

#[test]
fn functions_are_shown_with_the_conditions_that_they_have() {
    let ran = check("two-dimensional-conditions");
    for label in ["quotient", "cases", "logarithms"] {
        let shown = shown_at(&ran, label);
        assert!(shown.contains(&"operation fexpr"), "{shown:?}");
    }
    // The value keeps the denominator, so kalyx gives the quotient no condition.
    let quotient = result_at(&ran, "quotient");
    let head = "function-value (source 9, settings 0): ";
    assert!(
        matches!(quotient.as_slice(), [value] if value.starts_with(head)),
        "{quotient:?}"
    );
    assert_eq!(
        result_at(&ran, "cases"),
        [
            "function-value (source 39, settings 0): piecewise(x > 0, x, -x)",
            "condition (source 39, settings 0): or(x > 0, not(x > 0))",
        ]
    );
    assert_eq!(
        result_at(&ran, "logarithms"),
        [
            "function-value (source 59, settings 0): log(x) + log(y) + log(z)",
            "condition (source 59, settings 0): and(x != 0, y != 0, z != 0)",
        ]
    );
}

/// Only keys that write the formula are pressed: the first bracket that is one
/// too many in the denominator leaves it and the root.
#[test]
fn a_root_with_a_fraction_is_typed_and_evaluated() {
    let ran = check("two-dimensional-root");
    let place = |label| shown_at(&ran, label)[1].to_owned();
    assert_eq!(
        place("denominator"),
        "input sqrt((1+2)/4) cursor 0.radicand.0.denominator.1"
    );
    assert_eq!(place("typed"), "input sqrt((1+2)/4) cursor 1");
    assert_eq!(
        result_at(&ran, "value"),
        ["value (source 13, settings 0): sqrt(3/4)"]
    );
}

#[test]
fn a_wrong_condition_is_marked_until_it_is_corrected_and_then_there_is_a_result() {
    let ran = check("two-dimensional-error");
    let marked = "marked An = cannot stand here; == compares two values";
    for (label, is_marked) in [
        ("wrong", true),
        ("found", true),
        ("removed", false),
        ("corrected", false),
        ("value", false),
    ] {
        let shown = shown_at(&ran, label);
        assert!(shown.contains(&"operation fexpr"), "{shown:?}");
        assert_eq!(shown.contains(&marked), is_marked, "{label}: {shown:?}");
        let any = shown.iter().any(|line| line.starts_with("marked "));
        assert_eq!(any, is_marked, "{label}: {shown:?}");
    }
    assert_eq!(result_at(&ran, "corrected"), ["-"]);
    assert_eq!(
        result_at(&ran, "value"),
        [
            "function-value (source 23, settings 0): piecewise(x > 0, x, -x)",
            "condition (source 23, settings 0): or(x > 0, not(x > 0))",
        ]
    );
}

#[test]
fn an_inequality_is_solved_once_its_comparison_is_there() {
    let ran = check("solve-inequality");
    let choose = shown_at(&ran, "choose");
    assert_eq!(
        choose.last(),
        Some(
            &"submenu Evaluate, Differentiate x, Find Roots in x, Factor in x, Expand in x, \
              Show Condition, [Solve Inequality in x]"
        )
    );
    // A comparison is missing behind the power. Execute moves the cursor there
    // from the start of the line, and the script asserts that it submits nothing.
    // The superscript is the second item of the line.
    for (label, cursor) in [("incomplete", 0), ("execute", 2)] {
        assert_eq!(
            shown_at(&ran, label),
            [
                "operation ineq x",
                &format!("input x^2\u{25a1} cursor {cursor}"),
                "result -",
                "history 0",
            ],
            "{label}"
        );
    }
    let result = "relation (source 21, settings 0): completeness=complete; \
                  solutions=union(Iio(1), Ioi(2)); domain=reals()";
    assert_eq!(
        shown_at(&ran, "solved"),
        [
            "operation ineq x",
            "input (x-1)*(x-2) > 0 cursor 15",
            &format!("result {result}"),
            "history 1",
            &format!("entry 1 job 1: ineq x (x-1)*(x-2) > 0 => {result}"),
        ]
    );
}

#[test]
fn a_long_expansion_is_shown_in_lines_and_opens_step_by_step() {
    let ran = check("long-expand");
    // The text has all 41 terms, whatever is left out of the formula.
    let results = ["broken", "whole"].map(|label| result_at(&ran, label));
    assert_eq!(results[0], results[1]);
    let text = results[0][0].strip_prefix("value (source 8, settings 0): ");
    assert_eq!(text.unwrap().split(" + ").count(), 41);
    let left = |label| shown_at(&ran, label).last().copied();
    assert_eq!(left("broken"), Some("left out [31 terms]"));
    assert!(left("whole").unwrap().starts_with("entry 1 job 1: "));
}

#[test]
fn a_number_that_is_wider_than_the_window_is_scrolled_to_its_end() {
    let ran = check("long-scroll");
    let digits = result_at(&ran, "end")[0].rsplit(' ').next().unwrap();
    assert_eq!(digits.len(), 170);
    let left = shown_at(&ran, "end").last().copied();
    assert_eq!(left, Some("left out [90 digits]"));
}

#[test]
fn a_formula_is_typed_and_edited_in_two_dimensions() {
    let ran = check("two-dimensional-input");
    for (label, input) in [
        ("numerator", "input (1/2\u{25a1} cursor 1.numerator.1"),
        ("selected", "input (1/2\u{25a1} cursor 1.denominator.0"),
        ("undone", "input (1/2\u{25a1} cursor 1.denominator.1"),
        ("result", "input (1/2)^2+1/3 cursor 5.denominator.1"),
    ] {
        let shown = shown_at(&ran, label);
        assert!(shown.contains(&input), "{label}: {shown:?}");
    }
    // The three steps that were undone are three versions more, and the one that
    // was done again is another.
    assert_eq!(
        result_at(&ran, "result"),
        ["value (source 17, settings 0): 7/12"]
    );
}

#[test]
fn a_result_and_a_calculation_of_the_history_are_used_again() {
    let ran = check("history-reuse");
    // The oldest entry is the lowest one. Its value goes behind the product sign as
    // one fraction, which has brackets in the text of the line, and then the
    // calculation of the derivative takes the whole line.
    for (label, shown) in [
        ("oldest", ["operation eval", "input 2*\u{25a1} cursor 2"]),
        ("reused", ["operation eval", "input 2*(1/2) cursor 3"]),
        ("recalled", ["operation diff x", "input x^3 cursor 2"]),
    ] {
        assert_eq!(shown_at(&ran, label)[..2], shown, "{label}");
    }
    assert_eq!(shown_at(&ran, "oldest").last(), Some(&"selected 3"));
    for label in ["reused", "recalled"] {
        let last = shown_at(&ran, label).last().copied().unwrap();
        assert!(!last.starts_with("selected"), "{label}: {last}");
    }
    let values = ["changed", "submitted-again"].map(|label| result_at(&ran, label)[0]);
    assert!(values[0].ends_with(": 1/2"), "{values:?}");
    assert!(values[1].ends_with(": 3*x^2"), "{values:?}");
    let entries = shown_at(&ran, "submitted-again");
    assert!(entries.contains(&"history 5"), "{entries:?}");
}

#[test]
fn a_cleared_history_and_a_deleted_entry_come_back() {
    let ran = check("history-undo");
    let two = shown_at(&ran, "two");
    let entries = |label| {
        let shown = shown_at(&ran, label).into_iter();
        shown
            .skip_while(|line| !line.starts_with("history "))
            .collect::<Vec<_>>()
    };
    assert_eq!(entries("cleared"), ["history 0"]);
    assert_eq!(entries("two").len(), 3);
    // The menu of the entry is open, and the entry stays selected.
    assert_eq!(entries("menu").last(), Some(&"selected 2"));
    // The older of the two is deleted, and the other one is selected.
    let left = entries("deleted");
    assert_eq!((left[0], left.len()), ("history 1", 3), "{left:?}");
    assert_eq!(left[1], entries("two")[1]);
    assert_eq!(left[2], "selected 1");
    // Neither changes the line or the result.
    for label in ["cleared", "menu", "deleted"] {
        assert_eq!(shown_at(&ran, label)[..3], two[..3], "{label}");
    }
}

#[test]
fn a_part_of_a_result_goes_into_a_new_line_that_is_evaluated() {
    let ran = check("result-reuse");
    let input = |label| {
        let shown = shown_at(&ran, label).into_iter();
        let mut lines = shown.filter_map(|line| line.strip_prefix("input "));
        lines.next().unwrap()
    };
    let selected = |label| {
        let last = shown_at(&ran, label).last().copied().unwrap();
        last.strip_prefix("selected value ")
    };
    for (label, part) in [
        ("value", None),
        ("whole", Some("5/6")),
        ("denominator", Some("6")),
        // The menu is for the selected part.
        ("menu", Some("6")),
        ("left", None),
        ("reused", None),
        ("stale", Some("(1 + x)")),
        ("in-brackets", None),
    ] {
        assert_eq!(selected(label), part, "{label}");
    }
    for (label, line) in [
        ("left", "1/2+1/3 cursor 2.denominator.1"),
        ("reused", "1/6 cursor 0.denominator.1"),
        ("stale", "2*\u{25a1} cursor 2"),
        ("in-brackets", "2*(1 + x) cursor 9"),
        ("undone", "2*\u{25a1} cursor 2"),
        ("expanded", "2*(1 + x) cursor 9"),
    ] {
        assert_eq!(input(label), line, "{label}");
    }
    for (label, value) in [
        ("denominator", "5/6"),
        ("submitted", "1/6"),
        ("power", "(1 + x)^(-1)"),
        ("expanded", "2 + 2*x"),
    ] {
        let result = result_at(&ran, label)[0];
        assert!(!result.contains("stale") && result.ends_with(&format!(": {value}")));
    }
    for label in ["reused", "stale", "in-brackets"] {
        assert!(result_at(&ran, label)[0].contains(", stale)"), "{label}");
    }
    // The entries stay as they were.
    let entries = |label| {
        let shown = shown_at(&ran, label).into_iter();
        shown
            .filter(|line| line.starts_with("entry "))
            .collect::<Vec<_>>()
    };
    assert_eq!(entries("value"), entries("reused"));
    assert_eq!(entries("power"), entries("in-brackets"));
}

#[test]
fn a_template_that_is_chosen_from_its_panel_goes_into_the_line() {
    let ran = check("insert-template");
    for (label, panel) in [
        ("opened", "panel \"\" matches=6 selected=Fraction"),
        ("moved", "panel \"\" matches=6 selected=Square root"),
        ("found", "panel \"frac\" matches=1 selected=Fraction"),
    ] {
        assert_eq!(shown_at(&ran, label).last(), Some(&panel), "{label}");
    }
    for (label, input) in [
        ("closed", "input \u{25a1} cursor 0"),
        ("inserted", "input \u{25a1}/\u{25a1} cursor 0.numerator.0"),
        ("filled", "input 1/3 cursor 1"),
        ("raised", "input (1/3)^\u{25a1} cursor 1.exponent.0"),
    ] {
        let shown = shown_at(&ran, label);
        assert!(shown.contains(&input), "{label}: {shown:?}");
        let last = shown.last().copied().unwrap();
        assert!(!last.starts_with("panel"), "{label}: {last}");
    }
    let result = result_at(&ran, "submitted")[0];
    assert!(result.ends_with(": 1/9"), "{result}");
}

#[test]
fn a_function_and_an_operation_are_chosen_from_their_panel() {
    let ran = check("insert-function");
    let refused =
        "panel \"simplify\" matches=1 selected=simplify <input> (It runs only in the terminal)";
    for (label, panel) in [
        ("opened", "panel \"\" matches=83 selected=sin(z)"),
        ("found", "panel \"logarithm\" matches=1 selected=log(z)"),
        ("refused", refused),
    ] {
        let last = shown_at(&ran, label).last().copied().unwrap();
        assert!(last.starts_with(panel), "{label}: {last}");
    }
    let shown = shown_at(&ran, "inserted");
    assert!(shown.contains(&"input log(\u{25a1}) cursor 4"), "{shown:?}");
    // The line stays as it is when an operation is chosen, and the calculator
    // submits it with that operation.
    let shown = shown_at(&ran, "submitted");
    assert_eq!(shown[..2], ["operation fexpr", "input log(x) cursor 5"]);
    let result = result_at(&ran, "submitted");
    assert!(result[0].ends_with(": log(x)"), "{result:?}");
    assert!(result[1].ends_with(": x != 0"), "{result:?}");
}

/// The menu chooses six digits and the fraction again, and a key the next notation.
/// A rounded number says that it is one, in the result and in the history.
#[test]
fn a_third_is_shown_with_six_digits_in_scientific_notation_and_as_a_fraction() {
    let ran = check("display-settings");
    for (label, display, value) in [
        ("exact", None, "1/3"),
        (
            "digits",
            Some("display decimal 6"),
            "approximately 0.333333",
        ),
        (
            "scientific",
            Some("display scientific 6"),
            "approximately 3.33333*10^(-1)",
        ),
        ("fraction", Some("display fraction 6"), "1/3"),
    ] {
        let value = format!("value (source 3, settings 0): {value}");
        let entry = format!("entry 1 job 1: eval 1/3 => {value}");
        let shown = shown_at(&ran, label);
        assert_eq!(result_at(&ran, label), [value.as_str()], "{label}");
        assert!(shown.contains(&entry.as_str()), "{label}: {shown:?}");
        let settings = shown.iter().find(|line| line.starts_with("display "));
        assert_eq!(settings.copied(), display, "{label}");
    }
}
