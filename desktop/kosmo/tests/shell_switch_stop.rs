//! Cross-process end-to-end tests for multi-calculator switching, stale focus
//! generation rejection, non-trusted switch/stop entries, hardware stop-key
//! routing, and unresponsive-shell fault tolerance.

#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod shell_support;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use kosmo_sdk::kosmo_jobs::StopReason;
use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_platform::{PlatformEvent, PlatformTestHooks, Stamp};
use kosmo_sdk::kosmo_types::{HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
use kosmo_shell::{ShellAction, ShellActionOutcome, ShellPanelMode};

use shell_support::{
    CalcClient, HID_KEY_9, HID_PAGE_KEYBOARD, OUTPUT_HEIGHT, OUTPUT_WIDTH, SHELL_PEER_ID,
    ServerPixels, ServerProcess, connect_shell, drive_quiescent, gated_plan, inject_stop_key_f12,
    sync_shell_and_commit, type_expression,
};

#[derive(Debug, PartialEq, Eq)]
struct RunCapture {
    records: Vec<Vec<String>>,
    pixels: Vec<ServerPixels>,
}

fn switch_via_menu(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut kosmo_shell::ShellClient<kosmo_sdk::kosmo_client::HostClientTransport>,
    calcs: &mut [&mut CalcClient],
    target_app: &str,
) -> u64 {
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open menu"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp(target_app.to_owned()), None)
            .expect("select target app"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell.state().panel_mode(),
        &ShellPanelMode::EntryMenu {
            selected_app: Some(target_app.to_owned()),
        }
    );
    let outcome = shell
        .dispatch_action(ShellAction::ConfirmSwitch, None)
        .expect("confirm switch");
    let view_id = match outcome {
        ShellActionOutcome::ActivateView { app_id, view_id } => {
            assert_eq!(app_id, target_app);
            view_id
        }
        other => panic!("expected ActivateView outcome, got {other:?}"),
    };
    assert_eq!(shell.state().panel_mode(), &ShellPanelMode::Idle);
    drive_quiescent(server, Some(shell), calcs, 0);
    sync_shell_and_commit(server, shell);
    view_id
}

#[test]
fn sw01_two_calculators_launch_and_take_fullscreen() {
    let run_once = || -> RunCapture {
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
        let cold_record = shell.record();
        let cold_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("cold-start scanout");

        // Launch calc-1 and type 1+2.
        shell.register_launch("calc-1");
        sync_shell_and_commit(&srv, &mut shell);
        let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let g1 = shell.state().focus_gen();
        assert!(g1 >= 1, "expected positive focus_gen for calc-1, got {g1}");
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
        let calc1_snapshot = calc1.shell.app().scratchpad().line().clone();
        let calc1_record = shell.record();
        let calc1_px = srv.lock().unwrap().read_back(0, 0).expect("calc-1 scanout");

        // Launch calc-2: FullscreenPolicy shifts focus and visible view to calc-2.
        shell.register_launch("calc-2");
        sync_shell_and_commit(&srv, &mut shell);
        let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        let g2 = shell.state().focus_gen();
        assert!(
            g2 > g1,
            "expected calc-2 focus_gen ({g2}) > calc-1 focus_gen ({g1})"
        );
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
        let _ = t;
        assert_eq!(calc2.input_line_record(), "input 3*4 cursor 3");
        assert_eq!(
            *calc1.shell.app().scratchpad().line(),
            calc1_snapshot,
            "calc-1 EditBuffer must stay unpolluted while calc-2 receives input"
        );

        let calc2_record = shell.record();
        let calc2_px = srv.lock().unwrap().read_back(0, 0).expect("calc-2 scanout");

        let unique_digests: BTreeSet<[u8; 32]> = [cold_px.sha256, calc1_px.sha256, calc2_px.sha256]
            .into_iter()
            .collect();
        assert_eq!(
            unique_digests.len(),
            3,
            "cold-start, calc-1, and calc-2 scanout digests must all be distinct"
        );

        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![cold_record, calc1_record, calc2_record],
            pixels: vec![cold_px, calc1_px, calc2_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn sw02_shell_entry_menu_switches_back_to_first_calculator() {
    let run_once = || -> RunCapture {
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
        let mut t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1],
            0,
            0,
            "1+2",
            false,
        );

        shell.register_launch("calc-2");
        let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "3*4",
            false,
        );
        let g2 = shell.state().focus_gen();
        let calc2_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("calc-2 focused scanout");
        let calc2_snapshot = calc2.shell.app().scratchpad().line().clone();

        // Switch back to calc-1 via the non-trusted shell entry menu.
        let view1 = switch_via_menu(&srv, &mut shell, &mut [&mut calc1, &mut calc2], "calc-1");
        let g3 = shell.state().focus_gen();
        assert!(g3 > g2, "expected focus_gen ({g3}) > ({g2}) after switch");
        assert_eq!(shell.state().active_view(), Some(view1));
        assert_eq!(
            shell.state().active_app().map(|e| e.app_id.as_str()),
            Some("calc-1")
        );
        let switched_record = shell.record();
        let switched_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("switched-to-calc-1 scanout");
        assert_ne!(switched_px.sha256, calc2_px.sha256);

        // Type +5: must route exclusively to calc-1.
        let _ = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "+5",
            false,
        );
        assert_eq!(calc1.input_line_record(), "input 1+2+5 cursor 5");
        assert_eq!(*calc2.shell.app().scratchpad().line(), calc2_snapshot);
        assert_eq!(calc2.input_line_record(), "input 3*4 cursor 3");

        let typed_record = shell.record();
        let typed_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("calc-1 after +5 scanout");
        assert_ne!(typed_px.sha256, switched_px.sha256);

        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![switched_record, typed_record],
            pixels: vec![calc2_px, switched_px, typed_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn sw03_shell_switches_to_second_calculator_and_evaluates() {
    let run_once = || -> RunCapture {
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
        let mut t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1],
            0,
            0,
            "1+2",
            false,
        );

        shell.register_launch("calc-2");
        let mut calc2 =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "3*4",
            false,
        );

        let _ = switch_via_menu(&srv, &mut shell, &mut [&mut calc1, &mut calc2], "calc-1");
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "+5",
            false,
        );
        let g3 = shell.state().focus_gen();
        let before_eval_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("before eval scanout");

        // Switch back to calc-2 and submit 3*4 via Execute.
        let view2 = switch_via_menu(&srv, &mut shell, &mut [&mut calc1, &mut calc2], "calc-2");
        let g4 = shell.state().focus_gen();
        assert!(g4 > g3, "expected focus_gen ({g4}) > ({g3})");
        assert_eq!(shell.state().active_view(), Some(view2));

        let _ = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "",
            true,
        );
        assert_eq!(calc2.shell.port().unfinished(), 1);
        calc2.release_gate(0, Gate::Between(0));
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

        assert_eq!(calc2.finished_reports(), vec![(1, None)]);
        assert_eq!(
            calc2.result_record(),
            "result value (source 3, settings 0): 12"
        );
        assert_eq!(calc1.input_line_record(), "input 1+2+5 cursor 5");
        assert_eq!(calc1.result_record(), "result -");

        let eval_px = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("after eval scanout");
        assert_ne!(eval_px.sha256, before_eval_px.sha256);

        let shell_rec = shell.record();
        let calc1_rec = calc1.shell.app().record();
        let calc2_rec = calc2.shell.app().record();
        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![shell_rec, calc1_rec, calc2_rec],
            pixels: vec![before_eval_px, eval_px],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn sw04_stale_focus_generation_event_dropped_after_switch() {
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

    let (g1_stamp, g1_holds) = calc1
        .shell
        .runtime()
        .focus(calc1.surface)
        .expect("calc-1 initial focus stamp");
    assert!(g1_holds);

    let t = type_expression(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        0,
        "1+2",
        false,
    );
    let snapshot_c1 = calc1.shell.app().scratchpad().line().clone();
    assert_eq!(calc1.input_line_record(), "input 1+2 cursor 3");

    // Launch calc-2 (g2 > g1), then switch back to calc-1 (g3 > g2) via shell entry menu.
    shell.register_launch("calc-2");
    let mut calc2 = CalcClient::connect(&srv, &sock_path, Vec::new());
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
    let (g2_stamp, g2_holds) = calc2
        .shell
        .runtime()
        .focus(calc2.surface)
        .expect("calc-2 focus stamp");
    assert!(g2_holds);
    assert!(g2_stamp.generation > g1_stamp.generation);

    let _ = switch_via_menu(&srv, &mut shell, &mut [&mut calc1, &mut calc2], "calc-1");
    let (g3_stamp, g3_holds) = calc1
        .shell
        .runtime()
        .focus(calc1.surface)
        .expect("calc-1 focus stamp after return");
    assert!(g3_holds);
    assert!(g3_stamp.generation > g2_stamp.generation);

    // Inject a stale-generation key carrying old stamp g1 into calc-1.
    let stale_stamp = Stamp::new(g1_stamp.epoch, g1_stamp.generation);
    let stale_key = KeyEvent {
        usage: HidUsage::new(HID_PAGE_KEYBOARD, HID_KEY_9),
        meaning: KeyMeaning::Char('9'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t + 500_000),
        synthetic: false,
    };
    calc1
        .backend
        .inject(PlatformEvent::Key {
            surface: calc1.surface,
            stamp: stale_stamp,
            event: stale_key,
        })
        .expect("inject stale-generation key");
    calc1.record_lines.clear();
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

    assert_eq!(calc1.shell.runtime().counts().dropped_generation, 1);
    assert!(
        calc1
            .record_lines
            .iter()
            .any(|line| line.contains("dropped generation")),
        "expected dropped generation entry in {:?}",
        calc1.record_lines
    );
    assert_eq!(
        *calc1.shell.app().scratchpad().line(),
        snapshot_c1,
        "stale-generation event must leave EditBuffer unchanged"
    );

    assert!(srv.lock().unwrap().stop().success());
}

#[test]
fn sw05_redundant_switch_to_focused_calculator_is_idempotent() {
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

    let gen_before = shell.state().focus_gen();
    let active_before = shell.state().active_view();
    let record_before = shell.record();
    let pixels_before = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("scanout before redundant switch");

    let view2 = switch_via_menu(&srv, &mut shell, &mut [&mut calc1, &mut calc2], "calc-2");
    assert_eq!(Some(view2), active_before);
    assert_eq!(shell.state().focus_gen(), gen_before);
    assert_eq!(shell.state().active_view(), active_before);
    assert_eq!(shell.record(), record_before);
    let pixels_after = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("scanout after redundant switch");
    assert_eq!(pixels_after, pixels_before);

    assert!(srv.lock().unwrap().stop().success());
}

#[test]
fn st01_shell_stop_entry_cancels_focused_job_with_feedback() {
    let run_once = || -> RunCapture {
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

        // Start calc-1 and suspend its job at Gate::Between(0).
        shell.register_launch("calc-1");
        let mut calc1 =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t3")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let mut t = type_expression(&srv, Some(&mut shell), &mut [&mut calc1], 0, 0, "1+2", true);
        assert_eq!(calc1.shell.port().unfinished(), 1);
        assert!(!calc1.was_cancelled(0));

        // Start calc-2 (takes focus) and suspend its job at Gate::Between(0).
        shell.register_launch("calc-2");
        let mut calc2 =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "3*4",
            true,
        );
        let _ = t;
        assert_eq!(calc2.shell.port().unfinished(), 1);
        assert!(!calc2.was_cancelled(0));

        sync_shell_and_commit(&srv, &mut shell);
        let px_before_stop = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout before stop");

        // Open non-trusted entry menu, verify menu presentation, and confirm stop for calc-2.
        assert_eq!(
            shell
                .dispatch_action(ShellAction::OpenMenu, None)
                .expect("open menu"),
            ShellActionOutcome::None
        );
        assert!(shell.state().status_text().contains("menu[target=calc-2]"));
        sync_shell_and_commit(&srv, &mut shell);
        let px_menu = srv.lock().unwrap().read_back(0, 0).expect("menu scanout");
        assert_ne!(px_menu.sha256, px_before_stop.sha256);

        let calc2_sid = shell
            .state()
            .app("calc-2")
            .and_then(|entry| entry.session_id)
            .expect("calc-2 must have a bound session_id");
        assert_ne!(calc2_sid, 0, "calc-2 session_id must be non-zero");

        let stop_outcome = shell
            .dispatch_action(ShellAction::ConfirmStop, None)
            .expect("confirm stop");
        assert_eq!(
            stop_outcome,
            ShellActionOutcome::RequestStop {
                app_id: "calc-2".to_owned(),
                session_id: calc2_sid,
            }
        );
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);

        assert!(calc2.was_cancelled(0), "focused calc-2 must be cancelled");
        assert!(
            !calc1.was_cancelled(0),
            "unfocused calc-1 must stay uncancelled"
        );

        assert!(
            shell.state().status_text().contains("stop#1=accepted"),
            "expected stop#1=accepted in {:?}",
            shell.state().status_text()
        );
        assert!(
            shell
                .record()
                .iter()
                .any(|line| line == "stop id=1 outcome=accepted"),
            "expected stop record line in {:?}",
            shell.record()
        );

        // Release both gates and drive both jobs to completion.
        calc1.release_gate(0, Gate::Between(0));
        calc2.release_gate(0, Gate::Between(0));
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        sync_shell_and_commit(&srv, &mut shell);

        assert_eq!(
            calc2.finished_reports(),
            vec![(0, Some(StopReason::Cancellation))]
        );
        assert_eq!(calc2.result_record(), "result -");
        assert!(
            calc2
                .shell
                .app()
                .record()
                .iter()
                .any(|l| l.contains("the job was cancelled"))
        );

        assert_eq!(calc1.finished_reports(), vec![(1, None)]);
        assert_eq!(
            calc1.result_record(),
            "result value (source 3, settings 0): 3"
        );

        let px_after_stop = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after stop");
        assert_ne!(px_after_stop.sha256, px_before_stop.sha256);
        assert_ne!(px_after_stop.sha256, px_menu.sha256);

        let shell_rec = shell.record();
        let calc2_rec = calc2.shell.app().record();
        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![shell_rec, calc2_rec],
            pixels: vec![px_before_stop, px_menu, px_after_stop],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn st02_hardware_stop_key_cancels_focused_job_with_feedback() {
    let run_once = || -> RunCapture {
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
        let mut calc1 =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t3")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let mut t = type_expression(&srv, Some(&mut shell), &mut [&mut calc1], 0, 0, "1+2", true);

        shell.register_launch("calc-2");
        let mut calc2 =
            CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1, &mut calc2],
            0,
            t,
            "3*4",
            true,
        );
        sync_shell_and_commit(&srv, &mut shell);
        let px_before = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout before F12");

        // Inject reserved hardware stop key F12 (Press + Release).
        let _ = inject_stop_key_f12(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0, t);

        assert!(calc2.was_cancelled(0));
        assert!(!calc1.was_cancelled(0));
        assert!(shell.state().status_text().contains("stop#1=accepted"));

        calc1.release_gate(0, Gate::Between(0));
        calc2.release_gate(0, Gate::Between(0));
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1, &mut calc2], 0);
        sync_shell_and_commit(&srv, &mut shell);

        assert_eq!(
            calc2.finished_reports(),
            vec![(0, Some(StopReason::Cancellation))]
        );
        assert_eq!(calc1.finished_reports(), vec![(1, None)]);
        assert_eq!(
            calc1.result_record(),
            "result value (source 3, settings 0): 3"
        );

        let px_after = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after F12");
        assert_ne!(px_after.sha256, px_before.sha256);

        let shell_rec = shell.record();
        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![shell_rec],
            pixels: vec![px_before, px_after],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn st03_unresponsive_shell_does_not_block_server_stop_key() {
    let srv = Arc::new(Mutex::new(ServerProcess::spawn(
        OUTPUT_WIDTH,
        OUTPUT_HEIGHT,
        1,
    )));
    let (sock_path, shell_path) = {
        let s = srv.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };

    // Connect shell and commit its initial frame, then freeze the shell completely
    // (never calling poll_events or reading <sock>.shell again).
    let frozen_shell = connect_shell(&srv, &shell_path);
    let frozen_shell_msgs = frozen_shell.session().transport().messages_sent();

    // Launch two calculators while the shell is frozen, queuing outbound ViewAppeared
    // and ActiveViewChanged events toward the unread shell socket.
    let mut calc1 = CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t3")]);
    drive_quiescent(&srv, None, &mut [&mut calc1], frozen_shell_msgs);
    let mut t = type_expression(
        &srv,
        None,
        &mut [&mut calc1],
        frozen_shell_msgs,
        0,
        "1+2",
        true,
    );
    assert_eq!(calc1.shell.port().unfinished(), 1);

    let mut calc2 = CalcClient::connect(&srv, &sock_path, vec![gated_plan("value\t3\t0\t0\t12")]);
    drive_quiescent(&srv, None, &mut [&mut calc1, &mut calc2], frozen_shell_msgs);
    t = type_expression(
        &srv,
        None,
        &mut [&mut calc1, &mut calc2],
        frozen_shell_msgs,
        t,
        "3*4",
        true,
    );
    assert_eq!(calc2.shell.port().unfinished(), 1);

    // Saturate the frozen shell's outbound ping queue (C_E = 64) until the server
    // reports backpressure/cap (sent == false) while the shell performs zero reads.
    let mut saturated = None;
    for _ in 0..=128 {
        let ping = srv.lock().unwrap().ping_session(SHELL_PEER_ID, true);
        assert!(
            ping.found,
            "frozen shell session must remain live: {ping:?}"
        );
        if !ping.sent {
            saturated = Some(ping);
            break;
        }
    }
    let saturated = saturated.expect("frozen shell outbound ping queue must saturate");
    assert!(
        !saturated.sent && saturated.pending_count >= 64,
        "expected saturated ping queue >= 64 on frozen shell: {saturated:?}"
    );

    // Inject F12 stop key while shell performs zero reads and zero responses.
    let _ = inject_stop_key_f12(
        &srv,
        None,
        &mut [&mut calc1, &mut calc2],
        frozen_shell_msgs,
        t,
    );

    assert!(
        calc2.was_cancelled(0),
        "server stop path must cancel focused calc-2 even while shell is unresponsive"
    );
    assert!(!calc1.was_cancelled(0));

    calc1.release_gate(0, Gate::Between(0));
    calc2.release_gate(0, Gate::Between(0));
    drive_quiescent(&srv, None, &mut [&mut calc1, &mut calc2], frozen_shell_msgs);

    assert_eq!(
        calc2.finished_reports(),
        vec![(0, Some(StopReason::Cancellation))]
    );
    assert_eq!(calc2.result_record(), "result -");
    assert!(
        calc2
            .shell
            .app()
            .record()
            .iter()
            .any(|l| l.contains("the job was cancelled"))
    );
    assert_eq!(calc1.finished_reports(), vec![(1, None)]);
    assert_eq!(
        calc1.result_record(),
        "result value (source 3, settings 0): 3"
    );

    // Verify the shell socket remained completely unread throughout the stop flow.
    let shell_ping = srv.lock().unwrap().ping_session(SHELL_PEER_ID, false);
    assert!(shell_ping.found);
    assert!(
        shell_ping.pending_count >= 64,
        "frozen shell must have left all pings unacknowledged: {shell_ping:?}"
    );
    assert_eq!(
        frozen_shell.session().transport().messages_sent(),
        frozen_shell_msgs
    );

    assert!(srv.lock().unwrap().stop().success());
    drop(frozen_shell);
}
