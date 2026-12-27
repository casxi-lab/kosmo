//! The line syntax of the terminal.

use std::ops::RangeInclusive;

use kosmo_sdk::kosmo_jobs::Operation;
use kosmo_sdk::kosmo_math_kalyx::OperandRole;

/// What a line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Command<'a> {
    /// Submit `expression` with `operation`, `variable` and `operands`: a
    /// line that does not start with `:` is an expression to evaluate, and a
    /// command word names any other operation. The variable is empty for an
    /// operation that reads none, and only `:subs`, `:at`, `:ask` and
    /// `:refine` have operands.
    Submit {
        /// The operation of the request.
        operation: Operation,
        /// The variable of the request, as it was written.
        variable: &'a str,
        /// The bytes to enter into the current line.
        expression: &'a [u8],
        /// The bytes to enter into the line of each operand beside it.
        operands: Vec<(OperandRole, &'a [u8])>,
    },
    /// `:history`: list the history.
    History,
    /// `:quit`: end the terminal.
    Quit,
    /// A command word that the syntax does not have.
    Unknown,
    /// A command word of the syntax whose fields do not fit it.
    Malformed,
}

/// What a command that submits takes after its word.
struct Fields {
    /// The operation. A variable comes before the expression if it reads one.
    operation: Operation,
    /// The role of the operands after the expression and how many there can
    /// be, or `None` for a command without them.
    operands: Option<(OperandRole, RangeInclusive<usize>)>,
}

impl Fields {
    /// The fields of the command word `word`, if it is one that submits.
    fn of(word: &[u8]) -> Option<Fields> {
        let (operation, operands) = match word {
            b"expand" => (Operation::Expand, None),
            b"diff" => (Operation::Diff, None),
            b"roots" => (Operation::Roots, None),
            b"factor" => (Operation::Factor, None),
            b"fexpr" => (Operation::Fexpr, None),
            b"simplify" => (Operation::Simplify, None),
            b"subs" => {
                let bindings = (OperandRole::Binding, 1..=usize::MAX);
                (Operation::Subs, Some(bindings))
            }
            b"at" => (Operation::At, Some((OperandRole::Point, 1..=1))),
            b"ask" => (Operation::Ask, Some((OperandRole::Property, 1..=1))),
            b"refine" => (Operation::Refine, Some((OperandRole::Width, 1..=1))),
            b"ineq" => (Operation::Ineq, None),
            _ => return None,
        };
        Some(Fields {
            operation,
            operands,
        })
    }

    /// The command of the bytes `fields` after the word and its space, if
    /// they fit.
    fn read<'a>(&self, fields: &'a [u8]) -> Option<Command<'a>> {
        let (variable, rest) = if self.operation.reads_variable() {
            variable_and_rest(fields)?
        } else {
            ("", fields)
        };
        let (expression, operands) = match &self.operands {
            None => (rest, Vec::new()),
            Some((role, count)) => {
                let mut parts = rest.split(|&byte| byte == b';');
                let expression = parts.next()?;
                let operands: Vec<_> = parts.map(|operand| (*role, operand)).collect();
                if !count.contains(&operands.len()) {
                    return None;
                }
                (expression, operands)
            }
        };
        Some(Command::Submit {
            operation: self.operation,
            variable,
            expression,
            operands,
        })
    }
}

/// The command of `line`, a line without its line end.
///
/// A line that starts with `:` is a command, and any other line, an empty
/// one included, is an expression: `:` is outside the character set and in
/// no expression of kalyx, so the two never mix. The command word runs to the
/// first space or the end of the line. `:expand`, `:diff`, `:roots`,
/// `:factor`, `:at`, `:refine` and `:ineq` take a variable and an expression,
/// each after exactly one space, and `:simplify`, `:fexpr`, `:subs` and `:ask`
/// an expression after exactly one space. The variable is a run of bytes from
/// 0x21 to 0x7E, passed on as it is for kalyx to judge, and the expression is
/// all the bytes after it, spaces included. That of `:ineq` is a condition.
///
/// After the expression, `:subs` takes one binding or more, `:at` one value,
/// `:ask` the name of one property and `:refine` one width, each after a `;`,
/// which is outside the character set too. An operand is all the bytes up to
/// the next `;` or the end of the line, spaces included. In every other line a
/// `;` is a character of the expression, which the current line rejects.
/// `:history` and `:quit` take nothing, not even a space.
pub(crate) fn parse(line: &[u8]) -> Command<'_> {
    let Some(command) = line.strip_prefix(b":") else {
        return Command::Submit {
            operation: Operation::Eval,
            variable: "",
            expression: line,
            operands: Vec::new(),
        };
    };
    let (word, fields) = match command.iter().position(|&byte| byte == b' ') {
        Some(at) => (&command[..at], Some(&command[at + 1..])),
        None => (command, None),
    };
    match (word, fields) {
        (b"history", None) => Command::History,
        (b"quit", None) => Command::Quit,
        (b"history" | b"quit", Some(_)) => Command::Malformed,
        _ => match Fields::of(word) {
            Some(form) => fields
                .and_then(|fields| form.read(fields))
                .unwrap_or(Command::Malformed),
            None => Command::Unknown,
        },
    }
}

/// The variable at the start of `fields` and what follows the space after
/// it.
fn variable_and_rest(fields: &[u8]) -> Option<(&str, &[u8])> {
    let at = fields.iter().position(|&byte| byte == b' ')?;
    let (variable, rest) = (&fields[..at], &fields[at + 1..]);
    if variable.is_empty() || !variable.iter().all(|byte| (0x21..=0x7E).contains(byte)) {
        return None;
    }
    let variable = std::str::from_utf8(variable).ok()?;
    Some((variable, rest))
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_math_controls::OPERATIONS;

    use super::*;

    fn submit<'a>(operation: Operation, variable: &'a str, expression: &'a [u8]) -> Command<'a> {
        with_operands(operation, variable, expression, &[])
    }

    fn with_operands<'a>(
        operation: Operation,
        variable: &'a str,
        expression: &'a [u8],
        operands: &[(OperandRole, &'a [u8])],
    ) -> Command<'a> {
        Command::Submit {
            operation,
            variable,
            expression,
            operands: operands.to_vec(),
        }
    }

    #[test]
    fn each_form_of_the_syntax_gives_its_command() {
        assert_eq!(parse(b"1/3+1/6"), submit(Operation::Eval, "", b"1/3+1/6"));
        assert_eq!(
            parse(b":expand x (x+1)^2"),
            submit(Operation::Expand, "x", b"(x+1)^2")
        );
        assert_eq!(
            parse(b":diff y 2*y^3"),
            submit(Operation::Diff, "y", b"2*y^3")
        );
        assert_eq!(
            parse(b":roots x x^2-2"),
            submit(Operation::Roots, "x", b"x^2-2")
        );
        assert_eq!(
            parse(b":factor t t^2-1"),
            submit(Operation::Factor, "t", b"t^2-1")
        );
        assert_eq!(
            parse(b":fexpr log(x)"),
            submit(Operation::Fexpr, "", b"log(x)")
        );
        assert_eq!(
            parse(b":simplify x/x"),
            submit(Operation::Simplify, "", b"x/x")
        );
        assert_eq!(
            parse(b":ineq x (x-1)*(x-2) > 0"),
            submit(Operation::Ineq, "x", b"(x-1)*(x-2) > 0")
        );
        assert_eq!(parse(b":history"), Command::History);
        assert_eq!(parse(b":quit"), Command::Quit);
    }

    #[test]
    fn every_line_without_a_colon_first_is_an_expression() {
        for line in [&b""[..], b"   ", b"diff x x^2", b" :quit", b"x\xc2\xb2"] {
            assert_eq!(parse(line), submit(Operation::Eval, "", line));
        }
    }

    #[test]
    fn the_expression_keeps_its_spaces_and_may_be_empty() {
        assert_eq!(
            parse(b":diff x  x ^ 2 "),
            submit(Operation::Diff, "x", b" x ^ 2 ")
        );
        assert_eq!(parse(b":expand x "), submit(Operation::Expand, "x", b""));
        assert_eq!(
            parse(b":diff pi x"),
            submit(Operation::Diff, "pi", b"x"),
            "kalyx judges the variable"
        );
        assert_eq!(parse(b":diff 2 x"), submit(Operation::Diff, "2", b"x"));
        // Without a variable, everything after the first space is the
        // expression.
        for expression in [&b""[..], b" log(x)", b"x log(x)"] {
            let line = [b":fexpr ", expression].concat();
            assert_eq!(parse(&line), submit(Operation::Fexpr, "", expression));
        }
    }

    #[test]
    fn operands_come_after_semicolons_with_their_spaces() {
        use OperandRole::{Binding, Point, Property, Width};
        assert_eq!(
            parse(b":subs x + y; x = 2;y=3 "),
            with_operands(
                Operation::Subs,
                "",
                b"x + y",
                &[(Binding, b" x = 2"), (Binding, b"y=3 ")]
            )
        );
        assert_eq!(
            parse(b":at t 1/t; 1/2"),
            with_operands(Operation::At, "t", b"1/t", &[(Point, b" 1/2")])
        );
        assert_eq!(
            parse(b":ask x^2 + 1; positive"),
            with_operands(Operation::Ask, "", b"x^2 + 1", &[(Property, b" positive")])
        );
        assert_eq!(
            parse(b":refine x x^2-2;1/100"),
            with_operands(Operation::Refine, "x", b"x^2-2", &[(Width, b"1/100")])
        );
        // An empty operand is one that misses its content.
        assert_eq!(
            parse(b":at t ;"),
            with_operands(Operation::At, "t", b"", &[(Point, b"")])
        );
        // The other lines have no operands, so the character is left to the
        // current line, which rejects it.
        assert_eq!(parse(b"1; 2"), submit(Operation::Eval, "", b"1; 2"));
        assert_eq!(
            parse(b":diff x x; 2"),
            submit(Operation::Diff, "x", b"x; 2")
        );
        assert_eq!(
            parse(b":ineq x x > 0; 2"),
            submit(Operation::Ineq, "x", b"x > 0; 2")
        );
        assert_eq!(
            parse(b":simplify x;"),
            submit(Operation::Simplify, "", b"x;")
        );
    }

    #[test]
    fn command_words_outside_the_syntax_are_unknown() {
        for line in [
            &b":"[..],
            b": quit",
            b":dif x x^2",
            b":eval 1",
            b":root x x",
            b":rootsx x",
            b":QUIT",
            b"::",
        ] {
            assert_eq!(parse(line), Command::Unknown, "{line:?}");
        }
    }

    #[test]
    fn fields_that_do_not_fit_are_malformed() {
        for line in [
            &b":diff"[..],
            b":diff x",
            b":diff ",
            b":diff  x x^2",
            b":expand x\tx",
            b":diff \xce\xb1 x^2",
            b":diff \x1bx x^2",
            b":diff x\x7f x^2",
            b":roots x^2-2",
            b":factor  x x",
            b":fexpr",
            b":history 1",
            b":history ",
            b":quit now",
            b":simplify",
            b":subs",
            b":subs x+y",
            b":at",
            b":at x x^2",
            b":at x; 2",
            b":at x x^2; 1; 2",
            b":ask",
            b":ask x",
            b":ask x; real; positive",
            b":refine x^2-2; 1",
            b":refine x x^2-2",
            b":refine x x^2-2; 1; 2",
            b":ineq x>0",
            b":ineq x",
        ] {
            assert_eq!(parse(line), Command::Malformed, "{line:?}");
        }
    }

    /// The panel of functions says how each operation is typed here, as the table of
    /// the documentation does. The names of the operations that it calls typed, and no
    /// others, are command words, but for `eval`, whose line is the expression itself.
    #[test]
    fn the_panel_of_functions_shows_the_commands_of_the_terminal() {
        let page = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/features/desktop/line-mode-terminal.md"
        );
        let page = std::fs::read_to_string(page).unwrap();
        for row in OPERATIONS {
            let is_word = Fields::of(row.name.as_bytes()).is_some();
            let is_typed = row.terminal.is_some_and(|form| form.starts_with(':'));
            assert_eq!(is_word, is_typed, "{}", row.name);

            let Some(form) = row.terminal else { continue };
            let is_listed = page.contains(&format!("\n| `{form}` |"));
            assert!(!is_typed || is_listed, "{form}");
            let line = [
                ("<variable>", "x"),
                ("<expression>", "x^2"),
                ("<condition>", "x > 0"),
                ("<name>", "x"),
                ("<value>", "2"),
                ("<width>", "1/8"),
                ("<property>", "real"),
            ]
            .into_iter()
            .fold(form.to_owned(), |line, (role, text)| {
                line.replace(role, text)
            });
            assert!(!line.contains('<'), "{line}");
            let Command::Submit {
                operation,
                variable,
                ..
            } = parse(line.as_bytes())
            else {
                panic!("{line} is no submission");
            };
            assert_eq!(operation.name(), row.name, "{line}");
            assert_eq!(variable == "x", row.variable, "{line}");
        }
    }
}
