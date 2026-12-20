# Clipboard mediation

The library `kosmo-clipboard` in the `display/` workspace implements the
clipboard mediation state machine of kosmo's display server, one of the pure
cores of its trusted core. It seals bounded typed payloads eagerly into
immutable snapshots on copy, enforces input-focus and fresh-input-serial gates
on both copy and paste, validates and negotiates media type tags, assigns
monotonic, non-wrapping version tags (`SetSnapshot` is denied with
`VersionExhausted` once `u64::MAX` is reached), accounts sealed bytes against
per-provider quotas, bounds concurrent outer-layer pending reads, preserves
sealed snapshots when the provider exits, allows explicit live-owner
revocation, and clears all state unconditionally on restricted-mode
transitions.

In the display server `kosmo-server`, the outer clipboard mediator turns
client protocol requests, session disconnects, delivery timeouts and policy
notifications into inputs of
[`Clipboard::step`](../../../display/clipboard/src/clipboard.rs), applies
returned `QuotaDelta` outputs in emitted order, discloses `OfferAvailable`
exclusively to the focused session and delivers `SnapshotDelivered` replies
ahead of `Reply(Ok)`. Unit and integration tests also drive the library
directly.

The crate is pure core: `no_std` with `alloc`, without unsafe code, build
script, interior mutability or external dependencies. It depends only on the
shared types `kosmo-types` (for `Epoch`) and on no other core; session keys,
input serials and snapshot versions are its own `u64` newtypes. It reads no
clock, takes no random numbers, uses no floating point and only ordered
collections (`BTreeMap`, `BTreeSet`, `Vec`), keeps no counters of historical
events, never panics, and is not published. The design rules that it follows
are in [tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[pure-core rules](../../architecture.md#pure-core-rules) and
[clipboard mediator](../../security.md#clipboard-mediator-kosmo-clipboard).

## Using it

`Clipboard::new` constructs an empty core for a non-zero server `Epoch` with
constructor-supplied `Limits`, starting at `SnapshotVersion(0)`.
`Clipboard::step` is the only function that changes state: it takes one
`Input` and returns an `Outcome`, which is either `Accepted` with the ordered
list of `Output` values or `Denied { session, reason }` while leaving the core
bit-for-bit unchanged. Read-only metadata queries take `&self`.

This is the example of the crate documentation of `kosmo-clipboard`, which
`cargo test` runs:

```rust
use kosmo_clipboard::{
    Clipboard, Input, InputSerial, Limits, Outcome, Output, SessionKey, SnapshotVersion, TypeTag,
};
use kosmo_types::Epoch;

let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
let (s1, s2) = (SessionKey::new(1), SessionKey::new(2));

let set = core.step(Input::SetSnapshot {
    session: s1,
    focused_session: Some(s1),
    input_serial: InputSerial::new(10),
    min_fresh_serial: InputSerial::new(10),
    types: vec!["text/plain".to_string()],
    payload: b"2*x".to_vec(),
});
assert_eq!(
    set,
    Outcome::Accepted(vec![
        Output::QuotaDelta { session: s1, delta_bytes: 3 },
        Output::SnapshotStored { version: SnapshotVersion::new(1), charged_bytes: 3 },
    ])
);

let read = core.step(Input::ReadSnapshot {
    session: s2,
    focused_session: Some(s2),
    input_serial: InputSerial::new(11),
    min_fresh_serial: InputSerial::new(11),
    wanted_type: "text/plain".to_string(),
    expected_version: Some(SnapshotVersion::new(1)),
});
assert_eq!(
    read,
    Outcome::Accepted(vec![Output::SnapshotDelivered {
        session: s2,
        type_tag: TypeTag::parse("text/plain").unwrap(),
        version: SnapshotVersion::new(1),
        payload: b"2*x".to_vec(),
    }])
);
assert_eq!(core.pending_reads(), 1);
assert_eq!(
    core.step(Input::CompleteRead { session: s2 }),
    Outcome::Accepted(vec![])
);
assert_eq!(core.pending_reads(), 0);
```

## Trust boundary and outer-server obligations

`kosmo-clipboard` enforces mediation rules over plain values supplied by the
outer display server. Integrators wiring the outer mediator must maintain these
obligations:

- **Trusted-computing-base reference boundary:** `&self` metadata queries never
  return raw payload bytes, and `Debug` formatting on `Clipboard`, `Input` and
  `Output` redacts raw payload bytes (printing only `payload_len` or
  `<N bytes>`) so logs and assertion messages cannot leak clipboard secrets.
  However, because `Clipboard` implements `Clone` (for exact deterministic
  state exploration) and `Clipboard::step` trusts caller-supplied focus and
  input-serial values, any code holding `&Clipboard` or `&mut Clipboard` is
  inside the trusted computing base. Untrusted modules must receive only
  `SnapshotMeta` values, never a reference to `Clipboard`.
- **Focused-only metadata disclosure:** metadata obtained from `&self` queries
  (`version`, `has_snapshot`, `snapshot_meta`, `provider_quota_used`,
  `total_quota_used` and `pending_reads*`) may reveal clipboard occupancy,
  offered type tags, payload length, provider identity or backpressure state.
  The outer server must disclose offer metadata only to the currently focused
  session (for example, announcing offered types upon focus gain) and never
  broadcast it to unfocused background sessions.
- **Trusted focus and serial provenance:** populate `focused_session` and
  `min_fresh_serial` strictly from the server's trusted focus and input
  pipeline, never from client-supplied message fields.
- **Ordered quota application:** apply `Output::QuotaDelta` values in their
  emitted order. On overwrites, the core always emits the old live provider's
  negative refund strictly before the new provider's positive charge so outer
  quota checks never observe a transient over-cap on same-session replacement.
  Zero-byte payloads emit no `QuotaDelta`.
- **Session disconnect forwarding (`ProviderExit`):** forward
  `Input::ProviderExit` whenever a client session disconnects so its pending
  reads are released, its provider byte quota is refunded and its snapshot
  ownership is detached (preventing a disconnected session from retaining quota
  or revoking its snapshot under a reused key while keeping the sealed snapshot
  readable).
- **Pending-read completion, timeout and generation isolation:** forward
  `Input::CompleteRead` exactly once for every `Output::SnapshotDelivered`,
  whether delivery completes, fails or is abandoned under a delivery timeout
  (preventing a stalled reader from exhausting `Limits::max_pending_reads` for
  other sessions). Never forward `Input::CompleteRead` for a delivery issued
  prior to an `Output::Cleared` (`RestrictedModeEntered` /
  `RestrictedModeExited`) or prior to that session's `Input::ProviderExit` (for
  example, by tagging outer-layer in-flight deliveries with a generation
  counter).
- **Shell-independent restricted-mode clearing and domain separation:** forward
  `Input::RestrictedModeChanged` directly from the trusted policy service
  regardless of shell health, and discard any outer-layer queued delivery
  buffers upon `Cleared(RestrictedModeEntered | RestrictedModeExited)`.
  Restricted-mode transitions clear the prior domain's snapshot and pending
  reads, while `SetSnapshot` and `ReadSnapshot` continue to work normally
  within the new domain; cross-domain isolation between normal and restricted
  clients is enforced by the outer server through focus.
- **Production construction:** production servers must construct cores with
  `Clipboard::new` (starting at version `0`), never with the hidden
  `with_initial_version` test helper.

## Transitions, check precedence and denials

Every `Input` is validated completely before mutating state, so every
`Outcome::Denied` leaves the core bit-for-bit identical (`after == before`).

- `Input::SetSnapshot`: checks run in exact order:
  1. `focused_session == Some(session)` (`NotFocused`);
  2. `input_serial >= min_fresh_serial` (`StaleInputSerial`);
  3. `payload.len() <= limits.max_payload_bytes` (`PayloadTooLarge`);
  4. `!types.is_empty()` (`EmptyTypes`);
  5. `types.len() <= limits.max_types` (`TooManyTypes`);
  6. each type tag validated in order for UTF-8 byte length
     `<= limits.max_type_len` (`TypeTagTooLong`), non-empty printable
     non-whitespace ASCII `0x21..=0x7E` (`InvalidTypeTag`), and byte-exact
     uniqueness (`DuplicateTypeTag`);
  7. `payload.len() <= limits.provider_quota_bytes` (`QuotaExceeded`);
  8. `version.checked_add(1)` succeeds (`VersionExhausted`).

  When accepted, any prior live owner with a non-empty payload receives a
  negative `QuotaDelta` first, a non-empty new payload emits a positive
  `QuotaDelta` for `session`, the immutable snapshot is sealed at `version + 1`
  preserving offered tag order, and `SnapshotStored { version, charged_bytes }`
  is emitted. Existing in-flight pending reads are preserved across overwrites.
- `Input::ReadSnapshot`: checks run in exact order:
  1. `focused_session == Some(session)` (`NotFocused`);
  2. `input_serial >= min_fresh_serial` (`StaleInputSerial`);
  3. `wanted_type` validated for UTF-8 byte length (`TypeTagTooLong`) then
     printable non-whitespace ASCII (`InvalidTypeTag`);
  4. `pending_reads() < limits.max_pending_reads` (`PendingReadsExceeded`);
  5. a snapshot is stored (`Empty`);
  6. `expected_version`, if `Some`, equals `snapshot.version`
     (`VersionMismatch`);
  7. `wanted_type` matches an offered tag byte-for-byte (`TypeNotOffered`).

  When accepted, `pending_reads_for(session)` increments by `1` and a single
  `SnapshotDelivered` output carries a copy of the sealed immutable payload.
- `Input::CompleteRead { session }`: decrements `session`'s pending-read count
  by `1` (removing the entry from the internal map when it reaches `0` so state
  equality stays exact) and emits `Accepted([])`, or denies with
  `NoPendingRead` if `session` has no pending reads.
- `Input::ProviderExit { session }`: drops only `session`'s pending reads
  (leaving peer sessions untouched). If `session` is the live owner of the
  current snapshot, detaches ownership (`provider = None`) while keeping the
  sealed snapshot readable for other focused sessions, and emits a negative
  `QuotaDelta` if the sealed payload is non-empty.
- `Input::ProviderRevoke { session }`: succeeds only when a snapshot exists and
  `snapshot.provider == Some(session)`, clearing the snapshot, refunding any
  non-empty payload via `QuotaDelta`, and emitting `Cleared(ProviderRevoked)`.
  Every non-owner call—whether the clipboard is empty, detached after provider
  exit, or owned by another session—receives `Denied(NotProvider)` so unfocused
  callers cannot probe clipboard occupancy via revocation.
- `Input::RestrictedModeChanged { entered }`: when `entered == is_restricted()`,
  returns `Accepted([])` as an idempotent no-op with state unchanged. On either
  edge (`false -> true` or `true -> false`), flips `is_restricted()`, clears
  the snapshot and all pending reads, refunds any live non-empty provider's
  quota, preserves `version`, and emits `Cleared(RestrictedModeEntered)` or
  `Cleared(RestrictedModeExited)`. Restricted mode is a boundary clear rather
  than a copy/paste block: focused sessions inside the new domain may copy and
  paste immediately after the transition.

| `DenyReason` | Input(s) | When |
| --- | --- | --- |
| `NotFocused` | `SetSnapshot`, `ReadSnapshot` | `focused_session != Some(session)` |
| `StaleInputSerial` | `SetSnapshot`, `ReadSnapshot` | `input_serial < min_fresh_serial` |
| `PayloadTooLarge` | `SetSnapshot` | `payload.len() > limits.max_payload_bytes` |
| `EmptyTypes` | `SetSnapshot` | `types.is_empty()` |
| `TooManyTypes` | `SetSnapshot` | `types.len() > limits.max_types` |
| `TypeTagTooLong` | `SetSnapshot`, `ReadSnapshot` | Tag UTF-8 byte length exceeds `limits.max_type_len` |
| `InvalidTypeTag` | `SetSnapshot`, `ReadSnapshot` | Tag is empty or contains whitespace, control (`< 0x21`, `0x7F`) or non-ASCII bytes |
| `DuplicateTypeTag` | `SetSnapshot` | Two tags in `types` are byte-identical |
| `QuotaExceeded` | `SetSnapshot` | `payload.len() > limits.provider_quota_bytes` |
| `VersionExhausted` | `SetSnapshot` | `version` already reached `u64::MAX` |
| `PendingReadsExceeded` | `ReadSnapshot` | `pending_reads() >= limits.max_pending_reads` |
| `Empty` | `ReadSnapshot` | No snapshot is currently stored |
| `VersionMismatch` | `ReadSnapshot` | `expected_version` is `Some(v)` with `v != snapshot.version` |
| `TypeNotOffered` | `ReadSnapshot` | Valid `wanted_type` is not in `snapshot.types` |
| `NotProvider` | `ProviderRevoke` | Caller is not the live owner (empty, detached, or owned by another session) |
| `NoPendingRead` | `CompleteRead` | `pending_reads_for(session) == 0` |

## Construction and resource bounds

`Clipboard::new(epoch, limits)` rejects `Epoch::new(0)` with
`ConfigError::ZeroEpoch`, any zero field in `Limits` with
`ConfigError::ZeroLimit`, and any bound exceeding the protocol ceilings with
`PayloadLimitExceedsCeiling`, `TypeCountExceedsCeiling`,
`TypeLenExceedsCeiling` or `QuotaExceedsCeiling`.

| Constant | Value | Meaning |
| --- | --- | --- |
| `MAX_CLIPBOARD_BYTES` | `4_096` | Hard payload ceiling (`4 KiB`, fits inline within an `8 KiB` session frame) |
| `MAX_CLIPBOARD_TYPES` | `8` | Hard ceiling on distinct offered type tags per snapshot |
| `MAX_CLIPBOARD_TYPE_LEN` | `64` | Hard UTF-8 byte-length ceiling per type tag |
| `DEFAULT_MAX_PENDING_READS` | `16` | Default global concurrent pending-read cap (`16 * 4 KiB = 64 KiB` worst-case outer delivery buffer) |
| `DEFAULT_PROVIDER_QUOTA_BYTES` | `4_096` | Default per-provider clipboard byte quota (narrowable below `max_payload_bytes`) |

`Limits::max_pending_reads` must be non-zero; because outer-layer concurrent
delivery memory scales as `max_pending_reads * max_payload_bytes`, production
servers should keep it bounded near `DEFAULT_MAX_PENDING_READS`.

`TypeTag::parse` validates tags against `MAX_CLIPBOARD_TYPE_LEN`, checking UTF-8
byte length before scanning bytes so oversized untrusted inputs fail in
constant time. Comparison and duplicate detection are byte-exact and
case-sensitive; outer layers or clients requiring case-insensitive media types
should canonicalize tags to lower case before calling `Clipboard::step`.

## The bounded exhaustive test

The integration test target `exhaustive` under `display/clipboard/tests/exhaustive/`
performs a breadth-first exploration of every reachable state up to five steps
from two roots over a narrowed scope and verifies six properties plus a
companion reference model (`tests/exhaustive/model.rs`) on every transition.

| Constant | Value | Meaning |
| --- | --- | --- |
| `CLIENTS` | `2` | Client sessions `s0` (`SessionKey(0)`) and `s1` (`SessionKey(1)`) |
| `TYPES` | `2` | Media type tags `t0` (`text/plain`) and `t1` (`application/x-kosmo-math`) |
| `STEPS` | `5` | Maximum BFS depth (input sequence length) |
| `ACTION_COUNT` | `23` | Ordered actions executed from every non-frontier state |
| `LIMITS` | `4 B` payload, `3 B` provider quota, `2` types, `32 B` tag len, `2` pending reads | Separates `QuotaExceeded` (`4 B`) from `PayloadTooLarge` (`5 B`), bounds `TooManyTypes` (`3`) and `PendingReadsExceeded` (`> 2`) |
| `ROOTS` | `A`: epoch `1`, version `0`; `B`: epoch `2`, version `u64::MAX - 1` | Normal start (`A`) and version-saturation boundary (`B`) |
| `STATES`, `ALL_STATES` | `273` and `98`; `371` | Distinct reachable states (including roots) |
| `TRANSITIONS`, `ALL_TRANSITIONS` | `3,841` and `1,955`; `5,796` | Transitions walked across both roots (`167` and `85` expanded states × `23`) |
| `EQUIVALENT_SEQUENCES` | `12,872,686` | Equivalent five-step action sequences covered (`2 * 23^5`) |

The twenty-three actions in fixed canonical order:

1. `SetSnapshot` (9): `set:s0:t0:2`, `set:s0:t0+t1:3`, `set:s1:t1:1`,
   `set:s1:t0:0`, `set:s0:unfocused`, `set:s0:stale`, `set:s0:over-quota`,
   `set:s0:over-bytes`, `set:s0:over-types`;
2. `ReadSnapshot` (6): `read:s0:t0:cur`, `read:s1:t0:any`, `read:s1:t1:any`,
   `read:s0:t0:old`, `read:s0:unfocused`, `read:s1:stale`;
3. `CompleteRead` (2): `complete:s0`, `complete:s1`;
4. `ProviderExit` (2): `exit:s0`, `exit:s1`;
5. `ProviderRevoke` (2): `revoke:s0`, `revoke:s1`;
6. `RestrictedModeChanged` (2): `restricted:enter`, `restricted:exit`.

Every transition verifies five specification-level properties (`P1`–`P5`)
directly on `Clipboard` and cross-checks outcomes, observed states and BFS
state deduplication (`P6`) against the companion model in
`tests/exhaustive/model.rs` (which represents pending counts as fixed-size
arrays, offered types as boolean masks, and per-session quota via an
independently maintained path-integral `QuotaDelta` ledger):

- **P1 (Focus, serial and denial immutability):** fixed `epoch` and `limits`
  never change; denied inputs leave `after == before`; unfocused or stale
  requests always yield `NotFocused` or `StaleInputSerial`; accepted set/read
  steps always held focus and fresh serial.
- **P2 (Eager immutability, exit survival and owner-only revoke):** accepted
  reads preserve snapshot metadata and deliver matching version and length;
  `ProviderExit` drops only the exiting session's pending reads, preserves peer
  reads, detaches ownership only for the live owner and never destroys a sealed
  snapshot; `ProviderRevoke` succeeds only for the live owner and returns
  `NotProvider` otherwise.
- **P3 (Bounds and quota conservation):** `pending_reads() <= MAX_PENDING`,
  no zero-count entry remains in `pending_read_sessions()`, stored payloads
  and type lists obey bounds, every `QuotaDelta` is non-zero with refunds
  strictly before charges, and `provider_quota_used` / `total_quota_used`
  conserve the signed `QuotaDelta` sum on every step.
- **P4 (Bidirectional restricted-mode clearing):** same-state repeats are
  idempotent no-ops; transitions flip `is_restricted()`, clear snapshot and all
  pending reads, zero total quota, preserve `version`, and end with
  `Cleared(RestrictedModeEntered | RestrictedModeExited)`.
- **P5 (Monotonic non-wrapping versions and declared-type negotiation):**
  `version` grows by exactly `+1` on accepted `SetSnapshot`, stops at
  `u64::MAX` (denying further `SetSnapshot` with `VersionExhausted`), never
  decreases, matches `snapshot_meta().version`, and delivered reads match
  `wanted_type`, offered types and `expected_version`.
- **P6 (Reference model equivalence and state bijection):** step `Outcome`,
  emitted `Output`s, projected `Observed` state and BFS state deduplication
  agree 1-to-1 with `tests/exhaustive/model.rs`.

| Root | States (including root) | Transitions | Violations |
| --- | ---: | ---: | ---: |
| `A` | `273` | `3,841` | `0` |
| `B` | `98` | `1,955` | `0` |
| Both | `371` | `5,796` | `0` |

### The frozen vectors

One frozen TSV vector file lives under `display/clipboard/tests/vectors/`:

| File | Roots | States | Transitions | Lines | Bytes | SHA-256 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `exhaustive.tsv` | `A` (`epoch=1, version=0`), `B` (`epoch=2, version=u64::MAX-1`) | `371` | `5,796` | `5,797` | `447,094` | `f5d3dcd0eb3680a6aa16e7ef05480597ed2b229d36ba68c666a11139b938f773` |

The file is UTF-8 ASCII with LF line ends and no comments: one header line
followed by `5,796` transition rows, seven tab-separated columns (`id`, `root`,
`from`, `input`, `outputs`, `to`, `observed`), in ABNF (RFC 5234 with RFC 7405
case-sensitive `%s"..."` literals; `TAB = %x09`, `LF = %x0A`). The 23-action
scope exercises 12 of the 16 `DenyReason` variants; type-tag validation
(`EmptyTypes`, `TypeTagTooLong`, `InvalidTypeTag`, `DuplicateTypeTag`) and
preservation of arbitrary offered-tag order are covered by the integration
tests listed in requirements 5 and 13 below.

```text
file       = header LF *(row LF)
header     = %s"id" TAB %s"root" TAB %s"from" TAB %s"input" TAB %s"outputs" TAB %s"to" TAB %s"observed"
row        = id TAB root TAB from TAB input TAB outputs TAB to TAB observed
id         = %x31-39 *DIGIT
root       = %s"A" / %s"B"
from       = number
to         = number
number     = %s"0" / %x31-39 *DIGIT
TAB        = %x09
LHEX       = DIGIT / %x61-66

input      = %s"set:s0:t0:2" / %s"set:s0:t0+t1:3" / %s"set:s1:t1:1" / %s"set:s1:t0:0"
           / %s"set:s0:unfocused" / %s"set:s0:stale" / %s"set:s0:over-quota"
           / %s"set:s0:over-bytes" / %s"set:s0:over-types"
           / %s"read:s0:t0:cur" / %s"read:s1:t0:any" / %s"read:s1:t1:any"
           / %s"read:s0:t0:old" / %s"read:s0:unfocused" / %s"read:s1:stale"
           / %s"complete:" session / %s"exit:" session / %s"revoke:" session
           / %s"restricted:enter" / %s"restricted:exit"

outputs    = %s"-"
           / %s"denied:" (session / %s"none") %s":" deny-reason
           / event *(%s";" event)
event      = %s"stored:" number %s":" number
           / %s"delivered:" session %s":" type-tok %s":" number %s":" payload-hex
           / %s"quota:" session %s":" (%s"+" / %s"-") %x31-39 *DIGIT
           / %s"cleared:" (%s"provider-revoked" / %s"restricted-entered" / %s"restricted-exited")
payload-hex = %s"-" / 1*(2LHEX)

observed   = number %s"/" (%s"n" / %s"r") %s"/" snap %s"/" number %s"." number %s"/" number %s"." number
snap       = %s"none" / (session / %s"none") %s"." types-tok %s"." number
types-tok  = type-tok *(%s"+" type-tok)

session    = %s"s0" / %s"s1"
type-tok   = %s"t0" / %s"t1"
deny-reason = %s"not-focused" / %s"stale-input-serial" / %s"payload-too-large"
            / %s"empty-types" / %s"too-many-types" / %s"type-tag-too-long"
            / %s"invalid-type-tag" / %s"duplicate-type-tag" / %s"quota-exceeded"
            / %s"version-exhausted" / %s"pending-reads-exceeded" / %s"empty"
            / %s"version-mismatch" / %s"type-not-offered" / %s"not-provider"
            / %s"no-pending-read"
```

### Replay semantics

An external verifier can replay `exhaustive.tsv` directly from this document
without inspecting the Rust test harness:

- **Roots and bounds:** Both roots construct an empty core with
  `max_payload_bytes = 4`, `max_types = 2`, `max_type_len = 32`,
  `max_pending_reads = 2`, and `provider_quota_bytes = 3`. Root `A` starts at
  `epoch = 1`, `version = 0`; root `B` starts at `epoch = 2`,
  `version = 18446744073709551614` (`u64::MAX - 1`). Session tokens `s0` and
  `s1` map to `SessionKey(0)` and `SessionKey(1)`; media type tokens `t0` and
  `t1` map to `"text/plain"` and `"application/x-kosmo-math"`, and the extra
  tag used solely by `set:s0:over-types` is `"text/csv"`.
- **State numbering and row order:** State IDs (`from` and `to`) are scoped
  independently per root, with `0` denoting the root state. Rows for root `A`
  precede root `B`, ordered strictly by ascending `(from, action_index)` across
  all states discovered at BFS depth `< 5`. Whenever a transition reaches a
  previously unseen state, it receives the next unused integer ID in order of
  first appearance as `to`.
- **Concrete token-to-`Input` mapping:** Fresh serials pass
  `input_serial = 10, min_fresh_serial = 10`; stale serials pass
  `input_serial = 9, min_fresh_serial = 10`. For `ReadSnapshot`, `cur` sets
  `expected_version = Some(core.version())`, `any` sets `None`, and `old` sets
  `Some(1)` when `core.version() == 0` or `Some(core.version() - 1)` otherwise.

| Token | Input | `session` | `focused_session` | `serial / min` | `types` / `wanted_type` | `payload` (bytes / hex) | `expected_version` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `set:s0:t0:2` | `SetSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `[t0]` | `b"aa"` (`6161`) | — |
| `set:s0:t0+t1:3` | `SetSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `[t0, t1]` | `b"aaa"` (`616161`) | — |
| `set:s1:t1:1` | `SetSnapshot` | `s1` | `Some(s1)` | `10 / 10` | `[t1]` | `b"b"` (`62`) | — |
| `set:s1:t0:0` | `SetSnapshot` | `s1` | `Some(s1)` | `10 / 10` | `[t0]` | `b""` (`-`) | — |
| `set:s0:unfocused` | `SetSnapshot` | `s0` | `Some(s1)` | `10 / 10` | `[t0]` | `b"aa"` (`6161`) | — |
| `set:s0:stale` | `SetSnapshot` | `s0` | `Some(s0)` | `9 / 10` | `[t0]` | `b"aa"` (`6161`) | — |
| `set:s0:over-quota` | `SetSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `[t0]` | `b"aaaa"` (`61616161`) | — |
| `set:s0:over-bytes` | `SetSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `[t0]` | `b"aaaaa"` (`6161616161`) | — |
| `set:s0:over-types` | `SetSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `[t0, t1, "text/csv"]` | `b"a"` (`61`) | — |
| `read:s0:t0:cur` | `ReadSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `t0` | — | `Some(core.version())` |
| `read:s1:t0:any` | `ReadSnapshot` | `s1` | `Some(s1)` | `10 / 10` | `t0` | — | `None` |
| `read:s1:t1:any` | `ReadSnapshot` | `s1` | `Some(s1)` | `10 / 10` | `t1` | — | `None` |
| `read:s0:t0:old` | `ReadSnapshot` | `s0` | `Some(s0)` | `10 / 10` | `t0` | — | `Some(old(core.version()))` |
| `read:s0:unfocused` | `ReadSnapshot` | `s0` | `None` | `10 / 10` | `t0` | — | `None` |
| `read:s1:stale` | `ReadSnapshot` | `s1` | `Some(s1)` | `9 / 10` | `t0` | — | `None` |
| `complete:s0` | `CompleteRead` | `s0` | — | — | — | — | — |
| `complete:s1` | `CompleteRead` | `s1` | — | — | — | — | — |
| `exit:s0` | `ProviderExit` | `s0` | — | — | — | — | — |
| `exit:s1` | `ProviderExit` | `s1` | — | — | — | — | — |
| `revoke:s0` | `ProviderRevoke` | `s0` | — | — | — | — | — |
| `revoke:s1` | `ProviderRevoke` | `s1` | — | — | — | — | — |
| `restricted:enter` | `RestrictedModeChanged` | — (`entered = true`) | — | — | — | — | — |
| `restricted:exit` | `RestrictedModeChanged` | — (`entered = false`) | — | — | — | — | — |

- **`outputs` and `observed` field meanings:**
  - `outputs`: `-` denotes `Accepted([])`; `denied:<session|none>:<deny-reason>`
    denotes `Outcome::Denied`; semicolon-separated events encode
    `stored:<version>:<charged_bytes>`,
    `delivered:<session>:<type>:<version>:<payload-hex>` (`-` for empty
    payloads, lowercase hex otherwise),
    `quota:<session>:<+N|-N>`, and `cleared:<reason>`.
  - `observed`: `<core_version>/<mode>/<snap>/<q0>.<q1>/<p0>.<p1>`, where
    `mode` is `n` (unrestricted) or `r` (restricted); `snap` is `none` or
    `<owner|none>.<offered_types>.<byte_len>` (`snapshot.version` always equals
    `core_version`, and sealed payload bytes are verified via `delivered`);
    `q0.q1` are `provider_quota_used(s0)` and `provider_quota_used(s1)` (zero
    once a provider detaches); and `p0.p1` are `pending_reads_for(s0)` and
    `pending_reads_for(s1)`.

Sample rows (initial store and unfocused denial from root `A`):

```text
1	A	0	set:s0:t0:2	quota:s0:+2;stored:1:2	1	1/n/s0.t0.2/2.0/0.0
5	A	0	set:s0:unfocused	denied:s0:not-focused	0	0/n/none/0.0/0.0
```

Regenerate the vector file from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-clipboard --test exhaustive -- --ignored write_vectors
```

Every normal `cargo test` run recomputes the exploration in memory, compares
the result byte-for-byte against `display/clipboard/tests/vectors/exhaustive.tsv`,
validates every line against the documented ABNF grammar, and replays every row
through `Clipboard::step` using the scope's input mapping while checking target
state equality. `.gitattributes` marks `display/clipboard/tests/vectors/*.tsv`
with `-text -merge`.

## Limits

- `kosmo-clipboard` is not yet wired into `kosmo-server` or `kosmo-client`:
  wire framing for the clipboard protocol object, outer-server dispatch,
  delivery timeouts/generation tracking, and client-side clipboard helpers are
  planned outside this crate.
- Live policy-service restricted-mode notifications and executable formal
  replay of `exhaustive.tsv` are planned for later releases.
- Drag-and-drop mediation is outside this crate and remains planned.

## Requirements

Integration tests live under `display/clipboard/tests/`: `construction.rs`,
`mediation.rs`, `bounds.rs`, and `exhaustive/main.rs`.

1. **Construction and limit validation:** `Clipboard::new` builds an empty core
   with a non-zero `Epoch` and valid `Limits` (default or narrowed), rejecting
   zero epochs, zero limits and over-ceiling bounds with `ConfigError` and zero
   panics. Tests: `tests/construction.rs`:
   `default_and_narrowed_limits_construct_empty_core`,
   `constructor_rejects_zero_epoch`,
   `constructor_rejects_zero_bounds_for_every_limit_field`,
   `constructor_rejects_limits_exceeding_protocol_ceilings`.
2. **Eager immutable snapshot sealing:** `SetSnapshot` seals the bounded typed
   payload immediately into an immutable snapshot without provider callbacks;
   mutating caller buffers after copy or issuing denied sets never alters the
   sealed snapshot. Tests: `tests/mediation.rs`:
   `eager_snapshot_seals_immutably_and_denied_set_preserves_existing`,
   `debug_formatting_redacts_payload_bytes_in_core_input_and_output`.
3. **Focus gating:** only the currently focused session may `SetSnapshot` or
   `ReadSnapshot`; background sessions and `focused_session == None` receive
   `Denied(NotFocused)` before state or capacity checks, with state unchanged.
   Tests: `tests/mediation.rs`:
   `focus_gating_allows_focused_and_rejects_unfocused_or_no_focus`,
   `security_gates_precede_state_and_type_checks`.
4. **Fresh input-serial gating:** `SetSnapshot` and `ReadSnapshot` require
   `input_serial >= min_fresh_serial`; exact equality and newer serials succeed
   while stale serials receive `Denied(StaleInputSerial)` with state unchanged.
   Tests: `tests/mediation.rs`:
   `fresh_input_serial_gating_enforces_exact_boundary`,
   `security_gates_precede_state_and_type_checks`.
5. **Type-tag validation and negotiation:** `SetSnapshot` enforces non-empty,
   unique, bounded, printable non-whitespace ASCII tags (checking UTF-8 byte
   length first); `ReadSnapshot` performs byte-exact case-sensitive matching.
   Tests: `tests/construction.rs`:
   `type_tag_parse_accepts_valid_ascii_and_rejects_invalid_or_overlong`;
   `tests/mediation.rs`:
   `type_validation_and_negotiation_positive_and_negative`.
6. **Monotonic non-wrapping versions and `expected_version`:** every accepted
   `SetSnapshot` increments `SnapshotVersion` by `1` without decreasing on
   clear/revoke or wrapping past `u64::MAX` (`VersionExhausted`);
   `ReadSnapshot` honors optional `expected_version` (`VersionMismatch`).
   Tests: `tests/mediation.rs`:
   `version_increments_monotonically_checks_expected_and_saturates_at_u64_max`.
7. **Empty clipboard reads:** reading when no snapshot is stored (initially,
   after revoke, or after restricted-mode clear) returns `Denied(Empty)` with
   state unchanged until populated. Tests: `tests/mediation.rs`:
   `empty_clipboard_read_denied_until_populated`.
8. **Atomic overwrite and quota transfer:** overwrites validate completely
   before mutating state, refund any live previous provider strictly before
   charging the new provider, support net full-quota same-session overwrite,
   and omit zero-byte `QuotaDelta` outputs. Tests: `tests/mediation.rs`:
   `overwrite_transfers_quota_atomically_and_handles_zero_byte_payloads`.
9. **Provider exit survival:** `ProviderExit` refunds the exiting provider's
   quota, drops only its pending reads, detaches snapshot ownership
   (`provider = None`), and keeps the sealed snapshot readable for focused
   sessions while preventing subsequent revocation or double refunds. Tests:
   `tests/mediation.rs`:
   `provider_exit_preserves_sealed_snapshot_refunds_quota_and_isolates_peers`.
10. **Live-owner revocation:** only the current live provider may clear the
    snapshot via `ProviderRevoke` (`Cleared(ProviderRevoked)` plus quota
    refund); empty, detached, and non-owner calls all return
    `Denied(NotProvider)` with state unchanged. Tests: `tests/mediation.rs`:
    `provider_revoke_clears_only_for_live_owner`.
11. **Bidirectional restricted-mode clearing:** `RestrictedModeChanged` clears
    the snapshot and all pending reads and refunds any live provider on both
    entry (`false -> true`) and exit (`true -> false`), while ignoring repeated
    same-state notifications as idempotent no-ops. Tests: `tests/mediation.rs`:
    `restricted_mode_clears_both_entry_and_exit_and_ignores_idempotent_repeats`.
12. **Pending-read tracking and completion:** accepted reads increment
    per-session and global pending-read counts up to `max_pending_reads`;
    `CompleteRead` frees one slot, prunes zero entries for exact `Eq`, and
    denies with `NoPendingRead` when none are pending. Tests:
    `tests/mediation.rs`:
    `pending_read_lifecycle_isolates_sessions_and_restores_exact_state`,
    `stale_complete_read_after_restricted_clear_decrements_post_clear_slot`;
    `tests/bounds.rs`: `rb04_pending_reads_at_and_over_limit`.
13. **Resource bounds and provider quota:** payload bytes (`4_096`/`4_097`),
    type count (`8`/`9`), type-tag length (`64`/`65`), pending reads
    (`16`/`17`), narrowed bounds, and `provider_quota_bytes` accounting and
    refunds across overwrite, revoke, exit and restricted-mode transitions.
    Tests: `tests/bounds.rs`: `rb01_payload_bytes_at_and_over_limit`,
    `rb02_type_count_at_and_over_limit`, `rb03_type_len_at_and_over_limit`,
    `rb04_pending_reads_at_and_over_limit`,
    `rb05_provider_quota_accounting_and_refunds`,
    `narrowed_limits_enforced_independently_of_protocol_ceilings`.
14. **Total determinism and bounded exhaustive equivalence:** identical sequences
    yield identical outcomes, states and conserved quota ledgers with zero
    panics under extreme values, and all `5,796` transitions across `371`
    states satisfy P1–P6 and match `tests/exhaustive/model.rs` and
    `tests/vectors/exhaustive.tsv` byte-for-byte. Tests: `tests/mediation.rs`:
    `deterministic_replay_quota_conservation_and_extreme_values_never_panic`;
    `tests/exhaustive/main.rs`:
    `every_step_within_five_actions_keeps_all_properties_and_matches_model`,
    `frozen_vectors_match_exploration_byte_for_byte_and_stay_within_size_bound`,
    `frozen_vectors_replay_independently_through_core`.
