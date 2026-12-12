//! State machine, configuration limits, inputs and rejections of the trusted
//! indicator pure core.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::keys::{AppId, OutputKey};
use crate::plan::{IndicatorDrawPlan, OutputDrawPlan, build_output_plan, build_plan};
use crate::rect::{MIN_RESERVED_HEIGHT, MIN_RESERVED_WIDTH, ReservedRect};

/// Default maximum number of configured logical outputs.
pub const DEFAULT_MAX_OUTPUTS: usize = 4;

/// Default maximum length in bytes of a restricted-mode policy summary short
/// code.
pub const DEFAULT_MAX_SHORT_CODE_LEN: usize = 8;

/// Hard upper bound on `Limits::max_short_code_len` so restricted-mode glyph
/// sequences remain strictly within [`MIN_RESERVED_WIDTH`].
pub const MAX_SHORT_CODE_LEN_CAP: usize = 16;

/// Why [`Indicator::new`] rejected a [`Limits`] configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigError {
    /// `Limits::outputs` was zero.
    ZeroOutputsLimit,
    /// `Limits::max_short_code_len` was zero.
    ZeroShortCodeLimit,
    /// `Limits::max_short_code_len` exceeded [`MAX_SHORT_CODE_LEN_CAP`].
    ShortCodeLimitTooLarge,
}

/// Capacity bounds of an [`Indicator`] instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Limits {
    /// Maximum number of configured logical outputs (`>= 1`).
    pub outputs: usize,
    /// Maximum byte length of a restricted-mode policy short code
    /// (`1..=MAX_SHORT_CODE_LEN_CAP`).
    pub max_short_code_len: usize,
}

impl Limits {
    /// Default bounds (`4` outputs, `8`-byte short code).
    pub const DEFAULT: Limits = Limits {
        outputs: DEFAULT_MAX_OUTPUTS,
        max_short_code_len: DEFAULT_MAX_SHORT_CODE_LEN,
    };

    /// Validates that every bound is positive and within hard limits.
    pub const fn validate(self) -> Result<(), ConfigError> {
        if self.outputs == 0 {
            return Err(ConfigError::ZeroOutputsLimit);
        }
        if self.max_short_code_len == 0 {
            return Err(ConfigError::ZeroShortCodeLimit);
        }
        if self.max_short_code_len > MAX_SHORT_CODE_LEN_CAP {
            return Err(ConfigError::ShortCodeLimitTooLarge);
        }
        Ok(())
    }
}

/// Why a candidate restricted-mode short code was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShortCodeError {
    /// The byte slice was empty.
    Empty,
    /// The byte slice exceeded the configured maximum length.
    TooLong,
    /// A byte fell outside ASCII `'0'..='9'` and uppercase `'A'..='F'`.
    InvalidCharacter,
}

/// A validated restricted-mode policy summary short code containing only ASCII
/// digits (`0`–`9`) and uppercase hexadecimal characters (`A`–`F`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShortCode {
    bytes: [u8; MAX_SHORT_CODE_LEN_CAP],
    len: u8,
}

impl ShortCode {
    /// Validates `raw` against `max_len` (capped at [`MAX_SHORT_CODE_LEN_CAP`])
    /// and returns a [`ShortCode`].
    pub fn from_bytes(raw: &[u8], max_len: usize) -> Result<ShortCode, ShortCodeError> {
        if raw.is_empty() {
            return Err(ShortCodeError::Empty);
        }
        let effective_max = if max_len < MAX_SHORT_CODE_LEN_CAP {
            max_len
        } else {
            MAX_SHORT_CODE_LEN_CAP
        };
        if raw.len() > effective_max {
            return Err(ShortCodeError::TooLong);
        }
        let mut buf = [0_u8; MAX_SHORT_CODE_LEN_CAP];
        for (index, &byte) in raw.iter().enumerate() {
            if !(byte.is_ascii_digit() || matches!(byte, b'A'..=b'F')) {
                return Err(ShortCodeError::InvalidCharacter);
            }
            if let Some(slot) = buf.get_mut(index) {
                *slot = byte;
            }
        }
        let len = u8::try_from(raw.len()).map_err(|_| ShortCodeError::TooLong)?;
        Ok(ShortCode { bytes: buf, len })
    }

    /// Returns the validated ASCII byte slice.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Returns the number of bytes in the short code.
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Always returns `false` because validated short codes are non-empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Policy state currently held inside [`TrustedState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PolicyState {
    /// Policy state is unavailable or disconnected (fail-closed; never drawn as
    /// normal).
    Unknown,
    /// Policy source reports normal unrestricted operation.
    Normal,
    /// Policy source reports restricted mode with a validated short code and
    /// elapsed duration in seconds.
    Restricted {
        /// Validated ASCII hex policy summary short code.
        short_code: ShortCode,
        /// Elapsed seconds spent in restricted mode.
        elapsed_s: u32,
    },
}

/// Candidate policy update supplied to [`Indicator::step`] for validation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PolicyUpdate {
    /// Transition explicitly to fail-closed `Unknown`.
    Unknown,
    /// Transition to `Normal`.
    Normal,
    /// Transition to `Restricted` after validating `short_code`.
    Restricted {
        /// Candidate ASCII hex short code bytes (validated against `Limits`).
        short_code: Vec<u8>,
        /// Elapsed seconds in restricted mode.
        elapsed_s: u32,
    },
}

/// Health of the graphical shell process observed by the display server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShellHealth {
    /// Shell is responsive; server-drawn degradation controls stay hidden.
    Healthy,
    /// Shell is unresponsive; server renders stop and switch degradation
    /// controls directly inside the reserved area.
    Unresponsive,
}

/// Pure logical snapshot of the trusted indicator state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrustedState {
    /// Current policy state (`Unknown` initially and after disconnect).
    pub policy: PolicyState,
    /// Whether any screen capture is currently active.
    pub capture_active: bool,
    /// Registered application currently in the foreground, if any.
    pub foreground_app: Option<AppId>,
    /// Current health of the graphical shell.
    pub shell_health: ShellHealth,
    /// Whether the server-held verification key is currently pressed.
    pub check_key_held: bool,
}

/// Server-trusted inputs accepted by [`Indicator::step`].
///
/// The verification key (`CheckKeyChanged`) and foreground owner identity
/// (`ForegroundAppChanged`) enter solely from trusted server paths; no
/// client-controlled override or label input exists.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Input {
    /// Policy channel delivered a new policy state.
    PolicyUpdated(PolicyUpdate),
    /// Policy channel disconnected or became unavailable (forces fail-closed
    /// `PolicyState::Unknown`).
    PolicyDisconnected,
    /// Capture authorization core signaled whether any capture is active.
    CaptureActiveChanged(bool),
    /// Server recorded a change in the registered foreground application.
    ForegroundAppChanged(Option<AppId>),
    /// Server liveness monitoring updated graphical shell health.
    ShellHealthChanged(ShellHealth),
    /// Server reserved-key path updated whether the verification key is held.
    CheckKeyChanged(bool),
    /// Server configured or updated the reserved indicator rectangle of an
    /// output.
    OutputReservedConfigured {
        /// Target logical output.
        output: OutputKey,
        /// Reserved area rectangle in output pixel coordinates.
        rect: ReservedRect,
    },
    /// Server removed a logical output and its reserved indicator area.
    OutputRemoved {
        /// Output to remove.
        output: OutputKey,
    },
}

/// Why [`Indicator::step`] rejected an [`Input`], leaving state unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// Restricted-mode short code failed length or charset validation.
    InvalidShortCode(ShortCodeError),
    /// Configured reserved rectangle had zero width or zero height.
    EmptyRect,
    /// Configured reserved rectangle overflowed `u32` exclusive right or bottom
    /// edges.
    RectOverflow,
    /// Configured reserved rectangle was smaller than
    /// `MIN_RESERVED_WIDTH x MIN_RESERVED_HEIGHT`.
    RectTooSmall,
    /// Configuring a new output would exceed `Limits::outputs`.
    OutputsFull,
    /// Attempted to remove an output that is not configured.
    UnknownOutput,
}

/// Result of one [`Indicator::step`] transition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Input was validated and applied; carries the resulting deterministic
    /// [`IndicatorDrawPlan`].
    Accepted(IndicatorDrawPlan),
    /// Input broke a rule; core state is completely unchanged.
    Rejected(Rejection),
}

/// Pure core state machine of the display server's trusted indicator area.
///
/// Keeps only current [`TrustedState`] and per-output reserved rectangles,
/// without pixel buffers, bitmap bytes, or historical event counters so
/// equality and ordering compare exact logical state.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Indicator {
    limits: Limits,
    state: TrustedState,
    outputs: BTreeMap<OutputKey, ReservedRect>,
}

impl Indicator {
    /// Creates a new [`Indicator`] initialized in fail-closed
    /// [`PolicyState::Unknown`] with no active capture, no foreground
    /// application, healthy shell, verification key released, and no outputs.
    pub fn new(limits: Limits) -> Result<Indicator, ConfigError> {
        limits.validate()?;
        Ok(Indicator {
            limits,
            state: TrustedState {
                policy: PolicyState::Unknown,
                capture_active: false,
                foreground_app: None,
                shell_health: ShellHealth::Healthy,
                check_key_held: false,
            },
            outputs: BTreeMap::new(),
        })
    }

    /// Validates and applies one trusted [`Input`], returning either
    /// [`Outcome::Accepted`] with the resulting [`IndicatorDrawPlan`] or
    /// [`Outcome::Rejected`] with state untouched.
    pub fn step(&mut self, input: Input) -> Outcome {
        match input {
            Input::PolicyUpdated(update) => {
                let next_policy = match update {
                    PolicyUpdate::Unknown => PolicyState::Unknown,
                    PolicyUpdate::Normal => PolicyState::Normal,
                    PolicyUpdate::Restricted {
                        short_code,
                        elapsed_s,
                    } => match ShortCode::from_bytes(&short_code, self.limits.max_short_code_len) {
                        Ok(validated) => PolicyState::Restricted {
                            short_code: validated,
                            elapsed_s,
                        },
                        Err(err) => return Outcome::Rejected(Rejection::InvalidShortCode(err)),
                    },
                };
                self.state.policy = next_policy;
                Outcome::Accepted(self.draw_plan())
            }
            Input::PolicyDisconnected => {
                self.state.policy = PolicyState::Unknown;
                Outcome::Accepted(self.draw_plan())
            }
            Input::CaptureActiveChanged(active) => {
                self.state.capture_active = active;
                Outcome::Accepted(self.draw_plan())
            }
            Input::ForegroundAppChanged(app) => {
                self.state.foreground_app = app;
                Outcome::Accepted(self.draw_plan())
            }
            Input::ShellHealthChanged(health) => {
                self.state.shell_health = health;
                Outcome::Accepted(self.draw_plan())
            }
            Input::CheckKeyChanged(held) => {
                self.state.check_key_held = held;
                Outcome::Accepted(self.draw_plan())
            }
            Input::OutputReservedConfigured { output, rect } => {
                if rect.is_empty() {
                    return Outcome::Rejected(Rejection::EmptyRect);
                }
                if !rect.fits_u32_edges() {
                    return Outcome::Rejected(Rejection::RectOverflow);
                }
                if rect.width < MIN_RESERVED_WIDTH || rect.height < MIN_RESERVED_HEIGHT {
                    return Outcome::Rejected(Rejection::RectTooSmall);
                }
                if !self.outputs.contains_key(&output) && self.outputs.len() >= self.limits.outputs
                {
                    return Outcome::Rejected(Rejection::OutputsFull);
                }
                self.outputs.insert(output, rect);
                Outcome::Accepted(self.draw_plan())
            }
            Input::OutputRemoved { output } => {
                if self.outputs.remove(&output).is_none() {
                    return Outcome::Rejected(Rejection::UnknownOutput);
                }
                Outcome::Accepted(self.draw_plan())
            }
        }
    }

    /// Computes the deterministic [`IndicatorDrawPlan`] as a pure function of
    /// current [`TrustedState`] and configured reserved rectangles.
    pub fn draw_plan(&self) -> IndicatorDrawPlan {
        build_plan(self.state, &self.outputs)
    }

    /// Computes the deterministic [`OutputDrawPlan`] for one configured output.
    pub fn draw_plan_for(&self, output: OutputKey) -> Option<OutputDrawPlan> {
        let &reserved = self.outputs.get(&output)?;
        Some(build_output_plan(output, reserved, self.state))
    }

    /// Returns the current logical [`TrustedState`].
    pub const fn trusted_state(&self) -> TrustedState {
        self.state
    }

    /// Returns the configured [`Limits`].
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Returns the reserved rectangle configured for `output`, if any.
    pub fn output_rect(&self, output: OutputKey) -> Option<ReservedRect> {
        self.outputs.get(&output).copied()
    }

    /// Returns the number of configured outputs.
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// Returns the configured outputs map in ascending [`OutputKey`] order.
    pub const fn outputs(&self) -> &BTreeMap<OutputKey, ReservedRect> {
        &self.outputs
    }
}
