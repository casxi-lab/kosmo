//! The execution port of the calculator, on the job layer.

use core::fmt;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_sdk::kosmo_jobs::machine::CancelAnswer;
use kosmo_sdk::kosmo_jobs::{JobBackend, JobId, JobLayer, Rejected, SessionId, Terminal};
use kosmo_sdk::kosmo_scratchpad::{GroupId, GroupRequest};
use kosmo_sdk::kosmo_ui::JobPort;

/// What the calculator's execution port reports.
///
/// `Debug` writes a terminal state like the terminal state alone.
#[derive(Clone, PartialEq, Eq)]
pub enum JobReport {
    /// A job has ended with this terminal state.
    Ended(Terminal),
    /// From now on this many jobs have ended and still hold a place in the job
    /// layer, because the backend has not reported their end. A job that is
    /// cancelled while it waits to start is one until the backend comes to it.
    Unreported(usize),
}

impl JobReport {
    /// The terminal state, when a job has ended.
    pub const fn terminal(&self) -> Option<&Terminal> {
        match self {
            JobReport::Ended(terminal) => Some(terminal),
            JobReport::Unreported(_) => None,
        }
    }
}

impl fmt::Debug for JobReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JobReport::Ended(terminal) => fmt::Debug::fmt(terminal, f),
            JobReport::Unreported(jobs) => f.debug_tuple("Unreported").field(jobs).finish(),
        }
    }
}

/// The calculator's execution port: a job layer of `kosmo-jobs` over the
/// backend `B`, with the session in which the calculator submits.
///
/// It implements `JobPort` with `JobLayer::submit_group`, `JobLayer::cancel`
/// and `JobLayer::poll`, and takes the terminal states that a poll finds
/// with `JobLayer::take`; it never calls `JobLayer::wait`, so no method of
/// the execution port waits for a job. Its requests are the groups of jobs
/// that the Scratchpad prepares, its submission identities the identities of
/// those groups and its reports the terminal states of their jobs, with the
/// [number of places](JobReport::Unreported) that ended jobs still hold.
///
/// ```
/// use kosmo_calc::Jobs;
/// use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
/// use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer, Operation, Request, Submission};
/// use kosmo_sdk::kosmo_math_model::version::Versions;
/// use kosmo_sdk::kosmo_ui::JobPort;
///
/// struct Still;
/// impl JobClock for Still {
///     fn now(&mut self) -> u64 { 0 }
///     fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
/// }
///
/// let mut backend = ControllableBackend::new();
/// // The job waits before it reports `Finished`, until it is released.
/// backend.plan(0, Plan::new().gate(Gate::Finished, Release::Manual));
/// let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still)))?;
/// let request = Request::new(Operation::Eval, "", "1+2");
/// let job = Submission::new(jobs.session(), Versions::default(), request);
/// let id = jobs.submit(job.into())?;
///
/// // A take of reports gives none and counts the job, which has not ended.
/// let mut reports = Vec::new();
/// assert_eq!(jobs.take_reports(&mut reports), 1);
/// assert!(reports.is_empty());
///
/// // Released, the job ends, and the next take of reports gives it.
/// jobs.layer_mut().controllable().release(0, Gate::Finished);
/// assert_eq!(jobs.take_reports(&mut reports), 0);
/// assert_eq!(reports.len(), 1);
/// let terminal = reports[0].terminal().ok_or("no terminal state")?;
/// assert_eq!(terminal.id(), id.first());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Jobs<B: JobBackend> {
    layer: JobLayer<B>,
    session: SessionId,
    /// The accepted jobs whose terminal states have not been taken, each
    /// after its group.
    open: BTreeSet<(GroupId, JobId)>,
    /// The number of jobs of the latest [`JobReport::Unreported`].
    unreported: usize,
    /// Optional cross-port session-cancel signal incremented by a transport
    /// cancel handler and drained on the holding thread inside `take_reports`.
    cancel_signal: Option<Arc<AtomicUsize>>,
}

impl<B: JobBackend> Jobs<B> {
    /// The port on `layer`, with a session that it opens there.
    ///
    /// # Errors
    ///
    /// The refusal of the job layer when it opens no session.
    pub fn new(mut layer: JobLayer<B>) -> Result<Jobs<B>, Rejected> {
        let session = layer.open_session()?;
        Ok(Jobs {
            layer,
            session,
            open: BTreeSet::new(),
            unreported: 0,
            cancel_signal: None,
        })
    }

    /// The port on `layer`, with a session that it opens there and a shared
    /// session-cancel signal drained on the job layer's holding thread at the
    /// start of [`JobPort::take_reports`].
    ///
    /// # Errors
    ///
    /// The refusal of the job layer when it opens no session.
    pub fn with_cancel_signal(
        mut layer: JobLayer<B>,
        cancel_signal: Arc<AtomicUsize>,
    ) -> Result<Jobs<B>, Rejected> {
        let session = layer.open_session()?;
        Ok(Jobs {
            layer,
            session,
            open: BTreeSet::new(),
            unreported: 0,
            cancel_signal: Some(cancel_signal),
        })
    }

    /// The session in which the calculator submits its jobs.
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// The job layer, to read it, such as the live threads of the host
    /// stub.
    pub fn layer(&self) -> &JobLayer<B> {
        &self.layer
    }

    /// The job layer, for a driver that controls its backend, such as the
    /// release plan of the controllable backend.
    pub fn layer_mut(&mut self) -> &mut JobLayer<B> {
        &mut self.layer
    }

    /// The number of jobs accepted through the port whose terminal states
    /// have not been taken.
    pub fn unfinished(&self) -> usize {
        self.open.len()
    }

    /// Shuts the job layer down, as `JobLayer::shutdown` does: every job
    /// that has not ended is cancelled and the backend stops, so the worker
    /// thread of the host stub has ended when it returns.
    pub fn shutdown(&mut self) {
        self.layer.shutdown();
    }
}

impl<B: JobBackend> JobPort for Jobs<B> {
    type Request = GroupRequest;
    type Submission = GroupId;
    type Rejection = Rejected;
    type CancelAnswer = CancelAnswer;
    type Report = JobReport;

    fn submit(&mut self, group: GroupRequest) -> Result<GroupId, Rejected> {
        let submitted = group.submit(&mut self.layer)?;
        let id = submitted.group;
        self.open
            .extend(submitted.jobs.into_iter().map(|job| (id, job)));
        Ok(id)
    }

    /// Cancels every job of the group `id` whose terminal state has not been
    /// taken. The answer is that of the first of them that the job layer
    /// accepted to cancel. When it accepted none, the answer is
    /// `AlreadyRequested` as long as one of them is still being cancelled, and
    /// `AlreadyTerminal` once all of them have ended. For a group of one job it
    /// is the answer for the job, and `Unknown` for an identity that the job
    /// layer never gave.
    fn cancel(&mut self, id: &GroupId) -> CancelAnswer {
        let of_group = self.open.iter().filter(|(group, _)| group == id);
        let jobs: Vec<JobId> = of_group.map(|(_, job)| *job).collect();
        if jobs.is_empty() {
            return self.layer.cancel(id.first());
        }
        let weight = |answer: CancelAnswer| match answer {
            CancelAnswer::Cancelled | CancelAnswer::Requested => 2,
            CancelAnswer::AlreadyRequested => 1,
            _ => 0,
        };
        let mut answer = CancelAnswer::AlreadyTerminal;
        for job in jobs {
            let next = self.layer.cancel(job);
            if weight(next) > weight(answer) {
                answer = next;
            }
        }
        answer
    }

    /// Appends the terminal states that have arrived. When the number of jobs
    /// that have ended and still hold a place has changed, it comes before them,
    /// so whoever reads the reports in their order never counts a place as free
    /// too early. The answer counts these jobs too, since another report comes
    /// once the backend is done with them.
    fn take_reports(&mut self, out: &mut Vec<JobReport>) -> usize {
        if let Some(signal) = &self.cancel_signal
            && signal.swap(0, Ordering::AcqRel) > 0
        {
            let _ = self.layer.cancel_session(self.session);
        }
        let mut ended = Vec::new();
        for id in self.layer.poll() {
            if let Some(terminal) = self.layer.take(id) {
                self.open.retain(|(_, job)| *job != id);
                ended.push(JobReport::Ended(terminal));
            }
        }
        let unreported = self.layer.live_jobs().saturating_sub(self.open.len());
        if unreported != self.unreported {
            self.unreported = unreported;
            out.push(JobReport::Unreported(unreported));
        }
        out.append(&mut ended);
        self.open.len() + unreported
    }
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
    use kosmo_sdk::kosmo_jobs::{JobClock, Limits, Operation, Request, Submission, TerminalState};
    use kosmo_sdk::kosmo_math_model::version::Versions;
    use kosmo_sdk::kosmo_scratchpad::Scratchpad;

    use super::*;

    struct Still;
    impl JobClock for Still {
        fn now(&mut self) -> u64 {
            0
        }
        fn fork(&self) -> Box<dyn JobClock> {
            Box::new(Still)
        }
    }

    #[test]
    fn cancel_signal_cancels_session_on_holding_thread_during_take_reports() {
        let mut backend = ControllableBackend::new();
        backend.plan(0, Plan::new().gate(Gate::Between(0), Release::Manual));
        let signal = Arc::new(AtomicUsize::new(0));
        let mut jobs =
            Jobs::with_cancel_signal(JobLayer::new(backend, Box::new(Still)), Arc::clone(&signal))
                .unwrap();
        let req = Request::new(Operation::Eval, "", "1+2");
        let id = jobs
            .submit(Submission::new(jobs.session(), Versions::default(), req).into())
            .unwrap();

        let mut reports = Vec::new();
        assert_eq!(jobs.take_reports(&mut reports), 1);
        assert!(!jobs.layer().backend().was_cancelled(0));

        signal.fetch_add(1, Ordering::Release);
        assert_eq!(jobs.take_reports(&mut reports), 1);
        assert_eq!(signal.load(Ordering::Acquire), 0);
        assert!(jobs.layer().backend().was_cancelled(0));

        jobs.layer_mut().controllable().release(0, Gate::Between(0));
        assert_eq!(jobs.take_reports(&mut reports), 0);
        assert_eq!(reports.len(), 1);
        let terminal = reports[0].terminal().unwrap();
        assert_eq!(terminal.id(), id.first());
        assert_eq!(terminal.record().state(), TerminalState::Cancelled);
    }

    /// A group of one job of the session of `jobs`.
    fn one(jobs: &Jobs<ControllableBackend>) -> GroupRequest {
        let request = Request::new(Operation::Eval, "", "1");
        Submission::new(jobs.session(), Versions::default(), request).into()
    }

    /// A pair of jobs of the session of `jobs`.
    fn pair(jobs: &Jobs<ControllableBackend>) -> GroupRequest {
        let mut pad = Scratchpad::new();
        pad.insert_text("1+2").unwrap();
        let limits = Limits::new();
        let prepared = pad.prepare(jobs.session(), Operation::Eval, "", limits, None);
        let approximate = Request::new(Operation::Eval, "", "approximate");
        prepared.unwrap().with_approximate(approximate).group
    }

    #[test]
    fn a_group_of_one_job_has_the_receipts_of_the_job() {
        // The first job runs until it is released; the second stays queued.
        let mut backend = ControllableBackend::new();
        backend.plan(0, Plan::new().gate(Gate::Between(0), Release::Manual));
        let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
        let running = jobs.submit(one(&jobs)).unwrap();
        let queued = jobs.submit(one(&jobs)).unwrap();
        assert_eq!(jobs.take_reports(&mut Vec::new()), 2);
        let mut cancel = |id| format!("{:?}", jobs.cancel(id));
        assert_eq!(cancel(&running), "Requested");
        assert_eq!(cancel(&running), "AlreadyRequested");
        assert_eq!(cancel(&queued), "Cancelled");
        assert_eq!(cancel(&queued), "AlreadyTerminal");

        // The third job of another port is none of this one.
        let backend = ControllableBackend::new();
        let mut other = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
        for _ in 0..2 {
            other.submit(one(&other)).unwrap();
        }
        let never = other.submit(one(&other)).unwrap();
        assert_eq!(cancel(&never), "Unknown");
    }

    #[test]
    fn a_pair_has_one_receipt_and_is_cancelled_as_one() {
        // The approximate job runs until it is released; the exact one has no
        // plan, so it stays queued.
        let mut backend = ControllableBackend::new();
        backend.plan(0, Plan::new().gate(Gate::Between(0), Release::Manual));
        let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
        let first = jobs.submit(pair(&jobs)).unwrap();
        let second = jobs.submit(pair(&jobs)).unwrap();
        assert_eq!(first.to_string(), "job 1");
        assert_eq!(second.to_string(), "job 3");
        assert_eq!(jobs.unfinished(), 4);
        let mut reports = Vec::new();
        assert_eq!(jobs.take_reports(&mut reports), 4);

        // Both jobs of the first pair are cancelled, and no other.
        assert_eq!(jobs.cancel(&first), CancelAnswer::Requested);
        let cancels = |jobs: &Jobs<ControllableBackend>| -> Vec<u64> {
            let cancels = jobs.layer().backend().cancels();
            cancels.iter().map(|job| job.get()).collect()
        };
        assert_eq!(cancels(&jobs), [1, 2]);
        // Its queued job has ended and holds its place until the backend comes
        // to it; the running one ends once it is released.
        assert_eq!(jobs.take_reports(&mut reports), 4);
        assert_eq!(jobs.unfinished(), 3);
        assert_eq!(reports[0], JobReport::Unreported(1));
        // The number is reported when it changes, and not each time.
        assert_eq!(jobs.take_reports(&mut reports), 4);
        assert_eq!(reports.len(), 2);
        assert_eq!(jobs.cancel(&first), CancelAnswer::AlreadyRequested);
        let controllable = jobs.layer_mut().controllable();
        controllable.release(0, Gate::Between(0));
        controllable.plan(1, Plan::new());
        assert_eq!(jobs.take_reports(&mut reports), 2);
        assert_eq!(reports[2], JobReport::Unreported(0));
        let ended: Vec<_> = reports
            .iter()
            .filter_map(JobReport::terminal)
            .map(|terminal| (terminal.id().get(), terminal.record().state()))
            .collect();
        let cancelled = TerminalState::Cancelled;
        assert_eq!(ended, [(2, cancelled), (1, cancelled)]);
        assert_eq!(jobs.cancel(&first), CancelAnswer::AlreadyTerminal);
        assert_eq!(cancels(&jobs), [1, 2]);

        // The other pair is still queued.
        assert_eq!(jobs.cancel(&second), CancelAnswer::Cancelled);
        assert_eq!(cancels(&jobs), [1, 2, 3, 4]);
    }

    #[test]
    fn a_pair_is_being_cancelled_until_both_jobs_have_ended() {
        // The job `held` runs until it is released and the other one stays
        // queued, so a cancellation ends the other one only.
        let accepted = [CancelAnswer::Requested, CancelAnswer::Cancelled];
        for (held, first) in accepted.into_iter().enumerate() {
            let mut backend = ControllableBackend::new();
            backend.plan(held, Plan::new().gate(Gate::Between(0), Release::Manual));
            let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
            let id = jobs.submit(pair(&jobs)).unwrap();
            assert_eq!(jobs.take_reports(&mut Vec::new()), 2);
            assert_eq!(jobs.cancel(&id), first);
            assert_eq!(jobs.cancel(&id), CancelAnswer::AlreadyRequested);
        }

        // Both of these are queued.
        let backend = ControllableBackend::new();
        let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
        let id = jobs.submit(pair(&jobs)).unwrap();
        assert_eq!(jobs.cancel(&id), CancelAnswer::Cancelled);
        assert_eq!(jobs.cancel(&id), CancelAnswer::AlreadyTerminal);
    }

    #[test]
    fn a_pair_that_does_not_fit_is_refused_whole() {
        let backend = ControllableBackend::new();
        let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(Still))).unwrap();
        for _ in 0..3 {
            jobs.submit(pair(&jobs)).unwrap();
        }
        jobs.submit(one(&jobs)).unwrap();
        assert_eq!(jobs.submit(pair(&jobs)), Err(Rejected::Full { live: 7 }));
        assert_eq!(jobs.unfinished(), 7);
        assert_eq!(jobs.layer().backend().received(), 7);
    }
}
