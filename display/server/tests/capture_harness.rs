//! Test-only screenshot and screen-capture authorization outer-server harness
//! tests covering denial/expiry/regressed-time enforcement, uncapturable
//! surface masking + fail-closed `UncapturableFull`, quiescent scanout
//! gating, same-origin ownership and strict `Surface` target isolation +
//! `Bind(17)` rejection, and level-triggered capture indicator synchronization.

#![cfg(feature = "test-capture")]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

pub mod support;

use kosmo_capture::{CaptureScope, CaptureTarget, DenyReason, Limits, OutputKey, SurfaceKey};
use kosmo_indicator::PolicyUpdate;
use kosmo_proto::{CallError, Event, InterfaceId, ObjectId, ReplyStatus, Request, SessionRole};
use kosmo_server::{
    CAPTURE_SUBSTITUTE_RGBA, CaptureError, DEFAULT_TRUSTED_BAR_HEIGHT, DisplayEvent, OutputId,
    PeerId, PolicyTable, ServerLoop, ServerLoopConfig,
};
use kosmo_types::MonoTime;
use kosmo_wm::FullscreenPolicy;

use support::golden::matches_golden;
use support::harness::{
    MockHost, connect_app, connect_shell, decode_evt, encode_req, make_server, oid,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 96;
const BAR_H: u32 = DEFAULT_TRUSTED_BAR_HEIGHT;

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba.repeat((w * h) as usize)
}

fn pixel_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * width + x) * 4) as usize;
    [
        pixels[off],
        pixels[off + 1],
        pixels[off + 2],
        pixels[off + 3],
    ]
}

fn strip_bytes(pixels: &[u8], width: u32, height: u32) -> &[u8] {
    &pixels[..(width * height * 4) as usize]
}

#[test]
fn capture_denied_for_no_role_revoked_expired_and_regressed_time() {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app_peer, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );
    let _shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0x40, 0x60, 0x80, 0xFF]),
    );
    let _app_conn = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0x20, 0x50, 0x70, 0xFF]),
    );
    let app_sess = server.core().session_by_peer(app_peer).expect("app").id();
    let shell_sess = server
        .core()
        .session_by_peer(shell_peer)
        .expect("shell")
        .id();

    let t0 = MonoTime::from_nanos(1_000_000);
    host.set_now(t0);
    // 1. No role -> denied, zero pixels, capture_active stays false.
    assert_eq!(
        server
            .core_mut()
            .start_capture(app_sess, CaptureTarget::AllOutputs, t0),
        Err(CaptureError::Denied(DenyReason::NoRole))
    );
    assert!(!server.core().capture_active());
    assert!(!server.core().trusted_state().capture_active);

    // 2. Grant role expiring at t0 + 10ms, start capture: readback before scanout presents
    // CaptureActive must fail with NoCommittedFrame; after commit it succeeds and next_deadline tracks exp.
    let exp = MonoTime::from_nanos(t0.as_nanos() + 10_000_000);
    server
        .core_mut()
        .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp, t0)
        .expect("grant role");
    let cap_id = server
        .core_mut()
        .start_capture(shell_sess, CaptureTarget::AllOutputs, t0)
        .expect("start capture");
    assert!(server.core().capture_active());
    assert_eq!(
        server.read_back_capture(shell_sess, cap_id, 0, t0),
        Err(CaptureError::NoCommittedFrame),
        "readback must fail until CaptureActive is committed to scanout"
    );
    assert_eq!(server.next_deadline(t0), Some(exp));

    server.run_until_idle(&mut host, 256);

    let t_mid = MonoTime::from_nanos(t0.as_nanos() + 5_000_000);
    host.set_now(t_mid);
    assert!(
        server
            .read_back_capture(shell_sess, cap_id, 0, t_mid)
            .is_ok()
    );

    // Dual TimeRegressed channels:
    // (a) GrantRole / StartCapture regressed timestamp (DenyReason::TimeRegressed).
    assert_eq!(
        server
            .core_mut()
            .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp, t0),
        Err(CaptureError::TimeRegressed)
    );
    assert_eq!(
        server
            .core_mut()
            .start_capture(shell_sess, CaptureTarget::AllOutputs, t0),
        Err(CaptureError::TimeRegressed)
    );
    // (b) Mandatory Tick / host-clock regressed timestamp during readback.
    assert_eq!(
        server.read_back_capture(shell_sess, cap_id, 0, t0),
        Err(CaptureError::TimeRegressed)
    );
    assert!(server.core().capture_active());

    // Readback at now == expires_at runs mandatory Tick first, expires capture, returns Err and turns off indicator.
    host.set_now(exp);
    assert_eq!(
        server.read_back_capture(shell_sess, cap_id, 0, exp),
        Err(CaptureError::NotActiveOrExpired)
    );
    assert!(!server.core().capture_active());
    assert!(!server.core().trusted_state().capture_active);

    // 3. Event-loop step_round automatically ticks capture expiry on host.now() reaching exp2.
    let t2 = MonoTime::from_nanos(exp.as_nanos() + 1_000_000);
    let exp2 = MonoTime::from_nanos(t2.as_nanos() + 20_000_000);
    host.set_now(t2);
    server
        .core_mut()
        .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp2, t2)
        .expect("re-grant");
    let cap2 = server
        .core_mut()
        .start_capture(shell_sess, CaptureTarget::AllOutputs, t2)
        .expect("start capture 2");
    server.run_until_idle(&mut host, 256);
    assert!(server.core().capture_active());
    assert_eq!(server.next_deadline(t2), Some(exp2));

    host.set_now(exp2);
    server.run_until_idle(&mut host, 256);
    assert!(!server.core().capture_active());
    assert!(!server.core().trusted_state().capture_active);
    assert_eq!(
        server.read_back_capture(shell_sess, cap2, 0, exp2),
        Err(CaptureError::NotActiveOrExpired)
    );

    // 4. Re-grant, start, revoke -> subsequent readback and start denied.
    let t3 = MonoTime::from_nanos(exp2.as_nanos() + 1_000_000);
    let exp3 = MonoTime::from_nanos(t3.as_nanos() + 20_000_000);
    host.set_now(t3);
    server
        .core_mut()
        .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp3, t3)
        .expect("re-grant 3");
    let cap3 = server
        .core_mut()
        .start_capture(shell_sess, CaptureTarget::AllOutputs, t3)
        .expect("start capture 3");
    server.core_mut().revoke_capture_role(shell_sess);
    assert!(!server.core().capture_active());
    assert_eq!(
        server.read_back_capture(shell_sess, cap3, 0, t3),
        Err(CaptureError::NotActiveOrExpired)
    );
    assert_eq!(
        server
            .core_mut()
            .start_capture(shell_sess, CaptureTarget::AllOutputs, t3),
        Err(CaptureError::Denied(DenyReason::NoRole))
    );

    // 5. Output without configured reserved trusted strip refuses capture start with NoReservedArea.
    let (mut no_bar_srv, mut no_bar_host) =
        make_server(WIDTH, HEIGHT, 0, &[(shell_peer, SessionRole::SHELL)]);
    let _ = connect_shell(
        &mut no_bar_srv,
        &mut no_bar_host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0x40, 0x60, 0x80, 0xFF]),
    );
    let no_bar_sess = no_bar_srv
        .core()
        .session_by_peer(shell_peer)
        .expect("shell")
        .id();
    no_bar_srv
        .core_mut()
        .grant_capture_role(no_bar_sess, CaptureScope::AllOutputs, exp, t0)
        .expect("grant on no-bar server");
    assert_eq!(
        no_bar_srv
            .core_mut()
            .start_capture(no_bar_sess, CaptureTarget::AllOutputs, t0),
        Err(CaptureError::NoReservedArea)
    );
}

#[test]
fn capture_masks_uncapturable_surface_matches_golden_and_fails_closed_on_overflow() {
    // 1. End-to-end golden check verifies ServerLoop::read_back_capture matches committed golden byte-for-byte.
    matches_golden("tp-capture-active-and-masked").expect("capture golden matches");

    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let app_color = [0xE0_u8, 0x30, 0x90, 0xFF];
    let shell_color = [0x40_u8, 0x60, 0x80, 0xFF];

    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app_peer, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");
    let _shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let _app_conn = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, app_color),
    );
    let app_sess = server.core().session_by_peer(app_peer).expect("app").id();
    let shell_sess = server
        .core()
        .session_by_peer(shell_peer)
        .expect("shell")
        .id();

    let t0 = MonoTime::from_nanos(10_000_000);
    let exp = MonoTime::from_nanos(100_000_000);
    host.set_now(t0);
    server
        .core_mut()
        .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp, t0)
        .expect("grant");
    server
        .core_mut()
        .set_surface_uncapturable(app_sess, oid(4), true)
        .expect("mark uncapturable");
    let cap_id = server
        .core_mut()
        .start_capture(shell_sess, CaptureTarget::AllOutputs, t0)
        .expect("start");
    server.run_until_idle(&mut host, 256);

    let (desc, masked) = server
        .read_back_capture(shell_sess, cap_id, 0, t0)
        .expect("masked readback");
    assert_eq!((desc.width(), desc.height()), (WIDTH, HEIGHT));

    // Sensitive app region (y in 48..96) is 100% replaced by frozen substitute color, zero leaked pixels.
    for y in (BAR_H * 2)..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(
                pixel_at(&masked, WIDTH, x, y),
                CAPTURE_SUBSTITUTE_RGBA,
                "uncapturable pixel leaked at ({x}, {y})"
            );
        }
    }
    // Non-uncapturable shell bar (y in 24..48) retains real pixels.
    for y in BAR_H..(BAR_H * 2) {
        for x in 0..WIDTH {
            assert_eq!(pixel_at(&masked, WIDTH, x, y), shell_color);
        }
    }
    // Trusted reserved strip (y in 0..24) is NOT overwritten by the substitute mask.
    let (_, scanout_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&masked, WIDTH, BAR_H),
        strip_bytes(&scanout_px, WIDTH, BAR_H)
    );

    // 2. Stale-frame protection: destroying an uncapturable surface dirties the scene;
    // reading back before recomposition completes MUST return NoCommittedFrame (zero stale pixels).
    let destroy_step = server.core_mut().send_request(
        app_sess,
        &encode_req(oid(4), Request::SurfaceDestroy),
        0,
        0,
    );
    assert!(!destroy_step.closed);
    assert_eq!(
        server.read_back_capture(shell_sess, cap_id, 0, t0),
        Err(CaptureError::NoCommittedFrame),
        "must reject readback while output still holds pre-destroy framebuffer pixels"
    );
    server.run_until_idle(&mut host, 256);
    let (_, after_destroy) = server
        .read_back_capture(shell_sess, cap_id, 0, t0)
        .expect("readback after clean recomposite");
    for y in (BAR_H * 2)..HEIGHT {
        for x in 0..WIDTH {
            assert_ne!(
                pixel_at(&after_destroy, WIDTH, x, y),
                app_color,
                "destroyed uncapturable surface pixels must never appear after recomposite"
            );
        }
    }

    // 2b. Display HolderLost protection: once capture is committed, losing display
    // holder status and destroying an uncapturable surface consumes scene dirty
    // without recompositing; read_back_capture MUST fail closed with
    // NoCommittedFrame rather than returning stale unmasked framebuffer pixels.
    {
        let (mut hl_srv, mut hl_host) = make_server(
            WIDTH,
            HEIGHT,
            BAR_H,
            &[
                (app_peer, SessionRole::APPLICATION),
                (shell_peer, SessionRole::SHELL),
            ],
        );
        hl_srv
            .core_mut()
            .update_policy(PolicyUpdate::Normal)
            .expect("Normal");
        let _ = connect_shell(
            &mut hl_srv,
            &mut hl_host,
            shell_peer,
            WIDTH,
            BAR_H,
            solid(WIDTH, BAR_H, shell_color),
        );
        let _ = connect_app(
            &mut hl_srv,
            &mut hl_host,
            app_peer,
            WIDTH,
            HEIGHT - BAR_H * 2,
            solid(WIDTH, HEIGHT - BAR_H * 2, app_color),
        );
        let hl_app_sess = hl_srv.core().session_by_peer(app_peer).unwrap().id();
        let hl_shell_sess = hl_srv.core().session_by_peer(shell_peer).unwrap().id();
        hl_srv
            .core_mut()
            .set_surface_uncapturable(hl_app_sess, oid(4), true)
            .expect("mark uncapturable");
        hl_srv
            .core_mut()
            .grant_capture_role(hl_shell_sess, CaptureScope::AllOutputs, exp, t0)
            .expect("grant");
        let hl_cap = hl_srv
            .core_mut()
            .start_capture(hl_shell_sess, CaptureTarget::AllOutputs, t0)
            .expect("start");
        hl_host.set_now(t0);
        hl_srv.run_until_idle(&mut hl_host, 256);
        assert!(
            hl_srv
                .read_back_capture(hl_shell_sess, hl_cap, 0, t0)
                .is_ok()
        );

        // Inject HolderLost, destroy the uncapturable surface, and run to idle:
        // scene dirty is drained while unheld (output_dirty becomes false), yet
        // framebuffer still holds pre-destroy real pixels of app_peer.
        hl_host.displays[0].inject_event(DisplayEvent::holder_lost());
        let step = hl_srv.core_mut().send_request(
            hl_app_sess,
            &encode_req(oid(4), Request::SurfaceDestroy),
            0,
            0,
        );
        assert!(!step.closed);
        hl_srv.run_until_idle(&mut hl_host, 256);
        assert_eq!(
            hl_srv.read_back_capture(hl_shell_sess, hl_cap, 0, t0),
            Err(CaptureError::NoCommittedFrame),
            "read_back_capture must reject stale unheld framebuffer after HolderLost"
        );
    }

    // 3. set_capture_limits rejects replacement while grants or captures exist.
    assert_eq!(
        server.core_mut().set_capture_limits(Limits {
            grants: 2,
            active_captures: 2,
            uncapturable_surfaces: 1,
        }),
        Err(CaptureError::LimitsLocked)
    );

    // 4. UncapturableFull fails closed on real client surfaces: stops active captures,
    // extinguishes indicator, refuses readback and further capture, and locks limits.
    let app2_peer = PeerId(3);
    let (mut tight_srv, mut tight_host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app_peer, SessionRole::APPLICATION),
            (app2_peer, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );
    tight_srv
        .core_mut()
        .set_capture_limits(Limits {
            grants: 2,
            active_captures: 2,
            uncapturable_surfaces: 1,
        })
        .expect("configure tight limits before any capture state");
    let _ = connect_shell(
        &mut tight_srv,
        &mut tight_host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let _ = connect_app(
        &mut tight_srv,
        &mut tight_host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, app_color),
    );
    let _ = connect_app(
        &mut tight_srv,
        &mut tight_host,
        app2_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0x10, 0x90, 0x40, 0xFF]),
    );
    let tight_app1 = tight_srv
        .core()
        .session_by_peer(app_peer)
        .expect("app1")
        .id();
    let tight_app2 = tight_srv
        .core()
        .session_by_peer(app2_peer)
        .expect("app2")
        .id();
    let tight_shell = tight_srv
        .core()
        .session_by_peer(shell_peer)
        .expect("shell")
        .id();

    tight_host.set_now(t0);
    tight_srv
        .core_mut()
        .grant_capture_role(tight_shell, CaptureScope::AllOutputs, exp, t0)
        .expect("grant");
    let cap_active = tight_srv
        .core_mut()
        .start_capture(tight_shell, CaptureTarget::AllOutputs, t0)
        .expect("start");
    tight_srv.run_until_idle(&mut tight_host, 256);

    tight_srv
        .core_mut()
        .set_surface_uncapturable(tight_app1, oid(4), true)
        .expect("first real surface fills uncapturable capacity");
    assert!(tight_srv.core().capture_active());

    assert_eq!(
        tight_srv
            .core_mut()
            .set_surface_uncapturable(tight_app2, oid(4), true),
        Err(CaptureError::UncapturableFull)
    );
    assert!(tight_srv.core().capture_is_fail_closed());
    assert!(!tight_srv.core().capture_active());
    assert!(!tight_srv.core().trusted_state().capture_active);
    assert_eq!(
        tight_srv.read_back_capture(tight_shell, cap_active, 0, t0),
        Err(CaptureError::UncapturableFull)
    );
    assert_eq!(
        tight_srv
            .core_mut()
            .start_capture(tight_shell, CaptureTarget::AllOutputs, t0),
        Err(CaptureError::UncapturableFull)
    );
    assert_eq!(
        tight_srv.core_mut().set_capture_limits(Limits::DEFAULT),
        Err(CaptureError::LimitsLocked)
    );
}

#[test]
fn capture_enforces_same_origin_ownership_scope_and_bind_17_unsupported() {
    let app_a = PeerId(1);
    let app_b = PeerId(2);
    let shell_peer = PeerId(3);
    let color_a = [0x20_u8, 0x40, 0x60, 0xFF];
    let color_b = [0xD0_u8, 0x60, 0x20, 0xFF];
    let shell_color = [0x44_u8, 0x88, 0xCC, 0xFF];
    let app_h = HEIGHT - BAR_H * 2;

    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app_a, SessionRole::APPLICATION),
            (app_b, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );
    let _shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let conn_a = connect_app(
        &mut server,
        &mut host,
        app_a,
        WIDTH,
        app_h,
        solid(WIDTH, app_h, color_a),
    );
    // app_b connects second and takes fullscreen foreground, occluding app_a in the output scene.
    let conn_b = connect_app(
        &mut server,
        &mut host,
        app_b,
        WIDTH,
        app_h,
        solid(WIDTH, app_h, color_b),
    );
    let sess_a = server.core().session_by_peer(app_a).expect("sess_a").id();
    let sess_b = server.core().session_by_peer(app_b).expect("sess_b").id();
    let shell_sess = server
        .core()
        .session_by_peer(shell_peer)
        .expect("shell_sess")
        .id();
    let surf_a = server
        .core()
        .surface_key_for(sess_a, oid(4))
        .expect("surf_a");
    let surf_b = server
        .core()
        .surface_key_for(sess_b, oid(4))
        .expect("surf_b");

    let t0 = MonoTime::from_nanos(5_000_000);
    let exp = MonoTime::from_nanos(50_000_000);
    host.set_now(t0);
    server
        .core_mut()
        .grant_capture_role(
            sess_a,
            CaptureScope::Surface(SurfaceKey::new(surf_a)),
            exp,
            t0,
        )
        .expect("grant A Surface(surf_a)");

    // Session A attempting to capture Session B's surface -> ScopeMismatch.
    assert_eq!(
        server.core_mut().start_capture(
            sess_a,
            CaptureTarget::Surface(SurfaceKey::new(surf_b)),
            t0,
        ),
        Err(CaptureError::Denied(DenyReason::ScopeMismatch))
    );
    // Session A attempting to capture Output(0) with Surface grant -> ScopeMismatch.
    assert_eq!(
        server
            .core_mut()
            .start_capture(sess_a, CaptureTarget::Output(OutputKey::new(0)), t0),
        Err(CaptureError::Denied(DenyReason::ScopeMismatch))
    );

    let cap_a = server
        .core_mut()
        .start_capture(sess_a, CaptureTarget::Surface(SurfaceKey::new(surf_a)), t0)
        .expect("A starts capture on surf_a");
    server.run_until_idle(&mut host, 256);

    // Session B attempting to readback with a far-future timestamp or stop A's capture -> NotOwner
    // BEFORE Tick, so B cannot expire A's capture or poison CaptureAuth::last_time!
    let evil_future = MonoTime::from_nanos(exp.as_nanos() + 10_000_000);
    assert_eq!(
        server.read_back_capture(sess_b, cap_a, 0, evil_future),
        Err(CaptureError::NotOwner)
    );
    assert_eq!(
        server.core_mut().stop_capture(sess_b, cap_a),
        Err(CaptureError::NotOwner)
    );
    assert!(server.core().capture_active());

    // Strict CaptureTarget::Surface isolation: returns ONLY surf_a's placed dimensions and pixels
    // (zero pixels from occluding app_b, zero shell bar pixels, zero trusted strip pixels).
    let (surf_desc, surf_px) = server
        .read_back_capture(sess_a, cap_a, 0, t0)
        .expect("A reads back surf_a cleanly");
    assert_eq!((surf_desc.width(), surf_desc.height()), (WIDTH, app_h));
    let mut b_pixel_count = 0_usize;
    let mut shell_pixel_count = 0_usize;
    for px in surf_px.as_chunks::<4>().0 {
        if *px == color_b {
            b_pixel_count += 1;
        }
        if *px == shell_color {
            shell_pixel_count += 1;
        }
        assert_eq!(
            *px, color_a,
            "Surface target readback must contain exclusively surf_a pixels"
        );
    }
    assert_eq!(b_pixel_count, 0);
    assert_eq!(shell_pixel_count, 0);

    // Marking surf_a uncapturable masks the Surface target readback completely with substitute color.
    server
        .core_mut()
        .set_surface_uncapturable(sess_a, oid(4), true)
        .expect("mark surf_a uncapturable");
    server.run_until_idle(&mut host, 256);
    let (masked_desc, masked_px) = server
        .read_back_capture(sess_a, cap_a, 0, t0)
        .expect("masked surf_a readback");
    assert_eq!((masked_desc.width(), masked_desc.height()), (WIDTH, app_h));
    for px in masked_px.as_chunks::<4>().0 {
        assert_eq!(*px, CAPTURE_SUBSTITUTE_RGBA);
    }

    // Readback-phase ScopeMismatch when a targeted surface is no longer placed on the output.
    server
        .core_mut()
        .grant_capture_role(
            shell_sess,
            CaptureScope::Surface(SurfaceKey::new(surf_b)),
            exp,
            t0,
        )
        .expect("grant shell Surface(surf_b)");
    let cap_b = server
        .core_mut()
        .start_capture(
            shell_sess,
            CaptureTarget::Surface(SurfaceKey::new(surf_b)),
            t0,
        )
        .expect("shell starts capture on surf_b");
    server.run_until_idle(&mut host, 256);
    host.transport.disconnect(conn_b);
    server.run_until_idle(&mut host, 256);
    assert_eq!(
        server.read_back_capture(shell_sess, cap_b, 0, t0),
        Err(CaptureError::ScopeMismatch),
        "readback must return ScopeMismatch once target surface leaves the output"
    );

    // Protocol Bind(17) still unconditionally returns Unsupported even under test-capture.
    let _ = host.transport.drain_replies_and_events(conn_a);
    host.transport.send_call(
        conn_a,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 1,
                interface: InterfaceId::Capture.number(),
                new_id: oid(20),
                version: 1,
            },
        ),
        None,
    );
    server.run_until_idle(&mut host, 128);
    let (replies, _) = host.transport.drain_replies_and_events(conn_a);
    assert_eq!(replies.len(), 1);
    assert_eq!(
        decode_evt(&replies[0], InterfaceId::Session),
        Event::Reply {
            status: ReplyStatus::Error(CallError::Unsupported),
            detail: u32::from(InterfaceId::Capture.number()),
        }
    );
}

#[test]
fn capture_indicator_level_syncs_across_start_stop_expiry_and_session_close() {
    let app_peer = PeerId(1);
    let cap_peer = PeerId(2);
    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app_peer, SessionRole::APPLICATION),
            (cap_peer, SessionRole::APPLICATION),
        ],
    );
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");
    let _app_conn = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x20, 0x40, 0x60, 0xFF]),
    );
    let cap_conn = connect_app(
        &mut server,
        &mut host,
        cap_peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x30, 0x50, 0x70, 0xFF]),
    );
    let cap_sess = server.core().session_by_peer(cap_peer).expect("cap").id();

    let (_, inactive_px) = host.committed_pixels();
    assert!(!server.core().trusted_state().capture_active);

    // 1. Start two overlapping captures -> readback stays blocked until scanout commits CaptureActive.
    let t0 = MonoTime::from_nanos(1_000_000);
    let exp = MonoTime::from_nanos(50_000_000);
    host.set_now(t0);
    server
        .core_mut()
        .grant_capture_role(cap_sess, CaptureScope::AllOutputs, exp, t0)
        .expect("grant");
    let c1 = server
        .core_mut()
        .start_capture(cap_sess, CaptureTarget::AllOutputs, t0)
        .expect("start 1");
    assert!(server.core().trusted_state().capture_active);
    assert_eq!(
        server.read_back_capture(cap_sess, c1, 0, t0),
        Err(CaptureError::NoCommittedFrame)
    );
    server.run_until_idle(&mut host, 128);

    let (_, first_readback_px) = server
        .read_back_capture(cap_sess, c1, 0, t0)
        .expect("first readback after scanout commit");
    assert_ne!(
        strip_bytes(&first_readback_px, WIDTH, BAR_H),
        strip_bytes(&inactive_px, WIDTH, BAR_H),
        "CaptureActive indicator must be presented on scanout no later than first readback"
    );

    let c2 = server
        .core_mut()
        .start_capture(cap_sess, CaptureTarget::AllOutputs, t0)
        .expect("start 2");
    server.run_until_idle(&mut host, 128);
    let (_, active_scanout_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&active_scanout_px, WIDTH, BAR_H),
        strip_bytes(&first_readback_px, WIDTH, BAR_H)
    );

    // Stopping c1 while c2 stays active keeps indicator lit.
    server
        .core_mut()
        .stop_capture(cap_sess, c1)
        .expect("stop c1");
    server.run_until_idle(&mut host, 128);
    assert!(server.core().trusted_state().capture_active);

    // Stopping last capture c2 extinguishes indicator back to CaptureInactive.
    server
        .core_mut()
        .stop_capture(cap_sess, c2)
        .expect("stop c2");
    server.run_until_idle(&mut host, 128);
    assert!(!server.core().trusted_state().capture_active);
    let (_, after_stop_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&after_stop_px, WIDTH, BAR_H),
        strip_bytes(&inactive_px, WIDTH, BAR_H)
    );

    // 2. Expiry extinguishes indicator.
    let c3 = server
        .core_mut()
        .start_capture(cap_sess, CaptureTarget::AllOutputs, t0)
        .expect("start 3");
    server.run_until_idle(&mut host, 128);
    assert!(server.core().trusted_state().capture_active);
    host.set_now(exp);
    assert_eq!(
        server.read_back_capture(cap_sess, c3, 0, exp),
        Err(CaptureError::NotActiveOrExpired)
    );
    server.run_until_idle(&mut host, 128);
    assert!(!server.core().trusted_state().capture_active);
    let (_, after_exp_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&after_exp_px, WIDTH, BAR_H),
        strip_bytes(&inactive_px, WIDTH, BAR_H)
    );

    // 3. Session close extinguishes indicator cleanly.
    let t2 = MonoTime::from_nanos(exp.as_nanos() + 1_000_000);
    let exp2 = MonoTime::from_nanos(t2.as_nanos() + 50_000_000);
    host.set_now(t2);
    server
        .core_mut()
        .grant_capture_role(cap_sess, CaptureScope::AllOutputs, exp2, t2)
        .expect("grant 2");
    let _c4 = server
        .core_mut()
        .start_capture(cap_sess, CaptureTarget::AllOutputs, t2)
        .expect("start 4");
    server.run_until_idle(&mut host, 128);
    assert!(server.core().trusted_state().capture_active);

    host.transport.disconnect(cap_conn);
    server.run_until_idle(&mut host, 128);
    assert!(!server.core().capture_active());
    assert!(!server.core().trusted_state().capture_active);
    let (_, after_close_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&after_close_px, WIDTH, BAR_H),
        strip_bytes(&inactive_px, WIDTH, BAR_H)
    );
}

#[test]
fn capture_enforces_cross_output_scope_mismatch_on_dual_output_server() {
    let shell_peer = PeerId(2);
    let mut cfg = ServerLoopConfig::default().with_trusted_bar_height(BAR_H);
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    let pt =
        PolicyTable::new(cfg.base_config.quotas).with_peer(shell_peer, SessionRole::SHELL, None);
    let mut host = MockHost::new(WIDTH, HEIGHT);
    host.displays[0].add_output(OutputId(1), WIDTH, HEIGHT);
    let policy = FullscreenPolicy::new(WIDTH, HEIGHT).with_trusted_reserved_height(BAR_H);
    let mut server = ServerLoop::new(cfg, pt, policy, &mut host).expect("dual-output ServerLoop");
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");

    let _shell = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0x40, 0x60, 0x80, 0xFF]),
    );
    let shell_sess = server.core().session_by_peer(shell_peer).unwrap().id();
    let t0 = MonoTime::from_nanos(10_000_000);
    let exp = MonoTime::from_nanos(100_000_000);
    host.set_now(t0);

    server
        .core_mut()
        .grant_capture_role(shell_sess, CaptureScope::Output(OutputKey::new(0)), exp, t0)
        .expect("grant Output(0)");
    let cap_id = server
        .core_mut()
        .start_capture(shell_sess, CaptureTarget::Output(OutputKey::new(0)), t0)
        .expect("start Output(0)");
    server.run_until_idle(&mut host, 256);

    assert!(
        server.read_back_capture(shell_sess, cap_id, 0, t0).is_ok(),
        "authorized Output(0) readback must succeed"
    );
    assert_eq!(
        server.read_back_capture(shell_sess, cap_id, 1, t0),
        Err(CaptureError::ScopeMismatch),
        "readback on unauthorized second Output(1) must fail with ScopeMismatch"
    );
}
