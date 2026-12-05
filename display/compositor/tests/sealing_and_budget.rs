//! Integration tests for copy-on-latch sealing, sliced copies, frame budget
//! rules 1–4, drop-frame counting and focus-routing invariance under slow
//! compositing.

use kosmo_compositor::{
    BudgetError, ComposeError, CopySliceCursor, CopySliceOutcome, DEFAULT_FRAME_PERIOD_NS,
    FrameBuffer, OutputFrameState, PrivateCopies, REQ_PER_ROUND, SLICE_PX, SliceOutcome,
    compose_tree_scene,
};
use kosmo_focus::{
    Focus, Input as FocusInput, Limits as FocusLimits, Outcome as FocusOutcome,
    Output as FocusOutput, ReservedKey, ReservedKind, SessionKey as FocusSessionKey,
    ViewKey as FocusViewKey,
};
use kosmo_scene::{
    Input as SceneInput, Layer, Limits as SceneLimits, Outcome as SceneOutcome, OutputKey, Rect,
    SessionKey as SceneSessionKey, Size, ViewKey as SceneViewKey, ViewKind, ViewTree,
};
use kosmo_surface::{
    BUFFER_FAULT_CODE, BufferKey, CopyError, Input as SurfaceInput, Limits as SurfaceLimits,
    Outcome as SurfaceOutcome, Output as SurfaceOutput, SessionKey as SurfaceSessionKey,
    SurfaceKey, Surfaces, ViewKey as SurfaceViewKey,
};
use kosmo_types::{
    BufferDesc, Damage, Epoch, FocusGen, HidUsage, InputRecord, KeyAction, KeyEvent, KeyMeaning,
    KeyState, ModSet, MonoTime, PixelFormat, RecordBody,
};

#[test]
fn copy_on_latch_end_to_end_preserves_composed_output() {
    let mut surfaces = Surfaces::new(SurfaceLimits::DEFAULT).unwrap();
    let (s, u, b, v) = (
        SurfaceSessionKey::new(1),
        SurfaceKey::new(1),
        BufferKey::new(1),
        SurfaceViewKey::new(1),
    );
    assert!(matches!(
        surfaces.step(SurfaceInput::CreateSession {
            session: s,
            quotas: None,
        }),
        SurfaceOutcome::Accepted(_)
    ));
    assert!(matches!(
        surfaces.step(SurfaceInput::CreateSurface {
            session: s,
            surface: u,
        }),
        SurfaceOutcome::Accepted(_)
    ));
    assert!(matches!(
        surfaces.step(SurfaceInput::AttachAppView {
            session: s,
            surface: u,
            view: v,
            width: 8,
            height: 8,
        }),
        SurfaceOutcome::Accepted(_)
    ));
    let client_desc = BufferDesc::new(8, 8, 32, PixelFormat::Rgba8Premul).unwrap();
    assert!(matches!(
        surfaces.step(SurfaceInput::CreateBuffer {
            session: s,
            buffer: b,
            desc: client_desc,
        }),
        SurfaceOutcome::Accepted(_)
    ));

    let mut client_pixels = vec![0_u8; client_desc.byte_len() as usize];
    for (i, chunk) in client_pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        chunk.copy_from_slice(&[((i * 3) % 255) as u8, 120, 200, 255]);
    }
    let mut commit_damage = Damage::new(client_desc);
    commit_damage.add(0, 0, 8, 8);
    assert!(matches!(
        surfaces.step(SurfaceInput::Commit {
            session: s,
            surface: u,
            seq: 1,
            buffer: b,
            damage: commit_damage,
        }),
        SurfaceOutcome::Accepted(_)
    ));

    let SurfaceOutcome::Accepted(latch_out) = surfaces.step(SurfaceInput::Latch { surface: u })
    else {
        panic!("latch must be accepted");
    };
    let [
        SurfaceOutput::CopyTask {
            view: copy_view,
            buffer: copy_buf,
            desc: copy_desc,
            damage: copy_damage,
            ..
        },
    ] = latch_out.as_slice()
    else {
        panic!("expected CopyTask, got {latch_out:?}");
    };

    let mut copies = PrivateCopies::new();
    copies.allocate(*copy_view, 8, 8).unwrap();
    copies
        .seal_commit(*copy_view, *copy_desc, &client_pixels, copy_damage)
        .unwrap();

    // Mutate the client buffer AFTER copy-on-latch and BEFORE CompleteCopy (Released).
    let expected_private = copies.get(*copy_view).unwrap().bytes().to_vec();
    client_pixels.fill(0x5A);

    assert_eq!(
        surfaces.step(SurfaceInput::CompleteCopy { buffer: *copy_buf }),
        SurfaceOutcome::Accepted(vec![
            SurfaceOutput::CopyCompleted {
                session: s,
                surface: u,
                view: Some(*copy_view),
                buffer: *copy_buf,
                damage: *copy_damage,
            },
            SurfaceOutput::Released {
                session: s,
                buffer: *copy_buf,
                seq: 1,
            },
        ])
    );

    let mut tree = ViewTree::new(
        &[Size::new(12, 12)],
        SceneLimits {
            views: 4,
            views_per_session: 4,
        },
    )
    .unwrap();
    let scene_view = SceneViewKey::new(v.get());
    assert_eq!(
        tree.step(SceneInput::Register {
            view: scene_view,
            session: SceneSessionKey::new(1),
            kind: ViewKind::Application,
        }),
        SceneOutcome::Accepted
    );
    assert_eq!(
        tree.step(SceneInput::Place {
            view: scene_view,
            output: OutputKey::new(0),
            layer: Layer::Application,
            rect: Rect::new(2, 2, 8, 8),
        }),
        SceneOutcome::Accepted
    );

    let mut out = FrameBuffer::new_opaque_black(12, 12).unwrap();
    let whole = out.whole();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [10, 10, 10, 255],
        &whole,
        &mut out,
    )
    .unwrap();

    // Verify composed pixels equal the pre-mutation snapshot, not 0x5A.
    let mut ref_copies = PrivateCopies::new();
    ref_copies.insert(
        *copy_view,
        FrameBuffer::from_bytes(
            BufferDesc::new(8, 8, 32, PixelFormat::Rgba8Premul).unwrap(),
            expected_private,
        )
        .unwrap(),
    );
    let mut expected_out = FrameBuffer::new_opaque_black(12, 12).unwrap();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &ref_copies,
        [10, 10, 10, 255],
        &whole,
        &mut expected_out,
    )
    .unwrap();
    assert_eq!(out.bytes(), expected_out.bytes());

    // Verify short source copy triggers FailCopy -> BufferFault(72).
    let b2 = BufferKey::new(2);
    assert!(matches!(
        surfaces.step(SurfaceInput::CreateBuffer {
            session: s,
            buffer: b2,
            desc: client_desc,
        }),
        SurfaceOutcome::Accepted(_)
    ));
    assert!(matches!(
        surfaces.step(SurfaceInput::Commit {
            session: s,
            surface: u,
            seq: 2,
            buffer: b2,
            damage: commit_damage,
        }),
        SurfaceOutcome::Accepted(_)
    ));
    assert!(matches!(
        surfaces.step(SurfaceInput::Latch { surface: u }),
        SurfaceOutcome::Accepted(_)
    ));
    let short_src = [0_u8; 8];
    assert_eq!(
        copies
            .seal_commit(v, client_desc, &short_src, &commit_damage)
            .unwrap_err(),
        kosmo_compositor::SealError::Copy(CopyError::SourceLength)
    );
    assert_eq!(
        surfaces.step(SurfaceInput::FailCopy { buffer: b2 }),
        SurfaceOutcome::Accepted(vec![SurfaceOutput::BufferFault {
            session: s,
            buffer: b2,
            code: BUFFER_FAULT_CODE,
        }])
    );
}

#[test]
fn sliced_copy_matches_full_copy_rows() {
    let view = SurfaceViewKey::new(1);
    let src_desc = BufferDesc::new(300, 140, 300 * 2, PixelFormat::Rgb565).unwrap();
    let mut src_bytes = vec![0_u8; src_desc.byte_len() as usize];
    for (idx, chunk) in src_bytes.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let word = ((idx * 17) as u16).to_le_bytes();
        chunk.copy_from_slice(&word);
    }
    let mut damage = Damage::new(src_desc);
    damage.add(10, 5, 250, 120);
    damage.add(0, 130, 300, 10);

    let mut full = PrivateCopies::new();
    full.allocate(view, 300, 140).unwrap();
    full.seal_commit(view, src_desc, &src_bytes, &damage)
        .unwrap();

    let mut sliced = PrivateCopies::new();
    sliced.allocate(view, 300, 140).unwrap();
    let mut cursor = CopySliceCursor::new(src_desc, damage).unwrap();
    let mut steps = 0_u32;
    loop {
        steps += 1;
        match cursor.step_slice(view, &src_bytes, &mut sliced).unwrap() {
            CopySliceOutcome::InProgress { pixels_copied } => {
                assert!(pixels_copied <= SLICE_PX);
            }
            CopySliceOutcome::Completed { pixels_copied } => {
                assert!(pixels_copied <= SLICE_PX);
                break;
            }
        }
    }
    assert!(
        steps >= 2,
        "33,000 pixels should take multiple 16,384-px slices"
    );
    assert!(cursor.is_finished());
    assert_eq!(
        sliced.get(view).unwrap().bytes(),
        full.get(view).unwrap().bytes()
    );
}

#[test]
fn frame_budget_constants_and_state_rules_one_to_four() {
    assert_eq!(SLICE_PX, 16_384);
    assert_eq!(REQ_PER_ROUND, 8);
    assert_eq!(DEFAULT_FRAME_PERIOD_NS, 16_666_667);

    let desc = BufferDesc::new(800, 480, 800 * 4, PixelFormat::Rgba8Premul).unwrap();
    assert_eq!(OutputFrameState::new(desc, 0), Err(BudgetError::ZeroPeriod));
    let xrgb_desc = BufferDesc::new(800, 480, 800 * 4, PixelFormat::Xrgb8888).unwrap();
    assert_eq!(
        OutputFrameState::with_default_period(xrgb_desc),
        Err(BudgetError::UnsupportedFormat)
    );

    let mut state = OutputFrameState::with_default_period(desc).unwrap();
    let mut tree = ViewTree::new(
        &[Size::new(800, 480)],
        SceneLimits {
            views: 4,
            views_per_session: 4,
        },
    )
    .unwrap();
    let (s, v) = (SceneSessionKey::new(1), SceneViewKey::new(1));
    assert_eq!(
        tree.step(SceneInput::Register {
            view: v,
            session: s,
            kind: ViewKind::Application,
        }),
        SceneOutcome::Accepted
    );
    assert_eq!(
        tree.step(SceneInput::Place {
            view: v,
            output: OutputKey::new(0),
            layer: Layer::Application,
            rect: Rect::new(0, 0, 800, 480),
        }),
        SceneOutcome::Accepted
    );
    let mut copies = PrivateCopies::new();
    let mut view_buf = FrameBuffer::new_opaque_black(800, 480).unwrap();
    view_buf.fill([40, 80, 160, 255]);
    copies.insert(v, view_buf);

    let scene: Vec<_> = tree.scene(OutputKey::new(0)).collect();
    let mut target = FrameBuffer::new_opaque_black(800, 480).unwrap();
    let whole = target.whole();

    assert_eq!(state.period_ns(), DEFAULT_FRAME_PERIOD_NS);
    assert_eq!(state.in_flight_latched_at(), None);
    assert_eq!(
        state.step_slice(MonoTime::ZERO, &scene, &copies, [0, 0, 0, 255], &mut target),
        Ok(SliceOutcome::Idle)
    );

    let wrong_desc = BufferDesc::new(400, 480, 400 * 4, PixelFormat::Rgba8Premul).unwrap();
    let mut wrong_dmg = Damage::new(wrong_desc);
    wrong_dmg.add(0, 0, 4, 4);
    assert_eq!(
        state.queue_damage(&wrong_dmg),
        Err(BudgetError::DimensionMismatch)
    );
    let mut wrong_target = FrameBuffer::new_opaque_black(400, 480).unwrap();
    assert_eq!(
        state.step_slice(
            MonoTime::ZERO,
            &scene,
            &copies,
            [0, 0, 0, 255],
            &mut wrong_target
        ),
        Err(ComposeError::OutputSizeMismatch)
    );

    let mut custom = OutputFrameState::new(desc, 8_333_333).unwrap();
    assert_eq!(custom.period_ns(), 8_333_333);
    custom.queue_damage(&whole).unwrap();
    assert!(custom.latch(MonoTime::from_nanos(500)));
    assert_eq!(
        custom.in_flight_latched_at(),
        Some(MonoTime::from_nanos(500))
    );
    assert_eq!(
        custom.in_flight_deadline(),
        Some(MonoTime::from_nanos(500 + 8_333_333))
    );

    // Nothing pending -> latch returns false.
    assert!(!state.latch(MonoTime::ZERO));

    // Rule 2: Latch pending damage with deadline L + T and clear pending.
    state.queue_damage(&whole).unwrap();
    assert!(state.has_pending_damage());
    assert!(state.latch(MonoTime::from_nanos(1_000)));
    assert!(!state.has_pending_damage());
    assert!(state.has_in_flight());
    assert_eq!(
        state.in_flight_latched_at(),
        Some(MonoTime::from_nanos(1_000))
    );
    assert_eq!(
        state.in_flight_deadline(),
        Some(MonoTime::from_nanos(1_000 + DEFAULT_FRAME_PERIOD_NS))
    );

    // Rule 1 & Rule 4: Cannot latch a second in-flight frame; new damage queues for next latch.
    let mut next_dmg = Damage::new(desc);
    next_dmg.add(10, 10, 4, 4);
    state.queue_damage(&next_dmg).unwrap();
    assert!(state.has_pending_damage());
    assert!(!state.latch(MonoTime::from_nanos(2_000)));

    // Rule 3: 800*480 = 384,000 px = 24 slices of 16,384 px (23 full + 7,168 px).
    // Advance clock past 2 deadlines while finishing without aborting.
    let mut slice_count = 0_u32;
    let mut now = MonoTime::from_nanos(1_000);
    let committed_dmg = loop {
        slice_count += 1;
        now = now.saturating_add_nanos(1_500_000); // 24 * 1.5ms = 36ms > 2 * 16.67ms
        match state
            .step_slice(now, &scene, &copies, [0, 0, 0, 255], &mut target)
            .unwrap()
        {
            SliceOutcome::InProgress { pixels_composed } => {
                assert_eq!(pixels_composed, SLICE_PX);
            }
            SliceOutcome::Committed {
                damage,
                pixels_composed,
                missed_deadlines,
            } => {
                assert_eq!(pixels_composed, 384_000 - 23 * SLICE_PX);
                assert_eq!(missed_deadlines, 2);
                break damage;
            }
            SliceOutcome::Idle => panic!("frame must be in flight"),
        }
    };
    assert_eq!(slice_count, 24);
    assert_eq!(committed_dmg, whole);
    assert!(!state.has_in_flight());
    assert_eq!(state.in_flight_latched_at(), None);
    assert!(state.is_device_commit_pending());
    assert_eq!(state.submitted_frames(), 1);
    assert_eq!(state.dropped_frames(), 2);

    // Verify sliced output matches one-shot compose_tree_scene byte-for-byte.
    let mut oneshot = FrameBuffer::new_opaque_black(800, 480).unwrap();
    compose_tree_scene(
        &tree,
        OutputKey::new(0),
        &copies,
        [0, 0, 0, 255],
        &whole,
        &mut oneshot,
    )
    .unwrap();
    assert_eq!(target.bytes(), oneshot.bytes());

    // Rule 1: Pending device commit blocks next latch until completed.
    assert!(!state.latch(now));
    assert!(state.complete_device_commit());
    assert!(!state.complete_device_commit());
    assert!(state.latch(now));
}

#[test]
fn large_deadline_jump_with_min_period_counts_missed_and_saturates() {
    let desc = BufferDesc::new(200, 200, 200 * 4, PixelFormat::Rgba8Premul).unwrap();
    let mut target = FrameBuffer::new_opaque_black(200, 200).unwrap();
    let whole = target.whole();
    let copies = PrivateCopies::new();

    // 40,000 pixels -> 3 slices (16,384 + 16,384 + 7,232) with period_ns = 1.
    let mut min_period = OutputFrameState::new(desc, 1).unwrap();
    min_period.queue_damage(&whole).unwrap();
    assert!(min_period.latch(MonoTime::from_nanos(10)));

    let jump = 1_000_000_000_000_u64;
    let first_now = MonoTime::from_nanos(11 + jump);
    assert_eq!(
        min_period
            .step_slice(first_now, &[], &copies, [0, 0, 0, 255], &mut target)
            .unwrap(),
        SliceOutcome::InProgress {
            pixels_composed: SLICE_PX,
        }
    );
    assert_eq!(min_period.dropped_frames(), jump);

    // Repeating at the exact advanced deadline does not double-count.
    assert_eq!(
        min_period
            .step_slice(first_now, &[], &copies, [0, 0, 0, 255], &mut target)
            .unwrap(),
        SliceOutcome::InProgress {
            pixels_composed: SLICE_PX,
        }
    );
    assert_eq!(min_period.dropped_frames(), jump);

    // Jump all the way to u64::MAX in O(1) time.
    let expected_total_missed = u64::MAX - 11;
    assert_eq!(
        min_period
            .step_slice(
                MonoTime::from_nanos(u64::MAX),
                &[],
                &copies,
                [0, 0, 0, 255],
                &mut target
            )
            .unwrap(),
        SliceOutcome::Committed {
            damage: whole,
            pixels_composed: 40_000 - 2 * SLICE_PX,
            missed_deadlines: expected_total_missed,
        }
    );
    assert_eq!(min_period.dropped_frames(), expected_total_missed);

    // Verify dropped_frames saturates at u64::MAX on a subsequent frame.
    assert!(min_period.complete_device_commit());
    min_period.queue_damage(&whole).unwrap();
    assert!(min_period.latch(MonoTime::ZERO));
    assert_eq!(
        min_period
            .step_slice(
                MonoTime::from_nanos(100),
                &[],
                &copies,
                [0, 0, 0, 255],
                &mut target
            )
            .unwrap(),
        SliceOutcome::InProgress {
            pixels_composed: SLICE_PX,
        }
    );
    assert_eq!(min_period.dropped_frames(), u64::MAX);

    // Verify next_deadline saturates cleanly at u64::MAX when advancing past it.
    let mut near_max = OutputFrameState::new(desc, 1_000_000).unwrap();
    near_max.queue_damage(&whole).unwrap();
    assert!(near_max.latch(MonoTime::from_nanos(u64::MAX - 1_500_000)));
    assert_eq!(
        near_max.in_flight_deadline(),
        Some(MonoTime::from_nanos(u64::MAX - 500_000))
    );
    assert_eq!(
        near_max
            .step_slice(
                MonoTime::from_nanos(u64::MAX),
                &[],
                &copies,
                [0, 0, 0, 255],
                &mut target
            )
            .unwrap(),
        SliceOutcome::InProgress {
            pixels_composed: SLICE_PX,
        }
    );
    assert_eq!(near_max.dropped_frames(), 1);
    assert_eq!(
        near_max
            .step_slice(
                MonoTime::from_nanos(u64::MAX),
                &[],
                &copies,
                [0, 0, 0, 255],
                &mut target
            )
            .unwrap(),
        SliceOutcome::InProgress {
            pixels_composed: SLICE_PX,
        }
    );
    assert_eq!(
        near_max
            .step_slice(
                MonoTime::from_nanos(u64::MAX),
                &[],
                &copies,
                [0, 0, 0, 255],
                &mut target
            )
            .unwrap(),
        SliceOutcome::Committed {
            damage: whole,
            pixels_composed: 40_000 - 2 * SLICE_PX,
            missed_deadlines: 1,
        }
    );
    assert_eq!(near_max.dropped_frames(), 1);
}

#[derive(Debug, PartialEq, Eq)]
struct SimResult {
    submitted_frames: u64,
    dropped_frames: u64,
    elapsed_deadlines: u64,
    routed_records: u64,
    focus_outputs: Vec<FocusOutput>,
}

fn run_virtual_clock_simulation(slice_cost_ns: u64) -> Result<SimResult, String> {
    const WINDOW_NS: u64 = 100_000_000;
    const PERIOD_NS: u64 = DEFAULT_FRAME_PERIOD_NS;

    let desc = BufferDesc::new(800, 480, 800 * 4, PixelFormat::Rgba8Premul)
        .map_err(|err| format!("{err:?}"))?;
    let mut frame_state =
        OutputFrameState::new(desc, PERIOD_NS).map_err(|err| format!("{err:?}"))?;
    let mut target = FrameBuffer::new_opaque_black(800, 480).map_err(|err| format!("{err:?}"))?;
    let whole = target.whole();

    let mut tree = ViewTree::new(
        &[Size::new(800, 480)],
        SceneLimits {
            views: 4,
            views_per_session: 4,
        },
    )
    .map_err(|err| format!("{err:?}"))?;
    let (ss, sv) = (SceneSessionKey::new(1), SceneViewKey::new(1));
    assert_eq!(
        tree.step(SceneInput::Register {
            view: sv,
            session: ss,
            kind: ViewKind::Application,
        }),
        SceneOutcome::Accepted
    );
    assert_eq!(
        tree.step(SceneInput::Place {
            view: sv,
            output: OutputKey::new(0),
            layer: Layer::Application,
            rect: Rect::new(0, 0, 800, 480),
        }),
        SceneOutcome::Accepted
    );
    let mut copies = PrivateCopies::new();
    let mut view_buf = FrameBuffer::new_opaque_black(800, 480).map_err(|err| format!("{err:?}"))?;
    view_buf.fill([20, 120, 200, 255]);
    copies.insert(sv, view_buf);
    let scene: Vec<_> = tree.scene(OutputKey::new(0)).collect();

    let stop_usage = HidUsage::new(0x07, 0x45);
    let mut focus = Focus::new(
        Epoch::new(1),
        FocusGen::new(0),
        &[ReservedKey {
            usage: stop_usage,
            kind: ReservedKind::Stop,
        }],
        FocusLimits {
            sessions: 4,
            views: 4,
            pressed_keys: 8,
        },
    )
    .map_err(|err| format!("{err:?}"))?;
    let (fs, fv) = (FocusSessionKey::new(1), FocusViewKey::new(1));
    assert!(matches!(
        focus.step(FocusInput::RegisterSession { session: fs }),
        FocusOutcome::Accepted(_)
    ));
    assert!(matches!(
        focus.step(FocusInput::RegisterView {
            view: fv,
            session: fs,
        }),
        FocusOutcome::Accepted(_)
    ));
    assert!(matches!(
        focus.step(FocusInput::FocusDecision { view: Some(fv) }),
        FocusOutcome::Accepted(_)
    ));
    assert!(matches!(
        focus.step(FocusInput::ForegroundDecision { session: Some(fs) }),
        FocusOutcome::Accepted(_)
    ));

    // Deterministic input arrival schedule over 0..100ms (10 key press/release pairs + stop press).
    let mut pending_inputs: Vec<(u64, FocusInput)> = Vec::new();
    for i in 0..20_u64 {
        let t = i * 4_500_000 + 500_000;
        let action = if i % 2 == 0 {
            KeyAction::Press
        } else {
            KeyAction::Release
        };
        pending_inputs.push((
            t,
            FocusInput::Key(KeyEvent {
                time: MonoTime::from_nanos(t),
                usage: HidUsage::new(0x07, 0x04),
                action,
                meaning: KeyMeaning::Char('a'),
                mods: ModSet::default(),
                synthetic: false,
            }),
        ));
    }
    pending_inputs.push((
        50_000_000,
        FocusInput::Record(InputRecord {
            time: MonoTime::from_nanos(50_000_000),
            body: RecordBody::Key {
                usage: stop_usage,
                state: KeyState::Press,
            },
        }),
    ));
    pending_inputs.sort_by_key(|(t, _)| *t);

    let mut now_ns = 0_u64;
    let mut input_cursor = 0_usize;
    let mut routed_records = 0_u64;
    let mut focus_outputs = Vec::new();

    // Queue continuous client damage and drive rounds up to WINDOW_NS.
    frame_state
        .queue_damage(&whole)
        .map_err(|err| format!("{err:?}"))?;
    while now_ns < WINDOW_NS {
        let now = MonoTime::from_nanos(now_ns);
        // Priority 0/1: drain all inputs arrived at or before `now_ns`.
        while let Some((arrived_at, input)) = pending_inputs.get(input_cursor) {
            if *arrived_at > now_ns {
                break;
            }
            if let FocusOutcome::Accepted(outs) = focus.step(*input) {
                focus_outputs.extend(outs);
            }
            routed_records += 1;
            input_cursor += 1;
        }

        // Priority 3: complete device commit, latch if ready, and run one compositing slice.
        if frame_state.is_device_commit_pending() {
            frame_state.complete_device_commit();
            frame_state
                .queue_damage(&whole)
                .map_err(|err| format!("{err:?}"))?;
        }
        frame_state.latch(now);
        let next_ns = (now_ns + slice_cost_ns).min(WINDOW_NS);
        frame_state
            .step_slice(
                MonoTime::from_nanos(next_ns),
                &scene,
                &copies,
                [0, 0, 0, 255],
                &mut target,
            )
            .map_err(|err| format!("{err:?}"))?;
        now_ns = next_ns;
    }

    // Drain any final inputs at WINDOW_NS.
    while let Some((arrived_at, input)) = pending_inputs.get(input_cursor) {
        if *arrived_at > WINDOW_NS {
            break;
        }
        if let FocusOutcome::Accepted(outs) = focus.step(*input) {
            focus_outputs.extend(outs);
        }
        routed_records += 1;
        input_cursor += 1;
    }

    Ok(SimResult {
        submitted_frames: frame_state.submitted_frames(),
        dropped_frames: frame_state.dropped_frames(),
        elapsed_deadlines: WINDOW_NS / PERIOD_NS,
        routed_records,
        focus_outputs,
    })
}

#[test]
fn input_routing_invariance_under_slow_compositing() {
    // Fast slices: 200 us/slice -> 4.8 ms per 24-slice frame (< 16.67 ms budget).
    let fast = run_virtual_clock_simulation(200_000).unwrap();
    // Slow slices: 2 ms/slice -> 48 ms per 24-slice frame (> 16.67 ms budget).
    let slow = run_virtual_clock_simulation(2_000_000).unwrap();

    assert_eq!(fast.dropped_frames, 0);
    assert!(fast.submitted_frames >= fast.elapsed_deadlines);

    assert!(slow.dropped_frames > 0);
    assert!(slow.submitted_frames < slow.elapsed_deadlines);
    assert!(slow.submitted_frames < fast.submitted_frames);

    // Input routing count and routed Focus outputs remain strictly equal.
    assert_eq!(slow.routed_records, 21);
    assert_eq!(slow.routed_records, fast.routed_records);
    assert_eq!(slow.focus_outputs, fast.focus_outputs);
}
