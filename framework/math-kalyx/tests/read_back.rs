//! Reading answers back: the answers of the answer vectors of kalyx 0.2.0
//! whose result is `ok` are read back into lines, converted, and read by
//! kalyx 0.2.0 as the same terms as the answers. The two answers longer
//! than one insertion are not reusable. The display text of the value of
//! every such case, as kalyx 0.2.0 computes it, reads back the same way. A
//! value nested deeper than a line may be is not reusable either. Values of
//! every kind are computed too: seven kinds are read back from the start
//! symbol of their kind, and the other 16 never.

mod support;

use kalyx::command::serialize;
use kalyx::{Limits, Request, execute};
use kosmo_math_kalyx::{NotReusable, convert, convert_from, read_back, read_back_as};
use kosmo_math_model::display::ValueKind;
use kosmo_math_model::{Completeness, MAX_INSERT_BYTES, MAX_PARSE_DEPTH, Rejected};
use support::{Checked, TOO_LONG, answers, context, equal_terms, eval_line, line, text, wide};

#[test]
fn the_answer_vectors_hold_forty_nine_ok_answers() -> Checked {
    let answers = answers()?;
    assert_eq!(answers.len(), 49);
    let long: Vec<&str> = answers
        .iter()
        .filter(|answer| answer.answer.len() > MAX_INSERT_BYTES)
        .map(|answer| answer.id)
        .collect();
    assert_eq!(long, TOO_LONG);
    Ok(())
}

#[test]
fn answers_within_one_insertion_read_back_and_convert_to_the_same_terms() -> Checked {
    let mut read = 0;
    for answer in answers()?
        .iter()
        .filter(|answer| !TOO_LONG.contains(&answer.id))
    {
        let id = answer.id;
        let snapshot = read_back(answer.answer)?;
        assert_eq!(text(snapshot.items()), answer.answer, "{id}");
        assert_eq!(snapshot.completeness(), Completeness::Complete, "{id}");
        let converted = convert(&snapshot)?;
        assert_eq!(converted, answer.answer, "{id}");
        assert!(
            equal_terms(&converted, answer.answer, wide())?,
            "{id}: the terms differ"
        );
        read += 1;
    }
    assert_eq!(read, 47);
    Ok(())
}

#[test]
fn answers_longer_than_one_insertion_are_not_reusable() -> Checked {
    let mut edited = line("2*")?;
    let before = edited.clone();
    let mut rejected = Vec::new();
    for answer in answers()?
        .iter()
        .filter(|answer| TOO_LONG.contains(&answer.id))
    {
        let reason = match read_back(answer.answer) {
            Ok(snapshot) => {
                edited.insert_fragment(&snapshot, snapshot.line())?;
                None
            }
            Err(reason) => Some(reason),
        };
        assert_eq!(
            reason,
            Some(NotReusable::Rejected(Rejected::InsertTooLong)),
            "{}",
            answer.id
        );
        assert_eq!(
            reason.map(|reason| reason.to_string()).as_deref(),
            Some("the value cannot be reused: an insertion holds at most 4096 bytes")
        );
        rejected.push(answer.id);
    }
    assert_eq!(rejected, TOO_LONG);
    // Nothing was inserted into the line being edited.
    assert_eq!(edited, before);
    Ok(())
}

#[test]
fn a_value_nested_deeper_than_a_line_is_not_reusable() -> Checked {
    // kalyx writes `1/pi` as `pi^(-1)`, whose bracket and minus sign nest
    // two levels deeper.
    let displayed = |calls: usize| -> Checked<String> {
        let typed = format!("{}1/pi{}", "sin(".repeat(calls), ")".repeat(calls));
        let value_line = eval_line(&convert(&line(&typed)?.snapshot())?)?;
        let display = value_line
            .strip_prefix("value\t0\t0\t0\t")
            .ok_or("a value line")?;
        assert!(display.contains("(pi^(-1))"), "{display}");
        Ok(display.to_string())
    };
    let deepest = displayed(MAX_PARSE_DEPTH - 2)?;
    assert_eq!(convert(&read_back(&deepest)?)?, deepest);
    let deeper = displayed(MAX_PARSE_DEPTH - 1)?;
    assert!(deeper.len() < MAX_INSERT_BYTES);
    assert_eq!(
        read_back(&deeper).err(),
        Some(NotReusable::Rejected(Rejected::TooDeep))
    );
    Ok(())
}

#[test]
fn the_display_text_of_each_value_reads_back() -> Checked {
    for answer in answers()? {
        let id = answer.id;
        let request = Request::new(answer.operation, answer.variable, answer.input);
        let mut context = context(Limits::new());
        let outcome = execute(&request, &mut context);
        let value_line = String::from_utf8(serialize(&outcome, &mut context)?)?;
        let display = value_line
            .strip_prefix("value\t0\t0\t0\t")
            .and_then(|rest| rest.strip_suffix('\n'))
            .ok_or(format!("{id}: not a value line: {value_line:?}"))?;
        match read_back(display) {
            Ok(snapshot) => {
                let converted = convert(&snapshot)?;
                assert_eq!(converted, display, "{id}");
                assert!(equal_terms(&converted, answer.answer, wide())?, "{id}");
            }
            Err(reason) => {
                assert!(display.len() > MAX_INSERT_BYTES, "{id}: {reason}");
                assert_eq!(reason, NotReusable::Rejected(Rejected::InsertTooLong));
            }
        }
    }
    Ok(())
}

/// A request of kalyx 0.2.0 by its operation, variable, input and operands,
/// with the kind and the display text of its value.
type Computed = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

/// Two values of each kind that is read back, and one of each other kind.
const VALUES: [Computed; 30] = [
    ("term", "simplify", "", "2/6 - 1", &[], "-2/3"),
    (
        "term",
        "simplify",
        "",
        "piecewise(x > 0, x + y, 1)",
        &[],
        "piecewise(x > 0, x + y, 1)",
    ),
    (
        "function-value",
        "fexpr",
        "",
        "log(x) + tan(y)",
        &[],
        "log(x) + tan(y)",
    ),
    (
        "function-value",
        "f-diff",
        "x",
        "tan(x)",
        &[],
        "cos(x)^(-2)",
    ),
    (
        "real-algebraic",
        "alg",
        "",
        "-root(x^2 - 2, 1)",
        &[],
        "root(-2 + x^2, 0)",
    ),
    (
        "real-algebraic",
        "norm2",
        "",
        "croot(-2 + x^3, 1)",
        &[],
        "root(-4 + x^3, 0)",
    ),
    (
        "complex-algebraic",
        "complex",
        "",
        "1 + 2*i",
        &[],
        "croot(5 - 2*x + x^2, 1)",
    ),
    (
        "complex-algebraic",
        "conjugate",
        "",
        "croot(-2 + x^3, 1)",
        &[],
        "croot(-2 + x^3, 0)",
    ),
    (
        "real-set",
        "interval",
        "",
        "Ico(-1/2, root(x^2 - 2, 1))",
        &[],
        "Ico(-1/2, root(-2 + x^2, 1))",
    ),
    (
        "real-set",
        "set-complement",
        "",
        "union(Icc(0, 1), Ioi(root(x^2 - 5, 1)))",
        &[],
        "union(Iio(0), Ioc(1, root(-5 + x^2, 1)))",
    ),
    (
        "number-field",
        "number-field",
        "x",
        "x^2 + 1",
        &[("embedding", "i")],
        "field(1 + x^2, 1)",
    ),
    (
        "number-field",
        "number-field",
        "x",
        "x^3 - 2",
        &[("embedding", "root(x^3 - 2, 0)")],
        "field(-2 + x^3, 2)",
    ),
    (
        "field-element",
        "field-element",
        "",
        "a^-1",
        &[("field", "field(x^2 + 1, 1)")],
        "field_element(field(1 + x^2, 1), -a)",
    ),
    (
        "field-element",
        "field-element",
        "",
        "(a^2 + a + 1)^-1",
        &[("field", "field(x^3 - 2, 2)")],
        "field_element(field(-2 + x^3, 2), -1 + a)",
    ),
    (
        "squarefree",
        "squarefree",
        "x",
        "(2*x + 1)^2*(3*x - 2)^3",
        &[],
        "108*(1/2 + x)^2*(-2/3 + x)^3",
    ),
    (
        "roots",
        "roots",
        "x",
        "x^3 - 2*x",
        &[],
        "root(-2 + x^2, (-2, -1)); multiplicity: 1; 0; multiplicity: 1; root(-2 + x^2, (1, 2)); multiplicity: 1",
    ),
    (
        "root-count",
        "count-roots",
        "x",
        "x^3 - x^2",
        &[],
        "distinct: 2; with multiplicity: 3",
    ),
    (
        "factorization",
        "factor",
        "t",
        "t^4 - 1",
        &[],
        "(-1 + t)*(1 + t)*(1 + t^2)",
    ),
    (
        "partial-fractions",
        "apart",
        "x",
        "(x + 1)/(x - 1)",
        &[],
        "polynomial: 1; terms: (2)/(-1 + x)^1",
    ),
    (
        "rational-function",
        "rat-diff",
        "x",
        "1/(x - 1)",
        &[],
        "(-1)/(1 - 2*x + x^2)",
    ),
    (
        "complex-roots",
        "complex-roots",
        "x",
        "(x^2 + 1)^2",
        &[],
        "croot(1 + x^2, 0); multiplicity: 2; croot(1 + x^2, 1); multiplicity: 2",
    ),
    (
        "relation",
        "ineq",
        "x",
        "and(x > 0, sin(x) > 0)",
        &[],
        "completeness=partial; solutions=union(); domain=reals(); residual=sin(x) > 0",
    ),
    (
        "divrem",
        "divrem",
        "t",
        "t^2",
        &[("divisor", "t + 1")],
        "quotient: -1 + t; remainder: 1",
    ),
    (
        "gcdex",
        "gcdex",
        "x",
        "x^2 - 1",
        &[("right", "x - 1")],
        "left: 0; right: 1; gcd: -1 + x",
    ),
    (
        "query",
        "ask",
        "",
        "-1 - x^2",
        &[("property", "positive"), ("scope", "x: real")],
        "false; evidence: refuted",
    ),
    (
        "multivariate-ring",
        "poly-ring",
        "",
        "",
        &[("variables", "x,y"), ("monomial_order", "grevlex")],
        "Q[x,y]; order: grevlex",
    ),
    (
        "multivariate-polynomial",
        "mpoly",
        "",
        "(x + y)^2",
        &[("variables", "x, y"), ("monomial_order", "lex")],
        "x^2 + 2*x*y + y^2",
    ),
    (
        "multivariate-division",
        "mdiv",
        "",
        "x*y^2 + y^3 + 1",
        &[
            ("variables", "x, y"),
            ("monomial_order", "lex"),
            ("divisor", "x*y - 1"),
            ("divisor", "y^2 - 1"),
        ],
        "quotients: [y; y]; remainder: 2*y + 1",
    ),
    (
        "multivariate-factorization",
        "mfactor",
        "",
        "6*(x + y)^2*(x - y)",
        &[("variables", "x, y"), ("monomial_order", "lex")],
        "ring: Q[x,y]; order: lex; coefficient: 6; factors: (x - y)^1, (x + y)^2",
    ),
    (
        "series",
        "f-series",
        "x",
        "1/sin(x)",
        &[("center", "0"), ("order", "0")],
        "series(x, center: 0, order: 0; coefficients: [-1: 1]; O((x-(0))^0))",
    ),
];

/// The kind and the display text of the value that kalyx 0.2.0 computes.
fn computed(case: &Computed) -> Checked<(ValueKind, String)> {
    let &(_, operation, variable, input, operands, _) = case;
    let request = operands.iter().fold(
        Request::new(operation, variable, input),
        |request, &(role, text)| request.with_operand(role, text),
    );
    let mut context = context(wide());
    let outcome = execute(&request, &mut context);
    let line = String::from_utf8(serialize(&outcome, &mut context)?)?;
    let fields: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
    let (kind, text) = match fields.as_slice() {
        ["value", _, _, _, text] => ("term", text),
        ["answer", _, _, _, kind, text, ..] => (*kind, text),
        _ => return Err(format!("{operation} {input}: no value: {line:?}").into()),
    };
    Ok((
        ValueKind::from_name(kind).ok_or("a kind")?,
        (*text).to_string(),
    ))
}

#[test]
fn a_value_is_read_back_from_the_start_symbol_of_its_kind() -> Checked {
    let mut read = 0;
    for case in &VALUES {
        let (kind, text) = computed(case)?;
        assert_eq!((kind.name(), text.as_str()), (case.0, case.5));
        let Some(start) = kind.start() else {
            continue;
        };
        let snapshot = read_back_as(kind, &text).map_err(|reason| format!("{text}: {reason}"))?;
        assert_eq!(convert_from(&snapshot, start)?, text);
        // Only an expression is a line of input.
        assert_eq!(convert(&snapshot).is_ok(), kind.is_input(), "{text}");
        assert_eq!(read_back(&text).is_ok(), kind.is_input(), "{text}");
        read += 1;
    }
    assert_eq!(read, 14);
    Ok(())
}

#[test]
fn a_value_of_the_other_kinds_is_not_read_back_whatever_its_text_is() -> Checked {
    let mut expressions = Vec::new();
    let mut shown = 0;
    for case in &VALUES {
        let (kind, text) = computed(case)?;
        if kind.start().is_some() {
            continue;
        }
        assert_eq!(read_back_as(kind, &text), Err(NotReusable::Kind(kind)));
        if read_back(&text).is_ok() {
            expressions.push(kind.name());
        }
        shown += 1;
    }
    assert_eq!(shown, 16);
    // The text of these kinds is also an expression, and still only shown.
    assert_eq!(
        expressions,
        [
            "squarefree",
            "factorization",
            "rational-function",
            "multivariate-polynomial"
        ]
    );
    assert_eq!(
        NotReusable::Kind(ValueKind::Factorization).to_string(),
        "the value cannot be reused: a value of the kind factorization is only shown"
    );
    Ok(())
}

#[test]
fn the_values_are_two_of_each_kind_that_is_read_back_and_one_of_each_other() {
    for kind in ValueKind::ALL {
        let values = VALUES.iter().filter(|case| case.0 == kind.name()).count();
        let expected = if kind.start().is_some() { 2 } else { 1 };
        assert_eq!(values, expected, "{}", kind.name());
    }
}
