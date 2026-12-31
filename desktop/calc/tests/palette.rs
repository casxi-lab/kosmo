//! Calculator command palette tests: command-state and shortcut parity across
//! `command_states`, menus, and palette under Host and Device profiles,
//! inclusion and exclusion predicates, opener target capture and focus return,
//! disabled-entry refusal, the reasons of disabled commands and the languages of
//! all these texts, appearance command transitions, the pixels that a typed
//! key and a blink of the caret draw again, and unconditional layout and pixel
//! digest parity across the work-count scenarios with and without `call-probes`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers construct known valid calculator states"
)]

mod work_scripts;

use kosmo_calc::{
    BINDINGS, CLEAR_HISTORY, CLEAR_LINE, CalcProgressAnimation, Calculator, DELETE_ENTRY,
    DIGITS_06, DIGITS_10, DIGITS_12, DIGITS_30, HISTORY_ENTRY_BINDINGS, Jobs, NEXT_NOTATION,
    NEXT_OMISSION, NOTATION_DECIMAL, NOTATION_ENGINEERING, NOTATION_FRACTION, NOTATION_SCIENTIFIC,
    OP_DIFF, OP_EVAL, OP_EXPAND, OP_FACTOR, OP_FEXPR, OP_INEQ, OP_ROOTS, PREVIOUS_OMISSION,
    REUSE_INPUT, REUSE_RESULT, SCROLL_RESULT_DOWN, SCROLL_RESULT_LEFT, SCROLL_RESULT_PAGE_DOWN,
    SCROLL_RESULT_PAGE_UP, SCROLL_RESULT_RIGHT, SCROLL_RESULT_UP, SHOW_APPROXIMATE_ONLY,
    SHOW_EXACT_AND_APPROXIMATE, SHOW_LESS, SHOW_MORE, SHOW_POLAR, SURFACE_FORMAT, SURFACE_HEIGHT,
    SURFACE_WIDTH, SWITCH_OPERATION, USE_COMPLEX_DOMAIN, USE_DEGREES, USE_HEXADECIMAL,
    headless_backend, main_surface, resources, step_animated_round,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_controls::{
    CARET_BLINK_PERIOD_NS, CommandPalette, State as ControlState, TextEdit, TextInput,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Plan};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, MAX_LIVE_JOBS, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::{
    Clock as _, PixelSize, PlatformCaps, PlatformEvent, SurfacePort as _, WaitEnd,
};
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    App, Appearance, Binding, CANCEL_JOB, COPY, CUT, CYCLE_FONT_TIER, Catalog, Command, CommandId,
    CommandState, Context, ContrastMode, Control, CopyError, DEVICE_KEY_MAP, DISMISS_OVERLAY,
    DrawContext, EVALUATE_SELECTION, Effect, Event, FontSize, FontTier, HOST_KEY_MAP, Handling,
    Input, JobPort as _, Key, KeyMapProfile, Kind, LayoutTree, Locale, MENU_ACTIVATE, MENU_NEXT,
    MENU_OPEN_SUBMENU, MENU_PREV, MIME_TEXT_PLAIN, MenuExecError, MenuItem, MenuModel, MenuTarget,
    Message, MessageId, Node, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OPEN_FUNCTIONS,
    OPEN_TEMPLATES, OpenPalette, Out, PASTE, PaletteNavOutcome, Phase, REDO, RoundEnd, Runtime,
    SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Shell, SizeToken, Space, Stamp,
    SurfaceId, TOGGLE_HIGH_CONTRAST, TOKENS, TextModel, TextRunA11y, TimerLabel, UNDO, View,
    check_table, execute, shortcut_for_profile,
};

/// The commands that wait for a later kalyx.
const NOT_SUPPORTED: [CommandId; 6] = [
    SHOW_EXACT_AND_APPROXIMATE,
    SHOW_APPROXIMATE_ONLY,
    SHOW_POLAR,
    USE_DEGREES,
    USE_HEXADECIMAL,
    USE_COMPLEX_DOMAIN,
];

struct ZeroClock;
impl JobClock for ZeroClock {
    fn now(&mut self) -> u64 {
        0
    }
    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(ZeroClock)
    }
}

fn make_calc(
    plans: Vec<(usize, Plan)>,
) -> (
    Calculator<ControllableBackend>,
    Jobs<ControllableBackend>,
    Runtime<Calculator<ControllableBackend>>,
) {
    let mut backend = ControllableBackend::new();
    for (i, plan) in plans {
        backend.plan(i, plan);
    }
    let jobs = Jobs::new(JobLayer::new(backend, Box::new(ZeroClock))).unwrap();
    let mut calc = Calculator::new(jobs.session());
    let mut rt = Runtime::new();
    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp });
    rt.round(&mut calc, init).finish(&calc);
    (calc, jobs, rt)
}

fn key_ev(usage: u16, meaning: KeyMeaning, mods: ModSet, t: u64) -> Event {
    Event::Key {
        surface: SurfaceId::new(1),
        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
        event: KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning,
            mods,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(t),
            synthetic: false,
        },
    }
}

fn collect_menu_actions(model: &MenuModel) -> Vec<CommandState> {
    fn visit(items: &[MenuItem], out: &mut Vec<CommandState>) {
        for item in items {
            match item {
                MenuItem::Action(st) => out.push(st.clone()),
                MenuItem::Submenu { items, .. } => visit(items, out),
                MenuItem::Separator => {}
            }
        }
    }
    let mut out = Vec::new();
    visit(model.items(), &mut out);
    out
}

fn assert_palette_consistent_with_states_and_menus(
    calc: &Calculator<ControllableBackend>,
    profile: KeyMapProfile,
) {
    let states = calc.command_states(profile);
    let palette_cmds = calc.palette_commands(profile);
    let palette_model = calc.palette_model(profile);

    // Every palette entry matches the owning command_states entry and
    // shortcut_for_profile (app BINDINGS searched before profile key map).
    assert_eq!(palette_cmds.len(), 46);
    assert_eq!(palette_model.commands().len(), 46);
    for st in palette_model.commands() {
        let from_table = states
            .iter()
            .find(|c| c.id == st.id)
            .expect("palette entry must come from command_states");
        assert_eq!(st, from_table);
        // These two have their keys only at a selected entry.
        let keys = match st.id {
            REUSE_RESULT | DELETE_ENTRY => HISTORY_ENTRY_BINDINGS,
            _ => BINDINGS,
        };
        assert_eq!(
            st.shortcut,
            shortcut_for_profile(st.id, profile, keys),
            "shortcut mismatch for {} under {profile:?}",
            st.id
        );
    }

    // Every menu action shared with the palette has identical CommandState, and
    // appearance commands are never added to existing menus.
    for menu in [
        calc.menu_model(profile),
        calc.popup_menu_model(profile),
        calc.edit_menu_model(profile),
        calc.operation_menu_model(profile),
    ] {
        for action in collect_menu_actions(&menu) {
            assert_ne!(action.id, TOGGLE_HIGH_CONTRAST);
            assert_ne!(action.id, CYCLE_FONT_TIER);
            if let Some(pal) = palette_model.commands().iter().find(|c| c.id == action.id) {
                assert_eq!(pal, &action, "palette/menu drift for {}", action.id);
            }
        }
    }
}

#[test]
fn calculator_palette_matches_command_states_menus_and_shortcuts_across_profiles() {
    // Verify static conflict-free bindings with both Host and Device maps and
    // confirm calculator bindings never bind any shell command.
    for map in [HOST_KEY_MAP, DEVICE_KEY_MAP] {
        let mut combined = BINDINGS.to_vec();
        combined.extend_from_slice(map);
        assert_eq!(check_table(&combined), Ok(()));
    }
    assert!(BINDINGS.iter().all(|b| b.command.namespace() != "shell"));

    // Idle calculator with "1+2" entered: Evaluate/Undo/SwitchOperation/ClearLine/OpEval/OpDiff
    // enabled, Cancel/Redo disabled.
    let (mut calc, _jobs, mut rt) = make_calc(Vec::new());
    let mut inp = Input::new(MonoTime::from_nanos(10));
    inp.events.extend([
        key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
        key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, 11),
        key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, 12),
    ]);
    rt.round(&mut calc, inp).finish(&calc);

    let cat = Catalog::builtin(Locale::En).unwrap();
    let expected_hc_label = cat.format(MessageId::CmdToggleHighContrast, &[]).unwrap();
    let expected_font_label = cat.format(MessageId::CmdCycleFontTier, &[]).unwrap();
    assert_eq!(expected_hc_label, "Toggle High Contrast");
    assert_eq!(expected_font_label, "Next Font Size");

    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        assert_palette_consistent_with_states_and_menus(&calc, profile);
        let model = calc.palette_model(profile);
        let find = |id: CommandId| {
            model
                .commands()
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .unwrap()
        };

        let eval = find(EVALUATE_SELECTION);
        assert_eq!(
            (
                eval.label.as_str(),
                eval.enabled,
                eval.checked,
                eval.shortcut.as_deref()
            ),
            ("Evaluate", true, None, Some("Enter"))
        );

        let cancel = find(CANCEL_JOB);
        assert_eq!(
            (
                cancel.label.as_str(),
                cancel.enabled,
                cancel.checked,
                cancel.shortcut.as_deref()
            ),
            ("Cancel", false, None, Some("Esc"))
        );

        let undo = find(UNDO);
        let redo = find(REDO);
        let (want_undo_sc, want_redo_sc) = match profile {
            KeyMapProfile::Host => ("Ctrl+Z", "Ctrl+Y"),
            KeyMapProfile::Device => ("Alt+Z", "Alt+Y"),
        };
        assert_eq!(
            (
                undo.label.as_str(),
                undo.enabled,
                undo.checked,
                undo.shortcut.as_deref()
            ),
            ("Undo Edit", true, None, Some(want_undo_sc))
        );
        // Host second binding Ctrl+Shift+Z is never shown for Redo.
        assert_eq!(
            (
                redo.label.as_str(),
                redo.enabled,
                redo.checked,
                redo.shortcut.as_deref()
            ),
            ("Redo", false, None, Some(want_redo_sc))
        );
        assert_ne!(redo.shortcut.as_deref(), Some("Ctrl+Shift+Z"));

        // Switch Operation shortcut comes from desktop/calc BINDINGS in both profiles.
        let sw = find(SWITCH_OPERATION);
        assert_eq!(
            (
                sw.label.as_str(),
                sw.enabled,
                sw.checked,
                sw.shortcut.as_deref()
            ),
            ("Switch Operation", true, None, Some("Ctrl+D"))
        );

        // So do those of the moves in the result, which the menu leaves out.
        for (id, label, shortcut) in [
            (SCROLL_RESULT_UP, "Scroll Result Up", "Alt+Shift+Up"),
            (SCROLL_RESULT_DOWN, "Scroll Result Down", "Alt+Shift+Down"),
            (SCROLL_RESULT_PAGE_UP, "Scroll Result Page Up", "Alt+PageUp"),
            (
                SCROLL_RESULT_PAGE_DOWN,
                "Scroll Result Page Down",
                "Alt+PageDown",
            ),
            (SCROLL_RESULT_LEFT, "Scroll Result Left", "Alt+Shift+Left"),
            (
                SCROLL_RESULT_RIGHT,
                "Scroll Result Right",
                "Alt+Shift+Right",
            ),
            (NEXT_OMISSION, "Next Omission", "Alt+N"),
            (PREVIOUS_OMISSION, "Previous Omission", "Alt+B"),
            (SHOW_MORE, "Show More", "Alt+Enter"),
            (SHOW_LESS, "Show Less", "Alt+Shift+Enter"),
        ] {
            let scroll = find(id);
            assert_eq!(
                (
                    scroll.label.as_str(),
                    scroll.enabled,
                    scroll.checked,
                    scroll.shortcut.as_deref()
                ),
                (label, true, None, Some(shortcut))
            );
            let menu = collect_menu_actions(&calc.popup_menu_model(profile));
            assert!(menu.iter().all(|state| state.id != id));
        }

        let clear = find(CLEAR_LINE);
        assert_eq!(
            (
                clear.label.as_str(),
                clear.enabled,
                clear.checked,
                clear.shortcut
            ),
            ("Clear Line", true, None, None)
        );

        let op_eval = find(OP_EVAL);
        assert_eq!(
            (
                op_eval.label.as_str(),
                op_eval.enabled,
                op_eval.checked,
                op_eval.shortcut
            ),
            ("Evaluate", true, Some(true), None)
        );

        let op_diff = find(OP_DIFF);
        assert_eq!(
            (
                op_diff.label.as_str(),
                op_diff.enabled,
                op_diff.checked,
                op_diff.shortcut
            ),
            ("Differentiate x", true, Some(false), None)
        );

        for (id, label) in [
            (OP_ROOTS, "Find Roots in x"),
            (OP_FACTOR, "Factor in x"),
            (OP_EXPAND, "Expand in x"),
            (OP_FEXPR, "Show Condition"),
            (OP_INEQ, "Solve Inequality in x"),
        ] {
            let op = find(id);
            assert_eq!(
                (op.label.as_str(), op.enabled, op.checked, op.shortcut),
                (label, true, Some(false), None)
            );
        }

        let hc = find(TOGGLE_HIGH_CONTRAST);
        assert_eq!(
            (hc.label.as_str(), hc.enabled, hc.checked, hc.shortcut),
            ("Toggle High Contrast", true, Some(false), None)
        );

        let ft = find(CYCLE_FONT_TIER);
        assert_eq!(
            (ft.label.as_str(), ft.enabled, ft.checked, ft.shortcut),
            ("Next Font Size", true, None, None)
        );
    }

    // A running job enables Cancel and disables nothing: several jobs can run at
    // once, and the line can be edited meanwhile. A submission ends the undo
    // history, so there is nothing to undo or redo yet.
    let plan = Plan::new().request(RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(b"value\t1\t0\t0\t1\n".to_vec()),
        EchoedVersions::new(1, 0, 0),
    ));
    let (mut running_calc, mut running_jobs, mut running_rt) = make_calc(vec![(0, plan)]);
    let mut sub = Input::new(MonoTime::from_nanos(10));
    sub.events.extend([
        key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
        key_ev(
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
            11,
        ),
    ]);
    let mut round = running_rt.round(&mut running_calc, sub);
    let receipts = execute(&mut running_jobs, round.take_effects());
    round.finish(&running_calc);
    let mut rec = Input::new(MonoTime::from_nanos(20));
    rec.receipts = receipts;
    running_rt
        .round(&mut running_calc, rec)
        .finish(&running_calc);
    assert!(running_calc.has_running_job());
    assert_palette_consistent_with_states_and_menus(&running_calc, KeyMapProfile::Host);
    assert_palette_consistent_with_states_and_menus(&running_calc, KeyMapProfile::Device);
    for state in running_calc.palette_model(KeyMapProfile::Host).commands() {
        let reason = match state.id {
            UNDO => Some("Nothing to undo"),
            REDO => Some("Nothing to redo"),
            REUSE_RESULT | REUSE_INPUT | DELETE_ENTRY => Some("No entry is selected"),
            id if NOT_SUPPORTED.contains(&id) => Some("Not supported by this version of kalyx"),
            _ => None,
        };
        assert_eq!(state.reason.as_deref(), reason, "{}", state.id);
        assert_eq!(state.enabled, reason.is_none(), "{}", state.id);
    }
}

type Calc = Calculator<ControllableBackend>;

/// A state of the calculator that decides which commands can run.
#[derive(Clone, Copy, Debug)]
enum Case {
    /// Nothing was typed yet.
    Fresh,
    /// `1+2` was typed.
    Complete,
    /// `1+` was typed.
    Incomplete,
    /// `1+2` was typed and undone.
    Undone,
    /// The line is `1`, and the result of its job is shown.
    Result,
    /// The job of `1` runs, and `+2` was typed after it was submitted.
    Running,
    /// The same, and `+2` was undone.
    RunningUndone,
    /// The job of `1` runs and is being cancelled.
    Cancelling,
    /// `1` was submitted until no place was free.
    Full,
}

/// A calculator in the state `case`, with a clipboard that holds text. Its
/// operation is to differentiate when `id` selects the other one, so that the
/// selection changes something.
fn calculator_in(case: Case, id: CommandId) -> (Calc, Jobs<ControllableBackend>, Runtime<Calc>) {
    let plan = Plan::new().request(RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(b"value\t1\t0\t0\t1\n".to_vec()),
        EchoedVersions::new(1, 0, 0),
    ));
    let (mut calc, mut jobs, mut rt) = make_calc(vec![(0, plan)]);
    assert!(calc.sync_clipboard_offer(&[MIME_TEXT_PLAIN.to_owned()]));
    if id == OP_EVAL {
        run(&mut calc, &mut rt, OP_DIFF);
    }
    match case {
        Case::Fresh => {}
        Case::Complete => type_text(&mut calc, &mut rt, "1+2"),
        Case::Incomplete => type_text(&mut calc, &mut rt, "1+"),
        Case::Undone => {
            type_text(&mut calc, &mut rt, "1+2");
            run(&mut calc, &mut rt, UNDO);
        }
        Case::Cancelling | Case::Full => {
            type_text(&mut calc, &mut rt, "1");
            let commands = match case {
                Case::Full => vec![EVALUATE_SELECTION; MAX_LIVE_JOBS],
                _ => vec![EVALUATE_SELECTION, CANCEL_JOB],
            };
            for command in commands {
                let effects = run(&mut calc, &mut rt, command);
                let mut input = Input::new(MonoTime::from_nanos(20));
                input.receipts = execute(&mut jobs, effects);
                rt.round(&mut calc, input).finish(&calc);
            }
        }
        Case::Result | Case::Running | Case::RunningUndone => {
            type_text(&mut calc, &mut rt, "1");
            let effects = run(&mut calc, &mut rt, EVALUATE_SELECTION);
            let mut input = Input::new(MonoTime::from_nanos(20));
            input.receipts = execute(&mut jobs, effects);
            if matches!(case, Case::Result) {
                assert_eq!(jobs.take_reports(&mut input.reports), 0);
            }
            rt.round(&mut calc, input).finish(&calc);
            if matches!(case, Case::Running | Case::RunningUndone) {
                type_text(&mut calc, &mut rt, "+2");
            }
            if matches!(case, Case::RunningUndone) {
                run(&mut calc, &mut rt, UNDO);
            }
        }
    }
    (calc, jobs, rt)
}

/// Types `text` in one round.
fn type_text(calc: &mut Calc, rt: &mut Runtime<Calc>, text: &str) {
    let mut input = Input::new(MonoTime::from_nanos(20));
    for c in text.chars() {
        input
            .events
            .push(key_ev(0x1e, KeyMeaning::Char(c), ModSet::EMPTY, 20));
    }
    rt.round(calc, input).finish(calc);
}

/// Gives the calculator the command `id`, and returns its effects.
fn run(
    calc: &mut Calc,
    rt: &mut Runtime<Calc>,
    id: CommandId,
) -> Vec<Effect<Jobs<ControllableBackend>>> {
    rt.dispatch_command(calc, &Command { id, text: None }, MonoTime::from_nanos(20))
        .expect("a command of the calculator")
}

/// Presses the key of the command `id` on a host. A command without one is
/// given to the calculator as [`run`] does.
fn press(
    calc: &mut Calc,
    rt: &mut Runtime<Calc>,
    id: CommandId,
) -> Vec<Effect<Jobs<ControllableBackend>>> {
    let ctrl = |usage, c| (usage, KeyMeaning::Char(c), ModSet::from_bits(0x01));
    let (usage, meaning, mods) = match id {
        EVALUATE_SELECTION => (0x28, KeyMeaning::Named(NamedKey::EXECUTE), ModSet::EMPTY),
        CANCEL_JOB => (0x29, KeyMeaning::Named(NamedKey::CANCEL), ModSet::EMPTY),
        UNDO => ctrl(0x1d, 'z'),
        REDO => ctrl(0x1c, 'y'),
        COPY => ctrl(0x06, 'c'),
        CUT => ctrl(0x1b, 'x'),
        PASTE => ctrl(0x19, 'v'),
        OPEN_CONTEXT_MENU => ctrl(0x10, 'm'),
        SWITCH_OPERATION => ctrl(0x07, 'd'),
        NEXT_NOTATION => ctrl(0x08, 'e'),
        OPEN_TEMPLATES => ctrl(0x17, 't'),
        OPEN_FUNCTIONS => ctrl(0x09, 'f'),
        _ => {
            let without = [
                CLEAR_LINE,
                OP_EVAL,
                OP_DIFF,
                OP_ROOTS,
                OP_FACTOR,
                OP_EXPAND,
                OP_FEXPR,
                OP_INEQ,
                NOTATION_SCIENTIFIC,
            ];
            assert!(without.contains(&id), "no key is known for {id}");
            return run(calc, rt, id);
        }
    };
    let mut input = Input::new(MonoTime::from_nanos(30));
    input.events.push(key_ev(usage, meaning, mods, 30));
    let mut round = rt.round(calc, input);
    let effects = round.take_effects();
    let handled = format!(" handled {id} by app");
    let output = round.finish(calc);
    let lines = output.record.lines();
    assert!(
        lines.iter().any(|line| line.ends_with(&handled)),
        "the key of {id}: {lines:?}"
    );
    effects
}

/// Whether anything comes of `give`, which gives the calculator a command: an
/// effect, a change of what the calculator shows, or a request to its driver.
fn takes(
    calc: &mut Calc,
    rt: &mut Runtime<Calc>,
    give: impl FnOnce(&mut Calc, &mut Runtime<Calc>) -> Vec<Effect<Jobs<ControllableBackend>>>,
) -> bool {
    let before = calc.record();
    let effects = give(calc, rt);
    let opens = calc.take_menu_open_request()
        || calc.take_dialog_open_request()
        || calc.take_panel_open_request().is_some();
    let writes = calc.take_clipboard_write_request().is_some();
    let reads = calc
        .take_clipboard_paste_request()
        .is_some_and(|request| calc.prepare_clipboard_read(request).is_ok());
    !effects.is_empty() || calc.record() != before || opens || writes || reads
}

/// The lists in which the user chooses a command.
#[derive(Clone, Copy, Debug)]
enum List {
    Menu,
    /// The submenus of the menu, which select the operation and how results are shown.
    Submenu,
    Palette,
}

/// Opens `list` and moves to its entry for `id`, or returns `false` when it has
/// none. The entries of the submenus are none of the menu.
fn select(calc: &mut Calc, rt: &mut Runtime<Calc>, list: List, id: CommandId) -> bool {
    let main = SurfaceId::new(1);
    let popup = SurfaceId::new(2);
    let (effective_gen, _) = rt.effective_gen(main).expect("surface focus tracked");
    let target = MenuTarget::new(main, None, effective_gen);
    let place = |items: &[MenuItem]| {
        let mut entries = items.iter().filter(|item| !item.is_separator());
        entries.position(|item| matches!(item, MenuItem::Action(state) if state.id == id))
    };
    let steps = match list {
        List::Menu => {
            calc.attach_context_menu(popup, target, KeyMapProfile::Host);
            place(calc.active_menu().unwrap().open().model().items())
        }
        List::Submenu => {
            calc.attach_context_menu(popup, target, KeyMapProfile::Host);
            let model = calc.active_menu().unwrap().open().model().clone();
            let entries = model.items().iter().filter(|item| !item.is_separator());
            let submenus = entries.enumerate().filter_map(|(above, item)| match item {
                MenuItem::Submenu { items, .. } => Some((above, place(items))),
                _ => None,
            });
            let submenus: Vec<_> = submenus.collect();
            assert_eq!(submenus.len(), 2);
            let holds_it = submenus.iter().find(|(_, steps)| steps.is_some());
            let (above, steps) = *holds_it.unwrap_or(&submenus[0]);
            for _ in 0..above {
                run(calc, rt, MENU_NEXT);
            }
            run(calc, rt, MENU_OPEN_SUBMENU);
            steps
        }
        List::Palette => {
            calc.attach_command_palette(popup, target, KeyMapProfile::Host);
            let matches = calc.active_palette().unwrap().open().matches();
            matches.iter().position(|matched| matched.state.id == id)
        }
    };
    for _ in 0..steps.unwrap_or(0) {
        run(calc, rt, MENU_NEXT);
    }
    steps.is_some()
}

#[test]
fn a_disabled_command_says_why_in_both_lists_and_does_not_run_there_or_by_key() {
    let incomplete = "The line is incomplete or invalid";
    for (case, id, reason) in [
        (Case::Fresh, EVALUATE_SELECTION, "The line is empty"),
        (Case::Incomplete, EVALUATE_SELECTION, incomplete),
        (
            Case::Full,
            EVALUATE_SELECTION,
            "Too many calculations at once",
        ),
        (Case::Fresh, CANCEL_JOB, "No calculation is running"),
        (
            Case::Cancelling,
            CANCEL_JOB,
            "The calculation is being cancelled",
        ),
        (Case::Fresh, UNDO, "Nothing to undo"),
        (Case::Fresh, REDO, "Nothing to redo"),
        (Case::Complete, REDO, "Nothing to redo"),
        (Case::Running, REDO, "Nothing to redo"),
        (Case::RunningUndone, UNDO, "Nothing to undo"),
        (Case::Fresh, CLEAR_LINE, "The line is empty"),
    ] {
        for list in [List::Menu, List::Palette] {
            let (mut calc, _jobs, mut rt) = calculator_in(case, id);
            assert!(select(&mut calc, &mut rt, list, id), "{list:?}: {id}");
            let selected = match list {
                List::Menu | List::Submenu => calc.active_menu().unwrap().open().selected_state(),
                List::Palette => calc.active_palette().unwrap().open().selected_state(),
            };
            let selected = selected.unwrap();
            assert_eq!(selected.id, id, "{list:?}");
            assert!(!selected.enabled, "{list:?}: {id}");
            assert_eq!(selected.reason.as_deref(), Some(reason), "{list:?}: {id}");

            // Choosing it is refused, and the list stays open.
            let chosen = takes(&mut calc, &mut rt, |calc, rt| run(calc, rt, MENU_ACTIVATE));
            assert!(!chosen, "{list:?}: {id}");
            let refused = match list {
                List::Menu | List::Submenu => {
                    (calc.last_menu_error(), calc.active_menu().is_some())
                }
                List::Palette => (calc.last_palette_error(), calc.active_palette().is_some()),
            };
            assert_eq!(refused, (Some(MenuExecError::Disabled(id)), true));
        }

        // The key of Execute goes to the first hole of an incomplete line, where
        // the cursor stands here already.
        let (mut calc, _jobs, mut rt) = calculator_in(case, id);
        let taken = takes(&mut calc, &mut rt, |calc, rt| press(calc, rt, id));
        assert!(!taken, "{case:?}: {id}");
    }
}

#[test]
fn a_command_runs_by_key_and_from_each_list_exactly_when_the_lists_show_it_enabled() {
    const COMMANDS: [CommandId; 21] = [
        EVALUATE_SELECTION,
        CANCEL_JOB,
        UNDO,
        REDO,
        COPY,
        CUT,
        PASTE,
        OPEN_CONTEXT_MENU,
        SWITCH_OPERATION,
        CLEAR_LINE,
        OPEN_TEMPLATES,
        OPEN_FUNCTIONS,
        OP_EVAL,
        OP_DIFF,
        OP_ROOTS,
        OP_FACTOR,
        OP_EXPAND,
        OP_FEXPR,
        OP_INEQ,
        NEXT_NOTATION,
        NOTATION_SCIENTIFIC,
    ];
    // What a calculator can do in every state.
    let always = [
        PASTE,
        OPEN_CONTEXT_MENU,
        SWITCH_OPERATION,
        OPEN_TEMPLATES,
        OPEN_FUNCTIONS,
        OP_EVAL,
        OP_DIFF,
        OP_ROOTS,
        OP_FACTOR,
        OP_EXPAND,
        OP_FEXPR,
        OP_INEQ,
        NEXT_NOTATION,
        NOTATION_SCIENTIFIC,
    ];
    let cases: [(Case, &[CommandId]); 9] = [
        (Case::Fresh, &[]),
        (
            Case::Complete,
            &[EVALUATE_SELECTION, UNDO, COPY, CUT, CLEAR_LINE],
        ),
        (Case::Incomplete, &[UNDO, COPY, CUT, CLEAR_LINE]),
        (Case::Undone, &[REDO]),
        // A submission ends the undo history, and Cut would take the result,
        // which is read-only.
        (Case::Result, &[EVALUATE_SELECTION, COPY, CLEAR_LINE]),
        // One running job blocks nothing: the line that was edited after its
        // submission can do what it can do without a job.
        (
            Case::Running,
            &[EVALUATE_SELECTION, CANCEL_JOB, UNDO, COPY, CUT, CLEAR_LINE],
        ),
        (
            Case::RunningUndone,
            &[EVALUATE_SELECTION, CANCEL_JOB, REDO, COPY, CUT, CLEAR_LINE],
        ),
        (
            Case::Cancelling,
            &[EVALUATE_SELECTION, COPY, CUT, CLEAR_LINE],
        ),
        (Case::Full, &[CANCEL_JOB, COPY, CUT, CLEAR_LINE]),
    ];
    for (case, more) in cases {
        let running = matches!(
            case,
            Case::Running | Case::RunningUndone | Case::Cancelling | Case::Full
        );
        for id in COMMANDS {
            let enabled = more.contains(&id) || always.contains(&id);
            let (mut calc, _jobs, mut rt) = calculator_in(case, id);
            assert_eq!(calc.has_running_job(), running, "{case:?}");
            let states = calc.command_states(KeyMapProfile::Host);
            let state = states.iter().find(|state| state.id == id).unwrap();
            assert_eq!(state.enabled, enabled, "{case:?}: {id}");
            let says_why = !enabled && !matches!(id, COPY | CUT | PASTE);
            assert_eq!(state.reason.is_some(), says_why, "{case:?}: {id}");

            // Every menu and the palette show the same state.
            let menus = [
                calc.menu_model(KeyMapProfile::Host),
                calc.popup_menu_model(KeyMapProfile::Host),
                calc.clipboard_menu_model(KeyMapProfile::Host),
                calc.edit_menu_model(KeyMapProfile::Host),
                calc.operation_menu_model(KeyMapProfile::Host),
            ];
            let shown: Vec<CommandState> = menus
                .iter()
                .flat_map(collect_menu_actions)
                .chain(calc.palette_commands(KeyMapProfile::Host))
                .filter(|shown| shown.id == id)
                .collect();
            assert!(!shown.is_empty(), "{case:?}: {id}");
            assert!(shown.iter().all(|shown| shown == state), "{shown:?}");
            for item in menus.iter().flat_map(MenuModel::items) {
                if let MenuItem::Submenu { enabled, .. } = item {
                    assert!(*enabled, "{case:?}: {item:?}");
                }
            }

            // The command does something exactly when they show it enabled. What a copy
            // would have is known only then, so one with a hole is refused then too.
            let taken = takes(&mut calc, &mut rt, |calc, rt| press(calc, rt, id));
            let has_hole = matches!((case, id), (Case::Incomplete, COPY | CUT));
            assert_eq!(taken, enabled && !has_hole, "{case:?}: {id}");
            let refused = calc.last_copy_error() == Some(CopyError::HasHole);
            assert_eq!(refused, has_hole, "{case:?}: {id}");
            let selects = matches!(
                id,
                OP_EVAL
                    | OP_DIFF
                    | OP_ROOTS
                    | OP_FACTOR
                    | OP_EXPAND
                    | OP_FEXPR
                    | OP_INEQ
                    | NEXT_NOTATION
                    | NOTATION_SCIENTIFIC
            );
            for list in [List::Menu, List::Submenu, List::Palette] {
                let (mut calc, _jobs, mut rt) = calculator_in(case, id);
                let listed = select(&mut calc, &mut rt, list, id);
                // Each lists the same commands in every state. The menu has the
                // operations and the settings in its submenus.
                let absent = match list {
                    List::Menu => {
                        selects
                            || matches!(
                                id,
                                COPY | CUT | PASTE | OPEN_CONTEXT_MENU | SWITCH_OPERATION
                            )
                    }
                    List::Submenu => !selects,
                    List::Palette => matches!(id, COPY | CUT | PASTE | OPEN_CONTEXT_MENU),
                };
                assert_eq!(listed, !absent, "{case:?}: {id} in {list:?}");
                if listed {
                    let taken = takes(&mut calc, &mut rt, |calc, rt| run(calc, rt, MENU_ACTIVATE));
                    assert_eq!(taken, enabled, "{case:?}: {id} in {list:?}");
                }
            }
        }
    }
}

#[test]
fn every_name_title_and_reason_comes_from_the_message_catalog() {
    fn add_state(texts: &mut Vec<String>, state: &CommandState) {
        texts.push(state.label.clone());
        texts.extend(state.reason.clone());
    }

    fn add_menu(texts: &mut Vec<String>, menu: &MenuModel) {
        texts.push(menu.title().to_owned());
        for item in menu.items() {
            if let MenuItem::Submenu { label, .. } = item {
                texts.push(label.clone());
            }
        }
        for state in collect_menu_actions(menu) {
            add_state(texts, &state);
        }
    }

    // The pseudo-locale puts each text of the catalog in brackets, so a text
    // without them is written in the source.
    for case in [
        Case::Fresh,
        Case::Incomplete,
        Case::Result,
        Case::Running,
        Case::Cancelling,
        Case::Full,
    ] {
        let (mut calc, _jobs, _rt) = calculator_in(case, OP_DIFF);
        calc.set_locale(Locale::QpsPloc);
        for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
            let mut texts = Vec::new();
            for state in calc.command_states(profile) {
                add_state(&mut texts, &state);
            }
            for menu in [
                calc.menu_model(profile),
                calc.popup_menu_model(profile),
                calc.clipboard_menu_model(profile),
                calc.edit_menu_model(profile),
                calc.operation_menu_model(profile),
            ] {
                add_menu(&mut texts, &menu);
            }
            if matches!(case, Case::Result | Case::Running) {
                let entry = calc.scratchpad().latest().unwrap();
                add_menu(&mut texts, &calc.history_entry_menu_model(entry, profile));
            }
            let palette = calc.palette_model(profile);
            texts.push(palette.title().to_owned());
            for state in palette.commands() {
                add_state(&mut texts, state);
            }
            for text in texts {
                assert!(
                    text.starts_with('[') && text.ends_with(']'),
                    "{case:?}: {text:?}"
                );
            }
        }
    }

    let (mut calc, _jobs, _rt) = calculator_in(Case::Fresh, OP_DIFF);
    calc.set_locale(Locale::De);
    let menu = calc.popup_menu_model(KeyMapProfile::Host);
    let clear = collect_menu_actions(&menu)
        .into_iter()
        .find(|state| state.id == CLEAR_LINE)
        .unwrap();
    assert_eq!(menu.title(), "Rechner");
    assert_eq!(clear.label, "Zeile leeren");
    assert_eq!(clear.reason.as_deref(), Some("Die Zeile ist leer"));
}

#[test]
fn calculator_palette_inclusion_exclusion_tie_break_target_dispatch_and_appearance_commands() {
    let (mut calc, _jobs, mut rt) = make_calc(Vec::new());
    let surface = SurfaceId::new(1);
    let opener = rt.tree().root().unwrap();
    let (eff_gen, focused) = rt.effective_gen(surface).expect("surface focus tracked");
    assert!(focused);
    let target = MenuTarget::new(surface, Some(opener), eff_gen);

    // Empty query lists exact 46 commands in CommandId Ord order, those that remove
    // something behind the others, and excludes meta-commands and every shell
    // command.
    let model = calc.palette_model(KeyMapProfile::Host);
    let empty_ids: Vec<CommandId> = model.filter("").into_iter().map(|m| m.state.id).collect();
    let mut expected = vec![
        EVALUATE_SELECTION,
        CANCEL_JOB,
        UNDO,
        REDO,
        SWITCH_OPERATION,
        OPEN_TEMPLATES,
        OPEN_FUNCTIONS,
        REUSE_RESULT,
        REUSE_INPUT,
        OP_EVAL,
        OP_DIFF,
        OP_ROOTS,
        OP_FACTOR,
        OP_EXPAND,
        OP_FEXPR,
        OP_INEQ,
        SCROLL_RESULT_UP,
        SCROLL_RESULT_DOWN,
        SCROLL_RESULT_PAGE_UP,
        SCROLL_RESULT_PAGE_DOWN,
        SCROLL_RESULT_LEFT,
        SCROLL_RESULT_RIGHT,
        NEXT_OMISSION,
        PREVIOUS_OMISSION,
        SHOW_MORE,
        SHOW_LESS,
        NOTATION_FRACTION,
        NOTATION_DECIMAL,
        NOTATION_SCIENTIFIC,
        NOTATION_ENGINEERING,
        NEXT_NOTATION,
        DIGITS_06,
        DIGITS_10,
        DIGITS_12,
        DIGITS_30,
        TOGGLE_HIGH_CONTRAST,
        CYCLE_FONT_TIER,
    ];
    expected.extend(NOT_SUPPORTED);
    expected.sort();
    let removing = [CLEAR_HISTORY, CLEAR_LINE, DELETE_ENTRY];
    expected.extend(removing);
    assert_eq!(empty_ids, expected);
    // So they are among the commands that match a query.
    for query in ["c", "cl", "e", "l", "li", "de", "y"] {
        let found = model.filter(query);
        let removes = found.iter().map(|found| removing.contains(&found.state.id));
        let removes: Vec<bool> = removes.collect();
        assert!(!removes[0] && *removes.last().unwrap(), "{query}");
        assert!(removes.is_sorted(), "{query}");
    }
    assert_eq!(model.filter("clear")[0].state.id, CLEAR_LINE);
    for forbidden in [
        OPEN_COMMAND_PALETTE,
        OPEN_CONTEXT_MENU,
        SCROLL_UP,
        SCROLL_DOWN,
        SCROLL_PAGE_UP,
        SCROLL_PAGE_DOWN,
        CommandId::new("shell", "SwitchApp", false),
        CommandId::new("shell", "SwitchAppCalc", false),
        CommandId::new("shell", "SwitchAppNotes", false),
        CommandId::new("shell", "StopActiveApp", false),
        CommandId::new("shell", "OpenAboutDialog", false),
    ] {
        assert!(!empty_ids.contains(&forbidden), "unexpected {forbidden}");
    }
    assert!(empty_ids.iter().all(|id| id.namespace() != "shell"));

    // Query "eval" orders calc.OpEval before kosmo.EvaluateSelection.
    let eval_matches = model.filter("eval");
    assert_eq!(eval_matches[0].state.id, OP_EVAL);
    assert_eq!(eval_matches[1].state.id, EVALUATE_SELECTION);
    assert_eq!(eval_matches[0].score, eval_matches[1].score);

    // Empty line -> ClearLine is listed but disabled and refuses execution.
    let mut open_empty = OpenPalette::open(model, target);
    open_empty.set_query("clear line");
    assert_eq!(open_empty.matches().len(), 1);
    assert_eq!(open_empty.matches()[0].state.id, CLEAR_LINE);
    assert!(!open_empty.matches()[0].state.enabled);
    assert_eq!(
        open_empty.execute_selected(surface, eff_gen),
        Err(MenuExecError::Disabled(CLEAR_LINE))
    );
    assert!(!open_empty.is_closed());
    assert_eq!(
        open_empty.handle_nav(DISMISS_OVERLAY),
        PaletteNavOutcome::Dismissed(target)
    );
    assert!(open_empty.is_closed());

    // Enter "7", open palette from opener, execute Undo -> dispatches once and
    // returns opener target; line returns to empty.
    let mut type_7 = Input::new(MonoTime::from_nanos(10));
    type_7
        .events
        .push(key_ev(0x24, KeyMeaning::Char('7'), ModSet::EMPTY, 10));
    rt.round(&mut calc, type_7).finish(&calc);
    assert!(!calc.scratchpad().line().items().is_empty());

    let mut open_undo = OpenPalette::open(calc.palette_model(KeyMapProfile::Host), target);
    open_undo.set_query("undo");
    assert_eq!(
        open_undo.handle_nav(MENU_ACTIVATE),
        PaletteNavOutcome::Activate(0)
    );
    let (cmd_id, returned_target) = open_undo.execute_selected(surface, eff_gen).unwrap();
    assert_eq!(cmd_id, UNDO);
    assert_eq!(returned_target, target);
    assert!(open_undo.is_closed());
    assert!(
        rt.dispatch_command(
            &mut calc,
            &Command {
                id: cmd_id,
                text: None,
            },
            MonoTime::from_nanos(20),
        )
        .is_some()
    );
    assert!(
        calc.scratchpad().line().items().is_empty(),
        "dispatching UNDO through App::command + App::update must clear '7'"
    );

    // End-to-end appearance commands through OpenPalette -> App::command ->
    // App::update -> Shell::run_round repainting with updated Tokens.
    let mut backend = headless_backend().expect("headless backend");
    let main_id = backend
        .create_surface(main_surface().expect("main surface request"))
        .expect("create main surface");
    let jobs = Jobs::new(JobLayer::new(
        ControllableBackend::new(),
        Box::new(ZeroClock),
    ))
    .unwrap();
    let mut shell = Shell::new(Calculator::new(jobs.session()), jobs);

    // Initial round renders Standard appearance; idle round emits zero frames.
    let first_end = shell.run_round(&mut backend, None).unwrap();
    assert_eq!(first_end.output.frames.len(), 1);
    let std_list = first_end.output.frames[0].1.clone();
    let idle_end = shell.run_round(&mut backend, None).unwrap();
    assert!(idle_end.output.frames.is_empty());

    assert_eq!(shell.app().appearance(), Appearance::STANDARD);
    assert_eq!(
        <Calculator<ControllableBackend> as App>::appearance(shell.app()),
        Appearance::STANDARD
    );

    let main_target = MenuTarget::new(main_id, Some(opener), eff_gen);
    let mut hc_palette =
        OpenPalette::open(shell.app().palette_model(KeyMapProfile::Host), main_target);
    hc_palette.set_query("contrast");
    let (hc_cmd, _) = hc_palette.execute_selected(main_id, eff_gen).unwrap();
    assert_eq!(hc_cmd, TOGGLE_HIGH_CONTRAST);
    assert!(shell.dispatch_command(
        &Command {
            id: hc_cmd,
            text: None,
        },
        MonoTime::from_nanos(30),
    ));
    assert_eq!(
        <Calculator<ControllableBackend> as App>::appearance(shell.app()),
        Appearance::new(ContrastMode::HighContrast, FontTier::Standard)
    );
    let hc_entry = shell
        .app()
        .palette_model(KeyMapProfile::Host)
        .commands()
        .iter()
        .find(|c| c.id == TOGGLE_HIGH_CONTRAST)
        .cloned()
        .unwrap();
    assert_eq!(hc_entry.checked, Some(true));
    assert_palette_consistent_with_states_and_menus(shell.app(), KeyMapProfile::Host);

    let hc_end = shell.run_round(&mut backend, None).unwrap();
    assert_eq!(
        hc_end.output.frames.len(),
        1,
        "HighContrast switch must repaint the calculator surface"
    );
    let mut prev_list = hc_end.output.frames[0].1.clone();
    assert_ne!(prev_list, std_list);

    for (step, expected_tier) in [
        FontTier::Large,
        FontTier::ExtraLarge,
        FontTier::Double,
        FontTier::Standard,
    ]
    .into_iter()
    .enumerate()
    {
        let mut tier_palette =
            OpenPalette::open(shell.app().palette_model(KeyMapProfile::Host), main_target);
        tier_palette.set_query("font");
        let (ft_cmd, _) = tier_palette.execute_selected(main_id, eff_gen).unwrap();
        assert_eq!(ft_cmd, CYCLE_FONT_TIER);
        assert!(shell.dispatch_command(
            &Command {
                id: ft_cmd,
                text: None,
            },
            MonoTime::from_nanos(40 + step as u64),
        ));
        assert_eq!(
            <Calculator<ControllableBackend> as App>::appearance(shell.app()).font_tier,
            expected_tier
        );
        let tier_end = shell.run_round(&mut backend, None).unwrap();
        assert_eq!(
            tier_end.output.frames.len(),
            1,
            "FontTier switch to {expected_tier:?} must repaint the calculator surface"
        );
        let next_list = tier_end.output.frames[0].1.clone();
        assert_ne!(next_list, prev_list);
        prev_list = next_list;
    }

    // End-to-end job-submitting command through Shell::dispatch_command:
    // executing EVALUATE_SELECTION submits exact 1 job to the execution port,
    // queues its receipt, pairs cleanly with the pending entry, and completes.
    let mut job_backend = headless_backend().expect("headless backend");
    let job_main = job_backend
        .create_surface(main_surface().expect("main surface request"))
        .expect("create main surface");
    let mut ctrl = ControllableBackend::new();
    ctrl.plan(
        0,
        Plan::new().request(RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(b"value\t3\t0\t0\t3\n".to_vec()),
            EchoedVersions::new(3, 0, 0),
        )),
    );
    let job_port = Jobs::new(JobLayer::new(ctrl, Box::new(ZeroClock))).unwrap();
    let mut job_calc = Calculator::new(job_port.session());
    let mut seed_rt = Runtime::new();
    let mut focus_in = Input::new(MonoTime::ZERO);
    focus_in.events.push(Event::FocusIn {
        surface: SurfaceId::new(1),
        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
    });
    seed_rt.round(&mut job_calc, focus_in).finish(&job_calc);
    let mut seed = Input::new(MonoTime::from_nanos(10));
    seed.events.extend([
        key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
        key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, 11),
        key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, 12),
    ]);
    seed_rt.round(&mut job_calc, seed).finish(&job_calc);
    assert_eq!(job_calc.scratchpad().line().items().len(), 3);

    let mut job_shell = Shell::new(job_calc, job_port);
    job_shell.run_round(&mut job_backend, None).unwrap();
    let eval_target = MenuTarget::new(job_main, Some(opener), eff_gen);
    let mut eval_palette = OpenPalette::open(
        job_shell.app().palette_model(KeyMapProfile::Host),
        eval_target,
    );
    eval_palette.set_query("evaluate");
    let eval_idx = eval_palette
        .matches()
        .iter()
        .position(|m| m.state.id == EVALUATE_SELECTION)
        .expect("Evaluate listed");
    for _ in 0..eval_idx {
        eval_palette.handle_nav(MENU_NEXT);
    }
    let (eval_cmd, _) = eval_palette.execute_selected(job_main, eff_gen).unwrap();
    assert_eq!(eval_cmd, EVALUATE_SELECTION);
    assert!(job_shell.dispatch_command(
        &Command {
            id: eval_cmd,
            text: None,
        },
        MonoTime::from_nanos(50),
    ));
    assert_eq!(job_shell.next_deadline(), Some(MonoTime::from_nanos(50)));

    // Round delivers the queued Accepted receipt and immediate terminal report.
    let mut saw_accepted = false;
    let mut saw_value = false;
    for _ in 0..3 {
        let end = job_shell.run_round(&mut job_backend, None).unwrap();
        if end
            .output
            .record
            .lines()
            .iter()
            .any(|l| l.contains("receipt accepted"))
        {
            saw_accepted = true;
        }
        if job_shell
            .app()
            .record()
            .iter()
            .any(|l| l.contains("=> value (source 3, settings 0): 3"))
        {
            saw_value = true;
        }
        if saw_accepted && saw_value && !job_shell.app().has_running_job() {
            break;
        }
    }
    assert!(
        saw_accepted && saw_value,
        "Shell::dispatch_command(EVALUATE_SELECTION) must submit exact 1 job, pair receipt, and deliver value 3; saw_accepted={saw_accepted} saw_value={saw_value} record={:?}",
        job_shell.app().record()
    );
    assert!(!job_shell.app().has_running_job());
    assert_eq!(job_shell.app().scratchpad().history().len(), 1);
}

#[test]
fn palette_query_local_undo_does_not_mutate_calculator_scratchpad() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum HostMsg {
        QueryEdit(TextEdit),
        AppCommand(CommandId),
    }

    #[derive(Clone)]
    enum HostControl {
        Palette(CommandPalette),
        Query(TextInput),
    }

    impl Control<PaletteHostApp> for HostControl {
        type State = ControlState;

        fn kind(&self) -> Kind {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::kind(c),
                HostControl::Query(c) => Control::<PaletteHostApp>::kind(c),
            }
        }

        fn bindings(&self) -> &'static [Binding] {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::bindings(c),
                HostControl::Query(c) => Control::<PaletteHostApp>::bindings(c),
            }
        }

        fn accepts_text_input(&self) -> bool {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::accepts_text_input(c),
                HostControl::Query(c) => Control::<PaletteHostApp>::accepts_text_input(c),
            }
        }

        fn handle(
            &self,
            phase: Phase,
            command: &Command,
            cx: &mut Context<'_, PaletteHostApp, ControlState>,
        ) -> Handling {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::handle(c, phase, command, cx),
                HostControl::Query(c) => c.handle_with(phase, command, cx, HostMsg::QueryEdit),
            }
        }

        fn receives_focused_notifications(&self) -> bool {
            match self {
                HostControl::Palette(c) => {
                    Control::<PaletteHostApp>::receives_focused_notifications(c)
                }
                HostControl::Query(c) => {
                    Control::<PaletteHostApp>::receives_focused_notifications(c)
                }
            }
        }

        fn focus(&self, holds: bool, cx: &mut Context<'_, PaletteHostApp, ControlState>) {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::focus(c, holds, cx),
                HostControl::Query(c) => Control::<PaletteHostApp>::focus(c, holds, cx),
            }
        }

        fn timer(&self, label: TimerLabel, cx: &mut Context<'_, PaletteHostApp, ControlState>) {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::timer(c, label, cx),
                HostControl::Query(c) => Control::<PaletteHostApp>::timer(c, label, cx),
            }
        }

        fn layout(&self, state: &ControlState) -> Node<'_> {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::layout(c, state),
                HostControl::Query(c) => Control::<PaletteHostApp>::layout(c, state),
            }
        }

        fn isolates_background_commands(&self) -> bool {
            match self {
                HostControl::Palette(c) => {
                    Control::<PaletteHostApp>::isolates_background_commands(c)
                }
                HostControl::Query(c) => Control::<PaletteHostApp>::isolates_background_commands(c),
            }
        }

        fn accessibility(
            &self,
            state: &ControlState,
            node: &mut kosmo_sdk::kosmo_platform::accesskit::Node,
        ) {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::accessibility(c, state, node),
                HostControl::Query(c) => Control::<PaletteHostApp>::accessibility(c, state, node),
            }
        }

        fn accessibility_text_run(&self, state: &ControlState) -> Option<TextRunA11y> {
            match self {
                HostControl::Palette(c) => {
                    Control::<PaletteHostApp>::accessibility_text_run(c, state)
                }
                HostControl::Query(c) => {
                    Control::<PaletteHostApp>::accessibility_text_run(c, state)
                }
            }
        }

        fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
            match self {
                HostControl::Palette(c) => Control::<PaletteHostApp>::draw(c, cx),
                HostControl::Query(c) => Control::<PaletteHostApp>::draw(c, cx),
            }
        }
    }

    struct PaletteHostApp {
        calc: Calculator<ControllableBackend>,
        calc_rt: Runtime<Calculator<ControllableBackend>>,
        query: TextModel,
        open: OpenPalette,
        leaked_commands: Vec<CommandId>,
        nav_commands: Vec<CommandId>,
    }

    impl App for PaletteHostApp {
        type Message = HostMsg;
        type Control = HostControl;
        type Port = Jobs<ControllableBackend>;

        fn bindings(&self) -> &'static [Binding] {
            BINDINGS
        }

        fn command(&self, command: &Command) -> Option<HostMsg> {
            Some(HostMsg::AppCommand(command.id))
        }

        fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
            match message {
                Message::Own(HostMsg::QueryEdit(edit)) => {
                    let _ = edit.apply(&mut self.query, out.time());
                    self.open.set_query(self.query.text().as_ref());
                }
                Message::Own(HostMsg::AppCommand(id)) => {
                    if matches!(id, MENU_PREV | MENU_NEXT | MENU_ACTIVATE | DISMISS_OVERLAY) {
                        self.nav_commands.push(id);
                    } else {
                        self.leaked_commands.push(id);
                        let _ = self.calc_rt.dispatch_command(
                            &mut self.calc,
                            &Command { id, text: None },
                            out.time(),
                        );
                    }
                }
                _ => {}
            }
        }

        fn view(&self) -> View<HostControl> {
            let query = View::new(
                Key::new(0),
                HostControl::Query(TextInput::from_model("Query", &self.query).focused(true)),
            )
            .focused();
            View::new(
                Key::new(0),
                HostControl::Palette(CommandPalette::new("Command Palette")),
            )
            .child(query)
            .region()
        }
    }

    for (profile, undo_mod) in [
        (KeyMapProfile::Host, ModSet::from_bits(0x01)),
        (KeyMapProfile::Device, ModSet::from_bits(0x04)),
    ] {
        let (mut calc, _jobs, mut calc_rt) = make_calc(Vec::new());
        let mut inp = Input::new(MonoTime::from_nanos(10));
        inp.events.extend([
            key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
            key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, 20),
            key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, 30),
        ]);
        calc_rt.round(&mut calc, inp).finish(&calc);

        let line_before = calc.scratchpad().line().items().to_vec();
        let can_undo_before = calc.scratchpad().can_undo();
        let can_redo_before = calc.scratchpad().can_redo();
        let op_before = calc.operation();
        assert!(can_undo_before);
        assert!(!can_redo_before);

        let surface = SurfaceId::new(1);
        let opener = calc_rt.tree().root().unwrap();
        let (eff_gen, _) = calc_rt.effective_gen(surface).expect("focus tracked");
        let target = MenuTarget::new(surface, Some(opener), eff_gen);
        let open = OpenPalette::open(calc.palette_model(profile), target);

        let mut host = PaletteHostApp {
            calc,
            calc_rt,
            query: TextModel::new(),
            open,
            leaked_commands: Vec::new(),
            nav_commands: Vec::new(),
        };
        let mut rt = Runtime::new();
        rt.set_keymap_profile(profile);
        let mut init = Input::new(MonoTime::ZERO);
        init.events.push(Event::FocusIn {
            surface,
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
        });
        let init_out = rt.round(&mut host, init).finish(&host);
        // Initial-round FocusIn + forwarded receives_focused_notifications arms blink!
        assert!(init_out.next_deadline.is_some());

        // Multi-key batch in ONE round: 'e','v','a','l',Backspace -> "eva" via App::update.
        let mut batch = Input::new(MonoTime::from_nanos(100_000_000));
        batch.events.extend([
            key_ev(0x08, KeyMeaning::Char('e'), ModSet::EMPTY, 100_000_000),
            key_ev(0x19, KeyMeaning::Char('v'), ModSet::EMPTY, 100_000_000),
            key_ev(0x04, KeyMeaning::Char('a'), ModSet::EMPTY, 100_000_000),
            key_ev(0x0f, KeyMeaning::Char('l'), ModSet::EMPTY, 100_000_000),
            key_ev(
                0x2a,
                KeyMeaning::Named(NamedKey::DELETE),
                ModSet::EMPTY,
                100_000_000,
            ),
        ]);
        rt.round(&mut host, batch).finish(&host);
        assert_eq!(host.query.text().as_ref(), "eva");
        assert_eq!(host.open.query(), "eva");

        // Follow with Left, Right, 'l' (starts new group), Undo, Redo (+ Ctrl+Shift+Z on Host).
        let mut more = Input::new(MonoTime::from_nanos(200_000_000));
        more.events.extend([
            key_ev(
                0x50,
                KeyMeaning::Named(NamedKey::LEFT),
                ModSet::EMPTY,
                200_000_000,
            ),
            key_ev(
                0x4f,
                KeyMeaning::Named(NamedKey::RIGHT),
                ModSet::EMPTY,
                200_000_000,
            ),
            key_ev(0x0f, KeyMeaning::Char('l'), ModSet::EMPTY, 200_000_000),
            key_ev(0x1d, KeyMeaning::Char('z'), undo_mod, 200_000_000),
            key_ev(0x1c, KeyMeaning::Char('y'), undo_mod, 200_000_000),
        ]);
        if profile == KeyMapProfile::Host {
            more.events.extend([
                key_ev(0x1d, KeyMeaning::Char('z'), undo_mod, 200_000_000),
                key_ev(
                    0x1d,
                    KeyMeaning::Char('Z'),
                    ModSet::from_bits(0x03),
                    200_000_000,
                ),
            ]);
        }
        rt.round(&mut host, more).finish(&host);
        assert_eq!(host.query.text().as_ref(), "eval");
        assert_eq!(host.open.matches().len(), 2);

        // Background Ctrl+D must stay isolated while palette is open.
        let mut bg = Input::new(MonoTime::from_nanos(980_000_000));
        bg.events.push(key_ev(
            0x07,
            KeyMeaning::Char('d'),
            ModSet::from_bits(0x01),
            980_000_000,
        ));
        rt.round(&mut host, bg).finish(&host);
        assert!(
            host.leaked_commands.is_empty(),
            "profile {profile:?}: leaked commands into Calculator: {:?}",
            host.leaked_commands
        );

        // Calculator Scratchpad undo/redo flags, line, and operation stay untouched.
        assert_eq!(
            host.calc.scratchpad().line().items(),
            line_before.as_slice()
        );
        assert_eq!(host.calc.scratchpad().can_undo(), can_undo_before);
        assert_eq!(host.calc.scratchpad().can_redo(), can_redo_before);
        assert_eq!(host.calc.operation(), op_before);

        // Closing the palette discards its query model cleanly.
        host.open.close();
        drop(host.query);
        assert!(host.open.is_closed());
        assert_eq!(
            host.calc.scratchpad().line().items(),
            line_before.as_slice()
        );
        assert_eq!(host.calc.scratchpad().can_undo(), can_undo_before);
        assert_eq!(host.calc.scratchpad().can_redo(), can_redo_before);
    }
}

/// The left, top, right and bottom edge of a rectangle of whole pixels.
type Edges = [u32; 4];

/// The calculator on the headless backend, driven as `kosmo calc` drives it.
struct Driven {
    shell: Shell<Calculator<ControllableBackend>>,
    backend: HeadlessBackend,
    progress: CalcProgressAnimation,
    main: SurfaceId,
}

impl Driven {
    fn new() -> Driven {
        let output = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).unwrap();
        // The palette's window is translucent.
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let main = backend.create_surface(main_surface().unwrap()).unwrap();
        let layer = JobLayer::new(ControllableBackend::new(), Box::new(ZeroClock));
        let jobs = Jobs::new(layer).unwrap();
        Driven {
            shell: Shell::new(Calculator::new(jobs.session()), jobs),
            backend,
            progress: CalcProgressAnimation::new(),
            main,
        }
    }

    /// Runs rounds up to one that finds nothing to do, and returns their
    /// ends.
    fn settle(&mut self) -> Vec<RoundEnd> {
        let mut ends = Vec::new();
        loop {
            let deadline = self.shell.next_deadline();
            let end = step_animated_round(
                &mut self.shell,
                &mut self.backend,
                self.main,
                deadline,
                &mut self.progress,
            )
            .unwrap();
            let idle = end.wait == WaitEnd::Idle
                && end.output.frames.is_empty()
                && !self.shell.has_receipts();
            ends.push(end);
            if idle {
                return ends;
            }
            assert!(ends.len() < 16, "the calculator does not become idle");
        }
    }

    /// Presses the key with `usage` in the main window, and settles.
    fn press(&mut self, usage: u16, meaning: char, mods: ModSet) -> Vec<RoundEnd> {
        let (stamp, holds) = self.shell.runtime().focus(self.main).unwrap();
        assert!(holds);
        let event = KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning: KeyMeaning::Char(meaning),
            mods,
            action: KeyAction::Press,
            time: self.backend.now(),
            synthetic: false,
        };
        self.backend
            .inject(PlatformEvent::Key {
                surface: self.main,
                stamp,
                event,
            })
            .unwrap();
        self.settle()
    }

    /// The layout tree of `surface` and the index of its only box of `kind`.
    fn only(&self, surface: SurfaceId, kind: &str) -> (&LayoutTree, usize) {
        let tree = self.shell.runtime().layout(surface).unwrap();
        let mut found = (0..tree.boxes().len()).filter(|&at| tree.boxes()[at].kind.name() == kind);
        let index = found.next().unwrap();
        assert_eq!(found.next(), None);
        (tree, index)
    }
}

/// Where the top-left corner of the box `index` lies on its surface.
fn corner(tree: &LayoutTree, mut index: usize) -> (Fx, Fx) {
    let boxes = tree.boxes();
    let (mut x, mut y) = (0, 0);
    loop {
        x += boxes[index].position.x.units();
        y += boxes[index].position.y.units();
        let Some(parent) = boxes[index].parent else {
            return (Fx::from_units(x), Fx::from_units(y));
        };
        x -= boxes[parent].scroll.x.units();
        y -= boxes[parent].scroll.y.units();
        index = parent;
    }
}

/// The pixels that a rectangle touches.
fn touched((x, y): (Fx, Fx), width: Fx, height: Fx) -> Edges {
    let first = |start: Fx| u32::try_from(start.units().div_euclid(64)).unwrap();
    let end = |start: Fx, length: Fx| {
        u32::try_from((start.units() + length.units() + 63).div_euclid(64)).unwrap()
    };
    [first(x), first(y), end(x, width), end(y, height)]
}

fn area([left, top, right, bottom]: Edges) -> u32 {
    (right - left) * (bottom - top)
}

/// The number of pixels that the frames of `ends` draw. All of them are
/// frames of `surface` and draw nothing outside `bounds`.
fn drawn_inside(ends: &[RoundEnd], surface: SurfaceId, bounds: Edges) -> u32 {
    let [left, top, right, bottom] = bounds;
    let mut pixels = 0;
    for (drawn, _, damage) in ends.iter().flat_map(|end| &end.output.frames) {
        assert_eq!(*drawn, surface);
        for rect in damage.rects() {
            assert!(
                left <= rect.x()
                    && top <= rect.y()
                    && rect.x() + rect.width() <= right
                    && rect.y() + rect.height() <= bottom,
                "{rect:?} reaches out of {bounds:?}"
            );
            pixels += rect.width() * rect.height();
        }
    }
    pixels
}

#[test]
fn a_key_in_the_input_line_draws_no_more_than_the_line() {
    let mut calc = Driven::new();
    calc.settle();
    let line = |calc: &Driven| {
        let (tree, index) = calc.only(calc.main, "formula");
        let size = tree.boxes()[index].size;
        touched(corner(tree, index), size.width(), size.height())
    };

    for (usage, digit) in [(0x1e, '1'), (0x1f, '2')] {
        let before = line(&calc);
        let ends = calc.press(usage, digit, ModSet::EMPTY);
        let after = line(&calc);
        // The line keeps its height, so nothing below it moves. The first
        // digit takes the place of the box of the empty line, and the second
        // makes the line wider.
        let [left, top, right, bottom] = before;
        assert_eq!([left, top, bottom], [after[0], after[1], after[3]]);
        let both = [left, top, right.max(after[2]), bottom];

        let pixels = drawn_inside(&ends, calc.main, both);
        assert!(pixels > 0);
        assert!(pixels <= area(both));
    }
}

#[test]
fn a_blink_of_the_caret_in_the_palette_draws_no_more_than_the_caret() {
    let mut calc = Driven::new();
    calc.settle();
    calc.press(0x13, 'p', ModSet::from_bits(0x01));
    let palette = calc.shell.app().active_palette().unwrap().surface();
    let (stamp, _) = calc.shell.runtime().focus(calc.main).unwrap();
    calc.backend
        .inject(PlatformEvent::FocusIn {
            surface: palette,
            stamp: Stamp::new(stamp.epoch, FocusGen::new(stamp.generation.get() + 1)),
        })
        .unwrap();
    calc.settle();

    // The caret stands before the placeholder of the empty query.
    let caret = {
        let (tree, index) = calc.only(palette, "text-input");
        let text = tree.boxes()[index].text.as_ref().unwrap();
        assert_eq!(text.selection_x, Some((Fx::ZERO, Fx::ZERO)));
        let (x, y) = corner(tree, index);
        let pad = TOKENS.space(Space::S);
        let height = TOKENS
            .line_height(FontSize::Body)
            .unwrap()
            .max(text.paragraph.height());
        touched(
            (x.checked_add(pad).unwrap(), y.checked_add(pad).unwrap()),
            TOKENS.size(SizeToken::FocusRingWidth),
            height,
        )
    };
    let [left, top, right, bottom] = caret;
    let grown = [left - 1, top - 1, right + 1, bottom + 1];

    // It goes, and it comes back.
    for _ in 0..2 {
        let next = calc
            .backend
            .now()
            .saturating_add_nanos(CARET_BLINK_PERIOD_NS);
        calc.backend.advance_to(next).unwrap();
        let ends = calc.settle();

        let frames: usize = ends.iter().map(|end| end.output.frames.len()).sum();
        assert_eq!(frames, 1);
        let pixels = drawn_inside(&ends, palette, grown);
        assert!(pixels > 0);
        assert!(pixels <= area(grown));

        let layouts: Vec<&String> = ends
            .iter()
            .flat_map(|end| end.output.record.lines())
            .filter(|line| line.starts_with("layout surface "))
            .collect();
        for surface in [calc.main, palette] {
            let start = format!("layout surface {} ", surface.get());
            assert!(layouts.iter().any(|line| line.starts_with(&start)));
        }
        for line in layouts {
            assert!(line.ends_with(" laid 0 texts 0"), "{line}");
        }
    }
}

/// Expected combined layout-tree and presented-frame RGBA pixel SHA-256 digests
/// across the 14 work-count runs (all 8 scenarios at 480x200 plus scenarios
/// 1-4, 6, and 7 at 2400x1080).
///
/// This test runs unconditionally in both default (`desktop`) and `call-probes`
/// (`desktop_call-probes`) passes, proving by transitivity that enabling
/// `call-probes` leaves layouts, damage rectangles, and rendered pixels
/// byte-for-byte identical. Update entries only after an intentional layout or
/// rendering change whose diff has been reviewed.
const WORK_SCENARIO_DIGESTS: &[(usize, (u32, u32), &str)] = &[
    (
        1,
        (480, 200),
        "4c952d73563f97508a4a097e5373313848fe08c8f59a7b3cc3dcc7deec54bbd2",
    ),
    (
        2,
        (480, 200),
        "1f2252f0368975dde4cae471bd65f75f90cbe248c1dc08d2a02ee8ff5b4ad5ab",
    ),
    (
        3,
        (480, 200),
        "bac82c0808995699e6c85baefc04ae3c947104aab22eb5b497270282eb79a3b9",
    ),
    (
        4,
        (480, 200),
        "3e08e9acef5f40067e339ccc44a709b10d9632bfe616a96987fe32e040ffe7ef",
    ),
    (
        5,
        (480, 200),
        "782377d77945afc7744147b587450eee904121e0e94a6c117c22027ce28cce43",
    ),
    (
        6,
        (480, 200),
        "1b901ae673120801efb611596e39c9851c69ccb5232dc079b753ea9ac11f9e7e",
    ),
    (
        7,
        (480, 200),
        "cbeeb11c39c4979238996375469e898028fb89ea68f4f07fb884dd0adaec75d0",
    ),
    (
        8,
        (480, 200),
        "3e079a5c60621f27d1bce84373413e42ac3b9c37b154c449be03690b8f1f1d08",
    ),
    (
        1,
        (2400, 1080),
        "e5c60f9b9cb4be3a66de85b4675c6c0a394db1c950543c59781eec2756976e82",
    ),
    (
        2,
        (2400, 1080),
        "6f3af00efed76bccee30c59b9534e74f19353fadfdc0218db9c9f76ca662ff1a",
    ),
    (
        3,
        (2400, 1080),
        "13d9baf01fa4ef032ba400763736ec336f319f46d25dde1679ad316cb773c60e",
    ),
    (
        4,
        (2400, 1080),
        "3147f52eef0eb147adac803cbe90b0cd985880b3b90f0cc17c5aadb0fe03bc20",
    ),
    (
        6,
        (2400, 1080),
        "3d67739c00bdbfd69a054e1f57da6ba4a61003cafb579681c382d5e75e2b8d0a",
    ),
    (
        7,
        (2400, 1080),
        "afdede3303404a0f7b89c75260dccda8651391913b33884aa10f7c926fe2bbb2",
    ),
];

#[test]
fn work_scenarios_layout_and_pixels_match_across_call_probes_toggle() {
    let mut actuals = Vec::with_capacity(WORK_SCENARIO_DIGESTS.len());
    let mut mismatched = false;
    for &(number, size, expected) in WORK_SCENARIO_DIGESTS {
        let scenario = work_scripts::scenario_by_number(number).expect("valid scenario number");
        let actual = work_scripts::scenario_layout_and_pixel_digest(scenario, size)
            .unwrap_or_else(|err| panic!("scenario {number} {}x{} failed: {err}", size.0, size.1));
        if actual != expected {
            mismatched = true;
        }
        actuals.push((number, size, expected, actual));
    }
    if mismatched {
        let mut table = String::from(
            "work scenario layout+pixel digests differed; paste updated table only after reviewing diff:\n\
             const WORK_SCENARIO_DIGESTS: &[(usize, (u32, u32), &str)] = &[\n",
        );
        for (number, (w, h), expected, actual) in &actuals {
            let mark = if actual == expected {
                ""
            } else {
                " // CHANGED"
            };
            table.push_str(&format!(
                "    ({number}, ({w}, {h}), \"{actual}\"),{mark}\n"
            ));
        }
        table.push_str("];\n");
        panic!("{table}");
    }
}
