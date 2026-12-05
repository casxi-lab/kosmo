//! AppView conformance checks (requirements 12..=13).

use kosmo_proto::{
    CallError, DamageRectList, Event, InterfaceId, Message, ObjectId, PROTOCOL_MAJOR, Request,
    SessionRole,
};
use kosmo_types::{BufferDesc, PixelFormat};

use super::{
    check_eq, check_true, client_drive_call, client_establish, create_app_view, create_buffer,
    create_surface, decode_iface_event, decode_session_event, default_config, drain_events, encode,
    establish_server, expect_reply_err, id,
};
use crate::harness::{ClientConformance, ClientOutcome, ServerConformance};

/// Requirement 12 (Server): CreateAppView authorization, view/private-copy quotas, Configure before Reply.
pub fn check_server_r12<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // Non-application role -> PermissionDenied(3), detail = AppView (4).
    let mut srv_restricted = establish_server::<S>(cfg, SessionRole::RESTRICTED)?;
    let surf_r = create_surface(&mut srv_restricted, 2)?;
    let req_r = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            surface: surf_r,
        }),
    )?;
    expect_reply_err(
        srv_restricted.send_request(&req_r, 0, 0),
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::AppView.number())),
        false,
        "CreateAppView without application role",
    )?;

    // View quota exceeded -> QuotaExceeded(4), detail = 2 (Views).
    let mut cfg_view = default_config();
    cfg_view.quotas.max_views = 1;
    let mut srv_vq = establish_server::<S>(cfg_view, SessionRole::APPLICATION)?;
    let s1 = create_surface(&mut srv_vq, 2)?;
    let v1 = create_app_view(&mut srv_vq, 3, s1)?;
    // Configure must be queued in event queue BEFORE Reply was returned; verify Configure is present.
    let ev = srv_vq
        .pop_event()
        .ok_or_else(|| "missing Configure after CreateAppView".to_string())?;
    let (ev_obj, evt) = decode_iface_event(&ev, InterfaceId::AppView)?;
    check_eq(ev_obj, v1, "Configure object")?;
    check_eq(
        evt,
        Event::AppViewConfigure {
            width: cfg_view.output_width,
            height: cfg_view.output_height,
        },
        "Configure dimensions",
    )?;

    let s2 = create_surface(&mut srv_vq, 4)?;
    let req_vq = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(5)?,
            version: 1,
            surface: s2,
        }),
    )?;
    expect_reply_err(
        srv_vq.send_request(&req_vq, 0, 0),
        CallError::QuotaExceeded,
        Some(2),
        false,
        "CreateAppView exceeds max_views",
    )?;

    // Private-copy byte quota exceeded -> QuotaExceeded(4), detail = 4 (BufferBytes).
    let mut cfg_bytes = default_config();
    cfg_bytes.output_width = 100;
    cfg_bytes.output_height = 100;
    // One private copy = 100 * 100 * 4 = 40_000 bytes; allow 50_000 bytes total.
    cfg_bytes.quotas.max_buffer_bytes = 50_000;
    let mut srv_bq = establish_server::<S>(cfg_bytes, SessionRole::APPLICATION)?;
    let sb1 = create_surface(&mut srv_bq, 2)?;
    let _vb1 = create_app_view(&mut srv_bq, 3, sb1)?;
    let _ = drain_events(&mut srv_bq);
    let sb2 = create_surface(&mut srv_bq, 4)?;
    let req_bq = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(5)?,
            version: 1,
            surface: sb2,
        }),
    )?;
    expect_reply_err(
        srv_bq.send_request(&req_bq, 0, 0),
        CallError::QuotaExceeded,
        Some(4),
        false,
        "CreateAppView exceeds private-copy max_buffer_bytes",
    )?;

    // Verify Configure was already in queue at the exact moment CreateAppView returned Reply.
    let mut srv_order = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let so = create_surface(&mut srv_order, 2)?;
    let req_o = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            surface: so,
        }),
    )?;
    let step = srv_order.send_request(&req_o, 0, 0);
    check_true(step.reply.is_some(), "CreateAppView returned Reply")?;
    if let Some(reply) = step.reply {
        let _ = decode_session_event(&reply)?;
    }
    check_eq(
        srv_order.queued_events(),
        1,
        "Configure already enqueued when Reply is delivered",
    )?;
    Ok(())
}

/// Requirement 12 (Client): Receives initial Configure before Reply.
pub fn check_client_r12<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let r1 = client
        .build_create_surface(surf)
        .ok_or("build_create_surface")?;
    client_drive_call(&mut srv, &mut client, r1, 0, 0)?;
    let r2 = client
        .build_create_app_view(view, surf)
        .ok_or("build_create_app_view")?;
    let step = srv.send_request(&r2, 0, 0);
    check_true(!step.closed, "CreateAppView server stayed open")?;
    let reply = step
        .reply
        .ok_or_else(|| "missing Reply for CreateAppView".to_string())?;

    // Initial Configure must arrive and be accepted BEFORE CreateAppView Reply is processed.
    check_eq(
        client.last_configure(view),
        None,
        "no Configure before call",
    )?;
    let mut configure_count = 0usize;
    while let Some(ev) = srv.pop_event() {
        let outcome = client.receive_event(&ev);
        check_eq(
            outcome,
            ClientOutcome::Accepted,
            "client accepts initial Configure event before Reply",
        )?;
        if matches!(
            client.last_accepted_event(),
            Some(Event::AppViewConfigure { width, height })
                if width == cfg.output_width && height == cfg.output_height
        ) {
            configure_count += 1;
        }
    }
    check_eq(
        configure_count,
        1,
        "initial AppView.Configure delivered before CreateAppView Reply",
    )?;
    check_eq(
        client.last_configure(view),
        Some((cfg.output_width, cfg.output_height)),
        "client recorded initial Configure before Reply",
    )?;

    let reply_outcome = client.receive_reply(&reply);
    check_eq(
        reply_outcome,
        ClientOutcome::Accepted,
        "client accepts CreateAppView Reply after Configure",
    )?;
    check_true(client.is_open(), "client open after CreateAppView")?;
    Ok(())
}

/// Requirement 13 (Server): AppView.Destroy refunds quotas and mismatched buffer sizes are valid.
pub fn check_server_r13<S: ServerConformance>() -> Result<(), String> {
    let mut cfg = default_config();
    cfg.output_width = 100;
    cfg.output_height = 100;
    cfg.quotas.max_views = 1;
    cfg.quotas.max_buffer_bytes = 50_000;
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    let s1 = create_surface(&mut srv, 2)?;
    let v1 = create_app_view(&mut srv, 3, s1)?;
    let _ = drain_events(&mut srv);
    check_eq(srv.used_view_count(), 1, "used_view_count before destroy")?;
    check_eq(
        srv.used_buffer_bytes(),
        40_000,
        "private copy bytes charged",
    )?;

    // Commit a buffer with dimensions (16x16) differing from Configure (100x100) -> no error.
    let buf = create_buffer(&mut srv, 4, 16, 16, PixelFormat::Rgba8Premul)?;
    let commit = encode(
        s1,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    check_true(
        !srv.send_request(&commit, 0, 0).closed,
        "mismatched size Commit allowed",
    )?;
    check_true(srv.latch_and_complete(s1), "latch mismatched Commit")?;
    let _ = drain_events(&mut srv);

    // Destroy v1: refunds view and private copy byte quotas.
    let dv1 = encode(v1, Message::Request(Request::AppViewDestroy))?;
    check_true(!srv.send_request(&dv1, 0, 0).closed, "AppView.Destroy")?;
    check_eq(srv.used_view_count(), 0, "used_view_count refunded")?;
    check_eq(
        srv.used_buffer_bytes(),
        u64::from(16_u32 * 16 * 4),
        "private copy bytes refunded while client buffer stays",
    )?;

    // New surface & view fits again within quotas.
    let s2 = create_surface(&mut srv, 5)?;
    let _v2 = create_app_view(&mut srv, 6, s2)?;
    Ok(())
}

/// Requirement 13 (Client): Committing buffer whose size differs from Configure is valid.
pub fn check_client_r13<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let buf = id(4)?;
    let r = client.build_create_surface(surf).ok_or("create_surface")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_create_app_view(view, surf)
        .ok_or("create_app_view")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    // Buffer is 12x8 while Configure is 800x480.
    let desc =
        BufferDesc::new(12, 8, 48, PixelFormat::Rgba8Premul).map_err(|err| format!("{err:?}"))?;
    let r = client
        .build_create_buffer(buf, desc)
        .ok_or("create_buffer")?;
    client_drive_call(&mut srv, &mut client, r, 1, 12 * 8 * 4)?;

    let commit = client
        .build_commit(surf, 1, buf, DamageRectList::new())
        .ok_or("build_commit")?;
    client_drive_call(&mut srv, &mut client, commit, 0, 0)?;
    check_true(
        client.is_open(),
        "client stays open on mismatched Commit size",
    )?;
    Ok(())
}
