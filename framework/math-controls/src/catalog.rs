//! The catalog of the functions, the constants and the operations of kalyx, and
//! how each is written.

mod table;

pub use table::{CONSTANTS, Constant, FUNCTIONS, Function, OPERATIONS, Operation, Presence};

impl Function {
    /// How a call of the function is written, with the names of its parameters,
    /// such as `rootn(x, n)`. An ellipsis stands behind a parameter that can
    /// come again.
    pub fn signature(&self) -> String {
        let more = if self.repeats { ", ..." } else { "" };
        format!("{}({}{more})", self.name, self.parameters.join(", "))
    }

    /// The name of the parameter `number`, counted from 0; `None` when the
    /// function takes fewer.
    pub fn parameter(&self, number: usize) -> Option<&'static str> {
        let last = self.parameters.last().filter(|_| self.repeats);
        self.parameters.get(number).or(last).copied()
    }
}

impl Operation {
    /// The name of the operation and what it works on, such as
    /// `count-roots <variable> <input> [<lower>] [<upper>]`. An operand in
    /// square brackets can be left out, and an ellipsis stands behind one that
    /// can come again. No line is written like this: the name of an operation is
    /// no part of an expression.
    pub fn signature(&self) -> String {
        let mut signature = self.name.to_owned();
        if self.variable {
            signature.push_str(" <variable>");
        }
        if self.input {
            signature.push_str(" <input>");
        }
        for (role, presence) in self.operands {
            signature.push_str(&match presence {
                Presence::One => format!(" <{role}>"),
                Presence::Optional => format!(" [<{role}>]"),
                Presence::Any => format!(" [<{role}>...]"),
                Presence::Several => format!(" <{role}>..."),
            });
        }
        signature
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use kosmo_ui::{Catalog, Locale};

    use super::*;

    #[test]
    fn a_signature_says_what_can_be_left_out_and_what_can_come_again() {
        let function = |name| FUNCTIONS.iter().find(|row| row.name == name).unwrap();
        assert_eq!(function("sin").signature(), "sin(z)");
        assert_eq!(function("rootn").signature(), "rootn(x, n)");
        assert_eq!(
            function("derivative").signature(),
            "derivative(expression, variable, order)"
        );
        assert_eq!(
            function("substitute").signature(),
            "substitute(expression, name = value, ...)"
        );
        let operation = |name| OPERATIONS.iter().find(|row| row.name == name).unwrap();
        for (name, expected) in [
            ("eval", "eval <input>"),
            (
                "count-roots",
                "count-roots <variable> <input> [<lower>] [<upper>]",
            ),
            ("poly-ring", "poly-ring <variables> <monomial_order>"),
            ("subs", "subs <input> <binding>..."),
            ("f-subs", "f-subs <input> [<scope>] [<binding>...]"),
        ] {
            assert_eq!(operation(name).signature(), expected);
        }
    }

    /// Each row has an explanation and a domain in both languages, and no text
    /// is without a row.
    #[test]
    fn each_row_is_explained() {
        let names = |kind: &str, names: Vec<&str>| -> Vec<String> {
            names.iter().map(|name| format!("{kind}.{name}")).collect()
        };
        let mut keys: Vec<String> = Vec::new();
        keys.extend(names("function", FUNCTIONS.map(|row| row.name).into()));
        keys.extend(names("constant", CONSTANTS.map(|row| row.name).into()));
        keys.extend(names("operation", OPERATIONS.map(|row| row.name).into()));
        assert_eq!(keys.len(), 16 + 2 + 65);
        let mut expected: BTreeSet<String> = keys.iter().cloned().collect();
        assert_eq!(expected.len(), keys.len(), "a name is there twice");
        let templates = [
            "fraction",
            "superscript",
            "square_root",
            "nth_root",
            "absolute_value",
            "piecewise",
        ];
        expected.extend(names("template", templates.into()));
        expected.extend(names("domain", FUNCTIONS.map(|row| row.domain).into()));
        expected.extend(names("domain", CONSTANTS.map(|row| row.domain).into()));
        expected.extend(names("domain", OPERATIONS.map(|row| row.domain).into()));
        for locale in [Locale::En, Locale::De] {
            let texts = Catalog::functions(locale).unwrap();
            let found: BTreeSet<String> = texts.keys().map(str::to_owned).collect();
            assert_eq!(found, expected, "{locale:?}");
        }
    }

    #[test]
    fn a_function_has_parameters_and_each_operation_other_roles() {
        for function in FUNCTIONS {
            assert!(!function.parameters.is_empty(), "{}", function.name);
        }
        for operation in OPERATIONS {
            let roles: BTreeSet<&str> = operation.operands.iter().map(|(role, _)| *role).collect();
            assert_eq!(roles.len(), operation.operands.len(), "{}", operation.name);
        }
        assert_eq!(
            OPERATIONS
                .iter()
                .filter(|row| row.terminal.is_some())
                .count(),
            12
        );
    }
}
