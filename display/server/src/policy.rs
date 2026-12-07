//! Temporary window policy interface (ADR-0051 Decision 26.8).
//!
//! These policy-local identifiers, events, decisions, and [`WindowPolicy`]
//! trait live in `kosmo-server` until `kosmo-wm` is created in `F09/T00`, at
//! which point they move down to `D2` without changing the server core.

use kosmo_focus::ReservedKind;
use kosmo_proto::SessionRole;
use kosmo_scene::{Layer, Rect};
use kosmo_types::{HidUsage, MonoTime};

/// Policy-local session identifier decoupled from core keys and wire IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicySessionId(pub u64);

/// Policy-local view identifier decoupled from core keys and wire IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyViewId(pub u64);

/// Policy-local output identifier decoupled from core keys and device IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyOutputId(pub u32);

/// Fact delivered from the server outer layer to the [`WindowPolicy`].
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
        /// Role of the created view (`SessionRole::APPLICATION` for `AppView`,
        /// `SessionRole::SHELL` for `ShellSurface`).
        role: SessionRole,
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
    /// A non-stop reserved system key event was observed.
    GlobalKey {
        /// Physical HID usage.
        usage: HidUsage,
        /// Reserved key classification.
        kind: ReservedKind,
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
        layer: Layer,
        /// Target rectangle in output coordinates.
        rect: Rect,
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
