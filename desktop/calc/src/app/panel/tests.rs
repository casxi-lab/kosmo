//! The panels in the calculator on the headless backend, by keys: opening, choosing
//! and closing them, and the line about the argument at the cursor.

use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate};
use kosmo_sdk::kosmo_math_controls::FUNCTIONS;
use kosmo_sdk::kosmo_platform::{
    Capabilities as _, ClipboardPort as _, Clock as _, PlatformCaps, PlatformEvent,
    SurfacePort as _,
};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, NamedKey, PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    Appearance, ContrastMode, FontSize, FontTier, KeyMapProfile, Locale, MenuItem,
    OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OPEN_FUNCTIONS, OPEN_TEMPLATES, Shell, Stamp,
    SurfaceId, Tokens, TreeBox,
};

use super::super::tests::{calculator, deliver, largest_frame, submit, value};
use crate::{
    CalcAuxSurfaces, Calculator, Jobs, LARGEST_PARTS, Operation, SURFACE_FORMAT, headless_backend,
    main_surface, resources, run_to_idle,
};

const CTRL: u16 = 0x01;
const SHIFT: u16 = 0x02;
const ALT: u16 = 0x04;

/// The calculator on the headless backend, whose surfaces get the focus from the
/// test, as the display server gives it to them.
struct Window {
    shell: Shell<Calculator<ControllableBackend>>,
    backend: HeadlessBackend,
    main: SurfaceId,
    aux: CalcAuxSurfaces,
    /// The surface that has the focus, and its stamp.
    focused: (SurfaceId, Stamp),
}

impl Window {
    fn new() -> Window {
        let (app, jobs) = calculator();
        Window::over(app, jobs)
    }

    fn over(app: Calculator<ControllableBackend>, jobs: Jobs<ControllableBackend>) -> Window {
        let output = headless_backend().unwrap().caps().output();
        // The popups are translucent.
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let main = backend.create_surface(main_surface().unwrap()).unwrap();
        let mut window = Window {
            shell: Shell::new(app, jobs),
            backend,
            main,
            aux: CalcAuxSurfaces::new(output),
            focused: (main, Stamp::new(Epoch::new(1), FocusGen::new(1))),
        };
        window.settle();
        window.focused.1 = window.shell.runtime().focus(main).unwrap().0;
        window
    }

    fn settle(&mut self) {
        let (shell, backend) = (&mut self.shell, &mut self.backend);
        run_to_idle(shell, backend, self.main, &mut self.aux).unwrap();
    }

    fn app(&self) -> &Calculator<ControllableBackend> {
        self.shell.app()
    }

    /// Gives the focus to `surface`, which gets a new generation.
    fn focus(&mut self, surface: SurfaceId) {
        let Stamp { epoch, generation } = self.focused.1;
        let stamp = Stamp::new(epoch, FocusGen::new(generation.get() + 1));
        self.focused = (surface, stamp);
        self.backend
            .inject(PlatformEvent::FocusIn { surface, stamp })
            .unwrap();
        self.settle();
    }

    /// Presses a key where the focus is. Then the surface that is on top has it.
    fn key(&mut self, meaning: KeyMeaning, mods: u16) {
        let (surface, stamp) = self.focused;
        let event = KeyEvent {
            usage: HidUsage::new(0x07, 0x51),
            meaning,
            mods: ModSet::from_bits(mods),
            action: KeyAction::Press,
            time: self.backend.now(),
            synthetic: false,
        };
        self.backend
            .inject(PlatformEvent::Key {
                surface,
                stamp,
                event,
            })
            .unwrap();
        self.settle();
        let aux = &self.aux;
        let popup = aux.panel_surface().or(aux.palette_surface());
        let on_top = popup.or(aux.popup_surface()).unwrap_or(self.main);
        if on_top != self.focused.0 {
            self.focus(on_top);
        }
    }

    fn named(&mut self, key: NamedKey) {
        self.key(KeyMeaning::Named(key), 0);
    }

    fn typed(&mut self, text: &str) {
        text.chars().for_each(|c| self.key(KeyMeaning::Char(c), 0));
    }

    /// The line and its cursor, as the record shows them.
    fn line(&self) -> String {
        let record = self.app().record();
        let line = record.iter().find_map(|line| line.strip_prefix("input "));
        line.unwrap().to_owned()
    }

    /// The titles of the entries that match in the open panel.
    fn titles(&self) -> Vec<&str> {
        let panel = self.app().active_panel().unwrap().panel();
        panel.matches().map(|entry| entry.title()).collect()
    }

    fn below(&self) -> Option<String> {
        let label = self.app().below_input();
        label.map(|label| label.text().to_owned())
    }
}

#[test]
fn a_key_of_each_profile_opens_each_panel_and_escape_leaves_the_line_alone() {
    for (profile, mods) in [(KeyMapProfile::Host, CTRL), (KeyMapProfile::Device, ALT)] {
        let mut window = Window::new();
        window.shell.runtime_mut().set_keymap_profile(profile);
        window.typed("1+23");
        window.key(KeyMeaning::Named(NamedKey::LEFT), SHIFT);
        let before = window.app().pad.line().state();
        for (key, first) in [('t', "Fraction"), ('f', "sin(z)")] {
            window.key(KeyMeaning::Char(key), mods);
            assert_eq!(window.titles().first(), Some(&first));
            assert_eq!(window.aux.panel_surface(), Some(window.focused.0));
            // The keys of the calculator are not those of the panel.
            window.key(KeyMeaning::Char('d'), CTRL);
            window.typed("s");
            window.named(NamedKey::CANCEL);
            assert!(window.app().active_panel().is_none());
            assert_eq!(window.aux.panel_surface(), None);
            assert_eq!(window.focused.0, window.main);
            assert_eq!(window.app().pad.line().state(), before);
            assert_eq!(window.app().operation(), Operation::Eval);
        }
        // The formula has the focus again.
        window.typed("4");
        assert_eq!(window.line(), "1+24 cursor 4");
    }
}

#[test]
fn what_is_chosen_goes_to_the_cursor_as_one_step_of_undo() {
    for (typed, back, key, query, expected) in [
        ("1+", 0, 't', "frac", "1+□/□ cursor 2.numerator.0"),
        ("1+2", 1, 't', "frac", "1+2/□ cursor 2.denominator.0"),
        ("1+", 0, 'f', "tan", "1+tan(□) cursor 6"),
        ("1+2", 1, 'f', "root", "1+root(2, □) cursor 10"),
        ("2", 0, 'f', "pi", "2 □pi cursor 4"),
    ] {
        let mut window = Window::new();
        window.typed(typed);
        for _ in 0..back {
            window.key(KeyMeaning::Named(NamedKey::LEFT), SHIFT);
        }
        let before = window.app().pad.line().state();
        window.key(KeyMeaning::Char(key), CTRL);
        window.typed(query);
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.line(), expected, "{query}");
        assert!(window.app().active_panel().is_none());
        assert_eq!(window.focused.0, window.main);
        window.key(KeyMeaning::Char('z'), CTRL);
        assert_eq!(window.app().pad.line().state(), before, "{query}");
    }
}

/// The calculator has seven operations in the panel; the others say where they
/// run.
#[test]
fn an_operation_that_the_calculator_has_becomes_the_current_one() {
    let mut window = Window::new();
    window.typed("x^2");
    window.key(KeyMeaning::Char('f'), CTRL);
    let panel = window.app().active_panel().unwrap().panel();
    let reasons: Vec<Option<&str>> = panel.matches().map(|entry| entry.reason()).collect();
    let operations = &reasons[18..];
    let count = |reason| operations.iter().filter(|other| **other == reason).count();
    assert_eq!(operations.len(), 65);
    assert_eq!(count(None), Operation::ALL.len());
    assert_eq!(count(Some("It runs only in the terminal")), 5);
    assert_eq!(count(Some("This version cannot run it")), 53);
    window.named(NamedKey::CANCEL);

    let before = window.app().pad.line().state();
    for operation in Operation::ALL.into_iter().rev() {
        window.key(KeyMeaning::Char('f'), CTRL);
        window.typed(operation.request().0.name());
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.app().operation(), operation);
        assert_eq!(window.app().pad.line().state(), before);
        let (_, name) = operation.label();
        assert!(window.below().unwrap().contains(name), "{name}");
    }
    // One that it does not have does nothing, and the panel stays open.
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("simplify");
    window.named(NamedKey::EXECUTE);
    assert_eq!(window.app().operation(), Operation::Eval);
    assert_eq!(window.titles(), ["simplify <input>"]);
}

#[test]
fn a_panel_that_opens_over_a_selected_entry_goes_back_to_the_line() {
    for end in [NamedKey::CANCEL, NamedKey::EXECUTE] {
        let (mut app, mut jobs) = calculator();
        submit(&mut app, &mut jobs, "1", value("1"), None);
        deliver(&mut app, &mut jobs);
        let mut window = Window::over(app, jobs);
        window.named(NamedKey::DOWN);
        assert!(window.app().selection.entry().is_some());
        window.key(KeyMeaning::Char('t'), CTRL);
        let panel = window.app().active_panel().unwrap().panel();
        assert!(panel.matches().all(|entry| entry.reason().is_none()));
        assert_eq!(window.app().selection.entry(), None);
        window.named(end);
        assert_eq!(window.app().selection.entry(), None);
        window.typed("2");
        let expected = match end {
            NamedKey::CANCEL => "12 cursor 2",
            _ => "1□(2/□) cursor 1.numerator.1",
        };
        assert_eq!(window.line(), expected);
    }
}

#[test]
fn the_context_menu_and_the_command_palette_open_the_panels() {
    for (opener, key) in [(OPEN_CONTEXT_MENU, 'm'), (OPEN_COMMAND_PALETTE, 'p')] {
        for (id, first) in [(OPEN_TEMPLATES, "Fraction"), (OPEN_FUNCTIONS, "sin(z)")] {
            let mut window = Window::new();
            window.key(KeyMeaning::Char(key), CTRL);
            let is_it = |item: &MenuItem| matches!(item, MenuItem::Action(state) if state.id == id);
            let row = if let Some(menu) = window.app().active_menu() {
                let items = menu.open().model().items().iter();
                items.filter(|item| !item.is_separator()).position(is_it)
            } else {
                let mut matches = window
                    .app()
                    .active_palette()
                    .unwrap()
                    .open()
                    .matches()
                    .iter();
                matches.position(|matched| matched.state.id == id)
            };
            for _ in 0..row.unwrap() {
                window.named(NamedKey::DOWN);
            }
            window.named(NamedKey::EXECUTE);
            assert_eq!(window.titles().first(), Some(&first), "{opener} {id}");
            assert_eq!(window.aux.popup_surface(), None);
            assert_eq!(window.aux.palette_surface(), None);
            // The focus comes to the window before it comes to the panel.
            window.typed("s");
            window.named(NamedKey::EXECUTE);
            assert!(window.app().active_panel().is_none());
            assert!(!window.app().pad.line().items().is_empty());
        }
    }
}

#[test]
fn the_clipboard_works_in_the_query_of_a_panel() {
    let mut window = Window::new();
    window.typed("1");
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("cos");
    window.key(KeyMeaning::Char('c'), CTRL);
    let copied = window.backend.get_clipboard(window.focused.0, "text/plain");
    assert_eq!(copied.unwrap().unwrap().bytes, b"cos");
    window.key(KeyMeaning::Char('x'), CTRL);
    assert_eq!(window.titles().len(), 83);
    window.key(KeyMeaning::Char('v'), CTRL);
    assert_eq!(window.titles().first(), Some(&"cos(z)"));
    assert_eq!(window.line(), "1 cursor 1");
}

#[test]
fn a_panel_closes_without_a_choice_when_the_focus_or_its_surface_goes() {
    let mut window = Window::new();
    window.key(KeyMeaning::Char('t'), CTRL);
    window.focus(window.main);
    assert!(window.app().active_panel().is_none());
    assert_eq!(window.aux.panel_surface(), None);

    window.key(KeyMeaning::Char('t'), CTRL);
    let surface = window.aux.panel_surface().unwrap();
    window.backend.close_surface(surface).unwrap();
    window.settle();
    assert!(window.app().active_panel().is_none());
    assert_eq!(window.aux.panel_surface(), None);
    assert!(window.app().pad.line().items().is_empty());

    // Another one opens afterwards.
    window.focus(window.main);
    window.key(KeyMeaning::Char('f'), CTRL);
    assert_eq!(window.titles().len(), 83);
}

/// The line below the input says which argument is written, in the language of the
/// interface, and gives way to what is wrong.
#[test]
fn the_argument_at_the_cursor_is_explained_below_the_input() {
    let mut window = Window::new();
    let count = |window: &Window| {
        let tree = window.shell.runtime().tree();
        tree.children(tree.root().unwrap()).len()
    };
    let without = count(&window);
    window.typed("ro");
    assert_eq!((window.below(), count(&window)), (None, without));
    window.typed("ot(p, ");
    let hint = window.below().unwrap();
    assert!(hint.starts_with("root, argument 2 (index): "), "{hint}");
    assert_eq!(count(&window), without + 1);
    window.typed("sin(");
    assert!(window.below().unwrap().starts_with("sin, argument 1 (z): "));

    // A refused edit comes first, and the next key takes it away.
    window.typed("§");
    let refused = window.below().unwrap();
    assert!(!refused.starts_with("sin, argument 1 (z): "), "{refused}");
    window.typed("x");
    assert!(window.below().unwrap().starts_with("sin, argument 1 (z): "));

    window.shell.app_mut().set_locale(Locale::De);
    window.typed(")");
    let hint = window.below().unwrap();
    assert!(hint.starts_with("root, Argument 2 (index): "), "{hint}");

    // What is wrong with the line comes first too, until the line changes.
    window.typed("+)");
    window.shell.app_mut().set_locale(Locale::En);
    window.typed(")");
    assert_eq!((window.below(), count(&window)), (None, without));
}

/// Each function with the cursor in each of its arguments.
fn each_argument() -> impl Iterator<Item = (&'static str, usize, String)> {
    FUNCTIONS.iter().flat_map(|function| {
        let numbers = 1..=function.parameters.len();
        numbers.map(|number| {
            let line = format!("{}({}", function.name, "1, ".repeat(number - 1));
            (function.name, number, line)
        })
    })
}

/// The text about an argument is one line high whatever the size of the text is,
/// and shows at least the name of the function and the number of the argument.
#[test]
fn the_text_about_an_argument_is_one_line_high_and_starts_with_what_matters() {
    let mut window = Window::new();
    for tier in FontTier::ALL {
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        let line_height = Tokens::for_appearance(appearance).line_height(FontSize::Body);
        for (name, number, line) in each_argument() {
            let app = window.shell.app_mut();
            app.set_appearance(appearance);
            app.pad.clear().unwrap();
            app.pad.insert_text(&line).unwrap();
            window.shell.runtime_mut().mark_view_dirty();
            window.settle();
            let hint = window.below().unwrap();
            let layout = window.shell.runtime().layout(window.main).unwrap();
            let is_hint =
                |shown: &&TreeBox| shown.kind.name() == "label" && shown.parent == Some(0);
            let shown = layout.boxes().iter().find(is_hint).unwrap();
            let [first] = shown.text.as_ref().unwrap().paragraph.lines() else {
                panic!("{hint}: not one line");
            };
            assert_eq!(Some(shown.size.height()), line_height, "{hint}");
            let shown = &hint[first.text()];
            let least = format!("{name}, argument {number}");
            assert!(shown.starts_with(&least), "{tier:?}: {shown} of {hint}");
        }
    }
}

/// The longest text about an argument stays within the share of the parts of the
/// window that draw little, together with what else is among them.
#[test]
fn the_text_about_an_argument_draws_little() {
    let [.., [most_items, most_commands]] = LARGEST_PARTS;
    for locale in [Locale::En, Locale::De, Locale::QpsPloc] {
        let (mut app, mut jobs) = calculator();
        app.set_locale(locale);
        submit(&mut app, &mut jobs, "x", value("x"), Some(Gate::Finished));
        app.set_progress_phase(Some(40));
        let mut with = |line: &str| {
            app.pad.clear().unwrap();
            app.pad.insert_text(line).unwrap();
            let hint = app.below_input().map(|label| label.text().chars().count());
            (hint, largest_frame(&mut app))
        };
        let (none, without) = with("root");
        assert_eq!(none, None);
        let hints = each_argument().map(|(_, _, line)| with(&line));
        let (longest, (items, commands)) = hints.max_by_key(|(length, _)| *length).unwrap();
        let what = format!("{locale:?}: {longest:?} characters, {items} items");
        assert!(items <= most_items, "{what}");
        assert!(commands <= most_commands, "{what}: {commands} commands");
        assert!(commands - without.1 <= 32, "{what}: {commands} commands");
    }
}
