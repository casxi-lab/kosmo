# Display server backend

The library `kosmo-backend-display` in layer F1 of the `framework/` workspace
implements kosmo's [platform interface](platform-interface.md) on top of
`kosmo-client` and the [display protocol](../display/proto.md). It allows any
application built on `kosmo-ui` or `kosmo-sdk` to run unmodified against a
display server over any `ClientTransport` — either the deterministic in-process
`ChannelTransport` or the cross-process Unix-socket and shared-memory
`HostClientTransport`.

`kosmo-backend-display` is a core library (`layer = "F1"`, `export = false`,
`pure-core = false`, `publish = false`) with `#![forbid(unsafe_code)]`, zero
external crates.io dependencies, no platform boundary categories, and no direct
wall-clock or OS socket calls of its own; it depends only on `kosmo-client`,
`kosmo-platform`, `kosmo-proto`, and `kosmo-types`. `kosmo-sdk` re-exports both
`kosmo_client` and `kosmo_backend_display` and forwards `test-hooks` to both
`kosmo-backend-headless` and `kosmo-backend-display`. The design rules that it
follows are in the [display server backend](../../architecture.md#display-server-backend),
[platform interface](../../architecture.md#platform-interface),
[host programs](../../architecture.md#host-programs), and
[platform boundary](../../architecture.md#platform-boundary) sections of the
architecture.

## Using it

[`kosmo-backend-display`](../../../framework/backend-display/src/lib.rs)
exposes `DisplayBackend<T: ClientTransport>`:

- `DisplayBackend::from_transport(transport, clock, resources)` wraps any
  `ClientTransport`, performs the `Session.Hello` / `Welcome` handshake, binds
  `Seat` and `Keyboard` when advertised, and returns a ready backend.
- `DisplayBackend::from_transport_with_reconnect(transport, clock, resources, policy, connector, wait)`
  and `DisplayBackend::from_transport_with_virtual_clock_and_reconnect(...)`
  attach a reconnect connector closure `FnMut() -> Result<T, TransportError>`,
  [`ReconnectPolicy`](../display/client.md#reconnection), and wait callback so
  the backend can reconnect automatically on disconnect or `Session.Lost`.
- `DisplayBackend::from_transport_with_virtual_clock(transport, clock, resources)`
  shares an `Arc<AtomicU64>` nanosecond virtual clock between the transport and
  `Clock::now` (used by deterministic tests and the conformance suite).
- `DisplayBackend::<HostClientTransport>::connect(socket_path, clock, resources)`
  (on Linux and macOS) connects `HostClientTransport` to a display server
  socket while sharing the caller's injected monotonic clock and attaching a
  default socket connector with `ReconnectPolicy::host_default()` (`310 ms`
  total backoff across 6 attempts via `kosmo_client::host_backoff_wait`).
- `DisplayBackend::reconnect(&mut self)` explicitly runs the reconnect loop
  (recording the `kosmo-backend-display::reconnect` probe when `call-probes` is
  enabled), verifies a strictly newer `Welcome.epoch`, carries forward a
  non-regressing client `next_id`, rebinds `Seat` and `Keyboard`, silently
  refreshes `caps()`, drops the old `ClientSession` (unmapping previous-epoch
  shared-memory buffers), clears stale object and non-`SurfaceLost` queued
  events, emits `PlatformEvent::SurfaceLost { surface, new_epoch }` for every
  previously live surface (preserving any still-undelivered `SurfaceLost` from
  an earlier reconnect with the newest epoch), and records lost `SurfaceId`s so
  subsequent `destroy_surface` calls reclaim local metadata with zero wire
  frames. Calling `reconnect()` when no connector is configured or while the
  active session is still live returns `Err(PlatformError::Disconnected)`
  without poisoning the session.
- Inspection getters (`current_epoch`, `reconnect_count`, `live_surface_count`,
  `live_buffer_count`, and `retired_buffer_count`) expose session epoch,
  restart counts, and client shared-memory reclamation state.

Run the default tests (including cross-process step-mode tests against
`kosmo-server-headless`) and the `test-hooks` platform conformance suite from
the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-display
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-display --features test-hooks
```

## Platform trait mapping

`DisplayBackend<T>` implements all ten traits of `kosmo-platform` (the tenth
behind the `test-hooks` feature, which is off by default):

| Trait | Behavior on `DisplayBackend<T>` |
| --- | --- |
| `Platform` | `shutdown` best-effort queues `Destroy` for live `AppView`, `Popup`, `ShellSurface`, `Surface`, non-busy `Buffer`, `ShellManager`, `Keyboard`, and `Seat` objects, clears local surface/event state, marks the backend shut down, and returns `Ok(())` even after `Disconnected` or repeated calls |
| `Capabilities` | `caps` returns the `PlatformCaps` initialized from `Welcome`'s output dimensions and accepted `FormatSet` in canonical pixel-format order, and updated when `EventSource::wait` delivers `PlatformEvent::CapsChanged` |
| `Clock` | `now` reads the injected monotonic clock (or shared virtual clock) without advancing it during waits or port calls |
| `ResourceProvider` | `resource` serves read-only bytes from the `BTreeMap<ResourceId, Vec<u8>>` table given at construction, or returns `PlatformError::NotFound` |
| `SurfacePort` | `create_surface` supports `SurfaceRole::Main`, `SurfaceRole::Popup` (on `Session` v2+, validating parent liveness and anchor bounds within the parent buffer and wiring `Popup`), `SurfaceRole::Dialog` (on `Session` v2+, rejecting `Overlay` or popup parents and wiring `AppView` v2 with automatic `AppView.AckConfigure`), and `SurfaceRole::Overlay` on privileged shell sessions whose `Welcome` advertises `ShellManager` v2 (binding `ShellManager` v2 and creating a `ShellSurface` v2 `Overlay` with `SetPlacementV2(ShellLayer::Overlay)` at `(0, 0)`, retrying once at bottom `y = output_height - height` when `InvalidArgument` is returned for a top reserved trusted strip and `retry_y > 0`, and destroying all allocated wire objects while returning `Err` if placement still fails; non-shell v2 application sessions receive `PlatformError::Backend` without closing the session, while v1 peers or v2 sessions offering only `ShellManager` v1 receive `PlatformError::Unsupported`). On `Session` v2+ peers advertising `Clipboard`, the first `create_surface` also binds the singleton `Clipboard` global so `Clipboard.OfferAvailable` arrives immediately upon focus. If transport closure occurs on a reconnecting backend during creation, it runs `reconnect()` and retries once on the new epoch (re-validating format, limits, and parent liveness). `destroy_surface` removes the surface, drops backend-queued events for it, destroys its wire role/`Surface`/`Buffer` (deferring busy buffers until `Buffer.Released` and reconnecting/cleaning up locally if transport closes mid-destroy), and queues `PlatformEvent::SurfaceClosed` for any live descendant popups along popup-only parent links; for surfaces invalidated by a server reconnect (`SurfaceLost`), `destroy_surface` reclaims local metadata with zero wire frames once and returns `StaleHandle` if repeated |
| `Presenter` | `buffer` lends mutable access directly to the surface's shared-memory buffer while not in flight (`Busy` otherwise, including for surfaces lost mid-round before `destroy_surface` — single-surface rounds do not re-enter `buffer` after a mid-round `present` reconnect, whereas multi-surface callers drawing another lost surface in that round receive `Busy`); `present` checks `MAX_RECTS_PER_PRESENT` (`Exhausted`) and rectangle bounds (`InvalidArgument`), binds a fresh per-commit `PresentationFeedback` object when the server advertises it, gives the commit the surface's own next number (see [Commit numbers](#commit-numbers)), sends `Surface.Commit` (propagating the latest active input `trace: u64` when present), and holds the buffer `Busy` until `wait` delivers `PlatformEvent::Released`; `request_frame` binds a persistent per-surface `FrameCredit` mirror on v2+ servers and sends `Surface.RequestFrame` (returning `PlatformError::Unsupported` cleanly on v1 peers that do not advertise `FrameCredit`). If transport closure occurs on a reconnecting backend during `present` or `request_frame`, `DisplayBackend` runs `reconnect()`, queues `PlatformEvent::SurfaceLost` for the next `wait()`, and returns `Ok(())`; until `destroy_surface` reclaims the lost `SurfaceId`, `present`, `request_frame`, and `AccessibilitySink::update` treat it as inert (`Ok(())`, zero wire frames) so the current round finishes cleanly |
| `ClipboardPort` | `set_clipboard` and `get_clipboard` (recording `kosmo-backend-display::set_clipboard` and `kosmo-backend-display::get_clipboard` under `call-probes`) bind the singleton `Clipboard` global on `Session` v2+ peers (returning `PlatformError::Unsupported` cleanly on `Session` v1 peers), enforce local focus and snapshot/type validation, forward `Clipboard.SetSnapshot` and `Clipboard.ReadSnapshot` carrying the session's active input trace, map server `PermissionDenied` to `PlatformError::InvalidArgument`, and synchronize `Clipboard.OfferAvailable` into `clipboard_offer_types()` |
| `EventSource` | `wait` drains and translates wire `AppView.Configure` (v1/v2, automatically acknowledging v2 configure serials), `Popup.Configure`, `Popup.Dismissed` (`PlatformEvent::SurfaceClosed`), `ShellSurface.Configure` (for privileged shell `Overlay` surfaces), `Buffer.Released`, `FrameCredit.Grant` (`PlatformEvent::Frame` carrying `FrameHint`), `PresentationFeedback.Presented` / `Discarded` (`PlatformEvent::PresentationFeedback`), `Output.{Geometry, ModeChanged, Removed, Done}` (staged per output and committed on `Output.Done` into `PlatformEvent::CapsChanged`), `Keyboard.Enter`, `Keyboard.Leave`, and `Keyboard.Key` events (carrying server `Epoch` and `FocusGen` as `Stamp`), answers `Keyboard.Overflow` as [Keyboard overflow](#keyboard-overflow) states, caps each wait at `MAX_EVENTS_PER_WAIT`, and on `Session.Lost` or transport closure runs `reconnect()` when a connector is attached (queuing `PlatformEvent::SurfaceLost` for each live surface) or returns `PlatformError::Disconnected` when reconnect is unconfigured or exhausted |
| `AccessibilitySink` | `update` validates and applies AccessKit `TreeUpdate`s to each surface's local `AccessibilityTree`, enforcing the whole-first-update (`InvalidArgument`) and `MAX_A11Y_NODES` (`Exhausted`) contracts |
| `PlatformTestHooks` (`test-hooks`) | Implements `inject` (`MAX_INJECTED`), `advance_to`, `read_back` (snapshot of the last presented buffer and damage rectangles), `inject_fault` (one-shot per `FaultPort`, including `RequestFrame`, `SetClipboard`, and `GetClipboard`, returning `Busy` if already armed), and `a11y_tree` |

## Commit numbers

Each surface numbers its own commits, as the
[platform interface](platform-interface.md#the-contract) states: 1 for its first
successful `present`, and 1 more for each later one, with no number left out. A
`present` that returns an error takes no number. On the wire, `Surface.Commit`
carries a number that counts the commits of the whole session, so the two differ
as soon as a second surface, such as a menu, has presented. The backend keeps
the surface's number beside each feedback object and reports that one in
`PlatformEvent::PresentationFeedback`.

Two tests in
[`framework/sdk/tests/frame_clock_dual_backend.rs`](../../../framework/sdk/tests/frame_clock_dual_backend.rs)
check this with a main surface and a popup: this backend and the headless one
give the same numbers, and an animation that dropped frames have slowed down
becomes fast again after the popup has presented.

## Keyboard overflow

`Keyboard.Overflow` says that the server dropped ordinary events, because the
client had left too many of them untaken. The backend then queues, behind the
events that it already holds:

1. one `FocusOut` with the stamp of the latest `Keyboard.Enter`, unless a
   `Keyboard.Leave` has followed it or its surface is gone;
2. for each live surface, in the order of their numbers, a
   `PresentationFeedback` with `Discarded` and `commit_seq` 0. The shell then
   draws the surface whole once and presents it, without waiting for another
   change, since the notice of a discarded frame, or a `Configure` to another
   size and one back, may be among the dropped events.

It also empties `clipboard_offer_types()`. It makes up no key release: the
framework releases the held keys when focus leaves, so a key that stays down
through an overflow repeats only after it is pressed again. The current
`Configure`, `Enter` and clipboard offer that the server sends afterwards are
delivered as usual.

A surface whose buffer has another size than the `Configure` that the server
sends again, such as a dialog that the server made smaller, may be drawn whole
twice: for the overflow, and for that `Configure`.

Unit tests in `framework/backend-display/src/lib.rs` (module `overflow`) check
the events of each case: with a held key, without focus, after a `Leave`, after
focus moved without one, after the focused surface is destroyed, and with the
`Enter` in the same wait. The redraw is checked with a real server, where a
frame is discarded during the overflow, in
[`desktop/calc/tests/display_server_e2e.rs`](../../../desktop/calc/tests/display_server_e2e.rs),
and with a protocol peer, after a size and back on two surfaces, in
[`framework/sdk/tests/frame_clock_dual_backend.rs`](../../../framework/sdk/tests/frame_clock_dual_backend.rs).

## Verification

### Platform conformance suite

[`framework/backend-display/tests/conformance.rs`](../../../framework/backend-display/tests/conformance.rs)
(gated on `#![cfg(feature = "test-hooks")]` and covered by `cargo xtask check`'s
feature pass) pairs `DisplayBackend<ChannelTransport>` with an in-process
wire-protocol peer over `ChannelServerEnd`
([`tests/support/mod.rs`](../../../framework/backend-display/tests/support/mod.rs))
that decodes every `kosmo-proto` request, reads client memory snapshots, and
encodes `Welcome`, `Reply`, `AppViewConfigure`, and `BufferReleased` frames.

All 26 platform conformance requirements (`1..=26`, including frame-request
pacing, presentation feedback, clipboard sealing/bounds/focus gating, auxiliary
surface roles, `SurfaceClosed` delivery/cleanup, and `CapsChanged`) pass via
`kosmo_testkit::conformance::check_with_support` and
`conformance::run_subset_with_support` under `DISPLAY_SUPPORT` (`overlay_role:
true`, `request_frame: true`, `clipboard: true`), and all 26 single-defect
negative wrappers (`defect_01`–`26`) fail their target requirement alone —
matching `kosmo-backend-headless`.

### Protocol v1 compatibility fallbacks

All 26 platform interface requirements are wired on `Session` v2+ peers. On
`Session` v1 peers that do not advertise v2 globals (`FrameCredit`, `Output`, or
`Clipboard`), `Presenter::request_frame`, `subscribe_output_updates`, and
`ClipboardPort::{set_clipboard, get_clipboard}` return
`PlatformError::Unsupported` cleanly without mutating live surfaces or closing
the session (covered by unit tests and
[`tests/d3_headless_server.rs`](../../../framework/backend-display/tests/d3_headless_server.rs)).

### Cross-process step-mode tests

[`framework/backend-display/tests/d3_headless_server.rs`](../../../framework/backend-display/tests/d3_headless_server.rs)
spawns the real step-mode `kosmo-server-headless` binary and drives
`DisplayBackend<HostClientTransport>` exclusively through the `kosmo-platform`
traits:

1. **SHM presentation, read-back, and release (`db03_surface_present_shm_readback_and_release`):**
   connects via Unix socket, checks `Capabilities`, `Clock`, and
   `ResourceProvider`, creates a surface, receives `Configure`, draws a
   deterministic pattern directly into the SHM buffer, presents it, verifies
   `Busy` before `Released`, confirms the server's `ReadBack` SHA-256
   `PixelDigest` matches the client buffer byte for byte, and shuts down
   cleanly.
2. **Keyboard and focus `Stamp` delivery (`db03_event_source_keyboard_and_focus_stamps`):**
   receives `FocusIn` with the server's `Epoch` and `FocusGen`, receives `Key`
   press and release events carrying the matching `Stamp` from `InjectInput`,
   and receives `FocusOut` when a second client takes focus.
3. **Server disconnect without restart (`db03_server_disconnect_returns_disconnected_without_panic`):**
   killing the server process causes `DisplayBackend::connect`'s bounded
   reconnect loop to exhaust attempts, `EventSource::wait` to return
   `Err(PlatformError::Disconnected)`, and `Platform::shutdown` to return
   `Ok(())` without panicking.
4. **Reconnect, `SurfaceLost` rebuild, and queue clearing (`db04_reconnect_rebuilds_surface_pixel_identical_and_reclaims_old_handles`):**
   killing and respawning `kosmo-server-headless` on a new epoch (with an
   unconsumed epoch-1 key queued on the socket) triggers automatic reconnect,
   clears stale queued events, delivers exactly
   `[PlatformEvent::SurfaceLost]`, drops the prior `ClientSession` (unmapping
   old SHM buffers; new session starts at `live_buffer_count() == 0`), destroys
   the lost surface locally with zero wire frames, rebuilds the surface on the
   new epoch, and matches pre-restart `ReadBack` pixels byte for byte.
5. **Unconfigured and healthy-session reconnect (`db05_reconnect_without_connector_returns_disconnected_not_unsupported`):**
   calling `DisplayBackend::reconnect()` either without a connector closure or
   on a genuinely live session returns `Err(PlatformError::Disconnected)`
   without poisoning the live session or opening spurious connections.
6. **Mid-round reconnect, inert handles, double reconnect, and create retry (`db06_mid_round_present_reconnect_inert_handles_double_reconnect_and_create_retry`):**
   killing the server right before `present()` triggers mid-round reconnect and
   returns `Ok(())`, keeps the lost `SurfaceId` inert across `request_frame`,
   `present`, `update`, and `buffer` (`Busy`, zero wire frames), preserves the
   undelivered `SurfaceLost` across a second server kill before `wait()` with
   the newest epoch, and retries `create_surface` cleanly after another kill.
7. **v2 `Popup`, `Dialog`, privileged `Overlay`, and hard-killed shell survival (`db07_v2_popup_dialog_shell_overlay_and_shell_kill_survival`):**
   spawns `kosmo-server-headless --v2`, verifies an unprivileged application
   session requesting `SurfaceRole::Overlay` receives `PlatformError::Backend`
   without breaking the session, presents `Main`, task-modal `Dialog` (proving
   visible scanout change and automatic `AppView.AckConfigure`), and `Popup`
   end to end, connects a privileged shell session over `<sock>.shell`
   presenting `SurfaceRole::Overlay` via `ShellSurface` v2, hard-kills the
   shell without graceful teardown, and verifies byte-identical restoration of
   the surviving application's scanout, subsequent buffer commits, and keyboard
   input delivery specifically to the surviving `Dialog`.
8. **Trusted-bar shell `Overlay` bottom fallback and oversized rejection (`db08_trusted_bar_shell_overlay_fallback_and_oversized_rejection`):**
   spawns `kosmo-server-headless --v2 --trusted-bar 24`, verifies a fitting
   shell `Overlay` falls back cleanly to the bottom strip with zero intrusion
   into the top 24 trusted-bar rows (`CMD_READ_BACK_STRIP`), while oversized
   overlays (both encroaching on retry and full-height) fail with
   `PlatformError::InvalidArgument`, reclaim all wire objects and buffers, and
   leave the shell session healthy.
9. **Clipboard v1 `Unsupported` fallback and v2 reconnect upgrade (`db09_clipboard_v1_unsupported_and_v2_reconnect_rebind`):**
   connects to a `Session` v1 server, verifies `set_clipboard` and
   `get_clipboard` return `PlatformError::Unsupported`, kills and restarts
   `kosmo-server-headless --v2` on a newer epoch, reconnects transparently to
   `Session` v2, rebuilds the surface, and completes clipboard copy,
   `OfferAvailable` synchronization, and read-back cleanly.
10. **Two-client cross-process clipboard mediation and server restart (`db10_clipboard_two_client_cross_process_mediation_and_restart`):**
    drives two independent `DisplayBackend<HostClientTransport>` clients over
    Unix sockets against `kosmo-server-headless --v2`, copying a full 4,096 B
    multi-type snapshot after a `Press`–`Release` key sequence, verifying
    `OfferAvailable` delivery on focus gain, rejecting unfocused client access
    and stale serials as `PlatformError::InvalidArgument`, pasting the exact
    sealed snapshot in the second client after provider exit, and verifying an
    empty clipboard after server restart on a newer epoch. Cross-client
    two-calculator application coverage and end-to-end call probes live in
    [`desktop/kosmo/tests/clipboard_vm.rs`](../../../desktop/kosmo/tests/clipboard_vm.rs)
    and
    [`desktop/kosmo/tests/clipboard_call_relations.rs`](../../../desktop/kosmo/tests/clipboard_call_relations.rs).
11. **Keyboard overflow while the focus moves (`db11_overflow_leaves_the_focus_once_when_it_moved_to_another_client`):**
    a client holds a key and takes no event until its queue overflows; the
    release of the key and the `Leave` for a second client are dropped, and the
    client then gets one `FocusOut` with the stamp of its `FocusIn`, no made-up
    key and no `FocusIn`.

### Dynamic logical output updates

`DisplayBackend::subscribe_output_updates()` (probed via
`kosmo-backend-display::subscribe_output_updates`) returns
`Err(PlatformError::Disconnected)` after `shutdown()`,
`Err(PlatformError::Unsupported)` on v1 peers while keeping the session live,
and idempotently binds `InterfaceId::Output` v1 on v2 peers (tracking an
initial primary seed that is confirmed or evicted on the first `OutputDone`
snapshot so removed primary outputs never persist as ghosts). Incoming
`OutputGeometry`/`OutputModeChanged`/`OutputRemoved` updates stage per output
and commit on `OutputDone` into `PlatformEvent::CapsChanged { caps }` (using
the max bounding size across live outputs), updating `DisplayBackend::caps()`
when `EventSource::wait` delivers `CapsChanged` (both for server updates and
`test-hooks` injected events) and automatically re-subscribing while clearing
stale output state across `DisplayBackend::reconnect()`.

This behavior is verified by in-process unit tests in
[`framework/backend-display/src/lib.rs`](../../../framework/backend-display/src/lib.rs)
(covering v2 subscribe/idempotency/staging, v1 unsupported fallback,
output-1-only primary-seed eviction, auto-reconnect on bind, and stale-output
clearing across `reconnect()`), platform conformance Requirement 25 and
single-defect wrapper 25 in
[`framework/backend-display/tests/conformance.rs`](../../../framework/backend-display/tests/conformance.rs)
(26/26 requirements), and cross-process integration coverage in
[`desktop/kosmo/tests/palette_vm.rs`](../../../desktop/kosmo/tests/palette_vm.rs)
and
[`desktop/kosmo/tests/logical_outputs_call_relations.rs`](../../../desktop/kosmo/tests/logical_outputs_call_relations.rs).

## Limits

- Automatic reconnection requires a connector closure (attached by default in
  `DisplayBackend::connect` and explicitly in `from_transport_with_reconnect`);
  if no connector is attached or backoff attempts/restart bounds are exhausted,
  the backend transitions to `PlatformError::Disconnected`.
- `DisplayBackend::reconnect()` silently refreshes `caps()` from the new
  `Welcome` without queuing `PlatformEvent::CapsChanged` and automatically
  re-binds `InterfaceId::Output` when `subscribe_output_updates()` was active.
- Clipboard operations (`set_clipboard`, `get_clipboard`) return
  `PlatformError::Unsupported` on `Session` v1 peers that do not advertise
  `Clipboard`, and on `Session` v2+ peers require both local surface focus and
  a fresh server-routed input trace.
- Accessibility updates are tracked locally for conformance and test read-back;
  forwarding trees to assistive technology remains `planned`.
