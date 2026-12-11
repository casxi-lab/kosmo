//! Local undo and redo integration in `Scratchpad`: monotonic source
//! versions, commit boundaries on accepted submissions, stale-result
//! rejection for jobs submitted before an undo (both early and late
//! arrival), and strict isolation between separate Scratchpad instances.

mod support;

use kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_jobs::{JobId, Limits, Operation, Rejected as JobRefusal};
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_scratchpad::{Destination, NotAccepted, NotPrepared, Part, Scratchpad, UndoOutcome};
use kosmo_types::MonoTime;
use kosmo_ui::{ResultSlot, Shown, Tagged};
use support::{Checked, Jobs, report, text, value_of};

fn ms(n: u64) -> MonoTime {
    MonoTime::from_nanos(n * 1_000_000)
}

fn value_line(source_version: u64, value: &str) -> String {
    format!("value\t{source_version}\t0\t0\t{value}")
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

type StaleJobFixture = (Jobs, Scratchpad, ResultSlot<String, JobId>, [JobId; 2]);

/// Sets up a Scratchpad with:
/// - Job 1 submitted on `"1+2"` at source version `v1`, held at `Gate::Finished`.
/// - Further edit `"+3"` (version `v2`), then `undo()` back to the exact same
///   text `"1+2"` at strictly newer source version `v3 > v1`.
/// - Job 2 submitted on `"1+2"` at version `v3`, also held at `Gate::Finished`.
fn setup_job_before_and_after_undo() -> Checked<StaleJobFixture> {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let slot: ResultSlot<String, kosmo_jobs::JobId> = ResultSlot::new();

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
    let (_sub, pending_refused) =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    assert_eq!(
        pad.accept(pending_refused, Err(JobRefusal::Full { live: 16 })),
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
    let (_sub2, pending_dup) =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    assert!(matches!(
        pad.accept(pending_dup, Ok(job_id)),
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
