//! Reading the output lines of kalyx 0.2.0 into the display model.

use std::ops::Range;

use kosmo_math_model::display::{
    Answer, Content, DisplayItem, ErrorKind, Frame, LimitAmount, LimitExceeded, LimitId, LineKind,
    Location, TextPlace, Unreadable, ValueKind,
};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Item, Place, Snapshot, Start, Writing, linear_text};

use crate::span::map_span_from;

/// The number of fields of each kind of line.
const VALUE_FIELDS: usize = 5;
const STATE_FIELDS: usize = 5;
const ERROR_FIELDS: usize = 11;
const ANSWER_FIELDS: usize = 8;
const ERROR_AT_FIELDS: usize = 12;

/// Reads an output line of kalyx 0.2.0 into the display item of a result.
///
/// `line` holds the bytes that `kalyx::command::serialize` wrote for a
/// request, its final line feed included. `versions` are the versions of
/// that request, and `snapshot` is the snapshot whose linear text it
/// carried. The item always carries `versions`, whatever the line holds.
///
/// That text must be the one that [`convert`](crate::convert) writes, which
/// reads the snapshot from [`Start::Input`]. An operation whose input is read
/// from another start symbol, such as an inequality, has its line read by
/// [`RequestLines::read_output_line`], also when it has no operand beside its
/// input: here its error would lie on other items or be unreadable.
///
/// The line is read as the output lines of kalyx 0.2.0 are written: UTF-8,
/// fields separated by tabs and one final line feed, with no other ASCII
/// control character; decimal numbers without a sign or leading zeros; and
/// the versions of the request echoed in the second to fourth fields.
///
/// - A value line gives its display text, which is printable ASCII, and a
///   state line the name of its state, which may be a state that kalyx
///   0.2.0 does not have.
/// - An answer line gives the kind of its value, its display text, its
///   condition and its assumptions. A condition `-` or `true` and
///   assumptions `-` say nothing and are left out. Anything else is kept,
///   for every kind of value, so that no condition is lost.
/// - An error line gives its kind. A `ResourceLimit` also gives its limit,
///   scope, allowed value and amount; the other kinds that [`ErrorKind`]
///   names have `-` in these fields. A kind that it does not name, a new
///   kind of a later version, is kept by its name, and these fields are not
///   read. The span is mapped into `snapshot` by
///   [`map_span`](crate::map_span), so the error lies on the items of the
///   line that kalyx read, never on a later state of the line being edited.
///   The message is not read: its wording is not part of kalyx's interface.
/// - An `error-at` line is an error line with a location, which says in
///   which operand and in which calculation inside the request the error
///   is. Its span is mapped when that text is the input. The span in the text
///   of another operand is kept as it is: `snapshot` does not hold that
///   text. [`RequestLines::read_output_line`] has the lines of the operands
///   and maps it too.
///
///   [`RequestLines::read_output_line`]: crate::RequestLines::read_output_line
/// - Any other line gives [`Content::Unreadable`] with the reason, among
///   them a line of another kind, an answer whose value has a kind that
///   [`ValueKind`] does not have, a line that echoes other versions and an
///   error whose span does not lie in the linear text of `snapshot`.
///
/// It never panics.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe `kosmo-math-kalyx::read_output_line` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn read_output_line(line: &[u8], versions: Versions, snapshot: &Snapshot) -> DisplayItem {
    read_line_from(line, versions, snapshot, Start::Input)
}

/// Reads an output line as [`read_output_line`] does, for a request whose input
/// is the line of `snapshot` read from the start symbol `start`.
pub(crate) fn read_line_from(
    line: &[u8],
    versions: Versions,
    snapshot: &Snapshot,
    start: Start,
) -> DisplayItem {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-kalyx::read_output_line");
    let content = content_of(line, versions, snapshot, start).unwrap_or_else(Content::Unreadable);
    DisplayItem { versions, content }
}

/// What a line shows, or why it cannot be read.
fn content_of(
    line: &[u8],
    versions: Versions,
    snapshot: &Snapshot,
    start: Start,
) -> Result<Content, Unreadable> {
    let line = std::str::from_utf8(line).map_err(|_| Unreadable::NotUtf8)?;
    let line = line.strip_suffix('\n').ok_or(Unreadable::Unterminated)?;
    if line
        .bytes()
        .any(|byte| byte != b'\t' && byte.is_ascii_control())
    {
        return Err(Unreadable::ControlCharacter);
    }
    let fields: Vec<&str> = line.split('\t').collect();
    let (kind, expected) = match fields.first().copied() {
        Some("value") => (LineKind::Value, VALUE_FIELDS),
        Some("state") => (LineKind::State, STATE_FIELDS),
        Some("error") => (LineKind::Error, ERROR_FIELDS),
        Some("answer") => (LineKind::Answer, ANSWER_FIELDS),
        Some("error-at") => (LineKind::ErrorAt, ERROR_AT_FIELDS),
        _ => return Err(Unreadable::UnknownKind),
    };
    if fields.len() != expected {
        return Err(Unreadable::FieldCount {
            kind,
            found: fields.len(),
            expected,
        });
    }
    let [_, source, context, settings, rest @ ..] = fields.as_slice() else {
        return Err(Unreadable::Malformed);
    };
    let echoed = [number(source)?, number(context)?, number(settings)?];
    let requested = [
        versions.source.get(),
        versions.context.get(),
        versions.settings.get(),
    ];
    if echoed != requested {
        return Err(Unreadable::OtherVersions);
    }
    match (kind, rest) {
        (LineKind::Value, &[text]) if is_display_text(text) => Ok(Content::Value(text.to_string())),
        (LineKind::State, &[name]) if is_name(name) => Ok(Content::State(name.to_string())),
        (LineKind::Answer, &[kind, text, condition, assumptions]) if is_display_text(text) => {
            let kind = ValueKind::from_name(kind)
                .filter(|&kind| kind != ValueKind::Term)
                .ok_or(Unreadable::UnknownValueKind)?;
            Ok(Content::Answer(Answer {
                kind,
                text: text.to_string(),
                // The condition that always holds.
                condition: detail(condition)?.filter(|text| text != "true"),
                assumptions: detail(assumptions)?,
            }))
        }
        (LineKind::Error, &[kind, span, limit, scope, allowed, amount, _message]) => {
            let kind = error_kind(kind, [limit, scope, allowed, amount])?;
            let place = place_of(snapshot, start, span_of(span)?)?;
            Ok(Content::Error {
                kind,
                place,
                characters: characters_of(snapshot, start, place),
            })
        }
        (
            LineKind::ErrorAt,
            &[
                kind,
                span,
                limit,
                scope,
                allowed,
                amount,
                _message,
                location,
            ],
        ) => {
            let kind = error_kind(kind, [limit, scope, allowed, amount])?;
            let span = span_of(span)?;
            let location = location_of(location)?;
            let mut characters = None;
            let place = if location.is_input() {
                let place = place_of(snapshot, start, span)?;
                characters = characters_of(snapshot, start, place);
                TextPlace::Input(place)
            } else if span.as_ref().is_some_and(|span| span.start > span.end) {
                // The text is not here to compare the span with, but a span
                // that runs backwards is in no text.
                return Err(Unreadable::Malformed);
            } else {
                TextPlace::Operand(span)
            };
            Ok(Content::ErrorAt {
                kind,
                location,
                place,
                characters,
            })
        }
        _ => Err(Unreadable::Malformed),
    }
}

/// A condition or assumptions, or `None` for the field `-`.
fn detail(field: &str) -> Result<Option<String>, Unreadable> {
    match field {
        "-" => Ok(None),
        text if is_display_text(text) => Ok(Some(text.to_string())),
        _ => Err(Unreadable::Malformed),
    }
}

/// The place of a span in the line of `snapshot` that was read from `start`.
fn place_of(
    snapshot: &Snapshot,
    start: Start,
    span: Option<Range<usize>>,
) -> Result<Place, Unreadable> {
    map_span_from(snapshot, start, span).map_err(|outside| Unreadable::SpanOutside {
        span: outside.span,
        len: outside.len,
    })
}

/// The characters that `place` is about in the line of `snapshot`, as the line
/// is shown when it is read from `start`; `None` for a line without templates.
pub(crate) fn characters_of(
    snapshot: &Snapshot,
    start: Start,
    place: Place,
) -> Option<Range<usize>> {
    let mut items = snapshot.items().iter();
    if !items.any(|item| matches!(item, Item::Template(..))) {
        return None;
    }
    linear_text(&snapshot.content(), start, Writing::Shown).characters(place)
}

/// A location, `operand>name#operand>...`. An error in the input itself has
/// an error line, so its location `0` is not one.
fn location_of(field: &str) -> Result<Location, Unreadable> {
    let mut parts = field.split('>');
    let operand = number(parts.next().unwrap_or_default())?;
    let frames = parts
        .map(|frame| {
            let (name, operand) = frame.split_once('#').ok_or(Unreadable::Malformed)?;
            if !is_operation(name) {
                return Err(Unreadable::Malformed);
            }
            Ok(Frame {
                name: name.to_string(),
                operand: number(operand)?,
            })
        })
        .collect::<Result<Vec<Frame>, Unreadable>>()?;
    if operand == 0 && frames.is_empty() {
        return Err(Unreadable::Malformed);
    }
    Ok(Location { operand, frames })
}

/// The kind of an error, by its name and the fields `limits`: the limit, the
/// scope, the allowed value and the amount of a `ResourceLimit`.
fn error_kind(name: &str, limits: [&str; 4]) -> Result<ErrorKind, Unreadable> {
    if name == "ResourceLimit" {
        let [limit, scope, allowed, amount] = limits;
        return Ok(ErrorKind::ResourceLimit(limit_exceeded(
            limit, scope, allowed, amount,
        )?));
    }
    let kind = fault(name)?;
    let known = !matches!(kind, ErrorKind::Other(_));
    if known && limits != ["-"; 4] {
        return Err(Unreadable::Malformed);
    }
    Ok(kind)
}

/// The kind of an error other than `ResourceLimit`, by its name.
fn fault(name: &str) -> Result<ErrorKind, Unreadable> {
    Ok(match name {
        "Cancelled" => ErrorKind::Cancelled,
        "DeadlineExceeded" => ErrorKind::DeadlineExceeded,
        "Syntax" => ErrorKind::Syntax,
        "UnknownSymbol" => ErrorKind::UnknownSymbol,
        "DivisionByZero" => ErrorKind::DivisionByZero,
        "NonIntegerExponent" => ErrorKind::NonIntegerExponent,
        "NotPolynomial" => ErrorKind::NotPolynomial,
        "Unsupported" => ErrorKind::Unsupported,
        "Internal" => ErrorKind::Internal,
        "OutsideDomain" => ErrorKind::OutsideDomain,
        "VariableMismatch" => ErrorKind::VariableMismatch,
        "InvalidInterval" => ErrorKind::InvalidInterval,
        "ContradictoryAssumptions" => ErrorKind::ContradictoryAssumptions,
        "InvalidBinding" => ErrorKind::InvalidBinding,
        other if is_name(other) => ErrorKind::Other(other.to_string()),
        _ => return Err(Unreadable::Malformed),
    })
}

/// The limit, scope, allowed value and amount of a `ResourceLimit`.
fn limit_exceeded(
    limit: &str,
    scope: &str,
    allowed: &str,
    amount: &str,
) -> Result<LimitExceeded, Unreadable> {
    let limit = if let Some(name) = inside(limit, "Field") {
        is_field_name(name).then(|| LimitId::Field(name.to_string()))
    } else if let Some(name) = inside(limit, "Parameter") {
        is_escaped(name).then(|| LimitId::Parameter(name.to_string()))
    } else {
        None
    };
    let scope = match scope {
        "-" => None,
        name if is_name(name) => Some(name.to_string()),
        _ => return Err(Unreadable::Malformed),
    };
    let amount = if let Some(n) = inside(amount, "Used") {
        LimitAmount::Used(number(n)?)
    } else if let Some(n) = inside(amount, "Required") {
        LimitAmount::Required(number(n)?)
    } else if let Some(n) = inside(amount, "Bound") {
        LimitAmount::Bound(number(n)?)
    } else {
        return Err(Unreadable::Malformed);
    };
    Ok(LimitExceeded {
        limit: limit.ok_or(Unreadable::Malformed)?,
        scope,
        allowed: number(allowed)?,
        amount,
    })
}

/// What `field` holds in brackets after `name`, as in `Field(max_work)`.
fn inside<'f>(field: &'f str, name: &str) -> Option<&'f str> {
    field
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')
}

/// A `u64` written in decimal digits, without a sign or leading zeros.
fn number(field: &str) -> Result<u64, Unreadable> {
    let digits = !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit());
    if !digits || (field.len() > 1 && field.starts_with('0')) {
        return Err(Unreadable::Malformed);
    }
    field.parse().map_err(|_| Unreadable::Malformed)
}

/// A span, `start..end`, or `None` for `-`.
fn span_of(field: &str) -> Result<Option<Range<usize>>, Unreadable> {
    if field == "-" {
        return Ok(None);
    }
    let (start, end) = field.split_once("..").ok_or(Unreadable::Malformed)?;
    let offset = |text: &str| usize::try_from(number(text)?).map_err(|_| Unreadable::Malformed);
    Ok(Some(offset(start)?..offset(end)?))
}

/// Whether `text` is display text: printable ASCII, not empty.
fn is_display_text(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| matches!(byte, b' '..=b'~'))
}

/// Whether `name` is the name of a kind, a state or a scope: ASCII letters
/// and digits, not empty.
fn is_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Whether `name` is the name of an operation: a lowercase ASCII letter,
/// then such letters, digits and hyphens.
fn is_operation(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Whether `name` is the name of a field of the limits, such as `max_work`.
fn is_field_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Whether `name` is escaped as kalyx escapes the name of a parameter:
/// every backslash starts `\\`, `\t`, `\n`, `\r` or `\x` with two lowercase
/// hexadecimal digits. The line holds no ASCII control character; the
/// escapes stand for those bytes and for the backslash.
fn is_escaped(name: &str) -> bool {
    let mut bytes = name.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            continue;
        }
        match bytes.next() {
            Some(b'\\' | b't' | b'n' | b'r') => {}
            Some(b'x') => {
                let hex = |byte: Option<u8>| matches!(byte, Some(b'0'..=b'9' | b'a'..=b'f'));
                if !(hex(bytes.next()) && hex(bytes.next())) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests;
