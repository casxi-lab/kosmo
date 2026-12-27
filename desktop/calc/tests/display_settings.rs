//! How the calculator shows numbers, in its window and by keys: the commands for the
//! notation and the digits, that they submit nothing and change neither the result nor
//! what is copied and inserted, what becomes of the history and of what is opened, and
//! the line that says the settings, which a window without room leaves out.

// The accessibility tree needs the test hooks, and the query of the tree is in the
// facade only with the call probes; without both, which only the command line turns
// on, this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test helpers construct known valid calculator states"
)]

use kosmo_calc::{
    CLEAR_HISTORY, CLEAR_LINE, CalcAuxSurfaces, Calculator, DELETE_ENTRY, DIGITS_06, DIGITS_10,
    DIGITS_12, DIGITS_30, HISTORY_NAME, Jobs, NEXT_NOTATION, NOTATION_DECIMAL,
    NOTATION_ENGINEERING, NOTATION_FRACTION, NOTATION_SCIENTIFIC, NotIdle, OP_INEQ, RESULT_NAME,
    SHOW_APPROXIMATE_ONLY, SHOW_EXACT_AND_APPROXIMATE, SHOW_POLAR, SURFACE_FORMAT, SURFACE_HEIGHT,
    SURFACE_WIDTH, USE_COMPLEX_DOMAIN, USE_DEGREES, USE_HEXADECIMAL, headless_backend,
    main_surface, resources, run_to_idle, step_aux_surfaces,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_math_model::version::Versions;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_platform::{
    Capabilities, Clock, PixelSize, PlatformCaps, PlatformEvent, PlatformTestHooks, SurfacePort,
};
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    Appearance, COPY, Command, CommandId, ContrastMode, DISMISS_OVERLAY, Event, FontSize, FontTier,
    Input, JobPort, KeyMapProfile, LayoutInput, LayoutTree, ListPlace, Locale, MENU_ACTIVATE,
    MENU_NEXT, MENU_OPEN_SUBMENU, MIME_KOSMO_MATH_V1, MenuItem, OPEN_COMMAND_PALETTE,
    OPEN_CONTEXT_MENU, Runtime, SCROLL_DOWN, Shell, Space, Stamp, SurfaceId, Tokens, TreeBox,
    execute,
};

/// A clock that always reads 0.
struct Still;

impl JobClock for Still {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(Still)
    }
}

/// Ctrl, Shift and Alt in the modifiers of a key.
const CTRL: u16 = 0x01;
const SHIFT: u16 = 0x02;
const ALT: u16 = 0x04;

/// The commands for the notation and those for the digits.
const NOTATIONS: [CommandId; 4] = [
    NOTATION_FRACTION,
    NOTATION_DECIMAL,
    NOTATION_SCIENTIFIC,
    NOTATION_ENGINEERING,
];
const DIGITS: [CommandId; 4] = [DIGITS_06, DIGITS_10, DIGITS_12, DIGITS_30];

/// The calculator in its window, over jobs that report the lines that they are
/// given.
struct Window {
    shell: Shell<Calculator<ControllableBackend>>,
    backend: HeadlessBackend,
    main: SurfaceId,
    aux: CalcAuxSurfaces,
    /// The time of the last key, in nanoseconds.
    time: u64,
}

impl Window {
    fn new(tier: FontTier) -> Window {
        let layer = JobLayer::new(ControllableBackend::new(), Box::new(Still));
        let jobs = Jobs::new(layer).unwrap();
        let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        shell.app_mut().set_appearance(appearance);
        let output = headless_backend().unwrap().caps().output();
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let main = backend.create_surface(main_surface().unwrap()).unwrap();
        let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
        let surface = main;
        backend
            .inject(PlatformEvent::FocusIn { surface, stamp })
            .unwrap();
        let mut window = Window {
            shell,
            backend,
            main,
            aux: CalcAuxSurfaces::new(output),
            time: 0,
        };
        window.settle();
        window
    }

    fn app(&self) -> &Calculator<ControllableBackend> {
        self.shell.app()
    }

    fn settle(&mut self) {
        let (shell, backend) = (&mut self.shell, &mut self.backend);
        if shell.app().has_running_job() || shell.port().unfinished() > 0 {
            return self.rounds();
        }
        match run_to_idle(shell, backend, self.main, &mut self.aux) {
            Ok(()) => {}
            // A job that is held keeps the window from being idle.
            Err(NotIdle::TooManyRounds) if self.app().has_running_job() => {}
            other => panic!("{other:?}"),
        }
        self.time = self.time.max(self.backend.now().as_nanos());
    }

    /// Runs some rounds while a job runs, for the end of which the shell asks at each
    /// deadline.
    fn rounds(&mut self) {
        for _ in 0..8 {
            let deadline = self.shell.next_deadline();
            let end = self.shell.run_round(&mut self.backend, deadline).unwrap();
            let (shell, backend) = (&mut self.shell, &mut self.backend);
            let _ = step_aux_surfaces(&mut self.aux, shell, backend, self.main, &end);
        }
        self.time = self.time.max(self.backend.now().as_nanos());
    }

    fn press(&mut self, meaning: KeyMeaning, mods: u16) {
        self.time += 1_000_000;
        let event = KeyEvent {
            usage: HidUsage::new(0x07, 0x51),
            meaning,
            mods: ModSet::from_bits(mods),
            action: KeyAction::Press,
            time: MonoTime::from_nanos(self.time),
            synthetic: false,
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

    /// Leaves the line empty.
    fn clear(&mut self) {
        while !self.app().scratchpad().line().items().is_empty() {
            self.press(KeyMeaning::Named(NamedKey::DELETE), 0);
        }
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.press(KeyMeaning::Char(c), 0);
        }
    }

    /// Runs the command `id`, as the menu and the palette do.
    fn run(&mut self, id: CommandId) {
        let command = Command { id, text: None };
        let time = MonoTime::from_nanos(self.time);
        assert!(self.shell.dispatch_command(&command, time), "{id}");
        self.settle();
    }

    /// Goes to the next command of the open menu or palette, `times` times before the
    /// window is drawn again.
    fn go_on(&mut self, times: usize) {
        let time = MonoTime::from_nanos(self.time);
        let next = Command {
            id: MENU_NEXT,
            text: None,
        };
        for _ in 0..times {
            assert!(self.shell.dispatch_command(&next, time));
        }
        self.settle();
    }

    /// Submits the line, whose job reports `rest` behind `head` and the versions, and
    /// ends when it is released if it is `held`.
    fn evaluate(&mut self, head: &str, rest: &str, held: bool) {
        let source = self.versions().source.get();
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(format!("{head}\t{source}\t0\t0\t{rest}\n").into_bytes()),
            EchoedVersions::new(source, 0, 0),
        );
        let mut plan = Plan::new().request(report);
        if held {
            plan = plan.gate(Gate::Finished, Release::Manual);
        }
        let jobs = self.shell.port_mut().layer_mut().controllable();
        jobs.plan(jobs.received(), plan);
        self.press(KeyMeaning::Named(NamedKey::EXECUTE), 0);
    }

    /// Types a digit more and submits the line, whose job reports the value `text`.
    fn submit(&mut self, text: &str) {
        self.typed("1");
        self.evaluate("value", text, false);
    }

    /// Lets the job `nth`, which was held, end.
    fn release(&mut self, nth: usize) {
        let jobs = self.shell.port_mut().layer_mut().controllable();
        jobs.release(nth, Gate::Finished);
        self.settle();
        assert!(!self.app().has_running_job());
    }

    /// How many jobs were submitted, and the versions of the line.
    fn work(&mut self) -> (usize, Versions) {
        let jobs = self.shell.port_mut().layer_mut().controllable();
        (jobs.received(), self.versions())
    }

    fn versions(&self) -> Versions {
        self.app().scratchpad().versions()
    }

    /// The value of the accessibility node with this name.
    fn said(&self, name: &str) -> String {
        let tree = self.backend.a11y_tree(self.main).unwrap().unwrap();
        let id = find(tree, Role::Status, name).unwrap();
        tree.node(id).unwrap().value().unwrap().to_string()
    }

    /// The names of the entries in view of the history, the newest first.
    fn entries(&self) -> Vec<String> {
        let tree = self.backend.a11y_tree(self.main).unwrap().unwrap();
        let list = find(tree, Role::List, HISTORY_NAME).unwrap();
        let children = tree.node(list).unwrap().children().iter();
        let names = children.map(|id| tree.node(*id).unwrap().label().unwrap().to_string());
        names.collect()
    }

    /// The line of the settings.
    fn settings(&self) -> String {
        self.said("Display settings")
    }

    /// What copying gives now: the text and whether it is offered as a formula.
    fn copied(&mut self) -> (String, bool) {
        let command = Command {
            id: COPY,
            text: None,
        };
        let time = MonoTime::from_nanos(self.time);
        assert!(self.shell.dispatch_command(&command, time));
        let request = self.shell.app_mut().take_clipboard_write_request();
        let snapshot = request.unwrap().snapshot;
        self.settle();
        let is_formula = snapshot.types.iter().any(|kind| kind == MIME_KOSMO_MATH_V1);
        (String::from_utf8(snapshot.bytes).unwrap(), is_formula)
    }

    fn history(&self) -> ListPlace {
        let tree = self.shell.runtime().tree();
        let list = *tree.children(tree.root().unwrap()).last().unwrap();
        tree.state(list).unwrap().list().place
    }

    /// How far the result is scrolled down, which is above the line of the settings and
    /// the history.
    fn result_offset(&self) -> i32 {
        let tree = self.shell.runtime().tree();
        let children = tree.children(tree.root().unwrap());
        let result = children[children.len() - 3];
        tree.state(result).unwrap().offset().units()
    }

    /// Goes to the command `id` in the submenu of the open menu that has it, and gives
    /// what is selected then.
    fn go_to_in_submenu(&mut self, id: CommandId) -> Option<(usize, Option<usize>)> {
        let is_it = |item: &MenuItem| matches!(item, MenuItem::Action(state) if state.id == id);
        let menu = self.app().active_menu().unwrap().open().model().clone();
        let lines = |items: &[MenuItem]| {
            let lines = items.iter().filter(|item| !item.is_separator());
            lines.cloned().collect::<Vec<_>>()
        };
        let steps = lines(menu.items())
            .iter()
            .enumerate()
            .find_map(|(above, item)| {
                let MenuItem::Submenu { items, .. } = item else {
                    return None;
                };
                Some((above, lines(items).iter().position(is_it)?))
            });
        let (above, within) = steps.unwrap();
        self.go_on(above);
        self.run(MENU_OPEN_SUBMENU);
        self.go_on(within);
        self.app().active_menu().unwrap().open().open_submenu()
    }

    /// The height of an entry of the history that is in view.
    fn entry_height(&self) -> i32 {
        let laid = self.shell.runtime().layout(self.main).unwrap();
        let mut boxes = laid.boxes().iter();
        let entry = boxes.find(|own| own.kind.name() == "history-entry" && !own.skipped);
        entry.unwrap().size.height().units()
    }

    /// How many digits or terms are left out of the result.
    fn left_out(&self) -> Vec<usize> {
        let app = self.app();
        let omissions = app.result_reading().omissions(app.shown_result().unwrap());
        omissions.iter().map(|omission| omission.count()).collect()
    }
}

#[test]
fn what_is_copied_and_inserted_is_exact_in_every_notation() {
    for (notation, shown) in [
        (NOTATION_DECIMAL, "approximately 0.3333333333"),
        (NOTATION_SCIENTIFIC, "approximately 3.333333333*10^(-1)"),
    ] {
        let mut window = Window::new(FontTier::Standard);
        window.run(notation);
        window.typed("1");
        window.press(KeyMeaning::Char('/'), 0);
        window.typed("3");
        window.evaluate("value", "1/3", false);
        assert!(window.said(RESULT_NAME).ends_with(shown), "{shown}");
        assert_eq!(window.copied(), ("1/3".to_string(), true));
        // The entry of the history, which has the focus then.
        window.press(KeyMeaning::Named(NamedKey::DOWN), 0);
        assert!(window.app().focused_history_entry().is_some());
        assert!(window.entries()[0].ends_with(shown), "{shown}");
        assert_eq!(window.copied(), ("1/3".to_string(), true));
        // Its result goes into an empty line, and then its input does.
        let line = |window: &Window| window.app().record()[1].clone();
        window.press(KeyMeaning::Named(NamedKey::UP), 0);
        for mods in [0, SHIFT] {
            window.clear();
            window.press(KeyMeaning::Named(NamedKey::DOWN), 0);
            assert!(window.app().focused_history_entry().is_some());
            window.press(KeyMeaning::Named(NamedKey::EXECUTE), mods);
            let put = line(&window);
            assert!(put.starts_with("input 1/3 cursor"), "{put}");
        }
    }
}

#[test]
fn only_a_value_that_is_a_number_has_another_notation() {
    let mut window = Window::new(FontTier::Standard);
    let said = |window: &Window| {
        let text = window.said(RESULT_NAME);
        let lines = text.lines().map(|line| line.split_once("): ").unwrap().1);
        lines.map(str::to_string).collect::<Vec<_>>()
    };
    window.run(DIGITS_06);
    window.submit("x/3");
    assert_eq!(said(&window), ["x/3"]);
    window.run(OP_INEQ);
    window.clear();
    window.typed("x>0");
    window.evaluate("answer", "real-set\t{1/3}\t-\t-", false);
    assert_eq!(said(&window), ["{1/3}"]);
    window.evaluate("answer", "relation\tx > 1/3\t-\t-", false);
    assert_eq!(said(&window), ["x > 1/3"]);
    window.evaluate("answer", "function-value\t2/3\tx != 1/3\t-", false);
    assert_eq!(said(&window), ["approximately 0.666667", "x != 1/3"]);
    let entries = window.entries();
    assert!(entries[0].contains(": approximately 0.666667\ncondition"));
    assert!(entries[0].ends_with(": x != 1/3"), "{entries:?}");
    assert!(entries[1].ends_with(": x > 1/3"), "{entries:?}");
}

/// The states of the commands of `ids` in the menu and the palette, in the order of
/// `ids`: enabled, and with the mark.
fn states(window: &Window, ids: &[CommandId]) -> [Vec<(bool, Option<bool>)>; 2] {
    let menu = window.app().popup_menu_model(KeyMapProfile::Host);
    let menu = menu.items().iter().flat_map(|item| match item {
        MenuItem::Submenu { items, .. } => items.clone(),
        _ => Vec::new(),
    });
    let menu = menu.filter_map(|item| match item {
        MenuItem::Action(state) => Some(state),
        _ => None,
    });
    let palette = window.app().palette_commands(KeyMapProfile::Host);
    [menu.collect(), palette].map(|states| {
        let state = |id: &CommandId| states.iter().find(|state| state.id == *id).unwrap();
        ids.iter()
            .map(|id| (state(id).enabled, state(id).checked))
            .collect()
    })
}

#[test]
fn each_command_puts_the_mark_of_its_group_at_itself() {
    let marks = |at: usize| -> Vec<(bool, Option<bool>)> {
        (0..4).map(|own| (true, Some(own == at))).collect()
    };
    let mut window = Window::new(FontTier::Standard);
    let is_at = |window: &Window, notation, digits| {
        for (ids, at) in [(NOTATIONS, notation), (DIGITS, digits)] {
            let [menu, palette] = states(window, &ids);
            assert_eq!((menu, palette), (marks(at), marks(at)));
        }
    };
    is_at(&window, 0, 1);
    for (at, id) in NOTATIONS.into_iter().enumerate() {
        window.run(id);
        is_at(&window, at, 1);
    }
    for (at, id) in DIGITS.into_iter().enumerate() {
        window.run(id);
        // Engineering notation stays.
        is_at(&window, 3, at);
    }
    // The one that goes on has no mark.
    assert_eq!(
        states(&window, &[NEXT_NOTATION]),
        [vec![(true, None)], vec![(true, None)]]
    );
}

/// The commands that wait for a later kalyx say so, and give nothing when they are
/// chosen all the same: from the menu, from the palette, or by their name alone.
#[test]
fn each_command_that_kalyx_does_not_support_says_why_and_does_nothing() {
    for id in [
        SHOW_EXACT_AND_APPROXIMATE,
        SHOW_APPROXIMATE_ONLY,
        SHOW_POLAR,
        USE_DEGREES,
        USE_HEXADECIMAL,
        USE_COMPLEX_DOMAIN,
    ] {
        let mut window = Window::new(FontTier::Standard);
        window.run(DIGITS_06);
        window.submit("1/3");
        let state = |window: &Window| {
            let app = window.app();
            (app.settings(), app.record(), window.settings())
        };
        let (before, work) = (state(&window), window.work());

        let states = window.app().command_states(KeyMapProfile::Host);
        let own = states.iter().find(|state| state.id == id).unwrap();
        let reason = Some("Not supported by this version of kalyx");
        assert_eq!((own.enabled, own.reason.as_deref()), (false, reason));
        let without_a_mark = [vec![(false, None)], vec![(false, None)]];
        assert_eq!(self::states(&window, &[id]), without_a_mark, "{id}");

        // Execute at it in the submenu, which stays open.
        window.run(OPEN_CONTEXT_MENU);
        let submenu = window.go_to_in_submenu(id);
        window.run(MENU_ACTIVATE);
        let menu = window.app().active_menu().unwrap().open();
        assert_eq!(menu.open_submenu(), submenu, "{id}");
        assert_eq!(menu.selected_state().unwrap().id, id);
        while window.app().active_menu().is_some() {
            window.run(DISMISS_OVERLAY);
        }
        assert_eq!(state(&window), before, "{id}");

        // In the palette, which finds it by its name and stays open too.
        window.run(OPEN_COMMAND_PALETTE);
        let matches = |window: &Window| {
            let palette = window.app().active_palette().unwrap().open();
            let matches = palette.matches().iter().map(|found| found.state.id);
            (matches.collect::<Vec<_>>(), palette.selected_index())
        };
        let steps = matches(&window).0.iter().position(|found| *found == id);
        window.go_on(steps.unwrap());
        window.run(MENU_ACTIVATE);
        let (found, selected) = matches(&window);
        assert_eq!(found[selected.unwrap()], id);
        window.run(DISMISS_OVERLAY);
        assert!(window.app().active_palette().is_none(), "{id}");
        assert_eq!(state(&window), before, "{id}");

        window.run(id);
        assert_eq!((state(&window), window.work()), (before, work), "{id}");
    }
}

#[test]
fn the_palette_has_the_digits_in_their_order_and_what_removes_something_last() {
    let window = Window::new(FontTier::Standard);
    let palette = window.app().palette_model(KeyMapProfile::Host);
    let order: Vec<CommandId> = palette.filter("").iter().map(|it| it.state.id).collect();
    assert_eq!(order[..4], DIGITS);
    let last = [CLEAR_HISTORY, CLEAR_LINE, DELETE_ENTRY];
    assert_eq!(order[order.len() - 3..], last);
}

#[test]
fn digits_turn_a_fraction_into_a_decimal_and_are_kept_for_the_next_notation() {
    let mut window = Window::new(FontTier::Standard);
    let mut after = |id, line: &str, recorded: Option<&str>| {
        window.run(id);
        assert_eq!(window.settings(), format!("{line} · Exact · Radians"));
        let record = window.app().record();
        let own = record.iter().find(|line| line.starts_with("display "));
        assert_eq!(own.map(String::as_str), recorded);
    };
    after(DIGITS_12, "Decimal · 12 digits", Some("display decimal 12"));
    let scientific = Some("display scientific 12");
    after(NOTATION_SCIENTIFIC, "Scientific · 12 digits", scientific);
    let engineering = Some("display engineering 12");
    after(NOTATION_ENGINEERING, "Engineering · 12 digits", engineering);
    let engineering = Some("display engineering 30");
    after(DIGITS_30, "Engineering · 30 digits", engineering);
    let fraction = Some("display fraction 30");
    after(NOTATION_FRACTION, "Fraction · 30 digits", fraction);
    after(
        NOTATION_DECIMAL,
        "Decimal · 30 digits",
        Some("display decimal 30"),
    );
    // Nothing is said about what is as at the start.
    after(DIGITS_10, "Decimal · 10 digits", Some("display decimal 10"));
    after(NOTATION_FRACTION, "Fraction · 10 digits", None);
}

#[test]
fn ctrl_e_goes_through_the_notations_and_back_in_both_profiles() {
    let notations = [
        "approximately 0.3333333333",
        "approximately 3.333333333*10^(-1)",
        "approximately 333.3333333*10^(-3)",
        "1/3",
    ];
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let mut window = Window::new(FontTier::Standard);
        window.shell.runtime_mut().set_keymap_profile(profile);
        window.submit("1/3");
        for shown in notations {
            window.press(KeyMeaning::Char('e'), CTRL);
            let text = window.said(RESULT_NAME);
            assert_eq!(text.split_once("): ").unwrap().1, shown, "{profile:?}");
        }
        let states = window.app().command_states(profile);
        let state = states.iter().find(|state| state.id == NEXT_NOTATION);
        let shortcut = state.unwrap().shortcut.as_deref();
        assert_eq!(shortcut, Some("Ctrl+E"), "{profile:?}");
        // It does nothing to the line.
        assert_eq!(window.app().record()[1], "input 1 cursor 1");
        // At an entry of the history too, which stays selected.
        window.press(KeyMeaning::Named(NamedKey::DOWN), 0);
        let selected = window.app().focused_history_entry();
        assert!(selected.is_some());
        window.press(KeyMeaning::Char('e'), CTRL);
        assert!(window.entries()[0].ends_with(notations[0]), "{profile:?}");
        assert_eq!(window.app().focused_history_entry(), selected);
    }
}

#[test]
fn a_change_before_the_result_shows_it_in_the_new_notation() {
    let mut window = Window::new(FontTier::Standard);
    window.typed("1");
    window.evaluate("value", "2/3", true);
    assert!(window.app().has_running_job());
    let work = window.work();
    window.run(DIGITS_06);
    assert_eq!(window.work(), work);
    assert!(window.entries()[0].ends_with("=> pending"));
    window.release(0);
    let shown = "approximately 0.666667";
    assert!(window.said(RESULT_NAME).ends_with(shown));
    assert!(window.entries()[0].ends_with(shown));
    assert_eq!(window.work(), work);
}

#[test]
fn a_change_after_the_results_shows_all_of_them_anew_without_a_job() {
    let mut window = Window::new(FontTier::Standard);
    for text in ["1/3", "x/3", "2/3"] {
        window.submit(text);
    }
    let work = window.work();
    assert_eq!((work.0, work.1.settings.get()), (3, 0));
    let shown = |window: &Window| {
        let texts = window
            .entries()
            .into_iter()
            .chain([window.said(RESULT_NAME)]);
        let texts = texts.map(|text| text.rsplit_once("): ").unwrap().1.to_string());
        texts.collect::<Vec<_>>()
    };
    assert_eq!(shown(&window), ["2/3", "x/3", "1/3", "2/3"]);
    let decimals = ["approximately 0.667", "x/3", "approximately 0.333"];
    let rounded = |window: &Window| {
        let texts = shown(window).into_iter();
        texts
            .map(|text| text.replace("666667", "667").replace("333333", "333"))
            .collect::<Vec<_>>()
    };
    window.run(DIGITS_06);
    assert_eq!(rounded(&window)[..3], decimals);
    assert_eq!(rounded(&window)[3], decimals[0]);
    // A stale result is written anew as well, and stays stale.
    window.typed("5");
    window.run(NOTATION_SCIENTIFIC);
    let stale = "value (source 3, settings 0, stale): approximately 6.66667*10^(-1)";
    assert_eq!(window.said(RESULT_NAME), stale);
    window.run(NOTATION_FRACTION);
    assert_eq!(shown(&window), ["2/3", "x/3", "1/3", "2/3"]);
    let (jobs, versions) = window.work();
    assert_eq!((jobs, versions.settings.get()), (3, 0));
    assert_eq!(versions.context, work.1.context);
}

#[test]
fn another_notation_closes_what_was_opened_in_a_number_and_not_in_a_formula() {
    let more = (KeyMeaning::Named(NamedKey::EXECUTE), ALT);
    let next = (KeyMeaning::Char('n'), ALT);
    // 45 digits before the point, which a power of ten makes short.
    let number = format!("1{}1/3", "0".repeat(44));
    let mut window = Window::new(FontTier::Standard);
    let reading = |window: &Window| window.app().result_reading().clone();
    window.run(NOTATION_DECIMAL);
    window.submit(&number);
    // The mark gives way to the number, which is not selected from the line: one that
    // needs no mark, and the fraction, in which other digits are left out.
    for (notation, left_out) in [(NOTATION_SCIENTIFIC, &[][..]), (NOTATION_FRACTION, &[26])] {
        assert_eq!(window.left_out(), [25]);
        window.press(next.0, next.1);
        assert!(reading(&window).omission().is_some(), "{notation}");
        window.run(notation);
        assert_eq!(window.left_out(), left_out, "{notation}");
        assert_eq!(reading(&window).selected(), None, "{notation}");
        window.run(NOTATION_DECIMAL);
    }
    // What was opened is closed again, in the one notation and in the other.
    window.press(more.0, more.1);
    assert_eq!(window.left_out(), []);
    window.run(NOTATION_FRACTION);
    assert_eq!(window.left_out(), [26]);
    window.run(NOTATION_DECIMAL);
    assert_eq!(window.left_out(), [25]);

    // The mark in a sum stays selected, and what is opened stays open.
    let sum = vec!["x/3"; 41].join(" + ");
    window.submit(&sum);
    window.press(next.0, next.1);
    window.press(more.0, more.1);
    let before = (window.left_out(), reading(&window).selected());
    assert!(before.1.is_some());
    window.run(NOTATION_FRACTION);
    assert_eq!((window.left_out(), reading(&window).selected()), before);
}

/// The list goes by the entry at its top, which stays there. When so much of it was
/// scrolled away that nothing of the lower one is left, the next one is at the top.
#[test]
fn the_history_stays_where_it_is_when_the_notation_changes() {
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        for _ in 0..12 {
            window.submit("22/7");
        }
        for id in [DIGITS_06, NOTATION_FRACTION] {
            assert!(window.history().at_start, "{tier:?}");
            window.run(id);
        }
        let (mut stayed, mut went_on) = (0, 0);
        for steps in 1..=8 {
            window.run(SCROLL_DOWN);
            let before = window.history().anchor;
            assert!(!window.history().at_start && !window.history().at_end);
            window.run(DIGITS_06);
            let after = window.history().anchor;
            let what = format!("{tier:?} {steps}: {before:?} {after:?}");
            if after.key == before.key {
                assert_eq!(after.offset, before.offset, "{what}");
                stayed += 1;
            } else {
                let height = window.entry_height();
                assert!(-before.offset.units() >= height, "{what}: {height}");
                went_on += 1;
            }
            window.run(NOTATION_FRACTION);
            assert_eq!(window.history().anchor.key, after.key, "{what}");
        }
        assert!(stayed > went_on, "{tier:?}: {stayed} {went_on}");
        // At its end it shows its end.
        while !window.history().at_end {
            window.run(SCROLL_DOWN);
        }
        window.run(DIGITS_06);
        assert!(window.history().at_end, "{tier:?}");
    }
}

/// So does the result, but a mark that is selected in it comes into view when one is
/// still selected in another formula of the number, and so does the whole number in the
/// place of a part of it.
#[test]
fn the_result_stays_where_it_is_when_the_notation_changes_but_for_a_mark() {
    // A number of which digits are left out, and a condition of twelve lines.
    let number = format!("1{}1/3", "0".repeat(44));
    let names = ["a", "b", "c", "d", "f", "g", "h", "k", "m", "n", "p", "q"];
    let condition = names.map(|name| format!("{name} != 0")).join(", ");
    let fields = format!("function-value\t{number}\tand({condition})\t-");
    // Down to where the mark is above what is in view.
    let down = |window: &mut Window| {
        while window.result_offset() < 5_400 {
            let before = window.result_offset();
            window.press(KeyMeaning::Named(NamedKey::PAGE_DOWN), ALT);
            assert!(window.result_offset() > before);
        }
        window.result_offset()
    };
    for tier in FontTier::ALL {
        let mut window = Window::new(tier);
        window.typed("1");
        window.evaluate("answer", &fields, false);
        let below = down(&mut window);
        for id in [NOTATIONS, NOTATIONS].concat() {
            window.run(id);
            assert_eq!(window.result_offset(), below, "{tier:?}: {id}");
        }
        window.run(NOTATION_FRACTION);
        window.press(KeyMeaning::Char('n'), ALT);
        assert!(window.result_offset() < below, "{tier:?}");
        let below = down(&mut window);
        window.run(NOTATION_DECIMAL);
        assert!(window.app().result_reading().omission().is_some());
        assert!(window.result_offset() < below, "{tier:?}");
        // The mark in the fraction is not that of the number, so nothing is selected.
        let below = down(&mut window);
        window.run(NOTATION_FRACTION);
        assert_eq!(window.app().result_reading().selected(), None);
        assert_eq!(window.result_offset(), below, "{tier:?}");
        window.run(NOTATION_DECIMAL);
        window.press(KeyMeaning::Char('n'), ALT);
        // Without a mark in the new one nothing is selected, and nothing moves.
        let below = down(&mut window);
        window.run(NOTATION_SCIENTIFIC);
        assert_eq!(window.app().result_reading().selected(), None);
        assert_eq!(window.result_offset(), below, "{tier:?}");
        // The numerator gives way to the number, which stays selected then.
        window.run(NOTATION_FRACTION);
        window.press(KeyMeaning::Char(']'), CTRL);
        window.press(KeyMeaning::Named(NamedKey::DOWN), 0);
        let below = down(&mut window);
        window.run(NOTATION_SCIENTIFIC);
        assert!(window.result_offset() < below, "{tier:?}");
        let below = down(&mut window);
        for id in [NOTATION_FRACTION, NOTATION_SCIENTIFIC] {
            window.run(id);
            assert_eq!(window.result_offset(), below, "{tier:?}: {id}");
        }
    }
}

#[test]
fn the_line_of_the_settings_has_its_role_its_name_and_all_settings() {
    let mut window = Window::new(FontTier::Standard);
    assert_eq!(window.settings(), "Fraction · 10 digits · Exact · Radians");
    window.run(DIGITS_06);
    assert_eq!(window.settings(), "Decimal · 6 digits · Exact · Radians");
    window.shell.app_mut().set_locale(Locale::De);
    window.shell.runtime_mut().mark_view_dirty();
    window.settle();
    assert_eq!(
        window.said("Anzeigeeinstellungen"),
        "Dezimal · 6 Ziffern · Exakt · Bogenma\u{df}"
    );
}

/// The calculator as it is laid out at the font size `tier` without a window: with the
/// result `1/3`, or with a job that `runs` and its progress, and with `keys` typed into
/// the empty line afterwards.
fn laid_out(tier: FontTier, keys: &str, runs: bool) -> LayoutTree {
    let mut jobs = Jobs::new(JobLayer::new(ControllableBackend::new(), Box::new(Still))).unwrap();
    let mut plan = Plan::new().request(RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(b"value\t1\t0\t0\t1/3\n".to_vec()),
        EchoedVersions::new(1, 0, 0),
    ));
    if runs {
        plan = plan.gate(Gate::Finished, Release::Manual);
    }
    jobs.layer_mut().controllable().plan(0, plan);
    let mut app = Calculator::new(jobs.session());
    let mut runtime = Runtime::new();
    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let press = |meaning| Event::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x51),
            meaning,
            mods: ModSet::EMPTY,
            action: KeyAction::Press,
            time: MonoTime::ZERO,
            synthetic: false,
        },
    };
    let mut input = Input::new(MonoTime::ZERO);
    input.events = vec![Event::FocusIn { surface, stamp }];
    runtime.round(&mut app, input).finish(&app);
    let mut input = Input::new(MonoTime::ZERO);
    input.events = vec![
        press(KeyMeaning::Char('1')),
        press(KeyMeaning::Named(NamedKey::EXECUTE)),
    ];
    let mut round = runtime.round(&mut app, input);
    let effects = round.take_effects();
    round.finish(&app);
    let mut input = Input::new(MonoTime::ZERO);
    input.receipts = execute(&mut jobs, effects);
    jobs.take_reports(&mut input.reports);
    runtime.round(&mut app, input).finish(&app);
    assert_eq!(app.has_running_job(), runs);
    assert_eq!(app.shown_result().is_some(), !runs);
    app.set_progress_phase(runs.then_some(40));

    let mut input = Input::new(MonoTime::ZERO);
    input.events = vec![press(KeyMeaning::Named(NamedKey::DELETE))];
    input
        .events
        .extend(keys.chars().map(|c| press(KeyMeaning::Char(c))));
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
    let size = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).unwrap();
    let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
    let layout = LayoutInput::new(&mut fonts, 0, tokens).surface(surface, size);
    let output = runtime.round(&mut app, input).finish_with(&app, layout);
    // A reader hears all settings in every window.
    let nodes = output.accessibility.iter();
    let mut nodes = nodes.flat_map(|(_, update)| &update.nodes);
    let line = nodes.find(|(_, node)| node.label() == Some("Display settings"));
    let line = line.and_then(|(_, node)| node.value());
    assert_eq!(line, Some("Fraction · 10 digits · Exact · Radians"));
    runtime.layout(surface).unwrap().clone()
}

/// An input of a line, of a fraction or of three in one another, a text below it and a
/// job that runs, and at which sizes of the text there is no room for the settings then.
#[test]
fn the_line_of_the_settings_is_there_exactly_when_two_more_lines_are() {
    use FontTier::{Double, ExtraLarge, Large};
    for (keys, runs, missing) in [
        ("", false, &[][..]),
        ("log(", false, &[Double]),
        ("/", false, &[Double]),
        ("/log(", false, &[ExtraLarge, Double]),
        ("///", false, &[Double]),
        ("///log(", false, &[ExtraLarge, Double]),
        ("", true, &[Double]),
        ("log(", true, &[Double]),
        ("///", true, &[ExtraLarge, Double]),
        ("///log(", true, &[Large, ExtraLarge, Double]),
        // The input has the most room that it can get, which leaves three lines, or at
        // the two largest sizes half of the room.
        ("/////////", false, &[ExtraLarge, Double]),
    ] {
        for tier in FontTier::ALL {
            let what = format!("{keys:?} {runs} {tier:?}");
            let laid = laid_out(tier, keys, runs);
            let children: Vec<&TreeBox> = {
                let boxes = laid.boxes().iter();
                boxes.filter(|own| own.parent == Some(0)).collect()
            };
            let named = |name: &str| children.iter().find(|own| own.kind.name() == name);
            assert_eq!(named("label").is_some(), keys.ends_with('('), "{what}");
            assert_eq!(named("progress-indicator").is_some(), runs, "{what}");

            // What is left beside the padding, the gaps and what has its height before
            // the settings: with less than three lines they are not there.
            let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
            let line = tokens.line_height(FontSize::Body).unwrap().units();
            let space = |space| tokens.space(space).units();
            let gaps = i32::try_from(children.len()).unwrap() - 1;
            let before = children.iter();
            let before = before
                .filter(|own| !matches!(own.kind.name(), "scroll" | "settings-line" | "history"));
            let before: i32 = before.map(|own| own.size.height().units()).sum();
            let left = SURFACE_HEIGHT.cast_signed() * 64
                - 2 * space(Space::M)
                - gaps * space(Space::S)
                - before;
            let is_there = !missing.contains(&tier);
            assert_eq!(left >= 3 * line, is_there, "{what}: {left} of {line}");
            let settings = named("settings-line").unwrap();
            assert_eq!(settings.skipped, !is_there, "{what}");
            let height = if is_there { line } else { 0 };
            assert_eq!(settings.size.height().units(), height, "{what}");
            // The history has what is left then, at least a line where there is one.
            let result = named("scroll").unwrap().size.height().units();
            let history = named("history").unwrap().size.height().units();
            let gap = if is_there { 0 } else { space(Space::S) };
            assert_eq!(history, (left + gap - height).max(0) - result, "{what}");
            assert!(is_there <= (history >= line), "{what}: {history}");
        }
    }
}
