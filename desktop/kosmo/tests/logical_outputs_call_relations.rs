//! End-to-end call-relation verification for logical output management driven
//! from the Shell Command Palette through `kosmo-shell`, `kosmo-client`,
//! `kosmo-server` (`kosmo-scene`, `kosmo-focus`, `kosmo-compositor`), and back
//! to a subscribed `DisplayBackend` (`kosmo-backend-display::subscribe_output_updates`).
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
use kosmo_sdk::kosmo_ui::KeyMapProfile;

use shell_support::{
    CalcClient, HID_KEY_ENTER, HID_KEY_M, OUTPUT_HEIGHT, OUTPUT_WIDTH, ServerProcess,
    TRUSTED_BAR_HEIGHT, connect_shell_at, drive_quiescent, inject_key_chord, sync_shell_and_commit,
    type_expression,
};

const HID_KEY_A: u16 = 0x0004;
const HID_KEY_D: u16 = 0x0007;
const HID_KEY_E: u16 = 0x0008;
const HID_KEY_R: u16 = 0x0015;

/// Client-side new probes introduced for logical output subscription and
/// shell-driven add/remove execution (sorted).
const NEW_CLIENT_PROBES: [&str; 4] = [
    "kosmo-backend-display::subscribe_output_updates",
    "kosmo-client::add_logical_output",
    "kosmo-client::remove_logical_output",
    "kosmo-shell::execute_output_command",
];

/// Server-side new probes verified via `CMD_GET_PROBES` (sorted).
const NEW_SERVER_PROBES: [&str; 2] = [
    "kosmo-server::add_logical_output",
    "kosmo-server::remove_logical_output",
];

/// Existing server-side call-chain probes verified via `CMD_GET_PROBES`.
const EXISTING_SERVER_CHAIN_PROBES: [&str; 3] = [
    "kosmo-compositor::step_slice",
    "kosmo-focus::step",
    "kosmo-scene::step",
];

#[test]
fn shell_palette_add_and_remove_logical_output_reach_all_client_and_server_probes() {
    // 1. Fresh process starts with an empty probe record: all 4 new client
    //    probes and `kosmo-ui::palette_execute` must be absent.
    assert!(probes::recorded().is_empty());
    assert_eq!(
        probes::check(&NEW_CLIENT_PROBES).unwrap_err().entries,
        NEW_CLIENT_PROBES
    );
    assert_eq!(
        probes::check(&["kosmo-ui::palette_execute"])
            .unwrap_err()
            .entries,
        ["kosmo-ui::palette_execute"]
    );

    // 2. Spawn call-probed headless display server and verify both new server
    //    probes are absent before any client connects or acts.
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
    let server_probes_initial = srv.lock().unwrap().get_probes();
    for probe_name in NEW_SERVER_PROBES {
        assert!(
            !server_probes_initial.iter().any(|p| p == probe_name),
            "server probe {probe_name} must be absent before action: {server_probes_initial:?}"
        );
    }

    // 3. Connect ShellClient and CalcClient; all 6 new probes remain absent
    //    until subscription and palette actions occur.
    let mut shell = connect_shell_at(&srv, &shell_path, TRUSTED_BAR_HEIGHT);
    shell.register_launch("calc-1");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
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

    assert_eq!(
        probes::check(&NEW_CLIENT_PROBES).unwrap_err().entries,
        NEW_CLIENT_PROBES
    );
    let server_probes_pre_action = srv.lock().unwrap().get_probes();
    for probe_name in NEW_SERVER_PROBES {
        assert!(
            !server_probes_pre_action.iter().any(|p| p == probe_name),
            "server probe {probe_name} must remain absent before palette execution"
        );
    }

    // 4. Subscribe calc-1 to Output updates -> only `subscribe_output_updates` fires.
    calc1
        .subscribe_output_updates()
        .expect("subscribe calc-1 output updates");
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert_eq!(
        probes::check(&["kosmo-backend-display::subscribe_output_updates"]),
        Ok(())
    );
    assert_eq!(
        probes::check(&[
            "kosmo-client::add_logical_output",
            "kosmo-client::remove_logical_output",
            "kosmo-shell::execute_output_command",
        ])
        .unwrap_err()
        .entries,
        [
            "kosmo-client::add_logical_output",
            "kosmo-client::remove_logical_output",
            "kosmo-shell::execute_output_command",
        ]
    );

    // 5. Open Shell Command Palette, filter "add", execute "Add Logical Output".
    shell
        .open_command_palette(KeyMapProfile::Host, (40, 0), (360, 160), None)
        .expect("open shell palette for add");
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(shell.palette_server_focused());
    for code in [HID_KEY_A, HID_KEY_D, HID_KEY_D, HID_KEY_ENTER] {
        t = inject_key_chord(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, None, code);
    }
    assert_eq!(shell.state().output_count(), 2);
    assert_eq!(calc1.backend.known_output_count(), 2);
    assert_eq!(calc1.backend.caps_changed_delivered(), 1);
    assert_eq!(
        probes::check(&[
            "kosmo-backend-display::subscribe_output_updates",
            "kosmo-client::add_logical_output",
            "kosmo-shell::execute_output_command",
            "kosmo-ui::palette_execute",
        ]),
        Ok(())
    );
    assert!(
        probes::check(&["kosmo-client::remove_logical_output"]).is_err(),
        "remove_logical_output probe must stay absent before removal"
    );
    let server_probes_after_add = srv.lock().unwrap().get_probes();
    assert!(
        server_probes_after_add
            .iter()
            .any(|p| p == "kosmo-server::add_logical_output"),
        "missing kosmo-server::add_logical_output after add: {server_probes_after_add:?}"
    );
    assert!(
        !server_probes_after_add
            .iter()
            .any(|p| p == "kosmo-server::remove_logical_output"),
        "kosmo-server::remove_logical_output must stay absent before removal"
    );

    // 6. Reopen Shell Command Palette, filter "rem", execute "Remove Logical Output".
    shell
        .open_command_palette(KeyMapProfile::Host, (40, 0), (360, 160), None)
        .expect("open shell palette for remove");
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(shell.palette_server_focused());
    for code in [HID_KEY_R, HID_KEY_E, HID_KEY_M, HID_KEY_ENTER] {
        t = inject_key_chord(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, None, code);
    }
    assert_eq!(shell.state().output_count(), 1);
    assert_eq!(calc1.backend.known_output_count(), 1);
    assert_eq!(calc1.backend.caps_changed_delivered(), 2);

    // 7. Assert all 6 new probes and all 4 existing call-chain probes fired.
    let server_probes_final = srv.lock().unwrap().get_probes();
    for probe_name in NEW_SERVER_PROBES
        .iter()
        .chain(EXISTING_SERVER_CHAIN_PROBES.iter())
    {
        assert!(
            server_probes_final.iter().any(|p| p == probe_name),
            "missing expected server probe {probe_name}: {server_probes_final:?}"
        );
    }
    assert_eq!(probes::check(&NEW_CLIENT_PROBES), Ok(()));
    assert_eq!(probes::check(&["kosmo-ui::palette_execute"]), Ok(()));

    shell.close_command_palette();
    drop(shell);
    calc1.shutdown_cleanly();
    assert!(srv.lock().unwrap().stop().success());
}
