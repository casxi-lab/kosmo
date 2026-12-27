# Controls

Two libraries of the `framework/` workspace hold the controls from which
applications build their views. `kosmo-controls` holds the 20 basic controls:
buttons, command palettes, dialogs, fixed-height boxes, flex containers,
weighted grids, group boxes, labels, lists with their items, menus, menu rows,
palette lists with their options, progress indicators, scroll views, separators,
stacks of rows and columns, submenus, and single-line text inputs.
`kosmo-math-controls` holds the math controls: the formula editing control,
which shows a formula in two dimensions [while it is
edited](../math/two-dimensional-editing.md), with its holes, its cursor and its
selection, and turns key presses into edits; the result view, which shows the
current or stale result of a result slot, of which [a part can be
selected](#the-selected-part); and the read-only formula control,
which shows a formula in two dimensions. It also has the panels from which
templates and functions are inserted, and the [settings of how numbers are
shown](#the-display-settings) with the line that says them. Both libraries build on the control
interface of the framework core `kosmo-ui`, whose rounds lay the controls out,
draw them and give them their accessibility nodes, as the [framework
runtime](runtime.md), [layout](layout.md) and
[accessibility](accessibility.md) describe. The design rules are in the
[application model and
passes](../../architecture.md#application-model-and-passes), [results that are
not current](../../architecture.md#results-that-are-not-current) and [holes and
completeness](../../architecture.md#holes-and-completeness) sections of the
architecture.

The math controls depend on the editing structure, the versions and the
display model of `kosmo-math-model`, but on neither the job layer
`kosmo-jobs` nor kalyx, not even through other crates, and the basic
controls declare no `kosmo-math-` crate; the layout step of `cargo xtask
check` checks both, as [the layout step](../../../CONTRIBUTING.md#the-layout-step)
describes. The SDK facade `kosmo-sdk` re-exports both, as
`kosmo_sdk::kosmo_controls` and `kosmo_sdk::kosmo_math_controls`.

## Using it

Each control is a value that the application's `view` builds, with a
constructor and builder methods, and each implements `kosmo_ui::Control`
for every application. An application has one control type, so it puts the
controls into a control enum of its own and delegates every entry of
`Control` to them; the presentation state of that enum is
`kosmo_controls::State`, which every control of both crates shares, since
the drawing entry hands a control a `DrawContext` of its enum's state. The
documentation of each crate has an example of such an application, which
`cargo test` runs: in `kosmo-controls` a scroll view over a list of past
results, and in `kosmo-math-controls` a row of a label and the formula
editing control, whose edits the application applies to its line.

A control keeps no application state. The formula editing control is
built from the line that the model holds and sends its edits as messages;
the result view is built from the display value of the region's result
slot; the read-only formula control is built from a presentation tree; a
scroll view asks for the offset that its value gives.

## Basic controls

The column of tokens names the variants of `Space`, `FontSize`, `SizeToken`
and `ColorToken` that a control lays out and draws with, in this order;
"unless set" marks a default that a builder method changes. The tokens of its
children are not among them, except for the labels that a `MenuRow` or a
`PaletteOption` gives its view.

| Control | Value | Kind | Layout node | Tokens | Accessibility node |
| --- | --- | --- | --- | --- | --- |
| `Button` | `Button::new(label)`; `default_action`, `cancel`, `disabled`, `focused` select visual/semantic states | `button` | A padded painted `Frame` over its label | `S`; `Body`; `CornerRadius`, `BorderWidth`, `FocusRingWidth`; `Text`, `TextSecondary`, `TextDisabled`, `Accent`, `AccentText`, `Background`, `Surface`, `Border`, `FocusRing` | `Role::Button`, named by its label (with disabled flag when disabled) |
| `CommandPalette` | `CommandPalette::new(title)`; `scrolling`, `padding`, `spacing` | `command-palette` | A titled painted `Frame` over the query `TextInput` and a `PaletteList`; with `scrolling` a painted `Flex` column over the label of its title, the query and a scrolling list, which takes the height that is left | `S` for the padding and `Xs` for the spacing unless set; `Small`; `CornerRadius`, `FocusRingWidth`; `TextSecondary`, `Surface`, `FocusRing` | `Role::Dialog`, modal, named by its title |
| `Dialog` | `Dialog::application(title)` or `Dialog::system(cap, title)` | `dialog` | A framed modal dialog surface composing `GroupBox`, `Separator`, and `Button` | `M` for the padding and `S` for the spacing unless set; `Body`; `CornerRadius`; an application dialog also `BorderWidth`; `Text`, `Surface`, `Border`; a system dialog `FocusRingWidth`; `AccentText`, `Background`, `Accent`, `FocusRing` | `Role::Dialog` (`"application dialog"`) or `Role::AlertDialog` (`"system dialog"`), modal |
| `FixedBox` | `FixedBox::lines(size, lines)` or `FixedBox::token(size_token)` | `fixed-box` | A `FixedHeight` container over its first child | The font size given to `lines`, or the size given to `token` | `Role::GenericContainer`, without a name |
| `Flex` | `Flex::row()` or `Flex::column()`; `weights`, `limit`, `limit_whole`, `spacing`, `padding`, `align` | `flex` | A `Flex` container of fixed and weighted children; each `limit` limits one more fixed child, and each `limit_whole` shows one more as a whole or not at all | None unless set: a space each for `spacing` and `padding` | `Role::GenericContainer`, without a name |
| `Grid` | `Grid::columns(n)` or `Grid::weighted(&[...])`; `with_name`, `col_gap`, `row_gap`, `padding` | `grid` | A weighted `Grid` of its children | None unless set: a space each for `col_gap`, `row_gap` and `padding` | `Role::Grid`, optionally named |
| `GroupBox` | `GroupBox::new(title)`; `padding`, `spacing` | `group-box` | A titled, bordered painted `Frame` over its children | `M` for the padding and `S` for the spacing unless set; `Small`; `CornerRadius`, `BorderWidth`; `TextSecondary`, `Surface`, `Border` | `Role::Group`, named by its title |
| `Label` | `Label::new(text)`, in Fira Sans at `FontSize::Body` in `ColorToken::Text`; `font`, `size` and `color` change them, and `first_line` leaves out the words that do not fit on one line | `label` | A text leaf | `Body` and `Text` unless set | `Role::Label`, named by its whole text |
| `List` | `List::new(name)`, without spacing; `spacing` gives a spacing token | `list` | A column of its children, usually list items | None unless set: a space for `spacing` | `Role::List`, named by its name |
| `ListItem` | `ListItem::new(text)` | `list-item` | A text leaf in Fira Sans at `FontSize::Body` | `Body`; `Text` | `Role::ListItem`, named by its text |
| `Menu` | `Menu::new(name)`; renders `MenuRow` / `Separator` children | `menu` | A bordered painted `Frame` over its items | `S` for the padding and `Xs` for the spacing unless set; `Small`; `CornerRadius`, `BorderWidth`; `TextSecondary`, `Surface`, `Border` | `Role::Menu`, named by its name |
| `MenuRow` | `MenuRow::from_command_state(&CommandState)` or `MenuRow::submenu_trigger(label, enabled)` | `menu-row` | A padded painted row with label, optional check/submenu mark, and shortcut, over the reason of a disabled row | `S`; `CornerRadius`, `BorderWidth`, `FocusRingWidth`; `Accent`, `AccentText`, `Border`, `FocusRing`; its labels `Body`, `Small`; `Text`, `TextSecondary`, `TextDisabled`, `AccentText` | `Role::MenuItem` (disabled / `HasPopup::Menu`) or `Role::MenuItemCheckBox` (`Toggled`), named by its label and described by the reason that it shows |
| `PaletteList` | `PaletteList::new(name)`; `count`, `scrolling`, `spacing` | `palette-list` | A column of its `PaletteOption` children; with `scrolling` a `ScrollList` of them that keeps one in view | `Xs` for the spacing unless set | `Role::ListBox`, named by its name (how many options it has) |
| `PaletteOption` | `PaletteOption::from_command_state(&CommandState)` or `PaletteOption::new(label)`; `font`, `details`, `place`, `disabled`, `checked`, `shortcut`, `reason`, `highlighted` | `palette-option` | A padded `Frame` over its label and shortcut children, its details and the reason of a disabled option, painted when highlighted; with details as wide as its list and padded by `S` | `Xs`; `CornerRadius`, `BorderWidth`, `FocusRingWidth`; `Accent`, `AccentText`, `Border`, `FocusRing`; its labels `Body`, `Small`; `Text`, `TextSecondary`, `TextDisabled`, `AccentText` | `Role::ListBoxOption`, named by its label and described by its details and the reason that it shows (selected, disabled, `Toggled`, shortcut, which one of its list it is) |
| `ProgressIndicator` | `ProgressIndicator::determinate(name, pct)`, `steps(name, cur, total)`, `indeterminate(name, phase)` | `progress-indicator` | A horizontal painted `Band` sized by `SizeToken::ProgressHeight` | `ProgressHeight`, `CornerRadius`, `BorderWidth`; `Surface`, `Accent`, `Border` | `Role::ProgressIndicator`, named (with `min`/`max`/`value` when determinate) |
| `ScrollView` | `ScrollView::new(axis, name)`, asking for the offset 0; `request`, `steps` and `wrapping` | `scroll` | A scroll container over its first child | None | `Role::ScrollView`, named by its name |
| `Separator` | `Separator::horizontal()` or `Separator::vertical()` | `separator` | A painted `Band` sized by `SizeToken::SeparatorThickness` | `SeparatorThickness`; `Border` | `Role::Splitter` without a name, with `Orientation` |
| `Stack` | `Stack::row()` or `Stack::column()`, without spacing or padding; `spacing` and `padding` give spacing tokens | `stack` | A row or a column of its children | None unless set: a space each for `spacing` and `padding` | `Role::GenericContainer`, without a name |
| `Submenu` | `Submenu::new(name)`; depth-1 submenu panel beside or below a parent `Menu` | `submenu` | A bordered painted `Frame` over submenu `MenuRow` / `Separator` children | `S` for the padding and `Xs` for the spacing unless set; `Small`; `CornerRadius`, `BorderWidth`; `TextSecondary`, `Background`, `FocusRing` | `Role::Menu`, named by its name |
| `TextInput` | `TextInput::new(name, text)`; `caret`, `selection`, `placeholder`, `focused`, `font` | `text-input` | A padded painted `Frame` of one line that fills the width | `S`; `Body`; `CornerRadius`, `BorderWidth`, `FocusRingWidth`; `Text`, `TextSecondary`, `Accent`, `AccentText`, `Background`, `Border`, `FocusRing` | `Role::TextInput`, named by its name, with its text as the value, its selection, and a `Role::TextRun` child to which the selection refers |

- These basic controls handle commands, through `Control::handle`: `Button`
  handles `DIALOG_ACTIVATE`, `Dialog` handles `DISMISS_OVERLAY`, `ScrollView`
  handles `SCROLL_UP`, `SCROLL_DOWN`, `SCROLL_PAGE_UP` and `SCROLL_PAGE_DOWN`,
  and `TextInput` shows its caret again at each editing command, which the
  application applies to its text. `ScrollView` also implements
  `Control::scrolled`, and `TextInput` implements `Control::focus` and
  `Control::timer`, which blink the caret.
- `Label` and `ListItem` draw their laid-out text in its colour token, while
  `Button`, `CommandPalette`, `Dialog`, `GroupBox`, `Menu`, `MenuRow`,
  `PaletteOption`, `ProgressIndicator`, `Separator`, `Submenu`, and `TextInput`
  draw their token-driven surfaces, rounded borders, fills, focus rings and
  headers through `DrawContext` helpers. Pure layout containers (`FixedBox`,
  `Flex`, `Grid`, `List`, `PaletteList`, `ScrollView`, `Stack`) draw nothing
  themselves; their children draw themselves.
- Focused `ButtonKind::Default` buttons render an outer `FocusRingWidth`
  rounded ring in `ColorToken::FocusRing` plus an inset `BorderWidth`
  separation ring in `ColorToken::AccentText` so focus visibility exceeds
  WCAG 2.2 contrast thresholds in both `Standard` and `HighContrast` modes.
  `ButtonKind::Cancel` uses `ColorToken::Background` and
  `ColorToken::TextSecondary` to stay visually distinct from `Standard`.
- `ProgressIndicator::indeterminate` takes its visual phase directly from the
  view model (`0..=100`, clamped) and runs no internal frame-clock animation
  loop.
- Every basic control in `framework/controls/src/` consumes semantic design
  tokens exclusively: `xtask/src/layout/tokens.rs` statically checks during
  `cargo xtask check` that non-test code under `framework/controls/src/`
  contains zero raw `Color` or `Fx` pixel/unit constructors and zero direct
  reads of the global `TOKENS` constant (including import/type aliases and
  qualified paths).
- The math controls in `framework/math-controls/src/`, and the calculator in
  `desktop/calc/src/`, follow a narrower rule of the same check, because they
  also convert between pixels and units. Their non-test code contains no raw
  `Color` constructor either, and no `Fx::from_pixels` or `Fx::from_units`
  whose argument is written with integer literals alone, such as `12` or
  `10 * 64`; other arguments and reads of `TOKENS` are permitted. The list
  `CONVERSIONS` in `xtask/src/layout/tokens.rs` permits one literal that is no
  size, for one use: one pixel in `desktop/calc/src/app.rs`. [The layout
  step](../../../CONTRIBUTING.md#the-layout-step) states what both rules leave
  to review.
- The roles of the label, the scroll view and the stack, and the names of
  the label and the list item, are the defaults that the accessibility
  pass gives their layout nodes. A control's accessibility entry changes
  only its own node, so the role of a list's items comes from the items: a
  `ListItem` is a `Role::ListItem` below the list's `Role::List`.
- A stack places its children from the left or from the top, each at its
  own size and at the start across the stack, with its spacing between them
  and its padding on all four sides, or edge to edge without them.

### Scroll views

A scroll view is a viewport along one axis onto its first child, the
content; further children take no room. The content is laid out with a
length from 0 to `MAX_LAYOUT_INPUT` along the axis and up to the view's
largest size across it, and the view takes the content's size within its
own constraint.

- The offset that the view asks for comes from its value, `request`, not
  from its presentation state: the application keeps the offset it wants
  in its model and gives it to the view that `view` builds.
- The layout pass brings the request into the range from 0 to the
  content's length less the view's, or 0 when the content is not longer.
  After the layout pass of a round, `Control::scrolled` writes only that
  offset back into the presentation state, where `State::offset` reads it,
  so the state holds the offset that the container shows, also for a
  request beyond the range; the request itself is not changed.
- A row or a column does not limit its children along its own axis, so a
  vertical scroll view under a `Stack::column()`, or a horizontal one under a
  `Stack::row()`, is as long as its content and keeps the offset 0. A vertical
  scroll view scrolls independently whenever its parent bounds its height: at
  the root of a surface, as a weighted child of a vertical `Flex`, as its
  fixed child with a `limit`, as the child of a `FixedBox`, or under a
  `Stack::row()`. With `Flex::limit` it is as long as its content while there
  is room for it, and the weighted children keep the length given to the limit.
- A request whose absolute value exceeds `MAX_LAYOUT_INPUT` makes the
  layout of the whole surface fail with `LayoutError::InputOutOfRange`.
- `ScrollView::handle` consumes `SCROLL_UP`, `SCROLL_DOWN`, `SCROLL_PAGE_UP`,
  and `SCROLL_PAGE_DOWN`, stepping from the clamped offset written back by
  `Control::scrolled` so requests beyond the range do not accumulate. A page
  step is the length of the viewport.
- An application that scrolls a view from elsewhere gives it `steps`, each
  with a number, and the view takes the steps whose number it has not had yet.
  `ScrollStep::Start` takes it back to the offset 0, as when its content is
  another one.
- A view along `x` that is `wrapping` gives its content its own width for the
  line breaks: a text that is its child, and a measured leaf that is its child
  and asks for [`wrap_width`](layout.md#scroll-containers), break their lines as
  they would without the view, and only what is wider than that scrolls. What is
  farther inside, as in a `Stack` in the view, is as wide as it likes.
- When a [measured leaf](layout.md#measured-leaves) in it has a place to show,
  `Control::reveal` gives the view the offset at which the place is in view, and
  the view shows that offset from the next round on.

### Menus, submenus, and modal dialogs

- **`Menu`, `Submenu`, and `MenuRow`** render `MenuModel` / `CommandState`
  items (enabled, disabled, checked, submenu-indicator, and active-keymap
  shortcut text) up to submenu depth 1 using semantic tokens exclusively.
  Keyboard navigation uses inner `MENU_NAV_BINDINGS` so navigation keys do not
  leak to background controls.
- **The reason of a disabled command:** a `MenuRow` and a `PaletteOption` take
  it from the [`CommandState`](runtime.md#menus-and-command-states), or from
  their `reason` method. While the row is disabled, `reason_label()` gives it
  as a `Label` at `FontSize::Small` in `ColorToken::TextSecondary`, for the
  application's view to put on a line of its own under the title and the
  shortcut, in a `Flex::column()`; a long reason wraps. The border of a
  highlighted disabled row and hit testing take in this line. In the
  accessibility tree the reason is the description of the row, whose name stays
  the label alone, and the line is a `Role::Label` below it. Without a reason,
  or while the row is enabled, `reason_label()` is `None`, the node has no
  description and the row keeps its one line. A row made by
  `MenuRow::submenu_trigger` has no reason.
- **A palette whose list scrolls:** `CommandPalette::scrolling` keeps the title and
  the query in place while the list scrolls below them, and binds
  `PALETTE_PAGE_BINDINGS`: beside `Up`, `Down`, Execute and Cancel also `PageUp`
  and `PageDown`, and `Shift+Up` and `Shift+Down` for a keyboard without them.
  `PaletteList::scrolling` names the option to keep in view and, to show its start
  or its end or to scroll through it, where its top is. `PaletteOption::details` are
  lines below the title, at `FontSize::Small`, which an option has whether it is
  disabled or not.
- **`Dialog`** composes `GroupBox`, `Separator`, and `Button` with a modal
  focus trap (`ModalFocusTrap` / `ScopeWrap::Wrap`) returning focus to the
  opener on Cancel or close. `DialogKind::Application` (`Dialog::application`)
  paints with `ColorToken::Surface` + `ColorToken::Border` and exposes AccessKit
  `Role::Dialog` (`set_modal()`, role description `"application dialog"`).
  `DialogKind::System` (`Dialog::system(&SystemDialogCap, ...)`) paints with an
  `Accent` header, `AccentText`, and `FocusRing` border (never imitating the
  display server's `Layer::Trusted` strip) and exposes `Role::AlertDialog`
  (`set_modal()`, role description `"system dialog"`). `SystemDialogCap` has no
  public constructor for application code and is minted only by
  `SurfaceManager::request_system_dialog_cap` for a shell-privileged
  `SurfaceRole::Overlay`; the security enforcement boundary for privileged
  overlay placement remains the display server (`PermissionDenied` for
  unprivileged sessions), and trusted-path system dialogs remain planned.
- **Single-line `TextInput` clipboard support:** `TextEdit` maps semantic
  clipboard commands (`COPY`, `CUT`, `PASTE`) to `TextEdit::{Copy, Cut, Paste}`
  through `TextInput::handle_with`, so focused single-line text inputs inside
  isolated overlays (such as `CommandPalette`) receive local copy/cut/paste
  shortcuts via `KeyMapProfile::text_edit_bindings()` without leaking to
  background controls. Copy/cut/paste I/O executes against `ClipboardPort`
  through `kosmo_ui::{copy_text_model, cut_text_model, paste_text_model}`
  (filtering `U+000A`–`U+000D`, `U+0085`, `U+2028`, `U+2029` while preserving
  `U+0009` and committing `Cut` deletions atomically only after `set_clipboard`
  returns `Ok(())`).
- **Call probes:** `kosmo-controls` exposes a default-off feature
  `call-probes` (forwarded by `kosmo-sdk/call-probes`, zero external
  dependencies), which turns on the probes of `kosmo-ui` as well, recording
  eight probes when drawing interactive controls: `kosmo-controls::button`,
  `separator`, `group_box`, `menu`, `submenu`, `dialog`, `text_input`, and
  `command_palette`; and `kosmo-controls::command_reason` when a row gives the
  label of its reason. The same feature of `kosmo-math-controls` records the
  drawing of the formula editing control, of the result view and of the read-only
  formula control, and each call
  of the layout engine as `kosmo-math-layout::layout`, `fit`, `caret`, `selection`,
  `vertical`, `boxes_of` or `origin_at` (see [call probes](../../../CONTRIBUTING.md#call-probes)).

## Math controls

The tokens are named as in the table of the [basic controls](#basic-controls).
The linear text is the value of the accessibility node, or its name where it has
no value: the content of the control as text, on one line but for a result with a
condition, assumptions or an explanation.

| Control | Tokens | Role | Name | Linear text |
| --- | --- | --- | --- | --- |
| [`Formula`](#the-formula-editing-control) | `Body`; `Xs` for the width of the cursor; `BorderWidth`; `Text`, `TextSecondary`, `Error`, `Accent`, `Selection` | `Role::TextInput` | The name given to `Formula::new` | The [linear text](../math/two-dimensional-editing.md#linear-text) of the line, with `□` (U+25A1) for each hole |
| [`ResultView`](#the-result-view) | `Body`; `Text`, `TextSecondary`, `Error`, `Selection` | `Role::Status` | The name given to `ResultView::new` or `ResultView::reading` | The text that the view shows, such as `value (source 1, settings 0): 1/2`; none for an empty slot |
| [`MathView`](#the-read-only-formula-control) | `Body`; `BorderWidth`; `Text`, `TextSecondary`, `Error` | `Role::Math` | The linear text; the node has no value | The formula in one line, such as `1/2` |
| [`SettingsLine`](#the-display-settings) | `Body`; `TextSecondary` | `Role::Status` | The message `display.settings`, `Display settings` in English | All settings, such as `Fraction · 10 digits · Exact · Radians` |

## The formula editing control

`Formula::new(name, line, start, message)` builds the control over `line`, the
`EditBuffer` that the application's model holds. `start` is the start symbol
that the line is read from, such as `Start::Input` for an expression and
`Start::Condition` for a condition, and says which holes the line has.
`message` turns each `Edit` into a message of the application. The control takes
the formula, its holes, the cursor and the selection when it is built and keeps
no copy of the `EditBuffer`, so an edit reaches the line only as a message:
`update` calls `Edit::apply`, which calls the one method of `EditBuffer` that
the edit names, and the next view builds the control over the edited line.

The control makes the [presentation tree](../math/presentation-tree.md) of the
line and sets it in one [measured leaf](layout.md#measured-leaves) as the
[read-only formula control](#the-read-only-formula-control) does:

- Each [template](../math/two-dimensional-editing.md#the-templates) is drawn as
  what it is: a fraction, a superscript, a root, bars around a value, or a
  brace before two lines with the values and their conditions. Everything else
  is drawn as it was typed, also what cannot be read. Each hole has its mark in
  `ColorToken::TextSecondary`: a frame for a missing operand, argument or
  comparison and for an empty slot or line, a bar for a missing operator, and a
  `)` for a missing right bracket. An invalid line shows its holes like an
  incomplete one: `1)+` has a frame after its plus sign.
- [An error](#an-error-in-the-formula) that the application gives is marked: its
  part of the formula is in `ColorToken::Error`, with a line below it.
- The cursor is as wide as `Space::Xs` in `TOKENS` and one em high in the font
  size of the place where it stands, so it is lower in an exponent. It is drawn
  in `ColorToken::Accent` and does not blink.
- The selection is a rectangle in `ColorToken::Selection` behind the formula.
  The cursor stands at the end of it that moves and is then drawn in
  `ColorToken::Text`, which has more contrast on that color. When a selection
  leaves a slot, it [has the whole
  template](../math/two-dimensional-editing.md#moving-and-selecting).
- An empty line is as high as one with characters: at least 6/5 of the font
  size. A fraction makes the control higher.
- The formula stays on one line. In a box that is too narrow or too low for it
  the control moves everything by whole pixels, so that the cursor is in the
  middle of the box, or closer to an end when the formula ends there. It works
  this out for each frame from the cursor alone and keeps no state.
- Moving the cursor lays nothing out again, and an edit only what [changed and
  what is around it](../math/typesetting.md#after-a-change). In a formula whose
  linear text has more than 4,096 characters, the formula is laid out again where
  the cursor passes every 2,048th of them.
- A formula with more than `MAX_INPUT_NODES`, 8,192 nodes,
  `MAX_INPUT_COMMANDS`, 8,256 commands of a display list, or
  `MAX_INPUT_ITEMS`, 20,480 items of one, and one that nests too deep for a
  tree or for the layout engine, is drawn as its linear text in Fira Mono, on
  one line that is never broken. It has the same cursor, selection and marks
  of holes, and at most 4,096 characters around the cursor are laid out. A
  formula of 2,048 empty fractions side by side is just within the bounds, and
  so are 64 roots or absolute values in one another, as many as a line can
  hold. Of piecewise values 53 in one another are, because a brace is put
  together of more parts the higher it is.
  They are larger than those of the read-only control, so a window has to add
  up what else it draws.

### Its keys

These commands come from the [key maps of the
framework](runtime.md#separate-host-and-device-key-maps-and-scroll-commands),
and `Edit::of(command, start)` gives the edit of each. An edit calls the method
of `EditBuffer` with its own name, but for `Edit::MoveToPreviousHole` and
`Edit::MoveToNextHole`, which call `move_to_previous_hole` and
`move_to_next_hole` with `start`, and for a `(`, after which `Edit::TypeChar`
also calls `complete_function`:

| Key on the host | Key on the device | Command | Edit |
| --- | --- | --- | --- |
| A character `c` | The same | `INSERT_TEXT` with `c` | `Edit::TypeChar(c)` |
| `Delete` | The same | `DELETE_BACKWARD` | `Edit::DeleteBackward` |
| `Left`, `Right` | The same | `MOVE_LEFT`, `MOVE_RIGHT` | `Edit::MoveLeft`, `Edit::MoveRight` |
| `Shift+Left`, `Shift+Right` | The same | `EXTEND_LEFT`, `EXTEND_RIGHT` | `Edit::ExtendLeft`, `Edit::ExtendRight` |
| `Ctrl+A` | `Alt+A` | `SELECT_ALL` | `Edit::SelectAll` |
| `Ctrl+Left`, `Ctrl+Right`, or with the GUI key instead of `Ctrl` | `Ctrl+Left`, `Ctrl+Right` | `MOVE_TO_START`, `MOVE_TO_END` | `Edit::MoveToStart`, `Edit::MoveToEnd` |
| `Ctrl+,`, `Ctrl+.` | `Alt+,`, `Alt+.` | `PREVIOUS_HOLE`, `NEXT_HOLE` | `Edit::MoveToPreviousHole(start)`, `Edit::MoveToNextHole(start)` |

`Up` and `Down` are in the control's own table, `CURSOR_LINE_BINDINGS`, which
shadows the scrolling of the key maps. They give `MOVE_UP` and `MOVE_DOWN`, and
the control answers with `Edit::MoveTo(position)`, which calls `move_to`.

- When the control is the focused control, it handles these commands in the
  target phase and no other, so `EVALUATE_SELECTION` and `CANCEL_JOB`, from
  `Execute` and `Cancel`, go on to the application.
- A held key moves, selects, types or deletes again on each repeat, but
  `SELECT_ALL` does not repeat; a release does nothing.
- A character is typed with `type_char`, so `/` makes a fraction and `^` a
  superscript, and a `(` after `sqrt`, `rootn`, `abs` or `piecewise` makes the
  template of that function, as
  [typing](../math/two-dimensional-editing.md#typing) describes.
  A character outside the character set of the line still becomes an edit, which
  the line rejects without a change.
- `Up` and `Down` go to the place above or below that `MathBoxes::vertical` of
  the layout engine gives: into a template right beside the cursor that has a
  slot on that side, to the next slot of the same template, or out to the line
  around it.
  Where there is none, and in a formula that is drawn as a line of text, the
  command goes on to the application, which can move elsewhere with it, as the
  calculator does to [select an entry](../desktop/calculator.md#selecting-an-entry)
  of its history.
- Pressed again, they keep aiming at the place across the line where the first
  one started, also behind a slot that ends before it. Any other command ends
  that, whether the control handles it or not, and so does a change of the line
  or of its cursor from elsewhere. The control keeps that place in its
  presentation state, as `State::goal`.
- When the formula has changed since it was laid out, as when a key comes in the
  same round as a character before it, `Up` and `Down` [wait for the next
  round](runtime.md#keys-that-wait).
- The keys for the holes go to the nearest
  [hole](../math/one-line-editing.md#holes) that the line has when it is read
  from `start`. At the last one the cursor stays.
- An edit changes the model, so the round that applies it builds the view again
  and draws a frame. A key without a binding, such as `k` with Ctrl, gives no
  command, and that round draws no frame.

### An error in the formula

`Formula::with_error(place, text)` marks the part of the formula that an error
is about. `place` is a `Place` of the line. For an error of kalyx the [mapping
of error ranges](../math/formula-conversion.md#error-ranges) gives it, and for a
line that kosmo finds wrong itself it is the fragment of the `Invalid` part that
conversion reports. `text` says what is wrong in the language of the interface.
The control judges nothing and keeps nothing: it shows the error as long as the
application gives it.

- The [presentation tree](../math/presentation-tree.md#the-part-that-an-error-is-about)
  says which part that is: the smallest node around the place, so `1/0` in
  `x/(1/0)` marks the inner fraction and `=` in `x = 0` only the sign. An error
  without a place marks the whole line.
- The part is in `ColorToken::Error` with [a line below
  it](../math/typesetting.md#using-it) in the same colour. Everything stays
  where it is, the cursor too. The line is as thick as a fraction line. Where it
  comes close to one, below a letter such as `y` in the numerator of a small
  fraction in a cell of a piecewise value, each of the two has a row of pixels
  that is more its own than of the other. In a fraction that is smaller still,
  as in the exponent of `2^(y/2)`, the two can share their rows, and the colour
  of the letter tells where the error is.
- Behind a selection `ColorToken::Error` would have too little contrast. While
  something is selected, the characters of the part are in `ColorToken::Text`,
  and so are its brackets and root signs. The line below them stays in the
  colour of errors, and so do the lines of the part itself, the fraction lines
  and those above roots: a line needs less contrast than text.
- A formula that is drawn as its linear text marks the characters of the part,
  with a line one border wide below them, as far as they are laid out. A formula
  that only the mark would take beyond a bound is drawn without it, in two
  dimensions.

`explanation_of_invalid(kind)` gives the `MessageId` of the sentence for each
`InvalidKind`, such as `WrongCondition` for a condition that is used as a value.

### Its accessibility node

The node is a `Role::TextInput` named by the control's name. Its value is the
[linear text](../math/two-dimensional-editing.md#linear-text) of the line with
U+25A1 (`□`) for each hole, the missing operator and the missing right bracket
included. So `(` has the value `(□□`, although the control draws a `)` for its
missing right bracket.

`Formula::described(|id| …)` adds a description that says where the cursor is.
The function gets the `MessageId` of the place and gives its text in the
language of the interface; without the call the description does not say it:

| Place of the cursor | Message | In English |
| --- | --- | --- |
| At a hole, also in a slot | `CursorAtHole` | `Something is missing here` |
| In a numerator | `CursorInNumerator` | `In the numerator` |
| In a denominator | `CursorInDenominator` | `In the denominator` |
| In an exponent | `CursorInExponent` | `In the exponent` |
| Under a root | `CursorInRadicand` | `Under the root` |
| In the degree of a root | `CursorInDegree` | `In the degree of the root` |
| In an absolute value | `CursorInAbsolute` | `In the absolute value` |
| In the value of a piecewise value where its condition holds | `CursorInValue` | `In the value where the condition holds` |
| In the condition of a piecewise value | `CursorInCondition` | `In the condition` |
| In the value of a piecewise value where its condition does not hold | `CursorInOtherwise` | `In the value otherwise` |
| On the line outside every template | `CursorInLine` | `In the line` |

In a slot inside another one the description names the innermost.

While the control [shows an error](#an-error-in-the-formula) the node is invalid,
`Invalid::True`, and the description begins with what is wrong. The place of the
cursor is the line after it.

## The result view

`ResultView::new(name, shown)` builds the view from `shown`, the display
value that the region's `ResultSlot::shown` gives: `Shown::Empty`,
`Shown::Current` or `Shown::Stale` with a `DisplayItem` of the display model
of `kosmo-math-model`. The view takes nothing else: the slot has judged the
result against the region's versions, and the view reads neither the
versions nor the line being edited. `ResultView::reading(name, shown, reading,
locale)` builds the same view for a reader who [selects a part of the
result](#the-selected-part) and opens and closes the [places where parts are left
out](#long-results). `ResultView::waiting` and `ResultView::with_approximate` show a
result that [is not there yet, or an approximate one](#waiting-and-approximate-results)
too.

The text of the view is the lines of the item as the display model writes
them, one for the value, the state or the error and then one each for the
condition and the assumptions of a value that has them:

```text
<head> (source S, settings T[, stale]): <text>
```

- The head is `value`, `state` or `error`, the name of the kind of any other
  value, such as `roots`, or `internal error` for an output line of kalyx
  that could not be read; and `condition` or `assumptions` for the lines
  below a value. [What a result
  shows](../math/formula-conversion.md#what-a-result-shows) lists them all.
  `S` and `T` are the source and settings versions of the request; the
  context version is not written. `, stale` marks a stale result.
- The text of a value is its display text as kalyx writes it, and the text
  of a state its name. The text of an error is the name of its kind, with
  the limit, the value allowed and the amount for a `ResourceLimit`, and
  then its place, such as ` at items a..b`, as [output
  lines](../math/formula-conversion.md#output-lines) describes; kalyx's
  message is not shown. The text of an
  output line that could not be read says why, in English.
- `ResultView::explained(text)` adds a line below an error of the kinds
  that `explanation_of` explains, such as `OutsideDomain`: `text` gives the
  text of the message in the language of the interface. Any other result
  stays as it is.
- The texts after the colons are bounded by `MAX_VIEW_BYTES`, 4,096 bytes,
  together. Each may take an equal part, and what a short one leaves goes to
  the longer ones. A text longer than its part keeps its longest beginning
  that ends on a UTF-8 character boundary within it, followed by
  ` ... (L bytes)` with its length `L`, as `DisplayItem::lines_within` writes
  it, so the condition of a long value is always among the lines. The bound
  applies to the result's own texts before escaping, and `L` is their length.
  It bounds bytes and not height: a view that is taller than its room is cut
  off at the bottom, where the condition is, unless a scroll view holds it. A
  text without a place to break it can be wider than the view as well.
  The display model holds up to `MAX_DISPLAY_BYTES`, 65,536 bytes, of text,
  which `DisplayItem::lines` shows, as the [line-mode
  terminal](../desktop/line-mode-terminal.md#output) does; the view shows
  fewer so that every glyph of a result fits one display list. The bound is
  about text alone: a formula is not cut, but [parts of a long
  one](#long-results) are left out.
- Every character outside 0x20 to 0x7E is written as `\u{h}`, its code
  point in lowercase hexadecimal digits, as the line-mode terminal writes
  its lines, so a name with a control character, such as U+0085, or a
  bidirectional control character, such as U+202E, shows the escape and
  never reaches the text leaf; so does any other character outside ASCII.
  The display model and the reading of output lines do not change.
- A value that is a number is written in the notation of the `ResultReading`, as
  the [display settings](#the-display-settings) describe. `L` is then the length of
  the number in that notation.

A value, its condition and its assumptions are drawn in two dimensions. The
head of each line, up to its colon, stays text, and the formula stands behind
it on the same baseline:

- The trees are those that `DisplayItem::parts` gives, set as [the read-only
  formula control](#the-read-only-formula-control) sets a formula, so `1/2` is
  a fraction, `sqrt(2)` a root, and several conditions stand below each other.
- A formula that has no room beside its head starts at the left edge below it.
  One that is wider than the view is broken [into lines](#long-results).
- A line is text as well when its part has no structure in two dimensions: a
  value of a [kind that is not read
  back](../math/formula-conversion.md#what-a-result-shows), such as the
  relation that solves an inequality; one assumption; a part that does not read
  back as a complete line; and a part that is longer than `MAX_DISPLAY_BYTES`.
  So is a condition that nests deeper than the 64 levels of the engine.
- The view draws at most `MAX_MATH_NODES` nodes in all its formulas together,
  `MAX_MATH_COMMANDS` commands and `MAX_MATH_ITEMS` items, its heads and lines of
  text included. As much of the value as it takes is left out for that. When the
  condition alone is beyond a bound, the view as a whole is text, because a
  condition is always whole.
- There is an eighth of an em above and below each formula, so a fraction does
  not touch the next line. The baselines of the lines are whole pixels apart,
  and so all of them are on whole pixels.
- The width of a value goes up to the next whole pixel, as far as there is room,
  also when all of it is text, so a scroll view that is as wide and starts on a
  whole pixel dims nothing at its right edge.

| Display value | Drawing at `FontSize::Body` | Color token |
| --- | --- | --- |
| A current value | Its heads in Fira Sans and its formulas in Fira Math | `Text` |
| A current state | Its text in Fira Sans | `Text` |
| A current error, or an output line that could not be read | Its text in Fira Sans | `Error` |
| Any stale result | As the current one | `TextSecondary` |
| A result that is [not there yet](#waiting-and-approximate-results) | Its text in Fira Sans | `TextSecondary` |
| An [approximate result](#waiting-and-approximate-results) below another one | Its text in Fira Sans | That of the one above |
| An empty slot | Nothing: an empty leaf, which takes no room | |

- The text of the value `1/2` of the source version 1 is
  `value (source 1, settings 0): 1/2`, and once the region's settings
  version has become 1 it is `value (source 1, settings 0, stale): 1/2`. The
  division by zero of `0*(1/0)` shows as
  `error (source 0, settings 0): DivisionByZero at items 3..6`.
- The place of an error appears only in the text. The view marks nothing in the
  line being edited; an application that wants the error marked there gives it to
  the [formula editing control](#an-error-in-the-formula).
- The view's accessibility node is a `Role::Status` named by its name,
  whose value is the text of the view, whether or not it is drawn in two
  dimensions; for an empty slot it has no value.
- The view keeps nothing in its presentation state and handles no
  command. A control enum that wants keys to go through the result handles them
  itself with `ResultView::step`.

### The selected part

One part of a result can be selected. What is selected and what is opened is in a
`ResultReading`, which the application keeps beside the result and gives to
`ResultView::reading`. It names the part by its characters in the text of the
result, so nothing changes it but a step, another result, or a place that is opened
or closed.

- A part is what one [source](../math/presentation-tree.md#the-parts-of-a-formula)
  names: the whole value, a term, a factor with its brackets, a denominator, a
  single number, name or sign, or the mark that stands for what is left out. A value
  that is a line of text is one part, without its head.
- `ResultView::step` says where a step goes in the layout that is on the screen, and
  `ResultReading::select` takes that. The control that handles the key asks
  `Context::is_outdated` first and [puts the key off](runtime.md#keys-that-wait) then.

  | Step | Where it goes |
  | --- | --- |
  | `Inner` | To the first part inside |
  | `Outer` | To the part around |
  | `Next`, `Previous` | To the part after or before it that has the same part around it. The value, its condition and its assumptions are beside each other |

  Where nothing is, the step gives nothing. In `1/(x + 1)`, `Inner` goes from the
  whole value to the `1`, `Next` to the denominator `(x + 1)`, and `Inner` from there
  to the `x`.
- A sign that is not drawn, such as the product of `2x`, and typed spaces have no
  room, so a step passes them over. The step goes to the box of the part beside it
  and asks the layout what is there.
- The selected part has a ground in `ColorToken::Selection`: the box of the part, as
  wide as it and as high as its ink, on each line that it is on. A part of more than
  32 lines has one rectangle behind those between the first 30 and the last one. In a
  text the ground is as high as the line.
- When another part is selected, the scroll views around the result bring it into
  view once, with all of its lines, down and to the side, and show the start of one
  that is larger than they are. They do so for a mark after each step that opens or
  closes a place. A reader who then scrolls away stays there, also when the window or
  the size of its text changes, or a place opens and another part stays selected.
- A number that is rounded is one part, without the sign ≈ before it, since its
  digits are none of the text of the result. While some of them are left out, their
  mark is selected with it: the steps to the mark and the steps between the parts come
  to the same place, the ground is behind the whole number, and `More` and `Less` open
  and close it.
- `ResultReading::select_value` selects the whole value and says whether there is one:
  a state and an error have nothing to select. `deselect` selects nothing, and `clear`
  forgets what was opened too. The application calls `clear` when another value is
  shown, or the same one under another condition or other assumptions.
- When a part that is selected is not shown any more, because a place is closed, the
  smallest part around it is selected. A stale result keeps what is selected in it.

### Waiting and approximate results

- `ResultView::waiting(name, versions)` is for a result that is not there yet, when no
  older one is there to show as stale. Its text is `pending (source S, settings T)`
  with the versions of the request, and nothing in it can be selected.
- `ResultView::with_approximate(name, exact, approximate, reading, locale)` shows an
  exact result with an approximate one of the same request below it, always in this
  order. The exact one can be `Exact::Waiting`. The line of the approximate one begins
  with `approximate` in place of the kind of the result, such as `approximate (source
  0, settings 0): 0.333`, and shows at most 256 bytes of its text. It is a line of
  text in the colour of the lines above it and cannot be selected.
- `pending` and `approximate` are the same in every language, as `value`, `state`,
  `stale` and the other words in front of a result are.
- Both have the same accessibility node as any other result, whose value is their
  text.

### Long results

What a long formula leaves out, where a line of it ends and what happens when a
line is too wide follow the rules for [what a long formula leaves
out](../../architecture.md#what-a-long-formula-leaves-out) and for the [lines of a
long formula](../../architecture.md#lines-of-a-long-formula). In the view they
look like this:

- A mark `⋯` stands where parts are missing, with their number behind it in the
  language of the interface, such as `31 terms`. `note_of` gives this note. At a
  place where no more fits it says `31 more terms do not fit`.
- The `ResultReading` holds what the reader opened. The application applies an
  `OmissionStep` to it with `step` for each command. Going to a mark with a
  [step to the part beside it](#the-selected-part) and with `Next` is the same, and
  `omission` says which place is selected. The steps are:

  | Step | What it does |
  | --- | --- |
  | `Next`, `Previous` | Selects the next place or the one before in reading order, from the last one the first and the other way round |
  | `More` | Shows more at the selected place, or at the first one when none is selected. When nothing is missing there any more, the next place is selected, and behind the last one the smallest part around it |
  | `Less` | Takes the last `More` back and selects its place |

  A part that is selected and is no mark stays selected with `More` and `Less`.
- The ground of a mark is behind its note too.
- The formulas are broken at `MeasureContext::wrap_width`, which is the width of
  the view or, in a [wrapping scroll view](#scroll-views), of that. A formula in
  lines stands below its head. When one of its lines is too wide, all formulas of
  the result are one step smaller, and what is too wide even then makes the view
  wider, so that the scroll view around it scrolls. A wider view never needs more
  lines while the size is the same.
- A place that is opened within the bounds of the tree can still be too much to
  draw. The view then shows as much as before that step, and the place says that
  no more fits. Another place that is opened afterwards is shown when it fits.
  When there is no room for this longer note, the place keeps its shorter one,
  and no later step shows more until this one is taken back.
- None of this changes the text of the view, its accessibility value or what is
  copied, and nothing is computed again.

### The display settings

`DisplaySettings` holds how the user wants results to be shown. So far that is the
notation of numbers and how many significant digits they have, the `NumberFormat` of
[numbers in another
notation](../math/presentation-tree.md#numbers-in-another-notation). The application keeps
the settings and gives the format to the `ResultReading`. Nothing is computed again
for another setting, no request is submitted, and the versions of the result stay. A
setting that changes a result itself, such as a complex domain, does not belong here
but to the settings of a request.

- `with_digits` leads from a fraction to a decimal, because a fraction has no digits
  to choose, and keeps every other notation. `with_notation` keeps the digits, also
  through a fraction. `with_next_notation` goes from a fraction to a decimal, then to
  scientific and to engineering notation, and back.
- `ResultReading::set_format` writes the value of the result in another format. When
  its formula becomes another one, all places in it are closed, and the smallest part
  around the selected one that is still shown is selected, which of a numerator is the
  whole number. When the formula is the same, as that of a sum is in every notation
  and that of an integer as a decimal, what is opened and selected stays. `clear`
  keeps the format for the next result.
- In a formula ≈ stands before a number that is rounded, and in text the word of
  `calc.approximately`, such as `value (source 0, settings 0): approximately
  0.333333`. A number that is exact has neither, in no notation. The word is in the
  language of the view and is not escaped, unlike the text of the result. The
  accessibility value of the view has it too, so a reader who does not see ≈ hears
  that the number is rounded.
- `item_in` gives the result with its number in another notation and says whether it is
  rounded, and `say_rounded` puts the word into its line. An application that writes a
  result somewhere else uses both, so that no rounded number is taken for the exact
  one. What it copies and inserts is the text of the result itself, which stays exact.
- Only a value that is a number has another notation. Any other value, such as `x/3`,
  a condition, the assumptions, a state, an error and the line of an [approximate
  result](#waiting-and-approximate-results) are as they were.

`SettingsLine::new(settings, catalog)` is the control that says them on one line: the
notation, the digits, that results are exact, and the unit of angles, with a dot
between two of them. The last two cannot be changed yet. The number of digits is there
for a fraction as well, since it is the one that the next notation will have. When the
line is too narrow, the last settings are missing, each as a whole and with the dot
before it. The value of its accessibility node always has all four.

## The read-only formula control

`MathView::new(tree)` shows the [presentation
tree](../../architecture.md#presentation-tree) `tree` in two dimensions, at
`FontSize::Body` in the bundled fonts: Fira Math, and Fira Sans for what the
math font does not have. [Typesetting formulas](../math/typesetting.md) says how
the parts of a formula are set.

```rust
use kosmo_math_controls::MathView;
use kosmo_math_model::Origin;
use kosmo_math_model::presentation::{Node, NodeKind, PresentationTree, TooDeep};

fn half() -> Result<MathView, TooDeep> {
    let number = |digits: &str| Node::new(NodeKind::Number(digits.into()), Origin::Frame);
    let half = NodeKind::Fraction { numerator: number("1")?, denominator: number("2")? };
    Ok(MathView::new(PresentationTree::new(Node::new(half, Origin::Frame)?)))
}
```

- The control is a [measured leaf](layout.md#measured-leaves) with the size and
  the baseline of the formula, so a row that is aligned by baseline puts it on
  the line of the text beside it. Ink that leans out at the left or at the right
  end counts to its width.
- Drawing puts the baseline and the left edge on whole pixels, as for every
  measured leaf. So a formula has the same pixels wherever its box lies between
  them, as long as the boxes around it [leave it
  room](layout.md#measured-leaves).
- The formula is drawn in `ColorToken::Text`; its holes, its notes, the dots of
  parts that are left out and the signs that stand for a missing bracket or
  operator in `ColorToken::TextSecondary`; and a part that an error is about,
  with the line below it, in `ColorToken::Error`.
- Its accessibility node is a `Role::Math` that is named by the formula written
  in one line, such as `1/2`, which `MathView::name` gives. The name is whole and
  has every character as it is, also one that cannot be seen. The node has no
  value.
- A formula has three bounds besides the 64 levels of the engine:
  `MAX_MATH_NODES`, 4,096 nodes; `MAX_MATH_COMMANDS`, 4,096 commands of a
  display list; and `MAX_MATH_ITEMS`, 16,384 items of a display list, which are
  glyphs and elements of paths. Of one that is beyond a bound [parts are left
  out](#long-results), as in a result with nothing opened, with their number in
  the language that `MathView::in_language` gives, English without it. When
  that does not help, it is one line of text in Fira Sans. The bounds leave room
  for the rest of a window,
  whose display list is refused as a whole when it is too long. They are for one
  control: a window with several large formulas has to keep their sum within the
  [limits of a display list](rendering.md#display-lists).
  `MathView::within(tree, name, locale, most)` is for a formula that is one of
  many: it draws at most the commands and items of the `DrawBounds` that it is
  given. It leaves out what a result with nothing opened leaves out, whether the
  formula would fit or not, then more in at most three steps, and becomes a line of
  text, cut with ` ...`, when that is not enough. The conditions of a list and
  those beside the values of a piecewise value are never left out; a condition
  alone looks like a value, so it is given as a list of one.
  `MathView::is_shortened` tells of the box of a view in the layout whether it shows
  its formula in part.
  Its name is the one that it is given. In the line,
  control characters and characters that cannot be seen are written as their
  code points, and it is cut after 4,096 characters, far beyond the right edge
  of the widest surface.
- A formula that is wider than the control is broken into lines and set one step
  smaller, as in a result. What is wider or higher than the box even then is cut
  off, unless a scroll view holds it.
- The control keeps nothing in its presentation state and handles no command.
  It has no cursor and no selection.

The calculator shows the entries of its
[history](../desktop/calculator.md#the-history-list) with this control. The result
view sets its formulas in the same way, but as parts of one leaf, so that a result
stays one node for a screen reader.

## The panels of templates and functions

An `InsertPanel` is what an application holds while a panel is open: its entries,
the query and the selected entry. `InsertPanel::templates` offers the six
[templates](../math/two-dimensional-editing.md#the-templates).
`InsertPanel::functions` offers the 11 functions, the 5 other heads of calls that
stand in a value, the 2 constants and the 65 operations of kalyx 0.2.0, from the
static tables `FUNCTIONS`, `CONSTANTS` and `OPERATIONS`, which are [compared with
kalyx](../math/formula-conversion.md#what-a-line-can-say-to-kalyx).

```rust
use kosmo_math_controls::{InsertPanel, PanelAction, PanelChoice, PanelOutcome};
use kosmo_math_model::{EditBuffer, Insertion, TemplateKind};
use kosmo_types::MonoTime;
use kosmo_ui::{L10nError, Locale};

fn choose_the_second() -> Result<(), L10nError> {
    let line = EditBuffer::new();
    let mut panel = InsertPanel::templates(Locale::En, Some(&line))?;
    panel.apply(PanelAction::Next, MonoTime::ZERO);
    let outcome = panel.apply(PanelAction::Choose, MonoTime::ZERO);
    let superscript = PanelChoice::Insert(Insertion::Template(TemplateKind::Superscript));
    assert_eq!(outcome, Some(PanelOutcome::Chosen(superscript)));
    Ok(())
}
```

- `InsertPanel::view` gives the view, for a surface of its own: a [palette whose
  list scrolls](#menus-submenus-and-modal-dialogs). Its controls are those of
  `kosmo-controls`, and the application puts each `PanelPart` into its control
  enum. `PanelAction::of` turns the commands of the palette's keys into actions,
  and `InsertPanel::apply` does them and says what was chosen. The panel changes no
  line: the application applies `Edit::Insert`, which is [one
  edit](../math/one-line-editing.md#editing-operations).
- An entry of a function shows how it is written with the names of its parameters,
  what it does, and where it is defined. That of an operation shows its name with
  its operands, and what is typed in the terminal to run it, if the terminal can.
- An entry that cannot be chosen is disabled and says why. For a template or a
  function, a copy of the formula tells when the panel opens: it would be nested
  too deep or too long, or the brackets of the selection do not pair. Without a
  formula, the cursor is in none. An operation can be chosen if the application
  says so; another one runs only in the terminal, or this version cannot run it.
  Execute does nothing on such an entry.
- An entry matches a query when each of its words stands in the name of the entry
  or in how it is written, or begins a word of the explanation. The case of letters
  does not count. Of a word such as `sin(x)` only what comes before the bracket
  counts, and of how an operation is written only the names of its operands beside
  `<input>` and `<variable>`: what is typed in the terminal is not searched. The
  entry with the query as its name comes first, then those whose names begin with
  it, those with it elsewhere in the name, those with it in how they are written,
  and the others. When the text of the query changes, the first one is selected and
  shows its start.
- `Up` and `Down` select the entry above or below and go round at the ends.
  `PageUp` and `PageDown`, or `Shift+Up` and `Shift+Down`, select the fifth entry
  above or below, stop at the first and the last one, and show the start of the
  entry, at the top of the list unless the list ends before. In an entry that is
  higher than the list `Down` first scrolls by lines to its end, and `Up` to its
  start. For this the application tells the panel after each layout where the list
  is (`InsertPanel::laid_out`), and puts off a key whose action `waits` when another
  one came before it in the round.
- All entries are in the accessibility tree, also those out of view: a modal
  `Role::Dialog` with the title, a `Role::TextInput`, and a `Role::ListBox` of
  `Role::ListBoxOption` nodes, of which exactly one is selected while any matches.
- With `call-probes`, each view of a panel records
  `kosmo-math-controls::insert_panel`.

`argument_hint(line, messages, functions)` gives the text about the argument at the
cursor of `line`, from the same tables: `rootn, argument 2 (n): The principal nth
root`, or `None` outside a call. [What it
says](../math/templates-and-catalog.md#the-argument-at-the-cursor) begins with the
name and the number, so that a label with `Label::first_line`, which shows only the
first line of its text, still has them in a narrow window. An application keeps the two
catalogs, `Catalog::builtin` and `Catalog::functions`, and asks in each view. With
`call-probes`, each call records `kosmo-math-controls::argument_hint`.

## Goldens

The goldens of `kosmo-controls` hold the layout tree, `layout-<scene>`, and the
drawing, `<scene>`, of its scenes: 40 goldens in
`framework/controls/tests/golden/MANIFEST`, of 212 goldens across the
repository. A scene has the name of its control's kind, and a control with two
scenes adds what tells them apart. `MenuRow` is drawn in the scenes of the
menus, and `PaletteList` and `PaletteOption` in those of the command palette;
they have no scenes of their own. The surface has 120 × 80 pixels, except for
`button` (180 × 84), `command-palette` and `command-palette-high-contrast` (340
× 480), `dialog-app` and `dialog-system` (240 × 150), `group-box` (140 × 80),
`menu` (200 × 220), `progress-indicator` (140 × 60), `scroll` (100 × 50 for the
vertical scroll view over a list of six items that asks for 30 pixels),
`submenu` (260 × 150), `text-input-caret` (180 × 48) and `text-input-selection`
(200 × 48). Those of `kosmo-math-controls` hold the drawings of the formula
editing control over a line with each kind of hole or with the cursor between
two items, `formula-<case>`, on a surface of 160 × 24 pixels, but of 160 × 44 for
`formula-operand-hole`, a fraction; over eight formulas with the cursor in each
kind of slot, with a selection or larger than their surface,
`formula-edit-<case>`, each on a surface of its own
size, three of them in high contrast and the eight together at all four font
sizes; over four formulas with an error, `formula-error-<case>`, each on a surface
of its own size, one of them in high contrast and one at the font size 150 %; of
the result view over a current value, a current error and a stale
value, `result-<case>`, on a surface of 440 × 48 pixels for the values and of
440 × 24 for the error, and of the read-only formula control over twelve
formulas, `math-<case>`, each on a surface that has room for it. Four of the
twelve are in high contrast, and the twelve together are at all four font sizes.
A round lays each scene out and draws it with the table of design tokens
of its appearance and the bundled fonts, and vello_cpu draws the frame over the
background colour. [The goldens step](../../../CONTRIBUTING.md#the-goldens-step-and-cargo-xtask-golden)
describes the files and the commands that write and verify them.

## Limits

- Of a result that it draws as text, the result view shows at most 4,096
  bytes, a bound that applies to the result's own text before escaping; the
  rest of a longer result cannot be shown, selected or expanded in the view.
  Its accessibility value has the same bound, also for a longer result that is
  drawn whole in two dimensions.
- A fraction, a root and what stands between brackets or bars are not broken
  into lines.
- Only parts that have one source can be selected, not several beside each other,
  such as two of three terms. The calculator selects nothing but the places where
  parts are left out so far, and no application shows a result that is waited for or an
  approximate one.
- When a step is too much to draw, the view alone knows it. The application
  counts the step, so `Less` has to take it back before it closes what is shown.
  When it takes the place to be open as a whole, `Next` and `Previous` pass its mark
  by, which the view still shows with the note that no more of it fits. The steps to
  the part beside it reach the mark, and `More` opens nothing there.
- When a result has too much to draw as formulas, all of it is text without marks.
  `Next` and `Previous` still go to the places, with the ground behind the whole value.
- What is selected is only drawn. The accessibility node of the result says nothing
  about it.
- When a rounded number of which digits are left out is wider than its scroll view,
  the view shows where the number starts, and the mark can be outside.
- An approximate line has the colour of the result above it, so it looks stale below
  one that is waited for, and like an error below an error.
- The formula editing control has no key to delete forwards and does not react
  to a pointer. It breaks no formula into lines, and its cursor does not blink.
- Only the [templates](../math/two-dimensional-editing.md#the-templates) of the
  line are drawn in two dimensions while a formula is edited. `root(8, 3)`, whose
  name has no template, is drawn as characters.
- A vertical scroll view directly inside an unbounded `Stack::column()` (or
  a horizontal one directly inside an unbounded `Stack::row()`) stays at
  offset 0 because `Stack` does not bound its children's main-axis length;
  place it inside a weighted `Flex` slot, a `Flex` slot with a `limit`, a
  `FixedBox`, or the surface root when it needs a bounded viewport.
- Every control of an application shares `kosmo_controls::State`, so a
  control with presentation state of its own adds it to that type.
- There is no multi-line text field yet, a list item holds only text, and
  trusted-path system dialogs remain planned.
- The accessibility nodes have no actions, as
  [accessibility](accessibility.md#limits) states for every control.

## Requirements

The tests are in the `tests/` directories of `framework/controls` and
`framework/math-controls`, and the unit tests in the `tests` modules under
`src/` of their crate (named here with their module, such as
`result::tests::…`). The tests of event scripts run the script runner of
`kosmo-testkit` on the headless backend with its test hooks, which the
math controls take as dev-dependencies. No test sleeps or reads the wall
clock.

1. The layout tree and the drawing of the scenes of `Label`, `List`,
   `ListItem`, `ScrollView` and `Stack` match their goldens byte for byte, as
   requirements 19 and 23 state for the other controls: the label `1+2 = 3`;
   the list `History` of two items with the spacing `Space::S`; the list
   `History` of one item; the vertical scroll view `History` of 100 × 50
   pixels over a list of six items, asking for 30 pixels; and a row of two
   labels with the spacing `Space::S`. Laying out and drawing each scene
   twice through one font set gives its goldens, and a golden that differs
   fails with the first difference. Tests: `kosmo-controls`
   `tests/golden.rs`:
   `the_layout_tree_of_a_label_matches_its_golden`,
   `the_drawing_of_a_label_matches_its_golden`,
   `the_layout_tree_of_a_list_matches_its_golden`,
   `the_drawing_of_a_list_matches_its_golden`,
   `the_layout_tree_of_a_list_item_matches_its_golden`,
   `the_drawing_of_a_list_item_matches_its_golden`,
   `the_layout_tree_of_a_scroll_view_matches_its_golden`,
   `the_drawing_of_a_scroll_view_matches_its_golden`,
   `the_layout_tree_of_a_stack_matches_its_golden`,
   `the_drawing_of_a_stack_matches_its_golden`,
   `every_scene_laid_out_and_drawn_twice_through_one_font_set_gives_its_goldens`,
   `a_golden_that_differs_from_its_scene_fails_with_the_first_difference`.
2. `Label`, `List`, `ListItem`, `ScrollView` and `Stack` have their roles and
   names in the first round's accessibility pass, as requirements 19, 22 and
   23 state for the other controls: a label is a `Role::Label` named by its
   text, a list a `Role::List` named by its name, a list item a
   `Role::ListItem` named by its text below a list, a scroll view a
   `Role::ScrollView` named by its name, and a stack a
   `Role::GenericContainer` without a name. Tests: `kosmo-controls`
   `tests/accessibility.rs`:
   `a_label_is_a_label_named_by_its_text`,
   `a_list_is_a_list_named_by_its_name`,
   `a_list_item_is_a_list_item_named_by_its_text_under_a_list`,
   `a_scroll_view_is_a_scroll_view_named_by_its_name`,
   `a_stack_is_a_generic_container_without_a_name`.
3. A scroll view keeps the offset of a request in range, and a request of
   500 pixels scrolls to the end of its range, which `scrolled` writes
   back; a round with only a key that no control handles draws no frame.
   Tests: `kosmo-controls` `tests/round.rs`:
   `a_scroll_view_keeps_the_offset_of_a_request_in_range`,
   `a_request_beyond_the_content_scrolls_to_the_end_of_its_range`,
   `a_key_that_no_control_handles_gives_no_frame`.
4. The spacing and padding of a stack place its children, and so does
   their absence; the font, font size and colour of a label lay its text
   out and draw it. Tests: `kosmo-controls` `tests/values.rs`:
   `a_stack_places_its_children_with_its_spacing_and_padding`,
   `a_label_lays_out_and_draws_in_its_font_size_and_colour`,
   `a_stack_or_a_list_without_spacing_or_padding_places_its_children_edge_to_edge`.
5. Each of the keys `Left`, `Right`, `Delete` and `7`, pressed in an event
   script that the script runner replays on the headless backend, is
   handled by the formula editing control as its command, the application
   applies the one edit that the command gives, and its line then equals
   the line built directly with the method of `EditBuffer` that the edit
   names, `type_char` for the `7`, field by field. A `(` behind the name of one
   of the four functions is a second edit of the line. Tests:
   `kosmo-math-controls` `tests/key_map.rs`:
   `left_moves_the_cursor_from_the_end_of_12_to_1`,
   `right_moves_the_cursor_from_the_start_of_12_to_1`,
   `delete_at_the_end_of_12_leaves_1`,
   `a_character_at_the_end_of_1_plus_inserts_one_character`,
   `a_left_bracket_behind_the_name_of_a_function_makes_its_template`.
6. Each of fifteen incomplete inputs, built from an
   empty line by the keys of an event script, equals the line built
   directly with the methods of `EditBuffer`, field by field, with the
   same holes and completeness, and two runs of the script write the same
   record: `1/□`, a fraction with an empty denominator, `□+□`, `x^□`, a
   superscript with an empty exponent, `(□`, `(1+2`, the empty line, `2x`,
   `2(x+1)`, `-□`, `1+-□`, `((1)`, and each function with a template right after
   its `(`. Tests: `kosmo-math-controls`
   `tests/incomplete_inputs.rs`:
   `one_over_a_hole`,
   `a_hole_plus_a_hole`,
   `x_to_the_power_of_a_hole`,
   `a_left_bracket_before_a_hole`,
   `an_unclosed_bracket_after_deleting_the_right_one`,
   `an_empty_line_after_deleting_its_only_item`,
   `a_number_before_a_name_misses_an_operator`,
   `a_number_before_a_bracket_misses_an_operator`,
   `a_unary_minus_before_a_hole`,
   `one_plus_a_unary_minus_before_a_hole`,
   `a_left_bracket_typed_before_a_closed_pair`,
   `a_function_with_a_template_and_a_left_bracket`.
7. The drawings of the formula editing control over `1/` with the cursor in
   its empty denominator, over `+` with two missing operands, over `(` with a
   missing operand and a missing right bracket at one place, over `2x` with a
   missing operator, over the empty line, and over `1+2` with the cursor between
   two items match their goldens byte for byte, and drawing each scene twice
   through one font set gives its golden; the line of each scene with a hole,
   built directly, is the line in which the event script of its incomplete input
   ends. Tests: `kosmo-math-controls` `tests/golden.rs`:
   `a_missing_operand_with_the_cursor_in_front_of_it_matches_its_golden`,
   `two_missing_operands_match_their_golden`,
   `a_missing_operand_and_a_missing_right_bracket_at_one_place_match_their_golden`,
   `a_missing_operator_matches_its_golden`,
   `the_empty_line_matches_its_golden`,
   `the_cursor_between_two_items_matches_its_golden`,
   `every_scene_drawn_twice_through_one_font_set_gives_its_golden`,
   `each_scene_with_holes_is_the_line_that_its_event_script_builds`.
8. The keys `Left`, `Right`, `Delete` and `7` pressed in one round become four
   edits of the line, and the round draws a frame; `Execute` and `Cancel` reach
   the application; a repeat moves again and a release does nothing; a character
   outside the character set is an edit that the line rejects; `k` with Ctrl has
   no binding and gives no frame; and `Left`, pressed while a child below
   the control is the focused control, reaches the control only in the
   bubble phase and gives no edit. Each key of both key maps that extends the
   selection, selects the line or goes to an end or to a hole becomes its edit.
   Tests: `kosmo-math-controls` `tests/commands.rs`:
   `the_four_keys_of_the_minimal_key_map_become_edits_of_the_line`,
   `submitting_and_cancelling_go_on_to_the_application`,
   `a_repeat_moves_again_and_a_release_does_nothing`,
   `a_character_outside_the_character_set_is_an_edit_that_the_line_rejects`,
   `a_character_with_ctrl_has_no_binding_and_gives_no_frame`,
   `the_keys_for_moving_and_selecting_become_edits_of_the_line`,
   `a_command_that_bubbles_up_from_a_focused_child_is_no_edit`.
9. Every character of the character set of a line has a glyph in Fira Math, in
   which the control draws a line of all of them and one with a fraction. Test:
   `kosmo-math-controls` `tests/two_dimensional_input.rs`:
   `a_formula_is_set_in_the_font_of_formulas`.
10. The formula editing control is a `Role::TextInput` named by the name
    that the view gives it, such as `Input` or `Expression`, whose value
    writes each hole as U+25A1 and each template as the characters that it
    stands for. Its description names the place of the cursor: the line or a
    slot of a template, the innermost of several, and before these a hole. While
    the control shows an error, the node is invalid and its description begins
    with the error. Tests: `kosmo-math-controls`
    `tests/accessibility.rs`:
    `the_control_is_a_text_input_named_by_its_name`,
    `the_node_takes_the_name_that_the_view_gives_the_control`,
    `each_hole_is_written_as_a_white_square_in_the_value`,
    `a_template_is_written_as_the_characters_that_it_stands_for`,
    `the_description_says_where_the_cursor_is`,
    `an_error_makes_the_node_invalid_and_comes_first_in_its_description`.
11. The result view shows a current value and a current state in
    `ColorToken::Text`, a current error and an output line that could not be
    read in `ColorToken::Error`, and a stale value and a stale error in
    `ColorToken::TextSecondary`; a value as its head and its formula, and
    anything else as one run of one glyph for each character. A condition and
    assumptions are shown on lines of their own below the value, whose
    baselines are whole pixels apart, and an error with an explanation shows it
    in the language of the interface. Tests: `kosmo-math-controls`
    `tests/result_view.rs`:
    `each_result_is_shown_in_the_colour_token_of_its_kind`,
    `a_condition_and_assumptions_are_shown_below_the_value`,
    `each_error_with_an_explanation_shows_it_in_both_languages`,
    `the_table_of_explained_errors_is_that_of_the_catalogs`.
12. The drawings of the result view over the current value `1/2`, over the
    current division by zero at the items 3..6 and over the value `1/2`
    stale after a change of the settings version match their goldens byte
    for byte, and drawing each scene of both controls twice through one font
    set gives its golden; the golden directory holds the golden of each
    scene and no other file, and a golden that differs fails with the first
    difference. Tests: `kosmo-math-controls` `tests/golden.rs`:
    `a_current_value_matches_its_golden`,
    `a_current_error_matches_its_golden`,
    `a_stale_result_matches_its_golden`,
    `every_scene_drawn_twice_through_one_font_set_gives_its_golden`,
    `every_scene_has_its_golden_and_the_directory_no_other_file`,
    `a_golden_that_differs_from_its_scene_fails_with_the_first_difference`.
13. A value whose text is 82,958 bytes long, beginning with the display
    text of `(x+1)^600` expanded, shows its first 4,096 bytes followed by
    ` ... (82958 bytes)`; the round draws one frame without an error of
    the drawing pass, in at most 4,146 glyphs, and the accessibility value
    is the text shown. A rendering within a bound cuts on a character
    boundary and states the length, and the rendering of the display model
    is the rendering within its own bound. A value, its condition and its
    assumptions share the bound. Tests: `kosmo-math-controls`
    `tests/result_view.rs`:
    `a_long_result_is_cut_at_the_bound_of_the_view_and_states_its_length`;
    `kosmo-math-model` `display::tests::`
    `a_rendering_within_a_bound_shows_text_up_to_it_whole`,
    `a_rendering_within_a_bound_cuts_longer_text_and_states_its_length`,
    `a_rendering_within_a_bound_cuts_text_one_byte_longer_than_it`,
    `a_rendering_within_a_bound_cuts_on_a_character_boundary`,
    `the_rendering_is_the_rendering_within_the_bound_of_the_model`,
    `the_lines_of_an_item_share_their_bound`,
    `a_long_value_does_not_push_out_its_condition`.
14. The name of a parameter with U+0085 and U+202E shows as `\u{85}` and
    `\u{202e}`, and the text that the view lays out holds no character
    outside 0x20 to 0x7E. Tests: `kosmo-math-controls`
    `tests/result_view.rs`:
    `control_characters_are_escaped_and_the_leaf_holds_none`;
    `result::tests::characters_outside_printable_ascii_are_escaped`.
15. An empty slot draws nothing, and the view's node is a `Role::Status`
    without a value. Test: `kosmo-math-controls` `tests/result_view.rs`:
    `an_empty_slot_draws_nothing_and_its_node_has_no_value`.
16. Beside a stale error of the items 3..6 of `0*(1/0)`, the formula
    editing control draws what it draws without a result, and only the
    result view shows the error, in `ColorToken::TextSecondary`. Test:
    `kosmo-math-controls` `tests/result_view.rs`:
    `a_stale_error_is_shown_only_in_the_result_view`.
17. The result view is a `Role::Status` named by the name that the view
    gives it, such as `Result` or `Answer`, whose value is its text, the same
    whether it is drawn in two dimensions or as text. Tests:
    `kosmo-math-controls` `tests/result_view.rs`:
    `the_view_is_a_status_named_by_its_name_with_the_text_as_its_value`,
    `the_node_takes_the_name_that_the_view_gives_the_result_view`;
    `tests/accessibility.rs`:
    `a_result_is_a_status_with_the_same_lines_in_two_dimensions_and_as_text`.
18. The basic controls declare no `kosmo-math-` crate, and may reach the
    math model through the framework core; the math controls reach neither
    the job layer, nor the kalyx adapter, nor kalyx, through their own
    entries or through the normal and build dependencies of the crates
    that they reach, dev-dependencies of those not followed. Tests:
    `xtask/src/layout/tests.rs`:
    `the_basic_controls_may_reach_the_math_model_through_the_framework_core`,
    `rejects_the_job_layer_in_the_dependencies_of_the_math_controls`,
    `rejects_the_kalyx_adapter_in_the_dependencies_of_the_math_controls`,
    `rejects_the_job_layer_reached_by_the_math_controls_through_the_basic_controls`,
    `rejects_a_math_crate_in_the_dependencies_of_the_basic_controls`,
    `rejects_a_math_crate_declared_by_the_basic_controls_for_tests_or_a_target`,
    `rejects_a_math_crate_in_the_build_dependencies_of_the_basic_controls`,
    `the_math_controls_reach_through_optional_and_build_dependencies_but_not_dev_ones`.
19. `Grid`, `Flex`, `FixedBox`, `Button`, `Separator`, `GroupBox`,
    `ProgressIndicator`, `Menu`, `Submenu`, `MenuRow`, and `Dialog` match
    their layout tree and pixel goldens, `MenuRow` in the scenes of the
    menus, expose their expected AccessKit roles, names,
    disabled/checked/has-popup/modal states, orientation, and numeric
    progress bounds, clamp out-of-range progress inputs, and render all six
    button visual states distinctly across contrast modes. Tests:
    `kosmo-controls` `tests/golden.rs` (`the_layout_tree_of_a_*_matches_its_golden`,
    `the_drawing_of_a_*_matches_its_golden`), `tests/accessibility.rs`
    (`a_grid_is_a_grid_named_by_its_name`,
    `a_flex_is_a_generic_container_without_a_name`,
    `a_fixed_box_is_a_generic_container_without_a_name`,
    `a_button_exposes_role_button_name_and_disabled_state`,
    `a_separator_is_an_unnamed_splitter`,
    `a_group_box_is_a_group_named_by_its_title`,
    `a_progress_indicator_exposes_role_name_and_determinate_or_indeterminate_value`),
    `tests/menus_dialogs.rs`,
    `tests/values.rs`
    (`flex_and_fixed_box_bound_vertical_scroll_views_for_independent_scrolling`,
    `new_controls_consume_contrast_and_font_tier_tokens_without_paint_errors`,
    `button_states_and_focused_default_produce_distinct_frames`,
    `progress_indicator_clamps_boundary_values_without_errors`).
20. All 16 responsive (`4 FontTier × 4 container`) layout cells lay out
    without root or horizontal overflow at `640 × 360`, `1024 × 600` and
    `960 × 480` across both contrast modes with bounded positive scroll
    offsets inside `Flex` and `FixedBox`, and all [externalized
    messages](localization.md), pseudo-localized, lay out without horizontal
    overflow at `640 × 360`. Tests:
    `kosmo-controls` `tests/matrix.rs`:
    `sixteen_cell_font_tier_and_container_matrix_is_overflow_free`,
    `pseudo_localized_strings_lay_out_without_overflow_at_minimum_viewport`.
21. Non-test sources under `framework/controls/src/` contain zero raw colour
    or fixed-point literals and zero direct `TOKENS` reads; synthetic
    violations (including renamed imports, type aliases, qualified paths and
    `#[cfg(any(test, ...))]`) fail the check while comments and `#[cfg(test)]`
    modules are excluded. In `framework/math-controls/src/` and
    `desktop/calc/src/`, a raw colour and a length written with integer
    literals alone fail the check, under an alias too, while conversions of
    other values and reads of `TOKENS` pass; each listed exception permits
    one use, and one without its use fails the check. Tests:
    `xtask/src/layout/tokens.rs`:
    `negative_synthetic_control_literals_and_global_tokens_fail_check`,
    `negative_import_renames_type_aliases_qualified_paths_and_any_cfg_are_caught`,
    `comments_doc_comments_and_cfg_test_modules_are_excluded`,
    `the_default_colour_is_refused_like_the_other_constructors`,
    `conversions_token_reads_and_test_code_are_no_literals`,
    `colours_and_lengths_written_as_literals_are_found_under_the_names_of_their_types`,
    `an_exception_permits_one_use_and_no_second`,
    `an_exception_permits_no_use_in_another_file`,
    `an_exception_without_its_use_is_reported`,
    `an_exception_for_a_file_that_the_tree_lacks_is_no_problem`,
    `this_repository_has_the_file_of_each_listed_conversion`;
    `xtask/src/layout/tests.rs`:
    `rejects_a_literal_colour_in_the_basic_controls`,
    `rejects_a_literal_colour_in_the_math_controls`,
    `rejects_a_literal_length_in_the_calculator`.
22. `Menu`, `Submenu`, `MenuRow`, and `Dialog` (`Dialog::application` vs
    `Dialog::system` with `SystemDialogCap` gating, modal focus trapping,
    visual and AccessKit `Role::Dialog` vs `Role::AlertDialog` differentiation)
    and `ScrollView` keyboard scroll commands (`SCROLL_UP`/`SCROLL_DOWN`/
    `SCROLL_PAGE_UP`/`SCROLL_PAGE_DOWN` with non-accumulating clamped offsets
    and viewport-derived page steps, and the numbered steps of an application,
    each taken once) pass deterministically. Tests:
    `kosmo-controls` `tests/menus_dialogs.rs` and `tests/round.rs`.
23. `TextInput`, `TextEdit`, `TextInputMetrics`, `CommandPalette`,
    `PaletteList`, and `PaletteOption` paint strictly through design tokens
    (zero raw color/size literals, zero direct `TOKENS` reads), emit
    `kosmo-controls::text_input` and `kosmo-controls::command_palette` call
    probes when `call-probes` is enabled, expose AccessKit `Role::TextInput`
    paired with a deterministic synthetic child `Role::TextRun` (`NodeId` bit
    63, grapheme cluster byte lengths and `text_selection`), `Role::Dialog`
    (modal), `Role::ListBox`, and `Role::ListBoxOption` (`selected`,
    `disabled`, `toggled`, `keyboard_shortcut`), blink the caret at
    `CARET_BLINK_PERIOD_NS = 500 ms` through `TimerTable` + `FrameClock` with
    zero frames after `FocusOut`, and match the layout tree and pixel goldens
    of the scenes of the command palette and the text input. Tests:
    `kosmo-controls` `tests/golden.rs`, `framework/controls/tests/text_input.rs`,
    `framework/controls/tests/command_palette.rs`, and
    `framework/ui/tests/frame_clock.rs`.
24. A `MenuRow` and a `PaletteOption` show the reason of a disabled command,
    and only of a disabled one, on a line under the title at each font tier and
    in both contrast modes; the border of the highlighted row and hit testing
    take the line in; a reason wider than the row wraps without losing text;
    without a reason to show, the row keeps its one line; and the reason is the
    description of the row's accessibility node, whose name stays the label.
    Tests: `kosmo-controls` `tests/values.rs`:
    `a_row_has_the_label_of_its_reason_only_while_it_is_disabled`,
    `a_reason_is_a_line_of_small_secondary_text_under_the_name_of_its_command`,
    `the_highlight_and_the_hits_of_a_row_take_in_the_line_of_its_reason`,
    `a_command_without_a_reason_to_show_keeps_a_row_of_one_line`,
    `a_reason_wider_than_its_row_wraps_and_loses_no_text`;
    `tests/accessibility.rs`:
    `the_reason_of_a_disabled_command_describes_its_row_and_leaves_its_name`.

25. The read-only formula control sets each of the 48 formulas that the tests of
    the layout engine set, at each of the four font sizes, without a missing
    glyph. A formula with room around it has the same pixels wherever its box
    lies between whole pixels. Ink beyond the ends of a formula is in its box,
    and all that the formula draws goes with it. A bar that is assembled from
    parts has no seam, and the rule of a root meets its hook. Twelve formulas
    match their goldens, and each golden scene has room for its formula. Parts of
    a formula beyond a bound, or longer in one line than the layout engine can
    break, are left out, and one that has nothing to leave out is one line of
    text. Each constant of the math font is the one that the layout engine asks
    for. The node is a `Role::Math` named by
    the formula written in one line. Tests: `kosmo-math-controls`
    `metrics::tests::each_constant_is_the_one_of_its_name`;
    `tests/drawing.rs`:
    `every_formula_is_set_at_every_font_size_with_a_glyph_for_each_character`,
    `a_formula_has_the_same_pixels_wherever_its_box_lies_between_whole_pixels`,
    `ink_beyond_the_ends_of_a_formula_is_in_its_box_and_moves_all_of_it`,
    `a_bar_of_parts_has_no_seam`,
    `the_rule_of_a_root_meets_its_hook`,
    `a_formula_beyond_a_bound_without_something_long_is_one_line_of_text`,
    `a_formula_that_is_too_long_to_be_broken_is_shown_in_part`,
    `a_formula_with_more_commands_than_the_bound_is_shown_in_part`;
    `tests/golden.rs`:
    `a_fraction_matches_its_golden`,
    `a_fraction_of_sums_in_high_contrast_matches_its_golden`,
    `powers_of_powers_in_three_sizes_match_their_golden`,
    `a_square_root_matches_its_golden`,
    `a_root_with_a_degree_in_high_contrast_matches_its_golden`,
    `roots_in_roots_match_their_golden`,
    `an_absolute_value_of_a_fraction_matches_its_golden`,
    `a_piecewise_value_matches_its_golden`,
    `three_conditions_in_high_contrast_match_their_golden`,
    `signs_that_are_assembled_from_parts_match_their_golden`,
    `the_holes_of_a_formula_match_their_golden`,
    `an_error_in_a_formula_in_high_contrast_matches_its_golden`,
    `every_formula_of_a_scene_is_on_its_surface_as_a_whole`;
    `tests/accessibility.rs`:
    `a_read_only_formula_is_named_by_the_formula_written_in_one_line`.

26. The formula of a value stands behind its head, below it when one pixel of
    the room beside it is missing or the head has two lines, and is one step
    smaller when a part that cannot be broken is one pixel wider than the view;
    all of its ink is in the view, or in the scroll view around it. A part of a
    result that is not set is text, and the other parts stay formulas. A result
    whose condition alone has 4,096 nodes, draws 4,096 commands or draws 16,384
    items is set in two dimensions, and one more of each is text; the nodes of a
    value and of its condition count together. A value that comes after another
    is drawn as it is alone. A scroll view that is as large as such a value takes
    nothing off it, at its upper edge and, where it starts on a whole pixel, at
    its right one. Tests: `kosmo-math-controls`
    `result::tests::a_width_goes_up_to_a_whole_pixel_within_the_room`;
    `tests/result_view.rs`:
    `a_scroll_view_between_whole_pixels_cuts_nothing_off_a_formula`,
    `a_scroll_view_as_wide_as_the_result_dims_nothing_at_its_right_edge`,
    `a_formula_stands_behind_its_head_or_below_it_or_is_smaller`,
    `one_pixel_decides_where_a_formula_stands_and_whether_it_is_broken`,
    `a_formula_stands_below_a_head_of_two_lines`,
    `a_part_that_is_not_set_is_text_and_the_other_stays_a_formula`,
    `a_result_whose_condition_leaves_no_room_for_its_value_is_text`,
    `a_result_that_draws_more_commands_than_the_bound_is_text`,
    `a_result_that_draws_more_items_than_the_bound_is_text`,
    `a_value_after_another_is_drawn_as_it_is_alone`.
27. The formula editing control draws the selection, the formula
    and the cursor in this order and in their colour tokens. The cursor is as
    high as the characters where it stands. The first characters of a line
    change neither the height nor the baseline of the control at any font size.
    In a box that is smaller than the formula the whole cursor is in the box at
    every position. 2,048 empty fractions and 3,412 plus signs are set in two
    dimensions, and one more of each is a line of text, as is a chain of 256
    superscripts. Roots and absolute values as deep as a line holds them are set
    in two dimensions too, and piecewise values up to 53 in one another. No
    formula draws more commands than it has nodes and 64 more. A line of text
    keeps its cursor, its selection and the marks of its holes, also where the
    characters that are laid out change, and the marks are on the baseline, each
    in its cell. Moving the cursor in a formula of up
    to 4,096 characters leaves what is laid out as it is. The drawings of the
    eight `formula-edit-<case>` scenes match their goldens. Tests:
    `kosmo-math-controls`
    `formula::leaf::tests::the_window_holds_the_cursor_and_moves_only_with_every_half_of_it`,
    `formula::leaf::tests::moving_the_cursor_and_selecting_leave_the_content_as_it_is`;
    `tests/two_dimensional_input.rs`:
    `the_selection_is_behind_the_formula_and_the_cursor_in_front_of_it`,
    `the_cursor_is_as_high_as_the_characters_where_it_stands`,
    `the_first_characters_of_a_line_move_nothing`,
    `the_holes_are_those_of_the_start_symbol`,
    `the_marks_of_a_line_of_text_are_on_the_baseline_and_in_their_cells`,
    `the_cursor_is_on_the_surface_at_every_position_of_a_long_formula`,
    `a_formula_beyond_a_bound_is_one_line_of_text`,
    `templates_in_one_another_are_drawn_up_to_the_bounds`,
    `a_formula_has_no_more_commands_than_nodes_and_some_for_its_glyphs`,
    `a_formula_as_a_line_of_text_keeps_its_cursor_its_selection_and_its_holes`;
    `tests/golden.rs`:
    `an_empty_fraction_with_the_cursor_in_its_numerator_matches_its_golden`,
    `the_cursor_in_a_numerator_matches_its_golden`,
    `the_cursor_in_a_denominator_that_misses_an_operator_matches_its_golden`,
    `the_cursor_in_an_exponent_matches_its_golden`,
    `a_selection_that_left_a_fraction_matches_its_golden`,
    `a_selected_formula_in_high_contrast_matches_its_golden`,
    `the_cursor_in_the_third_fraction_in_a_fraction_matches_its_golden`,
    `a_formula_that_is_larger_than_its_surface_matches_its_golden`.
28. `Up` and `Down` go from a numerator to its denominator and
    back, out of an exponent, into a fraction beside the cursor and from one
    fraction to the next. Over a short slot they keep aiming at the place where
    they started, until another key or an edit from elsewhere. Without a line on
    that side, and in a line of text, they reach the application. One that is
    pressed in the round of the character before it waits for the layout and
    does not reach the application. The keys for the holes go by the start
    symbol. `1/2+1/3` stays in the denominator behind the 2, and leaves it with
    `Right`. Tests: `kosmo-math-controls` `tests/two_dimensional_input.rs`:
    `up_and_down_go_to_what_is_above_and_below`,
    `another_key_ends_the_place_that_the_cursor_aims_at`,
    `a_key_with_no_line_above_or_below_goes_on_to_the_application`,
    `a_key_waits_for_the_layout_of_what_was_typed_before_it`,
    `the_keys_for_the_holes_go_by_what_the_line_is_read_as`,
    `only_a_key_that_moves_the_cursor_leaves_the_denominator`.
29. A long result fits, is broken into lines, is one step smaller, or is scrolled
    to the side, in this order as the view gets narrower, and its text is always
    broken at the width of the view. A sum of 65,000 characters is shown in part
    at once, within 4,096 nodes. Each place says how much is missing, and when no
    more fits; the places open and close step by step, one after the other, and
    a step that is too much to draw changes nothing but the note. The selected
    place comes into view once for each step. The accessibility value is the
    same whatever is open. Tests: `kosmo-math-controls` `tests/long_results.rs`:
    `a_result_is_broken_then_smaller_and_then_scrolled_to_the_side`,
    `the_text_of_a_result_is_broken_at_the_width_of_the_window`,
    `a_sum_at_the_bound_of_a_display_text_is_shown_in_part_at_once`,
    `a_place_that_is_too_much_to_draw_stays_closed_and_says_so`,
    `a_place_can_be_opened_after_another_one_that_is_too_much_to_draw`,
    `a_step_with_no_room_for_its_note_either_changes_nothing`,
    `a_step_with_which_a_value_is_too_long_to_be_broken_is_not_shown`,
    `the_notes_are_in_the_language_of_the_interface`,
    `the_ground_of_a_place_in_a_formula_beside_its_head_is_behind_the_place`,
    `the_selected_place_comes_into_view_once`,
    `steps_open_places_one_after_the_other_and_close_them_again`,
    `a_place_stays_selected_when_a_step_shows_new_ones_in_front_of_it`. What the
    controls of formulas keep of a layout is counted:
    `a_digit_more_is_counted_in_the_layouts_of_each_control_of_a_formula`.
30. An error that the application gives to the formula editing control is drawn
    in the colour of errors with one line below its part, and no glyph, no line
    and no cursor of the formula moves. At each of the four font sizes, and with
    each of the letters `g`, `j`, `p`, `q` and `y` in the numerator of a small
    fraction in a cell of a piecewise value, the line below the letter and the
    fraction line each have a row of pixels of which they cover more than half
    and the other one less than half. Behind a selection the line stays and the
    colour does not. In a line of text the characters of the part are marked,
    without a hole in front of them, and a formula that only the mark takes
    beyond a bound is drawn without it. The drawings of the four
    `formula-error-<case>` scenes match their goldens. Tests:
    `kosmo-math-controls` `tests/two_dimensional_input.rs`:
    `an_error_is_drawn_in_its_colour_with_a_line_below_it_and_moves_nothing`,
    `an_error_under_a_selection_keeps_its_line_and_not_its_colour`,
    `a_line_below_a_small_numerator_is_told_from_the_fraction_line`,
    `a_formula_as_a_line_of_text_shows_an_error_in_the_characters_of_its_part`,
    `a_formula_that_only_the_mark_takes_beyond_a_bound_is_drawn_without_it`;
    `formula::leaf::tests::a_hole_before_an_error_is_not_marked_with_it`;
    `tests/golden.rs`:
    `an_error_in_a_denominator_matches_its_golden`,
    `an_error_under_a_root_in_high_contrast_matches_its_golden`,
    `an_error_in_a_small_numerator_matches_its_golden`,
    `a_comma_that_is_one_too_many_matches_its_golden`.
31. A formula that is one of many draws no more commands and items than it may, at
    every font size, however long, deep or full of fractions and brackets it is. It
    leaves out what a result leaves out, more when that is too much, and becomes a
    line of text that is broken at the width of the view when too little can be
    left out; its name is whole. Of the steps that show less it takes the first one
    that fits, and its notes are in its language. A view knows whether it shows its
    formula in part. Tests: `kosmo-math-controls` `tests/drawing.rs`:
    `a_formula_that_is_one_of_many_leaves_out_as_much_as_a_result_and_more_beyond_its_bounds`,
    `a_formula_that_is_one_of_many_shows_as_much_as_fits_in_one_of_the_steps`,
    `a_formula_that_is_one_of_many_has_its_notes_in_its_language`,
    `a_view_knows_whether_it_shows_its_formula_in_part`,
    `a_formula_that_is_one_of_many_is_broken_text_when_too_little_can_be_left_out`,
    `no_formula_that_is_one_of_many_draws_more_than_it_may`.

32. From the panel of templates each of the six goes into an empty line and around
    a selection, with the cursor in the first slot without content, and from the
    panel of functions a call with its brackets, or the template of the function.
    Cancel leaves the line and its selection as they were. An entry that would
    nest the formula too deep, make it too long or hold a bracket without its
    partner is disabled and says so, and so is every one without a formula;
    Execute does nothing there. Of the operations each says whether it can be
    chosen, runs only in the terminal or not at all. A query finds names before
    explanations, in both languages. After each key exactly one entry is selected
    while any matches; the arrow keys go round, pages stop at the ends, and an
    entry that is higher than the list is scrolled through by lines, also with keys
    that come together. Another query, a page and going round to the first entry
    show the start of the entry, and going round to the last one its end. The nodes
    have their roles, names, descriptions, number and places. In each language and
    at each of the four font sizes no text is cut off across, and a frame with every
    entry in view is within the bounds of a display list. An event script writes the
    same record twice. Tests: `kosmo-math-controls` `tests/panels.rs`:
    `each_template_is_inserted_with_the_cursor_in_the_first_empty_slot`,
    `a_function_is_inserted_with_its_brackets`,
    `escape_closes_a_panel_and_leaves_the_line_as_it_was`,
    `what_does_not_go_in_says_why_and_cannot_be_chosen`,
    `an_operation_says_where_it_runs`,
    `a_query_finds_names_first_and_then_words_of_the_explanations`,
    `a_panel_is_a_dialog_with_a_query_and_a_list_of_options`,
    `the_keys_select_one_entry`,
    `an_arrow_key_moves_a_list_no_further_than_it_has_to`,
    `a_filtered_list_counts_the_entries_that_match`,
    `the_arrow_keys_scroll_through_an_entry_that_is_higher_than_the_list`,
    `a_key_shows_the_start_of_an_entry_that_is_higher_than_the_list`,
    `keys_that_come_together_go_through_an_entry_too`,
    `a_panel_does_not_take_the_place_of_another_entry`,
    `no_text_is_cut_off_across`, `a_script_inserts_from_the_panels`,
    `the_entries_stand_for_the_rows_of_the_tables`;
    `catalog::tests::a_signature_says_what_can_be_left_out_and_what_can_come_again`;
    `kosmo-controls` `tests/values.rs`:
    `the_details_of_an_option_are_small_lines_in_the_colour_of_its_ground`.

33. In each of the 48 formulas that the tests of the layout engine set, the steps go
    from the outermost part into each part and back, and come once to each that is
    drawn. The four that are passed over are two products without a sign and two
    typed spaces, and the only nodes that share a source, and are one part, are the
    two holes of the formula with an open bracket. The ground of each part is the
    boxes that the engine gives for its source. A part on three lines has three
    rectangles, and one on 40 lines 32, none of them behind what stands beside the
    part in its first and its last line; a cell of a piecewise value, a mark with
    its note, a condition and a text have their own. After each step the part is in
    view with all of its lines, down and to the side, and a reader who scrolls away
    stays there, also when a place opens that is not selected. A second key in one
    round goes on from where the first one leads. What is selected stays when the
    result becomes stale or has another size or other colours, when a place is
    opened or closed, and gives way to the smallest part around it when it is not
    shown, and that one stays when the smaller one is shown again. The mark of a
    place that the view cannot open is selected, and nothing opens there. Tests:
    `kosmo-math-controls` `tests/result_selection.rs`:
    `a_part_on_several_lines_has_a_ground_on_each_of_them`,
    `a_part_on_very_many_lines_has_one_ground_behind_those_in_the_middle`,
    `the_ground_of_very_many_lines_is_not_behind_what_stands_beside_the_part`,
    `a_mark_is_a_part_that_opens_where_it_is_selected`,
    `a_mark_in_a_value_that_is_drawn_as_text_has_its_ground_behind_the_value`,
    `a_part_of_a_condition_is_no_mark_and_stays_while_the_value_opens`,
    `each_cell_of_a_piecewise_value_has_a_ground_of_its_own`,
    `a_value_that_is_text_is_one_part_without_its_head`,
    `the_value_its_condition_and_its_assumptions_are_beside_each_other`,
    `the_selected_part_comes_into_view_once_after_each_step`,
    `all_lines_of_the_selected_part_come_into_view`,
    `a_place_that_opens_scrolls_back_to_its_mark_and_to_no_other_part`,
    `a_key_behind_another_one_goes_on_from_where_that_one_leads`,
    `the_selected_part_stays_when_only_the_look_of_the_result_changes`,
    `another_result_starts_with_nothing_selected_or_with_its_whole_value`;
    `reading::tests::`
    `the_steps_reach_each_part_that_is_drawn_of_the_48_formulas_once`,
    `a_number_that_is_written_another_way_is_selected_as_a_whole`,
    `a_mark_that_the_view_cannot_open_opens_no_other_one`,
    `a_mark_of_many_levels_opens_to_a_part_and_closes_to_the_mark`,
    `a_range_that_is_no_part_selects_the_smallest_part_around_it`,
    `a_selection_in_another_result_is_another_turn`,
    `more_lines_than_there_are_rectangles_have_one_behind_those_in_the_middle`.
34. A value, a state, an error, a stale result and a result that is waited for have
    each their text and their colour, in a `Role::Status` with the same name whose
    value is that text. Nothing can be selected while a result is waited for. An exact
    result is above an approximate one, also while it is waited for. Tests:
    `kosmo-math-controls` `tests/result_selection.rs`:
    `each_of_the_five_looks_of_a_result_has_its_text_and_its_colour`,
    `nothing_can_be_selected_while_a_result_is_waited_for`,
    `the_exact_result_is_above_the_approximate_one`.
35. A value that is a number is drawn and written in the notation of the
    `ResultReading`, also when it is stale, with ≈ in the formula and the word in the
    text exactly when it is rounded. A result whose text is cut off says how long the
    number is in that notation. The mark in a rounded number, positive or negative,
    alone or with a condition, is selected by the step to the marks and by the step
    from the part beside it, and opens and closes there. Another notation closes the
    places and selects the whole number when the formula is another one, and changes
    nothing when it is the same. The line of the settings says what is chosen, in both
    languages. At each of the four font sizes one pixel less than a setting takes
    leaves out all of it. Tests: `kosmo-math-controls` `tests/display_settings.rs`:
    `a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded`,
    `the_word_is_in_the_language_of_the_result_and_not_escaped`,
    `a_result_that_is_out_of_date_is_written_in_the_same_way`,
    `a_rounded_number_that_is_too_long_for_the_text_says_how_long_it_is`,
    `the_mark_in_a_rounded_number_is_selected_and_opened_both_ways`,
    `the_mark_is_selected_with_the_number_while_digits_are_left_out`,
    `another_notation_closes_the_places_and_keeps_what_is_selected_in_sight`,
    `the_format_is_kept_when_there_is_no_number_to_write`,
    `settings_that_do_not_fit_on_the_line_are_missing_as_a_whole_from_the_last`,
    `the_line_says_what_is_chosen`, `the_text_of_the_line_is_as_high_as_a_line`;
    `reading::tests::`
    `another_notation_is_another_turn_only_for_another_part_or_a_mark`,
    `another_notation_of_a_number_that_is_shown_as_text_selects_the_whole_of_it`.

The examples of the documentation of both crates, and of `ResultView`,
`MathView`, `ResultReading`, `DisplaySettings`, `SettingsLine`, `item_in`,
`say_rounded`, `Formula`, `InsertPanel`, `Edit` and `DisplayItem::render_within`, are
tests too, which `cargo test` runs.

## Running the tests

From the repository root, the first two commands run every test of the
basic controls and of the math controls, the third the tests of the
display model, and the last lays out and draws the goldens of every crate
with goldens again and compares their digests with `MANIFEST`:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-controls
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-controls
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-model display
cargo xtask golden --verify
```

`cargo xtask check` runs all of them, and the tests of the layout step.
