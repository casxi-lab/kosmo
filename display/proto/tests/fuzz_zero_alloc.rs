//! Deterministic fixed-seed fuzz tests and static zero-allocation verification.

use kosmo_proto::{
    ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DECODE_MAX_HEAP_ALLOC, DamageRectList,
    DecodedEvent, DecodedRequest, Direction, Event, FUZZ_MUTATED_FRAMES, FUZZ_RANDOM_BYTES,
    FormatSet, HEADER_LEN, InterfaceId, InterfaceList, InterfaceOffer, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, MAX_FRAME, MAX_FRAME_V2, Message, ObjectId,
    ObjectTable, OutputTransform, PointerAxis, RawDamageRect, ReplyStatus, Request, ReservedEvent,
    ReservedRequest, SeatCapabilities, SessionNegotiator, ShellEvent, ShellLayer, ShellRequest,
    ShellStopOutcome, ShellStopScope, ShellSurfaceRole, ShellViewRole, TextInputText,
    ViolationReason, decode_event, decode_request, decode_with_interface,
    decode_with_interface_and_limit, encode_message,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
    PixelFormat,
};

struct Xorshift64 {
    state: u64,
}

impl Xorshift64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn fill_bytes(&mut self, slice: &mut [u8]) {
        for chunk in slice.chunks_mut(8) {
            let bytes = self.next_u64().to_le_bytes();
            for (dst, src) in chunk.iter_mut().zip(bytes.iter()) {
                *dst = *src;
            }
        }
    }
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn full_table() -> ObjectTable {
    let mut table = ObjectTable::with_session(1).unwrap();
    table
        .insert_client(ObjectId::new(2).unwrap(), InterfaceId::Buffer, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(3).unwrap(), InterfaceId::Surface, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(4).unwrap(), InterfaceId::AppView, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(5).unwrap(), InterfaceId::Seat, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(6).unwrap(), InterfaceId::Keyboard, 1)
        .unwrap();
    table
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn sample_frames() -> [([u8; MAX_FRAME], usize, bool); 23] {
    let id10 = ObjectId::new(10).unwrap();
    let buf_id = ObjectId::new(2).unwrap();
    let surf = ObjectId::new(3).unwrap();
    let view = ObjectId::new(4).unwrap();
    let seat = ObjectId::new(5).unwrap();
    let kb = ObjectId::new(6).unwrap();

    let mut ifaces = InterfaceList::new();
    ifaces
        .push(InterfaceOffer::new(InterfaceId::Session, 1).unwrap())
        .unwrap();
    ifaces
        .push(InterfaceOffer::new(InterfaceId::Seat, 1).unwrap())
        .unwrap();

    let mut damage = DamageRectList::new();
    damage.push(RawDamageRect::new(0, 0, 16, 16)).unwrap();

    let messages: [(ObjectId, Message, bool); 23] = [
        (
            ObjectId::SESSION,
            Message::Request(Request::Hello {
                queued_before: 0,
                major: 0,
                session_version: 1,
            }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Request(Request::Bind {
                queued_before: 0,
                interface: 5,
                version: 1,
                new_id: id10,
            }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Request(Request::CreateBuffer {
                queued_before: 0,
                new_id: id10,
                version: 1,
                width: 64,
                height: 64,
                stride: 256,
                format: PixelFormat::Rgba8Premul,
            }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Request(Request::CreateSurface {
                queued_before: 0,
                new_id: id10,
                version: 1,
            }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Request(Request::CreateAppView {
                queued_before: 0,
                new_id: id10,
                version: 1,
                surface: surf,
            }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Request(Request::Pong { serial: 1 }),
            true,
        ),
        (
            ObjectId::SESSION,
            Message::Event(Event::Welcome {
                epoch: Epoch::new(1),
                formats: FormatSet::ALL,
                output_width: 800,
                output_height: 480,
                session_version: 1,
                interfaces: ifaces,
            }),
            false,
        ),
        (
            ObjectId::SESSION,
            Message::Event(Event::Reply {
                status: ReplyStatus::Ok,
                detail: 0,
            }),
            false,
        ),
        (
            ObjectId::SESSION,
            Message::Event(Event::Ping { serial: 2 }),
            false,
        ),
        (
            ObjectId::SESSION,
            Message::Event(Event::Violation {
                reason: ViolationReason::OutOfRange,
                opcode: 0,
                object: 1,
            }),
            false,
        ),
        (buf_id, Message::Request(Request::BufferDestroy), true),
        (
            buf_id,
            Message::Event(Event::BufferReleased { commit_seq: 1 }),
            false,
        ),
        (
            surf,
            Message::Request(Request::SurfaceCommit {
                seq: 1,
                buffer: buf_id,
                damage,
            }),
            true,
        ),
        (surf, Message::Request(Request::SurfaceDestroy), true),
        (
            view,
            Message::Event(Event::AppViewConfigure {
                width: 800,
                height: 480,
            }),
            false,
        ),
        (view, Message::Request(Request::AppViewDestroy), true),
        (
            seat,
            Message::Request(Request::SeatGetKeyboard {
                queued_before: 0,
                new_id: id10,
                version: 1,
            }),
            true,
        ),
        (seat, Message::Request(Request::SeatDestroy), true),
        (
            kb,
            Message::Event(Event::KeyboardEnter {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            }),
            false,
        ),
        (
            kb,
            Message::Event(Event::KeyboardLeave {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
            }),
            false,
        ),
        (
            kb,
            Message::Event(Event::KeyboardKey {
                surface: surf,
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x04),
                    meaning: KeyMeaning::Char('x'),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(10),
                    synthetic: false,
                },
            }),
            false,
        ),
        (kb, Message::Event(Event::KeyboardOverflow), false),
        (kb, Message::Request(Request::KeyboardDestroy), true),
    ];

    let mut out = [([0u8; MAX_FRAME], 0usize, false); 23];
    for (idx, (obj, msg, is_req)) in messages.iter().enumerate() {
        let len = encode_message(*obj, msg, &mut out[idx].0).unwrap();
        out[idx].1 = len;
        out[idx].2 = *is_req;
    }
    out
}

const fn assert_copy<T: Copy>() {}

// Static `Copy` + `#![no_std]` zero-`alloc` decode path verification is used instead of a
// `#[global_allocator]` counter because the workspace enforces `unsafe_code = "forbid"`,
// which disallows `unsafe impl GlobalAlloc`.
#[test]
fn decoded_types_and_state_are_stack_only_copy_with_zero_alloc_contract() {
    assert_eq!(DECODE_MAX_HEAP_ALLOC, 0);
    assert_copy::<Request>();
    assert_copy::<Event>();
    assert_copy::<ShellRequest>();
    assert_copy::<ShellEvent>();
    assert_copy::<ReservedRequest>();
    assert_copy::<ReservedEvent>();
    assert_copy::<ClipboardTypeTag>();
    assert_copy::<ClipboardTypeList>();
    assert_copy::<ClipboardPayload>();
    assert_copy::<TextInputText>();
    assert_copy::<SeatCapabilities>();
    assert_copy::<OutputTransform>();
    assert_copy::<PointerAxis>();
    assert_copy::<Message>();
    assert_copy::<DecodedRequest>();
    assert_copy::<DecodedEvent>();
    assert_copy::<ObjectTable>();
    assert_copy::<SessionNegotiator>();
}

#[test]
fn deterministic_fuzz_10000_random_bytes_never_panics() {
    let table = full_table();
    let v2_table = v2_fuzz_table();
    let v2_live_ids: [u32; 13] = [1, 2, 3, 4, 5, 6, 12, 13, 14, 15, 16, 20, 21];
    let mut rng = Xorshift64::new(0x4B4F_534D_4F5F_3031);
    let mut buf = [0u8; MAX_FRAME + 32];
    let mut v2_buf = vec![0u8; MAX_FRAME_V2 + 32];

    for case in 0..FUZZ_RANDOM_BYTES {
        let mut len = rng.next_usize(buf.len() + 1);
        rng.fill_bytes(&mut buf[..len]);
        // Patch a subset of cases with a structurally valid header (live object, small opcode,
        // matching 4-byte-aligned length) so body decoders are exercised end-to-end.
        if case % 4 == 0 && len >= HEADER_LEN {
            len = (len & !3).min(MAX_FRAME);
            let live_id = ((case / 4) % 6 + 1) as u32;
            let small_op = ((case / 4) % 12) as u16;
            buf[0..4].copy_from_slice(&live_id.to_le_bytes());
            buf[4..6].copy_from_slice(&small_op.to_le_bytes());
            buf[6..8].copy_from_slice(&(len as u16).to_le_bytes());
        }
        let input = &buf[..len];

        let _ = decode_request(input, &table);
        let _ = decode_event(input, &table);
        let iface = InterfaceId::ALL_V0[case % InterfaceId::ALL_V0.len()];
        let ver = if case % 3 == 0 { 2 } else { 1 };
        let dir = if case % 2 == 0 {
            Direction::Request
        } else {
            Direction::Event
        };
        let _ = decode_with_interface(input, iface, ver, dir);

        // Exercise Session v2 frames spanning 513..=MAX_FRAME_V2+32 bytes against v2_fuzz_table.
        if case % 5 == 0 {
            let span = v2_buf.len() - MAX_FRAME;
            let mut v2_len = MAX_FRAME + 1 + rng.next_usize(span);
            rng.fill_bytes(&mut v2_buf[..v2_len]);
            if case % 10 == 0 {
                v2_len = (v2_len & !3).min(MAX_FRAME_V2);
                let live_id = v2_live_ids[(case / 10) % v2_live_ids.len()];
                let small_op = ((case / 10) % 12) as u16;
                v2_buf[0..4].copy_from_slice(&live_id.to_le_bytes());
                v2_buf[4..6].copy_from_slice(&small_op.to_le_bytes());
                v2_buf[6..8].copy_from_slice(&(v2_len as u16).to_le_bytes());
            }
            let v2_input = &v2_buf[..v2_len];
            let _ = decode_request(v2_input, &v2_table);
            let _ = decode_event(v2_input, &v2_table);
            let _ = decode_with_interface_and_limit(v2_input, iface, ver, dir, MAX_FRAME_V2);
        }
    }
}

#[test]
fn deterministic_fuzz_1000_mutated_valid_frames_never_panics() {
    let table = full_table();
    let frames = sample_frames();
    let mut rng = Xorshift64::new(0x5052_4F54_4F5F_3032);
    let mut buf = [0u8; MAX_FRAME + 16];

    for case in 0..FUZZ_MUTATED_FRAMES {
        let (base, base_len, is_req) = &frames[case % frames.len()];
        let mut len = *base_len;
        buf[..len].copy_from_slice(&base[..len]);

        match rng.next_usize(5) {
            0 => {
                // Single or multi-byte random flip
                let flips = 1 + rng.next_usize(4);
                for _ in 0..flips {
                    let pos = rng.next_usize(len);
                    buf[pos] ^= (rng.next_u64() as u8).max(1);
                }
            }
            1 => {
                // Truncate frame
                len = rng.next_usize(len);
            }
            2 => {
                // Extend trailing bytes
                let extra = 1 + rng.next_usize(16);
                rng.fill_bytes(&mut buf[len..len + extra]);
                len += extra;
            }
            3 => {
                // Mutate header length or opcode
                let pos = 4 + rng.next_usize(4);
                buf[pos] = rng.next_u64() as u8;
            }
            _ => {
                // Mutate body word (segment counts / narrow high bits / padding)
                if len > 8 {
                    let pos = 8 + rng.next_usize(len - 8);
                    buf[pos] = rng.next_u64() as u8;
                }
            }
        }

        let input = &buf[..len];
        if *is_req {
            if let Ok(decoded) = decode_request(input, &table) {
                let mut reencoded = [0u8; MAX_FRAME];
                let relen = encode_message(
                    decoded.object,
                    &Message::Request(decoded.request),
                    &mut reencoded,
                )
                .unwrap();
                assert_eq!(&reencoded[..relen], input);
            }
        } else if let Ok(decoded) = decode_event(input, &table) {
            let mut reencoded = [0u8; MAX_FRAME];
            let relen = encode_message(
                decoded.object,
                &Message::Event(decoded.event),
                &mut reencoded,
            )
            .unwrap();
            assert_eq!(&reencoded[..relen], input);
        }
    }
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn shell_extension_table() -> ObjectTable {
    let mut table = full_table();
    table
        .insert_client(ObjectId::new(7).unwrap(), InterfaceId::ShellManager, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(8).unwrap(), InterfaceId::ShellSurface, 1)
        .unwrap();
    table
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn shell_extension_sample_frames() -> [([u8; MAX_FRAME], usize, bool); 11] {
    let id10 = ObjectId::new(10).unwrap();
    let surf = ObjectId::new(3).unwrap();
    let mgr = ObjectId::new(7).unwrap();
    let shell_surf = ObjectId::new(8).unwrap();

    let messages: [(ObjectId, Message, bool); 11] = [
        (
            mgr,
            Message::Request(Request::Shell(ShellRequest::CreateShellSurface {
                queued_before: 0,
                new_id: id10,
                version: 1,
                surface: surf,
                role: ShellSurfaceRole::StatusBar,
            })),
            true,
        ),
        (
            mgr,
            Message::Request(Request::Shell(ShellRequest::ActivateView {
                queued_before: 1,
                view_id: 2,
            })),
            true,
        ),
        (
            mgr,
            Message::Request(Request::Shell(ShellRequest::RequestStop {
                queued_before: 2,
                session_id: 3,
                scope: ShellStopScope::FocusedJobs,
            })),
            true,
        ),
        (
            mgr,
            Message::Request(Request::Shell(ShellRequest::DestroyManager)),
            true,
        ),
        (
            shell_surf,
            Message::Request(Request::Shell(ShellRequest::SetPlacement {
                queued_before: 3,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
            })),
            true,
        ),
        (
            shell_surf,
            Message::Request(Request::Shell(ShellRequest::DestroySurface)),
            true,
        ),
        (
            mgr,
            Message::Event(Event::Shell(ShellEvent::ViewAppeared {
                view_id: 2,
                session_id: 1,
                role: ShellViewRole::Application,
            })),
            false,
        ),
        (
            mgr,
            Message::Event(Event::Shell(ShellEvent::ViewDisappeared {
                view_id: 2,
                session_id: 1,
            })),
            false,
        ),
        (
            mgr,
            Message::Event(Event::Shell(ShellEvent::ActiveViewChanged {
                view_id: 2,
                session_id: 1,
                focus_gen: 5,
            })),
            false,
        ),
        (
            mgr,
            Message::Event(Event::Shell(ShellEvent::StopReported {
                stop_id: 9,
                outcome: ShellStopOutcome::Accepted,
            })),
            false,
        ),
        (
            shell_surf,
            Message::Event(Event::Shell(ShellEvent::Configure {
                width: 800,
                height: 24,
            })),
            false,
        ),
    ];

    let mut out = [([0u8; MAX_FRAME], 0usize, false); 11];
    for (idx, (obj, msg, is_req)) in messages.iter().enumerate() {
        let len = encode_message(*obj, msg, &mut out[idx].0).unwrap();
        out[idx].1 = len;
        out[idx].2 = *is_req;
    }
    out
}

#[test]
fn fuzz_mutated_shell_extension_frames_zero_alloc() {
    assert_eq!(DECODE_MAX_HEAP_ALLOC, 0);
    let table = shell_extension_table();
    let frames = shell_extension_sample_frames();
    let mut rng = Xorshift64::new(0x5348_454C_4C5F_3031);
    let mut buf = [0u8; MAX_FRAME + 16];

    for case in 0..FUZZ_MUTATED_FRAMES {
        let (base, base_len, is_req) = &frames[case % frames.len()];
        let mut len = *base_len;
        buf[..len].copy_from_slice(&base[..len]);

        match rng.next_usize(5) {
            0 => {
                let flips = 1 + rng.next_usize(4);
                for _ in 0..flips {
                    let pos = rng.next_usize(len);
                    buf[pos] ^= (rng.next_u64() as u8).max(1);
                }
            }
            1 => {
                len = rng.next_usize(len);
            }
            2 => {
                let extra = 1 + rng.next_usize(16);
                rng.fill_bytes(&mut buf[len..len + extra]);
                len += extra;
            }
            3 => {
                let pos = 4 + rng.next_usize(4);
                buf[pos] = rng.next_u64() as u8;
            }
            _ => {
                if len > 8 {
                    let pos = 8 + rng.next_usize(len - 8);
                    buf[pos] = rng.next_u64() as u8;
                }
            }
        }

        let input = &buf[..len];
        if *is_req {
            if let Ok(decoded) = decode_request(input, &table) {
                let mut reencoded = [0u8; MAX_FRAME];
                let relen = encode_message(
                    decoded.object,
                    &Message::Request(decoded.request),
                    &mut reencoded,
                )
                .unwrap();
                assert_eq!(&reencoded[..relen], input);
            }
        } else if let Ok(decoded) = decode_event(input, &table) {
            let mut reencoded = [0u8; MAX_FRAME];
            let relen = encode_message(
                decoded.object,
                &Message::Event(decoded.event),
                &mut reencoded,
            )
            .unwrap();
            assert_eq!(&reencoded[..relen], input);
        }

        let iface = InterfaceId::SHELL_EXTENSION_ALL[case % InterfaceId::SHELL_EXTENSION_ALL.len()];
        let dir = if case % 2 == 0 {
            kosmo_proto::Direction::Request
        } else {
            kosmo_proto::Direction::Event
        };
        if let Ok((obj, msg)) = decode_with_interface(input, iface, 1, dir) {
            let mut reencoded = [0u8; MAX_FRAME];
            let relen = encode_message(obj, &msg, &mut reencoded).unwrap();
            assert_eq!(&reencoded[..relen], input);
        }
    }
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn v2_fuzz_table() -> ObjectTable {
    let mut table = ObjectTable::with_session(2).unwrap();
    table
        .insert_client(ObjectId::new(2).unwrap(), InterfaceId::Buffer, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(3).unwrap(), InterfaceId::Surface, 2)
        .unwrap();
    table
        .insert_client(ObjectId::new(4).unwrap(), InterfaceId::AppView, 2)
        .unwrap();
    table
        .insert_client(ObjectId::new(5).unwrap(), InterfaceId::Seat, 2)
        .unwrap();
    table
        .insert_client(ObjectId::new(6).unwrap(), InterfaceId::Keyboard, 2)
        .unwrap();
    table
        .insert_client(ObjectId::new(12).unwrap(), InterfaceId::Popup, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(13).unwrap(), InterfaceId::Clipboard, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(14).unwrap(), InterfaceId::Output, 1)
        .unwrap();
    table
        .insert_client(ObjectId::new(15).unwrap(), InterfaceId::FrameCredit, 1)
        .unwrap();
    table
        .insert_client(
            ObjectId::new(16).unwrap(),
            InterfaceId::PresentationFeedback,
            1,
        )
        .unwrap();
    table
        .insert_client(ObjectId::new(20).unwrap(), InterfaceId::ShellManager, 2)
        .unwrap();
    table
        .insert_client(ObjectId::new(21).unwrap(), InterfaceId::ShellSurface, 2)
        .unwrap();
    table
}

struct V2Seed {
    bytes: Vec<u8>,
    interface: InterfaceId,
    version: u32,
    direction: Direction,
}

#[allow(clippy::unwrap_used, reason = "integration test fixture setup")]
fn v2_68_seed_frames() -> Vec<V2Seed> {
    let oid = |raw: u32| ObjectId::new(raw).unwrap();
    let tag = |s: &str| ClipboardTypeTag::from_str_checked(s).unwrap();
    let txt = |s: &str| TextInputText::from_str_checked(s).unwrap();

    let mut damage = DamageRectList::new();
    damage.push(RawDamageRect::new(0, 0, 16, 16)).unwrap();

    let mut full_mimes = ClipboardTypeList::new();
    for i in 0..MAX_CLIPBOARD_TYPES {
        let mut s = format!("application/x-kosmo-seed-{i}-");
        while s.len() < MAX_CLIPBOARD_TYPE_LEN {
            s.push('a');
        }
        full_mimes.push(tag(&s)).unwrap();
    }
    let full_clip_payload = ClipboardPayload::from_slice(&[0x5Au8; MAX_CLIPBOARD_BYTES]).unwrap();

    let items: Vec<(InterfaceId, u32, ObjectId, Message)> = vec![
        // Session v2 (3)
        (
            InterfaceId::Session,
            2,
            ObjectId::SESSION,
            Message::Request(Request::CreatePopup {
                queued_before: 0,
                new_id: oid(30),
                version: 1,
                surface: oid(3),
                parent: oid(3),
                anchor_x: 0,
                anchor_y: 0,
                anchor_width: 10,
                anchor_height: 10,
                width: 80,
                height: 60,
            }),
        ),
        (
            InterfaceId::Session,
            2,
            ObjectId::SESSION,
            Message::Request(Request::CreateDialog {
                queued_before: 0,
                new_id: oid(31),
                version: 2,
                surface: oid(3),
                parent: 4,
                modal: true,
            }),
        ),
        (
            InterfaceId::Session,
            2,
            ObjectId::SESSION,
            Message::Event(Event::SessionLost {
                epoch: Epoch::new(2),
            }),
        ),
        // Popup v1 (4)
        (
            InterfaceId::Popup,
            1,
            oid(12),
            Message::Request(Request::PopupReposition {
                queued_before: 1,
                anchor_x: 4,
                anchor_y: 4,
                anchor_width: 20,
                anchor_height: 20,
                width: 100,
                height: 80,
            }),
        ),
        (
            InterfaceId::Popup,
            1,
            oid(12),
            Message::Request(Request::PopupDestroy),
        ),
        (
            InterfaceId::Popup,
            1,
            oid(12),
            Message::Event(Event::PopupConfigure {
                x: 8,
                y: 8,
                width: 100,
                height: 80,
            }),
        ),
        (
            InterfaceId::Popup,
            1,
            oid(12),
            Message::Event(Event::PopupDismissed),
        ),
        // Clipboard v1 (6) — full-capacity frames exercise 513..=8192 B mutation paths.
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Request(Request::ClipboardSetSnapshot {
                queued_before: 1,
                focus_surface: oid(3),
                input_serial: 9,
                types: full_mimes,
                payload: full_clip_payload,
            }),
        ),
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Request(Request::ClipboardReadSnapshot {
                queued_before: 1,
                focus_surface: oid(3),
                input_serial: 9,
                expected_version: 1,
                wanted_type: full_mimes.as_slice()[0],
            }),
        ),
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Request(Request::ClipboardClear { queued_before: 1 }),
        ),
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Request(Request::ClipboardDestroy),
        ),
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Event(Event::ClipboardOfferAvailable {
                version: 1,
                types: full_mimes,
            }),
        ),
        (
            InterfaceId::Clipboard,
            1,
            oid(13),
            Message::Event(Event::ClipboardSnapshotData {
                version: 1,
                type_tag: full_mimes.as_slice()[0],
                payload: full_clip_payload,
            }),
        ),
        // Output v1 (5)
        (
            InterfaceId::Output,
            1,
            oid(14),
            Message::Request(Request::OutputDestroy),
        ),
        (
            InterfaceId::Output,
            1,
            oid(14),
            Message::Event(Event::OutputGeometry {
                output_id: 1,
                x: 0,
                y: 0,
                logical_width: 800,
                logical_height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            }),
        ),
        (
            InterfaceId::Output,
            1,
            oid(14),
            Message::Event(Event::OutputModeChanged {
                output_id: 1,
                logical_width: 800,
                logical_height: 480,
                refresh_millihz: 60_000,
            }),
        ),
        (
            InterfaceId::Output,
            1,
            oid(14),
            Message::Event(Event::OutputRemoved { output_id: 1 }),
        ),
        (
            InterfaceId::Output,
            1,
            oid(14),
            Message::Event(Event::OutputDone { output_id: 1 }),
        ),
        // Surface v2 (3) + FrameCredit (2) + PresentationFeedback (3)
        (
            InterfaceId::Surface,
            2,
            oid(3),
            Message::Request(Request::SurfaceCommitV2 {
                seq: 1,
                buffer: oid(2),
                damage,
                trace: 42,
            }),
        ),
        (
            InterfaceId::Surface,
            2,
            oid(3),
            Message::Request(Request::SurfaceRequestFrame {
                queued_before: 1,
                new_id: oid(32),
                version: 1,
            }),
        ),
        (
            InterfaceId::Surface,
            2,
            oid(3),
            Message::Request(Request::SurfaceRequestFeedback {
                queued_before: 1,
                new_id: oid(33),
                version: 1,
                commit_seq: 1,
            }),
        ),
        (
            InterfaceId::FrameCredit,
            1,
            oid(15),
            Message::Request(Request::FrameCreditDestroy),
        ),
        (
            InterfaceId::FrameCredit,
            1,
            oid(15),
            Message::Event(Event::FrameCredit {
                target_time: 16_000_000,
                interval_ns: 16_000_000,
            }),
        ),
        (
            InterfaceId::PresentationFeedback,
            1,
            oid(16),
            Message::Request(Request::PresentationFeedbackDestroy),
        ),
        (
            InterfaceId::PresentationFeedback,
            1,
            oid(16),
            Message::Event(Event::PresentationPresented {
                commit_seq: 1,
                time: 20_000_000,
                trace: 42,
            }),
        ),
        (
            InterfaceId::PresentationFeedback,
            1,
            oid(16),
            Message::Event(Event::PresentationDiscarded {
                commit_seq: 2,
                trace: 43,
            }),
        ),
        // AppView v2 (2) + Seat v2 (1) + Keyboard v2 (1)
        (
            InterfaceId::AppView,
            2,
            oid(4),
            Message::Request(Request::AppViewAckConfigure { serial: 7 }),
        ),
        (
            InterfaceId::AppView,
            2,
            oid(4),
            Message::Event(Event::AppViewConfigureV2 {
                width: 800,
                height: 480,
                serial: 7,
            }),
        ),
        (
            InterfaceId::Seat,
            2,
            oid(5),
            Message::Event(Event::SeatCapabilities {
                caps: SeatCapabilities::KEYBOARD,
            }),
        ),
        (
            InterfaceId::Keyboard,
            2,
            oid(6),
            Message::Event(Event::KeyboardKeyV2 {
                surface: oid(3),
                epoch: Epoch::new(1),
                focus_gen: FocusGen::new(1),
                event: KeyEvent {
                    usage: HidUsage::new(0x07, 0x52),
                    meaning: KeyMeaning::Named(NamedKey::UP),
                    mods: ModSet::EMPTY,
                    action: KeyAction::Press,
                    time: MonoTime::from_nanos(10),
                    synthetic: false,
                },
                trace: 99,
            }),
        ),
        // Shell v2 (10)
        (
            InterfaceId::ShellSurface,
            2,
            oid(21),
            Message::Request(Request::Shell(ShellRequest::SetVisible {
                queued_before: 1,
                visible: true,
            })),
        ),
        (
            InterfaceId::ShellSurface,
            2,
            oid(21),
            Message::Request(Request::Shell(ShellRequest::SetLayer {
                queued_before: 1,
                layer: ShellLayer::Shell,
            })),
        ),
        (
            InterfaceId::ShellSurface,
            2,
            oid(21),
            Message::Request(Request::Shell(ShellRequest::SetPlacementV2 {
                queued_before: 1,
                layer: ShellLayer::Shell,
                x: 0,
                y: 0,
                width: 800,
                height: 24,
                output_id: 1,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Request(Request::Shell(ShellRequest::FocusView {
                queued_before: 1,
                view_id: 2,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Request(Request::Shell(ShellRequest::AddLogicalOutput {
                queued_before: 1,
                x: 0,
                y: 0,
                width: 800,
                height: 480,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Request(Request::Shell(ShellRequest::RemoveLogicalOutput {
                queued_before: 1,
                output_id: 1,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Event(Event::Shell(ShellEvent::ViewReady {
                view_id: 1,
                session_id: 2,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Event(Event::Shell(ShellEvent::ViewUnresponsive {
                view_id: 1,
                session_id: 2,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Event(Event::Shell(ShellEvent::ViewRecovered {
                view_id: 1,
                session_id: 2,
            })),
        ),
        (
            InterfaceId::ShellManager,
            2,
            oid(20),
            Message::Event(Event::Shell(ShellEvent::AppDialogRequested {
                view_id: 3,
                session_id: 2,
                parent_view_id: 1,
                modal: true,
            })),
        ),
        // Reserved 7..=11 skeletons (28)
        (
            InterfaceId::EmbeddedView,
            1,
            oid(7),
            Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewAttachSlot {
                queued_before: 0,
                slot_token: 1,
                surface: oid(3),
            })),
        ),
        (
            InterfaceId::EmbeddedView,
            1,
            oid(7),
            Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewSetBounds {
                x: 0,
                y: 0,
                width: 100,
                height: 50,
            })),
        ),
        (
            InterfaceId::EmbeddedView,
            1,
            oid(7),
            Message::Request(Request::Reserved(ReservedRequest::EmbeddedViewDestroy)),
        ),
        (
            InterfaceId::EmbeddedView,
            1,
            oid(7),
            Message::Event(Event::Reserved(ReservedEvent::EmbeddedViewSlotRevoked {
                slot_token: 1,
            })),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Request(Request::Reserved(ReservedRequest::PointerDestroy)),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Event(Event::Reserved(ReservedEvent::PointerEnter {
                surface: oid(3),
                epoch: Epoch::new(1),
                serial: 1,
                x_fixed: 10,
                y_fixed: 20,
            })),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Event(Event::Reserved(ReservedEvent::PointerLeave {
                surface: oid(3),
                epoch: Epoch::new(1),
                serial: 2,
            })),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Event(Event::Reserved(ReservedEvent::PointerMotion {
                time: 5,
                x_fixed: 12,
                y_fixed: 24,
            })),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Event(Event::Reserved(ReservedEvent::PointerButton {
                time: 6,
                button: 1,
                pressed: true,
            })),
        ),
        (
            InterfaceId::Pointer,
            1,
            oid(8),
            Message::Event(Event::Reserved(ReservedEvent::PointerAxis {
                time: 7,
                axis: PointerAxis::Vertical,
                value_fixed: 64,
            })),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Request(Request::Reserved(ReservedRequest::TouchDestroy)),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Event(Event::Reserved(ReservedEvent::TouchDown {
                surface: oid(3),
                epoch: Epoch::new(1),
                time: 8,
                touch_id: 1,
                x_fixed: 10,
                y_fixed: 20,
            })),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Event(Event::Reserved(ReservedEvent::TouchUp {
                time: 9,
                touch_id: 1,
            })),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Event(Event::Reserved(ReservedEvent::TouchMotion {
                time: 10,
                touch_id: 1,
                x_fixed: 11,
                y_fixed: 21,
            })),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Event(Event::Reserved(ReservedEvent::TouchFrame)),
        ),
        (
            InterfaceId::Touch,
            1,
            oid(9),
            Message::Event(Event::Reserved(ReservedEvent::TouchCancel)),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Request(Request::Reserved(ReservedRequest::TextInputEnable {
                surface: oid(3),
            })),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Request(Request::Reserved(ReservedRequest::TextInputDisable)),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Request(Request::Reserved(
                ReservedRequest::TextInputSetSurroundingText {
                    text: txt("abc"),
                    cursor: 1,
                    anchor: 0,
                },
            )),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Request(Request::Reserved(ReservedRequest::TextInputCommitState {
                serial: 1,
            })),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Request(Request::Reserved(ReservedRequest::TextInputDestroy)),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Event(Event::Reserved(ReservedEvent::TextInputPreedit {
                text: txt("hi"),
                cursor_begin: 0,
                cursor_end: 2,
            })),
        ),
        (
            InterfaceId::TextInput,
            1,
            oid(10),
            Message::Event(Event::Reserved(ReservedEvent::TextInputCommitString {
                text: txt("ok"),
            })),
        ),
        (
            InterfaceId::ImeSession,
            1,
            oid(11),
            Message::Request(Request::Reserved(ReservedRequest::ImeSessionActivate {
                queued_before: 0,
                surface: oid(3),
            })),
        ),
        (
            InterfaceId::ImeSession,
            1,
            oid(11),
            Message::Request(Request::Reserved(ReservedRequest::ImeSessionCommit {
                text: txt("ime"),
            })),
        ),
        (
            InterfaceId::ImeSession,
            1,
            oid(11),
            Message::Request(Request::Reserved(ReservedRequest::ImeSessionPreedit {
                text: txt("pre"),
                cursor_begin: 0,
                cursor_end: 3,
            })),
        ),
        (
            InterfaceId::ImeSession,
            1,
            oid(11),
            Message::Request(Request::Reserved(ReservedRequest::ImeSessionDeactivate)),
        ),
        (
            InterfaceId::ImeSession,
            1,
            oid(11),
            Message::Request(Request::Reserved(ReservedRequest::ImeSessionDestroy)),
        ),
    ];

    assert_eq!(items.len(), 68);
    let mut scratch = vec![0u8; MAX_FRAME_V2];
    let seeds: Vec<V2Seed> = items
        .into_iter()
        .map(|(interface, version, obj, msg)| {
            let len = encode_message(obj, &msg, &mut scratch).unwrap();
            V2Seed {
                bytes: scratch[..len].to_vec(),
                interface,
                version,
                direction: msg.direction(),
            }
        })
        .collect();
    // Clipboard full-capacity seeds: SetSnapshot (4676 B), OfferAvailable (564 B), SnapshotData (4184 B).
    assert_eq!(seeds[7].bytes.len(), 4_676);
    assert_eq!(seeds[11].bytes.len(), 564);
    assert_eq!(seeds[12].bytes.len(), 4_184);
    seeds
}

#[test]
fn fuzz_mutated_02_frames_zero_alloc() {
    assert_eq!(DECODE_MAX_HEAP_ALLOC, 0);
    assert_eq!(FUZZ_RANDOM_BYTES, 10_000);
    assert_eq!(FUZZ_MUTATED_FRAMES, 1_000);

    let table = v2_fuzz_table();
    let seeds = v2_68_seed_frames();
    assert_eq!(seeds.len(), 68);

    let mut rng = Xorshift64::new(0x5632_5F46_555A_5A30);
    let mut buf = vec![0u8; MAX_FRAME_V2 + 32];
    let mut reencoded = vec![0u8; MAX_FRAME_V2];

    for case in 0..FUZZ_MUTATED_FRAMES {
        let seed = &seeds[case % seeds.len()];
        let mut len = seed.bytes.len();
        buf[..len].copy_from_slice(&seed.bytes);

        match rng.next_usize(5) {
            0 => {
                let flips = 1 + rng.next_usize(4);
                for _ in 0..flips {
                    let pos = rng.next_usize(len);
                    buf[pos] ^= (rng.next_u64() as u8).max(1);
                }
            }
            1 => {
                len = rng.next_usize(len);
            }
            2 => {
                let extra = 1 + rng.next_usize(16);
                rng.fill_bytes(&mut buf[len..len + extra]);
                len += extra;
            }
            3 => {
                let pos = 4 + rng.next_usize(4);
                buf[pos] = rng.next_u64() as u8;
            }
            _ => {
                if len > 8 {
                    let pos = 8 + rng.next_usize(len - 8);
                    buf[pos] = rng.next_u64() as u8;
                }
            }
        }

        let input = &buf[..len];
        if !seed.interface.is_reserved() {
            match seed.direction {
                Direction::Request => {
                    if let Ok(decoded) = decode_request(input, &table) {
                        let relen = encode_message(
                            decoded.object,
                            &Message::Request(decoded.request),
                            &mut reencoded,
                        )
                        .unwrap();
                        assert_eq!(&reencoded[..relen], input);
                    }
                }
                Direction::Event => {
                    if let Ok(decoded) = decode_event(input, &table) {
                        let relen = encode_message(
                            decoded.object,
                            &Message::Event(decoded.event),
                            &mut reencoded,
                        )
                        .unwrap();
                        assert_eq!(&reencoded[..relen], input);
                    }
                }
            }
        }

        if let Ok((obj, msg)) =
            decode_with_interface(input, seed.interface, seed.version, seed.direction)
        {
            let relen = encode_message(obj, &msg, &mut reencoded).unwrap();
            assert_eq!(&reencoded[..relen], input);
        }
    }
}
