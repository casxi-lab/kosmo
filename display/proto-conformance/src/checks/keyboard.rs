//! Keyboard conformance checks (requirements 16..=18).

use kosmo_proto::{
    C_E, DamageRectList, Event, InterfaceId, Message, PROTOCOL_MAJOR, Request, SessionRole,
};
use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};

use super::{
    bind_seat, check_eq, check_true, client_drive_call, client_establish, create_app_view,
    create_buffer, create_surface, decode_iface_event, default_config, drain_events, encode,
    establish_server, get_keyboard, id,
};
use crate::harness::{ClientConformance, ClientOutcome, ServerConformance};

fn sample_key(usage_id: u16, ch: char, action: KeyAction, nanos: u64) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage_id),
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        action,
        time: MonoTime::from_nanos(nanos),
        synthetic: false,
    }
}

/// Requirement 16 (Server): Focus transition order (synthetic releases, Leave, Enter) and Key fields.
pub fn check_server_r16<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let seat = bind_seat(&mut srv, 2)?;
    let kb = get_keyboard(&mut srv, seat, 3)?;
    let s1 = create_surface(&mut srv, 4)?;
    let v1 = create_app_view(&mut srv, 5, s1)?;
    let s2 = create_surface(&mut srv, 6)?;
    let v2 = create_app_view(&mut srv, 7, s2)?;
    let _ = drain_events(&mut srv);

    // Focus v1, press key A.
    srv.set_focus(Some(v1));
    let press_a = sample_key(0x04, 'a', KeyAction::Press, 500);
    srv.send_key(press_a);

    let ev_enter1 = srv.pop_event().ok_or("missing Enter 1")?;
    let (obj_e1, evt_e1) = decode_iface_event(&ev_enter1, InterfaceId::Keyboard)?;
    check_eq(obj_e1, kb, "Enter 1 keyboard")?;
    let (enter1_epoch, enter1_gen) = match evt_e1 {
        Event::KeyboardEnter {
            surface,
            epoch,
            focus_gen,
        } => {
            check_eq(surface, s1, "Enter 1 surface")?;
            (epoch, focus_gen)
        }
        other => return Err(format!("expected KeyboardEnter, got {other:?}")),
    };

    let ev_key = srv.pop_event().ok_or("missing Key Press")?;
    let (_, evt_key) = decode_iface_event(&ev_key, InterfaceId::Keyboard)?;
    match evt_key {
        Event::KeyboardKey {
            surface,
            epoch,
            focus_gen,
            event,
        } => {
            check_eq(surface, s1, "Key surface")?;
            check_eq(epoch, enter1_epoch, "Key epoch")?;
            check_eq(focus_gen, enter1_gen, "Key focus_gen")?;
            check_eq(event, press_a, "KeyEvent fields preserved")?;
        }
        other => return Err(format!("expected KeyboardKey, got {other:?}")),
    }

    // Switch focus from v1 to v2: synthetic release (old stamp) -> Leave (old stamp) -> Enter (new stamp).
    srv.set_focus(Some(v2));
    let ev_syn = srv.pop_event().ok_or("missing synthetic Release")?;
    let ev_leave = srv.pop_event().ok_or("missing Leave")?;
    let ev_enter2 = srv.pop_event().ok_or("missing Enter 2")?;

    match decode_iface_event(&ev_syn, InterfaceId::Keyboard)?.1 {
        Event::KeyboardKey {
            surface,
            epoch,
            focus_gen,
            event,
        } => {
            check_eq(surface, s1, "synthetic Release surface")?;
            check_eq(epoch, enter1_epoch, "synthetic Release epoch")?;
            check_eq(focus_gen, enter1_gen, "synthetic Release focus_gen")?;
            check_true(event.synthetic, "synthetic flag == true")?;
            check_eq(
                event.action,
                KeyAction::Release,
                "synthetic action == Release",
            )?;
            check_eq(
                event.usage,
                press_a.usage,
                "synthetic usage matches pressed key",
            )?;
        }
        other => return Err(format!("expected synthetic Release, got {other:?}")),
    }

    match decode_iface_event(&ev_leave, InterfaceId::Keyboard)?.1 {
        Event::KeyboardLeave {
            surface,
            epoch,
            focus_gen,
        } => {
            check_eq(surface, s1, "Leave surface")?;
            check_eq(epoch, enter1_epoch, "Leave epoch")?;
            check_eq(focus_gen, enter1_gen, "Leave focus_gen")?;
        }
        other => return Err(format!("expected KeyboardLeave, got {other:?}")),
    }

    match decode_iface_event(&ev_enter2, InterfaceId::Keyboard)?.1 {
        Event::KeyboardEnter {
            surface,
            epoch,
            focus_gen,
        } => {
            check_eq(surface, s2, "Enter 2 surface")?;
            check_eq(epoch, enter1_epoch, "Enter 2 epoch")?;
            check_true(focus_gen > enter1_gen, "Enter 2 focus_gen incremented")?;
        }
        other => return Err(format!("expected KeyboardEnter 2, got {other:?}")),
    }
    Ok(())
}

/// Requirement 16 (Client): Tracks Enter, pressed keys, synthetic release, and Leave.
pub fn check_client_r16<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let seat = id(2)?;
    let kb = id(3)?;
    let s1 = id(4)?;
    let v1 = id(5)?;
    let s2 = id(6)?;
    let v2 = id(7)?;
    for req in [
        client
            .build_bind(InterfaceId::Seat.number(), seat)
            .ok_or("bind seat")?,
        client.build_get_keyboard(seat, kb).ok_or("get_keyboard")?,
        client.build_create_surface(s1).ok_or("create_surface s1")?,
        client
            .build_create_app_view(v1, s1)
            .ok_or("create_app_view v1")?,
        client.build_create_surface(s2).ok_or("create_surface s2")?,
        client
            .build_create_app_view(v2, s2)
            .ok_or("create_app_view v2")?,
    ] {
        client_drive_call(&mut srv, &mut client, req, 0, 0)?;
    }

    srv.set_focus(Some(v1));
    srv.send_key(sample_key(0x04, 'a', KeyAction::Press, 100));
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_eq(client.focused_surface(), Some(s1), "client focused on s1")?;
    check_eq(
        client.pressed_keys(),
        &[HidUsage::new(0x07, 0x04)],
        "client pressed keys",
    )?;

    srv.set_focus(Some(v2));
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_eq(client.focused_surface(), Some(s2), "client focused on s2")?;
    check_true(
        client.pressed_keys().is_empty(),
        "pressed keys cleared on transition",
    )?;
    Ok(())
}

/// Requirement 17 (Client): Epoch filtering, destroyed object filtering, Keyboard.Destroy, immediate Enter.
pub fn check_client_r17<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let s1 = id(2)?;
    let v1 = id(3)?;
    let s2 = id(4)?;
    let seat = id(5)?;
    let kb = id(6)?;
    let r = client.build_create_surface(s1).ok_or("create_surface s1")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client
        .build_create_app_view(v1, s1)
        .ok_or("create_app_view")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client.build_create_surface(s2).ok_or("create_surface s2")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;

    // Focus is already on v1 before Keyboard is created -> immediate Enter on GetKeyboard.
    srv.set_focus(Some(v1));
    let r = client
        .build_bind(InterfaceId::Seat.number(), seat)
        .ok_or("bind seat")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    let r = client.build_get_keyboard(seat, kb).ok_or("get_keyboard")?;
    client_drive_call(&mut srv, &mut client, r, 0, 0)?;
    check_eq(
        client.focused_surface(),
        Some(s1),
        "immediate Enter when focus already on view at Keyboard creation",
    )?;

    let before = client.accepted_keyboard_events();
    // Wrong epoch event must be dropped.
    let stale_epoch_key = encode(
        kb,
        Message::Event(Event::KeyboardKey {
            surface: s1,
            epoch: Epoch::new(999),
            focus_gen: FocusGen::new(1),
            event: sample_key(0x04, 'a', KeyAction::Press, 200),
        }),
    )?;
    check_eq(
        client.receive_event(&stale_epoch_key),
        ClientOutcome::Dropped,
        "client drops stale epoch event",
    )?;
    check_eq(
        client.accepted_keyboard_events(),
        before,
        "dropped stale epoch event does not increment accepted count",
    )?;
    check_true(client.is_open(), "client stays open after stale epoch drop")?;

    // (a) Destroy target Surface s1 -> inbound Keyboard event targeting destroyed Surface is dropped.
    let d_s1 = client.build_destroy(s1).ok_or("destroy s1")?;
    client_drive_call(&mut srv, &mut client, d_s1, 0, 0)?;
    let destroyed_target_key = encode(
        kb,
        Message::Event(Event::KeyboardKey {
            surface: s1,
            epoch: cfg.epoch,
            focus_gen: FocusGen::new(1),
            event: sample_key(0x04, 'a', KeyAction::Press, 250),
        }),
    )?;
    check_eq(
        client.receive_event(&destroyed_target_key),
        ClientOutcome::Dropped,
        "client drops Keyboard event targeting destroyed Surface",
    )?;
    check_eq(
        client.accepted_keyboard_events(),
        before,
        "dropped destroyed-target event does not increment accepted count",
    )?;
    check_true(
        client.is_open(),
        "client stays open after dropping destroyed-target event",
    )?;

    // (b) Destroy Keyboard -> server emits nothing, and inbound event from destroyed Keyboard is dropped.
    let d_kb = client.build_destroy(kb).ok_or("destroy kb")?;
    client_drive_call(&mut srv, &mut client, d_kb, 0, 0)?;
    srv.send_key(sample_key(0x05, 'b', KeyAction::Press, 300));
    check_eq(
        srv.queued_events(),
        0,
        "server emits nothing after Keyboard.Destroy",
    )?;
    let destroyed_source_key = encode(
        kb,
        Message::Event(Event::KeyboardKey {
            surface: s2,
            epoch: cfg.epoch,
            focus_gen: FocusGen::new(1),
            event: sample_key(0x05, 'b', KeyAction::Press, 301),
        }),
    )?;
    check_eq(
        client.receive_event(&destroyed_source_key),
        ClientOutcome::Dropped,
        "client drops Keyboard event from destroyed Keyboard",
    )?;
    check_eq(
        client.accepted_keyboard_events(),
        before,
        "dropped destroyed-source event does not increment accepted count",
    )?;
    check_true(
        client.is_open(),
        "client stays open after dropping destroyed-source event",
    )?;
    Ok(())
}

/// Requirement 18 (Server): C_E = 64 ordinary queue overflow, reserved Overflow, and recovery.
pub fn check_server_r18<S: ServerConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = establish_server::<S>(cfg, SessionRole::APPLICATION)?;
    let seat = bind_seat(&mut srv, 2)?;
    let kb = get_keyboard(&mut srv, seat, 3)?;
    let surf = create_surface(&mut srv, 4)?;
    let view = create_app_view(&mut srv, 5, surf)?;
    let buf = create_buffer(&mut srv, 6, 4, 4, PixelFormat::Rgba8Premul)?;
    let _ = drain_events(&mut srv);

    // Commit a buffer so we can verify must-deliver Buffer.Released still enters reserved slots during overflow.
    let commit = encode(
        surf,
        Message::Request(Request::SurfaceCommit {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
        }),
    )?;
    let _ = srv.send_request(&commit, 0, 0);

    // Set focus so Enter occupies 1 ordinary slot, then fill remaining C_E - 1 slots with Pings.
    srv.set_focus(Some(view));
    for _ in 1..C_E {
        check_true(srv.send_ping(), "filling ordinary queue up to C_E")?;
    }
    check_eq(srv.queued_events(), C_E, "ordinary queue at C_E")?;

    // Next ordinary event (Configure) triggers overflow: 1 Overflow placed in reserved slot (total C_E + 1).
    let _ = srv.configure_view(view, 640, 360);
    check_eq(
        srv.queued_events(),
        C_E + 1,
        "exactly one Overflow queued in reserved slot",
    )?;
    // Additional ordinary events (Key, another Configure) are dropped while in overflow.
    srv.send_key(sample_key(0x04, 'x', KeyAction::Press, 400));
    check_eq(
        srv.queued_events(),
        C_E + 1,
        "ordinary Key dropped during overflow",
    )?;

    // Must-deliver Buffer.Released still enters the reserved slot!
    check_true(srv.latch_and_complete(surf), "latch during overflow")?;
    check_eq(
        srv.queued_events(),
        C_E + 2,
        "must-deliver Buffer.Released accepted during overflow",
    )?;

    // Drain up through Overflow (C_E ordinary + Overflow) and Released.
    let mut saw_overflow = false;
    let mut saw_released = false;
    for _ in 0..(C_E + 2) {
        let ev = srv.pop_event().ok_or("expected queued event")?;
        if let Ok((_, Event::KeyboardOverflow)) = decode_iface_event(&ev, InterfaceId::Keyboard) {
            saw_overflow = true;
        }
        if let Ok((_, Event::BufferReleased { commit_seq: 1 })) =
            decode_iface_event(&ev, InterfaceId::Buffer)
        {
            saw_released = true;
        }
    }
    check_true(saw_overflow, "saw Keyboard.Overflow")?;
    check_true(saw_released, "saw must-deliver Buffer.Released")?;

    // Once Overflow is consumed, server re-sends current Configure and current Enter (no Key/Ping).
    let recovered = drain_events(&mut srv);
    let mut saw_configure = false;
    let mut saw_enter = false;
    for raw in &recovered {
        if let Ok((
            obj,
            Event::AppViewConfigure {
                width: 640,
                height: 360,
            },
        )) = decode_iface_event(raw, InterfaceId::AppView)
            && obj == view
        {
            saw_configure = true;
        }
        if let Ok((obj, Event::KeyboardEnter { surface, .. })) =
            decode_iface_event(raw, InterfaceId::Keyboard)
            && obj == kb
            && surface == surf
        {
            saw_enter = true;
        }
    }
    check_true(saw_configure, "recovery re-sent current Configure")?;
    check_true(saw_enter, "recovery re-sent current Enter")?;
    check_eq(
        recovered.len(),
        2,
        "only Configure and Enter resent on recovery",
    )?;
    Ok(())
}

/// Requirement 18 (Client): On Overflow, treats all keys as released and focus as left until next Enter.
pub fn check_client_r18<S: ServerConformance, C: ClientConformance>() -> Result<(), String> {
    let cfg = default_config();
    let mut srv = S::new_session(cfg, SessionRole::APPLICATION);
    let mut client = C::new_client(2, [2; 6]);
    client_establish(&mut srv, &mut client, PROTOCOL_MAJOR, 2)?;

    let seat = id(2)?;
    let kb = id(3)?;
    let surf = id(4)?;
    let view = id(5)?;
    let buf = id(6)?;
    let desc =
        BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).map_err(|err| format!("{err:?}"))?;
    for (req, att, bytes) in [
        (
            client
                .build_bind(InterfaceId::Seat.number(), seat)
                .ok_or("seat")?,
            0,
            0,
        ),
        (client.build_get_keyboard(seat, kb).ok_or("kb")?, 0, 0),
        (client.build_create_surface(surf).ok_or("surf")?, 0, 0),
        (
            client.build_create_app_view(view, surf).ok_or("view")?,
            0,
            0,
        ),
        (client.build_create_buffer(buf, desc).ok_or("buf")?, 1, 64),
    ] {
        client_drive_call(&mut srv, &mut client, req, att, bytes)?;
    }

    // Focus and press a key.
    srv.set_focus(Some(view));
    srv.send_key(sample_key(0x04, 'a', KeyAction::Press, 100));
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_eq(
        client.focused_surface(),
        Some(surf),
        "focused before overflow",
    )?;
    check_eq(
        client.pressed_keys(),
        &[HidUsage::new(0x07, 0x04)],
        "key pressed before overflow",
    )?;

    // Fill queue to trigger Overflow, then deliver only up to Overflow (before consuming recovery Enter).
    for _ in 0..C_E {
        let _ = srv.send_ping();
    }
    let _ = srv.configure_view(view, 640, 360);
    // Drain C_E + 1 events (the C_E Pings + 1 Overflow) and stop before popping recovery Configure/Enter.
    for _ in 0..=C_E {
        let ev = srv.pop_event().ok_or("expected overflow batch event")?;
        let _ = client.receive_event(&ev);
    }
    check_eq(
        client.focused_surface(),
        None,
        "client treats focus as left on Overflow",
    )?;
    check_true(
        client.pressed_keys().is_empty(),
        "client treats all keys as released on Overflow",
    )?;

    // Consume recovery Configure + Enter -> focus restored.
    while let Some(ev) = srv.pop_event() {
        let _ = client.receive_event(&ev);
    }
    check_eq(
        client.focused_surface(),
        Some(surf),
        "focus restored by recovery Enter",
    )?;
    check_eq(
        client.last_configure(view),
        Some((640, 360)),
        "Configure updated on recovery",
    )?;
    Ok(())
}
