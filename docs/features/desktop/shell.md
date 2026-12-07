# Graphical shell (`kosmo-shell`)

The library `kosmo-shell` in layer S0 of the `desktop/` workspace is the
graphical shell skeleton of kosmo. It connects to the display server as the
single privileged shell client, renders a deterministic top status bar, tracks
application launch and lifecycle presentation states, and switches active
application views through the display protocol's privileged shell extension.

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

- `ShellClient<T: ClientTransport>` connects over any `ClientTransport`,
  verifies that `Session.Welcome` advertises `ShellManager` (`0x0100`) —
  returning `ShellError::ExtensionUnavailable` on unprivileged sessions — binds
  `ShellManager`, creates a `Surface` and a `ShellSurface` (`0x0101`) with role
  `ShellSurfaceRole::StatusBar`, and places it on `ShellLayer::Shell` in the
  top strip reserved by [`FullscreenPolicy`](../display/wm.md).
- Shell-extension events (`ShellExtensionEvent`) are drained directly from
  `ClientSession::pop_shell_event` and applied to `ShellState`, keeping them
  completely isolated from `ClientEvent` and `kosmo-backend-display`.
- Status-bar frames are laid out and rasterized on the CPU through `kosmo-ui`,
  `kosmo-controls` (`Stack`, `Label`), `kosmo-text` (the two bundled fonts),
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
  monotonic `focus_gen`; `mark_unresponsive` transitions `Running` to
  `Unresponsive`; `ViewDisappeared` clears `view_id` and transitions to
  `Exited`, allowing the shell to present fallback or return to ready.
  `ShellViewRole::Shell` appearances are ignored for the application list.
- **Deterministic records and styling:** `ShellState::record` emits a canonical
  multi-line view model record (`surface`, `active`, `status`, `apps`, and
  per-app entries in sorted key order), and `ShellRenderer` pairs each dominant
  `StatusPresentation` (`Empty`, `Starting`, `Running`, `Unresponsive`,
  `Exited`) with a distinct opaque status-bar palette and `kosmo-controls`
  label text.

## Using it and headless script verification

Run the unit tests, doctest, and cross-process headless scripts from the
repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-shell
```

The integration test
[`desktop/shell/tests/d3_shell_scripts.rs`](../../../desktop/shell/tests/d3_shell_scripts.rs)
drives three checked-in scripts under `desktop/shell/tests/scripts/` against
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

Each script runs twice in two independent fresh server processes and asserts
byte-for-byte agreement between both runs and the checked-in view model records
and server-composited `xrgb8888` scanout SHA-256 digests under
`desktop/shell/tests/data/`, distinct digests across visual checkpoints, and
zero shell-extension events leaked into `ClientEvent`.

## Limits

- The home screen, application launcher, interactive switch and stop UI
  entries, status-area data sources, notifications, system dialogs, fault
  injection flows, and device supervisor lifecycle integration remain
  `planned`.
