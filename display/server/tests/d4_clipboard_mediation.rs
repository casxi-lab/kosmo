//! Display-server outer clipboard mediation tests verifying delegation to
//! `kosmo-clipboard`: single authority, focus and surface gating, fresh input
//! serials and press-to-release acceptance, eager snapshot survival after
//! provider exit, focused-only offer disclosure, absence replies, exact and
//! over-limit resource bounds, global pending-read limits with stalled-reader
//! delivery timeout, uniform non-provider revocation, and restricted-mode
//! boundary clearing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers and assertions"
)]

use kosmo_indicator::PolicyUpdate;
use kosmo_proto::{
    CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, Direction, Event,
    InterfaceId, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_FRAME,
    MAX_FRAME_V2, Message, ObjectId, PROTOCOL_MAJOR, ReplyStatus, Request, ServerConfig,
    SessionQuotas, SessionRole, ViolationReason, decode_with_interface, encode_message,
};
use kosmo_server::{
    CLIPBOARD_DELIVERY_TIMEOUT_NS, ClipboardLimits, DEFAULT_MAX_PENDING_READS, PeerId, PolicyTable,
    ServerCore, ServerSessionId, WindowPolicy,
};
use kosmo_types::{Epoch, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
use kosmo_wm::FullscreenPolicy;

const CLIPBOARD_DETAIL: u32 = InterfaceId::Clipboard.number() as u32;

fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME_V2];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

fn decode_session_evt(bytes: &[u8]) -> Event {
    let (_, msg) = decode_with_interface(bytes, InterfaceId::Session, 2, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => evt,
        other => panic!("expected Session Event, got {other:?}"),
    }
}

fn decode_clipboard_evt(bytes: &[u8]) -> (ObjectId, Event) {
    let (obj, msg) =
        decode_with_interface(bytes, InterfaceId::Clipboard, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => (obj, evt),
        other => panic!("expected Clipboard Event, got {other:?}"),
    }
}

fn decode_keyboard_evt(bytes: &[u8]) -> (ObjectId, Event) {
    let (obj, msg) =
        decode_with_interface(bytes, InterfaceId::Keyboard, 2, Direction::Event).unwrap();
    match msg {
        Message::Event(evt) => (obj, evt),
        other => panic!("expected Keyboard Event, got {other:?}"),
    }
}

fn tag(s: &str) -> ClipboardTypeTag {
    ClipboardTypeTag::from_str_checked(s).unwrap()
}

fn type_list(tags: &[&str]) -> ClipboardTypeList {
    let mut list = ClipboardTypeList::new();
    for s in tags {
        list.push(tag(s)).unwrap();
    }
    list
}

fn payload(bytes: &[u8]) -> ClipboardPayload {
    ClipboardPayload::from_slice(bytes).unwrap()
}

fn make_v2_core(peers: &[PeerId]) -> ServerCore<FullscreenPolicy> {
    let cfg = ServerConfig::v0_v2(Epoch::new(1));
    let mut pt = PolicyTable::new(SessionQuotas::default());
    for &p in peers {
        pt.insert(p, SessionRole::APPLICATION, None);
    }
    ServerCore::new(cfg, 8, &[], pt, FullscreenPolicy::new(320, 240)).unwrap()
}

struct ClientHandles {
    sess: ServerSessionId,
    surf: ObjectId,
    view: ObjectId,
    kb: ObjectId,
    clip: ObjectId,
}

fn open_v2_client<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    peer: PeerId,
    bind_clipboard: bool,
) -> ClientHandles {
    let sess = core.open_session(peer).unwrap();
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
    );
    let step = core.send_request(sess, &hello, 0, 0);
    assert!(!step.closed);
    assert!(matches!(
        decode_session_evt(&step.reply.unwrap()),
        Event::Welcome {
            session_version: 2,
            ..
        }
    ));

    let surf = oid(2);
    let view = oid(3);
    let seat = oid(4);
    let kb = oid(5);
    let clip = oid(6);

    for req in [
        (
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: surf,
                version: 2,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: view,
                surface: surf,
                version: 2,
            },
        ),
        (
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 2,
                new_id: seat,
            },
        ),
        (
            seat,
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: kb,
                version: 2,
            },
        ),
    ] {
        let frame = encode_req(req.0, req.1);
        let rep = core.send_request(sess, &frame, 0, 0);
        assert!(!rep.closed);
        assert!(matches!(
            decode_session_evt(&rep.reply.unwrap()),
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
    }

    if bind_clipboard {
        let frame = encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Clipboard.number(),
                version: 1,
                new_id: clip,
            },
        );
        let rep = core.send_request(sess, &frame, 0, 0);
        assert!(!rep.closed);
        assert!(matches!(
            decode_session_evt(&rep.reply.unwrap()),
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
    }

    // Drain initial configure / focus events.
    while core.pop_event(sess).is_some() {}

    ClientHandles {
        sess,
        surf,
        view,
        kb,
        clip,
    }
}

fn send_clipboard_call<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
    clip: ObjectId,
    req: Request,
) -> (ReplyStatus, u32) {
    let frame = encode_req(clip, req);
    let step = core.send_request(sess, &frame, 0, 0);
    assert!(!step.closed, "clipboard call unexpectedly closed session");
    match decode_session_evt(&step.reply.expect("missing Reply")) {
        Event::Reply { status, detail } => (status, detail),
        other => panic!("expected Reply, got {other:?}"),
    }
}

fn drain_all_events<P: WindowPolicy>(
    core: &mut ServerCore<P>,
    sess: ServerSessionId,
) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(frame) = core.pop_event(sess) {
        out.push(frame);
    }
    out
}

fn make_key(usage: u16, ch: char, action: KeyAction, time_ns: u64, synthetic: bool) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x0007, usage),
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        action,
        time: MonoTime::from_nanos(time_ns),
        synthetic,
    }
}

#[test]
fn cb_s01_single_authority_round_trip() {
    let mut core = make_v2_core(&[PeerId(1)]);
    let c = open_v2_client(&mut core, PeerId(1), true);
    assert_eq!(core.session(c.sess).unwrap().live_child_objects(), 5);
    assert!(!core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_version(), 0);
    assert_eq!(core.clipboard_quota_bytes(c.sess), 0);

    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    let (status, detail) = send_clipboard_call(
        &mut core,
        c.sess,
        c.clip,
        Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: c.surf,
            input_serial: 0,
            types: type_list(&["application/x-kosmo-math;v=1", "text/plain"]),
            payload: payload(b"6*7"),
        },
    );
    assert_eq!((status, detail), (ReplyStatus::Ok, 0));
    assert!(core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_version(), 1);
    assert_eq!(core.clipboard_quota_bytes(c.sess), 3);

    // Focused session receives OfferAvailable matching the sealed snapshot.
    let offer_ev = core.pop_event(c.sess).expect("OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&offer_ev),
        (
            c.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: type_list(&["application/x-kosmo-math;v=1", "text/plain"]),
            }
        )
    );

    // ReadSnapshot enqueues reserved SnapshotData BEFORE returning Reply(Ok).
    let read_frame = encode_req(
        c.clip,
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: c.surf,
            input_serial: 0,
            expected_version: 1,
            wanted_type: tag("text/plain"),
        },
    );
    let step = core.send_request(c.sess, &read_frame, 0, 0);
    assert!(!step.closed);
    assert_eq!(core.queued_event_count(c.sess), 1);
    assert_eq!(core.clipboard_pending_reads(), 1);
    assert_eq!(
        decode_session_evt(&step.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );

    let snap_ev = core.pop_event(c.sess).expect("SnapshotData");
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(
        decode_clipboard_evt(&snap_ev),
        (
            c.clip,
            Event::ClipboardSnapshotData {
                version: 1,
                type_tag: tag("text/plain"),
                payload: payload(b"6*7"),
            }
        )
    );

    #[cfg(feature = "call-probes")]
    assert!(
        kosmo_server::probes::recorded().contains(&"kosmo-clipboard::step"),
        "outer ServerCore must record kosmo-clipboard::step probe"
    );

    // Queue two unread SnapshotData deliveries, then destroy the Clipboard object:
    // ClipboardDestroy must purge queued SnapshotData events and release pending reads.
    for _ in 0..2 {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                c.sess,
                c.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: c.surf,
                    input_serial: 0,
                    expected_version: 1,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
    }
    assert_eq!(core.clipboard_pending_reads(), 2);
    assert_eq!(core.queued_event_count(c.sess), 2);

    // Destroying the Clipboard object retires the live handle and releases pending reads.
    let destroy = encode_req(c.clip, Request::ClipboardDestroy);
    let step = core.send_request(c.sess, &destroy, 0, 0);
    assert!(!step.closed);
    assert_eq!(core.session(c.sess).unwrap().live_child_objects(), 4);
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(core.queued_event_count(c.sess), 0);
}

#[test]
fn cb_s02_non_focused_session_rejected() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"secret"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);

    // Background session B must be denied both ReadSnapshot and SetSnapshot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.queued_event_count(b.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"injected"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);
    assert_eq!(core.clipboard_quota_bytes(a.sess), 6);
    assert_eq!(core.clipboard_quota_bytes(b.sess), 0);
}

#[test]
fn cb_s03_unfocused_same_session_surface_rejected() {
    let mut core = make_v2_core(&[PeerId(1)]);
    let c = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    // Create a second auxiliary surface without focus (no view attached).
    let aux_surf = oid(10);
    let create_aux = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: aux_surf,
            version: 2,
        },
    );
    assert!(matches!(
        decode_session_evt(&core.send_request(c.sess, &create_aux, 0, 0).reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));

    // Seed valid snapshot on focused main surface.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"main"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c.sess);

    // Same session naming unfocused auxiliary surface is rejected on both Set and Read.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: aux_surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"spoof"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: aux_surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);
    assert_eq!(core.queued_event_count(c.sess), 0);

    // Creating a Popup on aux_surf moves focus to the Popup via FullscreenPolicy:
    // now aux_surf IS the focused surface (accepted), while c.surf is NOT focused (rejected).
    let popup_view = oid(11);
    let create_popup = encode_req(
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: popup_view,
            surface: aux_surf,
            parent: c.surf,
            anchor_x: 10,
            anchor_y: 10,
            anchor_width: 40,
            anchor_height: 20,
            width: 120,
            height: 80,
            version: 1,
        },
    );
    assert!(matches!(
        decode_session_evt(
            &core
                .send_request(c.sess, &create_popup, 0, 0)
                .reply
                .unwrap()
        ),
        Event::Reply {
            status: ReplyStatus::Ok,
            ..
        }
    ));
    let _ = drain_all_events(&mut core, c.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: aux_surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let snap = core
        .pop_event(c.sess)
        .expect("SnapshotData on focused Popup");
    assert_eq!(
        decode_clipboard_evt(&snap),
        (
            c.clip,
            Event::ClipboardSnapshotData {
                version: 1,
                type_tag: tag("text/plain"),
                payload: payload(b"main"),
            }
        )
    );
}

#[test]
fn cb_s04_stale_input_serial_rejected() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let c = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    let t1 = core
        .send_key_traced(
            make_key(0x0006, 'c', KeyAction::Press, 1_000, false),
            MonoTime::from_nanos(1_000),
            0,
        )
        .unwrap();
    let _ = drain_all_events(&mut core, c.sess);
    assert_eq!(core.clipboard_min_fresh_serial(), t1);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t1,
                types: type_list(&["text/plain"]),
                payload: payload(b"v1"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c.sess);

    // Advance min_fresh_serial with a newer non-synthetic KeyPress.
    let _ = core.send_key_traced(
        make_key(0x0006, 'c', KeyAction::Release, 2_000, false),
        MonoTime::from_nanos(2_000),
        0,
    );
    let t2 = core
        .send_key_traced(
            make_key(0x0019, 'v', KeyAction::Press, 3_000, false),
            MonoTime::from_nanos(3_000),
            0,
        )
        .unwrap();
    assert!(t2 > t1);
    assert_eq!(core.clipboard_min_fresh_serial(), t2);
    let _ = drain_all_events(&mut core, c.sess);

    // Replaying older serial t1 (< t2) must be rejected on both Read and Set.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t1,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.queued_event_count(c.sess), 0);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t1,
                types: type_list(&["text/plain"]),
                payload: payload(b"stale"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);

    // Using fresh serial t2 succeeds.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t2,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let snap = core.pop_event(c.sess).expect("SnapshotData");
    assert_eq!(
        decode_clipboard_evt(&snap),
        (
            c.clip,
            Event::ClipboardSnapshotData {
                version: 1,
                type_tag: tag("text/plain"),
                payload: payload(b"v1"),
            }
        )
    );

    // A non-synthetic KeyPress routed to a v1-keyboard client MUST still advance the
    // global clipboard_min_fresh_serial so a v2 client cannot replay a pre-switch serial.
    let t2_rel = core
        .send_key_traced(
            make_key(0x0019, 'v', KeyAction::Release, 4_000, false),
            MonoTime::from_nanos(4_000),
            0,
        )
        .unwrap();
    let _ = drain_all_events(&mut core, c.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t2_rel,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c.sess);

    let v1_sess = core.open_session(PeerId(2)).unwrap();
    let v1_surf = oid(2);
    let v1_view = oid(3);
    let v1_seat = oid(4);
    let v1_kb = oid(5);
    for (obj, req) in [
        (
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: v1_surf,
                version: 1,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: v1_view,
                surface: v1_surf,
                version: 1,
            },
        ),
        (
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: v1_seat,
            },
        ),
        (
            v1_seat,
            Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: v1_kb,
                version: 1,
            },
        ),
    ] {
        let frame = encode_req(obj, req);
        assert!(!core.send_request(v1_sess, &frame, 0, 0).closed);
    }
    core.set_focus(Some((v1_sess, v1_view)));
    let _ = drain_all_events(&mut core, v1_sess);
    let _ = drain_all_events(&mut core, c.sess);

    let t3_v1 = core
        .send_key_traced(
            make_key(0x0004, 'a', KeyAction::Press, 5_000, false),
            MonoTime::from_nanos(5_000),
            0,
        )
        .unwrap();
    assert!(t3_v1 > t2_rel);
    assert_eq!(core.clipboard_min_fresh_serial(), t3_v1);
    let _ = drain_all_events(&mut core, v1_sess);

    // Refocus v2 client C without routing any new key: replaying pre-switch t2_rel is denied.
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: t2_rel,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.queued_event_count(c.sess), 0);
}

#[test]
fn cb_s05_press_release_accepted_and_forged_future_serial_rejected() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);

    // Route non-synthetic Press followed by Release to session A.
    let press_trace = core
        .send_key_traced(
            make_key(0x0006, 'c', KeyAction::Press, 10_000, false),
            MonoTime::from_nanos(10_000),
            0,
        )
        .unwrap();
    let release_trace = core
        .send_key_traced(
            make_key(0x0006, 'c', KeyAction::Release, 20_000, false),
            MonoTime::from_nanos(20_000),
            0,
        )
        .unwrap();
    assert!(release_trace > press_trace);
    assert_eq!(core.clipboard_min_fresh_serial(), press_trace);

    // Verify wire KeyboardKeyV2 carried both traces to A.
    let k1 = decode_keyboard_evt(&core.pop_event(a.sess).unwrap());
    let k2 = decode_keyboard_evt(&core.pop_event(a.sess).unwrap());
    assert!(matches!(
        k1,
        (obj, Event::KeyboardKeyV2 { trace, .. }) if obj == a.kb && trace == press_trace
    ));
    assert!(matches!(
        k2,
        (obj, Event::KeyboardKeyV2 { trace, .. }) if obj == a.kb && trace == release_trace
    ));

    // SetSnapshot and ReadSnapshot carrying release_trace MUST be accepted.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: release_trace,
                types: type_list(&["text/plain"]),
                payload: payload(b"after-release"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: release_trace,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);

    // Forged future serial strictly above A's last_routed_input_serial MUST be denied.
    let forged = release_trace + 1;
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: forged,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: forged,
                types: type_list(&["text/plain"]),
                payload: payload(b"forged"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );

    // KeyAction::Repeat (non-synthetic) on a held key MUST NOT advance global
    // clipboard_min_fresh_serial, while still updating session A's last_routed_input_serial.
    let d_press_trace = core
        .send_key_traced(
            make_key(0x0007, 'd', KeyAction::Press, 22_000, false),
            MonoTime::from_nanos(22_000),
            0,
        )
        .unwrap();
    assert_eq!(core.clipboard_min_fresh_serial(), d_press_trace);
    let repeat_trace = core
        .send_key_traced(
            make_key(0x0007, 'd', KeyAction::Repeat, 25_000, false),
            MonoTime::from_nanos(25_000),
            0,
        )
        .unwrap();
    assert!(repeat_trace > d_press_trace);
    assert_eq!(
        core.clipboard_min_fresh_serial(),
        d_press_trace,
        "KeyAction::Repeat must not advance clipboard_min_fresh_serial"
    );
    let _ = drain_all_events(&mut core, a.sess);
    // Both d_press_trace (proving min_fresh_serial stayed at d_press_trace) and repeat_trace
    // (proving A's last_routed_input_serial advanced) are accepted.
    for serial in [d_press_trace, repeat_trace] {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                a.sess,
                a.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: a.surf,
                    input_serial: serial,
                    expected_version: 1,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
        let _ = drain_all_events(&mut core, a.sess);
    }
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: repeat_trace + 1,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );

    // Move focus to B without routing any key to B: guessing A's serial must be denied.
    core.set_focus(Some((b.sess, b.view)));
    let _ = drain_all_events(&mut core, b.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: repeat_trace,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);

    // Direct synthetic KeyPress passed to send_key_traced (on a focused view without a bound
    // Keyboard object so no invalid wire key event is emitted) MUST NOT advance
    // clipboard_min_fresh_serial.
    let mut core_synth = make_v2_core(&[PeerId(9)]);
    let s_nokb = core_synth.open_session(PeerId(9)).unwrap();
    for (obj, req) in [
        (
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
        ),
        (
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(3),
                surface: oid(2),
                version: 2,
            },
        ),
    ] {
        let frame = encode_req(obj, req);
        assert!(!core_synth.send_request(s_nokb, &frame, 0, 0).closed);
    }
    core_synth.set_focus(Some((s_nokb, oid(3))));
    let _ = drain_all_events(&mut core_synth, s_nokb);
    let real_trace = core_synth
        .send_key_traced(
            make_key(0x0006, 'c', KeyAction::Press, 30_000, false),
            MonoTime::from_nanos(30_000),
            0,
        )
        .unwrap();
    assert_eq!(core_synth.clipboard_min_fresh_serial(), real_trace);
    let synth_press_trace = core_synth
        .send_key_traced(
            make_key(0x0007, 'd', KeyAction::Press, 35_000, true),
            MonoTime::from_nanos(35_000),
            0,
        )
        .unwrap();
    assert!(synth_press_trace > real_trace);
    assert_eq!(
        core_synth.clipboard_min_fresh_serial(),
        real_trace,
        "synthetic KeyPress must not advance clipboard_min_fresh_serial"
    );
}

#[test]
fn cb_s06_eager_sealed_snapshot_survives_provider_exit() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["application/x-kosmo-math;v=1", "text/plain"]),
                payload: payload(b"42"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(a.sess), 2);

    // Provider A disconnects completely before Reader B gains focus.
    core.close_session(a.sess);
    assert_eq!(core.clipboard_quota_bytes(a.sess), 0);
    assert!(core.clipboard_has_snapshot());

    // Reader B gains focus, receives fresh key, and reads the detached sealed snapshot.
    core.set_focus(Some((b.sess, b.view)));
    let _ = drain_all_events(&mut core, b.sess);
    let b_trace = core
        .send_key_traced(
            make_key(0x0019, 'v', KeyAction::Press, 50_000, false),
            MonoTime::from_nanos(50_000),
            0,
        )
        .unwrap();
    let _ = drain_all_events(&mut core, b.sess);

    let read_frame = encode_req(
        b.clip,
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: b.surf,
            input_serial: b_trace,
            expected_version: 1,
            wanted_type: tag("application/x-kosmo-math;v=1"),
        },
    );
    let step = core.send_request(b.sess, &read_frame, 0, 0);
    assert_eq!(core.queued_event_count(b.sess), 1);
    assert_eq!(
        decode_session_evt(&step.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
    let snap = core
        .pop_event(b.sess)
        .expect("SnapshotData after provider exit");
    assert_eq!(
        decode_clipboard_evt(&snap),
        (
            b.clip,
            Event::ClipboardSnapshotData {
                version: 1,
                type_tag: tag("application/x-kosmo-math;v=1"),
                payload: payload(b"42"),
            }
        )
    );
}

#[test]
fn cb_s07_offer_available_disclosed_only_to_focused_session() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2), PeerId(3), PeerId(4), PeerId(5)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);
    let c = open_v2_client(&mut core, PeerId(3), false);
    let d = open_v2_client(&mut core, PeerId(4), false);
    let e = open_v2_client(&mut core, PeerId(5), false);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);
    let _ = drain_all_events(&mut core, c.sess);
    let _ = drain_all_events(&mut core, d.sess);
    let _ = drain_all_events(&mut core, e.sess);

    // Provider A seals a snapshot -> A receives OfferAvailable, unfocused B receives 0 events.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"private"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(b.sess), 0);
    let a_ev = core.pop_event(a.sess).expect("A OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&a_ev),
        (
            a.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: type_list(&["text/plain"]),
            }
        )
    );

    // Unfocused session C binding Clipboard late MUST NOT receive OfferAvailable.
    let bind_c = encode_req(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: c.clip,
        },
    );
    let step_c = core.send_request(c.sess, &bind_c, 0, 0);
    assert!(!step_c.closed);
    assert_eq!(
        decode_session_evt(&step_c.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
    assert_eq!(
        core.queued_event_count(c.sess),
        0,
        "unfocused late Bind(Clipboard) must not leak OfferAvailable"
    );

    // Focused session D binding Clipboard late MUST immediately receive current OfferAvailable.
    core.set_focus(Some((d.sess, d.view)));
    let _ = drain_all_events(&mut core, d.sess);
    let bind_d = encode_req(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: d.clip,
        },
    );
    let step_d = core.send_request(d.sess, &bind_d, 0, 0);
    assert!(!step_d.closed);
    assert_eq!(
        decode_session_evt(&step_d.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
    let d_ev = core
        .pop_event(d.sess)
        .expect("focused late Bind(Clipboard) OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&d_ev),
        (
            d.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: type_list(&["text/plain"]),
            }
        )
    );

    // Move focus to B: B receives KeyboardEnter followed by current OfferAvailable.
    core.set_focus(Some((b.sess, b.view)));
    let b_ev1 = core.pop_event(b.sess).expect("B KeyboardEnter");
    assert!(matches!(
        decode_keyboard_evt(&b_ev1),
        (obj, Event::KeyboardEnter { surface, .. }) if obj == b.kb && surface == b.surf
    ));
    let b_ev2 = core.pop_event(b.sess).expect("B OfferAvailable on Enter");
    assert_eq!(
        decode_clipboard_evt(&b_ev2),
        (
            b.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: type_list(&["text/plain"]),
            }
        )
    );

    // Switch focus back to A, clear clipboard while B is unfocused -> B gets 0 events.
    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardClear { queued_before: 0 },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(b.sess), 0);

    // When focus returns to B after clear, B receives empty OfferAvailable with version 1.
    core.set_focus(Some((b.sess, b.view)));
    let _ = core.pop_event(b.sess).expect("B KeyboardEnter");
    let b_empty = core.pop_event(b.sess).expect("B empty OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&b_empty),
        (
            b.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: ClipboardTypeList::new(),
            }
        )
    );

    // Focused session E binding Clipboard after clear (version > 0, no snapshot) receives
    // empty OfferAvailable matching the KeyboardEnter predicate.
    core.set_focus(Some((e.sess, e.view)));
    let _ = drain_all_events(&mut core, e.sess);
    let bind_e = encode_req(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: e.clip,
        },
    );
    let step_e = core.send_request(e.sess, &bind_e, 0, 0);
    assert!(!step_e.closed);
    assert_eq!(
        decode_session_evt(&step_e.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
    let e_empty = core
        .pop_event(e.sess)
        .expect("focused post-clear late Bind(Clipboard) empty OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&e_empty),
        (
            e.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: ClipboardTypeList::new(),
            }
        )
    );
}

#[test]
fn cb_s08_empty_unmatched_and_version_mismatch_reply_without_data() {
    let mut core = make_v2_core(&[PeerId(1)]);
    let c = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    // 1. Empty clipboard -> Reply(Ok), 0 SnapshotData events.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(c.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);

    // Seal snapshot with text/plain at version 1.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"hello"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c.sess);

    // 2. Unmatched wanted_type -> Reply(Ok), 0 SnapshotData events.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("application/x-kosmo-math;v=1"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(c.sess), 0);

    // 3. Mismatched non-zero expected_version -> Reply(Ok), 0 SnapshotData events.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 99,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(c.sess), 0);

    // 4. expected_version == 0 (wildcard) matches current version 1.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.queued_event_count(c.sess), 1);
    let _ = core.pop_event(c.sess).unwrap();
    assert_eq!(core.clipboard_pending_reads(), 0);

    // 5. Semantic argument errors map to CallError::InvalidArgument with detail = 13
    //    without mutating clipboard state or queuing events.
    // (a) Duplicate type tags on SetSnapshot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain", "text/plain"]),
                payload: payload(b"dup"),
            },
        ),
        (
            ReplyStatus::Error(CallError::InvalidArgument),
            CLIPBOARD_DETAIL
        )
    );
    // (b) Invalid (whitespace-containing) type tag on SetSnapshot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/ plain"]),
                payload: payload(b"bad-tag"),
            },
        ),
        (
            ReplyStatus::Error(CallError::InvalidArgument),
            CLIPBOARD_DETAIL
        )
    );
    // (c) Non-ASCII UTF-8 type tag on SetSnapshot (valid wire BoundedStr, rejected by TypeTag).
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/pl\u{00e9}"]),
                payload: payload(b"non-ascii-tag"),
            },
        ),
        (
            ReplyStatus::Error(CallError::InvalidArgument),
            CLIPBOARD_DETAIL
        )
    );
    // (d) Invalid (whitespace-containing) wanted_type on ReadSnapshot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/ plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::InvalidArgument),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);
    assert_eq!(core.queued_event_count(c.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
}

#[test]
fn cb_s09_rb_at_exact_bounds_and_quota_accounting() {
    let mut core = make_v2_core(&[PeerId(1)]);
    let c = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    // Exact ceiling: 8 distinct 64-byte tags + 4096-byte payload.
    let mut max_types = ClipboardTypeList::new();
    let mut last_tag = ClipboardTypeTag::EMPTY;
    for i in 0..MAX_CLIPBOARD_TYPES {
        let mut raw = [b'a'; MAX_CLIPBOARD_TYPE_LEN];
        raw[0] = b'0' + (i as u8);
        let t = ClipboardTypeTag::from_utf8_bytes(&raw).unwrap();
        max_types.push(t).unwrap();
        last_tag = t;
    }
    let max_bytes = vec![0x5A_u8; MAX_CLIPBOARD_BYTES];
    let max_payload = payload(&max_bytes);

    let set_frame = encode_req(
        c.clip,
        Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: c.surf,
            input_serial: 0,
            types: max_types,
            payload: max_payload,
        },
    );
    assert!(set_frame.len() > MAX_FRAME && set_frame.len() <= MAX_FRAME_V2);
    let step = core.send_request(c.sess, &set_frame, 0, 0);
    assert!(!step.closed);
    assert_eq!(
        decode_session_evt(&step.reply.unwrap()),
        Event::Reply {
            status: ReplyStatus::Ok,
            detail: 0,
        }
    );
    assert_eq!(
        core.clipboard_quota_bytes(c.sess),
        MAX_CLIPBOARD_BYTES as u64
    );

    // OfferAvailable carrying all 8x64 B tags encodes within MAX_FRAME_V2.
    let offer = core.pop_event(c.sess).expect("max OfferAvailable");
    assert!(offer.len() > MAX_FRAME && offer.len() <= MAX_FRAME_V2);
    assert_eq!(
        decode_clipboard_evt(&offer),
        (
            c.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: max_types,
            }
        )
    );

    // ReadSnapshot delivers full 4096-byte SnapshotData within MAX_FRAME_V2.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                expected_version: 1,
                wanted_type: last_tag,
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let snap = core.pop_event(c.sess).expect("max SnapshotData");
    assert!(snap.len() > MAX_FRAME && snap.len() <= MAX_FRAME_V2);
    assert_eq!(
        decode_clipboard_evt(&snap),
        (
            c.clip,
            Event::ClipboardSnapshotData {
                version: 1,
                type_tag: last_tag,
                payload: max_payload,
            }
        )
    );

    // Overwrite with 128 B (refund 4096 strictly before charge 128) -> Clear -> 0.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[0x11_u8; 128]),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c.sess), 128);
    let _ = drain_all_events(&mut core, c.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardClear { queued_before: 0 },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c.sess), 0);
}

#[test]
fn cb_s10_rb_over_limit_quota_and_frame_rejections() {
    // (a) Narrowed provider_quota_bytes via ServerCore::with_clipboard_limits.
    let narrowed = ClipboardLimits {
        provider_quota_bytes: 64,
        ..ClipboardLimits::DEFAULT
    };
    let mut core = make_v2_core(&[PeerId(1), PeerId(2), PeerId(3), PeerId(4)])
        .with_clipboard_limits(narrowed)
        .unwrap();
    let c = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((c.sess, c.view)));
    let _ = drain_all_events(&mut core, c.sess);

    // 64 B succeeds at exact quota limit.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[b'x'; 64]),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c.sess), 64);
    let _ = drain_all_events(&mut core, c.sess);

    // 65 B exceeds narrowed provider quota -> QuotaExceeded(detail=13), prior snapshot intact.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c.sess,
            c.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[b'y'; 65]),
            },
        ),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            CLIPBOARD_DETAIL
        )
    );
    assert_eq!(core.clipboard_version(), 1);
    assert_eq!(core.clipboard_quota_bytes(c.sess), 64);

    // (b) Wire SetSnapshot with >8 types, >64 B tag, or >4096 B payload -> Violation(TooLong) + close.
    // Each offending client first holds an active 64 B snapshot and 1 unread pending read so
    // we also assert full cleanup (quota refunded to 0, pending_reads back to 0, version preserved).
    let c_types = open_v2_client(&mut core, PeerId(2), true);
    core.set_focus(Some((c_types.sess, c_types.view)));
    let _ = drain_all_events(&mut core, c_types.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_types.sess,
            c_types.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c_types.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[b't'; 64]),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c_types.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_types.sess,
            c_types.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c_types.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c_types.sess), 64);
    assert_eq!(core.clipboard_pending_reads(), 1);
    let ver_before_types = core.clipboard_version();

    let mut bad_types = Vec::new();
    // Header (8 B): obj=c_types.clip, op=0 (SetSnapshot), len=32
    // Body: queued_before(8)=0, focus_surface(4)=surf, input_serial(8)=0, type_count(4)=9
    bad_types.extend_from_slice(&c_types.clip.get().to_le_bytes());
    bad_types.extend_from_slice(&0_u16.to_le_bytes());
    bad_types.extend_from_slice(&32_u16.to_le_bytes());
    bad_types.extend_from_slice(&0_u64.to_le_bytes());
    bad_types.extend_from_slice(&c_types.surf.get().to_le_bytes());
    bad_types.extend_from_slice(&0_u64.to_le_bytes());
    bad_types.extend_from_slice(&9_u32.to_le_bytes());
    let step = core.send_request(c_types.sess, &bad_types, 0, 0);
    assert!(step.closed);
    let viol = decode_session_evt(&core.pop_event(c_types.sess).unwrap());
    assert!(matches!(
        viol,
        Event::Violation {
            reason: ViolationReason::TooLong,
            ..
        }
    ));
    assert_eq!(core.clipboard_quota_bytes(c_types.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(core.clipboard_version(), ver_before_types);

    // 65-byte MIME tag -> Violation(TooLong) + close + cleanup.
    let c_tag = open_v2_client(&mut core, PeerId(3), true);
    core.set_focus(Some((c_tag.sess, c_tag.view)));
    let _ = drain_all_events(&mut core, c_tag.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_tag.sess,
            c_tag.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c_tag.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[b'g'; 64]),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c_tag.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_tag.sess,
            c_tag.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c_tag.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c_tag.sess), 64);
    assert_eq!(core.clipboard_pending_reads(), 1);
    let ver_before_tag = core.clipboard_version();

    let mut bad_tag = Vec::new();
    let tag_frame_len: u16 = 8 + 8 + 4 + 8 + 4 + 4 + 68;
    bad_tag.extend_from_slice(&c_tag.clip.get().to_le_bytes());
    bad_tag.extend_from_slice(&0_u16.to_le_bytes());
    bad_tag.extend_from_slice(&tag_frame_len.to_le_bytes());
    bad_tag.extend_from_slice(&0_u64.to_le_bytes());
    bad_tag.extend_from_slice(&c_tag.surf.get().to_le_bytes());
    bad_tag.extend_from_slice(&0_u64.to_le_bytes());
    bad_tag.extend_from_slice(&1_u32.to_le_bytes());
    bad_tag.extend_from_slice(&65_u32.to_le_bytes());
    bad_tag.extend_from_slice(&[b'a'; 68]);
    let step = core.send_request(c_tag.sess, &bad_tag, 0, 0);
    assert!(step.closed);
    let viol = decode_session_evt(&core.pop_event(c_tag.sess).unwrap());
    assert!(matches!(
        viol,
        Event::Violation {
            reason: ViolationReason::TooLong,
            ..
        }
    ));
    assert_eq!(core.clipboard_quota_bytes(c_tag.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(core.clipboard_version(), ver_before_tag);

    // 4097-byte payload -> Violation(TooLong) + close + cleanup.
    let c_pay = open_v2_client(&mut core, PeerId(4), true);
    core.set_focus(Some((c_pay.sess, c_pay.view)));
    let _ = drain_all_events(&mut core, c_pay.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_pay.sess,
            c_pay.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: c_pay.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(&[b'p'; 64]),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, c_pay.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            c_pay.sess,
            c_pay.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: c_pay.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_quota_bytes(c_pay.sess), 64);
    assert_eq!(core.clipboard_pending_reads(), 1);
    let ver_before_pay = core.clipboard_version();

    let mut bad_pay = Vec::new();
    let pay_frame_len: u16 = 8 + 8 + 4 + 8 + 4 + 4 + 12 + 4 + 4100;
    bad_pay.extend_from_slice(&c_pay.clip.get().to_le_bytes());
    bad_pay.extend_from_slice(&0_u16.to_le_bytes());
    bad_pay.extend_from_slice(&pay_frame_len.to_le_bytes());
    bad_pay.extend_from_slice(&0_u64.to_le_bytes());
    bad_pay.extend_from_slice(&c_pay.surf.get().to_le_bytes());
    bad_pay.extend_from_slice(&0_u64.to_le_bytes());
    bad_pay.extend_from_slice(&1_u32.to_le_bytes());
    bad_pay.extend_from_slice(&10_u32.to_le_bytes());
    bad_pay.extend_from_slice(b"text/plain\0\0");
    bad_pay.extend_from_slice(&4097_u32.to_le_bytes());
    bad_pay.extend_from_slice(&[b'z'; 4100]);
    let step = core.send_request(c_pay.sess, &bad_pay, 0, 0);
    assert!(step.closed);
    let viol = decode_session_evt(&core.pop_event(c_pay.sess).unwrap());
    assert!(matches!(
        viol,
        Event::Violation {
            reason: ViolationReason::TooLong,
            ..
        }
    ));
    assert_eq!(core.clipboard_quota_bytes(c_pay.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(core.clipboard_version(), ver_before_pay);

    // (c) Session v1 still rejects frames > MAX_FRAME (512 B) with Violation(TooLong).
    let cfg_v1 = ServerConfig::v0_default(Epoch::new(1));
    let pt_v1 = PolicyTable::new(SessionQuotas::default()).with_peer(
        PeerId(10),
        SessionRole::APPLICATION,
        None,
    );
    let mut core_v1 =
        ServerCore::new(cfg_v1, 4, &[], pt_v1, FullscreenPolicy::new(64, 64)).unwrap();
    let s1 = core_v1.open_session(PeerId(10)).unwrap();
    let hello_v1 = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    assert!(!core_v1.send_request(s1, &hello_v1, 0, 0).closed);
    let mut over_v1 = vec![0_u8; MAX_FRAME + 4];
    over_v1[0..4].copy_from_slice(&1_u32.to_le_bytes());
    over_v1[6..8].copy_from_slice(&u16::try_from(MAX_FRAME + 4).unwrap().to_le_bytes());
    let step = core_v1.send_request(s1, &over_v1, 0, 0);
    assert!(step.closed);
    let viol = decode_session_evt(&core_v1.pop_event(s1).unwrap());
    assert!(matches!(
        viol,
        Event::Violation {
            reason: ViolationReason::TooLong,
            ..
        }
    ));

    // (d) Pre-Hello session on a v0_v2 server MUST still enforce MAX_FRAME (512 B):
    // sending an 8192 B (MAX_FRAME_V2) frame before Hello closes with Violation(TooLong).
    let mut core_pre = make_v2_core(&[PeerId(11)]);
    let s_pre = core_pre.open_session(PeerId(11)).unwrap();
    let mut pre_hello_v2 = vec![0_u8; MAX_FRAME_V2];
    pre_hello_v2[0..4].copy_from_slice(&1_u32.to_le_bytes());
    pre_hello_v2[6..8].copy_from_slice(&u16::try_from(MAX_FRAME_V2).unwrap().to_le_bytes());
    let step = core_pre.send_request(s_pre, &pre_hello_v2, 0, 0);
    assert!(step.closed);
    let viol = decode_session_evt(&core_pre.pop_event(s_pre).unwrap());
    assert!(matches!(
        viol,
        Event::Violation {
            reason: ViolationReason::TooLong,
            ..
        }
    ));
}

#[test]
fn cb_s11_pending_reads_rb_timeout_and_generation_isolation() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"payload"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);

    // (a) Fill global DEFAULT_MAX_PENDING_READS = 16 across sessions (10 on A, 6 on B).
    core.set_trace_now(MonoTime::from_nanos(1_000_000_000));
    for _ in 0..10 {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                a.sess,
                a.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: a.surf,
                    input_serial: 0,
                    expected_version: 1,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
    }
    core.set_focus(Some((b.sess, b.view)));
    let _ = drain_all_events(&mut core, b.sess);
    for _ in 0..6 {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                b.sess,
                b.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: b.surf,
                    input_serial: 0,
                    expected_version: 1,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
    }
    assert_eq!(core.clipboard_pending_reads(), DEFAULT_MAX_PENDING_READS);

    // 17th concurrent read across all sessions is denied with QuotaExceeded(detail=13).
    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: 0,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            CLIPBOARD_DETAIL
        )
    );

    // (b) Draining queued SnapshotData fires CompleteRead and returns pending_reads to 0.
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);
    assert_eq!(core.clipboard_pending_reads(), 0);

    // (b2) Transport-committed SnapshotData deliveries release via sync_transport_cursor
    // (one-by-one and batched), and repeating the same cursor is an idempotent no-op.
    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    for _ in 0..3 {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                a.sess,
                a.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: a.surf,
                    input_serial: 0,
                    expected_version: 1,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
        core.commit_outbound_posted(a.sess);
    }
    assert_eq!(core.clipboard_pending_reads(), 3);
    core.sync_transport_cursor(a.sess, 1);
    assert_eq!(core.clipboard_pending_reads(), 2);
    core.sync_transport_cursor(a.sess, 3);
    assert_eq!(core.clipboard_pending_reads(), 0);
    // Repeated cursor ack must not corrupt state.
    core.sync_transport_cursor(a.sess, 3);
    assert_eq!(core.clipboard_pending_reads(), 0);

    // Restore focus to B for (c).
    core.set_focus(Some((b.sess, b.view)));
    let _ = drain_all_events(&mut core, b.sess);

    // (c) ProviderRevoked does NOT bump clipboard_generation -> in-flight queued SnapshotData
    // still completes and forwards CompleteRead without leaking a single global slot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: 0,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardClear { queued_before: 0 },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);
    let _ = drain_all_events(&mut core, b.sess);
    assert_eq!(
        core.clipboard_pending_reads(),
        0,
        "ProviderRevoked must not leak pending-read slots"
    );

    // Re-seed snapshot for stalled-reader timeout & generation isolation checks.
    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"fresh"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);

    // (d) Stalled reader fills all 16 slots at t = 10 s (half in sess.events, half committed
    // to transport queue without events_taken advancing); before 5 s nothing expires; at +5 s
    // tick_clipboard_timeouts frees all 16 slots so another focused reader succeeds.
    let t0 = MonoTime::from_nanos(10_000_000_000);
    core.set_trace_now(t0);
    for idx in 0..DEFAULT_MAX_PENDING_READS {
        assert_eq!(
            send_clipboard_call(
                &mut core,
                a.sess,
                a.clip,
                Request::ClipboardReadSnapshot {
                    queued_before: 0,
                    focus_surface: a.surf,
                    input_serial: 0,
                    expected_version: 2,
                    wanted_type: tag("text/plain"),
                },
            ),
            (ReplyStatus::Ok, 0)
        );
        if idx < 8 {
            core.commit_outbound_posted(a.sess);
        }
    }
    assert_eq!(core.clipboard_pending_reads(), DEFAULT_MAX_PENDING_READS);
    assert_eq!(
        core.next_clipboard_timeout(t0),
        Some(t0.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS))
    );
    assert_eq!(
        core.tick_clipboard_timeouts(t0.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS - 1)),
        0
    );
    assert_eq!(core.clipboard_pending_reads(), DEFAULT_MAX_PENDING_READS);

    let expired =
        core.tick_clipboard_timeouts(t0.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS));
    assert_eq!(expired, DEFAULT_MAX_PENDING_READS);
    assert_eq!(core.clipboard_pending_reads(), 0);
    assert_eq!(core.next_clipboard_timeout(t0), None);
    // Queue a NEW unread SnapshotData on A, then deliver a late cursor ack covering the
    // 8 previously timed-out transport seqs (4..=11): the late ack MUST NOT prematurely
    // complete the new pending read.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                expected_version: 2,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);
    core.sync_transport_cursor(a.sess, 11);
    assert_eq!(
        core.clipboard_pending_reads(),
        1,
        "late ack for timed-out transport seqs must not release a newer read"
    );
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(core.clipboard_pending_reads(), 0);

    // Another focused reader now succeeds cleanly.
    core.set_focus(Some((b.sess, b.view)));
    let _ = drain_all_events(&mut core, b.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            b.sess,
            b.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: b.surf,
                input_serial: 0,
                expected_version: 2,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);

    // (e) RestrictedModeEntered bumps generation, purges queued SnapshotData, resets pending to 0.
    core.set_restricted_mode(true);
    assert_eq!(core.clipboard_pending_reads(), 0);
    for raw in drain_all_events(&mut core, b.sess) {
        if let (_, Event::ClipboardSnapshotData { .. }) = decode_clipboard_evt(&raw) {
            panic!("pre-restricted SnapshotData must have been purged");
        }
    }
    core.set_restricted_mode(false);
    assert!(!core.clipboard_is_restricted());
    assert_eq!(core.clipboard_pending_reads(), 0);
}

#[test]
fn cb_s12_provider_clear_and_non_provider_uniform_denial() {
    let mut core = make_v2_core(&[PeerId(1), PeerId(2)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    let b = open_v2_client(&mut core, PeerId(2), true);

    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);
    let _ = drain_all_events(&mut core, b.sess);

    // Non-provider Clear when clipboard is EMPTY -> PermissionDenied(detail=13).
    let deny_empty = send_clipboard_call(
        &mut core,
        b.sess,
        b.clip,
        Request::ClipboardClear { queued_before: 0 },
    );
    assert_eq!(
        deny_empty,
        (
            ReplyStatus::Error(CallError::PermissionDenied),
            CLIPBOARD_DETAIL
        )
    );

    // Provider A seals snapshot at version 1.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"owned-by-a"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);

    // Non-provider Clear when clipboard is POPULATED -> identical PermissionDenied(detail=13).
    let deny_populated = send_clipboard_call(
        &mut core,
        b.sess,
        b.clip,
        Request::ClipboardClear { queued_before: 0 },
    );
    assert_eq!(deny_populated, deny_empty);
    assert!(core.clipboard_has_snapshot());

    // Live provider A clears -> Ok, quota refunded to 0, version UNCHANGED (stays 1),
    // focused session receives OfferAvailable(version=1, types=[]).
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardClear { queued_before: 0 },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert!(!core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_quota_bytes(a.sess), 0);
    assert_eq!(core.clipboard_version(), 1);
    let cleared_ev = core.pop_event(a.sess).expect("empty OfferAvailable");
    assert_eq!(
        decode_clipboard_evt(&cleared_ev),
        (
            a.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: ClipboardTypeList::new(),
            }
        )
    );

    // Second Clear by A when empty -> uniform PermissionDenied(detail=13).
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardClear { queued_before: 0 },
        ),
        deny_empty
    );
}

#[test]
fn cb_s13_restricted_mode_clears_snapshot_and_queued_deliveries() {
    let mut core = make_v2_core(&[PeerId(1)]);
    let a = open_v2_client(&mut core, PeerId(1), true);
    core.set_focus(Some((a.sess, a.view)));
    let _ = drain_all_events(&mut core, a.sess);

    // Seal normal-domain snapshot and queue an unread SnapshotData.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"normal-secret"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                expected_version: 1,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);

    // Entering restricted mode clears snapshot, refunds quota, purges queued SnapshotData,
    // and emits empty OfferAvailable to the focused session.
    core.set_restricted_mode(true);
    assert!(core.clipboard_is_restricted());
    assert!(!core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_quota_bytes(a.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    let events_after_enter = drain_all_events(&mut core, a.sess);
    assert_eq!(events_after_enter.len(), 1);
    assert_eq!(
        decode_clipboard_evt(&events_after_enter[0]),
        (
            a.clip,
            Event::ClipboardOfferAvailable {
                version: 1,
                types: ClipboardTypeList::new(),
            }
        )
    );

    // Idempotent repeated entry is a no-op (no duplicate OfferAvailable).
    core.set_restricted_mode(true);
    assert_eq!(core.queued_event_count(a.sess), 0);

    // Seal a restricted-domain snapshot and queue an unread SnapshotData while in restricted mode.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"exam-only"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_version(), 2);
    assert_eq!(core.clipboard_quota_bytes(a.sess), 9);
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                expected_version: 2,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);

    // Exiting restricted mode clears restricted-domain snapshot, purges queued SnapshotData,
    // resets pending_reads to 0, and refunds quota.
    core.set_restricted_mode(false);
    assert!(!core.clipboard_is_restricted());
    assert!(!core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_quota_bytes(a.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    let events_after_exit = drain_all_events(&mut core, a.sess);
    assert_eq!(events_after_exit.len(), 1);
    assert_eq!(
        decode_clipboard_evt(&events_after_exit[0]),
        (
            a.clip,
            Event::ClipboardOfferAvailable {
                version: 2,
                types: ClipboardTypeList::new(),
            }
        )
    );

    // PolicyUpdate::Restricted enters restricted mode; disconnect_policy (PolicyState::Unknown)
    // stays fail-closed in restricted mode until explicit PolicyUpdate::Normal arrives.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"before-policy"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);
    assert!(
        core.update_policy(PolicyUpdate::Restricted {
            short_code: b"A1B2".to_vec(),
            elapsed_s: 0,
        })
        .is_ok()
    );
    assert!(core.clipboard_is_restricted());
    assert!(!core.clipboard_has_snapshot());
    let _ = drain_all_events(&mut core, a.sess);

    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"during-policy"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);
    let _ = core.disconnect_policy();
    // PolicyState::Unknown MUST stay fail-closed (still restricted, snapshot intact).
    assert!(
        core.clipboard_is_restricted(),
        "disconnect_policy (PolicyState::Unknown) must remain fail-closed"
    );
    assert!(core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_quota_bytes(a.sess), 13);

    // Explicit PolicyUpdate::Normal exits restricted mode and clears the restricted snapshot.
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardReadSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                expected_version: 0,
                wanted_type: tag("text/plain"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    assert_eq!(core.clipboard_pending_reads(), 1);
    assert!(core.update_policy(PolicyUpdate::Normal).is_ok());
    assert!(!core.clipboard_is_restricted());
    assert!(!core.clipboard_has_snapshot());
    assert_eq!(core.clipboard_quota_bytes(a.sess), 0);
    assert_eq!(core.clipboard_pending_reads(), 0);
    let _ = drain_all_events(&mut core, a.sess);

    // Direct Restricted -> PolicyUpdate::Normal transition also clears restricted snapshot.
    assert!(
        core.update_policy(PolicyUpdate::Restricted {
            short_code: b"C3D4".to_vec(),
            elapsed_s: 1,
        })
        .is_ok()
    );
    assert!(core.clipboard_is_restricted());
    let _ = drain_all_events(&mut core, a.sess);
    assert_eq!(
        send_clipboard_call(
            &mut core,
            a.sess,
            a.clip,
            Request::ClipboardSetSnapshot {
                queued_before: 0,
                focus_surface: a.surf,
                input_serial: 0,
                types: type_list(&["text/plain"]),
                payload: payload(b"direct-normal"),
            },
        ),
        (ReplyStatus::Ok, 0)
    );
    let _ = drain_all_events(&mut core, a.sess);
    assert!(core.update_policy(PolicyUpdate::Normal).is_ok());
    assert!(!core.clipboard_is_restricted());
    assert!(!core.clipboard_has_snapshot());

    // with_clipboard_limits preserves both restricted-mode state and clipboard_min_fresh_serial.
    let input_trace = core
        .send_key_traced(
            make_key(0x0006, 'c', KeyAction::Press, 9_000, false),
            MonoTime::from_nanos(9_000),
            0,
        )
        .unwrap();
    assert_eq!(core.clipboard_min_fresh_serial(), input_trace);
    core.set_restricted_mode(true);
    let core = core
        .with_clipboard_limits(ClipboardLimits::DEFAULT)
        .unwrap();
    assert!(core.clipboard_is_restricted());
    assert_eq!(core.clipboard_min_fresh_serial(), input_trace);
}
