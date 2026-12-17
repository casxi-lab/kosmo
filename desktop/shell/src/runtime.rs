//! Privileged shell client runtime over any [`ClientTransport`].

use std::fmt;

use kosmo_client::{
    ClientError, ClientEvent, ClientSession, ClientTransport, DamageRectList, ObjectId,
    RawDamageRect, ReconnectError, ReconnectLoop, ReconnectOutcome, ReconnectPolicy,
    SHELL_MANAGER_VERSION, ShellExtensionEvent, ShellLayer, ShellStopScope, ShellSurfaceRole,
    TransportError,
};
use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
use kosmo_sdk::kosmo_types::{BufferDesc, Epoch, KeyEvent, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    CommandId, DISMISS_OVERLAY, KeyMapProfile, MENU_ACTIVATE, MenuNavOutcome, OpenMenu,
};

use crate::model::{
    OPEN_ABOUT_DIALOG, STOP_ACTIVE_APP, SWITCH_APP, SWITCH_APP_CALC, SWITCH_APP_NOTES, ShellAction,
    ShellActionOutcome, ShellState,
};
use crate::notifications::{NoticePushOutcome, NotificationInput};
use crate::overlay::{ActiveShellDialog, ActiveShellMenu, ShellDialogStep, ShellMenuStep};
use crate::status_area::{StatusAreaError, StatusAreaUpdate, StatusSource};
use crate::view::ShellRenderer;

/// Error returned by [`ShellClient`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellError {
    /// Underlying display protocol client error.
    Client(ClientError),
    /// Reconnect loop failed (attempts, restart bound, or object ID space exhausted).
    Reconnect(ReconnectError),
    /// Connected session was not granted the privileged `ShellManager` extension.
    ExtensionUnavailable,
    /// Status-bar layout or rasterization failed.
    Render(String),
    /// Output or status-bar dimensions were zero or overflowed stride calculations.
    InvalidDimensions,
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(err) => write!(f, "display client error: {err:?}"),
            Self::Reconnect(err) => write!(f, "display reconnect error: {err:?}"),
            Self::ExtensionUnavailable => {
                write!(f, "display server did not advertise ShellManager")
            }
            Self::Render(msg) => write!(f, "shell render error: {msg}"),
            Self::InvalidDimensions => write!(f, "invalid shell surface dimensions"),
        }
    }
}

impl std::error::Error for ShellError {}

impl From<ClientError> for ShellError {
    fn from(value: ClientError) -> Self {
        Self::Client(value)
    }
}

/// Privileged graphical shell client driving `ShellManager` and `ShellSurface`
/// directly over [`ClientSession`] without passing extension events through
/// the framework's standard application platform backend.
pub struct ShellClient<T: ClientTransport> {
    session: ClientSession<T>,
    reconnect_loop: ReconnectLoop,
    bar_y: u32,
    manager: ObjectId,
    manager_version: u32,
    server_epoch: Epoch,
    surface: ObjectId,
    shell_surface: ObjectId,
    state: ShellState,
    renderer: ShellRenderer,
    buffers: [ObjectId; 2],
    pool_size: (u32, u32),
    retired_buffers: Vec<ObjectId>,
    next_buf: usize,
    last_commit_seq: Option<u64>,
    last_released_seq: Option<u64>,
    active_menu: Option<ActiveShellMenu>,
    active_dialog: Option<ActiveShellDialog>,
}

impl<T: ClientTransport> ShellClient<T> {
    /// Connects to the display server over `transport`, binds `ShellManager`,
    /// creates and places the status-bar `ShellSurface` at `y = 0`, allocates a
    /// 2-buffer `Rgba8Premul` pool, and commits the initial cold-start status
    /// bar frame.
    pub fn connect(transport: T, deadline: Option<MonoTime>) -> Result<Self, ShellError> {
        Self::connect_with_top_offset(transport, 0, deadline)
    }

    /// Connects to the display server and places the status-bar `ShellSurface`
    /// starting at `y = bar_y` (for example directly below a server-reserved
    /// trusted strip).
    pub fn connect_with_top_offset(
        transport: T,
        bar_y: u32,
        deadline: Option<MonoTime>,
    ) -> Result<Self, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::connect");
        let mut session = ClientSession::connect(transport, 2, deadline)?;
        let welcome = session.welcome().clone();
        let Some(advertised_ver) = welcome.has_shell_manager() else {
            return Err(ShellError::ExtensionUnavailable);
        };
        if welcome.output_width == 0 || welcome.output_height == 0 {
            return Err(ShellError::InvalidDimensions);
        }

        let manager_ver = advertised_ver.clamp(SHELL_MANAGER_VERSION, 2);
        let manager = session.bind_shell_manager(manager_ver, deadline)?;
        let surface = session.create_surface(deadline)?;
        let shell_surface = session.create_shell_surface(
            manager,
            surface,
            ShellSurfaceRole::StatusBar,
            deadline,
        )?;

        let mut state = ShellState::new(welcome.output_width, welcome.output_height);
        let bar_w = state.surface_width();
        let bar_h = state.surface_height();
        if bar_w == 0 || bar_h == 0 {
            return Err(ShellError::InvalidDimensions);
        }

        session.set_shell_surface_placement(
            shell_surface,
            ShellLayer::Shell,
            0,
            bar_y,
            bar_w,
            bar_h,
            deadline,
        )?;

        session.drain_events()?;
        while let Some(ev) = session.pop_shell_event() {
            if !is_foreign_configure(shell_surface, &ev) {
                state.apply_extension_event(ev);
            }
        }
        while session.pop_event().is_some() {}

        let (pool_w, pool_h) = (state.surface_width(), state.surface_height());
        if pool_w == 0 || pool_h == 0 {
            return Err(ShellError::InvalidDimensions);
        }

        let buffers = allocate_pool(&mut session, pool_w, pool_h, deadline)?;
        let renderer = ShellRenderer::new().map_err(ShellError::Render)?;
        let reconnect_loop = ReconnectLoop::from_session(&session, ReconnectPolicy::host_default());

        let mut client = Self {
            session,
            reconnect_loop,
            bar_y,
            manager,
            manager_version: manager_ver,
            server_epoch: welcome.epoch,
            surface,
            shell_surface,
            state,
            renderer,
            buffers,
            pool_size: (pool_w, pool_h),
            retired_buffers: Vec::new(),
            next_buf: 0,
            last_commit_seq: None,
            last_released_seq: None,
            active_menu: None,
            active_dialog: None,
        };
        let _ = client.render_and_commit(deadline)?;
        Ok(client)
    }

    /// Configures the reconnect policy used by [`Self::reconnect`], preserving
    /// epoch watermarks, non-regressing `next_id`, and restart counts.
    pub fn set_reconnect_policy(&mut self, policy: ReconnectPolicy) {
        self.reconnect_loop.set_policy(policy);
    }

    /// Vertical top offset (`y`) at which the status-bar `ShellSurface` is placed.
    pub const fn bar_y(&self) -> u32 {
        self.bar_y
    }

    /// Number of successful server reconnects completed by this shell client.
    pub const fn reconnect_count(&self) -> u32 {
        self.reconnect_loop.restart_count()
    }

    /// Number of live client shared-memory buffers held by the active session.
    pub fn live_buffer_count(&self) -> usize {
        self.session.live_buffer_count()
    }

    /// Reconnects to a restarted display server via `kosmo-client`'s
    /// [`ReconnectLoop`], preserving [`ShellState`] and `bar_y`, carrying
    /// forward a non-regressing `next_id`, re-binding `ShellManager`,
    /// rebuilding the status-bar `Surface`, `ShellSurface`, and 2-buffer SHM
    /// pool, and committing a fresh status-bar frame on the new epoch.
    ///
    /// Local state (`ShellState`, session, object handles, and SHM pool) is
    /// mutated only after all fallible protocol setup and buffer allocation
    /// calls succeed; if setup fails after a successful `Hello` / `Welcome`
    /// handshake, the reconnect loop still records the updated `next_id`
    /// watermark and consumes one restart count.
    pub fn reconnect<F, C, W>(
        &mut self,
        connector: F,
        now: C,
        wait: W,
        deadline: Option<MonoTime>,
    ) -> Result<Epoch, ShellError>
    where
        F: FnMut() -> Result<T, TransportError>,
        C: FnMut() -> MonoTime,
        W: FnMut(u64),
    {
        let ReconnectOutcome {
            session: mut new_session,
            new_epoch,
            ..
        } = self
            .reconnect_loop
            .reconnect_from(&self.session, connector, now, wait)
            .map_err(ShellError::Reconnect)?;

        let bar_w = self.state.surface_width();
        let bar_h = self.state.surface_height();
        let bar_y = self.bar_y;

        struct ReconnectSetup {
            manager: ObjectId,
            manager_version: u32,
            server_epoch: Epoch,
            surface: ObjectId,
            shell_surface: ObjectId,
            initial_events: Vec<ShellExtensionEvent>,
            pool_size: (u32, u32),
            buffers: [ObjectId; 2],
        }

        let setup_result: Result<ReconnectSetup, ShellError> = (|| {
            let welcome = new_session.welcome().clone();
            let Some(advertised_ver) = welcome.has_shell_manager() else {
                return Err(ShellError::ExtensionUnavailable);
            };
            if welcome.output_width == 0 || welcome.output_height == 0 {
                return Err(ShellError::InvalidDimensions);
            }
            if bar_w == 0 || bar_h == 0 {
                return Err(ShellError::InvalidDimensions);
            }

            let manager_ver = advertised_ver.clamp(SHELL_MANAGER_VERSION, 2);
            let manager = new_session.bind_shell_manager(manager_ver, deadline)?;
            let surface = new_session.create_surface(deadline)?;
            let shell_surface = new_session.create_shell_surface(
                manager,
                surface,
                ShellSurfaceRole::StatusBar,
                deadline,
            )?;

            new_session.set_shell_surface_placement(
                shell_surface,
                ShellLayer::Shell,
                0,
                bar_y,
                bar_w,
                bar_h,
                deadline,
            )?;

            new_session.drain_events()?;
            let mut initial_events = Vec::new();
            let (mut pool_w, mut pool_h) = (bar_w, bar_h);
            while let Some(ev) = new_session.pop_shell_event() {
                if !is_foreign_configure(shell_surface, &ev) {
                    if let ShellExtensionEvent::Configure { width, height, .. } = ev
                        && width > 0
                        && height > 0
                    {
                        pool_w = width;
                        pool_h = height;
                    }
                    initial_events.push(ev);
                }
            }
            while new_session.pop_event().is_some() {}

            if pool_w == 0 || pool_h == 0 {
                return Err(ShellError::InvalidDimensions);
            }
            let buffers = allocate_pool(&mut new_session, pool_w, pool_h, deadline)?;
            Ok(ReconnectSetup {
                manager,
                manager_version: manager_ver,
                server_epoch: welcome.epoch,
                surface,
                shell_surface,
                initial_events,
                pool_size: (pool_w, pool_h),
                buffers,
            })
        })();

        // Always advance `next_id` watermark regardless of whether post-handshake
        // setup succeeded or failed on any `?` path.
        self.reconnect_loop.sync_from_session(&new_session);
        let ReconnectSetup {
            manager,
            manager_version,
            server_epoch,
            surface,
            shell_surface,
            initial_events,
            pool_size,
            buffers,
        } = setup_result?;

        // Commit state and session swap atomically only after all setup succeeded.
        // Dropping the old session immediately unmaps the previous epoch's SHM pool.
        self.state.on_server_reconnected();
        for ev in initial_events {
            self.state.apply_extension_event(ev);
        }
        self.session = new_session;
        self.manager = manager;
        self.manager_version = manager_version;
        self.server_epoch = server_epoch;
        self.surface = surface;
        self.shell_surface = shell_surface;
        self.buffers = buffers;
        self.pool_size = pool_size;
        self.retired_buffers.clear();
        self.next_buf = 0;
        self.last_commit_seq = None;
        self.last_released_seq = None;
        self.active_menu = None;
        self.active_dialog = None;

        let _ = self.render_and_commit(deadline)?;
        Ok(new_epoch)
    }

    /// Drains queued transport events, applies all [`ShellExtensionEvent`]s to
    /// [`ShellState`], updates buffer release tracking, and destroys retired
    /// buffers that are no longer busy. Returns the count of shell-extension
    /// events processed.
    pub fn poll_events(&mut self) -> Result<usize, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::poll_events");
        self.session.drain_events()?;
        let prev_focus_gen = self.state.focus_gen();
        let mut shell_count = 0_usize;
        while let Some(ev) = self.session.pop_shell_event() {
            if is_foreign_configure(self.shell_surface, &ev) {
                continue;
            }
            self.state.apply_extension_event(ev);
            shell_count = shell_count.saturating_add(1);
        }
        if self.state.focus_gen() != prev_focus_gen
            && let Some(menu) = self.active_menu.as_mut()
            && menu.sync_focus(self.server_epoch, self.state.focus_gen())
        {
            self.close_context_menu();
        }
        while let Some(ev) = self.session.pop_event() {
            if let ClientEvent::BufferReleased { commit_seq, .. } = ev {
                self.last_released_seq = Some(match self.last_released_seq {
                    Some(prev) => prev.max(commit_seq),
                    None => commit_seq,
                });
            }
        }
        self.reap_retired_buffers()?;
        Ok(shell_count)
    }

    /// Re-renders the status bar from the current [`ShellState`] into a free
    /// pool buffer and commits it to the server. Returns `Ok(false)` when both
    /// pool buffers are still held busy awaiting `Buffer.Released`.
    pub fn render_and_commit(&mut self, deadline: Option<MonoTime>) -> Result<bool, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::render_and_commit");
        self.ensure_pool_matches_state(deadline)?;
        let Some((slot, buf)) = self.select_free_buffer() else {
            return Ok(false);
        };
        let (width, height) = self.pool_size;
        {
            let pixels = self.session.buffer_pixels_mut(buf)?;
            self.renderer
                .render(&self.state, pixels)
                .map_err(ShellError::Render)?;
        }
        let mut damage = DamageRectList::new();
        let _ = damage.push(RawDamageRect::new(0, 0, width, height));
        let seq = self.session.commit(self.surface, buf, damage)?;
        self.last_commit_seq = Some(seq);
        self.next_buf = (slot + 1) % self.buffers.len();
        Ok(true)
    }

    /// Requests that the window policy activate and focus `view_id`.
    pub fn activate_view(
        &mut self,
        view_id: u64,
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        self.session
            .activate_view(self.manager, view_id, deadline)?;
        Ok(())
    }

    /// Activates the live view associated with `app_id`, returning `Ok(false)`
    /// when no live view is currently bound for `app_id`.
    pub fn activate_app(
        &mut self,
        app_id: &str,
        deadline: Option<MonoTime>,
    ) -> Result<bool, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::activate_app");
        let Some(view_id) = self.state.app_view_id(app_id) else {
            return Ok(false);
        };
        self.activate_view(view_id, deadline)?;
        Ok(true)
    }

    /// Requests stopping running jobs of `session_id` (`0` targets the
    /// foreground session).
    pub fn request_stop(
        &mut self,
        session_id: u64,
        scope: ShellStopScope,
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::request_stop");
        self.session
            .request_stop(self.manager, session_id, scope, deadline)?;
        Ok(())
    }

    /// Requests updating the shell surface's placement on the server.
    pub fn set_placement(
        &mut self,
        layer: ShellLayer,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::set_placement");
        if width == 0 || height == 0 {
            return Err(ShellError::InvalidDimensions);
        }
        self.session.set_shell_surface_placement(
            self.shell_surface,
            layer,
            x,
            y,
            width,
            height,
            deadline,
        )?;
        self.bar_y = y;
        self.state.set_surface_size(width, height);
        Ok(())
    }

    /// Registers a pending launch for `app_id` in [`ShellState`].
    pub fn register_launch(&mut self, app_id: impl Into<String>) {
        self.state.register_launch(app_id);
    }

    /// Binds `session_id` to a tracked `app_id` in [`ShellState`].
    pub fn bind_app_session(&mut self, app_id: &str, session_id: u64) -> bool {
        self.state.bind_app_session(app_id, session_id)
    }

    /// Marks a running `app_id` as unresponsive in [`ShellState`].
    pub fn mark_unresponsive(&mut self, app_id: &str) -> bool {
        self.state.mark_unresponsive(app_id)
    }

    /// Updates liveness state (`Running` <-> `Unresponsive`) for `app_id`.
    pub fn report_liveness(&mut self, app_id: &str, responsive: bool) -> bool {
        self.state.report_liveness(app_id, responsive)
    }

    /// Validates and applies a single status-area update to [`ShellState`].
    pub fn apply_status_update(
        &mut self,
        update: StatusAreaUpdate,
    ) -> Result<bool, StatusAreaError> {
        self.state.apply_status_update(update)
    }

    /// Drains up to [`crate::MAX_STATUS_UPDATES_PER_POLL`] queued status-area
    /// updates from `source` into [`ShellState`] with partial-drain error
    /// semantics (see [`ShellState::poll_status_source`]).
    pub fn poll_status_source<S: StatusSource>(
        &mut self,
        source: &mut S,
    ) -> Result<usize, StatusAreaError> {
        self.state.poll_status_source(source)
    }

    /// Enqueues a sanitized, bounded notification in [`ShellState`] without
    /// modifying focus or issuing any protocol activation/overlay requests.
    pub fn push_notification(
        &mut self,
        input: NotificationInput,
        timestamp: MonoTime,
    ) -> NoticePushOutcome {
        self.state.push_notification(input, timestamp)
    }

    /// Explicitly dismisses a queued notification by identifier in [`ShellState`].
    pub fn dismiss_notification(&mut self, id: u64) -> bool {
        self.state.dismiss_notification(id)
    }

    /// Dispatches a local non-trusted switch/stop entry action through
    /// [`ShellState::handle_action`] and issues the resulting `ShellManager`
    /// request when one is produced.
    ///
    /// If the resulting protocol request fails, the previous panel mode is
    /// restored so `self.state` suffers zero side effects on error.
    pub fn dispatch_action(
        &mut self,
        action: ShellAction,
        deadline: Option<MonoTime>,
    ) -> Result<ShellActionOutcome, ShellError> {
        let prev_panel_mode = self.state.panel_mode().clone();
        let outcome = self.state.handle_action(action);
        let rpc_result = match &outcome {
            ShellActionOutcome::None => Ok(()),
            ShellActionOutcome::ActivateView { view_id, .. } => {
                self.activate_view(*view_id, deadline)
            }
            ShellActionOutcome::RequestStop { session_id, .. } => {
                self.request_stop(*session_id, ShellStopScope::FocusedJobs, deadline)
            }
        };
        if let Err(err) = rpc_result {
            self.state.restore_panel_mode(prev_panel_mode);
            return Err(err);
        }
        Ok(outcome)
    }

    /// Opens the shell's interactive context menu on a `ShellSurface` v2
    /// `Overlay` positioned at `origin` (strictly below `bar_y`, never
    /// overlapping the server's `Layer::Trusted` strip) with `size`.
    pub fn open_context_menu(
        &mut self,
        profile: KeyMapProfile,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        if self.manager_version < 2 {
            return Err(ShellError::ExtensionUnavailable);
        }
        self.close_context_menu();
        self.close_system_dialog();
        let clamped_origin = (origin.0, origin.1.max(self.bar_y));
        let model = self.state.menu_model(profile);
        let menu = ActiveShellMenu::open(
            &mut self.session,
            self.manager,
            &mut self.renderer,
            model,
            profile,
            self.server_epoch,
            self.state.focus_gen(),
            clamped_origin,
            size,
            deadline,
        )?;
        self.active_menu = Some(menu);
        Ok(())
    }

    /// Steps the open shell context menu or its 1-level `Switch App` submenu
    /// for `command` (`MENU_PREV`, `MENU_NEXT`, `MENU_OPEN_SUBMENU`,
    /// `MENU_CLOSE_SUBMENU`, `MENU_ACTIVATE`, or `DISMISS_OVERLAY`), redrawing
    /// the overlay or executing the selected shell action.
    pub fn step_context_menu(
        &mut self,
        command: CommandId,
        deadline: Option<MonoTime>,
    ) -> Result<ShellMenuStep, ShellError> {
        let Some(menu) = self.active_menu.as_mut() else {
            return Ok(ShellMenuStep::Closed);
        };
        let outcome = menu.handle_nav(command);
        match outcome {
            MenuNavOutcome::Dismissed => {
                self.close_context_menu();
                Ok(ShellMenuStep::Closed)
            }
            MenuNavOutcome::Activate(_) => {
                let exec = menu.execute_selected(self.server_epoch, self.state.focus_gen());
                match exec {
                    Ok((cmd_id, label)) => {
                        self.close_context_menu();
                        let mut target_app = None;
                        if cmd_id == SWITCH_APP
                            || cmd_id == SWITCH_APP_CALC
                            || cmd_id == SWITCH_APP_NOTES
                        {
                            let app_id = if cmd_id == SWITCH_APP_CALC {
                                "calc".to_owned()
                            } else if cmd_id == SWITCH_APP_NOTES {
                                "notes".to_owned()
                            } else {
                                label.unwrap_or_default()
                            };
                            if app_id.is_empty() || !self.activate_app(&app_id, deadline)? {
                                return Ok(ShellMenuStep::Rejected(
                                    kosmo_sdk::kosmo_ui::MenuExecError::NotExecutable,
                                ));
                            }
                            target_app = Some(app_id);
                        } else if cmd_id == STOP_ACTIVE_APP {
                            if let Some(sid) = self.state.active_session()
                                && sid != 0
                            {
                                self.request_stop(sid, ShellStopScope::FocusedJobs, deadline)?;
                            } else {
                                return Ok(ShellMenuStep::Rejected(
                                    kosmo_sdk::kosmo_ui::MenuExecError::NotExecutable,
                                ));
                            }
                        } else if cmd_id == OPEN_ABOUT_DIALOG {
                            self.open_system_dialog(
                                "About Kosmo",
                                "System status and active session",
                                (60, self.bar_y.saturating_add(28)),
                                (360, 140),
                                deadline,
                            )?;
                        }
                        Ok(ShellMenuStep::Executed {
                            command: cmd_id,
                            target_app,
                        })
                    }
                    Err(err) => {
                        if matches!(
                            err,
                            kosmo_sdk::kosmo_ui::MenuExecError::StaleFocusGen { .. }
                        ) {
                            self.close_context_menu();
                        }
                        Ok(ShellMenuStep::Rejected(err))
                    }
                }
            }
            MenuNavOutcome::Moved
            | MenuNavOutcome::SubmenuOpened(_)
            | MenuNavOutcome::SubmenuClosed(_) => {
                let _ = menu.render_and_commit(&mut self.session, &mut self.renderer)?;
                Ok(ShellMenuStep::Updated)
            }
            MenuNavOutcome::Unchanged => {
                if command == DISMISS_OVERLAY || command == MENU_ACTIVATE {
                    self.close_context_menu();
                    Ok(ShellMenuStep::Closed)
                } else {
                    Ok(ShellMenuStep::Updated)
                }
            }
        }
    }

    /// Closes any open shell context menu overlay and reaps its server objects.
    pub fn close_context_menu(&mut self) {
        if let Some(menu) = self.active_menu.take() {
            menu.destroy(&mut self.session, &mut self.retired_buffers);
        }
    }

    /// Whether the shell currently displays an open context menu overlay.
    pub const fn has_open_menu(&self) -> bool {
        self.active_menu.is_some()
    }

    /// Borrows the active [`OpenMenu`] state when a shell context menu is open.
    pub fn open_menu(&self) -> Option<&OpenMenu> {
        self.active_menu.as_ref().map(ActiveShellMenu::open_menu)
    }

    /// Key-map profile of the active shell context menu, if any.
    pub fn open_menu_profile(&self) -> Option<KeyMapProfile> {
        self.active_menu.as_ref().map(ActiveShellMenu::profile)
    }

    /// Opens a capability-gated system modal dialog (`Dialog::system` /
    /// `Role::AlertDialog`) on a `ShellSurface` v2 `Overlay` strictly below
    /// `bar_y` (never obstructing `Layer::Trusted`).
    pub fn open_system_dialog(
        &mut self,
        title: &str,
        detail: &str,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        if self.manager_version < 2 {
            return Err(ShellError::ExtensionUnavailable);
        }
        self.close_context_menu();
        self.close_system_dialog();
        let clamped_origin = (origin.0, origin.1.max(self.bar_y));
        let dlg = ActiveShellDialog::open(
            &mut self.session,
            self.manager,
            &mut self.renderer,
            (self.state.output_width(), self.state.output_height()),
            title,
            detail,
            clamped_origin,
            size,
            deadline,
        )?;
        self.active_dialog = Some(dlg);
        Ok(())
    }

    /// Dispatches one keyboard event into the active modal system dialog's
    /// focus-trapped framework runtime, closing the overlay and revoking its
    /// `SystemDialogCap` upon confirmation or dismissal.
    pub fn dispatch_dialog_key(&mut self, event: KeyEvent) -> Result<ShellDialogStep, ShellError> {
        let Some(dlg) = self.active_dialog.as_mut() else {
            return Ok(ShellDialogStep::Dismissed);
        };
        let step = dlg.dispatch_key(&mut self.session, &mut self.renderer, event)?;
        if matches!(
            step,
            ShellDialogStep::Confirmed | ShellDialogStep::Dismissed
        ) {
            self.close_system_dialog();
        }
        Ok(step)
    }

    /// Closes any open shell system dialog overlay, exits its modal focus trap,
    /// revokes its `SystemDialogCap`, and destroys its server `ShellSurface`.
    pub fn close_system_dialog(&mut self) {
        if let Some(dlg) = self.active_dialog.take() {
            dlg.destroy(&mut self.session, &mut self.retired_buffers);
        }
    }

    /// Whether the shell currently displays an open system modal dialog.
    pub const fn has_open_dialog(&self) -> bool {
        self.active_dialog.is_some()
    }

    /// Focused button index (`0` = OK, `1` = Close) inside the active system dialog.
    pub fn dialog_focused_button(&self) -> Option<usize> {
        self.active_dialog
            .as_ref()
            .map(ActiveShellDialog::focused_button)
    }

    /// Most recent AccessKit update emitted by the active system dialog (`Role::AlertDialog`).
    pub fn dialog_accessibility(&self) -> Option<&TreeUpdate> {
        self.active_dialog
            .as_ref()
            .and_then(ActiveShellDialog::last_accessibility)
    }

    /// Origin `(x, y)` and size `(width, height)` of the currently active overlay, if any.
    pub fn active_overlay_rect(&self) -> Option<((u32, u32), (u32, u32))> {
        if let Some(menu) = self.active_menu.as_ref() {
            let ov = menu.overlay();
            return Some((ov.origin(), ov.size()));
        }
        if let Some(dlg) = self.active_dialog.as_ref() {
            let ov = dlg.overlay();
            return Some((ov.origin(), ov.size()));
        }
        None
    }

    /// Borrows the current shell view model.
    pub const fn state(&self) -> &ShellState {
        &self.state
    }

    #[cfg(test)]
    pub(crate) fn state_mut(&mut self) -> &mut ShellState {
        &mut self.state
    }

    /// Canonical multi-line view model record of the current shell state.
    pub fn record(&self) -> Vec<String> {
        self.state.record()
    }

    /// Canonical newline-terminated view model record text.
    pub fn record_text(&self) -> String {
        self.state.record_text()
    }

    /// Borrows the underlying display protocol [`ClientSession`].
    pub const fn session(&self) -> &ClientSession<T> {
        &self.session
    }

    /// Mutably borrows the underlying display protocol [`ClientSession`].
    pub const fn session_mut(&mut self) -> &mut ClientSession<T> {
        &mut self.session
    }

    /// `ShellManager` object identifier bound by this client.
    pub const fn manager(&self) -> ObjectId {
        self.manager
    }

    /// Underlying `Surface` object identifier of the status bar.
    pub const fn surface(&self) -> ObjectId {
        self.surface
    }

    /// `ShellSurface` role object identifier of the status bar.
    pub const fn shell_surface(&self) -> ObjectId {
        self.shell_surface
    }

    /// Sequence number of the most recent status-bar commit, if any.
    pub const fn last_commit_seq(&self) -> Option<u64> {
        self.last_commit_seq
    }

    /// Highest commit sequence number confirmed released by `Buffer.Released`.
    pub const fn last_released_seq(&self) -> Option<u64> {
        self.last_released_seq
    }

    /// Whether the most recent status-bar and overlay commits have been released by the server.
    pub fn is_commit_released(&self) -> bool {
        let latest = [
            self.last_commit_seq,
            self.active_menu
                .as_ref()
                .and_then(|m| m.overlay().last_commit_seq()),
            self.active_dialog
                .as_ref()
                .and_then(|d| d.overlay().last_commit_seq()),
        ]
        .into_iter()
        .flatten()
        .max();
        match (latest, self.last_released_seq) {
            (Some(committed), Some(released)) => released >= committed,
            (None, _) => true,
            (Some(_), None) => false,
        }
    }

    fn select_free_buffer(&self) -> Option<(usize, ObjectId)> {
        for offset in 0..self.buffers.len() {
            let idx = (self.next_buf + offset) % self.buffers.len();
            let id = self.buffers[idx];
            if !self.session.is_buffer_busy(id) {
                return Some((idx, id));
            }
        }
        None
    }

    fn ensure_pool_matches_state(&mut self, deadline: Option<MonoTime>) -> Result<(), ShellError> {
        let target = (self.state.surface_width(), self.state.surface_height());
        if target.0 == 0 || target.1 == 0 {
            return Err(ShellError::InvalidDimensions);
        }
        if self.pool_size == target {
            return Ok(());
        }
        self.reap_retired_buffers()?;
        let new_buffers = allocate_pool(&mut self.session, target.0, target.1, deadline)?;
        let old_buffers = self.buffers;
        self.buffers = new_buffers;
        self.pool_size = target;
        self.next_buf = 0;
        self.retired_buffers.extend(old_buffers);
        self.reap_retired_buffers()?;
        Ok(())
    }

    fn reap_retired_buffers(&mut self) -> Result<(), ShellError> {
        let mut still_busy = Vec::new();
        let mut iter = std::mem::take(&mut self.retired_buffers).into_iter();
        while let Some(buf) = iter.next() {
            if self.session.is_buffer_busy(buf) {
                still_busy.push(buf);
            } else if let Err(err) = self.session.destroy_buffer(buf) {
                still_busy.push(buf);
                still_busy.extend(iter);
                self.retired_buffers = still_busy;
                return Err(err.into());
            }
        }
        self.retired_buffers = still_busy;
        Ok(())
    }
}

fn is_foreign_configure(shell_surface: ObjectId, ev: &ShellExtensionEvent) -> bool {
    matches!(
        ev,
        ShellExtensionEvent::Configure {
            shell_surface: ev_surface,
            ..
        } if *ev_surface != shell_surface
    )
}

pub(crate) fn allocate_pool<T: ClientTransport>(
    session: &mut ClientSession<T>,
    width: u32,
    height: u32,
    deadline: Option<MonoTime>,
) -> Result<[ObjectId; 2], ShellError> {
    let stride = width.checked_mul(4).ok_or(ShellError::InvalidDimensions)?;
    let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
        .map_err(|_| ShellError::InvalidDimensions)?;
    let b0 = session.create_buffer(desc, deadline)?;
    let b1 = match session.create_buffer(desc, deadline) {
        Ok(id) => id,
        Err(err) => {
            let _ = session.destroy_buffer(b0);
            return Err(err.into());
        }
    };
    Ok([b0, b1])
}
