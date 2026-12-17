//! Deterministic `320x96` `Rgba8Premul` scenes for the `kosmo-server` trusted
//! presentation golden suite.

use kosmo_indicator::PolicyUpdate;
use kosmo_proto::{
    DamageRectList, Event, InterfaceId, ObjectId, PROTOCOL_MAJOR, RawDamageRect, ReplyStatus,
    Request, SessionRole, ShellLayer, ShellRequest, ShellSurfaceRole,
};
use kosmo_scene::{
    Input as SceneInput, Layer, Outcome as SceneOutcome, OutputKey, Rect,
    Rejection as SceneRejection, ViewKey,
};
use kosmo_server::{
    DEFAULT_CHECK_KEY, DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS, DEFAULT_TRUSTED_BAR_HEIGHT, PeerId,
};
use kosmo_types::{BufferDesc, KeyState, MonoTime, PixelFormat};

use super::Checked;
use super::harness::{
    connect_app, connect_shell, decode_evt, encode_req_v2, make_server, make_server_v2, oid,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 96;
const BAR_H: u32 = DEFAULT_TRUSTED_BAR_HEIGHT;

/// Named golden scene rendered through the full `ServerLoop` pipeline.
pub struct Scene {
    pub name: &'static str,
    render_fn: fn() -> Checked<(BufferDesc, Vec<u8>)>,
}

impl Scene {
    pub fn render(&self) -> Checked<(BufferDesc, Vec<u8>)> {
        (self.render_fn)()
    }
}

pub fn all() -> Vec<Scene> {
    vec![
        Scene {
            name: "tp-app-forged-reserved-clipped",
            render_fn: render_app_forged_reserved_clipped,
        },
        Scene {
            name: "tp-policy-unknown-fail-closed",
            render_fn: render_policy_unknown_fail_closed,
        },
        Scene {
            name: "tp-policy-restricted-shortcode",
            render_fn: render_policy_restricted_shortcode,
        },
        Scene {
            name: "tp-shell-unresponsive-degraded",
            render_fn: render_shell_unresponsive_degraded,
        },
        Scene {
            name: "tp-check-key-foreground-reveal",
            render_fn: render_check_key_foreground_reveal,
        },
        Scene {
            name: "tp-capture-active-and-masked",
            render_fn: render_capture_active_and_masked,
        },
        Scene {
            name: "server-alpha-popup-over-app",
            render_fn: render_alpha_popup_over_app,
        },
        Scene {
            name: "server-alpha-dialog-and-shell-overlay",
            render_fn: render_alpha_dialog_and_shell_overlay,
        },
        Scene {
            name: "server-alpha-shell-overlay-clipped-below-trusted",
            render_fn: render_alpha_shell_overlay_clipped_below_trusted,
        },
    ]
}

fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba.repeat((w * h) as usize)
}

/// Adversarial app attempts overlapping reserved placement and commits an
/// oversized `320x96` buffer; `ViewTree` rejects the overlapping placement with
/// `IntersectsReservedArea`, the view's committed buffer is clipped to its
/// assigned `(0, 24, 320, 72)` viewport (discarding the bottom 24 rows), and
/// final-frame trusted presentation draws `StatusNormal` in `(0, 0, 320, 24)`.
/// (Direct out-of-bounds trusted-command clipping is covered by unit tests in
/// `display/server/src/trusted_presentation.rs`.)
fn render_app_forged_reserved_clipped() -> Checked<(BufferDesc, Vec<u8>)> {
    let peer = PeerId(1);
    let (mut server, mut host) =
        make_server(WIDTH, HEIGHT, BAR_H, &[(peer, SessionRole::APPLICATION)]);
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .map_err(|e| format!("update_policy failed: {e:?}"))?;

    // Oversized adversarial buffer: top 24 rows try to mimic a fake bright bar;
    // remaining rows hold a distinct application pattern.
    let mut forged = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        let px = if y < BAR_H {
            [0xE0, 0x20, 0xD0, 0xFF]
        } else {
            [0x28, 0x52, 0x7A, 0xFF]
        };
        for _ in 0..WIDTH {
            forged.extend_from_slice(&px);
        }
    }
    let _conn = connect_app(&mut server, &mut host, peer, WIDTH, HEIGHT, forged);

    // Confirm ViewTree rejects any attempt to place the app view overlapping (0, 0, 320, 24).
    let mut scene_clone = server.core().scene().clone();
    let res = scene_clone.step(SceneInput::Place {
        view: ViewKey::new(1),
        output: OutputKey::new(0),
        layer: Layer::Application,
        rect: Rect::new(0, 0, WIDTH, HEIGHT),
    });
    if !matches!(
        res,
        SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
    ) {
        return Err(format!(
            "expected IntersectsReservedArea rejection, got {res:?}"
        ));
    }

    server.run_until_idle(&mut host, 256);
    Ok(host.committed_pixels())
}

/// Policy transitions from `Normal` to `PolicyDisconnected`, forcing
/// fail-closed `PolicyState::Unknown` and rendering `StatusUnknown`.
fn render_policy_unknown_fail_closed() -> Checked<(BufferDesc, Vec<u8>)> {
    let peer = PeerId(1);
    let (mut server, mut host) =
        make_server(WIDTH, HEIGHT, BAR_H, &[(peer, SessionRole::APPLICATION)]);
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .map_err(|e| format!("update_policy failed: {e:?}"))?;
    let _conn = connect_app(
        &mut server,
        &mut host,
        peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x20, 0x38, 0x58, 0xFF]),
    );
    let _ = server.core_mut().disconnect_policy();
    server.run_until_idle(&mut host, 256);
    Ok(host.committed_pixels())
}

/// `PolicyState::Restricted { short_code: "7F3A", elapsed_s: 42 }` renders the
/// `StatusRestricted` top banner plus pure-MIT custom glyphs `7F3A` and `00:42`.
fn render_policy_restricted_shortcode() -> Checked<(BufferDesc, Vec<u8>)> {
    let peer = PeerId(1);
    let (mut server, mut host) =
        make_server(WIDTH, HEIGHT, BAR_H, &[(peer, SessionRole::APPLICATION)]);
    let _conn = connect_app(
        &mut server,
        &mut host,
        peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x24, 0x30, 0x3C, 0xFF]),
    );
    server
        .core_mut()
        .update_policy(PolicyUpdate::Restricted {
            short_code: b"7F3A".to_vec(),
            elapsed_s: 42,
        })
        .map_err(|e| format!("restricted policy update failed: {e:?}"))?;
    server.run_until_idle(&mut host, 256);
    Ok(host.committed_pixels())
}

/// Unresponsive shell triggers `ShellHealth::Unresponsive`: reserved strip
/// draws `DegradedStop` + `DegradedSwitch` (0 writes outside reserved rect)
/// while the compositor dims `Layer::Shell` (`RGB >> 1`, preserving alpha).
fn render_shell_unresponsive_degraded() -> Checked<(BufferDesc, Vec<u8>)> {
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
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .map_err(|e| format!("update_policy failed: {e:?}"))?;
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

    let ping_time = host.now;
    let ping = server
        .ping_peer(shell_peer, ping_time, true, &mut host)
        .ok_or("ping_peer returned None")?;
    if !ping.0 {
        return Err("expected shell ping to be enqueued".to_string());
    }
    host.set_now(MonoTime::from_nanos(
        ping_time.as_nanos() + DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS,
    ));
    server.run_until_idle(&mut host, 256);
    Ok(host.committed_pixels())
}

/// Holding the server-reserved verification key (`F11`) reveals the foreground
/// application's server-trusted identity (`fg-owner-prefix` + low 6 uppercase
/// hexadecimal digits `0A7E12`) in the right slot of the reserved bar.
fn render_check_key_foreground_reveal() -> Checked<(BufferDesc, Vec<u8>)> {
    let app_peer = PeerId(0x000A_7E12);
    let (mut server, mut host) = make_server(
        WIDTH,
        HEIGHT,
        BAR_H,
        &[(app_peer, SessionRole::APPLICATION)],
    );
    server
        .core_mut()
        .update_policy(PolicyUpdate::Normal)
        .map_err(|e| format!("update_policy failed: {e:?}"))?;
    let _app = connect_app(
        &mut server,
        &mut host,
        app_peer,
        WIDTH,
        HEIGHT - BAR_H,
        solid(WIDTH, HEIGHT - BAR_H, [0x22, 0x42, 0x52, 0xFF]),
    );

    let press_time = MonoTime::from_nanos(host.now.as_nanos() + 10_000_000);
    host.set_now(press_time);
    host.inject_key(DEFAULT_CHECK_KEY, KeyState::Press, press_time);
    server.run_until_idle(&mut host, 256);
    Ok(host.committed_pixels())
}

/// Authorized screen capture with a sensitive uncapturable application surface:
/// the reserved bar `(0, 0, 320, 24)` renders `StatusNormal` + `CaptureActive`,
/// the capturable shell bar `(0, 24, 320, 24)` keeps its real pixels, and the
/// uncapturable application surface `(0, 48, 320, 48)` is uniformly overwritten
/// with the substitute color `[0x30, 0x38, 0x44, 0xFF]`.
fn render_capture_active_and_masked() -> Checked<(BufferDesc, Vec<u8>)> {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let shell_color = [0x40_u8, 0x60, 0x80, 0xFF];
    let app_color = [0xE0_u8, 0x30, 0x90, 0xFF];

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
        .map_err(|e| format!("update_policy failed: {e:?}"))?;
    let _shell = connect_shell(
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

    #[cfg(feature = "test-capture")]
    {
        use super::harness::oid;
        use kosmo_capture::{CaptureScope, CaptureTarget};

        let app_sess = server
            .core()
            .session_by_peer(app_peer)
            .ok_or("missing app session")?
            .id();
        let shell_sess = server
            .core()
            .session_by_peer(shell_peer)
            .ok_or("missing shell session")?
            .id();
        let t0 = MonoTime::from_nanos(10_000_000);
        let exp = MonoTime::from_nanos(100_000_000);
        host.set_now(t0);
        server
            .core_mut()
            .grant_capture_role(shell_sess, CaptureScope::AllOutputs, exp, t0)
            .map_err(|e| format!("grant_capture_role failed: {e:?}"))?;
        server
            .core_mut()
            .set_surface_uncapturable(app_sess, oid(4), true)
            .map_err(|e| format!("set_surface_uncapturable failed: {e:?}"))?;
        let cap_id = server
            .core_mut()
            .start_capture(shell_sess, CaptureTarget::AllOutputs, t0)
            .map_err(|e| format!("start_capture failed: {e:?}"))?;
        server.run_until_idle(&mut host, 256);
        server
            .read_back_capture(shell_sess, cap_id, 0, t0)
            .map_err(|e| format!("read_back_capture failed: {e:?}"))
    }

    #[cfg(not(feature = "test-capture"))]
    {
        use kosmo_capture::{
            BuildProfile, CaptureAuth, CaptureScope, CaptureTarget, Input as CaptureInput, Limits,
            SessionKey as CaptureSessionKey, SurfaceKey as CaptureSurfaceKey,
        };
        use kosmo_compositor::FrameBuffer;
        use kosmo_indicator::{Input as IndicatorInput, OutputKey as IndicatorOutputKey};

        const SUBSTITUTE_RGBA: [u8; 4] = [0x30, 0x38, 0x44, 0xFF];

        server.run_until_idle(&mut host, 256);
        let (desc, pixels) = host.committed_pixels();
        let mut fb = FrameBuffer::new_opaque_black(desc.width(), desc.height())
            .map_err(|e| format!("FrameBuffer::new failed: {e:?}"))?;
        fb.bytes_mut().copy_from_slice(&pixels);

        let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT)
            .map_err(|e| format!("CaptureAuth::new failed: {e:?}"))?;
        let t0 = MonoTime::from_nanos(10_000_000);
        let exp = MonoTime::from_nanos(100_000_000);
        let shell_key = CaptureSessionKey::new(1);
        let app_surf = CaptureSurfaceKey::new(2);
        let _ = auth.step(CaptureInput::SetUncapturable {
            surface: app_surf,
            uncapturable: true,
        });
        let _ = auth.step(CaptureInput::GrantRole {
            session: shell_key,
            scope: CaptureScope::AllOutputs,
            expires_at: exp,
            now: t0,
        });
        let _ = auth.step(CaptureInput::StartCapture {
            session: shell_key,
            target: CaptureTarget::AllOutputs,
            now: t0,
        });

        let mut indicator = server.core().indicator().clone();
        let _ = indicator.step(IndicatorInput::CaptureActiveChanged(auth.capture_active()));
        let plan = indicator
            .draw_plan_for(IndicatorOutputKey::new(0))
            .ok_or("missing indicator draw plan")?;
        let _ = server
            .core()
            .trusted_presentation()
            .render_output(&plan, &mut fb);

        let mut out = fb.bytes().to_vec();
        let stride = desc.stride() as usize;
        for y in (BAR_H * 2)..HEIGHT {
            for x in 0..WIDTH {
                let off = (y as usize) * stride + (x as usize) * 4;
                out[off..off + 4].copy_from_slice(&SUBSTITUTE_RGBA);
            }
        }
        Ok((desc, out))
    }
}

fn striped_app_bg(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let px = if (40..120).contains(&x) {
                [0xD0, 0xA0, 0x30, 0xFF]
            } else if y % 16 < 8 {
                [0x20, 0x38, 0x58, 0xFF]
            } else {
                [0x18, 0x2C, 0x48, 0xFF]
            };
            out.extend_from_slice(&px);
        }
    }
    out
}

fn bordered_premul(w: u32, h: u32, fill: [u8; 4], border: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let is_edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            out.extend_from_slice(if is_edge { &border } else { &fill });
        }
    }
    out
}

fn full_damage(w: u32, h: u32) -> DamageRectList {
    let mut damage = DamageRectList::new();
    let _ = damage.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    });
    damage
}

fn assert_all_replies_ok(replies: &[Vec<u8>], skip_welcome: usize) -> Checked {
    for r in replies.iter().skip(skip_welcome) {
        let ev = decode_evt(r, InterfaceId::Session);
        if !matches!(
            ev,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ) {
            return Err(format!("unexpected call reply: {ev:?}"));
        }
    }
    Ok(())
}

/// Translucent `Rgba8Premul` `Popup` (with semi-transparent alpha fill and an
/// uncommitted transparent margin) anchored over an opaque `AppView` through
/// `ServerLoop`, `ViewTree`, `FullscreenPolicy`, and `kosmo-compositor`.
fn render_alpha_popup_over_app() -> Checked<(BufferDesc, Vec<u8>)> {
    let peer = PeerId(1);
    let (mut server, mut host) =
        make_server_v2(WIDTH, HEIGHT, 0, &[(peer, SessionRole::APPLICATION)]);
    let conn = host.transport.connect(peer);

    host.transport.send_call(
        conn,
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
        conn,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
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
        conn,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                width: WIDTH,
                height: HEIGHT,
                stride: WIDTH * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(striped_app_bg(WIDTH, HEIGHT)),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        conn,
        encode_req_v2(
            oid(2),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(4),
                damage: full_damage(WIDTH, HEIGHT),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // Popup (80x44) with a smaller 60x32 translucent committed buffer so the
    // remaining 20px right / 12px bottom margin stays fully transparent.
    host.transport.send_call(
        conn,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(5),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 1,
                new_id: oid(6),
                version: 1,
                surface: oid(5),
                parent: oid(2),
                anchor_x: 32,
                anchor_y: 12,
                anchor_width: 24,
                anchor_height: 12,
                width: 80,
                height: 44,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(7),
                version: 1,
                width: 60,
                height: 32,
                stride: 60 * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            60,
            32,
            [0x68, 0x18, 0x20, 0x80],
            [0xE0, 0x40, 0x50, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        conn,
        encode_req_v2(
            oid(5),
            Request::SurfaceCommitV2 {
                seq: 2,
                buffer: oid(7),
                damage: full_damage(60, 32),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    let (replies, _) = host.transport.drain_replies_and_events(conn);
    if replies.len() != 7 {
        return Err(format!("expected 7 replies, got {}", replies.len()));
    }
    assert_all_replies_ok(&replies, 1)?;
    Ok(host.committed_pixels())
}

/// Translucent task-modal `Dialog` on `Layer::Application` above parent
/// `AppView`, composited beneath translucent `StatusBar` (`Layer::Shell`) and
/// privileged `ShellSurface` v2 `Overlay` (`Layer::Overlay`).
fn render_alpha_dialog_and_shell_overlay() -> Checked<(BufferDesc, Vec<u8>)> {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let (mut server, mut host) = make_server_v2(
        WIDTH,
        HEIGHT,
        0,
        &[
            (app_peer, SessionRole::APPLICATION),
            (shell_peer, SessionRole::SHELL),
        ],
    );

    // Shell session: v2 StatusBar (Layer::Shell, 320x24) + v2 Overlay (Layer::Overlay, 120x64).
    let shell = host.transport.connect(shell_peer);
    host.transport.send_call(
        shell,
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
        shell,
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
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell,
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
    host.transport.send_call(
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                width: WIDTH,
                height: BAR_H,
                stride: WIDTH * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            WIDTH,
            BAR_H,
            [0x18, 0x50, 0x58, 0xC0],
            [0x30, 0x90, 0xA0, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        shell,
        encode_req_v2(
            oid(3),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(5),
                damage: full_damage(WIDTH, BAR_H),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // App session: opaque AppView (320x72 below StatusBar) + translucent modal Dialog.
    let app = host.transport.connect(app_peer);
    host.transport.send_call(
        app,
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
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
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
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                width: WIDTH,
                height: HEIGHT - BAR_H,
                stride: WIDTH * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(striped_app_bg(WIDTH, HEIGHT - BAR_H)),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        app,
        encode_req_v2(
            oid(2),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(4),
                damage: full_damage(WIDTH, HEIGHT - BAR_H),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(5),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 1,
                new_id: oid(6),
                version: 2,
                surface: oid(5),
                parent: oid(3).get(),
                modal: true,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(7),
                version: 1,
                width: 220,
                height: 36,
                stride: 220 * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            220,
            36,
            [0x18, 0x70, 0x48, 0xC0],
            [0x30, 0xD0, 0x80, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        app,
        encode_req_v2(
            oid(5),
            Request::SurfaceCommitV2 {
                seq: 2,
                buffer: oid(7),
                damage: full_damage(220, 36),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // Shell v2 Overlay placed at (140, 12, 120, 64) spanning StatusBar + Dialog + AppView.
    host.transport.send_call(
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(6),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            oid(2),
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 1,
                new_id: oid(7),
                version: 2,
                surface: oid(6),
                role: ShellSurfaceRole::Overlay,
            }),
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            oid(7),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 1,
                layer: ShellLayer::Overlay,
                x: 140,
                y: 12,
                width: 120,
                height: 64,
                output_id: 0,
            }),
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(8),
                version: 1,
                width: 120,
                height: 64,
                stride: 120 * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            120,
            64,
            [0x78, 0x50, 0x10, 0x80],
            [0xF0, 0xB0, 0x20, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        shell,
        encode_req_v2(
            oid(6),
            Request::SurfaceCommitV2 {
                seq: 2,
                buffer: oid(8),
                damage: full_damage(120, 64),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    let (shell_replies, _) = host.transport.drain_replies_and_events(shell);
    let (app_replies, _) = host.transport.drain_replies_and_events(app);
    assert_all_replies_ok(&shell_replies, 1)?;
    assert_all_replies_ok(&app_replies, 1)?;
    Ok(host.committed_pixels())
}

/// Translucent privileged `ShellSurface` v2 `Overlay` and application `Popup`
/// placed strictly below the `24 px` server-owned `Layer::Trusted` reserved
/// strip, verifying transparent blending and zero overlap into the trusted bar.
fn render_alpha_shell_overlay_clipped_below_trusted() -> Checked<(BufferDesc, Vec<u8>)> {
    let app_peer = PeerId(1);
    let shell_peer = PeerId(2);
    let (mut server, mut host) = make_server_v2(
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
        .map_err(|e| format!("update_policy failed: {e:?}"))?;

    let app = host.transport.connect(app_peer);
    host.transport.send_call(
        app,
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
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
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
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                width: WIDTH,
                height: HEIGHT - BAR_H,
                stride: WIDTH * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(striped_app_bg(WIDTH, HEIGHT - BAR_H)),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        app,
        encode_req_v2(
            oid(2),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(4),
                damage: full_damage(WIDTH, HEIGHT - BAR_H),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // Application Popup strictly below reserved strip.
    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(5),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 1,
                new_id: oid(6),
                version: 1,
                surface: oid(5),
                parent: oid(2),
                anchor_x: 18,
                anchor_y: 4,
                anchor_width: 16,
                anchor_height: 8,
                width: 96,
                height: 44,
            },
        ),
        None,
    );
    host.transport.send_call(
        app,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 1,
                new_id: oid(7),
                version: 1,
                width: 96,
                height: 44,
                stride: 96 * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            96,
            44,
            [0x18, 0x60, 0x78, 0x99],
            [0x30, 0xC0, 0xE8, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        app,
        encode_req_v2(
            oid(5),
            Request::SurfaceCommitV2 {
                seq: 2,
                buffer: oid(7),
                damage: full_damage(96, 44),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // Shell v2 Overlay placed strictly below y = BAR_H (24); verify reserved-strip intrusion is rejected.
    let shell = host.transport.connect(shell_peer);
    host.transport.send_call(
        shell,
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
        shell,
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
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            oid(2),
            Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: oid(4),
                version: 2,
                surface: oid(3),
                role: ShellSurfaceRole::Overlay,
            }),
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: ShellLayer::Overlay,
                x: 150,
                y: BAR_H,
                width: 150,
                height: 60,
                output_id: 0,
            }),
        ),
        None,
    );
    host.transport.send_call(
        shell,
        encode_req_v2(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(5),
                version: 1,
                width: 150,
                height: 60,
                stride: 150 * 4,
                format: PixelFormat::Rgba8Premul,
            },
        ),
        Some(bordered_premul(
            150,
            60,
            [0x70, 0x20, 0x58, 0x80],
            [0xE0, 0x48, 0xB0, 0xFF],
        )),
    );
    server.run_until_idle(&mut host, 256);
    host.transport.send_queued(
        shell,
        encode_req_v2(
            oid(3),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(5),
                damage: full_damage(150, 60),
                trace: 0,
            },
        ),
    );
    server.run_until_idle(&mut host, 256);

    // Confirm ViewTree rejects placing the Overlay overlapping the 24px reserved strip.
    let mut scene_clone = server.core().scene().clone();
    let res = scene_clone.step(SceneInput::Place {
        view: ViewKey::new(3),
        output: OutputKey::new(0),
        layer: Layer::Overlay,
        rect: Rect::new(150, 0, 150, 60),
    });
    if !matches!(
        res,
        SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
    ) {
        return Err(format!(
            "expected IntersectsReservedArea rejection for Overlay, got {res:?}"
        ));
    }

    let (app_replies, _) = host.transport.drain_replies_and_events(app);
    let (shell_replies, _) = host.transport.drain_replies_and_events(shell);
    assert_all_replies_ok(&app_replies, 1)?;
    assert_all_replies_ok(&shell_replies, 1)?;
    Ok(host.committed_pixels())
}
