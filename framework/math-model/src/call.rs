//! Which call the cursor is in.

use crate::parse::{function, is_name_char};
use crate::structure::{Content, Item, Position};

/// A function whose arguments are being written, and one of these arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallAtCursor {
    /// The name of the function.
    pub function: &'static str,
    /// The number of the argument, counted from 0. It can be beyond the arguments
    /// that the function takes.
    pub argument: usize,
}

impl Content {
    /// The innermost call of a known function around the position `at`.
    pub(crate) fn call_at(&self, mut at: Position) -> Option<CallAtCursor> {
        loop {
            let before = self.block(at.block)?.get(..at.index)?;
            if let Some(call) = open_call(before) {
                return Some(call);
            }
            let (template, argument) = self.around(at.block)?;
            let item = self.block(template.block)?.get(template.index);
            if let Some(Item::Template(_, kind)) = item
                && let Some(function) = kind.function()
            {
                return Some(CallAtCursor { function, argument });
            }
            at = template;
        }
    }
}

/// The last call of a known function in `items` whose bracket is still open at
/// their end.
fn open_call(items: &[Item]) -> Option<CallAtCursor> {
    let (mut closed, mut argument) = (0_usize, 0);
    for (index, item) in items.iter().enumerate().rev() {
        match *item {
            Item::Char(')') => closed += 1,
            Item::Char('(') if closed > 0 => closed -= 1,
            Item::Char('(') => {
                if let Some(function) = items.get(..index).and_then(head_at_the_end) {
                    return Some(CallAtCursor { function, argument });
                }
                argument = 0;
            }
            Item::Char(',') if closed == 0 => argument += 1,
            _ => {}
        }
    }
    None
}

/// The known function whose name stands at the end of `items`, in front of any
/// spaces.
fn head_at_the_end(items: &[Item]) -> Option<&'static str> {
    let mut name: Vec<char> = items
        .iter()
        .rev()
        .skip_while(|item| **item == Item::Char(' '))
        .map_while(|item| match *item {
            Item::Char(c) if is_name_char(c) => Some(c),
            _ => None,
        })
        .collect();
    // Digits in front of a name are a number of their own.
    while name.last().is_some_and(char::is_ascii_digit) {
        name.pop();
    }
    name.reverse();
    function(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::EditBuffer;
    use crate::template::TemplateKind;

    /// The call at the cursor behind `text`, whose `/`, `^` and names with a
    /// template are typed as characters or, with `typed`, as in two dimensions. An
    /// arrow moves the cursor.
    fn call(text: &str, typed: bool) -> Option<(&'static str, usize)> {
        let mut line = EditBuffer::new();
        for c in text.chars() {
            match c {
                '⇒' => line.move_right(),
                '⇐' => line.move_left(),
                _ if typed => line.type_char(c).unwrap(),
                _ => line.insert_char(c).unwrap(),
            }
            if typed && c == '(' {
                line.complete_function().unwrap();
            }
        }
        line.call_at_cursor()
            .map(|call| (call.function, call.argument))
    }

    #[test]
    fn a_call_has_the_cursor_between_its_brackets() {
        for (text, expected) in [
            // Not in the name, and not behind the bracket.
            ("", None),
            ("sin", None),
            ("sin(", Some(("sin", 0))),
            ("sin(x", Some(("sin", 0))),
            ("sin(x)", None),
            ("1+sin(x)*2", None),
            ("rootn(8,", Some(("rootn", 1))),
            ("rootn(8, 3", Some(("rootn", 1))),
            // What stands behind the cursor does not count.
            ("rootn(8, 3)⇐", Some(("rootn", 1))),
            ("rootn(8, 3)⇐⇐⇐⇐", Some(("rootn", 0))),
            ("1+sin(x)*2⇐⇐⇐", Some(("sin", 0))),
            ("sin(x)⇐⇐⇐", None),
            // Spaces before the bracket, and a number before the name.
            ("root (p, ", Some(("root", 1))),
            ("2sin(", Some(("sin", 0))),
            ("1.5sin(", Some(("sin", 0))),
            // Other names.
            ("xsin(", None),
            ("x2sin(", None),
            ("a_sin(", None),
            ("f(x, ", None),
            ("(1, ", None),
        ] {
            assert_eq!(call(text, false), expected, "{text}");
        }
    }

    #[test]
    fn the_innermost_known_call_counts() {
        for (text, expected) in [
            ("rootn(sin(x", Some(("sin", 0))),
            ("rootn(sin(x)", Some(("rootn", 0))),
            ("rootn(sin(x), ", Some(("rootn", 1))),
            ("derivative(root(p, 1), x, ", Some(("derivative", 2))),
            // Brackets without a name, an unknown name and one of a condition.
            ("root(2*(x, 1", Some(("root", 0))),
            ("root(p, f(1, 2", Some(("root", 1))),
            ("piecewise(and(x > 0, x < 1", Some(("piecewise", 0))),
            // What cannot be read has a call too.
            ("root(1++, )*, ", None),
            ("root(1+*, ,", Some(("root", 2))),
        ] {
            assert_eq!(call(text, false), expected, "{text}");
        }
    }

    #[test]
    fn an_argument_can_be_one_too_many() {
        assert_eq!(call("sin(1, 2", false), Some(("sin", 1)));
        let text = "substitute(x*y, x = 1, y = ";
        assert_eq!(call(text, false), Some(("substitute", 2)));
    }

    #[test]
    fn a_slot_of_a_function_is_its_argument() {
        for kind in TemplateKind::ALL {
            let mut line = EditBuffer::new();
            line.insert_template(*kind).unwrap();
            let block = line.cursor().block;
            let template = line.slot(block).unwrap().template;
            assert_eq!(template.index, 0);
            // In reading order, with the numbers in the order of the arguments.
            line.move_to_start();
            for &argument in kind.reading_order() {
                line.move_right();
                let expected = kind
                    .function()
                    .map(|function| CallAtCursor { function, argument });
                assert_eq!(line.call_at_cursor(), expected, "{kind:?}");
            }
            line.move_right();
            assert_eq!(line.call_at_cursor(), None, "{kind:?}");
        }
    }

    #[test]
    fn fractions_and_exponents_belong_to_the_call_around_them() {
        for (text, expected) in [
            ("sin(1/", Some(("sin", 0))),
            ("root(p, x^", Some(("root", 1))),
            // The bracket stands before the fraction, in the block around it.
            ("abs(1/x^", Some(("abs", 0))),
            ("1/", None),
            ("sqrt(sin(1/2", Some(("sin", 0))),
            ("sqrt(sin(1/2)+", Some(("sqrt", 0))),
            ("rootn(1/2⇒, ", Some(("rootn", 1))),
        ] {
            assert_eq!(call(text, true), expected, "{text}");
        }
    }
}
