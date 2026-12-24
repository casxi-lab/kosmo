//! Client frame scheduling, coalescing, skipping, and partial-vs-full redraw
//! pixel-identity tests across `kosmo-ui` and `kosmo-backend-headless`.

use std::collections::BTreeMap;

use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_platform::{
    Clock, PixelSize, PlatformCaps, PlatformTestHooks, ResourceId, SurfaceId, SurfacePort,
    SurfaceRequest, SurfaceRole,
};
use kosmo_sdk::kosmo_text::{MATH_BYTES, MATH_FILE, MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::{
    BufferDesc, Damage, DamageRect, Fx, MonoTime, PixelFormat, Point, Rect, Size,
};
use kosmo_sdk::kosmo_ui::{
    AnimationSpec, App, ColorToken, Control, DrawContext, FrameClock, FrameClockConfig, JobPort,
    Key, Kind, Message, Node, Out, Shell, View,
};

#[derive(Default)]
struct NoJobs;

impl JobPort for NoJobs {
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

/// Multi-band visual scene where distinct sub-regions change color/position
/// across deterministic steps, exercising partial-damage vs full-frame redraws.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SceneControl {
    step: u32,
    phase: u32,
    accent_flip: bool,
}

impl Control<SceneApp> for SceneControl {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("frame-scene")
    }

    fn layout(&self, _: &()) -> Node<'_> {
        let px = |n: i32| Fx::from_pixels(n).unwrap_or(Fx::ZERO);
        Node::Fixed(Size::new(px(192), px(120)).unwrap_or(Size::ZERO))
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        let px = |n: i32| Fx::from_pixels(n).unwrap_or(Fx::ZERO);
        let draw_box = |cx: &mut DrawContext<'_, ()>, x: i32, y: i32, w: i32, h: i32, color| {
            if let Some(size) = Size::new(px(w), px(h)) {
                cx.fill_rect(Rect::new(Point::new(px(x), px(y)), size), color);
            }
        };
        let bounds = Rect::new(Point::default(), cx.size());
        let accent = if self.accent_flip {
            ColorToken::Accent
        } else {
            ColorToken::Text
        };

        cx.fill_rect(bounds, ColorToken::Background);

        // Moving indicator bar driven by `phase` (0..=100) in the top band (y: 12..32).
        let bar_x = 8 + i32::try_from((self.phase * 120) / 100).unwrap_or(0);
        draw_box(cx, bar_x, 12, 28, 20, accent);

        // Middle counter block driven by `step` (y: 44..100, x: 24..120).
        let block_y = 44 + i32::try_from((self.step % 4) * 14).unwrap_or(0);
        draw_box(cx, 24, block_y, 96, 12, ColorToken::TextSecondary);

        // Static right-hand panel that must remain undisturbed under partial redraws.
        draw_box(cx, 132, 48, 44, 56, ColorToken::Surface);
    }
}

#[derive(Default)]
struct SceneApp {
    step: u32,
    phase: u32,
    accent_flip: bool,
}

impl App for SceneApp {
    type Message = u32;
    type Control = SceneControl;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _out: &mut Out<Self>) {
        if let Message::Own(step) = message {
            self.step = step;
            self.accent_flip = step % 2 == 1;
        }
    }

    fn view(&self) -> View<SceneControl> {
        View::new(
            Key::new(0),
            SceneControl {
                step: self.step,
                phase: self.phase,
                accent_flip: self.accent_flip,
            },
        )
        .focused()
        .region()
    }
}

fn resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
        (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
    ])
}

fn setup_backend(width: u32, height: u32) -> Result<(HeadlessBackend, SurfaceId), String> {
    let size = PixelSize::new(width, height).ok_or_else(|| "invalid size".to_string())?;
    let caps = PlatformCaps::new(vec![PixelFormat::Xrgb8888], size);
    let mut backend = HeadlessBackend::new(caps, resources());
    let surface = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size,
            format: PixelFormat::Xrgb8888,
        })
        .map_err(|err| format!("create surface failed: {err}"))?;
    Ok((backend, surface))
}

#[derive(Clone, Copy)]
struct PartialStep {
    step: u32,
    phase: u32,
    accent_flip: bool,
    damage: (u32, u32, u32, u32),
}

/// Client frame scheduling request: starting an animation issues exactly one
/// `Presenter::request_frame` call, delivers the animated tick on the next
/// frame hint, presents the updated frame, and returns to zero-frame idle on
/// completion.
#[test]
fn client_frame_request_lifecycle_and_idle_return() {
    let (mut backend, surface) = setup_backend(192, 120).expect("setup backend");
    let mut shell = Shell::new(SceneApp::default(), NoJobs);

    // Initial configure & paint + release (no animations -> 0 frame requests).
    shell.run_round(&mut backend, None).expect("initial round");
    shell.run_round(&mut backend, None).expect("release round");
    assert_eq!(shell.frame_clock().metrics().frame_requests_sent, 0);
    assert!(shell.frame_clock().is_idle());

    // Start a single 16 ms animation; scheduling sends exactly 1 request_frame
    // (HeadlessBackend queues a Frame hint at target_time = 16_666_667 ns).
    let spec = AnimationSpec::once(MonoTime::from_nanos(0), 16_000_000);
    shell
        .frame_clock_mut()
        .start(surface, spec)
        .expect("start animation");
    shell
        .step_frame_round(&mut backend, None, |_, _| {})
        .expect("schedule request");
    assert_eq!(shell.frame_clock().metrics().frame_requests_sent, 1);

    // Advance virtual clock to the frame hint time -> completes animation and presents 1 frame.
    backend
        .advance_to(MonoTime::from_nanos(16_666_667))
        .expect("advance clock");
    let mut observed_ticks = 0_usize;
    let tick_end = shell
        .step_frame_round(&mut backend, None, |app, ticks| {
            observed_ticks += ticks.len();
            if let Some(sample) = ticks.first().and_then(|t| t.samples.first()) {
                app.phase = sample.progress_ppm / 10_000;
            }
        })
        .expect("tick round");
    assert_eq!(observed_ticks, 1);
    assert_eq!(shell.app().phase, 100);
    assert_eq!(tick_end.output.frames.len(), 1);
    assert!(shell.frame_clock().is_idle());

    // Drain release/feedback, then confirm further idle rounds issue zero requests and zero frames.
    shell
        .run_round(&mut backend, None)
        .expect("release after completion");
    let reqs_at_idle = shell.frame_clock().metrics().frame_requests_sent;
    for step in 1..=3_u64 {
        backend
            .advance_to(MonoTime::from_nanos(16_666_667 + step * 16_666_667))
            .expect("advance idle clock");
        let idle_end = shell
            .step_frame_round(&mut backend, None, |_, _| {})
            .expect("idle round");
        assert!(idle_end.output.frames.is_empty());
    }
    assert_eq!(
        shell.frame_clock().metrics().frame_requests_sent,
        reqs_at_idle
    );
}

/// Client frame coalescing: multiple active animations and repeated schedule
/// attempts before a frame hint coalesce into a single `request_frame` and a
/// single `present` delivering all animation samples together.
#[test]
fn client_frame_coalesces_multiple_animations_and_requests_into_one_present() {
    let (mut backend, surface) = setup_backend(192, 120).expect("setup backend");
    let mut shell = Shell::new(SceneApp::default(), NoJobs);

    shell.run_round(&mut backend, None).expect("initial round");
    shell.run_round(&mut backend, None).expect("release round");

    // Register 3 concurrent animations on the same surface.
    for i in 0..3_u64 {
        let spec = AnimationSpec::once(MonoTime::from_nanos(0), (i + 2) * 16_666_667);
        shell
            .frame_clock_mut()
            .start(surface, spec)
            .expect("start animation");
    }

    // Request once through Shell, then repeatedly attempt scheduling before the hint arrives.
    assert_eq!(
        shell.schedule_frame_requests(&mut backend).expect("req 1"),
        1
    );
    assert_eq!(
        shell.schedule_frame_requests(&mut backend).expect("req 2"),
        0
    );
    assert_eq!(
        shell.schedule_frame_requests(&mut backend).expect("req 3"),
        0
    );
    assert_eq!(shell.frame_clock().metrics().frame_requests_sent, 1);

    // One frame hint delivers all 3 animation samples in a single FrameTick and 1 present.
    backend
        .advance_to(MonoTime::from_nanos(16_666_667))
        .expect("advance clock");
    let mut sample_count = 0_usize;
    let draw_end = shell
        .step_frame_round(&mut backend, None, |app, ticks| {
            assert_eq!(ticks.len(), 1);
            sample_count = ticks[0].samples.len();
            app.phase = ticks[0].samples[0].progress_ppm / 10_000;
        })
        .expect("coalesced draw round");
    assert_eq!(sample_count, 3);
    assert_eq!(draw_end.output.frames.len(), 1);
}

/// Client frame skipping: when an animated frame overruns its presentation
/// target, `PresentationFeedback` raises the frame-clock throttle stride so
/// the next intermediate frame hint is skipped: it presents one pixel and the
/// application does not see it. The following hint renders the latest
/// animation state directly.
#[test]
fn client_frame_skips_under_overrun_throttle_and_draws_latest_state() {
    let (mut backend, surface) = setup_backend(192, 120).expect("setup backend");
    let mut shell = Shell::new(SceneApp::default(), NoJobs);
    *shell.frame_clock_mut() = FrameClock::new(FrameClockConfig {
        default_interval_ns: 16_666_667,
        max_throttle_stride: 2,
        recovery_frames: 2,
    });

    shell.run_round(&mut backend, None).expect("initial round");
    shell.run_round(&mut backend, None).expect("release round");

    let spec = AnimationSpec::repeating(MonoTime::from_nanos(0), 160_000_000);
    shell
        .frame_clock_mut()
        .start(surface, spec)
        .expect("start repeating animation");
    // Issues request_frame #1 -> HeadlessBackend queues Frame hint #1 (target = 16_666_667 ns).
    assert_eq!(
        shell.schedule_frame_requests(&mut backend).expect("req 1"),
        1
    );

    // Tick 1: advance clock well past target + interval (to 64 ms) before drawing so
    // HeadlessBackend's PresentationFeedback reports an overrun.
    backend
        .advance_to(MonoTime::from_nanos(64_000_000))
        .expect("advance to overrun time");
    let end1 = shell
        .step_frame_round(&mut backend, None, |app, ticks| {
            app.phase = ticks[0].samples[0].progress_ppm / 10_000;
        })
        .expect("tick 1");
    assert_eq!(end1.output.frames.len(), 1);
    let phase1 = shell.app().phase;
    assert!(phase1 > 0);

    // Tick 2 (target = 80_666_667 ns): processes Tick 1's overrun PresentationFeedback
    // (raising throttle stride to 2 and arming `ticks_until_draw = 1`), immediately skips
    // Frame hint #2 (0 animation ticks delivered, 1 pixel presented), and requests Frame hint #3.
    backend
        .advance_to(MonoTime::from_nanos(80_666_667))
        .expect("advance to skipped tick 2");
    let mut saw_tick_on_skipped = false;
    let skipped_end = shell
        .step_frame_round(&mut backend, None, |_, ticks| {
            if !ticks.is_empty() {
                saw_tick_on_skipped = true;
            }
        })
        .expect("tick 2 (skipped)");
    assert_eq!(shell.frame_clock().metrics().overrun_frames, 1);
    assert!(
        !saw_tick_on_skipped,
        "intermediate throttled tick must be skipped"
    );
    assert_eq!(skipped_end.output.frames.len(), 1);
    assert_eq!(
        skipped_end.output.frames[0].2.rects(),
        [DamageRect::new(0, 0, 1, 1).expect("pixel")]
    );
    assert_eq!(shell.frame_clock().metrics().ticks_skipped, 1);

    // Tick 3 (target = 97_333_334 ns): draws directly at latest animation time,
    // skipping Tick 2's intermediate phase.
    backend
        .advance_to(MonoTime::from_nanos(97_333_334))
        .expect("advance to tick 3");
    let mut latest_phase = 0_u32;
    let end3 = shell
        .step_frame_round(&mut backend, None, |app, ticks| {
            assert_eq!(ticks.len(), 1);
            app.phase = ticks[0].samples[0].progress_ppm / 10_000;
            latest_phase = app.phase;
        })
        .expect("tick 3");
    assert!(
        latest_phase > phase1 + 40,
        "tick 3 must jump directly to latest animation state past skipped tick 2: phase1={phase1}, latest={latest_phase}"
    );
    assert_eq!(end3.output.frames.len(), 1);
}

/// Deterministic multi-step partial-damage retained redraw vs full-frame redraw
/// pixel identity: across 6 deterministic steps mutating only the top indicator
/// band (`y: 0..40`) or middle counter band (`y: 40..108`) while keeping the
/// static right panel undisturbed, presenting only the dirty sub-rectangle onto
/// the retained frame rasterizes strictly fewer pixels than a full frame, changes
/// rendered pixels between adjacent steps, and produces byte-for-byte identical
/// pixels (zero tolerance) to a fresh full-frame redraw at every step.
#[test]
fn partial_damage_retained_redraw_matches_full_frame_pixels_byte_for_byte() {
    const FULL_PIXELS: u64 = 192 * 120;
    let (mut partial_backend, partial_surface) = setup_backend(192, 120).expect("setup partial");
    let mut partial_shell = Shell::new(SceneApp::default(), NoJobs);
    let frame_desc = BufferDesc::new(192, 120, 192 * 4, PixelFormat::Rgba8Premul).expect("desc");

    // Initial full render on the retained shell.
    partial_shell
        .run_round(&mut partial_backend, None)
        .expect("initial partial round");
    partial_shell
        .run_round(&mut partial_backend, None)
        .expect("initial release");

    // Each step changes either only the top bar (damage y: 0..40) or only the middle block
    // (damage x: 0..130, y: 40..108), keeping the static panel (x: 132..176, y: 48..104) intact.
    let steps = [
        PartialStep {
            step: 0,
            phase: 15,
            accent_flip: true,
            damage: (0, 0, 192, 40),
        },
        PartialStep {
            step: 1,
            phase: 15,
            accent_flip: true,
            damage: (0, 40, 130, 68),
        },
        PartialStep {
            step: 1,
            phase: 55,
            accent_flip: false,
            damage: (0, 0, 192, 40),
        },
        PartialStep {
            step: 2,
            phase: 55,
            accent_flip: false,
            damage: (0, 40, 130, 68),
        },
        PartialStep {
            step: 2,
            phase: 90,
            accent_flip: true,
            damage: (0, 0, 192, 40),
        },
        PartialStep {
            step: 3,
            phase: 90,
            accent_flip: true,
            damage: (0, 40, 130, 68),
        },
    ];

    let mut prev_full_pixels: Option<Vec<u8>> = None;
    for (
        idx,
        &PartialStep {
            step,
            phase,
            accent_flip,
            damage: (dx, dy, dw, dh),
        },
    ) in steps.iter().enumerate()
    {
        // Compute the new display list from a fresh full-frame shell for this exact state,
        // and present ONLY the dirty sub-rectangle `(dx, dy, dw, dh)` onto the retained
        // `partial_shell` + `partial_backend` to prove partial retained rasterization +
        // clipped format conversion is byte-identical to a fresh full-frame redraw.
        let (mut full_backend, full_surface) = setup_backend(192, 120).expect("setup full");
        let mut full_shell = Shell::new(
            SceneApp {
                step,
                phase,
                accent_flip,
            },
            NoJobs,
        );
        let full_end = full_shell
            .run_round(&mut full_backend, None)
            .expect("fresh full-frame round");
        let (_, list, _) = &full_end.output.frames[0];
        let full_pixels = full_backend
            .read_back(full_surface)
            .expect("read back full ok")
            .expect("full pixels present")
            .bytes
            .to_vec();

        if let Some(prev) = &prev_full_pixels {
            assert_ne!(
                &full_pixels, prev,
                "step #{idx} must visually change the rendered scene from the prior step"
            );
        }

        let mut partial_damage = Damage::new(frame_desc);
        partial_damage.add(dx, dy, dw, dh);
        let partial_work = partial_shell
            .present(&mut partial_backend, partial_surface, list, &partial_damage)
            .expect("present partial damage");
        assert!(
            partial_work.pixels < FULL_PIXELS,
            "step #{idx} partial redraw must process strictly fewer pixels than full frame ({} < {FULL_PIXELS})",
            partial_work.pixels
        );

        let partial_read = partial_backend
            .read_back(partial_surface)
            .expect("read back partial ok")
            .expect("partial pixels present");
        let partial_pixels = partial_read.bytes.to_vec();
        assert_eq!(partial_read.damage, partial_damage.rects());

        // Drain HeadlessBackend's queued release for the next partial step.
        let next_time = partial_backend.now().saturating_add_nanos(16_000_000);
        partial_backend
            .advance_to(next_time)
            .expect("advance partial clock");
        partial_shell
            .run_round(&mut partial_backend, None)
            .expect("drain partial release");

        assert_eq!(
            partial_pixels, full_pixels,
            "step #{idx} (step={step}, phase={phase}, accent={accent_flip}, damage=({dx},{dy},{dw},{dh})): retained partial redraw diverged from fresh full-frame redraw"
        );
        prev_full_pixels = Some(full_pixels);
    }
}
