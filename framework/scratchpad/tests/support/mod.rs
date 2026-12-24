//! Helpers shared by the integration tests: a job layer on the controllable
//! backend, a copy of one for the enumerations, the output lines of kalyx 0.2.0
//! that its jobs answer with, the cases of history and reuse that several test
//! files run, and in [`gates`] a job layer on the host stub with test gates
//! around it.

#![allow(dead_code, reason = "each test file uses some of the helpers")]

pub mod cases;
pub mod gates;

use std::error::Error;

use kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_jobs::machine::{Command, Machine};
use kosmo_jobs::{
    EchoedVersions, ErrorClass, JobBackend, JobClock, JobId, JobLayer, Limits, Operation,
    OutcomeKind, Rejected, Request, RequestReport, SessionId, Terminal,
};
use kosmo_math_kalyx::convert;
use kosmo_math_model::Item;
use kosmo_math_model::display::Content;
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_scratchpad::{
    Column, Delivery, Destination, Entry, GroupId, GroupRequest, Outcome, Prepared, Scratchpad,
    Submitted,
};
use kosmo_ui::{ResultSlot, Tagged};

/// The result of a helper or a test.
pub type Checked<T = ()> = Result<T, Box<dyn Error>>;

/// The output line, without its final line feed, that kalyx 0.2.0 writes
/// for `eval` of `1/3+1/6` at the versions 1, 0 and 0.
pub const SUM: &str = "value\t1\t0\t0\t1/2";

/// The line of `expand` of `(x+1)^2` with respect to `x` at the versions
/// 1, 0 and 0.
pub const EXPANDED: &str = "value\t1\t0\t0\t1 + 2*x + x^2";

/// The line of `diff` of `x^2` with respect to `x` at the versions 1, 0
/// and 0.
pub const DERIVATIVE: &str = "value\t1\t0\t0\t2*x";

/// The line of `eval` of `1/0` at the versions 1, 0 and 0.
pub const DIVISION_BY_ZERO: &str =
    "error\t1\t0\t0\tDivisionByZero\t0..3\t-\t-\t-\t-\tdivision by zero";

/// The line of `eval` of `1/3+1/6` at the versions 1, 0 and 1.
pub const OLDER: &str = "value\t1\t0\t1\t1/2";

/// The line of `eval` of `1/3+1/60` at the versions 2, 0 and 1.
pub const NEWER: &str = "value\t2\t0\t1\t7/20";

/// The line of `eval` of the line of `k` ones at the source version `k`
/// and context and settings version 0: the number itself.
pub fn ones(k: usize) -> String {
    format!("value\t{k}\t0\t0\t{}", "1".repeat(k))
}

/// A clock that always reads 0.
pub struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// What stands for the job layer in an enumeration: its pure core with the
/// controllable backend. It can be copied, so orders with a common beginning
/// share its run.
#[derive(Clone)]
pub struct Core {
    machine: Machine,
    backend: ControllableBackend,
    /// The session of the Scratchpad's jobs.
    pub session: SessionId,
}

impl Core {
    /// A core that has received no job.
    pub fn new() -> Checked<Core> {
        let mut machine = Machine::new();
        let session = machine.open_session()?;
        Ok(Core {
            machine,
            backend: ControllableBackend::new(),
            session,
        })
    }

    /// Submits `group`, whose jobs have the values and wait at the gates of
    /// `answers`, in their order.
    pub fn submit(
        &mut self,
        group: GroupRequest,
        answers: impl IntoIterator<Item = (String, Gate)>,
    ) -> Checked<Vec<JobId>> {
        let versions = group.versions();
        for (order, (value, gate)) in (self.backend.received()..).zip(answers) {
            let line = format!("value\t{}\t0\t0\t{value}", versions.source.get());
            let plan = answer(&line, versions).gate(gate, Release::Manual);
            self.backend.plan(order, plan);
        }
        let jobs = group.into_jobs().into_iter().map(|job| (job, None));
        let (accepted, commands) = self.machine.submit_group(jobs.collect());
        self.execute(commands)?;
        Ok(accepted?)
    }

    /// Cancels the job `id`.
    pub fn cancel(&mut self, id: JobId) -> Checked {
        let (_, commands) = self.machine.cancel(id);
        self.execute(commands)
    }

    /// Lets the job `id` end and takes its terminal state.
    pub fn end(&mut self, id: JobId) -> Checked<Terminal> {
        // Every job was accepted, so the backend got them in the order of
        // their identities.
        let order = usize::try_from(id.get() - 1)?;
        self.backend.release(order, Gate::Started);
        self.backend.release(order, Gate::Finished);
        self.execute(Vec::new())?;
        Ok(self.machine.take(id).ok_or("not terminal")?)
    }

    /// The number of live jobs.
    pub fn live(&self) -> usize {
        self.machine.live()
    }

    /// Carries out the commands of the machine, as the job layer does.
    fn execute(&mut self, commands: Vec<Command>) -> Checked {
        for command in commands {
            match command {
                Command::Hand(request) => self.backend.submit(request),
                Command::SetCancel(id) => self.backend.cancel(id),
                other => return Err(format!("an unknown command: {other:?}").into()),
            }
        }
        while let Some(report) = self.backend.try_report() {
            self.machine.report(report);
        }
        Ok(())
    }
}

/// A job layer on the controllable backend with one open session.
pub struct Jobs {
    /// The job layer.
    pub layer: JobLayer<ControllableBackend>,
    /// The session of the Scratchpad's jobs.
    pub session: SessionId,
}

impl Jobs {
    /// A job layer that has received no job.
    pub fn new() -> Checked<Jobs> {
        let mut layer = JobLayer::new(ControllableBackend::new(), Box::new(Still));
        let session = layer.open_session()?;
        Ok(Jobs { layer, session })
    }

    /// Prepares the current line of `pad` with `operation` and `variable`,
    /// gives its job the plan `plan`, submits it and accepts the answer.
    pub fn submit(
        &mut self,
        pad: &mut Scratchpad,
        operation: Operation,
        variable: &str,
        plan: Plan,
    ) -> Checked<GroupId> {
        let Prepared { group, pending } =
            pad.prepare(self.session, operation, variable, Limits::new(), None)?;
        let order = self.layer.backend().received();
        self.layer.controllable().plan(order, plan);
        Ok(pad.accept(pending, self.hand(group))?)
    }

    /// Prepares the current line of `pad` as a pair, gives its approximate
    /// job and its exact job the plans `approximate` and `exact`, submits
    /// both and accepts the answer.
    pub fn submit_pair(
        &mut self,
        pad: &mut Scratchpad,
        approximate: Plan,
        exact: Plan,
    ) -> Checked<Submitted> {
        let request = Request::new(Operation::Eval, "", "an approximation");
        let limits = Limits::new();
        let prepared = pad.prepare(self.session, Operation::Eval, "", limits, None)?;
        let prepared = prepared.with_approximate(request);
        let order = self.layer.backend().received();
        self.layer.controllable().plan(order, approximate);
        self.layer.controllable().plan(order + 1, exact);
        let submitted = prepared.group.submit(&mut self.layer)?;
        pad.accept(prepared.pending, Ok(submitted.group))?;
        Ok(submitted)
    }

    /// Submits `group` and gives its identity, or the refusal.
    pub fn hand(&mut self, group: GroupRequest) -> Result<GroupId, Rejected> {
        Ok(group.submit(&mut self.layer)?.group)
    }

    /// Releases the `Finished` gate of the job of submission order `order`.
    pub fn release(&mut self, order: usize) {
        self.layer.controllable().release(order, Gate::Finished);
    }

    /// Applies the reports that have arrived and takes the terminal state
    /// of the first job of the group `id`, which must have reached it.
    pub fn take(&mut self, id: GroupId) -> Checked<Terminal> {
        self.take_job(id.first())
    }

    /// Applies the reports that have arrived and takes the terminal state
    /// of `job`, which must have reached it.
    pub fn take_job(&mut self, job: JobId) -> Checked<Terminal> {
        self.layer.poll();
        Ok(self.layer.take(job).ok_or("not terminal")?)
    }
}

/// The report of a request whose output line is `line` with its final line
/// feed, and whose computation echoed `versions`: an error line reports a
/// fault, any other line a value.
pub fn report(line: &str, versions: Versions) -> RequestReport {
    let (kind, error) = if line.starts_with("error\t") {
        (OutcomeKind::Fault, ErrorClass::Outcome)
    } else {
        (OutcomeKind::Value, ErrorClass::NoError)
    };
    RequestReport::new(
        kind,
        error,
        Some(format!("{line}\n").into_bytes()),
        EchoedVersions::from(versions),
    )
}

/// A plan of one request whose output line is `line`.
pub fn answer(line: &str, versions: Versions) -> Plan {
    Plan::new().request(report(line, versions))
}

/// Writes what the entry of `delivery` shows into `slot`, as whoever shows
/// the current result does: a current result is delivered to the slot, and
/// any other replaces the value of a slot that holds the same submission.
pub fn show<T: Clone>(
    pad: &Scratchpad,
    delivery: Delivery,
    slot: &mut ResultSlot<T, GroupId>,
    value: impl FnOnce(&Entry) -> Option<T>,
) {
    let entry = delivery.entry.and_then(|id| pad.kept_entry(id));
    let Some((entry, value)) = entry.and_then(|entry| Some((entry, value(entry)?))) else {
        return;
    };
    if delivery.judgement != Judgement::Current {
        slot.replace(&entry.id(), value);
        return;
    }
    let result = Tagged {
        value,
        versions: entry.versions(),
        submission: entry.id(),
    };
    let delivered = slot.deliver(result, pad.versions(), pad.latest().as_ref());
    assert_eq!(delivered.judgement, delivery.judgement);
}

/// The exact and the approximate column of an entry, which a result slot
/// holds together.
pub type Columns = (Column, Column);

/// Both columns of `entry` once one of them has a result to show.
pub fn columns(entry: &Entry) -> Option<Columns> {
    let shows = |column: &Column| column.outcome().and_then(Outcome::item).is_some();
    let both = (entry.exact().clone(), entry.approximate().clone());
    (shows(&both.0) || shows(&both.1)).then_some(both)
}

/// The three version numbers of `versions`: source, context and settings.
pub fn numbers(versions: Versions) -> (u64, u64, u64) {
    (
        versions.source.get(),
        versions.context.get(),
        versions.settings.get(),
    )
}

/// Types a `1` into `pad`, submits the line and delivers as many ones as the
/// line has items, `count` times. Gives the groups.
pub fn fill(jobs: &mut Jobs, pad: &mut Scratchpad, count: usize) -> Checked<Vec<GroupId>> {
    let mut ids = Vec::new();
    for _ in 0..count {
        pad.insert_char('1')?;
        let versions = pad.versions();
        let ones = "1".repeat(pad.line().items().len());
        let line = format!("value\t{}\t0\t0\t{ones}", versions.source.get());
        let id = jobs.submit(pad, Operation::Eval, "", answer(&line, versions))?;
        assert_eq!(pad.deliver(&jobs.take(id)?).destination, Destination::Entry);
        ids.push(id);
    }
    Ok(ids)
}

/// The groups of the entries of the history, oldest first.
pub fn listed(pad: &Scratchpad) -> Vec<GroupId> {
    pad.history().iter().map(Entry::id).collect()
}

/// The characters of the current line of `pad`.
pub fn text(pad: &Scratchpad) -> String {
    pad.line()
        .items()
        .iter()
        .map(|item| match item {
            Item::Char(c) => *c,
            _ => '?',
        })
        .collect()
}

/// The linear text of the current line of `pad`.
pub fn linear(pad: &Scratchpad) -> Checked<String> {
    Ok(convert(&pad.line().snapshot())?)
}

/// The display text of the exact value of the entry of the group `id` in
/// `pad`.
pub fn value_of(pad: &Scratchpad, id: GroupId) -> Checked<String> {
    let item = pad
        .entry(id)
        .and_then(Entry::outcome)
        .and_then(Outcome::item)
        .ok_or("no result")?;
    match &item.content {
        Content::Value(text) => Ok(text.clone()),
        other => Err(format!("not a value: {other:?}").into()),
    }
}
