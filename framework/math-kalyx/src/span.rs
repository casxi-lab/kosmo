//! The mapping of the span of a kalyx error back into the line whose text
//! kalyx read.

use std::fmt;
use std::ops::Range;

use kosmo_math_model::{Place, Snapshot, Start, Writing, linear_text};

/// A span that does not lie in the linear text of the line: it runs
/// backwards or ends past the end of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpanOutside {
    /// The span, as given.
    pub span: Range<usize>,
    /// The length of the text in bytes.
    pub len: usize,
}

impl fmt::Display for SpanOutside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the span {}..{} does not lie in the {} bytes of the text",
            self.span.start, self.span.end, self.len
        )
    }
}

impl std::error::Error for SpanOutside {}

/// Maps the span of a kalyx error back into the line of `snapshot`.
///
/// The span is the half-open range of byte offsets that an error line of
/// kalyx 0.2.0 gives, into the linear text of the line: the text that
/// [`convert`](crate::convert) writes for it. [`map_span_from`] takes a span of
/// the text of a line that is read from another start symbol. A line that is
/// not complete is never converted; its span is taken over the line written by
/// the same rules, which for a line without numbers that start or end with a
/// point is the line itself.
///
/// The text is made of parts, one for each token and each space of the
/// line, and for each sign and bracket that a template is written with. A
/// non-empty span maps by parts: its start goes to the first item of the part
/// that holds its first byte, and its end to the end of the part that holds
/// its last byte. So a span over a number covers all its items, the point
/// that conversion left out or wrote a `0` before included, and a non-empty
/// span that starts or ends inside a part grows to the edges of that part.
/// kalyx 0.2.0 reports spans that start and end at the edges of tokens. A
/// span inside a slot gives items of the slot, and one that reaches over the
/// edge of a slot whole templates.
///
/// `None`, an error without a span, maps to the whole line, and a
/// non-empty span to the fragment of the items it covers. An empty span
/// always maps to a position: at the edge of a part the position there, or
/// the nearest one before it, and inside a part the position before the part.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe `kosmo-math-kalyx::map_span` of
/// `kosmo-testkit`; without it no probe code is compiled.
pub fn map_span(snapshot: &Snapshot, span: Option<Range<usize>>) -> Result<Place, SpanOutside> {
    map_span_from(snapshot, Start::Input, span)
}

/// Maps the span of a kalyx error back into the line of `snapshot` that is read
/// from `start`, by the rules of [`map_span`]: the span lies in the text that
/// [`convert_from`](crate::convert_from) writes with the same start symbol. The
/// texts can differ, because a condition that starts with a template can have
/// a pair of brackets more.
///
/// With the feature `call-probes`, which only the command line turns on,
/// each call records the call probe of [`map_span`].
pub fn map_span_from(
    snapshot: &Snapshot,
    start: Start,
    span: Option<Range<usize>>,
) -> Result<Place, SpanOutside> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-kalyx::map_span");
    let Some(span) = span else {
        return Ok(Place::Line);
    };
    let text = linear_text(&snapshot.content(), start, Writing::Converted);
    text.place(&span).ok_or_else(|| SpanOutside {
        len: text.text().len(),
        span,
    })
}

#[cfg(test)]
mod tests;
