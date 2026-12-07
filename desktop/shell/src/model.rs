//! Deterministic shell view model and application lifecycle state machine.

use std::collections::BTreeMap;

use kosmo_client::{ShellExtensionEvent, ShellStopOutcome, ShellViewRole};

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

/// Deterministic view model of the graphical shell skeleton.
///
/// Tracks output and status-bar dimensions, applications in deterministic
/// `BTreeMap` order, active focus view and generation, and the most recent
/// stop-request report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellState {
    output_width: u32,
    output_height: u32,
    surface_width: u32,
    surface_height: u32,
    apps: BTreeMap<String, AppEntry>,
    active_view: Option<u64>,
    active_session: Option<u64>,
    focus_gen: u64,
    last_stop: Option<(u64, ShellStopOutcome)>,
}

impl ShellState {
    /// Creates an empty cold-start shell state for an output of
    /// `output_width x output_height` pixels.
    pub fn new(output_width: u32, output_height: u32) -> Self {
        Self {
            output_width,
            output_height,
            surface_width: output_width,
            surface_height: clamped_status_bar_height(output_height),
            apps: BTreeMap::new(),
            active_view: None,
            active_session: None,
            focus_gen: 0,
            last_stop: None,
        }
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

    /// Most recently reported stop-request outcome, if any.
    pub const fn last_stop(&self) -> Option<(u64, ShellStopOutcome)> {
        self.last_stop
    }

    /// Returns the live server view identifier for `app_id`, if present.
    pub fn app_view_id(&self, app_id: &str) -> Option<u64> {
        let key = sanitize_app_id(app_id);
        self.apps.get(&key).and_then(|entry| entry.view_id)
    }

    /// Returns the entry owning the currently active focused view, if any.
    pub fn active_app(&self) -> Option<&AppEntry> {
        let view_id = self.active_view?;
        self.apps
            .values()
            .find(|entry| entry.view_id == Some(view_id))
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
        let key = sanitize_app_id(app_id);
        let Some(entry) = self.apps.get_mut(&key) else {
            return false;
        };
        if entry.state != AppLifecycleState::Running {
            return false;
        }
        entry.state = AppLifecycleState::Unresponsive;
        true
    }

    /// Applies one [`ShellExtensionEvent`] to the shell view model, returning
    /// `true` when observable state changed.
    pub fn apply_extension_event(&mut self, event: ShellExtensionEvent) -> bool {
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
                role: ShellViewRole::Shell,
                ..
            } => false,
            ShellExtensionEvent::ViewDisappeared {
                view_id,
                session_id,
            } => {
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
                    return true;
                }
                false
            }
            ShellExtensionEvent::ActiveViewChanged {
                view_id,
                session_id,
                focus_gen,
            } => {
                let new_view = (view_id != 0).then_some(view_id);
                let new_session = (session_id != 0).then_some(session_id);
                let changed = self.active_view != new_view
                    || self.active_session != new_session
                    || self.focus_gen != focus_gen;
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

    /// Single-line deterministic status-bar summary containing no control characters.
    pub fn status_text(&self) -> String {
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

    /// Canonical multi-line view model record for deterministic comparisons.
    pub fn record(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(4 + self.apps.len());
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
