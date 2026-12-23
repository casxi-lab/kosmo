//! Reachability of the calculator's own command (`calc.SwitchOperation`) and
//! conflict-freedom of the combined framework + navigation + calculator
//! binding table.

use kosmo_calc::{BINDINGS, Calculator, Jobs, SWITCH_OPERATION, resources};
use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
use kosmo_sdk::kosmo_jobs::controllable::Plan;
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::{PixelSize, SurfacePort};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::{
    App, Binding, Command, Control, DEFAULT_SCROLL_LINE_STEP, DEVICE_KEY_MAP, DrawContext, Event,
    FOCUS_NAV_BINDINGS, HOST_KEY_MAP, Input, JobPort, Key, Kind, LayoutInput, MINIMAL_KEY_MAP,
    Message, Out, Runtime, SCROLL_BINDINGS, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP,
    SCROLL_UP, Stamp, SurfaceId, TOKENS, View, check_table,
};

#[derive(Default)]
struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<u64, ()> {
        Err(())
    }

    fn cancel(&mut self, _: &u64) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DummyControl;

impl Control<ProbeApp> for DummyControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("probe")
    }

    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

#[derive(Default)]
struct ProbeApp {
    seen: Vec<Command>,
}

impl App for ProbeApp {
    type Message = Command;
    type Control = DummyControl;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(cmd) = message {
            self.seen.push(cmd);
        }
    }

    fn view(&self) -> View<DummyControl> {
        View::new(Key::new(0), DummyControl).region().focused()
    }

    fn bindings(&self) -> &'static [Binding] {
        BINDINGS
    }

    fn command(&self, command: &Command) -> Option<Command> {
        Some(*command)
    }
}

#[test]
fn calc_command_reachable_and_combined_table_conflict_free() {
    let mut combined = Vec::new();
    combined.extend_from_slice(MINIMAL_KEY_MAP);
    combined.extend_from_slice(FOCUS_NAV_BINDINGS);
    combined.extend_from_slice(BINDINGS);
    assert_eq!(check_table(&combined), Ok(()));

    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut app = ProbeApp::default();
    let mut rt = Runtime::new();

    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp });
    rt.round(&mut app, init).finish(&app);

    let key = |action| KeyEvent {
        usage: HidUsage::new(0x07, 0x07),
        meaning: KeyMeaning::Char('d'),
        mods: ModSet::from_bits(0x01), // Left Ctrl
        action,
        time: MonoTime::from_nanos(1),
        synthetic: false,
    };
    let mut inp = Input::new(MonoTime::from_nanos(1));
    inp.events.push(Event::Key {
        surface,
        stamp,
        event: key(KeyAction::Press),
    });
    inp.events.push(Event::Key {
        surface,
        stamp,
        event: key(KeyAction::Repeat),
    });
    rt.round(&mut app, inp).finish(&app);
    assert_eq!(app.seen.len(), 1);
    assert_eq!(app.seen[0].id, SWITCH_OPERATION);
}

#[test]
fn host_and_device_keymaps_combine_with_calc_bindings_without_conflict() {
    for base in [HOST_KEY_MAP, DEVICE_KEY_MAP] {
        let mut combined = base.to_vec();
        combined.extend_from_slice(BINDINGS);
        assert_eq!(check_table(&combined), Ok(()));
    }
    let mut scroll_and_nav = FOCUS_NAV_BINDINGS.to_vec();
    scroll_and_nav.extend_from_slice(SCROLL_BINDINGS);
    scroll_and_nav.extend_from_slice(BINDINGS);
    assert_eq!(check_table(&scroll_and_nav), Ok(()));
}

struct StillClock;
impl JobClock for StillClock {
    fn now(&mut self) -> u64 {
        0
    }
    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(StillClock)
    }
}

fn press_key(usage_id: u16, meaning: KeyMeaning, t: u64) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage_id),
        meaning,
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t),
        synthetic: false,
    }
}

#[test]
fn calculator_history_scrolls_on_four_scroll_commands() {
    let mut backend = ControllableBackend::new();
    for idx in 0..12 {
        let payload = format!("value\t{}\t0\t0\t{}\n", (idx + 1) * 3, idx + 1);
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(payload.into_bytes()),
            EchoedVersions::new(((idx + 1) * 3) as u64, 0, 0),
        );
        backend.plan(idx, Plan::new().request(report));
    }
    let mut jobs = Jobs::new(JobLayer::new(backend, Box::new(StillClock))).unwrap();
    let mut app = Calculator::new(jobs.session());
    let mut rt = Runtime::new();
    let (surface, stamp) = (
        SurfaceId::new(1),
        Stamp::new(Epoch::new(1), FocusGen::new(1)),
    );
    let res = resources();
    let sans = res
        .get(&kosmo_sdk::kosmo_platform::ResourceId::new(
            kosmo_sdk::kosmo_text::SANS_FILE,
        ))
        .unwrap();
    let mono = res
        .get(&kosmo_sdk::kosmo_platform::ResourceId::new(
            kosmo_sdk::kosmo_text::MONO_FILE,
        ))
        .unwrap();
    let math = res
        .get(&kosmo_sdk::kosmo_platform::ResourceId::new(
            kosmo_sdk::kosmo_text::MATH_FILE,
        ))
        .unwrap();
    let mut fonts = kosmo_sdk::kosmo_text::FontSet::new(sans, mono, math).unwrap();
    // Use a 320x150 viewport so 8 shown history entries exceed the viewport by
    // more than one full page + line step, exercising both in-range viewport
    // page stepping and over-end clamping without accumulation.
    let size = PixelSize::new(320, 150).unwrap();

    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp });
    rt.round(&mut app, init).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );

    let mut t = 1_u64;
    for _ in 0..12 {
        let mut inp = Input::new(MonoTime::from_nanos(t));
        for (uid, meaning) in [
            (0x1e, KeyMeaning::Char('1')),
            (0x2e, KeyMeaning::Char('+')),
            (0x1f, KeyMeaning::Char('2')),
            (0x28, KeyMeaning::Named(NamedKey::EXECUTE)),
        ] {
            t += 1;
            inp.events.push(Event::Key {
                surface,
                stamp,
                event: press_key(uid, meaning, t),
            });
        }
        let mut round = rt.round(&mut app, inp);
        let receipts = kosmo_sdk::kosmo_ui::execute(&mut jobs, round.take_effects());
        round.finish(&app);
        let mut reports = Vec::new();
        let unfinished = kosmo_sdk::kosmo_ui::JobPort::take_reports(&mut jobs, &mut reports);
        t += 1;
        let mut inp2 = Input::new(MonoTime::from_nanos(t));
        inp2.receipts = receipts;
        inp2.reports = reports;
        inp2.unfinished_jobs = unfinished;
        rt.round(&mut app, inp2).finish(&app);

        t += 1;
        let mut del = Input::new(MonoTime::from_nanos(t));
        for _ in 0..3 {
            t += 1;
            del.events.push(Event::Key {
                surface,
                stamp,
                event: press_key(0x2a, KeyMeaning::Named(NamedKey::DELETE), t),
            });
        }
        rt.round(&mut app, del).finish(&app);
    }

    let mut reports = Vec::new();
    let _ = kosmo_sdk::kosmo_ui::JobPort::take_reports(&mut jobs, &mut reports);
    t += 1;
    let mut drain = Input::new(MonoTime::from_nanos(t));
    drain.reports = reports;
    rt.round(&mut app, drain).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );

    let scroll_widget = rt
        .tree()
        .root()
        .and_then(|root| rt.tree().children(root).get(2).copied())
        .unwrap();
    let init_state = *rt.tree().state(scroll_widget).unwrap();
    let viewport = init_state.viewport();
    let max_offset = init_state.range();
    assert_eq!(init_state.offset(), Fx::ZERO);
    assert!(viewport > Fx::ZERO);
    assert!(
        max_offset > viewport.checked_add(DEFAULT_SCROLL_LINE_STEP).unwrap(),
        "expected history scroll range ({max_offset:?}) > viewport ({viewport:?}) + line step"
    );

    let mut send = |nk: NamedKey, expected_cmd: kosmo_sdk::kosmo_ui::CommandId| -> Fx {
        t += 1;
        let mut inp = Input::new(MonoTime::from_nanos(t));
        inp.events.push(Event::Key {
            surface,
            stamp,
            event: press_key(0x51, KeyMeaning::Named(nk), t),
        });
        let out = rt.round(&mut app, inp).finish_with(
            &app,
            LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
        );
        assert!(
            out.record
                .text()
                .contains(&format!("handled {expected_cmd} by app"))
        );
        rt.tree().state(scroll_widget).unwrap().offset()
    };

    assert_eq!(send(NamedKey::DOWN, SCROLL_DOWN), DEFAULT_SCROLL_LINE_STEP);
    let after_pgdn = DEFAULT_SCROLL_LINE_STEP.checked_add(viewport).unwrap();
    assert_eq!(send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN), after_pgdn);
    assert_eq!(send(NamedKey::UP, SCROLL_UP), viewport);
    assert_eq!(send(NamedKey::PAGE_UP, SCROLL_PAGE_UP), Fx::ZERO);

    // Press PageDown 25 times past the end: offset must clamp at `max_offset`
    // without accumulating debt, so a single Up moves immediately to
    // `max_offset - DEFAULT_SCROLL_LINE_STEP` and a single PageUp after
    // another 25 PageDowns moves immediately to `max_offset - viewport`.
    let mut at_end = Fx::ZERO;
    for _ in 0..25 {
        at_end = send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN);
    }
    assert_eq!(at_end, max_offset);
    assert_eq!(
        send(NamedKey::UP, SCROLL_UP),
        max_offset.checked_sub(DEFAULT_SCROLL_LINE_STEP).unwrap()
    );
    for _ in 0..25 {
        at_end = send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN);
    }
    assert_eq!(at_end, max_offset);
    assert_eq!(
        send(NamedKey::PAGE_UP, SCROLL_PAGE_UP),
        max_offset.checked_sub(viewport).unwrap()
    );

    // Same-round burst (5 PageDown + 1 Up in a single round) must clamp at
    // `max_offset` per step so a single Up steps directly to `max_offset - line_step`.
    t += 1;
    let mut burst = Input::new(MonoTime::from_nanos(t));
    for _ in 0..5 {
        t += 1;
        burst.events.push(Event::Key {
            surface,
            stamp,
            event: press_key(0x4E, KeyMeaning::Named(NamedKey::PAGE_DOWN), t),
        });
    }
    t += 1;
    burst.events.push(Event::Key {
        surface,
        stamp,
        event: press_key(0x52, KeyMeaning::Named(NamedKey::UP), t),
    });
    rt.round(&mut app, burst).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert_eq!(
        rt.tree().state(scroll_widget).unwrap().offset(),
        max_offset.checked_sub(DEFAULT_SCROLL_LINE_STEP).unwrap()
    );

    // Mounting the same Calculator (whose scroll step queue still holds prior
    // steps) into a fresh Runtime must adopt the watermark on first layout
    // without replaying old steps, then apply subsequent steps normally.
    let mut fresh_rt = Runtime::new();
    let mut fresh_init = Input::new(MonoTime::from_nanos(t + 1));
    fresh_init.events.push(Event::FocusIn { surface, stamp });
    fresh_rt.round(&mut app, fresh_init).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    let fresh_scroll = fresh_rt
        .tree()
        .root()
        .and_then(|root| fresh_rt.tree().children(root).get(2).copied())
        .unwrap();
    assert_eq!(
        fresh_rt.tree().state(fresh_scroll).unwrap().offset(),
        Fx::ZERO,
        "fresh Runtime must not replay prior scroll steps"
    );
    t += 2;
    let mut next_down = Input::new(MonoTime::from_nanos(t));
    next_down.events.push(Event::Key {
        surface,
        stamp,
        event: press_key(0x51, KeyMeaning::Named(NamedKey::DOWN), t),
    });
    fresh_rt.round(&mut app, next_down).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert_eq!(
        fresh_rt.tree().state(fresh_scroll).unwrap().offset(),
        DEFAULT_SCROLL_LINE_STEP
    );
    let _ = <kosmo_sdk::kosmo_backend_headless::HeadlessBackend as SurfacePort>::destroy_surface;
}
