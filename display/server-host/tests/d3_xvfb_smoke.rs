//! Linux Xvfb smoke test for the nested host backend (`kosmo-server-host`).
//!
//! Marked `#[ignore]` so ordinary `cargo xtask check` runs never open OS
//! windows. Run under `xvfb-run` in Linux CI:
//!
//! ```sh
//! CARGO_NET_OFFLINE=true xvfb-run -a -s "-screen 0 800x480x24" \
//!   cargo test --locked --offline --manifest-path display/Cargo.toml \
//!   -p kosmo-server-host --test d3_xvfb_smoke -- --ignored --nocapture
//! ```

#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use kosmo_server::{CommitId, DisplayDevice, DisplayEvent, OutputId, ScanoutRect};
use kosmo_server_host::{
    NestedCommitTiming, NestedDisplayConfig, NestedDisplayDevice, UserEvent, run_with_event_loop,
};
use kosmo_types::{MonoTime, PixelFormat};
use winit::event_loop::EventLoop;
use winit::platform::x11::EventLoopBuilderExtX11;

const SMOKE_WIDTH: u32 = 320;
const SMOKE_HEIGHT: u32 = 240;
const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(10);

fn wait_for_duration(dur: Duration) {
    if dur.is_zero() {
        return;
    }
    let gate = (Mutex::new(()), Condvar::new());
    let guard = gate
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = gate.1.wait_timeout(guard, dur);
}

#[test]
#[ignore = "requires an X11 display server (run under xvfb-run)"]
fn d3_xvfb_smoke_opens_window_presents_frame_and_completes() {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    builder.with_x11().with_any_thread(true);
    let event_loop = builder
        .build()
        .expect("build X11 winit EventLoop under Xvfb");

    let outcome = run_with_event_loop(event_loop, |handle| -> (CommitId, u64) {
        let config = NestedDisplayConfig::new(SMOKE_WIDTH, SMOKE_HEIGHT, 1)
            .with_commit_timing(NestedCommitTiming::TimerDriven);
        let mut display =
            NestedDisplayDevice::new(config, handle).expect("open Xvfb preview window");

        let out = OutputId(0);
        let scanout = display
            .alloc_scanout(out, PixelFormat::Xrgb8888)
            .expect("allocate Xrgb8888 scanout");

        let stride = scanout.stride;
        let pixel_bytes = usize::try_from(stride)
            .expect("stride fits usize")
            .checked_mul(usize::try_from(SMOKE_HEIGHT).expect("height fits usize"))
            .expect("frame size fits usize");
        let mut pixels = vec![0_u8; pixel_bytes];
        for px in pixels.as_chunks_mut::<4>().0 {
            // Non-black Xrgb8888 test pattern ([B, G, R, X]).
            *px = [0x30, 0x80, 0xE0, 0xFF];
        }

        let full = ScanoutRect::new(0, 0, SMOKE_WIDTH, SMOKE_HEIGHT);
        display
            .write_scanout(scanout.id, full, &pixels, stride)
            .expect("write non-black frame into scanout");

        let clock_origin = Instant::now();
        let commit_id = display
            .commit(out, scanout.id, &[full])
            .expect("commit 1 frame to Xvfb window");

        assert!(
            display.window().wait_presented(1, WATCHDOG_TIMEOUT),
            "expected softbuffer::Buffer::present() to complete within watchdog timeout"
        );

        let mut completed: Option<CommitId> = None;
        let mut events = Vec::new();
        while completed.is_none() {
            let elapsed = clock_origin.elapsed();
            assert!(
                elapsed < WATCHDOG_TIMEOUT,
                "timed out waiting for DisplayEvent::Completed"
            );
            let now_ns = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
            display.tick_timers(MonoTime::from_nanos(now_ns));
            events.clear();
            display.take_events(&mut events);
            for ev in &events {
                if let DisplayEvent::Completed { commit, .. } = ev
                    && *commit == commit_id
                {
                    completed = Some(*commit);
                }
            }
            if completed.is_none() {
                let wait_ns = display
                    .next_timer_deadline()
                    .map_or(2_000_000, |due| due.as_nanos().saturating_sub(now_ns))
                    .clamp(500_000, 20_000_000);
                wait_for_duration(Duration::from_nanos(wait_ns));
            }
        }

        let presented = display.window().presented_count();
        assert!(
            presented >= 1,
            "expected at least 1 presented frame, got {presented}"
        );

        display.close_windows().expect("close Xvfb preview window");
        display.window_mut().shutdown();
        (
            completed.expect("DisplayEvent::Completed received"),
            presented,
        )
    });

    let (commit_id, presented) = outcome.expect("Xvfb winit session exited cleanly");
    assert_eq!(commit_id, CommitId(1));
    assert!(presented >= 1);
}
