//! Conversion of a complete line into the linear text that kalyx 0.2.0
//! reads.

use std::fmt;

use kosmo_math_model::{Completeness, Hole, Invalid, Snapshot, Start, Writing, linear_text, parse};

/// Why a line was not converted: it is not complete, so no text is
/// written for it and nothing is computed from it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotConverted {
    /// The line misses something: its holes in reading order, as the
    /// editing structure derives them.
    Incomplete(Vec<Hole>),
    /// The first part of the line that makes it invalid.
    Invalid(Invalid),
}

impl fmt::Display for NotConverted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotConverted::Incomplete(holes) => match holes.as_slice() {
                [one] => write!(
                    f,
                    "the line is incomplete: it has a hole at position {}",
                    one.position.index
                ),
                holes => write!(f, "the line is incomplete: it has {} holes", holes.len()),
            },
            NotConverted::Invalid(invalid) => {
                let range = invalid.fragment.range();
                write!(
                    f,
                    "the line is invalid at items {}..{}",
                    range.start, range.end
                )
            }
        }
    }
}

impl std::error::Error for NotConverted {}

/// The linear text of a complete line: the text that kalyx 0.2.0 reads for
/// it, or the holes or the invalid part of a line that is not complete.
///
/// The text is the line's characters as they were typed, spaces included,
/// with two changes to numbers: a number that starts with a point gets a
/// `0` before it, so `.5` is written `0.5`, and a number that ends with a
/// point loses it, so `1.` is written `1`. Calls, their arguments and the
/// reserved names `pi`, `i` and `undefined` are written as they are. A
/// fraction is written as a division and a superscript as a power, with
/// brackets around a slot that is not a single operand, or that is an exponent
/// with an exponent of its own, and around the whole where kalyx would read
/// other operations without them. A root, an absolute value and a piecewise
/// value are written as calls. The section "Linear text" of
/// `docs/features/math/two-dimensional-editing.md` states the rules.
///
/// kalyx 0.2.0 reads `pi` and `i` as constants and a call of one of its
/// functions, such as `sin(x)` or `rootn(8, 3)`, as that function. It reads
/// `undefined` too, and gives an error when it evaluates it. The calls of a
/// complete line have the arguments that the function takes, each of the
/// form that it reads. A call of a name that kalyx does not know, a reserved
/// name included, is a syntax error at that name, and a reserved name in the
/// place of a variable, as in `derivative(x, pi, 1)`, is unsupported. A
/// complete line has no juxtaposition, no unary plus and only ASCII
/// characters, so apart from these two the text uses only the grammar of
/// kalyx 0.2.0.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe `kosmo-math-kalyx::convert` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn convert(snapshot: &Snapshot) -> Result<String, NotConverted> {
    convert_from(snapshot, Start::Input)
}

/// The linear text of a line that is complete from the start symbol `start`,
/// by the rules of [`convert`], which reads a line from [`Start::Input`]:
/// `x > 0` is a complete condition and `x = 2` a complete binding, and
/// neither is a complete input.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe of [`convert`].
pub fn convert_from(snapshot: &Snapshot, start: Start) -> Result<String, NotConverted> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-kalyx::convert");
    match parse(&snapshot.content(), start).completeness() {
        Completeness::Complete => {
            Ok(linear_text(&snapshot.content(), start, Writing::Converted).into_text())
        }
        Completeness::Incomplete(holes) => Err(NotConverted::Incomplete(holes)),
        Completeness::Invalid(invalid) => Err(NotConverted::Invalid(invalid)),
    }
}

#[cfg(test)]
mod tests;
