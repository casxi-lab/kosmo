//! Platform windowing backend built on `winit` and `softbuffer`.
//!
//! Splits execution across two threads:
//! - The OS main thread runs [`EventLoop::run_app`] with [`WinitApp`], owning
//!   all `winit::window::Window` and `softbuffer::Surface` handles.
//! - A dedicated server thread runs the display server loop and interacts with
//!   windows solely through [`WinitWindowHandle`], which implements
//!   [`HostWindow`] using a 1-slot per-window frame mailbox and a bounded
//!   [`HostEvent`] queue coupled to [`WakeHandle`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use kosmo_server_headless::WakeHandle;
use kosmo_types::PixelFormat;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy, OwnedDisplayHandle};
use winit::keyboard::PhysicalKey;
use winit::window::{Window, WindowAttributes, WindowId as WinitWindowId};

use crate::keycode::keycode_to_hid_usage;
use crate::scale::{scale_xrgb8888_to_softbuffer, scaled_dimensions};
use crate::window::{HostEvent, HostFrame, HostWindow, HostWindowError, WindowId, WindowSpec};

/// Maximum number of queued [`HostEvent`]s held between the window thread and
/// the server thread.
pub const MAX_PENDING_HOST_EVENTS: usize = 256;

/// Error returned by [`run_winit_session`] and [`run_with_event_loop`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinitBackendError {
    /// Failed to initialize the platform event loop.
    EventLoopInit,
    /// Failed to spawn the dedicated server thread.
    ThreadSpawn,
    /// The platform event loop exited with an error.
    EventLoopRun,
    /// The dedicated server thread panicked before joining.
    ServerPanicked,
}

/// Internal wake-up events dispatched from the server thread to [`WinitApp`]
/// via [`EventLoopProxy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserEvent {
    /// Process queued window open/close requests.
    ProcessPending,
    /// Present the latest frame stored in `WindowId`'s 1-slot mailbox.
    Present(WindowId),
    /// Close and destroy the platform window for `WindowId`.
    Close(WindowId),
    /// Close any remaining windows and exit the platform event loop.
    Shutdown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingFrame {
    width: u32,
    height: u32,
    stride: u32,
    scale: u32,
    pixels: Vec<u8>,
}

/// 1-slot per-window frame mailbox. Writing a new frame overwrites any unread
/// frame so the server thread never blocks waiting for window presentation.
#[derive(Clone, Debug, Default)]
struct FrameMailbox {
    slot: Option<PendingFrame>,
    overwritten_count: u64,
}

impl FrameMailbox {
    /// Stores the latest frame in the 1-slot mailbox.
    ///
    /// Returns `true` when the slot transitioned from empty to occupied (so the
    /// caller should send a wake event) and `false` when an unread frame was
    /// overwritten in place.
    fn store(&mut self, width: u32, height: u32, stride: u32, scale: u32, pixels: &[u8]) -> bool {
        if let Some(existing) = &mut self.slot {
            existing.width = width;
            existing.height = height;
            existing.stride = stride;
            existing.scale = scale;
            existing.pixels.clear();
            existing.pixels.extend_from_slice(pixels);
            self.overwritten_count = self.overwritten_count.saturating_add(1);
            false
        } else {
            self.slot = Some(PendingFrame {
                width,
                height,
                stride,
                scale,
                pixels: pixels.to_vec(),
            });
            true
        }
    }

    fn take(&mut self) -> Option<PendingFrame> {
        self.slot.take()
    }
}

/// Bounded FIFO queue for [`HostEvent`] delivery from the window thread to the
/// server thread. Guarantees that [`HostEvent::CloseRequested`] and
/// [`HostEvent::FocusLost`] are never lost to normal key overflow.
#[derive(Clone, Debug)]
struct BoundedEventQueue {
    events: VecDeque<HostEvent>,
    capacity: usize,
    dropped_count: u64,
}

impl BoundedEventQueue {
    fn new(capacity: usize) -> Self {
        Self {
            events: VecDeque::with_capacity(capacity.min(MAX_PENDING_HOST_EVENTS)),
            capacity: capacity.max(1),
            dropped_count: 0,
        }
    }

    fn push(&mut self, event: HostEvent) -> bool {
        if self.events.len() < self.capacity {
            self.events.push_back(event);
            return true;
        }
        if matches!(event, HostEvent::CloseRequested | HostEvent::FocusLost) {
            if let Some(pos) = self
                .events
                .iter()
                .position(|queued| !matches!(queued, HostEvent::CloseRequested))
            {
                let _ = self.events.remove(pos);
                self.dropped_count = self.dropped_count.saturating_add(1);
                self.events.push_back(event);
                return true;
            }
            // Queue contains only CloseRequested entries; keep existing ones.
            return false;
        }
        self.dropped_count = self.dropped_count.saturating_add(1);
        false
    }

    fn drain_into(&mut self, out: &mut Vec<HostEvent>) -> usize {
        let mut count = 0;
        while let Some(ev) = self.events.pop_front() {
            out.push(ev);
            count += 1;
        }
        count
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.events.len()
    }

    #[cfg(test)]
    const fn dropped_count(&self) -> u64 {
        self.dropped_count
    }
}

#[derive(Clone, Debug)]
struct OpenRequest {
    req_id: u64,
    spec: WindowSpec,
}

#[derive(Clone, Copy, Debug)]
enum OpenOutcome {
    Pending,
    Ready(Result<WindowId, HostWindowError>),
}

#[derive(Debug)]
struct WindowSlotState {
    spec: WindowSpec,
    mailbox: FrameMailbox,
}

#[derive(Debug)]
struct SharedInner {
    next_req_id: u64,
    next_window_id: u64,
    pending_opens: VecDeque<OpenRequest>,
    open_outcomes: BTreeMap<u64, OpenOutcome>,
    pending_closes: VecDeque<WindowId>,
    windows: BTreeMap<WindowId, WindowSlotState>,
    closed_windows: BTreeSet<WindowId>,
    events: BoundedEventQueue,
    wake_handle: Option<WakeHandle>,
    loop_exited: bool,
    shutdown_sent: bool,
}

impl SharedInner {
    fn new() -> Self {
        Self {
            next_req_id: 1,
            next_window_id: 1,
            pending_opens: VecDeque::new(),
            open_outcomes: BTreeMap::new(),
            pending_closes: VecDeque::new(),
            windows: BTreeMap::new(),
            closed_windows: BTreeSet::new(),
            events: BoundedEventQueue::new(MAX_PENDING_HOST_EVENTS),
            wake_handle: None,
            loop_exited: false,
            shutdown_sent: false,
        }
    }

    fn record_close(&mut self, window: WindowId) -> Result<(), HostWindowError> {
        if self.windows.remove(&window).is_some() {
            self.closed_windows.insert(window);
            self.pending_closes.push_back(window);
            Ok(())
        } else if self.closed_windows.contains(&window) {
            Err(HostWindowError::Closed)
        } else {
            Err(HostWindowError::UnknownWindow)
        }
    }

    fn drain_pending_closes(&mut self) -> Vec<WindowId> {
        self.pending_closes.drain(..).collect()
    }
}

#[derive(Debug)]
struct SharedBackendState {
    inner: Mutex<SharedInner>,
    cv: Condvar,
    presented_count: AtomicU64,
    loop_exited_flag: AtomicBool,
}

impl SharedBackendState {
    fn new() -> Self {
        Self {
            inner: Mutex::new(SharedInner::new()),
            cv: Condvar::new(),
            presented_count: AtomicU64::new(0),
            loop_exited_flag: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SharedInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, SharedInner>) -> MutexGuard<'a, SharedInner> {
        match self.cv.wait(guard) {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn wait_timeout<'a>(
        &self,
        guard: MutexGuard<'a, SharedInner>,
        timeout: Duration,
    ) -> MutexGuard<'a, SharedInner> {
        match self.cv.wait_timeout(guard, timeout) {
            Ok((g, _)) => g,
            Err(poisoned) => poisoned.into_inner().0,
        }
    }

    fn mark_exited(&self) {
        self.loop_exited_flag.store(true, Ordering::Release);
        let wake = {
            let mut inner = self.lock();
            inner.loop_exited = true;
            inner.wake_handle.clone()
        };
        self.cv.notify_all();
        if let Some(w) = wake {
            w.wake();
        }
    }

    fn push_host_event(&self, event: HostEvent) {
        let wake = {
            let mut inner = self.lock();
            let pushed = inner.events.push(event);
            if pushed {
                inner.wake_handle.clone()
            } else {
                None
            }
        };
        if let Some(w) = wake {
            w.wake();
        }
    }

    fn record_presented(&self) {
        let _guard = self.lock();
        self.presented_count.fetch_add(1, Ordering::Release);
        self.cv.notify_all();
    }
}

/// Validates an incoming [`HostFrame`] against `spec` and returns the exact
/// byte length to copy from `frame.pixels`.
fn validate_frame_bytes(spec: &WindowSpec, frame: HostFrame<'_>) -> Result<usize, HostWindowError> {
    if frame.width != spec.width() || frame.height != spec.height() {
        return Err(HostWindowError::InvalidFrame);
    }
    let min_stride = frame
        .width
        .checked_mul(PixelFormat::Xrgb8888.bytes_per_pixel())
        .ok_or(HostWindowError::InvalidFrame)?;
    if frame.stride < min_stride {
        return Err(HostWindowError::InvalidFrame);
    }
    let byte_len = frame
        .stride
        .checked_mul(frame.height)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(HostWindowError::InvalidFrame)?;
    if frame.pixels.len() < byte_len {
        return Err(HostWindowError::InvalidFrame);
    }
    Ok(byte_len)
}

/// Translates a `winit` physical key transition into a [`HostEvent::Key`],
/// ignoring unidentified or unmapped keys.
fn translate_keyboard_input(
    physical_key: PhysicalKey,
    state: ElementState,
    repeat: bool,
) -> Option<HostEvent> {
    let PhysicalKey::Code(code) = physical_key else {
        return None;
    };
    let usage = keycode_to_hid_usage(code)?;
    let down = state == ElementState::Pressed;
    Some(HostEvent::Key {
        usage,
        down,
        host_repeat: down && repeat,
    })
}

/// Server-thread handle implementing [`HostWindow`] against [`WinitApp`].
#[derive(Clone, Debug)]
pub struct WinitWindowHandle {
    proxy: EventLoopProxy<UserEvent>,
    shared: Arc<SharedBackendState>,
}

impl WinitWindowHandle {
    fn new(proxy: EventLoopProxy<UserEvent>, shared: Arc<SharedBackendState>) -> Self {
        Self { proxy, shared }
    }

    /// Registers the transport [`WakeHandle`] that [`WinitApp`] triggers when
    /// window events (`KeyboardInput`, `FocusLost`, `CloseRequested`) arrive.
    pub fn set_wake_handle(&self, wake: WakeHandle) {
        let mut inner = self.shared.lock();
        inner.wake_handle = Some(wake);
    }

    /// Number of frames that have successfully completed
    /// `softbuffer::Buffer::present()`.
    pub fn presented_count(&self) -> u64 {
        self.shared.presented_count.load(Ordering::Acquire)
    }

    /// Waits on the backend condition variable until [`Self::presented_count`]
    /// reaches `min_count`, the event loop exits, or `timeout` elapses.
    pub fn wait_presented(&self, min_count: u64, timeout: Duration) -> bool {
        let start = Instant::now();
        let mut guard = self.shared.lock();
        loop {
            if self.shared.presented_count.load(Ordering::Acquire) >= min_count {
                return true;
            }
            if guard.loop_exited {
                return false;
            }
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                return false;
            }
            let remaining = timeout.saturating_sub(elapsed);
            guard = self.shared.wait_timeout(guard, remaining);
        }
    }

    /// Whether the platform event loop has exited.
    pub fn is_loop_exited(&self) -> bool {
        self.shared.loop_exited_flag.load(Ordering::Acquire)
    }

    /// Requests clean teardown of all remaining windows and exit of the
    /// platform event loop.
    pub fn shutdown(&self) {
        let should_send = {
            let mut inner = self.shared.lock();
            if inner.shutdown_sent || inner.loop_exited {
                false
            } else {
                inner.shutdown_sent = true;
                true
            }
        };
        if should_send {
            let _ = self.proxy.send_event(UserEvent::Shutdown);
        }
    }
}

impl HostWindow for WinitWindowHandle {
    fn open(&mut self, spec: WindowSpec) -> Result<WindowId, HostWindowError> {
        let req_id = {
            let mut inner = self.shared.lock();
            if inner.loop_exited || inner.shutdown_sent {
                return Err(HostWindowError::BackendFailed);
            }
            let req_id = inner.next_req_id;
            inner.next_req_id = inner.next_req_id.saturating_add(1);
            inner.pending_opens.push_back(OpenRequest { req_id, spec });
            inner.open_outcomes.insert(req_id, OpenOutcome::Pending);
            req_id
        };

        if self.proxy.send_event(UserEvent::ProcessPending).is_err() {
            let mut inner = self.shared.lock();
            inner.loop_exited = true;
            inner.open_outcomes.remove(&req_id);
            self.shared.loop_exited_flag.store(true, Ordering::Release);
            self.shared.cv.notify_all();
            return Err(HostWindowError::BackendFailed);
        }

        let mut guard = self.shared.lock();
        loop {
            match guard.open_outcomes.get(&req_id).copied() {
                Some(OpenOutcome::Ready(result)) => {
                    guard.open_outcomes.remove(&req_id);
                    return result;
                }
                Some(OpenOutcome::Pending) => {
                    if guard.loop_exited {
                        guard.open_outcomes.remove(&req_id);
                        return Err(HostWindowError::BackendFailed);
                    }
                    guard = self.shared.wait(guard);
                }
                None => return Err(HostWindowError::BackendFailed),
            }
        }
    }

    fn present(&mut self, window: WindowId, frame: HostFrame<'_>) -> Result<(), HostWindowError> {
        let should_notify = {
            let mut inner = self.shared.lock();
            if inner.loop_exited {
                return Err(HostWindowError::BackendFailed);
            }
            let Some(slot) = inner.windows.get_mut(&window) else {
                return if inner.closed_windows.contains(&window) {
                    Err(HostWindowError::Closed)
                } else {
                    Err(HostWindowError::UnknownWindow)
                };
            };
            let byte_len = validate_frame_bytes(&slot.spec, frame)?;
            let pixels = frame
                .pixels
                .get(..byte_len)
                .ok_or(HostWindowError::InvalidFrame)?;
            let scale = slot.spec.scale();
            slot.mailbox
                .store(frame.width, frame.height, frame.stride, scale, pixels)
        };

        if should_notify && self.proxy.send_event(UserEvent::Present(window)).is_err() {
            self.shared.mark_exited();
            return Err(HostWindowError::BackendFailed);
        }
        Ok(())
    }

    fn take_events(&mut self, out: &mut Vec<HostEvent>) -> usize {
        let mut inner = self.shared.lock();
        inner.events.drain_into(out)
    }

    fn close(&mut self, window: WindowId) -> Result<(), HostWindowError> {
        {
            let mut inner = self.shared.lock();
            inner.record_close(window)?;
        }

        let _ = self.proxy.send_event(UserEvent::Close(window));
        Ok(())
    }
}

struct OpenWindow {
    surface: softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>,
    window: Arc<Window>,
    surface_size: Option<(NonZeroU32, NonZeroU32)>,
    last_frame: Option<PendingFrame>,
}

/// Platform event-loop application running on the OS main thread.
struct WinitApp {
    shared: Arc<SharedBackendState>,
    resumed: bool,
    context: Option<softbuffer::Context<OwnedDisplayHandle>>,
    context_failed: bool,
    windows: BTreeMap<WindowId, OpenWindow>,
    winit_to_host: BTreeMap<WinitWindowId, WindowId>,
}

impl WinitApp {
    fn new(shared: Arc<SharedBackendState>) -> Self {
        Self {
            shared,
            resumed: false,
            context: None,
            context_failed: false,
            windows: BTreeMap::new(),
            winit_to_host: BTreeMap::new(),
        }
    }

    fn ensure_context(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Option<&softbuffer::Context<OwnedDisplayHandle>> {
        if self.context_failed {
            return None;
        }
        if self.context.is_none() {
            match softbuffer::Context::new(event_loop.owned_display_handle()) {
                Ok(ctx) => self.context = Some(ctx),
                Err(_) => {
                    self.context_failed = true;
                    return None;
                }
            }
        }
        self.context.as_ref()
    }

    fn process_pending_ops(&mut self, event_loop: &ActiveEventLoop) {
        let (opens, closes) = {
            let mut inner = self.shared.lock();
            let opens: Vec<OpenRequest> = inner.pending_opens.drain(..).collect();
            let closes = inner.drain_pending_closes();
            (opens, closes)
        };

        for id in closes {
            self.destroy_window(id);
        }

        for req in opens {
            let outcome = self.create_window(event_loop, req.spec);
            let mut inner = self.shared.lock();
            inner
                .open_outcomes
                .insert(req.req_id, OpenOutcome::Ready(outcome));
            self.shared.cv.notify_all();
        }
    }

    fn create_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        spec: WindowSpec,
    ) -> Result<WindowId, HostWindowError> {
        let attrs = WindowAttributes::default()
            .with_inner_size(PhysicalSize::new(
                spec.physical_width(),
                spec.physical_height(),
            ))
            .with_resizable(false)
            .with_title(spec.title().to_owned());

        let window = event_loop
            .create_window(attrs)
            .map(Arc::new)
            .map_err(|_| HostWindowError::BackendFailed)?;

        let Some(context) = self.ensure_context(event_loop) else {
            return Err(HostWindowError::BackendFailed);
        };
        let surface = softbuffer::Surface::new(context, Arc::clone(&window))
            .map_err(|_| HostWindowError::BackendFailed)?;

        let winit_id = window.id();
        let host_id = {
            let mut inner = self.shared.lock();
            let id = WindowId(inner.next_window_id);
            inner.next_window_id = inner.next_window_id.saturating_add(1);
            inner.windows.insert(
                id,
                WindowSlotState {
                    spec,
                    mailbox: FrameMailbox::default(),
                },
            );
            id
        };

        self.winit_to_host.insert(winit_id, host_id);
        self.windows.insert(
            host_id,
            OpenWindow {
                surface,
                window,
                surface_size: None,
                last_frame: None,
            },
        );
        Ok(host_id)
    }

    fn destroy_window(&mut self, id: WindowId) {
        if let Some(open) = self.windows.remove(&id) {
            self.winit_to_host.remove(&open.window.id());
        }
    }

    fn destroy_all_windows(&mut self) {
        self.windows.clear();
        self.winit_to_host.clear();
    }

    fn present_window(&mut self, id: WindowId, redraw_if_unchanged: bool) {
        let incoming = {
            let mut inner = self.shared.lock();
            inner
                .windows
                .get_mut(&id)
                .and_then(|slot| slot.mailbox.take())
        };

        let Some(open) = self.windows.get_mut(&id) else {
            return;
        };

        if let Some(frame) = incoming {
            open.last_frame = Some(frame);
        } else if !redraw_if_unchanged {
            return;
        }

        let Some(frame) = open.last_frame.as_ref() else {
            return;
        };

        let inner_size = open.window.inner_size();
        if inner_size.width == 0 || inner_size.height == 0 {
            return;
        }

        let Ok((dst_w, dst_h)) = scaled_dimensions(frame.width, frame.height, frame.scale) else {
            return;
        };
        let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(dst_w), NonZeroU32::new(dst_h)) else {
            return;
        };

        if open.surface_size != Some((nz_w, nz_h)) {
            if open.surface.resize(nz_w, nz_h).is_err() {
                open.surface_size = None;
                return;
            }
            open.surface_size = Some((nz_w, nz_h));
        }

        let Ok(mut buffer) = open.surface.buffer_mut() else {
            open.surface_size = None;
            return;
        };
        if scale_xrgb8888_to_softbuffer(
            frame.width,
            frame.height,
            frame.stride,
            &frame.pixels,
            frame.scale,
            &mut buffer,
        )
        .is_err()
        {
            return;
        }
        if buffer.present().is_ok() {
            self.shared.record_presented();
        }
    }
}

impl Drop for WinitApp {
    fn drop(&mut self) {
        self.destroy_all_windows();
        self.shared.mark_exited();
    }
}

impl ApplicationHandler<UserEvent> for WinitApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.resumed = true;
        let _ = self.ensure_context(event_loop);
        self.process_pending_ops(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::ProcessPending => {
                if self.resumed {
                    self.process_pending_ops(event_loop);
                }
            }
            UserEvent::Present(id) => {
                if self.resumed {
                    self.present_window(id, false);
                }
            }
            UserEvent::Close(id) => {
                let pending = {
                    let mut inner = self.shared.lock();
                    inner.drain_pending_closes()
                };
                self.destroy_window(id);
                for pending_id in pending {
                    if pending_id != id {
                        self.destroy_window(pending_id);
                    }
                }
            }
            UserEvent::Shutdown => {
                self.destroy_all_windows();
                self.shared.mark_exited();
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WinitWindowId,
        event: WindowEvent,
    ) {
        let Some(&host_id) = self.winit_to_host.get(&window_id) else {
            return;
        };

        match event {
            WindowEvent::RedrawRequested => {
                if self.resumed {
                    self.present_window(host_id, true);
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0
                    && size.height > 0
                    && let Some(open) = self.windows.get(&host_id)
                    && open.last_frame.is_some()
                {
                    open.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                // Ignore synthetic key events generated around X11 focus
                // transitions so focus loss routes solely through
                // HostEvent::FocusLost -> server-side release synthesis.
                if is_synthetic {
                    return;
                }
                if let Some(host_ev) =
                    translate_keyboard_input(event.physical_key, event.state, event.repeat)
                {
                    self.shared.push_host_event(host_ev);
                }
            }
            WindowEvent::Focused(false) => {
                self.shared.push_host_event(HostEvent::FocusLost);
            }
            WindowEvent::Focused(true) => {
                self.shared.push_host_event(HostEvent::FocusGained);
            }
            WindowEvent::CloseRequested => {
                // Signal the server thread to tear down sessions and close
                // windows; the event loop exits only on UserEvent::Shutdown.
                self.shared.push_host_event(HostEvent::CloseRequested);
            }
            // Pointer, cursor, touch, scroll, pinch, and other events are
            // silently dropped in this release.
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.destroy_all_windows();
        self.shared.mark_exited();
    }
}

struct ShutdownOnDrop {
    proxy: EventLoopProxy<UserEvent>,
    shared: Arc<SharedBackendState>,
}

impl Drop for ShutdownOnDrop {
    fn drop(&mut self) {
        let should_send = {
            let mut inner = self.shared.lock();
            if inner.shutdown_sent || inner.loop_exited {
                false
            } else {
                inner.shutdown_sent = true;
                true
            }
        };
        if should_send {
            let _ = self.proxy.send_event(UserEvent::Shutdown);
        }
    }
}

/// Runs `server_fn` on a dedicated server thread while driving a freshly built
/// `winit` event loop on the calling thread (must be the OS main thread on
/// macOS).
pub fn run_winit_session<R, F>(server_fn: F) -> Result<R, WinitBackendError>
where
    R: Send + 'static,
    F: FnOnce(WinitWindowHandle) -> R + Send + 'static,
{
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|_| WinitBackendError::EventLoopInit)?;
    run_with_event_loop(event_loop, server_fn)
}

/// Runs `server_fn` on a dedicated server thread while driving a pre-built
/// `event_loop` on the calling thread, joining the server thread before
/// returning.
pub fn run_with_event_loop<R, F>(
    event_loop: EventLoop<UserEvent>,
    server_fn: F,
) -> Result<R, WinitBackendError>
where
    R: Send + 'static,
    F: FnOnce(WinitWindowHandle) -> R + Send + 'static,
{
    let proxy = event_loop.create_proxy();
    let shared = Arc::new(SharedBackendState::new());
    let handle = WinitWindowHandle::new(proxy.clone(), Arc::clone(&shared));
    let guard_proxy = proxy;
    let guard_shared = Arc::clone(&shared);

    let join_handle = thread::Builder::new()
        .name("kosmo-server-host".to_owned())
        .spawn(move || {
            let _shutdown_guard = ShutdownOnDrop {
                proxy: guard_proxy,
                shared: guard_shared,
            };
            server_fn(handle)
        })
        .map_err(|_| WinitBackendError::ThreadSpawn)?;

    let mut app = WinitApp::new(Arc::clone(&shared));
    let run_result = event_loop.run_app(&mut app);
    drop(app);
    shared.mark_exited();

    let server_result = join_handle.join();
    if run_result.is_err() {
        return Err(WinitBackendError::EventLoopRun);
    }
    server_result.map_err(|_| WinitBackendError::ServerPanicked)
}

#[cfg(test)]
mod tests {
    use kosmo_types::HidUsage;
    use winit::keyboard::{KeyCode, NativeKeyCode};

    use super::*;

    #[test]
    fn frame_mailbox_overwrites_unread_slot_without_blocking() {
        let mut mailbox = FrameMailbox::default();
        assert!(mailbox.take().is_none());

        assert!(mailbox.store(2, 1, 8, 1, &[1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!(mailbox.overwritten_count, 0);

        // Overwrite before reader takes the first frame: coalesced wakeup.
        assert!(!mailbox.store(2, 1, 8, 2, &[9, 10, 11, 12, 13, 14, 15, 16]));
        assert_eq!(mailbox.overwritten_count, 1);

        let taken = mailbox.take().unwrap();
        assert_eq!(taken.width, 2);
        assert_eq!(taken.height, 1);
        assert_eq!(taken.stride, 8);
        assert_eq!(taken.scale, 2);
        assert_eq!(taken.pixels, vec![9, 10, 11, 12, 13, 14, 15, 16]);
        assert!(mailbox.take().is_none());
    }

    #[test]
    fn frame_mailbox_coalesces_wake_notifications_across_multiple_overwrites() {
        let mut mailbox = FrameMailbox::default();

        // Transition None -> Some requires a wake notification.
        assert!(mailbox.store(1, 1, 4, 1, &[1, 2, 3, 4]));
        // Subsequent overwrites before take() must not trigger extra wakeups.
        assert!(!mailbox.store(1, 1, 4, 1, &[5, 6, 7, 8]));
        assert!(!mailbox.store(1, 1, 4, 1, &[9, 10, 11, 12]));
        assert_eq!(mailbox.overwritten_count, 2);

        // Only the latest frame is retained.
        let latest = mailbox.take().unwrap();
        assert_eq!(latest.pixels, vec![9, 10, 11, 12]);
        assert!(mailbox.take().is_none());

        // After draining the slot, the next store requires a fresh wakeup.
        assert!(mailbox.store(1, 1, 4, 1, &[13, 14, 15, 16]));
        assert_eq!(mailbox.overwritten_count, 2);
        assert_eq!(mailbox.take().unwrap().pixels, vec![13, 14, 15, 16]);
    }

    #[test]
    fn shared_inner_close_drains_pending_closes_without_lingering_ids() {
        let mut inner = SharedInner::new();
        let spec = WindowSpec::preview(2, 2, 1).unwrap();
        let w1 = WindowId(1);
        let w2 = WindowId(2);
        inner.windows.insert(
            w1,
            WindowSlotState {
                spec: spec.clone(),
                mailbox: FrameMailbox::default(),
            },
        );
        inner.windows.insert(
            w2,
            WindowSlotState {
                spec,
                mailbox: FrameMailbox::default(),
            },
        );

        assert_eq!(inner.record_close(w1), Ok(()));
        assert_eq!(inner.record_close(w1), Err(HostWindowError::Closed));
        assert_eq!(
            inner.record_close(WindowId(99)),
            Err(HostWindowError::UnknownWindow)
        );
        assert_eq!(inner.pending_closes.len(), 1);

        assert_eq!(inner.drain_pending_closes(), vec![w1]);
        assert!(inner.pending_closes.is_empty());

        assert_eq!(inner.record_close(w2), Ok(()));
        assert_eq!(inner.drain_pending_closes(), vec![w2]);
        assert!(inner.pending_closes.is_empty());
        assert!(inner.drain_pending_closes().is_empty());
    }

    #[test]
    fn bounded_event_queue_drops_overflow_keys_but_preserves_focus_lost_and_close() {
        let mut queue = BoundedEventQueue::new(3);
        let key_a = HostEvent::Key {
            usage: HidUsage::new(0x07, 0x04),
            down: true,
            host_repeat: false,
        };
        let key_b = HostEvent::Key {
            usage: HidUsage::new(0x07, 0x05),
            down: true,
            host_repeat: false,
        };
        let key_c = HostEvent::Key {
            usage: HidUsage::new(0x07, 0x06),
            down: true,
            host_repeat: false,
        };
        let key_d = HostEvent::Key {
            usage: HidUsage::new(0x07, 0x07),
            down: true,
            host_repeat: false,
        };

        assert!(queue.push(key_a));
        assert!(queue.push(key_b));
        assert!(queue.push(key_c));
        assert_eq!(queue.len(), 3);

        // Normal key event is dropped when full.
        assert!(!queue.push(key_d));
        assert_eq!(queue.dropped_count(), 1);
        assert_eq!(queue.len(), 3);

        // FocusLost and CloseRequested evict normal events instead of being lost.
        assert!(queue.push(HostEvent::FocusLost));
        assert!(queue.push(HostEvent::CloseRequested));
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.dropped_count(), 3);

        let mut drained = Vec::new();
        assert_eq!(queue.drain_into(&mut drained), 3);
        assert_eq!(
            drained,
            vec![key_c, HostEvent::FocusLost, HostEvent::CloseRequested]
        );
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn validate_frame_bytes_accepts_valid_and_rejects_mismatched_frames() {
        let spec = WindowSpec::preview(2, 2, 1).unwrap();
        let ok_pixels = [0_u8; 20];
        let len = validate_frame_bytes(
            &spec,
            HostFrame {
                width: 2,
                height: 2,
                stride: 8,
                pixels: &ok_pixels,
                damage: &[],
            },
        )
        .unwrap();
        assert_eq!(len, 16);

        // Wrong dimensions.
        assert_eq!(
            validate_frame_bytes(
                &spec,
                HostFrame {
                    width: 3,
                    height: 2,
                    stride: 12,
                    pixels: &[0_u8; 24],
                    damage: &[],
                }
            ),
            Err(HostWindowError::InvalidFrame)
        );
        // Too-small stride.
        assert_eq!(
            validate_frame_bytes(
                &spec,
                HostFrame {
                    width: 2,
                    height: 2,
                    stride: 4,
                    pixels: &[0_u8; 16],
                    damage: &[],
                }
            ),
            Err(HostWindowError::InvalidFrame)
        );
        // Truncated pixel buffer.
        assert_eq!(
            validate_frame_bytes(
                &spec,
                HostFrame {
                    width: 2,
                    height: 2,
                    stride: 8,
                    pixels: &[0_u8; 15],
                    damage: &[],
                }
            ),
            Err(HostWindowError::InvalidFrame)
        );
    }

    #[test]
    fn translate_keyboard_input_maps_press_repeat_release_and_skips_unidentified() {
        assert_eq!(
            translate_keyboard_input(
                PhysicalKey::Code(KeyCode::KeyA),
                ElementState::Pressed,
                false
            ),
            Some(HostEvent::Key {
                usage: HidUsage::new(0x07, 0x04),
                down: true,
                host_repeat: false,
            })
        );
        assert_eq!(
            translate_keyboard_input(
                PhysicalKey::Code(KeyCode::KeyA),
                ElementState::Pressed,
                true
            ),
            Some(HostEvent::Key {
                usage: HidUsage::new(0x07, 0x04),
                down: true,
                host_repeat: true,
            })
        );
        // Release always reports host_repeat = false.
        assert_eq!(
            translate_keyboard_input(
                PhysicalKey::Code(KeyCode::KeyA),
                ElementState::Released,
                true
            ),
            Some(HostEvent::Key {
                usage: HidUsage::new(0x07, 0x04),
                down: false,
                host_repeat: false,
            })
        );
        // Unidentified and unmapped keys are skipped.
        assert_eq!(
            translate_keyboard_input(
                PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
                ElementState::Pressed,
                false
            ),
            None
        );
        assert_eq!(
            translate_keyboard_input(
                PhysicalKey::Code(KeyCode::MediaPlayPause),
                ElementState::Pressed,
                false
            ),
            None
        );
    }
}
