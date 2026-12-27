//! The heads of calls in a value that were checked against the grammar of
//! kalyx 0.2.0, calls with arguments of each form, and how kalyx reads a text.

use std::ops::Range;

use kalyx::syntax::{parse_binding, parse_condition, parse_real_set};
use kalyx::{ErrorKind, FaultKind, Limits, parse};

use super::context;

/// What an argument has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Value,
    Condition,
    /// A bare name.
    Name,
    Binding,
    /// A set of real numbers, only as a whole line.
    Set,
}
use Form::{Binding, Condition, Name, Set, Value};

/// The functions and operators of kalyx 0.2.0 that stand in a value, with
/// their arguments.
pub const VALUE_HEADS: [(&str, &[Form]); 17] = [
    ("sin", &[Value]),
    ("cos", &[Value]),
    ("tan", &[Value]),
    ("asin", &[Value]),
    ("acos", &[Value]),
    ("atan", &[Value]),
    ("exp", &[Value]),
    ("log", &[Value]),
    ("sqrt", &[Value]),
    ("abs", &[Value]),
    ("rootn", &[Value, Value]),
    ("root", &[Value, Value]),
    ("croot", &[Value, Value]),
    ("piecewise", &[Condition, Value, Value]),
    ("derivative", &[Value, Name, Value]),
    ("substitute", &[Value, Binding]),
    ("substitute", &[Value, Binding, Binding]),
];

pub const SYNTAX: ErrorKind = ErrorKind::Fault(FaultKind::Syntax);

/// How kalyx's reading of `text` as `form` ends.
pub fn reading(text: &str, form: Form) -> Result<(), (ErrorKind, Option<Range<usize>>)> {
    let mut context = context(Limits::new());
    let read = match form {
        // kalyx reads a bare name as a value.
        Value | Name => parse(text, &mut context).map(drop),
        Condition => parse_condition(text, &mut context).map(drop),
        Binding => parse_binding(text, &mut context).map(drop),
        Set => parse_real_set(text, &mut context).map(drop),
    };
    read.map_err(|error| {
        let span = error.span().map(|span| span.start()..span.end());
        (error.kind(), span)
    })
}

/// A call of `head` with an argument of each of `forms`, which has a comma
/// only between two of them.
pub fn call(head: &str, forms: &[Form]) -> String {
    let argument = |(index, form): (usize, &Form)| match form {
        Condition => "1 > 0".to_string(),
        Name => "x".to_string(),
        Binding => format!("x_{index} = 1"),
        Value | Set => "1".to_string(),
    };
    let arguments: Vec<String> = forms.iter().enumerate().map(argument).collect();
    format!("{head}({})", arguments.join(", "))
}
