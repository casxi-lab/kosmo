//! Error spans map back to the line. Each line is built through editing
//! operations and converted; kalyx 0.2.0 evaluates the text as
//! `kalyx eval TEXT` does, its error line is the one listed, and the span
//! of that line maps to the listed items, position or whole line. Lines
//! that are not complete are never converted: for the syntax errors, the
//! line itself is given to kalyx and its span is mapped the same way. The
//! error line of a request with operands says in which of its texts the
//! error lies, and the span maps back into the line of that text.

mod support;

use std::ops::Range;

use kosmo_jobs::{Operand, Operation, Request};
use kosmo_math_kalyx::{NotConverted, OperandRole, Place, RequestLines, convert, map_span};
use kosmo_math_model::display::{Content, TextPlace};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Completeness, EditBuffer, Fragment, HoleKind, InvalidKind, Position};
use support::jobs::KalyxJobs;
use support::{Checked, eval_line, line, span_field, text};

/// Where an error is expected to lie in the root block.
#[derive(Debug, Clone)]
enum Expected {
    Line,
    Items(Range<usize>),
    At(usize),
}

/// An error case: the line, the text that conversion writes, or `None` for
/// a line that is not complete, the error line of kalyx 0.2.0 and where
/// the error lies.
struct Case<'a> {
    line: &'a str,
    text: Option<&'a str>,
    error_line: &'a str,
    expected: Expected,
}

/// Checks `case` on the line of `buffer` and returns the place to which the
/// span of the error line maps.
fn check(buffer: &EditBuffer, case: &Case) -> Checked<Place> {
    let line = case.line;
    assert_eq!(text(buffer.items()), line);
    let snapshot = buffer.snapshot();
    let converted = convert(&snapshot);
    let source = match case.text {
        Some(expected) => {
            assert_eq!(snapshot.completeness(), Completeness::Complete, "{line}");
            assert_eq!(converted.as_deref(), Ok(expected), "{line}");
            expected
        }
        None => {
            assert!(converted.is_err(), "{line}: {converted:?}");
            line
        }
    };
    let error_line = eval_line(source)?;
    assert_eq!(error_line, case.error_line, "{line}");
    let place = map_span(&snapshot, span_field(&error_line)?)?;
    let root = snapshot.root();
    let expected = match case.expected.clone() {
        Expected::Line => Place::Line,
        Expected::Items(range) => {
            Place::Fragment(Fragment::new(root, range).ok_or("a forward range")?)
        }
        Expected::At(index) => Place::Position(Position { block: root, index }),
    };
    assert_eq!(place, expected, "{line}");
    Ok(place)
}

/// Checks each case on its line typed as one insertion.
fn check_typed(cases: &[Case]) -> Checked {
    for case in cases {
        check(&line(case.line)?, case)?;
    }
    Ok(())
}

const DIVISION_BY_ZERO: &str = "\t-\t-\t-\t-\tdivision by zero";
const NOT_AN_INTEGER: &str = "\t-\t-\t-\t-\tan exponent is an integer constant";

#[test]
fn a_division_by_zero_maps_to_the_chain_up_to_the_divisor() -> Checked {
    let lines = [
        format!("error\t0\t0\t0\tDivisionByZero\t3..6{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tDivisionByZero\t0..9{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tDivisionByZero\t0..4{DIVISION_BY_ZERO}"),
    ];
    check_typed(&[
        // The division inside the brackets, without them.
        Case {
            line: "0*(1/0)",
            text: Some("0*(1/0)"),
            error_line: &lines[0],
            expected: Expected::Items(3..6),
        },
        // The chain from its first operand to the divisor and its brackets,
        // not the divisor alone.
        Case {
            line: "a*b/(x-x)*c",
            text: Some("a*b/(x-x)*c"),
            error_line: &lines[1],
            expected: Expected::Items(0..9),
        },
        // A chain whose first operand is a unary minus starts at the minus.
        Case {
            line: "-1/0",
            text: Some("-1/0"),
            error_line: &lines[2],
            expected: Expected::Items(0..4),
        },
    ])
}

#[test]
fn an_exponent_that_is_not_an_integer_maps_to_the_exponent() -> Checked {
    check_typed(&[Case {
        line: "2^(1/2)",
        text: Some("2^(1/2)"),
        error_line: &format!("error\t0\t0\t0\tNonIntegerExponent\t2..7{NOT_AN_INTEGER}"),
        expected: Expected::Items(2..7),
    }])
}

#[test]
fn reserved_names_and_calls_map_to_their_writing() -> Checked {
    check_typed(&[
        Case {
            line: "1+undefined",
            text: Some("1+undefined"),
            error_line: "error\t0\t0\t0\tOutsideDomain\t2..11\t-\t-\t-\t-\t`undefined` has no value",
            expected: Expected::Items(2..11),
        },
        // A call that has no value: the name, the space, the brackets and
        // the argument between them.
        Case {
            line: "2*log (0)+1",
            text: Some("2*log (0)+1"),
            error_line: "error\t0\t0\t0\tOutsideDomain\t2..9\t-\t-\t-\t-\tthe argument is outside the domain of the function",
            expected: Expected::Items(2..9),
        },
        // A call of a name that kalyx does not know: the name, without the
        // space and the bracket.
        Case {
            line: "f (x)",
            text: Some("f (x)"),
            error_line: "error\t0\t0\t0\tSyntax\t0..1\t-\t-\t-\t-\tunknown function",
            expected: Expected::Items(0..1),
        },
    ])
}

#[test]
fn errors_in_calls_with_several_arguments_map_to_their_writing() -> Checked {
    let lines = [
        format!("error\t0\t0\t0\tDivisionByZero\t11..14{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tDivisionByZero\t18..21{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tDivisionByZero\t10..13{DIVISION_BY_ZERO}"),
    ];
    check_typed(&[
        // The second argument, after a number that conversion lengthens.
        Case {
            line: "rootn(.5, 1/0)",
            text: Some("rootn(0.5, 1/0)"),
            error_line: &lines[0],
            expected: Expected::Items(10..13),
        },
        // The value of a binding, and a side of a comparison.
        Case {
            line: "substitute(x, x = 1/0)",
            text: Some("substitute(x, x = 1/0)"),
            error_line: &lines[1],
            expected: Expected::Items(18..21),
        },
        Case {
            line: "piecewise(1/0 > 1, 1, 2)",
            text: Some("piecewise(1/0 > 1, 1, 2)"),
            error_line: &lines[2],
            expected: Expected::Items(10..13),
        },
        // A call without a value: all of it.
        Case {
            line: "derivative(x^2, x, -1)",
            text: Some("derivative(x^2, x, -1)"),
            error_line: "error\t0\t0\t0\tOutsideDomain\t0..22\t-\t-\t-\t-\tthe order of `derivative` must be a non-negative integer",
            expected: Expected::Items(0..22),
        },
        // What kosmo leaves to kalyx: a function that it does not know, and
        // a reserved name on the left of a binding.
        Case {
            line: "1+f(x, y)",
            text: Some("1+f(x, y)"),
            error_line: "error\t0\t0\t0\tSyntax\t2..3\t-\t-\t-\t-\tunknown function",
            expected: Expected::Items(2..3),
        },
        Case {
            line: "substitute(x, pi = 1)",
            text: Some("substitute(x, pi = 1)"),
            error_line: "error\t0\t0\t0\tUnsupported\t14..16\t-\t-\t-\t-\tthe name is reserved and cannot be used as a symbol",
            expected: Expected::Items(14..16),
        },
    ])
}

#[test]
fn spans_over_normalized_numbers_cover_all_their_items() -> Checked {
    let lines = [
        format!("error\t0\t0\t0\tDivisionByZero\t4..7{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tDivisionByZero\t0..3{DIVISION_BY_ZERO}"),
        format!("error\t0\t0\t0\tNonIntegerExponent\t2..5{NOT_AN_INTEGER}"),
    ];
    check_typed(&[
        // The written `0` shifts the bytes of the text by one.
        Case {
            line: ".5+1./0",
            text: Some("0.5+1/0"),
            error_line: &lines[0],
            expected: Expected::Items(3..7),
        },
        // The span ends before the point that conversion left out, and
        // covers it.
        Case {
            line: "2/0.",
            text: Some("2/0"),
            error_line: &lines[1],
            expected: Expected::Items(0..4),
        },
        // The span starts at the `0` that conversion wrote, and covers the
        // items of `.5`.
        Case {
            line: "x^.5",
            text: Some("x^0.5"),
            error_line: &lines[2],
            expected: Expected::Items(2..4),
        },
    ])
}

#[test]
fn a_tower_past_the_depth_limit_maps_to_the_operator_that_opens_the_level() -> Checked {
    // Exponents add no parse depth in kosmo, so the line is complete; kalyx
    // counts them and stops at the 128th `^`.
    let mut buffer = line("2")?;
    for _ in 0..128 {
        buffer.insert_text("^2")?;
    }
    let tower = format!("2{}", "^2".repeat(128));
    let place = check(
        &buffer,
        &Case {
            line: &tower,
            text: Some(&tower),
            error_line: "error\t0\t0\t0\tResourceLimit\t255..256\tField(max_depth)\t-\t128\tRequired(129)\tresource limit exceeded: max_depth",
            expected: Expected::Items(255..256),
        },
    )?;
    assert_eq!(buffer.items().len(), 257);
    assert_ne!(place, Place::Line);
    Ok(())
}

#[test]
fn an_error_without_a_span_maps_to_the_whole_line() -> Checked {
    check_typed(&[Case {
        line: "x",
        text: Some("x"),
        error_line: "error\t0\t0\t0\tUnknownSymbol\t-\t-\t-\t-\t-\teval requires a closed term, and the input holds a free symbol, which has no value",
        expected: Expected::Line,
    }])
}

#[test]
fn syntax_errors_of_the_line_itself_map_back_to_the_line() -> Checked {
    // An empty span at the end of `1+`: the position of its missing operand.
    let missing_operand = line("1+")?;
    let place = check(
        &missing_operand,
        &Case {
            line: "1+",
            text: None,
            error_line: "error\t0\t0\t0\tSyntax\t2..2\t-\t-\t-\t-\texpected a number, an identifier, `-` or `(`",
            expected: Expected::At(2),
        },
    )?;
    let holes = |buffer: &EditBuffer| match convert(&buffer.snapshot()) {
        Err(NotConverted::Incomplete(holes)) => holes
            .iter()
            .map(|hole| (hole.kind, Place::Position(hole.position)))
            .collect(),
        _ => Vec::new(),
    };
    assert_eq!(holes(&missing_operand), [(HoleKind::MissingOperand, place)]);

    // `2(x+1)`: the left bracket, the first token of the second operand,
    // which starts where the operator is missing but is not that position.
    let missing_operator = line("2(x+1)")?;
    let place = check(
        &missing_operator,
        &Case {
            line: "2(x+1)",
            text: None,
            error_line: "error\t0\t0\t0\tSyntax\t1..2\t-\t-\t-\t-\texpected an operator or the end of the input",
            expected: Expected::Items(1..2),
        },
    )?;
    let at_the_hole = Place::Position(Position {
        block: missing_operator.root(),
        index: 1,
    });
    assert_eq!(
        holes(&missing_operator),
        [(HoleKind::MissingOperator, at_the_hole)]
    );
    assert_ne!(place, at_the_hole);

    // `1)`: the right bracket without a left one, the invalid part.
    let surplus = line("1)")?;
    let place = check(
        &surplus,
        &Case {
            line: "1)",
            text: None,
            error_line: "error\t0\t0\t0\tSyntax\t1..2\t-\t-\t-\t-\ta `)` without a matching `(`",
            expected: Expected::Items(1..2),
        },
    )?;
    match convert(&surplus.snapshot()) {
        Err(NotConverted::Invalid(invalid)) => {
            assert_eq!(invalid.kind, InvalidKind::SurplusRightBracket);
            assert_eq!(place, Place::Fragment(invalid.fragment));
        }
        other => panic!("{other:?}"),
    }
    Ok(())
}

/// The kind, the operand and the span that `line` gives. An `error-at` line
/// has the operand in a twelfth field, and the span of an `error` line is one
/// of the input.
fn located(line: &str) -> Checked<(String, usize, Option<Range<usize>>)> {
    let (line, operand) = match line.strip_prefix("error-at") {
        Some(rest) => {
            let (rest, operand) = rest.rsplit_once('\t').ok_or("no operand")?;
            (format!("error{rest}"), operand.parse()?)
        }
        None => (line.to_string(), 0),
    };
    let kind = line.split('\t').nth(4).ok_or("no kind")?.to_string();
    let span = span_field(&line)?;
    Ok((kind, operand, span))
}

/// The place `place` in the line of operand `operand`, as the item of a
/// result has it.
fn in_operand(operand: usize, place: Place) -> TextPlace {
    match operand {
        0 => TextPlace::Input(place),
        _ => TextPlace::OperandLine(place),
    }
}

/// The kind of the error in `line`, an output line without its line feed, and
/// its place in the lines `lines` of the request of `operation`, as they read it.
fn read(lines: &RequestLines, operation: Operation, line: &str) -> Checked<(String, TextPlace)> {
    let versions = Versions {
        source: lines.input().version(),
        ..Versions::default()
    };
    let item = lines.read_output_line(operation, format!("{line}\n").as_bytes(), versions);
    match item.content {
        Content::Error { kind, place, .. } => {
            Ok((kind.name().to_string(), TextPlace::Input(place)))
        }
        Content::ErrorAt { kind, place, .. } => Ok((kind.name().to_string(), place)),
        other => Err(format!("{line}: {other:?}").into()),
    }
}

#[test]
fn an_error_in_any_line_of_a_request_maps_back_into_that_line() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    // The bindings are complete, or the lines are given to kalyx as typed.
    let cases = [
        // In the input and in the first operand, after a number that
        // conversion lengthens.
        (
            [".5+x/0", "x = 1", "y = 2"],
            true,
            ("DivisionByZero", 0, 4..7),
            Expected::Items(3..6),
        ),
        (
            ["x+y", "x = .5/0", "y = 2"],
            true,
            ("DivisionByZero", 1, 4..9),
            Expected::Items(4..8),
        ),
        // In the second operand: a name that the first one binds already.
        (
            ["x+y", "x = .5", "  x = 2"],
            true,
            ("InvalidBinding", 2, 2..3),
            Expected::Items(2..3),
        ),
        // Before the spaces after a missing operand, and at the end of a line.
        (
            ["x+y", "x = 1+  ", "y = 2"],
            false,
            ("Syntax", 1, 6..6),
            Expected::At(6),
        ),
        (
            ["x+y", "x = 1", "y ="],
            false,
            ("InvalidBinding", 2, 3..3),
            Expected::At(3),
        ),
    ];
    for (typed, complete, (kind, operand, span), expected) in cases {
        let [input, first, second] = typed;
        let lines = RequestLines::new(line(input)?.snapshot())
            .with_operand(OperandRole::Binding, line(first)?.snapshot())
            .with_operand(OperandRole::Binding, line(second)?.snapshot());
        let request = match lines.request(Operation::Subs, "") {
            Ok(request) => {
                assert!(complete, "{typed:?}");
                request
            }
            Err(held_back) => {
                assert!(!complete, "{typed:?}: {held_back}");
                assert_eq!(held_back.operand, operand);
                Request::new(Operation::Subs, "", input)
                    .with_operand(Operand::new("binding", first))
                    .with_operand(Operand::new("binding", second))
            }
        };
        let output = jobs.line_of(request, lines.input())?;
        let error = located(&output)?;
        assert_eq!(error, (kind.to_string(), operand, Some(span.clone())));
        let block = lines.line(operand).ok_or("no such operand")?.root();
        let expected = match expected {
            Expected::Line => Place::Line,
            Expected::Items(items) => {
                Place::Fragment(Fragment::new(block, items).ok_or("a forward range")?)
            }
            Expected::At(index) => Place::Position(Position { block, index }),
        };
        assert_eq!(
            lines.map_span(Operation::Subs, operand, Some(span))?,
            expected,
            "{typed:?}"
        );
        let expected = (kind.to_string(), in_operand(operand, expected));
        assert_eq!(
            read(&lines, Operation::Subs, &output)?,
            expected,
            "{typed:?}"
        );
    }
    Ok(())
}

#[test]
fn an_error_in_a_condition_maps_back_past_the_brackets_that_it_needs() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let mut condition = line("true")?;
    condition.type_char('/')?;
    condition.insert_text("2")?;
    condition.move_right();
    condition.insert_text(" == 1/0")?;
    let lines = RequestLines::new(condition.snapshot());
    let request = lines.request(Operation::Ineq, "x")?;
    assert_eq!(request.input(), "(true/2) == 1/0");
    let output = jobs.line_of(request, lines.input())?;
    let division = Fragment::new(lines.input().root(), 5..8).ok_or("a forward range")?;
    let place = TextPlace::Input(Place::Fragment(division));
    assert_eq!(
        read(&lines, Operation::Ineq, &output)?,
        ("DivisionByZero".to_string(), place)
    );
    Ok(())
}

#[test]
fn a_reserved_name_is_not_bound_by_an_operand() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    for name in ["pi", "i", "undefined"] {
        let binding = line(&format!(" {name} = 3"))?.snapshot();
        let items = 1..1 + name.len();
        let fragment = Fragment::new(binding.root(), items.clone()).ok_or("a forward range")?;
        let lines =
            RequestLines::new(line("x+1")?.snapshot()).with_operand(OperandRole::Binding, binding);
        let request = lines.request(Operation::Subs, "")?;
        let output = jobs.line_of(request, lines.input())?;
        let kind = "InvalidBinding".to_string();
        assert_eq!(located(&output)?, (kind.clone(), 1, Some(items)));
        let place = TextPlace::OperandLine(Place::Fragment(fragment));
        assert_eq!(read(&lines, Operation::Subs, &output)?, (kind, place));
    }
    Ok(())
}

#[test]
fn an_error_about_a_whole_operand_maps_to_its_line() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let lines = RequestLines::new(line("x^2")?.snapshot())
        .with_operand(OperandRole::Point, line("y")?.snapshot());
    let request = lines.request(Operation::At, "x")?;
    let output = jobs.line_of(request, lines.input())?;
    let kind = "UnknownSymbol".to_string();
    assert_eq!(located(&output)?, (kind.clone(), 1, None));
    assert_eq!(lines.map_span(Operation::At, 1, None)?, Place::Line);
    let place = TextPlace::OperandLine(Place::Line);
    assert_eq!(read(&lines, Operation::At, &output)?, (kind, place));
    Ok(())
}
