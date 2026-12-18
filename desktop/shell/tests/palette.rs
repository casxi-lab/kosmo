//! Shell command palette tests: command-state and shortcut parity across
//! `command_states`, `menu_model`, and `palette_model` under Host and Device
//! profiles, inclusion and exclusion of placeholders and unspawned targets,
//! disabled-entry refusal, and appearance transitions.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers construct known valid shell states"
)]

use kosmo_client::{ShellExtensionEvent, ShellViewRole};
use kosmo_sdk::kosmo_types::{Epoch, FocusGen};
use kosmo_sdk::kosmo_ui::{
    Appearance, CYCLE_FONT_TIER, Catalog, CommandId, CommandState, ContrastMode, EffectiveGen,
    FontTier, KeyMapProfile, Locale, MenuExecError, MenuItem, MenuModel, MenuTarget, MessageId,
    OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OpenPalette, RegionGen, SCROLL_DOWN, SCROLL_PAGE_DOWN,
    SCROLL_PAGE_UP, SCROLL_UP, SurfaceId, TOGGLE_HIGH_CONTRAST, shortcut_for_profile,
};
use kosmo_shell::{
    OPEN_ABOUT_DIALOG, STOP_ACTIVE_APP, SWITCH_APP, SWITCH_APP_CALC, SWITCH_APP_NOTES, ShellState,
};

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

fn assert_shell_palette_consistent(shell: &ShellState, profile: KeyMapProfile) {
    let states = shell.command_states(profile);
    let palette = shell.palette_model(profile);
    let menu = shell.menu_model(profile);

    for st in palette.commands() {
        let from_table = states
            .iter()
            .find(|c| c.id == st.id)
            .expect("palette entry must come from ShellState::command_states");
        assert_eq!(st, from_table);
        assert_eq!(st.shortcut, shortcut_for_profile(st.id, profile, &[]));
    }

    // Menu never includes appearance commands and agrees with palette on all
    // shared commands.
    for action in collect_menu_actions(&menu) {
        assert_ne!(action.id, TOGGLE_HIGH_CONTRAST);
        assert_ne!(action.id, CYCLE_FONT_TIER);
        if let Some(pal) = palette.commands().iter().find(|c| c.id == action.id) {
            assert_eq!(pal, &action, "shell palette/menu drift for {}", action.id);
        }
    }
}

#[test]
fn shell_palette_matches_command_states_and_menu_across_lifecycle_and_profiles() {
    let mut shell = ShellState::new(320, 240);

    // Cold start (no apps): excludes disabled shell:SwitchApp placeholder and
    // keeps StopActiveApp disabled.
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        assert_shell_palette_consistent(&shell, profile);
        let ids: Vec<CommandId> = shell
            .palette_model(profile)
            .filter("")
            .into_iter()
            .map(|m| m.state.id)
            .collect();
        assert!(!ids.contains(&SWITCH_APP));
        assert!(!ids.contains(&SWITCH_APP_CALC));
        assert!(!ids.contains(&SWITCH_APP_NOTES));
        assert!(ids.contains(&STOP_ACTIVE_APP));
        assert!(ids.contains(&OPEN_ABOUT_DIALOG));
        assert!(ids.contains(&TOGGLE_HIGH_CONTRAST));
        assert!(ids.contains(&CYCLE_FONT_TIER));
    }

    // Register Calculator launch (Starting, no view yet): SwitchAppCalc appears
    // disabled and unchecked.
    shell.register_launch("calc");
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        assert_shell_palette_consistent(&shell, profile);
        let model = shell.palette_model(profile);
        let ids: Vec<CommandId> = model.filter("").into_iter().map(|m| m.state.id).collect();
        let mut expected = vec![
            SWITCH_APP_CALC,
            STOP_ACTIVE_APP,
            OPEN_ABOUT_DIALOG,
            TOGGLE_HIGH_CONTRAST,
            CYCLE_FONT_TIER,
        ];
        expected.sort();
        assert_eq!(ids, expected);

        let calc_cmd = model
            .commands()
            .iter()
            .find(|c| c.id == SWITCH_APP_CALC)
            .unwrap();
        assert_eq!(
            (
                calc_cmd.label.as_str(),
                calc_cmd.enabled,
                calc_cmd.checked,
                calc_cmd.shortcut.as_deref()
            ),
            ("Calculator", false, Some(false), None)
        );
        let stop_cmd = model
            .commands()
            .iter()
            .find(|c| c.id == STOP_ACTIVE_APP)
            .unwrap();
        assert_eq!(
            (
                stop_cmd.label.as_str(),
                stop_cmd.enabled,
                stop_cmd.checked,
                stop_cmd.shortcut.as_deref()
            ),
            ("Stop Active App", false, None, None)
        );
    }

    // View appears and becomes active -> SwitchAppCalc enabled + checked,
    // StopActiveApp enabled.
    shell.apply_extension_event(ShellExtensionEvent::ViewAppeared {
        view_id: 1,
        session_id: 10,
        role: ShellViewRole::Application,
    });
    shell.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
        view_id: 1,
        session_id: 10,
        focus_gen: 1,
    });

    let cat = Catalog::builtin(Locale::En).unwrap();
    let expected_hc_label = cat.format(MessageId::CmdToggleHighContrast, &[]).unwrap();
    let expected_font_label = cat.format(MessageId::CmdCycleFontTier, &[]).unwrap();

    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        assert_shell_palette_consistent(&shell, profile);
        let model = shell.palette_model(profile);
        let find = |id: CommandId| {
            model
                .commands()
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .unwrap()
        };

        assert_eq!(
            find(SWITCH_APP_CALC),
            CommandState::new(SWITCH_APP_CALC, "Calculator")
                .enabled(true)
                .checked(true)
        );
        assert_eq!(
            find(STOP_ACTIVE_APP),
            CommandState::new(STOP_ACTIVE_APP, "Stop Active App").enabled(true)
        );
        assert_eq!(
            find(OPEN_ABOUT_DIALOG),
            CommandState::new(OPEN_ABOUT_DIALOG, "About...").enabled(true)
        );
        assert_eq!(
            find(TOGGLE_HIGH_CONTRAST),
            CommandState::new(TOGGLE_HIGH_CONTRAST, expected_hc_label.as_str())
                .enabled(true)
                .checked(false)
        );
        assert_eq!(
            find(CYCLE_FONT_TIER),
            CommandState::new(CYCLE_FONT_TIER, expected_font_label.as_str()).enabled(true)
        );
    }
}

#[test]
fn shell_palette_excludes_placeholders_unspawned_targets_and_refuses_disabled_stop() {
    let mut shell = ShellState::new(320, 240);
    shell.register_launch("calc");
    shell.register_launch("notes");
    shell.register_launch("custom_other");

    let model = shell.palette_model(KeyMapProfile::Host);
    let ids: Vec<CommandId> = model.filter("").into_iter().map(|m| m.state.id).collect();
    let mut expected = vec![
        SWITCH_APP_CALC,
        STOP_ACTIVE_APP,
        OPEN_ABOUT_DIALOG,
        TOGGLE_HIGH_CONTRAST,
        CYCLE_FONT_TIER,
    ];
    expected.sort();
    assert_eq!(ids, expected);
    for forbidden in [
        SWITCH_APP,
        SWITCH_APP_NOTES,
        OPEN_COMMAND_PALETTE,
        OPEN_CONTEXT_MENU,
        SCROLL_UP,
        SCROLL_DOWN,
        SCROLL_PAGE_UP,
        SCROLL_PAGE_DOWN,
    ] {
        assert!(!ids.contains(&forbidden), "unexpected {forbidden}");
    }

    // Disabled StopActiveApp stays listed when matched and returns Disabled
    // with 0 dispatch.
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::new(0));
    let mut open = OpenPalette::open(model, MenuTarget::new(surface, None, eff_gen));
    open.set_query("stop");
    assert_eq!(open.matches().len(), 1);
    assert_eq!(open.matches()[0].state.id, STOP_ACTIVE_APP);
    assert!(!open.matches()[0].state.enabled);
    assert_eq!(
        open.execute_selected(surface, eff_gen),
        Err(MenuExecError::Disabled(STOP_ACTIVE_APP))
    );
    assert!(!open.is_closed());

    // Appearance helpers update ShellState::appearance and checked state while
    // leaving menu_model free of appearance commands.
    assert_eq!(shell.appearance(), Appearance::STANDARD);
    shell.toggle_high_contrast();
    assert_eq!(shell.appearance().contrast, ContrastMode::HighContrast);
    let hc = shell
        .palette_model(KeyMapProfile::Host)
        .commands()
        .iter()
        .find(|c| c.id == TOGGLE_HIGH_CONTRAST)
        .cloned()
        .unwrap();
    assert_eq!(hc.checked, Some(true));
    assert_shell_palette_consistent(&shell, KeyMapProfile::Host);

    for expected_tier in [
        FontTier::Large,
        FontTier::ExtraLarge,
        FontTier::Double,
        FontTier::Standard,
    ] {
        shell.cycle_font_tier();
        assert_eq!(shell.appearance().font_tier, expected_tier);
    }
}
