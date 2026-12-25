//! Back-computations: approximations of entries that have a result already,
//! one at a time, with the queue of those that wait.

use core::fmt;

use kosmo_jobs::{JobId, Operation, Request};
use kosmo_math_kalyx::RequestLines;
use kosmo_math_model::display::{Content, ErrorKind};

use crate::group::GroupId;
use crate::history::Outcome;
use crate::open::Cancelling;

/// A column of an entry that a back-computation gives its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackColumn {
    /// The approximate result.
    Approximate,
    /// The polar form of a result that is not real.
    Polar,
}

/// What [`Scratchpad::next_back_computation`](crate::Scratchpad::next_back_computation)
/// submits for the entry, the column and the number of digits that it asks
/// about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackInput {
    /// This request.
    Submit {
        /// The request, with the number of digits in it.
        request: Request,
        /// The lines of its own text, against which its output line is read.
        lines: RequestLines,
    },
    /// Nothing yet: it stays at the front of the queue, and those behind it
    /// wait too.
    Wait,
    /// Nothing at all: it leaves the queue. The reason is why there is no
    /// expression to compute, and `None` when nothing has to be computed,
    /// because the column has as many digits already.
    Leave(Option<NoExpression>),
}

/// Why there is no expression from which an approximation of an entry can
/// be computed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoExpression {
    /// The result has no approximation.
    NoApproximation,
    /// The value of a name that the input uses has changed since.
    NameChanged,
}

impl fmt::Display for NoExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NoExpression::NoApproximation => "the result has no approximation",
            NoExpression::NameChanged => "a name in the input has another value now",
        })
    }
}

/// Why the latest back-computation of a column gave no value. It names a
/// kind and no place, because a place would lie in the text of the
/// back-computation, which is not the input of the entry.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoValue {
    /// It was cancelled.
    Cancelled,
    /// It ended in this mathematical state, such as `IterationLimit`.
    State(String),
    /// It ended with an error of this kind, which names the limit when it
    /// reached one.
    Error(ErrorKind),
    /// It failed without an output line that could be read.
    Failed,
    /// There was nothing to compute.
    NoExpression(NoExpression),
}

impl NoValue {
    /// The bytes of the words that it holds.
    pub(crate) fn bytes(&self) -> usize {
        match self {
            NoValue::State(state) => state.len(),
            NoValue::Error(kind) => kind.name().len(),
            NoValue::Cancelled | NoValue::Failed | NoValue::NoExpression(_) => 0,
        }
    }

    /// Why `outcome` is not a value.
    pub(crate) fn of(outcome: &Outcome) -> NoValue {
        match outcome.item().map(|item| &item.content) {
            Some(Content::State(state)) => NoValue::State(state.clone()),
            Some(Content::Error { kind, .. } | Content::ErrorAt { kind, .. }) => {
                NoValue::Error(kind.clone())
            }
            None if outcome.state() == kosmo_jobs::TerminalState::Cancelled => NoValue::Cancelled,
            _ => NoValue::Failed,
        }
    }
}

/// How the latest back-computation of a column stands, from
/// [`Scratchpad::back_state`](crate::Scratchpad::back_state).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackState {
    /// It waits in the queue.
    Queued {
        /// The number of digits that it is to have.
        digits: u32,
    },
    /// It has been submitted and has not ended.
    Running {
        /// The number of digits that it is to have.
        digits: u32,
    },
    /// It gave no value, and the column kept what it had.
    NoValue(NoValue),
}

/// Why [`Scratchpad::ask`](crate::Scratchpad::ask) queued nothing. Nothing
/// changed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotAsked {
    /// No entry of the history has the identity.
    NotInHistory(GroupId),
    /// The first approximation has not ended, or the exact job when the
    /// submission had no approximate one.
    FirstNotEnded,
}

impl fmt::Display for NotAsked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotAsked::NotInHistory(id) => write!(f, "{id} has no entry in the history"),
            NotAsked::FirstNotEnded => f.write_str("the first result has not ended"),
        }
    }
}

impl core::error::Error for NotAsked {}

/// Why a back-computation is cancelled, which decides what its entry keeps
/// of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The user cancelled it, a new submission was accepted or a display mode
    /// was left: the entry says that it was cancelled.
    Stopped,
    /// Another was queued for its column since, whether it was cancelled for
    /// that or before: the entry says what becomes of that one, and nothing of
    /// this one.
    Replaced,
    /// Its entry left the history, which is no word about the
    /// approximation: the entry keeps no trace of it.
    Gone,
}

/// A back-computation to submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) group: GroupId,
    pub(crate) column: BackColumn,
    pub(crate) digits: u32,
    /// Its place among those that the user asked for, or `None` when it
    /// was queued automatically.
    asked: Option<u64>,
}

impl Wanted {
    fn is_for(&self, group: GroupId, column: BackColumn) -> bool {
        self.group == group && self.column == column
    }

    /// Whether it goes before `other` in the queue: what the user asked for
    /// goes first, the latest request before the others, and then what was
    /// queued automatically, from the newest entry to the oldest.
    fn goes_before(&self, other: &Wanted) -> bool {
        match (self.asked, other.asked) {
            (None, None) => self.group > other.group,
            (at, other) => at > other,
        }
    }
}

/// The back-computation that was handed out and has not ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Running {
    pub(crate) wanted: Wanted,
    pub(crate) operation: Operation,
    pub(crate) lines: RequestLines,
    /// Its identity, once the job layer has answered.
    pub(crate) id: Option<GroupId>,
    pub(crate) cancel: Option<Cause>,
    cancelling: Cancelling,
}

/// The back-computation that runs and the queue of those that wait.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Back {
    running: Option<Running>,
    /// Front first, each at most once for a column.
    queue: Vec<Wanted>,
    /// The number of requests by the user so far.
    asked: u64,
    /// Whether the job layer refused the front since the last terminal
    /// state.
    held: bool,
}

impl Back {
    /// The one that was handed out and has not ended.
    pub(crate) const fn running(&self) -> Option<&Running> {
        self.running.as_ref()
    }

    /// The first of the queue, unless one runs or the front waits for a
    /// terminal state.
    pub(crate) fn next(&self) -> Option<Wanted> {
        let waits = self.running.is_some() || self.held;
        self.queue.first().copied().filter(|_| !waits)
    }

    /// Takes the front out of the queue.
    pub(crate) fn leave_front(&mut self) {
        self.queue.remove(0);
    }

    /// Hands out the front, with the operation and the lines of its request.
    pub(crate) fn hand_front(&mut self, operation: Operation, lines: RequestLines) {
        self.running = Some(Running {
            wanted: self.queue.remove(0),
            operation,
            lines,
            id: None,
            cancel: None,
            cancelling: Cancelling::No,
        });
    }

    /// Whether `job` is the one that runs.
    pub(crate) fn is_running(&self, job: JobId) -> bool {
        let id = self.running.as_ref().and_then(|running| running.id);
        id.is_some_and(|id| id.first() == job)
    }

    /// Whether one was handed out and has no answer yet.
    pub(crate) fn is_unanswered(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.id.is_none())
    }

    /// Notes the identity of the one that was handed out.
    pub(crate) fn accept(&mut self, id: GroupId) {
        if let Some(running) = &mut self.running {
            running.id = Some(id);
        }
    }

    /// Takes the running one out, because it has ended or was refused.
    pub(crate) fn finish(&mut self) -> Option<Running> {
        self.running.take()
    }

    /// Puts back what the job layer refused, as if it had never left the
    /// queue.
    pub(crate) fn put_back(&mut self, refused: Wanted) {
        self.queue(refused);
    }

    /// Puts `wanted` in its place in the queue. One that runs for the same
    /// column is replaced, and cancelled unless it is already.
    fn queue(&mut self, wanted: Wanted) {
        if let Some(running) = &mut self.running
            && running.wanted.is_for(wanted.group, wanted.column)
        {
            running.cancel = Some(Cause::Replaced);
            if !running.cancelling.asked() {
                running.cancelling = Cancelling::Asked;
            }
        }
        let first = |other: &&Wanted| !wanted.goes_before(other);
        let at = self.queue.iter().take_while(first).count();
        self.queue.insert(at, wanted);
    }

    /// Holds the queue until the next terminal state.
    pub(crate) fn hold(&mut self) {
        self.held = !self.queue.is_empty();
    }

    /// Lets the queue go on.
    pub(crate) fn release(&mut self) {
        self.held = false;
    }

    /// Queues what the user asks for, at the front, in place of any that
    /// waits for the same column. One that runs for it is cancelled.
    pub(crate) fn ask(&mut self, group: GroupId, column: BackColumn, digits: u32) {
        self.queue.retain(|wanted| !wanted.is_for(group, column));
        self.asked += 1;
        self.queue(Wanted {
            group,
            column,
            digits,
            asked: Some(self.asked),
        });
    }

    /// Queues one automatically.
    pub(crate) fn want(&mut self, group: GroupId, column: BackColumn, digits: u32) {
        self.queue(Wanted {
            group,
            column,
            digits,
            asked: None,
        });
    }

    /// Whether one runs for the column, not counting one whose cancellation
    /// was asked for.
    fn runs_for(&self, group: GroupId, column: BackColumn) -> bool {
        let runs =
            |running: &Running| running.wanted.is_for(group, column) && !running.cancelling.asked();
        self.running.as_ref().is_some_and(runs)
    }

    /// The one that waits for the column.
    fn waits_for(&self, group: GroupId, column: BackColumn) -> Option<&Wanted> {
        self.queue
            .iter()
            .find(|wanted| wanted.is_for(group, column))
    }

    /// Whether one runs or waits for the column.
    pub(crate) fn is_busy_with(&self, group: GroupId, column: BackColumn) -> bool {
        self.runs_for(group, column) || self.waits_for(group, column).is_some()
    }

    /// How the latest one for the column stands, while it has not ended. It is
    /// not the one that runs when that was replaced.
    pub(crate) fn state(&self, group: GroupId, column: BackColumn) -> Option<BackState> {
        if let Some(wanted) = self.waits_for(group, column) {
            let digits = wanted.digits;
            return Some(BackState::Queued { digits });
        }
        let running = self.running.as_ref()?;
        let latest = running.cancel != Some(Cause::Replaced);
        (latest && running.wanted.is_for(group, column)).then_some(BackState::Running {
            digits: running.wanted.digits,
        })
    }

    /// Whether a cancellation by the user has something to act on here.
    pub(crate) fn can_cancel(&self) -> bool {
        let runs = |running: &Running| !running.cancelling.asked();
        self.running.as_ref().is_some_and(runs) || !self.queue.is_empty()
    }

    /// Asks to cancel the running one and gives what it is for, unless none
    /// runs or its cancellation was asked for already, whose cause then stays.
    pub(crate) fn cancel(&mut self, cause: Cause) -> Option<Wanted> {
        let running = self.running.as_mut()?;
        if running.cancelling.asked() {
            return None;
        }
        running.cancelling = Cancelling::Asked;
        running.cancel = Some(cause);
        Some(running.wanted)
    }

    /// Empties the queue.
    pub(crate) fn empty(&mut self) {
        self.held = false;
        self.queue.clear();
    }

    /// Drops everything for the entry of `group`, which leaves the history:
    /// the queue goes on without it.
    pub(crate) fn withdraw(&mut self, group: GroupId) {
        self.queue.retain(|wanted| wanted.group != group);
        self.held &= !self.queue.is_empty();
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.wanted.group == group)
        {
            self.cancel(Cause::Gone);
        }
    }

    /// Takes out what waits for the column with no more than `digits`
    /// digits, which it has now.
    pub(crate) fn satisfy(&mut self, given: &Wanted) {
        self.queue.retain(|wanted| {
            !wanted.is_for(given.group, given.column) || wanted.digits > given.digits
        });
    }

    /// The identity that the caller has to cancel now, given once: that of
    /// the running one, when its cancellation was asked for and the job
    /// layer has answered it.
    pub(crate) fn take_cancel(&mut self) -> Option<GroupId> {
        let running = self.running.as_mut()?;
        let id = running.id?;
        running.cancelling.hand().then_some(id)
    }
}

#[cfg(test)]
mod tests;
