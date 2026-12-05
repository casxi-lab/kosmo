//! Seat conformance checks (requirements 14..=15).

use kosmo_proto::{
    InterfaceId, Message, ObjectId, PROTOCOL_MAJOR, Request, SessionRole, ViolationReason,
};
use kosmo_types::{HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};

use super::{
    bind_seat, check_eq, check_true, client_drive_call, client_establish, default_config, encode,
    establish_server, expect_violation, get_keyboard, id,
};
use crate::harness::{ClientConformance, ServerConformance};

/// Requirement 14 (Server): At most one Seat per session and one Keyboard per Seat.
pub fn check_server_r14<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();

    // Second Bind(Seat) -> StateViolation(71).
    let mut srv1 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let _seat1 = bind_seat(&mut srv1, 2)?;
    let bind2 = encode(
        ObjectId::SESSION,
        Message::Request(Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: id(3)?,
        }),
    )?;
    expect_violation(
        &mut srv1,
        &bind2,
        ViolationReason::StateViolation,
        "second Bind(Seat)",
    )?;

    // Second Seat.GetKeyboard -> StateViolation(71).
    let mut srv2 = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let seat2 = bind_seat(&mut srv2, 2)?;
    let _kb1 = get_keyboard(&mut srv2, seat2, 3)?;
    let get_kb2 = encode(
        seat2,
        Message::Request(Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: id(4)?,
            version: 1,
        }),
    )?;
    expect_violation(
        &mut srv2,
        &get_kb2,
        ViolationReason::StateViolation,
        "second Seat.GetKeyboard",
    )?;
    Ok(())
}

/// Requirement 14 (Client): Unique Seat and Keyboard binding lifecycle.
pub fn check_client_r14<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let seat = id(2)?;
    let kb = id(3)?;
    let r = client
        .build_bind(InterfaceId::Seat.number(), seat)
        .ok_or("build_bind Seat")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_get_keyboard(seat, kb)
        .ok_or("build_get_keyboard")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    check_true(client.is_open(), "client bound Seat and Keyboard")?;
    Ok(())
}

/// Requirement 15 (Server): Seat.Destroy cascades to Keyboard and stops keyboard events.
pub fn check_server_r15<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let seat = bind_seat(&mut srv, 2)?;
    let kb = get_keyboard(&mut srv, seat, 3)?;
    let surf = super::create_surface(&mut srv, 4)?;
    let view = super::create_app_view(&mut srv, 5, surf)?;
    let _ = super::drain_events(&mut srv);

    let destroy_seat = encode(seat, Message::Request(Request::SeatDestroy))?;
    check_true(
        !srv.send_request(&destroy_seat, 0, 0).closed,
        "Seat.Destroy",
    )?;

    // Focus/key inputs after Seat.Destroy must produce no keyboard events.
    srv.set_focus(Some(view));
    srv.send_key(KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(100),
        synthetic: false,
    });
    check_eq(
        srv.queued_events(),
        0,
        "no keyboard events after Seat.Destroy",
    )?;

    // Cascaded Keyboard is destroyed -> targeting it gives UnknownObject(68).
    let destroy_kb = encode(kb, Message::Request(Request::KeyboardDestroy))?;
    expect_violation(
        &mut srv,
        &destroy_kb,
        ViolationReason::UnknownObject,
        "cascaded Keyboard destroyed",
    )?;
    Ok(())
}
