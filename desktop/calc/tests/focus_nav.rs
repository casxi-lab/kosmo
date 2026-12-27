//! Reachability of the calculator's own command (`calc.SwitchOperation`) and
//! conflict-freedom of the combined framework + navigation + calculator
//! binding table. The scrolling of the history, and that of the result by its
//! own keys at each font size. The table of the bounds of a frame in the page of
//! the calculator, which only a test outside the crate may read.

#![allow(
    clippy::unwrap_used,
    reason = "integration test helpers construct known valid calculator states"
)]

use kosmo_calc::{
    BINDINGS, CalcAuxSurfaces, Calculator, FocusPlace, Jobs, LARGEST_FRAME, LARGEST_PARTS,
    SCROLL_RESULT_DOWN, SCROLL_RESULT_PAGE_DOWN, SCROLL_RESULT_PAGE_UP, SCROLL_RESULT_UP,
    SURFACE_FORMAT, SWITCH_OPERATION, headless_backend, main_surface, resources, run_to_idle,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
use kosmo_sdk::kosmo_jobs::controllable::Plan;
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::{
    Capabilities, PixelSize, PlatformCaps, PlatformEvent, SurfacePort,
};
use kosmo_sdk::kosmo_scratchpad::GroupId;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    App, Appearance, Binding, Command, CommandId, ContrastMode, Control, DEFAULT_SCROLL_LINE_STEP,
    DEVICE_KEY_MAP, DrawContext, Event, FOCUS_NAV_BINDINGS, FontSize, FontTier, HOST_KEY_MAP,
    Input, JobPort, Key, Kind, LayoutInput, ListPlace, MENU_ACTIVATE, MENU_NEXT, MINIMAL_KEY_MAP,
    MenuItem, Message, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, Out, Runtime, SCROLL_BINDINGS,
    SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Shell, Stamp, SurfaceId, TOKENS,
    Tokens, View, WidgetId, check_table,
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
fn the_history_scrolls_by_pages_from_end_to_end() {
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
    // In a window this small the entries take several pages.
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

    let place = |rt: &Runtime<Calculator<ControllableBackend>>| {
        let tree = rt.tree();
        let list = tree.children(tree.root().unwrap())[3];
        tree.state(list).unwrap().list().place
    };
    let start = place(&rt);
    assert!(start.viewport > Fx::ZERO);
    assert!(start.at_start && !start.at_end);

    let mut send = |nk: NamedKey, expected_cmd: kosmo_sdk::kosmo_ui::CommandId| {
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
        place(&rt)
    };

    // To the end and back, by pages of the height of the list.
    let mut pages = vec![start];
    while !pages.last().unwrap().at_end {
        pages.push(send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN));
    }
    assert!(pages.len() > 3, "{pages:?}");
    // The keys of the entries are smaller the older they are.
    let keys = pages.iter().map(|place| place.anchor.key);
    assert!(keys.is_sorted_by(|a, b| a >= b), "{pages:?}");
    let end = *pages.last().unwrap();
    let above_the_end = send(NamedKey::PAGE_UP, SCROLL_PAGE_UP);
    assert!(!above_the_end.at_end && !above_the_end.at_start);
    while !send(NamedKey::PAGE_UP, SCROLL_PAGE_UP).at_start {}

    // What goes beyond an end does not add up, neither over rounds nor in one.
    for _ in 0..25 {
        send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN);
    }
    assert_eq!(send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN), end);
    assert_eq!(send(NamedKey::PAGE_UP, SCROLL_PAGE_UP), above_the_end);
    assert_eq!(send(NamedKey::PAGE_DOWN, SCROLL_PAGE_DOWN), end);
    let mut burst = |keys: [NamedKey; 6]| {
        t += 1;
        let mut input = Input::new(MonoTime::from_nanos(t));
        for key in keys {
            t += 1;
            input.events.push(Event::Key {
                surface,
                stamp,
                event: press_key(0x4E, KeyMeaning::Named(key), t),
            });
        }
        rt.round(&mut app, input).finish_with(
            &app,
            LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
        );
        place(&rt)
    };
    let (up, down) = (NamedKey::PAGE_UP, NamedKey::PAGE_DOWN);
    assert_eq!(burst([down, down, down, down, down, up]), above_the_end);
    while !burst([up; 6]).at_start {}
    assert_eq!(burst([up, up, up, up, up, down]), pages[1]);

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
    assert_eq!(
        place(&fresh_rt),
        start,
        "fresh Runtime must not replay prior scroll steps"
    );
    t += 2;
    let mut next_page = Input::new(MonoTime::from_nanos(t));
    next_page.events.push(Event::Key {
        surface,
        stamp,
        event: press_key(0x4E, KeyMeaning::Named(NamedKey::PAGE_DOWN), t),
    });
    fresh_rt.round(&mut app, next_page).finish_with(
        &app,
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size),
    );
    assert_eq!(place(&fresh_rt), pages[1]);
    let _ = <kosmo_sdk::kosmo_backend_headless::HeadlessBackend as SurfacePort>::destroy_surface;
}

/// The calculator in its window, driven by keys, over jobs that report the
/// lines that they are given.
struct Window {
    shell: Shell<Calculator<ControllableBackend>>,
    backend: HeadlessBackend,
    main: SurfaceId,
    aux: CalcAuxSurfaces,
    /// The time of the last key, in nanoseconds.
    time: u64,
}

/// The children of the window that scroll.
const RESULT: usize = 1;
const HISTORY: usize = 3;

/// Alt, Alt with Shift, and Ctrl, in the modifiers of a key.
const ALT: u16 = 0x04;
const ALT_SHIFT: u16 = 0x06;
const CTRL: u16 = 0x01;

/// A result with a condition of twelve parts, each of them on a line, which is
/// higher than the window at every font size.
const TWELVE: &str = "and(a != 0, b != 0, c != 0, d != 0, f != 0, g != 0, h != 0, k != 0, \
                      m != 0, n != 0, p != 0, q != 0)";

/// One with a condition of three parts.
const THREE: &str = "and(x != 0, y != 0, z != 0)";

impl Window {
    fn new(tier: FontTier) -> Window {
        let layer = JobLayer::new(ControllableBackend::new(), Box::new(StillClock));
        let jobs = Jobs::new(layer).unwrap();
        let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        shell.app_mut().set_appearance(appearance);
        // The window of the command palette is translucent.
        let output = headless_backend().unwrap().caps().output();
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let main = backend.create_surface(main_surface().unwrap()).unwrap();
        let aux = CalcAuxSurfaces::new(output);
        let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
        let focus = PlatformEvent::FocusIn {
            surface: main,
            stamp,
        };
        backend.inject(focus).unwrap();
        let mut window = Window {
            shell,
            backend,
            main,
            aux,
            time: 0,
        };
        window.settle();
        window
    }

    fn settle(&mut self) {
        let Window {
            shell,
            backend,
            main,
            aux,
            ..
        } = self;
        run_to_idle(shell, backend, *main, aux).unwrap();
    }

    fn press(&mut self, meaning: KeyMeaning, mods: u16) {
        self.key(meaning, mods, KeyAction::Press);
    }

    fn key(&mut self, meaning: KeyMeaning, mods: u16, action: KeyAction) {
        self.time += 1_000_000;
        let event = KeyEvent {
            mods: ModSet::from_bits(mods),
            action,
            ..press_key(0x51, meaning, self.time)
        };
        self.backend.advance_to(event.time).unwrap();
        let key = PlatformEvent::Key {
            surface: self.main,
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
            event,
        };
        self.backend.inject(key).unwrap();
        self.settle();
    }

    fn scroll(&mut self, key: NamedKey, mods: u16) {
        self.press(KeyMeaning::Named(key), mods);
    }

    /// Gives the calculator the command `id`, as its key does.
    fn command(&mut self, id: CommandId) {
        let time = MonoTime::from_nanos(self.time);
        let command = Command { id, text: None };
        assert!(self.shell.dispatch_command(&command, time), "{id}");
        self.settle();
    }

    /// Types a digit more and submits the line, whose job reports a logarithm
    /// with `condition`.
    fn submit(&mut self, condition: &str) {
        self.press(KeyMeaning::Char('1'), 0);
        let source = self.shell.app().scratchpad().versions().source.get();
        let line = format!("answer\t{source}\t0\t0\tfunction-value\tlog(x)\t{condition}\t-\n");
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(line.into_bytes()),
            EchoedVersions::new(source, 0, 0),
        );
        let jobs = self.shell.port_mut().layer_mut().controllable();
        jobs.plan(jobs.received(), Plan::new().request(report));
        self.press(KeyMeaning::Named(NamedKey::EXECUTE), 0);
        let shown = self.shell.app().record();
        let expected = format!("result condition (source {source}, settings 0): {condition}");
        assert!(shown.contains(&expected), "{shown:?}");
    }

    /// The control that has the focus in the window, and the entry of the
    /// history that the calculator then takes as the chosen one.
    fn focus(&self) -> (WidgetId, Option<GroupId>) {
        let manager = self.shell.runtime().focus_manager(self.main).unwrap();
        let entry = self.shell.app().focused_history_entry();
        (manager.focused().unwrap(), entry)
    }

    /// The scroll view that is the child `nth` of the window.
    fn view(&self, nth: usize) -> WidgetId {
        let tree = self.shell.runtime().tree();
        tree.children(tree.root().unwrap())[nth]
    }

    /// Where the history is scrolled to.
    fn place(&self) -> ListPlace {
        let tree = self.shell.runtime().tree();
        tree.state(self.view(HISTORY)).unwrap().list().place
    }

    fn offset(&self, nth: usize) -> i32 {
        let tree = self.shell.runtime().tree();
        tree.state(self.view(nth)).unwrap().offset().units()
    }

    /// The height of the child `nth` of the window and that of its content.
    fn heights(&self, nth: usize) -> (i32, i32) {
        let runtime = self.shell.runtime();
        let view = self.view(nth);
        let content = runtime.tree().children(view)[0];
        let boxes = runtime.layout(self.main).unwrap().boxes();
        let height = |widget: WidgetId| {
            let found = boxes.iter().find(|laid| laid.widget == widget);
            found.unwrap().size.height().units()
        };
        (height(view), height(content))
    }

    /// How far the child `nth` of the window scrolls.
    fn range(&self, nth: usize) -> i32 {
        let (height, content) = self.heights(nth);
        content - height
    }
}

#[test]
fn a_result_higher_than_its_place_scrolls_by_its_own_keys_and_commands_at_each_font_size() {
    let line = DEFAULT_SCROLL_LINE_STEP.units();
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        window.submit(TWELVE);
        let (page, content) = window.heights(RESULT);
        let range = content - page;
        assert!(range > line, "{tier:?}: {content} in {page}");
        // One line of the history shows.
        let tokens = Tokens::for_appearance(window.shell.app().appearance());
        let one_line = tokens.line_height(FontSize::Body).unwrap().units();
        assert_eq!(window.place().viewport.units(), one_line, "{tier:?}");

        for by_key in [true, false] {
            let mut expected = 0;
            let steps = [
                (NamedKey::DOWN, ALT_SHIFT, SCROLL_RESULT_DOWN, line),
                (NamedKey::PAGE_DOWN, ALT, SCROLL_RESULT_PAGE_DOWN, page),
                (NamedKey::UP, ALT_SHIFT, SCROLL_RESULT_UP, -line),
                (NamedKey::PAGE_UP, ALT, SCROLL_RESULT_PAGE_UP, -page),
                // What goes beyond an end does not add up.
                (NamedKey::UP, ALT_SHIFT, SCROLL_RESULT_UP, -line),
                (NamedKey::PAGE_DOWN, ALT, SCROLL_RESULT_PAGE_DOWN, range),
                (NamedKey::PAGE_DOWN, ALT, SCROLL_RESULT_PAGE_DOWN, page),
                (NamedKey::DOWN, ALT_SHIFT, SCROLL_RESULT_DOWN, line),
                (NamedKey::UP, ALT_SHIFT, SCROLL_RESULT_UP, -line),
            ];
            for (nth, (key, mods, id, by)) in steps.into_iter().enumerate() {
                if nth == 5 {
                    // To the end, in as many pages as it takes.
                    for _ in 0..range.div_euclid(page) {
                        window.scroll(key, mods);
                    }
                }
                if by_key {
                    window.scroll(key, mods);
                } else {
                    window.command(id);
                }
                expected = (expected + by).clamp(0, range);
                assert_eq!(
                    window.offset(RESULT),
                    expected,
                    "{tier:?}: step {nth}, {id}"
                );
            }
            window.scroll(NamedKey::PAGE_UP, ALT);
            while window.offset(RESULT) > 0 {
                window.scroll(NamedKey::PAGE_UP, ALT);
            }
        }
        assert!(window.place().at_start);
    }
}

/// The keys that scroll the result, with their modifiers.
const RESULT_KEYS: [(NamedKey, u16); 4] = [
    (NamedKey::DOWN, ALT_SHIFT),
    (NamedKey::PAGE_DOWN, ALT),
    (NamedKey::UP, ALT_SHIFT),
    (NamedKey::PAGE_UP, ALT),
];

#[test]
fn the_keys_of_the_result_leave_the_focus_where_it_is() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(TWELVE);
    let place = |window: &Window| window.shell.app().focused_place();
    let in_the_line = window.focus();
    assert_eq!(place(&window), FocusPlace::Line);
    // They are near Alt+Down, which moves the focus to the result and then into the
    // history.
    window.scroll(NamedKey::DOWN, ALT);
    let in_the_result = window.focus();
    assert_eq!(place(&window), FocusPlace::Result);
    window.scroll(NamedKey::DOWN, ALT);
    let on_an_entry = window.focus();
    assert!(on_an_entry.1.is_some());
    assert!(in_the_line.0 != in_the_result.0 && in_the_result.0 != on_an_entry.0);
    for expected in [on_an_entry, in_the_result, in_the_line] {
        for (key, mods) in RESULT_KEYS {
            let offset = window.offset(RESULT);
            window.scroll(key, mods);
            assert_ne!(window.offset(RESULT), offset, "{key:?}");
            assert_eq!(window.focus(), expected, "{key:?}");
        }
        window.scroll(NamedKey::UP, ALT);
    }
}

#[test]
fn a_held_key_goes_on_scrolling_the_result() {
    for (key, mods) in RESULT_KEYS {
        let mut window = Window::new(FontTier::Standard);
        window.submit(TWELVE);
        let up = key == NamedKey::UP || key == NamedKey::PAGE_UP;
        while up && window.offset(RESULT) < window.range(RESULT) {
            window.scroll(NamedKey::PAGE_DOWN, ALT);
        }
        let mut offsets = vec![window.offset(RESULT)];
        for action in [KeyAction::Press, KeyAction::Repeat] {
            window.key(KeyMeaning::Named(key), mods, action);
            offsets.push(window.offset(RESULT));
        }
        if up {
            offsets.reverse();
        }
        assert!(offsets.is_sorted_by(|a, b| a < b), "{key:?}: {offsets:?}");
    }
}

#[test]
fn the_result_and_the_history_scroll_each_on_its_own_at_each_font_size() {
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        window.submit(TWELVE);
        window.submit(TWELVE);
        assert!(window.range(RESULT) > 0 && !window.place().at_end);
        let shown = |window: &Window| (window.offset(RESULT), window.place());
        let mut before = shown(&window);
        for (key, mods, moved) in [
            (NamedKey::DOWN, ALT_SHIFT, RESULT),
            (NamedKey::PAGE_DOWN, 0, HISTORY),
            (NamedKey::PAGE_DOWN, 0, HISTORY),
            (NamedKey::PAGE_DOWN, ALT, RESULT),
            (NamedKey::PAGE_UP, 0, HISTORY),
            (NamedKey::UP, ALT_SHIFT, RESULT),
            (NamedKey::PAGE_UP, ALT, RESULT),
            (NamedKey::PAGE_UP, 0, HISTORY),
        ] {
            window.scroll(key, mods);
            let now = shown(&window);
            assert_eq!(now.0 != before.0, moved == RESULT, "{tier:?}: {now:?}");
            assert_eq!(now.1 != before.1, moved == HISTORY, "{tier:?}: {now:?}");
            before = now;
        }
    }
}

#[test]
fn up_and_down_move_in_the_formula_and_down_selects_an_entry_where_it_has_no_line() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(TWELVE);
    window.submit(TWELVE);
    let shown = |window: &Window| window.shell.app().record()[1].clone();
    let newest = window.shell.app().scratchpad().history()[1].id();

    // The two digits that were submitted are the numerator.
    window.press(KeyMeaning::Char('/'), 0);
    window.press(KeyMeaning::Char('2'), 0);
    for (key, path, selected) in [
        (NamedKey::UP, "0.numerator.1", None),
        // Above the numerator there is no line, and nothing else happens.
        (NamedKey::UP, "0.numerator.1", None),
        (NamedKey::DOWN, "0.denominator.1", None),
        (NamedKey::DOWN, "0.denominator.1", Some(newest)),
        // Back in the line the cursor is where it was.
        (NamedKey::UP, "0.denominator.1", None),
        (NamedKey::UP, "0.numerator.1", None),
    ] {
        window.scroll(key, 0);
        assert_eq!(shown(&window), format!("input 11/2 cursor {path}"));
        assert_eq!(window.focus().1, selected, "{key:?} to {path}");
        assert!(window.place().at_start);
    }

    // A formula of one line leaves both keys to the history.
    window.press(KeyMeaning::Char('a'), CTRL);
    window.press(KeyMeaning::Char('3'), 0);
    for (key, selected) in [
        (NamedKey::UP, None),
        (NamedKey::DOWN, Some(newest)),
        (NamedKey::UP, None),
    ] {
        window.scroll(key, 0);
        assert_eq!(shown(&window), "input 3 cursor 1");
        assert_eq!(window.focus().1, selected, "{key:?}");
    }
    assert_eq!(window.offset(RESULT), 0);
}

#[test]
fn the_context_menu_scrolls_the_history_and_not_the_result() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(TWELVE);
    window.submit(TWELVE);
    window.scroll(NamedKey::DOWN, ALT_SHIFT);
    window.scroll(NamedKey::PAGE_DOWN, 0);
    let result = window.offset(RESULT);
    for (id, by) in [(SCROLL_UP, -1), (SCROLL_DOWN, 1)] {
        let before = window.place().anchor;
        window.command(OPEN_CONTEXT_MENU);
        let menu = window.shell.app().active_menu().unwrap().open().model();
        let mut entries = menu.items().iter().filter(|item| !item.is_separator());
        let is_it = |item: &MenuItem| matches!(item, MenuItem::Action(state) if state.id == id);
        for _ in 0..entries.position(is_it).unwrap() {
            window.command(MENU_NEXT);
        }
        window.command(MENU_ACTIVATE);
        assert!(window.shell.app().active_menu().is_none(), "{id}");
        let step = Fx::from_units(by * DEFAULT_SCROLL_LINE_STEP.units());
        assert_eq!(window.place().anchor, before.moved_up(step), "{id}");
        assert_eq!(window.offset(RESULT), result, "{id}");
    }
}

#[test]
fn a_new_result_starts_at_its_top_and_the_same_one_stays_where_it_is() {
    let line = DEFAULT_SCROLL_LINE_STEP.units();
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        window.submit(TWELVE);
        window.scroll(NamedKey::DOWN, ALT_SHIFT);
        assert_eq!(window.offset(RESULT), line, "{tier:?}");
        // An edit makes the result stale, and the contrast and the size of the
        // text change only how it is drawn.
        window.press(KeyMeaning::Char('2'), 0);
        assert_eq!(window.offset(RESULT), line, "{tier:?}");
        for (contrast, other) in [
            (ContrastMode::HighContrast, tier),
            (ContrastMode::Standard, FontTier::Double),
            (ContrastMode::Standard, tier),
        ] {
            let appearance = Appearance::new(contrast, other);
            window.shell.app_mut().set_appearance(appearance);
            window.shell.runtime_mut().mark_view_dirty();
            window.settle();
            assert_eq!(window.offset(RESULT), line, "{tier:?}: {appearance:?}");
        }
        window.submit(TWELVE);
        assert_eq!(window.offset(RESULT), 0, "{tier:?}");
        // So does a result that is lower, which has not enough room at the two largest
        // sizes, beside the line of the settings or below a higher input.
        window.scroll(NamedKey::PAGE_DOWN, ALT);
        assert!(window.offset(RESULT) > 0, "{tier:?}");
        window.submit("x != 0");
        assert_eq!(window.offset(RESULT), 0, "{tier:?}");
        let fits = window.range(RESULT) == 0;
        let is_small = matches!(tier, FontTier::Standard | FontTier::Large);
        assert_eq!(fits, is_small, "{tier:?}");
    }
}

#[test]
fn the_result_scrolls_from_the_command_palette() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(TWELVE);
    let mut offsets = vec![window.offset(RESULT)];
    for id in [
        SCROLL_RESULT_DOWN,
        SCROLL_RESULT_PAGE_DOWN,
        SCROLL_RESULT_UP,
        SCROLL_RESULT_PAGE_UP,
    ] {
        window.command(OPEN_COMMAND_PALETTE);
        let palette = window.shell.app().active_palette().unwrap().open();
        let mut matches = palette.matches().iter();
        let above = matches.position(|matched| matched.state.id == id);
        for _ in 0..above.unwrap() {
            window.command(MENU_NEXT);
        }
        window.command(MENU_ACTIVATE);
        assert!(window.shell.app().active_palette().is_none(), "{id}");
        offsets.push(window.offset(RESULT));
    }
    let line = DEFAULT_SCROLL_LINE_STEP.units();
    let page = window.heights(RESULT).0;
    let last = (line + page).min(window.range(RESULT));
    let up = last - line;
    assert_eq!(offsets, [0, line, last, up, (up - page).max(0)]);
}

#[test]
fn every_line_of_a_result_with_three_conditions_has_been_in_view_at_each_font_size() {
    let mut scrolled = Vec::new();
    for tier in FontTier::ALL {
        for (key, mods) in [(NamedKey::DOWN, ALT_SHIFT), (NamedKey::PAGE_DOWN, ALT)] {
            let mut window = Window::new(tier);
            window.submit(THREE);
            let (height, content) = window.heights(RESULT);
            // From the top to here every height of the result has been in view,
            // and so has each of its lines. At the largest size a line can be
            // higher than the view, so it need not be in it as a whole.
            let mut seen = height;
            while window.offset(RESULT) < content - height {
                window.scroll(key, mods);
                let offset = window.offset(RESULT);
                assert!(offset <= seen, "{tier:?}: {seen} to {offset}");
                assert!(offset + height > seen, "{tier:?}: it stays at {offset}");
                seen = offset + height;
            }
            assert_eq!(seen, content, "{tier:?}");
            scrolled.push(content > height);
        }
    }
    // It is as high as its content while there is room for it.
    assert!(!scrolled[0] && scrolled[7], "{scrolled:?}");
}

/// The table of the documentation has the bounds that the crate is built with.
#[test]
fn the_documentation_has_the_bounds_of_the_largest_frame() {
    let page = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/features/desktop/calculator.md"
    );
    let page = std::fs::read_to_string(page).unwrap();
    let head = "| Part of the window | Items at most | Commands at most |";
    let rows = page.lines().skip_while(|line| *line != head).skip(2);
    let rows = rows.take_while(|line| line.starts_with('|'));
    let numbers: Vec<[usize; 2]> = rows
        .map(|row| {
            let mut cells = row.trim_matches('|').rsplit('|');
            let mut number = || cells.next().unwrap().trim().replace(',', "").parse();
            let commands = number().unwrap();
            [number().unwrap(), commands]
        })
        .collect();
    assert_eq!(numbers, [&LARGEST_PARTS[..], &[LARGEST_FRAME]].concat());
}

/// The documentation has the table by which a test of the library runs seven commands
/// while a job runs.
#[test]
fn the_documentation_has_the_table_of_what_works_while_a_job_runs() {
    let page = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/features/desktop/calculator.md"
    );
    let page = std::fs::read_to_string(page).unwrap();
    let table = include_str!("data/while-a-job-runs.txt");
    assert!(page.contains(&format!("\n\n{table}\n")), "{table}");
}
