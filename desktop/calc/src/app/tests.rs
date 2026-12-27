use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    self, EchoedVersions, ErrorClass, JobClock, JobLayer, MAX_LIVE_JOBS, OutcomeKind, Request,
    RequestReport, SerializeFailure, StopReason,
};
use kosmo_sdk::kosmo_math_controls::MAX_MATH_ITEMS;
use kosmo_sdk::kosmo_math_model::display::{Answer, Content, ValueKind};
use kosmo_sdk::kosmo_math_model::number_format::{Digits, NumberFormat, NumberNotation};
use kosmo_sdk::kosmo_math_model::{EditBuffer, MAX_PARSE_DEPTH, TemplateKind};
use kosmo_sdk::kosmo_platform::PixelSize;
use kosmo_sdk::kosmo_render::{Command as Drawn, MAX_COMMANDS, MAX_ITEMS};
use kosmo_sdk::kosmo_scratchpad::{BackColumn, BackInput, BackState, MAX_HISTORY_ENTRIES};
use kosmo_sdk::kosmo_text::{FontSet, MATH, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, MAX_BUFFER_BYTES, MAX_BUFFER_SIDE,
    ModSet, MonoTime, NamedKey, Rect,
};
use kosmo_sdk::kosmo_ui::{
    Event, FontTier, Input, JOB_POLL_INTERVAL, JobPort, LayoutInput, Output, Receipt, RegionGen,
    Runtime, Stamp, SurfaceId, TOKENS, TreeBox, UndoOutcome, execute,
};

use super::*;
use crate::{
    DIGITS_06, DIGITS_10, DIGITS_12, DIGITS_30, LARGEST_FRAME, LARGEST_PARTS, MAX_ENTRY_BYTES,
    MAX_ENTRY_COMMANDS, MAX_ENTRY_ITEMS, NEXT_NOTATION,
};

/// The clock of the job layer, which the calculator's submissions, without
/// a time limit, never make it read.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

pub(super) type Calc = Calculator<ControllableBackend>;

pub(super) fn calculator() -> (Calc, Jobs<ControllableBackend>) {
    let jobs = Jobs::new(JobLayer::new(ControllableBackend::new(), Box::new(Still))).unwrap();
    (Calculator::new(jobs.session()), jobs)
}

/// Types `text` into an empty line and submits it as [`submit_line`] does.
pub(super) fn submit(
    app: &mut Calc,
    jobs: &mut Jobs<ControllableBackend>,
    text: &str,
    outcome: (OutcomeKind, ErrorClass, &str, &str),
    gate: Option<Gate>,
) -> GroupId {
    app.pad.clear().unwrap();
    app.pad.insert_text(text).unwrap();
    submit_line(app, jobs, outcome, gate)
}

/// Submits the line with the calculator's operation and accepts it; its job
/// reports the output line of kind `head` with the echoed versions of the
/// submission and the fields `rest`, then waits at `gate` if there is one,
/// until it is released.
pub(super) fn submit_line(
    app: &mut Calc,
    jobs: &mut Jobs<ControllableBackend>,
    (kind, class, head, rest): (OutcomeKind, ErrorClass, &str, &str),
    gate: Option<Gate>,
) -> GroupId {
    let submission = app.submission().unwrap();
    let versions = submission.versions();
    let (source, context, settings) = (
        versions.source.get(),
        versions.context.get(),
        versions.settings.get(),
    );
    let line = format!("{head}\t{source}\t{context}\t{settings}\t{rest}\n");
    let echoed = EchoedVersions::new(source, context, settings);
    let mut plan = Plan::new().request(RequestReport::new(
        kind,
        class,
        Some(line.into_bytes()),
        echoed,
    ));
    if let Some(gate) = gate {
        plan = plan.gate(gate, Release::Manual);
    }
    let order = jobs.layer().backend().received();
    jobs.layer_mut().controllable().plan(order, plan);
    let id = jobs.submit(submission).unwrap();
    app.receipt(Ok(id));
    id
}

/// A value line with the text `value`.
pub(super) fn value(text: &str) -> (OutcomeKind, ErrorClass, &'static str, &str) {
    (OutcomeKind::Value, ErrorClass::NoError, "value", text)
}

/// An answer line with the fields `fields`: a kind of value, its text, its
/// condition and its assumptions.
fn answer(fields: &str) -> (OutcomeKind, ErrorClass, &'static str, &str) {
    (OutcomeKind::Value, ErrorClass::NoError, "answer", fields)
}

/// Takes the reports of `jobs` and delivers them to `app`.
pub(super) fn deliver(app: &mut Calc, jobs: &mut Jobs<ControllableBackend>) {
    let mut reports = Vec::new();
    jobs.take_reports(&mut reports);
    for report in &reports {
        app.report(report);
    }
}

#[test]
fn a_new_calculator_records_an_empty_line_without_a_result() {
    let (app, _jobs) = calculator();
    assert_eq!(
        app.record(),
        [
            "operation eval",
            "input \u{25a1} cursor 0",
            "result -",
            "history 0"
        ]
    );
}

/// The job of each operation gets its name and the variable that it reads, and
/// the record and the history write both. Each has a line that it can read.
#[test]
fn each_operation_is_submitted_and_shown_with_its_name_and_its_variable() {
    let shown: [_; Operation::ALL.len()] = [
        ("eval", "eval", "", "x"),
        ("diff x", "diff", "x", "x"),
        ("roots x", "roots", "x", "x"),
        ("factor x", "factor", "x", "x"),
        ("expand x", "expand", "x", "x"),
        ("fexpr", "fexpr", "", "x"),
        ("ineq x", "ineq", "x", "x>0"),
    ];
    let (mut app, mut jobs) = calculator();
    for (nth, (operation, (written, name, variable, line))) in
        Operation::ALL.into_iter().zip(shown).enumerate()
    {
        app.operation = operation;
        assert_eq!(app.record()[0], format!("operation {written}"));
        let id = submit(&mut app, &mut jobs, line, value("x"), None);
        let request = jobs.layer().backend().request(nth).unwrap();
        let requests = request.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].operation().name(), name);
        assert_eq!(requests[0].variable(), variable);
        let entry = &app.record()[4];
        assert_eq!(entry, &format!("entry 1 {id}: {written} {line} => pending"));
    }
}

#[test]
fn ctrl_d_switches_to_diff_x_and_from_every_other_operation_back_to_eval() {
    let (mut app, _jobs) = calculator();
    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let ctrl_d = Event::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x07),
            meaning: KeyMeaning::Char('d'),
            mods: ModSet::from_bits(0x01),
            action: KeyAction::Press,
            time: MonoTime::ZERO,
            synthetic: false,
        },
    };
    let mut runtime = Runtime::new();
    let mut input = Input::new(MonoTime::ZERO);
    input.events.push(Event::FocusIn { surface, stamp });
    let _ = runtime.round(&mut app, input).finish(&app);
    // Each press goes through the binding table to `update` as
    // `Action::SwitchOperation`.
    for operation in ["operation diff x", "operation eval"] {
        let mut input = Input::new(MonoTime::ZERO);
        input.events.push(ctrl_d);
        let output = runtime.round(&mut app, input).finish(&app);
        assert!(
            output
                .record
                .lines()
                .iter()
                .any(|line| line.ends_with(" handled calc.SwitchOperation by app")),
            "{:?}",
            output.record
        );
        assert_eq!(app.record()[0], operation);
    }
    for operation in &Operation::ALL[1..] {
        app.operation = *operation;
        let mut input = Input::new(MonoTime::ZERO);
        input.events.push(ctrl_d);
        let _ = runtime.round(&mut app, input).finish(&app);
        assert_eq!(app.record()[0], "operation eval", "from {operation:?}");
    }
    // On a line with text too, switching changes neither the line,
    // its cursor nor its versions.
    app.pad.insert_text("x").unwrap();
    let line = app.pad.line().clone();
    let mut input = Input::new(MonoTime::ZERO);
    input.events.push(ctrl_d);
    let _ = runtime.round(&mut app, input).finish(&app);
    assert_eq!(app.record()[0], "operation diff x");
    assert_eq!(app.pad.line(), &line);
}

#[test]
fn a_late_result_of_an_older_line_goes_only_to_its_entry() {
    let (mut app, mut jobs) = calculator();
    app.operation = Operation::DiffX;
    let first = submit(
        &mut app,
        &mut jobs,
        "x^2",
        value("2*x"),
        Some(Gate::Finished),
    );
    let second = submit(&mut app, &mut jobs, "x^3", value("3*x^2"), None);
    deliver(&mut app, &mut jobs);
    let line = app.pad.line().clone();
    let newer = [
        "operation diff x",
        "input x^3 cursor 3",
        "result value (source 3, settings 0): 3*x^2",
        "history 2",
        "entry 1 job 2: diff x x^3 => value (source 3, settings 0): 3*x^2",
    ];
    assert_eq!(app.record()[..5], newer);
    assert_eq!(
        app.record()[5],
        "entry 2 job 1: diff x x^2 => pending",
        "{first} is not delivered"
    );
    // The first job ends late: its result goes into its entry, and the
    // result view, the line and the cursor stay as they were.
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    assert_eq!(app.record()[..5], newer);
    assert_eq!(
        app.record()[5],
        "entry 2 job 1: diff x x^2 => value (source 1, settings 0): 2*x"
    );
    assert_eq!(app.pad.line(), &line);
    assert!(!app.has_running_job(), "{second} has ended");
}

#[test]
fn the_result_view_follows_an_entry_that_was_deleted() {
    // Deleted before its job ended, with the line as it was submitted.
    let (mut app, mut jobs) = calculator();
    let gate = Some(Gate::Finished);
    let id = submit(&mut app, &mut jobs, "1/3+1/6", value("1/2"), gate);
    assert!(app.pad.delete_entry(id));
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    let shown = "result value (source 1, settings 0): 1/2";
    assert_eq!(app.record()[2..], [shown, "history 0"]);

    // Deleted while it is shown: the result view stays as it is.
    assert_eq!(app.pad.undo(), Ok(UndoOutcome::Applied));
    let before = app.record();
    assert!(app.pad.delete_entry(id));
    assert_eq!(app.record()[..3], before[..3]);

    // Edited before the job ended, the result goes into the entry only.
    let (mut app, mut jobs) = calculator();
    let id = submit(&mut app, &mut jobs, "1/3+1/6", value("1/2"), gate);
    assert!(app.pad.delete_entry(id));
    app.pad.insert_char('0').unwrap();
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    assert_eq!(app.record()[2..], ["result -", "history 0"]);
    for _ in ["the edit", "the deletion"] {
        assert_eq!(app.pad.undo(), Ok(UndoOutcome::Applied));
    }
    assert_eq!(
        app.record()[4],
        "entry 1 job 1: eval 1/3+1/6 => value (source 1, settings 0): 1/2"
    );
}

#[test]
fn a_result_that_arrives_after_an_edit_goes_only_to_its_entry() {
    let (mut app, mut jobs) = calculator();
    let gate = Some(Gate::Finished);
    submit(&mut app, &mut jobs, "1+2", value("3"), gate);
    // No later submission: the line alone has changed since.
    app.pad.insert_char('0').unwrap();
    jobs.layer_mut().controllable().release(0, Gate::Finished);
    deliver(&mut app, &mut jobs);
    let expected = [
        "operation eval",
        "input 1+20 cursor 4",
        "result -",
        "history 1",
        "entry 1 job 1: eval 1+2 => value (source 1, settings 0): 3",
    ];
    assert_eq!(app.record(), expected);
}

#[test]
fn only_the_first_result_of_a_submission_starts_at_its_top() {
    let (mut app, mut jobs) = calculator();
    app.pad.insert_text("1/3").unwrap();
    let submission = {
        let (eval, limits) = (kosmo_jobs::Operation::Eval, Limits::new());
        let prepared = app.pad.prepare(jobs.session(), eval, "", limits, None);
        let approximate = Request::new(eval, "", "an approximation");
        prepared.unwrap().with_approximate(approximate)
    };
    // The approximate job is submitted before the exact one.
    for (order, text) in ["0.3333333333", "1/3"].into_iter().enumerate() {
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(format!("value\t1\t0\t0\t{text}\n").into_bytes()),
            EchoedVersions::new(1, 0, 0),
        );
        let held = Plan::new()
            .request(report)
            .gate(Gate::Started, Release::Manual);
        jobs.layer_mut().controllable().plan(order, held);
    }
    app.pending.push_back(submission.pending);
    let id = jobs.submit(submission.group).unwrap();
    app.receipt(Ok(id));

    // The exact one ends first, and its result is shown.
    let start = (1, ScrollStep::Start);
    jobs.layer_mut().controllable().release(1, Gate::Started);
    deliver(&mut app, &mut jobs);
    assert_eq!(app.result_scroll.steps, [start]);
    assert!(app.has_running_job());
    // The user scrolls, and then the approximate one ends.
    app.result_scroll.push(ScrollStep::LineDown);
    jobs.layer_mut().controllable().release(0, Gate::Started);
    deliver(&mut app, &mut jobs);
    assert!(!app.has_running_job());
    assert_eq!(app.result_scroll.steps, [start, (2, ScrollStep::LineDown)]);
}

#[test]
fn what_was_opened_is_forgotten_when_the_slot_shows_another_value() {
    let (mut app, mut jobs) = calculator();
    let number = "7".repeat(50);
    submit(&mut app, &mut jobs, "1/3", value(&number), None);
    deliver(&mut app, &mut jobs);
    let shown = app.shown_result().unwrap().clone();
    assert_eq!(app.result_reading.omissions(&shown).len(), 1);
    assert!(app.result_reading.step(&shown, OmissionStep::More));
    // It shows the value that it showed before.
    app.keep_reading_of(Some(&Content::Value(number.clone())));
    assert!(app.result_reading.omissions(&shown).is_empty());
    // It showed another one before, or the same one under a condition, or none.
    let other = Content::Value("3".to_string());
    let conditioned = Content::Answer(Answer {
        kind: ValueKind::Term,
        text: number.clone(),
        condition: Some("x != 0".to_string()),
        assumptions: None,
    });
    for before in [Some(other), Some(conditioned), None] {
        app.result_reading.step(&shown, OmissionStep::More);
        app.keep_reading_of(before.as_ref());
        assert_eq!(app.result_reading.omissions(&shown).len(), 1);
    }
}

#[test]
fn the_steps_of_the_line_and_of_the_query_of_the_palette_are_counted_together() {
    let (mut app, _jobs) = calculator();
    let focus = EffectiveGen {
        epoch: Epoch::new(1),
        surface: FocusGen::new(1),
        region: RegionGen::INITIAL,
    };
    let target = MenuTarget::new(SurfaceId::new(1), None, focus);
    let undo = |app: &Calc| app.reading(StoreClass::Undo);
    let empty = Reading {
        entries: 0,
        bytes: 0,
        most_entries: 200,
        most_bytes: 8 * 1024 * 1024,
    };
    assert_eq!(undo(&app), empty);
    app.pad.insert_char('1').unwrap();
    let line = undo(&app);
    assert_eq!(line.entries, 1);
    app.attach_command_palette(SurfaceId::new(2), target, KeyMapProfile::Host);
    assert_eq!(undo(&app), line);
    // A state of the query counts 64 bytes and its text.
    let query = &mut app.active_palette.as_mut().unwrap().query;
    query.insert("undo", MonoTime::ZERO);
    let both = Reading {
        entries: 2,
        bytes: line.bytes + 2 * 64 + 4,
        ..line
    };
    assert_eq!(undo(&app), both);
    app.close_command_palette();
    assert_eq!(undo(&app), line);
    // The query of a panel counts as that of the palette does.
    let panel = app.new_panel(PanelKind::Templates).unwrap();
    app.attach_panel(SurfaceId::new(2), target, panel);
    assert_eq!(undo(&app), line);
    let typed = app.edit_open_query(|query| query.insert("root", MonoTime::ZERO));
    assert!(typed.is_some());
    assert_eq!(undo(&app), both);
    app.close_panel();
    assert_eq!(undo(&app), line);
}

#[test]
fn a_result_that_comes_too_late_does_not_move_the_one_that_is_shown() {
    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, "1/3+1/6", value("1/2"), None);
    deliver(&mut app, &mut jobs);
    app.result_scroll.push(ScrollStep::LineDown);
    let steps = app.result_scroll.steps.clone();
    let gate = Some(Gate::Finished);
    submit(&mut app, &mut jobs, "1+2", value("3"), gate);
    app.pad.insert_char('0').unwrap();
    jobs.layer_mut().controllable().release(1, Gate::Finished);
    deliver(&mut app, &mut jobs);
    assert!(!app.has_running_job());
    assert!(app.record()[2].ends_with(": 1/2"), "{:?}", app.record());
    assert_eq!(app.result_scroll.steps, steps);
}

#[test]
fn only_the_last_scroll_steps_are_kept() {
    let mut scroll = ScrollSteps::default();
    let last = MAX_PENDING_SCROLL_STEPS + 8;
    for _ in 0..last {
        scroll.push(ScrollStep::LineDown);
    }
    let kept = scroll.steps.iter().map(|&(number, _)| number);
    let expected = 9..=u64::try_from(last).unwrap();
    assert!(kept.eq(expected), "{:?}", scroll.steps);
}

#[test]
fn the_list_shows_every_entry_of_the_history_newest_first() {
    let (mut app, mut jobs) = calculator();
    let total = MAX_HISTORY_ENTRIES + 2;
    for n in 1..=total {
        submit(
            &mut app,
            &mut jobs,
            &n.to_string(),
            value(&n.to_string()),
            None,
        );
        deliver(&mut app, &mut jobs);
    }
    let record = app.record();
    assert_eq!(record[3], format!("history {MAX_HISTORY_ENTRIES}"));
    let entries: Vec<&str> = record[4..].iter().map(String::as_str).collect();
    assert_eq!(entries.len(), MAX_HISTORY_ENTRIES);
    assert_eq!(app.entries.len(), MAX_HISTORY_ENTRIES);
    assert!(
        entries[0].starts_with(&format!("entry 1 job {total}: eval {total} => ")),
        "{entries:?}"
    );
    assert!(
        entries[MAX_HISTORY_ENTRIES - 1].starts_with("entry 32 job 3: eval 3 => "),
        "{entries:?}"
    );
}

#[test]
fn a_cancelled_job_shows_no_result() {
    let (mut app, mut jobs) = calculator();
    let id = submit(&mut app, &mut jobs, "1", value("1"), Some(Gate::Between(0)));
    deliver(&mut app, &mut jobs);
    assert!(app.has_running_job());
    jobs.cancel(&id);
    jobs.layer_mut().controllable().release(0, Gate::Between(0));
    deliver(&mut app, &mut jobs);
    assert!(!app.has_running_job());
    assert_eq!(
        app.record()[2..],
        [
            "result -",
            "history 1",
            "entry 1 job 1: eval 1 => internal error (source 1, settings 0): the job was cancelled"
        ]
    );
}

#[test]
fn jobs_that_end_without_a_result_read_as_in_the_terminal() {
    let (mut app, mut jobs) = calculator();
    let stops = [StopReason::BackendInternalError, StopReason::ForcedStop];
    for (order, stop) in stops.into_iter().enumerate() {
        jobs.layer_mut()
            .controllable()
            .plan(order, Plan::new().stop(stop));
        app.pad.clear().unwrap();
        app.pad.insert_text("1").unwrap();
        let submission = app.submission().unwrap();
        let id = jobs.submit(submission).unwrap();
        app.receipt(Ok(id));
        deliver(&mut app, &mut jobs);
    }
    assert_eq!(
        app.record()[3..],
        [
            "history 2",
            "entry 1 job 2: eval 1 => internal error (source 3, settings 0): the job was stopped by force",
            "entry 2 job 1: eval 1 => internal error (source 1, settings 0): the job failed with an internal error",
        ]
    );
}

#[test]
fn a_value_that_does_not_fit_the_limits_reads_as_in_the_terminal() {
    // The request had a value, but its output line did not fit the limits
    // of the job, so the job failed without a line.
    let (mut app, mut jobs) = calculator();
    app.pad.insert_text("1").unwrap();
    let submission = app.submission().unwrap();
    let report = RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::Serialize(SerializeFailure::ResourceLimit),
        None,
        EchoedVersions::from(submission.versions()),
    );
    let plan = Plan::new().request(report);
    jobs.layer_mut().controllable().plan(0, plan);
    let id = jobs.submit(submission).unwrap();
    app.receipt(Ok(id));
    deliver(&mut app, &mut jobs);
    assert_eq!(
        app.record()[2..],
        [
            "result -",
            "history 1",
            "entry 1 job 1: eval 1 => internal error (source 1, settings 0): the result does not fit the limits of the job",
        ]
    );
}

#[test]
fn a_condition_and_assumptions_are_shown_in_the_result_and_the_history() {
    let (mut app, mut jobs) = calculator();
    let conditioned = answer("function-value\tlog(x)\tx != 0\tx: real");
    submit(&mut app, &mut jobs, "log(x)", conditioned, None);
    deliver(&mut app, &mut jobs);
    assert_eq!(
        app.record()[2..],
        [
            "result function-value (source 1, settings 0): log(x)",
            "result condition (source 1, settings 0): x != 0",
            "result assumptions (source 1, settings 0): x: real",
            "history 1",
            "entry 1 job 1: eval log(x) => function-value (source 1, settings 0): log(x)",
            "entry 1 condition (source 1, settings 0): x != 0",
            "entry 1 assumptions (source 1, settings 0): x: real",
        ]
    );
    // A condition that always holds is not shown.
    let without = answer("roots\t[]\ttrue\t-");
    submit(&mut app, &mut jobs, "x^2+1", without, None);
    deliver(&mut app, &mut jobs);
    let record = app.record();
    assert_eq!(
        record[2..5],
        [
            "result roots (source 3, settings 0): []",
            "history 2",
            "entry 1 job 2: eval x^2+1 => roots (source 3, settings 0): []",
        ]
    );
}

#[test]
fn an_error_is_explained_below_the_result_in_the_language_of_the_interface() {
    let (mut app, mut jobs) = calculator();
    let error = (
        OutcomeKind::Fault,
        ErrorClass::Outcome,
        "error",
        "OutsideDomain\t0..6\t-\t-\t-\t-\tm",
    );
    submit(&mut app, &mut jobs, "log(0)", error, None);
    deliver(&mut app, &mut jobs);
    let shown = "error (source 1, settings 0): OutsideDomain at items 0..6";
    for (locale, explanation) in [
        (
            Locale::En,
            "A function or the operation is not defined for this input",
        ),
        (
            Locale::De,
            "Eine Funktion oder die Operation ist f\u{fc}r diese Eingabe nicht definiert",
        ),
    ] {
        app.set_locale(locale);
        assert_eq!(
            app.record()[2..],
            [
                format!("result {shown}"),
                format!("result {explanation}"),
                "history 1".to_string(),
                format!("entry 1 job 1: eval log(0) => {shown}"),
            ]
        );
    }
}

/// The items and the commands of the one frame of `app` on the largest
/// surface: the widest buffer, of four bytes per pixel, as high as the
/// buffer limits allow, 8,192 by 2,048.
pub(super) fn largest_frame(app: &mut Calc) -> (usize, usize) {
    frame_of(app, MAX_BUFFER_SIDE)
}

/// The items and the commands of the one frame of `app` on a surface `width`
/// pixels wide and as high as the buffer limits allow.
fn frame_of(app: &mut Calc, width: u32) -> (usize, usize) {
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let height = MAX_BUFFER_BYTES / 4 / width;
    let size = PixelSize::new(width, height).unwrap();
    let surface = SurfaceId::new(1);
    let mut runtime = Runtime::new();
    let output = runtime.round(app, Input::new(MonoTime::ZERO)).finish_with(
        app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert!(output.paint_errors.is_empty(), "{:?}", output.paint_errors);
    let [(_, list, _)] = &output.frames[..] else {
        panic!("one frame: {:?}", output.frames.len());
    };
    (list.items(), list.commands().len())
}

/// A line of 2 to the power of `doublings` empty fractions.
fn empty_fractions(doublings: u32) -> EditBuffer {
    let mut line = EditBuffer::new();
    line.insert_template(TemplateKind::Fraction).unwrap();
    line.move_to_end();
    for _ in 0..doublings {
        let half = line.snapshot();
        line.insert_fragment(&half, half.line()).unwrap();
    }
    line
}

/// The first round of `app` on the window of the calculator with the font
/// sizes of `tier`: its runtime, and what it draws.
pub(super) fn first_round(app: &mut Calc, tier: FontTier) -> (Runtime<Calc>, Output) {
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let window = PixelSize::new(crate::SURFACE_WIDTH, crate::SURFACE_HEIGHT).unwrap();
    let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
    let mut runtime = Runtime::new();
    let layout = LayoutInput::new(&mut fonts, 0, tokens).surface(SurfaceId::new(1), window);
    let round = runtime.round(app, Input::new(MonoTime::ZERO));
    let output = round.finish_with(app, layout);
    assert!(output.paint_errors.is_empty(), "{:?}", output.paint_errors);
    (runtime, output)
}

/// Presses the key `meaning` in the window of `app`.
pub(super) fn press(app: &mut Calc, meaning: KeyMeaning) {
    let (mut runtime, _) = first_round(app, FontTier::Standard);
    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let time = MonoTime::from_nanos(1);
    let event = KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning,
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time,
        synthetic: false,
    };
    let mut input = Input::new(time);
    input.events = vec![
        Event::FocusIn { surface, stamp },
        Event::Key {
            surface,
            stamp,
            event,
        },
    ];
    let _ = runtime.round(app, input).finish(app);
}

/// The place of the cursor in the one frame of `output`, and that of the part
/// of the window around it that is drawn: their left, top, right and bottom
/// edges in 1/64 pixel.
fn cursor_and_its_room(output: &Output) -> ([i32; 4], [i32; 4]) {
    let edges = |rect: Rect, by: [i32; 2]| {
        let [left, top] = [
            rect.origin().x.units() + by[0],
            rect.origin().y.units() + by[1],
        ];
        let size = rect.size();
        [
            left,
            top,
            left + size.width().units(),
            top + size.height().units(),
        ]
    };
    let [(_, list, _)] = &output.frames[..] else {
        panic!("{} frames", output.frames.len());
    };
    let window = [crate::SURFACE_WIDTH, crate::SURFACE_HEIGHT].map(|px| px.cast_signed() * 64);
    let mut groups = vec![([0, 0], [0, 0, window[0], window[1]])];
    let mut found = None;
    for command in list.commands() {
        let (by, room) = *groups.last().unwrap();
        match command {
            Drawn::PushClip { rect, offset } => {
                let clip = edges(*rect, by);
                let inside = [
                    room[0].max(clip[0]),
                    room[1].max(clip[1]),
                    room[2].min(clip[2]),
                    room[3].min(clip[3]),
                ];
                let by = [by[0] + offset.x.units(), by[1] + offset.y.units()];
                groups.push((by, inside));
            }
            Drawn::PopClip => _ = groups.pop(),
            Drawn::FillRect { rect, color } if *color == TOKENS.color(ColorToken::Accent) => {
                assert_eq!(found, None, "two cursors");
                found = Some((edges(*rect, by), room));
            }
            _ => {}
        }
    }
    found.expect("a cursor")
}

/// Types `keys`, where `←` and `→` move the cursor.
pub(super) fn type_keys(app: &mut Calc, keys: &str) {
    for key in keys.chars() {
        let edit = match key {
            '←' => Edit::MoveLeft,
            '→' => Edit::MoveRight,
            c => Edit::TypeChar(c),
        };
        app.edit(edit, MonoTime::ZERO);
        assert_eq!(app.notice, None, "{key} of {keys}");
    }
}

#[test]
fn the_cursor_the_result_and_the_history_show_beside_a_high_and_a_wide_formula() {
    // Fractions of three levels with the cursor in the innermost denominator,
    // and a line that is wider than the window at every font size.
    let high = "1/2/3";
    let high = format!("{high}→→→+{high}");
    let wide = "x+1/2→".repeat(24);
    for tier in FontTier::ALL {
        for (keys, running) in [(&high, false), (&high, true), (&wide, false), (&wide, true)] {
            let (mut app, mut jobs) = calculator();
            submit(&mut app, &mut jobs, "x", value("x"), None);
            deliver(&mut app, &mut jobs);
            if running {
                submit(&mut app, &mut jobs, "y", value("y"), Some(Gate::Finished));
                app.set_progress_phase(Some(40));
            }
            app.pad.clear().unwrap();
            type_keys(&mut app, keys);
            let one_line = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier))
                .line_height(FontSize::Body)
                .unwrap();
            let end = crate::SURFACE_HEIGHT.cast_signed() * 64;
            for refused in [false, true] {
                if refused {
                    app.edit(Edit::TypeChar(';'), MonoTime::ZERO);
                }
                let (runtime, output) = first_round(&mut app, tier);
                let what = format!("{keys} at {tier:?}, running {running}, refused {refused}");
                let (cursor, room) = cursor_and_its_room(&output);
                assert!(cursor[0] >= room[0] && cursor[1] >= room[1], "{what}");
                assert!(cursor[2] <= room[2] && cursor[3] <= room[3], "{what}");

                let boxes = runtime.layout(SurfaceId::new(1)).unwrap().boxes();
                // How much of a control is in the window, and how high it is.
                let shown = |key: u64| {
                    let child =
                        |laid: &&TreeBox| laid.parent == Some(0) && laid.key == Key::new(key);
                    let laid = boxes.iter().find(child).unwrap();
                    let (top, height) = (laid.position.y.units(), laid.size.height().units());
                    (end.min(top + height) - top, height)
                };
                if refused {
                    let (seen, height) = shown(4);
                    assert_eq!(seen, height, "{what}");
                    continue;
                }
                for key in [1, 2] {
                    assert!(shown(key).0 >= one_line.units(), "{what}: {key}");
                }
            }
        }
    }
}

/// Every reason why the line refuses an edit that has a text of its own, and one
/// that has the text for all others.
const REFUSALS: [Rejected; 6] = [
    Rejected::Character(';'),
    Rejected::InsertTooLong,
    Rejected::TooManyItems,
    Rejected::TooDeep,
    Rejected::UnpairedBracket,
    Rejected::NotInSnapshot,
];

/// A calculator in the language `locale` without an entry, and every text that a key
/// can leave below the line, which the calculator shows once the line is as the test
/// wants it: those reasons, the conditions of a value that has the longest text of
/// them, and the operation with the longest name.
fn notices(locale: Locale) -> (Calc, Jobs<ControllableBackend>, Vec<Notice>) {
    let (mut app, mut jobs) = calculator();
    app.set_locale(locale);
    let conditions = answer("function-value\tx\tx + 1111111111 + 2222222222 + 33333 != 0\t-");
    let id = submit(&mut app, &mut jobs, "x", conditions, None);
    deliver(&mut app, &mut jobs);
    // Its value stays while it can come back, and is no longer shown.
    app.delete_entry(id);
    app.slot = ResultSlot::new();
    let mut notices = REFUSALS.map(Notice::Refused).to_vec();
    notices.extend([
        Notice::LeftOut(id),
        Notice::Operation(app.pad.line().version()),
    ]);
    (app, jobs, notices)
}

/// How many [`notices`] there are.
const NOTICES: usize = REFUSALS.len() + 2;

/// Shows the notice `at` of `notices` below the line as it is now, or none.
fn show(app: &mut Calc, notices: &[Notice], at: Option<usize>) {
    app.notice = at.map(|at| match notices[at] {
        Notice::Operation(_) => {
            app.operation = Operation::IneqX;
            Notice::Operation(app.pad.line().version())
        }
        ref other => other.clone(),
    });
    assert_eq!(app.notice().is_some(), at.is_some());
}

#[test]
fn inputs_that_come_back_are_kept_as_long_as_undo_reaches_them() {
    let (mut app, mut jobs) = calculator();
    let ids = [Operation::DiffX, Operation::Eval].map(|operation| {
        app.operation = operation;
        let id = submit(&mut app, &mut jobs, "x", value("x"), None);
        deliver(&mut app, &mut jobs);
        id
    });
    let most = app.pad.undo_capacity();
    (0..most + 2).for_each(|n| app.recall(ids[n % 2], MonoTime::ZERO));
    assert_eq!((app.pad.undo_len(), app.recalls.len()), (most, most));
    for _ in 0..most {
        let last = app.operation;
        app.undo();
        assert_ne!(app.operation, last);
    }
    assert_eq!((app.pad.undo_len(), app.operation), (0, Operation::Eval));

    // Those that are undone again do not push out one that undo still reaches.
    app.recall(ids[0], MonoTime::ZERO);
    for _ in 0..=most {
        app.recall(ids[1], MonoTime::ZERO);
        app.undo();
        assert_eq!(app.operation, Operation::DiffX);
    }
    app.undo();
    assert_eq!((app.pad.undo_len(), app.operation), (0, Operation::Eval));
}

#[test]
fn a_formula_higher_than_its_place_keeps_its_cursor_and_leaves_three_lines() {
    // The least of this window's parts is left here: a job runs, too.
    let high = "1/2/3/4/5/6/7/8/9/8/7/6";
    for tier in FontTier::ALL {
        let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
        let line = tokens.line_height(FontSize::Body).unwrap().units();
        for locale in [Locale::En, Locale::De] {
            for notice in [None].into_iter().chain((0..NOTICES).map(Some)) {
                let (mut app, mut jobs, notices) = notices(locale);
                submit(&mut app, &mut jobs, "y", value("y"), Some(Gate::Finished));
                app.set_progress_phase(Some(40));
                app.pad.clear().unwrap();
                type_keys(&mut app, high);
                show(&mut app, &notices, notice);
                let (runtime, output) = first_round(&mut app, tier);
                let what = format!("{:?} at {tier:?} in {locale:?}", app.notice());
                let (cursor, room) = cursor_and_its_room(&output);
                assert!(cursor[1] >= room[1] && cursor[3] <= room[3], "{what}");

                let boxes = runtime.layout(SurfaceId::new(1)).unwrap().boxes();
                let of = |key: u64| {
                    let is_it = |laid: &&TreeBox| laid.parent == Some(0);
                    let mut children = boxes.iter().filter(is_it);
                    children.find(|laid| laid.key == Key::new(key)).unwrap()
                };
                let height = |key| of(key).size.height().units();
                if notice.is_some() {
                    let bottom = of(4).position.y.units() + height(4);
                    assert!(bottom <= crate::SURFACE_HEIGHT.cast_signed() * 64, "{what}");
                    continue;
                }
                // What the padding, the progress bar and the gaps leave.
                let space = |space| tokens.space(space).units();
                let left = crate::SURFACE_HEIGHT.cast_signed() * 64
                    - 2 * space(Space::M)
                    - 4 * space(Space::S)
                    - height(3);
                assert_eq!(height(0), (left - 3 * line).max(left / 2), "{what}");
                if tier == FontTier::Standard {
                    assert!(left - 3 * line > left / 2, "{what}");
                }
            }
        }
    }
}

#[test]
fn the_place_of_the_cursor_is_described_in_the_language_of_the_interface() {
    for (locale, text) in [
        (Locale::En, "In the denominator"),
        (Locale::De, "Im Nenner"),
    ] {
        let (mut app, _) = calculator();
        app.set_locale(locale);
        type_keys(&mut app, "1/2");
        let (_, output) = first_round(&mut app, FontTier::Standard);
        let mut nodes = output
            .accessibility
            .iter()
            .flat_map(|(_, tree)| &tree.nodes);
        let input = nodes.find(|(_, node)| node.label() == Some(INPUT_NAME));
        assert_eq!(input.unwrap().1.description(), Some(text));
    }
}

#[test]
fn every_edit_of_the_control_reaches_the_input_line() {
    // What the control makes of the commands of both key maps, which are all
    // its edits but for those with a character or a place.
    let numerator = {
        let (mut app, _) = calculator();
        type_keys(&mut app, "/");
        app.pad.line().cursor()
    };
    let mut edits = vec![Edit::TypeChar('7'), Edit::MoveTo(numerator)];
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        for binding in profile.bindings() {
            let command = Command {
                id: binding.command,
                text: None,
            };
            let edit = Edit::of(&command, Start::Condition);
            edits.extend(edit.filter(|edit| !edits.contains(edit)));
        }
    }
    assert_eq!(edits.len(), 12, "{edits:?}");
    // The cursor is in front of the 2 between two holes: one in the numerator
    // and one behind the fraction, where a comparison is missing.
    for edit in edits {
        let (mut app, _) = calculator();
        type_keys(&mut app, "/→2←");
        let before = app.pad.line().clone();
        let mut expected = before.clone();
        edit.apply(&mut expected).unwrap();
        assert_ne!(expected, before, "{edit:?}");
        app.edit(edit, MonoTime::ZERO);
        assert_eq!(app.pad.line(), &expected, "{edit:?}");
    }
}

#[test]
fn a_rejected_edit_is_explained_below_the_input_until_the_next_key() {
    let deep = "(".repeat(MAX_PARSE_DEPTH);
    let full = "1".repeat(kosmo_sdk::kosmo_math_model::MAX_ITEMS);
    let delete = KeyMeaning::Named(NamedKey::DELETE);
    for (locale, keys, key, text) in [
        (
            Locale::En,
            "1",
            KeyMeaning::Char(';'),
            "This character cannot be typed here",
        ),
        (
            Locale::En,
            &*deep,
            KeyMeaning::Char('('),
            "The formula is nested too deep",
        ),
        (
            Locale::En,
            &*full,
            KeyMeaning::Char('1'),
            "The line would be too long",
        ),
        // The bracket in the denominator would be paired with another one.
        (
            Locale::En,
            "1/(",
            delete,
            "Bracket without a partner: add one or delete it first",
        ),
        (
            Locale::De,
            "1",
            KeyMeaning::Char(';'),
            "Dieses Zeichen kann hier nicht eingegeben werden",
        ),
    ] {
        let (mut app, _) = calculator();
        app.set_locale(locale);
        if key == delete {
            type_keys(&mut app, keys);
            type_keys(&mut app, "←");
        } else {
            app.pad.insert_text(keys).unwrap();
        }
        let before = app.pad.line().snapshot();
        press(&mut app, key);
        assert_eq!(app.pad.line().snapshot(), before);
        let explained = |app: &mut Calc| {
            let (_, output) = first_round(app, FontTier::Standard);
            let nodes = output
                .accessibility
                .into_iter()
                .flat_map(|(_, tree)| tree.nodes);
            let mut labels = nodes.filter_map(|(_, node)| node.label().map(str::to_string));
            labels.any(|label| label == text)
        };
        assert!(explained(&mut app), "{text}");
        // Moving the cursor changes nothing else.
        press(&mut app, KeyMeaning::Named(NamedKey::LEFT));
        assert_eq!(app.pad.line().snapshot(), before);
        assert!(!explained(&mut app), "{text}");
    }
}

#[test]
fn a_line_of_the_history_shows_below_a_high_result_also_while_a_job_runs() {
    let conditions = ["x != 0"; 12].join(", ");
    let fields = format!("function-value\tlog(x)\tand({conditions})\t-");
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let window = PixelSize::new(crate::SURFACE_WIDTH, crate::SURFACE_HEIGHT).unwrap();
    let surface = SurfaceId::new(1);
    for running in [false, true] {
        let (mut app, mut jobs) = calculator();
        submit(&mut app, &mut jobs, "x", answer(&fields), None);
        deliver(&mut app, &mut jobs);
        if running {
            submit(&mut app, &mut jobs, "y", value("y"), Some(Gate::Finished));
            app.set_progress_phase(Some(40));
        }
        let mut runtime = Runtime::new();
        let input = Input::new(MonoTime::ZERO);
        let layout = LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, window);
        let _ = runtime.round(&mut app, input).finish_with(&app, layout);

        let tree = runtime.tree();
        let children = tree.children(tree.root().unwrap());
        // The progress indicator and the settings stand between the result and the
        // history.
        assert_eq!(children.len(), if running { 5 } else { 4 });
        let boxes = runtime.layout(surface).unwrap().boxes();
        let height = |widget| {
            let found = boxes.iter().find(|laid| laid.widget == widget);
            found.unwrap().size.height()
        };
        let one_line = TOKENS.line_height(FontSize::Body).unwrap();
        assert_eq!(height(children[children.len() - 1]), one_line, "{running}");
        let result = children[1];
        assert!(height(tree.children(result)[0]) > height(result));
    }
}

#[test]
fn a_long_condition_is_cut_in_each_entry_and_never_left_out() {
    let (mut app, mut jobs) = calculator();
    let long = "1".repeat(20_000);
    let fields = format!("function-value\t{long}\t{long} != 0\tx: real");
    const ENTRIES: usize = 8;
    for _ in 0..ENTRIES {
        submit(&mut app, &mut jobs, "x", answer(&fields), None);
        deliver(&mut app, &mut jobs);
    }
    let record = app.record();
    // The result has three lines and so has each entry.
    assert_eq!(record.len(), 3 + 3 + 3 * ENTRIES);
    let entries: Vec<&str> = record[6..].iter().map(String::as_str).collect();
    for entry in entries.chunks(3) {
        assert!(entry[0].contains(" => function-value ("), "{}", entry[0]);
        assert!(entry[0].contains(" bytes)"), "{}", entry[0]);
        assert!(entry[1].contains(" condition (source "), "{}", entry[1]);
        assert!(entry[1].ends_with(" ... (20005 bytes)"), "{}", entry[1]);
        assert!(entry[2].ends_with(": x: real"), "{}", entry[2]);
        let shown: usize = entry.iter().map(|line| line.len()).sum();
        assert!(
            (MAX_ENTRY_BYTES..MAX_ENTRY_BYTES + 100).contains(&shown),
            "{shown}"
        );
    }
    let (items, commands) = largest_frame(&mut app);
    assert!(items <= MAX_ITEMS, "{items} items");
    assert!(commands <= MAX_COMMANDS, "{commands} commands");
}

/// The word before a rounded number counts in the length of the text of an entry, and
/// it is there also when the number is cut.
#[test]
fn the_word_before_a_rounded_number_counts_in_the_text_of_an_entry() {
    // A third of a power of ten, which has as many digits before the point.
    let text = |digits: usize| {
        let (mut app, mut jobs) = calculator();
        app.set_settings(app.settings().with_notation(NumberNotation::Decimal));
        let third = format!("1{}/3", "0".repeat(digits));
        submit(&mut app, &mut jobs, "x", value(&third), None);
        deliver(&mut app, &mut jobs);
        app.entries[0].name().to_string()
    };
    let start = "job 1: eval x => value (source 1, settings 0): approximately ";
    let most = MAX_ENTRY_BYTES - start.len();
    assert_eq!(text(most), format!("{start}{}", "3".repeat(most)));
    // What says how long the outcome was does not count.
    let cut = text(most + 1);
    let outcome = start.len() - "job 1: eval x => approximately ".len() + most + 1;
    let shown = format!("{start}{} ... ({outcome} bytes)", "3".repeat(most));
    assert_eq!(cut, shown);
    // It is the word of the language, with its letters.
    let (mut app, mut jobs) = calculator();
    app.set_locale(Locale::De);
    app.set_settings(app.settings().with_digits(Digits::DEFAULT));
    submit(&mut app, &mut jobs, "x", value("1/3"), None);
    deliver(&mut app, &mut jobs);
    let shown = "job 1: eval x => value (source 1, settings 0): ungef\u{e4}hr 0.3333333333";
    assert_eq!(app.entries[0].name(), shown);
    assert!(app.record().contains(&format!("entry 1 {shown}")));
}

/// The entry of `line`, whose job reported the fields `answered`, draws this many
/// items, while the result view shows nothing.
fn items_of_entry(line: &str, answered: &str) -> usize {
    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, line, answer(answered), None);
    // The result comes too late for this line, so only the entry has it.
    app.pad.insert_text("x").unwrap();
    deliver(&mut app, &mut jobs);
    frame_of(&mut app, 8_192).0
}

/// A number of more than 40 digits and a sum of more than 20 terms are shown in
/// part in a value and never in what the value depends on.
#[test]
fn nothing_is_left_out_of_a_condition_or_an_assumption() {
    let number = |digits: usize| "1".repeat(digits);
    let fields = |condition: &str, assumptions: &str| {
        items_of_entry(
            "x",
            &format!("function-value\tx\t{condition}\t{assumptions}"),
        )
    };
    for digits in [41, 60, 120] {
        // One condition, several of them, and conditions with an assumption.
        let one = |digits| fields(&format!("{} != 0", number(digits)), "-");
        assert_eq!(one(digits) - one(40), digits - 40);
        let several = |digits| fields(&format!("and(x != 1, {} != 0)", number(digits)), "-");
        assert_eq!(several(digits) - several(40), digits - 40);
        let both = |digits| fields(&format!("{} != 0", number(digits)), "x: real");
        assert_eq!(both(digits) - both(40), digits - 40);
        assert!(both(digits) > one(digits));
    }
    let sum = |terms: usize| fields(&format!("{} != 0", vec!["x"; terms].join(" + ")), "-");
    assert_eq!(sum(60) - sum(20), 2 * 40);
    // Assumptions alone, one and many: a word and "x: real" for each of them.
    let assumed = |count: usize| fields("-", &vec!["x: real"; count].join(", "));
    let more = assumed(3) - assumed(2);
    assert!(more >= "andx:real".len() && assumed(2) > assumed(1));
    assert_eq!(assumed(15) - assumed(3), 12 * more);
    // The value has a mark and a note.
    let value = |digits| items_of_entry("x", &format!("function-value\t{}\t-\t-", number(digits)));
    assert_eq!(value(41), value(40) + 20 + 1 + "21digits".len() - 40);
}

/// What draws more than its share is a line of text, a condition too.
#[test]
fn a_condition_beyond_its_share_is_a_line_of_text() {
    let one = |digits| {
        let condition = format!("{} != 0", "1".repeat(digits));
        items_of_entry("x", &format!("function-value\tx\t{condition}\t-"))
    };
    let most = (150..170)
        .rev()
        .find(|digits| one(*digits) - one(40) == digits - 40);
    let most = most.unwrap();
    assert!(most > 160, "{most}");
    assert_eq!(one(most + 1), one(4_000));
}

/// The largest model's frame fits one display list: the history has its most
/// entries, each with a formula, a value and a condition that draw nearly what
/// they may, the result view shows a result at its bound, and the input line a
/// formula at its own, half as many empty fractions as a line can hold. A line
/// full of them is shown as text.
/// The result view shows first a resource limit whose parameter name is made of
/// U+07FF, two bytes that are escaped as seven characters, the most glyphs for a
/// byte that an output line of kalyx can give, since it holds no ASCII control
/// character, and then a condition in two dimensions that draws nearly the most
/// items that a formula may. The surface is as large as a buffer can be, and high
/// enough that every entry is in view; a control draws all of its text, also
/// beyond the right edge of the surface, where the frame clips it.
#[test]
fn the_largest_frame_fits_one_display_list() {
    let name: String = std::iter::repeat_n('\u{7ff}', 2_100).collect();
    let rest = format!("ResourceLimit\t-\tParameter({name})\t-\t10\tUsed(11)\t-");
    let limit = (
        OutcomeKind::ResourceLimit,
        ErrorClass::Outcome,
        "error",
        rest.as_str(),
    );
    // Each condition is a long number, a sign and a 0. Three hundred items are
    // left for the heads of the lines and for the value, of whose terms most are
    // left out.
    let conditions = 24;
    let digits = "1".repeat((MAX_MATH_ITEMS - 300) / conditions - 2);
    let conditions = vec![format!("{digits} != 0"); conditions].join(", ");
    let terms: Vec<String> = (2..102).map(|power| format!("x^{power}")).collect();
    let terms = terms.join(" + ");
    let formula = format!("function-value\t{terms}\tand({conditions})\t-");

    // An entry with the name of its operation, a formula and a value of 279 items
    // and a condition of 170 with the word before it.
    let sum = vec!["1234567890123"; 20].join("+");
    let digits = "1".repeat(165);
    let entry = format!("function-value\t{sum}\t{digits} != 0\t-");
    // They all stand on one line each.
    const ENTRY: usize = 279 + 279 + 170;
    const _: () = assert!(ENTRY < MAX_ENTRY_ITEMS);

    for (formula, least) in [(None, 58_000), (Some(formula), 60_000)] {
        let (mut app, mut jobs) = calculator();
        match &formula {
            Some(formula) => submit(&mut app, &mut jobs, "x", answer(formula), None),
            None => submit(&mut app, &mut jobs, "x", limit, None),
        };
        deliver(&mut app, &mut jobs);
        app.operation = Operation::DiffX;
        for _ in 0..MAX_HISTORY_ENTRIES {
            submit(&mut app, &mut jobs, &sum, answer(&entry), None);
            // The result comes too late for this line, so only the entry has it.
            app.pad.insert_text("x").unwrap();
            deliver(&mut app, &mut jobs);
        }
        app.pad.clear().unwrap();
        if formula.is_some() {
            let _ = Runtime::new().dispatch_command(
                &mut app,
                &Command {
                    id: NEXT_OMISSION,
                    text: None,
                },
                MonoTime::ZERO,
            );
            assert!(app.result_reading().omission().is_some());
        }
        app.notice = Some(Notice::Refused(Rejected::TooDeep));
        let fractions = empty_fractions(11).snapshot();
        let time = MonoTime::ZERO;
        let add = |app: &mut Calc| {
            let line = fractions.line();
            app.pad.insert_fragment_at(&fractions, line, time).unwrap();
        };
        add(&mut app);
        let record = app.record();
        let results = if formula.is_some() { 2 } else { 1 };
        assert_eq!(record.len(), 3 + results + 2 * MAX_HISTORY_ENTRIES);
        if formula.is_some() {
            assert!(
                record[2].starts_with("result function-value ("),
                "{record:?}"
            );
        } else {
            assert!(record[2].len() > 14_000, "{}", record[2].len());
        }

        let [most_items, most_commands] = LARGEST_FRAME;
        let (items, commands) = frame_of(&mut app, 4_096);
        assert!(items <= most_items, "{items} items");
        assert!(commands <= most_commands, "{commands} commands");
        // Every control was drawn: the glyphs of the texts, those of the
        // formulas and the marks of the holes. Nothing is left out of an entry.
        let entries = std::mem::take(&mut app.entries);
        let (others, _) = frame_of(&mut app, 4_096);
        app.entries = entries;
        let drawn = items - others;
        assert!(drawn >= MAX_HISTORY_ENTRIES * ENTRY, "{drawn} items");
        assert!(items > least, "{items} items, not {least}");
        // A line, two frames and the sign between two of them for each fraction.
        assert!(commands > 4 * 2_048, "{commands} commands");

        // Twice as many, which are as much as a line holds.
        add(&mut app);
        let line = app.pad.line().items().len();
        assert_eq!(line, kosmo_sdk::kosmo_math_model::MAX_ITEMS);
        let (items, commands) = frame_of(&mut app, 4_096);
        assert!(items <= most_items, "{items} items");
        assert!(commands <= most_commands, "{commands} commands");
    }
}

#[test]
fn an_entry_that_leaves_the_history_is_no_longer_selected() {
    let (mut app, mut jobs) = calculator();
    let mut add = |app: &mut Calc| {
        let id = submit(app, &mut jobs, "1", value("1"), None);
        deliver(app, &mut jobs);
        id
    };
    let ids: Vec<GroupId> = (0..MAX_HISTORY_ENTRIES).map(|_| add(&mut app)).collect();
    // The oldest entry makes room for a new one.
    for (at, left) in [(0, None), (2, Some(ids[2]))] {
        app.set_focused_history_entry(Some(ids[at]));
        assert_eq!(app.focused_history_entry(), Some(ids[at]));
        add(&mut app);
        assert_eq!(app.focused_history_entry(), left);
    }
}

/// An entry draws no more than its share, the selected one with its ground too,
/// whether it is made of characters, of fraction lines, of high brackets that are
/// put together from pieces, or of conditions, and also when it shows an error.
#[test]
fn an_entry_draws_no_more_than_its_share() {
    let digits = vec!["1234567890123"; 20].join("+");
    let lines = vec!["(1/2)/(3/4)"; 20].join("+");
    let high = (2..9).fold("1/x".to_string(), |inner, n| format!("({inner})^{n}/x"));
    let brackets = vec![high.as_str(); 20].join("+");
    let condition = (1..40)
        .map(|n| format!("1/(x+{n}) != 1/{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let long = format!("{} != 0", "1".repeat(4_000));
    let name: String = std::iter::repeat_n('\u{7ff}', 2_100).collect();
    let error = format!("ResourceLimit\t-\tParameter({name})\t-\t10\tUsed(11)\t-");
    let given = |value: &str, condition: &str| format!("function-value\t{value}\t{condition}\t-");
    let values = [
        (&digits, given(&digits, &long)),
        (&lines, given(&lines, "x != 0")),
        (&brackets, given(&brackets, &format!("and({condition})"))),
        (&digits, given("x", &format!("and({condition})"))),
    ];
    let cases = values
        .iter()
        .map(|(line, value)| (line.as_str(), answer(value)));
    let error = (
        OutcomeKind::ResourceLimit,
        ErrorClass::Outcome,
        "error",
        error.as_str(),
    );
    for (line, reported) in cases.chain([(lines.as_str(), error)]) {
        let (mut app, mut jobs) = calculator();
        app.operation = Operation::DiffX;
        let (no_items, no_commands) = frame_of(&mut app, 4_096);
        submit(&mut app, &mut jobs, line, reported, None);
        app.pad.insert_text("x").unwrap();
        deliver(&mut app, &mut jobs);
        app.pad.clear().unwrap();
        app.move_in_history(FocusPlace::Line, HistoryMove::Older);
        assert!(app.focused_history_entry().is_some());
        let (items, commands) = frame_of(&mut app, 4_096);
        let drawn = (items - no_items, commands - no_commands);
        assert!(
            drawn.0 <= MAX_ENTRY_ITEMS && drawn.1 <= MAX_ENTRY_COMMANDS,
            "{line}: {drawn:?}"
        );
    }
}

/// The parts of the window besides the input line, the result and the history
/// draw no more than their share, even together with an empty line, an empty
/// result and an entry of one character.
#[test]
fn the_other_parts_of_the_window_draw_little() {
    let [.., [most_items, most_commands]] = LARGEST_PARTS;
    for locale in [Locale::En, Locale::De] {
        for notice in 0..NOTICES {
            let (mut app, mut jobs, notices) = notices(locale);
            submit(&mut app, &mut jobs, "x", value("x"), Some(Gate::Finished));
            app.set_progress_phase(Some(40));
            app.pad.clear().unwrap();
            show(&mut app, &notices, Some(notice));
            let (items, commands) = largest_frame(&mut app);
            let what = format!("{:?} in {locale:?}", app.notice());
            assert!(items <= most_items, "{what}: {items} items");
            assert!(commands <= most_commands, "{what}: {commands} commands");
        }
    }
}

/// The text size and the contrast belong to the drawing alone: the result is
/// set again from the value that the calculator holds, and no job runs for it.
#[test]
fn a_change_of_the_text_size_or_the_contrast_sets_the_result_again_and_submits_nothing() {
    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, "1/3+1/6", value("1/2"), None);
    deliver(&mut app, &mut jobs);
    let before = app.record();

    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let window = PixelSize::new(800, 600).unwrap();
    let mut runtime = Runtime::new();
    let mut digits = Vec::new();
    // Four steps go through all sizes and back to the first one.
    let steps = [
        CYCLE_FONT_TIER,
        CYCLE_FONT_TIER,
        CYCLE_FONT_TIER,
        CYCLE_FONT_TIER,
        TOGGLE_HIGH_CONTRAST,
    ];
    for step in std::iter::once(None).chain(steps.map(Some)) {
        if let Some(id) = step {
            let command = Command { id, text: None };
            let effects = runtime.dispatch_command(&mut app, &command, MonoTime::ZERO);
            execute(&mut jobs, effects.unwrap());
        }
        let mut round = runtime.round(&mut app, Input::new(MonoTime::ZERO));
        execute(&mut jobs, round.take_effects());
        let tokens = Tokens::for_appearance(app.appearance());
        let layout = LayoutInput::new(&mut fonts, 0, tokens).surface(SurfaceId::new(1), window);
        let output = round.finish_with(&app, layout);
        let [(_, list, _)] = &output.frames[..] else {
            panic!("{step:?}: {} frames", output.frames.len());
        };
        // The input line, the result and the entry of the history are drawn in the
        // math font. The second run is that of the 1 and the 2 of the fraction,
        // which the result would not have as a line of text.
        let runs: Vec<_> = list
            .commands()
            .iter()
            .filter_map(|command| match command {
                Drawn::Glyphs {
                    font,
                    size,
                    color,
                    glyphs,
                } if *font == MATH => Some((*size, *color, glyphs.len())),
                _ => None,
            })
            .collect();
        let [_, (size, color, 2), ..] = runs[..] else {
            panic!("{step:?}: {runs:?}");
        };
        digits.push((size, color));
    }
    let larger = |pair: &[(Fx, _)]| pair[0].0 < pair[1].0;
    assert!(digits[..4].windows(2).all(larger), "{digits:?}");
    assert_eq!(digits[4], digits[0]);
    assert_ne!(digits[5].1, digits[4].1);

    // The one job is that of the line, and its result is still the current one.
    assert_eq!(jobs.layer().backend().received(), 1);
    assert_eq!(app.record(), before);
}

#[test]
fn execute_goes_to_the_first_hole_of_an_unfinished_line() {
    for (text, cursor) in [
        // The first of two holes, not the nearest one.
        ("1+*2/", 2),
        ("2x", 1),
        ("sin(x", 5),
        ("piecewise(x, 1, 2)", 11),
        // What is wrong is no hole, so the cursor stays at the end.
        ("1+*2)", 5),
    ] {
        let (mut app, _jobs) = calculator();
        let mut runtime = Runtime::new();
        app.pad.insert_text(text).unwrap();
        let before = app.pad.line().snapshot();
        let execute = Command {
            id: EVALUATE_SELECTION,
            text: None,
        };
        let effects = runtime.dispatch_command(&mut app, &execute, MonoTime::from_nanos(1));
        // Nothing is submitted, and the line does not change.
        assert!(effects.unwrap().is_empty(), "{text}");
        assert!(!app.can_evaluate(), "{text}");
        assert_eq!(app.pad.line().snapshot(), before, "{text}");
        assert_eq!(app.pad.line().cursor().index, cursor, "{text}");
    }
}

#[test]
fn ctrl_z_ctrl_y_ctrl_shift_z_and_focus_out_drive_time_grouped_undo() {
    let (mut app, _jobs) = calculator();
    let surface = SurfaceId::new(1);
    let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut runtime = Runtime::new();

    let ms = |n: u64| MonoTime::from_nanos(n * 1_000_000);
    let key_event = |usage: u16, meaning: KeyMeaning, mods: u16, time: MonoTime| Event::Key {
        surface,
        stamp: stamp1,
        event: KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning,
            mods: ModSet::from_bits(mods),
            action: KeyAction::Press,
            time,
            synthetic: false,
        },
    };

    let mut focus_in = Input::new(ms(1));
    focus_in.events.push(Event::FocusIn {
        surface,
        stamp: stamp1,
    });
    let _ = runtime.round(&mut app, focus_in).finish(&app);

    // Group 1: "1+2" typed within 500 ms merges into one undo group.
    for (usage, ch, t) in [(0x1e, '1', 10), (0x2e, '+', 50), (0x1f, '2', 90)] {
        let mut input = Input::new(ms(t));
        input
            .events
            .push(key_event(usage, KeyMeaning::Char(ch), 0x00, ms(t)));
        let _ = runtime.round(&mut app, input).finish(&app);
    }
    assert_eq!(app.record()[1], "input 1+2 cursor 3");
    assert_eq!(app.scratchpad().undo_len(), 1);
    assert!(app.scratchpad().is_undo_group_open());

    // FocusOut closes the active group, so typing '+' at 120 ms (30 ms <= 500 ms)
    // opens a second group instead of merging into "1+2".
    let mut focus_out = Input::new(ms(100));
    focus_out.events.push(Event::FocusOut {
        surface,
        stamp: stamp1,
    });
    let _ = runtime.round(&mut app, focus_out).finish(&app);
    assert!(!app.scratchpad().is_undo_group_open());

    let stamp2 = Stamp::new(Epoch::new(1), FocusGen::new(2));
    let mut refocus = Input::new(ms(110));
    refocus.events.push(Event::FocusIn {
        surface,
        stamp: stamp2,
    });
    let _ = runtime.round(&mut app, refocus).finish(&app);

    for (usage, ch, t) in [(0x2e, '+', 120), (0x20, '3', 150)] {
        let mut input = Input::new(ms(t));
        input.events.push(Event::Key {
            surface,
            stamp: stamp2,
            event: KeyEvent {
                usage: HidUsage::new(0x07, usage),
                meaning: KeyMeaning::Char(ch),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: ms(t),
                synthetic: false,
            },
        });
        let _ = runtime.round(&mut app, input).finish(&app);
    }
    assert_eq!(app.record()[1], "input 1+2+3 cursor 5");
    assert_eq!(app.scratchpad().undo_len(), 2);

    let send_cmd =
        |runtime: &mut Runtime<Calc>, app: &mut Calc, usage: u16, ch: char, mods: u16, t: u64| {
            let mut input = Input::new(ms(t));
            input.events.push(Event::Key {
                surface,
                stamp: stamp2,
                event: KeyEvent {
                    usage: HidUsage::new(0x07, usage),
                    meaning: KeyMeaning::Char(ch),
                    mods: ModSet::from_bits(mods),
                    action: KeyAction::Press,
                    time: ms(t),
                    synthetic: false,
                },
            });
            runtime.round(app, input).finish(app)
        };

    // Ctrl+Z undoes "+3" then "1+2".
    let out1 = send_cmd(&mut runtime, &mut app, 0x1d, 'z', 0x01, 200);
    assert!(
        out1.record
            .lines()
            .iter()
            .any(|l| l.ends_with(" handled kosmo.Undo by app"))
    );
    assert_eq!(app.record()[1], "input 1+2 cursor 3");

    let _ = send_cmd(&mut runtime, &mut app, 0x1d, 'z', 0x01, 210);
    assert_eq!(app.record()[1], "input \u{25a1} cursor 0");

    // Ctrl+Y redoes "1+2", and Ctrl+Shift+Z redoes "+3".
    let out2 = send_cmd(&mut runtime, &mut app, 0x1c, 'y', 0x01, 220);
    assert!(
        out2.record
            .lines()
            .iter()
            .any(|l| l.ends_with(" handled kosmo.Redo by app"))
    );
    assert_eq!(app.record()[1], "input 1+2 cursor 3");

    let out3 = send_cmd(&mut runtime, &mut app, 0x1d, 'Z', 0x03, 230);
    assert!(
        out3.record
            .lines()
            .iter()
            .any(|l| l.ends_with(" handled kosmo.Redo by app"))
    );
    assert_eq!(app.record()[1], "input 1+2+3 cursor 5");
}

#[test]
fn palette_try_execute_rejects_disabled_and_stale_focus_gen() {
    let (mut app, _jobs) = calculator();
    let main_surface = SurfaceId::new(1);
    let palette_surface = SurfaceId::new(2);
    let gen1 = EffectiveGen::from_stamp(
        Stamp::new(Epoch::new(1), FocusGen::new(1)),
        Default::default(),
    );
    let gen2 = EffectiveGen::from_stamp(
        Stamp::new(Epoch::new(1), FocusGen::new(2)),
        Default::default(),
    );

    // On a fresh calculator, Undo is disabled and matches query "undo".
    app.attach_command_palette(
        palette_surface,
        MenuTarget::new(main_surface, None, gen1),
        KeyMapProfile::Host,
    );
    app.active_palette
        .as_mut()
        .expect("palette open")
        .open
        .set_query("undo");
    assert_eq!(
        app.try_execute_palette_at(main_surface, gen1),
        Err(MenuExecError::Disabled(UNDO))
    );
    // Disabled execution leaves the palette open.
    assert!(app.active_palette().is_some());
    assert_eq!(
        app.last_palette_error(),
        Some(MenuExecError::Disabled(UNDO))
    );

    // Stale focus generation closes the palette and queues a close request.
    assert_eq!(
        app.try_execute_palette_at(main_surface, gen2),
        Err(MenuExecError::StaleFocusGen {
            expected_surface: main_surface,
            expected_gen: gen1,
            actual_surface: main_surface,
            actual_gen: gen2,
        })
    );
    assert!(app.active_palette().is_none());
    assert_eq!(app.take_palette_close_request(), Some(palette_surface));
}

#[test]
fn palette_sync_focus_and_surface_loss_lifecycle() {
    let (mut app, _jobs) = calculator();
    let main_surface = SurfaceId::new(1);
    let palette_surface = SurfaceId::new(2);
    let gen1 = EffectiveGen::from_stamp(
        Stamp::new(Epoch::new(1), FocusGen::new(1)),
        Default::default(),
    );
    let gen2 = EffectiveGen::from_stamp(
        Stamp::new(Epoch::new(1), FocusGen::new(2)),
        Default::default(),
    );

    app.attach_command_palette(
        palette_surface,
        MenuTarget::new(main_surface, None, gen1),
        KeyMapProfile::Host,
    );
    assert!(!app.sync_focus(main_surface, gen1));
    assert!(app.active_palette().is_some());

    assert!(app.sync_focus(main_surface, gen2));
    assert!(app.active_palette().is_none());
    assert!(matches!(
        app.last_palette_error(),
        Some(MenuExecError::StaleFocusGen { .. })
    ));
    assert_eq!(app.take_palette_close_request(), Some(palette_surface));

    // SurfaceLost clears palette state without queueing a redundant destroy RPC.
    app.attach_command_palette(
        palette_surface,
        MenuTarget::new(main_surface, None, gen2),
        KeyMapProfile::Host,
    );
    assert!(app.clear_lost_surface(palette_surface));
    assert!(app.active_palette().is_none());
    assert_eq!(app.pending_palette_close_request(), None);

    // Explicit close_command_palette queues a close request.
    app.attach_command_palette(
        palette_surface,
        MenuTarget::new(main_surface, None, gen2),
        KeyMapProfile::Host,
    );
    app.close_command_palette();
    assert!(app.active_palette().is_none());
    assert_eq!(app.take_palette_close_request(), Some(palette_surface));
}

#[test]
fn palette_query_ctrl_z_and_down_navigation_preserve_calculator_scratchpad() {
    let (mut app, _jobs) = calculator();
    let mut runtime = Runtime::new();
    let main_surface = SurfaceId::new(1);
    let palette_surface = SurfaceId::new(2);
    let main_stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let palette_stamp = Stamp::new(Epoch::new(1), FocusGen::new(2));
    let ms = |m: u64| MonoTime::from_nanos(m * 1_000_000);

    // Seed the calculator scratchpad with "1+2".
    let mut focus = Input::new(ms(0));
    focus.events.push(Event::FocusIn {
        surface: main_surface,
        stamp: main_stamp,
    });
    let _ = runtime.round(&mut app, focus).finish(&app);
    for (usage, ch, t) in [(0x1e, '1', 10), (0x2e, '+', 20), (0x1f, '2', 30)] {
        let mut input = Input::new(ms(t));
        input.events.push(Event::Key {
            surface: main_surface,
            stamp: main_stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, usage),
                meaning: KeyMeaning::Char(ch),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: ms(t),
                synthetic: false,
            },
        });
        let _ = runtime.round(&mut app, input).finish(&app);
    }
    assert_eq!(app.record()[1], "input 1+2 cursor 3");
    let undo_len_before = app.scratchpad().undo_len();

    // Attach palette on its own surface, rebuild its surface view, and focus it.
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).expect("bundled fonts");
    let main_px = PixelSize::new(480, 200).unwrap();
    let pal_px = PixelSize::new(360, 160).unwrap();
    let gen1 = EffectiveGen::from_stamp(main_stamp, Default::default());
    app.attach_command_palette(
        palette_surface,
        MenuTarget::new(main_surface, None, gen1),
        KeyMapProfile::Host,
    );
    runtime.mark_view_dirty();
    let mut pfocus = Input::new(ms(100));
    pfocus.events.push(Event::FocusIn {
        surface: palette_surface,
        stamp: palette_stamp,
    });
    let _ = runtime.round(&mut app, pfocus).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS)
            .surface(main_surface, main_px)
            .surface(palette_surface, pal_px),
    );

    // Type 'u' into Part::PaletteQuery, advance selection with Down, then undo query with Ctrl+Z.
    let mut type_u = Input::new(ms(110));
    type_u.events.push(Event::Key {
        surface: palette_surface,
        stamp: palette_stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x18),
            meaning: KeyMeaning::Char('u'),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: ms(110),
            synthetic: false,
        },
    });
    let _ = runtime.round(&mut app, type_u).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS)
            .surface(main_surface, main_px)
            .surface(palette_surface, pal_px),
    );
    assert_eq!(app.active_palette().unwrap().query().text(), "u");
    let first_selected = app.active_palette().unwrap().open().selected_index();

    let mut down = Input::new(ms(120));
    down.events.push(Event::Key {
        surface: palette_surface,
        stamp: palette_stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x51),
            meaning: KeyMeaning::Named(NamedKey::DOWN),
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: ms(120),
            synthetic: false,
        },
    });
    let _ = runtime.round(&mut app, down).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS)
            .surface(main_surface, main_px)
            .surface(palette_surface, pal_px),
    );
    assert_ne!(
        app.active_palette().unwrap().open().selected_index(),
        first_selected,
        "Down arrow in live palette must advance selection"
    );

    // Ctrl+Z inside Part::PaletteQuery undoes the query text only; calculator scratchpad is untouched.
    let mut undo = Input::new(ms(130));
    undo.events.push(Event::Key {
        surface: palette_surface,
        stamp: palette_stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x1d),
            meaning: KeyMeaning::Char('z'),
            mods: ModSet::from_bits(0x01),
            action: KeyAction::Press,
            time: ms(130),
            synthetic: false,
        },
    });
    let _ = runtime.round(&mut app, undo).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS)
            .surface(main_surface, main_px)
            .surface(palette_surface, pal_px),
    );
    assert_eq!(app.active_palette().unwrap().query().text(), "");
    assert_eq!(app.record()[1], "input 1+2 cursor 3");
    assert_eq!(app.scratchpad().undo_len(), undo_len_before);
}

/// A context menu of the calculator's shape: five commands, of which the first
/// `reasons` say why they are disabled, a submenu between separators, and two
/// commands.
fn menu_of(reasons: usize) -> MenuModel {
    let command = |nth: usize| {
        let state = CommandState::new(UNDO, "Undo");
        if nth < reasons {
            MenuItem::action(state.disabled_because("Nothing to undo"))
        } else {
            MenuItem::action(state)
        }
    };
    let mut items: Vec<MenuItem> = (0..5).map(command).collect();
    items.extend([
        MenuItem::Separator,
        MenuItem::submenu("Operation", true, Vec::new()),
        MenuItem::Separator,
        command(5),
        command(6),
    ]);
    MenuModel::new("Calculator", items).unwrap()
}

/// At the standard font tier 21 pixels are above the first row and 4 below the
/// last, a row and the gap after it take 30, a separator 4, and a reason 15.
#[test]
fn the_menu_scrolls_by_the_rows_and_the_reasons_down_to_the_selected_row() {
    for (reasons, offsets) in [
        (0, [(0, 0), (3, 0), (4, 0), (6, 25), (8, 59), (9, 89)]),
        (5, [(0, 0), (3, 21), (4, 66), (6, 100), (8, 134), (9, 164)]),
    ] {
        let model = menu_of(reasons);
        for (row, px) in offsets {
            assert_eq!(
                menu_scroll_offset(model.items(), Some(row), Appearance::STANDARD, 184),
                Fx::from_units(px * 64),
                "row {row} with {reasons} reasons"
            );
        }
    }
    // An enabled command that still carries a reason does not show it.
    let enabled = CommandState::new(UNDO, "Undo")
        .disabled_because("Nothing to undo")
        .enabled(true);
    let model = MenuModel::new("Calculator", vec![MenuItem::action(enabled); 6]).unwrap();
    assert_eq!(
        menu_scroll_offset(model.items(), Some(5), Appearance::STANDARD, 184),
        Fx::from_units(21 * 64)
    );
}

/// At the standard font tier 51 pixels are above the first option and 4 below
/// the last, an option and the gap after it take 26, and a reason 15. In the order of
/// the ids, which the palette of the calculator changes, the options 0, 1, 2, 21, 22,
/// 29, 30, 33, 35 to 38, 40, 43 and 45 have a reason on a new calculator.
#[test]
fn the_palette_scrolls_by_the_options_and_the_reasons_down_to_the_selected_option() {
    let (app, _jobs) = calculator();
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let target = MenuTarget::new(
        SurfaceId::new(1),
        None,
        EffectiveGen::from_stamp(stamp, Default::default()),
    );
    let with_reasons = app.palette_commands(KeyMapProfile::Host);
    let without = with_reasons
        .iter()
        .map(|state| state.clone().enabled(true))
        .collect();
    for (commands, offsets) in [
        (without, [(0, 0), (3, 0), (4, 1), (23, 495), (45, 1067)]),
        (
            with_reasons,
            [(0, 0), (2, 0), (3, 20), (13, 280), (45, 1292)],
        ),
    ] {
        let model = CommandPaletteModel::new("Command Palette", commands);
        for (option, px) in offsets {
            let mut open = OpenPalette::open(model.clone(), target);
            for _ in 0..option {
                open.handle_nav(MENU_NEXT);
            }
            assert_eq!(open.selected_index(), Some(option));
            assert_eq!(
                palette_scroll_offset(&open, Appearance::STANDARD, 184),
                Fx::from_units(px * 64),
                "option {option}"
            );
        }
    }
}

/// The entries of an open list are those of the moment when it opened, so a
/// command that they show enabled can be blocked when the user chooses it.
#[test]
fn clear_line_from_a_palette_that_opened_before_the_line_was_emptied_does_nothing() {
    let (mut app, _jobs) = calculator();
    app.pad.insert_text("1").unwrap();
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    app.attach_command_palette(
        SurfaceId::new(2),
        MenuTarget::new(
            SurfaceId::new(1),
            None,
            EffectiveGen::from_stamp(stamp, Default::default()),
        ),
        KeyMapProfile::Host,
    );
    let list = &mut app.active_palette.as_mut().unwrap().open;
    list.set_query("clear line");
    assert!(list.selected_state().unwrap().enabled);
    app.pad.clear().unwrap();

    let mut runtime = Runtime::new();
    let mut run = |app: &mut Calc, id: CommandId| {
        let command = Command { id, text: None };
        runtime.dispatch_command(app, &command, MonoTime::ZERO)
    };
    assert!(run(&mut app, MENU_ACTIVATE).is_some());
    assert_eq!(app.last_palette_command(), Some(CLEAR_LINE));
    assert!(!app.take_dialog_open_request());

    app.pad.insert_text("1").unwrap();
    assert!(run(&mut app, CLEAR_LINE).is_some());
    assert!(app.take_dialog_open_request());
}

/// A calculator whose line is `1`, run in rounds as its window runs it: a round
/// takes the receipts of the round before and the reports that have arrived.
struct Driven {
    app: Calc,
    jobs: Jobs<ControllableBackend>,
    runtime: Runtime<Calc>,
    receipts: Vec<Receipt<Jobs<ControllableBackend>>>,
    /// The number of submissions that the job layer has refused.
    refused: usize,
    time: u64,
}

impl Driven {
    fn new() -> Driven {
        let (mut app, jobs) = calculator();
        app.pad.insert_text("1").unwrap();
        let mut driven = Driven {
            app,
            jobs,
            runtime: Runtime::new(),
            receipts: Vec::new(),
            refused: 0,
            time: 0,
        };
        driven.round(vec![Event::FocusIn {
            surface: SurfaceId::new(1),
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
        }]);
        driven
    }

    /// Runs one round with `events`, and says whether the next one comes by
    /// itself, to look for reports.
    fn round(&mut self, events: Vec<Event>) -> bool {
        self.time += 1;
        let time = MonoTime::from_nanos(self.time);
        let mut input = Input::new(time);
        input.receipts = std::mem::take(&mut self.receipts);
        input.events = events;
        input.unfinished_jobs = self.jobs.take_reports(&mut input.reports);
        let mut round = self.runtime.round(&mut self.app, input);
        self.receipts = execute(&mut self.jobs, round.take_effects());
        let receipts = self.receipts.iter();
        self.refused += receipts
            .filter(|receipt| matches!(receipt, Receipt::Rejected(_)))
            .count();
        let output = round.finish(&self.app);
        output.next_deadline == Some(time.saturating_add_nanos(JOB_POLL_INTERVAL))
    }

    /// Presses Execute, or Cancel when `cancel` is set, `times` times in one
    /// round, and runs the round after it.
    fn press(&mut self, cancel: bool, times: usize) {
        let (usage, name) = if cancel {
            (0x29, NamedKey::CANCEL)
        } else {
            (0x28, NamedKey::EXECUTE)
        };
        let key = Event::Key {
            surface: SurfaceId::new(1),
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
            event: KeyEvent {
                usage: HidUsage::new(0x07, usage),
                meaning: KeyMeaning::Named(name),
                mods: ModSet::from_bits(0),
                action: KeyAction::Press,
                time: MonoTime::from_nanos(self.time + 1),
                synthetic: false,
            },
        };
        self.round(vec![key; times]);
        self.round(Vec::new());
    }

    /// Submits the line `times` times, each in a round of its own.
    fn submit(&mut self, times: usize) {
        for _ in 0..times {
            self.press(false, 1);
        }
    }

    /// Lets the job of submission order `order` go on to its end.
    fn end(&mut self, order: usize) {
        self.jobs
            .layer_mut()
            .controllable()
            .plan(order, Plan::new());
    }

    /// The reason for which the command `id` is shown disabled, or `None` when
    /// it is enabled.
    fn reason(&self, id: CommandId) -> Option<String> {
        let states = self.app.command_states(KeyMapProfile::Host);
        let state = states.into_iter().find(|state| state.id == id).unwrap();
        assert_eq!(state.enabled, state.reason.is_none(), "{id}");
        state.reason
    }

    /// The jobs that the backend was told to cancel, in that order.
    fn cancels(&self) -> Vec<u64> {
        let cancels = self.jobs.layer().backend().cancels();
        cancels.iter().map(|job| job.get()).collect()
    }
}

/// The reason of `Evaluate` when no place is free.
const NO_ROOM: Option<&str> = Some("Too many calculations at once");

#[test]
fn cancel_goes_to_an_older_submission_that_still_runs() {
    let mut calc = Driven::new();
    // Job 1 runs until it is released; job 2 ends first.
    let held = Plan::new().gate(Gate::Between(0), Release::Manual);
    calc.jobs.layer_mut().controllable().plan(0, held);
    calc.submit(2);
    calc.end(1);
    calc.round(Vec::new());
    assert_eq!(calc.app.record()[5], "entry 2 job 1: eval 1 => pending");

    assert!(calc.app.has_running_job());
    assert_eq!(calc.reason(CANCEL_JOB), None);
    calc.press(true, 1);
    assert_eq!(calc.cancels(), [1]);
    let controllable = calc.jobs.layer_mut().controllable();
    controllable.release(0, Gate::Between(0));
    calc.round(Vec::new());
    assert_eq!(
        calc.app.record()[5],
        "entry 2 job 1: eval 1 => internal error (source 1, settings 0): the job was cancelled"
    );
    assert!(!calc.app.has_running_job());
}

#[test]
fn every_operation_submits_as_many_jobs_as_it_needs_places() {
    for operation in Operation::ALL {
        let (mut calc, _jobs) = calculator();
        // A line that could be approximated directly, as far as its operation
        // reads an expression.
        let line = match operation.start() {
            Start::Condition => "2>0",
            _ => "2",
        };
        calc.pad.insert_text(line).unwrap();
        calc.operation = operation;
        assert!(calc.submission().is_some(), "{operation:?}");
        assert_eq!(calc.unanswered(), JOBS, "{operation:?}");
    }
}

/// Solving an inequality reads the line as a condition, so an expression alone
/// misses its comparison there, and a comparison is wrong everywhere else.
#[test]
fn a_line_is_complete_or_not_as_the_chosen_operation_reads_it() {
    let incomplete = Some("The line is incomplete or invalid");
    let mut calc = Driven::new();
    calc.app.operation = Operation::IneqX;
    calc.app.pad.clear().unwrap();
    calc.app.pad.insert_text("x^2").unwrap();
    calc.app.pad.move_left();
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), incomplete);
    // The key goes to the place of the comparison and submits nothing.
    calc.submit(1);
    let shown = ["operation ineq x", "input x^2\u{25a1} cursor 3"];
    assert_eq!(calc.app.record()[..2], shown);
    assert_eq!(calc.jobs.layer().backend().received(), 0);

    calc.app.pad.insert_text(">2").unwrap();
    assert_eq!(calc.reason(EVALUATE_SELECTION), None);
    calc.submit(1);
    let backend = calc.jobs.layer().backend();
    assert_eq!(backend.received(), 1);
    let request = &backend.request(0).unwrap().requests()[0];
    assert_eq!(
        (request.operation().name(), request.input()),
        ("ineq", "x^2>2")
    );

    // Evaluating finds the same line wrong. It has no hole, so the cursor stays.
    calc.app.operation = Operation::Eval;
    calc.app.pad.move_left();
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), incomplete);
    calc.submit(1);
    let shown = ["operation eval", "input x^2>2 cursor 4"];
    assert_eq!(calc.app.record()[..2], shown);
    assert_eq!(calc.jobs.layer().backend().received(), 1);
}

/// An empty slot is a hole. The first one is that of the slot that is read
/// first: the degree of a root and the value of a piecewise value. A condition
/// misses its comparison.
#[test]
fn execute_goes_to_the_first_hole_in_the_templates() {
    // `<` is the left arrow key, with which the cursor goes into the last slot
    // and from the start of a slot to the end of the one before, and `-` is
    // Backspace.
    for (text, keys, value, path) in [
        ("sqrt(1)", "<-", "sqrt(\u{25a1})", "0.radicand.0"),
        ("abs(1)", "<-", "abs(\u{25a1})", "0.content.0"),
        ("rootn(8, 3)", "<-", "rootn(\u{25a1}, 3)", "0.radicand.0"),
        (
            "rootn(8, 3)",
            "<-<-",
            "rootn(\u{25a1}, \u{25a1})",
            "0.degree.0",
        ),
        (
            "piecewise(x>0, 1, 2)",
            "<-",
            "piecewise(x>0, 1, \u{25a1})",
            "0.otherwise.0",
        ),
        (
            "piecewise(x>0, 1, 2)",
            "<-<--",
            "piecewise(x\u{25a1}, 1, \u{25a1})",
            "0.condition.1",
        ),
    ] {
        let (mut app, _jobs) = calculator();
        let line = Snapshot::read_templates(text, Start::Input).unwrap();
        let line = line.unwrap();
        let read = app
            .pad
            .insert_fragment_at(&line, line.line(), MonoTime::ZERO);
        read.unwrap();
        for key in keys.chars() {
            match key {
                '<' => app.pad.move_left(),
                _ => app.pad.delete_backward().unwrap(),
            }
        }
        app.pad.move_to_end();
        assert_eq!(app.input().value(), value, "{text}");
        let execute = Command {
            id: EVALUATE_SELECTION,
            text: None,
        };
        let mut runtime = Runtime::new();
        let effects = runtime.dispatch_command(&mut app, &execute, MonoTime::from_nanos(1));
        assert!(effects.unwrap().is_empty(), "{text}");
        assert_eq!(app.pad.line().cursor_path(), path, "{text}");
    }
}

/// The name of a function with a template and its `(` become the template, and
/// its commas and its `)` move the cursor through the slots.
#[test]
fn a_typed_function_is_a_template_and_after_an_undo_its_characters() {
    let (mut app, _jobs) = calculator();
    for (keys, value, path) in [
        (
            "piecewise(",
            "piecewise(\u{25a1}, \u{25a1}, \u{25a1})",
            "0.condition.0",
        ),
        ("x>0", "piecewise(x>0, \u{25a1}, \u{25a1})", "0.condition.3"),
        (",x", "piecewise(x>0, x, \u{25a1})", "0.value.1"),
        (",-x)", "piecewise(x>0, x, -x)", "1"),
        (
            "+abs(",
            "piecewise(x>0, x, -x)+abs(\u{25a1})",
            "2.content.0",
        ),
    ] {
        type_keys(&mut app, keys);
        assert_eq!(app.input().value(), value, "{keys}");
        assert_eq!(app.pad.line().cursor_path(), path, "{keys}");
    }
    assert!(!app.can_evaluate());

    // One step back the characters are there. They stay what they are, and with
    // their bracket the line can be submitted.
    assert_eq!(app.pad.undo(), Ok(UndoOutcome::Applied));
    assert_eq!(app.pad.line().cursor_path(), "6");
    type_keys(&mut app, "2)");
    assert_eq!(app.input().value(), "piecewise(x>0, x, -x)+abs(2)");
    assert_eq!(app.pad.line().cursor_path(), "8");
    assert!(app.can_evaluate());
}

/// An inequality can be pasted into the line of the operation that solves it,
/// and into no other. An expression can be pasted into every line.
#[test]
fn a_paste_is_read_as_the_operation_reads_its_line_and_else_as_an_expression() {
    for (operation, text, pasted, line) in [
        (Operation::IneqX, "x>0", Ok(true), "x>0"),
        (Operation::IneqX, "x^2", Ok(true), "x^2\u{25a1}"),
        (
            Operation::Eval,
            "x>0",
            Err(PasteError::ReadBackFailed),
            "\u{25a1}",
        ),
    ] {
        let (mut app, _jobs) = calculator();
        app.operation = operation;
        let target = ClipboardTarget::Formula;
        let guard = app.capture_clipboard_guard(target).unwrap();
        let kind = MIME_KOSMO_MATH_V1;
        let data = ClipboardData::new(kind.to_owned(), text.as_bytes().to_vec());
        let answer = app.apply_clipboard_paste(target, guard, kind, Ok(Some(data)), MonoTime::ZERO);
        assert_eq!(answer, pasted, "{operation:?}: {text}");
        assert_eq!(app.input().value(), line, "{operation:?}: {text}");
    }
}

#[test]
fn the_progress_goes_on_after_the_entry_has_left_the_history() {
    let mut calc = Driven::new();
    let held = Plan::new().gate(Gate::Between(0), Release::Manual);
    calc.jobs.layer_mut().controllable().plan(0, held);
    calc.submit(1);
    let first = calc.app.pad.latest().unwrap();
    calc.app.set_progress_phase(Some(40));
    // As many other submissions as the history has entries come and end.
    for order in 1..=MAX_HISTORY_ENTRIES {
        calc.submit(1);
        calc.end(order);
        calc.round(Vec::new());
    }
    assert!(calc.app.pad.entry(first).is_none());
    assert!(
        calc.app
            .pad
            .history()
            .iter()
            .all(|entry| !entry.is_pending())
    );
    assert!(calc.app.has_running_job());
    assert_eq!(calc.app.progress_phase(), Some(40));
    assert_eq!(calc.reason(CANCEL_JOB), None);

    let controllable = calc.jobs.layer_mut().controllable();
    controllable.release(0, Gate::Between(0));
    calc.round(Vec::new());
    assert!(!calc.app.has_running_job());
    assert_eq!(calc.app.progress_phase(), None);
}

#[test]
fn evaluate_is_disabled_and_says_why_while_no_place_is_free() {
    let mut calc = Driven::new();
    calc.submit(MAX_LIVE_JOBS - 1);
    assert_eq!(calc.reason(EVALUATE_SELECTION), None);
    calc.submit(1);
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), NO_ROOM);
    // The key submits nothing, and changes neither the line nor the history.
    let before = calc.app.record();
    calc.submit(1);
    assert_eq!(calc.jobs.layer().backend().received(), MAX_LIVE_JOBS);
    assert_eq!(calc.app.record(), before);
    // The other commands do not mind, and one end is enough.
    assert_eq!(calc.reason(CANCEL_JOB), None);
    assert_eq!(calc.reason(CLEAR_LINE), None);
    calc.end(3);
    calc.round(Vec::new());
    assert_eq!(calc.reason(EVALUATE_SELECTION), None);
    calc.submit(1);
    assert_eq!(calc.jobs.layer().backend().received(), MAX_LIVE_JOBS + 1);
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), NO_ROOM);
    // An empty line is the nearer reason.
    calc.app.pad.clear().unwrap();
    let reason = calc.reason(EVALUATE_SELECTION);
    assert_eq!(reason.as_deref(), Some("The line is empty"));
}

#[test]
fn two_presses_of_execute_in_one_round_submit_only_what_has_a_place() {
    let mut calc = Driven::new();
    calc.submit(MAX_LIVE_JOBS - 1);
    calc.press(false, 2);
    // The second was not handed out, so there is no refusal to answer it.
    assert_eq!(calc.refused, 0);
    assert_eq!(calc.jobs.layer().backend().received(), MAX_LIVE_JOBS);
    assert_eq!(calc.app.pad.history().len(), MAX_LIVE_JOBS);
    assert!(calc.app.pending.is_empty());

    // With two places free, both go.
    calc.end(0);
    calc.end(1);
    calc.round(Vec::new());
    calc.press(false, 2);
    assert_eq!(calc.jobs.layer().backend().received(), MAX_LIVE_JOBS + 2);
    assert_eq!(calc.app.pad.history().len(), MAX_LIVE_JOBS + 2);
}

#[test]
fn a_cancelled_job_holds_its_place_until_the_backend_is_done_with_it() {
    let mut calc = Driven::new();
    // Job 1 runs, and the other seven wait for it.
    let held = Plan::new().gate(Gate::Between(0), Release::Manual);
    calc.jobs.layer_mut().controllable().plan(0, held);
    calc.submit(MAX_LIVE_JOBS);
    for _ in 1..MAX_LIVE_JOBS {
        calc.press(true, 1);
    }
    assert_eq!(calc.cancels(), [8, 7, 6, 5, 4, 3, 2]);
    // They have ended for the user, but none of their places is free, so the
    // calculator goes on looking for reports.
    let pending = calc
        .app
        .pad
        .history()
        .iter()
        .filter(|entry| entry.is_pending());
    assert_eq!(pending.count(), 1);
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), NO_ROOM);
    assert!(calc.round(Vec::new()));
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), NO_ROOM);

    // The places come back without anything that the user does, also while
    // nothing is left to run.
    let controllable = calc.jobs.layer_mut().controllable();
    controllable.release(0, Gate::Between(0));
    assert!(calc.round(Vec::new()));
    assert!(!calc.app.has_running_job());
    assert_eq!(calc.reason(EVALUATE_SELECTION), None);
    calc.submit(1);
    assert_eq!(calc.reason(EVALUATE_SELECTION).as_deref(), NO_ROOM);
    for order in 1..=MAX_LIVE_JOBS {
        assert!(calc.round(Vec::new()), "{order}");
        calc.end(order);
    }
    assert!(!calc.round(Vec::new()));
    assert_eq!(calc.reason(EVALUATE_SELECTION), None);
}

#[test]
fn cancel_is_disabled_and_says_why_while_the_job_is_being_cancelled() {
    let mut calc = Driven::new();
    let held = Plan::new().gate(Gate::Between(0), Release::Manual);
    calc.jobs.layer_mut().controllable().plan(0, held);
    calc.submit(1);
    assert_eq!(calc.reason(CANCEL_JOB), None);
    // The second press of the same round finds nothing left to cancel.
    calc.press(true, 2);
    let reason = calc.reason(CANCEL_JOB);
    assert_eq!(
        reason.as_deref(),
        Some("The calculation is being cancelled")
    );
    calc.press(true, 1);
    assert_eq!(calc.cancels(), [1]);
    assert!(calc.app.has_running_job());

    let controllable = calc.jobs.layer_mut().controllable();
    controllable.release(0, Gate::Between(0));
    calc.round(Vec::new());
    let reason = calc.reason(CANCEL_JOB);
    assert_eq!(reason.as_deref(), Some("No calculation is running"));
}

/// What has not ended while a command is tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unfinished {
    /// The job of the latest submission.
    Submission,
    /// A back-computation. Nothing in the calculator starts one yet.
    BackComputation,
}

impl Driven {
    /// Presses the key `meaning` with `mods` in a round of its own.
    fn key(&mut self, meaning: KeyMeaning, mods: u16) {
        let key = Event::Key {
            surface: SurfaceId::new(1),
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning,
                mods: ModSet::from_bits(mods),
                action: KeyAction::Press,
                time: MonoTime::from_nanos(self.time + 1),
                synthetic: false,
            },
        };
        self.round(vec![key]);
        self.round(Vec::new());
    }

    /// Presses `c` with Ctrl.
    fn ctrl(&mut self, c: char) {
        self.key(KeyMeaning::Char(c), 0x01);
    }

    /// The plan of the next job, which gives the value 1 and waits before that when
    /// it is `held`.
    fn plan(&mut self, held: bool) {
        let source = self.app.pad.versions().source.get();
        let line = format!("value\t{source}\t0\t0\t1\n").into_bytes();
        let echoed = EchoedVersions::new(source, 0, 0);
        let mut plan = Plan::new().request(RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(line),
            echoed,
        ));
        if held {
            plan = plan.gate(Gate::Between(0), Release::Manual);
        }
        let order = self.jobs.layer().backend().received();
        self.jobs.layer_mut().controllable().plan(order, plan);
    }

    /// Submits the line, and lets its job end unless it is `held`.
    fn calculate(&mut self, held: bool) -> GroupId {
        self.plan(held);
        self.submit(1);
        self.round(Vec::new());
        self.app.pad.latest().unwrap()
    }

    /// Starts a back-computation for the entry `of`, which does not end.
    fn compute_back(&mut self, of: GroupId) -> GroupId {
        self.plan(true);
        let pad = &mut self.app.pad;
        pad.ask(of, BackColumn::Approximate, 12).unwrap();
        let lines = pad.entry(of).unwrap().lines().clone();
        let input = |_: &Entry, _, _| BackInput::Submit {
            request: Request::new(kosmo_jobs::Operation::Eval, "", "1"),
            lines: lines.clone(),
        };
        let back = pad.next_back_computation(self.jobs.session(), 0, input);
        let id = self.jobs.submit(back.unwrap()).unwrap();
        self.app.pad.accept_back(Ok(id)).unwrap();
        id
    }

    /// A calculator with two entries, of which only `unfinished` has not ended.
    fn with(unfinished: Unfinished) -> Driven {
        let mut calc = Driven::new();
        calc.calculate(false);
        let held = unfinished == Unfinished::Submission;
        let latest = calc.calculate(held);
        if !held {
            calc.compute_back(latest);
        }
        assert_eq!(calc.app.has_running_job(), held);
        assert!(calc.is_unfinished());
        calc
    }

    /// Whether a job of a submission or a back-computation runs that nobody
    /// cancelled.
    fn is_unfinished(&self) -> bool {
        self.app.pad.cancel_target().is_some()
    }

    /// The text of the line.
    fn line(&self) -> String {
        self.app.input().value().to_owned()
    }

    /// Whether the command with the name `name` is enabled and does what it is for,
    /// with something for it to act on, while `unfinished` runs.
    fn takes(name: &str, unfinished: Unfinished) -> bool {
        let mut calc = Driven::with(unfinished);
        let (line, entries) = (calc.line(), calc.app.pad.history().len());
        let enabled = |calc: &Driven, id: CommandId| {
            let states = calc.app.command_states(KeyMapProfile::Host);
            states.iter().any(|state| state.id == id && state.enabled)
        };
        let one = KeyMeaning::Char('1');
        match name {
            // Of the line, and of the history when the line has nothing to undo.
            "Undo" | "Redo" => {
                let mut works = true;
                for of_the_line in [false, true] {
                    if of_the_line {
                        calc.key(one, 0);
                    } else {
                        let oldest = calc.app.pad.history()[0].id();
                        calc.app.run_at_entry(DELETE_ENTRY, oldest, MonoTime::ZERO);
                    }
                    let now = |calc: &Driven| (calc.line(), calc.app.pad.history().len());
                    let changed = now(&calc);
                    assert_ne!(changed, (line.clone(), entries));
                    works &= enabled(&calc, UNDO);
                    calc.ctrl('z');
                    let undone = now(&calc) == (line.clone(), entries);
                    if name == "Undo" {
                        works &= undone;
                        continue;
                    }
                    works &= enabled(&calc, REDO);
                    calc.ctrl('y');
                    works &= now(&calc) == changed;
                    calc.ctrl('z');
                }
                works && calc.is_unfinished()
            }
            "Cut" => {
                calc.key(one, 0);
                calc.ctrl('a');
                let works = enabled(&calc, CUT);
                calc.ctrl('x');
                let Some(request) = calc.app.take_clipboard_write_request() else {
                    return false;
                };
                let ClipboardWriteRequest { target, guard, .. } = request;
                let time = MonoTime::ZERO;
                let done = calc
                    .app
                    .commit_clipboard_write(target, guard, Ok(()), true, time);
                works && done && calc.app.pad.line().items().is_empty() && calc.is_unfinished()
            }
            "Paste" => {
                let _ = calc.app.sync_clipboard_offer(&["text/plain".to_owned()]);
                let works = enabled(&calc, PASTE);
                calc.ctrl('v');
                let Some(request) = calc.app.take_clipboard_paste_request() else {
                    return false;
                };
                let read = calc.app.prepare_clipboard_read(request).unwrap();
                let data = ClipboardData::new("text/plain".to_owned(), b"2".to_vec());
                let done = calc.app.apply_clipboard_paste(
                    read.target,
                    read.guard,
                    &read.wanted_type,
                    Ok(Some(data)),
                    read.time,
                );
                works && done == Ok(true) && calc.line() == line + "2" && calc.is_unfinished()
            }
            "Clear Line" => {
                let works = enabled(&calc, CLEAR_LINE);
                let run = |calc: &mut Driven, id| {
                    let command = Command { id, text: None };
                    let runtime = &mut calc.runtime;
                    let run = runtime.dispatch_command(&mut calc.app, &command, MonoTime::ZERO);
                    assert!(run.is_some(), "{id}");
                };
                run(&mut calc, CLEAR_LINE);
                if !calc.app.take_dialog_open_request() {
                    return false;
                }
                calc.app.open_clear_dialog(SurfaceId::new(2));
                run(&mut calc, DIALOG_ACTIVATE);
                works && calc.app.pad.line().items().is_empty() && calc.is_unfinished()
            }
            "Context Menu" => {
                let works = enabled(&calc, OPEN_CONTEXT_MENU);
                calc.ctrl('m');
                works && calc.app.take_menu_open_request() && calc.is_unfinished()
            }
            "Evaluate" => {
                let works = enabled(&calc, EVALUATE_SELECTION);
                calc.submit(1);
                works && calc.app.pad.history().len() == entries + 1
            }
            name => panic!("no command {name}"),
        }
    }
}

/// The table of the documentation says for seven commands whether they work while a
/// job runs, and each of them does as it says. The page has the same table, which
/// `tests/focus_nav.rs` checks, because a library reads no file.
#[test]
fn what_works_while_a_job_runs_is_what_the_table_says() {
    let table = include_str!("../../tests/data/while-a-job-runs.txt");
    let mut names = Vec::new();
    for row in table.lines().skip(2) {
        let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
        let name = cells[0].trim_matches('`');
        let columns = [Unfinished::Submission, Unfinished::BackComputation];
        for (unfinished, cell) in columns.into_iter().zip(&cells[1..]) {
            let works = Driven::takes(name, unfinished);
            let says = if works { "Works" } else { "Does not work" };
            assert_eq!(says, *cell, "{name}, {unfinished:?}");
        }
        names.push(name.to_owned());
    }
    let expected = [
        "Undo",
        "Redo",
        "Cut",
        "Paste",
        "Clear Line",
        "Context Menu",
        "Evaluate",
    ];
    assert_eq!(names, expected);
    // The page says apart from the table that a job does not block this one either.
    for unfinished in [Unfinished::Submission, Unfinished::BackComputation] {
        assert_eq!(Driven::with(unfinished).reason(CLEAR_HISTORY), None);
    }
}

#[test]
fn cancel_asks_every_job_of_the_latest_submission_to_end() {
    let mut calc = Driven::new();
    // The latest submission has an approximate job, which goes first, and an exact
    // one. An older one runs too.
    calc.calculate(true);
    let (job, variable) = calc.app.operation.request();
    let pad = &mut calc.app.pad;
    let prepared = pad.prepare(calc.jobs.session(), job, variable, Limits::new(), None);
    let approximate = Request::new(kosmo_jobs::Operation::Eval, "", "1");
    let Prepared { group, pending } = prepared.unwrap().with_approximate(approximate);
    let id = calc.jobs.submit(group).unwrap();
    calc.app.pad.accept(pending, Ok(id)).unwrap();
    calc.press(true, 1);
    assert_eq!(calc.cancels(), [2, 3]);
}

#[test]
fn cancel_ends_a_back_computation_and_those_that_wait_when_the_latest_submission_has_ended() {
    let mut calc = Driven::new();
    let older = calc.calculate(false);
    let held = calc.calculate(true);
    let latest = calc.calculate(false);
    assert!(calc.app.pad.entry(held).unwrap().is_pending());
    let back = calc.compute_back(latest);
    let column = BackColumn::Approximate;
    calc.app.pad.ask(older, column, 12).unwrap();
    let queued = calc.app.pad.back_state(older, column);
    assert_eq!(queued, Some(BackState::Queued { digits: 12 }));

    calc.press(true, 1);
    assert_eq!(calc.cancels(), [back.first().get()]);
    assert_eq!(calc.app.pad.back_state(older, column), None);
    // The next one goes on to the submission that still runs.
    calc.press(true, 1);
    let both = [back.first().get(), held.first().get()];
    assert_eq!(calc.cancels(), both);

    // The lists offer it too when nothing else runs.
    let mut calc = Driven::with(Unfinished::BackComputation);
    assert_eq!(calc.reason(CANCEL_JOB), None);
    calc.press(true, 1);
    assert_eq!(calc.cancels().len(), 1);
}

#[test]
fn cancel_ends_the_newest_of_the_older_submissions_last() {
    let mut calc = Driven::new();
    let [oldest, older] = [(); 2].map(|()| calc.calculate(true));
    calc.calculate(false);
    let mut cancelled = Vec::new();
    for id in [older, oldest] {
        calc.press(true, 1);
        cancelled.push(id.first().get());
        assert_eq!(calc.cancels(), cancelled);
    }
}

/// What can happen while numbers are shown in one notation or another.
#[derive(Clone, Copy, Debug)]
enum Happens {
    /// Another number of digits is chosen.
    Digits,
    /// Another notation is chosen.
    Notation,
    /// The line is submitted.
    Submit,
    /// The oldest result that has not come yet comes.
    Result,
    /// The line is edited.
    Edit,
}

/// The calculator, with what it has been told in a test, and what it was not told by
/// the calculator itself: the notation that was chosen and how much was submitted.
struct Told {
    app: Calc,
    jobs: Jobs<ControllableBackend>,
    runtime: Runtime<Calc>,
    chosen: NumberFormat,
    submitted: usize,
    ended: usize,
}

impl Told {
    /// The values of the jobs in the order in which they are submitted.
    const VALUES: [&str; 5] = ["1/3", "22/7", "5/4", "123456789", "-2/3000"];

    /// The calculator with the line `1`.
    fn new() -> Told {
        let (app, jobs) = calculator();
        let mut told = Told {
            app,
            jobs,
            runtime: Runtime::new(),
            chosen: NumberFormat::DEFAULT,
            submitted: 0,
            ended: 0,
        };
        let (surface, stamp) = Told::place();
        let mut input = Input::new(MonoTime::ZERO);
        input.events.push(Event::FocusIn { surface, stamp });
        told.round(input);
        told.press(KeyMeaning::Char('1'));
        told
    }

    fn place() -> (SurfaceId, Stamp) {
        let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
        (SurfaceId::new(1), stamp)
    }

    /// A round without a layout, and one for the receipts of what it submitted.
    fn round(&mut self, input: Input<Jobs<ControllableBackend>>) {
        let mut round = self.runtime.round(&mut self.app, input);
        let effects = round.take_effects();
        round.finish(&self.app);
        let mut input = Input::new(MonoTime::ZERO);
        input.receipts = execute(&mut self.jobs, effects);
        if !input.receipts.is_empty() {
            self.runtime.round(&mut self.app, input).finish(&self.app);
        }
    }

    fn press(&mut self, meaning: KeyMeaning) {
        let (surface, stamp) = Told::place();
        let event = KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning,
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::ZERO,
            synthetic: false,
        };
        let mut input = Input::new(MonoTime::ZERO);
        input.events.push(Event::Key {
            surface,
            stamp,
            event,
        });
        self.round(input);
    }

    fn choose(&mut self, id: CommandId) {
        let command = Command { id, text: None };
        let (runtime, app) = (&mut self.runtime, &mut self.app);
        let effects = runtime.dispatch_command(app, &command, MonoTime::ZERO);
        assert!(effects.unwrap().is_empty(), "{id} submits something");
    }

    fn happens(&mut self, what: Happens) {
        use NumberNotation::{Decimal, Engineering, Fraction, Scientific};
        match what {
            Happens::Digits => {
                let (id, count) = match self.chosen.digits.get() {
                    6 => (DIGITS_10, 10),
                    10 => (DIGITS_12, 12),
                    12 => (DIGITS_30, 30),
                    _ => (DIGITS_06, 6),
                };
                self.choose(id);
                self.chosen.digits = Digits::new(count).unwrap();
                // A fraction has no digits to choose.
                if self.chosen.notation == Fraction {
                    self.chosen.notation = Decimal;
                }
            }
            Happens::Notation => {
                self.choose(NEXT_NOTATION);
                self.chosen.notation = match self.chosen.notation {
                    Fraction => Decimal,
                    Decimal => Scientific,
                    Scientific => Engineering,
                    _ => Fraction,
                };
            }
            Happens::Submit => {
                let source = self.app.pad.versions().source.get();
                let line = format!("value\t{source}\t0\t0\t{}\n", Told::VALUES[self.submitted]);
                let report = RequestReport::new(
                    OutcomeKind::Value,
                    ErrorClass::NoError,
                    Some(line.into_bytes()),
                    EchoedVersions::new(source, 0, 0),
                );
                let plan = Plan::new().request(report);
                let plan = plan.gate(Gate::Finished, Release::Manual);
                let order = self.jobs.layer().backend().received();
                self.jobs.layer_mut().controllable().plan(order, plan);
                self.press(KeyMeaning::Named(NamedKey::EXECUTE));
                self.submitted += 1;
            }
            Happens::Result => {
                if self.ended < self.submitted {
                    let jobs = self.jobs.layer_mut().controllable();
                    jobs.release(self.ended, Gate::Finished);
                    self.ended += 1;
                }
                let mut input = Input::new(MonoTime::ZERO);
                self.jobs.take_reports(&mut input.reports);
                self.round(input);
            }
            Happens::Edit => self.press(KeyMeaning::Char('2')),
        }
    }

    /// The exact number `text` as it is read out in the notation that was chosen.
    fn written(&self, text: &str) -> String {
        match self.chosen.write(text) {
            None => text.to_string(),
            Some(number) if number.is_rounded() => {
                format!("approximately {}", number.linear_text())
            }
            Some(number) => number.linear_text(),
        }
    }

    /// Checks that everything is shown in the notation that was chosen, and that
    /// nothing was computed but what was submitted.
    fn check(&self, what: &[Happens]) {
        let app = &self.app;
        assert_eq!(app.settings().numbers(), self.chosen, "{what:?}");
        assert_eq!(app.result_reading().format(), self.chosen, "{what:?}");
        assert_eq!(self.jobs.layer().backend().received(), self.submitted);
        let versions = app.pad.versions();
        assert_eq!((versions.settings.get(), versions.context.get()), (0, 0));

        assert_eq!(app.entries.len(), self.submitted, "{what:?}");
        for (nth, entry) in app.entries.iter().rev().enumerate() {
            let name = entry.name();
            let value = match nth < self.ended {
                true => format!("): {}", self.written(Told::VALUES[nth])),
                false => " => pending".to_string(),
            };
            assert!(name.ends_with(&value), "{what:?}: {name} without {value}");
        }
        if let Some(item) = app.shown_result() {
            let Content::Value(text) = &item.content else {
                panic!("{item:?}");
            };
            let record = app.record();
            let mut result = record.iter().filter(|line| line.starts_with("result "));
            let value = format!("): {}", self.written(text));
            assert!(
                result.next().unwrap().ends_with(&value),
                "{what:?}: {value}"
            );
            assert_eq!(result.next(), None, "{what:?}");
        }
    }
}

/// Changes of the notation, submissions, results that come late or never, and edits,
/// up to five of them in every order, one after the other.
#[test]
fn whatever_happens_before_and_after_everything_is_shown_in_the_chosen_notation() {
    let all = [
        Happens::Digits,
        Happens::Notation,
        Happens::Submit,
        Happens::Result,
        Happens::Edit,
    ];
    let (mut orders, mut steps, mut results) = (0, 0, 0);
    for length in 1..=5 {
        for order in 0..all.len().pow(length) {
            let place = (0..length).map(|at| order / all.len().pow(at) % all.len());
            let what: Vec<Happens> = place.map(|at| all[at]).collect();
            let mut told = Told::new();
            for (nth, one) in what.iter().enumerate() {
                told.happens(*one);
                told.check(&what[..=nth]);
                steps += 1;
            }
            orders += 1;
            results += told.ended;
        }
    }
    assert_eq!((orders, steps), (3_905, 18_555));
    // In many of them a result comes, and not only before everything else.
    assert!(results > 900, "{results}");
}
