//! Version negotiation, v1 peer interoperability, named-key degradation,
//! reserved core slot binding rejections, and v2 session lifecycle tests.

use kosmo_proto::{
    CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, Direction,
    DispatchOutcome, Event, HEADER_LEN, InterfaceId, MAX_FRAME, MAX_FRAME_V2, ObjectId,
    ObjectTable, OutputTransform, PROTOCOL_MAJOR, QuotaKind, ReplyStatus, Request, ServerConfig,
    SessionNegotiator, SessionPhase, SessionRole, ShellEvent, ShellLayer, ShellRequest,
    ShellSurfaceRole, ViolationReason, app_view_req, decode_event, decode_request,
    decode_with_interface, degrade_key_event_for_version, encode_event, encode_request,
    keyboard_evt, seat_evt, session_req, shell_manager_evt, shell_manager_req, shell_surface_req,
    surface_req,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};

#[allow(clippy::unwrap_used, reason = "static integration test fixture")]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "integration test handshake helper"
)]
fn establish(
    config: ServerConfig,
    role: SessionRole,
    client_session_ver: u32,
) -> (SessionNegotiator, Event) {
    let mut neg = SessionNegotiator::new(config, role);
    let out = neg.handle_request(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: client_session_ver,
        },
        0,
        0,
    );
    match out {
        DispatchOutcome::Welcome(welcome) => (neg, welcome),
        other => panic!("expected Welcome, got {other:?}"),
    }
}

fn raw_frame(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let len = HEADER_LEN + words.len() * 4;
    let mut out = vec![0u8; len];
    out[0..4].copy_from_slice(&object.to_le_bytes());
    out[4..6].copy_from_slice(&opcode.to_le_bytes());
    out[6..8].copy_from_slice(&(len as u16).to_le_bytes());
    for (i, w) in words.iter().enumerate() {
        let off = HEADER_LEN + i * 4;
        out[off..off + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn assert_reply_ok(out: DispatchOutcome) {
    assert_eq!(
        out,
        DispatchOutcome::Reply {
            event: Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            },
            close_connection: false,
        }
    );
}

fn assert_reply_err(out: DispatchOutcome, err: CallError, detail: u32) {
    assert_eq!(
        out,
        DispatchOutcome::Reply {
            event: Event::Reply {
                status: ReplyStatus::Error(err),
                detail,
            },
            close_connection: false,
        }
    );
}

// =========================================================================
// Pure v1 peer negotiation cases (9 cases)
// =========================================================================

#[test]
fn v1_client_against_v2_server_negotiates_v1_session_and_core_objects() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, welcome) = establish(cfg, SessionRole::APPLICATION, 1);

    let Event::Welcome {
        session_version,
        interfaces,
        ..
    } = welcome
    else {
        panic!("expected Welcome");
    };
    assert_eq!(session_version, 1);
    assert_eq!(neg.session_version(), Some(1));
    assert_eq!(neg.object_table().session_version(), 1);
    assert_eq!(neg.object_table().max_frame_size(), MAX_FRAME);

    // v2 server restricts v1 sessions to baseline core interfaces 1..=6 (never 12..=16 or reserved).
    assert_eq!(interfaces.len(), 6);
    assert_eq!(interfaces.version_of(InterfaceId::Session), Some(1));
    let v1_allowed_raw = |raw: u16| (1..=6).contains(&raw) || raw == 0x0100 || raw == 0x0101;
    for iface in InterfaceId::ALL {
        assert!(interfaces.version_of(iface).is_some());
    }
    for offer in interfaces.as_slice() {
        assert!(
            v1_allowed_raw(offer.interface.number()),
            "unexpected v1 Welcome offer {:?}",
            offer.interface
        );
    }
    for v2_only in InterfaceId::V2_NEW_CORE {
        assert_eq!(interfaces.version_of(v2_only), None);
    }
    for reserved in InterfaceId::RESERVED_CORE {
        assert_eq!(interfaces.version_of(reserved), None);
    }

    // Wire-level check: every encoded interface ID in Welcome belongs to the v1 set.
    let mut wbuf = [0u8; MAX_FRAME];
    let wlen = encode_event(ObjectId::SESSION, &welcome, &mut wbuf).unwrap();
    let count = u32::from_le_bytes([wbuf[32], wbuf[33], wbuf[34], wbuf[35]]) as usize;
    assert_eq!(count, 6);
    assert_eq!(wlen, 36 + count * 8);
    for idx in 0..count {
        let off = 36 + idx * 8;
        let raw_word = u32::from_le_bytes([wbuf[off], wbuf[off + 1], wbuf[off + 2], wbuf[off + 3]]);
        let raw_iface = u16::try_from(raw_word).unwrap();
        assert!(
            v1_allowed_raw(raw_iface),
            "wire Welcome leaked non-v1 interface {raw_iface}"
        );
    }

    // Create all baseline core objects pinned at version 1.
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Seat.number(),
            version: 1,
            new_id: oid(5),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        oid(5),
        Request::SeatGetKeyboard {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
        },
        0,
        0,
    ));

    assert_eq!(
        neg.object_table().get(ObjectId::SESSION),
        Some((InterfaceId::Session, 1))
    );
    assert_eq!(
        neg.object_table().get(oid(2)),
        Some((InterfaceId::Buffer, 1))
    );
    assert_eq!(
        neg.object_table().get(oid(3)),
        Some((InterfaceId::Surface, 1))
    );
    assert_eq!(
        neg.object_table().get(oid(4)),
        Some((InterfaceId::AppView, 1))
    );
    assert_eq!(neg.object_table().get(oid(5)), Some((InterfaceId::Seat, 1)));
    assert_eq!(
        neg.object_table().get(oid(6)),
        Some((InterfaceId::Keyboard, 1))
    );
    assert_eq!(neg.phase(), SessionPhase::Established);

    // On a v1 session against a v2 server, binding v2 core interfaces 12..=16 returns
    // CallError::Unsupported without consuming client IDs, and even if a Surface is pinned at v2,
    // Surface.RequestFrame (15) and Surface.RequestFeedback (16) return CallError::Unsupported.
    let (mut v1_probe, _) = establish(cfg, SessionRole::APPLICATION, 1);
    let before_last = v1_probe.object_table().last_client_id();
    for iface in InterfaceId::V2_NEW_CORE {
        assert_reply_err(
            v1_probe.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: iface.number(),
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            CallError::Unsupported,
            u32::from(iface.number()),
        );
        assert_eq!(v1_probe.object_table().last_client_id(), before_last);
        assert_eq!(v1_probe.object_table().get(oid(2)), None);
        assert_eq!(v1_probe.phase(), SessionPhase::Established);
    }

    assert_reply_ok(v1_probe.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(v1_probe.handle_request(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    ));
    let before_child_last = v1_probe.object_table().last_client_id();
    assert_reply_err(
        v1_probe.handle_request(
            oid(2),
            Request::SurfaceRequestFrame {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
            },
            0,
            0,
        ),
        CallError::Unsupported,
        u32::from(InterfaceId::FrameCredit.number()),
    );
    assert_eq!(v1_probe.object_table().last_client_id(), before_child_last);
    assert_eq!(v1_probe.object_table().get(oid(4)), None);
    assert_eq!(v1_probe.phase(), SessionPhase::Established);

    assert_reply_err(
        v1_probe.handle_request(
            oid(2),
            Request::SurfaceRequestFeedback {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                commit_seq: 1,
            },
            0,
            0,
        ),
        CallError::Unsupported,
        u32::from(InterfaceId::PresentationFeedback.number()),
    );
    assert_eq!(v1_probe.object_table().last_client_id(), before_child_last);
    assert_eq!(v1_probe.object_table().get(oid(4)), None);
    assert_eq!(v1_probe.phase(), SessionPhase::Established);
}

#[test]
fn v1_session_enforces_512_byte_limit_rejecting_516_byte_frame() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, _) = establish(cfg, SessionRole::APPLICATION, 1);

    // Valid 512 B frame passes FrameHeader::parse_with_limit(512).
    let mut valid_512 = vec![0u8; MAX_FRAME];
    valid_512[0..4].copy_from_slice(&1u32.to_le_bytes());
    valid_512[4..6].copy_from_slice(&session_req::PONG.to_le_bytes());
    valid_512[6..8].copy_from_slice(&(MAX_FRAME as u16).to_le_bytes());
    assert!(
        kosmo_proto::FrameHeader::parse_with_limit(&valid_512, neg.object_table().max_frame_size())
            .is_ok()
    );

    // Valid v1 request (<= 512 B) keeps session Established.
    let mut pong_buf = [0u8; MAX_FRAME];
    let pong_len = encode_request(
        ObjectId::SESSION,
        &Request::Pong { serial: 1 },
        &mut pong_buf,
    )
    .unwrap();
    assert_eq!(
        neg.handle_raw_request(&pong_buf[..pong_len], 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(neg.phase(), SessionPhase::Established);

    // 516 B frame with unknown opcode on negotiated Session v1 triggers Violation(TooLong(65))
    // before opcode dispatch and closes session; on Session v2 the same frame passes the frame
    // limit and reaches opcode dispatch as Violation(UnknownOperation(67)).
    const UNKNOWN_OP: u16 = 0x00FF;
    let mut over_516 = vec![0u8; MAX_FRAME + 4];
    over_516[0..4].copy_from_slice(&1u32.to_le_bytes());
    over_516[4..6].copy_from_slice(&UNKNOWN_OP.to_le_bytes());
    over_516[6..8].copy_from_slice(&((MAX_FRAME + 4) as u16).to_le_bytes());
    assert_eq!(
        kosmo_proto::FrameHeader::parse_with_limit(&over_516, neg.object_table().max_frame_size()),
        Err(ViolationReason::TooLong)
    );
    assert_eq!(
        neg.handle_raw_request(&over_516, 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::TooLong,
            opcode: UNKNOWN_OP,
            object: ObjectId::SESSION.get(),
        })
    );
    assert_eq!(neg.phase(), SessionPhase::Closed);

    let (mut v2_neg, _) = establish(cfg, SessionRole::APPLICATION, 2);
    assert!(
        kosmo_proto::FrameHeader::parse_with_limit(
            &over_516,
            v2_neg.object_table().max_frame_size()
        )
        .is_ok()
    );
    assert_eq!(
        v2_neg.handle_raw_request(&over_516, 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: UNKNOWN_OP,
            object: ObjectId::SESSION.get(),
        })
    );
    assert_eq!(v2_neg.phase(), SessionPhase::Closed);
}

#[test]
fn v1_session_rejects_v2_session_opcodes_and_lost_event() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));

    // CreatePopup (opcode 6) on Session v1 -> Violation(UnknownOperation(67)) & close.
    let (mut neg1, _) = establish(cfg, SessionRole::APPLICATION, 1);
    let mut buf = [0u8; MAX_FRAME];
    let popup_len = encode_request(
        ObjectId::SESSION,
        &Request::CreatePopup {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
            surface: oid(3),
            parent: oid(3),
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        neg1.handle_raw_request(&buf[..popup_len], 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: session_req::CREATE_POPUP,
            object: ObjectId::SESSION.get(),
        })
    );
    assert_eq!(neg1.phase(), SessionPhase::Closed);

    // CreateDialog (opcode 7) on Session v1 -> Violation(UnknownOperation(67)) & close.
    let (mut neg2, _) = establish(cfg, SessionRole::APPLICATION, 1);
    let dlg_len = encode_request(
        ObjectId::SESSION,
        &Request::CreateDialog {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
            surface: oid(3),
            parent: 0,
            modal: true,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        neg2.handle_raw_request(&buf[..dlg_len], 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: session_req::CREATE_DIALOG,
            object: ObjectId::SESSION.get(),
        })
    );
    assert_eq!(neg2.phase(), SessionPhase::Closed);

    // Direct handle_request with v2-only request on Session v1 also triggers UnknownOperation(67).
    let (mut neg3, _) = establish(cfg, SessionRole::APPLICATION, 1);
    assert_eq!(
        neg3.handle_request(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
                surface: oid(3),
                parent: 0,
                modal: false,
            },
            0,
            0,
        ),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: session_req::CREATE_DIALOG,
            object: ObjectId::SESSION.get(),
        })
    );
    assert_eq!(neg3.phase(), SessionPhase::Closed);

    // Session.Lost (opcode 4) rejected on Session v1 table.
    let lost_len = encode_event(
        ObjectId::SESSION,
        &Event::SessionLost {
            epoch: Epoch::new(8),
        },
        &mut buf,
    )
    .unwrap();
    let v1_table = ObjectTable::with_session(1).unwrap();
    assert_eq!(
        decode_event(&buf[..lost_len], &v1_table),
        Err(ViolationReason::UnknownOperation)
    );
    assert_eq!(
        decode_with_interface(&buf[..lost_len], InterfaceId::Session, 1, Direction::Event),
        Err(ViolationReason::UnknownOperation)
    );
}

#[test]
fn v1_surface_keeps_exact_v1_commit_and_rejects_v2_additions() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, _) = establish(cfg, SessionRole::APPLICATION, 1);
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
            width: 8,
            height: 8,
            stride: 32,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        256,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
        },
        0,
        0,
    ));

    // Exact v1 Commit (24 B) succeeds on Surface v1.
    let mut buf = [0u8; MAX_FRAME];
    let c1_len = encode_request(
        oid(3),
        &Request::SurfaceCommit {
            seq: 1,
            buffer: oid(2),
            damage: DamageRectList::new(),
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(c1_len, 24);
    assert_eq!(
        neg.handle_raw_request(&buf[..c1_len], 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(neg.phase(), SessionPhase::Established);

    // Trailing trace bytes (v2 Commit 32 B) sent to Surface v1 -> TooLong(65).
    let c2_len = encode_request(
        oid(3),
        &Request::SurfaceCommitV2 {
            seq: 2,
            buffer: oid(2),
            damage: DamageRectList::new(),
            trace: 42,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(c2_len, 32);
    assert_eq!(
        decode_request(&buf[..c2_len], neg.object_table()),
        Err(ViolationReason::TooLong)
    );

    // RequestFrame & RequestFeedback on Surface v1 -> UnknownOperation(67).
    let rf_len = encode_request(
        oid(3),
        &Request::SurfaceRequestFrame {
            queued_before: 1,
            new_id: oid(5),
            version: 1,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        decode_request(&buf[..rf_len], neg.object_table()),
        Err(ViolationReason::UnknownOperation)
    );
    let rfb_len = encode_request(
        oid(3),
        &Request::SurfaceRequestFeedback {
            queued_before: 1,
            new_id: oid(5),
            version: 1,
            commit_seq: 1,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        neg.handle_raw_request(&buf[..rfb_len], 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: surface_req::REQUEST_FEEDBACK,
            object: 3,
        })
    );
    assert_eq!(neg.phase(), SessionPhase::Closed);
}

#[test]
fn v1_app_view_keeps_16_byte_configure_and_rejects_ack_configure() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, _) = establish(cfg, SessionRole::APPLICATION, 1);
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            surface: oid(2),
        },
        0,
        0,
    ));

    let mut buf = [0u8; MAX_FRAME];
    let cfg_v1 = encode_event(
        oid(3),
        &Event::AppViewConfigure {
            width: 800,
            height: 480,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(cfg_v1, 16);
    assert_eq!(
        decode_event(&buf[..cfg_v1], neg.object_table())
            .unwrap()
            .event,
        Event::AppViewConfigure {
            width: 800,
            height: 480,
        }
    );

    // 20 B v2 Configure on AppView v1 -> TooLong(65).
    let cfg_v2 = encode_event(
        oid(3),
        &Event::AppViewConfigureV2 {
            width: 800,
            height: 480,
            serial: 1,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(cfg_v2, 20);
    assert_eq!(
        decode_event(&buf[..cfg_v2], neg.object_table()),
        Err(ViolationReason::TooLong)
    );

    // AckConfigure on AppView v1 -> Violation(UnknownOperation(67)) & close.
    let ack_len = encode_request(
        oid(3),
        &Request::AppViewAckConfigure { serial: 1 },
        &mut buf,
    )
    .unwrap();
    assert_eq!(
        neg.handle_raw_request(&buf[..ack_len], 0, 0),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::UnknownOperation,
            opcode: app_view_req::ACK_CONFIGURE,
            object: 3,
        })
    );
    assert_eq!(neg.phase(), SessionPhase::Closed);
}

#[test]
fn v1_seat_rejects_capabilities_event() {
    let mut table = ObjectTable::with_session(1).unwrap();
    table.insert_client(oid(2), InterfaceId::Seat, 1).unwrap();
    let frame = raw_frame(2, seat_evt::CAPABILITIES, &[1]);
    assert_eq!(
        decode_event(&frame, &table),
        Err(ViolationReason::UnknownOperation)
    );
}

#[test]
fn v1_keyboard_keeps_64_byte_key_and_rejects_v2_named_keys_and_trace() {
    let mut table = ObjectTable::with_session(1).unwrap();
    table
        .insert_client(oid(2), InterfaceId::Keyboard, 1)
        .unwrap();

    // Canonical 64 B v1 Key with NamedKey::MOD_GUI (9) passes.
    let mut buf = [0u8; MAX_FRAME];
    let v1_len = encode_event(
        oid(2),
        &Event::KeyboardKey {
            surface: oid(3),
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0xE3),
                meaning: KeyMeaning::Named(NamedKey::MOD_GUI),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(10),
                synthetic: false,
            },
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(v1_len, 64);
    assert!(decode_event(&buf[..v1_len], &table).is_ok());

    // NamedKey 10..=13 on Keyboard v1 wire -> OutOfRange(66).
    for num in 10u32..=13u32 {
        let raw = raw_frame(
            2,
            keyboard_evt::KEY,
            &[3, 7, 0, 1, 0, 7, 0x52, 2, num, 0, 0, 0, 10, 0],
        );
        assert_eq!(raw.len(), 64);
        assert_eq!(decode_event(&raw, &table), Err(ViolationReason::OutOfRange));
    }

    // 72 B v2 payload on Keyboard v1 -> TooLong(65).
    let v2_len = encode_event(
        oid(2),
        &Event::KeyboardKeyV2 {
            surface: oid(3),
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning: KeyMeaning::Char('a'),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(10),
                synthetic: false,
            },
            trace: 99,
        },
        &mut buf,
    )
    .unwrap();
    assert_eq!(v2_len, 72);
    assert_eq!(
        decode_event(&buf[..v2_len], &table),
        Err(ViolationReason::TooLong)
    );
}

#[test]
fn v1_shell_extension_keeps_v1_layout_and_rejects_v2_shell_opcodes() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, welcome) = establish(cfg, SessionRole::SHELL, 1);

    let Event::Welcome { interfaces, .. } = welcome else {
        panic!("expected Welcome");
    };
    assert_eq!(interfaces.len(), 7);
    assert_eq!(interfaces.version_of(InterfaceId::Session), Some(1));
    assert_eq!(interfaces.version_of(InterfaceId::ShellManager), Some(2));
    for v2_only in InterfaceId::V2_NEW_CORE {
        assert_eq!(interfaces.version_of(v2_only), None);
    }
    for reserved in InterfaceId::RESERVED_CORE {
        assert_eq!(interfaces.version_of(reserved), None);
    }

    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    ));

    // v1 SetPlacement (36 B) permits only ShellLayer::Shell and rejects all other layers.
    let mut buf = [0u8; MAX_FRAME];
    let p1_len = encode_request(
        oid(4),
        &Request::Shell(ShellRequest::SetPlacement {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
        }),
        &mut buf,
    )
    .unwrap();
    assert_eq!(p1_len, 36);
    assert_reply_ok(neg.handle_raw_request(&buf[..p1_len], 0, 0));
    for disallowed_v1_layer in [
        ShellLayer::Background,
        ShellLayer::Application,
        ShellLayer::Overlay,
        ShellLayer::Trusted,
    ] {
        assert_reply_err(
            neg.handle_request(
                oid(4),
                Request::Shell(ShellRequest::SetPlacement {
                    queued_before: 0,
                    layer: disallowed_v1_layer,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 24,
                }),
                0,
                0,
            ),
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
        assert_eq!(neg.phase(), SessionPhase::Established);
    }

    // v2 SetPlacement (40 B with output_id) on ShellSurface v1 -> TooLong(65).
    let p2_len = encode_request(
        oid(4),
        &Request::Shell(ShellRequest::SetPlacementV2 {
            queued_before: 0,
            layer: ShellLayer::Shell,
            x: 0,
            y: 0,
            width: 800,
            height: 24,
            output_id: 1,
        }),
        &mut buf,
    )
    .unwrap();
    assert_eq!(p2_len, 40);
    assert_eq!(
        decode_request(&buf[..p2_len], neg.object_table()),
        Err(ViolationReason::TooLong)
    );

    // v2 shell requests on v1 objects -> UnknownOperation(67).
    for (obj, op) in [
        (4u32, shell_surface_req::SET_VISIBLE),
        (4u32, shell_surface_req::SET_LAYER),
        (2u32, shell_manager_req::FOCUS_VIEW),
        (2u32, shell_manager_req::ADD_LOGICAL_OUTPUT),
        (2u32, shell_manager_req::REMOVE_LOGICAL_OUTPUT),
    ] {
        let frame = raw_frame(obj, op, &[]);
        assert_eq!(
            decode_request(&frame, neg.object_table()),
            Err(ViolationReason::UnknownOperation)
        );
    }

    // v2 shell events on ShellManager v1 -> UnknownOperation(67).
    for op in [
        shell_manager_evt::VIEW_READY,
        shell_manager_evt::VIEW_UNRESPONSIVE,
        shell_manager_evt::VIEW_RECOVERED,
        shell_manager_evt::APP_DIALOG_REQUESTED,
    ] {
        let frame = raw_frame(2, op, &[]);
        assert_eq!(
            decode_event(&frame, neg.object_table()),
            Err(ViolationReason::UnknownOperation)
        );
    }
}

#[test]
fn v2_client_against_v1_server_clamps_to_v1_and_probes_return_unsupported() {
    let v1_cfg = ServerConfig::v0_default(Epoch::new(5));
    let (mut neg, welcome) = establish(v1_cfg, SessionRole::APPLICATION, 2);

    let Event::Welcome {
        session_version,
        interfaces,
        ..
    } = welcome
    else {
        panic!("expected Welcome");
    };
    assert_eq!(session_version, 1);
    assert_eq!(interfaces.len(), 6);
    assert_eq!(interfaces.version_of(InterfaceId::Clipboard), None);
    assert_eq!(interfaces.version_of(InterfaceId::Output), None);
    assert_eq!(interfaces.version_of(InterfaceId::FrameCredit), None);

    // Probing v2 on core 1..=6 or Bind(13/14/15) returns Unsupported(2) keeping session alive.
    assert_reply_err(
        neg.handle_request(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            0,
            0,
        ),
        CallError::Unsupported,
        u32::from(InterfaceId::Surface.number()),
    );
    assert_eq!(neg.object_table().last_client_id(), 1);
    assert_eq!(neg.phase(), SessionPhase::Established);

    for iface in [
        InterfaceId::Clipboard,
        InterfaceId::Output,
        InterfaceId::FrameCredit,
    ] {
        assert_reply_err(
            neg.handle_request(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: iface.number(),
                    version: 1,
                    new_id: oid(2),
                },
                0,
                0,
            ),
            CallError::Unsupported,
            u32::from(iface.number()),
        );
        assert_eq!(neg.object_table().last_client_id(), 1);
        assert_eq!(neg.phase(), SessionPhase::Established);
    }
}

// =========================================================================
// NamedKey 10..=13 degradation for Keyboard v1 (1 case)
// =========================================================================

#[test]
fn v1_keyboard_degrades_v2_named_keys_to_nul_preserving_hid_usage() {
    let mut v1_table = ObjectTable::with_session(1).unwrap();
    v1_table
        .insert_client(oid(2), InterfaceId::Keyboard, 1)
        .unwrap();

    let v2_keys = [
        (NamedKey::UP, HidUsage::new(0x07, 0x52)),
        (NamedKey::DOWN, HidUsage::new(0x07, 0x51)),
        (NamedKey::PAGE_UP, HidUsage::new(0x07, 0x4B)),
        (NamedKey::PAGE_DOWN, HidUsage::new(0x07, 0x4E)),
    ];

    for (named, usage) in v2_keys {
        let orig = KeyEvent {
            usage,
            meaning: KeyMeaning::Named(named),
            mods: ModSet::from_bits(0x0002),
            action: KeyAction::Press,
            time: MonoTime::from_nanos(12_345),
            synthetic: false,
        };

        // Keyboard v2 preserves the named key unchanged.
        assert_eq!(degrade_key_event_for_version(orig, 2), orig);

        // Keyboard v1 degrades 10..=13 to Char(U+0000) preserving HidUsage and metadata.
        let degraded = degrade_key_event_for_version(orig, 1);
        assert_eq!(degraded.usage, usage);
        assert_eq!(degraded.mods, orig.mods);
        assert_eq!(degraded.action, orig.action);
        assert_eq!(degraded.time, orig.time);
        assert_eq!(degraded.synthetic, orig.synthetic);
        let KeyMeaning::Char(ch) = degraded.meaning else {
            panic!("expected Char(U+0000) degradation");
        };
        assert_eq!(ch, '\0');
        assert!(
            ch.is_control(),
            "degraded scalar must be non-printable control"
        );

        // Encodes as canonical 64 B v1 Keyboard.Key frame and round-trips with zero diff.
        let evt = Event::KeyboardKey {
            surface: oid(3),
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(1),
            event: degraded,
        };
        let mut buf = [0u8; MAX_FRAME];
        let len = encode_event(oid(2), &evt, &mut buf).unwrap();
        assert_eq!(len, 64);
        let dec = decode_event(&buf[..len], &v1_table).unwrap();
        assert_eq!(dec.event, evt);
    }

    // Baseline v1 named keys (1..=9) and Char meanings are NOT degraded on v1.
    let v1_named = KeyEvent {
        usage: HidUsage::new(0x07, 0xE3),
        meaning: KeyMeaning::Named(NamedKey::MOD_GUI),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(1),
        synthetic: false,
    };
    assert_eq!(degrade_key_event_for_version(v1_named, 1), v1_named);
}

// =========================================================================
// Reserved core slot Bind -> Unsupported cases (5 slots 7..=11 + 17 Capture)
// =========================================================================

#[allow(clippy::panic, reason = "integration test assertion helper")]
fn assert_reserved_bind_unsupported(iface: InterfaceId) {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    assert_eq!(cfg.max_version(iface), 0);
    assert_eq!(
        ServerConfig::v0_default(Epoch::new(7)).max_version(iface),
        0
    );
    let (mut neg, welcome) = establish(cfg, SessionRole::APPLICATION, 2);

    let Event::Welcome { interfaces, .. } = welcome else {
        panic!("expected Welcome");
    };
    assert_eq!(
        interfaces.version_of(iface),
        None,
        "reserved interface {iface:?} must never appear in Welcome"
    );

    let before_last = neg.object_table().last_client_id();
    let out = neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: iface.number(),
            version: 1,
            new_id: oid(2),
        },
        0,
        0,
    );
    assert_reply_err(out, CallError::Unsupported, u32::from(iface.number()));
    assert_eq!(neg.object_table().last_client_id(), before_last);
    assert_eq!(neg.object_table().get(oid(2)), None);
    assert_eq!(neg.phase(), SessionPhase::Established);
}

#[test]
fn reserved_slot_07_embedded_view_bind_returns_unsupported_and_keeps_session_alive() {
    assert_reserved_bind_unsupported(InterfaceId::EmbeddedView);
}

#[test]
fn reserved_slot_08_pointer_bind_returns_unsupported_and_keeps_session_alive() {
    assert_reserved_bind_unsupported(InterfaceId::Pointer);
}

#[test]
fn reserved_slot_09_touch_bind_returns_unsupported_and_keeps_session_alive() {
    assert_reserved_bind_unsupported(InterfaceId::Touch);
}

#[test]
fn reserved_slot_10_text_input_bind_returns_unsupported_and_keeps_session_alive() {
    assert_reserved_bind_unsupported(InterfaceId::TextInput);
}

#[test]
fn reserved_slot_11_ime_session_bind_returns_unsupported_and_keeps_session_alive() {
    assert_reserved_bind_unsupported(InterfaceId::ImeSession);
}

#[test]
fn reserved_slot_17_capture_omitted_from_welcome_and_bind_returns_unsupported() {
    assert_reserved_bind_unsupported(InterfaceId::Capture);
}

// =========================================================================
// Full v2 SessionNegotiator lifecycle & error-path coverage
// =========================================================================

#[test]
fn v2_session_lifecycle_popup_dialog_clipboard_output_frame_credit_feedback_and_shell_v2() {
    let cfg = ServerConfig::v0_v2(Epoch::new(7));
    let (mut neg, _) = establish(cfg, SessionRole::APPLICATION, 2);
    assert_eq!(neg.session_version(), Some(2));
    assert_eq!(neg.object_table().max_frame_size(), MAX_FRAME_V2);

    // Create Surface v2 (id 2, id 3, id 4) and Buffer v1 (id 5).
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            width: 4,
            height: 4,
            stride: 16,
            format: PixelFormat::Rgba8Premul,
        },
        1,
        64,
    ));

    // CreateDialog requires version >= 2 (version 1 -> InvalidArgument(5)).
    assert_reply_err(
        neg.handle_request(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 0,
                new_id: oid(6),
                version: 1,
                surface: oid(2),
                parent: 0,
                modal: false,
            },
            0,
            0,
        ),
        CallError::InvalidArgument,
        0,
    );
    // Valid CreateDialog at version 2 succeeds.
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreateDialog {
            queued_before: 0,
            new_id: oid(6),
            version: 2,
            surface: oid(2),
            parent: 0,
            modal: true,
        },
        0,
        0,
    ));
    assert_eq!(
        neg.object_table().get(oid(6)),
        Some((InterfaceId::AppView, 2))
    );
    assert_eq!(
        neg.handle_request(oid(6), Request::AppViewAckConfigure { serial: 1 }, 0, 0),
        DispatchOutcome::Accepted
    );

    // CreatePopup rejects zero-area anchor/size with InvalidArgument(5).
    assert_reply_err(
        neg.handle_request(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 1,
                new_id: oid(7),
                version: 1,
                surface: oid(3),
                parent: oid(2),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 0,
                anchor_height: 10,
                width: 50,
                height: 50,
            },
            0,
            0,
        ),
        CallError::InvalidArgument,
        0,
    );
    // Valid CreatePopup succeeds, Reposition succeeds (and rejects zero-area).
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 1,
            new_id: oid(7),
            version: 1,
            surface: oid(3),
            parent: oid(2),
            anchor_x: 1,
            anchor_y: 2,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        },
        0,
        0,
    ));
    assert_reply_err(
        neg.handle_request(
            oid(7),
            Request::PopupReposition {
                queued_before: 1,
                anchor_x: 1,
                anchor_y: 2,
                anchor_width: 10,
                anchor_height: 10,
                width: 0,
                height: 50,
            },
            0,
            0,
        ),
        CallError::InvalidArgument,
        0,
    );
    assert_reply_ok(neg.handle_request(
        oid(7),
        Request::PopupReposition {
            queued_before: 1,
            anchor_x: 1,
            anchor_y: 2,
            anchor_width: 10,
            anchor_height: 10,
            width: 60,
            height: 40,
        },
        0,
        0,
    ));

    // Surface.CommitV2, RequestFrame, and RequestFeedback on active Popup/AppView surface.
    assert_eq!(
        neg.handle_request(
            oid(3),
            Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(5),
                damage: DamageRectList::new(),
                trace: 77,
            },
            0,
            0,
        ),
        DispatchOutcome::Accepted
    );
    assert_reply_ok(neg.handle_request(
        oid(3),
        Request::SurfaceRequestFrame {
            queued_before: 2,
            new_id: oid(8),
            version: 1,
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        oid(3),
        Request::SurfaceRequestFeedback {
            queued_before: 2,
            new_id: oid(9),
            version: 1,
            commit_seq: 1,
        },
        0,
        0,
    ));
    assert_eq!(
        neg.handle_request(oid(8), Request::FrameCreditDestroy, 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(
        neg.handle_request(oid(9), Request::PresentationFeedbackDestroy, 0, 0),
        DispatchOutcome::Accepted
    );

    // Popup.Destroy transitions surface to RoleLost, preventing role reuse.
    assert_eq!(
        neg.handle_request(oid(7), Request::PopupDestroy, 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(neg.object_table().get(oid(7)), None);
    // SessionNegotiator is Copy; snapshot it to exercise the closing violation path without closing `neg`.
    let mut reused = neg;
    assert_eq!(
        reused.handle_request(
            ObjectId::SESSION,
            Request::CreatePopup {
                queued_before: 5,
                new_id: oid(10),
                version: 1,
                surface: oid(3),
                parent: oid(2),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 40,
                height: 30,
            },
            0,
            0,
        ),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::StateViolation,
            opcode: session_req::CREATE_POPUP,
            object: ObjectId::SESSION.get(),
        })
    );

    // Bind Clipboard (13), Output (14), FrameCredit (15) on v2 session.
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 5,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: oid(10),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 5,
            interface: InterfaceId::Output.number(),
            version: 1,
            new_id: oid(11),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 5,
            interface: InterfaceId::FrameCredit.number(),
            version: 1,
            new_id: oid(12),
        },
        0,
        0,
    ));

    // Large Clipboard.SetSnapshot frame (> 512 B, <= 8192 B) via handle_raw_request on Session v2.
    let mut mimes = ClipboardTypeList::new();
    mimes
        .push(ClipboardTypeTag::from_str_checked("text/plain").unwrap())
        .unwrap();
    let big_set = Request::ClipboardSetSnapshot {
        queued_before: 5,
        focus_surface: oid(2),
        input_serial: 1,
        types: mimes,
        payload: ClipboardPayload::from_slice(&[0x33u8; 2_048]).unwrap(),
    };
    let mut big_buf = vec![0u8; MAX_FRAME_V2];
    let big_len = encode_request(oid(10), &big_set, &mut big_buf).unwrap();
    assert!(big_len > MAX_FRAME && big_len <= MAX_FRAME_V2);
    assert_reply_ok(neg.handle_raw_request(&big_buf[..big_len], 0, 0));

    assert_reply_ok(neg.handle_request(
        oid(10),
        Request::ClipboardReadSnapshot {
            queued_before: 5,
            focus_surface: oid(2),
            input_serial: 1,
            expected_version: 1,
            wanted_type: ClipboardTypeTag::from_str_checked("text/plain").unwrap(),
        },
        0,
        0,
    ));
    assert_reply_ok(neg.handle_request(
        oid(10),
        Request::ClipboardClear { queued_before: 5 },
        0,
        0,
    ));
    assert_eq!(
        neg.handle_request(oid(10), Request::ClipboardDestroy, 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(
        neg.handle_request(oid(11), Request::OutputDestroy, 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(
        neg.handle_request(oid(12), Request::FrameCreditDestroy, 0, 0),
        DispatchOutcome::Accepted
    );

    // Re-binding Clipboard succeeds after Destroy, then second simultaneous Bind(13) -> StateViolation.
    assert_reply_ok(neg.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 8,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: oid(13),
        },
        0,
        0,
    ));
    assert_eq!(
        neg.handle_request(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 8,
                interface: InterfaceId::Clipboard.number(),
                version: 1,
                new_id: oid(14),
            },
            0,
            0,
        ),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::StateViolation,
            opcode: session_req::BIND,
            object: ObjectId::SESSION.get(),
        })
    );

    // Shell v2 session lifecycle: SetVisible, SetLayer (reject Trusted), SetPlacementV2, FocusView, Add/RemoveLogicalOutput.
    let (mut shell, shell_welcome) = establish(cfg, SessionRole::SHELL, 2);
    let Event::Welcome { interfaces, .. } = shell_welcome else {
        panic!("expected Welcome");
    };
    assert_eq!(interfaces.version_of(InterfaceId::ShellManager), Some(2));
    assert_reply_ok(shell.handle_request(
        ObjectId::SESSION,
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::ShellManager.number(),
            version: 2,
            new_id: oid(2),
        },
        0,
        0,
    ));
    assert_reply_ok(shell.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(shell.handle_request(
        oid(2),
        Request::Shell(ShellRequest::CreateShellSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 2,
            surface: oid(3),
            role: ShellSurfaceRole::StatusBar,
        }),
        0,
        0,
    ));
    assert_reply_ok(shell.handle_request(
        oid(4),
        Request::Shell(ShellRequest::SetVisible {
            queued_before: 0,
            visible: true,
        }),
        0,
        0,
    ));
    for allowed_layer in [
        ShellLayer::Background,
        ShellLayer::Shell,
        ShellLayer::Overlay,
    ] {
        assert_reply_ok(shell.handle_request(
            oid(4),
            Request::Shell(ShellRequest::SetLayer {
                queued_before: 0,
                layer: allowed_layer,
            }),
            0,
            0,
        ));
    }
    for denied_layer in [ShellLayer::Application, ShellLayer::Trusted] {
        assert_reply_err(
            shell.handle_request(
                oid(4),
                Request::Shell(ShellRequest::SetLayer {
                    queued_before: 0,
                    layer: denied_layer,
                }),
                0,
                0,
            ),
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
        assert_eq!(shell.phase(), SessionPhase::Established);
    }
    for allowed_layer in [
        ShellLayer::Background,
        ShellLayer::Shell,
        ShellLayer::Overlay,
    ] {
        assert_reply_ok(shell.handle_request(
            oid(4),
            Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 0,
                layer: allowed_layer,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
                output_id: 1,
            }),
            0,
            0,
        ));
    }
    for denied_layer in [ShellLayer::Application, ShellLayer::Trusted] {
        assert_reply_err(
            shell.handle_request(
                oid(4),
                Request::Shell(ShellRequest::SetPlacementV2 {
                    queued_before: 0,
                    layer: denied_layer,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 24,
                    output_id: 1,
                }),
                0,
                0,
            ),
            CallError::PermissionDenied,
            u32::from(InterfaceId::ShellSurface.number()),
        );
        assert_eq!(shell.phase(), SessionPhase::Established);
    }
    assert_reply_ok(shell.handle_request(
        oid(2),
        Request::Shell(ShellRequest::FocusView {
            queued_before: 0,
            view_id: 7,
        }),
        0,
        0,
    ));
    assert_reply_ok(shell.handle_request(
        oid(2),
        Request::Shell(ShellRequest::AddLogicalOutput {
            queued_before: 0,
            x: 0,
            y: 0,
            width: 800,
            height: 480,
            transform: OutputTransform::Normal,
            scale_num: 1,
            scale_den: 1,
        }),
        0,
        0,
    ));
    assert_reply_err(
        shell.handle_request(
            oid(2),
            Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 0,
                x: 0,
                y: 0,
                width: 0,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            }),
            0,
            0,
        ),
        CallError::InvalidArgument,
        0,
    );
    assert_reply_ok(shell.handle_request(
        oid(2),
        Request::Shell(ShellRequest::RemoveLogicalOutput {
            queued_before: 0,
            output_id: 1,
        }),
        0,
        0,
    ));

    // CreateDialog requires application role (SHELL role gets PermissionDenied(3)).
    assert_reply_ok(shell.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(5),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_err(
        shell.handle_request(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 0,
                new_id: oid(6),
                version: 2,
                surface: oid(5),
                parent: 0,
                modal: false,
            },
            0,
            0,
        ),
        CallError::PermissionDenied,
        u32::from(InterfaceId::AppView.number()),
    );

    // Dialog respects max_views quota.
    let mut tight = cfg;
    tight.quotas.max_views = 0;
    let (mut qneg, _) = establish(tight, SessionRole::APPLICATION, 2);
    assert_reply_ok(qneg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_err(
        qneg.handle_request(
            ObjectId::SESSION,
            Request::CreateDialog {
                queued_before: 0,
                new_id: oid(3),
                version: 2,
                surface: oid(2),
                parent: 0,
                modal: false,
            },
            0,
            0,
        ),
        CallError::QuotaExceeded,
        QuotaKind::Views.code(),
    );

    // Verify RequestFrame on NoRole surface triggers StateViolation(71).
    assert_eq!(
        qneg.handle_request(
            oid(2),
            Request::SurfaceRequestFrame {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
            },
            0,
            0,
        ),
        DispatchOutcome::Violation(Event::Violation {
            reason: ViolationReason::StateViolation,
            opcode: surface_req::REQUEST_FRAME,
            object: 2,
        })
    );

    // Verify Surface.Destroy cascades Popup without underflowing views_count.
    let (mut pneg, _) = establish(cfg, SessionRole::APPLICATION, 2);
    assert_reply_ok(pneg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(pneg.handle_request(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(3),
            version: 2,
        },
        0,
        0,
    ));
    assert_reply_ok(pneg.handle_request(
        ObjectId::SESSION,
        Request::CreatePopup {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
            surface: oid(3),
            parent: oid(2),
            anchor_x: 0,
            anchor_y: 0,
            anchor_width: 10,
            anchor_height: 10,
            width: 50,
            height: 50,
        },
        0,
        0,
    ));
    assert_eq!(
        pneg.handle_request(oid(3), Request::SurfaceDestroy, 0, 0),
        DispatchOutcome::Accepted
    );
    assert_eq!(pneg.object_table().get(oid(3)), None);
    assert_eq!(pneg.object_table().get(oid(4)), None);

    // Ensure ShellEvent v2 variants round-trip via table too.
    let mut sbuf = [0u8; MAX_FRAME];
    let ev = Event::Shell(ShellEvent::AppDialogRequested {
        view_id: 3,
        session_id: 1,
        parent_view_id: 2,
        modal: true,
    });
    let slen = encode_event(oid(2), &ev, &mut sbuf).unwrap();
    assert_eq!(
        decode_event(&sbuf[..slen], shell.object_table())
            .unwrap()
            .event,
        ev
    );
}
