//! Deterministic integration tests for server frame scheduling across three
//! synchronization sources, bounded per-client frame credits, per-commit
//! presentation feedback, outbound overflow liveness, host no-hardware-fact
//! guarantees, and the three server trace points.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use kosmo_proto::{
    C_E, DamageRectList, Event, InterfaceId, Message, ObjectId, RawDamageRect, ReplyStatus,
    Request, ServerConfig, SessionQuotas, SessionRole, decode_event, encode_message_vec,
};
use kosmo_server::{
    DEFAULT_STOP_KEY, DisplayCapabilities, DisplayMode, HostFeedbackError, HostPresentationRecord,
    MAX_FRAME_CREDITS, OutputId, OutputInfo, PeerId, PixelFormatSet, PolicyTable,
    PresentationHardwareFlags, SERVER_TRACE_POINTS, ServerHost, ServerLoop, ServerLoopConfig,
    SyncSourceKind, TraceOutcome, TracePointKind, TransformSet,
};
use kosmo_server_headless::{
    CommitTimingMode, DisplayDeviceConfig, HeadlessDisplayDevice, HeadlessInputDevice,
    HeadlessMemory, HeadlessServerHost, HeadlessSessionTransport, HeadlessStopPort,
};
use kosmo_types::{Epoch, HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody};
use kosmo_wm::{
    NoopPolicy, PolicyDecision, PolicyEvent, PolicyLayer, PolicyOutputId, PolicyRect,
    PolicySessionId, PolicyViewId, WindowPolicy,
};
use sha2::{Digest, Sha256};

const PERIOD_NS: u64 = 16_666_667; // 60 Hz

/// Simple multi-output policy placing each application view on `session_idx % outputs`.
#[derive(Clone, Debug, Default)]
struct MultiOutputPolicy {
    outputs: Vec<(PolicyOutputId, u32, u32)>,
    next_out: usize,
    views: Vec<PolicyViewId>,
}

impl WindowPolicy for MultiOutputPolicy {
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>) {
        match event {
            PolicyEvent::OutputConfigured {
                output,
                width,
                height,
            } => {
                self.outputs.push((output, width, height));
            }
            PolicyEvent::ViewCreated { view, .. } => {
                if self.outputs.is_empty() {
                    return;
                }
                let (output, width, height) = self.outputs[self.next_out % self.outputs.len()];
                self.next_out += 1;
                self.views.push(view);
                out.push(PolicyDecision::Place {
                    view,
                    output,
                    layer: PolicyLayer::Application,
                    rect: PolicyRect {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                });
                out.push(PolicyDecision::SetFocus { view: Some(view) });
            }
            PolicyEvent::ViewDestroyed { view, .. } => {
                self.views.retain(|&v| v != view);
            }
            _ => {}
        }
    }
}

/// Minimal test client helper driving raw protocol frames over `HeadlessSessionTransport`.
struct TestClient {
    conn: kosmo_server::ConnId,
    next_id: u32,
    queued_sent: u64,
    table: kosmo_proto::ObjectTable,
    events: Vec<(ObjectId, Event)>,
    raw_events: Vec<Vec<u8>>,
}

impl TestClient {
    fn connect(
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        peer: PeerId,
        session_version: u32,
    ) -> Self {
        let conn = host.transport_mut().connect_client(peer);
        let mut client = Self {
            conn,
            next_id: 2,
            queued_sent: 0,
            table: kosmo_proto::ObjectTable::new_connected(),
            events: Vec::new(),
            raw_events: Vec::new(),
        };
        let reply = client.call(
            host,
            server,
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: 0,
                session_version,
            },
            None,
        );
        match reply {
            Event::Welcome {
                session_version: negotiated,
                ..
            } => {
                client.table.set_session_version(negotiated).unwrap();
            }
            other => panic!("expected Welcome, got {other:?}"),
        }
        client
    }

    fn alloc_id(&mut self) -> ObjectId {
        let id = ObjectId::new(self.next_id).unwrap();
        self.next_id += 1;
        id
    }

    fn call(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        obj: ObjectId,
        req: Request,
        mem: Option<&[u8]>,
    ) -> Event {
        let bytes = encode_message_vec(obj, &Message::Request(req)).expect("encode call");
        host.transport_mut()
            .client_send_call(self.conn, &bytes, mem)
            .expect("send call");
        for _ in 0..16 {
            let _ = server.step_round(host);
            if let Some(reply_bytes) = host.transport_mut().client_recv_reply(self.conn) {
                let dec = decode_event(&reply_bytes, &self.table).expect("decode reply");
                return dec.event;
            }
        }
        panic!("call did not receive reply");
    }

    fn send_queued(&mut self, host: &mut HeadlessServerHost, obj: ObjectId, req: Request) {
        let bytes = encode_message_vec(obj, &Message::Request(req)).expect("encode queued");
        host.transport_mut()
            .client_send_queued(self.conn, &bytes)
            .expect("send queued");
        self.queued_sent += 1;
    }

    fn drain_events(&mut self, host: &mut HeadlessServerHost) {
        while let Some(raw) = host.transport_mut().client_recv_event(self.conn) {
            let dec = decode_event(&raw, &self.table).expect("decode event");
            if matches!(
                dec.event,
                Event::PresentationPresented { .. } | Event::PresentationDiscarded { .. }
            ) {
                self.table.remove(dec.object);
            }
            self.raw_events.push(raw);
            self.events.push((dec.object, dec.event));
        }
    }

    fn create_surface(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        version: u32,
    ) -> ObjectId {
        let id = self.alloc_id();
        let reply = self.call(
            host,
            server,
            ObjectId::SESSION,
            Request::CreateSurface {
                queued_before: self.queued_sent,
                new_id: id,
                version,
            },
            None,
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(id, InterfaceId::Surface, version)
            .unwrap();
        id
    }

    fn create_buffer(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        width: u32,
        height: u32,
        fill_rgba: [u8; 4],
    ) -> ObjectId {
        let id = self.alloc_id();
        let stride = width * 4;
        let mut pixels = Vec::with_capacity((stride * height) as usize);
        for _ in 0..(width * height) {
            pixels.extend_from_slice(&fill_rgba);
        }
        let reply = self.call(
            host,
            server,
            ObjectId::SESSION,
            Request::CreateBuffer {
                queued_before: self.queued_sent,
                new_id: id,
                version: 1,
                width,
                height,
                stride,
                format: PixelFormat::Rgba8Premul,
            },
            Some(&pixels),
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(id, InterfaceId::Buffer, 1)
            .unwrap();
        id
    }

    fn create_app_view(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        surface: ObjectId,
    ) -> ObjectId {
        let id = self.alloc_id();
        let reply = self.call(
            host,
            server,
            ObjectId::SESSION,
            Request::CreateAppView {
                queued_before: self.queued_sent,
                new_id: id,
                version: 1,
                surface,
            },
            None,
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(id, InterfaceId::AppView, 1)
            .unwrap();
        id
    }

    fn bind_seat_and_keyboard(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        kb_version: u32,
    ) -> ObjectId {
        let seat = self.alloc_id();
        assert!(matches!(
            self.call(
                host,
                server,
                ObjectId::SESSION,
                Request::Bind {
                    queued_before: self.queued_sent,
                    interface: InterfaceId::Seat.number(),
                    version: 1,
                    new_id: seat,
                },
                None
            ),
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(seat, InterfaceId::Seat, 1)
            .unwrap();
        let kb = self.alloc_id();
        assert!(matches!(
            self.call(
                host,
                server,
                seat,
                Request::SeatGetKeyboard {
                    queued_before: self.queued_sent,
                    new_id: kb,
                    version: kb_version,
                },
                None
            ),
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(kb, InterfaceId::Keyboard, kb_version)
            .unwrap();
        kb
    }

    fn request_frame(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        surface: ObjectId,
    ) -> ObjectId {
        let fc = self.alloc_id();
        let reply = self.call(
            host,
            server,
            surface,
            Request::SurfaceRequestFrame {
                queued_before: self.queued_sent,
                new_id: fc,
                version: 1,
            },
            None,
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(fc, InterfaceId::FrameCredit, 1)
            .unwrap();
        fc
    }

    fn bind_session_frame_credit(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
    ) -> ObjectId {
        let fc = self.alloc_id();
        let reply = self.call(
            host,
            server,
            ObjectId::SESSION,
            Request::Bind {
                queued_before: self.queued_sent,
                interface: InterfaceId::FrameCredit.number(),
                version: 1,
                new_id: fc,
            },
            None,
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(fc, InterfaceId::FrameCredit, 1)
            .unwrap();
        fc
    }

    fn request_feedback(
        &mut self,
        host: &mut HeadlessServerHost,
        server: &mut ServerLoop<impl WindowPolicy, HeadlessMemory>,
        surface: ObjectId,
        commit_seq: u64,
    ) -> ObjectId {
        let fb = self.alloc_id();
        let reply = self.call(
            host,
            server,
            surface,
            Request::SurfaceRequestFeedback {
                queued_before: self.queued_sent,
                new_id: fb,
                version: 1,
                commit_seq,
            },
            None,
        );
        assert!(matches!(
            reply,
            Event::Reply {
                status: ReplyStatus::Ok,
                ..
            }
        ));
        self.table
            .insert_client(fb, InterfaceId::PresentationFeedback, 1)
            .unwrap();
        fb
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "test helper mirrors Surface.CommitV2 wire arguments"
    )]
    fn commit_v2(
        &mut self,
        host: &mut HeadlessServerHost,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        width: u32,
        height: u32,
        trace: u64,
    ) {
        let mut damage = DamageRectList::new();
        damage
            .push(RawDamageRect {
                x: 0,
                y: 0,
                width,
                height,
            })
            .unwrap();
        self.send_queued(
            host,
            surface,
            Request::SurfaceCommitV2 {
                seq,
                buffer,
                damage,
                trace,
            },
        );
    }

    fn commit_v1(
        &mut self,
        host: &mut HeadlessServerHost,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        width: u32,
        height: u32,
    ) {
        let mut damage = DamageRectList::new();
        damage
            .push(RawDamageRect {
                x: 0,
                y: 0,
                width,
                height,
            })
            .unwrap();
        self.send_queued(
            host,
            surface,
            Request::SurfaceCommit {
                seq,
                buffer,
                damage,
            },
        );
    }

    fn feedbacks(&self) -> Vec<(ObjectId, Event)> {
        self.events
            .iter()
            .filter(|(_, ev)| {
                matches!(
                    ev,
                    Event::PresentationPresented { .. } | Event::PresentationDiscarded { .. }
                )
            })
            .copied()
            .collect()
    }

    fn frame_credits(&self) -> Vec<(ObjectId, u64, u64)> {
        self.events
            .iter()
            .filter_map(|&(obj, ev)| match ev {
                Event::FrameCredit {
                    target_time,
                    interval_ns,
                } => Some((obj, target_time, interval_ns)),
                _ => None,
            })
            .collect()
    }

    fn released_seqs(&self) -> Vec<u64> {
        self.events
            .iter()
            .filter_map(|&(_, ev)| match ev {
                Event::BufferReleased { commit_seq } => Some(commit_seq),
                _ => None,
            })
            .collect()
    }
}

fn default_policy_table() -> PolicyTable {
    let mut table = PolicyTable::new(SessionQuotas {
        max_surfaces: 16,
        max_views: 8,
        max_buffers: 32,
        max_buffer_bytes: 16 * 1024 * 1024,
    });
    for id in 1..=16 {
        table = table.with_peer(PeerId(id), SessionRole::APPLICATION, None);
    }
    table
}

fn single_output_setup(
    display_cfg: DisplayDeviceConfig,
    sync_source: SyncSourceKind,
    sync_gated: bool,
) -> (
    HeadlessServerHost,
    ServerLoop<MultiOutputPolicy, HeadlessMemory>,
) {
    let mut host = HeadlessServerHost::with_display_config(display_cfg, DEFAULT_STOP_KEY);
    let mut cfg = ServerLoopConfig::default().with_frame_scheduling(sync_source, sync_gated);
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    let server = ServerLoop::new(
        cfg,
        default_policy_table(),
        MultiOutputPolicy::default(),
        &mut host,
    )
    .expect("create server");
    (host, server)
}

fn three_output_host(timing: CommitTimingMode) -> HeadlessServerHost {
    let make_out = |id: u32| OutputInfo {
        id: OutputId(id),
        mode: DisplayMode {
            width: 32,
            height: 24,
            refresh_mhz: 60_000,
        },
        formats: PixelFormatSet::ALL,
        transforms: TransformSet::IDENTITY,
    };
    let disp_vblank = HeadlessDisplayDevice::new(DisplayDeviceConfig {
        epoch: kosmo_server::DeviceEpoch::new(1).unwrap(),
        capabilities: DisplayCapabilities {
            vblank: true,
            released: true,
            max_scanouts: 2,
            panel_power: true,
        },
        outputs: vec![make_out(0)],
        commit_timing: timing,
    });
    let disp_te = HeadlessDisplayDevice::new(DisplayDeviceConfig {
        epoch: kosmo_server::DeviceEpoch::new(1).unwrap(),
        capabilities: DisplayCapabilities {
            vblank: false,
            released: true,
            max_scanouts: 2,
            panel_power: true,
        },
        outputs: vec![make_out(1)],
        commit_timing: timing,
    });
    let disp_sw = HeadlessDisplayDevice::new(DisplayDeviceConfig {
        epoch: kosmo_server::DeviceEpoch::new(1).unwrap(),
        capabilities: DisplayCapabilities::SUBSET_PROFILE,
        outputs: vec![make_out(2)],
        commit_timing: timing,
    });
    HeadlessServerHost::new(
        vec![disp_vblank, disp_te, disp_sw],
        vec![HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY)],
        HeadlessSessionTransport::new(),
        HeadlessStopPort::new(16),
    )
}

#[test]
fn sync_source_vblank_paces_commits_single_in_flight_and_idle_zero_frames() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, true);

    assert_eq!(server.output_sync_source(0), Some(SyncSourceKind::Vblank));

    // Idle: zero commits and no scheduled deadline.
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 0);
    assert_eq!(server.next_deadline(host.now()), None);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [10, 20, 30, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [40, 50, 60, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _fc = client.request_frame(&mut host, &mut server, surf);

    // Emit initial vblank at t = 10 ms -> grants 1 credit and sets compose deadline.
    host.advance_now(MonoTime::from_nanos(10_000_000));
    host.displays_mut()[0].emit_vblank(OutputId(0));
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(client.frame_credits().len(), 1);
    assert_eq!(host.displays()[0].commit_call_count(), 0);

    // Client commits before vblank compose deadline (~23.666 ms): must wait for deadline.
    let fb1 = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 0);
    let deadline = server
        .next_deadline(host.now())
        .expect("vblank compose deadline must be scheduled");
    assert!(deadline > host.now());

    // Advance clock to compose deadline -> exactly 1 in-flight commit starts.
    host.advance_now(deadline);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 1);
    assert!(server.output_has_in_flight_commit(0));

    // Grant another credit and submit commit 2 while commit 1 is still in flight:
    // per-output single in-flight invariant holds (commit count stays 1).
    host.advance_now(MonoTime::from_nanos(26_666_667));
    host.displays_mut()[0].emit_vblank(OutputId(0));
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    let _fb2 = client.request_feedback(&mut host, &mut server, surf, 2);
    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 0);
    host.advance_now(MonoTime::from_nanos(41_000_000));
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 1);

    // Complete commit 1 -> fb1 receives Presented, then commit 2 enters device commit.
    let c1 = host.displays_mut()[0].complete_commit(OutputId(0), None);
    assert!(c1.is_some());
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(
        client.feedbacks().iter().any(|&(obj, ev)| obj == fb1
            && matches!(ev, Event::PresentationPresented { commit_seq: 1, .. }))
    );
    assert_eq!(host.displays()[0].commit_call_count(), 2);

    // Complete commit 2 -> returns to idle with 0 further frames.
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
    assert!(!server.output_has_in_flight_commit(0));
    host.advance_now(MonoTime::from_nanos(100_000_000));
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 2);
}

#[test]
fn sync_source_te_signal_gates_commits_to_transfer_window_and_idle_zero_frames() {
    let cfg = DisplayDeviceConfig::new(32, 24)
        .with_capabilities(DisplayCapabilities {
            vblank: false,
            released: true,
            max_scanouts: 2,
            panel_power: true,
        })
        .with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::default_te(), true);

    // Idle: zero commits.
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 0);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [1, 2, 3, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [4, 5, 6, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _fc = client.request_frame(&mut host, &mut server, surf);

    // First TE pulse at t = 10 ms grants 1 credit and opens 4 ms window [10 ms, 14 ms]
    // (consuming the initial layout placement frame on the deferred display).
    host.advance_now(MonoTime::from_nanos(10_000_000));
    assert_eq!(server.notify_te_pulse(0, host.now()), 1);
    server.run_until_idle(&mut host, 16);
    if host.displays()[0].in_flight_commit(OutputId(0)).is_some() {
        let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
        server.run_until_idle(&mut host, 16);
    }
    client.drain_events(&mut host);
    let baseline_commits = host.displays()[0].commit_call_count();

    // Advance past TE transfer window (t = 15 ms) BEFORE committing:
    // commit 1 must NOT push to panel until the next TE pulse.
    host.advance_now(MonoTime::from_nanos(15_000_000));
    let fb1 = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits);

    // Next TE pulse at t = 26.666 ms opens window -> commit 1 pushes immediately (single in-flight).
    host.advance_now(MonoTime::from_nanos(26_666_667));
    assert_eq!(server.notify_te_pulse(0, host.now()), 1);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 1);
    assert!(server.output_has_in_flight_commit(0));

    // Complete commit 1; commit 2 submitted in same window after consumption must wait for next TE.
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(
        client.feedbacks().iter().any(|&(obj, ev)| obj == fb1
            && matches!(ev, Event::PresentationPresented { commit_seq: 1, .. }))
    );

    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 1);

    // Third TE pulse pushes commit 2.
    host.advance_now(MonoTime::from_nanos(43_333_334));
    let _ = server.notify_te_pulse(0, host.now());
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
}

#[test]
fn sync_source_software_timer_paces_via_injected_clock_and_idle_zero_frames() {
    let cfg = DisplayDeviceConfig::subset(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::SoftwareTimer, true);

    // Idle: 0 commits and no timer deadline.
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 0);
    assert_eq!(server.next_deadline(host.now()), None);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [20, 40, 60, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [80, 90, 100, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _fc = client.request_frame(&mut host, &mut server, surf);

    // Initial placement consumed the t = 0 slot and armed next_due at PERIOD_NS.
    server.run_until_idle(&mut host, 16);
    if host.displays()[0].in_flight_commit(OutputId(0)).is_some() {
        let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
        server.run_until_idle(&mut host, 16);
    }
    client.drain_events(&mut host);
    let next_due = server
        .next_deadline(host.now())
        .expect("software timer deadline armed");
    assert_eq!(next_due, MonoTime::from_nanos(PERIOD_NS));
    let baseline_commits = host.displays()[0].commit_call_count();

    // Advance clock to next_due -> grants credit 1 and opens timer slot.
    host.advance_now(next_due);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(client.frame_credits().len(), 1);

    // Commit 1 pushes immediately on the open timer slot (single in-flight).
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 1);
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);

    // Advance clock to 2 * PERIOD_NS -> grants credit 2 and opens next timer slot.
    host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(client.frame_credits().len(), 2);

    // Commit 2 pushes on the second timer slot; complete it.
    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);

    // Advance across two idle periods until credits saturate at MAX_FRAME_CREDITS (2).
    for step in 3..=(2 + u64::from(MAX_FRAME_CREDITS)) {
        host.advance_now(MonoTime::from_nanos(step * PERIOD_NS));
        server.run_until_idle(&mut host, 16);
    }
    client.drain_events(&mut host);
    let saturated_credits = client.frame_credits().len();

    // Once credits are saturated and no damage is pending, software timer must disarm
    // cleanly: next_deadline returns None (true zero wakeups when idle) and no redundant
    // FrameCredit events or device commits occur on further clock ticks.
    assert_eq!(server.next_deadline(host.now()), None);
    host.advance_now(MonoTime::from_nanos(10 * PERIOD_NS));
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(server.next_deadline(host.now()), None);
    assert_eq!(client.frame_credits().len(), saturated_credits);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
}

#[test]
fn frame_credit_bounds_saturate_at_cap_and_reject_zero_credit_backpressure() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [11, 22, 33, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [44, 55, 66, 255]);
    let buf3 = client.create_buffer(&mut host, &mut server, 32, 24, [77, 88, 99, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let fc = client.request_frame(&mut host, &mut server, surf);

    // Newly created FrameCredit starts at 0 credits.
    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id();
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        0
    );

    // Zero-credit paced commit is rejected as backpressure (over-limit / zero balance)
    // and leaves composited scanout pixels and private copy state untouched.
    let baseline_commits = host.displays()[0].commit_call_count();
    let baseline_scanout = host.displays()[0]
        .committed_scanout(OutputId(0))
        .map(|(_, bytes)| bytes.to_vec());
    let baseline_private_bytes = server.core().private_copy_bytes();
    let fb0 = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(!server.core().session(sess_id).unwrap().is_closed());
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits);
    assert_eq!(
        host.displays()[0]
            .committed_scanout(OutputId(0))
            .map(|(_, bytes)| bytes.to_vec()),
        baseline_scanout,
        "zero-credit rejected commit must leave scene scanout untouched"
    );
    assert_eq!(server.core().private_copy_bytes(), baseline_private_bytes);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .rejected_zero_credit_commits(),
        1
    );
    assert_eq!(client.released_seqs(), vec![1]);
    assert_eq!(
        client.feedbacks(),
        vec![(
            fb0,
            Event::PresentationDiscarded {
                commit_seq: 1,
                trace: 0,
            }
        )]
    );

    // Deliver MAX_FRAME_CREDITS + 2 (4) vblanks -> saturates at MAX_FRAME_CREDITS (2)
    // and emits exactly MAX_FRAME_CREDITS wire Credit events (no redundant events at cap).
    for i in 1..=(MAX_FRAME_CREDITS + 2) {
        host.advance_now(MonoTime::from_nanos(u64::from(i) * PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        server.run_until_idle(&mut host, 16);
    }
    client.drain_events(&mut host);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        MAX_FRAME_CREDITS
    );
    assert_eq!(client.frame_credits().len(), MAX_FRAME_CREDITS as usize);

    // Exactly MAX_FRAME_CREDITS (2) paced commits succeed and consume credits down to 0.
    let fb1 = client.request_feedback(&mut host, &mut server, surf, 2);
    client.commit_v2(&mut host, surf, 2, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    let fb2 = client.request_feedback(&mut host, &mut server, surf, 3);
    client.commit_v2(&mut host, surf, 3, buf2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        0
    );
    assert!(
        client.feedbacks().iter().any(|&(obj, ev)| obj == fb1
            && matches!(ev, Event::PresentationPresented { commit_seq: 2, .. }))
    );
    assert!(
        client.feedbacks().iter().any(|&(obj, ev)| obj == fb2
            && matches!(ev, Event::PresentationPresented { commit_seq: 3, .. }))
    );

    // Next paced commit at 0 credits is rejected again without closing the session.
    let fb3 = client.request_feedback(&mut host, &mut server, surf, 4);
    client.commit_v2(&mut host, surf, 4, buf3, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
    assert!(!server.core().session(sess_id).unwrap().is_closed());
    assert!(
        client.feedbacks().iter().any(|&(obj, ev)| obj == fb3
            && matches!(ev, Event::PresentationDiscarded { commit_seq: 4, .. }))
    );

    // Creating multiple FrameCredit objects on the same surface (plus session-wide Bind(15))
    // must NOT multiply the per-surface ceiling beyond MAX_FRAME_CREDITS (2):
    // per_surface + session_credits <= 2, wire Credit count <= 2, and 3rd trace==0 commit rejects.
    let credits_before_mix = client.frame_credits().len();
    let fc_extra = client.request_frame(&mut host, &mut server, surf);
    let session_fc = client.bind_session_frame_credit(&mut host, &mut server);
    for i in 1..=6_u64 {
        host.advance_now(MonoTime::from_nanos((10 + i) * PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        server.run_until_idle(&mut host, 16);
    }
    client.drain_events(&mut host);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        MAX_FRAME_CREDITS,
        "multiple FrameCredit objects on one surface must share MAX_FRAME_CREDITS cap"
    );
    assert!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .total_frame_credits()
            <= MAX_FRAME_CREDITS,
        "per_surface + session_credits must stay <= MAX_FRAME_CREDITS"
    );
    assert!(
        client.frame_credits().len() - credits_before_mix <= MAX_FRAME_CREDITS as usize,
        "wire FrameCredit events emitted while idle must not exceed MAX_FRAME_CREDITS"
    );

    // Exactly 2 trace==0 commits succeed, and the 3rd is rejected by zero-credit backpressure.
    let commits_before_mix = host.displays()[0].commit_call_count();
    let fb_m1 = client.request_feedback(&mut host, &mut server, surf, 5);
    client.commit_v2(&mut host, surf, 5, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    let fb_m2 = client.request_feedback(&mut host, &mut server, surf, 6);
    client.commit_v2(&mut host, surf, 6, buf2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    let fb_m3 = client.request_feedback(&mut host, &mut server, surf, 7);
    client.commit_v2(&mut host, surf, 7, buf3, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(
        host.displays()[0].commit_call_count(),
        commits_before_mix + 2
    );
    assert!(client.feedbacks().iter().any(|&(obj, ev)| obj == fb_m1
        && matches!(ev, Event::PresentationPresented { commit_seq: 5, .. })));
    assert!(client.feedbacks().iter().any(|&(obj, ev)| obj == fb_m2
        && matches!(ev, Event::PresentationPresented { commit_seq: 6, .. })));
    assert!(client.feedbacks().iter().any(|&(obj, ev)| obj == fb_m3
        && matches!(ev, Event::PresentationDiscarded { commit_seq: 7, .. })));

    // Destroying all FrameCredit objects zeroes live count and credits cleanly.
    client.send_queued(&mut host, fc, Request::FrameCreditDestroy);
    client.send_queued(&mut host, fc_extra, Request::FrameCreditDestroy);
    client.send_queued(&mut host, session_fc, Request::FrameCreditDestroy);
    server.run_until_idle(&mut host, 16);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_frame_credit_count(),
        0
    );
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .total_frame_credits(),
        0
    );

    // Fresh session-wide Session.Bind(15) starts at 0 credits and enforces zero-credit backpressure.
    let _session_fc2 = client.bind_session_frame_credit(&mut host, &mut server);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        0
    );
    client.commit_v2(&mut host, surf, 8, buf3, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(
        host.displays()[0].commit_call_count(),
        commits_before_mix + 2
    );

    // Malformed commit (seq == 0) at 0 credits MUST still trigger a protocol violation rather
    // than being silently swallowed by zero-credit backpressure.
    client.commit_v2(&mut host, surf, 0, buf3, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(
        client
            .events
            .iter()
            .any(|&(_, ev)| matches!(ev, Event::Violation { .. })),
        "malformed seq==0 commit at 0 credits must still emit Violation"
    );

    // Teardown zeroes credits, feedbacks, and client memories.
    host.transport_mut().client_disconnect(client.conn);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.transport().live_memory_count(), 0);
    assert_eq!(server.core().private_copy_bytes(), 0);
    assert_eq!(server.core().retained_session_count(), 0);
}

#[test]
fn input_triggered_redraw_prioritized_and_unpaced_surfaces_keep_baseline() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, true);

    // Client A: v1 unpaced surface (no FrameCredit) — commits without credit gating.
    let mut client_v1 = TestClient::connect(&mut host, &mut server, PeerId(1), 1);
    let s1 = client_v1.create_surface(&mut host, &mut server, 1);
    let b1 = client_v1.create_buffer(&mut host, &mut server, 32, 24, [1, 1, 1, 255]);
    let _v1 = client_v1.create_app_view(&mut host, &mut server, s1);

    // Client B: v2 surface WITHOUT FrameCredit — also unpaced.
    let mut client_v2_unpaced = TestClient::connect(&mut host, &mut server, PeerId(2), 2);
    let s2 = client_v2_unpaced.create_surface(&mut host, &mut server, 2);
    let b2 = client_v2_unpaced.create_buffer(&mut host, &mut server, 32, 24, [2, 2, 2, 255]);
    let _v2 = client_v2_unpaced.create_app_view(&mut host, &mut server, s2);

    // Client C: v2 surface WITH live FrameCredit at 0 credits + v2 keyboard.
    let mut client_paced = TestClient::connect(&mut host, &mut server, PeerId(3), 2);
    let s3 = client_paced.create_surface(&mut host, &mut server, 2);
    let b3 = client_paced.create_buffer(&mut host, &mut server, 32, 24, [3, 3, 3, 255]);
    let _v3 = client_paced.create_app_view(&mut host, &mut server, s3);
    let _kb3 = client_paced.bind_seat_and_keyboard(&mut host, &mut server, 2);
    let _fc3 = client_paced.request_frame(&mut host, &mut server, s3);

    // Both v1 and v2 unpaced surfaces are NOT rejected for zero credits.
    client_v1.commit_v1(&mut host, s1, 1, b1, 32, 24);
    client_v2_unpaced.commit_v2(&mut host, s2, 1, b2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(
        server
            .core()
            .session_by_peer(PeerId(1))
            .unwrap()
            .rejected_zero_credit_commits(),
        0
    );
    assert_eq!(
        server
            .core()
            .session_by_peer(PeerId(2))
            .unwrap()
            .rejected_zero_credit_commits(),
        0
    );

    // Negative case: a client-forged non-zero trace (never routed by the server) at 0 credits
    // MUST still be rejected as zero-credit backpressure and MUST NOT set input_urgent.
    let fb_forged = client_paced.request_feedback(&mut host, &mut server, s3, 1);
    client_paced.commit_v2(&mut host, s3, 1, b3, 32, 24, 99_999);
    server.run_until_idle(&mut host, 16);
    client_paced.drain_events(&mut host);
    assert_eq!(host.displays()[0].commit_call_count(), 0);
    assert_eq!(
        server
            .core()
            .session_by_peer(PeerId(3))
            .unwrap()
            .rejected_zero_credit_commits(),
        1
    );
    assert!(
        client_paced
            .feedbacks()
            .iter()
            .any(|&(obj, ev)| obj == fb_forged
                && matches!(
                    ev,
                    Event::PresentationDiscarded {
                        commit_seq: 1,
                        trace: 99_999,
                    }
                ))
    );
    assert_eq!(client_paced.released_seqs(), vec![1]);

    // Inject a key event -> focused client_paced receives KeyboardKeyV2 with server-routed trace != 0.
    host.advance_now(MonoTime::from_nanos(5_000_000));
    let key_time = host.now();
    host.inputs_mut()[0].inject_record(InputRecord {
        time: key_time,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x04), // 'a'
            state: KeyState::Press,
        },
    });
    host.inputs_mut()[0].inject_record(InputRecord {
        time: key_time,
        body: RecordBody::PacketEnd,
    });
    server.run_until_idle(&mut host, 16);
    client_paced.drain_events(&mut host);
    let key_trace = client_paced
        .events
        .iter()
        .find_map(|&(_, ev)| match ev {
            Event::KeyboardKeyV2 { trace, .. } => Some(trace),
            _ => None,
        })
        .expect("v2 keyboard must receive traced key");
    assert_ne!(key_trace, 0);

    // Even with 0 animation credits and NO vblank emitted yet on sync_gated=true output,
    // the genuine server-routed input-triggered commit is accepted and commits immediately!
    let b3_next = client_paced.create_buffer(&mut host, &mut server, 32, 24, [9, 9, 9, 255]);
    let b3_third = client_paced.create_buffer(&mut host, &mut server, 32, 24, [12, 12, 12, 255]);
    let fb = client_paced.request_feedback(&mut host, &mut server, s3, 2);
    client_paced.commit_v2(&mut host, s3, 2, b3, 32, 24, key_trace);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 1);
    assert!(server.output_has_in_flight_commit(0));

    // While commit 2 is still in flight on the deferred display, inject two more key events
    // and submit two more input-triggered commits on the same surface:
    // (1) MAX_IN_FLIGHT_PER_OUTPUT == 1 is NEVER violated (commit count remains 1 while in flight);
    // (2) The two rapid input commits coalesce to the latest, discarding the earlier one!
    let mut extra_traces = Vec::new();
    for (usage, t_ns) in [(0x05_u16, 6_000_000_u64), (0x06_u16, 7_000_000_u64)] {
        host.advance_now(MonoTime::from_nanos(t_ns));
        let kt = host.now();
        host.inputs_mut()[0].inject_record(InputRecord {
            time: kt,
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, usage),
                state: KeyState::Press,
            },
        });
        host.inputs_mut()[0].inject_record(InputRecord {
            time: kt,
            body: RecordBody::PacketEnd,
        });
        server.run_until_idle(&mut host, 16);
        let prev_len = client_paced.events.len();
        client_paced.drain_events(&mut host);
        let tr = client_paced.events[prev_len..]
            .iter()
            .find_map(|&(_, ev)| match ev {
                Event::KeyboardKeyV2 { trace, .. } => Some(trace),
                _ => None,
            })
            .expect("extra traced key");
        extra_traces.push(tr);
    }
    let fb_c3 = client_paced.request_feedback(&mut host, &mut server, s3, 3);
    let fb_c4 = client_paced.request_feedback(&mut host, &mut server, s3, 4);
    client_paced.commit_v2(&mut host, s3, 3, b3_next, 32, 24, extra_traces[0]);
    client_paced.commit_v2(&mut host, s3, 4, b3_third, 32, 24, extra_traces[1]);
    server.run_until_idle(&mut host, 16);
    assert_eq!(
        host.displays()[0].commit_call_count(),
        1,
        "input-triggered redraw must not violate MAX_IN_FLIGHT_PER_OUTPUT = 1"
    );

    // Complete commit 2 -> coalesced commit 4 commits next (commit 3 was superseded & Discarded).
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 2);
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
    client_paced.drain_events(&mut host);
    assert!(client_paced.feedbacks().iter().any(|&(obj, ev)| obj == fb
        && matches!(
            ev,
            Event::PresentationPresented {
                commit_seq: 2,
                trace,
                ..
            } if trace == key_trace
        )));
    assert!(
        client_paced
            .feedbacks()
            .iter()
            .any(|&(obj, ev)| obj == fb_c3
                && matches!(
                    ev,
                    Event::PresentationDiscarded {
                        commit_seq: 3,
                        trace,
                    } if trace == extra_traces[0]
                ))
    );
    assert!(
        client_paced
            .feedbacks()
            .iter()
            .any(|&(obj, ev)| obj == fb_c4
                && matches!(
                    ev,
                    Event::PresentationPresented {
                        commit_seq: 4,
                        trace,
                        ..
                    } if trace == extra_traces[1]
                ))
    );

    // Verify input-triggered commit is prioritized ahead of queued animation commits on copy latch.
    let mut host_prio = three_output_host(CommitTimingMode::Deferred);
    let mut cfg_prio = ServerLoopConfig::default().with_output_sync_sources(
        vec![
            SyncSourceKind::Vblank,
            SyncSourceKind::Vblank,
            SyncSourceKind::Vblank,
        ],
        true,
    );
    cfg_prio.base_config = ServerConfig::v0_v2(Epoch::new(1));
    let mut server_prio = ServerLoop::new(
        cfg_prio,
        default_policy_table(),
        MultiOutputPolicy::default(),
        &mut host_prio,
    )
    .unwrap();
    let mut c_anim = TestClient::connect(&mut host_prio, &mut server_prio, PeerId(1), 2);
    let sa = c_anim.create_surface(&mut host_prio, &mut server_prio, 2);
    let ba = c_anim.create_buffer(&mut host_prio, &mut server_prio, 32, 24, [10, 10, 10, 255]);
    let _va = c_anim.create_app_view(&mut host_prio, &mut server_prio, sa);
    let mut c_input = TestClient::connect(&mut host_prio, &mut server_prio, PeerId(2), 2);
    let si = c_input.create_surface(&mut host_prio, &mut server_prio, 2);
    let bi = c_input.create_buffer(&mut host_prio, &mut server_prio, 32, 24, [20, 20, 20, 255]);
    let _vi = c_input.create_app_view(&mut host_prio, &mut server_prio, si);
    let _kbi = c_input.bind_seat_and_keyboard(&mut host_prio, &mut server_prio, 2);
    let _fci = c_input.request_frame(&mut host_prio, &mut server_prio, si);

    // Trigger key on c_input to obtain valid routed trace.
    host_prio.advance_now(MonoTime::from_nanos(2_000_000));
    let kt = host_prio.now();
    host_prio.inputs_mut()[0].inject_record(InputRecord {
        time: kt,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x07),
            state: KeyState::Press,
        },
    });
    host_prio.inputs_mut()[0].inject_record(InputRecord {
        time: kt,
        body: RecordBody::PacketEnd,
    });
    server_prio.run_until_idle(&mut host_prio, 16);
    c_input.drain_events(&mut host_prio);
    let input_tr = c_input
        .events
        .iter()
        .find_map(|&(_, ev)| match ev {
            Event::KeyboardKeyV2 { trace, .. } => Some(trace),
            _ => None,
        })
        .expect("input client routed trace");

    // Enqueue animation commit on output 0 first, then input commit on output 1;
    // input-urgent output 1 commits immediately while animation output 0 stays gated until vblank.
    c_anim.commit_v2(&mut host_prio, sa, 1, ba, 32, 24, 0);
    c_input.commit_v2(&mut host_prio, si, 1, bi, 32, 24, input_tr);
    server_prio.run_until_idle(&mut host_prio, 16);
    assert_eq!(host_prio.displays()[1].commit_call_count(), 1);
    assert_eq!(host_prio.displays()[0].commit_call_count(), 0);

    // Verify input_urgent MUST NOT bypass the Tear-Effect transfer window on TeSignal panels.
    let cfg_te = DisplayDeviceConfig::new(32, 24)
        .with_capabilities(DisplayCapabilities {
            vblank: false,
            released: true,
            max_scanouts: 2,
            panel_power: true,
        })
        .with_commit_timing(CommitTimingMode::Deferred);
    let (mut host_te, mut server_te) =
        single_output_setup(cfg_te, SyncSourceKind::default_te(), true);
    let mut c_te = TestClient::connect(&mut host_te, &mut server_te, PeerId(1), 2);
    let s_te = c_te.create_surface(&mut host_te, &mut server_te, 2);
    let b_te = c_te.create_buffer(&mut host_te, &mut server_te, 32, 24, [33, 66, 99, 255]);
    let _v_te = c_te.create_app_view(&mut host_te, &mut server_te, s_te);
    let _kb_te = c_te.bind_seat_and_keyboard(&mut host_te, &mut server_te, 2);
    let _fc_te = c_te.request_frame(&mut host_te, &mut server_te, s_te);
    host_te.advance_now(MonoTime::from_nanos(10_000_000));
    let _ = server_te.notify_te_pulse(0, host_te.now());
    server_te.run_until_idle(&mut host_te, 16);
    if host_te.displays()[0]
        .in_flight_commit(OutputId(0))
        .is_some()
    {
        let _ = host_te.displays_mut()[0].complete_commit(OutputId(0), None);
        server_te.run_until_idle(&mut host_te, 16);
    }
    let te_baseline = host_te.displays()[0].commit_call_count();

    // Advance past TE window (15 ms > 14 ms window end), route real key, and commit with valid trace.
    host_te.advance_now(MonoTime::from_nanos(15_000_000));
    let kt_te = host_te.now();
    host_te.inputs_mut()[0].inject_record(InputRecord {
        time: kt_te,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x08),
            state: KeyState::Press,
        },
    });
    host_te.inputs_mut()[0].inject_record(InputRecord {
        time: kt_te,
        body: RecordBody::PacketEnd,
    });
    server_te.run_until_idle(&mut host_te, 16);
    c_te.drain_events(&mut host_te);
    let te_trace = c_te
        .events
        .iter()
        .find_map(|&(_, ev)| match ev {
            Event::KeyboardKeyV2 { trace, .. } => Some(trace),
            _ => None,
        })
        .expect("te routed key trace");
    c_te.commit_v2(&mut host_te, s_te, 1, b_te, 32, 24, te_trace);
    server_te.run_until_idle(&mut host_te, 16);
    assert_eq!(
        host_te.displays()[0].commit_call_count(),
        te_baseline,
        "input-urgent commit outside TE window must wait for next TE edge"
    );

    // Next TE pulse opens window -> input-urgent commit pushes immediately.
    host_te.advance_now(MonoTime::from_nanos(26_666_667));
    let _ = server_te.notify_te_pulse(0, host_te.now());
    server_te.run_until_idle(&mut host_te, 16);
    assert_eq!(host_te.displays()[0].commit_call_count(), te_baseline + 1);

    // Single-output priority subcase: on ONE output with both a pending trace==0 animation
    // commit and a server-routed input commit queued before copy latch, the input-triggered
    // commit is latched and copied FIRST ahead of the animation commit.
    let cfg_one = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    let (mut host_one, mut server_one) = single_output_setup(cfg_one, SyncSourceKind::Vblank, true);
    let mut anim_c = TestClient::connect(&mut host_one, &mut server_one, PeerId(1), 2);
    let anim_s = anim_c.create_surface(&mut host_one, &mut server_one, 2);
    let anim_b = anim_c.create_buffer(&mut host_one, &mut server_one, 32, 24, [1, 2, 3, 255]);
    let _anim_v = anim_c.create_app_view(&mut host_one, &mut server_one, anim_s);
    let mut inp_c = TestClient::connect(&mut host_one, &mut server_one, PeerId(2), 2);
    let inp_s = inp_c.create_surface(&mut host_one, &mut server_one, 2);
    let inp_b = inp_c.create_buffer(&mut host_one, &mut server_one, 32, 24, [9, 8, 7, 255]);
    let _inp_v = inp_c.create_app_view(&mut host_one, &mut server_one, inp_s);
    let _inp_kb = inp_c.bind_seat_and_keyboard(&mut host_one, &mut server_one, 2);
    let _inp_fc = inp_c.request_frame(&mut host_one, &mut server_one, inp_s);
    host_one.advance_now(MonoTime::from_nanos(3_000_000));
    let kt1 = host_one.now();
    host_one.inputs_mut()[0].inject_record(InputRecord {
        time: kt1,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x09),
            state: KeyState::Press,
        },
    });
    host_one.inputs_mut()[0].inject_record(InputRecord {
        time: kt1,
        body: RecordBody::PacketEnd,
    });
    server_one.run_until_idle(&mut host_one, 16);
    inp_c.drain_events(&mut host_one);
    let one_trace = inp_c
        .events
        .iter()
        .find_map(|&(_, ev)| match ev {
            Event::KeyboardKeyV2 { trace, .. } => Some(trace),
            _ => None,
        })
        .expect("single-output routed input trace");

    // Enqueue animation commit first, then input commit before stepping a single round.
    let fb_anim = anim_c.request_feedback(&mut host_one, &mut server_one, anim_s, 1);
    let fb_inp = inp_c.request_feedback(&mut host_one, &mut server_one, inp_s, 1);
    anim_c.commit_v2(&mut host_one, anim_s, 1, anim_b, 32, 24, 0);
    inp_c.commit_v2(&mut host_one, inp_s, 1, inp_b, 32, 24, one_trace);

    // Step 1 round: Priority 2 accepts both commits; Priority 3 latches the input-urgent copy FIRST!
    let _ = server_one.step_round(&mut host_one);
    inp_c.drain_events(&mut host_one);
    anim_c.drain_events(&mut host_one);
    assert_eq!(
        inp_c.released_seqs(),
        vec![1],
        "input-triggered commit must latch and finish copy before queued animation commit"
    );
    assert!(
        anim_c.released_seqs().is_empty(),
        "animation commit must wait behind input-triggered copy on single output"
    );
    // Input-urgent flag immediately commits on the single sync-gated output without waiting for vblank.
    server_one.run_until_idle(&mut host_one, 16);
    assert_eq!(host_one.displays()[0].commit_call_count(), 1);
    let _ = host_one.displays_mut()[0].complete_commit(OutputId(0), None);
    server_one.run_until_idle(&mut host_one, 16);
    inp_c.drain_events(&mut host_one);
    assert!(inp_c.feedbacks().iter().any(|&(obj, ev)| obj == fb_inp
        && matches!(
            ev,
            Event::PresentationPresented {
                commit_seq: 1,
                trace,
                ..
            } if trace == one_trace
        )));
    let _ = fb_anim;
}

#[test]
fn deterministic_dual_run_byte_identical_across_all_three_sync_sources() {
    fn run_once() -> ([u8; 32], Vec<Vec<Vec<u8>>>, Vec<kosmo_server::TraceRecord>) {
        let mut host = three_output_host(CommitTimingMode::Immediate);
        let mut cfg = ServerLoopConfig::default().with_output_sync_sources(
            vec![
                SyncSourceKind::Vblank,
                SyncSourceKind::default_te(),
                SyncSourceKind::SoftwareTimer,
            ],
            true,
        );
        cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
        let mut server = ServerLoop::new(
            cfg,
            default_policy_table(),
            MultiOutputPolicy::default(),
            &mut host,
        )
        .unwrap();
        server.set_trace_enabled(true);

        let mut clients = Vec::new();
        let mut surfaces = Vec::new();
        let mut bufs_a = Vec::new();
        let mut bufs_b = Vec::new();
        for idx in 0..3_u64 {
            let mut c = TestClient::connect(&mut host, &mut server, PeerId(idx + 1), 2);
            let s = c.create_surface(&mut host, &mut server, 2);
            let ba = c.create_buffer(
                &mut host,
                &mut server,
                32,
                24,
                [(idx as u8 + 1) * 40, 80, 120, 255],
            );
            let bb = c.create_buffer(
                &mut host,
                &mut server,
                32,
                24,
                [(idx as u8 + 1) * 60, 140, 200, 255],
            );
            let _v = c.create_app_view(&mut host, &mut server, s);
            if idx == 2 {
                let _kb = c.bind_seat_and_keyboard(&mut host, &mut server, 2);
            }
            let _fc = c.request_frame(&mut host, &mut server, s);
            clients.push(c);
            surfaces.push(s);
            bufs_a.push(ba);
            bufs_b.push(bb);
        }

        // Round 0: Zero-credit backpressure rejection on client 0 (Vblank output, 0 credits).
        let fb_rej = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 1);
        clients[0].commit_v2(&mut host, surfaces[0], 1, bufs_a[0], 32, 24, 0);
        server.run_until_idle(&mut host, 32);
        clients[0].drain_events(&mut host);
        assert!(clients[0].feedbacks().iter().any(|&(obj, ev)| obj == fb_rej
            && matches!(
                ev,
                Event::PresentationDiscarded {
                    commit_seq: 1,
                    trace: 0,
                }
            )));

        // Round 1: Grant 1 credit on all 3 sync sources and step credit-paced (trace == 0) commits.
        host.advance_now(MonoTime::from_nanos(PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        let _ = server.notify_te_pulse(1, host.now());
        server.run_until_idle(&mut host, 32);

        // Advance past TE transfer window (PERIOD_NS + 5 ms) BEFORE committing on client 1
        // so TE out-of-window wait is exercised deterministically.
        let vb_before = host.displays()[0].commit_call_count();
        let te_before = host.displays()[1].commit_call_count();
        host.advance_now(MonoTime::from_nanos(PERIOD_NS + 5_000_000));
        let _fb0 = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 2);
        clients[0].commit_v2(&mut host, surfaces[0], 2, bufs_a[0], 32, 24, 0);
        let _fb1 = clients[1].request_feedback(&mut host, &mut server, surfaces[1], 1);
        clients[1].commit_v2(&mut host, surfaces[1], 1, bufs_a[1], 32, 24, 0);
        let _fb2 = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 1);
        clients[2].commit_v2(&mut host, surfaces[2], 1, bufs_a[2], 32, 24, 0);
        server.run_until_idle(&mut host, 32);
        // Neither Vblank (before compose deadline) nor TE (outside transfer window) has committed yet.
        assert_eq!(host.displays()[0].commit_call_count(), vb_before);
        assert_eq!(host.displays()[1].commit_call_count(), te_before);

        // Advance to Vblank compose deadline (2 * PERIOD_NS - 3 ms) -> client 0 commits on Vblank,
        // while TE output still waits for the next TE pulse.
        host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS - 3_000_000));
        server.run_until_idle(&mut host, 32);
        assert_eq!(host.displays()[0].commit_call_count(), vb_before + 1);
        assert_eq!(host.displays()[1].commit_call_count(), te_before);

        // Advance to 2 * PERIOD_NS -> next TE pulse pushes client 1; software timer pushes client 2.
        host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        let _ = server.notify_te_pulse(1, host.now());
        server.run_until_idle(&mut host, 64);
        assert_eq!(host.displays()[1].commit_call_count(), te_before + 1);

        // Round 2: Real input key routed to focused client 2 -> server-allocated trace != 0 commit.
        host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS + 2_000_000));
        let kt = host.now();
        host.inputs_mut()[0].inject_record(InputRecord {
            time: kt,
            body: RecordBody::Key {
                usage: HidUsage::new(0x07, 0x04),
                state: KeyState::Press,
            },
        });
        host.inputs_mut()[0].inject_record(InputRecord {
            time: kt,
            body: RecordBody::PacketEnd,
        });
        server.run_until_idle(&mut host, 32);
        clients[2].drain_events(&mut host);
        let routed_trace = clients[2]
            .events
            .iter()
            .find_map(|&(_, ev)| match ev {
                Event::KeyboardKeyV2 { trace, .. } => Some(trace),
                _ => None,
            })
            .expect("focused client must receive server-routed key trace");
        assert_ne!(routed_trace, 0);

        let _fb2_input = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 2);
        clients[2].commit_v2(&mut host, surfaces[2], 2, bufs_b[2], 32, 24, routed_trace);
        server.run_until_idle(&mut host, 64);

        let mut hasher = Sha256::new();
        let mut raw_wire_streams = Vec::with_capacity(clients.len());
        for (i, c) in clients.iter_mut().enumerate() {
            c.drain_events(&mut host);
            raw_wire_streams.push(c.raw_events.clone());
            let (_, bytes) = host.displays()[i]
                .committed_scanout(OutputId(i as u32))
                .expect("committed scanout");
            hasher.update(bytes);
        }
        let digest: [u8; 32] = hasher.finalize().into();
        (digest, raw_wire_streams, server.trace_ring().snapshot())
    }

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(
        run1.0, run2.0,
        "scanout pixel digests must be byte-identical"
    );
    assert_eq!(
        run1.1, run2.1,
        "raw wire event byte streams must be byte-identical across all clients"
    );
    assert_eq!(run1.2, run2.2, "trace ring records must be byte-identical");
    assert!(run1.2.len() >= 6);
}

#[test]
fn script_01_single_normal_commit_receives_exact_presented_feedback() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);
    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [10, 20, 30, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    server.run_until_idle(&mut host, 16);
    if host.displays()[0].in_flight_commit(OutputId(0)).is_some() {
        let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
        server.run_until_idle(&mut host, 16);
    }

    let fb = client.request_feedback(&mut host, &mut server, surf, 1);
    host.advance_now(MonoTime::from_nanos(12_000_000));
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, 501);
    server.run_until_idle(&mut host, 16);
    host.advance_now(MonoTime::from_nanos(16_000_000));
    assert!(
        host.displays_mut()[0]
            .complete_commit(OutputId(0), None)
            .is_some()
    );
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    assert_eq!(
        client.feedbacks(),
        vec![(
            fb,
            Event::PresentationPresented {
                commit_seq: 1,
                time: 16_000_000,
                trace: 501,
            }
        )]
    );
}

#[test]
fn script_02_superseded_commit_receives_discarded_then_latest_presented() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);
    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [1, 2, 3, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [4, 5, 6, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);

    let fb1 = client.request_feedback(&mut host, &mut server, surf, 1);
    let fb2 = client.request_feedback(&mut host, &mut server, surf, 2);

    // Queue both commits back-to-back before latch so commit 2 supersedes unread commit 1.
    host.advance_now(MonoTime::from_nanos(20_000_000));
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 101);
    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 102);
    server.run_until_idle(&mut host, 32);
    client.drain_events(&mut host);

    assert_eq!(
        client.feedbacks(),
        vec![
            (
                fb1,
                Event::PresentationDiscarded {
                    commit_seq: 1,
                    trace: 101,
                }
            ),
            (
                fb2,
                Event::PresentationPresented {
                    commit_seq: 2,
                    time: 20_000_000,
                    trace: 102,
                }
            ),
        ]
    );
}

#[test]
fn script_03_zero_credit_rejected_commit_receives_discarded_and_buffer_released() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);
    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [9, 8, 7, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _fc = client.request_frame(&mut host, &mut server, surf);

    let fb = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    assert_eq!(client.released_seqs(), vec![1]);
    assert_eq!(
        client.feedbacks(),
        vec![(
            fb,
            Event::PresentationDiscarded {
                commit_seq: 1,
                trace: 0,
            }
        )]
    );
    assert!(
        !server
            .core()
            .session_by_peer(PeerId(1))
            .unwrap()
            .is_closed()
    );
}

#[test]
fn script_04_holder_lost_and_surface_destroy_discard_pending_commits() {
    // Subcase A: HolderLost while commit is in flight on TeSignal output.
    let cfg = DisplayDeviceConfig::new(32, 24)
        .with_capabilities(DisplayCapabilities {
            vblank: false,
            released: true,
            max_scanouts: 2,
            panel_power: true,
        })
        .with_commit_timing(CommitTimingMode::Deferred);
    let (mut host, mut server) =
        single_output_setup(cfg.clone(), SyncSourceKind::default_te(), true);
    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [100, 0, 0, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    server.run_until_idle(&mut host, 16);
    if host.displays()[0].in_flight_commit(OutputId(0)).is_some() {
        let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
        server.run_until_idle(&mut host, 16);
    }

    let fb = client.request_feedback(&mut host, &mut server, surf, 1);
    let _ = server.notify_te_pulse(0, host.now());
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, 401);
    server.run_until_idle(&mut host, 16);
    assert!(server.output_has_in_flight_commit(0));

    host.displays_mut()[0].trigger_holder_lost();
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(
        client.feedbacks(),
        vec![(
            fb,
            Event::PresentationDiscarded {
                commit_seq: 1,
                trace: 401,
            }
        )]
    );

    // Subcase B: Surface.Destroy while commit is in flight discards once with 0 duplicate feedback.
    let (mut host2, mut server2) = single_output_setup(cfg, SyncSourceKind::default_te(), true);
    let mut c2 = TestClient::connect(&mut host2, &mut server2, PeerId(2), 2);
    let s2 = c2.create_surface(&mut host2, &mut server2, 2);
    let b2 = c2.create_buffer(&mut host2, &mut server2, 32, 24, [0, 100, 0, 255]);
    let _v2 = c2.create_app_view(&mut host2, &mut server2, s2);
    let fb2 = c2.request_feedback(&mut host2, &mut server2, s2, 1);
    let _ = server2.notify_te_pulse(0, host2.now());
    c2.commit_v2(&mut host2, s2, 1, b2, 32, 24, 402);
    server2.run_until_idle(&mut host2, 16);
    assert!(server2.output_has_in_flight_commit(0));

    c2.send_queued(&mut host2, s2, Request::SurfaceDestroy);
    server2.run_until_idle(&mut host2, 16);
    // Completing the hardware commit after SurfaceDestroy must NOT emit a duplicate feedback.
    let _ = host2.displays_mut()[0].complete_commit(OutputId(0), None);
    server2.run_until_idle(&mut host2, 16);
    c2.drain_events(&mut host2);
    assert_eq!(
        c2.feedbacks(),
        vec![(
            fb2,
            Event::PresentationDiscarded {
                commit_seq: 1,
                trace: 402,
            }
        )]
    );
}

#[test]
fn script_05_mixed_sync_sources_six_commits_strictly_one_feedback_each() {
    let mut host = three_output_host(CommitTimingMode::Immediate);
    let mut cfg = ServerLoopConfig::default().with_output_sync_sources(
        vec![
            SyncSourceKind::Vblank,
            SyncSourceKind::default_te(),
            SyncSourceKind::SoftwareTimer,
        ],
        true,
    );
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    let mut server = ServerLoop::new(
        cfg,
        default_policy_table(),
        MultiOutputPolicy::default(),
        &mut host,
    )
    .unwrap();

    // 3 clients placed across Vblank, TeSignal, and SoftwareTimer; each submits 2 commits (6 total).
    let mut clients = Vec::new();
    let mut surfaces = Vec::new();
    let mut bufs_a = Vec::new();
    let mut bufs_b = Vec::new();
    for i in 0..3_u64 {
        let mut c = TestClient::connect(&mut host, &mut server, PeerId(i + 1), 2);
        let s = c.create_surface(&mut host, &mut server, 2);
        let ba = c.create_buffer(&mut host, &mut server, 32, 24, [10, 20, 30, 255]);
        let bb = c.create_buffer(&mut host, &mut server, 32, 24, [40, 50, 60, 255]);
        let _v = c.create_app_view(&mut host, &mut server, s);
        clients.push(c);
        surfaces.push(s);
        bufs_a.push(ba);
        bufs_b.push(bb);
    }

    // Seed initial Vblank and TE pulse so sync-gated outputs drain initial placement cleanly.
    host.advance_now(MonoTime::from_nanos(PERIOD_NS));
    host.displays_mut()[0].emit_vblank(OutputId(0));
    let _ = server.notify_te_pulse(1, host.now());
    server.run_until_idle(&mut host, 64);

    // Client 0 (Vblank): 2 rapid commits before compose deadline -> 1 Discarded + 1 Presented.
    let c0_fb1 = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 1);
    let c0_fb2 = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 2);
    clients[0].commit_v2(&mut host, surfaces[0], 1, bufs_a[0], 32, 24, 1);
    clients[0].commit_v2(&mut host, surfaces[0], 2, bufs_b[0], 32, 24, 2);

    // Client 1 (TeSignal): commit 1 pushed on TE pulse at 2 * PERIOD_NS.
    let c1_fb1 = clients[1].request_feedback(&mut host, &mut server, surfaces[1], 1);
    clients[1].commit_v2(&mut host, surfaces[1], 1, bufs_a[1], 32, 24, 3);

    // Client 2 (SoftwareTimer): commit 1 pushed on timer tick at 2 * PERIOD_NS.
    let c2_fb1 = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 1);
    clients[2].commit_v2(&mut host, surfaces[2], 1, bufs_a[2], 32, 24, 5);

    // Advance to Vblank compose deadline (2 * PERIOD_NS - 3 ms) -> client 0 commits on Vblank.
    host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS - 3_000_000));
    server.run_until_idle(&mut host, 64);

    // Advance to 2 * PERIOD_NS -> Vblank edge + TE pulse + SoftwareTimer tick push clients 1 & 2.
    host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
    host.displays_mut()[0].emit_vblank(OutputId(0));
    let _ = server.notify_te_pulse(1, host.now());
    server.run_until_idle(&mut host, 64);

    // Second commits on TE and SoftwareTimer pushed at 3 * PERIOD_NS.
    let c1_fb2 = clients[1].request_feedback(&mut host, &mut server, surfaces[1], 2);
    clients[1].commit_v2(&mut host, surfaces[1], 2, bufs_b[1], 32, 24, 4);
    let c2_fb2 = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 2);
    clients[2].commit_v2(&mut host, surfaces[2], 2, bufs_b[2], 32, 24, 6);

    host.advance_now(MonoTime::from_nanos(3 * PERIOD_NS));
    let _ = server.notify_te_pulse(1, host.now());
    server.run_until_idle(&mut host, 64);

    for c in &mut clients {
        c.drain_events(&mut host);
    }

    assert_eq!(
        clients[0].feedbacks(),
        vec![
            (
                c0_fb1,
                Event::PresentationDiscarded {
                    commit_seq: 1,
                    trace: 1,
                }
            ),
            (
                c0_fb2,
                Event::PresentationPresented {
                    commit_seq: 2,
                    time: 2 * PERIOD_NS - 3_000_000,
                    trace: 2,
                }
            ),
        ]
    );
    assert_eq!(
        clients[1].feedbacks(),
        vec![
            (
                c1_fb1,
                Event::PresentationPresented {
                    commit_seq: 1,
                    time: 2 * PERIOD_NS,
                    trace: 3,
                }
            ),
            (
                c1_fb2,
                Event::PresentationPresented {
                    commit_seq: 2,
                    time: 3 * PERIOD_NS,
                    trace: 4,
                }
            ),
        ]
    );
    assert_eq!(
        clients[2].feedbacks(),
        vec![
            (
                c2_fb1,
                Event::PresentationPresented {
                    commit_seq: 1,
                    time: 2 * PERIOD_NS - 3_000_000,
                    trace: 5,
                }
            ),
            (
                c2_fb2,
                Event::PresentationPresented {
                    commit_seq: 2,
                    time: 3 * PERIOD_NS,
                    trace: 6,
                }
            ),
        ]
    );
}

#[test]
fn script_06_outbound_overflow_preserves_feedback_liveness_and_suppresses_late_events() {
    let cfg = DisplayDeviceConfig::subset(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::SoftwareTimer, false);
    server.set_trace_enabled(true);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [15, 25, 35, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [45, 55, 65, 255]);
    let view = client.create_app_view(&mut host, &mut server, surf);
    let _kb = client.bind_seat_and_keyboard(&mut host, &mut server, 2);
    let fc = client.request_frame(&mut host, &mut server, surf);
    let fb_overflow = client.request_feedback(&mut host, &mut server, surf, 1);

    // Drain initial Configure/Enter/FrameCredit and sync server's events_taken cursor.
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    let _ = server.step_round(&mut host);
    client.events.clear();
    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id();
    let credits_before_overflow = server
        .core()
        .session(sess_id)
        .unwrap()
        .surface_frame_credits(surf);
    assert_eq!(credits_before_overflow, 1);

    // Fill outbound ordinary queue to C_E without reading events from the client transport.
    for _ in 0..C_E {
        assert!(server.core_mut().send_ping(sess_id));
    }

    // Attempt FrameCredit emission during overflow -> must return false, NOT increment credits,
    // and NOT pre-advance last_time.
    let overflow_target = 999_000_000_u64;
    assert!(
        !server
            .core_mut()
            .emit_frame_credit_to(sess_id, fc, overflow_target, PERIOD_NS)
    );
    assert!(server.core().is_session_in_overflow(sess_id));
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        credits_before_overflow,
        "overflow-rejected FrameCredit must not pre-increment credit balance"
    );

    // Commit 1 completes during overflow: its Presented is dropped by overflow (0 feedback to client),
    // feedback stays live in OverflowDropped state (not retired), and trace records OverflowDropped.
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 601);
    server.run_until_idle(&mut host, 16);
    assert!(!server.core().session(sess_id).unwrap().is_closed());
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        1,
        "overflow-dropped feedback must remain live until client Destroy"
    );
    assert!(server.trace_ring().snapshot().iter().any(|rec| {
        rec.point == TracePointKind::PresentationFeedback
            && rec.commit_seq == 1
            && rec.trace == 601
            && rec.outcome == TraceOutcome::OverflowDropped
    }));

    // Drain all events up through KeyboardOverflow so overflow clears.
    client.drain_events(&mut host);
    assert!(
        client
            .events
            .iter()
            .any(|&(_, ev)| matches!(ev, Event::KeyboardOverflow))
    );
    // Zero feedback delivered to client for the overflow-dropped commit.
    assert!(client.feedbacks().is_empty());

    // Clear overflow cursor on server and verify same target_time still works for FrameCredit.
    let _ = server.step_round(&mut host);
    assert!(
        server
            .core_mut()
            .emit_frame_credit_to(sess_id, fc, overflow_target, PERIOD_NS)
    );

    // Path 1: Subsequent HolderLost must NOT emit any late Presented or Discarded for fb_overflow.
    host.displays_mut()[0].trigger_holder_lost();
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(
        client.feedbacks().is_empty(),
        "overflow-dropped feedback must never receive late feedback on HolderLost"
    );

    // Path 2: Restore display holder via EpochChanged and complete a subsequent frame ->
    // fb_overflow STILL receives zero late events, while the new commit gets strictly 1 Presented.
    host.displays_mut()[0].trigger_epoch_changed(kosmo_server::DeviceEpoch::new(2).unwrap(), None);
    server.run_until_idle(&mut host, 16);
    let fb_ok = client.request_feedback(&mut host, &mut server, surf, 2);
    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 602);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(client.feedbacks().len(), 1);
    assert_eq!(client.feedbacks()[0].0, fb_ok);
    assert!(matches!(
        client.feedbacks()[0].1,
        Event::PresentationPresented {
            commit_seq: 2,
            trace: 602,
            ..
        }
    ));

    // Client legitimately destroys fb_overflow: live count drops 1 -> 0 without UnknownObject(68).
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        1
    );
    client.send_queued(&mut host, fb_overflow, Request::PresentationFeedbackDestroy);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        0
    );
    assert!(
        !server.core().session(sess_id).unwrap().is_closed(),
        "Destroy on overflow-dropped PresentationFeedback must keep session alive"
    );
    assert!(
        !client
            .events
            .iter()
            .any(|&(_, ev)| matches!(ev, Event::Violation { .. }))
    );

    // Path 3: Trigger a second overflow-dropped feedback and destroy its Surface ->
    // SurfaceDestroy must NOT emit any late Discarded for the overflow-dropped feedback.
    let _ = server.step_round(&mut host);
    let _ =
        server
            .core_mut()
            .emit_frame_credit_to(sess_id, fc, overflow_target + PERIOD_NS, PERIOD_NS);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    let _ = server.step_round(&mut host);
    let prev_fb_count = client.feedbacks().len();
    let fb_overflow2 = client.request_feedback(&mut host, &mut server, surf, 3);
    for _ in 0..C_E {
        assert!(server.core_mut().configure_view(sess_id, view, 32, 24));
    }
    client.commit_v2(&mut host, surf, 3, buf1, 32, 24, 603);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    let _ = server.step_round(&mut host);
    client.send_queued(&mut host, surf, Request::SurfaceDestroy);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(
        client.feedbacks().len(),
        prev_fb_count,
        "SurfaceDestroy must not emit late Discarded for overflow-dropped feedback"
    );
    client.send_queued(
        &mut host,
        fb_overflow2,
        Request::PresentationFeedbackDestroy,
    );
    server.run_until_idle(&mut host, 16);
    assert!(!server.core().session(sess_id).unwrap().is_closed());
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        0
    );
}

#[test]
fn negative_host_presentation_feedback_forbids_device_hardware_facts() {
    // Negative case: any device-only hardware flag must be rejected on host.
    let bad_flags = [
        PresentationHardwareFlags {
            hw_clock: true,
            ..PresentationHardwareFlags::HOST_NONE
        },
        PresentationHardwareFlags {
            hw_completion: true,
            ..PresentationHardwareFlags::HOST_NONE
        },
        PresentationHardwareFlags {
            zero_copy: true,
            ..PresentationHardwareFlags::HOST_NONE
        },
        PresentationHardwareFlags {
            hw_msc: true,
            ..PresentationHardwareFlags::HOST_NONE
        },
    ];
    for flags in bad_flags {
        assert_eq!(
            HostPresentationRecord::presented_on_host(1, MonoTime::from_nanos(100), 7, flags),
            Err(HostFeedbackError::HardwareFactsForbiddenOnHost)
        );
        assert_eq!(
            HostPresentationRecord::discarded_on_host(1, 7, flags),
            Err(HostFeedbackError::HardwareFactsForbiddenOnHost)
        );
    }

    // Positive host path: server-produced records always have HOST_NONE.
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);
    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [1, 2, 3, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _fb = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, 17);
    server.run_until_idle(&mut host, 16);

    let records = server.core().host_presentation_records();
    assert!(!records.is_empty());
    for rec in records {
        assert_eq!(rec.hardware_flags, PresentationHardwareFlags::HOST_NONE);
        assert!(!rec.hardware_flags.is_any_set());
    }
}

#[test]
fn trace_chain_lossless_ordered_correlated_and_default_off_bounded_ring() {
    assert_eq!(SERVER_TRACE_POINTS.len(), 3);
    assert_eq!(SERVER_TRACE_POINTS[0].name, "server.input_route");
    assert_eq!(SERVER_TRACE_POINTS[1].name, "server.composite_submit");
    assert_eq!(SERVER_TRACE_POINTS[2].name, "server.presentation_feedback");

    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Deferred);
    // Construct host with TWO input devices so instance index 1 is verified explicitly.
    let mut host = HeadlessServerHost::new(
        vec![HeadlessDisplayDevice::new(cfg)],
        vec![
            HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY),
            HeadlessInputDevice::default_keyboard(DEFAULT_STOP_KEY),
        ],
        HeadlessSessionTransport::new(),
        HeadlessStopPort::default(),
    );
    let mut server_cfg =
        ServerLoopConfig::default().with_frame_scheduling(SyncSourceKind::Vblank, false);
    server_cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    let mut server = ServerLoop::new(
        server_cfg,
        default_policy_table(),
        MultiOutputPolicy::default(),
        &mut host,
    )
    .unwrap();

    // Tracing is disabled by default -> 1,000 record attempts write 0 entries with 0 drops.
    assert!(!server.trace_ring().is_enabled());
    let cap_before = server.trace_ring().capacity();
    for i in 0..1_000_u64 {
        server.trace_ring_mut().record(kosmo_server::TraceRecord {
            point: TracePointKind::InputRoute,
            time: MonoTime::from_nanos(i),
            driver_time: MonoTime::from_nanos(i),
            trace: i + 1,
            session_id: 1,
            surface_id: 2,
            commit_seq: 0,
            driver_id: 0,
            output_id: 0,
            focus_gen: 1,
            outcome: TraceOutcome::Normal,
        });
    }
    assert!(server.trace_ring().is_empty());
    assert_eq!(server.trace_ring().dropped_count(), 0);
    assert_eq!(server.trace_ring().capacity(), cap_before);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [50, 60, 70, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _kb = client.bind_seat_and_keyboard(&mut host, &mut server, 2);
    server.run_until_idle(&mut host, 16);
    if host.displays()[0].in_flight_commit(OutputId(0)).is_some() {
        let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
        server.run_until_idle(&mut host, 16);
    }
    assert!(server.trace_ring().is_empty());

    // Enable tracing without reallocating the pre-allocated ring.
    server.set_trace_enabled(true);
    assert!(server.trace_ring().is_enabled());

    // 1. Input arrives from device instance 1 with driver timestamp 8.5 ms while server clock is 10 ms.
    host.advance_now(MonoTime::from_nanos(10_000_000));
    let driver_key_time = MonoTime::from_nanos(8_500_000);
    host.inputs_mut()[1].inject_record(InputRecord {
        time: driver_key_time,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x05), // 'b'
            state: KeyState::Press,
        },
    });
    host.inputs_mut()[1].inject_record(InputRecord {
        time: driver_key_time,
        body: RecordBody::PacketEnd,
    });
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    let key_trace = client
        .events
        .iter()
        .find_map(|&(_, ev)| match ev {
            Event::KeyboardKeyV2 { trace, .. } => Some(trace),
            _ => None,
        })
        .expect("traced key event");
    assert_ne!(key_trace, 0);

    // 2. Client commits at t = 14 ms carrying key_trace -> composite_submit (point 2).
    host.advance_now(MonoTime::from_nanos(14_000_000));
    let fb = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, key_trace);
    server.run_until_idle(&mut host, 16);
    let commit_id = host.displays()[0]
        .in_flight_commit(OutputId(0))
        .expect("in-flight device commit");

    // 3. Display completes at t = 18 ms -> presentation_feedback (point 3).
    host.advance_now(MonoTime::from_nanos(18_000_000));
    let completed = host.displays_mut()[0].complete_commit(OutputId(0), None);
    assert_eq!(completed, Some(commit_id));
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    assert!(client.feedbacks().iter().any(|&(obj, ev)| obj == fb
        && matches!(
            ev,
            Event::PresentationPresented {
                commit_seq: 1,
                time: 18_000_000,
                trace,
            } if trace == key_trace
        )));

    let recs = server.trace_ring().snapshot();
    assert_eq!(recs.len(), 3, "expected exactly 3 trace points");

    let (r1, r2, r3) = (recs[0], recs[1], recs[2]);
    // Lossless trace propagation across all 3 points.
    assert_eq!(r1.trace, key_trace);
    assert_eq!(r2.trace, key_trace);
    assert_eq!(r3.trace, key_trace);

    // Monotonic stage order and timestamps.
    assert_eq!(r1.point, TracePointKind::InputRoute);
    assert_eq!(r2.point, TracePointKind::CompositeSubmit);
    assert_eq!(r3.point, TracePointKind::PresentationFeedback);
    assert!(r1.time <= r2.time && r2.time <= r3.time);
    assert_eq!(r1.time, MonoTime::from_nanos(10_000_000));
    assert_eq!(r1.driver_time, MonoTime::from_nanos(8_500_000));
    assert_eq!(r1.driver_id, 1);
    assert_eq!(r2.time, MonoTime::from_nanos(14_000_000));
    assert_eq!(r3.time, MonoTime::from_nanos(18_000_000));

    // Exact correlation keys across all 3 points and driver CommitId.
    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id().0;
    assert_eq!(r1.session_id, sess_id);
    assert_eq!(r2.session_id, sess_id);
    assert_eq!(r3.session_id, sess_id);
    assert_eq!(r1.surface_id, surf.get());
    assert_eq!(r2.surface_id, surf.get());
    assert_eq!(r3.surface_id, surf.get());
    assert_eq!(r2.commit_seq, 1);
    assert_eq!(r3.commit_seq, 1);
    assert_eq!(r2.driver_id, commit_id.0);
    assert_eq!(r3.driver_id, commit_id.0);
    assert_eq!(r2.output_id, 0);
    assert_eq!(r3.output_id, 0);
    assert_eq!(r3.outcome, TraceOutcome::Normal);

    // Bounded ring wrap-around check (zero allocation, counts dropped entries).
    let cap = server.trace_ring().capacity();
    for i in 0..(cap + 5) {
        server.trace_ring_mut().record(kosmo_server::TraceRecord {
            point: TracePointKind::InputRoute,
            time: MonoTime::from_nanos(20_000_000 + i as u64),
            driver_time: MonoTime::from_nanos(20_000_000 + i as u64),
            trace: 1000 + i as u64,
            session_id: sess_id,
            surface_id: surf.get(),
            commit_seq: 0,
            driver_id: 0,
            output_id: 0,
            focus_gen: 1,
            outcome: TraceOutcome::Normal,
        });
    }
    assert_eq!(server.trace_ring().len(), cap);
    assert_eq!(server.trace_ring().dropped_count(), 8);
}

#[test]
fn long_sequence_presentation_feedback_retires_object_table_slots_and_bounds_rings() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [12, 34, 56, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id();
    let cycles = (kosmo_proto::MAX_SESSION_OBJECTS + 108).max(140) as u64;
    for seq in 1..=cycles {
        host.advance_now(MonoTime::from_nanos(seq * 1_000_000));
        let fb = client.request_feedback(&mut host, &mut server, surf, seq);
        client.commit_v2(&mut host, surf, seq, buf, 32, 24, seq);
        server.run_until_idle(&mut host, 16);
        let prev = client.events.len();
        client.drain_events(&mut host);
        let delivered = client.events[prev..]
            .iter()
            .filter(|&&(obj, ev)| {
                obj == fb
                    && matches!(
                        ev,
                        Event::PresentationPresented {
                            commit_seq,
                            trace,
                            ..
                        } if commit_seq == seq && trace == seq
                    )
            })
            .count();
        assert_eq!(delivered, 1, "cycle {seq} must deliver exactly 1 Presented");
        assert!(!server.core().session(sess_id).unwrap().is_closed());
    }
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        0
    );

    // Verify bounded HostPresentationRing wraps cleanly and supports drain.
    let cap = server.core().host_presentation_ring().capacity();
    assert!(server.core().host_presentation_ring().len() <= cap);
    let drained = server.core_mut().drain_host_presentation_records();
    assert!(!drained.is_empty());
    assert!(server.core().host_presentation_ring().is_empty());
    assert_eq!(server.core().host_hardware_violation_count(), 0);
}

#[test]
fn late_feedback_request_replays_wire_event_without_duplicate_records() {
    let cfg = DisplayDeviceConfig::new(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);
    server.set_trace_enabled(true);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf = client.create_buffer(&mut host, &mut server, 32, 24, [70, 80, 90, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    server.run_until_idle(&mut host, 16);

    // Commit 1 presents BEFORE any PresentationFeedback was requested for it.
    host.advance_now(MonoTime::from_nanos(5_000_000));
    client.commit_v2(&mut host, surf, 1, buf, 32, 24, 777);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);

    let trace_fb_before = server
        .trace_ring()
        .snapshot()
        .iter()
        .filter(|r| r.point == TracePointKind::PresentationFeedback && r.commit_seq == 1)
        .count();
    let host_rec_before = server
        .core()
        .host_presentation_records()
        .iter()
        .filter(|r| r.commit_seq == 1)
        .count();
    assert_eq!(trace_fb_before, 1);
    assert_eq!(host_rec_before, 1);

    // Late RequestFeedback replays the wire PresentationPresented event and retires the object
    // WITHOUT writing duplicate entries to TraceRing or HostPresentationRing.
    let fb_late = client.request_feedback(&mut host, &mut server, surf, 1);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert_eq!(
        client.feedbacks(),
        vec![(
            fb_late,
            Event::PresentationPresented {
                commit_seq: 1,
                time: 5_000_000,
                trace: 777,
            }
        )]
    );
    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id();
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .live_feedback_count(),
        0
    );
    let trace_fb_after = server
        .trace_ring()
        .snapshot()
        .iter()
        .filter(|r| r.point == TracePointKind::PresentationFeedback && r.commit_seq == 1)
        .count();
    let host_rec_after = server
        .core()
        .host_presentation_records()
        .iter()
        .filter(|r| r.commit_seq == 1)
        .count();
    assert_eq!(
        trace_fb_after, 1,
        "late RequestFeedback must not duplicate presentation trace record"
    );
    assert_eq!(
        host_rec_after, 1,
        "late RequestFeedback must not duplicate HostPresentationRing record"
    );
}

#[test]
fn session_frame_credit_follows_placed_output_and_dynamic_primary_on_holder_lost() {
    let mut host = three_output_host(CommitTimingMode::Immediate);
    let mut cfg = ServerLoopConfig::default().with_output_sync_sources(
        vec![
            SyncSourceKind::Vblank,
            SyncSourceKind::default_te(),
            SyncSourceKind::SoftwareTimer,
        ],
        true,
    );
    cfg.base_config = ServerConfig::v0_v2(Epoch::new(1));
    let mut server = ServerLoop::new(
        cfg,
        default_policy_table(),
        MultiOutputPolicy::default(),
        &mut host,
    )
    .unwrap();

    // Client 0 occupies output 0; client 1 occupies output 1 (TeSignal) with session-wide Bind(15).
    let mut c0 = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let s0 = c0.create_surface(&mut host, &mut server, 2);
    let _v0 = c0.create_app_view(&mut host, &mut server, s0);

    let mut c1 = TestClient::connect(&mut host, &mut server, PeerId(2), 2);
    let s1 = c1.create_surface(&mut host, &mut server, 2);
    let b1 = c1.create_buffer(&mut host, &mut server, 32, 24, [11, 88, 44, 255]);
    let _v1 = c1.create_app_view(&mut host, &mut server, s1);
    let _fc1 = c1.bind_session_frame_credit(&mut host, &mut server);

    // Output 0 loses display holder (HolderLost).
    host.displays_mut()[0].trigger_holder_lost();
    server.run_until_idle(&mut host, 32);
    c1.drain_events(&mut host);
    assert_eq!(c1.frame_credits().len(), 0);

    // Advance one period and pulse output 1 (TE) while output 2 (SoftwareTimer) also ticks:
    // client 1's session-wide FrameCredit is placed on output 1, so it gets strictly 1 credit
    // (NOT double-credited by output 2, and NOT starved by output 0 HolderLost).
    host.advance_now(MonoTime::from_nanos(PERIOD_NS));
    assert_eq!(server.notify_te_pulse(1, host.now()), 1);
    server.run_until_idle(&mut host, 32);
    c1.drain_events(&mut host);
    assert_eq!(
        c1.frame_credits().len(),
        1,
        "session-wide FrameCredit on output 1 must get strictly 1 credit per period"
    );

    // Credit-paced commit on output 1 succeeds and presents on the next TE pulse.
    let fb1 = c1.request_feedback(&mut host, &mut server, s1, 1);
    c1.commit_v2(&mut host, s1, 1, b1, 32, 24, 0);
    host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
    let _ = server.notify_te_pulse(1, host.now());
    server.run_until_idle(&mut host, 32);
    c1.drain_events(&mut host);
    assert!(c1.feedbacks().iter().any(|&(obj, ev)| obj == fb1
        && matches!(
            ev,
            Event::PresentationPresented {
                commit_seq: 1,
                trace: 0,
                ..
            }
        )));
}

#[test]
fn noop_policy_compatibility_preserved() {
    // Sanity check that ServerLoopConfig::default() + NoopPolicy remains unchanged.
    let mut host =
        HeadlessServerHost::with_display_config(DisplayDeviceConfig::new(32, 24), DEFAULT_STOP_KEY);
    let mut server = ServerLoop::new(
        ServerLoopConfig::default(),
        default_policy_table(),
        NoopPolicy,
        &mut host,
    )
    .unwrap();
    let _ = server.step_round(&mut host);
    assert_eq!(server.core().retained_session_count(), 0);
    let _ = (PolicySessionId(1), PolicyViewId(1));
}
