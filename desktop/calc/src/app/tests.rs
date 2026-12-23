use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport, StopReason,
};
use kosmo_sdk::kosmo_platform::PixelSize;
use kosmo_sdk::kosmo_render::{MAX_COMMANDS, MAX_ITEMS};
use kosmo_sdk::kosmo_text::{FontSet, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, MAX_BUFFER_BYTES, MAX_BUFFER_SIDE,
    ModSet, MonoTime, NamedKey,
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
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES).expect("bundled fonts");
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
                menu_scroll_offset(&model, Some(row), Appearance::STANDARD, 184),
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
        menu_scroll_offset(&model, Some(5), Appearance::STANDARD, 184),
        Fx::from_units(21 * 64)
    );
}

/// At the standard font tier 51 pixels are above the first option and 4 below
/// the last, an option and the gap after it take 26, and a reason 15. On a new
/// calculator the options 0, 4, 6, 7 and 9 have a reason.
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
        (without, [(0, 0), (3, 0), (4, 1), (5, 27), (9, 131)]),
        (with_reasons, [(0, 0), (3, 0), (4, 31), (5, 57), (9, 206)]),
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
fn undo_from_a_palette_that_opened_before_a_job_started_does_nothing_while_it_runs() {
    let (mut app, mut jobs) = calculator();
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
    app.active_palette.as_mut().unwrap().open.set_query("undo");
    submit(&mut app, &mut jobs, "1", value("1"), Some(Gate::Between(0)));
    app.pad.insert_text("+2").unwrap();
    assert!(app.scratchpad().can_undo());

    let mut runtime = Runtime::new();
    let mut run = |app: &mut Calc, id: CommandId| {
        let command = Command { id, text: None };
        runtime.dispatch_command(app, &command, MonoTime::ZERO)
    };
    assert!(run(&mut app, MENU_ACTIVATE).is_some());
    assert_eq!(app.last_palette_command(), Some(UNDO));
    assert_eq!(app.record()[1], "input 1+2 cursor 3");

    jobs.layer_mut().controllable().release(0, Gate::Between(0));
    deliver(&mut app, &mut jobs);
    assert!(run(&mut app, UNDO).is_some());
    assert_eq!(app.record()[1], "input 1 cursor 1");
}
