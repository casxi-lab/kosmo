use kosmo_jobs::controllable::{Gate, Plan, Release};
use kosmo_jobs::{
    JobState, Limits, Operation, OutcomeKind, Rejected as Refusal, Request, StopReason,
    TerminalState,
};
use kosmo_math_kalyx::NotConverted;
use kosmo_math_model::display::{Content, ErrorKind};
use kosmo_math_model::version::{ContextVersion, Judgement, SettingsVersion};
use kosmo_math_model::{
    Completeness, EditBuffer, Fragment, HoleKind, InvalidKind, Item, MAX_ITEMS, Place, Rejected,
};
use kosmo_ui::{ResultSlot, Shown, Tagged};

use super::*;
use crate::history::{Column, Outcome};
use crate::test_jobs::{Checked, Jobs, report, value};

#[test]
fn a_new_scratchpad_is_empty_at_version_zero() {
    let pad = Scratchpad::new();
    assert_eq!(pad.line(), &EditBuffer::new());
    assert_eq!(pad.versions(), Versions::default());
    assert_eq!(pad.latest(), None);
    assert!(pad.history().is_empty());
    assert_eq!(pad.discarded(), 0);
    assert_eq!(MAX_HISTORY_ENTRIES, 32);
    assert_eq!(Scratchpad::new().with_history_capacity(0), None);
    // A new one keeps at most 4 MiB.
    assert_eq!(pad, Scratchpad::new().with_history_byte_limit(4_194_304));

    let built = Scratchpad::with_versions(ContextVersion::new(2), SettingsVersion::new(3));
    assert_eq!(built.versions().source.get(), 0);
    assert_eq!(built.versions().context.get(), 2);
    assert_eq!(built.versions().settings.get(), 3);
    assert!(built.history().is_empty());
}

#[test]
fn editing_operations_reach_the_current_line_as_they_are() -> Checked {
    type Edit = fn(&mut Scratchpad) -> Result<(), Rejected>;
    type Same = fn(&mut EditBuffer) -> Result<(), Rejected>;
    let edits: [(Edit, Same); 14] = [
        (
            |pad| pad.insert_text("2*x+1"),
            |line| line.insert_text("2*x+1"),
        ),
        (|pad| pad.insert_char('0'), |line| line.insert_char('0')),
        (|pad| pad.insert_char('#'), |line| line.insert_char('#')),
        (
            |pad| {
                pad.move_left();
                Ok(())
            },
            |line| {
                line.move_left();
                Ok(())
            },
        ),
        (
            |pad| {
                pad.extend_left();
                Ok(())
            },
            |line| {
                line.extend_left();
                Ok(())
            },
        ),
        (|pad| pad.delete_backward(), |line| line.delete_backward()),
        (
            |pad| {
                pad.move_to_start();
                Ok(())
            },
            |line| {
                line.move_to_start();
                Ok(())
            },
        ),
        (|pad| pad.delete_forward(), |line| line.delete_forward()),
        (
            |pad| {
                pad.extend_right();
                Ok(())
            },
            |line| {
                line.extend_right();
                Ok(())
            },
        ),
        (
            |pad| {
                pad.move_right();
                Ok(())
            },
            |line| {
                line.move_right();
                Ok(())
            },
        ),
        (
            |pad| {
                pad.move_to_end();
                Ok(())
            },
            |line| {
                line.move_to_end();
                Ok(())
            },
        ),
        (
            |pad| {
                pad.select_all();
                Ok(())
            },
            |line| {
                line.select_all();
                Ok(())
            },
        ),
        (|pad| pad.clear(), |line| line.clear()),
        (|pad| pad.clear(), |line| line.clear()),
    ];
    let mut pad = Scratchpad::new();
    let mut line = EditBuffer::new();
    for (edit, same) in edits {
        assert_eq!(edit(&mut pad), same(&mut line));
        assert_eq!(pad.line(), &line);
        assert_eq!(pad.versions().source, line.version());
    }
    // Five edits changed the items: the text, the character, the two
    // deletions and the first clearing.
    assert_eq!(pad.versions().source.get(), 5);
    Ok(())
}

#[test]
fn going_to_a_hole_or_a_position_ends_the_undo_group_only_when_the_cursor_moves() -> Checked {
    let typed = |text| -> Checked<Scratchpad> {
        let mut pad = Scratchpad::new();
        pad.insert_text_at(text, MonoTime::ZERO)?;
        pad.insert_char_at('+', MonoTime::ZERO)?;
        Ok(pad)
    };
    // Of the holes of `1+*2+`, that at the cursor is no goal.
    let mut pad = typed("1+*2")?;
    assert!(!pad.move_to_next_hole(Start::Input));
    assert!(pad.is_undo_group_open());
    assert!(pad.move_to_previous_hole(Start::Input));
    assert!(!pad.is_undo_group_open());
    assert_eq!(pad.line().cursor().index, 2);
    assert!(pad.move_to_next_hole(Start::Input));
    let end = pad.line().cursor();
    assert_eq!(end.index, 5);
    // A comparison is missing in a condition only.
    let mut pad = Scratchpad::new();
    pad.insert_char_at('x', MonoTime::ZERO)?;
    pad.move_to_start();
    assert!(!pad.move_to_next_hole(Start::Input));
    assert!(pad.move_to_next_hole(Start::Condition));
    assert_eq!(pad.line().cursor().index, 1);

    let mut pad = typed("1+*2")?;
    assert!(pad.move_to(end) && pad.is_undo_group_open());
    assert!(!pad.move_to(Position { index: 6, ..end }) && pad.is_undo_group_open());
    assert!(pad.move_to(Position { index: 1, ..end }) && !pad.is_undo_group_open());
    assert_eq!(pad.line().cursor().index, 1);

    // The cursor is at the only hole already.
    let mut pad = typed("1")?;
    assert!(pad.move_to_first_hole(Start::Input));
    assert!(pad.is_undo_group_open());
    assert_eq!(pad.line().cursor().index, 2);

    let mut pad = typed("1+*2")?;
    assert!(pad.is_undo_group_open());
    assert!(pad.move_to_first_hole(Start::Input));
    assert!(!pad.is_undo_group_open());
    assert_eq!(pad.line().cursor().index, 2);

    // Without a hole nothing changes.
    let mut pad = Scratchpad::new();
    pad.insert_char_at('1', MonoTime::ZERO)?;
    assert!(!pad.move_to_first_hole(Start::Input));
    assert!(pad.is_undo_group_open());
    assert_eq!(pad.line().cursor().index, 1);
    Ok(())
}

#[test]
fn typing_a_template_and_leaving_its_slot_are_steps_of_their_own() -> Checked {
    let mut pad = Scratchpad::new();
    // Every character follows within the window of a group. The number of steps
    // after each of them, and where the cursor is:
    for (c, steps, path) in [
        ('(', 1, "1"),
        ('1', 1, "2"),
        ('2', 1, "3"),
        ('/', 2, "1.denominator.0"),
        ('3', 3, "1.denominator.1"),
        ('4', 3, "1.denominator.2"),
        (')', 4, "3"),
        ('^', 5, "3.exponent.0"),
        ('2', 6, "3.exponent.1"),
    ] {
        pad.type_char_at(c, MonoTime::ZERO)?;
        assert_eq!(pad.undo_len(), steps, "{c}");
        assert_eq!(pad.line().cursor_path(), path, "{c}");
    }
    let full = pad.line().state();
    for path in [
        "3.exponent.0",
        "3",
        "1.denominator.2",
        "1.denominator.0",
        "3",
    ] {
        assert_eq!(pad.undo()?, UndoOutcome::Applied);
        assert_eq!(pad.line().cursor_path(), path);
    }
    assert_eq!(pad.undo()?, UndoOutcome::Applied);
    assert!(pad.line().items().is_empty());
    while pad.redo()? == UndoOutcome::Applied {}
    assert_eq!(pad.line().state(), full);
    // The other way of adding a character keeps the slash as one.
    pad.clear()?;
    pad.insert_char_at('/', MonoTime::ZERO)?;
    assert_eq!(pad.line().items(), [Item::Char('/')]);
    Ok(())
}

#[test]
fn a_function_is_typed_in_two_steps() -> Checked {
    let mut pad = Scratchpad::new();
    // Every character follows within the window of a group. The number of steps
    // after each of them, and where the cursor is:
    for (c, steps, path) in [
        ('2', 1, "1"),
        ('*', 1, "2"),
        ('a', 1, "3"),
        ('b', 1, "4"),
        ('s', 1, "5"),
        // The bracket goes with the name, and the template is another step.
        ('(', 2, "2.content.0"),
        ('x', 3, "2.content.1"),
        ('y', 3, "2.content.2"),
        // This only moves the cursor.
        (')', 3, "3"),
        ('+', 4, "4"),
    ] {
        let version = pad.versions().source.get();
        pad.type_char_at(c, MonoTime::ZERO)?;
        assert_eq!(pad.undo_len(), steps, "{c}");
        assert_eq!(pad.line().cursor_path(), path, "{c}");
        let edits = match c {
            '(' => 2,
            ')' => 0,
            _ => 1,
        };
        assert_eq!(pad.versions().source.get(), version + edits, "{c}");
    }
    let full = pad.line().state();
    let characters = |pad: &Scratchpad| -> String {
        let items = pad.line().items().iter();
        items
            .map(|item| match *item {
                Item::Char(c) => c,
                _ => '#',
            })
            .collect()
    };
    for (text, path) in [("2*#", "3"), ("2*#", "2.content.0"), ("2*abs(", "6")] {
        assert_eq!(pad.undo()?, UndoOutcome::Applied);
        assert_eq!(characters(&pad), text);
        assert_eq!(pad.line().cursor_path(), path);
    }
    while pad.redo()? == UndoOutcome::Applied {}
    assert_eq!(pad.line().state(), full);

    // The characters stay what they are when they are completed as such.
    for _ in 0..3 {
        pad.undo()?;
    }
    for c in ['4', ')'] {
        pad.type_char_at(c, MonoTime::ZERO)?;
    }
    assert_eq!(characters(&pad), "2*abs(4)");
    assert_eq!(pad.line().completeness(), Completeness::Complete);
    // The bracket that is typed again makes the template.
    for _ in 0..3 {
        pad.delete_backward_at(MonoTime::ZERO)?;
    }
    pad.type_char_at('(', MonoTime::ZERO)?;
    assert_eq!(pad.line().cursor_path(), "2.content.0");

    // What is inserted as characters, as the terminal does, stays so.
    pad.clear()?;
    for c in "abs(".chars() {
        pad.insert_char_at(c, MonoTime::ZERO)?;
    }
    assert_eq!(characters(&pad), "abs(");
    Ok(())
}

#[test]
fn taking_a_template_apart_is_a_step_of_its_own() -> Checked {
    let fraction = Snapshot::read_templates("1/23", Start::Input)?.ok_or("no formula")?;
    let mut pad = Scratchpad::new();
    pad.insert_fragment_at(&fraction, fraction.line(), MonoTime::ZERO)?;
    pad.insert_char_at('x', MonoTime::ZERO)?;
    // Every edit follows within the window of a group. The number of steps
    // after each of them, and whether the content changed:
    let mut states = vec![pad.line().state()];
    for (steps, changes) in [
        // `x` goes.
        (3, true),
        // The cursor goes into the denominator, which ends the group.
        (3, false),
        // `3` and `2` go in one step.
        (4, true),
        (4, true),
        // The fraction goes, and then `1`, each in a step of its own.
        (5, true),
        (6, true),
    ] {
        let version = pad.versions().source;
        pad.delete_backward_at(MonoTime::ZERO)?;
        assert_eq!(pad.undo_len(), steps);
        assert_eq!(pad.versions().source != version, changes);
        states.push(pad.line().state());
    }
    assert!(pad.line().items().is_empty());
    // Undo stops where each of the steps began.
    for index in [5, 4, 2, 0] {
        assert_eq!(pad.undo()?, UndoOutcome::Applied);
        assert_eq!(pad.line().state(), states[index]);
    }
    for index in [1, 4, 5, 6] {
        assert_eq!(pad.redo()?, UndoOutcome::Applied);
        assert_eq!(pad.line().state(), states[index]);
    }
    Ok(())
}

#[test]
fn an_edit_that_changes_nothing_does_not_end_the_undo_group() -> Checked {
    let mut pad = Scratchpad::new();
    pad.insert_char_at('1', MonoTime::ZERO)?;
    // There is nothing behind the cursor to delete.
    pad.delete_forward_at(MonoTime::ZERO)?;
    assert!(pad.is_undo_group_open());
    pad.insert_char_at('2', MonoTime::ZERO)?;
    assert_eq!(pad.undo_len(), 1);
    Ok(())
}

#[test]
fn a_full_line_keeps_the_steps_that_the_byte_limit_leaves() -> Checked {
    let mut pad = Scratchpad::new();
    let half = "1".repeat(MAX_ITEMS / 2);
    pad.insert_text(&half)?;
    pad.insert_text(&half)?;
    assert_eq!(pad.line().items().len(), MAX_ITEMS);
    // A state of the full line counts 64 bytes and 16 for each of its items.
    let state = 64 + 16 * MAX_ITEMS;
    assert_eq!(pad.line().state().bytes(), state);
    for turn in 0..40 {
        // Replaces the last character.
        pad.extend_left();
        pad.insert_char(if turn % 2 == 0 { '2' } else { '3' })?;
    }
    assert_eq!(pad.undo_len(), DEFAULT_UNDO_BYTES / (2 * state));
    assert_eq!(pad.undo_len(), 31);
    assert_eq!(pad.undo.bytes(), 31 * 2 * state);
    // A limit of the number of steps keeps that of the bytes beside it.
    let mut pad = Scratchpad::new().with_undo_capacity(50).ok_or("no limit")?;
    pad.insert_text(&half)?;
    pad.insert_text(&half)?;
    for _ in 0..40 {
        pad.extend_left();
        pad.insert_char('2')?;
        pad.extend_left();
        pad.insert_char('3')?;
    }
    assert_eq!((pad.undo_capacity(), pad.undo_len()), (50, 31));
    Ok(())
}

#[test]
fn preparing_changes_neither_the_line_nor_its_version() -> Checked {
    let jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    pad.move_left();
    pad.extend_left();
    let before = pad.clone();
    for _ in 0..2 {
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
        assert_eq!(pad, before);
    }
    Ok(())
}

#[test]
fn a_prepared_job_carries_the_line_its_versions_limits_and_time_limit() -> Checked {
    let jobs = Jobs::new()?;
    let mut pad = Scratchpad::with_versions(ContextVersion::new(0), SettingsVersion::new(4));
    pad.insert_text(".5*x^2")?;
    let mut limits = Limits::new();
    limits.max_work = 1_000;
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Diff, "x", limits, Some(25))?;

    let jobs_of_group = group.into_jobs();
    let [job] = jobs_of_group.as_slice() else {
        return Err("not one job".into());
    };
    assert_eq!(job.session(), jobs.session);
    assert_eq!(job.versions(), pad.versions());
    assert_eq!(job.limits(), limits);
    assert_eq!(job.time_limit(), Some(25));
    let [request] = job.requests() else {
        return Err("not one request".into());
    };
    assert_eq!(request.operation(), Operation::Diff);
    assert_eq!(request.variable(), "x");
    assert_eq!(request.input(), "0.5*x^2");

    assert_eq!(pending.input(), &pad.line().snapshot());
    assert_eq!(pending.versions(), pad.versions());
    assert_eq!(pending.versions().settings.get(), 4);
    assert_eq!(pending.operation(), Operation::Diff);
    assert_eq!(pending.variable(), "x");

    let untimed = pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let untimed = untimed.group.into_jobs();
    assert_eq!(untimed[0].time_limit(), None);
    assert_eq!(untimed[0].limits(), Limits::new());
    Ok(())
}

#[test]
fn lines_that_are_not_complete_give_their_holes_or_invalid_part() -> Checked {
    let jobs = Jobs::new()?;
    let prepare = |pad: &Scratchpad| {
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)
            .map(|_| ())
    };
    let mut pad = Scratchpad::new();
    let reason = prepare(&pad).err().ok_or("an empty line was prepared")?;
    assert_eq!(
        reason.to_string(),
        "the line is incomplete: it has a hole at position 0"
    );
    let NotPrepared::NotConverted(NotConverted::Incomplete(holes)) = reason else {
        return Err("an empty line gave another reason".into());
    };
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].kind, HoleKind::EmptyLine);

    pad.insert_text("1/")?;
    let Err(NotPrepared::NotConverted(NotConverted::Incomplete(holes))) = prepare(&pad) else {
        return Err("an incomplete line was prepared".into());
    };
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].kind, HoleKind::MissingOperand);
    assert_eq!(holes[0].position.index, 2);

    pad.clear()?;
    pad.insert_text("1)")?;
    let Err(NotPrepared::NotConverted(NotConverted::Invalid(invalid))) = prepare(&pad) else {
        return Err("an invalid line was prepared".into());
    };
    assert_eq!(invalid.kind, InvalidKind::SurplusRightBracket);
    assert!(matches!(
        pad.line().completeness(),
        Completeness::Invalid(_)
    ));
    Ok(())
}

#[test]
fn a_variable_longer_than_its_bound_is_not_prepared() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("x^2")?;
    let before = pad.clone();
    let prepare = |pad: &Scratchpad, variable: &str| {
        pad.prepare(jobs.session, Operation::Diff, variable, Limits::new(), None)
            .map(|_| ())
    };
    assert_eq!(MAX_VARIABLE_BYTES, 4096);
    // The bound is documented as that of one insertion into the line.
    assert_eq!(MAX_VARIABLE_BYTES, kosmo_math_model::MAX_INSERT_BYTES);

    // The bound counts bytes: two-byte characters reach it at half as many.
    let longer = "x".repeat(MAX_VARIABLE_BYTES + 1);
    let wide = "\u{e9}".repeat(MAX_VARIABLE_BYTES / 2 + 1);
    for (variable, bytes) in [(longer.as_str(), 4097), (wide.as_str(), 4098)] {
        let reason = prepare(&pad, variable)
            .err()
            .ok_or("a long variable was prepared")?;
        assert_eq!(reason, NotPrepared::VariableTooLong { bytes });
        assert_eq!(pad, before);
    }
    // The line is checked before the variable: an empty, incomplete or
    // invalid line gives the reason it gives with any variable, and only a
    // complete line, as above, gives the variable's reason.
    for text in ["", "1/", "1)"] {
        let mut line = Scratchpad::new();
        if !text.is_empty() {
            line.insert_text(text)?;
        }
        let reason = prepare(&line, &longer)
            .err()
            .ok_or("a line that is not complete was prepared")?;
        assert!(matches!(reason, NotPrepared::NotConverted(_)));
        assert_eq!(prepare(&line, "x").err(), Some(reason));
    }
    assert_eq!(
        NotPrepared::VariableTooLong { bytes: 4097 }.to_string(),
        "the variable has 4097 bytes; a variable holds at most 4096 bytes"
    );

    // A variable of exactly the bound is submitted and kept in its entry.
    let longest = "x".repeat(MAX_VARIABLE_BYTES);
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Diff, &longest, Limits::new(), None)?;
    let id = pad.accept(pending, jobs.hand(group))?;
    let entry = pad.entry(id).ok_or("no entry")?;
    assert_eq!(entry.variable().len(), MAX_VARIABLE_BYTES);
    Ok(())
}

#[test]
fn an_accepted_submission_becomes_the_latest_and_appends_its_entry() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("x^2")?;
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Diff, "x", Limits::new(), None)?;
    let id = pad.accept(pending.clone(), jobs.hand(group))?;

    assert_eq!(pad.latest(), Some(id));
    let [entry] = pad.history() else {
        return Err("not one entry".into());
    };
    assert_eq!(pad.entry(id), Some(entry));
    assert_eq!(entry.id(), id);
    assert_eq!(entry.input(), pending.input());
    assert_eq!(entry.versions(), pending.versions());
    assert_eq!(entry.operation(), Operation::Diff);
    assert_eq!(entry.variable(), "x");
    assert_eq!(entry.outcome(), None);
    // Accepting does not change the line either.
    assert_eq!(pad.line().snapshot(), *pending.input());
    Ok(())
}

#[test]
fn a_refused_submission_changes_nothing() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1")?;
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    pad.accept(pending, jobs.hand(group))?;
    let before = pad.clone();

    for refusal in [Refusal::Full { live: 8 }, Refusal::Exhausted] {
        let Prepared { pending, .. } =
            pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
        assert_eq!(
            pad.accept(pending, Err(refusal)),
            Err(NotAccepted::Refused(refusal))
        );
        assert_eq!(pad, before);
    }
    Ok(())
}

#[test]
fn an_identity_that_does_not_come_after_the_latest_is_not_accepted() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1")?;
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let first = jobs.hand(group.clone())?;
    let second = jobs.hand(group)?;
    pad.accept(pending.clone(), Ok(second))?;
    let before = pad.clone();

    for id in [second, first] {
        assert_eq!(
            pad.accept(pending.clone(), Ok(id)),
            Err(NotAccepted::NotAfterLatest { id, latest: second })
        );
        assert_eq!(pad, before);
    }
    Ok(())
}

#[test]
fn a_result_goes_into_its_own_entry_whatever_its_judgement() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let versions = pad.versions();
    let plan = |versions| value(versions, "1/2").gate(Gate::Finished, Release::Manual);
    let first = jobs.submit(&mut pad, plan(versions))?;
    // The same line again: the same versions, a later submission.
    let second = jobs.submit(&mut pad, plan(versions))?;

    jobs.layer.controllable().release(0, Gate::Finished);
    let delivery = pad.deliver(&jobs.wait(first)?);
    assert_eq!(delivery.judgement, Judgement::Superseded);
    assert_eq!(delivery.destination, Destination::Entry);
    jobs.layer.controllable().release(1, Gate::Finished);
    let delivery = pad.deliver(&jobs.wait(second)?);
    assert_eq!(delivery.judgement, Judgement::Current);
    assert_eq!(delivery.destination, Destination::Entry);

    for id in [first, second] {
        let item = pad
            .entry(id)
            .and_then(Entry::outcome)
            .and_then(Outcome::item)
            .ok_or("no item")?;
        assert_eq!(item.content, Content::Value("1/2".to_string()));
        assert_eq!(item.versions, versions);
    }
    assert_eq!(pad.discarded(), 0);
    Ok(())
}

/// Changes one component of the versions of a Scratchpad.
type Change = fn(&mut Scratchpad) -> Result<(), Rejected>;

/// A change of each component: an edit, and for the context and the
/// settings, which no operation changes yet, the version itself.
const CHANGES: [(&str, Change); 3] = [
    ("source", |pad| pad.insert_char('0')),
    ("context", |pad| {
        pad.context = ContextVersion::new(1);
        Ok(())
    }),
    ("settings", |pad| {
        pad.settings = SettingsVersion::new(1);
        Ok(())
    }),
];

/// A Scratchpad whose line was submitted as a pair, with its job layer and
/// the terminal states of the approximate and of the exact job, not
/// delivered yet.
fn ended_pair() -> Checked<(Scratchpad, [Terminal; 2])> {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let versions = pad.versions();
    let limits = Limits::new();
    let prepared = pad.prepare(jobs.session, Operation::Eval, "", limits, None)?;
    let pair = prepared.with_approximate(Request::new(Operation::Eval, "", "0.5"));
    jobs.layer.controllable().plan(0, value(versions, "0.5"));
    jobs.layer.controllable().plan(1, value(versions, "1/2"));
    let submitted = pair.group.submit(&mut jobs.layer)?;
    pad.accept(pair.pending, Ok(submitted.group))?;
    let [approximate, exact] = submitted.jobs.as_slice() else {
        return Err("not a pair".into());
    };
    let mut take = |job| jobs.layer.wait(job).ok_or("no terminal state");
    Ok((pad, [take(*approximate)?, take(*exact)?]))
}

/// How many columns of the only entry of `pad` have ended.
fn ended(pad: &Scratchpad) -> usize {
    let columns = |entry: &Entry| [entry.exact().clone(), entry.approximate().clone()];
    let columns = pad.history().iter().flat_map(columns);
    columns.filter(|column| column.outcome().is_some()).count()
}

/// Delivers `terminal`, and what the entry then shows to `slot`.
fn deliver_to(
    slot: &mut ResultSlot<usize, GroupId>,
    pad: &mut Scratchpad,
    terminal: &Terminal,
) -> Checked<Delivery> {
    let delivery = pad.deliver(terminal);
    let result = Tagged {
        value: ended(pad),
        versions: terminal.versions(),
        submission: delivery.entry.ok_or("no entry")?,
    };
    let delivered = slot.deliver(result, pad.versions(), pad.latest().as_ref());
    assert_eq!(delivered.judgement, delivery.judgement);
    Ok(delivery)
}

#[test]
fn a_pair_that_arrives_before_a_version_changes_is_current_until_then() -> Checked {
    for (component, change) in CHANGES {
        let (mut pad, terminals) = ended_pair()?;
        let mut slot = ResultSlot::new();
        for (k, terminal) in (1..).zip(&terminals) {
            let delivery = deliver_to(&mut slot, &mut pad, terminal)?;
            assert_eq!(delivery.judgement, Judgement::Current, "{component}");
            let shown = slot.shown(pad.versions(), pad.latest().as_ref());
            assert_eq!(shown, Shown::Current(&k), "{component}");
        }
        change(&mut pad)?;
        let shown = slot.shown(pad.versions(), pad.latest().as_ref());
        assert_eq!(shown, Shown::Stale(&2), "{component}");
    }
    Ok(())
}

#[test]
fn a_pair_that_arrives_after_a_version_changed_goes_into_its_entry_only() -> Checked {
    for (component, change) in CHANGES {
        let (mut pad, terminals) = ended_pair()?;
        let mut slot = ResultSlot::new();
        change(&mut pad)?;
        for terminal in &terminals {
            let delivery = deliver_to(&mut slot, &mut pad, terminal)?;
            assert_eq!(delivery.judgement, Judgement::Stale, "{component}");
            assert_eq!(delivery.destination, Destination::Entry, "{component}");
        }
        assert_eq!(ended(&pad), 2, "{component}");
        assert_eq!(slot, ResultSlot::new(), "{component}");
    }
    Ok(())
}

#[test]
fn a_second_delivery_of_a_terminal_state_leaves_the_entry_as_it_was() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/3+1/6")?;
    let versions = pad.versions();
    let id = jobs.submit(&mut pad, value(versions, "1/2"))?;
    let terminal = jobs.wait(id)?;
    assert_eq!(pad.deliver(&terminal).destination, Destination::Entry);
    let before = pad.clone();

    let delivery = pad.deliver(&terminal);
    assert_eq!(delivery.destination, Destination::AlreadyFinished);
    assert_eq!(delivery.judgement, Judgement::Current);
    assert_eq!(delivery.entry, Some(id));
    assert_eq!(pad, before);
    // The group has no approximate job, so nothing of it is pending.
    let entry = pad.entry(id).ok_or("no entry")?;
    assert_eq!(entry.approximate(), &Column::Absent);
    assert!(!entry.is_pending());
    Ok(())
}

#[test]
fn a_terminal_state_without_an_entry_counts_toward_the_discard_count() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("2")?;
    let versions = pad.versions();
    // A job that reached the job layer but was never accepted here.
    let Prepared { group, .. } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    jobs.layer.controllable().plan(0, value(versions, "2"));
    let stranger = jobs.hand(group)?;
    let before = pad.clone();

    let delivery = pad.deliver(&jobs.wait(stranger)?);
    assert_eq!(delivery.destination, Destination::Discarded);
    assert_eq!(delivery.entry, None);
    assert_eq!(delivery.judgement, Judgement::Superseded);
    assert_eq!(pad.discarded(), 1);
    assert_eq!(pad.history(), before.history());
    assert_eq!(pad.latest(), None);
    Ok(())
}

#[test]
fn jobs_that_end_without_a_line_keep_their_state_and_stop() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1")?;
    let versions = pad.versions();

    // Cancelled while it waits before it starts.
    let Prepared { group, pending } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let cancelled = pad.accept(pending, jobs.hand(group))?;
    jobs.layer.cancel(cancelled.first());
    assert_eq!(
        jobs.layer.state(cancelled.first()),
        Some(JobState::Terminal(TerminalState::Cancelled))
    );
    assert_eq!(
        pad.deliver(&jobs.wait(cancelled)?).destination,
        Destination::Entry
    );

    // A report whose echo differs from the versions fails the job.
    let mut other = versions;
    other.settings = SettingsVersion::new(9);
    let failed = jobs.submit(
        &mut pad,
        Plan::new().request(report(OutcomeKind::Value, other, "1")),
    )?;
    assert_eq!(
        pad.deliver(&jobs.wait(failed)?).destination,
        Destination::Entry
    );

    // The deadline passed between requests: the backend stops the job
    // before its request ran.
    let exhausted = jobs.submit(&mut pad, Plan::new().stop(StopReason::Deadline))?;
    assert_eq!(
        pad.deliver(&jobs.wait(exhausted)?).destination,
        Destination::Entry
    );

    let expected = [
        (
            cancelled,
            TerminalState::Cancelled,
            Some(StopReason::Cancellation),
            false,
        ),
        (failed, TerminalState::Failed, None, true),
        (
            exhausted,
            TerminalState::ResourceExhausted,
            Some(StopReason::Deadline),
            false,
        ),
    ];
    for (id, state, stop, internal_error) in expected {
        let outcome = pad.entry(id).and_then(Entry::outcome).ok_or("no outcome")?;
        assert_eq!(outcome.state(), state);
        assert_eq!(outcome.stop(), stop);
        assert_eq!(outcome.internal_error(), internal_error);
        assert_eq!(outcome.item(), None);
    }
    Ok(())
}

#[test]
fn an_error_lies_in_the_submitted_snapshot_after_the_line_changed() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1/0")?;
    let versions = pad.versions();
    let plan = Plan::new()
        .request(report(
            OutcomeKind::Fault,
            versions,
            "DivisionByZero\t0..3\t-\t-\t-\t-\tdivision by zero",
        ))
        .gate(Gate::Finished, Release::Manual);
    let id = jobs.submit(&mut pad, plan)?;
    pad.clear()?;
    pad.insert_text("x")?;
    jobs.layer.controllable().release(0, Gate::Finished);

    let delivery = pad.deliver(&jobs.wait(id)?);
    assert_eq!(delivery.judgement, Judgement::Stale);
    let entry = pad.entry(id).ok_or("no entry")?;
    let outcome = entry.outcome().ok_or("no outcome")?;
    assert_eq!(outcome.state(), TerminalState::Failed);
    let item = outcome.item().ok_or("no item")?;
    let division = Fragment::new(entry.input().root(), 0..3).ok_or("a forward range")?;
    assert_eq!(
        item.content,
        Content::Error {
            kind: ErrorKind::DivisionByZero,
            place: Place::Fragment(division),
            characters: None,
        }
    );
    assert_eq!(entry.input().items().len(), 3);
    Ok(())
}

#[test]
fn reasons_name_what_was_not_accepted() -> Checked {
    let mut jobs = Jobs::new()?;
    let mut pad = Scratchpad::new();
    pad.insert_text("1")?;
    let Prepared { group, .. } =
        pad.prepare(jobs.session, Operation::Eval, "", Limits::new(), None)?;
    let first = jobs.hand(group.clone())?;
    let second = jobs.hand(group)?;
    assert_eq!(
        NotAccepted::Refused(Refusal::Full { live: 8 }).to_string(),
        "the job layer refused the submission: full: 8 jobs are live"
    );
    assert_eq!(
        NotAccepted::Refused(Refusal::Exhausted).to_string(),
        "the job layer refused the submission: too few identities are left"
    );
    assert_eq!(
        NotAccepted::NotAfterLatest {
            id: first,
            latest: second
        }
        .to_string(),
        "job 1 is not a new submission; the latest accepted one is job 2"
    );
    Ok(())
}

#[test]
fn operands_are_prepared_from_lines_of_their_own() -> Checked {
    let jobs = Jobs::new()?;
    let operand = |text: &str| -> Checked<Snapshot> {
        let mut line = EditBuffer::new();
        line.insert_text(text)?;
        Ok(line.snapshot())
    };
    let mut pad = Scratchpad::new();
    pad.insert_text("x+y")?;
    let prepare = |pad: &Scratchpad, operands| {
        let limits = Limits::new();
        pad.prepare_with_operands(jobs.session, Operation::Subs, "", operands, limits, None)
    };
    let bindings = vec![
        (OperandRole::Binding, operand("x = .5")?),
        (OperandRole::Binding, operand("y = x")?),
    ];
    let Prepared { group, pending } = prepare(&pad, bindings.clone())?;
    let job = group.into_jobs().remove(0);
    let texts: Vec<&str> = job.requests()[0]
        .operands()
        .iter()
        .map(|operand| operand.text())
        .collect();
    assert_eq!(texts, ["x = 0.5", "y = x"]);
    assert_eq!(pending.lines().operands(), bindings);
    assert_eq!(pending.input(), &pad.line().snapshot());
    assert_eq!(pending.versions(), pad.versions());

    // The first operand that is not complete is named by its number.
    let incomplete = vec![
        (OperandRole::Binding, operand("x = 1")?),
        (OperandRole::Binding, operand("y")?),
    ];
    let Err(reason) = prepare(&pad, incomplete.clone()) else {
        return Err("an incomplete operand was prepared".into());
    };
    assert!(matches!(&reason, NotPrepared::Operand(line) if line.operand == 2));
    assert_eq!(
        reason.to_string(),
        "operand 2: the line is incomplete: it has a hole at position 1"
    );
    // The current line comes first.
    pad.insert_char('+')?;
    assert!(matches!(
        prepare(&pad, incomplete),
        Err(NotPrepared::NotConverted(_))
    ));
    Ok(())
}
