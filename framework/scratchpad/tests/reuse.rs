//! Reuse: a range of an entry's input, or of its value read back, copied
//! into the current line, with brackets where an operand is missing; the
//! copy leaves the entry as it was and increases the source version by 1;
//! a result that cannot be reused says why and changes nothing.

mod support;

use kosmo_jobs::controllable::{Gate, Release};
use kosmo_jobs::{Limits, Operation, Request, TerminalState};
use kosmo_math_kalyx::{NotConverted, convert};
use kosmo_math_model::{HoleKind, Item, MAX_ITEMS, Rejected, Snapshot, Start, TemplateKind};
use kosmo_scratchpad::{
    BackColumn, BackInput, Change, Destination, GroupId, MAX_HISTORY_ENTRIES, NotReused, Part,
    Scratchpad,
};
use kosmo_types::MonoTime;
use support::{Checked, DIVISION_BY_ZERO, EXPANDED, Jobs, SUM, answer, cases, linear, text};

#[test]
fn a_whole_input_is_reused_in_an_empty_line() -> Checked {
    cases::whole_input()
}

#[test]
fn part_of_a_result_is_reused() -> Checked {
    cases::part_of_a_result()
}

#[test]
fn a_result_fills_the_hole_of_one_over() -> Checked {
    cases::fill_one_over_a_hole()
}

#[test]
fn part_of_an_input_fills_the_hole_of_two_times() -> Checked {
    cases::fill_two_times_a_hole()
}

#[test]
fn editing_after_reuse_changes_no_entry() -> Checked {
    let (mut pad, c) = cases::two_times_a_hole()?;
    let copy = pad.entry(c).cloned().ok_or("no entry")?;
    pad.reuse(c, Part::Input, 1..4)?;
    let reused = pad.versions().source.get();

    pad.insert_char('-')?;
    pad.insert_char('1')?;
    pad.move_to_start();
    pad.delete_forward()?;
    assert_eq!(text(&pad), "*(x+1)-1");
    assert_eq!(pad.versions().source.get(), reused + 3);

    let entry = pad.entry(c).ok_or("no entry")?;
    assert_eq!(entry.input(), copy.input());
    assert_eq!(entry.versions(), copy.versions());
    assert_eq!(
        entry.outcome().and_then(|outcome| outcome.item()),
        copy.outcome().and_then(|outcome| outcome.item())
    );
    assert_eq!(entry, &copy);
    Ok(())
}

#[test]
fn reuse_increases_the_source_version_by_one() -> Checked {
    let (mut pad, b) = cases::one_over_a_hole()?;
    let before = pad.versions().source.get();
    pad.reuse(b, Part::Result, 0..3)?;
    let after = pad.versions().source.get();
    assert_eq!(after, before + 1);
    Ok(())
}

/// The reason why reusing the whole result of the entry of job `id` in the
/// line `1/` fails, after checking that it changed neither the line nor its
/// cursor and source version.
fn refused(pad: &mut Scratchpad, id: GroupId) -> Checked<NotReused> {
    pad.clear()?;
    pad.insert_text("1/")?;
    let before = pad.clone();
    let reason = pad.reuse(id, Part::Result, 0..1).err().ok_or("reused")?;
    assert_eq!(pad.can_reuse(id, Part::Result), Err(reason.clone()));
    assert_eq!(text(pad), "1/");
    assert_eq!(pad.line().cursor(), before.line().cursor());
    assert_eq!(pad.versions(), before.versions());
    assert_eq!(*pad, before);
    Ok(reason)
}

#[test]
fn results_that_cannot_be_reused_say_why_and_change_nothing() -> Checked {
    let (mut pad, failed) = cases::with_entry(Operation::Eval, "", "1/0", DIVISION_BY_ZERO)?;
    assert_eq!(refused(&mut pad, failed)?, NotReused::Error);

    // A job that waits before its end has no result yet.
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let plan = answer(SUM, pad.versions()).gate(Gate::Finished, Release::Manual);
    let waiting = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    assert_eq!(refused(&mut pad, waiting)?, NotReused::NoResultYet);

    // The first of one more submission than the history holds is evicted.
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let mut ids = Vec::new();
    for _ in 0..=MAX_HISTORY_ENTRIES {
        let plan = answer(SUM, pad.versions());
        let id = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
        assert_eq!(pad.deliver(&jobs.take(id)?).destination, Destination::Entry);
        ids.push(id);
    }
    let evicted = ids[0];
    assert_eq!(pad.entry(evicted), None);
    assert_eq!(refused(&mut pad, evicted)?, NotReused::Evicted(evicted));
    Ok(())
}

/// Submits `line` in the place of the current line; its job answers with the
/// value `value`, which is delivered.
fn submit(jobs: &mut Jobs, pad: &mut Scratchpad, line: &str, value: &str) -> Checked<GroupId> {
    pad.clear()?;
    pad.insert_text(line)?;
    let versions = pad.versions();
    let output = format!("value\t{}\t0\t0\t{value}", versions.source.get());
    let id = jobs.submit(pad, Operation::Eval, "", answer(&output, versions))?;
    assert_eq!(pad.deliver(&jobs.take(id)?).destination, Destination::Entry);
    Ok(id)
}

#[test]
fn the_last_result_and_that_of_an_older_entry_are_reused_whole() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let older = submit(&mut jobs, &mut pad, "1/3+1/6", "1/2")?;
    submit(&mut jobs, &mut pad, "x+x", "2*x")?;

    // What the line holds beside the cursor stays, and the copy is one step.
    pad.clear()?;
    pad.insert_text("1/+3")?;
    pad.move_left();
    pad.move_left();
    pad.reuse_last_result_at(MonoTime::ZERO)?;
    assert_eq!(text(&pad), "1/(2*x)+3");
    pad.undo()?;
    assert_eq!(text(&pad), "1/+3");
    pad.reuse_whole_at(older, Part::Result, MonoTime::ZERO)?;
    // The fraction is one item, which needs no brackets of its own.
    assert_eq!(text(&pad), "1/?+3");
    assert_eq!(linear(&pad)?, "1/(1/2)+3");

    // A selection gives way to it.
    pad.select_all();
    pad.reuse_last_result_at(MonoTime::ZERO)?;
    assert_eq!(text(&pad), "2*x");
    Ok(())
}

#[test]
fn a_whole_input_comes_back_with_its_templates() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    let fraction = Snapshot::read_templates("1/3+1/6", Start::Input)?;
    let fraction = fraction.ok_or("no templates")?;
    pad.insert_fragment_at(&fraction, fraction.line(), MonoTime::ZERO)?;
    let versions = pad.versions();
    let id = jobs.submit(&mut pad, Operation::Eval, "", answer(SUM, versions))?;

    pad.clear()?;
    pad.insert_text("2*")?;
    pad.reuse_whole_at(id, Part::Input, MonoTime::ZERO)?;
    assert_eq!(linear(&pad)?, "2*(1/3+1/6)");
    let templates = pad.line().items().iter();
    let fractions = templates
        .filter(|item| matches!(item, Item::Template(_, kind) if *kind == TemplateKind::Fraction));
    assert_eq!(fractions.count(), 2);
    pad.undo()?;
    assert_eq!(text(&pad), "2*");
    Ok(())
}

/// The reason why the whole result of the group `id` is not reused, or that
/// of the last entry, after checking that the refusal changed nothing.
fn refused_whole(pad: &mut Scratchpad, id: Option<GroupId>) -> Checked<NotReused> {
    let before = pad.clone();
    let expected = id.map(|id| pad.can_reuse(id, Part::Result));
    let refusal = match id {
        Some(id) => pad.reuse_whole_at(id, Part::Result, MonoTime::ZERO),
        None => pad.reuse_last_result_at(MonoTime::ZERO),
    };
    assert_eq!(*pad, before);
    // Whoever asks first, such as a menu, is told the same.
    assert!(expected.is_none_or(|expected| expected == refusal));
    Ok(refusal.err().ok_or("reused")?)
}

#[test]
fn an_entry_that_is_not_there_says_what_became_of_it() -> Checked {
    let mut jobs = Jobs::new()?;
    let pad = Scratchpad::new().with_history_capacity(3);
    let mut pad = pad.ok_or("no capacity")?;
    assert_eq!(refused_whole(&mut pad, None)?, NotReused::NotFound(None));
    let first = submit(&mut jobs, &mut pad, "1", "1")?;

    // A back-computation uses the identity after it.
    pad.ask(first, BackColumn::Approximate, 6)?;
    let lines = pad.entry(first).ok_or("no entry")?.lines().clone();
    let input = |_: &_, _, _| BackInput::Submit {
        request: Request::new(Operation::Eval, "", "1"),
        lines: lines.clone(),
    };
    let back = pad.next_back_computation(jobs.session, 0, input);
    let back = pad.accept_back(jobs.hand(back.ok_or("no back-computation")?))?;
    assert_eq!(
        refused_whole(&mut pad, Some(back))?,
        NotReused::NotFound(Some(back))
    );

    // Two more fit beside the first, and the third pushes it out.
    let second = submit(&mut jobs, &mut pad, "2", "2")?;
    let third = submit(&mut jobs, &mut pad, "3", "3")?;
    let fourth = submit(&mut jobs, &mut pad, "4", "4")?;
    assert_eq!(
        refused_whole(&mut pad, Some(first))?,
        NotReused::Evicted(first)
    );

    // Deleted ones say so, while they can come back.
    assert!(pad.delete_entry(third));
    assert_eq!(
        refused_whole(&mut pad, Some(third))?,
        NotReused::Deleted(third)
    );
    assert_eq!(pad.clear_history(), 2);
    assert_eq!(refused_whole(&mut pad, None)?, NotReused::NotFound(None));
    for id in [second, third, fourth] {
        assert_eq!(refused_whole(&mut pad, Some(id))?, NotReused::Deleted(id));
    }
    // The next entry takes the place of the second, and so the identity of the
    // back-computation is an old one too.
    let fifth = submit(&mut jobs, &mut pad, "5", "5")?;
    for id in [first, back, second] {
        assert_eq!(refused_whole(&mut pad, Some(id))?, NotReused::Evicted(id));
    }

    // No submission has the next identity yet.
    let prepared = pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let next = jobs.hand(prepared.group)?;
    assert!(next > fifth);
    assert_eq!(
        refused_whole(&mut pad, Some(next))?,
        NotReused::NotFound(Some(next))
    );
    Ok(())
}

#[test]
fn a_cancelled_entry_has_no_value_to_reuse() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let plan = answer(SUM, pad.versions()).gate(Gate::Finished, Release::Manual);
    let id = jobs.submit(&mut pad, Operation::Eval, "", plan)?;
    assert_eq!(refused_whole(&mut pad, None)?, NotReused::NoResultYet);
    jobs.layer.cancel(id.first());
    jobs.release(0);
    assert_eq!(pad.deliver(&jobs.take(id)?).destination, Destination::Entry);
    let cancelled = NotReused::NoLine(TerminalState::Cancelled);
    assert_eq!(refused_whole(&mut pad, Some(id))?, cancelled);
    Ok(())
}

#[test]
fn a_fragment_need_not_be_an_operand() -> Checked {
    let (mut pad, c) = cases::with_entry(Operation::Expand, "x", "(x+1)^2", EXPANDED)?;
    pad.insert_text("1/")?;
    pad.reuse(c, Part::Result, 0..3)?;
    assert_eq!(text(&pad), "1/(1 +)");
    let Err(NotConverted::Incomplete(holes)) = convert(&pad.line().snapshot()) else {
        return Err("the line was converted".into());
    };
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].kind, HoleKind::MissingOperand);
    Ok(())
}

#[test]
fn the_longest_input_comes_back_in_place_of_a_line_as_long() -> Checked {
    let (mut jobs, mut pad) = (Jobs::new()?, Scratchpad::new());
    let longest = "1".repeat(MAX_ITEMS);
    let id = submit(&mut jobs, &mut pad, &longest, "1")?;
    // The items of the slots of a template count too.
    pad.clear()?;
    pad.type_char_at('/', MonoTime::ZERO)?;
    pad.insert_text(&"2".repeat(MAX_ITEMS - 1))?;
    assert!(matches!(pad.line().items(), [Item::Template(..)]));
    let full = pad.clone();
    assert_eq!(
        pad.can_reuse(id, Part::Input),
        Err(NotReused::Rejected(Rejected::TooManyItems))
    );
    assert_eq!(pad.line(), full.line());
    pad.recall_at(id, MonoTime::ZERO)?;
    assert_eq!(linear(&pad)?, longest);
    pad.undo()?;
    assert_eq!(pad.line().state(), full.line().state());
    Ok(())
}

#[test]
fn an_input_that_the_line_has_already_comes_back_as_a_step_too() -> Checked {
    let (mut jobs, mut pad) = (Jobs::new()?, Scratchpad::new());
    let older = submit(&mut jobs, &mut pad, "y", "y")?;
    let id = submit(&mut jobs, &mut pad, "x", "x")?;
    assert!(pad.delete_entry(older));
    pad.undo()?;
    pad.move_left();
    let (state, version) = (pad.line().state(), pad.versions().source);
    assert_eq!(pad.next_undo_step(), None);
    assert_eq!(pad.next_redo(), Some(Change::Deletion(older)));
    let step = pad.recall_at(id, MonoTime::ZERO)?;
    // The line stays, so its version does, and the cursor is behind it. The step is
    // a change all the same, after which nothing is redone.
    assert_eq!(
        (linear(&pad)?, pad.versions().source),
        ("x".into(), version)
    );
    assert_eq!(pad.line().cursor().index, 1);
    assert_eq!((pad.next_undo_step(), pad.next_redo()), (Some(step), None));
    let next = pad.recall_at(id, MonoTime::ZERO)?;
    assert!(next > step);
    pad.undo()?;
    pad.undo()?;
    assert_eq!(
        (pad.line().state(), pad.versions().source),
        (state, version)
    );
    assert_eq!(pad.next_redo_step(), Some(step));
    Ok(())
}

#[test]
fn a_recalled_input_replaces_the_line_and_undo_brings_back_its_cursor() -> Checked {
    let (mut jobs, mut pad) = (Jobs::new()?, Scratchpad::new());
    let id = submit(&mut jobs, &mut pad, "1/2+x", "1/2 + x")?;
    let submitted = linear(&pad)?;
    assert_eq!(pad.can_reuse(id, Part::Input), Ok(()));
    assert_eq!(pad.can_reuse(id, Part::Result), Ok(()));
    pad.select_all();
    pad.insert_text("3*y")?;
    pad.move_left();
    pad.extend_left();
    let (state, version) = (pad.line().state(), pad.versions().source.get());
    let steps = pad.undo_len();

    let step = pad.recall_at(id, MonoTime::ZERO)?;
    assert_eq!(linear(&pad)?, submitted);
    assert!(pad.line().selection().is_none());
    assert_eq!(pad.line().cursor().index, pad.line().items().len());
    assert_eq!(pad.versions().source.get(), version + 1);
    assert_eq!(pad.next_undo_step(), Some(step));
    assert_eq!(pad.undo_len(), steps + 1);
    // What is typed next, however soon, is a step of its own.
    pad.insert_char_at('1', MonoTime::ZERO)?;
    assert_eq!(pad.undo_len(), steps + 2);
    pad.undo()?;

    pad.undo()?;
    assert_eq!(pad.line().state(), state);
    assert_eq!(pad.next_redo_step(), Some(step));
    assert_ne!(pad.next_undo_step(), Some(step));
    pad.redo()?;
    assert_eq!(linear(&pad)?, submitted);
    assert_eq!(pad.next_undo_step(), Some(step));

    // An entry that is gone changes nothing.
    assert!(pad.delete_entry(id));
    let before = pad.clone();
    assert_eq!(
        pad.recall_at(id, MonoTime::ZERO),
        Err(NotReused::Deleted(id))
    );
    assert_eq!(pad.line(), before.line());
    assert_eq!(pad.undo_len(), before.undo_len());
    Ok(())
}
