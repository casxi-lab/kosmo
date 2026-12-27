//! Undo and redo in `Scratchpad`: monotonic source versions, commit
//! boundaries on accepted submissions, stale-result rejection for jobs
//! submitted before an undo (both early and late arrival), and strict
//! isolation between separate Scratchpad instances; the edits of the line and
//! the deletions of entries under one command; and the bounds of the history,
//! whose evictions reach the deletions that can be undone or redone.

mod support;

use kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_jobs::{Limits, Operation, Rejected as JobRefusal};
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_math_model::{Insertion, Rejected, TemplateKind};
use kosmo_scratchpad::{
    BackColumn, Change, Destination, Entry, GroupId, NotAccepted, NotPrepared, Part, Scratchpad,
    UndoOutcome,
};
use kosmo_types::MonoTime;
use kosmo_ui::{Reading, ResultSlot, Shown, Tagged};
use support::{Checked, Jobs, answer, fill, linear, listed, ones, report, text, value_of};

fn ms(n: u64) -> MonoTime {
    MonoTime::from_nanos(n * 1_000_000)
}

fn value_line(source_version: u64, value: &str) -> String {
    format!("value\t{source_version}\t0\t0\t{value}")
}

/// What a panel puts in is one step, also right behind characters that were
/// typed at the same time, and undoing it gives back the cursor and the
/// selection from before.
#[test]
fn an_insertion_is_one_step_that_keeps_the_selection() -> Checked {
    for (insertion, expected) in [
        (Insertion::Template(TemplateKind::Fraction), "x+1/2"),
        (Insertion::Template(TemplateKind::NthRoot), "x+rootn(1, 2)"),
        (Insertion::Function("root"), "x+root(1, 2)"),
        (Insertion::Function("sin"), "x+sin(12)"),
        (Insertion::Name("pi"), "x+pi2"),
    ] {
        let mut pad = Scratchpad::new();
        for c in "x+1".chars() {
            pad.type_char_at(c, ms(10))?;
        }
        pad.extend_left();
        let before = pad.line().state();
        let steps = pad.undo_len();
        pad.insert_at(insertion, ms(10))?;
        let after = pad.line().state();
        assert_eq!(pad.undo_len(), steps + 1, "{insertion:?}");
        assert_eq!(pad.undo()?, UndoOutcome::Applied);
        assert_eq!(pad.line().state(), before, "{insertion:?}");
        assert_eq!(pad.redo()?, UndoOutcome::Applied);
        assert_eq!(pad.line().state(), after, "{insertion:?}");
        // What is typed next is a step of its own.
        pad.type_char_at('2', ms(10))?;
        assert_eq!(pad.undo_len(), steps + 2, "{insertion:?}");
        assert_eq!(linear(&pad)?, expected, "{insertion:?}");
    }
    // Also where nothing is selected, so that only characters come in.
    for insertion in [Insertion::Function("sin"), Insertion::Name("pi")] {
        let mut pad = Scratchpad::new();
        pad.type_char_at('2', ms(10))?;
        pad.insert_at(insertion, ms(10))?;
        pad.type_char_at('3', ms(10))?;
        assert_eq!(pad.undo_len(), 3, "{insertion:?}");
    }
    Ok(())
}

/// An insertion that is rejected leaves the line and the steps as they were.
#[test]
fn a_rejected_insertion_records_no_step() -> Checked {
    let mut pad = Scratchpad::new();
    pad.insert_text_at("(x)", ms(10))?;
    pad.extend_left();
    let before = pad.line().state();
    let result = pad.insert_at(Insertion::Function("sin"), ms(20));
    assert_eq!(result, Err(Rejected::UnpairedBracket));
    assert_eq!((pad.line().state(), pad.undo_len()), (before, 1));
    Ok(())
}

#[test]
fn undo_and_redo_strictly_increase_source_version_on_content_change() -> Checked {
    let mut pad = Scratchpad::new();
    pad.insert_char_at('1', ms(10))?;
    pad.insert_char_at('+', ms(20))?;
    pad.insert_char_at('2', ms(30))?;
    assert_eq!(text(&pad), "1+2");
    assert_eq!(pad.undo_len(), 1);
    let v_after_typing = pad.versions().source.get();
    assert_eq!(v_after_typing, 3);

    // Undo restores empty line and strictly increases SourceVersion by 1.
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad), "");
    assert_eq!(pad.versions().source.get(), v_after_typing + 1);

    // Undo on empty stack is a no-op and does not change SourceVersion.
    let v_after_undo = pad.versions().source.get();
    assert_eq!(pad.undo()?, UndoOutcome::Empty);
    assert_eq!(pad.versions().source.get(), v_after_undo);

    // Redo restores "1+2" and strictly increases SourceVersion by 1 again.
    assert_eq!(pad.redo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad), "1+2");
    assert_eq!(pad.versions().source.get(), v_after_undo + 1);

    // Redo on empty redo stack is a no-op and does not change SourceVersion.
    let v_after_redo = pad.versions().source.get();
    assert_eq!(pad.redo()?, UndoOutcome::Empty);
    assert_eq!(pad.versions().source.get(), v_after_redo);
    Ok(())
}

type StaleJobFixture = (Jobs, Scratchpad, ResultSlot<String, GroupId>, [GroupId; 2]);

/// Sets up a Scratchpad with:
/// - Job 1 submitted on `"1+2"` at source version `v1`, held at `Gate::Finished`.
/// - Further edit `"+3"` (version `v2`), then `undo()` back to the exact same
///   text `"1+2"` at strictly newer source version `v3 > v1`.
/// - Job 2 submitted on `"1+2"` at version `v3`, also held at `Gate::Finished`.
fn setup_job_before_and_after_undo() -> Checked<StaleJobFixture> {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let slot: ResultSlot<String, GroupId> = ResultSlot::new();

    pad.insert_text_at("1+2", ms(10))?;
    let v1 = pad.versions();
    assert_eq!(v1.source.get(), 1);

    let plan1 = Plan::new()
        .request(report(&value_line(v1.source.get(), "3 (before undo)"), v1))
        .gate(Gate::Finished, Release::Manual);
    let job1 = jobs.submit(&mut pad, Operation::Eval, "", plan1)?;

    // Accepted submission committed the local undo stack; now edit and undo back
    // to the exact same text `"1+2"`, advancing SourceVersion strictly past v1.
    assert!(!pad.can_undo());
    pad.insert_text_at("+3", ms(600))?;
    assert_eq!(text(&pad), "1+2+3");
    assert_eq!(pad.versions().source.get(), 2);

    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad), "1+2");
    let v3 = pad.versions();
    assert!(v3.source > v1.source);
    assert_eq!(v3.source.get(), 3);

    let plan2 = Plan::new()
        .request(report(&value_line(v3.source.get(), "3 (after undo)"), v3))
        .gate(Gate::Finished, Release::Manual);
    let job2 = jobs.submit(&mut pad, Operation::Eval, "", plan2)?;

    Ok((jobs, pad, slot, [job1, job2]))
}

#[test]
fn job_submitted_before_undo_arriving_early_stays_stale() -> Checked {
    let (mut jobs, mut pad, mut slot, [job1, job2]) = setup_job_before_and_after_undo()?;
    let line_before = pad.line().clone();

    // Job 1 (submitted before undo at v1) arrives BEFORE Job 2 finishes.
    jobs.release(0);
    let term1 = jobs.take(job1)?;
    let del1 = pad.deliver(&term1);
    assert_eq!(del1.judgement, Judgement::Stale);
    assert_eq!(del1.destination, Destination::Entry);
    let val1 = value_of(&pad, job1)?;
    let slot_del1 = slot.deliver(
        Tagged {
            value: val1,
            versions: term1.versions(),
            submission: job1,
        },
        pad.versions(),
        pad.latest().as_ref(),
    );
    assert_eq!(slot_del1.judgement, Judgement::Stale);
    assert_eq!(
        slot.shown(pad.versions(), pad.latest().as_ref()),
        Shown::Empty
    );
    assert_eq!(pad.line(), &line_before);
    assert_eq!((pad.undo_len(), pad.redo_len()), (0, 0));

    // Job 2 (submitted after undo at v3) arrives next and becomes current.
    jobs.release(1);
    let term2 = jobs.take(job2)?;
    let del2 = pad.deliver(&term2);
    assert_eq!(del2.judgement, Judgement::Current);
    assert_eq!(del2.destination, Destination::Entry);
    let val2 = value_of(&pad, job2)?;
    let slot_del2 = slot.deliver(
        Tagged {
            value: val2,
            versions: term2.versions(),
            submission: job2,
        },
        pad.versions(),
        pad.latest().as_ref(),
    );
    assert_eq!(slot_del2.judgement, Judgement::Current);
    assert_eq!(
        slot.shown(pad.versions(), pad.latest().as_ref()),
        Shown::Current(&"3 (after undo)".to_string())
    );
    assert_eq!(pad.line(), &line_before);
    assert_eq!((pad.undo_len(), pad.redo_len()), (0, 0));
    Ok(())
}

#[test]
fn job_submitted_before_undo_arriving_late_does_not_replace_current_result() -> Checked {
    let (mut jobs, mut pad, mut slot, [job1, job2]) = setup_job_before_and_after_undo()?;
    let line_before = pad.line().clone();

    // Job 2 (submitted after undo at v3) finishes first and fills the result slot.
    jobs.release(1);
    let term2 = jobs.take(job2)?;
    let del2 = pad.deliver(&term2);
    assert_eq!(del2.judgement, Judgement::Current);
    let val2 = value_of(&pad, job2)?;
    let slot_del2 = slot.deliver(
        Tagged {
            value: val2,
            versions: term2.versions(),
            submission: job2,
        },
        pad.versions(),
        pad.latest().as_ref(),
    );
    assert_eq!(slot_del2.judgement, Judgement::Current);
    assert_eq!(
        slot.shown(pad.versions(), pad.latest().as_ref()),
        Shown::Current(&"3 (after undo)".to_string())
    );

    // Job 1 (submitted before undo at v1) arrives LATE: goes only to history entry 1,
    // never replaces Job 2 in the result slot, and never mutates the line or undo stack.
    jobs.release(0);
    let term1 = jobs.take(job1)?;
    let del1 = pad.deliver(&term1);
    assert_eq!(del1.judgement, Judgement::Stale);
    assert_eq!(del1.destination, Destination::Entry);
    let val1 = value_of(&pad, job1)?;
    let slot_del1 = slot.deliver(
        Tagged {
            value: val1,
            versions: term1.versions(),
            submission: job1,
        },
        pad.versions(),
        pad.latest().as_ref(),
    );
    assert_eq!(slot_del1.judgement, Judgement::Stale);
    assert_eq!(
        slot.shown(pad.versions(), pad.latest().as_ref()),
        Shown::Current(&"3 (after undo)".to_string())
    );
    assert!(pad.entry(job1).is_some());
    assert_eq!(pad.line(), &line_before);
    assert_eq!((pad.undo_len(), pad.redo_len()), (0, 0));
    Ok(())
}

#[test]
fn accepted_submission_commits_local_undo_while_rejected_submissions_keep_it() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();

    // Incomplete line: prepare fails (`NotPrepared`), undo stack stays intact.
    pad.insert_text_at("1+", ms(10))?;
    assert_eq!(pad.undo_len(), 1);
    assert!(matches!(
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None),
        Err(NotPrepared::NotConverted(_))
    ));
    assert_eq!(pad.undo_len(), 1);

    // Complete line, but job layer refuses acceptance: undo stack stays intact.
    pad.insert_char_at('2', ms(600))?;
    assert_eq!(pad.undo_len(), 2);
    let refused = pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    assert_eq!(
        pad.accept(refused.pending, Err(JobRefusal::Full { live: 16 })),
        Err(NotAccepted::Refused(JobRefusal::Full { live: 16 }))
    );
    assert_eq!(pad.undo_len(), 2);

    // Accepted submission commits and clears both undo and redo queues, and leaves
    // the submitted history entry immutable against subsequent edits and undos.
    pad.insert_text_at("+9", ms(1200))?;
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(
        (text(&pad).as_str(), pad.undo_len(), pad.redo_len()),
        ("1+2", 2, 1)
    );
    let v = pad.versions();
    let job_id = jobs.submit(
        &mut pad,
        Operation::Eval,
        "",
        Plan::new().request(report(&value_line(v.source.get(), "3"), v)),
    )?;
    assert_eq!((pad.undo_len(), pad.redo_len()), (0, 0));
    assert_eq!(pad.undo()?, UndoOutcome::Empty);
    assert_eq!(pad.redo()?, UndoOutcome::Empty);
    assert_eq!(pad.history().len(), 1);
    let submitted_snapshot = pad.entry(job_id).unwrap().input().clone();

    // Rejected `NotAfterLatest` after a new edit also keeps the new local undo stack.
    pad.insert_text_at("+4", ms(1200))?;
    assert_eq!(pad.undo_len(), 1);
    let again = pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    assert!(matches!(
        pad.accept(again.pending, Ok(job_id)),
        Err(NotAccepted::NotAfterLatest { .. })
    ));
    assert_eq!(pad.undo_len(), 1);

    // Undoing `+4` reverts only the uncommitted edit; the history entry snapshot is unchanged.
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad), "1+2");
    assert_eq!(pad.entry(job_id).unwrap().input(), &submitted_snapshot);
    Ok(())
}

#[test]
fn separate_scratchpad_instances_keep_isolated_undo_stacks_and_history() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad_a = Scratchpad::new().with_undo_capacity(4).unwrap();
    let mut pad_b = Scratchpad::new().with_undo_capacity(4).unwrap();
    assert_eq!(pad_a.undo_capacity(), 4);

    // Interleave edits on pad_a and pad_b with distinct fake timestamps.
    pad_a.insert_char_at('x', ms(10))?;
    pad_a.insert_char_at('+', ms(20))?;
    pad_a.insert_char_at('1', ms(30))?;
    pad_b.insert_text_at("10*2", ms(15))?;
    pad_b.insert_text_at("+5", ms(700))?;

    let b_snapshot = pad_b.clone();
    // Submit and reuse on pad_a, then edit and undo/redo on pad_a: pad_b must not change.
    let va = pad_a.versions();
    let job_a = jobs.submit(
        &mut pad_a,
        Operation::Eval,
        "",
        Plan::new().request(report(&value_line(va.source.get(), "x+1"), va)),
    )?;
    pad_a.clear_at(ms(800))?;
    pad_a.reuse_at(job_a, Part::Input, 0..3, ms(1400))?;
    assert_eq!(text(&pad_a), "x+1");
    assert_eq!(pad_a.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad_a), "");
    assert_eq!(pad_a.redo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad_a), "x+1");
    assert_eq!(pad_b, b_snapshot);

    // Now undo and redo on pad_b: pad_a and its history entry must not change.
    let a_snapshot = pad_a.clone();
    assert_eq!(pad_b.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad_b), "10*2");
    assert_eq!(pad_b.undo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad_b), "");
    assert_eq!(pad_b.redo()?, UndoOutcome::Applied);
    assert_eq!(text(&pad_b), "10*2");
    assert_eq!(pad_a, a_snapshot);
    assert_eq!(pad_a.history().len(), 1);
    assert_eq!(
        pad_a.entry(job_a).unwrap().input().version(),
        Versions {
            source: va.source,
            ..Versions::default()
        }
        .source
    );
    Ok(())
}

#[test]
fn scratchpad_moves_and_close_undo_group_break_merging_without_pushing() -> Checked {
    let boundaries: [fn(&mut Scratchpad); 8] = [
        Scratchpad::move_left,
        Scratchpad::move_right,
        Scratchpad::move_to_start,
        Scratchpad::move_to_end,
        Scratchpad::extend_left,
        Scratchpad::extend_right,
        Scratchpad::select_all,
        Scratchpad::close_undo_group,
    ];

    for boundary in boundaries {
        let mut pad = Scratchpad::new();
        pad.insert_char_at('a', ms(10))?;
        pad.insert_char_at('b', ms(20))?;
        assert_eq!(pad.undo_len(), 1);
        assert!(pad.is_undo_group_open());
        let v_before = pad.versions();

        boundary(&mut pad);
        assert!(!pad.is_undo_group_open());
        assert_eq!(pad.versions(), v_before);
        assert_eq!(pad.undo_len(), 1);

        // Next character within 500 ms opens a second undo group.
        pad.insert_char_at('c', ms(30))?;
        assert_eq!(pad.undo_len(), 2);
    }
    Ok(())
}

/// What can be undone and redone, with the line and the groups of the history.
fn state(pad: &Scratchpad) -> (Option<Change>, Option<Change>, String, Vec<GroupId>) {
    assert_eq!(pad.can_undo(), pad.next_undo().is_some());
    assert_eq!(pad.can_redo(), pad.next_redo().is_some());
    (pad.next_undo(), pad.next_redo(), text(pad), listed(pad))
}

#[test]
fn the_edits_of_the_line_are_undone_before_the_deletions() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let ids = fill(&mut jobs, &mut pad, 3)?;
    let whole = pad.history().to_vec();
    assert_eq!(state(&pad), (None, None, "111".into(), ids.clone()));

    // Two edits, one of them between two deletions.
    assert!(pad.delete_entry(ids[1]));
    pad.insert_text("+1")?;
    assert_eq!(pad.clear_history(), 2);
    pad.insert_text("+2")?;
    let deletion = Some(Change::Deletion(ids[1]));
    let clearing = Some(Change::Clearing(2));
    let edit = Some(Change::Edit);
    let rest = vec![ids[0], ids[2]];
    let steps = [
        (edit, None, "111+1+2", vec![]),
        (edit, edit, "111+1", vec![]),
        (clearing, edit, "111", vec![]),
        (deletion, clearing, "111", rest),
        (None, deletion, "111", ids),
    ];
    let steps = steps.map(|(undo, redo, line, ids)| (undo, redo, line.to_string(), ids));
    let versions = |pad: &Scratchpad| pad.versions().source.get();
    for (step, next) in steps.iter().zip(&steps[1..]) {
        assert_eq!(&state(&pad), step);
        let before = versions(&pad);
        assert_eq!(pad.undo()?, UndoOutcome::Applied);
        assert_eq!(&state(&pad), next);
        // Only an edit changes the version.
        assert_eq!(versions(&pad), before + u64::from(step.0 == edit));
    }
    assert_eq!(pad.history(), whole.as_slice());
    assert_eq!(pad.undo()?, UndoOutcome::Empty);
    for (step, next) in steps.iter().zip(&steps[1..]).rev() {
        assert_eq!(&state(&pad), next);
        assert_eq!(pad.redo()?, UndoOutcome::Applied);
        assert_eq!(&state(&pad), step);
    }
    assert_eq!(pad.redo()?, UndoOutcome::Empty);
    Ok(())
}

/// Something that the user does with a Scratchpad.
type NewChange<'a> = &'a mut dyn FnMut(&mut Scratchpad) -> Checked;

#[test]
fn a_new_change_leaves_nothing_to_redo_on_either_level() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let ids = fill(&mut jobs, &mut pad, 3)?;
    // A job that has not ended, a deletion that stays, and one of each level
    // to redo.
    let plan = answer(&ones(3), pad.versions()).gate(Gate::Finished, Release::Manual);
    let open = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    assert!(pad.delete_entry(ids[0]));
    assert!(pad.delete_entry(ids[1]));
    pad.insert_text("+1")?;
    pad.undo()?;
    pad.undo()?;
    let redo = Some(Change::Deletion(ids[1]));
    assert_eq!((pad.next_redo(), pad.redo_len()), (redo, 1));

    // Neither the cursor, an edit that changes nothing or that the line
    // refuses, an entry that is gone already, a request for digits, a
    // submission that is refused or answered with an old identity, nor a
    // result is a change.
    pad.move_to_start();
    pad.delete_backward()?;
    let bell = '\u{7}';
    assert_eq!(pad.insert_char(bell), Err(Rejected::Character(bell)));
    pad.move_to_end();
    assert!(!pad.delete_entry(ids[0]));
    pad.ask(ids[2], BackColumn::Approximate, 12)?;
    let limits = Limits::new();
    let refused = pad.prepare(jobs.session, Operation::Eval, "", limits, None)?;
    let full = JobRefusal::Full { live: 8 };
    assert_eq!(
        pad.accept(refused.pending, Err(full)),
        Err(NotAccepted::Refused(full))
    );
    let again = pad.prepare(jobs.session, Operation::Eval, "", limits, None)?;
    assert!(matches!(
        pad.accept(again.pending, Ok(open)),
        Err(NotAccepted::NotAfterLatest { .. })
    ));
    jobs.release(3);
    let delivery = pad.deliver(&jobs.take(open)?);
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!((pad.next_redo(), pad.redo_len()), (redo, 1));

    let line = ones(3);
    let new_changes: [(&str, NewChange); 4] = [
        ("an edit", &mut |pad| Ok(pad.insert_char('0')?)),
        ("a deletion", &mut |pad| {
            assert!(pad.delete_entry(ids[2]));
            Ok(())
        }),
        ("a clearing", &mut |pad| {
            assert_eq!(pad.clear_history(), 3);
            Ok(())
        }),
        ("a submission", &mut |pad| {
            let plan = answer(&line, pad.versions());
            jobs.submit(pad, Operation::Eval, "", plan)?;
            Ok(())
        }),
    ];
    for (name, change) in new_changes {
        let mut pad = pad.clone();
        change(&mut pad)?;
        assert_eq!((pad.next_redo(), pad.redo_len()), (None, 0), "{name}");
        assert_eq!(pad.redo()?, UndoOutcome::Empty, "{name}");
        // The deletion that was not undone can still be.
        while pad.next_undo() != Some(Change::Deletion(ids[0])) {
            assert_eq!(pad.undo()?, UndoOutcome::Applied, "{name}");
        }
    }
    Ok(())
}

#[test]
fn an_undo_brings_back_what_the_bound_has_left() -> Checked {
    let three = || Scratchpad::new().with_history_capacity(3);
    let mut jobs = Jobs::new()?;
    let mut pad = three().ok_or("no capacity")?;
    let ids = fill(&mut jobs, &mut pad, 3)?;
    assert_eq!(pad.clear_history(), 3);
    let next = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(pad.next_undo(), Some(Change::Clearing(2)));
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert_eq!(listed(&pad), [ids[1], ids[2], next[0]]);

    // A deletion that has nothing left to bring back is gone.
    let mut jobs = Jobs::new()?;
    let mut pad = three().ok_or("no capacity")?;
    let ids = fill(&mut jobs, &mut pad, 3)?;
    assert!(pad.delete_entry(ids[0]));
    let next = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(pad.next_undo(), None);
    assert_eq!(pad.undo()?, UndoOutcome::Empty);
    assert_eq!(listed(&pad), [ids[1], ids[2], next[0]]);
    Ok(())
}

/// A Scratchpad whose history counts at most `bytes` bytes.
fn bounded(bytes: usize) -> Scratchpad {
    Scratchpad::new().with_history_byte_limit(bytes)
}

#[test]
fn the_bytes_of_the_history_are_bounded_and_the_newest_entry_stays() -> Checked {
    // The line of `k` ones counts 64 + 16 k, and its output line, which has 13
    // bytes beside the ones, its line feed among them, 13 + k.
    let bytes = |k: usize| 77 + 17 * k;
    let total = bytes(1) + bytes(2) + bytes(3);
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(total);
    let ids = fill(&mut jobs, &mut pad, 3)?;
    let counted: Vec<usize> = pad.history().iter().map(Entry::bytes).collect();
    assert_eq!(counted, [bytes(1), bytes(2), bytes(3)]);
    assert_eq!(listed(&pad), ids, "exactly at the bound");

    // A deleted entry counts too, and exactly at the bound it stays.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(total);
    let ids = fill(&mut jobs, &mut pad, 2)?;
    assert!(pad.delete_entry(ids[0]));
    let newest = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(pad.kept_entry(ids[0]).map(Entry::bytes), Some(bytes(1)));
    assert_eq!(pad.next_undo(), Some(Change::Deletion(ids[0])));
    assert_eq!(listed(&pad), [ids[1], newest[0]]);

    // One byte less, and the last result evicts the oldest entry.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(total - 1);
    let ids = fill(&mut jobs, &mut pad, 3)?;
    assert_eq!(listed(&pad), ids[1..]);

    // A long result makes as many entries go as it takes.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(total);
    let ids = fill(&mut jobs, &mut pad, 2)?;
    pad.insert_char('1')?;
    let long = format!("value\t3\t0\t0\t{}", "1".repeat(200));
    let plan = answer(&long, pad.versions());
    let newest = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    assert_eq!(listed(&pad), [ids[0], ids[1], newest]);
    let _ = pad.deliver(&jobs.take(newest)?);
    assert_eq!(listed(&pad), [newest]);

    // An older entry goes at once when its own result is too much.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(bytes(1) + bytes(2) - 1);
    pad.insert_char('1')?;
    let plan = answer(&ones(1), pad.versions()).gate(Gate::Finished, Release::Manual);
    let older = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    let newest = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(listed(&pad), [older, newest[0]]);
    jobs.release(0);
    let delivery = pad.deliver(&jobs.take(older)?);
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!(delivery.entry, Some(older));
    assert_eq!(pad.kept_entry(older), None);
    assert_eq!(pad.discarded(), 0);
    assert_eq!(listed(&pad), newest);

    // An accepted submission does so before its result comes, also when the
    // oldest entry is deleted.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(total - bytes(3) + 64 + 16 * 3 - 1);
    let ids = fill(&mut jobs, &mut pad, 2)?;
    assert!(pad.delete_entry(ids[0]));
    pad.insert_char('1')?;
    let plan = answer(&ones(3), pad.versions()).gate(Gate::Finished, Release::Manual);
    let newest = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    assert_eq!(pad.kept_entry(ids[0]), None);
    assert_eq!(pad.next_undo(), None);
    assert_eq!(listed(&pad), [ids[1], newest]);

    // The newest entry stays, however little may be kept.
    let mut jobs = Jobs::new()?;
    let mut pad = bounded(1);
    let ids = fill(&mut jobs, &mut pad, 2)?;
    assert_eq!(listed(&pad), ids[1..]);
    Ok(())
}

#[test]
fn the_readings_count_each_entry_each_deleted_one_and_each_step() -> Checked {
    let kept = |reading: Reading| (reading.entries, reading.bytes);
    let bounds = |reading: Reading| (reading.most_entries, reading.most_bytes);
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let history = pad.history_reading();
    assert_eq!((kept(history), bounds(history)), ((0, 0), (32, 4_194_304)));
    // The first line has one digit and the second one two, as above.
    let ids = fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(kept(pad.history_reading()), (1, 77 + 17));
    fill(&mut jobs, &mut pad, 1)?;
    assert_eq!(kept(pad.history_reading()), (2, 77 + 17 + 77 + 2 * 17));
    // A deleted entry can come back, so it counts on.
    let before = pad.history_reading();
    assert!(pad.delete_entry(ids[0]));
    assert_eq!(pad.history_reading(), before);

    // A step has the line of two digits and that of three.
    let steps = pad.undo_reading();
    assert_eq!((kept(steps), bounds(steps)), ((0, 0), (100, 4_194_304)));
    pad.insert_char('1')?;
    assert_eq!(kept(pad.undo_reading()), (1, 64 + 2 * 16 + 64 + 3 * 16));
    // When it is undone it can be made again.
    pad.undo()?;
    assert_eq!(kept(pad.undo_reading()), (1, 208));
    assert_eq!(bounds(pad.undo_reading()), bounds(steps));
    Ok(())
}

#[test]
fn an_evicted_entry_leaves_the_deletions_that_can_be_redone() -> Checked {
    // Two entries, and a third whose result takes them beyond the bound.
    let third = || -> Checked<(Jobs, Scratchpad, Vec<GroupId>)> {
        let mut jobs = Jobs::new()?;
        let mut pad = bounded(94 + 111 + 128 - 1);
        let mut ids = fill(&mut jobs, &mut pad, 2)?;
        pad.insert_char('1')?;
        let plan = answer(&ones(3), pad.versions()).gate(Gate::Finished, Release::Manual);
        ids.push(jobs.submit(&mut pad, Operation::Eval, "", plan)?);
        Ok((jobs, pad, ids))
    };
    let (mut jobs, mut pad, ids) = third()?;
    assert!(pad.delete_entry(ids[0]));
    pad.undo()?;
    assert_eq!(pad.next_redo(), Some(Change::Deletion(ids[0])));
    jobs.release(2);
    let delivery = pad.deliver(&jobs.take(ids[2])?);
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!(pad.next_redo(), None);
    assert_eq!(pad.redo()?, UndoOutcome::Empty);
    assert_eq!(listed(&pad), ids[1..]);

    // Of a cleared history the rest can be cleared again.
    let (mut jobs, mut pad, ids) = third()?;
    assert!(pad.delete_entry(ids[2]));
    assert_eq!(pad.clear_history(), 2);
    pad.undo()?;
    assert_eq!(pad.next_redo(), Some(Change::Clearing(2)));
    jobs.release(2);
    let delivery = pad.deliver(&jobs.take(ids[2])?);
    assert_eq!(delivery.destination, Destination::Entry);
    assert_eq!(listed(&pad), ids[1..2]);
    assert_eq!(pad.next_redo(), Some(Change::Clearing(1)));
    assert_eq!(pad.redo()?, UndoOutcome::Applied);
    assert!(pad.history().is_empty());
    assert_eq!(pad.next_undo(), Some(Change::Clearing(1)));
    Ok(())
}
