//! Cross-process end-to-end tests verifying that status-area updates,
//! bounded notification queueing with overflow, and explicit notification
//! dismissal render in the privileged status bar without stealing focus or
//! perturbing key routing for a focused `kosmo-calc` client.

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

use kosmo_sdk::kosmo_types::MonoTime;
use kosmo_shell::{
    ClockDisplay, MAX_NOTIFICATION_QUEUE, MockStatusSource, NoticePriority, NoticePushOutcome,
    NotificationInput, PowerPlaceholder,
};

use shell_support::{
    CalcClient, OUTPUT_HEIGHT, OUTPUT_WIDTH, ServerPixels, ServerProcess, connect_shell,
    drive_quiescent, sync_shell_and_commit, type_expression,
};

#[derive(Debug, PartialEq, Eq)]
struct RunCapture {
    records: Vec<String>,
    pixels: Vec<ServerPixels>,
}

#[test]
fn notifications_and_status_updates_do_not_steal_calculator_focus() {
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
        sync_shell_and_commit(&srv, &mut shell);

        let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1],
            0,
            0,
            "1+2",
            false,
        );
        assert_eq!(calc1.input_line_record(), "input 1+2 cursor 3");
        sync_shell_and_commit(&srv, &mut shell);

        let (stamp_before, holds_before) = calc1
            .shell
            .runtime()
            .focus(calc1.surface)
            .expect("calc-1 must hold focus");
        assert!(holds_before);
        let gen_before = shell.state().focus_gen();
        let active_view_before = shell.state().active_view();
        let active_session_before = shell.state().active_session();
        assert!(active_view_before.is_some());
        let px_before = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout before status/notification updates");
        let rec_before = shell.record_text();

        // Update all three status-area items through MockStatusSource.
        let mut status_source = MockStatusSource::new();
        status_source.push_clock(ClockDisplay::from_hm(9, 5).expect("09:05"));
        status_source.push_jobs(1);
        status_source.push_power(PowerPlaceholder::from_reading(85, false).expect("85%"));
        assert_eq!(shell.poll_status_source(&mut status_source), Ok(3));

        // Enqueue 10 notifications to trigger overflow beyond MAX_NOTIFICATION_QUEUE (8).
        for idx in 1_u64..=10 {
            let outcome = shell.push_notification(
                NotificationInput::new(
                    "system",
                    format!("Alert {idx}"),
                    format!("Message body {idx}"),
                    if idx == 9 {
                        NoticePriority::Urgent
                    } else if idx % 3 == 0 {
                        NoticePriority::Warning
                    } else {
                        NoticePriority::Info
                    },
                ),
                MonoTime::from_nanos(idx * 10_000),
            );
            let expected_drop = if idx > MAX_NOTIFICATION_QUEUE as u64 {
                Some(idx - MAX_NOTIFICATION_QUEUE as u64)
            } else {
                None
            };
            assert_eq!(
                outcome,
                NoticePushOutcome {
                    id: idx,
                    dropped_oldest: expected_drop,
                }
            );
        }
        assert_eq!(shell.state().notifications().len(), MAX_NOTIFICATION_QUEUE);
        assert_eq!(shell.state().notifications().dropped_count(), 2);
        assert_eq!(shell.state().notifications().total_enqueued(), 10);

        sync_shell_and_commit(&srv, &mut shell);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);

        // 1. Composited scanout updated.
        let px_after_notices = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after status/notification commit");
        assert_ne!(
            px_after_notices.sha256, px_before.sha256,
            "composited status bar pixels must reflect status area and notifications"
        );
        let rec_after_notices = shell.record_text();
        assert!(
            rec_after_notices.contains("status_area clock=09:05 jobs=running(1) power=85%"),
            "record must reflect active status area: {rec_after_notices}"
        );
        assert!(
            rec_after_notices.contains("notifications count=8 dropped=2 dismissed=0 total=10"),
            "record must reflect bounded overflow notification summary: {rec_after_notices}"
        );
        assert!(rec_after_notices.contains("notice id=3 "));
        assert!(rec_after_notices.contains("notice id=10 "));
        assert!(!rec_after_notices.contains("notice id=1 "));
        assert!(!rec_after_notices.contains("notice id=2 "));

        // 2. Shell focus_gen and active view/session remained unchanged.
        assert_eq!(shell.state().focus_gen(), gen_before);
        assert_eq!(shell.state().active_view(), active_view_before);
        assert_eq!(shell.state().active_session(), active_session_before);

        // 3. Focused calculator kept its exact Stamp and active focus (no Leave).
        assert_eq!(
            calc1.shell.runtime().focus(calc1.surface),
            Some((stamp_before, true))
        );

        // 4. Subsequent CMD_INJECT_INPUT '+3' still routes to calc-1 under stamp_before.
        let _ = type_expression(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, "+3", false);
        assert_eq!(calc1.input_line_record(), "input 1+2+3 cursor 5");
        assert_eq!(
            calc1.shell.runtime().focus(calc1.surface),
            Some((stamp_before, true))
        );
        assert_eq!(shell.state().focus_gen(), gen_before);

        let px_after_typing = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after typing +3");
        assert_ne!(px_after_typing.sha256, px_after_notices.sha256);

        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![rec_before, rec_after_notices],
            pixels: vec![px_before, px_after_notices, px_after_typing],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}

#[test]
fn dismissing_notifications_updates_view_model_and_preserves_focus() {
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
        sync_shell_and_commit(&srv, &mut shell);

        let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let t = type_expression(
            &srv,
            Some(&mut shell),
            &mut [&mut calc1],
            0,
            0,
            "1+2",
            false,
        );
        assert_eq!(calc1.input_line_record(), "input 1+2 cursor 3");
        sync_shell_and_commit(&srv, &mut shell);

        let (stamp_before, holds_before) = calc1
            .shell
            .runtime()
            .focus(calc1.surface)
            .expect("calc-1 must hold focus");
        assert!(holds_before);
        let gen_before = shell.state().focus_gen();
        let view_before = shell.state().active_view().expect("calc-1 active view");
        let session_before = shell
            .state()
            .active_session()
            .expect("calc-1 active session");

        // Enqueue 10 notifications so ids 1 and 2 drop on overflow and ids 3..=10 remain.
        for idx in 1_u64..=10 {
            let _ = shell.push_notification(
                NotificationInput::new(
                    "calc",
                    format!("Notice {idx}"),
                    format!("Detail {idx}"),
                    NoticePriority::Info,
                ),
                MonoTime::from_nanos(idx * 1_000),
            );
        }
        sync_shell_and_commit(&srv, &mut shell);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let px_full = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout with 8 queued notices");

        // Dismiss one existing notification (id = 5) and verify unknown/already-gone ids are no-ops.
        assert!(shell.dismiss_notification(5));
        let rec_after_one = shell.record_text();
        assert!(!shell.dismiss_notification(999));
        assert!(!shell.dismiss_notification(5));
        assert!(!shell.dismiss_notification(1));
        assert_eq!(shell.record_text(), rec_after_one);

        sync_shell_and_commit(&srv, &mut shell);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let px_after_one = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after dismissing id 5");
        assert_ne!(px_after_one.sha256, px_full.sha256);

        // Dismiss all remaining queued notifications.
        for id in [3_u64, 4, 6, 7, 8, 9, 10] {
            assert!(shell.dismiss_notification(id));
        }
        assert!(shell.state().notifications().is_empty());

        sync_shell_and_commit(&srv, &mut shell);
        drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
        let px_cleared = srv
            .lock()
            .unwrap()
            .read_back(0, 0)
            .expect("scanout after clearing all notifications");
        assert_ne!(px_cleared.sha256, px_after_one.sha256);
        assert_ne!(px_cleared.sha256, px_full.sha256);

        let expected_cleared_record = format!(
            concat!(
                "surface {w}x24\n",
                "active view={v} session={s} focus_gen={g}\n",
                "status kosmo | calc-1 [running] view={v} gen={g}\n",
                "notifications count=0 dropped=2 dismissed=8 total=10\n",
                "apps 1\n",
                "app calc-1 state=running view={v} session={s}\n",
            ),
            w = OUTPUT_WIDTH,
            v = view_before,
            s = session_before,
            g = gen_before,
        );
        let rec_cleared = shell.record_text();
        assert_eq!(rec_cleared, expected_cleared_record);

        // Focus generation, active view, and calculator Stamp remained untouched throughout.
        assert_eq!(shell.state().focus_gen(), gen_before);
        assert_eq!(shell.state().active_view(), Some(view_before));
        assert_eq!(
            calc1.shell.runtime().focus(calc1.surface),
            Some((stamp_before, true))
        );

        let _ = type_expression(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, "+3", false);
        assert_eq!(calc1.input_line_record(), "input 1+2+3 cursor 5");

        assert!(srv.lock().unwrap().stop().success());
        RunCapture {
            records: vec![rec_after_one, rec_cleared],
            pixels: vec![px_full, px_after_one, px_cleared],
        }
    };

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(run1, run2);
}
