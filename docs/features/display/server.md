# Display server

The libraries `kosmo-server` and `kosmo-server-headless` in the `display/`
workspace assemble kosmo's display server above the tier A trusted-core pure
cores (`kosmo-scene`, `kosmo-focus`, `kosmo-surface`, `kosmo-indicator`, and
`kosmo-capture`), software compositor (`kosmo-compositor`), and replaceable
[window policy](wm.md) (`kosmo-wm`). `kosmo-server` provides the authenticated
session policy table, per-session resource quotas, privileged shell-extension
dispatch (`ShellManager` `0x0100`, `ShellSurface` `0x0101`), `WindowPolicy`
integration, tier A final-frame [trusted presentation](trusted-presentation.md)
and default-off test-build capture harness (`test-capture`), device and
transport port traits, input pipeline, key-map engine, 4-priority
single-threaded event loop, and server-side port conformance suite.
`kosmo-server-headless` provides deterministic in-process implementations of
every server port, re-exports `FullscreenPolicy` from `kosmo-wm`, and provides
canonical `PixelDigest` computation (whole frame and reserved strip) via pinned
`sha2` (`=0.11.1`) and `ServerRunner` for virtual-clock verification.

kosmo defines the server-side device, session transport, and stop-request port
traits in `kosmo-server`, while krepi's integration entry point implements those
ports for the device drivers and supervisor control endpoint; kosmo has zero
dependencies on krepi crates.

Both `kosmo-server` and `kosmo-server-headless` use `std`, `#![forbid(unsafe_code)]`,
no floating point, no `HashMap` or `HashSet`, and read no wall clock or
filesystem. `kosmo-server` has no external crates.io dependencies;
`kosmo-server-headless` uses `sha2` (`=0.11.1`, `default-features = false`) for
pixel digests. The design rules that they follow are in the
[execution model](../../architecture.md#execution-model),
[port structure](../../architecture.md#port-structure),
[display device port](../../architecture.md#display-device-port),
[minimal frame-buffer subset](../../architecture.md#minimal-frame-buffer-subset),
[holder handover](../../architecture.md#holder-handover),
[input device port](../../architecture.md#input-device-port),
[stop-request port](../../architecture.md#stop-request-port),
[client transport port](../../architecture.md#client-transport-port),
[key maps](../../architecture.md#key-maps),
[stop key](../../architecture.md#stop-key), and
[server-side script runner](../../architecture.md#server-side-script-runner)
sections of the architecture.

## Provisional status

Port structure, the single-threaded execution model, the key-map engine, and
the server's side of the stop-key path follow fixed architectural boundaries, as
do the fixed device-model shapes (one display device service per display engine
with `1..=MAX_OUTPUTS` outputs, one input device service per device, hardware
transform enumeration with software rotation fallback, one plane per output, and
device-provided or timer-synthesized vblank events).

The following port and handover details remain **`v0 (provisional)`**:

- Display and input port operation signatures, event variants, error variants,
  and descriptor fields outside the fixed engine/plane/transform/vblank rules.
- The minimal frame-buffer subset profile capability flags and degraded-mode
  details.
- Two-holder scan-out handover behavior between the display server and krepi's
  minimal recovery client.
- Omission of mode lists, runtime mode switching, panel brightness, and
  backlight control in the v0 ports.
- `SessionTransport` frame-boundary and cursor rules tied to protocol v0.

These provisional details are reviewed when device driver or hardware
integration measurements arrive and when protocol v0 is frozen.

## Using it

[`kosmo-server`](../../../display/server/src/lib.rs) exposes `ServerCore`,
`ServerLoop`, `ServerLoopConfig`, `PolicyTable`, `WindowPolicy`, `InputPipeline`,
`Keymap`, `host_us_keymap`, the port traits (`ServerHost`, `DisplayDevice`,
`InputDevice`, `SessionTransport`, `StopPort`), and `run_port_conformance`.
[`kosmo-server-headless`](../../../display/server-headless/src/lib.rs) exposes
`HeadlessServerHost`, `HeadlessDisplayDevice`, `HeadlessInputDevice`,
`HeadlessSessionTransport`, `HeadlessStopPort`, `HeadlessConformanceDriver`,
`FullscreenPolicy`, `PixelDigest`, and `ServerRunner`.

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server-headless
```

## Device, transport, and stop ports

All port operations on `DisplayDevice`, `InputDevice`, `SessionTransport`, and
`StopPort` are non-blocking. `ServerHost::wait` is the single waiting point for
the event loop and inspects every port source without blocking on headless runs.
Port signatures use only port-local value types and `kosmo-types` primitives
(`InputRecord`, `HidUsage`, `MonoTime`, `PixelFormat`), never protocol wire
types or OS handles.

### Port conformance requirements

The server-side port conformance suite in
[`port_conformance.rs`](../../../display/server/src/port_conformance.rs) runs
10 checks (20 positive and negative cases) via `run_port_conformance`:

1. **Monotonic clock and non-blocking `ServerHost::wait`:** `now()` is
   monotonic non-decreasing; `wait(Some(deadline))` returns `Deadline` when idle
   and `Ready` when work is pending (even past an expired deadline);
   `wait(None)` on a headless host returns `Idle` when no work is pending.
2. **Display output enumeration (`DisplayDevice::info`):** exposes a valid
   `DeviceEpoch` (`>= 1`), `1..=MAX_OUTPUTS` (`4`) outputs, non-zero dimensions
   and `refresh_mhz`, transforms containing `Transform::Identity`, and
   consistent capabilities; operations on an invalid `OutputId` return
   `DeviceError::InvalidArgument`.
3. **Scan-out allocation (`DisplayDevice::alloc_scanout`):** allocates up to
   `max_scanouts` distinct handles per output with `stride >= width * bpp`;
   exceeding `max_scanouts` returns `DeviceError::Exhausted`, and unsupported
   formats or invalid outputs return `Unsupported` / `InvalidArgument`.
4. **Scan-out writing (`DisplayDevice::write_scanout`):** writes in-bounds
   rectangles cleanly, rejects out-of-bounds rectangles with
   `DeviceError::InvalidArgument`, and rejects handles from older epochs with
   `DeviceError::StaleHandle`.
5. **Atomic commits (`DisplayDevice::commit`):** accepts at most
   `MAX_COMMIT_RECTS` (`16`) damage rectangles, delivers `Completed { commit, time }`,
   and rejects a concurrent second commit on the same output with
   `DeviceError::Busy` and oversized damage with `InvalidArgument`.
6. **Panel power (`DisplayDevice::set_power`):** switches `On`, `Standby`, and
   `Off` when `capabilities.panel_power` is `true`, returns
   `DeviceError::Unsupported` when `false`, and returns
   `DeviceError::InvalidArgument` for unknown outputs.
7. **Display ownership handover:** normal writes and commits succeed while held,
   `HolderLost` causes subsequent writes/commits to return
   `DeviceError::NotHolder`, `EpochChanged` invalidates prior handles with
   `DeviceError::StaleHandle`, and re-reading `info()` plus reallocating
   scan-outs restores presentation.
8. **Input device port (`InputDevice`):** `info()` returns valid epoch,
   category (`Keyboard` or `Buttons`), layout hint, and registered reserved keys;
   `take_records` drains `InputRecord` packets non-blockingly; `EpochChanged`
   and `Removed` discard stale prior-epoch records; `query_state` never appends
   more than `MAX_PRESSED` (`32`) usages.
9. **Session transport (`SessionTransport`):** all 10 non-blocking operations
   (`accept`, `take_call`, `take_queued`, `reply`, `post`, `events_taken`,
   `close`, `ended`, `copy_rows`, `drop_memory`) preserve `MAX_FRAME` message
   boundaries and the `events_taken` read cursor; `copy_rows` returns
   `CopyFault::OutOfBounds` on out-of-range rectangles and
   `CopyFault::MappingFault` on faulted shared memory; oversized frames are
   rejected without corrupting subsequent frames.
10. **Stop-request port (`StopPort`):** `request` submits `StopRequest { peer,
    scope: FocusedJobs }` non-blockingly within reserved control capacity,
    `take_reports` drains `Accepted` and `Rejected` reports non-blockingly, and
    exceeding reserved capacity returns `Err(StopError::Full)` without blocking.

### Minimal frame-buffer subset and degraded behaviors

A minimal device service exposes six mandatory capabilities (output
enumeration, `>= 1` scan-out allocation per output, `write_scanout`,
damage-list `commit`, `Completed`, and `HolderLost` / `EpochChanged` on service
restart) and may omit five optional capabilities reported in
`DisplayCapabilities`:

| Omitted capability | Server degraded behavior |
| --- | --- |
| `vblank == false` | Computes output frame budget `T = round(10^12 / refresh_mhz)` ns (`16_666_667` ns at `60_000` mHz) and schedules the next frame after `Completed` without waiting for `Vblank`. |
| `released == false` | Treats `Completed` of commit `n` on an output as releasing commit `n - 1`'s scan-out buffer (or the single scan-out buffer when `max_scanouts == 1`). |
| `max_scanouts == 1` | Serializes `write_scanout` and `commit` so writes occur only when no device commit is in flight. |
| `panel_power == false` | Never calls `DisplayDevice::set_power`. |
| `transforms == Identity` | Performs non-identity transforms in software compositing (`0.1` uses `Identity`). |

### Holder handover

- On `DisplayEvent::HolderLost` (and on `DeviceError::NotHolder` or
  `DeviceError::StaleHandle` during scan-out write or commit), `ServerLoop`
  clears in-flight commit tracking for that display, resets test-capture output
  commit latches so capture readback returns `NoCommittedFrame` until
  `EpochChanged` recomposites and completes a fresh frame, and immediately
  stops compositing, `write_scanout`, and `commit` on its outputs (never
  retrying `DeviceError::NotHolder`), while clients, input routing, and the
  server's side of the stop key continue running.
- On `DisplayEvent::EpochChanged { epoch }`, `ServerLoop` re-reads `info()`,
  reallocates scan-out buffers under the new device epoch, queues whole-output
  damage, and performs a full-frame composite and commit. Device epoch
  transitions leave the server protocol `Epoch` and `FocusGen` unchanged.

## Input pipeline and key maps

`InputPipeline` polls `Buttons` and reserved-key input devices before other
devices, preserves packet boundaries (`RecordBody::PacketEnd`) per instance so
partial packets never interleave, and deduplicates simultaneous presses across
multiple instances at the seat level. On `RecordBody::Dropped`, it discards
records up to the next `PacketEnd`, queries `InputDevice::query_state`, and
synthesizes `synthetic = true` releases only for keys the server considered
pressed that the device reports released. On `InputEvent::EpochChanged` or
`InputEvent::Removed`, it synthesizes releases for that instance's pressed
keys, clears its partial packet, and releases any `Fn` hold from that instance.

- **Multi-layer engine and `ModSet`:** `Keymap` validates exhaustive coverage
  across reachable layer masks (`Shift`, `Alpha`, `Fn`), PC Shift levels,
  mutually exclusive per-key timing (`None`, `Repeat`, `LongPress`), and
  absence of reserved-key conflicts. `Shift` and `Alpha` use a 3-state
  `Off -> Latched -> Locked -> Off` machine (where `Latched` consumes on the
  next normal key press and clears on focus change while `Locked` persists);
  `Fn` is held-while-pressed. `ModSet` packs PC modifiers (`0x07:0xE0..=0xE7`) in
  bits `0..=7`, `Shift` in bits `8..=9`, `Alpha` in bits `10..=11`, and `Fn` in
  bits `12..=13` (bits `14..=15` remain `0`).
- **Repeat and long press:** `InputSettings` defaults to `500 ms` repeat delay,
  `33 ms` repeat interval, and `600 ms` long-press threshold, all driven purely
  by the injected `MonoTime` clock. Only the most recently pressed repeatable key
  repeats, coalescing skipped intervals to the latest scheduled time under load
  and cancelling on focus change. Long-press fires once at `t0 + threshold`.
- **`HOST_US` and host layout limitation:** `host_us_keymap()` maps US-ANSI PC
  keys (`a-z`, `1-0`, space, punctuation, keypad operators/digits, `Left`,
  `Right`, `Up` [`0x07:0x52` -> `NamedKey::UP`], `Down` [`0x07:0x51` ->
  `NamedKey::DOWN`], `PageUp` [`0x07:0x4B` -> `NamedKey::PAGE_UP`], `PageDown`
  [`0x07:0x4E` -> `NamedKey::PAGE_DOWN`], `Delete`, `Execute`, `Cancel`, and
  the four `Mod*` PC modifiers) with no layer keys. The four scroll keys use
  `TimingKind::Repeat` and are delivered as `NamedKey` codes `10..=13` on
  `Keyboard` v2+ sessions; on `Keyboard` v1 sessions,
  `dispatch_focus_outputs_traced` passes `Key` and `SyntheticRelease` events
  through `kosmo_proto::degrade_key_event_for_version` so v1 peers receive
  `KeyMeaning::Char('\0')` with the physical `HidUsage` preserved. Because host
  key codes map by physical position rather than the host OS layout's character,
  non-US keyboards produce US-ANSI characters on the host; this is a limit of
  the first release.
- **Priority-0 stop, switch, and verification keys:** `DEFAULT_STOP_KEY`
  (`F12`, `0x07:0x45`), `DEFAULT_SWITCH_KEY` (`F10`, `0x07:0x43`),
  `DEFAULT_CHECK_KEY` (`F11`, `0x07:0x44`, all excluded from `HOST_US`), and
  any device-registered reserved keys are intercepted by `kosmo-focus` before
  the key map. A `Press` on a stop key immediately emits a Priority-0
  `StopRequest` for the foreground session without waiting for `PacketEnd` or
  timers; holding or releasing it produces no duplicate requests. `F11` toggles
  `kosmo-indicator`'s foreground-owner verification reveal on press and release
  without emitting `PolicyEvent::GlobalKey` or leaking key events to clients;
  `F10` routes through `WindowPolicy` (`PolicyGlobalKey::Switch`) even while
  the graphical shell is unresponsive. See
  [trusted presentation](trusted-presentation.md).

## Event loop, fairness, and headless runner

`ServerLoop` runs a single-threaded 4-priority event loop (`0` control/stop,
`1` input/timers/display events, `2` round-robin client requests up to
`REQ_PER_ROUND = 8` frames per session with a Priority-0/1 preemption check
after every frame, `3` at most one `SLICE_PX = 16_384` copy or compositing
slice).

### Headless backend and runner

`HeadlessSessionTransport` bounds inbound queued requests at `C_R = 64`
(`TransportError::QueueFull` when full) and outbound events at `C_E + R = 98`
(`64` ordinary slots + `34` reserved slots). When a slow reader stops consuming
outbound events past `C_E = 64`, `ServerCore` emits `Keyboard.Overflow` in a
reserved slot and keeps the session open and bounded without blocking other
clients. Under a `P = 64` queued-request flood by one client, another client's
`InputRecord` still routes at Priority 1 within at most one slice checkpoint
and its `q <= REQ_PER_ROUND` queued requests finish in one round.

`ServerRunner` drives `HeadlessServerHost` and `ServerLoop` through four
virtual-clock commands:

1. `inject_record(instance, record)`: queues an `InputRecord` on an input device.
2. `advance_time(target)`: steps monotonically through every scheduled repeat,
   long-press, and frame-budget deadline `<= target` in chronological order,
   then runs to idle at `target`.
3. `run_until_idle()`: runs `ServerLoop::step_round` until priorities `0..=3`
   are idle, no timer is expired at `now`, and no device commit is in flight.
4. `pixel_digest(display_idx, output)` (and `strip_pixel_digest` for the top
   reserved strip): computes `PixelDigest` from the currently active committed
   scan-out buffer on `(display_idx, output)` using `sha2::Sha256` over
   `[width, height, stride, format_code]` (little-endian `u32`s) and raw
   pixels.

The step-mode `kosmo-server-headless` binary accepts `--v2` (enabling `Session`
v2 core and shell-extension v2 negotiation), `--trusted-bar <h>`, and
`--shell-ping-interval <ns>` for cross-process protocol v2, reconnect, and
trusted-presentation testing, plus test-only control commands `CMD_SET_POLICY`
(`9`), `CMD_READ_BACK_STRIP` (`10`), and `CMD_EMIT_LOST` (`11`) alongside
`CMD_STEP`–`CMD_PING_SESSION`. When `display_idx == 0`, `CMD_READ_BACK` and
`CMD_READ_BACK_STRIP` resolve `output_id` by server-global logical output ID
(covering both device-backed outputs and server-hosted virtual logical outputs).

## Protocol epoch and `Session.Lost` broadcast

Each server instance receives its non-zero protocol `Epoch` from its launcher
(or `--epoch` on the host) and compares epochs by equality only without ever
incrementing an epoch itself:

- `ServerCore::emit_session_lost(peer, epoch)` and
  `ServerCore::broadcast_session_lost(epoch)` (exposed on `ServerLoop` and
  `ServerRunner` as `broadcast_session_lost(epoch)` and on
  `kosmo-server-headless` via `CMD_EMIT_LOST = 11`) enqueue reserved
  `Session.Lost(epoch)` at most once per open `Session` v2+ session (even when
  ordinary slots `C_E = 64` are full), requiring `epoch == config.epoch` and
  `epoch != 0`, and skipping v1 sessions, closed sessions, and unestablished
  connections.
- On restart with a strictly newer launcher-assigned epoch, any pre-restart
  object handle injected on the wire triggers `Violation(UnknownObject(68))`
  and non-zero initial `queued_before` triggers `Violation(StateViolation(71))`.

## Frame scheduling and presentation feedback

`kosmo-server` schedules per-output compositing from the server's injected
monotonic clock (`ServerHost::now()`) across three synchronization-source modes:

- **Vblank-paced:** aligns compositing to `DisplayEvent::Vblank` timestamps.
- **Completion-paced:** triggers the next output budget after
  `DisplayEvent::Completed` on panels without hardware vblank interrupts.
- **Timer-paced:** falls back to deterministic deadline timers derived from
  `OutputInfo::refresh_mhz` (or a configurable fallback interval) when neither
  vblank nor completion pacing drives the output.

Per-client pacing is bounded by `MAX_FRAME_CREDITS = 2` via the `FrameCredit`
object: clients receive frame credits with target presentation hints,
zero-credit backpressure rejects excess non-urgent commits cleanly with
`BufferReleased` and `PresentationFeedback.Discarded` (after validating surface
role, strictly increasing `commit_seq`, and buffer writability so protocol
violations are never swallowed), and commits carrying a live routed-input
`trace: u64` pass the urgent input-response lane without waiting for a spare
credit.

Every accepted commit resolves to exactly one `PresentationFeedback` outcome
(`Presented` or `Discarded`) with the server's monotonic timestamp, `commit_seq`,
`trace: u64`, and host-safe hardware flags (`0` on host backends where hardware
vblank/scanout facts are unavailable). Unread superseded commits,
output-unmapped commits, `HolderLost` / `NotHolder` / `StaleHandle` failures,
and surface destruction resolve deterministically to `Discarded`; outbound
queue overflow records `TraceOutcome::OverflowDropped` in the bounded trace
ring without blocking the event loop.

## Server trace points

The server records a bounded ring of monotonic trace records (`SERVER_TRACE_POINTS`
in `display/server/src/frame_schedule.rs`) at three stable trace points so
input-to-photon latency can be correlated end to end across driver identifiers
and the client's `trace: u64`:

| Trace point | Clock | Correlation key | Stage / trace field |
| --- | --- | --- | --- |
| `server.input_route` | `ServerHost::now() (MonoTime; host virtual clock in tests, device monotonic clock on target)` | `input_device_index + InputRecord.time (driver input timestamp) + session_id + surface_id + focus_gen` | `Input routing and key delivery; allocates non-zero monotonic trace: u64 on Keyboard.Key v2` |
| `server.composite_submit` | `ServerHost::now() (MonoTime)` | `display_index + OutputId + CommitId (returned by DisplayDevice::commit) + session_id + surface_id + commit_seq` | `Compositing latch and DisplayDevice::commit submission; carries trace: u64 from Surface.Commit v2 (0 when not input-triggered)` |
| `server.presentation_feedback` | `DisplayEvent::Completed.time (MonoTime; software-origin only on host) or ServerHost::now() on Discarded` | `display_index + OutputId + CommitId (matched from DisplayEvent::Completed.commit, or None when discarded pre-commit) + session_id + surface_id + commit_seq` | `Presentation completion or discard feedback emission; emits same trace: u64 on PresentationFeedback.Presented or PresentationFeedback.Discarded` |

`display/server/tests/d3_loop_and_handover.rs` (`server_trace_points_table_matches_docs_one_to_one`)
parses the table above and verifies a 1-to-1 match against `SERVER_TRACE_POINTS`.

## Privileged shell extension v2, popups, dialogs, and activation freshness

When negotiated with `ServerConfig::v0_v2`, `ServerCore` serves `Session` v2
core interfaces (`Popup` v1, `AppView` v2 with `AppView.AckConfigure`, and
`Session.CreateDialog`) alongside `ShellManager` v2 and `ShellSurface` v2 while
preserving full v1 client compatibility:

- **Privileged shell controls and role exclusivity:** `PolicyTable::authorize`
  pins each session's role at open time for its entire lifetime (mutating
  `PolicyTable` mid-session or closing another shell session never promotes a
  live application session or revokes a live shell session's role), while at
  most one shell session may be active at a time. Every one of the 12 shell
  extension request forms (`CreateShellSurface`, `ActivateView`, `RequestStop`,
  `FocusView`, `AddLogicalOutput`, `RemoveLogicalOutput`, `SetPlacement`,
  `SetPlacementV2`, `SetVisible`, `SetLayer`, `DestroySurface`, and
  `DestroyManager`) plus `Bind(0x0100)` is rejected for non-shell application
  sessions. On `ShellSurface` v2, `SetPlacementV2` and `SetLayer` allow
  `Background`, `Shell`, and `Overlay` (rejecting `Application`, `Trusted`, and
  reserved-strip intrusion), while v1 `ShellSurface` keeps legacy `Layer::Shell`
  placement and opaque-black private copies. `FocusView` and
  `transfer_focus_from_shell` reject hidden or `Background`-layer targets and
  redirect modal-blocked parent views to the task's topmost live task-modal
  dialog. Four v2 lifecycle reports (`ViewReady` once on first latched commit,
  `ViewUnresponsive`, `ViewRecovered`, and `AppDialogRequested` stamped with
  the server-authenticated `ServerSessionId`) are delivered via reserved slots
  only to v2 `ShellManager` bindings; reserved shell-extension events are
  bounded at `MAX_RESERVED_SHELL_EVENTS = 64` per session: once full, newly
  arriving non-`Configure` notifications are dropped directly while an incoming
  `ShellSurface.Configure` evicts the oldest non-`Configure` notification so
  `Configure` is retained (or is itself dropped if all 64 slots already hold
  `Configure` events), and overflow is recorded until `ShellManager` rebinds
  without growing unboundedly or dropping `Session.Lost`.
  `ServerCore::send_ping_at` and
  `ServerCore::refresh_view_liveness` drive `ViewUnresponsive` and
  `ViewRecovered`; periodic application-session ping scheduling in
  `ServerLoopConfig` remains planned alongside supervisor lifecycle integration.
- **Server-side popups, dialogs, transparent goldens, and shell-kill survival:**
  `Popup`, `Dialog`, and `ShellSurface` v2 private copies are initialized fully
  transparent (`[0, 0, 0, 0]`) via `PrivateCopies::allocate_transparent`.
  `CreatePopup` and `CreateDialog` validate and reserve conservative upper-bound
  byte quotas (`requested` size for popups, full output size for dialogs) in
  `Surfaces::AttachAppView` so legitimate policy enlargements stay synchronized
  with `ViewTree`, and `teardown_view` reparents surviving child dialogs and
  recomputes task roots identically to `FullscreenPolicy`. Three `320x96`
  `Rgba8Premul` compositing goldens (`server-alpha-popup-over-app`,
  `server-alpha-dialog-and-shell-overlay`, and
  `server-alpha-shell-overlay-clipped-below-trusted`) verify transparent
  premultiplied Source-Over blending, transparent private-copy initialization,
  Popup/Dialog/Shell/Overlay stacking, and a shell overlay placed directly below
  the 24 px reserved trusted strip with zero intrusion in
  `display/server/tests/golden/` (9 server goldens total, 132 repo-wide).
  Hard-disconnecting the shell
  reclaims its singleton slot, shell views, and private copies while keeping
  surviving application sessions open, views re-placed across the full
  application area with intact committed pixels, and subsequent commits and
  keyboard input routed normally.
- **Activation credential freshness (`ActivationTracker`):**
  [`display/server/src/activation.rs`](../../../display/server/src/activation.rs)
  implements a deterministic, `#![forbid(unsafe_code)]` activation token state
  machine wired into `ServerCore::issue_activation_token`,
  `ServerCore::consume_activation_token`, `ServerCore::revoke_activation_token`,
  key dispatch (`latest_input_serial`), session teardown, and view teardown.
  Rejected consumption returns `ActivationOutcome::HighlightOnly(ActivationError)`
  without transferring focus. The bounded exhaustive check in
  [`display/server/tests/activation_vectors.rs`](../../../display/server/tests/activation_vectors.rs)
  explores `SESSIONS = 2`, `VIEWS = 2`, `MAX_TOKENS = 2`, `TTL_TICKS = 2`, and
  `MAX_STEPS = 5` across 10 atomic actions (914 reachable states, 3,160
  transitions, 0 violations) enforcing seven activation freshness invariants:
  - One-shot consumption forbids replay (`AlreadyUsed`).
  - Tokens past `TTL_TICKS` are rejected (`Expired`) and pruned.
  - Focus-generation drift rejects stale tokens (`StaleGeneration`).
  - Newer real user input (`latest_input_serial`) invalidates older tokens
    (`StaleInputSerial`).
  - Non-focused sessions cannot issue tokens (`RequesterNotFocused`).
  - Target mismatches or closed/destroyed targets are rejected
    (`TargetMismatch` / `SessionClosed`) and produce highlight-only signals
    without stealing focus.
  - Live tokens never exceed `MAX_TOKENS` (`TokenTableFull`) and independent
    runs reproduce identical state/transition counts.
  - Frozen vector table: `display/server/tests/vectors/activation_freshness_exhaustive.tsv`
    (verified byte-for-byte in `activation_vectors.rs`; regenerate explicitly with
    `cargo test --manifest-path display/Cargo.toml -p kosmo-server --test activation_vectors -- --ignored write_activation_vectors`).
- **Logical outputs (`InterfaceId::Output = 14`) and shell output management:**
  `ServerCore` tracks live logical outputs up to `MAX_OUTPUTS = 4` keyed by a
  strictly monotonic `logical_output_id` shared across `EpochChanged` device
  additions and `ShellManager.AddLogicalOutput` (never reusing removed IDs).
  `Session.Bind(InterfaceId::Output, v1)` (multi-instance allowed on v2
  sessions) immediately snapshots `Output.Geometry`, `Output.ModeChanged`, and
  `Output.Done` in ascending ID order, and `Output.Destroy` unsubscribes.
  `ShellManager.AddLogicalOutput` (shell-only, probed via
  `kosmo-server::add_logical_output`) validates geometry, scale (`1/1..=4/1`),
  projected physical buffer bounds, and reserved-area minimums, returning
  `Reply::Ok { detail: assigned_output_id }` on success or
  `CallError::QuotaExceeded` (`detail = 14`) at `MAX_OUTPUTS = 4` with zero
  mutation. `ShellManager.RemoveLogicalOutput` (shell-only, probed via
  `kosmo-server::remove_logical_output`, rejecting `output_id == 0` with
  `ViolationReason::OutOfRange(66)` and unknown/device-backed IDs with
  `CallError::InvalidArgument`) migrates views via `ViewTree::RemoveOutput` and
  `FullscreenPolicy::OutputRemoved`, broadcasts `Output.Removed` + `Output.Done`,
  and reclaims server-hosted virtual `OutputRuntime` state. `ServerLoop`
  composites views and blits tier A trusted presentation in each output's
  pre-transform logical framebuffer before projecting via
  `kosmo_compositor::transform_and_scale_framebuffer`, verified by the
  32-seed × 120-step multi-output trusted-indicator property test in
  `display/server/tests/trusted_presentation.rs` and multi-output migration and
  shell-privilege checks in `display/server/tests/d4_shell_extension.rs`.

## Limits

- The server end of the host Unix-socket and shared-memory transport and the
  step-mode headless server binary are delivered in `kosmo-server-headless`
  (see [display client and host transport](client.md#step-mode-headless-server-binary)),
  and are scoped to development hosts rather than the target device's security
  boundary.
- The nested host window backend (`kosmo-server-host`, see
  [nested host display backend](host-backend.md)) is delivered and scoped to
  development host preview rather than the target device's security boundary.
- Final-frame trusted presentation, stuck-shell degradation controls, and the
  test-build-only capture harness (`--features test-capture`, zero roles and
  zero entrypoints in ordinary and release builds) are documented in
  [trusted presentation](trusted-presentation.md).

## Requirements

Tests live in `display/server/src/` (unit tests), `display/server/tests/`
(`d1_sessions.rs`, `d2_input.rs`, `d3_port_conformance.rs`, `d3_inbound_fuzz.rs`,
`d3_loop_and_handover.rs`, `d4_shell_extension.rs`, `golden.rs`,
`trusted_presentation.rs`, and `capture_harness.rs`),
`display/server-headless/src/` (unit tests), and
`display/server-headless/tests/` (`d2_wm_substitution.rs`,
`d3_headless_conformance.rs`, `d4_headless_fairness.rs`,
`quota_and_flood.rs`):

1. **Sessions, roles, and quotas:** server-assigned authenticated peer roles,
   singleton shell-role slot, restricted unknown-peer fallback, per-session
   quotas, and zero live child objects/release obligations on close. Tests:
   `display/server/tests/d1_sessions.rs`.
2. **Input pipeline, layers, repeat, long press, and stop key:** `HOST_US`
   (including the four repeatable scroll keys `Up`, `Down`, `PageUp`, and
   `PageDown`, delivered on `Keyboard` v2+ and degraded to `Char('\0')` on v1),
   3-state `Shift`/`Alpha`, held `Fn`, focus-change clearing/cancellation,
   repeat coalescing, exact long-press threshold, `Dropped` resync,
   `EpochChanged`/`Removed` cleanup, and Priority-0 stop-key deduplication.
   Tests: `display/server/tests/d2_input.rs`.
3. **Port conformance (`1..=10`):** all 10 server port checks (20 positive and
   negative cases) pass on `HeadlessConformanceDriver`. Tests:
   `display/server/tests/d3_port_conformance.rs`,
   `display/server-headless/tests/d3_headless_conformance.rs`:
   `dp01_to_dp10_headless_port_conformance`.
4. **Subset profile and handover:** mandatory subset items `1..=6`, all five
   degraded behaviors (`!vblank`, `!released`, `max_scanouts == 1`,
   `!panel_power`, `Identity`-only transforms), and `HolderLost` /
   `EpochChanged` recovery preserving server `Epoch` and `FocusGen`. Tests:
   `display/server/tests/d3_loop_and_handover.rs`,
   `display/server-headless/tests/d3_headless_conformance.rs`:
   `sb00_subset_profile_required_items_1_to_6`,
   `sb07_to_sb11_subset_degraded_behaviors`, `ho01_minimal_recovery_handover`.
5. **Inbound fuzzing:** fixed-seed random (`FUZZ_INBOUND_RANDOM = 10_000`) and
   mutated (`FUZZ_INBOUND_MUTATED = 1_000`) inbound `InputRecord`,
   `DisplayEvent`, `InputEvent`, and client byte sequences preserve session,
   quota, `FocusGen`, and `MAX_PRESSED` invariants with zero panics. Tests:
   `display/server/tests/d3_inbound_fuzz.rs`.
6. **Headless determinism, non-blocking isolation, and flooding fairness:**
   identical checkpoint `PixelDigest`s across independent runs, slow-reader
   isolation (`C_E = 64` -> `KeyboardOverflow` within `C_E + R = 98`), and
   `P = 64` flood fairness (`InputRecord` within `<= 1` slice checkpoint and
   `q = 4` queued requests in `1` round). Tests:
   `display/server-headless/tests/d4_headless_fairness.rs`:
   `hd01_deterministic_pixel_digest_across_independent_runs`,
   `nb01_slow_reader_non_blocking_isolation`, `fl01_flooding_fairness_p64_l1`.
7. **Privileged shell extension dispatch (v1 and v2):** shell-role gating on
   `Bind(0x0100)` and all 12 shell request variants, singleton and lifetime-pinned
   shell exclusivity, `ShellSurface` v1/v2 placement, layer, and visibility
   validation (allowing `Background`/`Shell`/`Overlay` on v2 while rejecting
   `Application`, `Trusted`, and reserved-strip intrusion), `ActivateView`,
   `FocusView` (with modal redirection and hidden/`Background` rejection),
   `RequestStop` forwarding through `StopPort`, bounded reserved delivery of all
   v1/v2 shell events (`ViewAppeared`, `ViewDisappeared`, `ActiveViewChanged`,
   `StopReported`, `Configure`, one-shot `ViewReady`, `ViewUnresponsive`,
   `ViewRecovered`, and authenticated `AppDialogRequested`), server-side `Popup`
   and `Dialog` lifecycle with `AppView.AckConfigure` serial checking, transparent
   compositing goldens, and hard-killed shell survival. Tests:
   `display/server/tests/d4_shell_extension.rs`, `display/server/tests/golden.rs`,
   and `display/server/tests/trusted_presentation.rs`.
8. **Window policy substitution:** replacing `kosmo_wm::FullscreenPolicy` with
   an independent `WindowPolicy` implementation preserves placements, focus
   transitions, keyboard routing, shell notifications, and composited scanout
   pixel digests without modifying server core behavior. Tests:
   `display/server-headless/tests/d2_wm_substitution.rs`.
9. **Per-client bounded queues, round-robin fairness, flood rejection, and
   killed-client cleanup:**
   - Each session runs with bounded inbound (`C_R = 64` queued frames) and
     outbound (`C_E = 64` ordinary + `R = 34` reserved slots) queues; Priority 2
     rotates across connections with a persistent cursor and a per-round cap of
     `REQ_PER_ROUND = 8` frames per connection, so a peer with `q` queued
     requests finishes within `ceil(q / 8)` rounds (`ceil(q / 8) + 1` on
     mid-round arrival) while Priority-1 input preempts within the first round
     regardless of competing flooding peers.
   - Five flood negative-test groups exercise at-limit and over-limit request
     queues, commit and session resource quotas, oversized, over-limit damage,
     and trailing-padded frames, outbound overflow (dropping ordinary events,
     emitting `Keyboard.Overflow`, preserving must-deliver reserved events,
     keeping the session open, and recovering on drain), and protocol invariance
     (zero new wire error codes across the 15-code error table and zero changes
     to the 8-interface, 34-message wire protocol).
   - When a client exits or is killed, the server revokes and unmaps its shared
     memory and closes its host connection, reclaims all session, object,
     surface, view, focus, and singleton shell metadata, and returns tracked
     server memory (private copies, staging buffers, closed session slots, and
     transport queues) to baseline with zero monotonic growth across repeated
     connect-and-kill cycles.
   - Tests: `display/server-headless/tests/quota_and_flood.rs` and
     `display/server-headless/src/host_mmap.rs`:
     `killed_client_unmaps_shared_memory_and_closes_host_connection`.
10. **Frame scheduling, presentation feedback, and server trace points:**
    - Vblank-, completion-, and timer-paced output scheduling runs
      deterministically on the injected server clock (byte-identical across
      repeated runs), bounds per-client frame credits (`MAX_FRAME_CREDITS = 2`)
      while preserving protocol-violation checks (`NoRole`, `seq <= last_seq`,
      non-writable buffer) ahead of zero-credit backpressure, resolves every
      commit to exactly one `Presented` or `Discarded` feedback with host-safe
      hardware flags, propagates `trace: u64` losslessly across all three
      trace points in order, and matches the [server trace points](#server-trace-points)
      table 1-to-1 against `SERVER_TRACE_POINTS`. Tests:
      `display/server-headless/tests/frame_scheduling_and_presentation.rs`
      (`deterministic_dual_run_byte_identical_across_all_three_sync_sources`,
      `frame_credit_bounds_saturate_at_cap_and_reject_zero_credit_backpressure`,
      `trace_chain_lossless_ordered_correlated_and_default_off_bounded_ring`),
      `display/server/src/session.rs` (`zero_credit_backpressure_does_not_swallow_seq_or_role_violations`),
      `display/server/tests/d3_loop_and_handover.rs` (`server_trace_points_table_matches_docs_one_to_one`).
11. **Protocol epoch equality and `Session.Lost` broadcast:**
    `ServerCore::broadcast_session_lost` and `ServerLoop::broadcast_session_lost`
    deliver reserved `Session.Lost(Welcome.epoch)` at most once per open
    `Session` v2+ session (including under `C_E = 64` overflow), skip v1,
    closed, and mismatched/zero epochs, preserve equality-only epoch adoption
    without self-incrementing, reject stale pre-restart handles with
    `UnknownObject(68)`, and reclaim closed session resources with zero leaks.
    Tests: `display/server/tests/d1_sessions.rs`
    (`server_core_broadcast_session_lost_skips_v1_closed_and_zero_epoch_under_overflow`,
    `server_core_epoch_equality_zero_refusal_and_post_reconnect_old_handles_unknown`),
    `display/server/tests/d3_loop_and_handover.rs`
    (`server_loop_broadcast_session_lost_flushes_v2_skips_v1_and_reclaims_dead`).
12. **Activation credential freshness (the seven activation invariants above):**
    deterministic bounded exhaustive verification of `ActivationTracker` (914
    states, 3,160 transitions, 0 violations) matched byte-for-byte against
    `display/server/tests/vectors/activation_freshness_exhaustive.tsv`, plus
    `ServerCore` wiring negatives. Tests:
    `display/server/tests/activation_vectors.rs`,
    `display/server/tests/d4_shell_extension.rs`.
13. **Server-side shell overlay keyboard focus routing and isolation:**
    `PolicyEvent::ShellOverlayCreated` remains non-focus-stealing, while an
    explicit `ShellRequest::FocusView` on a `ShellSurface` v2 `Overlay`
    transfers server keyboard focus to the overlay, raises it on
    `Layer::Overlay`, keeps foreground session ownership unchanged, and saves
    the non-shell opener in `FullscreenPolicy::pre_shell_overlay_focus` (preserved
    across overlay-to-overlay handoffs). While a shell overlay holds focus,
    server keyboard routing (`kosmo-focus::step`) delivers keys exclusively to
    the shell session, application `CreatePopup` requests are rejected with
    `PolicyRejectionReason::ParentNotFocused`, and background application
    `CreateAppView` and `CreateDialog` views are placed without stealing focus
    (with new `AppView` and standalone `Dialog` views saved as the restore
    target). When the focused shell overlay is destroyed, hidden
    (`FocusHolderLost`), or its session closes, `FullscreenPolicy` acts as the
    single restorer via `effective_focus_for_view` (raising the full task group
    and redirecting to any pending task-modal dialog) with a bumped `FocusGen`
    and no double restore from `ServerCore::pre_shell_focus`. Resizing a
    full-width `ShellSurfaceRole::StatusBar` on `Layer::Shell` aligned at the
    reserved-strip bottom via `SetPlacement` dispatches
    `PolicyEvent::ShellStatusBarHeightChanged` and applies the resulting
    `Place` and `Raise` decisions so application views reflow cleanly below the
    expanded bar while shell overlays remain above application popups. Tests:
    `display/wm/src/fullscreen.rs`,
    `display/server/tests/d4_shell_extension.rs`, and
    `desktop/kosmo/tests/palette_vm.rs`.
14. **Outer clipboard mediation (`kosmo-clipboard` integration and `MAX_FRAME_V2` framing):**
    `ServerCore` owns `kosmo_clipboard::Clipboard` as the single source of truth
    with zero shadow store, delegating `Clipboard.{SetSnapshot, ReadSnapshot, Clear}`,
    session disconnect (`ProviderExit`), read completion (`CompleteRead`),
    stalled-reader delivery timeouts (`5 s`, integrated into
    `ServerLoop::next_deadline` and `step_round`), and policy/restricted-mode
    transitions exclusively to `Clipboard::step` (recording the outer
    `kosmo-clipboard::step` call probe while keeping pure-core `kosmo-clipboard`
    probe-free). `OfferAvailable` is disclosed only to the focused session
    (on `SetSnapshot`, `Clear`, `KeyboardEnter`, focused `Bind(Clipboard)`, and
    overflow recovery). Non-synthetic routed key presses advance
    `clipboard_min_fresh_serial` while every routed key updates the session's
    `last_routed_input_serial`, accepting `Press -> Release` gestures and
    rejecting unfocused, stale, or forged serials as `PermissionDenied`
    (`detail = 13`), provider quota or pending-read exhaustion as `QuotaExceeded`
    (`detail = 13`), and unmatched/empty reads as `Reply(Ok)` with zero
    `SnapshotData` events. Server framing aligns to `MAX_FRAME_V2` (`8_192` B)
    on `Session` v2+ while preserving `MAX_FRAME` (`512` B) enforcement on v1,
    `pending_deferred_replies` guarantees `SnapshotData` arrives before
    `Reply(Ok)` without preempting Priority-0 cancel frames, and server restart
    starts with an empty clipboard (`version = 0`, `quota = 0`). Tests:
    `display/server/tests/d4_clipboard_mediation.rs`,
    `display/server/tests/d3_port_conformance.rs`, and
    `display/server-headless/tests/quota_and_flood.rs`.
