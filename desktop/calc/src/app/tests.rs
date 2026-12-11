use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport, StopReason,
};
use kosmo_sdk::kosmo_platform::PixelSize;
use kosmo_sdk::kosmo_render::{MAX_COMMANDS, MAX_ITEMS};
use kosmo_sdk::kosmo_text::{FontSet, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, MAX_BUFFER_BYTES, MAX_BUFFER_SIDE,
    ModSet, MonoTime,
};
use kosmo_sdk::kosmo_ui::{Event, Input, JobPort, LayoutInput, Runtime, Stamp, SurfaceId, TOKENS};

use super::*;
use crate::{MAX_ENTRY_BYTES, MAX_SHOWN_ENTRIES};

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

type Calc = Calculator<ControllableBackend>;

fn calculator() -> (Calc, Jobs<ControllableBackend>) {
    let jobs = Jobs::new(JobLayer::new(ControllableBackend::new(), Box::new(Still))).unwrap();
    (Calculator::new(jobs.session()), jobs)
}

/// Types `text` into an empty line, submits it with the calculator's
/// operation and accepts it; its job reports the output line of kind
/// `head` with the echoed versions of the submission and the fields
/// `rest`, then waits at `gate` if there is one, until it is released.
fn submit(
    app: &mut Calc,
    jobs: &mut Jobs<ControllableBackend>,
    text: &str,
    (kind, class, head, rest): (OutcomeKind, ErrorClass, &str, &str),
    gate: Option<Gate>,
) -> JobId {
    app.pad.clear().unwrap();
    app.pad.insert_text(text).unwrap();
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
fn value(text: &str) -> (OutcomeKind, ErrorClass, &'static str, &str) {
    (OutcomeKind::Value, ErrorClass::NoError, "value", text)
}

/// Takes the reports of `jobs` and delivers them to `app`.
fn deliver(app: &mut Calc, jobs: &mut Jobs<ControllableBackend>) {
    let mut reports = Vec::new();
    jobs.take_reports(&mut reports);
    for terminal in &reports {
        app.deliver(terminal);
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
    assert_eq!(Operation::Eval.switched(), Operation::DiffX);
    assert_eq!(Operation::DiffX.switched().name(), "eval");
}

#[test]
fn ctrl_d_switches_the_operation_and_back() {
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
    assert_eq!(app.running(), None, "{second} has ended");
}

#[test]
fn the_list_shows_the_newest_entries_newest_first() {
    let (mut app, mut jobs) = calculator();
    let total = MAX_SHOWN_ENTRIES + 2;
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
    assert_eq!(record[3], format!("history {MAX_SHOWN_ENTRIES}"));
    let entries: Vec<&str> = record[4..].iter().map(String::as_str).collect();
    assert_eq!(entries.len(), MAX_SHOWN_ENTRIES);
    assert!(
        entries[0].starts_with(&format!("entry 1 job {total}: eval {total} => ")),
        "{entries:?}"
    );
    assert!(
        entries[MAX_SHOWN_ENTRIES - 1].starts_with("entry 8 job 3: eval 3 => "),
        "{entries:?}"
    );
}

#[test]
fn a_cancelled_job_shows_no_result() {
    let (mut app, mut jobs) = calculator();
    let id = submit(&mut app, &mut jobs, "1", value("1"), Some(Gate::Between(0)));
    deliver(&mut app, &mut jobs);
    assert_eq!(app.running(), Some(id));
    jobs.cancel(&id);
    jobs.layer_mut().controllable().release(0, Gate::Between(0));
    deliver(&mut app, &mut jobs);
    assert_eq!(app.running(), None);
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

/// The largest model's frame fits one display list: the history list
/// shows its most entries, each cut at its bound, the result view its
/// result at its bound, and the input line holds its most items with a
/// hole before each and one at its end. Every result is a resource limit
/// whose parameter name is made of U+07FF, two bytes that are escaped as
/// seven characters, the most glyphs for a byte that an output line of
/// kalyx can give, since it holds no ASCII control character. The surface
/// is the widest within the buffer limits and high enough that every
/// control is visible and drawn; a control draws all of its text, also
/// beyond the right edge of the surface, where the frame clips it.
#[test]
fn the_largest_frame_fits_one_display_list() {
    let (mut app, mut jobs) = calculator();
    let name: String = std::iter::repeat_n('\u{7ff}', 2_100).collect();
    let rest = format!("ResourceLimit\t-\tParameter({name})\t-\t10\tUsed(11)\t-");
    let limit = (
        OutcomeKind::ResourceLimit,
        ErrorClass::Outcome,
        "error",
        rest.as_str(),
    );
    for _ in 0..MAX_SHOWN_ENTRIES {
        submit(&mut app, &mut jobs, "x", limit, None);
        deliver(&mut app, &mut jobs);
    }
    app.pad.clear().unwrap();
    let full = "+".repeat(kosmo_sdk::kosmo_math_model::MAX_ITEMS);
    app.pad.insert_text(&full).unwrap();
    let record = app.record();
    // Each entry is cut and escaped: most of its 896 bytes are U+07FF.
    for line in &record[4..] {
        assert!(line.len() > 3 * MAX_ENTRY_BYTES, "{}", line.len());
    }
    assert_eq!(record.len(), 4 + MAX_SHOWN_ENTRIES);
    assert!(record[2].len() > 14_000, "{}", record[2].len());

    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES).unwrap();
    // The widest buffer, of four bytes per pixel, as high as the buffer
    // limits allow: 8,192 by 2,048.
    let height = MAX_BUFFER_BYTES / 4 / MAX_BUFFER_SIDE;
    let size = PixelSize::new(MAX_BUFFER_SIDE, height).unwrap();
    let surface = SurfaceId::new(1);
    let mut runtime = Runtime::new();
    let output = runtime
        .round(&mut app, Input::new(MonoTime::ZERO))
        .finish_with(
            &app,
            LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
        );
    assert!(output.paint_errors.is_empty(), "{:?}", output.paint_errors);
    let [(_, list, _)] = &output.frames[..] else {
        panic!("one frame: {:?}", output.frames.len());
    };
    let (items, commands) = (list.items(), list.commands().len());
    assert!(items <= MAX_ITEMS, "{items} items");
    assert!(commands <= MAX_COMMANDS, "{commands} commands");
    // Every control was drawn: the glyphs of the texts and the marks of the
    // holes.
    assert!(items > 60_000, "{items} items");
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
