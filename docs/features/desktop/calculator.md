# One-line calculator

The library `kosmo-calc` in the `desktop/` workspace is the one-line calculator of
kosmo, the first application of its framework. It shows one window with a line of
formula input, a result view and the history of what was submitted. You type a formula
on the line [in two dimensions](#typing-in-two-dimensions): `/` makes a fraction and `^`
an exponent. You undo or redo local edits with `Ctrl+Z` and `Ctrl+Y` (or
`Ctrl+Shift+Z`), choose the [operation](#operations), submit the line as a job and
cancel what still runs. The result view takes only a result that is current for the line
when it arrives, and shows it [in two dimensions too](#results), and a number as a
fraction, a decimal or with a power of ten, [as you choose](#how-numbers-are-shown). You
go [through the parts of the result](#the-parts-of-a-result) by the arrow keys, copy one
or put it into the line. The [history](#the-history-list) shows each submission with its
formula and its outcome set in the same way, and the arrow keys select one of them. The
calculator holds the line, its versions and the history in a
[Scratchpad](../framework/scratchpad.md) and runs its jobs on the [job
layer](../framework/job-layer.md).

The calculator is built like any application: it reaches the framework only
through the SDK facade `kosmo-sdk`, which [the SDK
facade](line-mode-terminal.md#the-sdk-facade) describes, with the
[framework runtime](../framework/runtime.md), the [basic
controls](../framework/controls.md#basic-controls) and the [formula editing
control](../framework/controls.md#the-formula-editing-control) and [result
view](../framework/controls.md#the-result-view). It runs both on the
headless backend of the framework (through `kosmo calc` and script-driven
tests) and as the first client of kosmo's display server via
`kosmo calc --display <path>` — headlessly against `kosmo-server-headless`
or inside a host preview window through
[`kosmo-server-host`](../display/host-backend.md). The design rules that it
follows are in [effects and the result
slot](../../architecture.md#effects-and-the-result-slot),
[focus](../../architecture.md#focus),
[accessibility](../../architecture.md#accessibility) and [frontends of the
first release](../../architecture.md#frontends-of-the-first-release) in the
architecture.

## Running it

From the repository root,

```sh
cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo -- calc
```

runs the calculator on the headless backend, through the single-round entry
of the shell, until it is idle, and writes its view model record:

```text
operation eval
input □ cursor 0
result -
history 0
```

The subcommand reads no input, so the calculator shows an empty line and
submits no job. Its jobs would run on the job layer of the
[line-mode terminal](line-mode-terminal.md), the host stub with the kalyx
runner, which it shuts down before it writes the record.

To run the calculator as a client of a running display server listening at
`<path>`, pass `--display <path>`:

```sh
cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo -- calc --display <path>
```

To launch it directly inside the nested host preview window on Linux (X11)
or macOS, build `kosmo` and pass it to `kosmo-server-host` (which appends
`--display <socket-path>` automatically after binding its sockets):

```sh
cargo build --locked --manifest-path desktop/Cargo.toml --bin kosmo
cargo run --locked --manifest-path display/Cargo.toml -p kosmo-server-host -- \
  --width 480 --height 200 --scale 2 -- \
  desktop/target/debug/kosmo calc
```

### Exit codes for `kosmo calc`

| Exit code | When |
| --- | --- |
| 0 | `kosmo calc` (without `--display`) wrote the calculator's view model record |
| 1 | The job layer or backend failed, or `kosmo calc --display <path>` failed to connect or exhausted its bounded display-server reconnect loop (writes a single diagnostic line to standard error — `kosmo: display server disconnected` on server disconnect — and shuts down the job layer cleanly without panicking) |
| 2 | Invalid command-line arguments (writes the usage line to standard error) |

These agree with [the terminal's exit code table](line-mode-terminal.md#exit-codes).

The tests of the calculator run from the repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc --features call-probes,test-hooks
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo
```

The first runs the unit tests and examples of `kosmo-calc` and its
integration tests in `desktop/calc/tests/`:
- headless script and accessibility tests (`resubmitted_line.rs`,
  `call_relations.rs`, `grid_call_relations.rs`, `undo_call_relations.rs`),
  tests in the window that need no display server (`display_settings.rs`,
  `history.rs`, `long_results.rs`), and headless work-count golden and
  upper-bound formula gates (`work_counts.rs`, requiring only `call-probes`
  without `test-hooks`, covering eight plain-text scenarios in
  `tests/scripts/work-counts/` at 480x200 and 2400x1080 against sixteen
  `.count` goldens in `tests/golden/` plus counterexamples);
- cross-process end-to-end tests over `kosmo-server-headless`
  (`display_server_e2e.rs`), replaying `cancel.script`, `late.script`,
  `undo.script`, and `undo-isolation.script` against
  `desktop/calc/tests/data/cancel-server.pixels`, `late-server.pixels`,
  `undo-server.pixels`, and `undo-isolation-server.pixels`, and checking
  per-line undo/redo isolation, `F12` stop-key short-press isolation,
  stale-generation input rejection after focus changes, and server-side
  cleanup on client disconnect;
- cross-process display-stack call-relation tests
  (`display_call_relations.rs`), verifying all 12 display-stack call probes
  (10 on the server, 2 on the client) together with the framework probes
  exercised by the calculator, those of the job layer, the formula crates and
  the Scratchpad among them;
- cross-process server-kill and reconnect tests (`reconnect_kill.rs`), driving
  `DisplayBackend<HostClientTransport>` across six `SIGKILL` moments against
  `kosmo-server-headless` (idle after initial frame, mid-buffer in flight,
  mid-typing with a held key, mid-running job and progress animation, during a
  flapping reconnect handshake, and consecutive multi-restart across epochs 1,
  2, and 3) to verify process survival, zero old-epoch input delivery, local
  old-handle reclamation, intact view models and in-flight jobs, and
  byte-identical rebuilt full frames; a seventh test in the same file drives
  the production `run_animated` loop directly over
  `DisplayBackend<HostClientTransport>` across a mid-job `SIGKILL` to verify
  survival without `StaleHandle` failure, job completion on epoch 2, and clean
  exit with `ExitReason::Disconnected` only when the epoch-2 server terminates;
- cross-process reconnect call-relation tests (`reconnect_call_relations.rs`),
  verifying that reconnecting the calculator across a real `SIGKILL` and
  respawn reaches `kosmo-client::reconnect`, `kosmo-backend-display::reconnect`,
  `kosmo-client::call`, `kosmo-backend-display::present`, and
  `kosmo-ui::run_round`.

The features `call-probes` and `test-hooks`, off by default, turn on the
call probes and test hooks of the framework through the facade, which
re-exports the test support `kosmo-testkit` with its script runner and
query only with `call-probes`. Without the two features the integration
test files that need them compile empty, and
`cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo-calc` runs
only the unit tests, the examples and the three files that need neither,
`focus_nav.rs`, `palette.rs` (including unconditional layout-and-pixel digest
checks for the work-count scenarios across the `call-probes` toggle) and
`reconnect_kill.rs`; `work_counts.rs` requires only `call-probes` without
`test-hooks`. The second command of
the two above runs the tests of the program `kosmo`, including
`tests/calculator.rs` for `kosmo calc` and `tests/display_disconnect.rs` for
clean exit on server termination and unreachable sockets. Two more files of
`desktop/kosmo/tests/`, `menus_dialogs_vm.rs` and
`menus_dialogs_call_relations.rs`, test the menus of the calculator, their
submenus and its modal dialog for clearing the input over
`kosmo-server-headless`, with the call probes of the framework, the controls
and the shell. `structured_results.rs` runs whole calculations from scripts, and
`two_dimensional_input_call_relations.rs`, `history_call_relations.rs` and
`insert_call_relations.rs` some of them with the call probes of the formulas, of the
history, of the parts of a result and of the panels. These six need both features of
`kosmo`, so they run only in the probe pass below.
`cargo xtask check` runs all of them: the tests of `desktop/` without
features, and then its probe pass,

```sh
cargo test --locked --workspace --features kosmo-calc/call-probes,kosmo-calc/test-hooks,kosmo-shell/call-probes,kosmo/call-probes,kosmo/test-hooks --manifest-path desktop/Cargo.toml
```

which [call probes](../../../CONTRIBUTING.md#call-probes) describes.

## The window and its controls

The view is a vertical flex column at the root of the calculator's region: the
input line, which is as high as its formula, the result in a vertical scroll
viewport that is as high as the result, both while there is room for them, with
another viewport in it that scrolls to the side, a line that says [how results are
shown](#how-numbers-are-shown), and the history, a [scroll
list](../framework/layout.md#scroll-lists) with the weight 1.
[Scrolling](#scrolling) says how they share the height. Each control has an
accessibility node with a role and a name. The names are constants of
`kosmo-calc`, but for an entry of the history, what it shows and the line of
text below the input, which are named by their text, and for the line of the
settings, whose name is in the language of the interface:

| Control | Role | Name | Value |
| --- | --- | --- | --- |
| The flex column, the window | `Role::Window` | `Calculator`, `WINDOW_NAME` | None |
| The input line, a formula editing control | `Role::TextInput` | `Input`, `INPUT_NAME` | The [linear text](../math/two-dimensional-editing.md#linear-text) of the line, with `□` for each hole. The description says [where the cursor is](../framework/controls.md#its-accessibility-node), after the [error](#errors-in-the-line) that is marked if there is one |
| The reason of an [edit that was refused](#refused-edits), until the next key, a note about [a part of a result](#the-parts-of-a-result) or [an entry](#using-an-entry-again) that was used again, or about [a copy](#copying), the operation that was chosen in the panel of functions, what is [wrong with the line](#errors-in-the-line), or else the [argument at the cursor](../math/templates-and-catalog.md#the-argument-at-the-cursor) | `Role::Label` | Its text | None |
| The result scroll viewport | `Role::ScrollView` | `Result scroll`, `RESULT_SCROLL_NAME` | None |
| The viewport in it that scrolls the result to the side | `Role::ScrollView` | `Result scroll to the side`, `RESULT_SIDE_SCROLL_NAME` | None |
| The result view | `Role::Status` | `Result`, `RESULT_NAME` | The result that it shows; none when it is empty |
| The running-job progress indicator (shown only when animated ticks run for an active job, and until the last job has ended, also when its entry has left the history) | `Role::ProgressIndicator` | `Calculating`, `PROGRESS_NAME` | None |
| The line of the settings, shown or not | `Role::Status` | `Display settings` in English | The notation, the digits, the kind of result and the unit of angles, such as `Decimal · 6 digits · Exact · Radians` |
| The history, with the number of its entries | `Role::List` | `History`, `HISTORY_NAME` | None |
| An entry of the history, in view or not, with its place and whether it is selected | `Role::ListItem` | Its [text](#the-text-of-an-entry) | None |
| A formula of an entry: what was submitted, its value, and the conditions of the value | `Role::Math` | Its linear text, the whole of it when parts are left out | None |
| A line of text of an entry, such as the name of its operation | `Role::Label` | Its text | None |

A flex container has no name of its own, so the calculator's control gives the
root flex column the role `Role::Window` and its name. The input line holds
focus by default and is the default focus of the accessibility tree. The result has
the focus while you [go through its parts](#the-parts-of-a-result), and an entry of
the history while it is [selected](#selecting-an-entry). Tests find
each control only by its role and name with `kosmo_testkit::query::find`, as
[queries](../framework/accessibility.md#queries) describes, and never by
its place in the tree or its identifier.

The main surface is 480 by 200 pixels, in the format `Xrgb8888`
(`SURFACE_WIDTH`, `SURFACE_HEIGHT` and `SURFACE_FORMAT`), and the backend
gets the three fonts of `kosmo-text` as its resources from the constants
`SANS_BYTES`, `MONO_BYTES` and `MATH_BYTES`, which embed the files of its asset
directory.

## Keys

The calculator's binding table adds `Ctrl+D`, `Ctrl+E`, the ten keys for the result,
all with `Alt`, and the two keys `Shift+Execute` and `Ctrl+Shift+Delete` for the
history to the [key map of the host or of the
device](../framework/runtime.md#separate-host-and-device-key-maps-and-scroll-commands).
The formula editing control and an entry of the history bind `Up` and `Down` while
they have the focus, and the entry Execute and Delete too. The result binds the four
arrow keys and Execute (`RESULT_BINDINGS`) while it has the focus.
Where the two key maps differ, the key of `Host` comes first:

| Key | Command | What it does |
| --- | --- | --- |
| A character | `INSERT_TEXT` | Types the character at the cursor. `/` makes [a fraction, `^` an exponent and `sqrt(` a root](#typing-in-two-dimensions) |
| Left, Right | `MOVE_LEFT`, `MOVE_RIGHT` | Moves the cursor through the line and through each part of a fraction, an exponent or another template in it. In [the result](#the-parts-of-a-result) it goes to the part before or after the selected one. `Right` goes from a numerator to its denominator in both |
| `Up`, `Down` | `MOVE_UP`, `MOVE_DOWN` | Moves the cursor to what is above or below it in the formula, such as from the numerator to the denominator. Where there is nothing below, `Down` [selects an entry](#selecting-an-entry) of the history; from there both move to the next older or newer one. In [the result](#the-parts-of-a-result) `Down` goes to the first part inside the selected one, and `Up` to the part around it. In an open menu they move to another row, by `MENU_NAV_BINDINGS` |
| `Shift+Left`, `Shift+Right` | `EXTEND_LEFT`, `EXTEND_RIGHT` | Extends the selection, which [takes in a whole template](../math/two-dimensional-editing.md#moving-and-selecting), such as a fraction or a root, when it leaves a part of one |
| `Ctrl+A` (`Alt+A` on `Device`) | `SELECT_ALL` | Selects the whole line |
| `Ctrl+Left`, `Ctrl+Right`, and on `Host` also `Command+Left`, `Command+Right` | `MOVE_TO_START`, `MOVE_TO_END` | Moves the cursor to the start or the end of the line, also out of a fraction or another template |
| `Ctrl+,`, `Ctrl+.` (`Alt+,`, `Alt+.` on `Device`) | `PREVIOUS_HOLE`, `NEXT_HOLE` | Moves the cursor to the nearest hole before or after it that the line has [for the operation](#operations) |
| Delete | `DELETE_BACKWARD`; at an entry `calc.DeleteEntry`, `DELETE_ENTRY` | Deletes the selection or what is before the cursor. Behind a template, such as a fraction or a root, it moves the cursor into it, and at the start of a part of one it [takes the template apart](../math/two-dimensional-editing.md#deleting). While an entry of the history is selected it [deletes the entry](#deleting-entries) |
| `Ctrl+Shift+Delete` | `calc.ClearHistory`, `CLEAR_HISTORY` | [Deletes every entry](#deleting-entries) of the history |
| `Ctrl+Z` | `UNDO` | Undoes the most recent local edit group on the input line, and when it has none left, [the latest deletion](#deleting-entries) in the history |
| `Ctrl+Y`, `Ctrl+Shift+Z` | `REDO` | Makes again what was undone last |
| `Ctrl+C` (`Alt+C` on `Device`) | `COPY` | Copies the active source (`CommandPalette` query, selected part of the result, selected entry of the history, Formula selection, current exact `ResultView` value, whole Formula line, or while the line is empty a stale `ResultView` value) as an eager sealed clipboard snapshot. [Some copies are refused](#copying) |
| `Ctrl+X` (`Alt+X` on `Device`) | `CUT` | Cuts editable Formula or `CommandPalette` query text, committing source deletion as an atomic undoable edit only after `ClipboardPort::set_clipboard` returns `Ok(())` |
| `Ctrl+V` (`Alt+V` on `Device`) | `PASTE` | Negotiates `application/x-kosmo-math;v=1` or `text/plain` fallback from live clipboard offers (`ClipboardOfferSource`) and pastes atomically into Formula, [as a formula in two dimensions](#operations), or into the `CommandPalette` query `TextInput` |
| `Ctrl+]`, `Ctrl+[` (`Alt+]`, `Alt+[` on `Device`) | `FOCUS_NEXT`, `FOCUS_PREV` | Goes round the window, forwards and backwards and from anywhere in the formula: the input line, [the result](#the-parts-of-a-result), and the entries of the history [from the newest to the oldest](#selecting-an-entry) |
| `Alt+Down`, `Alt+Up` | `FOCUS_DOWN`, `FOCUS_UP` | Goes to what is below or above in the window: from the input line to [the result](#the-parts-of-a-result), from there to the first entry in view, and back |
| `Ctrl+D` | `calc.SwitchOperation`, `SWITCH_OPERATION` | Switches the [operation](#operations) from evaluating the line to differentiating it with respect to `x`, and from any other operation back to evaluating |
| `Ctrl+E` | `calc.NextNotation`, `NEXT_NOTATION` | Shows numbers [in the next notation](#how-numbers-are-shown): from a fraction to a decimal, then to scientific and to engineering notation, and back |
| `Ctrl+M` (`Alt+M` on `Device`) | `OPEN_CONTEXT_MENU` | Opens the calculator context menu (`Popup`) with `Evaluate`, `Cancel`, `Undo`, `Redo`, `Clear Line`, `Operation` submenu, `Display` submenu, `Insert Template`, `Insert Function`, `Scroll Up`, `Scroll Down` and `Clear History`, or the menu of [the result](#the-parts-of-a-result) or of [an entry of the history](#using-an-entry-again) while a part of the one or the other is selected |
| `Ctrl+P` (`Alt+P` on `Device`) | `OPEN_COMMAND_PALETTE` | Opens the command palette, which finds commands by their names: those of the menus except the ones that scroll the history, `Switch Operation`, and those of the result and the appearance. Without a query the first one is `6 Digits`. The commands that remove something [are the last ones](#using-an-entry-again) |
| `Ctrl+T` (`Alt+T` on `Device`) | `OPEN_TEMPLATES` | Opens the [panel of templates](../math/templates-and-catalog.md#opening-a-panel), which has [keys of its own](../math/templates-and-catalog.md#opening-a-panel) |
| `Ctrl+F` (`Alt+F` on `Device`) | `OPEN_FUNCTIONS` | Opens the panel of functions and operations |
| `PageUp`, `PageDown` (`Shift+Up`, `Shift+Down` too on `Device`) | `SCROLL_PAGE_UP`, `SCROLL_PAGE_DOWN` | Scrolls the history by the height that it is shown in. A selected entry is then no longer selected, but the selected part of the result is |
| `Alt+Shift+Up`, `Alt+Shift+Down` | `calc.ScrollResultUp`, `calc.ScrollResultDown`; `SCROLL_RESULT_UP`, `SCROLL_RESULT_DOWN` | Scrolls the result by a line step, and does not move the focus |
| `Alt+PageUp`, `Alt+PageDown` | `calc.ScrollResultPageUp`, `calc.ScrollResultPageDown`; `SCROLL_RESULT_PAGE_UP`, `SCROLL_RESULT_PAGE_DOWN` | Scrolls the result by the height that it is shown in |
| `Alt+Shift+Left`, `Alt+Shift+Right` | `calc.ScrollResultLeft`, `calc.ScrollResultRight`; `SCROLL_RESULT_LEFT`, `SCROLL_RESULT_RIGHT` | Scrolls a result that is wider than the window to the side, by a line step |
| `Alt+N`, `Alt+B` | `calc.NextOmission`, `calc.PreviousOmission`; `NEXT_OMISSION`, `PREVIOUS_OMISSION` | Selects the next or the previous place where [parts of the result are left out](#long-results) |
| `Alt+Enter`, `Alt+Shift+Enter` | `calc.ShowMore`, `calc.ShowLess`; `SHOW_MORE`, `SHOW_LESS` | Shows more at the selected place, or takes the last step back |
| Execute | `EVALUATE_SELECTION`; in the result and at an entry `calc.ReuseResult`, `REUSE_RESULT` | Submits the line with the operation. In the result it [puts the selected part into the line](#the-parts-of-a-result), and at an entry of the history [its result](#using-an-entry-again) |
| `Shift+Execute` | `calc.ReuseInput`, `REUSE_INPUT` | [Goes back to the calculation](#using-an-entry-again) of the selected entry |
| Cancel | `CANCEL_JOB` | Cancels the latest submission while a job of it runs, or else what [comes after it](#disabled-commands) (or dismisses an open menu/dialog via `DISMISS_OVERLAY`) |

Execute and Cancel are the named keys `NamedKey::EXECUTE` and
`NamedKey::CANCEL`; the scripts of the tests give them as the keys with the
HID usages 7:28 and 7:29, Enter and Escape on a PC keyboard, and `Ctrl+D`, `Ctrl+E`,
`Ctrl+Z`, `Ctrl+Y` and `Ctrl+Shift+Z` as their characters with the left Ctrl
(and Shift) modifier keys.

- An edit goes to the Scratchpad's `*_at(..., time)` method with the round's
  injected clock reading (`Out::time()`), and an edit that the line rejects
  changes nothing and [says why](#refused-edits). Consecutive mergeable edits
  merge within 500 ms; losing window focus (`FocusOut`) or moving the cursor
  closes the active undo group, but the key of a [disabled
  command](#disabled-commands) that moves nothing does not. A `/`, a `^`, and a
  bracket or a comma that goes behind a fraction or an exponent are undo steps
  [of their own](../math/two-dimensional-editing.md#undo), and so is the
  template that the name of a function becomes at its `(`. Inserting, deleting,
  undoing and redoing each increase the source version of the line by 1 whenever
  content changes, so the `(` of such a function increases it by 2: once as a
  character and once for the template. Moving the cursor does not increase it,
  also when a `)` or a `,` moves it out of a part of a function.
- Execute prepares the line with the operation, kosmo's [default
  limits](../framework/job-layer.md#jobs-and-bounds) and no time limit, and
  submits it through the calculator's execution port, `Jobs`, which submits,
  cancels and polls jobs on the job layer and never waits for one. A
  submission is a [group of
  jobs](../framework/scratchpad.md#submission-groups), here of the exact job
  alone; the port hands in a whole group, all or none, and answers with one
  identity. A line that
  is empty, incomplete or invalid is not submitted; the input line shows its
  holes. [What is missing](#operations) depends on the operation. In an
  incomplete line Execute moves the cursor to the first hole, also into an empty
  part of a template, such as a denominator. In an invalid line it leaves the
  cursor where it is and [marks the first thing that is
  wrong](#errors-in-the-line).
  Each accepted submission adds an entry to the history and commits
  (clears) the input line's local undo/redo stack while leaving history
  entries immutable; Execute does not wait for a running job, so several jobs
  can run at once, up to the 8 places of the job layer. While no place is free,
  the line is not submitted and stays as it is.
- Cancel cancels the latest accepted submission, every job of its group, while any
  of them has not ended, otherwise the back-computation that runs with those that
  wait, and otherwise the newest of the older submissions that still run. What is
  being cancelled already does not count, so pressing Cancel again goes one step
  on. A job that is cancelled shows no result. Which submission it is and whether
  there is one [comes from the
  Scratchpad](../framework/scratchpad.md#cancelling-and-free-places).
- The operation is the calculator's own state: choosing it changes neither
  the line nor its source version, and submits nothing.

### Typing in two dimensions

`/` puts the operand before the cursor into the numerator of a fraction, and `^`
adds an exponent to it. The cursor goes to the part that is still empty, and
everything that you type goes there until a key moves the cursor out. So press
`Right` once to go on behind a denominator or an exponent. The names `sqrt`,
`rootn`, `abs` and `piecewise` with a `(` make a root, an nth root, an absolute
value and a function by cases. You type these as you would write them on one
line, and their commas and their `)` move the cursor on:

| Keys | Line | As text |
| --- | --- | --- |
| `1/2+1/3` | $\frac{1}{2+\frac{1}{3}}$ | `1/(2+1/3)` |
| `1/2`, `Right`, `+1/3` | $\frac{1}{2}+\frac{1}{3}$ | `1/2+1/3` |
| `x^2`, `Right`, `+1` | $x^2+1$ | `x^2+1` |
| `(x+1)/2` | $\frac{x+1}{2}$ | `(x+1)/2` |
| `(1/2)^2` | $(\frac{1}{2})^2$ | `(1/2)^2` |
| `sqrt(1/4)+1` | $\sqrt{\frac{1}{4}}+1$ | `sqrt(1/4)+1` |
| `rootn(8,3)` | $\sqrt[3]{8}$ | `rootn(8, 3)` |
| `piecewise(x>0,x,-x)` | $x$ if $x>0$, and $-x$ otherwise | `piecewise(x>0, x, -x)` |

- In the last four lines no `Right` is needed. In `(1/2)^2` the `)` leaves the
  denominator, because it closes the bracket in front of the fraction. [Typing
  in two dimensions](../math/two-dimensional-editing.md#typing) has the rules,
  and which operand `/` takes in.
- `Up` and `Down` leave a part as well: `Down` goes from an exponent to the line
  that it stands on. Pressed one after the other they do not always lead back to
  where the cursor was. Behind a fraction, `Up` goes into the numerator, and
  `Down` from there into the denominator.
- The line is not simplified and not put in another order.
- If you want the characters of a function, undo once after its `(`: `sqrt(` is
  there then, and stays characters.
- You can also choose a template or a function from [a
  panel](../math/templates-and-catalog.md) instead of typing its name.
- `Right` goes through the degree of a root before what is under it, and through a
  value of a function by cases before its condition. `Left` goes the other way. A
  `,` goes to the next argument, as in the line.
- That `,` only moves the cursor, so `Backspace` right after it does not take it
  back. It takes the function [apart](../math/two-dimensional-editing.md#deleting):
  `rootn(8,` becomes `8`. To go back to the `8`, press `Right`: the degree comes
  before it, so `Left` leaves the root.
- As long as a part is empty, or a condition has no comparison, the line is not
  complete, and Execute moves the cursor there.

### Refused edits

An edit that the line cannot take changes nothing, and a line of text below the
input says why, in `ColorToken::Error` and in the language of the interface. It
is a label, so a screen reader finds it too. The next key that does something in
the calculator removes it. This holds for typing and deleting, and for `Cut`,
`Paste`, `Undo`, `Redo`, what [comes from the history](#using-an-entry-again) and
what is chosen in [a panel](../math/templates-and-catalog.md#inserting):

| What is refused | Text in English |
| --- | --- |
| A character outside the [character set](../math/one-line-editing.md#the-line) | `This character cannot be typed here` |
| An edit after which the line would have more than 4,096 items | `The line would be too long` |
| A text of more than 4,096 bytes, which is more than the clipboard holds | `The text is too long to insert` |
| An edit after which templates, brackets and minus signs would nest more than 64 deep | `The formula is nested too deep` |
| Taking apart a template in which a bracket has no partner, or a function around a selection that has such a bracket | `Bracket without a partner: add one or delete it first` |

A paste of a text that is no complete formula inserts nothing either, but shows
no text.

### Errors in the line

The input line marks the part of the formula that an error is about, in
`ColorToken::Error` and [with a line below
it](../framework/controls.md#an-error-in-the-formula). There are two sources:

- **An error of kalyx.** While the result that is shown is a current error, its
  [place](../math/formula-conversion.md#error-ranges) is marked: the inner
  fraction of `x/(1/0)`, and all of the line for an error without a place or in
  another text, such as a condition. The result view still gives the place as the
  characters of the [linear
  text](../math/two-dimensional-editing.md#linear-text). A calculation that was
  cancelled or took too long and an internal error have no cause in the line, so
  without a place of their own they mark nothing.
- **A line that kosmo cannot submit.** When Execute meets an invalid line, the
  first invalid part is marked, and the line of text below the input says what is
  wrong with it. The text of a [refused edit](#refused-edits) is shown in its
  place until the next key.

| What is wrong | Example | Text in English |
| --- | --- | --- |
| A run of digits and points that is no number | `1.2.3` in `1.2.3+x` | `This is not a number` |
| A character that no formula has, or a `!` without `=` | `!` in `1+!` | `This character cannot be read` |
| A right bracket without a left one | `)` in `1+)` | `This bracket closes nothing` |
| A comma outside a call or behind its last argument | `,` in `sin(1, 2)` | `This comma is one too many` |
| A condition used as a value, or where a name or an `x = 1` has to stand | `>` in `piecewise(true, x > 0, 1)`, the second `<` in `piecewise(0 < x < 1, 1, 2)`, `==` in `substitute(x, x == 1)` | `A condition cannot be used as a value` |
| An `=` that gives no name a value | `=` in `piecewise(x = 0, x, -x)` | `An = cannot stand here; == compares two values` |
| Something else where a name has to stand | `2` in `derivative(x, 2, 1)` | `Only a name can stand here` |
| A name that gets a value twice | The `x` of `x = 2` in `substitute(x, x = 1, x = 2)` | `This name already has a value` |

No operation of the calculator reads a line in which the ninth text,
`This cannot stand here`, would be shown.

An error is that of one version of the line. Each change of the line removes the
mark, and since undoing is a change too, `Undo` does not bring it back. Moving
the cursor and selecting keep it. Another operation removes the mark of an
invalid line, which can be right for that operation, and a later submission that
of an error of kalyx. The entries of the history have no marks.

## Operations

The calculator submits the line with one of seven operations. The `Operation`
submenu of the [context menu](#context-menu-submenu-and-modal-dialog) and the
command palette choose any of them and mark the chosen one, and so does the [panel
of functions](../math/templates-and-catalog.md#the-operations), without a mark.
`Ctrl+D` switches
from the first to the second, and from any other back to the first:

| Name in English | In the record and the history | What it does | Example, and its result |
| --- | --- | --- | --- |
| `Evaluate` | `eval` | Evaluates the line to an exact value | `1/3+1/6`: `1/2` |
| `Differentiate x` | `diff x` | Differentiates the line with respect to `x` | `x^3`: `3*x^2` |
| `Find Roots in x` | `roots x` | Finds the real roots of a polynomial in `x` | `x^2-2`: `root(-2 + x^2, (-2, -1)); multiplicity: 1; root(-2 + x^2, (1, 2)); multiplicity: 1` |
| `Factor in x` | `factor x` | Factors a polynomial in `x` into irreducible factors | `x^2-1`: `(-1 + x)*(1 + x)` |
| `Expand in x` | `expand x` | Expands a polynomial in `x` | `(x+1)^2`: `1 + 2*x + x^2` |
| `Show Condition` | `fexpr` | Reads the line as a function, and shows the condition under which the result equals it, if there is one | `log(x)`: `log(x)`, with the condition `x != 0` |
| `Solve Inequality in x` | `ineq x` | Solves a comparison, or several joined with `and`, `or` and `not`, for `x` in the real numbers | `(x-1)*(x-2) > 0`: `completeness=complete; solutions=union(Iio(1), Ioi(2)); domain=reals()` |

The variable is always `x`. An irrational root is written as
`root(p, (a, b))`, the only root of the polynomial `p` between `a` and `b`, and
a rational one can be written in this way too: the roots 1/3 and 2/3 of
`9*x^2-9*x+2` are. A line that the operation does not take gives an error, such
as `NotPolynomial`, and `Find Roots in x` of `0`, for which every number is a
root, gives `OutsideDomain`.

[Answers to `:ask`, `:refine` and
`:ineq`](line-mode-terminal.md#answers-to-ask-refine-and-ineq) says how to read
the solution of an inequality. Only with `completeness=complete` does
`solutions=union()` say that there is no solution. Otherwise there can be more
than those that are given, and `residual` is the part that is not solved.

`Solve Inequality in x` reads the line as [a
condition](../math/one-line-editing.md#what-can-stand-where), and the other
operations read it as an expression:

- With this operation, `x^2` misses a comparison: the input line shows a hole
  behind it, and Execute moves the cursor there and submits nothing. `x^2 > 1`
  is complete here and is no line for the others. Choosing an operation changes
  what the line misses, and not the line.
- An entry of the history, and what is copied from it or from the line, is
  written as its operation reads it, so that the text gives the same formula
  again. Such a copy is offered as mathematics too when it is complete as its
  operation reads it, or as an expression.
- A text is pasted as the chosen operation reads it, or else as an expression,
  and [read into
  templates](../math/two-dimensional-editing.md#reading-a-line-into-templates):
  `1/2` is one fraction once it is pasted, and `sqrt(x)` a root. In a part of a
  formula it is read as that part is: `x > 0` can be pasted into the condition
  of a function by cases, whatever the operation is, and into no other part.
  Mathematics and plain text are pasted in the same way. A text that is complete
  as neither, such as `1+`, or a comparison while the operation is `Evaluate`,
  is not pasted (`PasteError::ReadBackFailed`). One that is complete but does
  not fit into the line is a [refused edit](#refused-edits)
  (`PasteError::Rejected`).
- An expression stays one operand where it is pasted: with every operation,
  `x+1` pasted behind `2*` gives `2*(x+1)`. A comparison goes in as it
  is, so `x+1 > 0` gives `2*x+1 > 0` there.

## Results

A job's terminal state goes to the Scratchpad, which writes its outcome
into the entry of its group, and its result goes to the result slot, which
judges it against the line's versions and latest submission. Only a
current result enters the slot and replaces the one that the result view
shows, so a result that arrives after the line has changed since its
submission, or after a later submission, goes only into its own entry. A
job without a result, such as a cancelled one, goes only into its entry.
Neither a result nor its delivery changes the line, its cursor or its
versions. The result view shows a result behind its kind and its source
and settings versions, and marks the result that it shows `, stale` once
the line or the settings change after it, as [the result
view](../framework/controls.md#the-result-view) describes.

While the job of the line as it is runs and there is no older result, the result view
says [that it waits](../framework/controls.md#waiting-and-approximate-results), such as
`pending (source 3, settings 0)`. An older result stays there instead, marked `, stale`.
After a change of the line nothing is waited for, because the result of the job then
goes only into its entry.

A value is shown in two dimensions: `1/2+1/3` gives a fraction, `sqrt(2)` a
root with its line, a piecewise value a brace with its cases, and several
conditions stand below each other. It is drawn as kalyx writes it, so a quotient
with a variable below the line is a product with a negative power: `x^2/(x+1)`
gives `x^2*(1 + x)^(-1)`, with a raised 2 and a raised -1. These are shown as
text, broken into lines where the window ends:

- an error or a state, and a value that is no expression, such as a list of
  roots or the solution of an inequality;
- a condition that is nested deeper than 64 levels, while the other lines of the
  same result stay formulas;
- all of a result whose condition alone has more than 4,096 numbers, names, signs
  and other parts, or would take [too much of a frame](#the-largest-frame). Of a
  value that does, [parts are left out](#long-results).

The text that a screen reader gets, that a copy takes and that the [view model
record](#the-view-model-record) has is the same in both forms. The
[history](#the-history-list) shows its formulas and values in two dimensions
too, each of them with fewer terms where it is long.

A value that holds only under a condition shows it on a line of its own, as
[what a result shows](../math/formula-conversion.md#what-a-result-shows)
describes, and so does the history, there after the word `if`. Below an error of
a kind with an explanation, the result view explains it in the language of the
interface.

### Long results

A long result is a formula like a short one. The result view leaves parts of it
out, breaks it into lines, sets it smaller and is scrolled to the side, as [its
page](../framework/controls.md#long-results) describes:

- `Expand in x` of `(x+1)^40` gives 41 terms. The calculator shows the first and
  the last five of them in lines, with `⋯ 31 terms` between. The
  [terminal](line-mode-terminal.md#formulas-in-two-dimensions) leaves out the
  same terms.
- `Alt+N` and `Alt+B` go through the places where something is left out, and the
  result scrolls to the selected one. `Alt+Enter` shows more there: in the
  example ten terms at each end, then all 41. Without a selected place it begins
  at the first. `Alt+Shift+Enter` takes the last step back.
- What was opened stays open when the line is edited and when the text size or
  the contrast changes. Another result begins closed, and so does a number in
  [another notation](#how-numbers-are-shown), of which other digits are left out.
- When a part does not fit into the window, such as a number with 80 digits, the
  result is set one step smaller. When it does not fit then either, the result is
  scrolled to the side with `Alt+Shift+Left` and `Alt+Shift+Right`.
- Nothing of this submits a job or changes the text of the result, which is
  [copied](#copying) and read out as a whole.

### The parts of a result

`Alt+Down` or `Ctrl+]` goes from the input line to the result and selects its whole
value. From there the arrow keys go through the parts as [the result
view](../framework/controls.md#the-selected-part) describes: `Down` to the first part
inside, `Up` to the part around, `Left` and `Right` to the one beside it, also to the
condition and the assumptions. In `5/6`, `Down` goes to the `5` and `Right` from there
to the `6`. `Alt+Up` and `Ctrl+[` go back to the line, whose text and cursor are as they
were. `Down` alone goes from the line to the history as before and passes the result by.
A result that is an error or a state has no parts, so these keys pass it by too.

- `Ctrl+C` [copies](#copying) the selected part.
- Execute, the command `Reuse Result`, puts it into the line, at the cursor or in the
  place of what is selected there, as a formula in two dimensions and in brackets where
  the line needs them: the denominator of `1/(x+1)` behind `2*` gives `2*(x+1)`, and in
  an empty line `x+1`. The brackets that a fraction bar or an exponent replaces, and any
  others around the whole part, come along only where they are needed. The focus goes
  back to the line then, one undo takes the part out again, and the history stays as it
  is. A part of the value comes without the condition and the assumptions of the result.
  The line below the input names them, as for [an entry](#using-an-entry-again).
- What the line does not take stays where it is, and the line below the input says why
  with the reason that [the menu](#disabled-commands) shows: a sign, a condition, the
  terms, factors or digits behind a mark `⋯`, or any part of a result that is no formula
  of the line, such as a solution. A mark in a formula of many levels does go into the
  line when it leaves out one operand.
- What is typed goes into the line, and the focus with it. So it does with a paste, undo
  and redo, and with the panels of templates and functions. The menu of the result, which
  has `Reuse Result`, `Show More`, `Show Less`, `Next Omission`, `Previous Omission`,
  `Undo` and `Redo`, and the command palette leave the part selected, and so do
  scrolling, another text size and another contrast.
- After an edit of the line the result is stale. It still has its parts, and they are
  copied and reused as before. Another result starts at its whole value. If that has no
  parts, the focus goes to the line.
- In [another notation](#how-numbers-are-shown) the whole number is selected where a
  part of it was, such as the `1` of `1/3`, and stays selected when fractions come back.
  A part of a formula stays selected. The copy and what goes into the line are the exact
  number, as of every result.
- `Alt+N`, `Alt+B`, `Alt+Enter` and `Alt+Shift+Enter` go through [what is left
  out](#long-results) in the result too, and with the focus in the line they select
  nothing else.
- Delete, `Shift+Execute` and `Ctrl+X` do nothing in the result. `Alt+Left` and
  `Alt+Right` are for places beside each other, which this window does not have. They go
  from the line or the result to a place that reaches further to that side, if there is
  one, so `Alt+Right` can leave the result, and `Alt+Left` does not go back.

### Copying

A copy of the result, or of the selected entry of the history, takes the exact
value with its condition, whatever the screen makes of it. So does the copy of the
result while its whole value is [selected](#the-parts-of-a-result). The copy of a part
inside it, or of a condition, takes that alone, with what is left out in it:

- The copied text is the display text of the value. When the value has a
  condition or assumptions, the lines `condition: ...` and `assumptions: ...`
  follow it.
- A value without either, or a part of it, is offered as mathematics and as plain text
  when it is [of a kind that is read back](../math/formula-conversion.md#value-kinds)
  and a line can hold its text, as [copying a
  part](../math/presentation-tree.md#copying) describes. Any other copy is offered as
  plain text only, so a condition is never lost in a formula line.
- Where the screen [leaves parts of the result out](#long-results), the copy has
  them all the same. The line of text below the input then says `Copied in full,
  with what is left out here`. An entry of the history [has less
  room](#the-largest-frame) than the result, so it can say this of a value that the
  result shows whole.
- A number in [another notation](#how-numbers-are-shown) is copied as the exact integer
  or fraction. The `≈` before a rounded one says already that it is rounded, so nothing
  is said below the input unless digits are left out of what is shown.
- Once the line has changed after its result, the line is copied, and the stale
  result only while the line is empty. A part of it that is selected is copied all the
  same.
- An entry without a value gives its input.

In two cases nothing is copied or cut. The clipboard and the line stay as they
are, and the line of text below the input says why, in the language of the
interface and until the next key that does something in the calculator:

| What is not copied | Text in English |
| --- | --- |
| A text of more than 4,096 bytes: a part of the line or all of it, a result or a part of it, or an entry of the history. It is never cut short, and an entry does not give its input for a value that is too long | `Not copied: the text has 4097 bytes, and the clipboard takes 4096`, with the number of its bytes |
| A part of the line, or all of it, with a hole that the line has there, such as `1/` without a denominator or `x 1/2` without the sign between the two. The text of a copy has nothing that shows a hole, and can read as another formula, here as the call `x (1/2)` | `Not copied: something is missing in the formula` |

A part that only ends beside a hole misses nothing itself, such as the `2` of
`2x`, where a sign is missing, or the `+1` of an inequality `x+1` that has no
comparison yet. All of that inequality is copied too, because it is an expression. A
part that is no formula for another reason, such as the `x+` of `x+1`, is copied as
plain text.

### How numbers are shown

kalyx gives exact results, and a number comes as an integer or a fraction. The submenu
`Display` of the context menu and the command palette choose how the calculator writes
it:

| Command | `calc.` | `2/3` |
| --- | --- | --- |
| `Fraction Notation`, at the start | `NotationFraction` | `2/3` |
| `Decimal Notation` | `NotationDecimal` | `≈ 0.6666666667` |
| `Scientific Notation` | `NotationScientific` | `≈ 6.666666667×10⁻¹` |
| `Engineering Notation`, whose power of ten is a multiple of 3 | `NotationEngineering` | `≈ 666.6666667×10⁻³` |
| `Next Notation`, the key `Ctrl+E` | `NextNotation` | The next one in this order, and then the first |
| `6 Digits`, `10 Digits`, `12 Digits`, `30 Digits`; 10 at the start | `Digits06`, `Digits10`, `Digits12`, `Digits30` | With 6 digits as a decimal `≈ 0.666667` |

- The menu and the palette have a mark at the notation and at the number of digits that
  are chosen. A fraction has no digits to choose, so a number of digits shows decimals
  when fractions were shown. The number of digits stays when the notation changes, also
  through fractions.
- [Numbers in another
  notation](../math/presentation-tree.md#numbers-in-another-notation) says how a number
  is rounded and which one has a power of ten. A number that is rounded stands behind
  `≈`, and what a screen reader says and the [record](#the-view-model-record) has the
  word `approximately` before it, in the language of the interface. `5/4` is `1.25`, with
  neither. In the history a rounded value stands behind `≈` and not behind `=`.
- Only a value that is a number as a whole changes. A formula such as `x/3` keeps its
  fractions, and so do a condition, a set, a list of roots and a state. Of a value with
  a condition the number alone changes.
- The result, also a stale one, and all entries of the history change at once, and what
  comes later is shown in the same way. Nothing is computed again: no job is submitted,
  and the versions of the line and of the settings stay as they are. The history stays
  [where it is](#scrolling).
- What is [copied](#copying) and what is used again, of [the
  result](#the-parts-of-a-result) or of [an entry](#using-an-entry-again), is the exact
  number in every notation: `1/3`, and never `0.3333333333`.
- The settings hold until the calculator ends. They are not saved.

The line above the history says the settings, such as `Fraction · 10 digits · Exact ·
Radians`: the notation, the digits, that results are exact, and that angles are in
radians. The last two cannot be changed yet. When the window is too narrow for the text,
its last parts are not there, and when it is [too low](#scrolling), the whole line is
not. Assistive technology always gets all four.

Six commands of the submenu wait for a later release of kalyx and are
[disabled](#disabled-commands) until then: `Show Exact and Approximate`, `Show Approximate
Only`, `Show Polar Form`, `Use Degrees`, `Use Hexadecimal` and `Use Complex Domain`.

## The history list

The list shows every entry of the Scratchpad's
[history](../framework/scratchpad.md#history), which keeps those of at most the
last 32 accepted submissions, the newest at the top. An entry has these lines:

- the name of its [operation](#operations), such as `Differentiate x`, unless it
  is `Evaluate`;
- the submitted line, [as its operation reads it](#operations), in two
  dimensions;
- its value, in two dimensions too. After `Evaluate`, `Factor in x`, `Expand in
  x` and `Show Condition` it stands behind a `=`, because it is equal to the line
  above; a derivative, the roots and the solution of an inequality are not. A [rounded
  number](#how-numbers-are-shown) stands behind a `≈` instead. For a
  submission without a value it is a line of text: an error or a state as the
  result view writes it, for a job that ended without a result
  `internal error (source S, settings T): ` and the reason, such as `the job was
  cancelled`, or `pending` while the job runs;
- under a value, its condition after `if` and its assumptions after `assuming`,
  one below the other when there are several.

The words are in the language of the interface. An entry never shows `, stale`:
its result belongs to its own submission.

Only the entries in view, also in part, are laid out and drawn, so a step through
a history of 32 entries costs no more than what it shows. Assistive technology
gets all of them; one that is not in view has [no bounding
box](../framework/accessibility.md#bounding-boxes-and-scrolling).

### Selecting an entry

`Down` selects the first entry in view when the formula has nothing below the
cursor. From there `Down` and `Up` go to the next older and to the next newer
entry, `Down` on the oldest one does nothing, and `Up` on the newest one goes back
to the input line, whose text and cursor are as they were. `Up` in the input line
never goes to the history. `Ctrl+]` and `Ctrl+[` go to the next older and to the
next newer entry too, and they do so from anywhere in a formula and in a ring: behind
the oldest entry comes the input line, then [the result](#the-parts-of-a-result) while
it has parts, and then the newest entry. A selected entry has
the focus and is marked by the colour of a selection and a frame, and `Ctrl+C`
copies its value.

- The selected entry comes into view with its whole height, and the list moves no
  further than that needs. Through an entry that is higher than the list the
  arrow keys first scroll by line steps, down to its end or up to its start, and
  then go to the next one.
- When an entry in view changes its height, because its value arrives or because
  the text size changes, the selected entry stays in view. Without a selected
  entry the first one in view stays where it is, but a list that shows its
  beginning goes on showing it, so that a new entry appears there. When the
  entries from there to the last one no longer fill the view, the history shows
  its end, and the entries above come further into view.
- What is typed or pasted while an entry is selected goes into the input line, at
  its cursor, and the focus goes back there. So it does with undo and redo, and
  when the history scrolls by a page or from the context menu. The [menu of the
  entry](#using-an-entry-again) and the command palette leave the entry selected.
- Keys that are pressed so quickly that they come together act one after the
  other, each where the one before it has led. The window does some things only
  after all of these keys, so these can differ from keys that come one at a time:
  - The scroll place, and with it the first entry in view, where `Down` starts. An
    entry that is selected and left again at once does not come into view, and page
    steps add up beyond an end that was not in view before them.
  - What comes together with the Execute before it, because the submission is
    accepted only after these keys. `Ctrl+]` and `Ctrl+[` go round the entries without
    the new one, unless they stop at the result first, `Undo` still takes back an edit
    that was submitted, and what is typed cannot be undone later. `Cancel` does not
    find the new calculation: it cancels an older one that still runs, or nothing.
    `Down`, the menus and `Clear History` wait for the new entry.
  - `Copy`, `Cut` and `Paste`, which use the clipboard after these keys: the last
    `Copy` or `Cut` of them, and then the last `Paste`. When the line, its cursor or
    its selection has changed since the `Cut` or the `Paste`, that one changes
    neither the clipboard nor the line.
    So a `Paste` right behind a `Cut` does nothing, because the cut has changed the
    line. The note that the copy of an entry is whole comes then too: it stays until the
    next key, and in the place of what a key behind the `Copy` has said.
  - `Ctrl+,` and `Ctrl+.` behind a key that changes the operation. They look for the
    holes that the line has for the operation of before.
  - What comes behind the key that opens a menu, the command palette or a panel. It
    does not go into what opens: it acts in the window, or it is lost, because what
    opens takes the focus. `Up`, `Down`, `Ctrl+]` and `Ctrl+[` are lost with all keys
    behind them, and so is every key behind `Ctrl+M`, `Ctrl+P`, `Ctrl+T` or `Ctrl+F` at
    a selected entry and in the result.
  - When the window loses the focus at that very moment, the keys that have not
    acted yet are lost, typed characters too.
- The window can lose the focus and get it back, and the same entry is selected.

### Using an entry again

While an entry is selected, these commands use it. The focus goes back to the
input line then, and one undo takes back what they did:

- `Reuse Result`, the key Execute, puts the value of the entry into the line, at
  the cursor or in the place of the selection, as a formula in two dimensions and
  in brackets where the line needs them. The current operation stays. When the
  value has conditions or assumptions, they are not in the line, and a line of
  text below the input names them: `Not in the line: if x > 1`. When they are
  longer than 40 characters, it shows their beginning.
- `Reuse Input`, the key `Shift+Execute`, goes back to the calculation of the
  entry: its formula takes the place of the whole line, and its
  [operation](#operations) becomes the current one. When that changes the
  operation, a line of text below the input names the new one, because nothing
  else in the window does: `Current operation: Differentiate x`. Execute then
  submits the same calculation again. This is a step for undo also when the line
  has the same formula already, as after a submission.

The undo that takes the old line back takes the operation of before back with it,
and the redo brings both again. When you change the operation yourself in between,
that one stays.

`Ctrl+M` opens the menu of the selected entry, with `Reuse Result`, `Reuse
Input`, `Delete Entry`, `Clear History`, `Undo`, `Redo` and the submenu `Scroll`.
Which of them are [disabled](#disabled-commands), and why, is asked for this
entry. The command palette has the first four too, for the same entry. It lists
the commands that remove something, `Clear History`, `Clear Line` and `Delete
Entry`, behind all others, whatever the query is. So one of them is the first
option, which Enter runs, only when no other command matches.

There is one line of text below the input. It is a label in the language of the
interface, a new one takes the place of the one before, and leaving the window
does not remove it. A [refused edit](#refused-edits), what is said about [a
copy](#copying) and the conditions stay until the next key that does something in
the calculator, and the operation until the line or the operation changes, or until
Execute submits the line or finds it wrong.
Without any of these it says what is [wrong with the line](#errors-in-the-line), or
else which [argument](../math/templates-and-catalog.md#the-argument-at-the-cursor)
is being written.

### Deleting entries

- `Delete Entry`, the key Delete, which the menus show as `Backspace`, deletes the
  selected entry. The next older entry is selected then, or else the next newer
  one. When none is left, the focus goes to the input line. Holding the key
  deletes one entry only, and nothing in the line after it.
- `Clear History`, the key `Ctrl+Shift+Delete`, deletes every entry, from
  anywhere, and the focus goes to the input line. It does not ask first, because
  undo brings the entries back.
- Undo brings a deleted entry, or all that were cleared, back to their place, with
  their results; none of them is selected. It [first takes back the edits of the
  line](../framework/scratchpad.md#one-undo-for-the-line-and-the-history) since
  the last submission. The menus and the command palette name what the next undo
  and redo change: `Undo Edit`, `Undo Delete Entry` or `Undo Clear History`, and
  the same with `Redo`.
- The result view goes on showing the result of an entry that was deleted, and a
  job goes on when its entry is deleted.

### The text of an entry

Assistive technology, the [view model record](#the-view-model-record) and the
tests know an entry by one text:

```text
job <n>: <operation> <input> => <outcome>
```

with `<n>` the number of the group, which is that of its first job,
`<operation>` as the [table of operations](#operations) writes it,
`<input>` the submitted line and `<outcome>` written as the history of the
line-mode terminal writes it, for the entry's own versions: the first line
of its result, such as `value (source 3, settings 0): 2*x`, with the lines
of a condition and of assumptions below it, or how it ended without one. A number is
in the [notation that is chosen](#how-numbers-are-shown), which the terminal does not
have, such as `value (source 3, settings 0): approximately 0.3333333333`. The text
is bounded and escaped as the result view bounds and escapes its result:

- The parts of the text have at most `MAX_ENTRY_BYTES`, 896, bytes together,
  without the notes on what was cut. The condition and the assumptions together
  take at most half of them, and the first line takes the rest. In that line what
  stands before `=>` and what stands behind it have half each, and one of them
  more when the other needs less. So a long input never pushes its outcome out of
  the text, and a long value never its condition. A part that is longer keeps its
  longest beginning that ends on a UTF-8 character boundary, followed by
  ` ... (L bytes)` with the length `L` of the part. The word `approximately` counts and is
  never cut.
- Then every character outside 0x20 to 0x7E is written as `\u{h}`, its code
  point in lowercase hexadecimal digits, so a name with a control character
  or a character that changes the direction of text never reaches the list
  item. Only the word `approximately` is there as the language of the interface writes
  it, such as `ungefähr`. An outcome or a formula that an entry shows as a line of text
  is escaped in the same way.

### The largest frame

An entry draws at most `MAX_ENTRY_ITEMS`, 808, items of a display list and
`MAX_ENTRY_COMMANDS`, 100, commands, the submitted line and the value at most 280
and 32 of them each, and the conditions 170 and 16. Of a long formula the entry
leaves out what the [result view](#long-results) leaves out before anything is
opened there, and more, in up to three steps, when the rest would still draw too
much. One that does not fit even so is a line of its text, cut with ` ...`. The
accessibility node of the formula is named by the whole text either way.

With that the largest frame is within one display list, which holds at most 65,536
items and 16,384 commands. The drawing pass would refuse a frame that is too long
as a whole:

| Part of the window | Items at most | Commands at most |
| --- | --- | --- |
| The input line, [in two dimensions or as text](../framework/controls.md#the-formula-editing-control) | 20,480 | 8,256 |
| The result, [in two dimensions](../framework/controls.md#the-result-view), whole or with parts left out, which is more than one that is text can have | 16,384 | 4,096 |
| The 32 entries of the history, all in view | 25,856 | 3,200 |
| All else: the line of text below the input, the progress bar, what marks the selected place of the result, the line of the settings, and the groups around the parts | 384 | 128 |
| Together | 63,104 | 15,680 |

The build of `kosmo-calc` fails when a sum is more than a display list holds.
An input line that would have more items than its bound, more than 8,192 nodes or
too many levels is drawn as one line of text around the cursor. It can still be
edited and submitted.

## Scrolling

The input line stays at the top of the window. Below it the result has a vertical
`ScrollView` and the history is a `ScrollList`, and scrolling one does not move
the other. In the view of the result is one along `Axis::X`, which is
[wrapping](../framework/controls.md#scroll-views):

- The input line is as high as its formula while that leaves at least three
  lines of text to what is below it. A higher one gets the height that remains
  but these three lines, or half of the height where that is more. It has no
  scroll view and no keys that scroll it: the formula is moved by whole pixels so
  that the cursor is in view. A formula that is wider than the window is moved to
  the left and to the right in the same way and never broken into lines.
- The line of the [settings](#how-numbers-are-shown) is there when it leaves at least two
  lines of text, one for the result and one for the history. Otherwise it is not there
  at all, and neither is the gap beside it. A high formula, a text below the input, which
  can be two lines long, and the progress bar leave less room, and so does a larger size
  of the text. In this window the line is always there at 100%, in English and in German.
  At 150% a fraction with a text below it is enough to take its place, and at 200% a
  fraction alone.
- The result is as high as its content while that leaves at least one line of
  text to the history. A higher one gets the height that remains but that line,
  or half of the height when less than two lines remain, and scrolls in it. The
  input line, the line of the settings and the result each have a [limit of the flex
  container](../framework/layout.md#grids-flex-fixed-height-containers-bands-and-frames),
  in this order, so what one leaves is shared by the others.
- The history gets the rest: it has the weight `1`. Each entry in it is a `Grid`
  of one column, with a margin.
- The keys `PageUp` and `PageDown` scroll the history by its height, and `Scroll
  Up` and `Scroll Down` in the menus by a line step. `Up` and `Down` do not scroll
  it, they [select an entry](#selecting-an-entry) and bring it into view.
  [With `Alt`](#keys) the page keys scroll the result, `Alt+Shift+Up` and
  `Alt+Shift+Down` scroll it by a line step, and `Alt+Shift+Left` and
  `Alt+Shift+Right` scroll it to the side. The command palette has the [ten
  commands](#keys) of the result too. Of the menus only the one of [the
  result](#the-parts-of-a-result) has some, the four for what is left out.
- The result of a new submission starts at its top, at the left. An edit, which makes
  the result stale, a change of the contrast, one of the text size and one of the
  notation leave it where it is, as far as its new height allows. In another notation
  only what is newly selected comes into view: the whole number in the place of a
  [part of it](#the-parts-of-a-result), such as the `1` of `1/3`, or a mark of what is
  [left out](#long-results), when the number has another form in which a mark is still
  selected. So it is from a long fraction to its decimal, but not back. The history
  stays at its start in another notation. Further down the entry at its top stays there,
  or the next one comes there when that entry has become too low to reach into the view.
  When the entries from there to the last one no longer fill the view, the history shows
  its end, and the entries above come further into view. A
  [selected entry](#selecting-an-entry) stays in view.

`Part::scrolled` delegates `Control::scrolled` and `Part::listed` delegates
`Control::listed`, so the offsets and the place of the list as the layout clamped
them write back into the presentation state, and steps beyond an end that is in
view do not add up.

## Context menu, submenu, and modal dialog

`Calculator::command_states(profile)`, `Calculator::menu_model(profile)`, and
`Calculator::popup_menu_model(profile)` compute menu enabled, checked, and
active-keymap shortcut state from the model as a single source of truth. The
interactive popup context menu (`popup_menu_model`) exposes `Evaluate`,
`Cancel`, `Undo`, `Redo`, `Clear Line` (enabled with non-empty input), the
1-level `Operation` submenu with the seven [operations](#operations), the `Display`
submenu with [how numbers are shown](#how-numbers-are-shown), `Insert Template` and `Insert Function`, which open [the
panels](../math/templates-and-catalog.md), `Scroll Up`, `Scroll Down` and `Clear
History`, the same while a job runs;
`Calculator::context_menu_model(profile)` gives it, or the menu of [the
result](#the-parts-of-a-result) or of the [selected entry](#using-an-entry-again) while
the focus is there. The production auxiliary surface driver
(`CalcAuxSurfaces`, `preferred_popup_size`, and `step_aux_surfaces` in
`desktop/calc/src/run.rs`, wired into `step_animated_round`, `run_animated`,
and `run_to_idle` with a caller-owned `CalcAuxSurfaces` and main surface ID)
handles opening and closing `Popup` surfaces, also those of the panels, and modal
`Dialog` surfaces, structured
`RoundEnd::closed_surfaces` (`SurfaceClosed`) and `SurfaceLost` recovery,
`sync_focus` freshness invalidation, and modal focus tree
attachment/synchronization. Popup sizing defaults to `preferred_popup_size`,
which adds up the rows of the menu at the active font tier, with one more line
for each [reason](#disabled-commands) and for each shortcut that is too long to
stand beside its title, and stays 16 pixels lower than
`shell.size(main_surface)`: `320×184` on the standalone `480×200` calculator
output, and less when trusted or shell bars reserve vertical space. A shortcut
stands below the title when it and the longest word of the title have more than 18
characters together, as `Ctrl+Shift+Backspace` always has. The width
grows with the font tier up to that of the main surface: 400 pixels at 125% and
480 at the two largest tiers there. At the standard font tier `Evaluate`
through `Clear Line` fit in `320×184` when none of them shows a reason. The
`Operation` submenu, like `Display`, opens beside the menu and takes half of the width. A popup
that is narrower than the menu asks for, as at the largest font tier in a window
of 480 pixels, has no room for the two side by side: there the submenu opens
below the menu, over the whole width, and gets two thirds of the height.
`build_menu_view` wraps the root `Menu` and the open `Submenu` each in a vertical
`ScrollView` that follows [the selected row](#the-selected-row), so the rows
below scroll into view on compact outputs. Opening a context menu binds a
`MenuTarget` to
the live `EffectiveGen`, renders a `Menu` (and optional depth-1 `Submenu`) onto
a `Popup` auxiliary surface via `App::surface_view`, keeps disabled entries
visible and non-executable, and closes without executing if the server
`FocusGen` advances. Selecting `Clear Line` opens a modal `Dialog::application`
(`"Clear Input"`, `Role::Dialog`) that traps the focus. The [keys](#keys)
`Ctrl+]` and `Ctrl+[` move it between `Clear` and `Cancel` and wrap around, and
either confirmation or cancellation returns it to the input line. The line-mode
terminal frontend (`desktop/kosmo/src/terminal.rs`) also bridges canonical line
inputs through `line_to_key_events` / `enter_with_keymap` using the same
`KeyMeaning -> CommandId` keymap resolution while preserving its zero-termios
line-mode contract.

### Disabled commands

The menus, the command palette and the key of a command take one answer to
whether it can run now. So a command that a menu or the palette shows disabled
does not run by its key either; the key of `Evaluate` only [shows the first
hole](#keys) of an incomplete line or [marks what is
wrong](#errors-in-the-line) in an invalid one. And a command chosen in a menu or the palette
that was opened before the calculator changed is asked about again. In these
cases a disabled command says why, on [a line of its own in its
row](../framework/controls.md#menus-submenus-and-modal-dialogs):

| Command | When it cannot run | Reason in English |
| --- | --- | --- |
| `Evaluate` | The line is empty | `The line is empty` |
| `Evaluate` | The line has a hole or an invalid part, so it is [not complete](../math/one-line-editing.md#completeness) | `The line is incomplete or invalid` |
| `Evaluate` | No place in the job layer is free for another job | `Too many calculations at once` |
| `Cancel` | No job runs | `No calculation is running` |
| `Cancel` | Every job that runs is being cancelled already | `The calculation is being cancelled` |
| `Undo` | There is no local edit and no deletion to undo | `Nothing to undo` |
| `Redo` | There is no undone edit or deletion to redo | `Nothing to redo` |
| `Clear Line` | The line is empty | `The line is empty` |
| `Reuse Result`, `Reuse Input`, `Delete Entry` | No entry of the history is selected, and for `Reuse Result` no part of the result either | `No entry is selected` |
| `Reuse Result` | The job of the entry still runs, or ended without a result | `There is no result` |
| `Reuse Result` | The result is an error | `The result is an error` |
| `Reuse Result` | The result is a state, such as `Undecided` | `The result is not a value` |
| `Reuse Result` | The result is no formula, such as the roots or the solution of an inequality, or kosmo cannot read it back | `The line cannot take this result` |
| `Reuse Result` | The selected [part of the result](#the-parts-of-a-result) is no operand, such as a sign or a condition, or kosmo cannot read it back | `The line cannot take this part` |
| `Reuse Result` | The line refuses it | The text of the [refused edit](#refused-edits) |
| `Clear History` | The history has no entry | `The history is empty` |
| `Show Exact and Approximate`, `Show Approximate Only`, `Show Polar Form`, `Use Degrees`, `Use Hexadecimal`, `Use Complex Domain` | Always, until a later release of kalyx [supports it](#how-numbers-are-shown) | `Not supported by this version of kalyx` |

- `Copy`, `Cut` and `Paste`, which depend on what they would copy or on the
  clipboard, show no reason when they are disabled. `Copy` and `Cut` stay enabled for
  a text that is too long or has a hole, and [say so](#copying) when they are used. No
  other command is ever disabled.
- A running job by itself disables no command: the line can be edited, and
  submitted again, while it runs. Only when every one of the 8 places of the job
  layer is taken can the line not be evaluated, until a job has ended. A job
  that was cancelled before it started keeps its place until the job in front of
  it has ended. `Evaluate` needs as many free places as the submission has jobs.
  Every operation submits one job now. A pair of an exact and an approximate job
  needs two places, so with one place left it is disabled for the same reason.
  The reasons of an empty and of an incomplete line come first.
- Right after a submission there is no edit to undo, since a submission commits
  the edits of the line. When an entry was deleted before, undo [brings it
  back](#deleting-entries) then. There is nothing to redo.
- What a job that has not ended leaves possible is in the table below. A
  back-computation computes the approximation of an earlier result again; nothing
  in the calculator starts one yet. Undo and redo are those of the edits of the
  line and those of the history.
- `Cancel` asks every job of the latest submission to end. When none of them runs,
  it ends the back-computation that runs and drops those that wait, and when there
  is none either, it ends the newest of the older submissions that still run.
- The names of the commands, the titles of the menus and the reasons come from
  the [message catalog](../framework/localization.md) in the locale that
  `Calculator::set_locale` sets, English by default; `kosmo calc` has no option
  for it. So do the reason of a [refused edit](#refused-edits), what is [wrong
  with the line](#errors-in-the-line) and the description of where the cursor is
  in the formula, and everything in the panels of templates and functions but what
  is typed. The `Clear Input` dialog and
  the [constant names](#the-window-and-its-controls) of the window's controls
  and of the palette's query, list and scroll view are in English in every
  locale.

| Command | While a submission runs | While only a back-computation runs |
| --- | --- | --- |
| `Undo` | Works | Works |
| `Redo` | Works | Works |
| `Cut` | Works | Works |
| `Paste` | Works | Works |
| `Clear Line` | Works | Works |
| `Context Menu` | Works | Works |
| `Evaluate` | Works | Works |

### The selected row

The context menu, its open submenu and the command palette each scroll in their
popup so that the whole height of the selected row is in view, its reason
included; a row higher than the popup, or than its part of it when the submenu is
below the menu, shows its beginning. A text wraps between words, and in a window
480 pixels wide each word has room, in English and in German.

- The view is built before the layout, so its offset is an estimate from the
  active font tier with one line for each text. After the round,
  `step_aux_surfaces` compares the selected row with the layout and corrects
  the offset if a text that wraps made the estimate fall short.
- It compares once for each selection, so a list that the user scrolls with
  `PageUp` or `PageDown` stays there until the selection, the query, the open
  submenu, the appearance or the size of the popup changes.

## The view model record

`Calculator::record` gives the lines that say what the calculator shows,
from its own state alone, without the platform, the backend or a time:

- `operation <name>`, what Execute submits, such as `operation eval` or
  `operation diff x`, as the [table of operations](#operations) writes it;
- `input <value> cursor <path>`: the value of the input line, with `□`,
  U+25A1, for each hole, and where the cursor is. On the line itself that is its
  index, such as `cursor 3`. In a part of a template it is the way there
  from the outside, the index of each template and the name of its part, and then
  the index in that part: `cursor 1.exponent.0` is the start of the exponent that
  is item 1 of the line. The parts of a fraction are `numerator` and
  `denominator`, those of a root `radicand` and `degree`, that of an absolute
  value is `content`, and those of a function by cases are `condition`, `value`
  and `otherwise`;
- `display <notation> <digits>`, such as `display decimal 6`, when the
  [settings](#how-numbers-are-shown) are not those of the start; the notation is
  `fraction`, `decimal`, `scientific` or `engineering`;
- `result -` for an empty result view, or `result <text>` for each line of
  its text, which is the same when it is drawn in two dimensions, also when it is that
  of a result that is waited for;
- `history <count>` with the number of entries of the history, and then for
  each of them, newest first and whether it is in view or not, `entry <k> <text>`
  with its place in the list, from 1, for each line of its
  [text](#the-text-of-an-entry);
- `selected <k>` with the place of the [selected entry](#selecting-an-entry), or
  `selected value <text>`, `selected condition <text>` or `selected assumptions <text>`
  with the text of the selected [part of the result](#the-parts-of-a-result) while the
  focus is in the result, and no such line without either.

No line holds a line feed, a tab or another control character. The record
is the `view` part of the records that the [script
runner](../framework/platform-interface.md#the-script-runner-and-its-records)
writes at each checkpoint, and `kosmo calc` writes it as its output.

## The scripts and their expected records

Two event scripts in `desktop/calc/tests/scripts/` replay the derivative of
`x^2`, changed to `x^3` and submitted again, which the [first integration
target](../../scope.md#first-integration-target) describes. Both switch to
differentiating with `Ctrl+D`, type `x^2` and submit it as job 1, then
delete the `2` in the exponent, type `3` and submit `x^3` as job 2. Their jobs
run on the
controllable backend of the job layer, whose plan reports, for each job by
its submission order, the output line of kalyx 0.2.0 that the tests of the
[resubmitted input](../framework/resubmitted-input.md) record: `2*x` at
source version 3 for job 1 and `3*x^2` at source version 5 for job 2. The
test's release plan opens the gate of job 1 once a number of key events has
been handled, so the scripts hold only key presses and releases, times and
checkpoints:

- `cancel.script`: job 1 waits at a gate before its request while the line
  is changed, and Cancel cancels it there, before job 2 is submitted. It
  ends cancelled without running its request, and the result view never
  shows a result of it.
- `late.script`: job 1 runs its request at once, but its end is held until
  a press of Shift after job 2 has ended. Job 2 is submitted with the cursor
  at the start of the exponent. Its result is current and shown;
  that of job 1 arrives late and goes only into its own entry.

The view model records of `late.script` at its three checkpoints are:

```text
operation diff x
input x^2 cursor 1.exponent.1
result pending (source 3, settings 0)
history 1
entry 1 job 1: diff x x^2 => pending
```

```text
operation diff x
input x^3 cursor 1.exponent.0
result value (source 5, settings 0): 3*x^2
history 2
entry 1 job 2: diff x x^3 => value (source 5, settings 0): 3*x^2
entry 2 job 1: diff x x^2 => pending
```

```text
operation diff x
input x^3 cursor 1.exponent.0
result value (source 5, settings 0): 3*x^2
history 2
entry 1 job 2: diff x x^3 => value (source 5, settings 0): 3*x^2
entry 2 job 1: diff x x^2 => value (source 3, settings 0): 2*x
```

The expected records `desktop/calc/tests/data/cancel.record` and
`late.record` hold, at each checkpoint, the view model record, the display
list of the main surface and the digest of its pixels, in the runner's
format. Two additional event scripts exercise local undo and per-line
isolation without changing `cancel.record` or `late.record`:

- `undo.script` (with `desktop/calc/tests/data/undo.record` and
  `undo-server.pixels`): types `1+2` within 500 ms and `+3` past 500 ms,
  undoes both groups with `Ctrl+Z`, redoes them with `Ctrl+Y` and
  `Ctrl+Shift+Z`, submits `1+2+3` at source version 9, and verifies that a
  subsequent `Ctrl+Z` is a no-op after the accepted submission commits the
  local undo stack.
- `undo-isolation.script` (with `desktop/calc/tests/data/undo-isolation.record`
  and `undo-isolation-server.pixels`): drives two independent calculator
  clients over `kosmo-server-headless` with `ActivateView` focus switches,
  verifying that `FocusOut` closes an active undo group even within 500 ms,
  that each client's undo and redo stacks remain completely isolated, and that
  undoing uncommitted edits never alters committed history entries.

None of these expected records are pixel goldens: the goldens step does not
list them, the tests never write them and have no switch that regenerates them,
and a change of an expected record is a change of its file under review. Their
pixel digests are computed as those of the pixel goldens, from frames that
follow the same [determinism
rules](../../../CONTRIBUTING.md#golden-images-and-determinism), so the
records do not depend on the host that runs the check.

## Limits

- The calculator runs only on a host computer — either on the framework's
  headless backend (`kosmo calc`) or as a client of kosmo's display server
  (`kosmo calc --display <path>`, headlessly or in the nested host preview
  window). Shell integration and running on the target device remain planned.
- Without `--display`, `kosmo calc` reads no input and writes the view
  model record of an empty line; interactive input runs through a display
  server (`--display <path>`) or in script-driven tests.
- It has the seven [operations](#operations) of the table and always takes `x`
  as their variable.
- Results are exact. An approximate value is not computed, an angle is in radians, and
  how numbers are shown is not saved. Digits that repeat without end have no mark of
  their own.
- Derivatives, integrals, sums and matrices are not typed in two dimensions: a
  call such as `derivative(u, x, 1)` stays in one line.
- The input line is not broken into lines. No line of a result or of an entry ends
  within a fraction, a root or brackets.
- One [part of the result](#the-parts-of-a-result) at a time can be selected, not
  several beside each other, such as two of three terms. Assistive technology is not told
  [which one it is](../framework/controls.md#the-selected-part). The parts of an entry of
  the history cannot be selected, nor can what is left out of it be opened.
- There is no pointer input: only keys move the cursor and select, and the result
  and the history [scroll](#scrolling) by keys and commands only.
- `Ctrl+Left` and `Ctrl+Right`, and `Command+Left` and `Command+Right`, have not
  been tried on a real keyboard. A host can [keep such a chord for
  itself](../framework/runtime.md#separate-host-and-device-key-maps-and-scroll-commands).
- An entry is copied and reused as a whole; go back to its calculation to reuse a part.
  The conditions of a value do not come into the line with it. The history cannot be
  searched, and it is in memory only and is lost when the calculator ends.
- The tests reach the script runner, the query and the test hooks only in
  builds whose command line turns on `call-probes` and `test-hooks`, as
  [running it](#running-it) states.

## Requirements

The tests are in `desktop/calc`: the unit tests in the `tests` modules under
`src/` (named here with their module, such as `app::tests::…`), the
examples of the crate documentation, and the integration tests in `tests/`
(named with their file), which run event scripts on the headless backend or
over `DisplayBackend` against the step-mode `kosmo-server-headless` binary
with the controllable backend of the job layer. The tests of `kosmo calc`
are in `desktop/kosmo`. No test sleeps; event scripts run against virtual
clocks, and the cross-process server tests read `Instant` only to bound
subprocess startup and shutdown timeouts.

1. A new calculator shows an empty line with the operation `eval`, no
   result and no history, and `kosmo calc` writes that view model record
   after running it on the headless backend until its surface has the
   focus and it is idle, with exit code 0. Tests:
   `app::tests::a_new_calculator_records_an_empty_line_without_a_result`;
   the example of the crate documentation; in `desktop/kosmo`,
   `tests/calculator.rs`:
   `the_calculator_writes_its_view_model_record_and_exits_with_zero` and
   `calculator::tests::the_calculator_runs_rounds_until_its_surface_has_the_focus`.
2. `Ctrl+D` reaches the calculator through its binding table and switches
   the operation from evaluating to differentiating with respect to `x`, and
   from any other operation back to evaluating, without changing the line, its
   cursor or its versions. The menu and the palette choose each of the seven
   operations, and its job gets its name and the variable that it reads. Tests:
   `app::tests::ctrl_d_switches_to_diff_x_and_from_every_other_operation_back_to_eval`,
   `app::tests::each_operation_is_submitted_and_shown_with_its_name_and_its_variable`;
   `tests/palette.rs`:
   `a_command_runs_by_key_and_from_each_list_exactly_when_the_lists_show_it_enabled`.
3. The execution port submits on the job layer and takes the terminal
   states that a poll finds without waiting, counting the jobs that have
   not ended and those that have ended and still hold a place, whose number
   it reports when it changes. A group of two jobs is accepted or refused
   whole, has one identity and is cancelled as one. The answer to a cancellation
   is that of the first job that was accepted to cancel, or else that the group
   is being cancelled, as long as one of its jobs is. Tests: the example of
   `Jobs`; `port::tests::a_group_of_one_job_has_the_receipts_of_the_job`,
   `port::tests::a_pair_has_one_receipt_and_is_cancelled_as_one`,
   `port::tests::a_pair_is_being_cancelled_until_both_jobs_have_ended`,
   `port::tests::a_pair_that_does_not_fit_is_refused_whole`.
4. Cancel cancels the running job of the latest submission: the job, held
   at a gate before its request, ends cancelled without running it, its
   entry reads `the job was cancelled`, and the result view never shows a
   result of it. When the latest submission has ended, Cancel goes to an older
   one that still runs, and it says that it is cancelling when nothing else is
   left to cancel. Tests: `app::tests::a_cancelled_job_shows_no_result`,
   `app::tests::cancel_goes_to_an_older_submission_that_still_runs`,
   `app::tests::cancel_is_disabled_and_says_why_while_the_job_is_being_cancelled`;
   `tests/resubmitted_line.rs`:
   `a_job_cancelled_at_its_gate_ends_cancelled_and_never_shows_a_result`.
5. A result that arrives after a later submission has ended goes only into
   its own entry, and the result view keeps the later result; the current
   line, its items, its cursor at the start of the exponent and its versions,
   is the same after each of the two rounds that deliver a result as before
   it. So does a result that arrives after the line was edited, and the result
   view stays empty. The result view follows an entry that was deleted as it
   follows any other. Tests:
   `app::tests::a_late_result_of_an_older_line_goes_only_to_its_entry`,
   `app::tests::a_result_that_arrives_after_an_edit_goes_only_to_its_entry`,
   `app::tests::the_result_view_follows_an_entry_that_was_deleted`;
   `tests/resubmitted_line.rs`:
   `a_late_result_goes_only_to_its_entry_and_no_result_changes_the_line`.
6. Two runs of each of the two scripts, each with a new calculator, shell,
   headless backend and job layer, write records equal to the expected
   record byte for byte, and the view model records at the checkpoints are
   those that the tests write out. Tests: `tests/resubmitted_line.rs`:
   `a_job_cancelled_at_its_gate_ends_cancelled_and_never_shows_a_result`,
   `a_late_result_goes_only_to_its_entry_and_no_result_changes_the_line`.
7. The history list shows every entry of the history, newest first; a job
   that ended without a result reads as in the terminal, one whose value does
   not fit its limits included; a condition and assumptions are lines of the
   result and of its entry, however long and deep the value is; and the text of an
   entry is cut on a character boundary and escaped, as is each of its lines. Tests:
   `app::tests::the_list_shows_every_entry_of_the_history_newest_first`,
   `app::tests::jobs_that_end_without_a_result_read_as_in_the_terminal`,
   `app::tests::a_value_that_does_not_fit_the_limits_reads_as_in_the_terminal`,
   `app::tests::a_condition_and_assumptions_are_shown_in_the_result_and_the_history`,
   `app::tests::a_long_condition_is_cut_in_each_entry_and_never_left_out`,
   `app::tests::nothing_is_left_out_of_a_condition_or_an_assumption`,
   `app::tests::a_condition_beyond_its_share_is_a_line_of_text`,
   `app::tests::an_error_is_explained_below_the_result_in_the_language_of_the_interface`,
   `entry::tests::a_long_text_keeps_its_beginning_on_a_character_boundary`,
   `entry::tests::characters_outside_printable_ascii_are_escaped`,
   `history::tests::characters_that_cannot_be_seen_are_escaped_in_every_line_of_a_value`;
   `tests/history.rs`:
   `characters_that_cannot_be_seen_are_escaped_in_the_error_of_an_entry`,
   `a_value_that_is_too_deep_for_its_sign_keeps_its_condition`.
8. The frame of the largest model, 32 entries, the result and the input line
   at their bounds, fits one display list, with a result that is text and with
   one in two dimensions. So does the frame with an input line of 4,096 empty
   fractions, as many as it holds, which is drawn as text. An entry keeps its
   bounds when it is long, when it has many fraction lines, high brackets or many
   conditions, and when it shows an error. Tests:
   `app::tests::an_entry_draws_no_more_than_its_share`,
   `app::tests::the_largest_frame_fits_one_display_list`,
   `app::tests::the_other_parts_of_the_window_draw_little`. The sums of the
   bounds, of items and of commands, are checked when the crate is built, in
   `src/entry.rs`, and the table of them on this page by `tests/focus_nav.rs`:
   `the_documentation_has_the_bounds_of_the_largest_frame`.
9. At the end of each script, the query by role and name finds the window
   at the root of the accessibility tree, the input line with the line and
   the focus, the result view with the result of job 2, the history
   (`Role::List`, named `HISTORY_NAME`) with an item for each entry, and the
   entry of job 1 among them by its text; in `late.script` the
   input line has the same value before and after each round that delivers a
   result; and every node of every tree that a run leaves, those at the
   checkpoints among them, has a role and a name. Tests:
   `tests/resubmitted_line.rs`:
   `after_a_cancelled_job_each_control_is_found_by_its_role_and_name`,
   `after_a_late_result_each_control_is_found_by_its_role_and_name`.
10. A run of `tests/scripts/calls.script`, which differentiates `x^2`, and a
    query of the tree that it leaves reach the public entries of the
    framework with call probes that the test lists, from the edits of the
    line through its conversion, its job and the delivery of the result to
    the drawing of the three math controls, and no other entry with a probe.
    Test: `tests/call_relations.rs`:
    `a_calculation_and_a_query_reach_exactly_the_listed_entries_with_probes`.
11. `kosmo-calc` depends on the framework only through `kosmo-sdk`, and its
    source, that of a core library, names no standard stream, argument,
    exit code, clock, thread or file of the host: the layout and deps steps
    of `cargo xtask check`.
12. Replaying `cancel.script` and `late.script` as raw input records across
    `DisplayBackend<HostClientTransport>` and the step-mode
    `kosmo-server-headless` binary delivers identical `KeyEvent` streams,
    matches the expected checkpoint view records, and produces
    byte-identical server-composited scan-out pixel digests matching
    `desktop/calc/tests/data/cancel-server.pixels` and
    `late-server.pixels` across independent runs. A short press of the
    reserved stop key (`F12`) cancels only the focused client's running job
    while leaving an unfocused client's job running; focus changes drop
    stale-generation input without modifying the previously focused
    client's `EditBuffer`; and client disconnect leaves zero surviving
    server-side child objects for that session while another connected
    client stays unaffected. Tests: `tests/display_server_e2e.rs`:
    `cancel_script_end_to_end_over_headless_server_is_deterministic`,
    `late_script_end_to_end_over_headless_server_is_deterministic`,
    `stop_key_short_press_cancels_only_focused_client_job`,
    `stale_generation_input_after_focus_change_leaves_edit_buffer_unchanged`,
    `client_disconnect_leaves_zero_child_objects_and_other_client_unaffected`.
13. When the display server is terminated or the socket path is
    unreachable, `kosmo calc --display <path>` shuts down the job layer
    cleanly without panicking, writes a single diagnostic line to standard
    error (`kosmo: display server disconnected` on disconnect), and exits
    with code `1`. Tests: in `desktop/kosmo`, `tests/display_disconnect.rs`:
    `kosmo_calc_display_exits_with_one_without_panic_when_server_is_killed`,
    `kosmo_calc_display_exits_with_one_when_socket_cannot_be_reached`,
    `display_backend_run_returns_disconnected_when_server_is_killed`.
14. Replaying `tests/scripts/calls.script` over `DisplayBackend` and the
    probed `kosmo-server-headless` binary reaches all 12 display-stack call
    probes (10 server-side queried through `CMD_GET_PROBES = 7` and 2
    client-side) together with the framework probes that the test lists, and
    no other probe in the client process. Test:
    `tests/display_call_relations.rs`:
    `a_calculation_over_the_display_server_reaches_all_twelve_display_probes`.
15. `Ctrl+Z`, `Ctrl+Y`, `Ctrl+Shift+Z`, and `FocusOut` drive time-grouped
    local undo/redo on the calculator's input line using the round's injected
    clock (`Out::time()`). Replaying `tests/scripts/undo.script` across two
    independent runs on the headless backend matches
    `desktop/calc/tests/data/undo.record` byte for byte (and satisfies
    accessibility queries), and replaying it across two independent runs over
    `kosmo-server-headless` matches the same checkpoint view records,
    delivered `KeyEvent` stream, and `desktop/calc/tests/data/undo-server.pixels`.
    Replaying two-client `tests/scripts/undo-isolation.script` across two
    independent runs over `kosmo-server-headless` matches
    `desktop/calc/tests/data/undo-isolation.record` and
    `desktop/calc/tests/data/undo-isolation-server.pixels` byte for byte with
    identical per-client `KeyEvent` streams, isolated per-line undo/redo
    stacks, focus-out group boundaries, and immutable committed history
    entries. Tests:
    `app::tests::ctrl_z_ctrl_y_ctrl_shift_z_and_focus_out_drive_time_grouped_undo`;
    `tests/display_server_e2e.rs`:
    `undo_script_end_to_end_over_headless_server_is_deterministic`,
    `undo_isolation_script_over_headless_server_is_deterministic`.
16. Running `tests/scripts/undo.script` on the headless backend and querying
    the resulting accessibility tree reaches the public framework entries
    with call probes that the test lists, among them the undo and redo of
    `kosmo-scratchpad` and `kosmo-ui` and `kosmo-math-model::restore`, and no
    other; ordinary builds without `call-probes` compile zero probe code.
    Test: `tests/undo_call_relations.rs`:
    `typing_undo_redo_and_submitting_reach_exactly_the_listed_framework_probes`.
17. Running `tests/scripts/calls.script` on the headless backend lays out the
    history as a `ScrollList` in the `Flex` and its entry as a `Grid`, exposes
    `Role::List` (`HISTORY_NAME`) -> `Role::ListItem` -> `Role::Math` in the
    accessibility tree, and reaches the framework call probes that the test lists,
    `kosmo-ui::scroll_list` and `kosmo-ui::grid` among them, and no other. Test:
    `tests/grid_call_relations.rs`:
    `the_history_reaches_the_grid_and_the_list_and_is_a_list_of_its_entries`.
18. Submitting a running job through `CalcProgressAnimation`,
    `step_animated_round`, and `run_animated` (wired into `kosmo calc` and
    `kosmo calc --display <path>` in `desktop/kosmo/src/calculator.rs`)
    activates the framework `FrameClock`, renders
    `ProgressIndicator::indeterminate` (`Role::ProgressIndicator`, named
    `PROGRESS_NAME`), advances its phase deterministically on virtual-clock
    frame hints, removes the indicator and returns `FrameClock` to zero-frame
    idle immediately on job completion or cancellation, and reaches the
    framework call probes that the test lists, those of frame scheduling
    (`kosmo-ui::frame_clock` and `kosmo-ui::request_frame`) and
    `kosmo-jobs::cancel` among them, and no other. Tests:
    `tests/frame_clock_call_relations.rs`:
    `calculator_running_job_drives_progress_indicator_via_frame_clock_and_returns_idle`;
    in `desktop/kosmo`, `calculator::tests::calculator_display_entrypoint_drives_progress_indicator_and_returns_idle`.
    The indicator stays until the last job has ended, also when the entry of the
    job has left the history, and the job can still be cancelled. Test:
    `app::tests::the_progress_goes_on_after_the_entry_has_left_the_history`.
19. On `PlatformEvent::SurfaceLost`, `kosmo-ui::run`, `kosmo_calc::run_animated`,
    and `kosmo calc --display <path>` destroy the invalidated surface locally
    with zero wire frames, recreate the main surface on the new epoch, trigger a
    pixel-identical full-frame redraw from the unchanged calculator view model
    (matching the `framework/ui/tests/golden/surface-lost-rebuild.px` pixel
    golden with zero tolerance), re-sync `CalcProgressAnimation` frame requests,
    and re-register the transport cancel handler on reconnected transports.
    Across six real `kosmo-server-headless` `SIGKILL` moments, the calculator
    survives with zero old-epoch input delivery, reclaims previous-epoch client
    SHM buffers, preserves in-flight jobs, and reaches the reconnect call probes
    (`kosmo-client::reconnect` and `kosmo-backend-display::reconnect`). Tests:
    `tests/reconnect_kill.rs`, `tests/reconnect_call_relations.rs`, and in
    `framework/ui`, `shell::tests::run_rebuilds_main_surface_on_surface_lost_and_redraws_whole_frame`
    and `tests/golden.rs` (`surface_lost_rebuild_matches_its_pixel_golden`).
20. Context menu (`Popup`), 1-level `Operation` and `Display` submenus, modal application
    dialog (`Dialog::application` with modal focus trap and focus return),
    disabled-command refusal, focus-generation stale-menu closing, history
    keyboard scrolling (`PageUp`/`PageDown`), three-frontend
    key-meaning consistency (line-mode terminal, headless backend, display
    server), and end-to-end call probes pass deterministically across
    independent runs. Tests: `desktop/calc/src/run.rs`,
    `desktop/calc/tests/focus_nav.rs`,
    `desktop/kosmo/tests/frontend_key_meaning.rs`,
    `desktop/kosmo/tests/menus_dialogs_vm.rs`, and
    `desktop/kosmo/tests/menus_dialogs_call_relations.rs`.
21. Interactive command palette (`Popup` via `OPEN_COMMAND_PALETTE` `Ctrl+P`
    Host / `Alt+P` Device, `Calculator::palette_model` sourced from
    `command_states`, `ActivePalette`, `CalcAuxSurfaces::palette_surface`, and
    `preferred_palette_size` wrapped in `ScrollView`), in-application
    appearance switching (`ToggleHighContrast` and `CycleFontTier` through
    `FontTier::Double` 200% with zero layout overflow on the main window and
    command palette), single-line query
    editing and caret blink (`TimerTable` + `FrameClock`), localized labels
    (`Catalog::format`), and end-to-end call probes (`kosmo-ui::{timer_fire,
    appearance_switch, discard_caches, palette_execute, l10n_format}`,
    `kosmo-controls::{text_input, command_palette}`, and
    `kosmo-ui::frame_clock`) pass deterministically across independent runs.
    Tests: `desktop/calc/tests/palette.rs`,
    `desktop/kosmo/tests/palette_vm.rs`, and
    `desktop/kosmo/tests/palette_call_relations.rs`.
22. Cross-client clipboard mediation and control-pair copy/cut/paste work
    across all eight `(source, target)` control pairs (`Formula`, `ResultView`,
    Scratchpad history entry, and single-line `TextInput` -> `Formula` and
    `TextInput`): `COPY`/`CUT`/`PASTE` states in `command_states` and
    `clipboard_menu_model` track live server `Clipboard.OfferAvailable`
    updates through `ClipboardOfferSource` without modifying `palette_commands`
    or pre-existing menu snapshots; `Cut` validates `<= 4_096` B and deletes
    source text atomically only after `set_clipboard` returns `Ok(())`;
    unknown media types fall back deterministically to `text/plain` while
    invalid math fails cleanly with `PasteError::ReadBackFailed`;
    a copy of a value takes its condition along, as plain text only; two
    independent calculators copy an exact result from one process into the
    second calculator's `Formula` line and `CommandPalette` `TextInput` while
    preserving immutable source snapshots and clearing across server restart;
    and all six clipboard call probes (`kosmo-clipboard::step` via
    `CMD_GET_PROBES = 7`, `kosmo-client::{clipboard_set, clipboard_read}`,
    `kosmo-backend-display::{set_clipboard, get_clipboard}`, and
    `kosmo-ui::clipboard_negotiate`) fire end-to-end across process boundaries.
    Tests: `desktop/calc/src/app/clipboard_tests.rs`,
    `framework/ui/tests/key_map.rs`,
    `desktop/kosmo/tests/clipboard_vm.rs`, and
    `desktop/kosmo/tests/clipboard_call_relations.rs`.
23. In nine states of the line and its jobs, a command runs by its key, from
    the context menu and from the command palette exactly when they show it
    enabled, but `Copy` and `Cut` of a line with a hole are enabled and refused; one
    running job disables none and changes no list; each reason
    of a disabled command shows in both lists, where choosing the command is
    refused; and in the pseudo-locale every name of a command, title of a menu
    and reason comes from the message catalog. Tests: `tests/palette.rs`:
    `a_command_runs_by_key_and_from_each_list_exactly_when_the_lists_show_it_enabled`,
    `a_disabled_command_says_why_in_both_lists_and_does_not_run_there_or_by_key`,
    `every_name_title_and_reason_comes_from_the_message_catalog`;
    `app::tests::clear_line_from_a_palette_that_opened_before_the_line_was_emptied_does_nothing`.
24. An entry at the beginning, one in the middle and the last one of the context
    menu, of its `Operation` and its `Display` submenu, of the menu of a selected entry of the
    history, of its `Scroll` submenu and of the command palette are in view with
    their whole height when they are selected, each with its reason, at every
    font tier, in English and in German, and no word is cut off; the submenu is
    beside the menu and, while the popup is narrower than the menu asks for,
    below it; a text that wraps above the selection makes the driver correct the
    offset once, and not after the user scrolls; and the popup of the menu is as
    high as its rows with their reasons and grows wider with the font. Tests:
    `run::tests::a_selected_row_is_whole_in_the_popup_at_each_font_tier_and_in_both_languages`,
    `run::tests::an_open_submenu_goes_below_the_menu_while_the_popup_is_too_narrow`,
    `run::tests::the_first_view_of_a_submenu_below_the_menu_shows_the_selected_row`,
    `run::tests::a_text_that_wraps_above_the_selection_scrolls_the_list_once_more_and_only_then`,
    `run::tests::a_list_shows_its_selection_when_the_font_tier_or_its_size_changes_while_it_is_open`,
    `run::tests::a_row_higher_than_the_popup_shows_its_beginning`,
    `run::tests::the_menu_popup_is_as_high_as_its_rows_and_as_wide_as_the_font_asks`,
    `app::tests::the_menu_scrolls_by_the_rows_and_the_reasons_down_to_the_selected_row`,
    `app::tests::the_palette_scrolls_by_the_options_and_the_reasons_down_to_the_selected_option`.
25. A calculator that is a client of the display server and the line-mode
    terminal show the same result, computed by kalyx, for the same request: the
    roots of `x^2-2`, the factors of `x^2-1`, `log(x)` with its condition
    `x != 0` on a line of its own, and the error `OutsideDomain` for the roots of
    `0`, which the calculator also explains. The operation is chosen in the
    `Operation` submenu. The scripts `desktop/kosmo/tests/scripts/structured-*.script`
    run twice, and what they show equals the expected records in
    `desktop/kosmo/tests/data/`, with the digests of the frames. Tests: in
    `desktop/kosmo`, `tests/structured_results.rs`:
    `the_roots_of_a_polynomial_are_shown_with_their_multiplicities`,
    `a_factorization_is_shown_as_a_product`,
    `a_value_is_shown_with_its_condition_on_a_line_of_its_own`,
    `an_error_of_an_operation_is_shown_with_its_explanation`.
26. Execute submits no line that is not complete. It moves the cursor to the
    first hole of an incomplete line, not to the nearest one, and leaves the
    cursor of an invalid line where it is; neither line changes. Tests:
    `app::tests::execute_goes_to_the_first_hole_of_an_unfinished_line`,
    `app::error_tests::an_unfinished_line_moves_the_cursor_to_its_first_hole_and_marks_nothing`.
27. Nothing is submitted without a place in the job layer for each of its jobs.
    Of two presses of Execute in one round only the one that has a place submits,
    so the job layer refuses none; a job that was cancelled before it started
    keeps its place until the backend is done with it; and a place that comes
    back enables `Evaluate` again without anything that the user does. Tests:
    `app::tests::every_operation_submits_as_many_jobs_as_it_needs_places`,
    `app::tests::evaluate_is_disabled_and_says_why_while_no_place_is_free`,
    `app::tests::two_presses_of_execute_in_one_round_submit_only_what_has_a_place`,
    `app::tests::a_cancelled_job_holds_its_place_until_the_backend_is_done_with_it`.
28. Values are shown in two dimensions: `5/6` as a fraction, `sqrt(2)` as a root,
    also when it is stale, a piecewise value with its condition, and three
    conditions below each other; an error is a line of text. A change of the
    text size or of the contrast sets the result again and submits nothing. The
    scripts `two-dimensional-eval.script` and `two-dimensional-conditions.script`
    in `desktop/kosmo/tests/scripts/` run twice, with kalyx and the display
    server, and what they show equals the expected records, with the digests of
    the frames. Tests: in `desktop/kosmo`, `tests/structured_results.rs`:
    `a_formula_stays_until_the_next_result_and_an_error_is_a_line_of_text`,
    `functions_are_shown_with_the_conditions_that_they_have`;
    `app::tests::a_change_of_the_text_size_or_the_contrast_sets_the_result_again_and_submits_nothing`.
29. `Solve Inequality in x` reads the line as a condition. With `x^2` the input
    line shows a hole, and Execute moves the cursor there and submits nothing;
    `(x-1)*(x-2) > 0` gives its solution. A comparison is no line for the other
    operations. An entry of the history is shown and copied as its own operation
    reads it, a line or a part of it as the current one does, and a text is
    pasted as the current operation reads it, or else as an expression. A copy
    that can be pasted in this way is offered as mathematics. A fraction that
    begins with the name `true`, which alone would be a whole condition, is the
    same fraction after it is copied and pasted. The history of the line-mode
    terminal is written in the same way. Tests: in `desktop/kosmo`,
    `tests/structured_results.rs`:
    `an_inequality_is_solved_once_its_comparison_is_there`, and
    `output::tests::a_line_in_the_history_is_written_as_its_operation_reads_it`;
    `app::tests::a_line_is_complete_or_not_as_the_chosen_operation_reads_it`,
    `app::tests::a_paste_is_read_as_the_operation_reads_its_line_and_else_as_an_expression`,
    `app::clipboard_tests::an_entry_is_shown_and_copied_as_its_own_operation_reads_it`,
    `app::clipboard_tests::a_line_is_copied_and_pasted_as_the_current_operation_reads_it`,
    `app::clipboard_tests::a_whole_line_is_copied_as_its_operation_reads_it_from_inside_a_template`,
    `app::clipboard_tests::a_selection_is_copied_as_the_current_operation_reads_it`,
    `app::clipboard_tests::a_fraction_with_the_name_true_is_the_same_after_copying_and_pasting_it`.
    What stands in a slot is copied and pasted as the slot is read, so a
    condition goes from one function by cases to another. Test:
    `app::clipboard_tests::a_slot_is_copied_and_pasted_as_the_slot_is_read`.
30. A result that is higher than its place scrolls, by its four keys and by their
    commands, also from the command palette, with a line of the history below it,
    also while a job runs; a held key goes on scrolling, steps beyond an end do
    not add up, the focus stays in the line or on the selected entry, and
    neither the result nor the history moves the other. The result of a
    new submission starts at its top, and an edit, the contrast, the text size, a
    result that comes too late and a second one of the same submission leave it
    where it is. Each line of a result with three conditions comes into view
    between its top and its end. The scrolling by keys holds at every font tier.
    Tests: `tests/focus_nav.rs`:
    `a_result_higher_than_its_place_scrolls_by_its_own_keys_and_commands_at_each_font_size`,
    `a_held_key_goes_on_scrolling_the_result`,
    `the_keys_of_the_result_leave_the_focus_where_it_is`,
    `the_result_and_the_history_scroll_each_on_its_own_at_each_font_size`,
    `the_context_menu_scrolls_the_history_and_not_the_result`,
    `a_new_result_starts_at_its_top_and_the_same_one_stays_where_it_is`,
    `every_line_of_a_result_with_three_conditions_has_been_in_view_at_each_font_size`,
    `the_result_scrolls_from_the_command_palette`; in the library:
    `app::tests::a_line_of_the_history_shows_below_a_high_result_also_while_a_job_runs`,
    `app::tests::only_the_first_result_of_a_submission_starts_at_its_top`,
    `app::tests::a_result_that_comes_too_late_does_not_move_the_one_that_is_shown`,
    `app::tests::only_the_last_scroll_steps_are_kept`.
31. A formula is typed and edited in two dimensions with keys alone, over the
    display server: `(1/2`, up into the numerator and down again, a selection in
    the denominator, `)^2`, three steps that are undone and one that is done
    again, and the rest of `(1/2)^2+1/3`, whose result is `7/12`. The record
    names the place of the cursor at each checkpoint, two runs of
    `two-dimensional-input.script` give the expected record and digests, and
    every node of every accessibility tree, those of the menus too, has a role
    and a name, but for the pieces of a text, the containers that only place
    others, and separators. The script reaches the editing structure, its operation
    tree, its presentation tree, the layout engine and its questions about the
    cursor, the selection and the lines above and below, the math font and the
    measured leaf; typing one digit reaches neither the question about a
    selection nor the one about a line. Tests: in `desktop/kosmo`,
    `tests/structured_results.rs`:
    `a_formula_is_typed_and_edited_in_two_dimensions`;
    `tests/two_dimensional_input_call_relations.rs`:
    `a_formula_typed_in_two_dimensions_reaches_the_engine_and_its_questions`.
32. Every edit that the formula editing control makes of a key of either key map
    reaches the line. The name of a function and its `(` become the template
    that a screen reader reads as its call, the commas and the `)` go through
    its slots, and one undo gives the characters back, which can be completed
    and submitted. `Up` and `Down` move the cursor between the numerator and the
    denominator. Below the denominator and in a line without a fraction `Down`
    selects an entry of the history, and above the numerator `Up` does nothing. The
    page keys scroll the history from end to end, and steps beyond an end that is
    in view do not add up, also in one round. Tests:
    `app::tests::every_edit_of_the_control_reaches_the_input_line`,
    `app::tests::a_typed_function_is_a_template_and_after_an_undo_its_characters`;
    `tests/focus_nav.rs`:
    `up_and_down_move_in_the_formula_and_down_selects_an_entry_where_it_has_no_line`,
    `the_history_scrolls_by_pages_from_end_to_end`.
33. With a formula that is higher or wider than its place the whole cursor is in
    view, and a line of the result and one of the history show below it, also
    while a job runs, at every font size; the reason of a refused edit, each in
    English and in German, shows with its whole height then. A formula
    that is higher than its place leaves three lines below it, but no more than
    half of the room. Tests:
    `app::tests::the_cursor_the_result_and_the_history_show_beside_a_high_and_a_wide_formula`,
    `app::tests::a_formula_higher_than_its_place_keeps_its_cursor_and_leaves_three_lines`.
34. A character that the line does not take, one too many, a bracket that would
    nest too deep and a deletion that would leave a bracket without its partner
    change nothing, and a label says why, in English and in German, until the
    next key. A cut and a paste that the line refuses are explained at once too,
    and the place of the cursor is described in the same language. Tests:
    `app::tests::a_rejected_edit_is_explained_below_the_input_until_the_next_key`,
    `app::tests::the_place_of_the_cursor_is_described_in_the_language_of_the_interface`,
    `app::clipboard_tests::a_refused_paste_or_cut_is_explained_before_the_next_key`.
35. A pasted `1/2` is one fraction, also as plain text, and `x+1` pasted behind
    `2*` gets brackets. A text that is no complete formula is not pasted, and one
    that is too long for the line is refused with a reason; the line stays as it
    was. Test:
    `app::clipboard_tests::a_pasted_text_has_a_fraction_for_a_division_and_brackets_where_it_needs_them`.
36. A long result is broken into lines, with parts of it left out, the same ones
    as in the terminal. Its keys select a place, open and close it without a new
    job, and scroll to it and to the side; the copied text, the accessibility
    value and their bounds do not depend on what is open. Another result begins
    closed, and an edit changes nothing. The scripts `long-expand.script`, with
    41 terms, and `long-scroll.script`, with 170 digits, in
    `desktop/kosmo/tests/scripts/` run twice, with kalyx and the display server,
    and what they show equals the expected records, with the digests of the
    frames. Tests: in `desktop/kosmo`, `tests/structured_results.rs`:
    `a_long_expansion_is_shown_in_lines_and_opens_step_by_step`,
    `a_number_that_is_wider_than_the_window_is_scrolled_to_its_end`;
    `tests/long_results.rs`:
    `a_long_result_opens_in_steps_and_closes_again_without_a_new_job`,
    `another_result_forgets_what_was_opened_and_an_edit_does_not`,
    `the_result_leaves_out_what_the_terminal_does`,
    `a_text_beyond_its_bound_is_cut_and_not_copied_whatever_is_opened`,
    `the_selected_place_comes_into_view`,
    `what_is_left_out_is_said_in_the_language_of_the_interface`,
    `a_wide_result_scrolls_to_both_sides_and_the_next_one_starts_at_its_left`;
    `app::tests::what_was_opened_is_forgotten_when_the_slot_shows_another_value`.
37. A change of the text size drops the masks of glyphs and the layouts, and the
    window then looks like one that never had another size; a change of the
    contrast drops no masks. What the calculator [keeps between
    rounds](../framework/runtime.md#what-is-kept-between-rounds) is the same after
    each of 20 changes of the text size and back, of 20 ways through the history
    and back, by pages and from entry to entry, and of 20 submissions with a full
    history. Tests:
    `tests/long_results.rs`:
    `the_shell_gives_the_readings_of_all_classes_with_their_bounds`,
    `another_text_size_drops_the_caches_and_another_contrast_does_not`,
    `what_is_kept_does_not_grow_when_the_same_is_done_again`; `app::tests::`
    `the_steps_of_the_line_and_of_the_query_of_the_palette_are_counted_together`.
38. An error of kalyx is marked on its part of the formula in the line while its
    result is current, and what is wrong with a line that Execute does not submit
    is marked and explained, in English and in German, with room for the
    explanation at every font size. An edit removes the mark, and undoing the
    edit does not bring it back. The scripts `two-dimensional-root.script`, which types and
    evaluates $\sqrt{\frac{1+2}{4}}$, and `two-dimensional-error.script`, which
    makes the condition of a piecewise value wrong, sees it marked, corrects it
    and gets its result, press keys only. They run twice, and what they show
    equals the expected records, with the digests of the frames. Tests: in
    `desktop/kosmo`, `tests/structured_results.rs`:
    `a_root_with_a_fraction_is_typed_and_evaluated`,
    `a_wrong_condition_is_marked_until_it_is_corrected_and_then_there_is_a_result`;
    `app::error_tests::`
    `an_error_of_kalyx_is_marked_on_its_part_of_the_formula`,
    `a_line_that_is_wrong_is_not_submitted_and_shows_its_first_error`,
    `after_a_correction_the_next_thing_that_is_wrong_is_marked`,
    `a_line_with_a_result_is_marked_while_a_change_makes_it_wrong`,
    `what_is_wrong_with_the_line_is_marked_before_the_error_of_a_result`,
    `an_edit_removes_the_mark_and_undoing_it_does_not_bring_it_back`,
    `an_error_is_marked_only_for_the_versions_and_the_submission_that_it_is_of`,
    `another_operation_takes_away_what_was_wrong_for_the_one_before`,
    `the_reason_of_a_rejected_edit_stands_before_what_is_wrong_with_the_line`,
    `an_error_that_nothing_in_the_line_causes_is_not_marked`,
    `what_is_wrong_with_the_line_has_room_below_the_input`.
39. The arrow keys select every entry of a full history, one after the other, and
    lead back to the input line as it was. In every round only the entries in view
    are laid out and drawn, and the selected one is among them with its whole
    height or fills the list, and is the only one with the ground and the frame of
    a selection; it stays in view when another entry gets its value and when the
    text grows. A step lays out no more entries than it brings into view. An entry
    that is higher than the list is scrolled through before the next one is
    selected, at each font size. After a page no entry is selected, and `Down`
    selects the first one in view. A new entry shows at the top of a list that
    shows its beginning and moves nothing in one that does not, and an entry that
    leaves the history is no longer selected. The window loses the focus and gets
    it back without a change of the selection. Tests: `tests/history.rs`:
    `every_entry_can_be_selected_and_up_goes_back_to_the_line_as_it_was`,
    `a_step_lays_out_no_more_entries_than_it_shows`,
    `an_entry_higher_than_the_list_scrolls_to_its_end_before_the_next_one`,
    `a_page_leaves_the_selection_and_down_selects_the_first_entry_in_view`,
    `a_new_entry_shows_at_the_top_and_leaves_the_others_in_place_when_scrolled`,
    `the_selected_entry_stays_in_view_when_others_grow_and_when_the_text_does`,
    `a_key_that_leads_to_an_entry_that_has_left_the_history_selects_none`,
    `the_selected_entry_stays_selected_while_the_window_is_not_focused`;
    `app::tests::an_entry_that_leaves_the_history_is_no_longer_selected`.
40. An entry shows its operation, its formula and what became of it: for each of
    the seven operations, and for a value with conditions and assumptions, an
    error, a state and a job that still runs. Its formulas are set in two
    dimensions. It follows the language, and an error has the color of the other
    text while the entry is selected. Tests: `tests/history.rs`:
    `an_entry_shows_its_operation_its_formula_and_what_became_of_it`,
    `the_formulas_of_an_entry_are_set_in_two_dimensions_and_not_written_as_text`,
    `what_an_entry_shows_follows_the_selection_and_the_language`.
41. What is typed or pasted while an entry is selected goes into the input line,
    and no character is lost while the window keeps the focus. Three keys in one
    round select, scroll and type what they do in rounds of their own, and so do
    three that edit the line, move the focus or copy, or that cut last. Tests:
    `tests/history.rs`:
    `what_is_typed_with_an_entry_selected_goes_on_in_the_line`,
    `keys_do_the_same_in_one_round_as_in_rounds_of_their_own`,
    `keys_that_edit_or_move_the_focus_do_the_same_in_one_round`;
    `app::clipboard_tests::pair_05_history_entry_to_formula`.
42. A selected entry gives its result to the line, at the cursor, and the
    operation stays; or its input takes the place of the whole line, and its
    operation is the current one. Each is one step for undo. The operation goes
    back with the line that it came with, and one that the user changed to since
    stays.
    A line of text names the operation that came back, and the conditions that a
    value has left behind. The keys and the menu of the entry do the same. Tests:
    `tests/history.rs`:
    `a_result_goes_into_the_line_at_its_cursor_and_the_operation_stays`,
    `an_input_comes_back_with_its_operation_and_undo_takes_both_back`,
    `undo_changes_the_operation_only_with_the_step_that_brought_an_input_back`,
    `an_input_that_the_line_holds_already_comes_back_in_a_step_of_its_own`,
    `an_operation_that_comes_back_takes_the_mark_of_the_line_away`,
    `each_input_that_comes_back_takes_its_own_operation_away_again`,
    `a_deletion_that_is_made_again_leaves_the_operation_alone`,
    `a_value_that_is_reused_without_its_conditions_names_them`,
    `what_an_entry_leaves_below_the_line_follows_the_language`,
    `the_menu_of_the_selected_entry_has_its_commands_and_its_scroll_items_leave_it`;
    `app::tests::inputs_that_come_back_are_kept_as_long_as_undo_reaches_them`.
43. An entry is deleted, and the next older one is selected then; a key that is
    held deletes one entry and nothing in the line. The whole history is deleted
    at once. Undo brings each back with its results, after the edits of the line,
    and the commands name what the next undo and redo change. Tests:
    `tests/history.rs`:
    `a_deleted_entry_gives_the_selection_to_the_one_below_it`,
    `a_held_backspace_deletes_one_entry_and_nothing_in_the_line`,
    `a_backspace_right_behind_the_key_that_selects_an_entry_deletes_only_that_one`,
    `the_whole_history_is_deleted_at_once_and_comes_back_at_once`,
    `undo_and_redo_say_what_they_change`.
44. The commands of an entry say why they cannot run, for no entry, no result, an
    error, a state, a result that is no formula and one that the line has no room
    for, and their keys change nothing then. Test: `tests/history.rs`:
    `a_command_of_an_entry_says_why_it_cannot_run`.
45. Every sequence of three of the six keys of the history, pressed together, does
    what it does with a round for each key. `Clear History` and the menu that come
    together with Execute know its entry. Tests: `tests/history.rs`:
    `keys_of_an_entry_do_the_same_in_one_round_as_in_rounds_of_their_own`,
    `keys_right_behind_execute_find_the_history_with_its_entry`.
46. `tests/scripts/history-reuse.script` and `history-undo.script` do the same
    over a `kosmo-server-headless` process, with results of kalyx, each twice with
    the same record and the same frames, and reach the public entries of the
    history that `tests/history_call_relations.rs` lists. Tests: in
    `desktop/kosmo`, `tests/structured_results.rs`:
    `a_result_and_a_calculation_of_the_history_are_used_again`,
    `a_cleared_history_and_a_deleted_entry_come_back`;
    `tests/history_call_relations.rs`:
    `the_scripts_of_the_history_and_of_the_result_reach_their_public_entries`.
47. While the job of a submission runs, and while only a back-computation runs, the
    seven commands of the [table](#disabled-commands) do what it says, undo and
    redo for the line and for the history. Tests:
    `app::tests::what_works_while_a_job_runs_is_what_the_table_says`, which reads
    `tests/data/while-a-job-runs.txt`; `tests/focus_nav.rs`:
    `the_documentation_has_the_table_of_what_works_while_a_job_runs`.
48. `Cancel` asks every job of the latest submission to end, then the
    back-computation that runs with those that wait, and then the newest of the
    older submissions. Tests: `app::tests::`
    `cancel_asks_every_job_of_the_latest_submission_to_end`,
    `cancel_ends_a_back_computation_and_those_that_wait_when_the_latest_submission_has_ended`,
    `cancel_ends_the_newest_of_the_older_submissions_last`.
49. The command palette has the commands of a history entry with the states of the
    menu, and runs them for the entry that stays selected while it is open. A
    command of the line that is chosen there takes the selection away, and closing
    the palette without a command does not. The commands that remove something are
    the last ones for every query, so Enter right after the palette opened removes
    nothing. Tests: `tests/history.rs`:
    `the_command_palette_acts_on_the_entry_that_stays_selected_below_it`,
    `the_command_palette_leaves_an_entry_only_with_a_command_of_the_line`;
    `tests/palette.rs`:
    `calculator_palette_inclusion_exclusion_tie_break_target_dispatch_and_appearance_commands`;
    `app::clipboard_tests::enter_in_a_palette_that_has_just_opened_removes_nothing`.
50. The history is a list that has the number of its entries. Each entry has the
    role of a list item, its place, counted from 0, whether it is selected, and a
    name in which both the input and the outcome have a share of the bytes; an
    entry that is not in view has no place on the surface. Their formulas, values
    and conditions are named by their whole text. After every key exactly the
    selected entry counts as selected and has the focus. In the trees of the
    scripts of the history every node has a role and a name, as under
    criterion 31. Tests: `tests/history.rs`:
    `assistive_technology_learns_what_every_entry_is_and_where`; in the library:
    `entry::tests::what_was_asked_and_its_outcome_each_have_a_share_of_the_line`;
    in `desktop/kosmo`, `tests/structured_results.rs`:
    `a_result_and_a_calculation_of_the_history_are_used_again`,
    `a_cleared_history_and_a_deleted_entry_come_back`.
51. The panels of templates and functions and the text about the argument at the cursor
    do what [their page](../math/templates-and-catalog.md#requirements) says.
52. A text of 4,096 bytes is copied, and of one with 4,097 bytes nothing is: neither of
    the line, of a selection in it, of the result nor of an entry of the history, which
    does not give its input instead. Nothing is copied of a formula with a hole either,
    also when its text is that of another formula, while a part beside a hole is copied.
    The clipboard and the line stay as they were, also with `Cut`, and a label says why
    until the next key. A result or an entry that is shown in part is copied in full, and
    a label says that too, but not when the clipboard refuses the copy; the name of the
    current operation stays there. Each text is there in English and in German. A stale
    result is copied while the line is empty, and a value of each kind that is read back
    as mathematics too. Tests in `app::clipboard_tests`:
    `a_text_that_is_too_long_is_not_copied_and_the_line_below_the_input_says_so`,
    `a_formula_with_a_hole_is_not_copied_and_the_line_below_the_input_says_so`,
    `a_formula_with_a_hole_is_not_copied_when_its_text_is_another_formula`,
    `a_part_beside_the_hole_of_the_line_is_copied_and_cut`,
    `a_query_that_is_too_long_says_nothing_below_the_input`,
    `a_copy_of_a_result_that_is_shown_in_part_is_whole_and_says_so`,
    `a_copy_of_an_entry_that_is_shown_in_part_is_whole_and_says_so`,
    `a_copy_leaves_the_name_of_the_operation_below_the_line`,
    `a_stale_result_is_copied_when_the_line_is_empty`,
    `a_value_of_each_kind_that_is_read_back_is_offered_as_mathematics`.
53. `Ctrl+]`, `Ctrl+[`, `Alt+Down` and `Alt+Up`, and the keys of the device for them, go
    through the input line, the result and the entries of the history, and the arrow keys
    go through the parts of the result without leaving it. What edits the line leaves the
    result with nothing selected in it. The menu, the command palette, scrolling the
    history, the text size and the contrast leave the part selected. Another result starts
    at its whole value, and one without parts sends the focus to the line. Any two of
    fifteen keys pressed together with a third one do in the result what they do with a
    round for each key. Tests: `app::result_tests::`
    `the_keys_of_each_profile_go_to_the_result_and_away_from_it`,
    `what_edits_the_line_leaves_the_result_and_a_list_of_commands_does_not`,
    `the_selected_part_stays_when_the_history_scrolls_and_the_text_grows`;
    `tests/history.rs`:
    `the_next_result_starts_at_its_whole_value_or_sends_the_focus_to_the_line`,
    `keys_of_the_result_do_the_same_in_one_round_as_in_rounds_of_their_own`.
54. The selected part of the result, stale or not, is copied and goes into the line, at
    the cursor or in the place of a selection, in brackets where the line needs them, as
    one step for undo and with the result and the history as they were. The conditions
    that it leaves behind are named. For a value, a sign, the terms behind a mark and a
    condition that the line does not take, and for a line without room, `Reuse Result`
    is disabled, and the key says the same reason and changes nothing. A result that
    differs in its source, its context, its settings or its submission from the one of
    the line changes neither the part nor what is copied and reused, whether it comes
    first or late.
    Tests: `app::result_tests::`
    `a_part_goes_to_the_cursor_in_brackets_where_it_needs_them`,
    `a_part_takes_the_place_of_what_is_selected_in_the_line`,
    `a_part_of_a_stale_result_is_copied_and_goes_into_the_line`,
    `a_part_that_is_too_long_is_not_copied_and_the_line_below_the_input_says_so`,
    `the_conditions_that_do_not_go_into_the_line_are_named`,
    `a_part_that_the_line_does_not_take_says_why_in_the_menu_and_to_the_key`,
    `a_result_without_parts_is_passed_by`,
    `the_result_is_left_when_the_display_server_is_lost`,
    `a_mark_opens_and_is_copied_in_the_result_and_does_not_go_into_the_line`,
    `a_mark_of_many_levels_goes_into_the_line_as_what_it_leaves_out`,
    `a_part_of_a_number_is_exact_in_every_notation`,
    `a_result_that_comes_too_late_changes_neither_the_part_nor_what_is_reused`.
55. `tests/scripts/result-reuse.script` puts the denominator of a fraction, and the base
    of a power from a stale result, into new lines and evaluates these, over a
    `kosmo-server-headless` process and with results of kalyx, twice with the same
    record and the same frames. Every node of its accessibility trees has a role and a
    name, and it asks the layout both for the boxes of a part and for the part at a
    point. Tests: in `desktop/kosmo`, `tests/structured_results.rs`:
    `a_part_of_a_result_goes_into_a_new_line_that_is_evaluated`;
    `tests/history_call_relations.rs`:
    `the_scripts_of_the_history_and_of_the_result_reach_their_public_entries`.
56. While the job of the line runs and there is no older result, the result view says
    that it waits, with the versions of the line, and has no parts to select or copy. An
    older result stays instead, as a stale one. After a change of the line, after another
    submission and after a job without a result it says nothing of the job before. Tests:
    `app::result_tests::a_result_that_is_waited_for_says_so_while_no_older_one_is_there`;
    `tests/resubmitted_line.rs`:
    `a_late_result_goes_only_to_its_entry_and_no_result_changes_the_line`.
57. The menu and the palette choose a notation and a number of digits for the numbers
    that are shown, and have a mark at each of the two that are chosen; `Ctrl+E` goes
    through the notations with both key maps. A number of digits shows decimals when
    fractions were shown, and stays when the notation changes. Tests:
    `tests/display_settings.rs`:
    `each_command_puts_the_mark_of_its_group_at_itself`,
    `the_palette_has_the_digits_in_their_order_and_what_removes_something_last`,
    `digits_turn_a_fraction_into_a_decimal_and_are_kept_for_the_next_notation`,
    `ctrl_e_goes_through_the_notations_and_back_in_both_profiles`.
58. Only a value that is a number has another notation, with a condition or without
    one. A rounded one says so to assistive technology, in the record and in the
    history, also when the text of the entry is cut. What is copied, and what the
    history puts into the line, is exact. The label about a copy speaks of digits that
    the notation leaves out, and not of rounding. Tests: `tests/display_settings.rs`:
    `only_a_value_that_is_a_number_has_another_notation`,
    `what_is_copied_and_inserted_is_exact_in_every_notation`;
    `app::clipboard_tests::a_copy_of_a_number_is_exact_and_whole_in_every_notation`;
    `app::tests::the_word_before_a_rounded_number_counts_in_the_text_of_an_entry`;
    `history::tests::a_rounded_value_is_not_equal_to_the_formula_above`;
    `tests/history.rs`:
    `a_rounded_number_with_a_condition_that_is_too_deep_says_that_it_is_rounded`.
59. Another notation submits no job and changes no version. In every order of up to five
    changes of the digits, changes of the notation, submissions, results and edits, the
    result and each entry are shown in the notation that is chosen; so is a stale result.
    What was opened in a number is closed, and what was opened in a formula is not. The
    history stays where it is, and so does the result unless a mark is selected in it.
    Tests:
    `app::tests::whatever_happens_before_and_after_everything_is_shown_in_the_chosen_notation`;
    `tests/display_settings.rs`:
    `a_change_before_the_result_shows_it_in_the_new_notation`,
    `a_change_after_the_results_shows_all_of_them_anew_without_a_job`,
    `another_notation_closes_what_was_opened_in_a_number_and_not_in_a_formula`,
    `the_history_stays_where_it_is_when_the_notation_changes`,
    `the_result_stays_where_it_is_when_the_notation_changes_but_for_a_mark`.
60. Each of the six commands that wait for a later kalyx is disabled, says so in the menu
    and in the palette, and changes nothing when it is chosen. Test:
    `tests/display_settings.rs`:
    `each_command_that_kalyx_does_not_support_says_why_and_does_nothing`.
61. The line of the settings has a role, a name and all four settings for assistive
    technology, in the language of the interface and also when it is not shown. It is
    shown exactly when two more lines of text have room, at each size of the text, with
    a low, a high and the highest input, with a text below it and with the progress bar.
    With the longest text below the input it stays within what the [largest
    frame](#the-largest-frame) has for both. Tests: `tests/display_settings.rs`:
    `the_line_of_the_settings_has_its_role_its_name_and_all_settings`,
    `the_line_of_the_settings_is_there_exactly_when_two_more_lines_are`;
    `app::panel::tests::the_text_about_an_argument_draws_little`.
62. `tests/scripts/display-settings.script` computes `1/3` with kalyx over a
    `kosmo-server-headless` process and shows it with six digits, in scientific notation
    and as a fraction again, twice with the same record and the same frames. Test: in
    `desktop/kosmo`, `tests/structured_results.rs`:
    `a_third_is_shown_with_six_digits_in_scientific_notation_and_as_a_fraction`.
