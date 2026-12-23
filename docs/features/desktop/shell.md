# Graphical shell (`kosmo-shell`)

The library `kosmo-shell` in layer S0 of the `desktop/` workspace is the
graphical shell of kosmo. It connects to the display server as the single
privileged shell client, renders a deterministic top status bar, tracks
application launch and four-state lifecycle presentation, switches active
application views, provides a non-trusted switch and stop entry state machine
with server stop-path feedback, maintains a mock-backed status-area view model
and a bounded non-focus-stealing notification queue, and exposes default-off
call-relation probes.

`kosmo-shell` depends only on `kosmo-sdk` and `kosmo-client`, with zero
external crates.io dependencies, zero platform categories,
`#![forbid(unsafe_code)]`, and no `HashMap` or `HashSet`. It has no dependency
on any server crate in `display/`, a boundary enforced by `layout.toml` and the
repository layout checks.

## Privileged extension wiring

Application crates in layer S1 reach the display server exclusively through the
SDK facade and the framework's standard platform backend
(`kosmo-backend-display`). `kosmo-shell` sits in layer S0 and wires directly to
[`ClientSession`](../display/client.md#clientsession) and the framework's
rendering, text, and controls pipeline:

- [`ShellClient<T: ClientTransport>`](../../../desktop/shell/src/runtime.rs)
  connects over any `ClientTransport` (`connect` at `y = 0`, or
  `connect_with_top_offset` directly below a server-reserved
  [trusted presentation](../display/trusted-presentation.md) strip), negotiates
  `Session` v2 and `ShellManager` up to v2 (`advertised.clamp(1, 2)`, staying
  compatible with v1 servers) so the server can deliver reserved `Session.Lost`
  notifications and `ShellSurface` v2 `Overlay` placement over the privileged
  shell connection, verifies that `Session.Welcome`
  advertises `ShellManager` (`0x0100`) — returning
  `ShellError::ExtensionUnavailable` on unprivileged sessions — binds
  `ShellManager`, creates a `Surface` and a `ShellSurface` (`0x0101`) with role
  `ShellSurfaceRole::StatusBar`, and places it on `ShellLayer::Shell` in the
  top strip reserved by [`FullscreenPolicy`](../display/wm.md).
- Shell-extension events (`ShellExtensionEvent`) are drained directly from
  `ClientSession::pop_shell_event` and applied to `ShellState`, keeping them
  completely isolated from `ClientEvent` and `kosmo-backend-display`.
- Status-bar frames are laid out and rasterized on the CPU by
  [`ShellRenderer`](../../../desktop/shell/src/view.rs) through `kosmo-ui`,
  `kosmo-controls` (`Stack`, `Label`), `kosmo-text` (the bundled fonts),
  and `kosmo-render` (`VelloRasterizer`), then committed into a two-buffer
  `Rgba8Premul` pool managed against `Buffer.Released` (with retired buffers
  destroyed safely after release on resize).

## First-screen and lifecycle presentation model

[`ShellState`](../../../desktop/shell/src/model.rs) maintains the deterministic
view model of the shell:

- **Tracked applications (`BTreeMap<String, AppEntry>`):** each entry records
  its `app_id`, optional server `session_id` and `view_id`, and one of four
  `AppLifecycleState` values: `Starting`, `Running`, `Unresponsive`, and
  `Exited`.
- **First screen and transitions:** cold start renders an empty-screen status
  bar (`kosmo | ready`). Registering a launch enters `Starting`; observing
  `ViewAppeared` (for `ShellViewRole::Application`) binds the view and enters
  `Running` while `ActiveViewChanged` updates the active view, session, and
  monotonic `focus_gen`; `report_liveness` (and `mark_unresponsive`)
  transitions live applications between `Running` and `Unresponsive` without
  mutating `Starting` or `Exited` entries; `ViewDisappeared` clears `view_id`
  and transitions to `Exited`, allowing the shell to present fallback or return
  to ready. `ShellViewRole::Shell` appearances are ignored for the application
  list.
- **Deterministic records and styling:** `ShellState::record` emits a canonical
  multi-line view model record (`surface`, `active`, `status`, optional `panel`,
  `stop`, `status_area`, and `notifications`/`notice` lines when active, `apps`,
  and per-app entries in sorted key order). `ShellRenderer` pairs each dominant `StatusPresentation` (`Empty`,
  `Starting`, `Running`, `Unresponsive`, `Exited`) and the open entry menu with
  a distinct opaque status-bar palette and `kosmo-controls` label text. For
  stop feedback, it uses two palettes — green for `Accepted`, and a shared
  amber palette for the four non-accepted outcomes (`QueueFull`,
  `RejectedUnknownPeer`, `RejectedDenied`, `RejectedFailed`), which are
  distinguished by the `stop#<id>=<outcome>` label text — and applies this
  override only in `ShellPanelMode::Idle` when the dominant presentation is
  `Running` or `Empty`, preserving the dedicated lifecycle palettes for
  `Starting`, `Unresponsive`, and `Exited`.

## Non-trusted switch and stop entry state machine

The shell implements local non-trusted switch and stop entries in `ShellState`
and `ShellClient::dispatch_action` while keeping every view switch and job
cancellation routed through the display server:

- **State types:** `ShellPanelMode` toggles between `Idle` and
  `EntryMenu { selected_app }`. `ShellState::handle_action` consumes
  `ShellAction` (`OpenMenu`, `CloseMenu`, `SelectNext`, `SelectPrev`,
  `SelectApp(String)`, `ConfirmSwitch`, `ConfirmStop`) and returns
  `ShellActionOutcome` (`None`, `ActivateView { app_id, view_id }`, or
  `RequestStop { app_id, session_id }`).
- **Active target validation:** `ConfirmSwitch` requires a live server
  `view_id`; `ConfirmStop` only produces `RequestStop` when the highlighted
  entry is in `Running` or `Unresponsive` with a bound non-zero `session_id`
  (never falling back to session `0` for `Starting` or `Exited` entries).
- **Atomic rollback on protocol failure:** `ShellClient::dispatch_action`
  snapshots `panel_mode` before calling `handle_action` and restores it if the
  subsequent `activate_view` or `request_stop` protocol call fails, leaving
  `ShellState` unchanged on error.
- **Stop feedback presentation:** when the server emits
  `ShellExtensionEvent::StopReported { stop_id, outcome }`,
  `ShellState::apply_extension_event` records the outcome (`accepted`,
  `rejected_unknown_peer`, `rejected_denied`, `rejected_failed`, or
  `queue_full`), appends `| stop#<id>=<outcome>` to `status_text()` and
  `stop id=<id> outcome=<outcome>` to `record()`, and applies the green
  (`Accepted`) or shared amber (non-accepted) stop-feedback palette in
  `ShellPanelMode::Idle` when the dominant presentation is `Running` or `Empty`
  (preserving the dedicated `Starting`, `Unresponsive`, and `Exited` lifecycle
  palettes).

## Multi-calculator switching and server stop independence

The cross-process integration suite
[`desktop/kosmo/tests/shell_switch_stop.rs`](../../../desktop/kosmo/tests/shell_switch_stop.rs)
pairs `ShellClient` with two real `kosmo-calc` clients against the step-mode
`kosmo-server-headless` binary:

- **Two-calculator switching:** launching two calculators hands fullscreen
  focus to the newest instance; switching back and forth through the
  non-trusted entry menu (`OpenMenu` -> `SelectApp` -> `ConfirmSwitch` ->
  `ShellManager.ActivateView`) advances `focus_gen`, routes keystrokes and
  evaluations exclusively to the focused calculator while keeping the
  background calculator's edit buffer unpolluted, drops injected keys carrying
  a stale focus generation, and treats redundant switches to the already
  focused view as idempotent.
- **Stop entries and reserved hardware stop key:** both `ConfirmStop`
  (`ShellManager.RequestStop`) and the server's reserved `F12` hardware stop
  key cancel the focused calculator's gated job without disturbing the
  unfocused calculator, delivering `StopReported` (`accepted`) to the shell
  status bar.
- **Unresponsive-shell independence and server-drawn degradation:** when the
  shell stops reading `<sock>.shell` completely and the server's outbound ping
  queue toward the shell saturates (`pending_count >= 64`), injecting `F12`
  still cancels the focused calculator's pending job through the server's
  Priority-0 stop path without blocking on the shell. When the display server
  runs with `--trusted-bar` and periodic shell liveness probing
  (`--shell-ping-interval`), freezing the shell automatically illuminates the
  server's reserved-area `DegradedStop`/`DegradedSwitch` controls, dims the
  untrusted `Layer::Shell` bar in `kosmo-compositor`, and keeps hardware `F12`
  stop and `F10` switch operational (`desktop/kosmo/tests/trusted_presentation_vm.rs`;
  see [trusted presentation](../display/trusted-presentation.md)).

## Fault-injected lifecycle and `Layer::Trusted` boundary

The cross-process suite
[`desktop/kosmo/tests/shell_lifecycle_trusted.rs`](../../../desktop/kosmo/tests/shell_lifecycle_trusted.rs)
verifies four-state lifecycle presentation under fault injection and the
trusted-layer privilege boundary:

- **Virtual-clock `Session.Ping`/`Session.Pong` liveness checks:** the
  step-mode headless server control protocol
  ([display client and host transport](../display/client.md#step-mode-headless-server-binary))
  exposes `CMD_PING_SESSION = 8` with a 9-byte payload (8-byte little-endian
  `u64` peer ID plus a 1-byte `send` flag: `0` to query, `1` to send a new
  `Session.Ping`) returning `(found, sent, pending_count, oldest_age_ns)`.
  A fault-injectable client delays `CreateAppView` to hold `Starting`, commits
  its view and answers `Session.Ping` automatically with `Session.Pong` in
  `Running`, freezes its event loop while the server's virtual clock advances
  past `UNRESPONSIVE_TIMEOUT_NS` (`2_000_000_000` ns, 2 virtual seconds) so
  `ShellClient::report_liveness(app_id, false)` presents `Unresponsive` without
  closing the client session, and disconnects to emit `ViewDisappeared` and
  present `Exited`.
- **Non-blocking switch from an unresponsive foreground client:** while a
  frozen foreground client leaves pings unanswered, the shell switches to a
  healthy `kosmo-calc` instance via `ActivateView`, advancing `focus_gen` and
  allowing the calculator to accept input and evaluate jobs normally.
- **`Layer::Trusted` placement rejection:** calling
  `ShellClient::set_placement(ShellLayer::Trusted, ...)` returns
  `ShellError::Client(ClientError::CallRejected { status, detail })` with
  `PermissionDenied` (wire code `3`) and `detail = 0x0101` (`ShellSurface`
  interface ID), leaving the privileged shell session open and fully
  operational for subsequent commits and switches.

## Status-area view model and mock data source

[`desktop/shell/src/status_area.rs`](../../../desktop/shell/src/status_area.rs)
provides a deterministic status-area view model with three entries driven by an
injected pull-based [`StatusSource`](../../../desktop/shell/src/status_area.rs)
trait (and an in-memory FIFO `MockStatusSource`), using zero wall-clock reads
and zero background threads:

- **Clock (`ClockDisplay`):** `Unset` (`--:--`) or `Time { hour, minute }`
  formatted as `HH:MM`. Values with `hour >= 24` or `minute >= 60` are rejected
  with `StatusAreaError::InvalidClock` without mutating existing state.
- **Jobs (`JobsStatus`):** count of running jobs reported by the data source
  (`0` formatted as `idle`, `n > 0` formatted as `running(<n>)`).
- **Power placeholder (`PowerPlaceholder`):** `Unset` (`--`) or
  `Reading { percent, charging }` formatted as `<N>%` or `<N>%+`, displaying
  only source-provided values without estimating remaining runtime. Values with
  `percent > 100` are rejected with `StatusAreaError::InvalidPowerPercent`
  without mutating existing state.
- **Backward-compatible activation, poll bound, and serialization:**
  `StatusAreaState` starts inactive (`is_active() == false`) so cold-start
  output and scripts without status-area updates remain byte-for-byte
  unchanged. `ShellState::poll_status_source` (and its forwarding method on
  `ShellClient`) drains at most `MAX_STATUS_UPDATES_PER_POLL` (`64`) updates
  per call so a custom non-terminating `StatusSource` cannot loop forever, and
  uses partial-drain error semantics: prior valid updates remain applied, the
  first invalid update returns `Err(StatusAreaError)` without mutating state,
  and subsequent unpopped updates stay queued in `source`. After the first
  valid update via `ShellState::apply_status_update` / `poll_status_source`,
  `status_text()` appends `| <clock> jobs=<jobs> pwr=<power>` and `record()`
  emits `status_area clock=<clock> jobs=<jobs> power=<power>`.

## Bounded non-focus-stealing notification queue

[`desktop/shell/src/notifications.rs`](../../../desktop/shell/src/notifications.rs)
implements a bounded FIFO notification view model presented inside the existing
top `ShellLayer::Shell` `StatusBar` surface (creating no `Overlay` surface and
requiring zero changes to `display/` or `kosmo-wm`):

- **Fixed bounds and text sanitization:** queue capacity is fixed at
  `MAX_NOTIFICATION_QUEUE = 8`, with per-field UTF-8 byte limits
  `MAX_NOTICE_SOURCE_BYTES = 32`, `MAX_NOTICE_TITLE_BYTES = 64`, and
  `MAX_NOTICE_BODY_BYTES = 160`. `sanitize_notice_field` strips all Unicode
  control characters (`char::is_control()`) plus Unicode line and paragraph
  separators (`U+2028`/`U+2029`), and truncates strictly on UTF-8 character
  boundaries so single-line records cannot be broken or panic on multibyte
  input and narrow `320x24` status-bar renders remain bounded. The `source`
  field additionally strips whitespace (`char::is_whitespace()`) and `|` so
  `record_lines()` delimiter boundaries cannot be spoofed.
- **Overflow eviction and accounting invariants:** each `NotificationItem`
  receives a monotonic `id` starting at `1` and a caller-supplied `MonoTime`
  timestamp along with `NoticePriority` (`Info`, `Warning`, `Urgent`). Pushing
  when `len == 8` evicts the oldest front entry first, increments
  `dropped_count`, and reports `NoticePushOutcome { id, dropped_oldest }`,
  maintaining `len <= 8`, strictly increasing IDs, and
  `total_enqueued == len + dismissed_count + dropped_count`.
- **Explicit dismissal and status-bar presentation:** `dismiss_notification(id)`
  removes a matching entry, increments `dismissed_count`, and returns `true`;
  unknown or already-removed identifiers return `false` with zero state
  mutation. While non-empty, `status_text()` appends a compact summary
  (`| notice(<count>) #<latest_id> <title>`); once empty, the active notice
  segment is removed from `status_text()`, while `record()` retains
  `notifications count=<n> dropped=<d> dismissed=<m> total=<t>` (and one
  sanitized single-line `notice ...` entry per queued item) whenever
  `total_enqueued > 0`.
- **Non-focus-stealing verification:** pushing, overflowing, and dismissing
  notifications never mutates `active_view`, `active_session`, or `focus_gen`
  and never emits `ActivateView` or creates overlay surfaces. The cross-process
  suite
  [`desktop/kosmo/tests/shell_status_notifications.rs`](../../../desktop/kosmo/tests/shell_status_notifications.rs)
  verifies against `kosmo-server-headless` and a focused `kosmo-calc` client
  that status-area updates, overflowing notifications, and dismissals update
  composited status-bar pixels while preserving the calculator's focus `Stamp`,
  `focus_gen`, and subsequent `CMD_INJECT_INPUT` key routing.

## Interactive overlay menus and system dialogs

[`desktop/shell/src/overlay.rs`](../../../desktop/shell/src/overlay.rs) extends
`ShellClient` with interactive `ShellSurface` v2 `Overlay` surfaces clamped
strictly below `bar_y` (`origin.1.max(self.bar_y)`, never overlapping the
server's `Layer::Trusted` strip) and gated on `ShellManager` v2 (returning
`ShellError::ExtensionUnavailable` immediately when connected to a v1 server):

- **Auxiliary application view tracking:** secondary `Application` views
  appearing on a session that already owns a live `AppEntry` (such as an app's
  `Popup` or `Dialog`) are tracked as auxiliary views of that app in
  `ShellState` rather than creating duplicate entries; `ActiveViewChanged`
  pointing to an auxiliary view maps back to its owning application.
- **Shell context menu and 1-level `Switch App` submenu:**
  `ShellState::command_states(profile)` and `ShellState::menu_model(profile)`
  compute enabled, checked, and active-keymap shortcut state for shell actions
  (`Switch App` 1-level submenu listing tracked applications, `Stop Active App`,
  and `About...`). `ShellClient::open_context_menu` and
  `ShellClient::step_context_menu` render `Menu`, `Submenu`, `MenuRow`, and
  `Separator` onto a `ShellSurfaceRole::Overlay` surface (`ShellLayer::Overlay`),
  validating the live `(server_epoch, state.focus_gen())` against the captured
  `MenuTarget` on `poll_events` (`ActiveViewChanged`) and `execute_selected`,
  rejecting vanished switch targets with `MenuExecError::NotExecutable`, and
  issuing `ActivateView`, `RequestStop`, or `open_system_dialog` (`About...`)
  on execution.
- **Capability-gated advisory system modal dialog:**
  `ShellClient::open_system_dialog` creates a `ShellSurfaceRole::Overlay`
  surface clamped below `bar_y`, registers a shell-privileged
  `SurfaceRole::Overlay` in `SurfaceManager` to mint a sealed `SystemDialogCap`,
  renders `Dialog::system(&cap, ...)` (`Role::AlertDialog`), drives its
  **in-process `kosmo-ui` `FocusManager` modal focus trap** (`OK` / `Close`
  with wrapping Tab navigation, returning `ShellDialogStep::Confirmed` or
  `Dismissed`) via `ShellClient::dispatch_dialog_key`, and destroys the overlay
  and revokes the capability on close (`ShellClient::close_system_dialog`).
  Trusted-path system dialogs (`Layer::Trusted`) remain planned.
- **Verification:** Six cross-process VM scripts in
  [`desktop/kosmo/tests/menus_dialogs_vm.rs`](../../../desktop/kosmo/tests/menus_dialogs_vm.rs)
  (paired with checked-in `.record` and `.pixels` fixtures under
  `desktop/kosmo/tests/data/`, each run twice over fresh `kosmo-server-headless`
  processes) and the end-to-end call-relation suite
  [`desktop/kosmo/tests/menus_dialogs_call_relations.rs`](../../../desktop/kosmo/tests/menus_dialogs_call_relations.rs)
  verify Calculator and Shell context menus, 1-level submenus, modal dialogs,
  `bar_y` clamping, focus-generation menu closing, `Role::AlertDialog`,
  unobstructed `Layer::Trusted` strips, and 12 framework/controls probes
  alongside all 10 `kosmo-shell::*` probes.
- **Disabled commands and the selected row:** a row of a shell menu or of the
  shell palette shows [the reason of a disabled
  command](../framework/controls.md#menus-submenus-and-modal-dialogs) when its
  `CommandState` has one; the shell's own commands have none. A selected row is
  scrolled whole into view: in a menu by its layout, and in the palette by an
  estimate of one line for each text and, when the layout then cuts the option
  off, by the layout. A palette that the user scrolls with `PageUp` or
  `PageDown` stays there until the selection, the query, the contrast or the
  font size changes.
  Tests: `overlay::tests` in
  [`desktop/shell/src/overlay.rs`](../../../desktop/shell/src/overlay.rs).

- **Logical output management via Shell Command Palette:** `ShellClient`
  automatically binds `InterfaceId::Output` v1 on v2 connect and reconnect,
  maintaining live logical outputs in `ShellState::outputs` (`ShellOutputEntry`,
  bounded by `MAX_LOGICAL_OUTPUTS = 4`). `ShellState::command_states` and
  `ShellState::palette_commands` append `ADD_LOGICAL_OUTPUT`
  (`shell.AddLogicalOutput`, `"Add Logical Output"`, enabled while
  `outputs.len() < 4`, placing the new output at `x = max(o.x + o.logical_width), y = 0`
  with primary dimensions, `Normal`, `1/1`) and `REMOVE_LOGICAL_OUTPUT`
  (`shell.RemoveLogicalOutput`, `"Remove Logical Output"`, enabled while a
  removable `output_id != 0` exists, removing the highest removable ID) while
  keeping `menu_model` unchanged. Executing either command invokes
  `ShellClient::execute_output_command` (probed via
  `kosmo-shell::execute_output_command`) -> `ClientSession::{add,remove}_logical_output`,
  verified end-to-end by `shell-palette-add-remove-output.script` and
  `shell-palette-output-limit-and-migration.script` in
  `desktop/kosmo/tests/palette_vm.rs` and by
  `desktop/kosmo/tests/logical_outputs_call_relations.rs`.

## Display-server crash recovery

[`ShellClient::reconnect`](../../../desktop/shell/src/runtime.rs) recovers the
privileged shell session after a display-server crash and respawn using
`kosmo-client`'s `ReconnectLoop`:

- Reconnects over the privileged shell endpoint with a strictly newer server
  `Welcome.epoch`, carrying forward a non-regressing `next_id`, returning
  `ShellError::ExtensionUnavailable` if the restarted endpoint omits
  `ShellManager`, re-binding `ShellManager`, recreating the status-bar
  `Surface` and `ShellSurface`, restoring placement at the preserved `bar_y`
  offset (for example `y = 24` directly below the server-reserved trusted
  strip), allocating a fresh two-buffer `Rgba8Premul` pool (unmapping the
  previous epoch's SHM pool), and immediately rendering and committing the
  status bar.
- [`ShellState::on_server_reconnected`](../../../desktop/shell/src/model.rs)
  preserves tracked application keys, `status_area`, `notifications`,
  `panel_mode`, and dimensions while clearing stale previous-epoch `view_id`,
  `session_id`, and `focus_gen` and returning non-`Exited` entries to
  `Starting` until rebuilt views re-appear on the new epoch.
- The cross-process scripted suite
  [`desktop/kosmo/tests/reconnect_vm.rs`](../../../desktop/kosmo/tests/reconnect_vm.rs)
  executes two scripts under `desktop/kosmo/tests/scripts/` twice each across
  independent server process lineages against committed `.record` and `.pixels`
  fixtures (`desktop/kosmo/tests/data/reconnect-*.{record,pixels}`):
  1. `reconnect-calc-shell-recovery.script`: shell (`bar_y = 24`) plus two
     calculators survive `SIGKILL` (epoch `1 -> 2`), verifying that the
     server-owned reserved strip (`0..24`) restores fail-closed `StatusUnknown`
     and then `StatusNormal` (matching the pure-state reference strip with zero
     client connections and zero client pixels below `y = 24`) strictly before
     any client reconnects, that the rebuilt full frame matches pre-kill pixels
     byte for byte, and that menu switching and typing continue on epoch `2`.
  2. `reconnect-mid-job-and-multi-kill.script`: shell plus a gated-job
     calculator survive a mid-job `SIGKILL` (epoch `1 -> 2`), finish the
     running job on epoch `2`, and survive a second `SIGKILL` (epoch `2 -> 3`)
     with a byte-identical full-frame redraw.

## Call-relation probes and verification

`kosmo-shell` defines a default-off feature
`call-probes = ["kosmo-sdk/call-probes"]` (zero new internal dependency edges;
zero probe code in ordinary builds) that records 11 entries through
`kosmo_sdk::kosmo_testkit::probe!`:

| Probe | Entry |
| --- | --- |
| `kosmo-shell::connect` | `ShellClient::connect` |
| `kosmo-shell::poll_events` | `ShellClient::poll_events` |
| `kosmo-shell::render_and_commit` | `ShellClient::render_and_commit` |
| `kosmo-shell::render` | `ShellRenderer::render` |
| `kosmo-shell::apply_extension_event` | `ShellState::apply_extension_event` |
| `kosmo-shell::activate_app` | `ShellClient::activate_app` |
| `kosmo-shell::request_stop` | `ShellClient::request_stop` |
| `kosmo-shell::set_placement` | `ShellClient::set_placement` |
| `kosmo-shell::handle_action` | `ShellState::handle_action` |
| `kosmo-shell::report_liveness` | `ShellState::report_liveness` |
| `kosmo-shell::execute_output_command` | `ShellClient::execute_output_command` |

The single-test binary
[`desktop/kosmo/tests/desktop_call_relations.rs`](../../../desktop/kosmo/tests/desktop_call_relations.rs)
(gated on `#![cfg(all(feature = "test-hooks", feature = "call-probes"))]`)
asserts that all 10 probes are absent before the run, drives a real
cross-process `kosmo-server-headless` + `ShellClient` + two `kosmo-calc` +
fault-client scenario exercising switching (`dispatch_action` and
`activate_app`), non-trusted stop with `StopReported`, virtual-clock
`CMD_PING_SESSION` liveness timeout (`report_liveness`), and `Layer::Trusted`
rejection (`set_placement`), and asserts that the recorded `"kosmo-shell::*"`
probes match all 10 entries exactly. See
[call probes](../../../CONTRIBUTING.md#call-probes) for the repository-wide
probe rules.

## Using it and verification commands

Run the `kosmo-shell` unit tests, doctest, and cross-process headless scripts
from the repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-shell
```

Run the cross-process switching, stop, lifecycle fault-injection,
`Layer::Trusted` denial, status-area/notification non-focus-stealing, and
desktop call-relation suites with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo \
  --features call-probes,test-hooks \
  --test shell_switch_stop \
  --test shell_lifecycle_trusted \
  --test shell_status_notifications \
  --test trusted_presentation_vm \
  --test reconnect_vm \
  --test menus_dialogs_vm \
  --test menus_dialogs_call_relations \
  --test palette_vm \
  --test palette_call_relations \
  --test logical_outputs_call_relations \
  --test desktop_call_relations
```

The integration test
[`desktop/shell/tests/d3_shell_scripts.rs`](../../../desktop/shell/tests/d3_shell_scripts.rs)
drives five checked-in scripts under `desktop/shell/tests/scripts/` against
fresh step-mode `kosmo-server-headless` child processes (`<sock>` for
application clients and `<sock>.shell` for `ShellClient<HostClientTransport>`),
stepping strictly by completion condition with zero sleeps:

1. `first-screen-launch.script`: verifies cold-start empty status bar,
   application launch (`Starting`), and first-frame fullscreen takeover
   (`Running`).
2. `multi-app-switch.script`: verifies launching two applications, fullscreen
   takeover, and switching back and forth via `ShellManager.ActivateView` with
   advancing `focus_gen`.
3. `lifecycle-transitions.script`: verifies all four lifecycle presentation
   states (`Starting`, `Running`, `Unresponsive`, and disconnect
   `ViewDisappeared` to `Exited` fallback).
4. `status-area-updates.script`: verifies mock-source updates for clock,
   running jobs, and power placeholder entries from inactive cold start through
   full status-area presentation.
5. `notifications-lifecycle.script`: verifies bounded queue (`K = 8`) overflow
   eviction, non-focus-stealing delivery while an application is focused, and
   explicit dismissal back to an empty queue.

Each script runs twice in two independent fresh server processes and asserts
byte-for-byte agreement between both runs and the checked-in view model records
and server-composited `xrgb8888` scanout SHA-256 digests under
`desktop/shell/tests/data/`, distinct digests across visual checkpoints, and
zero shell-extension events leaked into `ClientEvent`.

## Limits

- The home screen, application launcher, live status-area data sources, the
  application notification protocol, trusted-path system dialogs
  (`Layer::Trusted`), explicit unsaved-content close handling, and
  device-side supervisor lifecycle integration remain `planned`. Interactive
  shell overlay context menus, command palettes (`ShellClient::open_command_palette`,
  `ShellState::palette_model`, `ShellPaletteStep`), in-application appearance
  switching (`ToggleHighContrast`, `CycleFontTier`, dynamic
  `Tokens::for_appearance`, and `status_bar_height_for_appearance` with zero
  overflow), capability-gated advisory system dialogs (`Dialog::system` /
  `Role::AlertDialog` on `ShellSurface` v2 `Overlay` with a `kosmo-ui`
  `FocusManager` modal focus trap), and server-side `ShellSurface` overlay
  keyboard focus routing (`ShellManager.FocusView`, `Seat`/`Keyboard` event
  delivery, popup/dialog isolation while focused, and opener restoration via
  `effective_focus_for_view`) work, and server-drawn trusted presentation of
  reserved status and degraded stop/switch controls is delivered in
  [trusted presentation](../display/trusted-presentation.md).
