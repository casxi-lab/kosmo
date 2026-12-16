# Trusted indicator

The library `kosmo-indicator` in the `display/` workspace implements the
logical trusted-indicator state machine of kosmo's display server, one of the
tier A pure cores of its trusted base. It tracks policy status, active
screen-capture state, registered foreground application identity, graphical
shell health, verification-key press state, and per-output reserved areas, and
projects that state deterministically to an `IndicatorDrawPlan` of fixed asset
keys and integer pixel rectangles inside each output's reserved area.

The pure core holds no pixel buffers, bitmap bytes, font data, or rendering
dependencies. In `kosmo-server`, the separate tier A outer
[trusted presentation](trusted-presentation.md) module executes each returned
`IndicatorDrawPlan` as a final software blit of pre-rendered pure-MIT `.px`
bitmaps after tier B compositing. Unit, integration, and bounded exhaustive
tests drive `kosmo-indicator` directly.

The crate is pure core: `#![no_std]` with `alloc`, `#![forbid(unsafe_code)]`,
no build script, no interior mutability, and zero external dependencies. It
depends solely on `kosmo-types` (for `DamageRect` conversion) and on no other
pure core. It reads no clock, takes no random numbers, uses no floating point
and only ordered collections (`BTreeMap`), keeps no historical event counters
so equality and ordering compare exact logical state, and never panics. The
design rules it obeys are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[trusted presentation](../../architecture.md#trusted-presentation),
[pure-core rules](../../architecture.md#pure-core-rules), and
[GUI security model](../../security.md#trusted-indicator-kosmo-indicator)
sections of the repository documentation.

## Using it

`Indicator::new` constructs a core from validated `Limits` (maximum configured
outputs and maximum restricted-mode short-code byte length) in fail-closed
`PolicyState::Unknown` with capture inactive, no foreground application,
healthy shell, verification key released, and no outputs. `Indicator::step` is
the sole mutating entry point, returning `Outcome::Accepted(IndicatorDrawPlan)`
or `Outcome::Rejected(Rejection)` with state strictly unchanged.
`Indicator::draw_plan` and `Indicator::draw_plan_for` are pure `&self` queries.

This is the crate documentation example of `kosmo-indicator`, run by
`cargo test`:

```rust
use kosmo_indicator::{
    AppId, AssetKey, Indicator, Input, Limits, Outcome, OutputKey, PolicyUpdate, ReservedRect,
};

let mut core = Indicator::new(Limits::DEFAULT).unwrap();
let out = OutputKey::new(1);
let rect = ReservedRect::new(0, 0, 320, 24);

let Outcome::Accepted(plan_unknown) = core.step(Input::OutputReservedConfigured {
    output: out,
    rect,
}) else {
    panic!("expected accepted output configuration");
};
assert_eq!(plan_unknown, core.draw_plan());
assert!(
    plan_unknown
        .for_output(out)
        .unwrap()
        .commands
        .iter()
        .any(|c| c.asset == AssetKey::StatusUnknown)
);

let _ = core.step(Input::PolicyUpdated(PolicyUpdate::Normal));
let _ = core.step(Input::ForegroundAppChanged(Some(AppId::new(7))));
let Outcome::Accepted(plan_check) = core.step(Input::CheckKeyChanged(true)) else {
    panic!("expected accepted check key");
};
assert!(
    plan_check
        .for_output(out)
        .unwrap()
        .commands
        .iter()
        .any(|c| c.asset == AssetKey::ForegroundOwner(AppId::new(7)))
);
```

Run the crate's tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-indicator
```

## Trusted state and fail-closed semantics

Every `Indicator` holds `Limits`, a `TrustedState`, and a `BTreeMap<OutputKey, ReservedRect>`:

- **Fail-closed policy (`PolicyState`):** newly created instances start in
  `PolicyState::Unknown`. `Input::PolicyDisconnected` and
  `Input::PolicyUpdated(PolicyUpdate::Unknown)` both transition to
  `PolicyState::Unknown`, which always emits `AssetKey::StatusUnknown` and
  never emits `AssetKey::StatusNormal`, `AssetKey::StatusRestricted`, or
  restricted-mode glyphs.
- **Restricted short codes (`ShortCode`):** `PolicyUpdate::Restricted { short_code, elapsed_s }`
  validates that `short_code` has length `1..=limits.max_short_code_len`
  (hard-capped at `MAX_SHORT_CODE_LEN_CAP = 16`) and contains only ASCII digits
  `'0'..='9'` and uppercase hexadecimal `'A'..='F'`. Elapsed seconds are
  projected deterministically as fixed `MM:SS` `GlyphKey` sequences (at most 11
  glyphs even at `u32::MAX`).
- **Active capture coupling:** every configured output emits
  `AssetKey::CaptureActive` if and only if `capture_active == true`, and
  `AssetKey::CaptureInactive` otherwise, across all policy states.
- **Shell degradation controls:** `ShellHealth::Unresponsive` emits both
  `AssetKey::DegradedStop` and `AssetKey::DegradedSwitch` inside every
  configured output's reserved area without modifying policy, capture, or
  verification-key state; returning to `ShellHealth::Healthy` withdraws them.
- **Server-only verification key:** `Input::CheckKeyChanged(true)` reveals
  `AssetKey::ForegroundOwner(app)` when `foreground_app == Some(app)` or
  `AssetKey::ForegroundNone` when `None`, and hides both when released. Public
  inputs accept only server-trusted `OutputKey` / `AppId` identifiers and expose
  no client label override or mutable state reference.

## Reserved area geometry and limits

| Constant | Value | Meaning |
| --- | --- | --- |
| `DEFAULT_MAX_OUTPUTS` | `4` | Default maximum configured logical outputs |
| `DEFAULT_MAX_SHORT_CODE_LEN` | `8` | Default maximum restricted-mode short-code length in bytes |
| `MAX_SHORT_CODE_LEN_CAP` | `16` | Hard ceiling on `Limits::max_short_code_len` |
| `MIN_RESERVED_WIDTH` | `32` | Minimum width in pixels of a configured reserved area |
| `MIN_RESERVED_HEIGHT` | `8` | Minimum height in pixels of a configured reserved area |

A compile-time assertion ties `MAX_SHORT_CODE_LEN_CAP + 11 <= MIN_RESERVED_WIDTH`,
guaranteeing positive glyph widths for every accepted rectangle even under a
16-character short code and `u32::MAX` elapsed seconds. Edge calculations widen
to `u64`, `OutputReservedConfigured` requires `fits_u32_edges()`, and every
emitted foreground command (`commands[1..]`) is non-empty, contained inside
its output's `ReservedRect`, and pairwise spatially disjoint from every
other foreground command on that output.

## Inputs and rejections

| Input | Effect when accepted | Primary rejections |
| --- | --- | --- |
| `PolicyUpdated(update)` | Sets `Unknown`, `Normal`, or validated `Restricted` policy and returns updated draw plan | `InvalidShortCode(Empty \| TooLong \| InvalidCharacter)` |
| `PolicyDisconnected` | Forces fail-closed `PolicyState::Unknown` | None |
| `CaptureActiveChanged(active)` | Updates active-capture indicator flag | None |
| `ForegroundAppChanged(app)` | Updates recorded foreground application identifier | None |
| `ShellHealthChanged(health)` | Toggles graphical shell degradation controls | None |
| `CheckKeyChanged(held)` | Toggles verification-key foreground owner reveal | None |
| `OutputReservedConfigured { output, rect }` | Registers or updates an output's reserved area in place | `EmptyRect`, `RectOverflow`, `RectTooSmall`, `OutputsFull` |
| `OutputRemoved { output }` | Removes a configured output | `UnknownOutput` |

Every rejected call returns `Outcome::Rejected(reason)` and leaves the entire
`Indicator` equal to a clone taken before the call.

## The bounded exhaustive test

The test target `exhaustive` in `display/indicator/tests/exhaustive/` explores
root `A` (`Indicator::new(Limits { outputs: 2, max_short_code_len: 8 })`)
breadth first across two outputs (`o0`, `o1`), three policy states (`Unknown`,
`Normal`, `Restricted("7F3A", 42)`), two capture flags, three foreground states
(`None`, `a0`, `a1`), two shell states, two verification-key states, and 18
fixed actions (including invalid short code, empty rectangle, and unknown
output removal negative actions) up to depth `STEPS = 8`. Because every state
is reached within depth 7, depth 8 expands the complete finite closure
(`288` states, `5,184` transitions) against an independent reference model
(`tests/exhaustive/model.rs`) and six invariants (`P1`–`P6`) with zero
violations:

| Constant | Value | Meaning |
| --- | --- | --- |
| `OUTPUTS` | `2` | Logical output slots `o0`, `o1` |
| `APPS` | `2` | Registered foreground applications `a0`, `a1` |
| `STEPS` | `8` | BFS depth (complete finite closure reached at depth 7) |
| `ACTION_COUNT` | `18` | Fixed ordered actions per state (including 3 negative classes) |
| `EXPECTED_STATES` | `288` | Reachable state count (`4 × 3 × 2 × 3 × 2 × 2`) |
| `EXPECTED_TRANSITIONS` | `5,184` | Transitions walked (`288 × 18`) |
| `MAX_VECTOR_BYTES` | `2,000,000` | Maximum permitted frozen TSV byte size |

Invariants checked on every transition:

- **P1 (Pure determinism and ordering):** repeated `draw_plan()` calls are
  equal and match `Accepted(plan)` and `draw_plan_for(output)`; outputs are
  strictly ordered by ascending `OutputKey`.
- **P2 (Fail-closed `Unknown`):** `PolicyState::Unknown` (initial, explicit, or
  after `PolicyDisconnected`) always emits `StatusUnknown` and never emits
  `StatusNormal`, `StatusRestricted`, or restricted glyphs.
- **P3 (Capture indicator equivalence):** `CaptureActive` appears if and only
  if `capture_active == true`, and `CaptureInactive` otherwise, across all
  policy states.
- **P4 (Shell degradation controls):** `DegradedStop` and `DegradedSwitch`
  appear if and only if `shell_health == Unresponsive`, and `ShellHealthChanged`
  leaves unrelated trusted-state fields unchanged.
- **P5 (Verification key reveal):** `ForegroundOwner` / `ForegroundNone` appear
  if and only if `check_key_held == true` and match `foreground_app`.
- **P6 (Bounds, disjointness, and atomicity):** rejections leave state
  unchanged; every command is non-empty, contained within the stored `reserved`
  rectangle (checked with `u64` edge bounds), and fits `u32` edges; and
  foreground commands are pairwise disjoint.

After `P1`–`P6`, every transition's outcome and observable state are
cross-checked element-for-element against `tests/exhaustive/model.rs`, and the
BFS state table enforces a bijection between core and model state IDs.

**Scope boundaries and geometry coverage:** the frozen TSV records state
transitions and ordered `AssetKey` sequences per output without command
coordinates. Within the exhaustive run, `P6` checks non-empty containment and
pairwise foreground disjointness on every step, while exact `(rect, asset)`
slot coordinates are pinned across `Unknown`, `Normal`, and `Restricted` by
`tests/outputs_and_bounds.rs`:
`pinned_slot_layout_matches_fixed_geometry_for_reference_rect`. Because the
exhaustive domain fixes two outputs (`o0`, `o1`) with fixed rectangles against
`Limits::outputs = 2` and one valid restricted policy, the remaining branches
(`OutputsFull`, in-place rectangle update, `RectOverflow`, `RectTooSmall`,
`Empty`/`TooLong` short codes, and other timer values) are exercised by
`tests/policy_and_fail_closed.rs` and `tests/outputs_and_bounds.rs`.

### The frozen vectors

| File | Root | States | Transitions | Lines | Bytes | SHA-256 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `display/indicator/tests/vectors/exhaustive.tsv` | `A` (empty fail-closed root) | `288` | `5,184` | `5,185` | `476,938` | `67772e794e2d3a24e4191684f576f20a0befeda92d92c82553914e21e40d3a8f` |

The file is UTF-8 ASCII with LF line ends and no comments, with seven
tab-separated columns (`id`, `root`, `from`, `input`, `outputs`, `to`,
`observed`), in ABNF (RFC 5234; `TAB = %x09`, quoted strings case-sensitive as
with RFC 7405 `%s`):

```text
file       = header LF *(row LF)
header     = "id" TAB "root" TAB "from" TAB "input" TAB "outputs" TAB "to" TAB "observed"
row        = id TAB "A" TAB from TAB input TAB outputs TAB to TAB observed
id         = number
from       = number
to         = number
number     = "0" / %x31-39 *DIGIT
TAB        = %x09

input      = "policy:unknown" / "policy:normal" / "policy:restricted:7F3A:42"
           / "policy:invalid-code" / "policy:disconnect"
           / "capture:on" / "capture:off"
           / "fg:none" / "fg:a0" / "fg:a1"
           / "shell:healthy" / "shell:unresponsive"
           / "check:hold" / "check:release"
           / "output:config:o0" / "output:config:o1"
           / "output:empty:o0" / "output:remove:o0"

outputs    = "-"
           / "rejected:" rejection
           / out-plan *(";" out-plan)
out-plan   = output ":" asset *("+" asset)
asset      = "bg" / "st:unk" / "st:norm" / "st:rest"
           / "sc:7F3A" / "tm:00:42"
           / "cap:on" / "cap:off"
           / "deg:stop" / "deg:switch"
           / "fg:a0" / "fg:a1" / "fg:none"

observed   = policy ":" cap ":" fg ":" shell ":" check ":" out-set
policy     = "unk" / "norm" / "rest"
cap        = "on" / "off"
fg         = "none" / "a0" / "a1"
shell      = "ok" / "deg"
check      = "held" / "up"
out-set    = "none" / output *("+" output)
output     = "o0" / "o1"
rejection  = "invalid-short-code-empty" / "invalid-short-code-too-long"
           / "invalid-short-code-char" / "empty-rect" / "rect-overflow"
           / "rect-too-small" / "outputs-full" / "unknown-output"
```

(In the 18-action exhaustive scope, the three exercised rejection tokens are
`"invalid-short-code-char"`, `"empty-rect"`, and `"unknown-output"`; the
remaining five tokens are mapped in `record.rs` for completeness.)

Sample rows from `display/indicator/tests/vectors/exhaustive.tsv`:

```text
1	A	0	policy:unknown	-	0	unk:off:none:ok:up:none
4	A	0	policy:invalid-code	rejected:invalid-short-code-char	0	unk:off:none:ok:up:none
51	A	2	output:config:o0	o0:bg+st:rest+sc:7F3A+tm:00:42+cap:off	22	rest:off:none:ok:up:o0
```

Regenerate the vector file from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-indicator --test exhaustive -- --ignored write_vectors
```

This file is not a pixel or layout golden (`cargo xtask golden` neither writes
nor checks it). Every normal test run recomputes the exploration in memory and
compares the result byte-for-byte against the committed TSV file.
`.gitattributes` marks `display/indicator/tests/vectors/*.tsv` with `-text -merge`.

## Limits and outer-server obligations

- `kosmo-indicator` does not own pixel buffers, pre-rendered `.px` bitmaps, or
  the server's final presentation blit; those belong to the planned
  `Trusted presentation` outer module in `kosmo-server`.
- **Trusted input provenance:** every `Input` variant must originate strictly
  from its designated server-trusted source and never from untrusted client
  messages:
  - `CheckKeyChanged` exclusively from the server's reserved-key input path;
  - `ForegroundAppChanged` exclusively from the server's trusted focus and
    session state (never a client-supplied label or self-reported app ID);
  - `CaptureActiveChanged` exclusively from `kosmo-capture` (a forged `false`
    would hide an active capture);
  - `PolicyUpdated` and `PolicyDisconnected` exclusively from the trusted
    policy channel (feeding `PolicyState::Unknown` whenever no policy channel
    is connected);
  - `ShellHealthChanged` exclusively from the server's own liveness monitor.
- `Indicator` stores no historical event counters so equality comparisons stay
  exact across paths.

## Requirements

Integration tests live under `display/indicator/tests/`:

1. **Bounded construction and initial fail-closed state:** valid `Limits`
   initialize `PolicyState::Unknown`, inactive capture, no foreground app,
   healthy shell, check key released, and empty outputs; zero or excessive
   limits return `ConfigError`. Tests: `tests/construction_and_determinism.rs`:
   `valid_limits_initialize_fail_closed_unknown_state`,
   `invalid_limits_are_rejected_at_construction`.
2. **Pure determinism and idempotent evaluation:** `draw_plan()` depends solely
   on current `TrustedState` and reserved rectangles; repeated evaluation and
   distinct paths reaching equal state yield equal draw plans, and changing any
   field changes the plan. Tests: `tests/construction_and_determinism.rs`:
   `draw_plan_is_pure_deterministic_and_history_independent`,
   `changing_any_trusted_state_field_changes_draw_plan`.
3. **Policy updates and restricted short-code validation:** `Normal` and valid
   uppercase ASCII hexadecimal short codes (`1..=max_short_code_len`) with
   elapsed timers emit matching status and glyph keys; empty, overlong,
   lowercase, or non-hex inputs are rejected without mutating state. Tests:
   `tests/policy_and_fail_closed.rs`:
   `policy_normal_and_restricted_emit_matching_badges_and_glyphs`,
   `restricted_all_hex_chars_and_timer_boundaries_format_deterministically`,
   `invalid_short_codes_are_rejected_without_mutating_state`.
4. **Fail-closed on disconnect or unknown policy:** initial state, explicit
   `Unknown`, and `PolicyDisconnected` from `Normal` or `Restricted` all enter
   `PolicyState::Unknown`, emitting `StatusUnknown` and never `StatusNormal` or
   restricted glyphs. Tests: `tests/policy_and_fail_closed.rs`:
   `initial_state_and_policy_disconnect_fail_closed_and_never_emit_normal`.
5. **Active-capture indicator equivalence:** `CaptureActive` appears if and
   only if `capture_active == true` across `Unknown`, `Normal`, and
   `Restricted` policy states, unaffected by shell or verification-key toggles.
   Tests: `tests/capture_shell_and_verification.rs`:
   `capture_indicator_matches_capture_active_iff_across_all_policy_states`.
6. **Shell-unresponsive degradation controls:** `ShellHealth::Unresponsive`
   emits `DegradedStop` and `DegradedSwitch` and `ShellHealth::Healthy`
   withdraws them without changing policy, capture, or verification-key state.
   Tests: `tests/capture_shell_and_verification.rs`:
   `shell_unresponsive_emits_degraded_controls_without_altering_other_state`.
7. **Server-only verification key foreground reveal:** `CheckKeyChanged(true)`
   reveals `ForegroundOwner(app)` or `ForegroundNone`, hidden when released,
   with no client override or free-form label API. Tests:
   `tests/capture_shell_and_verification.rs`:
   `verification_key_reveals_foreground_owner_only_while_held`.
8. **Output reserved-area configuration, update, and removal:** adding outputs
   within `Limits::outputs`, updating in place at capacity, and removing known
   outputs succeed; empty, undersized, overflowing, over-capacity, or unknown
   removals are rejected with state unchanged. Tests:
   `tests/outputs_and_bounds.rs`:
   `output_configuration_update_at_capacity_and_removal_work_and_reject_invalid`.
9. **Zero out-of-bounds commands, overflow safety, slot disjointness, and fixed slot geometry:**
   every command rectangle across `Unknown`, `Normal`, and worst-case
   `Restricted` on minimum (`32x8`), near-`u32::MAX` origin, and odd (`33x9`)
   reserved areas is non-empty, contained in `reserved` under `u64` edge math,
   and pairwise disjoint across foreground slots, and exact `(rect, asset)`
   slot coordinates are pinned for a reference `320x24` reserved area. Tests:
   `tests/outputs_and_bounds.rs`:
   `every_draw_command_stays_strictly_inside_reserved_rect_including_high_origins`,
   `pinned_slot_layout_matches_fixed_geometry_for_reference_rect`.
10. **Zero pixels and zero hidden counters:** draw plans reference only fixed
    keys and rectangles, and `Indicator` maintains exact `Eq`/`Ord` without
    history drift across rejections or alternate histories. Tests:
    `tests/construction_and_determinism.rs`:
    `draw_plan_is_pure_deterministic_and_history_independent`,
    `rejected_inputs_leave_core_strictly_equal_without_hidden_counters`.
11. **Multi-output consistent projection and ordering:** outputs appear in
    ascending `OutputKey` order projecting identical logical assets into each
    output's coordinates, and removing one output leaves remaining plans intact.
    Tests: `tests/outputs_and_bounds.rs`:
    `multi_output_projection_orders_by_output_key_and_projects_consistently`.
12. **Rejection atomicity and total panic-free operation:** all rejected inputs
    leave state unchanged, and empty-output updates, idempotent repeats, and
    `u32::MAX` / `u64::MAX` extremes never panic. Tests:
    `tests/construction_and_determinism.rs`:
    `rejected_inputs_leave_core_strictly_equal_without_hidden_counters`,
    `extreme_values_empty_outputs_and_idempotent_repeats_never_panic`.
13. **Bounded exhaustive verification:** checks invariants `P1`–`P6`, reference
    model equivalence, deterministic replay, and byte-for-byte frozen vector
    equality in `tests/exhaustive/main.rs`:
    `scope_actions_match_fixed_order_and_count`,
    `exhaustive_closure_satisfies_all_invariants_and_agrees_with_model`,
    `replaying_every_state_path_matches_exploration_deterministically`,
    `frozen_vectors_match_exploration_byte_for_byte_within_budget`.
