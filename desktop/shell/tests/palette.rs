//! Shell command palette tests: command-state and shortcut parity across
//! `command_states`, `menu_model`, and `palette_model` under Host and Device
//! profiles, inclusion and exclusion of placeholders and unspawned targets,
//! disabled-entry refusal, and appearance transitions.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers construct known valid shell states"
)]

use kosmo_client::{ClientEvent, ObjectId, OutputTransform, ShellExtensionEvent, ShellViewRole};
use kosmo_sdk::kosmo_types::{Epoch, FocusGen};
use kosmo_sdk::kosmo_ui::{
    Appearance, CYCLE_FONT_TIER, Catalog, CommandId, CommandState, ContrastMode, EffectiveGen,
    FontTier, KeyMapProfile, Locale, MenuExecError, MenuItem, MenuModel, MenuTarget, MessageId,
    OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, OpenPalette, RegionGen, SCROLL_DOWN, SCROLL_PAGE_DOWN,
    SCROLL_PAGE_UP, SCROLL_UP, SurfaceId, TOGGLE_HIGH_CONTRAST, shortcut_for_profile,
};
use kosmo_shell::{
    ADD_LOGICAL_OUTPUT, MAX_LOGICAL_OUTPUTS, OPEN_ABOUT_DIALOG, REMOVE_LOGICAL_OUTPUT,
    STOP_ACTIVE_APP, SWITCH_APP, SWITCH_APP_CALC, SWITCH_APP_NOTES, ShellState,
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

    // Menu never includes appearance or logical-output commands and agrees with
    // palette on all shared commands.
    for action in collect_menu_actions(&menu) {
        assert_ne!(action.id, TOGGLE_HIGH_CONTRAST);
        assert_ne!(action.id, CYCLE_FONT_TIER);
        assert_ne!(action.id, ADD_LOGICAL_OUTPUT);
        assert_ne!(action.id, REMOVE_LOGICAL_OUTPUT);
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
        assert!(ids.contains(&ADD_LOGICAL_OUTPUT));
        assert!(ids.contains(&REMOVE_LOGICAL_OUTPUT));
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
            ADD_LOGICAL_OUTPUT,
            REMOVE_LOGICAL_OUTPUT,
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
        assert_eq!(
            find(ADD_LOGICAL_OUTPUT),
            CommandState::new(ADD_LOGICAL_OUTPUT, "Add Logical Output").enabled(true)
        );
        assert_eq!(
            find(REMOVE_LOGICAL_OUTPUT),
            CommandState::new(REMOVE_LOGICAL_OUTPUT, "Remove Logical Output").enabled(false)
        );
    }

    // Exercise logical output command enablement across 1..=MAX_LOGICAL_OUTPUTS (4)
    // and both Host & Device KeyMapProfiles.
    let out_obj = ObjectId::new(10).unwrap();
    let surface = SurfaceId::new(1);
    let eff_gen = EffectiveGen::new(Epoch::new(1), FocusGen::new(1), RegionGen::new(0));

    // At 1 output: Remove Logical Output is disabled and refuses execution.
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let mut open = OpenPalette::open(
            shell.palette_model(profile),
            MenuTarget::new(surface, None, eff_gen),
        );
        open.set_query("rem");
        assert_eq!(open.matches().len(), 1);
        assert_eq!(open.matches()[0].state.id, REMOVE_LOGICAL_OUTPUT);
        assert!(!open.matches()[0].state.enabled);
        assert_eq!(
            open.execute_selected(surface, eff_gen),
            Err(MenuExecError::Disabled(REMOVE_LOGICAL_OUTPUT))
        );
    }

    // Add outputs 1, 2, 3 up to MAX_LOGICAL_OUTPUTS=4.
    for out_id in 1..=(MAX_LOGICAL_OUTPUTS as u32 - 1) {
        let (nx, ny, nw, nh) = shell.next_logical_output_geometry();
        assert_eq!((nx, ny, nw, nh), (out_id * 320, 0, 320, 240));
        assert!(!shell.apply_output_event(&ClientEvent::OutputGeometry {
            output: out_obj,
            output_id: out_id,
            x: nx,
            y: ny,
            logical_width: nw,
            logical_height: nh,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }));
        assert!(shell.apply_output_event(&ClientEvent::OutputDone {
            output: out_obj,
            output_id: out_id,
        }));
        assert_eq!(shell.highest_removable_output_id(), Some(out_id));
        let expect_add_enabled = shell.output_count() < MAX_LOGICAL_OUTPUTS;
        for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
            assert_shell_palette_consistent(&shell, profile);
            let model = shell.palette_model(profile);
            let add_st = model
                .commands()
                .iter()
                .find(|c| c.id == ADD_LOGICAL_OUTPUT)
                .unwrap();
            let rem_st = model
                .commands()
                .iter()
                .find(|c| c.id == REMOVE_LOGICAL_OUTPUT)
                .unwrap();
            assert_eq!(add_st.enabled, expect_add_enabled);
            assert!(rem_st.enabled);
        }
    }

    // At 4 outputs: Add Logical Output is disabled and refuses execution with MenuExecError::Disabled.
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let mut open = OpenPalette::open(
            shell.palette_model(profile),
            MenuTarget::new(surface, None, eff_gen),
        );
        open.set_query("add");
        assert_eq!(open.matches().len(), 1);
        assert_eq!(open.matches()[0].state.id, ADD_LOGICAL_OUTPUT);
        assert!(!open.matches()[0].state.enabled);
        assert_eq!(
            open.execute_selected(surface, eff_gen),
            Err(MenuExecError::Disabled(ADD_LOGICAL_OUTPUT))
        );
    }

    // Removing output 3 re-enables Add Logical Output and updates highest_removable_output_id -> 2.
    assert!(!shell.apply_output_event(&ClientEvent::OutputRemoved {
        output: out_obj,
        output_id: 3,
    }));
    assert!(shell.apply_output_event(&ClientEvent::OutputDone {
        output: out_obj,
        output_id: 3,
    }));
    assert_eq!(shell.output_count(), 3);
    assert_eq!(shell.highest_removable_output_id(), Some(2));
    for profile in [KeyMapProfile::Host, KeyMapProfile::Device] {
        let model = shell.palette_model(profile);
        assert!(
            model
                .commands()
                .iter()
                .find(|c| c.id == ADD_LOGICAL_OUTPUT)
                .unwrap()
                .enabled
        );
        assert!(
            model
                .commands()
                .iter()
                .find(|c| c.id == REMOVE_LOGICAL_OUTPUT)
                .unwrap()
                .enabled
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
        ADD_LOGICAL_OUTPUT,
        REMOVE_LOGICAL_OUTPUT,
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
