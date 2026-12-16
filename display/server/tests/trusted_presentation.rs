//! Integration tests for server-side trusted presentation, verification-key
//! isolation, fail-closed policy transitions, and stuck-shell degradation.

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
