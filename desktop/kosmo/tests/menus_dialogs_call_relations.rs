//! End-to-end call-relation verification for interactive menus, the reasons
//! of disabled commands, 1-level submenus, modal application/system dialogs,
//! two-level focus gating and navigation, auxiliary popup/dialog/overlay
//! surfaces, and shell-layer integration over `kosmo-server-headless`.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes and test hooks, which only the command line
// turns on, as `--features call-probes,test-hooks`; without them this file
// compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod shell_support;

use std::sync::{Arc, Mutex};

use kosmo_sdk::kosmo_client::{ClientError, ShellLayer};
use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_types::{
    HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::{KeyMapProfile, MENU_ACTIVATE, MENU_NEXT, MENU_OPEN_SUBMENU};
use kosmo_shell::{
    DEFAULT_STATUS_BAR_HEIGHT, OPEN_ABOUT_DIALOG, ShellAction, ShellActionOutcome, ShellDialogStep,
    ShellError, ShellMenuStep,
};

use shell_support::{
    CalcClient, HID_KEY_DOWN, HID_KEY_ENTER, HID_KEY_ESC, HID_KEY_LEFT_CTRL, HID_KEY_M,
    HID_KEY_RBRACKET, HID_KEY_RIGHT, OUTPUT_HEIGHT, OUTPUT_WIDTH, ServerProcess,
    TRUSTED_BAR_HEIGHT, connect_shell_at, drive_quiescent, gated_plan, inject_key_chord,
    sync_shell_and_commit, type_expression,
};

/// The 12 framework probes covering auxiliary surface opening, two-level
/// focus validation and navigation, menu execution, the reasons of disabled
/// commands, and the six interactive controls (`Button`, `Separator`,
/// `GroupBox`, `Menu`, `Submenu`, `Dialog`), in lexicographical order.
const NEW_FRAMEWORK_ENTRIES: [&str; 12] = [
    "kosmo-controls::button",
    "kosmo-controls::command_reason",
    "kosmo-controls::dialog",
    "kosmo-controls::group_box",
    "kosmo-controls::menu",
    "kosmo-controls::separator",
    "kosmo-controls::submenu",
    "kosmo-ui::disabled_because",
    "kosmo-ui::focus_check",
    "kosmo-ui::focus_nav",
    "kosmo-ui::menu_execute",
    "kosmo-ui::surface_open",
];

/// The probes of a disabled command's reason: given by the application, and
/// shown in a row.
const COMMAND_REASON_ENTRIES: [&str; 2] = [
    "kosmo-controls::command_reason",
    "kosmo-ui::disabled_because",
];

/// All 10 existing `kosmo-shell` layer probes, in lexicographical order.
const DESKTOP_SHELL_ENTRIES: [&str; 10] = [
    "kosmo-shell::activate_app",
    "kosmo-shell::apply_extension_event",
    "kosmo-shell::connect",
    "kosmo-shell::handle_action",
    "kosmo-shell::poll_events",
    "kosmo-shell::render",
    "kosmo-shell::render_and_commit",
    "kosmo-shell::report_liveness",
    "kosmo-shell::request_stop",
    "kosmo-shell::set_placement",
];

/// Core display-client and framework rendering probes exercised alongside the
/// interactive menu/dialog/shell path, in lexicographical order.
const CORE_PIPELINE_ENTRIES: [&str; 7] = [
    "kosmo-backend-display::present",
    "kosmo-client::call",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-text::prepare",
    "kosmo-ui::finish_with",
    "kosmo-ui::run_round",
];

#[test]
fn menus_dialogs_focus_and_shell_layer_reach_all_required_call_probes() {
    // 1. Process starts with an empty probe record and all target probes absent.
    assert!(probes::recorded().is_empty());
    assert_eq!(
        probes::check(&NEW_FRAMEWORK_ENTRIES).unwrap_err().entries,
        NEW_FRAMEWORK_ENTRIES
    );
    assert_eq!(
        probes::check(&DESKTOP_SHELL_ENTRIES).unwrap_err().entries,
        DESKTOP_SHELL_ENTRIES
    );

    // 2. Spawn v2 headless server with trusted strip and connect privileged shell.
    let srv = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        OUTPUT_WIDTH,
        OUTPUT_HEIGHT,
        1,
        TRUSTED_BAR_HEIGHT,
        0,
    )));
    let (sock_path, shell_path) = {
        let s = srv.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };
    let mut shell = connect_shell_at(&srv, &shell_path, TRUSTED_BAR_HEIGHT);

    // 3. Launch two calculators (`calc-1` with a gated job for stop verification,
    //    `calc-2` for context menu, 1-level submenu, and modal application dialog).
    shell.register_launch("calc-1");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc1 = CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t3")]);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);

    let mut t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        1_000_000,
        "1+2",
        false,
    );

    shell.register_launch("calc-2");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
    calc2.set_dialog_size(360, 91);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

    // 4. Exercise Shell overlay context menu + 1-level Switch App submenu FIRST
    //    (before any Calculator menu executes) to prove `kosmo-ui::menu_execute`
    //    transitions Err -> Ok specifically through the Shell layer!
    assert_eq!(
        probes::check(&["kosmo-ui::menu_execute"])
            .unwrap_err()
            .entries,
        ["kosmo-ui::menu_execute"]
    );
    shell
        .open_context_menu(KeyMapProfile::Host, (8, 0), (360, 144), None)
        .expect("shell open_context_menu");
    assert_eq!(
        shell.active_overlay_rect(),
        Some(((8, TRUSTED_BAR_HEIGHT), (360, 144))),
        "shell overlay must clamp strictly to bar_y"
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert_eq!(
        shell
            .step_context_menu(MENU_OPEN_SUBMENU, None)
            .expect("open Switch App submenu"),
        ShellMenuStep::Updated
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    // With auxiliary views excluded from `ShellState::apps`, `calc-1` is index 0.
    assert_eq!(shell.state().apps().len(), 2);
    assert_eq!(
        shell
            .open_menu()
            .and_then(|m| m.selected_state())
            .map(|s| s.label.as_str()),
        Some("calc-1")
    );
    let exec_step = shell
        .step_context_menu(MENU_ACTIVATE, None)
        .expect("activate calc-1 from submenu");
    assert!(matches!(
        exec_step,
        ShellMenuStep::Executed {
            target_app: Some(ref app),
            ..
        } if app == "calc-1"
    ));
    assert_eq!(
        probes::check(&["kosmo-ui::menu_execute"]),
        Ok(()),
        "Shell menu activation must trigger kosmo-ui::menu_execute"
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("calc-1")
    );

    // 5. Exercise Shell "About..." -> capability-gated system modal dialog
    //    (`Dialog::system` / `Role::AlertDialog` on `ShellSurface` v2 `Overlay`),
    //    covering both `Confirmed` (OK) and `Dismissed` (Close/Esc).
    assert_eq!(
        probes::check(&["kosmo-ui::surface_open"])
            .unwrap_err()
            .entries,
        ["kosmo-ui::surface_open"]
    );
    shell
        .open_context_menu(KeyMapProfile::Host, (8, 0), (360, 144), None)
        .expect("open shell menu for About");
    assert_eq!(
        shell.step_context_menu(MENU_NEXT, None).expect("to stop"),
        ShellMenuStep::Updated
    );
    assert_eq!(
        shell.step_context_menu(MENU_NEXT, None).expect("to about"),
        ShellMenuStep::Updated
    );
    assert!(matches!(
        shell
            .step_context_menu(MENU_ACTIVATE, None)
            .expect("activate About..."),
        ShellMenuStep::Executed {
            command,
            target_app: None,
        } if command == OPEN_ABOUT_DIALOG
    ));
    assert_eq!(
        probes::check(&["kosmo-ui::surface_open"]),
        Ok(()),
        "opening Shell system dialog overlay must trigger kosmo-ui::surface_open"
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert!(
        shell
            .dialog_accessibility()
            .expect("system dialog a11y")
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::AlertDialog && n.is_modal())
    );
    t += 500_000;
    assert_eq!(
        shell
            .dispatch_dialog_key(KeyEvent {
                usage: HidUsage::new(0x07, HID_KEY_ENTER),
                meaning: KeyMeaning::Named(NamedKey::EXECUTE),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(t),
                synthetic: false,
            })
            .expect("confirm system dialog"),
        ShellDialogStep::Confirmed
    );
    assert!(!shell.has_open_dialog());

    shell
        .open_system_dialog(
            "About Kosmo",
            "System status and active session",
            (60, 0),
            (360, 140),
            None,
        )
        .expect("shell open_system_dialog");
    assert_eq!(
        shell.active_overlay_rect(),
        Some(((60, TRUSTED_BAR_HEIGHT), (360, 140)))
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    t += 500_000;
    assert_eq!(
        shell
            .dispatch_dialog_key(KeyEvent {
                usage: HidUsage::new(0x07, HID_KEY_RBRACKET),
                meaning: KeyMeaning::Char(']'),
                mods: ModSet::from_bits(0x01),
                action: KeyAction::Press,
                time: MonoTime::from_nanos(t),
                synthetic: false,
            })
            .expect("tab inside system dialog"),
        ShellDialogStep::Active { focused_button: 1 }
    );
    t += 500_000;
    assert_eq!(
        shell
            .dispatch_dialog_key(KeyEvent {
                usage: HidUsage::new(0x07, HID_KEY_ESC),
                meaning: KeyMeaning::Named(NamedKey::CANCEL),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(t),
                synthetic: false,
            })
            .expect("dismiss system dialog"),
        ShellDialogStep::Dismissed
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert!(!shell.has_open_dialog());

    // 6. Switch focus to `calc-2` and exercise Calculator context menu Popup +
    //    1-level Operation submenu (`surface_open`, `menu`, `submenu`,
    //    `separator`, `focus_check`). First open and dismiss the menu on the
    //    still empty line, where it lists disabled commands with their reasons
    //    (`disabled_because`, `command_reason`), as no menu of the Shell did.
    assert!(shell.activate_app("calc-2", None).expect("activate calc-2"));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert_eq!(
        probes::check(&COMMAND_REASON_ENTRIES).unwrap_err().entries,
        COMMAND_REASON_ENTRIES
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_M,
    );
    assert!(calc2.shell.app().active_menu().is_some());
    assert_eq!(probes::check(&COMMAND_REASON_ENTRIES), Ok(()));
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_ESC,
    );
    assert!(calc2.shell.app().active_menu().is_none());

    t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        "3*4",
        false,
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_M,
    );
    assert!(calc2.shell.app().active_menu().is_some());
    assert_eq!(
        shell.state().apps().len(),
        2,
        "opening calc Popup must not create ghost apps in ShellState"
    );
    for _ in 0..5 {
        t = inject_key_chord(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            None,
            HID_KEY_DOWN,
        );
    }
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_RIGHT,
    );
    assert!(
        calc2
            .shell
            .app()
            .active_menu()
            .and_then(|m| m.open().open_submenu())
            .is_some()
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_DOWN,
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_ENTER,
    );
    assert_eq!(calc2.operation_record(), "operation diff x");
    assert!(calc2.shell.app().active_menu().is_none());

    // 7. Open Calculator modal application Dialog via production menu `Clear Line`
    //    (`dialog`, `group_box`, `separator`, `button`, `focus_nav`, `surface_open`).
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_M,
    );
    for _ in 0..4 {
        t = inject_key_chord(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            None,
            HID_KEY_DOWN,
        );
    }
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_ENTER,
    );
    assert!(calc2.shell.app().active_dialog().is_some());
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_RBRACKET,
    );
    assert_eq!(
        calc2
            .shell
            .app()
            .active_dialog()
            .map(|d| d.focused_button()),
        Some(1)
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_ENTER,
    );
    assert!(calc2.shell.app().active_dialog().is_none());
    assert_eq!(calc2.shell.app().last_dialog_outcome(), Some("cancelled"));

    // 8. Switch back to `calc-1` and exercise remaining shell layer entries
    //    (`handle_action`, `request_stop`, `report_liveness`, `set_placement`).
    assert!(
        shell
            .activate_app("calc-1", None)
            .expect("activate calc-1 for stop test")
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    let _ = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        "",
        true,
    );
    assert_eq!(calc1.shell.port().unfinished(), 1);
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open non-trusted entry menu"),
        ShellActionOutcome::None
    );
    assert!(matches!(
        shell
            .dispatch_action(ShellAction::ConfirmStop, None)
            .expect("confirm stop"),
        ShellActionOutcome::RequestStop { ref app_id, .. } if app_id == "calc-1"
    ));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert!(calc1.was_cancelled(0));
    calc1.release_gate(0, Gate::Between(0));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert_eq!(
        shell.state().apps().len(),
        2,
        "zero ghost apps after full popup and dialog lifecycle"
    );

    assert!(shell.report_liveness("calc-2", false));
    assert!(shell.report_liveness("calc-2", true));
    let trusted_err = shell
        .set_placement(
            ShellLayer::Trusted,
            0,
            0,
            OUTPUT_WIDTH,
            DEFAULT_STATUS_BAR_HEIGHT,
            None,
        )
        .expect_err("Layer::Trusted placement must be rejected");
    assert!(matches!(
        trusted_err,
        ShellError::Client(ClientError::CallRejected { status, .. }) if status.code() == 3
    ));

    // Clean shutdown of clients and headless server.
    shell.close_context_menu();
    shell.close_system_dialog();
    drop(shell);
    calc1.shutdown_cleanly();
    calc2.shutdown_cleanly();
    assert!(srv.lock().unwrap().stop().success());

    // 9. Assert every required probe across framework, controls, shell, and pipeline fired.
    assert_eq!(probes::check(&NEW_FRAMEWORK_ENTRIES), Ok(()));
    assert_eq!(probes::check(&DESKTOP_SHELL_ENTRIES), Ok(()));
    assert_eq!(probes::check(&CORE_PIPELINE_ENTRIES), Ok(()));
}
