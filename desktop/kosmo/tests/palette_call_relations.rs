//! End-to-end call-relation verification for single-line `TextInput` caret
//! blink (`TimerTable` + `FrameClock`), `CommandPalette` filtering and
//! execution, the reasons of disabled commands, in-application `Tokens`
//! appearance switching, externalized localization formatting, and server-side
//! shell overlay focus routing (`kosmo-focus::step`) over
//! `kosmo-server-headless`.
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

use kosmo_calc::{
    CalcProgressAnimation, Calculator, Jobs, SURFACE_FORMAT, SURFACE_HEIGHT, SURFACE_WIDTH,
    main_surface, resources, step_animated_round,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_controls::CARET_BLINK_PERIOD_NS;
use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
use kosmo_sdk::kosmo_platform::{
    Clock, PixelSize, PlatformCaps, PlatformEvent, Stamp, SurfacePort,
};
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, PixelFormat,
};
use kosmo_sdk::kosmo_ui::{ContrastMode, FontTier, KeyMapProfile, Shell};

use shell_support::{
    CalcClient, HID_KEY_ENTER, HID_KEY_ESC, HID_KEY_LEFT_CTRL, OUTPUT_HEIGHT, OUTPUT_WIDTH,
    ServerProcess, TRUSTED_BAR_HEIGHT, connect_shell_at, drive_quiescent, inject_key_chord,
    sync_shell_and_commit, type_expression,
};

const HID_KEY_A: u16 = 0x0004;
const HID_KEY_B: u16 = 0x0005;
const HID_KEY_F: u16 = 0x0009;
const HID_KEY_G: u16 = 0x000A;
const HID_KEY_H: u16 = 0x000B;
const HID_KEY_I: u16 = 0x000C;
const HID_KEY_N: u16 = 0x0011;
const HID_KEY_O: u16 = 0x0012;
const HID_KEY_P: u16 = 0x0013;
const HID_KEY_T: u16 = 0x0017;

/// The eight framework and controls call probes covering single-line text
/// input, command palette rendering and execution, the reasons of disabled
/// commands, timer-driven caret blink, appearance token switching, and
/// localization formatting, in sorted order.
const NEW_PALETTE_PROBES: [&str; 8] = [
    "kosmo-controls::command_palette",
    "kosmo-controls::command_reason",
    "kosmo-controls::text_input",
    "kosmo-ui::appearance_switch",
    "kosmo-ui::disabled_because",
    "kosmo-ui::l10n_format",
    "kosmo-ui::palette_execute",
    "kosmo-ui::timer_fire",
];

/// The probes of a disabled command's reason: given by the application, and
/// shown in a row.
const COMMAND_REASON_PROBES: [&str; 2] = [
    "kosmo-controls::command_reason",
    "kosmo-ui::disabled_because",
];

/// Existing framework frame-clock probe exercised by `TextInput` caret blink.
const FRAME_CLOCK_PROBES: [&str; 2] = ["kosmo-ui::frame_clock", "kosmo-ui::request_frame"];

struct StillClock;

impl JobClock for StillClock {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(StillClock)
    }
}

#[test]
fn palette_text_input_appearance_blink_and_shell_overlay_focus_reach_all_probes() {
    // 1. Fresh process starts with an empty probe record and every target probe absent.
    assert!(probes::recorded().is_empty());
    assert_eq!(
        probes::check(&NEW_PALETTE_PROBES).unwrap_err().entries,
        NEW_PALETTE_PROBES
    );
    assert_eq!(
        probes::check(&FRAME_CLOCK_PROBES).unwrap_err().entries,
        FRAME_CLOCK_PROBES
    );

    // 2. Exercise Calculator CommandPalette caret blink through TimerTable and
    //    FrameClock on the deterministic headless backend (`text_input`,
    //    `command_palette`, `disabled_because`, `command_reason`, `l10n_format`,
    //    `timer_fire`, `frame_clock`, `request_frame`).
    let jobs = Jobs::new(JobLayer::new(
        ControllableBackend::new(),
        Box::new(StillClock),
    ))
    .expect("jobs");
    let mut calc_shell = Shell::new(Calculator::new(jobs.session()), jobs);
    let caps = PlatformCaps::new(
        vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul],
        PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("pixel size"),
    );
    let mut backend = HeadlessBackend::new(caps, resources());
    let main = backend
        .create_surface(main_surface().expect("main surface"))
        .expect("create main surface");
    let mut progress = CalcProgressAnimation::new();
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));

    step_animated_round(&mut calc_shell, &mut backend, main, None, &mut progress)
        .expect("initial round");
    backend
        .inject(PlatformEvent::FocusIn {
            surface: main,
            stamp,
        })
        .expect("inject main focus in");
    step_animated_round(&mut calc_shell, &mut backend, main, None, &mut progress)
        .expect("focus round");

    // Open Calculator CommandPalette via Ctrl+P. The line is empty and no job
    // runs, so the palette lists disabled commands with their reasons.
    assert_eq!(
        probes::check(&COMMAND_REASON_PROBES).unwrap_err().entries,
        COMMAND_REASON_PROBES
    );
    let open_t = backend.now().saturating_add_nanos(10_000_000);
    backend.advance_to(open_t).expect("advance to open");
    backend
        .inject(PlatformEvent::Key {
            surface: main,
            stamp,
            event: KeyEvent {
                usage: HidUsage::new(0x07, HID_KEY_P),
                meaning: KeyMeaning::Char('p'),
                mods: ModSet::from_bits(0x01),
                action: KeyAction::Press,
                time: open_t,
                synthetic: false,
            },
        })
        .expect("inject ctrl+p");
    for _ in 0..4 {
        step_animated_round(&mut calc_shell, &mut backend, main, None, &mut progress)
            .expect("open palette round");
    }
    let palette_surface = calc_shell
        .app()
        .active_palette()
        .expect("palette must be open")
        .surface();
    backend
        .inject(PlatformEvent::FocusIn {
            surface: palette_surface,
            stamp: Stamp::new(Epoch::new(1), FocusGen::new(2)),
        })
        .expect("inject palette focus in");
    step_animated_round(&mut calc_shell, &mut backend, main, None, &mut progress)
        .expect("palette focus round");
    assert_eq!(
        probes::check(&[
            "kosmo-controls::command_palette",
            "kosmo-controls::text_input",
            "kosmo-ui::l10n_format",
        ]),
        Ok(())
    );
    assert_eq!(probes::check(&COMMAND_REASON_PROBES), Ok(()));
    assert!(
        probes::check(&["kosmo-ui::timer_fire"]).is_err(),
        "timer_fire must not trigger before caret blink period elapses"
    );

    // Advance virtual clock by one caret blink period so TextInput's TimerTable
    // entry fires (`timer_fire`) and requests a single FrameClock pulse (`request_frame`
    // -> backend `Frame` hint -> `frame_clock`).
    let blink_t = backend.now().saturating_add_nanos(CARET_BLINK_PERIOD_NS);
    backend.advance_to(blink_t).expect("advance blink period");
    for _ in 0..3 {
        let dl = calc_shell.next_deadline();
        step_animated_round(&mut calc_shell, &mut backend, main, dl, &mut progress)
            .expect("caret blink round");
    }
    assert_eq!(probes::check(&["kosmo-ui::timer_fire"]), Ok(()));
    assert_eq!(probes::check(&FRAME_CLOCK_PROBES), Ok(()));
    progress.destroy_aux(&mut calc_shell, &mut backend);
    let _ = backend.destroy_surface(main);

    // 3. Exercise cross-process Calculator + Shell command palettes, Tokens
    //    appearance switching (`palette_execute`, `appearance_switch`), and
    //    server-side shell overlay focus routing (`kosmo-focus::step`) over
    //    a call-probed `kosmo-server-headless`.
    assert!(probes::check(&["kosmo-ui::palette_execute"]).is_err());
    assert!(probes::check(&["kosmo-ui::appearance_switch"]).is_err());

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
    // On a freshly spawned server before any client connects, `kosmo-focus::step`
    // has not fired yet. Note that connecting a session / registering views itself
    // calls `kosmo-focus::step`, so the later `get_probes()` assertion is a
    // coverage-presence check while exact shell-overlay focus-routing transitions
    // (`FocusView`, `FocusGen` increments, and opener restoration) are verified
    // by `d4_shell_extension` and `palette_vm` (plus the focus assertions below).
    let probes_before_clients = srv.lock().unwrap().get_probes();
    assert!(
        !probes_before_clients
            .iter()
            .any(|p| p == "kosmo-focus::step"),
        "kosmo-focus::step must be absent on a fresh server before any client connects: {probes_before_clients:?}"
    );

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

    // Open Calculator CommandPalette, filter "high", execute ToggleHighContrast.
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_P,
    );
    for key in [HID_KEY_H, HID_KEY_I, HID_KEY_G, HID_KEY_H, HID_KEY_ENTER] {
        t = inject_key_chord(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, None, key);
    }
    assert_eq!(
        calc1.shell.app().appearance().contrast,
        ContrastMode::HighContrast
    );
    assert_eq!(probes::check(&["kosmo-ui::palette_execute"]), Ok(()));
    assert_eq!(probes::check(&["kosmo-ui::appearance_switch"]), Ok(()));

    // Another contrast drops no cache. Another font size does: open the palette
    // again, filter "font" and execute CycleFontTier.
    assert!(probes::check(&["kosmo-ui::discard_caches"]).is_err());
    t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        t,
        Some(HID_KEY_LEFT_CTRL),
        HID_KEY_P,
    );
    for key in [HID_KEY_F, HID_KEY_O, HID_KEY_N, HID_KEY_T, HID_KEY_ENTER] {
        t = inject_key_chord(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, None, key);
    }
    assert_eq!(
        calc1.shell.app().appearance().font_tier,
        FontTier::Standard.next()
    );
    assert_eq!(probes::check(&["kosmo-ui::discard_caches"]), Ok(()));

    // Open Shell CommandPalette on ShellSurface v2 Overlay (acquires server focus
    // via ShellRequest::FocusView), type "abo" via server routing, execute
    // OpenAboutDialog, and dismiss with Esc so focus returns to calc-1.
    shell
        .open_command_palette(KeyMapProfile::Host, (40, 0), (360, 160), None)
        .expect("shell open_command_palette");
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(shell.palette_server_focused());
    for key in [HID_KEY_A, HID_KEY_B, HID_KEY_O, HID_KEY_ENTER] {
        t = inject_key_chord(&srv, Some(&mut shell), &mut [&mut calc1], 0, t, None, key);
    }
    assert!(shell.has_open_dialog());
    assert!(shell.dialog_server_focused());
    let _ = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        t,
        None,
        HID_KEY_ESC,
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(!shell.has_open_dialog());

    let server_probes = srv.lock().unwrap().get_probes();
    assert!(
        server_probes.iter().any(|p| p == "kosmo-focus::step"),
        "server probes must include kosmo-focus::step for shell overlay focus routing: {server_probes:?}"
    );

    shell.close_command_palette();
    shell.close_system_dialog();
    drop(shell);
    calc1.shutdown_cleanly();
    assert!(srv.lock().unwrap().stop().success());

    // 4. Assert every new palette/reason/text/appearance/blink probe fired.
    assert_eq!(probes::check(&NEW_PALETTE_PROBES), Ok(()));
    assert_eq!(probes::check(&FRAME_CLOCK_PROBES), Ok(()));
}
