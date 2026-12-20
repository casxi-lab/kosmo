//! Deterministic shell view model and application lifecycle state machine.

use std::collections::{BTreeMap, BTreeSet};

use kosmo_client::{
    ClientEvent, OutputTransform, ShellExtensionEvent, ShellStopOutcome, ShellViewRole,
};
use kosmo_sdk::kosmo_types::MonoTime;
use kosmo_sdk::kosmo_ui::{
    Appearance, CYCLE_FONT_TIER, Catalog, CommandId, CommandPaletteModel, CommandState,
    ContrastMode, KeyMapProfile, Locale, MenuItem, MenuModel, MessageId, TOGGLE_HIGH_CONTRAST,
};

/// Shell command: switch application (disabled placeholder when no apps exist).
pub const SWITCH_APP: CommandId = CommandId::new("shell", "SwitchApp", false);
/// Shell command: activate the Calculator application.
pub const SWITCH_APP_CALC: CommandId = CommandId::new("shell", "SwitchAppCalc", false);
/// Shell command: activate the Notes application.
pub const SWITCH_APP_NOTES: CommandId = CommandId::new("shell", "SwitchAppNotes", false);
/// Shell command: request stop for the currently active application.
pub const STOP_ACTIVE_APP: CommandId = CommandId::new("shell", "StopActiveApp", false);
/// Shell command: open the shell About modal dialog.
pub const OPEN_ABOUT_DIALOG: CommandId = CommandId::new("shell", "OpenAboutDialog", false);
/// Shell command: add a secondary logical output via `ShellManager.AddLogicalOutput`.
pub const ADD_LOGICAL_OUTPUT: CommandId = CommandId::new("shell", "AddLogicalOutput", false);
/// Shell command: remove the highest removable logical output via `ShellManager.RemoveLogicalOutput`.
pub const REMOVE_LOGICAL_OUTPUT: CommandId = CommandId::new("shell", "RemoveLogicalOutput", false);

/// Maximum simultaneous logical outputs supported by the display server (`MAX_OUTPUTS`).
pub const MAX_LOGICAL_OUTPUTS: usize = 4;

use crate::notifications::{NoticePushOutcome, NotificationInput, NotificationQueue};
use crate::status_area::{
    MAX_STATUS_UPDATES_PER_POLL, StatusAreaError, StatusAreaState, StatusAreaUpdate, StatusSource,
};

/// Default top status bar height in pixels, matching the single-area
/// fullscreen window policy.
pub const DEFAULT_STATUS_BAR_HEIGHT: u32 = 24;

/// Lifecycle state presented by the shell for each tracked application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppLifecycleState {
    /// Launch has been registered, awaiting the application's first view.
    Starting,
    /// Application view is live and responsive.
    Running,
    /// Application view is live but marked unresponsive.
    Unresponsive,
    /// Application view disappeared or the application exited.
    Exited,
}

impl AppLifecycleState {
    /// Canonical lowercase label used in status text and view model records.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Unresponsive => "unresponsive",
            Self::Exited => "exited",
        }
    }
}

/// Visual presentation category derived from the shell's current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusPresentation {
    /// Cold-start screen with no applications registered yet.
    Empty,
    /// An application launch is in progress.
    Starting,
    /// An application is running normally in the foreground.
    Running,
    /// A tracked application is unresponsive.
    Unresponsive,
    /// Tracked applications have exited and the shell has fallen back.
    Exited,
}

/// Per-output geometry and mode entry tracked by [`ShellState`] from `InterfaceId::Output`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellOutputEntry {
    /// Server-assigned monotonic logical output identifier (`0` is primary).
    pub output_id: u32,
    /// Logical desktop layout x origin.
    pub x: u32,
    /// Logical desktop layout y origin.
    pub y: u32,
    /// Logical width in pixels.
    pub logical_width: u32,
    /// Logical height in pixels.
    pub logical_height: u32,
    /// Clockwise output transform.
    pub transform: OutputTransform,
    /// Rational scale numerator (`>= scale_den`).
    pub scale_num: u32,
    /// Rational scale denominator (`> 0`).
    pub scale_den: u32,
    /// Refresh rate in millihertz.
    pub refresh_millihz: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StagedOutput {
    Upsert(ShellOutputEntry),
    Removed,
}

/// Per-application entry maintained by [`ShellState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// Stable application identifier.
    pub app_id: String,
    /// Server-assigned session identifier once bound or observed.
    pub session_id: Option<u64>,
    /// Server-assigned view identifier while the application's view is live.
    pub view_id: Option<u64>,
    /// Current lifecycle presentation state.
    pub state: AppLifecycleState,
}

/// Computes the clamped status-bar height for an output of `output_height` pixels.
pub const fn clamped_status_bar_height(output_height: u32) -> u32 {
    if output_height <= 1 {
        return output_height;
    }
    let max_bar = output_height - 1;
    if DEFAULT_STATUS_BAR_HEIGHT < max_bar {
        DEFAULT_STATUS_BAR_HEIGHT
    } else {
        max_bar
    }
}

/// Interactive panel mode of the non-trusted shell entry surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShellPanelMode {
    /// Default status-bar mode with no switch/stop entry menu open.
    #[default]
    Idle,
    /// Non-trusted switch/stop entry menu open with an optional target selection.
    EntryMenu {
        /// Currently highlighted application identifier in the entry menu.
        selected_app: Option<String>,
    },
}

/// Local UI action handled by [`ShellState::handle_action`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    /// Opens the non-trusted switch/stop entry menu.
    OpenMenu,
    /// Closes the non-trusted switch/stop entry menu.
    CloseMenu,
    /// Advances the menu target to the next tracked application in lexicographic order.
    SelectNext,
    /// Moves the menu target to the previous tracked application in lexicographic order.
    SelectPrev,
    /// Highlights a specific tracked application in the entry menu.
    SelectApp(String),
    /// Confirms switching focus to the highlighted application and returns to [`ShellPanelMode::Idle`].
    ConfirmSwitch,
    /// Confirms requesting stop for the highlighted application and returns to [`ShellPanelMode::Idle`].
    ConfirmStop,
}

/// Protocol request produced by [`ShellState::handle_action`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellActionOutcome {
    /// Action only updated local shell state or had no actionable target.
    None,
    /// Shell should send `ShellManager.ActivateView` for `view_id`.
    ActivateView {
        /// Target application identifier.
        app_id: String,
        /// Live server view identifier.
        view_id: u64,
    },
    /// Shell should send `ShellManager.RequestStop` for the target application's active `session_id`.
    RequestStop {
        /// Target application identifier.
        app_id: String,
        /// Active non-zero server session identifier of the target application.
        session_id: u64,
    },
}

/// Canonical lowercase label for a reported stop outcome.
pub const fn stop_outcome_label(outcome: ShellStopOutcome) -> &'static str {
    match outcome {
        ShellStopOutcome::Accepted => "accepted",
        ShellStopOutcome::RejectedUnknownPeer => "rejected_unknown_peer",
        ShellStopOutcome::RejectedDenied => "rejected_denied",
        ShellStopOutcome::RejectedFailed => "rejected_failed",
        ShellStopOutcome::QueueFull => "queue_full",
    }
}

/// Deterministic view model of the graphical shell skeleton.
///
/// Tracks output and status-bar dimensions, applications in deterministic
/// `BTreeMap` order, active focus view and generation, non-trusted entry menu
/// state, the most recent stop-request report, the mock-backed status-area
/// view model (`status_area`), and the bounded non-focus-stealing notification
/// queue (`notifications`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellState {
    output_width: u32,
    output_height: u32,
    surface_width: u32,
    surface_height: u32,
    apps: BTreeMap<String, AppEntry>,
    /// Auxiliary application views (e.g. Popups/Dialogs) mapped to their owning `app_id`.
    aux_views: BTreeMap<u64, String>,
    /// Live shell-owned view IDs (status bar and interactive overlays) reported by the server.
    shell_views: BTreeSet<u64>,
    /// Shell's own server session ID learned from shell `ViewAppeared` notifications.
    shell_session: Option<u64>,
    /// Server view ID of the currently focused shell overlay, kept separate from
    /// application focus so `active_view` / `active_session` stay on the opener app.
    overlay_focus: Option<u64>,
    active_view: Option<u64>,
    active_session: Option<u64>,
    focus_gen: u64,
    panel_mode: ShellPanelMode,
    last_stop: Option<(u64, ShellStopOutcome)>,
    status_area: StatusAreaState,
    notifications: NotificationQueue,
    appearance: Appearance,
    locale: Locale,
    outputs: BTreeMap<u32, ShellOutputEntry>,
    staged_outputs: BTreeMap<u32, StagedOutput>,
    primary_seed_pending: bool,
}

impl ShellState {
    /// Creates an empty cold-start shell state for an output of
    /// `output_width x output_height` pixels.
    pub fn new(output_width: u32, output_height: u32) -> Self {
        let mut outputs = BTreeMap::new();
        outputs.insert(
            0,
            ShellOutputEntry {
                output_id: 0,
                x: 0,
                y: 0,
                logical_width: output_width,
                logical_height: output_height,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
                refresh_millihz: 60_000,
            },
        );
        Self {
            output_width,
            output_height,
            surface_width: output_width,
            surface_height: clamped_status_bar_height(output_height),
            apps: BTreeMap::new(),
            aux_views: BTreeMap::new(),
            shell_views: BTreeSet::new(),
            shell_session: None,
            overlay_focus: None,
            active_view: None,
            active_session: None,
            focus_gen: 0,
            panel_mode: ShellPanelMode::Idle,
            last_stop: None,
            status_area: StatusAreaState::new(),
            notifications: NotificationQueue::new(),
            appearance: Appearance::STANDARD,
            locale: Locale::En,
            outputs,
            staged_outputs: BTreeMap::new(),
            primary_seed_pending: false,
        }
    }

    /// Marks the pre-seeded output `0` entry as pending confirmation from a
    /// newly bound `InterfaceId::Output` snapshot.
    ///
    /// When `OutputDone` arrives for `output_id == 0`, the seeded entry is
    /// confirmed; when the first `OutputDone` arrives for `output_id > 0`
    /// (meaning the server's live output snapshot omits output `0`), the
    /// unconfirmed seeded output `0` is removed before committing.
    pub fn mark_output_snapshot_pending(&mut self) {
        self.primary_seed_pending = true;
    }

    /// Live logical outputs tracked from `InterfaceId::Output` events in ascending ID order.
    pub const fn outputs(&self) -> &BTreeMap<u32, ShellOutputEntry> {
        &self.outputs
    }

    /// Number of currently tracked live logical outputs.
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// Default `(x, y, width, height)` geometry for `ShellManager.AddLogicalOutput`:
    /// `x = max(o.x + o.logical_width)`, `y = 0`, and primary output 0 dimensions
    /// (falling back to the lowest live output or advertised `Welcome` dimensions).
    pub fn next_logical_output_geometry(&self) -> (u32, u32, u32, u32) {
        let next_x = self
            .outputs
            .values()
            .map(|o| o.x.saturating_add(o.logical_width))
            .max()
            .unwrap_or(self.output_width);
        let (width, height) = self
            .outputs
            .get(&0)
            .or_else(|| self.outputs.values().next())
            .map_or((self.output_width, self.output_height), |p| {
                (p.logical_width, p.logical_height)
            });
        (next_x, 0, width, height)
    }

    /// Highest removable logical output identifier (`output_id != 0` while more
    /// than one logical output is live), if any.
    pub fn highest_removable_output_id(&self) -> Option<u32> {
        if self.outputs.len() <= 1 {
            return None;
        }
        self.outputs.keys().copied().filter(|&id| id != 0).max()
    }

    /// Applies an `InterfaceId::Output` [`ClientEvent`], staging geometry/mode/removal
    /// updates and committing them atomically into [`Self::outputs`] on `OutputDone`.
    ///
    /// Returns `true` when `OutputDone` mutated [`Self::outputs`].
    pub fn apply_output_event(&mut self, event: &ClientEvent) -> bool {
        match *event {
            ClientEvent::OutputGeometry {
                output_id,
                x,
                y,
                logical_width,
                logical_height,
                transform,
                scale_num,
                scale_den,
                ..
            } => {
                let prev_refresh = match self.staged_outputs.get(&output_id) {
                    Some(StagedOutput::Upsert(e)) => e.refresh_millihz,
                    _ => self
                        .outputs
                        .get(&output_id)
                        .map_or(60_000, |e| e.refresh_millihz),
                };
                self.staged_outputs.insert(
                    output_id,
                    StagedOutput::Upsert(ShellOutputEntry {
                        output_id,
                        x,
                        y,
                        logical_width,
                        logical_height,
                        transform,
                        scale_num,
                        scale_den,
                        refresh_millihz: prev_refresh,
                    }),
                );
                false
            }
            ClientEvent::OutputModeChanged {
                output_id,
                logical_width,
                logical_height,
                refresh_millihz,
                ..
            } => {
                let mut entry = match self.staged_outputs.get(&output_id) {
                    Some(StagedOutput::Upsert(e)) => *e,
                    _ => self
                        .outputs
                        .get(&output_id)
                        .copied()
                        .unwrap_or(ShellOutputEntry {
                            output_id,
                            x: 0,
                            y: 0,
                            logical_width,
                            logical_height,
                            transform: OutputTransform::Normal,
                            scale_num: 1,
                            scale_den: 1,
                            refresh_millihz,
                        }),
                };
                entry.logical_width = logical_width;
                entry.logical_height = logical_height;
                entry.refresh_millihz = refresh_millihz;
                self.staged_outputs
                    .insert(output_id, StagedOutput::Upsert(entry));
                false
            }
            ClientEvent::OutputRemoved { output_id, .. } => {
                if output_id == 0 {
                    self.primary_seed_pending = false;
                }
                self.staged_outputs.insert(output_id, StagedOutput::Removed);
                false
            }
            ClientEvent::OutputDone { output_id, .. } => {
                let Some(staged) = self.staged_outputs.remove(&output_id) else {
                    return false;
                };
                let mut dropped_seed = false;
                if self.primary_seed_pending {
                    if output_id > 0 {
                        dropped_seed = self.outputs.remove(&0).is_some();
                    }
                    self.primary_seed_pending = false;
                }
                let committed = match staged {
                    StagedOutput::Upsert(entry) => {
                        if output_id == 0 && entry.logical_width > 0 && entry.logical_height > 0 {
                            self.output_width = entry.logical_width;
                            self.output_height = entry.logical_height;
                        }
                        self.outputs.insert(output_id, entry) != Some(entry)
                    }
                    StagedOutput::Removed => self.outputs.remove(&output_id).is_some(),
                };
                dropped_seed || committed
            }
            _ => false,
        }
    }

    /// Active appearance (contrast mode and font-size scaling tier).
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// Sets the active appearance.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
    }

    /// Toggles between standard and high-contrast appearance and returns the new value.
    pub fn toggle_high_contrast(&mut self) -> Appearance {
        self.appearance = self.appearance.toggle_high_contrast();
        self.appearance
    }

    /// Advances the font-size tier through `FontTier::ALL` and returns the new value.
    pub fn cycle_font_tier(&mut self) -> Appearance {
        self.appearance = self.appearance.cycle_font_tier();
        self.appearance
    }

    /// Active UI locale used for externalized labels.
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Sets the active UI locale used for externalized labels.
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    /// Output width advertised by the display server.
    pub const fn output_width(&self) -> u32 {
        self.output_width
    }

    /// Output height advertised by the display server.
    pub const fn output_height(&self) -> u32 {
        self.output_height
    }

    /// Current logical width of the shell status-bar surface.
    pub const fn surface_width(&self) -> u32 {
        self.surface_width
    }

    /// Current logical height of the shell status-bar surface.
    pub const fn surface_height(&self) -> u32 {
        self.surface_height
    }

    /// Updates the status-bar surface size when both dimensions are non-zero.
    pub fn set_surface_size(&mut self, width: u32, height: u32) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        if self.surface_width == width && self.surface_height == height {
            return false;
        }
        self.surface_width = width;
        self.surface_height = height;
        true
    }

    /// All tracked application entries in deterministic lexicographic order.
    pub fn apps(&self) -> &BTreeMap<String, AppEntry> {
        &self.apps
    }

    /// Looks up a tracked application entry by `app_id`.
    pub fn app(&self, app_id: &str) -> Option<&AppEntry> {
        let key = sanitize_app_id(app_id);
        self.apps.get(&key)
    }

    /// Currently active focused view identifier, if any.
    pub const fn active_view(&self) -> Option<u64> {
        self.active_view
    }

    /// Currently active focused session identifier, if any.
    pub const fn active_session(&self) -> Option<u64> {
        self.active_session
    }

    /// Most recently observed monotonic focus generation.
    pub const fn focus_gen(&self) -> u64 {
        self.focus_gen
    }

    /// Current non-trusted entry panel mode.
    pub const fn panel_mode(&self) -> &ShellPanelMode {
        &self.panel_mode
    }

    pub(crate) fn restore_panel_mode(&mut self, mode: ShellPanelMode) {
        self.panel_mode = mode;
    }

    /// Most recently reported stop-request outcome, if any.
    pub const fn last_stop(&self) -> Option<(u64, ShellStopOutcome)> {
        self.last_stop
    }

    /// Current deterministic status-area view model.
    pub const fn status_area(&self) -> &StatusAreaState {
        &self.status_area
    }

    /// Current bounded non-focus-stealing notification queue.
    pub const fn notifications(&self) -> &NotificationQueue {
        &self.notifications
    }

    /// Validates and applies a single status-area update without affecting focus.
    pub fn apply_status_update(
        &mut self,
        update: StatusAreaUpdate,
    ) -> Result<bool, StatusAreaError> {
        self.status_area.apply_update(update)
    }

    /// Drains up to [`MAX_STATUS_UPDATES_PER_POLL`] queued updates from `source`
    /// into the status area in FIFO order.
    ///
    /// Returns the number of updates that changed observable status-area state.
    /// Bounding each call to [`MAX_STATUS_UPDATES_PER_POLL`] prevents custom
    /// non-terminating [`StatusSource`] implementations from looping forever;
    /// any remaining updates stay queued in `source` for subsequent polls.
    ///
    /// Partial-drain error semantics: updates are validated and applied one by
    /// one in FIFO order. Prior valid updates remain applied; upon the first
    /// invalid update, this method immediately returns `Err(StatusAreaError)`
    /// without letting the rejected update mutate existing state, and any
    /// subsequent unpopped updates remain queued in `source`.
    pub fn poll_status_source<S: StatusSource>(
        &mut self,
        source: &mut S,
    ) -> Result<usize, StatusAreaError> {
        let mut changed = 0_usize;
        for _ in 0..MAX_STATUS_UPDATES_PER_POLL {
            let Some(update) = source.next_update() else {
                break;
            };
            if self.status_area.apply_update(update)? {
                changed = changed.saturating_add(1);
            }
        }
        Ok(changed)
    }

    /// Pushes a sanitized, bounded notification into the queue without altering
    /// active focus view, session, or focus generation.
    pub fn push_notification(
        &mut self,
        input: NotificationInput,
        timestamp: MonoTime,
    ) -> NoticePushOutcome {
        self.notifications.push(input, timestamp)
    }

    /// Explicitly dismisses a queued notification by identifier without altering
    /// active focus view, session, or focus generation.
    pub fn dismiss_notification(&mut self, id: u64) -> bool {
        self.notifications.dismiss(id)
    }

    /// Returns the live server view identifier for `app_id`, if present.
    pub fn app_view_id(&self, app_id: &str) -> Option<u64> {
        let key = sanitize_app_id(app_id);
        self.apps.get(&key).and_then(|entry| entry.view_id)
    }

    /// Returns the entry owning the currently active focused view, if any.
    /// Auxiliary views (popups/dialogs) map back to their owning application.
    pub fn active_app(&self) -> Option<&AppEntry> {
        let view_id = self.active_view?;
        if let Some(entry) = self
            .apps
            .values()
            .find(|entry| entry.view_id == Some(view_id))
        {
            return Some(entry);
        }
        let owner_key = self.aux_views.get(&view_id)?;
        self.apps.get(owner_key)
    }

    /// Registers or resets `app_id` in the [`AppLifecycleState::Starting`] state.
    pub fn register_launch(&mut self, app_id: impl Into<String>) {
        let app_id = sanitize_app_id(&app_id.into());
        let entry = AppEntry {
            app_id: app_id.clone(),
            session_id: None,
            view_id: None,
            state: AppLifecycleState::Starting,
        };
        self.apps.insert(app_id, entry);
    }

    /// Binds a known server `session_id` to a registered `app_id`.
    pub fn bind_app_session(&mut self, app_id: &str, session_id: u64) -> bool {
        let key = sanitize_app_id(app_id);
        let Some(entry) = self.apps.get_mut(&key) else {
            return false;
        };
        entry.session_id = Some(session_id);
        true
    }

    /// Transitions a [`AppLifecycleState::Running`] application to
    /// [`AppLifecycleState::Unresponsive`].
    pub fn mark_unresponsive(&mut self, app_id: &str) -> bool {
        self.report_liveness(app_id, false)
    }

    /// Updates liveness state for `app_id` between [`AppLifecycleState::Running`]
    /// and [`AppLifecycleState::Unresponsive`].
    ///
    /// Returns `false` without mutating state when `app_id` is unknown, already
    /// in the requested liveness state, or in [`AppLifecycleState::Starting`] or
    /// [`AppLifecycleState::Exited`].
    pub fn report_liveness(&mut self, app_id: &str, responsive: bool) -> bool {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::report_liveness");
        let key = sanitize_app_id(app_id);
        let Some(entry) = self.apps.get_mut(&key) else {
            return false;
        };
        match (entry.state, responsive) {
            (AppLifecycleState::Running, false) => {
                entry.state = AppLifecycleState::Unresponsive;
                true
            }
            (AppLifecycleState::Unresponsive, true) => {
                entry.state = AppLifecycleState::Running;
                true
            }
            _ => false,
        }
    }

    /// Handles a local non-trusted switch/stop entry action deterministically.
    pub fn handle_action(&mut self, action: ShellAction) -> ShellActionOutcome {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::handle_action");
        match action {
            ShellAction::OpenMenu => {
                let selected_app = self
                    .active_app()
                    .map(|entry| entry.app_id.clone())
                    .or_else(|| self.apps.keys().next().cloned());
                self.panel_mode = ShellPanelMode::EntryMenu { selected_app };
                ShellActionOutcome::None
            }
            ShellAction::CloseMenu => {
                self.panel_mode = ShellPanelMode::Idle;
                ShellActionOutcome::None
            }
            ShellAction::SelectNext => {
                let candidates: Vec<String> = self.apps.keys().cloned().collect();
                if let ShellPanelMode::EntryMenu { selected_app } = &mut self.panel_mode {
                    if candidates.is_empty() {
                        *selected_app = None;
                    } else if let Some(current) = selected_app.as_deref()
                        && let Some(pos) = candidates.iter().position(|id| id == current)
                    {
                        *selected_app = Some(candidates[(pos + 1) % candidates.len()].clone());
                    } else {
                        *selected_app = candidates.first().cloned();
                    }
                }
                ShellActionOutcome::None
            }
            ShellAction::SelectPrev => {
                let candidates: Vec<String> = self.apps.keys().cloned().collect();
                if let ShellPanelMode::EntryMenu { selected_app } = &mut self.panel_mode {
                    if candidates.is_empty() {
                        *selected_app = None;
                    } else if let Some(current) = selected_app.as_deref()
                        && let Some(pos) = candidates.iter().position(|id| id == current)
                    {
                        let prev = (pos + candidates.len() - 1) % candidates.len();
                        *selected_app = Some(candidates[prev].clone());
                    } else {
                        *selected_app = candidates.last().cloned();
                    }
                }
                ShellActionOutcome::None
            }
            ShellAction::SelectApp(raw) => {
                let key = sanitize_app_id(&raw);
                if self.apps.contains_key(&key)
                    && let ShellPanelMode::EntryMenu { selected_app } = &mut self.panel_mode
                {
                    *selected_app = Some(key);
                }
                ShellActionOutcome::None
            }
            ShellAction::ConfirmSwitch => {
                let selected_app = match std::mem::take(&mut self.panel_mode) {
                    ShellPanelMode::EntryMenu { selected_app } => selected_app,
                    ShellPanelMode::Idle => return ShellActionOutcome::None,
                };
                let Some(app_id) = selected_app else {
                    return ShellActionOutcome::None;
                };
                if let Some(view_id) = self.apps.get(&app_id).and_then(|entry| entry.view_id) {
                    ShellActionOutcome::ActivateView { app_id, view_id }
                } else {
                    ShellActionOutcome::None
                }
            }
            ShellAction::ConfirmStop => {
                let selected_app = match std::mem::take(&mut self.panel_mode) {
                    ShellPanelMode::EntryMenu { selected_app } => selected_app,
                    ShellPanelMode::Idle => return ShellActionOutcome::None,
                };
                let Some(app_id) = selected_app else {
                    return ShellActionOutcome::None;
                };
                if let Some(entry) = self.apps.get(&app_id)
                    && matches!(
                        entry.state,
                        AppLifecycleState::Running | AppLifecycleState::Unresponsive
                    )
                    && let Some(session_id) = entry.session_id
                    && session_id != 0
                {
                    ShellActionOutcome::RequestStop { app_id, session_id }
                } else {
                    ShellActionOutcome::None
                }
            }
        }
    }

    /// Resets server-assigned epoch view/session bindings after a display
    /// server restart while preserving local shell state (tracked apps, status
    /// area, notifications, panel mode, and surface dimensions).
    ///
    /// Non-exited applications transition back to [`AppLifecycleState::Starting`]
    /// with cleared `session_id`/`view_id` so incoming `ViewAppeared` events
    /// from the restarted server rebind cleanly in place.
    pub fn on_server_reconnected(&mut self) {
        for entry in self.apps.values_mut() {
            if entry.state != AppLifecycleState::Exited {
                entry.session_id = None;
                entry.view_id = None;
                entry.state = AppLifecycleState::Starting;
            }
        }
        self.aux_views.clear();
        self.shell_views.clear();
        self.shell_session = None;
        self.overlay_focus = None;
        self.active_view = None;
        self.active_session = None;
        self.focus_gen = 0;
        self.outputs.clear();
        self.outputs.insert(
            0,
            ShellOutputEntry {
                output_id: 0,
                x: 0,
                y: 0,
                logical_width: self.output_width,
                logical_height: self.output_height,
                transform: OutputTransform::Normal,
                scale_num: 1,
                scale_den: 1,
                refresh_millihz: 60_000,
            },
        );
        self.staged_outputs.clear();
        self.primary_seed_pending = false;
    }

    /// Server view ID of the currently focused shell overlay, if any.
    pub const fn overlay_focus(&self) -> Option<u64> {
        self.overlay_focus
    }

    /// Registers a shell-owned overlay view ID so incoming `ActiveViewChanged`
    /// notifications for it update `overlay_focus` without overwriting
    /// `active_view` or `active_session`.
    pub fn register_shell_overlay_view(&mut self, view_id: u64) {
        if view_id != 0 {
            self.shell_views.insert(view_id);
        }
    }

    /// Applies one [`ShellExtensionEvent`] to the shell view model, returning
    /// `true` when observable state changed.
    pub fn apply_extension_event(&mut self, event: ShellExtensionEvent) -> bool {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::apply_extension_event");
        match event {
            ShellExtensionEvent::ViewAppeared {
                view_id,
                session_id,
                role: ShellViewRole::Application,
            } => {
                if let Some(key) = self
                    .apps
                    .iter()
                    .find(|(_, entry)| entry.view_id == Some(view_id))
                    .map(|(key, _)| key.clone())
                {
                    if let Some(entry) = self.apps.get_mut(&key) {
                        let changed = entry.state != AppLifecycleState::Running
                            || entry.session_id != Some(session_id);
                        entry.state = AppLifecycleState::Running;
                        entry.session_id = Some(session_id);
                        return changed;
                    }
                    return false;
                }

                if self.aux_views.contains_key(&view_id) {
                    return false;
                }

                // If `session_id` already owns a live primary application view,
                // treat this secondary view (e.g. a Popup or Dialog) as an
                // auxiliary view of that app rather than creating a ghost entry.
                if session_id != 0
                    && let Some(owner_key) = self
                        .apps
                        .iter()
                        .find(|(_, entry)| {
                            entry.session_id == Some(session_id)
                                && entry.view_id.is_some()
                                && entry.state != AppLifecycleState::Exited
                        })
                        .map(|(key, _)| key.clone())
                {
                    self.aux_views.insert(view_id, owner_key);
                    return false;
                }

                let matched_key = self
                    .apps
                    .iter()
                    .find(|(_, entry)| {
                        entry.session_id == Some(session_id) && entry.view_id.is_none()
                    })
                    .or_else(|| {
                        self.apps.iter().find(|(_, entry)| {
                            entry.state == AppLifecycleState::Starting && entry.view_id.is_none()
                        })
                    })
                    .map(|(key, _)| key.clone());

                if let Some(key) = matched_key {
                    if let Some(entry) = self.apps.get_mut(&key) {
                        entry.state = AppLifecycleState::Running;
                        entry.view_id = Some(view_id);
                        entry.session_id = Some(session_id);
                        return true;
                    }
                } else {
                    let mut app_id = format!("app-{view_id}");
                    if self.apps.contains_key(&app_id) {
                        let mut suffix = 2_u64;
                        loop {
                            let candidate = format!("app-{view_id}-{suffix}");
                            if !self.apps.contains_key(&candidate) {
                                app_id = candidate;
                                break;
                            }
                            suffix = suffix.saturating_add(1);
                        }
                    }
                    self.apps.insert(
                        app_id.clone(),
                        AppEntry {
                            app_id,
                            session_id: Some(session_id),
                            view_id: Some(view_id),
                            state: AppLifecycleState::Running,
                        },
                    );
                    return true;
                }
                false
            }
            ShellExtensionEvent::ViewAppeared {
                view_id,
                session_id,
                role: ShellViewRole::Shell,
            } => {
                if view_id != 0 {
                    self.shell_views.insert(view_id);
                }
                if session_id != 0 {
                    self.shell_session = Some(session_id);
                }
                false
            }
            ShellExtensionEvent::ViewDisappeared {
                view_id,
                session_id,
            } => {
                if self.shell_views.remove(&view_id) {
                    if self.overlay_focus == Some(view_id) {
                        self.overlay_focus = None;
                    }
                    return false;
                }
                if self.aux_views.remove(&view_id).is_some() {
                    return false;
                }
                let matched_key = self
                    .apps
                    .iter()
                    .find(|(_, entry)| entry.view_id == Some(view_id))
                    .or_else(|| {
                        self.apps.iter().find(|(_, entry)| {
                            entry.session_id == Some(session_id)
                                && entry.view_id.is_none()
                                && entry.state != AppLifecycleState::Exited
                        })
                    })
                    .map(|(key, _)| key.clone());

                if let Some(key) = matched_key
                    && let Some(entry) = self.apps.get_mut(&key)
                {
                    entry.view_id = None;
                    entry.state = AppLifecycleState::Exited;
                    self.aux_views.retain(|_, owner| owner != &key);
                    return true;
                }
                false
            }
            ShellExtensionEvent::ActiveViewChanged {
                view_id,
                session_id,
                focus_gen,
            } => {
                let is_shell_focus = view_id != 0
                    && (self.shell_views.contains(&view_id)
                        || (session_id != 0 && self.shell_session == Some(session_id)));
                if is_shell_focus {
                    let changed =
                        self.overlay_focus != Some(view_id) || self.focus_gen != focus_gen;
                    self.overlay_focus = Some(view_id);
                    self.focus_gen = focus_gen;
                    return changed;
                }
                let new_view = (view_id != 0).then_some(view_id);
                let new_session = (session_id != 0).then_some(session_id);
                let changed = self.overlay_focus.is_some()
                    || self.active_view != new_view
                    || self.active_session != new_session
                    || self.focus_gen != focus_gen;
                self.overlay_focus = None;
                self.active_view = new_view;
                self.active_session = new_session;
                self.focus_gen = focus_gen;
                changed
            }
            ShellExtensionEvent::StopReported { stop_id, outcome } => {
                let next = Some((stop_id, outcome));
                let changed = self.last_stop != next;
                self.last_stop = next;
                changed
            }
            ShellExtensionEvent::Configure { width, height, .. } => {
                self.set_surface_size(width, height)
            }
            _ => false,
        }
    }

    /// Dominant presentation category for deterministic status-bar styling.
    pub fn presentation(&self) -> StatusPresentation {
        if self.apps.is_empty() {
            return StatusPresentation::Empty;
        }
        if let Some(active) = self.active_app() {
            if active.state == AppLifecycleState::Unresponsive {
                return StatusPresentation::Unresponsive;
            }
            if self
                .apps
                .values()
                .any(|entry| entry.state == AppLifecycleState::Starting)
            {
                return StatusPresentation::Starting;
            }
            return StatusPresentation::Running;
        }
        if self
            .apps
            .values()
            .any(|entry| entry.state == AppLifecycleState::Unresponsive)
        {
            return StatusPresentation::Unresponsive;
        }
        if self
            .apps
            .values()
            .any(|entry| entry.state == AppLifecycleState::Starting)
        {
            return StatusPresentation::Starting;
        }
        if self
            .apps
            .values()
            .any(|entry| entry.state == AppLifecycleState::Running)
        {
            return StatusPresentation::Running;
        }
        StatusPresentation::Exited
    }

    fn base_status_text(&self) -> String {
        if self.apps.is_empty() {
            return "kosmo | ready".to_owned();
        }
        if let Some(active) = self.active_app() {
            let view = active.view_id.unwrap_or(0);
            if active.state == AppLifecycleState::Unresponsive {
                return format!(
                    "kosmo | {} [unresponsive] view={} gen={}",
                    active.app_id, view, self.focus_gen
                );
            }
            if let Some(starting) = self
                .apps
                .values()
                .find(|entry| entry.state == AppLifecycleState::Starting)
            {
                return format!(
                    "kosmo | starting {} | active={} view={} gen={}",
                    starting.app_id, active.app_id, view, self.focus_gen
                );
            }
            return format!(
                "kosmo | {} [running] view={} gen={}",
                active.app_id, view, self.focus_gen
            );
        }
        if let Some(unresponsive) = self
            .apps
            .values()
            .find(|entry| entry.state == AppLifecycleState::Unresponsive)
        {
            return format!("kosmo | {} [unresponsive]", unresponsive.app_id);
        }
        if let Some(starting) = self
            .apps
            .values()
            .find(|entry| entry.state == AppLifecycleState::Starting)
        {
            return format!("kosmo | starting {}", starting.app_id);
        }
        if let Some(running) = self
            .apps
            .values()
            .find(|entry| entry.state == AppLifecycleState::Running)
        {
            return format!("kosmo | {} [running]", running.app_id);
        }
        if let Some(exited) = self
            .apps
            .values()
            .find(|entry| entry.state == AppLifecycleState::Exited)
        {
            return format!("kosmo | exited {} | ready", exited.app_id);
        }
        "kosmo | ready".to_owned()
    }

    /// Single-line deterministic status-bar summary containing no control characters.
    pub fn status_text(&self) -> String {
        let mut text = self.base_status_text();
        if let ShellPanelMode::EntryMenu { selected_app } = &self.panel_mode {
            let target = selected_app.as_deref().unwrap_or("none");
            text.push_str(&format!(" | menu[target={target}]"));
        }
        if let Some((stop_id, outcome)) = self.last_stop {
            text.push_str(&format!(
                " | stop#{stop_id}={}",
                stop_outcome_label(outcome)
            ));
        }
        if self.status_area.is_active() {
            text.push_str(&format!(" | {}", self.status_area.status_segment()));
        }
        if let Some(notice_segment) = self.notifications.status_segment() {
            text.push_str(&format!(" | {notice_segment}"));
        }
        text
    }

    /// Canonical multi-line view model record for deterministic comparisons.
    pub fn record(&self) -> Vec<String> {
        let extra = usize::from(matches!(self.panel_mode, ShellPanelMode::EntryMenu { .. }))
            + usize::from(self.last_stop.is_some())
            + usize::from(self.status_area.is_active())
            + if self.notifications.total_enqueued() > 0 {
                1 + self.notifications.len()
            } else {
                0
            };
        let mut lines = Vec::with_capacity(4 + extra + self.apps.len());
        lines.push(format!(
            "surface {}x{}",
            self.surface_width, self.surface_height
        ));
        lines.push(format!(
            "active view={} session={} focus_gen={}",
            fmt_opt_u64(self.active_view),
            fmt_opt_u64(self.active_session),
            self.focus_gen,
        ));
        lines.push(format!("status {}", self.status_text()));
        if let ShellPanelMode::EntryMenu { selected_app } = &self.panel_mode {
            let target = selected_app.as_deref().unwrap_or("none");
            lines.push(format!("panel menu target={target}"));
        }
        if let Some((stop_id, outcome)) = self.last_stop {
            lines.push(format!(
                "stop id={stop_id} outcome={}",
                stop_outcome_label(outcome)
            ));
        }
        if self.status_area.is_active() {
            lines.push(self.status_area.record_line());
        }
        if self.notifications.total_enqueued() > 0 {
            lines.extend(self.notifications.record_lines());
        }
        lines.push(format!("apps {}", self.apps.len()));
        for entry in self.apps.values() {
            lines.push(format!(
                "app {} state={} view={} session={}",
                entry.app_id,
                entry.state.as_str(),
                fmt_opt_u64(entry.view_id),
                fmt_opt_u64(entry.session_id),
            ));
        }
        lines
    }

    /// Canonical newline-terminated text rendering of [`Self::record`].
    pub fn record_text(&self) -> String {
        let mut out = self.record().join("\n");
        out.push('\n');
        out
    }

    /// Derives the live [`CommandState`] entries of the shell menu from
    /// tracked applications and active view/session state for `profile`.
    /// This table is the single source of truth consumed by [`Self::menu_model`].
    pub fn command_states(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        let mut states = Vec::new();
        if self.apps.is_empty() {
            states.push(
                CommandState::new(SWITCH_APP, "Switch App")
                    .enabled(false)
                    .with_profile_shortcut(profile, &[]),
            );
        } else {
            let active_id = self.active_app().map(|a| a.app_id.as_str());
            for entry in self.apps.values() {
                let (id, label) = shell_app_command(&entry.app_id);
                let is_active = entry.view_id.is_some() && active_id == Some(entry.app_id.as_str());
                states.push(
                    CommandState::new(id, label)
                        .enabled(entry.view_id.is_some())
                        .checked(is_active)
                        .with_profile_shortcut(profile, &[]),
                );
            }
        }
        let can_stop = self.active_session.is_some_and(|sid| sid != 0);
        states.push(
            CommandState::new(STOP_ACTIVE_APP, "Stop Active App")
                .enabled(can_stop)
                .with_profile_shortcut(profile, &[]),
        );
        states.push(
            CommandState::new(OPEN_ABOUT_DIALOG, "About...")
                .enabled(true)
                .with_profile_shortcut(profile, &[]),
        );
        let (toggle_hc_label, cycle_font_label) = match Catalog::builtin(self.locale) {
            Ok(cat) => (
                cat.format(MessageId::CmdToggleHighContrast, &[])
                    .unwrap_or_else(|_| "Toggle High Contrast".to_owned()),
                cat.format(MessageId::CmdCycleFontTier, &[])
                    .unwrap_or_else(|_| "Next Font Size".to_owned()),
            ),
            Err(_) => (
                "Toggle High Contrast".to_owned(),
                "Next Font Size".to_owned(),
            ),
        };
        states.push(
            CommandState::new(TOGGLE_HIGH_CONTRAST, toggle_hc_label)
                .enabled(true)
                .checked(self.appearance.contrast == ContrastMode::HighContrast)
                .with_profile_shortcut(profile, &[]),
        );
        states.push(
            CommandState::new(CYCLE_FONT_TIER, cycle_font_label)
                .enabled(true)
                .with_profile_shortcut(profile, &[]),
        );
        states.push(
            CommandState::new(ADD_LOGICAL_OUTPUT, "Add Logical Output")
                .enabled(self.outputs.len() < MAX_LOGICAL_OUTPUTS)
                .with_profile_shortcut(profile, &[]),
        );
        states.push(
            CommandState::new(REMOVE_LOGICAL_OUTPUT, "Remove Logical Output")
                .enabled(self.highest_removable_output_id().is_some())
                .with_profile_shortcut(profile, &[]),
        );
        states
    }

    /// Returns the command-palette entries of the shell for `profile`, sourced
    /// directly from [`Self::command_states`] so palette and menu states stay
    /// identical.
    ///
    /// Excludes the disabled/fallback `shell:SwitchApp` placeholder and
    /// unspawned application targets.
    pub fn palette_commands(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        self.command_states(profile)
            .into_iter()
            .filter(|st| {
                matches!(
                    st.id,
                    SWITCH_APP_CALC
                        | STOP_ACTIVE_APP
                        | OPEN_ABOUT_DIALOG
                        | TOGGLE_HIGH_CONTRAST
                        | CYCLE_FONT_TIER
                        | ADD_LOGICAL_OUTPUT
                        | REMOVE_LOGICAL_OUTPUT
                )
            })
            .collect()
    }

    /// Builds the shell's [`CommandPaletteModel`] for `profile` with the
    /// localized palette title from the active [`Locale`].
    pub fn palette_model(&self, profile: KeyMapProfile) -> CommandPaletteModel {
        let title = Catalog::builtin(self.locale)
            .and_then(|cat| cat.format(MessageId::PaletteTitle, &[]))
            .unwrap_or_else(|_| "Command Palette".to_owned());
        CommandPaletteModel::new(title, self.palette_commands(profile))
    }

    /// Builds the shell context [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`.
    pub fn menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let states = self.command_states(profile);
        let mut items = Vec::new();
        let app_count = self.apps.len();
        if app_count == 0 {
            if let Some(switch_state) = states.first() {
                items.push(MenuItem::action(switch_state.clone()));
            }
        } else {
            let sub_items: Vec<MenuItem> = states
                .iter()
                .take(app_count)
                .cloned()
                .map(MenuItem::action)
                .collect();
            items.push(MenuItem::submenu("Switch App", true, sub_items));
        }
        let tail_start = app_count.max(1);
        if let Some(stop_state) = states.get(tail_start) {
            items.push(MenuItem::action(stop_state.clone()));
        }
        items.push(MenuItem::Separator);
        if let Some(about_state) = states.get(tail_start + 1) {
            items.push(MenuItem::action(about_state.clone()));
        }
        MenuModel::new("Shell", items).unwrap_or_else(|_| MenuModel::empty("Shell"))
    }
}

fn shell_app_command(app_id: &str) -> (CommandId, String) {
    match app_id {
        "calc" => (SWITCH_APP_CALC, "Calculator".to_owned()),
        "notes" => (SWITCH_APP_NOTES, "Notes".to_owned()),
        other => (SWITCH_APP, other.to_owned()),
    }
}

fn sanitize_app_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "app".to_owned()
    } else {
        out
    }
}

fn fmt_opt_u64(value: Option<u64>) -> String {
    match value {
        Some(v) => v.to_string(),
        None => "none".to_owned(),
    }
}
