//! D1 session tests: roles granted by peer identity, quotas, distinct view quotas
//! of concurrent sessions, no self-escalation of roles, and cleanup on close.

use kosmo_proto::{
    CallError, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId,
    PROTOCOL_MAJOR, ReplyStatus, Request, ServerConfig, SessionQuotas, SessionRole,
    ViolationReason, decode_with_interface, encode_message,
};
use kosmo_scene::Layer;
use kosmo_server::{
    NoopPolicy, PeerId, PolicyDecision, PolicyEvent, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicySessionId, PolicyTable, PolicyViewId, ServerCore, ServerSessionId, WindowPolicy,
};
use kosmo_types::{
    Epoch, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, PixelFormat,
};

#[allow(clippy::unwrap_used, reason = "test helper encoding valid Request")]
fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helper decoding Session Event"
)]
fn decode_session_evt(bytes: &[u8]) -> Event {
    let (_, msg) = decode_with_interface(bytes, InterfaceId::Session, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[allow(clippy::expect_used, reason = "test helper establishing session")]
fn establish<P: WindowPolicy>(core: &mut ServerCore<P>, sess: ServerSessionId) -> Event {
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    let step = core.send_request(sess, &hello, 0, 0);
    assert!(!step.closed);
    let reply = step.reply.expect("Welcome reply");
    decode_session_evt(&reply)
}

#[allow(clippy::expect_used, reason = "test helper asserting Ok reply")]
fn expect_reply_ok<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    req: Request,
    att_objs: usize,
    att_bytes: usize,
) {
    let frame = encode_req(ObjectId::SESSION, req);
    let step = core.send_request(sess, &frame, att_objs, att_bytes);
    assert!(!step.closed);
    let evt = decode_session_evt(&step.reply.expect("Reply"));
    assert_eq!(
        evt,
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
}

#[allow(
    clippy::expect_used,
    clippy::too_many_arguments,
    reason = "test helper asserting Class A error reply"
)]
fn expect_reply_err<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    target: ObjectId,
    req: Request,
    att_objs: usize,
    att_bytes: usize,
    expected_err: CallError,
    expected_detail: u32,
) {
    let frame = encode_req(target, req);
    let step = core.send_request(sess, &frame, att_objs, att_bytes);
    assert!(!step.closed);
    let evt = decode_session_evt(&step.reply.expect("Reply"));
    assert_eq!(
        evt,
        Event::Reply {
            status: ReplyStatus::Error(expected_err),
            detail: expected_detail,
        }
    );
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper constructing non-zero ObjectId"
)]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[test]
fn g01_application_identity_welcome_core_only_and_create_app_view_succeeds() {
    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let app_peer = PeerId(10);
    let pt = PolicyTable::new(cfg.quotas).with_peer(app_peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(app_peer).unwrap();
    let welcome = establish(&mut core, sess);
    match welcome {
        Event::Welcome { interfaces, .. } => {
            assert_eq!(interfaces.len(), 6);
            for iface in InterfaceId::ALL {
                assert!(interfaces.version_of(iface).is_some());
            }
            assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    assert!(!core.session(sess).unwrap().offers_shell_extensions());

    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    assert_eq!(core.session_view_count(sess), 1);
}

#[test]
fn g02_shell_identity_offers_extensions_and_denies_create_app_view() {
    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let shell_peer = PeerId(20);
    let pt = PolicyTable::new(cfg.quotas).with_peer(shell_peer, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(shell_peer).unwrap();
    let welcome = establish(&mut core, sess);
    match welcome {
        Event::Welcome { interfaces, .. } => {
            assert_eq!(interfaces.len(), 7);
            for iface in InterfaceId::ALL {
                assert!(interfaces.version_of(iface).is_some());
            }
            assert_eq!(interfaces.version_of(InterfaceId::ShellManager), Some(1));
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    assert!(core.session(sess).unwrap().offers_shell_extensions());

    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        4,
    );
    assert_eq!(core.session_view_count(sess), 0);
}

#[test]
fn g03_singleton_shell_slot_withholds_second_and_restores_after_close() {
    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let p1 = PeerId(1);
    let p2 = PeerId(2);
    let p3 = PeerId(3);
    let both_roles = SessionRole {
        application: true,
        shell: true,
    };
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(p1, SessionRole::SHELL, None)
        .with_peer(p2, both_roles, None)
        .with_peer(p3, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    let s1 = core.open_session(p1).unwrap();
    let _ = establish(&mut core, s1);
    assert!(core.session(s1).unwrap().offers_shell_extensions());

    // Second shell-entitled peer while s1 is alive has shell withheld (keeps application).
    let s2 = core.open_session(p2).unwrap();
    let _ = establish(&mut core, s2);
    assert!(!core.session(s2).unwrap().role().shell);
    assert!(core.session(s2).unwrap().role().application);
    assert!(!core.session(s2).unwrap().offers_shell_extensions());

    // Closing s1 frees the shell slot; third shell-entitled peer acquires shell.
    core.close_session(s1);
    assert_eq!(core.policy_table().active_shell_session(), None);

    let s3 = core.open_session(p3).unwrap();
    let _ = establish(&mut core, s3);
    assert!(core.session(s3).unwrap().role().shell);
    assert!(core.session(s3).unwrap().offers_shell_extensions());
}

#[test]
fn g04_unknown_peer_gets_restricted_role_and_cannot_create_view_or_bind_shell() {
    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let pt = PolicyTable::new(cfg.quotas);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(PeerId(999)).unwrap();
    let _ = establish(&mut core, sess);
    assert_eq!(core.session(sess).unwrap().role(), SessionRole::RESTRICTED);
    assert!(!core.session(sess).unwrap().offers_shell_extensions());

    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        4,
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(3),
        },
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );
    assert_eq!(core.session_view_count(sess), 0);
}

#[test]
fn g05_custom_tight_quotas_reject_at_exact_boundaries_without_mutation() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    // 32x32 private copy = 4096 bytes, fitting neatly within max_buffer_bytes = 16384.
    cfg.output_width = 32;
    cfg.output_height = 32;
    let tight = SessionQuotas {
        max_surfaces: 2,
        max_views: 1,
        max_buffers: 2,
        max_buffer_bytes: 16_384,
    };
    let peer = PeerId(50);
    let pt = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, Some(tight));
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(peer).unwrap();
    let _ = establish(&mut core, sess);

    // 1. Surfaces boundary: 2 succeed, 3rd -> QuotaExceeded(4) detail=1.
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    );
    let snap_surfaces = (
        *core.session(sess).unwrap().object_table(),
        core.surfaces().clone(),
        core.scene().clone(),
        core.focus().clone(),
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
        },
        0,
        0,
        CallError::QuotaExceeded,
        1,
    );
    assert_eq!(
        snap_surfaces,
        (
            *core.session(sess).unwrap().object_table(),
            core.surfaces().clone(),
            core.scene().clone(),
            core.focus().clone(),
        )
    );

    // 2. Views boundary: 1 succeeds (4096 bytes), 2nd -> QuotaExceeded(4) detail=2.
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    let snap_views = (
        *core.session(sess).unwrap().object_table(),
        core.surfaces().clone(),
        core.scene().clone(),
        core.focus().clone(),
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(3),
        },
        0,
        0,
        CallError::QuotaExceeded,
        2,
    );
    assert_eq!(
        snap_views,
        (
            *core.session(sess).unwrap().object_table(),
            core.surfaces().clone(),
            core.scene().clone(),
            core.focus().clone(),
        )
    );

    // 3. BufferBytes boundary: view uses 4096 bytes; 1st buffer 4096 (8192 total);
    //    2nd buffer requesting 12288 bytes (20480 > 16384) -> QuotaExceeded(4) detail=4.
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            width: 32,
            height: 32,
            stride: 128,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        4096,
    );
    let snap_bytes = (
        *core.session(sess).unwrap().object_table(),
        core.surfaces().clone(),
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            width: 64,
            height: 48,
            stride: 256,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        12_288,
        CallError::QuotaExceeded,
        4,
    );
    assert_eq!(
        snap_bytes,
        (
            *core.session(sess).unwrap().object_table(),
            core.surfaces().clone(),
        )
    );

    // 4. Buffers boundary: 2nd small buffer (4096 bytes, 12288 total <= 16384) succeeds;
    //    3rd buffer -> QuotaExceeded(4) detail=3.
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            width: 32,
            height: 32,
            stride: 128,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        4096,
    );
    let snap_bufs = (
        *core.session(sess).unwrap().object_table(),
        core.surfaces().clone(),
    );
    expect_reply_err(
        &mut core,
        sess,
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(7),
            version: 1,
            width: 16,
            height: 16,
            stride: 64,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        1024,
        CallError::QuotaExceeded,
        3,
    );
    assert_eq!(
        snap_bufs,
        (
            *core.session(sess).unwrap().object_table(),
            core.surfaces().clone(),
        )
    );
}

#[test]
fn concurrent_sessions_enforce_distinct_view_quotas() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 32;
    cfg.output_height = 32;
    let peer_a = PeerId(1);
    let peer_b = PeerId(2);
    let qa = SessionQuotas {
        max_views: 1,
        ..cfg.quotas
    };
    let qb = SessionQuotas {
        max_views: 3,
        ..cfg.quotas
    };
    let pt = PolicyTable::new(qa)
        .with_peer(peer_a, SessionRole::APPLICATION, Some(qa))
        .with_peer(peer_b, SessionRole::APPLICATION, Some(qb));
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    // ViewTree is built with the largest view quota of any session:
    // views_per_session == 3 and, for 4 sessions, views == 4 * 3 == 12.
    assert_eq!(core.scene().limits().views_per_session, 3);
    assert_eq!(core.scene().limits().views, 12);

    let sa = core.open_session(peer_a).unwrap();
    let sb = core.open_session(peer_b).unwrap();
    let _ = establish(&mut core, sa);
    let _ = establish(&mut core, sb);

    // Session A: 1 view succeeds, 2nd fails with QuotaExceeded(4) detail=2.
    for id in [2_u32, 3] {
        expect_reply_ok(
            &mut core,
            sa,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(id),
                version: 1,
            },
            0,
            0,
        );
    }
    expect_reply_ok(
        &mut core,
        sa,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    expect_reply_err(
        &mut core,
        sa,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(3),
        },
        0,
        0,
        CallError::QuotaExceeded,
        2,
    );
    assert_eq!(core.session_view_count(sa), 1);

    // Session B: 3 views succeed, 4th fails with QuotaExceeded(4) detail=2.
    for id in [2_u32, 3, 4, 5] {
        expect_reply_ok(
            &mut core,
            sb,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(id),
                version: 1,
            },
            0,
            0,
        );
    }
    for (surf_id, view_id) in [(2_u32, 6_u32), (3, 7), (4, 8)] {
        expect_reply_ok(
            &mut core,
            sb,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(view_id),
                version: 1,
                surface: oid(surf_id),
            },
            0,
            0,
        );
    }
    expect_reply_err(
        &mut core,
        sb,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(9),
            version: 1,
            surface: oid(5),
        },
        0,
        0,
        CallError::QuotaExceeded,
        2,
    );
    assert_eq!(core.session_view_count(sb), 3);
}

#[test]
fn se01_roles_cannot_self_escalate_and_hello_carries_no_identity_or_role() {
    // Verify Hello wire encoding carries only (queued_before, major, session_version) = 8 + 16 = 24 bytes.
    let hello = Request::Hello {
        queued_before: 0,
        major: PROTOCOL_MAJOR,
        session_version: 1,
    };
    let hello_bytes = encode_req(ObjectId::SESSION, hello);
    assert_eq!(hello_bytes.len(), 24);

    let cfg = ServerConfig::v0_default(Epoch::new(1));
    let app_peer = PeerId(100);
    let shell_peer = PeerId(200);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(app_peer, SessionRole::APPLICATION, None)
        .with_peer(shell_peer, SessionRole::SHELL, None);
    let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();

    // Application session attempting Bind(0x0100) cannot gain shell privilege.
    let sa = core.open_session(app_peer).unwrap();
    let _ = establish(&mut core, sa);
    expect_reply_err(
        &mut core,
        sa,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        0x0100,
    );
    assert_eq!(core.session(sa).unwrap().role(), SessionRole::APPLICATION);

    // Shell session attempting CreateAppView cannot gain application privilege.
    let ss = core.open_session(shell_peer).unwrap();
    let _ = establish(&mut core, ss);
    expect_reply_ok(
        &mut core,
        ss,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_err(
        &mut core,
        ss,
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
        CallError::PermissionDenied,
        4,
    );
    assert_eq!(core.session(ss).unwrap().role(), SessionRole::SHELL);
}

struct FallbackFocusPolicy {
    fallback_view: Option<PolicyViewId>,
    saw_holder_lost: bool,
}

impl WindowPolicy for FallbackFocusPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::ViewCreated { view, .. } => {
                if self.fallback_view.is_none() {
                    self.fallback_view = Some(view);
                    out.push(PolicyDecision::Place {
                        view,
                        output: kosmo_server::PolicyOutputId(0),
                        layer: PolicyLayer::Application,
                        rect: PolicyRect::new(0, 0, 32, 32),
                    });
                }
            }
            PolicyEvent::FocusHolderLost { .. } => {
                self.saw_holder_lost = true;
                if let Some(target) = self.fallback_view {
                    out.push(PolicyDecision::SetFocus { view: Some(target) });
                }
            }
            _ => {}
        }
    }
}

#[test]
fn cl01_closing_session_zeros_all_objects_buffers_obligations_and_falls_back_focus() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 32;
    cfg.output_height = 32;
    let fallback_peer = PeerId(1);
    let closing_peer = PeerId(2);
    let both_roles = SessionRole {
        application: true,
        shell: true,
    };
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(fallback_peer, SessionRole::APPLICATION, None)
        .with_peer(closing_peer, both_roles, None);

    let policy = FallbackFocusPolicy {
        fallback_view: None,
        saw_holder_lost: false,
    };
    let mut core = ServerCore::new(cfg, 4, &[], pt, policy).unwrap();

    // Establish fallback session + view first (so policy captures its view as fallback).
    let sf = core.open_session(fallback_peer).unwrap();
    let _ = establish(&mut core, sf);
    expect_reply_ok(
        &mut core,
        sf,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sf,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );

    // Establish closing session (claims shell slot + Seat + Keyboard + 2 Surfaces + 2 AppViews + committed & reading buffers).
    let sc = core.open_session(closing_peer).unwrap();
    let _ = establish(&mut core, sc);
    assert_eq!(core.policy_table().active_shell_session(), Some(sc));

    expect_reply_ok(
        &mut core,
        sc,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let get_kb = encode_req(
        oid(2),
        Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
    );
    assert!(!core.send_request(sc, &get_kb, 0, 0).closed);

    for (surf_id, view_id, buf_id) in [(4_u32, 5_u32, 6_u32), (7, 8, 9)] {
        let q = core.session(sc).unwrap().queued_request_count();
        expect_reply_ok(
            &mut core,
            sc,
            Request::CreateSurface {
                queued_before: q,
                new_id: oid(surf_id),
                version: 1,
            },
            0,
            0,
        );
        expect_reply_ok(
            &mut core,
            sc,
            Request::CreateAppView {
                queued_before: q,
                new_id: oid(view_id),
                version: 1,
                surface: oid(surf_id),
            },
            0,
            0,
        );
        expect_reply_ok(
            &mut core,
            sc,
            Request::CreateBuffer {
                queued_before: q,
                new_id: oid(buf_id),
                version: 1,
                width: 16,
                height: 16,
                stride: 64,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            1024,
        );
        let commit = encode_req(
            oid(surf_id),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(buf_id),
                damage: DamageRectList::new(),
            },
        );
        assert!(!core.send_request(sc, &commit, 0, 0).closed);
    }

    // Put surface 4's buffer into Reading state, leaving surface 7's buffer in Committed state.
    assert!(core.latch_only(sc, oid(4)));

    // Focus closing session's view 5 and press a key.
    core.set_focus(Some((sc, oid(5))));
    core.send_key(KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(10),
        synthetic: false,
    });
    assert!(core.session(sc).unwrap().live_child_objects() >= 8);
    assert!(core.session(sc).unwrap().pending_release_obligations() >= 1);

    // Close session sc -> zero residue + focus fallback via WindowPolicy + shell slot freed.
    core.close_session(sc);

    let closed_sess = core.session(sc).unwrap();
    assert!(closed_sess.is_closed());
    assert_eq!(closed_sess.live_child_objects(), 0);
    assert!(closed_sess.object_table().is_empty());
    assert_eq!(closed_sess.pending_release_obligations(), 0);
    assert_eq!(core.session_view_count(sc), 0);
    assert!(core.session_usage(sc).is_none());
    assert!(!core.focus().is_open(closed_sess.focus_key()));
    // Only fallback session's 1 private copy remains.
    assert_eq!(core.private_copies().len(), 1);
    assert_eq!(core.policy_table().active_shell_session(), None);
    assert!(core.policy().saw_holder_lost);
    // Focus fell back to fallback session's view!
    assert_eq!(
        core.focus().holder_session(),
        Some(core.session(sf).unwrap().focus_key())
    );
}

#[test]
fn surface_commit_seq_zero_emits_state_violation_without_desync() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 32;
    cfg.output_height = 32;
    let peer = PeerId(11);
    let pt = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 2, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(peer).unwrap();
    let _ = establish(&mut core, sess);
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 16,
            height: 16,
            stride: 64,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        1024,
    );

    // Drain initial AppViewConfigure before sending the invalid commit.
    while core.pop_event(sess).is_some() {}

    let commit_zero = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 0,
            buffer: oid(4),
            damage: DamageRectList::new(),
        },
    );
    let step = core.send_request(sess, &commit_zero, 0, 0);
    assert!(step.closed);
    assert!(step.reply.is_none());
    assert!(core.session(sess).unwrap().is_closed());
    assert_eq!(core.session(sess).unwrap().pending_release_obligations(), 0);
    assert!(core.session_usage(sess).is_none());

    let frame = core.pop_event(sess).expect("Violation event");
    let evt = decode_session_evt(&frame);
    match evt {
        Event::Violation { reason, .. } => {
            assert_eq!(reason, ViolationReason::StateViolation);
            assert_eq!(reason.code(), 71);
        }
        other => panic!("expected Violation, got {other:?}"),
    }
}

#[test]
fn app_view_destroy_on_focused_view_emits_synthetic_release_and_keyboard_leave() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 32;
    cfg.output_height = 32;
    let peer = PeerId(12);
    let pt = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 2, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(peer).unwrap();
    let _ = establish(&mut core, sess);
    expect_reply_ok(
        &mut core,
        sess,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    let get_kb = encode_req(
        oid(2),
        Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
    );
    assert!(!core.send_request(sess, &get_kb, 0, 0).closed);

    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(4),
        },
        0,
        0,
    );

    core.set_focus(Some((sess, oid(5))));
    let usage = HidUsage::new(0x07, 0x04);
    core.send_key(KeyEvent {
        usage,
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(10),
        synthetic: false,
    });

    // Drain prior events (AppViewConfigure, KeyboardEnter, KeyboardKey Press).
    while core.pop_event(sess).is_some() {}

    // Destroy the focused AppView while Surface and Keyboard stay alive.
    let destroy_view = encode_req(oid(5), Request::AppViewDestroy);
    assert!(!core.send_request(sess, &destroy_view, 0, 0).closed);

    let mut events = Vec::new();
    while let Some(frame) = core.pop_event(sess) {
        let (_, msg) =
            decode_with_interface(&frame, InterfaceId::Keyboard, 1, Direction::Event).unwrap();
        if let Message::Event(ev) = msg {
            events.push(ev);
        }
    }
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[0],
        Event::KeyboardKey {
            surface,
            event: KeyEvent {
                usage: u,
                action: KeyAction::Release,
                synthetic: true,
                ..
            },
            ..
        } if surface == oid(4) && u == usage
    ));
    assert!(matches!(
        events[1],
        Event::KeyboardLeave { surface, .. } if surface == oid(4)
    ));
}

#[test]
fn reading_only_buffer_counts_in_pending_release_obligations_until_close() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 32;
    cfg.output_height = 32;
    let peer = PeerId(13);
    let pt = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 2, &[], pt, NoopPolicy).unwrap();

    let sess = core.open_session(peer).unwrap();
    let _ = establish(&mut core, sess);
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            width: 16,
            height: 16,
            stride: 64,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        1024,
    );
    expect_reply_ok(
        &mut core,
        sess,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            width: 16,
            height: 16,
            stride: 64,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        1024,
    );

    let commit1 = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(4),
            damage: DamageRectList::new(),
        },
    );
    assert!(!core.send_request(sess, &commit1, 0, 0).closed);
    assert_eq!(core.session(sess).unwrap().pending_release_obligations(), 1);

    // Latch into Reading state (no pending commit and no queued Buffer.Released yet).
    assert!(core.latch_only(sess, oid(2)));
    assert!(
        core.session(sess)
            .unwrap()
            .pending_surface_damage(oid(2))
            .is_none()
    );
    assert_eq!(core.session(sess).unwrap().pending_release_obligations(), 1);

    // Commit a second buffer while first is still Reading; a second latch_only fails (CopyInFlight)
    // and must preserve pending damage on surface 2.
    let commit2 = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 2,
            buffer: oid(5),
            damage: DamageRectList::new(),
        },
    );
    assert!(!core.send_request(sess, &commit2, 0, 0).closed);
    assert!(!core.latch_only(sess, oid(2)));
    assert!(
        core.session(sess)
            .unwrap()
            .pending_surface_damage(oid(2))
            .is_some()
    );
    assert_eq!(core.session(sess).unwrap().pending_release_obligations(), 2);

    core.close_session(sess);
    assert_eq!(core.session(sess).unwrap().pending_release_obligations(), 0);
}

#[derive(Default)]
struct ExplicitPolicy {
    views: Vec<(PolicySessionId, PolicyViewId)>,
    scripted_place_trusted: bool,
}

impl WindowPolicy for ExplicitPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        if let PolicyEvent::ViewCreated { session, view, .. } = event {
            self.views.push((session, view));
            if self.scripted_place_trusted {
                out.push(PolicyDecision::Place {
                    view,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Trusted,
                    rect: PolicyRect::new(0, 0, 32, 32),
                });
            } else {
                out.push(PolicyDecision::Place {
                    view,
                    output: PolicyOutputId(0),
                    layer: PolicyLayer::Application,
                    rect: PolicyRect::new(0, 0, 32, 32),
                });
                out.push(PolicyDecision::SetForeground {
                    session: Some(session),
                });
                out.push(PolicyDecision::Raise { view });
            }
        }
    }
}

#[test]
fn window_policy_set_foreground_raise_and_invalid_place_rejection() {
    let mut cfg = ServerConfig::v0_default(Epoch::new(1));
    cfg.output_width = 0;
    let pt_zero = PolicyTable::new(cfg.quotas);
    assert!(ServerCore::new(cfg, 2, &[], pt_zero, NoopPolicy).is_err());

    cfg.output_width = 32;
    cfg.output_height = 32;
    let peer = PeerId(14);

    // 1. Valid Place + SetForeground + Raise.
    let pt1 = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 2, &[], pt1, ExplicitPolicy::default()).unwrap();
    let sess = core.open_session(peer).unwrap();
    let _ = establish(&mut core, sess);
    for (surf, view) in [(2_u32, 3_u32), (4, 5)] {
        expect_reply_ok(
            &mut core,
            sess,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(surf),
                version: 1,
            },
            0,
            0,
        );
        expect_reply_ok(
            &mut core,
            sess,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(view),
                version: 1,
                surface: oid(surf),
            },
            0,
            0,
        );
    }
    assert_eq!(core.policy_rejections(), 0);
    assert_eq!(
        core.focus().foreground(),
        Some(core.session(sess).unwrap().focus_key())
    );
    let order = core
        .scene()
        .stacking_order(kosmo_scene::OutputKey::new(0), Layer::Application)
        .unwrap();
    assert_eq!(order.len(), 2);
    assert_eq!(order[1].get(), core.policy().views[1].1.0);

    // 2. Invalid PolicyDecision::Place (Layer::Trusted for an application view) is rejected.
    let pt2 = PolicyTable::new(cfg.quotas).with_peer(peer, SessionRole::APPLICATION, None);
    let bad_policy = ExplicitPolicy {
        views: Vec::new(),
        scripted_place_trusted: true,
    };
    let mut core_bad = ServerCore::new(cfg, 2, &[], pt2, bad_policy).unwrap();
    let sess_bad = core_bad.open_session(peer).unwrap();
    let _ = establish(&mut core_bad, sess_bad);
    let scene_before = core_bad.scene().clone();
    expect_reply_ok(
        &mut core_bad,
        sess_bad,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    );
    expect_reply_ok(
        &mut core_bad,
        sess_bad,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    );
    assert_eq!(core_bad.policy_rejections(), 1);
    // Registered view exists in ViewTree, but its placement remains None (ViewTree stacking unchanged).
    let view_key = kosmo_scene::ViewKey::new(core_bad.policy().views[0].1.0);
    assert_eq!(core_bad.scene().view(view_key).unwrap().placement, None);
    assert_eq!(
        core_bad
            .scene()
            .scene(kosmo_scene::OutputKey::new(0))
            .collect::<Vec<_>>(),
        scene_before
            .scene(kosmo_scene::OutputKey::new(0))
            .collect::<Vec<_>>()
    );
}

#[allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test helper establishing v2 session"
)]
fn establish_v2<P: WindowPolicy>(core: &mut ServerCore<P>, sess: ServerSessionId) -> Event {
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
    );
    let step = core.send_request(sess, &hello, 0, 0);
    assert!(!step.closed);
    let reply = step.reply.expect("v2 Welcome reply");
    let (_, msg) = decode_with_interface(&reply, InterfaceId::Session, 2, Direction::Event)
        .expect("decode v2 Welcome");
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[test]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test assertions"
)]
fn server_core_broadcast_session_lost_skips_v1_closed_and_zero_epoch_under_overflow() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let p_v2_a = PeerId(101);
    let p_v2_b = PeerId(102);
    let p_v1 = PeerId(103);
    let p_closed = PeerId(104);
    let pt = PolicyTable::new(cfg.quotas)
        .with_peer(p_v2_a, SessionRole::APPLICATION, None)
        .with_peer(p_v2_b, SessionRole::SHELL, None)
        .with_peer(p_v1, SessionRole::APPLICATION, None)
        .with_peer(p_closed, SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 6, &[], pt, NoopPolicy).unwrap();
    assert_eq!(core.epoch(), Epoch::new(7));

    let s_v2_a = core.open_session(p_v2_a).unwrap();
    let s_v2_b = core.open_session(p_v2_b).unwrap();
    let s_v1 = core.open_session(p_v1).unwrap();
    let s_closed = core.open_session(p_closed).unwrap();

    let _ = establish_v2(&mut core, s_v2_a);
    let _ = establish_v2(&mut core, s_v2_b);
    let _ = establish(&mut core, s_v1);
    let _ = establish_v2(&mut core, s_closed);
    core.close_session(s_closed);

    // Fill s_v2_a's ordinary queue to C_E = 64 so Session.Lost must deliver via reserved slot.
    for _ in 0..kosmo_proto::C_E {
        assert!(core.send_ping(s_v2_a));
    }
    assert!(!core.send_ping(s_v2_a));

    // Epoch 0 and mismatched epochs notify 0 sessions.
    assert_eq!(core.broadcast_session_lost(Epoch::new(0)), 0);
    assert!(!core.emit_session_lost(s_v2_a, Epoch::new(0)));
    assert_eq!(core.broadcast_session_lost(Epoch::new(8)), 0);
    assert!(!core.emit_session_lost(s_v2_a, Epoch::new(8)));

    // Matching current epoch broadcasts only to open v2 sessions (s_v2_a and s_v2_b).
    assert_eq!(core.broadcast_session_lost(Epoch::new(7)), 2);
    assert!(!core.emit_session_lost(s_v1, Epoch::new(7)));
    assert!(!core.emit_session_lost(s_closed, Epoch::new(7)));

    // Idempotent per session: repeated broadcast/emit returns 0 / false and keeps queue bounded.
    assert_eq!(core.broadcast_session_lost(Epoch::new(7)), 0);
    assert!(!core.emit_session_lost(s_v2_a, Epoch::new(7)));
    assert!(!core.emit_session_lost(s_v2_b, Epoch::new(7)));
    assert_eq!(
        core.session(s_v2_a).unwrap().queued_events(),
        kosmo_proto::C_E + 1,
        "reserved Session.Lost must enqueue at most once without exceeding C_E + R"
    );
    assert!(
        core.session(s_v2_a).unwrap().queued_events()
            <= kosmo_proto::C_E + kosmo_surface::DEFAULT_RESERVED_EVENT_SLOTS
    );

    let mut lost_count_a = 0_usize;
    while let Some(bytes) = core.pop_event(s_v2_a) {
        if let Ok((_, Message::Event(Event::SessionLost { epoch }))) =
            decode_with_interface(&bytes, InterfaceId::Session, 2, Direction::Event)
        {
            assert_eq!(epoch, Epoch::new(7));
            lost_count_a += 1;
        }
    }
    assert_eq!(
        lost_count_a, 1,
        "overflowed v2 session must receive exactly one Session.Lost"
    );

    let ev_b = core.pop_event(s_v2_b).expect("shell v2 Session.Lost");
    let (_, msg_b) = decode_with_interface(&ev_b, InterfaceId::Session, 2, Direction::Event)
        .expect("decode shell Session.Lost");
    assert_eq!(
        msg_b,
        Message::Event(Event::SessionLost {
            epoch: Epoch::new(7),
        })
    );
    assert!(core.pop_event(s_v1).is_none());
}

#[test]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test assertions"
)]
fn server_core_epoch_equality_zero_refusal_and_post_reconnect_old_handles_unknown() {
    // Zero epoch is refused at ServerCore construction.
    let zero_cfg = ServerConfig::v0_v2(Epoch::new(0));
    let pt_zero = PolicyTable::new(zero_cfg.quotas);
    assert!(ServerCore::new(zero_cfg, 2, &[], pt_zero, NoopPolicy).is_err());

    // Instances with epoch 1 and epoch 5 advertise exact epochs across sessions without self-increment.
    for target in [1_u64, 5_u64] {
        let cfg = ServerConfig::v0_v2(Epoch::new(target));
        let p1 = PeerId(1);
        let p2 = PeerId(2);
        let pt = PolicyTable::new(cfg.quotas)
            .with_peer(p1, SessionRole::APPLICATION, None)
            .with_peer(p2, SessionRole::SHELL, None);
        let mut core = ServerCore::new(cfg, 4, &[], pt, NoopPolicy).unwrap();
        let s1 = core.open_session(p1).unwrap();
        let s2 = core.open_session(p2).unwrap();
        for s in [s1, s2] {
            match establish_v2(&mut core, s) {
                Event::Welcome { epoch, .. } => assert_eq!(epoch, Epoch::new(target)),
                other => panic!("expected Welcome, got {other:?}"),
            }
        }
        // Populate live child objects and a pending commit on s1 before closing so
        // close cleanup is genuinely exercised (> 0 before close, == 0 after close).
        expect_reply_ok(
            &mut core,
            s1,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(2),
                version: 1,
                width: 16,
                height: 16,
                stride: 64,
                format: PixelFormat::Rgba8Premul,
            },
            1,
            1024,
        );
        expect_reply_ok(
            &mut core,
            s1,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
            },
            0,
            0,
        );
        expect_reply_ok(
            &mut core,
            s1,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                surface: oid(3),
            },
            0,
            0,
        );
        let commit_frame = encode_req(
            oid(3),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(2),
                damage: DamageRectList::new(),
                trace: 0,
            },
        );
        assert!(!core.send_request(s1, &commit_frame, 0, 0).closed);
        assert_eq!(core.session(s1).unwrap().live_child_objects(), 3);
        assert_eq!(core.session(s1).unwrap().pending_release_obligations(), 1);

        core.close_session(s1);
        assert_eq!(core.session(s1).unwrap().live_child_objects(), 0);
        assert_eq!(core.session(s1).unwrap().pending_release_obligations(), 0);
    }

    // First post-reconnect Call with non-zero queued_before triggers StateViolation(71).
    {
        let cfg_qb = ServerConfig::v0_v2(Epoch::new(2));
        let p = PeerId(11);
        let pt = PolicyTable::new(cfg_qb.quotas).with_peer(p, SessionRole::APPLICATION, None);
        let mut core_qb = ServerCore::new(cfg_qb, 4, &[], pt, NoopPolicy).unwrap();
        let s_qb = core_qb.open_session(p).unwrap();
        let _ = establish_v2(&mut core_qb, s_qb);
        let bad_call = encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 1,
                new_id: oid(9),
                version: 2,
            },
        );
        let step = core_qb.send_request(s_qb, &bad_call, 0, 0);
        assert!(
            step.closed,
            "non-zero queued_before on fresh epoch must close"
        );
        let mut viol = None;
        while let Some(ev) = core_qb.pop_event(s_qb) {
            if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                decode_with_interface(&ev, InterfaceId::Session, 2, Direction::Event)
            {
                viol = Some(reason);
            }
        }
        assert_eq!(viol, Some(ViolationReason::StateViolation));
        assert_eq!(viol.unwrap().code(), 71);
    }

    // Restarted epoch-2 instance accepts non-regressing IDs (> 8) and rejects all 7 epoch-1 IDs (2..=8)
    // with Violation(UnknownObject(68)), and rejects non-zero queued_before with StateViolation(71).
    let stale_reqs: [(&str, ObjectId, Request); 7] = [
        ("Seat(2)", oid(2), Request::SeatDestroy),
        ("Keyboard(3)", oid(3), Request::KeyboardDestroy),
        ("Buffer(4)", oid(4), Request::BufferDestroy),
        ("Surface(5)", oid(5), Request::SurfaceDestroy),
        ("AppView(6)", oid(6), Request::AppViewDestroy),
        ("FrameCredit(7)", oid(7), Request::FrameCreditDestroy),
        (
            "PresentationFeedback(8)",
            oid(8),
            Request::PresentationFeedbackDestroy,
        ),
    ];
    for (label, old_obj, req) in stale_reqs {
        let cfg2 = ServerConfig::v0_v2(Epoch::new(2));
        let p = PeerId(10);
        let pt = PolicyTable::new(cfg2.quotas).with_peer(p, SessionRole::APPLICATION, None);
        let mut core2 = ServerCore::new(cfg2, 4, &[], pt, NoopPolicy).unwrap();
        let s2 = core2.open_session(p).unwrap();
        let _ = establish_v2(&mut core2, s2);
        // Fresh object at ID = 9 (> 8) succeeds cleanly.
        expect_reply_ok(
            &mut core2,
            s2,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(9),
                version: 2,
            },
            0,
            0,
        );
        let frame = encode_req(old_obj, req);
        let step = core2.send_request(s2, &frame, 0, 0);
        assert!(step.closed, "{label} must close session with violation");
        let mut viol = None;
        while let Some(ev) = core2.pop_event(s2) {
            if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                decode_with_interface(&ev, InterfaceId::Session, 2, Direction::Event)
            {
                viol = Some(reason);
            }
        }
        assert_eq!(
            viol,
            Some(ViolationReason::UnknownObject),
            "{label} must report UnknownObject(68)"
        );
    }

    // Reconnect shell re-authentication vs app PermissionDenied(3) on epoch 2.
    let cfg_shell = ServerConfig::v0_v2(Epoch::new(2));
    let p_shell = PeerId(20);
    let p_app = PeerId(21);
    let pt = PolicyTable::new(cfg_shell.quotas)
        .with_peer(p_shell, SessionRole::SHELL, None)
        .with_peer(p_app, SessionRole::APPLICATION, None);
    let mut core_s = ServerCore::new(cfg_shell, 4, &[], pt, NoopPolicy).unwrap();
    let ss = core_s.open_session(p_shell).unwrap();
    match establish_v2(&mut core_s, ss) {
        Event::Welcome { interfaces, .. } => {
            assert_eq!(interfaces.version_of(InterfaceId::ShellManager), Some(2));
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    expect_reply_ok(
        &mut core_s,
        ss,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(9),
        },
        0,
        0,
    );

    let sa = core_s.open_session(p_app).unwrap();
    match establish_v2(&mut core_s, sa) {
        Event::Welcome { interfaces, .. } => {
            assert_eq!(interfaces.version_of(InterfaceId::ShellManager), None);
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    expect_reply_err(
        &mut core_s,
        sa,
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(9),
        },
        0,
        0,
        CallError::PermissionDenied,
        u32::from(InterfaceId::ShellManager.number()),
    );
    // Application session remains open after Class A denial.
    expect_reply_ok(
        &mut core_s,
        sa,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(9),
            version: 2,
        },
        0,
        0,
    );
}
