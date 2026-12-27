# Framework runtime

The library `kosmo-ui` in the `framework/` workspace is the core of kosmo's
framework. It holds an application's control tree and applies each new view
tree to it, runs the event loop one round at a time with the time that its
caller passes in, holds the current result of a region in a versioned result
slot, keeps one-shot timers, checks the focus stamps of key events,
dispatches commands from the focused control to its ancestors and the
application, resolves keys with binding tables and the minimal key map,
lays out the control tree of each surface in each round, laying out again
only what changed, as [layout](layout.md) describes with the rows, columns,
scroll containers and design tokens, finds the control at a point of a
layout result, builds the display list of a damage region from a layout
result with its drawing pass, builds the AccessKit accessibility tree of
each surface with its accessibility pass, as
[accessibility](accessibility.md) describes, and drives rounds through the
platform interface with its shell, which pushes the tree updates and
presents frames.

The round function covers the event, update, view, layout, drawing and
accessibility passes; the drawing pass draws from the layout that the
layout pass keeps for each surface, and is also a function of its own for
layout results built in code. The [shell](#the-shell) waits for platform
events, reads the clock, takes job reports, runs both steps of a round
with its own font set for the layout and drawing passes, and pushes the
accessibility updates and presents the frames of rounds through the
platform interface `kosmo-platform`; the headless backend
`kosmo-backend-headless` is one platform it runs on. `kosmo-ui` depends on
`kosmo-types` for
geometry, logical time, focus generations, epochs, key events and damage
regions, on the versions of
`kosmo-math-model`, on `kosmo-platform` for the platform interface, on
`kosmo-text` for the font set that lays text out, and on
`kosmo-render` for display lists and rasterization, and with the feature
`call-probes` only, on `kosmo-testkit` for its call probes; it depends on
neither the job layer nor kalyx. The design rules that it follows are in the
[application model and passes](../../architecture.md#application-model-and-passes),
[control tree](../../architecture.md#control-tree),
[effects and the result slot](../../architecture.md#effects-and-the-result-slot),
[event loop and clock](../../architecture.md#event-loop-and-clock),
[dispatch and hit testing](../../architecture.md#dispatch-and-hit-testing),
[layout pass](../../architecture.md#layout-pass),
[focus](../../architecture.md#focus),
[commands and key bindings](../../architecture.md#commands-and-key-bindings)
and [accessibility](../../architecture.md#accessibility) sections of the
architecture.

## Using it

An application is a model that implements `App`, with controls that
implement `Control` and an execution port type that implements `JobPort`. A
`Runtime` runs rounds: `Runtime::round` takes an `Input` and runs the event
and update passes, and `Round::finish` runs the view pass. Between the two,
the driver hands the round's effects to the execution port, here with
`execute`, and passes the receipts to the next round. This is the example of
the crate documentation, which `cargo test` runs: a one-line application
that submits a job when Execute is pressed.

```rust
use kosmo_types::{Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
use kosmo_ui::{
    App, Command, Context, Control, DrawContext, EVALUATE_SELECTION, Event, Input, JobPort,
    Key, Kind, Message, Out, Receipt, Runtime, Stamp, SurfaceId, View, execute,
};

// A port that accepts every submission and numbers it.
#[derive(Default)]
struct Port { next: u64 }
impl JobPort for Port {
    type Request = &'static str;
    type Submission = u64;
    type Rejection = ();
    type CancelAnswer = ();
    type Report = (u64, &'static str);
    fn submit(&mut self, _: &'static str) -> Result<u64, ()> { self.next += 1; Ok(self.next) }
    fn cancel(&mut self, _: &u64) {}
    fn take_reports(&mut self, _: &mut Vec<(u64, &'static str)>) -> usize { 0 }
}

#[derive(Clone, PartialEq, Debug)]
struct Line;
impl Control<Calc> for Line {
    type State = ();
    fn kind(&self) -> Kind { Kind::new("line") }
    fn draw(&self, _: &mut DrawContext<'_, ()>) {}
}

// The application submits a job on Execute and keeps the identity it gets.
#[derive(Default)]
struct Calc { submitted: Option<u64> }
impl App for Calc {
    type Message = ();
    type Control = Line;
    type Port = Port;
    fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
        match message {
            Message::Own(()) => out.submit("2*x"),
            Message::Accepted(id) => self.submitted = Some(id),
            _ => {}
        }
    }
    fn view(&self) -> View<Line> { View::new(Key::new(0), Line).focused() }
    fn command(&self, command: &Command) -> Option<()> {
        (command.id == EVALUATE_SELECTION).then_some(())
    }
}

fn main() {
    let surface = SurfaceId::new(1);
    let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
    let execute_key = KeyEvent {
        usage: HidUsage::new(0x07, 0x28),
        meaning: KeyMeaning::Named(kosmo_types::NamedKey::EXECUTE),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(5),
        synthetic: false,
    };
    let (mut runtime, mut app, mut port) = (Runtime::new(), Calc::default(), Port::default());

    // Round 1: focus comes in and Execute is pressed; the effect goes to the port.
    let mut input = Input::new(MonoTime::from_nanos(5));
    input.events.push(Event::FocusIn { surface, stamp });
    input.events.push(Event::Key { surface, stamp, event: execute_key });
    let mut round = runtime.round(&mut app, input);
    let receipts: Vec<Receipt<Port>> = execute(&mut port, round.take_effects());
    let first = round.finish(&app);
    assert!(first.record.text().contains("handled kosmo.EvaluateSelection by app"));

    // Round 2: the receipt comes back as the first message of the round.
    let mut input = Input::new(MonoTime::from_nanos(6));
    input.receipts = receipts;
    let second = runtime.round(&mut app, input).finish(&app);
    assert_eq!(app.submitted, Some(1));
    assert_eq!(second.record.lines()[1], "receipt accepted 1");
}
```

Run the library's tests from the repository root with the first command;
the second runs the tests of the shell on the headless backend, which need
its test hooks:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-headless --features test-hooks --test shell
```

## Applications and controls

- `App::update` handles one `Message` at a time and is the only place that
  changes the model. It writes effects and timer requests into its `Out` and
  reads the round's injected clock time with `Out::time()`:
  `submit(request)`, `cancel(submission)` and `timer(deadline, label)`.
- `App::view` reads the model and returns the main `View` tree. A node has a
  key, unique among its siblings, and the control that the view gives; one node
  may be marked `focused()`, the focused control, and one `region()`, the
  region's root. Without a region mark the root is the region's root.
- `App::surface_view(&self, surface)` is optional (default `None`); returning
  `Some(View)` builds and maintains a dedicated control tree for an auxiliary
  surface (`Popup`, `Dialog`, or `Overlay`) alongside the main tree in
  `Runtime` (queried via `Runtime::surface_tree`, marked dirty via
  `Runtime::mark_view_dirty`, and dropped on surface closure or via
  `Shell::forget_surface`). Surfaces that never return `Some(View)` share the
  main control tree; once a surface has received a dedicated auxiliary view,
  returning `None` (or a rejected view) retires its tree and skips layout,
  drawing, accessibility updates, and key dispatch on that surface until it is
  closed or forgotten, preventing a one-frame fallback to the main tree.
- `App::bindings` is the application's binding table, and `App::command`
  handles a command that no control handled, by returning a message.
- A `Control` has a `Kind`, a constant name, and a presentation state of its
  own type, which starts at its default. Its event handlers, `handle` for
  commands, `focus` for focus changes of the region's root and `timer` for
  its due timers, get a `Context`: the control's `WidgetId`, its
  presentation state, the round's injected clock time via `Context::time()`,
  and messages, effects and timer requests to output.
  A handler reads its presentation state with `Context::state` and
  changes it through `Context::state_mut`; only taking it through
  `state_mut` counts as a change for the drawing pass of
  [rounds](#rounds). `Context::measured` gives a handler the content of the
  control's [measured leaf](layout.md#measured-leaves) with the boxes of the
  last layout, and `Context::defer` puts a key off to the next round, as
  [keys that wait](#keys-that-wait) describes.
  None of them reaches the model, the execution port or the platform.
  `Control::layout` gives the control's layout node from its value and
  presentation state, and `Control::scrolled` tells a scroll container the
  offset that the layout pass gave it, and `Control::listed` a [scroll
  list](layout.md#scroll-lists) its place. `Control::accessibility` changes the
  control's accessibility node, which the accessibility pass fills with a
  default from the layout node, as [the entry and the default
  mapping](accessibility.md#the-entry-and-the-default-mapping) describe.
- Messages of the framework are `Message::Own` for the application's own
  messages, `Accepted` and `Rejected` for receipts, `Report` for job reports
  and `Timer` for the application's due timers.

## The control tree

The `Tree` holds the controls in a slot table. A `WidgetId` is a slot and its
generation, which `to_bits` writes as one `u64`. Removing a control increases
its slot's generation and puts the slot on a free list, which is used last
in, first out, so the same sequence of views gives the same identities. A
slot whose generation would pass `u32::MAX` is retired. Traversals go in
preorder, following the children lists, never in slot order, and the tree
uses no hash containers.

When the view pass applies a view tree, a control under the same parent with
the same key and kind keeps its identity and presentation state and takes
the control that the view gives; every other node becomes a new control, and
the controls that the view no longer has are removed with their subtrees.

| Bound | Value | Beyond it |
| --- | --- | --- |
| `MAX_WIDGETS` | 4,096 controls | `RebuildError::TooManyControls` |
| `MAX_DEPTH` | 64 controls on the longest path from the root down, both ends included | `RebuildError::TooDeep` |

The view tree is checked before anything changes, and a rejected view leaves
the control tree as it was, so a round never panics on a view. Two siblings
with one key give `RebuildError::DuplicateKey`, a second focused or region
mark `SecondFocus` or `SecondRegion`, and a focused control that is neither
the marked region's root nor below it `FocusOutsideRegion`.

The tests check eight properties of the tree:

1. Parents and children agree: the children of each control's parent hold it
   exactly once, and the parent of each child is the control.
2. No cycle: from any control, following parents reaches the root within
   `MAX_DEPTH` controls.
3. Each control is in the tree exactly once: a preorder traversal from the
   root visits each control once, as many as the tree holds.
4. Traversal follows the children lists, in the order of the view tree,
   from a root with the view's root key, and the focused control and the
   region's root are the nodes that the view marks.
5. An identity of a removed control finds no control, and its slot's
   generation has increased or the slot is retired.
6. Rebuilding round by round gives the same tree as building it once from
   the last view: the same keys, kinds, controls and order of children, and
   the same focused control and region's root.
7. The same sequence of views gives the same identities.
8. The tree holds at most `MAX_WIDGETS` controls and is at most `MAX_DEPTH`
   deep.

## Rounds

The `Runtime` holds the control tree, the focus of each surface, the timer
table and the counts of what it dropped. It never reads a clock, never waits
and never calls a port, and it creates no threads. A round has two steps.

`Runtime::round(app, input)` runs the event pass and the update pass. Its
`Input` holds the round's `time`, a `MonoTime` that every judgement of the
round uses; the `receipts` of the previous round's effects; the platform
`events` in the order they were delivered; the job `reports`; and
`unfinished_jobs`, the number of jobs for which another report is to come, as
the execution port last returned it. The event pass queues messages in this
order:

1. the receipts: an acceptance or a rejection becomes a message, and the
   answer to a cancellation goes only into the record;
2. the messages that key events give through [dispatch](#dispatch), the keys
   that the round before put off first, in their order, and then those of
   `events`;
3. the messages of focus changes, which the region's root receives;
4. the job reports;
5. the due timers.

Platform events are taken in their order, so a focus change applies to the
key events after it. A focus change before the first view tree has been
applied reaches no control, because there is no region's root yet; its
record line ends with `no-region`. The keys that the round before put off
are taken before all platform events of the round, and once a control puts a
key off, the later keys of the round wait with it while the other events are
taken, as [keys that wait](#keys-that-wait) describes. The update pass then
calls `update` once for each message. The returned `Round` holds the effects
of the event handlers and of `update` in the order they were produced;
`take_effects` hands them to the driver.

`Round::finish(app)` runs the view pass: in a round that handled a message,
and in every round until a view tree has been applied, it calls `view` once
and applies its tree; a round in which only presentation state changed skips
it. It returns an `Output` with the round's record, what the view pass did,
as `ViewPass::Rebuilt`, `Skipped` or `Rejected`, and the `next_deadline`:
the round's own time while a key waits for the next round; otherwise the
earlier of the earliest timer and, while `unfinished_jobs` is above 0, the
round's time plus `JOB_POLL_INTERVAL`, 16 ms; `None` when there is neither.
A driver has to honour the deadline, since nothing else tells it that a key
waits: a driver that waits for the next platform event instead leaves the
key undecided until that event arrives. A driver that holds receipts of the
round's effects runs the next round at once, without waiting for the
deadline. Its `accessibility` and `frames` are the tree updates and the
display lists with their damage regions of each surface, which the
[shell](#the-shell) hands to the platform; `accessibility` holds what the
accessibility pass of `Round::finish_with` built, and `frames` what its
drawing pass drew. Each tree update brings the tree of the surface's latest
update to the new one, so every update has to reach the platform, in order:
a driver that hands the updates to the platform itself calls
`Runtime::push_failed` for the surface of an update that the platform did
not take, and for the surface of each update after it, so that the next
update of each holds the whole tree. `Round::finish` runs neither the layout
pass nor the drawing and accessibility passes: it gives no frame and no tree
update, and the layouts and trees that the runtime keeps stay as they were,
also when its view pass rebuilt the tree.

`Round::finish_with(app, input)` runs the view pass of `Round::finish` and
then the layout, drawing and accessibility passes, before the deadline.
Its `LayoutInput` holds the font set that lays text out, `fonts`, the
number `fonts_id` that names that font set, the table of design tokens,
`tokens`, the surfaces to lay out, `sizes`, each with its size, and
`pending`, the regions that the drawing pass draws besides the update
region of each surface;
`LayoutInput::new(fonts, fonts_id, tokens)` builds it without surfaces, and
`surface(surface, size)` adds one. The layout pass lays out the one control
tree for each surface of `sizes`, in the order of
the surfaces, with the surface's size as the tight constraint of the root,
as the [layout pass](../../architecture.md#layout-pass) describes. The
runtime keeps each surface's layout, and `Runtime::layout(surface)` gives
its `LayoutTree`, whose `LayoutTree::result` is what [hit
testing](#hit-testing) and the [drawing pass](#the-drawing-pass) read. The
next layout pass lays out only dirty subtrees against it:

- a control is dirty when it is new, when the layout node that
  `Control::layout` gives from its value and presentation state differs
  from the round before other than in a scroll request, or when its
  children differ; the node of a [measured leaf](layout.md#measured-leaves)
  differs when the value of its content or its font size token does;
- a subtree without a dirty control whose root gets the constraint of the
  round before keeps its layout whole, the boxes of its measured leaves
  included;
- a box whose control is not dirty keeps its size and its children's
  positions while its children come out with the sizes and baselines of the
  round before, and is laid out again otherwise, so the work goes up from a
  dirty control only while sizes or baselines change; it stops at the latest
  at a box under a tight constraint, a layout boundary, whose size depends
  only on that constraint, unless its baseline changed;
- a scroll container's offset always follows its current request, so a
  change of the request alone moves only the container's content and lays
  nothing out;
- a scroll list that asks for another place lays out the children that come into
  view and keeps the others that it had laid out;
- another size of the surface, another table of tokens or another
  `fonts_id` lays the surface out whole.

How many controls the layout passes come to can be
[counted in tests](#the-count-of-layout-visits).

The result is that of the pure function `layout` byte for byte. After the pass,
each scroll container learns its offset through `Control::scrolled`: the request
of its node brought into the range of its content, along its axis, and when
several surfaces lay it out, the smallest of their offsets, which is within the
range of each. A control that keeps its request in its presentation state writes
the offset back there, so that requests beyond the range do not add up. The
default does nothing. Then each layout that the runtime keeps takes the offset
of each scroll container from the request that the container's node gives after
the write-back, brought into the range of its content, without laying anything
out and without counting it in the record. So a surface on which the offset was
larger than the one written back follows the written one at once, and each kept
layout is that of `layout` for the tree as the round leaves it, unless
`scrolled` changes a node in more than its request or to a request whose
absolute value exceeds `MAX_LAYOUT_INPUT`. In the same way each scroll list
learns its place through `Control::listed`, that on the first surface that has
the list, and the layouts of the other surfaces follow it. A surface that
`sizes` does not list loses its layout, and so does a surface whose layout
fails; the record names the error, `LayoutError::InputOutOfRange` for an input
beyond its range and `Overflow` for a sum of lengths, or a position that the
text layout gives, that does not fit.

After the layout pass, the drawing pass goes through the surfaces that have
a layout, in the order of the surfaces. When the picture of a surface may
have changed, it builds the display list of the whole surface, with the
tokens of the `LayoutInput`, and compares it with the list of the surface's
latest drawing, which the runtime keeps. `Output::frames` holds a
`(surface, display list, damage region)` for each surface with something to
show: the whole new list, and as the region, of a buffer of the surface's
size, the update region joined with the surface's region in
`LayoutInput::pending`. The shell fills that with the regions of frames that
it could not present, because the buffer was presented or the presentation
failed, and with the whole of a surface after a new size or a dropped frame.
The next round takes each frame as shown, so a driver without the shell that
does not show a frame hands its region in as pending later, or shows a later
frame whole.

The picture of a surface may have changed when:

- it has no latest drawing, or that has another size, other tokens or
  another font set;
- its layout tree differs from the one of its latest drawing, which a change
  of the layout or a changed scroll offset always gives, so what
  `Control::scrolled` writes back counts through the layout tree;
- a view rebuilt the tree since the drawing pass before, which may have
  changed the value of any control;
- a handler of a control, `handle`, `focus` or `timer`, took its
  presentation state through `Context::state_mut` since the drawing pass
  before;
- it has a pending region, or `LayoutInput::present` names it.

Otherwise nothing is built or compared. A handler that only reads its state
with `Context::state`, or declines a command without taking it, counts as no
change.

The update region is what
[`update_region`](rendering.md#the-update-region-of-two-display-lists) gives
for the two lists: the boxes of the commands that changed, at most 16
rectangles that share no pixel. It is empty when the lists are equal, so a
view that was rebuilt or a handler that took its state without a visible
effect gives no frame. It is the whole surface when there is no latest
drawing to compare with: on the surface's first frame, after another size,
other tokens or another font set, after a drawing pass that failed,
after a driver showed a picture of its own through `Shell::present`, and for
another drawing after the latest was [dropped for its
bytes](#what-is-kept-between-rounds).

A surface whose update and pending regions are both empty has no frame,
unless `LayoutInput::present` names it: then the region is the pixel at
(0, 0). The shell names there each surface with a tick of the frame clock to
present: a tick that draws ends in one presentation, and so does a tick of
the platform that the clock skips, since a server that paces frames gives a
tick for each presentation and would give no more without it. The controls
draw through `paint`, with the text of each text leaf that the layout pass
laid out with the round's font set and the boxes that it keeps of each
measured leaf, so drawing measures nothing again.
A drawing pass that fails gives the surface no frame, never a panic: the
record names the error and `Output::paint_errors` holds the surface with
its `PaintError`, and the surface's next frame is whole. A surface whose
frame of 4 bytes per pixel would exceed the buffer limits of `kosmo-types`
fails with `LayoutError::InputOutOfRange`.

The groups of the drawing pass count toward the limit of the display list,
`MAX_COMMANDS` of `kosmo-render`, 16,384 commands. In a layout tree of the
layout pass only text, measured and fixed-size leaves, bands, frames, and painted
grids and flex containers draw, so a frame in which `n` of them draw `c` commands
in all and `m` boxes have a child visible on the surface holds `c + 2n + 2m`
commands. A control
tree within `MAX_WIDGETS` and `MAX_DEPTH` can exceed the limit: below a row,
56 chains of 63 levels, each a leaf below 62 columns, are 3,529 controls and
64 levels with `n = 56` and `m = 3,473`, so leaves that draw 166 rectangles
each give 16,354 commands and leaves that draw 167 each give 16,410. Beyond
the limit the round gives the surface no frame and records
`too-many-commands`; no group is left out to stay within it.

Last, in a round in which at least one surface has a layout, the
accessibility pass calls `Control::accessibility` once for each control and
builds the tree of each surface that has a layout, in the order of the
surfaces: a node for each control, whose identifier is its `WidgetId` as
`to_bits` writes it, and one more for the text run of a text input that
gives one, with the control tree's root as the root, the children of each
control in their order, bounding boxes and scroll values from the surface's
layout, and the control that the view marks as focused, or the root, as the
focus. It compares the nodes and the focus with the surface's tree as of its
latest update, and `Output::accessibility` holds an update for each surface
where they differ: every node and the tree information for the first update
of a surface, the first after `Runtime::push_failed` and one whose root
changed, and otherwise the nodes that differ, with the focus. Nodes are
compared, not controls, so a change through interior mutability is pushed
too, although it gives no frame. A surface without a layout gets no update
and keeps its tree. [Accessibility](accessibility.md) states these rules in
full.

## Effects and the execution port

`JobPort` is the execution port: `submit`, which answers at once with a
submission identity or a rejection; `cancel`, whose answer only the record
keeps; and `take_reports`, which also returns the number of unfinished jobs,
those for which another report is to come, such as the terminal state.
The request, submission identity, rejection, answer and report are its
associated types. The framework defines the port and never holds one; the
application's assembly implements it on its job layer. `Effect::Submit` and
`Effect::Cancel` are the effects, and `execute(port, effects)` hands them to
the port in order and returns one `Receipt` for each, `Accepted`, `Rejected`
or `Cancelled`, for the next round.

## The result slot

`ResultSlot` holds at most one result with its versions and submission. The
slot is part of the application model, beside the holder of the region,
which keeps the region's current `Versions` and its latest accepted
submission and passes them in.

- `deliver(result, current, latest)` judges a `Tagged` result with
  `kosmo_math_model::version::judge`, the function that the job layer uses
  too. A current result is written into the slot; any other result leaves
  the slot as it was. The `Delivered` value carries the judgement and the
  result, for the caller to write into the record of its submission or to
  count toward the region's discard count; it is `#[must_use]`.
- `replace(submission, value)` puts a new value in the place of the held one
  when that is the result of `submission`, and answers whether it did. The
  versions and the submission in the slot stay, so the result is shown as
  current or stale as before. An application whose submission has more than one
  result, or whose record of a submission changes later, keeps the slot the same
  as the record this way, also after an edit; a delivery would not write a
  result that is no longer current.
- `shown(current, latest)` gives the display value: `Shown::Empty`,
  `Current` with the held result, or `Stale` once the region's versions or
  latest submission have changed, until a current result is written.
- Results are delivered in the update pass, when `update` handles a job
  report, so the acceptance receipts of the same round have always updated
  the latest submission first.
- The slot's operations take no editing structure and no cursor, so writing
  a result never changes what is being edited.

## Timers

`Out::timer` and `Context::timer` request a one-shot timer with an absolute
deadline and a `TimerLabel`. The requests of a round are registered after
the update pass. Every timer whose deadline is not later than a round's time
is due: due timers come by deadline and then by the order of registration,
an application's timer as `Message::Timer` and a control's through its
`timer` handler. A timer of a control that no longer exists is dropped and
counted. The table holds at most `TIMER_CAPACITY`, 64, timers; a request to a
full table is refused, recorded and counted, and the timers already there
stay. The requester is not told: neither `update` nor the control receives
a message for the refusal. A periodic timer is registered again by its
requester.

## Focus

Each surface maintains its own focus state in the runtime's `FocusTable` and
may attach a `FocusTree` and `FocusManager` via `Runtime::attach_focus_nav`
(while unattached surfaces keep the single-region view focus model where a
view's `focused()` control must stay inside its `region()` or fail with
`RebuildError::FocusOutsideRegion`).

For each surface the runtime records the window-level `Stamp` (`Epoch` and
`FocusGen`) of its latest `Event::FocusIn`, whether it holds focus (enforcing
single-focus-holder semantics across surfaces), its monotonic, non-wrapping
intra-surface `RegionGen` (starting at `RegionGen::INITIAL`, `0`, refusing to
wrap past `u64::MAX`), its optional parent surface for focus return, its
currently held keys, and keys synthetically released on focus departure.
`EffectiveGen` and `Runtime::effective_gen` / `Runtime::effective_focus`
synthesize `(Epoch, FocusGen, RegionGen)` from window and region focus:

- `Event::FocusIn` grants focus to the surface, revokes any previously focused
  surface, and clears the departed surface's held keys via synthetic release
  (recording them as suppressed until a fresh `Press` arrives so trailing
  repeats, long-presses, or orphan releases are dropped).
- `Event::FocusOut` with the current stamp ends the holding and clears held
  keys; a focus out with another stamp is ignored.
- `Runtime::end_held_keys(surface)` does the same for the keys that are held on a
  surface, without a change of the focus. It is for an application that moves the
  focus away from a control that is gone, so that a key that is held there does
  nothing at the next one until it is pressed again.
- `Event::SurfaceLost { surface, new_epoch }` clears the surface's focus, held
  keys, layouts, drawn state, and pushed accessibility state while recording
  `new_epoch` so keys from older epochs drop as `epoch`.
- `Event::SurfaceClosed { surface }` clears the closed surface from the focus
  table, held keys, attached navigation state, `layouts`, `drawn`, and `pushed`
  accessibility state, reparents any children targeting it to its own parent,
  and when it held focus returns focus to the nearest surviving ancestor
  surface along the parent chain (advancing that ancestor's `RegionGen` and
  clearing its held keys).
- `Context::advance_region_focus()` and region-crossing navigation or page
  switches increment the surface's `RegionGen` by 1 (returning `false` or
  `FocusError::GenerationExhausted` at `u64::MAX` without wrapping) and clear
  held keys. Every buffered key event taken at the start of a round carries the
  `RegionGen` current at round entry, so advancing region focus during a round
  drops all remaining buffered key events for that surface in the same round as
  `region-generation`. A key that [waits](#keys-that-wait) keeps the
  `RegionGen` of the round that first took it.

A key event is checked in one place before dispatch, one that
[waits](#keys-that-wait) again each time its turn comes, and is dropped with
its reason when:

| Reason in the record | When |
| --- | --- |
| `epoch` | its epoch differs from the epoch of the surface's latest focus in or surface loss |
| `generation` | its focus generation differs from that of the latest focus in |
| `region-generation` | its region focus generation differs from the surface's current `RegionGen`, or the event is a suppressed trailing repeat/long-press/release after synthetic release |
| `no-focus` | its surface does not hold focus (including after `SurfaceClosed`) |

`Runtime::counts` gives the number of drops for each reason (`dropped_epoch`,
`dropped_generation`, `dropped_region_generation`, `dropped_no_focus`),
`Runtime::focus` gives the recorded stamp and hold state, `Runtime::region_gen`,
`Runtime::effective_focus`, and `Runtime::effective_gen` expose the current
effective generation, `Runtime::held_keys` lists the sorted held keys,
`Runtime::suppressed_keys` lists the sorted keys currently suppressed after
synthetic release, and `Runtime::close_surface` clears a closed surface from
the runtime and queues its `surface-closed`/`focus-returned` record entries
and region `Control::focus(false/true)` notifications for the next round
through the same path as `Event::SurfaceClosed`.

### Focus navigation, scopes, and multi-surface coordination

When a `FocusTree` and `FocusManager` are attached to a surface through
`Runtime::attach_focus_nav`, `Runtime` and `FocusManager` share the single
`FocusTable` `RegionGen` source of truth:

- **Tree preorder and Tab order**: `FocusTree` enforces true tree preorder on
  `push` (rejecting out-of-preorder or duplicate widgets with
  `FocusError::InvalidTreeOrder`) and exposes read-only node identities. Tab
  traversal (`FocusTree::tab_order`, `tab_next`, `tab_prev`) visits focusable,
  visible, enabled controls in the active `(PageId, ScopeId)`, ordering
  explicit `tab_index` ascending (including `Some(0)`) before implicit preorder
  and breaking ties by tree preorder with zero hash containers. Each scope
  configures a `NavPolicy` (`TabOrder`, `Spatial`, or `Custom`) and a
  `ScopeWrap` (`Wrap` for modal dialogs and popups, or `Clamp`).
- **Four-way spatial navigation**: `spatial_navigate` computes `Up`, `Down`,
  `Left`, and `Right` candidates on a `LayoutResult` using pure-integer `Fx` /
  `i128` geometry (applying ancestor scroll offsets and viewport clipping,
  skipping zero-area and scrolled-out candidates, preferring perpendicular-axis
  overlap, then smallest primary-axis gap, then smallest perpendicular center
  distance, then tree preorder). Unhandled `FOCUS_*` commands run default
  framework navigation before bubbling to `App::command`, and bubble outward
  when no candidate exists or the scope uses `NavPolicy::Custom`.
- **Page focus restoration and permission-filtered focus chains**:
  `FocusManager::switch_page` / `Runtime::switch_page` saves `(RegionId, Key)`
  per `PageId`, restores the exact saved control when returning to a page, and
  falls back deterministically to the region's default or first valid control
  if the saved control was removed, hidden, or disabled. `check_focus_transfer`
  enforces subtree authority (only the active requester's subtree, an ancestor
  reclaiming focus, or the current holder handing off to a descendant or direct
  ancestor may transfer focus; unauthorized transfers return
  `FocusError::PermissionDenied` without changing focus or `RegionGen`).
  `filter_focus_chain` restricts command dispatch to the active page, active
  scope, and optional `permitted_root` so background pages never receive input.
- **Multi-surface manager**: `SurfaceManager` coordinates `Main`, `Popup`,
  `Dialog`, and `Overlay` surfaces in `kosmo-ui` (without adding methods to
  `kosmo-platform`). It positions popups relative to parent anchor rectangles
  (flipping above when overflowing below and clamping to output bounds),
  centers dialogs, clamps overlays on open and on output resize, cascades
  parent closure deepest-first to descendants (`SurfaceManager::destroy_surface(&mut platform, &mut runtime, id)`
  destroys each surface on `platform` before removing it and calling
  `Runtime::close_surface`), and exposes stacking-order
  queries (`stacking_order`, `is_above`) guaranteeing that system `Overlay`
  surfaces always stack above application `Dialog` surfaces and rejecting any
  `Dialog` parented under an `Overlay` or its descendant with
  `SurfaceError::DialogUnderOverlay`. `SurfaceManager::request_system_dialog_cap`
  mints a sealed `SystemDialogCap` exclusively for a live shell-privileged
  `SurfaceRole::Overlay` surface (returning `SurfaceError::PrivilegeRequired`
  for `Main`, `Popup`, or `Dialog` surfaces); `ModalFocusTrap` reuses
  `FocusManager` `ScopeWrap::Wrap` and `permitted_root` to trap Tab and spatial
  navigation inside an open modal dialog and return focus to its opener on
  close. Focus return on surface closure is
  performed by the framework along the parent chain and does not currently
  account for other open modal dialogs, which is left to subsequent window
  policy work. While a modal dialog is open, the
  framework does not add separate modal input interception for keys addressed to
  a parent surface: single-focus-holder checking in `FocusTable` drops keys
  addressed to any unfocused surface with `no-focus`, and modal focus-grant
  policy belongs to the display server's window policy.

## Dispatch

A key event that passes the check is resolved to a command with the binding
tables of the focus chain: the focused control's table, then its ancestors'
up to the region's root, then the application's, then the minimal key map.
The command goes first to the focused control in `Phase::Target`, then to
each ancestor up to the region's root in `Phase::Bubble`, then to
`App::command`, and the first that handles it ends dispatch. The focused
control is always in the region, so the chain ends at the region's root and
never reaches a control above it; without a focused control, it has only
the application. Controls never receive raw key events. Every key event has
exactly one outcome in the record: dropped with its reason, handled with its
handler, or unhandled. A key that waits gets its outcome in the round that
decides it.

### Keys that wait

A handler that moves a caret up or down needs to know where the lines of its
content are. `Context::measured::<T>()` gives it the content of the control's
[measured leaf](layout.md#measured-leaves) and its boxes, as the last layout
of the surface keeps them. It returns `None` when these boxes may be out of
date or do not exist:

- an earlier key of the round has already produced a message, which `update`
  handles only after all keys;
- the view is marked to be rebuilt, because the driver changed the model
  between two rounds and called `Runtime::mark_view_dirty`, as after a paste,
  or `Runtime::dispatch_command`, which marks it too;
- the last round that changed the model or rebuilt the view ran no layout
  pass, as a round of `Round::finish` does not;
- the control has no box in the last layout of the surface, or the surface has
  no layout;
- the control's leaf holds no content of the type `T`, or its node is not a
  measured leaf.

Messages of receipts, reports, timers and focus changes do not count, those of
a focus change that an earlier key of the round made included: `update` runs
after the last key of the round, and it handles all of them but the receipts
after the messages of the keys. Other changes that `measured` does not notice
are:

- An earlier key of the round changed only a presentation state. A control
  whose content depends on that state compares it with the content that
  `measured` returns.
- The callback of `Shell::step_frame_round` changed the application on a frame
  tick, before the keys of the round. The control still holds the content of
  the last view, so it cannot see that. Where a tick or a receipt can change
  the content, the message of the key says for which content it was made, and
  `update` compares that with the model.
- A new size of the surface arrived with the key. The boxes are those of the
  size before, in which the key was pressed; the layout pass at the end of the
  round applies the new one.

After a round that dropped the layouts because they were
[larger than their limit](#what-is-kept-between-rounds), the first key that has a
command waits for the next round before any handler sees it, so a handler finds
the boxes that it would have found without the limit.

A handler that cannot go on without the boxes calls `Context::defer`, which
puts the key off to the next round. This is the handler of the control of the
example in [measured leaves](layout.md#measured-leaves), whose presentation
state is the index of a stroke:

```rust
fn handle(&self, _: Phase, command: &Command, cx: &mut Context<'_, A, usize>) -> Handling {
    if command.id != FOCUS_DOWN {
        return Handling::Unhandled;
    }
    let Some((_, strokes)) = cx.measured::<Tally>() else {
        cx.defer();
        return Handling::Unhandled;
    };
    // The stroke below the current one, in the next row.
    let below = strokes
        .get(*cx.state())
        .and_then(|at| strokes.iter().position(|to| to.x == at.x && to.y > at.y));
    let Some(below) = below else {
        return Handling::Unhandled;
    };
    *cx.state_mut() = below;
    Handling::Handled
}
```

A control without a measured leaf asks `Context::is_outdated` instead, which
says whether the boxes may be out of date. An entry of the history of the
calculator does so for every key: what the key does depends on what is in view
and on where the keys before it have moved the focus. `Context::messages` gives the
messages that the earlier keys of the round have output, for a control that waits
only for some of them, so that a key that repeats quickly does not wait for itself.

- The key and the later keys of the round wait, those of other surfaces
  included. Focus changes and surface events do not wait. In the next round the
  waiting keys come first, in their order, before the platform events of that
  round.
- What the handler returns does not matter then. The messages, effects and
  timer requests that the key has given so far are discarded, since the key is
  dispatched anew. A change of a presentation state and a request for a frame
  are not taken back, so a handler calls `defer` before it changes anything.
- A key that has waited and now comes first is not put off again: when a
  control calls `defer` for it, dispatch goes on as if that control had not
  handled it, to its ancestors, the default navigation and `App::command`, and
  what its handler has output stays. The keys after it may wait again. So each
  round decides at least one of the waiting keys, and a control that never
  gets a layout holds a key back for one round only.
- The exception is a round that starts with the view marked to be rebuilt.
  Its boxes are out of date until its end rebuilds the view and lays out, so
  the first key may wait for the next round as well. It waits longer only when
  the driver marks the view again.
- A waiting key keeps its focus stamp and the `RegionGen` of the round that
  first took it. It is checked anew each time its turn comes, so it is dropped
  and counted like any other key when its surface has lost the focus or has
  closed, or its region has advanced, meanwhile.
- Each round in which the key waits records a line `deferred key …`, and the
  round that decides it the usual `key …` line with its outcome.
- While a key waits, `Output::next_deadline` is the round's own time, so the
  wait of the shell does not block and the next round runs at once.
- Outside `Control::handle`, `defer` does nothing.

## Commands and key bindings

A `Command` is a `CommandId`, a constant name in a namespace that states
whether the command repeats, with an optional character. The framework's
commands are in the namespace `kosmo`. A `Binding` names a `Trigger`, a
named key, one character or any character, and the `Mods` that it needs,
Shift, Ctrl, Alt and GUI without telling left and right apart. The event's
modifiers must equal them; a character binding ignores Shift, and the high 8
bits of `ModSet`, the layer state, never take part. The first binding whose
key meaning and modifiers match gives the command: a press triggers it, a
repeat only if the command repeats, and a release, synthetic or not, or a
long press never does. `resolve` does this for a key event and a list of
tables, and `check_table` reports a table that maps one key meaning and set
of modifiers to two commands.

`MINIMAL_KEY_MAP` has nine bindings:

| Key meaning | Modifiers | Command | Repeats |
| --- | --- | --- | --- |
| `Named(NamedKey::LEFT)` | None | `MOVE_LEFT`, `kosmo.MoveLeft` | Yes |
| `Named(NamedKey::RIGHT)` | None | `MOVE_RIGHT`, `kosmo.MoveRight` | Yes |
| `Named(NamedKey::DELETE)` | None | `DELETE_BACKWARD`, `kosmo.DeleteBackward` | Yes |
| `Named(NamedKey::EXECUTE)` | None | `EVALUATE_SELECTION`, `kosmo.EvaluateSelection` | No |
| `Named(NamedKey::CANCEL)` | None | `CANCEL_JOB`, `kosmo.CancelJob` | No |
| `Char('z')` | `Ctrl` | `UNDO`, `kosmo.Undo` | No |
| `Char('y')` | `Ctrl` | `REDO`, `kosmo.Redo` | No |
| `Char('Z')` | `Ctrl+Shift` | `REDO`, `kosmo.Redo` | No |
| Any character `c` | None | `INSERT_TEXT`, `kosmo.InsertText`, with `c` | Yes |

`FOCUS_NAV_BINDINGS` adds six non-conflicting navigation bindings that combine
cleanly with `MINIMAL_KEY_MAP` (`check_table` passes on their union):

| Key meaning | Modifiers | Command | Repeats |
| --- | --- | --- | --- |
| `Char(']')` | `Ctrl` | `FOCUS_NEXT`, `kosmo.FocusNext` | Yes |
| `Char('[')` | `Ctrl` | `FOCUS_PREV`, `kosmo.FocusPrev` | Yes |
| `Named(NamedKey::UP)` | `Alt` | `FOCUS_UP`, `kosmo.FocusUp` | Yes |
| `Named(NamedKey::DOWN)` | `Alt` | `FOCUS_DOWN`, `kosmo.FocusDown` | Yes |
| `Named(NamedKey::LEFT)` | `Alt` | `FOCUS_LEFT`, `kosmo.FocusLeft` | Yes |
| `Named(NamedKey::RIGHT)` | `Alt` | `FOCUS_RIGHT`, `kosmo.FocusRight` | Yes |

`OVERLAY_BINDINGS` provides one overlay-scoped dismissal binding (intended for
active popup/overlay controls, where it intentionally shadows `CANCEL_JOB` on
`Named(NamedKey::CANCEL)`):

| Key meaning | Modifiers | Command | Repeats |
| --- | --- | --- | --- |
| `Named(NamedKey::CANCEL)` | None | `DISMISS_OVERLAY`, `kosmo.DismissOverlay` | No |

### Separate host and device key maps and scroll commands

`KeyMapProfile` (`Host`, `Device`) separates host keyboard shortcuts
(`HOST_KEY_MAP` and `HOST_TEXT_EDIT_BINDINGS`) from device keyboard shortcuts
(`DEVICE_KEY_MAP`, `DEVICE_FOCUS_NAV_BINDINGS`, and `DEVICE_TEXT_EDIT_BINDINGS`)
while sharing one exact `CommandId` set — adding `SCROLL_UP`, `SCROLL_DOWN`,
`SCROLL_PAGE_UP`, `SCROLL_PAGE_DOWN`, `OPEN_CONTEXT_MENU` (`Ctrl+M` on `Host`,
`Alt+M` on `Device`), `OPEN_COMMAND_PALETTE` (`Ctrl+P` on `Host`, `Alt+P` on
`Device`), `OPEN_TEMPLATES` and `OPEN_FUNCTIONS` (`Ctrl+T` and `Ctrl+F` on `Host`,
`Alt+T` and `Alt+F` on `Device`), which open an application's [panels of templates
and functions](controls.md#the-panels-of-templates-and-functions), and clipboard commands `COPY`, `CUT`, and `PASTE` (`Ctrl+C`/`X`/`V`
on `Host`, `Alt+C`/`X`/`V` on `Device`, non-repeating, localized via
`MessageId::{CmdCopy, CmdCut, CmdPaste}` across `en`, `de`, and `qps-ploc`),
with `DEVICE_KEY_MAP` also binding `Shift+Up`/`Shift+Down` to page scrolling
alongside `PageUp`/`PageDown`.

Both also have the commands that move the cursor of an edited line further than
one item, and those that select:

| Command | Host | Device | Repeats |
| --- | --- | --- | --- |
| `EXTEND_LEFT`, `EXTEND_RIGHT` | `Shift+Left`, `Shift+Right` | The same | Yes |
| `SELECT_ALL` | `Ctrl+A` | `Alt+A` | No |
| `MOVE_TO_START`, `MOVE_TO_END` | `Ctrl+Left`, `Ctrl+Right`, or with the GUI key instead of `Ctrl` | `Ctrl+Left`, `Ctrl+Right` | Yes |
| `PREVIOUS_HOLE`, `NEXT_HOLE` | `Ctrl+,`, `Ctrl+.` | `Alt+,`, `Alt+.` | Yes |

- The host can keep a chord for itself. macOS changes the desktop with
  `Ctrl+Left` and `Ctrl+Right` by default, so the host map also has the GUI key,
  which is Command there. Neither has been tried in a window.
- There is no key meaning for Home, End, Tab or a key that deletes forwards.
- `MOVE_UP` and `MOVE_DOWN` are in neither map, where `Up` and `Down` scroll. A
  control whose cursor moves up and down has `CURSOR_LINE_BINDINGS` as its own
  table, which binds the two keys to them and so shadows the scrolling. Where
  the cursor can go no further, the control leaves the command to the
  application. The [formula editing control](controls.md#its-keys) does this.

`check_table` passes on each table by itself, on each of the two key maps
together with a binding of an application, and on the tables for editing text
together with `PALETTE_NAV_BINDINGS` or `PALETTE_PAGE_BINDINGS`. It rejects
overlapping triggers. `shortcut_for` and `shortcut_for_profile` derive displayed menu shortcut strings
from the active `KeyMapProfile`.

### Clipboard offer tracking and media-type negotiation

[`framework/ui/src/clipboard.rs`](../../../framework/ui/src/clipboard.rs)
defines the framework's application-side clipboard model (re-exported by
`kosmo-ui` and `kosmo-sdk`):

- Media type constants `MIME_KOSMO_MATH_V1` (`"application/x-kosmo-math;v=1"`)
  and `MIME_TEXT_PLAIN` (`"text/plain"`).
- `ClipboardOfferState` mirrors advertised server clipboard media types so
  `PASTE` command enablement (`supports_any`) tracks live clipboard
  availability without issuing unauthorized background reads.
- `negotiate_paste_type(offered, preferred)` selects the first matching
  preferred media type, falls back deterministically to `text/plain` when
  unknown types are offered alongside plain text, and returns `None` when no
  supported type is offered; under `call-probes`, it records
  `kosmo-ui::clipboard_negotiate`.
- `CopyError`, `PasteError`, `text_model_copy_snapshot`, `copy_text_model`,
  `cut_text_model`, `commit_text_model_cut`, and `paste_text_model` implement
  bounded (`<= MAX_CLIPBOARD_BYTES` without truncation) single-line
  `TextModel` copy, atomic-after-`Ok` cut, and line-break-filtering paste
  (stripping `U+000A`–`U+000D`, `U+0085`, `U+2028`, `U+2029` while preserving
  `U+0009`). Tests: `framework/ui/tests/key_map.rs`.

`MENU_NAV_BINDINGS` provides six inner popup-scoped bindings (`Up`, `Down`,
`Right`, `Left`, `Execute`, `Cancel` -> `MENU_PREV`, `MENU_NEXT`,
`MENU_OPEN_SUBMENU`, `MENU_CLOSE_SUBMENU`, `MENU_ACTIVATE`, `DISMISS_OVERLAY`)
that shadow outer tables while a menu or submenu is open so navigation keys
never leak to background controls.

### Menus and command states

[`framework/ui/src/menu.rs`](../../../framework/ui/src/menu.rs) defines the
framework's menu and command-state model (re-exported by `kosmo-ui` and
`kosmo-sdk`):

- `CommandState` carries `id`, `label`, `enabled`, `checked: Option<bool>`, an
  optional formatted `shortcut` and an optional `reason`, computed in `update`
  or the view model (never during `Control::draw`).
- `CommandState::disabled_because(reason)` disables a command and keeps, as
  text for the user, why it cannot execute. The reason has a meaning only
  while the command is disabled: after a later `enabled(true)` nothing shows
  it. The label never contains it, `CommandPaletteModel::filter` does not
  search it, and a line of `MenuModel::snapshot_text` or
  `CommandPaletteModel::snapshot_text` ends with ` reason="…"` only when there
  is one to show. A submenu has no reason.
  [Controls](controls.md#menus-submenus-and-modal-dialogs) describes how the
  rows of a menu and of the palette show it.
- `MenuModel` holds `MenuItem` entries (`Action`, 1-level `Submenu`, and
  `Separator`). `OpenMenu::open` captures a `MenuTarget { surface, widget,
  effective_gen }` at open time.
- Disabled entries remain visible and return `Err(MenuExecError::Disabled)`,
  which holds the command but not its reason, on activation; separators and
  submenus return `NotExecutable`.
- Before executing any entry, `OpenMenu::execute_at` validates the live
  `EffectiveGen` against `MenuTarget::effective_gen`; any `Epoch`, `FocusGen`,
  or `RegionGen` change returns `Err(MenuExecError::StaleFocusGen)` so the
  caller closes the menu without executing the command.

## Local undo

`UndoStack<S>` provides a deterministic, generic local undo/redo stack for
editing controls and applications. Because it is generic over the snapshot
state `S` and references no math-editing type, plain-text controls and
formula-editing frontends share the same stack contract:

- **Depth bound**: defaults to `DEFAULT_UNDO_DEPTH` (100 groups);
  `UndoStack::with_capacity` accepts any non-zero capacity (`0` returns
  `None`), and pushing past capacity evicts the oldest undo entry.
- **Byte bound**: `with_byte_limit(most, count)` also limits what the states of
  both queues count together, where `count` says what one state counts, so the
  limit follows from the content and not from the allocator. An edit past it
  evicts the oldest entries until the rest fits; the newest entry always stays,
  and undo and redo evict nothing. `bytes()` gives the present count.
  `DEFAULT_UNDO_BYTES` is 4 MiB, which `TextModel` uses: a step counts the
  texts before and after it and 64 bytes for each. Without the call there is
  only the depth bound.
- **Time-window grouping and explicit boundaries**: consecutive mergeable
  single-step edits of the same `EditKind` (`InsertChar`, `DeleteBackward` or
  `DeleteForward`) merge into the active entry when the injected `MonoTime`
  interval is within `UNDO_GROUP_WINDOW_NS` (500 ms, configurable via
  `with_group_window`). Elapsed times greater than 500 ms, backwards clock
  readings, edit-kind changes, `EditKind::Atomic` edits (such as multi-character
  insertions, selection replacements, clears or fragment insertions),
  `close_group()` (cursor/selection moves or focus loss), `undo()`/`redo()`,
  and `commit()` (submission boundaries) close the active group.
- **Linear history and atomic apply**: recording a new edit clears any redo
  tail. `drop_redo()` clears it without an edit, for an application that undoes
  other changes too and just made one; it keeps the undo queue and the active
  group. `undo(apply)` and `redo(apply)` return `Ok(UndoOutcome::Applied)` or
  `Ok(UndoOutcome::Empty)`; when `apply` fails with `Err`, neither queue nor
  the active group flag changes.
- **Numbers of the steps**: `record` returns the number of the step that the edit
  is in. `next_undo_step()` and `next_redo_step()` give the number of the step that
  the next undo takes back and of the one that the next redo makes again. A step
  keeps its number through every undo and redo, and no
  other step of the stack ever has the same one. So an application that changes
  something of its own together with an edit finds out when that edit is undone or
  made again.
- **Call probes**: with the feature `call-probes`, `UndoStack::undo` records
  `kosmo-ui::undo` and `UndoStack::redo` records `kosmo-ui::redo`.

## Hit testing

`hit_test(layout, point)` returns the path of identities from the root to
the control at `point`, or `None`. A `LayoutResult` holds a `LayoutBox` for
each control in preorder, which is the drawing order: its parent's index,
its rectangle in the content coordinates of its parent, its scroll offset
and whether it draws. Each box is moved by the scroll offsets of all its
ancestors and clipped by all their boxes; it holds its left and top edges
but not its right and bottom edges. Of overlapping boxes the last in
drawing order is hit, and a control that draws nothing is never hit.
Coordinates are `Fx` values; a position that does not fit gives
`LayoutError::Overflow`, a box out of preorder `Order`, and a layout result
holds at most `MAX_WIDGETS` boxes. The function only reads its input. The
layout pass of a round produces the layout results:
`Runtime::layout(surface)` gives a surface's layout tree, and its
`LayoutTree::result` is the layout result; tests also build layout results
in code.

## The drawing entry

`Control::draw` takes the control and a `DrawContext`, which gives the
control's identity and its presentation state, to read, the size of its box,
with `DrawContext::text` the text of a text leaf as the layout pass laid it
out, a `LaidText` whose paragraph is in the coordinates of the box, with
`DrawContext::measured` the boxes that the layout pass keeps of a [measured
leaf](layout.md#measured-leaves), and with `DrawContext::color` the colour
of a `ColorToken` in the table of design tokens of the drawing pass, and
appends commands of `kosmo-render`'s display lists with `DrawContext::draw`.
The commands are relative to the control's box, whose top-left corner is
(0, 0), and are clipped to the box; those of a text leaf can reach [half an em
beyond it](#the-drawing-pass), and those of a measured leaf are [moved onto whole
pixels](layout.md#measured-leaves). A control ends every group that it starts
with `PushClip` and ends no other; a command that the display list refuses,
a group left open, or a command whose colour or glyph size is not the value
of a token makes the drawing pass return an error, and the control's later
commands are dropped. In a round, the control of a measured leaf can also draw
glyph runs at the [reduced sizes](layout.md#design-tokens) of the font size
tokens. Through its parameters the drawing entry reaches
neither a mutable model, nor the execution port, nor a port of the platform
interface. Three examples of the documentation of `Control` check this: each
tries one of the three in the drawing entry and fails to compile, and the
same code without that line compiles. The third uses a stand-in trait for
one of the ports of the platform interface rather than a trait of
`kosmo-platform`. The toolchain does not check the error code of an example
that fails to compile, so the examples state none.

## The drawing pass

The box of a text leaf ends where the last glyph of its longest line ends by its
advance, and that glyph can reach farther, like an `f`. So that it is whole, a
round draws a text that fits in its box up to half an em behind that line, and
from there to the next whole pixel, because an edge inside a pixel dims what is
drawn in it. The boxes around the text that end before that let it through, such
as a scroll view that is as wide as the text. The boxes stay as they are, so
nothing is laid out, hit or read out differently, and what stands beside the
text keeps its place. A text that does not fit is cut at its box, and a box that
ends before one of its children does, such as a scroll view that is not at its
end or a row that is too narrow, cuts all that is in it. No glyph of the
interface fonts that has an advance reaches half an em beyond it.

`paint(tree, layout, damage, tokens)` returns the display list of a
surface's controls for the damage region `damage` of the surface, with the
table of design tokens `tokens`. It visits the boxes
of the layout result in preorder, the drawing order, and skips a box that is
visible inside no rectangle of the damage, together with its descendants;
visibility is computed as hit testing computes it, with the scroll offsets
of the ancestors and the clips of their boxes. Each other box whose control
draws has `Control::draw` called. The commands of a control go into a group
that clips them to its box and moves them to its position, and the children
of a box go into a group that clips them to the box and moves them to its
content, its position minus its scroll offset; the group of a control's own
commands starts with its first command, so a control that draws nothing
adds no group of its own; the group of a box's children starts with its
first child that is visible in the damage, and holds no command when none
of them draws. Each control that draws adds a group of two commands around
its commands, and each box with a child visible in the damage adds a group
of two around its children; these count toward the limits of the display
list, and a frame beyond them makes the pass return `PaintError::List`.
Each command that a control draws is checked against `tokens`: every
colour must be the value of a colour token, and the size of a glyph run
the value of a font size token; any other value makes the pass return
`PaintError::Untokened` with the control. A layout result does not tell which
boxes are measured leaves, so `paint` refuses the [reduced
sizes](layout.md#design-tokens) too; the drawing pass of a round, which draws
from the layout tree, accepts them from the controls of measured leaves and
from no others. The pass reads only its input.
It returns a `PaintError` and no list when a visible box is out of
preorder, when a position does not fit the numeric representation, when a
box names a control that the tree does not hold, when a control draws a
value outside `tokens`, and when the display list refuses a command or a
control leaves a group open.

## The shell

A `Shell` holds an application's `Runtime`, the application and its
execution port, the receipts that wait for the next round, the font set of
[`kosmo-text`](text.md) and, for each surface, its size, the previous
frame that presentation keeps and the pending region of the frames that
wait to be drawn again. It holds no platform:
`Shell::run_round(platform, deadline)`, the single-round entry, borrows one
for each round, so a driver keeps its backend between rounds.
`Shell::new(app, port)` builds it. Before its first round the shell fetches
the three fonts through `ResourceProvider`, Fira Sans, Fira Mono and then
Fira Math, as the resources named by their files `SANS_FILE`, `MONO_FILE` and
`MATH_FILE` in the asset manifest of `kosmo-text`, and builds its font set
from their bytes with `FontSet::new`. When a font does not exist,
`run_round` returns
`ShellError::MissingResource`, and when `FontSet::new` refuses the bytes,
`ShellError::Fonts`; it then runs no round, and the next call fetches the
fonts again. Then each round:

1. waits once with `deadline` through `EventSource`; the headless backend
   never blocks and returns at once;
2. reads `Clock` once, the round's time;
3. takes the job reports through the execution port, with the number of
   unfinished jobs;
4. runs `Runtime::round` with the receipts of the last round, the events and
   the reports. `Key`, `FocusIn` and `FocusOut` become the round's `Event`s
   in their order. The shell handles `Configure` itself, which sets the
   surface's size, `Shell::size`, drops a previous frame of another size
   and, when the size changes or it drops the frame, makes the whole surface
   its pending region, so that the next frame after the release is whole,
   and `Released`,
   which makes the surface's buffer available again, `SurfaceLost`, which drops
   the lost surface from layout/presentation and forwards `Event::SurfaceLost`
   to the runtime, and `SurfaceClosed`, which drops the closed surface from
   layout and presentation and forwards `Event::SurfaceClosed` to the runtime
   so focus, held keys, layouts, drawn frames, and pushed accessibility state
   are cleared and focus returns along the parent chain. `Frame` advances
   the `FrameClock` and, while the surface has an animation, has the surface
   presented and, on a tick that the clock does not skip, the view built
   again; of a skipped tick the application learns nothing.
   `PresentationFeedback` updates the
   throttling of the `FrameClock`, except for commit 0, and makes the whole
   surface its pending region when the frame was discarded. `CapsChanged`
   and other platform event variants are ignored;
5. hands the effects to the execution port, which keeps the receipts for
   the next round;
6. runs `Round::finish_with` with a `LayoutInput` of its own font set, the
   table `TOKENS`, the size of each surface whose `Configure` it took, so
   that each such surface is laid out under its latest size, drawn and
   given its accessibility tree, and, of each such surface whose buffer is
   not presented, the pending region and whether a tick of the frame clock
   waits to be presented; the round builds no font set of
   its own, and a surface without a `Configure` is neither laid out nor
   drawn and gets no tree update;
7. pushes the tree updates of the output's `accessibility` through
   `AccessibilitySink`, in their order, also for a surface whose buffer is
   presented. When a push fails, the shell calls `Runtime::push_failed` for
   that update's surface and for the surface of each update after it, so
   that their next updates hold the whole tree, presents no frame of the
   round, makes every frame join the pending region of its surface, as a
   frame that fails to present does, and returns the error;
8. presents each of the output's `frames` as `Shell::present` does, in their
   order, except a frame for a surface whose buffer is presented and not
   released: its damage region joins the surface's pending region, a
   `Damage` of at most 16 rectangles, beyond which they merge into their
   bounding rectangle, and its display list is dropped. The first round
   after the `Released` draws the pending region together with its own
   update region, and a presented frame empties the pending region. Of a
   surface that is configured larger than its buffer, only the part inside
   the buffer is drawn and presented, 1 pixel when a frame holds nothing
   there; the rest is not shown until the surface has a larger buffer. A
   frame that fails to present, and the frames after it, join their
   surfaces' pending regions before `run_round` returns the error, so
   that the next round draws them again.

`run_round` returns a `RoundEnd` with how the wait ended, `WaitEnd::Events`,
`Deadline` or `Idle`, the round's `Output`, whose `frames` are those that
the round drew, presented or waiting, and `lost_surfaces`, the list of
`(SurfaceId, Epoch)` pairs invalidated by `PlatformEvent::SurfaceLost`
during the round so drivers can destroy, recreate, and redraw lost surfaces.
`Shell::next_deadline` is the deadline for the next wait: the round's time
while receipts wait, `Shell::has_receipts`, so that the wait does not block,
and otherwise the round's `next_deadline`, which is the round's time as well
while a key [waits](#keys-that-wait); before the first round it is 0, so the
first round runs at once and builds the view. `Shell::runtime`, `app`,
`port` and `port_mut` give a driver the control tree with the layout of each
surface, the model and the execution port.

`Shell::present(platform, surface, list, damage)` presents a frame: it draws
`list` inside `damage` with `kosmo-render`'s `VelloRasterizer` into the
surface's previous frame, a tightly packed `Rgba8Premul` buffer of the size
of the surface's buffer, converts the rectangles of `damage` into the buffer
that `Presenter::buffer` hands out with `RenderTarget::convert_into`, and
presents them, and it returns the work count of the drawing. The first frame
of a surface, and the first after a `Configure` of another size or a buffer
of another size, starts as transparent black and is drawn, converted and
presented whole, whatever the damage region holds, so that the buffer is the
conversion of the frame, with X of `Xrgb8888` always `0xFF`. An empty
damage region presents nothing. Before it asks for the buffer, `present`
prepares the coverage masks of the glyph runs of `list` in the glyph cache
of the font set, and the rasterizer draws the glyphs from the cache; before
a round has fetched the fonts, the shell has no font set, and glyph runs
fail with a missing glyph. For a surface whose buffer is presented and not
released, `present` returns `ShellError::Platform(PlatformError::Busy)`, and
for glyph runs that the cache cannot prepare, such as glyphs of a font
outside the font set, `ShellError::Glyphs`, both before anything changes;
after an error of `buffer`, of the rasterizer or of the conversion of a new
frame, too, the frame and the buffer are as they were. Its other errors are
`Render`, for an error of the rasterizer, such as a missing glyph or a
damage region that does not fit the frame, `Convert`, for a buffer whose
bytes do not match its description, and `FrameTooLarge`, for a previous
frame beyond the buffer limits. The headless backend keeps what is presented
as its read-back. The frames of rounds take their glyph runs from the
shell's font set. A driver may also present frames of its own, for
example a display list that `paint` built from a layout result: a glyph
run of such a frame matches the glyph cache only when its text was laid
out with the shell's font set, or with one that holds the same three fonts
in the same places.

A round does not know what a driver presented through `Shell::present`. So
the next frame that a round gives for the surface, once something asks for
one, is whole; the call itself asks for none.

With the feature `call-probes`, which is off by default and only the
command line turns on, as `--features kosmo-ui/call-probes`, `kosmo-ui`
records its probes through `kosmo-testkit` (`run_round`, `deliver`,
`finish_with`, `grid`, `measured_leaf`, `frame_clock`, `request_frame`,
`timer_fire`, `appearance_switch`, `discard_caches`, `undo`, `redo`,
`surface_open`, `focus_check`, `focus_nav`, `disabled_because`, `menu_execute`,
`palette_execute`, `l10n_format` and `clipboard_negotiate`), which tests of
call relations check (see [call
probes](../../../CONTRIBUTING.md#call-probes)).
The feature turns on an optional dependency on `kosmo-testkit` and the
feature `call-probes` of `kosmo-text`, and compiles counts that are no
probes: that of [layout visits](#the-count-of-layout-visits), and
`Shell::layout_counts`, which gives how often the shell's font set shaped text
and broke it into lines since the first round, as [text
layout](text.md#layout-and-line-breaking) describes, by which a test sees what
a round lays out again. Ordinary builds and tests of `kosmo-ui` compile
neither the probes nor the counts and do not depend on `kosmo-testkit`.

`run(platform, app, port, main)` creates the main surface from `main`
through `SurfacePort::create_surface`, runs a shell until it stops,
destroys that surface immediately before calling `shutdown` once (skipping
destruction if creating the surface failed), and returns an `ExitStatus`
with the `reason` and what `shutdown` returned. It runs each round with the
`next_deadline` that the round before left: `ExitReason::Disconnected` when
a port returns `PlatformError::Disconnected`, which is how applications of
the first release end; `ExitReason::MissingResource` when a font does not
exist before the first round; and `ExitReason::Failed` with the
`ShellError` of any other error. Exit codes exist only at the entry of a
program, which maps the status to one. `run` runs on the calling thread and
creates no threads.

## The count of layout visits

With the feature `call-probes`, `Runtime::layout_visits` returns how many
controls the layout passes of the runtime have visited so far, over all its
surfaces. Without the feature the method does not exist and nothing is
counted. The difference over a round tells how far the round's layout pass
went:

- A visit is one control that a layout comes to, to lay it out again or to take
  its box from the layout before. A subtree that is taken whole counts once,
  for its root.
- So the first layout of a surface visits each of its controls once, except those
  in the children that a scroll list does not come to while it looks for its
  place, a round in which nothing changed visits only the root, and a round in
  which one leaf changed its size visits the controls on the path to it and the
  roots of the subtrees beside that path, as long as these get the constraints
  of the round before.
- The comparison of all layout nodes with those of the round before, with which
  each layout starts to find the dirty controls, is no visit.
- Only layouts that were completed count. A layout that fails adds nothing, and
  neither does a call of the function `layout`, which belongs to no runtime.

The count is a number of the runtime and no name in the record of call probes,
and it is not in the [event handling record](#the-event-handling-record). The
`laid` and `texts` of that record count something else, the controls and texts
that were laid out again.

## What is kept between rounds

`Shell::readings()` says how much the shell and its application keep of four
classes between rounds, as a `Reading` for each `StoreClass`: the entries, the
bytes, and the most of both.

| Class | What it holds | The most of it |
| --- | --- | --- |
| `Glyphs` | The masks of the [glyph cache](text.md#the-glyph-cache) | 4,096 masks and 4 MiB |
| `Layouts` | The layout of each surface with its paragraphs and formulas, and its latest drawing | 4,096 controls on each of 8 surfaces, and 16 MiB, `MAX_LAYOUT_BYTES`, in all |
| `History` | The entries of the [history](scratchpad.md#history), also the deleted ones that can come back | 32 entries and 4 MiB |
| `Undo` | The steps that can be undone or made again, those of the line and those of the text field of a command palette | 100 steps and 4 MiB in each |

- `App::reading(class)` adds what the application itself keeps, such as its
  Scratchpad. It is nothing by default.
- All bytes follow from the content: the pixels of a mask, the characters of a
  text, and a fixed size for each box, line, glyph and command, which is no
  smaller than what it takes up. Nothing asks the allocator, so a reading is the
  same on every machine.
- The four classes are not all that is kept. No reading counts the pixels of the
  latest frame of each surface, four bytes for each pixel, so 8,294,400 bytes for
  one of 1920 × 1080; the control tree and the accessibility tree of each surface
  with their texts; the buffers of the rasterizer, which stay as large as the
  largest frame needed them; and the data of at most 16 fonts that the text
  layout library keeps. The trees of formulas do not count either.
- The table `STORES` names every place in the source that keeps something of a
  class. A test compares it with the source, so a new place without a line in it
  does not pass the check. It finds a place by one of three signs: the name of a
  type ends in `Cache`, a method without arguments gives a `Reading`, or a type is
  declared with an `UndoStack` in it. A cache with none of them has to be entered
  by whoever writes it.
- When a round leaves more than `MAX_LAYOUT_BYTES`, the runtime drops the latest
  drawings of all surfaces and keeps a hash of each and one of its layout, and
  the layouts too when these alone are more than that. The next round makes them
  again. When that gives the drawing of the same hash, the surface has no new
  frame, so a window that shows a large result comes to rest. Another drawing
  gives a frame of the whole surface.
- While keys wait, the layouts stay even beyond the limit, since the first of
  these keys may need them. They are dropped at the end of the first round after
  which no key waits.
- When a round comes with other font sizes than the round before, such as after
  another font tier, the shell drops the masks and all layouts and drawings
  before it lays anything out: none of them would be used again. Another contrast
  drops nothing.
- The readings are for tests and for whoever watches the memory of an
  application. No window shows them, and there is no command that drops a cache.

## The event handling record

`Output::record` is the event handling record of a round: UTF-8 text, one
entry per line, with its fields in a fixed order. `Record::lines` gives the
lines and `Record::text` the text, each line followed by a line feed. It
holds no wall-clock time, no address and nothing in hash order, so the same
rounds give the same record byte for byte. Values of the application's
types, such as requests and reports, appear in their debug form, with line
feeds and carriage returns written as `\n` and `\r`. A round's lines come in
groups, in this order, and within a group in the order of the input or of
production: the round line; the receipts; the keys that the round before put
off, in their order; the platform events, key and focus lines as they were
delivered; the job reports; the due timers, `timer due` or
`timer dropped missing`, by deadline and then by registration; the effects;
the timer requests, `timer set` or `timer refused full`; then the view line,
the layout lines, one for each surface that the layout pass lays out, in the
order of the surfaces, the paint lines, one for each surface whose drawing
pass failed, in the order of the surfaces, and the deadline line. The lines
are of these kinds:

| Line | Meaning |
| --- | --- |
| `round <n> time <t>` | The round's number, from 1, and its time in nanoseconds |
| `receipt accepted <submission>` | An acceptance |
| `receipt rejected <rejection>` | A rejection |
| `cancel answered <answer>` | The answer to a cancellation |
| `key surface <s> epoch <e> generation <g> <meaning> <action> mods <bits> time <t> <outcome>` | A key event and its outcome |
| `deferred key surface <s> epoch <e> generation <g> <meaning> <action> mods <bits> time <t>` | A key event that waits for the next round, without an outcome: one that a control put off, one that came when the layouts were [dropped for their bytes](#what-is-kept-between-rounds), or a later key of the round. It has a line in each round in which it waits, and a `key` line in the round that decides it |
| `focus-in surface <s> epoch <e> generation <g>` | A focus in, followed by `no-region` when no region's root received it |
| `focus-out surface <s> epoch <e> generation <g>` | A focus out, followed by `no-region` when no region's root received it; `focus-out ignored` for one with another stamp |
| `region-focus surface <s> region-gen <r>` | A region focus advance, or `region-focus saturated surface <s>` when saturated at `u64::MAX` |
| `surface-lost surface <s> epoch <e>` | A lost surface whose focus, layout and accessibility state were cleared under epoch `<e>` |
| `surface-closed surface <s>` | A closed auxiliary surface whose focus, held keys, layout, drawn state, and pushed accessibility state were cleared, returning focus along any surviving parent chain |
| `synthetic-release surface <s> usage <p>:<i>` | A key synthetically released when focus leaves a surface or region |
| `focus-lost surface <s> widget <w>`, `focus-gained surface <s> widget <w>` | Intra-surface focus departure and arrival delivered to controls |
| `report <report>` | A job report |
| `timer due <requester> deadline <t> label <l>` | A due timer |
| `timer dropped missing <requester> deadline <t> label <l>` | A due timer of a control that no longer exists |
| `effect submit <request>`, `effect cancel <submission>` | An effect |
| `timer set <requester> deadline <t> label <l>` | A registered timer |
| `timer refused full <requester> deadline <t> label <l>` | A request to a full timer table |
| `view rebuilt controls <n>`, `view rejected <error>`, `view skipped` | What the view pass did |
| `layout surface <s> boxes <n> laid <k> texts <t>` | A surface laid out: the boxes of its layout tree, the boxes whose size and children's positions the pass computed again, and the text leaves that it laid out with the font set. A surface whose scroll list follows that of another one has two such lines |
| `layout surface <s> failed <error>` | A surface whose layout failed |
| `paint surface <s> failed <error>` | A surface whose drawing pass failed, which has no frame |
| `deadline <t>`, `deadline none` | The next deadline |

In a key line, `<meaning>` is `named <number>` or `char <c>`, `<action>` is
`press`, `release`, `repeat` or `long-press`, and `other` for an action that
a later version of the key event adds, followed by `synthetic` for a release
that the display server made up, and `<bits>` is the whole `ModSet` in
hexadecimal, such as `0x0002`. `<outcome>` is `dropped epoch`,
`dropped generation`, `dropped region-generation`, `dropped no-focus`,
`unhandled` for a key without a
command, `unhandled <command>` for a command that nobody handled,
`handled <command> by control <slot>:<generation>` or
`handled <command> by app`. A command is written `<namespace>.<name>`, and
a command that carries a character, whichever binding gave it, is followed
by that character, as in `kosmo.InsertText '1'`. Characters, `<c>` and
those of commands, are written in Rust's debug form: in single quotes, with
escapes such as `'\''` and `'\u{301}'`. A requester is `app` or
`control <slot>:<generation>`, a view error is `too-many-controls`,
`too-deep`, `duplicate-key <key>`, `second-focus`, `second-region` or
`focus-outside-region`, and a layout error is `input-out-of-range`,
`overflow`, `too-many-boxes` or `order`. A paint error is
`untokened control <slot>:<generation>`,
`missing-control <slot>:<generation>`, a layout error, or an error of the
display list: `too-many-commands`, `too-many-items`, `negative-radius`,
`negative-width`, `unpaired-pop-clip` or `unclosed-clip`. In a layout
line, `laid` and `texts` count the work of the incremental layout, not its
result, so they change with how the layout pass finds what to lay out
again, while the layout trees stay the same. For example:

```text
round 8 time 8000000
key surface 1 epoch 1 generation 1 named 4 press mods 0x0000 time 0 handled kosmo.EvaluateSelection by app
effect submit Request { text: "11", versions: Versions { source: SourceVersion(2), context: ContextVersion(0), settings: SettingsVersion(0) } }
timer set app deadline 10500000 label 1
view rebuilt controls 2
deadline 10500000
```

The tests of `kosmo-ui` build the input of each round in code. Event
scripts drive the shell's single-round entry on the headless backend through
the script runner of `kosmo-testkit`, as [event
scripts](platform-interface.md#event-scripts) and [the script runner and its
records](platform-interface.md#the-script-runner-and-its-records) describe.

## Determinism and the platform boundary

`kosmo-ui` is a core library with `#![forbid(unsafe_code)]`. Its `src/`,
unit tests included, uses none of the interfaces that the
[platform boundary](../../architecture.md#platform-boundary) forbids, among
them threads, clocks, the environment, files and input and output, which
the layout step of `cargo xtask check` checks. It is on the deterministic
path: Clippy rejects the hash containers of the standard library and the
floating-point methods that [the determinism
lints](../../../CONTRIBUTING.md#the-determinism-lints) list, as in every
crate of the product workspaces, and the layout step rejects an attribute
in it that turns these lints off, within the limits that [the layout
step](../../../CONTRIBUTING.md#the-layout-step) states for macros. It uses
no floating-point arithmetic other than the exact conversion of
coordinates into the bounding boxes, scroll offsets and scroll ranges of
accessibility nodes, and no locale, and its record holds no wall-clock
time; review checks these, as the
[determinism rules](../../architecture.md#determinism-rules) describe.

## Limits

- A frame of a surface holds at most 16,384 commands, its groups
  included, and a surface whose frame would hold more is not drawn, as
  [rounds](#rounds) state; the drawing pass leaves out no group.
- A surface whose picture may have changed is drawn into a display list
  whole, and the runtime keeps the list of each surface's latest drawing, up
  to 16,384 commands, until the next one. The lists are compared by their
  commands, so a changed run of glyphs draws again the group of its control,
  whose box the list holds, and not only the glyphs that changed. How long
  the comparison takes is not measured.
- A control that changes its presentation state through interior
  mutability, such as a `Cell` in its value or its state, without taking
  the state through `Context::state_mut` gives no frame: the change shows
  only when something else draws its surfaces again.
- `Shell` itself creates and destroys no surface: a driver of
  `Shell::run_round` creates them through `SurfacePort` before the first
  round and destroys them before it calls `shutdown`. The loop helper `run`
  takes the main `SurfaceRequest`, creates the main surface before the first
  round, and destroys it immediately before calling `shutdown` (skipping
  destruction if creating the surface failed). A frame that fails to
  present is drawn and presented again in the next round, and one that
  keeps failing in every later round, which returns the error again, also
  when nothing changed, while the frames of the surfaces after it wait
  with it; so a driver runs no round after it destroys a surface, which
  the shell still lays out and draws.
- A frame of a round for a surface whose buffer is presented and not
  released is not presented: the shell keeps only its damage region, and the
  first round after the release draws that region again from the controls as
  they are then, together with what changed meanwhile. A driver that calls
  `Shell::present` for such a surface still gets
  `ShellError::Platform(PlatformError::Busy)`.
- Rounds lay text out and draw it with the shell's own font set, so the
  glyph runs of their frames come from the font set whose glyph cache
  presents them. A frame that a driver hands straight to `Shell::present`
  matches that cache only when its text was laid out with the same font
  set, or with one that holds the same three fonts in the same places, which
  nothing checks, and a frame with glyph runs presented before the first
  round fails with a missing glyph.
- The layout pass takes the layout node of every control in every round to
  find the dirty ones; only the laying out is limited to dirty subtrees. A
  change of a control's value that its layout node does not show lays
  nothing out. The runtime tells font sets apart only by the `fonts_id`
  that its driver gives, and takes unchanged text from the layout before
  while the number stays; the shell builds one font set and keeps it.
- The accessibility pass builds the node of every control in every round
  in which a surface has a layout and compares the nodes of each surface
  with its tree as of the latest update, also when nothing changed; the
  runtime keeps the tree of each surface's latest update for this.
- A push that keeps failing keeps the frames of every round waiting in the
  pending regions of their surfaces: the shell presents nothing until a
  push succeeds, and each round with an update returns the error again.
- A surface that a round does not lay out, because its `LayoutInput` does
  not list the surface or its layout fails, gets no tree update and keeps
  the tree of its latest update, in the runtime and on the platform, until
  a round lays it out again.
- With a backend that never blocks, such as the headless backend, a wait
  without events returns at once, so `run` keeps running rounds until the
  platform disconnects or fails; drivers of such a backend use
  `Shell::run_round`.
- The previous frame is kept for repainting by buffer age, which no backend
  does yet: each presentation converts only its own damage region, except
  the first of a new previous frame, which converts the whole frame.
- Each surface may attach a `FocusTree` and `FocusManager` via
  `Runtime::attach_focus_nav` for multi-region, multi-page, and multi-scope
  focus navigation (`TabOrder`, `Spatial`, and `Custom` policies) sharing the
  runtime's single monotonic `RegionGen` source of truth, and `SurfaceManager`
  coordinates `Main`, `Popup`, `Dialog`, and `Overlay` bounds, cascade closure,
  and stacking order (`Overlay` strictly above application `Dialog`). Unattached
  surfaces keep the single-region view focus model; surfaces without an
  `App::surface_view` override share the main control tree while auxiliary
  surfaces returning `Some(View)` maintain dedicated per-surface trees in
  `Runtime`.
- A region's root is not told the focus that its surface held before it
  existed: a focus change before the first view tree has been applied
  reaches no control, and a region's root that a later view creates waits
  for the next focus change.
- Only key events are dispatched; there are no pointer events and no
  long-press bindings.
- A key that a control puts off holds back the later keys of every surface
  until the next round. Changes that handlers made to presentation states
  before the call of `Context::defer` stay, and so does a frame that they
  requested with `Context::request_frame`.
- `Context::measured` does not notice that an earlier key of the round changed
  only a presentation state, that a frame tick changed the application before
  the keys of the round, or that a new size of the surface arrived with the
  key.
- The event handling record has no format version, and the debug form of
  an application's values is part of it.
- The timer table holds 64 timers and refuses more.
- Hit testing has no caller outside tests.
- The drawing pass checks the values of colours and glyph sizes, not where
  they come from: a literal equal to the value of a token passes, as one
  taken with `DrawContext::color` does, and only a value outside the table
  is refused. Of the values that are computed from the table, the [reduced
  sizes](layout.md#design-tokens) pass in a measured leaf of a round and
  nowhere else.

## Requirements

The tests are in `framework/ui`: the unit tests in the `tests`
modules under `src/` (named here with their module, such as
`tree::tests::…`), the random rounds in `src/random.rs`, and the
integration tests in `tests/` (named with their file), which run a one-line
calculator whose model holds a line of `kosmo-math-model` and a result
slot; the tests of the shell on the headless backend are in
`framework/backend-headless/tests/shell.rs`. No test sleeps or reads the
wall clock.

1. The control tree keeps the eight properties of
   [the control tree](#the-control-tree) while views add, remove and change
   controls, nest them six deep, remove whole subtrees and reorder
   children, and a test that breaks each property on purpose through an
   entry of test builds finds it broken. Tests: `tree::tests::`
   `parents_and_children_agree_while_views_change`,
   `a_child_that_names_its_sibling_as_parent_breaks_the_agreement`,
   `no_cycle_with_six_levels_of_nesting`,
   `a_parent_and_child_that_are_each_others_parent_form_a_cycle`,
   `each_control_is_in_the_tree_once_after_a_subtree_is_removed`,
   `a_control_taken_out_of_its_parents_children_is_not_in_the_tree`,
   `traversal_follows_the_views_order_after_a_reorder`,
   `swapping_two_children_without_the_view_breaks_the_order`,
   `a_root_whose_key_is_not_the_views_breaks_the_order`,
   `an_old_identity_finds_nothing_when_its_slot_is_used_again`,
   `a_removal_that_keeps_the_generation_lets_an_old_identity_find_a_control`,
   `a_tree_built_once_equals_the_tree_built_round_by_round`,
   `trees_that_differ_in_one_key_are_told_apart`,
   `trees_that_differ_only_in_the_focus_mark_are_told_apart`,
   `trees_that_differ_only_in_the_region_mark_are_told_apart`,
   `the_same_sequence_gives_the_same_identities`,
   `sequences_that_differ_in_one_removal_give_other_identities`.
2. A view of exactly 4,096 controls, or exactly 64 deep, is built; one
   control more, or one level deeper, gives its distinct error and leaves
   the tree as it was, without panicking, and so does a view 100,000 deep,
   which is also dropped without overflowing the stack; repeated keys,
   second marks and a focused control outside the region are rejected; a
   slot at its last generation is retired. Tests:
   `tree::tests::a_tree_exactly_at_its_bounds_is_built`,
   `tree::tests::one_control_beyond_a_bound_leaves_the_tree_as_it_was`,
   `tree::tests::a_view_far_deeper_than_the_bound_is_rejected_and_dropped`,
   `tree::tests::views_with_repeated_keys_or_marks_are_rejected`,
   `tree::tests::a_slot_at_its_last_generation_is_retired`,
   `tree::tests::identities_fit_in_64_bits`,
   `round::tests::a_rejected_view_leaves_the_tree_and_is_recorded`.
3. In 1,000 groups of up to 64 random rounds from fixed seeds, with random
   changes of the view and random key events and focus changes, nothing
   panics, the properties hold after every round, and at the end of each
   group the tree equals the tree built once from the last view and a
   second run gives the same identities. Test:
   `random::random_rounds_keep_the_invariants`.
4. A result is written into the slot only when it is current. The receipt
   and the report of one submission in the same round give a current
   result, because the receipt comes first; a late result of a superseded
   submission, or after the source, settings or context version changed,
   is returned unchanged and not written; an older result after a newer
   one does not replace it; a written result is shown as stale after an
   edit or a new submission until a current one is written. Tests:
   `tests/result_slot.rs`:
   `a_receipt_and_its_report_in_one_round_give_a_current_result`,
   `a_late_result_of_a_superseded_submission_is_not_written`,
   `a_late_result_after_an_edit_is_stale`,
   `a_late_result_after_a_settings_change_is_stale`,
   `a_late_result_after_a_context_change_is_stale`,
   `an_older_result_that_arrives_after_a_newer_one_does_not_replace_it`,
   `a_written_result_is_shown_as_stale_after_an_edit`,
   `a_written_result_is_shown_as_stale_after_a_new_submission`.
   A replaced value keeps the versions and the submission of the held one, and
   an empty slot or one with the result of another submission stays as it is.
   Test: `tests/result_slot.rs`:
   `a_replaced_value_keeps_the_versions_and_the_submission_of_the_held_one`.
5. Writing a result leaves the editing structure, its cursor and its source
   version as they were, and the slot's operations take no editing
   structure or cursor. Test: `tests/result_slot.rs`:
   `writing_a_result_leaves_the_editing_structure_as_it_was`.
6. A refused submission does not become the latest, and a cancellation
   gives the application no receipt. Effects keep the order in which they
   were produced, and their receipts come first in the next round. Tests:
   `tests/result_slot.rs`:
   `a_refused_submission_keeps_the_latest_and_a_cancellation_gives_no_receipt`;
   `round::tests::effects_keep_their_order_and_receipts_come_first_in_the_next_round`.
7. Two runs of one event script of twelve rounds write the same record byte
   for byte, with effects, receipts, the outcomes of keys with their
   handlers, a drop reason, and a timer set and due. Test:
   `tests/event_script.rs`: `two_runs_of_one_script_write_the_same_record`.
8. A command goes to the focused control, then bubbles to the parent, the
   region's root and the application, and the first handler ends dispatch;
   a command that nobody handles is unhandled; a key of another epoch or for
   a surface without focus is dropped and counted; a focus change before the
   first view tree has been applied reaches no control, and its record line
   ends with `no-region`. Tests: `tests/dispatch.rs`:
   `the_focused_control_handles_its_command`,
   `an_unhandled_command_bubbles_to_the_parent`,
   `an_unhandled_command_bubbles_to_the_regions_root`,
   `an_unhandled_command_bubbles_to_the_application`,
   `a_command_that_nobody_handles_is_unhandled`,
   `a_key_of_another_epoch_is_dropped`,
   `a_key_for_a_surface_without_focus_is_dropped`;
   `round::tests::a_focus_change_before_the_first_view_reaches_no_control`.
9. A key of an earlier focus generation never reaches the new view: it is
   dropped before dispatch, `update` does not receive it and the view stays
   as it was. Test: `tests/dispatch.rs`:
   `a_key_of_an_earlier_focus_generation_never_reaches_the_new_view`.
10. Hit testing finds the control at a point: inside a box, not on its right
    and bottom edges, on its left and top edges, the later of overlapping
    boxes, clipped by all ancestors, moved by an ancestor's scroll offset,
    never a control that draws nothing, and nothing outside every box.
    Tests: `hit::tests::`
    `a_point_in_a_box_hits_it`, `right_and_bottom_edges_are_outside`,
    `left_and_top_edges_are_inside`,
    `of_overlapping_boxes_the_later_in_drawing_order_is_hit`,
    `a_box_is_clipped_by_all_its_ancestors`,
    `a_box_moves_by_the_scroll_offset_of_its_ancestors`,
    `a_control_that_draws_nothing_is_not_hit`,
    `a_point_outside_every_box_hits_nothing`,
    `boxes_come_in_preorder_and_positions_fit`.
11. Each binding of the minimal key map gives its command when the tables of
    the focus chain have no match: on press and repeat for the commands that
    repeat, on press only for Execute, Cancel, Undo (`Ctrl+Z`) and Redo
    (`Ctrl+Y`, `Ctrl+Shift+Z`), and for any character
    whatever its Shift and never on release; a long press and a synthetic
    release give no command; modifiers must be equal, the layer state takes
    no part, and a table with a conflict is reported. Tests:
    `tests/key_map.rs`: `left_moves_left_on_press_and_repeat`,
    `right_moves_right_on_press_and_repeat`,
    `delete_deletes_backwards_on_press_and_repeat`,
    `execute_evaluates_the_selection_on_press_only`,
    `cancel_cancels_the_job_on_press_only`,
    `ctrl_z_triggers_undo_and_ctrl_y_or_ctrl_shift_z_triggers_redo_on_press_only`,
    `a_character_inserts_itself_whatever_its_shift_and_not_on_release`,
    `long_press_and_synthetic_releases_are_unhandled`,
    `the_minimal_key_map_has_nine_bindings_without_conflict`;
    `command::tests::` `the_minimal_key_map_has_no_conflict`,
    `a_table_that_maps_one_key_to_two_commands_is_reported`,
    `modifiers_fold_left_and_right_and_ignore_the_layer_state`,
    `modifiers_must_equal_and_the_layer_state_takes_no_part`,
    `long_press_and_synthetic_releases_trigger_nothing`,
    `the_first_table_with_a_match_gives_the_command`.
12. Timers: due timers come by deadline and then by registration order; a
    full table refuses the next timer distinctly and keeps the others; a
    timer of a removed control is dropped and counted; the next deadline is
    the earlier of the earliest timer and, while jobs are unfinished, the
    round's time plus 16 ms, and none when there is neither; while a key
    waits it is the round's time, as requirement 35 states. Tests:
    `timer::tests::due_timers_come_by_deadline_then_by_registration_order`,
    `timer::tests::a_full_table_refuses_a_timer_and_keeps_the_others`,
    `round::tests::a_full_timer_table_refuses_the_next_timer_distinctly`,
    `round::tests::a_timer_of_a_removed_control_is_dropped_and_counted`,
    `round::tests::the_next_deadline_is_the_earlier_of_polling_and_the_timers`.
13. A round in which only presentation state changed does not call `view`
    and leaves the tree as it was. Test:
    `round::tests::a_round_that_changes_only_presentation_state_skips_the_view`.
14. The drawing entry reaches neither a mutable model, nor the execution
    port, nor a port of the platform interface: three examples of the
    documentation of `Control` fail to compile, and the same three without
    the offending line compile; its context gives the control's identity,
    presentation state, the size of its box and the colours of the
    tokens. Tests: the examples of
    `Control`, which `cargo test` runs;
    `tree::tests::the_drawing_entry_gets_the_identity_and_presentation_state`.
15. `kosmo-ui` is a core library: the layout step of `cargo xtask check`
    reads its `src/` for the items that the platform boundary forbids, and
    the crate forbids unsafe code. The layout step checks this on every run
    of `cargo xtask check`; its negative case for a core library is in
    `xtask/src/layout/tests.rs`: `a_core_library_may_not_use_standard_io`.
    `#![forbid(unsafe_code)]` is in `src/lib.rs`, beside the `unsafe_code`
    lint of the workspace.
16. The drawing pass draws the controls in preorder, each relative to its
    box and its children moved by its scroll offset; it skips the controls
    outside the damage with their descendants, adds no group for a control
    that draws nothing, counts its groups toward the limits of the display
    list, and refuses a box out of preorder, a box of a control that does
    not exist and a control that ends a group it did not start or leaves
    one open. Tests:
    `paint::tests::every_control_draws_in_preorder_relative_to_its_box`,
    `paint::tests::controls_outside_the_damage_are_skipped_with_their_descendants`,
    `paint::tests::a_control_that_draws_nothing_adds_no_group`,
    `paint::tests::a_box_out_of_preorder_is_refused`,
    `paint::tests::a_box_of_a_control_that_does_not_exist_is_refused`,
    `paint::tests::a_control_ends_only_the_groups_it_starts`,
    `paint::tests::the_groups_count_toward_the_limit_of_the_list`.
17. A round of the shell fetches the three fonts before its first wait
    and never again, waits with its deadline, reads the clock, takes the
    job reports and hands the effects to the execution port, in this order;
    the wait after a round with receipts has the round's time as its
    deadline, and while jobs are unfinished the polling deadline; `Key`,
    `FocusIn` and `FocusOut` become the round's events in their order,
    `Configure` sets the surface's size, and a missing font, or bytes that
    the font set refuses, stop the first round before its wait. Tests:
    `shell::tests::`
    `a_round_waits_reads_the_clock_takes_reports_and_runs_both_steps_in_order`,
    `while_jobs_run_the_next_wait_has_the_polling_deadline`,
    `platform_events_become_round_events_and_the_shell_handles_the_others`,
    `a_missing_resource_stops_the_first_round_before_its_wait`,
    `bytes_that_are_not_the_fonts_stop_the_first_round_before_its_wait`.
18. The tree updates and frames of an output go to the platform in their
    order; presentation draws into the previous frame and converts only
    the damage into the buffer, presents a buffer again only after its
    release, presents nothing for an empty damage region, changes nothing
    when the frame cannot be drawn, presents nothing into a buffer that
    does not take the frame, refuses a previous frame beyond the buffer
    limits, and a `Configure` of another size, or a buffer of another
    width or height, gives a new previous frame, which has 4 bytes per
    pixel also for an RGB565 buffer; on the headless backend, a new
    previous frame is presented whole whatever its damage. Glyph runs are
    drawn from the glyph cache of the fetched fonts, and a run of a font
    outside the font set is refused before the buffer is asked for. Tests:
    `shell::tests::`
    `the_updates_and_frames_of_an_output_go_to_the_platform_in_order`,
    `presenting_converts_only_the_damage_of_the_frame_into_the_buffer`,
    `a_presented_buffer_is_not_presented_again_until_it_is_released`,
    `an_empty_damage_region_presents_nothing`,
    `a_frame_that_cannot_be_drawn_changes_nothing`,
    `a_buffer_that_does_not_take_the_frame_is_not_presented`,
    `a_frame_beyond_the_buffer_limits_is_refused`,
    `a_configure_with_a_new_size_drops_the_previous_frame`,
    `a_buffer_of_another_size_without_a_configure_gets_a_new_frame`,
    `an_rgb565_buffer_takes_the_conversion_of_a_frame_of_4_bytes_per_pixel`,
    `glyph_runs_are_drawn_from_the_glyph_cache_of_the_fetched_fonts`,
    `an_empty_or_refused_presentation_leaves_the_glyph_cache_alone`,
    `glyph_runs_are_drawn_from_the_glyph_cache_into_a_kept_frame`;
    `framework/backend-headless/tests/shell.rs`:
    `a_new_previous_frame_is_presented_whole_whatever_its_damage`.
19. `run` waits with the deadline that each round leaves, and when the
    platform disconnects it calls `shutdown` and returns
    `ExitReason::Disconnected`; when a font is missing at start-up, by
    an injected fault or because the backend's table lacks it, it calls
    `shutdown` before any wait and returns `ExitReason::MissingResource`;
    any other error of a resource or of a wait stops it at once with
    `ExitReason::Failed`, and it calls `shutdown`. Tests: `shell::tests::`
    `run_waits_with_the_deadline_that_each_round_leaves_and_shuts_down`,
    `run_shuts_down_and_reports_a_missing_resource_before_any_wait`;
    `framework/backend-headless/tests/shell.rs`:
    `run_shuts_down_and_returns_when_the_platform_disconnects`,
    `run_returns_another_status_when_a_resource_is_missing_at_start_up`,
    `run_stops_at_any_other_error_with_a_failure_and_shuts_down`.
20. The layout pass of a round lays out each surface with a size under its
    size, in the order of the surfaces, and keeps its layout, which hit
    testing reads; it lays out again only what changed. A longer text lays
    out the leaf and its ancestors up to the root under the surface's tight
    constraint, and neither the leaf beside it nor the other subtree; a text
    that a leaf holds, laid out under the tight constraint of size zero,
    lays out only that text; the work stops at a box whose size and
    baseline stay; a changed scroll request lays nothing out and changes
    only its container's offset; another size, table of tokens or font set
    lays the tree out whole, and nothing changed lays nothing out. After
    random changes of a value, the children of a control, a scroll request
    or the root constraint, the layout against the one before is the whole
    layout byte for byte, and a scroll request whose absolute value
    exceeds `MAX_LAYOUT_INPUT` in a subtree taken whole fails both alike.
    The offsets are written back along the axis of each container, the
    smallest of the surfaces', so that requests beyond the range of the
    content do not add up, and the kept layouts of all surfaces follow the
    requests as the round leaves them, also in nested containers and where
    a control does not write its offset back; a failed layout is recorded
    and leaves the surface without a layout. The shell hands its own font
    set to the round. With `call-probes`, the count of layout visits grows by
    12 for the first layout of a tree of 12 controls and by 1 in a round in
    which nothing changed; when a leaf three levels below the root changes
    its size, it grows by the 4 controls of the path to it and the 3 roots of
    the subtrees beside it. Tests:
    `round::tests::layout::`
    `each_surface_with_a_size_is_laid_out_under_it_in_the_order_of_the_surfaces`,
    `changing_one_text_leaf_lays_out_only_it_and_its_ancestors_up_to_the_boundary`,
    `a_text_that_a_leaf_holds_lays_out_only_itself`,
    `the_work_stops_at_a_box_whose_size_and_baseline_stay`,
    `a_changed_scroll_request_only_moves_its_container`,
    `the_round_writes_offsets_back_so_that_requests_beyond_the_range_do_not_add_up`,
    `a_horizontal_scroll_container_writes_its_offset_back_along_x`,
    `every_scroll_container_on_every_surface_follows_the_requests_written_back`,
    `a_new_size_table_of_tokens_or_font_set_lays_the_whole_tree_out_again`,
    `a_failed_layout_is_recorded_and_leaves_the_surface_without_a_layout`;
    `layout::tests::a_layout_against_the_layout_before_lays_out_only_what_changed`,
    `layout::tests::a_request_beyond_its_range_in_a_subtree_taken_whole_fails_as_the_whole_layout`,
    `layout::tests::another_constraint_table_of_tokens_or_font_set_lays_out_the_whole_tree`,
    `layout::tests::random::layouts_against_the_layout_before_equal_whole_layouts_after_random_changes`;
    `shell::tests::each_round_lays_out_the_configured_surfaces_with_the_shells_font_set`,
    `shell::tests::rounds_lay_text_out_with_the_font_set_that_the_shell_fetched`;
    `tests/layout_visits.rs`, with `call-probes`:
    `count::a_first_layout_visits_every_box_once`,
    `count::a_round_in_which_nothing_changed_visits_only_the_root`,
    `count::a_changed_leaf_visits_the_path_to_it_and_the_roots_of_the_subtrees_beside_it`,
    `count::a_surface_of_another_width_visits_every_box_again`,
    `count::the_count_adds_up_the_surfaces_of_a_round`,
    `count::a_layout_that_fails_adds_nothing_to_the_count`,
    `count::a_second_runtime_starts_at_zero`.
21. Controls take their colours only from the design tokens: a control
    that fills a rectangle with `Color::opaque(1, 2, 3)`, a colour of no
    token, makes the drawing pass return `PaintError::Untokened` with the
    control and no display list, and so does a glyph run at a size of no
    font size token, while the three font sizes of the tokens pass; the
    colour of every kind of command that has one, a glyph run's among
    them, is checked; the check compares values, so a literal equal to a
    token's colour passes and is refused by a table in which that token
    has another value. In a round, the control of a measured leaf also draws
    glyph runs at the reduced sizes of the font size tokens, which are
    refused from any other control. Tests: `paint::tests::`
    `a_colour_outside_the_table_of_tokens_is_refused`,
    `a_glyph_run_at_a_size_outside_the_font_size_tokens_is_refused`,
    `every_kind_of_command_with_a_colour_is_checked`,
    `the_check_compares_values_not_where_they_come_from`;
    `round::tests::draw::`
    `a_measured_leaf_that_draws_glyphs_at_its_reduced_sizes_gives_a_frame`,
    `a_control_that_is_no_measured_leaf_is_refused_at_a_reduced_size`,
    `a_measured_leaf_is_refused_at_a_size_of_no_token`.
22. The drawing pass of a round draws the surfaces with a layout, in the
    order of the surfaces: the first frame of each surface is whole, and
    its controls draw from the layout of their surface, the text leaf with
    the paragraph that the layout pass laid out with the round's font set;
    a round in which nothing changed draws nothing; each later frame holds
    the whole display list, and its region is the boxes of what changed,
    after a handler of a control changed its presentation state as after a
    view was rebuilt, also where only a control's value changed and its
    layout stayed; of two surfaces with views of their own only the one that
    changed has a frame; a new size draws only the surface that has it,
    whole, and other tokens and another font set draw a surface whole, also
    when its list stays equal; a pending region alone draws only that
    region; a surface without a layout is not drawn. A
    drawing pass that fails, for a colour outside the tokens or for a
    surface whose frame would exceed the buffer limits, gives no frame,
    names the error in the record and in `Output::paint_errors`, and the
    next frame of the surface is whole, also when it is equal to the latest
    before the failure. On the headless
    backend, the frame that the first round draws is presented and read
    back as drawn, and the round that takes its release draws nothing;
    text that a round lays out and draws with the fonts that the shell
    fetched has the coverage of the pixel golden of `kosmo-text` byte for
    byte, in the colour of text. Tests: `round::tests::draw::`
    `a_frame_holds_the_whole_list_and_the_region_that_changed`,
    `only_the_surface_that_changed_has_a_frame`,
    `other_tokens_and_another_font_set_draw_the_surface_whole`,
    `a_drawing_pass_that_fails_gives_no_frame_and_is_recorded`,
    `the_frame_after_a_failed_drawing_is_whole`;
    `framework/backend-headless/tests/shell.rs`:
    `the_frame_that_a_round_draws_is_what_the_backend_reads_back`,
    `text_that_a_round_draws_has_the_coverage_of_the_golden_of_kosmo_text`.
23. A frame for a surface whose buffer is presented and not released is
    not presented, and `run_round` returns no error for it: its region
    joins the surface's pending region, 17 rectangles merge into their
    bounding rectangle, and the first round after the release draws the
    pending region, in which nothing else changed, and presents it; a
    driver that presents directly is refused with `Busy`, and once a
    presented frame emptied the pending region, nothing more is presented;
    a new size while the buffer is presented makes the next frame whole;
    a frame that fails to present, and the frames after it, join the
    pending regions of their surfaces, and the next round draws them again;
    a frame that the platform discarded is drawn again whole; a surface
    configured larger than its buffer is drawn as far as the buffer
    reaches; and the first frame after a driver presented a picture of its
    own is whole, while no round draws over that picture before something
    changes.
    Tests: `shell::tests::`
    `a_frame_for_a_presented_buffer_is_drawn_again_after_the_release`,
    `a_change_while_the_buffer_is_presented_draws_its_box_after_the_release`,
    `a_second_size_while_the_buffer_is_presented_draws_the_next_frame_whole`,
    `a_size_and_back_while_the_buffer_is_presented_draws_the_change`,
    `frames_that_fail_to_present_are_drawn_again_by_the_next_round`,
    `a_frame_presented_before_one_that_fails_is_not_pending`,
    `a_frame_for_a_presented_buffer_after_one_that_fails_is_pending`,
    `a_discarded_frame_is_drawn_again_whole`,
    `a_surface_larger_than_its_buffer_is_drawn_inside_the_buffer`,
    `the_first_frame_after_a_direct_presentation_is_whole`.
24. The groups of the drawing pass count toward the command limit of a
    round's frame: below a row, 56 chains of 63 levels, 3,529 controls and
    64 deep, whose 56 leaves draw 166 rectangles each, give one frame of
    16,354 commands, and with 167 rectangles each, 16,410 commands, which
    give no frame, `PaintError::List(ListError::TooManyCommands)` in
    `Output::paint_errors` and `too-many-commands` in the record. Test:
    `round::tests::draw::a_frame_beyond_the_command_limit_gives_no_frame_and_is_recorded`.
25. A round gives a surface a frame only when its picture changed, it has a
    pending region or it must have one. On a surface that has a frame, keeps
    its size and has no pending region, a round with only a key whose
    command the controls of the focus chain decline and the application does
    not handle rebuilds no view, leaves the layout tree as it was and gives
    no frame. Neither does a view that is rebuilt and draws the same, a
    handler that only reads its presentation state, or one that takes it
    through `Context::state_mut` and leaves it as it was. A handler that
    changes what its control draws gives a frame of what changed, also when
    it then declines the command, also when a later handler of the round
    only reads its own state, and so do a control on a command that bubbles
    to it, a control on a due timer and the region's root on a focus change,
    while a due timer whose handler only reads its state gives no frame.
    Tests: `round::tests::draw::`
    `a_key_that_no_control_handles_gives_no_frame`,
    `a_rebuilt_view_with_the_same_picture_gives_no_frame`,
    `a_handler_that_changes_no_picture_gives_no_frame`,
    `every_kind_of_handler_that_changes_the_picture_draws_what_changed`.
26. When the platform refuses a tree update, the round presents no frame:
    every frame waits in the pending region of its surface, and the next
    round pushes the whole tree with the tree information and presents
    the frame; of three surfaces, a refused update of the second leaves
    the first its tree, and the second and the third get the whole tree;
    a surface whose buffer is presented still gets its update, and when
    that update is refused, its frame waits all the same. A round of
    `Round::finish` gives no tree update and leaves the trees as they
    were, so the next round with a layout pass pushes only what changed
    since the latest update. Tests: `shell::tests::`
    `a_push_that_fails_keeps_the_frames_and_the_next_push_is_whole`,
    `a_push_that_fails_resets_its_surface_and_those_after_it_and_keeps_every_frame`,
    `a_push_while_the_buffer_is_presented_is_made_and_a_failed_one_keeps_the_frame`;
    `access::tests::a_round_without_a_layout_pass_gives_no_update_and_keeps_the_pushed_tree`.
    The other requirements of the accessibility pass, with its tests on
    the headless backend, are those of
    [accessibility](accessibility.md#requirements).
27. `UndoStack<S>` works generically for plain-text and formula states,
    merges consecutive mergeable edits within `500 ms` of injected `MonoTime`
    and splits past `500 ms`, on edit-kind changes, on atomic/selection-replacing
    edits, on cursor/selection moves, on `close_group()`, on `undo()`/`redo()`
    and on `commit()`, keeps exact depth up to `DEFAULT_UNDO_DEPTH` (100) and
    evicts the oldest entry on the 101st group, keeps states of exactly its byte
    limit together and evicts the oldest entry for one byte more, drops only the
    redo queue on `drop_redo()`, gives each step a number that it keeps through
    undo and redo and that no other step has, also after `commit()`,
    leaves stacks unchanged on failed apply or
    rejected/no-op edits, and exposes the round's injected clock via
    `Out::time()` and `Context::time()`. In 1,000 fixed-seed
    (`0x6b6f_736d_6f02_0001`) random edit sequences of up to 64 steps checked
    against an independent grouping oracle, undoing `n` groups and redoing
    `n` groups restores exact items, root, cursor and selection at every step,
    strictly increments `SourceVersion` by 1 per undo/redo step, and produces
    identical version traces across repeated runs. Tests:
    `undo::tests::defaults_and_capacity_validation`,
    `undo::tests::generic_stack_works_for_plain_text_controls_and_time_groups_via_fake_clock`,
    `undo::tests::switching_edit_kind_atomic_edits_close_group_and_backwards_clock_split_groups`,
    `undo::tests::recording_after_undo_truncates_redo_tail_and_commit_resets_stack`,
    `undo::tests::undo_and_redo_close_active_group_for_subsequent_mergeable_edits`,
    `undo::tests::depth_limit_keeps_exact_cap_and_evicts_oldest_on_overflow`,
    `undo::tests::byte_limit_keeps_exactly_what_fits_and_evicts_the_oldest_on_overflow`,
    `undo::tests::dropping_the_redo_steps_keeps_the_undo_steps_and_the_open_group`,
    `undo::tests::a_step_keeps_its_number_through_undo_and_redo_and_no_other_has_it`,
    `undo::tests::failed_apply_leaves_undo_and_redo_stacks_unchanged`;
    `tests/undo_sequences.rs`:
    `seeded_random_edit_sequences_roundtrip_undo_and_redo_deterministically`,
    `all_six_mutating_operations_and_selection_replacement_undo_and_redo`,
    `no_ops_and_rejected_edits_leave_undo_and_redo_stacks_unchanged`,
    `cursor_and_selection_moves_break_grouping_without_pushing_entries`,
    `selection_replacement_does_not_merge_with_following_same_kind_edit`,
    `consecutive_deletions_merge_within_500ms_and_split_above_500ms`,
    `fake_clock_time_window_groups_within_500ms_and_splits_above_500ms`,
    `default_depth_cap_keeps_100_groups_and_evicts_oldest_on_101st`,
    `out_and_context_expose_the_round_injected_clock`.
28. Two-level focus (`EffectiveGen`), held-key synthetic release and
    suppression, also when the application ends the holding,
    multi-page `(RegionId, Key)` restoration and fallback,
    permission-filtered focus chains, `FocusTree` true preorder and Tab order
    (`tab_index` with `Some(0)` and preorder tie-breaks, `ScopeWrap`,
    `NavPolicy`), pure-integer `i128` four-way spatial navigation (scroll
    offsets, overlap, partial clipping, symmetric ties, zero-size skipping,
    overflow, and `GenerationExhausted`), 1,000 fixed-seed (`0x6b6f_736d_6f02_0302`)
    64-step random navigation sequences via `Runtime::attach_focus_nav`, and
    keyboard reachability of all 16 framework and calculator commands pass
    deterministically. Tests: `tests/focus_nav.rs` and
    `desktop/calc/tests/focus_nav.rs`; `round::tests::`
    `a_key_whose_holding_the_application_ends_does_nothing_until_it_is_pressed_again`.
29. Bounded exhaustive interleaving of two-level focus generations across two
    surfaces (`s0` with regions `r0`/`r1`, `s1` parent `s0` with `r2`), two
    keys (`k0`/`k1`), 18 actions, up to 5 steps, and `MAX_EPOCH_BUMPS = 1`
    from two roots (`epoch=1, fg=0, rg=0` and `epoch=2, fg=u64::MAX-2,
    rg=u64::MAX-2`) explores all 1,683 reachable states and 11,466 transitions
    against an independent reference model, asserting zero stale deliveries,
    zero stuck keys, saturation safety, and byte-for-byte agreement with the
    committed vector file `framework/ui/tests/vectors/two_level_focus_exhaustive.tsv`
    (`<= 2,000,000` bytes). Test: `tests/two_level_focus_exhaustive.rs`:
    `two_level_focus_exhaustive_matches_model_and_frozen_vectors`.
30. Framework multi-surface orchestration (`SurfaceManager` positioning,
    output clamping, nested popup cascade closure, modal dialog Tab/spatial
    trapping and focus return, overlay resize clamping, `SurfaceClosed` cleanup
    of `FocusTable`/`layouts`/`drawn`/`pushed` with full redraw and full
    accessibility `TreeUpdate` on reconfigure, atomic `destroy_surface`
    cleanup, and refusing application dialogs above or parented under system
    overlays) passes across five deterministic headless event scripts (each
    replayed twice byte-identically against committed `.expected` transcripts)
    and standalone lifecycle/stacking tests. Tests:
    `framework/backend-headless/tests/focus_nav_vm.rs`:
    `vm_popup_open_position_dismiss`, `vm_nested_popup_cascade_close`,
    `vm_modal_dialog_trap_and_return`, `vm_overlay_open_reposition_close`,
    `vm_surface_closed_focus_and_redraw_cleanup`,
    `app_dialog_never_stacks_above_system_overlay`,
    `destroy_surface_drives_runtime_cleanup_atomically_and_never_returns_focus_to_destroyed_parent`.
31. Unified frame scheduling (`FrameClock`, `AnimationSpec`, `FrameTick`,
    `FrameDecision`, and `Shell::step_frame_round`) produces zero
    frame requests and zero frames when idle, advances animations strictly on
    injected `MonoTime` (byte-identical across repeated runs), coalesces
    multiple animations and pending frame requests on a surface into a single
    `Presenter::request_frame` and a single `present` per tick, skipped ones
    of the platform too, of the pixel
    at (0, 0) when nothing changed and of what changed otherwise, together
    with a region that waited, has a surface drawn whole when the clock takes
    no more animations and the pulse that would draw a change does not start,
    throttles by
    skipping intermediate ticks on `PresentationOutcome::Discarded` of a commit
    or target overruns and recovers after consecutive on-time frames that the
    application drew, never stops an animation however few ticks draw, falls back cleanly
    to unpaced virtual-clock deadlines when `Presenter::request_frame` returns
    `PlatformError::Unsupported` (such as on v1 peers), preserves byte-identical
    pixels (zero tolerance) between multi-step partial-damage retained redraws
    and fresh full-frame redraws, and records `kosmo-ui::frame_clock` and
    `kosmo-ui::request_frame` only when `call-probes` is enabled and animations
    are active. Tests: `framework/ui/src/frame_clock.rs`,
    `framework/ui/tests/frame_clock.rs`,
    `framework/ui/src/round/tests/draw.rs`,
    `framework/ui/src/shell/tests.rs`,
    `framework/backend-headless/tests/shell.rs`,
    `framework/backend-display/tests/conformance.rs`,
    `framework/sdk/tests/frame_clock_dual_backend.rs`, and
    `framework/sdk/tests/client_frame_scheduling.rs`.
32. `MenuModel`, `CommandState`, `OpenMenu`, `MenuTarget`, `KeyMapProfile`
    (`HOST_KEY_MAP` / `DEVICE_KEY_MAP` sharing one exact `CommandId` set with
    static conflict checking via `check_table`), scroll commands
    (`SCROLL_UP`/`SCROLL_DOWN`/`SCROLL_PAGE_UP`/`SCROLL_PAGE_DOWN`), the
    commands that extend a selection, select the line and go to an end or a hole
    of it,
    `MENU_NAV_BINDINGS`, `ModalFocusTrap`, sealed `SystemDialogCap`
    overlay-only minting, and per-surface `App::surface_view` trees pass
    deterministically, including 8 frozen command-state snapshots in
    `framework/ui/tests/data/command-states/` verified twice byte-identically
    with zero orphan files. The reason of a disabled command leaves its label as
    it is, ends its snapshot line only while the command is disabled, and is
    kept but not shown once the command is enabled again. Tests: `framework/ui/tests/menu_model.rs`,
    `framework/ui/tests/key_map.rs`, `framework/ui/src/surfaces.rs`, and
    `framework/ui/src/round.rs`.
33. Single-line `TextModel<B, G>` (generic over `TextBuffer` and
    `GraphemeSegmenter`, grapheme-aligned UTF-8 byte offsets, single-line
    filter dropping `U+000A`/`U+000B`/`U+000C`/`U+000D`/`U+0085`/`U+2028`/
    `U+2029` while keeping `U+0009`, and time-grouped local undo/redo via
    `UndoStack`), `CommandPaletteModel` / `OpenPalette` / `PaletteMatch` /
    `PaletteNavOutcome` / `score_command` (case-folded subsequence filtering,
    `(query, label)`-only scoring, which ignores the reason of a disabled
    command, with `CommandId` tie-breaking, the commands of
    `CommandPaletteModel::with_last` behind all other matches, and
    `MenuTarget`-checked execution with `kosmo-ui::palette_execute`),
    `OPEN_COMMAND_PALETTE` (`Ctrl+P` Host / `Alt+P` Device),
    `PALETTE_NAV_BINDINGS`, `TOGGLE_HIGH_CONTRAST` / `CYCLE_FONT_TIER` with
    `App::appearance` driving `Tokens::for_appearance`
    (`kosmo-ui::appearance_switch`), `Context::request_frame` forwarding
    `TimerTable` caret-blink ticks (`kosmo-ui::timer_fire`) into `FrameClock`
    one-shot pulses with zero idle frames after `FocusOut`, `Catalog::format`
    (`kosmo-ui::l10n_format`), and synthetic AccessKit `Role::TextRun`
    emission (`TextRunA11y`) pass deterministically across fixed-seed random
    edit sequences and property checks. Tests:
    `framework/ui/tests/text_model.rs`, `framework/ui/tests/palette_model.rs`,
    and `framework/ui/tests/frame_clock.rs`.
34. A key handler sees the content and the boxes of its measured leaf from
    the last layout, and none while they may be out of date: after the
    message of an earlier key, in a round that starts with the view marked to
    be rebuilt, after a round without a layout pass, and without a layout.
    Receipts, reports, timers, focus changes and keys without a message do
    not count. Tests: `round::tests::defer::`
    `a_key_sees_the_boxes_of_the_last_layout_and_its_record_has_no_line_of_a_wait`,
    `only_the_message_of_an_earlier_key_puts_the_boxes_out_of_date`,
    `a_receipt_does_not_put_the_boxes_out_of_date`,
    `the_messages_of_focus_changes_and_timers_leave_the_boxes_as_they_are`,
    `after_a_round_without_a_layout_pass_a_key_waits_for_the_next_one`,
    `a_new_key_after_a_change_of_the_driver_waits_for_the_new_view`.
35. A key that a control puts off waits with the keys behind it, those of
    other surfaces included, and comes first in the next round, which is due
    at once. What it had output is discarded, a changed presentation state
    and a requested frame are not. A key that has waited and comes first is
    decided, as not handled by the control that would put it off again,
    except in rounds that start with the view marked. Random keys given in
    batches, whose parts also come while keys wait, end in the same model
    and outcomes as keys given one in each round. Tests:
    `round::tests::defer::`
    `a_key_behind_a_change_waits_one_round_and_sees_the_new_content`,
    `keys_that_wait_come_before_new_ones_and_keep_their_order`,
    `a_new_key_behind_a_key_that_has_waited_waits_for_its_own_boxes`,
    `without_a_layout_a_key_waits_once_and_then_goes_on_as_not_handled`,
    `without_a_layout_each_round_decides_the_first_key_that_waits`,
    `a_focus_command_that_may_not_wait_again_reaches_the_default_navigation`,
    `a_key_that_waits_sees_what_the_driver_changed_between_the_rounds`,
    `a_key_waits_in_every_round_that_starts_with_the_view_marked`,
    `while_a_key_waits_the_next_deadline_is_the_time_of_the_round`,
    `what_a_handler_outputs_before_it_puts_the_key_off_is_discarded`,
    `a_changed_state_and_a_requested_frame_stay_when_the_key_is_put_off`,
    `a_control_above_the_focused_one_puts_a_key_off`,
    `putting_off_a_focus_change_or_a_timer_does_nothing`,
    `a_key_of_another_surface_waits_behind_and_sees_the_boxes_of_its_own`,
    `the_repeat_and_the_release_of_a_key_that_waits_stay_behind_its_press`,
    `a_batch_of_random_keys_ends_like_one_key_in_each_round`. A key that comes
    when the layouts were dropped for their bytes waits in the same way:
    `a_key_waits_for_layouts_that_were_dropped_for_their_bytes`,
    `the_focus_moves_to_a_side_when_the_layouts_were_dropped`;
    `shell::tests::a_key_that_waits_for_the_next_round_does_not_block_its_wait`.
36. A waiting key keeps its focus stamp and the region generation of the
    round that took it, and is dropped and counted when the focus left, the
    region advanced or the surface closed or was lost meanwhile. Tests:
    `round::tests::defer::`
    `a_key_that_waits_is_dropped_when_the_focus_left_meanwhile`,
    `a_key_that_waits_is_dropped_when_the_region_advanced_meanwhile`,
    `a_key_that_waits_is_dropped_when_its_surface_closed_or_was_lost_meanwhile`.
    A handler without a measured leaf learns from `Context::is_outdated` when a
    leaf would have no boxes, and from `Context::messages` what the earlier keys of
    the round have output:
    `a_handler_learns_whether_the_boxes_may_be_out_of_date`.
37. What is kept between rounds is counted by class: a new glyph counts one mask
    with its pixels, a new control one box and what it draws, in both the layout
    and the drawing, a step of a text the texts before and after it, and a
    surface that is closed nothing. The steps of a text and the layouts stay
    within their bytes; dropped layouts are made again with the same drawing, and
    a picture that a driver showed stays, and a change that waits for a tick
    waits, also when the latest drawing was dropped.
    The table of the places that keep something is the same as the one that the
    source gives, and a new place without a line is found. Tests:
    `tests/cache_readings.rs`:
    `a_new_glyph_counts_one_entry_and_the_pixels_of_its_mask`,
    `a_new_control_counts_one_box_and_what_it_draws`,
    `a_step_of_a_text_counts_its_text_before_and_after`,
    `a_closed_surface_counts_nothing`,
    `the_steps_of_a_text_stay_within_their_bytes`,
    `layouts_beyond_the_limit_are_dropped_and_made_again_with_the_same_drawing`,
    `the_table_of_stores_names_every_place_in_the_source_that_keeps_something`,
    `a_new_store_in_the_source_is_not_in_the_table`; `round::tests::layout::`
    `layouts_that_are_discarded_are_gone_until_the_round_lays_out`;
    `round::tests::draw::`
    `a_pending_region_is_drawn_together_with_a_change_that_waits_for_a_tick`,
    `a_leaf_with_other_content_in_the_same_box_is_drawn_again`;
    `shell::tests::the_first_frame_after_a_direct_presentation_is_whole`.
38. The last glyph of a text that fits in its box is drawn whole, although it
    reaches beyond the box: five errors and ten states, as a child of a flex
    container and in a scroll view that is one, have at the four font sizes the
    same pixels as in a box as wide as the window. With the clip at the box five of
    them differ. A text that does not fit is cut at its box, and when only the
    pixels behind the box are drawn again, they are what they were. Tests:
    `kosmo-math-controls` `tests/text_edges.rs`:
    `a_line_of_text_is_whole_in_a_box_of_its_width_at_every_font_size`,
    `a_clip_at_the_box_would_dim_the_last_glyph`,
    `a_text_that_does_not_fit_is_cut_at_its_box`,
    `the_pixels_behind_the_box_are_drawn_again_alone`; `layout::tests::`
    `a_text_reaches_half_an_em_out_of_the_boxes_that_end_where_it_ends`,
    `a_text_that_does_not_fit_or_is_not_in_view_is_cut`,
    `a_box_that_is_wider_than_its_text_reaches_out_by_less`,
    `a_box_that_ends_before_a_box_in_it_does_lets_no_text_out`; `paint::tests::`
    `the_end_of_a_text_is_drawn_when_only_what_is_behind_its_box_is_damaged`,
    `a_text_that_starts_inside_a_pixel_is_drawn_up_to_a_whole_pixel`,
    `a_text_that_is_scrolled_by_a_part_of_a_pixel_is_drawn_up_to_a_whole_pixel`,
    `a_text_does_not_widen_what_the_box_around_it_draws_itself`.
