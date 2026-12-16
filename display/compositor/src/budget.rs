//! Per-output frame budget, slicing and drop-frame state machine.

use kosmo_scene::Placed;
use kosmo_types::{Damage, MonoTime};

use crate::buffer::{FrameBuffer, PrivateCopies, validate_damage};
use crate::compose::{ComposeError, ComposeOptions, compose_resolved_pixel, resolve_scene};

/// Maximum number of pixels processed in a single priority-3 copy or
/// compositing slice.
pub const SLICE_PX: u32 = 16_384;

/// Maximum number of priority-2 request frames served per session per event
/// loop round.
pub const REQ_PER_ROUND: usize = 8;

/// Default output frame budget period in nanoseconds (`60,000` mHz refresh
/// rate, `10^12 / 60_000` rounded to whole nanoseconds).
pub const DEFAULT_FRAME_PERIOD_NS: u64 = 16_666_667;

/// Errors returned by [`OutputFrameState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BudgetError {
    /// The frame period must be strictly positive.
    ZeroPeriod,
    /// The output framebuffer must use [`kosmo_types::PixelFormat::Rgba8Premul`].
    UnsupportedFormat,
    /// The supplied damage or target framebuffer dimensions do not match this
    /// output.
    DimensionMismatch,
}

/// Outcome of advancing [`OutputFrameState::step_slice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Damage is an inline fixed-size Copy type and keeping SliceOutcome Copy avoids heap allocation per slice"
)]
pub enum SliceOutcome {
    /// No frame is currently in flight.
    Idle,
    /// The in-flight frame progressed by `pixels_composed` pixels and has more
    /// pixels remaining.
    InProgress {
        /// Number of pixels composed in this slice.
        pixels_composed: u32,
    },
    /// The final slice completed, transitioning the frame into a single
    /// pending device commit.
    Committed {
        /// Update regions to hand to the display device commit.
        damage: Damage,
        /// Number of pixels composed in this final slice.
        pixels_composed: u32,
        /// Deadlines missed while finishing this frame.
        missed_deadlines: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InFlightFrame {
    latched_at: MonoTime,
    deadline: MonoTime,
    next_deadline: MonoTime,
    damage: Damage,
    rect_idx: usize,
    y_off: u32,
    x_off: u32,
    missed_deadlines: u64,
}

/// Per-output frame budget, slice cursor and drop-frame state machine.
///
/// Enforces the four display-server frame rules without reading a wall clock:
///
/// 1. **One frame at a time:** at most one frame in progress and at most one
///    pending device commit per output.
/// 2. **Latch:** when pending damage exists, no frame is in progress and no
///    device commit is pending, [`latch`](Self::latch) starts a frame with
///    deadline `latched_at + period_ns` and clears pending damage for the next
///    frame.
/// 3. **Finish, then commit:** an in-flight frame past its deadline is never
///    aborted; [`step_slice`](Self::step_slice) advances up to [`SLICE_PX`]
///    pixels per call until the frame finishes and submits one device commit,
///    counting each missed deadline in [`dropped_frames`](Self::dropped_frames).
/// 4. **No queue, only the newest:** damage arriving while a frame is in
///    progress or a device commit is pending merges into pending damage for the
///    next latch rather than building a multi-frame queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFrameState {
    desc: kosmo_types::BufferDesc,
    period_ns: u64,
    pending_damage: Damage,
    in_flight: Option<InFlightFrame>,
    device_commit_pending: bool,
    submitted_frames: u64,
    dropped_frames: u64,
}

impl OutputFrameState {
    /// Creates frame state for an output described by `desc` with the default
    /// [`DEFAULT_FRAME_PERIOD_NS`] budget.
    pub fn with_default_period(desc: kosmo_types::BufferDesc) -> Result<Self, BudgetError> {
        Self::new(desc, DEFAULT_FRAME_PERIOD_NS)
    }

    /// Creates frame state for an output described by `desc` and refresh
    /// interval `period_ns` nanoseconds.
    pub fn new(desc: kosmo_types::BufferDesc, period_ns: u64) -> Result<Self, BudgetError> {
        if period_ns == 0 {
            return Err(BudgetError::ZeroPeriod);
        }
        if desc.format() != kosmo_types::PixelFormat::Rgba8Premul {
            return Err(BudgetError::UnsupportedFormat);
        }
        Ok(Self {
            desc,
            period_ns,
            pending_damage: Damage::new(desc),
            in_flight: None,
            device_commit_pending: false,
            submitted_frames: 0,
            dropped_frames: 0,
        })
    }

    /// Returns the configured frame period in nanoseconds.
    pub const fn period_ns(&self) -> u64 {
        self.period_ns
    }

    /// Returns `true` if pending damage is waiting for the next latch.
    pub const fn has_pending_damage(&self) -> bool {
        !self.pending_damage.is_empty()
    }

    /// Returns `true` if a frame is currently in progress.
    pub const fn has_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Returns `true` if a completed frame is awaiting device commit completion.
    pub const fn is_device_commit_pending(&self) -> bool {
        self.device_commit_pending
    }

    /// Returns the deadline of the in-flight frame, if any.
    pub fn in_flight_deadline(&self) -> Option<MonoTime> {
        self.in_flight.map(|frame| frame.deadline)
    }

    /// Returns the latch time of the in-flight frame, if any.
    pub fn in_flight_latched_at(&self) -> Option<MonoTime> {
        self.in_flight.map(|frame| frame.latched_at)
    }

    /// Returns total device commits submitted by this output.
    pub const fn submitted_frames(&self) -> u64 {
        self.submitted_frames
    }

    /// Returns total missed deadlines counted as dropped frames.
    pub const fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    /// Accumulates `damage` into pending damage for the next latch (Rule 4:
    /// never queued behind or merged into an in-flight frame).
    pub fn queue_damage(&mut self, damage: &Damage) -> Result<(), BudgetError> {
        validate_damage(self.desc, damage).map_err(|_| BudgetError::DimensionMismatch)?;
        for &rect in damage.rects() {
            self.pending_damage
                .add(rect.x(), rect.y(), rect.width(), rect.height());
        }
        Ok(())
    }

    /// Latches pending damage into an in-flight frame at `now` if pending
    /// damage is non-empty, no frame is in progress and no device commit is
    /// pending (Rules 1 and 2).
    pub fn latch(&mut self, now: MonoTime) -> bool {
        if self.pending_damage.is_empty() || self.in_flight.is_some() || self.device_commit_pending
        {
            return false;
        }
        let damage = self.pending_damage;
        self.pending_damage = Damage::new(self.desc);
        let deadline = now.saturating_add_nanos(self.period_ns);
        self.in_flight = Some(InFlightFrame {
            latched_at: now,
            deadline,
            next_deadline: deadline,
            damage,
            rect_idx: 0,
            y_off: 0,
            x_off: 0,
            missed_deadlines: 0,
        });
        true
    }

    /// Advances the in-flight frame by at most [`SLICE_PX`] pixels at caller
    /// time `now`, composing directly into `target` (Rule 3) with default
    /// [`ComposeOptions`].
    pub fn step_slice(
        &mut self,
        now: MonoTime,
        scene: &[Placed],
        copies: &PrivateCopies,
        bg: [u8; 4],
        target: &mut FrameBuffer,
    ) -> Result<SliceOutcome, ComposeError> {
        self.step_slice_with_options(now, scene, copies, bg, ComposeOptions::default(), target)
    }

    /// Advances the in-flight frame by at most [`SLICE_PX`] pixels at caller
    /// time `now`, composing directly into `target` with explicit
    /// [`ComposeOptions`].
    pub fn step_slice_with_options(
        &mut self,
        now: MonoTime,
        scene: &[Placed],
        copies: &PrivateCopies,
        bg: [u8; 4],
        options: ComposeOptions,
        target: &mut FrameBuffer,
    ) -> Result<SliceOutcome, ComposeError> {
        #[cfg(feature = "call-probes")]
        crate::probe!("kosmo-compositor::step_slice");
        if target.desc() != self.desc {
            return Err(ComposeError::OutputSizeMismatch);
        }
        let Some(mut frame) = self.in_flight else {
            return Ok(SliceOutcome::Idle);
        };

        if now > frame.next_deadline {
            let delta = now.as_nanos() - frame.next_deadline.as_nanos();
            let missed = (delta - 1) / self.period_ns + 1;
            frame.missed_deadlines = frame.missed_deadlines.saturating_add(missed);
            self.dropped_frames = self.dropped_frames.saturating_add(missed);
            let advance = u128::from(missed).saturating_mul(u128::from(self.period_ns));
            let next = u128::from(frame.next_deadline.as_nanos()).saturating_add(advance);
            frame.next_deadline = MonoTime::from_nanos(u64::try_from(next).unwrap_or(u64::MAX));
        }

        let resolved = resolve_scene(scene, copies, options);
        let rects = frame.damage.rects();
        let mut budget = SLICE_PX;
        let mut pixels_composed = 0_u32;

        while budget > 0 && frame.rect_idx < rects.len() {
            let Some(&rect) = rects.get(frame.rect_idx) else {
                break;
            };
            let y = rect.y().saturating_add(frame.y_off);
            let row_rem = rect.width().saturating_sub(frame.x_off);
            let take = budget.min(row_rem);
            let start_x = rect.x().saturating_add(frame.x_off);
            for dx in 0..take {
                let x = start_x.saturating_add(dx);
                let pixel = compose_resolved_pixel(x, y, &resolved, bg);
                target.set_pixel(x, y, pixel);
            }
            budget = budget.saturating_sub(take);
            pixels_composed = pixels_composed.saturating_add(take);
            frame.x_off = frame.x_off.saturating_add(take);
            if frame.x_off >= rect.width() {
                frame.x_off = 0;
                frame.y_off = frame.y_off.saturating_add(1);
                if frame.y_off >= rect.height() {
                    frame.y_off = 0;
                    frame.rect_idx = frame.rect_idx.saturating_add(1);
                }
            }
        }

        if frame.rect_idx >= rects.len() {
            self.in_flight = None;
            self.device_commit_pending = true;
            self.submitted_frames = self.submitted_frames.saturating_add(1);
            Ok(SliceOutcome::Committed {
                damage: frame.damage,
                pixels_composed,
                missed_deadlines: frame.missed_deadlines,
            })
        } else {
            self.in_flight = Some(frame);
            Ok(SliceOutcome::InProgress { pixels_composed })
        }
    }

    /// Marks the pending device commit as completed, allowing the next frame
    /// to latch.
    pub fn complete_device_commit(&mut self) -> bool {
        if !self.device_commit_pending {
            return false;
        }
        self.device_commit_pending = false;
        true
    }
}
