//! D4 headless server determinism, non-blocking slow-reader isolation, and
//! flooding fairness tests (`HD01`, `NB01`, `FL01`).

use kosmo_compositor::SLICE_PX;
use kosmo_proto::{
    C_E, C_R, DamageRectList, Direction, Event, InterfaceId, MAX_FRAME, Message, ObjectId,
    PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request, SessionQuotas, SessionRole,
    decode_with_interface, encode_message,
};
use kosmo_server::{
    ConnId, DEFAULT_LONG_PRESS_THRESHOLD_NS, DEFAULT_REPEAT_DELAY_NS, DEFAULT_REPEAT_INTERVAL_NS,
    DEFAULT_STOP_KEY, KeyEntry, Keymap, LayerMask, OutputId, PeerId, PolicyTable, REQ_PER_ROUND,
    ServerHost as _, ServerLoopConfig, TimingKind, TransportError,
};
use kosmo_server_headless::{
    DisplayDeviceConfig, FullscreenPolicy, HeadlessDisplayDevice, HeadlessInputDevice,
    HeadlessServerHost, HeadlessSessionTransport, HeadlessStopPort, OUTBOUND_EVENT_CAPACITY,
    PixelDigest, ServerRunner,
};
use kosmo_types::{
    HidUsage, InputRecord, KeyAction, KeyMeaning, KeyState, MonoTime, PixelFormat, RecordBody,
};

#[allow(clippy::unwrap_used, reason = "test helper encoding valid Request")]
fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper constructing non-zero ObjectId"
)]
fn oid(raw: u32) -> ObjectId {
    ObjectId::new(raw).unwrap()
}

#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helper decoding Event"
)]
fn decode_evt(bytes: &[u8], iface: InterfaceId) -> Event {
    let (_, msg) = decode_with_interface(bytes, iface, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(ev) => ev,
        other => panic!("expected Event, got {other:?}"),
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test setup helper establishing session and buffers"
)]
fn setup_session_with_two_buffers(
    runner: &mut ServerRunner<FullscreenPolicy>,
    peer: PeerId,
    width: u32,
    height: u32,
    pixels_a: &[u8],
    pixels_b: &[u8],
) -> ConnId {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    let stride = width * 4;
    for (frame, mem) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Seat.number(),
                    new_id: oid(2),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                oid(2),
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(4),
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(6),
                    version: 1,
                    width,
                    height,
                    stride,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(pixels_a),
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(7),
                    version: 1,
                    width,
                    height,
                    stride,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(pixels_b),
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &frame, mem)
            .unwrap();
    }
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    conn
}

fn fill_xrgb(width: u32, height: u32, b: u8, g: u8, r: u8) -> Vec<u8> {
    [b, g, r, 0xFF].repeat((width * height) as usize)
}

#[allow(clippy::unwrap_used, reason = "deterministic test script helper")]
fn run_hd01_script() -> Vec<PixelDigest> {
    let w = 64_u32;
    let h = 48_u32;
    let long_press_usage = HidUsage::new(0x07, 0x3D); // F4 custom long-press key
    let repeat_usage = HidUsage::new(0x07, 0x04); // 'a' repeatable

    let mut entries = kosmo_server::host_us_keymap().entries().to_vec();
    for pc_shift in [false, true] {
        entries.push(KeyEntry {
            usage: long_press_usage,
            layers: LayerMask::EMPTY,
            pc_shift,
            meaning: Some(KeyMeaning::Named(kosmo_types::NamedKey::EXECUTE)),
            timing: TimingKind::LongPress,
        });
    }
    let keymap = Keymap::new(vec![], entries, true).unwrap();

    let cfg = ServerLoopConfig {
        keymap,
        ..ServerLoopConfig::default()
    };
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let host =
        HeadlessServerHost::with_display_config(DisplayDeviceConfig::new(w, h), DEFAULT_STOP_KEY);
    let mut runner = ServerRunner::new(cfg, pt, FullscreenPolicy::new(w, h), host).unwrap();

    let buf_blue = fill_xrgb(w, h, 0xE0, 0x40, 0x10);
    let buf_amber = fill_xrgb(w, h, 0x10, 0xA0, 0xF0);
    let buf_green = fill_xrgb(w, h, 0x20, 0xD0, 0x30);
    let conn = setup_session_with_two_buffers(&mut runner, PeerId(1), w, h, &buf_blue, &buf_amber);

    // Checkpoint 0: initial fullscreen view placement (opaque black)
    let cp0 = runner.pixel_digest(0, OutputId(0)).unwrap();

    // Commit #1 (non-black blue buffer) -> Checkpoint 1
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    })
    .unwrap();
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(6),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    runner.run_until_idle();
    let cp1 = runner.pixel_digest(0, OutputId(0)).unwrap();

    // Inject E1 press for repeatable 'a' and advance clock past repeat delay + 2 intervals
    let t0 = 10_000_000_u64;
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(t0),
            body: RecordBody::Key {
                usage: repeat_usage,
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(t0),
            body: RecordBody::PacketEnd,
        },
    );
    runner.run_until_idle();

    let after_repeats = t0 + DEFAULT_REPEAT_DELAY_NS + DEFAULT_REPEAT_INTERVAL_NS * 2 + 1_000;
    runner.advance_time(MonoTime::from_nanos(after_repeats));

    // Release 'a', then press long-press key and advance past long-press threshold
    let t_lp = after_repeats + 1_000_000;
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(t_lp),
            body: RecordBody::Key {
                usage: repeat_usage,
                state: KeyState::Release,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(t_lp),
            body: RecordBody::Key {
                usage: long_press_usage,
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(t_lp),
            body: RecordBody::PacketEnd,
        },
    );
    runner.advance_time(MonoTime::from_nanos(t_lp + DEFAULT_LONG_PRESS_THRESHOLD_NS));

    // Verify repeat and long-press events arrived before committing next visual state
    let mut actions = Vec::new();
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            actions.push(event.action);
        }
    }
    assert!(actions.contains(&KeyAction::Press));
    assert!(actions.contains(&KeyAction::Repeat));
    assert!(actions.contains(&KeyAction::Release));
    assert!(actions.contains(&KeyAction::LongPress));

    // Commit #2 (amber buffer) -> Checkpoint 2
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 2,
                    buffer: oid(7),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    runner.run_until_idle();
    let cp2 = runner.pixel_digest(0, OutputId(0)).unwrap();

    // Create buffer #3 (green) and commit partial damage -> Checkpoint 3
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(
            conn,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(8),
                    version: 1,
                    width: w,
                    height: h,
                    stride: w * 4,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(&buf_green),
        )
        .unwrap();
    let mut partial_dmg = DamageRectList::new();
    partial_dmg
        .push(RawDamageRect {
            x: 8,
            y: 8,
            width: 16,
            height: 16,
        })
        .unwrap();
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 3,
                    buffer: oid(8),
                    damage: partial_dmg,
                },
            ),
        )
        .unwrap();
    runner.run_until_idle();
    let cp3 = runner.pixel_digest(0, OutputId(0)).unwrap();

    vec![cp0, cp1, cp2, cp3]
}

#[test]
fn hd01_deterministic_pixel_digest_across_independent_runs() {
    let run_a = run_hd01_script();
    let run_b = run_hd01_script();
    assert_eq!(run_a.len(), 4);
    assert_eq!(run_a, run_b);
    for (i, (da, db)) in run_a.iter().zip(run_b.iter()).enumerate() {
        assert_eq!(da.to_string(), db.to_string(), "checkpoint {i} mismatch");
    }
    assert_ne!(run_a[0], run_a[1]);
    assert_ne!(run_a[1], run_a[2]);
    assert_ne!(run_a[2], run_a[3]);
}

#[test]
fn nb01_slow_reader_non_blocking_isolation() {
    let w = 64_u32;
    let h = 48_u32;
    let cfg = ServerLoopConfig::default();
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, None)
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let mut runner = ServerRunner::with_fullscreen(w, h, pt).unwrap();

    // Connect Client A (slow reader) and establish view + keyboard, then drain initial events
    // and step one round so the server's `events_taken` cursor is synced to 0 unconsumed events.
    let buf_a = fill_xrgb(w, h, 0x20, 0x20, 0xC0);
    let buf_a2 = fill_xrgb(w, h, 0x30, 0x30, 0xD0);
    let conn_a = setup_session_with_two_buffers(&mut runner, PeerId(1), w, h, &buf_a, &buf_a2);
    runner.step_round();

    // Client A stops reading outbound events completely!
    // Inject 33 key press+release pairs (= 66 Keyboard.Key events > C_E = 64).
    for i in 0..33_u64 {
        let t = 1_000_000 + i * 10_000;
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t),
                body: RecordBody::Key {
                    usage: HidUsage::new(0x07, 0x04),
                    state: KeyState::Press,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t + 1_000),
                body: RecordBody::Key {
                    usage: HidUsage::new(0x07, 0x04),
                    state: KeyState::Release,
                },
            },
        );
        runner.inject_record(
            0,
            InputRecord {
                time: MonoTime::from_nanos(t + 1_000),
                body: RecordBody::PacketEnd,
            },
        );
    }
    runner.run_until_idle();

    // Client A hit C_E = 64 overflow: 64 ordinary + 1 reserved KeyboardOverflow = 65,
    // bounded <= C_E + R = 98, and session remains open without blocking.
    assert!(!runner.host().transport().is_conn_closed(conn_a));
    assert_eq!(
        runner.host().transport().outbound_queued_len(conn_a),
        C_E + 1
    );
    assert!(runner.host().transport().outbound_queued_len(conn_a) <= OUTBOUND_EVENT_CAPACITY);

    // Also commit on A so reserved Buffer.Released sits in reserved slot while A stays bounded.
    let mut dmg = DamageRectList::new();
    dmg.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    })
    .unwrap();
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn_a,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(6),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    runner.run_until_idle();
    assert_eq!(
        runner.host().transport().outbound_queued_len(conn_a),
        C_E + 2
    );
    assert!(!runner.host().transport().is_conn_closed(conn_a));

    let digest_before_b = runner.pixel_digest(0, OutputId(0)).unwrap();

    // Now Client B connects normally, creates view + buffer, and commits pixels.
    let conn_b = runner.host_mut().transport_mut().connect_client(PeerId(2));
    let buf_b = fill_xrgb(w, h, 0xE0, 0xE0, 0x10);
    for (frame, mem) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Seat.number(),
                    new_id: oid(2),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                oid(2),
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(4),
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(6),
                    version: 1,
                    width: w,
                    height: h,
                    stride: w * 4,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(buf_b.as_slice()),
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn_b, &frame, mem)
            .unwrap();
    }
    runner.run_until_idle();

    // Client B received all 6 Reply frames (Welcome + 5 Reply::Ok).
    let mut b_replies = 0_usize;
    while let Some(rep) = runner.host_mut().transport_mut().client_recv_reply(conn_b) {
        b_replies += 1;
        if b_replies == 1 {
            assert!(matches!(
                decode_evt(&rep, InterfaceId::Session),
                Event::Welcome { .. }
            ));
        } else {
            assert_eq!(
                decode_evt(&rep, InterfaceId::Session),
                Event::Reply {
                    status: ReplyStatus::Ok,
                    detail: 0,
                }
            );
        }
    }
    assert_eq!(b_replies, 6);

    // Client B receives AppView.Configure and Keyboard.Enter, then Keyboard.Key on input,
    // and scanout PixelDigest updates when B commits!
    let mut b_got_configure = false;
    let mut b_got_enter = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn_b) {
        if let Ok((_, Message::Event(Event::AppViewConfigure { width, height }))) =
            decode_with_interface(&ev, InterfaceId::AppView, 1, Direction::Event)
        {
            assert_eq!((width, height), (w, h));
            b_got_configure = true;
        }
        if let Ok((_, Message::Event(Event::KeyboardEnter { .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            b_got_enter = true;
        }
    }
    assert!(b_got_configure);
    assert!(b_got_enter);

    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(5_000_000),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x05),
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(5_000_000),
            body: RecordBody::PacketEnd,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(
            conn_b,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 1,
                    buffer: oid(6),
                    damage: dmg,
                },
            ),
        )
        .unwrap();
    runner.run_until_idle();

    let mut b_got_key = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn_b) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            && event.usage == HidUsage::new(0x07, 0x05)
        {
            b_got_key = true;
        }
    }
    assert!(b_got_key);

    let digest_after_b = runner.pixel_digest(0, OutputId(0)).unwrap();
    assert_ne!(digest_before_b, digest_after_b);

    // Drain A's buffer and verify KeyboardOverflow was delivered in the reserved slot.
    let mut a_got_overflow = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn_a) {
        if let Ok((_, Message::Event(Event::KeyboardOverflow))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
        {
            a_got_overflow = true;
        }
    }
    assert!(a_got_overflow);
}

#[test]
fn fl01_flooding_fairness_p64_l1() {
    // Use 256x128 = 2 * SLICE_PX so we can also check <= 1 slice checkpoint preemption!
    let w = 256_u32;
    let h = 128_u32;
    assert_eq!(w * h, SLICE_PX * 2);

    let cfg = ServerLoopConfig::default();
    let flood_quotas = SessionQuotas {
        max_surfaces: 16,
        max_views: 16,
        max_buffers: (C_R as u32) + 8,
        max_buffer_bytes: cfg.base_config.quotas.max_buffer_bytes,
    };
    let pt = PolicyTable::new(cfg.base_config.quotas)
        .with_peer(PeerId(1), SessionRole::APPLICATION, Some(flood_quotas))
        .with_peer(PeerId(2), SessionRole::APPLICATION, None);
    let host = HeadlessServerHost::new(
        vec![HeadlessDisplayDevice::new(DisplayDeviceConfig::new(w, h))],
        vec![HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY)],
        HeadlessSessionTransport::new(),
        HeadlessStopPort::default(),
    );
    let mut runner = ServerRunner::new(cfg, pt, FullscreenPolicy::new(w, h), host).unwrap();

    let buf_a = fill_xrgb(w, h, 0x10, 0x10, 0x80);
    let buf_small = fill_xrgb(4, 4, 0x20, 0x20, 0x90);
    let buf_b1 = fill_xrgb(w, h, 0x80, 0x80, 0x10);
    let buf_b2 = fill_xrgb(w, h, 0x90, 0x90, 0x20);

    let conn_a = setup_session_with_two_buffers(&mut runner, PeerId(1), w, h, &buf_a, &buf_a);
    // Give Client A 64 distinct writable buffers (oid 10..74) so P = 64 queued commits
    // are all valid without waiting for Buffer.Released consumption.
    for i in 0..C_R {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(
                conn_a,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(10 + i as u32),
                        version: 1,
                        width: 4,
                        height: 4,
                        stride: 16,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                Some(&buf_small),
            )
            .unwrap();
    }
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn_a)
        .is_some()
    {}

    let conn_b = setup_session_with_two_buffers(&mut runner, PeerId(2), w, h, &buf_b1, &buf_b2);
    for i in 0..4_u32 {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(
                conn_b,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(10 + i),
                        version: 1,
                        width: 4,
                        height: 4,
                        stride: 16,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                Some(&buf_small),
            )
            .unwrap();
    }
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn_b)
        .is_some()
    {}
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_b)
        .is_some()
    {}

    // Client A floods P = 64 queued requests (filling C_R = 64; 65th fails with QueueFull).
    let mut small_dmg = DamageRectList::new();
    small_dmg
        .push(RawDamageRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        })
        .unwrap();
    for i in 0..C_R {
        let seq = (i + 1) as u64;
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(
                conn_a,
                &encode_req(
                    oid(4),
                    Request::SurfaceCommit {
                        seq,
                        buffer: oid(10 + i as u32),
                        damage: small_dmg,
                    },
                ),
            )
            .unwrap();
    }
    assert_eq!(runner.host().transport().inbound_queued_len(conn_a), C_R);
    assert_eq!(
        runner.host_mut().transport_mut().client_send_queued(
            conn_a,
            &encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq: 65,
                    buffer: oid(6),
                    damage: small_dmg,
                },
            ),
        ),
        Err(TransportError::QueueFull)
    );

    // Client B has q = 4 (<= REQ_PER_ROUND = 8) queued requests + 1 InputRecord.
    for i in 0..4_u32 {
        let seq = u64::from(i + 1);
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(
                conn_b,
                &encode_req(
                    oid(4),
                    Request::SurfaceCommit {
                        seq,
                        buffer: oid(10 + i),
                        damage: small_dmg,
                    },
                ),
            )
            .unwrap();
    }
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(1_000_000),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x06),
                state: KeyState::Press,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(1_000_000),
            body: RecordBody::PacketEnd,
        },
    );

    // Execute L = 1 event-loop round:
    // - Priority 1 routes Client B's InputRecord immediately
    // - Priority 2 processes REQ_PER_ROUND (8) of Client A + all q = 4 of Client B
    let r1 = runner.step_round();
    assert_eq!(r1.priority1_events, 1);
    assert_eq!(r1.priority2_frames, REQ_PER_ROUND + 4);
    assert_eq!(runner.host().transport().inbound_queued_len(conn_b), 0);
    assert_eq!(
        runner.host().transport().inbound_queued_len(conn_a),
        C_R - REQ_PER_ROUND
    );

    let mut b_got_key = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn_b) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            && event.usage == HidUsage::new(0x07, 0x06)
        {
            b_got_key = true;
        }
    }
    assert!(
        b_got_key,
        "Client B's InputRecord must route in L = 1 round under P = 64 flood"
    );

    // Also verify <= 1 round preemption while Priority 3 and Client A's remaining
    // queued commits (C_R - REQ_PER_ROUND = 56, 4x4 damage) are still pending:
    // after `step_round()` above, 1 slice of Priority 3 executed while remaining
    // commits and 4x4 damage copy work remain queued. Inject another InputRecord
    // and verify Priority 1 routes it at the very next round before queued/Priority-3 work!
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(2_000_000),
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x06),
                state: KeyState::Release,
            },
        },
    );
    runner.inject_record(
        0,
        InputRecord {
            time: MonoTime::from_nanos(2_000_000),
            body: RecordBody::PacketEnd,
        },
    );
    let r2 = runner.step_round();
    assert_eq!(r2.priority1_events, 1);
    let mut b_got_release = false;
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn_b) {
        if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
            decode_with_interface(&ev, InterfaceId::Keyboard, 1, Direction::Event)
            && event.usage == HidUsage::new(0x07, 0x06)
            && event.action == KeyAction::Release
        {
            b_got_release = true;
        }
    }
    assert!(b_got_release);
}
