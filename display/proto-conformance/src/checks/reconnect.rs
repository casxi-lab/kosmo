//! Conformance checks for reconnect and protocol epoch rules
//! (requirements `31..=36`).

use kosmo_proto::{
    CallError, DamageRectList, Direction, Event, InterfaceId, Message, ObjectId, PROTOCOL_MAJOR,
    RawDamageRect, Request, ServerConfig, SessionRole, ShellLayer, ShellRequest, ShellSurfaceRole,
    ViolationReason, decode_with_interface, session_evt,
};
use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};

use crate::checks::{
    bind_seat, check_eq, check_true, client_drive_call, client_establish, create_app_view,
    create_buffer, drain_events, encode, expect_reply_err, expect_reply_ok, expect_violation,
    get_keyboard, id, raw_frame,
};
use crate::harness::{ClientConformanceV2, ClientOutcome, ServerConformance, ServerConformanceV2};

fn v2_config_epoch(epoch: u64) -> ServerConfig {
    ServerConfig::v0_v2(Epoch::new(epoch))
}

fn establish_v2_at<S: ServerConformance>(
    epoch: u64,
    role: SessionRole,
) -> Result<(S, Epoch, bool), String> {
    let mut srv = S::new_session(v2_config_epoch(epoch), role);
    let hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        }),
    )?;
    let step = srv.send_request(&hello, 0, 0);
    check_true(!step.closed, "v2 Hello stayed open")?;
    let reply = step
        .reply
        .ok_or_else(|| "v2 Hello missing Welcome".to_string())?;
    let (_obj, msg) = decode_with_interface(&reply, InterfaceId::Session, 2, Direction::Event)
        .map_err(|err| format!("decode Welcome: {err:?}"))?;
    match msg {
        Message::Event(Event::Welcome {
            epoch: w_epoch,
            session_version,
            interfaces,
            ..
        }) => {
            check_eq(session_version, 2, "negotiated v2 session version")?;
            let has_shell = interfaces.version_of(InterfaceId::ShellManager).is_some();
            Ok((srv, w_epoch, has_shell))
        }
        other => Err(format!("expected Welcome, got {other:?}")),
    }
}

fn establish_v1_at<S: ServerConformance>(epoch: u64, role: SessionRole) -> Result<S, String> {
    let mut srv = S::new_session(v2_config_epoch(epoch), role);
    let hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        }),
    )?;
    let step = srv.send_request(&hello, 0, 0);
    check_true(!step.closed, "v1 Hello stayed open")?;
    let reply = step
        .reply
        .ok_or_else(|| "v1 Hello missing Welcome".to_string())?;
    let (_obj, msg) = decode_with_interface(&reply, InterfaceId::Session, 1, Direction::Event)
        .map_err(|err| format!("decode v1 Welcome: {err:?}"))?;
    match msg {
        Message::Event(Event::Welcome {
            session_version, ..
        }) => {
            check_eq(session_version, 1, "negotiated v1 session version")?;
            Ok(srv)
        }
        other => Err(format!("expected Welcome, got {other:?}")),
    }
}

fn new_v2_client<C: ClientConformanceV2>(shell: bool) -> C {
    let shell_vers = if shell { [2, 2] } else { [0, 0] };
    C::new_v2_client(2, [2, 1, 2, 2, 2, 2], [1; 5], shell_vers)
}

fn sample_key(action: KeyAction, ch: char, time_ns: u64) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        action,
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        time: MonoTime::from_nanos(time_ns),
        synthetic: false,
    }
}

fn bind_v2<S: ServerConformance>(
    srv: &mut S,
    iface: InterfaceId,
    new_id_raw: u32,
    ver: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: srv.queued_request_count(),
            interface: iface.number(),
            version: ver,
            new_id,
        }),
    )?;
    let step = srv.send_request(&req, 0, 0);
    expect_reply_ok(step, "Bind v2")?;
    Ok(new_id)
}

fn create_surface_v2<S: ServerConformance>(
    srv: &mut S,
    new_id_raw: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: srv.queued_request_count(),
            new_id,
            version: 2,
        }),
    )?;
    let step = srv.send_request(&req, 0, 0);
    expect_reply_ok(step, "CreateSurface v2")?;
    Ok(new_id)
}

fn request_frame_v2<S: ServerConformance>(
    srv: &mut S,
    surface: ObjectId,
    new_id_raw: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        surface,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: srv.queued_request_count(),
            new_id,
            version: 1,
        }),
    )?;
    let step = srv.send_request(&req, 0, 0);
    expect_reply_ok(step, "Surface.RequestFrame")?;
    Ok(new_id)
}

fn request_feedback_v2<S: ServerConformance>(
    srv: &mut S,
    surface: ObjectId,
    new_id_raw: u32,
    commit_seq: u64,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        surface,
        Message::Request(Request::SurfaceRequestFeedback {
            queued_before: srv.queued_request_count(),
            new_id,
            version: 1,
            commit_seq,
        }),
    )?;
    let step = srv.send_request(&req, 0, 0);
    expect_reply_ok(step, "Surface.RequestFeedback")?;
    Ok(new_id)
}

// =========================================================================
// Requirement 31: Idempotent Session.Lost(current_epoch) & client handoff
// (builds on Requirement 19's wire/overflow/v1/epoch-0 checks without
// duplicating them; real multi-session broadcast covered by
// `d1_sessions::server_core_broadcast_session_lost_...`,
// `d3_loop_and_handover::server_loop_broadcast_session_lost_...`, and
// `d2_headless_server::hr01_cmd_emit_lost_and_client_reconnect_cross_process`).
// =========================================================================

pub fn check_server_r31<S: ServerConformanceV2>() -> Result<(), String> {
    // Positive: open v2 sessions across roles adopt identical configured epoch,
    // reject mismatched epochs, deliver Session.Lost(current_epoch) at most once
    // (idempotent bounded reserved slot), and refuse emission after close.
    let (mut srv_a, epoch_a, _) = establish_v2_at::<S>(7, SessionRole::APPLICATION)?;
    let (mut srv_b, epoch_b, _) = establish_v2_at::<S>(7, SessionRole::SHELL)?;
    check_eq(epoch_a, Epoch::new(7), "r31 session A epoch")?;
    check_eq(epoch_b, Epoch::new(7), "r31 session B epoch")?;

    // Negative: mismatched non-zero epoch != Welcome.epoch is refused without enqueuing.
    check_true(
        !srv_a.emit_session_lost(Epoch::new(8)),
        "r31 mismatched epoch must not emit Session.Lost",
    )?;
    check_eq(srv_a.queued_events(), 0, "r31 mismatched queued events")?;

    // Positive: matching current epoch emits once per open v2 session.
    check_true(
        srv_a.emit_session_lost(Epoch::new(7)),
        "r31 emit Session.Lost on v2 session A",
    )?;
    check_true(
        srv_b.emit_session_lost(Epoch::new(7)),
        "r31 emit Session.Lost on v2 session B",
    )?;

    // Negative: repeated emit on the same session is idempotent (returns false, 0 extra frames).
    check_true(
        !srv_a.emit_session_lost(Epoch::new(7)),
        "r31 duplicate emit on session A must be refused",
    )?;
    check_eq(
        srv_a.queued_events(),
        1,
        "r31 session A has exactly 1 reserved Lost",
    )?;

    for (label, srv) in [("A", &mut srv_a), ("B", &mut srv_b)] {
        let ev = srv
            .pop_event()
            .ok_or_else(|| format!("r31 missing Session.Lost on session {label}"))?;
        let (_obj, msg) = decode_with_interface(&ev, InterfaceId::Session, 2, Direction::Event)
            .map_err(|e| format!("r31 decode session {label} Lost: {e:?}"))?;
        check_eq(
            msg,
            Message::Event(Event::SessionLost {
                epoch: Epoch::new(7),
            }),
            &format!("r31 session {label} lost payload"),
        )?;
        check_eq(
            srv.queued_events(),
            0,
            &format!("r31 session {label} drained"),
        )?;
    }

    // Negative: closed session and v1 session emit nothing (see also Req 19 for overflow/epoch=0).
    srv_b.close();
    check_true(
        !srv_b.emit_session_lost(Epoch::new(7)),
        "r31 closed session must not emit Session.Lost",
    )?;
    let mut srv_v1 = establish_v1_at::<S>(7, SessionRole::APPLICATION)?;
    check_true(
        !srv_v1.emit_session_lost(Epoch::new(7)),
        "r31 v1 session must not emit Session.Lost",
    )?;
    check_eq(srv_v1.queued_events(), 0, "r31 v1 queued events")?;

    // Fresh restarted instance advertises strictly newer Welcome.epoch.
    let (_srv_next, epoch_next, _) = establish_v2_at::<S>(8, SessionRole::APPLICATION)?;
    check_eq(epoch_next, Epoch::new(8), "r31 restarted epoch 8")?;
    Ok(())
}

pub fn check_client_r31<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut client = new_v2_client::<C>(false);
    let mut srv1 = S::new_session(v2_config_epoch(7), SessionRole::APPLICATION);
    client_establish(&mut srv1, &mut client, PROTOCOL_MAJOR, 2)?;

    let s_frame = client
        .build_create_surface(id(2)?)
        .ok_or_else(|| "r31 create surface before Lost".to_string())?;
    client_drive_call(&mut srv1, &mut client, s_frame, 0, 0)?;

    // Negative: mismatched Session.Lost(epoch != Welcome.epoch) is dropped without closing.
    let wrong_lost = encode(
        ObjectId::SESSION,
        Message::Event(Event::SessionLost {
            epoch: Epoch::new(6),
        }),
    )?;
    check_eq(
        client.receive_event(&wrong_lost),
        ClientOutcome::Dropped,
        "r31 mismatched Session.Lost dropped",
    )?;
    check_true(
        client.is_open(),
        "r31 client remains open after mismatched Session.Lost",
    )?;
    check_eq(
        client.last_lost_epoch(),
        None,
        "r31 mismatched Session.Lost does not record lost epoch",
    )?;

    check_true(
        srv1.emit_session_lost(Epoch::new(7)),
        "r31 server emits Session.Lost(7)",
    )?;
    let lost_ev = srv1
        .pop_event()
        .ok_or_else(|| "r31 missing Lost event".to_string())?;
    check_eq(
        client.receive_event(&lost_ev),
        ClientOutcome::Accepted,
        "r31 client accepts Session.Lost(7)",
    )?;
    check_eq(
        client.last_lost_epoch(),
        Some(Epoch::new(7)),
        "r31 client records lost epoch",
    )?;
    check_true(!client.is_open(), "r31 client closes after Session.Lost")?;
    check_true(
        client.build_create_surface(id(3)?).is_none(),
        "r31 lost/closed client refuses further requests",
    )?;

    // Hand off to reconnect on epoch 8.
    client.begin_reconnect();
    let mut srv2 = S::new_session(v2_config_epoch(8), SessionRole::APPLICATION);
    client_establish(&mut srv2, &mut client, PROTOCOL_MAJOR, 2)?;
    check_eq(
        client.welcome_epoch(),
        Some(Epoch::new(8)),
        "r31 client reconnected to epoch 8",
    )?;
    check_true(client.is_open(), "r31 client open after reconnect")?;

    // Negative: Session.Lost(0) on v2 and Session.Lost(7) on v1 close client without adopting 0.
    let mut srv_neg = S::new_session(v2_config_epoch(8), SessionRole::APPLICATION);
    let mut c_neg = new_v2_client::<C>(false);
    client_establish(&mut srv_neg, &mut c_neg, PROTOCOL_MAJOR, 2)?;
    let zero_lost = raw_frame(ObjectId::SESSION.get(), session_evt::LOST, &[0, 0]);
    check_eq(
        c_neg.receive_event(&zero_lost),
        ClientOutcome::Closed,
        "r31 v2 client rejects Session.Lost(0)",
    )?;
    check_eq(
        c_neg.last_lost_epoch(),
        None,
        "r31 v2 client must not adopt epoch=0",
    )?;

    let mut srv_v1 = S::new_session(v2_config_epoch(8), SessionRole::APPLICATION);
    let mut c_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut c_v1, PROTOCOL_MAJOR, 1)?;
    let lost_v1 = encode(
        ObjectId::SESSION,
        Message::Event(Event::SessionLost {
            epoch: Epoch::new(8),
        }),
    )?;
    check_eq(
        c_v1.receive_event(&lost_v1),
        ClientOutcome::Closed,
        "r31 v1 client rejects Session.Lost",
    )?;
    check_true(!c_v1.is_open(), "r31 v1 client closed")?;
    Ok(())
}

// =========================================================================
// Requirement 32: Reconnect handshake, advancing epoch, non-regressing next_id
// =========================================================================

pub fn check_server_r32<S: ServerConformanceV2>() -> Result<(), String> {
    // Epoch 1 allocates IDs up to k = 5.
    let (mut srv1, e1, _) = establish_v2_at::<S>(1, SessionRole::APPLICATION)?;
    check_eq(e1, Epoch::new(1), "r32 epoch 1")?;
    let _surf1 = create_surface_v2(&mut srv1, 2)?;
    let _buf1 = create_buffer(&mut srv1, 3, 4, 4, PixelFormat::Xrgb8888)?;
    let _view1 = create_app_view(&mut srv1, 4, id(2)?)?;
    let _seat1 = bind_seat(&mut srv1, 5)?;
    let last_k = 5_u32;
    srv1.close();

    // Fresh epoch 2 server accepts CreateSurface(id = k + 1, queued_before = 0) and Commit(seq = 1).
    let (mut srv2, e2, _) = establish_v2_at::<S>(2, SessionRole::APPLICATION)?;
    check_eq(e2, Epoch::new(2), "r32 epoch 2")?;
    check_eq(
        srv2.queued_request_count(),
        0,
        "r32 fresh server queued_before=0",
    )?;
    let surf2 = create_surface_v2(&mut srv2, last_k + 1)?;
    let buf2 = create_buffer(&mut srv2, last_k + 2, 4, 4, PixelFormat::Xrgb8888)?;
    let _view2 = create_app_view(&mut srv2, last_k + 3, surf2)?;
    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 4, 4));
    let commit = encode(
        surf2,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 1,
            buffer: buf2,
            damage: dmg,
            trace: 1,
        }),
    )?;
    let step = srv2.send_request(&commit, 0, 0);
    check_true(!step.closed, "r32 Commit(seq=1) accepted")?;

    // Negative: duplicate Hello on established epoch 2 session triggers StateViolation(71).
    let dup_hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: srv2.queued_request_count(),
            major: PROTOCOL_MAJOR,
            session_version: 2,
        }),
    )?;
    expect_violation(
        &mut srv2,
        &dup_hello,
        ViolationReason::StateViolation,
        "r32 duplicate Hello triggers StateViolation(71)",
    )
}

pub fn check_client_r32<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv1 = S::new_session(v2_config_epoch(2), SessionRole::APPLICATION);
    let mut client = new_v2_client::<C>(false);
    client_establish(&mut srv1, &mut client, PROTOCOL_MAJOR, 2)?;
    let desc = BufferDesc::new(4, 4, 16, PixelFormat::Xrgb8888).map_err(|e| format!("{e:?}"))?;
    let f_s1 = client
        .build_create_surface(id(2)?)
        .ok_or_else(|| "r32 epoch 1 CreateSurface".to_string())?;
    client_drive_call(&mut srv1, &mut client, f_s1, 0, 0)?;
    let f_b1 = client
        .build_create_buffer(id(3)?, desc)
        .ok_or_else(|| "r32 epoch 1 CreateBuffer".to_string())?;
    client_drive_call(&mut srv1, &mut client, f_b1, 1, 64)?;
    let f_v1 = client
        .build_create_app_view(id(4)?, id(2)?)
        .ok_or_else(|| "r32 epoch 1 CreateAppView".to_string())?;
    client_drive_call(&mut srv1, &mut client, f_v1, 0, 0)?;
    let last_k = 4_u32;

    // Negative: client rejects Welcome with epoch=0, equal epoch=2, or regressed epoch=1.
    for bad_epoch in [0_u64, 2, 1] {
        let mut c_try = new_v2_client::<C>(false);
        let mut s_init = S::new_session(v2_config_epoch(2), SessionRole::APPLICATION);
        client_establish(&mut s_init, &mut c_try, PROTOCOL_MAJOR, 2)?;
        c_try.begin_reconnect();
        let bad_welcome = encode(
            ObjectId::SESSION,
            Message::Event(Event::Welcome {
                epoch: Epoch::new(bad_epoch),
                formats: kosmo_proto::FormatSet::ALL,
                output_width: 800,
                output_height: 480,
                session_version: 2,
                interfaces: kosmo_proto::InterfaceList::new(),
            }),
        )?;
        check_eq(
            c_try.receive_reply(&bad_welcome),
            ClientOutcome::Closed,
            "r32 stale/zero Welcome rejected",
        )?;
        check_eq(
            c_try.welcome_epoch(),
            Some(Epoch::new(2)),
            "r32 stale Welcome must not overwrite epoch",
        )?;
        check_true(!c_try.is_open(), "r32 client stays closed on bad Welcome")?;
    }

    // Positive: reconnect onto epoch 3 resets queued_sent=0 and enforces non-regressing next_id = k + 1.
    client.begin_reconnect();
    check_eq(client.queued_sent(), 0, "r32 queued_sent reset to 0")?;
    check_eq(
        client.next_id(),
        last_k + 1,
        "r32 next_id equals prev_last_id + 1",
    )?;
    let mut srv2 = S::new_session(v2_config_epoch(3), SessionRole::APPLICATION);
    client_establish(&mut srv2, &mut client, PROTOCOL_MAJOR, 2)?;
    check_eq(
        client.welcome_epoch(),
        Some(Epoch::new(3)),
        "r32 epoch advanced to 3",
    )?;

    // Regressed ID <= k is rejected locally by the client.
    check_true(
        client.build_create_surface(id(last_k)?).is_none(),
        "r32 regressed ID refused locally",
    )?;

    // Fresh IDs k+1, k+2, k+3 and Commit(seq=1) succeed cleanly.
    let s2 = id(last_k + 1)?;
    let b2 = id(last_k + 2)?;
    let v2 = id(last_k + 3)?;
    let f_s2 = client
        .build_create_surface(s2)
        .ok_or_else(|| "r32 CreateSurface(k+1)".to_string())?;
    client_drive_call(&mut srv2, &mut client, f_s2, 0, 0)?;
    let f_b2 = client
        .build_create_buffer(b2, desc)
        .ok_or_else(|| "r32 CreateBuffer(k+2)".to_string())?;
    client_drive_call(&mut srv2, &mut client, f_b2, 1, 64)?;
    let f_v2 = client
        .build_create_app_view(v2, s2)
        .ok_or_else(|| "r32 CreateAppView(k+3)".to_string())?;
    client_drive_call(&mut srv2, &mut client, f_v2, 0, 0)?;
    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 4, 4));
    let f_c = client
        .build_commit_v2(s2, 1, b2, dmg, 1)
        .ok_or_else(|| "r32 Commit(seq=1)".to_string())?;
    let step = srv2.send_request(&f_c, 0, 0);
    check_true(!step.closed, "r32 post-reconnect Commit(seq=1) ok")?;
    Ok(())
}

// =========================================================================
// Requirement 33: Old-epoch object handle rejection (all 7 core types)
// =========================================================================

pub fn check_server_r33<S: ServerConformanceV2>() -> Result<(), String> {
    // Epoch 1 creates all 7 object types at IDs 2..=8.
    let (mut srv1, _, _) = establish_v2_at::<S>(1, SessionRole::APPLICATION)?;
    let seat1 = bind_seat(&mut srv1, 2)?;
    let kb1 = get_keyboard(&mut srv1, seat1, 3)?;
    let buf1 = create_buffer(&mut srv1, 4, 4, 4, PixelFormat::Xrgb8888)?;
    let surf1 = create_surface_v2(&mut srv1, 5)?;
    let view1 = create_app_view(&mut srv1, 6, surf1)?;
    let fc1 = request_frame_v2(&mut srv1, surf1, 7)?;
    let fb1 = request_feedback_v2(&mut srv1, surf1, 8, 1)?;
    let _ = (kb1, buf1, view1, fc1, fb1);
    srv1.close();

    // Positive: epoch 2 allocates all 7 types at IDs 9..=15 (> 8) and round-trips cleanly.
    let (mut srv2, _, _) = establish_v2_at::<S>(2, SessionRole::APPLICATION)?;
    let seat2 = bind_seat(&mut srv2, 9)?;
    let _kb2 = get_keyboard(&mut srv2, seat2, 10)?;
    let buf2 = create_buffer(&mut srv2, 11, 4, 4, PixelFormat::Xrgb8888)?;
    let surf2 = create_surface_v2(&mut srv2, 12)?;
    let view2 = create_app_view(&mut srv2, 13, surf2)?;
    let _fc2 = request_frame_v2(&mut srv2, surf2, 14)?;
    let fb2 = request_feedback_v2(&mut srv2, surf2, 15, 1)?;
    check_true(
        srv2.configure_view(view2, 32, 32),
        "r33 epoch 2 Configure view",
    )?;
    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 4, 4));
    let commit = encode(
        surf2,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 1,
            buffer: buf2,
            damage: dmg,
            trace: 5,
        }),
    )?;
    check_true(
        !srv2.send_request(&commit, 0, 0).closed,
        "r33 epoch 2 Commit",
    )?;
    check_true(srv2.latch_and_complete(surf2), "r33 epoch 2 latch/release")?;
    check_true(
        srv2.emit_presentation_presented(fb2, 1, 1000, 5),
        "r33 epoch 2 Presented",
    )?;
    let evs = drain_events(&mut srv2);
    check_true(evs.len() >= 3, "r33 Configure + BufferReleased + Presented")?;

    // Negative: direct wire request for each of the 7 epoch-1 IDs (2..=8) triggers UnknownObject(68).
    let stale_requests: Vec<(&str, ObjectId, Request)> = vec![
        ("Seat(2)", id(2)?, Request::SeatDestroy),
        ("Keyboard(3)", id(3)?, Request::KeyboardDestroy),
        ("Buffer(4)", id(4)?, Request::BufferDestroy),
        ("Surface(5)", id(5)?, Request::SurfaceDestroy),
        ("AppView(6)", id(6)?, Request::AppViewDestroy),
        ("FrameCredit(7)", id(7)?, Request::FrameCreditDestroy),
        (
            "PresentationFeedback(8)",
            id(8)?,
            Request::PresentationFeedbackDestroy,
        ),
    ];
    for (label, old_obj, req) in stale_requests {
        let (mut srv_neg, _, _) = establish_v2_at::<S>(2, SessionRole::APPLICATION)?;
        // Also populate epoch-2 handles (> 8) so the server has live objects of every kind.
        let s2 = bind_seat(&mut srv_neg, 9)?;
        let _k2 = get_keyboard(&mut srv_neg, s2, 10)?;
        let _b2 = create_buffer(&mut srv_neg, 11, 4, 4, PixelFormat::Xrgb8888)?;
        let sf2 = create_surface_v2(&mut srv_neg, 12)?;
        let _v2 = create_app_view(&mut srv_neg, 13, sf2)?;
        let _fc2 = request_frame_v2(&mut srv_neg, sf2, 14)?;
        let _fb2 = request_feedback_v2(&mut srv_neg, sf2, 15, 1)?;
        let frame = encode(old_obj, Message::Request(req))?;
        expect_violation(
            &mut srv_neg,
            &frame,
            ViolationReason::UnknownObject,
            &format!("r33 old epoch-1 {label} must trigger UnknownObject(68)"),
        )?;
    }
    Ok(())
}

pub fn check_client_r33<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv1 = S::new_session(v2_config_epoch(1), SessionRole::APPLICATION);
    let mut client = new_v2_client::<C>(false);
    client_establish(&mut srv1, &mut client, PROTOCOL_MAJOR, 2)?;
    let desc = BufferDesc::new(4, 4, 16, PixelFormat::Xrgb8888).map_err(|e| format!("{e:?}"))?;

    let seat1 = id(2)?;
    let kb1 = id(3)?;
    let buf1 = id(4)?;
    let surf1 = id(5)?;
    let view1 = id(6)?;
    let fc1 = id(7)?;
    let fb1 = id(8)?;

    let f = client
        .build_bind(InterfaceId::Seat.number(), seat1)
        .ok_or_else(|| "r33 bind seat1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;
    let f = client
        .build_get_keyboard(seat1, kb1)
        .ok_or_else(|| "r33 get_keyboard kb1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;
    let f = client
        .build_create_buffer(buf1, desc)
        .ok_or_else(|| "r33 create_buffer buf1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 1, 64)?;
    let f = client
        .build_create_surface(surf1)
        .ok_or_else(|| "r33 create_surface surf1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;
    let f = client
        .build_create_app_view(view1, surf1)
        .ok_or_else(|| "r33 create_app_view view1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;
    let f = client
        .build_request_frame(surf1, fc1)
        .ok_or_else(|| "r33 request_frame fc1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;
    let f = client
        .build_request_feedback(surf1, fb1, 1)
        .ok_or_else(|| "r33 request_feedback fb1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;

    // Session.Lost closes epoch 1 client.
    check_true(srv1.emit_session_lost(Epoch::new(1)), "r33 emit Lost")?;
    let lost = srv1
        .pop_event()
        .ok_or_else(|| "r33 missing Lost event".to_string())?;
    check_eq(
        client.receive_event(&lost),
        ClientOutcome::Accepted,
        "r33 client receives Lost",
    )?;
    for old_id in [seat1, kb1, buf1, surf1, view1, fc1, fb1] {
        check_true(
            client.build_destroy(old_id).is_none(),
            "r33 old closed client refuses destroy on epoch 1 handle",
        )?;
    }

    // Reconnect onto epoch 2.
    client.begin_reconnect();
    let mut srv2 = S::new_session(v2_config_epoch(2), SessionRole::APPLICATION);
    client_establish(&mut srv2, &mut client, PROTOCOL_MAJOR, 2)?;
    check_eq(client.next_id(), 9, "r33 next_id advances past 8")?;

    // Negative: all 7 epoch 1 handles are rejected locally on the new client (0 frames emitted).
    for old_id in [seat1, kb1, buf1, surf1, view1, fc1, fb1] {
        check_true(
            client.build_destroy(old_id).is_none(),
            "r33 new client rejects old epoch 1 handle locally",
        )?;
    }
    check_true(
        client.build_get_keyboard(seat1, id(9)?).is_none(),
        "r33 new client rejects old Seat handle locally",
    )?;
    check_true(
        client.build_create_app_view(id(9)?, surf1).is_none(),
        "r33 new client rejects old Surface handle locally",
    )?;
    check_eq(
        srv2.queued_request_count(),
        0,
        "r33 zero wire frames sent for old handles",
    )?;

    // Positive: newly allocated handles 9..=15 round-trip Configure, Commit, Released, Presented.
    let seat2 = id(9)?;
    let kb2 = id(10)?;
    let buf2 = id(11)?;
    let surf2 = id(12)?;
    let view2 = id(13)?;
    let fc2 = id(14)?;
    let fb2 = id(15)?;

    let f = client
        .build_bind(InterfaceId::Seat.number(), seat2)
        .ok_or_else(|| "r33 bind seat2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_get_keyboard(seat2, kb2)
        .ok_or_else(|| "r33 get_keyboard kb2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_create_buffer(buf2, desc)
        .ok_or_else(|| "r33 create_buffer buf2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 1, 64)?;
    let f = client
        .build_create_surface(surf2)
        .ok_or_else(|| "r33 create_surface surf2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_create_app_view(view2, surf2)
        .ok_or_else(|| "r33 create_app_view view2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_request_frame(surf2, fc2)
        .ok_or_else(|| "r33 request_frame fc2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_request_feedback(surf2, fb2, 1)
        .ok_or_else(|| "r33 request_feedback fb2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;

    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 4, 4));
    let f_commit = client
        .build_commit_v2(surf2, 1, buf2, dmg, 42)
        .ok_or_else(|| "r33 build_commit_v2".to_string())?;
    check_true(!srv2.send_request(&f_commit, 0, 0).closed, "r33 commit ok")?;
    check_true(srv2.latch_and_complete(surf2), "r33 latch ok")?;
    check_true(
        srv2.emit_presentation_presented(fb2, 1, 2000, 42),
        "r33 presented ok",
    )?;
    for ev in drain_events(&mut srv2) {
        check_eq(
            client.receive_event(&ev),
            ClientOutcome::Accepted,
            "r33 client accepts epoch 2 events",
        )?;
    }
    check_true(
        client.is_buffer_writable(buf2),
        "r33 epoch 2 buffer released back to writable",
    )?;
    Ok(())
}

// =========================================================================
// Requirement 34: Post-reconnect old-epoch keyboard event filtering
// =========================================================================

pub fn check_server_r34<S: ServerConformanceV2>() -> Result<(), String> {
    let (mut srv2, e2, _) = establish_v2_at::<S>(2, SessionRole::APPLICATION)?;
    check_eq(e2, Epoch::new(2), "r34 epoch 2")?;
    let seat2 = bind_v2(&mut srv2, InterfaceId::Seat, 6, 2)?;
    let kb2 = id(7)?;
    let req = encode(
        seat2,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: srv2.queued_request_count(),
            new_id: kb2,
            version: 2,
        }),
    )?;
    expect_reply_ok(srv2.send_request(&req, 0, 0), "r34 GetKeyboard v2")?;
    let surf2 = create_surface_v2(&mut srv2, 8)?;
    let view2 = create_app_view(&mut srv2, 9, surf2)?;
    let _ = drain_events(&mut srv2);

    srv2.set_focus(Some(view2));
    check_true(
        srv2.send_key_traced(sample_key(KeyAction::Press, 'x', 100), 11),
        "r34 send Press",
    )?;
    srv2.set_focus(None);

    let evs = drain_events(&mut srv2);
    check_eq(
        evs.len(),
        4,
        "r34 exact 4 events: Enter + Key(Press) + Key(synthetic Release) + Leave",
    )?;
    let mut decoded_evs = Vec::with_capacity(4);
    for bytes in evs {
        let (_obj, msg) = decode_with_interface(&bytes, InterfaceId::Keyboard, 2, Direction::Event)
            .map_err(|e| format!("r34 decode keyboard event: {e:?}"))?;
        decoded_evs.push(msg);
    }
    match decoded_evs.first() {
        Some(Message::Event(Event::KeyboardEnter {
            surface,
            epoch,
            focus_gen,
        })) => {
            check_eq(*surface, surf2, "r34[0] Enter surface")?;
            check_eq(*epoch, Epoch::new(2), "r34[0] Enter epoch=2")?;
            check_eq(*focus_gen, FocusGen::new(1), "r34[0] restarted FocusGen(1)")?;
        }
        other => return Err(format!("r34[0] expected KeyboardEnter, got {other:?}")),
    }
    match decoded_evs.get(1) {
        Some(Message::Event(Event::KeyboardKeyV2 {
            surface,
            epoch,
            focus_gen,
            event,
            trace,
        })) => {
            check_eq(*surface, surf2, "r34[1] Key Press surface")?;
            check_eq(*epoch, Epoch::new(2), "r34[1] Key Press epoch=2")?;
            check_eq(*focus_gen, FocusGen::new(1), "r34[1] Key Press FocusGen(1)")?;
            check_eq(event.action, KeyAction::Press, "r34[1] Press action")?;
            check_true(!event.synthetic, "r34[1] Press not synthetic")?;
            check_eq(*trace, 11, "r34[1] Press trace")?;
        }
        other => {
            return Err(format!(
                "r34[1] expected KeyboardKeyV2 Press, got {other:?}"
            ));
        }
    }
    match decoded_evs.get(2) {
        Some(Message::Event(Event::KeyboardKeyV2 {
            surface,
            epoch,
            focus_gen,
            event,
            ..
        })) => {
            check_eq(*surface, surf2, "r34[2] synthetic Release surface")?;
            check_eq(*epoch, Epoch::new(2), "r34[2] synthetic Release epoch=2")?;
            check_eq(
                *focus_gen,
                FocusGen::new(1),
                "r34[2] synthetic Release FocusGen(1)",
            )?;
            check_eq(event.action, KeyAction::Release, "r34[2] Release action")?;
            check_true(event.synthetic, "r34[2] Release must be synthetic")?;
        }
        other => {
            return Err(format!(
                "r34[2] expected KeyboardKeyV2 synthetic Release, got {other:?}"
            ));
        }
    }
    match decoded_evs.get(3) {
        Some(Message::Event(Event::KeyboardLeave {
            surface,
            epoch,
            focus_gen,
        })) => {
            check_eq(*surface, surf2, "r34[3] Leave surface")?;
            check_eq(*epoch, Epoch::new(2), "r34[3] Leave epoch=2")?;
            check_eq(*focus_gen, FocusGen::new(1), "r34[3] Leave FocusGen(1)")?;
        }
        other => return Err(format!("r34[3] expected KeyboardLeave, got {other:?}")),
    }
    Ok(())
}

pub fn check_client_r34<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv1 = S::new_session(v2_config_epoch(1), SessionRole::APPLICATION);
    let mut client = new_v2_client::<C>(false);
    client_establish(&mut srv1, &mut client, PROTOCOL_MAJOR, 2)?;
    let f = client
        .build_create_surface(id(2)?)
        .ok_or_else(|| "r34 surf1".to_string())?;
    client_drive_call(&mut srv1, &mut client, f, 0, 0)?;

    client.begin_reconnect();
    let mut srv2 = S::new_session(v2_config_epoch(2), SessionRole::APPLICATION);
    client_establish(&mut srv2, &mut client, PROTOCOL_MAJOR, 2)?;
    let seat2 = id(3)?;
    let kb2 = id(4)?;
    let surf2 = id(5)?;
    let f = client
        .build_bind(InterfaceId::Seat.number(), seat2)
        .ok_or_else(|| "r34 seat2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_get_keyboard(seat2, kb2)
        .ok_or_else(|| "r34 kb2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;
    let f = client
        .build_create_surface(surf2)
        .ok_or_else(|| "r34 surf2".to_string())?;
    client_drive_call(&mut srv2, &mut client, f, 0, 0)?;

    // Positive: epoch 2 Enter + KeyV2 deliver cleanly.
    let enter2 = encode(
        kb2,
        Message::Event(Event::KeyboardEnter {
            surface: surf2,
            epoch: Epoch::new(2),
            focus_gen: FocusGen::new(1),
        }),
    )?;
    check_eq(
        client.receive_event(&enter2),
        ClientOutcome::Accepted,
        "r34 accept epoch 2 Enter",
    )?;
    check_eq(
        client.focused_surface(),
        Some(surf2),
        "r34 focused surface set",
    )?;
    let key2 = encode(
        kb2,
        Message::Event(Event::KeyboardKeyV2 {
            surface: surf2,
            epoch: Epoch::new(2),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyAction::Press, 'k', 200),
            trace: 9,
        }),
    )?;
    check_eq(
        client.receive_event(&key2),
        ClientOutcome::Accepted,
        "r34 accept epoch 2 KeyV2",
    )?;
    let accepted_before = client.accepted_keyboard_events();
    let pressed_before = client.pressed_keys().to_vec();

    // Negative: stale epoch 1 Enter, KeyV2, and Leave yield 0 accepted events and preserve focus/keys.
    for stale in [
        Event::KeyboardEnter {
            surface: surf2,
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
        },
        Event::KeyboardKeyV2 {
            surface: surf2,
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyAction::Release, 'k', 250),
            trace: 10,
        },
        Event::KeyboardLeave {
            surface: surf2,
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
        },
    ] {
        let frame = encode(kb2, Message::Event(stale))?;
        check_eq(
            client.receive_event(&frame),
            ClientOutcome::Dropped,
            "r34 drop stale epoch 1 keyboard event",
        )?;
    }
    check_eq(
        client.accepted_keyboard_events(),
        accepted_before,
        "r34 stale epoch events increment 0",
    )?;
    check_eq(
        client.focused_surface(),
        Some(surf2),
        "r34 focus unchanged after stale epoch Leave",
    )?;
    check_eq(
        client.pressed_keys(),
        pressed_before.as_slice(),
        "r34 pressed keys unchanged after stale epoch Release",
    )?;

    // Also verify v1 KeyboardKey stale epoch filtering on a v1 reconnect.
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(2)),
        SessionRole::APPLICATION,
    );
    let mut c_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut c_v1, PROTOCOL_MAJOR, 1)?;
    let f = c_v1
        .build_bind(InterfaceId::Seat.number(), id(2)?)
        .ok_or_else(|| "r34 v1 seat".to_string())?;
    client_drive_call(&mut srv_v1, &mut c_v1, f, 0, 0)?;
    let f = c_v1
        .build_get_keyboard(id(2)?, id(3)?)
        .ok_or_else(|| "r34 v1 kb".to_string())?;
    client_drive_call(&mut srv_v1, &mut c_v1, f, 0, 0)?;
    let f = c_v1
        .build_create_surface(id(4)?)
        .ok_or_else(|| "r34 v1 surf".to_string())?;
    client_drive_call(&mut srv_v1, &mut c_v1, f, 0, 0)?;
    let stale_v1_key = encode(
        id(3)?,
        Message::Event(Event::KeyboardKey {
            surface: id(4)?,
            epoch: Epoch::new(1),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyAction::Press, 'z', 300),
        }),
    )?;
    check_eq(
        c_v1.receive_event(&stale_v1_key),
        ClientOutcome::Dropped,
        "r34 drop stale epoch 1 v1 KeyboardKey",
    )?;
    check_eq(
        c_v1.accepted_keyboard_events(),
        0,
        "r34 zero accepted v1 stale events",
    )?;

    // Finally deliver epoch 2 Leave cleanly.
    let leave2 = encode(
        kb2,
        Message::Event(Event::KeyboardLeave {
            surface: surf2,
            epoch: Epoch::new(2),
            focus_gen: FocusGen::new(1),
        }),
    )?;
    check_eq(
        client.receive_event(&leave2),
        ClientOutcome::Accepted,
        "r34 accept epoch 2 Leave",
    )?;
    check_eq(client.focused_surface(), None, "r34 focus cleared on Leave")?;
    Ok(())
}

// =========================================================================
// Requirement 35: Server epoch equality adoption & zero restart leaks
// =========================================================================

pub fn check_server_r35<S: ServerConformanceV2>() -> Result<(), String> {
    // Positive: instances configured with epoch 1 and epoch 5 advertise exact epochs without
    // self-incrementing across sessions and release all objects/obligations on close.
    for target_epoch in [1_u64, 5_u64] {
        let (mut s_a, e_a, _) = establish_v2_at::<S>(target_epoch, SessionRole::APPLICATION)?;
        let (mut s_b, e_b, _) = establish_v2_at::<S>(target_epoch, SessionRole::SHELL)?;
        check_eq(e_a, Epoch::new(target_epoch), "r35 session A exact epoch")?;
        check_eq(e_b, Epoch::new(target_epoch), "r35 session B exact epoch")?;

        let buf = create_buffer(&mut s_a, 2, 4, 4, PixelFormat::Xrgb8888)?;
        let surf = create_surface_v2(&mut s_a, 3)?;
        let _view = create_app_view(&mut s_a, 4, surf)?;
        let mut dmg = DamageRectList::new();
        let _ = dmg.push(RawDamageRect::new(0, 0, 4, 4));
        let commit = encode(
            surf,
            Message::Request(Request::SurfaceCommitV2 {
                seq: 1,
                buffer: buf,
                damage: dmg,
                trace: 1,
            }),
        )?;
        check_true(
            !s_a.send_request(&commit, 0, 0).closed,
            "r35 pending commit",
        )?;
        check_true(
            s_a.live_child_objects() >= 3,
            "r35 live objects before close",
        )?;

        s_a.close();
        check_eq(s_a.live_child_objects(), 0, "r35 0 live objects on close")?;
        check_eq(
            s_a.pending_release_obligations(),
            0,
            "r35 0 pending obligations on close",
        )?;
        s_b.close();
    }

    // Negative 1: zero epoch is clamped/never advertised as 0.
    let (mut srv_zero, e_zero, _) = establish_v2_at::<S>(0, SessionRole::APPLICATION)?;
    check_true(e_zero.get() != 0, "r35 zero epoch clamped to non-zero")?;
    srv_zero.close();

    // Negative 2: pre-restart object ID triggers UnknownObject(68).
    let (mut srv_obj, _, _) = establish_v2_at::<S>(5, SessionRole::APPLICATION)?;
    let stale_destroy = encode(id(2)?, Message::Request(Request::SurfaceDestroy))?;
    expect_violation(
        &mut srv_obj,
        &stale_destroy,
        ViolationReason::UnknownObject,
        "r35 pre-restart ID triggers UnknownObject(68)",
    )?;

    // Negative 3: queued_before > 0 on first call of restarted instance triggers StateViolation(71).
    let (mut srv_qb, _, _) = establish_v2_at::<S>(5, SessionRole::APPLICATION)?;
    let bad_qb = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: 1,
            new_id: id(2)?,
            version: 2,
        }),
    )?;
    expect_violation(
        &mut srv_qb,
        &bad_qb,
        ViolationReason::StateViolation,
        "r35 non-zero queued_before on fresh restart triggers StateViolation(71)",
    )
}

// =========================================================================
// Requirement 36: Privileged shell reconnect re-auth & non-shell denial
// =========================================================================

pub fn check_server_r36<S: ServerConformanceV2>() -> Result<(), String> {
    // Epoch 1 shell session binds ShellManager(2) and creates ShellSurface(4).
    let (mut srv1, _, has_shell1) = establish_v2_at::<S>(1, SessionRole::SHELL)?;
    check_true(has_shell1, "r36 epoch 1 shell offered")?;
    let mgr1 = bind_v2(&mut srv1, InterfaceId::ShellManager, 2, 2)?;
    let surf1 = create_surface_v2(&mut srv1, 3)?;
    let ss1 = id(4)?;
    let create_ss1 = encode(
        mgr1,
        Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: srv1.queued_request_count(),
            new_id: ss1,
            version: 2,
            surface: surf1,
            role: ShellSurfaceRole::StatusBar,
        })),
    )?;
    expect_reply_ok(
        srv1.send_request(&create_ss1, 0, 0),
        "r36 epoch 1 ShellSurface",
    )?;
    srv1.close();

    // Positive: epoch 2 shell session re-receives ShellManager v2, re-binds & places with IDs > 4.
    let (mut srv2, _, has_shell2) = establish_v2_at::<S>(2, SessionRole::SHELL)?;
    check_true(has_shell2, "r36 epoch 2 shell re-offered")?;
    let mgr2 = bind_v2(&mut srv2, InterfaceId::ShellManager, 5, 2)?;
    let surf2 = create_surface_v2(&mut srv2, 6)?;
    let ss2 = id(7)?;
    let create_ss2 = encode(
        mgr2,
        Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: srv2.queued_request_count(),
            new_id: ss2,
            version: 2,
            surface: surf2,
            role: ShellSurfaceRole::StatusBar,
        })),
    )?;
    expect_reply_ok(
        srv2.send_request(&create_ss2, 0, 0),
        "r36 epoch 2 ShellSurface",
    )?;
    let place2 = encode(
        ss2,
        Message::Request(Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: srv2.queued_request_count(),
            layer: ShellLayer::Shell,
            output_id: 0,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        })),
    )?;
    expect_reply_ok(
        srv2.send_request(&place2, 0, 0),
        "r36 epoch 2 SetPlacementV2",
    )?;

    // Old epoch 1 shell handles fail with UnknownObject(68) on epoch 2 server.
    let old_shell_req = encode(
        ss1,
        Message::Request(Request::Shell(ShellRequest::DestroySurface)),
    )?;
    expect_violation(
        &mut srv2,
        &old_shell_req,
        ViolationReason::UnknownObject,
        "r36 old epoch 1 ShellSurface triggers UnknownObject(68)",
    )?;

    // Negative: application session reconnecting on epoch 2 omits ShellManager and receives
    // PermissionDenied(3) on Bind(0x0100) while remaining established.
    let (mut srv_app, _, app_has_shell) = establish_v2_at::<S>(2, SessionRole::APPLICATION)?;
    check_true(!app_has_shell, "r36 app session omits ShellManager")?;
    let bind_shell = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: id(5)?,
        }),
    )?;
    let step = srv_app.send_request(&bind_shell, 0, 0);
    expect_reply_err(
        step,
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::ShellManager.number())),
        false,
        "r36 app Bind(0x0100) denied without closing session",
    )?;
    let _surf_ok = create_surface_v2(&mut srv_app, 5)?;
    Ok(())
}

pub fn check_client_r36<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    // Shell client epoch 1 binds ShellManager(2), Surface(3), ShellSurface(4).
    let mut srv1 = S::new_session(v2_config_epoch(1), SessionRole::SHELL);
    let mut shell_client = new_v2_client::<C>(true);
    client_establish(&mut srv1, &mut shell_client, PROTOCOL_MAJOR, 2)?;
    let mgr1 = id(2)?;
    let surf1 = id(3)?;
    let ss1 = id(4)?;
    let f = shell_client
        .build_bind(InterfaceId::ShellManager.number(), mgr1)
        .ok_or_else(|| "r36 bind mgr1".to_string())?;
    client_drive_call(&mut srv1, &mut shell_client, f, 0, 0)?;
    let f = shell_client
        .build_create_surface(surf1)
        .ok_or_else(|| "r36 surf1".to_string())?;
    client_drive_call(&mut srv1, &mut shell_client, f, 0, 0)?;
    let f = shell_client
        .build_create_shell_surface(mgr1, ss1, surf1, ShellSurfaceRole::StatusBar)
        .ok_or_else(|| "r36 ss1".to_string())?;
    client_drive_call(&mut srv1, &mut shell_client, f, 0, 0)?;

    // Reconnect shell client onto epoch 2.
    shell_client.begin_reconnect();
    let mut srv2 = S::new_session(v2_config_epoch(2), SessionRole::SHELL);
    client_establish(&mut srv2, &mut shell_client, PROTOCOL_MAJOR, 2)?;
    check_eq(
        shell_client.next_id(),
        5,
        "r36 shell next_id advances past 4",
    )?;

    // Old epoch 1 shell handles fail locally (None, 0 wire frames).
    check_true(
        shell_client.build_destroy(mgr1).is_none(),
        "r36 old ShellManager rejected locally",
    )?;
    check_true(
        shell_client.build_destroy(ss1).is_none(),
        "r36 old ShellSurface rejected locally",
    )?;
    check_true(
        shell_client
            .build_shell_request(
                mgr1,
                ShellRequest::ActivateView {
                    queued_before: 0,
                    view_id: 1,
                },
            )
            .is_none(),
        "r36 old ShellManager request rejected locally",
    )?;

    // Re-bind and place with IDs > 4.
    let mgr2 = id(5)?;
    let surf2 = id(6)?;
    let ss2 = id(7)?;
    let f = shell_client
        .build_bind(InterfaceId::ShellManager.number(), mgr2)
        .ok_or_else(|| "r36 bind mgr2".to_string())?;
    client_drive_call(&mut srv2, &mut shell_client, f, 0, 0)?;
    let f = shell_client
        .build_create_surface(surf2)
        .ok_or_else(|| "r36 surf2".to_string())?;
    client_drive_call(&mut srv2, &mut shell_client, f, 0, 0)?;
    let f = shell_client
        .build_create_shell_surface(mgr2, ss2, surf2, ShellSurfaceRole::StatusBar)
        .ok_or_else(|| "r36 ss2".to_string())?;
    client_drive_call(&mut srv2, &mut shell_client, f, 0, 0)?;
    let f = shell_client
        .build_shell_request(
            ss2,
            ShellRequest::SetPlacementV2 {
                queued_before: shell_client.queued_sent(),
                layer: ShellLayer::Shell,
                output_id: 0,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            },
        )
        .ok_or_else(|| "r36 place2".to_string())?;
    client_drive_call(&mut srv2, &mut shell_client, f, 0, 0)?;

    // Negative: non-shell application client reconnecting on epoch 2 is not offered ShellManager.
    let mut srv_app = S::new_session(v2_config_epoch(2), SessionRole::APPLICATION);
    let mut app_client = new_v2_client::<C>(true);
    client_establish(&mut srv_app, &mut app_client, PROTOCOL_MAJOR, 2)?;
    check_true(
        app_client
            .build_bind(InterfaceId::ShellManager.number(), id(2)?)
            .is_none(),
        "r36 app client refuses Bind(0x0100) when unoffered",
    )?;
    let raw_bind = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: id(2)?,
        }),
    )?;
    let step = srv_app.send_request(&raw_bind, 0, 0);
    expect_reply_err(
        step,
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::ShellManager.number())),
        false,
        "r36 app raw Bind(0x0100) denied",
    )?;
    check_true(app_client.is_open(), "r36 app client stays open")?;
    Ok(())
}
