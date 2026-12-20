# Window policy (`kosmo-wm`)

The library `kosmo-wm` in layer D2 of the `display/` workspace defines kosmo's
replaceable window and focus policy interface (`WindowPolicy`) and its first
single-area fullscreen policy (`FullscreenPolicy`).

`kosmo-wm` sits outside the trusted base of the display server (`kosmo-scene`,
`kosmo-focus`, and `kosmo-surface`) and depends solely on `kosmo-types`, with
zero external crates.io dependencies, zero platform categories,
`#![forbid(unsafe_code)]`, no floating point, and no `HashMap` or `HashSet`.
The display server (`kosmo-server`) depends on `kosmo-wm`, maps internal core
and wire identifiers to policy-local value types, invokes `WindowPolicy::handle`
synchronously, and lets the trusted cores validate and enforce every decision.
The design rules are in the
[window policy module](../../architecture.md#window-policy-module) section of
the architecture.

## Using it

[`kosmo-wm`](../../../display/wm/src/lib.rs) exposes:

- Value types decoupled from core keys and protocol wire IDs:
  `PolicySessionId`, `PolicyViewId`, `PolicyOutputId`, `PolicyRect`,
  `PolicyLayer`, `PolicyRole`, `PolicyGlobalKey`, `DialogModality`,
  `PopupAnchor`, `PageSplit`, `PageLayoutSpec`, `RegionTarget`,
  `NavigationAction`, and `PolicyRejectionReason`;
- Explicit message types: `PolicyEvent` (`OutputConfigured`, `ViewCreated`,
  `ViewDestroyed`, `SessionClosed`, `FocusHolderLost`, `GlobalKey`,
  `ShellActivateView`, `PopupCreated`, `PopupRepositioned`, `DialogCreated`,
  `ShellOverlayCreated`, `FocusTransferred`, `PageLayoutSet`, `SwitchRegion`,
  `NavigationDepthSet`, `ShellStatusBarHeightChanged`) and `PolicyDecision` (`Place`, `SetFocus`,
  `SetForeground`, `Raise`, `Dismiss`, `Navigate`, `Reject`);
- Pure integer geometry helpers (`place_popup`, `place_dialog`,
  `compute_page_slots`, `clamp_to_bounds`, `MAX_POPUP_DEPTH = 4`,
  `MAX_MODAL_DEPTH = 2`, `MAX_PAGE_SLOTS = 4`), the synchronous trait
  `WindowPolicy`, the stand-in `NoopPolicy`, and `FullscreenPolicy` with
  `DEFAULT_STATUS_BAR_HEIGHT` (`24` pixels) and
  `FullscreenPolicy::with_trusted_reserved_height` for reserving a top strip
  above the shell status bar for server-drawn
  [trusted presentation](trusted-presentation.md).

Run the unit tests and the server policy-substitution tests from the repository
root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-wm
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server-headless --test d2_wm_substitution
```

## Single-area fullscreen policy

`FullscreenPolicy` implements kosmo's first-release layout model of one
fullscreen application area per output plus an optional reserved top status bar
for the graphical [shell](../desktop/shell.md):

- **No shell surface present:** application views are placed at the full output
  rectangle `(0, 0, width, height)` on `PolicyLayer::Application`.
- **Shell surface present:** shell views are placed on the top strip
  `(0, reserved_top, width, bar_h)` on `PolicyLayer::Shell` (where `bar_h`
  defaults to `24` pixels, updates dynamically via
  `PolicyEvent::ShellStatusBarHeightChanged`, is clamped to
  `height - reserved_top - 1`, and `reserved_top` defaults to `0` or matches a
  configured top [trusted presentation](trusted-presentation.md) strip via
  `with_trusted_reserved_height`), and application views occupy the
  non-overlapping remaining area
  `(0, reserved_top + bar_h, width, height - reserved_top - bar_h)` on
  `PolicyLayer::Application`. When `bar_h` changes, application views, dialogs,
  and popups are re-placed to the updated application area while shell overlays
  remain raised above application popups. Creating or destroying a shell
  surface never steals keyboard focus or foreground session ownership.
- **Activation, switching, and fallback:** a newly created application view
  becomes active, raises above prior application views, and receives keyboard
  focus and foreground ownership — except when a `ShellOverlay` (or
  overlay-rooted popup) currently holds focus, in which case the new
  application view (or standalone dialog) is placed without stealing focus or
  foreground ownership and saved as `pre_shell_overlay_focus` to take focus
  once the overlay closes. Explicitly transferring focus to a `ShellOverlay`
  saves the prior opener (preserved across overlay-to-overlay handoffs);
  transferring focus from an overlay to a non-overlay shell bar restores the
  saved opener and re-asserts it when the bar loses focus; closing, hiding, or
  losing the overlay restores the opener through `effective_focus_for_view`
  while raising its full task group so modeless dialogs remain visible above
  their parent app. `PolicyEvent::ShellActivateView` (forwarded
  from `ShellManager.ActivateView`) and reserved switch global keys activate
  the requested or next application view (resolving the current task from the
  saved opener when an overlay holds focus); idempotent or unknown targets emit
  no decisions. When a view is destroyed, a session closes, or `FocusHolderLost`
  arrives, `FullscreenPolicy` falls back to the most recently used remaining
  application view, or clears focus and foreground ownership when none remain.
- **Popups, dialogs, and modal depth:** `PopupCreated` and `PopupRepositioned`
  anchor popups on `PolicyLayer::Overlay` clamped within output and reserved
  bounds (`MAX_POPUP_DEPTH = 4`), take keyboard focus, emit
  `PolicyDecision::Dismiss` on outside focus transfer, and cascade-dismiss with
  nearest-surviving-ancestor focus restoration when their parent disappears.
  `DialogCreated` places dialogs centered on `PolicyLayer::Application` above
  their parent task and strictly below `Shell`, `Overlay`, and `Trusted`,
  enforces `MAX_MODAL_DEPTH = 2` per task (rejecting depth 3 with
  `ModalDepthExceeded` and rejecting any `Overlay` or popup ancestor), blocks
  focus return to a modal-blocked parent while never blocking `GlobalKey::Switch`
  to other top-level tasks, and reparents/re-roots surviving dialogs cleanly
  when a parent view is destroyed.
- **Navigation and document-declared page slots:** short-press
  `PolicyGlobalKey::Back` dismisses the topmost open popup, otherwise pops the
  active view's reported in-view navigation depth (`NavigationAction::NavigateBack { focused }`),
  otherwise emits `NavigationAction::ReturnHome`. `PolicyEvent::PageLayoutSet`
  and `SwitchRegion` partition the application area deterministically into up
  to `MAX_PAGE_SLOTS = 4` non-overlapping document-declared slots without
  inventing freeform tiling, degrading to single-area fullscreen whenever no
  document layout is active.
- **Output resize and matrix property tests:** `PolicyEvent::OutputConfigured`
  re-places all tracked shell, application, dialog, and popup views to the new
  dimensions. Fixed-seed property tests in `display/wm/tests/policy_matrix_and_standin.rs` sweep
  a 13-screen × 4-font-scale (52-cell, 24,960-step) matrix verifying zero
  out-of-bounds or empty placements, zero reserved-strip intrusion, pairwise
  disjoint page slots, modal depth `<= 2`, and deterministic dual-run identity.

## Stand-in replacement and fault boundary

- **Policy replaceability:** `ServerCore` and `ServerLoop` in
  [display server](server.md) are generic over `P: WindowPolicy`. The
  integration test
  [`display/server-headless/tests/d2_wm_substitution.rs`](../../../display/server-headless/tests/d2_wm_substitution.rs)
  runs independent stand-in implementations of `WindowPolicy`
  (`StandInFullscreenPolicy` for baseline single-area substitution and
  `StandInDesktopPolicy` covering popups, dialogs, modal depth, `Back`, and
  document page slots) side by side with `FullscreenPolicy` through the full
  multi-client server lifecycle and verifies identical scene placements, focus
  transitions, keyboard routing, shell notifications, and composited scanout
  pixel digests, alongside an `OverprivilegedPolicy` negative test proving the
  trusted cores (`kosmo-scene`, `kosmo-focus`) reject illegal layer, reserved-area,
  non-application foreground, and non-popup dismiss decisions without corrupting
  trusted state.
- **Core enforcement and fault boundary:** every `PolicyDecision` emitted by a
  policy is validated by [view tree](view-tree.md) and [focus routing](focus.md);
  invalid placements or focus decisions are rejected and counted without
  altering trusted state. In the first release, the policy executes
  synchronously in the display server's event loop with bounded work, no I/O,
  no clock reads, and no threads; a panic in the policy ends the server.

## Multi-output tracking and view/focus migration

`PolicyEvent` carries `OutputRemoved { output: PolicyOutputId }` and
`ViewOutputChanged { view: PolicyViewId, output: PolicyOutputId }`.
`FullscreenPolicy` retains its configured primary `self.output`
(`PolicyOutputId(0)` by default) and tracks additional outputs in
`secondary_outputs: BTreeMap<PolicyOutputId, (u32, u32)>`:

- Registering a secondary output via `OutputConfigured` never perturbs primary
  output views, focus, or foreground state; subsequent resizes of a secondary
  output relayout only views assigned to that output.
- Removing an output via `OutputRemoved` migrates all non-popup views (apps,
  shell surfaces, task-modal dialogs, and focused `ShellOverlay`s) to the
  lowest surviving `PolicyOutputId` (promoting it to `self.output` if the
  primary output was removed), clamping every migrated rect strictly inside the
  destination output's safe area below `trusted_reserved_height`, preserving
  task-modal parent links, `pre_shell_overlay_focus`, and keyboard/foreground
  focus (emitting an explicit `Raise` for an already-focused view on the
  destination so background migrated views stay beneath it), while dismissing
  transient popups (`PolicyDecision::Dismiss`) and restoring focus along the
  ancestor chain with a bumped focus generation.
- `ViewOutputChanged` moves a root application or standalone dialog together
  with its child dialogs and nested descendant popups onto the target output
  while ignoring standalone moves of parented child dialogs.

## Limits

- Cross-process region-protocol layout exchange, document layout persistence,
  and moving window policy out of the display server process into the shell
  remain `planned`.
