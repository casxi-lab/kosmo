//! Call relations across the graphical shell and desktop environment:
//! driving a real cross-process headless display server with `ShellClient`,
//! two `kosmo-calc` clients, and a fault-injectable liveness client exercises
//! all 10 public `kosmo-shell` entries (`kosmo-shell::*`) through genuine
//! end-to-end interactions.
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
use kosmo_sdk::kosmo_jobs::StopReason;
use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_shell::{
    AppLifecycleState, DEFAULT_STATUS_BAR_HEIGHT, ShellAction, ShellActionOutcome, ShellError,
    ShellPanelMode, StatusPresentation,
};

use shell_support::{
    CalcClient, FaultClient, OUTPUT_HEIGHT, OUTPUT_WIDTH, SHELL_PEER_ID, ServerProcess,
    UNRESPONSIVE_TIMEOUT_NS, connect_shell, drive_quiescent, gated_plan, sync_shell_and_commit,
    type_expression,
};

/// Application content area height below the 24 px status bar.
const APP_AREA_HEIGHT: u32 = OUTPUT_HEIGHT - DEFAULT_STATUS_BAR_HEIGHT;

/// The 10 public `kosmo-shell` entries with call probes, in lexicographical
/// order.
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

#[test]
fn desktop_shell_end_to_end_reaches_all_ten_shell_call_probes() {
    // 1. Before running the scenario, no probes are recorded in this process.
    assert!(probes::recorded().is_empty());
    let before = probes::check(&DESKTOP_SHELL_ENTRIES).unwrap_err();
    assert_eq!(before.entries, DESKTOP_SHELL_ENTRIES);
    assert!(
        !probes::recorded()
            .iter()
            .any(|entry| entry.starts_with("kosmo-shell::")),
        "process must start with no kosmo-shell probes recorded"
    );

    // 2. Spawn step-mode headless server and connect the privileged shell client.
    //    Reaches: connect, render_and_commit, render, poll_events.
    let srv = Arc::new(Mutex::new(ServerProcess::spawn(
        OUTPUT_WIDTH,
        OUTPUT_HEIGHT,
        1,
    )));
    let (sock_path, shell_path) = {
        let s = srv.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };

    let mut shell = connect_shell(&srv, &shell_path);
    assert_eq!(shell.state().presentation(), StatusPresentation::Empty);

    // 3. Launch two calculators and verify ViewAppeared / ActiveViewChanged routing.
    //    Reaches: apply_extension_event.
    shell.register_launch("calc-1");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc1 = CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t3")]);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("calc-1")
    );

    let mut t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        0,
        "1+2",
        false,
    );
    assert_eq!(calc1.input_line_record(), "input 1+2 cursor 3");

    shell.register_launch("calc-2");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc2 = CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("calc-2")
    );

    t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        "3*4",
        false,
    );
    assert_eq!(calc2.input_line_record(), "input 3*4 cursor 3");

    // 4. Switch back to calc-1 via the non-trusted shell entry menu and type input.
    //    Reaches: handle_action.
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open entry menu"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp("calc-1".to_owned()), None)
            .expect("select calc-1"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell.state().panel_mode(),
        &ShellPanelMode::EntryMenu {
            selected_app: Some("calc-1".to_owned()),
        }
    );
    let view1 = shell.state().app_view_id("calc-1").expect("calc-1 view id");
    assert_eq!(
        shell
            .dispatch_action(ShellAction::ConfirmSwitch, None)
            .expect("confirm switch to calc-1"),
        ShellActionOutcome::ActivateView {
            app_id: "calc-1".to_owned(),
            view_id: view1,
        }
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);
    assert_eq!(shell.state().active_view(), Some(view1));
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("calc-1")
    );

    t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        "+5",
        false,
    );
    assert_eq!(calc1.input_line_record(), "input 1+2+5 cursor 5");
    assert_eq!(calc2.input_line_record(), "input 3*4 cursor 3");

    // 5. Switch back to calc-2 via ShellClient::activate_app and submit its job.
    //    Reaches: activate_app.
    let gen_before_activate = shell.state().focus_gen();
    let view2 = shell.state().app_view_id("calc-2").expect("calc-2 view id");
    assert!(
        shell
            .activate_app("calc-2", None)
            .expect("activate_app calc-2"),
        "calc-2 must have a live view to activate"
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);
    assert!(
        shell.state().focus_gen() > gen_before_activate,
        "activate_app must advance focus_gen"
    );
    assert_eq!(shell.state().active_view(), Some(view2));
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("calc-2")
    );

    t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        0,
        t,
        "",
        true,
    );
    assert_eq!(calc2.shell.port().unfinished(), 1);
    assert!(!calc2.was_cancelled(0));

    // 6. Cancel focused calc-2's pending job through OpenMenu -> ConfirmStop.
    //    Reaches: request_stop (and StopReported via apply_extension_event).
    let calc2_sid = shell
        .state()
        .app("calc-2")
        .and_then(|entry| entry.session_id)
        .expect("calc-2 bound session_id");
    assert_ne!(calc2_sid, 0);

    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open menu for stop"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::ConfirmStop, None)
            .expect("confirm stop for calc-2"),
        ShellActionOutcome::RequestStop {
            app_id: "calc-2".to_owned(),
            session_id: calc2_sid,
        }
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert!(calc2.was_cancelled(0));
    assert!(
        shell.state().status_text().contains("stop#1=accepted"),
        "expected stop#1=accepted in {:?}",
        shell.state().status_text()
    );

    calc2.release_gate(0, Gate::Between(0));
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);
    assert_eq!(
        calc2.finished_reports(),
        vec![(0, Some(StopReason::Cancellation))]
    );

    // 7. Inject a frozen-client liveness fault using CMD_PING_SESSION and the
    //    virtual clock, then update the shell status bar via report_liveness.
    //    Reaches: report_liveness.
    shell.register_launch("app-fault");
    let mut fault_client = FaultClient::connect_delayed_view(&srv, &sock_path);
    fault_client.create_view_and_commit(OUTPUT_WIDTH, APP_AREA_HEIGHT, [192, 96, 48]);
    let mut fault_msgs = fault_client.messages_sent();
    for _ in 0..256 {
        drive_quiescent(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            fault_msgs,
        );
        let _ = fault_client.drain();
        fault_msgs = fault_client.messages_sent();
        if fault_client.is_commit_released()
            && shell.state().active_app().map(|e| e.app_id.as_str()) == Some("app-fault")
        {
            break;
        }
    }
    assert!(fault_client.is_commit_released());
    assert_eq!(
        shell.state().active_app().map(|e| e.app_id.as_str()),
        Some("app-fault")
    );
    let fault_peer_id = shell
        .state()
        .app("app-fault")
        .and_then(|e| e.session_id)
        .expect("app-fault bound session_id");
    assert_ne!(fault_peer_id, 0);

    // Freeze fault_client and verify ping ages past UNRESPONSIVE_TIMEOUT_NS.
    let frozen_fault_msgs = fault_client.messages_sent();
    let ping_sent = srv.lock().unwrap().ping_session(fault_peer_id, true);
    assert!(ping_sent.found && ping_sent.sent);
    assert_eq!(ping_sent.pending_count, 1);

    let t_timeout = t + UNRESPONSIVE_TIMEOUT_NS + 100_000_000;
    srv.lock().unwrap().advance_time(t_timeout);
    calc1.set_clock(t_timeout);
    calc2.set_clock(t_timeout);

    let ping_timeout = srv.lock().unwrap().ping_session(fault_peer_id, false);
    assert!(ping_timeout.found && !ping_timeout.sent);
    assert!(ping_timeout.pending_count >= 1);
    assert!(
        ping_timeout.oldest_age_ns >= UNRESPONSIVE_TIMEOUT_NS,
        "expected oldest_age_ns >= {UNRESPONSIVE_TIMEOUT_NS}, got {ping_timeout:?}"
    );

    assert!(shell.report_liveness("app-fault", false));
    sync_shell_and_commit(&srv, &mut shell);
    drive_quiescent(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1, &mut calc2],
        frozen_fault_msgs,
    );
    assert_eq!(
        shell.state().app("app-fault").map(|e| e.state),
        Some(AppLifecycleState::Unresponsive)
    );
    assert_eq!(
        shell.state().presentation(),
        StatusPresentation::Unresponsive
    );
    assert!(
        shell
            .state()
            .status_text()
            .contains("app-fault [unresponsive]")
    );

    // 8. Request ShellLayer::Trusted placement and verify Class A rejection
    //    without closing the shell session.
    //    Reaches: set_placement.
    let err = shell
        .set_placement(
            ShellLayer::Trusted,
            0,
            0,
            OUTPUT_WIDTH,
            DEFAULT_STATUS_BAR_HEIGHT,
            None,
        )
        .expect_err("server must reject ShellLayer::Trusted placement");
    match err {
        ShellError::Client(ClientError::CallRejected { status, detail }) => {
            assert_eq!(status.code(), 3, "expected PermissionDenied wire code 3");
            assert_eq!(format!("{status:?}"), "Error(PermissionDenied)");
            assert_eq!(
                detail, 0x0101,
                "expected ShellSurface interface id 0x0101 in detail"
            );
        }
        other => panic!("expected PermissionDenied CallRejected, got {other:?}"),
    }
    let shell_query = srv.lock().unwrap().query_session(SHELL_PEER_ID);
    assert!(
        !shell_query.is_closed,
        "shell session must stay alive after Trusted layer denial: {shell_query:?}"
    );
    sync_shell_and_commit(&srv, &mut shell);

    // 9. Cleanly stop the server and drop clients.
    assert!(srv.lock().unwrap().stop().success());
    drop(fault_client);
    drop(calc2);
    drop(calc1);
    drop(shell);

    // 10. Assert all 10 kosmo-shell probes were recorded, with exact match.
    assert_eq!(probes::check(&DESKTOP_SHELL_ENTRIES), Ok(()));
    let shell_probes: Vec<&str> = probes::recorded()
        .into_iter()
        .filter(|entry| entry.starts_with("kosmo-shell::"))
        .collect();
    assert_eq!(shell_probes, DESKTOP_SHELL_ENTRIES);
}
