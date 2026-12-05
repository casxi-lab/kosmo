# Focus routing

The library `kosmo-focus` in the `display/` workspace is the focus core of
kosmo's display server, one of the pure cores of its trusted core. It keeps
which view holds focus, the focus generation, the keys that the holder has
pressed, the foreground session and the reserved key table. It routes the
key events that the key map engine delivers: each goes only to the holder,
with the epoch of the server and the current generation, or to no view.
When focus moves, it releases the keys that the leaving view had pressed
and gives `Leave` and `Enter`. It looks up each device record in the
reserved key table before the key map engine sees it, and takes the press
of the stop key at once as one short press, which gives a decision to stop
the jobs of the foreground session.

It decides neither which view holds focus nor which session is in the
foreground: the window policy decides both (and a request that keeps to
the rules below can also move focus), and the focus core carries out
each decision or request that keeps to the rules of generations and
releases and rejects the others, leaving its state unchanged. It does not resolve key
meanings, keep modifiers and layers or time repeats and long presses: the
key map engine of the server does, and delivers its key events to the core.
It sends no stop request and counts nothing: its stop decision is a plain
value, and its rejections are values too.

In the display server, which is planned, the outer layer of the trusted
core will register each session and view as clients set them up, turn each
decision of the window policy, each request, each delivered key event and
each device record into an input of the focus core, and pass on the outputs
that come back: events to the clients, stop decisions through the
[stop-request port](../../architecture.md#stop-request-port), global key
reports to the window policy and the records that miss the reserved key
table to the key map engine. It will count the rejections, the dropped key
events and the presses of the stop key without a foreground session. So far
tests drive the library directly. The crate is pure core: `no_std` with
`alloc`, without unsafe code, build script, interior mutability or external
dependencies. It depends only on the shared types `kosmo-types`, for the
epoch, the focus generation, HID usages, key events and device records, and
on no other core; the keys of its sessions and views are its own types. It
reads no clock, sets no timer, takes no random numbers, uses no floating
point and only ordered collections, and it is not published. The design
rules that it follows are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[sessions, roles and placement](../../architecture.md#sessions-roles-and-placement),
[epoch and focus generation](../../architecture.md#epoch-and-focus-generation),
[pure-core rules](../../architecture.md#pure-core-rules),
[key maps](../../architecture.md#key-maps) and
[stop key](../../architecture.md#stop-key) sections of the architecture.

## Using it

`Focus::new` builds a core from the epoch of the server, the generation it
starts at, the reserved key table and its `Limits`. `Focus::step` is the
only function that changes it: it takes one `Input` and returns an
`Outcome`, which is `Accepted` with the list of outputs of the step, in
order, `Dropped` with the reason why a delivered key event goes nowhere, or
`Rejected` with the reason why an input breaks a rule. The queries take
`&self`. This is the example of the documentation of `Focus`, which
`cargo test` runs:

```rust
use kosmo_focus::{
    Focus, Input, Limits, Outcome, Output, ReservedKey, ReservedKind, SessionKey, Stamp,
    StopDecision, StopScope, ViewKey,
};
use kosmo_types::{Epoch, FocusGen, HidUsage, InputRecord, KeyState, MonoTime, RecordBody};

let f12 = HidUsage::new(0x07, 0x45);
let reserved = [ReservedKey { usage: f12, kind: ReservedKind::Stop }];
let limits = Limits { sessions: 4, views: 8, pressed_keys: 8 };
let mut focus = Focus::new(Epoch::new(1), FocusGen::new(0), &reserved, limits).unwrap();
let (session, view) = (SessionKey::new(1), ViewKey::new(1));
assert_eq!(focus.step(Input::RegisterSession { session }), Outcome::Accepted(vec![]));
assert_eq!(focus.step(Input::RegisterView { view, session }), Outcome::Accepted(vec![]));

// The window policy gives focus to the view.
let stamp = Stamp { epoch: Epoch::new(1), generation: FocusGen::new(1) };
let enter = Output::Enter { view, stamp };
assert_eq!(focus.step(Input::FocusDecision { view: Some(view) }), Outcome::Accepted(vec![enter]));

// The stop key's press stops the foreground session's jobs.
let _ = focus.step(Input::ForegroundDecision { session: Some(session) });
let body = RecordBody::Key { usage: f12, state: KeyState::Press };
let press = InputRecord { time: MonoTime::ZERO, body };
let stop = StopDecision { session, scope: StopScope::FocusedJobs };
assert_eq!(focus.step(Input::Record(press)), Outcome::Accepted(vec![Output::Stop(stop)]));
```

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-focus
```

## Inputs and outputs

An `Input` is one of nine plain values:

| Input | What it carries |
| --- | --- |
| `RegisterSession { session }` | A client session was set up |
| `RegisterView { view, session }` | A client created a view in an open session |
| `DestroyView { view }` | A client destroyed a view |
| `CloseSession { session }` | A session closed, with all its views |
| `FocusDecision { view }` | The window policy's decision on the holder of focus: a view, or `None` for no view |
| `ForegroundDecision { session }` | The window policy's decision on the foreground session: a session, or `None` for no session |
| `FocusRequest { session, view, generation }` | A session's request to move focus to a view, carrying the input generation that it last saw |
| `Key(event)` | A key event that the key map engine delivers for the holder, with its physical usage and its meaning resolved |
| `Record(record)` | A device record, which the core only looks up in the reserved key table |

An accepted input gives a list of `Output` values, possibly empty:

| Output | Meaning |
| --- | --- |
| `SyntheticRelease { view, stamp, usage }` | A release that the server makes up for the key `usage`, which `view` had pressed when focus left it, with the stamp from before the change |
| `Leave { view, stamp }` | Focus leaves `view`, with the stamp from before the change |
| `Enter { view, stamp }` | Focus enters `view`, with the stamp after the change |
| `Key { view, stamp, event }` | The delivered key event, unchanged, for the holder, with the current stamp |
| `Stop(StopDecision { session, scope })` | The press of a stop key: the decision to stop the jobs in focus of the foreground session |
| `NoForeground` | The press of a stop key while there is no foreground session |
| `GlobalKey { usage, state }` | The press or release of a system key, for the window policy |
| `NotReserved` | The device record misses the reserved key table and is for the key map engine |

A `Stamp` holds the epoch and the focus generation; the outer layer writes it
into the outer stamp of `Enter`, `Leave` and `Key`, with the protocol's
identifier of the view. A step gives at most two outputs more than the limit
of pressed keys: the synthetic releases of a change, its `Leave` and its
`Enter`.

## Focus, the epoch and the generation

One view holds focus, or none; `holder` returns it and `holder_session` its
session. A new core has no holder.

The epoch identifies the instance of the display server. It is the first
argument of `Focus::new`, at least 1, and never changes while the core
lives; `epoch` returns it. The focus generation, a `FocusGen`, starts at the
second argument of `Focus::new`, which is 0 for a server; tests start at
other values, such as `u64::MAX - 2`. `generation` returns it, and `stamp`
the epoch with the current generation. Every synthetic release, `Leave`,
`Enter` and `Key` carries the epoch and the generation at the time it is
given: the releases and `Leave` of a change the generation from before it,
`Enter` the generation after it.

Each change of holder, to none included, adds exactly 1 to the generation;
an input that leaves the holder as it is leaves the generation as it is.
The generation never wraps:

- A change by the holder's disappearance always takes place.
- Any other change takes place only when the generation after it is below
  `u64::MAX`, and is otherwise rejected with `GenerationExhausted`, with
  the holder and the generation unchanged.

So the generation reaches `u64::MAX` only when the holder disappears, and
then no view holds focus. From then on every change to a view is rejected,
and focus never changes again until the server starts again with a new
epoch. A core built at `u64::MAX` never gives focus.

## Changes of focus

Focus changes for four reasons, which reach the core as three kinds of
input:

1. User input: the server reports a global key to the window policy, which
   decides, so the change reaches the core as a decision of the policy.
2. A decision of the window policy, `FocusDecision`. A decision for a view
   that is not registered is rejected with `UnknownView`. A decision for
   the view that holds focus, or for none while no view holds it, is
   accepted without outputs and changes nothing. Any other decision is a
   change.
3. The disappearance of the holder: `DestroyView` of the holder's view, or
   `CloseSession` of its session, makes the holder none, with the releases
   and `Leave` of a change. The step's releases and `Leave` are the core's
   part; the outer layer then reports the disappearance to the window
   policy, among the messages that the
   [window policy module](../../architecture.md#window-policy-module)
   lists, and the policy may name a new holder by a decision.
   Destroying another view or closing another session leaves focus as it
   is.
4. A request that carries a recent input generation, `FocusRequest`. Its
   checks, in the order in which they give the reason of a rejection:
   1. the session that asks holds focus: the holder is one of its views
      (`RequesterNotFocused`);
   2. the request carries the current generation (`GenerationNotCurrent`);
   3. the target view is registered (`UnknownView`);
   4. the target is not the view that holds focus (`TargetIsHolder`);
   5. the change keeps to the rule of the generation
      (`GenerationExhausted`).

   The target may be a view of the same session or of another. Protocol v0
   has no such request for applications; if the shell extension defines one,
   it reaches the core as this input, under the same rules of generations
   and releases.

No other input changes the holder.

## Release on leaving

A change first gives a `SyntheticRelease` for each key that the leaving
holder has pressed, in ascending order of usage, by page and then by the
usage on the page, then `Leave` for the leaving holder, both with the stamp
from before the change, and then `Enter` for the new holder with the stamp
after it. There is no `Enter` when the new holder is none, and no release
and no `Leave` when the old holder was none. The pressed keys are then
none.

The core keeps only the usages of pressed keys, so a synthetic release
carries only its usage: the outer layer completes it as a key event, a
release marked `synthetic`, with the meaning and modifiers that the key map
engine keeps and the time at which the outer layer handles the change. The
disappearance of the holder gives the releases and
`Leave` too; a client drops the events of a view that it has destroyed, as
the [messages](../../architecture.md#messages) of protocol v0 state.

## Delivered key events

`Key(event)` takes a key event that the key map engine delivers. Its
checks, in the order in which they give the reason of a drop or a
rejection:

1. the usage is not in the reserved key table (dropped, `Reserved`);
2. a view holds focus (dropped, `NoHolder`);
3. a `Press` is of a key that the holder has not pressed (dropped,
   `AlreadyPressed`), and the holder has fewer keys pressed than the limit
   `Limits::pressed_keys` (rejected, `PressedKeysFull`);
4. a `Release`, `Repeat` or `LongPress`, and any action that a later
   version of the shared types adds, is of a key that the holder has
   pressed (dropped, `NotPressed`).

An event that passes the checks gives one `Key` output for the holder, with
the current stamp and the event unchanged: its meaning, modifiers, time and
`synthetic` flag as the engine delivered them. A press adds its key to the
pressed keys, a release removes it, and a repeat or a long press leaves them
as they are; `pressed_keys` lists them in ascending order of usage and
`is_pressed` asks about one. So a key event goes only to the view that holds
focus when it arrives, with the stamp of that moment; no event carries the
stamp of a holder that focus has left; and the release, repeats and long
press of a key pressed before a change never reach the new holder, while a
new press of the key does. The core neither reads the time of an event nor
looks at its `synthetic` flag: a release that the engine synthesizes after
a loss of records is delivered like any other release of a key that the
holder has pressed.

## The foreground session

The foreground session is the target of the stop key's short press. It is
an item of its own: only `ForegroundDecision` sets it, to an open session or
to none, and a decision for a session that is not open is rejected with
`UnknownSession`. It needs no view, it becomes none when its session
closes, and changes of focus leave it as it is. `foreground` returns it.
With the first window policy, it differs from the session of the holder
only while focus is on one of the shell's views, such as the switcher.

## The reserved key table

The reserved key table lists the stop key and other system keys, such as
switch and home, by their physical usage, each as a `ReservedKey` with its
`ReservedKind`, `Stop` or `System`. It is given when the core is built and
never changes: no input adds, removes or changes an entry, so no client can
register, grab or change a reserved key. On the device its entries will
come from the reserved keys that krepi's input device services register,
on a host from the server's configuration. A table may be empty, and it may
list several stop keys. `reserved` and `reserved_keys` read it.

`Record(record)` looks up a device record in the table before the key map
engine sees it. It is never rejected, never changes the core and ignores
the time of the record:

- the press of a stop key gives the stop decision described in the next
  section, and its release gives nothing;
- the press and the release of a system key give one `GlobalKey` each,
  which the outer layer reports to the window policy;
- a key of any other usage, and a record that is not a key, such as the end
  of a packet or the mark of a loss, gives `NotReserved`: the record is for
  the key map engine.

The lookup does not depend on which view holds focus. Records never reach a
view, never enter the pressed keys and never change the generation. Since
the records of reserved keys never reach the key map engine, a delivered
key event with a reserved usage comes only from a fault of the engine, and
the core drops it with `Reserved`.

## The stop key's short press

This is the server's part of the [stop key](../../architecture.md#stop-key):

- The press is judged at the `Press` record. Each press record of a stop
  key is one short press, taken at once: it gives exactly one output,
  `Stop`, a `StopDecision` for the foreground session with the scope
  `StopScope::FocusedJobs`, its jobs in focus. The decision is a plain
  value; the outer layer turns it into a request through the stop-request
  port at the same step.
- How long the key is held does not matter. The core has no clock, no
  timer and no input of time other than the times inside key events and
  records, which it passes on or ignores, so it never recognizes a long
  press of a reserved key; that belongs to krepi's input driver. A key held
  far beyond any long press still gives only the one decision of its press.
- A release record gives nothing and withdraws nothing.
- Two short presses in a row give two decisions, which the core does not
  merge, and a second press without a release between is a new press and
  gives another decision.
- Without a foreground session, the press gives no decision, only
  `NoForeground`, which the outer layer counts.
- The core has no input for the state query that follows a loss of records,
  so a stop key that a query shows pressed gives no decision.

## Sessions, views and their keys

Sessions and views have keys of this crate's own types, `SessionKey` and
`ViewKey`, each a newtype of `u64`, which the outer layer allocates. The
outer layer gives the focus core the facts about views and session closes
that it gives the view tree, and also registers each session when it is
set up; unlike the view tree, the focus core rejects a view of a session
that is not open and the close of such a session. Within one core, which
lives as long as one
epoch of the display server, a key names one object and is never used for
another, and keys only grow: a registration is accepted only with a key
greater than every key of its kind registered before, so a destroyed view
and a closed session never come back. A rejected registration does not
count as using its key.

The checks of each input, in the order in which they give the reason of a
rejection:

- `RegisterSession { session }`: the key is greater than every session key
  registered before (`SessionKeyNotGreater`); the core has fewer open
  sessions than `Limits::sessions` (`SessionsFull`).
- `RegisterView { view, session }`: the key is greater than every view key
  registered before (`ViewKeyNotGreater`); the session is open
  (`UnknownSession`); the core has fewer views than `Limits::views`
  (`ViewsFull`).
- `DestroyView { view }`: the view is registered (`UnknownView`).
- `CloseSession { session }`: the session is open (`UnknownSession`). Its
  views go with it, and the foreground session becomes none if it was this
  one.

A destroyed view and a closed session free their room. `views`,
`view_session`, `sessions` and `is_open` read the registered views with
their sessions and the open sessions.

## Rejections and dropped key events

`step` returns an `Outcome`, which must be used. Each input is checked in
full before anything changes, so a rejected input and a dropped key event
leave the core exactly as it was, and a device record never changes it.
`Focus` is `Clone`, `Eq` and `Ord`, so a test compares the core after such
a step with a copy taken before it, and a search over its states tells
them apart. The core keeps no counts: the outer layer counts the
rejections, the dropped key events and the `NoForeground` outputs that it
gets back.

| Reason | Outcome | Input | When |
| --- | --- | --- | --- |
| `SessionKeyNotGreater` | Rejected | `RegisterSession` | The key is not greater than every session key registered before |
| `SessionsFull` | Rejected | `RegisterSession` | The core already holds as many open sessions as its limit allows |
| `ViewKeyNotGreater` | Rejected | `RegisterView` | The key is not greater than every view key registered before |
| `ViewsFull` | Rejected | `RegisterView` | The core already holds as many views as its limit allows |
| `UnknownSession` | Rejected | `RegisterView`, `CloseSession`, `ForegroundDecision` | The session is not open: it never registered, or it has closed |
| `UnknownView` | Rejected | `DestroyView`, `FocusDecision`, `FocusRequest` | The view is not registered: it never was, or it has been destroyed or its session closed |
| `RequesterNotFocused` | Rejected | `FocusRequest` | No view holds focus, or the holder belongs to another session |
| `GenerationNotCurrent` | Rejected | `FocusRequest` | The generation of the request is not the current one |
| `TargetIsHolder` | Rejected | `FocusRequest` | The request names the view that holds focus |
| `GenerationExhausted` | Rejected | `FocusDecision`, `FocusRequest` | The change would make the generation `u64::MAX`, or the generation is `u64::MAX` already |
| `PressedKeysFull` | Rejected | `Key` | A press of a new key while the holder has as many keys pressed as the limit allows |
| `Reserved` | Dropped | `Key` | The usage is in the reserved key table |
| `NoHolder` | Dropped | `Key` | No view holds focus |
| `AlreadyPressed` | Dropped | `Key` | A press of a key that the holder has pressed already |
| `NotPressed` | Dropped | `Key` | A release, repeat or long press of a key that the holder has not pressed |

When an input breaks several rules, the reason is the one of the first
check, in the orders that the sections above list.

## Building a core and its bounds

`Focus::new(epoch, generation, reserved, limits)` takes the epoch, the
starting generation, the reserved key table, a slice of `ReservedKey`, and
the `Limits`: `sessions`, the most sessions registered and open at once,
`views`, the most views registered at once over all sessions, and
`pressed_keys`, the most keys that the holder has pressed at once. It
returns a core with no holder, no foreground session, no session and no
view, or the first problem of its arguments, as a `ConfigError`, in this
order:

- `ZeroEpoch`: the epoch is 0, which is no epoch;
- `DuplicateReservedKey` with the usage of the first entry in the table
  that repeats an earlier one;
- `ZeroLimit`: a limit is 0, which would refuse every session, every view or
  every press.

`epoch`, `limits` and `reserved_keys` read what the core was built with.
Besides that, the core keeps the holder, the generation, the pressed keys,
the foreground session, the open sessions, the registered views with their
sessions, and the greatest session and view keys registered so far: no
counters, no clock and no history. No collection grows beyond the limits
and the table, and the work of a step is bounded by them. Building a core
reserves no room, so the largest limits, `usize::MAX`, are accepted. The
same inputs always give the same outcomes and the same core, and no input
makes the core panic: its arithmetic is checked, and it neither unwraps a
value that comes from an input nor indexes out of bounds.

## The bounded exhaustive test

The test target `exhaustive`, in `tests/exhaustive/`, steps the core
through every input sequence of up to six steps of a small scope, from two
roots, and checks every step against the rules and against a reference
model. Its scope is in named constants of `tests/exhaustive/main.rs`:

| Constant | Value | Meaning |
| --- | --- | --- |
| `SESSIONS` | 2 | The client sessions `s0` and `s1`, each with one application view, `v0` and `v1`; the view `v<i>` belongs to the session `s<i>`, and both have the key `i` |
| `KEYS` | 2 | The ordinary keys `k0`, the usage `0x07:0x04` (A), and `k1`, the usage `0x07:0x05` (B) |
| `STEPS` | 6 | The length of the longest input sequence |
| `ACTION_COUNT` | 30 | The number of actions: 2 × `SESSIONS`² + 4 × `SESSIONS` + 4 × `KEYS` + 6 |
| `STOP` | `0x07:0x45` (F12) | The stop key `stop` |
| `SYSTEM` | `0x07:0x4a` (Home) | The system key `sys`, the other entry of the reserved key table |
| `LIMITS` | 2 sessions, 2 views, 2 pressed keys | As many sessions and views as the scope has, and as many pressed keys as there are ordinary keys, so no action reaches a limit |
| `ROOTS` | A: epoch 1, generation 0; B: epoch 2, generation `u64::MAX - 2` | The two roots |
| `STATES`, `ALL_STATES` | 394 and 103; 497 | The states reached from each root and from both, the roots included |
| `TRANSITIONS`, `ALL_TRANSITIONS` | 9,090 and 3,090; 12,180 | The transitions walked from each root and from both |
| `EQUIVALENT_SEQUENCES` | 1,458,000,000 | The sequences of six actions from both roots, 2 × 30⁶ |

Each root is reached through the public interface: `Focus::new` with the
root's epoch and generation, the reserved key table of `stop` and `sys` and
the limits, and then the registrations of `s0`, `s1`, `v0` of `s0` and `v1`
of `s1`, which the core accepts without outputs. At both roots no view
holds focus, there is no foreground session and no key is pressed. Root A
is the start of a server. From root B a decision may still change the
holder once, a second change by a decision is rejected, and the
disappearance of the holder takes the generation to `u64::MAX`, after which
focus never changes.

The thirty actions, in their fixed order, with the tokens that the vectors
use:

1. the window policy's decision for `v0`, for `v1` and for none:
   `focus:v0`, `focus:v1`, `focus:none`;
2. its decision on the foreground session for `s0`, for `s1` and for none:
   `foreground:s0`, `foreground:s1`, `foreground:none`;
3. the request of each session for each view, carrying the current
   generation or another one (the one before it, or 1 when the current
   generation is 0, which no request reaches since no view holds focus at
   generation 0): `request:s0:v0:current`,
   `request:s0:v0:old`, `request:s0:v1:current`, `request:s0:v1:old`, and
   the same four for `s1`;
4. the destruction of each view: `destroy:v0`, `destroy:v1`;
5. the close of each session: `close:s0`, `close:s1`;
6. the delivered press, release, repeat and long press of each ordinary
   key, with the character `a` or `b` as its meaning, no modifiers, the
   time 0 and not synthetic: `key:k0:press`, `key:k0:release`,
   `key:k0:repeat`, `key:k0:long-press`, and the same four for `k1`;
7. the press and release records of the stop key, at the time 0:
   `record:stop:press`, `record:stop:release`;
8. the press and release records of the system key: `record:sys:press`,
   `record:sys:release`.

The exploration goes breadth first. Every state reached in fewer than six
steps takes each of the thirty actions once, on a copy of the core, and a
successor joins the next layer unless the core equals a state reached
before; states are compared as whole values of the core, with its derived
`Eq` and `Ord`, which is why the core keeps no counts. So the transitions
walked are exactly those of every sequence of up to six actions from the
two roots, of which there are 1,458,000,000 of six actions.

At every step the test checks these rules, each a function of
`tests/exhaustive/main.rs`:

- `rejections_change_nothing`: a rejected input or a dropped key event
  leaves the core as it was, and a step gives at most two outputs more than
  the limit of pressed keys;
- `focus_changes_only_for_its_causes`: the holder changes only for an
  accepted decision of the policy, an accepted request or the disappearance
  of the holder, and when the holder's view goes or its session closes, the
  holder becomes none;
- `each_change_adds_one_to_the_generation`: the generation grows by
  exactly 1 when the holder changes and otherwise stays; only the
  disappearance of the holder uses `u64::MAX`, after which the holder is
  none and never changes;
- `a_change_releases_the_keys_of_the_leaving_view`: a change gives exactly
  one synthetic release with the old stamp for each key that the leaving
  holder has pressed, in ascending order of usage, then `Leave` with the old
  stamp and then `Enter` with the new stamp, and no key is then pressed;
- `key_events_reach_only_the_holder`: a key event goes only to the holder,
  with the current epoch and generation and the input's event, and a
  release, repeat or long press only for a key that the holder has
  pressed; only the releases and `Leave` of a change carry the old stamp;
- `at_most_one_key_event`: each input gives at most one key event;
- `no_key_stays_stuck`: each press that a view receives at a generation has
  exactly one release, delivered or synthetic, or is still among the
  pressed keys, by induction over the steps from the roots, where no key is
  pressed;
- `reserved_keys_never_reach_a_view`: the records of reserved keys change
  nothing and give no event for a view; the press record of the stop key
  gives exactly one stop decision for the foreground session, or exactly
  one `NoForeground` when there is none, its release nothing, and the
  records of the system key one global key report each; no other input
  gives these outputs.

It then compares the step with the reference model of
`tests/exhaustive/model.rs`, which keeps a small state of its own and is
written from the rules, not from the core's code: the kind of outcome, the
reason, the outputs and the observable state, which is the holder, the
generation, the pressed keys and the foreground session, are equal, and the
core reaches a state reached before exactly when the model does. A
violation fails with the path of actions that reaches it.

| Root | States, the root included | Transitions | Violations |
| --- | --- | --- | --- |
| A | 394 | 9,090 | 0 |
| B | 103 | 3,090 | 0 |
| Both | 497 | 12,180 | 0 |

From root A, 303 states are reached in fewer than six steps and take all
thirty actions; from root B every state is reached within five steps, so
every one takes them. The test uses no threads and no clock. Its other
tests pin the scope and the order of the actions, replay the path of each
state from a new root, explore each root twice and compare, check that the
first transition that reaches a state ends its path, and compare the
vectors with the file.

### The frozen vectors

`display/focus/tests/vectors/exhaustive.tsv` holds the vectors of the
exhaustive run: one row for each transition, so that the run can be
replayed and compared without the Rust code. The file has 12,181 lines, the
header and 12,180 rows, 9,090 of root A and 3,090 of root B, and 854,977
bytes. Its SHA-256 is:

```text
301aebfd8681c1899950fb650602e07f1560656dc8884e929957d24bfce11d25
```

The file is UTF-8 text, so far all ASCII, with LF line ends and no
comments. The first line is the header, and each further line is a
transition, with seven columns separated by tabs:

- `id`: the number of the row among the transitions, from 1 through the
  whole file;
- `root`: the root, `A` or `B`;
- `from`: the number of the state that the transition starts from, within
  its root, the root being 0;
- `input`: the token of the action;
- `outputs`: the tokens of the outcome;
- `to`: the number of the state that the transition reaches;
- `observed`: the observable state that it reaches, read through the
  queries of the core: the holder, the generation, the pressed keys and the
  foreground session.

The rows of root A come first, then those of root B; within a root they go
by `from` and, for one `from`, in the fixed order of the actions. The
grammar of the file, in ABNF (RFC 5234; `TAB = %x09`, and quoted strings
are case-sensitive as with RFC 7405's `%s`):

```text
file       = header LF *(row LF)
header     = "id" TAB "root" TAB "from" TAB "input" TAB "outputs" TAB "to" TAB "observed"
row        = id TAB root TAB from TAB input TAB outputs TAB to TAB observed
id         = number
root       = "A" / "B"
from       = number
to         = number
number     = "0" / %x31-39 *DIGIT            ; decimal, at most u64::MAX
TAB        = %x09

input      = "focus:" (view / "none")
           / "foreground:" (session / "none")
           / "request:" session ":" view ":" ("current" / "old")
           / "destroy:" view
           / "close:" session
           / "key:" ordinary ":" action
           / "record:" reserved ":" edge

outputs    = "-"                             ; accepted, no outputs
           / "rejected:" rejection           ; rejected, core unchanged
           / "dropped:" drop                 ; dropped key event, core unchanged
           / output *(";" output)            ; accepted, outputs in order

output     = "synthetic-release:" view ":" key ":" stamp
           / "leave:" view ":" stamp
           / "enter:" view ":" stamp
           / "key:" view ":" key ":" action ":" stamp
           / "stop:" session ":focused-jobs"
           / "no-foreground"
           / "global-key:" key ":" edge
           / "not-reserved"
stamp      = number "/" number               ; epoch "/" generation

observed   = holder ":" number ":" pressed ":" foreground
holder     = view / "none"
pressed    = "none" / key *("+" key)         ; ascending order of usage
foreground = session / "none"

view       = "v0" / "v1"
session    = "s0" / "s1"
ordinary   = "k0" / "k1"
reserved   = "stop" / "sys"
key        = ordinary / reserved
action     = "press" / "release" / "repeat" / "long-press"
edge       = "press" / "release"
rejection  = "session-key-not-greater" / "sessions-full"
           / "view-key-not-greater" / "views-full" / "unknown-session"
           / "unknown-view" / "requester-not-focused"
           / "generation-not-current" / "target-is-holder"
           / "generation-exhausted" / "pressed-keys-full"
drop       = "reserved" / "no-holder" / "already-pressed" / "not-pressed"
```

The names mean:

- `v<i>` is the view key `i` and `s<i>` the session key `i`; `k0`, `k1`,
  `stop` and `sys` are the keys of the scope above.
- The input tokens are the actions above. A request carries the
  generation of the state it starts from, which the `observed` column of
  the row that reaches that state gives, or for the root the generation of
  `ROOTS`, or the old one derived from it.
- The output tokens name the `Output` variants. A `key:` output is the
  delivered key event of the input, unchanged; its token gives only its
  usage and its action. A stamp is the epoch and the generation in
  decimal.
- The reasons are the names of the `Rejection` and `DropReason` variants in
  lowercase words joined with `-`. The grammar lists every variant, also
  those that the scope never reaches.

States are numbered within each root in the order in which they are first
reached, so the first row of a root whose `to` is a state is the row that
reaches it first, and following `from` back through such rows to 0 gives
the path of actions that reaches the state. One file is enough to replay
the run. The `observed` column is a projection: it does not show which
views are live and which sessions open, so several states have the same
`observed` value, 120 values for the 394 states of root A and 30 for the
103 of root B, and a replay tells states apart by their numbers. Three
rows as samples, the first a decision, the second a change with a
synthetic release, the third a decision that would use the generation
`u64::MAX`:

```text
1	A	0	focus:v0	enter:v0:1/1	1	v0:1:none:none
512	A	17	focus:v1	synthetic-release:v0:k0:1/1;leave:v0:1/1;enter:v1:1/2	9	v1:2:none:none
9122	B	1	focus:v1	rejected:generation-exhausted	1	v0:18446744073709551614:none:none
```

Every run of the test computes the vectors again in memory and compares
them with the file byte for byte; a difference fails with the first line
that differs, and a missing file fails too. The test also counts the
header, the rows and the rows of each root in the file and compares them
with the constants of the scope. No ordinary run writes the file: the
ignored test `write_vectors` does, after a change of the focus core's
behaviour or of the scope, when the SHA-256 and the counts above change
with it. Run it from the repository root:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-focus --test exhaustive -- --ignored write_vectors
```

The vectors are not goldens: they have no `MANIFEST`, and
`cargo xtask golden` neither writes nor verifies them. `.gitattributes`
marks them `-text -merge`, so no checkout converts their line ends and Git
never merges them as text, while their differences stay readable line by
line.

## Limits

- No display server uses the core yet: the outer layer that registers
  sessions and views, passes inputs on and counts, the window policy module
  `kosmo-wm`, the key map engine and the stop-request port with its
  stand-ins are planned.
- The core serves one seat, as the first release has: one holder, one
  generation and one set of pressed keys.
- A synthetic release carries only its usage; the outer layer completes it
  as a key event with its meaning, modifiers, time and `synthetic` flag.
- Protocol v0 has no focus request for applications, and the shell
  extension, which is planned, may define one; the rules of requests here
  hold until then, and if it needs other rules, the core and its vectors
  change with it.
- Once the generation is `u64::MAX`, focus never changes until the server
  starts again with a new epoch; the first release has no reconnection, and
  the core never changes its epoch.
- The core has no input for the state query after a loss of records; the
  key map engine will synthesize the releases that such a query shows.
- The exhaustive test covers two sessions with one view each, two ordinary
  keys and six steps. Registrations, the limits, delivered key events of
  reserved usages, records that miss the table and the times of records
  are not among its actions; the tests named in the requirements below and
  those of `tests/registration.rs` check them.

## Requirements

The tests are in `display/focus`: the examples of the crate documentation
and the integration tests in `tests/` (named with their file), which build
cores with the helpers of `tests/support/mod.rs`, and the exhaustive test in
`tests/exhaustive/`. The tests of rejected inputs and dropped key events
check the reason and compare the core with a copy taken before the step. A
stand-in for the stop-request port, `StopRecorder` in `tests/stop_key.rs`,
records the stop decisions that the core gives, as the outer layer would
pass them on. Where a requirement names a rule of the exhaustive test, the
test `every_step_within_six_actions_keeps_the_rules_and_agrees_with_the_model`
of `tests/exhaustive/main.rs` checks it, and the comparison with the
reference model, at every step of every sequence of up to six actions from
both roots.

1. The holder of focus changes only for an accepted decision of the window
   policy, which is also how user input changes focus, an accepted request
   that carries the current generation, and the disappearance of the
   holder, when its view is destroyed or its session closes, which makes
   the holder none. No other input changes it; a decision for a view that
   is not registered is rejected and changes nothing, and destroying
   another view or closing another session leaves focus as it is. Tests:
   `tests/focus_changes.rs`: `a_decision_of_the_policy_gives_focus_to_a_view`,
   `a_decision_for_a_view_that_is_not_registered_is_rejected`,
   `inputs_other_than_the_three_causes_never_change_the_holder`,
   `destroying_the_holders_view_makes_the_holder_none_with_releases_and_leave`,
   `closing_the_holders_session_makes_the_holder_none_and_removes_its_views`,
   `destroying_another_view_or_closing_another_session_keeps_focus`. The
   exhaustive test checks it with the rule
   `focus_changes_only_for_its_causes`.
2. A request moves focus only when the session that asks holds focus, the
   request carries the current generation and its target is another
   registered view, of the same session or of another; it is then a change
   of holder under the rules of generations and releases. Any other
   request is rejected with the reason of its first failed check and
   changes nothing, so a request that carries the generation from before a
   change is rejected. Tests: `tests/focus_requests.rs`:
   `a_request_of_the_holders_session_with_the_current_generation_moves_focus`,
   `a_request_may_move_focus_to_another_view_of_the_same_session`,
   `a_request_of_a_session_that_does_not_hold_focus_is_rejected`,
   `a_request_with_another_generation_is_rejected`,
   `a_request_for_a_view_that_is_not_registered_is_rejected`,
   `a_request_for_the_view_that_holds_focus_is_rejected`,
   `a_request_with_an_old_generation_after_a_change_is_rejected`,
   `the_reasons_of_a_request_are_checked_in_order`. The exhaustive test
   gives every session's request for every view, with the current and an
   old generation, in every reached state, and compares its outcome with
   the reference model.
3. Each change of holder, to none included, adds exactly 1 to the focus
   generation, and an input that keeps the holder leaves the generation as
   it is; a decision for the view that holds focus, or for none while no
   view holds it, changes nothing in the core. A new core has no holder
   and the generation that it was built
   with. Tests: `tests/focus_changes.rs`:
   `each_change_of_holder_adds_exactly_one_to_the_generation`,
   `a_decision_that_keeps_the_holder_changes_nothing`;
   `tests/construction.rs`:
   `a_new_core_has_no_holder_no_foreground_no_session_and_its_start_generation`.
   The exhaustive test checks it with the rule
   `each_change_adds_one_to_the_generation`.
4. The generation never wraps: a change by the holder's disappearance
   always takes place, and any other change takes place only when the
   generation after it is below `u64::MAX`, and is otherwise rejected,
   with the holder and the generation unchanged. So the generation reaches
   `u64::MAX` only with no holder, and focus then never changes again.
   Tests: `tests/generation_exhaustion.rs`:
   `a_change_below_the_last_generation_takes_place`,
   `an_ordinary_change_that_would_reach_the_last_generation_is_rejected`,
   `the_holders_disappearance_uses_the_last_generation`,
   `after_the_last_generation_focus_never_changes`,
   `a_core_built_at_the_last_generation_never_gives_focus`. The exhaustive
   test checks it from root B, at `u64::MAX - 2`, with the rule
   `each_change_adds_one_to_the_generation`.
5. A change first gives a synthetic release for each key that the leaving
   holder has pressed, in ascending order of usage, then `Leave`, both with
   the stamp from before the change, and then `Enter` for the new holder
   with the stamp after it; there is no `Enter` when the new holder is
   none and no release or `Leave` when the old holder was none, and no key
   is pressed after the change. Tests: `tests/focus_changes.rs`:
   `a_change_releases_the_pressed_keys_in_ascending_order_then_leaves_and_enters`,
   `a_change_to_no_holder_gives_no_enter`,
   `a_change_from_no_holder_gives_only_enter`,
   `a_change_without_pressed_keys_gives_leave_and_enter_only`,
   `destroying_the_holders_view_makes_the_holder_none_with_releases_and_leave`,
   `every_output_of_a_change_back_and_forth_has_the_stamp_of_its_side`;
   `tests/focus_requests.rs`:
   `a_request_of_the_holders_session_with_the_current_generation_moves_focus`;
   `tests/generation_exhaustion.rs`:
   `the_holders_disappearance_uses_the_last_generation`. The exhaustive
   test checks it with the rules
   `a_change_releases_the_keys_of_the_leaving_view` and
   `no_key_stays_stuck`.
6. A delivered key event goes only to the view that holds focus, unchanged
   and with the current epoch and generation, and each input gives at most
   one. It is dropped when its usage is reserved, when no view holds
   focus, when it presses a key that the holder has pressed already, and
   when it releases, repeats or long-presses a key that the holder has not
   pressed, so no event of a key pressed before a change reaches the new
   holder; a press beyond the limit of pressed keys is rejected. A dropped
   or rejected key event changes nothing. Tests: `tests/key_routing.rs`:
   `a_press_goes_to_the_holder_with_the_current_stamp_and_is_pressed`,
   `repeats_long_presses_and_the_release_of_a_pressed_key_go_to_the_holder`,
   `key_events_with_no_holder_are_dropped`,
   `a_press_of_a_key_that_is_pressed_already_is_dropped`,
   `releases_repeats_and_long_presses_of_keys_not_pressed_are_dropped`,
   `key_events_of_reserved_usages_are_dropped_whatever_the_holder`,
   `a_press_beyond_the_limit_of_pressed_keys_is_rejected`,
   `a_delivered_key_event_is_passed_on_unchanged`,
   `every_delivered_key_event_carries_the_stamp_of_the_moment`;
   `tests/focus_changes.rs`:
   `keys_pressed_before_a_change_never_reach_the_new_holder`. The
   exhaustive test checks it with the rules
   `key_events_reach_only_the_holder`, `at_most_one_key_event` and
   `no_key_stays_stuck`.
7. The foreground session is an item of its own: only the window policy's
   decision sets it, to an open session or to none, and a decision for a
   session that is not open is rejected and changes nothing; it becomes
   none when its session closes, and changes of focus leave it as it is.
   Tests: `tests/foreground.rs`:
   `a_decision_of_the_policy_sets_and_clears_the_foreground_session`,
   `a_decision_for_a_session_that_is_not_open_is_rejected`,
   `the_foreground_session_becomes_none_when_it_closes`,
   `changes_of_focus_leave_the_foreground_session`. The exhaustive test
   compares the foreground session with the reference model after every
   step.
8. The reserved key table is given when the core is built and no input
   changes it, so no client can register, grab or change a reserved key.
   Device records are looked up in it before the key map engine: the press
   and the release of a system key give only a global key report each,
   never reach the holder, never enter its pressed keys and leave the
   generation as it is; a record that misses the table is for the key map
   engine; no record changes the core, and the lookup does not depend on
   the holder. Tests: `tests/reserved_keys.rs`:
   `a_system_key_gives_only_global_key_reports_and_cannot_be_grabbed`,
   `no_input_changes_the_reserved_key_table`,
   `records_that_miss_the_table_are_for_the_key_map_engine`,
   `records_of_reserved_keys_never_change_the_core`,
   `records_with_no_holder_give_the_same_outputs`,
   `without_reserved_keys_every_record_is_for_the_key_map_engine`;
   `tests/construction.rs`:
   `a_new_core_keeps_its_epoch_reserved_key_table_and_limits`,
   `a_usage_listed_twice_in_the_reserved_key_table_is_refused`. The
   exhaustive test checks it with the rule
   `reserved_keys_never_reach_a_view`.
9. With a foreground session, the press record of a stop key is one short
   press, judged at once: it gives exactly one stop decision, for the
   foreground session, with the scope of its jobs in focus, and no other
   output, also when a view of another session holds focus. Tests:
   `tests/stop_key.rs`:
   `a_stop_key_press_gives_the_recorder_one_stop_decision_for_the_foreground_session`,
   `a_stop_key_press_stops_the_foreground_session_even_when_another_session_holds_focus`,
   `the_stop_decision_follows_the_foreground_session_as_the_policy_changes_it`;
   `tests/reserved_keys.rs`:
   `every_stop_key_of_the_table_gives_a_stop_decision`. The exhaustive test
   checks it with the rule `reserved_keys_never_reach_a_view`.
10. The stop key is never delivered as a key to a client: its press and
    release records give no event for a view, leave the holder's pressed
    keys and the generation as they are, and change nothing in the core.
    Tests: `tests/stop_key.rs`:
    `the_stop_key_never_reaches_the_holder_and_leaves_its_pressed_keys_and_generation`;
    `tests/reserved_keys.rs`: `records_of_reserved_keys_never_change_the_core`.
    The exhaustive test checks it with the rule
    `reserved_keys_never_reach_a_view`.
11. The server does not recognize a long press of a reserved key: the core
    has no clock and no timer, the time of a stop key's record never
    changes its outcome, and a delivered key event with a reserved usage,
    such as a long press of the stop key that only a fault of the key map
    engine could deliver, is dropped, without a stop decision, without a
    long press for any view, and without a change. Tests:
    `tests/stop_key.rs`:
    `a_delivered_long_press_of_the_stop_key_is_dropped_without_a_stop_decision`,
    `the_time_of_a_stop_key_record_never_changes_its_outcome`;
    `tests/key_routing.rs`:
    `key_events_of_reserved_usages_are_dropped_whatever_the_holder`. The
    exhaustive test has no action that delivers a key event of a reserved
    usage.
12. One press of the stop key gives one decision however long the key is
    held: a release record, even long after the press, gives nothing and
    withdraws nothing, and the next press record gives a second decision.
    Two short presses in a row give two decisions, which are not merged,
    and a second press without a release between gives a second decision.
    Tests: `tests/stop_key.rs`:
    `a_stop_key_held_far_beyond_a_long_press_gives_one_decision_and_a_new_press_another`,
    `two_short_presses_in_a_row_give_two_stop_decisions`,
    `a_second_press_without_a_release_between_gives_a_second_stop_decision`.
    The exhaustive test checks every sequence of these records within six
    steps with the rule `reserved_keys_never_reach_a_view`.
13. Without a foreground session, the press record of the stop key gives no
    stop decision, only `NoForeground`, and its release gives nothing.
    Tests: `tests/stop_key.rs`:
    `a_stop_key_press_without_a_foreground_session_gives_only_no_foreground`.
    The exhaustive test checks it with the rule
    `reserved_keys_never_reach_a_view`.

The tests in `tests/registration.rs` check that session and view keys only
grow, the limits of sessions and views, and destroying views and closing
sessions; those in `tests/construction.rs` check the arguments that
building a core takes and refuses. The tests in `tests/sequences.rs` step
new cores through generated input sequences of every kind of input, from
the fixed seeds `SEEDS`, 16 of them, with `STEPS`, 400, steps each, from
the generations in `STARTS`, 0 and `u64::MAX - 3`, with few keys and small
limits: `generated_sequences_keep_the_rules_of_focus_at_every_step` checks
after every step that rejections and drops change nothing, that the
generation follows the holder, that records change nothing, that key
events carry the holder and the current stamp, and that the state stays
consistent and within its limits, and
`the_same_input_sequence_gives_the_same_outcomes_and_core_twice` replays
each sequence on a new core and generates it a second time.
