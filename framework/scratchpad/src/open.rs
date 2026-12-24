//! The accepted submissions with a job that has not ended: how many places
//! their jobs hold, and which of them the user's cancellation can act on.

use kosmo_jobs::JobId;

use crate::group::{GroupId, Members, Role};

/// What a cancellation by the user acts on.
///
/// [`Scratchpad::cancel_target`](crate::Scratchpad::cancel_target) gives it,
/// so whoever shows the command and whoever runs it ask the same function.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CancelTarget {
    /// Every job of this group that has not ended.
    Group(GroupId),
    /// The back-computation that runs, and every one that waits.
    BackComputations,
}

/// How far the cancellation of a group or of a back-computation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Cancelling {
    /// Nobody asked for it.
    #[default]
    No,
    /// It was asked for, and the job layer does not know it yet.
    Asked,
    /// The caller has taken its identity to cancel it.
    Handed,
}

impl Cancelling {
    /// Whether it was asked for.
    pub(crate) fn asked(self) -> bool {
        self != Cancelling::No
    }

    /// Whether the caller has to cancel it now, which it is told once.
    pub(crate) fn hand(&mut self) -> bool {
        let asked = *self == Cancelling::Asked;
        if asked {
            *self = Cancelling::Handed;
        }
        asked
    }
}

/// An accepted group with a job whose terminal state has not been
/// delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Open {
    members: Members,
    exact: bool,
    approximate: bool,
    cancelling: Cancelling,
}

/// The accepted groups with a job that has not ended, oldest first. An
/// entry that leaves the history leaves its group here, since its jobs run
/// on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OpenGroups(Vec<Open>);

impl OpenGroups {
    /// Adds a group that was accepted.
    pub(crate) fn accept(&mut self, members: Members) {
        self.0.push(Open {
            members,
            exact: true,
            approximate: members.pair,
            cancelling: Cancelling::No,
        });
    }

    /// Notes that `job` has ended.
    pub(crate) fn end(&mut self, job: JobId) {
        for open in &mut self.0 {
            match open.members.role(job) {
                Some(Role::Exact) => open.exact = false,
                Some(Role::Approximate) => open.approximate = false,
                None => {}
            }
        }
        self.0.retain(|open| open.exact || open.approximate);
    }

    /// Whether every job of every accepted group has ended.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The number of jobs that have not ended.
    pub(crate) fn jobs(&self) -> usize {
        let jobs = |open: &Open| usize::from(open.exact) + usize::from(open.approximate);
        self.0.iter().map(jobs).sum()
    }

    /// The newest group that nobody has asked to cancel.
    pub(crate) fn newest(&self) -> Option<GroupId> {
        let running = |open: &&Open| !open.cancelling.asked();
        self.0.iter().rfind(running).map(|open| open.members.id)
    }

    /// Asks to cancel the group `id`.
    pub(crate) fn cancel(&mut self, id: GroupId) {
        for open in &mut self.0 {
            if open.members.id == id && !open.cancelling.asked() {
                open.cancelling = Cancelling::Asked;
            }
        }
    }

    /// The groups that the caller has to cancel now, each given once.
    pub(crate) fn take_cancels(&mut self) -> impl Iterator<Item = GroupId> {
        let asked = |open: &mut Open| open.cancelling.hand().then_some(open.members.id);
        self.0.iter_mut().filter_map(asked)
    }
}
