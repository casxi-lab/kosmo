//! Command-state menu snapshots, disabled-item visibility, reasons and
//! non-execution, target/effective-generation invalidation, modal focus traps,
//! and capability-gated system-dialog authorization tests.

#![allow(
    clippy::expect_used,
    reason = "integration test helpers construct known valid menu models"
)]

mod support;

use std::fs;
use std::path::PathBuf;

use kosmo_platform::{PixelSize, PlatformError, SurfacePort, SurfaceRequest, SurfaceRole};
use kosmo_types::{
    DamageRect, Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    NamedKey, PixelFormat, Point, Rect, Size,
};
use kosmo_ui::{
    App, Binding, CANCEL_JOB, Command, CommandId, CommandState, Control, DISMISS_OVERLAY,
    DrawContext, EVALUATE_SELECTION, EffectiveGen, Event, FocusError, FocusManager, FocusNode,
    FocusTree, Input, JobPort, Key, KeyMapProfile, Kind, LayoutBox, LayoutResult, MENU_ACTIVATE,
    MENU_CLOSE_SUBMENU, MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, MenuExecError, MenuItem,
    MenuModel, MenuModelError, MenuNavOutcome, MenuPath, MenuTarget, Mods, NavDirection,
    OPEN_CONTEXT_MENU, OPEN_FUNCTIONS, OPEN_TEMPLATES, OpenMenu, Out, PageId, REDO, RegionGen,
    RegionId, Runtime, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, ScopeId,
    ScopeWrap, Stamp, SurfaceError, SurfaceId, SurfaceManager, Trigger, UNDO, View,
};

const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/command-states");

const CALC_SWITCH_OPERATION: CommandId = CommandId::new("calc", "SwitchOperation", false);
const CALC_OP_EVAL: CommandId = CommandId::new("calc", "OpEval", false);
const CALC_OP_DIFF: CommandId = CommandId::new("calc", "OpDiff", false);
const CALC_OP_ROOTS: CommandId = CommandId::new("calc", "OpRoots", false);
const CALC_OP_FACTOR: CommandId = CommandId::new("calc", "OpFactor", false);
const CALC_OP_EXPAND: CommandId = CommandId::new("calc", "OpExpand", false);
const CALC_OP_FEXPR: CommandId = CommandId::new("calc", "OpFexpr", false);
const CALC_OP_INEQ: CommandId = CommandId::new("calc", "OpIneq", false);
const CALC_NOTATION_FRACTION: CommandId = CommandId::new("calc", "NotationFraction", false);
const CALC_NOTATION_DECIMAL: CommandId = CommandId::new("calc", "NotationDecimal", false);
const CALC_NOTATION_SCIENTIFIC: CommandId = CommandId::new("calc", "NotationScientific", false);
const CALC_NOTATION_ENGINEERING: CommandId = CommandId::new("calc", "NotationEngineering", false);
const CALC_NEXT_NOTATION: CommandId = CommandId::new("calc", "NextNotation", false);
const CALC_DIGITS_06: CommandId = CommandId::new("calc", "Digits06", false);
const CALC_DIGITS_10: CommandId = CommandId::new("calc", "Digits10", false);
const CALC_DIGITS_12: CommandId = CommandId::new("calc", "Digits12", false);
const CALC_DIGITS_30: CommandId = CommandId::new("calc", "Digits30", false);
const CALC_SHOW_EXACT_AND_APPROXIMATE: CommandId =
    CommandId::new("calc", "ShowExactAndApproximate", false);
const CALC_SHOW_APPROXIMATE_ONLY: CommandId = CommandId::new("calc", "ShowApproximateOnly", false);
const CALC_SHOW_POLAR: CommandId = CommandId::new("calc", "ShowPolar", false);
const CALC_USE_DEGREES: CommandId = CommandId::new("calc", "UseDegrees", false);
const CALC_USE_HEXADECIMAL: CommandId = CommandId::new("calc", "UseHexadecimal", false);
const CALC_USE_COMPLEX_DOMAIN: CommandId = CommandId::new("calc", "UseComplexDomain", false);
const CALC_CLEAR_LINE: CommandId = CommandId::new("calc", "ClearLine", false);
const CALC_REUSE_INPUT: CommandId = CommandId::new("calc", "ReuseInput", false);
const CALC_REUSE_RESULT: CommandId = CommandId::new("calc", "ReuseResult", false);
const CALC_DELETE_ENTRY: CommandId = CommandId::new("calc", "DeleteEntry", false);
const CALC_CLEAR_HISTORY: CommandId = CommandId::new("calc", "ClearHistory", false);

const SHELL_SWITCH_APP: CommandId = CommandId::new("shell", "SwitchApp", false);
const SHELL_SWITCH_APP_CALC: CommandId = CommandId::new("shell", "SwitchAppCalc", false);
const SHELL_SWITCH_APP_NOTES: CommandId = CommandId::new("shell", "SwitchAppNotes", false);
const SHELL_STOP_ACTIVE_APP: CommandId = CommandId::new("shell", "StopActiveApp", false);
const SHELL_OPEN_ABOUT: CommandId = CommandId::new("shell", "OpenAboutDialog", false);

const CALC_EXTRA: &[Binding] = &[
    Binding {
        trigger: Trigger::Char('d'),
        mods: Mods::CTRL,
        command: CALC_SWITCH_OPERATION,
    },
    Binding {
        trigger: Trigger::Char('e'),
        mods: Mods::CTRL,
        command: CALC_NEXT_NOTATION,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::SHIFT,
        command: CALC_REUSE_INPUT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DELETE),
        mods: Mods::CTRL.union(Mods::SHIFT),
        command: CALC_CLEAR_HISTORY,
    },
];

/// The keys of an entry of the history.
const CALC_ENTRY: &[Binding] = &[
    Binding {
        trigger: Trigger::Named(NamedKey::EXECUTE),
        mods: Mods::NONE,
        command: CALC_REUSE_RESULT,
    },
    Binding {
        trigger: Trigger::Named(NamedKey::DELETE),
        mods: Mods::NONE,
        command: CALC_DELETE_ENTRY,
    },
];

fn act(
    id: CommandId,
    label: &str,
    enabled: bool,
    prof: KeyMapProfile,
    extra: &[Binding],
) -> MenuItem {
    MenuItem::action(
        CommandState::new(id, label)
            .enabled(enabled)
            .with_profile_shortcut(prof, extra),
    )
}

fn blocked(id: CommandId, label: &str, reason: &str, prof: KeyMapProfile) -> MenuItem {
    MenuItem::action(
        CommandState::new(id, label)
            .disabled_because(reason)
            .with_profile_shortcut(prof, CALC_EXTRA),
    )
}

fn plain(id: CommandId, label: &str, enabled: bool) -> MenuItem {
    MenuItem::action(CommandState::new(id, label).enabled(enabled))
}

fn chk(id: CommandId, label: &str, checked: bool) -> MenuItem {
    MenuItem::action(CommandState::new(id, label).checked(checked))
}

/// The submenu with the notation of numbers and their digits, as on a new calculator,
/// and with what this kalyx does not support.
fn calc_display_submenu(p: KeyMapProfile) -> MenuItem {
    let later = |id, label| blocked(id, label, "Not supported by this version of kalyx", p);
    let items = vec![
        chk(CALC_NOTATION_FRACTION, "Fraction Notation", true),
        chk(CALC_NOTATION_DECIMAL, "Decimal Notation", false),
        chk(CALC_NOTATION_SCIENTIFIC, "Scientific Notation", false),
        chk(CALC_NOTATION_ENGINEERING, "Engineering Notation", false),
        act(CALC_NEXT_NOTATION, "Next Notation", true, p, CALC_EXTRA),
        MenuItem::Separator,
        chk(CALC_DIGITS_06, "6 Digits", false),
        chk(CALC_DIGITS_10, "10 Digits", true),
        chk(CALC_DIGITS_12, "12 Digits", false),
        chk(CALC_DIGITS_30, "30 Digits", false),
        MenuItem::Separator,
        later(
            CALC_SHOW_EXACT_AND_APPROXIMATE,
            "Show Exact and Approximate",
        ),
        later(CALC_SHOW_APPROXIMATE_ONLY, "Show Approximate Only"),
        later(CALC_SHOW_POLAR, "Show Polar Form"),
        later(CALC_USE_DEGREES, "Use Degrees"),
        later(CALC_USE_HEXADECIMAL, "Use Hexadecimal"),
        later(CALC_USE_COMPLEX_DOMAIN, "Use Complex Domain"),
    ];
    MenuItem::submenu("Display", true, items)
}

fn calc_idle_menu(p: KeyMapProfile) -> MenuModel {
    MenuModel::new(
        "Calculator",
        vec![
            act(EVALUATE_SELECTION, "Evaluate", true, p, CALC_EXTRA),
            blocked(CANCEL_JOB, "Cancel", "No calculation is running", p),
            act(UNDO, "Undo Edit", true, p, CALC_EXTRA),
            blocked(REDO, "Redo", "Nothing to redo", p),
            act(OPEN_CONTEXT_MENU, "Context Menu", true, p, CALC_EXTRA),
            MenuItem::Separator,
            MenuItem::submenu(
                "Operation",
                true,
                vec![
                    chk(CALC_OP_EVAL, "Evaluate", true),
                    chk(CALC_OP_DIFF, "Differentiate x", false),
                    chk(CALC_OP_ROOTS, "Find Roots in x", false),
                    chk(CALC_OP_FACTOR, "Factor in x", false),
                    chk(CALC_OP_EXPAND, "Expand in x", false),
                    chk(CALC_OP_FEXPR, "Show Condition", false),
                    chk(CALC_OP_INEQ, "Solve Inequality in x", false),
                ],
            ),
            calc_display_submenu(p),
            act(OPEN_TEMPLATES, "Insert Template", true, p, CALC_EXTRA),
            act(OPEN_FUNCTIONS, "Insert Function", true, p, CALC_EXTRA),
            MenuItem::Separator,
            plain(SCROLL_UP, "Scroll Up", true),
            plain(SCROLL_DOWN, "Scroll Down", true),
            MenuItem::Separator,
            blocked(
                CALC_CLEAR_HISTORY,
                "Clear History",
                "The history is empty",
                p,
            ),
        ],
    )
    .expect("valid menu")
}

fn calc_running_menu(p: KeyMapProfile) -> MenuModel {
    MenuModel::new(
        "Calculator",
        vec![
            act(EVALUATE_SELECTION, "Evaluate", true, p, CALC_EXTRA),
            act(CANCEL_JOB, "Cancel", true, p, CALC_EXTRA),
            blocked(UNDO, "Undo", "Nothing to undo", p),
            blocked(REDO, "Redo", "Nothing to redo", p),
            act(OPEN_CONTEXT_MENU, "Context Menu", true, p, CALC_EXTRA),
            MenuItem::Separator,
            MenuItem::submenu(
                "Operation",
                true,
                vec![
                    chk(CALC_OP_EVAL, "Evaluate", true),
                    chk(CALC_OP_DIFF, "Differentiate x", false),
                    chk(CALC_OP_ROOTS, "Find Roots in x", false),
                    chk(CALC_OP_FACTOR, "Factor in x", false),
                    chk(CALC_OP_EXPAND, "Expand in x", false),
                    chk(CALC_OP_FEXPR, "Show Condition", false),
                    chk(CALC_OP_INEQ, "Solve Inequality in x", false),
                ],
            ),
            calc_display_submenu(p),
            act(OPEN_TEMPLATES, "Insert Template", true, p, CALC_EXTRA),
            act(OPEN_FUNCTIONS, "Insert Function", true, p, CALC_EXTRA),
            MenuItem::Separator,
            plain(SCROLL_UP, "Scroll Up", true),
            plain(SCROLL_DOWN, "Scroll Down", true),
            MenuItem::Separator,
            act(CALC_CLEAR_HISTORY, "Clear History", true, p, CALC_EXTRA),
        ],
    )
    .expect("valid menu")
}

fn calc_empty_undo_redo_menu(p: KeyMapProfile) -> MenuModel {
    MenuModel::new(
        "Calculator",
        vec![
            blocked(EVALUATE_SELECTION, "Evaluate", "The line is empty", p),
            blocked(CANCEL_JOB, "Cancel", "No calculation is running", p),
            act(UNDO, "Undo Edit", true, p, CALC_EXTRA),
            act(REDO, "Redo Edit", true, p, CALC_EXTRA),
            blocked(CALC_CLEAR_LINE, "Clear Line", "The line is empty", p),
        ],
    )
    .expect("valid menu")
}

fn calc_op_submenu_checked_menu(p: KeyMapProfile) -> MenuModel {
    MenuModel::new(
        "Calculator",
        vec![
            act(EVALUATE_SELECTION, "Evaluate", true, p, CALC_EXTRA),
            MenuItem::Separator,
            MenuItem::submenu(
                "Operation",
                true,
                vec![
                    chk(CALC_OP_EVAL, "Evaluate", false),
                    chk(CALC_OP_DIFF, "Differentiate x", true),
                    chk(CALC_OP_ROOTS, "Find Roots in x", false),
                    chk(CALC_OP_FACTOR, "Factor in x", false),
                    chk(CALC_OP_EXPAND, "Expand in x", false),
                    chk(CALC_OP_FEXPR, "Show Condition", false),
                    chk(CALC_OP_INEQ, "Solve Inequality in x", false),
                ],
            ),
        ],
    )
    .expect("valid menu")
}

fn calc_history_submenu_menu(p: KeyMapProfile) -> MenuModel {
    MenuModel::new(
        "History Entry",
        vec![
            MenuItem::action(
                CommandState::new(CALC_REUSE_RESULT, "Reuse Result")
                    .disabled_because("The line cannot take this result")
                    .with_profile_shortcut(p, CALC_ENTRY),
            ),
            act(CALC_REUSE_INPUT, "Reuse Input", true, p, CALC_EXTRA),
            act(CALC_DELETE_ENTRY, "Delete Entry", true, p, CALC_ENTRY),
            act(CALC_CLEAR_HISTORY, "Clear History", true, p, CALC_EXTRA),
            MenuItem::Separator,
            act(UNDO, "Undo Edit", true, p, CALC_EXTRA),
            blocked(REDO, "Redo", "Nothing to redo", p),
            MenuItem::Separator,
            MenuItem::submenu(
                "Scroll",
                true,
                vec![
                    plain(SCROLL_UP, "Scroll Up", true),
                    plain(SCROLL_DOWN, "Scroll Down", true),
                    act(SCROLL_PAGE_UP, "Page Up", true, p, &[]),
                    act(SCROLL_PAGE_DOWN, "Page Down", true, p, &[]),
                ],
            ),
        ],
    )
    .expect("valid menu")
}

fn shell_active_app_menu() -> MenuModel {
    MenuModel::new(
        "Shell",
        vec![
            MenuItem::submenu(
                "Switch App",
                true,
                vec![
                    chk(SHELL_SWITCH_APP_CALC, "Calculator", true),
                    chk(SHELL_SWITCH_APP_NOTES, "Notes", false),
                ],
            ),
            plain(SHELL_STOP_ACTIVE_APP, "Stop Active App", true),
            MenuItem::Separator,
            plain(SHELL_OPEN_ABOUT, "About...", true),
        ],
    )
    .expect("valid menu")
}

fn shell_empty_menu() -> MenuModel {
    MenuModel::new(
        "Shell",
        vec![
            plain(SHELL_SWITCH_APP, "Switch App", false),
            plain(SHELL_STOP_ACTIVE_APP, "Stop Active App", false),
            MenuItem::Separator,
            plain(SHELL_OPEN_ABOUT, "About...", true),
        ],
    )
    .expect("valid menu")
}

fn all_command_state_snapshots() -> Vec<(&'static str, String)> {
    let (h, d) = (KeyMapProfile::Host, KeyMapProfile::Device);
    vec![
        ("calc-idle-host.txt", calc_idle_menu(h).snapshot_text(h)),
        (
            "calc-running-host.txt",
            calc_running_menu(h).snapshot_text(h),
        ),
        (
            "calc-empty-undo-redo-host.txt",
            calc_empty_undo_redo_menu(h).snapshot_text(h),
        ),
        (
            "calc-op-submenu-checked-host.txt",
            calc_op_submenu_checked_menu(h).snapshot_text(h),
        ),
        ("calc-idle-device.txt", calc_idle_menu(d).snapshot_text(d)),
        (
            "calc-history-submenu-host.txt",
            calc_history_submenu_menu(h).snapshot_text(h),
        ),
        (
            "shell-active-app-host.txt",
            shell_active_app_menu().snapshot_text(h),
        ),
        ("shell-empty-host.txt", shell_empty_menu().snapshot_text(h)),
    ]
}

#[test]
#[ignore = "writes canonical command-state snapshots under tests/data/command-states/"]
fn write_command_state_snapshots() {
    fs::create_dir_all(SNAPSHOT_DIR).expect("create command-states directory");
    for (file, contents) in all_command_state_snapshots() {
        fs::write(PathBuf::from(SNAPSHOT_DIR).join(file), contents.as_bytes())
            .expect("write command-state snapshot");
    }
}

#[test]
fn command_state_snapshots_match_twice_and_have_no_orphan_files() {
    let first = all_command_state_snapshots();
    assert_eq!(first, all_command_state_snapshots());
    assert_eq!(first.len(), 8);

    let mut actual_files: Vec<String> = fs::read_dir(SNAPSHOT_DIR)
        .expect("read command-states dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".DS_Store")
        .collect();
    actual_files.sort();
    let mut expected_files: Vec<String> = first.iter().map(|(f, _)| (*f).to_string()).collect();
    expected_files.sort();
    assert_eq!(actual_files, expected_files);

    for (file, generated) in &first {
        let committed = fs::read_to_string(PathBuf::from(SNAPSHOT_DIR).join(file)).unwrap();
        assert_eq!(&committed, generated, "snapshot mismatch for {file}");
    }

    let extract = |model: &MenuModel| -> Vec<(CommandId, bool, Option<bool>)> {
        let mut out = Vec::new();
        for item in model.items() {
            match item {
                MenuItem::Action(st) => out.push((st.id, st.enabled, st.checked)),
                MenuItem::Submenu { items, .. } => {
                    for sub in items {
                        if let MenuItem::Action(st) = sub {
                            out.push((st.id, st.enabled, st.checked));
                        }
                    }
                }
                MenuItem::Separator => {}
            }
        }
        out
    };
    let host = calc_idle_menu(KeyMapProfile::Host);
    let device = calc_idle_menu(KeyMapProfile::Device);
    assert_eq!(extract(&host), extract(&device));
    let host_txt = host.snapshot_text(KeyMapProfile::Host);
    let device_txt = device.snapshot_text(KeyMapProfile::Device);
    for (h, d) in [
        ("Ctrl+Z", "Alt+Z"),
        ("Ctrl+Y", "Alt+Y"),
        ("Ctrl+M", "Alt+M"),
    ] {
        assert!(host_txt.contains(&format!("shortcut={h}")));
        assert!(device_txt.contains(&format!("shortcut={d}")));
    }
}

#[test]
fn submenu_depth_greater_than_one_is_rejected() {
    let nested = MenuModel::new(
        "Invalid",
        vec![MenuItem::submenu(
            "Level 1",
            true,
            vec![MenuItem::submenu(
                "Level 2",
                true,
                vec![plain(UNDO, "Undo", true)],
            )],
        )],
    );
    assert_eq!(nested, Err(MenuModelError::SubmenuDepthExceeded));
}

#[test]
fn disabled_command_remains_visible_and_refuses_execution() {
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(2), RegionGen::new(3));
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let model = calc_idle_menu(profile);
        assert!(
            model
                .snapshot_text(profile)
                .contains("action kosmo.CancelJob \"Cancel\" enabled=false")
        );
        let captured_target = MenuTarget::new(surface, None, eff_gen);
        let mut open = OpenMenu::open(model, captured_target);
        let mut dispatched: Vec<(CommandId, MenuTarget)> = Vec::new();
        let record_dispatch =
            |log: &mut Vec<(CommandId, MenuTarget)>,
             res: Result<(CommandId, MenuTarget), MenuExecError>| {
                if let Ok(item) = res {
                    log.push(item);
                }
                res
            };
        assert_eq!(
            record_dispatch(
                &mut dispatched,
                open.execute_at(MenuPath::root(1), surface, eff_gen)
            ),
            Err(MenuExecError::Disabled(CANCEL_JOB))
        );
        assert!(dispatched.is_empty() && !open.is_closed());
        assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
        assert_eq!(open.selected_root(), Some(1));
        assert_eq!(
            record_dispatch(&mut dispatched, open.execute_selected(surface, eff_gen)),
            Err(MenuExecError::Disabled(CANCEL_JOB))
        );
        assert!(dispatched.is_empty() && !open.is_closed());
        assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
        assert_eq!(
            record_dispatch(&mut dispatched, open.execute_selected(surface, eff_gen)),
            Ok((UNDO, captured_target))
        );
        assert_eq!(dispatched, [(UNDO, captured_target)]);
        assert!(open.is_closed());
    }
}

#[test]
fn disabled_because_disables_and_keeps_the_reason_apart_from_the_label() {
    let fresh = CommandState::new(UNDO, "Undo");
    assert!(fresh.enabled);
    assert_eq!(fresh.reason, None);

    let blocked = fresh.disabled_because("Nothing to undo");
    assert!(!blocked.enabled);
    assert_eq!(blocked.reason.as_deref(), Some("Nothing to undo"));
    assert_eq!(blocked.label, "Undo");
}

#[test]
fn menu_snapshot_ends_a_line_with_the_reason_only_while_the_entry_is_disabled() {
    let undo = || {
        CommandState::new(UNDO, "Undo")
            .checked(false)
            .shortcut(Some("Ctrl+Z".to_string()))
    };
    let blocked = || undo().disabled_because("Nothing to undo");
    let model = MenuModel::new(
        "Edit",
        vec![
            MenuItem::action(undo().enabled(false)),
            MenuItem::action(blocked()),
            MenuItem::action(blocked().enabled(true)),
            MenuItem::submenu("More", true, vec![MenuItem::action(blocked())]),
        ],
    )
    .expect("valid menu");
    assert_eq!(
        model.snapshot_text(KeyMapProfile::Host),
        r#"menu "Edit" profile=Host
  action kosmo.Undo "Undo" enabled=false checked=false shortcut=Ctrl+Z
  action kosmo.Undo "Undo" enabled=false checked=false shortcut=Ctrl+Z reason="Nothing to undo"
  action kosmo.Undo "Undo" enabled=true checked=false shortcut=Ctrl+Z
  submenu "More" enabled=true
    action kosmo.Undo "Undo" enabled=false checked=false shortcut=Ctrl+Z reason="Nothing to undo"
"#
    );
}

#[test]
fn menu_entry_with_a_reason_refuses_execution_until_it_is_enabled_again() {
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(2), RegionGen::new(3));
    let target = MenuTarget::new(surface, None, eff_gen);
    let state = CommandState::new(UNDO, "Undo").disabled_because("Nothing to undo");
    let open_with = |state: CommandState| {
        let model = MenuModel::new("Edit", vec![MenuItem::action(state)]).expect("valid menu");
        OpenMenu::open(model, target)
    };

    let mut open = open_with(state.clone());
    let refusal = open.execute_selected(surface, eff_gen).unwrap_err();
    assert_eq!(refusal, MenuExecError::Disabled(UNDO));
    assert_eq!(refusal.to_string(), "disabled:kosmo.Undo");
    assert!(!open.is_closed());
    assert_eq!(open.selected_state(), Some(&state));

    let mut open = open_with(state.enabled(true));
    assert_eq!(open.execute_selected(surface, eff_gen), Ok((UNDO, target)));
    assert!(open.is_closed());
}

#[test]
fn sync_focus_cascades_close_across_root_and_submenu_on_generation_or_surface_change() {
    let (s1, s2) = (SurfaceId::new(1), SurfaceId::new(2));
    let captured = EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(2));
    for (changed_surface, changed_gen) in [
        (
            s1,
            EffectiveGen::new(Epoch::new(2), FocusGen::new(4), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(5), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(3)),
        ),
        (s2, captured),
    ] {
        let mut open = OpenMenu::open(
            calc_idle_menu(KeyMapProfile::Host),
            MenuTarget::new(s1, None, captured),
        );
        while open.selected_root() != Some(6) {
            assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
        }
        assert_eq!(
            open.handle_nav(MENU_OPEN_SUBMENU),
            MenuNavOutcome::SubmenuOpened(6)
        );
        // Matching surface and generation keeps both menu and submenu open.
        assert!(!open.sync_focus(s1, captured));
        assert!(!open.is_closed() && open.open_submenu().is_some());
        // Diverging surface or generation cascades closure across menu and submenu.
        assert!(open.sync_focus(changed_surface, changed_gen));
        assert!(open.is_closed());
        assert!(open.open_submenu().is_none());
        assert!(open.selected_path().is_none());
        // Already-closed menu reports false on subsequent sync calls.
        assert!(!open.sync_focus(changed_surface, changed_gen));
    }
}

#[test]
fn stale_effective_gen_or_surface_rejects_execution_and_closes_menu() {
    let (s1, s2) = (SurfaceId::new(1), SurfaceId::new(2));
    let captured = EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(2));
    for (actual_surface, actual_gen) in [
        (
            s1,
            EffectiveGen::new(Epoch::new(2), FocusGen::new(4), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(5), RegionGen::new(2)),
        ),
        (
            s1,
            EffectiveGen::new(Epoch::new(1), FocusGen::new(4), RegionGen::new(3)),
        ),
        (s2, captured),
    ] {
        let mut open = OpenMenu::open(
            calc_idle_menu(KeyMapProfile::Host),
            MenuTarget::new(s1, None, captured),
        );
        while open.selected_root() != Some(6) {
            assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
        }
        assert_eq!(
            open.handle_nav(MENU_OPEN_SUBMENU),
            MenuNavOutcome::SubmenuOpened(6)
        );
        assert_eq!(
            open.execute_selected(actual_surface, actual_gen),
            Err(MenuExecError::StaleFocusGen {
                expected_surface: s1,
                expected_gen: captured,
                actual_surface,
                actual_gen,
            })
        );
        assert!(open.is_closed() && open.open_submenu().is_none());
    }

    let mut open = OpenMenu::open(
        calc_op_submenu_checked_menu(KeyMapProfile::Host),
        MenuTarget::new(s1, None, captured),
    );
    assert_eq!(open.selected_root(), Some(0));
    assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
    assert_eq!(open.selected_root(), Some(2));
    assert_eq!(
        open.handle_nav(MENU_ACTIVATE),
        MenuNavOutcome::SubmenuOpened(2)
    );
    assert_eq!(open.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
    assert_eq!(open.open_submenu(), Some((2, Some(1))));
    assert_eq!(open.handle_nav(MENU_PREV), MenuNavOutcome::Moved);
    assert_eq!(open.open_submenu(), Some((2, Some(0))));
    assert_eq!(
        open.handle_nav(MENU_CLOSE_SUBMENU),
        MenuNavOutcome::SubmenuClosed(2)
    );
    assert_eq!(open.handle_nav(DISMISS_OVERLAY), MenuNavOutcome::Dismissed);
    assert!(open.is_closed());
}

#[derive(Default)]
struct NoopJobs;
impl JobPort for NoopJobs {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();
    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Err(())
    }
    fn cancel(&mut self, _: &()) {}
    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone, Debug)]
struct StubControl;
impl Control<StubApp> for StubControl {
    type State = ();
    fn kind(&self) -> Kind {
        Kind::new("stub")
    }
    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

#[derive(Default)]
struct StubApp {
    commands: Vec<CommandId>,
}
impl App for StubApp {
    type Message = CommandId;
    type Control = StubControl;
    type Port = NoopJobs;
    fn update(&mut self, msg: kosmo_ui::Message<Self>, _: &mut Out<Self>) {
        if let kosmo_ui::Message::Own(id) = msg {
            self.commands.push(id);
        }
    }
    fn view(&self) -> View<StubControl> {
        View::new(Key::new(0), StubControl)
            .child(View::new(Key::new(1), StubControl))
            .child(View::new(Key::new(2), StubControl))
            .child(
                View::new(Key::new(3), StubControl)
                    .child(View::new(Key::new(4), StubControl))
                    .child(View::new(Key::new(5), StubControl)),
            )
            .region()
            .focused()
    }
    fn bindings(&self) -> &'static [Binding] {
        const APP_BINDINGS: &[Binding] = &[Binding {
            trigger: Trigger::Char('d'),
            mods: Mods::CTRL,
            command: CALC_SWITCH_OPERATION,
        }];
        APP_BINDINGS
    }
    fn command(&self, command: &Command) -> Option<CommandId> {
        Some(command.id)
    }
}

#[test]
fn modal_dialog_traps_focus_blocks_escape_and_restores_opener() {
    let (mut rt, mut app) = (Runtime::new(), StubApp::default());
    let (surface, stamp) = (
        SurfaceId::new(1),
        Stamp::new(Epoch::new(1), FocusGen::new(1)),
    );
    let mut init = Input::new(MonoTime::ZERO);
    init.events.push(Event::FocusIn { surface, stamp });
    rt.round(&mut app, init).finish(&app);

    let root = rt.tree().root().unwrap();
    let ch = rt.tree().children(root).to_vec();
    let (opener, bg_other, dialog_root) = (ch[0], ch[1], ch[2]);
    let dch = rt.tree().children(dialog_root).to_vec();
    let (dlg_ok, dlg_cancel) = (dch[0], dch[1]);

    let (mp, ms, dp, ds) = (
        PageId::new(1),
        ScopeId::new(1),
        PageId::new(2),
        ScopeId::new(2),
    );
    let (rm, rd) = (RegionId::new(1), RegionId::new(2));
    let mut ftree = FocusTree::new();
    for node in [
        FocusNode::new(root, Key::new(0), None, mp, rm, ms).with_focusable(false),
        FocusNode::new(opener, Key::new(1), Some(root), mp, rm, ms),
        FocusNode::new(bg_other, Key::new(2), Some(root), mp, rm, ms),
        FocusNode::new(dialog_root, Key::new(3), Some(root), dp, rd, ds).with_focusable(false),
        FocusNode::new(dlg_ok, Key::new(4), Some(dialog_root), dp, rd, ds),
        FocusNode::new(dlg_cancel, Key::new(5), Some(dialog_root), dp, rd, ds),
    ] {
        ftree.push(node).unwrap();
    }

    let mut mgr = FocusManager::new(mp, ms, stamp);
    mgr.request_focus(&ftree, root, opener).unwrap();
    rt.attach_focus_nav(surface, ftree, mgr);

    let gen_before = rt.region_gen(surface);
    let (trap, enter_tr) = rt
        .enter_modal_dialog(surface, dp, ds, dialog_root)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            trap.opener_widget(),
            trap.dialog_root(),
            enter_tr.current_widget
        ),
        (Some(opener), dialog_root, Some(dlg_ok))
    );
    assert!(rt.region_gen(surface) > gen_before);
    assert_eq!(
        rt.focus_manager(surface).unwrap().scope_wrap(ds),
        ScopeWrap::Wrap
    );
    assert_eq!(
        rt.request_focus(surface, dialog_root, bg_other),
        Err(FocusError::OutsideScope)
    );

    for expected in [dlg_cancel, dlg_ok, dlg_cancel] {
        let mut inp = Input::new(MonoTime::from_nanos(10));
        inp.events.push(Event::Key {
            surface,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x30),
                meaning: KeyMeaning::Char(']'),
                mods: ModSet::from_bits(0x01),
                action: KeyAction::Press,
                time: MonoTime::from_nanos(10),
                synthetic: false,
            },
        });
        rt.round(&mut app, inp).finish(&app);
        assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(expected));
    }

    let rect = |x: i32, y: i32, w: i32, h: i32| {
        Rect::new(
            Point::new(Fx::from_units(x * 64), Fx::from_units(y * 64)),
            Size::new(Fx::from_units(w * 64), Fx::from_units(h * 64)).unwrap(),
        )
    };
    let mut layout = LayoutResult::new();
    for (widget, parent, r) in [
        (root, None, rect(0, 0, 300, 200)),
        (opener, Some(0), rect(10, 10, 80, 30)),
        (bg_other, Some(0), rect(10, 50, 80, 30)),
        (dialog_root, Some(0), rect(120, 40, 160, 100)),
        (dlg_ok, Some(3), rect(10, 50, 60, 30)),
        (dlg_cancel, Some(3), rect(80, 50, 60, 30)),
    ] {
        layout
            .push(LayoutBox {
                widget,
                parent,
                rect: r,
                scroll: Point::default(),
                draws: true,
            })
            .unwrap();
    }
    let ftree_clone = rt.focus_tree(surface).unwrap().clone();
    let mgr_mut = rt.focus_manager_mut(surface).unwrap();
    assert_eq!(
        mgr_mut
            .focus_spatial(&layout, &ftree_clone, NavDirection::Left)
            .unwrap()
            .and_then(|t| t.current_widget),
        Some(dlg_ok)
    );
    assert_eq!(
        mgr_mut
            .focus_spatial(&layout, &ftree_clone, NavDirection::Left)
            .unwrap(),
        None
    );
    assert_eq!(mgr_mut.focused(), Some(dlg_ok));

    // Background commands (Enter -> EvaluateSelection, Ctrl+Z -> Undo,
    // Up -> ScrollUp, Ctrl+D -> SwitchOperation) must NOT leak to App::command
    // while a modal dialog focus trap is active.
    for (idx, (usage, meaning, mods)) in [
        (
            0x28_u16,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        ),
        (0x1d, KeyMeaning::Char('z'), ModSet::from_bits(0x01)),
        (0x52, KeyMeaning::Named(NamedKey::UP), ModSet::EMPTY),
        (0x07, KeyMeaning::Char('d'), ModSet::from_bits(0x01)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut inp = Input::new(MonoTime::from_nanos(20 + idx as u64));
        inp.events.push(Event::Key {
            surface,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, usage),
                meaning,
                mods,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(20 + idx as u64),
                synthetic: false,
            },
        });
        rt.round(&mut app, inp).finish(&app);
    }
    assert!(
        app.commands.is_empty(),
        "modal trap leaked background commands: {:?}",
        app.commands
    );

    // Invalid enter_modal_dialog (dialog_root outside specified page/scope) is rejected.
    assert_eq!(
        rt.enter_modal_dialog(surface, mp, ms, dialog_root),
        Err(FocusError::OutsideScope)
    );

    let gen_modal = rt.region_gen(surface);
    let exit_tr = rt.exit_modal_dialog(surface, trap).unwrap().unwrap();
    assert_eq!(exit_tr.current_widget, Some(opener));
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(opener));
    assert!(rt.region_gen(surface) > gen_modal);

    // Double-exit on an already-exited trap is rejected.
    assert_eq!(
        rt.exit_modal_dialog(surface, trap),
        Err(FocusError::OutsideScope)
    );

    // Nested modal traps: exiting outer trap while inner trap is active is
    // rejected without disturbing the inner trap; LIFO exit restores properly.
    let (outer_trap, _) = rt
        .enter_modal_dialog(surface, dp, ds, dialog_root)
        .unwrap()
        .unwrap();
    let (inner_trap, inner_enter) = rt
        .enter_modal_dialog(surface, dp, ds, dlg_cancel)
        .unwrap()
        .unwrap();
    assert_eq!(inner_enter.current_widget, Some(dlg_cancel));
    assert_eq!(
        rt.exit_modal_dialog(surface, outer_trap),
        Err(FocusError::OutsideScope)
    );
    assert_eq!(
        rt.focus_manager(surface).unwrap().permitted_root(),
        Some(dlg_cancel)
    );
    let inner_exit = rt.exit_modal_dialog(surface, inner_trap).unwrap().unwrap();
    assert_eq!(inner_exit.current_widget, Some(dlg_ok));
    assert_eq!(
        rt.focus_manager(surface).unwrap().permitted_root(),
        Some(dialog_root)
    );
    let outer_exit = rt.exit_modal_dialog(surface, outer_trap).unwrap().unwrap();
    assert_eq!(outer_exit.current_widget, Some(opener));
    assert_eq!(rt.focus_manager(surface).unwrap().permitted_root(), None);

    // Same-page, same-scope modal dialog: `permitted_root` alone must block
    // ancestor focus transfers, Tab wrap, spatial navigation, and reconcile
    // fallback from escaping to background siblings.
    let mut same_scope_tree = FocusTree::new();
    for node in [
        FocusNode::new(root, Key::new(0), None, mp, rm, ms).with_focusable(false),
        FocusNode::new(opener, Key::new(1), Some(root), mp, rm, ms),
        FocusNode::new(bg_other, Key::new(2), Some(root), mp, rm, ms),
        FocusNode::new(dialog_root, Key::new(3), Some(root), mp, rm, ms).with_focusable(false),
        FocusNode::new(dlg_ok, Key::new(4), Some(dialog_root), mp, rm, ms),
        FocusNode::new(dlg_cancel, Key::new(5), Some(dialog_root), mp, rm, ms),
    ] {
        same_scope_tree.push(node).unwrap();
    }
    let mut same_mgr = FocusManager::new(mp, ms, stamp);
    same_mgr
        .request_focus(&same_scope_tree, root, opener)
        .unwrap();
    rt.attach_focus_nav(surface, same_scope_tree, same_mgr);

    let (same_trap, same_enter) = rt
        .enter_modal_dialog(surface, mp, ms, dialog_root)
        .unwrap()
        .unwrap();
    assert_eq!(same_enter.current_widget, Some(dlg_ok));
    assert_eq!(
        rt.request_focus(surface, root, bg_other),
        Err(FocusError::OutsideScope)
    );
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(dlg_ok));
    let ftree_same = rt.focus_tree(surface).unwrap().clone();
    let mgr_same = rt.focus_manager_mut(surface).unwrap();
    assert_eq!(
        mgr_same
            .focus_tab(&ftree_same, true)
            .unwrap()
            .and_then(|t| t.current_widget),
        Some(dlg_cancel)
    );
    assert_eq!(
        mgr_same
            .focus_tab(&ftree_same, true)
            .unwrap()
            .and_then(|t| t.current_widget),
        Some(dlg_ok)
    );
    assert_eq!(
        mgr_same
            .focus_spatial(&layout, &ftree_same, NavDirection::Left)
            .unwrap(),
        None
    );

    // Removing the focused dialog control must reconcile within `dialog_root`,
    // and removing all dialog controls must reconcile to `None` instead of
    // escaping to background siblings on the same `(page, scope)`.
    rt.focus_tree_mut(surface).unwrap().remove(dlg_ok);
    let rec1 = rt.reconcile_focus(surface).unwrap().unwrap();
    assert_eq!(rec1.current_widget, Some(dlg_cancel));
    rt.focus_tree_mut(surface).unwrap().remove(dlg_cancel);
    let rec2 = rt.reconcile_focus(surface).unwrap().unwrap();
    assert_eq!(rec2.current_widget, None);

    let same_exit = rt.exit_modal_dialog(surface, same_trap).unwrap().unwrap();
    assert_eq!(same_exit.current_widget, Some(opener));
    assert_eq!(rt.focus_manager(surface).unwrap().permitted_root(), None);

    // Device profile modal dialog: Ctrl+] must NOT cycle focus (or leak),
    // while Alt+] and Alt+[ cycle focus inside the modal dialog.
    let mut dev_tree = FocusTree::new();
    for node in [
        FocusNode::new(root, Key::new(0), None, mp, rm, ms).with_focusable(false),
        FocusNode::new(opener, Key::new(1), Some(root), mp, rm, ms),
        FocusNode::new(bg_other, Key::new(2), Some(root), mp, rm, ms),
        FocusNode::new(dialog_root, Key::new(3), Some(root), dp, rd, ds).with_focusable(false),
        FocusNode::new(dlg_ok, Key::new(4), Some(dialog_root), dp, rd, ds),
        FocusNode::new(dlg_cancel, Key::new(5), Some(dialog_root), dp, rd, ds),
    ] {
        dev_tree.push(node).unwrap();
    }
    let mut dev_mgr = FocusManager::new(mp, ms, stamp);
    dev_mgr.request_focus(&dev_tree, root, opener).unwrap();
    rt.attach_focus_nav(surface, dev_tree, dev_mgr);
    rt.set_keymap_profile(KeyMapProfile::Device);
    app.commands.clear();
    let (dev_trap, dev_enter) = rt
        .enter_modal_dialog(surface, dp, ds, dialog_root)
        .unwrap()
        .unwrap();
    assert_eq!(dev_enter.current_widget, Some(dlg_ok));

    let send_dev_key =
        |rt: &mut Runtime<StubApp>, app: &mut StubApp, ch: char, mods: ModSet, t: u64| {
            let mut inp = Input::new(MonoTime::from_nanos(t));
            inp.events.push(Event::Key {
                surface,
                stamp,
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x30),
                    meaning: KeyMeaning::Char(ch),
                    mods,
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(t),
                    synthetic: false,
                },
            });
            rt.round(app, inp).finish(app)
        };

    // Host Ctrl+] does nothing under Device profile.
    send_dev_key(&mut rt, &mut app, ']', ModSet::from_bits(0x01), 40);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(dlg_ok));
    assert!(app.commands.is_empty());

    // Device Alt+] cycles forward inside the modal dialog and wraps.
    send_dev_key(&mut rt, &mut app, ']', ModSet::from_bits(0x04), 41);
    assert_eq!(
        rt.focus_manager(surface).unwrap().focused(),
        Some(dlg_cancel)
    );
    send_dev_key(&mut rt, &mut app, ']', ModSet::from_bits(0x04), 42);
    assert_eq!(rt.focus_manager(surface).unwrap().focused(), Some(dlg_ok));

    // Device Alt+[ cycles backward inside the modal dialog.
    send_dev_key(&mut rt, &mut app, '[', ModSet::from_bits(0x04), 43);
    assert_eq!(
        rt.focus_manager(surface).unwrap().focused(),
        Some(dlg_cancel)
    );
    assert!(app.commands.is_empty());

    let dev_exit = rt.exit_modal_dialog(surface, dev_trap).unwrap().unwrap();
    assert_eq!(dev_exit.current_widget, Some(opener));
    rt.set_keymap_profile(KeyMapProfile::Host);
}

struct MockPort {
    next: u32,
    allow_overlay: bool,
}
impl SurfacePort for MockPort {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        if matches!(req.role, SurfaceRole::Overlay) && !self.allow_overlay {
            return Err(PlatformError::Unsupported);
        }
        let id = SurfaceId::new(self.next);
        self.next += 1;
        Ok(id)
    }
    fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[test]
fn system_dialog_cap_requires_live_verified_overlay() {
    let out = PixelSize::new(640, 480).unwrap();
    let sz = PixelSize::new(200, 120).unwrap();
    let (mut sm, mut rt) = (SurfaceManager::new(out), Runtime::<StubApp>::new());
    let main_id = SurfaceId::new(1);
    sm.track_created(
        main_id,
        SurfaceRequest {
            role: SurfaceRole::Main,
            size: out,
            format: PixelFormat::Rgba8Premul,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        sm.request_system_dialog_cap(main_id),
        Err(SurfaceError::PrivilegeRequired)
    );

    let mut app_port = MockPort {
        next: 2,
        allow_overlay: false,
    };
    let popup_id = sm
        .open_popup(
            &mut app_port,
            &mut rt,
            main_id,
            DamageRect::new(10, 10, 40, 20).unwrap(),
            sz,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    let dlg_id = sm
        .open_dialog(
            &mut app_port,
            &mut rt,
            Some(main_id),
            true,
            sz,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    assert_eq!(
        sm.request_system_dialog_cap(popup_id),
        Err(SurfaceError::PrivilegeRequired)
    );
    assert_eq!(
        sm.request_system_dialog_cap(dlg_id),
        Err(SurfaceError::PrivilegeRequired)
    );
    assert_eq!(
        sm.open_overlay(&mut app_port, (0, 0), sz, PixelFormat::Rgba8Premul),
        Err(SurfaceError::Platform(PlatformError::Unsupported))
    );

    let forged = SurfaceId::new(99);
    sm.track_created(
        forged,
        SurfaceRequest {
            role: SurfaceRole::Overlay,
            size: sz,
            format: PixelFormat::Rgba8Premul,
        },
        Some((0, 0)),
    )
    .unwrap();
    assert_eq!(
        sm.request_system_dialog_cap(forged),
        Err(SurfaceError::PrivilegeRequired)
    );

    let mut shell_port = MockPort {
        next: 100,
        allow_overlay: true,
    };
    let overlay = sm
        .open_overlay(&mut shell_port, (20, 20), sz, PixelFormat::Rgba8Premul)
        .unwrap();
    let cap = sm.request_system_dialog_cap(overlay).unwrap();
    assert_eq!(cap.surface(), overlay);
    assert_eq!(sm.validate_system_dialog_cap(&cap), Ok(overlay));

    // Closing revokes the cap; even reopening an overlay with the same SurfaceId
    // gets a fresh grant_id so the old cap stays permanently revoked.
    sm.on_surface_closed(overlay);
    assert_eq!(
        sm.request_system_dialog_cap(overlay),
        Err(SurfaceError::SurfaceNotFound)
    );
    assert_eq!(
        sm.validate_system_dialog_cap(&cap),
        Err(SurfaceError::PrivilegeRequired)
    );
    let mut reuse_port = MockPort {
        next: overlay.get(),
        allow_overlay: true,
    };
    let reused_id = sm
        .open_overlay(&mut reuse_port, (20, 20), sz, PixelFormat::Rgba8Premul)
        .unwrap();
    assert_eq!(reused_id, overlay);
    assert_eq!(
        sm.validate_system_dialog_cap(&cap),
        Err(SurfaceError::PrivilegeRequired)
    );
    let cap2 = sm.request_system_dialog_cap(reused_id).unwrap();
    assert_eq!(sm.validate_system_dialog_cap(&cap2), Ok(reused_id));

    // `on_surface_lost` and `clear` also revoke live grants.
    sm.on_surface_lost(reused_id);
    assert_eq!(
        sm.validate_system_dialog_cap(&cap2),
        Err(SurfaceError::PrivilegeRequired)
    );

    let overlay3 = sm
        .open_overlay(&mut shell_port, (10, 10), sz, PixelFormat::Rgba8Premul)
        .unwrap();
    let cap3 = sm.request_system_dialog_cap(overlay3).unwrap();
    assert_eq!(sm.validate_system_dialog_cap(&cap3), Ok(overlay3));
    sm.clear();
    assert_eq!(
        sm.validate_system_dialog_cap(&cap3),
        Err(SurfaceError::PrivilegeRequired)
    );
}
