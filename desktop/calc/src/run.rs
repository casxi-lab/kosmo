//! The calculator on the headless backend: the backend with its resources,
//! the main surface and the rounds that run it until it is idle.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformCaps, PlatformError, ResourceId, SurfaceId, SurfaceRequest,
    SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_text::{MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::{MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    AnimationId, AnimationSpec, ExitReason, ExitStatus, RoundEnd, Shell, ShellError,
};

use crate::app::Calculator;
use crate::port::Jobs;

/// The width of the calculator's main surface in pixels.
pub const SURFACE_WIDTH: u32 = 480;

/// The height of the calculator's main surface in pixels.
pub const SURFACE_HEIGHT: u32 = 200;

/// The pixel format of the buffer of the calculator's main surface.
pub const SURFACE_FORMAT: PixelFormat = PixelFormat::Xrgb8888;

/// The most rounds that [`run_to_idle`] runs: 65,536, as many as the
/// script runner of `kosmo-testkit` runs for one line of a script.
pub const MAX_ROUNDS: usize = 65_536;

/// The resources of a backend for the calculator: the bytes of the two
/// fonts of `kosmo-text`, which its constants embed, named by their files
/// in its asset manifest, as the shell fetches them before its first round.
pub fn resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
    ])
}

/// A headless backend for the calculator: an output of the size of the
/// main surface, the pixel format [`SURFACE_FORMAT`] and the
/// [`resources`]. `None` only if the size were not a valid pixel size.
pub fn headless_backend() -> Option<HeadlessBackend> {
    let output = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?;
    let caps = PlatformCaps::new(vec![SURFACE_FORMAT], output);
    Some(HeadlessBackend::new(caps, resources()))
}

/// The request of the calculator's main surface: the role `Main`, the
/// size [`SURFACE_WIDTH`] by [`SURFACE_HEIGHT`] and the format
/// [`SURFACE_FORMAT`]. `None` only if the size were not a valid pixel size.
pub fn main_surface() -> Option<SurfaceRequest> {
    Some(SurfaceRequest {
        role: SurfaceRole::Main,
        size: PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?,
        format: SURFACE_FORMAT,
    })
}

/// Why [`run_to_idle`] stopped before the calculator was idle.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotIdle {
    /// A round failed with this error.
    Failed(ShellError),
    /// The calculator was not idle after [`MAX_ROUNDS`] rounds.
    TooManyRounds,
}

impl fmt::Display for NotIdle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotIdle::Failed(error) => write!(f, "a round failed: {error}"),
            NotIdle::TooManyRounds => {
                write!(f, "the calculator was not idle after {MAX_ROUNDS} rounds")
            }
        }
    }
}

impl Error for NotIdle {}

/// Runs rounds of `shell` on `platform` through the single-round entry,
/// each with the shell's deadline, until the calculator is idle.
///
/// The calculator is idle when a round that starts with no receipt
/// waiting and no deadline due finds no platform event, its wait returning
/// `Idle`, and leaves no receipt waiting, no deadline due and no job
/// accepted through the execution port whose terminal state has not been
/// taken. Only a driver advances the clock of the headless backend, and
/// this function does not, so a deadline in the future is never due here.
///
/// It is only for a calculator with no job running on a thread, as when
/// `kosmo calc` runs it: that subcommand submits no job. The rounds do not
/// wait for a job, and the wait of the headless backend never blocks, so
/// while a job of the host stub runs on its worker thread, each round ends
/// at once with the calculator not idle, and the rounds go on until the
/// job ends or [`MAX_ROUNDS`] have run, depending on how fast the thread
/// is.
///
/// # Errors
///
/// [`NotIdle::Failed`] with the error of a round, and
/// [`NotIdle::TooManyRounds`] when the calculator is not idle after
/// [`MAX_ROUNDS`] rounds.
pub fn run_to_idle<B: JobBackend, P: Platform>(
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
) -> Result<(), NotIdle> {
    for _ in 0..MAX_ROUNDS {
        let quiet = !shell.has_receipts() && !due(shell, platform);
        let deadline = shell.next_deadline();
        let end = shell
            .run_round(platform, deadline)
            .map_err(NotIdle::Failed)?;
        let done = !shell.has_receipts() && !due(shell, platform) && shell.port().unfinished() == 0;
        if quiet && end.wait == WaitEnd::Idle && done {
            return Ok(());
        }
    }
    Err(NotIdle::TooManyRounds)
}

/// Period of one indeterminate progress indicator sweep in nanoseconds (1 second).
pub const PROGRESS_CYCLE_NS: u64 = 1_000_000_000;

/// Tracks the [`FrameClock`](kosmo_sdk::kosmo_ui::FrameClock) animation driving
/// the calculator's running-job progress indicator on a surface.
///
/// The animation starts when a job begins running, advances
/// [`Calculator::progress_phase`] on every coalesced frame tick, and cancels
/// itself immediately once all running jobs complete or cancel so the
/// framework returns to zero-frame idle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CalcProgressAnimation {
    active: Option<AnimationId>,
}

impl CalcProgressAnimation {
    /// Creates an idle tracker with no active animation.
    pub const fn new() -> Self {
        Self { active: None }
    }

    /// Returns the currently registered [`AnimationId`], if a job is running.
    pub const fn active_id(&self) -> Option<AnimationId> {
        self.active
    }

    /// Synchronizes `shell.frame_clock_mut()` with `shell.app().has_running_job()`.
    ///
    /// Starts a repeating linear progress animation on `surface` when a job is
    /// running and none is active, or cancels the active animation and clears
    /// [`Calculator::progress_phase`] as soon as no job is running.
    pub fn sync<B: JobBackend>(
        &mut self,
        shell: &mut Shell<Calculator<B>>,
        surface: SurfaceId,
        now: MonoTime,
    ) {
        let running = shell.app().has_running_job();
        // If the surface was lost or closed (`FrameClock::remove_surface`), discard any
        // stale `AnimationId` so a running job re-registers a fresh animation on `surface`.
        if self.active.is_some() && !shell.frame_clock().has_active_on(surface) {
            self.active = None;
        }
        match (running, self.active) {
            (true, None) => {
                let spec = AnimationSpec::repeating(now, PROGRESS_CYCLE_NS);
                if let Ok(id) = shell.frame_clock_mut().start(surface, spec) {
                    self.active = Some(id);
                }
            }
            (false, Some(id)) => {
                let _ = shell.frame_clock_mut().cancel(id);
                self.active = None;
                shell.app_mut().set_progress_phase(None);
            }
            (false, None) => {
                if shell.app().progress_phase().is_some() {
                    shell.app_mut().set_progress_phase(None);
                }
            }
            (true, Some(_)) => {}
        }
    }
}

/// Runs one frame-clock-aware round of the calculator on `platform`.
///
/// Synchronizes `progress` before and after [`Shell::step_frame_round`] so a
/// newly accepted job starts its [`ProgressIndicator`](kosmo_sdk::kosmo_controls::ProgressIndicator)
/// animation immediately (issuing a coalesced `Presenter::request_frame`) and
/// a completed or cancelled job cancels the animation, clears the progress bar,
/// and returns [`FrameClock`](kosmo_sdk::kosmo_ui::FrameClock) to idle with
/// zero frames rendered when idle.
pub fn step_animated_round<B: JobBackend, P: Platform>(
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
    surface: SurfaceId,
    deadline: Option<MonoTime>,
    progress: &mut CalcProgressAnimation,
) -> Result<RoundEnd, ShellError> {
    let now = platform.now();
    progress.sync(shell, surface, now);
    let active_id = progress.active_id();
    let end = shell.step_frame_round(platform, deadline, |app, ticks| {
        if !app.has_running_job() {
            app.set_progress_phase(None);
            return;
        }
        for tick in ticks {
            if tick.surface != surface {
                continue;
            }
            for sample in &tick.samples {
                if active_id.is_none_or(|id| id == sample.id) {
                    let phase =
                        u8::try_from((sample.progress_ppm / 10_000).min(100)).unwrap_or(100);
                    app.set_progress_phase(Some(phase));
                }
            }
        }
    })?;
    let after = platform.now();
    let was_active = progress.active_id().is_some();
    progress.sync(shell, surface, after);
    if !was_active && progress.active_id().is_some() {
        let _ = shell.schedule_frame_requests(platform)?;
    }
    Ok(end)
}

/// Runs the calculator on `platform` through the frame-clock-aware round loop
/// until the platform disconnects or a fatal error occurs.
///
/// Mirrors `kosmo_ui::run` for surface creation, cleanup, and platform
/// shutdown while using [`CalcProgressAnimation`] and [`step_animated_round`]
/// so running jobs drive `ProgressIndicator` through `FrameClock` and return
/// to zero-frame idle on completion or cancellation.
pub fn run_animated<B: JobBackend, P: Platform>(
    platform: &mut P,
    app: Calculator<B>,
    port: Jobs<B>,
    main: SurfaceRequest,
) -> ExitStatus {
    let surface = match platform.create_surface(main) {
        Ok(surface) => surface,
        Err(PlatformError::Disconnected) => {
            return ExitStatus::new(ExitReason::Disconnected, platform.shutdown());
        }
        Err(error) => {
            return ExitStatus::new(
                ExitReason::Failed(ShellError::Platform(error)),
                platform.shutdown(),
            );
        }
    };
    let mut shell = Shell::new(app, port);
    let mut progress = CalcProgressAnimation::new();
    let reason = loop {
        let deadline = shell.next_deadline();
        match step_animated_round(&mut shell, platform, surface, deadline, &mut progress) {
            Ok(_) => {}
            Err(ShellError::Platform(PlatformError::Disconnected)) => {
                break ExitReason::Disconnected;
            }
            Err(ShellError::MissingResource(id)) => break ExitReason::MissingResource(id),
            Err(error) => break ExitReason::Failed(error),
        }
    };
    let _ = platform.destroy_surface(surface);
    ExitStatus::new(reason, platform.shutdown())
}

/// Whether the shell's deadline is not later than the platform's clock.
fn due<B: JobBackend, P: Platform>(shell: &Shell<Calculator<B>>, platform: &P) -> bool {
    shell
        .next_deadline()
        .is_some_and(|deadline| deadline <= platform.now())
}
