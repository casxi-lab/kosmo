//! Cross-frontend key-meaning consistency (line-mode terminal, headless
//! backend, and real display server), display-server scroll-key delivery over
//! `DisplayBackend`, end-to-end overlay / system-dialog capability privilege
//! enforcement against `kosmo-server-headless`, and real Calculator/Shell
//! command-state snapshot parity against all 8 committed snapshots.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test using shared shell_support helpers"
)]

mod shell_support;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kosmo::{Ended, enter_with_keymap, job_layer, run};
use kosmo_calc::{Calculator, Jobs, headless_backend, main_surface, resources};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::{
    ClientError, ClientSession, ClientTransport, ShellExtensionEvent, ShellViewRole,
};
use kosmo_sdk::kosmo_controls::{Dialog, DialogKind};
use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
use kosmo_sdk::kosmo_math_kalyx::read_back;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformError, PlatformEvent, Stamp, SurfacePort, SurfaceRequest,
    SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_scratchpad::Scratchpad;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    Command, EVALUATE_SELECTION, Event, HOST_KEY_MAP, INSERT_TEXT, Input, JobPort as _,
    KeyMapProfile, OPEN_COMMAND_PALETTE, Runtime, Shell, SurfaceError, SurfaceId, SurfaceManager,
    execute, resolve,
};
use kosmo_shell::ShellState;

use shell_support::{
    CalcClient, HID_PAGE_KEYBOARD, OUTPUT_HEIGHT, OUTPUT_WIDTH, ServerProcess,
    connect_sync_transport, drive_quiescent, inject_key_packet, reporting, type_expression,
};

struct ZeroClock;
impl JobClock for ZeroClock {
    fn now(&mut self) -> u64 {
        0
    }
    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(ZeroClock)
    }
}

fn press_ev(usage_id: u16, meaning: KeyMeaning, t: u64) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage_id),
        meaning,
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t),
        synthetic: false,
    }
}

fn extract_handled_commands(lines: &[String]) -> Vec<Command> {
    let mut cmds = Vec::new();
    for line in lines {
        // Match `" handled "` (with leading space) so `" unhandled "` lines
        // are never misclassified as handled commands.
        if let Some(rest) = line.split(" handled ").nth(1) {
            if let Some(ch) = rest
                .strip_prefix("kosmo.InsertText '")
                .and_then(|s| s.chars().next())
            {
                cmds.push(Command {
                    id: INSERT_TEXT,
                    text: Some(ch),
                });
            } else if rest.starts_with("kosmo.EvaluateSelection ") {
                cmds.push(Command {
                    id: EVALUATE_SELECTION,
                    text: None,
                });
            }
        }
    }
    cmds
}

#[test]
fn terminal_headless_and_display_frontends_agree_on_key_meaning_and_result() {
    let expected_cmds = vec![
        Command {
            id: INSERT_TEXT,
            text: Some('1'),
        },
        Command {
            id: INSERT_TEXT,
            text: Some('+'),
        },
        Command {
            id: INSERT_TEXT,
            text: Some('2'),
        },
        Command {
            id: EVALUATE_SELECTION,
            text: None,
        },
    ];

    // 1. Production line-mode terminal frontend (enter_with_keymap + run).
    let mut probe_pad = Scratchpad::new();
    let term_cmds = enter_with_keymap(&mut probe_pad, b"1+2").unwrap();
    assert_eq!(term_cmds, expected_cmds);
    let mut term_layer = job_layer(Box::new(ZeroClock)).unwrap();
    let term_session = term_layer.open_session().unwrap();
    let (mut pad, mut term_out) = (Scratchpad::new(), Vec::new());
    assert_eq!(
        run(
            &mut &b"1+2\n"[..],
            &mut term_out,
            &mut pad,
            &mut term_layer,
            term_session,
            None,
            Charset::Ascii,
        ),
        Ended::Done
    );
    let term_value = String::from_utf8(term_out).unwrap();
    assert_eq!(term_value.trim_end(), "value (source 3, settings 0): 3");

    // 2. Headless backend frontend.
    let mut controllable = ControllableBackend::new();
    controllable.plan(0, reporting("value\t3\t0\t0\t3"));
    let headless_jobs = Jobs::new(JobLayer::new(controllable, Box::new(ZeroClock))).unwrap();
    let mut headless_shell = Shell::new(Calculator::new(headless_jobs.session()), headless_jobs);
    let mut headless = headless_backend().unwrap();
    let h_surf = headless.create_surface(main_surface().unwrap()).unwrap();
    let _ = headless_shell.run_round(&mut headless, None).unwrap();
    let focus_stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    headless
        .inject(PlatformEvent::FocusIn {
            surface: h_surf,
            stamp: focus_stamp,
        })
        .unwrap();
    let headless_keys = [
        press_ev(0x1e, KeyMeaning::Char('1'), 1),
        press_ev(0x2e, KeyMeaning::Char('+'), 2),
        press_ev(0x1f, KeyMeaning::Char('2'), 3),
        press_ev(0x28, KeyMeaning::Named(NamedKey::EXECUTE), 4),
    ];
    let headless_resolved: Vec<Command> = headless_keys
        .iter()
        .filter_map(|e| resolve(e, [HOST_KEY_MAP]))
        .collect();
    for event in headless_keys {
        headless
            .inject(PlatformEvent::Key {
                surface: h_surf,
                stamp: focus_stamp,
                event,
            })
            .unwrap();
    }
    let mut headless_lines = Vec::new();
    for _ in 0..32 {
        let deadline = headless_shell.next_deadline();
        let end = headless_shell.run_round(&mut headless, deadline).unwrap();
        headless_lines.extend(end.output.record.lines().iter().cloned());
        if end.wait == WaitEnd::Idle && !headless_shell.has_receipts() {
            break;
        }
    }
    let headless_cmds = extract_handled_commands(&headless_lines);
    let headless_result = headless_shell
        .app()
        .record()
        .into_iter()
        .find(|l| l.starts_with("result "))
        .unwrap();
    assert_eq!(headless_result, "result value (source 3, settings 0): 3");

    // 3. Display-server frontend via HOST_US -> Keyboard.Key v2.
    let server = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        OUTPUT_WIDTH,
        OUTPUT_HEIGHT,
        1,
        0,
        0,
    )));
    let (sock_path, shell_path) = {
        let s = server.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };
    let mut calc = CalcClient::connect_reconnectable(
        &server,
        &sock_path,
        vec![reporting("value\t3\t0\t0\t3")],
    );
    drive_quiescent(&server, None, &mut [&mut calc], 0);
    let mut t = type_expression(&server, None, &mut [&mut calc], 0, 1_000_000, "1+2", true);
    let display_cmds = extract_handled_commands(&calc.record_lines);
    let display_result = calc.result_record();

    assert_eq!(term_cmds, headless_resolved);
    assert_eq!(headless_resolved, headless_cmds);
    assert_eq!(headless_cmds, display_cmds);
    assert_eq!(display_result, headless_result);
    assert_eq!(
        display_result.strip_prefix("result ").unwrap_or_default(),
        term_value.trim_end()
    );

    // 4. Verify that the arrow and page keys of HOST_US arrive over Keyboard v2
    // and move in the history: there is no line above or below the cursor here.
    // `Down` selects the entry, which then has the focus and handles the next key
    // itself, and that one leaves it again.
    for (hid, expected_log) in [
        (0x51_u16, " handled kosmo.MoveDown by app"),
        (0x4E_u16, " handled kosmo.ScrollPageDown by control "),
        (0x52_u16, " handled kosmo.MoveUp by app"),
        (0x4B_u16, " handled kosmo.ScrollPageUp by app"),
    ] {
        for pressed in [true, false] {
            t += 500_000;
            inject_key_packet(
                &server,
                None,
                &mut [&mut calc],
                0,
                t,
                &[(HID_PAGE_KEYBOARD, hid, pressed)],
            );
        }
        assert!(calc.record_lines.iter().any(|l| l.contains(expected_log)));
    }

    // 5. End-to-end system-dialog capability privilege enforcement against real
    // display server AND real HeadlessBackend (including PermissionDenied wire status,
    // surface binding, and revocation).
    let (out_sz, ov_sz) = (
        PixelSize::new(OUTPUT_WIDTH, OUTPUT_HEIGHT).unwrap(),
        PixelSize::new(200, 100).unwrap(),
    );
    let mut app_sm = SurfaceManager::new(out_sz);
    app_sm
        .track_created(
            calc.surface,
            SurfaceRequest {
                role: SurfaceRole::Main,
                size: out_sz,
                format: PixelFormat::Rgba8Premul,
            },
            None,
        )
        .unwrap();
    assert_eq!(
        app_sm.request_system_dialog_cap(calc.surface),
        Err(SurfaceError::PrivilegeRequired)
    );
    assert_eq!(
        app_sm.open_overlay(&mut calc.backend, (10, 10), ov_sz, PixelFormat::Rgba8Premul),
        Err(SurfaceError::Platform(PlatformError::Backend))
    );

    // Verify exact protocol PermissionDenied (status code 3) when an ordinary
    // application session attempts to bind privileged ShellManager (0x0100).
    let raw_app_transport = connect_sync_transport(&sock_path, &server);
    let mut raw_app_session = ClientSession::connect(raw_app_transport, 2, None).unwrap();
    assert_eq!(raw_app_session.welcome().has_shell_manager(), None);
    assert_eq!(
        raw_app_session.bind_shell_manager(2, None),
        Err(ClientError::UnsupportedInterface)
    );
    let mut bind_frame = [0_u8; 28];
    bind_frame[0..4].copy_from_slice(&1_u32.to_le_bytes()); // ObjectId::SESSION
    bind_frame[4..6].copy_from_slice(&1_u16.to_le_bytes()); // Session.Bind opcode
    bind_frame[6..8].copy_from_slice(&28_u16.to_le_bytes()); // frame length
    bind_frame[8..16].copy_from_slice(&0_u64.to_le_bytes()); // queued_before
    bind_frame[16..18].copy_from_slice(&0x0100_u16.to_le_bytes()); // ShellManager interface
    bind_frame[20..24].copy_from_slice(&2_u32.to_le_bytes()); // version 2
    bind_frame[24..28].copy_from_slice(&raw_app_session.next_id().to_le_bytes());
    let mut reply_buf = [0_u8; 64];
    let reply_len = raw_app_session
        .transport_mut()
        .call(&bind_frame, None, &mut reply_buf, None)
        .unwrap();
    assert!(reply_len >= 16);
    let status_code = u16::from_le_bytes([reply_buf[8], reply_buf[9]]);
    assert_eq!(
        status_code, 3,
        "expected PermissionDenied(3) on unprivileged ShellManager bind, got {status_code}"
    );
    drop(raw_app_session);

    // Privileged shell session opens real Overlay, mints non-Copy cap, mounts on
    // overlay, fails on Main surface, and revokes on close/destroy.
    let shell_clock = Arc::new(std::sync::atomic::AtomicU64::new(t));
    let shell_transport = connect_sync_transport(&shell_path, &server);
    let mut shell_backend = DisplayBackend::from_transport_with_virtual_clock(
        shell_transport,
        shell_clock,
        resources(),
    )
    .unwrap();
    let mut shell_sm = SurfaceManager::new(out_sz);
    let overlay_id = shell_sm
        .open_overlay(
            &mut shell_backend,
            (20, 20),
            ov_sz,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
    let other_main = SurfaceId::new(overlay_id.get() + 1);
    shell_sm
        .track_created(other_main, main_surface().unwrap(), None)
        .unwrap();
    let cap = shell_sm.request_system_dialog_cap(overlay_id).unwrap();
    assert_eq!(cap.surface(), overlay_id);
    let sys_dlg = Dialog::system(&cap, "System Notice");
    assert_eq!(sys_dlg.dialog_kind(), DialogKind::System);
    assert_eq!(
        sys_dlg.validate_mount(overlay_id, &shell_sm, Some(&cap)),
        Ok(())
    );
    assert_eq!(
        sys_dlg.validate_mount(other_main, &shell_sm, Some(&cap)),
        Err(SurfaceError::WrongRole)
    );
    shell_sm.on_surface_closed(overlay_id);
    assert_eq!(
        sys_dlg.validate_mount(overlay_id, &shell_sm, Some(&cap)),
        Err(SurfaceError::PrivilegeRequired)
    );

    // Also exercise real HeadlessBackend + SurfaceManager::open_overlay cap lifecycle.
    let mut headless_sm = SurfaceManager::new(out_sz);
    let hl_overlay = headless_sm
        .open_overlay(&mut headless, (0, 0), ov_sz, main_surface().unwrap().format)
        .unwrap();
    let hl_cap = headless_sm.request_system_dialog_cap(hl_overlay).unwrap();
    let hl_dlg = Dialog::system(&hl_cap, "Headless System Notice");
    assert_eq!(
        hl_dlg.validate_mount(hl_overlay, &headless_sm, Some(&hl_cap)),
        Ok(())
    );
    assert_eq!(
        hl_dlg.validate_mount(h_surf, &headless_sm, Some(&hl_cap)),
        Err(SurfaceError::WrongRole)
    );
    headless_sm.on_surface_lost(hl_overlay);
    assert_eq!(
        headless_sm.validate_system_dialog_cap(&hl_cap),
        Err(SurfaceError::PrivilegeRequired)
    );

    let _ = shell_backend.destroy_surface(overlay_id);
    let _ = shell_backend.shutdown();
    calc.shutdown_cleanly();
    assert!(server.lock().unwrap().stop().success());
}

#[test]
fn real_calculator_and_shell_command_states_match_all_eight_committed_snapshots() {
    let snap_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../framework/ui/tests/data/command-states");
    let read_snap = |name: &str| fs::read_to_string(snap_dir.join(name)).unwrap();

    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let key_ev = |usage: u16, meaning: KeyMeaning, mods: ModSet, t: u64| Event::Key {
        surface,
        stamp,
        event: KeyEvent {
            usage: HidUsage::new(0x07, usage),
            meaning,
            mods,
            action: KeyAction::Press,
            time: MonoTime::from_nanos(t),
            synthetic: false,
        },
    };

    // Helper: create a Calculator + ControllableBackend + Runtime with focus in.
    let make_calc = |plans: Vec<(usize, kosmo_sdk::kosmo_jobs::controllable::Plan)>| {
        let mut backend = ControllableBackend::new();
        for (i, plan) in plans {
            backend.plan(i, plan);
        }
        let jobs = Jobs::new(JobLayer::new(backend, Box::new(ZeroClock))).unwrap();
        let mut calc = Calculator::new(jobs.session());
        let mut rt = Runtime::new();
        let mut init = Input::new(MonoTime::ZERO);
        init.events.push(Event::FocusIn { surface, stamp });
        rt.round(&mut calc, init).finish(&calc);
        (calc, jobs, rt)
    };

    // `calc-idle-host.txt` & `calc-idle-device.txt`:
    // real Calculator with non-empty "1+2", undo available, no redo, no running job.
    let (mut calc_idle, _jobs_idle, mut rt_idle) = make_calc(Vec::new());
    let mut type_1p2 = Input::new(MonoTime::from_nanos(10));
    type_1p2.events.extend([
        key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
        key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, 11),
        key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, 12),
    ]);
    rt_idle.round(&mut calc_idle, type_1p2).finish(&calc_idle);
    assert!(calc_idle.can_evaluate());
    assert!(!calc_idle.has_running_job());
    let assert_menu_matches_states =
        |model: &kosmo_sdk::kosmo_ui::MenuModel, states: &[kosmo_sdk::kosmo_ui::CommandState]| {
            fn check_items(
                items: &[kosmo_sdk::kosmo_ui::MenuItem],
                states: &[kosmo_sdk::kosmo_ui::CommandState],
            ) {
                for item in items {
                    match item {
                        kosmo_sdk::kosmo_ui::MenuItem::Action(st) => {
                            let found = states
                                .iter()
                                .find(|candidate| candidate.id == st.id)
                                .expect("menu action must exist in command_states");
                            assert_eq!(st, found, "menu action diverged from command_states");
                        }
                        kosmo_sdk::kosmo_ui::MenuItem::Submenu { items, .. } => {
                            check_items(items, states);
                        }
                        kosmo_sdk::kosmo_ui::MenuItem::Separator => {}
                    }
                }
            }
            check_items(model.items(), states);
        };
    let idle_host_menu = calc_idle.menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(
        &idle_host_menu,
        &calc_idle.command_states(KeyMapProfile::Host),
    );
    assert_eq!(
        idle_host_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("calc-idle-host.txt")
    );
    let idle_dev_menu = calc_idle.menu_model(KeyMapProfile::Device);
    assert_menu_matches_states(
        &idle_dev_menu,
        &calc_idle.command_states(KeyMapProfile::Device),
    );
    assert_eq!(
        idle_dev_menu.snapshot_text(KeyMapProfile::Device),
        read_snap("calc-idle-device.txt")
    );

    // `calc-running-host.txt`: real Calculator with active running job.
    let (mut calc_run, mut jobs_run, mut rt_run) =
        make_calc(vec![(0, reporting("value\t3\t0\t0\t3"))]);
    let mut submit_inp = Input::new(MonoTime::from_nanos(10));
    submit_inp.events.extend([
        key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10),
        key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, 11),
        key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, 12),
        key_ev(
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
            13,
        ),
    ]);
    let mut r = rt_run.round(&mut calc_run, submit_inp);
    let receipts = execute(&mut jobs_run, r.take_effects());
    r.finish(&calc_run);
    let mut rec_inp = Input::new(MonoTime::from_nanos(20));
    rec_inp.receipts = receipts;
    rt_run.round(&mut calc_run, rec_inp).finish(&calc_run);
    assert!(calc_run.has_running_job());
    let run_host_menu = calc_run.menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(
        &run_host_menu,
        &calc_run.command_states(KeyMapProfile::Host),
    );
    assert_eq!(
        run_host_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("calc-running-host.txt")
    );

    // `calc-empty-undo-redo-host.txt`: real Calculator with empty line,
    // both Undo and Redo available.
    let (mut calc_empty, _jobs_e, mut rt_e) = make_calc(Vec::new());
    let mut r1 = Input::new(MonoTime::from_nanos(10));
    r1.events
        .push(key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, 10));
    rt_e.round(&mut calc_empty, r1).finish(&calc_empty);
    let mut r2 = Input::new(MonoTime::from_nanos(10_000_000_000));
    r2.events.push(key_ev(
        0x2a,
        KeyMeaning::Named(NamedKey::DELETE),
        ModSet::EMPTY,
        10_000_000_000,
    ));
    rt_e.round(&mut calc_empty, r2).finish(&calc_empty);
    let mut r3 = Input::new(MonoTime::from_nanos(20_000_000_000));
    r3.events.push(key_ev(
        0x1f,
        KeyMeaning::Char('2'),
        ModSet::EMPTY,
        20_000_000_000,
    ));
    rt_e.round(&mut calc_empty, r3).finish(&calc_empty);
    let mut r4 = Input::new(MonoTime::from_nanos(20_000_000_010));
    r4.events.push(key_ev(
        0x1d,
        KeyMeaning::Char('z'),
        ModSet::from_bits(0x01),
        20_000_000_010,
    ));
    rt_e.round(&mut calc_empty, r4).finish(&calc_empty);
    assert!(calc_empty.scratchpad().line().items().is_empty());
    assert!(calc_empty.scratchpad().can_undo());
    assert!(calc_empty.scratchpad().can_redo());
    let empty_edit_menu = calc_empty.edit_menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(
        &empty_edit_menu,
        &calc_empty.command_states(KeyMapProfile::Host),
    );
    assert_eq!(
        empty_edit_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("calc-empty-undo-redo-host.txt")
    );

    // `calc-op-submenu-checked-host.txt`: real Calculator switched to Diff x.
    let (mut calc_op, _jobs_op, mut rt_op) = make_calc(Vec::new());
    let mut op_inp = Input::new(MonoTime::from_nanos(10));
    op_inp.events.extend([
        key_ev(0x1b, KeyMeaning::Char('x'), ModSet::EMPTY, 10),
        key_ev(0x07, KeyMeaning::Char('d'), ModSet::from_bits(0x01), 11),
    ]);
    rt_op.round(&mut calc_op, op_inp).finish(&calc_op);
    let op_menu = calc_op.operation_menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(&op_menu, &calc_op.command_states(KeyMapProfile::Host));
    assert_eq!(
        op_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("calc-op-submenu-checked-host.txt")
    );

    // `calc-history-submenu-host.txt`: real Calculator history entries
    // exercising `kosmo-math-kalyx::read_back` (reusable "3" vs non-reusable "1+").
    assert!(read_back("3").is_ok());
    assert!(read_back("1+").is_err());
    let (mut calc_hist, mut jobs_hist, mut rt_hist) = make_calc(vec![
        (0, reporting("value\t3\t0\t0\t3")),
        (1, reporting("value\t9\t0\t0\t1+")),
    ]);
    let mut submit_entry = |t_base: u64| {
        let mut inp = Input::new(MonoTime::from_nanos(t_base));
        inp.events.extend([
            key_ev(0x1e, KeyMeaning::Char('1'), ModSet::EMPTY, t_base),
            key_ev(0x2e, KeyMeaning::Char('+'), ModSet::EMPTY, t_base + 1),
            key_ev(0x1f, KeyMeaning::Char('2'), ModSet::EMPTY, t_base + 2),
            key_ev(
                0x28,
                KeyMeaning::Named(NamedKey::EXECUTE),
                ModSet::EMPTY,
                t_base + 3,
            ),
        ]);
        let mut round = rt_hist.round(&mut calc_hist, inp);
        let receipts = execute(&mut jobs_hist, round.take_effects());
        round.finish(&calc_hist);
        let mut reports = Vec::new();
        let _ = jobs_hist.take_reports(&mut reports);
        let mut done_inp = Input::new(MonoTime::from_nanos(t_base + 10));
        done_inp.receipts = receipts;
        done_inp.reports = reports;
        rt_hist.round(&mut calc_hist, done_inp).finish(&calc_hist);
        let mut clear_inp = Input::new(MonoTime::from_nanos(t_base + 20));
        for k in 0..3_u64 {
            clear_inp.events.push(key_ev(
                0x2a,
                KeyMeaning::Named(NamedKey::DELETE),
                ModSet::EMPTY,
                t_base + 20 + k,
            ));
        }
        rt_hist.round(&mut calc_hist, clear_inp).finish(&calc_hist);
    };
    submit_entry(10);
    submit_entry(100);
    let hist = calc_hist.scratchpad().history();
    assert_eq!(hist.len(), 2);
    let reusable_id = hist[0].id();
    let non_reusable_id = hist[1].id();
    assert!(matches!(
        hist[1]
            .outcome()
            .and_then(|o| o.item())
            .map(|i| &i.content),
        Some(kosmo_sdk::kosmo_math_model::display::Content::Value(v)) if v == "1+"
    ));
    assert!(calc_hist.can_reuse_input(reusable_id));
    assert!(calc_hist.can_reuse_result(reusable_id));
    assert!(calc_hist.can_reuse_input(non_reusable_id));
    assert!(!calc_hist.can_reuse_result(non_reusable_id));
    assert_eq!(
        calc_hist
            .history_entry_menu_model(non_reusable_id, KeyMapProfile::Host)
            .snapshot_text(KeyMapProfile::Host),
        read_snap("calc-history-submenu-host.txt")
    );

    // `shell-active-app-host.txt` & `shell-empty-host.txt`:
    // real ShellState cold-start vs two active registered apps ("calc", "notes").
    let empty_shell = ShellState::new(320, 240);
    let empty_shell_menu = empty_shell.menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(
        &empty_shell_menu,
        &empty_shell.command_states(KeyMapProfile::Host),
    );
    assert_eq!(
        empty_shell_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("shell-empty-host.txt")
    );

    let mut active_shell = ShellState::new(320, 240);
    active_shell.register_launch("calc");
    active_shell.apply_extension_event(ShellExtensionEvent::ViewAppeared {
        view_id: 1,
        session_id: 10,
        role: ShellViewRole::Application,
    });
    active_shell.register_launch("notes");
    active_shell.apply_extension_event(ShellExtensionEvent::ViewAppeared {
        view_id: 2,
        session_id: 20,
        role: ShellViewRole::Application,
    });
    active_shell.apply_extension_event(ShellExtensionEvent::ActiveViewChanged {
        view_id: 1,
        session_id: 10,
        focus_gen: 1,
    });
    let active_shell_menu = active_shell.menu_model(KeyMapProfile::Host);
    assert_menu_matches_states(
        &active_shell_menu,
        &active_shell.command_states(KeyMapProfile::Host),
    );
    assert_eq!(
        active_shell_menu.snapshot_text(KeyMapProfile::Host),
        read_snap("shell-active-app-host.txt")
    );
}

#[test]
fn terminal_run_rejects_extra_trailing_cr_like_v01() {
    let mut layer = job_layer(Box::new(ZeroClock)).unwrap();
    let session = layer.open_session().unwrap();
    let (mut pad, mut output) = (Scratchpad::new(), Vec::new());
    let ended = run(
        &mut &b"2\r\r\n"[..],
        &mut output,
        &mut pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "input error: OutsideCharacterSet at position 1\n"
    );
}

#[test]
fn line_mode_terminal_takes_no_palette_action_on_ctrl_p() {
    // Host key map resolves Ctrl+P to OpenCommandPalette, while line-mode
    // terminal input emits unmodified character events and never invokes the
    // command palette.
    let ctrl_p = KeyEvent {
        usage: HidUsage::new(0x07, 0x13),
        meaning: KeyMeaning::Char('p'),
        mods: ModSet::from_bits(0x01),
        action: KeyAction::Press,
        time: MonoTime::from_nanos(1),
        synthetic: false,
    };
    assert_eq!(
        resolve(&ctrl_p, [HOST_KEY_MAP]).map(|c| c.id),
        Some(OPEN_COMMAND_PALETTE)
    );

    // Raw ASCII DLE (0x10, Ctrl+P in a terminal stream) is rejected as outside
    // the math character set rather than opening a palette.
    let mut pad = Scratchpad::new();
    let err = enter_with_keymap(&mut pad, b"\x10").unwrap_err();
    assert_eq!(err.position, 0);
    assert_eq!(err.name(), "OutsideCharacterSet");

    let mut layer = job_layer(Box::new(ZeroClock)).unwrap();
    let session = layer.open_session().unwrap();
    let (mut term_pad, mut output) = (Scratchpad::new(), Vec::new());
    let ended = run(
        &mut &b"\x10\n"[..],
        &mut output,
        &mut term_pad,
        &mut layer,
        session,
        None,
        Charset::Ascii,
    );
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "input error: OutsideCharacterSet at position 0\n"
    );

    // Plain 'p' enters as InsertText, never OpenCommandPalette.
    let mut plain_pad = Scratchpad::new();
    let cmds = enter_with_keymap(&mut plain_pad, b"p").unwrap();
    assert!(cmds.iter().all(|c| c.id != OPEN_COMMAND_PALETTE));
    assert_eq!(
        cmds,
        vec![
            Command {
                id: INSERT_TEXT,
                text: Some('p'),
            },
            Command {
                id: EVALUATE_SELECTION,
                text: None,
            },
        ]
    );
}
