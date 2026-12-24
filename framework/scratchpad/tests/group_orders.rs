//! Bounded exhaustive enumeration of the orders in which pairs of jobs are
//! submitted, end, are cancelled and are pushed out of the history, with
//! edits of the line between them. In no order does an older submission
//! take the place of a newer one in the result slot, and after every event
//! the entries, the slot, its mark as stale and the discard count are those
//! of a reference model.
//!
//! The enumeration has the parts of [`PARTS`], each with its bounds. The
//! Scratchpad and the result slot are the real ones; the pure core of the
//! job layer and the controllable backend stand for the job layer. All of
//! them can be copied, so orders with a common beginning share its run, and
//! no order needs a thread, a clock or a sleep. The history holds
//! [`CAPACITY`] entries, so the third submission evicts the first entry.
//!
//! The reference model reads the whole list of events anew for each
//! comparison and keeps no state of its own from one event to the next.
//! The test prints the number of orders of each part with `--nocapture`.

mod support;

use kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_jobs::machine::{Command, Machine};
use kosmo_jobs::{JobBackend, JobId, Limits, Operation, Request, SessionId, TerminalState};
use kosmo_math_model::display::Content;
use kosmo_math_model::version::Judgement;
use kosmo_scratchpad::{Column, Delivery, Destination, GroupId, Prepared, Scratchpad};
use kosmo_ui::{ResultSlot, Shown};
use support::{Checked, Columns, answer, columns, show};

/// The entries that the history holds in this test.
const CAPACITY: usize = 2;

/// The bounds of one part of the enumeration, and the number of its orders.
/// An order is complete once every submission was made and every job has ended;
/// an edit that is left can still follow, which makes one more order.
#[derive(Clone, Copy, Debug)]
struct Part {
    /// The submissions, each a pair.
    pairs: usize,
    /// The most edits of the line, each after the first submission.
    edits: usize,
    /// The most cancellations by the user, each while the latest submission
    /// has a job that has not ended.
    cancels: usize,
    /// The orders of the part.
    orders: usize,
}

/// The parts of the enumeration.
const PARTS: [Part; 4] = [
    Part {
        pairs: 1,
        edits: 1,
        cancels: 2,
        orders: 64,
    },
    Part {
        pairs: 2,
        edits: 1,
        cancels: 2,
        orders: 6_044,
    },
    Part {
        pairs: 3,
        edits: 1,
        cancels: 0,
        orders: 22_400,
    },
    Part {
        pairs: 3,
        edits: 0,
        cancels: 1,
        orders: 17_712,
    },
];

/// The most orders of all parts together.
const MOST_ORDERS: usize = 200_000;

/// One event of an order. Submissions are numbered from 0; job 0 of one is
/// its approximate job and job 1 its exact one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The line is submitted as a pair.
    Submit,
    /// The terminal state of a job is delivered.
    End { pair: usize, job: usize },
    /// A character is typed.
    Edit,
    /// The user cancels.
    Cancel,
}

/// What a column shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shows {
    Pending,
    Value(String),
    Cancelled,
}

/// What the test compares after each event.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    /// The entries, oldest first: the number of the submission, its exact
    /// column and its approximate one.
    entries: Vec<(usize, Shows, Shows)>,
    /// The submission that the slot holds with its columns, and whether it
    /// is shown as stale.
    slot: Option<(usize, Shows, Shows, bool)>,
    /// The terminal states that found no entry.
    discarded: u64,
}

/// The value of job `job` of submission `pair`.
fn text(pair: usize, job: usize) -> String {
    match job {
        0 => format!("{pair}.5"),
        _ => format!("{pair}"),
    }
}

/// The reference model: the state after `events`, and what the delivery of
/// the last one, if it is one, was judged.
fn expected(events: &[Event]) -> (State, Option<(Judgement, Destination)>) {
    let submits: Vec<usize> = (0..events.len())
        .filter(|at| events[*at] == Event::Submit)
        .collect();
    let edited = |from: usize, to: usize| events[from..to].contains(&Event::Edit);
    // The latest submission before the event at `at`.
    let latest = |at: usize| submits.iter().filter(|submit| **submit < at).count() - 1;
    let evicted = |pair: usize| submits.get(pair + CAPACITY).copied();
    let ended = |pair, job| {
        let end = Event::End { pair, job };
        events.iter().position(|event| *event == end)
    };
    // What a column shows before the event at `now`.
    let shows = |pair: usize, job: usize, now: usize| {
        let Some(end) = ended(pair, job).filter(|end| *end < now) else {
            return Shows::Pending;
        };
        let cancelled =
            (submits[pair]..end).any(|at| events[at] == Event::Cancel && latest(at) == pair);
        if cancelled {
            Shows::Cancelled
        } else {
            Shows::Value(text(pair, job))
        }
    };
    let columns = |pair, now| (shows(pair, 1, now), shows(pair, 0, now));

    let now = events.len();
    let first = submits.len().saturating_sub(CAPACITY);
    let entries = (first..submits.len())
        .map(|pair| {
            let (exact, approximate) = columns(pair, now);
            (pair, exact, approximate)
        })
        .collect();
    // A result takes the slot when its submission is the latest and the line
    // was not edited since. The slot then follows the entry while the
    // history holds it.
    let takes = |at: usize| match events[at] {
        Event::End { pair, job } => {
            let current = latest(at) == pair && !edited(submits[pair], at);
            let value = matches!(shows(pair, job, now), Shows::Value(_));
            (current && value).then_some(pair)
        }
        _ => None,
    };
    let slot = (0..now).rev().find_map(takes).map(|pair| {
        let (exact, approximate) = columns(pair, evicted(pair).unwrap_or(now));
        let stale = pair + 1 != submits.len() || edited(submits[pair], now);
        (pair, exact, approximate, stale)
    });
    let late = |at: &usize| match events[*at] {
        Event::End { pair, .. } => evicted(pair).is_some_and(|evicted| evicted < *at),
        _ => false,
    };
    let state = State {
        entries,
        slot,
        discarded: (0..now).filter(late).count() as u64,
    };
    let delivery = match events.last() {
        Some(Event::End { pair, .. }) => {
            let judgement = if edited(submits[*pair], now) {
                Judgement::Stale
            } else if pair + 1 != submits.len() {
                Judgement::Superseded
            } else {
                Judgement::Current
            };
            let destination = if late(&(now - 1)) {
                Destination::Discarded
            } else {
                Destination::Entry
            };
            Some((judgement, destination))
        }
        _ => None,
    };
    (state, delivery)
}

/// `column` as the model writes it.
fn read(column: &Column) -> Checked<Shows> {
    let outcome = match column {
        Column::Absent => return Err("a pair without a column".into()),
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
    core: Machine,
    backend: ControllableBackend,
    session: SessionId,
    pad: Scratchpad,
    slot: ResultSlot<Columns, GroupId>,
    /// The submissions with their jobs.
    pairs: Vec<(GroupId, Vec<JobId>)>,
    /// For each submission, which of its jobs have ended.
    ended: Vec<[bool; 2]>,
    events: Vec<Event>,
}

impl World {
    fn new() -> Checked<World> {
        let mut core = Machine::new();
        let session = core.open_session()?;
        let pad = Scratchpad::new().with_history_capacity(CAPACITY);
        let mut pad = pad.ok_or("no capacity")?;
        pad.insert_char('1')?;
        Ok(World {
            core,
            backend: ControllableBackend::new(),
            session,
            pad,
            slot: ResultSlot::new(),
            pairs: Vec::new(),
            ended: Vec::new(),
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

    fn submit(&mut self) -> Checked {
        let versions = self.pad.versions();
        let source = versions.source.get();
        let pair = self.pairs.len();
        for job in 0..2 {
            // The approximate job runs until it ends; the exact one waits
            // before it starts, so its cancellation ends it at once.
            let gate = if job == 0 {
                Gate::Finished
            } else {
                Gate::Started
            };
            let line = format!("value\t{source}\t0\t0\t{}", text(pair, job));
            let plan: Plan = answer(&line, versions).gate(gate, Release::Manual);
            self.backend.plan(2 * pair + job, plan);
        }
        let limits = Limits::new();
        let prepared = self
            .pad
            .prepare(self.session, Operation::Eval, "", limits, None)?;
        let approximate = Request::new(Operation::Eval, "", "an approximation");
        let Prepared { group, pending } = prepared.with_approximate(approximate);
        let jobs = group.into_jobs().into_iter().map(|job| (job, None));
        let (accepted, commands) = self.core.submit_group(jobs.collect());
        self.execute(commands)?;
        let jobs = accepted?;
        let id = self.pad.accept(pending, Ok(GroupId::new(jobs[0])))?;
        self.pairs.push((id, jobs));
        self.ended.push([false; 2]);
        Ok(())
    }

    /// Lets a job end, delivers its terminal state and shows its entry.
    fn end(&mut self, pair: usize, job: usize) -> Checked<Delivery> {
        let order = 2 * pair + job;
        self.backend.release(order, Gate::Started);
        self.backend.release(order, Gate::Finished);
        self.execute(Vec::new())?;
        let id = self.pairs[pair].1[job];
        let terminal = self.core.take(id).ok_or("not terminal")?;
        let delivery = self.pad.deliver(&terminal);
        show(&self.pad, delivery, &mut self.slot, columns);
        self.ended[pair][job] = true;
        Ok(delivery)
    }

    /// Cancels the jobs of the latest submission that have not ended.
    fn cancel(&mut self) -> Checked {
        let (_, jobs) = self.pairs.last().ok_or("nothing to cancel")?;
        for job in jobs.clone() {
            let (_, commands) = self.core.cancel(job);
            self.execute(commands)?;
        }
        Ok(())
    }

    /// The state that the test compares with the model.
    fn state(&self) -> Checked<State> {
        let number = |id: GroupId| {
            let found = self.pairs.iter().position(|(pair, _)| *pair == id);
            found.ok_or("an entry that was never submitted")
        };
        let entries: Checked<Vec<_>> = self
            .pad
            .history()
            .iter()
            .map(|entry| {
                let pair = number(entry.id())?;
                Ok((pair, read(entry.exact())?, read(entry.approximate())?))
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
                let (exact, approximate) = (read(exact)?, read(approximate)?);
                let pair = pair_of(&exact, &approximate)?;
                Some((pair, exact, approximate, stale))
            }
        };
        Ok(State {
            entries: entries?,
            slot,
            discarded: self.pad.discarded(),
        })
    }

    /// Takes the step `event` and compares the state with the model.
    fn step(&mut self, event: Event) -> Checked {
        self.events.push(event);
        let mut delivery = None;
        match event {
            Event::Submit => self.submit()?,
            Event::End { pair, job } => {
                let done = self.end(pair, job)?;
                delivery = Some((done.judgement, done.destination));
            }
            Event::Edit => self.pad.insert_char('0')?,
            Event::Cancel => self.cancel()?,
        }
        let (state, judged) = expected(&self.events);
        assert_eq!(self.state()?, state, "{:?}", self.events);
        assert_eq!(delivery, judged, "{:?}", self.events);
        Ok(())
    }

    /// The events that can come next within the bounds of `part`.
    fn next(&self, part: Part) -> Vec<Event> {
        let used = |event| self.events.iter().filter(|used| **used == event).count();
        let mut next = Vec::new();
        if self.pairs.len() < part.pairs {
            next.push(Event::Submit);
        }
        for (pair, ended) in self.ended.iter().enumerate() {
            let left = (0..2).filter(|job| !ended[*job]);
            next.extend(left.map(|job| Event::End { pair, job }));
        }
        if !self.pairs.is_empty() && used(Event::Edit) < part.edits {
            next.push(Event::Edit);
        }
        let running = self.ended.last().is_some_and(|ended| *ended != [true; 2]);
        if running && used(Event::Cancel) < part.cancels {
            next.push(Event::Cancel);
        }
        next
    }

    /// Whether the events so far are a whole order of `part`.
    fn is_order(&self, part: Part) -> bool {
        self.pairs.len() == part.pairs && self.ended.iter().all(|ended| *ended == [true; 2])
    }
}

/// The submission whose values `exact` and `approximate` are.
fn pair_of(exact: &Shows, approximate: &Shows) -> Checked<usize> {
    let of = |shows: &Shows, job| (0..3).find(|pair| *shows == Shows::Value(text(*pair, job)));
    let pair = of(exact, 1).or(of(approximate, 0));
    Ok(pair.ok_or("a slot without a value")?)
}

/// The orders of one part, counted, and how often the slot went from a
/// submission to an older one.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    orders: usize,
    went_back: usize,
}

/// Runs every order of `part` that begins with the events of `world`.
fn run(world: &World, part: Part, counts: &mut Counts) -> Checked {
    counts.orders += usize::from(world.is_order(part));
    let held = |world: &World| -> Checked<Option<usize>> {
        Ok(world.state()?.slot.map(|(pair, ..)| pair))
    };
    let before = held(world)?;
    for event in world.next(part) {
        let mut next = world.clone();
        next.step(event)?;
        counts.went_back += usize::from(held(&next)? < before);
        run(&next, part, counts)?;
    }
    Ok(())
}

#[test]
fn no_order_of_pairs_lets_an_older_result_cover_a_newer_one() -> Checked {
    let mut total = 0;
    for part in PARTS {
        let mut counts = Counts::default();
        run(&World::new()?, part, &mut counts)?;
        println!("{part:?}: {counts:?}");
        assert_eq!(counts.orders, part.orders, "{part:?}");
        assert_eq!(counts.went_back, 0, "{part:?}");
        total += counts.orders;
    }
    assert!(total <= MOST_ORDERS, "{total}");
    Ok(())
}
