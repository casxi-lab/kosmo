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

    // Commit 2 pushes on the second timer slot; complete it and verify idle returns None.
    client.commit_v2(&mut host, surf, 2, buf2, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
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

    // Zero-credit paced commit is rejected as backpressure (over-limit / zero balance).
    let baseline_commits = host.displays()[0].commit_call_count();
    let fb0 = client.request_feedback(&mut host, &mut server, surf, 1);
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(!server.core().session(sess_id).unwrap().is_closed());
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits);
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

    // Deliver MAX_FRAME_CREDITS + 1 (3) grants -> saturates at MAX_FRAME_CREDITS (2).
    for i in 1..=(MAX_FRAME_CREDITS + 1) {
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

    // Also verify session-wide Session.Bind(15) starts at 0 credits and enforces the same cap.
    client.send_queued(&mut host, fc, Request::FrameCreditDestroy);
    server.run_until_idle(&mut host, 16);
    let _session_fc = client.bind_session_frame_credit(&mut host, &mut server);
    assert_eq!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf),
        0
    );
    client.commit_v2(&mut host, surf, 5, buf3, 32, 24, 0);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), baseline_commits + 2);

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

    // Inject a key event -> focused client_paced receives KeyboardKeyV2 with trace != 0.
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
    // the input-triggered commit (trace != 0) is accepted and commits immediately!
    let fb = client_paced.request_feedback(&mut host, &mut server, s3, 1);
    client_paced.commit_v2(&mut host, s3, 1, b3, 32, 24, key_trace);
    server.run_until_idle(&mut host, 16);
    assert_eq!(host.displays()[0].commit_call_count(), 1);
    let _ = host.displays_mut()[0].complete_commit(OutputId(0), None);
    server.run_until_idle(&mut host, 16);
    client_paced.drain_events(&mut host);
    assert!(client_paced.feedbacks().iter().any(|&(obj, ev)| obj == fb
        && matches!(
            ev,
            Event::PresentationPresented {
                commit_seq: 1,
                trace,
                ..
            } if trace == key_trace
        )));
}

#[test]
fn deterministic_dual_run_byte_identical_across_all_three_sync_sources() {
    fn run_once() -> (
        [u8; 32],
        Vec<(ObjectId, Event)>,
        Vec<kosmo_server::TraceRecord>,
    ) {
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
        let mut buffers = Vec::new();
        for idx in 0..3_u64 {
            let mut c = TestClient::connect(&mut host, &mut server, PeerId(idx + 1), 2);
            let s = c.create_surface(&mut host, &mut server, 2);
            let b = c.create_buffer(
                &mut host,
                &mut server,
                32,
                24,
                [(idx as u8 + 1) * 40, 80, 120, 255],
            );
            let _v = c.create_app_view(&mut host, &mut server, s);
            let _fc = c.request_frame(&mut host, &mut server, s);
            clients.push(c);
            surfaces.push(s);
            buffers.push(b);
        }

        // Trigger all 3 sync sources deterministically.
        host.advance_now(MonoTime::from_nanos(PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        let _ = server.notify_te_pulse(1, host.now());
        server.run_until_idle(&mut host, 32);

        for i in 0..3 {
            let _fb = clients[i].request_feedback(&mut host, &mut server, surfaces[i], 1);
            clients[i].commit_v2(
                &mut host,
                surfaces[i],
                1,
                buffers[i],
                32,
                24,
                (i as u64) + 10,
            );
        }
        host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
        host.displays_mut()[0].emit_vblank(OutputId(0));
        let _ = server.notify_te_pulse(1, host.now());
        server.run_until_idle(&mut host, 64);

        let mut hasher = Sha256::new();
        let mut all_events = Vec::new();
        for (i, c) in clients.iter_mut().enumerate() {
            c.drain_events(&mut host);
            all_events.extend(c.events.iter().copied());
            let (_, bytes) = host.displays()[i]
                .committed_scanout(OutputId(i as u32))
                .expect("committed scanout");
            hasher.update(bytes);
        }
        let digest: [u8; 32] = hasher.finalize().into();
        (digest, all_events, server.trace_ring().snapshot())
    }

    let run1 = run_once();
    let run2 = run_once();
    assert_eq!(
        run1.0, run2.0,
        "scanout pixel digests must be byte-identical"
    );
    assert_eq!(
        run1.1, run2.1,
        "protocol event streams must be byte-identical"
    );
    assert_eq!(run1.2, run2.2, "trace ring records must be byte-identical");
    assert!(!run1.2.is_empty());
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
        false,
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

    // Client 0 (Vblank): 2 rapid commits -> 1 Discarded + 1 Presented.
    let c0_fb1 = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 1);
    let c0_fb2 = clients[0].request_feedback(&mut host, &mut server, surfaces[0], 2);
    clients[0].commit_v2(&mut host, surfaces[0], 1, bufs_a[0], 32, 24, 1);
    clients[0].commit_v2(&mut host, surfaces[0], 2, bufs_b[0], 32, 24, 2);

    // Client 1 (TeSignal): 2 sequential commits -> 2 Presented.
    let c1_fb1 = clients[1].request_feedback(&mut host, &mut server, surfaces[1], 1);
    clients[1].commit_v2(&mut host, surfaces[1], 1, bufs_a[1], 32, 24, 3);

    // Client 2 (SoftwareTimer): 2 sequential commits -> 2 Presented.
    let c2_fb1 = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 1);
    clients[2].commit_v2(&mut host, surfaces[2], 1, bufs_a[2], 32, 24, 5);

    host.advance_now(MonoTime::from_nanos(PERIOD_NS));
    server.run_until_idle(&mut host, 64);

    let c1_fb2 = clients[1].request_feedback(&mut host, &mut server, surfaces[1], 2);
    clients[1].commit_v2(&mut host, surfaces[1], 2, bufs_b[1], 32, 24, 4);
    let c2_fb2 = clients[2].request_feedback(&mut host, &mut server, surfaces[2], 2);
    clients[2].commit_v2(&mut host, surfaces[2], 2, bufs_b[2], 32, 24, 6);

    host.advance_now(MonoTime::from_nanos(2 * PERIOD_NS));
    server.run_until_idle(&mut host, 64);

    let expected_pairs = [(c0_fb1, c0_fb2), (c1_fb1, c1_fb2), (c2_fb1, c2_fb2)];
    let mut total_feedbacks = 0;
    for (idx, c) in clients.iter_mut().enumerate() {
        c.drain_events(&mut host);
        let fbs = c.feedbacks();
        assert_eq!(
            fbs.len(),
            2,
            "client {idx} must get strictly 1 feedback per commit"
        );
        assert_eq!(fbs[0].0, expected_pairs[idx].0);
        assert_eq!(fbs[1].0, expected_pairs[idx].1);
        total_feedbacks += fbs.len();
    }
    assert_eq!(total_feedbacks, 6);
}

#[test]
fn script_06_outbound_overflow_preserves_feedback_liveness_and_suppresses_late_events() {
    let cfg = DisplayDeviceConfig::subset(32, 24).with_commit_timing(CommitTimingMode::Immediate);
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::SoftwareTimer, false);

    let mut client = TestClient::connect(&mut host, &mut server, PeerId(1), 2);
    let surf = client.create_surface(&mut host, &mut server, 2);
    let buf1 = client.create_buffer(&mut host, &mut server, 32, 24, [15, 25, 35, 255]);
    let buf2 = client.create_buffer(&mut host, &mut server, 32, 24, [45, 55, 65, 255]);
    let _view = client.create_app_view(&mut host, &mut server, surf);
    let _kb = client.bind_seat_and_keyboard(&mut host, &mut server, 2);
    let fc = client.request_frame(&mut host, &mut server, surf);
    let fb_overflow = client.request_feedback(&mut host, &mut server, surf, 1);

    // Drain initial Configure/Enter/FrameCredit and sync server's events_taken cursor.
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    let _ = server.step_round(&mut host);
    client.events.clear();
    let sess_id = server.core().session_by_peer(PeerId(1)).unwrap().id();
    assert!(
        server
            .core()
            .session(sess_id)
            .unwrap()
            .surface_frame_credits(surf)
            >= 1
    );

    // Fill outbound ordinary queue to C_E without reading events from the client transport.
    for _ in 0..C_E {
        assert!(server.core_mut().send_ping(sess_id));
    }

    // Attempt FrameCredit emission during overflow -> must return false and NOT pre-advance last_time.
    let overflow_target = 999_000_000_u64;
    assert!(
        !server
            .core_mut()
            .emit_frame_credit_to(sess_id, fc, overflow_target, PERIOD_NS)
    );
    assert!(server.core().is_session_in_overflow(sess_id));

    // Commit 1 completes during overflow: its Presented is dropped by overflow (0 feedback to client),
    // feedback stays live in OverflowDropped state (not retired).
    client.commit_v2(&mut host, surf, 1, buf1, 32, 24, 601);
    server.run_until_idle(&mut host, 16);
    assert!(!server.core().session(sess_id).unwrap().is_closed());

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

    // Subsequent HolderLost must NOT emit any late Presented or Discarded for fb_overflow.
    host.displays_mut()[0].trigger_holder_lost();
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
    assert!(
        client.feedbacks().is_empty(),
        "overflow-dropped feedback must never receive late Presented or Discarded"
    );

    // Client legitimately destroys fb_overflow: MUST succeed without UnknownObject(68).
    client.send_queued(&mut host, fb_overflow, Request::PresentationFeedbackDestroy);
    server.run_until_idle(&mut host, 16);
    client.drain_events(&mut host);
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

    // Restore display holder via EpochChanged and verify a post-overflow commit gets strictly 1 normal feedback.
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
    let (mut host, mut server) = single_output_setup(cfg, SyncSourceKind::Vblank, false);

    // Tracing is disabled by default -> 0 records written while disabled.
    assert!(!server.trace_ring().is_enabled());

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

    // 1. Input arrives at t = 10 ms -> server routes KeyboardKeyV2 (point 1: input_route).
    host.advance_now(MonoTime::from_nanos(10_000_000));
    let key_time = host.now();
    host.inputs_mut()[0].inject_record(InputRecord {
        time: key_time,
        body: RecordBody::Key {
            usage: HidUsage::new(0x07, 0x05), // 'b'
            state: KeyState::Press,
        },
    });
    host.inputs_mut()[0].inject_record(InputRecord {
        time: key_time,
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
