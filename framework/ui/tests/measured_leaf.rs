//! Measured leaves through the public interface: the size and the overflow
//! that the constraint gives a leaf, the clip of what it draws outside its
//! box, how often its content is measured over rounds, the boxes that
//! drawing reads, and its place in a row that is aligned by baseline.
//!
//! The contents of the leaves are a tally, whose marks fill the lines of
//! the width that there is and which counts how often it is measured, and a
//! plate, whose size, baseline and filled rectangle are the numbers of its
//! value; one test has a caption, which lays its text out itself.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_platform::PixelSize;
use kosmo_render::{
    Command, DisplayList, ImageStore, ListBuilder, NoGlyphs, Rasterizer, RenderTarget,
    VelloRasterizer,
};
use kosmo_text::{FontSet, SANS, TextStyle};
use kosmo_types::{BufferDesc, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_ui::{
    App, ColorToken, Column, Constraint, Control, DrawContext, Font, FontSize, Input, Key, Kind,
    LayoutInput, LayoutTree, Leaf, MAX_LAYOUT_INPUT, Measure, MeasureContext, Measured, Message,
    Node, Out, Output, Overflow, Row, RowAlign, Runtime, Space, TOKENS, Text, TreeBox, View,
    ViewPass, layout,
};
use support::SURFACE;
use support::layout::{Checked, NoJobs, failed, font_set};

/// Overflow along both axes.
const BOTH: Overflow = Overflow { x: true, y: true };

/// Overflow along `x` alone.
const ACROSS: Overflow = Overflow { x: true, y: false };

/// `pixels` as an `Fx`.
const fn px(pixels: i32) -> Fx {
    Fx::from_units(pixels * 64)
}

/// `length` and `pixels` more.
fn plus(length: Fx, pixels: i32) -> Fx {
    Fx::from_units(length.units() + pixels * 64)
}

/// The size of `width` × `height`.
#[allow(
    clippy::expect_used,
    reason = "the lengths of the tests are not negative"
)]
fn extent(width: Fx, height: Fx) -> Size {
    Size::new(width, height).expect("a length of the tests is not negative")
}

/// The rectangle of `width` × `height` pixels at (`x`, `y`) pixels.
fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new(Point::new(px(x), px(y)), extent(px(width), px(height)))
}

/// What a tally and the control that holds it count.
#[derive(Debug, Default)]
struct Calls {
    /// The calls of `measure`.
    measure: AtomicUsize,
    /// The calls of the drawing entry.
    draw: AtomicUsize,
    /// The calls of `measure` that the latest call of the drawing entry
    /// found, before it read the boxes.
    before_draw: AtomicUsize,
}

impl Calls {
    /// How often the content was measured.
    fn measured(&self) -> usize {
        self.measure.load(Ordering::Relaxed)
    }

    /// How often the control was drawn.
    fn drawn(&self) -> usize {
        self.draw.load(Ordering::Relaxed)
    }

    /// How often the content was measured before the control was last drawn.
    fn measured_before_drawing(&self) -> usize {
        self.before_draw.load(Ordering::Relaxed)
    }
}

/// A tally: marks of these widths in pixels, from left to right, each as
/// high as the font size. A mark that does not fit into the rest of its
/// line starts the next one; a mark wider than the line stays whole. The
/// boxes are the marks, and the baseline is the bottom of the first line.
/// The counts are not part of its value.
#[derive(Clone, Debug)]
struct Tally {
    marks: Vec<i32>,
    calls: Arc<Calls>,
}

impl PartialEq for Tally {
    fn eq(&self, other: &Tally) -> bool {
        self.marks == other.marks
    }
}

impl Eq for Tally {}

impl Measure for Tally {
    type Boxes = Vec<Rect>;

    fn measure(&self, font: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Vec<Rect>> {
        self.calls.measure.fetch_add(1, Ordering::Relaxed);
        let line = cx.font_size(font);
        let most = cx.max_width().units();
        let (mut x, mut y, mut width) = (0_i32, 0_i32, 0_i32);
        let mut boxes = Vec::with_capacity(self.marks.len());
        for &mark in &self.marks {
            let mark = px(mark);
            if x > 0 && x + mark.units() > most {
                x = 0;
                y += line.units();
            }
            let at = Point::new(Fx::from_units(x), Fx::from_units(y));
            boxes.push(Rect::new(at, extent(mark, line)));
            x += mark.units();
            width = width.max(x);
        }
        Measured {
            size: extent(Fx::from_units(width), Fx::from_units(y + line.units())),
            baseline: line,
            boxes,
        }
    }
}

/// A plate of this size with this baseline, which fills one rectangle in
/// the coordinates of its box, inside it or not. Its boxes are that
/// rectangle, in the same type as those of a [`Tally`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct Plate {
    size: Size,
    baseline: Fx,
    fill: Rect,
}

impl Measure for Plate {
    type Boxes = Vec<Rect>;

    fn measure(&self, _: FontSize, _: &mut MeasureContext<'_>) -> Measured<Vec<Rect>> {
        Measured {
            size: self.size,
            baseline: self.baseline,
            boxes: vec![self.fill],
        }
    }
}

/// A text in Fira Sans that its content lays out itself, with the font set
/// of the context and as wide as the box can be. Its boxes are the
/// baselines of its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Caption(&'static str);

impl Measure for Caption {
    type Boxes = Vec<Fx>;

    #[allow(
        clippy::expect_used,
        reason = "the size is a token, the width is within the limits, and the text is short"
    )]
    fn measure(&self, font: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Vec<Fx>> {
        let width = cx.max_width();
        let style = TextStyle::new(SANS, cx.font_size(font)).expect("a token is a font size");
        let paragraph = cx
            .fonts()
            .layout(self.0, style, Some(width))
            .expect("the caption fits into the numbers");
        let baselines: Vec<Fx> = paragraph
            .lines()
            .iter()
            .map(|line| line.baseline())
            .collect();
        Measured {
            size: extent(paragraph.width(), paragraph.height()),
            baseline: baselines.first().copied().unwrap_or(Fx::ZERO),
            boxes: baselines,
        }
    }
}

/// A control of the board.
#[derive(Clone, Debug)]
enum Piece {
    Column(Column),
    Row(Row),
    /// This text in Fira Sans at size `Body`, which draws no glyphs.
    Word(&'static str),
    /// A measured leaf at size `Body`, with the counts of a tally.
    Leaf(Leaf, Arc<Calls>),
}

impl Control<Board> for Piece {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Piece::Column(_) => "column",
            Piece::Row(_) => "row",
            Piece::Word(_) => "word",
            Piece::Leaf(..) => "leaf",
        })
    }

    fn layout(&self, _: &()) -> Node<'_> {
        match self {
            Piece::Column(column) => Node::Column(*column),
            Piece::Row(row) => Node::Row(*row),
            Piece::Word(text) => Node::Text(Text::new(text, Font::Sans, FontSize::Body)),
            Piece::Leaf(leaf, _) => Node::Measured {
                leaf,
                size: FontSize::Body,
            },
        }
    }

    /// Every control asks for the boxes of both contents, and fills those
    /// of a tally in the colour of text and those of a plate in the accent.
    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        if let Piece::Leaf(_, calls) = self {
            calls.draw.fetch_add(1, Ordering::Relaxed);
            calls.before_draw.store(calls.measured(), Ordering::Relaxed);
        }
        if let Some(marks) = cx.measured::<Tally>() {
            for &mark in marks {
                cx.fill_rect(mark, ColorToken::Text);
            }
        }
        if let Some(fills) = cx.measured::<Plate>() {
            for &fill in fills {
                cx.fill_rect(fill, ColorToken::Accent);
            }
        }
    }
}

/// The application, whose view is the one that the test gives.
struct Board {
    view: View<Piece>,
}

impl App for Board {
    type Message = ();
    type Control = Piece;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Piece> {
        self.view.clone()
    }
}

fn node(key: u64, piece: Piece) -> View<Piece> {
    View::new(Key::new(key), piece)
}

/// A column without padding, the root of the tests.
fn column() -> View<Piece> {
    node(0, Piece::Column(Column::new()))
}

/// A row that aligns its children by their baselines.
fn row(key: u64) -> View<Piece> {
    node(key, Piece::Row(Row::new().align(RowAlign::Baseline)))
}

fn word(key: u64) -> View<Piece> {
    node(key, Piece::Word("Ag"))
}

/// A leaf of a new allocation that holds the tally of `marks`, counted in
/// `calls`.
fn tally(key: u64, marks: &[i32], calls: &Arc<Calls>) -> View<Piece> {
    let content = Tally {
        marks: marks.to_vec(),
        calls: Arc::clone(calls),
    };
    node(key, Piece::Leaf(Leaf::new(content), Arc::clone(calls)))
}

fn plate(key: u64, content: Plate) -> View<Piece> {
    node(key, Piece::Leaf(Leaf::new(content), Arc::default()))
}

/// A column of a row with a word and a plate, the tally of `marks`, and a
/// word below it. The box of the tally is the fifth in preorder.
fn board(marks: &[i32], calls: &Arc<Calls>) -> View<Piece> {
    let beside = Plate {
        size: extent(px(20), px(30)),
        baseline: px(25),
        fill: rect(0, 0, 20, 30),
    };
    column()
        .child(row(0).child(word(0)).child(plate(1, beside)))
        .child(tally(1, marks, calls))
        .child(word(2))
}

/// The index of the tally's box in the layout of [`board`].
const TALLY: usize = 4;

/// A runtime with the application and the font set, driven round by round
/// on the test surface.
struct Stage {
    runtime: Runtime<Board>,
    app: Board,
    fonts: FontSet,
}

impl Stage {
    /// A new runtime whose application shows `view`.
    fn of(view: View<Piece>) -> Checked<Stage> {
        Ok(Stage {
            runtime: Runtime::new(),
            app: Board { view },
            fonts: font_set()?,
        })
    }

    /// Runs a round that lays the surface out at `width` × `height` pixels
    /// and draws what changed.
    fn round(&mut self, width: u32, height: u32) -> Checked<Output> {
        let size = PixelSize::new(width, height).ok_or("no surface size")?;
        let input = LayoutInput::new(&mut self.fonts, 0, TOKENS).surface(SURFACE, size);
        finished(&mut self.runtime, &mut self.app, input)
    }

    /// Runs a round as [`Stage::round`] does that draws the whole surface,
    /// changed or not.
    fn redraw(&mut self, width: u32, height: u32) -> Checked<Output> {
        let size = PixelSize::new(width, height).ok_or("no surface size")?;
        let mut input = LayoutInput::new(&mut self.fonts, 0, TOKENS).surface(SURFACE, size);
        let whole = canvas(width, height)?.whole();
        input.pending.insert(SURFACE, whole);
        finished(&mut self.runtime, &mut self.app, input)
    }

    /// The layout that the latest round kept for the surface.
    fn laid(&self) -> Checked<LayoutTree> {
        self.runtime
            .layout(SURFACE)
            .cloned()
            .ok_or_else(|| "the surface has no layout".to_string())
    }
}

/// Runs a round without events whose layout and drawing passes read
/// `input`. A layout or a drawing that fails is an error.
fn finished(
    runtime: &mut Runtime<Board>,
    app: &mut Board,
    input: LayoutInput<'_>,
) -> Checked<Output> {
    let output = runtime
        .round(app, Input::new(MonoTime::ZERO))
        .finish_with(app, input);
    if runtime.layout(SURFACE).is_none() || !output.paint_errors.is_empty() {
        return Err(format!("{:?}", output.record.lines()));
    }
    Ok(output)
}

/// The display list of the one frame of `output`.
fn drawn(output: &Output) -> Checked<&DisplayList> {
    match output.frames.as_slice() {
        [(_, list, _)] => Ok(list),
        frames => Err(format!("{} frames instead of one", frames.len())),
    }
}

/// The layout and the display list that a new runtime gives in its first
/// round for `view` on a surface of `width` × `height` pixels.
fn fresh(view: View<Piece>, width: u32, height: u32) -> Checked<(LayoutTree, DisplayList)> {
    let mut stage = Stage::of(view)?;
    let output = stage.round(width, height)?;
    Ok((stage.laid()?, drawn(&output)?.clone()))
}

/// The layout of `view` under `constraint`, from scratch: a round without a
/// layout pass builds the control tree, and the layout function lays it
/// out.
fn laid_out(view: View<Piece>, constraint: Constraint) -> Checked<LayoutTree> {
    let mut app = Board { view };
    let mut runtime = Runtime::new();
    let output = runtime
        .round(&mut app, Input::new(MonoTime::ZERO))
        .finish(&app);
    if output.view != ViewPass::Rebuilt {
        return Err(format!("the view was not applied: {:?}", output.view));
    }
    layout(runtime.tree(), constraint, &TOKENS, &mut font_set()?).map_err(failed)
}

/// The box of the leaf with the tally of `marks` in a column that is
/// `width` pixels wide.
fn tally_in(width: i32, marks: &[i32]) -> Checked<TreeBox> {
    let view = column().child(tally(0, marks, &Arc::default()));
    let laid = laid_out(view, Constraint::tight(extent(px(width), px(100))))?;
    laid.boxes()
        .get(1)
        .cloned()
        .ok_or_else(|| "no box of the leaf".to_string())
}

/// A canvas of `width` × `height` pixels, all of its bytes 0.
fn canvas(width: u32, height: u32) -> Checked<RenderTarget> {
    let desc =
        BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).map_err(failed)?;
    RenderTarget::new(desc).ok_or_else(|| "no canvas".to_string())
}

/// The pixels, row by row, of `commands` drawn over the background colour
/// on a canvas of `width` × `height` pixels.
fn pixels(commands: &[Command], width: u32, height: u32) -> Checked<Vec<[u8; 4]>> {
    let mut list = ListBuilder::new();
    let side = |pixels: u32| i32::try_from(pixels).map_err(failed);
    list.push(Command::FillRect {
        rect: rect(0, 0, side(width)?, side(height)?),
        color: TOKENS.background,
    })
    .map_err(failed)?;
    for command in commands {
        list.push(command.clone()).map_err(failed)?;
    }
    let list = list.finish().map_err(failed)?;
    let mut target = canvas(width, height)?;
    let whole = target.whole();
    VelloRasterizer::new()
        .render(&list, &whole, &NoGlyphs, &ImageStore::EMPTY, &mut target)
        .map_err(failed)?;
    Ok(target.bytes().as_chunks::<4>().0.to_vec())
}

/// A leaf in a column that is wider than the leaf's content takes the
/// natural size of the content and does not overflow.
#[test]
fn a_leaf_narrower_than_the_width_there_is_takes_its_natural_size() -> Checked {
    let leaf = tally_in(100, &[40])?;
    assert_eq!(leaf.constraint.max.width(), px(100));
    assert_eq!(leaf.size, extent(px(40), TOKENS.font_body));
    assert_eq!(leaf.overflow, Overflow::default());
    assert_eq!(leaf.baseline, Some(TOKENS.font_body));
    assert!(leaf.draws);
    Ok(())
}

/// Content exactly as wide as the column fits without overflow.
#[test]
fn a_leaf_as_wide_as_the_width_there_is_does_not_overflow() -> Checked {
    let leaf = tally_in(40, &[40])?;
    assert_eq!(leaf.constraint.max.width(), px(40));
    assert_eq!(leaf.size, extent(px(40), TOKENS.font_body));
    assert_eq!(leaf.overflow, Overflow::default());
    Ok(())
}

/// In a column one pixel narrower than the content, the box takes the width
/// of the column and marks the overflow along `x` alone.
#[test]
fn a_leaf_one_pixel_wider_than_the_width_there_is_overflows_in_x() -> Checked {
    let leaf = tally_in(39, &[40])?;
    assert_eq!(leaf.constraint.max.width(), px(39));
    assert_eq!(leaf.size, extent(px(39), TOKENS.font_body));
    assert_eq!(leaf.overflow, ACROSS);
    Ok(())
}

/// Content is measured at the width zero too: each mark is on a line of
/// its own, and the box has no width, the height of both lines and the
/// mark of the overflow along `x`.
#[test]
fn a_leaf_without_any_width_keeps_its_height_and_overflows_in_x() -> Checked {
    let leaf = tally_in(0, &[40, 10])?;
    assert_eq!(leaf.constraint.max.width(), Fx::ZERO);
    let two_lines = Fx::from_units(TOKENS.font_body.units() * 2);
    assert_eq!(leaf.size, extent(Fx::ZERO, two_lines));
    assert_eq!(leaf.overflow, ACROSS);
    assert_eq!(leaf.baseline, Some(TOKENS.font_body));
    Ok(())
}

/// Content whose sides and baseline are beyond `MAX_LAYOUT_INPUT` does
/// not fail the layout, as a fixed-size leaf of that size does: the box
/// takes the largest size of its constraint and marks the overflow of both
/// axes, also under the largest constraint that there is, and the baseline
/// is cut to `MAX_LAYOUT_INPUT`.
#[test]
fn a_leaf_beyond_the_largest_layout_input_is_cut_to_its_constraint() -> Checked {
    let beyond = Fx::from_units(MAX_LAYOUT_INPUT.units() + 1);
    let largest = extent(MAX_LAYOUT_INPUT, MAX_LAYOUT_INPUT);
    for side in [beyond, Fx::MAX] {
        let content = Plate {
            size: extent(side, side),
            baseline: side,
            fill: rect(0, 0, 10, 10),
        };
        let alone = laid_out(
            plate(0, content.clone()),
            Constraint::new(Size::ZERO, largest),
        )?;
        let leaf = &alone.boxes()[0];
        assert_eq!(leaf.size, largest);
        assert_eq!(leaf.overflow, BOTH);
        assert_eq!(leaf.baseline, Some(MAX_LAYOUT_INPUT));

        // A column 100 pixels wide sets no limit to the height.
        let below = laid_out(
            column().child(plate(0, content)),
            Constraint::tight(extent(px(100), px(100))),
        )?;
        let leaf = &below.boxes()[1];
        assert_eq!(leaf.size, extent(px(100), MAX_LAYOUT_INPUT));
        assert_eq!(leaf.overflow, BOTH);
    }
    Ok(())
}

/// A row aligns such a leaf with a word by their baselines, and the round
/// lays it out and draws it: the baseline of the leaf is cut to
/// `MAX_LAYOUT_INPUT` above or below its top, so no sum leaves the range of
/// an `Fx`.
#[test]
fn a_row_aligns_a_leaf_whose_baseline_is_beyond_the_largest_layout_input() -> Checked {
    let lowest = Fx::from_units(-MAX_LAYOUT_INPUT.units());
    for (given, kept) in [(Fx::MAX, MAX_LAYOUT_INPUT), (Fx::MIN, lowest)] {
        let content = Plate {
            size: extent(Fx::MAX, Fx::MAX),
            baseline: given,
            fill: rect(0, 0, 10, 10),
        };
        let mut stage = Stage::of(row(0).child(plate(0, content)).child(word(1)))?;
        stage.round(300, 100)?;
        let laid = stage.laid()?;
        let [_, leaf, text] = laid.boxes() else {
            panic!("not three boxes: {}", laid.text());
        };
        // The row sets no limit to the width.
        assert_eq!(leaf.size, extent(MAX_LAYOUT_INPUT, px(100)));
        assert_eq!(leaf.overflow, BOTH);
        assert_eq!(leaf.baseline, Some(kept));
        let text_baseline = text.baseline.unwrap();
        assert_eq!(
            leaf.position.y.checked_add(kept).unwrap(),
            text.position.y.checked_add(text_baseline).unwrap()
        );
    }
    Ok(())
}

/// A leaf of 20 × 10 pixels at (8, 8) fills a rectangle that covers the
/// whole surface. The display list holds the command in a group that clips
/// it to the leaf's box, so only the pixels of the box get the colour; the
/// column around the leaf is as large as the surface and clips none of
/// them. The same command without the group colours every pixel.
#[test]
fn what_a_leaf_draws_outside_its_box_is_clipped() -> Checked {
    let fill = rect(-8, -8, 64, 64);
    let content = Plate {
        size: extent(px(20), px(10)),
        baseline: px(10),
        fill,
    };
    // The padding `M` is 8 pixels.
    let padded = node(0, Piece::Column(Column::new().padding(Space::M)));
    let mut stage = Stage::of(padded.child(plate(0, content)))?;
    let output = stage.round(40, 30)?;
    let commands = drawn(&output)?.commands();
    let filled = Command::FillRect {
        rect: fill,
        color: TOKENS.accent,
    };
    assert_eq!(
        commands,
        [
            Command::PushClip {
                rect: rect(0, 0, 40, 30),
                offset: Point::default(),
            },
            Command::PushClip {
                rect: rect(8, 8, 20, 10),
                offset: Point::new(px(8), px(8)),
            },
            filled.clone(),
            Command::PopClip,
            Command::PopClip,
        ]
    );

    let clipped = pixels(commands, 40, 30)?;
    assert_eq!(clipped.len(), 40 * 30);
    for (at, pixel) in clipped.iter().enumerate() {
        let (x, y) = (at % 40, at / 40);
        let inside = (8..28).contains(&x) && (8..18).contains(&y);
        let color = if inside {
            TOKENS.accent
        } else {
            TOKENS.background
        };
        assert_eq!(*pixel, color.to_bytes(), "the pixel ({x}, {y})");
    }

    let unclipped = pixels(&[filled], 40, 30)?;
    let accent = TOKENS.accent.to_bytes();
    assert!(unclipped.iter().all(|pixel| *pixel == accent));
    Ok(())
}

/// Two runtimes with a font set each lay the same view out into equal
/// trees: every field of every box is equal, the content and the boxes of
/// the leaves too, which only the comparison of the trees sees, and so are
/// the texts of the trees.
#[test]
fn the_same_input_laid_out_twice_from_scratch_is_equal_field_by_field() -> Checked {
    let marks = [30, 40, 20];
    let (first, _) = fresh(board(&marks, &Arc::default()), 60, 100)?;
    let (second, _) = fresh(board(&marks, &Arc::default()), 60, 100)?;
    assert_eq!(first, second);
    assert_eq!(first.text(), second.text());
    assert_eq!(first.boxes().len(), 6);
    assert_eq!(second.boxes().len(), 6);
    for (a, b) in first.boxes().iter().zip(second.boxes()) {
        assert_eq!(a.widget, b.widget);
        assert_eq!(a.parent, b.parent);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.key, b.key);
        assert_eq!(a.constraint, b.constraint);
        assert_eq!(a.position, b.position);
        assert_eq!(a.size, b.size);
        assert_eq!(a.baseline, b.baseline);
        assert_eq!(a.scroll, b.scroll);
        assert_eq!(a.overflow, b.overflow);
        assert_eq!(a.draws, b.draws);
        assert_eq!(a.text, b.text);
    }
    Ok(())
}

/// Content lays text out with the font set of the context. Its size and
/// its baseline are those of a text leaf with the same text beside it, on
/// one line and broken into several, and the layout after a change of the
/// width is the one from scratch.
#[test]
fn a_leaf_lays_text_out_with_the_font_set_of_the_context() -> Checked {
    const TEXT: &str = "Ag Ag Ag Ag";
    let view = || {
        let caption = Piece::Leaf(Leaf::new(Caption(TEXT)), Arc::default());
        column()
            .child(node(0, caption))
            .child(node(1, Piece::Word(TEXT)))
    };
    let mut stage = Stage::of(view())?;
    let mut heights = Vec::new();
    for width in [300, 50] {
        stage.round(width, 200)?;
        let laid = stage.laid()?;
        let [_, caption, word] = laid.boxes() else {
            return Err(format!("{} boxes instead of three", laid.boxes().len()));
        };
        assert_eq!(caption.size, word.size);
        assert_eq!(caption.baseline, word.baseline);
        assert_eq!(caption.overflow, Overflow::default());
        heights.push(caption.size.height());
        let (tree, _) = fresh(view(), width, 200)?;
        assert_eq!(laid, tree);
        assert_eq!(laid.text(), tree.text());
    }
    // The text is broken at the smaller width alone.
    assert!(heights.first() < heights.last());
    Ok(())
}

/// A round after which only the content differs measures it once, and the
/// layout and the frame are those of a new runtime with that content; also
/// when the new content has the size and the baseline of the one before,
/// so that every place and size stays and only the boxes of the leaf
/// change.
#[test]
fn a_changed_content_is_measured_once_and_gives_the_layout_from_scratch() -> Checked {
    let calls = Arc::<Calls>::default();
    let mut stage = Stage::of(board(&[30, 40, 20], &calls))?;
    stage.round(100, 100)?;
    let first = stage.laid()?;
    assert_eq!(first.boxes()[TALLY].size, extent(px(90), px(16)));
    assert_eq!(calls.measured(), 1);

    // A fourth mark starts a second line of 16 pixels.
    let longer = [30, 40, 20, 30];
    stage.app.view = board(&longer, &calls);
    stage.runtime.mark_view_dirty();
    let output = stage.round(100, 100)?;
    assert_eq!(output.view, ViewPass::Rebuilt);
    assert_eq!(calls.measured(), 2);
    let second = stage.laid()?;
    assert_eq!(second.boxes()[TALLY].size, extent(px(90), px(32)));
    let (tree, list) = fresh(board(&longer, &Arc::default()), 100, 100)?;
    assert_eq!(second, tree);
    assert_eq!(second.text(), tree.text());
    assert_eq!(*drawn(&output)?, list);

    // The first two marks change places.
    let swapped = [40, 30, 20, 30];
    stage.app.view = board(&swapped, &calls);
    stage.runtime.mark_view_dirty();
    let output = stage.round(100, 100)?;
    assert_eq!(calls.measured(), 3);
    let third = stage.laid()?;
    assert_eq!(third.text(), second.text());
    assert_ne!(third, second);
    let (tree, list) = fresh(board(&swapped, &Arc::default()), 100, 100)?;
    assert_eq!(third, tree);
    assert_eq!(*drawn(&output)?, list);
    Ok(())
}

/// A round in which only the width of the surface differs measures the
/// content once, without a rebuild of the view, and the layout and the
/// frame are those of a new runtime at that width.
#[test]
fn a_changed_width_is_measured_once_and_gives_the_layout_from_scratch() -> Checked {
    let marks = [30, 40, 20];
    let calls = Arc::<Calls>::default();
    let mut stage = Stage::of(board(&marks, &calls))?;
    stage.round(100, 100)?;
    assert_eq!(stage.laid()?.boxes()[TALLY].size, extent(px(90), px(16)));
    assert_eq!(calls.measured(), 1);

    // 30 and 40 do not fit into 60 pixels, 40 and 20 do.
    let output = stage.round(60, 100)?;
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(calls.measured(), 2);
    let laid = stage.laid()?;
    assert_eq!(laid.boxes()[TALLY].size, extent(px(60), px(32)));
    let (tree, list) = fresh(board(&marks, &Arc::default()), 60, 100)?;
    assert_eq!(laid, tree);
    assert_eq!(laid.text(), tree.text());
    assert_eq!(*drawn(&output)?, list);
    Ok(())
}

/// A round in which nothing changed measures nothing and keeps the layout,
/// which is that of a new runtime. The value of the content is its
/// identity: a view with equal content in a new allocation measures
/// nothing either.
#[test]
fn an_unchanged_leaf_is_not_measured_again() -> Checked {
    let marks = [30, 40, 20];
    let calls = Arc::<Calls>::default();
    let mut stage = Stage::of(board(&marks, &calls))?;
    stage.round(60, 100)?;
    assert_eq!(calls.measured(), 1);
    let (tree, list) = fresh(board(&marks, &Arc::default()), 60, 100)?;

    let output = stage.round(60, 100)?;
    assert_eq!(output.view, ViewPass::Skipped);
    assert!(output.frames.is_empty());
    assert_eq!(calls.measured(), 1);
    let laid = stage.laid()?;
    assert_eq!(laid, tree);
    assert_eq!(laid.text(), tree.text());

    stage.app.view = board(&marks, &calls);
    stage.runtime.mark_view_dirty();
    let output = stage.round(60, 100)?;
    assert_eq!(output.view, ViewPass::Rebuilt);
    // The display list is the one before, so there is nothing to show.
    assert!(output.frames.is_empty());
    let output = stage.redraw(60, 100)?;
    assert_eq!(calls.measured(), 1);
    let laid = stage.laid()?;
    assert_eq!(laid, tree);
    assert_eq!(laid.text(), tree.text());
    assert_eq!(*drawn(&output)?, list);
    Ok(())
}

/// The drawing entry reads the boxes that `measure` gave in the layout pass
/// of the round, and drawing measures nothing: the count is the same before
/// the entry reads the boxes and after the round, and the display list
/// fills each mark where the tally put it.
#[test]
fn drawing_reads_the_boxes_that_the_layout_kept() -> Checked {
    let calls = Arc::<Calls>::default();
    let mut stage = Stage::of(column().child(tally(0, &[30, 40, 20], &calls)))?;
    let output = stage.round(80, 60)?;
    assert_eq!(calls.drawn(), 1);
    assert_eq!(calls.measured_before_drawing(), 1);
    assert_eq!(calls.measured(), 1);

    // 30 and 40 pixels fit into the line of 80, and 20 starts the next; a
    // line is as high as the font size `Body`, 16 pixels.
    let filled = |mark| Command::FillRect {
        rect: mark,
        color: TOKENS.text,
    };
    assert_eq!(
        drawn(&output)?.commands(),
        [
            Command::PushClip {
                rect: rect(0, 0, 80, 60),
                offset: Point::default(),
            },
            Command::PushClip {
                rect: rect(0, 0, 70, 32),
                offset: Point::default(),
            },
            filled(rect(0, 0, 30, 16)),
            filled(rect(30, 0, 40, 16)),
            filled(rect(0, 16, 20, 16)),
            Command::PopClip,
            Command::PopClip,
        ]
    );
    Ok(())
}

/// A round that draws a surface again on which nothing changed draws the
/// leaf from the boxes that are there: it gives the same commands and
/// measures nothing.
#[test]
fn drawing_an_unchanged_surface_again_measures_nothing() -> Checked {
    let calls = Arc::<Calls>::default();
    let mut stage = Stage::of(board(&[30, 40, 20], &calls))?;
    let first = stage.round(60, 100)?;
    assert_eq!((calls.measured(), calls.drawn()), (1, 1));
    let again = stage.redraw(60, 100)?;
    assert_eq!(again.view, ViewPass::Skipped);
    assert_eq!((calls.measured(), calls.drawn()), (1, 2));
    assert_eq!(drawn(&again)?, drawn(&first)?);
    Ok(())
}

/// Each control asks for the boxes of a tally and for those of a plate,
/// which are of one type. A leaf answers only for the type of its content,
/// so each is filled once, in the colour of its content, and a word, which
/// is no measured leaf, answers for neither and draws nothing.
#[test]
fn a_leaf_gives_its_boxes_only_for_the_type_of_its_content() -> Checked {
    let content = Plate {
        size: extent(px(20), px(10)),
        baseline: px(10),
        fill: rect(0, 0, 20, 10),
    };
    let view = column()
        .child(tally(0, &[30], &Arc::default()))
        .child(plate(1, content))
        .child(word(2));
    let (_, list) = fresh(view, 80, 60)?;
    assert_eq!(
        list.commands(),
        [
            Command::PushClip {
                rect: rect(0, 0, 80, 60),
                offset: Point::default(),
            },
            Command::PushClip {
                rect: rect(0, 0, 30, 16),
                offset: Point::default(),
            },
            Command::FillRect {
                rect: rect(0, 0, 30, 16),
                color: TOKENS.text,
            },
            Command::PopClip,
            Command::PushClip {
                rect: rect(0, 16, 20, 10),
                offset: Point::new(Fx::ZERO, px(16)),
            },
            Command::FillRect {
                rect: rect(0, 0, 20, 10),
                color: TOKENS.accent,
            },
            Command::PopClip,
            Command::PopClip,
        ]
    );
    Ok(())
}

/// The size and the baseline of the word where nothing is beside it.
fn word_alone() -> Checked<(Size, Fx)> {
    let laid = laid_out(
        column().child(word(0)),
        Constraint::tight(extent(px(300), px(200))),
    )?;
    let text = laid.boxes().get(1).ok_or("no box of the word")?;
    let baseline = text.baseline.ok_or("the word has no baseline")?;
    Ok((text.size, baseline))
}

/// A plate 20 pixels wide that reaches `above` pixels further above its
/// baseline than a text of `size` with `baseline` does above its own, and
/// `below` pixels further below it.
fn against((size, baseline): (Size, Fx), above: i32, below: i32) -> Plate {
    Plate {
        size: extent(px(20), plus(size.height(), above + below)),
        baseline: plus(baseline, above),
        fill: rect(0, 0, 20, 1),
    }
}

/// The boxes of a row in a column, of its word and of `leaf`, which is to
/// the right of the word.
fn beside_the_word(leaf: Plate) -> Checked<[TreeBox; 3]> {
    let laid = laid_out(
        column().child(row(0).child(word(0)).child(plate(1, leaf))),
        Constraint::tight(extent(px(300), px(200))),
    )?;
    match laid.boxes() {
        [_, row, word, leaf] => Ok([row.clone(), word.clone(), leaf.clone()]),
        boxes => Err(format!("{} boxes instead of four", boxes.len())),
    }
}

/// A leaf that reaches 20 pixels further above the baseline than the word
/// and 2 pixels less below it is at the top of the row, and the word moves
/// down by the 20 pixels. The row is as high as the leaf above the baseline
/// and the word below it.
#[test]
fn a_leaf_taller_than_the_text_moves_the_text_down_to_its_baseline() -> Checked {
    let alone = word_alone()?;
    let (text_size, text_baseline) = alone;
    let [row, text, leaf] = beside_the_word(against(alone, 20, -2))?;
    assert_eq!(leaf.position, Point::new(text_size.width(), Fx::ZERO));
    assert_eq!(leaf.size, extent(px(20), plus(text_size.height(), 18)));
    assert_eq!(leaf.baseline, Some(plus(text_baseline, 20)));
    assert_eq!(text.position, Point::new(Fx::ZERO, px(20)));
    assert_eq!(text.size, text_size);
    assert_eq!(text.baseline, Some(text_baseline));
    assert_eq!(row.position, Point::default());
    assert_eq!(
        row.size,
        extent(plus(text_size.width(), 20), plus(text_size.height(), 20))
    );
    assert_eq!(row.baseline, Some(plus(text_baseline, 20)));
    Ok(())
}

/// A leaf that reaches 6 pixels less above the baseline than the word and 2
/// pixels less below it moves down by the 6 pixels, and the row has the
/// height and the baseline of the word.
#[test]
fn a_leaf_shorter_than_the_text_moves_down_to_the_baseline_of_the_text() -> Checked {
    let alone = word_alone()?;
    let (text_size, text_baseline) = alone;
    let [row, text, leaf] = beside_the_word(against(alone, -6, -2))?;
    assert_eq!(leaf.position, Point::new(text_size.width(), px(6)));
    assert_eq!(leaf.size, extent(px(20), plus(text_size.height(), -8)));
    assert_eq!(leaf.baseline, Some(plus(text_baseline, -6)));
    assert_eq!(text.position, Point::default());
    assert_eq!(text.size, text_size);
    assert_eq!(text.baseline, Some(text_baseline));
    assert_eq!(row.position, Point::default());
    assert_eq!(
        row.size,
        extent(plus(text_size.width(), 20), text_size.height())
    );
    assert_eq!(row.baseline, Some(text_baseline));
    Ok(())
}

/// A leaf that reaches 6 pixels less above the baseline than the word and 5
/// pixels further below it is shorter than the word, but ends below it: the
/// row is 5 pixels higher than the word and keeps the word's baseline.
#[test]
fn a_leaf_with_the_deeper_descent_makes_the_row_higher_below_the_baseline() -> Checked {
    let alone = word_alone()?;
    let (text_size, text_baseline) = alone;
    let [row, text, leaf] = beside_the_word(against(alone, -6, 5))?;
    assert_eq!(leaf.position, Point::new(text_size.width(), px(6)));
    assert_eq!(leaf.size, extent(px(20), plus(text_size.height(), -1)));
    assert_eq!(leaf.baseline, Some(plus(text_baseline, -6)));
    assert_eq!(text.position, Point::default());
    assert_eq!(text.size, text_size);
    assert_eq!(text.baseline, Some(text_baseline));
    assert_eq!(row.position, Point::default());
    assert_eq!(
        row.size,
        extent(plus(text_size.width(), 20), plus(text_size.height(), 5))
    );
    assert_eq!(row.baseline, Some(text_baseline));
    Ok(())
}
