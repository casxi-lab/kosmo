//! What the locked kalyx reads from the display text of a value.

use kalyx::syntax::{parse_condition, parse_real_set};
use kalyx::{Request, parse};
use kosmo_math_model::Start;
use kosmo_math_model::display::ValueKind;

use super::values::output_of;
use super::{Checked, context, wide};

/// The mark of a column that has nothing to say.
pub const NONE: &str = "-";

/// The kind and the display text of the value that `output` shows, without
/// the condition and the assumptions of an answer.
pub fn value(output: &str) -> Option<(&str, &str)> {
    let fields: Vec<&str> = output.split('\t').collect();
    match *fields.as_slice() {
        ["value", _, _, _, text] => Some((ValueKind::Term.name(), text)),
        ["answer", _, _, _, kind, text, _, _] => Some((kind, text)),
        _ => None,
    }
}

/// The display text of what the locked kalyx reads from `text` where `start`
/// is read, or `-` when it reads nothing, both under wide limits.
pub fn term(text: &str, start: Start) -> Checked<String> {
    let mut context = context(wide());
    let display = match start {
        Start::Condition => {
            parse_condition(text, &mut context).map(|term| term.display(&mut context))
        }
        Start::RealSet => {
            parse_real_set(text, &mut context).map(|set| set.format_display(&mut context))
        }
        _ => parse(text, &mut context).map(|term| term.display(&mut context)),
    };
    display.map_or_else(|_| Ok(NONE.to_string()), |display| Ok(display?))
}

/// The display text of the value that the locked kalyx reads from `text`, a
/// value of the kind `kind`, under wide limits.
pub fn value_again(kind: ValueKind, text: &str) -> Checked<Option<String>> {
    // An operation that gives a value of the kind as it is. No operation
    // takes a field or an element alone: the text of an element has both.
    let plain = |operation: &str| Request::new(operation, "", text);
    let element = |field: &str, element: &str| {
        Request::new("field-element", "", element).with_operand("field", field)
    };
    let request = match kind {
        ValueKind::Term => return Ok(Some(term(text, Start::Input)?)),
        ValueKind::FunctionValue => plain("fexpr"),
        ValueKind::RealAlgebraic => plain("alg"),
        ValueKind::ComplexAlgebraic => plain("complex"),
        ValueKind::RealSet => plain("set"),
        ValueKind::NumberField => element(text, "a"),
        ValueKind::FieldElement => {
            let parts = text.strip_prefix("field_element(");
            let parts = parts.and_then(|parts| parts.strip_suffix(')')?.rsplit_once(", "));
            let (field, value) = parts.ok_or("a field and an element")?;
            element(field, value)
        }
        kind => return Err(format!("not read back: {kind:?}").into()),
    };
    let output = output_of(&request)?;
    let output = std::str::from_utf8(&output)?.trim_end_matches('\n');
    // A field is read as the field of an element.
    let given = match kind {
        ValueKind::NumberField => ValueKind::FieldElement,
        kind => kind,
    };
    let again = value(output).filter(|(name, _)| *name == given.name());
    let again = again.map(|(_, text)| text);
    Ok(match kind {
        ValueKind::NumberField => again
            .and_then(|text| text.strip_prefix("field_element(")?.strip_suffix(", a)"))
            .map(str::to_string),
        _ => again.map(str::to_string),
    })
}
