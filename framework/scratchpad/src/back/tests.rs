//! Back-computations on a Scratchpad with a job layer: what they leave in
//! their entries, when they are cancelled, the order of the queue, and what
//! happens while the job layer is full or has not answered.

use kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_jobs::{Limits, MAX_LIVE_JOBS, Operation, OutcomeKind, Rejected, Request};
use kosmo_math_kalyx::{OperandRole, RequestLines};
use kosmo_math_model::display::{Content, LimitId};
use kosmo_math_model::version::{Judgement, SettingsVersion, Versions};
use kosmo_math_model::{EditBuffer, Snapshot};
use kosmo_ui::{ResultSlot, Shown, Tagged, UndoOutcome};

use super::*;
use crate::test_jobs::{Checked, Jobs, answer, report, value};
use crate::{
    CancelTarget, Change, Column, Delivery, Destination, Entry, GroupRequest, MAX_HISTORY_ENTRIES,
    NotAccepted, Prepared, Scratchpad,
};

use BackColumn::{Approximate, Polar};

/// A back-computation as it is handed out: its entry, its column and its
/// number of digits.
type Asked = (GroupId, BackColumn, u32);

/// The text of a back-computation, which is longer than the lines that the
/// tests submit.
const BACK_TEXT: &str = "2/3+0*1234567890123";

/// The value of an approximation with `digits` digits.
fn digits_of(digits: u32) -> String {
    (0..digits).fold("0.".into(), |text, _| text + "6")
}

/// A line with the text `text`.
fn line(text: &str) -> Checked<Snapshot> {
    let mut line = EditBuffer::new();
    line.insert_text(text)?;
    Ok(line.snapshot())
}

/// A job that waits before its end until it is released.
fn held(plan: Plan) -> Plan {
    plan.gate(Gate::Finished, Release::Manual)
}

/// A job that waits before it starts.
fn queued() -> Plan {
    Plan::new().gate(Gate::Started, Release::Manual)
}

/// A job that reaches its limit of work.
fn limited(versions: Versions) -> Plan {
    let limit = "ResourceLimit\t-\tField(max_work)\t-\t10000000\tRequired(10000001)\tm";
    Plan::new().request(report(OutcomeKind::Fault, versions, limit))
}

/// The answer of the job layer when `live` jobs hold its places.
fn full(live: usize) -> NotAccepted {
    NotAccepted::Refused(Rejected::Full { live })
}

/// A Scratchpad with its job layer and the result slot of whoever shows it.
struct Bench {
    jobs: Jobs,
    pad: Scratchpad,
    slot: ResultSlot<(Column, Column), GroupId>,
}

impl Bench {
    fn new() -> Checked<Bench> {
        Ok(Bench {
            jobs: Jobs::new()?,
            pad: Scratchpad::new(),
            slot: ResultSlot::new(),
        })
    }

    /// Submits the line `2/3` alone with the plan `plan`.
    fn submit(&mut self, plan: impl FnOnce(Versions) -> Plan) -> Checked<GroupId> {
        self.pad.clear()?;
        self.pad.insert_text("2/3")?;
        let plan = plan(self.pad.versions());
        self.jobs.submit(&mut self.pad, plan)
    }

    /// Submits a job that runs until it is released.
    fn running(&mut self) -> Checked<GroupId> {
        self.submit(|versions| held(value(versions, "2/3")))
    }

    /// `N` entries with an exact result and no approximation, oldest first.
    fn entries<const N: usize>(&mut self) -> Checked<[GroupId; N]> {
        let mut ids = Vec::new();
        for _ in 0..N {
            let id = self.running()?;
            self.end(id)?;
            ids.push(id);
        }
        Ok(ids.try_into().map_err(|_| "not as many entries")?)
    }

    /// Submits a pair whose approximate job answers with `approximate`, and
    /// gives both jobs, the approximate one first, which wait to be released.
    fn both(&mut self, approximate: impl FnOnce(Versions) -> Plan) -> Checked<[GroupId; 2]> {
        self.pad.clear()?;
        self.pad.insert_text("2/3")?;
        let versions = self.pad.versions();
        let limits = Limits::new();
        let prepared = self
            .pad
            .prepare(self.jobs.session, Operation::Eval, "", limits, None)?;
        let Prepared { group, pending } =
            prepared.with_approximate(Request::new(Operation::Eval, "", "an approximation"));
        let order = self.jobs.layer.backend().received();
        let backend = self.jobs.layer.controllable();
        backend.plan(order, held(approximate(versions)));
        backend.plan(order + 1, held(value(versions, "2/3")));
        let submitted = group.submit(&mut self.jobs.layer)?;
        self.pad.accept(pending, Ok(submitted.group))?;
        Ok([submitted.group, GroupId::new(submitted.jobs[1])])
    }

    /// The same, with the exact job ended.
    fn pair(&mut self, approximate: impl FnOnce(Versions) -> Plan) -> Checked<GroupId> {
        let [id, exact] = self.both(approximate)?;
        self.end(exact)?;
        Ok(id)
    }

    /// An ended pair whose approximation has 6 digits.
    fn six_digits(&mut self) -> Checked<GroupId> {
        let id = self.pair(|versions| value(versions, &digits_of(6)))?;
        self.end(id)?;
        assert_eq!(self.approximation(id), Some(digits_of(6)));
        Ok(id)
    }

    /// Takes the next back-computation from the Scratchpad, with what it is
    /// for, and gives its job the plan that `plan` makes of its digits.
    fn next(
        &mut self,
        plan: impl FnOnce(Versions, u32) -> Plan,
    ) -> Checked<Option<(Asked, GroupRequest)>> {
        let lines = RequestLines::new(line(BACK_TEXT)?);
        let mut asked = None;
        let group =
            self.pad
                .next_back_computation(self.jobs.session, 0, |entry, column, digits| {
                    asked = Some((entry.id(), column, digits));
                    BackInput::Submit {
                        request: Request::new(Operation::Eval, "", BACK_TEXT),
                        lines: lines.clone(),
                    }
                });
        let Some(group) = group else {
            return Ok(None);
        };
        let asked = asked.ok_or("nobody asked what to submit")?;
        let order = self.jobs.layer.backend().received();
        let plan = held(plan(group.versions(), asked.2));
        self.jobs.layer.controllable().plan(order, plan);
        Ok(Some((asked, group)))
    }

    /// Hands out the next back-computation, whose job answers with as many
    /// digits as it is asked for, and gives what it is for and its identity.
    fn hand(&mut self) -> Checked<Option<(Asked, GroupId)>> {
        self.hand_with(|versions, digits| value(versions, &digits_of(digits)))
    }

    /// The same with a plan of its own for the job.
    fn hand_with(
        &mut self,
        plan: impl FnOnce(Versions, u32) -> Plan,
    ) -> Checked<Option<(Asked, GroupId)>> {
        let Some((asked, group)) = self.next(plan)? else {
            return Ok(None);
        };
        let id = self.pad.accept_back(self.jobs.hand(group))?;
        Ok(Some((asked, id)))
    }

    /// Hands out the next back-computation, which must be `asked`.
    fn start(&mut self, asked: Asked) -> Checked<GroupId> {
        let (given, id) = self.hand()?.ok_or("nothing to submit")?;
        assert_eq!(given, asked);
        assert_eq!(
            self.state(asked.0),
            Some(BackState::Running { digits: asked.2 })
        );
        Ok(id)
    }

    /// Cancels in the job layer what the Scratchpad says, and gives it.
    fn cancels(&mut self) -> Vec<GroupId> {
        let ids = self.pad.take_cancels();
        for id in &ids {
            self.jobs.layer.cancel(id.first());
        }
        assert!(self.pad.take_cancels().is_empty(), "each is given once");
        ids
    }

    /// Lets the first job of `id` end, delivers it and shows its entry.
    fn end(&mut self, id: GroupId) -> Checked {
        self.finish(id)?;
        self.deliver(id)
    }

    /// The same, for what the delivery says.
    fn ended(&mut self, id: GroupId) -> Checked<Delivery> {
        self.finish(id)?;
        self.delivered(id)
    }

    /// Lets the first job of `id` end in the job layer.
    fn finish(&mut self, id: GroupId) -> Checked {
        let order = usize::try_from(id.first().get() - 1)?;
        let backend = self.jobs.layer.controllable();
        backend.release(order, Gate::Started);
        backend.release(order, Gate::Finished);
        self.jobs.layer.poll();
        Ok(())
    }

    /// Delivers the terminal state of the first job of `id` and shows its
    /// entry in the slot.
    fn deliver(&mut self, id: GroupId) -> Checked {
        let _delivery = self.delivered(id)?;
        Ok(())
    }

    /// The same, for what the delivery says.
    fn delivered(&mut self, id: GroupId) -> Checked<Delivery> {
        let terminal = self.jobs.layer.take(id.first()).ok_or("not terminal")?;
        let delivery = self.pad.deliver(&terminal);
        if let Some(entry) = delivery.entry.and_then(|id| self.pad.kept_entry(id)) {
            let columns = (entry.exact().clone(), entry.approximate().clone());
            if delivery.judgement == Judgement::Current {
                let result = Tagged {
                    value: columns,
                    versions: entry.versions(),
                    submission: entry.id(),
                };
                let latest = self.pad.latest();
                let _ = self
                    .slot
                    .deliver(result, self.pad.versions(), latest.as_ref());
            } else {
                self.slot.replace(&entry.id(), columns);
            }
        }
        Ok(delivery)
    }

    /// How the latest approximation of the entry `id` stands.
    fn state(&self, id: GroupId) -> Option<BackState> {
        self.pad.back_state(id, Approximate)
    }

    /// The value of a column of the entry `id`, which may be deleted.
    fn value(&self, id: GroupId, column: BackColumn) -> Option<String> {
        let entry = self.pad.kept_entry(id)?;
        match &entry.column(column).outcome()?.item()?.content {
            Content::Value(text) => Some(text.clone()),
            _ => None,
        }
    }

    fn approximation(&self, id: GroupId) -> Option<String> {
        self.value(id, Approximate)
    }

    /// Whether the slot shows the columns of the entry `id` as they are now,
    /// and whether as stale.
    fn shown(&self, id: GroupId) -> Option<bool> {
        let entry = self.pad.kept_entry(id)?;
        let latest = self.pad.latest();
        let (held, stale) = match self.slot.shown(self.pad.versions(), latest.as_ref()) {
            Shown::Empty => return None,
            Shown::Current(held) => (held, false),
            Shown::Stale(held) => (held, true),
        };
        let same = (&held.0, &held.1) == (entry.exact(), entry.approximate());
        same.then_some(stale)
    }
}

/// Why the entry `id` has no value from its latest approximation.
fn reason(bench: &Bench, id: GroupId) -> Checked<NoValue> {
    match bench.state(id) {
        Some(BackState::NoValue(reason)) => Ok(reason),
        other => Err(format!("no reason: {other:?}").into()),
    }
}

// What a back-computation leaves in its entry.

#[test]
fn a_value_takes_the_place_of_the_whole_column() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    let before = bench.pad.entry(id).cloned().ok_or("no entry")?;
    bench.pad.ask(id, Approximate, 12)?;
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 12 }));
    let back = bench.start((id, Approximate, 12))?;
    assert_eq!(bench.approximation(id), Some(digits_of(6)));

    let delivery = bench.ended(back)?;
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!(delivery.entry, Some(id));
    assert_ne!(delivery.judgement, Judgement::Current);
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.state(id), None);
    let after = bench.pad.entry(id).ok_or("no entry")?;
    assert_eq!((after.id(), after.versions()), (id, before.versions()));
    assert_eq!(after.exact(), before.exact());
    assert_eq!(after.input(), before.input());
    // The latest submission is still shown as current, with the new value.
    assert_eq!(bench.shown(id), Some(false));
    assert_eq!(bench.pad.latest(), Some(id));
    Ok(())
}

#[test]
fn a_value_with_a_condition_is_a_value_too() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.ask(id, Approximate, 6)?;
    let conditional = |versions, _| answer(versions, "function-value\t0.5\tx != 0\t-");
    let (_, back) = bench.hand_with(conditional)?.ok_or("nothing to submit")?;
    bench.end(back)?;
    assert_eq!(bench.state(id), None);
    let entry = bench.pad.entry(id).ok_or("no entry")?;
    assert!(entry.approximate().has_value());
    assert!(!bench.pad.want(id, Approximate, 6));
    Ok(())
}

#[test]
fn a_back_computation_without_a_value_keeps_the_column_and_says_why() -> Checked {
    // The place of the error lies in the text of the back-computation, which
    // is longer than the input of the entry.
    let limit = "ResourceLimit\t0..19\tField(max_work)\t-\t10000000\tRequired(10000001)\tm";
    assert_eq!(BACK_TEXT.len(), 19);
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    let mut kept = |plan: &dyn Fn(Versions) -> Plan| -> Checked<NoValue> {
        bench.pad.ask(id, Approximate, 12)?;
        let (_, back) = bench
            .hand_with(|versions, _| plan(versions))?
            .ok_or("nothing to submit")?;
        bench.end(back)?;
        assert_eq!(bench.approximation(id), Some(digits_of(6)));
        assert_eq!(bench.shown(id), Some(false));
        reason(&bench, id)
    };
    let reached =
        kept(&|versions| Plan::new().request(report(OutcomeKind::Fault, versions, limit)))?;
    let NoValue::Error(ErrorKind::ResourceLimit(reached)) = reached else {
        return Err(format!("not a limit: {reached:?}").into());
    };
    assert_eq!(reached.limit, LimitId::Field("max_work".into()));
    let state = kept(&|versions| {
        Plan::new().request(report(OutcomeKind::State, versions, "IterationLimit"))
    })?;
    assert_eq!(state, NoValue::State("IterationLimit".into()));
    // A report whose echo differs from the versions fails the job.
    let failed = kept(&|mut versions| {
        versions.settings = SettingsVersion::new(9);
        Plan::new().request(report(OutcomeKind::Value, versions, "1"))
    })?;
    assert_eq!(failed, NoValue::Failed);
    Ok(())
}

#[test]
fn a_cancelled_back_computation_keeps_the_column() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::BackComputations));
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(6)));
    assert_eq!(reason(&bench, id)?, NoValue::Cancelled);
    Ok(())
}

#[test]
fn a_value_that_came_before_its_cancellation_is_kept() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    // The job has ended in the job layer when the user cancels it.
    bench.finish(back)?;
    bench.pad.cancel();
    assert_eq!(bench.cancels(), [back]);
    bench.deliver(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_value_that_came_before_its_entry_was_deleted_is_kept() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    // The job has ended in the job layer when the user deletes the entry.
    bench.finish(back)?;
    assert!(bench.pad.delete_entry(id));
    assert_eq!(bench.cancels(), [back]);
    bench.deliver(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.shown(id), Some(false));
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_late_value_with_more_digits_takes_out_what_asks_for_fewer() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    // Fewer digits than the value has, or as many.
    for digits in [12, 30] {
        bench.pad.ask(id, Approximate, 30)?;
        let back = bench.start((id, Approximate, 30))?;
        bench.finish(back)?;
        bench.pad.ask(id, Approximate, digits)?;
        assert_eq!(bench.cancels(), [back]);
        bench.deliver(back)?;
        assert_eq!(bench.approximation(id), Some(digits_of(30)));
        assert_eq!(bench.state(id), None);
        assert_eq!(bench.hand()?, None);
    }
    Ok(())
}

#[test]
fn a_late_value_with_fewer_digits_leaves_what_asks_for_more() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.finish(back)?;
    bench.pad.ask(id, Approximate, 30)?;
    assert_eq!(bench.cancels(), [back]);
    bench.deliver(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    let back = bench.start((id, Approximate, 30))?;
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(30)));
    Ok(())
}

// What cancels one.

/// A bench with two entries, of which the older one is being approximated
/// and the newer one waits for its turn.
fn one_runs_and_one_waits() -> Checked<(Bench, [GroupId; 2], GroupId)> {
    let mut bench = Bench::new()?;
    let ids = bench.entries::<2>()?;
    bench.pad.ask(ids[0], Approximate, 12)?;
    let back = bench.start((ids[0], Approximate, 12))?;
    bench.pad.ask(ids[1], Approximate, 12)?;
    Ok((bench, ids, back))
}

/// The one that ran was cancelled and says so, and the other left the queue
/// without a trace.
fn both_dropped(bench: &mut Bench, ids: [GroupId; 2], back: GroupId) -> Checked {
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(reason(bench, ids[0])?, NoValue::Cancelled);
    assert_eq!(bench.state(ids[1]), None);
    assert_eq!(bench.hand()?, None);
    Ok(())
}

#[test]
fn an_accepted_submission_drops_the_back_computations() -> Checked {
    let (mut bench, ids, back) = one_runs_and_one_waits()?;
    bench.running()?;
    both_dropped(&mut bench, ids, back)?;
    assert!(ids.iter().all(|id| bench.pad.want(*id, Approximate, 6)));
    Ok(())
}

#[test]
fn leaving_a_display_mode_drops_the_back_computations() -> Checked {
    let (mut bench, ids, back) = one_runs_and_one_waits()?;
    bench.pad.drop_back_computations();
    both_dropped(&mut bench, ids, back)?;
    // Neither was tried in vain.
    assert!(ids.iter().all(|id| bench.pad.want(*id, Approximate, 6)));
    Ok(())
}

#[test]
fn the_user_cancels_the_one_that_runs_with_the_whole_queue() -> Checked {
    let (mut bench, ids, back) = one_runs_and_one_waits()?;
    assert_eq!(
        bench.pad.cancel_target(),
        Some(CancelTarget::BackComputations)
    );
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::BackComputations));
    assert!(bench.pad.is_cancelling());
    both_dropped(&mut bench, ids, back)?;
    assert_eq!(bench.pad.cancel_target(), None);
    assert!(!bench.pad.is_cancelling());
    // Only the one that ran was tried in vain.
    assert!(!bench.pad.want(ids[0], Approximate, 6));
    assert!(bench.pad.want(ids[1], Approximate, 6));
    Ok(())
}

#[test]
fn a_session_that_is_cancelled_from_outside_empties_the_queue() -> Checked {
    let (mut bench, ids, back) = one_runs_and_one_waits()?;
    bench.jobs.layer.cancel_session(bench.jobs.session);
    bench.end(back)?;
    assert_eq!(reason(&bench, ids[0])?, NoValue::Cancelled);
    assert_eq!(bench.state(ids[1]), None);
    assert!(!bench.pad.want(ids[0], Approximate, 12));
    Ok(())
}

#[test]
fn more_digits_for_the_same_column_replace_the_one_that_runs() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.pad.ask(id, Approximate, 30)?;
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    assert_eq!(bench.cancels(), [back]);
    // One at a time: the new one waits until the old one has ended.
    assert_eq!(bench.hand()?, None);
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(6)));
    let back = bench.start((id, Approximate, 30))?;
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(30)));
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn the_other_column_waits_for_the_one_that_runs() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.pad.ask(id, Polar, 8)?;
    assert!(bench.cancels().is_empty());
    assert_eq!(bench.hand()?, None);
    bench.end(back)?;
    let (asked, back) = bench.hand()?.ok_or("nothing to submit")?;
    assert_eq!(asked, (id, Polar, 8));
    let running = BackState::Running { digits: 8 };
    assert_eq!(bench.pad.back_state(id, Polar), Some(running));
    assert_eq!(bench.state(id), None);
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.value(id, Polar), Some(digits_of(8)));
    Ok(())
}

#[test]
fn an_entry_that_leaves_the_history_takes_only_its_own_back_computation_along() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    let whole = bench.pad.entry(newer).cloned();
    bench.pad.ask(older, Approximate, 12)?;
    bench.pad.ask(newer, Approximate, 12)?;
    let back = bench.start((newer, Approximate, 12))?;
    assert!(bench.pad.delete_entry(newer));
    assert_eq!(bench.cancels(), [back]);
    let delivery = bench.ended(back)?;
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!(delivery.entry, Some(newer));
    // It says nothing about the approximation, and counts as no attempt.
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(bench.pad.entry(newer), whole.as_ref());
    assert_eq!(bench.state(newer), None);
    assert!(bench.pad.want(newer, Approximate, 6));
    bench.start((older, Approximate, 12))?;

    // One that waits leaves the queue, and the one that runs goes on.
    assert!(bench.pad.delete_entry(newer));
    assert!(bench.cancels().is_empty());
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(bench.state(newer), None);
    Ok(())
}

#[test]
fn clearing_the_history_withdraws_every_back_computation() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    bench.pad.ask(older, Approximate, 12)?;
    bench.pad.ask(newer, Approximate, 12)?;
    let back = bench.start((newer, Approximate, 12))?;
    assert_eq!(bench.pad.clear_history(), 2);
    assert_eq!(bench.cancels(), [back]);
    assert_eq!(bench.pad.cancel_target(), None);
    // None is queued for an entry that is deleted.
    let gone = Err(NotAsked::NotInHistory(older));
    assert_eq!(bench.pad.ask(older, Approximate, 12), gone);
    assert!(!bench.pad.want(older, Approximate, 6));
    assert_eq!(bench.pad.cancel_target(), None);
    // Its end reaches the deleted entry and leaves nothing there.
    let delivery = bench.ended(back)?;
    assert_eq!(delivery.entry, Some(newer));
    assert!(bench.hand()?.is_none());
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    for id in [older, newer] {
        assert_eq!(bench.state(id), None);
        assert_eq!(bench.approximation(id), None);
    }
    Ok(())
}

#[test]
fn the_first_reason_for_a_cancellation_stays() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.pad.cancel();
    assert!(bench.pad.delete_entry(id));
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(reason(&bench, id)?, NoValue::Cancelled);
    Ok(())
}

#[test]
fn an_evicted_entry_loses_its_back_computation() -> Checked {
    let mut bench = Bench::new()?;
    let pad = Scratchpad::new().with_history_capacity(2);
    bench.pad = pad.ok_or("no capacity")?;
    let [oldest, _] = bench.entries()?;
    bench.pad.ask(oldest, Approximate, 12)?;
    let back = bench.start((oldest, Approximate, 12))?;
    bench.running()?;
    assert_eq!(bench.pad.entry(oldest), None);
    assert_eq!(bench.cancels(), [back]);
    let delivery = bench.ended(back)?;
    assert_eq!(delivery.destination, Destination::Discarded);
    assert_eq!(delivery.entry, None);
    assert_eq!(bench.pad.discarded(), 1);
    Ok(())
}

#[test]
fn an_entry_counts_its_lines_its_results_and_its_reasons() -> Checked {
    let mut bench = Bench::new()?;
    bench.pad.insert_char('x')?;
    let operands = vec![(OperandRole::Binding, line("x=2")?)];
    let limits = Limits::new();
    let session = bench.jobs.session;
    let (pad, subs) = (&bench.pad, Operation::Subs);
    let Prepared { group, pending } = pad
        .prepare_with_operands(session, subs, "abc", operands, limits, None)?
        .with_approximate(Request::new(subs, "abc", "an approximation"));
    let versions = group.versions();
    let backend = bench.jobs.layer.controllable();
    backend.plan(0, held(value(versions, "2.0")));
    backend.plan(1, held(value(versions, "2")));
    let submitted = group.submit(&mut bench.jobs.layer)?;
    let id = bench.pad.accept(pending, Ok(submitted.group))?;
    let counted = |bench: &Bench| bench.pad.entry(id).map(Entry::bytes);

    // Two lines of 1 and of 3 items, and the variable.
    let mut bytes = 64 + 16 + 64 + 3 * 16 + 3;
    assert_eq!(counted(&bench), Some(bytes));
    // Each result adds its output line with the line feed.
    let output = |text: &str| "value\t1\t0\t0\t\n".len() + text.len();
    bench.end(GroupId::new(submitted.jobs[1]))?;
    bytes += output("2");
    assert_eq!(counted(&bench), Some(bytes));
    bench.end(id)?;
    bytes += output("2.0");
    assert_eq!(counted(&bench), Some(bytes));
    bench.pad.ask(id, Polar, 8)?;
    let (_, back) = bench.hand()?.ok_or("nothing to submit")?;
    bench.end(back)?;
    bytes += output(&digits_of(8));
    assert_eq!(counted(&bench), Some(bytes));

    // And each column the words of the reason why it has no newer value.
    bench.pad.ask(id, Approximate, 12)?;
    let state =
        |versions, _| Plan::new().request(report(OutcomeKind::State, versions, "IterationLimit"));
    let (_, back) = bench.hand_with(state)?.ok_or("nothing to submit")?;
    bench.end(back)?;
    bytes += "IterationLimit".len();
    assert_eq!(counted(&bench), Some(bytes));
    bench.pad.ask(id, Polar, 12)?;
    let handed = bench.hand_with(|versions, _| limited(versions))?;
    let (_, back) = handed.ok_or("nothing to submit")?;
    bench.end(back)?;
    bytes += "ResourceLimit".len();
    assert_eq!(counted(&bench), Some(bytes));
    Ok(())
}

#[test]
fn an_entry_that_makes_room_for_a_result_loses_only_its_own_back_computation() -> Checked {
    let mut bench = Bench::new()?;
    let [oldest, newer] = bench.entries()?;
    let newest = bench.running()?;
    bench.pad.ask(newer, Approximate, 12)?;
    bench.pad.ask(oldest, Approximate, 12)?;
    let back = bench.start((oldest, Approximate, 12))?;
    // The entries are at the bound, and the result of the newest one takes
    // them beyond it.
    let bytes = bench.pad.history().iter().map(Entry::bytes).sum();
    bench.pad = bench.pad.with_history_byte_limit(bytes);
    bench.end(newest)?;
    assert_eq!(bench.pad.entry(oldest), None);
    assert_eq!(bench.pad.history().len(), 2);
    assert_eq!(bench.cancels(), [back]);
    assert_eq!(bench.ended(back)?.destination, Destination::Discarded);
    // The one that waited goes next.
    bench.start((newer, Approximate, 12))?;
    Ok(())
}

#[test]
fn a_back_computation_leaves_what_can_be_redone() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    assert!(bench.pad.delete_entry(newer));
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    let redo = Some(Change::Deletion(newer));
    bench.pad.ask(older, Approximate, 12)?;
    assert_eq!(bench.pad.next_redo(), redo);
    let back = bench.start((older, Approximate, 12))?;
    assert_eq!(bench.pad.next_redo(), redo);
    bench.end(back)?;
    assert_eq!(bench.approximation(older), Some(digits_of(12)));
    assert_eq!(bench.pad.next_redo(), redo);
    Ok(())
}

#[test]
fn an_undone_deletion_that_is_made_again_cancels_the_back_computation() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    assert!(bench.pad.delete_entry(newer));
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    bench.pad.ask(older, Approximate, 12)?;
    bench.pad.ask(newer, Approximate, 12)?;
    let back = bench.start((newer, Approximate, 12))?;
    assert_eq!(bench.pad.redo()?, UndoOutcome::Applied);
    assert_eq!(bench.pad.entry(newer), None);
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    bench.start((older, Approximate, 12))?;
    Ok(())
}

#[test]
fn an_edit_cancels_nothing() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.pad.insert_char('0')?;
    assert!(bench.cancels().is_empty());
    assert_eq!(bench.shown(id), Some(true));
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    // The slot follows its entry and still marks the result as stale.
    assert_eq!(bench.shown(id), Some(true));
    Ok(())
}

#[test]
fn a_result_of_another_entry_stays_in_the_slot() -> Checked {
    let mut bench = Bench::new()?;
    let older = bench.six_digits()?;
    let newer = bench.six_digits()?;
    let held = bench.slot.clone();
    bench.pad.ask(older, Approximate, 12)?;
    let back = bench.start((older, Approximate, 12))?;
    bench.end(back)?;
    assert_eq!(bench.approximation(older), Some(digits_of(12)));
    assert_eq!(bench.slot, held);
    assert_eq!(bench.shown(newer), Some(false));
    Ok(())
}

// The queue.

/// Runs every back-computation to its end and gives them in their order.
fn run_all(bench: &mut Bench) -> Checked<Vec<Asked>> {
    let mut all = Vec::new();
    while let Some((asked, back)) = bench.hand()? {
        assert_eq!(bench.hand()?, None, "one at a time");
        bench.end(back)?;
        all.push(asked);
    }
    Ok(all)
}

#[test]
fn what_the_user_asks_for_goes_first_and_then_the_newest_entry() -> Checked {
    let mut bench = Bench::new()?;
    let [a, b, c, d] = bench.entries()?;
    for (digits, id) in (1..).zip([a, b, c, d]) {
        assert!(bench.pad.want(id, Approximate, digits));
        // It is queued already, so it is not queued again.
        assert!(!bench.pad.want(id, Approximate, 9));
    }
    // The second request for the same column replaces the first.
    bench.pad.ask(a, Approximate, 30)?;
    bench.pad.ask(a, Approximate, 10)?;
    bench.pad.ask(b, Approximate, 20)?;
    let order = [(b, 20), (a, 10), (d, 4), (c, 3)];
    let order = order.map(|(id, digits)| (id, Approximate, digits));
    assert_eq!(run_all(&mut bench)?, order);
    Ok(())
}

#[test]
fn the_queue_holds_each_column_of_each_entry_once() -> Checked {
    let mut bench = Bench::new()?;
    let ids: [GroupId; MAX_HISTORY_ENTRIES] = bench.entries()?;
    for id in ids {
        for column in [Approximate, Polar] {
            bench.pad.ask(id, column, 12)?;
        }
    }
    // With fewer digits, whose value would not satisfy the first request if it
    // were still in the queue.
    bench.pad.ask(ids[5], Polar, 8)?;
    let ran = run_all(&mut bench)?;
    assert_eq!(ran.len(), 2 * MAX_HISTORY_ENTRIES);
    assert_eq!(ran[0], (ids[5], Polar, 8));
    // Nothing is left of any job.
    assert_eq!(bench.jobs.layer.live_jobs(), 0);
    Ok(())
}

#[test]
fn a_scratchpad_that_is_dropped_leaves_no_job_behind() -> Checked {
    let mut bench = Bench::new()?;
    let [deleted, kept] = bench.entries()?;
    bench.pad.ask(kept, Polar, 12)?;
    bench.pad.ask(kept, Approximate, 12)?;
    let back = bench.start((kept, Approximate, 12))?;
    assert!(bench.pad.delete_entry(deleted));
    bench.pad = Scratchpad::new();
    bench.finish(back)?;
    assert_eq!(
        bench.jobs.layer.live_jobs(),
        1,
        "its terminal state is left"
    );
    assert!(bench.jobs.layer.take(back.first()).is_some());
    assert_eq!(bench.jobs.layer.live_jobs(), 0);
    Ok(())
}

#[test]
fn one_that_is_queued_later_goes_by_its_entry_too() -> Checked {
    let mut bench = Bench::new()?;
    let [a, b, c] = bench.entries()?;
    for id in [c, a, b] {
        assert!(bench.pad.want(id, Approximate, 6));
    }
    let order = [c, b, a].map(|id| (id, Approximate, 6));
    assert_eq!(run_all(&mut bench)?, order);
    // Each has its value now.
    assert!(!bench.pad.want(b, Approximate, 6));
    Ok(())
}

#[test]
fn one_without_a_value_lets_the_next_one_go() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    bench.pad.ask(older, Approximate, 12)?;
    bench.pad.ask(newer, Approximate, 12)?;
    let handed = bench.hand_with(|versions, _| limited(versions))?;
    let (asked, back) = handed.ok_or("nothing to submit")?;
    assert_eq!(asked, (newer, Approximate, 12));
    bench.end(back)?;
    bench.start((older, Approximate, 12))?;
    Ok(())
}

#[test]
fn a_refused_submission_leaves_the_back_computations_alone() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    for _ in 0..6 {
        bench.running()?;
    }
    bench.pad.ask(older, Approximate, 12)?;
    let back = bench.start((older, Approximate, 12))?;
    bench.pad.ask(newer, Approximate, 12)?;
    assert!(bench.pad.has_room(1, 0) && !bench.pad.has_room(2, 0));
    let limits = Limits::new();
    let session = bench.jobs.session;
    let pair = bench
        .pad
        .prepare(session, Operation::Eval, "", limits, None)?
        .with_approximate(Request::new(Operation::Eval, "", "1"));
    let before = bench.pad.clone();
    let answer = bench.jobs.hand(pair.group);
    assert_eq!(bench.pad.accept(pair.pending, answer), Err(full(7)));
    assert_eq!(bench.pad, before);
    assert!(bench.cancels().is_empty());
    bench.end(back)?;
    bench.start((newer, Approximate, 12))?;
    Ok(())
}

#[test]
fn nothing_is_asked_for_before_the_first_result_has_ended() -> Checked {
    let mut bench = Bench::new()?;
    let pair = bench.pair(|versions| value(versions, &digits_of(6)))?;
    let refused = |bench: &mut Bench, id, why| {
        let before = bench.pad.clone();
        assert_eq!(bench.pad.ask(id, Approximate, 30), Err(why));
        assert_eq!(bench.pad, before);
    };
    refused(&mut bench, pair, NotAsked::FirstNotEnded);
    assert!(!bench.pad.want(pair, Approximate, 30));
    assert!(!bench.pad.want(pair, Polar, 30));
    // Also while its cancellation is on the way.
    bench.pad.cancel();
    refused(&mut bench, pair, NotAsked::FirstNotEnded);
    assert_eq!(bench.cancels(), [pair]);
    bench.end(pair)?;
    bench.pad.ask(pair, Approximate, 30)?;

    // A group without an approximate job waits for its exact result.
    let exact = bench.running()?;
    refused(&mut bench, exact, NotAsked::FirstNotEnded);
    assert!(!bench.pad.want(exact, Approximate, 30));
    assert!(!bench.pad.want(exact, Polar, 30));
    bench.end(exact)?;
    bench.pad.ask(exact, Approximate, 30)?;

    // Nothing is queued automatically while the exact job of a pair runs.
    let [pair, exact] = bench.both(|versions| value(versions, &digits_of(6)))?;
    bench.end(pair)?;
    assert!(!bench.pad.want(pair, Polar, 30));
    bench.end(exact)?;
    assert!(bench.pad.want(pair, Polar, 30));
    let never = GroupId::new(bench.running()?.first());
    let mut other = Bench::new()?;
    refused(&mut other, never, NotAsked::NotInHistory(never));
    Ok(())
}

// What was tried in vain.

#[test]
fn leaving_a_display_mode_is_no_attempt() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    assert!(bench.pad.want(id, Approximate, 6));
    let back = bench.start((id, Approximate, 6))?;
    assert!(!bench.pad.want(id, Approximate, 6), "it runs already");
    bench.pad.drop_back_computations();
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(reason(&bench, id)?, NoValue::Cancelled);
    // Coming back queues it again.
    assert!(bench.pad.want(id, Approximate, 6));
    let back = bench.start((id, Approximate, 6))?;

    // So it does before the job has ended.
    bench.pad.drop_back_computations();
    assert_eq!(bench.cancels(), [back]);
    assert!(bench.pad.want(id, Approximate, 6));
    bench.end(back)?;
    let back = bench.start((id, Approximate, 6))?;

    // A new submission is no attempt either.
    let latest = bench.running()?;
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    bench.end(latest)?;
    assert!(bench.pad.want(id, Approximate, 6));
    bench.start((id, Approximate, 6))?;
    Ok(())
}

#[test]
fn one_that_ended_before_its_cancellation_was_tried() -> Checked {
    let mut bench = Bench::new()?;
    let mut tried = |cancel: fn(&mut Scratchpad, GroupId)| -> Checked {
        let [id] = bench.entries()?;
        assert!(bench.pad.want(id, Approximate, 6));
        let handed = bench.hand_with(|versions, _| limited(versions))?;
        let (_, back) = handed.ok_or("nothing to submit")?;
        // It has reached its limit in the job layer already.
        bench.finish(back)?;
        cancel(&mut bench.pad, id);
        assert_eq!(bench.cancels(), [back]);
        bench.deliver(back)?;
        bench.pad.undo()?;
        assert!(matches!(reason(&bench, id)?, NoValue::Error(_)));
        assert!(!bench.pad.want(id, Approximate, 6));
        assert!(matches!(reason(&bench, id)?, NoValue::Error(_)), "it stays");
        assert_eq!(bench.hand()?, None);
        Ok(())
    };
    tried(|pad, _| pad.drop_back_computations())?;
    // Also when its entry was deleted and came back.
    tried(|pad, id| assert!(pad.delete_entry(id)))?;
    Ok(())
}

#[test]
fn the_end_of_a_back_computation_is_told_from_that_of_a_submission() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.running()?;
    // What a display mode does when something has ended.
    let judge = |bench: &mut Bench, delivery: Delivery| {
        let own = delivery.entry.filter(|_| delivery.back.is_none());
        own.is_some_and(|id| bench.pad.want(id, Approximate, 6))
    };
    let delivery = bench.ended(id)?;
    assert_eq!(delivery.back, None);
    assert!(judge(&mut bench, delivery));
    let back = bench.start((id, Approximate, 6))?;

    // An accepted submission cancels it, and its end does not bring it back.
    let latest = bench.running()?;
    assert_eq!(bench.cancels(), [back]);
    let delivery = bench.ended(back)?;
    assert_eq!(
        (delivery.entry, delivery.back),
        (Some(id), Some(Approximate))
    );
    assert!(!judge(&mut bench, delivery));
    assert_eq!(bench.hand()?, None);

    // The new entry is judged when its own job ends.
    let delivery = bench.ended(latest)?;
    assert!(judge(&mut bench, delivery));
    let back = bench.start((latest, Approximate, 6))?;
    bench.end(back)?;

    // The delivery names the column.
    bench.pad.ask(id, Polar, 6)?;
    let (_, back) = bench.hand()?.ok_or("nothing to submit")?;
    let delivery = bench.ended(back)?;
    assert_eq!((delivery.entry, delivery.back), (Some(id), Some(Polar)));
    Ok(())
}

#[test]
fn what_leaves_the_queue_takes_an_earlier_reason_along() -> Checked {
    let mut bench = Bench::new()?;
    let [id, other] = bench.entries()?;
    bench.pad.ask(id, Approximate, 12)?;
    let handed = bench.hand_with(|versions, _| limited(versions))?;
    let (_, back) = handed.ok_or("nothing to submit")?;
    bench.end(back)?;
    assert!(matches!(reason(&bench, id)?, NoValue::Error(_)));

    bench.pad.ask(other, Approximate, 12)?;
    let back = bench.start((other, Approximate, 12))?;
    bench.pad.ask(id, Approximate, 30)?;
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    assert!(!bench.pad.want(id, Approximate, 6), "it was tried in vain");
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;

    // The same for one that is queued automatically.
    assert_eq!(reason(&bench, other)?, NoValue::Cancelled);
    assert!(bench.pad.want(other, Approximate, 6));
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(other), None);
    Ok(())
}

#[test]
fn one_that_the_user_cancelled_is_not_queued_automatically_again() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    assert!(bench.pad.want(id, Approximate, 6));
    let back = bench.start((id, Approximate, 6))?;
    bench.pad.cancel();
    assert!(!bench.pad.want(id, Approximate, 6), "from the request on");
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    bench.pad.drop_back_computations();
    assert!(!bench.pad.want(id, Approximate, 6));
    assert_eq!(bench.hand()?, None);
    // The user can still ask for it, and then it has its value.
    bench.pad.ask(id, Approximate, 6)?;
    let back = bench.start((id, Approximate, 6))?;
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(6)));
    assert_eq!(bench.state(id), None, "the cancellation is forgotten");
    Ok(())
}

#[test]
fn a_first_approximation_without_a_value_is_not_repeated_automatically() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.pair(limited)?;
    bench.end(id)?;
    assert!(!bench.pad.want(id, Approximate, 6));

    // One that the user cancels counts from the request on.
    let id = bench.pair(|versions| value(versions, &digits_of(6)))?;
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::Group(id)));
    assert_eq!(bench.cancels(), [id]);
    bench.end(id)?;
    assert!(!bench.pad.want(id, Approximate, 6));
    Ok(())
}

#[test]
fn each_column_has_its_own_reason_and_its_own_attempts() -> Checked {
    let mut bench = Bench::new()?;
    // The first approximation was in vain, the polar form was not tried.
    let pair = bench.pair(limited)?;
    bench.end(pair)?;
    assert!(!bench.pad.want(pair, Approximate, 6));
    assert!(bench.pad.want(pair, Polar, 6));

    // A polar form that reached its limit.
    let [limit, cancelled] = bench.entries()?;
    assert!(bench.pad.want(limit, Polar, 6));
    let handed = bench.hand_with(|versions, _| limited(versions))?;
    let (_, back) = handed.ok_or("nothing to submit")?;
    bench.end(back)?;
    let polar = bench.pad.back_state(limit, Polar);
    assert!(matches!(polar, Some(BackState::NoValue(NoValue::Error(_)))));
    assert_eq!(bench.state(limit), None);
    assert!(!bench.pad.want(limit, Polar, 6));
    assert!(bench.pad.want(limit, Approximate, 6));

    // One that the user cancelled.
    assert!(bench.pad.want(cancelled, Polar, 6));
    let (asked, _) = bench.hand()?.ok_or("nothing to submit")?;
    assert_eq!(asked, (cancelled, Polar, 6));
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::BackComputations));
    assert!(!bench.pad.want(cancelled, Polar, 6));
    assert!(bench.pad.want(cancelled, Approximate, 6));
    Ok(())
}

#[test]
fn an_exact_job_without_a_value_is_no_attempt() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.submit(|versions| held(limited(versions)))?;
    bench.end(id)?;
    assert!(bench.pad.want(id, Approximate, 6));
    bench.start((id, Approximate, 6))?;
    Ok(())
}

#[test]
fn every_approximation_has_the_same_limits() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    for _ in 0..2 {
        bench.pad.ask(id, Approximate, 12)?;
        let handed = bench.hand_with(|versions, _| limited(versions))?;
        let (_, back) = handed.ok_or("nothing to submit")?;
        bench.end(back)?;
    }
    // The first approximation, and both later ones after it and its exact job.
    for order in [0, 2, 3] {
        let request = bench.jobs.layer.backend().request(order);
        let limits = request.ok_or("no request")?.limits();
        assert_eq!(limits, Limits::APPROXIMATE);
        assert_eq!(limits.max_work, 10_000_000);
    }
    Ok(())
}

// What an earlier one leaves once another was queued for its column: nothing,
// whenever and however it ends.

/// A bench with an entry for which 12 digits are being computed, and 30 were
/// asked for since.
fn replaced() -> Checked<(Bench, GroupId, GroupId)> {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.pad.ask(id, Approximate, 30)?;
    assert_eq!(bench.cancels(), [back]);
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    Ok((bench, id, back))
}

#[test]
fn a_replaced_one_that_ends_before_the_new_one_leaves_the_queue_says_nothing() -> Checked {
    let (mut bench, id, back) = replaced()?;
    bench.end(back)?;
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    assert!(bench.pad.want(id, Approximate, 6), "it was not tried");
    Ok(())
}

#[test]
fn a_replaced_one_that_ends_after_the_new_one_left_the_queue_says_nothing() -> Checked {
    let (mut bench, id, back) = replaced()?;
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    bench.end(back)?;
    assert_eq!(bench.state(id), None);
    assert!(bench.pad.want(id, Approximate, 6), "it was not tried");
    Ok(())
}

#[test]
fn one_that_is_wanted_again_before_it_ends_says_nothing() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    assert!(bench.pad.want(id, Approximate, 6));
    let back = bench.start((id, Approximate, 6))?;
    bench.pad.drop_back_computations();
    assert_eq!(bench.cancels(), [back]);
    assert!(bench.pad.want(id, Approximate, 6));
    assert!(bench.cancels().is_empty(), "it is cancelled already");
    bench.end(back)?;
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_replaced_one_says_nothing_when_the_new_one_has_nothing_to_compute() -> Checked {
    let (mut bench, id, back) = replaced()?;
    bench.end(back)?;
    let session = bench.jobs.session;
    let group = bench
        .pad
        .next_back_computation(session, 0, |_, _, _| BackInput::Leave(None));
    assert_eq!(group, None);
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_replaced_one_says_nothing_when_the_entry_leaves_the_new_one() -> Checked {
    let (mut bench, id, back) = replaced()?;
    bench.end(back)?;
    let back = bench.start((id, Approximate, 30))?;
    assert!(bench.pad.delete_entry(id));
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_replaced_one_that_ends_after_its_entry_left_says_nothing() -> Checked {
    let (mut bench, id, back) = replaced()?;
    assert!(bench.pad.delete_entry(id));
    bench.end(back)?;
    assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_replaced_one_that_reached_its_limit_says_nothing_but_was_tried() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.ask(id, Approximate, 12)?;
    let handed = bench.hand_with(|versions, _| limited(versions))?;
    let (_, back) = handed.ok_or("nothing to submit")?;
    bench.finish(back)?;
    bench.pad.ask(id, Approximate, 30)?;
    assert_eq!(bench.cancels(), [back]);
    bench.deliver(back)?;
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    assert!(!bench.pad.want(id, Approximate, 6));
    Ok(())
}

#[test]
fn a_replaced_one_that_the_job_layer_refuses_says_nothing() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.running()?;
    bench.pad.ask(id, Approximate, 12)?;
    bench.next(|versions, _| value(versions, "0"))?;
    bench.pad.ask(id, Approximate, 30)?;
    let refused = Err(Rejected::Full { live: 8 });
    assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 30 }));
    bench.pad.drop_back_computations();
    assert_eq!(bench.state(id), None);
    Ok(())
}

#[test]
fn a_replaced_one_that_the_job_layer_refuses_is_not_queued_again() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    let submission = bench.running()?;
    bench.pad.ask(id, Approximate, 30)?;
    bench.next(|versions, _| value(versions, "0"))?;
    bench.pad.ask(id, Approximate, 12)?;
    let refused = Err(Rejected::Full { live: 8 });
    assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
    bench.end(submission)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(12)));
    assert_eq!(bench.hand()?, None);
    Ok(())
}

// What the caller answers when it is asked for the text.

#[test]
fn one_without_an_expression_says_why_and_the_next_one_goes() -> Checked {
    let mut bench = Bench::new()?;
    let [a, b, c] = bench.entries()?;
    for id in [a, b, c] {
        assert!(bench.pad.want(id, Approximate, 6));
    }
    let request = Request::new(Operation::Eval, "", BACK_TEXT);
    let lines = RequestLines::new(line(BACK_TEXT)?);
    let submit = BackInput::Submit { request, lines };
    let mut answers = vec![
        submit.clone(),
        BackInput::Leave(None),
        BackInput::Leave(Some(NoExpression::NameChanged)),
    ];
    let mut asked = Vec::new();
    let session = bench.jobs.session;
    let group = bench.pad.next_back_computation(session, 0, |entry, _, _| {
        asked.push(entry.id());
        answers.pop().unwrap_or(BackInput::Wait)
    });
    assert!(group.is_some());
    assert_eq!(asked, [c, b, a]);
    let why = NoValue::NoExpression(NoExpression::NameChanged);
    assert_eq!(bench.state(c), Some(BackState::NoValue(why)));
    assert_eq!(bench.state(b), None, "nothing had to be computed");
    assert_eq!(bench.state(a), Some(BackState::Running { digits: 6 }));
    assert_eq!(bench.jobs.layer.backend().received(), 3);
    Ok(())
}

#[test]
fn one_that_cannot_be_submitted_yet_holds_the_queue() -> Checked {
    let mut bench = Bench::new()?;
    let [a, b] = bench.entries()?;
    for id in [a, b] {
        assert!(bench.pad.want(id, Approximate, 6));
    }
    let session = bench.jobs.session;
    let mut asked = Vec::new();
    let group = bench.pad.next_back_computation(session, 0, |entry, _, _| {
        asked.push(entry.id());
        BackInput::Wait
    });
    assert_eq!((group, asked), (None, vec![b]));
    bench.start((b, Approximate, 6))?;
    Ok(())
}

#[test]
fn a_deleted_entry_that_held_the_queue_lets_the_next_one_go() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    for id in [older, newer] {
        assert!(bench.pad.want(id, Approximate, 6));
    }
    let session = bench.jobs.session;
    let wait = bench
        .pad
        .next_back_computation(session, 0, |_, _, _| BackInput::Wait);
    assert_eq!(wait, None);
    assert!(bench.pad.delete_entry(newer));
    assert!(bench.cancels().is_empty(), "none runs");
    bench.start((older, Approximate, 6))?;
    Ok(())
}

// While the job layer is full or has not answered.

#[test]
fn a_full_job_layer_holds_the_queue_until_the_next_terminal_state() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    let mut running = Vec::new();
    for _ in 0..MAX_LIVE_JOBS {
        running.push(bench.running()?);
    }
    bench.pad.ask(id, Approximate, 12)?;
    let (_, group) = bench
        .next(|versions, _| value(versions, "0"))?
        .ok_or("nothing to submit")?;
    let answer = bench.jobs.hand(group);
    assert_eq!(bench.pad.accept_back(answer), Err(full(8)));
    assert_eq!(bench.state(id), Some(BackState::Queued { digits: 12 }));
    assert_eq!(bench.hand()?, None);
    bench.end(running[3])?;
    bench.start((id, Approximate, 12))?;
    Ok(())
}

/// Queues approximations of four entries, by their places from the oldest and
/// by whether the user asks for them. The first is handed out at once and
/// refused after the others were queued. Gives the order in which they run.
fn order_after_a_refusal(queue: &[(usize, bool)]) -> Checked<Vec<usize>> {
    let mut bench = Bench::new()?;
    let ids: [GroupId; 4] = bench.entries()?;
    let running = bench.running()?;
    for (nth, (place, by_user)) in queue.iter().enumerate() {
        if *by_user {
            bench.pad.ask(ids[*place], Approximate, 6)?;
        } else {
            assert!(bench.pad.want(ids[*place], Approximate, 6));
        }
        if nth == 0 {
            let handed = bench.next(|versions, _| value(versions, "0"))?;
            let (asked, _) = handed.ok_or("nothing to submit")?;
            assert_eq!(asked, (ids[*place], Approximate, 6));
        }
    }
    let refused = Err(Rejected::Full { live: 8 });
    assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
    assert_eq!(bench.hand()?, None);
    bench.end(running)?;
    let order = run_all(&mut bench)?;
    let place = |(id, ..): &Asked| ids.iter().position(|of| of == id);
    Ok(order.iter().filter_map(place).collect())
}

#[test]
fn a_refused_one_goes_back_to_its_place_in_the_queue() -> Checked {
    // Queued automatically: by its entry.
    let automatic = [(1, false), (3, false), (0, false)];
    assert_eq!(order_after_a_refusal(&automatic)?, [3, 1, 0]);
    // Asked for: behind what the user asked for later, before the others.
    let asked = [(1, true), (3, false), (0, true)];
    assert_eq!(order_after_a_refusal(&asked)?, [0, 1, 3]);
    Ok(())
}

#[test]
fn a_full_job_layer_without_a_job_to_end_empties_the_queue() -> Checked {
    let mut bench = Bench::new()?;
    let mut ids = Vec::new();
    for _ in 0..MAX_LIVE_JOBS {
        ids.push(bench.submit(|_| queued())?);
    }
    // Cancelled before they start, they have ended, and the backend has not
    // come to them yet, so they still hold their places.
    while bench.pad.cancel().is_some() {
        for id in bench.cancels() {
            bench.jobs.layer.poll();
            bench.deliver(id)?;
        }
    }
    assert!(!bench.pad.has_running_job());
    assert_eq!(bench.jobs.layer.live_jobs(), MAX_LIVE_JOBS);
    bench.pad.ask(ids[0], Approximate, 12)?;
    bench.pad.ask(ids[1], Approximate, 12)?;
    let (_, group) = bench
        .next(|versions, _| value(versions, "0"))?
        .ok_or("nothing to submit")?;
    let answer = bench.jobs.hand(group);
    assert_eq!(bench.pad.accept_back(answer), Err(full(8)));
    assert_eq!((bench.state(ids[0]), bench.state(ids[1])), (None, None));
    assert_eq!(bench.hand()?, None);
    Ok(())
}

#[test]
fn a_job_layer_without_identities_empties_the_queue() -> Checked {
    let mut bench = Bench::new()?;
    let ids = bench.entries::<2>()?;
    // A terminal state is still to come, and nothing waits for it.
    bench.running()?;
    for id in ids {
        bench.pad.ask(id, Approximate, 12)?;
    }
    bench.next(|versions, _| value(versions, "0"))?;
    let refused = NotAccepted::Refused(Rejected::Exhausted);
    assert_eq!(
        bench.pad.accept_back(Err(Rejected::Exhausted)),
        Err(refused)
    );
    assert_eq!(ids.map(|id| bench.state(id)), [None, None]);
    Ok(())
}

#[test]
fn an_emptied_queue_is_not_held() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.running()?;
    // The queue is emptied after the job layer refused, or before it answers.
    for before in [false, true] {
        bench.pad.ask(id, Approximate, 12)?;
        let handed = bench.next(|versions, _| value(versions, "0"))?;
        assert!(handed.is_some(), "{before}");
        if before {
            bench.pad.drop_back_computations();
        }
        let refused = Err(Rejected::Full { live: 8 });
        assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
        if !before {
            bench.pad.drop_back_computations();
        }
    }
    bench.pad.ask(id, Approximate, 30)?;
    bench.start((id, Approximate, 30))?;
    Ok(())
}

#[test]
fn a_queue_that_a_deletion_empties_is_not_held() -> Checked {
    let mut bench = Bench::new()?;
    let [gone, kept] = bench.entries()?;
    bench.running()?;
    bench.pad.ask(gone, Approximate, 12)?;
    bench.next(|versions, _| value(versions, "0"))?;
    let refused = Err(Rejected::Full { live: 8 });
    assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
    assert!(bench.pad.delete_entry(gone));
    bench.pad.ask(kept, Approximate, 12)?;
    bench.start((kept, Approximate, 12))?;
    Ok(())
}

#[test]
fn an_unanswered_submission_holds_the_queue() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.ask(id, Approximate, 12)?;
    let session = bench.jobs.session;
    let mut asked = 0;
    let group = bench.pad.next_back_computation(session, 1, |_, _, _| {
        asked += 1;
        BackInput::Wait
    });
    assert_eq!((group, asked), (None, 0));
    bench.start((id, Approximate, 12))?;
    Ok(())
}

#[test]
fn a_cancellation_waits_for_the_answer_of_the_job_layer() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 30)?;
    let handed = bench.next(|versions, _| value(versions, "0"))?;
    let (_, group) = handed.ok_or("nothing to submit")?;
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::BackComputations));
    assert!(bench.pad.is_cancelling());
    assert!(bench.cancels().is_empty(), "it has no identity yet");
    let answer = bench.jobs.hand(group);
    let back = bench.pad.accept_back(answer)?;
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    assert_eq!(bench.approximation(id), Some(digits_of(6)));
    assert_eq!(reason(&bench, id)?, NoValue::Cancelled);
    assert_eq!(bench.hand()?, None);

    // A refused one is not queued again when its cancellation was asked for,
    // and says so, also when its entry was deleted since.
    for deleted in [false, true] {
        let [id] = bench.entries()?;
        bench.running()?;
        bench.pad.ask(id, Approximate, 30)?;
        bench.next(|versions, _| value(versions, "0"))?;
        bench.pad.drop_back_computations();
        if deleted {
            assert!(bench.pad.delete_entry(id));
        }
        let refused = Err(Rejected::Full { live: 8 });
        assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
        if deleted {
            assert_eq!(bench.pad.undo()?, UndoOutcome::Applied);
        }
        assert_eq!(reason(&bench, id)?, NoValue::Cancelled, "{deleted}");
        assert!(bench.cancels().is_empty());
        assert_eq!(bench.hand()?, None);
        assert!(bench.pad.want(id, Approximate, 6), "it was not tried");
    }
    Ok(())
}

#[test]
fn a_refused_one_whose_entry_has_gone_holds_nobody_up() -> Checked {
    let mut bench = Bench::new()?;
    let [older, newer] = bench.entries()?;
    bench.running()?;
    for id in [older, newer] {
        assert!(bench.pad.want(id, Approximate, 6));
    }
    let handed = bench.next(|versions, _| value(versions, "0"))?;
    assert_eq!(handed.map(|(asked, _)| asked.0), Some(newer));
    // Its entry leaves the history before the job layer answers.
    assert!(bench.pad.delete_entry(newer));
    let refused = Err(Rejected::Full { live: 8 });
    assert_eq!(bench.pad.accept_back(refused), Err(full(8)));
    assert_eq!(bench.state(newer), None);
    // The next terminal state lets the other one go.
    assert_eq!(bench.hand()?, None);
    let latest = bench.pad.latest().ok_or("no submission")?;
    bench.end(latest)?;
    bench.start((older, Approximate, 6))?;
    Ok(())
}

#[test]
fn more_digits_before_the_answer_cancel_the_one_that_was_handed_out() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let handed = bench.next(|versions, _| value(versions, "0"))?;
    let (_, group) = handed.ok_or("nothing to submit")?;
    bench.pad.ask(id, Approximate, 30)?;
    assert!(bench.cancels().is_empty());
    let answer = bench.jobs.hand(group);
    let back = bench.pad.accept_back(answer)?;
    assert_eq!(bench.cancels(), [back]);
    bench.end(back)?;
    bench.start((id, Approximate, 30))?;
    Ok(())
}

#[test]
fn an_identity_that_a_back_computation_used_is_not_new() -> Checked {
    let mut bench = Bench::new()?;
    let id = bench.six_digits()?;
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    bench.end(back)?;
    let limits = Limits::new();
    let session = bench.jobs.session;
    let prepared = bench
        .pad
        .prepare(session, Operation::Eval, "", limits, None)?;
    let before = bench.pad.clone();
    let refused = NotAccepted::NotAfterLatest {
        id: back,
        latest: id,
    };
    assert_eq!(bench.pad.accept(prepared.pending, Ok(back)), Err(refused));
    // Nor is there anything that waits for an answer.
    assert_eq!(
        bench.pad.accept_back(Ok(back)),
        Err(NotAccepted::NoneWaiting)
    );
    assert_eq!(bench.pad, before);

    // An identity that was used is no answer to a back-computation either,
    // which goes on waiting for its own.
    bench.pad.ask(id, Approximate, 30)?;
    let handed = bench.next(|versions, _| value(versions, "0"))?;
    let (_, group) = handed.ok_or("nothing to submit")?;
    assert_eq!(bench.pad.accept_back(Ok(back)), Err(refused));
    let answer = bench.jobs.hand(group);
    bench.pad.accept_back(answer)?;
    Ok(())
}

// What the user's cancellation acts on, and the free places.

#[test]
fn a_cancellation_goes_to_the_group_that_still_runs() -> Checked {
    let mut bench = Bench::new()?;
    let older = bench.running()?;
    let newer = bench.running()?;
    bench.end(newer)?;
    assert!(bench.pad.has_running_job());
    assert_eq!(bench.pad.cancel_target(), Some(CancelTarget::Group(older)));
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::Group(older)));
    assert_eq!(bench.cancels(), [older]);
    assert_eq!(bench.pad.cancel(), None);
    bench.end(older)?;
    assert!(!bench.pad.has_running_job());
    Ok(())
}

#[test]
fn cancellations_go_from_the_latest_group_over_the_back_computations_to_older_groups() -> Checked {
    let mut bench = Bench::new()?;
    let [first, second] = bench.entries()?;
    let older = bench.running()?;
    let latest = bench.running()?;
    bench.pad.ask(first, Approximate, 12)?;
    let back = bench.start((first, Approximate, 12))?;
    bench.pad.ask(second, Approximate, 12)?;
    for (target, id) in [
        (CancelTarget::Group(latest), latest),
        (CancelTarget::BackComputations, back),
        (CancelTarget::Group(older), older),
    ] {
        assert_eq!(bench.pad.cancel_target(), Some(target));
        assert!(!bench.pad.is_cancelling());
        assert_eq!(bench.pad.cancel(), Some(target));
        assert_eq!(bench.cancels(), [id]);
    }
    assert_eq!(bench.state(second), None, "the queue is empty");
    assert_eq!(bench.pad.cancel_target(), None);
    assert!(bench.pad.is_cancelling());
    assert_eq!(bench.pad.cancel(), None);
    for id in [latest, back, older] {
        assert!(bench.pad.is_cancelling());
        bench.end(id)?;
    }
    assert!(!bench.pad.is_cancelling());
    Ok(())
}

#[test]
fn a_submission_without_an_answer_is_not_cancelled() -> Checked {
    let mut bench = Bench::new()?;
    let first = bench.running()?;
    let second = bench.running()?;
    bench.end(second)?;
    let limits = Limits::new();
    let session = bench.jobs.session;
    let Prepared { group, pending } =
        bench
            .pad
            .prepare(session, Operation::Eval, "", limits, None)?;
    let answer = bench.jobs.hand(group);
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::Group(first)));
    let third = bench.pad.accept(pending, answer)?;
    assert_eq!(bench.cancels(), [first]);
    assert_eq!(bench.pad.cancel_target(), Some(CancelTarget::Group(third)));
    Ok(())
}

#[test]
fn a_group_whose_entry_is_gone_still_runs_and_can_be_cancelled() -> Checked {
    let mut bench = Bench::new()?;
    let pad = Scratchpad::new().with_history_capacity(1);
    bench.pad = pad.ok_or("no capacity")?;
    let gone = bench.running()?;
    let [_] = bench.entries()?;
    assert_eq!(bench.pad.entry(gone), None);
    assert!(bench.pad.has_running_job());
    assert_eq!(bench.pad.cancel(), Some(CancelTarget::Group(gone)));
    assert_eq!(bench.cancels(), [gone]);
    assert_eq!(bench.ended(gone)?.destination, Destination::Discarded);
    assert!(!bench.pad.has_running_job());
    Ok(())
}

#[test]
fn a_back_computation_is_no_running_job_and_blocks_no_edit() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    bench.pad.insert_char('0')?;
    bench.pad.close_undo_group();
    bench.pad.insert_char('1')?;
    bench.pad.undo()?;
    bench.pad.ask(id, Approximate, 12)?;
    bench.start((id, Approximate, 12))?;
    assert!(!bench.pad.has_running_job());
    assert!(bench.pad.can_undo() && bench.pad.can_redo());
    assert!(bench.pad.has_room(1, 0));
    bench.pad.insert_text("1+2")?;
    bench.pad.clear()?;
    assert!(bench.cancels().is_empty());
    Ok(())
}

#[test]
fn every_job_that_holds_a_place_is_counted() -> Checked {
    let mut bench = Bench::new()?;
    let [id] = bench.entries()?;
    assert!(bench.pad.has_room(MAX_LIVE_JOBS, 0));
    assert!(!bench.pad.has_room(MAX_LIVE_JOBS + 1, 0));
    let mut running = Vec::new();
    for _ in 0..7 {
        running.push(bench.running()?);
    }
    // One place is left: enough for one job and not for a pair.
    assert!(bench.pad.has_room(1, 0) && !bench.pad.has_room(2, 0));
    // A submission without an answer takes it, and so does a job that the
    // backend has not reported.
    assert!(!bench.pad.has_room(1, 1));
    bench.pad.set_unreported(1);
    assert!(!bench.pad.has_room(1, 0));
    bench.pad.set_unreported(0);

    // A back-computation holds its place until it has ended, also when it is
    // being cancelled.
    bench.pad.ask(id, Approximate, 12)?;
    let back = bench.start((id, Approximate, 12))?;
    assert!(!bench.pad.has_room(1, 0));
    bench.pad.drop_back_computations();
    assert_eq!(bench.cancels(), [back]);
    assert!(!bench.pad.has_room(1, 0));
    bench.end(back)?;
    assert_eq!(bench.jobs.layer.live_jobs(), 7);
    assert!(bench.pad.has_room(1, 0));
    // A pair counts twice until its first job has ended.
    bench.end(running[0])?;
    let pair = bench.pair(|versions| value(versions, "0.6"))?;
    assert!(bench.pad.has_room(1, 0) && !bench.pad.has_room(2, 0));
    bench.end(pair)?;
    assert!(bench.pad.has_room(2, 0) && !bench.pad.has_room(3, 0));
    Ok(())
}
