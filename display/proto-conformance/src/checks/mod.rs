//! Conformance check suites covering the 18 baseline v1 requirements,
//! 12 compatible v2 and shell-extension v2 requirements, and 6 reconnect
//! and epoch requirements (`1..=36`).

pub mod app_view;
pub mod buffer;
pub mod keyboard;
pub mod reconnect;
pub mod seat;
pub mod session;
pub mod surface;
pub mod v2;

use kosmo_proto::{
    CallError, Event, InterfaceId, MAX_FRAME, Message, ObjectId, ObjectTable, PROTOCOL_MAJOR,
    ReplyStatus, Request, ServerConfig, SessionRole, ViolationReason, decode_with_interface,
    encode_message_vec,
};
use kosmo_types::{Epoch, PixelFormat};

use crate::harness::{
    ClientConformance, ClientConformanceV2, ClientOutcome, ServerConformance, ServerConformanceV2,
    ServerStep,
};
use crate::report::{ConformanceReport, Failure, RequirementReport};
use crate::requirements::{BASE_REQUIREMENT_COUNT, REQUIREMENTS, requirement};

pub(crate) fn check_eq<T: PartialEq + core::fmt::Debug>(
    actual: T,
    expected: T,
    context: &str,
) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{context}: expected {expected:?}, got {actual:?}"))
    }
}

pub(crate) fn check_true(cond: bool, context: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("{context}: condition was false"))
    }
}

pub(crate) fn id(raw: u32) -> Result<ObjectId, String> {
    ObjectId::new(raw).map_err(|err| format!("invalid test object id {raw}: {err:?}"))
}

pub(crate) fn encode(object: ObjectId, message: Message) -> Result<Vec<u8>, String> {
    encode_message_vec(object, &message)
        .map_err(|err| format!("failed to encode {message:?}: {err:?}"))
}

pub(crate) fn default_config() -> ServerConfig {
    let mut cfg = ServerConfig::v0_default(Epoch::new(7));
    cfg.max_session_version = 3;
    cfg.max_versions = [3, 2, 3, 2, 2, 2];
    cfg
}

pub(crate) fn decode_session_event(bytes: &[u8]) -> Result<Event, String> {
    let (_obj, msg) = decode_with_interface(
        bytes,
        InterfaceId::Session,
        1,
        kosmo_proto::Direction::Event,
    )
    .map_err(|err| format!("failed to decode session event: {err:?}"))?;
    match msg {
        Message::Event(evt) => Ok(evt),
        Message::Request(_) => Err("expected Event, decoded Request".to_string()),
    }
}

pub(crate) fn decode_iface_event(
    bytes: &[u8],
    interface: InterfaceId,
) -> Result<(ObjectId, Event), String> {
    let (obj, msg) = decode_with_interface(bytes, interface, 1, kosmo_proto::Direction::Event)
        .map_err(|err| format!("failed to decode {interface:?} event: {err:?}"))?;
    match msg {
        Message::Event(evt) => Ok((obj, evt)),
        Message::Request(_) => Err("expected Event, decoded Request".to_string()),
    }
}

pub(crate) fn expect_reply_ok(step: ServerStep, context: &str) -> Result<(), String> {
    check_true(!step.closed, context)?;
    let bytes = step
        .reply
        .ok_or_else(|| format!("{context}: missing reply frame"))?;
    match decode_session_event(&bytes)? {
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        } => Ok(()),
        other => Err(format!("{context}: expected Reply::Ok, got {other:?}")),
    }
}

pub(crate) fn expect_reply_err(
    step: ServerStep,
    expected_err: CallError,
    expected_detail: Option<u32>,
    expected_closed: bool,
    context: &str,
) -> Result<(), String> {
    check_eq(step.closed, expected_closed, context)?;
    let bytes = step
        .reply
        .ok_or_else(|| format!("{context}: missing reply frame"))?;
    match decode_session_event(&bytes)? {
        Event::Reply { status, detail } => {
            check_eq(status, ReplyStatus::Error(expected_err), context)?;
            if let Some(exp_detail) = expected_detail {
                check_eq(detail, exp_detail, context)?;
            }
            Ok(())
        }
        other => Err(format!("{context}: expected Reply::Error, got {other:?}")),
    }
}

pub(crate) fn expect_violation<S: ServerConformance>(
    server: &mut S,
    frame: &[u8],
    expected_reason: ViolationReason,
    context: &str,
) -> Result<(), String> {
    let step = server.send_request(frame, 0, 0);
    check_true(step.closed, context)?;
    check_true(step.reply.is_none(), context)?;
    check_true(server.is_closed(), context)?;
    let mut found = None;
    while let Some(bytes) = server.pop_event() {
        if let Ok(Event::Violation { reason, .. }) = decode_session_event(&bytes) {
            found = Some(reason);
        }
    }
    check_eq(found, Some(expected_reason), context)
}

pub(crate) fn establish_server<S: ServerConformance>(
    config: ServerConfig,
    role: SessionRole,
) -> Result<S, String> {
    let mut server = S::new_session(config, role);
    let hello = encode(
        ObjectId::SESSION,
        Message::Request(Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: config.max_session_version,
        }),
    )?;
    let step = server.send_request(&hello, 0, 0);
    check_true(!step.closed, "Hello handshake should stay open")?;
    let reply = step
        .reply
        .ok_or_else(|| "Hello handshake missing Welcome".to_string())?;
    match decode_session_event(&reply)? {
        Event::Welcome { .. } => Ok(server),
        other => Err(format!("expected Welcome, got {other:?}")),
    }
}

pub(crate) fn create_surface<S: ServerConformance>(
    server: &mut S,
    new_id_raw: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateSurface {
            queued_before: server.queued_request_count(),
            new_id,
            version: 1,
        }),
    )?;
    let step = server.send_request(&req, 0, 0);
    expect_reply_ok(step, "CreateSurface")?;
    Ok(new_id)
}

pub(crate) fn create_app_view<S: ServerConformance>(
    server: &mut S,
    new_id_raw: u32,
    surface: ObjectId,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateAppView {
            queued_before: server.queued_request_count(),
            new_id,
            version: 1,
            surface,
        }),
    )?;
    let step = server.send_request(&req, 0, 0);
    expect_reply_ok(step, "CreateAppView")?;
    Ok(new_id)
}

pub(crate) fn create_buffer<S: ServerConformance>(
    server: &mut S,
    new_id_raw: u32,
    width: u32,
    height: u32,
    format: PixelFormat,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let bpp = match format {
        PixelFormat::Rgb565 => 2,
        _ => 4,
    };
    let stride = width.saturating_mul(bpp);
    let byte_len = stride.saturating_mul(height) as usize;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::CreateBuffer {
            queued_before: server.queued_request_count(),
            new_id,
            version: 1,
            width,
            height,
            stride,
            format,
        }),
    )?;
    let step = server.send_request(&req, 1, byte_len);
    expect_reply_ok(step, "CreateBuffer")?;
    Ok(new_id)
}

pub(crate) fn bind_seat<S: ServerConformance>(
    server: &mut S,
    new_id_raw: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: server.queued_request_count(),
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id,
        }),
    )?;
    let step = server.send_request(&req, 0, 0);
    expect_reply_ok(step, "Bind(Seat)")?;
    Ok(new_id)
}

pub(crate) fn get_keyboard<S: ServerConformance>(
    server: &mut S,
    seat: ObjectId,
    new_id_raw: u32,
) -> Result<ObjectId, String> {
    let new_id = id(new_id_raw)?;
    let req = encode(
        seat,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: server.queued_request_count(),
            new_id,
            version: 1,
        }),
    )?;
    let step = server.send_request(&req, 0, 0);
    expect_reply_ok(step, "Seat.GetKeyboard")?;
    Ok(new_id)
}

pub(crate) fn drain_events<S: ServerConformance>(server: &mut S) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(ev) = server.pop_event() {
        out.push(ev);
    }
    out
}

pub(crate) fn client_establish<S: ServerConformance, C: ClientConformance>(
    server: &mut S,
    client: &mut C,
    major: u16,
    version: u32,
) -> Result<(), String> {
    let hello = client.build_hello(major, version);
    let step = server.send_request(&hello, 0, 0);
    let reply = step
        .reply
        .ok_or_else(|| "server returned no reply to Hello".to_string())?;
    let outcome = client.receive_reply(&reply);
    check_eq(outcome, ClientOutcome::Accepted, "client Welcome")?;
    Ok(())
}

pub(crate) fn client_drive_call<S: ServerConformance, C: ClientConformance>(
    server: &mut S,
    client: &mut C,
    frame: Vec<u8>,
    attached_objects: usize,
    attached_bytes: usize,
) -> Result<(), String> {
    let step = server.send_request(&frame, attached_objects, attached_bytes);
    check_true(!step.closed, "client_drive_call server closed unexpectedly")?;
    while let Some(ev) = server.pop_event() {
        let outcome = client.receive_event(&ev);
        check_eq(
            outcome,
            ClientOutcome::Accepted,
            "client_drive_call event outcome",
        )?;
    }
    if let Some(reply) = step.reply {
        let outcome = client.receive_reply(&reply);
        check_eq(
            outcome,
            ClientOutcome::Accepted,
            "client_drive_call reply outcome",
        )?;
    }
    Ok(())
}

/// Runs all 17 baseline server-side conformance requirements (`1..=16`, `18`) against `S`.
pub fn run_server_conformance<S: ServerConformance>() -> ConformanceReport {
    let mut reports = Vec::new();
    for req in REQUIREMENTS.iter().take(BASE_REQUIREMENT_COUNT) {
        if !req.side.includes_server() {
            continue;
        }
        let outcome = run_single_server::<S>(req.number).map_err(|reason| Failure {
            requirement: req.number,
            reason,
        });
        reports.push(RequirementReport {
            number: req.number,
            object: req.object,
            side: req.side,
            outcome,
        });
    }
    ConformanceReport { reports }
}

/// Runs all 13 baseline client-side conformance requirements (`1..=5`, `7`, `10`, `12..=14`, `16..=18`)
/// against `C`, paired with `S` as the protocol peer.
pub fn run_client_conformance<S: ServerConformance, C: ClientConformance>() -> ConformanceReport {
    let mut reports = Vec::new();
    for req in REQUIREMENTS.iter().take(BASE_REQUIREMENT_COUNT) {
        if !req.side.includes_client() {
            continue;
        }
        let outcome = run_single_client::<S, C>(req.number).map_err(|reason| Failure {
            requirement: req.number,
            reason,
        });
        reports.push(RequirementReport {
            number: req.number,
            object: req.object,
            side: req.side,
            outcome,
        });
    }
    ConformanceReport { reports }
}

/// Runs all 18 v2/reconnect server-side conformance requirements (`19..=36`) against `S`.
pub fn run_v2_server_conformance<S: ServerConformanceV2>() -> ConformanceReport {
    let mut reports = Vec::new();
    for req in REQUIREMENTS.iter().skip(BASE_REQUIREMENT_COUNT) {
        if !req.side.includes_server() {
            continue;
        }
        let outcome = run_single_server_v2::<S>(req.number).map_err(|reason| Failure {
            requirement: req.number,
            reason,
        });
        reports.push(RequirementReport {
            number: req.number,
            object: req.object,
            side: req.side,
            outcome,
        });
    }
    ConformanceReport { reports }
}

/// Runs all 16 v2/reconnect client-side conformance requirements (`19`, `21..=34`, `36`) against `C`,
/// paired with `S` as the protocol peer.
pub fn run_v2_client_conformance<S: ServerConformanceV2, C: ClientConformanceV2>()
-> ConformanceReport {
    let mut reports = Vec::new();
    for req in REQUIREMENTS.iter().skip(BASE_REQUIREMENT_COUNT) {
        if !req.side.includes_client() {
            continue;
        }
        let outcome = run_single_client_v2::<S, C>(req.number).map_err(|reason| Failure {
            requirement: req.number,
            reason,
        });
        reports.push(RequirementReport {
            number: req.number,
            object: req.object,
            side: req.side,
            outcome,
        });
    }
    ConformanceReport { reports }
}

/// Runs all 35 server-side conformance requirements (`1..=16`, `18..=36`) against `S`.
pub fn run_full_server_conformance<S: ServerConformanceV2>() -> ConformanceReport {
    let mut base = run_server_conformance::<S>();
    let mut ext = run_v2_server_conformance::<S>();
    base.reports.append(&mut ext.reports);
    base
}

/// Runs all 29 client-side conformance requirements (`1..=5`, `7`, `10`, `12..=14`, `16..=19`,
/// `21..=34`, `36`) against `C`, paired with `S` as the protocol peer.
pub fn run_full_client_conformance<S: ServerConformanceV2, C: ClientConformanceV2>()
-> ConformanceReport {
    let mut base = run_client_conformance::<S, C>();
    let mut ext = run_v2_client_conformance::<S, C>();
    base.reports.append(&mut ext.reports);
    base
}

fn run_single_server_v2<S: ServerConformanceV2>(number: u8) -> Result<(), String> {
    let _ = requirement(number).ok_or_else(|| format!("unknown requirement {number}"))?;
    match number {
        19 => v2::check_server_r19::<S>(),
        20 => v2::check_server_r20::<S>(),
        21 => v2::check_server_r21::<S>(),
        22 => v2::check_server_r22::<S>(),
        23 => v2::check_server_r23::<S>(),
        24 => v2::check_server_r24::<S>(),
        25 => v2::check_server_r25::<S>(),
        26 => v2::check_server_r26::<S>(),
        27 => v2::check_server_r27::<S>(),
        28 => v2::check_server_r28::<S>(),
        29 => v2::check_server_r29::<S>(),
        30 => v2::check_server_r30::<S>(),
        31 => reconnect::check_server_r31::<S>(),
        32 => reconnect::check_server_r32::<S>(),
        33 => reconnect::check_server_r33::<S>(),
        34 => reconnect::check_server_r34::<S>(),
        35 => reconnect::check_server_r35::<S>(),
        36 => reconnect::check_server_r36::<S>(),
        other => Err(format!("requirement {other} has no v2 server-side check")),
    }
}

fn run_single_client_v2<S: ServerConformanceV2, C: ClientConformanceV2>(
    number: u8,
) -> Result<(), String> {
    let _ = requirement(number).ok_or_else(|| format!("unknown requirement {number}"))?;
    match number {
        19 => v2::check_client_r19::<S, C>(),
        21 => v2::check_client_r21::<S, C>(),
        22 => v2::check_client_r22::<S, C>(),
        23 => v2::check_client_r23::<S, C>(),
        24 => v2::check_client_r24::<S, C>(),
        25 => v2::check_client_r25::<S, C>(),
        26 => v2::check_client_r26::<S, C>(),
        27 => v2::check_client_r27::<S, C>(),
        28 => v2::check_client_r28::<S, C>(),
        29 => v2::check_client_r29::<S, C>(),
        30 => v2::check_client_r30::<S, C>(),
        31 => reconnect::check_client_r31::<S, C>(),
        32 => reconnect::check_client_r32::<S, C>(),
        33 => reconnect::check_client_r33::<S, C>(),
        34 => reconnect::check_client_r34::<S, C>(),
        36 => reconnect::check_client_r36::<S, C>(),
        other => Err(format!("requirement {other} has no v2 client-side check")),
    }
}

fn run_single_server<S: ServerConformance>(number: u8) -> Result<(), String> {
    let _ = requirement(number).ok_or_else(|| format!("unknown requirement {number}"))?;
    match number {
        1 => session::check_server_r01::<S>(),
        2 => session::check_server_r02::<S>(),
        3 => session::check_server_r03::<S>(),
        4 => session::check_server_r04::<S>(),
        5 => session::check_server_r05::<S>(),
        6 => buffer::check_server_r06::<S>(),
        7 => buffer::check_server_r07::<S>(),
        8 => buffer::check_server_r08::<S>(),
        9 => surface::check_server_r09::<S>(),
        10 => surface::check_server_r10::<S>(),
        11 => surface::check_server_r11::<S>(),
        12 => app_view::check_server_r12::<S>(),
        13 => app_view::check_server_r13::<S>(),
        14 => seat::check_server_r14::<S>(),
        15 => seat::check_server_r15::<S>(),
        16 => keyboard::check_server_r16::<S>(),
        18 => keyboard::check_server_r18::<S>(),
        other => Err(format!("requirement {other} has no server-side check")),
    }
}

fn run_single_client<S: ServerConformance, C: ClientConformance>(number: u8) -> Result<(), String> {
    let _ = requirement(number).ok_or_else(|| format!("unknown requirement {number}"))?;
    match number {
        1 => session::check_client_r01::<S, C>(),
        2 => session::check_client_r02::<S, C>(),
        3 => session::check_client_r03::<S, C>(),
        4 => session::check_client_r04::<S, C>(),
        5 => session::check_client_r05::<S, C>(),
        7 => buffer::check_client_r07::<S, C>(),
        10 => surface::check_client_r10::<S, C>(),
        12 => app_view::check_client_r12::<S, C>(),
        13 => app_view::check_client_r13::<S, C>(),
        14 => seat::check_client_r14::<S, C>(),
        16 => keyboard::check_client_r16::<S, C>(),
        17 => keyboard::check_client_r17::<S, C>(),
        18 => keyboard::check_client_r18::<S, C>(),
        other => Err(format!("requirement {other} has no client-side check")),
    }
}

/// Encodes a raw frame with explicit header and 4-byte word payload (used for negative wire cases).
pub(crate) fn raw_frame(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let len = 8 + words.len() * 4;
    let mut out = Vec::with_capacity(len.min(MAX_FRAME));
    out.extend_from_slice(&object.to_le_bytes());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(len as u16).to_le_bytes());
    for word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

/// Ensures `ObjectTable` helper compiles cleanly without warnings in callers.
pub(crate) fn _dummy_table() -> ObjectTable {
    ObjectTable::new_connected()
}
