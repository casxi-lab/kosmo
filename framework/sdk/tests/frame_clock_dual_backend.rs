//! Dual-backend integration tests for [`kosmo_ui::FrameClock`] and [`kosmo_ui::Shell`]
//! running the same virtual-clock animation scenarios on both
//! [`HeadlessBackend`](kosmo_sdk::kosmo_backend_headless::HeadlessBackend) and
//! [`DisplayBackend`](kosmo_sdk::kosmo_backend_display::DisplayBackend).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "dual-backend integration test harness and assertions"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kosmo_proto::{
    Event, FormatSet, InterfaceId, InterfaceList, InterfaceOffer, MAX_FRAME_V2, ObjectId,
    ObjectTable, ReplyStatus, Request, decode_request, encode_event,
};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_client::{ChannelServerEnd, ChannelServerMemory, ChannelTransport};
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformCaps, PlatformEvent, PlatformTestHooks, PresentationOutcome,
    ResourceId, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_sdk::kosmo_text::{MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::{Epoch, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_sdk::kosmo_ui::{
    AnimationId, AnimationSpec, App, ColorToken, Command, Control, DEFAULT_FRAME_INTERVAL_NS,
    DrawContext, FrameMetrics, FrameTick, JobPort, Key, Kind, Message, Node, Out,
    PROGRESS_COMPLETE_PPM, Shell, View,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 24;
const FRAME_INTERVAL_NS: u64 = DEFAULT_FRAME_INTERVAL_NS;

fn font_resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
    ])
}

#[derive(Default)]
struct NoopPort;

impl JobPort for NoopPort {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Ok(())
    }

    fn cancel(&mut self, _: &()) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

/// Three-bar progress control whose horizontal fills track up to 3 animations.
#[derive(Clone, Debug, PartialEq)]
struct BarsControl {
    bars_ppm: [u32; 3],
}

impl Control<AnimatedApp> for BarsControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("animated_bars")
    }

    fn layout(&self, _: &()) -> Node<'_> {
        Node::Fixed(
            Size::new(
                Fx::from_pixels(WIDTH as i32).unwrap(),
                Fx::from_pixels(HEIGHT as i32).unwrap(),
            )
            .unwrap(),
        )
    }

    fn draw(&self, ctx: &mut DrawContext<'_, ()>) {
        let full = Rect::new(
            Point::new(Fx::ZERO, Fx::ZERO),
            Size::new(
                Fx::from_pixels(WIDTH as i32).unwrap(),
                Fx::from_pixels(HEIGHT as i32).unwrap(),
            )
            .unwrap(),
        );
        ctx.fill_rect(full, ColorToken::Background);
        let colors = [ColorToken::Accent, ColorToken::Border, ColorToken::Text];
        for (idx, (&ppm, &color)) in self.bars_ppm.iter().zip(colors.iter()).enumerate() {
            let filled_px =
                ((u64::from(ppm) * u64::from(WIDTH)) / u64::from(PROGRESS_COMPLETE_PPM)) as i32;
            if filled_px > 0 {
                let y = (idx as i32) * 8;
                let bar = Rect::new(
                    Point::new(Fx::ZERO, Fx::from_pixels(y).unwrap()),
                    Size::new(
                        Fx::from_pixels(filled_px).unwrap(),
                        Fx::from_pixels(6).unwrap(),
                    )
                    .unwrap(),
                );
                ctx.fill_rect(bar, color);
            }
        }
    }
}

type SampleEntry = (u64, u32, bool);
type TickLogEntry = (u64, Vec<SampleEntry>);

#[derive(Default)]
struct AnimatedApp {
    slots: Vec<AnimationId>,
    bars_ppm: [u32; 3],
    tick_log: Vec<TickLogEntry>,
}

impl AnimatedApp {
    fn apply_ticks(&mut self, ticks: &[FrameTick]) {
        for tick in ticks {
            let mut recorded = Vec::with_capacity(tick.samples.len());
            for sample in &tick.samples {
                if let Some(idx) = self.slots.iter().position(|&id| id == sample.id)
                    && idx < self.bars_ppm.len()
                {
                    self.bars_ppm[idx] = sample.progress_ppm;
                }
                recorded.push((sample.id.raw(), sample.progress_ppm, sample.completed));
            }
            self.tick_log
                .push((tick.hint.target_time.as_nanos(), recorded));
        }
    }
}

impl App for AnimatedApp {
    type Message = ();
    type Control = BarsControl;
    type Port = NoopPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<BarsControl> {
        View::new(
            Key::new(1),
            BarsControl {
                bars_ppm: self.bars_ppm,
            },
        )
    }

    fn command(&self, _: &Command) -> Option<()> {
        None
    }
}

/// Minimal v2 in-process protocol peer driving `DisplayBackend<ChannelTransport>`
/// with deterministic frame credits and presentation feedback on a shared virtual clock.
struct MockV2Peer {
    table: ObjectTable,
    clock: Arc<AtomicU64>,
    formats: FormatSet,
    buffers: BTreeMap<ObjectId, (ChannelServerMemory, usize)>,
    feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
    last_frame_target: u64,
    frame_requests: Arc<AtomicU64>,
    commits: Arc<AtomicU64>,
}

impl MockV2Peer {
    fn new(clock: Arc<AtomicU64>, frame_requests: Arc<AtomicU64>, commits: Arc<AtomicU64>) -> Self {
        Self {
            table: ObjectTable::with_session(1).expect("initial table"),
            clock,
            formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
            buffers: BTreeMap::new(),
            feedbacks: BTreeMap::new(),
            last_frame_target: 0,
            frame_requests,
            commits,
        }
    }

    fn send_reply(srv: &mut ChannelServerEnd, object: ObjectId, event: &Event) {
        let mut rep = [0_u8; MAX_FRAME_V2];
        let n = encode_event(object, event, &mut rep).expect("encode reply");
        srv.reply(&rep[..n]).expect("send reply");
    }

    fn post_event(srv: &mut ChannelServerEnd, object: ObjectId, event: &Event) {
        let mut ev = [0_u8; MAX_FRAME_V2];
        let n = encode_event(object, event, &mut ev).expect("encode event");
        srv.post(&ev[..n]).expect("post event");
    }

    fn step(&mut self, srv: &mut ChannelServerEnd) {
        let mut frame = [0_u8; MAX_FRAME_V2];
        while let Some(len) = srv.take_queued(&mut frame) {
            let decoded = decode_request(&frame[..len], &self.table).expect("decode queued");
            match decoded.request {
                Request::SurfaceCommitV2 {
                    seq, buffer, trace, ..
                } => {
                    self.commits.fetch_add(1, Ordering::Relaxed);
                    if let Some((mem, byte_len)) = self.buffers.get(&buffer) {
                        let mut scratch = vec![0_u8; *byte_len];
                        srv.read_memory(mem, &mut scratch).expect("read shm");
                    }
                    Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq: seq });
                    if let Some(fb_id) = self.feedbacks.remove(&(decoded.object, seq)) {
                        let _ = self.table.remove(fb_id);
                        let now = self.clock.load(Ordering::Relaxed);
                        Self::post_event(
                            srv,
                            fb_id,
                            &Event::PresentationPresented {
                                commit_seq: seq,
                                time: now,
                                trace,
                            },
                        );
                    }
                }
                Request::BufferDestroy => {
                    let _ = self.table.remove(decoded.object);
                    if let Some((mem, _)) = self.buffers.remove(&decoded.object) {
                        srv.drop_memory(mem);
                    }
                }
                Request::SurfaceDestroy => {
                    let _ = self.table.remove(decoded.object);
                    self.feedbacks.retain(|(surf, _), &mut fb| {
                        if *surf == decoded.object {
                            let _ = self.table.remove(fb);
                            false
                        } else {
                            true
                        }
                    });
                }
                Request::PresentationFeedbackDestroy => {
                    let _ = self.table.remove(decoded.object);
                    self.feedbacks.retain(|_, &mut fb| fb != decoded.object);
                }
                Request::AppViewDestroy
                | Request::KeyboardDestroy
                | Request::SeatDestroy
                | Request::FrameCreditDestroy => {
                    let _ = self.table.remove(decoded.object);
                }
                Request::Pong { .. } => {}
                other => panic!("unexpected queued request: {other:?}"),
            }
        }

        while let Some((len, mem)) = srv.take_call(&mut frame) {
            let decoded = decode_request(&frame[..len], &self.table).expect("decode call");
            match decoded.request {
                Request::Hello {
                    session_version, ..
                } => {
                    let negotiated = session_version.min(2);
                    self.table = ObjectTable::with_session(negotiated).expect("table v2");
                    let mut interfaces = InterfaceList::new();
                    let _ = interfaces.push(InterfaceOffer {
                        interface: InterfaceId::Seat,
                        version: negotiated,
                    });
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Welcome {
                            epoch: Epoch::new(1),
                            formats: self.formats,
                            output_width: WIDTH,
                            output_height: HEIGHT,
                            session_version: negotiated,
                            interfaces,
                        },
                    );
                }
                Request::Bind {
                    interface,
                    version,
                    new_id,
                    ..
                } => {
                    let iface = InterfaceId::from_raw(interface).expect("known iface");
                    self.table
                        .insert_client(new_id, iface, version)
                        .expect("insert global");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::SeatGetKeyboard {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Keyboard, version)
                        .expect("insert kb");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateBuffer {
                    new_id,
                    version,
                    height,
                    stride,
                    ..
                } => {
                    let server_mem = mem.expect("buffer shm");
                    let byte_len =
                        usize::try_from(u64::from(stride) * u64::from(height)).expect("len");
                    self.table
                        .insert_client(new_id, InterfaceId::Buffer, version)
                        .expect("insert buf");
                    self.buffers.insert(new_id, (server_mem, byte_len));
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateSurface {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Surface, version)
                        .expect("insert surface");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                Request::CreateAppView {
                    new_id, version, ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::AppView, version)
                        .expect("insert view");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::AppViewConfigure {
                            width: WIDTH,
                            height: HEIGHT,
                        },
                    );
                }
                Request::SurfaceRequestFrame {
                    new_id, version, ..
                } => {
                    self.frame_requests.fetch_add(1, Ordering::Relaxed);
                    self.table
                        .insert_client(new_id, InterfaceId::FrameCredit, version)
                        .expect("insert frame credit");
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                    let now = self.clock.load(Ordering::Relaxed);
                    let target_time = now
                        .saturating_add(FRAME_INTERVAL_NS)
                        .max(self.last_frame_target);
                    self.last_frame_target = target_time;
                    Self::post_event(
                        srv,
                        new_id,
                        &Event::FrameCredit {
                            target_time,
                            interval_ns: FRAME_INTERVAL_NS,
                        },
                    );
                }
                Request::SurfaceRequestFeedback {
                    new_id,
                    version,
                    commit_seq,
                    ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::PresentationFeedback, version)
                        .expect("insert feedback");
                    self.feedbacks.insert((decoded.object, commit_seq), new_id);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                    );
                }
                other => panic!("unexpected call: {other:?}"),
            }
        }
    }
}

fn new_headless() -> (HeadlessBackend, SurfaceId) {
    let caps = PlatformCaps::new(
        vec![PixelFormat::Rgba8Premul],
        PixelSize::new(WIDTH, HEIGHT).unwrap(),
    );
    let mut backend = HeadlessBackend::new(caps, font_resources());
    let surface = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(WIDTH, HEIGHT).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .expect("headless main surface");
    (backend, surface)
}

fn new_display() -> (
    DisplayBackend<ChannelTransport>,
    SurfaceId,
    ChannelServerEnd,
    Arc<AtomicU64>,
    Arc<AtomicU64>,
) {
    let clock = Arc::new(AtomicU64::new(0));
    let frame_requests = Arc::new(AtomicU64::new(0));
    let commits = Arc::new(AtomicU64::new(0));
    let transport_clock = Arc::clone(&clock);
    let (mut transport, srv) = ChannelTransport::new_pair(move || {
        MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
    });
    let mut peer = MockV2Peer::new(
        Arc::clone(&clock),
        Arc::clone(&frame_requests),
        Arc::clone(&commits),
    );
    transport.set_step_hook(move |srv| peer.step(srv));
    let mut backend =
        DisplayBackend::from_transport_with_virtual_clock(transport, clock, font_resources())
            .expect("display backend handshake");
    let surface = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(WIDTH, HEIGHT).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .expect("display main surface");
    (backend, surface, srv, frame_requests, commits)
}

#[derive(Debug, PartialEq, Eq)]
struct RunCapture {
    frames: Vec<Vec<u8>>,
    end_pixels: Vec<u8>,
    tick_log: Vec<TickLogEntry>,
    metrics: FrameMetrics,
    final_deadline: Option<MonoTime>,
}

fn run_idle_scenario<P: Platform + PlatformTestHooks>(
    platform: &mut P,
    surface: SurfaceId,
) -> (Vec<u8>, FrameMetrics, Option<MonoTime>, usize) {
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    // Initial round processes Configure and draws the initial frame.
    let first = shell
        .step_frame_round(platform, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    assert_eq!(first.output.frames.len(), 1);
    let initial_pixels = platform
        .read_back(surface)
        .unwrap()
        .expect("initial pixels")
        .bytes
        .to_vec();

    // Subsequent rounds with advancing virtual clock and zero animations must
    // schedule zero frames, present zero frames, and leave next_deadline == None.
    let mut extra_presents = 0_usize;
    for step in 1..=8 {
        let now = MonoTime::from_nanos(step * FRAME_INTERVAL_NS);
        platform.advance_to(now).unwrap();
        let round = shell
            .step_frame_round(platform, None, |app, ticks| app.apply_ticks(ticks))
            .expect("idle round");
        extra_presents += round.output.frames.len();
        assert_eq!(shell.next_deadline(), None);
        assert!(shell.frame_clock().is_idle());
    }

    let final_pixels = platform
        .read_back(surface)
        .unwrap()
        .expect("final pixels")
        .bytes
        .to_vec();
    assert_eq!(final_pixels, initial_pixels);
    (
        final_pixels,
        shell.frame_clock().metrics(),
        shell.next_deadline(),
        extra_presents,
    )
}

fn run_animation_scenario<P: Platform + PlatformTestHooks>(
    platform: &mut P,
    surface: SurfaceId,
    specs: &[AnimationSpec],
    inject_throttle: bool,
) -> RunCapture {
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    // Round 0: Configure + initial static frame.
    let _ = shell
        .step_frame_round(platform, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    // Drain Released + PresentationFeedback from initial frame.
    let _ = shell
        .step_frame_round(platform, None, |app, ticks| app.apply_ticks(ticks))
        .expect("settle initial frame");

    // Register all animations on the same surface and issue the coalesced request.
    for &spec in specs {
        let id = shell.frame_clock_mut().start(surface, spec).unwrap();
        shell.app_mut().slots.push(id);
    }
    let initial_reqs = shell.schedule_frame_requests(platform).unwrap();
    assert_eq!(
        initial_reqs, 1,
        "multiple animations on one surface must coalesce into 1 initial request_frame"
    );

    let mut frames = Vec::new();
    let mut tick_idx = 0_u64;
    while !shell.frame_clock().is_idle() && tick_idx < 32 {
        tick_idx += 1;
        let now = MonoTime::from_nanos(tick_idx * FRAME_INTERVAL_NS);
        platform.advance_to(now).unwrap();

        if inject_throttle && tick_idx == 2 {
            platform
                .inject(PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq: 900 + tick_idx,
                    outcome: PresentationOutcome::Discarded,
                })
                .unwrap();
        }
        if inject_throttle && tick_idx == 4 {
            // Simulate a late presentation overrun (target + 3 * interval).
            platform
                .inject(PlatformEvent::PresentationFeedback {
                    surface,
                    commit_seq: 900 + tick_idx,
                    outcome: PresentationOutcome::Presented {
                        time: MonoTime::from_nanos((tick_idx + 4) * FRAME_INTERVAL_NS),
                    },
                })
                .unwrap();
        }

        let round = shell
            .step_frame_round(platform, None, |app, ticks| app.apply_ticks(ticks))
            .expect("animated round");
        if !round.output.frames.is_empty() {
            assert_eq!(
                round.output.frames.len(),
                1,
                "coalesced animations must emit at most 1 frame per interval"
            );
            let pixels = platform
                .read_back(surface)
                .unwrap()
                .expect("presented frame")
                .bytes
                .to_vec();
            frames.push(pixels);
        }
    }

    // Drain any trailing release/feedback and verify clean idle state.
    let settle = shell
        .step_frame_round(platform, None, |app, ticks| app.apply_ticks(ticks))
        .expect("settle final frame");
    assert!(settle.output.frames.is_empty());
    assert!(shell.frame_clock().is_idle());

    let end_pixels = platform
        .read_back(surface)
        .unwrap()
        .expect("end pixels")
        .bytes
        .to_vec();
    RunCapture {
        frames,
        end_pixels,
        tick_log: shell.app().tick_log.clone(),
        metrics: shell.frame_clock().metrics(),
        final_deadline: shell.next_deadline(),
    }
}

#[test]
fn idle_zero_frame_holds_on_both_backends() {
    let (mut headless, hs) = new_headless();
    let (h_pixels, h_metrics, h_deadline, h_extra) = run_idle_scenario(&mut headless, hs);
    assert_eq!(h_extra, 0);
    assert_eq!(h_metrics.frame_requests_sent, 0);
    assert_eq!(h_metrics.ticks_drawn, 0);
    assert_eq!(h_deadline, None);
    headless.shutdown().unwrap();

    let (mut display, ds, _srv, wire_frame_reqs, wire_commits) = new_display();
    let (d_pixels, d_metrics, d_deadline, d_extra) = run_idle_scenario(&mut display, ds);
    assert_eq!(d_extra, 0);
    assert_eq!(d_metrics.frame_requests_sent, 0);
    assert_eq!(d_metrics.ticks_drawn, 0);
    assert_eq!(d_deadline, None);
    assert_eq!(wire_frame_reqs.load(Ordering::Relaxed), 0);
    assert_eq!(wire_commits.load(Ordering::Relaxed), 1);
    assert_eq!(h_pixels, d_pixels);
    display.shutdown().unwrap();
}

#[test]
fn virtual_clock_dual_run_is_byte_identical_across_runs_and_backends() {
    let specs = [AnimationSpec::once(MonoTime::ZERO, 6 * FRAME_INTERVAL_NS)];

    let (mut h1, hs1) = new_headless();
    let cap_h1 = run_animation_scenario(&mut h1, hs1, &specs, false);
    h1.shutdown().unwrap();

    let (mut h2, hs2) = new_headless();
    let cap_h2 = run_animation_scenario(&mut h2, hs2, &specs, false);
    h2.shutdown().unwrap();

    let (mut d1, ds1, _srv1, _, _) = new_display();
    let cap_d1 = run_animation_scenario(&mut d1, ds1, &specs, false);
    d1.shutdown().unwrap();

    let (mut d2, ds2, _srv2, _, _) = new_display();
    let cap_d2 = run_animation_scenario(&mut d2, ds2, &specs, false);
    d2.shutdown().unwrap();

    assert_eq!(
        cap_h1, cap_h2,
        "headless repeated runs must be byte-identical"
    );
    assert_eq!(
        cap_d1, cap_d2,
        "display repeated runs must be byte-identical"
    );
    assert_eq!(
        cap_h1.frames, cap_d1.frames,
        "headless and display backends must render byte-identical frame sequences"
    );
    assert_eq!(cap_h1.tick_log, cap_d1.tick_log);
    assert_eq!(cap_h1.final_deadline, None);
    assert_eq!(cap_d1.final_deadline, None);
    assert!(cap_h1.frames.len() >= 5);
}

#[test]
fn multiple_animations_coalesce_to_one_frame_per_interval_on_both_backends() {
    let specs = [
        AnimationSpec::once(MonoTime::ZERO, 3 * FRAME_INTERVAL_NS),
        AnimationSpec::once(MonoTime::ZERO, 5 * FRAME_INTERVAL_NS),
        AnimationSpec::once(MonoTime::ZERO, 6 * FRAME_INTERVAL_NS),
    ];

    let (mut headless, hs) = new_headless();
    let cap_h = run_animation_scenario(&mut headless, hs, &specs, false);
    headless.shutdown().unwrap();

    let (mut display, ds, _srv, wire_frame_reqs, _) = new_display();
    let cap_d = run_animation_scenario(&mut display, ds, &specs, false);
    display.shutdown().unwrap();

    // Each interval draws at most once; the first tick carries all 3 animations together.
    assert_eq!(cap_h.tick_log[0].1.len(), 3);
    assert_eq!(cap_d.tick_log[0].1.len(), 3);
    assert_eq!(cap_h.frames.len() as u64, cap_h.metrics.ticks_drawn);
    assert_eq!(cap_d.frames.len() as u64, cap_d.metrics.ticks_drawn);
    assert_eq!(cap_h.metrics.frame_requests_sent, cap_h.metrics.ticks_drawn);
    assert_eq!(
        wire_frame_reqs.load(Ordering::Relaxed),
        cap_d.metrics.ticks_drawn
    );
    assert_eq!(cap_h.end_pixels, cap_d.end_pixels);
    assert_eq!(cap_h.final_deadline, None);
    assert_eq!(cap_d.final_deadline, None);
}

#[test]
fn throttled_run_skips_frames_and_matches_unthrottled_end_state_pixels_on_both_backends() {
    let specs = [
        AnimationSpec::once(MonoTime::ZERO, 8 * FRAME_INTERVAL_NS),
        AnimationSpec::once(MonoTime::ZERO, 8 * FRAME_INTERVAL_NS),
    ];

    let (mut h_norm, hsn) = new_headless();
    let cap_h_norm = run_animation_scenario(&mut h_norm, hsn, &specs, false);
    h_norm.shutdown().unwrap();

    let (mut h_throt, hst) = new_headless();
    let cap_h_throt = run_animation_scenario(&mut h_throt, hst, &specs, true);
    h_throt.shutdown().unwrap();

    assert!(cap_h_throt.metrics.ticks_skipped > 0);
    assert!(cap_h_throt.frames.len() < cap_h_norm.frames.len());
    assert_eq!(
        cap_h_throt.end_pixels, cap_h_norm.end_pixels,
        "headless throttled run must reach byte-identical end-state pixels"
    );

    let (mut d_norm, dsn, _srvn, _, _) = new_display();
    let cap_d_norm = run_animation_scenario(&mut d_norm, dsn, &specs, false);
    d_norm.shutdown().unwrap();

    let (mut d_throt, dst, _srvt, _, _) = new_display();
    let cap_d_throt = run_animation_scenario(&mut d_throt, dst, &specs, true);
    d_throt.shutdown().unwrap();

    assert!(cap_d_throt.metrics.ticks_skipped > 0);
    assert!(cap_d_throt.frames.len() < cap_d_norm.frames.len());
    assert_eq!(
        cap_d_throt.end_pixels, cap_d_norm.end_pixels,
        "display throttled run must reach byte-identical end-state pixels"
    );
    assert_eq!(cap_h_throt.end_pixels, cap_d_throt.end_pixels);
}
