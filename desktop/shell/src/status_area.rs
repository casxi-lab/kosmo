//! Deterministic status-area view model and mock data source interface.
//!
//! Tracks three status-area entries — clock display, running jobs status, and
//! power placeholder — driven exclusively by injected deterministic updates
//! with zero wall-clock reads and zero background threads.

use std::collections::VecDeque;
use std::fmt;

/// Maximum number of status-area updates drained in a single
/// [`crate::ShellState::poll_status_source`] call.
pub const MAX_STATUS_UPDATES_PER_POLL: usize = 64;

/// Validation error returned when a status-area update carries out-of-range fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusAreaError {
    /// Clock hour (`>= 24`) or minute (`>= 60`) is outside the valid 24-hour range.
    InvalidClock {
        /// Rejected hour value.
        hour: u8,
        /// Rejected minute value.
        minute: u8,
    },
    /// Power percentage exceeded `100`.
    InvalidPowerPercent {
        /// Rejected percentage value.
        percent: u8,
    },
}

impl fmt::Display for StatusAreaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidClock { hour, minute } => {
                write!(f, "invalid clock time {hour:02}:{minute:02}")
            }
            Self::InvalidPowerPercent { percent } => {
                write!(f, "invalid power percent {percent} (must be <= 100)")
            }
        }
    }
}

impl std::error::Error for StatusAreaError {}

/// Clock entry rendered in the status area from an injected data source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClockDisplay {
    /// No clock reading has been provided yet (`--:--`).
    #[default]
    Unset,
    /// Validated 24-hour clock reading (`HH:MM`).
    Time {
        /// Hour of day (`0..24`).
        hour: u8,
        /// Minute of hour (`0..60`).
        minute: u8,
    },
}

impl ClockDisplay {
    /// Constructs a validated 24-hour clock reading.
    pub fn from_hm(hour: u8, minute: u8) -> Result<Self, StatusAreaError> {
        let reading = Self::Time { hour, minute };
        reading.validate()?;
        Ok(reading)
    }

    /// Validates that `self` holds either [`Self::Unset`] or a legal `HH:MM` value.
    pub fn validate(self) -> Result<(), StatusAreaError> {
        match self {
            Self::Unset => Ok(()),
            Self::Time { hour, minute } if hour < 24 && minute < 60 => Ok(()),
            Self::Time { hour, minute } => Err(StatusAreaError::InvalidClock { hour, minute }),
        }
    }

    /// Formats the clock entry deterministically as `"--:--"` or `"HH:MM"`.
    pub fn format(self) -> String {
        match self {
            Self::Unset => "--:--".to_owned(),
            Self::Time { hour, minute } => format!("{hour:02}:{minute:02}"),
        }
    }
}

/// Running-jobs entry rendered in the status area from an injected data source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JobsStatus {
    /// Count of running jobs reported by the data source (`0` means idle).
    pub running: u32,
}

impl JobsStatus {
    /// Creates a jobs status entry with `running` active jobs.
    pub const fn new(running: u32) -> Self {
        Self { running }
    }

    /// Returns `true` when zero jobs are currently running.
    pub const fn is_idle(self) -> bool {
        self.running == 0
    }

    /// Formats the jobs entry deterministically as `"idle"` or `"running(<n>)"`.
    pub fn format(self) -> String {
        if self.running == 0 {
            "idle".to_owned()
        } else {
            format!("running({})", self.running)
        }
    }
}

/// Power placeholder entry rendered in the status area from an injected data source.
///
/// Displays only the source-provided percentage and charging flag without
/// estimating remaining runtime.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PowerPlaceholder {
    /// No power reading has been provided yet (`--`).
    #[default]
    Unset,
    /// Validated battery percentage (`0..=100`) and charging indicator.
    Reading {
        /// Battery charge percentage (`0..=100`).
        percent: u8,
        /// Whether external power is currently charging the battery.
        charging: bool,
    },
}

impl PowerPlaceholder {
    /// Constructs a validated power placeholder reading.
    pub fn from_reading(percent: u8, charging: bool) -> Result<Self, StatusAreaError> {
        let reading = Self::Reading { percent, charging };
        reading.validate()?;
        Ok(reading)
    }

    /// Validates that `self` holds either [`Self::Unset`] or `percent <= 100`.
    pub fn validate(self) -> Result<(), StatusAreaError> {
        match self {
            Self::Unset => Ok(()),
            Self::Reading { percent, .. } if percent <= 100 => Ok(()),
            Self::Reading { percent, .. } => Err(StatusAreaError::InvalidPowerPercent { percent }),
        }
    }

    /// Formats the power entry deterministically as `"--"`, `"<N>%"`, or `"<N>%+"`.
    pub fn format(self) -> String {
        match self {
            Self::Unset => "--".to_owned(),
            Self::Reading {
                percent,
                charging: false,
            } => format!("{percent}%"),
            Self::Reading {
                percent,
                charging: true,
            } => format!("{percent}%+"),
        }
    }
}

/// Single status-area update emitted by a [`StatusSource`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusAreaUpdate {
    /// Replaces the clock display entry.
    Clock(ClockDisplay),
    /// Replaces the running-jobs entry.
    Jobs(JobsStatus),
    /// Replaces the power placeholder entry.
    Power(PowerPlaceholder),
}

/// Deterministic view model of the shell status area.
///
/// Starts inactive (`is_active() == false`) so cold-start output without any
/// status-area updates remains compact and backward-compatible; becomes active
/// on the first valid update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StatusAreaState {
    active: bool,
    clock: ClockDisplay,
    jobs: JobsStatus,
    power: PowerPlaceholder,
}

impl StatusAreaState {
    /// Creates an inactive status-area state with all entries unset/idle.
    pub const fn new() -> Self {
        Self {
            active: false,
            clock: ClockDisplay::Unset,
            jobs: JobsStatus::new(0),
            power: PowerPlaceholder::Unset,
        }
    }

    /// Returns `true` once at least one valid status-area update has been applied.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Current clock entry.
    pub const fn clock(&self) -> ClockDisplay {
        self.clock
    }

    /// Current running-jobs entry.
    pub const fn jobs(&self) -> JobsStatus {
        self.jobs
    }

    /// Current power placeholder entry.
    pub const fn power(&self) -> PowerPlaceholder {
        self.power
    }

    /// Validates and applies one [`StatusAreaUpdate`].
    ///
    /// Invalid updates return [`StatusAreaError`] without mutating any field or
    /// changing [`Self::is_active`]. Valid updates mark the status area active
    /// and return `Ok(true)` when observable state changed.
    pub fn apply_update(&mut self, update: StatusAreaUpdate) -> Result<bool, StatusAreaError> {
        match update {
            StatusAreaUpdate::Clock(clock) => {
                clock.validate()?;
                let changed = !self.active || self.clock != clock;
                self.active = true;
                self.clock = clock;
                Ok(changed)
            }
            StatusAreaUpdate::Jobs(jobs) => {
                let changed = !self.active || self.jobs != jobs;
                self.active = true;
                self.jobs = jobs;
                Ok(changed)
            }
            StatusAreaUpdate::Power(power) => {
                power.validate()?;
                let changed = !self.active || self.power != power;
                self.active = true;
                self.power = power;
                Ok(changed)
            }
        }
    }

    /// Compact single-line status-bar summary of the three status-area entries.
    pub fn status_segment(&self) -> String {
        format!(
            "{} jobs={} pwr={}",
            self.clock.format(),
            self.jobs.format(),
            self.power.format()
        )
    }

    /// Canonical single-line record entry emitted by [`crate::ShellState::record`].
    pub fn record_line(&self) -> String {
        format!(
            "status_area clock={} jobs={} power={}",
            self.clock.format(),
            self.jobs.format(),
            self.power.format()
        )
    }
}

/// Deterministic pull-based data source supplying status-area updates.
///
/// Implementations should ordinarily be finite/consuming per poll cycle;
/// [`crate::ShellState::poll_status_source`] bounds each drain to at most
/// [`MAX_STATUS_UPDATES_PER_POLL`] updates so non-terminating sources cannot
/// loop forever.
pub trait StatusSource {
    /// Pops the next queued status-area update, if any.
    fn next_update(&mut self) -> Option<StatusAreaUpdate>;
}

/// In-memory FIFO mock [`StatusSource`] backed by a [`VecDeque`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MockStatusSource {
    updates: VecDeque<StatusAreaUpdate>,
}

impl MockStatusSource {
    /// Creates an empty mock status source.
    pub const fn new() -> Self {
        Self {
            updates: VecDeque::new(),
        }
    }

    /// Builds a mock status source preloaded with `updates` in FIFO order.
    pub fn from_updates(updates: impl IntoIterator<Item = StatusAreaUpdate>) -> Self {
        Self {
            updates: updates.into_iter().collect(),
        }
    }

    /// Enqueues a single status-area update at the back of the FIFO queue.
    pub fn push(&mut self, update: StatusAreaUpdate) {
        self.updates.push_back(update);
    }

    /// Enqueues a clock update.
    pub fn push_clock(&mut self, clock: ClockDisplay) {
        self.push(StatusAreaUpdate::Clock(clock));
    }

    /// Enqueues a running-jobs update.
    pub fn push_jobs(&mut self, running: u32) {
        self.push(StatusAreaUpdate::Jobs(JobsStatus::new(running)));
    }

    /// Enqueues a power placeholder update.
    pub fn push_power(&mut self, power: PowerPlaceholder) {
        self.push(StatusAreaUpdate::Power(power));
    }

    /// Number of queued updates remaining.
    pub fn len(&self) -> usize {
        self.updates.len()
    }

    /// Returns `true` when no queued updates remain.
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty()
    }
}

impl StatusSource for MockStatusSource {
    fn next_update(&mut self) -> Option<StatusAreaUpdate> {
        self.updates.pop_front()
    }
}
