//! Window and focus policy interface and fullscreen policy for kosmo.
//!
//! Policy types are decoupled from the scene, focus, and protocol crates so
//! that policies depend only on shared value types from `kosmo-types` and
//! emit pure, synchronous [`PolicyDecision`]s for the server core to validate
//! and apply.

#![forbid(unsafe_code)]

extern crate alloc;

use kosmo_types::{HidUsage, MonoTime};

pub mod fullscreen;
pub mod layout;

pub use fullscreen::{DEFAULT_STATUS_BAR_HEIGHT, DEFAULT_TRUSTED_BAR_HEIGHT, FullscreenPolicy};
pub use layout::{
    MAX_MODAL_DEPTH, MAX_PAGE_SLOTS, MAX_POPUP_DEPTH, PageLayoutSpec, PageSlotId, PageSplit,
    PopupAnchor, clamp_to_bounds, compute_page_slots, place_dialog, place_popup,
};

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

/// Modality scope of a dialog view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogModality {
    /// Non-modal dialog; its parent task remains directly focusable.
    Modeless,
    /// Task-modal dialog; blocks focus return to its parent task while open,
    /// without preventing switching to other top-level tasks.
    TaskModal,
}

/// Target selection for switching focus among document-declared page slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegionTarget {
    /// Advance to the next occupied document-declared slot (wrapping).
    Next,
    /// Move to the previous occupied document-declared slot (wrapping).
    Prev,
    /// Focus a specific document-declared slot if occupied.
    Slot(PageSlotId),
}

/// Semantic navigation action emitted when a Back or Home key is not consumed
/// by dismissing a popup.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavigationAction {
    /// Navigate back one level within the currently focused view.
    NavigateBack {
        /// View currently holding focus when Back was triggered.
        focused: PolicyViewId,
    },
    /// Return to the shell home screen.
    ReturnHome,
}

/// Reason a [`WindowPolicy`] rejected a lifecycle or layout request.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolicyRejectionReason {
    /// View identifier is already registered with another role or instance.
    DuplicateView,
    /// Parent view does not exist, belongs to a different session, or is blocked
    /// by an active task-modal dialog on its owning task.
    InvalidParent,
    /// Popup parent belongs to a background task that does not currently hold focus.
    ParentNotFocused,
    /// Popup nesting depth would exceed [`MAX_POPUP_DEPTH`].
    PopupDepthExceeded,
    /// Popup requested a zero width or height.
    EmptyPopupSize,
    /// Dialog parent is unknown, belongs to another session, or is an overlay,
    /// popup, or shell view.
    InvalidDialogParent,
    /// Task-modal dialog depth for the owning task would exceed [`MAX_MODAL_DEPTH`].
    ModalDepthExceeded,
    /// Document page layout specification has invalid weights, slots, or views.
    InvalidPageLayout,
}

/// Classification of a non-stop reserved global key forwarded to a [`WindowPolicy`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolicyGlobalKey {
    /// Reserved view-switching key.
    Switch,
    /// Other reserved system key.
    System,
    /// Short-press Back key: dismiss topmost popup, else navigate back one level,
    /// else return to home.
    Back,
    /// Long-press Back escape hatch retained by the shell: dismiss open popups
    /// and return directly to home.
    BackLongPress,
    /// Direct return-to-home key: dismiss open popups and return to home.
    Home,
    /// Advance keyboard focus to the next document-declared page region.
    RegionNext,
    /// Move keyboard focus to the previous document-declared page region.
    RegionPrev,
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
    /// A logical output was removed; views on it migrate to the lowest surviving output.
    OutputRemoved {
        /// Removed output identifier.
        output: PolicyOutputId,
    },
    /// Assigns or moves an existing view onto a live logical output.
    ViewOutputChanged {
        /// Live view identifier.
        view: PolicyViewId,
        /// Target live output identifier.
        output: PolicyOutputId,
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
    /// A new transient popup view anchored to `parent` was registered by `session`.
    PopupCreated {
        /// Owning session (must match `parent`'s session).
        session: PolicySessionId,
        /// Newly created popup view.
        view: PolicyViewId,
        /// Live parent view (application, dialog, shell, overlay, or parent popup).
        parent: PolicyViewId,
        /// Parent-relative anchor rectangle and requested dimensions.
        anchor: PopupAnchor,
    },
    /// An existing popup view requested a new anchor and size.
    PopupRepositioned {
        /// Live popup view to reposition.
        view: PolicyViewId,
        /// Updated anchor rectangle and requested dimensions.
        anchor: PopupAnchor,
    },
    /// A new dialog view was registered by `session`.
    DialogCreated {
        /// Owning session.
        session: PolicySessionId,
        /// Newly created dialog view.
        view: PolicyViewId,
        /// Optional parent application or dialog view within `session`.
        parent: Option<PolicyViewId>,
        /// Whether the dialog is modeless or task-modal.
        modality: DialogModality,
        /// Optional requested `(width, height)` in pixels.
        requested_size: Option<(u32, u32)>,
    },
    /// A privileged shell overlay surface was registered on [`PolicyLayer::Overlay`].
    ///
    /// Shell overlays do not reserve status-bar height, do not steal keyboard
    /// focus, and cannot serve as dialog parents.
    ShellOverlayCreated {
        /// Owning shell session.
        session: PolicySessionId,
        /// Newly created shell overlay view.
        view: PolicyViewId,
        /// Optional requested output-space rectangle, clamped below any reserved strip.
        rect: Option<PolicyRect>,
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
    /// Keyboard focus was transferred externally (e.g. shell transfer or outside click),
    /// dismissing any popup that is neither `view` nor an ancestor of `view`.
    FocusTransferred {
        /// New focus target, or `None` when focus was cleared.
        view: Option<PolicyViewId>,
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
    /// Sets or clears (`None`) the document-declared page layout for top-level
    /// application slots inside the application area.
    PageLayoutSet {
        /// Active document page layout, or `None` to fall back to single fullscreen area.
        layout: Option<PageLayoutSpec>,
    },
    /// Switches keyboard focus among views declared in the active [`PageLayoutSpec`].
    SwitchRegion {
        /// Which declared slot to focus.
        target: RegionTarget,
    },
    /// Updates the in-view navigation stack depth reported for a live application
    /// or dialog view, governing whether short-press Back emits
    /// [`NavigationAction::NavigateBack`] (`depth > 0`) or [`NavigationAction::ReturnHome`].
    NavigationDepthSet {
        /// Live application or dialog view.
        view: PolicyViewId,
        /// Remaining inner navigation levels (`0` means at root).
        depth: u32,
    },
    /// Updates the reserved top status-bar height after a shell status-bar
    /// surface is resized, repositioning dependent application-area views.
    ShellStatusBarHeightChanged {
        /// New status-bar height in pixels.
        height: u32,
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
    /// Dismiss a transient popup view (deepest-first when cascading).
    Dismiss {
        /// Popup view to dismiss.
        view: PolicyViewId,
    },
    /// Reject a policy request without mutating existing window state.
    Reject {
        /// Offending view identifier when applicable.
        view: Option<PolicyViewId>,
        /// Typed reason for rejection.
        reason: PolicyRejectionReason,
    },
    /// Emit a semantic Back or Home navigation action.
    Navigate {
        /// Resulting navigation action.
        action: NavigationAction,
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
