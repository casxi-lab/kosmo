//! Deterministic fixed-seed fuzz tests and static zero-allocation verification.

use kosmo_proto::{
    DECODE_MAX_HEAP_ALLOC, DamageRectList, DecodedEvent, DecodedRequest, Event,
    FUZZ_MUTATED_FRAMES, FUZZ_RANDOM_BYTES, FormatSet, InterfaceId, InterfaceList, InterfaceOffer,
    MAX_FRAME, Message, ObjectId, ObjectTable, RawDamageRect, ReplyStatus, Request,
    SessionNegotiator, ShellEvent, ShellLayer, ShellRequest, ShellStopOutcome, ShellStopScope,
    ShellSurfaceRole, ShellViewRole, ViolationReason, decode_event, decode_request,
    decode_with_interface, encode_message,
};
use kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, PixelFormat,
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
    assert_copy::<Message>();
    assert_copy::<DecodedRequest>();
    assert_copy::<DecodedEvent>();
    assert_copy::<ObjectTable>();
    assert_copy::<SessionNegotiator>();
}

#[test]
fn deterministic_fuzz_10000_random_bytes_never_panics() {
    let table = full_table();
    let mut rng = Xorshift64::new(0x4B4F_534D_4F5F_3031);
    let mut buf = [0u8; MAX_FRAME + 32];

    for case in 0..FUZZ_RANDOM_BYTES {
        let len = rng.next_usize(buf.len() + 1);
        rng.fill_bytes(&mut buf[..len]);
        // Seed a subset of cases with live header object IDs (1..=6) so decode_request
        // and decode_event also exercise body decoding end-to-end.
        if case % 4 == 0 && len >= 4 {
            let live_id = ((case / 4) % 6 + 1) as u32;
            buf[0..4].copy_from_slice(&live_id.to_le_bytes());
        }
        let input = &buf[..len];

        let _ = decode_request(input, &table);
        let _ = decode_event(input, &table);
        let iface = InterfaceId::ALL[case % InterfaceId::ALL.len()];
        let dir = if case % 2 == 0 {
            kosmo_proto::Direction::Request
        } else {
            kosmo_proto::Direction::Event
        };
        let _ = decode_with_interface(input, iface, 1, dir);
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
