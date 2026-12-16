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
- `DisplayBackend::from_transport_with_virtual_clock(transport, clock, resources)`
  shares an `Arc<AtomicU64>` nanosecond virtual clock between the transport and
  `Clock::now` (used by deterministic tests and the conformance suite).
- `DisplayBackend::<HostClientTransport>::connect(socket_path, clock, resources)`
  (on Linux and macOS) connects `HostClientTransport` to a display server
  socket while sharing the caller's injected monotonic clock.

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
| `Platform` | `shutdown` best-effort queues `Destroy` for live `AppView`, `Surface`, non-busy `Buffer`, `Keyboard`, and `Seat` objects, clears local surface/event state, marks the backend shut down, and returns `Ok(())` even after `Disconnected` or repeated calls |
| `Capabilities` | `caps` returns the `PlatformCaps` built from `Welcome`'s output dimensions and accepted `FormatSet` in canonical pixel-format order |
| `Clock` | `now` reads the injected monotonic clock (or shared virtual clock) without advancing it during waits or port calls |
| `ResourceProvider` | `resource` serves read-only bytes from the `BTreeMap<ResourceId, Vec<u8>>` table given at construction, or returns `PlatformError::NotFound` |
| `SurfacePort` | `create_surface` supports `SurfaceRole::Main` (validating format against `caps` (`Unsupported`), `MAX_SURFACES` (`Exhausted`), and `MAX_BUFFER_BYTES` (`InvalidArgument`), allocating shared memory and wire `Buffer`, `Surface`, and `AppView` objects, and assigning a monotonic `SurfaceId` from `1`), and returns `PlatformError::Unsupported` without mutating state for `Popup`, `Dialog`, and `Overlay` until their protocol bindings attach. `destroy_surface` removes the surface, drops server-queued events for it, destroys `AppView`/`Surface`, and destroys `Buffer` immediately (or defers destruction until `Buffer.Released` if still in flight) |
| `Presenter` | `buffer` lends mutable access directly to the surface's shared-memory buffer while not in flight (`Busy` otherwise); `present` checks `MAX_RECTS_PER_PRESENT` (`Exhausted`) and rectangle bounds (`InvalidArgument`), binds a fresh per-commit `PresentationFeedback` object when the server advertises it, sends `Surface.Commit` (propagating the latest active input `trace: u64` when present), and holds the buffer `Busy` until `wait` delivers `PlatformEvent::Released`; `request_frame` binds a persistent per-surface `FrameCredit` mirror on v2+ servers and sends `Surface.RequestFrame` (returning `PlatformError::Unsupported` cleanly on v1 peers that do not advertise `FrameCredit`) |
| `ClipboardPort` | `set_clipboard` and `get_clipboard` check shutdown/fault injection and return `PlatformError::Unsupported` without mutating state until the protocol clipboard bridge attaches |
| `EventSource` | `wait` drains and translates wire `Configure`, `Buffer.Released`, `FrameCredit.Grant` (`PlatformEvent::Frame` carrying `FrameHint`), `PresentationFeedback.Presented` / `Discarded` (`PlatformEvent::PresentationFeedback`), `Keyboard.Enter`, `Keyboard.Leave`, and `Keyboard.Key` events (carrying server `Epoch` and `FocusGen` as `Stamp`), caps each wait at `MAX_EVENTS_PER_WAIT`, and maps transport closure or server violations to `PlatformError::Disconnected` |
| `AccessibilitySink` | `update` validates and applies AccessKit `TreeUpdate`s to each surface's local `AccessibilityTree`, enforcing the whole-first-update (`InvalidArgument`) and `MAX_A11Y_NODES` (`Exhausted`) contracts |
| `PlatformTestHooks` (`test-hooks`) | Implements `inject` (`MAX_INJECTED`), `advance_to`, `read_back` (snapshot of the last presented buffer and damage rectangles), `inject_fault` (one-shot per `FaultPort`, including `RequestFrame`, `SetClipboard`, and `GetClipboard`, returning `Busy` if already armed), and `a11y_tree` |

## Verification

### Platform conformance suite

[`framework/backend-display/tests/conformance.rs`](../../../framework/backend-display/tests/conformance.rs)
(gated on `#![cfg(feature = "test-hooks")]` and covered by `cargo xtask check`'s
feature pass) pairs `DisplayBackend<ChannelTransport>` with an in-process
wire-protocol peer over `ChannelServerEnd`
([`tests/support/mod.rs`](../../../framework/backend-display/tests/support/mod.rs))
that decodes every `kosmo-proto` request, reads client memory snapshots, and
encodes `Welcome`, `Reply`, `AppViewConfigure`, and `BufferReleased` frames.

All 21 supported platform conformance requirements (`1..=18`, `23`, `24` and
`26`, including frame-request pacing and presentation feedback) pass via
`kosmo_testkit::conformance::check_with_support` and
`conformance::run_subset_with_support` under `DISPLAY_SUPPORT` (`overlay_role:
false`, `request_frame: true`, `clipboard: false`), and all 21 single-defect
negative wrappers (`defect_01`–`18`, `23`, `24`, `26`) fail their target
requirement alone — matching `kosmo-backend-headless`.

### Unsupported-extension placeholders

[`framework/backend-display/tests/unsupported.rs`](../../../framework/backend-display/tests/unsupported.rs)
(reusing the shared wire-protocol peer helper in `tests/support/mod.rs`) verifies
that every remaining platform extension whose server protocol bridge is not yet
attached returns `PlatformError::Unsupported` cleanly without mutating live
surfaces or session state: `ClipboardPort::set_clipboard`,
`ClipboardPort::get_clipboard`, `SurfaceRole::Popup`, `SurfaceRole::Dialog`,
`SurfaceRole::Overlay`, dynamic output-capability updates, and session
reconnection (plus v1-peer fallback where `Presenter::request_frame` returns
`PlatformError::Unsupported` when the server does not advertise `FrameCredit`).
Each remaining entry is tracked to be replaced incrementally as its server
protocol slice lands.

### Cross-process step-mode tests

[`framework/backend-display/tests/d3_headless_server.rs`](../../../framework/backend-display/tests/d3_headless_server.rs)
spawns the real step-mode `kosmo-server-headless` binary and drives
`DisplayBackend<HostClientTransport>::connect` exclusively through the
`kosmo-platform` traits:

1. **SHM presentation, read-back, and release:** connects via Unix socket,
   checks `Capabilities`, `Clock`, and `ResourceProvider`, creates a surface,
   receives `Configure`, draws a deterministic pattern directly into the SHM
   buffer, presents it, verifies `Busy` before `Released`, confirms the server's
   `ReadBack` SHA-256 `PixelDigest` matches the client buffer byte for byte,
   and shuts down cleanly.
2. **Keyboard and focus `Stamp` delivery:** receives `FocusIn` with the
   server's `Epoch` and `FocusGen`, receives `Key` press and release events
   carrying the matching `Stamp` from `InjectInput`, and receives `FocusOut`
   when a second client takes focus.
3. **Server disconnect:** killing the server process causes `EventSource::wait`
   to return `Err(PlatformError::Disconnected)` and `Platform::shutdown` to
   return `Ok(())` without panicking.

## Limits

- `DisplayBackend` does not reconnect automatically after a display server
  disconnect; crash recovery and reconnection remain `planned`.
- Accessibility updates are tracked locally for conformance and test read-back;
  forwarding trees to assistive technology remains `planned`.
