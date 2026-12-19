//! Integration tests for server-side trusted presentation, verification-key
//! isolation, fail-closed policy transitions, stuck-shell degradation,
//! release-build zero capture, and fixed-seed pixel invariance.

#![forbid(unsafe_code)]

pub mod support;

use kosmo_compositor::FrameBuffer;
use kosmo_focus::{ReservedKey, ReservedKind};
use kosmo_indicator::{
    AppId, AssetKey, OutputKey as IndicatorOutputKey, PolicyState, PolicyUpdate, ShellHealth,
};
use kosmo_proto::{
    CallError, DamageRectList, Direction, Event, InterfaceId, Message, ObjectId, RawDamageRect,
    ReplyStatus, Request, SessionRole, ShellLayer, ShellRequest, decode_with_interface,
};
use kosmo_server::{
    DEFAULT_CHECK_KEY, DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS, DEFAULT_STOP_KEY, DEFAULT_SWITCH_KEY,
    DEFAULT_TRUSTED_BAR_HEIGHT, FallbackAppIdRejected, OwnedBitmap, PeerId, PolicyDecision,
    PolicyEvent, PolicyTable, ServerLoop, ServerLoopConfig, StopRequest, StopScope, WindowPolicy,
    fallback_app_id,
};
use kosmo_types::{HidUsage, KeyState, MonoTime, PixelFormat};
use kosmo_wm::FullscreenPolicy;

use support::harness::{
    MockHost, connect_app, connect_shell, decode_evt, encode_req, make_server, oid,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 96;
const BAR_H: u32 = DEFAULT_TRUSTED_BAR_HEIGHT;

/// Wrapper around [`FullscreenPolicy`] counting every `PolicyEvent::GlobalKey`
/// dispatched to the window policy.
struct CountingPolicy {
    inner: FullscreenPolicy,
    global_key_events: Vec<PolicyEvent>,
}

impl CountingPolicy {
    fn new(width: u32, height: u32, trusted_bar_height: u32) -> Self {
        Self {
            inner: FullscreenPolicy::new(width, height)
                .with_trusted_reserved_height(trusted_bar_height),
            global_key_events: Vec::new(),
        }
    }
}

impl WindowPolicy for CountingPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        if matches!(event, PolicyEvent::GlobalKey { .. }) {
            self.global_key_events.push(event);
        }
        self.inner.handle(event, out);
    }
}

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

fn collect_keyboard_keys(host: &mut MockHost, conn: kosmo_server::ConnId) -> Vec<HidUsage> {
    let mut usages = Vec::new();
    let (_, events) = host.transport.drain_replies_and_events(conn);
    for raw in events {
        if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&raw, InterfaceId::Keyboard, 1, Direction::Event)
        {
            usages.push(event.usage);
        }
    }
    usages
}

#[test]
fn check_key_dispatches_only_to_indicator_without_policy_or_client_leak() {
    let default_cfg = ServerLoopConfig::default();
    assert!(
        default_cfg.reserved_keys.contains(&ReservedKey {
            usage: DEFAULT_STOP_KEY,
            kind: ReservedKind::Stop,
        }),
        "default reserved keys must register Stop key (F12)"
    );
    assert!(
        default_cfg.reserved_keys.contains(&ReservedKey {
            usage: DEFAULT_CHECK_KEY,
            kind: ReservedKind::System,
        }),
        "default reserved keys must register verification key (F11) as System"
    );
    assert!(
        default_cfg.reserved_keys.contains(&ReservedKey {
            usage: DEFAULT_SWITCH_KEY,
            kind: ReservedKind::System,
        }),
        "default reserved keys must register switch key (F10) as System"
    );

    let app_peer = PeerId(0x0012_34AB);
    let shell_peer = PeerId(2);
    let mut cfg = default_cfg.with_trusted_bar_height(BAR_H);
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);
    let mut host = MockHost::new(WIDTH, HEIGHT);
    let policy = CountingPolicy::new(WIDTH, HEIGHT, BAR_H);
    let mut server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new");
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal policy");

    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0x80, 0x90, 0xA0, 0xFF]),
    );
    let app_conn = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0x20, 0x40, 0x60, 0xFF]),
    );
    let _ = host.transport.drain_replies_and_events(app_conn);
    let _ = host.transport.drain_replies_and_events(shell_conn);

    // Shell attempt to place on ShellLayer::Trusted or overlapping (0, 0, 320, 24) is rejected.
    // connect_shell already committed 1 queued SurfaceCommit, so queued_before = 1.
    host.transport.send_call(
        shell_conn,
        encode_req(
            oid(4),
            Request::Shell(ShellRequest::SetPlacement {
                queued_before: 1,
                layer: ShellLayer::Trusted,
                x: 0,
                y: 0,
                width: WIDTH,
                height: BAR_H,
            }),
        ),
        None,
    );
    host.transport.send_call(
        shell_conn,
        encode_req(
            oid(4),
            Request::Shell(ShellRequest::SetPlacement {
                queued_before: 1,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: WIDTH,
                height: BAR_H,
            }),
        ),
        None,
    );
    server.run_until_idle(&mut host, 256);
    let (shell_replies, _) = host.transport.drain_replies_and_events(shell_conn);
    assert_eq!(shell_replies.len(), 2);
    assert_eq!(
        decode_evt(&shell_replies[0], InterfaceId::Session),
        Event::Reply {
            status: ReplyStatus::Error(CallError::PermissionDenied),
            detail: u32::from(InterfaceId::ShellSurface.number()),
        },
        "ShellLayer::Trusted placement must fail with PermissionDenied"
    );
    assert_eq!(
        decode_evt(&shell_replies[1], InterfaceId::Session),
        Event::Reply {
            status: ReplyStatus::Error(CallError::InvalidArgument),
            detail: 0,
        },
        "overlapping reserved-strip placement must fail with InvalidArgument"
    );

    let (_, before_px) = host.committed_pixels();
    let gen_before = server.core().focus_generation();
    let holder_before = server.core().focus_holder();
    let fg_before = server.core().focus().foreground();

    // Press server-reserved check key F11: must NOT reach client or WindowPolicy.
    let t_press = MonoTime::from_nanos(host.now.as_nanos() + 5_000_000);
    host.set_now(t_press);
    host.inject_key(DEFAULT_CHECK_KEY, KeyState::Press, t_press);
    server.run_until_idle(&mut host, 256);

    assert!(server.core().trusted_state().check_key_held);
    assert_eq!(
        server.core().trusted_state().foreground_app,
        Some(fallback_app_id(app_peer))
    );
    assert_eq!(server.core().policy().global_key_events.len(), 0);
    assert_eq!(server.core().focus_generation(), gen_before);
    assert_eq!(server.core().focus_holder(), holder_before);
    assert_eq!(server.core().focus().foreground(), fg_before);
    assert!(collect_keyboard_keys(&mut host, app_conn).is_empty());

    // Positive control: a normal key injected right after F11 Press DOES reach app_conn.
    let key_a = HidUsage::new(0x07, 0x04);
    let t_key_a = MonoTime::from_nanos(t_press.as_nanos() + 1_000_000);
    host.set_now(t_key_a);
    host.inject_key(key_a, KeyState::Press, t_key_a);
    server.run_until_idle(&mut host, 256);
    assert_eq!(collect_keyboard_keys(&mut host, app_conn), vec![key_a]);

    let (_, revealed_px) = host.committed_pixels();
    assert_ne!(
        strip_bytes(&revealed_px, WIDTH, BAR_H),
        strip_bytes(&before_px, WIDTH, BAR_H),
        "holding F11 must reveal foreground identity in the reserved bar"
    );

    // Namespace isolation negative case: fallback-tagged AppIds are rejected from explicit
    // registration, and an unmapped peer whose PeerId.0 matches an explicitly registered AppId
    // MUST still render the hex fallback rather than the registered stand-in bitmap.
    let tagged_id = fallback_app_id(app_peer);
    let custom_color = [0x33_u8, 0x99, 0xCC, 0xFF];
    let rejected_bmp = OwnedBitmap::from_rgba(80, 24, custom_color.repeat(80 * 24)).expect("bmp");
    assert_eq!(
        server
            .core_mut()
            .trusted_presentation_mut()
            .app_bitmaps_mut()
            .register(tagged_id, rejected_bmp),
        Err(FallbackAppIdRejected(tagged_id))
    );
    assert_eq!(
        server.core_mut().set_peer_app_id(app_peer, tagged_id),
        Err(FallbackAppIdRejected(tagged_id))
    );

    let explicit_id = AppId::new(0x0012_34AB);
    let bmp = OwnedBitmap::from_rgba(80, 24, custom_color.repeat(80 * 24)).expect("bitmap");
    assert_eq!(
        server
            .core_mut()
            .trusted_presentation_mut()
            .app_bitmaps_mut()
            .register(explicit_id, bmp),
        Ok(None)
    );

    // Release F11 -> hides reveal, zero policy/client leaks; positive control key still reaches app.
    let t_rel = MonoTime::from_nanos(t_key_a.as_nanos() + 5_000_000);
    host.set_now(t_rel);
    host.inject_key(DEFAULT_CHECK_KEY, KeyState::Release, t_rel);
    server.run_until_idle(&mut host, 256);
    assert!(!server.core().trusted_state().check_key_held);
    assert_eq!(server.core().policy().global_key_events.len(), 0);
    assert_eq!(server.core().focus_generation(), gen_before);
    assert!(collect_keyboard_keys(&mut host, app_conn).is_empty());

    let key_b = HidUsage::new(0x07, 0x05);
    let t_key_b = MonoTime::from_nanos(t_rel.as_nanos() + 1_000_000);
    host.set_now(t_key_b);
    host.inject_key(key_b, KeyState::Press, t_key_b);
    server.run_until_idle(&mut host, 256);
    assert_eq!(collect_keyboard_keys(&mut host, app_conn), vec![key_b]);

    let (_, hidden_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&hidden_px, WIDTH, BAR_H),
        strip_bytes(&before_px, WIDTH, BAR_H),
        "releasing F11 must hide foreground identity"
    );

    // Re-press F11 while app_peer is STILL unmapped: must render hex fallback, NOT custom_color.
    let t_unmapped_press = MonoTime::from_nanos(t_key_b.as_nanos() + 5_000_000);
    host.set_now(t_unmapped_press);
    host.inject_key(DEFAULT_CHECK_KEY, KeyState::Press, t_unmapped_press);
    server.run_until_idle(&mut host, 256);
    let (_, unmapped_reveal_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&unmapped_reveal_px, WIDTH, BAR_H),
        strip_bytes(&revealed_px, WIDTH, BAR_H),
        "unmapped peer must render hex fallback even when an explicit AppId with matching low bits is registered"
    );
    assert_ne!(pixel_at(&unmapped_reveal_px, WIDTH, 240, 0), custom_color);

    // Explicitly associate app_peer with explicit_id -> now stand-in bitmap overrides hex fallback.
    server
        .core_mut()
        .set_peer_app_id(app_peer, explicit_id)
        .expect("explicit app id");
    server.run_until_idle(&mut host, 256);
    let (_, custom_px) = host.committed_pixels();
    assert_eq!(pixel_at(&custom_px, WIDTH, 240, 0), custom_color);
    assert_eq!(pixel_at(&custom_px, WIDTH, 319, 23), custom_color);
    assert_eq!(server.core().policy().global_key_events.len(), 0);
    assert_eq!(server.core().focus_generation(), gen_before);
}

#[test]
fn check_key_with_no_foreground_app_renders_foreground_none() {
    let (mut server, mut host) = make_server(WIDTH, HEIGHT, BAR_H, &[]);
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");
    server.run_until_idle(&mut host, 256);

    let t_press = MonoTime::from_nanos(host.now.as_nanos() + 5_000_000);
    host.set_now(t_press);
    host.inject_key(DEFAULT_CHECK_KEY, KeyState::Press, t_press);
    server.run_until_idle(&mut host, 256);

    let plan = server
        .core()
        .indicator()
        .draw_plan_for(IndicatorOutputKey::new(0))
        .expect("plan");
    assert!(
        plan.commands
            .iter()
            .any(|cmd| cmd.asset == AssetKey::ForegroundNone),
        "expected ForegroundNone command when no app is active"
    );
}

#[test]
fn policy_disconnect_from_normal_or_restricted_fails_closed_to_unknown() {
    let app_peer = PeerId(1);
    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[(app_peer, SessionRole::APPLICATION)],
    );

    // Initial first frame before any policy update must already render PolicyState::Unknown.
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Unknown);
    let (_, initial_unknown_px) = host.committed_pixels();

    let _app = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x20, 0x38, 0x58, 0xFF]),
    );

    // Transition to Normal -> pixels in reserved bar must change.
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Normal);
    let (_, normal_px) = host.committed_pixels();
    assert_ne!(
        strip_bytes(&normal_px, WIDTH, BAR_H),
        strip_bytes(&initial_unknown_px, WIDTH, BAR_H)
    );

    // Disconnect from Normal -> immediately Unknown, strictly distinct from Normal.
    let _ = server.core_mut().disconnect_policy();
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Unknown);
    let (_, disc_from_normal_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&disc_from_normal_px, WIDTH, BAR_H),
        strip_bytes(&initial_unknown_px, WIDTH, BAR_H)
    );
    assert_ne!(
        strip_bytes(&disc_from_normal_px, WIDTH, BAR_H),
        strip_bytes(&normal_px, WIDTH, BAR_H)
    );

    // Transition to Restricted then disconnect -> returns immediately to Unknown.
    server
        .core_mut()
        .update_policy(PolicyUpdate::Restricted {
            short_code: b"7F3A".to_vec(),
            elapsed_s: 42,
        })
        .expect("Restricted");
    server.run_until_idle(&mut host, 256);
    let (_, restricted_px) = host.committed_pixels();
    assert_ne!(
        strip_bytes(&restricted_px, WIDTH, BAR_H),
        strip_bytes(&initial_unknown_px, WIDTH, BAR_H)
    );

    let _ = server.core_mut().disconnect_policy();
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Unknown);
    let (_, disc_from_restricted_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&disc_from_restricted_px, WIDTH, BAR_H),
        strip_bytes(&initial_unknown_px, WIDTH, BAR_H)
    );

    // Rejected policy update while Normal must also fail closed to Unknown.
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Normal);
    let rejected = server.core_mut().update_policy(PolicyUpdate::Restricted {
        short_code: b"bad!".to_vec(),
        elapsed_s: 1,
    });
    assert!(rejected.is_err(), "invalid short_code must be rejected");
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().trusted_state().policy, PolicyState::Unknown);
    let (_, rejected_unknown_px) = host.committed_pixels();
    assert_eq!(
        strip_bytes(&rejected_unknown_px, WIDTH, BAR_H),
        strip_bytes(&initial_unknown_px, WIDTH, BAR_H)
    );
}

#[test]
fn stuck_shell_stop_via_f12_and_degraded_control_reaches_stop_port() {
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
    let _shell = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0xCC, 0xD4, 0xE0, 0xFF]),
    );
    let _app = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0x28, 0x48, 0x68, 0xFF]),
    );

    // While shell is healthy, degraded-only control is inactive.
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    assert_eq!(server.trigger_degraded_stop(&mut host), Ok(None));
    assert!(host.stop_port.requests.is_empty());

    // Freeze shell: send ping and advance virtual clock past UNRESPONSIVE_TIMEOUT_NS.
    let ping_time = host.now;
    let ping = server
        .ping_peer(shell_peer, ping_time, true, &mut host)
        .expect("shell ping");
    assert!(ping.0);
    let timeout_time =
        MonoTime::from_nanos(ping_time.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS);
    host.set_now(timeout_time);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);

    // 1. Hardware reserved F12 stop key delivers Priority-0 StopRequest immediately.
    let t_f12 = MonoTime::from_nanos(timeout_time.as_nanos() + 1_000_000);
    host.set_now(t_f12);
    host.inject_key(DEFAULT_STOP_KEY, KeyState::Press, t_f12);
    server.run_until_idle(&mut host, 256);
    assert_eq!(
        host.stop_port.requests,
        vec![StopRequest {
            peer: app_peer,
            scope: StopScope::FocusedJobs,
        }]
    );

    // 2. Server degraded stop control also delivers Priority-0 StopRequest without blocking on shell.
    let stop_id = server
        .trigger_degraded_stop(&mut host)
        .expect("stop port ok")
        .expect("stop submitted");
    assert_eq!(stop_id.0, 2);
    assert_eq!(host.stop_port.requests.len(), 2);
    assert_eq!(
        host.stop_port.requests[1],
        StopRequest {
            peer: app_peer,
            scope: StopScope::FocusedJobs,
        }
    );
}

#[test]
fn stuck_shell_switch_via_f10_and_degraded_control_cycles_apps_and_routes_keys() {
    let app1_peer = PeerId(1);
    let app2_peer = PeerId(2);
    let shell_peer = PeerId(3);
    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[
            (app1_peer, SessionRole::APPLICATION),
            (app2_peer, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );
    let _shell = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0xCC, 0xD4, 0xE0, 0xFF]),
    );
    let app1_conn = connect_app(
        &mut server,
        &mut host,
        app1_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0xAA, 0x30, 0x30, 0xFF]),
    );
    let app2_conn = connect_app(
        &mut server,
        &mut host,
        app2_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, [0x30, 0x30, 0xAA, 0xFF]),
    );
    let _ = host.transport.drain_replies_and_events(app1_conn);
    let _ = host.transport.drain_replies_and_events(app2_conn);

    // App 2 is currently foreground; while shell is healthy, degraded switch is rejected.
    assert_eq!(
        server.core().trusted_state().foreground_app,
        Some(fallback_app_id(app2_peer))
    );
    let gen_healthy = server.core().focus_generation();
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    assert!(!server.trigger_degraded_switch(&mut host));
    assert_eq!(server.core().focus_generation(), gen_healthy);
    assert_eq!(
        server.core().trusted_state().foreground_app,
        Some(fallback_app_id(app2_peer))
    );

    // Freeze shell until ShellHealth::Unresponsive.
    let ping_time = host.now;
    let _ = server.ping_peer(shell_peer, ping_time, true, &mut host);
    let timeout_time =
        MonoTime::from_nanos(ping_time.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS);
    host.set_now(timeout_time);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);
    let plan = server
        .core()
        .indicator()
        .draw_plan_for(IndicatorOutputKey::new(0))
        .expect("plan");
    assert!(
        plan.commands
            .iter()
            .any(|cmd| cmd.asset == AssetKey::DegradedSwitch)
    );

    // 1. Hardware reserved F10 cycles focus & foreground from app2 -> app1 and advances FocusGen.
    let gen0 = server.core().focus_generation();
    let t_f10 = MonoTime::from_nanos(timeout_time.as_nanos() + 1_000_000);
    host.set_now(t_f10);
    host.inject_key(DEFAULT_SWITCH_KEY, KeyState::Press, t_f10);
    server.run_until_idle(&mut host, 256);
    let gen1 = server.core().focus_generation();
    assert!(gen1 > gen0, "F10 switch must increment FocusGen");
    assert_eq!(
        server.core().trusted_state().foreground_app,
        Some(fallback_app_id(app1_peer))
    );
    let _ = host.transport.drain_replies_and_events(app1_conn);
    let _ = host.transport.drain_replies_and_events(app2_conn);

    // Subsequent normal key ('a', 0x07:0x04) routes exclusively to app1.
    let key_a = HidUsage::new(0x07, 0x04);
    let t_a = MonoTime::from_nanos(t_f10.as_nanos() + 1_000_000);
    host.set_now(t_a);
    host.inject_key(key_a, KeyState::Press, t_a);
    server.run_until_idle(&mut host, 256);
    assert_eq!(collect_keyboard_keys(&mut host, app1_conn), vec![key_a]);
    assert!(collect_keyboard_keys(&mut host, app2_conn).is_empty());

    // 2. Server degraded switch control cycles focus & foreground from app1 -> app2.
    assert!(server.trigger_degraded_switch(&mut host));
    server.run_until_idle(&mut host, 256);
    let gen2 = server.core().focus_generation();
    assert!(gen2 > gen1, "degraded switch must increment FocusGen");
    assert_eq!(
        server.core().trusted_state().foreground_app,
        Some(fallback_app_id(app2_peer))
    );
    let _ = host.transport.drain_replies_and_events(app1_conn);
    let _ = host.transport.drain_replies_and_events(app2_conn);

    let key_b = HidUsage::new(0x07, 0x05);
    let t_b = MonoTime::from_nanos(t_a.as_nanos() + 2_000_000);
    host.set_now(t_b);
    host.inject_key(key_b, KeyState::Press, t_b);
    server.run_until_idle(&mut host, 256);
    assert!(collect_keyboard_keys(&mut host, app1_conn).is_empty());
    assert_eq!(collect_keyboard_keys(&mut host, app2_conn), vec![key_b]);
}

#[test]
fn untrusted_shell_bar_dims_in_compositor_with_zero_trusted_writes_outside_reserved_and_restores_on_recovery()
 {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let shell_color = [0xCC_u8, 0xD4, 0xE0, 0xFF];
    let app_color = [0x28_u8, 0x48, 0x68, 0xFF];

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
    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let _app = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, app_color),
    );
    let _ = host.transport.drain_replies_and_events(shell_conn);

    let (_, healthy_px) = host.committed_pixels();
    assert_eq!(pixel_at(&healthy_px, WIDTH, 10, BAR_H + 4), shell_color);
    assert_eq!(pixel_at(&healthy_px, WIDTH, 10, BAR_H * 2 + 4), app_color);

    // Send Ping to shell and extract its serial without answering yet.
    let ping_time = host.now;
    let ping = server
        .ping_peer(shell_peer, ping_time, true, &mut host)
        .expect("ping sent");
    assert!(ping.0);
    let (_, shell_events) = host.transport.drain_replies_and_events(shell_conn);
    let ping_serial = shell_events
        .iter()
        .find_map(|raw| match decode_evt(raw, InterfaceId::Session) {
            Event::Ping { serial } => Some(serial),
            _ => None,
        })
        .expect("Ping event delivered to shell");

    // Advance virtual clock to timeout -> ShellHealth::Unresponsive.
    let timeout_time =
        MonoTime::from_nanos(ping_time.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS);
    host.set_now(timeout_time);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);

    let (_, degraded_px) = host.committed_pixels();
    // Reserved strip lights up DegradedStop + DegradedSwitch.
    assert_ne!(
        strip_bytes(&degraded_px, WIDTH, BAR_H),
        strip_bytes(&healthy_px, WIDTH, BAR_H)
    );
    let plan = server
        .core()
        .indicator()
        .draw_plan_for(IndicatorOutputKey::new(0))
        .expect("plan");
    assert!(
        plan.commands
            .iter()
            .any(|c| c.asset == AssetKey::DegradedStop)
    );
    assert!(
        plan.commands
            .iter()
            .any(|c| c.asset == AssetKey::DegradedSwitch)
    );

    // Confirm Tier A trusted presentation writes strictly 0 pixels outside reserved_rect (0, 0, 320, 24).
    let sentinel = [0x99_u8, 0x66, 0x33, 0xFF];
    let mut probe_fb = FrameBuffer::new_opaque_black(WIDTH, HEIGHT).expect("fb");
    for chunk in probe_fb.bytes_mut().as_chunks_mut::<4>().0 {
        *chunk = sentinel;
    }
    let _ = server
        .core()
        .trusted_presentation()
        .render_output(&plan, &mut probe_fb);
    for y in BAR_H..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(
                probe_fb.pixel_or_black(x, y),
                sentinel,
                "Tier A wrote outside reserved area at ({x}, {y})"
            );
        }
    }
    assert_eq!(
        strip_bytes(probe_fb.bytes(), WIDTH, BAR_H),
        strip_bytes(&degraded_px, WIDTH, BAR_H)
    );

    // Tier B kosmo-compositor dimmed Layer::Shell by RGB>>1 (preserving alpha), leaving Layer::Application untouched.
    let expected_dimmed = [0x66_u8, 0x6A, 0x70, 0xFF];
    for y in BAR_H..(BAR_H * 2) {
        for x in 0..WIDTH {
            assert_eq!(
                pixel_at(&degraded_px, WIDTH, x, y),
                expected_dimmed,
                "Layer::Shell pixel ({x}, {y}) not dimmed"
            );
        }
    }
    for y in (BAR_H * 2)..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(
                pixel_at(&degraded_px, WIDTH, x, y),
                app_color,
                "Layer::Application pixel ({x}, {y}) altered during shell degradation"
            );
        }
    }

    // Shell recovers by answering Pong -> ShellHealth::Healthy, restoring exact original pixels.
    host.transport.send_queued(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::Pong {
                serial: ping_serial,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    let (_, recovered_px) = host.committed_pixels();
    assert_eq!(
        recovered_px, healthy_px,
        "recovering shell health must restore both reserved bar and Layer::Shell byte-for-byte"
    );
}

#[test]
fn legacy_untimed_send_ping_does_not_trigger_false_positive_shell_degradation() {
    let shell_peer = PeerId(2);
    let (mut server, mut host) =
        make_server(WIDTH, HEIGHT, BAR_H, &[(shell_peer, SessionRole::SHELL)]);
    let _shell = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, [0xCC, 0xD4, 0xE0, 0xFF]),
    );
    let shell_sess = server
        .core()
        .active_shell_session()
        .expect("active shell session");
    assert!(server.core_mut().send_ping(shell_sess));

    let far_future =
        MonoTime::from_nanos(host.now.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS * 10);
    host.set_now(far_future);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
}

#[test]
fn periodic_shell_ping_detects_stuck_shell_and_restores_without_manual_ping() {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let shell_color = [0xCC_u8, 0xD4, 0xE0, 0xFF];
    let app_color = [0x28_u8, 0x48, 0x68, 0xFF];
    let ping_interval_ns = 1_000_000_000_u64;

    let mut cfg = ServerLoopConfig::default()
        .with_trusted_bar_height(BAR_H)
        .with_shell_ping_interval_ns(ping_interval_ns);
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);
    let mut host = MockHost::new(WIDTH, HEIGHT);
    let policy = FullscreenPolicy::new(WIDTH, HEIGHT).with_trusted_reserved_height(BAR_H);
    let mut server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new");
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .expect("Normal");

    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let _app = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H * 2,
        solid(WIDTH, HEIGHT - BAR_H * 2, app_color),
    );
    let (_, healthy_px) = host.committed_pixels();
    let _ = host.transport.drain_replies_and_events(shell_conn);

    // Next deadline is scheduled for the first periodic liveness probe.
    let first_due = server
        .next_deadline(host.now)
        .expect("scheduled periodic ping deadline");
    assert_eq!(first_due.as_nanos(), host.now.as_nanos() + ping_interval_ns);

    // Advance virtual clock by ping_interval_ns -> server automatically emits first Ping.
    host.set_now(first_due);
    server.run_until_idle(&mut host, 256);
    let (_, events1) = host.transport.drain_replies_and_events(shell_conn);
    let serial1 = events1
        .iter()
        .find_map(|raw| {
            match decode_with_interface(raw, InterfaceId::Session, 1, Direction::Event).ok()? {
                (_, Message::Event(Event::Ping { serial })) => Some(serial),
                _ => None,
            }
        })
        .expect("initial automatic periodic Ping");

    // Healthy shell replies with Pong -> remains Healthy and schedules next periodic probe.
    host.transport.send_queued(
        shell_conn,
        encode_req(ObjectId::SESSION, Request::Pong { serial: serial1 }),
    );
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    assert!(server.next_deadline(host.now).is_some());

    // Default config disables periodic shell pings (0) and schedules no shell deadline.
    assert_eq!(ServerLoopConfig::default().shell_ping_interval_ns, 0);
    let (mut default_server, mut default_host) =
        make_server(WIDTH, HEIGHT, BAR_H, &[(shell_peer, SessionRole::SHELL)]);
    let _def_shell = connect_shell(
        &mut default_server,
        &mut default_host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    assert_eq!(default_server.next_deadline(default_host.now), None);

    // Advance virtual clock by ping_interval_ns -> server automatically sends second Ping.
    let t_second = MonoTime::from_nanos(host.now.as_nanos() + ping_interval_ns);
    host.set_now(t_second);
    server.run_until_idle(&mut host, 256);
    let (_, events2) = host.transport.drain_replies_and_events(shell_conn);
    let serial2 = events2
        .iter()
        .find_map(|raw| {
            match decode_with_interface(raw, InterfaceId::Session, 1, Direction::Event).ok()? {
                (_, Message::Event(Event::Ping { serial })) => Some(serial),
                _ => None,
            }
        })
        .expect("second automatic periodic Ping");
    assert_ne!(serial2, serial1);

    // Next deadline while timed Ping #2 is pending must equal t_second + timeout.
    let timeout_due = server
        .next_deadline(t_second)
        .expect("scheduled timeout deadline for unanswered periodic Ping");
    assert_eq!(
        timeout_due.as_nanos(),
        t_second.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS
    );

    // Shell freezes (no Pong). Advance virtual clock to scheduled timeout_due -> Unresponsive + Tier B dim.
    host.set_now(timeout_due);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);
    let (_, degraded_px) = host.committed_pixels();
    assert_eq!(
        pixel_at(&degraded_px, WIDTH, 10, BAR_H + 4),
        [0x66, 0x6A, 0x70, 0xFF]
    );
    assert_eq!(pixel_at(&degraded_px, WIDTH, 10, BAR_H * 2 + 4), app_color);
    let plan = server
        .core()
        .indicator()
        .draw_plan_for(IndicatorOutputKey::new(0))
        .expect("plan");
    assert!(
        plan.commands
            .iter()
            .any(|c| c.asset == AssetKey::DegradedStop)
    );
    assert!(
        plan.commands
            .iter()
            .any(|c| c.asset == AssetKey::DegradedSwitch)
    );

    // Shell recovers via Pong -> restores Healthy and exact pixels.
    host.transport.send_queued(
        shell_conn,
        encode_req(ObjectId::SESSION, Request::Pong { serial: serial2 }),
    );
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    let (_, recovered_px) = host.committed_pixels();
    assert_eq!(recovered_px, healthy_px);
}

#[test]
fn periodic_shell_ping_detects_blocked_ordinary_queue_and_cleanly_resets_on_reconnect() {
    let shell_peer = PeerId(2);
    let shell_color = [0xCC_u8, 0xD4, 0xE0, 0xFF];
    let ping_interval_ns = 1_000_000_000_u64;

    let mut cfg = ServerLoopConfig::default()
        .with_trusted_bar_height(BAR_H)
        .with_shell_ping_interval_ns(ping_interval_ns);
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        shell_peer,
        SessionRole {
            application: true,
            shell: true,
        },
        None,
    );
    let mut host = MockHost::new(WIDTH, HEIGHT);
    let policy = FullscreenPolicy::new(WIDTH, HEIGHT).with_trusted_reserved_height(BAR_H);
    let mut server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new");

    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let shell_sess = server
        .core()
        .active_shell_session()
        .expect("active shell session");

    // Fill the shell's ordinary outbound queue with C_E untimed pings so the next
    // periodic timed ping is rejected (queue full).
    for _ in 0..kosmo_proto::C_E {
        assert!(server.core_mut().send_ping(shell_sess));
    }

    // Advance by ping_interval_ns: periodic probe is blocked, recording blocked_since and scheduling timeout.
    let t_probe = MonoTime::from_nanos(host.now.as_nanos() + ping_interval_ns);
    host.set_now(t_probe);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    let blocked_timeout = server
        .next_deadline(t_probe)
        .expect("timeout deadline scheduled while periodic probe is blocked");
    assert_eq!(
        blocked_timeout.as_nanos(),
        t_probe.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS
    );

    // Advance to blocked_timeout - 1 ns -> MUST still be Healthy (exact timeout boundary).
    let before_timeout = MonoTime::from_nanos(blocked_timeout.as_nanos() - 1);
    host.set_now(before_timeout);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);

    // Advance to blocked_timeout -> shell becomes Unresponsive even though Ping could not enqueue.
    host.set_now(blocked_timeout);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);

    // Disconnect stuck shell while Unresponsive -> resets cleanly to Healthy; reconnecting a fresh
    // shell anchors at reconnect time and waits one full interval before emitting its first Ping.
    host.transport.disconnect(shell_conn);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);

    let shell_conn2 = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let _ = host.transport.drain_replies_and_events(shell_conn2);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    let next_due = server
        .next_deadline(host.now)
        .expect("fresh shell periodic ping deadline");
    assert_eq!(next_due.as_nanos(), host.now.as_nanos() + ping_interval_ns);
}

#[test]
fn periodic_shell_ping_detects_non_ping_ordinary_queue_overflow_and_recovers_on_drain() {
    let shell_peer = PeerId(2);
    let shell_color = [0xCC_u8, 0xD4, 0xE0, 0xFF];
    let ping_interval_ns = 1_000_000_000_u64;

    let mut cfg = ServerLoopConfig::default()
        .with_trusted_bar_height(BAR_H)
        .with_shell_ping_interval_ns(ping_interval_ns);
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        shell_peer,
        SessionRole {
            application: true,
            shell: true,
        },
        None,
    );
    let mut host = MockHost::new(WIDTH, HEIGHT);
    let policy = FullscreenPolicy::new(WIDTH, HEIGHT).with_trusted_reserved_height(BAR_H);
    let mut server = ServerLoop::new(cfg, pt, policy, &mut host).expect("ServerLoop::new");

    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let shell_sess = server
        .core()
        .active_shell_session()
        .expect("active shell session");

    // Also attach a focused AppView and Keyboard on the shell session so ordinary
    // Keyboard.Key events (not Pings) can fill the C_E = 64 ordinary outbound queue.
    let _ = host.transport.drain_replies_and_events(shell_conn);
    host.transport.send_call(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(31),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 1,
                new_id: oid(32),
                version: 1,
                surface: oid(31),
            },
        ),
        None,
    );
    host.transport.send_call(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 1,
                interface: InterfaceId::Seat.number(),
                new_id: oid(33),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell_conn,
        encode_req(
            oid(33),
            Request::SeatGetKeyboard {
                queued_before: 1,
                new_id: oid(34),
                version: 1,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(35),
                version: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(solid(4, 4, [0x10, 0x20, 0x30, 0xFF])),
    );
    server.run_until_idle(&mut host, 256);
    let mut damage = DamageRectList::new();
    let _ = damage.push(RawDamageRect {
        x: 0,
        y: 0,
        width: 4,
        height: 4,
    });
    host.transport.send_queued(
        shell_conn,
        encode_req(
            oid(31),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(35),
                damage,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);
    let (setup_replies, _) = host.transport.drain_replies_and_events(shell_conn);
    assert_eq!(
        setup_replies.len(),
        5,
        "expected 5 call replies for shell AppView+Keyboard setup"
    );
    for r in &setup_replies {
        assert!(
            matches!(
                decode_evt(r, InterfaceId::Session),
                Event::Reply {
                    status: ReplyStatus::Ok,
                    ..
                }
            ),
            "unexpected setup reply: {:?}",
            decode_evt(r, InterfaceId::Session)
        );
    }
    assert!(
        server.core().focus_holder().is_some(),
        "shell AppView must hold keyboard focus to receive Keyboard.Key events"
    );

    // Block outbound transport posts so ordinary events accumulate inside ServerCore's
    // per-session queue, then inject 33 non-reserved key press/release pairs (66 > C_E = 64
    // ordinary Keyboard.Key events) with ZERO pending pings!
    host.transport.set_post_blocked(shell_conn, true);
    let mut t_key = host.now.as_nanos();
    for _ in 0..33 {
        t_key += 1_000;
        let tp = MonoTime::from_nanos(t_key);
        host.set_now(tp);
        host.inject_key(HidUsage::new(0x07, 0x04), KeyState::Press, tp);
        t_key += 1_000;
        let tr = MonoTime::from_nanos(t_key);
        host.set_now(tr);
        host.inject_key(HidUsage::new(0x07, 0x04), KeyState::Release, tr);
        server.run_until_idle(&mut host, 32);
    }
    assert_eq!(
        server.core().pending_ping_status(shell_sess, host.now),
        Some((0, 0)),
        "ordinary queue must be filled exclusively by non-Ping events (0 pending pings)"
    );

    // Advance past ping_interval_ns: periodic Ping hits enqueue_ordinary == false with 0 pending pings.
    let t_probe = MonoTime::from_nanos(host.now.as_nanos() + ping_interval_ns);
    host.set_now(t_probe);
    server.run_until_idle(&mut host, 256);
    assert_eq!(
        server.core().pending_ping_status(shell_sess, t_probe),
        Some((0, 0))
    );
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);
    let blocked_timeout = server
        .next_deadline(t_probe)
        .expect("timeout deadline scheduled on ordinary-queue overflow");
    assert_eq!(
        blocked_timeout.as_nanos(),
        t_probe.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS
    );

    // Boundary check: 1 ns before timeout stays Healthy; at exact timeout transitions to Unresponsive.
    host.set_now(MonoTime::from_nanos(blocked_timeout.as_nanos() - 1));
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Healthy);

    host.set_now(blocked_timeout);
    server.run_until_idle(&mut host, 256);
    assert_eq!(server.core().shell_health(), ShellHealth::Unresponsive);

    // Queue-drain recovery: unblock transport so queued ordinary events flush to the shell
    // and the shell drains them (advancing `events_taken` to clear `in_overflow`). Once clear,
    // the periodic Ping enqueues stamped with `effective_sent = t_probe`; health MUST remain
    // Unresponsive until the shell actually replies Pong!
    host.transport.set_post_blocked(shell_conn, false);
    server.run_until_idle(&mut host, 256);
    assert_eq!(
        server.core().shell_health(),
        ShellHealth::Unresponsive,
        "unblocking transport flush alone must not clear Unresponsive"
    );
    let (_, drained_ordinary) = host.transport.drain_replies_and_events(shell_conn);
    assert!(
        drained_ordinary.len() >= kosmo_proto::C_E,
        "expected at least C_E drained non-Ping ordinary events, got {}",
        drained_ordinary.len()
    );

    server.run_until_idle(&mut host, 256);
    assert_eq!(
        server.core().shell_health(),
        ShellHealth::Unresponsive,
        "draining outbound queue alone must not clear Unresponsive before Pong arrives"
    );

    let (_, ping_events) = host.transport.drain_replies_and_events(shell_conn);
    let ping_serial = ping_events
        .iter()
        .find_map(|bytes| {
            let (_, msg) = kosmo_proto::decode_with_interface(
                bytes,
                InterfaceId::Session,
                1,
                Direction::Event,
            )
            .ok()?;
            match msg {
                Message::Event(Event::Ping { serial }) => Some(serial),
                _ => None,
            }
        })
        .expect("server must emit Session.Ping once ordinary queue drains");

    host.transport.send_queued(
        shell_conn,
        encode_req(
            ObjectId::SESSION,
            Request::Pong {
                serial: ping_serial,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);
    assert_eq!(
        server.core().shell_health(),
        ShellHealth::Healthy,
        "answering Pong after queue drain must restore Healthy"
    );
}

#[test]
fn hard_killing_shell_in_server_loop_preserves_app_session_views_pixels_and_input() {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let shell_color = [0xCC_u8, 0xD4, 0xE0, 0xFF];
    let app_color_1 = [0x28_u8, 0x48, 0x68, 0xFF];
    let app_color_2 = [0x14_u8, 0x84, 0x3C, 0xFF];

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

    let shell_conn = connect_shell(
        &mut server,
        &mut host,
        shell_peer,
        WIDTH,
        BAR_H,
        solid(WIDTH, BAR_H, shell_color),
    );
    let app_conn = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, app_color_1),
    );
    assert!(server.core().active_shell_session().is_some());
    let (_, before_kill_px) = host.committed_pixels();
    assert_eq!(pixel_at(&before_kill_px, WIDTH, 10, BAR_H + 4), shell_color);
    assert_eq!(
        pixel_at(&before_kill_px, WIDTH, 10, BAR_H * 2 + 4),
        app_color_1
    );

    // Hard-kill shell connection without sending any graceful Destroy requests.
    host.transport.disconnect(shell_conn);
    server.run_until_idle(&mut host, 256);

    // Singleton shell slot returns to None, shell views/copies are reclaimed, and app survives
    // re-placed across the full application area below the reserved strip with pixels intact.
    assert_eq!(server.core().active_shell_session(), None);
    assert_eq!(
        server.core().scene().view(kosmo_scene::ViewKey::new(1)),
        None,
        "killed shell view must be removed from ViewTree"
    );
    let app_place = server
        .core()
        .scene()
        .view(kosmo_scene::ViewKey::new(2))
        .and_then(|v| v.placement)
        .expect("surviving app view remains placed");
    assert_eq!(
        app_place.rect,
        kosmo_scene::Rect::new(0, BAR_H, WIDTH, HEIGHT - BAR_H)
    );
    let (_, after_kill_px) = host.committed_pixels();
    assert_eq!(
        pixel_at(&after_kill_px, WIDTH, 10, BAR_H + 4),
        app_color_1,
        "surviving app view must fill former status-bar region with intact committed pixels"
    );

    // App session remains open for new buffer commits and keyboard input routing.
    let _ = host.transport.drain_replies_and_events(app_conn);
    host.transport.send_call(
        app_conn,
        encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(7),
                version: 1,
                width: WIDTH,
                height: HEIGHT - BAR_H,
                stride: WIDTH * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(solid(WIDTH, HEIGHT - BAR_H, app_color_2)),
    );
    server.run_until_idle(&mut host, 256);
    let mut damage = DamageRectList::new();
    let _ = damage.push(RawDamageRect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT - BAR_H,
    });
    host.transport.send_queued(
        app_conn,
        encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: 2,
                buffer: oid(7),
                damage,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);
    let (_, after_commit_px) = host.committed_pixels();
    assert_eq!(
        pixel_at(&after_commit_px, WIDTH, 10, BAR_H + 4),
        app_color_2
    );

    let key_time = MonoTime::from_nanos(host.now.as_nanos() + 10_000);
    host.set_now(key_time);
    host.inject_key(HidUsage::new(0x07, 0x04), KeyState::Press, key_time);
    server.run_until_idle(&mut host, 256);
    let (_, app_evts) = host.transport.drain_replies_and_events(app_conn);
    assert!(
        app_evts.iter().any(|raw| matches!(
            decode_with_interface(raw, InterfaceId::Keyboard, 1, Direction::Event),
            Ok((_, Message::Event(Event::KeyboardKey { .. })))
        )),
        "keyboard press must route to surviving foreground app after shell kill"
    );
}

/// Integration tests verifying that default and release builds of `kosmo-server`
/// expose zero grantable screenshot-capture roles and reject protocol `Bind(17)`.
mod release_capture_zero {
    use kosmo_capture::{CaptureAuth, Limits, RELEASE_GRANTABLE_ROLES};
    use kosmo_proto::{
        CallError, Event, InterfaceId, ObjectId, PROTOCOL_MAJOR, ReplyStatus, Request, SessionRole,
    };
    use kosmo_server::{DEFAULT_TRUSTED_BAR_HEIGHT, PeerId};

    use super::support::harness::{decode_evt, encode_req, make_server, oid};

    #[test]
    fn release_profile_exposes_zero_grantable_capture_roles_and_rejects_bind_17() {
        let release_core = CaptureAuth::for_release(Limits::DEFAULT).expect("release CaptureAuth");
        assert_eq!(release_core.grantable_roles(), RELEASE_GRANTABLE_ROLES);
        assert_eq!(release_core.grantable_roles(), 0);
        assert!(!release_core.capture_active());

        let peer = PeerId(1);
        let (mut server, mut host) = make_server(
            320,
            96,
            DEFAULT_TRUSTED_BAR_HEIGHT,
            &[(peer, SessionRole::APPLICATION)],
        );

        #[cfg(not(feature = "test-capture"))]
        {
            assert_eq!(server.core().capture_grantable_roles(), 0);
            assert!(!server.core().capture_active());
        }

        let conn = host.transport.connect(peer);
        host.transport.send_call(
            conn,
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 2,
                },
            ),
            None,
        );
        host.transport.send_call(
            conn,
            encode_req(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Capture.number(),
                    new_id: oid(2),
                    version: 1,
                },
            ),
            None,
        );
        server.run_until_idle(&mut host, 128);

        let (replies, _) = host.transport.drain_replies_and_events(conn);
        assert_eq!(replies.len(), 2);
        assert_eq!(
            decode_evt(&replies[1], InterfaceId::Session),
            Event::Reply {
                status: ReplyStatus::Error(CallError::Unsupported),
                detail: u32::from(InterfaceId::Capture.number()),
            }
        );
        assert!(!server.core().capture_active());
    }
}

/// Fixed-seed random-sequence property tests verifying final-frame trusted
/// presentation pixel invariance against an independent per-pixel pull reference.
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "property test harness and assertions"
)]
mod trusted_presentation_prop {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use kosmo_compositor::{
        ComposeOptions, FrameBuffer, PrivateCopies, compose_tree_scene_with_options,
    };
    use kosmo_indicator::{
        AppId, AssetKey, GlyphKey, Indicator, Input as IndicatorInput, Limits as IndicatorLimits,
        Outcome as IndicatorOutcome, OutputDrawPlan, OutputKey as IndicatorOutputKey, PolicyState,
        PolicyUpdate, ReservedRect, ShellHealth, TrustedState,
    };
    use kosmo_scene::{
        Input as SceneInput, Layer, Limits as SceneLimits, Outcome as SceneOutcome,
        OutputKey as SceneOutputKey, Rect as SceneRect, Rejection as SceneRejection, SessionKey,
        Size, ViewKey, ViewKind, ViewTree,
    };
    use kosmo_server::{FallbackAppIdRejected, OwnedBitmap, PeerId, TrustedPresentation};
    use kosmo_types::{BufferDesc, Damage, PixelFormat};

    const SEEDS: u64 = 64;
    const STEPS_PER_SEED: usize = 200;
    const PX_HEADER_BYTES: usize = 16;
    const FORMAT_RGBA8_PREMUL: u32 = 1;
    const FG_OWNER_PREFIX_WIDTH: u32 = 32;
    const HEX_GLYPH_ADVANCE: u32 = 8;
    const HEX_DIGIT_COUNT: u32 = 6;
    /// Independent local copy of the fallback AppId namespace tag (bit 63),
    /// kept disjoint from production constants so the reference model stays self-contained.
    const REF_FALLBACK_TAG: u64 = 1 << 63;

    const fn ref_fallback_app_id(peer: PeerId) -> AppId {
        AppId::new(peer.0 | REF_FALLBACK_TAG)
    }

    #[derive(Clone, Copy)]
    struct Geometry {
        width: u32,
        height: u32,
        reserved: ReservedRect,
    }

    const GEOMETRIES: [Geometry; 4] = [
        Geometry {
            width: 320,
            height: 240,
            reserved: ReservedRect::new(0, 0, 320, 24),
        },
        Geometry {
            width: 64,
            height: 48,
            reserved: ReservedRect::new(0, 0, 64, 16),
        },
        Geometry {
            width: 160,
            height: 96,
            reserved: ReservedRect::new(8, 8, 96, 16),
        },
        Geometry {
            width: 64,
            height: 32,
            reserved: ReservedRect::new(0, 0, 32, 8),
        },
    ];

    /// Deterministic SplitMix64 generator with fixed seed stream.
    struct SplitMix64(u64);

    impl SplitMix64 {
        const fn new(seed: u64) -> Self {
            Self(seed)
        }

        const fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        const fn next_usize(&mut self, bound: usize) -> usize {
            (self.next_u64() as usize) % bound
        }

        const fn next_bool(&mut self) -> bool {
            (self.next_u64() & 1) != 0
        }
    }

    /// Independently decoded `.px` bitmap for reference blitting.
    #[derive(Clone)]
    struct RefBitmap {
        width: u32,
        height: u32,
        stride: u32,
        pixels: Vec<u8>,
    }

    impl RefBitmap {
        fn load(path: &Path) -> Self {
            let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            assert!(
                bytes.len() >= PX_HEADER_BYTES,
                "truncated {}",
                path.display()
            );
            let width = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
            let height = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
            let stride = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
            let format = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
            assert_eq!(format, FORMAT_RGBA8_PREMUL, "format of {}", path.display());
            let pixels = bytes[PX_HEADER_BYTES..].to_vec();
            assert!(pixels.len() >= (height as usize) * (stride as usize));
            Self {
                width,
                height,
                stride,
                pixels,
            }
        }

        fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Self {
            let stride = width * 4;
            assert_eq!(pixels.len(), (height as usize) * (stride as usize));
            Self {
                width,
                height,
                stride,
                pixels,
            }
        }
    }

    struct RefAssets {
        bg_strip: RefBitmap,
        status_unknown: RefBitmap,
        status_normal: RefBitmap,
        status_restricted: RefBitmap,
        capture_active: RefBitmap,
        capture_inactive: RefBitmap,
        degraded_stop: RefBitmap,
        degraded_switch: RefBitmap,
        fg_none: RefBitmap,
        fg_owner_prefix: RefBitmap,
        glyphs: [RefBitmap; 17],
    }

    impl RefAssets {
        fn load_from_disk() -> Self {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("trusted");
            let load = |name: &str| RefBitmap::load(&dir.join(name));
            let glyphs = [
                load("glyph-0.px"),
                load("glyph-1.px"),
                load("glyph-2.px"),
                load("glyph-3.px"),
                load("glyph-4.px"),
                load("glyph-5.px"),
                load("glyph-6.px"),
                load("glyph-7.px"),
                load("glyph-8.px"),
                load("glyph-9.px"),
                load("glyph-a.px"),
                load("glyph-b.px"),
                load("glyph-c.px"),
                load("glyph-d.px"),
                load("glyph-e.px"),
                load("glyph-f.px"),
                load("glyph-colon.px"),
            ];
            for (idx, g) in glyphs.iter().enumerate() {
                assert!(
                    g.width <= HEX_GLYPH_ADVANCE,
                    "glyph {idx} width {} exceeds HEX_GLYPH_ADVANCE ({HEX_GLYPH_ADVANCE})",
                    g.width
                );
            }
            Self {
                bg_strip: load("bg-strip.px"),
                status_unknown: load("status-unknown.px"),
                status_normal: load("status-normal.px"),
                status_restricted: load("status-restricted.px"),
                capture_active: load("capture-active.px"),
                capture_inactive: load("capture-inactive.px"),
                degraded_stop: load("degraded-stop.px"),
                degraded_switch: load("degraded-switch.px"),
                fg_none: load("fg-none.px"),
                fg_owner_prefix: load("fg-owner-prefix.px"),
                glyphs,
            }
        }

        fn glyph(&self, key: GlyphKey) -> &RefBitmap {
            let idx = match key {
                GlyphKey::Digit0 => 0,
                GlyphKey::Digit1 => 1,
                GlyphKey::Digit2 => 2,
                GlyphKey::Digit3 => 3,
                GlyphKey::Digit4 => 4,
                GlyphKey::Digit5 => 5,
                GlyphKey::Digit6 => 6,
                GlyphKey::Digit7 => 7,
                GlyphKey::Digit8 => 8,
                GlyphKey::Digit9 => 9,
                GlyphKey::HexA => 10,
                GlyphKey::HexB => 11,
                GlyphKey::HexC => 12,
                GlyphKey::HexD => 13,
                GlyphKey::HexE => 14,
                GlyphKey::HexF => 15,
                GlyphKey::Colon => 16,
            };
            &self.glyphs[idx]
        }
    }

    /// Rebuilds an `OutputDrawPlan` from scratch using only the current
    /// `TrustedState` snapshot, proving history independence.
    fn fresh_plan_from_state(
        state: &TrustedState,
        output: IndicatorOutputKey,
        reserved: ReservedRect,
    ) -> OutputDrawPlan {
        let mut fresh = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
        let _ = fresh.step(IndicatorInput::OutputReservedConfigured {
            output,
            rect: reserved,
        });
        match &state.policy {
            PolicyState::Unknown => {}
            PolicyState::Normal => {
                let _ = fresh.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
            }
            PolicyState::Restricted {
                short_code,
                elapsed_s,
            } => {
                let _ = fresh.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Restricted {
                    short_code: short_code.as_bytes().to_vec(),
                    elapsed_s: *elapsed_s,
                }));
            }
        }
        let _ = fresh.step(IndicatorInput::CaptureActiveChanged(state.capture_active));
        let _ = fresh.step(IndicatorInput::ForegroundAppChanged(state.foreground_app));
        let _ = fresh.step(IndicatorInput::ShellHealthChanged(state.shell_health));
        let _ = fresh.step(IndicatorInput::CheckKeyChanged(state.check_key_held));
        fresh
            .draw_plan()
            .for_output(output)
            .expect("fresh indicator output plan")
            .clone()
    }

    #[derive(Clone, Copy)]
    struct ResolvedLayer<'a> {
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        bmp: &'a RefBitmap,
        tiled: bool,
    }

    #[derive(Clone, Copy)]
    struct RowLayer<'a> {
        x0: u32,
        x1: u32,
        row: &'a [[u8; 4]],
        tiled_w: u32,
    }

    /// Independent per-pixel pull reference blitter producing the exact expected
    /// pixels inside `plan.reserved` clipped to `(out_w, out_h)`.
    ///
    /// Walks row-active layers in reverse painter's order (topmost covering layer
    /// wins for each `(x, y)` coordinate) without sharing production span-copy logic.
    fn reference_render_reserved<'a>(
        plan: &OutputDrawPlan,
        assets: &'a RefAssets,
        app_bitmaps: &'a BTreeMap<AppId, RefBitmap>,
        out_w: u32,
        out_h: u32,
    ) -> Vec<u8> {
        let rx0 = plan.reserved.x.min(out_w);
        let ry0 = plan.reserved.y.min(out_h);
        let rx1 = u32::try_from(plan.reserved.right().min(u64::from(out_w))).unwrap_or(out_w);
        let ry1 = u32::try_from(plan.reserved.bottom().min(u64::from(out_h))).unwrap_or(out_h);
        let rw = rx1.saturating_sub(rx0);
        let rh = ry1.saturating_sub(ry0);
        let mut out = vec![0_u8; (rw as usize) * (rh as usize) * 4];
        if rw == 0 || rh == 0 {
            return out;
        }

        fn push_direct<'a>(
            resolved: &mut Vec<ResolvedLayer<'a>>,
            x0: u32,
            y0: u32,
            max_x1: u32,
            max_y1: u32,
            bmp: &'a RefBitmap,
        ) {
            let x1 = x0.saturating_add(bmp.width).min(max_x1);
            let y1 = y0.saturating_add(bmp.height).min(max_y1);
            if x0 < x1 && y0 < y1 {
                resolved.push(ResolvedLayer {
                    x0,
                    y0,
                    x1,
                    y1,
                    bmp,
                    tiled: false,
                });
            }
        }

        let mut resolved = Vec::with_capacity(plan.commands.len() + 7);
        for cmd in plan.commands.iter().rev() {
            let x0 = cmd.rect.x;
            let y0 = cmd.rect.y;
            let x1 = u32::try_from(cmd.rect.right().min(u64::from(rx1))).unwrap_or(rx1);
            let y1 = u32::try_from(cmd.rect.bottom().min(u64::from(ry1))).unwrap_or(ry1);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            match cmd.asset {
                AssetKey::BackgroundStrip => {
                    resolved.push(ResolvedLayer {
                        x0,
                        y0,
                        x1,
                        y1,
                        bmp: &assets.bg_strip,
                        tiled: true,
                    });
                }
                AssetKey::StatusUnknown => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.status_unknown);
                }
                AssetKey::StatusNormal => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.status_normal);
                }
                AssetKey::StatusRestricted => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.status_restricted);
                }
                AssetKey::CaptureActive => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.capture_active);
                }
                AssetKey::CaptureInactive => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.capture_inactive);
                }
                AssetKey::DegradedStop => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.degraded_stop);
                }
                AssetKey::DegradedSwitch => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.degraded_switch);
                }
                AssetKey::ForegroundNone => {
                    push_direct(&mut resolved, x0, y0, x1, y1, &assets.fg_none);
                }
                AssetKey::ShortCodeGlyph(glyph) | AssetKey::TimerGlyph(glyph) => {
                    push_direct(&mut resolved, x0, y0, x1, y1, assets.glyph(glyph));
                }
                AssetKey::ForegroundOwner(app_id) => {
                    let custom = if (app_id.get() & REF_FALLBACK_TAG) == 0 {
                        app_bitmaps.get(&app_id)
                    } else {
                        None
                    };
                    if let Some(bmp) = custom {
                        push_direct(&mut resolved, x0, y0, x1, y1, bmp);
                    } else {
                        // Reverse painter's order: 6 hex digits (last to first) then prefix.
                        let raw = app_id.get();
                        for idx in (0..HEX_DIGIT_COUNT).rev() {
                            let shift = (HEX_DIGIT_COUNT - 1 - idx) * 4;
                            let nibble = ((raw >> shift) & 0x0F) as usize;
                            let gx0 = x0
                                .saturating_add(FG_OWNER_PREFIX_WIDTH)
                                .saturating_add(idx * HEX_GLYPH_ADVANCE);
                            push_direct(
                                &mut resolved,
                                gx0,
                                y0,
                                gx0.saturating_add(HEX_GLYPH_ADVANCE).min(x1),
                                y1,
                                &assets.glyphs[nibble],
                            );
                        }
                        push_direct(
                            &mut resolved,
                            x0,
                            y0,
                            x0.saturating_add(FG_OWNER_PREFIX_WIDTH).min(x1),
                            y1,
                            &assets.fg_owner_prefix,
                        );
                    }
                }
            }
        }

        let mut active_row: Vec<RowLayer<'_>> = Vec::with_capacity(resolved.len());
        let row_bytes = (rw as usize) * 4;
        for y in ry0..ry1 {
            active_row.clear();
            for layer in &resolved {
                if y >= layer.y0 && y < layer.y1 {
                    let dy = y - layer.y0;
                    let src_y = if layer.tiled {
                        dy % layer.bmp.height
                    } else {
                        dy
                    };
                    let start = (src_y as usize) * (layer.bmp.stride as usize);
                    let row = layer.bmp.pixels[start..start + (layer.bmp.stride as usize)]
                        .as_chunks::<4>()
                        .0;
                    active_row.push(RowLayer {
                        x0: layer.x0,
                        x1: layer.x1,
                        row,
                        tiled_w: if layer.tiled { layer.bmp.width } else { 0 },
                    });
                }
            }
            let row_start = ((y - ry0) as usize) * row_bytes;
            let row_slice = &mut out[row_start..row_start + row_bytes];
            for (ix, px_slot) in row_slice.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = rx0 + (ix as u32);
                let mut px = [0_u8, 0, 0, 255];
                for layer in &active_row {
                    if x >= layer.x0 && x < layer.x1 {
                        let dx = x - layer.x0;
                        let sx = if layer.tiled_w != 0 {
                            (dx % layer.tiled_w) as usize
                        } else {
                            dx as usize
                        };
                        px = layer.row[sx];
                        break;
                    }
                }
                *px_slot = px;
            }
        }
        out
    }

    fn make_app_badge(seed: u64, width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width as usize) * (height as usize) * 4);
        let r = 40_u8.wrapping_add((seed as u8) & 0x7F);
        let g = 50_u8.wrapping_add(((seed >> 8) as u8) & 0x7F);
        let b = 60_u8.wrapping_add(((seed >> 16) as u8) & 0x7F);
        for y in 0..height {
            for x in 0..width {
                let stripe = ((x ^ y) & 3) == 0;
                if stripe {
                    pixels.extend_from_slice(&[r ^ 0x3F, g ^ 0x1F, b ^ 0x5F, 255]);
                } else {
                    pixels.extend_from_slice(&[r, g, b, 255]);
                }
            }
        }
        pixels
    }

    fn random_short_code(rng: &mut SplitMix64) -> Vec<u8> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let len = 1 + rng.next_usize(8);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(HEX[rng.next_usize(16)]);
        }
        out
    }

    fn fill_solid_pattern(buf: &mut [u8], base: [u8; 4], step: usize) {
        let accent = [
            base[0].wrapping_add(step as u8),
            base[1].wrapping_sub((step as u8).wrapping_mul(3)),
            base[2] ^ 0x55,
            255,
        ];
        for (idx, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = if (idx & 7) == 0 { accent } else { base };
        }
    }

    fn assert_outside_reserved_unchanged(
        before: &[u8],
        after: &[u8],
        desc: BufferDesc,
        reserved: ReservedRect,
        seed: u64,
        step: usize,
    ) {
        let width = desc.width();
        let height = desc.height();
        let stride = desc.stride();
        let rx0 = reserved.x.min(width) as usize;
        let ry0 = reserved.y.min(height) as usize;
        let rx1 = u32::try_from(reserved.right().min(u64::from(width))).unwrap_or(width) as usize;
        let ry1 =
            u32::try_from(reserved.bottom().min(u64::from(height))).unwrap_or(height) as usize;
        let stride = stride as usize;
        let width = width as usize;
        let height = height as usize;

        if stride == width * 4 {
            if ry0 > 0 {
                let top_end = ry0 * stride;
                assert_eq!(
                    &before[..top_end],
                    &after[..top_end],
                    "seed={seed} step={step}: trusted presentation modified rows above reserved rect"
                );
            }
            if ry1 < height {
                let bot_start = ry1 * stride;
                let bot_end = height * stride;
                assert_eq!(
                    &before[bot_start..bot_end],
                    &after[bot_start..bot_end],
                    "seed={seed} step={step}: trusted presentation modified rows below reserved rect"
                );
            }
            if rx0 > 0 || rx1 < width {
                for y in ry0..ry1 {
                    let row_start = y * stride;
                    let row_end = row_start + width * 4;
                    let left_end = row_start + rx0 * 4;
                    let right_start = row_start + rx1 * 4;
                    assert_eq!(
                        &before[row_start..left_end],
                        &after[row_start..left_end],
                        "seed={seed} step={step}: trusted presentation modified left margin of row {y}"
                    );
                    assert_eq!(
                        &before[right_start..row_end],
                        &after[right_start..row_end],
                        "seed={seed} step={step}: trusted presentation modified right margin of row {y}"
                    );
                }
            }
            return;
        }

        for y in 0..height {
            let row_start = y * stride;
            let row_end = row_start + width * 4;
            if y < ry0 || y >= ry1 {
                assert_eq!(
                    &before[row_start..row_end],
                    &after[row_start..row_end],
                    "seed={seed} step={step}: trusted presentation modified row {y} outside reserved rect"
                );
            } else {
                let left_end = row_start + rx0 * 4;
                let right_start = row_start + rx1 * 4;
                assert_eq!(
                    &before[row_start..left_end],
                    &after[row_start..left_end],
                    "seed={seed} step={step}: trusted presentation modified left margin of row {y}"
                );
                assert_eq!(
                    &before[right_start..row_end],
                    &after[right_start..row_end],
                    "seed={seed} step={step}: trusted presentation modified right margin of row {y}"
                );
            }
        }
    }

    fn assert_reserved_matches_reference(
        actual: &[u8],
        desc: BufferDesc,
        reserved: ReservedRect,
        expected: &[u8],
        seed: u64,
        step: usize,
    ) {
        let width = desc.width();
        let height = desc.height();
        let stride = desc.stride();
        let rx0 = reserved.x.min(width) as usize;
        let ry0 = reserved.y.min(height) as usize;
        let rx1 = u32::try_from(reserved.right().min(u64::from(width))).unwrap_or(width) as usize;
        let ry1 =
            u32::try_from(reserved.bottom().min(u64::from(height))).unwrap_or(height) as usize;
        let rw = rx1.saturating_sub(rx0);
        let stride = stride as usize;
        for ry in 0..ry1.saturating_sub(ry0) {
            let fb_start = (ry0 + ry) * stride + rx0 * 4;
            let fb_end = fb_start + rw * 4;
            let ref_start = ry * rw * 4;
            let ref_end = ref_start + rw * 4;
            assert_eq!(
                &actual[fb_start..fb_end],
                &expected[ref_start..ref_end],
                "seed={seed} step={step}: reserved row {ry} diverged from reference blitter"
            );
        }
    }

    fn run_geometry_seeds(geom_idx: usize) {
        let ref_assets = RefAssets::load_from_disk();
        let geom = GEOMETRIES[geom_idx];
        let seeds_per_geom = SEEDS / (GEOMETRIES.len() as u64);
        let seed_start = (geom_idx as u64) * seeds_per_geom + 1;
        let seed_end = seed_start + seeds_per_geom - 1;

        // Partition the `SEEDS / GEOMETRIES.len()` independent deterministic seeds
        // across 4 scoped worker threads for every geometry so available CPU cores
        // are utilized without changing any seed, step count, or pixel assertion.
        let chunk = (seeds_per_geom / 4).max(1);
        let total_steps: usize = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            let mut s = seed_start;
            while s <= seed_end {
                let e = (s + chunk - 1).min(seed_end);
                let assets_ref = &ref_assets;
                handles.push(scope.spawn(move || run_seed_range(geom, assets_ref, s, e)));
                s = e + 1;
            }
            handles
                .into_iter()
                .map(|h| h.join().expect("property seed worker panicked"))
                .sum()
        });

        assert_eq!(total_steps, (seeds_per_geom as usize) * STEPS_PER_SEED);
    }

    fn run_seed_range(
        geom: Geometry,
        ref_assets: &RefAssets,
        seed_start: u64,
        seed_end: u64,
    ) -> usize {
        let mut total_steps = 0_usize;

        for seed in seed_start..=seed_end {
            let mut rng = SplitMix64::new(seed);

            let scene_output = SceneOutputKey::new(0);
            let ind_output = IndicatorOutputKey::new(0);

            let mut tree = ViewTree::new(
                &[Size::new(geom.width, geom.height)],
                SceneLimits {
                    views: 8,
                    views_per_session: 4,
                },
            )
            .unwrap();
            let reserved_scene_rect = SceneRect::new(
                geom.reserved.x,
                geom.reserved.y,
                geom.reserved.width,
                geom.reserved.height,
            );
            assert_eq!(
                tree.step(SceneInput::SetReservedArea {
                    output: scene_output,
                    rect: Some(reserved_scene_rect),
                }),
                SceneOutcome::Accepted
            );

            let app_view = ViewKey::new(1);
            let shell_view = ViewKey::new(2);
            let app_session = SessionKey::new(1);
            let shell_session = SessionKey::new(2);
            assert_eq!(
                tree.step(SceneInput::Register {
                    view: app_view,
                    session: app_session,
                    kind: ViewKind::Application,
                }),
                SceneOutcome::Accepted
            );
            assert_eq!(
                tree.step(SceneInput::Register {
                    view: shell_view,
                    session: shell_session,
                    kind: ViewKind::Shell,
                }),
                SceneOutcome::Accepted
            );

            let below_y = u32::try_from(geom.reserved.bottom()).unwrap();
            let app_rect = SceneRect::new(0, below_y, geom.width, geom.height - below_y);
            assert_eq!(
                tree.step(SceneInput::Place {
                    view: app_view,
                    output: scene_output,
                    layer: Layer::Application,
                    rect: app_rect,
                }),
                SceneOutcome::Accepted
            );

            // Place a shell bar adjacent to the reserved strip without overlapping
            // it: above for non-zero origin, or on the bottom strip otherwise.
            let shell_rect = if geom.reserved.y > 0 {
                SceneRect::new(0, 0, geom.width, geom.reserved.y)
            } else {
                let sh_h = (geom.height - below_y).min(8);
                SceneRect::new(0, geom.height - sh_h, geom.width, sh_h)
            };
            assert_eq!(
                tree.step(SceneInput::Place {
                    view: shell_view,
                    output: scene_output,
                    layer: Layer::Shell,
                    rect: shell_rect,
                }),
                SceneOutcome::Accepted
            );

            // Allocate private copies with oversized backing for the app view to
            // ensure adversarial over-sized buffers clip strictly to app_rect.
            let mut copies = PrivateCopies::new();
            let app_buf_w = geom.width;
            let app_buf_h = geom.height;
            copies.allocate(app_view, app_buf_w, app_buf_h).unwrap();
            copies
                .allocate(shell_view, shell_rect.width, shell_rect.height)
                .unwrap();
            let app_desc = BufferDesc::new(
                app_buf_w,
                app_buf_h,
                app_buf_w * 4,
                PixelFormat::Rgba8Premul,
            )
            .unwrap();
            let shell_desc = BufferDesc::new(
                shell_rect.width,
                shell_rect.height,
                shell_rect.width * 4,
                PixelFormat::Rgba8Premul,
            )
            .unwrap();
            let mut app_src = vec![0xFF_u8; (app_buf_w as usize) * (app_buf_h as usize) * 4];
            let mut shell_src =
                vec![0xFF_u8; (shell_rect.width as usize) * (shell_rect.height as usize) * 4];

            let mut full_app_dmg = Damage::new(app_desc);
            full_app_dmg.add(0, 0, app_buf_w, app_buf_h);
            copies
                .seal_commit(app_view, app_desc, &app_src, &full_app_dmg)
                .unwrap();
            let mut full_shell_dmg = Damage::new(shell_desc);
            full_shell_dmg.add(0, 0, shell_rect.width, shell_rect.height);
            copies
                .seal_commit(shell_view, shell_desc, &shell_src, &full_shell_dmg)
                .unwrap();

            let mut indicator = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
            assert!(matches!(
                indicator.step(IndicatorInput::OutputReservedConfigured {
                    output: ind_output,
                    rect: geom.reserved,
                }),
                IndicatorOutcome::Accepted(_)
            ));
            let mut presentation = TrustedPresentation::new().unwrap();
            let mut ref_app_bitmaps: BTreeMap<AppId, RefBitmap> = BTreeMap::new();
            let mut fb = FrameBuffer::new_opaque_black(geom.width, geom.height).unwrap();

            let mut full_out_damage = Damage::new(fb.desc());
            full_out_damage.add(0, 0, geom.width, geom.height);
            compose_tree_scene_with_options(
                &tree,
                scene_output,
                &copies,
                [0x12, 0x16, 0x1E, 0xFF],
                &full_out_damage,
                ComposeOptions::default(),
                &mut fb,
            )
            .unwrap();

            let mut pre_blit = vec![0_u8; fb.bytes().len()];

            for step in 0..STEPS_PER_SEED {
                total_steps += 1;
                let compose_full = step == 0 || step + 1 == STEPS_PER_SEED;
                let mut compose_shell = false;

                match rng.next_usize(10) {
                    0 => {
                        let _ = indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
                    }
                    1 => {
                        let short_code = random_short_code(&mut rng);
                        let elapsed_s = (rng.next_u64() % 360_000) as u32;
                        let _ = indicator.step(IndicatorInput::PolicyUpdated(
                            PolicyUpdate::Restricted {
                                short_code,
                                elapsed_s,
                            },
                        ));
                    }
                    2 => {
                        let _ = indicator.step(IndicatorInput::PolicyDisconnected);
                        assert_eq!(indicator.trusted_state().policy, PolicyState::Unknown);
                    }
                    3 => {
                        let held = rng.next_bool();
                        let _ = indicator.step(IndicatorInput::CheckKeyChanged(held));
                    }
                    4 => {
                        let fg = match rng.next_usize(4) {
                            0 => None,
                            1 => Some(AppId::new(1 + (rng.next_u64() % 4))),
                            2 => Some(AppId::new(0x00AB_0000 | (rng.next_u64() & 0xFFFF))),
                            _ => Some(ref_fallback_app_id(PeerId(1 + (rng.next_u64() & 0xFF)))),
                        };
                        let _ = indicator.step(IndicatorInput::ForegroundAppChanged(fg));
                    }
                    5 => {
                        let active = rng.next_bool();
                        let _ = indicator.step(IndicatorInput::CaptureActiveChanged(active));
                    }
                    6 => {
                        let health = if rng.next_bool() {
                            ShellHealth::Unresponsive
                        } else {
                            ShellHealth::Healthy
                        };
                        let _ = indicator.step(IndicatorInput::ShellHealthChanged(health));
                        compose_shell = true;
                    }
                    7 => {
                        let app_id = AppId::new(1 + (rng.next_u64() % 4));
                        if rng.next_bool() {
                            let bw = 24 + ((rng.next_u64() % 64) as u32);
                            let bh = 8 + ((rng.next_u64() % 20) as u32);
                            let px = make_app_badge(rng.next_u64(), bw, bh);
                            presentation
                                .app_bitmaps_mut()
                                .register(
                                    app_id,
                                    OwnedBitmap::from_rgba(bw, bh, px.clone()).unwrap(),
                                )
                                .unwrap();
                            ref_app_bitmaps.insert(app_id, RefBitmap::from_rgba(bw, bh, px));
                        } else {
                            let _ = presentation.app_bitmaps_mut().remove(app_id);
                            let _ = ref_app_bitmaps.remove(&app_id);
                        }
                        // Fallback-tagged IDs must always be rejected on registration.
                        let fb_id = ref_fallback_app_id(PeerId(app_id.get()));
                        assert_eq!(
                            presentation.app_bitmaps_mut().register(
                                fb_id,
                                OwnedBitmap::from_rgba(4, 4, vec![0xAA; 64]).unwrap(),
                            ),
                            Err(FallbackAppIdRejected(fb_id))
                        );
                    }
                    8 => {
                        // Adversarial placement attempts: Layer::Trusted and overlapping reserved rect.
                        assert_eq!(
                            tree.step(SceneInput::Place {
                                view: app_view,
                                output: scene_output,
                                layer: Layer::Trusted,
                                rect: app_rect,
                            }),
                            SceneOutcome::Rejected(SceneRejection::LayerNotAllowed)
                        );
                        assert_eq!(
                            tree.step(SceneInput::Place {
                                view: app_view,
                                output: scene_output,
                                layer: Layer::Application,
                                rect: reserved_scene_rect,
                            }),
                            SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
                        );
                        assert_eq!(
                            tree.step(SceneInput::Place {
                                view: shell_view,
                                output: scene_output,
                                layer: Layer::Shell,
                                rect: SceneRect::new(0, 0, geom.width, geom.height),
                            }),
                            SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
                        );
                    }
                    _ => {
                        // Adversarial buffer commit trying to paint bright sentinel
                        // colors across the full surface (including rows overlapping
                        // the reserved area's y-range).
                        let r = (rng.next_u64() & 0xFF) as u8;
                        let g = (rng.next_u64() & 0xFF) as u8;
                        let b = (rng.next_u64() & 0xFF) as u8;
                        let patch_h = (app_buf_h).min(32);
                        let row_bytes = (app_buf_w as usize) * 4;
                        fill_solid_pattern(
                            &mut app_src[..(patch_h as usize) * row_bytes],
                            [r, g, b, 255],
                            step,
                        );
                        let mut app_dmg = Damage::new(app_desc);
                        app_dmg.add(0, 0, app_buf_w, patch_h);
                        copies
                            .seal_commit(app_view, app_desc, &app_src, &app_dmg)
                            .unwrap();

                        fill_solid_pattern(&mut shell_src, [b, r, g, 255], step);
                        copies
                            .seal_commit(shell_view, shell_desc, &shell_src, &full_shell_dmg)
                            .unwrap();
                    }
                }

                let options = ComposeOptions {
                    shell_degraded: matches!(
                        indicator.trusted_state().shell_health,
                        ShellHealth::Unresponsive
                    ),
                };
                let bg = [0x10_u8.wrapping_add((step as u8) & 0x1F), 0x18, 0x24, 0xFF];

                if compose_full || geom.width * geom.height <= 4_096 {
                    compose_tree_scene_with_options(
                        &tree,
                        scene_output,
                        &copies,
                        bg,
                        &full_out_damage,
                        options,
                        &mut fb,
                    )
                    .unwrap();
                } else {
                    // Compose the reserved band plus a 4 px outer margin and a
                    // moving adversarial viewport patch.
                    let mut dmg = Damage::new(fb.desc());
                    let mx0 = geom.reserved.x.saturating_sub(4);
                    let my0 = geom.reserved.y.saturating_sub(4);
                    let mx1 = u32::try_from(geom.reserved.right().saturating_add(4))
                        .unwrap_or(geom.width)
                        .min(geom.width);
                    let my1 = u32::try_from(geom.reserved.bottom().saturating_add(4))
                        .unwrap_or(geom.height)
                        .min(geom.height);
                    dmg.add(mx0, my0, mx1 - mx0, my1 - my0);
                    if compose_shell {
                        dmg.add(
                            shell_rect.x,
                            shell_rect.y,
                            shell_rect.width,
                            shell_rect.height,
                        );
                    }
                    let py = below_y + ((rng.next_u64() as u32) % (geom.height - below_y).max(1));
                    let ph = (geom.height - py).min(16);
                    if ph > 0 {
                        dmg.add(0, py, geom.width.min(64), ph);
                    }
                    compose_tree_scene_with_options(
                        &tree,
                        scene_output,
                        &copies,
                        bg,
                        &dmg,
                        options,
                        &mut fb,
                    )
                    .unwrap();
                }

                // Snapshot framebuffer after untrusted composition and right before
                // trusted presentation blits into the reserved area.
                pre_blit.copy_from_slice(fb.bytes());

                let live_plan = indicator
                    .draw_plan()
                    .for_output(ind_output)
                    .expect("live indicator output plan")
                    .clone();
                let fresh_plan =
                    fresh_plan_from_state(&indicator.trusted_state(), ind_output, geom.reserved);
                assert_eq!(
                    live_plan, fresh_plan,
                    "seed={seed} step={step}: draw plan depended on history rather than current TrustedState"
                );

                let report = presentation.render_output(&live_plan, &mut fb);
                assert_eq!(report.reserved, geom.reserved);

                let expected_reserved = reference_render_reserved(
                    &fresh_plan,
                    ref_assets,
                    &ref_app_bitmaps,
                    geom.width,
                    geom.height,
                );

                let desc = fb.desc();
                assert_reserved_matches_reference(
                    fb.bytes(),
                    desc,
                    geom.reserved,
                    &expected_reserved,
                    seed,
                    step,
                );
                assert_outside_reserved_unchanged(
                    &pre_blit,
                    fb.bytes(),
                    desc,
                    geom.reserved,
                    seed,
                    step,
                );
            }
        }

        total_steps
    }

    #[test]
    fn random_sequence_standard_output_reserved_strip() {
        run_geometry_seeds(0);
    }

    #[test]
    fn random_sequence_narrow_clipped_reserved_strip() {
        run_geometry_seeds(1);
    }

    #[test]
    fn random_sequence_nonzero_origin_reserved_rect() {
        run_geometry_seeds(2);
    }

    #[test]
    fn random_sequence_minimum_reserved_rect() {
        run_geometry_seeds(3);
    }

    #[test]
    fn random_sequence_reserved_exceeds_output_bounds() {
        let ref_assets = RefAssets::load_from_disk();
        let out_w = 48_u32;
        let out_h = 20_u32;
        // Reserved rectangle deliberately extends beyond BOTH output width (48) and height (20)
        // and starts at a non-zero offset (4, 4) so top/left margins stay untouched while
        // right/bottom edges clip hard to the framebuffer bounds.
        let reserved = ReservedRect::new(4, 4, 64, 24);
        let ind_output = IndicatorOutputKey::new(0);

        for seed in 101..=116_u64 {
            let mut rng = SplitMix64::new(seed);
            let mut indicator = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
            assert!(matches!(
                indicator.step(IndicatorInput::OutputReservedConfigured {
                    output: ind_output,
                    rect: reserved,
                }),
                IndicatorOutcome::Accepted(_)
            ));
            let mut presentation = TrustedPresentation::new().unwrap();
            let mut ref_app_bitmaps: BTreeMap<AppId, RefBitmap> = BTreeMap::new();
            let mut fb = FrameBuffer::new_opaque_black(out_w, out_h).unwrap();
            let sentinel = [0x99_u8, 0x33, 0x66, 0xFF];
            for px in fb.bytes_mut().as_chunks_mut::<4>().0 {
                *px = sentinel;
            }
            let pre_blit = fb.bytes().to_vec();

            for step in 0..STEPS_PER_SEED {
                match rng.next_usize(7) {
                    0 => {
                        let _ = indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
                    }
                    1 => {
                        let short_code = random_short_code(&mut rng);
                        let elapsed_s = (rng.next_u64() % 360_000) as u32;
                        let _ = indicator.step(IndicatorInput::PolicyUpdated(
                            PolicyUpdate::Restricted {
                                short_code,
                                elapsed_s,
                            },
                        ));
                    }
                    2 => {
                        let _ = indicator.step(IndicatorInput::PolicyDisconnected);
                    }
                    3 => {
                        let _ = indicator.step(IndicatorInput::CheckKeyChanged(rng.next_bool()));
                    }
                    4 => {
                        let fg = if rng.next_bool() {
                            Some(AppId::new(1 + (rng.next_u64() % 3)))
                        } else {
                            Some(ref_fallback_app_id(PeerId(1 + (rng.next_u64() & 0xFF))))
                        };
                        let _ = indicator.step(IndicatorInput::ForegroundAppChanged(fg));
                    }
                    5 => {
                        let _ =
                            indicator.step(IndicatorInput::CaptureActiveChanged(rng.next_bool()));
                    }
                    _ => {
                        let health = if rng.next_bool() {
                            ShellHealth::Unresponsive
                        } else {
                            ShellHealth::Healthy
                        };
                        let _ = indicator.step(IndicatorInput::ShellHealthChanged(health));
                        let app_id = AppId::new(1 + (rng.next_u64() % 3));
                        let px = make_app_badge(rng.next_u64(), 32, 16);
                        presentation
                            .app_bitmaps_mut()
                            .register(app_id, OwnedBitmap::from_rgba(32, 16, px.clone()).unwrap())
                            .unwrap();
                        ref_app_bitmaps.insert(app_id, RefBitmap::from_rgba(32, 16, px));
                    }
                }

                let live_plan = indicator
                    .draw_plan()
                    .for_output(ind_output)
                    .expect("live output plan")
                    .clone();
                let _ = presentation.render_output(&live_plan, &mut fb);
                let expected = reference_render_reserved(
                    &live_plan,
                    &ref_assets,
                    &ref_app_bitmaps,
                    out_w,
                    out_h,
                );
                let desc = fb.desc();
                assert_reserved_matches_reference(
                    fb.bytes(),
                    desc,
                    reserved,
                    &expected,
                    seed,
                    step,
                );
                assert_outside_reserved_unchanged(
                    &pre_blit,
                    fb.bytes(),
                    desc,
                    reserved,
                    seed,
                    step,
                );
            }
        }
    }

    #[test]
    fn generated_add_remove_output_sequences_never_cover_any_output_trusted_indicator() {
        use std::collections::BTreeMap;

        use kosmo_indicator::DrawCommand;
        use kosmo_proto::{
            CallError, DamageRectList, Event, InterfaceId, ObjectId, OutputTransform,
            PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, SessionRole, ShellLayer,
            ShellRequest, ShellSurfaceRole,
        };
        use kosmo_server::{
            BlitReport, DEFAULT_CHECK_KEY, DEFAULT_TRUSTED_BAR_HEIGHT, MAX_OUTPUTS,
        };
        use kosmo_types::{KeyState, MonoTime};

        use super::solid;
        use super::support::harness::{decode_evt, encode_req_v2, make_server_v2, oid};

        const OUTPUT_PROP_SEEDS: u64 = 32;
        const OUTPUT_PROP_WORKERS: u64 = 4;
        const SEEDS_PER_WORKER: u64 = OUTPUT_PROP_SEEDS / OUTPUT_PROP_WORKERS;
        const OUTPUT_PROP_STEPS: usize = 120;
        const BAR_H: u32 = DEFAULT_TRUSTED_BAR_HEIGHT;
        const INIT_W: u32 = 96;
        const INIT_H: u32 = 64;

        #[derive(Default)]
        struct PropCounters {
            adds_ok: usize,
            adds_quota: usize,
            removes_ok: usize,
            view_migrations: usize,
            forged_trusted_denied: usize,
            forged_y0_denied: usize,
            dialogs_ok: usize,
            popups_ok: usize,
        }

        type RefCacheKey = (u32, u32, ReservedRect, Vec<DrawCommand>);

        let chunk_results: Vec<PropCounters> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..OUTPUT_PROP_WORKERS)
                .map(|worker_idx| {
                    let seed_start = worker_idx * SEEDS_PER_WORKER;
                    let seed_end = seed_start + SEEDS_PER_WORKER;
                    scope.spawn(move || {
                        let ref_presentation =
                            TrustedPresentation::new().expect("reference trusted presentation");
                        let mut ref_cache: BTreeMap<RefCacheKey, (BlitReport, Vec<u8>)> =
                            BTreeMap::new();
                        let mut total_adds_ok = 0_usize;
                        let mut total_adds_quota = 0_usize;
                        let mut total_removes_ok = 0_usize;
                        let mut total_view_migrations = 0_usize;
                        let mut total_forged_trusted_denied = 0_usize;
                        let mut total_forged_y0_denied = 0_usize;
                        let mut total_dialogs_ok = 0_usize;
                        let mut total_popups_ok = 0_usize;

                        for seed in seed_start..seed_end {
            let mut rng = SplitMix64::new(0x4B4F_534D_u64 ^ seed.wrapping_mul(0x9E37_79B9));
            let shell_peer = PeerId(10);
            let app_peer = PeerId(11);
            let (mut server, mut host) = make_server_v2(
                INIT_W,
                INIT_H,
                BAR_H,
                &[
                    (shell_peer, SessionRole::SHELL),
                    (app_peer, SessionRole::APPLICATION),
                ],
            );

            // Establish shell v2 session with ShellManager (id=2) and one status-bar ShellSurface (surf=3, sh=4).
            let shell_conn = host.transport.connect(shell_peer);
            host.transport.send_call(
                shell_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::Hello {
                        queued_before: 0,
                        major: PROTOCOL_MAJOR,
                        session_version: 2,
                    },
                ),
                None,
            );
            host.transport.send_call(
                shell_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::Bind {
                        queued_before: 0,
                        interface: InterfaceId::ShellManager.number(),
                        new_id: oid(2),
                        version: 2,
                    },
                ),
                None,
            );
            host.transport.send_call(
                shell_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 1,
                    },
                ),
                None,
            );
            host.transport.send_call(
                shell_conn,
                encode_req_v2(
                    oid(2),
                    Request::Shell(ShellRequest::CreateShellSurface {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 2,
                        surface: oid(3),
                        role: ShellSurfaceRole::StatusBar,
                    }),
                ),
                None,
            );

            // Establish app v2 session with surface (id=2), AppView (id=3), and forged bright buffer (id=4).
            let app_conn = host.transport.connect(app_peer);
            host.transport.send_call(
                app_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::Hello {
                        queued_before: 0,
                        major: PROTOCOL_MAJOR,
                        session_version: 2,
                    },
                ),
                None,
            );
            host.transport.send_call(
                app_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(2),
                        version: 1,
                    },
                ),
                None,
            );
            host.transport.send_call(
                app_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::CreateAppView {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 2,
                        surface: oid(2),
                    },
                ),
                None,
            );
            host.transport.send_call(
                app_conn,
                encode_req_v2(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        width: INIT_W,
                        height: INIT_H,
                        stride: INIT_W * 4,
                        format: PixelFormat::Rgba8Premul,
                    },
                ),
                Some(solid(INIT_W, INIT_H, [255, 0, 255, 255])),
            );
            server.run_until_idle(&mut host, 256);
            let _ = host.transport.drain_replies_and_events(shell_conn);
            let _ = host.transport.drain_replies_and_events(app_conn);
            assert!(
                server.core().session_by_peer(shell_peer).is_some(),
                "shell session must be established"
            );
            assert!(
                server.core().session_by_peer(app_peer).is_some(),
                "app session must be established"
            );
            let app_view_key = server
                .core()
                .focus_holder()
                .expect("app view must hold initial focus")
                .get();

            let mut app_commit_seq = 0_u64;
            let mut app_queued = 0_u64;
            let mut app_next_id = 5_u32;
            let mut active_dialog: Option<(ObjectId, ObjectId)> = None;
            let mut active_popup: Option<(ObjectId, ObjectId)> = None;
            let mut check_held = false;
            let mut clock_ns = 1_000_000_u64;

            for step in 0..OUTPUT_PROP_STEPS {
                clock_ns += 20_000_000;
                host.set_now(MonoTime::from_nanos(clock_ns));
                let live_ids: Vec<u32> = server.core().logical_outputs().keys().copied().collect();
                let app_out_before = server
                    .core()
                    .scene()
                    .view(kosmo_scene::ViewKey::new(app_view_key))
                    .and_then(|v| v.placement)
                    .map(|p| p.output.get() as u32);
                let mut step_op = 0_u8; // 1=add, 2=remove, 3=forged_trusted, 4=forged_y0, 5=dialog, 6=popup

                match rng.next_usize(7) {
                    0 => {
                        // AddLogicalOutput (varying resolution, transform, scale; exercises at/over MAX_OUTPUTS).
                        step_op = 1;
                        let widths = [64_u32, 80, 96, 128];
                        let heights = [48_u32, 64, 80, 96];
                        let transforms = [
                            OutputTransform::Normal,
                            OutputTransform::Rotate90,
                            OutputTransform::Rotate180,
                            OutputTransform::Rotate270,
                        ];
                        let scales = [(1_u32, 1_u32), (3, 2), (2, 1)];
                        let w = widths[rng.next_usize(widths.len())];
                        let h = heights[rng.next_usize(heights.len())];
                        let tr = transforms[rng.next_usize(transforms.len())];
                        let (scale_num, scale_den) = scales[rng.next_usize(scales.len())];
                        host.transport.send_call(
                            shell_conn,
                            encode_req_v2(
                                oid(2),
                                Request::Shell(ShellRequest::AddLogicalOutput {
                                    queued_before: 0,
                                    x: (step as u32) * 32,
                                    y: 0,
                                    width: w,
                                    height: h,
                                    transform: tr,
                                    scale_num,
                                    scale_den,
                                }),
                            ),
                            None,
                        );
                    }
                    1 => {
                        // RemoveLogicalOutput (random non-primary output or unknown ID).
                        step_op = 2;
                        let removable: Vec<u32> =
                            live_ids.iter().copied().filter(|&id| id != 0).collect();
                        let target = if !removable.is_empty() && rng.next_usize(5) != 0 {
                            removable[rng.next_usize(removable.len())]
                        } else {
                            99
                        };
                        host.transport.send_call(
                            shell_conn,
                            encode_req_v2(
                                oid(2),
                                Request::Shell(ShellRequest::RemoveLogicalOutput {
                                    queued_before: 0,
                                    output_id: target,
                                }),
                            ),
                            None,
                        );
                    }
                    2 => {
                        // App commits bright forged magenta pixels attempting to paint across the entire output.
                        app_commit_seq += 1;
                        app_queued += 1;
                        let mut dmg = DamageRectList::new();
                        let _ = dmg.push(RawDamageRect {
                            x: 0,
                            y: 0,
                            width: INIT_W,
                            height: INIT_H,
                        });
                        host.transport.send_queued(
                            app_conn,
                            encode_req_v2(
                                oid(2),
                                Request::SurfaceCommit {
                                    seq: app_commit_seq,
                                    buffer: oid(4),
                                    damage: dmg,
                                },
                            ),
                        );
                    }
                    3 => {
                        // Shell SetPlacementV2 on random live output (including forged y=0 & forged Layer::Trusted).
                        let target_out = live_ids[rng.next_usize(live_ids.len())];
                        let meta = server.core().logical_output(target_out).unwrap();
                        let forged = rng.next_usize(3);
                        let (layer, y, h) = match forged {
                            0 => {
                                step_op = 3;
                                (ShellLayer::Trusted, 0, BAR_H)
                            }
                            1 => {
                                step_op = 4;
                                (ShellLayer::Shell, 0, BAR_H)
                            }
                            _ => (
                                ShellLayer::Shell,
                                BAR_H,
                                16_u32.min(meta.logical_height.saturating_sub(BAR_H).max(1)),
                            ),
                        };
                        host.transport.send_call(
                            shell_conn,
                            encode_req_v2(
                                oid(4),
                                Request::Shell(ShellRequest::SetPlacementV2 {
                                    queued_before: 0,
                                    layer,
                                    x: 0,
                                    y,
                                    width: meta.logical_width,
                                    height: h,
                                    output_id: target_out,
                                }),
                            ),
                            None,
                        );
                    }
                    4 => {
                        // Assign app view onto a random live output so removals exercise view migration.
                        let target_out = live_ids[rng.next_usize(live_ids.len())];
                        assert!(
                            server
                                .core_mut()
                                .assign_view_output(app_view_key, target_out),
                            "assign_view_output on live view & live output must succeed"
                        );
                    }
                    5 => {
                        // Toggle CheckKey press/release or Policy state.
                        if rng.next_bool() {
                            check_held = !check_held;
                            let state = if check_held {
                                KeyState::Press
                            } else {
                                KeyState::Release
                            };
                            host.inject_key(
                                DEFAULT_CHECK_KEY,
                                state,
                                MonoTime::from_nanos(clock_ns),
                            );
                        } else if rng.next_bool() {
                            let _ = server.core_mut().set_policy_normal();
                        } else {
                            let _ = server.core_mut().disconnect_policy();
                        }
                    }
                    _ => {
                        // Interleave transient dialog / popup creation and teardown.
                        if let Some((p_surf, p_obj)) = active_popup.take() {
                            let has_popup = server
                                .core()
                                .session_by_peer(app_peer)
                                .is_some_and(|s| s.object_table().get(p_obj).is_some());
                            if has_popup {
                                app_queued += 1;
                                host.transport.send_queued(
                                    app_conn,
                                    encode_req_v2(p_obj, Request::PopupDestroy),
                                );
                            }
                            let has_surf = server
                                .core()
                                .session_by_peer(app_peer)
                                .is_some_and(|s| s.object_table().get(p_surf).is_some());
                            if has_surf {
                                app_queued += 1;
                                host.transport.send_queued(
                                    app_conn,
                                    encode_req_v2(p_surf, Request::SurfaceDestroy),
                                );
                            }
                        } else if let Some((d_surf, d_obj)) = active_dialog.take() {
                            let has_dialog = server
                                .core()
                                .session_by_peer(app_peer)
                                .is_some_and(|s| s.object_table().get(d_obj).is_some());
                            if has_dialog {
                                app_queued += 1;
                                host.transport.send_queued(
                                    app_conn,
                                    encode_req_v2(d_obj, Request::AppViewDestroy),
                                );
                            }
                            let has_surf = server
                                .core()
                                .session_by_peer(app_peer)
                                .is_some_and(|s| s.object_table().get(d_surf).is_some());
                            if has_surf {
                                app_queued += 1;
                                host.transport.send_queued(
                                    app_conn,
                                    encode_req_v2(d_surf, Request::SurfaceDestroy),
                                );
                            }
                        } else if app_next_id < 4000 {
                            let s_id = oid(app_next_id);
                            let v_id = oid(app_next_id + 1);
                            app_next_id += 2;
                            host.transport.send_call(
                                app_conn,
                                encode_req_v2(
                                    ObjectId::SESSION,
                                    Request::CreateSurface {
                                        queued_before: app_queued,
                                        new_id: s_id,
                                        version: 1,
                                    },
                                ),
                                None,
                            );
                            if rng.next_bool() {
                                step_op = 5;
                                host.transport.send_call(
                                    app_conn,
                                    encode_req_v2(
                                        ObjectId::SESSION,
                                        Request::CreateDialog {
                                            queued_before: app_queued,
                                            new_id: v_id,
                                            version: 2,
                                            surface: s_id,
                                            parent: oid(3).get(),
                                            modal: true,
                                        },
                                    ),
                                    None,
                                );
                                active_dialog = Some((s_id, v_id));
                            } else {
                                step_op = 6;
                                host.transport.send_call(
                                    app_conn,
                                    encode_req_v2(
                                        ObjectId::SESSION,
                                        Request::CreatePopup {
                                            queued_before: app_queued,
                                            new_id: v_id,
                                            version: 1,
                                            surface: s_id,
                                            parent: oid(2),
                                            anchor_x: 4,
                                            anchor_y: 4,
                                            anchor_width: 12,
                                            anchor_height: 12,
                                            width: 40,
                                            height: 24,
                                        },
                                    ),
                                    None,
                                );
                                active_popup = Some((s_id, v_id));
                            }
                        }
                    }
                }

                server.run_until_idle(&mut host, 256);
                let (shell_replies, _) = host.transport.drain_replies_and_events(shell_conn);
                let (app_replies, _) = host.transport.drain_replies_and_events(app_conn);
                match step_op {
                    1 => {
                        for r in &shell_replies {
                            match decode_evt(r, InterfaceId::Session) {
                                Event::Reply {
                                    status: ReplyStatus::Ok,
                                    ..
                                } => total_adds_ok += 1,
                                Event::Reply {
                                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                                    ..
                                } => total_adds_quota += 1,
                                _ => {}
                            }
                        }
                    }
                    2 => {
                        let removed_ok = shell_replies.iter().any(|r| {
                            matches!(
                                decode_evt(r, InterfaceId::Session),
                                Event::Reply {
                                    status: ReplyStatus::Ok,
                                    ..
                                }
                            )
                        });
                        if removed_ok {
                            total_removes_ok += 1;
                            let app_out_after = server
                                .core()
                                .scene()
                                .view(kosmo_scene::ViewKey::new(app_view_key))
                                .and_then(|v| v.placement)
                                .map(|p| p.output.get() as u32);
                            if app_out_before.is_some() && app_out_after != app_out_before {
                                total_view_migrations += 1;
                            }
                        }
                    }
                    3 => {
                        if shell_replies.iter().any(|r| {
                            matches!(
                                decode_evt(r, InterfaceId::Session),
                                Event::Reply {
                                    status: ReplyStatus::Error(CallError::PermissionDenied),
                                    ..
                                }
                            )
                        }) {
                            total_forged_trusted_denied += 1;
                        }
                    }
                    4 => {
                        if shell_replies.iter().any(|r| {
                            matches!(
                                decode_evt(r, InterfaceId::Session),
                                Event::Reply {
                                    status: ReplyStatus::Error(CallError::InvalidArgument),
                                    ..
                                }
                            )
                        }) {
                            total_forged_y0_denied += 1;
                        }
                    }
                    5 => {
                        if app_replies.len() >= 2
                            && matches!(
                                decode_evt(&app_replies[1], InterfaceId::Session),
                                Event::Reply {
                                    status: ReplyStatus::Ok,
                                    ..
                                }
                            )
                        {
                            total_dialogs_ok += 1;
                        }
                    }
                    6 if app_replies.len() >= 2
                        && matches!(
                            decode_evt(&app_replies[1], InterfaceId::Session),
                            Event::Reply {
                                status: ReplyStatus::Ok,
                                ..
                            }
                        ) =>
                    {
                        total_popups_ok += 1;
                    }
                    _ => {}
                }
                assert!(
                    server.core().session_by_peer(shell_peer).is_some(),
                    "seed={seed} step={step}: shell session unexpectedly closed"
                );
                assert!(
                    server.core().session_by_peer(app_peer).is_some(),
                    "seed={seed} step={step}: app session unexpectedly closed"
                );

                // Invariants verified after EVERY step on EVERY live output.
                let core_ids: Vec<u32> = server.core().logical_outputs().keys().copied().collect();
                assert_eq!(
                    server.live_output_ids(),
                    core_ids,
                    "seed={seed} step={step}: ServerLoop OutputRuntimes diverged from ServerCore"
                );
                let cur_outputs: Vec<_> =
                    server.core().logical_outputs().values().copied().collect();
                assert!(!cur_outputs.is_empty() && cur_outputs.len() <= MAX_OUTPUTS);
                for meta in cur_outputs {
                    let out_u64 = u64::from(meta.output_id);
                    let scene_out = SceneOutputKey::new(out_u64);
                    let ind_out = IndicatorOutputKey::new(out_u64);

                    // INV-1: ViewTree reserved rect == Indicator reserved rect and Layer::Trusted is empty.
                    let scene_res = server
                        .core()
                        .scene()
                        .reserved_area(scene_out)
                        .expect("every live output has a ViewTree reserved strip");
                    let ind_res = server
                        .core()
                        .indicator()
                        .output_rect(ind_out)
                        .expect("every live output has an Indicator reserved strip");
                    assert_eq!(
                        (scene_res.x, scene_res.y, scene_res.width, scene_res.height),
                        (ind_res.x, ind_res.y, ind_res.width, ind_res.height),
                        "seed={seed} step={step} output={} reserved rect mismatch",
                        meta.output_id
                    );
                    assert!(
                        server
                            .core()
                            .scene()
                            .stacking_order(scene_out, Layer::Trusted)
                            .is_some_and(|s| s.is_empty()),
                        "seed={seed} step={step} output={} Layer::Trusted must stay empty",
                        meta.output_id
                    );

                    // INV-2: Zero placed non-trusted views intersect the output's reserved strip.
                    for placed in server.core().scene().scene(scene_out) {
                        assert!(
                            !placed.rect.intersects(scene_res),
                            "seed={seed} step={step} output={} view {:?} ({:?}) intersects reserved {:?}",
                            meta.output_id,
                            placed.view,
                            placed.rect,
                            scene_res
                        );
                    }

                    // INV-3: Composited+trusted-presented pixels inside the reserved strip match
                    // standalone TrustedPresentation::render_output(indicator.draw_plan_for(o)) byte-for-byte.
                    let (strip_desc, strip_bytes) = server
                        .read_back_output_strip(meta.output_id)
                        .expect("live output strip readback");
                    let plan = server
                        .core()
                        .indicator()
                        .draw_plan_for(ind_out)
                        .expect("output indicator draw plan");
                    let cache_key = (
                        meta.logical_width,
                        meta.logical_height,
                        plan.reserved,
                        plan.commands.clone(),
                    );
                    let (report, expected_strip) = ref_cache.entry(cache_key).or_insert_with(|| {
                        let mut expected_fb =
                            FrameBuffer::new_opaque_black(meta.logical_width, meta.logical_height)
                                .expect("expected fb");
                        let report = ref_presentation.render_output(&plan, &mut expected_fb);
                        let res = plan.reserved;
                        let fb_stride = expected_fb.desc().stride() as usize;
                        let row_bytes = (res.width as usize) * 4;
                        let mut expected_strip =
                            Vec::with_capacity((res.height as usize) * row_bytes);
                        for row in 0..(res.height as usize) {
                            let start =
                                (res.y as usize + row) * fb_stride + (res.x as usize) * 4;
                            expected_strip
                                .extend_from_slice(&expected_fb.bytes()[start..start + row_bytes]);
                        }
                        (report, expected_strip)
                    });
                    assert!(
                        report.pixels_written > 0,
                        "seed={seed} step={step} output={} expected non-zero trusted blit",
                        meta.output_id
                    );
                    assert_eq!(report.reserved, ind_res);
                    assert_eq!(strip_desc.width(), ind_res.width);
                    assert_eq!(strip_desc.height(), ind_res.height);
                    assert_eq!(
                        strip_bytes, *expected_strip,
                        "seed={seed} step={step} output={} trusted strip pixels diverged",
                        meta.output_id
                    );
                }

                // Clear active popup/dialog handle if server dismissed or rejected creation.
                if let Some((p_surf, p_obj)) = active_popup {
                    let obj_live = server
                        .core()
                        .session_by_peer(app_peer)
                        .is_some_and(|s| s.object_table().get(p_obj).is_some());
                    if !obj_live {
                        let surf_live = server
                            .core()
                            .session_by_peer(app_peer)
                            .is_some_and(|s| s.object_table().get(p_surf).is_some());
                        if surf_live {
                            app_queued += 1;
                            host.transport.send_queued(
                                app_conn,
                                encode_req_v2(p_surf, Request::SurfaceDestroy),
                            );
                        }
                        active_popup = None;
                    }
                }
                if let Some((d_surf, d_obj)) = active_dialog {
                    let obj_live = server
                        .core()
                        .session_by_peer(app_peer)
                        .is_some_and(|s| s.object_table().get(d_obj).is_some());
                    if !obj_live {
                        let surf_live = server
                            .core()
                            .session_by_peer(app_peer)
                            .is_some_and(|s| s.object_table().get(d_surf).is_some());
                        if surf_live {
                            app_queued += 1;
                            host.transport.send_queued(
                                app_conn,
                                encode_req_v2(d_surf, Request::SurfaceDestroy),
                            );
                        }
                        active_dialog = None;
                    }
                }
            }
            }

            PropCounters {
                adds_ok: total_adds_ok,
                adds_quota: total_adds_quota,
                removes_ok: total_removes_ok,
                view_migrations: total_view_migrations,
                forged_trusted_denied: total_forged_trusted_denied,
                forged_y0_denied: total_forged_y0_denied,
                dialogs_ok: total_dialogs_ok,
                popups_ok: total_popups_ok,
            }
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("property worker thread panicked"))
                .collect()
        });

        let total_adds_ok: usize = chunk_results.iter().map(|c| c.adds_ok).sum();
        let total_adds_quota: usize = chunk_results.iter().map(|c| c.adds_quota).sum();
        let total_removes_ok: usize = chunk_results.iter().map(|c| c.removes_ok).sum();
        let total_view_migrations: usize = chunk_results.iter().map(|c| c.view_migrations).sum();
        let total_forged_trusted_denied: usize =
            chunk_results.iter().map(|c| c.forged_trusted_denied).sum();
        let total_forged_y0_denied: usize = chunk_results.iter().map(|c| c.forged_y0_denied).sum();
        let total_dialogs_ok: usize = chunk_results.iter().map(|c| c.dialogs_ok).sum();
        let total_popups_ok: usize = chunk_results.iter().map(|c| c.popups_ok).sum();

        // Verify the generator genuinely exercised every operation class across the 32 seeds.
        assert!(
            total_adds_ok > 0,
            "expected successful AddLogicalOutput operations"
        );
        assert!(
            total_adds_quota > 0,
            "expected QuotaExceeded at MAX_OUTPUTS cap"
        );
        assert!(
            total_removes_ok > 0,
            "expected successful RemoveLogicalOutput operations"
        );
        assert!(
            total_view_migrations > 0,
            "expected view migrations on output removal"
        );
        assert!(
            total_forged_trusted_denied > 0,
            "expected forged Layer::Trusted rejections"
        );
        assert!(
            total_forged_y0_denied > 0,
            "expected forged y=0 reserved overlap rejections"
        );
        assert!(total_dialogs_ok > 0, "expected dialog creations");
        assert!(total_popups_ok > 0, "expected popup creations");
    }
}
