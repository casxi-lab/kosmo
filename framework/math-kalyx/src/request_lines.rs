//! The lines of a request: that of its input and those of its operands, each
//! with the snapshot from which its text is converted and into which its
//! errors are mapped.

use std::fmt;
use std::ops::Range;

use kosmo_jobs::{Operand, Operation, Request};
use kosmo_math_model::display::{Content, DisplayItem, TextPlace, Unreadable};
use kosmo_math_model::version::Versions;
use kosmo_math_model::{Place, Snapshot, Start};

use crate::output::{characters_of, read_line_from};
use crate::span::{SpanOutside, map_span_from};
use crate::{NotConverted, convert_from};

/// The start symbol from which the input of `operation` is read: a condition
/// for [`Operation::Ineq`], which solves one, and a value for every other
/// operation.
///
/// A line can be submitted when it is complete from this start symbol, and
/// its holes and its first invalid part are those that `parse` finds from it.
///
/// ```
/// use kosmo_jobs::Operation;
/// use kosmo_math_kalyx::input_start;
/// use kosmo_math_model::{Completeness, EditBuffer, parse};
///
/// let mut line = EditBuffer::new();
/// line.insert_text("x^2 > 2")?;
/// let snapshot = line.snapshot();
/// let read = |operation| parse(&snapshot.content(), input_start(operation));
/// assert_eq!(read(Operation::Ineq).completeness(), Completeness::Complete);
/// assert!(matches!(read(Operation::Eval).completeness(), Completeness::Invalid(_)));
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
pub const fn input_start(operation: Operation) -> Start {
    match operation {
        Operation::Ineq => Start::Condition,
        _ => Start::Input,
    }
}

/// What an operand is to its operation. kalyx knows it by its name.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OperandRole {
    /// A name and the value that takes its place, such as `x = 2`, read from
    /// [`Start::Binding`]: the operands of [`Operation::Subs`], of which there
    /// is at least one.
    Binding,
    /// The value of the variable, read from [`Start::Input`]: the one operand
    /// of [`Operation::At`].
    Point,
    /// The name of a property, such as `positive`, read from
    /// [`Start::Input`]: the one operand of [`Operation::Ask`]. kalyx knows
    /// which properties there are.
    Property,
    /// How wide the interval of a root may be, read from [`Start::Input`]: the
    /// one operand of [`Operation::Refine`].
    Width,
}

impl OperandRole {
    /// The name that kalyx gives the role.
    pub const fn name(self) -> &'static str {
        match self {
            OperandRole::Binding => "binding",
            OperandRole::Point => "point",
            OperandRole::Property => "property",
            OperandRole::Width => "width",
        }
    }

    /// The start symbol from which an operand with this role is read by the
    /// operations that kosmo submits. It is no part of the interface: kalyx
    /// reads other roles from a start symbol that the operation decides.
    const fn start(self) -> Start {
        match self {
            OperandRole::Binding => Start::Binding,
            OperandRole::Point | OperandRole::Property | OperandRole::Width => Start::Input,
        }
    }
}

/// A line of a request that is not complete, so that there is no request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineNotConverted {
    /// The operand of the line: 0 for the input, 1 for the first operand
    /// beside it.
    pub operand: usize,
    /// Why it was not converted.
    pub reason: NotConverted,
}

impl fmt::Display for LineNotConverted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.operand {
            0 => write!(f, "input: {}", self.reason),
            operand => write!(f, "operand {operand}: {}", self.reason),
        }
    }
}

impl std::error::Error for LineNotConverted {}

/// A place that the lines of a request do not have.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutsideRequest {
    /// The request has no such operand.
    Operand {
        /// The operand, as given.
        operand: usize,
        /// The number of operands beside the input.
        operands: usize,
    },
    /// The span does not lie in the text of the operand.
    Span(SpanOutside),
}

impl fmt::Display for OutsideRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutsideRequest::Operand { operand, operands } => write!(
                f,
                "there is no operand {operand}: the request has {operands} beside its input"
            ),
            OutsideRequest::Span(outside) => outside.fmt(f),
        }
    }
}

impl std::error::Error for OutsideRequest {}

/// The lines of a request, in the order of its operands: that of the input,
/// operand 0, and those of the operands beside it, from 1 on.
///
/// Each line is a snapshot. The request has the texts of these snapshots,
/// and an error is mapped into the same snapshot whose text kalyx read,
/// whatever has become of the edited line since.
///
/// ```
/// use kosmo_jobs::Operation;
/// use kosmo_math_kalyx::{OperandRole, Place, RequestLines};
/// use kosmo_math_model::{EditBuffer, Fragment, Snapshot};
///
/// fn line(text: &str) -> Result<Snapshot, kosmo_math_model::Rejected> {
///     let mut line = EditBuffer::new();
///     line.insert_text(text)?;
///     Ok(line.snapshot())
/// }
///
/// let value = line("x = .5/0")?;
/// let lines = RequestLines::new(line("x+1")?)
///     .with_operand(OperandRole::Binding, value.clone());
/// let request = lines.request(Operation::Subs, "")?;
/// assert_eq!(request.operands()[0].text(), "x = 0.5/0");
///
/// // kalyx reports the division by zero at the bytes 4..9 of operand 1.
/// let division = Fragment::new(value.root(), 4..8).ok_or("a forward range")?;
/// let place = lines.map_span(Operation::Subs, 1, Some(4..9))?;
/// assert_eq!(place, Place::Fragment(division));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestLines {
    input: Snapshot,
    operands: Vec<(OperandRole, Snapshot)>,
}

impl RequestLines {
    /// The lines of a request with the input `input` and no operand beside
    /// it.
    pub const fn new(input: Snapshot) -> RequestLines {
        RequestLines {
            input,
            operands: Vec::new(),
        }
    }

    /// These lines with the line `line` of an operand with the role `role`
    /// after them.
    #[must_use]
    pub fn with_operand(mut self, role: OperandRole, line: Snapshot) -> RequestLines {
        self.operands.push((role, line));
        self
    }

    /// The line of the input. Its source version is that of the request:
    /// the operands belong to one request only, so theirs are not used.
    pub const fn input(&self) -> &Snapshot {
        &self.input
    }

    /// The lines of the operands beside the input with their roles, in
    /// order. The first of them, at index 0, is operand 1: operand 0 is the
    /// input.
    pub fn operands(&self) -> &[(OperandRole, Snapshot)] {
        &self.operands
    }

    /// The line of operand `operand`, which is 0 for the input.
    pub fn line(&self, operand: usize) -> Option<&Snapshot> {
        match operand.checked_sub(1) {
            None => Some(&self.input),
            Some(index) => self.operands.get(index).map(|(_, line)| line),
        }
    }

    /// The line of operand `operand` with the start symbol that it is read
    /// from in a request of `operation`.
    fn read_line(&self, operation: Operation, operand: usize) -> Option<(Start, &Snapshot)> {
        match operand.checked_sub(1) {
            None => Some((input_start(operation), &self.input)),
            Some(index) => {
                let (role, line) = self.operands.get(index)?;
                Some((role.start(), line))
            }
        }
    }

    /// The request of `operation` with `variable` on the linear text of
    /// these lines, or the first of them that is not complete. The input is
    /// read from the start symbol that [`input_start`] gives and each operand
    /// from that of its role.
    ///
    /// Whether the operation takes these operands is left to kalyx. The
    /// request of lines without operands is that of
    /// [`Request::new`] on the text that [`convert_from`] writes.
    pub fn request(
        &self,
        operation: Operation,
        variable: impl Into<String>,
    ) -> Result<Request, LineNotConverted> {
        let failed = |operand| move |reason| LineNotConverted { operand, reason };
        let input = convert_from(&self.input, input_start(operation)).map_err(failed(0))?;
        let mut request = Request::new(operation, variable, input);
        for (index, (role, line)) in self.operands.iter().enumerate() {
            let text = convert_from(line, role.start()).map_err(failed(index + 1))?;
            request = request.with_operand(Operand::new(role.name(), text));
        }
        Ok(request)
    }

    /// Maps the span of a kalyx error in operand `operand`, 0 for the input,
    /// back into the line of that operand, as [`map_span_from`] maps it into a
    /// single line. An error without a span is about the whole line of the
    /// operand.
    ///
    /// `operation` is that of the [request](RequestLines::request) which gave
    /// the error: it says from which start symbol the input was read.
    ///
    /// The span must be one of the text of that operand. The span of an output
    /// line can also be one of the text of an operand of a calculation inside
    /// the request: [`RequestLines::read_output_line`] tells the two apart.
    pub fn map_span(
        &self,
        operation: Operation,
        operand: usize,
        span: Option<Range<usize>>,
    ) -> Result<Place, OutsideRequest> {
        let (start, line) = self
            .read_line(operation, operand)
            .ok_or(OutsideRequest::Operand {
                operand,
                operands: self.operands.len(),
            })?;
        map_span_from(line, start, span).map_err(OutsideRequest::Span)
    }

    /// Reads an output line of kalyx 0.2.0 for the request of `operation` on
    /// these lines, as [`read_output_line`](crate::read_output_line) reads it
    /// for the snapshot of the input, and places an error in an operand in the
    /// line of that operand.
    ///
    /// The place is [`TextPlace::OperandLine`] when the error is in the text
    /// of an operand itself, also when a calculation inside the request read
    /// that text as its input. Which text any other operand of such a
    /// calculation has, the output line does not say, so the place stays
    /// [`TextPlace::Operand`]. A line that names an operand which the request
    /// does not have gives [`Unreadable::Malformed`], and one whose span ends
    /// past the text of its operand [`Unreadable::SpanOutside`]. A span that
    /// runs backwards gives the first reason beside the input and the second
    /// in it.
    pub fn read_output_line(
        &self,
        operation: Operation,
        line: &[u8],
        versions: Versions,
    ) -> DisplayItem {
        let mut item = read_line_from(line, versions, &self.input, input_start(operation));
        if let Content::ErrorAt {
            location,
            place,
            characters,
            ..
        } = &mut item.content
            && let TextPlace::Operand(span) = place
        {
            let operand = usize::try_from(location.operand).unwrap_or(usize::MAX);
            match self.read_line(operation, operand) {
                None => item.content = Content::Unreadable(Unreadable::Malformed),
                Some((start, line)) if location.frames.iter().all(|frame| frame.operand == 0) => {
                    match map_span_from(line, start, span.take()) {
                        Ok(found) => {
                            *characters = characters_of(line, start, found);
                            *place = TextPlace::OperandLine(found);
                        }
                        Err(SpanOutside { span, len }) => {
                            item.content =
                                Content::Unreadable(Unreadable::SpanOutside { span, len });
                        }
                    }
                }
                Some(_) => {}
            }
        }
        item
    }
}

#[cfg(test)]
mod tests;
