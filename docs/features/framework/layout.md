# Layout and design tokens

The framework core `kosmo-ui` lays out its control tree with rows, columns,
weighted grids, flex containers, token-derived fixed-height containers,
painted bands and frames, scroll containers, scroll lists and leaves whose
content measures itself, aligns text by baseline, and finds the control at a point
of a layout after scrolling. Controls take their spacings, font sizes,
component sizes and colours from an `Appearance` table of design tokens
(`ContrastMode` × `FontTier`). The layout is a pure function of the controls
with their presentation states, the constraint of the root, the table of
tokens and the text metrics of a font set, and the layout pass of each round
lays every surface out with it, laying out again only what changed. The same
input gives the same layout tree byte for byte on every run and every host,
and the tests pin layout trees and rendered scenes as goldens.

The layout uses the font set of [`kosmo-text`](text.md) for text and the
fixed-point geometry of `kosmo-types`, and it is written in kosmo without a
general layout library. Rounds, the shell and the drawing pass that reads
the layout are described in the [framework runtime](runtime.md). The design
rules that the layout follows are in the [layout
pass](../../architecture.md#layout-pass), [dispatch and hit
testing](../../architecture.md#dispatch-and-hit-testing) and [numeric
representation](../../architecture.md#numeric-representation) sections of
the architecture.

## Using it

A control gives its layout node with `Control::layout`, from its value and
its presentation state; by default it is `Node::Empty`. `layout(tree,
constraint, tokens, fonts)` lays the control tree `tree` out under the
`Constraint` of its root and returns a `LayoutTree`, one `TreeBox` for each
control in preorder, the drawing order. `LayoutTree::result` gives the
`LayoutResult` that hit testing and the drawing pass read, and
`LayoutTree::text` writes the tree as text. The layout pass of a round
gives each surface the layout tree of `layout`, laying out again only what
changed, and `Runtime::layout(surface)` gives it.

Rows and columns take their spacing and padding as spacing tokens, so a
length in pixels does not compile in their place. These are examples of the
crate documentation, which `cargo test` runs; the first fails to compile, as
it should:

```rust
use kosmo_types::Fx;
use kosmo_ui::Row;

let row = Row::new().spacing(Fx::from_units(512));
```

```rust
use kosmo_ui::{Row, RowAlign, Space};

let row = Row::new().spacing(Space::M).padding(Space::L).align(RowAlign::Baseline);
```

```rust
use kosmo_ui::{ColorToken, FontSize, Space, TOKENS};
use kosmo_render::Color;

assert_eq!(TOKENS.space(Space::M).units(), 8 * 64);
assert_eq!(TOKENS.font_size(FontSize::Body).units(), 16 * 64);
assert_eq!(TOKENS.color(ColorToken::Accent), Color::opaque(0x1F, 0x5F, 0xBF));
```

## The layout protocol

A parent passes each child a constraint, the smallest and the largest size
that the child may take; the child reports its size and, if it has one,
its baseline; and the parent places it. Every box takes its natural size
brought into its constraint. Where its natural size exceeds the largest
size along an axis, the box takes the largest size and marks the overflow
of that axis in the layout tree, and its children keep their natural sizes
and positions: nothing is clipped silently and nothing shrinks. The nodes
are:

| Node | What it lays out |
| --- | --- |
| `Node::Row(Row)` | The control's children from left to right |
| `Node::Column(Column)` | The control's children from top to bottom |
| `Node::Grid(Grid)` | The control's children into up to 8 weighted columns with row and column gaps |
| `Node::Flex(Flex)` | Fixed (`weight = 0`) and proportional (`weight > 0`) children along `Axis::X` or `Axis::Y`; fixed children can have limits |
| `Node::FixedHeight(FixedHeight)` | The control's first child bounded to a height derived from a `FontSize` line multiple or `SizeToken` |
| `Node::Scroll(Scroll)` | The control's first child, its content, moved by the scroll offset along one axis |
| `Node::ScrollList(ScrollList)` | Those of the control's children that are in view, from top to bottom, as [scroll lists](#scroll-lists) describes |
| `Node::Frame(Frame)` | A padded painted container with an optional laid-out title header above vertically stacked children |
| `Node::Band(Band)` | A painted 1D band along `Axis::X` or `Axis::Y` with cross-axis thickness from a `SizeToken` |
| `Node::Text(Text)` | A paragraph in one of the two interface fonts at a font size token, drawn in a colour token |
| `Node::Measured { leaf, size }` | A leaf whose content measures itself at a font size token, as [measured leaves](#measured-leaves) describes |
| `Node::Fixed(Size)` | A leaf of this size |
| `Node::Empty` | A leaf of size zero, the node of a control that gives none |

Text, measured, fixed-size, band and frame nodes draw, and so do a grid with
`Grid::painted` and a flex container with `Flex::painted`; rows, columns, other
grids and flex containers, fixed-height
containers, scroll containers, scroll lists and empty leaves do not, so the
drawing pass does not call their `Control::draw` and hit testing never finds
them. A leaf's children, and the children of a scroll or
fixed-height container after its first, are laid out with the tight
constraint of size zero and placed at the origin of their parent, so they
take no room.

All coordinates are `Fx` values in 1/64 pixel. A constraint, the size of a
fixed-size leaf or of a paragraph and the absolute value of a scroll request
and of the offset that a scroll list asks for are at most `MAX_LAYOUT_INPUT`,
$2^{18}$ pixels, and so are the spacings of the table of tokens, whose font
sizes must be sizes that `kosmo-text` lays out. The size and the baseline that
the content of a measured leaf gives are cut to this bound instead. An input
beyond its range, a constraint whose smallest size exceeds its largest, or a
table of tokens out of its range makes the whole layout return
`LayoutError::InputOutOfRange`, and a sum of lengths, or a position that the
text layout gives, that does not fit makes it return `LayoutError::Overflow`;
the layout never panics.

## Rows and columns

`Row::new()` places its children side by side, each at its own size, from
its left padding, with its spacing between them; `Column::new()` does the
same from top to bottom. `spacing(space)` and `padding(space)` take a
`Space` token, and without them a row or column has neither. A row passes
each child a width from 0 to `MAX_LAYOUT_INPUT` and a height from 0 to its
own largest height less its padding above and below, and a column does the
same across the other axis. The natural size of a row or column is the
size of its children with the spacing and padding.

Children are aligned across a row by `RowAlign::Start`, the default,
`Center` or `End`, and across a column by `Align::Start`, `Center` or
`End`. A centred child takes half its free room, rounded by
`kosmo_types::round`. Nothing stretches, and children do not wrap.

## Baselines

A text leaf has the baseline of its first line, and a measured leaf the
baseline that its content gives. A row or column has the
baseline of its first child that has one, moved by the child's position;
fixed-size and empty leaves have none. A row aligned by
`RowAlign::Baseline` puts the baselines of its children at one height, and
a child without a baseline puts its bottom edge there; its content is then
as tall as the largest height above the baseline and the largest height
below it together. Text of two sizes or two fonts, a column of lines and a
paragraph of several lines thus share the baseline of their first lines, and
measured leaves stand on it with theirs.

## Text leaves

`Text::new(text, font, size)` lays out `text` in `Font::Sans`, Fira Sans,
or `Font::Mono`, Fira Mono, at the `FontSize` token `size`, and
`color(color)` names its `ColorToken`, by default `ColorToken::Text`. The
paragraph breaks its lines at the largest width of the leaf's constraint
and at the line breaks of its text, and its natural size is the size of the
paragraph. With `first_line()` it is only the first line of this paragraph: the
leaf is one line high whatever its width is, and the words that do not fit are
not shown, while the accessibility node still has them. The layout tree keeps the paragraph, as a `LaidText`, for the
drawing pass, and `DrawContext::text` hands it to the control.

## Measured leaves

A control whose content is neither a text nor a box of a known size gives
`Node::Measured { leaf, size }`: a `Leaf`, which holds a value that implements
`Measure`, and the `FontSize` token to measure it at. The layout pass measures
the content and keeps the result, and the control draws from what was kept, so
nothing is computed twice. This control shows a tally of strokes, broken into
rows at the width that there is:

```rust
use kosmo_types::{Fx, Point, Rect, Size};
use kosmo_ui::{
    App, ColorToken, Control, DrawContext, FontSize, Kind, Leaf, Measure, MeasureContext,
    Measured, Node,
};

#[derive(Debug, PartialEq, Eq)]
struct Tally {
    strokes: u8,
}

impl Measure for Tally {
    /// The top-left corner of each stroke.
    type Boxes = Vec<Point>;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Vec<Point>> {
        let height = cx.font_size(size).units();
        let step = height / 4;
        let in_a_row = (cx.max_width().units() / step).max(1);
        let strokes = i32::from(self.strokes);
        let boxes = (0..strokes)
            .map(|at| Point::new(
                Fx::from_units(at % in_a_row * step),
                Fx::from_units(at / in_a_row * height),
            ))
            .collect();
        let rows = (strokes + in_a_row - 1) / in_a_row;
        Measured {
            size: Size::new(
                Fx::from_units(strokes.min(in_a_row) * step),
                Fx::from_units(rows * height),
            )
            .unwrap_or(Size::ZERO),
            baseline: Fx::from_units(height),
            boxes,
        }
    }
}

#[derive(Clone)]
struct Strokes(Leaf);

impl<A: App> Control<A> for Strokes {
    type State = usize;

    fn kind(&self) -> Kind {
        Kind::new("strokes")
    }

    fn layout(&self, _: &usize) -> Node<'_> {
        Node::Measured { leaf: &self.0, size: FontSize::Body }
    }

    fn draw(&self, cx: &mut DrawContext<'_, usize>) {
        let Some(strokes) = cx.measured::<Tally>() else {
            return;
        };
        let bar = Size::new(Fx::from_units(64), Fx::from_units(12 * 64)).unwrap_or(Size::ZERO);
        for &at in strokes {
            cx.fill_rect(Rect::new(at, bar), ColorToken::Text);
        }
    }
}
```

A view gives the control as `Strokes(Leaf::new(Tally { strokes: 7 }))`.

**What the content gets.** `Measure::measure(&self, size, cx)` reads only the
content, the token `size` and its `MeasureContext`:

- `max_width()` is the largest width that the box can take: the largest width
  of the leaf's constraint. It is `MAX_LAYOUT_INPUT` where the parent sets no
  limit, as a row does, and can be zero.
- `font_size(size)` is the value of a font size token in the round's table.
- `reduced_size(size, step)` is that value reduced by a step, for text that is
  smaller than the text around it: 72% of it for `Reduction::First` and 58%
  for `Reduction::Second`, rounded to the nearest 1/64 pixel, ties up, and at
  least 8 pixels.
- `fonts()` is the font set of the round, to lay text out with.
- `previous::<T>()` is the content and the boxes that the control had in the
  last layout, when they are of the same type and were measured with the same
  font set. That layout may have had other content, another font size token,
  width or table of tokens, so content that takes parts of the old boxes over
  stores in its boxes what they were measured from and compares. `previous`
  only saves work: the result has to be the same with it and without it.

A measure reads no clock, no presentation state and no data of the
application, so that the same input gives the same boxes; nothing checks this.

**What it returns.** `Measured` holds the natural `size`, the `baseline` from
the top of the box, and the `boxes`, a value of the type `Measure::Boxes`.

- A side of the size beyond `MAX_LAYOUT_INPUT` is cut to it, and the baseline
  to `MAX_LAYOUT_INPUT` above or below the top. This does not fail the layout.
- The box takes the size brought into its constraint. An axis along which the
  size that the content returned exceeds the largest size is marked as
  overflow, so a side that was cut to the bound is marked too.
- What the control draws outside its box is clipped, as for every control but [a
  text leaf](runtime.md#the-drawing-pass), so the size includes everything that has
  to be seen.
- A round moves the drawing of the leaf by at most half a pixel along each axis,
  so that its baseline and its left edge are on whole pixels, from the middle
  between two pixels to the right and down. The baselines of glyphs are always
  drawn on whole pixels and their left ends on quarters of a pixel, and without
  the move the lines and shapes around them would not go with them. The drawing is
  then clipped at the whole pixels around the moved box. The box itself, which
  hit testing and the layout tree give, stays where it is. The boxes around it
  still clip where they end, so a scroll container that ends exactly at the leaf
  can take off a part of a pixel. A leaf loses nothing when it leaves two pixels
  of room above and below what it draws, and when it also leaves such room at its
  sides, or is a whole number of pixels wide with its left edge on a whole pixel.
- A row with `RowAlign::Baseline` aligns the leaf by its baseline.

**When it is measured again.** The value of the content is its identity: there
is no version number. A layout compares the content with that of the layout
before, by `Eq`, and two clones of one `Leaf` are equal without a comparison.
The leaf is measured again when the content or the font size token differs,
when its constraint differs, and when the whole surface is laid out again. So
`Eq` has to see everything of the content that `measure` reads. A leaf of
another content type is never equal, and never gets the boxes of the old type.

**Where the boxes are.** The layout tree keeps the leaf and its boxes with the
`TreeBox` of the control until a later layout replaces them. Two layout trees
are equal only when their contents and boxes are, so changed boxes draw the
surface again. `DrawContext::measured::<T>()` gives the boxes to the drawing
entry, and `Context::measured::<T>()` the content and the boxes to a key
handler, which puts its key off while they may be out of date, as [keys that
wait](runtime.md#keys-that-wait) describes. `TreeBox::measured::<T>()` gives them to
whoever reads the layout of a surface. All three return `None` for a leaf that
holds another type. `LayoutTree::text` writes the size, the baseline and the
overflow of a measured leaf as for any box, but neither its content nor its
boxes, so a test that compares two layouts compares the trees with `==` as
well.

`Measure` and `Measure::Boxes` are `Debug + Eq + Send + Sync + 'static`,
because the shell of an application holds the layout and may move to another
thread. With `--features call-probes`, measuring a leaf records the
`kosmo-ui::measured_leaf` call probe.

## Scroll containers

`Scroll::new(axis, request)` lays out its first child, the content, with a
length from 0 to `MAX_LAYOUT_INPUT` along `axis`, `Axis::X` or `Axis::Y`,
and up to its own largest size across it, and takes the content's size
within its own constraint, without marking overflow; content wider than a
vertical container marks its own overflow. Its offset is the request
brought into the range from 0 to the content's length less its own, or 0
when the content is not longer. Hit testing and the drawing pass move its
children by the offset. Hit testing clips them to its box, and so does the drawing
pass, which only lets [the end of a text](runtime.md#the-drawing-pass) out of it.

The request is the control's to keep, usually in its presentation state.
After the layout pass of a round, `Control::scrolled(offset, state)` tells
each container's control the offset it got; a control that keeps its
request in its presentation state writes the offset back there, so that
requests beyond the range do not add up, and the layouts that the runtime
keeps follow the requests written back. The default writes nothing. A
change of the request alone moves only the container's content and lays
nothing out.

`Scroll::wrapping()` is for a container along `Axis::X` whose content has lines
that can be broken. A text that is its child breaks its lines at the container's
own largest width instead of nowhere, and `MeasureContext::wrap_width()` gives a
measured leaf that is its child the same width, while `max_width()` stays
`MAX_LAYOUT_INPUT`. So only what cannot be broken is wider than the container and
makes it scroll. Leaves farther inside, as in a column in the container, do not
get this width and break nowhere. In a container along `Axis::Y` it changes
nothing.

`Measure::reveal(boxes)` names a place in a measured leaf that the user moved to,
as a `Reveal`: its rectangle in the coordinates of the leaf, and the number
`turn` of the move. When a round lays out a leaf with another number than the last
that its control gave, however long ago, the runtime computes for each scroll
container around the leaf the offset at which the place is in the viewport, moving
it as little as possible, in whole pixels, and gives it to the container's control
through `Control::reveal(offset, state)`. So a control that shows other content
goes on counting. A place that is longer than the viewport is shown from its
start. Each move scrolls once, so a user who scrolls away from the place
afterwards stays there. `Control::reveal` does nothing by default; a control that
keeps its request in its presentation state writes the offset there.

## Scroll lists

`ScrollList::new(anchor)` is a viewport onto a column of children of any height,
such as the entries of a history, that lays out only the children in view. A
scroll container lays out all of its content, so each new entry, each change of
one and each size of the text costs as much as the whole of it.

- The list asks for a place, a `ListAnchor`: one of its children, by its key and
  its index, and how far the top of that child is from the top of the list. An
  offset from the start would need the heights of all children above. So a child
  in view stays where it is while others come, go or grow above it. When the child
  with the key is gone, the one at its index takes its place.
- The layout lays out the children from there, up and down, until the list is
  full, and brings the place into range: no room is left above the first child,
  nor below the last one unless all of them fit. `ScrollList::reveal(key)` brings
  one child into view with the least move, as a whole, or so that it fills the
  list when it is higher.
- After the layout pass `Control::listed(place, state)` tells the control the
  `ListPlace`: the first child in view as the anchor for the next layout, the
  most height that the list may have, whether it shows its start and its end, and
  where the revealed child is. A list without children is at its start. A control
  that keeps the anchor in its presentation state stays there, and one that adds
  steps to it stops at the ends that it was told. When several surfaces show the
  list, the first one that has it decides, and the others follow.
- The children not in view stay in the control tree and keep their identity and
  their state. Their boxes, and those of their descendants, have the size zero and
  are marked `TreeBox::skipped`. They are neither hit nor drawn, a scroll
  container in one keeps its offset, and their [accessibility
  nodes](accessibility.md#bounding-boxes-and-scrolling) have no bounding box. An
  input out of range in one of them fails the layout only when the list comes to
  that child while it looks for its place, which a layout against the one before
  need not do.
- Each child takes its height in whole pixels, so that the children keep their
  distances while the list moves. Where nothing limits the height of the list, as
  in a column, it lays out all of its children.
- With `--features call-probes` the layout of a list records the
  `kosmo-ui::scroll_list` call probe.

The view still builds every child, and the other passes still visit each of them,
so a scroll list is for tens or hundreds of children. A list that makes only the
children in view, for many thousands, is not there yet.

## Grids, flex, fixed-height containers, bands and frames

- **Weighted grids (`Node::Grid`)**: divide bounded width (minus padding and
  column gaps) across up to `MAX_GRID_COLUMNS` (8) positive integer column
  weights using exact 64-bit integer fixed-point division with deterministic
  1-unit remainder distribution from the left track. Each row takes the tallest
  cell height in that row; with `--features call-probes`, grid layout records
  the `kosmo-ui::grid` call probe. The control of a grid draws only when the
  grid is `Grid::painted`, and then below its cells.
- **Flex containers (`Node::Flex`)**: lay out fixed children (`weight == 0`)
  first along `Axis::X` or `Axis::Y`, then distribute remaining bounded
  main-axis room proportionally among positive-weight children. A vertical
  `Flex` passes its weighted child a bounded maximum height, enabling a nested
  vertical `Scroll` container to scroll independently below fixed headers.
  With `Flex::painted` its control draws, below its children, such as the ground
  of a panel whose list takes the height that is left.
  `Flex::limits` limits fixed children, each given as its index with a length
  `rest`, a `HeightSpec`, that it leaves for the others however long its content
  is: it gets at most the room that is left, less `rest`, or half of this room
  where that is more. They get their lengths in the order in which they are
  given, after the fixed children without a limit, the spacing and the padding,
  so the `rest` of one is for the limited children after it and for the weighted
  ones. A `Scroll` container as such a child is as long as its content while
  that fits, and scrolls it beyond that. A limit does nothing for a child with a
  weight and in a container without weighted children.
  `Flex::whole` names those of them that are shown as a whole or not at all, such as
  a line that can be missing in a low window. Such a child takes its turn among the
  limited ones. When its natural length leaves its `rest`, it gets that length.
  Otherwise its box is marked `TreeBox::skipped`, with those below it, as that of a
  child of a scroll list that is not in view, and the spacing beside it goes to the
  children that get their lengths after it. Those before it had all of the spacing
  taken off, so they are shorter by at most this one than without the child. The
  layout tries the child once in each round and does not try the others again, so the
  same input always gives the same layout. A reader of the screen still comes to it.
- **Fixed-height containers (`Node::FixedHeight`)**: resolve target height
  from `HeightSpec::Lines { size: FontSize, lines: u16 }` (multiples of
  `Tokens::line_height(size)`) or `HeightSpec::Token(SizeToken)` and pass that
  bounded maximum height to their first child, also enabling independent
  scrolling for a nested vertical `Scroll` container.
- **Painted bands (`Node::Band`)**: span a bounded main axis with cross-axis
  thickness from a `SizeToken` and `draws: true`; when placed along an
  unbounded axis (for example a vertical divider inside a row under a column),
  the main axis falls back to `Tokens::line_height(FontSize::Body)` rather than
  expanding to `MAX_LAYOUT_INPUT`.
- **Painted frames (`Node::Frame`)**: stack an optional laid-out `Text` header
  (exposed via `DrawContext::text`) and child boxes vertically inside token
  padding and spacing, propagating the header's first-line baseline (or, when
  untitled, the first child's baseline shifted by padding) with full
  incremental `relayout` caching.

## Responsive font tiers and viewport profiles

`FontTier` provides four discrete scaling tiers whose body/small/large sizes
are exact integer `Fx` pixels within `kosmo-text`'s supported range:

| Font tier | Scale | `Small` | `Body` | `Large` | Body line height (`1.20 em`) |
| --- | --- | --- | --- | --- | --- |
| `FontTier::Standard` | 100% | 12 px | 16 px | 24 px | 19.2 px |
| `FontTier::Large` | 125% | 15 px | 20 px | 30 px | 24.0 px |
| `FontTier::ExtraLarge` | 150% | 18 px | 24 px | 36 px | 28.8 px |
| `FontTier::Double` | 200% | 24 px | 32 px | 48 px | 38.4 px |

Against a 160 ppi logical reference density, candidate hardware display
profiles map to discrete scale factors `{1.0, 1.25, 1.5, 2.0, 2.5}` and
logical viewports; monospace character-grid capacities below are derived by
flooring logical dimensions against Fira Mono's measured cell width (`0.60 em`)
and line height (`1.20 em`):

| Physical pixels | Active area (mm) | Density (ppi) | Scale | Logical viewport | 100% cols × rows | 125% cols × rows | 150% cols × rows | 200% cols × rows |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `1024 × 600` | `154.21 × 85.92` | 169.5 | `1.0` | `1024 × 600` | `106 × 31` | `85 × 25` | `71 × 20` | `53 × 15` |
| `800 × 480` | `108.00 × 64.80` | 186.6 | `1.0` | `800 × 480` | `83 × 25` | `66 × 20` | `55 × 16` | `41 × 12` |
| `1280 × 480` | `160.51 × 60.19` | 202.6 | `1.25` | `1024 × 384` | `106 × 20` | `85 × 16` | `71 × 13` | `53 × 10` |
| `1280 × 720` | `154.56 × 86.94` | 209.8 | `1.25` | `1024 × 576` | `106 × 30` | `85 × 24` | `71 × 20` | `53 × 15` |
| `1280 × 800` | `150.72 × 94.20` | 215.7 | `1.25` | `1024 × 640` | `106 × 33` | `85 × 26` | `71 × 22` | `53 × 16` |
| `1440 × 720` | `136.08 × 68.04` | 268.8 | `1.5` | `960 × 480` | `100 × 25` | `80 × 20` | `66 × 16` | `50 × 12` |
| `1280 × 720` | `110.40 × 62.10` | 293.7 | `2.0` | `640 × 360` | `66 × 18` | `53 × 15` | `44 × 12` | `33 × 9` |
| `1920 × 1200` | `151.20 × 94.50` | 322.5 | `2.0` | `960 × 600` | `100 × 31` | `80 × 25` | `66 × 20` | `50 × 15` |
| `2160 × 1080` | `136.51 × 68.26` | 401.9 | `2.5` | `864 × 432` | `90 × 22` | `72 × 18` | `60 × 15` | `45 × 11` |

`640 × 360` is the strictest minimum logical viewport and serves as the
primary overflow-free baseline for the 16-cell (`4 FontTier × 4 container`)
and pseudo-localized responsive layout suites in `kosmo-controls`.

## Hit testing after scrolling

`hit_test(layout, point)` returns the path from the root to the control at
`point` of a surface, or `None`: each box is moved by the scroll offsets of
its ancestors and clipped by their boxes, holds its left and top edges but
not its right and bottom edges, and of overlapping boxes the last in
drawing order is hit; a box that does not draw is never hit. After a
vertical container of 100 × 50 pixels over six rows of 20 pixels has
scrolled by 30 pixels, a point 5 pixels into the viewport hits the second
row and a point 45 pixels into it the fourth; a request of 500 pixels
scrolls to the end of the range, 70 pixels, and a point on the bottom edge
of the viewport hits nothing. [Hit testing](runtime.md#hit-testing)
describes the function.

## Design tokens

`Tokens` is a 23-token table built for any in-application `Appearance`
(`ContrastMode::{Standard, HighContrast}` × `FontTier::{Standard, Large,
ExtraLarge, Double}`) via `Tokens::for_appearance(appearance)`. `TOKENS` is
the standard 100% default (`Appearance::new(ContrastMode::Standard,
FontTier::Standard)`):

| Token | `Standard` (`100%`) | `HighContrast` (`100%`) |
| --- | --- | --- |
| `Space::Xs` / `S` / `M` / `L` | `2` / `4` / `8` / `16` px | `2` / `4` / `8` / `16` px |
| `FontSize::Small` / `Body` / `Large` | `12` / `16` / `24` px (scaled by `FontTier`) | `12` / `16` / `24` px (scaled by `FontTier`) |
| `SizeToken::BorderWidth` / `FocusRingWidth` / `CornerRadius` / `SeparatorThickness` | `1` / `2` / `4` / `1` px | `2` / `3` / `2` / `2` px |
| `SizeToken::ProgressHeight` | `8` / `10` / `12` / `16` px (across `FontTier`) | `10` / `12` / `14` / `18` px (across `FontTier`) |
| `ColorToken::Background` / `Surface` | `#FFFFFF` / `#F2F4F7` | `#000000` / `#141414` |
| `ColorToken::Text` / `TextSecondary` / `TextDisabled` | `#1A1A1A` / `#595959` / `#737373` | `#FFFFFF` / `#E0E0E0` / `#A6A6A6` |
| `ColorToken::Border` / `FocusRing` | `#595959` / `#1F5FBF` | `#FFFFFF` / `#FFE600` |
| `ColorToken::Accent` / `AccentText` / `Error` | `#1F5FBF` / `#FFFFFF` / `#B3261E` | `#66D9FF` / `#000000` / `#FF8080` |
| `ColorToken::Selection` | `#CCE0FF` | `#003A8C` |

Spacings, sizes and font sizes are `Fx` values, and colours opaque 8-bit sRGB
constants. All 16 foreground/background and non-text colour pairs are checked
against WCAG 2.2 relative luminance ratios using a `const fn` 256-entry
linearization table: in `Standard` mode body text is `>= 4.5:1` and non-text
/ disabled graphics are `>= 3.0:1`; in `HighContrast` mode text and non-text
graphics are `>= 7.0:1` and disabled text is `>= 4.5:1`.

`Selection` is the background of selected content. The checked pairs have only
`Text` and `TextSecondary` on it, both as text, so characters over it use only
these two colours. `Error` on it would have 4.36:1 in `HighContrast` mode, so
an error inside a selection keeps its underline and not its colour.

Controls draw through `DrawContext` token helpers (`color`, `space`,
`size_token`, `font_size`, `scale_ratio`, `inset_rect`, `fill_rect`,
`fill_rounded_rect`, `stroke_rect`, `stroke_rounded_rect`), and the drawing
pass refuses any colour or glyph size outside the round's token table with
`PaintError::Untokened`.

The [reduced
sizes](../../architecture.md#reduced-sizes-selection-and-disabled-commands)
that `MeasureContext::reduced_size` gives are computed from the font sizes and
are no tokens of their own. In a round, the control of a measured leaf can draw
glyph runs at the reduced sizes of all three font sizes of the round's table,
besides the font sizes themselves; from any other control they are refused with
`PaintError::Untokened`. The drawing pass reads from the layout tree whether a
box holds a measured leaf, so a control cannot ask for the exception.

A round takes its token table from `LayoutInput`, so switching `Appearance`
in-application lays every surface out whole with the new table without adding
a platform or protocol theme channel.

## Layout tree goldens

A layout tree is written as UTF-8 text by `LayoutTree::text`: the line
`layout-tree 1`, the format and its version, and then one line for each box
in preorder, with its index, its parent's index, the kind and key of its
control, the smallest and largest size of its constraint, its position, its
size, its baseline, its scroll offset, the axes along which it overflows and
whether it draws. The texts of text leaves and the contents and boxes of
measured leaves are not in it. Every number is an integer, a count, a key or
a value in 1/64 pixel, so a layout tree holds no NaN and no infinity.

The goldens of `kosmo-ui` are in `framework/ui/tests/golden/`, listed in
`MANIFEST` with their SHA-256 digests:

| Golden | What it holds |
| --- | --- |
| `layout-row-spacing`, `layout-row-cross`, `layout-row-padding`, `layout-row-overflow`, `layout-row-tight` | Rows with spacing, aligned at the start, centre and end, with padding, wider than their largest width and under a tight constraint |
| `layout-column-spacing`, `layout-column-cross`, `layout-column-wrap`, `layout-column-overflow` | Columns with spacing, aligned at the start, centre and end, with text broken at their width and taller than their largest height |
| `layout-scroll-y`, `layout-scroll-y-offset`, `layout-scroll-x`, `layout-scroll-cross` | Scroll containers at offset 0, at an offset in range, along `x`, and with content wider than a vertical viewport |
| `layout-baseline-sizes`, `layout-baseline-fonts`, `layout-baseline-box`, `layout-baseline-nested`, `layout-baseline-lines` | Text of two sizes, of two fonts, beside a box without a baseline, in a nested column and of several lines on one baseline |
| `layout-grid`, `layout-flex`, `layout-fixed-height` | Weighted grid, vertical flex bounding a scroll view, and fixed-height container bounding a scroll view |
| `layout-tokens`, `tokens` | Layout tree and pixels of the standard 100% design-token scene |
| `layout-tokens-high-contrast`, `tokens-high-contrast` | Layout tree and pixels of the high-contrast design-token scene |
| `layout-tokens-double`, `tokens-double` | Layout tree and pixels of the 200% (`FontTier::Double`) design-token scene |

The first 21 are layout trees of the layout cases, each a control tree laid
out by `layout` under the constraint of its root with `TOKENS` and the font
set of the three bundled fonts; the cases are in
`framework/ui/src/layout/tests/cases.rs`, which the unit tests share. The
scene of the design tokens uses twelve of the tokens: a column with the padding
`Space::L` and the spacing `Space::M` of the title "Result" at
`FontSize::Large`; a row aligned by baseline with the spacing `Space::Xs`
of "x = 1/3" in Fira Mono at `FontSize::Body` and "stale" at
`FontSize::Small` in `ColorToken::TextSecondary`; a rule of 208 × 2 pixels
in `ColorToken::Accent`; and a row with the spacing `Space::S` of "error:"
and "division by zero" at `FontSize::Body` in `ColorToken::Error`.
"Result" and "x = 1/3" have no colour of their own and take the default,
`ColorToken::Text`, and all text but "x = 1/3" is in Fira Sans. The first
round of a new runtime lays it out on a surface of 240 × 160 pixels (or
480 × 280 pixels for `layout-tokens-double` and `tokens-double`) and
draws it, and vello_cpu draws a rectangle of the surface in
`ColorToken::Background` and over it the round's frame from the coverage
masks of the glyph cache, into a tightly packed `Rgba8Premul` canvas
encoded as the pixel goldens of
[rendering](rendering.md#pixel-goldens) are. Each golden test lays out or
draws its golden alone and compares the result with the file byte for
byte, without tolerance.

Goldens change only through `cargo xtask golden`. After a change of the
layout, of the drawing or of the table of tokens, the first command below
writes the goldens of every crate with goldens and their manifests again,
and leaves every file as it was when nothing changed; add a new golden's
file with `git add`. The second lays out and draws them again into
`framework/target/golden/kosmo-ui/` and prints each digest with the digest
in `MANIFEST`, changing no tracked file. A golden edited by hand fails the
check: the goldens step of `cargo xtask check` reports a file whose digest
differs from `MANIFEST`, and the golden's test a file that differs from its
layout or drawing. Review reads the change of a layout tree golden line by
line beside the change of code that caused it.
[The goldens step and `cargo xtask
golden`](../../../CONTRIBUTING.md#the-goldens-step-and-cargo-xtask-golden)
states the rules.

```sh
cargo xtask golden
cargo xtask golden --verify
```

## The layout pass in a round

`Round::finish_with(app, input)` runs the layout pass after the view pass,
for each surface of its `LayoutInput`, in the order of the surfaces, with
the surface's size as the tight constraint of the root, the input's table
of tokens and its font set; the shell gives its own font set, `TOKENS` and
the size of each surface's latest `Configure`. The runtime keeps each
surface's layout, and the next layout pass lays out only dirty subtrees
against it:

- a control is dirty when it is new, when the layout node that it gives
  differs from the round before other than in a scroll request, or when its
  children differ; the node of a measured leaf differs when the value of its
  content or its font size token does;
- a subtree without a dirty control whose root gets the constraint of the
  round before keeps its layout whole;
- a box whose control is not dirty keeps its size and its children's
  positions while its children come out with the sizes and baselines of
  the round before, so the work goes up from a dirty control only while
  sizes or baselines change, and stops at the latest at a box under a
  tight constraint whose baseline stays, a layout boundary;
- another size of the surface, another table of tokens or another font set
  lays the surface out whole.

The result is that of `layout` byte for byte. Then each scroll container's
control learns its offset through `Control::scrolled`, and the drawing pass
draws each surface whose layout tree changed since its latest frame, and
every surface that has a layout after a view rebuilt the tree or a handler
of a control took its presentation state through `Context::state_mut`.
[Rounds](runtime.md#rounds) describes the pass, its records and its
errors.

## Limits

- Pure layout containers (`Row`, `Column`, `Grid`, `Flex`, `FixedHeight`,
  `Scroll`, `ScrollList`) do not draw themselves; painted controls use
  `Node::Frame`, `Node::Band`, `Node::Text`, `Node::Measured`, `Node::Fixed`, or a
  `Node::Grid` or `Node::Flex` that is `painted`.
- A round compares the content of every measured leaf with the content of the
  layout before, by `Eq`, unless both share one allocation, so an application
  keeps the `Leaf` in its model and gives clones of it in its views rather than
  building an equal one in each.
- `paint` draws from a `LayoutResult`, which holds no boxes of leaves, so
  `DrawContext::measured` returns `None` there. The drawing pass of a round
  reads the layout tree and gives them.
  Nor does the result tell which boxes are measured leaves, so `paint` refuses
  glyph runs at reduced sizes from every control.
- The drawing pass does not compare the size of a glyph run with the font size
  token of its measured leaf: a leaf at `Body` can also draw at the reduced
  sizes of `Small` and `Large`.
- Only the formula editing control, the [selected part of a
  result](controls.md#the-selected-part) and the selected entry of the
  [calculator's history](../desktop/calculator.md#selecting-an-entry) draw
  `ColorToken::Selection`.
  `TextInput` marks its selection with `Accent` and draws the text in it in
  `AccentText`.
- A leaf's children, and the children of a scroll or fixed-height container
  after its first, are laid out under the tight constraint of size zero and
  placed at the origin of their parent: they take no room, and the layout
  reports no error for them.
- A scroll container scrolls along one axis, and only its control moves
  its request: the minimal key map has no scrolling commands, so a control
  that scrolls by keys binds its own commands in its binding table. The
  offset is written back only by a control that implements
  `Control::scrolled`.
- `Appearance` (`ContrastMode` × `FontTier`) switching is in-application only;
  platform or protocol system-theme channels remain planned.
- The drawing pass checks the values of colours and glyph sizes, not where
  they come from; static source-level enforcement for the basic controls, and a
  narrower one for the math controls and the calculator, live in
  `xtask/src/layout/tokens.rs` ([controls](controls.md)).
- The groups of the drawing pass count toward the limit of the display list,
  `MAX_COMMANDS` of `kosmo-render`, 16,384 commands. In a layout tree only
  `Text`, `Measured`, `Fixed`, `Band` and `Frame` nodes and painted grids and flex
  containers draw, so a frame in which `n` drawing nodes emit `c` commands in all
  and `m` boxes have a child visible on the surface holds `c + 2n + 2m` commands;
  beyond the limit the round gives the surface no frame and records
  `too-many-commands`, as [rounds](runtime.md#rounds) state.
- A round finds the update region of a surface by comparing its display list
  with the one before, as [rounds](runtime.md#rounds) state, but it looks for
  a change only after a handler took a presentation state through
  `Context::state_mut`, a view was rebuilt or the layout tree changed. What
  `Control::scrolled` writes back counts only through the layout tree. So a
  control that changes its presentation state through interior mutability,
  such as a `Cell` in its value or its state, without taking it through
  `Context::state_mut` gives no frame, as the
  [limits of the runtime](runtime.md#limits) state.
- The layout pass takes the layout node of every control in every round to
  find the dirty ones; only the laying out is limited to dirty subtrees.
- Text is laid out from left to right in the two interface fonts, without
  fallback, as [text](text.md) states.
- Hit testing has no caller outside tests: there are no pointer events.

## Requirements

The tests are in `framework/ui`: the unit tests in the `tests` modules under
`src/` (named here with their module, such as `layout::tests::…`) and the
integration tests in `tests/` (named with their file); the goldens step
is tested in `xtask/`. No test sleeps or reads the wall clock.

1. A row places its children with its spacing between them and its
   padding around them, aligns them at the start, centre or end, centres a
   child with half its free room rounded up, takes its largest width and
   marks overflow along `x` when it is wider, and takes the size of a tight
   constraint; their layout trees are the goldens. Tests:
   `layout::tests::` `a_row_puts_its_spacing_between_its_children`,
   `rows_align_their_children_at_the_start_centre_or_end`,
   `a_centred_child_takes_half_its_free_room_rounded_up`,
   `a_row_keeps_its_padding_around_its_children`,
   `a_row_wider_than_its_largest_width_takes_it_and_marks_overflow_in_x`,
   `a_row_under_a_tight_constraint_takes_its_size`; `tests/golden.rs`:
   `a_row_with_spacing_matches_its_golden`,
   `rows_aligned_at_the_start_centre_and_end_match_their_golden`,
   `a_row_with_padding_matches_its_golden`,
   `a_row_wider_than_its_largest_width_matches_its_golden`,
   `a_row_under_a_tight_constraint_matches_its_golden`.
2. A column places its children with its spacing, aligns them across it,
   breaks the text of a leaf at its width, and takes its largest height
   and marks overflow along `y` when it is taller; their layout trees are
   the goldens. Tests: `layout::tests::`
   `a_column_puts_its_spacing_between_its_children`,
   `columns_align_their_children_at_the_start_centre_or_end`,
   `children_align_in_a_box_larger_than_they_are`,
   `text_in_a_column_breaks_at_the_columns_width`,
   `a_column_taller_than_its_largest_height_takes_it_and_marks_overflow_in_y`;
   `tests/golden.rs`: `a_column_with_spacing_matches_its_golden`,
   `columns_aligned_at_the_start_centre_and_end_match_their_golden`,
   `text_broken_at_the_width_of_its_column_matches_its_golden`,
   `a_column_taller_than_its_largest_height_matches_its_golden`.
3. A scroll container starts at offset 0, brings its request into the
   range of its content, moves only its content when the request is in
   range, lets its content grow past the viewport along its axis, and
   leaves the overflow across it to its content; their layout trees are
   the goldens. Tests: `layout::tests::`
   `a_vertical_scroll_container_starts_at_offset_zero`,
   `an_offset_within_its_range_changes_only_the_scroll_offset`,
   `a_horizontal_scroll_container_lets_its_row_grow_past_the_viewport`,
   `content_wider_than_a_vertical_viewport_marks_overflow_in_x`,
   `a_scroll_request_is_brought_into_the_range_of_its_content`;
   `tests/golden.rs`:
   `a_vertical_scroll_container_at_offset_zero_matches_its_golden`,
   `a_vertical_scroll_container_at_an_offset_in_range_matches_its_golden`,
   `a_horizontal_scroll_container_matches_its_golden`,
   `content_wider_than_a_vertical_viewport_matches_its_golden`.
4. A row aligned by baseline puts text of two sizes and of two fonts on
   one baseline, puts the bottom of a box without a baseline there, takes
   the baseline of a nested column from its first child and the first
   baseline of a paragraph of several lines; their layout trees are the
   goldens. Tests: `layout::tests::`
   `text_of_two_sizes_shares_one_baseline`,
   `text_of_two_fonts_shares_one_baseline`,
   `a_box_without_a_baseline_puts_its_bottom_on_the_baseline`,
   `a_column_reports_the_baseline_of_its_first_child`,
   `text_of_several_lines_aligns_its_first_baseline`; `tests/golden.rs`:
   `text_of_two_sizes_on_one_baseline_matches_its_golden`,
   `text_of_two_fonts_on_one_baseline_matches_its_golden`,
   `a_box_without_a_baseline_beside_text_matches_its_golden`,
   `the_baseline_of_a_nested_column_matches_its_golden`,
   `text_of_several_lines_on_one_baseline_matches_its_golden`.
5. A control without a layout node is an empty leaf, the children that a
   node does not lay out take no room, and a text leaf without a colour
   takes the colour `Text`. Tests: `layout::tests::`
   `a_control_without_a_layout_is_an_empty_leaf`,
   `children_that_their_node_does_not_lay_out_take_no_room`,
   `a_text_leaf_without_a_colour_takes_the_text_token`.
6. The layout is a pure function: each case laid out twice, and through a
   second font set of the same bytes, gives the bytes of its golden, and in
   1,000 random trees from fixed seeds it never panics, every box keeps
   within its constraint and every child within its parent, and the two
   layouts of each tree write the same text. Tests:
   `layout::tests::every_case_laid_out_twice_writes_the_same_bytes`;
   `tests/golden.rs`:
   `every_case_laid_out_twice_writes_the_bytes_of_its_golden`,
   `a_second_font_set_of_the_same_bytes_writes_the_same_goldens`;
   `layout::tests::random::random_trees_lay_out_within_their_constraints_without_panicking`.
7. An input beyond its range, a paragraph wider than the largest input
   and a length beyond the numeric representation fail the whole layout
   with their distinct errors. Tests: `layout::tests::`
   `inputs_beyond_their_range_are_refused_distinctly`,
   `a_paragraph_wider_than_the_largest_input_is_refused`,
   `a_length_beyond_the_numeric_representation_fails_the_whole_layout`.
8. The text of a layout tree has a line for each box in preorder, its
   layout result holds the boxes, every golden has its file, and a golden
   one line off its layout, or with other line ends, fails with the line
   that differs, and a pixel golden one byte off its drawing with the
   pixel that differs; the goldens step reports a layout tree golden
   edited by hand, one that `MANIFEST` lacks and one that no test refers
   to. Tests:
   `layout::tests::the_text_of_a_tree_has_a_line_for_each_box_in_preorder`,
   `layout::tests::the_layout_result_holds_the_boxes_of_the_tree`;
   `tests/golden.rs`: `every_case_has_a_golden_of_its_name`,
   `a_golden_file_one_line_off_its_layout_fails`,
   `a_golden_file_that_differs_only_in_its_line_ends_fails`,
   `a_pixel_golden_file_one_byte_off_its_drawing_fails`,
   `the_helper_of_the_comparisons_fails_without_a_case`;
   `tests/layout_visits.rs`, with the feature `call-probes` and without it:
   `the_layouts_and_the_pixels_are_the_goldens_with_the_count_and_without_it`;
   `xtask/src/golden/tests.rs`:
   `layout_tree_goldens_with_their_files_lines_and_tests_pass`,
   `a_hand_edited_layout_tree_golden_is_reported`,
   `a_layout_tree_file_that_the_manifest_lacks_is_reported`,
   `a_layout_tree_golden_that_no_test_references_is_reported`.
9. A layout against the layout before lays out only what changed and
   equals the whole layout, also after random changes, and another
   constraint, table of tokens or font set lays the whole tree out; the
   layout pass of a round does so for each surface and writes the offsets
   back. Tests: `layout::tests::`
   `a_layout_against_the_layout_before_lays_out_only_what_changed`,
   `a_request_beyond_its_range_in_a_subtree_taken_whole_fails_as_the_whole_layout`,
   `another_constraint_table_of_tokens_or_font_set_lays_out_the_whole_tree`;
   `layout::tests::random::layouts_against_the_layout_before_equal_whole_layouts_after_random_changes`;
   and the tests of the layout pass that requirement 20 of the [framework
   runtime](runtime.md#requirements) names.
10. The table of design tokens holds the values of the table above, its
    font sizes are sizes that `kosmo-text` lays out, and a length in pixels
    does not compile as a spacing. The reduced sizes of each font tier are
    those of the [table of reduced
    sizes](../../architecture.md#reduced-sizes-selection-and-disabled-commands)
    in both contrast modes, are rounded to the nearest 1/64 pixel, are at
    least 8 pixels, are sizes that `kosmo-text` lays out, and are what a
    measure reads from its context. Tests:
    `tokens::tests::the_table_holds_the_values_of_the_tokens`,
    `tokens::tests::the_font_sizes_are_sizes_that_kosmo_text_lays_out`,
    `tokens::tests::the_reduced_sizes_have_the_same_values_in_both_themes`,
    `tokens::tests::a_reduced_size_is_rounded_to_the_nearest_unit_and_not_below_the_smallest_one`,
    `measure::tests::content_reads_the_reduced_sizes_of_the_table_of_the_layout`;
    the examples of `Tokens` and `Row`, which `cargo test` runs.
11. Controls take their colours only from the design tokens: a control
    that draws a colour of no token, or a glyph run at a size of no font
    size token, makes the drawing pass return `PaintError::Untokened` and
    no display list. In a round, a measured leaf also draws glyph runs at the
    reduced sizes of the round's font tier, but not at a size 1/64 pixel
    beside one; a control that is no measured leaf is refused at a reduced
    size, and so is every control in `paint`. Tests: `paint::tests::`
    `a_colour_outside_the_table_of_tokens_is_refused`,
    `a_glyph_run_at_a_size_outside_the_font_size_tokens_is_refused`,
    `the_check_compares_values_not_where_they_come_from`,
    `every_kind_of_command_with_a_colour_is_checked`; `round::tests::draw::`
    `a_measured_leaf_that_draws_glyphs_at_its_reduced_sizes_gives_a_frame`,
    `a_control_that_is_no_measured_leaf_is_refused_at_a_reduced_size`,
    `a_measured_leaf_is_refused_at_a_size_of_no_token`.
12. The scene of the design tokens uses the four spacings, the three font
    sizes and five of the colours, `Background`, `Text`, `TextSecondary`,
    `Accent` and `Error`: its layout tree and its pixels, laid out and drawn
    by a round through the drawing pass with the check of the tokens,
    vello_cpu and the glyph cache, match their goldens byte for byte, and a
    change of any one of these twelve tokens changes its layout tree or its
    pixels. Tests: `tests/golden.rs`:
    `the_layout_tree_of_the_scene_of_the_design_tokens_matches_its_golden`,
    `the_scene_of_the_design_tokens_matches_its_pixel_golden`,
    `each_token_of_the_table_changes_the_scene_of_the_design_tokens`.
13. A changed table of tokens changes the goldens only through
    `cargo xtask golden`: the scene laid out and drawn with the spacing
    `M` of 10 pixels and the accent colour `#C00000` has another layout
    tree and other pixels than its goldens, with its rule 4 pixels lower
    and red, and with `TOKENS` it has those of the goldens. Test:
    `tests/golden.rs`:
    `a_changed_table_of_tokens_changes_the_layout_tree_and_the_drawing_of_the_scene`.
14. After scrolling, hit testing on the layout result finds the control
    under a point: in a vertical container of 100 × 50 pixels over six
    rows of 20 pixels, a request of 30 pixels gives the offset 30, where
    (10, 5) hits the second row and (10, 45) the fourth; a request of 500
    gives the end of the range, 70, where (10, 45) hits the sixth row and
    (10, 0) the fourth; a request of -30 gives 0; content that fits its
    viewport does not scroll; and the bottom edge of the viewport hits
    nothing. Tests: `tests/scroll.rs`:
    `after_a_request_within_the_range_points_of_the_viewport_hit_the_rows_under_them`,
    `a_request_beyond_the_range_scrolls_to_its_end_where_points_hit_the_last_rows`,
    `a_negative_request_scrolls_to_the_start`,
    `content_that_fits_its_viewport_does_not_scroll`,
    `a_point_below_the_viewport_hits_no_row`.
15. The same two requests through rounds: a container moves its request by
    a command that its binding table binds to a key, the round lays it out
    with the request and writes the offset back, hit testing on the
    round's layout finds the same rows as on the layout of the layout
    function, a further request beyond the range leaves the request at its
    end, and a round after it in which nothing changed writes the same
    offset back and draws nothing. Test: `tests/scroll.rs`:
    `bound_commands_scroll_in_rounds_and_hit_testing_reads_the_layout_of_the_round`.
16. Weighted grids, flex containers, fixed-height containers, bands and frames
    satisfy their constraint, track, overflow, baseline, and incremental
    `relayout` invariants (including `Pass::copy` origin reset and finite
    unbounded band sizing) across 1,000 fixed-seed random trees and all four
    font tiers, and match their layout tree goldens; and a scroll container
    with a limit is as long as its content up to that limit, which keeps the
    rest for the weighted children and is not below half of the room; and a child
    that is shown as a whole or not at all is there exactly when it leaves its rest,
    and takes neither room nor spacing when it is not. Tests:
    `layout::tests::containers::container_property_suite_holds_across_all_font_tiers`,
    `layout::tests::containers::container_incremental_relayout_matches_whole_layout`,
    `layout::tests::single_kind_control_switching_from_flex_to_fixed_height_resets_cached_child_position`,
    `layout::tests::band_and_frame_layout_geometry_and_incremental_relayout`,
    `layout::tests::a_limited_child_is_as_long_as_its_content_while_the_weighted_children_keep_the_rest`,
    `layout::tests::limited_children_get_their_lengths_in_the_order_of_the_limits`,
    `layout::tests::a_child_that_does_not_fit_as_a_whole_takes_no_room`,
    `layout::tests::a_child_that_is_not_shown_has_a_box_without_a_place`,
    `layout::tests::a_child_without_a_size_is_not_taken_for_one_that_is_not_shown`,
    `layout::tests::what_is_too_long_already_gets_no_room_from_a_child_that_is_not_shown`,
    `layout::tests::a_child_is_shown_and_hidden_again_as_in_a_layout_of_everything`,
    `layout::tests::a_flex_container_draws_only_when_it_is_painted`;
    `tests/golden.rs`: `a_weighted_grid_matches_its_golden`,
    `a_vertical_flex_with_scroll_matches_its_golden`,
    `a_fixed_height_container_with_scroll_matches_its_golden`.
17. `Tokens::for_appearance` produces all 23 tokens across `ContrastMode` and
    `FontTier`, passes all 16 WCAG 2.2 contrast pair thresholds, validates
    colour and glyph-size admission across every font tier, that of the
    reduced sizes for a measured leaf only, and matches its high-contrast and
    200% pixel and layout goldens. Tests:
    `tokens::tests::high_contrast_and_font_tiers_produce_expected_tokens`,
    `tokens::tests::line_heights_round_deterministically_across_font_tiers`,
    `tokens::tests::the_color_pairs_meet_wcag_contrast_thresholds`,
    `tokens::tests::admits_accepts_the_values_of_the_tokens_and_rejects_untokened_values`,
    `tokens::tests::a_reduced_size_is_admitted_only_when_reduced_sizes_are_allowed`,
    `tokens::tests::a_size_beside_a_reduced_size_is_refused_when_reduced_sizes_are_allowed`;
    `tests/golden.rs`: `the_high_contrast_layout_tree_matches_its_golden`,
    `the_high_contrast_scene_matches_its_pixel_golden`,
    `the_double_font_tier_layout_tree_matches_its_golden`,
    `the_double_font_tier_scene_matches_its_pixel_golden`.
18. `DrawContext` token helpers (`scale_ratio`, `inset_rect`, `stroke_rect`,
    `stroke_rounded_rect`) handle zero/negative lengths, saturation, small-rect
    fill fallbacks, and rounded-border strokes deterministically. Tests:
    `app::tests::scale_ratio_handles_zero_negative_and_saturation`,
    `app::tests::inset_rect_and_stroke_helpers_handle_normal_and_small_rects`.
19. A measured leaf takes the natural size of its content within its
    constraint, also at the width zero, and marks the overflow. A size and a
    baseline beyond `MAX_LAYOUT_INPUT` are cut and fail no layout, and a row
    aligns the leaf by its baseline. What it draws outside its box is
    clipped. Text that the content lays out with the font set of the round
    has the size and the baseline of a text leaf. Tests:
    `tests/measured_leaf.rs`:
    `a_leaf_narrower_than_the_width_there_is_takes_its_natural_size`,
    `a_leaf_as_wide_as_the_width_there_is_does_not_overflow`,
    `a_leaf_one_pixel_wider_than_the_width_there_is_overflows_in_x`,
    `a_leaf_without_any_width_keeps_its_height_and_overflows_in_x`,
    `a_leaf_beyond_the_largest_layout_input_is_cut_to_its_constraint`,
    `a_row_aligns_a_leaf_whose_baseline_is_beyond_the_largest_layout_input`,
    `what_a_leaf_draws_outside_its_box_is_clipped`,
    `a_leaf_lays_text_out_with_the_font_set_of_the_context`,
    `a_leaf_taller_than_the_text_moves_the_text_down_to_its_baseline`,
    `a_leaf_shorter_than_the_text_moves_down_to_the_baseline_of_the_text`,
    `a_leaf_with_the_deeper_descent_makes_the_row_higher_below_the_baseline`;
    `measure::tests::the_baseline_is_cut_at_both_bounds_and_the_size_is_not`.
    A leaf is drawn with its baseline and its left edge on whole pixels. Tests:
    `paint::tests::`
    `a_measured_leaf_goes_to_the_nearest_whole_pixels_and_from_the_middle_forward`,
    `a_measured_leaf_left_of_and_above_the_surface_goes_forward_from_the_middle_too`.
20. The same input gives equal layouts, the contents and boxes of measured
    leaves included. Rounds measure a leaf once when its content or its width
    changed and never when nothing changed, also when equal content is in a
    new allocation, and each layout is that of a new runtime. Drawing reads
    the boxes that the layout kept and measures nothing. The random trees of
    requirements 6, 9 and 16 hold measured leaves whose contents take parts
    of the boxes before over. Tests: `tests/measured_leaf.rs`:
    `the_same_input_laid_out_twice_from_scratch_is_equal_field_by_field`,
    `a_changed_content_is_measured_once_and_gives_the_layout_from_scratch`,
    `a_changed_width_is_measured_once_and_gives_the_layout_from_scratch`,
    `an_unchanged_leaf_is_not_measured_again`,
    `drawing_reads_the_boxes_that_the_layout_kept`,
    `drawing_an_unchanged_surface_again_measures_nothing`;
    `layout::tests::the_work_of_a_layout_counts_a_measured_leaf_only_when_it_is_measured`;
    and the tests of `layout::tests::random` and
    `layout::tests::containers` that those requirements name.
21. The content of a leaf is given the content and the boxes of the layout
    before as `previous`, also under another constraint or table of tokens,
    but not with another font set and not those of another content type. Tests:
    `layout::tests::`
    `a_changed_measured_leaf_takes_over_the_lines_before_the_change`,
    `a_measured_leaf_is_given_the_layout_before_under_another_constraint`,
    `a_measured_leaf_is_given_the_layout_before_with_other_tokens`,
    `a_measured_leaf_is_not_given_a_layout_with_another_font_set`,
    `a_measured_leaf_is_not_given_the_boxes_of_another_type`.
22. Leaves are equal when they share an allocation or when their contents
    have the same type and value, their hash covers only the type, a clone
    shares the content, and boxes are given only for the type of their
    content. A leaf and what a layout keeps of it are `Send` and `Sync`,
    which a constant of `measure::tests` checks when it compiles. Tests:
    `measure::tests::`
    `leaves_of_one_allocation_are_equal_without_comparing_the_content`,
    `leaves_are_equal_when_their_contents_have_the_same_type_and_value`,
    `the_hash_of_a_leaf_covers_only_the_type_of_its_content`,
    `a_clone_of_a_leaf_shares_its_content`,
    `laid_leaves_are_equal_when_their_contents_and_boxes_are`,
    `boxes_are_given_only_for_the_type_of_their_content`,
    `the_debug_form_shows_the_content_and_the_boxes`;
    `tests/measured_leaf.rs`:
    `a_leaf_gives_its_boxes_only_for_the_type_of_its_content`.
23. In a scroll container that wraps, a text and a measured leaf break their
    lines at the width of the viewport, and in another one along `x` they have no
    such limit. A place in a measured leaf that the user moved to comes into view
    in all containers around it, once for each move, with offsets in whole pixels
    that move the content as little as possible; a place that is longer than the
    viewport is shown from its start. Tests: `tests/scroll.rs`:
    `content_breaks_its_lines_at_the_width_of_a_container_that_wraps`,
    `a_place_in_a_leaf_comes_into_view_once_for_each_move`,
    `a_place_in_a_leaf_behind_other_content_comes_into_view`.
24. A scroll list lays out only its children in view, puts the one that it asks for
    at its place and the others around it, leaves no room at its ends, reveals a
    child with the least move, and keeps a child in view where it is while others
    come and go above it. Another place lays out only the children that come into
    view. On random lists the result is that of a column whose children are all
    laid out, at every place, and asking for the place that it gives changes
    nothing. In random trees with scroll lists a layout against the one before is
    the same as a whole one, and it tells the place of the child that the list
    reveals now. A list without children is at its start. In rounds the control
    learns the place, also on a surface with a tree of its own, and the lists on
    several surfaces follow the first. Tests: `layout::tests::list::`
    `a_list_lays_out_only_its_children_in_view`,
    `a_list_puts_the_child_that_it_asks_for_at_its_place_and_the_others_around_it`,
    `a_list_leaves_no_room_at_its_ends`,
    `a_list_reveals_a_child_with_the_least_move`,
    `a_child_that_does_not_fit_fills_the_list_and_scrolls_to_its_end`,
    `a_child_keeps_its_place_when_others_come_and_go_above_it`,
    `another_place_lays_out_only_the_children_that_come_into_view`,
    `a_list_without_room_keeps_the_place_that_it_asks_for`,
    `a_list_without_children_is_at_its_start_and_shows_the_next_one_from_there`,
    `a_list_that_stays_where_it_is_tells_which_child_it_reveals_now`,
    `a_list_in_a_child_that_is_skipped_has_no_place`,
    `a_child_that_the_list_comes_to_on_its_way_can_fail_the_layout`,
    `a_skipped_child_neither_fails_a_layout_nor_gives_an_offset`,
    `a_control_that_was_skipped_is_laid_out_under_the_same_constraint`,
    `a_place_beyond_its_range_is_refused`,
    `random_lists_are_laid_out_as_if_all_children_were_and_stay_at_their_place`;
    `layout::tests::random::`
    `layouts_against_the_layout_before_equal_whole_layouts_after_random_changes`;
    `round::tests::layout::`
    `a_scroll_list_keeps_its_place_and_lays_out_only_what_comes_into_view`,
    `an_item_that_leaves_the_view_keeps_the_offset_of_a_container_in_it`,
    `the_first_surface_decides_the_place_of_a_list_and_the_others_follow`,
    `a_list_on_a_surface_with_a_tree_of_its_own_learns_its_place`,
    `a_list_whose_control_keeps_no_place_stays_where_it_asks_to_be`.

## Running the tests

From the repository root, the first command runs every test of `kosmo-ui`,
the next three the goldens, the scrolling tests and the tests of measured
leaves alone, and the last lays out and draws the goldens again and compares
their digests with `MANIFEST`:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --test golden
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --test scroll
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --test measured_leaf
cargo xtask golden --verify
```
