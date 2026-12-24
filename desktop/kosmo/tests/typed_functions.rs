//! The functions, constants and operations of kalyx 0.2.0 in the terminal:
//! a session through the built `kosmo`, whose script is
//! `tests/data/typed-functions-input.txt` and whose standard output is
//! `tests/data/typed-functions-output.txt`, byte for byte, in two runs, and
//! the lines for operands that are not complete.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use kosmo::{Ended, job_layer, run};
use kosmo_sdk::kosmo_jobs::JobClock;
use kosmo_sdk::kosmo_math_kalyx::OperandRole;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The script: a function, a root, a call with two arguments, the three
/// operations without and with operands, a call of an unknown name and the
/// history.
const SCRIPT: &[u8] = include_bytes!("data/typed-functions-input.txt");

/// What `kosmo` writes for it.
const EXPECTED: &[u8] = include_bytes!("data/typed-functions-output.txt");

/// A clock that always reads 0.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// What the terminal writes for `input`, and its Scratchpad afterwards.
fn run_on(input: &[u8]) -> Checked<(String, Scratchpad)> {
    let mut layer = job_layer(Box::new(Still))?;
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let mut input = input;
    let charset = Charset::Ascii;
    let ended = run(
        &mut input,
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        charset,
    );
    assert_eq!(ended, Ended::Done);
    Ok((String::from_utf8(output)?, pad))
}

/// One run of the built `kosmo` without arguments on the script.
fn session() -> Checked<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kosmo"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // The output is far smaller than a pipe holds, so the script is written
    // whole before the output is read; dropping the pipe ends the input.
    let mut stdin = child.stdin.take().ok_or("no standard input")?;
    stdin.write_all(SCRIPT)?;
    drop(stdin);
    Ok(child.wait_with_output()?)
}

#[test]
fn a_session_with_functions_and_operands_writes_the_expected_output_in_two_runs() -> Checked {
    for _ in 0..2 {
        let output = session()?;
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(EXPECTED)
        );
        assert_eq!(output.stdout, EXPECTED);
    }
    Ok(())
}

#[test]
fn an_operand_that_is_not_complete_is_named_and_nothing_is_submitted() -> Checked {
    for (typed, written) in [
        (":subs x; x = ", "MissingOperand at position 5 of operand 1"),
        (":subs x; x = 1; ", "EmptyLine at position 1 of operand 2"),
        (
            ":subs x; x = 1;x",
            "MissingRelation at position 1 of operand 2",
        ),
        (
            ":at x x^2; x = 1",
            "MisplacedEquals at items 3..4 of operand 1",
        ),
        (
            ":subs x;y$ = 1",
            "OutsideCharacterSet at position 1 of operand 1",
        ),
        // The expression comes first.
        (":subs x+; x =", "MissingOperand at position 2"),
        (":subs x$; y$ = 1", "OutsideCharacterSet at position 1"),
        // A character that a line rejects comes before a line that is not
        // complete, in whichever of the lines it stands.
        (
            ":subs x+; y$ = 1",
            "OutsideCharacterSet at position 2 of operand 1",
        ),
        (
            ":subs x; x = ; y$ = 1",
            "OutsideCharacterSet at position 2 of operand 2",
        ),
        (":at x x^2", "MalformedCommand"),
        // Only `:ineq` takes a condition, and it takes nothing else.
        (":ineq x x^2", "MissingRelation at position 3"),
        (":ineq x x > 0; 1", "OutsideCharacterSet at position 5"),
        (":refine x x > 0; 1", "MisplacedCondition at items 2..3"),
        (":ask x; ", "EmptyLine at position 1 of operand 1"),
        (":ask x; 2x", "MissingOperator at position 2 of operand 1"),
        (
            ":refine x x; x > 1",
            "MisplacedCondition at items 3..4 of operand 1",
        ),
    ] {
        let (output, pad) = run_on(typed.as_bytes())?;
        assert_eq!(output, format!("input error: {written}\n"), "{typed}");
        assert!(pad.history().is_empty(), "{typed}");
        assert!(pad.line().items().is_empty(), "{typed}");
    }
    Ok(())
}

#[test]
fn an_error_in_an_operand_is_placed_in_its_line() -> Checked {
    let (output, _) = run_on(
        b":subs x+y; x = 1; y = .5/0\n:subs x+y; x = 1; x = 2\n:subs x/0; x = 1\n:at x 1/x; 1/0\n\
          :ask x; big\n:refine x x^2-2; 1/0\n:refine x x^2-2; 0\n:ineq x 1/0 > x\n",
    )?;
    assert_eq!(
        output,
        "error (source 3, settings 0): DivisionByZero at items 5..9 of operand 2\n\
         error (source 7, settings 0): InvalidBinding at items 1..2 of operand 2\n\
         error (source 11, settings 0): DivisionByZero at items 0..3\n\
         error (source 15, settings 0): DivisionByZero at items 1..4 of operand 1\n\
         error (source 17, settings 0): Syntax at items 1..4 of operand 1\n\
         error (source 23, settings 0): DivisionByZero at items 1..4 of operand 1\n\
         error (source 29, settings 0): InvalidInterval on the whole line\n\
         error (source 37, settings 0): DivisionByZero at items 0..3\n"
    );
    Ok(())
}

#[test]
fn a_question_is_answered_with_its_evidence() -> Checked {
    let (output, _) = run_on(b":ask 2; positive\n:ask -2; positive\n:ask x; positive\n")?;
    assert_eq!(
        output,
        "query (source 1, settings 0): true; evidence: proved\n\
         query (source 4, settings 0): false; evidence: refuted\n\
         query (source 6, settings 0): unknown; evidence: unknown\n"
    );
    Ok(())
}

#[test]
fn a_rational_root_can_be_given_by_an_interval_too() -> Checked {
    let (output, _) = run_on(b":refine x 9*x^2-9*x+2; 1/4\n:refine x 6*x^2-5*x+1; 1/4\n")?;
    assert_eq!(
        output,
        "roots (source 11, settings 0): root(2/9 - x + x^2, (1/4, 3/8)); multiplicity: 1; \
         root(2/9 - x + x^2, (5/8, 3/4)); multiplicity: 1\n\
         roots (source 23, settings 0): 1/3; multiplicity: 1; 1/2; multiplicity: 1\n"
    );
    Ok(())
}

#[test]
fn an_inequality_says_whether_its_solutions_are_all() -> Checked {
    let (output, _) = run_on(
        b":ineq x 1/x > 0\n:ineq x sin(x) > 0\n:ineq x true\n:ineq x and(x > 0, sin(x) > 0)\n",
    )?;
    assert_eq!(
        output,
        "relation (source 7, settings 0): completeness=complete; solutions=Ioi(0); \
         domain=union(Iio(0), Ioi(0))\n\
         relation (source 18, settings 0): completeness=unsolved; solutions=union(); \
         domain=reals(); residual=sin(x) > 0\n\
         relation (source 23, settings 0): completeness=complete; solutions=reals(); \
         domain=reals()\n\
         relation (source 46, settings 0): completeness=partial; solutions=union(); \
         domain=reals(); residual=sin(x) > 0\n"
    );
    Ok(())
}

#[test]
fn at_takes_a_quotient_of_polynomials_and_a_rational_number() -> Checked {
    let (output, _) = run_on(
        b":at x sin(x); 1\n:at x x^2; sqrt(2)\n:subs sin(x); x = y\n:subs x+1; x = sqrt(2)\n\
          :at x x+y; 1\n:at x x^2; y\n:at x sqrt(4)*x; 3\n",
    )?;
    assert_eq!(
        output,
        "error (source 6, settings 0): NotPolynomial on the whole line\n\
         error (source 10, settings 0): NotPolynomial on the whole line of operand 1\n\
         value (source 17, settings 0): sin(y)\n\
         \x20     _\n1 + \\/2\nvalue (source 21, settings 0): 1 + sqrt(2)\n\
         error (source 25, settings 0): UnknownSymbol on the whole line\n\
         error (source 29, settings 0): UnknownSymbol on the whole line of operand 1\n\
         value (source 39, settings 0): 6\n"
    );
    Ok(())
}

/// The line with a value of the kind `kind` in `output`, after its beginning.
fn text_of<'a>(output: &'a str, kind: &str) -> Checked<&'a str> {
    let line = output.lines().find(|line| line.starts_with(kind));
    let (_, text) = line
        .and_then(|line| line.split_once("): "))
        .ok_or_else(|| format!("no {kind} in {output:?}"))?;
    Ok(text)
}

#[test]
fn a_value_that_is_typed_again_is_written_in_the_same_way() -> Checked {
    for (kind, command, typed) in [
        ("value (", ":simplify", "x^2/3 - sqrt(y)*2"),
        ("function-value (", ":fexpr", "log(x)/x^2 + tan(y)"),
    ] {
        let (first, _) = run_on(format!("{command} {typed}\n").as_bytes())?;
        let text = text_of(&first, kind)?;
        // The formula stands above the line that can be typed again.
        assert!(first.lines().count() > 2, "{first}");
        let (again, _) = run_on(format!("{command} {text}\n").as_bytes())?;
        assert_eq!(text_of(&again, kind)?, text);
    }
    Ok(())
}

#[test]
fn an_entry_keeps_the_lines_of_its_operands() -> Checked {
    let (_, pad) = run_on(b":subs x*y; x = y; y = 2\n")?;
    let [entry] = pad.history() else {
        return Err(format!("not one entry: {:?}", pad.history()).into());
    };
    let operands = entry.lines().operands();
    assert_eq!(operands.len(), 2);
    for ((role, line), items) in operands.iter().zip([6, 6]) {
        assert_eq!(*role, OperandRole::Binding);
        assert_eq!(line.items().len(), items);
    }
    // The operands are not entered into the current line.
    assert_eq!(entry.input().items().len(), 3);
    assert_eq!(entry.versions().source.get(), 3);
    Ok(())
}
