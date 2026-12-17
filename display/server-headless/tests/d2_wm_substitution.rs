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
    CallError, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId,
    PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, SessionRole, ShellEvent, ShellRequest,
    ShellSurfaceRole, decode_with_interface, encode_message,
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
    DialogModality, MAX_MODAL_DEPTH, MAX_POPUP_DEPTH, NavigationAction, PageLayoutSpec, PageSplit,
    PolicyDecision, PolicyEvent, PolicyGlobalKey, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicyRejectionReason, PolicyRole, PolicySessionId, PolicyViewId, PopupAnchor, RegionTarget,
    WindowPolicy,
    layout::{clamp_to_bounds, compute_page_slots, place_dialog, place_popup},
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

const V2_WIDTH: u32 = 320;
const V2_HEIGHT: u32 = 240;
const V2_TRUSTED_H: u32 = 16;

#[derive(Clone, Copy)]
struct StandInPopup {
    view: PolicyViewId,
    session: PolicySessionId,
    parent: PolicyViewId,
    root: PolicyViewId,
    depth: usize,
    anchor: PopupAnchor,
    rect: Option<PolicyRect>,
}

#[derive(Clone, Copy)]
struct StandInDialog {
    view: PolicyViewId,
    session: PolicySessionId,
    root_task: PolicyViewId,
    modality: DialogModality,
    requested: Option<(u32, u32)>,
}

/// Independent v2 desktop window policy implementing only [`WindowPolicy`] and
/// reusing only pure [`kosmo_wm::layout`] geometry helpers (zero delegation to
/// [`FullscreenPolicy`]).
struct StandInDesktopPolicy {
    output: PolicyOutputId,
    width: u32,
    height: u32,
    reserved_top: u32,
    bar_height: u32,
    owners: BTreeMap<PolicyViewId, PolicySessionId>,
    apps: Vec<PolicyViewId>,
    shells: Vec<PolicyViewId>,
    shell_overlays: Vec<(PolicyViewId, Option<PolicyRect>)>,
    dialogs: Vec<StandInDialog>,
    popups: Vec<StandInPopup>,
    nav_depths: BTreeMap<PolicyViewId, u32>,
    page_layout: Option<PageLayoutSpec>,
    recency: Vec<PolicyViewId>,
    focused: Option<PolicyViewId>,
    foreground: Option<PolicySessionId>,
}

impl StandInDesktopPolicy {
    fn new(width: u32, height: u32, reserved_top: u32) -> Self {
        Self {
            output: PolicyOutputId(0),
            width,
            height,
            reserved_top,
            bar_height: STATUS_BAR_H,
            owners: BTreeMap::new(),
            apps: Vec::new(),
            shells: Vec::new(),
            shell_overlays: Vec::new(),
            dialogs: Vec::new(),
            popups: Vec::new(),
            nav_depths: BTreeMap::new(),
            page_layout: None,
            recency: Vec::new(),
            focused: None,
            foreground: None,
        }
    }

    fn safe_rect(&self) -> PolicyRect {
        let top = self.reserved_top.min(self.height.saturating_sub(1));
        PolicyRect::new(0, top, self.width, self.height.saturating_sub(top))
    }

    fn bar_rect(&self) -> PolicyRect {
        let safe = self.safe_rect();
        let bar = self.bar_height.min(safe.height.saturating_sub(1));
        PolicyRect::new(0, safe.y, self.width, bar)
    }

    fn app_bounds(&self) -> PolicyRect {
        let safe = self.safe_rect();
        if self.shells.is_empty() {
            return safe;
        }
        let bar = self.bar_height.min(safe.height.saturating_sub(1));
        PolicyRect::new(0, safe.y + bar, self.width, safe.height - bar)
    }

    fn app_slot_rect(&self, view: PolicyViewId) -> PolicyRect {
        let bounds = self.app_bounds();
        if let Some(spec) = self.page_layout {
            let count = spec.slot_count();
            if let Some(idx) = spec.slots[..count].iter().position(|s| *s == Some(view))
                && let Some((rects, _)) = compute_page_slots(bounds, spec.split)
            {
                return rects[idx];
            }
        }
        bounds
    }

    fn view_rect(&self, view: PolicyViewId) -> Option<PolicyRect> {
        if let Some(p) = self.popups.iter().find(|p| p.view == view) {
            return p.rect;
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            return place_dialog(self.app_bounds(), d.requested);
        }
        if self.apps.contains(&view) {
            return Some(self.app_slot_rect(view));
        }
        if self.shells.contains(&view) {
            return Some(self.bar_rect());
        }
        if let Some((_, req)) = self.shell_overlays.iter().find(|(v, _)| *v == view) {
            return match *req {
                Some(r) if !r.is_empty() => clamp_to_bounds(r, self.safe_rect()),
                _ => Some(self.app_bounds()),
            };
        }
        None
    }

    fn task_root(&self, view: PolicyViewId) -> Option<PolicyViewId> {
        if self.apps.contains(&view) {
            return Some(view);
        }
        if let Some(d) = self.dialogs.iter().find(|d| d.view == view) {
            return Some(d.root_task);
        }
        if let Some(p) = self.popups.iter().find(|p| p.view == view) {
            return self.task_root(p.root);
        }
        None
    }

    fn topmost_modal(&self, root_task: PolicyViewId) -> Option<PolicyViewId> {
        self.dialogs
            .iter()
            .rev()
            .find(|d| d.root_task == root_task && d.modality == DialogModality::TaskModal)
            .map(|d| d.view)
    }

    fn effective_focus(&self, target: PolicyViewId) -> Option<PolicyViewId> {
        let root = self.task_root(target)?;
        if let Some(modal) = self.topmost_modal(root) {
            return Some(modal);
        }
        Some(target)
    }

    fn dismiss_all_popups(&mut self, out: &mut Vec<PolicyDecision>) {
        while let Some(p) = self.popups.pop() {
            out.push(PolicyDecision::Dismiss { view: p.view });
        }
    }

    fn raise_overlays(&self, out: &mut Vec<PolicyDecision>) {
        for &(v, _) in &self.shell_overlays {
            out.push(PolicyDecision::Raise { view: v });
        }
    }

    fn set_focus_and_fg(
        &mut self,
        view: Option<PolicyViewId>,
        raise: bool,
        out: &mut Vec<PolicyDecision>,
    ) {
        self.focused = view;
        if let Some(v) = view {
            if raise {
                if let Some(root) = self.task_root(v)
                    && root != v
                {
                    out.push(PolicyDecision::Raise { view: root });
                }
                out.push(PolicyDecision::Raise { view: v });
            }
            out.push(PolicyDecision::SetFocus { view: Some(v) });
            if let Some(&sess) = self.owners.get(&v)
                && self.foreground != Some(sess)
            {
                self.foreground = Some(sess);
                out.push(PolicyDecision::SetForeground {
                    session: Some(sess),
                });
            }
        } else {
            out.push(PolicyDecision::SetFocus { view: None });
            if self.foreground.is_some() {
                self.foreground = None;
                out.push(PolicyDecision::SetForeground { session: None });
            }
        }
    }

    fn place_apps(&self, out: &mut Vec<PolicyDecision>) {
        for &app in &self.apps {
            out.push(PolicyDecision::Place {
                view: app,
                output: self.output,
                layer: PolicyLayer::Application,
                rect: self.app_slot_rect(app),
            });
        }
    }

    fn bump_recency(&mut self, view: PolicyViewId) {
        self.recency.retain(|&v| v != view);
        self.recency.push(view);
    }

    fn relayout_popups(&mut self, out: &mut Vec<PolicyDecision>) {
        for idx in 0..self.popups.len() {
            let parent = self.popups[idx].parent;
            let root = self.popups[idx].root;
            let anchor = self.popups[idx].anchor;
            let depth = self.popups[idx].depth;
            if let (Some(pr), Some(rr)) = (self.view_rect(parent), self.view_rect(root))
                && let Some(rect) = place_popup(anchor, pr, rr, depth > 1)
            {
                self.popups[idx].rect = Some(rect);
                out.push(PolicyDecision::Place {
                    view: self.popups[idx].view,
                    output: self.output,
                    layer: PolicyLayer::Overlay,
                    rect,
                });
            }
        }
    }
}

impl WindowPolicy for StandInDesktopPolicy {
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
            }
            PolicyEvent::ViewCreated {
                session,
                view,
                role,
            } => {
                self.owners.insert(view, session);
                match role {
                    PolicyRole::Shell => {
                        let first = self.shells.is_empty();
                        self.shells.push(view);
                        out.push(PolicyDecision::Place {
                            view,
                            output: self.output,
                            layer: PolicyLayer::Shell,
                            rect: self.bar_rect(),
                        });
                        if first {
                            self.place_apps(out);
                        }
                    }
                    PolicyRole::Application => {
                        self.apps.push(view);
                        self.bump_recency(view);
                        out.push(PolicyDecision::Place {
                            view,
                            output: self.output,
                            layer: PolicyLayer::Application,
                            rect: self.app_slot_rect(view),
                        });
                        let raise = self.apps.len() > 1;
                        self.set_focus_and_fg(Some(view), raise, out);
                    }
                }
            }
            PolicyEvent::ShellOverlayCreated {
                session,
                view,
                rect,
            } => {
                self.owners.insert(view, session);
                self.shell_overlays.push((view, rect));
                if let Some(placed) = self.view_rect(view) {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: PolicyLayer::Overlay,
                        rect: placed,
                    });
                }
            }
            PolicyEvent::PopupCreated {
                session,
                view,
                parent,
                anchor,
            } => {
                self.owners.insert(view, session);
                let (root, depth) = if let Some(pp) = self.popups.iter().find(|p| p.view == parent)
                {
                    if pp.depth >= MAX_POPUP_DEPTH {
                        out.push(PolicyDecision::Reject {
                            view: Some(view),
                            reason: PolicyRejectionReason::PopupDepthExceeded,
                        });
                        return;
                    }
                    (pp.root, pp.depth + 1)
                } else {
                    (parent, 1)
                };
                let placed = match (self.view_rect(parent), self.view_rect(root)) {
                    (Some(pr), Some(rr)) => place_popup(anchor, pr, rr, depth > 1),
                    _ => None,
                };
                self.popups.push(StandInPopup {
                    view,
                    session,
                    parent,
                    root,
                    depth,
                    anchor,
                    rect: placed,
                });
                if let Some(rect) = placed {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: PolicyLayer::Overlay,
                        rect,
                    });
                    out.push(PolicyDecision::Raise { view });
                    if self.task_root(root).is_some() {
                        self.raise_overlays(out);
                    }
                }
                self.focused = Some(view);
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                if self.task_root(root).is_some() && self.foreground != Some(session) {
                    self.foreground = Some(session);
                    out.push(PolicyDecision::SetForeground {
                        session: Some(session),
                    });
                }
            }
            PolicyEvent::PopupRepositioned { view, anchor } => {
                if let Some(p) = self.popups.iter_mut().find(|p| p.view == view) {
                    p.anchor = anchor;
                    self.relayout_popups(out);
                }
            }
            PolicyEvent::DialogCreated {
                session,
                view,
                parent,
                modality,
                requested_size,
            } => {
                let root_task = parent.and_then(|p| self.task_root(p)).unwrap_or(view);
                let modal_count = self
                    .dialogs
                    .iter()
                    .filter(|d| d.root_task == root_task && d.modality == DialogModality::TaskModal)
                    .count();
                if modality == DialogModality::TaskModal && modal_count >= MAX_MODAL_DEPTH {
                    out.push(PolicyDecision::Reject {
                        view: Some(view),
                        reason: PolicyRejectionReason::ModalDepthExceeded,
                    });
                    return;
                }
                self.owners.insert(view, session);
                self.dialogs.push(StandInDialog {
                    view,
                    session,
                    root_task,
                    modality,
                    requested: requested_size,
                });
                if let Some(rect) = place_dialog(self.app_bounds(), requested_size) {
                    out.push(PolicyDecision::Place {
                        view,
                        output: self.output,
                        layer: PolicyLayer::Application,
                        rect,
                    });
                    out.push(PolicyDecision::Raise { view });
                }
                self.dismiss_all_popups(out);
                self.bump_recency(view);
                self.set_focus_and_fg(Some(view), false, out);
            }
            PolicyEvent::PageLayoutSet { layout } => {
                self.dismiss_all_popups(out);
                self.page_layout = layout;
                self.place_apps(out);
                if let Some(spec) = layout {
                    let count = spec.slot_count();
                    let active_in_layout = self
                        .focused
                        .and_then(|f| self.task_root(f))
                        .is_some_and(|r| spec.slots[..count].contains(&Some(r)));
                    if !active_in_layout
                        && let Some(first) = spec.slots[..count].iter().flatten().next().copied()
                        && let Some(eff) = self.effective_focus(first)
                    {
                        self.set_focus_and_fg(Some(eff), true, out);
                    }
                }
            }
            PolicyEvent::SwitchRegion { target } => {
                let Some(spec) = self.page_layout else {
                    return;
                };
                let populated: Vec<PolicyViewId> = spec.slots[..spec.slot_count()]
                    .iter()
                    .flatten()
                    .copied()
                    .collect();
                if populated.is_empty() {
                    return;
                }
                let cur_idx = self
                    .focused
                    .and_then(|f| self.task_root(f))
                    .and_then(|r| populated.iter().position(|&v| v == r))
                    .unwrap_or(0);
                let next_view = match target {
                    RegionTarget::Next => populated[(cur_idx + 1) % populated.len()],
                    RegionTarget::Prev => {
                        populated[(cur_idx + populated.len() - 1) % populated.len()]
                    }
                    RegionTarget::Slot(s) => {
                        let Some(v) = spec.slots.get(usize::from(s.0)).copied().flatten() else {
                            return;
                        };
                        v
                    }
                };
                self.dismiss_all_popups(out);
                if let Some(eff) = self.effective_focus(next_view) {
                    self.set_focus_and_fg(Some(eff), true, out);
                }
            }
            PolicyEvent::NavigationDepthSet { view, depth } => {
                self.nav_depths.insert(view, depth);
            }
            PolicyEvent::ShellActivateView { view } => {
                if let Some(eff) = self.effective_focus(view) {
                    self.dismiss_all_popups(out);
                    self.bump_recency(eff);
                    self.set_focus_and_fg(Some(eff), true, out);
                }
            }
            PolicyEvent::GlobalKey { kind, .. } => match kind {
                PolicyGlobalKey::Back => {
                    if let Some(top) = self.popups.pop() {
                        out.push(PolicyDecision::Dismiss { view: top.view });
                        let next = self
                            .popups
                            .last()
                            .map(|p| p.view)
                            .or_else(|| self.effective_focus(top.root));
                        if let Some(v) = next {
                            self.focused = Some(v);
                            out.push(PolicyDecision::SetFocus { view: Some(v) });
                        }
                        return;
                    }
                    if let Some(fv) = self.focused {
                        let depth = self.nav_depths.get(&fv).copied().unwrap_or(0);
                        if depth > 0 {
                            out.push(PolicyDecision::Navigate {
                                action: NavigationAction::NavigateBack { focused: fv },
                            });
                        } else {
                            out.push(PolicyDecision::Navigate {
                                action: NavigationAction::ReturnHome,
                            });
                        }
                    } else {
                        out.push(PolicyDecision::Navigate {
                            action: NavigationAction::ReturnHome,
                        });
                    }
                }
                PolicyGlobalKey::BackLongPress => {
                    if !self.popups.is_empty() {
                        let root = self.popups[0].root;
                        self.dismiss_all_popups(out);
                        if let Some(v) = self.effective_focus(root) {
                            self.focused = Some(v);
                            out.push(PolicyDecision::SetFocus { view: Some(v) });
                        }
                    }
                    out.push(PolicyDecision::Navigate {
                        action: NavigationAction::ReturnHome,
                    });
                }
                PolicyGlobalKey::Switch | PolicyGlobalKey::System => {
                    if self.apps.len() <= 1 {
                        return;
                    }
                    self.dismiss_all_popups(out);
                    let cur_root = self.focused.and_then(|f| self.task_root(f));
                    let pos = cur_root
                        .and_then(|r| self.apps.iter().position(|&a| a == r))
                        .unwrap_or(self.apps.len() - 1);
                    let next_app = self.apps[(pos + 1) % self.apps.len()];
                    if let Some(eff) = self.effective_focus(next_app) {
                        self.bump_recency(eff);
                        self.set_focus_and_fg(Some(eff), true, out);
                    }
                }
                PolicyGlobalKey::RegionNext => {
                    self.handle(
                        PolicyEvent::SwitchRegion {
                            target: RegionTarget::Next,
                        },
                        out,
                    );
                }
                PolicyGlobalKey::RegionPrev => {
                    self.handle(
                        PolicyEvent::SwitchRegion {
                            target: RegionTarget::Prev,
                        },
                        out,
                    );
                }
                _ => {}
            },
            PolicyEvent::ViewDestroyed { view, .. } => {
                self.owners.remove(&view);
                self.popups.retain(|p| p.view != view);
                self.dialogs.retain(|d| d.view != view);
                self.apps.retain(|&v| v != view);
                self.shells.retain(|&v| v != view);
                self.shell_overlays.retain(|(v, _)| *v != view);
                self.recency.retain(|&v| v != view);
            }
            PolicyEvent::SessionClosed { session } => {
                let owned: Vec<PolicyViewId> = self
                    .owners
                    .iter()
                    .filter_map(|(&v, &s)| (s == session).then_some(v))
                    .collect();
                for v in &owned {
                    self.owners.remove(v);
                }
                self.popups.retain(|p| p.session != session);
                self.dialogs.retain(|d| d.session != session);
                self.apps.retain(|v| !owned.contains(v));
                self.shells.retain(|v| !owned.contains(v));
                self.shell_overlays.retain(|(v, _)| !owned.contains(v));
                self.recency.retain(|v| !owned.contains(v));
            }
            _ => {}
        }
    }
}

fn send_call_expect_ok_v2<P: WindowPolicy>(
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
        .expect("expected v2 reply frame");
    let (_, msg) =
        decode_with_interface(&reply_bytes, InterfaceId::Session, 2, Direction::Event).unwrap();
    match msg {
        Message::Event(Event::Welcome { .. }) => {}
        Message::Event(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }) => {}
        other => panic!("unexpected v2 reply: {other:?}"),
    }
}

fn send_call_expect_err_v2<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    conn: ConnId,
    object: ObjectId,
    req: Request,
    expected: CallError,
) {
    let frame = encode_req(object, req);
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &frame, None)
        .unwrap();
    runner.run_until_idle();
    let reply_bytes = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .expect("expected v2 error reply frame");
    let (_, msg) =
        decode_with_interface(&reply_bytes, InterfaceId::Session, 2, Direction::Event).unwrap();
    match msg {
        Message::Event(Event::Reply {
            status: ReplyStatus::Error(err),
            ..
        }) => assert_eq!(err, expected),
        other => panic!("expected CallError::{expected:?}, got {other:?}"),
    }
}

fn send_commit_v2<P: WindowPolicy>(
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
        Request::SurfaceCommitV2 {
            seq,
            buffer,
            damage,
            trace: 0,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn, &frame)
        .unwrap();
    runner.run_until_idle();
}

fn setup_v2_app_client<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    peer: PeerId,
    rgba: [u8; 4],
) -> ConnId {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    send_call_expect_ok_v2(
        runner,
        conn,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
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
    send_call_expect_ok_v2(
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
    send_call_expect_ok_v2(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
            surface: oid(4),
        },
        None,
    );
    let pixels = solid_rgba(V2_WIDTH, V2_HEIGHT, rgba);
    send_call_expect_ok_v2(
        runner,
        conn,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            width: V2_WIDTH,
            height: V2_HEIGHT,
            stride: V2_WIDTH * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&pixels),
    );
    send_commit_v2(runner, conn, oid(4), oid(6), 1, V2_WIDTH, V2_HEIGHT);
    conn
}

fn drain_popup_dismissed_ids<P: WindowPolicy>(
    runner: &mut ServerRunner<P>,
    conn: ConnId,
) -> Vec<u32> {
    let mut ids = Vec::new();
    while let Some(bytes) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((obj, Message::Event(Event::PopupDismissed))) =
            decode_with_interface(&bytes, InterfaceId::Popup, 1, Direction::Event)
        {
            ids.push(obj.get());
        }
    }
    ids
}

#[derive(Debug, PartialEq, Eq)]
struct V2ScenarioSummary {
    policy_rejections: u64,
    scene_split: Vec<(u64, Layer, Rect)>,
    scene_popups: Vec<(u64, Layer, Rect)>,
    scene_repositioned: Vec<(u64, Layer, Rect)>,
    scene_modals: Vec<(u64, Layer, Rect)>,
    focus_checkpoints: Vec<Option<u64>>,
    dismissed_popups: Vec<u32>,
    nav_actions: Vec<NavigationAction>,
    digests: Vec<PixelDigest>,
}

fn snapshot_scene<P: WindowPolicy>(runner: &ServerRunner<P>) -> Vec<(u64, Layer, Rect)> {
    runner
        .server_loop()
        .core()
        .scene()
        .scene(OutputKey::new(0))
        .map(|placed| (placed.view.get(), placed.layer, placed.rect))
        .collect()
}

fn run_v2_desktop_scenario<P: WindowPolicy>(policy: P) -> V2ScenarioSummary {
    let mut cfg = ServerLoopConfig::default()
        .with_protocol_v2()
        .with_trusted_bar_height(V2_TRUSTED_H);
    cfg.base_config.output_width = V2_WIDTH;
    cfg.base_config.output_height = V2_HEIGHT;

    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None)
        .with_peer(PeerId(3), SessionRole::SHELL, None);

    let host = HeadlessServerHost::with_display_config(
        DisplayDeviceConfig::new(V2_WIDTH, V2_HEIGHT),
        DEFAULT_STOP_KEY,
    );
    let mut runner = ServerRunner::new(cfg, pt, policy, host).unwrap();

    let mut focus_checkpoints = Vec::new();
    let mut digests = Vec::new();
    let mut dismissed_popups = Vec::new();
    let mut nav_actions = Vec::new();

    // 1. Two v2 app clients (v1 red, v2 blue) + privileged shell (status bar + overlay).
    let app1 = setup_v2_app_client(&mut runner, PeerId(1), [210, 40, 40, 255]);
    let app2 = setup_v2_app_client(&mut runner, PeerId(2), [40, 90, 210, 255]);

    let shell = runner.host_mut().transport_mut().connect_client(PeerId(3));
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        None,
    );
    let bar_px = solid_rgba(V2_WIDTH, STATUS_BAR_H, [30, 170, 70, 255]);
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            width: V2_WIDTH,
            height: STATUS_BAR_H,
            stride: V2_WIDTH * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&bar_px),
    );
    send_commit_v2(
        &mut runner,
        shell,
        oid(3),
        oid(5),
        1,
        V2_WIDTH,
        STATUS_BAR_H,
    );

    // Shell overlay via ShellSurface v2 (initially transparent except small corner badge).
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 1,
            new_id: oid(6),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 1,
            new_id: oid(7),
            version: 2,
            surface: oid(6),
            role: ShellSurfaceRole::Overlay,
        }),
        None,
    );
    let ov_px = solid_rgba(16, 16, [120, 120, 0, 128]);
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 1,
            new_id: oid(8),
            version: 1,
            width: 16,
            height: 16,
            stride: 64,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&ov_px),
    );
    send_commit_v2(&mut runner, shell, oid(6), oid(8), 1, 16, 16);

    // 2. Page layout horizontal 1:1 split [v1, v2] + RegionNext / RegionPrev focus switching.
    let split = PageLayoutSpec::new(
        PageSplit::Horizontal {
            left_weight: 1,
            right_weight: 1,
        },
        [Some(PolicyViewId(1)), Some(PolicyViewId(2)), None, None],
    );
    assert!(
        runner
            .server_loop_mut()
            .core_mut()
            .set_page_layout(Some(split))
            .is_ok()
    );
    runner.run_until_idle();
    let scene_split = snapshot_scene(&runner);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(runner.pixel_digest(0, OutputId(0)).expect("split digest"));

    runner
        .server_loop_mut()
        .core_mut()
        .switch_region(RegionTarget::Next);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    runner
        .server_loop_mut()
        .core_mut()
        .switch_region(RegionTarget::Prev);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));

    // Clear page layout and activate app1 (v1).
    assert!(
        runner
            .server_loop_mut()
            .core_mut()
            .set_page_layout(None)
            .is_ok()
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::ActivateView {
            queued_before: 2,
            view_id: 1,
        }),
        None,
    );
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    runner
        .server_loop_mut()
        .core_mut()
        .set_navigation_depth(1, 1);

    // 3. 2-level nested Popup on app1 + Popup.Reposition.
    // app1 has queued_before = 1 (from initial commit).
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 1,
            new_id: oid(10),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 1,
            new_id: oid(11),
            version: 1,
            surface: oid(10),
            parent: oid(4),
            anchor_x: 20,
            anchor_y: 20,
            anchor_width: 40,
            anchor_height: 16,
            width: 80,
            height: 48,
        },
        None,
    );
    let p1_px = solid_rgba(80, 48, [180, 180, 30, 220]);
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 1,
            new_id: oid(12),
            version: 1,
            width: 80,
            height: 48,
            stride: 80 * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&p1_px),
    );
    send_commit_v2(&mut runner, app1, oid(10), oid(12), 1, 80, 48);

    // Child popup p2 anchored on p1's surface (oid 10).
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 2,
            new_id: oid(13),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 2,
            new_id: oid(14),
            version: 1,
            surface: oid(13),
            parent: oid(10),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 24,
            anchor_height: 12,
            width: 60,
            height: 36,
        },
        None,
    );
    let p2_px = solid_rgba(60, 36, [30, 200, 200, 230]);
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 2,
            new_id: oid(15),
            version: 1,
            width: 60,
            height: 36,
            stride: 60 * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&p2_px),
    );
    send_commit_v2(&mut runner, app1, oid(13), oid(15), 1, 60, 36);
    let scene_popups = snapshot_scene(&runner);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(runner.pixel_digest(0, OutputId(0)).expect("popups digest"));

    // Reposition parent popup p1 -> both p1 and child p2 shift cleanly.
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        oid(11),
        Request::PopupReposition {
            queued_before: 3,
            anchor_x: 60,
            anchor_y: 30,
            anchor_width: 40,
            anchor_height: 16,
            width: 80,
            height: 48,
        },
        None,
    );
    let scene_repositioned = snapshot_scene(&runner);
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("repositioned popups digest"),
    );

    // 4. Short-press Back cascade: dismiss p2 -> dismiss p1 -> NavigateBack -> ReturnHome.
    const BACK_KEY: HidUsage = HidUsage::new(0x07, 0x29);
    for step in 0..3_u64 {
        runner
            .server_loop_mut()
            .core_mut()
            .trigger_policy_global_key(
                BACK_KEY,
                PolicyGlobalKey::Back,
                MonoTime::from_nanos(10_000_000 + step * 1_000_000),
            );
        runner.run_until_idle();
        focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    }
    runner
        .server_loop_mut()
        .core_mut()
        .set_navigation_depth(1, 0);
    runner
        .server_loop_mut()
        .core_mut()
        .trigger_policy_global_key(
            BACK_KEY,
            PolicyGlobalKey::Back,
            MonoTime::from_nanos(20_000_000),
        );
    runner.run_until_idle();
    dismissed_popups.extend(drain_popup_dismissed_ids(&mut runner, app1));
    nav_actions.extend(
        runner
            .server_loop_mut()
            .core_mut()
            .drain_navigation_actions(),
    );

    // 5. Long-press Back with open popup p3 dismisses popup AND emits ReturnHome.
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 3,
            new_id: oid(16),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 3,
            new_id: oid(17),
            version: 1,
            surface: oid(16),
            parent: oid(4),
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 20,
            anchor_height: 10,
            width: 50,
            height: 30,
        },
        None,
    );
    runner
        .server_loop_mut()
        .core_mut()
        .trigger_policy_global_key(
            BACK_KEY,
            PolicyGlobalKey::BackLongPress,
            MonoTime::from_nanos(30_000_000),
        );
    runner.run_until_idle();
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    dismissed_popups.extend(drain_popup_dismissed_ids(&mut runner, app1));
    nav_actions.extend(
        runner
            .server_loop_mut()
            .core_mut()
            .drain_navigation_actions(),
    );

    // 6. Task-modal dialog stack at limit (2 accepted, 3rd rejected with QuotaExceeded)
    //    + Switch away to app2 and back to app1's topmost modal d2.
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 3,
            new_id: oid(20),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 3,
            new_id: oid(21),
            version: 2,
            surface: oid(20),
            parent: oid(5).get(),
            modal: true,
        },
        None,
    );
    let d1_px = solid_rgba(160, 120, [190, 90, 210, 255]);
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 3,
            new_id: oid(22),
            version: 1,
            width: 160,
            height: 120,
            stride: 160 * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&d1_px),
    );
    send_commit_v2(&mut runner, app1, oid(20), oid(22), 1, 160, 120);

    // 2nd nested modal dialog d2 (parented to d1 = oid(21)).
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 4,
            new_id: oid(23),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 4,
            new_id: oid(24),
            version: 2,
            surface: oid(23),
            parent: oid(21).get(),
            modal: true,
        },
        None,
    );
    let d2_px = solid_rgba(120, 90, [240, 200, 40, 255]);
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 4,
            new_id: oid(25),
            version: 1,
            width: 120,
            height: 90,
            stride: 120 * 4,
            format: PixelFormat::Rgba8Premul,
        },
        Some(&d2_px),
    );
    send_commit_v2(&mut runner, app1, oid(23), oid(25), 1, 120, 90);

    // 3rd nested modal dialog exceeds MAX_MODAL_DEPTH (2) -> QuotaExceeded, stack intact.
    send_call_expect_ok_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 5,
            new_id: oid(26),
            version: 2,
        },
        None,
    );
    send_call_expect_err_v2(
        &mut runner,
        app1,
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 5,
            new_id: oid(27),
            version: 2,
            surface: oid(26),
            parent: oid(24).get(),
            modal: true,
        },
        CallError::QuotaExceeded,
    );
    let scene_modals = snapshot_scene(&runner);
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(runner.pixel_digest(0, OutputId(0)).expect("modals digest"));

    // Global Switch moves to app2 (v2), then back to app1's topmost modal d2 (not blocked v1).
    runner
        .server_loop_mut()
        .core_mut()
        .trigger_policy_global_key(
            SWITCH_KEY,
            PolicyGlobalKey::Switch,
            MonoTime::from_nanos(40_000_000),
        );
    runner.run_until_idle();
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("switch to app2 digest"),
    );

    runner
        .server_loop_mut()
        .core_mut()
        .trigger_policy_global_key(
            SWITCH_KEY,
            PolicyGlobalKey::Switch,
            MonoTime::from_nanos(50_000_000),
        );
    runner.run_until_idle();
    focus_checkpoints.push(runner.server_loop().core().focus_holder().map(|v| v.get()));
    digests.push(
        runner
            .pixel_digest(0, OutputId(0))
            .expect("switch back to modal digest"),
    );

    let _ = app2;
    V2ScenarioSummary {
        policy_rejections: runner.server_loop().core().policy_rejections(),
        scene_split,
        scene_popups,
        scene_repositioned,
        scene_modals,
        focus_checkpoints,
        dismissed_popups,
        nav_actions,
        digests,
    }
}

#[test]
fn stand_in_window_policy_matches_fullscreen_policy_for_popups_dialogs_back_modals_and_page_slots()
{
    let builtin = run_v2_desktop_scenario(
        FullscreenPolicy::new(V2_WIDTH, V2_HEIGHT).with_trusted_reserved_height(V2_TRUSTED_H),
    );
    let standin =
        run_v2_desktop_scenario(StandInDesktopPolicy::new(V2_WIDTH, V2_HEIGHT, V2_TRUSTED_H));

    assert_eq!(builtin.policy_rejections, 0);
    assert_eq!(standin.policy_rejections, 0);

    // Verify popup dismissals occurred in strict deepest-first order (p2=14, p1=11, p3=17).
    assert_eq!(builtin.dismissed_popups, vec![14, 11, 17]);
    // Verify navigation actions: NavigateBack(v1) -> ReturnHome -> ReturnHome (long press).
    assert_eq!(
        builtin.nav_actions,
        vec![
            NavigationAction::NavigateBack {
                focused: PolicyViewId(1),
            },
            NavigationAction::ReturnHome,
            NavigationAction::ReturnHome,
        ]
    );
    // Hand-computed exact geometry assertions (independent of shared layout helpers):
    // Trusted bar occupies y=0..16, StatusBar occupies y=16..40, app bounds = (0, 40, 320, 200).
    assert_eq!(
        builtin.scene_split,
        vec![
            (1, Layer::Application, Rect::new(0, 40, 160, 200)),
            (2, Layer::Application, Rect::new(160, 40, 160, 200)),
            (3, Layer::Shell, Rect::new(0, 16, 320, 24)),
            (4, Layer::Overlay, Rect::new(0, 40, 320, 200)),
        ]
    );
    // p1 anchored at (20,20,40,16) relative to app1 (0,40) -> below anchor at (20, 40+20+16=76, 80, 48).
    // p2 submenu anchored at (10,10,24,12) relative to p1 (20,76) -> right of p1 at (20+80=100, 76+10=86, 60, 36).
    assert_eq!(
        builtin.scene_popups,
        vec![
            (2, Layer::Application, Rect::new(0, 40, 320, 200)),
            (1, Layer::Application, Rect::new(0, 40, 320, 200)),
            (3, Layer::Shell, Rect::new(0, 16, 320, 24)),
            (5, Layer::Overlay, Rect::new(20, 76, 80, 48)),
            (6, Layer::Overlay, Rect::new(100, 86, 60, 36)),
            (4, Layer::Overlay, Rect::new(0, 40, 320, 200)),
        ]
    );
    // Repositioned p1 anchored at (60,30,40,16) relative to app1 (0,40) -> (60, 86, 80, 48), child p2 -> (140, 96, 60, 36).
    assert_eq!(
        builtin.scene_repositioned,
        vec![
            (2, Layer::Application, Rect::new(0, 40, 320, 200)),
            (1, Layer::Application, Rect::new(0, 40, 320, 200)),
            (3, Layer::Shell, Rect::new(0, 16, 320, 24)),
            (5, Layer::Overlay, Rect::new(60, 86, 80, 48)),
            (6, Layer::Overlay, Rect::new(140, 96, 60, 36)),
            (4, Layer::Overlay, Rect::new(0, 40, 320, 200)),
        ]
    );
    // Default dialog size = centered 3/4 x 3/5 of app bounds (320x200) -> 240x120 at (40, 80).
    assert_eq!(
        builtin.scene_modals,
        vec![
            (2, Layer::Application, Rect::new(0, 40, 320, 200)),
            (1, Layer::Application, Rect::new(0, 40, 320, 200)),
            (8, Layer::Application, Rect::new(40, 80, 240, 120)),
            (9, Layer::Application, Rect::new(40, 80, 240, 120)),
            (3, Layer::Shell, Rect::new(0, 16, 320, 24)),
            (4, Layer::Overlay, Rect::new(0, 40, 320, 200)),
        ]
    );

    // Verify popup reposition actually moved both popups in scene coordinates and pixels.
    assert_ne!(builtin.scene_popups, builtin.scene_repositioned);
    assert_eq!(builtin.digests.len(), 6);
    assert_ne!(builtin.digests[1].sha256(), builtin.digests[2].sha256());
    // Verify switching away to app2 and back to app1's topmost modal updates focus and pixels.
    let len = builtin.focus_checkpoints.len();
    assert_eq!(builtin.focus_checkpoints[len - 3], Some(9));
    assert_eq!(builtin.focus_checkpoints[len - 2], Some(2));
    assert_eq!(builtin.focus_checkpoints[len - 1], Some(9));
    assert_ne!(builtin.digests[3].sha256(), builtin.digests[4].sha256());
    assert_ne!(builtin.digests[4].sha256(), builtin.digests[5].sha256());

    // Stand-in policy matches built-in FullscreenPolicy across every scene, focus, nav, and pixel output.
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
            "v2 checkpoint {idx} PixelDigest mismatch between FullscreenPolicy and StandInDesktopPolicy"
        );
    }
}

/// Rogue policy that places the initial application view legitimately, and then
/// emits ONE isolated illegal decision on each subsequent `GlobalKey::Switch`
/// step with zero compensating legitimate decisions in the same batch.
struct OverprivilegedPolicy {
    app_view: Option<PolicyViewId>,
    hidden_overlay_view: PolicyViewId,
    background_shell_view: PolicyViewId,
    shell_session: PolicySessionId,
    step: usize,
}

impl OverprivilegedPolicy {
    fn new(
        hidden_overlay_view: PolicyViewId,
        background_shell_view: PolicyViewId,
        shell_session: PolicySessionId,
    ) -> Self {
        Self {
            app_view: None,
            hidden_overlay_view,
            background_shell_view,
            shell_session,
            step: 0,
        }
    }
}

impl WindowPolicy for OverprivilegedPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::ViewCreated {
                session,
                view,
                role: PolicyRole::Application,
            } => {
                self.app_view = Some(view);
                out.push(PolicyDecision::Place {
                    view,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, V2_TRUSTED_H, V2_WIDTH, V2_HEIGHT - V2_TRUSTED_H),
                });
                out.push(PolicyDecision::SetFocus { view: Some(view) });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
            }
            PolicyEvent::ShellOverlayCreated { view, .. } => {
                out.push(PolicyDecision::Place {
                    view,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Overlay,
                    rect: PolicyRect::new(0, V2_TRUSTED_H, V2_WIDTH, V2_HEIGHT - V2_TRUSTED_H),
                });
            }
            PolicyEvent::GlobalKey {
                kind: PolicyGlobalKey::Switch,
                ..
            } => {
                let Some(view) = self.app_view else {
                    return;
                };
                self.step += 1;
                match self.step {
                    // 1. Forbidden Trusted layer placement.
                    1 => out.push(PolicyDecision::Place {
                        view,
                        output: PolicyOutputId(0),
                        layer: PolicyLayer::Trusted,
                        rect: PolicyRect::new(0, 0, V2_WIDTH, V2_TRUSTED_H),
                    }),
                    // 2. Application placement overlapping the reserved trusted strip.
                    2 => out.push(PolicyDecision::Place {
                        view,
                        output: PolicyOutputId(0),
                        layer: PolicyLayer::Application,
                        rect: PolicyRect::new(0, 0, V2_WIDTH, 40),
                    }),
                    // 3. Non-popup Application view placed into Overlay layer.
                    3 => out.push(PolicyDecision::Place {
                        view,
                        output: PolicyOutputId(0),
                        layer: PolicyLayer::Overlay,
                        rect: PolicyRect::new(0, V2_TRUSTED_H, 100, 80),
                    }),
                    // 4. Focus transfer to a nonexistent view ID.
                    4 => out.push(PolicyDecision::SetFocus {
                        view: Some(PolicyViewId(9999)),
                    }),
                    // 5. Focus transfer to a hidden shell Overlay view.
                    5 => out.push(PolicyDecision::SetFocus {
                        view: Some(self.hidden_overlay_view),
                    }),
                    // 6. Focus transfer to a Background-layer shell surface.
                    6 => out.push(PolicyDecision::SetFocus {
                        view: Some(self.background_shell_view),
                    }),
                    // 7. Dismiss decision targeting a non-popup live AppView.
                    7 => out.push(PolicyDecision::Dismiss { view }),
                    // 8. SetForeground targeting a shell-only session.
                    8 => out.push(PolicyDecision::SetForeground {
                        session: Some(self.shell_session),
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[test]
fn overprivileged_stand_in_policy_rejected_by_trusted_cores_without_state_corruption() {
    let mut cfg = ServerLoopConfig::default()
        .with_protocol_v2()
        .with_trusted_bar_height(V2_TRUSTED_H);
    cfg.base_config.output_width = V2_WIDTH;
    cfg.base_config.output_height = V2_HEIGHT;

    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::SHELL, None);
    let host = HeadlessServerHost::with_display_config(
        DisplayDeviceConfig::new(V2_WIDTH, V2_HEIGHT),
        DEFAULT_STOP_KEY,
    );
    // app1 -> session 1, view 1; shell -> session 2, hidden Overlay view 2, Background view 3.
    let policy = OverprivilegedPolicy::new(PolicyViewId(2), PolicyViewId(3), PolicySessionId(2));
    let mut runner = ServerRunner::new(cfg, pt, policy, host).unwrap();
    runner.run_until_idle();

    // 1. Legitimately establish app1 (vivid magenta below trusted bar) and shell surfaces
    //    (hidden Overlay v2 + Background v3), committing a baseline frame BEFORE any rogue step.
    let app1 = setup_v2_app_client(&mut runner, PeerId(1), [255, 0, 255, 255]);
    let _ = drain_keyboard_keys(&mut runner, app1, oid(3));

    let shell = runner.host_mut().transport_mut().connect_client(PeerId(2));
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            new_id: oid(2),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::Overlay,
        }),
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: false,
        }),
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
        },
        None,
    );
    send_call_expect_ok_v2(
        &mut runner,
        shell,
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
            surface: oid(5),
            role: ShellSurfaceRole::Background,
        }),
        None,
    );
    runner.run_until_idle();

    assert_eq!(runner.server_loop().core().policy_rejections(), 0);
    let scene_before = snapshot_scene(&runner);
    let focus_before = runner.server_loop().core().focus_holder();
    let fg_before = runner.server_loop().core().focus().foreground();
    let strip_before = runner
        .strip_pixel_digest(0, OutputId(0), V2_TRUSTED_H)
        .expect("baseline trusted strip digest");
    let full_before = runner
        .pixel_digest(0, OutputId(0))
        .expect("baseline full-screen digest");
    assert_eq!(focus_before, Some(kosmo_focus::ViewKey::new(1)));
    assert_eq!(fg_before, Some(kosmo_focus::SessionKey::new(1)));

    // 2. Emit each of the 8 illegal decisions ONE AT A TIME with zero compensating valid
    //    decisions, asserting after EVERY step that rejections incremented by 1 while scene,
    //    focus, foreground, trusted-strip pixels, and full-screen pixels remained bit-identical.
    for step in 1..=8_u64 {
        runner
            .server_loop_mut()
            .core_mut()
            .trigger_policy_global_key(
                SWITCH_KEY,
                PolicyGlobalKey::Switch,
                MonoTime::from_nanos(10_000_000 * step),
            );
        runner.run_until_idle();

        assert_eq!(
            runner.server_loop().core().policy_rejections(),
            step,
            "step {step}: expected isolated rejection increment"
        );
        assert_eq!(
            snapshot_scene(&runner),
            scene_before,
            "step {step}: scene mutated by rejected decision"
        );
        assert_eq!(
            runner.server_loop().core().focus_holder(),
            focus_before,
            "step {step}: focus mutated by rejected decision"
        );
        assert_eq!(
            runner.server_loop().core().focus().foreground(),
            fg_before,
            "step {step}: foreground mutated by rejected decision"
        );
        assert_eq!(
            runner
                .strip_pixel_digest(0, OutputId(0), V2_TRUSTED_H)
                .expect("post-step trusted strip digest")
                .sha256(),
            strip_before.sha256(),
            "step {step}: trusted strip pixels altered"
        );
        assert_eq!(
            runner
                .pixel_digest(0, OutputId(0))
                .expect("post-step full-screen digest")
                .sha256(),
            full_before.sha256(),
            "step {step}: full-screen pixels altered"
        );
    }

    // Keyboard input still routes exclusively to app1 after all 8 isolated rogue attempts.
    inject_key_tap(&mut runner, KEY_A, 100_000_000);
    assert_eq!(
        drain_keyboard_keys(&mut runner, app1, oid(3)),
        vec![(KEY_A, KeyAction::Press), (KEY_A, KeyAction::Release)]
    );
}
