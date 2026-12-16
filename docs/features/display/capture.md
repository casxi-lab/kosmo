# Screenshot authorization

The library `kosmo-capture` in the `display/` workspace implements the
screenshot and screen-capture authorization state machine of kosmo's display
server, one of the tier A pure cores of its trusted base. It enforces zero
grantable roles in release builds, time-bounded role grants and scope checks
driven strictly by injected monotonic time (`MonoTime`), sorted masking lists
for uncapturable surfaces, exact active-capture indicator coupling, session
teardown cleanup, and strictly monotonic capture identifiers.

The pure core reads no clocks and touches no pixel buffers. In `kosmo-server`,
the test-build-only outer capture harness (`--features test-capture`, documented
in [trusted presentation](trusted-presentation.md#test-build-capture-harness-test-capture))
drives `CaptureAuth::step`, substitutes uniform `[0x30, 0x38, 0x44, 0xFF]`
pixels for every surface in `mask_surfaces`, and synchronizes level-triggered
`CaptureActiveChanged` state into `kosmo-indicator`. Under ordinary and release
builds, no capture role can be granted, no capture entrypoints are compiled,
and capture stays disabled.

The crate is pure core: `#![no_std]` with `alloc`, `#![forbid(unsafe_code)]`,
no build script, no interior mutability, and zero external dependencies. It
depends solely on `kosmo-types` (for `MonoTime`) and on no other pure core. It
reads no ambient clock, takes no random numbers, uses no floating point and
only ordered collections (`BTreeMap`, `BTreeSet`), and never panics. The design
rules it obeys are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[pure-core rules](../../architecture.md#pure-core-rules), and
[GUI security model](../../security.md#screenshot-authorization-kosmo-capture)
sections of the repository documentation.

## Using it

`CaptureAuth::for_release` builds a release-profile core (`BuildProfile::Release`)
whose `grantable_roles()` is unconditionally `0`. `CaptureAuth::new(BuildProfile::Test, limits)`
builds a test-profile core bounded by `Limits`. `CaptureAuth::step` is the sole
mutating entry point, returning `Outcome::Accepted(Vec<Output>)` or
`Outcome::Rejected(Rejection)` with state strictly unchanged.

This is the crate documentation example of `kosmo-capture`, run by
`cargo test`:

```rust
use kosmo_capture::{
    BuildProfile, CaptureAuth, CaptureId, CaptureScope, CaptureTarget, Input, Limits, Outcome,
    Output, SessionKey, SurfaceKey,
};
use kosmo_types::MonoTime;

let mut auth = CaptureAuth::new(BuildProfile::Test, Limits::DEFAULT).unwrap();
let session = SessionKey::new(1);
let secret = SurfaceKey::new(9);
let t0 = MonoTime::from_nanos(10);
let exp = MonoTime::from_nanos(20);

let _ = auth.step(Input::SetUncapturable { surface: secret, uncapturable: true });
let _ = auth.step(Input::GrantRole {
    session,
    scope: CaptureScope::AllOutputs,
    expires_at: exp,
    now: t0,
});
assert_eq!(
    auth.step(Input::StartCapture {
        session,
        target: CaptureTarget::AllOutputs,
        now: t0,
    }),
    Outcome::Accepted(vec![
        Output::CaptureAllowed {
            capture_id: CaptureId::FIRST,
            mask_surfaces: vec![secret],
        },
        Output::IndicatorCaptureActive(true),
    ])
);
assert!(auth.capture_active());
```

Run the crate's tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-capture
```

## Authorization rules and limits

| Constant | Value | Meaning |
| --- | --- | --- |
| `RELEASE_GRANTABLE_ROLES` | `0` | Grantable capture roles under `BuildProfile::Release` (always zero) |
| `DEFAULT_MAX_GRANTS` | `4` | Default maximum concurrent session grants in test builds |
| `DEFAULT_MAX_ACTIVE_CAPTURES` | `4` | Default maximum concurrent active captures in test builds |
| `DEFAULT_MAX_UNCAPTURABLE_SURFACES` | `64` | Default maximum tracked uncapturable surfaces |

Key state-machine rules:

- **Zero capture in release builds:** under `BuildProfile::Release`,
  `grantable_roles()` always returns `0`, every `GrantRole` and `StartCapture`
  returns `Outcome::Accepted(vec![Output::CaptureDenied { session, reason: DenyReason::ReleaseBuildDisabled }])`
  without mutating state, and `capture_active()` stays `false`.
- **Role, scope, and fail-closed expiry:** `GrantRole` requires
  `expires_at > now` and `now >= last_time`. Replacing an existing session's
  grant immediately stops any of that session's active captures no longer
  covered by the new `CaptureScope` (`StopReason::RoleRevoked`) and clamps
  surviving active captures' `expires_at` when shortened, without extending
  already-running captures when lengthened and without affecting peer sessions.
  `StartCapture` requires an active grant whose scope covers the target
  (`CaptureScope::covers`) and satisfies `now < expires_at` (`now == expires_at`
  is denied fail-closed with `DenyReason::GrantExpired`).
- **Monotonic time and expiry sweeps:** all timestamps enter via injected
  `MonoTime`. `last_time` advances only on accepted time-bearing steps
  (`GrantRole` / `StartCapture` denials mutate zero state). Every accepted
  `Tick`, `GrantRole`, or `StartCapture` expires active captures and grants
  with `expires_at <= now` in ascending `CaptureId` order (`StopReason::Expired`).
- **Uncapturable surface masking:** `SetUncapturable` tracks surfaces in a
  bounded `BTreeSet<SurfaceKey>`. Every `Output::CaptureAllowed` carries the
  full sorted `mask_surfaces` vector, and modifying the set while captures are
  active emits `Output::MaskUpdated`.
- **Active-capture indicator equivalence:** `capture_active()` equals
  `!active_captures().is_empty()`. `Output::IndicatorCaptureActive(true)` is
  emitted solely on the `0 -> 1` active transition and
  `Output::IndicatorCaptureActive(false)` solely on the `1 -> 0` transition
  (with zero flicker when one capture expires and another starts in the same
  step).
- **Monotonic capture identifiers:** `CaptureId` starts at `1`
  (`CaptureId::FIRST`), increments strictly by `1` on each `CaptureAllowed`, is
  never reused after stop/expiry/close, and denies further starts with
  `DenyReason::CaptureIdExhausted` once the sentinel `CaptureId::MAX`
  (`u64::MAX`) is reached.

## Inputs, outputs, denials, and rejections

| Input | Effect when accepted | Primary denials / rejections |
| --- | --- | --- |
| `GrantRole { session, scope, expires_at, now }` | Grants or replaces role, expires stale entries, narrows/clamps session captures | `CaptureDenied`: `ReleaseBuildDisabled`, `TimeRegressed`, `InvalidExpiry`, `GrantsFull` |
| `RevokeRole { session }` | Removes grant, stops session captures (`RoleRevoked`), updates indicator on `1 -> 0` | None |
| `StartCapture { session, target, now }` | Expires stale entries, allocates monotonic `CaptureId`, emits `CaptureAllowed` (+ `IndicatorCaptureActive(true)` on `0 -> 1`) | `CaptureDenied`: `ReleaseBuildDisabled`, `TimeRegressed`, `NoRole`, `GrantExpired`, `ScopeMismatch`, `ActiveCapturesFull`, `CaptureIdExhausted` |
| `StopCapture { capture_id }` | Removes active capture (`ExplicitStop`), updates indicator on `1 -> 0` | `Rejected(UnknownCapture)` |
| `Tick { now }` | Advances `last_time`, expires captures and grants (`expires_at <= now`), updates indicator on `1 -> 0` | `Rejected(TimeRegressed)` |
| `SetUncapturable { surface, uncapturable }` | Adds/removes surface from mask set; emits `MaskUpdated` iff set changed while active | `Rejected(UncapturableFull)` |
| `SessionClosed { session }` | Removes grant and stops all session captures (`SessionClosed`), updates indicator on `1 -> 0` | None |

Every `Outcome::Rejected(_)` and every `Outcome::Accepted([Output::CaptureDenied { .. }])`
leaves `CaptureAuth` equal to a clone taken before the call.

## Outer-server security contracts

Because `kosmo-capture` is a pure state machine without access to surfaces,
pixels, or ambient clocks, the outer display-server integration layer must
uphold the following contracts:

- **Trusted provenance for grants and uncapturable marks:** `GrantRole`,
  `RevokeRole`, and `SetUncapturable` (in particular `uncapturable: false`)
  must originate solely from trusted server policy or the test-build outer
  harness. The outer server must never relay an untrusted client request that
  grants or revokes another session's role or unmarks another session's
  surface, because the pure core cannot distinguish request origin.
- **Pre-readback masking and indicator ordering:** `SetUncapturable(true)` must
  take effect before a sensitive surface's pixels are first composited into any
  frame eligible for capture readback, and every `Output::MaskUpdated` must be
  applied before the next readback. `IndicatorCaptureActive(true)` must reach
  `kosmo-indicator` and be presented no later than the first frame read back;
  to avoid dropped or reordered edge signals, the outer server should
  synchronize level-triggered state via
  `kosmo_indicator::Input::CaptureActiveChanged(auth.capture_active())` after
  every capture step.
- **Fail-closed handling of `Rejection::UncapturableFull`:** if marking a
  surface uncapturable fails because `Limits::uncapturable_surfaces` is full,
  leaving capture running would fail open and risk disclosing that surface's
  real pixels. The outer server must clear uncapturable marks whenever surfaces
  are destroyed or sessions close, and must fail closed on
  `Rejection::UncapturableFull` (for example by stopping or denying capture, or
  applying uniform substitute masking directly).
- **Mandatory `Tick { now }` before frame readback:** non-time-bearing queries
  and inputs (`capture_active`, `active_captures`, `StopCapture`, `RevokeRole`,
  `SessionClosed`, `SetUncapturable`) do not read a clock, so an expired
  capture remains listed until a time-bearing step arrives (and calling
  `StopCapture` on a past-expiry capture before `Tick` stops it with
  `StopReason::ExplicitStop` rather than `StopReason::Expired`). The outer
  server must submit `Input::Tick { now }` with the current monotonic clock
  before reading back pixels for any active capture so expired captures
  terminate before pixel readback.
- **Session ownership verification on `StopCapture`:** `Input::StopCapture`
  carries only `capture_id`, and capture identifiers are sequential. The outer
  server must check that the requesting session owns `capture_id` (via
  `active_capture(capture_id)`) before forwarding a client-initiated stop
  request.
- **Dual `TimeRegressed` channels and monotonic clock feeding:** `GrantRole`
  and `StartCapture` report regressed timestamps through
  `Output::CaptureDenied { reason: DenyReason::TimeRegressed }` (leaving
  `last_time` unchanged), whereas `Tick` reports them through
  `Outcome::Rejected(Rejection::TimeRegressed)`. Because denied steps do not
  advance `last_time`, the outer server must feed a strictly non-decreasing
  monotonic clock and handle both channels.
- **Production constructors:** `CaptureAuth::with_initial_capture_id` is
  hidden from public documentation (`#[doc(hidden)]`) and reserved exclusively
  for deterministic `CaptureId::MAX` exhaustion tests; production server code
  must construct instances only via `CaptureAuth::for_release` or
  `CaptureAuth::new`.

## The bounded exhaustive test

The test target `exhaustive` in `display/capture/tests/exhaustive/` walks three
roots breadth first into a single frozen TSV file over two sessions (`s0`,
`s1`), two surfaces (`u0`, `u1`), `Limits { grants: 2, active_captures: 2, uncapturable_surfaces: 2 }`,
and 17 fixed actions against an independent reference model
(`tests/exhaustive/model.rs`) and six invariants (`P1`–`P6`) with zero
violations:

| Root | Profile and setup | `STEPS` | States | Transitions |
| --- | --- | ---: | ---: | ---: |
| `R` | `BuildProfile::Release`, empty | `3` | `8` | `136` |
| `T` | `BuildProfile::Test`, empty | `4` | `56` | `544` |
| `C` | `BuildProfile::Test`, seeded (`s0`: `AllOutputs` exp `20`, `s1`: `Surface(u0)` exp `30`, `u0` uncapturable, `now = 10`) | `4` | `97` | `1,037` |
| **Combined** | All three roots (`MAX_COMBINED_TRANSITIONS = 25,000`) | — | **`161`** | **`1,717`** |

Invariants checked on every transition:

- **P1 (Release build zero roles):** under `BuildProfile::Release`,
  `grantable_roles() == 0`, grants and active captures remain empty, indicator
  remains off, and every `GrantRole` / `StartCapture` returns
  `CaptureDenied(ReleaseBuildDisabled)` atomically.
- **P2 (Authorization, expiry, and monotonic time):** `last_time` never
  regresses; every active capture has a same-session covering grant with
  `capture.expires_at <= grant.expires_at` and `capture.expires_at > last_time`;
  no expired grant survives an accepted time-bearing step.
- **P3 (Uncapturable surface masking):** `mask_surfaces()` is strictly
  ascending and matches every `CaptureAllowed.mask_surfaces` and
  `MaskUpdated.mask_surfaces`; `MaskUpdated` fires if and only if
  `SetUncapturable` changes the set while captures are active.
- **P4 (Capture indicator equivalence):** `capture_active() == !active_captures().is_empty()`,
  and `IndicatorCaptureActive` fires exclusively on `0 -> 1` and `1 -> 0` edges.
- **P5 (Termination ordering and session cleanup):** `CaptureStopped` outputs
  in any step appear in strictly ascending `CaptureId` order; `RevokeRole` and
  `SessionClosed` remove the target session's grant and captures without
  affecting peer sessions.
- **P6 (Capacity bounds, monotonic IDs, and atomicity):** table sizes stay
  within `Limits`, `next_capture_id` advances by `1` if and only if
  `CaptureAllowed` is emitted, and every rejection or denial leaves state
  unchanged.

After `P1`–`P6`, every transition's outcome and observable state are
cross-checked element-for-element against `tests/exhaustive/model.rs`, and the
BFS state table enforces a bijection between core and model state IDs.

**Scope boundaries covered by integration tests:** the 17-action exhaustive
scope uses two sessions (`s0`, `s1`), two surfaces (`u0`, `u1`),
`Limits { grants: 2, active_captures: 2, uncapturable_surfaces: 2 }`, and
fixed grant timestamps (`@10` with expiry `20`/`30`), so it does not reach
time-advancing expiry inside accepted `GrantRole`/`StartCapture` steps
(including simultaneous expiry + start zero-flicker), re-grant scope narrowing
or expiry clamping, `GrantsFull`, `UncapturableFull`, `CaptureIdExhausted`, or
`CaptureScope::Output` / `CaptureTarget::Output`. Those branches are verified
directly by the integration tests:
`tests/grants_and_expiry.rs`
(`grant_role_validates_expiry_capacity_time_and_allows_in_place_update`,
`narrowing_or_shortening_existing_grant_enforces_on_active_captures`,
`advancing_time_on_accepted_start_expires_older_captures_cleanly`),
`tests/scope_and_masking.rs`
(`scope_matching_enforces_exact_boundaries`,
`uncapturable_surfaces_are_masked_sorted_updated_live_and_bounded`), and
`tests/bounds_and_determinism.rs`
(`capacity_bounds_and_monotonic_capture_id_exhaustion_are_enforced`).

### The frozen vectors

| File | Roots | States | Transitions | Lines | Bytes | SHA-256 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `display/capture/tests/vectors/exhaustive.tsv` | `R`, `T`, `C` | `161` | `1,717` | `1,718` | `130,354` | `a9436af42408cfe8a741156647ee2bd9cecb62d5ac02b52c1f4140e28c56bb36` |

The file is UTF-8 ASCII with LF line ends and no comments, with seven
tab-separated columns (`id`, `root`, `from`, `input`, `outputs`, `to`,
`observed`), in ABNF (RFC 5234; `TAB = %x09`, quoted strings case-sensitive as
with RFC 7405 `%s`):

```text
file       = header LF *(row LF)
header     = "id" TAB "root" TAB "from" TAB "input" TAB "outputs" TAB "to" TAB "observed"
row        = id TAB root TAB from TAB input TAB outputs TAB to TAB observed
id         = number
root       = "R" / "T" / "C"
from       = number
to         = number
number     = "0" / %x31-39 *DIGIT
TAB        = %x09

input      = "grant:s0:all:20@10" / "grant:s1:u0:30@10" / "grant:s0:bad-exp@10"
           / "revoke:s0" / "revoke:s1"
           / "start:s0:all@10" / "start:s0:all@20"
           / "start:s1:u0@10" / "start:s1:u1@10"
           / "stop:c1" / "stop:c2"
           / "tick:5" / "tick:20" / "tick:30"
           / "mask:u0:on" / "mask:u0:off"
           / "close:s0"

outputs    = "-"
           / "rejected:" rejection
           / event *(";" event)
event      = "allowed:c" number ":" mask-set
           / "denied:" session ":" deny-reason
           / "stopped:c" number ":" stop-reason
           / "ind:on" / "ind:off"
           / "mask-updated:" mask-set

observed   = profile "/" number "/" number "/" ind "/" grants "/" active "/" mask-set
profile    = "rel" / "test"
ind        = "on" / "off"
grants     = "none" / grant-obs *("+" grant-obs)
grant-obs  = session ":" target "." number
active     = "none" / cap-obs *("+" cap-obs)
cap-obs    = "c" number ":" session "." target "." number
mask-set   = "none" / surface *("+" surface)

session    = "s0" / "s1"
surface    = "u0" / "u1"
target     = "all" / surface
deny-reason = "release-build-disabled" / "no-role" / "grant-expired"
           / "scope-mismatch" / "grants-full" / "active-captures-full"
           / "invalid-expiry" / "capture-id-exhausted" / "time-regressed"
stop-reason = "explicit-stop" / "expired" / "role-revoked" / "session-closed"
rejection  = "unknown-capture" / "time-regressed" / "uncapturable-full"
```

Sample rows from `display/capture/tests/vectors/exhaustive.tsv`:

```text
1	R	0	grant:s0:all:20@10	denied:s0:release-build-disabled	0	rel/0/1/off/none/none/none
159	T	1	start:s0:all@10	allowed:c1:none;ind:on	9	test/10/2/on/s0:all.20/c1:s0.all.20/none
302	T	9	tick:20	stopped:c1:expired;ind:off	24	test/20/2/off/none/none/none
```

Regenerate the vector file from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-capture --test exhaustive -- --ignored write_vectors
```

This file is not a pixel or layout golden (`cargo xtask golden` neither writes
nor checks it). Every normal test run recomputes all three roots in memory and
compares the result byte-for-byte against the committed TSV file.
`.gitattributes` marks `display/capture/tests/vectors/*.tsv` with `-text -merge`.

## Requirements

Integration tests live under `display/capture/tests/`:

1. **Bounded construction and profile initialization:** `CaptureAuth::new` and
   `CaptureAuth::for_release` validate positive `Limits` and non-zero initial
   `CaptureId`, initialize empty tables with `capture_active() == false`, and
   report `grantable_roles() == 0` in `Release` versus `limits.grants` in
   `Test`. Tests: `tests/construction_and_profile.rs`:
   `valid_limits_initialize_release_and_test_profiles_correctly`,
   `zero_limits_or_zero_initial_capture_id_are_rejected`.
2. **Zero grantable roles in release builds:** `BuildProfile::Release` reports
   `grantable_roles() == 0` and denies every `GrantRole` and `StartCapture`
   with `ReleaseBuildDisabled`, leaving state unchanged, whereas
   `BuildProfile::Test` permits grants and captures within limits. Tests:
   `tests/construction_and_profile.rs`:
   `release_profile_has_zero_grantable_roles_and_denies_all_grants_and_captures`.
3. **Role grant scope, expiry, capacity, and replacement:** validates
   `expires_at > now`, `now >= last_time`, and `Limits::grants`, supports
   in-place updates, reclaims expired grant slots, and enforces scope narrowing
   and expiry clamping with peer-session isolation without extending live
   captures. Tests: `tests/grants_and_expiry.rs`:
   `grant_role_validates_expiry_capacity_time_and_allows_in_place_update`,
   `narrowing_or_shortening_existing_grant_enforces_on_active_captures`.
4. **No-role denial:** never-granted, revoked, and closed sessions are denied
   with `DenyReason::NoRole` without mutating state. Tests:
   `tests/grants_and_expiry.rs`:
   `capture_without_role_is_denied_without_mutating_state`.
5. **Expired grant denial and tick termination:** `StartCapture` at
   `now >= expires_at` returns `DenyReason::GrantExpired`; `Tick` at or past
   expiry stops all expired captures in ascending `CaptureId` order and prunes
   expired grants; regressed time is denied/rejected cleanly. Tests:
   `tests/grants_and_expiry.rs`:
   `expired_grant_denies_capture_and_tick_terminates_expired_captures_in_order`,
   `tick_strictly_past_expiry_terminates_multiple_captures_in_ascending_id_order`,
   `advancing_time_on_accepted_start_expires_older_captures_cleanly`.
6. **Exact scope matching:** `AllOutputs`, `Output`, and `Surface` scopes cover
   only their authorized targets; out-of-scope requests return
   `DenyReason::ScopeMismatch` with state unchanged. Tests:
   `tests/scope_and_masking.rs`:
   `scope_matching_enforces_exact_boundaries`.
7. **Uncapturable surface masking:** marked surfaces appear in sorted order in
   `CaptureAllowed::mask_surfaces`, live updates emit `Output::MaskUpdated`
   only on real changes during active captures, and exceeding
   `Limits::uncapturable_surfaces` returns `Rejection::UncapturableFull` with
   state unchanged. Tests: `tests/scope_and_masking.rs`:
   `uncapturable_surfaces_are_masked_sorted_updated_live_and_bounded`.
8. **Capture indicator equivalence:** `IndicatorCaptureActive(true)` fires on
   `0 -> 1` active captures and `IndicatorCaptureActive(false)` fires on
   `1 -> 0`, with no spurious signal on denials, idle steps, or partial stops.
   Tests: `tests/indicator_and_lifecycle.rs`:
   `indicator_tracks_active_captures_iff_across_concurrent_starts_and_stops`.
9. **Explicit stop and role revocation:** `StopCapture` terminates one capture
   (`ExplicitStop`) and rejects unknown or already-stopped IDs; `RevokeRole`
   removes the session's grant and stops all its captures in ascending
   `CaptureId` order without affecting peer sessions. Tests:
   `tests/indicator_and_lifecycle.rs`:
   `indicator_tracks_active_captures_iff_across_concurrent_starts_and_stops`,
   `revoke_role_stops_only_target_session_captures_in_ascending_id_order`.
10. **Session close cleanup:** `SessionClosed` removes the session's grant and
    stops all its active captures (`SessionClosed`) in ascending `CaptureId`
    order, turning off the indicator when empty and leaving peers untouched.
    Tests: `tests/indicator_and_lifecycle.rs`:
    `session_closed_clears_grants_and_active_captures_without_affecting_peers`.
11. **Capacity bounds and monotonic non-reused `CaptureId`:** enforces all
    three limits, never reuses IDs after stop, and returns
    `DenyReason::CaptureIdExhausted` at `CaptureId::MAX` without mutating
    state. Tests: `tests/bounds_and_determinism.rs`:
    `capacity_bounds_and_monotonic_capture_id_exhaustion_are_enforced`.
12. **Determinism and total panic-free operation:** identical injected
    `MonoTime` sequences replay identically, `MonoTime::from_nanos(u64::MAX)`
    and idle steps never panic, and all denials/rejections keep strict `Eq`.
    Tests: `tests/bounds_and_determinism.rs`:
    `deterministic_replay_and_extreme_timestamps_never_panic`.
13. **Bounded exhaustive verification:** checks invariants `P1`–`P6`, reference
    model equivalence, deterministic replay, and byte-for-byte frozen vector
    equality across roots `R`, `T`, and `C` in `tests/exhaustive/main.rs`:
    `scope_actions_match_fixed_order_and_count`,
    `exhaustive_three_roots_satisfy_all_invariants_and_agree_with_model`,
    `replaying_every_state_path_matches_exploration_deterministically`,
    `frozen_vectors_match_exploration_byte_for_byte_within_budget`.
