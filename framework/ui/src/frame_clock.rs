//! Unified frame clock and animation scheduler driven by injected monotonic
//! time, platform frame hints, and presentation feedback.
//!
//! - When no animations are registered, the scheduler is completely idle:
//!   [`FrameClock::is_idle`] is `true`, [`FrameClock::next_deadline`] returns
//!   `None`, and no frame requests are emitted.
//! - Multiple concurrent animations on the same surface coalesce into at most
//!   one frame request and at most one [`FrameTick`] per [`FrameHint`]
//!   interval.
//! - Animation progression is strictly time-based in parts-per-million
//!   (`0..=1_000_000`) computed with exact integer arithmetic from
//!   [`MonoTime`]. When presentation feedback reports a discarded frame or a
//!   frame-budget overrun, the scheduler increases its throttle stride to skip
//!   intermediate draws while never skipping a completion frame, so throttled
//!   and unthrottled runs converge on the exact same end state.

use std::collections::{BTreeMap, VecDeque};

use kosmo_platform::{FrameHint, PresentationOutcome, SurfaceId};
use kosmo_types::MonoTime;

/// Maximum number of concurrent animations tracked across all surfaces.
pub const MAX_ANIMATIONS: usize = 64;

/// Maximum in-flight draw target timestamps retained per surface for overrun matching.
const MAX_PENDING_DRAWS: usize = 16;

/// Full progress in parts-per-million (`100%`).
pub const PROGRESS_COMPLETE_PPM: u32 = 1_000_000;

/// Default frame interval (60 Hz, rounded up to whole nanoseconds).
pub const DEFAULT_FRAME_INTERVAL_NS: u64 = 16_666_667;

/// Identifier of an animation registered with [`FrameClock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnimationId(u64);

impl AnimationId {
    /// Returns the raw monotonic identifier value.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Specification of a time-based animation driven by [`FrameClock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationSpec {
    /// Virtual monotonic start time of the animation.
    pub start: MonoTime,
    /// Duration of one cycle in nanoseconds (`0` completes immediately).
    pub duration_ns: u64,
    /// Whether the animation repeats indefinitely after each cycle.
    pub repeat: bool,
}

impl AnimationSpec {
    /// Constructs a finite one-shot animation starting at `start` for `duration_ns`.
    pub const fn once(start: MonoTime, duration_ns: u64) -> Self {
        Self {
            start,
            duration_ns,
            repeat: false,
        }
    }

    /// Constructs a repeating animation starting at `start` with period `duration_ns`.
    pub const fn repeating(start: MonoTime, duration_ns: u64) -> Self {
        Self {
            start,
            duration_ns,
            repeat: true,
        }
    }

    /// Evaluates the animation at `sample_time` using pure integer arithmetic.
    pub const fn sample_at(self, id: AnimationId, sample_time: MonoTime) -> AnimationSample {
        let elapsed_ns = sample_time.as_nanos().saturating_sub(self.start.as_nanos());
        if self.duration_ns == 0 {
            return AnimationSample {
                id,
                elapsed_ns,
                progress_ppm: PROGRESS_COMPLETE_PPM,
                completed: !self.repeat,
            };
        }
        if self.repeat {
            let phase = elapsed_ns % self.duration_ns;
            let scaled = (phase as u128).saturating_mul(PROGRESS_COMPLETE_PPM as u128)
                / (self.duration_ns as u128);
            let progress_ppm = if scaled > PROGRESS_COMPLETE_PPM as u128 {
                PROGRESS_COMPLETE_PPM
            } else {
                scaled as u32
            };
            AnimationSample {
                id,
                elapsed_ns,
                progress_ppm,
                completed: false,
            }
        } else if elapsed_ns >= self.duration_ns {
            AnimationSample {
                id,
                elapsed_ns,
                progress_ppm: PROGRESS_COMPLETE_PPM,
                completed: true,
            }
        } else {
            let scaled = (elapsed_ns as u128).saturating_mul(PROGRESS_COMPLETE_PPM as u128)
                / (self.duration_ns as u128);
            let progress_ppm = if scaled > PROGRESS_COMPLETE_PPM as u128 {
                PROGRESS_COMPLETE_PPM
            } else {
                scaled as u32
            };
            AnimationSample {
                id,
                elapsed_ns,
                progress_ppm,
                completed: false,
            }
        }
    }

    /// Returns `true` when this non-repeating animation finishes at or before `sample_time`.
    pub const fn completes_at(self, sample_time: MonoTime) -> bool {
        if self.repeat {
            return false;
        }
        sample_time.as_nanos().saturating_sub(self.start.as_nanos()) >= self.duration_ns
    }
}

/// Sampled state of a single animation at a frame tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationSample {
    /// Animation identifier.
    pub id: AnimationId,
    /// Nanoseconds elapsed since the animation's start time.
    pub elapsed_ns: u64,
    /// Progress in parts-per-million (`0..=1_000_000`).
    pub progress_ppm: u32,
    /// `true` on the final frame of a non-repeating animation.
    pub completed: bool,
}

/// Coalesced animation samples produced for a single surface frame tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameTick {
    /// Target surface for this frame.
    pub surface: SurfaceId,
    /// Frame hint that triggered this tick.
    pub hint: FrameHint,
    /// Active animation samples in ascending [`AnimationId`] order.
    pub samples: Vec<AnimationSample>,
}

/// Decision produced when [`FrameClock::on_frame_hint`] receives a platform frame hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameDecision {
    /// Surface has no active animations; no draw or follow-up frame request is needed.
    Idle,
    /// Frame budget throttling skipped this intermediate tick; animations remain active.
    ///
    /// The surface should still present once, since a platform that paces its
    /// ticks by presentations gives no more of them otherwise. That commit is
    /// not one for [`FrameClock::record_animated_commit`].
    Skipped {
        /// Hint that was skipped.
        hint: FrameHint,
    },
    /// Surface should render and present using the coalesced animation samples.
    Draw(FrameTick),
}

/// Policy configuration for [`FrameClock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameClockConfig {
    /// Fallback interval used when a hint carries `interval_ns == 0`.
    pub default_interval_ns: u64,
    /// Maximum throttle stride reached under sustained overruns or discards (`>= 1`).
    pub max_throttle_stride: u32,
    /// Number of consecutive on-time presentations before stepping down throttle stride.
    pub recovery_frames: u32,
}

impl Default for FrameClockConfig {
    fn default() -> Self {
        Self {
            default_interval_ns: DEFAULT_FRAME_INTERVAL_NS,
            max_throttle_stride: 4,
            recovery_frames: 2,
        }
    }
}

/// Counters recording frame scheduling, coalescing, and throttling behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMetrics {
    /// Platform frame requests issued by the scheduler.
    pub frame_requests_sent: u64,
    /// Duplicate frame requests coalesced while one was already in flight.
    pub frame_requests_coalesced: u64,
    /// Coalesced animation ticks delivered for drawing.
    pub ticks_drawn: u64,
    /// Intermediate ticks skipped by budget/discard throttling.
    pub ticks_skipped: u64,
    /// `Presented` outcomes observed via presentation feedback.
    pub presented_frames: u64,
    /// `Discarded` outcomes observed via presentation feedback.
    pub discarded_frames: u64,
    /// Presented frames whose presentation timestamp overran target + interval.
    pub overrun_frames: u64,
}

/// Error returned when registering an animation fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameClockError {
    /// Active animation count reached [`MAX_ANIMATIONS`].
    CapacityExhausted,
}

#[derive(Clone, Copy, Debug)]
struct ActiveAnimation {
    surface: SurfaceId,
    spec: AnimationSpec,
}

#[derive(Clone, Debug)]
struct SurfaceSchedule {
    frame_requested: bool,
    unpaced: bool,
    unpaced_next_due: Option<MonoTime>,
    last_hint: Option<FrameHint>,
    uses_commit_seq: bool,
    pending_draws: BTreeMap<u64, (MonoTime, u64)>,
    untagged_draws: VecDeque<(MonoTime, u64)>,
    throttle_stride: u32,
    ticks_until_draw: u32,
    on_time_streak: u32,
}

impl SurfaceSchedule {
    fn new() -> Self {
        Self {
            frame_requested: false,
            unpaced: false,
            unpaced_next_due: None,
            last_hint: None,
            uses_commit_seq: false,
            pending_draws: BTreeMap::new(),
            untagged_draws: VecDeque::new(),
            throttle_stride: 1,
            ticks_until_draw: 0,
            on_time_streak: 0,
        }
    }
}

/// Unified, deterministic frame clock and animation scheduler.
#[derive(Clone, Debug)]
pub struct FrameClock {
    config: FrameClockConfig,
    next_id: u64,
    animations: BTreeMap<AnimationId, ActiveAnimation>,
    surfaces: BTreeMap<SurfaceId, SurfaceSchedule>,
    metrics: FrameMetrics,
}

impl Default for FrameClock {
    fn default() -> Self {
        Self::new(FrameClockConfig::default())
    }
}

impl FrameClock {
    /// Creates an empty, idle [`FrameClock`] with `config`.
    pub fn new(mut config: FrameClockConfig) -> Self {
        if config.default_interval_ns == 0 {
            config.default_interval_ns = DEFAULT_FRAME_INTERVAL_NS;
        }
        if config.max_throttle_stride == 0 {
            config.max_throttle_stride = 1;
        }
        if config.recovery_frames == 0 {
            config.recovery_frames = 1;
        }
        Self {
            config,
            next_id: 1,
            animations: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            metrics: FrameMetrics::default(),
        }
    }

    /// Returns the active configuration.
    pub const fn config(&self) -> FrameClockConfig {
        self.config
    }

    /// Returns accumulated scheduling and throttling metrics.
    pub const fn metrics(&self) -> FrameMetrics {
        self.metrics
    }

    /// Returns `true` when no animations are active on any surface.
    pub fn is_idle(&self) -> bool {
        self.animations.is_empty()
    }

    /// Returns the total number of active animations across all surfaces.
    pub fn active_count(&self) -> usize {
        self.animations.len()
    }

    /// Returns `true` when at least one animation is active on `surface`.
    pub fn has_active_on(&self, surface: SurfaceId) -> bool {
        self.animations
            .values()
            .any(|entry| entry.surface == surface)
    }

    /// Returns the current throttle stride for `surface` (`1` means unthrottled).
    pub fn throttle_stride(&self, surface: SurfaceId) -> u32 {
        self.surfaces
            .get(&surface)
            .map_or(1, |sched| sched.throttle_stride)
    }

    /// Returns `true` if `surface` fell back to unpaced virtual-clock scheduling
    /// (for example on a v1 server where `request_frame` returns `Unsupported`).
    pub fn is_unpaced(&self, surface: SurfaceId) -> bool {
        self.surfaces.get(&surface).is_some_and(|s| s.unpaced)
    }

    /// Marks `surface` as unpaced so it advances via injected virtual-clock
    /// deadlines rather than `Presenter::request_frame`.
    ///
    /// If a paced request was speculatively counted via [`Self::begin_frame_request`]
    /// immediately before `Presenter::request_frame` returned `Unsupported`, that
    /// speculative increment is rolled back so `frame_requests_sent` counts only
    /// accepted platform requests.
    pub fn mark_unpaced(&mut self, surface: SurfaceId, now: MonoTime) {
        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        if sched.frame_requested {
            self.metrics.frame_requests_sent = self.metrics.frame_requests_sent.saturating_sub(1);
            sched.frame_requested = false;
        }
        sched.unpaced = true;
        if sched.unpaced_next_due.is_none() {
            sched.unpaced_next_due =
                Some(now.saturating_add_nanos(self.config.default_interval_ns));
        }
    }

    /// Returns unpaced surfaces whose synthetic tick deadline is due at or before `now`.
    pub fn due_unpaced_surfaces(&self, now: MonoTime) -> Vec<SurfaceId> {
        let mut out = Vec::new();
        for (&surface, sched) in &self.surfaces {
            if sched.unpaced
                && self.has_active_on(surface)
                && sched.unpaced_next_due.is_some_and(|due| due <= now)
            {
                out.push(surface);
            }
        }
        out
    }

    /// Synthesizes a frame hint for an unpaced surface at `now` and schedules
    /// its next virtual-clock deadline while animations remain active.
    pub fn synthesize_unpaced_tick(&mut self, surface: SurfaceId, now: MonoTime) -> FrameDecision {
        let interval_ns = self.config.default_interval_ns;
        let hint = FrameHint {
            target_time: now,
            interval_ns,
        };
        let decision = self.on_frame_hint(surface, hint);
        let still_active = self.has_active_on(surface);
        if let Some(sched) = self.surfaces.get_mut(&surface) {
            sched.unpaced_next_due = if still_active {
                Some(now.saturating_add_nanos(interval_ns))
            } else {
                None
            };
        }
        decision
    }

    /// Returns the next scheduler wakeup deadline, or `None` when completely idle
    /// or when every active surface is frame-paced with a request already in flight.
    pub fn next_deadline(&self) -> Option<MonoTime> {
        if self.animations.is_empty() {
            return None;
        }
        let mut earliest: Option<MonoTime> = None;
        for (&surface, sched) in &self.surfaces {
            if !self.has_active_on(surface) {
                continue;
            }
            if !sched.unpaced && sched.frame_requested {
                // Paced surface with an in-flight `request_frame`: wake on
                // `PlatformEvent::Frame` rather than spinning on a stale deadline.
                continue;
            }
            let candidate = if sched.unpaced {
                sched.unpaced_next_due.unwrap_or_else(|| {
                    self.animations
                        .values()
                        .filter(|a| a.surface == surface)
                        .map(|a| a.spec.start)
                        .min()
                        .unwrap_or(MonoTime::ZERO)
                })
            } else {
                match sched.last_hint {
                    Some(hint) => {
                        let interval = if hint.interval_ns > 0 {
                            hint.interval_ns
                        } else {
                            self.config.default_interval_ns
                        };
                        hint.target_time.saturating_add_nanos(interval)
                    }
                    None => self
                        .animations
                        .values()
                        .filter(|a| a.surface == surface)
                        .map(|a| a.spec.start)
                        .min()
                        .unwrap_or(MonoTime::ZERO),
                }
            };
            earliest = Some(match earliest {
                Some(cur) => cur.min(candidate),
                None => candidate,
            });
        }
        earliest
    }

    /// Registers a new animation on `surface`.
    pub fn start(
        &mut self,
        surface: SurfaceId,
        spec: AnimationSpec,
    ) -> Result<AnimationId, FrameClockError> {
        if self.animations.len() >= MAX_ANIMATIONS {
            return Err(FrameClockError::CapacityExhausted);
        }
        let id = AnimationId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.animations
            .insert(id, ActiveAnimation { surface, spec });
        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        if sched.unpaced && sched.unpaced_next_due.is_none() {
            sched.unpaced_next_due = Some(
                spec.start
                    .saturating_add_nanos(self.config.default_interval_ns),
            );
        }
        Ok(id)
    }

    /// Cancels a previously registered animation, returning `true` if it was active.
    pub fn cancel(&mut self, id: AnimationId) -> bool {
        let removed = self.animations.remove(&id);
        if let Some(entry) = removed
            && !self.has_active_on(entry.surface)
            && let Some(sched) = self.surfaces.get_mut(&entry.surface)
        {
            sched.pending_draws.clear();
            sched.untagged_draws.clear();
        }
        removed.is_some()
    }

    /// Removes all animations and scheduling state belonging to `surface`.
    pub fn remove_surface(&mut self, surface: SurfaceId) {
        self.animations.retain(|_, entry| entry.surface != surface);
        self.surfaces.remove(&surface);
    }

    /// Returns surfaces that currently require a new `Presenter::request_frame` call.
    ///
    /// A surface with multiple active animations appears at most once; surfaces
    /// whose frame request is already in flight or that fell back to unpaced
    /// virtual-clock mode are omitted.
    pub fn surfaces_needing_frame(&self) -> Vec<SurfaceId> {
        let mut out = Vec::new();
        for (&surface, sched) in &self.surfaces {
            if self.has_active_on(surface) && !sched.unpaced && !sched.frame_requested {
                out.push(surface);
            }
        }
        out
    }

    /// Marks that a platform frame request is now in flight for `surface`.
    ///
    /// Returns `true` when the caller should issue `Presenter::request_frame(surface)`,
    /// or `false` if a request was already in flight (coalesced), `surface` is unpaced,
    /// or `surface` is idle.
    pub fn begin_frame_request(&mut self, surface: SurfaceId) -> bool {
        if !self.has_active_on(surface) {
            return false;
        }
        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        if sched.unpaced {
            return false;
        }
        if sched.frame_requested {
            self.metrics.frame_requests_coalesced =
                self.metrics.frame_requests_coalesced.saturating_add(1);
            return false;
        }
        sched.frame_requested = true;
        self.metrics.frame_requests_sent = self.metrics.frame_requests_sent.saturating_add(1);
        true
    }

    /// Clears the in-flight frame-request flag and rolls back the speculative
    /// `frame_requests_sent` increment if `Presenter::request_frame` failed.
    pub fn abort_frame_request(&mut self, surface: SurfaceId) {
        if let Some(sched) = self.surfaces.get_mut(&surface)
            && sched.frame_requested
        {
            sched.frame_requested = false;
            self.metrics.frame_requests_sent = self.metrics.frame_requests_sent.saturating_sub(1);
        }
    }

    /// Associates a presented animated commit `commit_seq` on `surface` with its
    /// scheduled target time and interval so presentation feedback matches by
    /// `commit_seq` rather than drifting on non-animated commits.
    pub fn record_animated_commit(
        &mut self,
        surface: SurfaceId,
        commit_seq: u64,
        target_time: MonoTime,
        interval_ns: u64,
    ) {
        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        sched.uses_commit_seq = true;
        let _ = sched.untagged_draws.pop_front();
        while sched.pending_draws.len() >= MAX_PENDING_DRAWS {
            if let Some(&oldest) = sched.pending_draws.keys().next() {
                sched.pending_draws.remove(&oldest);
            } else {
                break;
            }
        }
        let step_ns = if interval_ns > 0 {
            interval_ns
        } else {
            self.config.default_interval_ns
        };
        sched
            .pending_draws
            .insert(commit_seq, (target_time, step_ns));
    }

    /// Processes an incoming `PlatformEvent::Frame` hint for `surface`.
    pub fn on_frame_hint(&mut self, surface: SurfaceId, hint: FrameHint) -> FrameDecision {
        let interval_ns = if hint.interval_ns > 0 {
            hint.interval_ns
        } else {
            self.config.default_interval_ns
        };
        let active_ids: Vec<(AnimationId, AnimationSpec)> = self
            .animations
            .iter()
            .filter_map(|(&id, entry)| (entry.surface == surface).then_some((id, entry.spec)))
            .collect();

        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        sched.frame_requested = false;
        sched.last_hint = Some(hint);

        if active_ids.is_empty() {
            return FrameDecision::Idle;
        }
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::frame_clock");

        let any_completing = active_ids
            .iter()
            .any(|(_, spec)| spec.completes_at(hint.target_time));

        if sched.ticks_until_draw > 0 && !any_completing {
            sched.ticks_until_draw = sched.ticks_until_draw.saturating_sub(1);
            self.metrics.ticks_skipped = self.metrics.ticks_skipped.saturating_add(1);
            return FrameDecision::Skipped { hint };
        }

        sched.ticks_until_draw = sched.throttle_stride.saturating_sub(1);
        if !sched.uses_commit_seq {
            if sched.untagged_draws.len() >= MAX_PENDING_DRAWS {
                let _ = sched.untagged_draws.pop_front();
            }
            sched
                .untagged_draws
                .push_back((hint.target_time, interval_ns));
        }

        let mut samples = Vec::with_capacity(active_ids.len());
        let mut completed_ids = Vec::new();
        for (id, spec) in active_ids {
            let sample = spec.sample_at(id, hint.target_time);
            if sample.completed {
                completed_ids.push(id);
            }
            samples.push(sample);
        }
        for id in completed_ids {
            self.animations.remove(&id);
        }

        self.metrics.ticks_drawn = self.metrics.ticks_drawn.saturating_add(1);
        FrameDecision::Draw(FrameTick {
            surface,
            hint,
            samples,
        })
    }

    /// Processes an incoming `PlatformEvent::PresentationFeedback` for `surface`,
    /// matching pending animated draws by `commit_seq` (or FIFO for untagged
    /// standalone callers) and updating throttle stride on discards or overruns.
    pub fn on_presentation_feedback(
        &mut self,
        surface: SurfaceId,
        commit_seq: u64,
        outcome: PresentationOutcome,
    ) {
        let still_active = self.has_active_on(surface);
        let sched = self
            .surfaces
            .entry(surface)
            .or_insert_with(SurfaceSchedule::new);
        let matched_draw = if sched.uses_commit_seq {
            sched.pending_draws.remove(&commit_seq)
        } else {
            sched.untagged_draws.pop_front()
        };
        match outcome {
            PresentationOutcome::Discarded => {
                self.metrics.discarded_frames = self.metrics.discarded_frames.saturating_add(1);
                sched.throttle_stride = sched
                    .throttle_stride
                    .saturating_mul(2)
                    .min(self.config.max_throttle_stride)
                    .max(1);
                sched.ticks_until_draw = sched.throttle_stride.saturating_sub(1);
                sched.on_time_streak = 0;
            }
            PresentationOutcome::Presented { time } => {
                self.metrics.presented_frames = self.metrics.presented_frames.saturating_add(1);
                if sched.uses_commit_seq {
                    sched.pending_draws.retain(|&seq, _| seq > commit_seq);
                }
                let Some((target, interval_ns)) = matched_draw else {
                    if !still_active {
                        sched.pending_draws.clear();
                        sched.untagged_draws.clear();
                    }
                    return;
                };
                let budget_limit = target.as_nanos().saturating_add(interval_ns);
                if time.as_nanos() > budget_limit {
                    self.metrics.overrun_frames = self.metrics.overrun_frames.saturating_add(1);
                    sched.throttle_stride = sched
                        .throttle_stride
                        .saturating_mul(2)
                        .min(self.config.max_throttle_stride)
                        .max(1);
                    sched.ticks_until_draw = sched.throttle_stride.saturating_sub(1);
                    sched.on_time_streak = 0;
                } else {
                    sched.on_time_streak = sched.on_time_streak.saturating_add(1);
                    if sched.on_time_streak >= self.config.recovery_frames
                        && sched.throttle_stride > 1
                    {
                        sched.throttle_stride = (sched.throttle_stride / 2).max(1);
                        sched.on_time_streak = 0;
                    }
                }
            }
            _ => {}
        }
        if !still_active && sched.pending_draws.is_empty() {
            sched.untagged_draws.clear();
        }
    }
}
