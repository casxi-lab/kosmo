//! The entries of the history, the pending value of a submission, and what
//! preparing and accepting a submission and delivering a terminal state
//! give.

use core::fmt;

use kosmo_jobs::{Operation, StopReason, Terminal, TerminalState};
use kosmo_math_kalyx::{LineNotConverted, NotConverted, RequestLines};
use kosmo_math_model::Snapshot;
use kosmo_math_model::display::{Content, DisplayItem};
use kosmo_math_model::version::{Judgement, Versions};

use crate::back::{BackColumn, NoValue};
use crate::group::{GroupId, Members, Role};

/// A submission that the job layer has not answered yet: the snapshots of
/// the lines that it was converted from, its three versions, its operation
/// and its variable, from [`Scratchpad::prepare`](crate::Scratchpad::prepare)
/// or [`Scratchpad::prepare_with_operands`](crate::Scratchpad::prepare_with_operands).
///
/// The Scratchpad keeps no pending submissions; whoever submits keeps this
/// value until the job layer answers and hands it to
/// [`Scratchpad::accept`](crate::Scratchpad::accept) with the answer. Only
/// these two build one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    lines: RequestLines,
    versions: Versions,
    operation: Operation,
    variable: String,
    /// Whether an approximate job goes with the exact one.
    pub(crate) pair: bool,
}

impl Pending {
    pub(crate) fn new(
        lines: RequestLines,
        versions: Versions,
        operation: Operation,
        variable: &str,
    ) -> Pending {
        Pending {
            lines,
            versions,
            operation,
            variable: variable.to_string(),
            pair: false,
        }
    }

    /// The snapshot of the line that the submission was converted from.
    pub const fn input(&self) -> &Snapshot {
        self.lines.input()
    }

    /// That line with the lines of the operands beside it.
    pub const fn lines(&self) -> &RequestLines {
        &self.lines
    }

    /// The versions of the submission: the source version of its snapshot
    /// and the context and settings versions of the Scratchpad when it was
    /// prepared.
    pub const fn versions(&self) -> Versions {
        self.versions
    }

    /// The operation of its request.
    pub const fn operation(&self) -> Operation {
        self.operation
    }

    /// The variable of its request.
    pub fn variable(&self) -> &str {
        &self.variable
    }

    /// The number of its jobs.
    pub const fn jobs(&self) -> usize {
        if self.pair { 2 } else { 1 }
    }
}

/// One column of an entry: the exact result, the approximate one, or the
/// polar form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Column {
    /// The submission had no job for this column, and no back-computation
    /// has given it a value.
    Absent,
    /// The terminal state of its job has not been delivered.
    Pending,
    /// Its job ended, or a back-computation gave it this value.
    Ended(Outcome),
}

impl Column {
    /// The outcome of its job, once it has ended.
    pub const fn outcome(&self) -> Option<&Outcome> {
        match self {
            Column::Ended(outcome) => Some(outcome),
            Column::Absent | Column::Pending => None,
        }
    }

    /// Whether its job has not ended.
    pub const fn is_pending(&self) -> bool {
        matches!(self, Column::Pending)
    }

    /// Whether it holds a value.
    pub fn has_value(&self) -> bool {
        self.outcome().is_some_and(Outcome::is_value)
    }
}

/// What an entry keeps of the back-computations of a column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tries {
    /// Why the latest one that was queued gave no value.
    no_value: Option<NoValue>,
    /// Whether an approximation was tried in vain, so none is queued
    /// automatically.
    in_vain: bool,
}

/// One entry of the history: an accepted submission, found by the identity
/// of its group, with the snapshots and the versions it was prepared from,
/// and a column for the outcome of each of its jobs.
///
/// An entry is a snapshot of its own: editing the current line, reusing the
/// entry and later results change none of its input, operands, versions,
/// operation and variable, and the outcome of each job is written once. Only
/// a back-computation replaces the value of the approximate column, or gives
/// the polar one its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    members: Members,
    lines: RequestLines,
    versions: Versions,
    operation: Operation,
    variable: String,
    exact: Column,
    approximate: Column,
    polar: Column,
    approximate_tries: Tries,
    polar_tries: Tries,
}

impl Entry {
    pub(crate) fn new(members: Members, pending: Pending) -> Entry {
        let approximate = if members.pair {
            Column::Pending
        } else {
            Column::Absent
        };
        Entry {
            members,
            lines: pending.lines,
            versions: pending.versions,
            operation: pending.operation,
            variable: pending.variable,
            exact: Column::Pending,
            approximate,
            polar: Column::Absent,
            approximate_tries: Tries::default(),
            polar_tries: Tries::default(),
        }
    }

    /// The identity of its group.
    pub const fn id(&self) -> GroupId {
        self.members.id
    }

    /// The jobs of its group.
    pub(crate) const fn members(&self) -> Members {
        self.members
    }

    /// The snapshot of the line that was submitted.
    pub const fn input(&self) -> &Snapshot {
        self.lines.input()
    }

    /// That line with the lines of the operands that were submitted with it.
    pub const fn lines(&self) -> &RequestLines {
        &self.lines
    }

    /// The versions of the submission.
    pub const fn versions(&self) -> Versions {
        self.versions
    }

    /// The operation of its request.
    pub const fn operation(&self) -> Operation {
        self.operation
    }

    /// The variable of its request.
    pub fn variable(&self) -> &str {
        &self.variable
    }

    /// The column of the exact result, which every entry has.
    pub const fn exact(&self) -> &Column {
        &self.exact
    }

    /// The column of the approximate result.
    pub const fn approximate(&self) -> &Column {
        &self.approximate
    }

    /// The column of the polar form, which only a back-computation fills.
    pub const fn polar(&self) -> &Column {
        &self.polar
    }

    /// The column that a back-computation of `column` fills.
    pub const fn column(&self, column: BackColumn) -> &Column {
        match column {
            BackColumn::Approximate => &self.approximate,
            BackColumn::Polar => &self.polar,
        }
    }

    /// Why the latest back-computation of `column` that was queued gave no
    /// value.
    pub(crate) const fn no_value(&self, column: BackColumn) -> Option<&NoValue> {
        self.tries(column).no_value.as_ref()
    }

    /// Whether an approximation for `column` was tried in vain.
    pub(crate) const fn was_in_vain(&self, column: BackColumn) -> bool {
        self.tries(column).in_vain
    }

    const fn tries(&self, column: BackColumn) -> &Tries {
        match column {
            BackColumn::Approximate => &self.approximate_tries,
            BackColumn::Polar => &self.polar_tries,
        }
    }

    const fn tries_mut(&mut self, column: BackColumn) -> &mut Tries {
        match column {
            BackColumn::Approximate => &mut self.approximate_tries,
            BackColumn::Polar => &mut self.polar_tries,
        }
    }

    /// The bytes that the entry counts in the limit of the history: its lines,
    /// the input and the operands, as an undo step counts a line, which is 64
    /// bytes, 16 more for each item and 64 more for each template; and the bytes
    /// of the variable, of the output line of each result, and of the reason why
    /// a back-computation gave no value.
    pub fn bytes(&self) -> usize {
        let operands = self.lines.operands().iter().map(|(_, line)| line.bytes());
        let columns = [&self.exact, &self.approximate, &self.polar];
        let results = columns
            .into_iter()
            .filter_map(|column| Some(column.outcome()?.bytes));
        let tries = [&self.approximate_tries, &self.polar_tries];
        let reasons = tries
            .into_iter()
            .filter_map(|tries| Some(tries.no_value.as_ref()?.bytes()));
        let lines = self.input().bytes() + operands.sum::<usize>();
        lines + self.variable.len() + results.chain(reasons).sum::<usize>()
    }

    /// How its exact job ended, once the terminal state was delivered;
    /// `None` until then.
    pub const fn outcome(&self) -> Option<&Outcome> {
        self.exact.outcome()
    }

    /// Whether a job of its group has not ended.
    pub const fn is_pending(&self) -> bool {
        self.exact.is_pending() || self.approximate.is_pending()
    }

    /// Writes the outcome of `terminal`, of the job with the role `role`,
    /// into its column; false, changing nothing, when that job has an
    /// outcome already.
    pub(crate) fn finish(&mut self, role: Role, terminal: &Terminal) -> bool {
        let column = match role {
            Role::Exact => &mut self.exact,
            Role::Approximate => &mut self.approximate,
        };
        if !column.is_pending() {
            return false;
        }
        let outcome = Outcome::read(terminal, self.operation, &self.lines, self.versions);
        self.approximate_tries.in_vain |= role == Role::Approximate && !outcome.is_value();
        *column = Column::Ended(outcome);
        true
    }

    /// Writes the value `outcome` of a back-computation in the place of the
    /// whole column.
    pub(crate) fn replace(&mut self, column: BackColumn, outcome: Outcome) {
        *match column {
            BackColumn::Approximate => &mut self.approximate,
            BackColumn::Polar => &mut self.polar,
        } = Column::Ended(outcome);
    }

    /// Notes why a back-computation of `column` gave no value; the column
    /// stays as it is.
    pub(crate) fn note_no_value(&mut self, column: BackColumn, reason: NoValue) {
        self.tries_mut(column).no_value = Some(reason);
    }

    /// Forgets why an earlier back-computation of `column` gave no value,
    /// because another is queued.
    pub(crate) fn forget_no_value(&mut self, column: BackColumn) {
        self.tries_mut(column).no_value = None;
    }

    /// Notes that `column` was tried in vain.
    pub(crate) fn note_in_vain(&mut self, column: BackColumn) {
        self.tries_mut(column).in_vain = true;
    }
}

/// How a job of an entry ended: its terminal state and stop, whether it
/// failed with an internal error, and the display item read from its output
/// line, if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    state: TerminalState,
    stop: Option<StopReason>,
    internal_error: bool,
    /// In a box, so that a column without an outcome is small.
    item: Option<Box<DisplayItem>>,
    /// The bytes of the output line, or 0 without one.
    bytes: usize,
}

impl Outcome {
    /// The outcome of `terminal`. A job of the Scratchpad has one request,
    /// so its terminal record delivers at most one line, which is read
    /// against the operation, the snapshots and the versions of the submission.
    pub(crate) fn read(
        terminal: &Terminal,
        operation: Operation,
        lines: &RequestLines,
        versions: Versions,
    ) -> Outcome {
        let record = terminal.record();
        let line = record.lines().first();
        Outcome {
            state: record.state(),
            stop: record.stop(),
            internal_error: record.internal_error(),
            item: line.map(|line| Box::new(lines.read_output_line(operation, line, versions))),
            bytes: line.map_or(0, Vec::len),
        }
    }

    /// The terminal state of the job.
    pub const fn state(&self) -> TerminalState {
        self.state
    }

    /// The stop of the job, as its terminal record keeps it.
    pub const fn stop(&self) -> Option<StopReason> {
        self.stop
    }

    /// Whether the job failed with an internal error.
    pub const fn internal_error(&self) -> bool {
        self.internal_error
    }

    /// The display item of the job's output line: a value, a state, an
    /// error placed in the submitted line that it is about, the input or an
    /// operand, or a line that could not be read. `None` for a job that ended
    /// without a line, such as a cancelled one, one that failed with an
    /// internal error, or one whose deadline passed before its request ran.
    pub const fn item(&self) -> Option<&DisplayItem> {
        match &self.item {
            Some(item) => Some(item),
            None => None,
        }
    }

    /// Whether the job gave a value.
    pub fn is_value(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(|item| matches!(item.content, Content::Value(_) | Content::Answer(_)))
    }
}

/// What [`Scratchpad::deliver`](crate::Scratchpad::deliver) did with a
/// terminal state.
#[must_use = "the judgement says whether the result is the current one"]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Delivery {
    /// The judgement of the result against the Scratchpad's current
    /// versions and latest submission when it was delivered. The results of
    /// both jobs of a pair are judged as results of their group. A
    /// back-computation is never the latest submission, so its result is
    /// never judged current.
    pub judgement: Judgement,
    /// Where the terminal state went.
    pub destination: Destination,
    /// The entry of the job, for a back-computation the entry that it was
    /// for, unless the terminal state was discarded. The entry may have been
    /// deleted, so [`kept_entry`](crate::Scratchpad::kept_entry) finds it. When
    /// its own result takes the history beyond its bytes, an old entry can be
    /// evicted at once, and `kept_entry` then gives `None`.
    pub entry: Option<GroupId>,
    /// The column that the job was to fill when it was a back-computation,
    /// and `None` for a job of a submission. The end of a back-computation is
    /// no reason to [`want`](crate::Scratchpad::want) another one.
    pub back: Option<BackColumn>,
}

/// Where a delivered terminal state went.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    /// Into its column of the entry of its group, which had no outcome
    /// before, or into the entry that a back-computation was for: its value
    /// into the column, or the reason why it gave none beside it, unless
    /// another was queued for the column since.
    Entry,
    /// Toward the discard count: no entry is of its job's group, neither in
    /// the history nor among the deleted ones that can come back, because the
    /// entry was evicted or the job was never accepted here; or the entry that
    /// a back-computation was for was evicted.
    Discarded,
    /// Nowhere: its column has an outcome already, which stays.
    AlreadyFinished,
}

/// Why [`Scratchpad::prepare`](crate::Scratchpad::prepare) built no
/// submission. Nothing changed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPrepared {
    /// The line converts, but the variable is longer than
    /// [`MAX_VARIABLE_BYTES`](crate::MAX_VARIABLE_BYTES).
    VariableTooLong {
        /// The length of the given variable in bytes.
        bytes: usize,
    },
    /// The line is not converted: it is empty or incomplete, with its holes,
    /// or invalid, with its first invalid part.
    NotConverted(NotConverted),
    /// The line converts, but the line of an operand beside it does not.
    Operand(LineNotConverted),
}

impl fmt::Display for NotPrepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotPrepared::VariableTooLong { bytes } => write!(
                f,
                "the variable has {bytes} bytes; a variable holds at most {} bytes",
                crate::MAX_VARIABLE_BYTES
            ),
            NotPrepared::NotConverted(reason) => write!(f, "{reason}"),
            NotPrepared::Operand(line) => write!(f, "{line}"),
        }
    }
}

impl core::error::Error for NotPrepared {}

/// Why [`Scratchpad::accept`](crate::Scratchpad::accept) appended no entry, or
/// why no back-computation runs after
/// [`Scratchpad::accept_back`](crate::Scratchpad::accept_back).
///
/// Nothing of the Scratchpad changed, but for a back-computation that the job
/// layer refused: that one goes back to the queue or is dropped.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotAccepted {
    /// The job layer refused the submission or the back-computation.
    Refused(kosmo_jobs::Rejected),
    /// The identity does not come after the last job that was accepted,
    /// of the latest submission or of a back-computation after it, so it is
    /// not a new group of the same job layer, as a second answer for one
    /// submission or an answer of another job layer gives. The job layer did
    /// accept those jobs, and they run on; unless they are the jobs of an
    /// entry already, the caller cancels them or takes their terminal states
    /// without delivering them here.
    NotAfterLatest {
        /// The identity that was given.
        id: GroupId,
        /// The identity of the latest accepted submission.
        latest: GroupId,
    },
    /// The answer is for a back-computation, and none waits for one.
    NoneWaiting,
}

impl fmt::Display for NotAccepted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotAccepted::Refused(rejected) => {
                write!(f, "the job layer refused the submission: {rejected}")
            }
            NotAccepted::NotAfterLatest { id, latest } => write!(
                f,
                "{id} is not a new submission; the latest accepted one is {latest}"
            ),
            NotAccepted::NoneWaiting => f.write_str("no back-computation waits for an answer"),
        }
    }
}

impl core::error::Error for NotAccepted {}
