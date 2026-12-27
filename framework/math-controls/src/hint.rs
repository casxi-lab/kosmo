//! What an application says about the argument that is being written.

use kosmo_math_model::EditBuffer;
use kosmo_ui::{Catalog, L10nError, MessageId};

use crate::catalog::FUNCTIONS;

/// The function whose argument is written at the cursor of `line`: its name,
/// which argument it is, and what the function does, in one text. `None` when the
/// cursor is in no call of a function of [`FUNCTIONS`].
///
/// The name and the number come first, so that a line that has no room for the
/// whole text still shows them.
///
/// The calls inside each other, those that are not complete and the templates of
/// functions count as `EditBuffer::call_at_cursor` says. For an argument that the
/// function does not take the text says how the function is written instead.
///
/// `messages` and `functions` are `Catalog::builtin` and `Catalog::functions` in
/// the language of the interface. An application keeps them, because it asks for
/// the text in each view.
///
/// ```
/// use kosmo_math_controls::argument_hint;
/// use kosmo_math_model::EditBuffer;
/// use kosmo_ui::{Catalog, Locale};
///
/// let messages = Catalog::builtin(Locale::En)?;
/// let functions = Catalog::functions(Locale::En)?;
/// let mut line = EditBuffer::new();
/// line.insert_text("rootn(8, ").expect("the line takes it");
/// assert_eq!(
///     argument_hint(&line, &messages, &functions)?.as_deref(),
///     Some("rootn, argument 2 (n): The principal root of degree n"),
/// );
/// # Ok::<(), kosmo_ui::L10nError>(())
/// ```
///
/// With the feature `call-probes`, which only the command line turns on, each
/// call records the call probe `kosmo-math-controls::argument_hint` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn argument_hint(
    line: &EditBuffer,
    messages: &Catalog,
    functions: &Catalog,
) -> Result<Option<String>, L10nError> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-controls::argument_hint");
    let Some(call) = line.call_at_cursor() else {
        return Ok(None);
    };
    let Some(function) = FUNCTIONS.iter().find(|row| row.name == call.function) else {
        return Ok(None);
    };
    let key = format!("function.{}", function.name);
    let Some(explanation) = functions.text(&key) else {
        return Err(L10nError::MissingKey { key });
    };
    let explanation = ("explanation", explanation);
    let hint = if let Some(name) = function.parameter(call.argument) {
        let number = (call.argument + 1).to_string();
        let argument = [
            ("function", function.name),
            ("number", number.as_str()),
            ("name", name),
            explanation,
        ];
        messages.format(MessageId::HintArgument, &argument)
    } else {
        let signature = function.signature();
        let call = [("signature", signature.as_str()), explanation];
        messages.format(MessageId::HintCall, &call)
    };
    hint.map(Some)
}

#[cfg(test)]
mod tests {
    use kosmo_ui::Locale;

    use super::*;

    /// The hint behind `text` in the language `locale`.
    fn hint(locale: Locale, text: &str) -> Option<String> {
        let messages = Catalog::builtin(locale).unwrap();
        let functions = Catalog::functions(locale).unwrap();
        let mut line = EditBuffer::new();
        line.insert_text(text).unwrap();
        argument_hint(&line, &messages, &functions).unwrap()
    }

    #[test]
    fn a_hint_names_the_function_the_argument_and_what_it_does() {
        for (text, expected) in [
            (
                "root(p",
                "root, argument 1 (polynomial): A real root of a polynomial, \
                 counted from 0 in ascending order",
            ),
            (
                "rootn(sin(",
                "sin, argument 1 (z): The sine of an angle in radians",
            ),
            // The last parameter comes again.
            (
                "substitute(x*y, x = 1, y",
                "substitute, argument 3 (name = value): Stands for an expression with values in \
                 the place of names, without computing it",
            ),
            // One too many has no name.
            ("sin(1, 2", "sin(z): The sine of an angle in radians"),
        ] {
            assert_eq!(hint(Locale::En, text).as_deref(), Some(expected), "{text}");
        }
        for text in ["", "sin", "sin(x)", "f(x, "] {
            assert_eq!(hint(Locale::En, text), None, "{text}");
        }
    }

    #[test]
    fn a_hint_is_translated_but_not_what_is_typed() {
        let hint = hint(Locale::De, "rootn(8, ").unwrap();
        assert!(hint.starts_with("rootn, Argument 2 (n): "), "{hint}");
    }

    /// The model and the table know the same functions.
    #[test]
    fn each_argument_of_each_function_has_a_hint() {
        for function in FUNCTIONS {
            for (number, name) in (1..).zip(function.parameters) {
                let text = format!("{}({}", function.name, "1, ".repeat(number - 1));
                let hint = hint(Locale::En, &text).unwrap();
                assert!(
                    hint.contains(&format!("argument {number} ({name})")),
                    "{hint}"
                );
            }
        }
    }
}
