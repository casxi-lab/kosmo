//! Per-client bounded queues, round-robin delay-bound property tests,
//! resource-boundary flood negative suites, slow-reader overflow recovery,
//! wire error/protocol invariance checks, and killed-client reclamation tests.

use std::io::IoSlice;
#[cfg(target_os = "linux")]
use std::mem::MaybeUninit;
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};

use kosmo_compositor::SLICE_PX;
use kosmo_proto::{
    C_E, C_R, CallError, ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList,
    Direction, Event, HEADER_LEN, InterfaceId, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN,
    MAX_CLIPBOARD_TYPES, MAX_DAMAGE, MAX_FRAME, MAX_FRAME_V2, MAX_INTERFACES, MAX_SESSION_OBJECTS,
    Message, ObjectId, ObjectTable, PROTOCOL_MAJOR, RawDamageRect, ReplyStatus, Request,
    SHELL_EXTENSION_MESSAGE_COUNT, ServerConfig, SessionQuotas, SessionRole, ShellEvent,
    ShellLayer, ShellRequest, ShellStopOutcome, ShellSurfaceRole, ViolationReason, WireErrorCode,
    decode_with_interface, encode_message,
};
use kosmo_server::{
    CLIPBOARD_DELIVERY_TIMEOUT_NS, ConnId, DEFAULT_STOP_KEY, PeerId, PolicyTable, REQ_PER_ROUND,
    ServerCore, ServerHost as _, ServerLoop, ServerLoopConfig, ServerSessionId,
    SessionTransport as _, TransportError,
};
use kosmo_server_headless::{
    DisplayDeviceConfig, FullscreenPolicy, HeadlessDisplayDevice, HeadlessInputDevice,
    HeadlessServerHost, HeadlessSessionTransport, HeadlessStopPort, HostServerHost,
    HostServerTransport, OUTBOUND_EVENT_CAPACITY, ServerRunner, SocketGuard, TRANSPORT_HEADER_LEN,
    host_policy_table,
};
use kosmo_surface::{
    DEFAULT_MAX_BUFFER_BYTES_PER_SESSION, DEFAULT_MAX_BUFFERS_PER_SESSION,
    DEFAULT_MAX_SURFACES_PER_SESSION, DEFAULT_MAX_VIEWS_PER_SESSION, DEFAULT_RESERVED_EVENT_SLOTS,
    QuotaKind,
};
use kosmo_types::{
    Epoch, HidUsage, InputRecord, KeyAction, KeyState, MAX_BUFFER_BYTES, MonoTime, PixelFormat,
    RecordBody,
};
use rustix::net::{SendAncillaryBuffer, SendFlags, sendmsg};

/// Fixed deterministic seed for the round-robin delay-bound property test.
const ROUND_ROBIN_PROP_SEED: u64 = 0x4B4F_534D_4F5F_4630;
/// Frozen case count for the round-robin delay-bound property test.
const ROUND_ROBIN_PROP_CASES: usize = 256;

/// Deterministic 64-bit xorshift PRNG for reproducible property tests.
struct Xorshift64(u64);

impl Xorshift64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    const fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range_usize(&mut self, lo: usize, hi_inclusive: usize) -> usize {
        let span = hi_inclusive - lo + 1;
        let v = usize::try_from(self.next_u64() % u64::try_from(span).unwrap_or(1)).unwrap_or(0);
        lo + v
    }
}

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
    reason = "test helper decoding Reply message"
)]
fn decode_reply(bytes: &[u8]) -> (ReplyStatus, u32) {
    let (_, msg) = decode_with_interface(bytes, InterfaceId::Session, 1, Direction::Event).unwrap();
    match msg {
        Message::Event(Event::Reply { status, detail }) => (status, detail),
        other => panic!("expected Session.Reply, got {other:?}"),
    }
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

fn raw_damage(w: u32, h: u32) -> DamageRectList {
    let mut list = DamageRectList::new();
    let _ = list.push(RawDamageRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    });
    list
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper builds short socket path under CARGO_TARGET_TMPDIR"
)]
fn short_socket_path(tag: &str) -> String {
    let target_tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&target_tmp).unwrap();
    let dir = if let Ok(cwd) = std::env::current_dir() {
        let from_c: Vec<Component<'_>> = cwd.components().collect();
        let to_c: Vec<Component<'_>> = target_tmp.components().collect();
        let mut common = 0;
        while common < from_c.len() && common < to_c.len() && from_c[common] == to_c[common] {
            common += 1;
        }
        if common > 0 {
            let mut rel = PathBuf::new();
            for _ in common..from_c.len() {
                rel.push("..");
            }
            for comp in &to_c[common..] {
                rel.push(comp.as_os_str());
            }
            if rel.to_str().map_or(usize::MAX, str::len)
                < target_tmp.to_str().map_or(usize::MAX, str::len)
            {
                rel
            } else {
                target_tmp
            }
        } else {
            target_tmp
        }
    } else {
        target_tmp
    };
    let path: &Path = &dir.join(format!("{tag}_{}.sock", std::process::id()));
    path.to_str().unwrap().to_string()
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper encoding host transport frame"
)]
fn encode_host_frame(kind: u8, flags: u8, payload: &[u8], count: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(TRANSPORT_HEADER_LEN + payload.len());
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper writing raw bytes to UnixStream"
)]
fn send_raw_stream(stream: &UnixStream, bytes: &[u8]) {
    let iov = [IoSlice::new(bytes)];
    let mut empty = SendAncillaryBuffer::default();
    let mut offset = 0;
    while offset < bytes.len() {
        let slice = [IoSlice::new(&bytes[offset..])];
        let _ = &iov;
        let n = sendmsg(stream, &slice, &mut empty, SendFlags::empty()).unwrap();
        offset += n;
    }
}

/// Polls `transport` until the connections of dropped clients are gone. A child
/// process that another test is starting holds copies of this process's sockets
/// until it runs its own program, so the end of a dropped client's stream can
/// come later than the drop. The server does not run meanwhile, so input that
/// the client left behind stays unread.
fn wait_for_no_connection(transport: &mut HostServerTransport) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let _ = transport.poll_nonblocking();
        let live = transport.live_connection_count();
        if live == 0 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the end of {live} dropped connections"
        );
        std::thread::yield_now();
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper establishing headless application session"
)]
fn establish_app_session(
    runner: &mut ServerRunner<FullscreenPolicy>,
    peer: PeerId,
    buf_count: u32,
) -> (ConnId, ServerSessionId) {
    let conn = runner.host_mut().transport_mut().connect_client(peer);
    let tiny = [0x42_u8; 4]; // 1x1 Xrgb8888
    let calls: Vec<(Vec<u8>, Option<&[u8]>)> = vec![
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
    ];
    for (frame, mem) in calls {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &frame, mem)
            .unwrap();
    }
    runner.run_until_idle();

    assert!(
        buf_count <= 32,
        "SessionNegotiator supports up to 32 live buffers per session"
    );
    for i in 0..buf_count {
        let frame = encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(10 + i),
                version: 1,
                width: 1,
                height: 1,
                stride: 4,
                format: PixelFormat::Xrgb8888,
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &frame, Some(&tiny))
            .unwrap();
    }
    runner.run_until_idle();

    let mut reply_idx = 0_usize;
    while let Some(raw) = runner.host_mut().transport_mut().client_recv_reply(conn) {
        if reply_idx == 0 {
            assert!(matches!(
                decode_evt(&raw, InterfaceId::Session),
                Event::Welcome { .. }
            ));
        } else {
            assert_eq!(decode_reply(&raw), (ReplyStatus::Ok, 0));
        }
        reply_idx += 1;
    }
    assert_eq!(reply_idx, 5 + usize::try_from(buf_count).unwrap());
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    // Sync server's transport read cursor after draining initial events.
    let _ = runner.step_round();

    let sess_id = runner
        .server_loop()
        .core()
        .open_session_ids()
        .into_iter()
        .find(|&sid| {
            runner
                .server_loop()
                .core()
                .session(sid)
                .is_some_and(|s| s.peer() == peer)
        })
        .unwrap();
    (conn, sess_id)
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper building custom-quota runner"
)]
fn make_runner(
    w: u32,
    h: u32,
    quotas: SessionQuotas,
    peers: &[(PeerId, SessionRole, Option<SessionQuotas>)],
) -> ServerRunner<FullscreenPolicy> {
    let mut cfg = ServerLoopConfig::default();
    cfg.base_config.quotas = quotas;
    cfg.base_config.output_width = w;
    cfg.base_config.output_height = h;
    let mut pt = PolicyTable::new(quotas);
    for &(peer, role, custom) in peers {
        pt.insert(peer, role, custom);
    }
    let host = HeadlessServerHost::new(
        vec![HeadlessDisplayDevice::new(DisplayDeviceConfig::new(w, h))],
        vec![HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY)],
        HeadlessSessionTransport::new(),
        HeadlessStopPort::default(),
    );
    ServerRunner::new(cfg, pt, FullscreenPolicy::new(w, h), host).unwrap()
}

// =========================================================================
// Round-robin per-client processing cap & max-delay property test (256 cases)
// =========================================================================

#[test]
fn round_robin_delay_bound_property_test_256_cases() {
    let mut rng = Xorshift64::new(ROUND_ROBIN_PROP_SEED);
    let dmg = raw_damage(1, 1);

    let flood_quotas = SessionQuotas::default();

    for case_idx in 0..ROUND_ROBIN_PROP_CASES {
        let client_count = rng.range_usize(2, 8);
        let victim_idx = rng.range_usize(0, client_count - 1);
        let victim_q = rng.range_usize(1, 32);
        let cursor_offset = rng.range_usize(0, client_count - 1);
        let inject_input = (rng.next_u64() & 1) == 1;

        let peers: Vec<(PeerId, SessionRole, Option<SessionQuotas>)> = (0..client_count)
            .map(|i| {
                (
                    PeerId(u64::try_from(i + 1).unwrap()),
                    SessionRole::APPLICATION,
                    Some(flood_quotas),
                )
            })
            .collect();
        let mut runner = make_runner(16, 16, flood_quotas, &peers);

        let mut conns = Vec::with_capacity(client_count);
        let mut sessions = Vec::with_capacity(client_count);
        let mut next_seq = vec![1_u64; client_count];
        for (i, &(peer, _, _)) in peers.iter().enumerate() {
            let bufs = if i == victim_idx {
                u32::try_from(victim_q).unwrap()
            } else {
                32
            };
            let (conn, sid) = establish_app_session(&mut runner, peer, bufs);
            conns.push(conn);
            sessions.push(sid);
        }

        // Focus victim view so optional Priority-1 keyboard input routes to victim.
        let victim_conn = conns[victim_idx];
        let victim_sid = sessions[victim_idx];
        runner
            .server_loop_mut()
            .core_mut()
            .set_focus(Some((victim_sid, oid(5))));
        runner.run_until_idle();
        while runner
            .host_mut()
            .transport_mut()
            .client_recv_event(victim_conn)
            .is_some()
        {}

        // Prepare C_R - 32 server Pings per flooder so every flooding client's inbound
        // queue can be saturated to full capacity `C_R = 64` with protocol-valid frames.
        let mut flood_pings: Vec<Vec<u32>> = vec![Vec::new(); client_count];
        for (i, &sid) in sessions.iter().enumerate() {
            if i == victim_idx {
                continue;
            }
            for _ in 0..(C_R - 32) {
                assert!(runner.server_loop_mut().core_mut().send_ping(sid));
            }
        }
        runner.run_until_idle();
        for (i, &conn) in conns.iter().enumerate() {
            if i == victim_idx {
                continue;
            }
            while let Some(raw) = runner.host_mut().transport_mut().client_recv_event(conn) {
                if let Ok((_, Message::Event(Event::Ping { serial }))) =
                    decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
                {
                    flood_pings[i].push(serial);
                }
            }
            assert_eq!(flood_pings[i].len(), C_R - 32);
        }

        // Advance `rr_cursor` by exact `cursor_offset` single steps right before
        // enqueueing the batch so every M in [2, 8] (including M = 5) gets a
        // uniform randomized starting cursor position.
        for _ in 0..cursor_offset {
            let _ = runner.step_round();
        }

        for (i, &conn) in conns.iter().enumerate() {
            if i == victim_idx {
                continue;
            }
            for buf_idx in 0..32_u32 {
                let seq = next_seq[i];
                next_seq[i] += 1;
                let commit = encode_req(
                    oid(4),
                    Request::SurfaceCommit {
                        seq,
                        buffer: oid(10 + buf_idx),
                        damage: dmg,
                    },
                );
                runner
                    .host_mut()
                    .transport_mut()
                    .client_send_queued(conn, &commit)
                    .unwrap();
            }
            for &serial in &flood_pings[i] {
                let pong = encode_req(ObjectId::SESSION, Request::Pong { serial });
                runner
                    .host_mut()
                    .transport_mut()
                    .client_send_queued(conn, &pong)
                    .unwrap();
            }
            assert_eq!(
                runner.host().transport().inbound_queued_len(conn),
                C_R,
                "case {case_idx}: flooder {i} queue not filled to C_R"
            );
        }

        // Queue `victim_q` valid frames on victim at round start.
        let baseline_q = runner
            .server_loop()
            .core()
            .session(victim_sid)
            .unwrap()
            .queued_request_count();
        for buf_idx in 0..victim_q {
            let seq = next_seq[victim_idx];
            next_seq[victim_idx] += 1;
            let commit = encode_req(
                oid(4),
                Request::SurfaceCommit {
                    seq,
                    buffer: oid(10 + u32::try_from(buf_idx).unwrap()),
                    damage: dmg,
                },
            );
            runner
                .host_mut()
                .transport_mut()
                .client_send_queued(victim_conn, &commit)
                .unwrap();
        }

        if inject_input {
            runner.host_mut().inputs_mut()[0].inject_record(InputRecord {
                time: MonoTime::from_nanos(1_000_000),
                body: RecordBody::Key {
                    usage: HidUsage::new(0x07, 0x04),
                    state: KeyState::Press,
                },
            });
            runner.host_mut().inputs_mut()[0].inject_record(InputRecord {
                time: MonoTime::from_nanos(1_000_000),
                body: RecordBody::PacketEnd,
            });
        }

        let expected_max_rounds = victim_q.div_ceil(REQ_PER_ROUND);
        let mut completed_round = None;
        let mut prev_cursor = runner.server_loop().rr_cursor();
        let mut cursor_changes = 0_usize;

        for round in 1..=(expected_max_rounds + 1) {
            let before_counts: Vec<u64> = sessions
                .iter()
                .map(|&sid| {
                    runner
                        .server_loop()
                        .core()
                        .session(sid)
                        .unwrap()
                        .queued_request_count()
                })
                .collect();

            let report = runner.step_round();

            assert!(
                report.max_priority2_frames_per_conn <= REQ_PER_ROUND,
                "case {case_idx} round {round}: report max_priority2_frames_per_conn={} > {REQ_PER_ROUND}",
                report.max_priority2_frames_per_conn
            );
            for (i, &sid) in sessions.iter().enumerate() {
                assert!(
                    !runner.server_loop().core().session_is_closed(sid),
                    "case {case_idx} round {round} client {i}: session unexpectedly closed"
                );
                let after = runner
                    .server_loop()
                    .core()
                    .session(sid)
                    .unwrap()
                    .queued_request_count();
                let delta = usize::try_from(after - before_counts[i]).unwrap();
                assert!(
                    delta <= REQ_PER_ROUND,
                    "case {case_idx} round {round} client {i}: dispatched {delta} > {REQ_PER_ROUND}"
                );
                if i != victim_idx && round <= expected_max_rounds {
                    assert_eq!(
                        delta, REQ_PER_ROUND,
                        "case {case_idx} round {round} flooder {i}: expected full {REQ_PER_ROUND} slice"
                    );
                }
            }

            let cur = runner.server_loop().rr_cursor();
            assert_ne!(
                cur, prev_cursor,
                "case {case_idx} round {round}: rr_cursor failed to rotate with M={client_count}"
            );
            cursor_changes += 1;
            prev_cursor = cur;

            // Priority-1 input injected at round start must route in round 1.
            if round == 1 && inject_input {
                let mut saw_key = false;
                while let Some(raw) = runner
                    .host_mut()
                    .transport_mut()
                    .client_recv_event(victim_conn)
                {
                    if let Ok((_, Message::Event(Event::KeyboardKey { event, .. }))) =
                        decode_with_interface(&raw, InterfaceId::Keyboard, 1, Direction::Event)
                        && event.action == KeyAction::Press
                    {
                        saw_key = true;
                    }
                }
                assert!(
                    saw_key,
                    "case {case_idx}: Priority-1 input did not deliver to victim in round 1"
                );
            }

            let victim_done = runner
                .server_loop()
                .core()
                .session(victim_sid)
                .unwrap()
                .queued_request_count()
                - baseline_q;
            if victim_done == u64::try_from(victim_q).unwrap() && completed_round.is_none() {
                completed_round = Some(round);
                break;
            }
        }

        let finished_in = completed_round.unwrap_or(usize::MAX);
        assert!(
            finished_in <= expected_max_rounds,
            "case {case_idx} (M={client_count}, q={victim_q}): completed in {finished_in} > ceil(q/8)={expected_max_rounds}"
        );
        if expected_max_rounds >= 2 {
            assert!(
                cursor_changes >= 1,
                "case {case_idx}: rr_cursor did not advance across rounds"
            );
        }
    }

    // Mid-round / newly accepted victim bound: <= ceil(q / 8) + 1 rounds.
    let peers = [
        (PeerId(1), SessionRole::APPLICATION, Some(flood_quotas)),
        (PeerId(2), SessionRole::APPLICATION, Some(flood_quotas)),
    ];
    let mut runner = make_runner(16, 16, flood_quotas, &peers);
    let (conn_flood, flood_sid) = establish_app_session(&mut runner, PeerId(1), 32);
    let (conn_victim, victim_sid) = establish_app_session(&mut runner, PeerId(2), 18);
    let mut mid_pings = Vec::with_capacity(C_R - 32);
    for _ in 0..(C_R - 32) {
        assert!(runner.server_loop_mut().core_mut().send_ping(flood_sid));
    }
    runner.run_until_idle();
    while let Some(raw) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_flood)
    {
        if let Ok((_, Message::Event(Event::Ping { serial }))) =
            decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
        {
            mid_pings.push(serial);
        }
    }
    assert_eq!(mid_pings.len(), C_R - 32);
    for (f_seq, b) in (1_u64..).zip(0..32_u32) {
        let commit = encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: f_seq,
                buffer: oid(10 + b),
                damage: dmg,
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn_flood, &commit)
            .unwrap();
    }
    for &serial in &mid_pings {
        let pong = encode_req(ObjectId::SESSION, Request::Pong { serial });
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn_flood, &pong)
            .unwrap();
    }
    assert_eq!(
        runner.host().transport().inbound_queued_len(conn_flood),
        C_R
    );
    // Round 1 runs while victim has not yet enqueued (simulating mid-round enqueue after round 1).
    let r1 = runner.step_round();
    assert!(r1.max_priority2_frames_per_conn <= REQ_PER_ROUND);
    let q_mid = 17_usize;
    let base_mid = runner
        .server_loop()
        .core()
        .session(victim_sid)
        .unwrap()
        .queued_request_count();
    for b in 0..q_mid {
        let commit = encode_req(
            oid(4),
            Request::SurfaceCommit {
                seq: u64::try_from(b + 1).unwrap(),
                buffer: oid(10 + u32::try_from(b).unwrap()),
                damage: dmg,
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn_victim, &commit)
            .unwrap();
    }
    let bound_mid = q_mid.div_ceil(REQ_PER_ROUND) + 1;
    let mut total_rounds_including_r1 = 1_usize;
    for _ in 0..bound_mid {
        let rep = runner.step_round();
        assert!(rep.max_priority2_frames_per_conn <= REQ_PER_ROUND);
        total_rounds_including_r1 += 1;
        let done = runner
            .server_loop()
            .core()
            .session(victim_sid)
            .unwrap()
            .queued_request_count()
            - base_mid;
        if done == u64::try_from(q_mid).unwrap() {
            break;
        }
    }
    assert!(total_rounds_including_r1 <= bound_mid);
    assert_eq!(
        runner
            .server_loop()
            .core()
            .session(victim_sid)
            .unwrap()
            .queued_request_count()
            - base_mid,
        u64::try_from(q_mid).unwrap()
    );
}

// =========================================================================
// Flood negative group 1: inbound request queue, queued_before & object table
// =========================================================================

#[test]
fn flood_group_1_request_queue_desync_and_object_table() {
    let quotas = SessionQuotas::default();
    let peers = [
        (PeerId(1), SessionRole::APPLICATION, None),
        (PeerId(2), SessionRole::APPLICATION, None),
    ];
    let mut runner = make_runner(16, 16, quotas, &peers);
    let (conn1, sid1) = establish_app_session(&mut runner, PeerId(1), 2);

    // Emit C_R = 64 server Pings and collect their exact serials so the client
    // has C_R = 64 valid queued Pong requests ready to saturate the inbound queue.
    let mut ping_serials = Vec::with_capacity(C_R);
    for _ in 0..C_R {
        assert!(runner.server_loop_mut().core_mut().send_ping(sid1));
    }
    runner.run_until_idle();
    while let Some(raw) = runner.host_mut().transport_mut().client_recv_event(conn1) {
        if let Ok((_, Message::Event(Event::Ping { serial }))) =
            decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
        {
            ping_serials.push(serial);
        }
    }
    assert_eq!(ping_serials.len(), C_R);

    // At-limit (HeadlessSessionTransport): exactly C_R = 64 queued requests succeed
    // and drain in exactly 64 / 8 = 8 rounds (8 per round).
    for &serial in &ping_serials {
        let pong = encode_req(ObjectId::SESSION, Request::Pong { serial });
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn1, &pong)
            .unwrap();
    }
    assert_eq!(runner.host().transport().inbound_queued_len(conn1), C_R);

    // Over-limit (HeadlessSessionTransport): 65th queued request returns QueueFull,
    // session stays alive, and existing 64 requests drain cleanly in 8 rounds.
    let overflow_pong = encode_req(ObjectId::SESSION, Request::Pong { serial: 999_999 });
    assert_eq!(
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn1, &overflow_pong),
        Err(TransportError::QueueFull)
    );
    assert!(!runner.server_loop().core().session_is_closed(sid1));

    for round in 1..=(C_R / REQ_PER_ROUND) {
        let rep = runner.step_round();
        assert_eq!(rep.priority2_frames, REQ_PER_ROUND, "round {round}");
        assert_eq!(
            rep.max_priority2_frames_per_conn, REQ_PER_ROUND,
            "round {round}"
        );
    }
    assert_eq!(
        runner
            .server_loop()
            .core()
            .session(sid1)
            .unwrap()
            .queued_request_count(),
        u64::try_from(C_R).unwrap()
    );
    assert!(!runner.server_loop().core().session_is_closed(sid1));

    // queued_before desync: Call claiming queued_before = C_R + 1 -> StateViolation(71) + close.
    let desync_call = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: u64::try_from(C_R + 1).unwrap(),
            new_id: oid(200),
            version: 1,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn1, &desync_call, None)
        .unwrap();
    runner.run_until_idle();
    assert!(runner.server_loop().core().session_is_closed(sid1));
    let mut saw_state_violation = false;
    while let Some(raw) = runner.host_mut().transport_mut().client_recv_event(conn1) {
        if let Event::Violation { reason, .. } = decode_evt(&raw, InterfaceId::Session)
            && reason == ViolationReason::StateViolation
        {
            saw_state_violation = true;
        }
    }
    assert!(saw_state_violation);

    // Session object-slot cap & ObjectTable cap (`MAX_SESSION_OBJECTS = 128`):
    // 1. In ServerCore, filling SessionNegotiator's 32 fixed surface slots with quota > 32
    //    succeeds at-limit (32) and rejects the 33rd cleanly with OutOfMemory(6) without
    //    mutating the object table or closing the session.
    let huge_quotas = SessionQuotas {
        max_surfaces: 64,
        max_views: 32,
        max_buffers: 32,
        max_buffer_bytes: DEFAULT_MAX_BUFFER_BYTES_PER_SESSION,
    };
    let mut cfg = ServerLoopConfig::default().base_config;
    cfg.quotas = huge_quotas;
    let pt = PolicyTable::new(huge_quotas).with_peer(PeerId(9), SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, FullscreenPolicy::new(16, 16)).unwrap();
    let sess = core.open_session(PeerId(9)).unwrap();
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    let _ = core.send_request(sess, &hello, 0, 0);
    let mut next_oid = 2_u32;
    for _ in 0..32_usize {
        let req = encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(next_oid),
                version: 1,
            },
        );
        let step = core.send_request(sess, &req, 0, 0);
        assert!(!step.closed);
        assert_eq!(decode_reply(&step.reply.unwrap()), (ReplyStatus::Ok, 0));
        next_oid += 1;
    }
    assert_eq!(core.session(sess).unwrap().object_table().len(), 33);
    let snapshot = *core.session(sess).unwrap().object_table();
    let over_obj = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(next_oid),
            version: 1,
        },
    );
    let over_step = core.send_request(sess, &over_obj, 0, 0);
    assert!(!over_step.closed);
    assert_eq!(
        decode_reply(&over_step.reply.unwrap()),
        (ReplyStatus::Error(CallError::OutOfMemory), 0)
    );
    assert_eq!(*core.session(sess).unwrap().object_table(), snapshot);

    // 2. Direct ObjectTable cap (`MAX_SESSION_OBJECTS = 128`): Session occupies slot 1,
    //    inserts 2..=128 succeed, and the 129th insert is rejected without mutation.
    let mut table = ObjectTable::new_connected();
    for raw in 2..=u32::try_from(MAX_SESSION_OBJECTS).unwrap() {
        assert_eq!(
            table.insert_client(oid(raw), InterfaceId::Surface, 1),
            Ok(())
        );
    }
    assert_eq!(table.len(), MAX_SESSION_OBJECTS);
    let full_snapshot = table;
    assert_eq!(
        table.insert_client(
            oid(u32::try_from(MAX_SESSION_OBJECTS + 1).unwrap()),
            InterfaceId::Surface,
            1
        ),
        Err(ViolationReason::StateViolation)
    );
    assert_eq!(table, full_snapshot);

    // HostServerTransport: at-limit 64 pipelined frames (63 queued + 1 call) accepted;
    // over-limit 65th frame disconnects flooding peer without blocking a neighbor.
    let sock_path = short_socket_path("qf_g1_host");
    let _guard = SocketGuard::new(&sock_path);
    let transport = HostServerTransport::bind(&sock_path).unwrap();
    let mut host = HostServerHost::with_display_config(
        DisplayDeviceConfig::new(16, 16),
        DEFAULT_STOP_KEY,
        transport,
        true,
    );
    let policy_table = host_policy_table(SessionQuotas::default(), 16);
    let mut server = ServerLoop::new(
        ServerLoopConfig::default(),
        policy_table,
        FullscreenPolicy::new(16, 16),
        &mut host,
    )
    .unwrap();

    // At-limit client: 63 KIND_QUEUED + 1 KIND_CALL = 64 frames before poll.
    let at_limit_client = UnixStream::connect(&sock_path).unwrap();
    let _ = host.transport_mut().poll_nonblocking();
    server.step_round(&mut host);
    assert_eq!(host.transport().live_connection_count(), 1);

    let mut pipeline_64 = Vec::new();
    for _ in 0..(C_R - 1) {
        pipeline_64.extend_from_slice(&encode_host_frame(2, 0, &[0_u8; 8], 0));
    }
    let hello_payload = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: u64::try_from(C_R - 1).unwrap(),
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    pipeline_64.extend_from_slice(&encode_host_frame(1, 0, &hello_payload, 0));
    send_raw_stream(&at_limit_client, &pipeline_64);
    let _ = host.transport_mut().poll_nonblocking();
    assert_eq!(host.transport().live_connection_count(), 1);
    assert_eq!(
        host.transport().total_inbound_msgs(),
        u64::try_from(C_R).unwrap()
    );
    assert!(host.transport().has_pending_server_work());
    drop(at_limit_client);
    wait_for_no_connection(host.transport_mut());
    server.run_until_idle(&mut host, 8);
    assert_eq!(host.transport().live_connection_count(), 0);

    // Over-limit client (65 pipelined frames) alongside healthy neighbor client.
    let mut healthy = UnixStream::connect(&sock_path).unwrap();
    let flooder = UnixStream::connect(&sock_path).unwrap();
    let _ = host.transport_mut().poll_nonblocking();
    server.step_round(&mut host);
    assert_eq!(host.transport().live_connection_count(), 2);

    let mut pipeline_65 = Vec::new();
    for _ in 0..=C_R {
        pipeline_65.extend_from_slice(&encode_host_frame(2, 0, &[0_u8; 8], 0));
    }
    send_raw_stream(&flooder, &pipeline_65);
    let healthy_hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    send_raw_stream(&healthy, &encode_host_frame(1, 0, &healthy_hello, 0));
    let _ = host.transport_mut().poll_nonblocking();
    server.run_until_idle(&mut host, 8);
    let _ = host.transport_mut().poll_nonblocking();
    assert_eq!(server.live_connection_count(), 1);
    assert_eq!(host.transport().live_connection_count(), 1);
    assert!(host.transport().total_requests_taken() >= 1);
    // Read Welcome reply from the healthy neighbor's Unix stream to confirm unblocked delivery.
    let mut hdr = [0_u8; TRANSPORT_HEADER_LEN];
    std::io::Read::read_exact(&mut healthy, &mut hdr).unwrap();
    let payload_len = usize::from(u16::from_le_bytes([hdr[2], hdr[3]]));
    let mut payload = vec![0_u8; payload_len];
    std::io::Read::read_exact(&mut healthy, &mut payload).unwrap();
    assert!(matches!(
        decode_evt(&payload, InterfaceId::Session),
        Event::Welcome { .. }
    ));
}

// =========================================================================
// Flood negative group 2: commit & quota flood (buffers, surfaces, views, bytes)
// =========================================================================

#[test]
fn flood_group_2_commit_and_quota_boundaries() {
    // Tight quotas: 2 surfaces, 1 view, 2 buffers, 64 bytes total (4x4*4=64 B view copy
    // or 2x2*4=16 B view copy + 2 * 24 B = 64 B exact).
    let w = 2_u32;
    let h = 2_u32;
    let view_bytes = u64::from(w * h * 4); // 16 B
    let buf_bytes = u64::from(2_u32 * 3_u32 * 4_u32); // 24 B (2x3 Xrgb8888)
    let tight = SessionQuotas {
        max_surfaces: 2,
        max_views: 1,
        max_buffers: 2,
        max_buffer_bytes: view_bytes + 2 * buf_bytes, // 16 + 48 = 64 B exact
    };

    let mut cfg = ServerLoopConfig::default().base_config;
    cfg.quotas = tight;
    cfg.output_width = w;
    cfg.output_height = h;
    let pt = PolicyTable::new(tight).with_peer(PeerId(1), SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, FullscreenPolicy::new(w, h)).unwrap();
    let sess = core.open_session(PeerId(1)).unwrap();

    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    assert!(matches!(
        decode_evt(
            &core.send_request(sess, &hello, 0, 0).reply.unwrap(),
            InterfaceId::Session
        ),
        Event::Welcome { .. }
    ));

    // At-limit surfaces (2) + over-limit 3rd -> QuotaExceeded(Surfaces = 1).
    for id in [2_u32, 3] {
        let req = encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(id),
                version: 1,
            },
        );
        assert_eq!(
            decode_reply(&core.send_request(sess, &req, 0, 0).reply.unwrap()),
            (ReplyStatus::Ok, 0)
        );
    }
    let snap = *core.session(sess).unwrap().object_table();
    let over_surf = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(4),
            version: 1,
        },
    );
    let step = core.send_request(sess, &over_surf, 0, 0);
    assert!(!step.closed);
    assert_eq!(
        decode_reply(&step.reply.unwrap()),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            QuotaKind::Surfaces.code()
        )
    );
    assert_eq!(*core.session(sess).unwrap().object_table(), snap);

    // At-limit views (1, consumes 16 B private copy) + over-limit 2nd -> QuotaExceeded(Views = 2).
    let view1 = encode_req(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(5),
            version: 1,
            surface: oid(2),
        },
    );
    assert_eq!(
        decode_reply(&core.send_request(sess, &view1, 0, 0).reply.unwrap()),
        (ReplyStatus::Ok, 0)
    );
    let snap = *core.session(sess).unwrap().object_table();
    let over_view = encode_req(
        ObjectId::SESSION,
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(6),
            version: 1,
            surface: oid(3),
        },
    );
    let step = core.send_request(sess, &over_view, 0, 0);
    assert!(!step.closed);
    assert_eq!(
        decode_reply(&step.reply.unwrap()),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            QuotaKind::Views.code()
        )
    );
    assert_eq!(*core.session(sess).unwrap().object_table(), snap);

    // At-limit buffers (2 * 24 B = 48 B; total 16 + 48 = 64 B == max_buffer_bytes).
    for id in [7_u32, 8] {
        let req = encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(id),
                version: 1,
                width: 2,
                height: 3,
                stride: 8,
                format: PixelFormat::Xrgb8888,
            },
        );
        assert_eq!(
            decode_reply(
                &core
                    .send_request(sess, &req, 1, usize::try_from(buf_bytes).unwrap())
                    .reply
                    .unwrap()
            ),
            (ReplyStatus::Ok, 0)
        );
    }
    assert_eq!(core.used_buffer_count(sess), 2);
    assert_eq!(core.used_buffer_bytes(sess), tight.max_buffer_bytes);

    // Over-limit buffers (3rd buffer) -> QuotaExceeded(Buffers = 3), state unchanged.
    let buf_snap = *core.session(sess).unwrap().object_table();
    let buf_usage_before = core.session_usage(sess).unwrap();
    let over_buf = encode_req(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(9),
            version: 1,
            width: 1,
            height: 1,
            stride: 4,
            format: PixelFormat::Xrgb8888,
        },
    );
    let step = core.send_request(sess, &over_buf, 1, 4);
    assert!(!step.closed);
    assert_eq!(
        decode_reply(&step.reply.unwrap()),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            QuotaKind::Buffers.code()
        )
    );
    assert_eq!(*core.session(sess).unwrap().object_table(), buf_snap);
    assert_eq!(core.session_usage(sess).unwrap(), buf_usage_before);

    // Over-limit buffer_bytes (free 1 buffer, then request 28 B > remaining 24 B) -> QuotaExceeded(BufferBytes = 4), state unchanged.
    let destroy_buf = encode_req(oid(8), Request::BufferDestroy);
    assert!(!core.send_request(sess, &destroy_buf, 0, 0).closed);
    let bytes_snap = *core.session(sess).unwrap().object_table();
    let bytes_usage_before = core.session_usage(sess).unwrap();
    let over_bytes = encode_req(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 1,
            new_id: oid(10),
            version: 1,
            width: 7,
            height: 1,
            stride: 28,
            format: PixelFormat::Xrgb8888,
        },
    );
    let step = core.send_request(sess, &over_bytes, 1, 28);
    assert!(!step.closed);
    assert_eq!(
        decode_reply(&step.reply.unwrap()),
        (
            ReplyStatus::Error(CallError::QuotaExceeded),
            QuotaKind::BufferBytes.code()
        )
    );
    assert_eq!(*core.session(sess).unwrap().object_table(), bytes_snap);
    assert_eq!(core.session_usage(sess).unwrap(), bytes_usage_before);

    // Commit with seq = 0 (non-increasing) -> StateViolation(71) + close.
    let bad_seq_zero = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 0,
            buffer: oid(7),
            damage: raw_damage(2, 2),
        },
    );
    let step = core.send_request(sess, &bad_seq_zero, 0, 0);
    assert!(step.closed);
    let mut saw_violation = false;
    while let Some(ev) = core.pop_event(sess) {
        if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
            decode_with_interface(&ev, InterfaceId::Session, 1, Direction::Event)
            && reason == ViolationReason::StateViolation
        {
            saw_violation = true;
        }
    }
    assert!(saw_violation);

    // Separate session: valid commit seq=1 then reusing unreleased buffer -> StateViolation(71) + close;
    // and non-increasing seq <= last_seq -> StateViolation(71) + close.
    for (case_name, second_req_fn) in [
        (
            "reuse_unreleased_buffer",
            Box::new(|| {
                encode_req(
                    oid(2),
                    Request::SurfaceCommit {
                        seq: 2,
                        buffer: oid(7), // still Committed / unreleased
                        damage: raw_damage(2, 2),
                    },
                )
            }) as Box<dyn Fn() -> Vec<u8>>,
        ),
        (
            "non_increasing_seq",
            Box::new(|| {
                encode_req(
                    oid(2),
                    Request::SurfaceCommit {
                        seq: 1, // <= last_seq (1)
                        buffer: oid(8),
                        damage: raw_damage(2, 2),
                    },
                )
            }),
        ),
    ] {
        let mut core2 = ServerCore::new(
            cfg,
            8,
            &[],
            PolicyTable::new(tight).with_peer(PeerId(2), SessionRole::APPLICATION, None),
            FullscreenPolicy::new(w, h),
        )
        .unwrap();
        let s2 = core2.open_session(PeerId(2)).unwrap();
        let _ = core2.send_request(s2, &hello, 0, 0);
        let _ = core2.send_request(
            s2,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 1,
                },
            ),
            0,
            0,
        );
        let _ = core2.send_request(
            s2,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(2),
                },
            ),
            0,
            0,
        );
        for id in [7_u32, 8] {
            let _ = core2.send_request(
                s2,
                &encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(id),
                        version: 1,
                        width: 2,
                        height: 2,
                        stride: 8,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                1,
                16,
            );
        }
        let first_commit = encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(7),
                damage: raw_damage(2, 2),
            },
        );
        assert!(!core2.send_request(s2, &first_commit, 0, 0).closed);
        let second_step = core2.send_request(s2, &second_req_fn(), 0, 0);
        assert!(second_step.closed, "{case_name} must close session");
        let mut saw_sv = false;
        while let Some(ev) = core2.pop_event(s2) {
            if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                decode_with_interface(&ev, InterfaceId::Session, 1, Direction::Event)
                && reason == ViolationReason::StateViolation
            {
                saw_sv = true;
            }
        }
        assert!(saw_sv, "{case_name} must emit StateViolation(71)");
    }

    // Direct ServerCore damage-merge & latest-commit-latch verification:
    // three increasing-seq commits with disjoint damage rects merge damage,
    // immediately emit Buffer.Released for superseded seq=1 and seq=2, and latch seq=3.
    {
        let mut dmg_cfg = ServerLoopConfig::default().base_config;
        dmg_cfg.output_width = 16;
        dmg_cfg.output_height = 16;
        let dmg_pt =
            PolicyTable::new(dmg_cfg.quotas).with_peer(PeerId(3), SessionRole::APPLICATION, None);
        let mut dmg_core =
            ServerCore::new(dmg_cfg, 4, &[], dmg_pt, FullscreenPolicy::new(16, 16)).unwrap();
        let ds = dmg_core.open_session(PeerId(3)).unwrap();
        let _ = dmg_core.send_request(ds, &hello, 0, 0);
        for (req, attached, bytes) in [
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(2),
                        version: 1,
                    },
                ),
                0_usize,
                0_usize,
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateAppView {
                        queued_before: 0,
                        new_id: oid(3),
                        version: 1,
                        surface: oid(2),
                    },
                ),
                0,
                0,
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        width: 16,
                        height: 16,
                        stride: 64,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                1,
                1024,
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(5),
                        version: 1,
                        width: 16,
                        height: 16,
                        stride: 64,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                1,
                1024,
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(6),
                        version: 1,
                        width: 16,
                        height: 16,
                        stride: 64,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                1,
                1024,
            ),
        ] {
            assert_eq!(
                decode_reply(
                    &dmg_core
                        .send_request(ds, &req, attached, bytes)
                        .reply
                        .unwrap()
                ),
                (ReplyStatus::Ok, 0)
            );
        }
        while dmg_core.pop_event(ds).is_some() {}

        let disjoint_rects = [
            RawDamageRect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            RawDamageRect {
                x: 4,
                y: 2,
                width: 2,
                height: 2,
            },
            RawDamageRect {
                x: 8,
                y: 6,
                width: 3,
                height: 2,
            },
        ];
        for (idx, rect) in disjoint_rects.iter().enumerate() {
            let mut list = DamageRectList::new();
            assert!(list.push(*rect).is_ok());
            let commit = encode_req(
                oid(2),
                Request::SurfaceCommit {
                    seq: u64::try_from(idx + 1).unwrap(),
                    buffer: oid(4 + u32::try_from(idx).unwrap()),
                    damage: list,
                },
            );
            assert!(!dmg_core.send_request(ds, &commit, 0, 0).closed);
        }
        // Superseded commits seq=1 and seq=2 must already have Buffer.Released queued;
        // latest commit seq=3 must still be pending and carry all 3 merged disjoint rects.
        let mut pre_latch_seqs = Vec::new();
        while let Some(ev) = dmg_core.pop_event(ds) {
            if let Ok((_, Message::Event(Event::BufferReleased { commit_seq }))) =
                decode_with_interface(&ev, InterfaceId::Buffer, 1, Direction::Event)
            {
                pre_latch_seqs.push(commit_seq);
            }
        }
        assert_eq!(pre_latch_seqs, vec![1, 2]);
        let merged = dmg_core
            .session(ds)
            .unwrap()
            .pending_surface_damage(oid(2))
            .expect("pending merged damage before latch");
        assert_eq!(merged.as_slice(), &disjoint_rects);

        assert!(dmg_core.latch_and_complete(ds, oid(2)));
        let mut post_latch_seqs = Vec::new();
        while let Some(ev) = dmg_core.pop_event(ds) {
            if let Ok((_, Message::Event(Event::BufferReleased { commit_seq }))) =
                decode_with_interface(&ev, InterfaceId::Buffer, 1, Direction::Event)
            {
                post_latch_seqs.push(commit_seq);
            }
        }
        assert_eq!(post_latch_seqs, vec![3]);
    }

    // Rapid commit flood across 16 large (> SLICE_PX) buffers:
    // round 1 supersedes commits 1..=7 immediately while commit 8 remains in-flight mid-copy,
    // and OutputFrameState coalesces commits rather than queuing 16 output frames.
    let q_flood = SessionQuotas {
        max_surfaces: 4,
        max_views: 4,
        max_buffers: 24,
        max_buffer_bytes: DEFAULT_MAX_BUFFER_BYTES_PER_SESSION,
    };
    let mut runner = make_runner(
        192,
        192,
        q_flood,
        &[(PeerId(1), SessionRole::APPLICATION, Some(q_flood))],
    );
    let conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
    let large_px = vec![0x22_u8; 192 * 192 * 4];
    for (req, mem) in [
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
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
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
                    new_id: oid(3),
                    version: 1,
                    surface: oid(2),
                },
            ),
            None,
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &req, mem)
            .unwrap();
    }
    runner.run_until_idle();
    for i in 0..16_u32 {
        let cb = encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(10 + i),
                version: 1,
                width: 192,
                height: 192,
                stride: 192 * 4,
                format: PixelFormat::Xrgb8888,
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &cb, Some(&large_px))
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
    let _ = runner.step_round();

    for i in 0..16_u32 {
        let mut rect_dmg = DamageRectList::new();
        assert!(
            rect_dmg
                .push(RawDamageRect {
                    x: i * 4,
                    y: i * 4,
                    width: 192 - i * 4,
                    height: 192 - i * 4,
                })
                .is_ok()
        );
        let commit = encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: u64::from(i + 1),
                buffer: oid(10 + i),
                damage: rect_dmg,
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn, &commit)
            .unwrap();
    }
    // Round 1: processes commits 1..=8 (1..=7 superseded immediately) and begins sliced
    // copy of commit 8 (192*192 = 36,864 px > SLICE_PX = 16,384 so commit 8 stays in flight).
    let _ = runner.step_round();
    assert!(
        runner.server_loop().active_copy_staging_bytes() > 0,
        "latest commit 8 must remain mid-copy after round 1"
    );
    let mut released_seqs = Vec::new();
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::BufferReleased { commit_seq }))) =
            decode_with_interface(&ev, InterfaceId::Buffer, 1, Direction::Event)
        {
            released_seqs.push(commit_seq);
        }
    }
    assert_eq!(
        released_seqs,
        vec![1, 2, 3, 4, 5, 6, 7],
        "superseded commits 1..=7 must release immediately while latest commit 8 is latched"
    );

    // Run to idle: all 16 commits resolve, and OutputFrameState coalesced them into
    // far fewer device commits than 16 (no multi-frame queue).
    runner.run_until_idle();
    while let Some(ev) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::BufferReleased { commit_seq }))) =
            decode_with_interface(&ev, InterfaceId::Buffer, 1, Direction::Event)
        {
            released_seqs.push(commit_seq);
        }
    }
    released_seqs.sort_unstable();
    assert_eq!(released_seqs, (1_u64..=16).collect::<Vec<_>>());
    let device_commits = runner.host().displays()[0].commit_history().len();
    assert!(
        (1..=4).contains(&device_commits),
        "16-commit flood must coalesce without queuing 16 output frames (got {device_commits})"
    );
    let out_state = runner.server_loop().output_frame_state(0).unwrap();
    assert!(!out_state.has_in_flight());
    assert!(!out_state.is_device_commit_pending());
}

// =========================================================================
// Flood negative group 3: large & oversized frames, damage arrays & buffers
// =========================================================================

#[test]
fn flood_group_3_large_and_oversized_messages() {
    // 1. Transport at-limit (MAX_FRAME_V2 = 8192 B), over-limit (8193 B & 8196 B),
    // and per-connection C_R = 64 queued / OUTBOUND_EVENT_CAPACITY = 98 outbound caps
    // with MAX_FRAME_V2 frames across take_queued, take_call, reply, and post.
    let mut transport = HeadlessSessionTransport::new();
    let conn = transport.connect_client(PeerId(1));
    assert!(
        transport
            .client_send_queued(conn, &[0xA5_u8; MAX_FRAME_V2])
            .is_ok()
    );
    assert_eq!(
        transport.client_send_queued(conn, &[0_u8; MAX_FRAME_V2 + 1]),
        Err(TransportError::TooLarge)
    );
    assert_eq!(
        transport.client_send_queued(conn, &[0_u8; MAX_FRAME_V2 + 4]),
        Err(TransportError::TooLarge)
    );
    assert_eq!(
        transport.client_send_call(conn, &[0_u8; MAX_FRAME_V2 + 1], None),
        Err(TransportError::TooLarge)
    );
    assert_eq!(
        transport.client_send_call(conn, &[0_u8; MAX_FRAME_V2 + 4], None),
        Err(TransportError::TooLarge)
    );
    // Fill remaining C_R - 1 slots at MAX_FRAME_V2; slot C_R + 1 must return QueueFull.
    for _ in 1..C_R {
        assert!(
            transport
                .client_send_queued(conn, &[0xA5_u8; MAX_FRAME_V2])
                .is_ok()
        );
    }
    assert_eq!(
        transport.client_send_queued(conn, &[0xA5_u8; MAX_FRAME_V2]),
        Err(TransportError::QueueFull)
    );
    assert_eq!(transport.inbound_queued_len(conn), C_R);

    // Drain all C_R queued MAX_FRAME_V2 frames via take_queued and verify full payload.
    let mut scratch = [0_u8; MAX_FRAME_V2];
    for idx in 0..C_R {
        scratch.fill(0);
        let n = transport
            .take_queued(conn, &mut scratch)
            .unwrap_or_else(|| panic!("expected queued frame {idx}"));
        assert_eq!(n, MAX_FRAME_V2);
        assert_eq!(scratch[0], 0xA5);
        assert_eq!(scratch[MAX_FRAME_V2 - 1], 0xA5);
    }
    assert_eq!(transport.take_queued(conn, &mut scratch), None);

    // Exact MAX_FRAME_V2 call + take_call, reply, and OUTBOUND_EVENT_CAPACITY post bounds.
    assert!(
        transport
            .client_send_call(conn, &[0x5A_u8; MAX_FRAME_V2], None)
            .is_ok()
    );
    scratch.fill(0);
    let call = transport
        .take_call(conn, &mut scratch)
        .expect("MAX_FRAME_V2 call");
    assert_eq!(call.len, MAX_FRAME_V2);
    assert_eq!(scratch[0], 0x5A);
    assert_eq!(scratch[MAX_FRAME_V2 - 1], 0x5A);

    assert_eq!(
        transport.reply(conn, &[0_u8; MAX_FRAME_V2 + 1]),
        Err(TransportError::TooLarge)
    );
    assert!(transport.reply(conn, &[0x33_u8; MAX_FRAME_V2]).is_ok());
    assert_eq!(
        transport.client_recv_reply(conn).as_deref(),
        Some([0x33_u8; MAX_FRAME_V2].as_slice())
    );

    assert_eq!(
        transport.post(conn, &[0_u8; MAX_FRAME_V2 + 1]),
        Err(TransportError::TooLarge)
    );
    for _ in 0..OUTBOUND_EVENT_CAPACITY {
        assert!(transport.post(conn, &[0x44_u8; MAX_FRAME_V2]).is_ok());
    }
    assert_eq!(
        transport.post(conn, &[0x44_u8; MAX_FRAME_V2]),
        Err(TransportError::QueueFull)
    );
    assert_eq!(transport.outbound_queued_len(conn), OUTBOUND_EVENT_CAPACITY);

    // 2. Surface.Commit with exact MAX_DAMAGE = 16 rects (280 B <= 512 B) succeeds.
    let mut cfg = ServerLoopConfig::default().base_config;
    cfg.output_width = 64;
    cfg.output_height = 64;
    let pt = PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None);
    let mut core = ServerCore::new(cfg, 8, &[], pt, FullscreenPolicy::new(64, 64)).unwrap();
    let sess = core.open_session(PeerId(1)).unwrap();
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    assert!(matches!(
        decode_evt(
            &core.send_request(sess, &hello, 0, 0).reply.unwrap(),
            InterfaceId::Session
        ),
        Event::Welcome { .. }
    ));
    for (req, attached, bytes) in [
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 1,
                },
            ),
            0_usize,
            0_usize,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                    surface: oid(2),
                },
            ),
            0_usize,
            0_usize,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: 64,
                    height: 64,
                    stride: 256,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            1_usize,
            16_384_usize,
        ),
    ] {
        assert_eq!(
            decode_reply(
                &core
                    .send_request(sess, &req, attached, bytes)
                    .reply
                    .unwrap()
            ),
            (ReplyStatus::Ok, 0)
        );
    }

    let mut max_dmg = DamageRectList::new();
    for i in 0..MAX_DAMAGE {
        let x = u32::try_from(i).unwrap();
        assert!(
            max_dmg
                .push(RawDamageRect {
                    x,
                    y: 0,
                    width: 1,
                    height: 1,
                })
                .is_ok()
        );
    }
    let commit_16 = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(4),
            damage: max_dmg,
        },
    );
    assert_eq!(commit_16.len(), HEADER_LEN + 8 + 4 + 4 + MAX_DAMAGE * 16);
    assert_eq!(commit_16.len(), 280);
    assert!(!core.send_request(sess, &commit_16, 0, 0).closed);

    // 3. CreateBuffer at exact MAX_BUFFER_BYTES (64 MiB) succeeds when within quota;
    // CreateBuffer exceeding MAX_BUFFER_BYTES (64 MiB + 16 KiB) -> InvalidArgument(5), session open.
    let huge_q = SessionQuotas {
        max_surfaces: 4,
        max_views: 4,
        max_buffers: 4,
        max_buffer_bytes: u64::from(MAX_BUFFER_BYTES) * 2,
    };
    let mut cfg_big = ServerLoopConfig::default().base_config;
    cfg_big.quotas = huge_q;
    let mut core_big = ServerCore::new(
        cfg_big,
        8,
        &[],
        PolicyTable::new(huge_q).with_peer(PeerId(2), SessionRole::APPLICATION, None),
        FullscreenPolicy::new(16, 16),
    )
    .unwrap();
    let s_big = core_big.open_session(PeerId(2)).unwrap();
    let _ = core_big.send_request(s_big, &hello, 0, 0);
    let exact_64m = encode_req(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(2),
            version: 1,
            width: 4096,
            height: 4096,
            stride: 16_384, // 4096 * 16384 = 67_108_864 = MAX_BUFFER_BYTES
            format: PixelFormat::Xrgb8888,
        },
    );
    let step_ok = core_big.send_request(
        s_big,
        &exact_64m,
        1,
        usize::try_from(MAX_BUFFER_BYTES).unwrap(),
    );
    assert!(!step_ok.closed);
    assert_eq!(decode_reply(&step_ok.reply.unwrap()), (ReplyStatus::Ok, 0));

    let over_64m = encode_req(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(3),
            version: 1,
            width: 4097,
            height: 4096,
            stride: 16_388, // 4096 * 16388 > MAX_BUFFER_BYTES
            format: PixelFormat::Xrgb8888,
        },
    );
    let step_err = core_big.send_request(
        s_big,
        &over_64m,
        1,
        usize::try_from(MAX_BUFFER_BYTES).unwrap() + 16_384,
    );
    assert!(!step_err.closed);
    assert_eq!(
        decode_reply(&step_err.reply.unwrap()),
        (ReplyStatus::Error(CallError::InvalidArgument), 0)
    );

    // 4. ServerCore over-limit negative frames:
    // (a) 516-byte raw frame (`MAX_FRAME + 4`) -> TooLong(65) + close
    // (b) 17 damage rectangles (`MAX_DAMAGE + 1`, 296 B <= 512 B) -> TooLong(65) + close
    // (c) Trailing 4-byte padding word in otherwise valid frame -> TooLong(65) + close
    let mut frame_516 = vec![0_u8; MAX_FRAME + 4];
    frame_516[0..4].copy_from_slice(&1_u32.to_le_bytes());
    frame_516[4..6].copy_from_slice(&0_u16.to_le_bytes());
    frame_516[6..8].copy_from_slice(&u16::try_from(MAX_FRAME + 4).unwrap().to_le_bytes());

    let mut frame_17_dmg = Vec::with_capacity(296);
    frame_17_dmg.extend_from_slice(&2_u32.to_le_bytes()); // Surface oid(2)
    frame_17_dmg.extend_from_slice(&0_u16.to_le_bytes()); // Commit opcode = 0
    frame_17_dmg.extend_from_slice(&296_u16.to_le_bytes()); // total length = 24 + 17*16
    frame_17_dmg.extend_from_slice(&1_u64.to_le_bytes()); // seq = 1
    frame_17_dmg.extend_from_slice(&3_u32.to_le_bytes()); // buffer = oid(3)
    frame_17_dmg.extend_from_slice(&17_u32.to_le_bytes()); // damage_count = 17 (> MAX_DAMAGE)
    for i in 0..17_u32 {
        frame_17_dmg.extend_from_slice(&i.to_le_bytes());
        frame_17_dmg.extend_from_slice(&0_u32.to_le_bytes());
        frame_17_dmg.extend_from_slice(&1_u32.to_le_bytes());
        frame_17_dmg.extend_from_slice(&1_u32.to_le_bytes());
    }
    assert_eq!(frame_17_dmg.len(), 296);

    let mut frame_trailing = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(99),
            version: 1,
        },
    );
    frame_trailing.extend_from_slice(&0_u32.to_le_bytes());
    let new_len = u16::try_from(frame_trailing.len()).unwrap();
    frame_trailing[6..8].copy_from_slice(&new_len.to_le_bytes());

    for (label, bad_frame) in [
        ("max_frame_plus_4", frame_516),
        ("max_damage_17", frame_17_dmg),
        ("trailing_word", frame_trailing),
    ] {
        let mut c = ServerCore::new(
            cfg,
            8,
            &[],
            PolicyTable::new(cfg.quotas).with_peer(PeerId(1), SessionRole::APPLICATION, None),
            FullscreenPolicy::new(64, 64),
        )
        .unwrap();
        let s = c.open_session(PeerId(1)).unwrap();
        let _ = c.send_request(s, &hello, 0, 0);
        let _ = c.send_request(
            s,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
                    version: 1,
                },
            ),
            0,
            0,
        );
        let _ = c.send_request(
            s,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                    width: 64,
                    height: 64,
                    stride: 256,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            1,
            16_384,
        );
        let step = c.send_request(s, &bad_frame, 0, 0);
        assert!(step.closed, "{label} must close session");
        let mut saw_too_long = false;
        while let Some(ev) = c.pop_event(s) {
            if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
                decode_with_interface(&ev, InterfaceId::Session, 1, Direction::Event)
                && reason == ViolationReason::TooLong
            {
                saw_too_long = true;
            }
        }
        assert!(
            saw_too_long,
            "{label} must emit ViolationReason::TooLong(65)"
        );
    }

    // 5. HostServerTransport MAX_FRAME_V2 (8192 B) at-limit acceptance (queued, reply, post,
    //    64 x 8192 B inbound cap) and over-limit (8193 B & 8196 B) clean disconnect.
    {
        use std::io::Read as _;
        use std::time::{Duration, Instant};

        let sock_v2 = short_socket_path("qf_g3_host_v2");
        let _guard_v2 = SocketGuard::new(&sock_v2);
        let mut htransport = HostServerTransport::bind(&sock_v2).unwrap();

        // (a) Single exact 8192 B KIND_QUEUED round-trip + 8192 B reply + 8193 B rejection +
        //     outbound post capacity saturation.
        let mut c1 = UnixStream::connect(&sock_v2).unwrap();
        c1.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let conn1 = loop {
            let _ = htransport.poll_nonblocking();
            if let Some(acc) = htransport.accept() {
                break acc.conn;
            }
            assert!(Instant::now() < deadline, "timed out accepting c1");
            std::thread::yield_now();
        };

        // Writer thread avoids macOS 8 KiB AF_UNIX SO_SNDBUF single-thread deadlock.
        let c1_writer = c1.try_clone().unwrap();
        let writer_handle = std::thread::spawn(move || {
            let frame = encode_host_frame(2, 0, &[0xAB_u8; MAX_FRAME_V2], 0);
            send_raw_stream(&c1_writer, &frame);
        });
        let mut hbuf = [0_u8; MAX_FRAME_V2];
        let mut got_len = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while got_len.is_none() {
            let _ = htransport.poll_nonblocking();
            got_len = htransport.take_queued(conn1, &mut hbuf);
            assert!(
                Instant::now() < deadline,
                "timed out receiving 8192 B frame"
            );
            if got_len.is_none() {
                std::thread::yield_now();
            }
        }
        writer_handle.join().unwrap();
        assert_eq!(got_len, Some(MAX_FRAME_V2));
        assert_eq!(hbuf[0], 0xAB);
        assert_eq!(hbuf[MAX_FRAME_V2 - 1], 0xAB);

        // Exact 8192 B KIND_CALL round-trip through HostServerTransport::take_call.
        let c1_call_writer = c1.try_clone().unwrap();
        let call_writer_handle = std::thread::spawn(move || {
            let frame = encode_host_frame(1, 0, &[0xCD_u8; MAX_FRAME_V2], 0);
            send_raw_stream(&c1_call_writer, &frame);
        });
        hbuf.fill(0);
        let mut got_call = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while got_call.is_none() {
            let _ = htransport.poll_nonblocking();
            got_call = htransport.take_call(conn1, &mut hbuf);
            assert!(
                Instant::now() < deadline,
                "timed out receiving 8192 B call frame"
            );
            if got_call.is_none() {
                std::thread::yield_now();
            }
        }
        call_writer_handle.join().unwrap();
        let call_8192 = got_call.expect("8192 B KIND_CALL");
        assert_eq!(call_8192.len, MAX_FRAME_V2);
        assert!(call_8192.memory.is_none());
        assert_eq!(hbuf[0], 0xCD);
        assert_eq!(hbuf[MAX_FRAME_V2 - 1], 0xCD);

        assert_eq!(
            htransport.reply(conn1, &[0_u8; MAX_FRAME_V2 + 1]),
            Err(TransportError::TooLarge)
        );
        assert_eq!(
            htransport.post(conn1, &[0_u8; MAX_FRAME_V2 + 1]),
            Err(TransportError::TooLarge)
        );

        // Exact 8192 B outbound reply round-trip over AF_UNIX (skipping any prior KIND_SERVER_ACK).
        let reader_handle = std::thread::spawn(move || {
            loop {
                let mut hdr = [0_u8; TRANSPORT_HEADER_LEN];
                c1.read_exact(&mut hdr).unwrap();
                let len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
                let mut body = vec![0_u8; len];
                if len > 0 {
                    c1.read_exact(&mut body).unwrap();
                }
                if hdr[0] == 6 {
                    continue;
                }
                break (hdr[0], body, c1);
            }
        });
        assert!(htransport.reply(conn1, &[0x5C_u8; MAX_FRAME_V2]).is_ok());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !reader_handle.is_finished() {
            let _ = htransport.poll_nonblocking();
            assert!(Instant::now() < deadline, "timed out flushing 8192 B reply");
            std::thread::yield_now();
        }
        let (reply_kind, reply_body, _c1_keepalive) = reader_handle.join().unwrap();
        assert_eq!(reply_kind, 4);
        assert_eq!(reply_body.len(), MAX_FRAME_V2);
        assert_eq!(reply_body[0], 0x5C);
        assert_eq!(reply_body[MAX_FRAME_V2 - 1], 0x5C);

        // Outbound post of MAX_FRAME_V2 saturates at OUTBOUND_EVENT_CAPACITY with QueueFull.
        let mut posted_ok = 0_usize;
        let mut hit_full = false;
        for _ in 0..(OUTBOUND_EVENT_CAPACITY + 64) {
            match htransport.post(conn1, &[0x77_u8; MAX_FRAME_V2]) {
                Ok(()) => posted_ok += 1,
                Err(TransportError::QueueFull) => {
                    hit_full = true;
                    break;
                }
                Err(other) => panic!("unexpected post error: {other:?}"),
            }
        }
        assert!(hit_full, "HostServerTransport::post must enforce QueueFull");
        assert!(
            posted_ok >= OUTBOUND_EVENT_CAPACITY,
            "expected >= {OUTBOUND_EVENT_CAPACITY} posted 8192 B frames before QueueFull, got {posted_ok}"
        );
        htransport.close(conn1);
        drop(_c1_keepalive);
        wait_for_no_connection(&mut htransport);

        // (b) 64 x 8192 B inbound KIND_QUEUED accepted; 65th disconnects cleanly.
        let c64 = UnixStream::connect(&sock_v2).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let conn64 = loop {
            let _ = htransport.poll_nonblocking();
            if let Some(acc) = htransport.accept() {
                break acc.conn;
            }
            assert!(Instant::now() < deadline, "timed out accepting c64");
            std::thread::yield_now();
        };
        let baseline_msgs = htransport.total_inbound_msgs();
        let c64_writer = c64.try_clone().unwrap();
        let w64 = std::thread::spawn(move || {
            let one = encode_host_frame(2, 0, &[0x3E_u8; MAX_FRAME_V2], 0);
            for _ in 0..C_R {
                send_raw_stream(&c64_writer, &one);
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while htransport.total_inbound_msgs() < baseline_msgs + u64::try_from(C_R).unwrap() {
            let _ = htransport.poll_nonblocking();
            assert!(
                Instant::now() < deadline,
                "timed out receiving 64 x 8192 B frames (got {})",
                htransport.total_inbound_msgs() - baseline_msgs
            );
            std::thread::yield_now();
        }
        w64.join().unwrap();
        assert_eq!(htransport.live_connection_count(), 1);
        // 65th queued frame overflows C_R and disconnects c64 cleanly.
        send_raw_stream(&c64, &encode_host_frame(2, 0, &[0_u8; 8], 0));
        let deadline = Instant::now() + Duration::from_secs(5);
        while htransport.ended() != Some(conn64) {
            let _ = htransport.poll_nonblocking();
            assert!(Instant::now() < deadline, "65th frame must disconnect c64");
            std::thread::yield_now();
        }
        drop(c64);

        // (c) Exact off-by-one payload_len = MAX_FRAME_V2 + 1 (8193 B) disconnects cleanly.
        let c8193 = UnixStream::connect(&sock_v2).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let conn8193 = loop {
            let _ = htransport.poll_nonblocking();
            if let Some(acc) = htransport.accept() {
                break acc.conn;
            }
            assert!(Instant::now() < deadline, "timed out accepting c8193");
            std::thread::yield_now();
        };
        let bad_8193 = encode_host_frame(2, 0, &[0_u8; MAX_FRAME_V2 + 1], 0);
        send_raw_stream(&c8193, &bad_8193[..TRANSPORT_HEADER_LEN + 64]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while htransport.ended() != Some(conn8193) {
            let _ = htransport.poll_nonblocking();
            assert!(Instant::now() < deadline, "8193 B header must disconnect");
            std::thread::yield_now();
        }
        assert_eq!(htransport.live_connection_count(), 0);
    }

    // HostServerTransport + ServerLoop receiving payload_len = MAX_FRAME_V2 + 4 disconnects cleanly.
    let sock_path = short_socket_path("qf_g3_host");
    let _guard = SocketGuard::new(&sock_path);
    let transport = HostServerTransport::bind(&sock_path).unwrap();
    let mut host = HostServerHost::with_display_config(
        DisplayDeviceConfig::new(16, 16),
        DEFAULT_STOP_KEY,
        transport,
        true,
    );
    let mut server = ServerLoop::new(
        ServerLoopConfig::default(),
        host_policy_table(SessionQuotas::default(), 8),
        FullscreenPolicy::new(16, 16),
        &mut host,
    )
    .unwrap();
    let client = UnixStream::connect(&sock_path).unwrap();
    let _ = host.transport_mut().poll_nonblocking();
    server.step_round(&mut host);
    assert_eq!(host.transport().live_connection_count(), 1);

    // Send the 12-byte header declaring payload_len = MAX_FRAME_V2 + 4 (plus a small prefix
    // so single-thread blocking AF_UNIX send never stalls on an 8 KiB SO_SNDBUF);
    // HostServerTransport validates payload_len <= MAX_FRAME_V2 from the header immediately.
    let bad_wire = encode_host_frame(2, 0, &[0_u8; MAX_FRAME_V2 + 4], 0);
    send_raw_stream(&client, &bad_wire[..TRANSPORT_HEADER_LEN + 64]);
    let _ = host.transport_mut().poll_nonblocking();
    server.run_until_idle(&mut host, 8);
    assert_eq!(server.live_connection_count(), 0);
    assert_eq!(host.transport().live_connection_count(), 0);
}

// =========================================================================
// Flood negative group 4: outbound event queue full (overflow & recovery)
// =========================================================================

#[test]
fn flood_group_4_outbound_overflow_reserved_events_and_recovery() {
    let quotas = SessionQuotas::default();
    let peers = [
        (PeerId(1), SessionRole::APPLICATION, None),
        (PeerId(2), SessionRole::APPLICATION, None),
    ];
    let mut runner = make_runner(32, 32, quotas, &peers);
    let (conn_slow, sid_slow) = establish_app_session(&mut runner, PeerId(1), 4);
    let (conn_fast, sid_fast) = establish_app_session(&mut runner, PeerId(2), 2);

    // Focus slow client and drain initial Enter/Configure events so queue starts at 0.
    runner
        .server_loop_mut()
        .core_mut()
        .set_focus(Some((sid_slow, oid(5))));
    runner.run_until_idle();
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_slow)
        .is_some()
    {}
    runner.run_until_idle();
    assert_eq!(runner.host().transport().outbound_queued_len(conn_slow), 0);

    // At-limit: queue exactly C_E = 64 ordinary events without reading -> no overflow,
    // no KeyboardOverflow emitted, all 64 ordinary events preserved.
    for i in 0..(C_E - 1) {
        let ok = runner
            .server_loop_mut()
            .core_mut()
            .configure_view(sid_slow, oid(5), 32, 32);
        assert!(ok, "ordinary event {i} within C_E={C_E} must enqueue");
    }
    assert!(
        runner.server_loop_mut().core_mut().send_ping(sid_slow),
        "64th ordinary event within C_E={C_E} must enqueue"
    );
    runner.run_until_idle();
    assert!(!runner.server_loop().core().is_session_in_overflow(sid_slow));
    assert!(!runner.server_loop().core().session_is_closed(sid_slow));
    assert_eq!(
        runner.host().transport().outbound_queued_len(conn_slow),
        C_E
    );

    // Over-limit: 65th ordinary event triggers overflow, drops 65th + subsequent
    // ordinary events (Configure with updated 48x48 size, Ping, Key, Leave), emits
    // exactly ONE KeyboardOverflow in reserved R, and keeps session open.
    assert!(
        !runner
            .server_loop_mut()
            .core_mut()
            .configure_view(sid_slow, oid(5), 48, 48)
    );
    assert!(runner.server_loop().core().is_session_in_overflow(sid_slow));
    assert!(!runner.server_loop().core().session_is_closed(sid_slow));

    // Additional ordinary events during overflow are dropped (Configure records lost flag;
    // Leave + Enter + Key + Ping are all dropped without closing the session).
    assert!(
        !runner
            .server_loop_mut()
            .core_mut()
            .configure_view(sid_slow, oid(5), 48, 48)
    );
    assert!(!runner.server_loop_mut().core_mut().send_ping(sid_slow));
    // Focus bounce away and back during overflow produces dropped Keyboard.Leave and Enter.
    runner.server_loop_mut().core_mut().set_focus(None);
    runner
        .server_loop_mut()
        .core_mut()
        .set_focus(Some((sid_slow, oid(5))));
    runner.host_mut().inputs_mut()[0].inject_record(InputRecord {
        time: MonoTime::from_nanos(2_000_000),
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x04),
            state: KeyState::Press,
        },
    });
    runner.host_mut().inputs_mut()[0].inject_record(InputRecord {
        time: MonoTime::from_nanos(2_000_000),
        body: RecordBody::PacketEnd,
    });

    // While in overflow, mandatory reserved events (Buffer.Released) still enqueue into R.
    let commit1 = encode_req(
        oid(4),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(10),
            damage: raw_damage(1, 1),
        },
    );
    let commit2 = encode_req(
        oid(4),
        Request::SurfaceCommit {
            seq: 2,
            buffer: oid(11),
            damage: raw_damage(1, 1),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn_slow, &commit1)
        .unwrap();
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn_slow, &commit2)
        .unwrap();

    // Concurrent neighbor client stays completely unblocked during slow client's overflow.
    // Queued requests drain before Call on the same connection, so queued_before = 1.
    let fast_call = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 1,
            new_id: oid(50),
            version: 1,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn_fast, &fast_call, None)
        .unwrap();
    let fast_commit = encode_req(
        oid(4),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(10),
            damage: raw_damage(1, 1),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn_fast, &fast_commit)
        .unwrap();

    runner.run_until_idle();

    // Neighbor completed its call & commit cleanly without blocking.
    assert!(!runner.server_loop().core().session_is_closed(sid_fast));
    let fast_reply = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn_fast)
        .unwrap();
    assert_eq!(decode_reply(&fast_reply), (ReplyStatus::Ok, 0));

    // Slow client stayed open; total queued <= OUTBOUND_EVENT_CAPACITY (98).
    assert!(!runner.server_loop().core().session_is_closed(sid_slow));
    let slow_len = runner.host().transport().outbound_queued_len(conn_slow);
    assert!(slow_len > C_E);
    assert!(slow_len <= OUTBOUND_EVENT_CAPACITY);

    // Drain slow client's outbound queue and assert strict FIFO order:
    // indices 0..63 = AppViewConfigure(32,32), index 63 = Ping, index 64 = KeyboardOverflow,
    // indices 65..67 = BufferReleased(seq 1, seq 2), zero dropped Key/Leave events.
    let mut drained_kinds: Vec<&'static str> = Vec::new();
    let mut released_seqs = Vec::new();
    let mut dropped_key_or_leave_seen = false;
    while let Some(raw) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_slow)
    {
        let obj = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if obj == oid(5).get() {
            if let Ok((
                _,
                Message::Event(Event::AppViewConfigure {
                    width: 32,
                    height: 32,
                }),
            )) = decode_with_interface(&raw, InterfaceId::AppView, 1, Direction::Event)
            {
                drained_kinds.push("configure_32");
            } else {
                drained_kinds.push("other_view");
            }
        } else if obj == ObjectId::SESSION.get() {
            if let Ok((_, Message::Event(Event::Ping { .. }))) =
                decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
            {
                drained_kinds.push("ping");
            }
        } else if obj == oid(3).get() {
            match decode_with_interface(&raw, InterfaceId::Keyboard, 1, Direction::Event) {
                Ok((_, Message::Event(Event::KeyboardOverflow))) => {
                    drained_kinds.push("overflow");
                }
                Ok((
                    _,
                    Message::Event(Event::KeyboardKey { .. } | Event::KeyboardLeave { .. }),
                )) => {
                    dropped_key_or_leave_seen = true;
                }
                _ => {}
            }
        } else if obj >= 10
            && let Ok((_, Message::Event(Event::BufferReleased { commit_seq }))) =
                decode_with_interface(&raw, InterfaceId::Buffer, 1, Direction::Event)
        {
            drained_kinds.push("released");
            released_seqs.push(commit_seq);
        }
    }
    let mut expected_fifo = vec!["configure_32"; C_E - 1];
    expected_fifo.push("ping");
    expected_fifo.push("overflow");
    expected_fifo.push("released");
    expected_fifo.push("released");
    assert_eq!(drained_kinds, expected_fifo);
    assert_eq!(released_seqs, vec![1, 2]);
    assert!(!dropped_key_or_leave_seen);

    // Trigger cursor sync on server -> exits overflow, re-emits ONLY current Configure (48x48)
    // and Enter, does NOT replay dropped Key, Leave, or Ping, and resumes normal delivery.
    runner.run_until_idle();
    assert!(!runner.server_loop().core().is_session_in_overflow(sid_slow));

    let mut saw_recovery_configure_48 = false;
    let mut saw_recovery_enter = false;
    let mut saw_replayed_forbidden = false;
    while let Some(raw) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_slow)
    {
        let obj = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if obj == oid(5).get() {
            if let Ok((_, Message::Event(Event::AppViewConfigure { width, height }))) =
                decode_with_interface(&raw, InterfaceId::AppView, 1, Direction::Event)
            {
                assert_eq!((width, height), (48, 48));
                saw_recovery_configure_48 = true;
            }
        } else if obj == oid(3).get() {
            match decode_with_interface(&raw, InterfaceId::Keyboard, 1, Direction::Event) {
                Ok((_, Message::Event(Event::KeyboardEnter { .. }))) => saw_recovery_enter = true,
                Ok((
                    _,
                    Message::Event(Event::KeyboardKey { .. } | Event::KeyboardLeave { .. }),
                )) => {
                    saw_replayed_forbidden = true;
                }
                _ => {}
            }
        } else if obj == ObjectId::SESSION.get()
            && let Ok((_, Message::Event(Event::Ping { .. }))) =
                decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
        {
            saw_replayed_forbidden = true;
        }
    }
    assert!(saw_recovery_configure_48);
    assert!(saw_recovery_enter);
    assert!(!saw_replayed_forbidden);

    // Normal ordinary event delivery works again after recovery.
    assert!(runner.server_loop_mut().core_mut().send_ping(sid_slow));
    runner.run_until_idle();
    let resumed = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_slow)
        .unwrap();
    assert!(matches!(
        decode_evt(&resumed, InterfaceId::Session),
        Event::Ping { .. }
    ));

    // Also verify Session.Violation still enqueues into reserved R while in overflow.
    for _ in 0..=C_E {
        let _ = runner
            .server_loop_mut()
            .core_mut()
            .configure_view(sid_slow, oid(5), 32, 32);
    }
    runner.run_until_idle();
    assert!(runner.server_loop().core().is_session_in_overflow(sid_slow));
    let bad_req = encode_req(
        oid(4),
        Request::SurfaceCommit {
            seq: 0,
            buffer: oid(10),
            damage: raw_damage(1, 1),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn_slow, &bad_req)
        .unwrap();
    runner.run_until_idle();
    assert!(runner.server_loop().core().session_is_closed(sid_slow));
    let mut saw_violation_during_overflow = false;
    while let Some(raw) = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn_slow)
    {
        if let Ok((_, Message::Event(Event::Violation { reason, .. }))) =
            decode_with_interface(&raw, InterfaceId::Session, 1, Direction::Event)
            && reason == ViolationReason::StateViolation
        {
            saw_violation_during_overflow = true;
        }
    }
    assert!(saw_violation_during_overflow);

    // Mandatory privileged shell events during ordinary outbound overflow:
    // put a dual-role shell session into real overflow (C_E ordinary + 65th overflow),
    // then verify all five reserved shell events (ShellSurface.Configure, ViewAppeared,
    // ActiveViewChanged, StopReported, ViewDisappeared) still enqueue into reserved R
    // with total queued length <= OUTBOUND_EVENT_CAPACITY (98) and session kept open.
    {
        let dual_role = SessionRole {
            application: true,
            shell: true,
        };
        let shell_peers = [
            (PeerId(10), dual_role, None),
            (PeerId(11), SessionRole::APPLICATION, None),
        ];
        let mut s_runner = make_runner(64, 64, quotas, &shell_peers);
        let shell_conn = s_runner
            .host_mut()
            .transport_mut()
            .connect_client(PeerId(10));
        for req in [
            encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            encode_req(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::Seat.number(),
                    version: 1,
                    new_id: oid(2),
                },
            ),
            encode_req(
                oid(2),
                Request::SeatGetKeyboard {
                    queued_before: 0,
                    new_id: oid(3),
                    version: 1,
                },
            ),
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                },
            ),
            encode_req(
                ObjectId::SESSION,
                Request::CreateAppView {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    surface: oid(4),
                },
            ),
            encode_req(
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: 0,
                    interface: InterfaceId::ShellManager.number(),
                    version: 1,
                    new_id: oid(6),
                },
            ),
            encode_req(
                ObjectId::SESSION,
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(7),
                    version: 1,
                },
            ),
            encode_req(
                oid(6),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(8),
                    version: 1,
                    surface: oid(7),
                    role: ShellSurfaceRole::StatusBar,
                }),
            ),
        ] {
            s_runner
                .host_mut()
                .transport_mut()
                .client_send_call(shell_conn, &req, None)
                .unwrap();
        }
        s_runner.run_until_idle();
        let shell_sid = s_runner
            .server_loop()
            .core()
            .active_shell_session()
            .unwrap();
        while s_runner
            .host_mut()
            .transport_mut()
            .client_recv_event(shell_conn)
            .is_some()
        {}
        let _ = s_runner.step_round();
        assert_eq!(
            s_runner.host().transport().outbound_queued_len(shell_conn),
            0
        );

        // Fill all C_E = 64 ordinary slots and enter genuine overflow on the 65th.
        for _ in 0..C_E {
            assert!(s_runner.server_loop_mut().core_mut().configure_view(
                shell_sid,
                oid(5),
                64,
                64
            ));
        }
        assert!(
            !s_runner
                .server_loop_mut()
                .core_mut()
                .configure_view(shell_sid, oid(5), 64, 64)
        );
        assert!(
            s_runner
                .server_loop()
                .core()
                .is_session_in_overflow(shell_sid)
        );
        assert!(!s_runner.server_loop().core().session_is_closed(shell_sid));

        // Emit all 5 mandatory reserved shell events while shell_sid is in overflow:
        // 1) ShellSurface.Configure
        assert!(
            s_runner
                .server_loop_mut()
                .core_mut()
                .configure_view(shell_sid, oid(8), 64, 16)
        );
        // 2) ViewAppeared + 3) ActiveViewChanged via a new app session creating a view
        let (app2_conn, app2_sid) = establish_app_session(&mut s_runner, PeerId(11), 1);
        s_runner
            .server_loop_mut()
            .core_mut()
            .set_focus(Some((app2_sid, oid(5))));
        // 4) StopReported
        s_runner
            .server_loop_mut()
            .core_mut()
            .deliver_shell_stop_outcome(42, ShellStopOutcome::Accepted);
        // 5) ViewDisappeared via app2 disconnecting
        s_runner
            .host_mut()
            .transport_mut()
            .client_disconnect(app2_conn);
        s_runner.run_until_idle();

        assert!(!s_runner.server_loop().core().session_is_closed(shell_sid));
        let shell_q_len = s_runner.host().transport().outbound_queued_len(shell_conn);
        assert!(shell_q_len > C_E);
        assert!(shell_q_len <= OUTBOUND_EVENT_CAPACITY);

        let mut saw_shell_overflow = false;
        let mut saw_shell_configure = false;
        let mut saw_view_appeared = false;
        let mut saw_view_disappeared = false;
        let mut saw_active_changed = false;
        let mut saw_stop_reported = false;
        while let Some(raw) = s_runner
            .host_mut()
            .transport_mut()
            .client_recv_event(shell_conn)
        {
            let obj = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            if obj == oid(3).get() {
                if let Ok((_, Message::Event(Event::KeyboardOverflow))) =
                    decode_with_interface(&raw, InterfaceId::Keyboard, 1, Direction::Event)
                {
                    saw_shell_overflow = true;
                }
            } else if obj == oid(8).get() {
                if let Ok((
                    _,
                    Message::Event(Event::Shell(ShellEvent::Configure {
                        width: 64,
                        height: 16,
                    })),
                )) = decode_with_interface(&raw, InterfaceId::ShellSurface, 1, Direction::Event)
                {
                    saw_shell_configure = true;
                }
            } else if obj == oid(6).get() {
                match decode_with_interface(&raw, InterfaceId::ShellManager, 1, Direction::Event) {
                    Ok((_, Message::Event(Event::Shell(ShellEvent::ViewAppeared { .. })))) => {
                        saw_view_appeared = true;
                    }
                    Ok((_, Message::Event(Event::Shell(ShellEvent::ViewDisappeared { .. })))) => {
                        saw_view_disappeared = true;
                    }
                    Ok((_, Message::Event(Event::Shell(ShellEvent::ActiveViewChanged { .. })))) => {
                        saw_active_changed = true;
                    }
                    Ok((
                        _,
                        Message::Event(Event::Shell(ShellEvent::StopReported {
                            stop_id: 42,
                            outcome: ShellStopOutcome::Accepted,
                        })),
                    )) => {
                        saw_stop_reported = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_shell_overflow);
        assert!(saw_shell_configure);
        assert!(saw_view_appeared);
        assert!(saw_view_disappeared);
        assert!(saw_active_changed);
        assert!(saw_stop_reported);
    }
}

// =========================================================================
// Flood negative group 5: wire error-code list & protocol invariance check
// =========================================================================

fn assert_exhaustive_request_guard(req: &Request) -> u8 {
    match req {
        Request::Hello { .. } => 1,
        Request::Bind { .. } => 2,
        Request::CreateBuffer { .. } => 3,
        Request::CreateSurface { .. } => 4,
        Request::CreateAppView { .. } => 5,
        Request::Pong { .. } => 6,
        Request::BufferDestroy => 7,
        Request::SurfaceCommit { .. } => 8,
        Request::SurfaceDestroy => 9,
        Request::AppViewDestroy => 10,
        Request::SeatGetKeyboard { .. } => 11,
        Request::SeatDestroy => 12,
        Request::KeyboardDestroy => 13,
        Request::CreatePopup { .. } => 20,
        Request::CreateDialog { .. } => 21,
        Request::SurfaceCommitV2 { .. } => 22,
        Request::SurfaceRequestFrame { .. } => 23,
        Request::SurfaceRequestFeedback { .. } => 24,
        Request::AppViewAckConfigure { .. } => 25,
        Request::PopupReposition { .. } => 26,
        Request::PopupDestroy => 27,
        Request::ClipboardSetSnapshot { .. } => 28,
        Request::ClipboardReadSnapshot { .. } => 29,
        Request::ClipboardClear { .. } => 30,
        Request::ClipboardDestroy => 31,
        Request::OutputDestroy => 32,
        Request::FrameCreditDestroy => 33,
        Request::PresentationFeedbackDestroy => 34,
        Request::Shell(shell_req) => match shell_req {
            ShellRequest::CreateShellSurface { .. } => 14,
            ShellRequest::ActivateView { .. } => 15,
            ShellRequest::RequestStop { .. } => 16,
            ShellRequest::DestroyManager => 17,
            ShellRequest::SetPlacement { .. } => 18,
            ShellRequest::DestroySurface => 19,
            ShellRequest::FocusView { .. } => 35,
            ShellRequest::AddLogicalOutput { .. } => 36,
            ShellRequest::RemoveLogicalOutput { .. } => 37,
            ShellRequest::SetPlacementV2 { .. } => 38,
            ShellRequest::SetVisible { .. } => 39,
            ShellRequest::SetLayer { .. } => 40,
        },
        Request::Reserved(_) => 41,
    }
}

fn assert_exhaustive_event_guard(ev: &Event) -> u8 {
    match ev {
        Event::Welcome { .. } => 1,
        Event::Reply { .. } => 2,
        Event::Ping { .. } => 3,
        Event::Violation { .. } => 4,
        Event::BufferReleased { .. } => 5,
        Event::AppViewConfigure { .. } => 6,
        Event::KeyboardEnter { .. } => 7,
        Event::KeyboardLeave { .. } => 8,
        Event::KeyboardKey { .. } => 9,
        Event::KeyboardOverflow => 10,
        Event::SessionLost { .. } => 16,
        Event::AppViewConfigureV2 { .. } => 17,
        Event::SeatCapabilities { .. } => 18,
        Event::KeyboardKeyV2 { .. } => 19,
        Event::PopupConfigure { .. } => 20,
        Event::PopupDismissed => 21,
        Event::ClipboardOfferAvailable { .. } => 22,
        Event::ClipboardSnapshotData { .. } => 23,
        Event::OutputGeometry { .. } => 24,
        Event::OutputModeChanged { .. } => 25,
        Event::OutputRemoved { .. } => 26,
        Event::OutputDone { .. } => 27,
        Event::FrameCredit { .. } => 28,
        Event::PresentationPresented { .. } => 29,
        Event::PresentationDiscarded { .. } => 30,
        Event::Shell(shell_ev) => match shell_ev {
            ShellEvent::ViewAppeared { .. } => 11,
            ShellEvent::ViewDisappeared { .. } => 12,
            ShellEvent::ActiveViewChanged { .. } => 13,
            ShellEvent::StopReported { .. } => 14,
            ShellEvent::Configure { .. } => 15,
            ShellEvent::ViewReady { .. } => 31,
            ShellEvent::ViewUnresponsive { .. } => 32,
            ShellEvent::ViewRecovered { .. } => 33,
            ShellEvent::AppDialogRequested { .. } => 34,
        },
        Event::Reserved(_) => 35,
    }
}

#[test]
fn flood_group_5_wire_error_codes_and_protocol_invariance() {
    // Wire error codes: exact 15 total (6 Class A `1..=6` + 9 Class B `64..=72`).
    assert_eq!(CallError::ALL.len(), 6);
    assert_eq!(ViolationReason::ALL.len(), 9);
    assert_eq!(WireErrorCode::ALL.len(), 15);
    assert_eq!(
        CallError::ALL
            .iter()
            .map(|e| e.code())
            .collect::<Vec<u16>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        ViolationReason::ALL
            .iter()
            .map(|e| e.code())
            .collect::<Vec<u16>>(),
        vec![64, 65, 66, 67, 68, 69, 70, 71, 72]
    );
    // Scan full u16 wire-code space to guarantee no extra error code exists beyond the 15.
    let decoded_codes: Vec<u16> = (0..=u16::MAX)
        .filter_map(|c| WireErrorCode::from_code(c).map(|_| c))
        .collect();
    assert_eq!(
        decoded_codes,
        vec![1, 2, 3, 4, 5, 6, 64, 65, 66, 67, 68, 69, 70, 71, 72]
    );

    // Interfaces: 6 core + 2 privileged shell extension = 8 defined.
    assert_eq!(InterfaceId::ALL.len(), 6);
    assert_eq!(InterfaceId::SHELL_EXTENSION_ALL.len(), 2);
    assert_eq!(InterfaceId::ALL_DEFINED.len(), 8);

    // Exhaustive enum guards ensure adding or removing any Request/Event/ShellRequest/ShellEvent
    // fails compilation immediately; exercise both guard functions at runtime as well.
    assert_eq!(assert_exhaustive_request_guard(&Request::BufferDestroy), 7);
    assert_eq!(assert_exhaustive_event_guard(&Event::KeyboardOverflow), 10);

    // Probe kosmo-proto's wire decoder across every defined interface and direction for
    // opcodes 0..=15: an opcode is defined iff decode_with_interface does NOT return
    // Err(ViolationReason::UnknownOperation).
    let mut core_defined_ops = 0_usize;
    let mut shell_defined_ops = 0_usize;
    let mut per_iface_counts: Vec<(InterfaceId, usize, usize)> = Vec::new();
    for iface in InterfaceId::ALL_DEFINED {
        let mut req_ops = 0_usize;
        let mut evt_ops = 0_usize;
        for (dir, counter) in [
            (Direction::Request, &mut req_ops),
            (Direction::Event, &mut evt_ops),
        ] {
            for opcode in 0..=15_u16 {
                let mut hdr = [0_u8; HEADER_LEN];
                hdr[0..4].copy_from_slice(&1_u32.to_le_bytes());
                hdr[4..6].copy_from_slice(&opcode.to_le_bytes());
                hdr[6..8].copy_from_slice(&u16::try_from(HEADER_LEN).unwrap().to_le_bytes());
                let res = decode_with_interface(&hdr, iface, 1, dir);
                if !matches!(res, Err(ViolationReason::UnknownOperation)) {
                    *counter += 1;
                }
            }
        }
        per_iface_counts.push((iface, req_ops, evt_ops));
        if iface.is_extension() {
            shell_defined_ops += req_ops + evt_ops;
        } else {
            core_defined_ops += req_ops + evt_ops;
        }
    }
    assert_eq!(
        per_iface_counts,
        vec![
            (InterfaceId::Session, 6, 4),
            (InterfaceId::Buffer, 1, 1),
            (InterfaceId::Surface, 2, 0),
            (InterfaceId::AppView, 1, 1),
            (InterfaceId::Seat, 2, 0),
            (InterfaceId::Keyboard, 1, 4),
            (InterfaceId::ShellManager, 4, 4),
            (InterfaceId::ShellSurface, 2, 1),
        ]
    );
    assert_eq!(core_defined_ops, 23);
    assert_eq!(shell_defined_ops, SHELL_EXTENSION_MESSAGE_COUNT);
    assert_eq!(SHELL_EXTENSION_MESSAGE_COUNT, 11);
    assert_eq!(core_defined_ops + shell_defined_ops, 34);

    // Frozen protocol and server quota/scheduling bounds unchanged.
    assert_eq!(MAX_FRAME, 512);
    assert_eq!(MAX_DAMAGE, 16);
    assert_eq!(MAX_INTERFACES, 32);
    assert_eq!(C_E, 64);
    assert_eq!(C_R, 64);
    assert_eq!(REQ_PER_ROUND, 8);
    assert_eq!(DEFAULT_MAX_BUFFERS_PER_SESSION, 32);
    assert_eq!(DEFAULT_RESERVED_EVENT_SLOTS, 34);
    assert_eq!(OUTBOUND_EVENT_CAPACITY, C_E + DEFAULT_RESERVED_EVENT_SLOTS);
    assert_eq!(DEFAULT_MAX_SURFACES_PER_SESSION, 32);
    assert_eq!(DEFAULT_MAX_VIEWS_PER_SESSION, 32);
}

// =========================================================================
// Killed-client case 1: mapping revocation & synchronous transport close
// =========================================================================

#[cfg(target_os = "linux")]
#[allow(
    clippy::unwrap_used,
    reason = "test helper creates sealed memfd for SCM_RIGHTS shared memory on Linux"
)]
fn create_linux_sealed_memfd(bytes: &[u8]) -> std::os::fd::OwnedFd {
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
    use std::io::Write as _;

    let fd = memfd_create(
        c"kosmo-qf-kill",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .unwrap();
    ftruncate(&fd, u64::try_from(bytes.len()).unwrap()).unwrap();
    let mut file = std::fs::File::from(fd);
    file.write_all(bytes).unwrap();
    let fd = std::os::fd::OwnedFd::from(file);
    fcntl_add_seals(&fd, SealFlags::SHRINK).unwrap();
    fd
}

#[test]
fn killed_client_case_1_revokes_mappings_and_closes_transport() {
    // 1. HostServerTransport abrupt client disconnect: verifies synchronous
    // transport.close(conn) inside ServerLoop::run_priority_2 ended() loop,
    // clearing pending_fds / inbound_calls / HostConnState and unmapping SHM.
    let sock_path = short_socket_path("qf_kill_c1");
    let _guard = SocketGuard::new(&sock_path);
    let transport = HostServerTransport::bind(&sock_path).unwrap();
    let mut host = HostServerHost::with_display_config(
        DisplayDeviceConfig::new(32, 32),
        DEFAULT_STOP_KEY,
        transport,
        true,
    );
    let mut server = ServerLoop::new(
        ServerLoopConfig::default(),
        host_policy_table(SessionQuotas::default(), 16),
        FullscreenPolicy::new(32, 32),
        &mut host,
    )
    .unwrap();

    let client = UnixStream::connect(&sock_path).unwrap();
    let hello = encode_req(
        ObjectId::SESSION,
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 1,
        },
    );
    send_raw_stream(&client, &encode_host_frame(1, 0, &hello, 0));
    let _ = host.transport_mut().poll_nonblocking();
    server.run_until_idle(&mut host, 8);
    assert_eq!(server.live_connection_count(), 1);
    assert_eq!(host.transport().live_connection_count(), 1);

    // On Linux, also pass a real sealed memfd over SCM_RIGHTS to verify ReadOnlyMapping
    // creation and munmap revocation in the integration test binary (unit tests in
    // host_mmap.rs additionally verify real shm_open/memfd ReadOnlyMapping on both
    // macOS and Linux).
    #[cfg(target_os = "linux")]
    {
        use rustix::net::SendAncillaryMessage;
        use std::os::fd::AsFd as _;

        let pixels = vec![0x77_u8; 4096];
        let memfd = create_linux_sealed_memfd(&pixels);
        let create_buf = encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(2),
                version: 1,
                width: 32,
                height: 32,
                stride: 128,
                format: PixelFormat::Xrgb8888,
            },
        );
        let wire = encode_host_frame(1, 1, &create_buf, 0);
        let iov = [IoSlice::new(&wire)];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut anc = SendAncillaryBuffer::new(&mut space);
        let fds = [memfd.as_fd()];
        assert!(anc.push(SendAncillaryMessage::ScmRights(&fds)));
        sendmsg(&client, &iov, &mut anc, SendFlags::empty()).unwrap();
        drop(memfd);

        let _ = host.transport_mut().poll_nonblocking();
        server.run_until_idle(&mut host, 8);
        assert_eq!(server.buffer_memory_count(), 1);
        assert_eq!(host.transport().active_mapping_count(), 1);
        assert!(host.transport().active_mapped_bytes() >= 4096);
    }

    // Queue an unread call right before abrupt disconnect to prove ended() -> close(conn)
    // drops unread inbound state immediately without needing an extra flush_all().
    let unread_call = encode_req(
        ObjectId::SESSION,
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(9),
            version: 1,
        },
    );
    send_raw_stream(&client, &encode_host_frame(1, 0, &unread_call, 0));
    drop(client);

    // Poll inbound EOF (without calling flush_all separately after step_round) and run loop.
    wait_for_no_connection(host.transport_mut());
    server.run_until_idle(&mut host, 8);

    assert_eq!(server.live_connection_count(), 0);
    assert_eq!(host.transport().live_connection_count(), 0);
    assert_eq!(host.transport().pending_fd_count(), 0);
    assert_eq!(host.transport().inbound_memory_count(), 0);
    assert_eq!(server.buffer_memory_count(), 0);
    assert_eq!(host.transport().active_mapping_count(), 0);
    assert_eq!(host.transport().active_mapped_bytes(), 0);
    #[cfg(target_os = "linux")]
    assert_eq!(host.transport().dropped_mapping_count(), 1);

    // 2. HeadlessSessionTransport mid-copy abrupt kill: mapping handles drop & active copy aborts.
    let w = 256_u32;
    let h = 128_u32; // 2 * SLICE_PX so copy spans 2 slices
    assert_eq!(w * h, SLICE_PX * 2);
    let mut runner = make_runner(
        w,
        h,
        SessionQuotas::default(),
        &[(PeerId(1), SessionRole::APPLICATION, None)],
    );
    let conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
    let big_pixels = vec![0x55_u8; usize::try_from(w * h * 4).unwrap()];
    for (req, mem) in [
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
                Request::CreateSurface {
                    queued_before: 0,
                    new_id: oid(2),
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
                    new_id: oid(3),
                    version: 1,
                    surface: oid(2),
                },
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    width: w,
                    height: h,
                    stride: w * 4,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(big_pixels.as_slice()),
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &req, mem)
            .unwrap();
    }
    runner.run_until_idle();
    assert_eq!(runner.server_loop().buffer_memory_count(), 1);
    assert_eq!(runner.host().transport().live_memory_count(), 1);

    // Commit and step exactly one round so active_copy is mid-flight (1 of 2 slices copied).
    let commit = encode_req(
        oid(2),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(4),
            damage: raw_damage(w, h),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(conn, &commit)
        .unwrap();
    let r = runner.step_round();
    assert_eq!(r.priority3_copy_slices, 1);
    assert!(runner.server_loop().active_copy_staging_bytes() > 0);

    // Abruptly kill client mid-copy.
    runner.host_mut().transport_mut().client_disconnect(conn);
    runner.run_until_idle();

    assert_eq!(runner.server_loop().live_connection_count(), 0);
    assert_eq!(runner.server_loop().buffer_memory_count(), 0);
    assert_eq!(runner.host().transport().live_memory_count(), 0);
    assert_eq!(runner.host().transport().live_memory_bytes(), 0);
    assert_eq!(runner.server_loop().active_copy_staging_bytes(), 0);
}

// =========================================================================
// Killed-client case 2: complete metadata & pure-core reclamation
// =========================================================================

#[test]
fn killed_client_case_2_reclaims_metadata_shell_slot_and_pure_cores() {
    let quotas = SessionQuotas::default();
    let peers = [
        (PeerId(1), SessionRole::SHELL, None),
        (PeerId(2), SessionRole::APPLICATION, None),
        (PeerId(4), SessionRole::SHELL, None),
    ];
    let mut runner = make_runner(192, 192, quotas, &peers);

    // Establish privileged shell session (occupying singleton shell slot) and shell surface.
    let shell_conn = runner.host_mut().transport_mut().connect_client(PeerId(1));
    let tiny = [0x11_u8; 4];
    for (req, mem) in [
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
                    interface: InterfaceId::ShellManager.number(),
                    new_id: oid(2),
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
                    new_id: oid(3),
                    version: 1,
                },
            ),
            None,
        ),
        (
            encode_req(
                oid(2),
                Request::Shell(ShellRequest::CreateShellSurface {
                    queued_before: 0,
                    new_id: oid(4),
                    version: 1,
                    surface: oid(3),
                    role: ShellSurfaceRole::StatusBar,
                }),
            ),
            None,
        ),
        (
            encode_req(
                oid(4),
                Request::Shell(ShellRequest::SetPlacement {
                    queued_before: 0,
                    layer: ShellLayer::Shell,
                    x: 0,
                    y: 0,
                    width: 32,
                    height: 8,
                }),
            ),
            None,
        ),
        (
            encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: oid(5),
                    version: 1,
                    width: 1,
                    height: 1,
                    stride: 4,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(tiny.as_slice()),
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(shell_conn, &req, mem)
            .unwrap();
    }
    runner.run_until_idle();
    let shell_sid = runner.server_loop().core().active_shell_session().unwrap();

    // Establish focused application session with surfaces, view, buffers, and pending commit.
    let (app_conn, app_sid) = establish_app_session(&mut runner, PeerId(2), 3);
    runner
        .server_loop_mut()
        .core_mut()
        .set_focus(Some((app_sid, oid(5))));
    let app_focus_key = runner
        .server_loop()
        .core()
        .session(app_sid)
        .unwrap()
        .focus_key();
    let shell_focus_key = runner
        .server_loop()
        .core()
        .session(shell_sid)
        .unwrap()
        .focus_key();
    assert!(runner.server_loop().core().focus().is_open(app_focus_key));
    assert!(runner.server_loop().core().focus().is_open(shell_focus_key));
    assert!(runner.server_loop().core().session_view_count(app_sid) > 0);
    assert!(runner.server_loop().core().session_usage(app_sid).is_some());

    // Attach a > SLICE_PX buffer on app_conn, commit it, and step one round so
    // ServerCore latches the commit mid-copy and holds a non-zero release obligation
    // right when the app client is abruptly killed.
    let big_px = vec![0x55_u8; 192 * 192 * 4];
    let big_buf = encode_req(
        ObjectId::SESSION,
        Request::CreateBuffer {
            queued_before: 0,
            new_id: oid(30),
            version: 1,
            width: 192,
            height: 192,
            stride: 192 * 4,
            format: PixelFormat::Xrgb8888,
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(app_conn, &big_buf, Some(&big_px))
        .unwrap();
    runner.run_until_idle();
    let commit = encode_req(
        oid(4),
        Request::SurfaceCommit {
            seq: 1,
            buffer: oid(30),
            damage: raw_damage(192, 192),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_queued(app_conn, &commit)
        .unwrap();
    let _ = runner.step_round();
    assert!(
        runner
            .server_loop()
            .core()
            .session(app_sid)
            .unwrap()
            .pending_release_obligations()
            > 0,
        "app session must hold a live pending release obligation before kill"
    );

    // Kill both application and shell clients abruptly.
    runner
        .host_mut()
        .transport_mut()
        .client_disconnect(app_conn);
    runner
        .host_mut()
        .transport_mut()
        .client_disconnect(shell_conn);
    runner.run_until_idle();

    // All metadata, pure-core entries, focus holder, and singleton shell slot reclaimed.
    assert_eq!(runner.server_loop().live_connection_count(), 0);
    assert_eq!(runner.server_loop().core().retained_session_count(), 0);
    assert_eq!(runner.server_loop().core().active_shell_session(), None);
    assert_eq!(runner.server_loop().core().session_view_count(app_sid), 0);
    assert_eq!(runner.server_loop().core().session_view_count(shell_sid), 0);
    assert!(runner.server_loop().core().session_usage(app_sid).is_none());
    assert!(
        runner
            .server_loop()
            .core()
            .session_usage(shell_sid)
            .is_none()
    );
    assert!(!runner.server_loop().core().focus().is_open(app_focus_key));
    assert!(!runner.server_loop().core().focus().is_open(shell_focus_key));
    assert_eq!(runner.server_loop().core().focus().holder(), None);

    // Immediate singleton shell slot re-acquisition by a second shell peer succeeds.
    let shell2_conn = runner.host_mut().transport_mut().connect_client(PeerId(4));
    for req in [
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::ShellManager.number(),
                version: 1,
                new_id: oid(2),
            },
        ),
    ] {
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(shell2_conn, &req, None)
            .unwrap();
    }
    runner.run_until_idle();
    let welcome2 = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell2_conn)
        .unwrap();
    assert!(matches!(
        decode_evt(&welcome2, InterfaceId::Session),
        Event::Welcome { .. }
    ));
    let bind2 = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(shell2_conn)
        .unwrap();
    assert_eq!(decode_reply(&bind2), (ReplyStatus::Ok, 0));
    let shell2_sid = runner.server_loop().core().active_shell_session().unwrap();
    assert_ne!(shell2_sid, shell_sid);
    runner
        .host_mut()
        .transport_mut()
        .client_disconnect(shell2_conn);
    runner.run_until_idle();
    assert_eq!(runner.server_loop().core().active_shell_session(), None);
    assert_eq!(runner.server_loop().core().retained_session_count(), 0);

    // Direct ServerCore::close_session check: verifies non-vacuous > 0 -> 0 transition for
    // object_table, live_child_objects, pending_release_obligations, and events_capacity.
    let cfg = ServerLoopConfig::default().base_config;
    let mut core = ServerCore::new(
        cfg,
        8,
        &[],
        PolicyTable::new(cfg.quotas).with_peer(PeerId(7), SessionRole::APPLICATION, None),
        FullscreenPolicy::new(16, 16),
    )
    .unwrap();
    let s = core.open_session(PeerId(7)).unwrap();
    let _ = core.send_request(
        s,
        &encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 1,
            },
        ),
        0,
        0,
    );
    let _ = core.send_request(
        s,
        &encode_req(
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 1,
            },
        ),
        0,
        0,
    );
    let _ = core.send_request(
        s,
        &encode_req(
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(3),
                version: 1,
                surface: oid(2),
            },
        ),
        0,
        0,
    );
    let _ = core.send_request(
        s,
        &encode_req(
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: 0,
                new_id: oid(4),
                version: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Xrgb8888,
            },
        ),
        1,
        64,
    );
    let _ = core.send_request(
        s,
        &encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(4),
                damage: raw_damage(4, 4),
            },
        ),
        0,
        0,
    );
    for _ in 0..16 {
        let _ = core.send_ping(s);
    }
    assert!(core.session(s).unwrap().live_child_objects() > 0);
    assert!(core.session(s).unwrap().pending_release_obligations() > 0);
    assert!(core.session(s).unwrap().events_capacity() >= 16);
    core.close_session(s);
    let closed = core.session(s).unwrap();
    assert!(closed.is_closed());
    assert_eq!(closed.live_child_objects(), 0);
    assert!(closed.object_table().is_empty());
    assert_eq!(closed.pending_release_obligations(), 0);
    assert_eq!(closed.queued_events(), 0);
    assert_eq!(closed.events_capacity(), 0);
    assert!(core.reclaim_closed_session(s));
    assert_eq!(core.retained_session_count(), 0);
}

// =========================================================================
// Killed-client case 3: deterministic server memory baseline & zero growth
// =========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServerMemorySnapshot {
    private_copy_bytes: usize,
    buffer_memories: usize,
    live_memory_count: usize,
    live_memory_bytes: usize,
    active_copy_staging_bytes: usize,
    retained_sessions: usize,
    live_connections: usize,
}

fn capture_snapshot(runner: &ServerRunner<FullscreenPolicy>) -> ServerMemorySnapshot {
    ServerMemorySnapshot {
        private_copy_bytes: runner.server_loop().core().private_copy_bytes(),
        buffer_memories: runner.server_loop().buffer_memory_count(),
        live_memory_count: runner.host().transport().live_memory_count(),
        live_memory_bytes: runner.host().transport().live_memory_bytes(),
        active_copy_staging_bytes: runner.server_loop().active_copy_staging_bytes(),
        retained_sessions: runner.server_loop().core().retained_session_count(),
        live_connections: runner.server_loop().live_connection_count(),
    }
}

#[test]
fn killed_client_case_3_memory_returns_to_baseline_with_zero_growth() {
    let w = 256_u32;
    let h = 128_u32; // 2 * SLICE_PX so copy staging is populated mid-copy
    let peers: Vec<(PeerId, SessionRole, Option<SessionQuotas>)> = (1..=12_u64)
        .map(|id| (PeerId(id), SessionRole::APPLICATION, None))
        .collect();
    let mut runner = make_runner(w, h, SessionQuotas::default(), &peers);

    // T0: clean idle baseline before any client connects.
    let t0 = capture_snapshot(&runner);
    assert_eq!(
        t0,
        ServerMemorySnapshot {
            private_copy_bytes: 0,
            buffer_memories: 0,
            live_memory_count: 0,
            live_memory_bytes: 0,
            active_copy_staging_bytes: 0,
            retained_sessions: 0,
            live_connections: 0,
        }
    );

    let frame_pixels = vec![0xCC_u8; usize::try_from(w * h * 4).unwrap()];

    // Repeat 10 consecutive connect -> allocate buffers & AppView private copy ->
    // enqueue events & mid-copy commit -> abrupt kill -> drain cycles.
    for cycle in 1..=10_u64 {
        let peer = PeerId(cycle);
        let conn = runner.host_mut().transport_mut().connect_client(peer);
        for (req, mem) in [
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
                    Request::CreateSurface {
                        queued_before: 0,
                        new_id: oid(2),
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
                        new_id: oid(3),
                        version: 1,
                        surface: oid(2),
                    },
                ),
                None,
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(4),
                        version: 1,
                        width: w,
                        height: h,
                        stride: w * 4,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                Some(frame_pixels.as_slice()),
            ),
            (
                encode_req(
                    ObjectId::SESSION,
                    Request::CreateBuffer {
                        queued_before: 0,
                        new_id: oid(5),
                        version: 1,
                        width: w,
                        height: h,
                        stride: w * 4,
                        format: PixelFormat::Xrgb8888,
                    },
                ),
                Some(frame_pixels.as_slice()),
            ),
        ] {
            runner
                .host_mut()
                .transport_mut()
                .client_send_call(conn, &req, mem)
                .unwrap();
        }
        runner.run_until_idle();

        // Trigger a commit and execute 1 copy slice so staging buffer is allocated at peak T1.
        let sid = runner.server_loop().core().open_session_ids()[0];
        for _ in 0..8 {
            let _ = runner.server_loop_mut().core_mut().send_ping(sid);
        }
        let commit = encode_req(
            oid(2),
            Request::SurfaceCommit {
                seq: 1,
                buffer: oid(4),
                damage: raw_damage(w, h),
            },
        );
        runner
            .host_mut()
            .transport_mut()
            .client_send_queued(conn, &commit)
            .unwrap();
        let _ = runner.step_round();

        // T1: peak load strictly exceeds T0 on every tracked memory/object metric.
        let t1 = capture_snapshot(&runner);
        assert!(
            t1.private_copy_bytes > t0.private_copy_bytes,
            "cycle {cycle}"
        );
        assert!(t1.buffer_memories > t0.buffer_memories, "cycle {cycle}");
        assert!(t1.live_memory_count > t0.live_memory_count, "cycle {cycle}");
        assert!(t1.live_memory_bytes > t0.live_memory_bytes, "cycle {cycle}");
        assert!(
            t1.active_copy_staging_bytes > t0.active_copy_staging_bytes,
            "cycle {cycle}"
        );
        assert!(t1.retained_sessions > t0.retained_sessions, "cycle {cycle}");
        assert!(t1.live_connections > t0.live_connections, "cycle {cycle}");

        // Abrupt kill and drain to idle.
        runner.host_mut().transport_mut().client_disconnect(conn);
        runner.run_until_idle();

        // T2: exact return to T0 baseline on every cycle (zero monotonic growth).
        let t2 = capture_snapshot(&runner);
        assert_eq!(t2, t0, "cycle {cycle}: server memory did not return to T0");
    }
}

// =========================================================================
// Clipboard restart invariance over step-mode kosmo-server-headless (--v2)
// =========================================================================

#[test]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test driving step-mode headless server over Unix sockets"
)]
fn cb_s14_clipboard_empty_after_server_restart() {
    use std::io::{Read as _, Write as _};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    const CMD_STEP: u8 = 1;
    const CMD_STOP: u8 = 5;
    const CMD_GET_PROBES: u8 = 7;

    struct ChildGuard(Option<Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    fn encode_req_v2(object: ObjectId, req: Request) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME_V2];
        let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn step_server(ctrl: &mut UnixStream) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_STEP;
        ctrl.write_all(&cmd).unwrap();
        let mut reply = [0_u8; 17];
        ctrl.read_exact(&mut reply).unwrap();
        assert_eq!(reply[0], 0);
    }

    fn recv_host_frame(stream: &mut UnixStream) -> (u8, Vec<u8>) {
        let mut hdr = [0_u8; TRANSPORT_HEADER_LEN];
        stream.read_exact(&mut hdr).unwrap();
        let kind = hdr[0];
        let len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
        let mut payload = vec![0_u8; len];
        if len > 0 {
            stream.read_exact(&mut payload).unwrap();
        }
        (kind, payload)
    }

    fn send_call_and_drain(
        client: &mut UnixStream,
        ctrl: &mut UnixStream,
        object: ObjectId,
        req: Request,
        events_taken: &mut u64,
    ) -> (Vec<u8>, Vec<Vec<u8>>) {
        let frame = encode_req_v2(object, req);
        let wire = encode_host_frame(1, 0, &frame, *events_taken);
        client.write_all(&wire).unwrap();
        step_server(ctrl);
        let mut events = Vec::new();
        loop {
            let (kind, payload) = recv_host_frame(client);
            match kind {
                4 => return (payload, events),
                5 => {
                    *events_taken = events_taken.saturating_add(1);
                    events.push(payload);
                }
                6 | 7 => {}
                other => panic!("unexpected host transport kind {other}"),
            }
        }
    }

    fn spawn_v2_server(sock: &str, ctrl_path: &str, epoch: u64) -> (ChildGuard, UnixStream) {
        let bin = env!("CARGO_BIN_EXE_kosmo-server-headless");
        let mut child = ChildGuard(Some(
            Command::new(bin)
                .args([
                    "--socket",
                    sock,
                    "--control",
                    ctrl_path,
                    "--width",
                    "64",
                    "--height",
                    "64",
                    "--epoch",
                    &epoch.to_string(),
                    "--format",
                    "xrgb8888",
                    "--v2",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        ));
        let deadline = Instant::now() + Duration::from_secs(10);
        let ctrl = loop {
            match UnixStream::connect(ctrl_path) {
                Ok(s) => {
                    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    break s;
                }
                Err(_) if Instant::now() < deadline => {
                    if let Some(proc) = child.0.as_mut()
                        && let Ok(Some(status)) = proc.try_wait()
                    {
                        panic!("kosmo-server-headless exited prematurely: {status}");
                    }
                    let gate = (std::sync::Mutex::new(()), std::sync::Condvar::new());
                    let guard = gate
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let _ = gate.1.wait_timeout(guard, Duration::from_millis(5));
                }
                Err(err) => panic!("timed out connecting to control socket: {err}"),
            }
        };
        (child, ctrl)
    }

    fn setup_focused_client(sock: &str, ctrl: &mut UnixStream) -> (UnixStream, u64, Vec<Vec<u8>>) {
        let mut client = UnixStream::connect(sock).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut taken = 0_u64;
        let mut setup_events = Vec::new();
        let (welcome, evs) = send_call_and_drain(
            &mut client,
            ctrl,
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            },
            &mut taken,
        );
        setup_events.extend(evs);
        assert!(matches!(
            decode_evt(&welcome, InterfaceId::Session),
            Event::Welcome {
                session_version: 2,
                ..
            }
        ));
        for req in [
            Request::CreateSurface {
                queued_before: 0,
                new_id: oid(2),
                version: 2,
            },
            Request::CreateAppView {
                queued_before: 0,
                new_id: oid(3),
                surface: oid(2),
                version: 2,
            },
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Clipboard.number(),
                version: 1,
                new_id: oid(4),
            },
        ] {
            let (rep, evs) =
                send_call_and_drain(&mut client, ctrl, ObjectId::SESSION, req, &mut taken);
            assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
            setup_events.extend(evs);
        }
        (client, taken, setup_events)
    }

    // Server #1 (epoch 1): seal max-bound 4096 B + 8x64 B snapshot over HostServerTransport,
    // verify SnapshotData arrives before Reply(Ok), then stop server #1 cleanly.
    let sock1 = short_socket_path("cb_s14_s1");
    let ctrl1 = short_socket_path("cb_s14_c1");
    let _g1 = SocketGuard::with_extra(sock1.clone(), ctrl1.clone());
    _g1.unlink_now();

    let (mut child1, mut ctrl_stream1) = spawn_v2_server(&sock1, &ctrl1, 1);
    let (mut client1, mut taken1, _) = setup_focused_client(&sock1, &mut ctrl_stream1);

    let mut max_types = ClipboardTypeList::new();
    let mut last_tag = ClipboardTypeTag::EMPTY;
    for i in 0..MAX_CLIPBOARD_TYPES {
        let mut raw = [b'a'; MAX_CLIPBOARD_TYPE_LEN];
        raw[0] = b'0' + (i as u8);
        let t = ClipboardTypeTag::from_utf8_bytes(&raw).unwrap();
        max_types.push(t).unwrap();
        last_tag = t;
    }
    let max_payload = ClipboardPayload::from_slice(&[0xCD_u8; MAX_CLIPBOARD_BYTES]).unwrap();

    let (rep, evs) = send_call_and_drain(
        &mut client1,
        &mut ctrl_stream1,
        oid(4),
        Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            types: max_types,
            payload: max_payload,
        },
        &mut taken1,
    );
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    assert!(evs.iter().any(|e| matches!(
        decode_with_interface(e, InterfaceId::Clipboard, 1, Direction::Event),
        Ok((
            _,
            Message::Event(Event::ClipboardOfferAvailable { version: 1, .. })
        ))
    )));

    let (rep, evs) = send_call_and_drain(
        &mut client1,
        &mut ctrl_stream1,
        oid(4),
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            expected_version: 1,
            wanted_type: last_tag,
        },
        &mut taken1,
    );
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    assert_eq!(evs.len(), 1);
    assert!(matches!(
        decode_with_interface(&evs[0], InterfaceId::Clipboard, 1, Direction::Event),
        Ok((_, Message::Event(Event::ClipboardSnapshotData {
            version: 1,
            type_tag,
            payload,
        }))) if type_tag == last_tag && payload == max_payload
    ));

    #[cfg(feature = "call-probes")]
    {
        ctrl_stream1.write_all(&[CMD_GET_PROBES]).unwrap();
        let mut hdr = [0_u8; 5];
        ctrl_stream1.read_exact(&mut hdr).unwrap();
        assert_eq!(hdr[0], 0);
        let count = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        let mut probes = Vec::with_capacity(count);
        for _ in 0..count {
            let mut len_bytes = [0_u8; 4];
            ctrl_stream1.read_exact(&mut len_bytes).unwrap();
            let len = u32::from_le_bytes(len_bytes) as usize;
            let mut buf = vec![0_u8; len];
            if len > 0 {
                ctrl_stream1.read_exact(&mut buf).unwrap();
            }
            probes.push(String::from_utf8(buf).unwrap());
        }
        assert!(
            probes.iter().any(|l| l == "kosmo-clipboard::step"),
            "expected kosmo-clipboard::step in CMD_GET_PROBES, got: {probes:?}"
        );
    }
    let _ = CMD_GET_PROBES;

    drop(client1);
    ctrl_stream1.write_all(&[CMD_STOP]).unwrap();
    let mut stop_reply = [0_u8; 1];
    ctrl_stream1.read_exact(&mut stop_reply).unwrap();
    assert_eq!(stop_reply[0], 0);
    assert!(child1.0.take().unwrap().wait().unwrap().success());

    // Server #2 (fresh process, higher epoch 2): clipboard must initialize completely empty.
    let sock2 = short_socket_path("cb_s14_s2");
    let ctrl2 = short_socket_path("cb_s14_c2");
    let _g2 = SocketGuard::with_extra(sock2.clone(), ctrl2.clone());
    _g2.unlink_now();

    let (mut child2, mut ctrl_stream2) = spawn_v2_server(&sock2, &ctrl2, 2);
    let (mut client2, mut taken2, setup_evs2) = setup_focused_client(&sock2, &mut ctrl_stream2);
    assert!(
        !setup_evs2.iter().any(|e| matches!(
            decode_with_interface(e, InterfaceId::Clipboard, 1, Direction::Event),
            Ok((
                _,
                Message::Event(Event::ClipboardOfferAvailable { version, .. })
            )) if version >= 1
        )),
        "restarted server must not emit ClipboardOfferAvailable(version >= 1) during setup"
    );

    let (rep, evs) = send_call_and_drain(
        &mut client2,
        &mut ctrl_stream2,
        oid(4),
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            expected_version: 0,
            wanted_type: last_tag,
        },
        &mut taken2,
    );
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    assert!(
        evs.is_empty(),
        "restarted server must deliver 0 SnapshotData events, got {}",
        evs.len()
    );

    drop(client2);
    ctrl_stream2.write_all(&[CMD_STOP]).unwrap();
    ctrl_stream2.read_exact(&mut stop_reply).unwrap();
    assert_eq!(stop_reply[0], 0);
    assert!(child2.0.take().unwrap().wait().unwrap().success());
}

// =========================================================================
// Clipboard ServerLoop deadline/timeout and backpressure ordering tests
// =========================================================================

#[allow(
    clippy::unwrap_used,
    reason = "test helper encoding v2 Request frames up to MAX_FRAME_V2"
)]
fn encode_req_v2(object: ObjectId, req: Request) -> Vec<u8> {
    let mut buf = [0_u8; MAX_FRAME_V2];
    let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
    buf[..len].to_vec()
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper building v2 headless ServerRunner with configurable transport"
)]
fn setup_v2_clipboard_runner(
    outbound_event_capacity: usize,
) -> (ServerRunner<FullscreenPolicy>, ConnId, ServerSessionId) {
    let mut base_config = ServerConfig::v0_v2(Epoch::new(1));
    base_config.output_width = 64;
    base_config.output_height = 64;
    let cfg = ServerLoopConfig {
        base_config,
        ..ServerLoopConfig::default()
    };
    let pt = PolicyTable::new(cfg.base_config.quotas).with_peer(
        PeerId(1),
        SessionRole::APPLICATION,
        None,
    );
    let host = HeadlessServerHost::new(
        vec![HeadlessDisplayDevice::new(DisplayDeviceConfig::new(64, 64))],
        vec![HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY)],
        HeadlessSessionTransport::with_capacities(C_R, outbound_event_capacity),
        HeadlessStopPort::default(),
    );
    let mut runner = ServerRunner::new(cfg, pt, FullscreenPolicy::new(64, 64), host).unwrap();
    let conn = runner.host_mut().transport_mut().connect_client(PeerId(1));

    for req in [
        Request::Hello {
            queued_before: 0,
            major: PROTOCOL_MAJOR,
            session_version: 2,
        },
        Request::CreateSurface {
            queued_before: 0,
            new_id: oid(2),
            version: 2,
        },
        Request::CreateAppView {
            queued_before: 0,
            new_id: oid(3),
            surface: oid(2),
            version: 2,
        },
        Request::Bind {
            queued_before: 0,
            interface: InterfaceId::Clipboard.number(),
            version: 1,
            new_id: oid(4),
        },
    ] {
        let frame = encode_req_v2(ObjectId::SESSION, req);
        runner
            .host_mut()
            .transport_mut()
            .client_send_call(conn, &frame, None)
            .unwrap();
    }
    runner.run_until_idle();
    let mut reply_count = 0_usize;
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .is_some()
    {
        reply_count += 1;
    }
    assert_eq!(reply_count, 4);
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    let _ = runner.step_round();
    let sid = runner.server_loop().core().open_session_ids()[0];
    (runner, conn, sid)
}

#[test]
#[allow(
    clippy::unwrap_used,
    reason = "integration test asserting ServerLoop::next_deadline and clipboard timeout"
)]
fn cb_server_loop_stalled_reader_timeout_and_next_deadline() {
    let (mut runner, conn, _sid) = setup_v2_clipboard_runner(OUTBOUND_EVENT_CAPACITY);
    let t0 = MonoTime::from_nanos(10_000_000_000);
    runner.advance_time(t0);

    let mut types = ClipboardTypeList::new();
    types
        .push(ClipboardTypeTag::from_str_checked("text/plain").unwrap())
        .unwrap();
    let set_frame = encode_req_v2(
        oid(4),
        Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            types,
            payload: ClipboardPayload::from_slice(b"stalled").unwrap(),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &set_frame, None)
        .unwrap();
    runner.run_until_idle();
    let rep = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .unwrap();
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    let _ = runner.step_round();

    // Issue ReadSnapshot at t0, read only the Reply, and stall on the event queue so
    // events_taken never advances.
    let read_frame = encode_req_v2(
        oid(4),
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            expected_version: 1,
            wanted_type: ClipboardTypeTag::from_str_checked("text/plain").unwrap(),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &read_frame, None)
        .unwrap();
    runner.run_until_idle();
    let rep = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .unwrap();
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    assert_eq!(runner.server_loop().core().clipboard_pending_reads(), 1);

    let expected_due = t0.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS);
    assert_eq!(
        runner.server_loop().next_deadline(t0),
        Some(expected_due),
        "ServerLoop::next_deadline must report the stalled clipboard read deadline"
    );

    // 1 ns before the deadline the stalled read must still remain pending.
    let just_before = t0.saturating_add_nanos(CLIPBOARD_DELIVERY_TIMEOUT_NS - 1);
    runner.host_mut().advance_now(just_before);
    let _ = runner.step_round();
    assert_eq!(runner.server_loop().core().clipboard_pending_reads(), 1);
    assert_eq!(
        runner.server_loop().next_deadline(just_before),
        Some(expected_due)
    );

    // Advancing to the deadline expires the stalled read through ServerLoop::step_round.
    runner.advance_time(expected_due);
    assert_eq!(runner.server_loop().core().clipboard_pending_reads(), 0);
    assert_eq!(runner.server_loop().next_deadline(expected_due), None);
}

#[test]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test verifying SnapshotData strictly precedes Reply(Ok) under backpressure"
)]
fn cb_backpressure_snapshot_data_strictly_precedes_reply() {
    // (a) ServerLoop + HeadlessSessionTransport: outbound queue full (QueueFull) defers
    //     Reply(Ok) until SnapshotData is posted into the transport outbound queue.
    let (mut runner, conn, sid) = setup_v2_clipboard_runner(4);
    let mut types = ClipboardTypeList::new();
    types
        .push(ClipboardTypeTag::from_str_checked("text/plain").unwrap())
        .unwrap();
    let set_frame = encode_req_v2(
        oid(4),
        Request::ClipboardSetSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            types,
            payload: ClipboardPayload::from_slice(b"backpressure").unwrap(),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &set_frame, None)
        .unwrap();
    runner.run_until_idle();
    let rep = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .unwrap();
    assert_eq!(decode_reply(&rep), (ReplyStatus::Ok, 0));
    while runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .is_some()
    {}
    let _ = runner.step_round();

    // Fill the 4-slot transport outbound event queue completely with ordinary Pings.
    for _ in 0..4 {
        assert!(runner.server_loop_mut().core_mut().send_ping(sid));
    }
    let _ = runner.step_round();
    assert_eq!(runner.host().transport().outbound_queued_len(conn), 4);

    // Dispatch ReadSnapshot while transport outbound queue is full -> SnapshotData cannot
    // be posted yet, so ServerLoop MUST defer Reply(Ok).
    let read_frame = encode_req_v2(
        oid(4),
        Request::ClipboardReadSnapshot {
            queued_before: 0,
            focus_surface: oid(2),
            input_serial: 0,
            expected_version: 1,
            wanted_type: ClipboardTypeTag::from_str_checked("text/plain").unwrap(),
        },
    );
    runner
        .host_mut()
        .transport_mut()
        .client_send_call(conn, &read_frame, None)
        .unwrap();
    let _ = runner.step_round();
    assert!(
        runner
            .server_loop()
            .core()
            .session_has_queued_clipboard_delivery(sid),
        "SnapshotData must remain queued in ServerCore while transport is full"
    );
    assert!(
        runner
            .host_mut()
            .transport_mut()
            .client_recv_reply(conn)
            .is_none(),
        "Reply(Ok) must NOT be delivered before SnapshotData is posted"
    );

    // Client drains 1 Ping, freeing 1 transport slot; stepping flushes SnapshotData FIRST
    // and then releases the deferred Reply(Ok).
    let first_ping = runner
        .host_mut()
        .transport_mut()
        .client_recv_event(conn)
        .expect("first Ping");
    assert!(matches!(
        decode_evt(&first_ping, InterfaceId::Session),
        Event::Ping { .. }
    ));
    let _ = runner.step_round();

    assert!(
        !runner
            .server_loop()
            .core()
            .session_has_queued_clipboard_delivery(sid)
    );
    let mut saw_snapshot = false;
    while let Some(raw) = runner.host_mut().transport_mut().client_recv_event(conn) {
        if let Ok((_, Message::Event(Event::ClipboardSnapshotData { payload, .. }))) =
            decode_with_interface(&raw, InterfaceId::Clipboard, 1, Direction::Event)
        {
            assert_eq!(payload.as_slice(), b"backpressure");
            saw_snapshot = true;
        }
    }
    assert!(
        saw_snapshot,
        "SnapshotData must have been posted to transport before Reply(Ok)"
    );
    let deferred_rep = runner
        .host_mut()
        .transport_mut()
        .client_recv_reply(conn)
        .expect("deferred Reply(Ok)");
    assert_eq!(decode_reply(&deferred_rep), (ReplyStatus::Ok, 0));
    let _ = runner.step_round();
    assert_eq!(runner.server_loop().core().clipboard_pending_reads(), 0);

    // (b) HostServerTransport under real AF_UNIX EAGAIN backpressure: KIND_EVENT frames
    //     posted before reply() MUST appear strictly before KIND_REPLY on the wire.
    {
        use std::io::Read as _;
        use std::time::{Duration, Instant};

        let sock_bp = short_socket_path("cb_bp_host");
        let _guard_bp = SocketGuard::new(&sock_bp);
        let mut htransport = HostServerTransport::bind(&sock_bp).unwrap();
        let mut client = UnixStream::connect(&sock_bp).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let hconn = loop {
            let _ = htransport.poll_nonblocking();
            if let Some(acc) = htransport.accept() {
                break acc.conn;
            }
            assert!(Instant::now() < deadline, "timed out accepting bp client");
            std::thread::yield_now();
        };

        // Push 48 x 8192 B filler events (384 KiB, well above macOS/Linux AF_UNIX buffers
        // and below OUTBOUND_EVENT_CAPACITY = 98) so subsequent events queue behind EAGAIN.
        let filler = [0xEE_u8; MAX_FRAME_V2];
        for _ in 0..48 {
            assert!(htransport.post(hconn, &filler).is_ok());
        }
        let snap_marker = b"SNAPSHOT_BEFORE_REPLY";
        let reply_marker = b"REPLY_AFTER_SNAPSHOT";
        assert!(htransport.post(hconn, snap_marker).is_ok());
        assert!(htransport.reply(hconn, reply_marker).is_ok());

        // Drain wire frames on a reader thread while polling HostServerTransport.
        let reader = std::thread::spawn(move || {
            let mut order: Vec<(u8, Vec<u8>)> = Vec::new();
            loop {
                let mut hdr = [0_u8; TRANSPORT_HEADER_LEN];
                client.read_exact(&mut hdr).unwrap();
                let kind = hdr[0];
                let len = u16::from_le_bytes([hdr[2], hdr[3]]) as usize;
                let mut body = vec![0_u8; len];
                if len > 0 {
                    client.read_exact(&mut body).unwrap();
                }
                let is_reply = kind == 4;
                if is_reply || body == snap_marker {
                    order.push((kind, body));
                }
                if is_reply {
                    break;
                }
            }
            order
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while !reader.is_finished() {
            let _ = htransport.poll_nonblocking();
            assert!(Instant::now() < deadline, "timed out draining bp socket");
            std::thread::yield_now();
        }
        let observed = reader.join().unwrap();
        assert_eq!(
            observed,
            vec![(5, snap_marker.to_vec()), (4, reply_marker.to_vec())],
            "KIND_EVENT SnapshotData must strictly precede KIND_REPLY under AF_UNIX EAGAIN"
        );
    }
}
