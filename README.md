<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
  <img alt="kosmo" src=".github/assets/logo.svg" height="64">
</picture>

# kosmo

kosmo is the desktop environment of krepi, the casξ operating system, and the
GUI framework for its desktop applications. casξ is a portable workstation for
mathematics, science and programming built on the Raspberry Pi 5. kosmo covers
the graphical stack above krepi's drivers: the display protocol and the
display server; the framework and its SDK; the desktop environment and system
interface, that is, the shell and the system screens; the first-party
applications; and display compatibility for Linux desktop programs. The
formula editor, typeset results, the Scratchpad and document regions are
controls of the framework or applications built on it. The name comes from
the Greek κόσμος.

## What it will provide

### Display protocol and display server

Applications will draw into their own surfaces and hand them to kosmo's
display server. The display server will compose them, route input and focus,
mediate the clipboard, authorize screenshots and keep a trusted indicator area
that no application can draw over. It will speak kosmo's own display protocol,
built on krepi's capabilities and IPC, with a table that maps each protocol
object to its nearest Wayland counterpart.

### Framework and SDK

kosmo will provide a GUI framework with controls, layout, text and fonts,
software rendering, commands and undo, accessibility, themes and an
application model, together with the formula editing and typesetting
controls. Applications will build on it through an SDK; programs in other
languages will use a C interface to the client library of the display
protocol.

### Desktop environment and system interface

A shell will start, switch and lay out applications, keep the global stop and
switch entries reachable, and show a status area, notifications and system
dialogs. The system interface will add screens for settings, device
management and restricted modes.

### First-party applications

The first-party applications will be built on the framework like any other
application: the calculator, which includes the Scratchpad; Notes and
documents; and a programming application with a terminal view. They will let
you:

- Type and edit mathematics. The formula editor keeps incomplete input such as
  `1/□` while you work, and simplification never rearranges the formula you are
  editing. Results are typeset with fractions, radicals, subscripts and
  superscripts, in exact or approximate form, with the angle, number base and
  display modes stated explicitly.
- Keep your work in documents. A document holds problems; a problem holds
  pages; a page holds application regions such as a calculator, a graph, a
  table, a geometry view, a Notes page or a program editor. Saving and reopening
  a document restores its source content, its layout and its variable scopes.
- Link values. Variables, functions and data defined in one problem are shared
  by every region of that problem. Change a parameter or drag a slider, and the
  formulas, graphs, tables, measurements and notes that depend on it update.
  Undo takes you back. Other problems stay unaffected unless you import from
  them explicitly.
- Write Notes with text, math boxes that recalculate, annotations, images and
  chemical formulas, and open a graph of an expression you select.
- Use the Scratchpad for quick calculations and graphs that never touch your
  documents, with history, reuse of earlier results, formula templates, a
  function catalog with argument help, and context menus. Save Scratchpad work
  as a document when you want to keep it.
- Write and run programs. Edit Python code, run it, use an interactive
  terminal, and call your own functions and libraries from a document.
- Build interactive widgets: reusable sliders, canvases and interactive
  experiment pages whose scripts read only the document variables you allow.
- Keep working while a long computation runs. The stop control is always
  reachable, and a result that arrives after you changed the input is never
  shown against the new input.

### Display compatibility for Linux desktop programs

Unmodified Linux desktop programs, X11 programs included, will be shown on
kosmo's display server through a compatibility service that will live in a
separate repository.

[Scope](docs/scope.md) describes each of these in detail, with what kosmo
relies on from the other parts of casξ.

## Status

kosmo has one application on its framework so far, the [one-line
calculator](docs/features/desktop/calculator.md), which runs both on the
framework's headless backend (`kosmo calc`) and as the first client of
kosmo's display server (`kosmo calc --display <path>`), headlessly against
`kosmo-server-headless` or inside a host preview window through
`kosmo-server-host`, with local undo and redo, context menus and submenus,
modal dialogs, a command palette with in-application appearance switching,
progress indication, a history of formulas whose entries the arrow keys select,
to put a result or a whole input back into the line or to delete an entry,
cross-client clipboard mediation, and automatic server-restart reconnection, verified by
cross-process end-to-end, crash-recovery, disconnect, and call-relation tests.
On a host computer, the `kosmo` program also computes one line at a time in a
terminal: the [line-mode terminal](docs/features/desktop/line-mode-terminal.md)
reads expressions and a few commands from standard input and writes exact
results, such as `2*x` for the derivative of `x^2`, to standard output, with
fractions, powers and roots in two dimensions above their line. In the
calculator you type fractions, exponents, roots, absolute values and functions
by cases in two dimensions, and it shows its results and its history in the same
way, typeset with a math font, and numbers as fractions, as decimals or with a power
of ten, as you choose. The calculator and the
terminal both find roots, factor, expand, differentiate and
solve inequalities; the terminal also simplifies, replaces names by values,
evaluates a quotient of polynomials at a number, narrows the intervals of roots
and answers whether an expression is real, positive or nonzero.
Of the features above, the parts that it builds on work, as libraries: the
editing structure of formulas with local undo/redo, its conversion into the text that kalyx reads, the job layer that runs that text
with kalyx, the display model that gives its exact results as lines of text and
as formulas, each value with the condition under which it holds, and the
Scratchpad's
history of submissions, with reuse of inputs and results and undo of edits and
deletions. The repository holds documentation, the kosmo logo, a commit hook,
the repository checks, the layout table `layout.toml` and three product
workspaces. The
`display/` workspace has `kosmo-types`, the shared types of the framework and
the display server: fixed-point geometry, logical time, focus generations and
epochs, keyboard event records, pixel formats (including premultiplied alpha
`Rgba8Premul`), buffer descriptions with the conversion of pixels between them,
and damage regions; `kosmo-proto`, the provisional v0
[display protocol](docs/features/display/proto.md) codec, bounded wire format
(`MAX_FRAME = 512` bytes on `Session` v1 and `MAX_FRAME_V2 = 8_192` bytes on
`Session` v2+), per-object version negotiation, 15-code wire error model,
session state validator, compatible v2 core objects (`Popup`, `Clipboard`,
`Output`, `FrameCredit`, `PresentationFeedback`), reserved slots (`7..=11` and
`17`), and privileged shell extension v1/v2, and `kosmo-proto-conformance`,
its 36-requirement conformance suite (baseline v1, compatible v2 and shell v2,
and reconnect/epoch rules) with loopback and server tests and the 1-to-1
19-row Wayland table check. It also has six pure cores of the display server:
`kosmo-scene`, the [view tree](docs/features/display/view-tree.md), which
keeps the views of each logical output in five layers, enforces per-output
reserved areas, popup/overlay bounds, and role-checked shell placement, and
answers hit tests and occlusion queries; `kosmo-focus`, the
[focus routing](docs/features/display/focus.md), which keeps the holder of
focus and the focus generation, delivers key events only to the holder,
releases pressed keys on focus loss, handles generation-checked shell focus
transfers and popup focus restoration, and looks up device records in the
reserved key table (including the stop key and verification key);
`kosmo-surface`, the
[surface and buffer lifecycle](docs/features/display/surface.md), which tracks
sessions, surfaces and their views, buffer states, damage merging,
copy-on-latch sealing and per-session resource quotas; `kosmo-clipboard`,
[clipboard mediation](docs/features/display/clipboard.md), which seals
immutable snapshots eagerly on copy under focus and fresh-serial gating with
quota accounting, bounded pending reads, provider-exit survival, and
restricted-mode boundary clearing; `kosmo-indicator`, the
[trusted indicator](docs/features/display/indicator.md), which maps trusted
policy, active-capture, foreground-owner, shell-health, and verification-key
state deterministically into per-output draw plans with fail-closed `Unknown`
semantics; and `kosmo-capture`,
[screenshot authorization](docs/features/display/capture.md), which enforces
zero grantable roles in release builds, time-bounded grants, uncapturable
surface masking, and active-capture indicator coupling. Above them sit
`kosmo-compositor`, [software compositing](docs/features/display/compositor.md),
which seals client commits into private `Rgba8Premul` backing copies
(opaque-black for application views and transparent for popup and shell view
kinds), composites placed views within damage regions using pure integer
arithmetic, performs pure-integer `OutputTransform` and rational `OutputScale`
scan-out projection, dims degraded shell layers, converts damaged regions to
scan-out formats with 21 pixel goldens, and tracks per-output frame budgets
and dropped frames; `kosmo-wm`, the [window policy](docs/features/display/wm.md),
which defines `WindowPolicy`, `NoopPolicy`, and `FullscreenPolicy` supporting
popups, modal dialogs up to depth 2, `Back` navigation, document-declared page
slots, multi-output view and focus migration, and shell-overlay focus routing;
`kosmo-server`, the [display server](docs/features/display/server.md)
assembly, which combines authenticated peer roles, per-session quotas,
per-client bounded queues and round-robin flood fairness, the multi-instance
input pipeline and key maps, the 4-priority single-threaded event loop,
per-output frame scheduling (`FrameCredit`, `PresentationFeedback`, and three
server trace points), dynamic logical output management (up to 4 outputs),
privileged shell extension v2, outer clipboard mediation, final-frame
[trusted presentation](docs/features/display/trusted-presentation.md) (with 27
pre-generated pure-MIT `.px` bitmaps, stuck-shell degradation controls, and a
default-off `test-capture` test-build capture harness), `Session.Lost`
reconnection broadcast, device and transport ports and the port conformance
suite; `kosmo-server-headless`, its deterministic headless backend with
canonical pixel digests, virtual outputs, the virtual-clock server runner, the
server end of the host Unix-socket and shared-memory transport and the
step-mode headless server binary; and `kosmo-server-host`, its nested host
display backend that presents composited frames across dynamic host preview
windows and routes keyboard input over `winit` and `softbuffer`.
The `framework/` workspace has the libraries `kosmo-math-model`, which holds
[one-line formula input](docs/features/math/one-line-editing.md) with atomic
snapshot capture and restore for local undo/redo, the [editing of
formulas in two dimensions](docs/features/math/two-dimensional-editing.md),
which the calculator offers, also from [panels of templates and
functions](docs/features/math/templates-and-catalog.md), and the [presentation
tree](docs/features/math/presentation-tree.md) from which formulas are drawn in
characters and typeset, `kosmo-math-layout`, which places the glyphs and
lines of [formulas](docs/features/math/typesetting.md) with fractions, roots,
scripts and tables, `kosmo-jobs`, which runs
computations as [versioned jobs](docs/features/framework/job-layer.md),
`kosmo-render`, which holds [display
lists](docs/features/framework/rendering.md) with their text
form, the renderer interface, the rasterizer on `vello_cpu` supporting opaque
and premultiplied-alpha rendering, and the wrapper of transcendental functions
that rendering and layout call, `kosmo-text`, which holds the
[fonts](docs/features/framework/text.md) that kosmo bundles, Fira Sans, Fira
Mono and Fira Math, with their license files and asset manifest, the font set
registering their bytes for `parley` without system fonts, the values of the
`MATH` table of the math font, replaceable `TextBuffer`, `GraphemeSegmenter`
(over `icu_segmenter`), and `TextShaper` seams, and the glyph cache of coverage
masks, `kosmo-platform`, the ten-trait [platform
interface](docs/features/framework/platform-interface.md) through which the
framework reaches surfaces, input, frame pacing, eager-snapshot clipboard
mediation, its clock, resources and the accessibility tree, with AccessKit
re-exported, `kosmo-client`, the exported [display client and host
transport](docs/features/display/client.md) library with `ClientTransport`,
`ChannelTransport`, `HostClientTransport`, `ClientSession` (including v2
`Popup`/`Dialog`, `Output`, `Clipboard` over `MAX_FRAME_V2`, and shell
extension v2), deterministic `ReconnectPolicy`/`ReconnectLoop`, and its
10-requirement transport conformance suite, `kosmo-math-kalyx`, which
[converts](docs/features/math/formula-conversion.md) the input into the text
that kalyx reads and runs the jobs with kalyx, `kosmo-scratchpad`, the
[Scratchpad](docs/features/framework/scratchpad.md), which keeps a history of
submissions, reuses their inputs and results, and undoes edits and deletions,
the framework core `kosmo-ui`, which holds an application's
[control tree](docs/features/framework/runtime.md) and runs the rounds of its
event loop with result slots, local `UndoStack`, unified deterministic
`FrameClock` and animation scheduling, timers, two-level `EffectiveGen` focus
with Tab and spatial navigation, `MenuModel`/`CommandState`,
`CommandPaletteModel`, multi-surface `SurfaceManager` (`Popup`, `Dialog`,
`Overlay`), separate host and device key maps, clipboard type negotiation,
[static localization](docs/features/framework/localization.md) (`en`, `de`,
and `qps-ploc`), a shell that fetches the bundled fonts through the platform
interface, drives rounds and presents frames, a
[layout](docs/features/framework/layout.md) of rows, columns, grids, flex,
fixed-height and scroll containers taking spacings, font sizes and colours
from standard and high-contrast × four-font-tier design token tables, and an
[accessibility tree](docs/features/framework/accessibility.md) of AccessKit
nodes, `kosmo-controls`, the twenty basic
[controls](docs/features/framework/controls.md) (labels, lists with items,
scroll views, stacks, grids, flex, fixed-height boxes, buttons, separators,
group boxes, progress indicators, menus, submenus, menu rows, modal
application and system dialogs, single-line `TextInput`, and `CommandPalette`
with `PaletteList` and `PaletteOption`, verified with 40 goldens and 8 call
probes), `kosmo-math-controls`, the math controls (the formula editing control
and the result view, which set formulas in two dimensions, a read-only
control for one formula, panels from which templates and functions are
inserted, and a text about the argument at the cursor), the headless backend
`kosmo-backend-headless`, which
implements all ten traits of the platform interface without threads or a
display, the
[display server backend](docs/features/framework/display-backend.md)
`kosmo-backend-display`, which implements all ten traits of the platform
interface over `kosmo-client` and passes all 26 conformance requirements with
zero remaining `Unsupported` placeholders, `kosmo-testkit`, test support with
the 26-requirement conformance suite of the platform interface (passed in full
by both the headless backend and the display server backend via
`check_with_support` and `run_subset_with_support`), the runner of
[event scripts](docs/features/framework/platform-interface.md#event-scripts),
digests of pixels and data files, accessibility queries and call probes, and
the facade `kosmo-sdk`, which re-exports these libraries (re-exporting
`kosmo-testkit` only with `call-probes` for tests) together with the shared
types `kosmo-types`, and through which the `desktop/` workspace uses them.
The `desktop/` workspace has `kosmo-shell`, the
[graphical shell](docs/features/desktop/shell.md) over the privileged display
protocol shell extension v1/v2 (status bar, application lifecycle
presentation, non-trusted switch/stop entries, bounded notification queue,
interactive overlay context menus and submenus, command palette with
appearance switching and logical output management, capability-gated system
modal dialog, and server-restart reconnection paired with server-drawn trusted
presentation), the one-line calculator `kosmo-calc`, and the `kosmo` program,
which runs it with `kosmo calc`. CI runs the repository checks on every pull
request to `main` and every push to `main`, and a weekly job audits the lock
files against the RustSec advisory database. These commands run from the
repository root:

```sh
printf ':diff x x^2\n:diff x x^3\n:history\n' | cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo
cargo run --locked --manifest-path desktop/Cargo.toml -p kosmo -- --version
cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo -- calc
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-shell
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes,test-hooks
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-model
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-layout
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-jobs
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-render
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-text
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-platform --features test-hooks
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-client
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-kalyx
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-scratchpad
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-controls
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-controls
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-headless --features test-hooks
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-display --features test-hooks
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-testkit
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-sdk
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-proto-conformance
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-scene
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-focus
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-surface
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-clipboard
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-indicator
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-capture
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-compositor
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-wm
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server-headless
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-server-host
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-types
cargo xtask check
```

The first runs two derivatives and lists the history in the terminal; without
the pipe, `cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo`
reads the lines that you type. The second prints `kosmo` and its version. The
third runs the one-line calculator on the headless backend until it is idle
and writes its view model record. The next thirty-three run the tests of the
terminal, of the graphical shell with its cross-process headless scripts and
checked-in records and pixel digests, of the one-line calculator, with its
event scripts, their expected records and the queries of its accessibility
tree, which need the call probes and test hooks that its two features turn on,
of the editing structure, of the layout engine, with the boxes of its formulas
as goldens, of the job layer, of rendering, with its pixel
goldens and the wrapper of transcendental functions, of the text crate, with
its font set, shaping, line breaking, grapheme segmentation, math font, glyph
cache, pixel goldens and the coverage of the interface strings, of the platform
interface with its test hooks, of the display client library, with its channel
and host transport conformance suite, reconnect loop and cross-process
step-mode tests, of formula conversion with the kalyx runner, of the
Scratchpad, of the framework core, with its layout tree, two-level focus
frozen vectors and pixel goldens, of the twenty basic controls, with their
layout tree and pixel goldens, of the math controls, with the event scripts
and pixel goldens of the formula editing control and the pixel goldens of the
result view and of formulas, of the headless backend with its test hooks, the 26-requirement
conformance suite, clipboard tests, the shell and the extended script runner,
of the display server backend with its test hooks, all 26 conformance
requirements and cross-process step-mode tests, of the event scripts, the
pixel digests and the call probes of the test support, of the facade, of the
display protocol codec, with its round-trip, negotiation, error-code
and deterministic fuzz tests, of the display protocol
conformance suite, with its 36-requirement conformance tests and 19-row
Wayland table check, of the view tree, with its generated input sequences, of
the focus routing, with its generated input sequences and its bounded
exhaustive test, which compares its frozen vectors byte for byte, of the
surface and buffer lifecycle, with its transition, sealing and quota tests and
its bounded exhaustive test, which compares its frozen vectors byte for byte,
of the clipboard mediation pure core, with its snapshot, quota and bounded
exhaustive frozen vector tests, of the trusted indicator pure core, with its
fail-closed draw-plan and bounded exhaustive frozen vector tests, of the
screenshot authorization pure core, with its release-zero-role, grant-expiry
and bounded exhaustive frozen vector tests, of software compositing, with its
twenty-one pixel goldens, transparent private backing copies, 1,000-seed
damage-versus-full check, output transform/scale projection, copy-on-latch
sealing and frame-budget tests, of the window policy module with its
fullscreen, popup/dialog, multi-output migration, 52-cell matrix and no-op
policy tests, of the display server assembly, with its session, input, port
conformance, loop fairness, frame scheduling, trace points, trusted
presentation, clipboard mediation, handover, activation freshness and
fixed-seed inbound fuzz tests, of the headless server backend, with its port
conformance, subset degraded-mode, handover, determinism, slow-reader
isolation, flood fairness, frame scheduling and window policy stand-in
replacement tests, of the nested host display backend, with its stand-in port
conformance, dynamic multi-window outputs, scaling, keycode and CLI tests, and
of the shared types, and the last runs the repository checks. `v0.1.0-dev.1`,
`v0.1.0` and `v0.2.0` were released at tagged commits; `main` now carries
version `0.3.0-dev.1` (`kosmo --version` prints `kosmo 0.3.0-dev.1`), the
version under development. Releases remain tagged commits only, so `main` is
not itself a release until it is tagged.

What kosmo on a host cannot do yet: derivatives, integrals, sums and matrices
cannot be typed in two dimensions, there is no approximate result display, and
no running on the target device.

kosmo is written in Rust: its programs use the standard library, and its
pure-core crates use only `core` and `alloc`. So far, kosmo runs only on a
host computer: in a terminal in line mode, headless, or in a host window
through the nested display server. Later, kosmo will run on krepi,
where its display server will hold krepi's display and input device services
and its applications will use krepi's document and job services. The code
above the framework's platform interface and the display server's device
ports will be the same on a host and on the device; only the backends behind
them will differ. A run on a host tells you nothing about system-call
isolation, device drivers, memory limits or power loss on the device. The
scope describes the
[first integration target](docs/scope.md#first-integration-target): what will
be checked first when kosmo runs on the device.

## Related repositories

- **krepi** (`casxi-lab/krepi`): the casξ operating system. It will provide the
  microkernel; the display and input drivers, whose device services kosmo's
  display server will hold; shared buffers and IPC; the supervisor; the
  document and job services, language runtimes, storage and power; the
  enforcement of usage restrictions; and the sysroot and platform SDK. kosmo
  does not depend on krepi's crates: kosmo will define the ports, and krepi
  will implement them and build kosmo for the device.
- **kalyx** (`casxi-lab/kalyx`): the casξ computer algebra library. kosmo
  takes it from crates.io and turns what you type into the text that it
  reads, and will show the results it computes.
- **kyto** (`casxi-lab/kyto`): the casξ hardware, including the screens and
  keyboards that kosmo's display server will reach through krepi's drivers.

## Documentation

- [Scope](docs/scope.md): the complete target scope of kosmo and the status of
  each capability.
- [Architecture](docs/architecture.md): the design rules, the source layout and
  the components.
- [Requirements on krepi: display and
  devices](docs/requirements/display-and-devices.md): what kosmo needs from
  krepi for the display path on the device.
- [Requirements on typed values](docs/requirements/typed-values.md): what kosmo
  saves or exchanges and what it needs from the typed values that hold it.
- [Contributing](CONTRIBUTING.md) and [repository instructions](AGENTS.md).

## License

kosmo is released under the [MIT License](LICENSE). Copyright (c) 2026 The
casξ Authors; see [AUTHORS](AUTHORS). The fonts that `kosmo-text` bundles in
`framework/text/assets/fonts/` are not covered by the MIT License: Fira Sans,
Fira Mono and Fira Math are distributed under the SIL Open Font License 1.1
(`OFL-1.1`) with their original license files,
[`firasans/OFL.txt`](framework/text/assets/fonts/firasans/OFL.txt),
[`firamono/OFL.txt`](framework/text/assets/fonts/firamono/OFL.txt) and
[`firamath/OFL.txt`](framework/text/assets/fonts/firamath/OFL.txt).
