//! Formula conversion between kosmo's editing structure of formulas and
//! kalyx 0.2.0, the computer algebra library, and the reading of kalyx's
//! output lines into the display model of results. This is the only crate
//! of kosmo that depends on kalyx directly.
//!
//! - [`convert`] writes a complete line as linear text in the grammar of
//!   kalyx 0.2.0. A call is written as typed, also one outside that grammar,
//!   such as the call of a name that kalyx does not know. For an incomplete
//!   or invalid line it writes no text and gives the holes or the invalid
//!   part instead, so nothing is computed from it. [`convert_from`] does the
//!   same for a line that is read from another start symbol, such as a
//!   condition or a binding.
//! - [`map_span`] maps the span of a kalyx error, a range of bytes of that
//!   text, back to the items of the line, to a position between them or to
//!   the whole line, and [`map_span_from`] does so for a line that is read from
//!   another start symbol.
//! - [`RequestLines`] holds the lines of a request: its input, which can be a
//!   condition, as for an inequality, and the operands beside it, if it has
//!   any, such as the bindings of a substitution. It converts each of them into
//!   the request, reads the output line of that request and maps an error in
//!   any of them back to its line. [`input_start`] says from which start symbol
//!   the input of an operation is read.
//! - [`read_back`] reads the display text of a kalyx value back into a
//!   separate line, from which a copy can be inserted into the line being
//!   edited, or says why the value cannot be reused; [`read_back_as`] does so
//!   for a value of any kind, from the start symbol of that kind, and
//!   [`read_back_in_templates`] with a template for each division, power, root,
//!   absolute value and piecewise value.
//! - [`read_output_line`] reads an output line of kalyx, a value with its
//!   condition, a state or an error, into the display item of a result, with
//!   the versions of its request and its error placed in the submitted
//!   snapshot, which was converted by [`convert`].
//! - [`KalyxPreparer`] and [`KalyxRunner`] are the two halves of the kalyx
//!   runner, which the host stub of the job layer `kosmo-jobs` uses to
//!   execute the requests of each job with kalyx.
//!
//! ```
//! use kosmo_math_kalyx::{Place, convert, map_span};
//! use kosmo_math_model::{EditBuffer, Fragment};
//!
//! let mut line = EditBuffer::new();
//! line.insert_text(".5+1./0")?;
//! let snapshot = line.snapshot();
//! assert_eq!(convert(&snapshot)?, "0.5+1/0");
//!
//! // kalyx 0.2.0 reports the division by zero at the bytes 4..7 of the
//! // text, `1/0`, which come from the items 3..7 of the line, `1./0`.
//! let division = Fragment::new(snapshot.root(), 3..7).ok_or("a forward range")?;
//! assert_eq!(map_span(&snapshot, Some(4..7))?, Place::Fragment(division));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The output line of that error, read for the request of the snapshot,
//! is shown on those items:
//!
//! ```
//! use kosmo_math_kalyx::read_output_line;
//! use kosmo_math_model::EditBuffer;
//! use kosmo_math_model::display::Freshness;
//! use kosmo_math_model::version::Versions;
//!
//! let mut line = EditBuffer::new();
//! line.insert_text(".5+1./0")?;
//! let snapshot = line.snapshot();
//! let versions = Versions {
//!     source: snapshot.version(),
//!     ..Versions::default()
//! };
//! let output = b"error\t1\t0\t0\tDivisionByZero\t4..7\t-\t-\t-\t-\tdivision by zero\n";
//! let item = read_output_line(output, versions, &snapshot);
//! assert_eq!(
//!     item.lines(Freshness::Current),
//!     ["error (source 1, settings 0): DivisionByZero at items 3..7"]
//! );
//! # Ok::<(), kosmo_math_model::Rejected>(())
//! ```

//!
//! A job of the job layer runs the text of a snapshot with kalyx on the
//! host stub's worker thread, and its output line reads back into the
//! display item of its result. The runner reads a fork of the clock that
//! the job layer was built with. The example starts the host stub's worker
//! thread, so it is compiled but not run; the tests in `tests/` run jobs
//! this way:
//!
//! ```no_run
//! use kosmo_jobs::stub::HostStub;
//! use kosmo_jobs::{JobClock, JobLayer, Operation, Request, Submission, TerminalState};
//! use kosmo_math_kalyx::{KalyxPreparer, KalyxRunner, convert, read_output_line};
//! use kosmo_math_model::EditBuffer;
//! use kosmo_math_model::display::Content;
//! use kosmo_math_model::version::Versions;
//!
//! struct Still;
//! impl JobClock for Still {
//!     fn now(&mut self) -> u64 { 0 }
//!     fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
//! }
//!
//! let clock = Still;
//! let stub = HostStub::new(KalyxPreparer::new(), KalyxRunner::new(clock.fork()))?;
//! let mut layer = JobLayer::new(stub, Box::new(clock));
//! let session = layer.open_session()?;
//!
//! let mut line = EditBuffer::new();
//! line.insert_text("1/3+1/6")?;
//! let snapshot = line.snapshot();
//! let versions = Versions {
//!     source: snapshot.version(),
//!     ..Versions::default()
//! };
//! let request = Request::new(Operation::Eval, "", convert(&snapshot)?);
//! let id = layer.submit(Submission::new(session, versions, request))?;
//! let terminal = layer.wait(id).ok_or("no terminal state")?;
//! assert_eq!(terminal.record().state(), TerminalState::Completed);
//! let output = terminal.record().lines().first().ok_or("no line")?;
//! let item = read_output_line(output, versions, &snapshot);
//! assert_eq!(item.content, Content::Value("1/2".to_string()));
//! layer.shutdown();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

mod conversion;
mod output;
mod read_back;
mod request_lines;
mod runner;
mod span;

pub use conversion::{NotConverted, convert, convert_from};
pub use kosmo_math_model::Place;
pub use output::read_output_line;
pub use read_back::{NotReusable, read_back, read_back_as, read_back_in_templates};
pub use request_lines::{LineNotConverted, OperandRole, OutsideRequest, RequestLines, input_start};
pub use runner::{JobFlag, KalyxPreparer, KalyxRunner};
pub use span::{SpanOutside, map_span, map_span_from};
