use kosmo_math_model::{EditBuffer, HoleKind, InvalidKind};

use super::*;

fn snapshot(text: &str) -> Snapshot {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(text).unwrap();
    buffer.snapshot()
}

#[test]
fn numbers_with_a_point_at_either_end_are_normalized() {
    for (line, text) in [
        (".5", "0.5"),
        ("1.", "1"),
        ("1.5", "1.5"),
        ("12", "12"),
        ("0.25", "0.25"),
        ("-.5^2.", "-0.5^2"),
        ("rootn(.5,2.)", "rootn(0.5,2)"),
    ] {
        assert_eq!(convert(&snapshot(line)), Ok(text.to_string()), "{line}");
    }
}

#[test]
fn everything_but_numbers_is_written_as_typed() {
    for line in [
        "  x_1 +  y2 ",
        "f (x)*pi-i^undefined",
        "--2",
        "(1+2)*3",
        "Pi*e*diff",
        "rootn( 8 ,3)",
        "piecewise(and(x>=0, x != 1), x, -x)",
        "derivative(sin(x), x, 2)",
        "substitute(x+y, x = 1, y=2)",
    ] {
        assert_eq!(convert(&snapshot(line)), Ok(line.to_string()), "{line}");
    }
}

#[test]
fn incomplete_lines_give_their_holes_and_no_text() {
    let line = snapshot("1/");
    let holes = match line.completeness() {
        Completeness::Incomplete(holes) => holes,
        other => panic!("{other:?}"),
    };
    assert_eq!(holes[0].kind, HoleKind::MissingOperand);
    assert_eq!(convert(&line), Err(NotConverted::Incomplete(holes)));
    assert_eq!(
        convert(&snapshot("")).map_err(|error| error.to_string()),
        Err("the line is incomplete: it has a hole at position 0".to_string())
    );
    assert_eq!(
        convert(&snapshot("+")).map_err(|error| error.to_string()),
        Err("the line is incomplete: it has 2 holes".to_string())
    );
}

#[test]
fn invalid_lines_give_their_invalid_part_and_no_text() {
    for (line, kind, range) in [
        ("1.2.3", InvalidKind::MalformedNumber, 0..5),
        ("1)", InvalidKind::SurplusRightBracket, 1..2),
        ("x+.", InvalidKind::MalformedNumber, 2..3),
        ("x > 0", InvalidKind::MisplacedCondition, 2..3),
        ("sin(x, y)", InvalidKind::SurplusComma, 5..6),
    ] {
        match convert(&snapshot(line)) {
            Err(NotConverted::Invalid(invalid)) => {
                assert_eq!(
                    (invalid.kind, invalid.fragment.range()),
                    (kind, range),
                    "{line}"
                );
            }
            other => panic!("{line}: {other:?}"),
        }
    }
    assert_eq!(
        convert(&snapshot("1)")).map_err(|error| error.to_string()),
        Err("the line is invalid at items 1..2".to_string())
    );
}

#[test]
fn templates_are_written_with_brackets_where_they_need_them() {
    for (line, text) in [
        ("1/2 + 1/3", "1/2 + 1/3"),
        ("2*(1/3)", "2*(1/3)"),
        ("(x+1)/.5", "(x+1)/0.5"),
        ("(1/2)^x", "(1/2)^x"),
        ("x^(y^2)", "x^(y^2)"),
        ("(x^y)^2.", "(x^y)^2"),
        ("rootn(x^2/3, 1/4)", "rootn(x^2/3, 1/4)"),
    ] {
        let line = Snapshot::read_templates(line, Start::Input)
            .unwrap()
            .unwrap();
        let converted = convert(&line).unwrap();
        assert_eq!(converted, text);
        assert!(!converted.contains('\u{fffd}'));
    }
}
