//! Privileged shell client runtime over any [`ClientTransport`].

use std::fmt;

use kosmo_client::{
    ClientError, ClientEvent, ClientSession, ClientTransport, DamageRectList, ObjectId,
    RawDamageRect, SHELL_MANAGER_VERSION, ShellExtensionEvent, ShellLayer, ShellStopScope,
    ShellSurfaceRole,
};
use kosmo_sdk::kosmo_types::{BufferDesc, MonoTime, PixelFormat};

use crate::model::{ShellAction, ShellActionOutcome, ShellState};
use crate::notifications::{NoticePushOutcome, NotificationInput};
use crate::status_area::{StatusAreaError, StatusAreaUpdate, StatusSource};
use crate::view::ShellRenderer;

/// Error returned by [`ShellClient`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellError {
    /// Underlying display protocol client error.
    Client(ClientError),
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
    manager: ObjectId,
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
        let mut session = ClientSession::connect(transport, 1, deadline)?;
        let welcome = session.welcome().clone();
        if welcome.has_shell_manager().is_none() {
            return Err(ShellError::ExtensionUnavailable);
        }
        if welcome.output_width == 0 || welcome.output_height == 0 {
            return Err(ShellError::InvalidDimensions);
        }

        let manager = session.bind_shell_manager(SHELL_MANAGER_VERSION, deadline)?;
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

        let mut client = Self {
            session,
            manager,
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
        };
        let _ = client.render_and_commit(deadline)?;
        Ok(client)
    }

    /// Drains queued transport events, applies all [`ShellExtensionEvent`]s to
    /// [`ShellState`], updates buffer release tracking, and destroys retired
    /// buffers that are no longer busy. Returns the count of shell-extension
    /// events processed.
    pub fn poll_events(&mut self) -> Result<usize, ShellError> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::poll_events");
        self.session.drain_events()?;
        let mut shell_count = 0_usize;
        while let Some(ev) = self.session.pop_shell_event() {
            if is_foreign_configure(self.shell_surface, &ev) {
                continue;
            }
            self.state.apply_extension_event(ev);
            shell_count = shell_count.saturating_add(1);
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

    /// Borrows the current shell view model.
    pub const fn state(&self) -> &ShellState {
        &self.state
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

    /// Whether the most recent status-bar commit has been released by the server.
    pub fn is_commit_released(&self) -> bool {
        match (self.last_commit_seq, self.last_released_seq) {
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

fn allocate_pool<T: ClientTransport>(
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
