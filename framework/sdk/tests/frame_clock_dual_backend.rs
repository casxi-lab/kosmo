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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kosmo_proto::{
    Event, FormatSet, InterfaceId, InterfaceList, InterfaceOffer, MAX_FRAME_V2, ObjectId,
    ObjectTable, RawDamageRect, ReplyStatus, Request, decode_request, encode_event,
};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_client::{ChannelServerEnd, ChannelServerMemory, ChannelTransport};
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformCaps, PlatformError, PlatformEvent, PlatformTestHooks,
    PresentationOutcome, ResourceId, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_text::{MATH_BYTES, MATH_FILE, MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::{
    Damage, DamageRect, Epoch, Fx, MonoTime, PixelFormat, Point, Rect, Size,
};
use kosmo_sdk::kosmo_ui::{
    AnimationId, AnimationSpec, App, ColorToken, Command, Control, DEFAULT_FRAME_INTERVAL_NS,
    DrawContext, FrameClock, FrameClockConfig, FrameMetrics, FrameTick, JobPort, Key, Kind,
    Message, Node, Out, PROGRESS_COMPLETE_PPM, Shell, View,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 24;
const FRAME_INTERVAL_NS: u64 = DEFAULT_FRAME_INTERVAL_NS;
const SERVER_MAX_CREDITS: u32 = 2;

fn font_resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
        (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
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

/// Configurable in-process protocol peer modeling real server frame-credit and
/// presentation-feedback semantics:
/// - negotiates `max_session_version` (`1` or `2`);
/// - initial per-surface credits = `0`, capped at `2`;
/// - explicit `emit_vblank` grants at most 1 credit per surface up to `2`;
/// - non-input commits (`trace == 0`) consume 1 credit, input commits (`trace != 0`) do not;
/// - `SurfaceDestroy` emits `PresentationDiscarded` for pending feedbacks;
/// - configurable commit discard set and presentation delay map emit real wire
///   `PresentationDiscarded` and late `PresentationPresented` events.
struct MockProtocolPeer {
    max_session_version: u32,
    table: ObjectTable,
    clock: Arc<AtomicU64>,
    formats: FormatSet,
    keyboard: Option<ObjectId>,
    /// The application views, in the order the client created them.
    views: Vec<ObjectId>,
    /// The damage of each `Surface.Commit` v2, in order.
    commit_damage: Vec<(ObjectId, Vec<RawDamageRect>)>,
    buffers: BTreeMap<ObjectId, (ChannelServerMemory, usize)>,
    frame_credits: BTreeMap<ObjectId, ObjectId>,
    surface_credits: BTreeMap<ObjectId, u32>,
    feedbacks: BTreeMap<(ObjectId, u64), ObjectId>,
    last_frame_target: u64,
    discard_commits: BTreeSet<u64>,
    late_commit_delays_ns: BTreeMap<u64, u64>,
    defer_release_until_vblank: bool,
    deferred_releases: Vec<(ObjectId, u64)>,
    frame_requests: u64,
    credits_sent: u64,
    commits: u64,
    wire_discarded_sent: u64,
}

impl MockProtocolPeer {
    fn new(max_session_version: u32, clock: Arc<AtomicU64>) -> Self {
        Self {
            max_session_version,
            table: ObjectTable::with_session(1).expect("initial table"),
            clock,
            formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
            keyboard: None,
            views: Vec::new(),
            commit_damage: Vec::new(),
            buffers: BTreeMap::new(),
            frame_credits: BTreeMap::new(),
            surface_credits: BTreeMap::new(),
            feedbacks: BTreeMap::new(),
            last_frame_target: 0,
            discard_commits: BTreeSet::new(),
            late_commit_delays_ns: BTreeMap::new(),
            defer_release_until_vblank: false,
            deferred_releases: Vec::new(),
            frame_requests: 0,
            credits_sent: 0,
            commits: 0,
            wire_discarded_sent: 0,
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

    /// Fires one simulated vblank tick, flushing any deferred `Buffer.Released`
    /// events and granting 1 credit per paced surface up to `SERVER_MAX_CREDITS`.
    fn emit_vblank(&mut self, srv: &mut ChannelServerEnd) -> u64 {
        let releases = std::mem::take(&mut self.deferred_releases);
        for (buffer, commit_seq) in releases {
            Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq });
        }
        let now = self.clock.load(Ordering::Relaxed);
        let mut emitted = 0_u64;
        let credits: Vec<(ObjectId, ObjectId)> = self
            .frame_credits
            .iter()
            .map(|(&credit_id, &surf_id)| (credit_id, surf_id))
            .collect();
        for (credit_id, surf_id) in credits {
            let balance = self.surface_credits.entry(surf_id).or_insert(0);
            if *balance < SERVER_MAX_CREDITS {
                *balance += 1;
                let target_time = now
                    .saturating_add(FRAME_INTERVAL_NS)
                    .max(self.last_frame_target);
                self.last_frame_target = target_time;
                Self::post_event(
                    srv,
                    credit_id,
                    &Event::FrameCredit {
                        target_time,
                        interval_ns: FRAME_INTERVAL_NS,
                    },
                );
                self.credits_sent += 1;
                emitted += 1;
            }
        }
        emitted
    }

    fn step(&mut self, srv: &mut ChannelServerEnd) {
        let mut frame = [0_u8; MAX_FRAME_V2];
        while let Some(len) = srv.take_queued(&mut frame) {
            let decoded = decode_request(&frame[..len], &self.table).expect("decode queued");
            match decoded.request {
                Request::SurfaceCommit { seq, buffer, .. } => {
                    self.commits += 1;
                    if let Some((mem, byte_len)) = self.buffers.get(&buffer) {
                        let mut scratch = vec![0_u8; *byte_len];
                        srv.read_memory(mem, &mut scratch).expect("read shm");
                    }
                    if self.defer_release_until_vblank {
                        self.deferred_releases.push((buffer, seq));
                    } else {
                        Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq: seq });
                    }
                }
                Request::SurfaceCommitV2 {
                    seq,
                    buffer,
                    damage,
                    trace,
                } => {
                    self.commits += 1;
                    self.commit_damage
                        .push((decoded.object, damage.as_slice().to_vec()));
                    if let Some((mem, byte_len)) = self.buffers.get(&buffer) {
                        let mut scratch = vec![0_u8; *byte_len];
                        srv.read_memory(mem, &mut scratch).expect("read shm");
                    }
                    if trace == 0
                        && let Some(bal) = self.surface_credits.get_mut(&decoded.object)
                    {
                        *bal = bal.saturating_sub(1);
                    }
                    if self.defer_release_until_vblank {
                        self.deferred_releases.push((buffer, seq));
                    } else {
                        Self::post_event(srv, buffer, &Event::BufferReleased { commit_seq: seq });
                    }
                    if let Some(fb_id) = self.feedbacks.remove(&(decoded.object, seq)) {
                        let _ = self.table.remove(fb_id);
                        if self.discard_commits.contains(&seq) {
                            self.wire_discarded_sent += 1;
                            Self::post_event(
                                srv,
                                fb_id,
                                &Event::PresentationDiscarded {
                                    commit_seq: seq,
                                    trace,
                                },
                            );
                        } else {
                            let delay = self.late_commit_delays_ns.get(&seq).copied().unwrap_or(0);
                            let time = self.clock.load(Ordering::Relaxed).saturating_add(delay);
                            Self::post_event(
                                srv,
                                fb_id,
                                &Event::PresentationPresented {
                                    commit_seq: seq,
                                    time,
                                    trace,
                                },
                            );
                        }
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
                    self.frame_credits.retain(|&fc, &mut surf| {
                        if surf == decoded.object {
                            let _ = self.table.remove(fc);
                            false
                        } else {
                            true
                        }
                    });
                    self.surface_credits.remove(&decoded.object);
                    let retired: Vec<((ObjectId, u64), ObjectId)> = self
                        .feedbacks
                        .iter()
                        .filter(|((surf, _), _)| *surf == decoded.object)
                        .map(|(&k, &v)| (k, v))
                        .collect();
                    for ((_, commit_seq), fb_id) in retired {
                        self.feedbacks.remove(&(decoded.object, commit_seq));
                        let _ = self.table.remove(fb_id);
                        self.wire_discarded_sent += 1;
                        Self::post_event(
                            srv,
                            fb_id,
                            &Event::PresentationDiscarded {
                                commit_seq,
                                trace: 0,
                            },
                        );
                    }
                }
                Request::PresentationFeedbackDestroy => {
                    let _ = self.table.remove(decoded.object);
                    self.feedbacks.retain(|_, &mut fb| fb != decoded.object);
                }
                Request::FrameCreditDestroy => {
                    let _ = self.table.remove(decoded.object);
                    if let Some(surf) = self.frame_credits.remove(&decoded.object)
                        && !self.frame_credits.values().any(|&s| s == surf)
                    {
                        self.surface_credits.remove(&surf);
                    }
                }
                Request::AppViewDestroy
                | Request::PopupDestroy
                | Request::KeyboardDestroy
                | Request::SeatDestroy => {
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
                    let negotiated = session_version.min(self.max_session_version);
                    self.table = ObjectTable::with_session(negotiated).expect("table");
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
                    self.keyboard = Some(new_id);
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
                    self.views.push(new_id);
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
                Request::CreatePopup {
                    new_id,
                    version,
                    anchor_x,
                    anchor_y,
                    width,
                    height,
                    ..
                } => {
                    self.table
                        .insert_client(new_id, InterfaceId::Popup, version)
                        .expect("insert popup");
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
                        &Event::PopupConfigure {
                            x: anchor_x,
                            y: anchor_y,
                            width,
                            height,
                        },
                    );
                }
                Request::SurfaceRequestFrame {
                    new_id, version, ..
                } => {
                    self.frame_requests += 1;
                    self.table
                        .insert_client(new_id, InterfaceId::FrameCredit, version)
                        .expect("insert frame credit");
                    self.frame_credits.insert(new_id, decoded.object);
                    self.surface_credits.entry(decoded.object).or_insert(0);
                    Self::send_reply(
                        srv,
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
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

struct DisplayHarness {
    backend: DisplayBackend<ChannelTransport>,
    surface: SurfaceId,
    srv: ChannelServerEnd,
    peer: Arc<Mutex<MockProtocolPeer>>,
}

impl DisplayHarness {
    fn new(
        max_session_version: u32,
        discard_commits: BTreeSet<u64>,
        late_commit_delays_ns: BTreeMap<u64, u64>,
    ) -> Self {
        let clock = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock);
        let (mut transport, srv) = ChannelTransport::new_pair(move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        });
        let mut raw_peer = MockProtocolPeer::new(max_session_version, Arc::clone(&clock));
        raw_peer.discard_commits = discard_commits;
        raw_peer.late_commit_delays_ns = late_commit_delays_ns;
        let peer = Arc::new(Mutex::new(raw_peer));
        let peer_cb = Arc::clone(&peer);
        transport.set_step_hook(move |srv| {
            peer_cb.lock().unwrap().step(srv);
        });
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
        Self {
            backend,
            surface,
            srv,
            peer,
        }
    }

    fn emit_vblank(&mut self) -> u64 {
        let mut peer = self.peer.lock().unwrap();
        peer.step(&mut self.srv);
        peer.emit_vblank(&mut self.srv)
    }

    /// Tells the client that its event queue has overflowed.
    fn overflow(&mut self) {
        let keyboard = self.peer.lock().unwrap().keyboard.expect("keyboard");
        MockProtocolPeer::post_event(&mut self.srv, keyboard, &Event::KeyboardOverflow);
    }

    /// Runs rounds until one takes no event and draws nothing, and returns the
    /// region of each frame.
    fn run_until_quiet(
        &mut self,
        shell: &mut Shell<AnimatedApp>,
    ) -> Vec<(SurfaceId, Vec<DamageRect>)> {
        let mut drawn = Vec::new();
        for _ in 0..16 {
            let end = shell
                .step_frame_round(&mut self.backend, Some(MonoTime::ZERO), |app, ticks| {
                    app.apply_ticks(ticks);
                })
                .expect("round");
            if end.wait != WaitEnd::Events && end.output.frames.is_empty() {
                return drawn;
            }
            for (surface, _, damage) in &end.output.frames {
                drawn.push((*surface, damage.rects().to_vec()));
            }
        }
        panic!("the rounds do not end: {drawn:?}");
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

/// Creates a popup over the top left corner of `parent`.
fn open_popup(platform: &mut impl Platform, parent: SurfaceId) -> SurfaceId {
    platform
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent,
                anchor: DamageRect::new(0, 0, 8, 8).unwrap(),
            },
            size: PixelSize::new(WIDTH, HEIGHT).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .expect("popup")
}

#[derive(Debug, PartialEq, Eq)]
struct RunCapture {
    frames: Vec<Vec<u8>>,
    /// How many of the frames draw a single pixel.
    one_pixel_frames: usize,
    end_pixels: Vec<u8>,
    tick_log: Vec<TickLogEntry>,
    metrics: FrameMetrics,
    final_deadline: Option<MonoTime>,
}

fn is_one_pixel(damage: &Damage) -> bool {
    damage.rects() == [DamageRect::new(0, 0, 1, 1).unwrap()]
}

fn run_idle_scenario<P: Platform + PlatformTestHooks>(
    platform: &mut P,
    surface: SurfaceId,
) -> (Vec<u8>, FrameMetrics, Option<MonoTime>, usize) {
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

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

fn run_headless_animation(
    platform: &mut HeadlessBackend,
    surface: SurfaceId,
    specs: &[AnimationSpec],
    inject_throttle: bool,
) -> RunCapture {
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    let _ = shell
        .step_frame_round(platform, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    let _ = shell
        .step_frame_round(platform, None, |app, ticks| app.apply_ticks(ticks))
        .expect("settle initial frame");

    for &spec in specs {
        let id = shell.frame_clock_mut().start(surface, spec).unwrap();
        shell.app_mut().slots.push(id);
    }
    let initial_reqs = shell.schedule_frame_requests(platform).unwrap();
    assert_eq!(initial_reqs, 1);

    let mut frames = Vec::new();
    let mut one_pixel_frames = 0;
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
            .step_frame_round(platform, shell.next_deadline(), |app, ticks| {
                app.apply_ticks(ticks);
            })
            .expect("animated round");
        if !round.output.frames.is_empty() {
            assert_eq!(round.output.frames.len(), 1);
            one_pixel_frames += usize::from(is_one_pixel(&round.output.frames[0].2));
            let pixels = platform
                .read_back(surface)
                .unwrap()
                .expect("presented frame")
                .bytes
                .to_vec();
            frames.push(pixels);
        }
    }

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
        one_pixel_frames,
        end_pixels,
        tick_log: shell.app().tick_log.clone(),
        metrics: shell.frame_clock().metrics(),
        final_deadline: shell.next_deadline(),
    }
}

fn run_display_animation(
    harness: &mut DisplayHarness,
    specs: &[AnimationSpec],
) -> (RunCapture, usize) {
    let surface = harness.surface;
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    let _ = shell
        .step_frame_round(&mut harness.backend, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    let _ = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settle initial frame");

    for &spec in specs {
        let id = shell.frame_clock_mut().start(surface, spec).unwrap();
        shell.app_mut().slots.push(id);
    }
    let initial_reqs = shell.schedule_frame_requests(&mut harness.backend).unwrap();
    assert_eq!(initial_reqs, 1);

    let mut frames = Vec::new();
    let mut one_pixel_frames = 0;
    let mut tick_idx = 0_u64;
    while !shell.frame_clock().is_idle() && tick_idx < 32 {
        // Explicit vblank fires at the start of the interval (matching HeadlessBackend
        // target_time = tick_idx * FRAME_INTERVAL_NS + FRAME_INTERVAL_NS).
        harness.emit_vblank();

        let round = shell
            .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
                app.apply_ticks(ticks);
            })
            .expect("animated round");
        if !round.output.frames.is_empty() {
            assert_eq!(round.output.frames.len(), 1);
            one_pixel_frames += usize::from(is_one_pixel(&round.output.frames[0].2));
            let pixels = harness
                .backend
                .read_back(surface)
                .unwrap()
                .expect("presented frame")
                .bytes
                .to_vec();
            frames.push(pixels);
        }

        tick_idx += 1;
        let now = MonoTime::from_nanos(tick_idx * FRAME_INTERVAL_NS);
        harness.backend.advance_to(now).unwrap();
    }

    let settle = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settle final frame");
    assert!(settle.output.frames.is_empty());
    assert!(shell.frame_clock().is_idle());

    let end_pixels = harness
        .backend
        .read_back(surface)
        .unwrap()
        .expect("end pixels")
        .bytes
        .to_vec();
    let pending_feedbacks = harness.backend.pending_feedback_count();
    (
        RunCapture {
            frames,
            one_pixel_frames,
            end_pixels,
            tick_log: shell.app().tick_log.clone(),
            metrics: shell.frame_clock().metrics(),
            final_deadline: shell.next_deadline(),
        },
        pending_feedbacks,
    )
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

    let mut display = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let (d_pixels, d_metrics, d_deadline, d_extra) =
        run_idle_scenario(&mut display.backend, display.surface);
    assert_eq!(d_extra, 0);
    assert_eq!(d_metrics.frame_requests_sent, 0);
    assert_eq!(d_metrics.ticks_drawn, 0);
    assert_eq!(d_deadline, None);
    assert_eq!(display.peer.lock().unwrap().frame_requests, 0);
    assert_eq!(display.peer.lock().unwrap().commits, 1);
    assert_eq!(display.backend.pending_feedback_count(), 0);
    assert_eq!(h_pixels, d_pixels);
    display.backend.shutdown().unwrap();
}

#[test]
fn virtual_clock_dual_run_is_byte_identical_across_runs_and_backends() {
    let specs = [AnimationSpec::once(MonoTime::ZERO, 6 * FRAME_INTERVAL_NS)];

    let (mut h1, hs1) = new_headless();
    let cap_h1 = run_headless_animation(&mut h1, hs1, &specs, false);
    h1.shutdown().unwrap();

    let (mut h2, hs2) = new_headless();
    let cap_h2 = run_headless_animation(&mut h2, hs2, &specs, false);
    h2.shutdown().unwrap();

    let mut d1 = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let (cap_d1, pending_d1) = run_display_animation(&mut d1, &specs);
    assert_eq!(pending_d1, 0);
    // Persistent single FrameCredit created once for the entire animation.
    assert_eq!(d1.peer.lock().unwrap().frame_requests, 1);
    d1.backend.shutdown().unwrap();

    let mut d2 = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let (cap_d2, pending_d2) = run_display_animation(&mut d2, &specs);
    assert_eq!(pending_d2, 0);
    d2.backend.shutdown().unwrap();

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
    let cap_h = run_headless_animation(&mut headless, hs, &specs, false);
    headless.shutdown().unwrap();

    let mut display = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let (cap_d, pending_d) = run_display_animation(&mut display, &specs);
    assert_eq!(pending_d, 0);
    // Only 1 wire Surface.RequestFrame created for the surface's lifetime.
    assert_eq!(display.peer.lock().unwrap().frame_requests, 1);
    display.backend.shutdown().unwrap();

    assert_eq!(cap_h.tick_log[0].1.len(), 3);
    assert_eq!(cap_d.tick_log[0].1.len(), 3);
    assert_eq!(cap_h.frames.len() as u64, cap_h.metrics.ticks_drawn);
    assert_eq!(cap_d.frames.len() as u64, cap_d.metrics.ticks_drawn);
    assert_eq!(cap_h.metrics.frame_requests_sent, cap_h.metrics.ticks_drawn);
    assert_eq!(cap_d.metrics.frame_requests_sent, cap_d.metrics.ticks_drawn);
    assert_eq!(cap_h.end_pixels, cap_d.end_pixels);
    assert_eq!(cap_h.final_deadline, None);
    assert_eq!(cap_d.final_deadline, None);
}

/// Of the ticks of `throttled`, fewer draw than of `normal`. Each tick still
/// ends in one frame, and that of a skipped one is a single pixel, unless a
/// discarded frame is drawn again with it.
fn assert_fewer_ticks_draw(throttled: &RunCapture, normal: &RunCapture) {
    for run in [throttled, normal] {
        let ticks = run.metrics.ticks_drawn + run.metrics.ticks_skipped;
        assert_eq!(run.frames.len() as u64, ticks);
    }
    assert!(throttled.metrics.ticks_drawn < normal.metrics.ticks_drawn);
    assert_eq!(normal.metrics.ticks_skipped, 0);
    assert_eq!(normal.one_pixel_frames, 0);
    let skipped = throttled.metrics.ticks_skipped;
    let at_least = skipped - throttled.metrics.discarded_frames;
    assert!(at_least > 0);
    assert!((at_least..=skipped).contains(&(throttled.one_pixel_frames as u64)));
}

#[test]
fn throttled_run_skips_frames_and_matches_unthrottled_end_state_pixels_on_both_backends() {
    let specs = [
        AnimationSpec::once(MonoTime::ZERO, 8 * FRAME_INTERVAL_NS),
        AnimationSpec::once(MonoTime::ZERO, 8 * FRAME_INTERVAL_NS),
    ];

    let (mut h_norm, hsn) = new_headless();
    let cap_h_norm = run_headless_animation(&mut h_norm, hsn, &specs, false);
    h_norm.shutdown().unwrap();

    let (mut h_throt, hst) = new_headless();
    let cap_h_throt = run_headless_animation(&mut h_throt, hst, &specs, true);
    h_throt.shutdown().unwrap();

    assert_fewer_ticks_draw(&cap_h_throt, &cap_h_norm);
    assert_eq!(
        cap_h_throt.end_pixels, cap_h_norm.end_pixels,
        "headless throttled run must reach byte-identical end-state pixels"
    );

    // Display backend: real wire PresentationDiscarded (commit #2) and late
    // PresentationPresented overrun (commit #4, after the skipped tick's #3) — no manual
    // PlatformTestHooks::inject!
    let mut d_norm = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let (cap_d_norm, pending_norm) = run_display_animation(&mut d_norm, &specs);
    assert_eq!(pending_norm, 0);
    d_norm.backend.shutdown().unwrap();

    let discards = BTreeSet::from([2_u64]);
    let delays = BTreeMap::from([(4_u64, 4 * FRAME_INTERVAL_NS)]);
    let mut d_throt = DisplayHarness::new(2, discards, delays);
    let (cap_d_throt, pending_throt) = run_display_animation(&mut d_throt, &specs);
    assert_eq!(pending_throt, 0, "wire Discarded must reclaim feedback map");
    assert_eq!(
        d_throt.peer.lock().unwrap().wire_discarded_sent,
        1,
        "peer must have delivered real wire PresentationDiscarded"
    );
    assert_eq!(cap_d_throt.metrics.discarded_frames, 1);
    assert_eq!(cap_d_throt.metrics.overrun_frames, 1);
    assert_fewer_ticks_draw(&cap_d_throt, &cap_d_norm);
    assert_eq!(
        cap_d_throt.end_pixels, cap_d_norm.end_pixels,
        "display throttled run must reach byte-identical end-state pixels"
    );
    assert_eq!(cap_h_throt.end_pixels, cap_d_throt.end_pixels);
    d_throt.backend.shutdown().unwrap();
}

#[test]
fn delayed_credit_suppresses_stale_deadline_and_bounds_rounds() {
    let mut harness = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let surface = harness.surface;
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    let _ = shell
        .step_frame_round(&mut harness.backend, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    let _ = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settle");

    let id = shell
        .frame_clock_mut()
        .start(
            surface,
            AnimationSpec::once(MonoTime::ZERO, 2 * FRAME_INTERVAL_NS),
        )
        .unwrap();
    shell.app_mut().slots.push(id);

    // Run one round which issues request_frame; peer has NOT sent Credit yet.
    let _ = shell
        .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("arm request_frame");
    assert_eq!(
        shell.next_deadline(),
        None,
        "in-flight paced frame_requested must not leave a stale past deadline"
    );

    // Advance virtual clock far past 1 interval while peer delays Credit:
    // next_deadline remains None and wait ends Idle (no tight spin).
    harness
        .backend
        .advance_to(MonoTime::from_nanos(5 * FRAME_INTERVAL_NS))
        .unwrap();
    let idle_round = shell
        .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("delayed credit wait");
    assert!(idle_round.output.frames.is_empty());
    assert_eq!(shell.next_deadline(), None);

    // When the delayed Credit finally arrives, animation completes cleanly in 1 round.
    harness.emit_vblank();
    let final_round = shell
        .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("delayed credit delivered");
    assert_eq!(final_round.output.frames.len(), 1);
    assert!(shell.frame_clock().is_idle());
    assert_eq!(shell.next_deadline(), None);
    harness.backend.shutdown().unwrap();
}

/// Runs an animation that never completes for 64 server frames, after
/// discarded frames have throttled it to every `stride`th tick, and returns
/// how many server frames came after the last one with a tick, and after the
/// last one in which it was drawn.
fn server_frames_after_the_last_tick(stride: u32) -> (u64, u64) {
    let mut harness = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let surface = harness.surface;
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);
    *shell.frame_clock_mut() = FrameClock::new(FrameClockConfig {
        max_throttle_stride: stride,
        ..FrameClockConfig::default()
    });
    harness.run_until_quiet(&mut shell);

    let spec = AnimationSpec::repeating(MonoTime::ZERO, 1_000 * FRAME_INTERVAL_NS);
    let id = shell.frame_clock_mut().start(surface, spec).unwrap();
    shell.app_mut().slots.push(id);
    assert_eq!(
        shell.schedule_frame_requests(&mut harness.backend).unwrap(),
        1
    );
    for commit_seq in 0..u64::from(stride.ilog2()) {
        let feedback = PlatformEvent::PresentationFeedback {
            surface,
            commit_seq: 900 + commit_seq,
            outcome: PresentationOutcome::Discarded,
        };
        harness.backend.inject(feedback).unwrap();
    }

    let (mut last_tick, mut last_drawn) = (0, 0);
    for vblank in 1..=64 {
        let now = MonoTime::from_nanos(vblank * FRAME_INTERVAL_NS);
        harness.backend.advance_to(now).unwrap();
        harness.emit_vblank();
        let before = shell.frame_clock().metrics();
        harness.run_until_quiet(&mut shell);
        let after = shell.frame_clock().metrics();
        if vblank == 1 {
            // The discards came before the tick, which is skipped.
            assert_eq!(after.ticks_drawn, 0);
            assert_eq!(shell.frame_clock().throttle_stride(surface), stride);
        }
        if after.ticks_drawn > before.ticks_drawn {
            last_drawn = vblank;
        }
        if after.ticks_drawn + after.ticks_skipped > before.ticks_drawn + before.ticks_skipped {
            last_tick = vblank;
        }
    }
    harness.backend.shutdown().unwrap();
    (64 - last_tick, 64 - last_drawn)
}

/// The server gives a tick for each commit and keeps at most two. A tick that
/// the client skipped without a commit would leave its credit unused, and
/// after two of them the animation would stop.
#[test]
fn an_animation_throttled_to_every_4th_or_8th_tick_does_not_stop() {
    for stride in [4, 8] {
        let (without_tick, without_drawing) = server_frames_after_the_last_tick(stride);
        assert_eq!(without_tick, 0, "stride {stride}");
        assert!(without_drawing < 8, "stride {stride}: {without_drawing}");
    }
}

/// Presents `surface` once and gives the surface and the commit number of each
/// feedback, and whether the commit was dropped.
fn feedback_of(platform: &mut impl Platform, surface: SurfaceId) -> Vec<(SurfaceId, u64, bool)> {
    let corner = [DamageRect::new(0, 0, 1, 1).unwrap()];
    platform.present(surface, &corner).unwrap();
    // The buffer is not given back yet, so this one takes no number.
    assert_eq!(platform.present(surface, &corner), Err(PlatformError::Busy));
    let mut events = Vec::new();
    while platform.wait(Some(MonoTime::ZERO), &mut events).unwrap() == WaitEnd::Events {}
    let feedback = events.iter().filter_map(|event| match event {
        PlatformEvent::PresentationFeedback {
            surface,
            commit_seq,
            outcome,
        } => Some((
            *surface,
            *commit_seq,
            *outcome == PresentationOutcome::Discarded,
        )),
        _ => None,
    });
    feedback.collect()
}

/// Presents `main` and a popup in turns and checks the commit numbers of their
/// feedback.
fn check_commit_numbers(platform: &mut impl Platform, main: SurfaceId) {
    let popup = open_popup(platform, main);
    let mut numbers = Vec::new();
    for surface in [main, popup, popup, main, main] {
        numbers.extend(feedback_of(platform, surface));
    }
    assert_eq!(
        numbers,
        [(main, 1), (popup, 1), (popup, 2), (main, 2), (main, 3)]
            .map(|(surface, number)| (surface, number, false))
    );
}

#[test]
fn both_backends_number_the_commits_of_each_surface_from_1() {
    let (mut headless, main) = new_headless();
    check_commit_numbers(&mut headless, main);
    headless.shutdown().unwrap();

    let mut harness = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let main = harness.surface;
    check_commit_numbers(&mut harness.backend, main);
    // A dropped commit is reported with the number of its surface too, here the
    // fourth, which is the sixth of the session.
    {
        let mut peer = harness.peer.lock().unwrap();
        assert_eq!(peer.commits, 5);
        peer.discard_commits = BTreeSet::from([6]);
    }
    assert_eq!(feedback_of(&mut harness.backend, main), [(main, 4, true)]);
    harness.backend.shutdown().unwrap();
}

/// A popup has presented, so the wire's commit numbers run ahead of those of
/// the main surface. When dropped frames slow the animation of the main
/// surface down, frames in time still make it fast again: the frame clock
/// finds the draw of a feedback by the surface's own number.
#[test]
fn a_throttled_animation_recovers_after_a_popup_has_presented() {
    let mut harness = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let surface = harness.surface;
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);
    harness.run_until_quiet(&mut shell);
    let popup = open_popup(&mut harness.backend, surface);
    let drawn = harness.run_until_quiet(&mut shell);
    assert!(drawn.iter().any(|(drawn, _)| *drawn == popup), "{drawn:?}");

    // The first tick and the whole redraw that follows it are dropped.
    {
        let mut peer = harness.peer.lock().unwrap();
        peer.discard_commits = BTreeSet::from([peer.commits + 1, peer.commits + 2]);
    }
    let spec = AnimationSpec::repeating(MonoTime::ZERO, 1_000 * FRAME_INTERVAL_NS);
    let id = shell.frame_clock_mut().start(surface, spec).unwrap();
    shell.app_mut().slots.push(id);
    shell.schedule_frame_requests(&mut harness.backend).unwrap();

    let mut strides = Vec::new();
    for vblank in 1..=64 {
        let now = MonoTime::from_nanos(vblank * FRAME_INTERVAL_NS);
        harness.backend.advance_to(now).unwrap();
        harness.emit_vblank();
        harness.run_until_quiet(&mut shell);
        strides.push(shell.frame_clock().throttle_stride(surface));
    }
    assert_eq!(harness.peer.lock().unwrap().wire_discarded_sent, 2);
    assert_eq!(strides[0], 4, "{strides:?}");
    assert_eq!(strides[63], 1, "{strides:?}");
    harness.backend.shutdown().unwrap();
}

#[test]
fn v1_server_fallback_drives_animations_without_unsupported_error() {
    let mut harness = DisplayHarness::new(1, BTreeSet::new(), BTreeMap::new());
    let surface = harness.surface;
    assert_eq!(harness.backend.welcome().session_version, 1);

    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);
    let _ = shell
        .step_frame_round(&mut harness.backend, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial v1 round");
    let _ = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settle v1 initial frame");

    let id = shell
        .frame_clock_mut()
        .start(
            surface,
            AnimationSpec::once(MonoTime::ZERO, 3 * FRAME_INTERVAL_NS),
        )
        .unwrap();
    shell.app_mut().slots.push(id);

    // Trigger schedule_frame_requests via step_frame_round: request_frame returns
    // Unsupported on v1, so Shell marks the surface unpaced instead of returning Err.
    let arm = shell
        .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("v1 fallback must not fail with Unsupported");
    assert!(arm.output.frames.is_empty());
    assert!(shell.frame_clock().is_unpaced(surface));

    let mut rounds = 0_usize;
    while !shell.frame_clock().is_idle() && rounds < 16 {
        let dl = shell
            .next_deadline()
            .expect("unpaced v1 animation must publish virtual-clock deadline");
        harness.backend.advance_to(dl).unwrap();
        let _ = shell
            .step_frame_round(&mut harness.backend, Some(dl), |app, ticks| {
                app.apply_ticks(ticks);
            })
            .expect("v1 unpaced animation round");
        rounds += 1;
    }

    assert!(shell.frame_clock().is_idle());
    assert_eq!(shell.next_deadline(), None);
    assert_eq!(shell.app().bars_ppm[0], PROGRESS_COMPLETE_PPM);
    assert_eq!(harness.peer.lock().unwrap().frame_requests, 0);
    assert_eq!(
        shell.frame_clock().metrics().frame_requests_sent,
        0,
        "v1 Unsupported rollback must leave frame_requests_sent at 0"
    );
    harness.backend.shutdown().unwrap();
}

#[test]
fn delayed_release_and_throttled_skips_never_spin_or_fast_forward() {
    let discards = BTreeSet::from([2_u64]);
    let mut harness = DisplayHarness::new(2, discards, BTreeMap::new());
    harness.peer.lock().unwrap().defer_release_until_vblank = true;
    let surface = harness.surface;
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    // Initial Configure + initial static frame; release deferred until vblank.
    let _ = shell
        .step_frame_round(&mut harness.backend, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    harness.emit_vblank();
    let _ = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settle initial release");

    // Start animation 1 once to create the persistent FrameCredit, then cancel it
    // and saturate server + client credits to 2 over two idle vblanks.
    let primer = shell
        .frame_clock_mut()
        .start(
            surface,
            AnimationSpec::once(MonoTime::ZERO, FRAME_INTERVAL_NS),
        )
        .unwrap();
    let _ = shell.schedule_frame_requests(&mut harness.backend).unwrap();
    assert!(shell.frame_clock_mut().cancel(primer));
    harness.emit_vblank();
    harness.emit_vblank();
    let _ = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("drain idle credits to cap 2");

    // Start real animation while local_credits == 2 and Buffer.Released is deferred
    // until each vblank (plus commit #2 is Discarded to trigger throttled skips).
    let anim = shell
        .frame_clock_mut()
        .start(
            surface,
            AnimationSpec::once(MonoTime::ZERO, 6 * FRAME_INTERVAL_NS),
        )
        .unwrap();
    shell.app_mut().slots.push(anim);
    let _ = shell.schedule_frame_requests(&mut harness.backend).unwrap();

    let mut vblanks = 0_u64;
    let mut total_rounds = 0_usize;
    let mut max_target_minus_now = 0_u64;
    while !shell.frame_clock().is_idle() && vblanks < 16 {
        let now_ns = vblanks * FRAME_INTERVAL_NS;
        harness
            .backend
            .advance_to(MonoTime::from_nanos(now_ns))
            .unwrap();
        // Run at most 2 rounds per vblank without emitting a new vblank:
        // round 1 processes at most 1 Frame; round 2 must see 0 extra Frames (no spin!).
        let mut frames_this_vblank = 0_usize;
        for _ in 0..2 {
            total_rounds += 1;
            let ticks_before = shell.app().tick_log.len();
            let round = shell
                .step_frame_round(&mut harness.backend, shell.next_deadline(), |app, ticks| {
                    app.apply_ticks(ticks);
                })
                .expect("bounded round");
            if shell.app().tick_log.len() > ticks_before {
                let (sample_t, _) = *shell.app().tick_log.last().unwrap();
                max_target_minus_now = max_target_minus_now.max(sample_t.saturating_sub(now_ns));
            }
            frames_this_vblank += round.output.frames.len();
        }
        assert!(
            frames_this_vblank <= 1,
            "at most 1 frame may be delivered per vblank (got {frames_this_vblank})"
        );
        vblanks += 1;
        harness.emit_vblank();
    }

    assert!(shell.frame_clock().is_idle());
    assert!(shell.frame_clock().metrics().ticks_skipped > 0);
    assert!(
        max_target_minus_now <= FRAME_INTERVAL_NS,
        "animation sample target must never fast-forward past now + interval (delta={max_target_minus_now})"
    );
    assert!(total_rounds <= 32, "round count must stay strictly bounded");
    assert_eq!(shell.app().bars_ppm[0], PROGRESS_COMPLETE_PPM);
    harness.backend.shutdown().unwrap();
}

#[test]
fn discarded_non_animated_commit_re_dirties_and_redraws_next_round() {
    // Discard commit #1 (the initial non-animated static frame).
    let discards = BTreeSet::from([1_u64]);
    let mut harness = DisplayHarness::new(2, discards, BTreeMap::new());
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);

    let first = shell
        .step_frame_round(&mut harness.backend, Some(MonoTime::ZERO), |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("initial round");
    assert_eq!(first.output.frames.len(), 1);

    // Round 2 receives Released + wire PresentationDiscarded for commit #1;
    // Shell must re-dirty the surface and immediately repaint commit #2 even with 0 animations.
    let second = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("discarded redraw round");
    assert_eq!(
        second.output.frames.len(),
        1,
        "Discarded feedback on non-animated surface must trigger a redraw"
    );

    // Round 3 processes commit #2, receives Released + PresentationPresented, and returns idle.
    let third = shell
        .step_frame_round(&mut harness.backend, None, |app, ticks| {
            app.apply_ticks(ticks);
        })
        .expect("settled redraw round");
    assert!(third.output.frames.is_empty());
    assert_eq!(harness.peer.lock().unwrap().commits, 2);
    assert_eq!(harness.backend.pending_feedback_count(), 0);
    harness.backend.shutdown().unwrap();
}

/// The server gives a surface another size and then the first one again, while
/// the client takes no event. It drops both, so what the client sees after the
/// overflow is only the size that it knows, although the server has thrown the
/// surface's picture away.
#[test]
fn an_overflow_has_every_surface_drawn_whole_once_after_a_size_and_back() {
    let mut harness = DisplayHarness::new(2, BTreeSet::new(), BTreeMap::new());
    let first = harness.surface;
    let second = harness
        .backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(WIDTH, HEIGHT).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .expect("second surface");
    let mut shell = Shell::new(AnimatedApp::default(), NoopPort);
    assert_eq!(harness.run_until_quiet(&mut shell).len(), 2);
    harness.peer.lock().unwrap().commit_damage.clear();

    harness.overflow();
    let view = harness.peer.lock().unwrap().views[0];
    MockProtocolPeer::post_event(
        &mut harness.srv,
        view,
        &Event::AppViewConfigure {
            width: WIDTH,
            height: HEIGHT,
        },
    );
    let whole = DamageRect::new(0, 0, WIDTH, HEIGHT).unwrap();
    assert_eq!(
        harness.run_until_quiet(&mut shell),
        [(first, vec![whole]), (second, vec![whole])]
    );
    {
        let peer = harness.peer.lock().unwrap();
        let [(one, one_damage), (other, other_damage)] = &peer.commit_damage[..] else {
            panic!("one commit for each surface: {:?}", peer.commit_damage);
        };
        assert_ne!(one, other);
        assert_eq!(one_damage[..], [RawDamageRect::from(whole)]);
        assert_eq!(other_damage[..], [RawDamageRect::from(whole)]);
    }
    harness.backend.shutdown().unwrap();
}

/// An overflow says nothing about how fast frames can be drawn, so it slows no
/// animation down. A session of version 1 gets no presentation feedback, so
/// there nothing would make it fast again.
#[test]
fn an_overflow_does_not_slow_animations_down() {
    for version in [1, 2] {
        let mut harness = DisplayHarness::new(version, BTreeSet::new(), BTreeMap::new());
        let mut shell = Shell::new(AnimatedApp::default(), NoopPort);
        assert_eq!(harness.run_until_quiet(&mut shell).len(), 1);
        for _ in 0..2 {
            harness.overflow();
            assert_eq!(harness.run_until_quiet(&mut shell).len(), 1);
        }
        assert_eq!(shell.frame_clock().throttle_stride(harness.surface), 1);
        assert_eq!(shell.frame_clock().metrics().discarded_frames, 0);
        harness.backend.shutdown().unwrap();
    }
}
