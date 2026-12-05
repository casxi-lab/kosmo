//! Buffer conformance checks (requirements 6..=8).

use kosmo_proto::{
    CallError, DamageRectList, Message, ObjectId, PROTOCOL_MAJOR, Request, SessionRole,
    ViolationReason,
};
use kosmo_types::PixelFormat;

use super::{
    check_eq, check_true, client_drive_call, client_establish, create_app_view, create_buffer,
    create_surface, default_config, drain_events, encode, establish_server, expect_reply_err,
    expect_violation, id,
};
use crate::harness::{ClientConformance, ServerConformance};

/// Requirement 6 (Server): CreateBuffer validation and quotas.
pub fn check_server_r06<S: ServerConformance>() -> Result<(), String> {
    let mut cfg = default_config();
    cfg.formats = kosmo_proto::FormatSet::EMPTY.with(PixelFormat::Rgba8Premul);
    cfg.quotas.max_buffers = 1;
    cfg.quotas.max_buffer_bytes = 256;
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    // Invalid BufferDesc (width = 0) -> InvalidArgument(5).
    let bad_desc = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: 0,
            new_id: id(2)?,
            version: 1,
            width: 0,
            height: 4,
            stride: 16,
            format: PixelFormat::Rgba8Premul,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_desc, 1, 64),
        CallError::InvalidArgument,
        None,
        false,
        "CreateBuffer width=0",
    )?;

    // Format not in Welcome.formats -> InvalidArgument(5).
    let bad_fmt = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: 0,
            new_id: id(2)?,
            version: 1,
            width: 4,
            height: 4,
            stride: 8,
            format: PixelFormat::Rgb565,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_fmt, 1, 64),
        CallError::InvalidArgument,
        None,
        false,
        "CreateBuffer disallowed format",
    )?;

    // Attached memory object count != 1 -> InvalidArgument(5).
    let valid_4x4 = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: 0,
            new_id: id(2)?,
            version: 1,
            width: 4,
            height: 4,
            stride: 16,
            format: PixelFormat::Rgba8Premul,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&valid_4x4, 0, 0),
        CallError::InvalidArgument,
        None,
        false,
        "CreateBuffer 0 memory objects",
    )?;
    expect_reply_err(
        srv.send_request(&valid_4x4, 2, 128),
        CallError::InvalidArgument,
        None,
        false,
        "CreateBuffer 2 memory objects",
    )?;

    // Memory object smaller than stride * height (64 bytes) -> InvalidArgument(5).
    expect_reply_err(
        srv.send_request(&valid_4x4, 1, 63),
        CallError::InvalidArgument,
        None,
        false,
        "CreateBuffer undersized memory object",
    )?;

    // Exceeding max_buffer_bytes (256) -> QuotaExceeded(4) detail = 4 (BufferBytes).
    let too_many_bytes = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: 0,
            new_id: id(2)?,
            version: 1,
            width: 10,
            height: 8,
            stride: 40,
            format: PixelFormat::Rgba8Premul,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&too_many_bytes, 1, 320),
        CallError::QuotaExceeded,
        Some(4),
        false,
        "CreateBuffer exceeds max_buffer_bytes",
    )?;

    // Valid buffer uses 1 slot, next buffer exceeds max_buffers (1) -> QuotaExceeded(4) detail = 3.
    let _b1 = create_buffer(&mut srv, 2, 4, 4, PixelFormat::Rgba8Premul)?;
    let second_buf = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            width: 4,
            height: 4,
            stride: 16,
            format: PixelFormat::Rgba8Premul,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&second_buf, 1, 64),
        CallError::QuotaExceeded,
        Some(3),
        false,
        "CreateBuffer exceeds max_buffers",
    )?;
    Ok(())
}

/// Requirement 7 (Server): Writable -> Committed -> Released -> Writable and read-cursor gating.
pub fn check_server_r07<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let surf = create_surface(&mut srv, 2)?;
    let _view = create_app_view(&mut srv, 3, surf)?;
    let _ = drain_events(&mut srv); // drain Configure
    let buf = create_buffer(&mut srv, 4, 4, 4, PixelFormat::Rgba8Premul)?;

    check_true(srv.is_buffer_writable(buf), "buffer starts Writable")?;
    let commit1 = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    check_true(
        !srv.send_request(&commit1, 0, 0).closed,
        "commit 1 accepted",
    )?;
    check_true(!srv.is_buffer_writable(buf), "buffer is Committed")?;

    // Latch and complete queues Buffer.Released(1) without client consuming it yet.
    check_true(srv.latch_and_complete(surf), "latch_and_complete")?;
    check_true(
        !srv.is_buffer_writable(buf),
        "buffer stays non-Writable until client consumes Released",
    )?;

    // Reusing the buffer before consuming Released is StateViolation(71).
    let mut srv_reuse = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let s2 = create_surface(&mut srv_reuse, 2)?;
    let _v2 = create_app_view(&mut srv_reuse, 3, s2)?;
    let _ = drain_events(&mut srv_reuse);
    let b2 = create_buffer(&mut srv_reuse, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let c1 = encode(
        s2,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: b2,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv_reuse.send_request(&c1, 0, 0);
    let _ = srv_reuse.latch_and_complete(s2);
    let c2 = encode(
        s2,
        Message::Request(Request::SurfaceCommit {
            seq: 2,
            buffer: b2,
            damage: DamageRectList::new(),
        }),
    )?;
    expect_violation(
        &mut srv_reuse,
        &c2,
        ViolationReason::StateViolation,
        "re-committing before consuming Released",
    )?;

    // On the original server, consuming Released makes the buffer Writable again.
    let rel = srv
        .pop_event()
        .ok_or_else(|| "missing Released event".to_string())?;
    let (obj, evt) = super::decode_iface_event(&rel, kosmo_proto::InterfaceId::Buffer)?;
    check_eq(obj, buf, "Released object")?;
    check_eq(
        evt,
        kosmo_proto::Event::BufferReleased { commit_seq: 1 },
        "Released payload",
    )?;
    check_true(
        srv.is_buffer_writable(buf),
        "buffer Writable after Released consumed",
    )?;
    Ok(())
}

/// Requirement 7 (Client): Buffer becomes non-writable on Commit until Released is processed.
pub fn check_client_r07<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let buf = id(4)?;
    let r1 = client
        .build_create_surface(surf)
        .ok_or_else(|| "build_create_surface".to_string())?;
    client_drive_call(&mut srv, &mut client, r1, 0, 0)?;
    let r2 = client
        .build_create_app_view(view, surf)
        .ok_or_else(|| "build_create_app_view".to_string())?;
    client_drive_call(&mut srv, &mut client, r2, 0, 0)?;
    let desc = kosmo_types::BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul)
        .map_err(|err| format!("BufferDesc: {err:?}"))?;
    let r3 = client
        .build_create_buffer(buf, desc)
        .ok_or_else(|| "build_create_buffer".to_string())?;
    client_drive_call(&mut srv, &mut client, r3, 1, 64)?;
    check_true(
        client.is_buffer_writable(buf),
        "client buffer starts Writable",
    )?;

    let commit = client
        .build_commit(surf, 1, buf, DamageRectList::new())
        .ok_or_else(|| "build_commit".to_string())?;
    client_drive_call(&mut srv, &mut client, commit, 0, 0)?;
    check_true(
        !client.is_buffer_writable(buf),
        "client marks buffer busy after Commit",
    )?;

    check_true(srv.latch_and_complete(surf), "server latch_and_complete")?;
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_true(
        client.is_buffer_writable(buf),
        "client marks buffer Writable after Released",
    )?;
    Ok(())
}

/// Requirement 8 (Server): Latch BufferFault(72) and Writable-only Buffer.Destroy refund.
pub fn check_server_r08<S: ServerConformance>() -> Result<(), String> {
    let mut cfg = default_config();
    cfg.quotas.max_buffers = 1;
    cfg.quotas.max_buffer_bytes = 64 + 800 * 480 * 4;
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    let surf = create_surface(&mut srv, 2)?;
    let _view = create_app_view(&mut srv, 3, surf)?;
    let _ = drain_events(&mut srv);
    let buf = create_buffer(&mut srv, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    check_eq(srv.used_buffer_count(), 1, "used_buffer_count after create")?;

    // Commit and test Buffer.Destroy while Committed -> StateViolation(71).
    let commit = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv.send_request(&commit, 0, 0);

    let mut srv_fault = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let sf = create_surface(&mut srv_fault, 2)?;
    let _vf = create_app_view(&mut srv_fault, 3, sf)?;
    let _ = drain_events(&mut srv_fault);
    let bf = create_buffer(&mut srv_fault, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let cf = encode(
        sf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: bf,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv_fault.send_request(&cf, 0, 0);
    // Latch copy fault emits BufferFault(72) and closes session.
    check_true(srv_fault.latch_with_fault(sf), "latch_with_fault")?;
    check_true(srv_fault.is_closed(), "session closed after BufferFault")?;
    let mut got_fault = false;
    while let Some(ev) = srv_fault.pop_event() {
        if let Ok(kosmo_proto::Event::Violation {
            reason: ViolationReason::BufferFault,
            object,
            ..
        }) = super::decode_session_event(&ev)
            && object == bf.get()
        {
            got_fault = true;
        }
    }
    check_true(got_fault, "Violation(BufferFault) emitted with buffer ID")?;

    // Trying to destroy committed buffer on `srv` -> StateViolation(71).
    let destroy_buf = encode(buf, Message::Request(Request::BufferDestroy))?;
    expect_violation(
        &mut srv,
        &destroy_buf,
        ViolationReason::StateViolation,
        "Buffer.Destroy while Committed",
    )?;

    // Writable Buffer.Destroy succeeds and refunds count + bytes quotas.
    let mut srv2 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let b1 = create_buffer(&mut srv2, 2, 4, 4, PixelFormat::Rgba8Premul)?;
    let d1 = encode(b1, Message::Request(Request::BufferDestroy))?;
    check_true(
        !srv2.send_request(&d1, 0, 0).closed,
        "Writable Buffer.Destroy",
    )?;
    check_eq(srv2.used_buffer_count(), 0, "used_buffer_count refunded")?;
    let _b2 = create_buffer(&mut srv2, 3, 4, 4, PixelFormat::Rgba8Premul)?;
    Ok(())
}
