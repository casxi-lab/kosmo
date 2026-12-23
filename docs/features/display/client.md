# Display client and host transport

The library `kosmo-client` in layer F0 of the `framework/` workspace is kosmo's
exported display protocol client library. It defines the OS-neutral
`ClientTransport` port trait, a deterministic in-process `ChannelTransport`,
the Unix-socket and shared-memory `HostClientTransport`, the stateful
`ClientSession`, and the shared client transport conformance suite. Together
with the server end of the host transport (`HostServerTransport`) and the
step-mode binary in `kosmo-server-headless`, it connects application processes
to the display server across processes without external crates in `framework/`.

kosmo defines `ClientTransport` in `kosmo-client`, while krepi implements the
device transport for target hardware; kosmo has zero dependencies on krepi
crates.

`kosmo-client` is an exported library crate (`export = true`,
`pure-core = false`, `publish = false`) that depends only on `kosmo-types` and
`kosmo-proto` with zero external crates.io dependencies. It is registered at the
platform boundary for `local-sockets` and `shared-memory`, sets
`#![deny(unsafe_code)]`, and confines every `unsafe` block and `extern "C"`
declaration to a single module (`framework/client/src/host_sys.rs`) compiled
only on Linux and macOS. The design rules that it follows are in the
[client transport port](../../architecture.md#client-transport-port),
[transport rules](../../architecture.md#transport-rules),
[host transport](../../architecture.md#host-transport),
[host programs](../../architecture.md#host-programs),
[stepping two processes](../../architecture.md#stepping-two-processes), and
[platform boundary](../../architecture.md#platform-boundary) sections of the
architecture.

## Provisional status

The display wire protocol (`kosmo-proto`), the `ClientTransport` wire framing
over host sockets, and the step-mode control channel format remain
**`v0 (provisional)`** until display protocol v0 is frozen. Per-frame bounds
(`MAX_FRAME = 512` and, from `Session` v2, `MAX_FRAME_V2 = 8_192`), queue
capacities (`C_R = 64`, `C_E = 64`), and host transport headers are reviewed
alongside device transport measurements at v0 freeze.

## Using it

[`kosmo-client`](../../../framework/client/src/lib.rs) exposes:

- `ClientTransport`, `WaitEnd`, and `TransportError` in
  [`transport.rs`](../../../framework/client/src/transport.rs);
- `ChannelTransport`, `ChannelMemory`, `ChannelServerEnd`, and
  `ChannelServerMemory` (on Linux and macOS, for tests) in
  [`channel.rs`](../../../framework/client/src/channel.rs);
- `HostClientTransport` and `HostClientMemory` (on Linux and macOS) in
  [`host.rs`](../../../framework/client/src/host.rs);
- `ClientSession`, `WelcomeInfo`, `ClientEvent`, `ShellExtensionEvent`, and
  `ClientError` in [`session.rs`](../../../framework/client/src/session.rs),
  plus crate-root re-exports of the protocol types referenced in the
  `ClientSession` API (`DamageRectList`, `ObjectId`, `RawDamageRect`,
  `SHELL_MANAGER_VERSION`, `ShellLayer`, `ShellStopOutcome`, `ShellStopScope`,
  `ShellSurfaceRole`, `ShellViewRole`, and `ViolationReason`);
- `ReconnectPolicy`, `ReconnectLoop`, `ReconnectOutcome`, and `ReconnectError`
  in [`reconnect.rs`](../../../framework/client/src/reconnect.rs);
- The shared conformance harness (`ConformanceRig`, `ChannelRig`,
  `HostPipeRig`, and checks `1..=10`; on Linux and macOS) in
  [`conformance.rs`](../../../framework/client/src/conformance.rs).

`kosmo-sdk` also re-exports `kosmo_client` for crates in `desktop/`.

Run the client transport conformance suite and cross-process integration tests
from the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-client
```

## ClientTransport contract

`ClientTransport` exposes six OS-neutral methods over an associated `Memory`
handle:

| Method | Role |
| --- | --- |
| `call(frame, mem, reply, deadline)` | Sends a synchronous request frame (optionally attaching `mem`) and blocks until the reply arrives or `deadline` expires; timeout closes the connection |
| `send(frame)` | Non-blockingly queues an asynchronous request frame; returns `TransportError::QueueFull` without closing when `C_R = 64` requests are in flight |
| `take_event(out)` | Non-blockingly pops the next queued server event frame into `out`, returning `TooLarge` without consuming if `out` is too small |
| `wait(deadline)` | Waits until at least one event is readable (`WaitEnd::Events`), `deadline` expires (`WaitEnd::Deadline`), or no events can arrive (`WaitEnd::Idle`) |
| `create_memory(len)` | Allocates a writable shared-memory object of `len` bytes (`1..=MAX_BUFFER_BYTES`) |
| `memory_mut(mem)` | Returns mutable access to the bytes backing `mem` |

### Numbered transport requirements (`1..=10`)

The conformance suite in
[`framework/client/src/conformance.rs`](../../../framework/client/src/conformance.rs)
verifies 10 numbered requirements (each with positive and negative checks)
identically on both `ChannelTransport` and `HostClientTransport` via
[`framework/client/tests/d1_transport_conformance.rs`](../../../framework/client/tests/d1_transport_conformance.rs):

1. **Memory allocation and mutable views:** `create_memory` allocates writable,
   zero-initialized buffers up to `MAX_BUFFER_BYTES` and `memory_mut` returns
   distinct mutable slices; zero-length requests return `InvalidMemory`,
   oversized requests return `TooLarge`, and handles belonging to a different
   transport instance are rejected with `InvalidMemory`.
2. **Synchronous `call` without memory:** a valid request frame returns the
   exact server reply bytes; frames larger than `MAX_FRAME_V2`, in a session
   of any version, and undersized reply slices return `TooLarge` without
   panicking.
3. **Synchronous `call` with attached memory:** attaching a `Memory` handle
   transfers the exact client-written bytes to the server side; attaching a
   foreign memory handle is rejected with `InvalidMemory`.
4. **Asynchronous `send` FIFO and `C_R` backpressure:** queued frames arrive in
   exact FIFO order; frames larger than `MAX_FRAME_V2` return `TooLarge`, and
   exceeding `C_R` (`64`) in-flight requests returns `QueueFull` without closing
   the connection.
5. **Event FIFO and monotonic `events_taken` cursor:** `take_event` delivers
   server events in FIFO order and advances the acknowledged `events_taken`
   cursor only as events are actually taken; unconsumed events and synchronous
   replies never advance `events_taken`.
6. **Reply/event demultiplexing and backpressure:** replies and events never
   cross channels (`call` receives only replies even while events are queued,
   and `take_event` returns only events); pipelined calls and queued bursts
   preserve per-channel ordering under bounded capacity.
7. **`wait(deadline)` outcomes:** returns `WaitEnd::Events` when an event is
   ready, `WaitEnd::Deadline` when `deadline` is reached without events, and
   `WaitEnd::Idle` on non-blocking channel waits with no pending work.
8. **Framing bounds and malformed wire rejection:** an undersized `take_event`
   buffer returns `TooLarge` without dropping the queued event; on the host
   transport, invalid frame kinds, reserved flags, oversized lengths, and
   unexpected second replies close the connection cleanly without panicking.
9. **Disconnect and call timeout closure:** server disconnect causes subsequent
   transport calls to return `TransportError::Closed` without panicking; a
   synchronous `call` whose deadline expires returns `TransportError::Timeout`
   and closes the connection.
10. **Repeated shared-memory lifecycle:** repeated allocate, attach, read, and
    drop cycles release descriptors and mappings cleanly without exhaustion or
    byte aliasing between allocations.

## Implementations

### In-process `ChannelTransport`

`ChannelTransport` and `ChannelServerEnd` provide a thread-safe, deterministic,
bounded in-process transport with `#![forbid]`-compatible safe Rust (zero
`unsafe`), an injected virtual `MonoTime` clock, and an optional synchronous
`step_hook` invoked during `call` and `wait` so tests can drive a protocol peer
deterministically on one thread.

### Host Unix-socket and shared-memory transport

`HostClientTransport` (in `kosmo-client`) and `HostServerTransport` (in
`kosmo-server-headless`) communicate over `AF_UNIX` `SOCK_STREAM` sockets with
`SCM_RIGHTS` file-descriptor passing and OS shared memory:

- **Shared memory:** Linux uses sealed anonymous descriptors (`memfd_create`
  with `F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`); macOS uses `shm_open` +
  `shm_unlink` + `ftruncate`. The server maps received descriptors read-only
  and validates file type and byte length before reading rows.
- **Zero external crates on the client:** `HostClientTransport` isolates its
  `extern "C"` syscalls (`sendmsg`, `recvmsg`, `poll`, `ftruncate`, `mmap`,
  `munmap`, and `fcntl` on both Linux and macOS; `memfd_create` on Linux;
  `setsockopt`, `shm_open`, `shm_unlink`, and `getpid` on macOS) inside
  `framework/client/src/host_sys.rs`, with compile-time
  `size_of`/`offset_of` layout assertions for `msghdr` and `cmsghdr`.
- **Framed wire header:** every transport message starts with a 12-byte
  little-endian header `[kind: u8, flags: u8, payload_len: u16, count: u64]`:
  - Client-to-server kinds: `1` (`Call`, optional `FLAG_HAS_FD = 1`), `2`
    (`Queued`), `3` (`ClientAck`, empty payload carrying `events_taken`).
  - Server-to-client kinds: `4` (`Reply`), `5` (`Event`), `6` (`ServerAck`,
    empty payload carrying `requests_taken`), `7` (`Cancel`, 4-byte scope
    payload delivered synchronously to the registered cancel handler).
- **Counted acknowledgements:** client messages piggyback `events_taken` and
  server messages piggyback `requests_taken`. When either side has taken frames
  and has nothing else to send before waiting, it emits a standalone ack
  message so backpressure (`C_R` and `C_E`) stays accurate.

## `ClientSession`

`ClientSession<T: ClientTransport>` manages the stateful display protocol over
any `ClientTransport`:

- Performs the synchronous `Session.Hello` / `Welcome` handshake and stores
  negotiated `WelcomeInfo` (active `Epoch`, accepted `FormatSet`, output
  dimensions, `Session` version, and advertised global interfaces).
- Tracks client object IDs in `ObjectTable`, cumulative `queued_before`
  counters, bound `Seat` and `Keyboard` objects, and per-buffer busy state
  between `Surface.Commit` and `Buffer.Released` (rejecting writes, re-commits,
  or `Buffer.Destroy` while busy with `ClientError::BufferBusy`).
- Automatically replies `Session.Pong` to server `Ping` events, silently drops
  keyboard focus and key events carrying a stale epoch (`epoch != welcome.epoch`),
  consumes `Session.Lost(epoch)` on `Session` v2+ (dropping mismatched epochs
  and transitioning to lost/closed on `epoch == welcome.epoch` while emitting
  `ClientEvent::SessionLost { epoch }` so callers can hand off to
  `ReconnectLoop`), closes the session on any protocol decode error (the sole
  exception is an `UnknownOperation` frame other than `Session.Lost`, which is
  forwarded to the optional extension hook when installed), and maps transport
  closure or server `Violation` events to closed session errors.
- Supports `Session` v2 core views and auxiliary surfaces (`create_app_view_v2`,
  `create_dialog`, `ack_configure`, `take_configure_serial`, `create_popup`,
  `reposition_popup`, `destroy_popup`, `ClientEvent::PopupConfigure`, and
  `ClientEvent::PopupDismissed`) alongside v1 compatibility.
- Supports the privileged shell extension v1 and v2
  (`WelcomeInfo::has_shell_manager`, `bind_shell_manager`,
  `create_shell_surface` negotiating v1/v2 from the bound `ShellManager`,
  `activate_view`, `focus_view`, `request_stop`,
  `set_shell_surface_placement`, `set_shell_surface_placement_v2`,
  `set_shell_surface_visible`, `set_shell_surface_layer`,
  `add_logical_output`, `remove_logical_output`,
  `destroy_shell_surface`, `destroy_shell_manager`, `pop_shell_event`,
  `has_shell_events`, and `wait_any_events`), routing all
  `ShellExtensionEvent`s (including v2 `ViewReady`, `ViewUnresponsive`,
  `ViewRecovered`, and `AppDialogRequested`) to a dedicated queue separate from
  `ClientEvent` so standard application event queues never receive
  shell-extension frames.
- **Logical output global subscription (`Output` v1):** `WelcomeInfo::has_output`,
  `ClientSession::bind_output`, and `ClientSession::destroy_output` manage
  `InterfaceId::Output` v1 subscriptions (returning
  `ClientError::UnsupportedInterface` on v1 peers), decoding
  `ClientEvent::{OutputGeometry, OutputModeChanged, OutputRemoved, OutputDone}`.
  Behind the default-off `call-probes` feature, `add_logical_output` and
  `remove_logical_output` record `kosmo-client::add_logical_output` and
  `kosmo-client::remove_logical_output`.
- **Clipboard mediation (`Clipboard` v1, zero external dependencies):**
  `WelcomeInfo::has_clipboard`, `ClientSession::bind_clipboard`,
  `destroy_clipboard`, `clipboard_set_snapshot`, `clipboard_read_snapshot`,
  `clipboard_clear`, and `clipboard_offer` drive object `13` (`Clipboard` v1)
  over negotiated `MAX_FRAME_V2` (`8_192` B) frames on `Session` v2+ peers
  (returning `ClientError::UnsupportedInterface` cleanly on v1 peers without
  closing the session), consuming the reserved `Clipboard.SnapshotData` frame
  immediately ahead of `Reply(Ok)` into a single bounded slot, exposing
  `ClientEvent::ClipboardOfferAvailable`, and silently discarding late frames
  for retired handles. Behind the default-off `call-probes` feature, validated
  writes and reads record `kosmo-client::clipboard_set` and
  `kosmo-client::clipboard_read`.

## Reconnection

[`reconnect.rs`](../../../framework/client/src/reconnect.rs) implements
reconnection after a display-server restart while keeping the six-method
`ClientTransport` trait unchanged: callers supply a connector closure
`FnMut() -> Result<T, TransportError>`, an injected `MonoTime` clock closure,
and a wait callback outside the trait.

- **Deterministic backoff and restart bounds:** `ReconnectPolicy` configures
  saturating exponential backoff (`min(initial_backoff_ns << k, max_backoff_ns)`),
  per-cycle `max_attempts`, lifetime `max_restarts`, and optional per-attempt
  `handshake_timeout_ns`. `ReconnectPolicy::host_default()` sets
  `max_attempts = 6`, `max_restarts = 8`, `handshake_timeout_ns = Some(2_000_000_000)`
  (2 s per-attempt handshake deadline), and a `310 ms` total backoff schedule
  (`10 + 20 + 40 + 80 + 160 ms`, using `host_backoff_wait` on Linux and macOS),
  so refused connections fail cleanly to `ReconnectError::AttemptsExhausted` in
  `<= 400 ms` while a peer that accepts and stalls without replying to
  `Session.Hello` bounds out at `6 * 2 s + 310 ms` (~12.31 s).
- **Strictly newer epoch and non-regressing client IDs:** `ReconnectLoop`
  checks `RestartLimitExceeded` and `IdSpaceExhausted` before invoking the
  connector, verifies that the restarted server's `Welcome.epoch` is strictly
  greater than the previous epoch (rejecting `0`, equal, or regressed epochs),
  resets `ObjectTable`, `queued_before = 0`, and `commit_seq = 1`, and advances
  client object IDs monotonically (`min_next_id = prev_last_id + 1`) so
  previous-epoch handles never alias new objects and fail locally with
  `ClientError::InvalidState` without emitting wire frames.
- **Call probe:** behind the default-off `call-probes` feature,
  `ReconnectLoop::reconnect_from` (via internal `reconnect`) records
  `kosmo-client::reconnect`.

## Step-mode headless server binary

The binary `kosmo-server-headless`
([`display/server-headless/src/main.rs`](../../../display/server-headless/src/main.rs))
runs `ServerRunner` over `HostServerTransport` in deterministic step mode with
no wall clock:

```sh
kosmo-server-headless --socket <sock> --control <ctrl> [--width <u32>] [--height <u32>] [--epoch <u64>] [--format <fmt>] [--trusted-bar <u32>] [--shell-ping-interval <u64>] [--v2]
```

It binds `<sock>` for application clients, `<sock>.shell` for the shell
endpoint, and `<ctrl>` for a single test-driver control connection. While
waiting for a control command, it drains client socket bytes into bounded
queues without dispatching them so clients never block on full socket buffers.
The control channel exposes the virtual-clock runner operations plus clean
shutdown:

| Tag | Command | Payload and reply |
| --- | --- | --- |
| `1` | `Step` | `expected_client_msgs: u64`; waits until cumulative inbound client messages reach the count, runs `ServerRunner::run_until_idle`, flushes outbound frames, and replies `[0, req_delta: u64, evt_delta: u64]` |
| `2` | `AdvanceTime` | `target_ns: u64`; calls `ServerRunner::advance_time`, flushes outbound frames, and replies `[0]` |
| `3` | `InjectInput` | `instance: u32, time_ns: u64, body_tag: u8` (`0` followed by `usage_page: u16, usage_id: u16, state: u8` where `0` = release and `1` = press; `1` = `PacketEnd`; `2` = `Dropped`); injects into `ServerRunner` and replies `[0]` |
| `4` | `ReadBack` | `display_idx: u32, output_id: u32` (when `display_idx == 0`, resolves by server-global logical output ID including server-hosted virtual outputs); replies `[0]` if none or `[1, width, height, stride, format_code, sha256: [u8; 32]]` |
| `5` | `Stop` | replies `[0]` and exits cleanly with status `0`, unlinking its socket paths |
| `6` | `QuerySession` | `peer_id: u64`; replies `[is_closed: u8, live_child_objects: u32, live_connections: u32, buffer_memory_count: u32]` |
| `7` | `GetProbes` | no payload; replies `[0, count: u32, (len: u32, utf8_bytes)...]` with sorted recorded server probes (empty when built without `call-probes`) |
| `8` | `PingSession` | `peer_id: u64, send: u8`; optionally sends `Session.Ping` and replies `[found: u8, sent: u8, pending_count: u32, oldest_age_ns: u64]` |
| `9` | `SetPolicy` | `normal: u8` (`0` disconnect policy, `1` normal policy); updates trusted indicator policy, runs to idle, and replies `[0]` |
| `10` | `ReadBackStrip` | `display_idx: u32, output_id: u32, rows: u32` (when `display_idx == 0`, resolves by server-global logical output ID including server-hosted virtual outputs); replies `[0]` if none or `[1, width, height, stride, format_code, sha256: [u8; 32]]` for the top `rows` strip |
| `11` | `EmitLost` | `epoch: u64`; calls `ServerRunner::broadcast_session_lost(Epoch::new(epoch))`, flushes outbound frames, and replies `[0, notified_count: u32]` |

Cross-process integration tests in
[`framework/client/tests/d2_headless_server.rs`](../../../framework/client/tests/d2_headless_server.rs)
verify handshake/bind/`Ping`-`Pong`, SHM buffer creation and `Configure`,
committed pixels matching `ReadBack` SHA-256 `PixelDigest` and `Buffer.Released`,
busy-buffer rejection, `InjectInput` focus/key `Stamp` delivery (including
coalesced `Keyboard.Leave` and concurrent `ClientAck` regression checks), clean
teardown, server disconnect error handling, stale-epoch event dropping,
cross-process `CMD_EMIT_LOST` broadcast and reconnect recovery (`hr01`),
handshake-flap backoff recovery (`hr02`), privileged `.shell` socket
reconnect re-authentication with non-privileged application `PermissionDenied`
denial (`hr03`), and v2 max-bounds (`4_096` B payload, 8 × 64 B tags) clipboard
round-trip, unmatched read, stale-serial `PermissionDenied`, clear, destroy
rebind, and v1 `UnsupportedInterface` checks. Cross-process shell-extension tests in
[`framework/client/tests/d3_shell_extension.rs`](../../../framework/client/tests/d3_shell_extension.rs)
verify unprivileged `Bind(0x0100)` rejection, singleton shell role enforcement,
`ShellSurface` placement and commits, `ActivateView` focus switching,
`RequestStop` delivery, and separation of `ShellExtensionEvent` from
`ClientEvent`.

## Limits

- Host transport is a development-host boundary (Linux and macOS) and not the
  target device's security boundary; device-side supervisor restart integration
  lives in krepi, and a C ABI binding for `kosmo-client` remains `planned`.
