//! The panels in the calculator on the headless backend, by keys: opening, choosing
//! and closing them, and the line about the argument at the cursor.

use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_controls::{Label, TextEdit};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate};
use kosmo_sdk::kosmo_math_controls::{DisplaySettings, FUNCTIONS, PanelAction, SettingsLine};
use kosmo_sdk::kosmo_math_model::number_format::{Digits, NumberNotation};
use kosmo_sdk::kosmo_platform::{
    Capabilities as _, ClipboardPort as _, Clock as _, PlatformCaps, PlatformEvent,
    SurfacePort as _,
};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    Appearance, Catalog, ColorToken, Command, ContrastMode, FontSize, FontTier, KeyMapProfile,
    Locale, MenuItem, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OPEN_FUNCTIONS, OPEN_TEMPLATES,
    Runtime, Shell, Stamp, SurfaceId, Tokens, TreeBox,
};

use super::super::tests::{calculator, deliver, largest_frame, submit, value};
use crate::{
    CalcAuxSurfaces, Calculator, Jobs, LARGEST_PARTS, Operation, SURFACE_FORMAT, headless_backend,
    main_surface, resources, run_to_idle, step_aux_surfaces,
};

const CTRL: u16 = 0x01;
const SHIFT: u16 = 0x02;
const ALT: u16 = 0x04;

/// The calculator on the headless backend, whose surfaces get the focus from the
/// test, as the display server gives it to them.
pub(in crate::app) struct Window {
    pub(in crate::app) shell: Shell<Calculator<ControllableBackend>>,
    pub(in crate::app) backend: HeadlessBackend,
    pub(in crate::app) main: SurfaceId,
    aux: CalcAuxSurfaces,
    /// The surface that has the focus, and its stamp.
    focused: (SurfaceId, Stamp),
}

impl Window {
    fn new() -> Window {
        let (app, jobs) = calculator();
        Window::over(app, jobs)
    }

    pub(in crate::app) fn over(
        app: Calculator<ControllableBackend>,
        jobs: Jobs<ControllableBackend>,
    ) -> Window {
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

    pub(in crate::app) fn settle(&mut self) {
        let (shell, backend) = (&mut self.shell, &mut self.backend);
        run_to_idle(shell, backend, self.main, &mut self.aux).unwrap();
    }

    pub(in crate::app) fn app(&self) -> &Calculator<ControllableBackend> {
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
    pub(in crate::app) fn key(&mut self, meaning: KeyMeaning, mods: u16) {
        self.press(meaning, mods);
        self.settle();
        let aux = &self.aux;
        let popup = aux.panel_surface().or(aux.palette_surface());
        let on_top = popup.or(aux.popup_surface()).unwrap_or(self.main);
        if on_top != self.focused.0 {
            self.focus(on_top);
        }
    }

    /// Presses a key where the focus is, for the next round.
    fn press(&mut self, meaning: KeyMeaning, mods: u16) {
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
    }

    pub(in crate::app) fn named(&mut self, key: NamedKey) {
        self.key(KeyMeaning::Named(key), 0);
    }

    pub(in crate::app) fn typed(&mut self, text: &str) {
        text.chars().for_each(|c| self.key(KeyMeaning::Char(c), 0));
    }

    /// Presses `keys` so that they come in one round.
    fn together(&mut self, keys: impl IntoIterator<Item = KeyMeaning>) {
        keys.into_iter().for_each(|key| self.press(key, 0));
        self.settle();
    }

    /// The line and its cursor, as the record shows them.
    pub(in crate::app) fn line(&self) -> String {
        let record = self.app().record();
        let line = record.iter().find_map(|line| line.strip_prefix("input "));
        line.unwrap().to_owned()
    }

    /// The titles of the entries that match in the open panel.
    fn titles(&self) -> Vec<&str> {
        let panel = self.app().active_panel().unwrap().panel();
        panel.matches().map(|entry| entry.title()).collect()
    }

    pub(in crate::app) fn below(&self) -> Option<String> {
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
        window.together(operation.request().0.name().chars().map(KeyMeaning::Char));
        window.named(NamedKey::EXECUTE);
        assert_eq!(window.app().operation(), operation);
        assert_eq!(window.app().pad.line().state(), before);
        let (_, name) = operation.label();
        assert!(window.below().unwrap().contains(name), "{name}");
    }
    // Undoing leaves it alone, also the step with which another one came.
    let (mut app, mut jobs) = calculator();
    app.operation = Operation::DiffX;
    submit(&mut app, &mut jobs, "x^2", value("2*x"), None);
    deliver(&mut app, &mut jobs);
    app.operation = Operation::Eval;
    app.pad.clear().unwrap();
    let mut window = Window::over(app, jobs);
    window.named(NamedKey::DOWN);
    window.key(KeyMeaning::Named(NamedKey::EXECUTE), SHIFT);
    assert_eq!(window.app().operation(), Operation::DiffX);
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("factor");
    window.named(NamedKey::EXECUTE);
    window.key(KeyMeaning::Char('z'), CTRL);
    assert_eq!(window.app().operation(), Operation::FactorX);

    // One that it does not have does nothing, and the panel stays open.
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("simplify");
    window.named(NamedKey::EXECUTE);
    assert_eq!(window.app().operation(), Operation::FactorX);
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

/// The command palette leaves the entry selected, and the panel that it opens goes
/// back to the line.
#[test]
fn a_panel_that_the_command_palette_opens_over_a_selected_entry_goes_back_to_the_line() {
    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, "1", value("1"), None);
    deliver(&mut app, &mut jobs);
    let mut window = Window::over(app, jobs);
    window.named(NamedKey::DOWN);
    window.key(KeyMeaning::Char('p'), CTRL);
    assert!(window.app().selection.entry().is_some());
    let palette = window.app().active_palette().unwrap().open();
    let row = palette
        .matches()
        .iter()
        .position(|matched| matched.state.id == OPEN_TEMPLATES);
    for _ in 0..row.unwrap() {
        window.named(NamedKey::DOWN);
    }
    window.named(NamedKey::EXECUTE);
    assert!(window.app().active_panel().is_some());
    assert_eq!(window.app().selection.entry(), None);
    window.named(NamedKey::EXECUTE);
    window.typed("2");
    assert_eq!(window.line(), "1□(2/□) cursor 1.numerator.1");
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
            window.together(vec![KeyMeaning::Named(NamedKey::DOWN); row.unwrap()]);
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

/// The line can change between the key that opens a panel and the panel. When what is
/// chosen does not go in any more, the window says why, as for a key.
#[test]
fn what_the_line_rejects_after_all_leaves_it_alone_and_says_why() {
    let mut window = Window::new();
    window.key(KeyMeaning::Char('t'), CTRL);
    let full = "1".repeat(4096);
    window.shell.app_mut().pad.insert_text(&full).unwrap();
    let before = window.app().pad.line().state();
    let panel = window.app().active_panel().unwrap().panel();
    assert_eq!(panel.selected().unwrap().reason(), None);
    window.named(NamedKey::EXECUTE);
    assert!(window.app().active_panel().is_none());
    assert_eq!(window.app().pad.line().state(), before);
    assert_eq!(
        window.below().as_deref(),
        Some("The line would be too long")
    );
}

/// The panels are in the language of the calculator.
#[test]
fn a_panel_speaks_the_language_of_the_calculator() {
    let mut window = Window::new();
    window.shell.app_mut().set_locale(Locale::De);
    window.key(KeyMeaning::Char('t'), CTRL);
    assert_eq!(window.titles().first(), Some(&"Bruch"));
    window.named(NamedKey::CANCEL);
    window.key(KeyMeaning::Char('f'), CTRL);
    let panel = window.app().active_panel().unwrap().panel();
    let mut reasons = panel.matches().filter_map(|entry| entry.reason());
    assert!(reasons.any(|reason| reason == "Das läuft nur im Terminal"));
}

/// Only one of the panels, the palette and the menu is open at a time, also when
/// their keys come together, and a key that comes with that of a panel does not
/// lead the insertion away from the line.
#[test]
fn a_panel_opens_alone_and_over_the_line() {
    for (key, id) in [
        ('m', OPEN_CONTEXT_MENU),
        ('p', OPEN_COMMAND_PALETTE),
        ('f', OPEN_FUNCTIONS),
    ] {
        let mut window = Window::new();
        window.key(KeyMeaning::Char(key), CTRL);
        for asked in [OPEN_TEMPLATES, OPEN_CONTEXT_MENU, OPEN_COMMAND_PALETTE] {
            let command = Command {
                id: asked,
                text: None,
            };
            let app = window.shell.app_mut();
            let _ = Runtime::new().dispatch_command(app, &command, MonoTime::ZERO);
            assert_eq!(app.take_panel_open_request(), None, "{asked} over {id}");
            assert!(!app.take_menu_open_request(), "{asked} over {id}");
            assert!(!app.take_palette_open_request(), "{asked} over {id}");
        }

        let mut window = Window::new();
        window.press(KeyMeaning::Char(key), CTRL);
        window.key(KeyMeaning::Char('t'), CTRL);
        let aux = &window.aux;
        let open = [
            aux.panel_surface(),
            aux.palette_surface(),
            aux.popup_surface(),
        ];
        assert_eq!(open.iter().flatten().count(), 1, "{id}: {open:?}");
    }

    let (mut app, mut jobs) = calculator();
    submit(&mut app, &mut jobs, "1", value("1"), None);
    deliver(&mut app, &mut jobs);
    app.pad.clear().unwrap();
    let mut window = Window::over(app, jobs);
    window.press(KeyMeaning::Char('t'), CTRL);
    window.named(NamedKey::DOWN);
    assert!(window.app().active_panel().is_some());
    window.named(NamedKey::EXECUTE);
    assert_eq!(window.app().focused_history_entry(), None);
    window.typed("2");
    assert!(window.line().starts_with("2/"), "{}", window.line());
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
    // Nothing is left there to copy or to cut.
    assert!(!window.app().can_copy() && !window.app().can_cut());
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

    // What is still to be copied from the query or pasted into it goes with it.
    let surface = window.aux.panel_surface().unwrap();
    window.typed("s");
    let app = window.shell.app_mut();
    app.act_in_panel(PanelAction::Query(TextEdit::Copy), MonoTime::ZERO);
    app.act_in_panel(PanelAction::Query(TextEdit::Paste), MonoTime::ZERO);
    assert!(app.pending_clipboard_write.is_some() && app.pending_clipboard_paste.is_some());
    assert!(app.clear_lost_surface(surface));
    assert!(app.pending_clipboard_write.is_none() && app.pending_clipboard_paste.is_none());
    assert!(app.active_panel().is_none());
}

/// The characters that come together with the key that closes a panel go into the line.
/// Any other key is lost.
#[test]
fn a_character_that_comes_with_the_key_that_closes_a_panel_is_not_lost() {
    for (closes, expected) in [
        (NamedKey::EXECUTE, "12/□ cursor 0.numerator.2"),
        (NamedKey::CANCEL, "12 cursor 2"),
    ] {
        let mut window = Window::new();
        window.key(KeyMeaning::Char('t'), CTRL);
        window.press(KeyMeaning::Named(closes), 0);
        window.press(KeyMeaning::Char('1'), 0);
        window.press(KeyMeaning::Char('2'), 0);
        window.press(KeyMeaning::Named(NamedKey::DELETE), 0);
        window.settle();
        assert!(window.app().active_panel().is_none());
        assert_eq!(window.line(), expected, "{closes:?}");
    }
}

/// The driver forgets the surface of a panel in the step in which it learns that
/// the surface is gone, wherever the focus is.
#[test]
fn a_panel_goes_with_its_surface_and_with_the_window() {
    for (is_closed, is_main) in [(true, false), (false, false), (false, true)] {
        let mut window = Window::new();
        window.key(KeyMeaning::Char('t'), CTRL);
        let surface = window.aux.panel_surface().unwrap();
        let now = window.backend.now();
        let mut end = window
            .shell
            .run_round(&mut window.backend, Some(now))
            .unwrap();
        if is_closed {
            end.closed_surfaces.push(surface);
        } else {
            let lost = if is_main { window.main } else { surface };
            end.lost_surfaces.push((lost, Epoch::new(2)));
        }
        let (shell, backend) = (&mut window.shell, &mut window.backend);
        step_aux_surfaces(&mut window.aux, shell, backend, window.main, &end);
        let case = format!("closed: {is_closed}, the window: {is_main}");
        assert_eq!(window.aux.panel_surface(), None, "{case}");
        assert!(window.app().active_panel().is_none(), "{case}");
        let app = window.shell.app_mut();
        assert!(!app.take_panel_close_request(surface), "{case}");
    }
    // The calculator destroys the surface when it ends.
    let mut window = Window::new();
    window.key(KeyMeaning::Char('t'), CTRL);
    let surface = window.aux.panel_surface().unwrap();
    let (shell, backend) = (&mut window.shell, &mut window.backend);
    window.aux.destroy_all(shell, backend);
    assert_eq!(window.aux.panel_surface(), None);
    assert!(backend.destroy_surface(surface).is_err());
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
    // It is no error, and does not look like one.
    let label = Label::new(hint).first_line();
    let label = label.color(ColorToken::TextSecondary);
    assert_eq!(window.app().below_input(), Some(label));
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
    let expected = "root, Argument 2 (index): Eine reelle Nullstelle eines Polynoms, \
                    aufsteigend ab 0 gezählt";
    assert_eq!(hint, expected);

    window.shell.app_mut().set_locale(Locale::En);
    window.typed("1)");
    assert_eq!((window.below(), count(&window)), (None, without));

    // What is wrong with the line comes first too, until the line changes.
    let mut window = Window::new();
    window.typed("sin(!)");
    window.named(NamedKey::LEFT);
    assert!(window.below().unwrap().starts_with("sin, argument 1 (z): "));
    window.named(NamedKey::EXECUTE);
    assert_eq!(
        window.below().as_deref(),
        Some("This character cannot be read")
    );
    window.typed("x");
    assert!(window.below().unwrap().starts_with("sin, argument 1 (z): "));

    // So does the operation that was chosen in a panel.
    let mut window = Window::new();
    window.typed("sin(x");
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("fexpr");
    window.named(NamedKey::EXECUTE);
    let note = "Current operation: Show Condition";
    assert_eq!(window.below().as_deref(), Some(note));
    window.typed("+");
    assert!(window.below().unwrap().starts_with("sin, argument 1 (z): "));

    // Execute says what is wrong with the line in the place of this name.
    let mut window = Window::new();
    window.typed("1+!");
    window.key(KeyMeaning::Char('f'), CTRL);
    window.typed("factor");
    window.named(NamedKey::EXECUTE);
    let note = "Current operation: Factor in x";
    assert_eq!(window.below().as_deref(), Some(note));
    window.named(NamedKey::EXECUTE);
    let wrong = "This character cannot be read";
    assert_eq!(window.below().as_deref(), Some(wrong));
}

/// At the largest font size some entries are higher than the list. The calculator
/// tells the panel where the list is, so that `Down` goes through such an entry
/// before it selects the next one.
#[test]
fn the_keys_go_through_an_entry_that_is_higher_than_the_list() {
    for (tier, some_are_higher) in [(FontTier::Standard, false), (FontTier::Double, true)] {
        let mut window = Window::new();
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        window.shell.app_mut().set_appearance(appearance);
        window.settle();
        window.key(KeyMeaning::Char('f'), CTRL);
        let selected = |window: &Window| {
            let panel = window.app().active_panel().unwrap().panel();
            panel.selected().unwrap().title().to_owned()
        };
        let (mut stays, mut titles) = (0, vec![selected(&window)]);
        while titles.len() < 4 {
            window.named(NamedKey::DOWN);
            let now = selected(&window);
            if titles.last() == Some(&now) {
                stays += 1;
                assert!(stays < 40, "{now} has no end");
            } else {
                titles.push(now);
            }
        }
        assert_eq!(stays > 0, some_are_higher, "{tier:?}: {stays}");
        assert_eq!(titles, window.titles()[..4], "{tier:?}");
        // As many keys that come together lead there too.
        window.named(NamedKey::CANCEL);
        window.key(KeyMeaning::Char('f'), CTRL);
        for _ in 0..stays + titles.len() - 1 {
            window.press(KeyMeaning::Named(NamedKey::DOWN), 0);
        }
        window.settle();
        assert_eq!(titles.last(), Some(&selected(&window)), "{tier:?}");
    }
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
    // Each argument in English, and the longest texts in the other languages.
    let words = [
        (Locale::En, "", "argument"),
        (Locale::De, "", "Argument"),
        (Locale::QpsPloc, "[", "\u{e1}rg\u{fb}m\u{e9}\u{f1}t"),
    ];
    for tier in FontTier::ALL {
        let appearance = Appearance::new(ContrastMode::Standard, tier);
        let line_height = Tokens::for_appearance(appearance).line_height(FontSize::Body);
        for (locale, opens, word) in words {
            let is_asked = |(name, number, _): &(&str, usize, String)| {
                locale == Locale::En || matches!((*name, *number), ("croot", 1) | ("substitute", 2))
            };
            for (name, number, line) in each_argument().filter(is_asked) {
                let app = window.shell.app_mut();
                app.set_locale(locale);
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
                let least = format!("{opens}{name}, {word} {number}");
                assert!(shown.starts_with(&least), "{tier:?}: {shown} of {hint}");
            }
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
        // The longest line of the settings too.
        let catalog = Catalog::builtin(locale).unwrap();
        let widest = DisplaySettings::default().with_digits(Digits::MAX);
        let settings = [
            NumberNotation::Fraction,
            NumberNotation::Decimal,
            NumberNotation::Scientific,
            NumberNotation::Engineering,
        ]
        .map(|notation| widest.with_notation(notation));
        let length = |own: &DisplaySettings| {
            let line = SettingsLine::new(*own, &catalog);
            line.text().chars().count()
        };
        app.set_settings(settings.into_iter().max_by_key(length).unwrap());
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
