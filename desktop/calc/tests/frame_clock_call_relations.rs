//! End-to-end frame-clock and progress-indicator call-relation test for the
//! calculator: submitting a running job activates `FrameClock` and
//! `ProgressIndicator::indeterminate` (`Role::ProgressIndicator`,
//! [`PROGRESS_NAME`]), advances its phase across deterministic virtual-clock
//! ticks driven by `HeadlessBackend`'s own `Presenter::request_frame` hints,
//! returns to zero-frame idle on job completion and on job cancellation, and
//! reaches the framework frame-scheduling call probes (`kosmo-ui::frame_clock`
//! and `kosmo-ui::request_frame`).
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes and the test hooks, which only the
// command line turns on, as `--features call-probes,test-hooks`; without
// them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]

mod support;

use kosmo_calc::{
    CalcProgressAnimation, Calculator, INPUT_NAME, Jobs, PROGRESS_NAME, RESULT_NAME, WINDOW_NAME,
    main_surface, step_animated_round,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Release};
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_platform::{
    Clock, PlatformError, PlatformEvent, PlatformTestHooks, Stamp, SurfacePort,
};
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_types::{
    Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::Shell;
use support::{MAIN, NEW_LINE, OLD_LINE, backend, reporting};

/// The public framework entries reached when submitting a gated calculation,
/// stepping the running-job progress indicator across `FrameClock` ticks,
/// completing and cancelling jobs, and querying the accessibility tree.
const ENTRIES: [&str; 43] = [
    "kosmo-jobs::cancel",
    "kosmo-jobs::open_session",
    "kosmo-jobs::poll",
    "kosmo-jobs::submit_group",
    "kosmo-jobs::take",
    "kosmo-math-controls::argument_hint",
    "kosmo-math-controls::formula",
    "kosmo-math-controls::math_view",
    "kosmo-math-controls::result_view",
    "kosmo-math-controls::settings_line",
    "kosmo-math-kalyx::convert",
    "kosmo-math-kalyx::read_output_line",
    "kosmo-math-layout::caret",
    "kosmo-math-layout::fit",
    "kosmo-math-layout::layout",
    "kosmo-math-model::edit",
    "kosmo-math-model::judge",
    "kosmo-math-model::linear_text",
    "kosmo-math-model::of_line",
    "kosmo-math-model::of_structure",
    "kosmo-math-model::parse",
    "kosmo-math-model::parts",
    "kosmo-math-model::render",
    "kosmo-math-model::shorten",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::edit",
    "kosmo-scratchpad::prepare",
    "kosmo-testkit::find",
    "kosmo-text::math",
    "kosmo-text::prepare",
    "kosmo-ui::deliver",
    "kosmo-ui::finish_with",
    "kosmo-ui::focus_check",
    "kosmo-ui::frame_clock",
    "kosmo-ui::grid",
    "kosmo-ui::l10n_format",
    "kosmo-ui::measured_leaf",
    "kosmo-ui::request_frame",
    "kosmo-ui::run_round",
    "kosmo-ui::scroll_list",
];

struct StillClock;

impl JobClock for StillClock {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(StillClock)
    }
}

fn char_key(ch: char, time: MonoTime) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time,
        synthetic: false,
    }
}

fn named_key(named: NamedKey, usage: u16, time: MonoTime) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(0x07, usage),
        meaning: KeyMeaning::Named(named),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time,
        synthetic: false,
    }
}

fn advance_by(
    backend: &mut (impl PlatformTestHooks + Clock),
    delta_ns: u64,
) -> Result<MonoTime, PlatformError> {
    let target = backend.now().saturating_add_nanos(delta_ns);
    backend.advance_to(target)?;
    Ok(target)
}

#[test]
fn calculator_running_job_drives_progress_indicator_via_frame_clock_and_returns_idle() {
    let before = probes::check(&ENTRIES).unwrap_err();
    assert_eq!(before.entries, ENTRIES);

    let mut controllable = ControllableBackend::new();
    let job1_plan = reporting(OLD_LINE)
        .expect("job 1 plan")
        .gate(Gate::Finished, Release::Manual);
    let job2_plan = reporting(NEW_LINE)
        .expect("job 2 plan")
        .gate(Gate::Between(0), Release::Manual);
    controllable.plan(0, job1_plan);
    controllable.plan(1, job2_plan);

    let jobs = Jobs::new(JobLayer::new(controllable, Box::new(StillClock))).expect("job port");
    let session = jobs.session();
    let mut shell = Shell::new(Calculator::new(session), jobs);
    let mut backend = backend().expect("headless backend");
    let surface = backend
        .create_surface(main_surface().expect("main surface"))
        .expect("create main surface");
    assert_eq!(surface, MAIN);
    let mut progress = CalcProgressAnimation::new();

    // Initial idle configure + focus + release.
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("initial animated round");
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("release round");

    assert!(!shell.app().has_running_job());
    assert!(shell.frame_clock().is_idle());
    assert_eq!(shell.frame_clock().metrics().frame_requests_sent, 0);

    // Type `x^2` and press Execute -> job 1 starts and blocks at `Gate::Finished`.
    for ch in ['x', '^', '2'] {
        let t = advance_by(&mut backend, 10_000_000).expect("advance clock");
        backend
            .inject(PlatformEvent::Key {
                surface,
                stamp,
                event: char_key(ch, t),
            })
            .expect("inject char");
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("edit round");
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("edit release round");
    }
    let exec_time = advance_by(&mut backend, 10_000_000).expect("advance clock");
    backend
        .inject(PlatformEvent::Key {
            surface,
            stamp,
            event: named_key(NamedKey::EXECUTE, 0x28, exec_time),
        })
        .expect("inject execute");
    // Round 1: emits Submit effect; Round 2: processes Accepted receipt -> job 1 is running
    // and `step_animated_round` registers the repeating animation + calls `request_frame`,
    // causing `HeadlessBackend` to enqueue a real `PlatformEvent::Frame` hint.
    for _ in 0..2 {
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("submit round");
    }
    assert!(shell.app().has_running_job(), "job 1 must be running");
    assert!(
        !shell.frame_clock().is_idle(),
        "frame clock must be active while job 1 runs"
    );
    assert!(
        shell.frame_clock().metrics().frame_requests_sent >= 1,
        "running job must request a frame"
    );

    // Advance virtual clock across two real backend-queued frame hints (each `step_animated_round`
    // consumes the hint from `HeadlessBackend` and requests the next one); verify progress phase
    // advances monotonically and `Role::ProgressIndicator` appears in the accessibility tree.
    let mut phases = Vec::new();
    for _ in 0..2 {
        let _ = advance_by(&mut backend, 16_666_667).expect("advance clock");
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("frame tick round");
        phases.push(
            shell
                .app()
                .progress_phase()
                .expect("progress phase must be set during tick"),
        );
    }
    assert!(
        phases[1] > phases[0],
        "progress phase must advance across real backend frame hints: {phases:?}"
    );
    let tree_running = backend
        .a11y_tree(surface)
        .expect("a11y tree ok")
        .expect("accessibility tree while running");
    assert!(
        find(tree_running, Role::ProgressIndicator, PROGRESS_NAME).is_ok(),
        "Role::ProgressIndicator named {PROGRESS_NAME} must be visible while job runs"
    );
    assert!(find(tree_running, Role::Window, WINDOW_NAME).is_ok());
    assert!(find(tree_running, Role::TextInput, INPUT_NAME).is_ok());
    assert!(find(tree_running, Role::Status, RESULT_NAME).is_ok());

    // Release job 1 (`Gate::Finished`) so job 1 completes -> progress indicator disappears
    // and `FrameClock` returns to zero-frame idle.
    shell
        .port_mut()
        .layer_mut()
        .controllable()
        .release(0, Gate::Finished);
    for _ in 0..8 {
        let _ = advance_by(&mut backend, 20_000_000).expect("advance clock");
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("completion poll round");
        if !shell.app().has_running_job() {
            break;
        }
    }
    assert!(!shell.app().has_running_job(), "job 1 must have completed");
    assert_eq!(shell.app().progress_phase(), None);
    assert!(
        shell.frame_clock().is_idle(),
        "frame clock must return to idle after job completion"
    );
    assert_eq!(shell.next_deadline(), None);
    let tree_done = backend
        .a11y_tree(surface)
        .expect("a11y tree done ok")
        .expect("accessibility tree after completion");
    assert!(
        find(tree_done, Role::ProgressIndicator, PROGRESS_NAME).is_err(),
        "progress indicator must disappear when idle"
    );

    // Drain any release from the completion frame, then confirm idle rounds produce
    // zero frame requests and zero drawn frames.
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("drain completion release");
    let reqs_idle = shell.frame_clock().metrics().frame_requests_sent;
    for _ in 0..3 {
        let _ = advance_by(&mut backend, 50_000_000).expect("advance clock");
        let idle_end = step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("idle round after completion");
        assert!(idle_end.output.frames.is_empty());
    }
    assert_eq!(shell.frame_clock().metrics().frame_requests_sent, reqs_idle);

    // Submit job 2 (gated at `Gate::Between(0)`), verify active `Role::ProgressIndicator`,
    // then cancel via `NamedKey::CANCEL` BEFORE releasing the gate so cancellation truly
    // cancels job 2 rather than letting it complete normally.
    let exec2_time = advance_by(&mut backend, 10_000_000).expect("advance clock");
    backend
        .inject(PlatformEvent::Key {
            surface,
            stamp,
            event: named_key(NamedKey::EXECUTE, 0x28, exec2_time),
        })
        .expect("inject execute 2");
    for _ in 0..2 {
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("submit job 2 round");
    }
    assert!(shell.app().has_running_job(), "job 2 must be running");
    assert!(!shell.frame_clock().is_idle());

    // Consume a real backend-queued frame hint while job 2 runs and assert a11y progress bar.
    let _ = advance_by(&mut backend, 16_666_667).expect("advance clock");
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("job 2 tick round");
    assert!(shell.app().progress_phase().is_some());
    let tree_job2 = backend
        .a11y_tree(surface)
        .expect("a11y tree job 2 ok")
        .expect("accessibility tree while job 2 runs");
    assert!(
        find(tree_job2, Role::ProgressIndicator, PROGRESS_NAME).is_ok(),
        "Role::ProgressIndicator must be visible while job 2 runs"
    );

    // Inject `NamedKey::CANCEL` and step a round so `out.cancel(id)` reaches `JobLayer`
    // BEFORE releasing `Gate::Between(0)`.
    let cancel_time = advance_by(&mut backend, 10_000_000).expect("advance clock");
    backend
        .inject(PlatformEvent::Key {
            surface,
            stamp,
            event: named_key(NamedKey::CANCEL, 0x29, cancel_time),
        })
        .expect("inject cancel");
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("dispatch cancel to job layer");
    shell
        .port_mut()
        .layer_mut()
        .controllable()
        .release(1, Gate::Between(0));
    for _ in 0..8 {
        let _ = advance_by(&mut backend, 20_000_000).expect("advance clock");
        step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("cancel poll round");
        if !shell.app().has_running_job() {
            break;
        }
    }
    assert!(!shell.app().has_running_job(), "job 2 must be cancelled");
    let record = shell.app().record();
    assert!(
        record.iter().any(
            |line| line.starts_with("entry 1 job 2:") && line.contains("the job was cancelled")
        ),
        "job 2 must record cancelled terminal state, got record: {record:?}"
    );
    assert_eq!(shell.app().progress_phase(), None);
    assert!(
        shell.frame_clock().is_idle(),
        "frame clock must return to idle after job cancellation"
    );
    let tree_after_cancel = backend
        .a11y_tree(surface)
        .expect("a11y tree after cancel ok")
        .expect("accessibility tree after cancel");
    assert!(
        find(tree_after_cancel, Role::ProgressIndicator, PROGRESS_NAME).is_err(),
        "progress indicator must disappear after cancellation"
    );
    // Drain the cancel receipt and release from the cancellation frame.
    step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
        .expect("drain cancel release");
    assert_eq!(shell.next_deadline(), None);
    let reqs_after_cancel = shell.frame_clock().metrics().frame_requests_sent;
    for _ in 0..2 {
        let _ = advance_by(&mut backend, 50_000_000).expect("advance clock");
        let idle_end = step_animated_round(&mut shell, &mut backend, surface, None, &mut progress)
            .expect("idle round after cancel");
        assert!(idle_end.output.frames.is_empty());
    }
    assert_eq!(
        shell.frame_clock().metrics().frame_requests_sent,
        reqs_after_cancel
    );

    assert_eq!(probes::check(&ENTRIES), Ok(()));
    assert_eq!(probes::recorded(), ENTRIES);
}
