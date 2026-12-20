//! End-to-end call-relation verification for cross-client clipboard mediation:
//! verifies that copying a result in one calculator and pasting into a second
//! calculator's formula line and command-palette single-line text input reaches
//! `kosmo-clipboard::step` (queried from the server via `CMD_GET_PROBES = 7`,
//! with zero probes inside pure-core `kosmo-clipboard`),
//! `kosmo-client::{clipboard_set, clipboard_read}`,
//! `kosmo-backend-display::{set_clipboard, get_clipboard}`, and
//! `kosmo-ui::clipboard_negotiate` alongside `kosmo-controls::text_input`,
//! `kosmo-ui::run_round`, `kosmo-focus::step`, and `kosmo-client::call`.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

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

use kosmo_sdk::kosmo_testkit::probes;
use kosmo_shell::{ShellAction, ShellActionOutcome};

use shell_support::{
    CalcClient, HID_KEY_C, HID_KEY_ESC, HID_KEY_LEFT_CTRL, HID_KEY_P, HID_KEY_V, OUTPUT_HEIGHT,
    OUTPUT_WIDTH, ServerProcess, TRUSTED_BAR_HEIGHT, connect_shell_at, drive_quiescent,
    inject_key_chord, reporting, sync_shell_and_commit, type_expression,
};

const COPY_PROBES: [&str; 2] = [
    "kosmo-backend-display::set_clipboard",
    "kosmo-client::clipboard_set",
];

const PASTE_PROBES: [&str; 3] = [
    "kosmo-backend-display::get_clipboard",
    "kosmo-client::clipboard_read",
    "kosmo-ui::clipboard_negotiate",
];

const BASELINE_CLIENT_PROBES: [&str; 3] = [
    "kosmo-client::call",
    "kosmo-controls::text_input",
    "kosmo-ui::run_round",
];

#[test]
fn cross_client_clipboard_mediation_reaches_all_client_framework_and_server_probes() {
    // 1. Fresh client process starts with zero recorded probes.
    assert!(probes::recorded().is_empty());
    assert_eq!(
        probes::check(&COPY_PROBES).unwrap_err().entries,
        COPY_PROBES
    );
    assert_eq!(
        probes::check(&PASTE_PROBES).unwrap_err().entries,
        PASTE_PROBES
    );

    // 2. Fresh probed v2 server has not executed `kosmo-clipboard::step` yet.
    let srv = Arc::new(Mutex::new(ServerProcess::spawn_probed_v2_with_trusted_bar(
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
    let initial_server_probes = srv.lock().unwrap().get_probes();
    assert!(
        !initial_server_probes
            .iter()
            .any(|p| p == "kosmo-clipboard::step"),
        "kosmo-clipboard::step must be absent before copy: {initial_server_probes:?}"
    );

    // 3. Launch ShellClient, calc-1 (6*7 -> 42), and calc-2.
    let mut shell = connect_shell_at(&srv, &shell_path, TRUSTED_BAR_HEIGHT);
    shell.register_launch("calc-1");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc1 = CalcClient::connect(&srv, &sock_path, vec![reporting("value\t3\t0\t0\t42")]);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);

    shell.register_launch("calc-2");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

    // Switch back to calc-1 and evaluate 6*7 -> 42.
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open menu"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp("calc-1".to_owned()), None)
            .expect("select calc-1"),
        ShellActionOutcome::None
    );
    assert!(matches!(
        shell
            .dispatch_action(ShellAction::ConfirmSwitch, None)
            .expect("switch to calc-1"),
        ShellActionOutcome::ActivateView { .. }
    ));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);

    let mut t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        1_000_000,
        "6*7",
        true,
    );
    assert_eq!(
        calc1.result_record(),
        "result value (source 3, settings 0): 42"
    );

    // Copy, paste, and server clipboard probes are still absent immediately prior to Ctrl+C.
    assert_eq!(
        probes::check(&COPY_PROBES).unwrap_err().entries,
        COPY_PROBES
    );
    assert_eq!(
        probes::check(&PASTE_PROBES).unwrap_err().entries,
        PASTE_PROBES
    );
    let pre_copy_server_probes = srv.lock().unwrap().get_probes();
    assert!(
        !pre_copy_server_probes
            .iter()
            .any(|p| p == "kosmo-clipboard::step"),
        "kosmo-clipboard::step must remain absent immediately before Ctrl+C: {pre_copy_server_probes:?}"
    );

    // 4. Copy exact result from calc-1 via Ctrl+C.
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_C,
    );
    assert_eq!(probes::check(&COPY_PROBES), Ok(()));
    assert_eq!(
        probes::check(&PASTE_PROBES).unwrap_err().entries,
        PASTE_PROBES,
        "paste probes must stay absent until calc-2 pastes"
    );

    // 5. Switch focus to calc-2: OfferAvailable enables PASTE without firing paste probes.
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open menu"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp("calc-2".to_owned()), None)
            .expect("select calc-2"),
        ShellActionOutcome::None
    );
    assert!(matches!(
        shell
            .dispatch_action(ShellAction::ConfirmSwitch, None)
            .expect("switch to calc-2"),
        ShellActionOutcome::ActivateView { .. }
    ));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

    assert!(calc2.shell.app().can_paste());
    assert_eq!(
        probes::check(&PASTE_PROBES).unwrap_err().entries,
        PASTE_PROBES
    );

    // 6. Paste into calc-2 Formula input and CommandPalette query TextInput.
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_V,
    );
    assert_eq!(calc2.input_line_record(), "input 42 cursor 2");

    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_P,
    );
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_V,
    );
    assert_eq!(
        calc2
            .shell
            .app()
            .active_palette()
            .expect("palette open")
            .query()
            .text(),
        "42"
    );
    let _ = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        None,
        HID_KEY_ESC,
    );

    // 7. Verify all 5 client/framework clipboard probes, baseline probes, and server probes.
    assert_eq!(probes::check(&COPY_PROBES), Ok(()));
    assert_eq!(probes::check(&PASTE_PROBES), Ok(()));
    assert_eq!(probes::check(&BASELINE_CLIENT_PROBES), Ok(()));

    let server_probes = srv.lock().unwrap().get_probes();
    assert!(
        server_probes.iter().any(|p| p == "kosmo-clipboard::step"),
        "server probes must include kosmo-clipboard::step: {server_probes:?}"
    );
    assert!(
        server_probes.iter().any(|p| p == "kosmo-focus::step"),
        "server probes must include kosmo-focus::step: {server_probes:?}"
    );

    shell.close_command_palette();
    shell.close_context_menu();
    shell.close_system_dialog();
    drop(shell);
    calc1.shutdown_cleanly();
    calc2.shutdown_cleanly();
    assert!(srv.lock().unwrap().stop().success());
}
