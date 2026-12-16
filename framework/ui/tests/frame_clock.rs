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
