//! Surface conformance checks (requirements 9..=11).

use kosmo_proto::{
    DamageRectList, Event, InterfaceId, MAX_DAMAGE, Message, ObjectId, PROTOCOL_MAJOR,
    RawDamageRect, Request, SessionRole, ViolationReason, surface_req,
};
use kosmo_types::{BufferDesc, PixelFormat};

use super::{
    check_eq, check_true, client_drive_call, client_establish, create_app_view, create_buffer,
    create_surface, decode_iface_event, default_config, drain_events, encode, establish_server,
    expect_violation, id, raw_frame,
};
use crate::harness::{ClientConformance, ServerConformance};

/// Requirement 9 (Server): Surface role lifecycle NoRole -> AppView -> RoleLost.
pub fn check_server_r09<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // Commit on NoRole surface -> StateViolation(71).
    let mut srv1 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let s1 = create_surface(&mut srv1, 2)?;
    let b1 = create_buffer(&mut srv1, 3, 4, 4, PixelFormat::Rgba8Premul)?;
    let commit_no_role = encode(
        s1,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: b1,
            damage: DamageRectList::new(),
        }),
    )?;
    expect_violation(
        &mut srv1,
        &commit_no_role,
        ViolationReason::StateViolation,
        "Commit on NoRole surface",
    )?;

    // Second CreateAppView on surface with active AppView -> StateViolation(71).
    let mut srv2 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let s2 = create_surface(&mut srv2, 2)?;
    let _v2 = create_app_view(&mut srv2, 3, s2)?;
    let dup_view = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            surface: s2,
        }),
    )?;
    expect_violation(
        &mut srv2,
        &dup_view,
        ViolationReason::StateViolation,
        "second CreateAppView on surface",
    )?;

    // AppView.Destroy transitions surface to RoleLost; Commit or CreateAppView -> StateViolation(71).
    let mut srv3 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let s3 = create_surface(&mut srv3, 2)?;
    let v3 = create_app_view(&mut srv3, 3, s3)?;
    let b3 = create_buffer(&mut srv3, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let destroy_v3 = encode(v3, Message::Request(Request::AppViewDestroy))?;
    check_true(
        !srv3.send_request(&destroy_v3, 0, 0).closed,
        "AppView.Destroy",
    )?;
    let commit_lost = encode(
        s3,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: b3,
            damage: DamageRectList::new(),
        }),
    )?;
    expect_violation(
        &mut srv3,
        &commit_lost,
        ViolationReason::StateViolation,
        "Commit on RoleLost surface",
    )?;

    let mut srv4 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let s4 = create_surface(&mut srv4, 2)?;
    let v4 = create_app_view(&mut srv4, 3, s4)?;
    let destroy_v4 = encode(v4, Message::Request(Request::AppViewDestroy))?;
    let _ = srv4.send_request(&destroy_v4, 0, 0);
    let reattach = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: srv4.queued_request_count(),
            new_id: id(4)?,
            version: 1,
            surface: s4,
        }),
    )?;
    expect_violation(
        &mut srv4,
        &reattach,
        ViolationReason::StateViolation,
        "CreateAppView on RoleLost surface",
    )?;
    Ok(())
}

/// Requirement 10 (Server): Commit sequence ordering, bounded damage, and unread superseding.
pub fn check_server_r10<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let surf = create_surface(&mut srv, 2)?;
    let _view = create_app_view(&mut srv, 3, surf)?;
    let _ = drain_events(&mut srv);
    let b1 = create_buffer(&mut srv, 4, 10, 10, PixelFormat::Rgba8Premul)?;
    let b2 = create_buffer(&mut srv, 5, 10, 10, PixelFormat::Rgba8Premul)?;

    // Empty 0-rect damage is valid.
    let c1 = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: b1,
            damage: DamageRectList::new(),
        }),
    )?;
    check_true(
        !srv.send_request(&c1, 0, 0).closed,
        "empty damage Commit valid",
    )?;
    check_true(srv.latch_and_complete(surf), "latch empty damage")?;
    let _ = drain_events(&mut srv);

    // Zero-size and out-of-bounds rects are accepted on wire; damage clips/drops cleanly.
    let mut d1 = DamageRectList::new();
    let _ = d1.push(RawDamageRect::new(0, 0, 0, 5));
    let _ = d1.push(RawDamageRect::new(2, 2, 20, 20));
    let c2 = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 2,
            buffer: b1,
            damage: d1,
        }),
    )?;
    check_true(!srv.send_request(&c2, 0, 0).closed, "Commit seq=2 valid")?;

    // Unread superseding commit releases b1 immediately and merges damage.
    let mut d2 = DamageRectList::new();
    let _ = d2.push(RawDamageRect::new(0, 0, 3, 3));
    let c3 = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 3,
            buffer: b2,
            damage: d2,
        }),
    )?;
    check_true(
        !srv.send_request(&c3, 0, 0).closed,
        "superseding Commit seq=3 valid",
    )?;
    let ev = srv
        .pop_event()
        .ok_or_else(|| "expected immediate Released for superseded commit".to_string())?;
    let (obj, released) = decode_iface_event(&ev, InterfaceId::Buffer)?;
    check_eq(obj, b1, "superseded Released object")?;
    check_eq(
        released,
        Event::BufferReleased { commit_seq: 2 },
        "superseded Released commit_seq",
    )?;
    let merged = srv
        .pending_surface_damage(surf)
        .ok_or_else(|| "missing pending surface damage after supersede".to_string())?;
    check_true(
        merged.len() >= 2,
        "merged damage contains prior unread rects",
    )?;

    // MAX_DAMAGE (16) rectangles valid.
    check_true(srv.latch_and_complete(surf), "latch superseded commit")?;
    let _ = drain_events(&mut srv);
    let mut full_damage = DamageRectList::new();
    for i in 0..MAX_DAMAGE {
        let _ = full_damage.push(RawDamageRect::new(i as u32, 0, 1, 1));
    }
    let c4 = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 4,
            buffer: b1,
            damage: full_damage,
        }),
    )?;
    check_true(
        !srv.send_request(&c4, 0, 0).closed,
        "MAX_DAMAGE Commit valid",
    )?;

    // Non-increasing seq (4 again) -> StateViolation(71).
    let mut srv_seq = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let ss = create_surface(&mut srv_seq, 2)?;
    let _vs = create_app_view(&mut srv_seq, 3, ss)?;
    let bs = create_buffer(&mut srv_seq, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let cs1 = encode(
        ss,
        Message::Request(Request::SurfaceCommit {
            seq: 5,
            buffer: bs,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv_seq.send_request(&cs1, 0, 0);
    let _ = srv_seq.latch_and_complete(ss);
    let _ = drain_events(&mut srv_seq);
    let cs2 = encode(
        ss,
        Message::Request(Request::SurfaceCommit {
            seq: 5,
            buffer: bs,
            damage: DamageRectList::new(),
        }),
    )?;
    expect_violation(
        &mut srv_seq,
        &cs2,
        ViolationReason::StateViolation,
        "non-increasing Commit seq",
    )?;

    // > MAX_DAMAGE (17 rects) -> TooLong(65).
    let mut words = vec![6, 0, b2.get(), (MAX_DAMAGE + 1) as u32];
    for _ in 0..=MAX_DAMAGE {
        words.extend_from_slice(&[0, 0, 1, 1]);
    }
    let too_many_rects = raw_frame(surf.get(), surface_req::COMMIT, &words);
    expect_violation(
        &mut srv,
        &too_many_rects,
        ViolationReason::TooLong,
        "Commit > MAX_DAMAGE",
    )?;
    Ok(())
}

/// Requirement 10 (Client): Empty damage and superseding Released handling.
pub fn check_client_r10<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let b1 = id(4)?;
    let b2 = id(5)?;
    let r = client.build_create_surface(surf).ok_or("create_surface")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_create_app_view(view, surf)
        .ok_or("create_app_view")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let desc =
        BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).map_err(|err| format!("{err:?}"))?;
    let r = client
        .build_create_buffer(b1, desc)
        .ok_or("create_buffer b1")?;
    client_drive_call(&mut srv, &mut client, r, 1, 64)?;
    let r = client
        .build_create_buffer(b2, desc)
        .ok_or("create_buffer b2")?;
    client_drive_call(&mut srv, &mut client, r, 1, 64)?;

    // Empty damage commit followed by superseding commit on b2.
    let c1 = client
        .build_commit(surf, 1, b1, DamageRectList::new())
        .ok_or("build_commit c1")?;
    client_drive_call(&mut srv, &mut client, c1, 0, 0)?;
    check_true(!client.is_buffer_writable(b1), "b1 busy after c1")?;

    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 2, 2));
    let c2 = client
        .build_commit(surf, 2, b2, dmg)
        .ok_or("build_commit c2")?;
    client_drive_call(&mut srv, &mut client, c2, 0, 0)?;

    // Server immediately queued Released for b1, which client_drive_call consumed.
    check_true(
        client.is_buffer_writable(b1),
        "b1 writable after supersede Released",
    )?;
    check_true(!client.is_buffer_writable(b2), "b2 busy awaiting latch")?;
    Ok(())
}

/// Requirement 11 (Server): Surface.Destroy valid in any state, cascades AppView, releases pending buffers.
pub fn check_server_r11<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    // 1. Destroy in NoRole.
    let s_no_role = create_surface(&mut srv, 2)?;
    let d_no_role = encode(s_no_role, Message::Request(Request::SurfaceDestroy))?;
    check_true(
        !srv.send_request(&d_no_role, 0, 0).closed,
        "Destroy NoRole surface",
    )?;

    // 2. Destroy in RoleLost.
    let s_lost = create_surface(&mut srv, 3)?;
    let v_lost = create_app_view(&mut srv, 4, s_lost)?;
    let _ = drain_events(&mut srv);
    let dv = encode(v_lost, Message::Request(Request::AppViewDestroy))?;
    let _ = srv.send_request(&dv, 0, 0);
    let ds_lost = encode(s_lost, Message::Request(Request::SurfaceDestroy))?;
    check_true(
        !srv.send_request(&ds_lost, 0, 0).closed,
        "Destroy RoleLost surface",
    )?;

    // 3. Destroy in AppView with pending committed buffer cascades AppView & emits Released.
    let s_active = create_surface(&mut srv, 5)?;
    let v_active = create_app_view(&mut srv, 6, s_active)?;
    let _ = drain_events(&mut srv);
    let buf = create_buffer(&mut srv, 7, 4, 4, PixelFormat::Rgba8Premul)?;
    let commit = encode(
        s_active,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv.send_request(&commit, 0, 0);
    let ds_active = encode(s_active, Message::Request(Request::SurfaceDestroy))?;
    check_true(
        !srv.send_request(&ds_active, 0, 0).closed,
        "Destroy AppView surface",
    )?;

    let ev = srv
        .pop_event()
        .ok_or_else(|| "missing Released after Surface.Destroy".to_string())?;
    let (obj, released) = decode_iface_event(&ev, InterfaceId::Buffer)?;
    check_eq(obj, buf, "Released buffer after Surface.Destroy")?;
    check_eq(
        released,
        Event::BufferReleased { commit_seq: 1 },
        "Released seq after Surface.Destroy",
    )?;

    // Cascaded AppView is gone (targeting it gives UnknownObject(68)).
    let destroy_cascaded = encode(v_active, Message::Request(Request::AppViewDestroy))?;
    expect_violation(
        &mut srv,
        &destroy_cascaded,
        ViolationReason::UnknownObject,
        "cascaded AppView destroyed",
    )?;
    Ok(())
}
