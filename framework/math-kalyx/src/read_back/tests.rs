use kosmo_math_model::{HoleKind, InvalidKind, Item, MAX_INSERT_BYTES, MAX_PARSE_DEPTH};

use super::*;
use crate::convert;

fn text(snapshot: &Snapshot) -> String {
    snapshot
        .items()
        .iter()
        .map(|item| match item {
            Item::Char(c) => *c,
            other => panic!("{other:?} is no character"),
        })
        .collect()
}

#[test]
fn display_text_reads_back_into_a_complete_line() {
    // Display forms of kalyx 0.2.0: fractions, a constant first, negative
    // exponents and bases in brackets, a witness monomial, named constants
    // with a call, and calls with several arguments.
    for display in [
        "-3/4 + x - 1/2*y",
        "1/2*x^(-1)*y^(-1)",
        "(x + y)^(-2)",
        "-z*(x + y)",
        "5 + 0*x^(-1)",
        "340282366920938463463374607431768211456",
        "-2*i + sin(1) + pi^(-1)",
        "rootn(2, 3)",
        "piecewise(x > 0, x, -x)",
    ] {
        let snapshot = read_back(display).unwrap();
        assert_eq!(text(&snapshot), display);
        assert_eq!(snapshot.completeness(), Completeness::Complete);
        assert_eq!(snapshot.version().get(), 1, "one insertion");
        assert_eq!(convert(&snapshot), Ok(display.to_string()));
    }
}

#[test]
fn text_longer_than_one_insertion_is_not_reusable() {
    let longest = "1".repeat(MAX_INSERT_BYTES);
    assert!(read_back(&longest).is_ok());
    let longer = "1".repeat(MAX_INSERT_BYTES + 1);
    let reason = read_back(&longer).unwrap_err();
    assert_eq!(reason, NotReusable::Rejected(Rejected::InsertTooLong));
    assert_eq!(
        reason.to_string(),
        "the value cannot be reused: an insertion holds at most 4096 bytes"
    );
}

#[test]
fn text_that_the_editing_structure_rejects_is_not_reusable() {
    // Some kinds of value have characters that no line holds.
    assert_eq!(
        read_back("quotient: -1 + t; remainder: 1"),
        Err(NotReusable::Rejected(Rejected::Character(':')))
    );
    let deep = format!(
        "{}1{}",
        "(".repeat(MAX_PARSE_DEPTH + 1),
        ")".repeat(MAX_PARSE_DEPTH + 1)
    );
    assert_eq!(
        read_back(&deep),
        Err(NotReusable::Rejected(Rejected::TooDeep))
    );
}

#[test]
fn text_that_is_not_a_complete_line_is_not_reusable() {
    match read_back("1 +") {
        Err(NotReusable::NotComplete(NotConverted::Incomplete(holes))) => {
            assert_eq!(holes.len(), 1);
            assert_eq!(
                (holes[0].kind, holes[0].position.index),
                (HoleKind::MissingOperand, 3)
            );
        }
        other => panic!("{other:?}"),
    }
    match read_back("1)") {
        Err(NotReusable::NotComplete(NotConverted::Invalid(invalid))) => {
            assert_eq!(invalid.kind, InvalidKind::SurplusRightBracket);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        read_back("").map_err(|reason| reason.to_string()),
        Err(
            "the value cannot be reused: the line is incomplete: it has a hole at position 0"
                .to_string()
        )
    );
}

#[test]
fn the_text_of_a_value_is_read_from_the_start_symbol_of_its_kind_only() {
    // Each of these is a complete line of input, where the name of a set is
    // that of an unknown function, and no value of the kind.
    for (kind, text) in [
        (ValueKind::RealSet, "1/2"),
        (ValueKind::RealSet, "Icc(0)"),
        (ValueKind::NumberField, "sin(x)"),
        (ValueKind::NumberField, "Iio(0)"),
        (ValueKind::FieldElement, "field_element(x, a)"),
        (ValueKind::FieldElement, "field(-2 + x^2, 1)"),
    ] {
        assert!(read_back(text).is_ok(), "{text}");
        let reason = read_back_as(kind, text).unwrap_err();
        assert!(
            matches!(reason, NotReusable::NotComplete(_)),
            "{text}: {reason}"
        );
    }
}
