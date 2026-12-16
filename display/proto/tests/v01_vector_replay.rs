//! Frozen v1 round-trip wire byte vector replay tests.
//!
//! The static byte vectors in `vectors/v01_roundtrip.tsv` were captured from
//! the baseline v1 codec before v2 protocol additions. They must never be
//! regenerated; every v1 message must continue to decode and re-encode with
//! zero byte difference.

use std::collections::BTreeSet;

use kosmo_proto::{
    CallError, DamageRectList, Direction, Event, FormatSet, FrameHeader, InterfaceId,
    InterfaceList, InterfaceOffer, MAX_DAMAGE, MAX_FRAME, Message, ObjectId, ObjectTable,
    RawDamageRect, ReplyStatus, Request, ShellEvent, ShellLayer, ShellRequest, ShellStopOutcome,
    ShellStopScope, ShellSurfaceRole, ShellViewRole, ViolationReason, decode_event, decode_request,
    decode_with_interface, encode_message,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};

const FROZEN_V1_VECTORS: &str = include_str!("vectors/v01_roundtrip.tsv");

#[allow(clippy::unwrap_used, reason = "static test fixture construction")]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[allow(clippy::unwrap_used, reason = "static test fixture construction")]
fn v1_object_table() -> ObjectTable {
    let mut table = ObjectTable::with_session(1).unwrap();
    table.insert_client(oid(2), InterfaceId::Buffer, 1).unwrap();
    table
        .insert_client(oid(3), InterfaceId::Surface, 1)
        .unwrap();
    table
        .insert_client(oid(4), InterfaceId::AppView, 1)
        .unwrap();
    table.insert_client(oid(5), InterfaceId::Seat, 1).unwrap();
    table
        .insert_client(oid(6), InterfaceId::Keyboard, 1)
        .unwrap();
    table
        .insert_client(oid(7), InterfaceId::ShellManager, 1)
        .unwrap();
    table
        .insert_client(oid(8), InterfaceId::ShellSurface, 1)
        .unwrap();
    table
}

#[allow(clippy::unwrap_used, reason = "static test fixture construction")]
fn expected_v1_cases() -> Vec<(&'static str, ObjectId, Message)> {
    let mut welcome_ifaces = InterfaceList::new();
    for iface in InterfaceId::ALL {
        welcome_ifaces
            .push(InterfaceOffer::new(iface, 1).unwrap())
            .unwrap();
    }

    let mut damage_16 = DamageRectList::new();
    for idx in 0..MAX_DAMAGE {
        let base = idx as u32;
        damage_16
            .push(RawDamageRect::new(base * 4, base * 2, 16, 8))
            .unwrap();
    }

    vec![
        (
            "session_hello",
            ObjectId::SESSION,
            Message::Request(Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            }),
        ),
        (
            "session_welcome",
            ObjectId::SESSION,
            Message::Event(Event::Welcome {
                epoch: Epoch::new(7),
                formats: FormatSet::ALL,
                output_width: 800,
                output_height: 480,
                session_version: 1,
                interfaces: welcome_ifaces,
            }),
        ),
        (
            "session_reply_ok",
            ObjectId::SESSION,
            Message::Event(Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            }),
        ),
        (
            "session_reply_error",
            ObjectId::SESSION,
            Message::Event(Event::Reply {
                status: ReplyStatus::Error(CallError::InvalidArgument),
                detail: 5,
            }),
        ),
        (
            "session_bind",
            ObjectId::SESSION,
            Message::Request(Request::Bind {
                queued_before: 2,
                interface: InterfaceId::Seat.number(),
                version: 1,
                new_id: oid(10),
            }),
        ),
        (
            "session_create_buffer",
            ObjectId::SESSION,
            Message::Request(Request::CreateBuffer {
                queued_before: 3,
                new_id: oid(10),
                version: 1,
                width: 800,
                height: 480,
                stride: 3_200,
                format: PixelFormat::Rgba8Premul,
            }),
        ),
        (
            "session_create_surface",
            ObjectId::SESSION,
            Message::Request(Request::CreateSurface {
                queued_before: 4,
                new_id: oid(10),
                version: 1,
            }),
        ),
        (
            "session_create_app_view",
            ObjectId::SESSION,
            Message::Request(Request::CreateAppView {
                queued_before: 5,
                new_id: oid(10),
                version: 1,
                surface: oid(3),
            }),
        ),
        (
            "session_ping",
            ObjectId::SESSION,
            Message::Event(Event::Ping { serial: 99 }),
        ),
        (
            "session_pong",
            ObjectId::SESSION,
            Message::Request(Request::Pong { serial: 42 }),
        ),
        (
            "session_violation",
            ObjectId::SESSION,
            Message::Event(Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: 2,
                object: 3,
            }),
        ),
        (
            "buffer_destroy",
            oid(2),
            Message::Request(Request::BufferDestroy),
        ),
        (
            "buffer_released",
            oid(2),
            Message::Event(Event::BufferReleased {
                commit_seq: 0x0123_4567_89AB_CDEF,
            }),
        ),
        (
            "surface_commit_empty",
            oid(3),
            Message::Request(Request::SurfaceCommit {
                seq: 1,
                buffer: oid(2),
                damage: DamageRectList::new(),
            }),
        ),
        (
            "surface_commit_max16",
            oid(3),
            Message::Request(Request::SurfaceCommit {
                seq: 2,
                buffer: oid(2),
                damage: damage_16,
            }),
        ),
        (
            "surface_destroy",
            oid(3),
            Message::Request(Request::SurfaceDestroy),
        ),
        (
            "app_view_configure",
            oid(4),
            Message::Event(Event::AppViewConfigure {
                width: 800,
                height: 480,
            }),
        ),
        (
            "app_view_destroy",
            oid(4),
            Message::Request(Request::AppViewDestroy),
        ),
        (
            "seat_get_keyboard",
            oid(5),
            Message::Request(Request::SeatGetKeyboard {
                queued_before: 6,
                new_id: oid(10),
                version: 1,
            }),
        ),
        (
            "seat_destroy",
            oid(5),
            Message::Request(Request::SeatDestroy),
        ),
        (
            "keyboard_enter",
            oid(6),
            Message::Event(Event::KeyboardEnter {
                surface: oid(3),
                epoch: Epoch::new(7),
                focus_gen: FocusGen::new(12),
            }),
        ),
        (
            "keyboard_leave",
            oid(6),
            Message::Event(Event::KeyboardLeave {
                surface: oid(3),
                epoch: Epoch::new(7),
                focus_gen: FocusGen::new(13),
            }),
        ),
        (
            "keyboard_key_char",
            oid(6),
            Message::Event(Event::KeyboardKey {
                surface: oid(3),
                epoch: Epoch::new(7),
                focus_gen: FocusGen::new(14),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Char('a'),
                    mods: ModSet::from_bits(0x0102),
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(1_000_000),
                    synthetic: false,
                },
            }),
        ),
        (
            "keyboard_key_synthetic_named",
            oid(6),
            Message::Event(Event::KeyboardKey {
                surface: oid(3),
                epoch: Epoch::new(7),
                focus_gen: FocusGen::new(14),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0xE3),
                    meaning: KeyMeaning::Named(NamedKey::MOD_GUI),
                    mods: ModSet::from_bits(0x0008),
                    action: KeyAction::Release,
                    time: MonoTime::from_nanos(2_000_000),
                    synthetic: true,
                },
            }),
        ),
        (
            "keyboard_overflow",
            oid(6),
            Message::Event(Event::KeyboardOverflow),
        ),
        (
            "keyboard_destroy",
            oid(6),
            Message::Request(Request::KeyboardDestroy),
        ),
        (
            "shell_manager_create_shell_surface",
            oid(7),
            Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 1,
                new_id: oid(10),
                version: 1,
                surface: oid(3),
                role: ShellSurfaceRole::StatusBar,
            })),
        ),
        (
            "shell_manager_activate_view",
            oid(7),
            Message::Request(Request::Shell(ShellRequest::ActivateView {
                queued_before: 2,
                view_id: 0x0123_4567_89AB_CDEF,
            })),
        ),
        (
            "shell_manager_request_stop_foreground",
            oid(7),
            Message::Request(Request::Shell(ShellRequest::RequestStop {
                queued_before: 3,
                session_id: 0,
                scope: ShellStopScope::FocusedJobs,
            })),
        ),
        (
            "shell_manager_request_stop_session",
            oid(7),
            Message::Request(Request::Shell(ShellRequest::RequestStop {
                queued_before: 3,
                session_id: 9,
                scope: ShellStopScope::FocusedJobs,
            })),
        ),
        (
            "shell_manager_destroy",
            oid(7),
            Message::Request(Request::Shell(ShellRequest::DestroyManager)),
        ),
        (
            "shell_manager_view_appeared",
            oid(7),
            Message::Event(Event::Shell(ShellEvent::ViewAppeared {
                view_id: 1,
                session_id: 2,
                role: ShellViewRole::Application,
            })),
        ),
        (
            "shell_manager_view_disappeared",
            oid(7),
            Message::Event(Event::Shell(ShellEvent::ViewDisappeared {
                view_id: 1,
                session_id: 2,
            })),
        ),
        (
            "shell_manager_active_view_changed_cleared",
            oid(7),
            Message::Event(Event::Shell(ShellEvent::ActiveViewChanged {
                view_id: 0,
                session_id: 0,
                focus_gen: 8,
            })),
        ),
        (
            "shell_manager_active_view_changed_active",
            oid(7),
            Message::Event(Event::Shell(ShellEvent::ActiveViewChanged {
                view_id: 1,
                session_id: 2,
                focus_gen: 0x0123_4567_89AB_CDEF,
            })),
        ),
        (
            "shell_manager_stop_reported",
            oid(7),
            Message::Event(Event::Shell(ShellEvent::StopReported {
                stop_id: 11,
                outcome: ShellStopOutcome::Accepted,
            })),
        ),
        (
            "shell_surface_set_placement",
            oid(8),
            Message::Request(Request::Shell(ShellRequest::SetPlacement {
                queued_before: 4,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            })),
        ),
        (
            "shell_surface_destroy",
            oid(8),
            Message::Request(Request::Shell(ShellRequest::DestroySurface)),
        ),
        (
            "shell_surface_configure",
            oid(8),
            Message::Event(Event::Shell(ShellEvent::Configure {
                width: 800,
                height: 24,
            })),
        ),
    ]
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err(format!("odd hex length: {}", hex.len()));
    }
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let (chunks, _) = bytes.as_chunks::<2>();
    for pair in chunks {
        let s = core::str::from_utf8(pair).map_err(|_| "non-utf8 hex".to_string())?;
        let val = u8::from_str_radix(s, 16).map_err(|e| format!("bad hex `{s}`: {e}"))?;
        out.push(val);
    }
    Ok(out)
}

fn parse_direction(raw: &str) -> Result<Direction, String> {
    match raw {
        "Request" => Ok(Direction::Request),
        "Event" => Ok(Direction::Event),
        other => Err(format!("unknown direction `{other}`")),
    }
}

#[test]
fn replay_v01_34_messages_zero_byte_diff() {
    let table = v1_object_table();
    let expected = expected_v1_cases();
    assert_eq!(expected.len(), 39);

    let mut lines = FROZEN_V1_VECTORS.lines();
    let header = lines.next().expect("missing TSV header");
    assert_eq!(
        header,
        "case_id\tinterface\tdirection\topcode\tobject_id\tbyte_len\thex_bytes"
    );

    let mut row_count = 0usize;
    let mut distinct_core = BTreeSet::new();
    let mut distinct_shell = BTreeSet::new();

    for (line, (exp_id, exp_obj, exp_msg)) in lines.zip(expected.iter()) {
        row_count += 1;
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 7, "bad column count in `{line}`");

        let case_id = cols[0];
        let iface_raw: u16 = cols[1].parse().expect("valid interface u16");
        let direction = parse_direction(cols[2]).expect("valid direction");
        let opcode: u16 = cols[3].parse().expect("valid opcode u16");
        let object_raw: u32 = cols[4].parse().expect("valid object_id u32");
        let byte_len: usize = cols[5].parse().expect("valid byte_len");
        let frozen_bytes = decode_hex(cols[6]).expect("valid hex bytes");

        assert_eq!(case_id, *exp_id);
        assert_eq!(frozen_bytes.len(), byte_len, "{case_id}: byte_len mismatch");

        let iface = InterfaceId::from_raw(iface_raw).expect("valid v1 interface");
        let frame_header = FrameHeader::parse(&frozen_bytes).expect("valid v1 frame header");
        assert_eq!(frame_header.object, object_raw, "{case_id}: header object");
        assert_eq!(frame_header.opcode, opcode, "{case_id}: header opcode");
        assert_eq!(
            usize::from(frame_header.length),
            byte_len,
            "{case_id}: header length"
        );

        let (via_iface_obj, via_iface_msg) =
            decode_with_interface(&frozen_bytes, iface, 1, direction)
                .expect("decode_with_interface must succeed on frozen v1 vector");
        assert_eq!(via_iface_obj, *exp_obj, "{case_id}: object mismatch");
        assert_eq!(via_iface_msg, *exp_msg, "{case_id}: message mismatch");

        let decoded_msg = match direction {
            Direction::Request => {
                let decoded = decode_request(&frozen_bytes, &table)
                    .expect("decode_request must succeed on frozen v1 vector");
                assert_eq!(decoded.object, *exp_obj, "{case_id}: table object");
                assert_eq!(decoded.version, 1, "{case_id}: table version");
                Message::Request(decoded.request)
            }
            Direction::Event => {
                let decoded = decode_event(&frozen_bytes, &table)
                    .expect("decode_event must succeed on frozen v1 vector");
                assert_eq!(decoded.object, *exp_obj, "{case_id}: table object");
                assert_eq!(decoded.version, 1, "{case_id}: table version");
                Message::Event(decoded.event)
            }
        };
        assert_eq!(decoded_msg, *exp_msg, "{case_id}: table message mismatch");

        let mut reencoded = [0u8; MAX_FRAME];
        let relen =
            encode_message(*exp_obj, &decoded_msg, &mut reencoded).expect("re-encode must succeed");
        assert_eq!(
            &reencoded[..relen],
            frozen_bytes.as_slice(),
            "{case_id}: non-zero byte diff against frozen v1 vector"
        );

        let key = (iface.number(), direction as u8, opcode);
        if iface.is_extension() {
            distinct_shell.insert(key);
        } else {
            distinct_core.insert(key);
        }
    }

    assert_eq!(row_count, 39, "expected 39 frozen v1 vector cases");
    assert_eq!(
        FROZEN_V1_VECTORS.lines().count(),
        40,
        "expected header + 39 vector rows"
    );
    assert_eq!(
        distinct_core.len(),
        23,
        "must cover all 23 v1 core messages"
    );
    assert_eq!(
        distinct_shell.len(),
        11,
        "must cover all 11 v1 shell-extension messages"
    );
}
