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
                // Only start animation (and thus bind server `FrameCredit`) once
                // `surface` has been configured; requesting a frame before the
                // initial rebuilt `Configure` + `present` puts the surface into
                // strict credit-paced mode with zero credits and causes the
                // server to discard the first rebuilt commit.
                if shell.size(surface).is_some() {
                    let spec = AnimationSpec::repeating(now, PROGRESS_CYCLE_NS);
                    if let Ok(id) = shell.frame_clock_mut().start(surface, spec) {
                        self.active = Some(id);
                    }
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
    if end.lost_surfaces.iter().any(|&(lost, _)| lost == surface) {
        // `step_frame_round` already removed `surface` from `FrameClock`; drop
        // the stale animation handle without re-registering on the lost ID.
        progress.active = None;
    } else {
        let after = platform.now();
        let was_active = progress.active_id().is_some();
        progress.sync(shell, surface, after);
        if !was_active && progress.active_id().is_some() {
            let _ = shell.schedule_frame_requests(platform)?;
        }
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
    let mut surface = match platform.create_surface(main) {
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
            Ok(end) => {
                if end.lost_surfaces.iter().any(|&(lost, _)| lost == surface) {
                    shell.frame_clock_mut().remove_surface(surface);
                    let _ = platform.destroy_surface(surface);
                    match platform.create_surface(main) {
                        Ok(rebuilt) => {
                            surface = rebuilt;
                        }
                        Err(PlatformError::Disconnected) => {
                            break ExitReason::Disconnected;
                        }
                        Err(error) => {
                            break ExitReason::Failed(ShellError::Platform(error));
                        }
                    }
                }
            }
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

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
    use kosmo_sdk::kosmo_jobs::{
        EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
    };
    use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
    use kosmo_sdk::kosmo_platform::{
        AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
        EventSource, PixelBufferMut, Platform, PlatformCaps, PlatformError, PlatformEvent,
        Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest,
        WaitEnd,
    };
    use kosmo_sdk::kosmo_types::{
        BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
        MonoTime, NamedKey,
    };

    use super::*;

    struct StillClock;

    impl JobClock for StillClock {
        fn now(&mut self) -> u64 {
            0
        }

        fn fork(&self) -> Box<dyn JobClock> {
            Box::new(StillClock)
        }
    }

    struct SurfaceLostPlatform {
        caps: PlatformCaps,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        now: MonoTime,
        desc: BufferDesc,
        buffers: BTreeMap<SurfaceId, Vec<u8>>,
        next_surface: u32,
        live_surface: Option<SurfaceId>,
        destroyed: Vec<SurfaceId>,
        created: Vec<SurfaceId>,
        presents: Vec<(SurfaceId, Vec<u8>)>,
        frame_requests: Vec<SurfaceId>,
        frame_requested_before_post_rebuild_wait: bool,
        post_lost_old_surface_frame_request: bool,
        saw_surface_lost: bool,
        stage: usize,
    }

    impl Capabilities for SurfaceLostPlatform {
        fn caps(&self) -> PlatformCaps {
            self.caps
        }
    }

    impl Clock for SurfaceLostPlatform {
        fn now(&self) -> MonoTime {
            self.now
        }
    }

    impl ResourceProvider for SurfaceLostPlatform {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            self.resources
                .get(&id)
                .map(Vec::as_slice)
                .ok_or(PlatformError::NotFound)
        }
    }

    impl SurfacePort for SurfaceLostPlatform {
        fn create_surface(&mut self, _req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            let sid = SurfaceId::new(self.next_surface);
            self.next_surface = self.next_surface.saturating_add(1);
            self.live_surface = Some(sid);
            self.buffers.insert(
                sid,
                vec![0; usize::try_from(self.desc.byte_len()).expect("len")],
            );
            self.created.push(sid);
            Ok(sid)
        }

        fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            if self.buffers.remove(&surface).is_none() {
                return Err(PlatformError::StaleHandle);
            }
            self.destroyed.push(surface);
            if self.live_surface == Some(surface) {
                self.live_surface = None;
            }
            Ok(())
        }
    }

    impl Presenter for SurfaceLostPlatform {
        fn buffer(&mut self, surface: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            let bytes = self
                .buffers
                .get_mut(&surface)
                .ok_or(PlatformError::StaleHandle)?;
            Ok(PixelBufferMut {
                desc: self.desc,
                bytes,
            })
        }

        fn present(
            &mut self,
            surface: SurfaceId,
            _damage: &[DamageRect],
        ) -> Result<(), PlatformError> {
            let bytes = self
                .buffers
                .get(&surface)
                .ok_or(PlatformError::StaleHandle)?;
            self.presents.push((surface, bytes.clone()));
            Ok(())
        }

        fn request_frame(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            if !self.buffers.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            if self.saw_surface_lost && surface == SurfaceId::new(1) {
                self.post_lost_old_surface_frame_request = true;
                return Err(PlatformError::StaleHandle);
            }
            self.frame_requests.push(surface);
            Ok(())
        }
    }

    impl ClipboardPort for SurfaceLostPlatform {
        fn set_clipboard(
            &mut self,
            _surface: SurfaceId,
            _snapshot: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }

        fn get_clipboard(
            &mut self,
            _surface: SurfaceId,
            _wanted_type: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl AccessibilitySink for SurfaceLostPlatform {
        fn update(&mut self, surface: SurfaceId, _update: TreeUpdate) -> Result<(), PlatformError> {
            if !self.buffers.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            Ok(())
        }
    }

    impl EventSource for SurfaceLostPlatform {
        fn wait(
            &mut self,
            _deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            let surface = self.live_surface.ok_or(PlatformError::Disconnected)?;
            let step = self.stage;
            self.stage = self.stage.saturating_add(1);
            match step {
                0 => {
                    out.push(PlatformEvent::Configure {
                        surface,
                        size: self.caps.output(),
                    });
                    out.push(PlatformEvent::FocusIn {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                    });
                    Ok(WaitEnd::Events)
                }
                1 => {
                    out.push(PlatformEvent::Released { surface });
                    out.push(PlatformEvent::Key {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                        event: KeyEvent {
                            usage: HidUsage::new(0x07, 0x1E),
                            meaning: KeyMeaning::Char('1'),
                            mods: ModSet::EMPTY,
                            action: KeyAction::Press,
                            time: self.now,
                            synthetic: false,
                        },
                    });
                    out.push(PlatformEvent::Key {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                        event: KeyEvent {
                            usage: HidUsage::new(0x07, 0x28),
                            meaning: KeyMeaning::Named(NamedKey::EXECUTE),
                            mods: ModSet::EMPTY,
                            action: KeyAction::Press,
                            time: self.now,
                            synthetic: false,
                        },
                    });
                    Ok(WaitEnd::Events)
                }
                2 => {
                    // Let surface 1 present the running-job frame with the progress indicator
                    // before SurfaceLost arrives on step 3.
                    out.push(PlatformEvent::Released { surface });
                    Ok(WaitEnd::Events)
                }
                3 => {
                    self.saw_surface_lost = true;
                    out.push(PlatformEvent::Released { surface });
                    out.push(PlatformEvent::SurfaceLost {
                        surface,
                        new_epoch: Epoch::new(2),
                    });
                    Ok(WaitEnd::Events)
                }
                4 => {
                    self.frame_requested_before_post_rebuild_wait =
                        self.frame_requests.contains(&SurfaceId::new(2));
                    out.push(PlatformEvent::Configure {
                        surface,
                        size: self.caps.output(),
                    });
                    out.push(PlatformEvent::FocusIn {
                        surface,
                        stamp: Stamp::new(Epoch::new(2), FocusGen::new(1)),
                    });
                    Ok(WaitEnd::Events)
                }
                _ => Err(PlatformError::Disconnected),
            }
        }
    }

    impl Platform for SurfaceLostPlatform {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    #[test]
    fn run_animated_rebuilds_surface_on_surface_lost_and_resyncs_progress() {
        let mut controllable = ControllableBackend::new();
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(b"value\t1\t0\t0\t1\n".to_vec()),
            EchoedVersions::new(1, 0, 0),
        );
        controllable.plan(
            0,
            Plan::new()
                .request(report)
                .gate(Gate::Between(0), Release::OnCancel),
        );
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());

        let size = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("valid size");
        let desc = BufferDesc::new(
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SURFACE_WIDTH * 4,
            SURFACE_FORMAT,
        )
        .expect("valid desc");
        let mut platform = SurfaceLostPlatform {
            caps: PlatformCaps::new(vec![SURFACE_FORMAT], size),
            resources: resources(),
            now: MonoTime::ZERO,
            desc,
            buffers: BTreeMap::new(),
            next_surface: 1,
            live_surface: None,
            destroyed: Vec::new(),
            created: Vec::new(),
            presents: Vec::new(),
            frame_requests: Vec::new(),
            frame_requested_before_post_rebuild_wait: false,
            post_lost_old_surface_frame_request: false,
            saw_surface_lost: false,
            stage: 0,
        };

        let status = run_animated(
            &mut platform,
            app,
            jobs,
            main_surface().expect("main surface"),
        );
        assert_eq!(status.reason, ExitReason::Disconnected);
        assert_eq!(status.shutdown, Ok(()));
        assert!(
            !platform.post_lost_old_surface_frame_request,
            "run_animated must never request_frame on the lost surface ID after SurfaceLost"
        );
        assert_eq!(platform.created, vec![SurfaceId::new(1), SurfaceId::new(2)]);
        assert!(platform.destroyed.contains(&SurfaceId::new(1)));
        assert!(platform.destroyed.contains(&SurfaceId::new(2)));
        assert!(
            !platform.frame_requested_before_post_rebuild_wait,
            "run_animated must not bind FrameCredit on the rebuilt surface before its initial Configure + present"
        );
        assert!(
            platform
                .frame_requests
                .iter()
                .any(|&sid| sid == SurfaceId::new(2)),
            "rebuilt surface must re-sync CalcProgressAnimation frame requests on its Configure round: {:?}",
            platform.frame_requests
        );
        let pre_lost = platform
            .presents
            .iter()
            .rev()
            .find(|(sid, _)| *sid == SurfaceId::new(1))
            .map(|(_, bytes)| bytes)
            .expect("present on surface 1 before SurfaceLost");
        let rebuilt = platform
            .presents
            .iter()
            .find(|(sid, _)| *sid == SurfaceId::new(2))
            .map(|(_, bytes)| bytes)
            .expect("whole-frame redraw on rebuilt surface 2");
        assert!(
            rebuilt == pre_lost,
            "rebuilt frame on surface 2 must match pre-SurfaceLost frame byte-for-byte (len {} vs {})",
            rebuilt.len(),
            pre_lost.len()
        );
    }
}
