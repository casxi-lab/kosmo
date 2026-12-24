//! Unit and behavioral tests for [`kosmo_ui::FrameClock`]:
//! idle zero-frame invariant, deterministic time-based sampling, multi-animation
//! coalescing, and budget overrun / discarded-frame throttling with recovery.

use kosmo_platform::{FrameHint, PresentationOutcome, SurfaceId};
use kosmo_types::MonoTime;
use kosmo_ui::{
    AnimationSpec, DEFAULT_FRAME_INTERVAL_NS, FrameClock, FrameClockConfig, FrameClockError,
    FrameDecision, MAX_ANIMATIONS, PROGRESS_COMPLETE_PPM,
};

fn hint(target_ns: u64, interval_ns: u64) -> FrameHint {
    FrameHint {
        target_time: MonoTime::from_nanos(target_ns),
        interval_ns,
    }
}

#[test]
fn idle_frame_clock_emits_no_deadlines_or_requests() {
    let mut clock = FrameClock::default();
    let s = SurfaceId::new(1);

    assert!(clock.is_idle());
    assert_eq!(clock.active_count(), 0);
    assert_eq!(clock.next_deadline(), None);
    assert!(clock.surfaces_needing_frame().is_empty());
    assert!(!clock.begin_frame_request(s));
    assert_eq!(
        clock.on_frame_hint(s, hint(16_666_667, DEFAULT_FRAME_INTERVAL_NS)),
        FrameDecision::Idle
    );
    assert_eq!(clock.metrics().frame_requests_sent, 0);
    assert_eq!(clock.metrics().ticks_drawn, 0);
}

#[test]
fn multiple_animations_coalesce_into_single_request_and_tick() {
    let mut clock = FrameClock::default();
    let s = SurfaceId::new(1);

    let a1 = clock
        .start(s, AnimationSpec::once(MonoTime::from_nanos(0), 100))
        .unwrap();
    let a2 = clock
        .start(s, AnimationSpec::once(MonoTime::from_nanos(0), 200))
        .unwrap();
    let a3 = clock
        .start(s, AnimationSpec::repeating(MonoTime::from_nanos(0), 50))
        .unwrap();

    assert!(!clock.is_idle());
    assert_eq!(clock.active_count(), 3);
    assert_eq!(clock.surfaces_needing_frame(), vec![s]);

    // First request succeeds; duplicate requests while in flight coalesce.
    assert!(clock.begin_frame_request(s));
    assert!(!clock.begin_frame_request(s));
    assert!(!clock.begin_frame_request(s));
    assert_eq!(clock.metrics().frame_requests_sent, 1);
    assert_eq!(clock.metrics().frame_requests_coalesced, 2);

    // One FrameHint advances all 3 animations together in ascending id order.
    let FrameDecision::Draw(tick1) = clock.on_frame_hint(s, hint(100, 50)) else {
        panic!("expected Draw decision");
    };
    assert_eq!(tick1.samples.len(), 3);
    assert_eq!(tick1.samples[0].id, a1);
    assert_eq!(tick1.samples[0].progress_ppm, PROGRESS_COMPLETE_PPM);
    assert!(tick1.samples[0].completed);
    assert_eq!(tick1.samples[1].id, a2);
    assert_eq!(tick1.samples[1].progress_ppm, 500_000);
    assert!(!tick1.samples[1].completed);
    assert_eq!(tick1.samples[2].id, a3);
    assert_eq!(tick1.samples[2].progress_ppm, 0);
    assert!(!tick1.samples[2].completed);

    // a1 completed automatically; a2 and a3 remain active.
    assert_eq!(clock.active_count(), 2);
    assert_eq!(clock.surfaces_needing_frame(), vec![s]);

    // Cancel repeating a3, complete a2 -> clock returns to idle zero-frame.
    assert!(clock.cancel(a3));
    assert!(!clock.cancel(a3));
    assert!(clock.begin_frame_request(s));
    let FrameDecision::Draw(tick2) = clock.on_frame_hint(s, hint(200, 50)) else {
        panic!("expected final Draw decision");
    };
    assert_eq!(tick2.samples.len(), 1);
    assert_eq!(tick2.samples[0].id, a2);
    assert_eq!(tick2.samples[0].progress_ppm, PROGRESS_COMPLETE_PPM);
    assert!(tick2.samples[0].completed);

    assert!(clock.is_idle());
    assert_eq!(clock.next_deadline(), None);
    assert!(clock.surfaces_needing_frame().is_empty());
}

#[test]
fn discarded_and_overrun_feedback_throttle_and_recover_without_skipping_end_state() {
    let config = FrameClockConfig {
        default_interval_ns: 10,
        max_throttle_stride: 4,
        recovery_frames: 2,
    };
    let mut clock = FrameClock::new(config);
    let s = SurfaceId::new(1);
    let anim = clock
        .start(s, AnimationSpec::once(MonoTime::from_nanos(0), 100))
        .unwrap();

    assert_eq!(clock.throttle_stride(s), 1);

    // Tick 1 at t=10 draws normally.
    assert!(matches!(
        clock.on_frame_hint(s, hint(10, 10)),
        FrameDecision::Draw(_)
    ));
    // Discarded feedback doubles stride to 2 and schedules 1 skipped tick.
    clock.on_presentation_feedback(s, 1, PresentationOutcome::Discarded);
    assert_eq!(clock.throttle_stride(s), 2);
    assert_eq!(clock.metrics().discarded_frames, 1);

    // Tick 2 at t=20 is skipped.
    assert!(matches!(
        clock.on_frame_hint(s, hint(20, 10)),
        FrameDecision::Skipped { .. }
    ));
    assert_eq!(clock.metrics().ticks_skipped, 1);

    // Tick 3 at t=30 draws, then a late Presented overrun (> target + interval)
    // raises stride to 4.
    assert!(matches!(
        clock.on_frame_hint(s, hint(30, 10)),
        FrameDecision::Draw(_)
    ));
    clock.on_presentation_feedback(
        s,
        2,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(45),
        },
    );
    assert_eq!(clock.throttle_stride(s), 4);
    assert_eq!(clock.metrics().overrun_frames, 1);

    // Even while throttled (ticks_until_draw == 3), reaching completion time
    // t=100 is NEVER skipped so the final 100% end state is always delivered.
    let FrameDecision::Draw(final_tick) = clock.on_frame_hint(s, hint(100, 10)) else {
        panic!("completion frame must not be skipped under throttling");
    };
    assert_eq!(final_tick.samples.len(), 1);
    assert_eq!(final_tick.samples[0].id, anim);
    assert_eq!(final_tick.samples[0].progress_ppm, PROGRESS_COMPLETE_PPM);
    assert!(final_tick.samples[0].completed);
    assert!(clock.is_idle());

    // Two consecutive on-time animated presentations step stride back down from 4 -> 2 -> 1.
    let rec = clock
        .start(s, AnimationSpec::repeating(MonoTime::from_nanos(100), 100))
        .unwrap();
    // Draw at t=100 already has a pending draw; present it on-time (streak 1).
    clock.on_presentation_feedback(
        s,
        3,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(105),
        },
    );
    assert_eq!(clock.throttle_stride(s), 4);
    let mut t = 100_u64;
    let mut next_draw_t = |clock: &mut FrameClock| {
        for _ in 0..8 {
            t += 10;
            if matches!(clock.on_frame_hint(s, hint(t, 10)), FrameDecision::Draw(_)) {
                return t;
            }
        }
        panic!("expected a Draw within stride bound");
    };
    let d1 = next_draw_t(&mut clock);
    clock.on_presentation_feedback(
        s,
        4,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(d1 + 5),
        },
    );
    assert_eq!(clock.throttle_stride(s), 2);
    let d2 = next_draw_t(&mut clock);
    clock.on_presentation_feedback(
        s,
        5,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(d2 + 5),
        },
    );
    let d3 = next_draw_t(&mut clock);
    clock.on_presentation_feedback(
        s,
        6,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(d3 + 5),
        },
    );
    assert_eq!(clock.throttle_stride(s), 1);
    assert!(clock.cancel(rec));
}

#[test]
fn capacity_limit_and_surface_removal_are_bounded() {
    let mut clock = FrameClock::default();
    let s1 = SurfaceId::new(1);
    let s2 = SurfaceId::new(2);

    for i in 0..MAX_ANIMATIONS {
        let surface = if i % 2 == 0 { s1 } else { s2 };
        clock
            .start(surface, AnimationSpec::once(MonoTime::ZERO, 100))
            .unwrap();
    }
    assert_eq!(
        clock.start(s1, AnimationSpec::once(MonoTime::ZERO, 100)),
        Err(FrameClockError::CapacityExhausted)
    );

    clock.remove_surface(s1);
    assert!(!clock.has_active_on(s1));
    assert!(clock.has_active_on(s2));
    assert_eq!(clock.active_count(), MAX_ANIMATIONS / 2);
}

#[test]
fn integer_boundary_and_zero_config_edge_cases() {
    // All-zero config normalizes to safe non-zero defaults.
    let mut clock = FrameClock::new(FrameClockConfig {
        default_interval_ns: 0,
        max_throttle_stride: 0,
        recovery_frames: 0,
    });
    assert_eq!(
        clock.config().default_interval_ns,
        DEFAULT_FRAME_INTERVAL_NS
    );
    assert_eq!(clock.config().max_throttle_stride, 1);
    assert_eq!(clock.config().recovery_frames, 1);

    let s = SurfaceId::new(1);

    // 1. target < start clamps elapsed and progress to 0 without underflow.
    let future_anim = clock
        .start(s, AnimationSpec::once(MonoTime::from_nanos(1_000), 500))
        .unwrap();
    let FrameDecision::Draw(tick_early) = clock.on_frame_hint(s, hint(200, 0)) else {
        panic!("expected draw for early target");
    };
    assert_eq!(tick_early.samples[0].id, future_anim);
    assert_eq!(tick_early.samples[0].elapsed_ns, 0);
    assert_eq!(tick_early.samples[0].progress_ppm, 0);
    assert!(!tick_early.samples[0].completed);

    // 2. Presented.time < target is treated as on-time (no underflow or overrun).
    clock.on_presentation_feedback(
        s,
        1,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(50),
        },
    );
    assert_eq!(clock.metrics().overrun_frames, 0);
    assert_eq!(clock.throttle_stride(s), 1);

    // 3. Feedback arriving with no matching pending draw ignores overrun judgement.
    clock.on_presentation_feedback(
        s,
        2,
        PresentationOutcome::Presented {
            time: MonoTime::from_nanos(u64::MAX),
        },
    );
    assert_eq!(clock.metrics().overrun_frames, 0);

    // 4. Regressing target time does not underflow or panic.
    let FrameDecision::Draw(tick_regressed) = clock.on_frame_hint(s, hint(100, 0)) else {
        panic!("expected draw for regressed target");
    };
    assert_eq!(tick_regressed.samples[0].progress_ppm, 0);

    // 5. duration_ns == 0 completes immediately (one-shot) or stays active (repeating).
    assert!(clock.cancel(future_anim));
    let instant_once = clock
        .start(s, AnimationSpec::once(MonoTime::from_nanos(500), 0))
        .unwrap();
    let instant_rep = clock
        .start(s, AnimationSpec::repeating(MonoTime::from_nanos(500), 0))
        .unwrap();
    let FrameDecision::Draw(tick_zero) = clock.on_frame_hint(s, hint(500, 10)) else {
        panic!("expected draw for zero duration");
    };
    assert_eq!(tick_zero.samples.len(), 2);
    assert_eq!(tick_zero.samples[0].id, instant_once);
    assert_eq!(tick_zero.samples[0].progress_ppm, PROGRESS_COMPLETE_PPM);
    assert!(tick_zero.samples[0].completed);
    assert_eq!(tick_zero.samples[1].id, instant_rep);
    assert_eq!(tick_zero.samples[1].progress_ppm, PROGRESS_COMPLETE_PPM);
    assert!(!tick_zero.samples[1].completed);
    assert!(clock.cancel(instant_rep));

    // 6. u64::MAX saturation never overflows in start/target/interval/next_deadline.
    let s_sat = SurfaceId::new(2);
    let sat = clock
        .start(
            s_sat,
            AnimationSpec::once(MonoTime::from_nanos(u64::MAX - 5), u64::MAX),
        )
        .unwrap();
    assert_eq!(
        clock.next_deadline(),
        Some(MonoTime::from_nanos(u64::MAX - 5))
    );
    let FrameDecision::Draw(tick_sat) = clock.on_frame_hint(s_sat, hint(u64::MAX, u64::MAX)) else {
        panic!("expected draw at u64::MAX");
    };
    assert_eq!(tick_sat.samples[0].id, sat);
    assert!(!tick_sat.samples[0].completed);
    assert_eq!(clock.next_deadline(), Some(MonoTime::from_nanos(u64::MAX)));

    // 7. Paced surface with in-flight frame_requested suppresses stale next_deadline.
    assert!(clock.begin_frame_request(s_sat));
    assert_eq!(clock.next_deadline(), None);
}

// Integration tests for `Context::request_frame` and `Control::timer`
// frame-clock pacing, idle zero-frame behavior, and focus-out quiescence.
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test helpers fail the test on invalid fixtures"
)]
mod frame_request_blink {
    use std::collections::{BTreeMap, VecDeque};

    use kosmo_platform::accesskit::TreeUpdate;
    use kosmo_platform::{
        AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
        EventSource, FrameHint, PixelBufferMut, PixelSize, Platform, PlatformCaps, PlatformError,
        PlatformEvent, PresentationOutcome, Presenter, ResourceId, ResourceProvider, SurfaceId,
        SurfacePort, SurfaceRequest, WaitEnd,
    };
    use kosmo_text::{MATH_FILE, MONO_FILE, SANS_FILE};
    use kosmo_types::{
        BufferDesc, DamageRect, Epoch, FocusGen, Fx, MonoTime, PixelFormat, Point, Rect, Size,
    };
    use kosmo_ui::{
        AnimationSpec, App, ColorToken, Context, Control, DrawContext, JobPort, Key, Kind,
        MAX_ANIMATIONS, Message, Node, Out, Shell, Stamp, TimerLabel, View,
    };

    const SANS_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
    const MONO_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
    const MATH_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");

    const SURFACE: SurfaceId = SurfaceId::new(1);
    const BLINK_PERIOD_NS: u64 = 500_000_000;
    const FRAME_INTERVAL_NS: u64 = 16_666_667;
    const BLINK_TIMER: TimerLabel = TimerLabel::new(1);

    #[derive(Default)]
    struct NoopPort;

    impl JobPort for NoopPort {
        type Request = ();
        type Submission = u64;
        type Rejection = ();
        type CancelAnswer = ();
        type Report = ();

        fn submit(&mut self, _: ()) -> Result<u64, ()> {
            Ok(0)
        }

        fn cancel(&mut self, _: &u64) {}

        fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
            0
        }
    }

    #[derive(Default)]
    struct BlinkState {
        focused: bool,
        caret_visible: bool,
        toggles: u32,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct BlinkControl;

    impl Control<BlinkApp> for BlinkControl {
        type State = BlinkState;

        fn kind(&self) -> Kind {
            Kind::new("blink-control")
        }

        fn focus(&self, holds: bool, cx: &mut Context<'_, BlinkApp, BlinkState>) {
            if holds {
                let state = cx.state_mut();
                state.focused = true;
                state.caret_visible = true;
                cx.timer(cx.time().saturating_add_nanos(BLINK_PERIOD_NS), BLINK_TIMER);
            } else {
                let state = cx.state_mut();
                state.focused = false;
                state.caret_visible = false;
            }
        }

        fn timer(&self, label: TimerLabel, cx: &mut Context<'_, BlinkApp, BlinkState>) {
            if label != BLINK_TIMER || !cx.state().focused {
                return;
            }
            let state = cx.state_mut();
            state.caret_visible = !state.caret_visible;
            state.toggles = state.toggles.saturating_add(1);
            cx.timer(cx.time().saturating_add_nanos(BLINK_PERIOD_NS), BLINK_TIMER);
            cx.request_frame();
        }

        fn layout(&self, _: &BlinkState) -> Node<'_> {
            let w = Fx::from_pixels(16).unwrap();
            let h = Fx::from_pixels(8).unwrap();
            Node::Fixed(Size::new(w, h).unwrap())
        }

        /// The caret, 2 by 8 pixels at the left edge.
        fn draw(&self, cx: &mut DrawContext<'_, BlinkState>) {
            let size = Size::new(Fx::from_pixels(2).unwrap(), cx.size().height()).unwrap();
            let rect = Rect::new(Point::default(), size);
            let color = if cx.state().caret_visible {
                ColorToken::Accent
            } else {
                ColorToken::Background
            };
            cx.fill_rect(rect, color);
        }
    }

    #[derive(Default)]
    struct BlinkApp;

    impl App for BlinkApp {
        type Message = ();
        type Control = BlinkControl;
        type Port = NoopPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<BlinkControl> {
            View::new(Key::new(1), BlinkControl).region().focused()
        }
    }

    struct FakePlatform {
        clock: MonoTime,
        events: VecDeque<PlatformEvent>,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        desc: BufferDesc,
        buffer: Vec<u8>,
        in_flight: bool,
        unpaced: bool,
        commit_seq: u64,
        frame_requests: u64,
        presented_frames: Vec<Vec<u8>>,
    }

    impl FakePlatform {
        fn new(width: u32, height: u32) -> Self {
            let format = PixelFormat::Rgba8Premul;
            let desc =
                BufferDesc::new(width, height, width * format.bytes_per_pixel(), format).unwrap();
            let resources = BTreeMap::from([
                (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
                (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
                (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
            ]);
            Self {
                clock: MonoTime::ZERO,
                events: VecDeque::new(),
                resources,
                desc,
                buffer: vec![0; desc.byte_len() as usize],
                in_flight: false,
                unpaced: false,
                commit_seq: 0,
                frame_requests: 0,
                presented_frames: Vec::new(),
            }
        }

        fn push(&mut self, event: PlatformEvent) {
            self.events.push_back(event);
        }

        fn advance_to(&mut self, time: MonoTime) {
            assert!(time >= self.clock);
            self.clock = time;
        }

        fn present_count(&self) -> usize {
            self.presented_frames.len()
        }
    }

    impl EventSource for FakePlatform {
        fn wait(
            &mut self,
            deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            if !self.events.is_empty() {
                out.extend(self.events.drain(..));
                return Ok(WaitEnd::Events);
            }
            if deadline.is_some_and(|d| d <= self.clock) {
                Ok(WaitEnd::Deadline)
            } else {
                Ok(WaitEnd::Idle)
            }
        }
    }

    impl Clock for FakePlatform {
        fn now(&self) -> MonoTime {
            self.clock
        }
    }

    impl SurfacePort for FakePlatform {
        fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            Ok(SURFACE)
        }

        fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl Presenter for FakePlatform {
        fn buffer(&mut self, _: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            if self.in_flight {
                return Err(PlatformError::Busy);
            }
            Ok(PixelBufferMut {
                desc: self.desc,
                bytes: &mut self.buffer,
            })
        }

        fn present(&mut self, s: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
            if self.in_flight {
                return Err(PlatformError::Busy);
            }
            self.in_flight = true;
            self.commit_seq = self.commit_seq.saturating_add(1);
            self.presented_frames.push(self.buffer.clone());
            self.in_flight = false;
            self.events
                .push_back(PlatformEvent::Released { surface: s });
            self.events.push_back(PlatformEvent::PresentationFeedback {
                surface: s,
                commit_seq: self.commit_seq,
                outcome: PresentationOutcome::Presented { time: self.clock },
            });
            Ok(())
        }

        fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
            if self.unpaced {
                return Err(PlatformError::Unsupported);
            }
            self.frame_requests = self.frame_requests.saturating_add(1);
            let hint = FrameHint {
                target_time: self.clock.saturating_add_nanos(FRAME_INTERVAL_NS),
                interval_ns: FRAME_INTERVAL_NS,
            };
            self.events
                .push_back(PlatformEvent::Frame { surface: s, hint });
            Ok(())
        }
    }

    impl ClipboardPort for FakePlatform {
        fn set_clipboard(
            &mut self,
            _: SurfaceId,
            _: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }

        fn get_clipboard(
            &mut self,
            _: SurfaceId,
            _: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl Capabilities for FakePlatform {
        fn caps(&self) -> PlatformCaps {
            let size = PixelSize::new(self.desc.width(), self.desc.height()).unwrap();
            PlatformCaps::new(vec![self.desc.format()], size)
        }
    }

    impl ResourceProvider for FakePlatform {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            self.resources
                .get(&id)
                .map(Vec::as_slice)
                .ok_or(PlatformError::NotFound)
        }
    }

    impl AccessibilitySink for FakePlatform {
        fn update(&mut self, _: SurfaceId, _: TreeUpdate) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl Platform for FakePlatform {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    fn stamp(gen_num: u64) -> Stamp {
        Stamp::new(Epoch::new(1), FocusGen::new(gen_num))
    }

    fn setup_focused_shell(unpaced: bool) -> (Shell<BlinkApp>, FakePlatform) {
        let mut shell = Shell::new(BlinkApp, NoopPort);
        let mut platform = FakePlatform::new(16, 8);
        platform.unpaced = unpaced;

        // Initial round builds the control tree and configures the surface.
        platform.push(PlatformEvent::Configure {
            surface: SURFACE,
            size: PixelSize::new(16, 8).unwrap(),
        });
        let _ = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        // Drain Released/PresentationFeedback and deliver FocusIn to the built region root.
        platform.push(PlatformEvent::FocusIn {
            surface: SURFACE,
            stamp: stamp(1),
        });
        let _ = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        // Settle release of the FocusIn frame.
        let _ = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert!(shell.frame_clock().is_idle());
        assert_eq!(
            shell.next_deadline(),
            Some(MonoTime::from_nanos(BLINK_PERIOD_NS))
        );
        (shell, platform)
    }

    #[test]
    fn focused_control_blinks_once_per_500ms_period_over_ten_periods() {
        let (mut shell, mut platform) = setup_focused_shell(false);
        let baseline_presents = platform.present_count();
        let mut last_frame = platform.presented_frames.last().unwrap().clone();

        for period in 1_u64..=10 {
            // Mid-period poll: no timer fires, 0 frames emitted, frame clock stays idle.
            let mid = MonoTime::from_nanos((period - 1) * BLINK_PERIOD_NS + BLINK_PERIOD_NS / 2);
            platform.advance_to(mid);
            let mid_before = platform.present_count();
            let mid_end = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert!(mid_end.output.frames.is_empty());
            assert_eq!(platform.present_count(), mid_before);
            assert!(shell.frame_clock().is_idle());
            assert_eq!(
                shell.next_deadline(),
                Some(MonoTime::from_nanos(period * BLINK_PERIOD_NS))
            );

            // Period boundary: due timer fires -> request_frame schedules one-shot FrameClock pulse.
            let at_period = MonoTime::from_nanos(period * BLINK_PERIOD_NS);
            platform.advance_to(at_period);
            let period_before = platform.present_count();
            let timer_round = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert!(
                timer_round.output.frames.is_empty(),
                "timer round must defer drawing to the FrameClock pulse"
            );
            assert_eq!(platform.present_count(), period_before);
            assert!(!shell.frame_clock().is_idle());
            assert_eq!(platform.frame_requests, period);

            // Deliver the PlatformEvent::Frame hint -> exactly 1 frame drawn, FrameClock returns idle.
            platform.advance_to(at_period.saturating_add_nanos(FRAME_INTERVAL_NS));
            let frame_round = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert_eq!(frame_round.output.frames.len(), 1);
            assert_eq!(
                frame_round.output.frames[0].2.rects(),
                [DamageRect::new(0, 0, 2, 8).unwrap()]
            );
            assert_eq!(platform.present_count(), period_before + 1);
            assert!(shell.frame_clock().is_idle());
            assert_eq!(
                shell.next_deadline(),
                Some(MonoTime::from_nanos((period + 1) * BLINK_PERIOD_NS))
            );

            let current_frame = platform.presented_frames.last().unwrap();
            assert_ne!(
                current_frame, &last_frame,
                "caret visibility must toggle on period {period}"
            );
            last_frame = current_frame.clone();
        }

        assert_eq!(platform.present_count() - baseline_presents, 10);
        assert_eq!(platform.frame_requests, 10);
        assert_eq!(shell.frame_clock().metrics().ticks_drawn, 10);
        assert!(shell.frame_clock().is_idle());

        #[cfg(feature = "call-probes")]
        {
            kosmo_testkit::probes::check(&["kosmo-ui::timer_fire", "kosmo-ui::frame_clock"])
                .expect("expected timer_fire and frame_clock call probes");
        }
    }

    /// When the clock takes no more animations, the pulse that would draw the
    /// caret's change never comes: the round after draws the surface whole.
    #[test]
    fn a_pulse_that_does_not_start_has_the_surface_drawn_whole() {
        let (mut shell, mut platform) = setup_focused_shell(false);
        let other = SurfaceId::new(9);
        for _ in 0..MAX_ANIMATIONS {
            shell
                .frame_clock_mut()
                .start(
                    other,
                    AnimationSpec::repeating(MonoTime::ZERO, BLINK_PERIOD_NS),
                )
                .unwrap();
        }
        let before = platform.present_count();
        let shown = platform.presented_frames.last().unwrap().clone();
        platform.advance_to(MonoTime::from_nanos(BLINK_PERIOD_NS));
        let timer_round = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert!(timer_round.output.frames.is_empty());
        assert!(!shell.frame_clock().has_active_on(SURFACE));

        let next = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(next.output.frames.len(), 1);
        assert_eq!(
            next.output.frames[0].2.rects(),
            [DamageRect::new(0, 0, 16, 8).unwrap()]
        );
        assert_eq!(platform.present_count(), before + 1);
        assert_ne!(platform.presented_frames.last(), Some(&shown));
    }

    #[test]
    fn focus_out_ignores_stale_timer_and_stays_idle_until_focus_in() {
        let (mut shell, mut platform) = setup_focused_shell(false);

        // Run 2 normal blink periods, after which the caret is visible.
        for period in 1_u64..=2 {
            let at_period = MonoTime::from_nanos(period * BLINK_PERIOD_NS);
            platform.advance_to(at_period);
            let _ = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            platform.advance_to(at_period.saturating_add_nanos(FRAME_INTERVAL_NS));
            let end = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert_eq!(end.output.frames.len(), 1);
        }
        assert!(shell.frame_clock().is_idle());
        assert_eq!(
            shell.next_deadline(),
            Some(MonoTime::from_nanos(3 * BLINK_PERIOD_NS))
        );

        // FocusOut at period 2 + 100 ms hides the caret immediately; 1 stale timer remains queued.
        let focus_out_time = MonoTime::from_nanos(2 * BLINK_PERIOD_NS + 100_000_000);
        platform.advance_to(focus_out_time);
        let before_focus_out = platform.present_count();
        platform.push(PlatformEvent::FocusOut {
            surface: SURFACE,
            stamp: stamp(1),
        });
        let focus_out_end = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(focus_out_end.output.frames.len(), 1);
        assert_eq!(platform.present_count(), before_focus_out + 1);
        assert!(shell.frame_clock().is_idle());
        assert_eq!(
            shell.next_deadline(),
            Some(MonoTime::from_nanos(3 * BLINK_PERIOD_NS))
        );

        // Settle the FocusOut release before stepping through 10 periods.
        let _ = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();

        let after_focus_out_presents = platform.present_count();
        let after_focus_out_requests = platform.frame_requests;

        // Elapse 10 periods after FocusOut: period 3 expires the stale queued timer
        // without state_mut(), request_frame(), or re-registration; periods 4..=12 have
        // no timers at all. Zero frames are produced across all 10 periods.
        for period in 3_u64..=12 {
            let t = MonoTime::from_nanos(period * BLINK_PERIOD_NS);
            platform.advance_to(t);
            let end = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert!(end.output.frames.is_empty());
            assert_eq!(shell.next_deadline(), None);
            assert!(shell.frame_clock().is_idle());
        }
        assert_eq!(platform.present_count(), after_focus_out_presents);
        assert_eq!(platform.frame_requests, after_focus_out_requests);
        assert_eq!(shell.next_deadline(), None);
        assert!(shell.frame_clock().is_idle());

        // FocusIn re-arms one timer and the next period yields exactly 1 frame.
        let rearm_time = MonoTime::from_nanos(13 * BLINK_PERIOD_NS);
        platform.advance_to(rearm_time);
        platform.push(PlatformEvent::FocusIn {
            surface: SURFACE,
            stamp: stamp(2),
        });
        let focus_in_end = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(focus_in_end.output.frames.len(), 1);
        assert_eq!(
            shell.next_deadline(),
            Some(MonoTime::from_nanos(14 * BLINK_PERIOD_NS))
        );
        assert!(shell.frame_clock().is_idle());

        let before_rearmed_period = platform.present_count();
        platform.advance_to(MonoTime::from_nanos(14 * BLINK_PERIOD_NS));
        let timer_end = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert!(timer_end.output.frames.is_empty());
        assert!(!shell.frame_clock().is_idle());

        platform.advance_to(MonoTime::from_nanos(
            14 * BLINK_PERIOD_NS + FRAME_INTERVAL_NS,
        ));
        let frame_end = shell
            .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
            .unwrap();
        assert_eq!(frame_end.output.frames.len(), 1);
        assert_eq!(platform.present_count(), before_rearmed_period + 1);
        assert!(shell.frame_clock().is_idle());
        assert_eq!(
            shell.next_deadline(),
            Some(MonoTime::from_nanos(15 * BLINK_PERIOD_NS))
        );
    }

    #[test]
    fn unpaced_fallback_yields_one_frame_per_period_and_returns_idle() {
        let (mut shell, mut platform) = setup_focused_shell(true);
        let baseline_presents = platform.present_count();

        for period in 1_u64..=3 {
            let at_period = MonoTime::from_nanos(period * BLINK_PERIOD_NS);
            platform.advance_to(at_period);
            let timer_end = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert!(timer_end.output.frames.is_empty());
            assert!(!shell.frame_clock().is_idle());
            assert!(shell.frame_clock().is_unpaced(SURFACE));

            let tick_deadline = shell
                .next_deadline()
                .expect("unpaced pulse must expose next_deadline");
            assert!(tick_deadline < MonoTime::from_nanos((period + 1) * BLINK_PERIOD_NS));
            platform.advance_to(tick_deadline);
            let frame_end = shell
                .step_frame_round(&mut platform, shell.next_deadline(), |_, _| {})
                .unwrap();
            assert_eq!(frame_end.output.frames.len(), 1);
            assert!(shell.frame_clock().is_idle());
            assert_eq!(
                shell.next_deadline(),
                Some(MonoTime::from_nanos((period + 1) * BLINK_PERIOD_NS))
            );
        }

        assert_eq!(platform.present_count() - baseline_presents, 3);
        assert_eq!(shell.frame_clock().metrics().ticks_drawn, 3);
    }

    /// A control that shows two lines of text.
    #[cfg(feature = "call-probes")]
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Words;

    #[cfg(feature = "call-probes")]
    impl Control<WordsApp> for Words {
        type State = ();

        fn kind(&self) -> Kind {
            Kind::new("words")
        }

        fn layout(&self, (): &()) -> Node<'_> {
            let (font, size) = (kosmo_ui::Font::Sans, kosmo_ui::FontSize::Body);
            Node::Text(kosmo_ui::Text::new("1/3\n+ 1", font, size))
        }

        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    #[cfg(feature = "call-probes")]
    struct WordsApp;

    #[cfg(feature = "call-probes")]
    impl App for WordsApp {
        type Message = ();
        type Control = Words;
        type Port = NoopPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Words> {
            View::new(Key::new(1), Words)
        }
    }

    #[cfg(feature = "call-probes")]
    #[test]
    fn the_shell_gives_the_layout_counts_of_its_font_set() {
        let mut shell = Shell::new(WordsApp, NoopPort);
        let mut platform = FakePlatform::new(64, 48);
        let none = kosmo_text::LayoutCounts::default();
        assert_eq!(shell.layout_counts(), none);
        // No surface has a size yet, so nothing is laid out.
        shell.run_round(&mut platform, None).unwrap();
        assert_eq!(shell.layout_counts(), none);
        platform.push(PlatformEvent::Configure {
            surface: SURFACE,
            size: PixelSize::new(64, 48).unwrap(),
        });
        let first = shell.run_round(&mut platform, None).unwrap();
        assert_eq!(first.output.frames.len(), 1);
        let laid_out = shell.layout_counts();
        assert!(laid_out.shaped > 0);
        assert_eq!(laid_out.shaped, laid_out.broken);
        // The rounds after it keep the paragraph.
        for _ in 0..3 {
            shell.run_round(&mut platform, None).unwrap();
        }
        assert_eq!(shell.layout_counts(), laid_out);
    }
}
