# Trusted presentation and test-build capture harness

The outer trusted-presentation module in `kosmo-server`
([`display/server/src/trusted_presentation.rs`](../../../display/server/src/trusted_presentation.rs))
and the test-build-only capture harness
([`display/server/src/capture_gate.rs`](../../../display/server/src/capture_gate.rs))
connect the two tier A pure cores [`kosmo-indicator`](indicator.md) and
[`kosmo-capture`](capture.md) to the display server's software compositing and
scan-out pipeline. Together they enforce the rules in
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[trusted presentation](../../architecture.md#trusted-presentation), and
[the GUI security model](../../security.md#trusted-indicator-kosmo-indicator).

- **Tier A final-frame blitting:** after tier B software compositing finishes
  all untrusted layers (`Background`, `Application`, `Shell`, `Overlay`) into
  the output `FrameBuffer` and right before scan-out conversion and
  `DisplayDevice::write_scanout`, `TrustedPresentation::render_output` blits
  every `OutputDrawPlan` command from `kosmo-indicator` strictly inside the
  output's configured `ReservedRect`. Zero pixels outside `ReservedRect` are
  ever written, and no hardware overlay plane is used.
- **Bitmaps only, zero text or rendering crates:** `kosmo-server` and the
  entire `display/` workspace carry zero dependencies on `kosmo-text`,
  `kosmo-render`, `parley`, `skrifa`, or `vello_cpu` (including renamed,
  dev-, build-, and target-specific dependencies), enforced statically by
  `xtask/src/layout/` with negative layout tests.
- **Pre-generated pure-MIT bitmap assets:** all 27 static `.px` bitmaps live
  under `display/server/assets/trusted/` alongside `MANIFEST.toml` and `LICENSE`
  (MIT) and are embedded into `kosmo-server` via workspace-local
  `include_bytes!`. The repository keeps zero `build.rs` scripts, zero
  cross-workspace dependencies from `display/`, and zero new external
  crates.io dependencies.
- **Zero capture in release builds:** `kosmo-server` defines a default-off
  feature `test-capture`. In ordinary and release builds
  (`cfg(not(feature = "test-capture"))`), `CaptureGate` constructs
  `CaptureAuth::for_release()`, reports `grantable_roles() == 0`, and compiles
  zero grant, start, stop, mask, or readback entrypoints.

## Pre-generated assets and offline regeneration

`display/server/assets/trusted/` contains 27 `Rgba8Premul` `.px` files (16-byte
little-endian `[width, height, stride, format_code = 1]` header followed by raw
premultiplied RGBA bytes), a copy of the MIT `LICENSE`, and `MANIFEST.toml`
recording every file's dimensions, generator, license, byte length, and
SHA-256 digest:

- **18 custom-drawn MIT bitmaps (`generator = "xtask-custom"`):** the repeating
  `16x24` background strip tile (`bg-strip.px`) and 17 fixed-advance `8x12`
  glyphs (`glyph-0.px` through `glyph-9.px`, `glyph-a.px` through `glyph-f.px`,
  and `glyph-colon.px`). These are drawn directly by `xtask` under kosmo's MIT
  license with zero derivation from OFL-1.1 fonts.
- **9 static interface labels (`generator = "kosmo-text"`):**
  `status-unknown.px` (`80x24`), `status-normal.px` (`80x24`),
  `status-restricted.px` (`80x12`), `capture-active.px` (`80x24`),
  `capture-inactive.px` (`80x24`), `degraded-stop.px` (`40x24`),
  `degraded-switch.px` (`40x24`), `fg-none.px` (`80x24`), and
  `fg-owner-prefix.px` (`32x24`). They are complete static images rasterized
  offline by `framework/text/tests/trusted_assets.rs` (gated behind the
  default-off `kosmo-text` feature `trusted-asset-gen` so ordinary `framework/`
  clippy and test runs compile zero asset-generator code) using the unmodified
  SIL OFL-1.1 interface fonts in `framework/text/assets/fonts/`.

Regenerate or verify the checked-in assets from the repository root with:

```sh
cargo xtask trusted-assets
cargo xtask trusted-assets --verify
```

`cargo xtask trusted-assets --verify` redraws all 27 bitmaps into
`framework/target/trusted-assets/` and checks zero-tolerance SHA-256 equality
against `display/server/assets/trusted/MANIFEST.toml` without modifying tracked
files. The `goldens` step of `cargo xtask check` verifies all 27 `.px` files
and `LICENSE` against `MANIFEST.toml` with zero unmanifested files permitted.

## Reserved-area geometry, blitting rules, and compatibility defaults

To preserve byte-for-byte compatibility with existing display and desktop
fixtures that render without a reserved top strip, both server and window
policy default to disabled (`ServerLoopConfig::trusted_bar_height = 0` and
`FullscreenPolicy::new()` with `reserved_top = 0`). Opting in configures both
sides to the same height (standard `DEFAULT_TRUSTED_BAR_HEIGHT = 24`):

- `ServerLoopConfig::with_trusted_bar_height(h)` registers `(0, 0, W, h)` as
  the output's reserved area in both `ViewTree` and `kosmo-indicator`, starts
  fail-closed in `PolicyState::Unknown`, and rejects any non-trusted placement
  overlapping `(0, 0, W, h)` with `IntersectsReservedArea`.
- `FullscreenPolicy::with_trusted_reserved_height(h)` offsets the non-trusted
  shell status bar to `(0, h, W, bar_h)` and application views to
  `(0, h + bar_h, W, H - h - bar_h)`. Callers configuring a non-zero
  `trusted_bar_height` should pass the matching `reserved_top` height to
  `FullscreenPolicy::with_trusted_reserved_height` and connect `ShellClient`
  with `ShellClient::connect_with_top_offset(..., h, ...)` so shell placements
  stay strictly below the reserved strip.
- `kosmo-server-headless` exposes `--trusted-bar <h>` (setting both the server
  reserved bar height and `FullscreenPolicy::with_trusted_reserved_height(h)`)
  and `--shell-ping-interval <ns>` (enabling automatic periodic shell liveness
  probes).

`blit_output_plan` executes each `OutputDrawPlan` deterministically:

1. `AssetKey::BackgroundStrip` tiles `bg-strip.px` (`16x24`) by
   `(dx % 16, dy % 24)` across `cmd.rect ∩ plan.reserved ∩ framebuffer`.
2. Static labels and fixed glyphs align to the top-left corner of `cmd.rect`
   and copy only the clipped intersection with `cmd.rect ∩ plan.reserved ∩ framebuffer`.
3. `AssetKey::ForegroundOwner(app_id)` looks up `app_id` in the server-owned
   `AppBitmapRegistry` first (rejecting fallback IDs carrying
   `FALLBACK_APP_ID_TAG = 1 << 63` on both registration and lookup). When no
   explicit bitmap is registered, it blits `fg-owner-prefix.px` (`32x24`) at
   `(cmd.rect.x, cmd.rect.y)` followed by the low 6 uppercase hexadecimal
   digits of `app_id` at `cmd.rect.x + 32 + i * 8` (`8 px` advance). No
   client-supplied string ever enters the blitter.

## Verification key, fail-closed policy, and stuck-shell degradation

- **Verification key (`DEFAULT_CHECK_KEY`, `F11` `0x07:0x44`):** registered as
  a server reserved key alongside `DEFAULT_STOP_KEY` (`F12` `0x07:0x45`) and
  `DEFAULT_SWITCH_KEY` (`F10` `0x07:0x43`). When `kosmo-focus` intercepts
  `DEFAULT_CHECK_KEY`, `ServerCore` routes `Press` and `Release` straight to
  `kosmo_indicator::Input::CheckKeyChanged(true / false)` without emitting
  `PolicyEvent::GlobalKey`, without forwarding key events to clients, and
  without altering `FocusGen` or the foreground session.
- **Fail-closed policy disconnect:** `ServerCore::disconnect_policy` feeds
  `PolicyDisconnected` into `kosmo-indicator`, immediately returning
  `PolicyState::Unknown` and redrawing `StatusUnknown` (never `StatusNormal`).
- **Automatic periodic shell probing and blocked-queue detection:** when
  `ServerLoopConfig::shell_ping_interval_ns` is non-zero (default `0` for
  compatibility), `ServerLoop` schedules periodic `Session.Ping` probes on the
  shell session and reports exact timer deadlines through `next_deadline`. If a
  periodic probe cannot be queued because the shell's ordinary outbound queue
  is full or in overflow, `ServerLoop` records the initial blocked timestamp
  and still transitions `ShellHealth` to `Unresponsive` once
  `shell_unresponsive_timeout_ns` (`DEFAULT_SHELL_UNRESPONSIVE_TIMEOUT_NS = 2_000_000_000`
  ns) elapses without a `Pong` or reconnect (remaining `Healthy` up to
  `deadline - 1` ns). Once the ordinary outbound queue later drains enough to
  enqueue the periodic `Session.Ping`, that probe inherits the original blocked
  timestamp so `ShellHealth` stays `Unresponsive` until the shell actually
  answers `Session.Pong` (or disconnects and reconnects), at which point
  `ShellHealth` recovers to `Healthy`. Legacy manual untimed pings never
  trigger false-positive degradation.
- **Tier A / tier B degradation split:** when `ShellHealth` becomes
  `Unresponsive`, tier A trusted presentation draws `DegradedStop` and
  `DegradedSwitch` strictly inside `reserved_rect` (zero writes outside the
  reserved area), while tier B `kosmo-compositor` receives
  `ComposeOptions { shell_degraded: true }` from `ServerLoop` and applies
  deterministic integer dimming (`RGB >> 1`, preserving alpha via
  `dim_shell_pixel`) to `Layer::Shell` views. Hardware `F12` (or server
  degraded stop) cancels the foreground application through Priority-0
  `StopPort`, and hardware `F10` (or server degraded switch) cycles focus
  through `WindowPolicy` `PolicyGlobalKey::Switch` even while the shell session
  is completely frozen. Returning to `ShellHealth::Healthy` withdraws the
  degraded controls and restores normal shell brightness.

## Test-build capture harness (`test-capture`)

`display/server/Cargo.toml` defines a default-off feature `test-capture`,
covered by `FEATURE_PASSES` in `xtask/src/check.rs` and restricted by
`xtask/src/layout/probes.rs` so only `kosmo-server` may declare it and neither
`default` features nor any other crate may enable it:

- **Release / ordinary builds:** `CaptureGate` constructs
  `CaptureAuth::for_release()`, `ServerCore::capture_grantable_roles()` returns
  `0`, protocol `Bind(17)` returns `Unsupported`, and zero grant, start, stop,
  uncapturable-marking, or readback APIs exist in the compiled crate.
- **Test builds (`--features test-capture`):** `CaptureGate` upholds every
  [outer-server security contract](capture.md#outer-server-security-contracts):
  1. Read-only same-origin ownership pre-check BEFORE mandatory `Input::Tick { now }`
     so a non-owner cannot advance the capture clock or expire/poison another
     session's capture, plus host-clock parity (`now >= last_loop_time`),
     event-loop `tick_capture(host.now())`, and `next_deadline` expiry tracking.
  2. Level-triggered `CaptureActiveChanged(auth.capture_active())` synced into
     `kosmo-indicator` after every capture mutation and session close; capture
     start and readback require a configured reserved area (`NoReservedArea`
     otherwise) and a quiescent committed scanout that has already presented
     `CaptureActive` (`NoCommittedFrame` while in-flight, dirty, pending
     recomposition after surface destruction/movement, or while display holder
     status is lost via `HolderLost`, `NotHolder`, or `StaleHandle`, which
     resets the output capture latches until `EpochChanged` recomposites and
     presents a fresh frame).
  3. Strict target isolation: `AllOutputs` and `Output` read the quiescent
     committed output framebuffer and overwrite every placed uncapturable
     surface rectangle with uniform `[0x30, 0x38, 0x44, 0xFF]`
     (`CAPTURE_SUBSTITUTE_RGBA`, `Rgba8Premul`) while preserving the reserved
     trusted strip; `CaptureTarget::Surface` reads solely from that target
     surface's sealed private copy clipped to its placed dimensions (masked
     completely with `CAPTURE_SUBSTITUTE_RGBA` when uncapturable), never
     disclosing occluding applications or shell pixels.
  4. Fail-closed handling of `Rejection::UncapturableFull`: stopping all active
     captures, refusing readback and new starts, locking `set_capture_limits`
     (`LimitsLocked`) once any capture state exists, and cleaning up
     uncapturable marks on surface destruction and session close.
  5. Same-origin ownership verification (`CaptureError::NotOwner`), readback
     scope validation (`ScopeMismatch`), dual `TimeRegressed` handling, and
     `Bind(17) -> Unsupported`.

## Pixel goldens and scripted verification

`display/server/tests/golden/` holds six `320x96` `Rgba8Premul` pixel goldens
(verified with zero tolerance by `cargo xtask golden --verify`):

1. `tp-app-forged-reserved-clipped`: adversarial oversized app commit clipped
   below `(0, 0, 320, 24)` while `StatusNormal` renders in the reserved strip.
2. `tp-policy-unknown-fail-closed`: `PolicyDisconnected` transitions to
   `PolicyState::Unknown` and renders `StatusUnknown`.
3. `tp-policy-restricted-shortcode`: restricted policy `"7F3A"` (`42` s)
   renders `StatusRestricted` with short-code and `00:42` timer glyphs.
4. `tp-shell-unresponsive-degraded`: unresponsive shell illuminates
   `DegradedStop` and `DegradedSwitch` inside the reserved strip while tier B
   dims the `Layer::Shell` bar below.
5. `tp-check-key-foreground-reveal`: holding `F11` reveals the server-owned
   foreground identity inside the reserved strip without client leakage.
6. `tp-capture-active-and-masked`: active test-build capture illuminates
   `CaptureActive` in the reserved strip and replaces the uncapturable
   application surface with `[0x30, 0x38, 0x44, 0xFF]`.

Run all trusted-presentation, capture-harness, property, and cross-process
script suites from the repository root with:

```sh
cargo xtask trusted-assets --verify
cargo xtask golden --verify
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server --features test-capture
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo --features call-probes,test-hooks --test trusted_presentation_vm
```

## Requirements

1. **Pre-generated pure-MIT assets and offline verification:** all 27 `.px`
   bitmaps and `LICENSE` decode with exact dimensions and opaque alpha, match
   `MANIFEST.toml` by zero-tolerance SHA-256, and regenerate deterministically
   with zero `build.rs` and zero new external dependencies. Tests:
   `display/server/src/trusted_presentation.rs`:
   `embedded_assets_decode_with_exact_dimensions_and_opaque_alpha`,
   `xtask/src/trusted_assets/tests.rs`:
   `specs_are_sorted_unique_and_partitioned_18_custom_plus_9_text`,
   `the_trusted_assets_of_this_repository_pass_and_keep_git_attributes`.
2. **Layout prohibition of text and render dependencies in `display/`:**
   `xtask/src/layout/` rejects direct, renamed, dev-, build-, and
   target-specific dependencies on `kosmo-text`, `kosmo-render`, `parley`,
   `skrifa`, and `vello_cpu` in `display/`. Test:
   `xtask/src/layout/tests.rs`:
   `display_crates_and_trusted_presentation_may_not_depend_on_text_or_render_crates`.
3. **Final-frame reserved-area clipping and fallback identity namespace:**
   `blit_output_plan` writes zero pixels outside `reserved_rect` and keeps
   `FALLBACK_APP_ID_TAG` disjoint from `AppBitmapRegistry`. Tests:
   `display/server/src/trusted_presentation.rs`:
   `blit_never_writes_outside_reserved_rect_even_on_oversized_or_offset_commands`,
   `foreground_owner_prefers_app_bitmap_registry_then_falls_back_to_prefix_plus_hex`.
4. **Six `kosmo-server` pixel goldens:** all six `320x96` `Rgba8Premul` scenes
   match their checked-in `.px` goldens byte for byte with zero drift across
   existing golden sets. Tests: `display/server/tests/golden.rs`:
   `app_forged_reserved_clipped_matches_golden`,
   `policy_unknown_fail_closed_matches_golden`,
   `policy_restricted_shortcode_matches_golden`,
   `shell_unresponsive_degraded_matches_golden`,
   `check_key_foreground_reveal_matches_golden`,
   `capture_active_and_masked_matches_golden`.
5. **Verification key isolation and fail-closed policy disconnect:** `F11`
   toggles `CheckKeyChanged` without leaking keys to clients or triggering
   `WindowPolicy` switches, renders `ForegroundNone` when no foreground app
   exists, and `PolicyDisconnected` forces `StatusUnknown`. Tests:
   `display/server/tests/trusted_presentation.rs`:
   `check_key_dispatches_only_to_indicator_without_policy_or_client_leak`,
   `check_key_with_no_foreground_app_renders_foreground_none`,
   `policy_disconnect_from_normal_or_restricted_fails_closed_to_unknown`.
6. **Stuck-shell degradation, dimming, periodic probing, and recovery:**
   unresponsive shell activates `DegradedStop`/`DegradedSwitch` inside
   `reserved_rect`, dims `Layer::Shell` in `kosmo-compositor` with zero tier A
   writes outside `reserved_rect`, preserves Priority-0 `F12` stop and `F10`
   switch, detects stuck shells automatically via periodic pings (including
   when the ordinary outbound queue is blocked), and restores cleanly on
   recovery or reconnect. Tests:
   `display/server/tests/trusted_presentation.rs`:
   `stuck_shell_stop_via_f12_and_degraded_control_reaches_stop_port`,
   `stuck_shell_switch_via_f10_and_degraded_control_cycles_apps_and_routes_keys`,
   `untrusted_shell_bar_dims_in_compositor_with_zero_trusted_writes_outside_reserved_and_restores_on_recovery`,
   `periodic_shell_ping_detects_stuck_shell_and_restores_without_manual_ping`,
   `periodic_shell_ping_detects_blocked_ordinary_queue_and_cleanly_resets_on_reconnect`,
   `periodic_shell_ping_detects_non_ping_ordinary_queue_overflow_and_recovers_on_drain`,
   `legacy_untimed_send_ping_does_not_trigger_false_positive_shell_degradation`;
   `display/compositor/src/compose.rs`:
   `shell_degraded_dims_only_shell_layer_and_preserves_alpha`.
7. **Release-build zero capture and test-build capture contracts:** ordinary
   and release builds report `grantable_roles() == 0`, reject `Bind(17)`, and
   forbid enabling `test-capture` from product crates or default features; test
   builds enforce denied/expired/regressed capture rejection, uncapturable
   substitution (`[0x30, 0x38, 0x44, 0xFF]`) and fail-closed `UncapturableFull`,
   same-origin ownership and scope checks, and level-synced indicator
   transitions. Tests:
   `display/server/tests/trusted_presentation.rs` (`release_capture_zero`):
   `release_profile_exposes_zero_grantable_capture_roles_and_rejects_bind_17`;
   `xtask/src/layout/tests.rs`:
   `test_capture_stays_off_by_default_and_never_enabled_by_product_crates`;
   `display/server/tests/capture_harness.rs`:
   `capture_denied_for_no_role_revoked_expired_and_regressed_time`,
   `capture_masks_uncapturable_surface_matches_golden_and_fails_closed_on_overflow`,
   `capture_enforces_same_origin_ownership_scope_and_bind_17_unsupported`,
   `capture_enforces_cross_output_scope_mismatch_on_dual_output_server`,
   `capture_indicator_level_syncs_across_start_stop_expiry_and_session_close`.
8. **Fixed-seed random-sequence pixel invariance:** across four output/reserved
   geometries (`64` seeds × `200` steps = `12,800` steps:
   `320x240 / (0,0,320,24)`, `64x48 / (0,0,64,16)`, `160x96 / (8,8,96,16)`,
   `64x32 / (0,0,32,8)`) plus an over-output reserved-rect geometry
   (`48x20 / (4,4,64,24)`, `16` seeds × `200` steps), every step matches an
   independent per-pixel pull reference blitter pixel for pixel inside
   `reserved_rect ∩ output` and writes zero pixels outside `reserved_rect`.
   Tests: `display/server/tests/trusted_presentation.rs`
   (`trusted_presentation_prop`):
   `random_sequence_standard_output_reserved_strip`,
   `random_sequence_narrow_clipped_reserved_strip`,
   `random_sequence_nonzero_origin_reserved_rect`,
   `random_sequence_minimum_reserved_rect`,
   `random_sequence_reserved_exceeds_output_bounds`.
9. **Cross-process reproducible scripted end-to-end verification:** both
   checked-in scripts (`trusted-reserved-isolation.script` and
   `stuck-shell-degraded-stop-switch.script`) run twice in independent fresh
   `kosmo-server-headless --trusted-bar 24` processes and match their checked-in
   `.record` and `.pixels` fixtures plus the independent reserved-strip
   reference digest byte for byte. Tests:
   `desktop/kosmo/tests/trusted_presentation_vm.rs`:
   `reserved_area_isolation_check_key_and_policy_disconnect_are_reproducible`,
   `stuck_shell_degrades_and_recovers_stop_and_switch_reproducibly`.
