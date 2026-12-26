//! Reading the display text of a kalyx value back into a line of its own.

use std::fmt;

use kosmo_math_model::display::ValueKind;
use kosmo_math_model::{Completeness, EditBuffer, Rejected, Snapshot, Start, parse};

use crate::NotConverted;

/// Why a value cannot be reused: it is of a kind that is not read back, or
/// its display text does not read back into a complete line. Nothing is
/// inserted anywhere.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotReusable {
    /// The text of a value of this kind is only shown and copied, whatever
    /// it holds.
    Kind(ValueKind),
    /// The editing structure rejected the text, for example as longer than
    /// one insertion may be.
    Rejected(Rejected),
    /// The text is a line that is not complete.
    NotComplete(NotConverted),
}

impl fmt::Display for NotReusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotReusable::Kind(kind) => write!(
                f,
                "the value cannot be reused: a value of the kind {} is only shown",
                kind.name()
            ),
            NotReusable::Rejected(rejected) => write!(f, "the value cannot be reused: {rejected}"),
            NotReusable::NotComplete(reason) => write!(f, "the value cannot be reused: {reason}"),
        }
    }
}

impl std::error::Error for NotReusable {}

/// Reads the display text of a value of kalyx 0.2.0 back into a separate
/// line, as a snapshot from which a copy can be inserted into the line
/// being edited.
///
/// The text is typed into a new editing buffer as one insertion, under the
/// limits of the editing structure, and the line must be complete. kalyx
/// 0.2.0 writes the value of an expression as text of its own grammar, so
/// kosmo reads the value of every line that it converts as a complete line,
/// and only a text that the editing structure rejects, such as one longer
/// than one insertion or nested deeper than a line may be, is not reusable;
/// the reason says why.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe `kosmo-math-kalyx::read_back` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn read_back(display_text: &str) -> Result<Snapshot, NotReusable> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-kalyx::read_back");
    read_back_from(display_text, Start::Input)
}

/// Reads the display text of a value of the kind `kind` back, as
/// [`read_back`] does for an expression, from the start symbol
/// [`ValueKind::start`] of that kind.
///
/// Seven of the 23 kinds are read back. The other 16 give
/// [`NotReusable::Kind`], also when the text happens to be an expression, as
/// that of a factorization is: the line would no longer say what it is.
///
/// The snapshot is complete from the start symbol of the kind, and
/// [`convert_from`](crate::convert_from) with the same start symbol gives
/// the display text again. kalyx does not read a set, a number field or an
/// element of one as an expression, so a copy of one does not go into a line
/// of expression input, also when that line would take its text as the call
/// of a function that it does not know: [`ValueKind::is_input`] says whether
/// a value goes there.
///
/// ```
/// use kosmo_math_kalyx::{NotReusable, convert_from, read_back_as};
/// use kosmo_math_model::Start;
/// use kosmo_math_model::display::ValueKind;
///
/// let set = read_back_as(ValueKind::RealSet, "union(Iio(0), Ioi(1))")?;
/// assert_eq!(
///     convert_from(&set, Start::RealSet).as_deref(),
///     Ok("union(Iio(0), Ioi(1))")
/// );
/// assert_eq!(
///     read_back_as(ValueKind::Factorization, "(-1 + t)*(1 + t)"),
///     Err(NotReusable::Kind(ValueKind::Factorization))
/// );
/// # Ok::<(), NotReusable>(())
/// ```
pub fn read_back_as(kind: ValueKind, display_text: &str) -> Result<Snapshot, NotReusable> {
    let start = kind.start().ok_or(NotReusable::Kind(kind))?;
    read_back_from(display_text, start)
}

/// Reads the display text of a value of the kind `kind` back, as
/// [`read_back_as`] does, with a fraction for each division, a superscript for
/// each power and a template for each call of `sqrt`, `rootn`, `abs` and
/// `piecewise`.
///
/// The line has the same operations as the text. The text is taken as it is
/// written: kalyx 0.2.0 shows `1/pi` as `pi^(-1)`, which is read as `pi` with
/// the exponent -1. A line in which slots, brackets and minus signs nest too
/// deep is not reusable; brackets around a slot, which go, do not count.
///
/// ```
/// use kosmo_math_kalyx::{NotReusable, convert, read_back_in_templates};
/// use kosmo_math_model::display::ValueKind;
/// use kosmo_math_model::{Item, TemplateKind};
///
/// let half = read_back_in_templates(ValueKind::Term, "1/2")?;
/// assert!(matches!(
///     half.items(),
///     [Item::Template(_, TemplateKind::Fraction)]
/// ));
/// assert_eq!(convert(&half).as_deref(), Ok("1/2"));
/// # Ok::<(), NotReusable>(())
/// ```
pub fn read_back_in_templates(
    kind: ValueKind,
    display_text: &str,
) -> Result<Snapshot, NotReusable> {
    let start = kind.start().ok_or(NotReusable::Kind(kind))?;
    match Snapshot::read_templates(display_text, start).map_err(NotReusable::Rejected)? {
        Some(snapshot) => Ok(snapshot),
        // The text is not complete: this says what is wrong with it.
        None => read_back_from(display_text, start),
    }
}

/// Types `text` into a line of its own, which must be complete from `start`.
fn read_back_from(text: &str, start: Start) -> Result<Snapshot, NotReusable> {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(text).map_err(NotReusable::Rejected)?;
    let snapshot = buffer.snapshot();
    match parse(&snapshot.content(), start).completeness() {
        Completeness::Complete => Ok(snapshot),
        Completeness::Incomplete(holes) => {
            Err(NotReusable::NotComplete(NotConverted::Incomplete(holes)))
        }
        Completeness::Invalid(invalid) => {
            Err(NotReusable::NotComplete(NotConverted::Invalid(invalid)))
        }
    }
}

#[cfg(test)]
mod tests;
