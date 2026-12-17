# Scope

This page describes the complete target scope of kosmo: what it will provide,
which other parts of casξ it builds on, and the status of each capability.
Parts of sixteen capabilities work so far: the one-line editing structure of
math input, its conversion into the text that kalyx reads and the formula
editing control; exact results, shown as one line of text by the result
view; labels, lists, scroll views and stacks of the basic controls; the job
layer, which runs computations with kalyx as versioned jobs on the host, and
the framework core, with its control tree, rounds of the event loop, result
slots and timers; display lists and their rasterization on the CPU, and the
shaping, line breaking and glyph cache of text in the two bundled fonts,
checked against pixel goldens; the framework's focus check, dispatch of
commands and minimal key map; the Scratchpad's history and reuse of
subexpressions; the line-mode terminal of the `kosmo` program, which
computes one line at a time through the Scratchpad on a host computer; the
SDK crate, which so far re-exports the framework's libraries, its headless
and display server backends, the display client library and, for tests, its
test support; the one-line calculator, the
first application of the framework, on its headless and display server backends;
the display protocol (including the privileged shell extension), display server,
headless and nested host backends, replaceable fullscreen window policy, and
graphical shell (with non-trusted switch and stop entries, host-model
four-state application lifecycle presentation, mock-backed status area, and
bounded notification queue); and the view tree, focus routing, surface/buffer lifecycle, clipboard
mediation, trusted indicator, screenshot authorization pure cores, final-frame
trusted presentation (with pre-generated pure-MIT bitmaps, stuck-shell
degradation controls, and the default-off test-build capture harness) of the
display server. Every other capability has the status `planned`.

| Status | Meaning |
| --- | --- |
| `planned` | Described on this page; nothing is implemented |
| `partial` | Part of the capability works and is tested; its feature documents state which part |
| `implemented` | The capability works and is tested as its feature documents describe |

A change that delivers a feature document under `docs/features/` sets the
matching row to `partial` and links the document from it. A row can link
several feature documents, and it becomes `implemented` only when the whole
capability works and is tested as its feature documents describe.

## Responsibilities

kosmo is the desktop environment of krepi and the GUI framework for its
desktop applications. It has four parts and a compatibility layer: the display
protocol and the display server; the framework and its SDK; the desktop
environment and system interface, that is, the shell and the system screens;
the first-party applications; and display compatibility for Linux desktop
programs. Formula editing, typesetting, result display, the Scratchpad and
document regions are controls of the framework or applications built on it.
kosmo will have its own framework core and controls, built on Rust
building-block crates for text, rasterization, accessibility and
localization, and its own display protocol, built on krepi's capabilities and
IPC. Its shell is the graphical shell of the desktop environment; the command
shell and terminal devices run on krepi.

kosmo builds on these other parts of casξ:

- **kalyx**, the computer algebra library, will parse and compute mathematics.
- **krepi**, the operating system, will provide:
  - the kernel, shared buffers and IPC;
  - the display and input drivers. They will offer kosmo's display server a
    display device service (output enumeration, scan-out buffers, atomic
    commits, completion and vblank events) and an input device service
    (normalized input events and device descriptions), and they will carry
    out mode setting and scan-out. The input driver will recognize the long
    press of the reserved stop key and pass it straight to krepi's
    supervisor;
  - the supervisor, with application registration and lifecycle;
  - the document service (documents, problems, versioned values and their
    dependencies), the job service, language runtimes such as Python as
    separate worker programs, storage, and power with the backlight mechanism
    and automatic sleep;
  - the enforcement of usage restrictions at every service entry;
  - the mechanisms for Linux compatibility;
  - the sysroot, the platform SDK, installation on the device and the joint
    tests on the device.

  kosmo's display server is the only user of the input device service.
  Besides it, only krepi's minimal recovery client may use the display device
  service; that client shows only pre-rendered images and status codes, takes
  no input and does no layout. kosmo does not depend on krepi's crates: kosmo
  will define the device, client transport, job and document ports, and krepi
  will implement them and build kosmo's programs for the device.
- The mathematics of plots and geometric constructions will come from kalyx.
  The plotting application kamp, the dynamic geometry application kyklo and
  the formal workbench krino, which checks proofs, will build their interfaces
  on kosmo's framework. The framework will provide the coordinate plane, the
  code editor, the diagnostics and goal views and the region protocol that
  they use.

## Target scope by capability

The capabilities are grouped by the parts of kosmo. Every table has the same
columns.

### Display protocol and display server

| Capability | What kosmo will provide | Builds on | Status |
| --- | --- | --- | --- |
| Display protocol | kosmo's own protocol between applications and the display server, built on krepi's capabilities and IPC. A session is a capability whose identity comes from the kernel, and privileged roles are granted one at a time. The protocol covers surfaces and buffers; views and embedding slots that place one client's surface inside another's; input events with focus generations; the clipboard; restricted canvases; outputs and presentation feedback; screenshot authorization; the trusted indicator area; reconnection after a restart of the display server; version negotiation and errors. A privileged extension is granted only to the shell's session. A table maps every protocol object to its nearest Wayland counterpart. The first protocol version is provisional. The [display protocol](features/display/proto.md) v0 (provisional) codec, bounded wire format (`MAX_FRAME = 512` B on `Session` v1 and `MAX_FRAME_V2 = 8_192` B on `Session` v2+), per-object version negotiation with v1 peer compatibility, 15-code wire error model, session state validator, 11 active core interfaces (`1..=6` baseline and `12..=16` compatible v2 additions: `Popup`, `Clipboard`, `Output`, `FrameCredit`, `PresentationFeedback`), 6 reserved core slots (`7..=11` message skeletons and `17` `Capture`), privileged shell extension v1/v2 (`ShellManager` `0x0100`, `ShellSurface` `0x0101`, 20 distinct opcodes), 36-requirement conformance suite (`1..=18` baseline v1 verified against both loopback and `kosmo-server`, `19..=30` compatible v2 and shell-v2, and `31..=36` reconnect and epoch rules), and 1-to-1 19-row Wayland comparison table work across `kosmo-proto`, `kosmo-proto-conformance`, `kosmo-server`, and `kosmo-client`, and the [display client and host transport](features/display/client.md) library (`kosmo-client`) provides the six-method `ClientTransport` port, in-process channel and Unix-socket/shared-memory host transports, stateful `ClientSession` with v2 `Popup`/`Dialog`/`AppView.AckConfigure`, v1/v2 shell-extension controls, `Session.Lost` handoff, and isolated shell-extension event delivery, deterministic `ReconnectPolicy`/`ReconnectLoop` (strictly advancing epochs, bounded backoff and restarts, non-regressing client IDs), and 10-requirement client transport conformance suite. Live server and client runtime handling for clipboard and dynamic output objects, active embedding/pointer/touch/input-method/capture runtime objects, device supervisor restart orchestration, and freezing v0 remain planned | krepi capabilities, IPC and shared buffers | `partial` |
| Compositing and screen output | Compositing with damage regions, frame scheduling and presentation feedback; output management for resolution, orientation, pixel format and refresh, with the policy for mode, rotation, brightness and turning the screen off, and panel power; the pointer cursor; memory quotas per client and fairness under load; recovery after a crash of the display server, with clients reconnecting; headless and nested backends for hosts. The display server holds krepi's display device service: krepi's display driver allocates the scan-out buffers and carries out mode setting and scan-out, and the backlight mechanism and automatic sleep belong to krepi. [Software compositing](features/display/compositor.md) works as a library: pure-integer damage-region compositing over the view tree's scene, private `Rgba8Premul` backing copies sealed by copy-on-latch (opaque-black default for application views and transparent `[0, 0, 0, 0]` initialization for popup and shell view kinds), dither-free scan-out format conversion across all four pixel formats with 13 pixel goldens, and per-output frame budget and drop-frame state. The [display server](features/display/server.md) assembly (`kosmo-server`) and its headless backend (`kosmo-server-headless`) work with the single-threaded 4-priority event loop, per-output frame scheduling across vblank-, completion-, and timer-paced modes, per-client bounded `FrameCredit` pacing with zero-credit backpressure and urgent input-response priority, one-to-one `PresentationFeedback` (`Presented` / `Discarded`) delivery with host-safe hardware flags, bounded monotonic [server trace points](features/display/server.md#server-trace-points) (`server.input_route`, `server.composite_submit`, `server.presentation_feedback`), equality-only protocol epoch adoption with `Session.Lost` broadcast (`emit_session_lost` / `broadcast_session_lost`, `CMD_EMIT_LOST`) and trusted-strip restoration before client reconnect, per-session quotas, per-client bounded queues with round-robin delay-bound fairness, five-group flood rejection under non-blocking overflow, killed-client mapping/metadata/memory reclamation, non-blocking device/transport/stop ports, minimal frame-buffer subset degraded modes, scan-out handover recovery, the server end of the host Unix-socket and shared-memory transport, and the step-mode headless server binary ([display client and host transport](features/display/client.md#step-mode-headless-server-binary)). The [nested host display backend](features/display/host-backend.md) (`kosmo-server-host`) works with its internal `HostWindow` boundary, deterministic `StandInWindow` port conformance, physical keycode translation, integer nearest-neighbor scaling, two-thread `winit` + `softbuffer` runtime, and runnable CLI launcher on Linux (X11) and macOS. Output rotation, pointer cursor, device supervisor restart integration and product screens remain planned | krepi display device service, shared buffers | `partial` |
| Trusted screen areas, focus and clipboard | The parts of the display server that no application can fool, each written as a small pure state machine: the view tree and stacking order; focus routing and focus generations; the lifecycle of surfaces and buffers; a trusted indicator area and the stop and switch entries, which the display server draws itself and no application can draw over; clipboard mediation and screenshot authorization. A written threat model of the GUI states what they protect against. The [view tree](features/display/view-tree.md) (`kosmo-scene`, integrated into `kosmo-server` and `kosmo-compositor`) enforces per-output reserved areas without clipping (verified by a fixed-seed property suite), role-checked `Shell` multi-layer placement (`Background`, `Shell`, `Overlay`) and visibility toggling, `Overlay` popups and submenus with parent bounds and cascade dismissal, dynamic logical outputs (`AddOutput`/`RemoveOutput`) with deterministic safe-area migration and per-output empty `Layer::Trusted`, and read-only scene, hit-test and occlusion queries. [Focus routing](features/display/focus.md) (`kosmo-focus`, integrated into `kosmo-server`) keeps the holder and non-wrapping focus generation, synthetic releases, `Leave` and `Enter`, holder-only stamped key routing, foreground session and reserved key table (including immediate stop decisions), privileged generation-checked shell focus transfers (`ShellFocusTransfer`), and popup registration with one-step focus restoration to the nearest surviving ancestor (preserving the `u64::MAX` no-holder invariant), verified by bounded exhaustive frozen vectors. The [surface and buffer lifecycle](features/display/surface.md) also works as a library: client sessions with per-session quotas (including private copy bytes), surface roles (`NoRole`, `AppView`, `RoleLost`), buffer states (`Writable`, `Committed`, `Reading`), unread commit superseding with damage merging, copy-on-latch sealing and fault teardown. [Clipboard mediation](features/display/clipboard.md) also works as a library (`kosmo-clipboard`): eager immutable snapshot sealing on copy, focus and fresh-serial gating, bounded type validation and negotiation, monotonic non-wrapping versions, atomic provider quota accounting, bounded pending reads, provider-exit snapshot survival, live-owner revocation without occupancy probing and bidirectional restricted-mode clearing. The [trusted indicator](features/display/indicator.md) pure core (`kosmo-indicator`) projects server-trusted policy, active-capture, foreground-owner, shell-health, and verification-key state deterministically into bounded per-output draw plans with fail-closed `Unknown` semantics and zero pixel or bitmap dependencies, and the [screenshot authorization](features/display/capture.md) pure core (`kosmo-capture`) enforces release-build zero grantable roles, `MonoTime`-bounded grants and scope checks, sorted uncapturable surface masking, active-capture indicator coupling, and session cleanup, each verified with bounded exhaustive frozen vectors. Final-frame [trusted presentation](features/display/trusted-presentation.md) in `kosmo-server` (`display/server/src/trusted_presentation.rs`) and its default-off `test-capture` outer capture harness (`display/server/src/capture_gate.rs`, zero grantable roles and zero capture entrypoints in ordinary and release builds) work with 27 pre-generated pure-MIT `.px` bitmaps verified by `cargo xtask trusted-assets --verify`, nine `kosmo-server` pixel goldens (six trusted-presentation plus three transparent popup/dialog/shell-overlay compositing goldens), verification-key (`F11`) ownership reveal, fail-closed `PolicyDisconnected -> StatusUnknown`, stuck-shell periodic-ping degradation (tier A reserved controls plus tier B `kosmo-compositor` shell-layer dimming, `F12` stop, and `F10` switch), 64-seed × 200-step random-sequence pixel invariance, reproducible cross-process scripts, and `xtask` layout rules forbidding text or rendering crates in `display/`. Outer server wiring for `Popup`, `Dialog`, `ShellSurface` v2 visibility/layer/focus transfers, hard-killed shell survival with intact application views, and bounded exhaustive activation credential freshness (`display/server/src/activation.rs`) also work in `kosmo-server`; outer server wiring for dynamic logical outputs, the outer clipboard mediator, and live restricted-mode policy delivery remain planned | krepi capabilities | `partial` |
| Keyboard and key maps | kosmo's display server, the only user of krepi's input device service, turns key presses and releases into key events: key maps with several layers, modifier keys and combinations, key repeat and long press, timed by an injected clock. Every key event carries both the physical key and its meaning and goes to the view in focus. Global keys and the stop key: a short press goes through the display server and cancels the jobs in focus; a long press of the reserved stop key is recognized by krepi's input driver and reaches krepi's supervisor even when the display server does not respond. Debouncing belongs to krepi's driver or the keyboard controller. The [display server](features/display/server.md#input-pipeline-and-key-maps) delivers the multi-instance input pipeline, multi-layer key maps, `HOST_US` host key map, server-clock repeat and long press, and Priority-0 stop/global key routing (`kosmo-server`), verified on the headless backend (`kosmo-server-headless`). Hardware input drivers belong to krepi, and the product keyboards have not been chosen | krepi input device service | `partial` |

### Framework and SDK

| Capability | What kosmo will provide | Builds on | Status |
| --- | --- | --- | --- |
| Framework runtime and application model | kosmo's own framework core: a tree of controls with fixed passes; state with versioned result slots; a single-threaded event loop with an injected clock; layout; commands and actions; undo; themes and styles; animation timing; an accessibility tree with test queries; localization; the application side of the clipboard; several surfaces, overlays and hosted regions with the region protocol; the application model and lifecycle; clients of the job and document services; queries of the current usage policy; and accounting of GUI caches apart from computation memory. The client of the job service works as the job layer, with a protocol stub on the host that runs jobs with kalyx: [job layer](features/framework/job-layer.md). The framework core works on a host: the control tree with its view rebuild, the event, update, view, layout, drawing and accessibility passes of a round with the time passed in (`Out::time()` / `Context::time()`), versioned result slots, generic time-grouped local undo (`UndoStack` with `kosmo-ui::undo` / `kosmo-ui::redo` call probes), unified deterministic animation and frame scheduling (`FrameClock`, `Shell::step_frame_round`, idle zero-frame behavior, animation coalescing, discard/overrun throttling, unpaced fallback on v1 peers, partial-vs-full redraw pixel identity, and `kosmo-ui::frame_clock` / `kosmo-ui::request_frame` call probes), timers, hit testing, two-level `EffectiveGen` (`Epoch`, `FocusGen`, `RegionGen`) with held-key synthetic release and `SurfaceLost`/`SurfaceClosed` focus/layout/redraw/accessibility cleanup, framework multi-surface orchestration (`SurfaceManager` for anchored `Popup`, `Dialog`, and `Overlay` positioning, output clamping, cascade closure, and `Overlay`-above-`Dialog` stacking), and the shell, which runs rounds through the extended ten-trait [platform interface](features/framework/platform-interface.md) (handling `Frame` and `PresentationFeedback` while ignoring `CapsChanged`; eager-snapshot `ClipboardPort`, auxiliary surface roles up to `MAX_SURFACES = 8`, `SurfaceLost` and `CapsChanged` work on the headless backend; application-side clipboard, hosted regions, and device-side lifecycle remain planned) and presents frames: [framework runtime](features/framework/runtime.md). Layout with rows, columns, weighted grids (with the `kosmo-ui::grid` call probe), flex containers, token-derived fixed-height containers, painted bands and frames, scroll containers and baseline alignment, which lays out again only what changed, together with in-application `Appearance` design token tables (`ContrastMode` standard and high-contrast themes × four `FontTier` scales, WCAG 2.2 contrast verification, and 22 tokens), work and are checked against layout tree and pixel goldens and fixed-seed property tests: [layout](features/framework/layout.md). Static compiled-in shell UI localization (`en`, `de`, and deterministic `qps-ploc` pseudo-localization, strict catalog validation, compiled 5-key `LocaleData`, external-file rejection, and math non-localization invariance) works with zero external dependencies: [localization](features/framework/localization.md). The accessibility tree of each surface, with AccessKit's nodes, which rounds push to the platform as tree updates, and the test queries that find its nodes by role and name work on a host, without a connection to assistive technology: [accessibility](features/framework/accessibility.md) | kosmo display protocol; krepi job and document services on the device | `partial` |
| Rendering, text and fonts | Display lists and update regions; software rasterization on the CPU; text shaping, line breaking and bidirectional text; bundled fonts with glyph caches, two interface fonts first and a math font later; image decoding and encoding; the same output on every host. Text and rasterization come from Rust building-block crates behind kosmo's own interfaces, and fonts are unmodified OFL-1.1 font files. Display lists, the renderer interface and rasterization on the CPU with vello_cpu, with the four pixel formats (`Rgba8Premul` as the canonical alpha-capable format alongside `Xrgb8888`, `Rgb565` and `Argb8888Premul`), buffer descriptions and damage regions that the display server shares, work and are checked against 11 pixel goldens (6 opaque command goldens plus 5 premultiplied-alpha and format-conversion goldens): [rendering](features/framework/rendering.md). The two interface fonts, Fira Sans and Fira Mono, with their asset manifest, the shaping and line breaking of paragraphs in them with parley, from left to right and without fallback, and the glyph cache of their coverage masks work and are checked against pixel goldens and against the characters of the interface strings: [text](features/framework/text.md) | Rust building-block crates | `partial` |
| Controls | The framework's controls: labels, lists, scrolling and other basic controls; text fields; menus, dialogs, pop-ups and a command palette; sliders and numeric controls; a table grid; a coordinate plane with versioned viewports; a code editor with highlighting and diagnostics; terminal emulation; a job output view with bounded output; a stop control that shows the state of its job; diagnostics and proof-goal views; a host for restricted canvases. kosmo's own applications use the same controls as any other application. Twelve basic controls work — labels, lists with their items, scroll views, stacks, grids, flex containers, fixed-height boxes, buttons (standard, default, cancel, disabled and focused states), horizontal and vertical separators, group boxes and determinate/indeterminate progress indicators — consuming semantic design tokens with zero raw color/size literals enforced by `xtask` and verified by 24 goldens, accessibility snapshots and a 16-cell font-tier × container overflow-free matrix: [controls](features/framework/controls.md) | kosmo framework runtime | `partial` |
| Math input and formula editing | An editing structure kept apart from the semantic expressions of the CAS, so that incomplete input such as `1/□` can exist and simplification never changes the structure or the cursor you are editing; conversion of the editing structure into expressions; one-line input first, then two-dimensional editing with fractions, radicals, subscripts and superscripts; matrix and vector entry. The editing structure and the formula editing controls do not depend on the CAS and are open to other applications; only the kalyx adapter crate depends on kalyx. The editing structure of one-line input (including atomic `EditState` capture and `EditBuffer::restore` for local undo/redo with monotonic source versions and identities) and its conversion into kalyx's input text work, and so does the one-line formula editing control, which shows the holes and the cursor of a line and turns key presses into edits: [one-line editing](features/math/one-line-editing.md), [formula conversion](features/math/formula-conversion.md), [controls](features/framework/controls.md#the-formula-editing-control) | kalyx | `partial` |
| Result display | Typeset results in exact or approximate form; scientific and engineering notation; angle, number base and display modes stated explicitly; every result tagged with the source, environment and settings versions it was computed from. Exact results work as one line of text, with their source and settings versions, shown as current or stale by the result view: [controls](features/framework/controls.md#the-result-view) | kalyx, krepi job service | `partial` |
| Focus, navigation and commands | Several independently focused regions on a page; semantic commands such as evaluate selection, cancel job, zoom viewport, run program and check proof, delivered to the focused region; a background page never takes the current input; a global stop and switch entry; shared selection, clipboard and undo. Two-level focus (`EffectiveGen` synthesizing window `(Epoch, FocusGen)` and monotonic non-wrapping `RegionGen`, held-key synthetic release and suppression, same-round tail-key dropping, and `SurfaceLost`/`SurfaceClosed` cleanup with parent-chain focus return), `FocusTree` / `FocusManager` multi-region and multi-page focus restoration with fallback and subtree permission-filtered focus chains (isolating background pages), Tab order (`tab_index`, preorder tie-break, `ScopeWrap`, `NavPolicy`), pure-integer `i128` four-way spatial navigation, and keyboard reachability across `MINIMAL_KEY_MAP`, `FOCUS_NAV_BINDINGS`, `OVERLAY_BINDINGS`, and calculator commands work and are verified by fixed-seed random navigation and bounded exhaustive frozen vectors (`framework/ui/tests/vectors/two_level_focus_exhaustive.tsv`); user-remappable key maps and shared cross-region selection/clipboard remain planned: [framework runtime](features/framework/runtime.md) | kosmo display server (focus routing), krepi job service | `partial` |
| SDK and client libraries | An SDK crate for applications that at first only re-exports the framework, is marked unstable and is not published; project templates, developer documentation and developer tools; the client library of the display protocol with its conformance tests; a C interface to the client library, with bindings for other languages such as Go. Until version 1.0, applications use the framework only through its Rust API. The [display client](features/display/client.md) library (`kosmo-client`, including v2 `Popup`/`Dialog`/shell-extension v2 controls and `ReconnectPolicy`/`ReconnectLoop` outside the unchanged six-method `ClientTransport` trait with zero external dependencies) and the [display server backend](features/framework/display-backend.md) (`kosmo-backend-display`, implementing all ten traits with end-to-end `Popup`, `Dialog`, shell-role `Overlay`, and `DisplayBackend::reconnect()` with `SurfaceLost` rebuild, leaving three remaining tracked `Unsupported` placeholders for clipboard and dynamic outputs) work and pass their conformance suites, and the SDK crate re-exports the libraries of the framework — including `kosmo-ui`, `kosmo-controls`, `kosmo-platform`, `kosmo-client`, `kosmo-backend-headless`, `kosmo-backend-display` and `kosmo-types`, plus `kosmo-testkit` with `call-probes` and both backends' `test-hooks`: [the SDK facade](features/desktop/line-mode-terminal.md#the-sdk-facade). Project templates, developer tools and the C interface remain planned | kosmo framework and display protocol | `partial` |
| Host preview | kosmo on a host computer: the line-mode terminal frontend; the framework's headless backend, driven by event scripts; the display server with its headless and nested backends, where a host window appears only as an output of the nested display server. The code above the framework's platform interface and the display server's device ports is the same as on the device. A host run does not test system-call isolation, device drivers, memory limits or power loss. The line-mode terminal works: [line-mode terminal](features/desktop/line-mode-terminal.md). The framework's headless backend works with all ten traits, 26 conformance requirements, clipboard round-trip/boundary tests, extended event scripts (frame/feedback, auxiliary surface roles, region-gen tail-key drop, and surface-lost/caps-changed), and five deterministic multi-surface focus/navigation VM scripts (using `kosmo-script 1` optional `surface=<id>` for popup, nested cascade close, modal dialog trap/return, overlay resize/reposition, and surface-closed cleanup, each verified twice byte-identically against committed `.expected` transcripts) through the script runner, and the [display server backend](features/framework/display-backend.md) (`kosmo-backend-display`) passes 23 requirements (1–18, 21–24 and 26, including `FrameCredit` pacing, `PresentationFeedback`, `Popup`, `Dialog`, shell-role `Overlay`, and `SurfaceClosed`) via `check_with_support` and `run_subset_with_support` under `DISPLAY_SUPPORT` of the [platform interface](features/framework/platform-interface.md). The step-mode `kosmo-server-headless` binary (including `--v2` and `CMD_EMIT_LOST`) and cross-process host transport work ([display client and host transport](features/display/client.md)) with cross-process server-kill and crash-recovery suites (`reconnect_kill.rs`, `reconnect_vm.rs`, `reconnect_call_relations.rs`), the [nested host display backend](features/display/host-backend.md) (`kosmo-server-host`) provides the host preview window server and client launcher, and the [one-line calculator](features/desktop/calculator.md) runs as the first display server client both headlessly and in the nested host window; running the graphical shell inside the nested host preview window remains planned | Host operating system | `partial` |

### Desktop environment and system interface

| Capability | What kosmo will provide | Builds on | Status |
| --- | --- | --- | --- |
| Shell | The graphical shell: the home screen and launcher; switching between applications; the window model and layout policy, where a first release shows one application at a time, full screen; the global stop and switch entries; the status area, notifications and system dialogs; and how applications start, pause and close as you see it. The window and layout policy is a replaceable module inside the display server; the rest of the shell is a client that uses the protocol's privileged shell extension. The replaceable [window policy](features/display/wm.md) (`kosmo-wm`, with `WindowPolicy`, `NoopPolicy`, `FullscreenPolicy` supporting popups, dialogs up to `MAX_MODAL_DEPTH = 2`, `Back` navigation, document-declared `MAX_PAGE_SLOTS = 4` page slots, 52-cell screen × font-scale property tests, and stand-in replacement plus overprivileged-policy core-rejection tests) and the [graphical shell](features/desktop/shell.md) (`kosmo-shell`, rendering a deterministic status bar over `ShellManager` / `ShellSurface`, reconnecting across display-server restarts via `ShellClient::reconnect` and `ShellState::on_server_reconnected` while preserving tracked state and `bar_y`, switching multiple calculator instances via `ActivateView`, providing non-trusted switch and stop entries with `StopReported` status-bar feedback through the server stop path, keeping the server stop path effective even when the shell is unresponsive, rejecting `Layer::Trusted` placement without closing the session, maintaining a mock-backed status-area view model for clock, jobs, and power placeholder entries alongside a bounded non-focus-stealing notification queue with explicit dismissal, and verified by cross-process headless scripts, end-to-end shell tests, crash-recovery scripts in `desktop/kosmo/tests/reconnect_vm.rs` confirming server-owned trusted strip restoration before client reconnect, and desktop call-relation tests) work, paired with server-drawn [trusted presentation](features/display/trusted-presentation.md) for reserved-area status and stuck-shell degraded stop/switch controls (`desktop/kosmo/tests/trusted_presentation_vm.rs`) and end-to-end hard-killed shell survival; the home screen, launcher, live status-area data sources, the application notification protocol, shell self-restart recovery, and system dialogs remain planned | kosmo display protocol (shell extension); krepi supervisor (application registration and lifecycle) | `partial` |
| Application lifecycle | Creating or opening, activating and deactivating, pausing and resuming, saving and closing as you see them. Closing an application handles unsaved content explicitly. Closing a view is separate from stopping its jobs: a job belongs to the document session and continues or is cancelled according to an explicit background policy. Under the host model, the [graphical shell](features/desktop/shell.md) presents all four application lifecycle states (`Starting`, `Running`, `Unresponsive` driven by `Session.Ping`/`Session.Pong` liveness checks on the virtual clock, and `Exited`), verified with fault-injectable clients including switching away from an unresponsive foreground client without blocking the shell; device-side supervisor lifecycle integration and explicit unsaved-content close handling remain planned | krepi supervisor (application registration and lifecycle), krepi job service | `partial` |
| Settings and system screens | A settings application for keys and key repeat, the display, the brightness and sleep policy and the language; sessions; installing and registering applications; browsing documents and files. The display server is the authority for input settings; the settings will be kept in a system configuration area of krepi's storage, which krepi is asked to provide | krepi storage, session and power services | `planned` |
| Device management | Screens for managing the device: file organization, storage capacity and clean-up, battery level and charging state, backlight and automatic sleep, controlled shutdown and restart, system update and recovery. Each screen shows only states that krepi has confirmed; krepi carries out every action, and kosmo shows the state and passes on your requests | krepi storage, power and update services | `planned` |
| Usage restrictions | A visible indication of a restricted mode, for example one that turns off the CAS, program execution or access to existing documents, and a way to check entering and leaving it. krepi enforces the restriction at every service entry; hiding a menu entry in kosmo is not a restriction. The indication is drawn by the display server in a reserved screen area that no application can draw over. This is a product feature and implies no approval for any examination | krepi policy and session services | `planned` |

### First-party applications

| Capability | What kosmo will provide | Builds on | Status |
| --- | --- | --- | --- |
| Calculator | The calculator application, built through the SDK like any other application: one-line input with a result view and history first, then two-dimensional input. The Scratchpad is part of it, as its mode without a document. It is the first application on kosmo's display server. The one-line calculator works on both the framework's headless backend and as the first client of kosmo's display server (`kosmo calc --display <path>`, running headlessly against `kosmo-server-headless` and in the nested host preview window via `kosmo-server-host`): a line of formula input with time-grouped local undo/redo (`Ctrl+Z`, `Ctrl+Y`, `Ctrl+Shift+Z`) and focus-loss group boundaries that is evaluated or differentiated with respect to `x` as a job and can be cancelled (including via the display server's reserved stop key), a result view that takes only a result that is current when it arrives, an indeterminate running-job progress indicator (`Role::ProgressIndicator`, named `Calculating`) driven by `FrameClock` that returns to zero-frame idle on job completion or cancellation, `SurfaceLost` surface rebuild with pixel-identical full-frame redraw (`surface-lost-rebuild.px` golden, `run_animated`, and `kosmo calc --display`), and a scrollable history grid inside a vertical flex container and scroll viewport showing the newest submissions, each control with an accessibility role and name, verified by headless script tests, cross-process display server end-to-end tests (including undo, two-client per-line isolation, and six `SIGKILL` recovery moments in `reconnect_kill.rs`), and call-relation tests (including undo/redo, `kosmo-ui::grid`, `kosmo-ui::frame_clock`, `kosmo-ui::request_frame`, `kosmo-client::reconnect`, and `kosmo-backend-display::reconnect` probes): [one-line calculator](features/desktop/calculator.md) | kosmo framework, kalyx | `partial` |
| Scratchpad and discovery | A Scratchpad that switches between calculation and graph; history and reuse of subexpressions; undo; formula templates; a function catalog with argument help; context menus and settings. Calculation and graph share a temporary context that never changes a document; Scratchpad work is saved as a document only when you ask, and variable conflicts are resolved at that point. The history of one-line submissions, reuse of their inputs and results, and per-line local undo/redo with submission commit boundaries, stale-result rejection across undo, and per-instance isolation work, in memory only: [Scratchpad](features/framework/scratchpad.md) | krepi document service, kalyx | `partial` |
| Compound documents and split views | Documents made of problems, pages and application regions; reordering and copying pages; layouts with several views on one page, where a first release may show one application per page full screen; saving and reopening restores source content, layout and variable scopes | krepi document service | `planned` |
| Linked values | Variables, functions and data shared by every region of one problem; formulas, graphs, tables, measurements, notes and sliders updating each other; edits, including dragging a graph or geometry object, sent as semantic edits that the document service commits; dependency cycles reported; undo; problems isolated by default, with values from another problem only through an explicit import or library reference | krepi document service, kalyx | `planned` |
| Notes and scientific typesetting | Text, math boxes that can be recalculated or turned off, annotations, images and chemical formula typesetting; opening a graph page from a selected expression. Chemical boxes are typesetting only; they do not balance or solve reactions | kalyx, krepi document service | `planned` |
| Graph view | Graph pages in documents, in which the plotting application kamp shows its plots, drawn with the framework's coordinate plane control and its versioned viewports. Each pan or zoom fixes the expression, parameter environment, viewport and output size as a new version, and older samples can be discarded; point counts are bounded; undefined regions and discontinuities are kept, and curves are never joined across an asymptote | kamp, kalyx | `planned` |
| Table, geometry and proof views | The framework's table grid, diagnostics list and proof-goal view, and the document regions in which the geometry application kyklo and the formal workbench krino show their views. They share selection, clipboard, undo and the command framework with the other views and keep their own editing models | krepi document service, kyklo, krino | `planned` |
| Programming | Python editing, execution and an interactive terminal; user functions, programs and reusable libraries called from a document; further languages later. Python units with side effects run only when you run them, never because a view redraws or a variable changes. Output is bounded. The stop control first requests cancellation and ends the isolated worker when its limit is exceeded | krepi language runtimes, job service, terminal devices and command shell | `planned` |
| Interactive widgets | Reusable sliders, canvases and interactive experiment or simulation pages; scripts that read the document variables they are granted and receive events; installation and registration, permission grants, drawing budgets, saving and restoring. Scripts draw only on restricted canvases of kosmo's display protocol. The script language has not been chosen | krepi script runtime and permissions; kosmo display protocol (restricted canvases) | `planned` |

### Display compatibility for Linux desktop programs

| Capability | What kosmo will provide | Builds on | Status |
| --- | --- | --- | --- |
| Linux desktop programs | Unmodified Linux desktop programs on kosmo's display server: a Wayland compatibility service, one instance for each program or security context, which is an ordinary client of kosmo's protocol and stays outside the trusted parts of the display server; X11 programs, each through its own rootless Xwayland; D-Bus with a few portals, such as the file chooser and screenshot authorization; pointer input for these programs; their windows in the shell; native backends for SDL3 and winit. Qt and GTK programs run unmodified this way instead of being ported. This part will live in a separate repository for compatibility and ports | krepi Linux compatibility (Unix sockets, descriptor passing, sealed shared memory); Linux user-space components such as Xwayland and the D-Bus daemon, which krepi is asked to package | `planned` |

## Rules every view follows

- Drawing reads only view models. Rendering never runs a computation;
  computations are versioned jobs that return typed results: mathematical
  values, plot data, output text or diagnostics.
- Data flows from input to the editing model and its commands, to a versioned
  job, to a computation backend, to a result for the matching version, to a
  view model and then to rendering. Editors, the terminal, graph pages and
  proof regions use the same lifecycle and events.
- A result or diagnostic is shown only against the source version it was
  computed from. Text diagnostics carry the source file or unit, the source
  version and a half-open range of UTF-8 bytes; the math editor uses stable node
  positions, which kosmo maps to the screen.
- Computation backends never draw on the screen. A program that needs its own
  graphics gets a restricted canvas whose size, command count, buffer size and
  lifetime kosmo's display server controls.
- Input that belongs to an earlier focus generation never reaches a new view.
- Memory for frames, fonts, images and history caches is accounted apart from
  computation memory. Caches that can be rebuilt are dropped when memory runs
  low.
- After a restart, kosmo rebuilds its views. Documents and jobs never depend
  on pointers into kosmo's views. Edits that were not committed to the document
  are not guaranteed to survive.

## Whole-machine flows

casξ as a whole is accepted against four flows. Each one passes through kosmo.

| Flow | Steps | kosmo's part | Status |
| --- | --- | --- | --- |
| Interactive math document | Define parameters and functions; graph, table and Notes stay in sync; adjust a slider; undo; save and reopen. Another problem and the Scratchpad are unaffected | Document regions, linked views, the slider, undo and layout restore | `planned` |
| Geometry exploration | Construct a triangle and dependent objects; drag a vertex; measurements and loci update; a degenerate position reports an error; after recovering, editing continues | The coordinate plane and the region that hosts the geometry application, drags as semantic edits, the error display | `planned` |
| Science experiment | Capture sensor data; data columns with units; fit, residuals and graph; a Notes explanation; export to a computer. Disconnections and dropped samples keep their quality marks | Table and graph views, Notes, visible quality marks. Capture and export are provided by krepi and other casξ components | `planned` |
| Programming and proof | Run Python or a proof job in a document; read versioned diagnostics; stop the job when it exceeds its limit; the GUI stays editable; the source content and an explicit result state are saved | Code editor, terminal view, diagnostics, the stop control | `planned` |

## First integration target

kosmo will first be integrated with krepi once krepi runs interactively on
the Raspberry Pi 5 with a development display and a USB keyboard. There
kosmo's display server will hold krepi's display and input device services: a
calculation is entered into the one-line calculator on a physical keyboard,
and its result appears on the display. Editing, error display, long-press and
modifier keys and cancellation are checked, together with input and display
during a long calculation and the rejection of stale results. kosmo's own
tests will run the same scenarios on a host, through the headless backend and
the session and device port suite; the results on the device will come from
krepi's tests.

Two examples will run there:

1. A derivative of $x^2$ is requested, the input is changed to $x^3$ and
   submitted again. The old job can be cancelled, and the old result, even when
   it arrives late, belongs to the old source version only and never replaces
   the new result. On a host, the
   [resubmitted input](features/framework/resubmitted-input.md) test runs this
   example through the Scratchpad and the job layer with kalyx 0.1.0.
2. A job in an isolated worker prints output continuously or loops; a test
   worker comes first, and Python and proof jobs come later. The GUI stays
   editable, output is bounded, the region's stop control first requests
   cancellation and ends the worker when its limit is exceeded, and the
   document keeps its source content and reports the final state of the job.
   A minimal program application hosts the region.

Panning and zooming a graph is not part of this integration; it comes with the
graph view.

## Open questions

- **Screen and keyboard.** The device comes in two forms, a landscape handheld
  and a clamshell. The screen and keyboard of each form are not chosen; no key
  count or size is fixed.
- **Display protocol details.** Protocol v0 is provisional until it is frozen
  at the first pre-release of the kosmo version paired with krepi 0.2, and the
  device port details that krepi still decides until krepi fixes its device
  service interface for krepi 0.2. The
  [architecture](architecture.md#display-stack) states what is provisional,
  what is settled and when the design is reviewed.
- **Math font and image formats.** The math font will be chosen with
  two-dimensional typesetting, and image formats with the features that need
  them. The rasterizer, the text stack, the determinism rules and the two
  interface fonts are chosen; the
  [architecture](architecture.md#rendering-text-and-determinism) describes
  them.
- **Widget script language.** Not chosen. Lua is a reference.
- **Response times.** No numeric targets for start-up, cancellation or response
  time have been set. Each target is set before the measurement that checks
  it, together with the long-press duration of the reserved stop key; until
  then, tests count deterministic work instead of timing it.
- **TI-Nspire compatibility.** The capabilities draw on the TI-Nspire CX II CAS
  handheld as a reference. Reading or writing its `.tns` documents, TI-Basic and
  the TI Lua API are open compatibility questions and are not planned features.
