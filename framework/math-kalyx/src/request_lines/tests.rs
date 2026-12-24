use kosmo_math_model::{EditBuffer, Fragment, HoleKind, InvalidKind, Position};

use super::*;
use crate::read_output_line;

fn line(text: &str) -> Snapshot {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(text).unwrap();
    buffer.snapshot()
}

/// The lines of a substitution in `input` with `bindings`.
fn substitution(input: &str, bindings: &[&str]) -> RequestLines {
    bindings
        .iter()
        .fold(RequestLines::new(line(input)), |lines, binding| {
            lines.with_operand(OperandRole::Binding, line(binding))
        })
}

#[test]
fn each_line_is_converted_from_the_start_symbol_of_its_role() {
    let request = substitution(".5*x+y", &["x = 1.", " y=x^2"])
        .request(Operation::Subs, "")
        .unwrap();
    assert_eq!(request.input(), "0.5*x+y");
    assert_eq!(
        request.operands(),
        [
            Operand::new("binding", "x = 1"),
            Operand::new("binding", " y=x^2")
        ]
    );
    let point = RequestLines::new(line("x^2")).with_operand(OperandRole::Point, line("1/2"));
    assert_eq!(point.operands(), [(OperandRole::Point, line("1/2"))]);
    let request = point.request(Operation::At, "x").unwrap();
    assert_eq!(request.variable(), "x");
    assert_eq!(request.operands(), [Operand::new("point", "1/2")]);
}

#[test]
fn the_input_is_read_from_the_start_symbol_of_its_operation() {
    let operations = [
        Operation::Eval,
        Operation::Expand,
        Operation::Diff,
        Operation::Simplify,
        Operation::Subs,
        Operation::At,
        Operation::Roots,
        Operation::Factor,
        Operation::Fexpr,
        Operation::Ask,
        Operation::Refine,
    ];
    for operation in operations {
        assert_eq!(input_start(operation), Start::Input, "{operation:?}");
    }
    assert_eq!(input_start(Operation::Ineq), Start::Condition);

    let request = |text: &str, operation| RequestLines::new(line(text)).request(operation, "x");
    let condition = "and(x>.5, not(x == 1))";
    assert_eq!(
        request(condition, Operation::Ineq),
        Ok(Request::new(
            Operation::Ineq,
            "x",
            "and(x>0.5, not(x == 1))"
        ))
    );
    // A condition is no value, and a value no condition.
    let refused = request("x > 0", Operation::Roots).unwrap_err();
    let NotConverted::Invalid(invalid) = &refused.reason else {
        panic!("{refused:?}");
    };
    assert_eq!(
        (refused.operand, invalid.kind, invalid.fragment.range()),
        (0, InvalidKind::MisplacedCondition, 2..3)
    );
    let refused = request("x^2", Operation::Ineq).unwrap_err();
    let NotConverted::Incomplete(holes) = &refused.reason else {
        panic!("{refused:?}");
    };
    assert_eq!(
        (refused.operand, holes[0].kind, holes[0].position.index),
        (0, HoleKind::MissingRelation, 3)
    );
}

#[test]
fn a_property_and_a_width_are_operands_that_are_read_as_values() {
    for (operation, role, name, typed, text) in [
        (
            Operation::Ask,
            OperandRole::Property,
            "property",
            " positive",
            " positive",
        ),
        (Operation::Refine, OperandRole::Width, "width", ".5", "0.5"),
    ] {
        let lines = RequestLines::new(line("x+1")).with_operand(role, line(typed));
        let request = lines.request(operation, "x").unwrap();
        assert_eq!(request.operands(), [Operand::new(name, text)]);
        let missing = RequestLines::new(line("x+1"))
            .with_operand(role, line(" "))
            .request(operation, "x");
        assert_eq!(missing.unwrap_err().operand, 1);
    }
}

#[test]
fn lines_without_operands_give_the_request_of_the_input() {
    for operation in [Operation::Eval, Operation::Diff, Operation::Simplify] {
        assert_eq!(
            RequestLines::new(line("x^2.+1")).request(operation, "x"),
            Ok(Request::new(operation, "x", "x^2+1"))
        );
    }
}

#[test]
fn the_first_line_that_is_not_complete_is_named_by_its_operand() {
    let not_converted = |lines: RequestLines| lines.request(Operation::Subs, "").unwrap_err();
    let missing = not_converted(substitution("x+", &["x ="]));
    assert_eq!(missing.operand, 0);
    assert_eq!(
        missing.to_string(),
        "input: the line is incomplete: it has a hole at position 2"
    );
    let missing = not_converted(substitution("x+1", &["x = 1", "y ="]));
    let NotConverted::Incomplete(holes) = &missing.reason else {
        panic!("{missing:?}");
    };
    assert_eq!(
        (missing.operand, holes[0].kind, holes[0].position.index),
        (2, HoleKind::MissingOperand, 3)
    );
    assert_eq!(
        missing.to_string(),
        "operand 2: the line is incomplete: it has a hole at position 3"
    );
    // A binding is no point, and a value no binding.
    let binding = RequestLines::new(line("x"))
        .with_operand(OperandRole::Point, line("x = 1"))
        .request(Operation::At, "x")
        .unwrap_err();
    let NotConverted::Invalid(invalid) = &binding.reason else {
        panic!("{binding:?}");
    };
    assert_eq!(
        (binding.operand, invalid.kind, invalid.fragment.range()),
        (1, InvalidKind::MisplacedEquals, 2..3)
    );
    assert_eq!(not_converted(substitution("x", &["1"])).operand, 1);
}

#[test]
fn a_span_maps_into_the_line_of_its_operand() {
    let lines = substitution(".5+x/0", &["x = 1./0", " y = 2 "]);
    let fragment = |operand: usize, range| {
        let block = lines.line(operand).unwrap().root();
        Ok(Place::Fragment(Fragment::new(block, range).unwrap()))
    };
    let position = |operand: usize, index| {
        let block = lines.line(operand).unwrap().root();
        Ok(Place::Position(Position { block, index }))
    };
    let map_span = |operand, span| lines.map_span(Operation::Subs, operand, span);
    // In the input `0.5+x/0`, and in the operands `x = 1/0` and ` y = 2 `.
    assert_eq!(map_span(0, Some(4..7)), fragment(0, 3..6));
    assert_eq!(map_span(1, Some(4..7)), fragment(1, 4..8));
    assert_eq!(map_span(2, Some(5..6)), fragment(2, 5..6));
    // A space, the ends of two lines and a whole line.
    assert_eq!(map_span(2, Some(4..5)), fragment(2, 4..5));
    assert_eq!(map_span(0, Some(7..7)), position(0, 6));
    assert_eq!(map_span(1, Some(7..7)), position(1, 8));
    assert_eq!(map_span(2, None), Ok(Place::Line));
}

#[test]
fn a_place_outside_the_request_is_refused() {
    let lines = substitution("x+y", &["x = 1"]);
    let outside = lines.map_span(Operation::Subs, 2, Some(0..1)).unwrap_err();
    assert_eq!(
        outside,
        OutsideRequest::Operand {
            operand: 2,
            operands: 1
        }
    );
    assert_eq!(
        outside.to_string(),
        "there is no operand 2: the request has 1 beside its input"
    );
    assert!(lines.line(2).is_none());
    // The span fits the operand, but not the input.
    assert!(lines.map_span(Operation::Subs, 1, Some(4..5)).is_ok());
    let outside = lines.map_span(Operation::Subs, 0, Some(4..5)).unwrap_err();
    assert_eq!(
        outside,
        OutsideRequest::Span(SpanOutside { span: 4..5, len: 3 })
    );
    assert_eq!(
        outside.to_string(),
        SpanOutside { span: 4..5, len: 3 }.to_string()
    );
}

#[test]
fn an_error_line_is_read_against_the_line_of_its_operand() {
    let lines = substitution("x+y", &["x = 1", " y = .5/0"]);
    let versions = Versions::default();
    let read = |span: &str, location: &str| {
        let line =
            format!("error-at\t0\t0\t0\tDivisionByZero\t{span}\t-\t-\t-\t-\tzero\t{location}\n");
        lines
            .read_output_line(Operation::Subs, line.as_bytes(), versions)
            .content
    };
    let placed = |content: Content| match content {
        Content::ErrorAt { place, .. } => place,
        other => panic!("{other:?}"),
    };
    let block = lines.line(2).unwrap().root();
    let division = Place::Fragment(Fragment::new(block, 5..9).unwrap());
    // The text is ` y = 0.5/0`.
    assert_eq!(placed(read("5..10", "2")), TextPlace::OperandLine(division));
    assert_eq!(
        placed(read("5..10", "2>ineq#0")),
        TextPlace::OperandLine(division)
    );
    assert_eq!(placed(read("-", "1")), TextPlace::OperandLine(Place::Line));
    // The second operand of a calculation inside the request can be any text.
    for location in ["0>ineq#1", "2>ineq#1"] {
        let place = placed(read("0..1", location));
        assert_eq!(place, TextPlace::Operand(Some(0..1)), "{location}");
    }
    assert_eq!(
        read("0..11", "2"),
        Content::Unreadable(Unreadable::SpanOutside {
            span: 0..11,
            len: 10
        })
    );
    let malformed = Content::Unreadable(Unreadable::Malformed);
    assert_eq!(read("3..1", "2"), malformed);
    for location in ["3", "3>ineq#0", "3>ineq#1", "18446744073709551615"] {
        assert_eq!(read("0..1", location), malformed, "{location}");
    }
    // An error in the input is read as for a single line.
    let input = b"error\t0\t0\t0\tUnknownSymbol\t0..1\t-\t-\t-\t-\tfree\n";
    assert_eq!(
        lines.read_output_line(Operation::Subs, input, versions),
        read_output_line(input, versions, lines.input())
    );
}

/// The line of a condition that starts with a fraction, `true` over 2, and
/// goes on with `rest`. Read as a condition it has a pair of brackets more in its
/// text: at its start `true` would be the whole condition.
fn condition(rest: &str) -> RequestLines {
    let mut line = EditBuffer::new();
    line.insert_text("true").unwrap();
    line.type_char('/').unwrap();
    line.insert_text("2").unwrap();
    line.move_right();
    line.insert_text(rest).unwrap();
    RequestLines::new(line.snapshot())
}

#[test]
fn a_span_of_the_input_is_one_of_the_text_that_its_operation_reads() {
    for (operation, rest, text, span, items) in [
        // Without the brackets the first span would end past the text and the
        // second lie on other items.
        (Operation::Ineq, " > 1/0", "(true/2) > 1/0", 11..14, 4..7),
        (
            Operation::Ineq,
            " > 1/0 + x",
            "(true/2) > 1/0 + x",
            11..14,
            4..7,
        ),
        (Operation::Eval, "+1/0", "true/2+1/0", 7..10, 2..5),
    ] {
        let lines = condition(rest);
        let request = lines.request(operation, "x").unwrap();
        assert_eq!(request.input(), text);
        let division = Fragment::new(lines.input().root(), items).unwrap();
        let division = Place::Fragment(division);
        assert_eq!(
            lines.map_span(operation, 0, Some(span.clone())),
            Ok(division)
        );
        let fields = format!("{}..{}\t-\t-\t-\t-\tzero", span.start, span.end);
        for line in [
            format!("error\t0\t0\t0\tDivisionByZero\t{fields}\n"),
            format!("error-at\t0\t0\t0\tDivisionByZero\t{fields}\t0>ineq#0\n"),
        ] {
            let item = lines.read_output_line(operation, line.as_bytes(), Versions::default());
            let place = match item.content {
                Content::Error { place, .. } => TextPlace::Input(place),
                Content::ErrorAt { place, .. } => place,
                other => panic!("{other:?}"),
            };
            assert_eq!(place, TextPlace::Input(division), "{line}");
        }
    }
}
