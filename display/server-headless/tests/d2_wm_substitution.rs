//! Stand-in window policy substitution tests for the headless display server.
//!
//! Verifies that replacing `kosmo_wm::FullscreenPolicy` with an independent
//! implementation of `kosmo_wm::WindowPolicy` produces identical scene
//! placements, focus transitions, keyboard routing, shell notifications, and
//! composited pixel digests across the full multi-client lifecycle.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers and assertions"
)]

use std::collections::BTreeMap;

use kosmo_focus::{ReservedKey, ReservedKind};
use kosmo_proto::{
    DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR,
    RawDamageRect, ReplyStatus, Request, SessionRole, ShellEvent, ShellRequest, ShellSurfaceRole,
    decode_with_interface, encode_message,
};
use kosmo_scene::{Layer, OutputKey, Rect};
use kosmo_server::{
    ConnId, DEFAULT_STOP_KEY, OutputId, PeerId, PolicyTable, ServerHost, ServerLoopConfig,
};
use kosmo_server_headless::{
    DisplayDeviceConfig, FullscreenPolicy, HeadlessServerHost, PixelDigest, ServerRunner,
};
use kosmo_types::{HidUsage, InputRecord, KeyAction, KeyState, MonoTime, PixelFormat, RecordBody};
use kosmo_wm::{
    PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicyRole, PolicySessionId, PolicyViewId, WindowPolicy,
};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const STATUS_BAR_H: u32 = 24;
const SWITCH_KEY: HidUsage = HidUsage::new(0x07, 0x3A);
const KEY_A: HidUsage = HidUsage::new(0x07, 0x04);
const KEY_B: HidUsage = HidUsage::new(0x07, 0x05);

/// Independent stand-in fullscreen policy implementing only [`WindowPolicy`]
/// without delegating to [`FullscreenPolicy`].
struct StandInFullscreenPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    bar_height: u32,
    owners: BTreeMap<PolicyViewId, PolicySessionId>,
    apps: Vec<PolicyViewId>,
    shells: Vec<PolicyViewId>,
    recency: Vec<PolicyViewId>,
    active: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl StandInFullscreenPolicy {
    fn new(width: u32, height: u32) -> Self {
        Self {
            output: PolicyOutputId(0),
            width,
            height,
            bar_height: STATUS_BAR_H,
            owners: BTreeMap::new(),
            apps: Vec::new(),
            shells: Vec::new(),
            recency: Vec::new(),
            active: None,
            foreground: None,
        }
    }

    fn effective_bar(&self) -> u32 {
        self.bar_height.min(self.height.saturating_sub(1))
    }

    fn current_shell_rect(&self) -> PolicyRect {
        let bar = self.effective_bar();
        if bar > 0 {
            PolicyRect::new(0, 0, self.width, bar)
        } else {
            PolicyRect::new(0, 0, self.width, self.height)
        }
    }

    fn current_app_rect(&self) -> PolicyRect {
        if self.shells.is_empty() {
            return PolicyRect::new(0, 0, self.width, self.height);
        }
        let bar = self.effective_bar();
        if bar > 0 {
            PolicyRect::new(0, bar, self.width, self.height - bar)
        } else {
            PolicyRect::new(0, 0, self.width, self.height)
        }
    }

    fn bump_recency(&mut self, view: PolicyViewId) {
        self.recency.retain(|&v| v != view);
        self.recency.push(view);
    }

    fn select_fallback(&mut self, out: &mut Vec<PolicyDecision>) {
        let next = self
            .recency
            .iter()
            .rev()
            .copied()
            .find(|v| self.apps.contains(v))
            .or_else(|| self.apps.last().copied());
        match next {
            Some(view) => {
                let sess = self.owners[&view];
                self.bump_recency(view);
                self.active = Some(view);
                if self.width > 0 && self.height > 0 {
                    out.push(PolicyDecision::Raise { view });
                }
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                if self.foreground != Some(sess) {
                    self.foreground = Some(sess);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(sess),
                    });
                }
            }
            None => {
                self.active = None;
                out.push(PolicyDecision::SetFocus { view: None });
                if self.foreground.is_some() {
                    self.foreground = None;
                    out.push(PolicyDecision::SetForeground { session: None });
                }
            }
        }
    }
}

impl WindowPolicy for StandInFullscreenPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::OutputConfigured {
                output,
                width,
                height,
            } => {
                if output != self.output {
                    return;
                }
                self.width = width;
                self.height = height;
                if width == 0 || height == 0 {
                    return;
                }
                let s_rect = self.current_shell_rect();
                for &v in &self.shells {
                    out.push(PolicyDecision::Place {
                        view: v,
                        output: self.output,
                        layer: PolicyLayer::Shell,
                        rect: s_rect,
                    });
                }
                let a_rect = self.current_app_rect();
                for &v in &self.apps {
                    out.push(PolicyDecision::Place {
                        view: v,
                        output: self.output,
                        layer: PolicyLayer::Application,
                        rect: a_rect,
                    });
                }
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => {
                self.owners.insert(view, session);
                match role {
                    PolicyRole::Shell => {
                        let first_shell = self.shells.is_empty();
                        self.shells.retain(|&v| v != view);
                        self.shells.push(view);
                        if self.width == 0 || self.height == 0 {
                            return;
                        }
                        out.push(PolicyDecision::Place {
                            view,
                            output: self.output,
                            layer: PolicyLayer::Shell,
                            rect: self.current_shell_rect(),
                        });
                        if first_shell && self.effective_bar() > 0 {
                            let a_rect = self.current_app_rect();
                            for &app in &self.apps {
                                out.push(PolicyDecision::Place {
                                    view: app,
                                    output: self.output,
                                    layer: PolicyLayer::Application,
                                    rect: a_rect,
                                });
                            }
                        }
                    }
                    PolicyRole::Application => {
                        self.apps.retain(|&v| v != view);
                        self.apps.push(view);
                        self.bump_recency(view);
                        self.active = Some(view);
                        self.foreground = Some(session);
                        if self.width > 0 && self.height > 0 {
                            out.push(PolicyDecision::Place {
                                view,
                                output: self.output,
                                layer: PolicyLayer::Application,
                                rect: self.current_app_rect(),
                            });
                            if self.apps.len() > 1 {
                                out.push(PolicyDecision::Raise { view });
                            }
                        }
                        out.push(PolicyDecision::SetFocus { view: Some(view) });
                        out.push(PolicyDecision::SetForeground {
                            session: Some(session),
                        });
                    }
                }
            }
            PolicyEvent::ShellActivateView { view } => {
                if !self.apps.contains(&view) || self.active == Some(view) {
                    return;
                }
                let sess = self.owners[&view];
                self.bump_recency(view);
                self.active = Some(view);
                self.foreground = Some(sess);
                if self.width > 0 && self.height > 0 {
                    out.push(PolicyDecision::Raise { view });
                }
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(sess),
                });
            }
            PolicyEvent::GlobalKey {
                kind: PolicyGlobalKey::Switch | PolicyGlobalKey::System,
                ..
            } => {
                if self.apps.len() <= 1 {
                    return;
                }
                let pos = self
                    .active
                    .and_then(|v| self.apps.iter().position(|&item| item == v))
                    .unwrap_or(self.apps.len() - 1);
                let next = self.apps[(pos + 1) % self.apps.len()];
                let sess = self.owners[&next];
                self.bump_recency(next);
                self.active = Some(next);
                self.foreground = Some(sess);
                if self.width > 0 && self.height > 0 {
                    out.push(PolicyDecision::Raise { view: next });
                }
                out.push(PolicyDecision::SetFocus { view: Some(next) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(sess),
                });
            }
            PolicyEvent::ViewDestroyed { session, view } => {
                self.owners.remove(&view);
                if self.shells.contains(&view) {
                    let bar = self.effective_bar();
                    self.shells.retain(|&v| v != view);
                    if self.shells.is_empty() && bar > 0 && self.width > 0 && self.height > 0 {
                        let a_rect = self.current_app_rect();
                        for &app in &self.apps {
                            out.push(PolicyDecision::Place {
                                view: app,
                                output: self.output,
                                layer: PolicyLayer::Application,
                                rect: a_rect,
                            });
                        }
                    }
                    return;
                }
                self.apps.retain(|&v| v != view);
                self.recency.retain(|&v| v != view);
                if self.active == Some(view) {
                    self.select_fallback(out);
                } else if self.foreground == Some(session)
                    && !self
                        .apps
                        .iter()
                        .any(|v| self.owners.get(v) == Some(&session))
                {
                    let next_sess = self
                        .recency
                        .last()
                        .and_then(|v| self.owners.get(v).copied());
                    if self.foreground != next_sess {
                        self.foreground = next_sess;
                        out.push(PolicyDecision::SetForeground { session: next_sess });
                    }
                }
            }
            PolicyEvent::SessionClosed { session } => {
                let had_shell = !self.shells.is_empty();
                let bar = self.effective_bar();
                let owned: Vec<PolicyViewId> = self
                    .owners
                    .iter()
                    .filter_map(|(&v, &s)| (s == session).then_some(v))
                    .collect();
                let lost_focus = self.active.is_some_and(|v| owned.contains(&v));
                for v in &owned {
                    self.owners.remove(v);
                }
                self.shells.retain(|v| !owned.contains(v));
                self.apps.retain(|v| !owned.contains(v));
                self.recency.retain(|v| !owned.contains(v));
                if had_shell
                    && self.shells.is_empty()
                    && bar > 0
                    && self.width > 0
                    && self.height > 0
                {
                    let a_rect = self.current_app_rect();
                    for &app in &self.apps {
                        out.push(PolicyDecision::Place {
                            view: app,
                            output: self.output,
                            layer: PolicyLayer::Application,
                            rect: a_rect,
                        });
                    }
                }
                if lost_focus {
                    self.select_fallback(out);
                } else if self.foreground == Some(session) {
                    let next_sess = self
                        .recency
                        .last()
                        .and_then(|v| self.owners.get(v).copied());
                    if self.foreground != next_sess {
                        self.foreground = next_sess;
                        out.push(PolicyDecision::SetForeground { session: next_sess });
                    }
                }
            }
            PolicyEvent::FocusHolderLost { previous } => {
                self.owners.remove(&previous);
                self.apps.retain(|&v| v != previous);
                self.recency.retain(|&v| v != previous);
                if self.active == Some(previous) {
                    self.select_fallback(out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ScenarioSummary {
    policy_rejections: u64,
    scene_after_shell: Vec<(u64, Layer, Rect)>,
    focus_checkpoints: Vec<Option<u64>>,
    app1_keys: Vec<(HidUsage, KeyAction)>,
    app2_keys: Vec<(HidUsage, KeyAction)>,
    active_view_changes: Vec<(u64, u64, u64)>,
    digests: Vec<PixelDigest>,
}

fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

fn solid_rgba(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let px = usize::try_from(width * height).unwrap();
    let mut bytes = Vec::with_capacity(px * 4);
    for _ in 0..px {
        bytes.extend_from_slice(&rgba);
    }
    bytes
}

fn send_call_expect_ok<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    conn: ConnId,
    object: ObjectId,
    req: Request,
    mem: Option<&[u8]>,
) {
    let frame = encode_req(object, req);
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &frame, mem)
        .unwrap();
    runner.run_until_idle();
    let reply_bytes = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .expect("expected reply frame");
    let (_, msg) =
        decode_with_interface(&reply_bytes, InterfaceId::Session, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(Event::Welcome { .. }) => {}
        Message::Event(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }) => {}
        other => panic!("unexpected reply: {other:?}"),
    }
}

fn send_commit<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    conn: ConnId,
    surface: ObjectId,
    buffer: ObjectId,
    seq: u64,
    width: u32,
    height: u32,
) {
    let mut damage = DamageRectList::new();
    damage
        .push(RawDamageRect::new(0, 0, width, height))
        .unwrap();
    let frame = encode_req(
        surface,
        Request::SurfaceCommit {
            seq,
            buffer,
            damage,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn, &frame)
        .unwrap();
    runner.run_until_idle();
}

fn inject_key_tap<P: WindowPolicy>(runner: &mut ServerRunner<P>, usage: HidUsage, t_ns: u64) {
    for (state, dt) in [(KeyState::Press, 0_u64), (KeyState::Release, 5_000_000)] {
        let time = MonoTime::from_nanos(t_ns + dt);
        runner.inject_record(
            0,
            InputRecord {
                time,
                body: RecordBody::Key { usage, state },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time,
                body: RecordBody::PacketEnd,
            },
        );
    }
    runner.run_until_idle();
}

fn drain_keyboard_keys<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    conn: ConnId,
    expected_obj: ObjectId,
) -> Vec<(HidUsage, KeyAction)> {
    let mut keys = Vec::new();
    while let Some(bytes) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((obj, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&bytes, InterfaceId::Keyboard, 1, Direction::Event)
            && obj == expected_obj
        {
            keys.push((event.usage, event.action));
        }
    }
    keys
}

fn drain_active_view_changes<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    shell_conn: ConnId,
    expected_obj: ObjectId,
    out: &mut Vec<(u64, u64, u64)>,
) {
    while let Some(bytes) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(shell_conn)
    {
        if let Ok((
            obj,
            Message::Event(Event::Shell(ShellEvent::ActiveViewChanged {
                view_id,
                session_id,
                focus_gen,
            })),
        )) = decode_with_interface(&bytes, InterfaceId::ShellManager, 1, Direction::Event)
            && obj == expected_obj
        {
            out.push((view_id, session_id, focus_gen));
        }
    }
}

fn setup_app_client<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    peer: PeerId,
    rgba: [u8; 4],
) -> ConnId {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            new_id: oid(2),
            version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        oid(2),
        Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
        },
        None,
    );
    let pixels = solid_rgba(WIDTH, HEIGHT, rgba);
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&pixels),
    );
    send_commit(runner, conn, oid(4), oid(6), 1, WIDTH, HEIGHT);
    let _ = drain_keyboard_keys(runner, conn, oid(3));
    conn
}

fn setup_shell_client<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    peer: PeerId,
    bar_rgba: [u8; 4],
    active_changes: &mut Vec<(u64, u64, u64)>,
) -> ConnId {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        None,
    );
    send_call_expect_ok(
        runner,
        conn,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        None,
    );
    let pixels = solid_rgba(WIDTH, HEIGHT, bar_rgba);
    send_call_expect_ok(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&pixels),
    );
    send_commit(runner, conn, oid(3), oid(5), 1, WIDTH, HEIGHT);
    drain_active_view_changes(runner, conn, oid(2), active_changes);
    conn
}

fn run_server_scenario<P: WindowPolicy>(policy: P) -> ScenarioSummary {
    let mut cfg = ServerLoopConfig::default();
    cfg.base_config.output_width = WIDTH;
    cfg.base_config.output_height = HEIGHT;
    cfg.reserved_keys.push(ReservedKey {
        usage: SWITCH_KEY,
        kind: ReservedKind::System,
    });

    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::SHELL, None);

    let host = HeadlessServerHost::with_display_config(
        DisplayDeviceConfig::new(WIDTH, HEIGHT),
        DEFAULT_STOP_KEY,
    );
    let mut runner = ServerRunner::new(cfg, pt, policy, host).unwrap();

    let mut active_view_changes = Vec::new();
    let mut focus_checkpoints = Vec::new();
    let mut digests = Vec::new();
    let mut app1_keys = Vec::new();
    let mut app2_keys = Vec::new();

    // 1. Two app clients (v1 red, v2 blue) + privileged shell client (status bar green).
    let app1 = setup_app_client(&mut runner, PeerId(1), [220, 40, 40, 255]);
    let app2 = setup_app_client(&mut runner, PeerId(2), [40, 80, 220, 255]);
    let shell = setup_shell_client(
        &mut runner,
        PeerId(3),
        [30, 180, 70, 255],
        &mut active_view_changes,
    );

    let scene_after_shell: Vec<(u64, Layer, Rect)> = runner
        .server_loop()
        .core()
        .scene()
        .scene(OutputKey::new(0))
        .map(|placed| (placed.view.get(), placed.layer, placed.rect))
        .collect();
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(runner.pixel_digest(0, OutputId(0)).expect("initial digest"));

    // 2. ShellManager.ActivateView(v1 = 1) switches focus and raises v1; key routes to s1 only.
    send_call_expect_ok(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 1,
            view_id: 1,
        }),
        None,
    );
    drain_active_view_changes(&mut runner, shell, oid(2), &mut active_view_changes);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("after activate v1 digest"),
    );

    inject_key_tap(&mut runner, KEY_A, 10_000_000);
    app1_keys.extend(drain_keyboard_keys(&mut runner, app1, oid(3)));
    app2_keys.extend(drain_keyboard_keys(&mut runner, app2, oid(3)));

    // 3. Reserved global switch key cycles back to v2; key routes to s2 only.
    inject_key_tap(&mut runner, SWITCH_KEY, 30_000_000);
    drain_active_view_changes(&mut runner, shell, oid(2), &mut active_view_changes);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("after switch v2 digest"),
    );

    inject_key_tap(&mut runner, KEY_B, 50_000_000);
    app1_keys.extend(drain_keyboard_keys(&mut runner, app1, oid(3)));
    app2_keys.extend(drain_keyboard_keys(&mut runner, app2, oid(3)));

    // 4. Destroy v2 -> focus and composited output fall back to v1.
    let destroy_v2 = encode_req(oid(5), Request::AppViewDestroy);
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(app2, &destroy_v2)
        .unwrap();
    runner.run_until_idle();
    drain_active_view_changes(&mut runner, shell, oid(2), &mut active_view_changes);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("after destroy v2 digest"),
    );

    // 5. Close s1 -> focus clears to None, only background + shell bar remain.
    runner.host_mut().transport_mut().client_disconnect(app1);
    runner.run_until_idle();
    drain_active_view_changes(&mut runner, shell, oid(2), &mut active_view_changes);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("after close s1 digest"),
    );

    ScenarioSummary {
        policy_rejections: runner.server_loop().core().policy_rejections(),
        scene_after_shell,
        focus_checkpoints,
        app1_keys,
        app2_keys,
        active_view_changes,
        digests,
    }
}

#[test]
fn stand_in_window_policy_matches_fullscreen_policy_across_full_lifecycle() {
    let builtin = run_server_scenario(FullscreenPolicy::new(WIDTH, HEIGHT));
    let standin = run_server_scenario(StandInFullscreenPolicy::new(WIDTH, HEIGHT));

    assert_eq!(builtin.policy_rejections, 0);
    assert_eq!(standin.policy_rejections, 0);

    // Verify expected scene layout: apps in remaining 160x96 below top 160x24 shell bar.
    assert_eq!(
        builtin.scene_after_shell,
        vec![
            (
                1,
                Layer::Application,
                Rect::new(0, STATUS_BAR_H, WIDTH, HEIGHT - STATUS_BAR_H)
            ),
            (
                2,
                Layer::Application,
                Rect::new(0, STATUS_BAR_H, WIDTH, HEIGHT - STATUS_BAR_H)
            ),
            (3, Layer::Shell, Rect::new(0, 0, WIDTH, STATUS_BAR_H)),
        ]
    );

    // Verify focus transitions: v2 -> v1 (ActivateView) -> v2 (switch key) -> v1 (v2 destroyed) -> None (s1 closed).
    assert_eq!(
        builtin.focus_checkpoints,
        vec![Some(2), Some(1), Some(2), Some(1), None]
    );

    // Verify keyboard routing followed the active focus holder exclusively.
    assert_eq!(
        builtin.app1_keys,
        vec![(KEY_A, KeyAction::Press), (KEY_A, KeyAction::Release)]
    );
    assert_eq!(
        builtin.app2_keys,
        vec![(KEY_B, KeyAction::Press), (KEY_B, KeyAction::Release)]
    );

    // Verify shell ActiveViewChanged notifications cover the initial Bind(ShellManager)
    // snapshot plus every focus transition with strictly increasing focus_gen values:
    // v2 snapshot -> v1 (ActivateView) -> v2 (switch key) -> none (DestroyView v2)
    // -> v1 (policy fallback) -> none (CloseSession s1).
    assert!(!builtin.active_view_changes.is_empty());
    let active_pairs: Vec<(u64, u64)> = builtin
        .active_view_changes
        .iter()
        .map(|&(view_id, session_id, _)| (view_id, session_id))
        .collect();
    assert_eq!(
        active_pairs,
        vec![(2, 2), (1, 1), (2, 2), (0, 0), (1, 1), (0, 0)]
    );
    for pair in builtin.active_view_changes.windows(2) {
        assert!(
            pair[0].2 < pair[1].2,
            "expected strictly increasing focus_gen across ActiveViewChanged: {:?} -> {:?}",
            pair[0],
            pair[1]
        );
    }

    // Verify visual checkpoints actually change when switching views and match when returning.
    assert_eq!(builtin.digests.len(), 5);
    assert_ne!(builtin.digests[0].sha256(), builtin.digests[1].sha256());
    assert_eq!(builtin.digests[2].sha256(), builtin.digests[0].sha256());
    assert_eq!(builtin.digests[3].sha256(), builtin.digests[1].sha256());
    assert_ne!(builtin.digests[4].sha256(), builtin.digests[3].sha256());
    assert_ne!(builtin.digests[4].sha256(), builtin.digests[0].sha256());

    // Stand-in policy matches built-in FullscreenPolicy on every observable output and pixel digest.
    assert_eq!(builtin, standin);
    for (idx, (a, b)) in builtin
        .digests
        .iter()
        .zip(standin.digests.iter())
        .enumerate()
    {
        assert_eq!(
            a.sha256(),
            b.sha256(),
            "checkpoint {idx} PixelDigest mismatch between FullscreenPolicy and StandInFullscreenPolicy"
        );
    }
}
