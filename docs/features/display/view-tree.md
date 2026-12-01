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

In the display server, which is planned, the outer layer of the trusted
core will register each view that a client creates, turn each decision of
the window policy into an input of the view tree and count the rejections
that come back, and the compositor `kosmo-compositor` will read the scene;
so far tests drive the library directly. The crate is pure core: `no_std`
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

`ViewTree::new` builds a tree from the sizes of its outputs and its
`Limits`. `ViewTree::step` is the only function that changes it: it takes
one `Input`, a registration, a placement, a stacking order, a destruction
or a session close, and returns `Outcome::Accepted` or
`Outcome::Rejected` with the reason. The queries take `&self`. This is the
example of the documentation of `ViewTree`, which `cargo test` runs:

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

The placement constraints fix which views a layer takes:

- Application views go only into the application layer, and the shell's
  views only into the shell layer. The kind of a view, `ViewKind`, fixes its
  layer, which `ViewKind::layer` gives.
- The background and overlay layers take no view.
- The trusted layer is above every other layer and is kept for content that
  the display server draws itself. No view of a session ever goes into it,
  and it is empty, since the server draws nothing there yet.

A placement into any layer other than the one of the view's kind is
rejected with `LayerNotAllowed`.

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
- Outputs are given when the tree is built, and the key of an output is
  its position, from 0, in that list.

## Registration and quotas

`Input::Register { view, session, kind }` registers a view that a client
created, with its key, the key of its session and its kind, application or
shell. A registered view is not in the scene until it is placed; `view`
returns its session, its kind and its placement, `None` before the first
one. The checks, in the order in which they give the reason of a rejection:

1. the key is greater than every view key registered before
   (`ViewKeyNotGreater`);
2. the session has fewer views than its quota, `Limits::views_per_session`
   (`SessionQuotaFull`);
3. the tree has fewer views than its limit, `Limits::views` (`TreeFull`).

A view counts toward the quota of its session and the limit of the tree,
placed or not, until it is destroyed or its session closes; then its room
is free again. `view_count` and `session_view_count` give the counts.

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
3. the layer is the one of the view's kind (`LayerNotAllowed`);
4. the rectangle is not empty: neither its width nor its height is 0
   (`EmptyRect`);
5. the rectangle lies entirely inside the output: its right edge is at most
   the output's width and its bottom edge at most its height
   (`OutsideOutput`).

A rectangle that reaches beyond its output is rejected, never clipped. A
view placed for the first time, or moved to another output, goes on top of
its layer there; a view's kind fixes its layer, so a view moves only
between outputs. A view placed again in the same layer of the same output
keeps its place in the stacking order and only takes the new rectangle.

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
the permutation of a layer without views, so an empty order of the
background, overlay or trusted layer is accepted and changes nothing, as
the current order of a layer does. The length of an order is compared
first, so the work of a step stays bounded by the views placed in the
layer, however long the order is. `stacking_order` gives the order of a
layer of an output, from the bottom.

## Destruction and closed sessions

`Input::Destroy { view }` removes a view that a client destroyed, placed or
not; it is rejected with `UnknownView` when the view is not registered.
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
- `view`, `view_count`, `session_view_count`, `stacking_order`,
  `output_size` and `limits` read the views, their counts, the order of a
  layer, the size of an output and the limits the tree was built with.
  `stacking_order` and `output_size` give `None` for an unknown output.

Hit tests and occlusion read only the rectangles and the order of the
views, never pixels or opacity.

## Rejections

`step` returns an `Outcome`, which must be used: `Accepted`, or
`Rejected` with one of nine reasons. Each input is checked in full before
anything changes, so a rejected input leaves the tree exactly as it was.
`ViewTree` is `Clone` and `Eq`, so a test compares the tree after a
rejected step with a copy taken before it. The tree keeps no count of
rejections: the outer layer of the trusted core counts those it gets back,
so the decisions that the view tree rejects are counted there.

| Reason | Input | When |
| --- | --- | --- |
| `ViewKeyNotGreater` | Registration | The key is not greater than every view key registered before |
| `SessionQuotaFull` | Registration | The session already has as many views as its quota allows |
| `TreeFull` | Registration | The tree already has as many views as its limit allows |
| `UnknownView` | Placement, destruction | The view is not registered: it never was, or it was destroyed or its session closed |
| `UnknownOutput` | Placement, stacking order | No output has the key |
| `LayerNotAllowed` | Placement | The layer is not the one of the view's kind |
| `EmptyRect` | Placement | The rectangle's width or height is 0 |
| `OutsideOutput` | Placement | Part of the rectangle lies outside the output |
| `NotAPermutation` | Stacking order | The order is not a permutation of the views placed in that layer of that output |

When an input breaks several rules, the reason is the one of the first
check, in the orders that the sections above list. The reasons are coarse:
a placement into the trusted layer gives the same reason as one into any
other layer that the view may not use, and every faulty stacking order
for an existing output gives `NotAPermutation`.

## Building a tree and its bounds

`ViewTree::new(outputs, limits)` takes the sizes of the outputs, a slice
of `Size`, and the `Limits`: `views`, the most views registered at once
over all sessions, and `views_per_session`, the view quota of each
session. It returns the tree, with every layer empty and no view, or the
first problem of its arguments, as a `ConfigError`, in this order:

- `NoOutput`: the list of outputs is empty;
- `EmptyOutput` with the key of the first output whose width or height is
  0, since no rectangle could be placed on it;
- `ZeroLimit`: a limit is 0, which would refuse every view.

The tree holds at most `views` views, and its stacking orders hold each
placed view once, so no collection grows beyond the limits and the outputs
that the tree was built with, and the work of a step is bounded by them.
Building a tree reserves no room, so the largest limits, `usize::MAX`, are
accepted. Besides the outputs and limits it was built with, its views,
their placements and the orders, the tree keeps only the greatest view key
registered so far: no counters, no clock and no history. The same inputs
always give the same outcomes and the same scene, and no input makes the
tree panic: its arithmetic cannot overflow, and it neither unwraps a value
that comes from an input nor indexes out of bounds.

## Limits

- The background and overlay layers take no view of any kind. Views for
  them, such as pop-ups in the overlay layer, come with a change of the
  placement constraints.
- The trusted layer exists but is empty: the display server's [trusted
  presentation](../../architecture.md#trusted-presentation), which will
  draw the trusted indicator area and the stop and switch entries there,
  is planned.
- The outputs are given when the tree is built and never change: no input
  adds or removes an output or changes its size.
- Views have no input regions and no opacity: protocol v0 has neither, so
  hit tests and occlusion use the whole rectangle of each view. An input
  region would be a pending property of a surface that a later protocol
  revision adds as a request of its own, as the
  [messages](../../architecture.md#messages) of protocol v0 state.
- There is no reserved screen area. Once one is configured, with the
  trusted indicator area, no layer other than the trusted layer may
  intersect it; the view tree does not check this yet.
- The tree trusts the outer layer to keep session keys apart: since it does
  not remember closed sessions, it accepts a view registered for the key of
  a session that has closed.
- No display server uses the tree yet: the outer layer that registers
  views and passes decisions on, the window policy module `kosmo-wm` and
  the compositor are planned.
- Level A1 in the [components](../../architecture.md#components) table asks
  pure state machines for a bounded exhaustive enumeration of their states
  instead of fuzz tests. The view tree does not have one yet; the generated
  sequences of its tests are samples and do not stand in for it.

## Requirements

The tests are in `display/scene`: the unit tests in the `tests` module of
`src/geometry.rs` (named here with their module, such as
`geometry::tests::…`), the examples of the crate documentation, and the
integration tests in `tests/` (named with their file), which build trees
with the helpers of `tests/support/mod.rs`. Every negative test of the
first nine requirements checks the reason of the rejection and that the
tree equals a copy taken before the step; the negative tests of the last
three are queries, and check that the tree is unchanged after them.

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
4. An application view is placed only in the application layer and a shell
   view only in the shell layer; a placement into another layer is
   rejected and changes nothing. Positive: `tests/placement.rs`:
   `an_application_view_is_placed_in_the_application_layer`; negative:
   `tests/placement.rs`:
   `an_application_view_in_the_shell_layer_is_rejected`. Further tests:
   `tests/placement.rs`:
   `a_shell_view_in_the_application_layer_is_rejected`; `tests/layers.rs`:
   `each_kind_of_view_goes_only_into_its_own_layer`.
5. The background and overlay layers take no view: after application and
   shell views are placed, the scene has no entry in either, and a
   placement into either is rejected and changes nothing. Positive:
   `tests/layers.rs`:
   `after_placing_application_and_shell_views_the_background_and_overlay_layers_are_empty`;
   negative: `tests/layers.rs`:
   `an_application_view_in_the_background_layer_is_rejected`. Further test:
   `tests/layers.rs`:
   `no_kind_of_view_goes_into_the_background_overlay_or_trusted_layer_placed_or_not`.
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
   `no_kind_of_view_goes_into_the_background_overlay_or_trusted_layer_placed_or_not`,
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
   first time, or moved to another output, goes on top of its layer there;
   a view's kind fixes its layer, so a view never moves to another layer. A
   view placed again in the same layer of the same output keeps its place
   in the stacking order and only takes the new rectangle.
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

The tests in `tests/construction.rs` check the arguments that building a
tree takes and refuses. The tests in `tests/sequences.rs` step new trees
through generated input sequences, from the fixed seeds `SEEDS`, 32 of
them, with `STEPS`, 300, steps each, on two small outputs, with few keys
and small limits: `every_rejection_of_a_generated_sequence_leaves_the_tree_as_it_was`
checks that every rejection leaves the tree as it was and that the
sequences reach all nine reasons;
`the_rules_of_the_tree_hold_after_every_step_of_a_generated_sequence`
checks after every step that each placed view is in the scene of its
output once, in the layer of its kind, with a rectangle that is not empty
and lies inside the output, that the stacking order of each layer of each
output holds exactly the views of that layer in the scene, in the same
order, that the background, overlay and trusted layers are empty, that
the limits hold, and that hit tests and occlusion agree with the scene at
the corners of each rectangle and of the output and at the pixels just
outside them; and
`the_same_inputs_give_the_same_outcomes_and_the_same_scene` runs each
sequence twice. The sequences are samples from a generator, not an
exhaustive enumeration of the states of the tree.
