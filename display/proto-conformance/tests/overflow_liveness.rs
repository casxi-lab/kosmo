//! Regression tests for outbound queue overflow behavior on `FrameCredit`
//! and one-shot `PresentationFeedback` in `LoopbackServer`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use kosmo_proto::{
    C_E, DamageRectList, Direction, Event, InterfaceId, Message, ObjectId, ObjectTable,
    PROTOCOL_MAJOR, ReplyStatus, Request, ServerConfig, SessionRole, decode_event,
    decode_with_interface, encode_message_vec,
};
use kosmo_proto_conformance::{LoopbackServer, ServerConformance, ServerConformanceV2};
use kosmo_types::{Epoch, PixelFormat};

fn call(server: &mut LoopbackServer, obj: ObjectId, req: Request, mem_objs: usize) -> Event {
    let bytes = encode_message_vec(obj, &Message::Request(req)).expect("encode call");
    let step = server.send_request(&bytes, mem_objs, if mem_objs > 0 { 64 * 64 * 4 } else { 0 });
    assert!(!step.closed, "call closed session unexpectedly");
    let reply_bytes = step.reply.expect("call must produce reply");
    let (_target, msg) =
        decode_with_interface(&reply_bytes, InterfaceId::Session, 2, Direction::Event)
            .expect("decode reply");
    match msg {
        Message::Event(ev) => ev,
        _ => panic!("expected event reply"),
    }
}

fn queue_req(server: &mut LoopbackServer, obj: ObjectId, req: Request) -> bool {
    let bytes = encode_message_vec(obj, &Message::Request(req)).expect("encode queued");
    let step = server.send_request(&bytes, 0, 0);
    step.closed
}

#[test]
fn loopback_overflow_preserves_frame_credit_last_time_and_feedback_liveness() {
    let mut server =
        LoopbackServer::new_session(ServerConfig::v0_v2(Epoch::new(7)), SessionRole::APPLICATION);
    let mut objects = ObjectTable::with_session(2).unwrap();

    let welcome = call(
        &mut server,
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        0,
    );
    assert!(matches!(welcome, Event::Welcome { .. }));

    let surf = ObjectId::new(2).unwrap();
    let buf = ObjectId::new(3).unwrap();
    let view = ObjectId::new(4).unwrap();
    let seat = ObjectId::new(5).unwrap();
    let kb = ObjectId::new(6).unwrap();
    let fc = ObjectId::new(7).unwrap();
    let fb_presented = ObjectId::new(8).unwrap();
    let fb_discarded = ObjectId::new(9).unwrap();

    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 2,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: buf,
                version: 1,
                width: 8,
                height: 8,
                stride: 32,
                format: PixelFormat::Rgba8Premul,
            },
            1
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                version: 1,
                surface: surf,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: seat,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            seat,
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: kb,
                version: 2,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            surf,
            Request::SurfaceRequestFrame {
                queued_before: 0,
                new_id: fc,
                version: 1,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            surf,
            Request::SurfaceRequestFeedback {
                queued_before: 0,
                new_id: fb_presented,
                version: 1,
                commit_seq: 1,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            surf,
            Request::SurfaceRequestFeedback {
                queued_before: 0,
                new_id: fb_discarded,
                version: 1,
                commit_seq: 2,
            },
            0
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));

    objects
        .insert_client(surf, InterfaceId::Surface, 2)
        .unwrap();
    objects.insert_client(buf, InterfaceId::Buffer, 1).unwrap();
    objects
        .insert_client(view, InterfaceId::AppView, 1)
        .unwrap();
    objects.insert_client(seat, InterfaceId::Seat, 1).unwrap();
    objects.insert_client(kb, InterfaceId::Keyboard, 2).unwrap();
    objects
        .insert_client(fc, InterfaceId::FrameCredit, 1)
        .unwrap();
    objects
        .insert_client(fb_presented, InterfaceId::PresentationFeedback, 1)
        .unwrap();
    objects
        .insert_client(fb_discarded, InterfaceId::PresentationFeedback, 1)
        .unwrap();

    // Drain initial AppView.Configure before filling ordinary queue to C_E.
    while server.pop_event().is_some() {}

    // Fill the ordinary outbound event queue to capacity C_E.
    for _ in 0..C_E {
        assert!(server.send_ping());
    }

    // Trigger overflow via FrameCredit: returns false and MUST NOT pre-advance last_time.
    assert!(!server.emit_frame_credit(fc, 16_000_000, 16_666_667));
    assert!(!server.is_closed());

    // Emit Presented and Discarded during overflow: both return false and MUST NOT retire objects.
    assert!(!server.emit_presentation_presented(fb_presented, 1, 20_000_000, 77));
    assert!(!server.emit_presentation_discarded(fb_discarded, 2, 78));
    assert!(!server.is_closed());

    // Client legitimately destroys both un-delivered PresentationFeedback objects:
    // neither may trigger UnknownObject(68) and the session must stay open.
    assert!(!queue_req(
        &mut server,
        fb_presented,
        Request::PresentationFeedbackDestroy
    ));
    assert!(!queue_req(
        &mut server,
        fb_discarded,
        Request::PresentationFeedbackDestroy
    ));
    assert!(!server.is_closed());

    // Drain all queued events (including KeyboardOverflow) so overflow ends.
    let mut saw_overflow = false;
    while let Some(raw) = server.pop_event() {
        let dec = decode_event(&raw, &objects).expect("decode event");
        if matches!(dec.event, Event::KeyboardOverflow) {
            saw_overflow = true;
        }
    }
    assert!(saw_overflow, "overflow must emit reserved KeyboardOverflow");

    // Re-emitting FrameCredit with the exact same target_time succeeds because
    // last_time was not mutated when overflow rejected the earlier emission.
    assert!(server.emit_frame_credit(fc, 16_000_000, 16_666_667));
    let mut saw_credit = false;
    while let Some(raw) = server.pop_event() {
        let dec = decode_event(&raw, &objects).expect("decode post-overflow event");
        if matches!(
            dec.event,
            Event::FrameCredit {
                target_time: 16_000_000,
                interval_ns: 16_666_667,
            }
        ) {
            saw_credit = true;
        }
    }
    assert!(saw_credit);

    // Session remains healthy for subsequent commits.
    let commit_closed = queue_req(
        &mut server,
        surf,
        Request::SurfaceCommitV2 {
            seq: 1,
            buffer: buf,
            damage: DamageRectList::new(),
            trace: 99,
        },
    );
    assert!(!commit_closed);
}

#[test]
fn loopback_retires_presentation_feedback_without_leaking_object_table_slots() {
    let mut server =
        LoopbackServer::new_session(ServerConfig::v0_v2(Epoch::new(9)), SessionRole::APPLICATION);
    let mut objects = ObjectTable::with_session(2).unwrap();

    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            },
            0,
        ),
        Event::Welcome { .. }
    ));

    let surf = ObjectId::new(2).unwrap();
    let view = ObjectId::new(3).unwrap();
    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 2,
            },
            0,
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut server,
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                version: 1,
                surface: surf,
            },
            0,
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    objects
        .insert_client(surf, InterfaceId::Surface, 2)
        .unwrap();
    objects
        .insert_client(view, InterfaceId::AppView, 1)
        .unwrap();
    while server.pop_event().is_some() {}

    // Exceed MAX_SESSION_OBJECTS by a wide margin (140 consecutive feedback cycles).
    let cycles = (kosmo_proto::MAX_SESSION_OBJECTS + 108).max(140) as u32;
    for i in 0..cycles {
        let fb_id = ObjectId::new(4 + i).unwrap();
        let seq = u64::from(i) + 1;
        assert!(matches!(
            call(
                &mut server,
                surf,
                Request::SurfaceRequestFeedback {
                    queued_before: 0,
                    new_id: fb_id,
                    version: 1,
                    commit_seq: seq,
                },
                0,
            ),
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        objects
            .insert_client(fb_id, InterfaceId::PresentationFeedback, 1)
            .unwrap();
        assert!(server.emit_presentation_presented(fb_id, seq, seq * 1_000_000, seq));
        let mut saw = false;
        while let Some(raw) = server.pop_event() {
            let dec = decode_event(&raw, &objects).expect("decode presented");
            if dec.object == fb_id
                && matches!(
                    dec.event,
                    Event::PresentationPresented { commit_seq, .. } if commit_seq == seq
                )
            {
                saw = true;
                objects.remove(fb_id);
            }
        }
        assert!(saw, "cycle {seq} must receive Presented");
        assert!(!server.is_closed());
    }
}
