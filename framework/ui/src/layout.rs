//! Layout: the layout nodes that controls give, and the pure function
//! that lays a control tree out with constraints into a layout tree.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use kosmo_text::{FontSet, MONO, Paragraph, SANS, TextShaper, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size};

use crate::app::{App, Control};
use crate::hit::{LayoutBox, LayoutError, LayoutResult};
use crate::measure::{LaidLeaf, Leaf, Measure, MeasureContext, Reveal};
use crate::tokens::{ColorToken, FontSize, SizeToken, Space, Tokens};
use crate::tree::{Key, Kind, Tree, WidgetId};

/// The largest layout input: 2^18 pixels, 2^24 units. The sides of a
/// constraint and of a leaf and the absolute value of a scroll request and of
/// the offset that a scroll list asks for are at most this; [`layout`] refuses
/// a larger one with [`LayoutError::InputOutOfRange`], except that it cuts the
/// size and the baseline of a measured leaf. It is the largest width that
/// `kosmo-text` lays out, so a text leaf always gets a width it accepts.
pub const MAX_LAYOUT_INPUT: Fx = Fx::from_units(1 << 24);

const _: () = assert!(MAX_LAYOUT_INPUT.units() == kosmo_text::MAX_WIDTH.units());

/// One half, as a factor: `x.checked_mul(HALF)` is half of `x`, rounded to
/// a unit by `kosmo_types::round`.
const HALF: Fx = Fx::from_units(32);

/// The smallest scroll request, `-MAX_LAYOUT_INPUT`.
const MIN_REQUEST: Fx = Fx::from_units(-(1 << 24));

/// What a parent passes to a child: the smallest and the largest size that
/// the child may take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Constraint {
    /// The smallest size.
    pub min: Size,
    /// The largest size.
    pub max: Size,
    /// The width at which a leaf breaks its lines when that is not the largest
    /// one, in a scroll container that [wraps](Scroll::wrapping).
    wrap: Option<Fx>,
}

impl Constraint {
    /// The constraint from `min` to `max`.
    pub const fn new(min: Size, max: Size) -> Constraint {
        Constraint {
            min,
            max,
            wrap: None,
        }
    }

    /// The constraint that allows only `size`.
    pub const fn tight(size: Size) -> Constraint {
        Constraint::new(size, size)
    }

    /// The width at which a leaf breaks its lines.
    fn wrap_width(self) -> Fx {
        self.wrap.unwrap_or(self.max.width())
    }

    /// `natural` brought into the constraint, axis by axis: at least the
    /// smallest size and at most the largest.
    fn clamp(self, natural: Size) -> Result<Size, LayoutError> {
        let width = natural.width().max(self.min.width()).min(self.max.width());
        let height = natural
            .height()
            .max(self.min.height())
            .min(self.max.height());
        Size::new(width, height).ok_or(LayoutError::Overflow)
    }

    /// Which axes of `natural` exceed the largest size.
    fn overflow(self, natural: Size) -> Overflow {
        Overflow {
            x: natural.width() > self.max.width(),
            y: natural.height() > self.max.height(),
        }
    }
}

/// An axis of the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// The horizontal axis, `x` growing to the right.
    X,
    /// The vertical axis, `y` growing down.
    Y,
}

/// Where the children of a column lie across it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    /// At the start: the left edge.
    #[default]
    Start,
    /// In the centre.
    Center,
    /// At the end: the right edge.
    End,
}

/// Where the children of a row lie across it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RowAlign {
    /// At the start: the top edge.
    #[default]
    Start,
    /// In the centre.
    Center,
    /// At the end: the bottom edge.
    End,
    /// With their baselines at one height; a child without a baseline
    /// puts its bottom edge there.
    Baseline,
}

/// A row: its children from left to right, each at its own size.
///
/// The spacing between the children and the padding around them are
/// spacing tokens, or none. A value in pixels does not compile:
///
/// ```compile_fail
/// use kosmo_types::Fx;
/// use kosmo_ui::Row;
///
/// let row = Row::new().spacing(Fx::from_units(512));
/// ```
///
/// ```
/// use kosmo_ui::{Row, RowAlign, Space};
///
/// let row = Row::new().spacing(Space::M).padding(Space::L).align(RowAlign::Baseline);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Row {
    spacing: Option<Space>,
    padding: Option<Space>,
    align: RowAlign,
}

impl Row {
    /// A row without spacing or padding, with its children at the top.
    pub const fn new() -> Row {
        Row {
            spacing: None,
            padding: None,
            align: RowAlign::Start,
        }
    }

    /// The row with `spacing` between its children.
    pub const fn spacing(self, spacing: Space) -> Row {
        Row {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The row with `padding` around its children, on all four sides.
    pub const fn padding(self, padding: Space) -> Row {
        Row {
            padding: Some(padding),
            ..self
        }
    }

    /// The row with its children aligned across it by `align`.
    pub const fn align(self, align: RowAlign) -> Row {
        Row { align, ..self }
    }
}

/// A column: its children from top to bottom, each at its own size, with
/// spacing and padding of spacing tokens, as a [`Row`] has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Column {
    spacing: Option<Space>,
    padding: Option<Space>,
    align: Align,
}

impl Column {
    /// A column without spacing or padding, with its children at the left.
    pub const fn new() -> Column {
        Column {
            spacing: None,
            padding: None,
            align: Align::Start,
        }
    }

    /// The column with `spacing` between its children.
    pub const fn spacing(self, spacing: Space) -> Column {
        Column {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The column with `padding` around its children, on all four sides.
    pub const fn padding(self, padding: Space) -> Column {
        Column {
            padding: Some(padding),
            ..self
        }
    }

    /// The column with its children aligned across it by `align`.
    pub const fn align(self, align: Align) -> Column {
        Column { align, ..self }
    }
}

/// A scroll container: a viewport onto its one child, the content, which
/// is moved by the scroll offset along one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scroll {
    axis: Axis,
    request: Fx,
    wraps: bool,
}

impl Scroll {
    /// A scroll container along `axis` that asks for the offset `request`,
    /// which a control reads from its presentation state. The layout gives
    /// the offset brought into its range.
    pub const fn new(axis: Axis, request: Fx) -> Scroll {
        Scroll {
            axis,
            request,
            wraps: false,
        }
    }

    /// The container, whose content breaks its lines at the width of the
    /// viewport when it is a leaf: a text, or content that measures itself.
    /// Only what cannot be broken is wider then, and the container scrolls to
    /// it. This makes a difference along [`Axis::X`] alone, where a leaf
    /// otherwise has no limit for its width.
    pub const fn wrapping(self) -> Scroll {
        Scroll {
            wraps: true,
            ..self
        }
    }

    /// The axis along which the container scrolls.
    pub(crate) const fn axis(self) -> Axis {
        self.axis
    }
}

/// A place in a [`ScrollList`]: one of its children, and how far the top of
/// that child is from the top of the list.
///
/// The default is the start of the list, whatever its first child is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ListAnchor {
    /// The key of the child, or `None` for the child at `index`.
    pub key: Option<Key>,
    /// The index of the child, which counts when no child has the key.
    pub index: usize,
    /// How far the top of the child is below the top of the list, which is
    /// negative when it is above.
    pub offset: Fx,
}

impl ListAnchor {
    /// The place after the children moved up by `length`, or down by a negative
    /// one. It stays within what a layout accepts.
    pub fn moved_up(self, length: Fx) -> ListAnchor {
        let units = i64::from(self.offset.units()) - i64::from(length.units());
        let most = i64::from(MAX_LAYOUT_INPUT.units());
        let units = i32::try_from(units.clamp(-most, most)).unwrap_or(0);
        ListAnchor {
            offset: Fx::from_units(units),
            ..self
        }
    }
}

/// Where a layout put the children of a [`ScrollList`], which its control
/// learns through [`Control::listed`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ListPlace {
    /// The first child in view, with its key while the list has children. A list
    /// that asks for it again is laid out as it is.
    pub anchor: ListAnchor,
    /// The most height that the list may have, which it has unless all children
    /// fit.
    pub viewport: Fx,
    /// Whether the list shows its start.
    pub at_start: bool,
    /// Whether the list shows its end, which it does together with its start when
    /// all children fit.
    pub at_end: bool,
    /// How far the top of the child that the list [reveals](ScrollList::reveal)
    /// is from the top of the list, and how high that child is.
    pub revealed: Option<(Fx, Fx)>,
}

/// A scroll list: a viewport onto a column of children of any height, which
/// lays out only the children in view.
///
/// The list asks for a place, one of its children and how far that child is from
/// the top of the list, and not for an offset from the start as a [`Scroll`]
/// does: how long the children above are is not known while they are not laid
/// out, and a child in view stays where it is when others come or go above it.
/// The layout brings the place into range, so that no room is left above the
/// first child, nor below the last one unless all of them fit.
///
/// All children stay in the control tree and keep their identity, their state
/// and their accessibility nodes. A child that is not in view has a box of size
/// zero that is marked as [skipped](TreeBox::skipped), and so has each of its
/// descendants.
///
/// The children are as wide as the list at most, and each takes its height in
/// whole pixels, rounded up, so that they keep their distances while they move.
/// The list takes the whole width that it gets, and the height of its children
/// when they all fit. Where nothing limits its height, as in a column or in a
/// scroll container along `y`, it lays them all out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScrollList {
    spacing: Option<Space>,
    request: ListRequest,
}

/// What a scroll list asks for: a place, and a child to bring into view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct ListRequest {
    anchor: ListAnchor,
    reveal: Option<Key>,
}

impl ScrollList {
    /// The list that asks for the place `anchor`, which a control reads from its
    /// presentation state, without spacing.
    pub const fn new(anchor: ListAnchor) -> ScrollList {
        ScrollList {
            spacing: None,
            request: ListRequest {
                anchor,
                reveal: None,
            },
        }
    }

    /// The list with `spacing` between its children.
    pub const fn spacing(self, spacing: Space) -> ScrollList {
        ScrollList {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The list, which brings its child with the key `key` into view: a child
    /// that fits is in view as a whole, and one that does not fit fills the list.
    /// The list moves no further than it has to, so a higher child is seen from
    /// the end by which it comes in. Without such a child it does nothing.
    pub const fn reveal(self, key: Option<Key>) -> ScrollList {
        ScrollList {
            request: ListRequest {
                reveal: key,
                ..self.request
            },
            ..self
        }
    }
}

/// The font of a text leaf: one of the two interface fonts of `kosmo-text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// Fira Sans, `kosmo_text::SANS`.
    Sans,
    /// Fira Mono, `kosmo_text::MONO`.
    Mono,
}

/// A text leaf: a paragraph in one font at a font size token, drawn in a
/// colour token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Text<'a> {
    text: &'a str,
    font: Font,
    size: FontSize,
    color: ColorToken,
    single_line: bool,
    first_line: bool,
    selection_bytes: Option<(usize, usize)>,
}

impl<'a> Text<'a> {
    /// The paragraph `text` in `font` at `size`, in [`ColorToken::Text`].
    pub const fn new(text: &'a str, font: Font, size: FontSize) -> Text<'a> {
        Text {
            text,
            font,
            size,
            color: ColorToken::Text,
            single_line: false,
            first_line: false,
            selection_bytes: None,
        }
    }

    /// The text leaf in `color`.
    pub const fn color(self, color: ColorToken) -> Text<'a> {
        Text { color, ..self }
    }

    /// The text leaf with only the first line of the paragraph, so that it is one
    /// line high whatever its width is. The words that do not fit on this line are
    /// not shown. The accessibility node still has the whole text. The title of a
    /// frame shows all of its lines.
    pub const fn first_line(self) -> Text<'a> {
        Text {
            first_line: true,
            ..self
        }
    }

    /// Configures unwrapped single-line shaping (`max_width = None`) and
    /// requests horizontal positions for selection `(anchor, focus)` UTF-8
    /// byte offsets in [`LaidText::selection_x`].
    pub const fn single_line_selection(self, anchor: usize, focus: usize) -> Text<'a> {
        Text {
            single_line: true,
            selection_bytes: Some((anchor, focus)),
            ..self
        }
    }

    /// The paragraph's text.
    pub(crate) const fn text(self) -> &'a str {
        self.text
    }
}

/// The maximum number of columns in a [`Grid`].
pub const MAX_GRID_COLUMNS: usize = 8;

/// A grid container: places its children in rows of weighted columns from
/// left to right and top to bottom.
///
/// The column gap, row gap and padding are [`Space`] tokens, or none.
/// Column counts outside `1..=MAX_GRID_COLUMNS` or zero column weights
/// fail layout with [`LayoutError::InputOutOfRange`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Grid {
    columns: u8,
    weights: [u16; MAX_GRID_COLUMNS],
    col_gap: Option<Space>,
    row_gap: Option<Space>,
    padding: Option<Space>,
    align: Align,
    painted: bool,
}

impl Grid {
    /// A grid of `count` equal-weight columns without gaps or padding.
    pub const fn columns(count: u8) -> Grid {
        Grid {
            columns: count,
            weights: [1; MAX_GRID_COLUMNS],
            col_gap: None,
            row_gap: None,
            padding: None,
            align: Align::Start,
            painted: false,
        }
    }

    /// A grid whose columns share available width in the integer ratios of
    /// `weights`. Passing an empty slice, more than [`MAX_GRID_COLUMNS`]
    /// weights, or a zero weight produces a grid that layout rejects with
    /// [`LayoutError::InputOutOfRange`].
    pub const fn weighted(weights: &[u16]) -> Grid {
        if weights.is_empty() || weights.len() > MAX_GRID_COLUMNS {
            return Grid {
                columns: 0,
                weights: [0; MAX_GRID_COLUMNS],
                col_gap: None,
                row_gap: None,
                padding: None,
                align: Align::Start,
                painted: false,
            };
        }
        let mut stored = [1_u16; MAX_GRID_COLUMNS];
        let mut i = 0;
        while i < weights.len() {
            stored[i] = weights[i];
            i += 1;
        }
        Grid {
            columns: weights.len() as u8,
            weights: stored,
            col_gap: None,
            row_gap: None,
            padding: None,
            align: Align::Start,
            painted: false,
        }
    }

    /// The grid with `gap` between adjacent columns.
    pub const fn col_gap(self, gap: Space) -> Grid {
        Grid {
            col_gap: Some(gap),
            ..self
        }
    }

    /// The grid with `gap` between adjacent rows.
    pub const fn row_gap(self, gap: Space) -> Grid {
        Grid {
            row_gap: Some(gap),
            ..self
        }
    }

    /// The grid with `padding` on all four sides.
    pub const fn padding(self, padding: Space) -> Grid {
        Grid {
            padding: Some(padding),
            ..self
        }
    }

    /// The grid with cells aligned vertically inside each row by `align`.
    pub const fn align(self, align: Align) -> Grid {
        Grid { align, ..self }
    }

    /// The grid whose control draws, below the cells, such as the ground of a
    /// row that is selected. The control of any other grid draws nothing.
    pub const fn painted(self) -> Grid {
        Grid {
            painted: true,
            ..self
        }
    }

    /// The declared column count.
    pub const fn column_count(self) -> u8 {
        self.columns
    }

    /// The column weights slice.
    pub fn column_weights(&self) -> &[u16] {
        let count = usize::from(self.columns).min(MAX_GRID_COLUMNS);
        &self.weights[..count]
    }
}

/// A flex container: lays out fixed children (`weight == 0`) along its main
/// axis first, then distributes the remaining bounded main-axis space
/// proportionally among weighted children (`weight > 0`).
///
/// Children beyond `weights.len()` default to weight `0`. Spacing and
/// padding are [`Space`] tokens, or none. Fixed children can have
/// [limits](Flex::limits), so that the other children keep some room whatever
/// their own lengths are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Flex<'a> {
    axis: Axis,
    weights: &'a [u16],
    limits: &'a [(usize, HeightSpec)],
    whole: &'a [usize],
    spacing: Option<Space>,
    padding: Option<Space>,
    align: Align,
    painted: bool,
}

impl<'a> Flex<'a> {
    /// A flex container along `axis` with all children fixed by default.
    pub const fn new(axis: Axis) -> Flex<'static> {
        Flex {
            axis,
            weights: &[],
            limits: &[],
            whole: &[],
            spacing: None,
            padding: None,
            align: Align::Start,
            painted: false,
        }
    }

    /// A horizontal flex container (`Axis::X`).
    pub const fn row() -> Flex<'static> {
        Flex::new(Axis::X)
    }

    /// A vertical flex container (`Axis::Y`).
    pub const fn column() -> Flex<'static> {
        Flex::new(Axis::Y)
    }

    /// Sets per-child flex weights (`0` for fixed intrinsic sizing, `> 0`
    /// for proportional share of remaining main-axis space).
    pub const fn weights(self, weights: &'a [u16]) -> Flex<'a> {
        Flex { weights, ..self }
    }

    /// The flex container that limits the lengths of fixed children, each named
    /// by its index with the length that it leaves for the weighted children
    /// and for the children that `limits` names after it.
    ///
    /// They get their lengths in the order of `limits`. Each gets at most the
    /// room that is left, less the length that it leaves. Where that would be
    /// less than half of this room, it gets at most the half. The room for the
    /// first is what the fixed children without a limit, the spacing and the
    /// padding leave. A child with a weight has no limit, nor has any in a
    /// container without weighted children. Of two limits of one child the
    /// first counts.
    ///
    /// A [`Scroll`] container as such a child shows its content whole as long
    /// as there is room for it, and scrolls it beyond that. A child that fills
    /// the length that it is given, as a [`Band`] along the axis does, fills its
    /// limit.
    pub const fn limits(self, limits: &'a [(usize, HeightSpec)]) -> Flex<'a> {
        Flex { limits, ..self }
    }

    /// The flex container that shows the children `whole`, of those that have
    /// [limits](Flex::limits), as a whole or not at all.
    ///
    /// Such a child gets its natural length when that leaves the length of its
    /// limit, and never less. Otherwise it has a box that is marked as
    /// [skipped](TreeBox::skipped), and the spacing beside it goes to the children
    /// that get their lengths after it. Those that got theirs before it have at
    /// most this spacing less than without the child. It stays in the control tree
    /// and keeps its accessibility node. A child without a limit is not looked at.
    pub const fn whole(self, whole: &'a [usize]) -> Flex<'a> {
        Flex { whole, ..self }
    }

    /// The flex container with `spacing` between adjacent children.
    pub const fn spacing(self, spacing: Space) -> Flex<'a> {
        Flex {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The flex container with `padding` on all four sides.
    pub const fn padding(self, padding: Space) -> Flex<'a> {
        Flex {
            padding: Some(padding),
            ..self
        }
    }

    /// The flex container with children aligned across its main axis by
    /// `align`.
    pub const fn align(self, align: Align) -> Flex<'a> {
        Flex { align, ..self }
    }

    /// The flex container whose control draws, below the children, such as the
    /// ground and the border of a panel, whose list takes the height that its
    /// other children leave. The control of any other flex container draws
    /// nothing.
    pub const fn painted(self) -> Flex<'a> {
        Flex {
            painted: true,
            ..self
        }
    }

    /// The main axis of this flex container.
    pub const fn axis(self) -> Axis {
        self.axis
    }
}

/// How a [`FixedHeight`] container derives its height from the active
/// design tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeightSpec {
    /// `count` nominal line heights (`1.20 * font_size` rounded to 1/64 px)
    /// of `size`.
    Lines {
        /// The font size token whose line height scales this box.
        size: FontSize,
        /// The number of lines.
        count: u16,
    },
    /// The value of a [`SizeToken`].
    Token(SizeToken),
}

/// A container that constrains its first child to a token-derived fixed
/// height while passing its own maximum width through.
///
/// Inside an unbounded vertical parent such as a [`Column`], wrapping a
/// vertical [`Scroll`] container in [`FixedHeight`] bounds the viewport
/// height so its content scrolls independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FixedHeight {
    height: HeightSpec,
}

impl FixedHeight {
    /// A container whose height is `count` line heights of `size`.
    pub const fn lines(size: FontSize, count: u16) -> FixedHeight {
        FixedHeight {
            height: HeightSpec::Lines { size, count },
        }
    }

    /// A container whose height is the value of `token`.
    pub const fn token(token: SizeToken) -> FixedHeight {
        FixedHeight {
            height: HeightSpec::Token(token),
        }
    }

    /// The height specification of this container.
    pub const fn spec(self) -> HeightSpec {
        self.height
    }
}

/// A one-dimensional painted band along `axis` whose cross-axis thickness
/// comes from a [`SizeToken`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Band {
    axis: Axis,
    thickness: SizeToken,
}

impl Band {
    /// A band along `axis` with cross-axis thickness `thickness`.
    pub const fn new(axis: Axis, thickness: SizeToken) -> Band {
        Band { axis, thickness }
    }

    /// The axis along which the band spans.
    pub const fn axis(self) -> Axis {
        self.axis
    }

    /// The thickness token across the band's axis.
    pub const fn thickness(self) -> SizeToken {
        self.thickness
    }
}

/// A painted padded container with an optional laid-out title header and
/// vertical child stacking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frame<'a> {
    title: Option<Text<'a>>,
    padding: Option<Space>,
    spacing: Option<Space>,
    fill_width: bool,
}

impl<'a> Frame<'a> {
    /// An empty painted frame with no title, padding or spacing.
    pub const fn new() -> Frame<'static> {
        Frame {
            title: None,
            padding: None,
            spacing: None,
            fill_width: false,
        }
    }

    /// Sets the laid-out title header of the frame.
    pub const fn title<'b>(self, title: Text<'b>) -> Frame<'b> {
        Frame {
            title: Some(title),
            padding: self.padding,
            spacing: self.spacing,
            fill_width: self.fill_width,
        }
    }

    /// Sets the padding token on all four sides.
    pub const fn padding(self, padding: Space) -> Frame<'a> {
        Frame {
            padding: Some(padding),
            ..self
        }
    }

    /// Sets the vertical spacing token between the title and children, and
    /// between adjacent children.
    pub const fn spacing(self, spacing: Space) -> Frame<'a> {
        Frame {
            spacing: Some(spacing),
            ..self
        }
    }

    /// Expands the frame horizontally to fill bounded available width (useful
    /// for single-line text inputs that horizontally clip and scroll long text
    /// inside their padded box).
    pub const fn fill_width(self) -> Frame<'a> {
        Frame {
            fill_width: true,
            ..self
        }
    }
}

/// The layout node of a control, which [`Control::layout`] gives.
///
/// Rows, columns, grids, flex containers, fixed-height containers, frames,
/// scroll containers and scroll lists lay out the control's children; leaves
/// have none of their own. A leaf's children, and the children of a scroll or
/// fixed-height container after its first, are laid out with the tight
/// constraint of size zero and placed at the origin, so they take no room. The
/// children of a scroll list that are not in view are not laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Node<'a> {
    /// A leaf of size zero that draws nothing and has no baseline: the
    /// node of a control that gives none.
    #[default]
    Empty,
    /// A leaf of this size, which draws and has no baseline.
    Fixed(Size),
    /// A text leaf, which draws and has the baseline of its first line.
    Text(Text<'a>),
    /// A leaf whose content measures itself, which draws and has the
    /// baseline that its content gives.
    Measured {
        /// The content.
        leaf: &'a Leaf,
        /// The font size token that the content is measured at.
        size: FontSize,
    },
    /// A row.
    Row(Row),
    /// A column.
    Column(Column),
    /// A scroll container.
    Scroll(Scroll),
    /// A scroll list, which lays out only its children in view.
    ScrollList(ScrollList),
    /// A multi-column weighted grid container.
    Grid(Grid),
    /// A main-axis flex container.
    Flex(Flex<'a>),
    /// A token-derived fixed-height container over its first child.
    FixedHeight(FixedHeight),
    /// A one-dimensional painted band sized by a [`SizeToken`].
    Band(Band),
    /// A painted padded frame with an optional title header and vertical
    /// child stacking.
    Frame(Frame<'a>),
}

/// Which axes of a box overflow: its natural size along the axis exceeds
/// the largest size of its constraint, so it took the largest size, and
/// its content reaches beyond it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Overflow {
    /// Whether the box overflows along `x`.
    pub x: bool,
    /// Whether the box overflows along `y`.
    pub y: bool,
}

/// The text of a text leaf as the layout laid it out.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LaidText {
    /// The paragraph, broken at the largest width of the leaf's
    /// constraint (or unwrapped for single-line text inputs), in the
    /// coordinates of the leaf's box.
    pub paragraph: Paragraph,
    /// The colour token of the text.
    pub color: ColorToken,
    /// Optional horizontal `(anchor_x, focus_x)` positions in paragraph
    /// coordinates when requested via [`Text::single_line_selection`].
    pub selection_x: Option<(Fx, Fx)>,
    /// How far beyond the right edge of the box the text is drawn.
    ///
    /// The width of a paragraph is that of its longest line by the advances of its
    /// glyphs, and the last glyph can reach farther, like an `f` in most fonts. So
    /// a text leaf in which the text fits lets half an em behind that line through.
    /// The layout reads no outline; no glyph of the interface fonts that has an
    /// advance reaches farther. It is zero for a text that does not fit, which is
    /// cut at the box, and for the title of a frame, which has the padding beside
    /// it.
    pub(crate) overhang: Fx,
}

/// One box of a [`LayoutTree`]: a control as the layout placed it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TreeBox {
    /// The control.
    pub widget: WidgetId,
    /// The index of the parent's box, which comes earlier; `None` only for
    /// the first box, the root.
    pub parent: Option<usize>,
    /// The kind of the control.
    pub kind: Kind,
    /// The key of the control.
    pub key: Key,
    /// The constraint that the parent passed.
    pub constraint: Constraint,
    /// The position of the box in the content coordinates of its parent:
    /// its parent's position minus the parent's scroll offset, or the
    /// surface's origin for the root.
    pub position: Point,
    /// The size of the box, within its constraint.
    pub size: Size,
    /// The baseline, from the top of the box, if the box has one.
    pub baseline: Option<Fx>,
    /// The scroll offset of a scroll container, along its axis; zero for
    /// every other box.
    pub scroll: Point,
    /// Which axes overflow.
    pub overflow: Overflow,
    /// Whether the control draws: true for text, measured, fixed-size, band
    /// and frame nodes, for [painted](Grid::painted) grids and for
    /// [painted](Flex::painted) flex containers.
    pub draws: bool,
    /// The laid-out text of a text leaf or titled frame.
    pub text: Option<LaidText>,
    /// Whether the box was not laid out, because it is or is in a child of a
    /// [`ScrollList`] that is not in view, or one that a [`Flex`] container has no
    /// room for as a [whole](Flex::whole). Its position, its size and its
    /// constraint are zero, and it has no text.
    pub skipped: bool,
    /// The content of a measured leaf and its boxes.
    pub(crate) measured: Option<LaidLeaf>,
}

impl TreeBox {
    /// The content of the control's measured leaf and its boxes, or `None` for any
    /// other control and for a leaf whose content is not a `T`.
    pub fn measured<T: Measure>(&self) -> Option<(&T, &T::Boxes)> {
        self.measured.as_ref()?.get()
    }
}

/// The layout tree of a surface: a box for each control, in preorder,
/// which is the drawing order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LayoutTree {
    boxes: Vec<TreeBox>,
}

/// What a box of a control counts in the reading of what layouts keep, with the
/// shape of its node and its place in the index.
const BOX_BYTES: usize = 640;
// The index can have as much room again as its entries take.
const _: () = assert!(
    size_of::<TreeBox>()
        + size_of::<Shape>()
        + size_of::<usize>()
        + 2 * size_of::<(WidgetId, usize)>()
        <= BOX_BYTES
);

impl LayoutTree {
    /// The boxes in preorder.
    pub fn boxes(&self) -> &[TreeBox] {
        &self.boxes
    }

    /// The bytes that the boxes and their paragraphs count. A clone shares what
    /// measured leaves have, so that is not in it.
    pub(crate) fn bytes(&self) -> usize {
        let texts = self.boxes.iter().filter_map(|laid| laid.text.as_ref());
        let texts = texts.map(|text| text.paragraph.bytes());
        BOX_BYTES * self.boxes.len() + texts.sum::<usize>()
    }

    /// For each box, how far beyond its right edge what is in it is drawn: the
    /// [overhang](LaidText::overhang) of a text, and what of it reaches out of the
    /// boxes around the text that end where it ends, such as a scroll view of its
    /// width. A box that ends before one of its children does cuts all that is
    /// in it.
    pub(crate) fn overhangs(&self) -> Result<Vec<Fx>, LayoutError> {
        let own = |laid: &TreeBox| laid.text.as_ref().map_or(Fx::ZERO, |text| text.overhang);
        // None for a box that ends before one of its children does.
        let mut overhangs: Vec<Option<Fx>> =
            self.boxes.iter().map(|laid| Some(own(laid))).collect();
        // The boxes in a box come after it.
        for (index, laid) in self.boxes.iter().enumerate().rev() {
            let Some(parent) = laid.parent else {
                continue;
            };
            let overhang = overhangs.get(index).copied().flatten();
            let around = self.boxes.get(parent).ok_or(LayoutError::Order)?;
            let width = around.size.width();
            let end = add(sub(laid.position.x, around.scroll.x)?, laid.size.width())?;
            let beyond = less(add(end, overhang.unwrap_or(Fx::ZERO))?, width);
            if let Some(outer) = overhangs.get_mut(parent) {
                *outer = outer
                    .filter(|_| end <= width)
                    .map(|outer| outer.max(beyond));
            }
        }
        let overhangs = overhangs.into_iter();
        Ok(overhangs
            .map(|overhang| overhang.unwrap_or(Fx::ZERO))
            .collect())
    }

    /// The layout result that hit testing and the drawing pass read: for
    /// each box its control, its parent, its position and size, its scroll
    /// offset and whether it draws.
    pub fn result(&self) -> Result<LayoutResult, LayoutError> {
        let mut result = LayoutResult::new();
        for laid in &self.boxes {
            result.push(LayoutBox {
                widget: laid.widget,
                parent: laid.parent,
                rect: Rect::new(laid.position, laid.size),
                scroll: laid.scroll,
                draws: laid.draws,
            })?;
        }
        Ok(result)
    }

    /// The tree as text, in UTF-8: the line `layout-tree 1`, the format
    /// and its version, and then one line for each box in preorder, each
    /// line followed by a line feed. A box's line holds, separated by
    /// spaces, its index from 0 and then these fields, each named before
    /// its value:
    ///
    /// - `parent`, the index of the parent's box, or `-` for the root;
    /// - `kind`, the name of the control's kind in Rust's debug form, in
    ///   double quotes with escapes;
    /// - `key`, the control's key;
    /// - `min` and `max`, the width and height of the constraint;
    /// - `at`, the position, `x` and `y`;
    /// - `size`, the width and height;
    /// - `baseline`, the baseline, or `-` without one;
    /// - `scroll`, the scroll offset, `x` and `y`;
    /// - `overflow`, `none`, `x`, `y` or `xy`;
    /// - `draws`, `yes` or `no`;
    ///
    /// and the word `skipped` for a box that was not laid out.
    ///
    /// Every number is an integer: a count, a key, or a value in 1/64
    /// pixel. The same tree gives the same text byte for byte. The text and
    /// the boxes of the leaves are not in it.
    pub fn text(&self) -> String {
        let mut text = String::from("layout-tree 1\n");
        for (index, laid) in self.boxes.iter().enumerate() {
            let parent = laid
                .parent
                .map_or_else(|| "-".to_string(), |parent| parent.to_string());
            let baseline = laid
                .baseline
                .map_or_else(|| "-".to_string(), |baseline| baseline.units().to_string());
            let overflow = match (laid.overflow.x, laid.overflow.y) {
                (false, false) => "none",
                (true, false) => "x",
                (false, true) => "y",
                (true, true) => "xy",
            };
            let draws = if laid.draws { "yes" } else { "no" };
            let skipped = if laid.skipped { " skipped" } else { "" };
            // Writing into a `String` does not fail.
            let _ = writeln!(
                text,
                "{index} parent {parent} kind {:?} key {} min {} {} max {} {} at {} {} \
                 size {} {} baseline {baseline} scroll {} {} overflow {overflow} draws {draws}{skipped}",
                laid.kind.name(),
                laid.key.get(),
                laid.constraint.min.width().units(),
                laid.constraint.min.height().units(),
                laid.constraint.max.width().units(),
                laid.constraint.max.height().units(),
                laid.position.x.units(),
                laid.position.y.units(),
                laid.size.width().units(),
                laid.size.height().units(),
                laid.scroll.x.units(),
                laid.scroll.y.units(),
            );
        }
        text
    }
}

/// Lays the controls of `tree` out under `constraint`, the root's
/// constraint, with the values of `tokens` and the text metrics of
/// `fonts`, and returns the layout tree.
///
/// Each control gives its node through [`Control::layout`], from its value
/// and presentation state. A parent passes each child a constraint, the
/// child reports its size and an optional baseline, and the parent places
/// it:
///
/// - A row passes each child a width from 0 to [`MAX_LAYOUT_INPUT`] and a
///   height from 0 to its own largest height less its padding above and
///   below; it puts the children side by side from its left padding, with
///   its spacing between them, and aligns them across it. Its natural
///   size is the size of the children with the spacing and padding. A
///   column does the same along `y`.
/// - Aligned by baseline, the children of a row have their baselines at
///   one height; a child without one puts its bottom edge there. The
///   row's content is then as tall as the largest height above the
///   baseline and the largest height below it together. A row or column
///   has the baseline of its first child that has one, moved by the
///   child's position.
/// - A text leaf is laid out by `fonts` at the largest width of its
///   constraint, breaking lines there and at the line breaks of its text;
///   its natural size is the size of the paragraph, and its baseline that
///   of its first line.
/// - A measured leaf is measured by its content, with the largest width of
///   its constraint, `tokens` and `fonts`; its natural size and its baseline
///   are those that the content gives, and the tree keeps the boxes for
///   drawing. A side beyond [`MAX_LAYOUT_INPUT`] is cut to it like any size
///   that exceeds the constraint, and does not fail the layout.
/// - A scroll container passes its first child, the content, a length
///   from 0 to [`MAX_LAYOUT_INPUT`] along its axis and up to its own
///   largest size across it, and takes the content's size within its
///   constraint, without overflow. Its offset is the request brought into
///   0 to the content's length less its own, or 0 when the content is
///   shorter.
/// - A scroll list passes each child in view a width from 0 to its own largest
///   width and a height from 0 to [`MAX_LAYOUT_INPUT`]. It lays its children
///   out from the one that it asks for, downwards and then upwards until the
///   list is full, and brings the child that it reveals into view. It passes
///   the others nothing, and their boxes and those below them are skipped. An
///   input out of range in one of them fails the layout only when the list
///   comes to that child while it looks for its place.
/// - A grid divides its available width (less padding and column gaps)
///   across 1 to [`MAX_GRID_COLUMNS`] integer-weighted tracks with
///   deterministic left-to-right remainder distribution, lays children out
///   left to right and top to bottom, and aligns cells vertically inside
///   each row.
/// - A flex container lays out fixed children (`weight == 0`) along its
///   main axis first, then shares the remaining bounded main-axis space
///   proportionally among weighted children (`weight > 0`), giving each
///   weighted child a tight main-axis share. A fixed child that is shown
///   [whole](Flex::whole) or not at all gets its natural length, or its box and
///   those below it are skipped and the spacing beside it is not there. An input
///   out of range in it fails the layout in both cases.
/// - A fixed-height container derives a target height from the active
///   design tokens (`HeightSpec::Lines` or `HeightSpec::Token`), passes
///   its first child that tight height and its own maximum width, and
///   marks vertical overflow when the target exceeds its constraint.
/// - Every box takes its natural size brought into its constraint. Where
///   the natural size exceeds the largest size, the box takes the largest
///   size and marks the overflow of that axis; its children keep their
///   natural sizes and positions.
///
/// The layout reads only its input: the controls with their presentation
/// states, `constraint`, `tokens` and the text metrics of `fonts`, which
/// changes only its context of text layout. Every coordinate is an `Fx`,
/// and a half, for a centred child, is rounded by `kosmo_types::round`.
/// It returns [`LayoutError::InputOutOfRange`] and no tree for a
/// constraint whose smallest size exceeds its largest, for a constraint,
/// a fixed-size leaf, the size of a paragraph, a scroll request or the place
/// that a scroll list asks for beyond [`MAX_LAYOUT_INPUT`], and for a table
/// of tokens with a negative spacing, a spacing beyond [`MAX_LAYOUT_INPUT`] or a font size that `kosmo-text`
/// does not lay out; and [`LayoutError::Overflow`] when a sum of lengths,
/// or a position that the text layout gives, does not fit the numeric
/// representation. It never panics.
pub fn layout<A: App>(
    tree: &Tree<A>,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
) -> Result<LayoutTree, LayoutError> {
    relayout(tree, constraint, tokens, fonts, 0, None).map(|(kept, _)| kept.tree)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OwnedText {
    text: String,
    font: Font,
    size: FontSize,
    color: ColorToken,
    single_line: bool,
    first_line: bool,
    selection_bytes: Option<(usize, usize)>,
}

impl OwnedText {
    fn from_text(text: Text<'_>) -> OwnedText {
        OwnedText {
            text: text.text.to_string(),
            font: text.font,
            size: text.size,
            color: text.color,
            single_line: text.single_line,
            first_line: text.first_line,
            selection_bytes: text.selection_bytes,
        }
    }

    fn as_text(&self) -> Text<'_> {
        let base = Text {
            first_line: self.first_line,
            ..Text::new(&self.text, self.font, self.size).color(self.color)
        };
        match self.selection_bytes {
            Some((anchor, focus)) => base.single_line_selection(anchor, focus),
            None => Text {
                single_line: self.single_line,
                ..base
            },
        }
    }
}

/// A layout node as a layout keeps it for the next: the node with its text
/// owned and, for a scroll container or a scroll list, without its request,
/// which changes only what is in view.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shape {
    Empty,
    Fixed(Size),
    Text(OwnedText),
    Measured {
        leaf: Leaf,
        size: FontSize,
    },
    Row(Row),
    Column(Column),
    Scroll {
        axis: Axis,
        wraps: bool,
    },
    ScrollList {
        spacing: Option<Space>,
    },
    Grid(Grid),
    Flex {
        axis: Axis,
        weights: Vec<u16>,
        limits: Vec<(usize, HeightSpec)>,
        whole: Vec<usize>,
        spacing: Option<Space>,
        padding: Option<Space>,
        align: Align,
        painted: bool,
    },
    FixedHeight(FixedHeight),
    Band(Band),
    Frame {
        title: Option<OwnedText>,
        padding: Option<Space>,
        spacing: Option<Space>,
        fill_width: bool,
    },
}

/// What a node asks for beside its shape: the offset of a scroll container or
/// the place of a scroll list, and the default for other nodes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Request {
    offset: Fx,
    list: ListRequest,
}

impl Shape {
    /// The shape of `node` and its request.
    fn of(node: Node<'_>) -> (Shape, Request) {
        match node {
            Node::Empty => (Shape::Empty, Request::default()),
            Node::Fixed(size) => (Shape::Fixed(size), Request::default()),
            Node::Text(text) => (Shape::Text(OwnedText::from_text(text)), Request::default()),
            Node::Measured { leaf, size } => (
                Shape::Measured {
                    leaf: leaf.clone(),
                    size,
                },
                Request::default(),
            ),
            Node::Row(row) => (Shape::Row(row), Request::default()),
            Node::Column(column) => (Shape::Column(column), Request::default()),
            Node::Scroll(Scroll {
                axis,
                request,
                wraps,
            }) => {
                let request = Request {
                    offset: request,
                    ..Request::default()
                };
                (Shape::Scroll { axis, wraps }, request)
            }
            Node::ScrollList(ScrollList { spacing, request }) => {
                let request = Request {
                    list: request,
                    ..Request::default()
                };
                (Shape::ScrollList { spacing }, request)
            }
            Node::Grid(grid) => (Shape::Grid(grid), Request::default()),
            Node::Flex(flex) => (
                Shape::Flex {
                    axis: flex.axis,
                    weights: flex.weights.to_vec(),
                    limits: flex.limits.to_vec(),
                    whole: flex.whole.to_vec(),
                    spacing: flex.spacing,
                    padding: flex.padding,
                    align: flex.align,
                    painted: flex.painted,
                },
                Request::default(),
            ),
            Node::FixedHeight(fixed) => (Shape::FixedHeight(fixed), Request::default()),
            Node::Band(band) => (Shape::Band(band), Request::default()),
            Node::Frame(frame) => (
                Shape::Frame {
                    title: frame.title.map(OwnedText::from_text),
                    padding: frame.padding,
                    spacing: frame.spacing,
                    fill_width: frame.fill_width,
                },
                Request::default(),
            ),
        }
    }
}

/// What the layout pass of a round keeps of a surface's layout for the
/// next: the layout tree, the shape of each box's control, where each
/// box's subtree ends in preorder, the box of each control, and the
/// constraint, tokens and font set it was laid out with.
#[derive(Debug)]
pub(crate) struct Kept {
    tree: LayoutTree,
    shapes: Vec<Shape>,
    ends: Vec<usize>,
    index: BTreeMap<WidgetId, usize>,
    /// The scroll lists that are laid out.
    lists: BTreeMap<WidgetId, KeptList>,
    constraint: Constraint,
    tokens: Tokens,
    fonts: u64,
    /// How many controls the layout visited, as [`Pass`] counts them. It
    /// tells how the layout was made and not what it is, so neither the
    /// tree nor its text holds it.
    #[cfg(feature = "call-probes")]
    visits: u64,
    /// Total sub-parts reported by measured leaves through
    /// [`MeasureContext::count_parts`] during this layout.
    #[cfg(feature = "call-probes")]
    leaf_parts: u64,
}

/// What a layout keeps of a scroll list: what the list asked for and the place
/// that it got.
#[derive(Clone, Copy, Debug)]
struct KeptList {
    asked: ListRequest,
    place: ListPlace,
}

impl KeptList {
    /// Whether the list, with the same children, is laid out as it is when it
    /// asks for `request`: for what it asked before, or for the place that it
    /// got.
    fn gives(&self, request: &ListRequest) -> bool {
        let start = self.place.at_start && request.anchor == ListAnchor::default();
        *request == self.asked
            || (start || request.anchor == self.place.anchor)
                && (request.reveal.is_none() || request.reveal == self.asked.reveal)
    }

    /// The same list when it asks for `request`, which [gives](KeptList::gives)
    /// the same layout.
    fn asking(self, request: ListRequest) -> KeptList {
        let mut place = self.place;
        place.revealed = place.revealed.filter(|_| request.reveal.is_some());
        KeptList {
            asked: request,
            place,
        }
    }
}

impl Kept {
    /// The layout tree.
    pub(crate) fn tree(&self) -> &LayoutTree {
        &self.tree
    }

    /// How many controls the layout visited.
    #[cfg(feature = "call-probes")]
    pub(crate) fn visits(&self) -> u64 {
        self.visits
    }

    /// Total sub-parts reported by measured leaves during this layout.
    #[cfg(feature = "call-probes")]
    pub(crate) fn leaf_parts(&self) -> u64 {
        self.leaf_parts
    }

    /// The box of the control `id`, if the layout has one.
    pub(crate) fn laid(&self, id: WidgetId) -> Option<&TreeBox> {
        self.index.get(&id).and_then(|&at| self.tree.boxes.get(at))
    }

    /// Each scroll container of the tree with its clamped offset, laid-out
    /// viewport main-axis extent, and scroll range (`(content - viewport).max(0)`).
    pub(crate) fn scroll_metrics(&self) -> impl Iterator<Item = (WidgetId, Fx, Fx, Fx)> + '_ {
        self.tree
            .boxes
            .iter()
            .enumerate()
            .zip(&self.shapes)
            .filter_map(|((at, laid), shape)| match shape {
                Shape::Scroll { axis, .. } if !laid.skipped => {
                    let viewport = main(laid.size, *axis);
                    let content = self
                        .children(at)
                        .next()
                        .and_then(|child| self.tree.boxes.get(child))
                        .map_or(Size::ZERO, |child| child.size);
                    let range = less(main(content, *axis), viewport);
                    Some((laid.widget, main_of(laid.scroll, *axis), viewport, range))
                }
                _ => None,
            })
    }

    /// Each scroll list that is laid out, with its place.
    pub(crate) fn list_places(&self) -> impl Iterator<Item = (WidgetId, ListPlace)> + '_ {
        self.lists.iter().map(|(&id, list)| (id, list.place))
    }

    /// Whether each scroll list is laid out as its control in `tree` now asks.
    pub(crate) fn lists_follow<A: App>(&self, tree: &Tree<A>) -> bool {
        self.lists.iter().all(|(&id, list)| {
            tree.node(id).is_none_or(|node| {
                let (_, request) = Shape::of(node.control.layout(&node.state));
                list.gives(&request.list)
            })
        })
    }

    /// The bytes that the layout counts, with its texts and measured leaves.
    pub(crate) fn bytes(&self) -> usize {
        let texts = self.shapes.iter().map(|shape| match shape {
            Shape::Text(text)
            | Shape::Frame {
                title: Some(text), ..
            } => text.text.len(),
            _ => 0,
        });
        let leaves = self.tree.boxes.iter();
        let leaves = leaves.filter_map(|laid| laid.measured.as_ref());
        self.tree.bytes() + texts.sum::<usize>() + leaves.map(LaidLeaf::bytes).sum::<usize>()
    }

    /// The controls whose measured leaf has a place to bring into view, each
    /// with the number of the move that led there.
    pub(crate) fn reveals(&self) -> impl Iterator<Item = (WidgetId, u64)> + '_ {
        self.tree.boxes.iter().filter_map(|laid| {
            let reveal = laid.measured.as_ref()?.reveal()?;
            Some((laid.widget, reveal.turn))
        })
    }

    /// The scroll containers around the control `id` that have to move so that
    /// the place its measured leaf brings into view is seen, each with its new
    /// offset in whole pixels, so that a leaf that draws on whole pixels does not
    /// move against the viewport. A place that is longer than a viewport is seen
    /// from its start. A scroll list does not move for it.
    pub(crate) fn revealing(&self, id: WidgetId) -> Vec<(WidgetId, Fx)> {
        let mut moves = Vec::new();
        let boxes = &self.tree.boxes;
        let mut next = self.index.get(&id).copied();
        let leaf = next.and_then(|at| boxes.get(at)?.measured.as_ref());
        let Some(Reveal { rect, .. }) = leaf.and_then(LaidLeaf::reveal) else {
            return moves;
        };
        // How far the place is from the origin of the box `at`, in 1/64 pixel.
        let along = |point: Point, axis| i64::from(main_of(point, axis).units());
        let mut x = along(rect.origin(), Axis::X);
        let mut y = along(rect.origin(), Axis::Y);
        while let Some((at, laid)) = next.and_then(|at| Some((at, boxes.get(at)?))) {
            if let Some(&Shape::Scroll { axis, .. }) = self.shapes.get(at) {
                let start = match axis {
                    Axis::X => &mut x,
                    Axis::Y => &mut y,
                };
                let length = |size| i64::from(main(size, axis).units());
                let viewport = length(laid.size);
                let content = self.children(at).next().and_then(|child| boxes.get(child));
                let range = content.map_or(0, |child| length(child.size) - viewport);
                let before = along(laid.scroll, axis);
                let end = *start + length(rect.size());
                let after = before
                    .max((end - viewport + 63).div_euclid(64) * 64)
                    .min(start.div_euclid(64) * 64)
                    .min(range)
                    .max(0);
                // An offset is at most the length of the content.
                if after != before
                    && let Ok(units) = i32::try_from(after)
                {
                    moves.push((laid.widget, Fx::from_units(units)));
                }
                *start -= after;
            }
            x += along(laid.position, Axis::X);
            y += along(laid.position, Axis::Y);
            next = laid.parent;
        }
        moves
    }

    /// Gives each scroll container of the tree the offset that the
    /// request of its control's node in `tree` now gives, brought into the
    /// range of its content, without laying anything out: the layout of the
    /// tree after a change of these requests alone, while each request is within
    /// `MAX_LAYOUT_INPUT` either way. A container whose node now differs in
    /// more than its request keeps its offset. A scroll list has to be laid out
    /// to follow its request.
    pub(crate) fn follow_requests<A: App>(&mut self, tree: &Tree<A>) {
        for at in 0..self.tree.boxes.len() {
            let Some(Shape::Scroll { axis, .. }) = self.shapes.get(at) else {
                continue;
            };
            let axis = *axis;
            let Some(laid) = self.tree.boxes.get(at).filter(|laid| !laid.skipped) else {
                continue;
            };
            let Some(node) = tree.node(laid.widget) else {
                continue;
            };
            let (shape, request) = Shape::of(node.control.layout(&node.state));
            if self.shapes.get(at) != Some(&shape) {
                continue;
            }
            let content = self.children(at).next();
            let content = content
                .and_then(|child| self.tree.boxes.get(child))
                .map_or(Size::ZERO, |child| child.size);
            if let Some(laid) = self.tree.boxes.get_mut(at) {
                laid.scroll = offset(axis, request.offset, content, laid.size);
            }
        }
    }

    /// Whether the children of the box `at` are the controls `children`,
    /// in this order.
    fn children_are(&self, at: usize, children: &[WidgetId]) -> bool {
        let mut kept = self.children(at);
        children.iter().all(|&child| {
            kept.next()
                .and_then(|index| self.tree.boxes.get(index))
                .is_some_and(|laid| laid.widget == child)
        }) && kept.next().is_none()
    }

    /// The indices of the children of the box `at`, in order.
    fn children(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.end(at);
        let mut next = at + 1;
        std::iter::from_fn(move || {
            (next < end).then(|| {
                let child = next;
                next = self.end(child).max(child + 1);
                child
            })
        })
    }

    /// Where the subtree of the box `at` ends in preorder.
    fn end(&self, at: usize) -> usize {
        self.ends.get(at).copied().unwrap_or(at)
    }
}

/// How much a layout did: the boxes whose size and children's positions it
/// computed, and the text leaves it laid out with the font set. The boxes
/// that it took from the layout before do not count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Work {
    pub(crate) laid: usize,
    pub(crate) texts: usize,
}

/// Lays the controls of `tree` out as [`layout`] does, with the font set
/// `fonts` named by the number `fonts_id`, and keeps the result for the
/// next layout, which takes `kept`, this layout's, as the one before.
///
/// When `kept` was laid out under the same constraint, with the same
/// tokens and the same font set, only dirty subtrees are laid out again. A
/// control is dirty when it is new, when its layout node differs from the
/// one before other than in its request, or when its children differ.
/// A subtree without a dirty control under the constraint of the layout
/// before is taken from it whole. A box whose control is not dirty and
/// whose children came out with the sizes and baselines of the layout
/// before keeps its size and its children's positions; otherwise its parent
/// computes them again, so the work goes up from a dirty control only while
/// sizes or baselines change, and stops at the latest at a box under a
/// tight constraint whose baseline stays, a layout boundary. A scroll
/// container's offset always follows its current request, so a change of
/// the request alone moves only the container's content. A scroll list whose
/// request changed goes through its children again, and lays out those that
/// come into view; its own size stays. With another constraint, other tokens
/// or another font set the whole tree is laid out again. A measured leaf that is measured again is given its content and
/// boxes of `kept`, unless the font set is another one. The result is that
/// of [`layout`] byte for byte.
pub(crate) fn relayout<A: App>(
    tree: &Tree<A>,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
    fonts_id: u64,
    kept: Option<&Kept>,
) -> Result<(Kept, Work), LayoutError> {
    relayout_inner(
        tree,
        constraint,
        tokens,
        fonts,
        fonts_id,
        kept,
        #[cfg(feature = "call-probes")]
        false,
    )
}

#[cfg(feature = "call-probes")]
pub(crate) fn relayout_with_skip<A: App>(
    tree: &Tree<A>,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
    fonts_id: u64,
    kept: Option<&Kept>,
    skip_leaf_reuse: bool,
) -> Result<(Kept, Work), LayoutError> {
    relayout_inner(
        tree,
        constraint,
        tokens,
        fonts,
        fonts_id,
        kept,
        skip_leaf_reuse,
    )
}

fn relayout_inner<A: App>(
    tree: &Tree<A>,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
    fonts_id: u64,
    kept: Option<&Kept>,
    #[cfg(feature = "call-probes")] skip_leaf_reuse: bool,
) -> Result<(Kept, Work), LayoutError> {
    check_tokens(tokens)?;
    check_constraint(constraint)?;
    let last = kept.filter(|kept| kept.fonts == fonts_id);
    let kept = last.filter(|kept| kept.constraint == constraint && kept.tokens == *tokens);
    let mut marks = marks(tree, kept)?;
    let mut pass = Pass {
        tree,
        tokens,
        fonts,
        marks: &marks,
        kept,
        last,
        boxes: Vec::with_capacity(tree.len()),
        lists: BTreeMap::new(),
        work: Work::default(),
        #[cfg(feature = "call-probes")]
        visits: 0,
        #[cfg(feature = "call-probes")]
        leaf_parts: 0,
        #[cfg(feature = "call-probes")]
        skip_leaf_reuse,
    };
    if let Some(root) = tree.root() {
        pass.lay(root, None, constraint)?;
    }
    #[cfg(feature = "call-probes")]
    let (visits, leaf_parts) = (pass.visits, pass.leaf_parts);
    let (boxes, mut lists, work) = (pass.boxes, pass.lists, pass.work);
    let mut ends: Vec<usize> = (1..=boxes.len()).collect();
    for (index, laid) in boxes.iter().enumerate().rev() {
        let end = ends.get(index).copied().unwrap_or(index);
        if let Some(parent_end) = laid.parent.and_then(|parent| ends.get_mut(parent)) {
            *parent_end = (*parent_end).max(end);
        }
    }
    let mut shapes = Vec::with_capacity(boxes.len());
    let mut index = BTreeMap::new();
    for (at, laid) in boxes.iter().enumerate() {
        let mark = marks.remove(&laid.widget).ok_or(LayoutError::Order)?;
        shapes.push(mark.shape);
        index.insert(laid.widget, at);
        if laid.skipped {
            lists.remove(&laid.widget);
        }
    }
    let kept = Kept {
        tree: LayoutTree { boxes },
        shapes,
        ends,
        index,
        lists,
        constraint,
        tokens: *tokens,
        fonts: fonts_id,
        #[cfg(feature = "call-probes")]
        visits,
        #[cfg(feature = "call-probes")]
        leaf_parts,
    };
    Ok((kept, work))
}

/// A control's layout node in this layout and whether it or its subtree
/// changed since the layout before.
struct Mark {
    /// The shape of the control's node.
    shape: Shape,
    /// The request of the control's node.
    request: Request,
    /// The control is dirty: new, with another shape or other children.
    dirty: bool,
    /// The control or one of its descendants is dirty, or is a scroll list that
    /// asks for another place.
    below: bool,
}

/// The mark of each control of `tree` against `kept`, the layout before:
/// each control's node is taken once, children before their parents.
fn marks<A: App>(
    tree: &Tree<A>,
    kept: Option<&Kept>,
) -> Result<BTreeMap<WidgetId, Mark>, LayoutError> {
    let mut marks: BTreeMap<WidgetId, Mark> = BTreeMap::new();
    for id in tree.preorder().into_iter().rev() {
        let node = tree.node(id).ok_or(LayoutError::Order)?;
        let (shape, request) = Shape::of(node.control.layout(&node.state));
        let before = kept.and_then(|kept| kept.index.get(&id).map(|&at| (kept, at)));
        let dirty = !before.is_some_and(|(kept, at)| {
            kept.shapes.get(at) == Some(&shape) && kept.children_are(at, &node.children)
        });
        let asks = kept
            .and_then(|kept| kept.lists.get(&id))
            .is_some_and(|list| !list.gives(&request.list));
        let below = dirty
            || asks
            || node
                .children
                .iter()
                .any(|child| marks.get(child).is_some_and(|mark| mark.below));
        let mark = Mark {
            shape,
            request,
            dirty,
            below,
        };
        marks.insert(id, mark);
    }
    Ok(marks)
}

/// A layout in progress: the boxes laid out so far, in preorder, the marks
/// of the controls, the layout before, if any, to take boxes from, the
/// layout before with the same font set, for measured leaves, and the work
/// so far.
struct Pass<'t, 'f, A: App> {
    tree: &'t Tree<A>,
    tokens: &'t Tokens,
    fonts: &'f mut FontSet,
    marks: &'t BTreeMap<WidgetId, Mark>,
    kept: Option<&'t Kept>,
    last: Option<&'t Kept>,
    boxes: Vec<TreeBox>,
    lists: BTreeMap<WidgetId, KeptList>,
    work: Work,
    /// How many controls the layout visited so far. A visit is one entry
    /// of [`Pass::lay`], so a subtree that is taken whole from the layout
    /// before counts once, for its root. [`marks`] looks at every control
    /// in every layout, so it does not count.
    #[cfg(feature = "call-probes")]
    visits: u64,
    /// Total sub-parts reported by measured leaves during this pass.
    #[cfg(feature = "call-probes")]
    leaf_parts: u64,
    /// Whether measured leaves skip reusing previous boxes.
    #[cfg(feature = "call-probes")]
    skip_leaf_reuse: bool,
}

/// What a node gives its box once its children are placed.
struct Laid {
    size: Size,
    baseline: Option<Fx>,
    scroll: Point,
    overflow: Overflow,
    draws: bool,
    text: Option<LaidText>,
    measured: Option<LaidLeaf>,
}

impl Laid {
    /// A leaf of natural size `natural` under `constraint`.
    fn leaf(natural: Size, constraint: Constraint, draws: bool) -> Result<Laid, LayoutError> {
        Ok(Laid {
            size: constraint.clamp(natural)?,
            baseline: None,
            scroll: Point::default(),
            overflow: constraint.overflow(natural),
            draws,
            text: None,
            measured: None,
        })
    }
}

/// A row or a column, along its main axis.
struct Lane {
    axis: Axis,
    spacing: Option<Space>,
    padding: Option<Space>,
    align: RowAlign,
}

impl Lane {
    /// The lane of `row`.
    fn row(row: &Row) -> Lane {
        Lane {
            axis: Axis::X,
            spacing: row.spacing,
            padding: row.padding,
            align: row.align,
        }
    }

    /// The lane of `column`.
    fn column(column: &Column) -> Lane {
        let align = match column.align {
            Align::Start => RowAlign::Start,
            Align::Center => RowAlign::Center,
            Align::End => RowAlign::End,
        };
        Lane {
            axis: Axis::Y,
            spacing: column.spacing,
            padding: column.padding,
            align,
        }
    }
}

/// One pixel, in 1/64 pixel.
const PIXEL: i64 = 64;

/// `length` in 1/64 pixel, rounded down to a whole pixel.
fn whole_down(length: Fx) -> i64 {
    i64::from(length.units()).div_euclid(PIXEL) * PIXEL
}

/// `length` in 1/64 pixel, rounded up to a whole pixel.
fn whole_up(length: Fx) -> i64 {
    (i64::from(length.units()) + PIXEL - 1).div_euclid(PIXEL) * PIXEL
}

/// The length of `units`, in 1/64 pixel.
fn length(units: i64) -> Result<Fx, LayoutError> {
    i32::try_from(units)
        .map(Fx::from_units)
        .map_err(|_| LayoutError::Overflow)
}

/// The children of a scroll list while a layout looks for those in view. Every
/// place and length is in 1/64 pixel, and all but the height of the list are
/// whole pixels.
struct Items<'c> {
    children: &'c [WidgetId],
    /// The constraint of each child.
    constraint: Constraint,
    /// The spacing.
    gap: i64,
    /// The height of the list.
    height: i64,
    /// The height of the list in whole pixels.
    room: i64,
    /// The boxes of each child that is laid out, and the height that it takes.
    laid: Vec<Option<(Vec<TreeBox>, i64)>>,
    /// The top of each child from `first` to `last`.
    tops: Vec<i64>,
    first: usize,
    last: usize,
}

impl Items<'_> {
    /// Where the child `at` ends, which is laid out.
    fn end(&self, at: usize) -> i64 {
        self.tops[at] + self.laid[at].as_ref().map_or(0, |(_, height)| *height)
    }

    /// Moves the children from `first` to `last` down by `length`.
    fn shift(&mut self, length: i64) {
        for top in &mut self.tops[self.first..=self.last] {
            *top += length;
        }
    }
}

impl<A: App> Pass<'_, '_, A> {
    /// Lays out the control `id` under `constraint`, as a child of the box
    /// `parent`, with its subtree, and returns the index of its box. The
    /// box is at the origin; its parent places it.
    fn lay(
        &mut self,
        id: WidgetId,
        parent: Option<usize>,
        constraint: Constraint,
    ) -> Result<usize, LayoutError> {
        #[cfg(feature = "call-probes")]
        {
            self.visits += 1;
        }
        let (tree, marks) = (self.tree, self.marks);
        let node = tree.node(id).ok_or(LayoutError::Order)?;
        let mark = marks.get(&id).ok_or(LayoutError::Order)?;
        let before = self.before(id, constraint);
        if let Some(at) = before
            && !mark.below
        {
            return self.copy(at, parent);
        }
        let index = self.boxes.len();
        self.boxes.push(TreeBox {
            widget: id,
            parent,
            kind: node.control.kind(),
            key: node.key,
            constraint,
            position: Point::default(),
            size: Size::ZERO,
            baseline: None,
            scroll: Point::default(),
            overflow: Overflow::default(),
            draws: false,
            text: None,
            skipped: false,
            measured: None,
        });
        let children = node.children.as_slice();
        // The children that the node places, laid out first.
        let placed = match &mark.shape {
            Shape::Row(row) => self.lay_lane(index, children, constraint, &Lane::row(row))?,
            Shape::Column(column) => {
                self.lay_lane(index, children, constraint, &Lane::column(column))?
            }
            Shape::Grid(grid) => self.lay_grid(index, children, constraint, *grid)?,
            Shape::Flex {
                axis,
                weights,
                limits,
                whole,
                spacing,
                padding,
                ..
            } => self.lay_flex(
                index, children, constraint, *axis, weights, limits, whole, *spacing, *padding,
            )?,
            Shape::FixedHeight(fixed) => {
                self.lay_fixed_height(index, children, constraint, *fixed)?
            }
            Shape::Frame { padding, .. } => {
                self.lay_frame(index, children, constraint, *padding)?
            }
            Shape::Band(_) => {
                self.unplaced(index, children)?;
                Vec::new()
            }
            Shape::ScrollList { spacing } => {
                let laid = self.lay_list(index, children, constraint, *spacing, mark)?;
                return self.finish(index, laid);
            }
            Shape::Scroll { axis, wraps } => {
                check_request(mark.request.offset)?;
                let mut inner = Constraint::new(
                    Size::ZERO,
                    size(*axis, MAX_LAYOUT_INPUT, cross(constraint.max, *axis))?,
                );
                inner.wrap = wraps.then_some(constraint.max.width());
                match children.split_first() {
                    Some((&first, rest)) => {
                        let content = self.lay(first, Some(index), inner)?;
                        self.unplaced(index, rest)?;
                        vec![content]
                    }
                    None => Vec::new(),
                }
            }
            Shape::Fixed(size) => {
                check_size(*size)?;
                self.unplaced(index, children)?;
                Vec::new()
            }
            Shape::Empty | Shape::Text(_) | Shape::Measured { .. } => {
                self.unplaced(index, children)?;
                Vec::new()
            }
        };
        let kept = before.filter(|&at| !mark.dirty && self.same_results(at, &placed));
        let laid = match kept {
            Some(at) => self.keep(at, &placed, mark)?,
            None => {
                self.work.laid += 1;
                self.compute(id, mark, &placed, constraint)?
            }
        };
        self.finish(index, laid)
    }

    /// Gives the box `index` its result, and returns the index.
    fn finish(&mut self, index: usize, laid: Laid) -> Result<usize, LayoutError> {
        let laid_box = self.boxes.get_mut(index).ok_or(LayoutError::Order)?;
        laid_box.size = laid.size;
        laid_box.baseline = laid.baseline;
        laid_box.scroll = laid.scroll;
        laid_box.overflow = laid.overflow;
        laid_box.draws = laid.draws;
        laid_box.text = laid.text;
        laid_box.measured = laid.measured;
        Ok(index)
    }

    /// The box of the control `id` in the layout before, when that layout
    /// passed it `constraint` too.
    fn before(&self, id: WidgetId, constraint: Constraint) -> Option<usize> {
        let kept = self.kept?;
        let at = *kept.index.get(&id)?;
        let laid = kept.tree.boxes.get(at)?;
        (laid.constraint == constraint && !laid.skipped).then_some(at)
    }

    /// Takes the box `at` of the layout before with its subtree, as a child
    /// of the box `parent`, and returns the index of its box. The offset of
    /// each scroll container in it follows its current request.
    fn copy(&mut self, at: usize, parent: Option<usize>) -> Result<usize, LayoutError> {
        let kept = self.kept.ok_or(LayoutError::Order)?;
        let base = self.boxes.len();
        for from in at..kept.end(at) {
            let mut laid = kept.tree.boxes.get(from).ok_or(LayoutError::Order)?.clone();
            if from == at {
                // `Pass::lay` returns each box at the origin for its parent to place.
                laid.position = Point::default();
            }
            laid.parent = match laid.parent {
                _ if from == at => parent,
                Some(old) => Some(
                    old.checked_sub(at)
                        .and_then(|offset| base.checked_add(offset))
                        .ok_or(LayoutError::Order)?,
                ),
                None => return Err(LayoutError::Order),
            };
            if let Some(list) = kept.lists.get(&laid.widget) {
                let mark = self.marks.get(&laid.widget).ok_or(LayoutError::Order)?;
                let list = list.asking(mark.request.list);
                self.lists.insert(laid.widget, list);
            }
            if let Some(Mark {
                shape: Shape::Scroll { axis, .. },
                request: Request {
                    offset: request, ..
                },
                ..
            }) = self.marks.get(&laid.widget)
                && !laid.skipped
            {
                check_request(*request)?;
                let content = kept.children(from).next();
                let content = content
                    .and_then(|child| kept.tree.boxes.get(child))
                    .map_or(Size::ZERO, |child| child.size);
                laid.scroll = offset(*axis, *request, content, laid.size);
            }
            self.boxes.push(laid);
        }
        Ok(base)
    }

    /// Whether the boxes `placed` came out with the sizes and baselines of
    /// the first children of the box `at` in the layout before, and skipped where
    /// those were.
    fn same_results(&self, at: usize, placed: &[usize]) -> bool {
        let Some(kept) = self.kept else {
            return false;
        };
        let mut children = kept.children(at);
        placed.iter().all(|&index| {
            let old = children.next().and_then(|child| kept.tree.boxes.get(child));
            let new = self.boxes.get(index);
            matches!((old, new), (Some(old), Some(new))
                if old.size == new.size
                    && old.baseline == new.baseline
                    && old.skipped == new.skipped)
        })
    }

    /// The result of the box `at` of the layout before, whose control is not
    /// dirty and whose children `placed` came out as before: the children
    /// take their positions of the layout before, and a scroll container's
    /// offset follows its request.
    fn keep(&mut self, at: usize, placed: &[usize], mark: &Mark) -> Result<Laid, LayoutError> {
        let kept = self.kept.ok_or(LayoutError::Order)?;
        let old = kept.tree.boxes.get(at).ok_or(LayoutError::Order)?;
        for (&index, child) in placed.iter().zip(kept.children(at)) {
            let position = kept
                .tree
                .boxes
                .get(child)
                .ok_or(LayoutError::Order)?
                .position;
            self.place(index, position)?;
        }
        let scroll = match mark.shape {
            Shape::Scroll { axis, .. } => {
                let content = placed.first().map_or(Ok(Size::ZERO), |&index| {
                    self.child(index).map(|content| content.size)
                })?;
                offset(axis, mark.request.offset, content, old.size)
            }
            _ => old.scroll,
        };
        Ok(Laid {
            size: old.size,
            baseline: old.baseline,
            scroll,
            overflow: old.overflow,
            draws: old.draws,
            text: old.text.clone(),
            measured: old.measured.clone(),
        })
    }

    /// Computes the result of the box of the control `id`, whose node
    /// `mark` holds, under `constraint`, with its children `placed` laid
    /// out, and places them.
    fn compute(
        &mut self,
        id: WidgetId,
        mark: &Mark,
        placed: &[usize],
        constraint: Constraint,
    ) -> Result<Laid, LayoutError> {
        match &mark.shape {
            Shape::Empty => Laid::leaf(Size::ZERO, constraint, false),
            Shape::Fixed(size) => Laid::leaf(*size, constraint, true),
            Shape::Text(text) => self.text(text.as_text(), constraint),
            Shape::Measured { leaf, size } => self.measured(id, leaf, *size, constraint),
            Shape::Row(row) => self.lane(placed, constraint, &Lane::row(row)),
            Shape::Column(column) => self.lane(placed, constraint, &Lane::column(column)),
            Shape::Grid(grid) => self.grid(placed, constraint, *grid),
            Shape::Flex {
                axis,
                spacing,
                padding,
                align,
                painted,
                ..
            } => {
                let row_align = match align {
                    Align::Start => RowAlign::Start,
                    Align::Center => RowAlign::Center,
                    Align::End => RowAlign::End,
                };
                let lane = Lane {
                    axis: *axis,
                    spacing: *spacing,
                    padding: *padding,
                    align: row_align,
                };
                Ok(Laid {
                    draws: *painted,
                    ..self.lane(placed, constraint, &lane)?
                })
            }
            Shape::FixedHeight(fixed) => self.fixed_height(placed, constraint, *fixed),
            Shape::Band(band) => self.band(constraint, *band),
            Shape::Frame {
                title,
                padding,
                spacing,
                fill_width,
            } => self.frame(
                placed,
                constraint,
                title.as_ref(),
                *padding,
                *spacing,
                *fill_width,
            ),
            // `Pass::lay` lays a scroll list out as a whole.
            Shape::ScrollList { .. } => Err(LayoutError::Order),
            Shape::Scroll { axis, .. } => {
                let content = placed.first().map_or(Ok(Size::ZERO), |&index| {
                    self.child(index).map(|content| content.size)
                })?;
                let taken = constraint.clamp(content)?;
                Ok(Laid {
                    size: taken,
                    baseline: None,
                    scroll: offset(*axis, mark.request.offset, content, taken),
                    overflow: Overflow::default(),
                    draws: false,
                    text: None,
                    measured: None,
                })
            }
        }
    }

    /// Lays out `children` of the box `parent`, which its node does not lay
    /// out, with the tight constraint of size zero at the origin.
    fn unplaced(&mut self, parent: usize, children: &[WidgetId]) -> Result<(), LayoutError> {
        for &child in children {
            self.lay(child, Some(parent), Constraint::tight(Size::ZERO))?;
        }
        Ok(())
    }

    /// The box `index`.
    fn child(&self, index: usize) -> Result<&TreeBox, LayoutError> {
        self.boxes.get(index).ok_or(LayoutError::Order)
    }

    /// Places the box `index` at `position`.
    fn place(&mut self, index: usize, position: Point) -> Result<(), LayoutError> {
        let laid_box = self.boxes.get_mut(index).ok_or(LayoutError::Order)?;
        laid_box.position = position;
        Ok(())
    }

    /// The value of the spacing token `space`, or zero without one.
    fn space(&self, space: Option<Space>) -> Fx {
        space.map_or(Fx::ZERO, |space| self.tokens.space(space))
    }

    /// Lays out a text leaf under `constraint`.
    fn text(&mut self, text: Text<'_>, constraint: Constraint) -> Result<Laid, LayoutError> {
        let font = match text.font {
            Font::Sans => SANS,
            Font::Mono => MONO,
        };
        // The font sizes of the tokens were checked on entry.
        let style = TextStyle::new(font, self.tokens.font_size(text.size))
            .map_err(|_| LayoutError::InputOutOfRange)?;
        // The width is at most `MAX_LAYOUT_INPUT`, which the text layout
        // accepts, so its only error is a position that does not fit.
        self.work.texts += 1;
        let max_width = if text.single_line {
            None
        } else {
            Some(constraint.wrap_width())
        };
        let mut paragraph = TextShaper::shape_paragraph(self.fonts, text.text, style, max_width)
            .map_err(|_| LayoutError::Overflow)?;
        if text.first_line
            && let [first, _, ..] = paragraph.lines()
        {
            self.work.texts += 1;
            let first = text.text.get(first.text()).unwrap_or_default().trim_end();
            paragraph = TextShaper::shape_paragraph(self.fonts, first, style, None)
                .map_err(|_| LayoutError::Overflow)?;
        }
        let selection_x = match text.selection_bytes {
            Some((anchor, focus)) => {
                let ax = TextShaper::caret_x(self.fonts, text.text, style, anchor)
                    .map_err(|_| LayoutError::Overflow)?;
                let fx = if focus == anchor {
                    ax
                } else {
                    TextShaper::caret_x(self.fonts, text.text, style, focus)
                        .map_err(|_| LayoutError::Overflow)?
                };
                Some((ax, fx))
            }
            None => None,
        };
        let natural =
            Size::new(paragraph.width(), paragraph.height()).ok_or(LayoutError::Overflow)?;
        check_size(natural)?;
        let mut laid = Laid::leaf(natural, constraint, true)?;
        laid.baseline = paragraph.lines().first().map(|line| line.baseline());
        let width = laid.size.width();
        let overhang = if paragraph.width() <= width {
            let half_em = Fx::from_units(style.size().units() / 2);
            less(add(paragraph.width(), half_em)?, width)
        } else {
            Fx::ZERO
        };
        laid.text = Some(LaidText {
            paragraph,
            color: text.color,
            selection_x,
            overhang,
        });
        Ok(laid)
    }

    /// Measures the content `leaf` of the control `id` at `size` under
    /// `constraint`.
    fn measured(
        &mut self,
        id: WidgetId,
        leaf: &Leaf,
        size: FontSize,
        constraint: Constraint,
    ) -> Result<Laid, LayoutError> {
        let previous = self
            .last
            .and_then(|last| last.laid(id))
            .and_then(|laid| laid.measured.as_ref());
        let mut cx = MeasureContext::new(
            constraint.max.width(),
            constraint.wrap_width(),
            self.tokens,
            &mut *self.fonts,
            previous,
        );
        #[cfg(feature = "call-probes")]
        cx.set_skip_leaf_reuse(self.skip_leaf_reuse);
        let measured = leaf.measure(size, &mut cx);
        #[cfg(feature = "call-probes")]
        {
            self.leaf_parts = self.leaf_parts.saturating_add(cx.counted_parts());
        }
        // Every constraint is within `MAX_LAYOUT_INPUT`, so it cuts a larger
        // side and marks the overflow.
        let mut laid = Laid::leaf(measured.size, constraint, true)?;
        laid.baseline = Some(measured.baseline);
        laid.measured = Some(measured.laid);
        Ok(laid)
    }

    /// Lays out the `children` of the row or column `index` under the
    /// constraint that `lane` passes them within `constraint`, and returns
    /// their boxes.
    fn lay_lane(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        lane: &Lane,
    ) -> Result<Vec<usize>, LayoutError> {
        let axis = lane.axis;
        let padding = self.space(lane.padding);
        let room = less(cross(constraint.max, axis), add(padding, padding)?);
        let inner = Constraint::new(Size::ZERO, size(axis, MAX_LAYOUT_INPUT, room)?);
        let mut laid = Vec::with_capacity(children.len());
        for &child in children {
            laid.push(self.lay(child, Some(index), inner)?);
        }
        Ok(laid)
    }

    /// Places the children `laid` of a row or a column under `constraint`
    /// and gives its result.
    fn lane(
        &mut self,
        laid: &[usize],
        constraint: Constraint,
        lane: &Lane,
    ) -> Result<Laid, LayoutError> {
        let axis = lane.axis;
        let padding = self.space(lane.padding);
        let spacing = self.space(lane.spacing);
        let both = add(padding, padding)?;
        // A child that is not laid out has no place and no spacing beside it.
        let mut shown = Vec::with_capacity(laid.len());
        for &child in laid {
            if !self.child(child)?.skipped {
                shown.push(child);
            }
        }
        let laid = shown.as_slice();
        // Along the main axis: the children one after the other.
        let mut along = Vec::with_capacity(laid.len());
        let mut end = padding;
        for (number, &child) in laid.iter().enumerate() {
            if number > 0 {
                end = add(end, spacing)?;
            }
            along.push(end);
            end = add(end, main(self.child(child)?.size, axis))?;
        }
        let natural_main = add(end, padding)?;
        // Across: the children aligned, or their baselines at one height.
        let mut across = Vec::with_capacity(laid.len());
        let natural_cross = if lane.align == RowAlign::Baseline {
            let mut above = Fx::ZERO;
            let mut below = Fx::ZERO;
            for &child in laid {
                let child = self.child(child)?;
                let height = cross(child.size, axis);
                let baseline = child.baseline.unwrap_or(height);
                above = above.max(baseline);
                below = below.max(sub(height, baseline)?);
            }
            for &child in laid {
                let child = self.child(child)?;
                let baseline = child.baseline.unwrap_or(cross(child.size, axis));
                across.push(add(padding, sub(above, baseline)?)?);
            }
            add(add(above, below)?, both)?
        } else {
            let content = laid.iter().try_fold(Fx::ZERO, |content, &child| {
                Ok::<Fx, LayoutError>(content.max(cross(self.child(child)?.size, axis)))
            })?;
            let natural = add(content, both)?;
            let taken = cross(constraint.clamp(size(axis, natural_main, natural)?)?, axis);
            // The children align in the box less its padding.
            let extent = less(taken, both);
            for &child in laid {
                let free = sub(extent, cross(self.child(child)?.size, axis))?;
                let offset = match lane.align {
                    RowAlign::Start | RowAlign::Baseline => Fx::ZERO,
                    RowAlign::Center => free.checked_mul(HALF).ok_or(LayoutError::Overflow)?,
                    RowAlign::End => free,
                };
                across.push(add(padding, offset)?);
            }
            natural
        };
        let mut baseline = None;
        for ((&child, &main_at), &cross_at) in laid.iter().zip(&along).zip(&across) {
            let position = point(axis, main_at, cross_at);
            self.place(child, position)?;
            if baseline.is_none()
                && let Some(child_baseline) = self.child(child)?.baseline
            {
                baseline = Some(add(child_baseline, position.y)?);
            }
        }
        let natural = size(axis, natural_main, natural_cross)?;
        Ok(Laid {
            size: constraint.clamp(natural)?,
            baseline,
            scroll: Point::default(),
            overflow: constraint.overflow(natural),
            draws: false,
            text: None,
            measured: None,
        })
    }

    /// Computes the column track widths and horizontal origins of `grid`
    /// under `constraint`, validating column count and weights.
    fn grid_tracks(
        &self,
        grid: Grid,
        constraint: Constraint,
    ) -> Result<(usize, [Fx; MAX_GRID_COLUMNS], [Fx; MAX_GRID_COLUMNS], Fx), LayoutError> {
        let cols = usize::from(grid.columns);
        if cols == 0 || cols > MAX_GRID_COLUMNS {
            return Err(LayoutError::InputOutOfRange);
        }
        let mut weight_sum: i64 = 0;
        for &w in &grid.weights[..cols] {
            if w == 0 {
                return Err(LayoutError::InputOutOfRange);
            }
            weight_sum += i64::from(w);
        }
        let padding = self.space(grid.padding);
        let both = add(padding, padding)?;
        let col_gap = self.space(grid.col_gap);
        let total_gaps = i64::from(col_gap.units())
            .checked_mul((cols - 1) as i64)
            .ok_or(LayoutError::Overflow)?;
        let total_gaps =
            Fx::from_units(i32::try_from(total_gaps).map_err(|_| LayoutError::Overflow)?);
        let fixed_w = add(both, total_gaps)?;
        let avail = i64::from(less(constraint.max.width(), fixed_w).units());
        let mut widths = [Fx::ZERO; MAX_GRID_COLUMNS];
        let mut distributed: i64 = 0;
        for (c, width) in widths.iter_mut().enumerate().take(cols) {
            let share = (avail * i64::from(grid.weights[c])) / weight_sum;
            *width = Fx::from_units(i32::try_from(share).map_err(|_| LayoutError::Overflow)?);
            distributed += share;
        }
        let mut rem = avail - distributed;
        for width in &mut widths[..cols] {
            if rem <= 0 {
                break;
            }
            *width = add(*width, Fx::from_units(1))?;
            rem -= 1;
        }
        let mut origins = [Fx::ZERO; MAX_GRID_COLUMNS];
        let mut x = padding;
        for (c, (origin, &width)) in origins.iter_mut().zip(widths.iter()).enumerate().take(cols) {
            *origin = x;
            x = add(x, width)?;
            if c + 1 < cols {
                x = add(x, col_gap)?;
            }
        }
        let natural_width = add(x, padding)?;
        Ok((cols, widths, origins, natural_width))
    }

    /// Lays out the `children` of the grid `index` under `constraint`.
    fn lay_grid(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        grid: Grid,
    ) -> Result<Vec<usize>, LayoutError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::grid");
        let (cols, widths, _, _) = self.grid_tracks(grid, constraint)?;
        let mut laid = Vec::with_capacity(children.len());
        for (k, &child) in children.iter().enumerate() {
            let track = widths[k % cols];
            let inner = Constraint::new(
                Size::ZERO,
                Size::new(track, MAX_LAYOUT_INPUT).ok_or(LayoutError::Overflow)?,
            );
            laid.push(self.lay(child, Some(index), inner)?);
        }
        Ok(laid)
    }

    /// Places the children `laid` of `grid` under `constraint` and gives
    /// its result.
    fn grid(
        &mut self,
        laid: &[usize],
        constraint: Constraint,
        grid: Grid,
    ) -> Result<Laid, LayoutError> {
        let (cols, _, origins, track_natural_width) = self.grid_tracks(grid, constraint)?;
        let padding = self.space(grid.padding);
        let both = add(padding, padding)?;
        if laid.is_empty() {
            let natural = Size::new(both, both).ok_or(LayoutError::Overflow)?;
            return Ok(Laid {
                size: constraint.clamp(natural)?,
                baseline: None,
                scroll: Point::default(),
                overflow: constraint.overflow(natural),
                draws: grid.painted,
                text: None,
                measured: None,
            });
        }
        let row_gap = self.space(grid.row_gap);
        let mut y = padding;
        let mut baseline = None;
        for (row_index, row_children) in laid.chunks(cols).enumerate() {
            if row_index > 0 {
                y = add(y, row_gap)?;
            }
            let mut row_height = Fx::ZERO;
            for &child in row_children {
                row_height = row_height.max(self.child(child)?.size.height());
            }
            for (c, &child) in row_children.iter().enumerate() {
                let child_height = self.child(child)?.size.height();
                let free = sub(row_height, child_height)?;
                let dy = match grid.align {
                    Align::Start => Fx::ZERO,
                    Align::Center => free.checked_mul(HALF).ok_or(LayoutError::Overflow)?,
                    Align::End => free,
                };
                let position = Point::new(origins[c], add(y, dy)?);
                self.place(child, position)?;
                if baseline.is_none()
                    && let Some(child_baseline) = self.child(child)?.baseline
                {
                    baseline = Some(add(child_baseline, position.y)?);
                }
            }
            y = add(y, row_height)?;
        }
        let natural_height = add(y, padding)?;
        let natural =
            Size::new(track_natural_width, natural_height).ok_or(LayoutError::Overflow)?;
        Ok(Laid {
            size: constraint.clamp(natural)?,
            baseline,
            scroll: Point::default(),
            overflow: constraint.overflow(natural),
            draws: grid.painted,
            text: None,
            measured: None,
        })
    }

    /// Lays out the `children` of a flex container `index` under
    /// `constraint`, preserving preorder in `self.boxes` while laying out
    /// fixed (`weight == 0`) children before flexible (`weight > 0`) ones.
    #[allow(
        clippy::too_many_arguments,
        reason = "internal helper passing unpacked Shape::Flex fields"
    )]
    fn lay_flex(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        axis: Axis,
        weights: &[u16],
        limits: &[(usize, HeightSpec)],
        whole: &[usize],
        spacing: Option<Space>,
        padding: Option<Space>,
    ) -> Result<Vec<usize>, LayoutError> {
        let padding = self.space(padding);
        let both = add(padding, padding)?;
        let spacing = self.space(spacing);
        let cross_room = less(cross(constraint.max, axis), both);
        let fixed_inner = Constraint::new(Size::ZERO, size(axis, MAX_LAYOUT_INPUT, cross_room)?);
        let child_weight = |i: usize| weights.get(i).copied().unwrap_or(0);
        let has_flex = (0..children.len()).any(|i| child_weight(i) > 0);
        if !has_flex {
            let mut laid = Vec::with_capacity(children.len());
            for &child in children {
                laid.push(self.lay(child, Some(index), fixed_inner)?);
            }
            return Ok(laid);
        }
        let is_limited = |i: usize| limits.iter().any(|&(child, _)| child == i);
        let saved = std::mem::take(&mut self.boxes);
        let mut subtrees: Vec<Vec<TreeBox>> = vec![Vec::new(); children.len()];
        let mut fixed_used: i64 = 0;
        let mut weight_sum: i64 = 0;
        // Pass 1: lay out fixed children (weight == 0), those with a limit when
        // the lengths of the others are known.
        for (i, &child) in children.iter().enumerate() {
            let w = child_weight(i);
            if w > 0 {
                weight_sum += i64::from(w);
            } else if !is_limited(i) {
                subtrees[i] = self.lay_apart(child, fixed_inner)?;
                fixed_used += main_length(&subtrees[i], axis)?;
            }
        }
        let gaps = if children.len() > 1 {
            i64::from(spacing.units())
                .checked_mul((children.len() - 1) as i64)
                .ok_or(LayoutError::Overflow)?
        } else {
            0
        };
        let occupied = i64::from(both.units())
            .checked_add(gaps)
            .and_then(|v| v.checked_add(fixed_used))
            .ok_or(LayoutError::Overflow)?;
        // The room for the children that get their lengths after this. It is below
        // zero when the others are too long together, so that the spacing beside a
        // child that is not shown fills that first.
        let mut remaining = i64::from(main(constraint.max, axis).units()) - occupied;
        for &(i, rest) in limits {
            let Some(&child) = children.get(i) else {
                continue;
            };
            if child_weight(i) > 0 || !subtrees[i].is_empty() {
                continue;
            }
            let rest = i64::from(self.resolve_height(rest)?.units());
            if whole.contains(&i) {
                let subtree = self.lay_apart(child, fixed_inner)?;
                let natural = main_length(&subtree, axis)?;
                if natural <= remaining - rest {
                    subtrees[i] = subtree;
                    remaining -= natural;
                } else {
                    self.skip(child, index)?;
                    subtrees[i] = std::mem::take(&mut self.boxes);
                    remaining += i64::from(spacing.units());
                }
                continue;
            }
            let room = remaining.max(0);
            let most = (room - rest).max(room / 2);
            let most = Fx::from_units(i32::try_from(most).map_err(|_| LayoutError::Overflow)?);
            let inner = Constraint::new(Size::ZERO, size(axis, most, cross_room)?);
            subtrees[i] = self.lay_apart(child, inner)?;
            remaining -= main_length(&subtrees[i], axis)?;
        }
        let remaining = remaining.max(0);
        let mut shares: Vec<i64> = vec![0; children.len()];
        let mut distributed: i64 = 0;
        for (i, share) in shares.iter_mut().enumerate() {
            let w = child_weight(i);
            if w > 0 {
                let base = (remaining * i64::from(w)) / weight_sum;
                *share = base;
                distributed += base;
            }
        }
        let mut rem = remaining - distributed;
        for (i, share) in shares.iter_mut().enumerate() {
            if rem <= 0 {
                break;
            }
            if child_weight(i) > 0 {
                *share += 1;
                rem -= 1;
            }
        }
        // Pass 2: lay out flexible children (weight > 0) with tight main share.
        for (i, &child) in children.iter().enumerate() {
            if child_weight(i) > 0 {
                let share =
                    Fx::from_units(i32::try_from(shares[i]).map_err(|_| LayoutError::Overflow)?);
                let flex_inner =
                    Constraint::new(size(axis, share, Fx::ZERO)?, size(axis, share, cross_room)?);
                subtrees[i] = self.lay_apart(child, flex_inner)?;
            }
        }
        // Splice all child subtrees back in exact preorder.
        self.boxes = saved;
        let mut laid = Vec::with_capacity(children.len());
        for subtree in subtrees {
            laid.push(self.splice(index, subtree)?);
        }
        Ok(laid)
    }

    /// Adds the boxes `subtree` of a child of the box `parent` that was laid out
    /// [apart](Self::lay_apart), and returns the index of the child's box.
    fn splice(&mut self, parent: usize, subtree: Vec<TreeBox>) -> Result<usize, LayoutError> {
        let base = self.boxes.len();
        for (local_i, mut tb) in subtree.into_iter().enumerate() {
            tb.parent = if local_i == 0 {
                Some(parent)
            } else {
                match tb.parent {
                    Some(parent) => Some(base.checked_add(parent).ok_or(LayoutError::Order)?),
                    None => return Err(LayoutError::Order),
                }
            };
            self.boxes.push(tb);
        }
        Ok(base)
    }

    /// The boxes of `child` laid out under `constraint`, apart from those of
    /// the layout, with places in them alone.
    fn lay_apart(
        &mut self,
        child: WidgetId,
        constraint: Constraint,
    ) -> Result<Vec<TreeBox>, LayoutError> {
        self.boxes.clear();
        self.lay(child, None, constraint)?;
        Ok(std::mem::take(&mut self.boxes))
    }

    /// Lays out the scroll list `index` with its `children` in view, whose
    /// place its `mark` asks for, and skips the others.
    ///
    /// The children are settled around the one that the list asks for and, when
    /// the child to reveal is not in view then, around that one. Each child is
    /// laid out at most once. One that was laid out on the way and is not in view
    /// at the end is skipped like the others, so that the result depends on the
    /// input alone.
    fn lay_list(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        spacing: Option<Space>,
        mark: &Mark,
    ) -> Result<Laid, LayoutError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::scroll_list");
        self.work.laid += 1;
        let id = self.child(index)?.widget;
        let request = mark.request.list;
        check_request(request.anchor.offset)?;
        let (width, height) = (constraint.max.width(), constraint.max.height());
        let mut items = Items {
            children,
            constraint: Constraint::new(
                Size::ZERO,
                Size::new(width, MAX_LAYOUT_INPUT).ok_or(LayoutError::Overflow)?,
            ),
            gap: whole_up(self.space(spacing)),
            height: i64::from(height.units()),
            room: whole_down(height),
            laid: vec![None; children.len()],
            tops: vec![0; children.len()],
            first: 0,
            last: 0,
        };
        if children.is_empty() || width == Fx::ZERO || items.room == 0 {
            for &child in children {
                self.skip(child, index)?;
            }
            // Without room the list keeps the place that it asks for until it shows
            // a child. Without a child there is none, and the next one is shown from
            // its start.
            let anchor = if children.is_empty() {
                ListAnchor::default()
            } else {
                request.anchor
            };
            let place = ListPlace {
                anchor,
                viewport: height,
                at_start: anchor == ListAnchor::default(),
                at_end: children.is_empty(),
                revealed: None,
            };
            self.keep_list(id, request, place);
            let natural = if children.is_empty() {
                Fx::ZERO
            } else {
                height
            };
            let natural = Size::new(width, natural).ok_or(LayoutError::Overflow)?;
            return Laid::leaf(natural, constraint, false);
        }
        let tree = self.tree;
        let key = |at: usize| Some(tree.node(*children.get(at)?)?.key);
        let with_key = |wanted: Key| (0..children.len()).find(|&at| key(at) == Some(wanted));
        let saved = std::mem::take(&mut self.boxes);
        let mut at = request
            .anchor
            .key
            .and_then(with_key)
            .unwrap_or(request.anchor.index.min(children.len() - 1));
        let revealed = request.reveal.and_then(with_key);
        // Where the top of the child to reveal can be: the child is in the list as
        // a whole, or the list is in the child.
        let mut range = (i64::MIN, i64::MAX);
        if let Some(child) = revealed {
            let spare = items.room - self.item(&mut items, child)?;
            range = (spare.min(0), spare.max(0));
        }
        let mut top = whole_down(request.anchor.offset);
        if revealed == Some(at) {
            // Otherwise others would be laid out that are not in view then.
            top = top.clamp(range.0, range.1);
        }
        self.settle(&mut items, at, top)?;
        if let Some(child) = revealed {
            let top = if child < items.first {
                i64::MIN
            } else if child > items.last {
                i64::MAX
            } else {
                items.tops[child]
            };
            let wanted = top.clamp(range.0, range.1);
            if wanted != top {
                at = child;
                self.settle(&mut items, at, wanted)?;
            }
        }
        // Without a child in view, in a list that is not higher than its spacing,
        // the one that the others are settled around stands for it.
        let mut in_view = (items.first..=items.last)
            .filter(|&child| items.end(child) > 0 && items.tops[child] < items.height);
        let first = in_view.next().unwrap_or(at);
        let last = in_view.next_back().unwrap_or(first);
        let place = ListPlace {
            anchor: ListAnchor {
                key: key(first),
                index: first,
                offset: length(items.tops[first])?,
            },
            viewport: height,
            at_start: first == 0 && items.tops[first] == 0,
            at_end: last + 1 == children.len() && items.end(last) <= items.room,
            revealed: match revealed {
                Some(child) => Some((
                    length(items.tops[child])?,
                    length(items.end(child) - items.tops[child])?,
                )),
                None => None,
            },
        };
        self.keep_list(id, request, place);
        let whole = place.at_start && place.at_end;
        let natural = match items.laid[last]
            .as_ref()
            .and_then(|(boxes, _)| boxes.first())
        {
            Some(child) if whole => add(length(items.tops[last])?, child.size.height())?,
            _ => height,
        };
        self.boxes = saved;
        for (at, &child) in children.iter().enumerate() {
            match items.laid[at].take() {
                Some((subtree, _)) if (first..=last).contains(&at) => {
                    let child = self.splice(index, subtree)?;
                    self.place(child, Point::new(Fx::ZERO, length(items.tops[at])?))?;
                }
                _ => self.skip(child, index)?,
            }
        }
        let natural = Size::new(width, natural).ok_or(LayoutError::Overflow)?;
        Laid::leaf(natural, constraint, false)
    }

    /// Keeps the place that the scroll list `id` got for what it `asked`.
    fn keep_list(&mut self, id: WidgetId, asked: ListRequest, place: ListPlace) {
        self.lists.insert(id, KeptList { asked, place });
    }

    /// Puts the top of the child `at` of a scroll list at `top`, and the others
    /// around it until the list is full. The children move together when that
    /// leaves room above the first one, or below the last one while more of them
    /// are above.
    fn settle(&mut self, items: &mut Items<'_>, at: usize, top: i64) -> Result<(), LayoutError> {
        self.item(items, at)?;
        items.tops[at] = top;
        (items.first, items.last) = (at, at);
        self.fill_above(items)?;
        while items.last + 1 < items.children.len() {
            let next = items.end(items.last) + items.gap;
            if next >= items.height {
                return Ok(());
            }
            items.last += 1;
            self.item(items, items.last)?;
            items.tops[items.last] = next;
        }
        let room = items.room - items.end(items.last);
        if room > 0 {
            items.shift(room);
            self.fill_above(items)?;
        }
        Ok(())
    }

    /// Puts children of a scroll list above the first one while there is room,
    /// and moves all of them up when room is left above them.
    fn fill_above(&mut self, items: &mut Items<'_>) -> Result<(), LayoutError> {
        while items.first > 0 && items.tops[items.first] > items.gap {
            let end = items.tops[items.first] - items.gap;
            items.first -= 1;
            items.tops[items.first] = end - self.item(items, items.first)?;
        }
        if items.first == 0 && items.tops[0] > 0 {
            items.shift(-items.tops[0]);
        }
        Ok(())
    }

    /// Lays out the child `at` of a scroll list, unless it is laid out already,
    /// and gives the height that it takes, which is at least one pixel.
    fn item(&mut self, items: &mut Items<'_>, at: usize) -> Result<i64, LayoutError> {
        if let Some((_, height)) = &items.laid[at] {
            return Ok(*height);
        }
        let boxes = self.lay_apart(items.children[at], items.constraint)?;
        let child = boxes.first().ok_or(LayoutError::Order)?;
        let height = whole_up(child.size.height()).max(PIXEL);
        items.laid[at] = Some((boxes, height));
        Ok(height)
    }

    /// Gives the control `id`, a child of the box `parent`, and each of its
    /// descendants a box that is not laid out.
    fn skip(&mut self, id: WidgetId, parent: usize) -> Result<(), LayoutError> {
        let mut next = vec![(id, parent)];
        while let Some((id, parent)) = next.pop() {
            let node = self.tree.node(id).ok_or(LayoutError::Order)?;
            let index = self.boxes.len();
            self.boxes.push(TreeBox {
                widget: id,
                parent: Some(parent),
                kind: node.control.kind(),
                key: node.key,
                constraint: Constraint::default(),
                position: Point::default(),
                size: Size::ZERO,
                baseline: None,
                scroll: Point::default(),
                overflow: Overflow::default(),
                draws: false,
                text: None,
                skipped: true,
                measured: None,
            });
            next.extend(node.children.iter().rev().map(|&child| (child, index)));
        }
        Ok(())
    }

    /// Resolves `height` from the active token table.
    fn resolve_height(&self, height: HeightSpec) -> Result<Fx, LayoutError> {
        let target = match height {
            HeightSpec::Lines { size, count } => {
                let line = self
                    .tokens
                    .line_height(size)
                    .ok_or(LayoutError::InputOutOfRange)?;
                let total = i64::from(line.units())
                    .checked_mul(i64::from(count))
                    .ok_or(LayoutError::Overflow)?;
                if total > i64::from(MAX_LAYOUT_INPUT.units()) {
                    return Err(LayoutError::InputOutOfRange);
                }
                Fx::from_units(i32::try_from(total).map_err(|_| LayoutError::Overflow)?)
            }
            HeightSpec::Token(token) => self.tokens.size(token),
        };
        if target < Fx::ZERO || target > MAX_LAYOUT_INPUT {
            return Err(LayoutError::InputOutOfRange);
        }
        Ok(target)
    }

    /// Lays out the first child of a [`FixedHeight`] container under its
    /// token-derived target height and passes any extra children zero size.
    fn lay_fixed_height(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        fixed: FixedHeight,
    ) -> Result<Vec<usize>, LayoutError> {
        let target = self.resolve_height(fixed.height)?;
        let inner = Constraint::new(
            Size::new(Fx::ZERO, target).ok_or(LayoutError::Overflow)?,
            Size::new(constraint.max.width(), target).ok_or(LayoutError::Overflow)?,
        );
        match children.split_first() {
            Some((&first, rest)) => {
                let content = self.lay(first, Some(index), inner)?;
                self.unplaced(index, rest)?;
                Ok(vec![content])
            }
            None => Ok(Vec::new()),
        }
    }

    /// Computes the result of a [`FixedHeight`] box once its first child is
    /// laid out.
    fn fixed_height(
        &mut self,
        placed: &[usize],
        constraint: Constraint,
        fixed: FixedHeight,
    ) -> Result<Laid, LayoutError> {
        let target = self.resolve_height(fixed.height)?;
        let (width, baseline) = match placed.first() {
            Some(&child) => {
                let laid = self.child(child)?;
                (laid.size.width(), laid.baseline)
            }
            None => (Fx::ZERO, None),
        };
        let natural = Size::new(width, target).ok_or(LayoutError::Overflow)?;
        Ok(Laid {
            size: constraint.clamp(natural)?,
            baseline,
            scroll: Point::default(),
            overflow: constraint.overflow(natural),
            draws: false,
            text: None,
            measured: None,
        })
    }

    /// Computes a one-dimensional painted [`Band`] under `constraint`.
    ///
    /// When the main axis is bounded, the band fills the available span; when
    /// the main axis is unbounded (for example inside a scrolling container or
    /// an unconstrained lane), it falls back to the token body line height so
    /// it stays finite and never expands to [`MAX_LAYOUT_INPUT`].
    fn band(&self, constraint: Constraint, band: Band) -> Result<Laid, LayoutError> {
        const UNBOUNDED_THRESHOLD: i32 = MAX_LAYOUT_INPUT.units() / 2;
        let thickness = self.tokens.size(band.thickness);
        let max_along = main(constraint.max, band.axis);
        let along = if max_along.units() >= UNBOUNDED_THRESHOLD {
            self.tokens
                .line_height(FontSize::Body)
                .ok_or(LayoutError::Overflow)?
        } else {
            max_along
        };
        let natural = size(band.axis, along, thickness)?;
        Laid::leaf(natural, constraint, true)
    }

    /// Lays out the children of a [`Frame`] vertically inside its padded width.
    fn lay_frame(
        &mut self,
        index: usize,
        children: &[WidgetId],
        constraint: Constraint,
        padding: Option<Space>,
    ) -> Result<Vec<usize>, LayoutError> {
        let padding = self.space(padding);
        let inner_w = less(constraint.max.width(), add(padding, padding)?);
        let inner = Constraint::new(
            Size::ZERO,
            Size::new(inner_w, MAX_LAYOUT_INPUT).ok_or(LayoutError::Overflow)?,
        );
        let mut laid = Vec::with_capacity(children.len());
        for &child in children {
            laid.push(self.lay(child, Some(index), inner)?);
        }
        Ok(laid)
    }

    /// Lays out a [`Frame`]'s optional title header and places its children.
    fn frame(
        &mut self,
        placed: &[usize],
        constraint: Constraint,
        title: Option<&OwnedText>,
        padding: Option<Space>,
        spacing: Option<Space>,
        fill_width: bool,
    ) -> Result<Laid, LayoutError> {
        let padding = self.space(padding);
        let both = add(padding, padding)?;
        let spacing = self.space(spacing);
        let inner_w = less(constraint.max.width(), both);
        let mut y = padding;
        let mut max_w = Fx::ZERO;
        let mut baseline = None;
        let mut laid_text = None;
        if let Some(title) = title {
            let text = title.as_text();
            let font = match text.font {
                Font::Sans => SANS,
                Font::Mono => MONO,
            };
            let style = TextStyle::new(font, self.tokens.font_size(text.size))
                .map_err(|_| LayoutError::InputOutOfRange)?;
            self.work.texts += 1;
            let max_width = if text.single_line {
                None
            } else {
                Some(inner_w)
            };
            let paragraph = TextShaper::shape_paragraph(self.fonts, text.text, style, max_width)
                .map_err(|_| LayoutError::Overflow)?;
            let selection_x = match text.selection_bytes {
                Some((anchor, focus)) => {
                    let ax = TextShaper::caret_x(self.fonts, text.text, style, anchor)
                        .map_err(|_| LayoutError::Overflow)?;
                    let fx = if focus == anchor {
                        ax
                    } else {
                        TextShaper::caret_x(self.fonts, text.text, style, focus)
                            .map_err(|_| LayoutError::Overflow)?
                    };
                    Some((ax, fx))
                }
                None => None,
            };
            let text_w = if let Some((ax, fx)) = selection_x {
                let caret_end = add(ax.max(fx), self.tokens.size(SizeToken::FocusRingWidth))?;
                paragraph.width().max(caret_end)
            } else {
                paragraph.width()
            };
            let text_h = if text.single_line {
                let min_h = self
                    .tokens
                    .line_height(text.size)
                    .unwrap_or_else(|| self.tokens.font_size(text.size));
                paragraph.height().max(min_h)
            } else {
                paragraph.height()
            };
            let text_size = Size::new(text_w, text_h).ok_or(LayoutError::Overflow)?;
            check_size(text_size)?;
            max_w = max_w.max(text_w);
            if let Some(first) = paragraph.lines().first() {
                baseline = Some(add(first.baseline(), y)?);
            }
            y = add(y, text_h)?;
            laid_text = Some(LaidText {
                paragraph,
                color: text.color,
                selection_x,
                overhang: Fx::ZERO,
            });
            if !placed.is_empty() {
                y = add(y, spacing)?;
            }
        }
        for (i, &child) in placed.iter().enumerate() {
            if i > 0 {
                y = add(y, spacing)?;
            }
            let (cw, ch, child_base) = {
                let child_box = self.child(child)?;
                (
                    child_box.size.width(),
                    child_box.size.height(),
                    child_box.baseline,
                )
            };
            self.place(child, Point::new(padding, y))?;
            max_w = max_w.max(cw);
            if baseline.is_none()
                && let Some(cb) = child_base
            {
                baseline = Some(add(cb, y)?);
            }
            y = add(y, ch)?;
        }
        const UNBOUNDED_THRESHOLD: i32 = MAX_LAYOUT_INPUT.units() / 2;
        let natural_w = add(max_w, both)?;
        let natural_h = add(y, padding)?;
        let bounded_w = constraint.max.width().units() < UNBOUNDED_THRESHOLD;
        let overflow_w =
            if fill_width && bounded_w && title.is_some_and(|t| t.single_line) && placed.is_empty()
            {
                // Single-line filled frames clip and horizontally scroll text
                // inside their padded viewport rather than overflowing `x`.
                constraint.max.width().min(natural_w)
            } else {
                natural_w
            };
        let filled_w = if fill_width && bounded_w {
            natural_w.max(constraint.max.width())
        } else {
            natural_w
        };
        let natural = Size::new(filled_w, natural_h).ok_or(LayoutError::Overflow)?;
        let overflow_size = Size::new(overflow_w, natural_h).ok_or(LayoutError::Overflow)?;
        Ok(Laid {
            size: constraint.clamp(natural)?,
            baseline,
            scroll: Point::default(),
            overflow: constraint.overflow(overflow_size),
            draws: true,
            text: laid_text,
            measured: None,
        })
    }
}

/// Checks that a scroll request is within `-MAX_LAYOUT_INPUT` to
/// [`MAX_LAYOUT_INPUT`].
fn check_request(request: Fx) -> Result<(), LayoutError> {
    if request < MIN_REQUEST || request > MAX_LAYOUT_INPUT {
        return Err(LayoutError::InputOutOfRange);
    }
    Ok(())
}

/// The offset of a scroll container along `axis` with `request`, `content`
/// and the size `viewport`: the request brought into 0 to the content's
/// length less the viewport's, or 0 when the content is shorter.
fn offset(axis: Axis, request: Fx, content: Size, viewport: Size) -> Point {
    let range = less(main(content, axis), main(viewport, axis));
    point(axis, request.max(Fx::ZERO).min(range), Fx::ZERO)
}

/// Checks that each spacing and size token of `tokens` is from zero to
/// [`MAX_LAYOUT_INPUT`] and each font size one that `kosmo-text` lays out.
///
/// The reduced sizes need no check. A reduced size is at least 8 pixels and
/// otherwise at most 72% of its font size, and a font size that passes is
/// at most 256 pixels, so its reduced sizes lie between 8 and 185 pixels,
/// which `kosmo-text` lays out. The colours are not checked, since no
/// layout reads their values.
fn check_tokens(tokens: &Tokens) -> Result<(), LayoutError> {
    let spaces = [Space::Xs, Space::S, Space::M, Space::L];
    let font_sizes = [FontSize::Small, FontSize::Body, FontSize::Large];
    let size_tokens = [
        SizeToken::BorderWidth,
        SizeToken::FocusRingWidth,
        SizeToken::SeparatorThickness,
        SizeToken::ProgressHeight,
        SizeToken::CornerRadius,
    ];
    let spaces_fit = spaces.iter().all(|&space| {
        let value = tokens.space(space);
        Fx::ZERO <= value && value <= MAX_LAYOUT_INPUT
    });
    let fonts_fit = font_sizes.iter().all(|&font_size| {
        let value = tokens.font_size(font_size);
        kosmo_text::MIN_SIZE <= value && value <= kosmo_text::MAX_SIZE
    });
    let sizes_fit = size_tokens.iter().all(|&token| {
        let value = tokens.size(token);
        Fx::ZERO <= value && value <= MAX_LAYOUT_INPUT
    });
    if spaces_fit && fonts_fit && sizes_fit {
        Ok(())
    } else {
        Err(LayoutError::InputOutOfRange)
    }
}

/// Checks that the smallest size of `constraint` does not exceed its
/// largest and that the largest is within [`MAX_LAYOUT_INPUT`].
fn check_constraint(constraint: Constraint) -> Result<(), LayoutError> {
    let Constraint { min, max, .. } = constraint;
    check_size(max)?;
    if min.width() > max.width() || min.height() > max.height() {
        return Err(LayoutError::InputOutOfRange);
    }
    Ok(())
}

/// Checks that both sides of `size` are within [`MAX_LAYOUT_INPUT`].
fn check_size(size: Size) -> Result<(), LayoutError> {
    if size.width() > MAX_LAYOUT_INPUT || size.height() > MAX_LAYOUT_INPUT {
        return Err(LayoutError::InputOutOfRange);
    }
    Ok(())
}

/// `a + b`, or [`LayoutError::Overflow`].
fn add(a: Fx, b: Fx) -> Result<Fx, LayoutError> {
    a.checked_add(b).ok_or(LayoutError::Overflow)
}

/// `a - b`, or [`LayoutError::Overflow`].
fn sub(a: Fx, b: Fx) -> Result<Fx, LayoutError> {
    a.checked_sub(b).ok_or(LayoutError::Overflow)
}

/// `a - b` for lengths `a` and `b`, or zero when `b` is larger.
fn less(a: Fx, b: Fx) -> Fx {
    a.checked_sub(b).map_or(Fx::ZERO, |rest| rest.max(Fx::ZERO))
}

/// The length along `axis` of the first of `boxes`, in 1/64 pixel.
fn main_length(boxes: &[TreeBox], axis: Axis) -> Result<i64, LayoutError> {
    let first = boxes.first().ok_or(LayoutError::Order)?;
    Ok(main(first.size, axis).units().into())
}

/// The length of `size` along `axis`.
fn main(size: Size, axis: Axis) -> Fx {
    match axis {
        Axis::X => size.width(),
        Axis::Y => size.height(),
    }
}

/// The length of `size` across `axis`.
fn cross(size: Size, axis: Axis) -> Fx {
    match axis {
        Axis::X => size.height(),
        Axis::Y => size.width(),
    }
}

/// The size `along` long on `axis` and `across` long across it.
fn size(axis: Axis, along: Fx, across: Fx) -> Result<Size, LayoutError> {
    match axis {
        Axis::X => Size::new(along, across),
        Axis::Y => Size::new(across, along),
    }
    .ok_or(LayoutError::Overflow)
}

/// The point `along` on `axis` and `across` across it.
fn point(axis: Axis, along: Fx, across: Fx) -> Point {
    match axis {
        Axis::X => Point::new(along, across),
        Axis::Y => Point::new(across, along),
    }
}

/// The coordinate of `point` along `axis`.
fn main_of(point: Point, axis: Axis) -> Fx {
    match axis {
        Axis::X => point.x,
        Axis::Y => point.y,
    }
}

#[cfg(test)]
mod tests;
