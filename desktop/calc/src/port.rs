//! The execution port of the calculator, on the job layer.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_sdk::kosmo_jobs::machine::CancelAnswer;
use kosmo_sdk::kosmo_jobs::{
    JobBackend, JobId, JobLayer, Rejected, SessionId, Submission, Terminal,
};
use kosmo_sdk::kosmo_ui::JobPort;

/// The calculator's execution port: a job layer of `kosmo-jobs` over the
/// backend `B`, with the session in which the calculator submits.
///
/// It implements `JobPort` with `JobLayer::submit`, `JobLayer::cancel` and
/// `JobLayer::poll`, and takes the terminal states that a poll finds with
/// `JobLayer::take`; it never calls `JobLayer::wait`, so no method of the
/// execution port waits for a job. Its requests are the submissions that
/// the Scratchpad prepares, its submission identities the identities of
/// jobs and its reports their terminal states.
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
/// let id = jobs.submit(Submission::new(jobs.session(), Versions::default(), request))?;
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
/// assert_eq!(reports[0].id(), id);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Jobs<B: JobBackend> {
    layer: JobLayer<B>,
    session: SessionId,
    /// The accepted jobs whose terminal states have not been taken.
    open: BTreeSet<JobId>,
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
    type Request = Submission;
    type Submission = JobId;
    type Rejection = Rejected;
    type CancelAnswer = CancelAnswer;
    type Report = Terminal;

    fn submit(&mut self, submission: Submission) -> Result<JobId, Rejected> {
        let id = self.layer.submit(submission)?;
        self.open.insert(id);
        Ok(id)
    }

    fn cancel(&mut self, id: &JobId) -> CancelAnswer {
        self.layer.cancel(*id)
    }

    fn take_reports(&mut self, out: &mut Vec<Terminal>) -> usize {
        if let Some(signal) = &self.cancel_signal
            && signal.swap(0, Ordering::AcqRel) > 0
        {
            let _ = self.layer.cancel_session(self.session);
        }
        for id in self.layer.poll() {
            if let Some(terminal) = self.layer.take(id) {
                self.open.remove(&id);
                out.push(terminal);
            }
        }
        self.open.len()
    }
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
    use kosmo_sdk::kosmo_jobs::{JobClock, Operation, Request, TerminalState};
    use kosmo_sdk::kosmo_math_model::version::Versions;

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
            .submit(Submission::new(jobs.session(), Versions::default(), req))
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
        assert_eq!(reports[0].id(), id);
        assert_eq!(reports[0].record().state(), TerminalState::Cancelled);
    }
}
