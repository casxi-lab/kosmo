# Surface and buffer lifecycle

The library `kosmo-surface` in the `display/` workspace tracks the
surface and buffer lifecycle of kosmo's display server, one of the pure
cores of its trusted core. It keeps open client sessions with their
per-session resource quotas, surfaces and their roles, client buffers
and their states, pending commits with merged damage regions, and
in-flight copy obligations. It validates every transition before
mutating state and rejects invalid requests without changing the core.

In the display server `kosmo-server`, the outer layer registers sessions,
buffers, surfaces and application views as clients create them, turns protocol
requests and compositor latch or copy events into inputs of
[`Surfaces::step`](../../../display/surface/src/surface.rs), routes the
returned outputs (`Released`, `CopyTask`, `CopyCompleted` and `BufferFault`) to
clients and the compositor, and counts rejections. Unit and integration tests
also drive the library directly.

The crate is pure core: `no_std` with `alloc`, without unsafe code,
build script, interior mutability or external dependencies. It depends
only on the shared types `kosmo-types`, for pixel formats, buffer
descriptions, pixel conversion and damage regions, and on no other core;
the keys of its sessions, surfaces, buffers and views are its own `u64`
newtypes. It reads no clock, sets no timer, takes no random numbers,
uses no floating point and only ordered collections, keeps no counters
of historical events, and is not published. The design rules that it
follows are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[buffer sealing and private copies](../../architecture.md#buffer-sealing-and-private-copies),
[pure-core rules](../../architecture.md#pure-core-rules) and
[protocol errors](../../architecture.md#protocol-errors) sections of
the architecture.

## Using it

`Surfaces::new` builds a core from `Limits` (maximum open sessions,
default per-session quotas and per-session quota ceiling).
`Surfaces::step` is the only function that changes state: it takes one
`Input` and returns an `Outcome`, which is either `Accepted` with the
ordered list of `Output` values or `Rejected` with a `Rejection` reason
while leaving the core unchanged. Read-only queries take `&self`.

This is the example of the documentation of `kosmo-surface`, which
`cargo test` runs:

```rust
use kosmo_surface::{
    BufferKey, Input, Limits, Outcome, Output, SessionKey, SurfaceKey, Surfaces, ViewKey,
    copy_rows,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

let mut core = Surfaces::new(Limits::DEFAULT).unwrap();
let (s, u, b, v) = (
    SessionKey::new(1),
    SurfaceKey::new(1),
    BufferKey::new(1),
    ViewKey::new(1),
);
let desc = BufferDesc::new(2, 2, 8, PixelFormat::Rgba8Premul).unwrap();
assert_eq!(
    core.step(Input::CreateSession { session: s, quotas: None }),
    Outcome::Accepted(vec![])
);
assert_eq!(
    core.step(Input::CreateSurface { session: s, surface: u }),
    Outcome::Accepted(vec![])
);
assert_eq!(
    core.step(Input::AttachAppView { session: s, surface: u, view: v, width: 2, height: 2 }),
    Outcome::Accepted(vec![])
);
assert_eq!(
    core.step(Input::CreateBuffer { session: s, buffer: b, desc }),
    Outcome::Accepted(vec![])
);

let mut damage = Damage::new(desc);
damage.add(0, 0, 2, 2);
assert_eq!(
    core.step(Input::Commit { session: s, surface: u, seq: 1, buffer: b, damage }),
    Outcome::Accepted(vec![])
);
assert_eq!(
    core.step(Input::Latch { surface: u }),
    Outcome::Accepted(vec![Output::CopyTask {
        session: s,
        surface: u,
        view: v,
        buffer: b,
        desc,
        damage,
    }])
);

let src = [0xAA_u8; 16];
let mut private_copy = [0_u8; 16];
copy_rows(desc, &src, &damage, desc, &mut private_copy).unwrap();
assert_eq!(private_copy, src);
assert_eq!(
    core.step(Input::CompleteCopy { buffer: b }),
    Outcome::Accepted(vec![
        Output::CopyCompleted { session: s, surface: u, view: Some(v), buffer: b, damage },
        Output::Released { session: s, buffer: b, seq: 1 },
    ])
);
```

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-surface
```

## Surface roles and buffer states

Every surface has one of three roles in its lifetime:

- `NoRole`: freshly created by `CreateSurface`, before an application
  view is attached. It cannot commit or detach.
- `AppView`: attached once by `AttachAppView` with a logical size
  (`width`, `height`), charging `width * height * 4` private copy bytes
  to the session. Commit sequence numbers on the surface start at `1`
  and strictly increase (`seq > last_seq`, where `last_seq` starts at
  `0`).
- `RoleLost`: entered permanently when `DetachAppView` detaches the
  application view. A `RoleLost` surface cannot attach a new view or
  accept commits; it can only be destroyed with `DestroySurface`.

Every live buffer has one of three states:

- `Writable`: owned by the client; eligible for `Commit` or
  `DestroyBuffer`.
- `Committed`: pending in a surface's single pending slot awaiting
  `Latch`. A `Committed` buffer cannot be destroyed with `DestroyBuffer`
  and cannot be committed again until released. If a newer `Commit`
  arrives on the same surface while a pending `Committed` buffer is
  still unread, the older buffer is superseded, immediately returns to
  `Writable` with `Output::Released`, and its damage is merged into the
  new commit (clipped and bounded to `MAX_DAMAGE_RECTS`).
- `Reading`: latched by `Latch` when the surface has a pending
  `Committed` buffer and no copy already in flight. `Latch` emits
  `Output::CopyTask`. A `Reading` buffer stays tracked across
  `DetachAppView` or `DestroySurface` with its target view marked `None`
  until `CompleteCopy` returns it to `Writable` (emitting
  `Output::CopyCompleted` with `view: None` and `Output::Released`) or
  `FailCopy` faults the session.

## Sealing by copy and faults

Committed content is sealed by copying damaged rectangles on `Latch`:

- `copy_rows` and `copy_rect_rows` copy damaged pixels from a client
  buffer slice described by `BufferDesc` into a `Rgba8Premul` private
  copy slice using safe Rust and checked slice indexing, aligning at the
  top-left corner and clipping rectangles beyond the target view.
  `Rgba8Premul` sources copy row segments directly; other formats copy
  each damaged row into a staging row and convert through
  `kosmo_types::convert`.
- Once the copy completes, mutating the source client buffer before the
  client observes `Released` leaves the private snapshot unchanged.
- If reading the client buffer fails during `Reading`, `FailCopy` emits
  `Output::BufferFault` with code `72` (`BUFFER_FAULT_CODE`) and closes
  the entire session, clearing all its surfaces, buffers, views and
  pending or reading obligations.

## Quotas

Each open session enforces four resource quotas (`SessionQuotas`).
`Limits::DEFAULT` allows up to `64` open sessions and sets each open
session's default and ceiling quotas to:

| Constant | Value | Meaning |
| --- | --- | --- |
| `DEFAULT_MAX_SURFACES_PER_SESSION` | `32` | Default live surfaces limit (`QuotaKind::Surfaces`, code `1`) |
| `DEFAULT_MAX_VIEWS_PER_SESSION` | `32` | Default live application views limit (`QuotaKind::Views`, code `2`) |
| `DEFAULT_MAX_BUFFERS_PER_SESSION` (`B_max`) | `32` | Default live buffers limit (`QuotaKind::Buffers`, code `3`) |
| `DEFAULT_MAX_BUFFER_BYTES_PER_SESSION` (`BYTES_max`) | `134_217_728` (128 MiB) | Default combined live buffer and private copy bytes (`2 * MAX_BUFFER_BYTES`, `QuotaKind::BufferBytes`, code `4`) |
| `DEFAULT_RESERVED_EVENT_SLOTS` (`R`) | `34` | Reserved session event slots (`B_max + 2`) |

`AttachAppView` charges `width * height * 4` bytes of `Rgba8Premul`
private copy against `buffer_bytes` until `DetachAppView`,
`DestroySurface` or `CloseSession` refunds them. `CreateSession`
accepts `Option<SessionQuotas>` to grant per-session quotas up to
`Limits::max_quotas`, rejecting zero quotas (`InvalidQuotas`) and
quotas above the ceiling (`QuotaExceedsCeiling`). Sessions are isolated:
one session's usage or teardown never affects another.

## Inputs, outputs and rejections

| Input | Effect when accepted | Primary rejections |
| --- | --- | --- |
| `CreateSession { session, quotas }` | Opens session with `quotas` or default | `SessionKeyNotGreater`, `SessionsFull`, `InvalidQuotas`, `QuotaExceedsCeiling` |
| `CreateBuffer { session, buffer, desc }` | Registers `Writable` buffer, charges count and `desc.byte_len()` | `BufferKeyNotGreater`, `UnknownSession`, `QuotaExceeded(Buffers \| BufferBytes)` |
| `CreateSurface { session, surface }` | Registers `NoRole` surface | `SurfaceKeyNotGreater`, `UnknownSession`, `QuotaExceeded(Surfaces)` |
| `AttachAppView { session, surface, view, width, height }` | Sets `AppView` role, charges view count and `width * height * 4` bytes | `ViewKeyNotGreater`, `UnknownSession`, `UnknownSurface`, `WrongSession`, `SurfaceAlreadyHasRole`, `SurfaceRoleLost`, `InvalidViewSize`, `QuotaExceeded(Views \| BufferBytes)` |
| `Commit { session, surface, seq, buffer, damage }` | Sets pending `Committed` buffer; if one was pending, releases it unread and merges damage | `UnknownSession`, `UnknownSurface`, `WrongSession`, `SurfaceHasNoRole`, `SurfaceRoleLost`, `SeqNotGreater`, `UnknownBuffer`, `BufferNotWritable`, `DamageMismatch` |
| `Latch { surface }` | Moves pending buffer to `Reading` and emits `CopyTask` | `UnknownSurface`, `SurfaceHasNoRole`, `SurfaceRoleLost`, `CopyInFlight`, `NoPendingCommit` |
| `CompleteCopy { buffer }` | Returns `Reading` buffer to `Writable`; emits `CopyCompleted` and `Released` | `UnknownBuffer`, `BufferNotReading` |
| `FailCopy { buffer }` | Emits `BufferFault` (code `72`) and closes the session | `UnknownBuffer`, `BufferNotReading` |
| `DetachAppView { session, surface }` | Moves surface to `RoleLost`, refunds private copy bytes, releases pending unread, invalidates any `Reading` view | `UnknownSession`, `UnknownSurface`, `WrongSession`, `SurfaceHasNoRole`, `SurfaceRoleLost` |
| `DestroyBuffer { session, buffer }` | Removes `Writable` buffer and refunds count and bytes | `UnknownSession`, `UnknownBuffer`, `WrongSession`, `BufferNotWritable` |
| `DestroySurface { session, surface }` | Removes surface in any role, refunds view/bytes, releases pending unread, preserves any `Reading` tracking with `view: None` | `UnknownSession`, `UnknownSurface`, `WrongSession` |
| `CloseSession { session }` | Closes session and clears all its surfaces, buffers, views and obligations with no `Released` outputs | `UnknownSession` |

Every rejected `step` returns `Outcome::Rejected(reason)` and leaves the
entire `Surfaces` state equal to a clone taken before the call.

## The bounded exhaustive test

The test target `exhaustive` in `display/surface/tests/exhaustive/`
walks all reachable transitions up to six steps from two roots by BFS,
deduplicated on the full observable core state (`Eq`/`Ord`) and checked
against an independent reference model (`tests/exhaustive/model.rs`)
and five invariants (`P1`–`P5`) at every step:

| Constant | Value | Meaning |
| --- | --- | --- |
| `SESSIONS` | `2` | Client sessions `s0` and `s1` |
| `SURFACES_PER_SESSION` | `2` | Up to 2 surfaces per session (`u0`, `u1` on `s0`; `u2` on `s1`) |
| `SURFACES` | `3` | Distinct surface keys `u0..u2` |
| `VIEWS` | `3` | Distinct application view keys `v0..v2` |
| `SURFACES_QUOTA` | `2` | Per-session surface quota |
| `VIEWS_QUOTA` | `2` | Per-session application view quota |
| `BUFFERS_QUOTA` | `2` | Per-session buffer limit (`s0` uses 3 buffer keys `b0, b1, b3`; `s1` uses 1 `b2`) |
| `BUFFERS` | `4` | Distinct buffer keys `b0..b3` |
| `BUFFER_BYTES_PER_UNIT` | `256` | Size in bytes of each 8x8 `Rgba8Premul` buffer or private copy |
| `BYTES_QUOTA` | `768` | Per-session byte quota (`256` B per 8x8 buffer or private copy) |
| `STEPS` | `6` | Maximum BFS depth |
| `MAX_COMBINED_TRANSITIONS` | `50_000` | Maximum combined transitions budget across both explorations |
| `MAX_COMBINED_BYTES` | `2_000_000` | Maximum combined TSV byte size budget across both files |
| `EXHAUSTIVE_STATES`, `EXHAUSTIVE_TRANSITIONS` | `497`, `7,656` | States and transitions from the empty root |
| `LIFECYCLE_STATES`, `LIFECYCLE_TRANSITIONS` | `900`, `10,560` | States and transitions from the seeded 2-session root |

Invariants checked at every step:

- **P1 (Exactly-once release or session void):** every accepted
  `Commit` yields exactly one `Released` (via supersede, detach, surface
  destroy or `CompleteCopy`) or becomes void on `CloseSession` or
  `FailCopy`, with zero lost and zero duplicate releases.
- **P2 (No access after release or close):** a released buffer is
  `Writable` and absent from every surface's pending and reading slots;
  after `CloseSession` or `FailCopy`, no object of that session remains.
- **P3 (Single exclusive holder):** any buffer is held by at most one
  surface pending slot or one `Reading` copy, never both and never two
  surfaces.
- **P4 (Quota and object conservation):** per-session surface, view,
  buffer and byte counts equal live objects plus private copies, stay
  within quotas, zero out on close or fault, and sessions are isolated.
- **P5 (Reference model equivalence):** step outcome, outputs and
  projected observable state match `tests/exhaustive/model.rs`
  element-for-element.

### The frozen vectors

Two frozen TSV vector files live under `display/surface/tests/vectors/`:

| File | Root | States | Transitions | Lines | Bytes | SHA-256 |
| --- | --- | --- | --- | --- | --- | --- |
| `exhaustive.tsv` | Empty core | `497` | `7,656` | `7,657` | `624,712` | `3dd5ab9f27aa162709b489bb7aa928cdfee444f52ba73d66690e7666fefa0f63` |
| `lifecycle.tsv` | Seeded active 2-session state (`s0`: `u0`/`v0`, `u1` `NoRole`, `b0`, `b1`; `s1`: `u2`/`v1`, `b2`) | `900` | `10,560` | `10,561` | `1,143,650` | `28682c5d0e1ca88a2150bbe4d9a3576dd71dbd43de4b961ef8650990e18ff9fd` |

Each file starts with one header line followed by one line per transition
(`7,657` lines in `exhaustive.tsv` and `10,561` lines in `lifecycle.tsv`).
Both files are UTF-8 ASCII with LF line ends and no comments, with six
tab-separated columns (`id`, `from`, `input`, `outputs`, `to`,
`observed`), in ABNF (RFC 5234; `TAB = %x09`, and quoted strings are
case-sensitive as with RFC 7405's `%s`):

```text
file       = header LF *(row LF)
header     = "id" TAB "from" TAB "input" TAB "outputs" TAB "to" TAB "observed"
row        = id TAB from TAB input TAB outputs TAB to TAB observed
id         = number
from       = number
to         = number
number     = "0" / %x31-39 *DIGIT
TAB        = %x09

input      = "create-session:" session
           / "create-buffer:" session ":" buffer
           / "create-surface:" session ":" surface
           / "attach-view:" session ":" surface ":" view
           / "commit:" session ":" surface ":" buffer ":" ("next" / "stale" / "bad-damage")
           / "latch:" surface
           / "complete-copy:" buffer
           / "fail-copy:" buffer
           / "detach-view:" session ":" surface
           / "destroy-buffer:" session ":" buffer
           / "destroy-surface:" session ":" surface
           / "close-session:" session

outputs    = "-"
           / "rejected:" rejection
           / output *(";" output)
output     = "released:" session ":" buffer ":" number
           / "copy-task:" session ":" surface ":" view ":" buffer
           / "copy-completed:" session ":" surface ":" (view / "none") ":" buffer
           / "buffer-fault:" session ":" buffer ":72"

observed   = sessions "/" surfaces "/" buffers
sessions   = "none" / sess-obs *("+" sess-obs)
sess-obs   = session ":" number "." number "." number "." number
surfaces   = "none" / surf-obs *("+" surf-obs)
surf-obs   = surface ":" role [ ".p" digit ] [ ".r" digit ]
role       = "n" / (view "." number) / ("x." number)
buffers    = "none" / buf-obs *("+" buf-obs)
buf-obs    = buffer ":" ("w" / ("c." surface "." number) / ("r." surface "." (view / "none") "." number))

session    = "s0" / "s1"
surface    = "u0" / "u1" / "u2"
buffer     = "b0" / "b1" / "b2" / "b3"
view       = "v0" / "v1" / "v2"
digit      = %x30-39
rejection  = "session-key-not-greater" / "sessions-full" / "invalid-quotas"
           / "quota-exceeds-ceiling" / "buffer-key-not-greater"
           / "surface-key-not-greater" / "view-key-not-greater"
           / "unknown-session" / "unknown-surface" / "unknown-buffer"
           / "wrong-session" / "quota-exceeded-surfaces"
           / "quota-exceeded-views" / "quota-exceeded-buffers"
           / "quota-exceeded-buffer-bytes" / "surface-already-has-role"
           / "surface-role-lost" / "surface-has-no-role"
           / "invalid-view-size" / "seq-not-greater"
           / "buffer-not-writable" / "damage-mismatch"
           / "copy-in-flight" / "no-pending-commit" / "buffer-not-reading"
```

Sample rows (one from `exhaustive.tsv` opening `s0`, and one from
`lifecycle.tsv` latching `u0`):

```text
1	0	create-session:s0	-	1	s0:0.0.0.0/none/none
28	1	latch:u0	copy-task:s0:u0:v0:b0	12	s0:2.1.2.768+s1:1.1.1.512/u0:v0.1.r0+u1:n+u2:v1.0/b0:r.u0.v0.1+b1:w+b2:w
```

Regenerate both files from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-surface --test exhaustive -- --ignored write_vectors
```

These TSV files are not goldens (`cargo xtask golden` neither writes nor
checks them). Every normal test run recomputes both explorations in
memory and compares them byte-for-byte against the committed TSV files.
`.gitattributes` marks `display/surface/tests/vectors/*.tsv` with
`-text -merge`.

## Limits

- No display server uses `kosmo-surface` yet: the outer server loop,
  transport-level `copy_rows` over shared memory, and software
  compositing of private copies are outside this crate.
- `Surfaces` keeps no historical event counters inside its state so
  state equality and deduplication stay exact; the outer layer counts
  rejections and emitted outputs.
- Once a surface enters `RoleLost`, it cannot acquire another role in
  its lifetime; clients create a fresh surface instead.

## Requirements

Tests live in `display/surface/tests/`: `transitions.rs` (positive and
negative tests for all 12 transitions), `sealing.rs` (copy-on-latch
sealing and `copy_rows`), `quotas.rs` (constants, overflow rejections,
per-session overrides, refunds and session isolation), and
`exhaustive/main.rs` (`exhaustive_and_lifecycle_keep_p1_to_p5_and_match_vectors`).

1. **Create session:** registers an open session with default or
   custom quotas within the ceiling, rejecting non-increasing keys, full
   sessions, zero quotas and over-ceiling quotas with state unchanged.
   Tests: `tests/transitions.rs`:
   `s01_create_session_positive_initializes_zero_counts`,
   `s01_create_session_negative_rejects_duplicate_monotonic_and_full`;
   `tests/quotas.rs`: `custom_per_session_quotas_and_ceiling_are_enforced`,
   `constructor_rejects_zero_or_over_ceiling_defaults`.
2. **Create buffer:** registers a `Writable` buffer against the
   session's buffer count and byte quotas, rejecting non-increasing
   keys, unknown sessions and quota overflows with state unchanged.
   Tests: `tests/transitions.rs`:
   `s02_create_buffer_positive_registers_writable_and_charges_quota`,
   `s02_create_buffer_negative_rejects_bad_key_unknown_session_and_quotas`;
   `tests/quotas.rs`:
   `exceeding_b_max_buffers_is_rejected_without_mutating_state`,
   `create_buffer_exceeding_bytes_max_is_rejected_without_mutating_state`.
3. **Create surface:** creates a `NoRole` surface within the session's
   surface quota, rejecting non-increasing keys, unknown sessions and
   surface quota overflow with state unchanged. Tests:
   `tests/transitions.rs`: `s03_create_surface_positive_starts_with_no_role`,
   `s03_create_surface_negative_rejects_bad_key_unknown_session_and_quota`.
4. **Attach application view:** attaches an `AppView` once to a `NoRole`
   surface and charges `width * height * 4` private copy bytes toward
   the session's `buffer_bytes` quota, rejecting existing/lost roles,
   non-increasing view keys, invalid sizes and view/byte quota overflows
   with state unchanged. Tests: `tests/transitions.rs`:
   `s04_attach_app_view_positive_transitions_no_role_and_charges_private_bytes`,
   `s04_attach_app_view_negative_rejects_invalid_roles_sizes_keys_and_quotas`;
   `tests/quotas.rs`:
   `attach_app_view_exceeding_bytes_max_with_private_copy_is_rejected_without_mutating_state`.
5. **Commit (empty pending slot):** validates `AppView` role, strictly
   increasing sequence number, `Writable` buffer owned by the same
   session and `Damage` matching `BufferDesc`, placing the buffer in
   `Committed`. Tests: `tests/transitions.rs`:
   `s05_commit_positive_sets_pending_and_committed_state`,
   `s05_commit_negative_rejects_role_seq_cross_session_non_writable_and_damage_mismatch`.
6. **Commit (supersede unread pending):** releases any unread pending
   `Committed` buffer back to `Writable` (`Output::Released`), merges
   old damage before new damage bounded by `MAX_DAMAGE_RECTS`, and
   rejects self-overwriting a `Committed` or `Reading` buffer. Tests:
   `tests/transitions.rs`:
   `s06_supersede_commit_positive_releases_unread_and_merges_damage_within_bound`,
   `s06_supersede_commit_negative_rejects_self_overwrite_of_committed_or_reading_buffer`.
7. **Latch:** moves a pending `Committed` buffer into `Reading` and
   emits `Output::CopyTask`, rejecting surfaces with no role, lost role,
   no pending commit or an already in-flight `Reading` copy. Tests:
   `tests/transitions.rs`:
   `s07_latch_positive_moves_pending_to_reading_and_emits_copy_task`,
   `s07_latch_negative_rejects_empty_pending_or_already_reading`.
8. **Complete copy:** transitions a `Reading` buffer back to `Writable`
   and emits `Output::CopyCompleted` (reporting `Some(view)` or `None`
   if detached/destroyed mid-read) and `Output::Released`, rejecting
   non-`Reading` or unknown buffers. Tests: `tests/transitions.rs`:
   `s08_complete_copy_positive_releases_buffer_and_reports_view_validity`,
   `s08_complete_copy_negative_rejects_non_reading_or_unknown_buffer`.
9. **Fail copy:** emits `Output::BufferFault` (`72`) and closes the
   entire session without affecting other sessions, rejecting
   non-`Reading` or unknown buffers. Tests: `tests/transitions.rs`:
   `s09_fail_copy_positive_emits_buffer_fault_72_and_closes_session`,
   `s09_fail_copy_negative_rejects_non_reading_or_unknown_buffer`.
10. **Detach application view:** transitions an `AppView` surface
    permanently to `RoleLost`, refunds private copy bytes, releases any
    pending unread buffer, and marks any in-flight `Reading` copy's
    target view invalid (`None`). Tests: `tests/transitions.rs`:
    `s10_detach_app_view_positive_refunds_bytes_releases_pending_and_invalidates_reading`,
    `s10_detach_app_view_negative_rejects_no_role_role_lost_and_reattach`.
11. **Destroy buffer and surface:** `DestroyBuffer` destroys only
    `Writable` buffers and refunds count and bytes (rejecting
    `Committed` and `Reading`); `DestroySurface` is valid in any role,
    refunds surface/view/byte quotas, releases any pending unread
    buffer, and keeps any in-flight `Reading` buffer tracked until
    `CompleteCopy` or `FailCopy`. Tests: `tests/transitions.rs`:
    `s11_destroy_buffer_and_surface_positive_refunds_and_keeps_reading_tracked`,
    `s11_destroy_buffer_negative_rejects_committed_and_reading_buffers`;
    `tests/quotas.rs`:
    `destroy_and_detach_refund_quotas_and_isolate_sessions`.
12. **Close session:** clears all surfaces, buffers, views and
    pending/reading obligations for the session with no further
    `Released` outputs, rejecting subsequent operations on the closed
    session. Tests: `tests/transitions.rs`:
    `s12_close_session_positive_clears_all_objects_with_no_released_events`,
    `s12_close_session_negative_rejects_closed_and_subsequent_ops`.
13. **Copy-on-latch sealing:** mutating client buffer bytes after latch
    copy and before `CompleteCopy` (`Released`) leaves the private
    snapshot unchanged; `copy_rows` clips beyond the target view and
    converts pixel formats via `kosmo_types::convert`. Tests:
    `tests/sealing.rs`:
    `client_mutation_after_latch_copy_and_before_released_preserves_private_snapshot`,
    `copy_rows_clips_beyond_target_and_converts_other_formats`,
    `copy_rows_rejects_mismatched_lengths_formats_and_damage`.
14. **Bounded exhaustive verification:** checks invariants `P1`–`P5` and
    replays against the frozen vectors in
    `tests/exhaustive/main.rs`:
    `exhaustive_and_lifecycle_keep_p1_to_p5_and_match_vectors`,
    `scope_constants_are_consistent`.
