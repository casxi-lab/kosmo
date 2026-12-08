//! Cross-process fault-injection tests for four-state application lifecycle
//! presentation (`Starting`, `Running`, `Unresponsive`, `Exited`),
//! non-blocking switching away from an unresponsive foreground client, and
//! rejection of `ShellLayer::Trusted` placement requests.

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
use kosmo_shell::{
    AppLifecycleState, DEFAULT_STATUS_BAR_HEIGHT, ShellAction, ShellActionOutcome, ShellError,
    StatusPresentation,
};

use shell_support::{
    CalcClient, FaultClient, OUTPUT_HEIGHT, OUTPUT_WIDTH, SHELL_PEER_ID, ServerPixels,
    ServerProcess, UNRESPONSIVE_TIMEOUT_NS, connect_shell, drive_quiescent, gated_plan,
    sync_shell_and_commit, type_expression,
};

/// PeerId assigned to the first application client after the shell (`2 << 1 = 4`).
const FIRST_APP_PEER_ID: u64 = 4;
/// PeerId assigned to the second application client after the shell (`3 << 1 = 6`).
const SECOND_APP_PEER_ID: u64 = 6;
/// Application content area height below the 24 px status bar.
const APP_AREA_HEIGHT: u32 = OUTPUT_HEIGHT - DEFAULT_STATUS_BAR_HEIGHT;

#[derive(Debug, PartialEq, Eq)]
struct LifecycleCapture {
    records: Vec<Vec<String>>,
    pixels: Vec<ServerPixels>,
}

fn drive_fault_and_shell(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut kosmo_shell::ShellClient<kosmo_sdk::kosmo_client::HostClientTransport>,
    fault: Option<&mut FaultClient>,
    extra_msgs: u64,
) {
    let mut fault = fault;
    let mut shell_dirty = false;
    for _ in 0..2048 {
        let sh_msgs = shell.session().transport().messages_sent();
        let fc_msgs = fault.as_ref().map_or(0, |f| f.messages_sent());
        let (req_delta, evt_delta) = server
            .lock()
            .unwrap()
            .step_wait(extra_msgs + sh_msgs + fc_msgs);
        let mut any_progress = req_delta > 0 || evt_delta > 0;

        if let Some(fc) = fault.as_deref_mut() {
            if fc.drain() {
                any_progress = true;
            }
            if !fc.is_commit_released() {
                any_progress = true;
            }
        }

        let events = shell.poll_events().expect("shell poll_events");
        if events > 0 {
            shell_dirty = true;
            any_progress = true;
        }
        if shell_dirty
            && shell
                .render_and_commit(None)
                .expect("shell render_and_commit")
        {
            shell_dirty = false;
            any_progress = true;
        }
        if !shell.is_commit_released() {
            any_progress = true;
        }

        let sh_msgs_after = shell.session().transport().messages_sent();
        let fc_msgs_after = fault.as_ref().map_or(0, |f| f.messages_sent());
        if sh_msgs_after != sh_msgs || fc_msgs_after != fc_msgs {
            any_progress = true;
        }

        if !any_progress && !shell_dirty {
            return;
        }
    }
    panic!("fault client and shell did not reach quiescence");
}

#[test]
fn lc01_starting_state_presented_while_view_creation_delayed() {
    let run_once = || -> LifecycleCapture {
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
        let cold_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("cold-start scanout");

        // Register launch and connect client A, delaying CreateAppView.
        shell.register_launch("app-a");
        let mut client_a = FaultClient::connect_delayed_view(&srv, &sock_path);
        sync_shell_and_commit(&srv, &mut shell);
        drive_fault_and_shell(&srv, &mut shell, Some(&mut client_a), 0);

        assert_eq!(
            shell.state().app("app-a").map(|e| e.state),
            Some(AppLifecycleState::Starting)
        );
        assert_eq!(shell.state().presentation(), StatusPresentation::Starting);
        assert!(shell.state().status_text().contains("starting app-a"));
        assert!(
            shell
                .record()
                .iter()
                .any(|l| l == "app app-a state=starting view=none session=none")
        );

        let starting_record = shell.record();
        let starting_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("starting scanout");
        assert_ne!(starting_px.sha256, cold_px.sha256);

        assert!(srv.lock().unwrap().stop().success());
        LifecycleCapture {
            records: vec![starting_record],
            pixels: vec![cold_px, starting_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn lc02_running_state_presented_after_view_commit_and_pong() {
    let run_once = || -> LifecycleCapture {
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
        shell.register_launch("app-a");
        let mut client_a = FaultClient::connect_delayed_view(&srv, &sock_path);
        sync_shell_and_commit(&srv, &mut shell);
        let starting_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("starting scanout");

        // Lift startup delay: create AppView and commit initial frame.
        client_a.create_view_and_commit(OUTPUT_WIDTH, APP_AREA_HEIGHT, [48, 128, 192]);
        drive_fault_and_shell(&srv, &mut shell, Some(&mut client_a), 0);

        // Probe liveness via Session.Ping -> automatic Session.Pong in drain_events().
        let ping_sent = srv.lock().unwrap().ping_session(FIRST_APP_PEER_ID, true);
        assert!(ping_sent.found && ping_sent.sent);
        assert_eq!(ping_sent.pending_count, 1);

        drive_fault_and_shell(&srv, &mut shell, Some(&mut client_a), 0);

        let ping_after = srv.lock().unwrap().ping_session(FIRST_APP_PEER_ID, false);
        assert!(ping_after.found && !ping_after.sent);
        assert_eq!(ping_after.pending_count, 0);
        assert_eq!(ping_after.oldest_age_ns, 0);

        assert_eq!(
            shell.state().app("app-a").map(|e| e.state),
            Some(AppLifecycleState::Running)
        );
        assert_eq!(shell.state().presentation(), StatusPresentation::Running);
        assert!(shell.state().status_text().contains("app-a [running]"));

        let running_record = shell.record();
        let running_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("running scanout");
        assert_ne!(running_px.sha256, starting_px.sha256);

        assert!(srv.lock().unwrap().stop().success());
        LifecycleCapture {
            records: vec![running_record],
            pixels: vec![starting_px, running_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn lc03_unresponsive_state_presented_after_ping_timeout() {
    let run_once = || -> LifecycleCapture {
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
        shell.register_launch("app-a");
        let mut client_a = FaultClient::connect_delayed_view(&srv, &sock_path);
        client_a.create_view_and_commit(OUTPUT_WIDTH, APP_AREA_HEIGHT, [48, 128, 192]);
        drive_fault_and_shell(&srv, &mut shell, Some(&mut client_a), 0);
        let running_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("running scanout");

        // Freeze client A: stop reading its socket so Session.Ping goes unanswered.
        let frozen_a_msgs = client_a.messages_sent();
        let ping_sent = srv.lock().unwrap().ping_session(FIRST_APP_PEER_ID, true);
        assert!(ping_sent.found && ping_sent.sent);
        assert_eq!(ping_sent.pending_count, 1);

        // Advance virtual clock beyond UNRESPONSIVE_TIMEOUT_NS without sleeping.
        srv.lock()
            .unwrap()
            .advance_time(UNRESPONSIVE_TIMEOUT_NS + 100_000_000);

        let ping_timeout = srv.lock().unwrap().ping_session(FIRST_APP_PEER_ID, false);
        assert!(ping_timeout.found && !ping_timeout.sent);
        assert!(ping_timeout.pending_count >= 1);
        assert!(
            ping_timeout.oldest_age_ns >= UNRESPONSIVE_TIMEOUT_NS,
            "expected oldest_age_ns >= {UNRESPONSIVE_TIMEOUT_NS}, got {ping_timeout:?}"
        );

        // Server keeps the unresponsive client session open without blocking.
        let q = srv.lock().unwrap().query_session(FIRST_APP_PEER_ID);
        assert!(!q.is_closed);

        // Report liveness failure to shell and commit updated alert status bar.
        assert!(shell.report_liveness("app-a", false));
        sync_shell_and_commit(&srv, &mut shell);
        drive_fault_and_shell(&srv, &mut shell, None, frozen_a_msgs);

        assert_eq!(
            shell.state().app("app-a").map(|e| e.state),
            Some(AppLifecycleState::Unresponsive)
        );
        assert_eq!(
            shell.state().presentation(),
            StatusPresentation::Unresponsive
        );
        assert!(shell.state().status_text().contains("app-a [unresponsive]"));

        let unresponsive_record = shell.record();
        let unresponsive_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("unresponsive scanout");
        assert_ne!(unresponsive_px.sha256, running_px.sha256);

        assert!(srv.lock().unwrap().stop().success());
        drop(client_a);
        LifecycleCapture {
            records: vec![unresponsive_record],
            pixels: vec![running_px, unresponsive_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn lc04_exited_state_presented_after_client_disconnect() {
    let run_once = || -> LifecycleCapture {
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
        shell.register_launch("app-a");
        let mut client_a = FaultClient::connect_delayed_view(&srv, &sock_path);
        client_a.create_view_and_commit(OUTPUT_WIDTH, APP_AREA_HEIGHT, [48, 128, 192]);
        drive_fault_and_shell(&srv, &mut shell, Some(&mut client_a), 0);

        assert!(shell.report_liveness("app-a", false));
        sync_shell_and_commit(&srv, &mut shell);
        let unresponsive_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("unresponsive scanout");

        // Disconnect client A and wait until the server observes socket EOF and broadcasts ViewDisappeared.
        let closed_a_msgs = client_a.messages_sent();
        drop(client_a);

        let mut exited = false;
        for _ in 0..10_000 {
            let _ = srv.lock().unwrap().step_now();
            let _ = shell.poll_events().expect("poll after disconnect");
            if shell.state().app("app-a").map(|e| e.state) == Some(AppLifecycleState::Exited)
                && shell.state().active_view().is_none()
            {
                exited = true;
                break;
            }
            std::thread::yield_now();
        }
        assert!(exited, "timed out waiting for ViewDisappeared");
        sync_shell_and_commit(&srv, &mut shell);
        drive_fault_and_shell(&srv, &mut shell, None, closed_a_msgs);

        let q = srv.lock().unwrap().query_session(FIRST_APP_PEER_ID);
        assert!(q.is_closed, "expected disconnected client A closed: {q:?}");
        assert_eq!(
            shell.state().app("app-a").map(|e| e.state),
            Some(AppLifecycleState::Exited)
        );
        assert_eq!(shell.state().presentation(), StatusPresentation::Exited);
        assert_eq!(shell.state().active_view(), None);
        assert!(shell.state().status_text().contains("exited app-a | ready"));

        let exited_record = shell.record();
        let exited_px = srv.lock().unwrap().read_back(0, 0).expect("exited scanout");
        assert_ne!(exited_px.sha256, unresponsive_px.sha256);

        assert!(srv.lock().unwrap().stop().success());
        LifecycleCapture {
            records: vec![exited_record],
            pixels: vec![unresponsive_px, exited_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn lc05_unresponsive_client_does_not_block_shell_switch() {
    let run_once = || -> LifecycleCapture {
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

        // Launch real kosmo-calc client B (PeerId = 4).
        shell.register_launch("calc-b");
        let mut calc_b =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc_b], 0);
        let view_b = shell
            .state()
            .app_view_id("calc-b")
            .expect("calc-b live view");

        // Launch fault client A (PeerId = 6) so A takes the foreground over calc-b.
        shell.register_launch("app-a");
        let mut client_a = FaultClient::connect_delayed_view(&srv, &sock_path);
        client_a.create_view_and_commit(OUTPUT_WIDTH, APP_AREA_HEIGHT, [192, 96, 48]);
        let mut a_msgs = client_a.messages_sent();
        for _ in 0..256 {
            drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc_b], a_msgs);
            let _ = client_a.drain();
            a_msgs = client_a.messages_sent();
            if client_a.is_commit_released()
                && shell.state().active_app().map(|e| e.app_id.as_str()) == Some("app-a")
            {
                break;
            }
        }
        assert_eq!(
            shell.state().active_app().map(|e| e.app_id.as_str()),
            Some("app-a")
        );

        // Freeze foreground client A, send Session.Ping, and advance past timeout.
        let frozen_a_msgs = client_a.messages_sent();
        let ping_sent = srv.lock().unwrap().ping_session(SECOND_APP_PEER_ID, true);
        assert!(ping_sent.found && ping_sent.sent);
        let mut t = UNRESPONSIVE_TIMEOUT_NS + 100_000_000;
        srv.lock().unwrap().advance_time(t);
        calc_b.set_clock(t);
        let ping_timeout = srv.lock().unwrap().ping_session(SECOND_APP_PEER_ID, false);
        assert!(ping_timeout.found && ping_timeout.pending_count >= 1);
        assert!(ping_timeout.oldest_age_ns >= UNRESPONSIVE_TIMEOUT_NS);

        assert!(shell.report_liveness("app-a", false));
        sync_shell_and_commit(&srv, &mut shell);
        let gen_before = shell.state().focus_gen();
        let unresponsive_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("unresponsive foreground scanout");

        // While client A stays completely frozen, switch to calc-b through the non-trusted menu.
        assert_eq!(
            shell
                .dispatch_action(ShellAction::OpenMenu, None)
                .expect("open menu"),
            ShellActionOutcome::None
        );
        assert_eq!(
            shell
                .dispatch_action(ShellAction::SelectApp("calc-b".to_owned()), None)
                .expect("select calc-b"),
            ShellActionOutcome::None
        );
        assert_eq!(
            shell
                .dispatch_action(ShellAction::ConfirmSwitch, None)
                .expect("confirm switch to calc-b"),
            ShellActionOutcome::ActivateView {
                app_id: "calc-b".to_owned(),
                view_id: view_b,
            }
        );
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc_b], frozen_a_msgs);
        sync_shell_and_commit(&srv, &mut shell);

        assert!(
            shell.state().focus_gen() > gen_before,
            "focus_gen must advance when switching away from unresponsive client"
        );
        assert_eq!(shell.state().active_view(), Some(view_b));
        assert_eq!(
            shell.state().active_app().map(|e| e.app_id.as_str()),
            Some("calc-b")
        );

        // Type 3*4 and execute in calc-b while client A remains frozen and unread.
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc_b],
            frozen_a_msgs,
            t,
            "3*4",
            true,
        );
        let _ = t;
        calc_b.release_gate(0, Gate::Between(0));
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc_b], frozen_a_msgs);

        assert_eq!(calc_b.input_line_record(), "input 3*4 cursor 3");
        assert_eq!(calc_b.finished_reports(), vec![(1, None)]);
        assert_eq!(
            calc_b.result_record(),
            "result value (source 3, settings 0): 12"
        );

        // Confirm client A still never answered the ping.
        let ping_still = srv.lock().unwrap().ping_session(SECOND_APP_PEER_ID, false);
        assert!(ping_still.found && ping_still.pending_count >= 1);

        let calc_b_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("switched calc-b scanout");
        assert_ne!(calc_b_px.sha256, unresponsive_px.sha256);

        let shell_rec = shell.record();
        let calc_b_rec = calc_b.shell.app().record();
        assert!(srv.lock().unwrap().stop().success());
        drop(client_a);
        LifecycleCapture {
            records: vec![shell_rec, calc_b_rec],
            pixels: vec![unresponsive_px, calc_b_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn tr01_shell_trusted_layer_placement_rejected_without_closing() {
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
    shell.register_launch("calc-1");
    let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);

    shell.register_launch("calc-2");
    let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    sync_shell_and_commit(&srv, &mut shell);

    let record_before = shell.record();
    let pixels_before = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("scanout before trusted placement request");

    // Attempt to place the shell surface in the server-reserved Trusted layer.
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

    // Shell session must stay alive and untampered.
    let q = srv.lock().unwrap().query_session(SHELL_PEER_ID);
    assert!(
        !q.is_closed,
        "shell session must remain open after Class A denial: {q:?}"
    );
    assert_eq!(shell.record(), record_before);
    let pixels_after_reject = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("scanout after trusted placement rejection");
    assert_eq!(pixels_after_reject, pixels_before);

    // Shell remains fully operational: subsequent render_and_commit and switching succeed.
    sync_shell_and_commit(&srv, &mut shell);
    let view1 = shell.state().app_view_id("calc-1").expect("calc-1 view id");
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open menu after rejection"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp("calc-1".to_owned()), None)
            .expect("select calc-1 after rejection"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::ConfirmSwitch, None)
            .expect("switch to calc-1 after rejection"),
        ShellActionOutcome::ActivateView {
            app_id: "calc-1".to_owned(),
            view_id: view1,
        }
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    assert_eq!(shell.state().active_view(), Some(view1));

    assert!(srv.lock().unwrap().stop().success());
}
