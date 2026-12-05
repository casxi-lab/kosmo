//! Session conformance checks (requirements 1..=5).

use kosmo_proto::{
    CallError, Event, InterfaceId, Message, ObjectId, PROTOCOL_MAJOR, ReplyStatus, Request,
    SessionRole, ViolationReason, session_req,
};
use kosmo_types::{Epoch, PixelFormat};

use super::{
    bind_seat, check_eq, check_true, client_drive_call, client_establish, create_buffer,
    create_surface, decode_iface_event, decode_session_event, default_config, encode,
    establish_server, expect_reply_err, expect_violation, id, raw_frame,
};
use crate::harness::{ClientConformance, ClientOutcome, ServerConformance};

/// Requirement 1 (Server): Handshake major check & Welcome negotiation.
pub fn check_server_r01<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // Major != 0 returns VersionMismatch(1) with server major in detail and closes connection.
    let mut bad_server = S::new_session(cfg, SessionRole::APPLICATION);
    let bad_hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: 1,
            session_version: 1,
        }),
    )?;
    let step = bad_server.send_request(&bad_hello, 0, 0);
    expect_reply_err(
        step,
        CallError::VersionMismatch,
        Some(u32::from(PROTOCOL_MAJOR)),
        true,
        "Hello(major=1)",
    )?;
    check_true(
        bad_server.is_closed(),
        "session closed after VersionMismatch",
    )?;

    // Major == 0 negotiates session_version = min(client, server_max) in both directions.
    for (client_ver, expected_ver) in [(2_u32, 2_u32), (9_u32, cfg.max_session_version)] {
        let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
        let hello = encode(
            ObjectId::SESSION,
            Message::Request(Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: client_ver,
            }),
        )?;
        let step = srv.send_request(&hello, 0, 0);
        check_true(!step.closed, "Hello(major=0) keeps session open")?;
        let reply = step
            .reply
            .ok_or_else(|| "Hello missing Welcome reply".to_string())?;
        match decode_session_event(&reply)? {
            Event::Welcome {
                epoch,
                formats,
                output_width,
                output_height,
                session_version,
                interfaces,
            } => {
                check_eq(epoch, cfg.epoch, "Welcome.epoch")?;
                check_eq(formats, cfg.formats, "Welcome.formats")?;
                check_eq(output_width, cfg.output_width, "Welcome.output_width")?;
                check_eq(output_height, cfg.output_height, "Welcome.output_height")?;
                check_eq(session_version, expected_ver, "Welcome.session_version")?;
                for iface in InterfaceId::ALL {
                    check_eq(
                        interfaces.version_of(iface),
                        Some(cfg.max_version(iface)),
                        "Welcome.interfaces core entry",
                    )?;
                }
                check_eq(interfaces.len(), 6, "Welcome core interfaces count")?;
            }
            other => return Err(format!("expected Welcome, got {other:?}")),
        }
    }

    Ok(())
}

/// Requirement 1 (Client): Handshake Welcome negotiation and VersionMismatch close.
pub fn check_client_r01<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;
    check_true(client.is_open(), "client open after Welcome")?;
    check_eq(client.welcome_epoch(), Some(Epoch::new(7)), "client epoch")?;
    check_eq(client.session_version(), Some(2), "client session_version")?;

    // Major mismatch closes client cleanly.
    let mut srv_bad = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client_bad = C::new_client(2, [2; 6]);
    let hello = client_bad.build_hello(1, 1);
    let step = srv_bad.send_request(&hello, 0, 0);
    let reply = step
        .reply
        .ok_or_else(|| "missing VersionMismatch reply".to_string())?;
    let outcome = client_bad.receive_reply(&reply);
    check_eq(
        outcome,
        ClientOutcome::Closed,
        "client closes on VersionMismatch",
    )?;
    check_true(!client_bad.is_open(), "client closed flag")?;
    Ok(())
}

/// Requirement 2 (Server): Session lifecycle transitions and Bind negotiation.
pub fn check_server_r02<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // Non-Hello before Welcome triggers StateViolation(71).
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let early_bind = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: id(2)?,
        }),
    )?;
    expect_violation(
        &mut srv,
        &early_bind,
        ViolationReason::StateViolation,
        "Bind before Hello",
    )?;

    // Second Hello triggers StateViolation(71).
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let hello2 = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        }),
    )?;
    expect_violation(
        &mut srv,
        &hello2,
        ViolationReason::StateViolation,
        "second Hello",
    )?;

    // Bind tests on an established session.
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    // Higher than offered -> Unsupported(2), session stays open.
    let bind_high = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 9,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bind_high, 0, 0),
        CallError::Unsupported,
        Some(u32::from(InterfaceId::Seat.number())),
        false,
        "Bind version > offered",
    )?;

    // Reserved interface (7..=11) -> Unsupported(2).
    let bind_reserved = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: 7,
            version: 1,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bind_reserved, 0, 0),
        CallError::Unsupported,
        Some(7),
        false,
        "Bind reserved interface 7",
    )?;

    // Shell extension on APPLICATION role -> PermissionDenied(3).
    let bind_shell = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: 0x0100,
            version: 1,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bind_shell, 0, 0),
        CallError::PermissionDenied,
        Some(0x0100),
        false,
        "Bind shell extension without shell role",
    )?;

    // Offered but unbindable interface (Buffer = 2) -> InvalidArgument(5).
    let bind_buf = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Buffer.number(),
            version: 1,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bind_buf, 0, 0),
        CallError::InvalidArgument,
        None,
        false,
        "Bind unbindable Buffer",
    )?;

    // Bind with version == 0 -> OutOfRange(66) violation.
    let raw_zero_ver = raw_frame(
        ObjectId::SESSION.get(),
        session_req::BIND,
        &[0, 0, u32::from(InterfaceId::Seat.number()), 0, 2],
    );
    expect_violation(
        &mut srv,
        &raw_zero_ver,
        ViolationReason::OutOfRange,
        "Bind version 0",
    )?;
    Ok(())
}

/// Requirement 2 (Client): Bind negotiation & Violation handling.
pub fn check_client_r02<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2, 1, 2, 1, 1, 1]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    // Reserved interface 7 is absent from Welcome so client refuses to Bind it.
    check_true(
        client.build_bind(7, id(2)?).is_none(),
        "client skips unoffered reserved interface",
    )?;
    // Valid Seat Bind succeeds using negotiated version.
    let bind_seat_req = client
        .build_bind(InterfaceId::Seat.number(), id(2)?)
        .ok_or_else(|| "client failed to build Seat Bind".to_string())?;
    client_drive_call(&mut srv, &mut client, bind_seat_req, 0, 0)?;
    check_true(client.is_open(), "client open after Seat Bind")?;

    // Unbindable Buffer returns InvalidArgument, rolls back ID 3, and keeps client session open.
    let bad_buf_id = id(3)?;
    let bind_buf_req = client
        .build_bind(InterfaceId::Buffer.number(), bad_buf_id)
        .ok_or_else(|| "client failed to build Buffer Bind".to_string())?;
    let step = srv.send_request(&bind_buf_req, 0, 0);
    check_true(!step.closed, "server remains open on InvalidArgument")?;
    let reply = step
        .reply
        .ok_or_else(|| "missing Reply for Bind(Buffer)".to_string())?;
    match decode_session_event(&reply)? {
        Event::Reply {
            status: ReplyStatus::Error(CallError::InvalidArgument),
            ..
        } => {}
        other => {
            return Err(format!(
                "expected Reply::Error(InvalidArgument), got {other:?}"
            ));
        }
    }
    let outcome = client.receive_reply(&reply);
    check_eq(
        outcome,
        ClientOutcome::Accepted,
        "client accepts Class A InvalidArgument reply",
    )?;
    check_true(
        client.is_open(),
        "client remains open on Class A InvalidArgument",
    )?;
    check_true(
        client.build_destroy(bad_buf_id).is_none(),
        "failed Bind object ID 3 rolled back from client state",
    )?;
    check_true(
        !client.is_buffer_writable(bad_buf_id),
        "failed Bind object ID 3 not tracked as writable buffer",
    )?;

    // Receiving Violation closes client.
    let viol = encode(
        ObjectId::SESSION,
        Message::Event(Event::Violation {
            reason: ViolationReason::StateViolation,
            opcode: session_req::BIND,
            object: ObjectId::SESSION.get(),
        }),
    )?;
    let out = client.receive_event(&viol);
    check_eq(out, ClientOutcome::Closed, "client closes on Violation")?;
    check_true(!client.is_open(), "client closed after Violation")?;
    Ok(())
}

/// Requirement 3 (Server): Object ID rules, UnknownObject/WrongKind, queued_before ordering.
pub fn check_server_r03<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // BadNewId: new_id = 1 (session ID) or non-increasing or >= 2^31.
    for bad_id in [1_u32, 0x8000_0000_u32] {
        let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
        let req = encode(
            ObjectId::SESSION,
            Message::Request(Request::CreateSurface {
                queued_before: 0,
                new_id: id(bad_id)?,
                version: 1,
            }),
        )?;
        expect_violation(&mut srv, &req, ViolationReason::BadNewId, "BadNewId range")?;
    }

    // Non-increasing new_id.
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let _surf = create_surface(&mut srv, 5)?;
    let req_reuse = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: 0,
            new_id: id(5)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv,
        &req_reuse,
        ViolationReason::BadNewId,
        "reused new_id",
    )?;

    // UnknownObject on destroyed or never-created ID.
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let req_unknown = encode(id(99)?, Message::Request(Request::SurfaceDestroy))?;
    expect_violation(
        &mut srv,
        &req_unknown,
        ViolationReason::UnknownObject,
        "unknown target",
    )?;

    // WrongKind: CreateAppView referencing a Buffer as its surface (or Commit with a Surface as buffer).
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let buf = create_buffer(&mut srv, 2, 4, 4, PixelFormat::Rgba8Premul)?;
    let wrong_kind = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            surface: buf,
        }),
    )?;
    expect_violation(
        &mut srv,
        &wrong_kind,
        ViolationReason::WrongKind,
        "CreateAppView referencing Buffer as surface",
    )?;

    // queued_before mismatch -> StateViolation(71).
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let surf = create_surface(&mut srv, 2)?;
    let destroy = encode(surf, Message::Request(Request::SurfaceDestroy))?;
    let step = srv.send_request(&destroy, 0, 0);
    check_true(!step.closed, "SurfaceDestroy accepted")?;
    // Now queued_request_count is 1, sending queued_before = 0 must fail.
    let bad_q = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv,
        &bad_q,
        ViolationReason::StateViolation,
        "queued_before mismatch",
    )?;
    Ok(())
}

/// Requirement 3 (Client): Monotonic IDs and queued_before tracking.
pub fn check_client_r03<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let s1 = id(2)?;
    let create_s1 = client
        .build_create_surface(s1)
        .ok_or_else(|| "build_create_surface failed".to_string())?;
    client_drive_call(&mut srv, &mut client, create_s1, 0, 0)?;

    let destroy_s1 = client
        .build_destroy(s1)
        .ok_or_else(|| "build_destroy failed".to_string())?;
    client_drive_call(&mut srv, &mut client, destroy_s1, 0, 0)?;

    // Next call must carry queued_before = 1 (matching the queued Destroy).
    let s2 = id(3)?;
    let create_s2 = client
        .build_create_surface(s2)
        .ok_or_else(|| "build_create_surface s2 failed".to_string())?;
    client_drive_call(&mut srv, &mut client, create_s2, 0, 0)?;
    check_true(client.is_open(), "client kept queued_before in sync")?;
    Ok(())
}

/// Requirement 4 (Server): Ping serials strictly increase and Pong must match unacknowledged Ping.
pub fn check_server_r04<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    check_true(srv.send_ping(), "first send_ping")?;
    check_true(srv.send_ping(), "second send_ping")?;

    let ev1 = srv
        .pop_event()
        .ok_or_else(|| "missing Ping 1".to_string())?;
    let ev2 = srv
        .pop_event()
        .ok_or_else(|| "missing Ping 2".to_string())?;
    let serial1 = match decode_iface_event(&ev1, InterfaceId::Session)? {
        (_, Event::Ping { serial }) => serial,
        other => return Err(format!("expected Ping 1, got {other:?}")),
    };
    let serial2 = match decode_iface_event(&ev2, InterfaceId::Session)? {
        (_, Event::Ping { serial }) => serial,
        other => return Err(format!("expected Ping 2, got {other:?}")),
    };
    check_true(serial2 > serial1, "Ping serials strictly increase")?;

    // Valid Pong for serial1.
    let pong1 = encode(
        ObjectId::SESSION,
        Message::Request(Request::Pong { serial: serial1 }),
    )?;
    let step = srv.send_request(&pong1, 0, 0);
    check_true(!step.closed, "valid Pong accepted")?;

    // Duplicate Pong for serial1 triggers StateViolation(71).
    expect_violation(
        &mut srv,
        &pong1,
        ViolationReason::StateViolation,
        "duplicate Pong",
    )?;

    // Unissued Pong serial triggers StateViolation(71).
    let mut srv2 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let bad_pong = encode(
        ObjectId::SESSION,
        Message::Request(Request::Pong { serial: 999 }),
    )?;
    expect_violation(
        &mut srv2,
        &bad_pong,
        ViolationReason::StateViolation,
        "unknown Pong serial",
    )?;
    Ok(())
}

/// Requirement 4 (Client): Handles Ping and builds valid Pong.
pub fn check_client_r04<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    check_true(srv.send_ping(), "server Ping")?;
    let ev = srv.pop_event().ok_or_else(|| "missing Ping".to_string())?;
    let out = client.receive_event(&ev);
    check_eq(out, ClientOutcome::Accepted, "client accepts Ping")?;
    let serial = match client.last_accepted_event() {
        Some(Event::Ping { serial }) => serial,
        other => return Err(format!("expected last Ping, got {other:?}")),
    };
    let pong = client.build_pong(serial);
    let step = srv.send_request(&pong, 0, 0);
    check_true(!step.closed, "server accepts client Pong")?;
    Ok(())
}

/// Requirement 5 (Server): Session close releases all children/obligations; non-CreateBuffer memory object guard.
pub fn check_server_r05<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;

    // Attaching a memory object to CreateSurface returns InvalidArgument(5) and keeps session open.
    let bad_surf = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: 0,
            new_id: id(2)?,
            version: 1,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_surf, 1, 4096),
        CallError::InvalidArgument,
        None,
        false,
        "CreateSurface with attached memory object",
    )?;

    // Build full object tree with a committed buffer.
    let surf = create_surface(&mut srv, 2)?;
    let _view = super::create_app_view(&mut srv, 3, surf)?;
    let buf = create_buffer(&mut srv, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let seat = bind_seat(&mut srv, 5)?;
    let _kb = super::get_keyboard(&mut srv, seat, 6)?;
    let commit = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: kosmo_proto::DamageRectList::new(),
        }),
    )?;
    let step = srv.send_request(&commit, 0, 0);
    check_true(!step.closed, "SurfaceCommit accepted")?;
    check_true(srv.live_child_objects() >= 5, "children live before close")?;

    // Close session: all child objects released and pending release obligations lapse.
    srv.close();
    check_true(srv.is_closed(), "session closed")?;
    check_eq(
        srv.live_child_objects(),
        0,
        "live child objects after close",
    )?;
    check_eq(
        srv.pending_release_obligations(),
        0,
        "pending release obligations after close",
    )?;
    Ok(())
}

/// Requirement 5 (Client): Session close / Violation drops open state cleanly.
pub fn check_client_r05<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let req = client
        .build_create_surface(surf)
        .ok_or_else(|| "build_create_surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req, 0, 0)?;

    // Induce a server Violation by sending a raw bad Pong.
    let bad_pong = encode(
        ObjectId::SESSION,
        Message::Request(Request::Pong { serial: 777 }),
    )?;
    let _step = srv.send_request(&bad_pong, 0, 0);
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_true(!client.is_open(), "client closed after server Violation")?;
    Ok(())
}
