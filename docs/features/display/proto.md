# Display protocol

The library `kosmo-proto` in the `display/` workspace defines kosmo's
provisional v0 display protocol: 11 active core interfaces (`1..=6` baseline
plus `12..=16` compatible v2 additions), 6 reserved core slots (`7..=11`
message skeletons and `17` `Capture`), 2 privileged shell-extension interfaces
(`0x0100` `ShellManager` v1/v2 and `0x0101` `ShellSurface` v1/v2), the
canonical bounded wire format, per-object version negotiation, the 15-code wire
error model, and the session state validator. Its companion crate
`kosmo-proto-conformance` in layer D4 holds the 36-requirement conformance
suite (`1..=18` baseline v1 via `ServerConformance` and `ClientConformance`,
`19..=30` compatible v2 and shell-extension v2, and `31..=36` reconnect and
epoch rules via `ServerConformanceV2` and `ClientConformanceV2`), in-memory
loopback self-tests covering all 36 requirements, and the 1-to-1 19-row Wayland
table check.

The [display server](server.md) (`kosmo-server`) and [display client](client.md)
library (`kosmo-client`) wire live IPC frames and memory objects through
`kosmo-proto`: `kosmo-server` runs against the 18 baseline checks in
`kosmo-proto-conformance` (paired with `LoopbackClient` for the client-side
checks), while `kosmo-client` runs its own 10-requirement transport conformance
suite and cross-process tests against `kosmo-server-headless`, in addition to
`kosmo-proto`'s unit tests, deterministic fuzz tests, and full 36-requirement
loopback conformance self-tests.

`kosmo-proto` is pure core: `#![no_std]` with `alloc`, `#![forbid(unsafe_code)]`,
no build script, no interior mutability, and no external crates.io
dependencies, depending only on `kosmo-types`. Decoding performs zero heap
allocations (`DECODE_MAX_HEAP_ALLOC = 0`). The `layout` step of
[the check](../../../CONTRIBUTING.md#the-layout-step) verifies this on the
source text, without counting allocations at run time: no file under
`display/proto/src/` names `alloc`, `std`, or a type, macro or method that may
allocate, apart from the statement `extern crate alloc;` and the convenience
function `encode_message_vec` in `lib.rs`, which nothing else in the crate
uses. Inline stack-allocated message types stay bounded
(`size_of::<Request>() <= 5_120` bytes and `size_of::<Event>() <= 4_352`
bytes). The design rules that it follows are in the
[protocol v0](../../architecture.md#protocol-v0),
[wire format](../../architecture.md#wire-format),
[version negotiation](../../architecture.md#version-negotiation),
[protocol errors](../../architecture.md#protocol-errors),
[transport rules](../../architecture.md#transport-rules),
[wayland table](../../architecture.md#wayland-table), and
[pure-core rules](../../architecture.md#pure-core-rules) sections of the
architecture.

## Stability status and re-evaluation conditions

Protocol v0 is **`v0 (provisional)`**. It remains provisional until v0 is
frozen at the first pre-release (`dev.1`) of the kosmo milestone paired with
krepi `0.2`.

- **When re-evaluation triggers**: v0 is re-evaluated only when platform
  display or input boundary decisions change the development display path,
  the form of display or input drivers, the hardware side of rendering,
  event formats, or scan-out formats, and at the v0 freeze when frame sizes
  and queue capacities (`C_E`, `C_R`) are checked against device transport
  measurements.
- **Compatibility of revisions**: a revision triggered by re-evaluation may
  break compatibility if approved as a design change (keeping protocol major
  version `0` and interface version numbering until the freeze, identified
  by pinned commit). All other revisions before and after the freeze are
  strictly backward-compatible additive increments of per-interface
  versions.

## Using it

[`kosmo-proto`](../../../display/proto/src/lib.rs) exposes the codec
(`encode_request`, `encode_event`, `encode_message`, `decode_request`,
`decode_event`, `decode_with_interface`, `decode_with_interface_and_limit`),
session state validator (`SessionNegotiator`, `ObjectTable`, `ServerConfig`,
`SessionRole`), compatibility helpers (`degrade_key_event_for_version`,
`max_named_key_for_version`), bounds constants, and wire error types.
[`kosmo-proto-conformance`](../../../display/proto-conformance/src/lib.rs)
exposes `REQUIREMENTS`, `BASE_REQUIREMENT_COUNT`, `REQUIREMENT_COUNT`,
`ServerConformance`, `ClientConformance`, `ServerConformanceV2`,
`ClientConformanceV2`, `run_server_conformance`, `run_client_conformance`,
`run_v2_server_conformance`, `run_v2_client_conformance`,
`run_full_server_conformance`, `run_full_client_conformance`, `LoopbackServer`,
and `LoopbackClient`.

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto-conformance
```

## Core objects, reserved slots, and extensions

Protocol v0 defines 19 interfaces in `InterfaceId::ALL_V0` (`u16` interface
numbers): 11 active core interfaces (`1..=6` baseline plus `12..=16` compatible
v2 additions), 6 reserved core slots (`7..=11` and `17`), and 2 privileged
shell-extension interfaces (`0x0100..=0x0101`). To preserve backward
compatibility for existing callers, `InterfaceId::ALL` remains the 6 baseline
core interfaces (`1..=6`), `InterfaceId::ALL_DEFINED` remains the 8 baseline v1
interfaces (`1..=6` plus `0x0100..=0x0101`), and `InterfaceId::ALL_V0` holds
the complete 19-interface v0 inventory in ascending wire number order.

### Active core objects (`1..=6` baseline and `12..=16` compatible v2 additions)

| Number | Object | Max version | Role |
| --- | --- | --- | --- |
| `1` | `Session` | `2` | Connection capability, handshake, binding, creation (`CreatePopup`, `CreateDialog`), liveness, violations, and v2 `Lost` |
| `2` | `Buffer` | `1` | Client pixel buffer backed by an attached memory object |
| `3` | `Surface` | `2` | Atomic content and damage commit target (`Commit` v2 `trace`, `RequestFrame`, `RequestFeedback`) |
| `4` | `AppView` | `2` | Application surface role, v2 dialogs, and logical size configuration (`Configure` v2 `serial`, `AckConfigure`) |
| `5` | `Seat` | `2` | Logical input seat merging keyboard-like input device services (v2 `Capabilities`) |
| `6` | `Keyboard` | `2` | Keyboard focus lifecycle, key events (v2 `trace` and `NamedKey 10..=13`), and queue overflow recovery |
| `12` | `Popup` | `1` | Anchored transient pop-up role bound to a live parent surface |
| `13` | `Clipboard` | `1` | Singleton eager immutable snapshot clipboard carrying inline bounded segments |
| `14` | `Output` | `1` | Logical output geometry, mode, removal, and completion notifications (no hardware DRM details) |
| `15` | `FrameCredit` | `1` | Per-surface frame pacing credit object (`target_time`, `interval_ns`) |
| `16` | `PresentationFeedback` | `1` | One-shot per-commit presentation outcome (`Presented` or `Discarded`) |

- **Reserved core slots (`7..=11` and `17`)**: `7` `EmbeddedView`, `8`
  `Pointer`, `9` `Touch`, `10` `TextInput`, `11` `ImeSession` (28 wire skeleton
  messages with full codec and fuzz coverage), and `17` `Capture` (unbound
  reserved slot with 0 messages, zero grantable capture roles, and zero capture
  entrypoints). `Session.Welcome` never lists reserved slots, and
  `Session.Bind` always replies `CallError::Unsupported` (`2`,
  `detail = interface`) while keeping the session open and leaving
  `last_client_id` unchanged.
- **Privileged shell extension (`0x0100..=0x01FF`)**: defines two privileged
  shell-extension interfaces (`0x0100` `ShellManager` v1/v2 and `0x0101`
  `ShellSurface` v1/v2) kept separate from core interfaces. `Session.Welcome`
  offers `ShellManager` only to sessions carrying the shell role; non-shell
  sessions attempting `Session.Bind` in `0x0100..=0x01FF` receive
  `PermissionDenied` (`3`) while keeping the session open. Unassigned slots
  `0x0102..=0x01FF` return `Unsupported` for shell sessions.
- **Object identifiers (`u32`)**: `0` is invalid/none; `1` is `Session`;
  `[2, 2^31)` is the client-allocated range, strictly increasing and never
  reused within a session; `[2^31, 2^32 - 1)` is reserved for server-created
  objects; `2^32 - 1` is reserved.

## Messages

Protocol v0 comprises 34 baseline v1 messages (23 core messages on `1..=6` plus
11 shell-extension v1 messages) and 68 compatible v2 and reserved wire forms
(30 active core v2 new/extended forms, 10 shell-extension v2 new/extended
forms, and 28 reserved core slot skeleton messages). Every v1 message preserves
its exact wire layout for v1 peers.

### Baseline core messages (`1..=6`, v1)

| Object | Message | Direction | Path | Payload |
| --- | --- | --- | --- | --- |
| `Session` | `Hello` | Client -> Server | Call | `queued_before = 0`, `major: u16`, `session_version: u32` |
| `Session` | `Welcome` | Server -> Client | Reply | `epoch: u64`, `formats: u32`, `output_width: u32`, `output_height: u32`, `session_version: u32`, `interfaces` segment |
| `Session` | `Reply` | Server -> Client | Reply | `status: u16` (`0` or Class A `1..=6`), `detail: u32` (`assigned_output_id` on `Ok` for `ShellManager.AddLogicalOutput`, `0` otherwise on `Ok`) |
| `Session` | `Bind` | Client -> Server | Call | `queued_before: u64`, `interface: u16`, `version: u32`, `new_id: u32` |
| `Session` | `CreateBuffer` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `width: u32`, `height: u32`, `stride: u32`, `format: u16`, 1 attached memory object |
| `Session` | `CreateSurface` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32` |
| `Session` | `CreateAppView` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `surface: u32` |
| `Session` | `Ping` | Server -> Client | Event | `serial: u32` |
| `Session` | `Pong` | Client -> Server | Queued | `serial: u32` |
| `Session` | `Violation` | Server -> Client | Event (reserved) | `reason: u16` (Class B `64..=72`), `opcode: u16`, `object: u32` |
| `Buffer` | `Destroy` | Client -> Server | Queued | None |
| `Buffer` | `Released` | Server -> Client | Event (reserved) | `commit_seq: u64` |
| `Surface` | `Commit` | Client -> Server | Queued | `seq: u64`, `buffer: u32`, `damage` rect array (`<= MAX_DAMAGE`) |
| `Surface` | `Destroy` | Client -> Server | Queued | None |
| `AppView` | `Configure` | Server -> Client | Event | `width: u32`, `height: u32` |
| `AppView` | `Destroy` | Client -> Server | Queued | None |
| `Seat` | `GetKeyboard` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32` |
| `Seat` | `Destroy` | Client -> Server | Queued | None |
| `Keyboard` | `Enter` | Server -> Client | Event | `surface: u32`, `epoch: u64`, `focus_gen: u64` |
| `Keyboard` | `Leave` | Server -> Client | Event | `surface: u32`, `epoch: u64`, `focus_gen: u64` |
| `Keyboard` | `Key` | Server -> Client | Event | `surface: u32`, `epoch: u64`, `focus_gen: u64`, `usage_page: u16`, `usage_id: u16`, `meaning_kind: u16`, `meaning_value: u32`, `mods: u16`, `action: u8`, `synthetic: u8`, `time: u64` |
| `Keyboard` | `Overflow` | Server -> Client | Event (reserved) | None |
| `Keyboard` | `Destroy` | Client -> Server | Queued | None |

### Compatible v2 core additions (`1..=6` v2 and `12..=16` v1)

| Object | Version | Opcode | Message | Direction | Path | Payload |
| --- | --- | --- | --- | --- | --- | --- |
| `Session` | `2` | `6` | `CreatePopup` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `surface: u32`, `parent: u32`, `anchor_x/y/width/height: u32`, `width/height: u32` |
| `Session` | `2` | `7` | `CreateDialog` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32` (`>= 2`), `surface: u32`, `parent: u32`, `modal: u8` (`0`/`1`) |
| `Session` | `2` | `4` | `Lost` | Server -> Client | Event (reserved) | `epoch: u64` (`!= 0`) |
| `Surface` | `2` | `0` | `Commit` (v2) | Client -> Server | Queued | Same fields as `Commit` v1 plus trailing `trace: u64` |
| `Surface` | `2` | `2` | `RequestFrame` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32` (creates `FrameCredit`) |
| `Surface` | `2` | `3` | `RequestFeedback` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `commit_seq: u64` (creates `PresentationFeedback`) |
| `AppView` | `2` | `0` | `Configure` (v2) | Server -> Client | Event | `width: u32`, `height: u32`, `serial: u32` (20-byte frame) |
| `AppView` | `2` | `1` | `AckConfigure` | Client -> Server | Queued | `serial: u32` |
| `Seat` | `2` | `0` | `Capabilities` | Server -> Client | Event | `caps: u32` (`KEYBOARD = 1`, `POINTER = 2`, `TOUCH = 4`; bits `3..=31` must be `0`) |
| `Keyboard` | `2` | `2` | `Key` (v2) | Server -> Client | Event | Same fields as `Key` v1 plus trailing `trace: u64` (72-byte frame); accepts `NamedKey` `1..=13` (`Up`, `Down`, `PageUp`, `PageDown` added at `10..=13`) |
| `Popup` (`12`) | `1` | `0` | `Reposition` | Client -> Server | Call | `queued_before: u64`, `anchor_x/y/width/height: u32`, `width/height: u32` |
| `Popup` (`12`) | `1` | `1` | `Destroy` | Client -> Server | Queued | None |
| `Popup` (`12`) | `1` | `0` | `Configure` | Server -> Client | Event | `x: u32`, `y: u32`, `width: u32`, `height: u32` |
| `Popup` (`12`) | `1` | `1` | `Dismissed` | Server -> Client | Event | None |
| `Clipboard` (`13`) | `1` | `0` | `SetSnapshot` | Client -> Server | Call | `queued_before: u64`, `focus_surface: u32`, `input_serial: u64`, `types` (`<= 8` tags, each `1..=64` B UTF-8 without NUL), `payload` (`<= 4_096` B) |
| `Clipboard` (`13`) | `1` | `1` | `ReadSnapshot` | Client -> Server | Call | `queued_before: u64`, `focus_surface: u32`, `input_serial: u64`, `expected_version: u64`, `wanted_type` (`1..=64` B UTF-8 without NUL) |
| `Clipboard` (`13`) | `1` | `2` | `Clear` | Client -> Server | Call | `queued_before: u64` |
| `Clipboard` (`13`) | `1` | `3` | `Destroy` | Client -> Server | Queued | None |
| `Clipboard` (`13`) | `1` | `0` | `OfferAvailable` | Server -> Client | Event | `version: u64`, `types` (`<= 8` tags, each `1..=64` B UTF-8 without NUL) |
| `Clipboard` (`13`) | `1` | `1` | `SnapshotData` | Server -> Client | Event (reserved) | `version: u64`, `type_tag` (`1..=64` B), `payload` (`<= 4_096` B); queued before `ReadSnapshot` `Reply(Ok)` |
| `Output` (`14`) | `1` | `0` | `Destroy` | Client -> Server | Queued | None |
| `Output` (`14`) | `1` | `0` | `Geometry` | Server -> Client | Event | `output_id: u32`, `x: u32`, `y: u32`, `logical_width: u32`, `logical_height: u32`, `transform: u8` (`0..=3`), `scale_num: u32` (`!= 0`), `scale_den: u32` (`!= 0`) |
| `Output` (`14`) | `1` | `1` | `ModeChanged` | Server -> Client | Event | `output_id: u32`, `logical_width: u32`, `logical_height: u32`, `refresh_millihz: u32` |
| `Output` (`14`) | `1` | `2` | `Removed` | Server -> Client | Event | `output_id: u32` |
| `Output` (`14`) | `1` | `3` | `Done` | Server -> Client | Event | `output_id: u32` |
| `FrameCredit` (`15`) | `1` | `0` | `Destroy` | Client -> Server | Queued | None |
| `FrameCredit` (`15`) | `1` | `0` | `Credit` | Server -> Client | Event | `target_time: u64`, `interval_ns: u64` |
| `PresentationFeedback` (`16`) | `1` | `0` | `Destroy` | Client -> Server | Queued | None |
| `PresentationFeedback` (`16`) | `1` | `0` | `Presented` | Server -> Client | Event | `commit_seq: u64`, `time: u64`, `trace: u64` (one-shot; retires object) |
| `PresentationFeedback` (`16`) | `1` | `1` | `Discarded` | Server -> Client | Event | `commit_seq: u64`, `trace: u64` (one-shot; retires object) |

### Reserved core slot skeletons (`7..=11` and `17`)

Reserved core slots `7..=11` define 28 wire skeleton messages for codec and
deterministic fuzz coverage only, while `17` (`Capture`) defines 0 messages.
None of `7..=11` or `17` are advertised in `Session.Welcome`, and
`Session.Bind` always replies `CallError::Unsupported` (`2`).

| Number | Object | Skeleton messages (codec & fuzz only) |
| --- | --- | --- |
| `7` | `EmbeddedView` | Requests: `AttachSlot`, `SetBounds`, `Destroy`; Events: `SlotRevoked` (4) |
| `8` | `Pointer` | Requests: `Destroy`; Events: `Enter`, `Leave`, `Motion`, `Button`, `Axis` (6) |
| `9` | `Touch` | Requests: `Destroy`; Events: `Down`, `Up`, `Motion`, `Frame`, `Cancel` (6) |
| `10` | `TextInput` | Requests: `Enable`, `Disable`, `SetSurroundingText`, `CommitState`, `Destroy`; Events: `Preedit`, `CommitString` (7) |
| `11` | `ImeSession` | Requests: `Activate`, `Commit`, `Preedit`, `Deactivate`, `Destroy` (5) |
| `17` | `Capture` | None (unbound reserved slot only; zero capture roles or entrypoints) |

Key protocol invariants:

- **`Keyboard.Key` synthetic and version invariants**: `synthetic` must be `0`
  or `1`, and `synthetic == 1` is valid only when
  `action == KeyAction::Release`; any other combination decodes as
  `OutOfRange` (`66`). `Keyboard` v1 permits `NamedKey` `1..=9` only (values
  `10..=13` degrade to `Char('\0')` preserving `HidUsage` via
  `degrade_key_event_for_version`); `Keyboard` v2 permits `NamedKey` `1..=13`.
- **Empty `Surface.Commit` damage**: a `damage` array with `0` rectangles
  is valid on `Surface.Commit` (v1 and v2), advances `seq`, and participates
  normally in commit latching, superseding, and buffer release.
- **Memory-object attachment rule**: only `Session.CreateBuffer` accepts an
  attached memory object (requiring exactly 1). Attaching a memory object
  to any other call returns `InvalidArgument` (`5`); attaching one to a
  queued request is a protocol violation.

## Privileged shell extension (provisional)

The privileged shell extension (`shell extension v0 (provisional)`) defines two
interfaces in the `0x0100..=0x01FF` extension range—`ShellManager` (`0x0100`,
versions `1..=2`) and `ShellSurface` (`0x0101`, versions `1..=2`)—covering 11
baseline v1 messages (6 client requests and 5 reserved server events) plus 10
compatible v2 forms (6 requests including extended `SetPlacement` v2, and 4
reserved server events; 20 distinct opcodes total):

| Object | Version | Opcode | Message | Direction | Path | Payload |
| --- | --- | --- | --- | --- | --- | --- |
| `ShellManager` | `1` | `0` | `CreateShellSurface` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `surface: u32`, `role: u8` (`1` StatusBar, `2` Background, `3` Overlay) |
| `ShellManager` | `1` | `1` | `ActivateView` | Client -> Server | Call | `queued_before: u64`, `view_id: u64` (`!= 0`) |
| `ShellManager` | `1` | `2` | `RequestStop` | Client -> Server | Call | `queued_before: u64`, `session_id: u64` (`0` targets foreground), `scope: u8` (`1` FocusedJobs) |
| `ShellManager` | `1` | `3` | `Destroy` | Client -> Server | Queued | None |
| `ShellManager` | `2` | `4` | `FocusView` | Client -> Server | Call | `queued_before: u64`, `view_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `5` | `AddLogicalOutput` | Client -> Server | Call | `queued_before: u64`, `x/y/width/height: u32`, `transform: u8` (`0..=3`), `scale_num/scale_den: u32` (`!= 0`) |
| `ShellManager` | `2` | `6` | `RemoveLogicalOutput` | Client -> Server | Call | `queued_before: u64`, `output_id: u32` (`!= 0`) |
| `ShellManager` | `1` | `0` | `ViewAppeared` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`), `role: u8` (`1` Application, `2` Shell) |
| `ShellManager` | `1` | `1` | `ViewDisappeared` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`) |
| `ShellManager` | `1` | `2` | `ActiveViewChanged` | Server -> Client | Event (reserved) | `view_id: u64`, `session_id: u64` (both `0` or both non-zero), `focus_gen: u64` |
| `ShellManager` | `1` | `3` | `StopReported` | Server -> Client | Event (reserved) | `stop_id: u64`, `outcome: u8` (`0` Accepted, `1` RejectedUnknownPeer, `2` RejectedDenied, `3` RejectedFailed, `4` QueueFull) |
| `ShellManager` | `2` | `4` | `ViewReady` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `5` | `ViewUnresponsive` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `6` | `ViewRecovered` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `7` | `AppDialogRequested` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`), `parent_view_id: u64`, `modal: u8` (`0`/`1`) |
| `ShellSurface` | `1` | `0` | `SetPlacement` (v1) | Client -> Server | Call | `queued_before: u64`, `layer: u8` (`2` Shell only on v1), `x: u32`, `y: u32`, `width: u32`, `height: u32` (36-byte frame) |
| `ShellSurface` | `2` | `0` | `SetPlacement` (v2) | Client -> Server | Call | Same as v1 plus `output_id: u32`; permits `Background` (`0`), `Shell` (`2`), or `Overlay` (`3`) (40-byte frame) |
| `ShellSurface` | `1` | `1` | `Destroy` | Client -> Server | Queued | None |
| `ShellSurface` | `2` | `2` | `SetVisible` | Client -> Server | Call | `queued_before: u64`, `visible: u8` (`0`/`1`) |
| `ShellSurface` | `2` | `3` | `SetLayer` | Client -> Server | Call | `queued_before: u64`, `layer: u8` (permits `Background` `0`, `Shell` `2`, or `Overlay` `3`) |
| `ShellSurface` | `1` | `0` | `Configure` | Server -> Client | Event (reserved) | `width: u32`, `height: u32` |

Key shell-extension rules:

- **`Welcome` role filtering**: `Session.Welcome.interfaces` includes
  `ShellManager` (`0x0100`, max version `1` or `2`) only for sessions holding
  the shell role when shell extensions are enabled; application and restricted
  sessions see only active core interfaces. `ShellSurface` (`0x0101`) is
  created through `ShellManager.CreateShellSurface` and is not a bindable
  global.
- **Role enforcement on `Bind`**: non-shell sessions calling `Session.Bind`
  for any interface in `0x0100..=0x01FF` receive `Reply(PermissionDenied,
  detail = interface)` without closing the session or advancing `last_client_id`.
- **Layer enforcement on `SetPlacement` and `SetLayer`**: on `ShellSurface` v1,
  `SetPlacement` permits only `Shell` (`2`). On `ShellSurface` v2, both
  `SetLayer` and `SetPlacement` v2 permit `Background` (`0`), `Shell` (`2`),
  and `Overlay` (`3`), and reject `Application` (`1`) and the server-reserved
  `Trusted` (`4`) layer with `Reply(PermissionDenied, detail = 0x0101)` without
  closing the session. Zero-area or overflowing rectangles return
  `Reply(InvalidArgument, detail = 0)` without closing the session.
- **Manager destruction**: `ShellManager.Destroy` releases the manager global
  while leaving existing `ShellSurface` objects alive and usable.
- **Shell-extension events**: all 9 shell-extension events (`ViewAppeared`,
  `ViewDisappeared`, `ActiveViewChanged`, `StopReported`, `ViewReady`,
  `ViewUnresponsive`, `ViewRecovered`, `AppDialogRequested`, and
  `ShellSurface.Configure`) go through the session's event queue as events that
  must arrive, not as ordinary ones (`C_E = 64`), so ordinary event overflow
  never drops shell control state. While they wait for a free slot, the server
  keeps at most 64 of them (`MAX_RESERVED_SHELL_EVENTS = 64`). Once it holds
  64, newly arriving non-`Configure` notifications are dropped directly while
  an incoming `ShellSurface.Configure` evicts the oldest non-`Configure`
  notification so `Configure` is retained (or is itself dropped if all 64
  entries already hold `Configure` events), and overflow is recorded until
  `ShellManager` rebinds.
- **Deterministic fuzzing**: `kosmo-proto` tests run fixed-seed random
  (`FUZZ_RANDOM_BYTES = 10_000`) and mutated-frame
  (`FUZZ_MUTATED_FRAMES = 1_000`) wire fuzz sweeps across all baseline core,
  v2 core, shell-extension v1/v2, and reserved skeleton messages, verifying
  zero panics and canonical round-trip equality
  (`encode(decode(bytes)) == bytes`).

## Canonical wire format and frozen bounds

Every frame is canonical and self-delimiting:

- **Frame header (8 bytes, little-endian)**: `object: u32`, `opcode: u16`,
  and `length: u16` where `length >= 8`, `length <= MAX_FRAME` (`512` B) on
  `Session` v1 or `length <= MAX_FRAME_V2` (`8_192` B) on `Session` v2+, and
  `length % 4 == 0`.
- **Arguments and segments**: arguments occupy whole 4-byte words (`u64`
  low word first; narrow `u16`/`u8`/enum values carry zero upper bits).
  Variable-length segments carry a 4-byte count followed by zero-padded
  4-byte-aligned payload (`bytes`, UTF-8 `string` without NUL, or word
  `array`) with nesting depth at most `MAX_NESTING = 1`.
- **Canonical round-trip**: decoders reject truncated headers/bodies
  (`Truncated`), trailing bytes or oversized frames/segments (`TooLong`),
  nonzero high/padding bits or out-of-range values (`OutOfRange`), so
  `encode(decode(bytes)) == bytes` and `decode(encode(msg)) == msg`.
- **Frozen bounds**:
  - `MAX_FRAME = 512` bytes (`Session` v1)
  - `MAX_FRAME_V2 = 8_192` bytes (`Session` v2+)
  - `MAX_CLIPBOARD_BYTES = 4_096` bytes per inline `Clipboard` snapshot
  - `MAX_CLIPBOARD_TYPES = 8` MIME type tags per `Clipboard` offer or snapshot
  - `MAX_CLIPBOARD_TYPE_LEN = 64` bytes per `Clipboard` MIME type tag
  - `MAX_TEXT_INPUT_BYTES = 256` bytes per reserved text-input / IME UTF-8 segment
  - `MAX_KEYBOARD_V1_NAMED_KEY = 9` and `MAX_KEYBOARD_V2_NAMED_KEY = 13`
  - `MAX_DAMAGE = 16` rectangles per `Surface.Commit`
  - `MAX_INTERFACES = 32` entries per `Session.Welcome`
  - `MAX_SESSION_OBJECTS = 128` live objects per `ObjectTable`
  - `MAX_NESTING = 1` segment nesting level
  - `C_E = 64` ordinary event-queue slots per session
  - `C_R = 64` request-queue slots per session
  - `DECODE_MAX_HEAP_ALLOC = 0` bytes during frame decoding
  - Inline stack size bounds: `size_of::<Request>() <= 5_120` bytes and
    `size_of::<Event>() <= 4_352` bytes
  - Deterministic fuzz constants: `FUZZ_RANDOM_BYTES = 10_000` and
    `FUZZ_MUTATED_FRAMES = 1_000`

## Per-object version negotiation

- **Protocol major version (`0`)**: `Session.Hello` carries the client's
  `major` version and highest supported `session_version`. A `major != 0`
  receives `Reply(VersionMismatch, detail = 0)` and closes the connection.
  Otherwise `Welcome.session_version = min(client, server_max)` and
  `Welcome.interfaces` lists every interface offered to the session's role
  with its server maximum version.
- **v1 peer compatibility**: when `Welcome.session_version == 1`, the server
  advertises only baseline core interfaces `1..=6` (plus `ShellManager` for
  shell sessions), caps `Session` at version `1` and `MAX_FRAME = 512`, keeps
  all v1 messages byte-for-byte identical, and degrades `Keyboard` v2
  `NamedKey 10..=13` to `Char('\0')` preserving `HidUsage`. Creating a
  `FrameCredit` or `PresentationFeedback` via `Surface` v2 on a `Session` v1
  connection returns `Reply(Unsupported, detail = interface)`.
- **Object-creation pinning**: `Bind` and creating calls (`CreateBuffer`,
  `CreateSurface`, `CreateAppView`, `CreatePopup`, `CreateDialog`,
  `Surface.RequestFrame`, `Surface.RequestFeedback`, `Seat.GetKeyboard`,
  `ShellManager.CreateShellSurface`) carry the new object's `version` (`>= 1`),
  which is pinned in `ObjectTable` for the object's lifetime. Multiple live
  objects of the same interface may exist simultaneously at different versions.
- **Server validation**: `version == 0` triggers `OutOfRange` (`66`);
  `version > Welcome` or an unoffered/reserved interface returns
  `Unsupported` (`2`); an interface forbidden for the session role returns
  `PermissionDenied` (`3`).

## Wire error codes and transport rules

Protocol v0 defines 15 unchanged wire error codes: 6 Class A synchronous call
errors (`1..=6`, returned in `Session.Reply.status`, preserving the session
except `VersionMismatch`) and 9 Class B protocol violations (`64..=72`, sent
via `Session.Violation.reason` on the reserved event slot before closing the
session):

| Code | Name | Class | Meaning |
| --- | --- | --- | --- |
| `1` | `VersionMismatch` | A | `Hello` major version differs from server (`detail = server_major`), closes connection |
| `2` | `Unsupported` | A | Unoffered/reserved interface (`7..=11`, `17`, unassigned) or requested `version` above `Welcome` (`detail = interface`) |
| `3` | `PermissionDenied` | A | Interface, `CreateAppView`/`CreateDialog`, disallowed `SetPlacement`/`SetLayer` layer, or shell-only call disallowed for session role (`detail = interface`) |
| `4` | `QuotaExceeded` | A | Session quota or capacity limit exceeded (`detail`: `1` surfaces, `2` views, `3` buffers, `4` buffer bytes, `13` `InterfaceId::Clipboard` provider byte quota or global pending-read cap, `14` `InterfaceId::Output` logical output capacity `MAX_OUTPUTS = 4`) |
| `5` | `InvalidArgument` | A | Invalid `BufferDesc`, disallowed format, bad memory object, zero-area popup/placement rect, `CreateDialog` `version < 2`, unbindable interface, or rejected clipboard snapshot/type/version argument (`detail = 13` for `InterfaceId::Clipboard`) |
| `6` | `OutOfMemory` | A | Server could not allocate internal state for the call (including clipboard snapshot version exhaustion with `detail = 13`) |
| `64` | `Truncated` | B | Frame shorter than header, stated length, or expected arguments/segments for object's pinned version |
| `65` | `TooLong` | B | Frame exceeds `MAX_FRAME` (`512` B on v1) or `MAX_FRAME_V2` (`8_192` B on v2+), has trailing bytes, or segment count exceeds bound |
| `66` | `OutOfRange` | B | Unknown enum, invalid UTF-8/NUL string, nonzero reserved/high/padding bits, unaligned length, or `0` ID/version/epoch |
| `67` | `UnknownOperation` | B | Opcode undefined for target object's interface and pinned version |
| `68` | `UnknownObject` | B | Target or referenced object ID is not a live object of the session (including destroyed and retired one-shot objects) |
| `69` | `WrongKind` | B | Referenced live object implements a different interface than required |
| `70` | `BadNewId` | B | Client `new_id` outside `[2, 2^31)` or not strictly increasing |
| `71` | `StateViolation` | B | Request violates object state machine, singleton bind rule, `queued_before`, or `C_R` bound |
| `72` | `BufferFault` | B | Server faulted while copying from a committed client buffer during latch |

Non-wire client transport outcomes (`QueueFull`, `Timeout`, `Disconnected`)
belong to the client transport port rather than the wire error table.
Transport rules split operations into synchronous low-frequency calls
(carrying `queued_before: u64` and keeping at most one in-flight call) and
bounded per-frame request/event queues (`C_R = 64` requests; `C_E = 64`
ordinary events plus `R = B_max + 2` reserved slots, where `B_max` is the
session's quota of buffers: one slot for the `Buffer.Released` of each buffer,
one for a `Keyboard.Overflow`, and one for a `Session.Violation`).
`Session.Lost` and `Clipboard.SnapshotData` may also use the reserved slots,
and the 9 shell-extension events go through the same event queue; none of them
adds a slot, so `R` is the same with and without the shell role. A frame that
finds the queue full stays in the server's own memory until the server puts it
again or drops it. Of the shell-extension events that wait there, the server
keeps at most 64 (`MAX_RESERVED_SHELL_EVENTS`): beyond them it drops newly
arriving non-`Configure` notifications directly, while an incoming
`ShellSurface.Configure` evicts the oldest non-`Configure` entry, or is dropped
if all 64 entries already hold `Configure`. The server never synchronously
waits on clients when writing replies or events.

## Conformance requirements

The conformance suite in `kosmo-proto-conformance` enforces these 36 numbered
requirements (`1..=18` baseline v1 via `run_server_conformance` and
`run_client_conformance`, executed by both loopback self-tests and
`kosmo_server::ConformanceServer` in
[`tests/server_conformance.rs`](../../../display/proto-conformance/tests/server_conformance.rs);
plus `19..=30` compatible v2 and shell-extension v2 and `31..=36` reconnect and
epoch rules via
`run_v2_server_conformance`, `run_v2_client_conformance`,
`run_full_server_conformance`, and `run_full_client_conformance`, verified in
[`tests/conformance.rs`](../../../display/proto-conformance/tests/conformance.rs)):

1. **Session handshake and major version check** (`check_server_r01`, `check_client_r01`): `Hello(major != 0)` must return `VersionMismatch(1)` and close the connection; `Hello(major == 0)` must return `Welcome` with `session_version = min(client, server_max)`, server `epoch`, `formats`, output dimensions, and role-allowed interfaces.
2. **Session lifecycle and `Bind` negotiation** (`check_server_r02`, `check_client_r02`): any non-`Hello` message before establishment or a second `Hello` triggers `StateViolation(71)` and closes the session; `Bind` checks `version` (`0` triggers `OutOfRange(66)`, above offered or unoffered/reserved returns `Unsupported(2)`, disallowed for role returns `PermissionDenied(3)`, unbindable interface returns `InvalidArgument(5)`).
3. **Object identifiers and call ordering** (`check_server_r03`, `check_client_r03`): client `new_id` must lie in `[2, 2^31)` and strictly increase (else `BadNewId(70)`); unknown or destroyed object references trigger `UnknownObject(68)` and mismatched kinds trigger `WrongKind(69)`; a `queued_before` count mismatching processed queued requests triggers `StateViolation(71)`.
4. **Session liveness probing** (`check_server_r04`, `check_client_r04`): `Ping.serial` strictly increases within a session; `Pong.serial` must match an outstanding unacknowledged `Ping.serial`, otherwise triggering `StateViolation(71)` and closing the session.
5. **Session close cleanup and memory-object guard** (`check_server_r05`, `check_client_r05`): closing a session releases all child objects (`0` live children) and lapses pending buffer-release obligations; attaching a memory object to any call other than `CreateBuffer` returns `InvalidArgument(5)`.
6. **`CreateBuffer` validation and quotas** (`check_server_r06`): validates `BufferDesc`, pixel format membership in `Welcome.formats`, and exactly one attached memory object of size at least `stride * height` (else `InvalidArgument(5)`), and charges buffer count and buffer byte quotas (`QuotaExceeded(4)` detail `3` or `4`).
7. **Buffer state machine** (`check_server_r07`, `check_client_r07`): follows `Writable -> Committed -> Released -> Writable`; each commit receives `Released(commit_seq)` exactly once (or lapses on session close), and the server keeps the buffer non-writable until the client consumes `Released` (earlier reuse or destruction triggers `StateViolation(71)`).
8. **`BufferFault` and safe destruction** (`check_server_r08`): a read/copy fault during latch emits `Violation(BufferFault(72))` on the reserved slot and closes the session; `Buffer.Destroy` is valid only in `Writable` and refunds buffer count and byte quotas.
9. **Surface one-way role lifecycle** (`check_server_r09`): transitions `NoRole -> AppView -> RoleLost`; `CreateAppView` on a surface with an active or lost role, or `Commit` on `NoRole` or `RoleLost`, triggers `StateViolation(71)`.
10. **`Commit` sequence and damage semantics** (`check_server_r10`, `check_client_r10`): `seq` strictly increases per surface (else `StateViolation(71)`); `damage` carries at most `MAX_DAMAGE` (`16`) rectangles (empty `0`-rectangle damage is valid, zero-area rectangles are dropped, and out-of-bounds rectangles are clipped); a newer unread commit supersedes the prior pending commit by immediately releasing its buffer unread and merging its damage.
11. **`Surface.Destroy` in any state** (`check_server_r11`): valid in `NoRole`, `AppView`, and `RoleLost`, cascading destruction to its `AppView` and emitting `Released` once for each pending unreleased committed buffer after access stops.
12. **`CreateAppView` authorization, quotas, and initial configuration** (`check_server_r12`, `check_client_r12`): missing application role returns `PermissionDenied(3)`; exceeding view count or private-copy buffer byte quota returns `QuotaExceeded(4)` detail `2` or `4`; on success `AppView.Configure(width, height)` is enqueued before `Reply` is returned.
13. **`AppView.Destroy` and size hints** (`check_server_r13`, `check_client_r13`): `AppView.Destroy` transitions the owning surface to `RoleLost` and refunds view and private-copy byte quotas; committing a buffer whose dimensions differ from `Configure` is valid and causes no protocol error.
14. **Logical seat and keyboard uniqueness** (`check_server_r14`, `check_client_r14`): at most 1 `Seat` per session (a second `Bind(5)` triggers `StateViolation(71)`) and at most 1 `Keyboard` per `Seat` (a second `Seat.GetKeyboard` triggers `StateViolation(71)`).
15. **`Seat.Destroy` cascading destruction** (`check_server_r15`): destroying `Seat` cascades to its `Keyboard`, after which no further keyboard events are emitted.
16. **Focus transition order and `Key` fields** (`check_server_r16`, `check_client_r16`): `Enter` and `Leave` carry `(surface, epoch, focus_gen)`; moving focus away emits synthetic releases (`synthetic == 1 && action == KeyAction::Release`) with the old stamp for each pressed key, then `Leave`, then `Enter` on the new focus; `Key` carries physical `HidUsage`, resolved `KeyMeaning`, `ModSet`, `KeyAction`, and `MonoTime`.
17. **Client filtering and destruction** (`check_client_r17`): the client drops events whose `epoch != Welcome.epoch` or whose source/target objects were destroyed, receives no events after `Keyboard.Destroy`, and receives an immediate `Enter` if focus is already on a session view when `Keyboard` is created.
18. **Ordinary event queue overflow and recovery** (`check_server_r18`, `check_client_r18`): when ordinary slots (`C_E = 64`) fill, the server enqueues one `Keyboard.Overflow` on the reserved slot, drops ordinary events, and preserves must-deliver events; once the client consumes `Overflow`, the server re-sends current `Configure` for affected views and current `Enter` for the focused view, while the client treats all keys as released and focus as left until the next `Enter`.
19. **Session v2 frame limit and reserved `Session.Lost`** (`check_server_r19`, `check_client_r19`): `Session` v2 raises the frame limit to `MAX_FRAME_V2 = 8_192` bytes (while `Session` v1 stays capped at `MAX_FRAME = 512` bytes, rejecting longer frames with `TooLong(65)`) and delivers reserved `Session.Lost(epoch != 0)` (rejecting `epoch == 0` with `OutOfRange(66)` and `Session.Lost` on v1 with `UnknownOperation(67)`).
20. **Reserved core slot rejection** (`check_server_r20`): reserved slots `7..=11` and `17` (`Capture`) are omitted from `Session.Welcome`; `Session.Bind` for any of them replies `Unsupported(2, detail = interface)` while keeping the session open and leaving `last_client_id` unchanged; `Bind(0)` or `version == 0` triggers `OutOfRange(66)` and targeting an unbound reserved ID triggers `UnknownObject(68)`.
21. **`Popup` (`12`) role lifecycle** (`check_server_r21`, `check_client_r21`): `Session.CreatePopup` (v2) assigns the `Popup` role to a `NoRole` surface anchored to a live parent surface and enqueues `Popup.Configure` before `Reply(Ok)`; `Popup.Reposition`, `Popup.Dismissed`, and `Popup.Destroy` (`RoleLost`) follow the surface role rules; `CreatePopup` on v1 triggers `UnknownOperation(67)`, roled/reused surfaces trigger `StateViolation(71)`, unknown or non-surface parents trigger `UnknownObject(68)`/`WrongKind(69)`, and zero-area anchor/size returns `InvalidArgument(5)`.
22. **`Clipboard` (`13`) singleton eager snapshot** (`check_server_r22`, `check_client_r22`): `Session.Bind(13)` creates a singleton `Clipboard` on `Session` v2 (`Unsupported(2)` on v1, second bind triggers `StateViolation(71)`); `SetSnapshot` carries up to `8` MIME tags (`<= 64` B UTF-8 without NUL) and `<= 4_096` B inline payload (`TooLong(65)`/`OutOfRange(66)` on overflow or invalid tags); `ReadSnapshot` enqueues reserved `SnapshotData` before `Reply(Ok)`; `OfferAvailable`, `Clear`, and `Destroy` manage snapshot visibility and lifetime.
23. **`Output` (`14`) logical notifications** (`check_server_r23`, `check_client_r23`): `Session.Bind(14)` delivers `Geometry` (`transform` `0..=3`, non-zero `scale_num`/`scale_den`), `ModeChanged`, `Removed`, and `Done`, and stops emitting after `Output.Destroy`; invalid transforms (`>= 4`) or zero scale ratios decode as `OutOfRange(66)`, and messaging a destroyed `Output` triggers `UnknownObject(68)`.
24. **`FrameCredit` (`15`) pacing lifecycle** (`check_server_r24`, `check_client_r24`): created via `Surface.RequestFrame` (on a roled `Surface` v2) or `Session.Bind(15)`, delivers monotonic `Credit(target_time, interval_ns)`, and cleans up on `FrameCredit.Destroy`; `RequestFrame` on `Surface` v1 triggers `UnknownOperation(67)`, on `NoRole`/`RoleLost` triggers `StateViolation(71)`, and on `Session` v1 returns `Unsupported(2, detail = 15)`.
25. **`PresentationFeedback` (`16`) one-shot outcomes** (`check_server_r25`, `check_client_r25`): `Surface.RequestFeedback` (on a roled `Surface` v2) creates a one-shot object delivering a single `Presented(commit_seq, time, trace)` or `Discarded(commit_seq, trace)` before retiring (`Destroy` valid before completion); `RequestFeedback` on `Surface` v1 triggers `UnknownOperation(67)`, on `NoRole` triggers `StateViolation(71)`, on `Session` v1 returns `Unsupported(2, detail = 16)`, and messaging a retired object triggers `UnknownObject(68)`.
26. **`Session.CreateDialog` (`AppView` v2) and `AckConfigure`** (`check_server_r26`, `check_client_r26`): `Session.CreateDialog` creates `AppView` v2 (`parent`, `modal`), enqueues 20-byte `Configure` v2 with `serial` before `Reply(Ok)`, and accepts `AppView.AckConfigure(serial)` while `AppView` v1 retains 16-byte `Configure`; `version < 2` returns `InvalidArgument(5)`, non-application roles return `PermissionDenied(3)`, `AckConfigure` on v1 triggers `UnknownOperation(67)`, invalid `modal` values trigger `OutOfRange(66)`, and v1/v2 `Configure` length mismatches close the peer.
27. **`Surface.Commit` v2 and `Keyboard.Key` v2 `trace` field** (`check_server_r27`, `check_client_r27`; 0.1 byte-for-byte replay invariance across all 34 v1 messages verified by `replay_v01_34_messages_zero_byte_diff` in `kosmo-proto`): `Surface` v2 `Commit` and `Keyboard` v2 `Key` (72 bytes) append `trace: u64`, while v1 objects keep exact 0.1 wire layouts (64-byte `Key`); sending a v2 frame length to a v1 object triggers `TooLong(65)` and sending a v1 frame length to a v2 object triggers `Truncated(64)`.
28. **`Seat` v2 `Capabilities`** (`check_server_r28`, `check_client_r28`): `Seat` v2 delivers `Capabilities(caps: u32)` with `KEYBOARD` (`1`) set while `Seat` v1 emits none; reserved capability bits (`caps & !0x7 != 0`) decode as `OutOfRange(66)`, and `Capabilities` on `Seat` v1 decodes as `UnknownOperation(67)`.
29. **`Keyboard` v2 `NamedKey` `10..=13` and v1 degradation** (`check_server_r29`, `check_client_r29`): `Keyboard` v2 delivers `NamedKey` `10..=13` (`Up`, `Down`, `PageUp`, `PageDown`), while `Keyboard` v1 degrades `10..=13` to `Char('\0')` preserving `HidUsage` in a 64-byte frame; `NamedKey` `10..=13` on `Keyboard` v1 wire and `0` or `>= 14` on `Keyboard` v2 wire decode as `OutOfRange(66)`.
30. **Privileged shell extension v2** (`check_server_r30`, `check_client_r30`): `ShellManager` v2 (`0x0100`, singleton shell-only) and `ShellSurface` v2 (`0x0101`) round-trip `SetVisible`, `SetLayer`, `SetPlacement` v2, `FocusView`, `AddLogicalOutput`, `RemoveLogicalOutput`, and reserved events `ViewReady`, `ViewUnresponsive`, `ViewRecovered`, and `AppDialogRequested`; v2 `SetLayer` and `SetPlacement` v2 permit `Background`, `Shell`, and `Overlay` while rejecting `Application` and `Trusted` with `PermissionDenied(3, detail = 0x0101)` (v1 `SetPlacement` permits `Shell` only); non-shell `Bind(0x0100)` returns `PermissionDenied(3)`, second `Bind(0x0100)` triggers `StateViolation(71)`, v2 opcodes on v1 trigger `UnknownOperation(67)`, and zero `view_id`/`output_id` or invalid transform/modal values trigger `OutOfRange(66)`.
31. **Multi-session `Session.Lost` broadcast and client handoff** (`check_server_r31`, `check_client_r31`; real server/client coverage: `kosmo-server` `d1_sessions::server_core_broadcast_session_lost_skips_v1_closed_and_zero_epoch_under_overflow`, `d3_loop_and_handover::server_loop_broadcast_session_lost_flushes_v2_skips_v1_and_reclaims_dead`, `kosmo-client` `reconnect::tests::session_lost_transitions_client_to_closed_and_hands_off_to_reconnect`, `reconnect::tests::session_lost_zero_epoch_and_v1_reject_without_adopting_epoch`, `d2_headless_server::hr01_cmd_emit_lost_and_client_reconnect_cross_process`): building on requirement 19's wire and reserved-slot rules, `Session.Lost(epoch)` carries the server's current non-zero `Welcome.epoch` and is enqueued at most once per open `Session` v2+ session (so repeated broadcasts stay idempotent within `C_E + R`, skipping v1, closed, and mismatched/zero epochs); the client drops `Session.Lost` whose epoch differs from `Welcome.epoch`, transitions to lost/closed on a matching epoch, rejects subsequent calls with `Closed`, and hands off to reconnect on a strictly newer epoch while rejecting `Session.Lost(0)` (`OutOfRange(66)`) or `Session.Lost` on v1 (`UnknownOperation(67)`) without adopting epoch `0`.
32. **Reconnect handshake, advancing epoch, and non-regressing client IDs** (`check_server_r32`, `check_client_r32`; real client coverage: `kosmo-client` `reconnect::tests::host_default_policy_total_backoff_stays_within_400ms`, `reconnect::tests::backoff_bounds_at_limit_and_over_limit_with_injected_clock`, `reconnect::tests::restart_bounds_at_limit_and_over_limit_never_calls_connector`, `reconnect::tests::reconnect_rejects_zero_equal_and_regressed_epochs_and_overflow_id`, `d2_headless_server::hr02_handshake_flap_backoff_and_recovery_cross_process`): reconnecting via fresh `Session.Hello -> Welcome(new_epoch > old_epoch)` resets `ObjectTable`, `queued_before = 0`, and `commit_seq = 1` while advancing client object IDs monotonically (`new_id = prev_last_id + 1`, compatible with `new_id > last_client_id`); clients reject `Welcome` carrying `epoch == 0`, equal `old_epoch`, or regressed epochs without adopting stale state, reject exhausted `min_next_id > CLIENT_ID_MAX` before sending `Hello`, and duplicate `Hello` on an established session triggers `StateViolation(71)`.
33. **Post-reconnect old-epoch object handle invalidation** (`check_server_r33`, `check_client_r33`; real server/client coverage: `kosmo-server` `d1_sessions::server_core_epoch_equality_zero_refusal_and_post_reconnect_old_handles_unknown`, `kosmo-client` `reconnect::tests::old_epoch_handles_rejected_locally_with_zero_wire_frames_and_stale_events_dropped`, `reconnect::tests::old_epoch_buffer_released_never_unlocks_new_buffer_and_rejects_unknown_id`): after reconnecting to a new epoch, all seven core handle kinds (`Seat`, `Keyboard`, `Buffer`, `Surface`, `AppView`, `FrameCredit`, `PresentationFeedback`) from the previous epoch never alias new-epoch IDs, are rejected locally on the old closed session (`Closed`) and on the new client session (`InvalidState`, zero wire frames emitted), never unlock new-epoch buffers on stale `Buffer.Released`, and trigger `UnknownObject(68)` if injected directly onto the new server, while newly allocated handles round-trip `Configure`, `Commit`, `Buffer.Released`, and `Presented`.
34. **Post-reconnect old-epoch keyboard event filtering** (`check_server_r34`, `check_client_r34`; real client/UI coverage: `kosmo-client` `reconnect::tests::old_epoch_handles_rejected_locally_with_zero_wire_frames_and_stale_events_dropped`, `kosmo-calc` `reconnect_kill` stale-epoch delivery checks): after reconnecting to a new epoch, stale-epoch keyboard events (`Enter`, `Leave`, `Key` v1 and v2 with `epoch != Welcome.epoch`) are dropped with zero deliveries and leave focused surface and pressed-key state unchanged, while new-epoch events with restarted `FocusGen` deliver in exact order (`Enter`, `Key(Press)`, `Key(synthetic Release)`, `Leave`) with exact stamps.
35. **Server epoch equality adoption and zero restart leaks** (`check_server_r35`; real server coverage: `kosmo-server` `d1_sessions::server_core_epoch_equality_zero_refusal_and_post_reconnect_old_handles_unknown`): each server instance adopts its launcher-provided non-zero epoch by equality only without self-incrementing, advertises the identical `Welcome.epoch` across all sessions, and releases all live child objects and pending release obligations (`0`) on close; zero epochs are clamped or refused, pre-restart object IDs trigger `UnknownObject(68)`, and `queued_before > 0` on the first call of a restarted instance triggers `StateViolation(71)`.
36. **Privileged shell reconnect re-authentication and non-shell denial** (`check_server_r36`, `check_client_r36`; real server/client coverage: `kosmo-server` `d1_sessions::server_core_epoch_equality_zero_refusal_and_post_reconnect_old_handles_unknown`, `kosmo-client` `reconnect::tests::shell_reconnect_reauthenticates_and_invalidates_old_handles_while_app_denied`, `d2_headless_server::hr03_shell_socket_reconnect_reauth_and_app_denial_cross_process`): a privileged shell session reconnecting on a new epoch re-authenticates via the shell endpoint, receives `ShellManager` v2 in `Welcome`, rejects old-epoch `ShellManager` and `ShellSurface` handles locally (`Closed` on old session, `InvalidState` with zero wire frames on new session) and with `UnknownObject(68)` on the server, and allocates new non-regressing shell handles cleanly, while an application session reconnecting on the new epoch omits `ShellManager` from `Welcome` and receives `PermissionDenied(3)` on `Bind(0x0100)` without closing the session.

## Wayland comparison table

Every interface in protocol v0 maps one-to-one to a row below: the 11 active
core interfaces (`1..=6` and `12..=16`) carry status `v0 (provisional)`, the 6
reserved core slots (`7..=11` and `17`) carry status `reserved`, and the 2
privileged shell-extension interfaces (`0x0100..=0x0101`) carry status
`shell extension v0 (provisional)`. An automated test in
[`display/proto-conformance/tests/wayland_table.rs`](../../../display/proto-conformance/tests/wayland_table.rs)
verifies that this 19-row table matches `InterfaceId::ALL_V0` (preserving
`InterfaceId::ALL` of length 6 and `InterfaceId::ALL_DEFINED` of length 8) and
matches all 36 numbered requirements above one-to-one.

| Object | Number | Status | Wayland | Difference | Difficulty |
| --- | --- | --- | --- | --- | --- |
| Session | 1 | v0 (provisional) | `wl_display` and `wl_registry`, with security-context | Identity comes from the authenticated endpoint, which core Wayland lacks; only protocol violations close a session, while every Wayland protocol error ends the connection; the protocol has a major version, and objects take their versions when bound or created, as in Wayland | Low |
| Buffer | 2 | v0 (provisional) | `wl_buffer`, through `wl_shm` or dma-buf | Exactly one `Released` for each commit, while a Wayland compositor may read pixels anytime until release; formats map to little-endian DRM fourcc codes (`Rgba8Premul` -> `ABGR8888` premultiplied, `Xrgb8888` -> `XRGB8888`, `Rgb565` -> `RGB565`, `Argb8888Premul` -> `ARGB8888` premultiplied) | Medium |
| Surface | 3 | v0 (provisional) | `wl_surface` | Content and damage arrive in one `Commit` with a sequence number (plus optional `trace` in v2, `RequestFrame`, and `RequestFeedback`), whereas Wayland uses separate attach, damage, and commit requests | Low |
| AppView | 4 | v0 (provisional) | `xdg_toplevel` | Position and size come only from the window policy; v1 has no configure acknowledgement, while v2 adds dialogs (`CreateDialog`), `Configure` `serial`, and `AckConfigure` | Low |
| Seat | 5 | v0 (provisional) | `wl_seat` | One logical seat per session; `Seat` v1 reports no capabilities while `Seat` v2 adds `Capabilities` (setting only the `KEYBOARD` bit in 0.2) | Medium |
| Keyboard | 6 | v0 (provisional) | `wl_keyboard` | The server delivers physical usage and resolved key meaning without sending a key map and produces repeats itself (`Keyboard` v2 adds `trace` and scroll `NamedKey 10..=13` with v1 degradation); a compatibility service generates XKB key maps for Linux programs | Medium |
| EmbeddedView | 7 | reserved | None | Server-controlled embedded slot bounds and revocation for nested views; wire skeleton only, omitted from `Welcome`, and `Bind` returns `Unsupported` | High |
| Pointer | 8 | reserved | `wl_pointer` | Reserved pointer wire skeleton only; omitted from `Welcome`, and `Bind` returns `Unsupported` | Medium |
| Touch | 9 | reserved | `wl_touch` | Reserved touch wire skeleton only; omitted from `Welcome`, and `Bind` returns `Unsupported` | Medium |
| TextInput | 10 | reserved | `zwp_text_input_v3` | Reserved text-input wire skeleton only; omitted from `Welcome`, and `Bind` returns `Unsupported` | Medium |
| ImeSession | 11 | reserved | `zwp_input_method_v2` | Reserved input-method wire skeleton only; omitted from `Welcome`, and `Bind` returns `Unsupported` | Medium |
| Popup | 12 | v0 (provisional) | `xdg_popup` | Anchored to a live parent surface with server-enforced placement bounds, `Reposition`, `Configure`, and `Dismissed` notifications | Low |
| Clipboard | 13 | v0 (provisional) | `wl_data_device` and `wl_data_offer` | Single object using eager immutable snapshots sealed inline on copy (up to `4_096` bytes and 8 MIME tags) under focus and serial gating, without delayed pull or cross-client data sources | Medium |
| Output | 14 | v0 (provisional) | `wl_output` | Logical output geometry, mode, removal, and completion events only, hiding hardware DRM and plane details | Low |
| FrameCredit | 15 | v0 (provisional) | `wl_callback` | Dedicated paced frame-credit object carrying monotonic `target_time` and `interval_ns` hints | Low |
| PresentationFeedback | 16 | v0 (provisional) | `wp_presentation_feedback` | One-shot per-commit outcome (`Presented` or `Discarded`) carrying `commit_seq` and `trace`, omitting device-only hardware fields on hosts | Low |
| Capture | 17 | reserved | `ext_image_copy_capture_manager_v1` | Reserved capture slot only: omitted from `Welcome`, `Bind` always returns `Unsupported` while keeping the session open, and release builds keep zero capture roles and zero capture entrypoints | High |
| ShellManager | 0x0100 (256) | shell extension v0 (provisional) | `zwlr_layer_shell_v1` and `ext-foreign-toplevel-list-v1` | Offered only to the singleton privileged shell session; combines shell-surface creation, view-lifecycle and dialog notifications, focus/activation requests, logical output control, and foreground stop forwarding over reserved event slots without exposing raw peer credentials | Medium |
| ShellSurface | 0x0101 (257) | shell extension v0 (provisional) | `zwlr_layer_surface_v1` | v1 `SetPlacement` permits `Shell` only, while v2 `SetLayer` and `SetPlacement` v2 permit `Background`, `Shell`, or `Overlay` and reject `Application` and `Trusted` with `PermissionDenied` without closing the session, alongside `SetVisible` and reserved `Configure` events | Low |
