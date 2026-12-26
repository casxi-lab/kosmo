# Nested host display backend

The crate `kosmo-server-host` in layer D3 of the `display/` workspace provides
kosmo's nested host display server backend and runnable binary. It pairs
`kosmo-server`'s single-threaded 4-priority event loop with `HostServerTransport`
from `kosmo-server-headless` and presents simulated display outputs inside host
OS windows on Linux (X11) and macOS (AppKit / CoreGraphics).

`kosmo-server-host` is a leaf boundary crate (`export = false`, `pure-core = false`,
`publish = false`) that declares `#![forbid(unsafe_code)]` on both its library
and binary targets. It is the only crate in the repository allowed to depend on
`winit` (`=0.30.13`, `default-features = false`, features `["rwh_06", "x11"]`)
and `softbuffer` (`=0.4.8`, `default-features = false`, features
`["x11", "x11-dlopen"]`), and is registered at the platform boundary for
`window-library`, `threads`, `real-clock`, `arguments`, `environment`,
`exit-code`, and `child-processes`. Socket binding and cleanup are delegated to
`kosmo-server-headless` (`HostServerTransport`, `SocketGuard`, and
`unlink_socket_pair`), so `kosmo-server-host` requires neither `files`,
`local-sockets`, nor `standard-streams`.

The server offers version 2 of `Session` and the interfaces that come with it in
the [display protocol](proto.md), whose major version is still 0. A client of
version 2 can open popups and dialogs and use the clipboard. It can pace its
animations by frame credits, which come with the refreshes of the output, learn
whether and when each of its commits was presented, and hear of changes of the
output. The keys Up, Down, Page Up and Page Down reach it with their own
meanings. A shell gets version 2 of the shell extension, with overlays and
logical outputs. A client that knows only version 1 still connects and is served
in version 1, without all these. No option changes this. The function `server_loop_config` in
[`config.rs`](../../../display/server-host/src/config.rs) gives the
configuration of the program, and the tests use it too.

The design rules that it follows are in the
[platform boundary](../../architecture.md#platform-boundary),
[host backends and device model](../../architecture.md#host-backends-and-device-model),
[host window interface](../../architecture.md#host-window-interface),
[host transport](../../architecture.md#host-transport), and
[host programs](../../architecture.md#host-programs) sections of the
architecture.

## Running it

### Standalone server

Start the nested display server from the repository root:

```sh
cargo run --locked --manifest-path display/Cargo.toml -p kosmo-server-host
```

With explicit output geometry, integer scaling, scan-out format, and socket path:

```sh
cargo run --locked --manifest-path display/Cargo.toml -p kosmo-server-host -- \
  --socket /tmp/kosmo-preview.sock \
  --width 800 --height 480 --scale 2 \
  --refresh-mhz 60000 --format xrgb8888 --epoch 1
```

### Launching a client command

Pass a client command after `--` to launch it automatically once the server's
Unix-domain sockets are bound and the display loop is initialized.
`kosmo-server-host` appends `--display <socket-path>` to the launched command's
argument list and does not wait for the child process when the server exits:

```sh
cargo run --locked --manifest-path display/Cargo.toml -p kosmo-server-host -- \
  --width 800 --height 480 --scale 1 -- \
  <client-cmd> [args...]
```

To run the [one-line calculator](../desktop/calculator.md) as the first
display server client inside the nested host preview window, build `kosmo`
and pass it after `--`:

```sh
cargo build --locked --manifest-path desktop/Cargo.toml --bin kosmo
cargo run --locked --manifest-path display/Cargo.toml -p kosmo-server-host -- \
  --width 480 --height 200 --scale 2 -- \
  desktop/target/debug/kosmo calc
```

### CLI flags and defaults

| Flag | Default | Description |
| --- | --- | --- |
| `--socket <path>` | `$XDG_RUNTIME_DIR/kosmo-display-<pid>.sock` (Linux) or `$TMPDIR/kosmo-display-<pid>.sock` (macOS) | Application rendezvous socket path; the companion shell socket is `<path>.shell`. Both paths are unlinked on clean exit. Fails with a non-zero exit code if omitted and the runtime directory environment variable is unset or empty. |
| `--width <u32>` | `800` | Simulated output width in kosmo pixels (`>= 1`, bounded by `MAX_BUFFER_SIDE`, and together with `--height` bounded by the combined `Xrgb8888` buffer byte limit `MAX_BUFFER_BYTES`, 64 MiB, enforced via `BufferDesc::new`). |
| `--height <u32>` | `480` | Simulated output height in kosmo pixels (`>= 1`, bounded by `MAX_BUFFER_SIDE`, and together with `--width` bounded by the combined `Xrgb8888` buffer byte limit `MAX_BUFFER_BYTES`, 64 MiB, enforced via `BufferDesc::new`). |
| `--scale <u32>` | `1` | Integer nearest-neighbor window scale factor (`>= 1`, checked against overflow of `width * scale` and `height * scale`). |
| `--refresh-mhz <u32>` | `60000` | Monotonic frame pacing rate in millihertz (`>= 1`). |
| `--format <fmt>` | `xrgb8888` | Simulated scan-out pixel format (`xrgb8888`, `rgba8-premul`, `rgb565`, or `argb8888-premul`). |
| `--epoch <u64>` | `1` | Initial display server and device epoch (`>= 1`). |
| `-- <client-cmd> [args...]` | none | Optional child command launched with `--display <socket-path>` appended after the server binds its socket. |

### Tests

Run the deterministic unit and port-conformance tests (opens no OS windows):

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server-host
```

On Linux, run the ignored virtual-display smoke test under `Xvfb` (also executed
in hosted Linux CI):

```sh
CARGO_NET_OFFLINE=true xvfb-run -a -s "-screen 0 800x480x24" \
  cargo test --locked --offline --manifest-path display/Cargo.toml \
  -p kosmo-server-host --test d3_xvfb_smoke -- --ignored --nocapture
```

## Architecture and thread model

### Internal `HostWindow` boundary and `StandInWindow`

`kosmo-server-host` is split cleanly at the internal [`HostWindow`](../../../display/server-host/src/window.rs)
trait:

- **Above `HostWindow`** ([`window.rs`](../../../display/server-host/src/window.rs),
  [`normalize.rs`](../../../display/server-host/src/normalize.rs),
  [`nested.rs`](../../../display/server-host/src/nested.rs)): contains no `winit`
  or `softbuffer` types. It implements:
  - `WindowSpec`: enforces positive dimensions, overflow-checked integer scaling,
    and presence of the preview disclaimer in every window title.
  - `HostInputNormalizer`: tracks pressed physical keys up to `MAX_PRESSED`
    (`32`), drops host OS auto-repeats, duplicate presses, and stray releases,
    stamps emitted `InputRecord` packets with the backend monotonic clock, and
    turns `HostEvent::FocusLost` into `RecordBody::Dropped` +
    `RecordBody::PacketEnd` so the display server synthesizes releases for keys
    held across focus loss.
  - `NestedDisplayDevice`, `NestedInputDevice`, and `NestedServerHost`: implement
    `DisplayDevice`, `InputDevice`, and `ServerHost` on top of any `HostWindow`.
    `NestedDisplayDevice::{add_output, remove_output}` dynamically open and
    close distinct `HostWindow` handles up to `MAX_OUTPUTS = 4` (preserving the
    unchanged `DisplayDevice` and `HostWindow` traits) and emit
    `DisplayEvent::EpochChanged` so `ServerLoop` reconciles added, removed, and
    1-for-1 swapped device outputs while `drain_window_events` drains
    `HostEvent::{FocusGained, FocusLost, CloseRequested}` cleanly without
    corrupting sibling windows. Canonical `PixelDigest` values are computed
    before converting scan-out buffers (`Xrgb8888`, `Rgba8Premul`, `Rgb565`,
    `Argb8888Premul`) to `Xrgb8888` for window presentation; `PanelPower::Off`
    presents an opaque black frame while preserving committed scan-out state;
    commit completion and vblank events follow the backend's monotonic clock
    (`refresh_mhz`) rather than host display vsync.
  - `StandInWindow`: a deterministic in-process `HostWindow` double that lets
    [`display/server-host/tests/d2_nested_conformance.rs`](../../../display/server-host/tests/d2_nested_conformance.rs)
    run the full 10-check (20-case) server port conformance suite and device
    behavior tests without opening any platform window.
- **Below `HostWindow`** ([`keycode.rs`](../../../display/server-host/src/keycode.rs),
  [`scale.rs`](../../../display/server-host/src/scale.rs),
  [`winit_backend.rs`](../../../display/server-host/src/winit_backend.rs)):
  - `keycode_to_hid_usage`: static translation table from physical
    `winit::keyboard::KeyCode` positions to USB HID Keyboard/Keypad Usage Page
    (`0x07`), covering every key in `host_us_keymap()`, all PC modifiers, and
    `F12` as `DEFAULT_STOP_KEY` while ignoring unmapped media/browser keys.
  - `scale_xrgb8888_to_softbuffer`: integer nearest-neighbor pixel replication
    from `Xrgb8888` (`[B, G, R, X]`) scan-out rows into `softbuffer`'s
    `0x00RRGGBB` `u32` buffer format.
  - `scale_damage_rect`: scales a `ScanoutRect` by the integer scale factor into
    a `softbuffer::Rect`.
  - `WinitWindowHandle` and `WinitApp`: the live `winit` + `softbuffer`
    implementation of `HostWindow`.

### Window thread and server thread

The live binary runs two cooperating threads so `ServerLoop` stays
single-threaded while satisfying OS main-thread windowing rules:

1. **OS main thread (`WinitApp`):** owns `winit::event_loop::EventLoop`, creates
   non-resizable windows after `ApplicationHandler::resumed` using exact physical
   pixel sizes (`PhysicalSize::new(width * scale, height * scale)`), manages
   `softbuffer::Context` and `softbuffer::Surface`, scales frames on
   `UserEvent::Present` and `WindowEvent::RedrawRequested`, and translates
   keyboard, focus, and close events into `HostEvent` values.
2. **Server thread (`ServerLoop` + `NestedServerHost<WinitWindowHandle, HostServerTransport>`):**
   drives the single-threaded 4-priority server event loop with a monotonic
   `std::time::Instant` clock and `HostServerTransport::poll_with_extra`.
3. **Lock-bounded handoff:**
   - **Server -> Window:** `WinitWindowHandle::present` writes into a **1-slot
     per-window frame mailbox** (overwriting any unread frame so the server
     thread never blocks on host presentation) and wakes the event loop with
     `EventLoopProxy::send_event`.
   - **Window -> Server:** `WinitApp` pushes events into a bounded `HostEvent`
     queue (`MAX_PENDING_HOST_EVENTS = 256`, preserving `FocusLost` and
     `CloseRequested` even under key bursts) and triggers `WakeHandle::wake()`
     to wake `poll(2)` immediately.
   - **Clean shutdown:** `WindowEvent::CloseRequested` enqueues
     `HostEvent::CloseRequested` without calling `event_loop.exit()` immediately.
     The server thread drains the shutdown flag, exits its loop, closes windows
     via `close_windows()`, and sends `UserEvent::Shutdown`; `WinitApp` destroys
     remaining surfaces/windows and exits the event loop, after which the main
     thread joins the server thread and `SocketGuard` unlinks both Unix sockets.

## Platform differences

### Linux

- **X11 only:** `winit` and `softbuffer` are compiled with X11 support only and
  without Wayland features. On Wayland desktop sessions, the server runs through
  XWayland when `DISPLAY` is available.
- **Dynamically loaded X11 libraries:** at runtime, `winit` and `softbuffer`
  (`x11-dlopen`) load seven shared libraries via `dlopen`:
  - `libX11.so` (`libx11-6`)
  - `libXcursor.so` (`libxcursor1`)
  - `libX11-xcb.so` (`libx11-xcb1`)
  - `libXi.so` (`libxi6`)
  - `libxkbcommon.so` (`libxkbcommon0`)
  - `libxcb.so` (`libxcb1`)
  - `libxkbcommon-x11.so` (`libxkbcommon-x11-0`)
- **Default socket directory:** `$XDG_RUNTIME_DIR/kosmo-display-<pid>.sock`.
- **CI verification:** hosted Linux CI runs `d3_xvfb_smoke` under `xvfb-run`
  after `cargo xtask check`, verifying that a real X11 window opens, presents at
  least one `Xrgb8888` frame through `softbuffer::Buffer::present()`, receives
  `DisplayEvent::Completed`, and exits cleanly.

### macOS

- **AppKit and CoreGraphics on the main thread:** `EventLoop::run_app` executes
  on the OS main thread as required by AppKit, presenting software buffers via
  `softbuffer`'s CoreGraphics backend.
- **Default socket directory:** `$TMPDIR/kosmo-display-<pid>.sock`.
- **Verification scope:** real macOS window opening and clean exit are checked
  locally on macOS developer machines; there is no hosted macOS CI job.
- **`F12` media-key caveat:** `F12` is the default reserved stop key
  (`DEFAULT_STOP_KEY`). On macOS systems with default media-key behavior, the OS
  may intercept `F12` (for example as volume up) before it reaches the preview
  window; enable standard function keys in macOS keyboard settings or press
  `Fn+F12` to deliver `KeyCode::F12` to kosmo.

## Limits

- **Preview disclaimer:** every host window title carries the disclaimer
  `kosmo (preview — does not represent device behavior)`. A host run does not
  test target hardware frame timing, system-call isolation, device drivers,
  memory limits, or power loss.
- **No native Wayland:** Linux support is X11 (or XWayland) only in this release.
- **No pointer or touch input:** cursor motion, mouse buttons, scroll wheels,
  pinch gestures, and touch events are silently dropped.
- **Clipboard of the server only:** what a client copies can be pasted into the
  clients of the same server. The clipboard of the host system is neither read
  nor written, so nothing can be copied to or from other programs of the host.
- **First steps of an animation:** after a pause the first two steps of an
  animation can come at once, and the server and each client count time from
  their own start. So a step can count as late, or be replaced before it is
  shown, and the client then leaves out some steps for a short time.
- **Single-window CLI launcher:** the runnable binary opens a single simulated
  output window from CLI flags, while dynamic multi-window output management is
  exercised in `NestedDisplayDevice<StandInWindow>` tests.
- **No HiDPI logical scaling:** windows are sized directly in physical pixels
  (`width * scale` by `height * scale`) with `resizable = false` and integer
  nearest-neighbor scaling; OS display scale factors do not rescale kosmo
  coordinates.
- **Physical `HOST_US` key mapping:** keys are translated by physical scancode
  position into USB HID usages and interpreted by `host_us_keymap()`, so non-US
  host keyboard layouts produce US-ANSI characters.

## Requirements

Tests live in `display/server-host/src/` (unit tests for `window`, `normalize`,
`nested`, `keycode`, `scale`, `winit_backend`, and CLI parsing in `main`) and
`display/server-host/tests/`:

1. **Port conformance and nested device behavior:** all 10 server port checks
   (20 positive and negative cases), timer-driven vblank/completion/release
   ordering, pre-conversion `PixelDigest` across all four pixel formats, panel
   power off/on presentation, `FocusLost` synthetic release via `ServerLoop`,
   `CloseRequested` teardown, `WindowSpec` validation, and dynamic multi-window
   `NestedDisplayDevice<StandInWindow>::{add_output, remove_output}` isolation,
   cap enforcement, 1-for-1 primary replacement, and `EpochChanged`
   reconciliation run deterministically against `StandInWindow` with zero OS
   windows opened. Tests:
   [`display/server-host/tests/d2_nested_conformance.rs`](../../../display/server-host/tests/d2_nested_conformance.rs).
2. **Protocol version of the program:** with the configuration of the program,
   Up, Down, Page Up and Page Down reach a client of version 2 with their own
   meanings and a client of version 1 as `Char('\0')`, as they do in version 1
   of the protocol; and over 64 refreshes, a client that commits once for each
   frame credit gets exactly one credit in each refresh and has every commit
   presented, none discarded. Tests, in the same file:
   `the_program_keeps_the_meaning_of_the_scroll_keys` and
   `every_refresh_gives_one_frame_credit_and_every_commit_is_presented`.
3. **Linux Xvfb presentation smoke test:** opens a real X11 preview window under
   `Xvfb`, allocates and writes a non-black `Xrgb8888` scan-out, commits one
   frame through `NestedDisplayDevice`, verifies `softbuffer::Buffer::present()`
   completes and `DisplayEvent::Completed` arrives, and tears down cleanly.
   Tests:
   [`display/server-host/tests/d3_xvfb_smoke.rs`](../../../display/server-host/tests/d3_xvfb_smoke.rs).
