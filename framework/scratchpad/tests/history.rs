//! The history: one entry for each accepted submission, with the snapshot
//! and the versions it was prepared from; late results in their own entry;
//! refused submissions; the bound with its eviction of the oldest entry,
//! whose job is not cancelled; and pairs of an exact and an approximate
//! job, whose results fill the two columns of one entry and appear
//! together in the result slot; and entries that are deleted and come back.

mod support;

use kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_jobs::{Limits, MAX_LIVE_JOBS, Operation, Rejected, Request, TerminalState};
use kosmo_math_model::display::{Content, ErrorKind, LimitId};
use kosmo_math_model::version::Judgement;
use kosmo_scratchpad::{
    Change, Column, Destination, Entry, GroupId, MAX_HISTORY_ENTRIES, NotAccepted, Prepared,
    Scratchpad, Submitted, UndoOutcome,
};
use kosmo_ui::{ResultSlot, Shown};
use support::{
    Checked, Columns, DIVISION_BY_ZERO, Jobs, SUM, answer, cases, columns, fill, listed, numbers,
    ones, show,
};

#[test]
fn a_late_result_goes_only_into_the_entry_of_its_own_version() -> Checked {
    cases::late_result()
}

#[test]
fn the_oldest_entry_is_evicted_past_the_bound() -> Checked {
    let ids = cases::eviction()?;
    assert_eq!(ids.len(), MAX_HISTORY_ENTRIES + 1);
    Ok(())
}

#[test]
fn an_entry_keeps_the_line_as_it_was_prepared() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let prepared = pad.line().snapshot();
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    jobs.layer
        .controllable()
        .plan(0, answer(SUM, pending.versions()));
    let answer = jobs.hand(group);
    // An edit between the submission and its acceptance.
    pad.insert_char('0')?;
    let id = pad.accept(pending, answer)?;

    let entry = pad.entry(id).ok_or("no entry")?;
    assert_eq!(entry.input(), &prepared);
    assert_eq!(numbers(entry.versions()), (1, 0, 0));
    assert_eq!(pad.versions().source.get(), 2);
    // Its result is stale, since the line changed after it was prepared.
    let delivery = pad.deliver(&jobs.take(id)?);
    assert_eq!(delivery.judgement, Judgement::Stale);
    assert_eq!(delivery.destination, Destination::Entry);
    Ok(())
}

#[test]
fn a_refused_submission_appends_no_entry_and_is_not_the_latest() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let mut ids = Vec::new();
    // Eight jobs without a plan wait before they start.
    for _ in 0..MAX_LIVE_JOBS {
        pad.insert_char('1')?;
        let Prepared { group, pending } =
            pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
        ids.push(pad.accept(pending, jobs.hand(group))?);
    }
    pad.insert_char('1')?;
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let before = pad.clone();
    let refused = jobs.hand(group);
    assert_eq!(
        refused,
        Err(Rejected::Full {
            live: MAX_LIVE_JOBS
        })
    );
    assert_eq!(
        pad.accept(pending, refused),
        Err(NotAccepted::Refused(Rejected::Full {
            live: MAX_LIVE_JOBS
        }))
    );

    assert_eq!(pad, before);
    let held: Vec<GroupId> = pad.history().iter().map(Entry::id).collect();
    assert_eq!(held, ids);
    assert_eq!(pad.latest(), ids.last().copied());
    Ok(())
}

#[test]
fn the_job_of_an_evicted_entry_runs_on_and_its_result_is_discarded() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let mut ids = Vec::new();
    for k in 1..=MAX_HISTORY_ENTRIES + 1 {
        pad.insert_char('1')?;
        let versions = pad.versions();
        let plan = answer(&ones(k), versions);
        // The first job waits before its end until the last acceptance.
        let plan = if k == 1 {
            plan.gate(Gate::Finished, Release::Manual)
        } else {
            plan
        };
        let id = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
        ids.push(id);
        assert!(jobs.layer.live_jobs() <= 2);
        if k > 1 {
            assert_eq!(pad.deliver(&jobs.take(id)?).destination, Destination::Entry);
        }
    }
    let first = ids[0];
    assert_eq!(pad.entry(first), None);
    let before = pad.history().to_vec();

    jobs.release(0);
    let terminal = jobs.take(first)?;
    assert_eq!(terminal.record().state(), TerminalState::Completed);
    assert!(!jobs.layer.backend().was_cancelled(0));
    assert!(jobs.layer.backend().cancels().is_empty());
    let delivery = pad.deliver(&terminal);
    assert_eq!(delivery.destination, Destination::Discarded);
    assert_eq!(delivery.entry, None);
    assert_eq!(delivery.judgement, Judgement::Stale);
    assert_eq!(pad.discarded(), 1);
    assert_eq!(pad.history(), before.as_slice());
    assert_eq!(jobs.layer.live_jobs(), 0);
    Ok(())
}

/// The output line of an approximation of `1/3+1/6` at the versions 1, 0
/// and 0.
const APPROXIMATE: &str = "value\t1\t0\t0\t0.5";

/// The output line of a job at the versions 1, 0 and 0 that reached its
/// limit of work.
const OUT_OF_WORK: &str =
    "error\t1\t0\t0\tResourceLimit\t-\tField(max_work)\t-\t1000000\tRequired(1000001)\tm";

/// `column` in words.
fn in_words(column: &Column) -> String {
    let outcome = match column {
        Column::Absent => return "absent".into(),
        Column::Pending => return "pending".into(),
        Column::Ended(outcome) => outcome,
    };
    match outcome.item().map(|item| &item.content) {
        Some(Content::Value(text)) => text.clone(),
        Some(Content::Error {
            kind: ErrorKind::ResourceLimit(reached),
            ..
        }) => match &reached.limit {
            LimitId::Field(name) => format!("limit {name}"),
            other => format!("{other:?}"),
        },
        Some(Content::Error { kind, .. }) => format!("error {}", kind.name()),
        Some(other) => format!("{other:?}"),
        None => format!("{:?}", outcome.state()),
    }
}

/// A Scratchpad whose line `1/3+1/6` was submitted as a pair, with its job
/// layer and the result slot of whoever shows it. Each job waits before its
/// end.
struct Pair {
    jobs: Jobs,
    pad: Scratchpad,
    slot: ResultSlot<Columns, GroupId>,
    submitted: Submitted,
}

impl Pair {
    /// The pair whose approximate and exact jobs answer with the lines
    /// `approximate` and `exact`.
    fn new(approximate: &str, exact: &str) -> Checked<Pair> {
        let mut jobs = Jobs::new()?;
        let mut pad = Scratchpad::new();
        pad.insert_text("1/3+1/6")?;
        let versions = pad.versions();
        let held = |line| answer(line, versions).gate(Gate::Finished, Release::Manual);
        let submitted = jobs.submit_pair(&mut pad, held(approximate), held(exact))?;
        let pair = Pair {
            jobs,
            pad,
            slot: ResultSlot::new(),
            submitted,
        };
        assert_eq!(pair.state(), "pending, pending; empty");
        Ok(pair)
    }

    /// Lets the job `order` of the pair end, delivers it and shows the entry.
    fn arrive(&mut self, order: usize) -> Checked<Judgement> {
        self.jobs.release(order);
        let terminal = self.jobs.take_job(self.submitted.jobs[order])?;
        let delivery = self.pad.deliver(&terminal);
        assert_eq!(delivery.destination, Destination::Entry);
        assert_eq!(delivery.entry, Some(self.submitted.group));
        show(&self.pad, delivery, &mut self.slot, columns);
        Ok(delivery.judgement)
    }

    /// The exact column, the approximate column and what the slot shows. A
    /// slot that shows anything shows the columns of the entry.
    fn state(&self) -> String {
        let kept = self.pad.kept_entry(self.submitted.group);
        let Some(entry) = kept else {
            return "evicted".into();
        };
        let latest = self.pad.latest();
        let (word, held) = match self.slot.shown(self.pad.versions(), latest.as_ref()) {
            Shown::Empty => ("empty", None),
            Shown::Current(held) => ("current", Some(held)),
            Shown::Stale(held) => ("stale", Some(held)),
        };
        if let Some((exact, approximate)) = held {
            assert_eq!((exact, approximate), (entry.exact(), entry.approximate()));
        }
        let (exact, approximate) = (in_words(entry.exact()), in_words(entry.approximate()));
        assert_eq!(
            entry.is_pending(),
            exact == "pending" || approximate == "pending"
        );
        format!("{exact}, {approximate}; {word}")
    }
}

#[test]
fn a_pair_whose_approximation_comes_first_shows_it_at_once() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    assert_eq!(pair.arrive(0)?, Judgement::Current);
    assert_eq!(pair.state(), "pending, 0.5; current");
    assert_eq!(pair.arrive(1)?, Judgement::Current);
    assert_eq!(pair.state(), "1/2, 0.5; current");
    Ok(())
}

#[test]
fn a_pair_whose_exact_result_comes_first_ends_the_same() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    assert_eq!(pair.arrive(1)?, Judgement::Current);
    assert_eq!(pair.state(), "1/2, pending; current");
    assert_eq!(pair.arrive(0)?, Judgement::Current);
    assert_eq!(pair.state(), "1/2, 0.5; current");
    Ok(())
}

#[test]
fn a_pair_of_which_one_half_fails_keeps_the_other() -> Checked {
    let mut pair = Pair::new(DIVISION_BY_ZERO, SUM)?;
    pair.arrive(0)?;
    assert_eq!(pair.state(), "pending, error DivisionByZero; current");
    pair.arrive(1)?;
    assert_eq!(pair.state(), "1/2, error DivisionByZero; current");
    Ok(())
}

#[test]
fn a_pair_of_which_one_half_is_cancelled_keeps_the_other() -> Checked {
    // The exact result comes first, then the user cancels what still runs.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.arrive(1)?;
    pair.jobs.layer.cancel(pair.submitted.jobs[0]);
    pair.arrive(0)?;
    assert_eq!(pair.state(), "1/2, Cancelled; current");

    // Cancelled before the other half ends: a cancellation has nothing to
    // show, so the slot stays empty until the exact result comes.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.jobs.layer.cancel(pair.submitted.jobs[0]);
    pair.arrive(0)?;
    assert_eq!(pair.state(), "pending, Cancelled; empty");
    pair.arrive(1)?;
    assert_eq!(pair.state(), "1/2, Cancelled; current");

    // The other way round: the approximation comes, and the exact job is
    // cancelled.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.arrive(0)?;
    pair.jobs.layer.cancel(pair.submitted.jobs[1]);
    pair.arrive(1)?;
    assert_eq!(pair.state(), "Cancelled, 0.5; current");
    Ok(())
}

#[test]
fn a_pair_of_which_one_half_reaches_a_limit_names_it() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, OUT_OF_WORK)?;
    pair.arrive(0)?;
    pair.arrive(1)?;
    assert_eq!(pair.state(), "limit max_work, 0.5; current");
    Ok(())
}

#[test]
fn the_second_result_of_a_pair_follows_after_an_edit_and_stays_stale() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.arrive(0)?;
    pair.pad.insert_char('0')?;
    assert_eq!(pair.state(), "pending, 0.5; stale");
    assert_eq!(pair.arrive(1)?, Judgement::Stale);
    assert_eq!(pair.state(), "1/2, 0.5; stale");
    Ok(())
}

#[test]
fn the_results_of_a_pair_stay_out_of_the_slot_of_a_newer_submission() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.arrive(0)?;
    let versions = pair.pad.versions();
    let newer = answer(SUM, versions);
    let id = pair
        .jobs
        .submit(&mut pair.pad, Operation::Eval, "", newer)?;
    assert_eq!(id.to_string(), "job 3");
    assert_eq!(pair.state(), "pending, 0.5; stale");
    let delivery = pair.pad.deliver(&pair.jobs.take(id)?);
    assert_eq!(delivery.judgement, Judgement::Current);
    show(&pair.pad, delivery, &mut pair.slot, columns);
    let held = pair.slot.clone();

    // The exact result of the pair goes into its entry only.
    assert_eq!(pair.arrive(1)?, Judgement::Superseded);
    assert_eq!(in_words(pair.pad.history()[0].exact()), "1/2");
    assert_eq!(pair.slot, held);
    Ok(())
}

#[test]
fn a_pair_that_does_not_fit_leaves_no_half_behind() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let waiting = || Plan::new().gate(Gate::Started, Release::Manual);
    for _ in 1..MAX_LIVE_JOBS {
        pad.insert_char('1')?;
        jobs.submit(&mut pad, Operation::Eval, "", waiting())?;
    }
    pad.insert_char('1')?;
    let before = pad.clone();
    let limits = Limits::new();
    let prepared = pad.prepare(jobs.session, Operation::Eval, "", limits, None)?;
    let pair = prepared.with_approximate(Request::new(Operation::Eval, "", "1"));
    let answer = jobs.hand(pair.group);
    assert_eq!(answer, Err(Rejected::Full { live: 7 }));
    let refused = pad.accept(pair.pending, answer);
    assert_eq!(
        refused,
        Err(NotAccepted::Refused(Rejected::Full { live: 7 }))
    );
    assert_eq!(pad, before);
    assert_eq!(jobs.layer.backend().received(), 7);

    // A single job still fits, and gets the next identity.
    let id = jobs.submit(&mut pad, Operation::Eval, "", waiting())?;
    assert_eq!(id.to_string(), "job 8");
    Ok(())
}

#[test]
fn the_second_job_of_a_pair_is_not_the_next_submission() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    let latest = pair.submitted.group;
    let limits = Limits::new();
    let session = pair.jobs.session;
    let again = pair
        .pad
        .prepare(session, Operation::Eval, "", limits, None)?;
    let before = pair.pad.clone();
    for job in &pair.submitted.jobs {
        let id = GroupId::new(*job);
        assert_eq!(
            pair.pad.accept(again.pending.clone(), Ok(id)),
            Err(NotAccepted::NotAfterLatest { id, latest })
        );
        assert_eq!(pair.pad, before);
    }
    Ok(())
}

#[test]
fn a_result_goes_into_an_entry_that_was_deleted_and_comes_back_with_it() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    let id = pair.submitted.group;
    let versions = pair.pad.versions();
    assert!(pair.pad.delete_entry(id));
    assert!(!pair.pad.delete_entry(id), "it is gone already");
    assert_eq!(pair.pad.entry(id), None);
    assert!(pair.pad.history().is_empty());
    // Its jobs run on, and it stays the latest submission.
    assert!(pair.jobs.layer.backend().cancels().is_empty());
    assert!(pair.pad.has_running_job());
    assert_eq!(pair.pad.latest(), Some(id));

    pair.arrive(0)?;
    pair.arrive(1)?;
    assert_eq!(pair.pad.discarded(), 0);
    let kept = pair.pad.kept_entry(id).cloned().ok_or("not kept")?;
    assert_eq!(pair.pad.undo()?, UndoOutcome::Applied);
    let entry = pair.pad.entry(id).ok_or("no entry")?;
    assert_eq!(entry, &kept);
    assert_eq!(entry.versions(), versions);
    assert_eq!(pair.state(), "1/2, 0.5; current");
    // There is nothing more to bring back.
    let before = pair.pad.clone();
    assert_eq!(pair.pad.undo()?, UndoOutcome::Empty);
    assert_eq!(pair.pad, before);
    Ok(())
}

#[test]
fn a_result_is_discarded_when_its_deleted_entry_was_evicted() -> Checked {
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.pad = pair.pad.with_history_capacity(1).ok_or("no capacity")?;
    assert!(pair.pad.delete_entry(pair.submitted.group));
    let newer = fill(&mut pair.jobs, &mut pair.pad, 1)?;
    assert_eq!(pair.state(), "evicted");
    pair.jobs.release(1);
    let terminal = pair.jobs.take_job(pair.submitted.jobs[1])?;
    let delivery = pair.pad.deliver(&terminal);
    assert_eq!(delivery.destination, Destination::Discarded);
    assert_eq!(delivery.entry, None);
    assert_eq!(pair.pad.discarded(), 1);
    // It does not come back either.
    assert_eq!(pair.pad.undo()?, UndoOutcome::Empty);
    assert_eq!(listed(&pair.pad), newer);
    Ok(())
}

#[test]
fn a_deletion_of_which_nothing_is_left_is_no_step() -> Checked {
    let mut jobs = Jobs::new()?;
    let pad = Scratchpad::new().with_history_capacity(2);
    let mut pad = pad.ok_or("no capacity")?;
    let ids = fill(&mut jobs, &mut pad, 2)?;
    assert!(pad.delete_entry(ids[1]));
    assert!(pad.delete_entry(ids[0]));
    // The next one evicts the entry of the latest deletion.
    let next = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(listed(&pad), [ids[1], next[0]]);
    Ok(())
}

#[test]
fn deleting_and_clearing_change_neither_the_line_nor_the_versions() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let ids = fill(&mut jobs, &mut pad, 3)?;
    pad.insert_text("+2")?;
    pad.extend_left();
    let before = pad.clone();
    let entries = pad.history().to_vec();
    assert!(pad.delete_entry(ids[1]));
    assert_eq!(listed(&pad), [ids[0], ids[2]]);
    assert_eq!(pad.clear_history(), 2);
    assert!(pad.history().is_empty());
    assert_eq!(pad.line(), before.line());
    assert_eq!(pad.line().selection(), before.line().selection());
    assert_eq!(pad.versions(), before.versions());
    assert_eq!(pad.latest(), before.latest());
    // An empty history has nothing to clear, and that is no deletion.
    let cleared = pad.clone();
    assert_eq!(pad.clear_history(), 0);
    assert_eq!(pad, cleared);

    // They come back deletion by deletion, each entry to its place, after the
    // edit of the line was undone.
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    let versions = pad.versions();
    assert!(pad.history().is_empty());
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(listed(&pad), [ids[0], ids[2]]);
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(pad.history(), entries.as_slice());
    assert_eq!(pad.versions(), versions);
    Ok(())
}

#[test]
fn deleted_entries_count_toward_the_bound_and_the_oldest_goes_first() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let ids = fill(&mut jobs, &mut pad, MAX_HISTORY_ENTRIES)?;
    // Exactly at the bound nothing is lost.
    let last = MAX_HISTORY_ENTRIES - 1;
    assert!(pad.delete_entry(ids[last]));
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(listed(&pad), ids);

    // One more evicts the oldest, although one of the others is deleted.
    assert!(pad.delete_entry(ids[last]));
    let next = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(pad.history().len(), MAX_HISTORY_ENTRIES - 1);
    assert_eq!(pad.kept_entry(ids[0]), None);
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    let expected = [&ids[1..], &next].concat();
    assert_eq!(listed(&pad), expected);

    // A deleted entry that is the oldest goes too, and one of a cleared
    // history leaves the others to come back.
    assert_eq!(pad.clear_history(), MAX_HISTORY_ENTRIES);
    let newest = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(listed(&pad), newest);
    assert_eq!(
        pad.next_undo(),
        Some(Change::Clearing(MAX_HISTORY_ENTRIES - 1))
    );
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    let expected = [&ids[2..], &next, &newest].concat();
    assert_eq!(listed(&pad), expected);
    Ok(())
}

#[test]
fn a_result_slot_follows_its_entry_when_it_is_deleted() -> Checked {
    // Deleted while it is shown: nothing moves.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    let id = pair.submitted.group;
    pair.arrive(1)?;
    assert!(pair.pad.delete_entry(id));
    assert_eq!(pair.state(), "1/2, pending; current");
    // The second result of the pair still arrives there.
    assert_eq!(pair.arrive(0)?, Judgement::Current);
    assert_eq!(pair.state(), "1/2, 0.5; current");

    // Deleted before anything arrived, with the line as it was submitted.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    assert!(pair.pad.delete_entry(id));
    assert_eq!(pair.arrive(1)?, Judgement::Current);
    assert_eq!(pair.state(), "1/2, pending; current");

    // Deleted and then edited: the slot shows the entry already, and keeps
    // following it.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    pair.arrive(0)?;
    assert!(pair.pad.delete_entry(id));
    pair.pad.insert_char('0')?;
    assert_eq!(pair.arrive(1)?, Judgement::Stale);
    assert_eq!(pair.state(), "1/2, 0.5; stale");

    // Deleted and then edited before anything arrived: it goes into the entry
    // only.
    let mut pair = Pair::new(APPROXIMATE, SUM)?;
    assert!(pair.pad.delete_entry(id));
    pair.pad.insert_char('0')?;
    assert_eq!(pair.arrive(1)?, Judgement::Stale);
    assert_eq!(pair.state(), "1/2, pending; empty");
    Ok(())
}

#[test]
fn neighbours_are_found_also_of_an_entry_that_is_gone() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    assert_eq!(pad.latest(), None);
    let ids = fill(&mut jobs, &mut pad, 4)?;
    let walk = |pad: &Scratchpad, from: GroupId, back: bool| {
        let next = |id: &GroupId| {
            if back {
                pad.entry_before(*id)
            } else {
                pad.entry_after(*id)
            }
        };
        let steps = std::iter::successors(Some(from), next);
        // More than there are entries, so a walk that never ends fails.
        steps.take(MAX_HISTORY_ENTRIES).collect::<Vec<_>>()
    };
    let backwards: Vec<GroupId> = ids.iter().rev().copied().collect();
    assert_eq!(walk(&pad, ids[3], true), backwards);
    assert_eq!(walk(&pad, ids[0], false), ids);

    // The start and one on the way are deleted.
    assert!(pad.delete_entry(ids[3]) && pad.delete_entry(ids[1]));
    assert_eq!(walk(&pad, ids[3], true), [ids[3], ids[2], ids[0]]);
    assert_eq!(pad.entry_after(ids[3]), None);
    assert_eq!(walk(&pad, ids[1], false), [ids[1], ids[2]]);
    pad.clear_history();
    assert_eq!(pad.entry_before(ids[3]), None);
    Ok(())
}
