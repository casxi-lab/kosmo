//! Seat conformance checks (requirements 14..=15).

use kosmo_proto::{
    Event, InterfaceId, Message, ObjectId, PROTOCOL_MAJOR, Request, SessionRole, ViolationReason,
};
use kosmo_types::{FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};

use super::{
    bind_seat, check_eq, check_true, client_drive_call, client_establish, decode_iface_event,
    default_config, encode, establish_server, expect_violation, get_keyboard, id,
};
use crate::harness::{ClientConformance, ClientOutcome, ServerConformance};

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

fn verify_duplicate_rejection<S: ServerConformance, C: ClientConformance>(
    srv: &mut S,
    client: &mut C,
    frame: Option<Vec<u8>>,
    expected_opcode: u16,
    expected_object: u32,
    label: &str,
) -> Result<(), String> {
    if let Some(dup_req) = frame {
        let step = srv.send_request(&dup_req, 0, 0);
        check_true(step.closed, &format!("server closes on {label}"))?;
        let ev = srv
            .pop_event()
            .ok_or_else(|| format!("missing Violation on {label}"))?;
        check_eq(
            decode_iface_event(&ev, InterfaceId::Session)?,
            (
                ObjectId::SESSION,
                Event::Violation {
                    reason: ViolationReason::StateViolation,
                    opcode: expected_opcode,
                    object: expected_object,
                },
            ),
            &format!("{label} violation reason"),
        )?;
        check_eq(
            client.receive_event(&ev),
            ClientOutcome::Closed,
            &format!("client closes on {label} Violation"),
        )?;
        check_true(!client.is_open(), &format!("client closed after {label}"))?;
    } else {
        check_true(
            client.is_open(),
            &format!("client stays open when refusing {label} locally"),
        )?;
    }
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
    let surf = id(4)?;
    let view = id(5)?;
    let r = client
        .build_bind(InterfaceId::Seat.number(), seat)
        .ok_or("build_bind Seat")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_get_keyboard(seat, kb)
        .ok_or("build_get_keyboard")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client.build_create_surface(surf).ok_or("create_surface")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_create_app_view(view, surf)
        .ok_or("create_app_view")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    check_true(client.is_open(), "client bound Seat and Keyboard")?;

    // Bound Keyboard actively receives focus and key events.
    srv.set_focus(Some(view));
    let press_a = KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(100),
        synthetic: false,
    };
    srv.send_key(press_a);
    while let Some(ev) = srv.pop_event() {
        check_eq(
            client.receive_event(&ev),
            ClientOutcome::Accepted,
            "client accepts post-bind Keyboard events",
        )?;
    }
    check_eq(
        client.focused_surface(),
        Some(surf),
        "bound Keyboard updates focused_surface",
    )?;
    check_eq(
        client.pressed_keys(),
        &[HidUsage::new(0x07, 0x04)],
        "bound Keyboard tracks pressed key",
    )?;

    // Seat.Destroy cascades to Keyboard on the client and allows re-binding a new Seat/Keyboard.
    let before = client.accepted_keyboard_events();
    let d_seat = client.build_destroy(seat).ok_or("build_destroy Seat")?;
    client_drive_call(&mut srv, &mut client, d_seat, 0, 0)?;
    let late_kb_event = encode(
        kb,
        Message::Event(Event::KeyboardKey {
            surface: surf,
            epoch: cfg.epoch,
            focus_gen: FocusGen::new(1),
            event: press_a,
        }),
    )?;
    check_eq(
        client.receive_event(&late_kb_event),
        ClientOutcome::Dropped,
        "client drops late event for Keyboard cascaded by Seat.Destroy",
    )?;
    check_eq(
        client.accepted_keyboard_events(),
        before,
        "dropped cascaded Keyboard event does not increment accepted count",
    )?;
    check_true(
        client.is_open(),
        "client stays open after Seat.Destroy cascade",
    )?;

    let seat2 = id(6)?;
    let kb2 = id(7)?;
    let r = client
        .build_bind(InterfaceId::Seat.number(), seat2)
        .ok_or("re-bind Seat after Seat.Destroy")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_get_keyboard(seat2, kb2)
        .ok_or("re-create Keyboard after Seat.Destroy")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    check_eq(
        client.focused_surface(),
        Some(surf),
        "re-bound Keyboard receives immediate Enter for focused view",
    )?;

    // Second Seat.GetKeyboard while kb2 is live.
    let dup_kb = client.build_get_keyboard(seat2, id(8)?);
    verify_duplicate_rejection(
        &mut srv,
        &mut client,
        dup_kb,
        kosmo_proto::seat_req::GET_KEYBOARD,
        seat2.get(),
        "second Seat.GetKeyboard",
    )?;

    // Second Bind(Seat) while a Seat is live.
    let mut srv2 = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client2 = C::new_client(2, [2; 6]);
    client_establish(&mut srv2, &mut client2, PROTOCOL_MAJOR, 2)?;
    let first_seat = id(2)?;
    let r = client2
        .build_bind(InterfaceId::Seat.number(), first_seat)
        .ok_or("bind first Seat")?;
    client_drive_call(&mut srv2, &mut client2, r, 0, 0)?;
    let dup_seat = client2.build_bind(InterfaceId::Seat.number(), id(3)?);
    verify_duplicate_rejection(
        &mut srv2,
        &mut client2,
        dup_seat,
        kosmo_proto::session_req::BIND,
        ObjectId::SESSION.get(),
        "second Bind(Seat)",
    )?;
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
