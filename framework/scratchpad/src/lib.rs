//! The Scratchpad: one line of formula input, the submission of the line as
//! a versioned group of one or two jobs, a bounded history of what was
//! submitted with the results, and the reuse of inputs and results of the
//! history in the line.
//! All of its state is in memory: it reads and writes no file and refers to
//! no document.
//!
//! A [`Scratchpad`] holds the current line, an editing buffer of
//! `kosmo-math-model`, and passes each editing operation on to it; it never
//! hands out the buffer itself, so the source version only increases. It is
//! the region whose current versions and latest accepted submission judge
//! each result, as `kosmo_math_model::version::judge` does.
//!
//! A submission takes two steps, because the job layer answers it apart
//! from building it:
//!
//! 1. [`Scratchpad::prepare`] converts the current line into one request of
//!    the job layer `kosmo-jobs`, and gives a [`Prepared`] value: the jobs to
//!    submit, here one, and a [`Pending`] value with the snapshot and the
//!    versions it was converted from. It changes nothing; an incomplete or
//!    invalid line gives its holes or its invalid part instead, and a variable
//!    longer than [`MAX_VARIABLE_BYTES`] is not submitted.
//!    [`Scratchpad::prepare_with_operands`] does the same for a request that
//!    has operands beside the current line, and
//!    [`Prepared::with_approximate`] adds a second job that approximates.
//!    The jobs of one submission are a group, a [`GroupRequest`], which
//!    [`GroupRequest::submit`] hands to the job layer: all of them or none.
//! 2. Once the job layer has answered, [`Scratchpad::accept`] takes the
//!    pending value with the answer. An accepted submission becomes the
//!    latest one and appends an [`Entry`] to the history, found by its
//!    [`GroupId`], with a [`Column`] for the result of each job; a refused
//!    one changes nothing.
//!
//! The Scratchpad holds no job layer: whoever holds the job layer submits,
//! waits or polls, and hands each terminal state to
//! [`Scratchpad::deliver`], which writes it into its column of the entry of
//! its group. The history keeps at most [`MAX_HISTORY_ENTRIES`] entries, which
//! count at most [`MAX_HISTORY_BYTES`] together, and evicts the oldest; a
//! terminal state whose entry was evicted counts toward the discard count.
//! [`Scratchpad::reuse`] inserts a copy of a range of an entry's input, or of
//! its value read back into a line, at the cursor.
//! [`Scratchpad::delete_entry`] and [`Scratchpad::clear_history`] delete
//! entries, and [`Scratchpad::undo`] brings them back once the line has no edit
//! left to undo.
//!
//! An entry can be approximated later too, by a back-computation:
//! [`Scratchpad::ask`] and [`Scratchpad::want`] queue one, and
//! [`Scratchpad::next_back_computation`] gives the job to submit, whose answer
//! goes to [`Scratchpad::accept_back`]. [`Scratchpad::cancel_target`] says what
//! a cancellation by the user acts on, [`Scratchpad::cancel`] asks for it and
//! [`Scratchpad::take_cancels`] gives what is to be cancelled in the job
//! layer. [`Scratchpad::has_room`] says whether another job has a place there.
//!
//! The example runs one job on the controllable backend of the job layer,
//! which answers with the line that kalyx 0.2.0 writes for differentiating
//! `x^2` with respect to `x`, and reuses the result in the hole of `1/`:
//!
//! ```
//! use kosmo_jobs::controllable::{ControllableBackend, Plan};
//! use kosmo_jobs::{
//!     EchoedVersions, ErrorClass, JobClock, JobLayer, Limits, Operation, OutcomeKind,
//!     RequestReport,
//! };
//! use kosmo_math_kalyx::convert;
//! use kosmo_math_model::version::Judgement;
//! use kosmo_scratchpad::{Destination, Part, Scratchpad};
//!
//! struct Still;
//! impl JobClock for Still {
//!     fn now(&mut self) -> u64 { 0 }
//!     fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
//! }
//!
//! let line = b"value\t1\t0\t0\t2*x\n".to_vec();
//! let echo = EchoedVersions::new(1, 0, 0);
//! let report = RequestReport::new(OutcomeKind::Value, ErrorClass::NoError, Some(line), echo);
//! let mut backend = ControllableBackend::new();
//! backend.plan(0, Plan::new().request(report));
//! let mut layer = JobLayer::new(backend, Box::new(Still));
//! let session = layer.open_session()?;
//!
//! let mut pad = Scratchpad::new();
//! pad.insert_text("x^2")?;
//! let prepared = pad.prepare(session, Operation::Diff, "x", Limits::new(), None)?;
//! let submitted = prepared.group.submit(&mut layer)?;
//! let id = pad.accept(prepared.pending, Ok(submitted.group))?;
//! let terminal = layer.wait(submitted.jobs[0]).ok_or("no terminal state")?;
//! let delivery = pad.deliver(&terminal);
//! assert_eq!(delivery.judgement, Judgement::Current);
//! assert_eq!(delivery.destination, Destination::Entry);
//!
//! // Clearing the line is an edit of its own; then the result `2*x` fills
//! // the hole of `1/` in brackets.
//! pad.clear()?;
//! pad.insert_text("1/")?;
//! pad.reuse(id, Part::Result, 0..3)?;
//! assert_eq!(convert(&pad.line().snapshot())?, "1/(2*x)");
//! assert_eq!(pad.history().len(), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

mod back;
mod group;
mod history;
mod open;
mod removed;
mod reuse;
mod scratchpad;

#[cfg(test)]
mod test_jobs;

pub use back::{BackColumn, BackInput, BackState, NoExpression, NoValue, NotAsked};
pub use group::{GroupId, GroupRequest, Prepared, Submitted};
pub use history::{
    Column, Delivery, Destination, Entry, NotAccepted, NotPrepared, Outcome, Pending,
};
pub use kosmo_ui::UndoOutcome;
pub use open::CancelTarget;
pub use removed::Change;
pub use reuse::{NotReused, Part};
pub use scratchpad::Scratchpad;

/// The most entries of the history, those that were deleted and can come back
/// included. Accepting a submission when there are this many evicts the oldest
/// one, wherever it is.
///
/// They also count at most [`MAX_HISTORY_BYTES`] together, whichever comes
/// first.
pub const MAX_HISTORY_ENTRIES: usize = 32;

/// The most bytes that the entries of the history count together, those that
/// were deleted and can come back included: 4 MiB, as much as the undo steps of
/// a line. The newest entry stays whatever it counts.
///
/// [`Entry::bytes`] says what an entry counts. An acceptance and a terminal
/// state that take the entries beyond the bound evict the oldest ones.
pub const MAX_HISTORY_BYTES: usize = kosmo_ui::DEFAULT_UNDO_BYTES;

/// The most bytes of the variable of a submission. Preparing a complete
/// line with a longer variable gives [`NotPrepared::VariableTooLong`].
///
/// A variable is a name such as `x`. The bound is the 4,096 bytes that one
/// insertion into the line holds, as many as the longest line, so any name
/// that can be typed into the line fits.
pub const MAX_VARIABLE_BYTES: usize = 4096;
