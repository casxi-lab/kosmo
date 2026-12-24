//! Submission groups: the identity of a group, the roles of its jobs, and
//! the jobs of a group on their way to the job layer.

use core::fmt;

use kosmo_jobs::{JobBackend, JobId, JobLayer, Limits, Rejected, Request, Submission};
use kosmo_math_model::version::Versions;

use crate::history::Pending;

/// The identity of a submission group: the identity of its first job.
///
/// There is no second counter, so a group of one job has the identity of
/// that job, and it is written like one, by `Debug` and by `Display`. The
/// jobs of a pair have consecutive identities, so the group after a pair is
/// two further on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupId(JobId);

impl GroupId {
    /// The identity of the group whose first job is `first`.
    pub const fn new(first: JobId) -> GroupId {
        GroupId(first)
    }

    /// The first job of the group.
    pub const fn first(self) -> JobId {
        self.0
    }
}

impl fmt::Debug for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// What a job of a group computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The exact result. Every group has one such job.
    Exact,
    /// An approximation. A pair has one such job beside the exact one.
    Approximate,
}

/// The jobs of an accepted group: its identity, and whether it is a pair.
/// The approximate job of a pair comes first, the exact one second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Members {
    pub(crate) id: GroupId,
    pub(crate) pair: bool,
}

impl Members {
    /// The role of job `job`, or `None` when it is not a job of the group.
    pub(crate) fn role(self, job: JobId) -> Option<Role> {
        match (job.get().checked_sub(self.id.first().get())?, self.pair) {
            (0, false) | (1, true) => Some(Role::Exact),
            (0, true) => Some(Role::Approximate),
            _ => None,
        }
    }

    /// Whether the group `id` comes after the last job of this one.
    pub(crate) fn precedes(self, id: GroupId) -> bool {
        let jobs = if self.pair { 2 } else { 1 };
        id.first()
            .get()
            .checked_sub(self.id.first().get())
            .is_some_and(|after| after >= jobs)
    }
}

/// The jobs of a group before the job layer has accepted them: the exact
/// one, and for a pair the approximate one, which goes first.
///
/// `Debug` writes a request of one job like the job alone, and a pair as
/// the list of its jobs.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupRequest {
    approximate: Option<Submission>,
    exact: Submission,
}

impl GroupRequest {
    /// The jobs, in the order in which they are submitted.
    pub fn jobs(&self) -> impl Iterator<Item = &Submission> {
        self.approximate.iter().chain([&self.exact])
    }

    /// The jobs taken out, in the order in which they are submitted.
    pub fn into_jobs(self) -> Vec<Submission> {
        self.approximate.into_iter().chain([self.exact]).collect()
    }

    /// The versions that every job of the group carries.
    pub const fn versions(&self) -> Versions {
        self.exact.versions()
    }

    /// Submits the group to `layer` with [`JobLayer::submit_group`], so the
    /// job layer accepts every job of it or none. The calculator and the
    /// line-mode terminal both submit through here.
    pub fn submit<B: JobBackend>(self, layer: &mut JobLayer<B>) -> Result<Submitted, Rejected> {
        let jobs = layer.submit_group(self.into_jobs())?;
        let first = jobs.first().copied().ok_or(Rejected::Exhausted)?;
        Ok(Submitted {
            group: GroupId::new(first),
            jobs,
        })
    }
}

impl From<Submission> for GroupRequest {
    /// The group of the one exact job `exact`.
    fn from(exact: Submission) -> GroupRequest {
        GroupRequest {
            approximate: None,
            exact,
        }
    }
}

impl fmt::Debug for GroupRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.approximate {
            None => fmt::Debug::fmt(&self.exact, f),
            Some(_) => f.debug_list().entries(self.jobs()).finish(),
        }
    }
}

/// A group that the job layer accepted: its identity, and its jobs in the
/// order in which they were submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submitted {
    /// The identity of the group.
    pub group: GroupId,
    /// Its jobs: one, or the approximate one and the exact one.
    pub jobs: Vec<JobId>,
}

/// A prepared submission: the jobs to hand to the job layer, and the
/// pending value for [`Scratchpad::accept`](crate::Scratchpad::accept),
/// which takes it with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    /// The jobs of the group.
    pub group: GroupRequest,
    /// What the Scratchpad needs once the job layer has answered.
    pub pending: Pending,
}

impl Prepared {
    /// This submission with an approximate job of the request
    /// `approximate`, which goes before the exact one, in place of any it
    /// had. The job has the session, the versions and the time limit of the
    /// exact one and the limits [`Limits::APPROXIMATE`].
    ///
    /// Whether the line can be approximated directly, and what the request
    /// then is, is up to the caller. The text of the request and its operands
    /// have to be those of the exact job, because its result is read against
    /// the operation and the lines of the entry: a position in an error is one
    /// in the submitted line.
    #[must_use]
    pub fn with_approximate(mut self, approximate: Request) -> Prepared {
        let exact = &self.group.exact;
        let mut job = Submission::new(exact.session(), exact.versions(), approximate)
            .with_limits(Limits::APPROXIMATE);
        if let Some(nanos) = exact.time_limit() {
            job = job.with_time_limit(nanos);
        }
        self.group.approximate = Some(job);
        self.pending.pair = true;
        self
    }
}

#[cfg(test)]
mod tests {
    use kosmo_jobs::Operation;

    use super::*;
    use crate::Scratchpad;
    use crate::test_jobs::{Checked, Jobs};

    fn eval(text: &str) -> Request {
        Request::new(Operation::Eval, "", text)
    }

    #[test]
    fn a_group_of_one_job_is_written_like_the_job() -> Checked {
        let mut jobs = Jobs::new()?;
        let job = Submission::new(jobs.session, Versions::default(), eval("1"));
        let group = GroupRequest::from(job.clone());
        assert_eq!(format!("{group:?}"), format!("{job:?}"));
        assert_eq!(format!("{group:#?}"), format!("{job:#?}"));
        assert_eq!(group.jobs().collect::<Vec<_>>(), [&job]);

        let submitted = group.submit(&mut jobs.layer)?;
        let first = submitted.jobs[0];
        assert_eq!(submitted.group, GroupId::new(first));
        assert_eq!(submitted.group.first(), first);
        assert_eq!(format!("{:?}", submitted.group), format!("{first:?}"));
        assert_eq!(submitted.group.to_string(), "job 1");
        Ok(())
    }

    #[test]
    fn a_pair_has_its_approximate_job_first_with_limits_of_its_own() -> Checked {
        let mut jobs = Jobs::new()?;
        let mut pad = Scratchpad::new();
        pad.insert_text("2/3")?;
        let limits = Limits::new();
        let prepared = pad.prepare(jobs.session, Operation::Eval, "", limits, Some(7))?;
        let exact = prepared.group.exact.clone();
        let prepared = prepared
            .with_approximate(eval("replaced"))
            .with_approximate(eval("approximate 2/3"));
        let pair: Vec<_> = prepared.group.jobs().cloned().collect();
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0].requests(), [eval("approximate 2/3")]);
        assert_eq!(pair[0].limits(), Limits::APPROXIMATE);
        assert_eq!(pair[0].session(), exact.session());
        assert_eq!(pair[0].versions(), exact.versions());
        assert_eq!(pair[0].time_limit(), Some(7));
        assert_eq!(pair[1], exact);
        assert_eq!(prepared.group.versions(), exact.versions());
        assert_ne!(exact.versions(), Versions::default());
        assert_eq!(format!("{:?}", prepared.group), format!("{pair:?}"));

        let submitted = prepared.group.submit(&mut jobs.layer)?;
        let id = submitted.group;
        assert_eq!(submitted.jobs[0], id.first());
        let after = GroupRequest::from(exact).submit(&mut jobs.layer)?;
        let numbers: Vec<_> = submitted.jobs.iter().map(|job| job.get()).collect();
        assert_eq!(numbers, [1, 2]);
        // The backend gets them in this order too.
        let handed = |order| Some(jobs.layer.backend().request(order)?.requests().to_vec());
        assert_eq!(handed(0), Some(vec![eval("approximate 2/3")]));
        assert_eq!(handed(1), Some(vec![eval("2/3")]));

        let pair = Members { id, pair: true };
        let one = Members { id, pair: false };
        let roles = |members: Members| {
            let of = |job: &JobId| members.role(*job);
            let all = submitted.jobs.iter().chain(&after.jobs);
            all.map(of).collect::<Vec<_>>()
        };
        let (exact, approximate) = (Some(Role::Exact), Some(Role::Approximate));
        assert_eq!(roles(pair), [approximate, exact, None]);
        assert_eq!(roles(one), [exact, None, None]);
        let last = Members {
            id: after.group,
            pair: false,
        };
        assert_eq!(last.role(id.first()), None);

        // Only an identity after the last job of a group follows it.
        let second = GroupId::new(submitted.jobs[1]);
        assert!(!pair.precedes(id));
        assert!(!pair.precedes(second));
        assert!(pair.precedes(after.group));
        assert!(!one.precedes(id));
        assert!(one.precedes(second));
        assert!(!last.precedes(id));
        Ok(())
    }

    #[test]
    fn a_refused_group_has_no_identity() -> Checked {
        let mut jobs = Jobs::new()?;
        let job = || Submission::new(jobs.session, Versions::default(), eval("1"));
        let group = job();
        for _ in 0..7 {
            jobs.layer.submit(group.clone())?;
        }
        let mut pad = Scratchpad::new();
        pad.insert_text("1")?;
        let limits = Limits::new();
        let prepared = pad.prepare(jobs.session, Operation::Eval, "", limits, None)?;
        let pair = prepared.with_approximate(eval("1"));
        assert_eq!(
            pair.group.submit(&mut jobs.layer),
            Err(Rejected::Full { live: 7 })
        );
        assert_eq!(jobs.layer.live_jobs(), 7);
        Ok(())
    }
}
