//! Window and focus policy interface and first fullscreen policy for kosmo.
//!
//! Policy types are decoupled from the scene, focus, and protocol crates so
//! that policies depend only on shared value types from `kosmo-types` and
//! emit pure, synchronous [`PolicyDecision`]s for the server core to validate
//! and apply.

#![forbid(unsafe_code)]

use kosmo_types::{HidUsage, MonoTime};

pub mod fullscreen;

pub use fullscreen::{DEFAULT_STATUS_BAR_HEIGHT, DEFAULT_TRUSTED_BAR_HEIGHT, FullscreenPolicy};

/// Policy-local session identifier decoupled from core keys and wire IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicySessionId(pub u64);

/// Policy-local view identifier decoupled from core keys and wire IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyViewId(pub u64);

/// Policy-local output identifier decoupled from core keys and device IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyOutputId(pub u32);

/// Rectangle in whole output pixels with top-left origin `(x, y)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PolicyRect {
    /// Column of the leftmost pixels.
    pub x: u32,
    /// Row of the top pixels.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl PolicyRect {
    /// Creates a rectangle with origin `(x, y)` and dimensions `width x height`.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Stacking layer target for a policy placement decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PolicyLayer {
    /// Lowest layer beneath applications.
    Background,
    /// Layer for application views.
    Application,
    /// Layer for shell surfaces such as the status bar.
    Shell,
    /// Layer above the shell.
    Overlay,
    /// Highest layer reserved for server-owned content.
    Trusted,
}

/// Role of a newly created view reported to a [`WindowPolicy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PolicyRole {
    /// Ordinary application view.
    Application,
    /// Privileged shell surface.
    Shell,
}

/// Classification of a non-stop reserved global key forwarded to a [`WindowPolicy`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolicyGlobalKey {
    /// Reserved view-switching key.
    Switch,
    /// Other reserved system key.
    System,
}

/// Fact delivered from the server outer layer to a [`WindowPolicy`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyEvent {
    /// An output became active or changed its logical dimensions.
    OutputConfigured {
        /// Output identifier.
        output: PolicyOutputId,
        /// Logical width in pixels.
        width: u32,
        /// Logical height in pixels.
        height: u32,
    },
    /// A new view was registered by `session`.
    ViewCreated {
        /// Owning session.
        session: PolicySessionId,
        /// Newly created view.
        view: PolicyViewId,
        /// Role of the created view.
        role: PolicyRole,
    },
    /// A view was destroyed.
    ViewDestroyed {
        /// Owning session.
        session: PolicySessionId,
        /// Destroyed view.
        view: PolicyViewId,
    },
    /// A session closed and all of its views were removed.
    SessionClosed {
        /// Closed session.
        session: PolicySessionId,
    },
    /// The previous keyboard focus holder disappeared; policy may pick a fallback.
    FocusHolderLost {
        /// View that held focus before disappearance.
        previous: PolicyViewId,
    },
    /// A non-stop reserved global key event was observed.
    GlobalKey {
        /// Physical HID usage.
        usage: HidUsage,
        /// Reserved key classification.
        kind: PolicyGlobalKey,
        /// Timestamp from the monotonic server clock domain.
        time: MonoTime,
    },
    /// Privileged shell requested activating and focusing `view`.
    ShellActivateView {
        /// Target view identifier.
        view: PolicyViewId,
    },
}

/// Decision returned by [`WindowPolicy::handle`] for the trusted core to validate and apply.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyDecision {
    /// Place `view` in `layer` of `output` at `rect`.
    Place {
        /// View to place.
        view: PolicyViewId,
        /// Target output.
        output: PolicyOutputId,
        /// Target layer.
        layer: PolicyLayer,
        /// Target rectangle in output coordinates.
        rect: PolicyRect,
    },
    /// Move keyboard focus to `view`, or clear focus when `None`.
    SetFocus {
        /// New focus target.
        view: Option<PolicyViewId>,
    },
    /// Set the foreground session targeted by short stop-key presses.
    SetForeground {
        /// New foreground session.
        session: Option<PolicySessionId>,
    },
    /// Raise `view` to the top of its layer's stacking order.
    Raise {
        /// View to raise.
        view: PolicyViewId,
    },
}

/// Synchronous, bounded window and focus policy interface.
pub trait WindowPolicy {
    /// Processes `event` and appends zero or more [`PolicyDecision`]s to `out`.
    fn handle(&mut self, event: PolicyEvent, out: &mut Vec<PolicyDecision>);
}

/// Stand-in no-op policy emitting no placements, focus changes, or foreground changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoopPolicy;

impl WindowPolicy for NoopPolicy {
    fn handle(&mut self, _event: PolicyEvent, _out: &mut Vec<PolicyDecision>) {}
}
