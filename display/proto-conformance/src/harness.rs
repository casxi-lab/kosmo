//! Traits defining the server and client conformance skeletons.

use kosmo_proto::{
    ClipboardPayload, ClipboardTypeList, ClipboardTypeTag, DamageRectList, Event, ObjectId,
    OutputTransform, SeatCapabilities, ServerConfig, SessionRole, ShellEvent, ShellRequest,
    ShellSurfaceRole,
};
use kosmo_types::{BufferDesc, Epoch, HidUsage, KeyEvent};

/// Result of delivering one encoded client frame to a [`ServerConformance`] target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStep {
    /// Encoded `Session.Welcome` or `Session.Reply` frame for synchronous calls, if any.
    pub reply: Option<Vec<u8>>,
    /// Whether the session is now closed (e.g. `VersionMismatch` or Class B `Violation`).
    pub closed: bool,
}

/// Server-side session skeleton tested by `run_server_conformance`.
pub trait ServerConformance: Sized {
    /// Creates a fresh server session with `config` and authenticated `role`.
    fn new_session(config: ServerConfig, role: SessionRole) -> Self;

    /// Feeds one client wire frame (call or queued request) with optional memory-object
    /// attachments to the server.
    fn send_request(
        &mut self,
        frame: &[u8],
        attached_memory_objects: usize,
        attached_memory_bytes: usize,
    ) -> ServerStep;

    /// Pops the next outbound server event frame (advancing the client's read cursor).
    fn pop_event(&mut self) -> Option<Vec<u8>>;

    /// Number of outbound events currently waiting in the event queue.
    fn queued_events(&self) -> usize;

    /// Requests the server to emit a `Session.Ping` on the ordinary event queue.
    fn send_ping(&mut self) -> bool;

    /// Latches the pending commit on `surface` and completes reading/copying it.
    fn latch_and_complete(&mut self, surface: ObjectId) -> bool;

    /// Latches the pending commit on `surface` and simulates a buffer read fault (`BufferFault`).
    fn latch_with_fault(&mut self, surface: ObjectId) -> bool;

    /// Returns the merged damage rectangles currently pending for `surface`, if any.
    fn pending_surface_damage(&self, surface: ObjectId) -> Option<DamageRectList>;

    /// Moves focus to `view` (`None` clears focus), emitting synthetic releases, `Leave`, and `Enter`.
    fn set_focus(&mut self, view: Option<ObjectId>);

    /// Delivers a resolved `KeyEvent` to the currently focused view (if a `Keyboard` exists).
    fn send_key(&mut self, key: KeyEvent);

    /// Queues an `AppView.Configure` event for `view` (or records it as lost during overflow).
    fn configure_view(&mut self, view: ObjectId, width: u32, height: u32) -> bool;

    /// Closes the session (as on client disconnect), releasing all child objects and obligations.
    fn close(&mut self);

    /// Whether the session is closed.
    fn is_closed(&self) -> bool;

    /// Count of live child objects currently tracked by the session (0 once closed).
    fn live_child_objects(&self) -> usize;

    /// Count of pending buffer-release obligations (0 once closed).
    fn pending_release_obligations(&self) -> usize;

    /// Whether the server currently treats `buffer` as `Writable`.
    fn is_buffer_writable(&self, buffer: ObjectId) -> bool;

    /// Number of queued requests processed so far (`queued_before` baseline).
    fn queued_request_count(&self) -> u64;

    /// Number of live views charged against `max_views`.
    fn used_view_count(&self) -> u32;

    /// Number of live buffers charged against `max_buffers`.
    fn used_buffer_count(&self) -> u32;

    /// Total buffer bytes (client buffers + view private copies) charged against `max_buffer_bytes`.
    fn used_buffer_bytes(&self) -> u64;
}

/// Outcome of a client processing one inbound server frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientOutcome {
    /// Frame decoded and accepted by the client state machine.
    Accepted,
    /// Frame decoded cleanly but intentionally ignored (e.g. stale epoch or destroyed object).
    Dropped,
    /// Session closed cleanly (`VersionMismatch` or server `Violation`) or failed to decode.
    Closed,
}

/// Client-side session skeleton tested by `run_client_conformance`.
pub trait ClientConformance: Sized {
    /// Creates a fresh client protocol state machine with its supported interface max versions.
    fn new_client(max_session_version: u32, max_versions: [u32; 6]) -> Self;

    /// Encodes a `Session.Hello` call frame.
    fn build_hello(&mut self, major: u16, session_version: u32) -> Vec<u8>;

    /// Encodes a `Session.Bind` call frame using `min(client_max, welcome_listed)`.
    fn build_bind(&mut self, interface: u16, new_id: ObjectId) -> Option<Vec<u8>>;

    /// Encodes a `Session.CreateBuffer` call frame.
    fn build_create_buffer(&mut self, new_id: ObjectId, desc: BufferDesc) -> Option<Vec<u8>>;

    /// Encodes a `Session.CreateSurface` call frame.
    fn build_create_surface(&mut self, new_id: ObjectId) -> Option<Vec<u8>>;

    /// Encodes a `Session.CreateAppView` call frame.
    fn build_create_app_view(&mut self, new_id: ObjectId, surface: ObjectId) -> Option<Vec<u8>>;

    /// Encodes a `Seat.GetKeyboard` call frame.
    fn build_get_keyboard(&mut self, seat: ObjectId, new_id: ObjectId) -> Option<Vec<u8>>;

    /// Encodes a `Surface.Commit` queued request frame.
    fn build_commit(
        &mut self,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
    ) -> Option<Vec<u8>>;

    /// Encodes a `Session.Pong` queued request frame.
    fn build_pong(&mut self, serial: u32) -> Vec<u8>;

    /// Encodes a `Destroy` queued request frame for `object` (and removes it from client state).
    fn build_destroy(&mut self, object: ObjectId) -> Option<Vec<u8>>;

    /// Feeds a synchronous reply frame (`Welcome` or `Reply`) from the server.
    fn receive_reply(&mut self, frame: &[u8]) -> ClientOutcome;

    /// Feeds an inbound event frame from the server's event queue.
    fn receive_event(&mut self, frame: &[u8]) -> ClientOutcome;

    /// Whether the client session is still open.
    fn is_open(&self) -> bool;

    /// Whether the client considers `buffer` writable (false while committed awaiting `Released`).
    fn is_buffer_writable(&self, buffer: ObjectId) -> bool;

    /// Currently focused surface tracked by the client (`None` after `Leave` or `Overflow`).
    fn focused_surface(&self) -> Option<ObjectId>;

    /// Physical keys currently considered pressed by the client.
    fn pressed_keys(&self) -> &[HidUsage];

    /// Total number of non-dropped `Keyboard` events accepted by the client.
    fn accepted_keyboard_events(&self) -> usize;

    /// Last `AppView.Configure` dimensions observed for `view`.
    fn last_configure(&self, view: ObjectId) -> Option<(u32, u32)>;

    /// Negotiated `Welcome.epoch`, if established.
    fn welcome_epoch(&self) -> Option<Epoch>;

    /// Negotiated `Session` version, if established.
    fn session_version(&self) -> Option<u32>;

    /// Last decoded event accepted by the client, if any.
    fn last_accepted_event(&self) -> Option<Event>;
}

/// Extended v2 server-side conformance hooks tested by `run_v2_server_conformance`.
pub trait ServerConformanceV2: ServerConformance {
    /// Emits a reserved `Session.Lost` event (`epoch != 0` on `Session` v2+).
    ///
    /// Returns `false` (emitting nothing) when the session is closed, when the
    /// negotiated `Session` version is `< 2`, or when `epoch.get() == 0`.
    fn emit_session_lost(&mut self, epoch: Epoch) -> bool;

    /// Emits `Popup.Dismissed` for a live popup.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `popup` is
    /// not a live `Popup`, or the ordinary event queue is full/in overflow.
    fn emit_popup_dismissed(&mut self, popup: ObjectId) -> bool;

    /// Emits `Output.Geometry` for a live output.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `output` is
    /// not a live `Output`, `scale_num == 0 || scale_den == 0`, or the ordinary
    /// event queue is full/in overflow.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Output.Geometry wire fields"
    )]
    fn emit_output_geometry(
        &mut self,
        output: ObjectId,
        output_id: u32,
        x: u32,
        y: u32,
        logical_width: u32,
        logical_height: u32,
        transform: OutputTransform,
        scale_num: u32,
        scale_den: u32,
    ) -> bool;

    /// Emits `Output.ModeChanged` for a live output.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `output` is
    /// not a live `Output`, or the ordinary event queue is full/in overflow.
    fn emit_output_mode_changed(
        &mut self,
        output: ObjectId,
        output_id: u32,
        logical_width: u32,
        logical_height: u32,
        refresh_millihz: u32,
    ) -> bool;

    /// Emits `Output.Removed` for a live output.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `output` is
    /// not a live `Output`, or the ordinary event queue is full/in overflow.
    fn emit_output_removed(&mut self, output: ObjectId, output_id: u32) -> bool;

    /// Emits `Output.Done` for a live output.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `output` is
    /// not a live `Output`, or the ordinary event queue is full/in overflow.
    fn emit_output_done(&mut self, output: ObjectId, output_id: u32) -> bool;

    /// Emits `FrameCredit.Credit` for a live frame-credit object.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `credit` is
    /// not a live `FrameCredit`, `target_time` is not strictly greater than the
    /// last emitted `target_time` for `credit`, or the ordinary event queue is
    /// full/in overflow.
    fn emit_frame_credit(&mut self, credit: ObjectId, target_time: u64, interval_ns: u64) -> bool;

    /// Completes a live one-shot `PresentationFeedback` with `Presented` and retires it.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `feedback`
    /// is not a live pending `PresentationFeedback` (e.g. already completed or
    /// destroyed), or the ordinary event queue is full/in overflow.
    fn emit_presentation_presented(
        &mut self,
        feedback: ObjectId,
        commit_seq: u64,
        time: u64,
        trace: u64,
    ) -> bool;

    /// Completes a live one-shot `PresentationFeedback` with `Discarded` and retires it.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, `feedback`
    /// is not a live pending `PresentationFeedback` (e.g. already completed or
    /// destroyed), or the ordinary event queue is full/in overflow.
    fn emit_presentation_discarded(
        &mut self,
        feedback: ObjectId,
        commit_seq: u64,
        trace: u64,
    ) -> bool;

    /// Delivers `Keyboard.Key` v2 (with `trace`) on v2 keyboards, or degrades
    /// `NamedKey 10..=13` into a 64-byte `Keyboard.Key` v1 frame on v1 keyboards.
    ///
    /// Returns `false` (emitting nothing) when the session is closed, no live
    /// `Keyboard` or focused view exists, or the ordinary event queue is full/in
    /// overflow.
    fn send_key_traced(&mut self, key: KeyEvent, trace: u64) -> bool;

    /// Emits a privileged shell-extension event on a live `ShellManager` or `ShellSurface`.
    ///
    /// Returns `false` (emitting nothing) when the session is closed or `object`
    /// is not a live shell object matching `event.interface()`.
    fn emit_shell_event(&mut self, object: ObjectId, event: ShellEvent) -> bool;

    /// Last `trace` received on `Surface.Commit` v2 for `surface`, if any.
    fn last_commit_trace(&self, surface: ObjectId) -> Option<u64>;

    /// Last `serial` acknowledged via `AppView.AckConfigure` for `view`, if any.
    fn last_ack_serial(&self, view: ObjectId) -> Option<u32>;
}

/// Extended v2 client-side conformance hooks tested by `run_v2_client_conformance`.
pub trait ClientConformanceV2: ClientConformance {
    /// Creates a client configured for baseline `1..=6`, v2 core `12..=16`,
    /// and privileged shell extension `0x0100..=0x0101`.
    fn new_v2_client(
        max_session_version: u32,
        max_versions: [u32; 6],
        max_v2_versions: [u32; 5],
        max_shell_versions: [u32; 2],
    ) -> Self;

    /// Encodes `Session.CreatePopup` (v2 Call).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Session.CreatePopup wire fields"
    )]
    fn build_create_popup(
        &mut self,
        new_id: ObjectId,
        surface: ObjectId,
        parent: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    ) -> Option<Vec<u8>>;

    /// Encodes `Popup.Reposition` (Call).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Popup.Reposition wire fields"
    )]
    fn build_popup_reposition(
        &mut self,
        popup: ObjectId,
        anchor_x: u32,
        anchor_y: u32,
        anchor_width: u32,
        anchor_height: u32,
        width: u32,
        height: u32,
    ) -> Option<Vec<u8>>;

    /// Encodes `Session.CreateDialog` (v2 Call).
    fn build_create_dialog(
        &mut self,
        new_id: ObjectId,
        surface: ObjectId,
        parent: u32,
        modal: bool,
    ) -> Option<Vec<u8>>;

    /// Encodes `AppView.AckConfigure` (v2 Queued).
    fn build_ack_configure(&mut self, view: ObjectId, serial: u32) -> Option<Vec<u8>>;

    /// Encodes `Surface.Commit` v2 (Queued, with trailing `trace`).
    fn build_commit_v2(
        &mut self,
        surface: ObjectId,
        seq: u64,
        buffer: ObjectId,
        damage: DamageRectList,
        trace: u64,
    ) -> Option<Vec<u8>>;

    /// Encodes `Surface.RequestFrame` (v2 Call).
    fn build_request_frame(&mut self, surface: ObjectId, new_id: ObjectId) -> Option<Vec<u8>>;

    /// Encodes `Surface.RequestFeedback` (v2 Call).
    fn build_request_feedback(
        &mut self,
        surface: ObjectId,
        new_id: ObjectId,
        commit_seq: u64,
    ) -> Option<Vec<u8>>;

    /// Encodes `Clipboard.SetSnapshot` (Call).
    fn build_clipboard_set_snapshot(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        types: ClipboardTypeList,
        payload: ClipboardPayload,
    ) -> Option<Vec<u8>>;

    /// Encodes `Clipboard.ReadSnapshot` (Call).
    fn build_clipboard_read_snapshot(
        &mut self,
        clipboard: ObjectId,
        focus_surface: ObjectId,
        input_serial: u64,
        expected_version: u64,
        wanted_type: ClipboardTypeTag,
    ) -> Option<Vec<u8>>;

    /// Encodes `Clipboard.Clear` (Call).
    fn build_clipboard_clear(&mut self, clipboard: ObjectId) -> Option<Vec<u8>>;

    /// Encodes `ShellManager.CreateShellSurface` (Call).
    fn build_create_shell_surface(
        &mut self,
        manager: ObjectId,
        new_id: ObjectId,
        surface: ObjectId,
        role: ShellSurfaceRole,
    ) -> Option<Vec<u8>>;

    /// Encodes a privileged shell-extension request on a live shell object.
    fn build_shell_request(&mut self, object: ObjectId, request: ShellRequest) -> Option<Vec<u8>>;

    /// Number of queued requests sent so far (`queued_before` baseline).
    fn queued_sent(&self) -> u64;

    /// Last `Session.Lost` epoch observed by the client, if any.
    fn last_lost_epoch(&self) -> Option<Epoch>;

    /// Last `AppView.Configure` v2 `(width, height, serial)` observed for `view`.
    fn last_configure_v2(&self, view: ObjectId) -> Option<(u32, u32, u32)>;

    /// Last `Seat.Capabilities` observed by the client, if any.
    fn seat_capabilities(&self) -> Option<SeatCapabilities>;

    /// Resets per-session object tables, `queued_sent`, and input state for a
    /// reconnect handshake while preserving the previous epoch watermark and a
    /// non-regressing `next_id` floor (`prev_last_id + 1`).
    fn begin_reconnect(&mut self);

    /// Minimum next client object identifier that will not regress below any
    /// previously allocated handle ID across epochs (`>= CLIENT_ID_MIN`).
    fn next_id(&self) -> u32;
}
