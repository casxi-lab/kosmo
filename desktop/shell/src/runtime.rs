//! Privileged shell client runtime over any [`ClientTransport`].

use std::collections::VecDeque;
use std::fmt;

use kosmo_client::{
    CallError, ClientError, ClientEvent, ClientSession, ClientTransport, DamageRectList,
    InterfaceId, ObjectId, OutputTransform, RawDamageRect, ReconnectError, ReconnectLoop,
    ReconnectOutcome, ReconnectPolicy, ReplyStatus, SHELL_MANAGER_VERSION, ShellExtensionEvent,
    ShellLayer, ShellStopScope, ShellSurfaceRole, TransportError,
};
use kosmo_sdk::kosmo_platform::Stamp;
use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
use kosmo_sdk::kosmo_types::{BufferDesc, Epoch, FocusGen, KeyEvent, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    Appearance, CYCLE_FONT_TIER, CommandId, DISMISS_OVERLAY, KeyMapProfile, MENU_ACTIVATE,
    MenuExecError, MenuNavOutcome, OpenMenu, OpenPalette, TOGGLE_HIGH_CONTRAST,
};

use crate::model::{
    ADD_LOGICAL_OUTPUT, MAX_LOGICAL_OUTPUTS, OPEN_ABOUT_DIALOG, REMOVE_LOGICAL_OUTPUT,
    STOP_ACTIVE_APP, SWITCH_APP, SWITCH_APP_CALC, SWITCH_APP_NOTES, ShellAction,
    ShellActionOutcome, ShellState,
};
use crate::notifications::{NoticePushOutcome, NotificationInput};
use crate::overlay::{
    ActiveShellDialog, ActiveShellMenu, ActiveShellPalette, OverlaySurface, ShellDialogStep,
    ShellMenuStep, ShellPaletteStep,
};
use crate::status_area::{StatusAreaError, StatusAreaUpdate, StatusSource};
use crate::view::{
    ShellRenderer, preferred_menu_size, preferred_system_dialog_size,
    status_bar_height_for_appearance,
};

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
    output_global: Option<ObjectId>,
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
    active_palette: Option<ActiveShellPalette>,
    active_dialog: Option<ActiveShellDialog>,
    last_menu_step: Option<ShellMenuStep>,
    last_palette_step: Option<ShellPaletteStep>,
    last_dialog_step: Option<ShellDialogStep>,
    pending_core_events: VecDeque<ClientEvent>,
    total_overlay_focus_ins: u64,
    total_overlay_server_keys: u64,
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
        let output_global = if manager_ver >= 2 && welcome.has_output().is_some() {
            Some(session.bind_output(deadline)?)
        } else {
            None
        };
        if manager_ver >= 2
            && welcome
                .interfaces
                .as_slice()
                .iter()
                .any(|offer| offer.interface == InterfaceId::Seat)
        {
            let seat_ver = if welcome.session_version >= 2 { 2 } else { 1 };
            let seat_id = session.bind_global(InterfaceId::Seat, seat_ver, deadline)?;
            let _ = session.get_keyboard(seat_id, deadline)?;
        }
        let surface = session.create_surface(deadline)?;
        let shell_surface = session.create_shell_surface(
            manager,
            surface,
            ShellSurfaceRole::StatusBar,
            deadline,
        )?;

        let mut state = ShellState::new(welcome.output_width, welcome.output_height);
        if output_global.is_some() {
            state.mark_output_snapshot_pending();
        }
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
        while let Some(ev) = session.pop_event() {
            let _ = state.apply_output_event(&ev);
        }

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
            output_global,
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
            active_palette: None,
            active_dialog: None,
            last_menu_step: None,
            last_palette_step: None,
            last_dialog_step: None,
            pending_core_events: VecDeque::new(),
            total_overlay_focus_ins: 0,
            total_overlay_server_keys: 0,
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
            output_global: Option<ObjectId>,
            server_epoch: Epoch,
            surface: ObjectId,
            shell_surface: ObjectId,
            initial_events: Vec<ShellExtensionEvent>,
            initial_output_events: Vec<ClientEvent>,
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
            let output_global = if manager_ver >= 2 && welcome.has_output().is_some() {
                Some(new_session.bind_output(deadline)?)
            } else {
                None
            };
            if manager_ver >= 2
                && welcome
                    .interfaces
                    .as_slice()
                    .iter()
                    .any(|offer| offer.interface == InterfaceId::Seat)
            {
                let seat_ver = if welcome.session_version >= 2 { 2 } else { 1 };
                let seat_id = new_session.bind_global(InterfaceId::Seat, seat_ver, deadline)?;
                let _ = new_session.get_keyboard(seat_id, deadline)?;
            }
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
            let mut initial_output_events = Vec::new();
            while let Some(ev) = new_session.pop_event() {
                if matches!(
                    ev,
                    ClientEvent::OutputGeometry { .. }
                        | ClientEvent::OutputModeChanged { .. }
                        | ClientEvent::OutputRemoved { .. }
                        | ClientEvent::OutputDone { .. }
                ) {
                    initial_output_events.push(ev);
                }
            }

            if pool_w == 0 || pool_h == 0 {
                return Err(ShellError::InvalidDimensions);
            }
            let buffers = allocate_pool(&mut new_session, pool_w, pool_h, deadline)?;
            Ok(ReconnectSetup {
                manager,
                manager_version: manager_ver,
                output_global,
                server_epoch: welcome.epoch,
                surface,
                shell_surface,
                initial_events,
                initial_output_events,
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
            output_global,
            server_epoch,
            surface,
            shell_surface,
            initial_events,
            initial_output_events,
            pool_size,
            buffers,
        } = setup_result?;

        // Commit state and session swap atomically only after all setup succeeded.
        // Dropping the old session immediately unmaps the previous epoch's SHM pool.
        self.state.on_server_reconnected();
        if output_global.is_some() {
            self.state.mark_output_snapshot_pending();
        }
        for ev in initial_events {
            self.state.apply_extension_event(ev);
        }
        for ev in &initial_output_events {
            let _ = self.state.apply_output_event(ev);
        }
        self.session = new_session;
        self.manager = manager;
        self.manager_version = manager_version;
        self.output_global = output_global;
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
        self.active_palette = None;
        self.active_dialog = None;
        self.last_menu_step = None;
        self.last_palette_step = None;
        self.last_dialog_step = None;
        self.pending_core_events.clear();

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
        if self.state.focus_gen() != prev_focus_gen {
            if let Some(menu) = self.active_menu.as_mut()
                && menu
                    .overlay()
                    .server_view_id()
                    .is_none_or(|ov| self.state.overlay_focus() != Some(ov))
                && menu.sync_focus(self.server_epoch, self.state.focus_gen())
            {
                self.close_context_menu();
            }
            if let Some(palette) = self.active_palette.as_mut()
                && palette
                    .overlay()
                    .server_view_id()
                    .is_none_or(|ov| self.state.overlay_focus() != Some(ov))
                && palette.sync_focus(self.server_epoch, self.state.focus_gen())
            {
                self.close_command_palette();
            }
        }
        while let Some(ev) = self.session.pop_event() {
            self.pending_core_events.push_back(ev);
        }
        while let Some(ev) = self.pending_core_events.pop_front() {
            match ev {
                ClientEvent::BufferReleased { commit_seq, .. } => {
                    self.last_released_seq = Some(match self.last_released_seq {
                        Some(prev) => prev.max(commit_seq),
                        None => commit_seq,
                    });
                }
                ClientEvent::KeyboardEnter {
                    surface,
                    epoch,
                    focus_gen,
                } => {
                    let stamp = Stamp::new(epoch, focus_gen);
                    if let Some(palette) = self.active_palette.as_mut()
                        && palette.overlay().surface() == surface
                    {
                        self.total_overlay_focus_ins =
                            self.total_overlay_focus_ins.saturating_add(1);
                        palette.on_server_focus(
                            &mut self.session,
                            &mut self.renderer,
                            self.state.appearance(),
                            true,
                            stamp,
                        )?;
                    } else if let Some(dlg) = self.active_dialog.as_mut()
                        && dlg.overlay().surface() == surface
                    {
                        self.total_overlay_focus_ins =
                            self.total_overlay_focus_ins.saturating_add(1);
                        dlg.on_server_focus(true, stamp);
                    } else if let Some(menu) = self.active_menu.as_mut()
                        && menu.overlay().surface() == surface
                    {
                        self.total_overlay_focus_ins =
                            self.total_overlay_focus_ins.saturating_add(1);
                        menu.on_server_focus(true);
                    }
                }
                ClientEvent::KeyboardLeave {
                    surface,
                    epoch,
                    focus_gen,
                } => {
                    let stamp = Stamp::new(epoch, focus_gen);
                    if let Some(palette) = self.active_palette.as_mut()
                        && palette.overlay().surface() == surface
                    {
                        palette.on_server_focus(
                            &mut self.session,
                            &mut self.renderer,
                            self.state.appearance(),
                            false,
                            stamp,
                        )?;
                    } else if let Some(dlg) = self.active_dialog.as_mut()
                        && dlg.overlay().surface() == surface
                    {
                        dlg.on_server_focus(false, stamp);
                    } else if let Some(menu) = self.active_menu.as_mut()
                        && menu.overlay().surface() == surface
                    {
                        menu.on_server_focus(false);
                    }
                }
                ClientEvent::KeyboardKey { surface, event, .. }
                | ClientEvent::KeyboardKeyV2 { surface, event, .. } => {
                    if self
                        .active_palette
                        .as_ref()
                        .is_some_and(|p| p.overlay().surface() == surface)
                    {
                        self.total_overlay_server_keys =
                            self.total_overlay_server_keys.saturating_add(1);
                        if let Some(palette) = self.active_palette.as_mut() {
                            palette.note_server_key();
                        }
                        let step = self.step_command_palette_key(event, None)?;
                        self.last_palette_step = Some(step);
                    } else if self
                        .active_dialog
                        .as_ref()
                        .is_some_and(|d| d.overlay().surface() == surface)
                    {
                        self.total_overlay_server_keys =
                            self.total_overlay_server_keys.saturating_add(1);
                        if let Some(dlg) = self.active_dialog.as_mut() {
                            dlg.note_server_key();
                        }
                        let step = self.dispatch_dialog_key(event)?;
                        self.last_dialog_step = Some(step);
                    } else if self
                        .active_menu
                        .as_ref()
                        .is_some_and(|m| m.overlay().surface() == surface)
                    {
                        self.total_overlay_server_keys =
                            self.total_overlay_server_keys.saturating_add(1);
                        let resolved = if let Some(menu) = self.active_menu.as_mut() {
                            menu.note_server_key();
                            menu.resolve_key(event)
                        } else {
                            None
                        };
                        if let Some(cmd) = resolved {
                            let step = self.step_context_menu(cmd, None)?;
                            self.last_menu_step = Some(step);
                        }
                    }
                }
                ev @ (ClientEvent::OutputGeometry { .. }
                | ClientEvent::OutputModeChanged { .. }
                | ClientEvent::OutputRemoved { .. }
                | ClientEvent::OutputDone { .. }) => {
                    let _ = self.state.apply_output_event(&ev);
                }
                _ => {}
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

    /// Requests creating a secondary logical output via `ShellManager.AddLogicalOutput` (`v2`).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors ShellManager.AddLogicalOutput wire arguments directly"
    )]
    pub fn add_logical_output(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
        deadline: Option<MonoTime>,
    ) -> Result<u32, ShellError> {
        if self.manager_version < 2 {
            return Err(ShellError::ExtensionUnavailable);
        }
        let output_id = self.session.add_logical_output(
            self.manager,
            x,
            y,
            width,
            height,
            transform,
            scale_num,
            scale_den,
            deadline,
        )?;
        Ok(output_id)
    }

    /// Requests removing a non-primary logical output via `ShellManager.RemoveLogicalOutput` (`v2`).
    pub fn remove_logical_output(
        &mut self,
        output_id: u32,
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        if self.manager_version < 2 {
            return Err(ShellError::ExtensionUnavailable);
        }
        self.session
            .remove_logical_output(self.manager, output_id, deadline)?;
        Ok(())
    }

    /// Bound `InterfaceId::Output` global handle, if subscribed on a v2 server.
    pub const fn output_global(&self) -> Option<ObjectId> {
        self.output_global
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

    /// Toggles the shell's high-contrast appearance mode and commits an
    /// updated status-bar frame.
    pub fn toggle_high_contrast(
        &mut self,
        deadline: Option<MonoTime>,
    ) -> Result<Appearance, ShellError> {
        let next = self.state.toggle_high_contrast();
        let _ = self.render_and_commit(deadline)?;
        Ok(next)
    }

    /// Advances the shell's font-size scaling tier, resizes the status bar
    /// cleanly for the new tier so zero text overflows, and commits an updated
    /// status-bar frame.
    pub fn cycle_font_tier(
        &mut self,
        deadline: Option<MonoTime>,
    ) -> Result<Appearance, ShellError> {
        let next = self.state.cycle_font_tier();
        let target_h = status_bar_height_for_appearance(next, self.state.output_height());
        if target_h != self.state.surface_height() {
            let width = self.state.surface_width();
            self.set_placement(ShellLayer::Shell, 0, self.bar_y, width, target_h, deadline)?;
        }
        let _ = self.render_and_commit(deadline)?;
        Ok(next)
    }

    /// Whether the most recently rendered status-bar frame reported any layout overflow.
    pub const fn last_status_overflow(&self) -> bool {
        self.renderer.last_status_overflow()
    }

    fn open_focused_overlay(
        &mut self,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<(OverlaySurface, Stamp, bool), ShellError> {
        let clamped_origin = (origin.0, origin.1.max(self.bar_y));
        let (overlay, captured) = OverlaySurface::open(
            &mut self.session,
            self.manager,
            clamped_origin,
            size,
            deadline,
        )?;
        for ev in captured {
            if !is_foreign_configure(self.shell_surface, &ev) {
                self.state.apply_extension_event(ev);
            }
        }
        let mut server_focused = false;
        let mut enter_stamp = None;
        if let Some(view_id) = overlay.server_view_id() {
            self.state.register_shell_overlay_view(view_id);
            if let Err(err) = self.session.focus_view(self.manager, view_id, deadline) {
                overlay.destroy(&mut self.session, &mut self.retired_buffers);
                return Err(err.into());
            }
            let _ = self.session.drain_events();
            while let Some(ev) = self.session.pop_shell_event() {
                if !is_foreign_configure(self.shell_surface, &ev) {
                    self.state.apply_extension_event(ev);
                }
            }
            while let Some(ev) = self.session.pop_event() {
                match ev {
                    ClientEvent::BufferReleased { commit_seq, .. } => {
                        self.last_released_seq = Some(match self.last_released_seq {
                            Some(prev) => prev.max(commit_seq),
                            None => commit_seq,
                        });
                    }
                    ClientEvent::KeyboardEnter {
                        surface,
                        epoch,
                        focus_gen,
                    } if surface == overlay.surface() => {
                        server_focused = true;
                        enter_stamp = Some(Stamp::new(epoch, focus_gen));
                        self.total_overlay_focus_ins =
                            self.total_overlay_focus_ins.saturating_add(1);
                    }
                    other => self.pending_core_events.push_back(other),
                }
            }
        }
        let stamp = enter_stamp.unwrap_or_else(|| {
            Stamp::new(
                self.server_epoch,
                FocusGen::new(self.state.focus_gen().max(1)),
            )
        });
        Ok((overlay, stamp, server_focused))
    }

    fn execute_shell_command(
        &mut self,
        cmd_id: CommandId,
        label: Option<String>,
        opener_session: Option<u64>,
        deadline: Option<MonoTime>,
    ) -> Result<Result<Option<String>, MenuExecError>, ShellError> {
        let mut target_app = None;
        if cmd_id == SWITCH_APP || cmd_id == SWITCH_APP_CALC || cmd_id == SWITCH_APP_NOTES {
            let app_id = if cmd_id == SWITCH_APP_CALC {
                "calc".to_owned()
            } else if cmd_id == SWITCH_APP_NOTES {
                "notes".to_owned()
            } else {
                label.unwrap_or_default()
            };
            if app_id.is_empty() || !self.activate_app(&app_id, deadline)? {
                return Ok(Err(MenuExecError::NotExecutable));
            }
            target_app = Some(app_id);
        } else if cmd_id == STOP_ACTIVE_APP {
            let target_sid = opener_session.or(self.state.active_session());
            if let Some(sid) = target_sid
                && sid != 0
            {
                self.request_stop(sid, ShellStopScope::FocusedJobs, deadline)?;
            } else {
                return Ok(Err(MenuExecError::NotExecutable));
            }
        } else if cmd_id == OPEN_ABOUT_DIALOG {
            self.open_system_dialog(
                "About Kosmo",
                "System status and active session",
                (60, self.bar_y.saturating_add(28)),
                (360, 140),
                deadline,
            )?;
        } else if cmd_id == TOGGLE_HIGH_CONTRAST {
            let _ = self.toggle_high_contrast(deadline)?;
        } else if cmd_id == CYCLE_FONT_TIER {
            let _ = self.cycle_font_tier(deadline)?;
        } else if cmd_id == ADD_LOGICAL_OUTPUT || cmd_id == REMOVE_LOGICAL_OUTPUT {
            return self.execute_output_command(cmd_id, deadline);
        }
        Ok(Ok(target_app))
    }

    fn execute_output_command(
        &mut self,
        cmd_id: CommandId,
        deadline: Option<MonoTime>,
    ) -> Result<Result<Option<String>, MenuExecError>, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::execute_output_command");
        if cmd_id == ADD_LOGICAL_OUTPUT {
            if self.state.output_count() >= MAX_LOGICAL_OUTPUTS {
                return Ok(Err(MenuExecError::Disabled(ADD_LOGICAL_OUTPUT)));
            }
            let (x, y, width, height) = self.state.next_logical_output_geometry();
            match self.add_logical_output(
                x,
                y,
                width,
                height,
                OutputTransform::Normal,
                1,
                1,
                deadline,
            ) {
                Ok(_) => Ok(Ok(None)),
                Err(ShellError::Client(ClientError::CallRejected {
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    ..
                })) => Ok(Err(MenuExecError::Disabled(ADD_LOGICAL_OUTPUT))),
                Err(ShellError::Client(ClientError::CallRejected { .. })) => {
                    Ok(Err(MenuExecError::NotExecutable))
                }
                Err(err) => Err(err),
            }
        } else {
            let Some(target_id) = self.state.highest_removable_output_id() else {
                return Ok(Err(MenuExecError::Disabled(REMOVE_LOGICAL_OUTPUT)));
            };
            match self.remove_logical_output(target_id, deadline) {
                Ok(()) => Ok(Ok(None)),
                Err(ShellError::Client(ClientError::CallRejected {
                    status: ReplyStatus::Error(CallError::QuotaExceeded),
                    ..
                })) => Ok(Err(MenuExecError::Disabled(REMOVE_LOGICAL_OUTPUT))),
                Err(ShellError::Client(ClientError::CallRejected { .. })) => {
                    Ok(Err(MenuExecError::NotExecutable))
                }
                Err(err) => Err(err),
            }
        }
    }

    /// Opens the shell's interactive context menu on a `ShellSurface` v2
    /// `Overlay` positioned at `origin` (strictly below `bar_y`, never
    /// overlapping the server's `Layer::Trusted` strip) with `size`, and
    /// requests server-side focus for the overlay.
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
        let opener_session = self.state.active_session();
        let model = self.state.menu_model(profile);
        let out_size = (self.state.output_width(), self.state.output_height());
        let scaled_size = preferred_menu_size(self.state.appearance(), size, out_size, self.bar_y);
        let clamped_origin = (
            origin.0.min(out_size.0.saturating_sub(scaled_size.0)),
            origin
                .1
                .max(self.bar_y)
                .min(out_size.1.saturating_sub(scaled_size.1)),
        );
        let (overlay, _stamp, server_focused) =
            self.open_focused_overlay(clamped_origin, scaled_size, deadline)?;
        let menu = ActiveShellMenu::from_overlay(
            overlay,
            &mut self.session,
            &mut self.renderer,
            model,
            profile,
            self.state.appearance(),
            opener_session,
            self.server_epoch,
            self.state.focus_gen(),
            server_focused,
        )?;
        self.close_context_menu();
        self.close_command_palette();
        self.close_system_dialog();
        self.active_menu = Some(menu);
        self.last_menu_step = Some(ShellMenuStep::Updated);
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
                let opener_session = menu.opener_session();
                let exec = menu.execute_selected(self.server_epoch, self.state.focus_gen());
                match exec {
                    Ok((cmd_id, label)) => {
                        let keep_overlay_until_after_exec = cmd_id == OPEN_ABOUT_DIALOG
                            || cmd_id == SWITCH_APP
                            || cmd_id == SWITCH_APP_CALC
                            || cmd_id == SWITCH_APP_NOTES;
                        if keep_overlay_until_after_exec {
                            let res = self.execute_shell_command(
                                cmd_id,
                                label,
                                opener_session,
                                deadline,
                            )?;
                            if cmd_id != OPEN_ABOUT_DIALOG {
                                self.close_context_menu();
                            }
                            match res {
                                Ok(target_app) => Ok(ShellMenuStep::Executed {
                                    command: cmd_id,
                                    target_app,
                                }),
                                Err(err) => Ok(ShellMenuStep::Rejected(err)),
                            }
                        } else {
                            self.close_context_menu();
                            match self.execute_shell_command(
                                cmd_id,
                                label,
                                opener_session,
                                deadline,
                            )? {
                                Ok(target_app) => Ok(ShellMenuStep::Executed {
                                    command: cmd_id,
                                    target_app,
                                }),
                                Err(err) => Ok(ShellMenuStep::Rejected(err)),
                            }
                        }
                    }
                    Err(err) => {
                        if matches!(err, MenuExecError::StaleFocusGen { .. }) {
                            self.close_context_menu();
                        }
                        Ok(ShellMenuStep::Rejected(err))
                    }
                }
            }
            MenuNavOutcome::Moved
            | MenuNavOutcome::SubmenuOpened(_)
            | MenuNavOutcome::SubmenuClosed(_) => {
                let appearance = self.state.appearance();
                let _ =
                    menu.render_and_commit(&mut self.session, &mut self.renderer, appearance)?;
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

    /// Most recent outcome from stepping the shell context menu.
    pub const fn last_menu_step(&self) -> Option<&ShellMenuStep> {
        self.last_menu_step.as_ref()
    }

    /// Whether the active context menu currently holds server-side keyboard focus.
    pub fn menu_server_focused(&self) -> bool {
        self.active_menu
            .as_ref()
            .is_some_and(ActiveShellMenu::server_focused)
    }

    /// Number of server-routed key events delivered to the active context menu.
    pub fn menu_server_keys_received(&self) -> u64 {
        self.active_menu
            .as_ref()
            .map_or(0, ActiveShellMenu::server_keys_received)
    }

    /// Whether the active context menu reported any layout overflow.
    pub fn menu_layout_overflow(&self) -> bool {
        self.active_menu
            .as_ref()
            .is_some_and(ActiveShellMenu::last_layout_overflow)
    }

    /// Rendered vertical pixel range `(y_top, y_bottom)` of the selected row
    /// inside the active context menu (or open submenu) overlay surface.
    pub fn menu_selected_row_y_range(&self) -> Option<(i32, i32)> {
        self.active_menu
            .as_ref()
            .and_then(ActiveShellMenu::last_selected_y_range)
    }

    /// Whether the active context menu's open submenu is laid out side-by-side
    /// to the right of the main menu pane (`None` when no submenu is open).
    pub fn menu_submenu_is_side_by_side(&self) -> Option<bool> {
        self.active_menu
            .as_ref()
            .and_then(ActiveShellMenu::last_submenu_side_by_side)
    }

    /// Opens the shell's interactive command palette on a `ShellSurface` v2
    /// `Overlay` strictly below `bar_y` and requests real server-side keyboard
    /// focus via `ShellManager.FocusView`.
    pub fn open_command_palette(
        &mut self,
        profile: KeyMapProfile,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<(), ShellError> {
        if self.manager_version < 2 {
            return Err(ShellError::ExtensionUnavailable);
        }
        let opener_session = self.state.active_session();
        let model = self.state.palette_model(profile);
        let (overlay, stamp, server_focused) = self.open_focused_overlay(origin, size, deadline)?;
        let palette = ActiveShellPalette::from_overlay(
            overlay,
            &mut self.session,
            &mut self.renderer,
            model,
            profile,
            self.state.appearance(),
            self.state.locale(),
            opener_session,
            stamp,
            server_focused,
        )?;
        self.close_context_menu();
        self.close_command_palette();
        self.close_system_dialog();
        self.active_palette = Some(palette);
        self.last_palette_step = Some(ShellPaletteStep::Updated);
        Ok(())
    }

    /// Dispatches one keyboard event into the active shell command palette's
    /// framework runtime, updating query/selection pixels or executing the
    /// highlighted command and closing the overlay.
    pub fn step_command_palette_key(
        &mut self,
        event: KeyEvent,
        deadline: Option<MonoTime>,
    ) -> Result<ShellPaletteStep, ShellError> {
        let Some(palette) = self.active_palette.as_mut() else {
            return Ok(ShellPaletteStep::Closed);
        };
        let opener_session = palette.opener_session();
        let appearance = self.state.appearance();
        let step = palette.dispatch_key(
            &mut self.session,
            &mut self.renderer,
            appearance,
            self.server_epoch,
            self.state.focus_gen(),
            event,
        )?;
        match step {
            ShellPaletteStep::Updated => Ok(ShellPaletteStep::Updated),
            ShellPaletteStep::Closed => {
                self.close_command_palette();
                Ok(ShellPaletteStep::Closed)
            }
            ShellPaletteStep::Executed {
                command,
                target_app,
            } => {
                let keep_overlay_until_after_exec = command == OPEN_ABOUT_DIALOG
                    || command == SWITCH_APP
                    || command == SWITCH_APP_CALC
                    || command == SWITCH_APP_NOTES;
                if keep_overlay_until_after_exec {
                    let res =
                        self.execute_shell_command(command, target_app, opener_session, deadline)?;
                    if command != OPEN_ABOUT_DIALOG {
                        self.close_command_palette();
                    }
                    match res {
                        Ok(resolved_app) => Ok(ShellPaletteStep::Executed {
                            command,
                            target_app: resolved_app,
                        }),
                        Err(err) => Ok(ShellPaletteStep::Rejected(err)),
                    }
                } else {
                    self.close_command_palette();
                    match self.execute_shell_command(
                        command,
                        target_app,
                        opener_session,
                        deadline,
                    )? {
                        Ok(resolved_app) => Ok(ShellPaletteStep::Executed {
                            command,
                            target_app: resolved_app,
                        }),
                        Err(err) => Ok(ShellPaletteStep::Rejected(err)),
                    }
                }
            }
            ShellPaletteStep::Rejected(err) => {
                if matches!(err, MenuExecError::StaleFocusGen { .. }) {
                    self.close_command_palette();
                }
                Ok(ShellPaletteStep::Rejected(err))
            }
        }
    }

    /// Closes any open shell command palette overlay and reaps its server objects.
    pub fn close_command_palette(&mut self) {
        if let Some(palette) = self.active_palette.take() {
            palette.destroy(&mut self.session, &mut self.retired_buffers);
        }
    }

    /// Whether the shell currently displays an open command palette overlay.
    pub const fn has_open_palette(&self) -> bool {
        self.active_palette.is_some()
    }

    /// Borrows the active [`OpenPalette`] state when the command palette is open.
    pub fn open_palette(&self) -> Option<&OpenPalette> {
        self.active_palette
            .as_ref()
            .map(ActiveShellPalette::open_palette)
    }

    /// Current query text of the active shell command palette, if open.
    pub fn palette_query(&self) -> Option<&str> {
        self.active_palette
            .as_ref()
            .map(ActiveShellPalette::query_text)
    }

    /// Key-map profile of the active shell command palette, if open.
    pub fn open_palette_profile(&self) -> Option<KeyMapProfile> {
        self.active_palette
            .as_ref()
            .map(ActiveShellPalette::profile)
    }

    /// Most recent outcome from stepping the shell command palette.
    pub const fn last_palette_step(&self) -> Option<&ShellPaletteStep> {
        self.last_palette_step.as_ref()
    }

    /// Most recent outcome from stepping the shell system modal dialog.
    pub const fn last_dialog_step(&self) -> Option<&ShellDialogStep> {
        self.last_dialog_step.as_ref()
    }

    /// Whether the active command palette currently holds server-side keyboard focus.
    pub fn palette_server_focused(&self) -> bool {
        self.active_palette
            .as_ref()
            .is_some_and(ActiveShellPalette::server_focused)
    }

    /// Number of server-routed key events delivered to the active command palette.
    pub fn palette_server_keys_received(&self) -> u64 {
        self.active_palette
            .as_ref()
            .map_or(0, ActiveShellPalette::server_keys_received)
    }

    /// Whether the active command palette reported any layout overflow.
    pub fn palette_layout_overflow(&self) -> bool {
        self.active_palette
            .as_ref()
            .is_some_and(ActiveShellPalette::last_layout_overflow)
    }

    /// Most recent AccessKit update emitted by the active shell command palette.
    pub fn palette_accessibility(&self) -> Option<&TreeUpdate> {
        self.active_palette
            .as_ref()
            .and_then(ActiveShellPalette::last_accessibility)
    }

    /// Total number of server `KeyboardEnter` focus-in events received across
    /// all interactive shell overlays opened by this client.
    pub const fn total_overlay_focus_ins(&self) -> u64 {
        self.total_overlay_focus_ins
    }

    /// Total number of server-routed key events received across all interactive
    /// shell overlays opened by this client.
    pub const fn total_overlay_server_keys(&self) -> u64 {
        self.total_overlay_server_keys
    }

    /// Opens a capability-gated system modal dialog (`Dialog::system` /
    /// `Role::AlertDialog`) on a `ShellSurface` v2 `Overlay` strictly below
    /// `bar_y` (never obstructing `Layer::Trusted`) and transfers server focus
    /// to it before tearing down any prior shell overlay so the server keeps
    /// the original application opener across overlay-to-overlay handoffs.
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
        let out_size = (self.state.output_width(), self.state.output_height());
        let scaled_size =
            preferred_system_dialog_size(self.state.appearance(), size, out_size, self.bar_y);
        let clamped_origin = (
            origin.0.min(out_size.0.saturating_sub(scaled_size.0)),
            origin
                .1
                .max(self.bar_y)
                .min(out_size.1.saturating_sub(scaled_size.1)),
        );
        let (overlay, stamp, server_focused) =
            self.open_focused_overlay(clamped_origin, scaled_size, deadline)?;
        let dlg = ActiveShellDialog::from_overlay(
            overlay,
            &mut self.session,
            &mut self.renderer,
            out_size,
            self.state.appearance(),
            title,
            detail,
            stamp,
            server_focused,
        )?;
        self.close_context_menu();
        self.close_command_palette();
        self.close_system_dialog();
        self.active_dialog = Some(dlg);
        self.last_dialog_step = Some(ShellDialogStep::Active { focused_button: 0 });
        Ok(())
    }

    /// Dispatches one keyboard event into the active modal system dialog's
    /// focus-trapped framework runtime, closing the overlay and revoking its
    /// `SystemDialogCap` upon confirmation or dismissal.
    pub fn dispatch_dialog_key(&mut self, event: KeyEvent) -> Result<ShellDialogStep, ShellError> {
        let Some(dlg) = self.active_dialog.as_mut() else {
            return Ok(ShellDialogStep::Dismissed);
        };
        let appearance = self.state.appearance();
        let step = dlg.dispatch_key(&mut self.session, &mut self.renderer, appearance, event)?;
        self.last_dialog_step = Some(step.clone());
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

    /// Whether the active system modal dialog currently holds server-side keyboard focus.
    pub fn dialog_server_focused(&self) -> bool {
        self.active_dialog
            .as_ref()
            .is_some_and(ActiveShellDialog::server_focused)
    }

    /// Number of server-routed key events delivered to the active system modal dialog.
    pub fn dialog_server_keys_received(&self) -> u64 {
        self.active_dialog
            .as_ref()
            .map_or(0, ActiveShellDialog::server_keys_received)
    }

    /// Whether the active system modal dialog reported any layout overflow.
    pub fn dialog_layout_overflow(&self) -> bool {
        self.active_dialog
            .as_ref()
            .is_some_and(ActiveShellDialog::last_layout_overflow)
    }

    /// Rendered vertical pixel range `(y_top, y_bottom)` of the focused button
    /// inside the active system modal dialog overlay surface.
    pub fn dialog_focused_button_y_range(&self) -> Option<(i32, i32)> {
        self.active_dialog
            .as_ref()
            .and_then(ActiveShellDialog::last_focused_button_y_range)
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
        if let Some(palette) = self.active_palette.as_ref() {
            let ov = palette.overlay();
            return Some((ov.origin(), ov.size()));
        }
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
            self.active_palette
                .as_ref()
                .and_then(|p| p.overlay().last_commit_seq()),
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
