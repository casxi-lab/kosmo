# Accessibility tree and test queries

The framework core `kosmo-ui` describes its controls as an accessibility
tree: in each round in which a surface has a layout, its accessibility pass
gives every control an AccessKit node, and a text input one more for the run
of its text, and works out, for each surface, the update from the tree that
the platform last took to the new one. The shell pushes the updates through
the platform interface, the headless backend keeps the whole tree of each
surface, and tests find the nodes of that tree by role and name with the
query of `kosmo-testkit`, so they query what the platform received rather
than positions on the screen. The tree is connected to no assistive
technology of the system, and there are no action requests.

AccessKit 0.25.2 is the node model: `kosmo-platform` depends on it, without
any of its features, and re-exports it as `kosmo_platform::accesskit`, and
`kosmo-ui` and `kosmo-testkit` use it through that re-export, without a
dependency of their own. Rounds and the shell are described in the
[framework runtime](runtime.md), and the platform port that takes the
updates, the tree that a backend keeps and the headless backend in the
[platform interface](platform-interface.md). The design rules are in the
[accessibility](../../architecture.md#accessibility), [control
tree](../../architecture.md#control-tree) and [numeric
representation](../../architecture.md#numeric-representation) sections of
the architecture.

## Using it

A control describes itself with `Control::accessibility(&self, state,
node)`, from its value and its presentation state. The framework hands it
a node filled with a default from the control's layout node, and the
control changes what it knows better. This is the entry of the controls of
a calculator's window in the tests on the headless backend,
`framework/backend-headless/tests/accessibility.rs`:

```rust
fn accessibility(&self, _: &(), node: &mut accesskit::Node) {
    match self {
        Part::Window => {
            node.set_role(Role::Window);
            node.set_label("Main");
        }
        Part::Input(text) => {
            node.set_role(Role::TextInput);
            node.set_label("Input");
            node.set_value(*text);
        }
        Part::Result(text) => {
            node.set_role(Role::Status);
            node.set_label("Result");
            node.set_value(*text);
        }
        Part::List => {
            node.set_role(Role::List);
            node.set_label("History");
        }
        Part::Item(_) => node.set_role(Role::ListItem),
    }
}
```

The list items keep the name that the default gives a text leaf, their
text. A test reads the tree that the backend kept through
`PlatformTestHooks::a11y_tree(surface)` and finds a node with
`kosmo_testkit::query::find`. This is the example of the documentation of
`find`, which `cargo test` runs:

```rust
use kosmo_platform::AccessibilityTree;
use kosmo_platform::accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use kosmo_testkit::query::{QueryError, find};

let named = |role, label: &str| {
    let mut node = Node::new(role);
    node.set_label(label);
    node
};
let mut list = named(Role::List, "History");
list.set_children(vec![NodeId(2), NodeId(3)]);
let tree = AccessibilityTree::new(TreeUpdate {
    nodes: vec![
        (NodeId(1), list),
        (NodeId(2), named(Role::ListItem, "1+2 = 3")),
        (NodeId(3), named(Role::ListItem, "1+2 = 3")),
    ],
    tree: Some(TreeInfo::new(NodeId(1))),
    tree_id: TreeId::ROOT,
    focus: NodeId(1),
})
.unwrap();

assert_eq!(find(&tree, Role::List, "History"), Ok(NodeId(1)));
assert_eq!(
    find(&tree, Role::Button, "Evaluate"),
    Err(QueryError::NotFound { role: Role::Button, name: "Evaluate".to_string() })
);
assert_eq!(
    find(&tree, Role::ListItem, "1+2 = 3"),
    Err(QueryError::NotUnique { role: Role::ListItem, name: "1+2 = 3".to_string(), count: 2 })
);
```

## Nodes and identifiers

The tree of a surface has one node for each control of the control tree, and
the root of the control tree is its root. A text input that gives its [text
run](#text-runs) has one node more, which stands below its own. The
framework adds no window node, since the bound of nodes of a tree,
`MAX_A11Y_NODES`, 4,096, equals the bound of controls, `MAX_WIDGETS`, and
one node more than the controls could pass it. A node is an AccessKit
`Node`, without a schema of its own. The identifier of a control's node is
its `WidgetId` as one `u64`, `NodeId(id.to_bits())`: these nodes and the
controls correspond one to one, a control keeps its node's identifier while
it keeps its identity, and the identifier of a removed control never comes
back, since removing a control increases its slot's generation and a slot at
its last generation is retired, as [the control
tree](runtime.md#the-control-tree) describes. The tree identifier of every
update is `TreeId::ROOT`, and the tree information that an update holds
names only the root, no toolkit.

The runtime has one control tree for all surfaces, so the trees of two
surfaces have the same nodes, which differ only in what the layout of each
surface gives them: their bounding boxes and scroll offsets and ranges.

### Text runs

A control whose entry gives its node the role `Role::TextInput` can also
return a `TextRunA11y` from `Control::accessibility_text_run(&self, state)`:
its text, the length in bytes of each grapheme cluster, and the anchor and the
focus of its selection as indices of clusters. The pass then adds a node with
the role `Role::TextRun` as the last child of the control's node:

- its identifier is `text_run_node_id(id)`, the identifier of the control's
  node with bit 63, `TEXT_RUN_NODE_ID_BIT`, set. That bit is never set in the
  identifier of a control, so no two nodes share one;
- its value is the text, its `character_lengths` are the lengths of the
  clusters, and its bounding box is that of the control. A cluster of more
  than 255 bytes is split, and lengths that do not divide the text at its
  characters are replaced by the length of each character;
- the `text_selection` of the control's node refers to it.

Text runs only take the room that the controls leave: the pass adds them, in
preorder, while the tree stays within `MAX_A11Y_NODES`. A text input beyond
that has its node without a text run and without a selection. For a control of
another role the pass does not ask for a text run. By default a control gives
none.

## The entry and the default mapping

The accessibility pass runs last in `Round::finish_with`, after the
drawing pass, and only in a round in which at least one surface has a
layout; then it calls `Control::accessibility` once for each control,
whatever the number of surfaces, and the node goes into the tree of every
surface with a layout. `Round::finish`, which has no layout pass, runs no
accessibility pass.

A control's node starts from its layout node:

| Layout node | Role | Name |
| --- | --- | --- |
| A text leaf | `Role::Label` | The leaf's text, all of it also when only its first line is drawn |
| A scroll container | `Role::ScrollView` | None |
| A scroll list | `Role::List` | None |
| A row, a column, a grid, a flex container, a fixed-height container, a band or a frame | `Role::GenericContainer` | None |
| A measured leaf, a fixed-size leaf or an empty leaf | `Role::GenericContainer` | None |

The mapping names every kind of layout node, so a new kind does not compile
before its default is chosen. A title of a frame is not taken as its name, and
nothing of the content of a [measured leaf](layout.md#measured-leaves) is in
its default node: the control's entry gives the role, the name and the value
that say what the leaf shows.

The entry may then change the role, the name, which is the node's
`label`, the value, the description and the state flags, such as
`disabled`, `read_only`, `selected` or `busy`, and it may set the
relation attributes of AccessKit, such as `labelled_by` or `controls`.
After the entry the framework sets what the control tree and the layout
give and clears what the first release does not use, whatever the entry
wrote there:

- it sets the children, those of the control in the control tree, in their
  order, with the [text run](#text-runs) after them, and the bounding box,
  the scroll offset and range and whether the node clips its children, as
  the next section describes;
- it clears the transform, the actions and child actions and the node's
  tree identifier: there are no action requests and no subtrees.

Everything else of the node passes as the entry wrote it, such as the
description of a disabled menu row, which is [the reason of its
command](controls.md#menus-submenus-and-modal-dialogs). Relation
attributes are pushed as written: neither the framework nor the platform
checks that they name nodes of the tree. The focus is not a property of a
node but of the update, as [focus](#focus) describes.

## Bounding boxes and scrolling

A node's `bounds` is its control's box in the coordinates of the surface:
the box's position moved by the positions of all its ancestors and back by
their scroll offsets, the geometry that [hit
testing](runtime.md#hit-testing) reads, neither clipped by the ancestors'
boxes nor transformed. Positions and sizes are whole numbers of 1/64 pixel,
added as integers and converted once to pixels as `v as f64 / 64.0`, which
is exact for every value that a layout can hold.

A scroll container's node also has its offset along its axis, `scroll_y`
for a vertical and `scroll_x` for a horizontal container: the request of
its node brought into the range of its content, as the layout pass gives
it. Its range starts at 0, `scroll_y_min` or `scroll_x_min`, and ends at
the length of its content less its own along the axis, or at 0 when the
content is shorter, `scroll_y_max` or `scroll_x_max`, and the node clips
its children. No node scrolls across its axis, and no other node scrolls.
The node of a [scroll list](layout.md#scroll-lists) clips its children too, but it
has no offset and no range: the heights of the children not in view are not known.
Those children keep their nodes, without `bounds`, and so do the controls in them.
Controls that say how many items such a list has, with `set_size_of_set` on its
node, and which one each is, from 0, with `set_position_in_set`, tell where the
reader is in it.

## Updates

For each surface with a layout, in the order of the surfaces, the pass
compares the nodes and the focus that it built with the tree of the
latest update that it gave for the surface, which the runtime keeps only
for this comparison, and `Output::accessibility` holds at most one
`TreeUpdate` for the surface:

- the first update of a surface, and the first after
  `Runtime::push_failed` for it, holds every node and the tree
  information;
- an update whose root differs from the tree's holds the tree information
  of the new root;
- otherwise an update holds only the nodes whose content differs, new
  nodes and parents whose children changed among them; removed nodes are
  not listed, and the platform drops the nodes that are no longer
  reachable from the root;
- every update holds the focus;
- when no node and not the focus differs, there is no update.

The pass compares the nodes that it built, not the controls or their
presentation states, so a change that a control makes through interior
mutability is pushed too, unlike its frame, which a round draws only after
the changes that [rounds](runtime.md#rounds) list. A surface without a
layout in the round gets no update and keeps the tree of its latest one,
on the platform and in the runtime. The same rounds give the same updates
byte for byte.

The shell pushes the updates through `AccessibilitySink::update` in their
order, after the passes and before it presents the frames, also for a
surface whose buffer is presented and not released. The headless backend
keeps the tree of each surface as an `AccessibilityTree`, built from the
updates in order, which `a11y_tree` returns, and refuses an update beyond
`MAX_A11Y_NODES` with `Exhausted`, as [the
contract](platform-interface.md#the-contract) states.

## When a push fails

When the platform refuses an update, the shell tells the runtime through
`Runtime::push_failed` for that update's surface and for the surface of
each update after it, so that the next update of each holds the whole
tree; the surfaces of the updates before it keep their trees. The shell
then presents no frame of the round: every frame joins the pending region
of its surface, as a frame that fails to present does, and `run_round`
returns the error, so that the next round pushes the whole trees and draws
the frames again. A driver that pushes `Output::accessibility` itself calls
`Runtime::push_failed` in the same way.

## Focus

The focus of every update is the node of the control that the view marks
as focused, or the root when the view marks none; a test reads it back as
`AccessibilityTree::focus()`. A region has no focus navigation in the
first release, so the focus of the tree moves when the application's view
marks another control as focused, for example the result line after
Execute.

The focus of the surface does not change the tree's focus: AccessKit's
focus is the node that has the keyboard focus while the window holds it,
and whether the window holds it is not part of the tree but a state that
a platform adapter reports beside it. So the surface losing focus and
gaining it again, with a new focus generation, changes neither the tree's
focus nor its nodes and by itself pushes no update. The tree does not
depend on what the region's root learns of focus either: the region's root
learns only the focus changes that arrive while it exists, as
[focus](runtime.md#focus) states, so on the headless backend, which
focuses its main surface before the first view tree, the region's root is
not told that its surface holds focus, and the first tree still focuses
the control that the view marks.

## Queries

`kosmo_testkit::query::find(tree, role, name)` returns the identifier of
the one node of `tree` whose role is `role` and whose name is `name`. A
node's name is its `label`, compared with `name` exactly, letter case
included; a node without a label has no name, and no query finds it. The
nodes are visited in the order of their identifiers. A query fails with
one of two distinct values, whose messages differ as well:

| Error | When | Message |
| --- | --- | --- |
| `QueryError::NotFound { role, name }` | No node has both the role and the name | `no node has the role Button and the name "Evaluate"` |
| `QueryError::NotUnique { role, name, count }` | `count` nodes, at least 2, have both | `2 nodes have the role ListItem and the name "1+2 = 3", not one` |

The query takes the tree that a backend kept, which
`PlatformTestHooks::a11y_tree(surface)` returns: `None` before the
surface's first update, so a test fails there instead of querying. The
query reads only the tree; `kosmo-testkit` depends neither on `kosmo-ui`
nor on AccessKit directly, and `kosmo-sdk` re-exports it only with its
feature `call-probes`, which only the command line turns on.

## Limits

- The tree is connected to no assistive technology of the system: no
  AccessKit platform adapter is a dependency, the platform interface and
  the backends implement none of AccessKit's handler traits, and there are
  no action requests, so nothing operates a control through the tree.
- The tree cannot tell whether its surface holds focus: its focus is the
  control that the view marks also while the surface does not hold focus.
- The accessibility pass builds the node of every control in every round
  in which a surface has a layout, and compares the nodes of each surface
  with its tree as of the latest update, also when nothing changed; the
  runtime keeps a copy of the latest tree of each surface for this.
- A surface that a round does not lay out keeps the tree of its latest
  update, on the platform and in the runtime, until a round lays it out
  again.
- A push that keeps failing keeps the frames of every round waiting in the
  pending regions of their surfaces, and nothing is presented until a push
  succeeds.
- Rows, columns and other containers and measured leaves have no name unless
  their control gives one, and the framework does not check that every
  control of an application has a role and a name: the application's tests
  do. Those of the one-line calculator `kosmo-calc`, in
  `desktop/calc/tests/resubmitted_line.rs`, check every node of every tree
  that the runs of its scripts `cancel.script` and `late.script` leave.
- Relation attributes are pushed as the entry wrote them, and nothing
  checks that they name nodes of the tree.
- `kosmo-testkit` is not an export crate, and `desktop/` depends on
  `framework/` only through its export crates, so the tests of `desktop/`
  reach the query only through the re-export of `kosmo-sdk`, which its
  feature `call-probes` turns on: they query trees only in builds whose
  command line turns that feature on.

## Requirements

The tests are in `framework/ui` and `framework/testkit`, the unit tests in
the `tests` modules under `src/` (named here with their module, such as
`access::tests::…`), in `framework/ui/tests/text_model.rs`, and in
`framework/backend-headless/tests/accessibility.rs`, whose tests run
the shell on the headless backend and need its test hooks. No test sleeps
or reads the wall clock.

1. Each of eight kinds of control has its role, name and state in the
   first update, which holds every node and the tree information, and a
   second round that changes that state pushes only its node: a window
   named `Main`, which is the focus without a focused control and whose
   second update holds no node and only the focus of its child; a label
   named by its text, disabled by its presentation state; a one-line input
   named `Input` with its text as its value, then read only; a list item
   named by its text below a list, then selected; a scroll container
   named `History` with its offset 30 and range 0 to 70, then 70, whose
   second update also holds its column and the six leaves that moved with
   it; a result line named `Result` with its value, then busy; a list
   named `History` with its items in order, whose second update holds the
   list and the new item; and a button named `Evaluate` without actions,
   then disabled. Tests: `access::tests::`
   `a_window_is_focused_until_the_view_marks_its_child`,
   `a_label_is_named_by_its_text_and_disabled_by_its_state`,
   `a_one_line_input_has_its_text_as_value_and_becomes_read_only`,
   `a_list_item_is_named_by_its_text_and_becomes_selected`,
   `a_scroll_container_gives_its_offset_and_range_and_moves_its_content`,
   `a_result_line_has_its_value_and_becomes_busy`,
   `a_list_names_its_items_in_order_and_takes_a_new_one`,
   `a_button_is_named_and_becomes_disabled_without_actions`. The first
   test checks that the first update is whole, and requirement 3 checks
   every first update.
2. A round without a layout pass gives no update, and the next round with
   one pushes only what changed meanwhile. Test:
   `access::tests::a_round_without_a_layout_pass_gives_no_update_and_keeps_the_pushed_tree`.
3. In 1,000 groups of up to 64 random rounds from fixed seeds, over one or
   two surfaces whose sizes change and with random changes of the
   controls, their names, values, states, scroll requests, focus and
   region marks, nothing panics, and after every round each update was
   taken by an `AccessibilityTree`, the tree of each surface with a layout
   has a node for each control and no other, since no control of this test
   gives a text run, with children in order, the control tree's root and
   no identifier of a removed control, equals the whole tree built anew,
   has the focused control or the root as its focus, and has the bounding
   boxes and scroll values of the layout, without a box for a control that a
   scroll list left out; each update held every node when
   it was the first, came after a dropped one or had another root, was
   left out when nothing changed and otherwise held exactly the nodes that
   changed; and two runs of each group give the same updates byte for
   byte. Test:
   `access::tests::random::random_rounds_keep_the_accessibility_trees_in_step_with_the_controls`.
4. The shell pushes the updates of an output before it presents the
   frames, in their order; when a push fails, the frames of the round
   wait in their pending regions and the next push of that surface, and
   of the surfaces after it, holds the whole tree, while a surface before
   it keeps its tree; a surface whose buffer is presented still gets its
   update. Tests: `shell::tests::`
   `the_updates_and_frames_of_an_output_go_to_the_platform_in_order`,
   `a_push_that_fails_keeps_the_frames_and_the_next_push_is_whole`,
   `a_push_that_fails_resets_its_surface_and_those_after_it_and_keeps_every_frame`,
   `a_push_while_the_buffer_is_presented_is_made_and_a_failed_one_keeps_the_frame`.
5. On the headless backend, the first round of a calculator's window on a
   main surface of 100 × 60 pixels pushes the whole tree and presents the
   frame, which the backend keeps, and the rounds until the backend is
   idle push and draw nothing. Test: `tests/accessibility.rs`:
   `a_round_on_the_headless_backend_pushes_the_tree_and_presents_the_frame`.
6. A query finds the one node of a role and a name; a node that the tree
   lacks is not found, two nodes of one role and name are not unique, and
   the two failures differ in value and message; another role or the name
   in another letter case is not found; before the first push there is
   no tree to query; and a node without a label is found neither by an
   empty name nor by its value, a label with a space before the name does
   not match, and `count` is the number of every match. Tests:
   `tests/accessibility.rs`:
   `a_query_finds_the_one_node_of_a_role_and_name`,
   `a_query_for_a_node_that_the_tree_lacks_is_not_found`,
   `a_query_that_matches_two_nodes_is_not_unique_and_differs_from_not_found`,
   `a_query_needs_both_the_role_and_the_name_letter_for_letter`,
   `before_the_first_push_there_is_no_tree_to_query`;
   `query::tests::a_node_without_a_label_has_no_name_and_the_count_is_every_match`
   in `kosmo-testkit`; and the example of `find`, which `cargo test` runs.
7. The tree's focus follows the view's focus mark: the first push focuses
   the input, and after the application handles Execute and marks the
   result line, a later update holds the result line's node as its focus,
   which the query finds by role and name; focus leaving and entering the
   surface pushes nothing and keeps the tree's focus, although the
   region's root learns both changes; and the first tree on a surface that
   already holds focus focuses the view's focused control, while the
   region's root is not told. Tests: `tests/accessibility.rs`:
   `the_focus_of_the_tree_follows_the_focus_mark_of_the_view`,
   `focus_leaving_and_entering_the_surface_pushes_nothing_and_keeps_the_focus`,
   `the_first_tree_on_a_focused_surface_focuses_the_views_focused_control`;
   and, for a view without a focused control, the first test of
   requirement 1.
8. The tree that a backend keeps applies the updates in order, and refuses
   an incomplete first update and an update beyond its bound of nodes, as
   requirements 13 and 14 of the [platform
   interface](platform-interface.md#numbered-requirements) and the tests
   of `AccessibilityTree` in [the headless
   backend](platform-interface.md#the-headless-backend) state.
9. The node of a measured leaf is a generic container without a name, a
   value or children, with the box that the content gave, until the entry of
   its control gives it a role and a name. Test:
   `access::tests::a_measured_leaf_has_no_role_or_name_but_those_that_its_control_gives`.
   That the mapping names every other kind of layout node is checked by the
   compiler, since its `match` in `framework/ui/src/access.rs` has no arm for
   the rest.
10. A text input that gives a text run has a text run node below its own,
    with the text, the lengths of its clusters and the selection; a changed
    selection or text updates only the nodes concerned; the node goes with
    its control; it is left out when the controls fill the bound of nodes;
    and a control of another role gets none. Tests: `tests/text_model.rs`,
    module `a11y_text_run`:
    `text_input_emits_deterministic_text_run_child_and_selection`,
    `overlong_grapheme_clusters_split_into_u8_chunks_and_adjust_selection`,
    `text_run_updates_incrementally_and_cleans_up_on_removal`,
    `synthetic_text_run_respects_max_a11y_nodes_cap`,
    `non_text_input_role_does_not_emit_synthetic_text_run`. The text run of an
    input that is not in view has no bounding box:
    `access::tests::an_input_that_is_not_in_view_has_a_text_run_without_a_place`.

The layout and deps steps of `cargo xtask check` keep the dependencies
as this page states them: the allow entries of `layout.toml` give AccessKit
only to `kosmo-platform`, without default features or features, and the
allowlist of `framework/` admits AccessKit and its one dependency, uuid,
only as dependencies that `kosmo-platform` brings in. So a direct
dependency of another crate on AccessKit, a feature of it or a package of
an AccessKit platform adapter fails the check, as [the fetch and deps
steps](../../../CONTRIBUTING.md#the-fetch-and-deps-steps) describe; the
deps step prints the allow entries that would admit such a change, and
review rejects a change that rewrites them so.

## Running the tests

From the repository root, the first command runs the tests of the
accessibility pass in `kosmo-ui`, the second those of the shell, the third
the tests on the headless backend, the fourth the unit test of the query
and the last its example:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui access::
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui shell::tests
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-backend-headless --features test-hooks --test accessibility
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-testkit --lib query
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-testkit --doc query
```

`cargo xtask check` runs all of them, the tests on the headless backend in
the pass that builds the backend with its test hooks.
