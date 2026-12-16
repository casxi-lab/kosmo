//! Conformance checks for protocol v0 compatible v2 additions and privileged
//! shell extension v2 (requirements `19..=30`).

use kosmo_proto::{
    C_E, CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList,
    Direction, Event, InterfaceId, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN,
    MAX_CLIPBOARD_TYPES, MAX_FRAME, MAX_FRAME_V2, Message, ObjectId, ObjectTable, OutputTransform,
    PROTOCOL_MAJOR, ReplyStatus, Request, SEAT_CAP_KEYBOARD, SeatCapabilities, ServerConfig,
    SessionRole, ShellEvent, ShellLayer, ShellRequest, ShellSurfaceRole, ViolationReason,
    decode_event, decode_with_interface, decode_with_interface_and_limit, keyboard_evt, output_evt,
    seat_evt, session_evt, shell_manager_evt, shell_manager_req,
};
use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    NamedKey, PixelFormat,
};

use crate::checks::{
    check_eq, check_true, client_drive_call, client_establish, create_app_view, create_buffer,
    create_surface, drain_events, encode, establish_server, expect_reply_err, expect_reply_ok,
    expect_violation, id, raw_frame,
};
use crate::harness::{ClientConformanceV2, ClientOutcome, ServerConformance, ServerConformanceV2};

fn v2_config() -> ServerConfig {
    ServerConfig::v0_v2(Epoch::new(7))
}

fn establish_v2_server<S: ServerConformance>(role: SessionRole) -> Result<S, String> {
    let mut srv = S::new_session(v2_config(), role);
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
            session_version, ..
        }) => {
            check_eq(session_version, 2, "negotiated v2 session version")?;
            Ok(srv)
        }
        other => Err(format!("expected Welcome, got {other:?}")),
    }
}

fn establish_v1_on_v2_server<S: ServerConformance>(role: SessionRole) -> Result<S, String> {
    let mut srv = S::new_session(v2_config(), role);
    let hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        }),
    )?;
    let step = srv.send_request(&hello, 0, 0);
    check_true(!step.closed, "v1-on-v2 Hello stayed open")?;
    let reply = step
        .reply
        .ok_or_else(|| "v1-on-v2 Hello missing Welcome".to_string())?;
    let (_obj, msg) = decode_with_interface(&reply, InterfaceId::Session, 1, Direction::Event)
        .map_err(|err| format!("decode Welcome: {err:?}"))?;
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

fn new_v2_client_full<C: ClientConformanceV2>(shell: bool) -> C {
    let shell_vers = if shell { [2, 2] } else { [0, 0] };
    C::new_v2_client(2, [2, 1, 2, 2, 2, 2], [1; 5], shell_vers)
}

fn decode_iface_event_ver(
    bytes: &[u8],
    interface: InterfaceId,
    version: u32,
) -> Result<(ObjectId, Event), String> {
    let limit = if matches!(interface, InterfaceId::Clipboard) {
        MAX_FRAME_V2
    } else {
        MAX_FRAME
    };
    let (obj, msg) =
        decode_with_interface_and_limit(bytes, interface, version, Direction::Event, limit)
            .map_err(|err| format!("decode {interface:?} v{version} event: {err:?}"))?;
    match msg {
        Message::Event(evt) => Ok((obj, evt)),
        Message::Request(_) => Err("expected Event, decoded Request".to_string()),
    }
}

fn create_surface_ver<S: ServerConformance>(
    server: &mut S,
    new_id_raw: u32,
    version: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: server.queued_request_count(),
            new_id,
            version,
        }),
    )?;
    expect_reply_ok(server.send_request(&req, 0, 0), "CreateSurface")?;
    Ok(new_id)
}

fn bind_iface_ver<S: ServerConformance>(
    server: &mut S,
    iface: InterfaceId,
    new_id_raw: u32,
    version: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: server.queued_request_count(),
            interface: iface.number(),
            version,
            new_id,
        }),
    )?;
    expect_reply_ok(server.send_request(&req, 0, 0), "Bind")?;
    Ok(new_id)
}

fn sample_key(meaning: KeyMeaning, usage_id: u16) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage_id),
        meaning,
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        synthetic: false,
        time: MonoTime::from_nanos(1000),
    }
}

fn raw_frame_large(object: u32, opcode: u16, total_bytes: usize) -> Vec<u8> {
    let mut out = vec![0u8; total_bytes];
    if let Some(dst) = out.get_mut(0..4) {
        dst.copy_from_slice(&object.to_le_bytes());
    }
    if let Some(dst) = out.get_mut(4..6) {
        dst.copy_from_slice(&opcode.to_le_bytes());
    }
    if let Some(dst) = out.get_mut(6..8) {
        dst.copy_from_slice(&(total_bytes as u16).to_le_bytes());
    }
    out
}

/// Requirement 19 (Server): Session v2 frame limit (`8_192` B vs v1 `512` B) and reserved `Session.Lost`.
pub fn check_server_r19<S: ServerConformanceV2>() -> Result<(), String> {
    // Positive: v2 session accepts > 512 B clipboard snapshot and emits reserved Session.Lost(epoch != 0).
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let surf = create_surface_ver(&mut srv, 2, 2)?;
    let clip = bind_iface_ver(&mut srv, InterfaceId::Clipboard, 3, 1)?;
    let mut types = ClipboardTypeList::new();
    let mime =
        ClipboardTypeTag::from_str_checked("text/plain").map_err(|e| format!("mime tag: {e:?}"))?;
    types.push(mime).map_err(|e| format!("push mime: {e:?}"))?;
    let payload = ClipboardPayload::from_slice(&[0x5Au8; 600])
        .map_err(|e| format!("clipboard payload: {e:?}"))?;
    let set_req = encode(
        clip,
        Message::Request(Request::ClipboardSetSnapshot {
            queued_before: srv.queued_request_count(),
            focus_surface: surf,
            input_serial: 1,
            types,
            payload,
        }),
    )?;
    check_true(set_req.len() > MAX_FRAME, "v2 request exceeds 512 B")?;
    check_true(set_req.len() <= MAX_FRAME_V2, "v2 request within 8192 B")?;
    expect_reply_ok(srv.send_request(&set_req, 0, 0), "v2 >512 B SetSnapshot")?;
    let _ = drain_events(&mut srv);

    // Negative: Session.Lost(epoch = 0) rejected by server and decoder.
    check_true(
        !srv.emit_session_lost(Epoch::new(0)),
        "Session.Lost(epoch=0) rejected",
    )?;
    let zero_lost = raw_frame(ObjectId::SESSION.get(), session_evt::LOST, &[0, 0]);
    check_eq(
        decode_with_interface(&zero_lost, InterfaceId::Session, 2, Direction::Event),
        Err(ViolationReason::OutOfRange),
        "decode Session.Lost(epoch=0)",
    )?;

    // Positive: reserved Session.Lost(epoch = 7) still delivers when all C_E = 64 ordinary slots
    // are full (overflow entered).
    let out = bind_iface_ver(&mut srv, InterfaceId::Output, 4, 1)?;
    for idx in 0..C_E {
        check_true(
            srv.emit_output_done(out, (idx as u32) + 1),
            "fill ordinary queue slot before Session.Lost",
        )?;
    }
    check_true(
        !srv.emit_output_done(out, 999),
        "65th ordinary event enters overflow",
    )?;
    check_true(
        srv.emit_session_lost(Epoch::new(7)),
        "emit reserved Session.Lost during overflow",
    )?;
    let mut saw_lost = false;
    while let Some(ev) = srv.pop_event() {
        if let Ok((_obj, Event::SessionLost { epoch })) =
            decode_iface_event_ver(&ev, InterfaceId::Session, 2)
        {
            check_eq(epoch, Epoch::new(7), "Session.Lost payload")?;
            saw_lost = true;
        }
    }
    check_true(saw_lost, "reserved Session.Lost delivered during overflow")?;

    // Positive/Negative frame-limit boundaries using unknown opcode 0xFFFF (isolating frame-limit
    // enforcement from message-body length checks):
    // - v2 session: MAX_FRAME + 4 and exact MAX_FRAME_V2 pass the frame limit -> UnknownOperation(67)
    // - v2 session: MAX_FRAME_V2 + 4 exceeds the frame limit -> TooLong(65)
    let over_v1_on_v2 = raw_frame_large(ObjectId::SESSION.get(), 0xFFFF, MAX_FRAME + 4);
    expect_violation(
        &mut srv,
        &over_v1_on_v2,
        ViolationReason::UnknownOperation,
        "v2 session accepts MAX_FRAME+4 frame length (reaches opcode dispatch)",
    )?;
    let mut srv_v2_max = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let exact_v2_max = raw_frame_large(ObjectId::SESSION.get(), 0xFFFF, MAX_FRAME_V2);
    expect_violation(
        &mut srv_v2_max,
        &exact_v2_max,
        ViolationReason::UnknownOperation,
        "v2 session accepts exact MAX_FRAME_V2 length (reaches opcode dispatch)",
    )?;
    let mut srv_v2_over = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let too_big_v2 = raw_frame_large(ObjectId::SESSION.get(), 0xFFFF, MAX_FRAME_V2 + 4);
    expect_violation(
        &mut srv_v2_over,
        &too_big_v2,
        ViolationReason::TooLong,
        "v2 frame > MAX_FRAME_V2",
    )?;

    // Negative: v1 session (negotiated against v2-capable server) rejects Session.Lost and
    // rejects MAX_FRAME + 4 with TooLong(65) even for unknown opcode 0xFFFF.
    let mut srv_v1 = establish_v1_on_v2_server::<S>(SessionRole::APPLICATION)?;
    check_true(
        !srv_v1.emit_session_lost(Epoch::new(7)),
        "Session.Lost rejected on v1 session",
    )?;
    let lost_v1 = encode(
        ObjectId::SESSION,
        Message::Event(Event::SessionLost {
            epoch: Epoch::new(7),
        }),
    )?;
    check_eq(
        decode_with_interface(&lost_v1, InterfaceId::Session, 1, Direction::Event),
        Err(ViolationReason::UnknownOperation),
        "Session.Lost on Session v1",
    )?;
    let too_big_v1 = raw_frame_large(ObjectId::SESSION.get(), 0xFFFF, MAX_FRAME + 4);
    expect_violation(
        &mut srv_v1,
        &too_big_v1,
        ViolationReason::TooLong,
        "v1 frame > MAX_FRAME",
    )?;
    Ok(())
}

/// Requirement 19 (Client): Session v2 frame limit and `Session.Lost` handling.
pub fn check_client_r19<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;
    check_eq(client.session_version(), Some(2), "client session_version")?;

    let surf = id(2)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "build_create_surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;

    let clip = id(3)?;
    let req_c = client
        .build_bind(InterfaceId::Clipboard.number(), clip)
        .ok_or_else(|| "build_bind Clipboard".to_string())?;
    client_drive_call(&mut srv, &mut client, req_c, 0, 0)?;

    let mut types = ClipboardTypeList::new();
    types
        .push(ClipboardTypeTag::from_str_checked("text/plain").map_err(|e| format!("mime: {e:?}"))?)
        .map_err(|e| format!("push mime: {e:?}"))?;
    let payload =
        ClipboardPayload::from_slice(&[0x33u8; 600]).map_err(|e| format!("payload: {e:?}"))?;
    let req_set = client
        .build_clipboard_set_snapshot(clip, surf, 1, types, payload)
        .ok_or_else(|| "build_clipboard_set_snapshot".to_string())?;
    check_true(req_set.len() > MAX_FRAME, "client v2 frame > 512 B")?;
    client_drive_call(&mut srv, &mut client, req_set, 0, 0)?;

    check_true(srv.emit_session_lost(Epoch::new(7)), "emit Session.Lost")?;
    let ev = srv
        .pop_event()
        .ok_or_else(|| "missing Session.Lost".to_string())?;
    check_eq(
        client.receive_event(&ev),
        ClientOutcome::Accepted,
        "client accepts Session.Lost",
    )?;
    check_eq(
        client.last_lost_epoch(),
        Some(Epoch::new(7)),
        "client recorded lost epoch",
    )?;

    // Negative: Session.Lost(epoch = 0) closes v2 client.
    let zero_lost = raw_frame(ObjectId::SESSION.get(), session_evt::LOST, &[0, 0]);
    check_eq(
        client.receive_event(&zero_lost),
        ClientOutcome::Closed,
        "v2 client rejects Session.Lost(epoch=0)",
    )?;
    check_true(!client.is_open(), "v2 client closed on epoch=0")?;

    // Negative: Session.Lost on v1 client closes v1 client.
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let lost_frame = encode(
        ObjectId::SESSION,
        Message::Event(Event::SessionLost {
            epoch: Epoch::new(7),
        }),
    )?;
    check_eq(
        client_v1.receive_event(&lost_frame),
        ClientOutcome::Closed,
        "v1 client rejects Session.Lost",
    )?;
    Ok(())
}

/// Requirement 20 (Server): Reserved slots (`7..=11`, `17`) omitted from `Welcome` and `Bind -> Unsupported`.
pub fn check_server_r20<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        }),
    )?;
    let step = srv.send_request(&hello, 0, 0);
    let reply = step
        .reply
        .ok_or_else(|| "missing Welcome for r20".to_string())?;
    let (_obj, evt) = decode_iface_event_ver(&reply, InterfaceId::Session, 2)?;
    let interfaces = match evt {
        Event::Welcome { interfaces, .. } => interfaces,
        other => return Err(format!("expected Welcome, got {other:?}")),
    };
    for reserved in InterfaceId::RESERVED_CORE {
        check_eq(
            interfaces.version_of(reserved),
            None,
            "reserved slot omitted from Welcome",
        )?;
    }

    // Bind each reserved interface 7..=11 and 17 -> Unsupported(2, detail=iface), session stays open,
    // and last_client_id does NOT advance (same new_id = 2 reused across all 6 attempts and final Bind).
    let reused_id = id(2)?;
    for reserved in InterfaceId::RESERVED_CORE {
        let bind = encode(
            ObjectId::SESSION,
            Message::Request(Request::Bind {
                queued_before: 0,
                interface: reserved.number(),
                version: 1,
                new_id: reused_id,
            }),
        )?;
        expect_reply_err(
            srv.send_request(&bind, 0, 0),
            CallError::Unsupported,
            Some(u32::from(reserved.number())),
            false,
            "Bind reserved slot",
        )?;
        check_true(!srv.is_closed(), "session open after reserved Bind")?;
    }

    // Negative: targeting unbound reserved ID triggers UnknownObject(68).
    let mut srv_target = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let bind_17 = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Capture.number(),
            version: 1,
            new_id: reused_id,
        }),
    )?;
    expect_reply_err(
        srv_target.send_request(&bind_17, 0, 0),
        CallError::Unsupported,
        Some(u32::from(InterfaceId::Capture.number())),
        false,
        "Bind Capture(17)",
    )?;
    let stale_target = raw_frame(reused_id.get(), 0, &[]);
    expect_violation(
        &mut srv_target,
        &stale_target,
        ViolationReason::UnknownObject,
        "target unbound reserved ID",
    )?;

    // Positive: reusing new_id = 2 for valid Bind(Seat) succeeds (proving last_client_id unchanged).
    let _seat = bind_iface_ver(&mut srv, InterfaceId::Seat, 2, 2)?;
    let _ = drain_events(&mut srv);

    // Negative: Bind(interface = 0) -> OutOfRange(66) + close.
    let bind_zero_iface = raw_frame(ObjectId::SESSION.get(), 1, &[0, 0, 0, 1, 3]);
    expect_violation(
        &mut srv,
        &bind_zero_iface,
        ViolationReason::OutOfRange,
        "Bind(interface=0)",
    )?;

    // Negative: Bind(Capture, version = 0) -> OutOfRange(66) + close.
    let mut srv_ver0 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let bind_ver0 = raw_frame(
        ObjectId::SESSION.get(),
        1,
        &[0, 0, u32::from(InterfaceId::Capture.number()), 0, 2],
    );
    expect_violation(
        &mut srv_ver0,
        &bind_ver0,
        ViolationReason::OutOfRange,
        "Bind(version=0)",
    )?;
    Ok(())
}

/// Requirement 21 (Server): `Popup` (`12`) creation, `Reposition`/`Configure`/`Dismissed`, `Destroy` -> `RoleLost`.
pub fn check_server_r21<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let parent = create_surface_ver(&mut srv, 2, 2)?;
    let surf = create_surface_ver(&mut srv, 3, 2)?;

    // Negative: zero-area anchor/size returns InvalidArgument(5) without closing session.
    let bad_popup = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            surface: surf,
            parent,
            anchor_x: 10,
            anchor_y: 20,
            anchor_width: 0,
            anchor_height: 10,
            width: 100,
            height: 50,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_popup, 0, 0),
        CallError::InvalidArgument,
        None,
        false,
        "CreatePopup zero anchor_width",
    )?;

    // Positive: CreatePopup succeeds and enqueues Popup.Configure before Reply(Ok).
    let popup = id(4)?;
    let create_popup = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: popup,
            version: 1,
            surface: surf,
            parent,
            anchor_x: 10,
            anchor_y: 20,
            anchor_width: 30,
            anchor_height: 40,
            width: 120,
            height: 60,
        }),
    )?;
    expect_reply_ok(srv.send_request(&create_popup, 0, 0), "CreatePopup")?;
    let cfg_ev = srv
        .pop_event()
        .ok_or_else(|| "missing initial Popup.Configure".to_string())?;
    check_eq(
        decode_iface_event_ver(&cfg_ev, InterfaceId::Popup, 1)?,
        (
            popup,
            Event::PopupConfigure {
                x: 10,
                y: 20,
                width: 120,
                height: 60,
            },
        ),
        "initial Popup.Configure",
    )?;

    // Positive: Reposition succeeds (and zero-area Reposition returns InvalidArgument).
    let bad_repop = encode(
        popup,
        Message::Request(Request::PopupReposition {
            queued_before: 0,
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 0,
            height: 20,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_repop, 0, 0),
        CallError::InvalidArgument,
        None,
        false,
        "Popup.Reposition zero width",
    )?;
    let repop = encode(
        popup,
        Message::Request(Request::PopupReposition {
            queued_before: 0,
            anchor_x: 15,
            anchor_y: 25,
            anchor_width: 20,
            anchor_height: 20,
            width: 140,
            height: 80,
        }),
    )?;
    expect_reply_ok(srv.send_request(&repop, 0, 0), "Popup.Reposition")?;
    let repop_ev = srv
        .pop_event()
        .ok_or_else(|| "missing reposition Popup.Configure".to_string())?;
    check_eq(
        decode_iface_event_ver(&repop_ev, InterfaceId::Popup, 1)?,
        (
            popup,
            Event::PopupConfigure {
                x: 15,
                y: 25,
                width: 140,
                height: 80,
            },
        ),
        "repositioned Popup.Configure",
    )?;

    // Positive: committing to the live Popup surface succeeds before Popup.Destroy.
    let popup_buf = create_buffer(&mut srv, 5, 4, 4, PixelFormat::Rgba8Premul)?;
    let commit_live = encode(
        surf,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 1,
            buffer: popup_buf,
            damage: DamageRectList::new(),
            trace: 1,
        }),
    )?;
    check_true(
        !srv.send_request(&commit_live, 0, 0).closed,
        "Commit on live Popup surface",
    )?;
    check_true(srv.latch_and_complete(surf), "latch Popup commit")?;
    let _ = drain_events(&mut srv);

    // Positive: Popup.Dismissed and Popup.Destroy -> RoleLost.
    check_true(srv.emit_popup_dismissed(popup), "emit Popup.Dismissed")?;
    let dis_ev = srv
        .pop_event()
        .ok_or_else(|| "missing Popup.Dismissed".to_string())?;
    check_eq(
        decode_iface_event_ver(&dis_ev, InterfaceId::Popup, 1)?,
        (popup, Event::PopupDismissed),
        "Popup.Dismissed",
    )?;
    let destroy = encode(popup, Message::Request(Request::PopupDestroy))?;
    check_true(!srv.send_request(&destroy, 0, 0).closed, "Popup.Destroy")?;
    check_true(
        !srv.emit_popup_dismissed(popup),
        "no Popup.Dismissed after Destroy",
    )?;

    // Negative: Commit on RoleLost surface after Popup.Destroy -> StateViolation(71).
    let commit_lost = encode(
        surf,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 2,
            buffer: popup_buf,
            damage: DamageRectList::new(),
            trace: 2,
        }),
    )?;
    expect_violation(
        &mut srv,
        &commit_lost,
        ViolationReason::StateViolation,
        "Commit on RoleLost Popup surface",
    )?;

    // Negative: reusing RoleLost surface for a new Popup triggers StateViolation(71).
    let mut srv_reuse = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let p_r = create_surface_ver(&mut srv_reuse, 2, 2)?;
    let s_r = create_surface_ver(&mut srv_reuse, 3, 2)?;
    let pop_r = id(4)?;
    let create_r = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: pop_r,
            version: 1,
            surface: s_r,
            parent: p_r,
            anchor_x: 1,
            anchor_y: 1,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_reply_ok(
        srv_reuse.send_request(&create_r, 0, 0),
        "CreatePopup for reuse test",
    )?;
    let _ = drain_events(&mut srv_reuse);
    let dest_r = encode(pop_r, Message::Request(Request::PopupDestroy))?;
    check_true(
        !srv_reuse.send_request(&dest_r, 0, 0).closed,
        "Popup.Destroy for reuse",
    )?;
    let reuse = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: srv_reuse.queued_request_count(),
            new_id: id(5)?,
            version: 1,
            surface: s_r,
            parent: p_r,
            anchor_x: 1,
            anchor_y: 1,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_violation(
        &mut srv_reuse,
        &reuse,
        ViolationReason::StateViolation,
        "CreatePopup on RoleLost surface",
    )?;

    // Negative: CreatePopup on surface that already has an active AppView role -> StateViolation(71).
    let mut srv_roled = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let p_a = create_surface_ver(&mut srv_roled, 2, 2)?;
    let s_a = create_surface_ver(&mut srv_roled, 3, 2)?;
    let _av = create_app_view(&mut srv_roled, 4, s_a)?;
    let _ = drain_events(&mut srv_roled);
    let pop_on_av = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: id(5)?,
            version: 1,
            surface: s_a,
            parent: p_a,
            anchor_x: 1,
            anchor_y: 1,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_violation(
        &mut srv_roled,
        &pop_on_av,
        ViolationReason::StateViolation,
        "CreatePopup on surface already holding AppView role",
    )?;

    // Negative: unknown parent -> UnknownObject(68); non-surface parent -> WrongKind(69).
    let mut srv_unk = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s1 = create_surface_ver(&mut srv_unk, 2, 2)?;
    let unk_parent = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            surface: s1,
            parent: id(99)?,
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_violation(
        &mut srv_unk,
        &unk_parent,
        ViolationReason::UnknownObject,
        "CreatePopup unknown parent",
    )?;

    let mut srv_kind = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s2 = create_surface_ver(&mut srv_kind, 2, 2)?;
    let buf = create_buffer(&mut srv_kind, 3, 4, 4, PixelFormat::Rgba8Premul)?;
    let wrong_parent = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            surface: s2,
            parent: buf,
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_violation(
        &mut srv_kind,
        &wrong_parent,
        ViolationReason::WrongKind,
        "CreatePopup non-surface parent",
    )?;

    // Negative: CreatePopup on v1 Session -> UnknownOperation(67).
    let mut srv_v1 = establish_server::<S>(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    )?;
    let p_v1 = create_surface(&mut srv_v1, 2)?;
    let s_v1 = create_surface(&mut srv_v1, 3)?;
    let popup_v1 = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreatePopup {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            surface: s_v1,
            parent: p_v1,
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        }),
    )?;
    expect_violation(
        &mut srv_v1,
        &popup_v1,
        ViolationReason::UnknownOperation,
        "CreatePopup on Session v1",
    )?;
    Ok(())
}

/// Requirement 21 (Client): `Popup` creation, `Reposition`/`Configure`/`Dismissed`, and `Destroy`.
pub fn check_client_r21<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let parent = id(2)?;
    let surf = id(3)?;
    let popup = id(4)?;
    let req_p = client
        .build_create_surface(parent)
        .ok_or_else(|| "parent surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_p, 0, 0)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "popup surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;
    let req_pop = client
        .build_create_popup(popup, surf, parent, 4, 8, 20, 20, 100, 60)
        .ok_or_else(|| "build_create_popup".to_string())?;
    client_drive_call(&mut srv, &mut client, req_pop, 0, 0)?;
    check_eq(
        client.last_accepted_event(),
        Some(Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }),
        "CreatePopup reply",
    )?;

    let req_repop = client
        .build_popup_reposition(popup, 12, 16, 20, 20, 110, 70)
        .ok_or_else(|| "build_popup_reposition".to_string())?;
    client_drive_call(&mut srv, &mut client, req_repop, 0, 0)?;

    check_true(srv.emit_popup_dismissed(popup), "emit Popup.Dismissed")?;
    let dis = srv
        .pop_event()
        .ok_or_else(|| "missing Popup.Dismissed".to_string())?;
    check_eq(
        client.receive_event(&dis),
        ClientOutcome::Accepted,
        "client accepts Popup.Dismissed",
    )?;

    let destroy = client
        .build_destroy(popup)
        .ok_or_else(|| "destroy popup".to_string())?;
    client_drive_call(&mut srv, &mut client, destroy, 0, 0)?;

    // Negative: late event for destroyed Popup is Dropped; v1 session refuses build_create_popup.
    check_eq(
        client.receive_event(&dis),
        ClientOutcome::Dropped,
        "late Popup.Dismissed dropped",
    )?;
    check_true(client.is_open(), "client open after late Popup event")?;
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = new_v2_client_full::<C>(false);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let p1 = id(2)?;
    let s1 = id(3)?;
    let req_p1 = client_v1
        .build_create_surface(p1)
        .ok_or_else(|| "v1 parent surface".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req_p1, 0, 0)?;
    let req_s1 = client_v1
        .build_create_surface(s1)
        .ok_or_else(|| "v1 popup surface".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req_s1, 0, 0)?;
    check_true(
        client_v1
            .build_create_popup(id(4)?, s1, p1, 0, 0, 10, 10, 50, 50)
            .is_none(),
        "v1 session client refuses CreatePopup when Popup unoffered",
    )?;
    Ok(())
}

/// Requirement 22 (Server): `Clipboard` (`13`) singleton eager snapshot, bounds, and v1 rejection.
pub fn check_server_r22<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let surf = create_surface_ver(&mut srv, 2, 2)?;
    let clip = bind_iface_ver(&mut srv, InterfaceId::Clipboard, 3, 1)?;

    // Positive: max-bound SetSnapshot (8 MIME types of 64 B each + 4096 B payload).
    let mut types = ClipboardTypeList::new();
    let mut last_tag = ClipboardTypeTag::EMPTY;
    for idx in 0..MAX_CLIPBOARD_TYPES {
        let mut raw = [b'a'; MAX_CLIPBOARD_TYPE_LEN];
        raw[0] = b'0' + (idx as u8);
        let tag = ClipboardTypeTag::from_utf8_bytes(&raw)
            .map_err(|e| format!("64-byte mime tag: {e:?}"))?;
        types.push(tag).map_err(|e| format!("push tag: {e:?}"))?;
        last_tag = tag;
    }
    let max_payload = ClipboardPayload::from_slice(&[0xABu8; MAX_CLIPBOARD_BYTES])
        .map_err(|e| format!("4096-byte payload: {e:?}"))?;
    let set_req = encode(
        clip,
        Message::Request(Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: surf,
            input_serial: 42,
            types,
            payload: max_payload,
        }),
    )?;
    expect_reply_ok(srv.send_request(&set_req, 0, 0), "Clipboard.SetSnapshot")?;
    let offer_ev = srv
        .pop_event()
        .ok_or_else(|| "missing OfferAvailable".to_string())?;
    let (offer_obj, offer_dec) = decode_iface_event_ver(&offer_ev, InterfaceId::Clipboard, 1)?;
    check_eq(offer_obj, clip, "OfferAvailable source")?;
    let offer_ver = match offer_dec {
        Event::ClipboardOfferAvailable {
            version,
            types: got_types,
        } => {
            check_eq(got_types, types, "OfferAvailable types")?;
            version
        }
        other => return Err(format!("expected OfferAvailable, got {other:?}")),
    };

    // Positive: ReadSnapshot enqueues reserved SnapshotData BEFORE Reply(Ok).
    let read_req = encode(
        clip,
        Message::Request(Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: surf,
            input_serial: 43,
            expected_version: offer_ver,
            wanted_type: last_tag,
        }),
    )?;
    let read_step = srv.send_request(&read_req, 0, 0);
    check_true(
        srv.queued_events() >= 1,
        "SnapshotData queued before ReadSnapshot Reply",
    )?;
    expect_reply_ok(read_step, "Clipboard.ReadSnapshot")?;
    let snap_ev = srv
        .pop_event()
        .ok_or_else(|| "missing SnapshotData".to_string())?;
    check_eq(
        decode_iface_event_ver(&snap_ev, InterfaceId::Clipboard, 1)?,
        (
            clip,
            Event::ClipboardSnapshotData {
                version: offer_ver,
                type_tag: last_tag,
                payload: max_payload,
            },
        ),
        "SnapshotData exact payload",
    )?;

    // Positive: Clear & Destroy.
    let clear_req = encode(
        clip,
        Message::Request(Request::ClipboardClear { queued_before: 0 }),
    )?;
    expect_reply_ok(srv.send_request(&clear_req, 0, 0), "Clipboard.Clear")?;
    let cleared_ev = srv
        .pop_event()
        .ok_or_else(|| "missing cleared OfferAvailable".to_string())?;
    match decode_iface_event_ver(&cleared_ev, InterfaceId::Clipboard, 1)? {
        (obj, Event::ClipboardOfferAvailable { types: empty, .. }) => {
            check_eq(obj, clip, "cleared OfferAvailable source")?;
            check_true(empty.is_empty(), "cleared OfferAvailable empty")?;
        }
        other => return Err(format!("expected cleared OfferAvailable, got {other:?}")),
    }

    // Negative: second Bind(13) -> StateViolation(71).
    let dup_bind = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: id(4)?,
        }),
    )?;
    expect_violation(
        &mut srv,
        &dup_bind,
        ViolationReason::StateViolation,
        "second Bind(Clipboard)",
    )?;

    // Negative: >8 types, >64 B tag, NUL, invalid UTF-8, >4096 B payload -> TooLong / OutOfRange.
    let mut srv_bounds = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_b = create_surface_ver(&mut srv_bounds, 2, 2)?;
    let c_b = bind_iface_ver(&mut srv_bounds, InterfaceId::Clipboard, 3, 1)?;
    let too_many_types = raw_frame(c_b.get(), 0, &[0, 0, s_b.get(), 1, 0, 9]);
    expect_violation(
        &mut srv_bounds,
        &too_many_types,
        ViolationReason::TooLong,
        "Clipboard >8 MIME types",
    )?;

    let mut srv_tag_len = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_tl = create_surface_ver(&mut srv_tag_len, 2, 2)?;
    let c_tl = bind_iface_ver(&mut srv_tag_len, InterfaceId::Clipboard, 3, 1)?;
    let tag_too_long = raw_frame(c_tl.get(), 0, &[0, 0, s_tl.get(), 1, 0, 1, 65]);
    expect_violation(
        &mut srv_tag_len,
        &tag_too_long,
        ViolationReason::TooLong,
        "Clipboard >64 B MIME tag",
    )?;

    let mut srv_nul = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_n = create_surface_ver(&mut srv_nul, 2, 2)?;
    let c_n = bind_iface_ver(&mut srv_nul, InterfaceId::Clipboard, 3, 1)?;
    // Type tag "a\0b\0" (length 3, bytes 'a', 0, 'b', pad 0) followed by empty payload count 0.
    let nul_word = u32::from_le_bytes([b'a', 0, b'b', 0]);
    let nul_tag = raw_frame(c_n.get(), 0, &[0, 0, s_n.get(), 1, 0, 1, 3, nul_word, 0]);
    expect_violation(
        &mut srv_nul,
        &nul_tag,
        ViolationReason::OutOfRange,
        "Clipboard NUL in MIME tag",
    )?;

    let mut srv_utf8 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_u = create_surface_ver(&mut srv_utf8, 2, 2)?;
    let c_u = bind_iface_ver(&mut srv_utf8, InterfaceId::Clipboard, 3, 1)?;
    let bad_utf8_word = u32::from_le_bytes([0xFF, 0xFE, 0, 0]);
    let bad_utf8 = raw_frame(
        c_u.get(),
        0,
        &[0, 0, s_u.get(), 1, 0, 1, 2, bad_utf8_word, 0],
    );
    expect_violation(
        &mut srv_utf8,
        &bad_utf8,
        ViolationReason::OutOfRange,
        "Clipboard invalid UTF-8 MIME tag",
    )?;

    let mut srv_big = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_big = create_surface_ver(&mut srv_big, 2, 2)?;
    let c_big = bind_iface_ver(&mut srv_big, InterfaceId::Clipboard, 3, 1)?;
    let ok_tag_word = u32::from_le_bytes([b'a', 0, 0, 0]);
    let big_payload = raw_frame(
        c_big.get(),
        0,
        &[
            0,
            0,
            s_big.get(),
            1,
            0,
            1,
            1,
            ok_tag_word,
            (MAX_CLIPBOARD_BYTES as u32) + 1,
        ],
    );
    expect_violation(
        &mut srv_big,
        &big_payload,
        ViolationReason::TooLong,
        "Clipboard >4096 B payload",
    )?;

    // Negative: Bind(13) on v1 server -> Unsupported(2, detail=13).
    let mut srv_v1 = establish_server::<S>(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    )?;
    let bind_v1 = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv_v1.send_request(&bind_v1, 0, 0),
        CallError::Unsupported,
        Some(u32::from(InterfaceId::Clipboard.number())),
        false,
        "Bind(Clipboard) on v1 server",
    )?;

    // Positive: Destroy frees singleton and rejects later messages with UnknownObject.
    let mut srv_dest = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let c_d = bind_iface_ver(&mut srv_dest, InterfaceId::Clipboard, 2, 1)?;
    let dest = encode(c_d, Message::Request(Request::ClipboardDestroy))?;
    check_true(
        !srv_dest.send_request(&dest, 0, 0).closed,
        "Clipboard.Destroy",
    )?;
    let after_dest = encode(
        c_d,
        Message::Request(Request::ClipboardClear {
            queued_before: srv_dest.queued_request_count(),
        }),
    )?;
    expect_violation(
        &mut srv_dest,
        &after_dest,
        ViolationReason::UnknownObject,
        "Clipboard.Clear after Destroy",
    )?;
    Ok(())
}

/// Requirement 22 (Client): `Clipboard` bind, eager snapshot round-trip, clear, and destroy.
pub fn check_client_r22<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let clip = id(3)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "create surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;
    let req_c = client
        .build_bind(InterfaceId::Clipboard.number(), clip)
        .ok_or_else(|| "bind clipboard".to_string())?;
    client_drive_call(&mut srv, &mut client, req_c, 0, 0)?;

    let tag =
        ClipboardTypeTag::from_str_checked("text/plain").map_err(|e| format!("mime tag: {e:?}"))?;
    let mut types = ClipboardTypeList::new();
    types.push(tag).map_err(|e| format!("push tag: {e:?}"))?;
    // Max-size 4096-byte payload produces > 512 B SetSnapshot and > 512 B SnapshotData frames.
    let payload = ClipboardPayload::from_slice(&[0x5Au8; MAX_CLIPBOARD_BYTES])
        .map_err(|e| format!("payload: {e:?}"))?;

    let req_set = client
        .build_clipboard_set_snapshot(clip, surf, 10, types, payload)
        .ok_or_else(|| "build SetSnapshot".to_string())?;
    check_true(req_set.len() > MAX_FRAME, "SetSnapshot frame > 512 B")?;
    client_drive_call(&mut srv, &mut client, req_set, 0, 0)?;

    let req_read = client
        .build_clipboard_read_snapshot(clip, surf, 11, 1, tag)
        .ok_or_else(|| "build ReadSnapshot".to_string())?;
    let step = srv.send_request(&req_read, 0, 0);
    let snap = srv
        .pop_event()
        .ok_or_else(|| "missing SnapshotData before Reply".to_string())?;
    check_true(
        snap.len() > MAX_FRAME && snap.len() <= MAX_FRAME_V2,
        "SnapshotData frame exceeds 512 B and stays within 8192 B",
    )?;
    check_eq(
        client.receive_event(&snap),
        ClientOutcome::Accepted,
        "client accepts 4096 B SnapshotData",
    )?;
    check_eq(
        client.last_accepted_event(),
        Some(Event::ClipboardSnapshotData {
            version: 1,
            type_tag: tag,
            payload,
        }),
        "client SnapshotData contents",
    )?;
    let reply = step
        .reply
        .ok_or_else(|| "missing ReadSnapshot Reply".to_string())?;
    check_eq(
        client.receive_reply(&reply),
        ClientOutcome::Accepted,
        "client accepts ReadSnapshot Reply",
    )?;

    let req_clear = client
        .build_clipboard_clear(clip)
        .ok_or_else(|| "build Clear".to_string())?;
    client_drive_call(&mut srv, &mut client, req_clear, 0, 0)?;
    let req_dest = client
        .build_destroy(clip)
        .ok_or_else(|| "destroy clipboard".to_string())?;
    client_drive_call(&mut srv, &mut client, req_dest, 0, 0)?;

    // Negative: v1 client cannot bind Clipboard when unoffered; malformed event closes v2 client.
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = new_v2_client_full::<C>(false);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    check_true(
        client_v1
            .build_bind(InterfaceId::Clipboard.number(), id(2)?)
            .is_none(),
        "Clipboard unoffered on v1 server",
    )?;

    let mut srv2 = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client2 = new_v2_client_full::<C>(false);
    client_establish(&mut srv2, &mut client2, PROTOCOL_MAJOR, 2)?;
    let c2 = id(2)?;
    let req_c2 = client2
        .build_bind(InterfaceId::Clipboard.number(), c2)
        .ok_or_else(|| "bind c2".to_string())?;
    client_drive_call(&mut srv2, &mut client2, req_c2, 0, 0)?;
    let bad_offer = raw_frame(c2.get(), 0, &[1, 0, 9]);
    check_eq(
        client2.receive_event(&bad_offer),
        ClientOutcome::Closed,
        "malformed OfferAvailable closes client",
    )?;
    Ok(())
}

/// Requirement 23 (Server): `Output` (`14`) logical events, validation, and post-`Destroy` silence.
pub fn check_server_r23<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let out = bind_iface_ver(&mut srv, InterfaceId::Output, 2, 1)?;

    // Positive: Geometry (all 4 transforms), ModeChanged, Removed, Done.
    for (idx, transform) in [
        OutputTransform::Normal,
        OutputTransform::Rotate90,
        OutputTransform::Rotate180,
        OutputTransform::Rotate270,
    ]
    .into_iter()
    .enumerate()
    {
        let oid = (idx as u32) + 1;
        check_true(
            srv.emit_output_geometry(out, oid, 0, 0, 800, 480, transform, 2, 1),
            "emit Output.Geometry",
        )?;
        let ev = srv
            .pop_event()
            .ok_or_else(|| "missing Output.Geometry".to_string())?;
        check_eq(
            decode_iface_event_ver(&ev, InterfaceId::Output, 1)?,
            (
                out,
                Event::OutputGeometry {
                    output_id: oid,
                    x: 0,
                    y: 0,
                    logical_width: 800,
                    logical_height: 480,
                    transform,
                    scale_num: 2,
                    scale_den: 1,
                },
            ),
            "Output.Geometry decoded",
        )?;
    }
    check_true(
        srv.emit_output_mode_changed(out, 1, 1024, 600, 60_000),
        "emit Output.ModeChanged",
    )?;
    let ev_mode = srv
        .pop_event()
        .ok_or_else(|| "missing Output.ModeChanged".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev_mode, InterfaceId::Output, 1)?,
        (
            out,
            Event::OutputModeChanged {
                output_id: 1,
                logical_width: 1024,
                logical_height: 600,
                refresh_millihz: 60_000,
            },
        ),
        "Output.ModeChanged decoded",
    )?;
    check_true(srv.emit_output_removed(out, 2), "emit Output.Removed")?;
    let ev_rem = srv
        .pop_event()
        .ok_or_else(|| "missing Output.Removed".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev_rem, InterfaceId::Output, 1)?,
        (out, Event::OutputRemoved { output_id: 2 }),
        "Output.Removed decoded",
    )?;
    check_true(srv.emit_output_done(out, 1), "emit Output.Done")?;
    let ev_done = srv
        .pop_event()
        .ok_or_else(|| "missing Output.Done".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev_done, InterfaceId::Output, 1)?,
        (out, Event::OutputDone { output_id: 1 }),
        "Output.Done decoded",
    )?;

    // Positive raw-frame control (same template with valid transform=3 and scale 1/1).
    let ok_geom = raw_frame(
        out.get(),
        output_evt::GEOMETRY,
        &[1, 0, 0, 800, 480, 3, 1, 1],
    );
    check_true(
        decode_with_interface(&ok_geom, InterfaceId::Output, 1, Direction::Event).is_ok(),
        "valid raw Output.Geometry control decodes cleanly",
    )?;
    // Negative: bad transform (>= 4) or zero scale_num / scale_den rejected.
    check_true(
        !srv.emit_output_geometry(out, 1, 0, 0, 800, 480, OutputTransform::Normal, 0, 1),
        "zero scale_num rejected",
    )?;
    check_true(
        !srv.emit_output_geometry(out, 1, 0, 0, 800, 480, OutputTransform::Normal, 1, 0),
        "zero scale_den rejected",
    )?;
    let bad_transform = raw_frame(
        out.get(),
        output_evt::GEOMETRY,
        &[1, 0, 0, 800, 480, 4, 1, 1],
    );
    check_eq(
        decode_with_interface(&bad_transform, InterfaceId::Output, 1, Direction::Event),
        Err(ViolationReason::OutOfRange),
        "Output.Geometry transform >= 4",
    )?;
    let bad_scale_num = raw_frame(
        out.get(),
        output_evt::GEOMETRY,
        &[1, 0, 0, 800, 480, 0, 0, 1],
    );
    check_eq(
        decode_with_interface(&bad_scale_num, InterfaceId::Output, 1, Direction::Event),
        Err(ViolationReason::OutOfRange),
        "Output.Geometry zero scale_num",
    )?;
    let bad_scale_den = raw_frame(
        out.get(),
        output_evt::GEOMETRY,
        &[1, 0, 0, 800, 480, 0, 1, 0],
    );
    check_eq(
        decode_with_interface(&bad_scale_den, InterfaceId::Output, 1, Direction::Event),
        Err(ViolationReason::OutOfRange),
        "Output.Geometry zero scale_den",
    )?;

    // Positive + Negative: Output.Destroy stops events; messaging destroyed Output -> UnknownObject(68).
    let dest = encode(out, Message::Request(Request::OutputDestroy))?;
    check_true(!srv.send_request(&dest, 0, 0).closed, "Output.Destroy")?;
    check_true(!srv.emit_output_done(out, 1), "Output silent after Destroy")?;
    expect_violation(
        &mut srv,
        &dest,
        ViolationReason::UnknownObject,
        "second Output.Destroy on destroyed Output",
    )?;
    Ok(())
}

/// Requirement 23 (Client): `Output` events accepted, malformed rejected, post-`Destroy` dropped.
pub fn check_client_r23<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let out = id(2)?;
    let req = client
        .build_bind(InterfaceId::Output.number(), out)
        .ok_or_else(|| "bind Output".to_string())?;
    client_drive_call(&mut srv, &mut client, req, 0, 0)?;

    check_true(
        srv.emit_output_geometry(out, 1, 0, 0, 800, 480, OutputTransform::Rotate90, 1, 1),
        "emit Geometry",
    )?;
    check_true(
        srv.emit_output_mode_changed(out, 1, 800, 480, 60_000),
        "emit ModeChanged",
    )?;
    check_true(srv.emit_output_removed(out, 2), "emit Removed")?;
    check_true(srv.emit_output_done(out, 1), "emit Done")?;
    let mut accepted = 0usize;
    while let Some(ev) = srv.pop_event() {
        check_eq(
            client.receive_event(&ev),
            ClientOutcome::Accepted,
            "client accepts Output event",
        )?;
        accepted += 1;
    }
    check_eq(accepted, 4, "all 4 Output events accepted")?;

    let destroy = client
        .build_destroy(out)
        .ok_or_else(|| "destroy Output".to_string())?;
    client_drive_call(&mut srv, &mut client, destroy, 0, 0)?;

    let late_done = encode(out, Message::Event(Event::OutputDone { output_id: 1 }))?;
    check_eq(
        client.receive_event(&late_done),
        ClientOutcome::Dropped,
        "late Output.Done dropped",
    )?;
    check_true(client.is_open(), "client open after late Output.Done")?;

    // Negative: bad transform closes client.
    let out2 = id(3)?;
    let req2 = client
        .build_bind(InterfaceId::Output.number(), out2)
        .ok_or_else(|| "bind Output 2".to_string())?;
    client_drive_call(&mut srv, &mut client, req2, 0, 0)?;
    let bad_geom = raw_frame(
        out2.get(),
        output_evt::GEOMETRY,
        &[1, 0, 0, 800, 480, 4, 1, 1],
    );
    check_eq(
        client.receive_event(&bad_geom),
        ClientOutcome::Closed,
        "client rejects bad Output.Geometry transform",
    )?;
    Ok(())
}

/// Requirement 24 (Server): `FrameCredit` (`15`) via `Surface.RequestFrame` or `Bind(15)`, monotonic `Credit`, `Destroy`.
pub fn check_server_r24<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let surf_no_role = create_surface_ver(&mut srv, 2, 2)?;
    let surf = create_surface_ver(&mut srv, 3, 2)?;
    let _view = create_app_view(&mut srv, 4, surf)?;
    let _ = drain_events(&mut srv);

    // Positive: Surface.RequestFrame on roled Surface v2 and Bind(15).
    let fc1 = id(5)?;
    let req_fc1 = encode(
        surf,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: 0,
            new_id: fc1,
            version: 1,
        }),
    )?;
    expect_reply_ok(srv.send_request(&req_fc1, 0, 0), "Surface.RequestFrame")?;
    let fc2 = bind_iface_ver(&mut srv, InterfaceId::FrameCredit, 6, 1)?;

    // Positive: monotonic Credit; equal and regressive target_time rejected.
    check_true(srv.emit_frame_credit(fc1, 10_000, 16_666_667), "Credit 1")?;
    check_true(srv.emit_frame_credit(fc1, 26_666, 16_666_667), "Credit 2")?;
    check_true(
        !srv.emit_frame_credit(fc1, 26_666, 16_666_667),
        "equal target_time Credit rejected",
    )?;
    check_true(
        !srv.emit_frame_credit(fc1, 20_000, 16_666_667),
        "regressive target_time Credit rejected",
    )?;
    check_true(
        srv.emit_frame_credit(fc2, 50_000, 16_666_667),
        "Bind Credit",
    )?;
    let ev1 = srv
        .pop_event()
        .ok_or_else(|| "Credit 1 event".to_string())?;
    let ev2 = srv
        .pop_event()
        .ok_or_else(|| "Credit 2 event".to_string())?;
    let ev3 = srv
        .pop_event()
        .ok_or_else(|| "Credit 3 event".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev1, InterfaceId::FrameCredit, 1)?,
        (
            fc1,
            Event::FrameCredit {
                target_time: 10_000,
                interval_ns: 16_666_667,
            },
        ),
        "Credit 1 payload",
    )?;
    check_eq(
        decode_iface_event_ver(&ev2, InterfaceId::FrameCredit, 1)?,
        (
            fc1,
            Event::FrameCredit {
                target_time: 26_666,
                interval_ns: 16_666_667,
            },
        ),
        "Credit 2 payload",
    )?;
    check_eq(
        decode_iface_event_ver(&ev3, InterfaceId::FrameCredit, 1)?,
        (
            fc2,
            Event::FrameCredit {
                target_time: 50_000,
                interval_ns: 16_666_667,
            },
        ),
        "Bind Credit payload",
    )?;

    // Positive: FrameCredit.Destroy stops future credits.
    let dest_fc1 = encode(fc1, Message::Request(Request::FrameCreditDestroy))?;
    check_true(
        !srv.send_request(&dest_fc1, 0, 0).closed,
        "FrameCredit.Destroy",
    )?;
    check_true(
        !srv.emit_frame_credit(fc1, 90_000, 16_666_667),
        "no Credit after Destroy",
    )?;

    // Negative: RequestFrame on NoRole surface -> StateViolation(71).
    let req_norole = encode(
        surf_no_role,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: srv.queued_request_count(),
            new_id: id(7)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv,
        &req_norole,
        ViolationReason::StateViolation,
        "RequestFrame on NoRole surface",
    )?;

    // Negative: RequestFrame on RoleLost surface -> StateViolation(71).
    let mut srv_rl = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_rl = create_surface_ver(&mut srv_rl, 2, 2)?;
    let v_rl = create_app_view(&mut srv_rl, 3, s_rl)?;
    let _ = drain_events(&mut srv_rl);
    let dv = encode(v_rl, Message::Request(Request::AppViewDestroy))?;
    check_true(!srv_rl.send_request(&dv, 0, 0).closed, "AppViewDestroy")?;
    let req_rl = encode(
        s_rl,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: srv_rl.queued_request_count(),
            new_id: id(4)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv_rl,
        &req_rl,
        ViolationReason::StateViolation,
        "RequestFrame on RoleLost surface",
    )?;

    // Negative: RequestFrame on Surface v1 -> UnknownOperation(67).
    let mut srv_s1 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s1 = create_surface_ver(&mut srv_s1, 2, 1)?;
    let _v1 = create_app_view(&mut srv_s1, 3, s1)?;
    let req_s1 = encode(
        s1,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv_s1,
        &req_s1,
        ViolationReason::UnknownOperation,
        "RequestFrame on Surface v1",
    )?;

    // Negative: RequestFrame on Session v1 + Surface v2 -> Unsupported(2, detail=15).
    let mut srv_sess1 = establish_v1_on_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_v2 = create_surface_ver(&mut srv_sess1, 2, 2)?;
    let _v2 = create_app_view(&mut srv_sess1, 3, s_v2)?;
    let req_unoff = encode(
        s_v2,
        Message::Request(Request::SurfaceRequestFrame {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
        }),
    )?;
    expect_reply_err(
        srv_sess1.send_request(&req_unoff, 0, 0),
        CallError::Unsupported,
        Some(u32::from(InterfaceId::FrameCredit.number())),
        false,
        "RequestFrame on Session v1 + Surface v2",
    )?;
    Ok(())
}

/// Requirement 24 (Client): `FrameCredit` creation, monotonic `Credit`, `Destroy`, and late drop.
pub fn check_client_r24<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let fc1 = id(4)?;
    let fc2 = id(5)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "create surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;
    let req_v = client
        .build_create_app_view(view, surf)
        .ok_or_else(|| "create view".to_string())?;
    client_drive_call(&mut srv, &mut client, req_v, 0, 0)?;
    let req_fc1 = client
        .build_request_frame(surf, fc1)
        .ok_or_else(|| "build_request_frame".to_string())?;
    client_drive_call(&mut srv, &mut client, req_fc1, 0, 0)?;
    let req_fc2 = client
        .build_bind(InterfaceId::FrameCredit.number(), fc2)
        .ok_or_else(|| "bind FrameCredit".to_string())?;
    client_drive_call(&mut srv, &mut client, req_fc2, 0, 0)?;

    check_true(srv.emit_frame_credit(fc1, 1_000, 16_000), "Credit fc1")?;
    let ev1 = srv
        .pop_event()
        .ok_or_else(|| "missing Credit".to_string())?;
    check_eq(
        client.receive_event(&ev1),
        ClientOutcome::Accepted,
        "client accepts FrameCredit.Credit",
    )?;

    let dest = client
        .build_destroy(fc1)
        .ok_or_else(|| "destroy fc1".to_string())?;
    client_drive_call(&mut srv, &mut client, dest, 0, 0)?;
    check_eq(
        client.receive_event(&ev1),
        ClientOutcome::Dropped,
        "late Credit dropped after Destroy",
    )?;

    // Negative: truncated Credit closes client; Surface v1 on v2 session refuses build_request_frame.
    let trunc = raw_frame(fc2.get(), 0, &[1]);
    check_eq(
        client.receive_event(&trunc),
        ClientOutcome::Closed,
        "truncated Credit closes client",
    )?;
    let mut srv_s1 = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut cli_s1 = C::new_v2_client(2, [2, 1, 1, 2, 2, 2], [1; 5], [0, 0]);
    client_establish(&mut srv_s1, &mut cli_s1, PROTOCOL_MAJOR, 2)?;
    let s1 = id(2)?;
    let r_s1 = cli_s1
        .build_create_surface(s1)
        .ok_or_else(|| "s1 surface".to_string())?;
    client_drive_call(&mut srv_s1, &mut cli_s1, r_s1, 0, 0)?;
    check_true(
        cli_s1.build_request_frame(s1, id(3)?).is_none(),
        "Surface v1 client refuses build_request_frame",
    )?;
    Ok(())
}

/// Requirement 25 (Server): `PresentationFeedback` (`16`) one-shot `Presented`/`Discarded` & retirement.
pub fn check_server_r25<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let surf = create_surface_ver(&mut srv, 2, 2)?;
    let _view = create_app_view(&mut srv, 3, surf)?;
    let _ = drain_events(&mut srv);

    // Three feedback objects: Presented, Discarded, and Destroy-before-completion.
    let fb_pres = id(4)?;
    let fb_disc = id(5)?;
    let fb_dest = id(6)?;
    for (fb, seq) in [(fb_pres, 1u64), (fb_disc, 2u64), (fb_dest, 3u64)] {
        let req = encode(
            surf,
            Message::Request(Request::SurfaceRequestFeedback {
                queued_before: 0,
                new_id: fb,
                version: 1,
                commit_seq: seq,
            }),
        )?;
        expect_reply_ok(srv.send_request(&req, 0, 0), "Surface.RequestFeedback")?;
    }

    // Positive: Presented delivers once and retires object (second Presented or Discarded rejected).
    check_true(
        srv.emit_presentation_presented(fb_pres, 1, 9_999, 0x1111),
        "emit Presented",
    )?;
    check_true(
        !srv.emit_presentation_presented(fb_pres, 1, 10_000, 0x1111),
        "second Presented rejected",
    )?;
    check_true(
        !srv.emit_presentation_discarded(fb_pres, 1, 0x1111),
        "Discarded after Presented rejected",
    )?;
    let ev_p = srv
        .pop_event()
        .ok_or_else(|| "missing Presented".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev_p, InterfaceId::PresentationFeedback, 1)?,
        (
            fb_pres,
            Event::PresentationPresented {
                commit_seq: 1,
                time: 9_999,
                trace: 0x1111,
            },
        ),
        "Presented payload",
    )?;

    // Positive: Discarded delivers once and retires object.
    check_true(
        srv.emit_presentation_discarded(fb_disc, 2, 0x2222),
        "emit Discarded",
    )?;
    check_true(
        !srv.emit_presentation_discarded(fb_disc, 2, 0x2222),
        "second Discarded rejected",
    )?;
    let ev_d = srv
        .pop_event()
        .ok_or_else(|| "missing Discarded".to_string())?;
    check_eq(
        decode_iface_event_ver(&ev_d, InterfaceId::PresentationFeedback, 1)?,
        (
            fb_disc,
            Event::PresentationDiscarded {
                commit_seq: 2,
                trace: 0x2222,
            },
        ),
        "Discarded payload",
    )?;

    // Positive: Destroy valid before completion and prevents later emission.
    let dest_before = encode(
        fb_dest,
        Message::Request(Request::PresentationFeedbackDestroy),
    )?;
    check_true(
        !srv.send_request(&dest_before, 0, 0).closed,
        "Destroy before completion",
    )?;
    check_true(
        !srv.emit_presentation_presented(fb_dest, 3, 12_000, 0x3333),
        "no event after Destroy",
    )?;

    // Negative: request targeting completed/retired feedback -> UnknownObject(68).
    let dest_after = encode(
        fb_pres,
        Message::Request(Request::PresentationFeedbackDestroy),
    )?;
    expect_violation(
        &mut srv,
        &dest_after,
        ViolationReason::UnknownObject,
        "Destroy after one-shot completion",
    )?;

    // Negative: RequestFeedback on Surface v1 -> UnknownOperation(67).
    let mut srv_s1 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s1 = create_surface_ver(&mut srv_s1, 2, 1)?;
    let _v1 = create_app_view(&mut srv_s1, 3, s1)?;
    let req_s1 = encode(
        s1,
        Message::Request(Request::SurfaceRequestFeedback {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            commit_seq: 1,
        }),
    )?;
    expect_violation(
        &mut srv_s1,
        &req_s1,
        ViolationReason::UnknownOperation,
        "RequestFeedback on Surface v1",
    )?;

    // Negative: RequestFeedback on NoRole surface -> StateViolation(71).
    let mut srv_nr = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_nr = create_surface_ver(&mut srv_nr, 2, 2)?;
    let req_nr = encode(
        s_nr,
        Message::Request(Request::SurfaceRequestFeedback {
            queued_before: 0,
            new_id: id(3)?,
            version: 1,
            commit_seq: 1,
        }),
    )?;
    expect_violation(
        &mut srv_nr,
        &req_nr,
        ViolationReason::StateViolation,
        "RequestFeedback on NoRole surface",
    )?;

    // Negative: RequestFeedback on Session v1 + Surface v2 -> Unsupported(2, detail=16).
    let mut srv_sess1 = establish_v1_on_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_v2 = create_surface_ver(&mut srv_sess1, 2, 2)?;
    let _v2 = create_app_view(&mut srv_sess1, 3, s_v2)?;
    let req_unoff = encode(
        s_v2,
        Message::Request(Request::SurfaceRequestFeedback {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
            commit_seq: 1,
        }),
    )?;
    expect_reply_err(
        srv_sess1.send_request(&req_unoff, 0, 0),
        CallError::Unsupported,
        Some(u32::from(InterfaceId::PresentationFeedback.number())),
        false,
        "RequestFeedback on Session v1 + Surface v2",
    )?;
    Ok(())
}

/// Requirement 25 (Client): `PresentationFeedback` one-shot acceptance and duplicate drop.
pub fn check_client_r25<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let fb1 = id(4)?;
    let fb2 = id(5)?;
    let fb3 = id(6)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "create surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;
    let req_v = client
        .build_create_app_view(view, surf)
        .ok_or_else(|| "create view".to_string())?;
    client_drive_call(&mut srv, &mut client, req_v, 0, 0)?;
    for (fb, seq) in [(fb1, 1u64), (fb2, 2u64), (fb3, 3u64)] {
        let req = client
            .build_request_feedback(surf, fb, seq)
            .ok_or_else(|| "build_request_feedback".to_string())?;
        client_drive_call(&mut srv, &mut client, req, 0, 0)?;
    }

    check_true(
        srv.emit_presentation_presented(fb1, 1, 5_000, 0xAA),
        "emit Presented",
    )?;
    let ev1 = srv
        .pop_event()
        .ok_or_else(|| "Presented event".to_string())?;
    check_eq(
        client.receive_event(&ev1),
        ClientOutcome::Accepted,
        "client accepts Presented",
    )?;
    // Duplicate event on retired feedback is Dropped.
    check_eq(
        client.receive_event(&ev1),
        ClientOutcome::Dropped,
        "duplicate Presented dropped after one-shot retirement",
    )?;

    check_true(
        srv.emit_presentation_discarded(fb2, 2, 0xBB),
        "emit Discarded",
    )?;
    let ev2 = srv
        .pop_event()
        .ok_or_else(|| "Discarded event".to_string())?;
    check_eq(
        client.receive_event(&ev2),
        ClientOutcome::Accepted,
        "client accepts Discarded",
    )?;

    let dest3 = client
        .build_destroy(fb3)
        .ok_or_else(|| "destroy fb3".to_string())?;
    client_drive_call(&mut srv, &mut client, dest3, 0, 0)?;

    // Negative: duplicate Discarded on already-retired feedback is Dropped; Surface v1 on v2
    // session refuses build_request_feedback.
    check_eq(
        client.receive_event(&ev2),
        ClientOutcome::Dropped,
        "duplicate Discarded dropped after one-shot retirement",
    )?;
    check_true(client.is_open(), "client open after duplicate Discarded")?;
    let mut srv_s1 = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut cli_s1 = C::new_v2_client(2, [2, 1, 1, 2, 2, 2], [1; 5], [0, 0]);
    client_establish(&mut srv_s1, &mut cli_s1, PROTOCOL_MAJOR, 2)?;
    let s1 = id(2)?;
    let r_s1 = cli_s1
        .build_create_surface(s1)
        .ok_or_else(|| "s1 surface".to_string())?;
    client_drive_call(&mut srv_s1, &mut cli_s1, r_s1, 0, 0)?;
    check_true(
        cli_s1.build_request_feedback(s1, id(3)?, 1).is_none(),
        "Surface v1 client refuses build_request_feedback",
    )?;
    Ok(())
}

/// Requirement 26 (Server): `Session.CreateDialog` (`AppView` v2), 20-byte `Configure` v2, `AckConfigure`.
pub fn check_server_r26<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_v1 = create_surface_ver(&mut srv, 2, 2)?;
    let v1 = create_app_view(&mut srv, 3, s_v1)?;
    let ev_v1 = srv
        .pop_event()
        .ok_or_else(|| "missing v1 Configure".to_string())?;
    check_eq(ev_v1.len(), 16, "AppView v1 Configure is 16 bytes")?;
    check_eq(
        decode_iface_event_ver(&ev_v1, InterfaceId::AppView, 1)?,
        (
            v1,
            Event::AppViewConfigure {
                width: 800,
                height: 480,
            },
        ),
        "AppView v1 Configure",
    )?;

    let s_dlg = create_surface_ver(&mut srv, 4, 2)?;
    // Negative: CreateDialog with version < 2 returns InvalidArgument(5) without closing session.
    let bad_ver = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateDialog {
            queued_before: 0,
            new_id: id(5)?,
            version: 1,
            surface: s_dlg,
            parent: v1.get(),
            modal: true,
        }),
    )?;
    expect_reply_err(
        srv.send_request(&bad_ver, 0, 0),
        CallError::InvalidArgument,
        None,
        false,
        "CreateDialog version < 2",
    )?;

    // Positive: CreateDialog version 2 enqueues 20-byte ConfigureV2 with serial before Reply(Ok).
    let dlg = id(5)?;
    let req_dlg = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateDialog {
            queued_before: 0,
            new_id: dlg,
            version: 2,
            surface: s_dlg,
            parent: v1.get(),
            modal: true,
        }),
    )?;
    let step = srv.send_request(&req_dlg, 0, 0);
    check_true(
        srv.queued_events() >= 1,
        "ConfigureV2 queued before CreateDialog Reply",
    )?;
    expect_reply_ok(step, "CreateDialog")?;
    let ev_v2 = srv
        .pop_event()
        .ok_or_else(|| "missing ConfigureV2".to_string())?;
    check_eq(ev_v2.len(), 20, "AppView v2 Configure is 20 bytes")?;
    let serial = match decode_iface_event_ver(&ev_v2, InterfaceId::AppView, 2)? {
        (
            obj,
            Event::AppViewConfigureV2 {
                width,
                height,
                serial,
            },
        ) => {
            check_eq(obj, dlg, "ConfigureV2 object")?;
            check_eq((width, height), (800, 480), "ConfigureV2 dims")?;
            serial
        }
        other => return Err(format!("expected ConfigureV2, got {other:?}")),
    };

    // Positive: AckConfigure(serial) accepted on AppView v2.
    let ack = encode(
        dlg,
        Message::Request(Request::AppViewAckConfigure { serial }),
    )?;
    check_true(!srv.send_request(&ack, 0, 0).closed, "AckConfigure v2")?;
    check_eq(
        srv.last_ack_serial(dlg),
        Some(serial),
        "server recorded AckConfigure serial",
    )?;

    // Negative: AckConfigure on AppView v1 -> UnknownOperation(67).
    let ack_v1 = encode(
        v1,
        Message::Request(Request::AppViewAckConfigure { serial: 1 }),
    )?;
    expect_violation(
        &mut srv,
        &ack_v1,
        ViolationReason::UnknownOperation,
        "AckConfigure on AppView v1",
    )?;

    // Negative: CreateDialog without application role -> PermissionDenied(3, detail=4).
    let mut srv_rest = establish_v2_server::<S>(SessionRole::RESTRICTED)?;
    let s_r = create_surface_ver(&mut srv_rest, 2, 2)?;
    let req_r = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateDialog {
            queued_before: 0,
            new_id: id(3)?,
            version: 2,
            surface: s_r,
            parent: 0,
            modal: false,
        }),
    )?;
    expect_reply_err(
        srv_rest.send_request(&req_r, 0, 0),
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::AppView.number())),
        false,
        "CreateDialog without application role",
    )?;

    // Negative: bad modal bool (2) -> OutOfRange(66).
    let bad_modal = raw_frame(ObjectId::SESSION.get(), 7, &[0, 0, 3, 2, s_r.get(), 0, 2]);
    expect_violation(
        &mut srv_rest,
        &bad_modal,
        ViolationReason::OutOfRange,
        "CreateDialog modal=2",
    )?;
    Ok(())
}

/// Requirement 26 (Client): `CreateDialog`, 20-byte `ConfigureV2`, `AckConfigure`, and v1/v2 frame guards.
pub fn check_client_r26<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let dlg = id(3)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "create surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;

    let req_d = client
        .build_create_dialog(dlg, surf, 0, true)
        .ok_or_else(|| "build_create_dialog".to_string())?;
    client_drive_call(&mut srv, &mut client, req_d, 0, 0)?;
    let (w, h, serial) = client
        .last_configure_v2(dlg)
        .ok_or_else(|| "client missing ConfigureV2".to_string())?;
    check_eq((w, h), (800, 480), "client ConfigureV2 size")?;

    let ack = client
        .build_ack_configure(dlg, serial)
        .ok_or_else(|| "build_ack_configure".to_string())?;
    client_drive_call(&mut srv, &mut client, ack, 0, 0)?;
    check_eq(
        srv.last_ack_serial(dlg),
        Some(serial),
        "server received client AckConfigure",
    )?;

    // Negative: 16-byte v1 Configure sent to AppView v2 closes client (Truncated).
    let cfg_v1 = encode(
        dlg,
        Message::Event(Event::AppViewConfigure {
            width: 800,
            height: 480,
        }),
    )?;
    check_eq(
        client.receive_event(&cfg_v1),
        ClientOutcome::Closed,
        "AppView v2 rejects 16-byte Configure v1",
    )?;

    // Negative: 20-byte v2 Configure sent to AppView v1 closes client (TooLong).
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let s1 = id(2)?;
    let v1 = id(3)?;
    let req_s1 = client_v1
        .build_create_surface(s1)
        .ok_or_else(|| "s1".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req_s1, 0, 0)?;
    let req_v1 = client_v1
        .build_create_app_view(v1, s1)
        .ok_or_else(|| "v1".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req_v1, 0, 0)?;
    // Negative: v1 client refuses build_create_dialog and build_ack_configure on AppView v1.
    check_true(
        client_v1.build_create_dialog(id(4)?, s1, 0, true).is_none(),
        "v1 client refuses build_create_dialog",
    )?;
    check_true(
        client_v1.build_ack_configure(v1, 1).is_none(),
        "AppView v1 client refuses build_ack_configure",
    )?;
    let cfg_v2 = encode(
        v1,
        Message::Event(Event::AppViewConfigureV2 {
            width: 800,
            height: 480,
            serial: 9,
        }),
    )?;
    check_eq(
        client_v1.receive_event(&cfg_v2),
        ClientOutcome::Closed,
        "AppView v1 rejects 20-byte Configure v2",
    )?;
    Ok(())
}

/// Requirement 27 (Server): `Surface.Commit` v2 & `Keyboard.Key` v2 `trace` with strict v1/v2 frame lengths.
pub fn check_server_r27<S: ServerConformanceV2>() -> Result<(), String> {
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_v2 = create_surface_ver(&mut srv, 2, 2)?;
    let v_v2 = create_app_view(&mut srv, 3, s_v2)?;
    let buf = create_buffer(&mut srv, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let seat = bind_iface_ver(&mut srv, InterfaceId::Seat, 5, 2)?;
    let kb_v2 = id(6)?;
    let req_kb = encode(
        seat,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: kb_v2,
            version: 2,
        }),
    )?;
    expect_reply_ok(srv.send_request(&req_kb, 0, 0), "GetKeyboard v2")?;
    let _ = drain_events(&mut srv);

    // Positive: Surface.Commit v2 carries trace: u64; Keyboard.Key v2 is 72 B with trace: u64.
    let commit_v2 = encode(
        s_v2,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
            trace: 0xDEAD_BEEF_CAFE_BABEu64,
        }),
    )?;
    check_true(
        !srv.send_request(&commit_v2, 0, 0).closed,
        "Surface.Commit v2",
    )?;
    check_eq(
        srv.last_commit_trace(s_v2),
        Some(0xDEAD_BEEF_CAFE_BABEu64),
        "recorded Commit v2 trace",
    )?;
    srv.set_focus(Some(v_v2));
    let _ = drain_events(&mut srv);
    check_true(
        srv.send_key_traced(sample_key(KeyMeaning::Char('a'), 0x04), 0x1234_5678),
        "send_key_traced v2",
    )?;
    let key_ev = srv
        .pop_event()
        .ok_or_else(|| "missing Key v2".to_string())?;
    check_eq(key_ev.len(), 72, "Keyboard.Key v2 is 72 bytes")?;
    match decode_iface_event_ver(&key_ev, InterfaceId::Keyboard, 2)? {
        (obj, Event::KeyboardKeyV2 { trace, .. }) => {
            check_eq(obj, kb_v2, "Key v2 object")?;
            check_eq(trace, 0x1234_5678, "Key v2 trace")?;
        }
        other => return Err(format!("expected KeyboardKeyV2, got {other:?}")),
    }

    // Negative: v1 Commit sent to Surface v2 -> Truncated(64).
    let commit_v1_to_v2 = encode(
        s_v2,
        Message::Request(Request::SurfaceCommit {
            seq: 2,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    expect_violation(
        &mut srv,
        &commit_v1_to_v2,
        ViolationReason::Truncated,
        "v1 Commit len on Surface v2",
    )?;

    // Positive + Negative on Surface v1: v1 Commit succeeds, v2 Commit length triggers TooLong(65).
    let mut srv_s1 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s_v1 = create_surface_ver(&mut srv_s1, 2, 1)?;
    let _v1 = create_app_view(&mut srv_s1, 3, s_v1)?;
    let buf1 = create_buffer(&mut srv_s1, 4, 4, 4, PixelFormat::Rgba8Premul)?;
    let buf2 = create_buffer(&mut srv_s1, 5, 4, 4, PixelFormat::Rgba8Premul)?;
    let commit_v1_ok = encode(
        s_v1,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf1,
            damage: DamageRectList::new(),
        }),
    )?;
    check_true(
        !srv_s1.send_request(&commit_v1_ok, 0, 0).closed,
        "Surface v1 accepts v1 Commit",
    )?;
    let commit_v2_to_v1 = encode(
        s_v1,
        Message::Request(Request::SurfaceCommitV2 {
            seq: 2,
            buffer: buf2,
            damage: DamageRectList::new(),
            trace: 99,
        }),
    )?;
    expect_violation(
        &mut srv_s1,
        &commit_v2_to_v1,
        ViolationReason::TooLong,
        "v2 Commit len on Surface v1",
    )?;

    // Negative: Keyboard.Key v2 (72 B) on Keyboard v1 -> TooLong(65); v1 (64 B) on v2 -> Truncated(64).
    let key_v1_frame = encode(
        kb_v2,
        Message::Event(Event::KeyboardKey {
            surface: s_v2,
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyMeaning::Char('a'), 0x04),
        }),
    )?;
    check_eq(key_v1_frame.len(), 64, "Keyboard.Key v1 is 64 bytes")?;
    check_eq(
        decode_with_interface(&key_ev, InterfaceId::Keyboard, 1, Direction::Event),
        Err(ViolationReason::TooLong),
        "72-byte Key v2 on Keyboard v1",
    )?;
    check_eq(
        decode_with_interface(&key_v1_frame, InterfaceId::Keyboard, 2, Direction::Event),
        Err(ViolationReason::Truncated),
        "64-byte Key v1 on Keyboard v2",
    )?;
    Ok(())
}

/// Requirement 27 (Client): `Commit` v2 & `Key` v2 `trace`, plus v1/v2 length mismatch rejection.
pub fn check_client_r27<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let buf = id(4)?;
    let seat = id(5)?;
    let kb = id(6)?;
    let desc = BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul)
        .map_err(|e| format!("BufferDesc: {e:?}"))?;
    for (req, att, bytes) in [
        (
            client
                .build_create_surface(surf)
                .ok_or_else(|| "surf".to_string())?,
            0,
            0,
        ),
        (
            client
                .build_create_app_view(view, surf)
                .ok_or_else(|| "view".to_string())?,
            0,
            0,
        ),
        (
            client
                .build_create_buffer(buf, desc)
                .ok_or_else(|| "buf".to_string())?,
            1,
            64,
        ),
        (
            client
                .build_bind(InterfaceId::Seat.number(), seat)
                .ok_or_else(|| "seat".to_string())?,
            0,
            0,
        ),
        (
            client
                .build_get_keyboard(seat, kb)
                .ok_or_else(|| "kb".to_string())?,
            0,
            0,
        ),
    ] {
        client_drive_call(&mut srv, &mut client, req, att, bytes)?;
    }

    let commit_v2 = client
        .build_commit_v2(surf, 1, buf, DamageRectList::new(), 0xCAFE)
        .ok_or_else(|| "build_commit_v2".to_string())?;
    client_drive_call(&mut srv, &mut client, commit_v2, 0, 0)?;
    check_eq(srv.last_commit_trace(surf), Some(0xCAFE), "server trace")?;

    srv.set_focus(Some(view));
    while let Some(ev) = srv.pop_event() {
        check_eq(
            client.receive_event(&ev),
            ClientOutcome::Accepted,
            "Enter accepted",
        )?;
    }
    check_true(
        srv.send_key_traced(sample_key(KeyMeaning::Char('z'), 0x1D), 0x7777),
        "send Key v2",
    )?;
    let key_v2 = srv.pop_event().ok_or_else(|| "Key v2".to_string())?;
    check_eq(
        client.receive_event(&key_v2),
        ClientOutcome::Accepted,
        "client accepts Key v2",
    )?;
    // Negative: stale-epoch KeyboardKeyV2 is Dropped while keeping client open.
    let stale_key_v2 = encode(
        kb,
        Message::Event(Event::KeyboardKeyV2 {
            surface: surf,
            epoch: Epoch::new(999),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyMeaning::Char('z'), 0x1D),
            trace: 0x7778,
        }),
    )?;
    check_eq(
        client.receive_event(&stale_key_v2),
        ClientOutcome::Dropped,
        "stale-epoch Key v2 dropped",
    )?;
    check_true(client.is_open(), "client open after stale-epoch Key v2")?;

    // Negative: 64-byte Key v1 closes Keyboard v2 client.
    let key_v1 = encode(
        kb,
        Message::Event(Event::KeyboardKey {
            surface: surf,
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyMeaning::Char('z'), 0x1D),
        }),
    )?;
    check_eq(
        client.receive_event(&key_v1),
        ClientOutcome::Closed,
        "Keyboard v2 client rejects 64-byte Key v1",
    )?;

    // Negative: v1 client refuses build_commit_v2 on Surface v1, and 72-byte Key v2 closes Keyboard v1 client.
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let s1 = id(2)?;
    let b1 = id(3)?;
    let seat1 = id(4)?;
    let kb1 = id(5)?;
    for (req, att, bytes) in [
        (
            client_v1
                .build_create_surface(s1)
                .ok_or_else(|| "s1".to_string())?,
            0,
            0,
        ),
        (
            client_v1
                .build_create_buffer(b1, desc)
                .ok_or_else(|| "b1".to_string())?,
            1,
            64,
        ),
        (
            client_v1
                .build_bind(InterfaceId::Seat.number(), seat1)
                .ok_or_else(|| "seat1".to_string())?,
            0,
            0,
        ),
        (
            client_v1
                .build_get_keyboard(seat1, kb1)
                .ok_or_else(|| "kb1".to_string())?,
            0,
            0,
        ),
    ] {
        client_drive_call(&mut srv_v1, &mut client_v1, req, att, bytes)?;
    }
    check_true(
        client_v1
            .build_commit_v2(s1, 1, b1, DamageRectList::new(), 1)
            .is_none(),
        "Surface v1 client refuses build_commit_v2",
    )?;
    let key_v2_on_v1 = encode(
        kb1,
        Message::Event(Event::KeyboardKeyV2 {
            surface: s1,
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: sample_key(KeyMeaning::Char('z'), 0x1D),
            trace: 1,
        }),
    )?;
    check_eq(
        client_v1.receive_event(&key_v2_on_v1),
        ClientOutcome::Closed,
        "Keyboard v1 client rejects 72-byte Key v2",
    )?;
    Ok(())
}

/// Requirement 28 (Server): `Seat` v2 `Capabilities` (`KEYBOARD` bit), absent on v1, reserved bits rejected.
pub fn check_server_r28<S: ServerConformanceV2>() -> Result<(), String> {
    // Positive: Seat v2 emits Capabilities(KEYBOARD).
    let mut srv = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let seat_v2 = bind_iface_ver(&mut srv, InterfaceId::Seat, 2, 2)?;
    let ev = srv
        .pop_event()
        .ok_or_else(|| "missing Seat.Capabilities on Seat v2".to_string())?;
    match decode_iface_event_ver(&ev, InterfaceId::Seat, 2)? {
        (obj, Event::SeatCapabilities { caps }) => {
            check_eq(obj, seat_v2, "Capabilities source")?;
            check_eq(caps, SeatCapabilities::KEYBOARD, "KEYBOARD bit set")?;
            check_eq(caps.bits(), SEAT_CAP_KEYBOARD, "raw KEYBOARD bit")?;
        }
        other => return Err(format!("expected SeatCapabilities, got {other:?}")),
    }

    // Positive: Seat v1 emits no Capabilities event.
    let mut srv_v1 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let _seat_v1 = bind_iface_ver(&mut srv_v1, InterfaceId::Seat, 2, 1)?;
    check_eq(srv_v1.queued_events(), 0, "Seat v1 emits no Capabilities")?;

    // Negative: reserved capability bits (caps & !0x7 != 0) -> OutOfRange(66).
    let bad_caps = raw_frame(seat_v2.get(), seat_evt::CAPABILITIES, &[0x8]);
    check_eq(
        decode_with_interface(&bad_caps, InterfaceId::Seat, 2, Direction::Event),
        Err(ViolationReason::OutOfRange),
        "Seat.Capabilities reserved bit",
    )?;

    // Negative: Capabilities on Seat v1 -> UnknownOperation(67).
    check_eq(
        decode_with_interface(&ev, InterfaceId::Seat, 1, Direction::Event),
        Err(ViolationReason::UnknownOperation),
        "Seat.Capabilities on Seat v1",
    )?;
    Ok(())
}

/// Requirement 28 (Client): `Seat` v2 accepts `Capabilities`, rejects reserved bits and v1 `Capabilities`.
pub fn check_client_r28<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let seat = id(2)?;
    let req = client
        .build_bind(InterfaceId::Seat.number(), seat)
        .ok_or_else(|| "bind Seat v2".to_string())?;
    client_drive_call(&mut srv, &mut client, req, 0, 0)?;
    check_eq(
        client.seat_capabilities(),
        Some(SeatCapabilities::KEYBOARD),
        "client recorded Seat.Capabilities",
    )?;

    // Negative: reserved cap bit closes v2 client.
    let bad_caps = raw_frame(seat.get(), seat_evt::CAPABILITIES, &[0x10]);
    check_eq(
        client.receive_event(&bad_caps),
        ClientOutcome::Closed,
        "v2 client rejects reserved Seat.Capabilities bit",
    )?;

    // Negative: Seat.Capabilities sent to Seat v1 closes v1 client.
    let mut srv_v1 = S::new_session(
        ServerConfig::v0_default(Epoch::new(7)),
        SessionRole::APPLICATION,
    );
    let mut client_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let seat1 = id(2)?;
    let req1 = client_v1
        .build_bind(InterfaceId::Seat.number(), seat1)
        .ok_or_else(|| "bind Seat v1".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req1, 0, 0)?;
    check_eq(client_v1.seat_capabilities(), None, "no caps on v1")?;
    let caps_ev = encode(
        seat1,
        Message::Event(Event::SeatCapabilities {
            caps: SeatCapabilities::KEYBOARD,
        }),
    )?;
    check_eq(
        client_v1.receive_event(&caps_ev),
        ClientOutcome::Closed,
        "v1 client rejects Seat.Capabilities",
    )?;
    Ok(())
}

/// Requirement 29 (Server): `Keyboard` v2 `NamedKey 10..=13` and v1 degradation preserving `HidUsage`.
pub fn check_server_r29<S: ServerConformanceV2>() -> Result<(), String> {
    let scroll_keys = [
        (NamedKey::UP, 0x52u16),
        (NamedKey::DOWN, 0x51u16),
        (NamedKey::PAGE_UP, 0x4Bu16),
        (NamedKey::PAGE_DOWN, 0x4Eu16),
    ];

    // Positive (v2): Keyboard v2 delivers all 4 NamedKey 10..=13 intact.
    let mut srv_v2 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s2 = create_surface_ver(&mut srv_v2, 2, 2)?;
    let v2 = create_app_view(&mut srv_v2, 3, s2)?;
    let seat2 = bind_iface_ver(&mut srv_v2, InterfaceId::Seat, 4, 2)?;
    let kb2 = id(5)?;
    let req_kb2 = encode(
        seat2,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: kb2,
            version: 2,
        }),
    )?;
    expect_reply_ok(srv_v2.send_request(&req_kb2, 0, 0), "GetKeyboard v2")?;
    srv_v2.set_focus(Some(v2));
    let _ = drain_events(&mut srv_v2);

    for (named, usage_id) in scroll_keys {
        check_true(
            srv_v2.send_key_traced(sample_key(KeyMeaning::Named(named), usage_id), 1),
            "send scroll NamedKey v2",
        )?;
        let ev = srv_v2
            .pop_event()
            .ok_or_else(|| "missing Key v2".to_string())?;
        match decode_iface_event_ver(&ev, InterfaceId::Keyboard, 2)? {
            (_, Event::KeyboardKeyV2 { event, .. }) => {
                check_eq(event.meaning, KeyMeaning::Named(named), "v2 NamedKey")?;
                check_eq(event.usage, HidUsage::new(0x07, usage_id), "v2 HidUsage")?;
            }
            other => return Err(format!("expected KeyboardKeyV2, got {other:?}")),
        }
    }

    // Positive (v1 degradation): Keyboard v1 degrades NamedKey 10..=13 -> Char('\0') preserving HidUsage in 64 B frame.
    let mut srv_v1 = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let s1 = create_surface_ver(&mut srv_v1, 2, 1)?;
    let v1 = create_app_view(&mut srv_v1, 3, s1)?;
    let seat1 = bind_iface_ver(&mut srv_v1, InterfaceId::Seat, 4, 1)?;
    let kb1 = id(5)?;
    let req_kb1 = encode(
        seat1,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: kb1,
            version: 1,
        }),
    )?;
    expect_reply_ok(srv_v1.send_request(&req_kb1, 0, 0), "GetKeyboard v1")?;
    srv_v1.set_focus(Some(v1));
    let _ = drain_events(&mut srv_v1);

    for (named, usage_id) in scroll_keys {
        check_true(
            srv_v1.send_key_traced(sample_key(KeyMeaning::Named(named), usage_id), 1),
            "send degraded NamedKey v1",
        )?;
        let ev = srv_v1
            .pop_event()
            .ok_or_else(|| "missing degraded Key v1".to_string())?;
        check_eq(ev.len(), 64, "degraded v1 frame is 64 B")?;
        match decode_iface_event_ver(&ev, InterfaceId::Keyboard, 1)? {
            (_, Event::KeyboardKey { event, .. }) => {
                check_eq(event.meaning, KeyMeaning::Char('\0'), "degraded meaning")?;
                check_eq(
                    event.usage,
                    HidUsage::new(0x07, usage_id),
                    "preserved HidUsage",
                )?;
            }
            other => return Err(format!("expected degraded KeyboardKey, got {other:?}")),
        }
    }

    // Positive raw-frame controls (same template with valid max NamedKey: 9 on v1, 13 on v2).
    let ok_v1 = raw_frame(
        kb1.get(),
        keyboard_evt::KEY,
        &[s1.get(), 7, 0, 1, 0, 0x07, 0x52, 2, 9, 0, 0, 0, 1000, 0],
    );
    check_true(
        decode_with_interface(&ok_v1, InterfaceId::Keyboard, 1, Direction::Event).is_ok(),
        "raw NamedKey 9 control decodes on Keyboard v1",
    )?;
    let ok_v2 = raw_frame(
        kb2.get(),
        keyboard_evt::KEY,
        &[
            s2.get(),
            7,
            0,
            1,
            0,
            0x07,
            0x52,
            2,
            13,
            0,
            0,
            0,
            1000,
            0,
            1,
            0,
        ],
    );
    check_true(
        decode_with_interface(&ok_v2, InterfaceId::Keyboard, 2, Direction::Event).is_ok(),
        "raw NamedKey 13 control decodes on Keyboard v2",
    )?;

    // Negative: NamedKey 10..=13 on v1 wire -> OutOfRange(66); NamedKey 0 or 14 on v2 wire -> OutOfRange(66).
    for raw_nk in 10u32..=13 {
        let bad_v1 = raw_frame(
            kb1.get(),
            keyboard_evt::KEY,
            &[
                s1.get(),
                7,
                0,
                1,
                0,
                0x07,
                0x52,
                2,
                raw_nk,
                0,
                0,
                0,
                1000,
                0,
            ],
        );
        check_eq(
            decode_with_interface(&bad_v1, InterfaceId::Keyboard, 1, Direction::Event),
            Err(ViolationReason::OutOfRange),
            "NamedKey 10..=13 rejected on Keyboard v1 wire",
        )?;
    }
    for raw_nk in [0u32, 14u32] {
        let bad_v2 = raw_frame(
            kb2.get(),
            keyboard_evt::KEY,
            &[
                s2.get(),
                7,
                0,
                1,
                0,
                0x07,
                0x52,
                2,
                raw_nk,
                0,
                0,
                0,
                1000,
                0,
                1,
                0,
            ],
        );
        check_eq(
            decode_with_interface(&bad_v2, InterfaceId::Keyboard, 2, Direction::Event),
            Err(ViolationReason::OutOfRange),
            "NamedKey 0/14 rejected on Keyboard v2 wire",
        )?;
    }
    Ok(())
}

/// Requirement 29 (Client): v2 client accepts `NamedKey 10..=13`; v1 accepts degraded `Char('\0')`; bad values close client.
pub fn check_client_r29<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client = new_v2_client_full::<C>(false);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let surf = id(2)?;
    let view = id(3)?;
    let seat = id(4)?;
    let kb = id(5)?;
    for req in [
        client.build_create_surface(surf),
        client.build_create_app_view(view, surf),
        client.build_bind(InterfaceId::Seat.number(), seat),
        client.build_get_keyboard(seat, kb),
    ] {
        let frame = req.ok_or_else(|| "v2 setup frame".to_string())?;
        client_drive_call(&mut srv, &mut client, frame, 0, 0)?;
    }
    srv.set_focus(Some(view));
    while let Some(ev) = srv.pop_event() {
        check_eq(client.receive_event(&ev), ClientOutcome::Accepted, "Enter")?;
    }
    check_true(
        srv.send_key_traced(sample_key(KeyMeaning::Named(NamedKey::PAGE_DOWN), 0x4E), 5),
        "send PageDown v2",
    )?;
    let ev = srv
        .pop_event()
        .ok_or_else(|| "PageDown event".to_string())?;
    check_eq(
        client.receive_event(&ev),
        ClientOutcome::Accepted,
        "v2 client accepts NamedKey::PageDown",
    )?;
    // Negative: NamedKey 14 closes v2 client.
    let bad_v2 = raw_frame(
        kb.get(),
        keyboard_evt::KEY,
        &[
            surf.get(),
            7,
            0,
            1,
            0,
            0x07,
            0x52,
            2,
            14,
            0,
            0,
            0,
            1000,
            0,
            1,
            0,
        ],
    );
    check_eq(
        client.receive_event(&bad_v2),
        ClientOutcome::Closed,
        "v2 client rejects NamedKey 14",
    )?;

    // v1 client receives degraded Char('\0') and rejects raw NamedKey 10.
    let mut srv_v1 = S::new_session(v2_config(), SessionRole::APPLICATION);
    let mut client_v1 = C::new_client(1, [1; 6]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let s1 = id(2)?;
    let v1 = id(3)?;
    let seat1 = id(4)?;
    let kb1 = id(5)?;
    for req in [
        client_v1.build_create_surface(s1),
        client_v1.build_create_app_view(v1, s1),
        client_v1.build_bind(InterfaceId::Seat.number(), seat1),
        client_v1.build_get_keyboard(seat1, kb1),
    ] {
        let frame = req.ok_or_else(|| "v1 setup frame".to_string())?;
        client_drive_call(&mut srv_v1, &mut client_v1, frame, 0, 0)?;
    }
    srv_v1.set_focus(Some(v1));
    while let Some(ev) = srv_v1.pop_event() {
        check_eq(
            client_v1.receive_event(&ev),
            ClientOutcome::Accepted,
            "v1 Enter",
        )?;
    }
    check_true(
        srv_v1.send_key_traced(sample_key(KeyMeaning::Named(NamedKey::UP), 0x52), 5),
        "send degraded Up v1",
    )?;
    let ev_deg = srv_v1
        .pop_event()
        .ok_or_else(|| "degraded event".to_string())?;
    check_eq(
        client_v1.receive_event(&ev_deg),
        ClientOutcome::Accepted,
        "v1 client accepts degraded Up",
    )?;
    check_eq(
        client_v1.pressed_keys(),
        &[HidUsage::new(0x07, 0x52)],
        "v1 client preserved HidUsage",
    )?;
    let bad_v1 = raw_frame(
        kb1.get(),
        keyboard_evt::KEY,
        &[s1.get(), 7, 0, 1, 0, 0x07, 0x52, 2, 10, 0, 0, 0, 1000, 0],
    );
    check_eq(
        client_v1.receive_event(&bad_v1),
        ClientOutcome::Closed,
        "v1 client rejects NamedKey 10",
    )?;
    Ok(())
}

/// Requirement 30 (Server): Privileged shell extension v2 messages, singleton shell role, and v2 layer policy.
pub fn check_server_r30<S: ServerConformanceV2>() -> Result<(), String> {
    // Negative: non-shell role Bind(0x0100) -> PermissionDenied(3, detail=0x0100).
    let mut srv_app = establish_v2_server::<S>(SessionRole::APPLICATION)?;
    let non_shell_bind = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: id(2)?,
        }),
    )?;
    expect_reply_err(
        srv_app.send_request(&non_shell_bind, 0, 0),
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::ShellManager.number())),
        false,
        "non-shell Bind(ShellManager)",
    )?;

    // Positive: privileged shell role binds ShellManager v2 and creates ShellSurface v2 + v1.
    let mut srv = establish_v2_server::<S>(SessionRole::SHELL)?;
    let mgr = bind_iface_ver(&mut srv, InterfaceId::ShellManager, 2, 2)?;
    let surf_v2 = create_surface_ver(&mut srv, 3, 2)?;
    let sh_v2 = id(4)?;
    let req_sh2 = encode(
        mgr,
        Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: sh_v2,
            version: 2,
            surface: surf_v2,
            role: ShellSurfaceRole::Overlay,
        })),
    )?;
    expect_reply_ok(srv.send_request(&req_sh2, 0, 0), "CreateShellSurface v2")?;
    let _ = drain_events(&mut srv);

    // Positive: SetVisible, SetLayer(Background | Shell | Overlay), SetPlacementV2(Background | Shell | Overlay).
    for visible in [false, true] {
        let req = encode(
            sh_v2,
            Message::Request(Request::Shell(ShellRequest::SetVisible {
                queued_before: 0,
                visible,
            })),
        )?;
        expect_reply_ok(srv.send_request(&req, 0, 0), "ShellSurface.SetVisible")?;
    }
    for layer in [
        ShellLayer::Background,
        ShellLayer::Shell,
        ShellLayer::Overlay,
    ] {
        let req_l = encode(
            sh_v2,
            Message::Request(Request::Shell(ShellRequest::SetLayer {
                queued_before: 0,
                layer,
            })),
        )?;
        expect_reply_ok(
            srv.send_request(&req_l, 0, 0),
            "ShellSurface.SetLayer allowed",
        )?;
        let req_p = encode(
            sh_v2,
            Message::Request(Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer,
                x: 0,
                y: 0,
                width: 800,
                height: 48,
                output_id: 1,
            })),
        )?;
        expect_reply_ok(
            srv.send_request(&req_p, 0, 0),
            "ShellSurface.SetPlacementV2 allowed",
        )?;
    }

    // Negative: SetLayer & SetPlacementV2 reject Application and Trusted with PermissionDenied(0x0101).
    for denied in [ShellLayer::Application, ShellLayer::Trusted] {
        let req_l = encode(
            sh_v2,
            Message::Request(Request::Shell(ShellRequest::SetLayer {
                queued_before: 0,
                layer: denied,
            })),
        )?;
        expect_reply_err(
            srv.send_request(&req_l, 0, 0),
            CallError::PermissionDenied,
            Some(u32::from(InterfaceId::ShellSurface.number())),
            false,
            "SetLayer denied layer",
        )?;
        let req_p = encode(
            sh_v2,
            Message::Request(Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: denied,
                x: 0,
                y: 0,
                width: 800,
                height: 48,
                output_id: 1,
            })),
        )?;
        expect_reply_err(
            srv.send_request(&req_p, 0, 0),
            CallError::PermissionDenied,
            Some(u32::from(InterfaceId::ShellSurface.number())),
            false,
            "SetPlacementV2 denied layer",
        )?;
    }

    // Positive: ShellManager v2 requests (FocusView, AddLogicalOutput, RemoveLogicalOutput).
    let req_focus = encode(
        mgr,
        Message::Request(Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 42,
        })),
    )?;
    expect_reply_ok(srv.send_request(&req_focus, 0, 0), "ShellManager.FocusView")?;
    let req_add_out = encode(
        mgr,
        Message::Request(Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 0,
            y: 0,
            width: 800,
            height: 480,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        })),
    )?;
    expect_reply_ok(
        srv.send_request(&req_add_out, 0, 0),
        "ShellManager.AddLogicalOutput",
    )?;
    let req_rem_out = encode(
        mgr,
        Message::Request(Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 1,
        })),
    )?;
    expect_reply_ok(
        srv.send_request(&req_rem_out, 0, 0),
        "ShellManager.RemoveLogicalOutput",
    )?;

    // Positive: all 4 new ShellManager v2 reserved events round-trip.
    let v2_events = [
        ShellEvent::ViewReady {
            view_id: 1,
            session_id: 2,
        },
        ShellEvent::ViewUnresponsive {
            view_id: 1,
            session_id: 2,
        },
        ShellEvent::ViewRecovered {
            view_id: 1,
            session_id: 2,
        },
        ShellEvent::AppDialogRequested {
            view_id: 3,
            session_id: 2,
            parent_view_id: 1,
            modal: true,
        },
    ];
    for expected in v2_events {
        check_true(srv.emit_shell_event(mgr, expected), "emit shell v2 event")?;
        let raw = srv
            .pop_event()
            .ok_or_else(|| "missing shell v2 event".to_string())?;
        check_eq(
            decode_iface_event_ver(&raw, InterfaceId::ShellManager, 2)?,
            (mgr, Event::Shell(expected)),
            "shell v2 event decoded",
        )?;
    }

    // Positive: v2 shell event still delivers via reserved slot when all C_E = 64 ordinary slots
    // are full (overflow entered).
    let out_ov = bind_iface_ver(&mut srv, InterfaceId::Output, 5, 1)?;
    for idx in 0..C_E {
        check_true(
            srv.emit_output_done(out_ov, (idx as u32) + 1),
            "fill ordinary queue slot before shell v2 reserved event",
        )?;
    }
    check_true(
        !srv.emit_output_done(out_ov, 999),
        "65th ordinary event enters overflow on shell session",
    )?;
    let ov_shell_evt = ShellEvent::ViewReady {
        view_id: 77,
        session_id: 2,
    };
    check_true(
        srv.emit_shell_event(mgr, ov_shell_evt),
        "emit reserved shell v2 event during overflow",
    )?;
    let mut saw_shell_reserved = false;
    while let Some(raw) = srv.pop_event() {
        if let Ok((obj, Event::Shell(ev))) =
            decode_iface_event_ver(&raw, InterfaceId::ShellManager, 2)
            && obj == mgr
            && ev == ov_shell_evt
        {
            saw_shell_reserved = true;
        }
    }
    check_true(
        saw_shell_reserved,
        "reserved shell v2 event delivered during overflow",
    )?;

    // Positive + Negative: ShellSurface v1 keeps Shell-only SetPlacement and rejects v2 opcodes.
    let surf_v1 = create_surface_ver(&mut srv, 6, 2)?;
    let sh_v1 = id(7)?;
    let req_sh1 = encode(
        mgr,
        Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: sh_v1,
            version: 1,
            surface: surf_v1,
            role: ShellSurfaceRole::StatusBar,
        })),
    )?;
    expect_reply_ok(srv.send_request(&req_sh1, 0, 0), "CreateShellSurface v1")?;
    let _ = drain_events(&mut srv);
    let v1_ok = encode(
        sh_v1,
        Message::Request(Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        })),
    )?;
    expect_reply_ok(srv.send_request(&v1_ok, 0, 0), "v1 SetPlacement(Shell)")?;
    let v1_denied = encode(
        sh_v1,
        Message::Request(Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Overlay,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        })),
    )?;
    expect_reply_err(
        srv.send_request(&v1_denied, 0, 0),
        CallError::PermissionDenied,
        Some(u32::from(InterfaceId::ShellSurface.number())),
        false,
        "v1 SetPlacement(Overlay) denied",
    )?;
    let v2_op_on_v1 = encode(
        sh_v1,
        Message::Request(Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        })),
    )?;
    expect_violation(
        &mut srv,
        &v2_op_on_v1,
        ViolationReason::UnknownOperation,
        "SetVisible on ShellSurface v1",
    )?;

    // Negative: v2 ShellManager op on v1 ShellManager -> UnknownOperation(67).
    let mut srv_m1 = establish_v2_server::<S>(SessionRole::SHELL)?;
    let mgr_v1 = bind_iface_ver(&mut srv_m1, InterfaceId::ShellManager, 2, 1)?;
    let focus_on_v1 = encode(
        mgr_v1,
        Message::Request(Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 1,
        })),
    )?;
    expect_violation(
        &mut srv_m1,
        &focus_on_v1,
        ViolationReason::UnknownOperation,
        "FocusView on ShellManager v1",
    )?;

    // Negative: zero view_id, zero output_id, bad transform -> OutOfRange(66).
    let mut srv_bad = establish_v2_server::<S>(SessionRole::SHELL)?;
    let mgr_b = bind_iface_ver(&mut srv_bad, InterfaceId::ShellManager, 2, 2)?;
    let zero_view = raw_frame(mgr_b.get(), shell_manager_req::FOCUS_VIEW, &[0, 0, 0, 0]);
    expect_violation(
        &mut srv_bad,
        &zero_view,
        ViolationReason::OutOfRange,
        "FocusView view_id=0",
    )?;

    let mut srv_bad2 = establish_v2_server::<S>(SessionRole::SHELL)?;
    let mgr_b2 = bind_iface_ver(&mut srv_bad2, InterfaceId::ShellManager, 2, 2)?;
    let zero_out = raw_frame(
        mgr_b2.get(),
        shell_manager_req::REMOVE_LOGICAL_OUTPUT,
        &[0, 0, 0],
    );
    expect_violation(
        &mut srv_bad2,
        &zero_out,
        ViolationReason::OutOfRange,
        "RemoveLogicalOutput output_id=0",
    )?;

    let mut srv_bad3 = establish_v2_server::<S>(SessionRole::SHELL)?;
    let mgr_b3 = bind_iface_ver(&mut srv_bad3, InterfaceId::ShellManager, 2, 2)?;
    let bad_tr = raw_frame(
        mgr_b3.get(),
        shell_manager_req::ADD_LOGICAL_OUTPUT,
        &[0, 0, 0, 0, 800, 480, 4, 1, 1],
    );
    expect_violation(
        &mut srv_bad3,
        &bad_tr,
        ViolationReason::OutOfRange,
        "AddLogicalOutput transform=4",
    )?;

    // Negative: second Bind(0x0100) -> StateViolation(71).
    let mut srv_dup = establish_v2_server::<S>(SessionRole::SHELL)?;
    let _mgr_d = bind_iface_ver(&mut srv_dup, InterfaceId::ShellManager, 2, 2)?;
    let dup_mgr = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: id(3)?,
        }),
    )?;
    expect_violation(
        &mut srv_dup,
        &dup_mgr,
        ViolationReason::StateViolation,
        "second Bind(ShellManager)",
    )?;
    Ok(())
}

/// Requirement 30 (Client): Privileged shell v2 client requests, reserved events, and negative guards.
pub fn check_client_r30<S: ServerConformanceV2, C: ClientConformanceV2>() -> Result<(), String> {
    let mut srv = S::new_session(v2_config(), SessionRole::SHELL);
    let mut client = new_v2_client_full::<C>(true);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let mgr = id(2)?;
    let surf = id(3)?;
    let sh = id(4)?;
    let req_m = client
        .build_bind(InterfaceId::ShellManager.number(), mgr)
        .ok_or_else(|| "bind ShellManager v2".to_string())?;
    client_drive_call(&mut srv, &mut client, req_m, 0, 0)?;
    let req_s = client
        .build_create_surface(surf)
        .ok_or_else(|| "create surface".to_string())?;
    client_drive_call(&mut srv, &mut client, req_s, 0, 0)?;
    let req_sh = client
        .build_create_shell_surface(mgr, sh, surf, ShellSurfaceRole::Overlay)
        .ok_or_else(|| "create ShellSurface v2".to_string())?;
    client_drive_call(&mut srv, &mut client, req_sh, 0, 0)?;

    for (obj, req) in [
        (
            sh,
            ShellRequest::SetVisible {
                queued_before: client.queued_sent(),
                visible: true,
            },
        ),
        (
            sh,
            ShellRequest::SetLayer {
                queued_before: client.queued_sent(),
                layer: ShellLayer::Overlay,
            },
        ),
        (
            sh,
            ShellRequest::SetPlacementV2 {
                queued_before: client.queued_sent(),
                layer: ShellLayer::Background,
                x: 0,
                y: 0,
                width: 800,
                height: 480,
                output_id: 1,
            },
        ),
        (
            mgr,
            ShellRequest::FocusView {
                queued_before: client.queued_sent(),
                view_id: 9,
            },
        ),
        (
            mgr,
            ShellRequest::AddLogicalOutput {
                queued_before: client.queued_sent(),
                x: 0,
                y: 0,
                width: 800,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            },
        ),
        (
            mgr,
            ShellRequest::RemoveLogicalOutput {
                queued_before: client.queued_sent(),
                output_id: 1,
            },
        ),
    ] {
        let frame = client
            .build_shell_request(obj, req)
            .ok_or_else(|| format!("build_shell_request {req:?}"))?;
        client_drive_call(&mut srv, &mut client, frame, 0, 0)?;
    }

    for evt in [
        ShellEvent::ViewReady {
            view_id: 9,
            session_id: 2,
        },
        ShellEvent::ViewUnresponsive {
            view_id: 9,
            session_id: 2,
        },
        ShellEvent::ViewRecovered {
            view_id: 9,
            session_id: 2,
        },
        ShellEvent::AppDialogRequested {
            view_id: 10,
            session_id: 2,
            parent_view_id: 9,
            modal: true,
        },
    ] {
        check_true(srv.emit_shell_event(mgr, evt), "emit shell event")?;
        let raw = srv
            .pop_event()
            .ok_or_else(|| "missing shell event".to_string())?;
        check_eq(
            client.receive_event(&raw),
            ClientOutcome::Accepted,
            "client accepts shell v2 event",
        )?;
    }

    // Negative: bad modal bool on AppDialogRequested closes v2 shell client.
    let bad_dlg = raw_frame(
        mgr.get(),
        shell_manager_evt::APP_DIALOG_REQUESTED,
        &[10, 0, 2, 0, 9, 0, 2],
    );
    check_eq(
        client.receive_event(&bad_dlg),
        ClientOutcome::Closed,
        "bad AppDialogRequested modal closes client",
    )?;

    // Negative: v2 shell event delivered to ShellManager v1 client closes v1 client.
    let mut srv_v1 = S::new_session(ServerConfig::v0_default(Epoch::new(7)), SessionRole::SHELL);
    let mut client_v1 = C::new_v2_client(1, [1; 6], [0; 5], [1, 1]);
    client_establish(&mut srv_v1, &mut client_v1, PROTOCOL_MAJOR, 1)?;
    let mgr1 = id(2)?;
    let req_m1 = client_v1
        .build_bind(InterfaceId::ShellManager.number(), mgr1)
        .ok_or_else(|| "bind ShellManager v1".to_string())?;
    client_drive_call(&mut srv_v1, &mut client_v1, req_m1, 0, 0)?;
    check_true(
        client_v1
            .build_shell_request(
                mgr1,
                ShellRequest::AddLogicalOutput {
                    queued_before: client_v1.queued_sent(),
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 480,
                    transform: OutputTransform::Normal,
                    scale_num: 1,
                    scale_den: 1,
                },
            )
            .is_none(),
        "ShellManager v1 client refuses v2 AddLogicalOutput request",
    )?;
    let v2_evt_on_v1 = encode(
        mgr1,
        Message::Event(Event::Shell(ShellEvent::ViewReady {
            view_id: 1,
            session_id: 2,
        })),
    )?;
    let mut tbl = ObjectTable::with_session(1).map_err(|e| format!("tbl: {e:?}"))?;
    tbl.insert_client(mgr1, InterfaceId::ShellManager, 1)
        .map_err(|e| format!("insert mgr1: {e:?}"))?;
    check_eq(
        decode_event(&v2_evt_on_v1, &tbl),
        Err(ViolationReason::UnknownOperation),
        "ViewReady on ShellManager v1 table",
    )?;
    check_eq(
        client_v1.receive_event(&v2_evt_on_v1),
        ClientOutcome::Closed,
        "v1 shell client rejects ViewReady",
    )?;
    Ok(())
}
