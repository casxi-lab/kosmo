//! Long results in the window of the calculator, driven by keys: places where
//! parts are left out open and close without a new job and without a change of
//! what is read out or copied, they are those of the terminal, a selected one
//! comes into view, and what the window keeps does not grow when the same is
//! done again.

// The accessibility tree and the pixels need the test hooks, and the query of
// the tree is in the facade only with the call probes; without both, which only
// the command line turns on, this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test helpers construct known valid calculator states"
)]

use kosmo_calc::{
    CalcAuxSurfaces, Calculator, Jobs, RESULT_NAME, SURFACE_FORMAT, SURFACE_HEIGHT,
    headless_backend, main_surface, resources, run_to_idle,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Plan};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_math_controls::MAX_VIEW_BYTES;
use kosmo_sdk::kosmo_math_model::display::{Answer, Content, DisplayItem, ValueKind};
use kosmo_sdk::kosmo_math_model::presentation::{Elided, Omission, Opened, shorten_value};
use kosmo_sdk::kosmo_math_model::version::Versions;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_platform::{
    Capabilities, MAX_CLIPBOARD_BYTES, PlatformCaps, PlatformEvent, PlatformTestHooks, SurfacePort,
};
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    Appearance, COPY, Command, ContrastMode, CopyError, FontTier, ListPlace, Locale, Reading,
    Shell, Stamp, StoreClass, SurfaceId, WidgetId,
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

/// Alt, and Alt with Shift, in the modifiers of a key.
const ALT: u16 = 0x04;
const ALT_SHIFT: u16 = 0x06;

/// Selects the next place where parts are left out or the one before, opens it,
/// and closes what was opened last.
const NEXT: (KeyMeaning, u16) = (KeyMeaning::Char('n'), ALT);
const PREVIOUS: (KeyMeaning, u16) = (KeyMeaning::Char('b'), ALT);
const MORE: (KeyMeaning, u16) = (KeyMeaning::Named(NamedKey::EXECUTE), ALT);
const LESS: (KeyMeaning, u16) = (KeyMeaning::Named(NamedKey::EXECUTE), ALT_SHIFT);

/// Scrolls the result to its sides.
const LEFT: (KeyMeaning, u16) = (KeyMeaning::Named(NamedKey::LEFT), ALT_SHIFT);
const RIGHT: (KeyMeaning, u16) = (KeyMeaning::Named(NamedKey::RIGHT), ALT_SHIFT);

/// Scrolls the result up by most of its height.
const PAGE_UP: (KeyMeaning, u16) = (KeyMeaning::Named(NamedKey::PAGE_UP), ALT);

/// The child of the window that shows the result, the one with the settings, and the
/// one with the history.
const RESULT: usize = 1;
const SETTINGS: usize = 2;
const HISTORY: usize = 3;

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

    fn settle(&mut self) {
        let (shell, backend) = (&mut self.shell, &mut self.backend);
        run_to_idle(shell, backend, self.main, &mut self.aux).unwrap();
    }

    fn press(&mut self, (meaning, mods): (KeyMeaning, u16)) {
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

    fn named(&mut self, key: NamedKey) {
        self.press((KeyMeaning::Named(key), 0));
    }

    /// Submits the line, whose job reports `content`.
    fn evaluate(&mut self, content: &Content) {
        let source = self.shell.app().scratchpad().versions().source.get();
        let line = match content {
            Content::Value(text) => format!("value\t{source}\t0\t0\t{text}\n"),
            Content::Answer(answer) => {
                let condition = answer.condition.as_deref().unwrap_or("-");
                let text = &answer.text;
                format!("answer\t{source}\t0\t0\tfunction-value\t{text}\t{condition}\t-\n")
            }
            other => panic!("not reported by a job here: {other:?}"),
        };
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(line.into_bytes()),
            EchoedVersions::new(source, 0, 0),
        );
        let jobs = self.shell.port_mut().layer_mut().controllable();
        jobs.plan(jobs.received(), Plan::new().request(report));
        self.named(NamedKey::EXECUTE);
    }

    /// Types a digit more and submits the line, whose job reports `content`.
    fn submit(&mut self, content: &Content) {
        self.press((KeyMeaning::Char('1'), 0));
        self.evaluate(content);
    }

    /// How many jobs were submitted.
    fn jobs(&mut self) -> usize {
        self.shell.port_mut().layer_mut().controllable().received()
    }

    /// The pixels of the window.
    fn pixels(&self) -> Vec<u8> {
        let shown = self.backend.read_back(self.main).unwrap().unwrap();
        shown.bytes.to_vec()
    }

    /// The pixels of the window without the rows of the line of the settings.
    fn pixels_beside_the_settings(&self) -> Vec<u8> {
        let tree = self.shell.runtime().tree();
        let settings = tree.children(tree.root().unwrap())[SETTINGS];
        let laid = self.shell.runtime().layout(self.main).unwrap();
        let mut boxes = laid.boxes().iter();
        let settings = boxes.find(|own| own.widget == settings).unwrap();
        let top = settings.position.y.units();
        let end = top + settings.size.height().units();
        assert!(end > top);
        let mut pixels = self.pixels();
        let row = pixels.len() / usize::try_from(SURFACE_HEIGHT).unwrap();
        let [top, end] = [top.div_euclid(64), (end + 63).div_euclid(64)];
        let rows = [top, end].map(|at| usize::try_from(at).unwrap() * row);
        pixels.drain(rows[0]..rows[1]);
        pixels
    }

    /// The accessibility value of the result, and what is copied of it.
    fn texts(&mut self) -> (String, Result<String, CopyError>) {
        let tree = self.backend.a11y_tree(self.main).unwrap().unwrap();
        let id = find(tree, Role::Status, RESULT_NAME).unwrap();
        let value = tree.node(id).unwrap().value().unwrap().to_string();
        let time = MonoTime::from_nanos(self.time);
        let copy = Command {
            id: COPY,
            text: None,
        };
        assert!(self.shell.dispatch_command(&copy, time));
        let app = self.shell.app_mut();
        let copied = match app.take_clipboard_write_request() {
            Some(request) => Ok(String::from_utf8(request.snapshot.bytes).unwrap()),
            None => Err(app.last_copy_error().unwrap()),
        };
        self.settle();
        (value, copied)
    }

    /// What is left out of the result that is shown.
    fn omissions(&self) -> Vec<Omission> {
        let app = self.shell.app();
        app.result_reading().omissions(app.shown_result().unwrap())
    }

    fn counts(&self) -> Vec<usize> {
        self.omissions().iter().map(Omission::count).collect()
    }

    /// Where the history is scrolled to.
    fn history(&self) -> ListPlace {
        let tree = self.shell.runtime().tree();
        let list = tree.children(tree.root().unwrap())[HISTORY];
        tree.state(list).unwrap().list().place
    }

    /// The offset of the scroll view that is the child `nth` of the window.
    fn offset(&self, nth: usize) -> i32 {
        let tree = self.shell.runtime().tree();
        let view: WidgetId = tree.children(tree.root().unwrap())[nth];
        tree.state(view).unwrap().offset().units()
    }

    /// How far the result is scrolled to the right.
    fn aside(&self) -> i32 {
        let tree = self.shell.runtime().tree();
        let view = tree.children(tree.root().unwrap())[RESULT];
        let aside = tree.children(view)[0];
        tree.state(aside).unwrap().offset().units()
    }

    fn look(&mut self, contrast: ContrastMode, tier: FontTier) {
        let appearance = Appearance::new(contrast, tier);
        self.shell.app_mut().set_appearance(appearance);
        self.shell.runtime_mut().mark_view_dirty();
        self.settle();
    }

    fn readings(&self) -> [Reading; 4] {
        let readings = self.shell.readings();
        StoreClass::ALL.map(|class| readings.of(class))
    }
}

/// `content` with the versions 0, which change nothing of its parts.
fn item(content: &Content) -> DisplayItem {
    DisplayItem {
        versions: Versions::default(),
        content: content.clone(),
    }
}

fn value(text: impl Into<String>) -> Content {
    Content::Value(text.into())
}

/// `(x+1)^40` multiplied out, as kalyx writes it.
fn expansion() -> String {
    let mut coefficient: u64 = 1;
    let mut terms = Vec::new();
    for power in 0..=40 {
        let factor = match power {
            0 => String::new(),
            1 => "x".to_string(),
            _ => format!("x^{power}"),
        };
        terms.push(match (coefficient, factor.as_str()) {
            (_, "") => coefficient.to_string(),
            (1, _) => factor,
            _ => format!("{coefficient}*{factor}"),
        });
        coefficient = coefficient * (40 - power) / (power + 1);
    }
    terms.join(" + ")
}

/// The product of `count` numbered names that begin with `name`.
fn product(name: &str, count: usize) -> String {
    let factors: Vec<String> = (1..=count).map(|index| format!("{name}{index}")).collect();
    factors.join("*")
}

#[test]
fn a_long_result_opens_in_steps_and_closes_again_without_a_new_job() {
    let mut window = Window::new(FontTier::Standard);
    let whole = value(expansion());
    window.submit(&whole);
    let texts = window.texts();
    let text = expansion();
    assert_eq!(texts.0, format!("value (source 1, settings 0): {text}"));
    assert_eq!(texts.1.as_ref(), Ok(&text));

    assert_eq!(window.counts(), [31]);
    let mut seen = vec![window.pixels()];
    for (key, counts) in [
        (NEXT, vec![31]),
        (MORE, vec![21]),
        (MORE, vec![]),
        // There is nothing more to open.
        (MORE, vec![]),
        (LESS, vec![21]),
        (LESS, vec![31]),
        (LESS, vec![31]),
    ] {
        window.press(key);
        assert_eq!(window.counts(), counts, "{key:?}");
        assert_eq!(window.texts(), texts, "{key:?}");
        seen.push(window.pixels());
    }
    // Each step is seen, and closing goes back over the same pictures.
    let [closed, selected, opened, all, last @ ..] = &seen[..] else {
        panic!("{} pictures", seen.len());
    };
    assert!(closed != selected && selected != opened && opened != all);
    let expected = [all, opened, selected, selected];
    assert!(last.iter().eq(expected));
    assert_eq!(window.jobs(), 1);
}

#[test]
fn another_result_forgets_what_was_opened_and_an_edit_does_not() {
    let mut window = Window::new(FontTier::Standard);
    let whole = value(expansion());
    window.submit(&whole);
    // Nothing is selected yet, so this opens the first place.
    window.press(MORE);
    assert_eq!(window.counts(), [21]);
    window.press((KeyMeaning::Char('+'), 0));
    window.look(ContrastMode::HighContrast, FontTier::Large);
    assert_eq!(window.counts(), [21]);
    window.submit(&value("1/2"));
    assert!(window.counts().is_empty());
    let cleared = window.shell.app().result_reading().clone();
    assert_eq!(cleared.omission(), None);
    // With nothing left out the keys do nothing.
    for key in [NEXT, MORE, LESS] {
        window.press(key);
        assert_eq!(window.shell.app().result_reading(), &cleared);
    }
    window.submit(&whole);
    window.press(MORE);
    window.submit(&whole);
    assert_eq!(window.counts(), [31]);
}

#[test]
fn the_result_leaves_out_what_the_terminal_does() {
    // The cases of the terminal: a sum, a product, and a number with a
    // condition, which stays whole.
    let terms: Vec<String> = (1..=30).map(|index| format!("x{index}")).collect();
    let answer = Content::Answer(Answer {
        kind: ValueKind::FunctionValue,
        text: "1234567890".repeat(9),
        condition: Some(format!("{} != 0", terms.join(" + "))),
        assumptions: None,
    });
    for (content, expected) in [
        (value(expansion()), (Elided::Terms, 31)),
        (value(product("factor", 30)), (Elided::Factors, 20)),
        (answer, (Elided::Digits, 70)),
    ] {
        let mut window = Window::new(FontTier::Standard);
        window.submit(&content);
        let omissions = window.omissions();
        let kinds = omissions.iter().map(|left| (left.what(), left.count()));
        assert_eq!(kinds.collect::<Vec<_>>(), [expected]);
        let parts = item(&content).parts().unwrap();
        let terminal = shorten_value(&parts, &Opened::new()).unwrap();
        assert_eq!(omissions, terminal.omissions());
    }
}

#[test]
fn a_text_beyond_its_bound_is_cut_and_not_copied_whatever_is_opened() {
    let ones = |count: usize| vec!["1"; count].join("+");
    // One byte less than two for each number.
    let most = ones(MAX_VIEW_BYTES / 2) + "1";
    assert_eq!((most.len(), MAX_VIEW_BYTES), (4_096, MAX_CLIPBOARD_BYTES));
    let beyond = most.clone() + "1";
    let head = "value (source 1, settings 0): ";
    let too_large = CopyError::TooLarge {
        bytes: 4_097,
        limit: MAX_CLIPBOARD_BYTES,
    };
    for (text, read, copied) in [
        (&most, format!("{head}{most}"), Ok(most.clone())),
        (
            &beyond,
            format!("{head}{most} ... (4097 bytes)"),
            Err(too_large),
        ),
    ] {
        let mut window = Window::new(FontTier::Standard);
        let content = value(text);
        window.submit(&content);
        let texts = (read, copied);
        assert_eq!(window.texts(), texts);
        window.press(MORE);
        assert_eq!(window.counts(), [2_048 - 20]);
        assert_eq!(window.texts(), texts);
    }
}

#[test]
fn the_selected_place_comes_into_view() {
    let mut window = Window::new(FontTier::Standard);
    let products: Vec<String> = ('a'..='l')
        .map(|name| product(&name.to_string(), 40))
        .collect();
    let content = value(products.join(" + "));
    window.submit(&content);
    assert_eq!(window.counts(), [30; 12]);
    let mut offsets = vec![window.offset(RESULT)];
    for _ in 0..12 {
        window.press(NEXT);
        offsets.push(window.offset(RESULT));
    }
    assert_eq!(offsets[0], 0);
    assert!(offsets.is_sorted() && offsets[12] > 0, "{offsets:?}");
    // The first place is the next one after the last, and it is near the top.
    window.press(NEXT);
    assert!(window.offset(RESULT) < offsets[12]);
    assert_eq!(window.offset(HISTORY), 0);
    // The one before the first is the last.
    let selected = |window: &Window| window.shell.app().result_reading().omission();
    let places = window.omissions();
    assert_eq!(selected(&window), Some(places[0].id()));
    window.press(PREVIOUS);
    assert_eq!(selected(&window), Some(places[11].id()));
    window.press(PREVIOUS);
    assert_eq!(selected(&window), Some(places[10].id()));

    // The first move in a result counts as another one than the first in the
    // result before.
    let mut window = Window::new(FontTier::Standard);
    for _ in 0..2 {
        window.submit(&content);
        assert_eq!(window.offset(RESULT), 0);
        window.press(PREVIOUS);
        assert!(window.offset(RESULT) > 0);
    }
}

#[test]
fn what_is_left_out_is_said_in_the_language_of_the_interface() {
    let pixels = |locale, content: &Content| {
        let mut window = Window::new(FontTier::Standard);
        window.shell.app_mut().set_locale(locale);
        window.submit(content);
        window.pixels_beside_the_settings()
    };
    let [short, long] = [value("1/2"), value(expansion())];
    assert!(pixels(Locale::En, &short) == pixels(Locale::De, &short));
    assert!(pixels(Locale::En, &long) != pixels(Locale::De, &long));
}

#[test]
fn a_wide_result_scrolls_to_both_sides_and_the_next_one_starts_at_its_left() {
    let mut window = Window::new(FontTier::Standard);
    let wide = value(format!("({})/7", product("factor", 20)));
    window.submit(&wide);
    assert!(window.counts().is_empty());
    let mut offsets = vec![window.aside()];
    for key in [RIGHT, RIGHT, LEFT, RIGHT, LEFT, LEFT, LEFT, RIGHT] {
        window.press(key);
        offsets.push(window.aside());
    }
    let step = offsets[1];
    assert!(step > 0);
    let steps = [0, 1, 2, 1, 2, 1, 0, 0, 1];
    assert_eq!(offsets, steps.map(|steps| steps * step));
    window.submit(&wide);
    assert_eq!(window.aside(), 0);
}

#[test]
fn the_shell_gives_the_readings_of_all_classes_with_their_bounds() {
    let mut window = Window::new(FontTier::Standard);
    window.submit(&value("1/2"));
    // A new line begins without any steps.
    window.press((KeyMeaning::Char('+'), 0));
    let readings = window.readings();
    let mebibyte = 1024 * 1024;
    let bounds = [
        (4_096, 4 * mebibyte),
        (8 * 4_096, 16 * mebibyte),
        (32, 4 * mebibyte),
        (200, 8 * mebibyte),
    ];
    let found = readings.map(|reading| (reading.most_entries, reading.most_bytes));
    assert_eq!(found, bounds);
    for (class, reading) in StoreClass::ALL.into_iter().zip(readings) {
        assert!(reading.entries > 0, "{class:?}");
        assert!(reading.bytes > reading.entries, "{class:?}: {reading:?}");
        assert!(reading.bytes <= reading.most_bytes, "{class:?}");
    }
}

#[test]
fn another_text_size_drops_the_caches_and_another_contrast_does_not() {
    let sizes = |window: &Window| window.readings().map(|reading| reading.entries);
    let content = value(expansion());
    let mut window = Window::new(FontTier::Standard);
    window.submit(&content);
    window.press(MORE);
    let first = window.pixels();
    let [glyphs, layouts, history, undo] = sizes(&window);
    // The glyphs of a letter stay after it is gone.
    window.press((KeyMeaning::Char('z'), 0));
    window.named(NamedKey::DELETE);
    let with_letter = sizes(&window)[0];
    assert!(with_letter > glyphs);
    window.look(ContrastMode::HighContrast, FontTier::Standard);
    assert!(window.pixels() != first);
    assert_eq!(sizes(&window)[0], with_letter);

    // In another size they do not, and the window looks like one that never had
    // the first size, once both show the start of the result.
    window.look(ContrastMode::Standard, FontTier::Double);
    let mut other = Window::new(FontTier::Double);
    other.submit(&content);
    other.press(MORE);
    other.press((KeyMeaning::Char('z'), 0));
    other.named(NamedKey::DELETE);
    for window in [&mut window, &mut other] {
        while window.offset(RESULT) > 0 {
            window.press(PAGE_UP);
        }
    }
    assert!(window.pixels() == other.pixels());
    let double = sizes(&window);
    assert!(double[0] < sizes(&other)[0]);
    assert_eq!(double[1..], sizes(&other)[1..]);
    assert_eq!((double[1], double[2]), (layouts, history));
    assert!(double[3] > undo);
    // What was opened stays open.
    assert_eq!(window.counts(), [21]);
}

/// Checks that `action`, done twenty times in `window`, leaves the readings of
/// all classes as they were after the first time.
fn repeats(window: &mut Window, what: &str, mut action: impl FnMut(&mut Window)) {
    action(window);
    let first = window.readings();
    assert!(first.iter().all(|reading| reading.entries > 0), "{what}");
    for turn in 2..=20 {
        action(window);
        assert_eq!(window.readings(), first, "{what}, turn {turn}");
    }
}

#[test]
fn what_is_kept_does_not_grow_when_the_same_is_done_again() {
    let mut window = Window::new(FontTier::Standard);
    let half = value("1/2");
    // The history is full, every number in its entries has as many digits as
    // in the turns that are compared, and every digit has been at every place
    // in its pixel.
    for _ in 0..WARM {
        window.submit(&half);
        window.named(NamedKey::DELETE);
    }
    let [.., history, _] = window.readings();
    assert_eq!(history.entries, history.most_entries);

    repeats(&mut window, "evaluate and clear", |window| {
        window.submit(&half);
        window.named(NamedKey::DELETE);
    });
    repeats(&mut window, "scroll the history", |window| {
        while !window.history().at_end {
            window.named(NamedKey::PAGE_DOWN);
        }
        assert!(!window.history().at_start);
        while !window.history().at_start {
            window.named(NamedKey::PAGE_UP);
        }
    });
    repeats(&mut window, "select every entry", |window| {
        while !window.history().at_end {
            window.named(NamedKey::DOWN);
        }
        while window.shell.app().focused_history_entry().is_some() {
            window.named(NamedKey::UP);
        }
        assert!(window.history().at_start);
    });
    repeats(&mut window, "another text size", |window| {
        window.look(ContrastMode::Standard, FontTier::Large);
        window.look(ContrastMode::Standard, FontTier::Standard);
    });
}

/// How many lines are submitted before the readings are compared.
const WARM: usize = 140;
