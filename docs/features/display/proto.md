# Display protocol

The library `kosmo-proto` in the `display/` workspace defines kosmo's
provisional v0 display protocol: its six core interfaces and 23 messages,
the canonical bounded wire format, per-object version negotiation, the
15-code wire error model, and the session state validator. Its companion
crate `kosmo-proto-conformance` in layer D4 holds the 18-requirement
conformance suite skeleton (`ServerConformance` and `ClientConformance`),
in-memory loopback self-tests, and the 1-to-1 Wayland table check.

The [display server](server.md) (`kosmo-server`) and [display client](client.md)
library (`kosmo-client`) wire live IPC frames and memory objects through
`kosmo-proto`: `kosmo-server` runs against `kosmo-proto-conformance` (paired
with `LoopbackClient` for the client-side checks), while `kosmo-client` runs
its own 10-requirement transport conformance suite and cross-process tests
against `kosmo-server-headless`, in addition to `kosmo-proto`'s unit tests,
deterministic zero-allocation fuzz tests, and loopback conformance self-tests.

`kosmo-proto` is pure core: `#![no_std]` with `alloc`, `#![forbid(unsafe_code)]`,
no build script, no interior mutability, and no external crates.io
dependencies, depending only on `kosmo-types`. Decoding performs zero heap
allocations. The design rules that it follows are in the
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
`decode_event`, `decode_with_interface`), session state validator
(`SessionNegotiator`, `ObjectTable`, `ServerConfig`, `SessionRole`),
bounds constants, and wire error types.
[`kosmo-proto-conformance`](../../../display/proto-conformance/src/lib.rs)
exposes `REQUIREMENTS`, `ServerConformance`, `ClientConformance`,
`run_server_conformance`, `run_client_conformance`, `LoopbackServer`, and
`LoopbackClient`.

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto-conformance
```

## Core objects, reserved slots, and extensions

Protocol v0 defines exactly 6 core objects (`u16` interface numbers `1..=6`):

| Number | Object | Role |
| --- | --- | --- |
| `1` | `Session` | Connection capability, handshake, binding, creation, liveness, violations |
| `2` | `Buffer` | Client pixel buffer backed by an attached memory object |
| `3` | `Surface` | Atomic content and damage commit target |
| `4` | `AppView` | Application surface role and logical size configuration |
| `5` | `Seat` | Logical input seat merging keyboard-like input device services |
| `6` | `Keyboard` | Keyboard focus lifecycle, key events, and queue overflow recovery |

- **Reserved core slots (`7..=11`)**: `7` `EmbeddedView`, `8` `Pointer`,
  `9` `Touch`, `10` `TextInput`, and `11` `ImeSession` are reserved in the
  interface number table. `kosmo-proto` defines no types or messages for
  them, `Session.Welcome` never lists them, and `Session.Bind` returns
  `Unsupported`.
- **Privileged shell extension (`0x0100..=0x01FF`)**: defines two privileged
  shell-extension interfaces (`0x0100` `ShellManager` v1 and `0x0101`
  `ShellSurface` v1) kept separate from the 6 core interfaces (`1..=6`) and
  23 core messages. `Session.Welcome` offers `ShellManager` only to sessions
  carrying the shell role; non-shell sessions attempting `Session.Bind` in
  `0x0100..=0x01FF` receive `PermissionDenied` (`3`) while keeping the
  session open. Unassigned slots `0x0102..=0x01FF` return `Unsupported` for
  shell sessions.
- **Object identifiers (`u32`)**: `0` is invalid/none; `1` is `Session`;
  `[2, 2^31)` is the client-allocated range, strictly increasing and never
  reused within a session; `[2^31, 2^32 - 1)` is reserved for server-created
  objects; `2^32 - 1` is reserved.

## Messages

The 6 core interfaces define 23 messages (13 client requests and 10 server
events):

| Object | Message | Direction | Path | Payload |
| --- | --- | --- | --- | --- |
| `Session` | `Hello` | Client -> Server | Call | `queued_before = 0`, `major: u16`, `session_version: u32` |
| `Session` | `Welcome` | Server -> Client | Reply | `epoch: u64`, `formats: u32`, `output_width: u32`, `output_height: u32`, `session_version: u32`, `interfaces` segment |
| `Session` | `Reply` | Server -> Client | Reply | `status: u16` (`0` or Class A `1..=6`), `detail: u32` |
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

Key protocol invariants:

- **`Keyboard.Key` synthetic invariant**: `synthetic` must be `0` or `1`,
  and `synthetic == 1` is valid only when `action == KeyAction::Release`;
  any other combination decodes as `OutOfRange` (`66`).
- **Empty `Surface.Commit` damage**: a `damage` array with `0` rectangles
  is valid on `Surface.Commit`, advances `seq`, and participates normally in
  commit latching, superseding, and buffer release.
- **Memory-object attachment rule**: only `Session.CreateBuffer` accepts an
  attached memory object (requiring exactly 1). Attaching a memory object
  to any other call returns `InvalidArgument` (`5`); attaching one to a
  queued request is a protocol violation.

## Privileged shell extension (provisional)

The privileged shell extension (`shell extension v0 (provisional)`) adds two
interfaces in the `0x0100..=0x01FF` extension range—`ShellManager` (`0x0100`,
version `1`) and `ShellSurface` (`0x0101`, version `1`)—and 11 canonical wire
messages (6 client requests and 5 server events), kept strictly separate from
the 6 core objects and 23 core messages above:

| Object | Opcode | Message | Direction | Path | Payload |
| --- | --- | --- | --- | --- | --- |
| `ShellManager` | `0` | `CreateShellSurface` | Client -> Server | Call | `queued_before: u64`, `new_id: u32`, `version: u32`, `surface: u32`, `role: u8` (`1` StatusBar, `2` Background, `3` Overlay) |
| `ShellManager` | `1` | `ActivateView` | Client -> Server | Call | `queued_before: u64`, `view_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `RequestStop` | Client -> Server | Call | `queued_before: u64`, `session_id: u64` (`0` targets foreground), `scope: u8` (`1` FocusedJobs) |
| `ShellManager` | `3` | `Destroy` | Client -> Server | Queued | None |
| `ShellManager` | `0` | `ViewAppeared` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`), `role: u8` (`1` Application, `2` Shell) |
| `ShellManager` | `1` | `ViewDisappeared` | Server -> Client | Event (reserved) | `view_id: u64` (`!= 0`), `session_id: u64` (`!= 0`) |
| `ShellManager` | `2` | `ActiveViewChanged` | Server -> Client | Event (reserved) | `view_id: u64`, `session_id: u64` (both `0` or both non-zero), `focus_gen: u64` |
| `ShellManager` | `3` | `StopReported` | Server -> Client | Event (reserved) | `stop_id: u64`, `outcome: u8` (`0` Accepted, `1` RejectedUnknownPeer, `2` RejectedDenied, `3` RejectedFailed, `4` QueueFull) |
| `ShellSurface` | `0` | `SetPlacement` | Client -> Server | Call | `queued_before: u64`, `layer: u8` (`0` Background, `1` Application, `2` Shell, `3` Overlay, `4` Trusted), `x: u32`, `y: u32`, `width: u32`, `height: u32` |
| `ShellSurface` | `1` | `Destroy` | Client -> Server | Queued | None |
| `ShellSurface` | `0` | `Configure` | Server -> Client | Event (reserved) | `width: u32`, `height: u32` |

Key shell-extension rules:

- **`Welcome` role filtering**: `Session.Welcome.interfaces` includes
  `ShellManager` (`0x0100`, version `1`) only for sessions holding the shell
  role when shell extensions are enabled; application and restricted sessions
  see only the 6 core interfaces. `ShellSurface` (`0x0101`) is created through
  `ShellManager.CreateShellSurface` and is not a bindable global.
- **Role enforcement on `Bind`**: non-shell sessions calling `Session.Bind`
  for any interface in `0x0100..=0x01FF` receive `Reply(PermissionDenied,
  detail = interface)` without closing the session or advancing `last_client_id`.
- **Layer enforcement on `SetPlacement`**: requesting any layer other than
  `Shell` (`2`)—including the server-reserved `Trusted` (`4`) layer—returns
  `Reply(PermissionDenied, detail = 0x0101)` without closing the session.
  Zero-area or out-of-bounds rectangles return `Reply(InvalidArgument, detail = 0)`
  without closing the session.
- **Manager destruction**: `ShellManager.Destroy` releases the manager global
  while leaving existing `ShellSurface` objects alive and usable.
- **Must-deliver event slots**: all 5 shell-extension events (`ViewAppeared`,
  `ViewDisappeared`, `ActiveViewChanged`, `StopReported`, and
  `ShellSurface.Configure`) use reserved event slots (`R`) so ordinary event
  queue overflow (`C_E = 64`) never drops shell control state.
- **Deterministic zero-allocation fuzzing**: `kosmo-proto` tests run a
  fixed-seed `1_000`-frame mutated wire fuzz sweep across all 11 shell
  extension messages under `DECODE_MAX_HEAP_ALLOC = 0`, verifying zero panics
  and canonical round-trip equality (`encode(decode(bytes)) == bytes`).

## Canonical wire format and frozen bounds

Every frame is canonical and self-delimiting:

- **Frame header (8 bytes, little-endian)**: `object: u32`, `opcode: u16`,
  and `length: u16` where `8 <= length <= MAX_FRAME` and `length % 4 == 0`.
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
  - `MAX_FRAME = 512` bytes
  - `MAX_DAMAGE = 16` rectangles per `Surface.Commit`
  - `MAX_INTERFACES = 32` entries per `Session.Welcome`
  - `MAX_NESTING = 1` segment nesting level
  - `C_E = 64` ordinary event-queue slots per session
  - `C_R = 64` request-queue slots per session
  - `DECODE_MAX_HEAP_ALLOC = 0` bytes during frame decoding
  - Deterministic fuzz constants: `FUZZ_RANDOM_BYTES = 10_000` and
    `FUZZ_MUTATED_FRAMES = 1_000`

## Per-object version negotiation

- **Protocol major version (`0`)**: `Session.Hello` carries the client's
  `major` version and highest supported `session_version`. A `major != 0`
  receives `Reply(VersionMismatch, detail = 0)` and closes the connection.
  Otherwise `Welcome.session_version = min(client, server_max)` and
  `Welcome.interfaces` lists every interface offered to the session's role
  with its server maximum version.
- **Object-creation pinning**: `Bind` and creating calls (`CreateBuffer`,
  `CreateSurface`, `CreateAppView`, `Seat.GetKeyboard`,
  `ShellManager.CreateShellSurface`) carry the new
  object's `version` (`>= 1`), which is pinned in `ObjectTable` for the
  object's lifetime. Multiple live objects of the same interface may exist
  at different versions.
- **Server validation**: `version == 0` triggers `OutOfRange` (`66`);
  `version > Welcome` or an unoffered/reserved interface returns
  `Unsupported` (`2`); an interface forbidden for the session role returns
  `PermissionDenied` (`3`).

## Wire error codes and transport rules

Protocol v0 defines 15 wire error codes: 6 Class A synchronous call errors
(`1..=6`, returned in `Session.Reply.status`, preserving the session except
`VersionMismatch`) and 9 Class B protocol violations (`64..=72`, sent via
`Session.Violation.reason` on the reserved event slot before closing the
session):

| Code | Name | Class | Meaning |
| --- | --- | --- | --- |
| `1` | `VersionMismatch` | A | `Hello` major version differs from server (`detail = server_major`), closes connection |
| `2` | `Unsupported` | A | Unoffered/reserved interface or requested `version` above `Welcome` (`detail = interface`) |
| `3` | `PermissionDenied` | A | Interface, `CreateAppView`, non-`Shell` `SetPlacement`, or shell-only `RequestStop` disallowed for session role (`detail = interface`) |
| `4` | `QuotaExceeded` | A | Session quota exceeded (`detail`: `1` surfaces, `2` views, `3` buffers, `4` buffer bytes) |
| `5` | `InvalidArgument` | A | Invalid `BufferDesc`, disallowed format, bad memory object, or unbindable interface |
| `6` | `OutOfMemory` | A | Server could not allocate internal state for the call |
| `64` | `Truncated` | B | Frame shorter than header, stated length, or expected arguments/segments |
| `65` | `TooLong` | B | Frame exceeds `MAX_FRAME`, has trailing bytes, or segment count exceeds bound |
| `66` | `OutOfRange` | B | Unknown enum, nonzero reserved/high/padding bits, unaligned length, or `0` ID/version |
| `67` | `UnknownOperation` | B | Opcode undefined for target object's interface and version |
| `68` | `UnknownObject` | B | Target or referenced object ID is not a live object of the session |
| `69` | `WrongKind` | B | Referenced live object implements a different interface than required |
| `70` | `BadNewId` | B | Client `new_id` outside `[2, 2^31)` or not strictly increasing |
| `71` | `StateViolation` | B | Request violates object state machine, `queued_before`, or `C_R` bound |
| `72` | `BufferFault` | B | Server faulted while copying from a committed client buffer during latch |

Non-wire client transport outcomes (`QueueFull`, `Timeout`, `Disconnected`)
belong to the client transport port rather than the wire error table.
Transport rules split operations into synchronous low-frequency calls
(carrying `queued_before: u64` and keeping at most one in-flight call) and
bounded per-frame request/event queues (`C_R = 64` requests; `C_E = 64`
ordinary events plus reserved slots `R = B_max + 2` for `Buffer.Released`,
`Keyboard.Overflow`, `Session.Violation`, and the 5 must-deliver
shell-extension events). The server never
synchronously waits on clients when writing replies or events.

## Conformance requirements

The conformance suite in `kosmo-proto-conformance` enforces these 18
numbered requirements across the 6 core object state machines (`Session`
1–5, `Buffer` 6–8, `Surface` 9–11, `AppView` 12–13, `Seat` 14–15,
`Keyboard` 16–18):

1. **Session handshake and major version check**: `Hello(major != 0)` must return `VersionMismatch(1)` and close the connection; `Hello(major == 0)` must return `Welcome` with `session_version = min(client, server_max)`, server `epoch`, `formats`, output dimensions, and role-allowed interfaces.
2. **Session lifecycle and `Bind` negotiation**: any non-`Hello` message before establishment or a second `Hello` triggers `StateViolation(71)` and closes the session; `Bind` checks `version` (`0` triggers `OutOfRange(66)`, above offered or unoffered/reserved returns `Unsupported(2)`, disallowed for role returns `PermissionDenied(3)`, unbindable interface returns `InvalidArgument(5)`).
3. **Object identifiers and call ordering**: client `new_id` must lie in `[2, 2^31)` and strictly increase (else `BadNewId(70)`); unknown or destroyed object references trigger `UnknownObject(68)` and mismatched kinds trigger `WrongKind(69)`; a `queued_before` count mismatching processed queued requests triggers `StateViolation(71)`.
4. **Session liveness probing**: `Ping.serial` strictly increases within a session; `Pong.serial` must match an outstanding unacknowledged `Ping.serial`, otherwise triggering `StateViolation(71)` and closing the session.
5. **Session close cleanup and memory-object guard**: closing a session releases all child objects (`0` live children) and lapses pending buffer-release obligations; attaching a memory object to any call other than `CreateBuffer` returns `InvalidArgument(5)`.
6. **`CreateBuffer` validation and quotas**: validates `BufferDesc`, pixel format membership in `Welcome.formats`, and exactly one attached memory object of size at least `stride * height` (else `InvalidArgument(5)`), and charges buffer count and buffer byte quotas (`QuotaExceeded(4)` detail `3` or `4`).
7. **Buffer state machine**: follows `Writable -> Committed -> Released -> Writable`; each commit receives `Released(commit_seq)` exactly once (or lapses on session close), and the server keeps the buffer non-writable until the client consumes `Released` (earlier reuse or destruction triggers `StateViolation(71)`).
8. **`BufferFault` and safe destruction**: a read/copy fault during latch emits `Violation(BufferFault(72))` on the reserved slot and closes the session; `Buffer.Destroy` is valid only in `Writable` and refunds buffer count and byte quotas.
9. **Surface one-way role lifecycle**: transitions `NoRole -> AppView -> RoleLost`; `CreateAppView` on a surface with an active or lost role, or `Commit` on `NoRole` or `RoleLost`, triggers `StateViolation(71)`.
10. **`Commit` sequence and damage semantics**: `seq` strictly increases per surface (else `StateViolation(71)`); `damage` carries at most `MAX_DAMAGE` (`16`) rectangles (empty `0`-rectangle damage is valid, zero-area rectangles are dropped, and out-of-bounds rectangles are clipped); a newer unread commit supersedes the prior pending commit by immediately releasing its buffer unread and merging its damage.
11. **`Surface.Destroy` in any state**: valid in `NoRole`, `AppView`, and `RoleLost`, cascading destruction to its `AppView` and emitting `Released` once for each pending unreleased committed buffer after access stops.
12. **`CreateAppView` authorization, quotas, and initial configuration**: missing application role returns `PermissionDenied(3)`; exceeding view count or private-copy buffer byte quota returns `QuotaExceeded(4)` detail `2` or `4`; on success `AppView.Configure(width, height)` is enqueued before `Reply` is returned.
13. **`AppView.Destroy` and size hints**: `AppView.Destroy` transitions the owning surface to `RoleLost` and refunds view and private-copy byte quotas; committing a buffer whose dimensions differ from `Configure` is valid and causes no protocol error.
14. **Logical seat and keyboard uniqueness**: at most 1 `Seat` per session (a second `Bind(5)` triggers `StateViolation(71)`) and at most 1 `Keyboard` per `Seat` (a second `Seat.GetKeyboard` triggers `StateViolation(71)`).
15. **`Seat.Destroy` cascading destruction**: destroying `Seat` cascades to its `Keyboard`, after which no further keyboard events are emitted.
16. **Focus transition order and `Key` fields**: `Enter` and `Leave` carry `(surface, epoch, focus_gen)`; moving focus away emits synthetic releases (`synthetic == 1 && action == KeyAction::Release`) with the old stamp for each pressed key, then `Leave`, then `Enter` on the new focus; `Key` carries physical `HidUsage`, resolved `KeyMeaning`, `ModSet`, `KeyAction`, and `MonoTime`.
17. **Client filtering and destruction**: the client drops events whose `epoch != Welcome.epoch` or whose source/target objects were destroyed, receives no events after `Keyboard.Destroy`, and receives an immediate `Enter` if focus is already on a session view when `Keyboard` is created.
18. **Ordinary event queue overflow and recovery**: when ordinary slots (`C_E = 64`) fill, the server enqueues one `Keyboard.Overflow` on the reserved slot, drops ordinary events, and preserves must-deliver events; once the client consumes `Overflow`, the server re-sends current `Configure` for affected views and current `Enter` for the focused view, while the client treats all keys as released and focus as left until the next `Enter`.

## Wayland comparison table

Every defined interface in protocol v0 maps one-to-one to a row below: the 6
core interfaces (`1..=6`) carry status `v0 (provisional)` and the 2 privileged
shell-extension interfaces (`0x0100..=0x0101`) carry status
`shell extension v0 (provisional)`. An automated test in
`kosmo-proto-conformance` verifies that this table matches
`InterfaceId::ALL_DEFINED` (preserving `InterfaceId::ALL` of length 6) and the
18 numbered requirements above.

| Object | Number | Status | Wayland | Difference | Difficulty |
| --- | --- | --- | --- | --- | --- |
| Session | 1 | v0 (provisional) | `wl_display` and `wl_registry`, with security-context | Identity comes from the authenticated endpoint, which core Wayland lacks; only protocol violations close a session, while every Wayland protocol error ends the connection; the protocol has a major version, and objects take their versions when bound or created, as in Wayland | Low |
| Buffer | 2 | v0 (provisional) | `wl_buffer`, through `wl_shm` or dma-buf | Exactly one `Released` for each commit, while a Wayland compositor may read pixels anytime until release; formats map to little-endian DRM fourcc codes (`Rgba8Premul` -> `ABGR8888` premultiplied, `Xrgb8888` -> `XRGB8888`, `Rgb565` -> `RGB565`, `Argb8888Premul` -> `ARGB8888` premultiplied) | Medium |
| Surface | 3 | v0 (provisional) | `wl_surface` | Content and damage arrive in one `Commit` with a sequence number, whereas Wayland uses separate attach, damage, and commit requests | Low |
| AppView | 4 | v0 (provisional) | `xdg_toplevel` | Position and size come only from the window policy, with no configure acknowledgement in v0 | Low |
| Seat | 5 | v0 (provisional) | `wl_seat` | One logical seat per session; v0 reports no device capability events | Medium |
| Keyboard | 6 | v0 (provisional) | `wl_keyboard` | The server delivers physical usage and resolved key meaning without sending a key map and produces repeats itself; a compatibility service generates XKB key maps for Linux programs | Medium |
| ShellManager | 0x0100 (256) | shell extension v0 (provisional) | `zwlr_layer_shell_v1` and `ext-foreign-toplevel-list-v1` | Offered only to the singleton privileged shell session; combines shell-surface creation, view-lifecycle notifications, activation requests, and foreground stop forwarding over reserved event slots without exposing raw peer credentials | Medium |
| ShellSurface | 0x0101 (257) | shell extension v0 (provisional) | `zwlr_layer_surface_v1` | Restricted to the `Shell` layer (rejecting `Trusted` and non-shell layers with `PermissionDenied` without closing the session), with explicit pixel-coordinate placement and reserved `Configure` events | Low |

Reserved core slots (`7..=11`, added in a later release) correspond to:
`EmbeddedView` (`none`, High), `Pointer` (`wl_pointer`, Medium), `Touch`
(`wl_touch`, Medium), `TextInput` (`text-input-v3`, Medium), and
`ImeSession` (`input-method-v2`, Medium).
