//! Bounded exhaustive enumeration of the orders in which submissions are
//! made, their jobs end, the user cancels, asks for more digits and edits the
//! line, and entries are pushed out of the history. In no order does an older
//! submission take the place of a newer one in the result slot, and after
//! every event the entries, the back-computations, the slot, its mark as
//! stale, what a cancellation acts on, the free places and the discard count
//! are those of a reference model.
//!
//! The enumeration has the parts of [`PARTS`], each with its bounds. The
//! Scratchpad and the result slot are the real ones; the pure core of the
//! job layer and the controllable backend stand for the job layer. All of
//! them can be copied, so orders with a common beginning share its run, and
//! no order needs a clock or a sleep. The history holds [`CAPACITY`] entries,
//! so the third submission evicts the first entry.
//!
//! The reference model reads the whole list of events anew for each
//! comparison and keeps nothing from one event to the next. It notes for each
//! back-computation which events asked for it, submitted it, cancelled it and
//! ended it, and has no queue. The test prints the number of orders of each
//! part with `--nocapture`.

mod support;

use std::thread;

use kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_jobs::machine::{Command, Machine};
use kosmo_jobs::{
    JobBackend, JobId, Limits, MAX_LIVE_JOBS, Operation, Request, SessionId, Submission,
    TerminalState,
};
use kosmo_math_kalyx::RequestLines;
use kosmo_math_model::display::Content;
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_scratchpad::{
    BackColumn, BackInput, BackState, CancelTarget, Column, Delivery, Destination, GroupId,
    NoValue, Prepared, Scratchpad,
};
use kosmo_ui::{ResultSlot, Shown};
use support::{Checked, Columns, answer, columns, show};

/// The entries that the history holds in this test.
const CAPACITY: usize = 2;

/// The bounds of one part of the enumeration, and the number of its orders.
/// An order is complete once every submission was made, every job has ended and
/// no back-computation runs; an edit or a request that is left can still
/// follow, which makes one more order.
#[derive(Clone, Copy, Debug)]
struct Part {
    /// The number of submissions.
    submissions: usize,
    /// The jobs of each: 2 for a pair, 1 for an exact job alone.
    jobs: usize,
    /// The most edits of the line, each after the first submission.
    edits: usize,
    /// The most cancellations by the user, each while there is something to
    /// cancel.
    cancels: usize,
    /// The most requests for more digits, at most one for each entry, once
    /// its first result has ended and while the history holds it.
    asks: usize,
    /// The orders of the part.
    orders: usize,
}

const fn part(
    [submissions, jobs]: [usize; 2],
    [edits, cancels, asks]: [usize; 3],
    orders: usize,
) -> Part {
    Part {
        submissions,
        jobs,
        edits,
        cancels,
        asks,
        orders,
    }
}

/// The parts of the enumeration: the submissions and the jobs of each; the
/// most edits, cancellations and requests for more digits; and the orders.
const PARTS: [Part; 9] = [
    part([3, 2], [1, 0, 0], 22_400),
    part([3, 2], [0, 1, 0], 20_000),
    part([3, 2], [0, 0, 1], 53_200),
    part([2, 2], [1, 1, 1], 35_760),
    part([2, 2], [0, 1, 2], 17_167),
    part([2, 2], [1, 2, 0], 5_052),
    part([3, 1], [0, 1, 3], 11_121),
    part([3, 1], [0, 2, 2], 21_334),
    part([3, 1], [1, 0, 2], 7_490),
];

/// The most orders of all parts together.
const MOST_ORDERS: usize = 200_000;

/// The digits that every request asks for.
const DIGITS: u32 = 12;

/// One event of an order. Submissions are numbered from 0. Job 0 of a pair
/// is its approximate job and job 1 its exact one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The line is submitted.
    Submit,
    /// The terminal state of a job of a submission is delivered.
    End { of: usize, job: usize },
    /// The terminal state of the back-computation that runs is delivered.
    EndBack,
    /// The user asks for more digits of the approximation of a submission.
    Ask { of: usize },
    /// A character is typed.
    Edit,
    /// The user cancels.
    Cancel,
}

/// What a column shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shows {
    Absent,
    Pending,
    Value(String),
    Cancelled,
}

/// How the back-computation of an entry stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    /// There is none, it gave its value, or it left the queue.
    Nothing,
    Queued,
    Running,
    /// It was cancelled and gave no value.
    Cancelled,
}

/// What a cancellation acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Submission(usize),
    BackComputations,
}

/// The exact column of an entry and its approximate one.
type Both = (Shows, Shows);

/// What the test compares after each event.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    /// The entries, oldest first: the number of the submission, its columns
    /// and its back-computation.
    entries: Vec<(usize, Both, Stands)>,
    /// The submission that the slot holds with its columns, and whether it
    /// is shown as stale.
    slot: Option<(usize, Both, bool)>,
    /// What a cancellation would act on.
    target: Option<Target>,
    /// Whether something runs and all of it is being cancelled.
    cancelling: bool,
    /// Whether a job of a submission runs.
    running: bool,
    /// The jobs that hold a place.
    live: usize,
    /// The terminal states that found no entry.
    discarded: u64,
}

/// The value of job `job` of submission `of`, where job 2 stands for its
/// back-computation.
fn text(of: usize, job: usize, jobs: usize) -> String {
    match (job, jobs) {
        (2, _) => format!("{of}.55"),
        (0, 2) => format!("{of}.5"),
        _ => format!("{of}"),
    }
}

/// A back-computation, by the places of its events in the order.
#[derive(Clone, Copy, Debug)]
struct Back {
    of: usize,
    /// The event after which it was submitted.
    began: Option<usize>,
    /// The event that cancelled it or took it out of the queue.
    dropped: Option<usize>,
    ended: Option<usize>,
}

impl Back {
    /// The event with which it gave its value.
    fn value(&self) -> Option<usize> {
        self.ended.filter(|_| self.dropped.is_none())
    }
}

/// The reference model: what the events of an order mean.
struct Model<'a> {
    events: &'a [Event],
    /// The jobs of each submission.
    jobs: usize,
    /// The places of the submissions.
    submits: Vec<usize>,
    /// The back-computations in the order in which they were asked for.
    backs: Vec<Back>,
    /// The cancellations that acted on a submission: their places and the
    /// submission.
    cancels: Vec<(usize, usize)>,
}

impl Model<'_> {
    fn new(events: &[Event], jobs: usize) -> Model<'_> {
        let submits = (0..events.len()).filter(|at| events[*at] == Event::Submit);
        let mut model = Model {
            events,
            jobs,
            submits: submits.collect(),
            backs: Vec::new(),
            cancels: Vec::new(),
        };
        for (at, event) in events.iter().enumerate() {
            let drops = match event {
                Event::Submit => true,
                Event::Cancel => match model.target(at) {
                    Some(Target::Submission(of)) => {
                        model.cancels.push((at, of));
                        false
                    }
                    target => target.is_some(),
                },
                Event::Ask { of } => {
                    model.backs.push(Back {
                        of: *of,
                        began: None,
                        dropped: None,
                        ended: None,
                    });
                    false
                }
                Event::EndBack => {
                    let runs = |back: &&mut Back| back.began.is_some() && back.ended.is_none();
                    if let Some(back) = model.backs.iter_mut().find(runs) {
                        back.ended = Some(at);
                    }
                    false
                }
                Event::End { .. } | Event::Edit => false,
            };
            for back in &mut model.backs {
                if drops && back.ended.is_none() && back.dropped.is_none() {
                    back.dropped = Some(at);
                }
            }
            // One runs at a time, and the one that was asked for last is next.
            if !model.runs_back() {
                let waits = |back: &&mut Back| back.began.is_none() && back.dropped.is_none();
                if let Some(back) = model.backs.iter_mut().rev().find(waits) {
                    back.began = Some(at);
                }
            }
        }
        model
    }

    fn runs_back(&self) -> bool {
        let runs = |back: &Back| back.began.is_some() && back.ended.is_none();
        self.backs.iter().any(runs)
    }

    /// The jobs of submission `of` that have not ended before the event `now`.
    fn unfinished(&self, of: usize, now: usize) -> usize {
        let open = |job: &usize| self.ended(of, *job, now).is_none();
        (0..self.jobs).filter(open).count()
    }

    /// Where the job ended, if it did before the event `now`.
    fn ended(&self, of: usize, job: usize, now: usize) -> Option<usize> {
        let end = Event::End { of, job };
        let mut before = self.events[..now].iter();
        before.position(|event| *event == end)
    }

    fn edited(&self, from: usize, to: usize) -> bool {
        self.events[from..to].contains(&Event::Edit)
    }

    /// The submissions before the event `now`.
    fn submitted(&self, now: usize) -> usize {
        self.submits.iter().filter(|submit| **submit < now).count()
    }

    /// Where the entry of submission `of` was evicted.
    fn evicted(&self, of: usize) -> Option<usize> {
        self.submits.get(of + CAPACITY).copied()
    }

    /// What a cancellation as the event `now` acts on: the latest
    /// submission, or else the back-computations, or else the newest of the
    /// other submissions, each only while it runs and was not cancelled.
    fn target(&self, now: usize) -> Option<Target> {
        let submitted = self.submitted(now);
        let runs = |of: &usize| {
            let cancelled = self.cancels.iter().any(|(_, was)| was == of);
            self.unfinished(*of, now) > 0 && !cancelled
        };
        let newest = (0..submitted).rev().find(runs);
        let back = |back: &Back| back.dropped.is_none() && back.ended.is_none();
        match newest {
            Some(of) if of + 1 == submitted => Some(Target::Submission(of)),
            _ if self.backs.iter().any(back) => Some(Target::BackComputations),
            older => older.map(Target::Submission),
        }
    }

    /// What the column of job `job` shows before the event `now`, without
    /// back-computations.
    fn result(&self, of: usize, job: usize, now: usize) -> Shows {
        let Some(end) = self.ended(of, job, now) else {
            return Shows::Pending;
        };
        if self.cancels.iter().any(|(at, was)| *was == of && *at < end) {
            Shows::Cancelled
        } else {
            Shows::Value(text(of, job, self.jobs))
        }
    }

    /// What both columns show before the event `now`.
    fn columns(&self, of: usize, now: usize) -> Both {
        let mut backs = self.backs.iter().filter(|back| back.of == of);
        let approximate = if backs.any(|back| back.value().is_some_and(|end| end < now)) {
            Shows::Value(text(of, 2, self.jobs))
        } else if self.jobs == 2 {
            self.result(of, 0, now)
        } else {
            Shows::Absent
        };
        (self.result(of, self.jobs - 1, now), approximate)
    }

    fn stands(&self, of: usize) -> Stands {
        let Some(back) = self.backs.iter().find(|back| back.of == of) else {
            return Stands::Nothing;
        };
        match (back.began, back.dropped, back.ended) {
            (_, Some(_), Some(_)) => Stands::Cancelled,
            (_, None, Some(_)) => Stands::Nothing,
            (Some(_), _, None) => Stands::Running,
            (None, Some(_), None) => Stands::Nothing,
            (None, None, None) => Stands::Queued,
        }
    }

    /// The submission that takes the slot with the event at `at`: a result
    /// that arrives for the latest submission while the line was not edited
    /// since puts its entry there, once the entry has a value.
    fn takes(&self, at: usize) -> Option<usize> {
        let Event::End { of, .. } = self.events[at] else {
            return None;
        };
        let current = self.submitted(at) == of + 1 && !self.edited(self.submits[of], at);
        let (exact, approximate) = self.columns(of, at + 1);
        let value = [exact, approximate]
            .iter()
            .any(|shows| matches!(shows, Shows::Value(_)));
        (current && value).then_some(of)
    }

    /// The submission whose terminal state the event at `at` delivers.
    fn delivers(&self, at: usize) -> Option<usize> {
        match self.events[at] {
            Event::End { of, .. } => Some(of),
            Event::EndBack => {
                let mut backs = self.backs.iter();
                Some(backs.find(|back| back.ended == Some(at))?.of)
            }
            _ => None,
        }
    }

    /// Whether the event at `at` delivers a terminal state too late for its
    /// entry.
    fn is_late(&self, at: usize) -> bool {
        let evicted = |of| self.evicted(of).is_some_and(|evicted| evicted < at);
        self.delivers(at).is_some_and(evicted)
    }

    /// The state after all events.
    fn state(&self) -> State {
        let now = self.events.len();
        let count = self.submits.len();
        let entry = |of| (of, self.columns(of, now), self.stands(of));
        // The slot follows its entry while the history holds it.
        let slot = (0..now).rev().find_map(|at| self.takes(at)).map(|of| {
            let shown = self.columns(of, self.evicted(of).unwrap_or(now));
            let stale = of + 1 != count || self.edited(self.submits[of], now);
            (of, shown, stale)
        });
        let live = (0..count).map(|of| self.unfinished(of, now)).sum::<usize>();
        let target = self.target(now);
        State {
            entries: (count.saturating_sub(CAPACITY)..count).map(entry).collect(),
            slot,
            target,
            cancelling: target.is_none() && (live > 0 || self.runs_back()),
            running: live > 0,
            live: live + usize::from(self.runs_back()),
            discarded: (0..now).filter(|at| self.is_late(*at)).count() as u64,
        }
    }

    /// How the delivery with the last event is judged and where it goes. A
    /// back-computation is never current.
    fn delivery(&self) -> Option<(Judgement, Destination)> {
        let last = self.events.len().checked_sub(1)?;
        let of = self.delivers(last)?;
        let judgement = if self.edited(self.submits[of], last) {
            Judgement::Stale
        } else if of + 1 == self.submits.len() && self.events[last] != Event::EndBack {
            Judgement::Current
        } else {
            Judgement::Superseded
        };
        let destination = if self.is_late(last) {
            Destination::Discarded
        } else {
            Destination::Entry
        };
        Some((judgement, destination))
    }
}

/// `column` as the model writes it.
fn read(column: &Column) -> Checked<Shows> {
    let outcome = match column {
        Column::Absent => return Ok(Shows::Absent),
        Column::Pending => return Ok(Shows::Pending),
        Column::Ended(outcome) => outcome,
    };
    match outcome.item().map(|item| &item.content) {
        Some(Content::Value(text)) => Ok(Shows::Value(text.clone())),
        None if outcome.state() == TerminalState::Cancelled => Ok(Shows::Cancelled),
        _ => Err(format!("an outcome that no job gave: {outcome:?}").into()),
    }
}

/// The Scratchpad with its result slot and what stands for its job layer.
#[derive(Clone)]
struct World {
    part: Part,
    core: Machine,
    backend: ControllableBackend,
    session: SessionId,
    pad: Scratchpad,
    slot: ResultSlot<Columns, GroupId>,
    /// The submissions with their jobs.
    groups: Vec<(GroupId, Vec<JobId>)>,
    /// The back-computation that runs.
    back: Option<GroupId>,
    events: Vec<Event>,
}

impl World {
    fn new(part: Part) -> Checked<World> {
        let mut core = Machine::new();
        let session = core.open_session()?;
        let pad = Scratchpad::new().with_history_capacity(CAPACITY);
        let mut pad = pad.ok_or("no capacity")?;
        pad.insert_char('1')?;
        Ok(World {
            part,
            core,
            backend: ControllableBackend::new(),
            session,
            pad,
            slot: ResultSlot::new(),
            groups: Vec::new(),
            back: None,
            events: Vec::new(),
        })
    }

    /// Carries out the commands of the core, as the job layer does.
    fn execute(&mut self, commands: Vec<Command>) -> Checked {
        for command in commands {
            match command {
                Command::Hand(request) => self.backend.submit(request),
                Command::SetCancel(id) => self.backend.cancel(id),
                other => return Err(format!("an unknown command: {other:?}").into()),
            }
        }
        while let Some(report) = self.backend.try_report() {
            self.core.report(report);
        }
        Ok(())
    }

    /// Hands `jobs` to the core, each with the value `texts` and the gate at
    /// which it waits.
    fn hand(
        &mut self,
        jobs: Vec<Submission>,
        texts: impl Iterator<Item = (String, Gate)>,
        versions: Versions,
    ) -> Checked<Vec<JobId>> {
        for (order, (text, gate)) in (self.backend.received()..).zip(texts) {
            let line = format!("value\t{}\t0\t0\t{text}", versions.source.get());
            let plan: Plan = answer(&line, versions).gate(gate, Release::Manual);
            self.backend.plan(order, plan);
        }
        let jobs = jobs.into_iter().map(|job| (job, None)).collect();
        let (accepted, commands) = self.core.submit_group(jobs);
        self.execute(commands)?;
        Ok(accepted?)
    }

    fn submit(&mut self) -> Checked {
        let (of, jobs) = (self.groups.len(), self.part.jobs);
        let limits = Limits::new();
        let mut prepared = self
            .pad
            .prepare(self.session, Operation::Eval, "", limits, None)?;
        if jobs == 2 {
            let approximate = Request::new(Operation::Eval, "", "an approximation");
            prepared = prepared.with_approximate(approximate);
        }
        let Prepared { group, pending } = prepared;
        // The first job runs until it ends; the second one waits before it
        // starts, so its cancellation ends it at once.
        let gates = [Gate::Finished, Gate::Started];
        let texts = (0..jobs).map(|job| (text(of, job, jobs), gates[job]));
        let versions = group.versions();
        let jobs = self.hand(group.into_jobs(), texts, versions)?;
        let id = self.pad.accept(pending, Ok(GroupId::new(jobs[0])))?;
        self.groups.push((id, jobs));
        Ok(())
    }

    /// Lets the job `id` end, delivers its terminal state and shows its entry.
    fn end(&mut self, id: JobId) -> Checked<Delivery> {
        // Every job was accepted, so the backend got them in the order of
        // their identities.
        let order = usize::try_from(id.get() - 1)?;
        self.backend.release(order, Gate::Started);
        self.backend.release(order, Gate::Finished);
        self.execute(Vec::new())?;
        let terminal = self.core.take(id).ok_or("not terminal")?;
        let delivery = self.pad.deliver(&terminal);
        show(&self.pad, delivery, &mut self.slot, columns);
        Ok(delivery)
    }

    /// Does what the Scratchpad asks for after an event: cancels, and submits
    /// the next back-computation.
    fn settle(&mut self) -> Checked {
        for id in self.pad.take_cancels() {
            let group = self.groups.iter().find(|(group, _)| *group == id);
            let jobs = group.map_or(vec![id.first()], |(_, jobs)| jobs.clone());
            for job in jobs {
                let (_, commands) = self.core.cancel(job);
                self.execute(commands)?;
            }
        }
        let mut asked = None;
        let lines = RequestLines::new(self.pad.line().snapshot());
        let group = self
            .pad
            .next_back_computation(self.session, 0, |entry, column, digits| {
                asked = Some((entry.id(), column, digits));
                BackInput::Submit {
                    request: Request::new(Operation::Eval, "", "an approximation"),
                    lines: lines.clone(),
                }
            });
        let Some(group) = group else {
            return Ok(());
        };
        let (id, column, digits) = asked.ok_or("nobody asked what to submit")?;
        assert_eq!((column, digits), (BackColumn::Approximate, DIGITS));
        let value = text(self.number(id)?, 2, self.part.jobs);
        let texts = [(value, Gate::Finished)].into_iter();
        let versions = group.versions();
        let jobs = self.hand(group.into_jobs(), texts, versions)?;
        let id = self.pad.accept_back(Ok(GroupId::new(jobs[0])))?;
        assert_eq!(self.back.replace(id), None, "one runs at a time");
        assert!(self.pad.take_cancels().is_empty());
        Ok(())
    }

    /// The number of the submission with the identity `id`.
    fn number(&self, id: GroupId) -> Checked<usize> {
        let found = self.groups.iter().position(|(group, _)| *group == id);
        Ok(found.ok_or("a group that was never submitted")?)
    }

    fn stands(&self, id: GroupId) -> Checked<Stands> {
        match self.pad.back_state(id, BackColumn::Approximate) {
            None => Ok(Stands::Nothing),
            Some(BackState::Queued { digits: DIGITS }) => Ok(Stands::Queued),
            Some(BackState::Running { digits: DIGITS }) => Ok(Stands::Running),
            Some(BackState::NoValue(NoValue::Cancelled)) => Ok(Stands::Cancelled),
            other => Err(format!("a state that no event gives: {other:?}").into()),
        }
    }

    /// The state that the test compares with the model.
    fn state(&self) -> Checked<State> {
        let entries: Checked<Vec<_>> = self
            .pad
            .history()
            .iter()
            .map(|entry| {
                let both = (read(entry.exact())?, read(entry.approximate())?);
                Ok((self.number(entry.id())?, both, self.stands(entry.id())?))
            })
            .collect();
        let latest = self.pad.latest();
        let (held, stale) = match self.slot.shown(self.pad.versions(), latest.as_ref()) {
            Shown::Empty => (None, false),
            Shown::Current(held) => (Some(held), false),
            Shown::Stale(held) => (Some(held), true),
        };
        let slot = match held {
            None => None,
            Some((exact, approximate)) => {
                let both = (read(exact)?, read(approximate)?);
                Some((submission_of(&both)?, both, stale))
            }
        };
        let target = match self.pad.cancel_target() {
            None => None,
            Some(CancelTarget::Group(id)) => Some(Target::Submission(self.number(id)?)),
            Some(CancelTarget::BackComputations) => Some(Target::BackComputations),
            Some(other) => return Err(format!("an unknown target: {other:?}").into()),
        };
        // The Scratchpad counts the free places without asking the job layer.
        let live = self.core.live();
        let free = MAX_LIVE_JOBS - live;
        assert!(self.pad.has_room(free, 0) && !self.pad.has_room(free + 1, 0));
        Ok(State {
            entries: entries?,
            slot,
            target,
            cancelling: self.pad.is_cancelling(),
            running: self.pad.has_running_job(),
            live,
            discarded: self.pad.discarded(),
        })
    }

    /// Takes the step `event` and compares the state with the model.
    fn step(&mut self, event: Event) -> Checked {
        self.events.push(event);
        let mut delivery = None;
        match event {
            Event::Submit => self.submit()?,
            Event::End { of, job } => delivery = Some(self.end(self.groups[of].1[job])?),
            Event::EndBack => {
                let back = self.back.take().ok_or("no back-computation runs")?;
                delivery = Some(self.end(back.first())?);
            }
            Event::Ask { of } => {
                let id = self.groups[of].0;
                self.pad.ask(id, BackColumn::Approximate, DIGITS)?;
            }
            Event::Edit => self.pad.insert_char('0')?,
            Event::Cancel => {
                let target = self.pad.cancel_target();
                assert!(target.is_some() && self.pad.cancel() == target);
            }
        }
        self.settle()?;
        let model = Model::new(&self.events, self.part.jobs);
        assert_eq!(self.state()?, model.state(), "{:?}", self.events);
        let judged = delivery.map(|done| (done.judgement, done.destination));
        assert_eq!(judged, model.delivery(), "{:?}", self.events);
        Ok(())
    }

    /// Whether the job `job` of submission `of` has ended.
    fn has_ended(&self, of: usize, job: usize) -> bool {
        self.events.contains(&Event::End { of, job })
    }

    /// The events that can come next within the bounds of the part.
    fn next(&self) -> Vec<Event> {
        let used = |kind: fn(&&Event) -> bool| self.events.iter().filter(kind).count();
        let submissions = 0..self.groups.len();
        let mut next = Vec::new();
        if self.groups.len() < self.part.submissions {
            next.push(Event::Submit);
        }
        for of in submissions.clone() {
            let left = (0..self.part.jobs).filter(|job| !self.has_ended(of, *job));
            next.extend(left.map(|job| Event::End { of, job }));
        }
        if self.back.is_some() {
            next.push(Event::EndBack);
        }
        if used(|event| matches!(event, Event::Ask { .. })) < self.part.asks {
            let can = |of: &usize| {
                let held = self.pad.entry(self.groups[*of].0).is_some();
                held && self.has_ended(*of, 0) && !self.events.contains(&Event::Ask { of: *of })
            };
            next.extend(submissions.filter(can).map(|of| Event::Ask { of }));
        }
        if !self.groups.is_empty() && used(|event| **event == Event::Edit) < self.part.edits {
            next.push(Event::Edit);
        }
        let can_cancel = self.pad.cancel_target().is_some();
        if can_cancel && used(|event| **event == Event::Cancel) < self.part.cancels {
            next.push(Event::Cancel);
        }
        next
    }

    /// Whether the events so far are a whole order of the part.
    fn is_order(&self) -> bool {
        self.groups.len() == self.part.submissions && self.core.live() == 0
    }
}

/// The submission whose values the columns `both` show.
fn submission_of((exact, approximate): &Both) -> Checked<usize> {
    let number = |shows: &Shows| match shows {
        Shows::Value(text) => text.split('.').next()?.parse().ok(),
        _ => None,
    };
    let of = number(exact).or(number(approximate));
    Ok(of.ok_or("a slot without a value")?)
}

/// The orders of one part, counted, and how often the slot went from a
/// submission to an older one.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    orders: usize,
    went_back: usize,
}

/// Runs every order that begins with the events of `world`.
fn run(world: &World, counts: &mut Counts) -> Checked {
    counts.orders += usize::from(world.is_order());
    let held =
        |world: &World| -> Checked<Option<usize>> { Ok(world.state()?.slot.map(|(of, ..)| of)) };
    let before = held(world)?;
    for event in world.next() {
        let mut next = world.clone();
        next.step(event)?;
        counts.went_back += usize::from(held(&next)? < before);
        run(&next, counts)?;
    }
    Ok(())
}

#[test]
fn no_order_lets_an_older_result_cover_a_newer_one() {
    // The parts are independent, so each has a thread of its own.
    let count = |part| {
        let mut counts = Counts::default();
        let ran = World::new(part).and_then(|world| run(&world, &mut counts));
        ran.map(|()| counts).map_err(|error| error.to_string())
    };
    let ran = thread::scope(|scope| {
        PARTS
            .map(|part| (part, scope.spawn(move || count(part))))
            .map(|(part, ran)| (part, ran.join()))
    });
    let mut total = 0;
    for (part, counts) in ran {
        let counts = counts.expect("every state is that of the model").unwrap();
        println!("{part:?}: {counts:?}");
        assert_eq!(counts.orders, part.orders, "{part:?}");
        assert_eq!(counts.went_back, 0, "{part:?}");
        total += counts.orders;
    }
    assert!(total <= MOST_ORDERS, "{total}");
}
