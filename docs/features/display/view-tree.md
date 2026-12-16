# View tree

The library `kosmo-scene` in the `display/` workspace is the view tree of
kosmo's display server, one of the pure cores of its trusted core. It holds
the outputs, each with its five layers, the views that clients create,
where each view is placed, and the stacking order of the views within each
layer. It does not decide where views go: the window policy decides, and
the view tree carries out each decision that keeps to the placement
constraints and rejects the others, leaving its state unchanged. Its
queries give the scene of an output for compositing, hit tests and
occlusion, from the rectangles of the views and their order alone.

In the display server, `kosmo-server` already drives `kosmo-scene` through
the outer layer of the trusted core, passing decisions from the window policy
`kosmo-wm` and counting rejections, and `kosmo-compositor` reads the scene;
outer server wiring for popups, trusted presentation, and dynamic logical
output management remains planned. The crate is pure core: `no_std`
with `alloc`, without unsafe code, build script, interior mutability or
dependencies. It depends on no other crate, not even on the shared types
`kosmo-types`: its geometry is in whole pixels and its keys are its own
types. It reads no clock, takes no random numbers, uses no floating point
and only ordered collections, and it is not published. The design rules
that it follows are in the
[tiers and trusted modules](../../architecture.md#tiers-and-trusted-modules),
[sessions, roles and placement](../../architecture.md#sessions-roles-and-placement),
[pure-core rules](../../architecture.md#pure-core-rules) and
[window policy module](../../architecture.md#window-policy-module) sections
of the architecture.

## Using it

`ViewTree::new` builds a tree from output sizes and `Limits`, and
`ViewTree::new_with_config` builds one from `OutputConfig` entries (with
optional per-output reserved areas), `Limits`, and an explicit `max_outputs`
bound. `ViewTree::step` is the only function that changes it: it takes one
`Input` — a view or popup registration (`Register`, `RegisterPopup`), a
placement (`Place`), a shell layer or visibility change (`SetShellLayer`,
`SetVisible`), a stacking order (`StackingOrder`), a reserved-area update
(`SetReservedArea`), a logical output addition or removal (`AddOutput`,
`RemoveOutput`), a destruction (`Destroy`), or a session close
(`CloseSession`) — and returns `Outcome::Accepted` or `Outcome::Rejected`
with the reason. The queries take `&self`. This is the example of the
documentation of `ViewTree`, which `cargo test` runs:

```rust
use kosmo_scene::{
    Input, Layer, Limits, Outcome, OutputKey, Placed, Point, Rect, Rejection, SessionKey,
    Size, ViewKey, ViewKind, ViewTree,
};

let limits = Limits { views: 16, views_per_session: 4 };
let mut tree = ViewTree::new(&[Size::new(800, 480)], limits).unwrap();
let (output, view) = (OutputKey::new(0), ViewKey::new(1));
let kind = ViewKind::Application;
let register = Input::Register { view, session: SessionKey::new(1), kind };
assert_eq!(tree.step(register), Outcome::Accepted);
let rect = Rect::new(0, 0, 800, 480);
let place = Input::Place { view, output, layer: Layer::Application, rect };
assert_eq!(tree.step(place), Outcome::Accepted);
let layer = Layer::Application;
assert_eq!(tree.scene(output).collect::<Vec<_>>(), [Placed { view, layer, rect }]);
assert_eq!(tree.hit_test(output, Point::new(799, 479)), Some(view));

// An application view never goes into the trusted layer.
let before = tree.clone();
let place = Input::Place { view, output, layer: Layer::Trusted, rect };
assert_eq!(tree.step(place), Outcome::Rejected(Rejection::LayerNotAllowed));
assert_eq!(tree, before);
```

Run the tests from the repository root with:

```sh
cargo test --locked --manifest-path display/Cargo.toml -p kosmo-scene
```

## Layers

Every output has five layers, from the bottom: background, application,
shell, overlay and trusted. `Layer` lists them in this order, which its
`Ord` follows, and `Layer::ALL` holds them from the bottom. Every view of a
higher layer is above every view of a lower layer, whatever the stacking
order within either and whatever order they were placed in; a
stacking-order decision orders the views of one layer of one output only.

The placement constraints fix which views each layer takes, checked by
`ViewKind::allows_layer`:

- `ViewKind::Application` views go only into `Layer::Application` (including
  application dialogs).
- `ViewKind::Popup` views go only into `Layer::Overlay` (above `Shell` and
  below `Trusted`).
- `ViewKind::Shell` views may be placed in or moved across
  `Layer::Background`, `Layer::Shell`, and `Layer::Overlay` via `Place` or
  `SetShellLayer`. Moving a shell view into `Overlay` puts it on top of
  `Overlay`, so it can sit above its own child popups; relative ordering
  between shell overlays and popups within `Overlay` belongs to the window
  policy through `StackingOrder`.
- `Layer::Trusted` is above every other layer and is reserved for content
  that the display server draws itself. No view of any session ever goes
  into it, and its stacking order on every output stays empty.

A placement or `SetShellLayer` into any layer disallowed for the view's kind
is rejected with `LayerNotAllowed`. `ViewKind::layer` still returns the
default layer of each kind (`Application`, `Shell`, or `Overlay`).

## Keys

Views, sessions and outputs have keys of this crate's own types,
`ViewKey`, `SessionKey` and `OutputKey`, each a newtype of `u64`:

- The outer layer allocates view and session keys. It maps the protocol's
  object identifiers of views to view keys, and gives each session, which
  comes with a client's connection, a session key of its own. Within one
  tree, which lives as long as one epoch of the display server, a key names
  one object and is never used for another.
- View keys only grow, by the rule of protocol identifiers: a registration
  is accepted only with a key greater than every view key registered
  before in the tree. So the key of a destroyed view never comes back, a
  key below the greatest one is rejected even if no view ever had it, and
  the tree needs to remember only the greatest key. A rejected
  registration does not count as using its key. Once a view with the key
  `u64::MAX` has been registered, the tree takes no further view.
- The tree does not register sessions: it knows a session only through
  the views registered for it, and it does not remember closed sessions.
  The outer layer never uses the key of a closed session again within an
  epoch.
- Initial outputs are given when the tree is built, with keys from `0` to
  `n - 1`. Logical outputs may then be added dynamically via
  `Input::AddOutput` with strictly monotonically increasing `OutputKey`
  values (bounded by `max_outputs`, defaulting to
  `outputs.len().max(DEFAULT_MAX_OUTPUTS)` where `DEFAULT_MAX_OUTPUTS = 4`)
  and removed via `Input::RemoveOutput` with deterministic migration while at
  least one output remains live.

## Registration, popups and quotas

`Input::Register { view, session, kind }` registers a non-popup view
(`Application` or `Shell`); passing `ViewKind::Popup` is rejected with
`MissingParent`. `Input::RegisterPopup { view, session, parent }` registers
a `ViewKind::Popup` anchored to a live parent view of the same session, up
to `MAX_POPUP_DEPTH = 4` levels of nesting. A registered view is not in the
scene until it is placed; `view` returns its session, kind, and placement,
`parent` returns a popup's parent key, and `is_visible` returns a view's
visibility flag.

Checks for `Input::Register` in order:

1. `kind != ViewKind::Popup` (`MissingParent`);
2. key greater than every earlier view key (`ViewKeyNotGreater`);
3. session below `Limits::views_per_session` (`SessionQuotaFull`);
4. tree below `Limits::views` (`TreeFull`).

Checks for `Input::RegisterPopup` in order:

1. key greater than every earlier view key (`ViewKeyNotGreater`);
2. `parent` is live (`UnknownParent`);
3. `parent`'s session equals `session` (`ParentSessionMismatch`);
4. `parent`'s nesting depth is below `MAX_POPUP_DEPTH` (`PopupDepthExceeded`);
5. session below `Limits::views_per_session` (`SessionQuotaFull`);
6. tree below `Limits::views` (`TreeFull`).

A view counts toward its session quota and tree limit, placed or not, until
it is destroyed (directly or by parent cascade) or its session closes; then
its room is free again. `view_count` and `session_view_count` give the counts.

## Placement

`Input::Place { view, output, layer, rect }` carries a placement decision
of the window policy, which names a view, a layer and a rectangle; the
outer layer passes the decision on with the output that it is for. `view`
goes into `layer` of `output` and covers the pixels of `rect` there.

Geometry is in whole pixels of an output, with the origin at its top-left
pixel, `x` growing to the right and `y` growing down. A `Rect` holds the
column `x` and the row `y` of its top-left pixel, its width and its height,
each a `u32`, and covers the pixels from its left and top edges up to, but
not including, its right and bottom edges: the columns `x` to
`x + width - 1` and the rows `y` to `y + height - 1`. The edges are
computed in `u64`, so no rectangle overflows, however close to `u32::MAX`
it lies. The checks, in the order in which they give the reason of a
rejection:

1. the view is registered (`UnknownView`);
2. the output exists (`UnknownOutput`);
3. the layer is allowed for the view's kind (`LayerNotAllowed`);
4. the rectangle is not empty: neither its width nor its height is 0
   (`EmptyRect`);
5. the rectangle lies entirely inside the output: its right edge is at most
   the output's width and its bottom edge at most its height
   (`OutsideOutput`);
6. for non-`Trusted` layers, the rectangle does not intersect the output's
   configured reserved area (`IntersectsReservedArea`; edge-touching is
   accepted);
7. for `ViewKind::Popup`, the parent is placed and visible
   (`ParentNotPlaced`), on the same output (`ParentOutputMismatch`), and the
   rectangle obeys parent bounds (`OutsideParentBounds`: a direct popup must
   lie inside its parent's rectangle; a nested submenu must lie inside its
   root ancestor's rectangle and touch or intersect its immediate parent's
   rectangle).

A rectangle that reaches beyond its output or intersects the reserved area is
rejected, never clipped. A view placed for the first time, moved to another
output, or moved to another layer (for a `Shell` view) goes on top of its
destination layer there; `Application` and `Popup` layers are fixed by kind,
while `Shell` views may move across `Background`, `Shell`, and `Overlay` via
`Place` or `SetShellLayer`. Re-placing a view in the same layer of the same
output keeps its place in the stacking order and updates its rectangle.
Moving or resizing a parent view cascade-unplaces any placed descendant popup
whose output or bounds constraints no longer hold.

## Reserved areas, shell visibility and dynamic outputs

- **Reserved areas**: Each output holds an optional `Rect` reserved area set
  at construction (`OutputConfig` / `ViewTree::new_with_config`), on
  `AddOutput`, or via `Input::SetReservedArea { output, rect }` (which
  checks `UnknownOutput`, `EmptyRect`, `OutsideOutput`, and zero intersection
  with all placed non-`Trusted` views including hidden shell views,
  returning `IntersectsReservedArea` on overlap). `reserved_area(output)`
  reads it.
- **Shell layer and visibility**: `Input::SetShellLayer { view, layer }`
  checks `UnknownView`, `RoleNotAllowed` (`Shell` only), `ViewNotPlaced`, and
  `LayerNotAllowed` (`Background`/`Shell`/`Overlay` only), pushing the view
  to the top of the destination layer when changing layers and keeping its
  slot when unchanged. `Input::SetVisible { view, visible }` checks
  `UnknownView` and `RoleNotAllowed` (`Shell` only); hiding omits the view
  from `scene`, `hit_test`, and `is_occluded` (returning `None`) and
  cascade-unplaces placed descendant popups, while showing restores the view
  at its saved placement and stacking slot.
- **Dynamic logical outputs**: `Input::AddOutput { output, size, reserved }`
  checks `OutputKeyNotGreater`, `OutputsFull`, `EmptyOutput`, and reserved
  area validity (`EmptyRect`, `OutsideOutput`), adding an output with all
  five layers empty (including an independent empty `Layer::Trusted`).
  `Input::RemoveOutput { output, migrate_to }` checks `UnknownOutput`,
  `LastOutputCannotBeRemoved` (the sole remaining output cannot be removed),
  and `InvalidMigrationTarget` (`migrate_to` must be a live output other than
  `output`; `None` selects the lowest surviving `OutputKey`). Migrated
  `Application` and `Shell` views move to the top of their layers on the
  target output in their original relative stacking order, preserving
  visibility flags: views that do not fit or intersect the target reserved
  area are deterministically clamped into the target's largest axis-aligned
  safe rectangle (tie order: `below > right > above > left`), or cleanly
  unplaced if the target reserved area covers 100% of pixels; transient
  `Popup` views on the removed output are cleanly unplaced. `outputs`,
  `output_count`, and `max_outputs` read live outputs and bounds.

## Stacking order

`Input::StackingOrder { output, layer, order }` is a stacking-order
decision of the window policy: `order` lists the views of `layer` of
`output` from the bottom. The checks, in the order in which they give the
reason of a rejection:

1. the output exists (`UnknownOutput`);
2. the order is a permutation of the views placed in that layer of that
   output (`NotAPermutation`).

An order that leaves out one of these views, names a view twice, or names
another view, one of another layer or output, one that is registered but
not placed, or one that is not registered, is rejected. An empty order is
the permutation of an empty layer, so an empty order of a layer without
views (the trusted layer always) is accepted and changes nothing, as
the current order of a layer does. The length of an order is compared
first, so the work of a step stays bounded by the views placed in the
layer, however long the order is. `stacking_order` gives the order of a
layer of an output, from the bottom.

## Destruction and closed sessions

`Input::Destroy { view }` removes a view that a client destroyed, placed or
not, together with all of its descendant popups (reclaiming their quotas); it
is rejected with `UnknownView` when the view is not registered.
`Input::CloseSession { session }` removes every view of the session, on
every output and in every layer, placed or not. It is always accepted, and
for a session without views it changes nothing.

A view that leaves the tree leaves its stacking order, the scene, hit
tests and occlusion, and the tree keeps no reference to it; the views
that remain keep their order. Later inputs about it are rejected: a
placement or a destruction with `UnknownView`, a stacking order that names
it with `NotAPermutation`. `view` returns `None` for it, and `is_occluded`
too.

## The scene, hit tests and occlusion

The queries take `&self` and change nothing:

- `scene(output)` lists the placed views of the output with their layers
  and rectangles, each as a `Placed`, from the bottom: by layer, and within
  a layer by the stacking order. Registered views that are not placed are
  not in it, and an unknown output has an empty scene. The same tree
  always gives the same scene, and the list can also be read from the top.
- `hit_test(output, point)` returns the view that receives the point: the
  highest placed view whose rectangle holds it. It returns `None` when no
  rectangle holds the point, when the point is outside the output, and for
  an unknown output.
- `is_occluded(view, point)` tells whether a view placed higher on the same
  output, in a higher layer or higher in the stacking order of the view's
  layer, has a rectangle that holds the point. It returns `None` when the
  view is not placed. It does not ask whether the view's own rectangle
  holds the point.
- `view`, `parent`, `is_visible`, `view_count`, `session_view_count`,
  `stacking_order`, `output_size`, `reserved_area`, `outputs`,
  `output_count`, `max_outputs` and `limits` read the views, popup parents,
  visibility, counts, layer order, output geometry and reserved areas, and
  configured bounds. `stacking_order`, `output_size`, and `reserved_area`
  give `None` for an unknown output.

Hit tests and occlusion read only the rectangles and the order of the
views, never pixels or opacity.

## Rejections

`step` returns an `Outcome`, which must be used: `Accepted`, or
`Rejected` with one of 24 reasons. Each input is checked in full before
anything changes, so a rejected input leaves the tree exactly as it was.
`ViewTree` is `Clone` and `Eq`, so a test compares the tree after a
rejected step with a copy taken before it. The tree keeps no count of
rejections: the outer layer of the trusted core counts those it gets back,
so the decisions that the view tree rejects are counted there.

| Reason | Input | When |
| --- | --- | --- |
| `ViewKeyNotGreater` | `Register`, `RegisterPopup` | The key is not greater than every view key registered before |
| `SessionQuotaFull` | `Register`, `RegisterPopup` | The session already has as many views as its quota allows |
| `TreeFull` | `Register`, `RegisterPopup` | The tree already has as many views as its limit allows |
| `UnknownView` | `Place`, `SetShellLayer`, `SetVisible`, `Destroy` | The view is not registered: it never was, or it was destroyed or its session closed |
| `UnknownOutput` | `Place`, `StackingOrder`, `SetReservedArea`, `RemoveOutput` | No live output has the key |
| `LayerNotAllowed` | `Place`, `SetShellLayer` | The layer is disallowed for the view's kind (or is `Trusted`) |
| `EmptyRect` | `Place`, `SetReservedArea`, `AddOutput` | The rectangle's width or height is 0 |
| `OutsideOutput` | `Place`, `SetReservedArea`, `AddOutput` | Part of the rectangle lies outside the output |
| `NotAPermutation` | `StackingOrder` | The order is not a permutation of the views placed in that layer of that output |
| `IntersectsReservedArea` | `Place`, `SetReservedArea` | A non-`Trusted` placement intersects the output's reserved area, or a new reserved area intersects a placed non-`Trusted` view |
| `MissingParent` | `Register` | `ViewKind::Popup` was passed to `Register` instead of `RegisterPopup` |
| `UnknownParent` | `RegisterPopup` | The parent view is not registered |
| `ParentSessionMismatch` | `RegisterPopup` | The parent view belongs to a different session |
| `PopupDepthExceeded` | `RegisterPopup` | Nesting would exceed `MAX_POPUP_DEPTH` (4) |
| `ParentNotPlaced` | `Place` | A popup's parent is unplaced or hidden |
| `ParentOutputMismatch` | `Place` | A popup is placed on a different output than its parent |
| `OutsideParentBounds` | `Place` | A direct popup extends beyond its parent rect, or a submenu extends beyond its root rect or does not touch/intersect its immediate parent |
| `RoleNotAllowed` | `SetShellLayer`, `SetVisible` | The view is not a `ViewKind::Shell` view |
| `ViewNotPlaced` | `SetShellLayer` | The `Shell` view is not currently placed |
| `OutputKeyNotGreater` | `AddOutput` | The output key is not strictly greater than every output key seen before |
| `OutputsFull` | `AddOutput` | Live outputs already equal `max_outputs` |
| `EmptyOutput` | `AddOutput` | The output's width or height is 0 |
| `LastOutputCannotBeRemoved` | `RemoveOutput` | Removing the sole remaining live output is forbidden |
| `InvalidMigrationTarget` | `RemoveOutput` | `migrate_to` names the removed output or a non-existent output |

When an input breaks several rules, the reason is the one of the first
check, in the orders that the sections above list. The reasons are coarse:
a placement into the trusted layer gives the same reason as one into any
other layer that the view may not use, and every faulty stacking order
for an existing output gives `NotAPermutation`.

## Building a tree and its bounds

`ViewTree::new(outputs, limits)` takes output sizes (with no reserved area
and `max_outputs = outputs.len().max(DEFAULT_MAX_OUTPUTS)`), and
`ViewTree::new_with_config(outputs, limits, max_outputs)` takes explicit
`OutputConfig` entries, `Limits` (`views` and `views_per_session`), and
`max_outputs`. Both return the tree with every layer empty and no view, or
the first problem of their arguments as a `ConfigError` in declaration order:

- `NoOutput`: the list of outputs is empty;
- `EmptyOutput`: the key of the first output whose width or height is 0;
- `ZeroLimit`: a limit is 0, which would refuse every view;
- `EmptyReservedArea`: the key of the first output with an empty reserved
  area;
- `ReservedAreaOutsideOutput`: the key of the first output whose reserved
  area extends beyond its size;
- `OutputsLimitTooSmall`: `max_outputs` is smaller than `outputs.len()`.

The tree holds at most `views` views and `max_outputs` live outputs, and its
stacking orders hold each placed view once, so no collection grows beyond the
configured bounds, and the work of a step is bounded by them. Building a tree
reserves no room, so the largest limits, `usize::MAX`, are accepted. Besides
the live outputs and limits, its views, their placements, parentage,
visibility and orders, the tree keeps only the greatest view and output keys
registered so far: no counters, no clock and no history. The same inputs
always give the same outcomes and the same scene, and no input makes the tree
panic: its arithmetic cannot overflow, and it neither unwraps a value that
comes from an input nor indexes out of bounds.

## Limits

- `Background` and `Overlay` accept `Shell` views (and `Overlay` accepts
  `Popup` views) under the role and parent-bounds constraints above;
  relative ordering between shell overlays and popups within `Overlay` is
  left to the window policy via `StackingOrder`.
- The trusted layer exists on every live output and remains empty: the
  display server's [trusted
  presentation](../../architecture.md#trusted-presentation), which will draw
  the trusted indicator area and the stop and switch entries there, is
  planned.
- Logical outputs can be added (`AddOutput`) and removed (`RemoveOutput`)
  with deterministic view migration; in-place resizing of an existing output
  remains unimplemented.
- Views have no input regions and no opacity: protocol v0 has neither, so
  hit tests and occlusion use the whole rectangle of each view. An input
  region would be a pending property of a surface that a later protocol
  revision adds as a request of its own, as the
  [messages](../../architecture.md#messages) of protocol v0 state.
- Per-output reserved areas are optional (`Option<Rect>`) at the core API
  boundary; the view tree enforces zero intersection for every configured
  reserved area, while ensuring every physical or logical output carries a
  non-empty reserved area belongs to the outer display server.
- The tree trusts the outer layer to keep session keys apart: since it does
  not remember closed sessions, it accepts a view registered for the key of
  a session that has closed.
- `kosmo-server` already drives `kosmo-scene` with decisions from
  `kosmo-wm` and `kosmo-compositor` reads `kosmo-scene` for application and
  shell views; outer server wiring for popups, trusted presentation, and
  dynamic logical outputs remains planned.
- Level A1 in the [components](../../architecture.md#components) table asks
  pure state machines for a bounded exhaustive enumeration of their states
  instead of fuzz tests. The view tree does not have a bounded exhaustive
  enumeration yet; its generated sequences and fixed-seed reserved-area
  property tests check invariants on bounded deterministic samples.

## Requirements

The tests are in `display/scene`: the unit tests in the `tests` module of
`src/geometry.rs` (named here with their module, such as
`geometry::tests::…`), the examples of the crate documentation, and the
integration tests in `tests/` (named with their file), which build trees
with the helpers of `tests/support/mod.rs`. Every negative test of
requirements 1–9 and 13–26 checks the reason of the rejection and that the
tree equals a copy taken before the step; the negative tests of requirements
10–12 are queries, and check that the tree is unchanged after them.

1. Every output has five layers, from the bottom background, application,
   shell, overlay and trusted. A view of a higher layer is above every view
   of a lower layer, whatever order they were placed in, and a
   stacking-order decision orders only the views of one layer: one that
   names a view of another layer, to order views across layers, is
   rejected and changes nothing. Positive: `tests/layers.rs`:
   `a_shell_view_placed_first_stays_above_an_application_view_placed_later`;
   negative: `tests/layers.rs`:
   `a_stacking_order_that_mixes_in_a_view_of_another_layer_is_rejected`.
   Further tests: `tests/layers.rs`:
   `the_layers_go_from_the_background_at_the_bottom_to_the_trusted_layer_at_the_top`;
   `tests/stacking_order.rs`:
   `every_permutation_of_three_views_is_accepted_and_kept`;
   `tests/scene_queries.rs`:
   `a_shell_view_is_hit_and_occludes_above_application_views`.
2. The outer layer registers a view with its view key, its session key and
   its kind, application or shell; the registered view reports its session
   and kind and is not placed. A view key is never used again in a tree: a
   registration with the key of any view registered before, a destroyed
   one included, is rejected and changes nothing, and since view keys only
   grow, so is a key below the greatest one registered. Positive:
   `tests/registration.rs`:
   `a_registered_view_reports_its_session_and_kind_and_is_not_placed`;
   negative: `tests/registration.rs`:
   `registering_the_key_of_a_destroyed_view_again_is_rejected`. Further
   tests: `tests/registration.rs`: `a_live_key_registered_again_is_rejected`,
   `a_key_below_the_greatest_registered_key_is_rejected_even_if_never_used`,
   `after_the_largest_key_no_view_can_be_registered`,
   `a_rejected_registration_does_not_use_its_key`,
   `a_view_registered_for_the_key_of_a_closed_session_is_accepted`.
3. A session has at most as many views as the quota that the tree was
   built with: a registration that fills the quota is accepted, and one
   more is rejected and changes nothing. Positive: `tests/registration.rs`:
   `a_registration_that_fills_the_session_quota_is_accepted`; negative:
   `tests/registration.rs`:
   `a_registration_beyond_the_session_quota_is_rejected`. Further tests:
   `tests/registration.rs`: `quotas_count_the_views_of_each_session_apart`,
   `the_view_limit_of_the_tree_is_a_rejection_of_its_own`,
   `destroying_a_view_frees_quota_and_closing_a_session_frees_the_tree`,
   `the_key_is_checked_before_the_quota_and_the_quota_before_the_limit`.
4. Each view kind is restricted to its allowed layers: `Application` only in
   `Application`, `Popup` only in `Overlay`, and `Shell` in `Background`,
   `Shell`, or `Overlay`; a placement into a disallowed layer is rejected and
   changes nothing. Positive: `tests/placement.rs`:
   `an_application_view_is_placed_in_the_application_layer`; negative:
   `tests/placement.rs`:
   `an_application_view_in_the_shell_layer_is_rejected`. Further tests:
   `tests/placement.rs`:
   `a_shell_view_in_the_application_layer_is_rejected`; `tests/layers.rs`:
   `each_kind_of_view_goes_only_into_its_allowed_layers`.
5. `Background` and `Overlay` hold no application views and stay empty until
   a `Shell` view or valid `Popup` is placed there; placing an application
   view into either is rejected and changes nothing. Positive:
   `tests/layers.rs`:
   `after_placing_application_and_shell_views_the_background_and_overlay_layers_are_empty`;
   negative: `tests/layers.rs`:
   `an_application_view_in_the_background_layer_is_rejected`. Further test:
   `tests/layers.rs`:
   `each_kind_of_view_goes_only_into_its_allowed_layers`.
6. The trusted layer is above every other layer and holds only content
   that the display server draws itself, so it is empty so far: in no state
   is a view of a session in it. After application and shell views are
   placed, the trusted layer is empty and the top of the scene is in the
   shell layer, and a placement of a shell view into the trusted layer is
   rejected and changes nothing. Positive: `tests/layers.rs`:
   `the_trusted_layer_stays_empty_and_the_top_of_the_scene_is_a_shell_view`;
   negative: `tests/layers.rs`:
   `a_shell_view_in_the_trusted_layer_is_rejected`. Further tests:
   `tests/layers.rs`:
   `the_layers_go_from_the_background_at_the_bottom_to_the_trusted_layer_at_the_top`,
   `no_kind_of_view_goes_into_the_trusted_layer_placed_or_not`,
   `an_empty_stacking_order_of_a_layer_without_views_is_accepted_and_changes_nothing`;
   `tests/sequences.rs`:
   `the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence`.
7. The rectangle of a placement is in whole pixels of its output, is not
   empty and lies entirely inside the output; a rectangle that reaches
   beyond the output is rejected, not clipped, and changes nothing.
   Positive: `tests/placement.rs`:
   `a_rect_that_ends_at_the_right_and_bottom_edges_of_the_output_is_accepted`;
   negative: `tests/placement.rs`:
   `a_rect_one_pixel_beyond_the_output_is_rejected`. Further tests:
   `tests/placement.rs`: `a_rect_of_zero_width_or_height_is_rejected`,
   `a_rect_that_starts_outside_the_output_is_rejected`,
   `rects_near_the_largest_coordinate_are_judged_without_overflow`,
   `a_rect_is_judged_against_the_output_it_is_placed_on`,
   `the_reason_of_a_rejected_placement_follows_the_order_of_the_checks`;
   `geometry::tests::edges_near_the_largest_coordinate_do_not_overflow`,
   `geometry::tests::a_rectangle_holds_its_left_and_top_edges_and_not_its_right_and_bottom_edges`,
   `geometry::tests::an_empty_rectangle_holds_no_pixel`.
8. The order of the views within a layer is the one that the window
   policy's stacking-order decisions give, and each decision must be
   exactly a permutation of the views placed in that layer of that output;
   any other order is rejected and changes nothing. A view placed for the
   first time, moved to another output, or (for a `Shell` view) moved to
   another layer goes on top of its destination layer; `Application` and
   `Popup` views never change layer. A view placed again in the same layer
   of the same output keeps its place in the stacking order and only takes
   the new rectangle.
   Positive: `tests/stacking_order.rs`:
   `a_permutation_of_a_layer_reorders_the_scene`; negative:
   `tests/stacking_order.rs`:
   `a_stacking_order_that_leaves_out_a_placed_view_is_rejected`. Further
   tests: `tests/stacking_order.rs`:
   `every_permutation_of_three_views_is_accepted_and_kept`,
   `stacking_orders_with_a_duplicate_an_extra_an_unknown_or_an_unplaced_view_are_rejected`,
   `a_stacking_order_of_the_same_layer_on_another_output_is_rejected`,
   `a_stacking_order_for_an_unknown_output_is_rejected`,
   `the_current_order_is_accepted_and_changes_nothing`,
   `a_view_placed_after_a_reorder_goes_on_top_of_its_layer`,
   `a_long_order_is_rejected_and_changes_nothing`; `tests/placement.rs`:
   `placing_again_in_the_same_layer_keeps_the_place_in_the_stacking_order`,
   `placing_again_in_the_same_layer_keeps_a_place_in_the_middle_or_at_the_top`,
   `moving_a_view_to_another_output_puts_it_on_top_there`,
   `moving_a_view_to_another_output_keeps_the_order_of_the_views_that_remain`.
9. Once a view is destroyed, or its session closes, the view, and for a
   closed session every view of the session, is no longer in the scene, in
   occlusion or in hit tests, and the tree keeps no reference to it: it
   has left its stacking order, so the views that remain are ordered
   without it; a later decision about it is rejected and changes nothing.
   Positive: `tests/destruction.rs`:
   `a_destroyed_view_and_the_views_of_a_closed_session_leave_the_scene_and_hit_tests`;
   negative: `tests/destruction.rs`: `placing_a_destroyed_view_is_rejected`.
   Further tests: `tests/destruction.rs`:
   `every_decision_about_a_destroyed_view_or_a_view_of_a_closed_session_is_rejected`,
   `destroying_a_view_keeps_the_order_of_the_views_that_remain`,
   `closing_a_session_keeps_the_order_of_the_views_that_remain`,
   `a_destroyed_view_no_longer_occludes_the_views_below_it`,
   `closing_a_session_removes_its_views_on_every_layer_and_output_and_keeps_the_others`,
   `destroying_an_unknown_view_is_rejected`,
   `a_view_that_was_never_placed_can_be_destroyed`,
   `closing_a_session_without_views_is_accepted_and_changes_nothing`.
10. The scene of each output lists its placed views with their rectangles
    from the bottom, by layer and within a layer by the stacking order; a
    view that is registered but not placed is not in it. The same tree
    gives the same scene, which a query of `&self` reads. Positive:
    `tests/scene_queries.rs`:
    `the_scene_lists_placed_views_bottom_to_top_with_their_rects`;
    negative: `tests/scene_queries.rs`:
    `a_registered_view_that_is_not_placed_is_not_in_the_scene`. Further
    tests: `tests/scene_queries.rs`: `the_same_tree_gives_the_same_scene`,
    `an_unknown_output_has_an_empty_scene_and_no_hits`,
    `views_occlude_and_are_hit_only_on_their_own_output`.
11. A view is occluded at a point exactly when a view placed higher on the
    same output has a rectangle that holds the point; occlusion reads only
    rectangles and the order, never pixels or opacity. Positive:
    `tests/scene_queries.rs`: `a_point_under_a_higher_view_is_occluded`;
    negative: `tests/scene_queries.rs`:
    `a_point_covered_only_by_lower_views_or_by_none_is_not_occluded`.
    Further tests: `tests/scene_queries.rs`:
    `a_shell_view_is_hit_and_occludes_above_application_views`,
    `views_occlude_and_are_hit_only_on_their_own_output`;
    `tests/destruction.rs`:
    `a_destroyed_view_no_longer_occludes_the_views_below_it`;
    `tests/sequences.rs`:
    `the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence`.
12. A hit test at a point of an output returns the highest placed view
    whose rectangle holds the point, and none where no rectangle holds it
    or the point is outside the output; it only reads the tree. Positive:
    `tests/scene_queries.rs`:
    `a_hit_test_where_two_views_overlap_returns_the_upper_one`; negative:
    `tests/scene_queries.rs`:
    `a_hit_test_where_no_view_is_or_outside_the_output_finds_none`.
    Further tests: `tests/scene_queries.rs`:
    `hit_tests_hold_the_left_and_top_edges_of_a_rect_and_not_the_right_and_bottom_ones`,
    `a_full_view_is_hit_at_the_last_pixel_of_the_output_and_not_beyond`,
    `an_unknown_output_has_an_empty_scene_and_no_hits`;
    `tests/sequences.rs`:
    `the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence`.
13. Per-output reserved areas exclude all non-`Trusted` views without
    clipping: edge-touching placements succeed, any 1-pixel intersection is
    rejected with `IntersectsReservedArea` leaving the tree unchanged, and
    every pixel inside a live reserved area has `hit_test == None`.
    Positive: `tests/reserved_area.rs`:
    `placement_disjoint_from_or_touching_reserved_area_is_accepted`;
    negative: `tests/reserved_area.rs`:
    `non_trusted_placement_intersecting_reserved_area_is_rejected_without_clipping`.
    Further tests: `tests/reserved_area.rs`:
    `new_with_config_validates_reserved_areas_and_output_limits`,
    `set_reserved_area_accepts_disjoint_and_rejects_invalid_or_overlapping`,
    `reserved_area_check_order_follows_placement_rules`,
    `reserved_area_near_u32_max_coordinates_does_not_overflow`,
    `added_output_with_reserved_area_rejects_overlapping_placements`,
    `property_every_output_keeps_reserved_area_free_of_non_trusted_content`,
    `reserved_area_property_test_is_deterministic_across_runs`.
14. Registering a `Popup` requires `Input::RegisterPopup` naming a live
    parent; `Input::Register` with `ViewKind::Popup` returns `MissingParent`
    and unknown/destroyed parents return `UnknownParent`. Positive:
    `tests/popups_and_shell.rs`:
    `register_popup_with_live_application_or_shell_parent_succeeds`;
    negative: `tests/popups_and_shell.rs`:
    `register_popup_via_plain_register_or_with_unknown_or_destroyed_parent_is_rejected`.
15. A `Popup` parent must belong to the same session
    (`ParentSessionMismatch`) and nesting depth is bounded by
    `MAX_POPUP_DEPTH = 4` (`PopupDepthExceeded`) with quotas enforced.
    Positive: `tests/popups_and_shell.rs`:
    `nested_same_session_popups_up_to_max_depth_succeed`; negative:
    `tests/popups_and_shell.rs`:
    `popup_with_other_session_parent_or_depth_beyond_max_is_rejected`.
16. A `Popup` may be placed only in `Layer::Overlay` (above `Shell` and
    below `Trusted`); any other layer returns `LayerNotAllowed`. Positive:
    `tests/popups_and_shell.rs`:
    `popup_placed_in_overlay_sits_above_application_and_shell_views`;
    negative: `tests/popups_and_shell.rs`:
    `popup_placed_outside_overlay_layer_is_rejected`.
17. Placing a `Popup` requires its parent to be placed and visible
    (`ParentNotPlaced`) on the same output (`ParentOutputMismatch`).
    Positive: `tests/popups_and_shell.rs`:
    `popup_placed_on_same_output_as_placed_visible_parent_succeeds`;
    negative: `tests/popups_and_shell.rs`:
    `popup_with_unplaced_hidden_or_other_output_parent_is_rejected`.
18. A direct `Popup` must lie inside its parent rectangle, and a nested
    submenu must lie inside its root ancestor rectangle and touch or
    intersect its immediate parent rectangle (`OutsideParentBounds`).
    Positive: `tests/popups_and_shell.rs`:
    `direct_popup_inside_parent_and_submenu_touching_parent_inside_root_succeed`;
    negative: `tests/popups_and_shell.rs`:
    `direct_popup_beyond_parent_or_detached_submenu_is_rejected`.
19. Destroying a parent or closing its session cascade-removes descendant
    popups and reclaims quota, and moving or resizing a parent so a placed
    descendant popup becomes invalid cascade-unplaces that descendant.
    Positive: `tests/popups_and_shell.rs`:
    `destroying_parent_or_closing_session_cascade_removes_popups_and_reclaims_quota`,
    `moving_or_resizing_parent_cascade_unplaces_invalid_descendant_popups`;
    negative: `tests/popups_and_shell.rs`:
    `inputs_naming_cascade_removed_popup_are_rejected_as_unknown`.
20. An `Application` view may be placed only in `Layer::Application` and is
    rejected with `LayerNotAllowed` in all other layers. Positive:
    `tests/popups_and_shell.rs`:
    `application_view_placed_in_application_layer_succeeds`; negative:
    `tests/popups_and_shell.rs`:
    `application_view_in_background_shell_overlay_or_trusted_is_rejected`.
21. A `Shell` view may be placed in or moved across `Background`, `Shell`,
    and `Overlay` via `Place` or `SetShellLayer`, and is rejected in
    `Application` and `Trusted`. Positive: `tests/popups_and_shell.rs`:
    `shell_view_places_and_moves_across_background_shell_and_overlay`;
    negative: `tests/popups_and_shell.rs`:
    `shell_view_placed_or_moved_into_application_or_trusted_is_rejected`.
22. `Input::SetShellLayer` is accepted only for placed `Shell` views,
    rejecting non-shell views (`RoleNotAllowed`), unknown views
    (`UnknownView`), and unplaced shell views (`ViewNotPlaced`). Positive:
    `tests/popups_and_shell.rs`:
    `set_shell_layer_on_placed_shell_view_succeeds`; negative:
    `tests/popups_and_shell.rs`:
    `set_shell_layer_rejects_non_shell_unknown_and_unplaced_views`.
23. `Input::SetVisible` toggles visibility for `Shell` views while
    preserving placement and stacking order, and rejects `Application`,
    `Popup` (`RoleNotAllowed`), and unknown views (`UnknownView`).
    Positive: `tests/popups_and_shell.rs`:
    `set_visible_toggles_shell_visibility_preserving_placement_and_slot`;
    negative: `tests/popups_and_shell.rs`:
    `set_visible_rejects_application_popup_and_unknown_views`.
24. A hidden `Shell` view is omitted from `scene`, `hit_test`, and
    occlusion (returning `None` from `is_occluded`), cascade-unplaces
    placed descendant popups, blocks new popup placement under it, and
    restores in place on show. Positive: `tests/popups_and_shell.rs`:
    `hidden_shell_view_is_omitted_from_scene_unplaces_popups_and_restores_on_show`;
    negative: `tests/popups_and_shell.rs`:
    `hidden_shell_view_is_not_hit_or_occluded_and_blocks_popup_placement`.
25. `StackingOrder` in `Layer::Overlay` accepts any permutation of placed
    `Shell` overlays and `Popup` views and rejects non-permutations, while
    `Layer::Trusted` remains above `Overlay` and empty. Positive:
    `tests/popups_and_shell.rs`:
    `overlay_stacking_order_permutes_shell_overlays_and_popups_while_trusted_stays_empty`;
    negative: `tests/popups_and_shell.rs`:
    `overlay_non_permutation_and_any_view_in_trusted_are_rejected`.
26. Dynamic logical outputs (`AddOutput` / `RemoveOutput`) enforce monotonic
    output keys, `max_outputs`, valid sizes and reserved areas, preserve
    per-output empty `Layer::Trusted`, migrate `Application` and `Shell`
    views deterministically to the explicit or lowest surviving output
    (fitting oversized/conflicting views into the largest safe rectangle with
    tie order `below > right > above > left`, or unplacing when 100%
    reserved), unplace transient popups, and forbid removing the sole
    remaining output. Positive: `tests/logical_outputs.rs`:
    `add_output_with_monotonic_key_and_reserved_area_succeeds`; negative:
    `tests/logical_outputs.rs`:
    `add_output_rejects_invalid_key_capacity_size_or_reserved_area`,
    `remove_output_rejects_last_unknown_or_invalid_target`. Further tests:
    `tests/logical_outputs.rs`:
    `default_tree_uses_default_max_outputs_bound`,
    `remove_secondary_output_migrates_views_to_lowest_surviving_output`,
    `remove_primary_output_migrates_to_explicit_or_default_lowest_target`,
    `remove_output_fits_oversized_or_conflicting_views_into_largest_safe_rect`,
    `remove_output_unplaces_views_when_destination_is_fully_reserved`,
    `remove_output_migrates_parent_and_unplaces_transient_popups`;
    `geometry::tests::largest_safe_rect_follows_area_and_tie_order`,
    `geometry::tests::fit_into_safe_clamps_dimensions_and_origin_without_overflow`.

The tests in `tests/construction.rs` check `ViewTree::new`, and
`tests/reserved_area.rs` checks `ViewTree::new_with_config` and runs a
fixed-seed reserved-area property suite (`64` seeds × `300` steps = `19,200`
steps covering all 11 input kinds, verifying every live output keeps a
non-empty reserved area, every pixel inside each reserved area has
`hit_test == None`, no placed non-`Trusted` view intersects a reserved area,
popup containment holds, every rejection leaves the tree unchanged, and two
runs are byte-for-byte identical). The tests in `tests/sequences.rs` step new
trees through generated input sequences from `32` fixed seeds × `300` steps
on two small outputs:
`every_rejection_of_a_generated_sequence_leaves_the_tree_as_it_was` checks
that every rejection leaves the tree unchanged and that sequences reach all
24 rejection reasons with over one-third of steps accepted;
`the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence` checks
after every step that visible orders match `scene` in view, layer, and
rectangle, that `Layer::Trusted` is empty on every output, that reserved
areas, popup parentage/bounds/cascades, visibility, and limits hold, that hit
tests and occlusion agree with `scene`, and that popup/submenu placements,
submenu bounds rejections, and parent-move/parent-hide cascade unplaces are
exercised; and `the_same_inputs_give_the_same_outcomes_and_the_same_scene`
runs each sequence twice. These sequences are deterministic generator
samples, not a bounded exhaustive enumeration of the tree's states.
