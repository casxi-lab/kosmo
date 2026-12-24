//! The requests of a job that the kalyx runner executes on the job layer's
//! host stub: each operation writes the line of its result. Several requests of
//! a job run in order, each with its own copy of
//! the job's limits; a fault does not stop the job, and a deadline seen
//! between two requests keeps the line of the request that ran. A request
//! with operands gives kalyx all of them, and their texts count together
//! against the limit of its input.

mod support;

use kosmo_jobs::{
    ErrorClass, Limits, Operation, OutcomeKind, Request, StopReason, Submission, TerminalState,
};
use kosmo_math_kalyx::{OperandRole, RequestLines};
use kosmo_math_model::MAX_ITEMS;
use kosmo_math_model::version::Versions;
use support::jobs::{KalyxJobs, typed};
use support::{Checked, line};

/// The value line of `1/3+1/6` at the versions 1, 0 and 0: 16 bytes.
const VALUE: &[u8] = b"value\t1\t0\t0\t1/2\n";

/// The error line of `12345` under `max_input_bytes = 4`.
const OVER_INPUT: &[u8] =
    b"error\t1\t0\t0\tResourceLimit\t0..5\tField(max_input_bytes)\t-\t4\tRequired(5)\t\
                            resource limit exceeded: max_input_bytes\n";

#[test]
fn each_request_of_a_job_gets_its_own_copy_of_the_limits() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    let line = typed("1/3+1/6")?;
    // The line of each request fits; the lines of both together would not.
    let mut limits = Limits::new();
    limits.max_output_bytes = 16;
    let requests = vec![
        Request::new(Operation::Eval, "", line.text.as_str()),
        Request::new(Operation::Eval, "", line.text.as_str()),
    ];
    let submission = Submission::several(session, line.versions, requests)
        .ok_or("two requests")?
        .with_limits(limits);
    let id = jobs.layer.submit(submission)?;
    let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
    let record = terminal.record();
    assert_eq!(record.state(), TerminalState::Completed);
    assert_eq!(record.stop(), None);
    assert_eq!(record.lines(), &[VALUE.to_vec(), VALUE.to_vec()]);

    let finished = jobs.finished(id)?;
    assert_eq!(finished.requests().len(), 2);
    assert_eq!(finished.stop(), None);
    Ok(())
}

#[test]
fn each_operation_writes_the_line_of_its_result() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    for (operation, variable, input, rest) in [
        (Operation::Eval, "", "1/3+1/6", "value\t1\t0\t0\t1/2"),
        (
            Operation::Expand,
            "x",
            "(x+1)^2",
            "value\t1\t0\t0\t1 + 2*x + x^2",
        ),
        (Operation::Diff, "x", "x^3", "value\t1\t0\t0\t3*x^2"),
        (
            Operation::Roots,
            "x",
            "x^2-2",
            "answer\t1\t0\t0\troots\troot(-2 + x^2, (-2, -1)); multiplicity: 1; \
             root(-2 + x^2, (1, 2)); multiplicity: 1\t-\t-",
        ),
        (
            Operation::Factor,
            "x",
            "x^2-1",
            "answer\t1\t0\t0\tfactorization\t(-1 + x)*(1 + x)\t-\t-",
        ),
        (
            Operation::Fexpr,
            "",
            "log(x)",
            "answer\t1\t0\t0\tfunction-value\tlog(x)\tx != 0\t-",
        ),
        (
            Operation::Ineq,
            "x",
            "(x-1)*(x-2) > 0",
            "answer\t1\t0\t0\trelation\tcompleteness=complete; \
             solutions=union(Iio(1), Ioi(2)); domain=reals()\t-\t-",
        ),
    ] {
        let lines = RequestLines::new(line(input)?.snapshot());
        let versions = Versions {
            source: lines.input().version(),
            ..Versions::default()
        };
        // An operation that does not read the variable writes the same line
        // for every one.
        let variables = if operation.reads_variable() {
            vec![variable]
        } else {
            vec![variable, "x", "2"]
        };
        for variable in variables {
            let request = lines.request(operation, variable)?;
            let id = jobs
                .layer
                .submit(Submission::new(session, versions, request))?;
            let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
            assert_eq!(terminal.record().state(), TerminalState::Completed);
            assert_eq!(
                terminal.record().lines(),
                &[format!("{rest}\n").into_bytes()],
                "{} {variable}",
                operation.name()
            );
        }
    }
    Ok(())
}

#[test]
fn the_second_request_runs_under_the_limits_of_the_job() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    let line = typed("12345")?;
    // Under kosmo's default limits the second request would write a value
    // line; under the job's limits it fails as the first does.
    let mut limits = Limits::new();
    limits.max_input_bytes = 4;
    let requests = vec![
        Request::new(Operation::Eval, "", line.text.as_str()),
        Request::new(Operation::Eval, "", line.text.as_str()),
    ];
    let submission = Submission::several(session, line.versions, requests)
        .ok_or("two requests")?
        .with_limits(limits);
    let id = jobs.layer.submit(submission)?;
    let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
    let record = terminal.record();
    assert_eq!(record.state(), TerminalState::Failed);
    assert_eq!(record.stop(), None);
    assert_eq!(record.lines(), &[OVER_INPUT.to_vec(), OVER_INPUT.to_vec()]);
    assert_eq!(jobs.finished(id)?.requests().len(), 2);
    Ok(())
}

#[test]
fn a_fault_in_the_first_request_does_not_stop_the_second() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    let line = typed("1/0")?;
    let requests = vec![
        Request::new(Operation::Eval, "", line.text.as_str()),
        Request::new(Operation::Eval, "", "1/3+1/6"),
    ];
    let submission = Submission::several(session, line.versions, requests).ok_or("two requests")?;
    let id = jobs.layer.submit(submission)?;
    let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
    let record = terminal.record();
    assert_eq!(record.state(), TerminalState::Failed);
    assert_eq!(record.stop(), None);
    assert!(!record.internal_error());
    let [error, value] = record.lines() else {
        return Err("not two lines".into());
    };
    assert!(error.starts_with(b"error\t1\t0\t0\tDivisionByZero\t"));
    assert_eq!(value, VALUE);

    let finished = jobs.finished(id)?;
    assert_eq!(finished.stop(), None);
    let [first, second] = finished.requests() else {
        return Err("not two request reports".into());
    };
    assert_eq!(first.kind(), OutcomeKind::Fault);
    assert_eq!(second.kind(), OutcomeKind::Value);
    Ok(())
}

#[test]
fn a_deadline_seen_between_two_requests_delivers_the_line_of_the_first() -> Checked {
    let mut jobs = KalyxJobs::new()?;
    let session = jobs.layer.open_session()?;
    let (start, limit) = (1_000, 500);
    let deadline = start + limit;
    jobs.clock.set(start);
    // The runner reads the clock before the first request, whose input is
    // over `max_input_bytes`, so it fails before its first charge point;
    // kalyx reads it at the first charge of the error line, and the runner
    // again before the second request.
    jobs.clock.script(&[deadline - 1, deadline - 1, deadline]);
    let line = typed("12345")?;
    let mut limits = Limits::new();
    limits.max_input_bytes = 4;
    let requests = vec![
        Request::new(Operation::Eval, "", line.text.as_str()),
        Request::new(Operation::Eval, "", "1/3+1/6"),
    ];
    let submission = Submission::several(session, line.versions, requests)
        .ok_or("two requests")?
        .with_limits(limits)
        .with_time_limit(limit);
    let id = jobs.layer.submit(submission)?;
    let terminal = jobs.layer.wait(id).ok_or("no terminal state")?;
    let record = terminal.record();
    assert_eq!(record.state(), TerminalState::ResourceExhausted);
    assert_eq!(record.stop(), Some(StopReason::Deadline));
    let [error] = record.lines() else {
        return Err("not one line".into());
    };
    // The line of the first request, whose input is 5 bytes long; the
    // second's is 7.
    assert_eq!(
        std::str::from_utf8(error)?,
        "error\t1\t0\t0\tResourceLimit\t0..5\tField(max_input_bytes)\t-\t4\tRequired(5)\t\
         resource limit exceeded: max_input_bytes\n"
    );

    let finished = jobs.finished(id)?;
    assert_eq!(finished.stop(), Some(StopReason::Deadline));
    let [report] = finished.requests() else {
        return Err("not one request report".into());
    };
    assert_eq!(report.kind(), OutcomeKind::ResourceLimit);
    assert_eq!(report.error(), ErrorClass::Outcome);
    assert_eq!(jobs.clock.worker_readings(), 3);
    Ok(())
}

/// The lines of a request on `input` with the operands `operands`.
fn lines(input: &str, operands: &[(OperandRole, &str)]) -> Checked<RequestLines> {
    let mut lines = RequestLines::new(line(input)?.snapshot());
    for &(role, operand) in operands {
        lines = lines.with_operand(role, line(operand)?.snapshot());
    }
    Ok(lines)
}

#[test]
fn an_operation_computes_with_its_operands() -> Checked {
    use OperandRole::{Binding, Point, Property, Width};
    let mut jobs = KalyxJobs::new()?;
    let mut value = |operation, variable, input, operands: &[_]| -> Checked<String> {
        let lines = lines(input, operands)?;
        jobs.line_of(lines.request(operation, variable)?, lines.input())
    };
    assert_eq!(
        value(Operation::Simplify, "", "x/x", &[])?,
        "value\t1\t0\t0\tx*x^(-1)"
    );
    // The bindings take effect at once, so `y` in the value of `x` stays.
    assert_eq!(
        value(
            Operation::Subs,
            "",
            "x^2 + y*z",
            &[
                (Binding, "x = y + 1."),
                (Binding, "y = x"),
                (Binding, "z=2")
            ],
        )?,
        "value\t1\t0\t0\t2*x + (1 + y)^2"
    );
    assert_eq!(
        value(Operation::At, "t", "1/t", &[(Point, "1/2 + 1/3")])?,
        "value\t1\t0\t0\t6/5"
    );
    let mut ask = |input, property, answer: &str| {
        let line = value(Operation::Ask, "", input, &[(Property, property)])?;
        assert_eq!(line, format!("answer\t1\t0\t0\tquery\t{answer}\t-\t-"));
        Checked::Ok(())
    };
    ask("exp(i)", "nonzero", "true; evidence: proved")?;
    ask("x", " positive", "unknown; evidence: unknown")?;
    // Both roots are in intervals of at most the width.
    assert_eq!(
        value(Operation::Refine, "x", "x^2-2", &[(Width, "1/4")])?,
        "answer\t1\t0\t0\troots\troot(-2 + x^2, (-3/2, -5/4)); multiplicity: 1; \
         root(-2 + x^2, (5/4, 3/2)); multiplicity: 1\t-\t-"
    );
    Ok(())
}

#[test]
fn kalyx_reports_operands_that_do_not_fit_the_operation() -> Checked {
    use OperandRole::{Binding, Point};
    let mut jobs = KalyxJobs::new()?;
    let mut line = |operation, operands: &[_]| -> Checked<String> {
        let lines = lines("2", operands)?;
        jobs.line_of(lines.request(operation, "x")?, lines.input())
    };
    // An operand of a role that the operation does not read, and a second one
    // of a role that it reads once, are reported at the operand.
    let bound = line(Operation::Eval, &[(Binding, "x = 1")])?;
    assert!(bound.starts_with("error-at\t1\t0\t0\tUnsupported\t-\t"));
    assert!(bound.ends_with("\t1"), "{bound}");
    let bound = line(Operation::At, &[(Point, "1"), (Binding, "x = 1")])?;
    assert!(bound.starts_with("error-at\t1\t0\t0\tUnsupported\t-\t"));
    assert!(bound.ends_with("\t2"), "{bound}");
    let twice = line(Operation::At, &[(Point, "1"), (Point, "2")])?;
    assert!(twice.starts_with("error-at\t1\t0\t0\tSyntax\t-\t"));
    assert!(twice.ends_with("\t2"), "{twice}");
    // One that is missing is reported at none.
    for operation in [
        Operation::At,
        Operation::Subs,
        Operation::Ask,
        Operation::Refine,
    ] {
        let missing = line(operation, &[])?;
        assert!(missing.starts_with("error\t1\t0\t0\tSyntax\t-\t"));
        assert!(missing.contains("missing operand"), "{missing}");
    }
    Ok(())
}

#[test]
fn an_operation_reads_its_variable_where_kalyx_does() -> Checked {
    use OperandRole::{Binding, Point, Property, Width};
    type Case<'a> = (Operation, &'a str, &'a [(OperandRole, &'a str)]);
    let mut jobs = KalyxJobs::new()?;
    let cases: [Case<'_>; 12] = [
        (Operation::Eval, "2", &[]),
        (Operation::Expand, "2", &[]),
        (Operation::Diff, "2", &[]),
        (Operation::Simplify, "2", &[]),
        (Operation::Subs, "2", &[(Binding, "x = 1")]),
        (Operation::At, "2", &[(Point, "1")]),
        (Operation::Roots, "2", &[]),
        (Operation::Factor, "2", &[]),
        (Operation::Fexpr, "2", &[]),
        (Operation::Ask, "2", &[(Property, "positive")]),
        (Operation::Refine, "2", &[(Width, "1")]),
        (Operation::Ineq, "2 > 1", &[]),
    ];
    for (operation, input, operands) in cases {
        // No variable has this name, so whoever reads it reports it.
        let lines = lines(input, operands)?;
        let line = jobs.line_of(lines.request(operation, "!")?, lines.input())?;
        let start = match operation {
            _ if operation.reads_variable() => "error\t1\t0\t0\tSyntax\t-\t",
            Operation::Fexpr => "answer\t1\t0\t0\tfunction-value\t2\t",
            Operation::Ask => "answer\t1\t0\t0\tquery\ttrue; evidence: proved\t",
            _ => "value\t1\t0\t0\t2",
        };
        assert!(line.starts_with(start), "{operation:?}: {line}");
    }
    Ok(())
}

#[test]
fn the_texts_of_a_request_have_the_limit_of_its_input_together() -> Checked {
    // Sixteen full lines: the input and one binding for each of 15 names.
    let full = |text: &str| format!("{text:<MAX_ITEMS$}");
    let request = |first: &str| -> Checked<Request> {
        let mut bindings = vec![full(first)];
        // `i` is a constant, which no binding takes.
        let names = ('b'..='p').filter(|&name| name != 'i');
        bindings.extend(names.map(|name| full(&format!("{name} = 1"))));
        assert_eq!(bindings.len(), 15);
        let operands: Vec<_> = bindings
            .iter()
            .map(|text| (OperandRole::Binding, text.as_str()))
            .collect();
        Ok(lines(&full("a+b"), &operands)?.request(Operation::Subs, "")?)
    };
    let bytes = |request: &Request| {
        let operands = request
            .operands()
            .iter()
            .map(|operand| operand.text().len());
        request.input().len() + operands.sum::<usize>()
    };
    let mut jobs = KalyxJobs::new()?;
    let input = line("1")?.snapshot();

    let at_the_limit = request("a = 1")?;
    assert_eq!(bytes(&at_the_limit), 65_536);
    assert_eq!(jobs.line_of(at_the_limit, &input)?, "value\t1\t0\t0\t2");
    // The line is as long, and its text has a `0` more.
    let over_the_limit = request("a = .5")?;
    assert_eq!(bytes(&over_the_limit), 65_537);
    assert_eq!(
        jobs.line_of(over_the_limit, &input)?,
        "error\t1\t0\t0\tResourceLimit\t-\tField(max_input_bytes)\t-\t65536\tRequired(65537)\t\
         resource limit exceeded: max_input_bytes"
    );
    Ok(())
}
