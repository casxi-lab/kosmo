use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kosmo_text::FontSet;
use kosmo_types::{Fx, Point, Size};

use super::*;
use crate::app::{App, Control, DrawContext, Message, Out};
use crate::hit::hit_test;
use crate::layout::{Kept, Work, relayout};
use crate::measure::{Leaf, Measure, MeasureContext, Measured};
use crate::random::SplitMix64;
use crate::testing::{TestApp, TestPort, node};
use crate::tokens::{ColorToken, FontSize, Space, TOKENS, Tokens};
use crate::tree::{Key, Kind, Tree, View};

mod cases;
mod containers;
mod list;
mod random;

use cases::*;

/// The bytes of the three fonts, from the asset directory of `kosmo-text`.
const SANS_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
const MONO_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
const MATH_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamath/FiraMath-Regular.otf");

/// A font set of the three fonts.
fn fonts() -> FontSet {
    FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap()
}

/// The content of a measured leaf of the tests: a note, given by the number
/// of letters of each word. A letter is half a font size wide, and a line a
/// font size and a quarter high.
#[derive(Debug, PartialEq, Eq)]
struct Note(Vec<u16>);

/// Other content with the same field and the same type of boxes: a tally,
/// whose words are columns of strokes. A column is a font size wide, and a
/// quarter of a font size high for each stroke.
#[derive(Debug, PartialEq, Eq)]
struct Tally(Vec<u16>);

/// The width and the height of a word at a font size, all in units.
type Cell = fn(i32, i32) -> (i32, i32);

fn note_cell(word: i32, em: i32) -> (i32, i32) {
    (word * em / 2, em * 5 / 4)
}

fn tally_cell(word: i32, em: i32) -> (i32, i32) {
    (em, word * em / 4)
}

impl Measure for Note {
    type Boxes = Lines;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Lines> {
        let before = cx.previous::<Note>();
        let before = before.map(|(note, lines)| (note.0.as_slice(), lines));
        Lines::of(
            &self.0,
            note_cell,
            cx.font_size(size),
            cx.max_width(),
            before,
        )
        .measured()
    }
}

impl Measure for Tally {
    type Boxes = Lines;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Lines> {
        let before = cx.previous::<Tally>();
        let before = before.map(|(tally, lines)| (tally.0.as_slice(), lines));
        Lines::of(
            &self.0,
            tally_cell,
            cx.font_size(size),
            cx.max_width(),
            before,
        )
        .measured()
    }
}

/// A line of the words of such content, from the end of the line before to
/// the word `end`, with its size in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    end: usize,
    width: i32,
    height: i32,
}

/// The boxes of a note or a tally: its lines, and the font size and the
/// width that they were measured from.
#[derive(Debug)]
struct Lines {
    em: Fx,
    room: Fx,
    lines: Vec<Line>,
    /// How many of the lines were taken over from the layout before, and
    /// `None` when the content was given none. It says how the lines came
    /// about and not what they are, so it is not compared.
    taken: Option<usize>,
}

impl PartialEq for Lines {
    fn eq(&self, other: &Lines) -> bool {
        self.em == other.em && self.room == other.room && self.lines == other.lines
    }
}

impl Eq for Lines {}

impl Lines {
    /// Breaks `words`, whose sizes `cell` gives, into lines of at most the
    /// width `room` at the font size `em`; a wider word has a line of its
    /// own. From `before`, the words and the lines of the layout before, it
    /// takes over the first lines that were measured from the same input.
    fn of(words: &[u16], cell: Cell, em: Fx, room: Fx, before: Option<(&[u16], &Lines)>) -> Lines {
        let mut lines: Vec<Line> = Vec::new();
        let mut taken = None;
        if let Some((old_words, old)) = before {
            if old.em == em && old.room == room {
                // A line ends where the next word does not fit, so it stays
                // as it was while the words up to that one do.
                let same = words
                    .iter()
                    .zip(old_words)
                    .take_while(|(word, old)| word == old)
                    .count();
                let all = same == words.len() && same == old_words.len();
                let kept = old.lines.iter().take_while(|line| all || line.end < same);
                lines.extend(kept);
            }
            taken = Some(lines.len());
        }
        let mut next = lines.last().map_or(0, |line| line.end);
        while next < words.len() {
            let mut line = Line {
                end: next,
                width: 0,
                height: 0,
            };
            for &word in &words[next..] {
                let (width, height) = cell(i32::from(word), em.units());
                if line.end > next && line.width + width > room.units() {
                    break;
                }
                line = Line {
                    end: line.end + 1,
                    width: line.width + width,
                    height: line.height.max(height),
                };
            }
            next = line.end;
            lines.push(line);
        }
        Lines {
            em,
            room,
            lines,
            taken,
        }
    }

    /// What content with these lines gives the layout: as wide as its
    /// widest line and as high as all of them, with its baseline three
    /// quarters down the first.
    fn measured(self) -> Measured<Lines> {
        let width = self.lines.iter().map(|line| line.width).max().unwrap_or(0);
        let height: i32 = self.lines.iter().map(|line| line.height).sum();
        let baseline = self.lines.first().map_or(0, |line| line.height / 4 * 3);
        Measured {
            size: Size::new(Fx::from_units(width), Fx::from_units(height)).unwrap(),
            baseline: Fx::from_units(baseline),
            boxes: self,
        }
    }
}

/// A measured leaf of a tree: words, as a note or as a tally, the font size
/// token that they are measured at, and the leaf that holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Slip {
    words: Vec<u16>,
    tally: bool,
    size: FontSize,
    leaf: Leaf,
}

impl Slip {
    /// The slip of `words` with a leaf of its own.
    fn new(words: Vec<u16>, tally: bool, size: FontSize) -> Slip {
        let leaf = if tally {
            Leaf::new(Tally(words.clone()))
        } else {
            Leaf::new(Note(words.clone()))
        };
        Slip {
            words,
            tally,
            size,
            leaf,
        }
    }

    /// The natural size of the leaf in the box `laid`. It is an error when
    /// the box has other lines or another baseline than the words give by
    /// themselves at the largest width of its constraint with `tokens`.
    fn natural(&self, laid: &TreeBox, tokens: &Tokens) -> Result<Size, String> {
        let cell: Cell = if self.tally { tally_cell } else { note_cell };
        let (em, room) = (tokens.font_size(self.size), laid.constraint.max.width());
        let expected = Lines::of(&self.words, cell, em, room, None).measured();
        if lines_of(laid) != Some((self.tally, &expected.boxes)) {
            return Err(format!("the wrong lines {:?}", lines_of(laid)));
        }
        if laid.baseline != Some(expected.baseline.min(MAX_LAYOUT_INPUT)) {
            return Err(format!("the wrong baseline {:?}", laid.baseline));
        }
        Ok(expected.size)
    }
}

/// The lines that the layout keeps of the measured leaf in the box `laid`,
/// after whether they are those of a tally; `None` for any other box.
fn lines_of(laid: &TreeBox) -> Option<(bool, &Lines)> {
    let measured = laid.measured.as_ref()?;
    let note = measured.get::<Note>().map(|(_, lines)| (false, lines));
    note.or_else(|| measured.get::<Tally>().map(|(_, lines)| (true, lines)))
}

/// A random slip of at most six words.
fn random_slip(rng: &mut SplitMix64) -> Slip {
    let count = rng.below(7);
    let words = (0..count).map(|_| random_word(rng)).collect();
    let size = [FontSize::Small, FontSize::Body, FontSize::Large][rng.below(3)];
    Slip::new(words, rng.below(2) == 0, size)
}

/// A random word of a slip: empty, short, or of any length, which may be
/// wider or higher than the largest layout input.
fn random_word(rng: &mut SplitMix64) -> u16 {
    let word = match rng.below(4) {
        0 => 0,
        1 | 2 => rng.below(12),
        _ => rng.below(1 << 16),
    };
    word as u16
}

/// `slip` with one thing changed at random: a word, or one more at the end;
/// the type of its content; its font size; or nothing but the allocation of
/// its content.
fn changed_slip(rng: &mut SplitMix64, slip: &Slip) -> Slip {
    let mut words = slip.words.clone();
    let (mut tally, mut size) = (slip.tally, slip.size);
    match rng.below(4) {
        0 => {
            let at = rng.below(words.len() + 1);
            let word = random_word(rng);
            if at < words.len() {
                words[at] = word;
            } else {
                words.push(word);
            }
        }
        1 => tally = !tally,
        2 => size = [FontSize::Small, FontSize::Body, FontSize::Large][rng.below(3)],
        _ => {}
    }
    Slip::new(words, tally, size)
}

/// How often something happened to a measured leaf over the changes of a
/// random suite.
#[derive(Debug, Default)]
struct Slips {
    /// A measured leaf was in the tree after a change.
    present: usize,
    /// It has other boxes than its control had before the change.
    changed: usize,
    /// Its control held content of the other type before the change.
    retyped: usize,
    /// It has lines that were taken over from a layout before.
    reused: usize,
}

impl Slips {
    /// Counts the measured leaves of the layout `after` a change against the
    /// layout `before` it.
    fn count(&mut self, before: &Kept, after: &Kept) {
        for laid in after.tree.boxes() {
            let Some((tally, lines)) = lines_of(laid) else {
                continue;
            };
            self.present += 1;
            self.reused += usize::from(lines.taken.is_some_and(|taken| taken > 0));
            if let Some((old_tally, old)) = before.laid(laid.widget).and_then(lines_of) {
                self.changed += usize::from(old != lines);
                self.retyped += usize::from(old_tally != tally);
            }
        }
    }

    /// Whether everything happened at least once.
    fn all_seen(&self) -> bool {
        self.present > 0 && self.changed > 0 && self.retyped > 0 && self.reused > 0
    }
}

/// A control of the layout tests: a node of each kind. A scroll
/// container's request is its presentation state, which `build` sets from
/// the value that the view gives. A scroll list asks for the place in its value.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Row(Row),
    Column(Column),
    Scroll(Axis, Fx),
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
    List(ScrollList),
    Text(String, Font, FontSize, ColorToken),
    Fixed(Size),
    Measured(Slip),
}

impl Control<Layouts> for Part {
    type State = Fx;

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Part::Row(_) => "row",
            Part::Column(_) => "column",
            Part::Scroll(..) => "scroll",
            Part::Grid(_) => "grid",
            Part::Flex { .. } => "flex",
            Part::FixedHeight(_) => "fixed-height",
            Part::List(_) => "list",
            Part::Text(..) => "text",
            Part::Fixed(_) => "fixed",
            Part::Measured(_) => "measured",
        })
    }

    fn layout(&self, request: &Fx) -> Node<'_> {
        match self {
            Part::Row(row) => Node::Row(*row),
            Part::Column(column) => Node::Column(*column),
            Part::Scroll(axis, _) => Node::Scroll(Scroll::new(*axis, *request)),
            Part::Grid(grid) => Node::Grid(*grid),
            Part::Flex {
                axis,
                weights,
                limits,
                whole,
                spacing,
                padding,
                align,
                painted,
            } => {
                let mut node = Flex::new(*axis)
                    .weights(weights)
                    .limits(limits)
                    .whole(whole)
                    .align(*align);
                if *painted {
                    node = node.painted();
                }
                if let Some(spacing) = spacing {
                    node = node.spacing(*spacing);
                }
                if let Some(padding) = padding {
                    node = node.padding(*padding);
                }
                Node::Flex(node)
            }
            Part::FixedHeight(fixed) => Node::FixedHeight(*fixed),
            Part::List(list) => Node::ScrollList(*list),
            Part::Text(text, font, size, color) => {
                Node::Text(Text::new(text, *font, *size).color(*color))
            }
            Part::Fixed(size) => Node::Fixed(*size),
            Part::Measured(slip) => Node::Measured {
                leaf: &slip.leaf,
                size: slip.size,
            },
        }
    }

    fn draw(&self, _: &mut DrawContext<'_, Fx>) {}
}

/// The application of the layout tests, whose trees the tests build
/// directly.
struct Layouts;

impl App for Layouts {
    type Message = ();
    type Control = Part;
    type Port = TestPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Part> {
        View::new(Key::new(0), Part::Fixed(Size::ZERO))
    }
}

/// A node of a tree to lay out, with its children.
#[derive(Clone, Debug)]
struct Spec {
    part: Part,
    children: Vec<Spec>,
}

/// The view of `spec` with `key`; its children have their indices as
/// keys.
fn view(spec: &Spec, key: u64) -> View<Part> {
    let mut view = View::new(Key::new(key), spec.part.clone());
    for (index, child) in spec.children.iter().enumerate() {
        view.push(self::view(child, index as u64));
    }
    view
}

/// The control tree of `spec`, with the request of each scroll container
/// in its presentation state.
fn build(spec: &Spec) -> Tree<Layouts> {
    let mut tree = Tree::new();
    tree.rebuild(&view(spec, 0)).unwrap();
    for id in tree.preorder() {
        let node = tree.node_mut(id).unwrap();
        if let Part::Scroll(_, request) = &node.control {
            node.state = *request;
        }
    }
    tree
}

/// Applies the view of `spec` to `tree`, which keeps the identities of the
/// controls that stay, and sets the request of each scroll container from
/// its value, as `build` does.
fn rebuild(tree: &mut Tree<Layouts>, spec: &Spec) {
    tree.rebuild(&view(spec, 0)).unwrap();
    for id in tree.preorder() {
        let node = tree.node_mut(id).unwrap();
        if let Part::Scroll(_, request) = &node.control {
            node.state = *request;
        }
    }
}

fn px(pixels: i32) -> Fx {
    Fx::from_pixels(pixels).unwrap()
}

fn size_px(width: i32, height: i32) -> Size {
    Size::new(px(width), px(height)).unwrap()
}

/// The constraint from `min_width` × `min_height` to `max_width` ×
/// `max_height` pixels.
fn constraint(min_width: i32, min_height: i32, max_width: i32, max_height: i32) -> Constraint {
    Constraint::new(
        size_px(min_width, min_height),
        size_px(max_width, max_height),
    )
}

fn row(row: Row, children: Vec<Spec>) -> Spec {
    Spec {
        part: Part::Row(row),
        children,
    }
}

fn column(column: Column, children: Vec<Spec>) -> Spec {
    Spec {
        part: Part::Column(column),
        children,
    }
}

fn scroll(axis: Axis, request: i32, content: Spec) -> Spec {
    Spec {
        part: Part::Scroll(axis, px(request)),
        children: vec![content],
    }
}

fn grid(grid: Grid, children: Vec<Spec>) -> Spec {
    Spec {
        part: Part::Grid(grid),
        children,
    }
}

fn flex(
    axis: Axis,
    weights: Vec<u16>,
    spacing: Option<Space>,
    padding: Option<Space>,
    align: Align,
    children: Vec<Spec>,
) -> Spec {
    Spec {
        part: Part::Flex {
            axis,
            weights,
            limits: Vec::new(),
            whole: Vec::new(),
            spacing,
            padding,
            align,
            painted: false,
        },
        children,
    }
}

fn fixed_height(fixed: FixedHeight, content: Spec) -> Spec {
    Spec {
        part: Part::FixedHeight(fixed),
        children: vec![content],
    }
}

fn text(text: &str, font: Font, size: FontSize) -> Spec {
    Spec {
        part: Part::Text(text.to_string(), font, size, ColorToken::Text),
        children: Vec::new(),
    }
}

/// A fixed-size leaf of `width` × `height` pixels.
fn fixed(width: i32, height: i32) -> Spec {
    Spec {
        part: Part::Fixed(size_px(width, height)),
        children: Vec::new(),
    }
}

/// The measured leaf `slip`.
fn measured(slip: Slip) -> Spec {
    Spec {
        part: Part::Measured(slip),
        children: Vec::new(),
    }
}

/// A measured leaf that holds a note of `words` at the body size: a letter
/// is 8 pixels wide and a line 20 pixels high.
fn note(words: &[u16]) -> Spec {
    measured(Slip::new(words.to_vec(), false, FontSize::Body))
}

/// A measured leaf that holds a tally of `words` at the body size: a column
/// is 16 pixels wide and 4 pixels high for each stroke.
fn tally(words: &[u16]) -> Spec {
    measured(Slip::new(words.to_vec(), true, FontSize::Body))
}

/// A tree and the constraint of its root.
struct Case {
    spec: Spec,
    constraint: Constraint,
}

fn lay_out(case: &Case, fonts: &mut FontSet) -> LayoutTree {
    layout(&build(&case.spec), case.constraint, &TOKENS, fonts).unwrap()
}

/// The position and size of a box, in units: `[x, y, width, height]`.
fn rect(laid: &TreeBox) -> [i32; 4] {
    [
        laid.position.x.units(),
        laid.position.y.units(),
        laid.size.width().units(),
        laid.size.height().units(),
    ]
}

/// `[x, y, width, height]` in pixels, as units.
fn px4(x: i32, y: i32, width: i32, height: i32) -> [i32; 4] {
    [x * 64, y * 64, width * 64, height * 64]
}

/// The rectangles of the boxes, in preorder.
fn rects(tree: &LayoutTree) -> Vec<[i32; 4]> {
    tree.boxes().iter().map(rect).collect()
}

/// The overflow of each box, in preorder, as `(x, y)`.
fn overflows(tree: &LayoutTree) -> Vec<(bool, bool)> {
    tree.boxes()
        .iter()
        .map(|laid| (laid.overflow.x, laid.overflow.y))
        .collect()
}

/// Where the baseline of box `index` lies in the coordinates of its
/// parent's content.
fn baseline_at(tree: &LayoutTree, index: usize) -> i32 {
    let laid = &tree.boxes()[index];
    laid.position.y.units() + laid.baseline.unwrap().units()
}

#[test]
fn a_row_puts_its_spacing_between_its_children() {
    let tree = lay_out(&row_spacing(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            px4(0, 0, 76, 20),
            px4(0, 0, 20, 10),
            px4(28, 0, 30, 20),
            px4(66, 0, 10, 5),
        ]
    );
    assert_eq!(overflows(&tree), [(false, false); 4]);
    assert!(tree.boxes().iter().all(|laid| laid.baseline.is_none()));
}

#[test]
fn rows_align_their_children_at_the_start_centre_or_end() {
    let tree = lay_out(&row_cross(), &mut fonts());
    let rects = rects(&tree);
    assert_eq!(rects[0], px4(0, 0, 40, 98));
    assert_eq!(
        [rects[1], rects[4], rects[7]],
        [px4(0, 0, 40, 30), px4(0, 34, 40, 30), px4(0, 68, 40, 30)]
    );
    assert_eq!(
        [rects[2], rects[5], rects[8]],
        [px4(0, 0, 20, 10), px4(0, 10, 20, 10), px4(0, 20, 20, 10)]
    );
    assert_eq!([rects[3], rects[6], rects[9]], [px4(20, 0, 20, 30); 3]);
    assert_eq!(overflows(&tree), [(false, false); 10]);
}

#[test]
fn a_centred_child_takes_half_its_free_room_rounded_up() {
    let odd = Spec {
        part: Part::Fixed(Size::new(px(20), Fx::from_units(10 * 64 + 1)).unwrap()),
        children: Vec::new(),
    };
    let case = Case {
        constraint: constraint(0, 0, 100, 100),
        spec: row(Row::new().align(RowAlign::Center), vec![odd, fixed(20, 10)]),
    };
    let tree = lay_out(&case, &mut fonts());
    // One unit of free room: half a unit, which rounds up to one.
    assert_eq!(tree.boxes()[2].position.y.units(), 1);
}

#[test]
fn a_row_keeps_its_padding_around_its_children() {
    let tree = lay_out(&row_padding(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [px4(0, 0, 56, 42), px4(16, 16, 10, 10), px4(30, 16, 10, 10)]
    );
    // The children may be as tall as the row's largest height less its
    // padding.
    assert_eq!(tree.boxes()[1].constraint.max.height(), px(100 - 32));
}

#[test]
fn a_row_wider_than_its_largest_width_takes_it_and_marks_overflow_in_x() {
    let tree = lay_out(&row_overflow(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [px4(0, 0, 200, 10), px4(0, 0, 120, 10), px4(128, 0, 120, 10)]
    );
    assert_eq!(
        overflows(&tree),
        [(true, false), (false, false), (false, false)]
    );
    // The second child keeps its size and reaches beyond the row.
    let second = &tree.boxes()[2];
    assert!(second.position.x.units() + second.size.width().units() > px(200).units());
}

#[test]
fn a_row_under_a_tight_constraint_takes_its_size() {
    let tree = lay_out(&row_tight(), &mut fonts());
    assert_eq!(rects(&tree), [px4(0, 0, 300, 40), px4(0, 0, 20, 10)]);
    assert_eq!(overflows(&tree), [(false, false); 2]);
}

#[test]
fn a_column_puts_its_spacing_between_its_children() {
    let tree = lay_out(&column_spacing(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            px4(0, 0, 40, 51),
            px4(0, 0, 40, 10),
            px4(0, 18, 20, 20),
            px4(0, 46, 30, 5),
        ]
    );
    assert_eq!(overflows(&tree), [(false, false); 4]);
}

#[test]
fn columns_align_their_children_at_the_start_centre_or_end() {
    let tree = lay_out(&column_cross(), &mut fonts());
    let rects = rects(&tree);
    assert_eq!(rects[0], px4(0, 0, 152, 20));
    assert_eq!(
        [rects[1], rects[4], rects[7]],
        [px4(0, 0, 40, 20), px4(56, 0, 40, 20), px4(112, 0, 40, 20)]
    );
    assert_eq!([rects[2], rects[5], rects[8]], [px4(0, 0, 40, 10); 3]);
    assert_eq!(
        [rects[3], rects[6], rects[9]],
        [px4(0, 10, 20, 10), px4(10, 10, 20, 10), px4(20, 10, 20, 10)]
    );
}

#[test]
fn children_align_in_a_box_larger_than_they_are() {
    // Under the tight constraint the column is 100 pixels wide, wider than
    // its child: the child aligns in the column less its padding of 4
    // pixels on each side.
    for (align, x) in [(Align::Start, 4), (Align::Center, 40), (Align::End, 76)] {
        let case = Case {
            constraint: constraint(100, 50, 100, 50),
            spec: column(
                Column::new().padding(Space::S).align(align),
                vec![fixed(20, 10)],
            ),
        };
        let tree = lay_out(&case, &mut fonts());
        assert_eq!(tree.boxes()[1].position.x, px(x));
    }
}

#[test]
fn text_in_a_column_breaks_at_the_columns_width() {
    let mut fonts = fonts();
    let source = "The result is 1/3 and the error is 0";
    let lines_of = |tree: &LayoutTree| -> Vec<String> {
        let laid = tree.boxes()[1].text.as_ref().unwrap();
        laid.paragraph
            .lines()
            .iter()
            .map(|line| source[line.text()].to_string())
            .collect()
    };
    let tree = lay_out(&column_wrap(), &mut fonts);
    assert_eq!(
        lines_of(&tree),
        ["The result is 1/3 ", "and the error is ", "0"]
    );
    // The column takes the size of the paragraph, at most 120 pixels wide.
    assert_eq!(rects(&tree), [[0, 0, 7391, 3686], [0, 0, 7391, 3686]]);
    assert_eq!(tree.boxes()[1].constraint.max.width(), px(120));
    assert_eq!(overflows(&tree), [(false, false); 2]);
    assert_eq!(tree.boxes()[0].baseline, tree.boxes()[1].baseline);
    assert_eq!(
        tree.boxes()[1].text.as_ref().unwrap().color,
        ColorToken::Text
    );
    // At 160 pixels the same text takes two lines.
    let wider = Case {
        constraint: constraint(0, 0, 160, 200),
        ..column_wrap()
    };
    let tree = lay_out(&wider, &mut fonts);
    assert_eq!(
        lines_of(&tree),
        ["The result is 1/3 and ", "the error is 0"]
    );
}

/// How far beyond each box what is in it is drawn, in pixels, for `spec` in a
/// surface of up to `width` by 100 pixels.
fn overhangs(spec: Spec, width: i32) -> Vec<i32> {
    let constraint = constraint(0, 0, width, 100);
    let tree = lay_out(&Case { spec, constraint }, &mut fonts());
    let overhangs = tree.overhangs().unwrap();
    let whole = |overhang: Fx| {
        assert_eq!(overhang.units() % Fx::UNITS_PER_PIXEL, 0, "{overhang:?}");
        overhang.units() / Fx::UNITS_PER_PIXEL
    };
    overhangs.into_iter().map(whole).collect()
}

#[test]
fn a_text_reaches_half_an_em_out_of_the_boxes_that_end_where_it_ends() {
    let body = |line: &str| text(line, Font::Sans, FontSize::Body);
    let in_row = |padding, children| {
        let row = match padding {
            Some(padding) => Row::new().padding(padding),
            None => Row::new(),
        };
        self::row(row, children)
    };
    // An em is 16 pixels. Every box around the text is as wide as it.
    assert_eq!(overhangs(body("f"), 300), [8]);
    let held = scroll(Axis::Y, 0, in_row(None, vec![body("f")]));
    assert_eq!(overhangs(held, 300), [8, 8, 8]);
    // What stands beside it takes that much from the box around both.
    let beside = |width| in_row(None, vec![body("f"), fixed(width, 10)]);
    assert_eq!(overhangs(beside(3), 300), [5, 8, 0]);
    assert_eq!(overhangs(beside(8), 300), [0, 8, 0]);
    // The box around two lines lets the end of each through, in either order.
    let shorter = || in_row(None, vec![fixed(3, 10), body("f")]);
    let longer = || in_row(None, vec![fixed(6, 10), body("f")]);
    let lines = |lines| overhangs(column(Column::new(), lines), 300);
    assert_eq!(lines(vec![shorter(), longer()])[0], 8);
    assert_eq!(lines(vec![longer(), shorter()])[0], 8);
    assert_eq!(
        overhangs(in_row(Some(Space::S), vec![body("f")]), 300),
        [4, 8]
    );
    assert_eq!(
        overhangs(in_row(Some(Space::M), vec![body("f")]), 300),
        [0, 8]
    );
}

#[test]
fn a_box_that_is_wider_than_its_text_reaches_out_by_less() {
    let laid = |least| {
        let spec = text("f", Font::Sans, FontSize::Body);
        let constraint = constraint(least, 0, 300, 100);
        let tree = lay_out(&Case { spec, constraint }, &mut fonts());
        (tree.boxes()[0].size.width(), tree.overhangs().unwrap()[0])
    };
    let (natural, half_em) = laid(0);
    assert_eq!(half_em, px(8));
    let end = natural.checked_add(half_em).unwrap();
    assert!(natural < px(10) && px(10) < end && end < px(20));
    assert_eq!(laid(10), (px(10), end.checked_sub(px(10)).unwrap()));
    assert_eq!(laid(20), (px(20), Fx::ZERO));
}

#[test]
fn a_box_that_ends_before_a_box_in_it_does_lets_no_text_out() {
    let body = |line: &str| text(line, Font::Sans, FontSize::Body);
    // The first letter ends in the row, half an em behind it does not, and what
    // stands beside it does not fit.
    let beside = |other| row(Row::new(), vec![body("f"), other]);
    assert_eq!(overhangs(beside(body("W")), 10), [0, 8, 8]);
    assert_eq!(overhangs(beside(fixed(20, 10)), 10), [0, 8, 0]);
    // The box around the row ends where the row does.
    let held = column(Column::new(), vec![beside(body("W"))]);
    assert_eq!(overhangs(held, 10), [0, 0, 8, 8]);
    // That row cuts what does not fit, so another line in the column is still whole.
    let lines = vec![beside(body("W")), body("f")];
    let lines = column(Column::new().align(Align::End), lines);
    assert_eq!(overhangs(lines, 10), [8, 0, 8, 8, 8]);
}

#[test]
fn a_text_that_does_not_fit_or_is_not_in_view_is_cut() {
    let word = || text("WWWWWWWW", Font::Sans, FontSize::Body);
    assert_eq!(overhangs(word(), 300), [8]);
    assert_eq!(overhangs(word(), 40), [0]);
    // The text has the width that it needs in a scroll view, which cuts it until
    // it is scrolled to its end.
    assert_eq!(overhangs(scroll(Axis::X, 0, word()), 40), [0, 8]);
    assert_eq!(overhangs(scroll(Axis::X, 10, word()), 40), [0, 8]);
    assert_eq!(overhangs(scroll(Axis::X, 1_000, word()), 40), [8, 8]);
}

#[test]
fn a_text_leaf_without_a_colour_takes_the_text_token() {
    assert_eq!(
        Text::new("a", Font::Sans, FontSize::Body).color,
        ColorToken::Text
    );
}

#[test]
fn a_column_taller_than_its_largest_height_takes_it_and_marks_overflow_in_y() {
    let tree = lay_out(&column_overflow(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [px4(0, 0, 10, 100), px4(0, 0, 10, 80), px4(0, 80, 10, 80)]
    );
    assert_eq!(
        overflows(&tree),
        [(false, true), (false, false), (false, false)]
    );
}

#[test]
fn a_vertical_scroll_container_starts_at_offset_zero() {
    let tree = lay_out(&scroll_y(), &mut fonts());
    let rects = rects(&tree);
    assert_eq!(rects[0], px4(0, 0, 100, 50));
    assert_eq!(rects[1], px4(0, 0, 100, 120));
    let rows: Vec<[i32; 4]> = (0..6).map(|row| px4(0, 20 * row, 100, 20)).collect();
    assert_eq!(rects[2..], rows[..]);
    assert_eq!(tree.boxes()[0].scroll, Point::default());
    // The offset may go up to the content's height less the viewport's.
    let range = tree.boxes()[1].size.height().units() - tree.boxes()[0].size.height().units();
    assert_eq!(range, px(70).units());
    assert_eq!(overflows(&tree), [(false, false); 8]);
}

#[test]
fn an_offset_within_its_range_changes_only_the_scroll_offset() {
    let mut fonts = fonts();
    let at_zero = lay_out(&scroll_y(), &mut fonts);
    let moved = lay_out(&scroll_y_offset(), &mut fonts);
    assert_eq!(moved.boxes()[0].scroll, Point::new(Fx::ZERO, px(30)));
    assert_eq!(moved.boxes()[1..], at_zero.boxes()[1..]);
    let mut back = moved.boxes()[0].clone();
    back.scroll = Point::default();
    assert_eq!(back, at_zero.boxes()[0]);
}

#[test]
fn a_horizontal_scroll_container_lets_its_row_grow_past_the_viewport() {
    let tree = lay_out(&scroll_x(), &mut fonts());
    let rects = rects(&tree);
    assert_eq!(rects[0], px4(0, 0, 120, 20));
    assert_eq!(rects[1], [0, 0, 206 * 64, 20 * 64]);
    assert_eq!(
        rects[2..],
        [
            px4(0, 0, 50, 20),
            px4(52, 0, 50, 20),
            px4(104, 0, 50, 20),
            px4(156, 0, 50, 20)
        ]
    );
    assert_eq!(tree.boxes()[0].scroll, Point::default());
    let range = tree.boxes()[1].size.width().units() - tree.boxes()[0].size.width().units();
    assert_eq!(range, px(86).units());
}

#[test]
fn content_wider_than_a_vertical_viewport_marks_overflow_in_x() {
    let tree = lay_out(&scroll_cross(), &mut fonts());
    assert_eq!(rects(&tree), [px4(0, 0, 100, 50), px4(0, 0, 100, 200)]);
    assert_eq!(overflows(&tree), [(false, false), (true, false)]);
    let range = tree.boxes()[1].size.height().units() - tree.boxes()[0].size.height().units();
    assert_eq!(range, px(150).units());
}

#[test]
fn text_of_two_sizes_shares_one_baseline() {
    let tree = lay_out(&baseline_sizes(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            [0, 0, 3054, 1843],
            [0, 0, 1679, 1843],
            [1935, 479, 1119, 1229]
        ]
    );
    assert_eq!(baseline_at(&tree, 1), baseline_at(&tree, 2));
    // The row's baseline is the larger height above a baseline.
    let larger = tree.boxes()[1].baseline.unwrap().units();
    assert_eq!(tree.boxes()[0].baseline.map(Fx::units), Some(larger));
    assert_eq!(larger, 1436);
}

#[test]
fn text_of_two_fonts_shares_one_baseline() {
    let tree = lay_out(&baseline_fonts(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            [0, 0, 4642, 1843],
            [0, 479, 2458, 1229],
            [2458, 0, 2184, 1843]
        ]
    );
    assert_eq!(baseline_at(&tree, 1), baseline_at(&tree, 2));
    assert_eq!(baseline_at(&tree, 1), 1436);
}

#[test]
fn a_box_without_a_baseline_puts_its_bottom_on_the_baseline() {
    let tree = lay_out(&baseline_box(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            [0, 0, 2655, 1229],
            [0, 0, 1119, 1229],
            [1375, 317, 1280, 640]
        ]
    );
    let fixed = &tree.boxes()[2];
    assert_eq!(fixed.baseline, None);
    assert_eq!(
        fixed.position.y.units() + fixed.size.height().units(),
        baseline_at(&tree, 1)
    );
    assert_eq!(tree.boxes()[0].baseline.map(Fx::units), Some(957));
}

#[test]
fn a_column_reports_the_baseline_of_its_first_child() {
    let tree = lay_out(&baseline_nested(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            [0, 0, 2961, 3065],
            [0, 479, 507, 2586],
            [0, 0, 443, 1229],
            [0, 1357, 507, 1229],
            [1019, 0, 1942, 1843]
        ]
    );
    // The column's baseline is that of "1", which shares the row's
    // baseline with "= 3".
    assert_eq!(tree.boxes()[1].baseline, tree.boxes()[2].baseline);
    assert_eq!(baseline_at(&tree, 1), baseline_at(&tree, 4));
    assert_eq!(baseline_at(&tree, 1), 1436);
}

#[test]
fn text_of_several_lines_aligns_its_first_baseline() {
    let tree = lay_out(&baseline_lines(), &mut fonts());
    assert_eq!(
        rects(&tree),
        [[0, 0, 1201, 2082], [0, 239, 456, 1843], [712, 0, 489, 1229]]
    );
    let lines = tree.boxes()[1].text.as_ref().unwrap().paragraph.lines();
    assert_eq!(lines.len(), 2);
    assert_eq!(tree.boxes()[1].baseline, Some(lines[0].baseline()));
    assert_eq!(baseline_at(&tree, 1), baseline_at(&tree, 2));
}

#[test]
fn every_case_laid_out_twice_writes_the_same_bytes() {
    let mut fonts = fonts();
    for (name, case) in CASES {
        let first = lay_out(&case(), &mut fonts);
        let second = lay_out(&case(), &mut fonts);
        assert_eq!(first.text().as_bytes(), second.text().as_bytes(), "{name}");
        assert_eq!(first, second, "{name}");
    }
}

#[test]
fn the_text_of_a_tree_has_a_line_for_each_box_in_preorder() {
    let mut fonts = fonts();
    assert_eq!(
        lay_out(&row_spacing(), &mut fonts).text(),
        "layout-tree 1\n\
         0 parent - kind \"row\" key 0 min 0 0 max 12800 6400 at 0 0 size 4864 1280 \
         baseline - scroll 0 0 overflow none draws no\n\
         1 parent 0 kind \"fixed\" key 0 min 0 0 max 16777216 6400 at 0 0 size 1280 640 \
         baseline - scroll 0 0 overflow none draws yes\n\
         2 parent 0 kind \"fixed\" key 1 min 0 0 max 16777216 6400 at 1792 0 size 1920 1280 \
         baseline - scroll 0 0 overflow none draws yes\n\
         3 parent 0 kind \"fixed\" key 2 min 0 0 max 16777216 6400 at 4224 0 size 640 320 \
         baseline - scroll 0 0 overflow none draws yes\n"
    );
    let text = lay_out(&scroll_y_offset(), &mut fonts).text();
    assert_eq!(
        text.lines().nth(1),
        Some(
            "0 parent - kind \"scroll\" key 0 min 6400 3200 max 6400 3200 at 0 0 \
             size 6400 3200 baseline - scroll 0 1920 overflow none draws no"
        )
    );
    let text = lay_out(&baseline_box(), &mut fonts).text();
    assert_eq!(
        text.lines().nth(2),
        Some(
            "1 parent 0 kind \"text\" key 0 min 0 0 max 16777216 6400 at 0 0 \
             size 1119 1229 baseline 957 scroll 0 0 overflow none draws yes"
        )
    );
    let text = lay_out(&column_overflow(), &mut fonts).text();
    assert!(
        text.lines()
            .nth(1)
            .unwrap()
            .ends_with(" overflow y draws no")
    );
    // A kind is written in its debug form, so every box stays on one line.
    let mut tree = Tree::<TestApp>::new();
    tree.rebuild(&node(7, "a \"kind\"\non two lines", 0))
        .unwrap();
    let laid = layout(&tree, constraint(0, 0, 10, 10), &TOKENS, &mut fonts).unwrap();
    assert_eq!(
        laid.text(),
        "layout-tree 1\n\
         0 parent - kind \"a \\\"kind\\\"\\non two lines\" key 7 min 0 0 max 640 640 at 0 0 \
         size 0 0 baseline - scroll 0 0 overflow none draws no\n"
    );
}

#[test]
fn a_control_without_a_layout_is_an_empty_leaf() {
    let mut tree = Tree::<TestApp>::new();
    let view = node(0, "root", 0)
        .child(node(0, "first", 1))
        .child(node(1, "second", 2).child(node(0, "third", 3)));
    tree.rebuild(&view).unwrap();
    let laid = layout(&tree, constraint(10, 20, 100, 100), &TOKENS, &mut fonts()).unwrap();
    let kinds: Vec<&str> = laid.boxes().iter().map(|laid| laid.kind.name()).collect();
    assert_eq!(kinds, ["root", "first", "second", "third"]);
    // The root takes the smallest size of its constraint; its children
    // have the tight constraint of size zero.
    assert_eq!(rects(&laid), [px4(0, 0, 10, 20), [0; 4], [0; 4], [0; 4]]);
    assert!(laid.boxes().iter().all(|laid| laid.baseline.is_none()
        && !laid.draws
        && laid.overflow == Overflow::default()
        && laid.scroll == Point::default()));
    let parents: Vec<Option<usize>> = laid.boxes().iter().map(|laid| laid.parent).collect();
    assert_eq!(parents, [None, Some(0), Some(0), Some(2)]);
}

#[test]
fn children_that_their_node_does_not_lay_out_take_no_room() {
    let spec = row(
        Row::new(),
        vec![
            Spec {
                part: Part::Fixed(size_px(10, 10)),
                children: vec![fixed(5, 5)],
            },
            Spec {
                part: Part::Scroll(Axis::Y, Fx::ZERO),
                children: vec![fixed(20, 30), fixed(40, 40)],
            },
        ],
    );
    let case = Case {
        constraint: constraint(0, 0, 100, 100),
        spec,
    };
    let tree = lay_out(&case, &mut fonts());
    assert_eq!(
        rects(&tree),
        [
            px4(0, 0, 30, 30),
            px4(0, 0, 10, 10),
            [0; 4],
            px4(10, 0, 20, 30),
            px4(0, 0, 20, 30),
            [0; 4]
        ]
    );
    let zero = Constraint::tight(Size::ZERO);
    assert_eq!(tree.boxes()[2].constraint, zero);
    assert_eq!(tree.boxes()[5].constraint, zero);
    assert_eq!(overflows(&tree)[2], (true, true));
    assert_eq!(overflows(&tree)[5], (true, true));
}

#[test]
fn a_scroll_request_is_brought_into_the_range_of_its_content() {
    let mut fonts = fonts();
    let limit = MAX_LAYOUT_INPUT.units();
    for (request, offset) in [
        (-limit, 0),
        (-30 * 64, 0),
        (0, 0),
        (30 * 64, 30 * 64),
        (70 * 64, 70 * 64),
        (70 * 64 + 1, 70 * 64),
        (limit, 70 * 64),
    ] {
        let mut case = scroll_y();
        case.spec.part = Part::Scroll(Axis::Y, Fx::from_units(request));
        let tree = lay_out(&case, &mut fonts);
        assert_eq!(
            tree.boxes()[0].scroll.y.units(),
            offset,
            "request {request}"
        );
    }
    // Content shorter than the viewport does not scroll.
    let short = Case {
        constraint: constraint(100, 50, 100, 50),
        spec: scroll(Axis::Y, 30, fixed(100, 20)),
    };
    assert_eq!(
        lay_out(&short, &mut fonts).boxes()[0].scroll,
        Point::default()
    );
}

#[test]
fn inputs_beyond_their_range_are_refused_distinctly() {
    let mut fonts = fonts();
    let limit = MAX_LAYOUT_INPUT;
    let past = Fx::from_units(limit.units() + 1);
    let size = |width, height| Size::new(width, height).unwrap();
    let leaf = |side: Size| Spec {
        part: Part::Fixed(side),
        children: Vec::new(),
    };
    let up_to = |max| Constraint::new(Size::ZERO, max);
    let mut lay = |spec: &Spec, constraint, tokens: &Tokens| {
        layout(&build(spec), constraint, tokens, &mut fonts)
    };
    // Inputs at their limits are laid out.
    let at_limit = leaf(size(limit, limit));
    assert!(lay(&at_limit, up_to(size(limit, limit)), &TOKENS).is_ok());
    for request in [limit, Fx::from_units(-limit.units())] {
        let spec = Spec {
            part: Part::Scroll(Axis::X, request),
            children: vec![fixed(10, 10)],
        };
        assert!(lay(&spec, up_to(size(limit, limit)), &TOKENS).is_ok());
    }
    let refused = Err(LayoutError::InputOutOfRange);
    // A constraint beyond the limit, or whose smallest size exceeds its
    // largest.
    let small = fixed(1, 1);
    for constraint in [
        up_to(size(past, Fx::ZERO)),
        up_to(size(Fx::ZERO, past)),
        Constraint::new(size_px(2, 0), size_px(1, 1)),
        Constraint::new(size_px(0, 2), size_px(1, 1)),
    ] {
        assert_eq!(lay(&small, constraint, &TOKENS), refused);
    }
    // A fixed-size leaf beyond the limit, at the root or deeper.
    for side in [size(past, Fx::ZERO), size(Fx::ZERO, past)] {
        assert_eq!(lay(&leaf(side), up_to(size_px(1, 1)), &TOKENS), refused);
        let deeper = column(Column::new(), vec![fixed(1, 1), leaf(side)]);
        assert_eq!(lay(&deeper, up_to(size_px(1, 1)), &TOKENS), refused);
    }
    // A scroll request beyond its range.
    for request in [past, Fx::from_units(-past.units())] {
        let spec = Spec {
            part: Part::Scroll(Axis::Y, request),
            children: vec![fixed(10, 10)],
        };
        assert_eq!(lay(&spec, up_to(size_px(5, 5)), &TOKENS), refused);
    }
    // A table of tokens with a negative spacing or a font size that the
    // text layout does not take.
    for tokens in [
        Tokens {
            space_s: Fx::from_units(-1),
            ..TOKENS
        },
        Tokens {
            space_l: past,
            ..TOKENS
        },
        Tokens {
            font_body: Fx::ZERO,
            ..TOKENS
        },
    ] {
        assert_eq!(lay(&small, up_to(size_px(1, 1)), &tokens), refused);
    }
}

#[test]
fn a_paragraph_wider_than_the_largest_input_is_refused() {
    // A row lays its text out at the largest width, and a word does not
    // break: 20,000 letters W at the large size are wider than 2^18
    // pixels.
    let word = "W".repeat(20_000);
    let spec = row(Row::new(), vec![text(&word, Font::Sans, FontSize::Large)]);
    let up_to = Constraint::new(Size::ZERO, size_px(100, 100));
    let laid = layout(&build(&spec), up_to, &TOKENS, &mut fonts());
    assert_eq!(laid, Err(LayoutError::InputOutOfRange));
}

#[test]
fn a_length_beyond_the_numeric_representation_fails_the_whole_layout() {
    let mut fonts = fonts();
    let limit = MAX_LAYOUT_INPUT;
    let side = Spec {
        part: Part::Fixed(Size::new(limit, Fx::ZERO).unwrap()),
        children: Vec::new(),
    };
    let up_to = Constraint::new(Size::ZERO, Size::new(limit, limit).unwrap());
    // 127 leaves of 2^18 pixels fit in an `Fx`; the row overflows.
    let fits = row(Row::new(), vec![side.clone(); 127]);
    let tree = layout(&build(&fits), up_to, &TOKENS, &mut fonts).unwrap();
    assert_eq!(tree.boxes()[0].overflow, Overflow { x: true, y: false });
    // 128 are 2^25 pixels, beyond the largest `Fx`.
    let beyond = row(Row::new(), vec![side; 128]);
    assert_eq!(
        layout(&build(&beyond), up_to, &TOKENS, &mut fonts),
        Err(LayoutError::Overflow)
    );
}

#[test]
fn the_layout_result_holds_the_boxes_of_the_tree() {
    let tree = lay_out(&scroll_y_offset(), &mut fonts());
    let result = tree.result().unwrap();
    assert_eq!(result.boxes().len(), tree.boxes().len());
    for (laid, result_box) in tree.boxes().iter().zip(result.boxes()) {
        assert_eq!(result_box.widget, laid.widget);
        assert_eq!(result_box.parent, laid.parent);
        assert_eq!(
            result_box.rect,
            kosmo_types::Rect::new(laid.position, laid.size)
        );
        assert_eq!(result_box.scroll, laid.scroll);
        assert_eq!(result_box.draws, laid.draws);
    }
    // 10 pixels into the viewport, scrolled by 30, is the third row.
    let path = hit_test(&result, Point::new(px(50), px(10)))
        .unwrap()
        .unwrap();
    assert_eq!(path.last(), Some(&tree.boxes()[4].widget));
    assert_eq!(path.len(), 3);
}

/// A row of a column of two text leaves, the first `first`, and of a
/// vertical scroll container that asks for `request` pixels, with a column
/// of six rows of 100 × 40 pixels, the first `first_width` pixels wide, as
/// its content; under the tight constraint of 200 × 100 pixels, the
/// container is 100 pixels high and may scroll by 140.
fn dashboard(first: &str, first_width: i32, request: i32) -> Case {
    let mut rows = vec![fixed(100, 40); 6];
    rows[0] = fixed(first_width, 40);
    Case {
        constraint: constraint(200, 100, 200, 100),
        spec: row(
            Row::new().spacing(Space::S),
            vec![
                column(
                    Column::new(),
                    vec![
                        text(first, Font::Sans, FontSize::Body),
                        text("a", Font::Sans, FontSize::Body),
                    ],
                ),
                scroll(Axis::Y, request, column(Column::new(), rows)),
            ],
        ),
    }
}

/// Lays out `tree` against `kept` and as a whole, checks that both give
/// the same tree, and returns the first with its work.
fn again(
    tree: &Tree<Layouts>,
    constraint: Constraint,
    kept: &Kept,
    fonts: &mut FontSet,
) -> (Kept, Work) {
    again_with(tree, constraint, &TOKENS, fonts, 0, kept)
}

/// [`again`] with `tokens` and the font set named by `fonts_id`.
fn again_with(
    tree: &Tree<Layouts>,
    constraint: Constraint,
    tokens: &Tokens,
    fonts: &mut FontSet,
    fonts_id: u64,
    kept: &Kept,
) -> (Kept, Work) {
    let (again, work) = relayout(tree, constraint, tokens, fonts, fonts_id, Some(kept)).unwrap();
    let (whole, _) = relayout(tree, constraint, tokens, fonts, fonts_id, None).unwrap();
    assert_eq!(again.tree.text(), whole.tree.text());
    assert_eq!(again.tree, whole.tree);
    (again, work)
}

#[test]
fn a_layout_against_the_layout_before_lays_out_only_what_changed() {
    let mut fonts = fonts();
    let case = dashboard("1", 100, 0);
    let mut tree = build(&case.spec);
    let (first, work) = relayout(&tree, case.constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    // Every box, and both text leaves, the first time.
    assert_eq!(first.tree.boxes().len(), 12);
    assert_eq!(work, Work { laid: 12, texts: 2 });
    // Nothing changed: the whole tree is taken from the layout before.
    let (kept, work) = again(&tree, case.constraint, &first, &mut fonts);
    assert_eq!(work, Work::default());
    assert_eq!(kept.tree, first.tree);
    // A longer first text: the leaf, its column, whose width grows, and
    // the root, whose size its tight constraint keeps; the other leaf and
    // the scroll container with its content are taken as they were.
    rebuild(&mut tree, &dashboard("1234", 100, 0).spec);
    let (kept, work) = again(&tree, case.constraint, &kept, &mut fonts);
    assert_eq!(work, Work { laid: 3, texts: 1 });
    // A narrower first row in the content, which keeps the width of the
    // content, and another request: the row and the content's column are
    // laid out, and the scroll container keeps its size and follows its
    // request.
    rebuild(&mut tree, &dashboard("1234", 50, 30).spec);
    let (kept, work) = again(&tree, case.constraint, &kept, &mut fonts);
    assert_eq!(work, Work { laid: 2, texts: 0 });
    let scroll = &kept.tree.boxes()[4];
    assert_eq!(scroll.scroll, Point::new(Fx::ZERO, px(30)));
    // Another request alone moves only the scroll container's content.
    rebuild(&mut tree, &dashboard("1234", 50, 45).spec);
    let (moved, work) = again(&tree, case.constraint, &kept, &mut fonts);
    assert_eq!(work, Work::default());
    let changed: Vec<usize> = (0..12)
        .filter(|&index| moved.tree.boxes()[index] != kept.tree.boxes()[index])
        .collect();
    assert_eq!(changed, [4]);
    assert_eq!(moved.tree.boxes()[4].scroll, Point::new(Fx::ZERO, px(45)));
}

#[test]
fn a_request_beyond_its_range_in_a_subtree_taken_whole_fails_as_the_whole_layout() {
    let mut fonts = fonts();
    let spec = column(
        Column::new(),
        vec![
            scroll(Axis::Y, 0, column(Column::new(), vec![fixed(10, 80)])),
            fixed(10, 10),
        ],
    );
    let up_to = constraint(0, 0, 100, 50);
    let mut tree = build(&spec);
    let (kept, _) = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None).unwrap();
    // Only the request changes, so no control is dirty and the whole tree
    // would be taken from the layout before.
    let scroll = tree.preorder()[1];
    tree.node_mut(scroll).unwrap().state = Fx::from_units((1 << 24) + 1);
    let refused = Some(LayoutError::InputOutOfRange);
    let again = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, Some(&kept));
    assert_eq!(again.err(), refused);
    let whole = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None);
    assert_eq!(whole.err(), refused);
}

#[test]
fn another_constraint_table_of_tokens_or_font_set_lays_out_the_whole_tree() {
    let mut fonts = fonts();
    let case = dashboard("1", 100, 0);
    let tree = build(&case.spec);
    let (first, _) = relayout(&tree, case.constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    let whole = Work { laid: 12, texts: 2 };
    let wider = constraint(240, 100, 240, 100);
    let lay = |constraint, tokens: &Tokens, fonts_id, fonts: &mut FontSet| {
        relayout(&tree, constraint, tokens, fonts, fonts_id, Some(&first))
            .unwrap()
            .1
    };
    assert_eq!(lay(wider, &TOKENS, 0, &mut fonts), whole);
    let tokens = Tokens {
        space_s: px(5),
        ..TOKENS
    };
    assert_eq!(lay(case.constraint, &tokens, 0, &mut fonts), whole);
    // A colour too, though the layout does not read colours.
    let tokens = Tokens {
        accent: kosmo_render::Color::opaque(0xC0, 0, 0),
        ..TOKENS
    };
    assert_eq!(lay(case.constraint, &tokens, 0, &mut fonts), whole);
    let mut other = self::fonts();
    assert_eq!(lay(case.constraint, &TOKENS, 1, &mut other), whole);
    // The same three take the whole tree from the layout before.
    assert_eq!(
        lay(case.constraint, &TOKENS, 0, &mut fonts),
        Work::default()
    );
}

/// How many lines the measured leaf in the second box of `kept` took over
/// from the layout before, and `None` when it was given none.
fn taken(kept: &Kept) -> Option<usize> {
    lines_of(&kept.tree.boxes()[1]).unwrap().1.taken
}

/// The work of laying out a container and its measured leaf.
const CONTAINER_AND_LEAF: Work = Work { laid: 2, texts: 0 };

/// A measured leaf whose content changed takes over the lines before the
/// change, and comes out as one that was measured without them.
#[test]
fn a_changed_measured_leaf_takes_over_the_lines_before_the_change() {
    let mut fonts = fonts();
    let up_to = constraint(0, 0, 70, 100);
    let mut tree = build(&column(Column::new(), vec![note(&[4, 4, 4, 4])]));
    let (first, _) = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(rects(&first.tree)[1], px4(0, 0, 64, 40));
    assert_eq!(taken(&first), None);
    rebuild(&mut tree, &column(Column::new(), vec![note(&[4, 4, 4, 6])]));
    let (second, work) = again(&tree, up_to, &first, &mut fonts);
    assert_eq!(rects(&second.tree)[1], px4(0, 0, 64, 60));
    assert_eq!(taken(&second), Some(1));
    assert_eq!(work, CONTAINER_AND_LEAF);
}

/// Another constraint of the root lays the whole tree out again, and a
/// measured leaf is given its boxes of the layout before all the same: at
/// another width it takes no line over, and where only the height is
/// another, it takes them all.
#[test]
fn a_measured_leaf_is_given_the_layout_before_under_another_constraint() {
    let mut fonts = fonts();
    let tree = build(&column(Column::new(), vec![note(&[4, 4, 4])]));
    let wide = constraint(0, 0, 100, 100);
    let (first, _) = relayout(&tree, wide, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(rects(&first.tree)[1], px4(0, 0, 96, 20));
    let (narrow, work) = again(&tree, constraint(0, 0, 70, 100), &first, &mut fonts);
    assert_eq!(rects(&narrow.tree)[1], px4(0, 0, 64, 40));
    assert_eq!(taken(&narrow), Some(0));
    assert_eq!(work, CONTAINER_AND_LEAF);
    let (lower, work) = again(&tree, constraint(0, 0, 70, 90), &narrow, &mut fonts);
    assert_eq!(rects(&lower.tree)[1], px4(0, 0, 64, 40));
    assert_eq!(taken(&lower), Some(2));
    assert_eq!(work, CONTAINER_AND_LEAF);
}

/// Another table of tokens lays the whole tree out again, and a measured
/// leaf is given its boxes of the layout before all the same: it takes its
/// line over while its font size is the same, and none at another one.
#[test]
fn a_measured_leaf_is_given_the_layout_before_with_other_tokens() {
    let mut fonts = fonts();
    let up_to = constraint(0, 0, 100, 100);
    let tree = build(&column(Column::new(), vec![note(&[4, 4, 4])]));
    let (first, _) = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None).unwrap();
    let spacing = Tokens {
        space_s: px(5),
        ..TOKENS
    };
    let (spaced, work) = again_with(&tree, up_to, &spacing, &mut fonts, 0, &first);
    assert_eq!(rects(&spaced.tree)[1], px4(0, 0, 96, 20));
    assert_eq!(taken(&spaced), Some(1));
    assert_eq!(work, CONTAINER_AND_LEAF);
    let larger = Tokens {
        font_body: px(20),
        ..TOKENS
    };
    let (large, work) = again_with(&tree, up_to, &larger, &mut fonts, 0, &first);
    assert_eq!(rects(&large.tree)[1], px4(0, 0, 80, 50));
    assert_eq!(taken(&large), Some(0));
    assert_eq!(work, CONTAINER_AND_LEAF);
}

/// With another font set a measured leaf is not given the layout before,
/// whose boxes may hold what the other fonts gave.
#[test]
fn a_measured_leaf_is_not_given_a_layout_with_another_font_set() {
    let up_to = constraint(0, 0, 100, 100);
    let tree = build(&column(Column::new(), vec![note(&[4, 4, 4])]));
    let (first, _) = relayout(&tree, up_to, &TOKENS, &mut fonts(), 0, None).unwrap();
    let (second, work) = again_with(&tree, up_to, &TOKENS, &mut fonts(), 1, &first);
    assert_eq!(second.tree, first.tree);
    assert_eq!(taken(&second), None);
    assert_eq!(work, CONTAINER_AND_LEAF);
}

/// Content of another type in the same control is not given the boxes of
/// the content before it, though both types keep the same type of boxes;
/// the next content of its own type is given them again.
#[test]
fn a_measured_leaf_is_not_given_the_boxes_of_another_type() {
    let mut fonts = fonts();
    let up_to = constraint(0, 0, 100, 100);
    let mut tree = build(&column(Column::new(), vec![note(&[4, 4, 4])]));
    let (first, _) = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None).unwrap();
    rebuild(&mut tree, &column(Column::new(), vec![tally(&[4, 4, 4])]));
    let (second, _) = again(&tree, up_to, &first, &mut fonts);
    assert_eq!(second.tree.boxes()[1].widget, first.tree.boxes()[1].widget);
    assert_eq!(rects(&second.tree)[1], px4(0, 0, 48, 16));
    assert_eq!(taken(&second), None);
    rebuild(&mut tree, &column(Column::new(), vec![tally(&[4, 4, 5])]));
    let (third, _) = again(&tree, up_to, &second, &mut fonts);
    assert_eq!(rects(&third.tree)[1], px4(0, 0, 48, 20));
    assert_eq!(taken(&third), Some(0));
}

/// A note that counts how often it is measured. The count is no part of
/// its value.
#[derive(Debug)]
struct Counted {
    note: Note,
    measures: Arc<AtomicUsize>,
}

impl PartialEq for Counted {
    fn eq(&self, other: &Counted) -> bool {
        self.note == other.note
    }
}

impl Eq for Counted {}

impl Measure for Counted {
    type Boxes = Lines;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Lines> {
        self.measures.fetch_add(1, Ordering::Relaxed);
        self.note.measure(size, cx)
    }
}

/// A leaf as [`note`] gives it, in an allocation of its own, that counts
/// its measures in `measures`.
fn counted(words: &[u16], measures: &Arc<AtomicUsize>) -> Spec {
    let mut slip = Slip::new(words.to_vec(), false, FontSize::Body);
    slip.leaf = Leaf::new(Counted {
        note: Note(words.to_vec()),
        measures: Arc::clone(measures),
    });
    measured(slip)
}

/// The work of a layout counts a measured leaf among the boxes laid out
/// when its content is measured and only then, and never among the texts.
/// Content of the same value is not measured again, whatever its
/// allocation, and neither is a leaf next to a change.
#[test]
fn the_work_of_a_layout_counts_a_measured_leaf_only_when_it_is_measured() {
    let mut fonts = fonts();
    let measures = Arc::new(AtomicUsize::new(0));
    let spec = |words: &[u16], width: i32| {
        let leaves = vec![
            counted(words, &measures),
            counted(&[2], &measures),
            fixed(width, 10),
        ];
        column(Column::new(), leaves)
    };
    // A layout, its work, and the measures that it made.
    let mut lay = |tree: &Tree<Layouts>, constraint: Constraint, kept: Option<&Kept>| {
        let (kept, work) = relayout(tree, constraint, &TOKENS, &mut fonts, 0, kept).unwrap();
        (kept, work, measures.swap(0, Ordering::Relaxed))
    };
    let tight = constraint(200, 100, 200, 100);
    let mut tree = build(&spec(&[4, 4], 10));
    let (kept, work, measured) = lay(&tree, tight, None);
    assert_eq!((work, measured), (Work { laid: 4, texts: 0 }, 2));
    let (kept, work, measured) = lay(&tree, tight, Some(&kept));
    assert_eq!((work, measured), (Work::default(), 0));
    // A wider fixed-size leaf: the leaf and the column, whose notes are new
    // allocations of the same values.
    rebuild(&mut tree, &spec(&[4, 4], 20));
    let (kept, work, measured) = lay(&tree, tight, Some(&kept));
    assert_eq!((work, measured), (Work { laid: 2, texts: 0 }, 0));
    // Another note of the same size: the note alone.
    rebuild(&mut tree, &spec(&[5, 3], 20));
    let (kept, work, measured) = lay(&tree, tight, Some(&kept));
    assert_eq!((work, measured), (Work { laid: 1, texts: 0 }, 1));
    // A wider note: the note and the column.
    rebuild(&mut tree, &spec(&[5, 4], 20));
    let (kept, work, measured) = lay(&tree, tight, Some(&kept));
    assert_eq!((work, measured), (Work { laid: 2, texts: 0 }, 1));
    // Another constraint: every box.
    let (_, work, measured) = lay(&tree, constraint(180, 100, 180, 100), Some(&kept));
    assert_eq!((work, measured), (Work { laid: 4, texts: 0 }, 2));
}

#[test]
fn grid_distributes_weighted_tracks_with_deterministic_remainder() {
    let mut fonts = fonts();
    // Available width = 100 px = 6400 u; 3 equal columns -> 2134, 2133, 2133 u.
    let spec = grid(
        Grid::columns(3),
        vec![fixed(10, 10), fixed(10, 20), fixed(10, 15), fixed(10, 8)],
    );
    let tree = layout(
        &build(&spec),
        constraint(0, 0, 100, 100),
        &TOKENS,
        &mut fonts,
    )
    .unwrap();
    let boxes = tree.boxes();
    assert_eq!(boxes[1].constraint.max.width().units(), 2134);
    assert_eq!(boxes[2].constraint.max.width().units(), 2133);
    assert_eq!(boxes[3].constraint.max.width().units(), 2133);
    assert_eq!(boxes[1].position.x.units(), 0);
    assert_eq!(boxes[2].position.x.units(), 2134);
    assert_eq!(boxes[3].position.x.units(), 2134 + 2133);
    // Second row starts below the tallest cell in the first row (20 px = 1280 u).
    assert_eq!(boxes[4].position, Point::new(Fx::ZERO, px(20)));
    assert_eq!(boxes[0].size, size_px(100, 28));
    assert_eq!(boxes[0].overflow, Overflow::default());
}

#[test]
fn grid_rejects_invalid_column_counts_and_zero_weights() {
    let mut fonts = fonts();
    for bad in [
        Grid::columns(0),
        Grid::columns(9),
        Grid::weighted(&[]),
        Grid::weighted(&[1, 0]),
        Grid::weighted(&[1; 9]),
    ] {
        let spec = grid(bad, vec![fixed(10, 10)]);
        assert_eq!(
            layout(
                &build(&spec),
                constraint(0, 0, 100, 100),
                &TOKENS,
                &mut fonts
            ),
            Err(LayoutError::InputOutOfRange)
        );
    }
}

#[test]
fn flex_bounds_scroll_viewport_and_preserves_preorder_when_flex_precedes_fixed() {
    let mut fonts = fonts();
    let tree = lay_out(&flex_scroll(), &mut fonts);
    // Header 20 px + Space::S (4 px) -> remaining 56 px for ScrollView.
    assert_eq!(tree.boxes()[0].size, size_px(100, 80));
    assert_eq!(tree.boxes()[1].size, size_px(100, 20));
    assert_eq!(tree.boxes()[2].size, size_px(100, 56));
    assert_eq!(tree.boxes()[2].scroll, Point::new(Fx::ZERO, px(24)));
    assert_eq!(tree.boxes()[0].overflow, Overflow::default());

    // Flexible child before fixed child must still keep preorder indices.
    let spec = flex(
        Axis::Y,
        vec![1, 0],
        Some(Space::S),
        None,
        Align::Start,
        vec![
            scroll(Axis::Y, 20, column(Column::new(), vec![fixed(80, 20); 5])),
            fixed(80, 16),
        ],
    );
    let tree = layout(
        &build(&spec),
        constraint(80, 80, 80, 80),
        &TOKENS,
        &mut fonts,
    )
    .unwrap();
    let boxes = tree.boxes();
    // Box 1 is scroll, boxes 2..=7 are scroll's subtree, box 8 is the fixed footer.
    assert_eq!(boxes[1].kind.name(), "scroll");
    assert_eq!(boxes[1].parent, Some(0));
    assert_eq!(boxes[1].size, size_px(80, 60));
    assert_eq!(boxes[1].scroll, Point::new(Fx::ZERO, px(20)));
    assert_eq!(boxes[2].parent, Some(1));
    assert_eq!(boxes[8].kind.name(), "fixed");
    assert_eq!(boxes[8].parent, Some(0));
    assert_eq!(boxes[8].position, Point::new(Fx::ZERO, px(64)));
}

#[test]
fn a_limited_child_is_as_long_as_its_content_while_the_weighted_children_keep_the_rest() {
    let mut fonts = fonts();
    let mut lay = |limit: Option<_>, weights: Vec<u16>, content: i32, height: i32| {
        let part = Part::Flex {
            axis: Axis::Y,
            weights,
            limits: limit.into_iter().collect(),
            whole: Vec::new(),
            spacing: Some(Space::S),
            padding: Some(Space::S),
            align: Align::Start,
            painted: false,
        };
        let children = vec![
            fixed(80, 20),
            scroll(Axis::Y, 0, fixed(80, content)),
            scroll(Axis::Y, 0, fixed(80, 300)),
        ];
        let tree = build(&Spec { part, children });
        let laid = layout(
            &tree,
            constraint(100, height, 100, height),
            &TOKENS,
            &mut fonts,
        );
        let laid = laid.unwrap();
        // The scroll containers are the boxes 2 and 4.
        [2, 4].map(|index: usize| laid.boxes()[index].size.height().units())
    };
    // One line of the body text is 1229 units high.
    let line = HeightSpec::Lines {
        size: FontSize::Body,
        count: 1,
    };
    let limit = Some((1, line));
    assert_eq!(
        Flex::column().limits(&[(1, line)]).weights(&[0, 0, 1]),
        Flex::column().weights(&[0, 0, 1]).limits(&[(1, line)])
    );
    // 100 px less the header, two gaps of 4 px and the padding on both sides
    // leave 64 px, 4096 units.
    assert_eq!(lay(limit, vec![0, 0, 1], 30, 100), [1920, 2176]);
    assert_eq!(lay(None, vec![0, 0, 1], 30, 100), [1920, 2176]);
    assert_eq!(lay(limit, vec![0, 0, 1], 44, 100), [2816, 1280]);
    assert_eq!(lay(limit, vec![0, 0, 1], 45, 100), [2867, 1229]);
    assert_eq!(lay(limit, vec![0, 0, 1], 300, 100), [2867, 1229]);
    // Without a limit the content takes all of it.
    assert_eq!(lay(None, vec![0, 0, 1], 64, 100), [4096, 0]);
    // 38 px, 2432 units, are less than two lines, so each gets half of them.
    assert_eq!(lay(limit, vec![0, 0, 1], 300, 74), [1216, 1216]);
    assert_eq!(lay(limit, vec![0, 0, 1], 300, 36), [0, 0]);
    // A child with a weight has no limit, nor has one without a sibling that
    // has a weight, nor one that is not there.
    assert_eq!(lay(limit, vec![0, 1, 1], 300, 100), [2048, 2048]);
    assert_eq!(lay(limit, vec![0, 0, 0], 300, 100), [19_200, 19_200]);
    assert_eq!(lay(Some((3, line)), vec![0, 0, 1], 64, 100), [4096, 0]);
    let too_long = HeightSpec::Lines {
        size: FontSize::Large,
        count: 20_000,
    };
    let part = Part::Flex {
        axis: Axis::Y,
        weights: vec![0, 1],
        limits: vec![(0, too_long)],
        whole: Vec::new(),
        spacing: None,
        padding: None,
        align: Align::Start,
        painted: false,
    };
    let children = vec![fixed(10, 10), fixed(10, 10)];
    let tree = build(&Spec { part, children });
    assert_eq!(
        layout(&tree, constraint(0, 0, 100, 100), &TOKENS, &mut fonts),
        Err(LayoutError::InputOutOfRange)
    );
}

#[test]
fn limited_children_get_their_lengths_in_the_order_of_the_limits() {
    let mut fonts = fonts();
    let lines = |count| HeightSpec::Lines {
        size: FontSize::Body,
        count,
    };
    let mut lay = |limits: &[(usize, HeightSpec)], contents: [i32; 2], height: i32| {
        let part = Part::Flex {
            axis: Axis::Y,
            weights: vec![0, 0, 0, 1],
            limits: limits.to_vec(),
            whole: Vec::new(),
            spacing: None,
            padding: None,
            align: Align::Start,
            painted: false,
        };
        let [first, second] = contents.map(|content| scroll(Axis::Y, 0, fixed(80, content)));
        let last = scroll(Axis::Y, 0, fixed(80, 300));
        let children = vec![fixed(80, 10), first, second, last];
        let laid = layout(
            &build(&Spec { part, children }),
            constraint(100, height, 100, height),
            &TOKENS,
            &mut fonts,
        );
        let laid = laid.unwrap();
        // The scroll containers are the boxes 2, 4 and 6.
        [2, 4, 6].map(|index: usize| laid.boxes()[index].size.height().units())
    };
    // The first leaves three lines of 1229 units, and the second leaves one of
    // what remains.
    let [one, three] = [1229, 3687];
    let both = [(1, lines(3)), (2, lines(1))];
    // 140 px less the first child are 8320 units.
    assert_eq!(
        lay(&both, [300, 300], 140),
        [8320 - three, three - one, one]
    );
    // What the first does not need is there for the others.
    assert_eq!(lay(&both, [10, 300], 140), [640, 8320 - 640 - one, one]);
    assert_eq!(lay(&both, [10, 10], 140), [640, 640, 8320 - 2 * 640]);
    // In 3200 units half of the room is more than what the lines leave: half
    // of it for the first, and half of the other half for the second.
    assert_eq!(lay(&both, [300, 300], 60), [1600, 800, 800]);
    // The order is that of the limits, not that of the children.
    let turned = [(2, lines(3)), (1, lines(1))];
    assert_eq!(
        lay(&turned, [300, 300], 140),
        [three - one, 8320 - three, one]
    );
    // Of two limits of one child the first counts, and one of a child that is
    // not there does nothing.
    let more = [(1, lines(3)), (1, lines(1)), (9, lines(1)), (2, lines(1))];
    assert_eq!(lay(&more, [300, 300], 140), lay(&both, [300, 300], 140));
}

/// A column as that of a window: an input with a limit, a note that is shown as a
/// whole or not at all, a result with a limit, and a list with the rest, 4 pixels
/// apart. The note leaves two lines, and the result one. The input, the note and the
/// result have the heights `heights`, in 1/64 pixel.
fn window_with_a_note(heights: [i32; 3]) -> Spec {
    let lines = |count| HeightSpec::Lines {
        size: FontSize::Body,
        count,
    };
    let part = Part::Flex {
        axis: Axis::Y,
        weights: vec![0, 0, 0, 1],
        limits: vec![(0, lines(3)), (1, lines(2)), (2, lines(1))],
        whole: vec![1],
        spacing: Some(Space::S),
        padding: None,
        align: Align::Center,
        painted: false,
    };
    let leaf = |height| Spec {
        part: Part::Fixed(Size::new(px(80), Fx::from_units(height)).unwrap()),
        children: Vec::new(),
    };
    let [input, note, result] = heights.map(leaf);
    let note = column(Column::new(), vec![note]);
    let children = vec![
        scroll(Axis::Y, 0, input),
        note,
        scroll(Axis::Y, 0, result),
        scroll(Axis::Y, 0, fixed(80, 300)),
    ];
    Spec { part, children }
}

/// The top and the height of each child of the root of `tree` in 1/64 pixel, or
/// `None` for one that is skipped.
fn tops_and_heights(tree: &LayoutTree) -> Vec<Option<(i32, i32)>> {
    let children = tree.boxes().iter().filter(|laid| laid.parent == Some(0));
    let place = |laid: &TreeBox| (laid.position.y.units(), laid.size.height().units());
    children
        .map(|laid| (!laid.skipped).then(|| place(laid)))
        .collect()
}

#[test]
fn a_child_that_does_not_fit_as_a_whole_takes_no_room() {
    let mut fonts = fonts();
    let mut lay = |heights, height| {
        let tree = build(&window_with_a_note(heights));
        let window = Constraint::tight(Size::new(px(100), Fx::from_units(height)).unwrap());
        layout(&tree, window, &TOKENS, &mut fonts).unwrap()
    };
    // A line is 1229 units high, and a gap 256.
    let (line, gap) = (1229, 256);
    // The note takes what it needs, and the others share the rest.
    let shown = lay([line, line, 9_000], 8_000);
    let rest = 8_000 - 3 * gap - 2 * line;
    assert_eq!(
        tops_and_heights(&shown),
        [
            Some((0, line)),
            Some((line + gap, line)),
            Some((2 * (line + gap), rest - line)),
            Some((8_000 - line, line)),
        ]
    );
    assert_eq!(shown.boxes()[0].overflow, Overflow::default());
    // It fits when two lines remain for the others, to the last unit, and one unit
    // less is not enough. Then the others share its room and the gap beside it.
    let least = 4 * line + 3 * gap;
    assert!(tops_and_heights(&lay([line, line, 9_000], least))[1].is_some());
    let hidden = lay([line, line, 9_000], least - 1);
    let rest = least - 1 - 2 * gap - line;
    assert_eq!(
        tops_and_heights(&hidden),
        [
            Some((0, line)),
            None,
            Some((line + gap, rest - line)),
            Some((least - 1 - line, line)),
        ]
    );
    assert_eq!(hidden.boxes()[0].overflow, Overflow::default());
    // One that is higher than the line needs so much more.
    assert!(tops_and_heights(&lay([line, line + 1, 9_000], least + 1))[1].is_some());
    assert!(tops_and_heights(&lay([line, line + 1, 9_000], least))[1].is_none());
    // An input at its limit got its height before, so it leaves room for the gap
    // that is not there. The result is short, and the list has what remains.
    let hidden = lay([20_000, 3_000, 640], 9_000);
    let input = 9_000 - 3 * gap - 3 * line;
    assert_eq!(
        tops_and_heights(&hidden),
        [
            Some((0, input)),
            None,
            Some((input + gap, 640)),
            Some((input + 2 * gap + 640, 3 * line + gap - 640)),
        ]
    );
}

#[test]
fn a_child_that_is_not_shown_has_a_box_without_a_place() {
    let mut fonts = fonts();
    let tree = build(&window_with_a_note([1229; 3]));
    let window = constraint(100, 40, 100, 40);
    let laid = layout(&tree, window, &TOKENS, &mut fonts).unwrap();
    // The boxes 3 and 4 are the note and its leaf.
    for (index, laid) in laid.boxes().iter().enumerate() {
        assert_eq!(laid.skipped, [3, 4].contains(&index), "{index}");
        if laid.skipped {
            assert_eq!(laid.constraint, Constraint::default());
            assert_eq!((laid.position, laid.size), (Point::default(), Size::ZERO));
            assert!(!laid.draws);
        }
    }
    assert_eq!(laid.boxes()[4].parent, Some(3));
}

#[test]
fn a_child_without_a_size_is_not_taken_for_one_that_is_not_shown() {
    let mut fonts = fonts();
    // A note that is too high to leave two lines, and then one without a size, which
    // is shown and so has a place. No size of a child says that it changed.
    let two = HeightSpec::Lines {
        size: FontSize::Body,
        count: 2,
    };
    let of = |note: Spec| {
        let part = Part::Flex {
            axis: Axis::Y,
            weights: vec![0, 0, 1],
            limits: vec![(1, two)],
            whole: vec![1],
            spacing: None,
            padding: None,
            align: Align::Start,
            painted: false,
        };
        let children = vec![fixed(80, 10), note, scroll(Axis::Y, 0, fixed(80, 300))];
        Spec { part, children }
    };
    let window = constraint(100, 100, 100, 100);
    let mut tree = build(&of(fixed(80, 90)));
    let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    let [first, list] = [Some((0, 640)), Some((640, 5760))];
    assert_eq!(tops_and_heights(&kept.tree), [first, None, list]);
    rebuild(&mut tree, &of(fixed(0, 0)));
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(tops_and_heights(&kept.tree), [first, Some((640, 0)), list]);
}

#[test]
fn what_is_too_long_already_gets_no_room_from_a_child_that_is_not_shown() {
    // The first child has no limit, and is as high as the container but for less
    // than a gap, or more. The gap beside the note is there for what is too long
    // first, so the list gets nothing before that is over.
    let mut fonts = fonts();
    let none = HeightSpec::Lines {
        size: FontSize::Body,
        count: 0,
    };
    let mut lay = |first: i32| {
        let part = Part::Flex {
            axis: Axis::Y,
            weights: vec![0, 0, 1],
            limits: vec![(1, none)],
            whole: vec![1],
            spacing: Some(Space::S),
            padding: None,
            align: Align::Start,
            painted: false,
        };
        let children = vec![
            fixed(80, first),
            fixed(80, 20),
            scroll(Axis::Y, 0, fixed(80, 300)),
        ];
        let tree = build(&Spec { part, children });
        let laid = layout(&tree, constraint(100, 100, 100, 100), &TOKENS, &mut fonts).unwrap();
        let places = tops_and_heights(&laid);
        assert_eq!(places[1], None);
        let list = places[2].map(|(top, height)| (top / 64, height / 64));
        (list.unwrap(), laid.boxes()[0].overflow.y)
    };
    // 100 px less two gaps of 4 px are 92 px.
    assert_eq!(lay(80), ((84, 16), false));
    assert_eq!(lay(94), ((98, 2), false));
    assert_eq!(lay(96), ((100, 0), false));
    assert_eq!(lay(97), ((101, 0), true));
    assert_eq!(lay(110), ((114, 0), true));
}

#[test]
fn a_child_is_shown_and_hidden_again_as_in_a_layout_of_everything() {
    let mut fonts = fonts();
    // Also one without any height, which has the same size when it is hidden.
    for note in [1229, 0] {
        let spec = |input| window_with_a_note([input, note, 1229]);
        let mut tree = build(&spec(640));
        let window = constraint(100, 80, 100, 80);
        let (mut kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
        for (input, is_shown) in [(640, true), (2_000, false), (2_000, false), (640, true)] {
            rebuild(&mut tree, &spec(input));
            // `again` compares it with a layout of everything.
            kept = again(&tree, window, &kept, &mut fonts).0;
            if note > 0 {
                assert_eq!(tops_and_heights(&kept.tree)[1].is_some(), is_shown);
            }
        }
        // The value alone changes too.
        let mut always = spec(2_000);
        if let Part::Flex { whole, .. } = &mut always.part {
            whole.clear();
        }
        rebuild(&mut tree, &always);
        kept = again(&tree, window, &kept, &mut fonts).0;
        assert!(tops_and_heights(&kept.tree)[1].is_some());
        rebuild(&mut tree, &spec(2_000));
        again(&tree, window, &kept, &mut fonts);
    }
}

#[test]
fn fixed_height_bounds_scroll_inside_column_and_scales_with_font_tier() {
    let mut fonts = fonts();
    let tree = lay_out(&fixed_height_scroll(), &mut fonts);
    // Body at 100% is 16 px -> line height 1229 u -> 2 lines = 2458 u.
    assert_eq!(tree.boxes()[2].size.height().units(), 2458);
    assert_eq!(tree.boxes()[3].size.height().units(), 2458);
    assert_eq!(tree.boxes()[3].scroll, Point::new(Fx::ZERO, px(16)));
    assert_eq!(tree.boxes()[0].overflow, Overflow::default());

    // SizeToken variant and out-of-range check.
    let token_spec = fixed_height(
        FixedHeight::token(crate::tokens::SizeToken::ProgressHeight),
        fixed(40, 4),
    );
    let laid = layout(
        &build(&token_spec),
        constraint(0, 0, 100, 100),
        &TOKENS,
        &mut fonts,
    )
    .unwrap();
    assert_eq!(laid.boxes()[0].size.height(), px(8));

    let too_tall = fixed_height(FixedHeight::lines(FontSize::Large, 20_000), fixed(10, 10));
    assert_eq!(
        layout(
            &build(&too_tall),
            constraint(0, 0, 100, 100),
            &TOKENS,
            &mut fonts
        ),
        Err(LayoutError::InputOutOfRange)
    );
}

#[test]
fn single_kind_control_switching_from_flex_to_fixed_height_resets_cached_child_position() {
    #[derive(Clone)]
    enum Morph {
        Flex,
        FixedHeight,
        Leaf(Size),
    }

    struct MorphApp;

    impl App for MorphApp {
        type Message = ();
        type Control = Morph;
        type Port = TestPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Morph> {
            View::new(Key::new(0), Morph::Leaf(Size::ZERO))
        }
    }

    impl Control<MorphApp> for Morph {
        type State = ();

        fn kind(&self) -> Kind {
            // Both container variants intentionally share one Kind so the
            // control preserves its WidgetId across shape transitions.
            match self {
                Morph::Flex | Morph::FixedHeight => Kind::new("container"),
                Morph::Leaf(_) => Kind::new("leaf"),
            }
        }

        fn layout(&self, _: &()) -> Node<'_> {
            match self {
                Morph::Flex => Node::Flex(Flex::column().weights(&[0, 1]).spacing(Space::M)),
                Morph::FixedHeight => {
                    Node::FixedHeight(FixedHeight::token(crate::tokens::SizeToken::ProgressHeight))
                }
                Morph::Leaf(size) => Node::Fixed(*size),
            }
        }

        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    let mut fonts = fonts();
    let root_constraint = constraint(100, 28, 100, 28);
    let mut tree = Tree::<MorphApp>::new();

    // Round 1: Flex places child key 1 at y = 12 + 8 = 20 px with constraint
    // min=(0, 8), max=(100, 8).
    let round1 = View::new(Key::new(0), Morph::Flex)
        .child(View::new(Key::new(0), Morph::Leaf(size_px(100, 12))))
        .child(View::new(Key::new(1), Morph::Leaf(size_px(100, 8))));
    tree.rebuild(&round1).unwrap();
    let (kept, _) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(kept.tree.boxes()[2].position, Point::new(Fx::ZERO, px(20)));

    // Round 2: Same container WidgetId switches to FixedHeight (8 px) and
    // keeps child key 1 as its only child, giving child key 1 the identical
    // constraint min=(0, 8), max=(100, 8). Cached copy must reset position to (0, 0).
    let round2 = View::new(Key::new(0), Morph::FixedHeight)
        .child(View::new(Key::new(1), Morph::Leaf(size_px(100, 8))));
    tree.rebuild(&round2).unwrap();
    let (again, _) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, Some(&kept)).unwrap();
    let (whole, _) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(again.tree.boxes()[1].position, Point::default());
    assert_eq!(again.tree.text(), whole.tree.text());
    assert_eq!(again.tree, whole.tree);
}

#[test]
fn band_and_frame_layout_geometry_and_incremental_relayout() {
    use crate::app::{App, Control, DrawContext, Message, Out};
    use crate::tokens::SizeToken;
    use crate::tree::{Key, Kind, Tree, View};

    #[derive(Clone)]
    enum Widget {
        Frame {
            title: Option<&'static str>,
            padding: Option<Space>,
            spacing: Option<Space>,
        },
        Band(Axis, SizeToken),
        Leaf(Size),
    }

    struct FrameApp;

    impl App for FrameApp {
        type Message = ();
        type Control = Widget;
        type Port = TestPort;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Widget> {
            View::new(Key::new(0), Widget::Leaf(Size::ZERO))
        }
    }

    impl Control<FrameApp> for Widget {
        type State = ();

        fn kind(&self) -> Kind {
            match self {
                Widget::Frame { .. } => Kind::new("frame"),
                Widget::Band(..) => Kind::new("band"),
                Widget::Leaf(_) => Kind::new("leaf"),
            }
        }

        fn layout(&self, _: &()) -> Node<'_> {
            match self {
                Widget::Frame {
                    title,
                    padding,
                    spacing,
                } => {
                    let mut frame = Frame::new();
                    if let Some(text) = title {
                        frame = frame.title(Text::new(text, Font::Sans, FontSize::Body));
                    }
                    if let Some(space) = padding {
                        frame = frame.padding(*space);
                    }
                    if let Some(space) = spacing {
                        frame = frame.spacing(*space);
                    }
                    Node::Frame(frame)
                }
                Widget::Band(axis, thickness) => Node::Band(Band::new(*axis, *thickness)),
                Widget::Leaf(size) => Node::Fixed(*size),
            }
        }

        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    let mut fonts = fonts();
    let root_constraint = constraint(0, 0, 240, 180);
    let mut tree = Tree::<FrameApp>::new();

    let view1 = View::new(
        Key::new(0),
        Widget::Frame {
            title: Some("Section"),
            padding: Some(Space::S),
            spacing: Some(Space::Xs),
        },
    )
    .child(View::new(
        Key::new(1),
        Widget::Band(Axis::X, SizeToken::SeparatorThickness),
    ))
    .child(View::new(
        Key::new(2),
        Widget::Band(Axis::Y, SizeToken::ProgressHeight),
    ))
    .child(View::new(Key::new(3), Widget::Leaf(size_px(40, 20))));

    tree.rebuild(&view1).unwrap();
    let (kept, work1) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(work1.laid, 4);
    assert_eq!(work1.texts, 1);
    let boxes = kept.tree.boxes();
    assert_eq!(boxes.len(), 4);
    assert_eq!(boxes[0].overflow, Overflow::default());
    assert!(boxes[0].draws, "Frame must mark draws = true");
    assert!(
        boxes[0].text.is_some(),
        "Titled Frame must lay out header text"
    );
    assert!(
        boxes[0].baseline.is_some(),
        "Titled Frame must propagate header baseline"
    );
    assert!(boxes[1].draws, "Horizontal Band must mark draws = true");
    assert_eq!(boxes[1].size.width(), px(240 - 8));
    assert_eq!(
        boxes[1].size.height(),
        TOKENS.size(SizeToken::SeparatorThickness)
    );
    assert!(boxes[2].draws, "Vertical Band must mark draws = true");
    assert_eq!(
        boxes[2].size.width(),
        TOKENS.size(SizeToken::ProgressHeight)
    );
    // Unbounded vertical Band falls back to body line height rather than MAX_LAYOUT_INPUT.
    assert_eq!(
        boxes[2].size.height(),
        TOKENS.line_height(FontSize::Body).unwrap()
    );
    assert!(boxes[3].position.y < px(100));

    // Unchanged rebuild hits Pass::copy with zero relayout and zero text shaping.
    let (copied, work_copy) =
        relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, Some(&kept)).unwrap();
    assert_eq!(work_copy.laid, 0);
    assert_eq!(work_copy.texts, 0);
    assert_eq!(copied.tree, kept.tree);

    // Mutating a child leaf without altering its own size keeps the parent's
    // shaped title text without re-shaping it (Pass::keep).
    let view_same_size = View::new(
        Key::new(0),
        Widget::Frame {
            title: Some("Section"),
            padding: Some(Space::S),
            spacing: Some(Space::Xs),
        },
    )
    .child(View::new(
        Key::new(1),
        Widget::Band(Axis::X, SizeToken::SeparatorThickness),
    ))
    .child(View::new(
        Key::new(2),
        Widget::Band(Axis::Y, SizeToken::ProgressHeight),
    ))
    .child(View::new(Key::new(3), Widget::Leaf(size_px(40, 20))));
    tree.rebuild(&view_same_size).unwrap();
    let (kept_again, work_keep) = relayout(
        &tree,
        root_constraint,
        &TOKENS,
        &mut fonts,
        0,
        Some(&copied),
    )
    .unwrap();
    assert_eq!(work_keep.texts, 0);
    assert_eq!(kept_again.tree, copied.tree);

    // Tight constraint smaller than natural content marks Frame overflow cleanly.
    let tight = constraint(20, 10, 20, 10);
    let (overflowed, _) = relayout(&tree, tight, &TOKENS, &mut fonts, 0, None).unwrap();
    assert!(overflowed.tree.boxes()[0].overflow.x);
    assert!(overflowed.tree.boxes()[0].overflow.y);

    // Min constraint clamps Band cleanly, and extra children of a Band leaf
    // are laid out at zero size.
    let min_band_view = View::new(
        Key::new(0),
        Widget::Band(Axis::Y, SizeToken::SeparatorThickness),
    )
    .child(View::new(Key::new(1), Widget::Leaf(size_px(10, 10))));
    let mut band_tree = Tree::<FrameApp>::new();
    band_tree.rebuild(&min_band_view).unwrap();
    let (band_min, _) = relayout(
        &band_tree,
        constraint(0, 50, 200, 200),
        &TOKENS,
        &mut fonts,
        0,
        None,
    )
    .unwrap();
    assert_eq!(band_min.tree.boxes()[0].size.height(), px(200));
    assert_eq!(band_min.tree.boxes()[1].size, Size::ZERO);

    // Untitled Frame propagates its first child's baseline (shifted by padding).
    let untitled_with_child_base = View::new(
        Key::new(0),
        Widget::Frame {
            title: None,
            padding: Some(Space::S),
            spacing: None,
        },
    )
    .child(View::new(
        Key::new(1),
        Widget::Frame {
            title: Some("Inner"),
            padding: None,
            spacing: None,
        },
    ));
    let mut base_tree = Tree::<FrameApp>::new();
    base_tree.rebuild(&untitled_with_child_base).unwrap();
    let (base_laid, _) =
        relayout(&base_tree, root_constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    let inner_base = base_laid.tree.boxes()[1].baseline.unwrap();
    assert_eq!(
        base_laid.tree.boxes()[0].baseline,
        inner_base.checked_add(TOKENS.space(Space::S))
    );

    // Incremental update: drop the title and swap to a single Band child;
    // incremental relayout must match a clean full layout byte-for-byte.
    let view2 = View::new(
        Key::new(0),
        Widget::Frame {
            title: None,
            padding: Some(Space::M),
            spacing: None,
        },
    )
    .child(View::new(
        Key::new(1),
        Widget::Band(Axis::X, SizeToken::ProgressHeight),
    ));
    tree.rebuild(&view2).unwrap();
    let (again, _) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, Some(&kept)).unwrap();
    let (whole, _) = relayout(&tree, root_constraint, &TOKENS, &mut fonts, 0, None).unwrap();
    assert!(again.tree.boxes()[0].text.is_none());
    assert_eq!(again.tree.text(), whole.tree.text());
    assert_eq!(again.tree, whole.tree);
}

#[test]
fn a_grid_draws_only_when_it_is_painted() {
    let plain = Grid::columns(1);
    for (asked, draws) in [(plain, false), (plain.painted(), true)] {
        let tree = build(&grid(asked, vec![fixed(50, 30); 2]));
        let up_to = constraint(0, 0, 100, 100);
        let (kept, _) = relayout(&tree, up_to, &TOKENS, &mut fonts(), 0, None).unwrap();
        assert_eq!(kept.tree.boxes()[0].draws, draws);
    }
}

#[test]
fn a_flex_container_draws_only_when_it_is_painted() {
    for painted in [false, true] {
        let mut spec = flex(
            Axis::Y,
            vec![0, 1],
            None,
            Some(Space::S),
            Align::Start,
            vec![fixed(50, 30); 2],
        );
        if let Part::Flex { painted: asked, .. } = &mut spec.part {
            *asked = painted;
        }
        let tree = build(&spec);
        let up_to = constraint(0, 0, 100, 100);
        let (kept, _) = relayout(&tree, up_to, &TOKENS, &mut fonts(), 0, None).unwrap();
        assert_eq!(kept.tree.boxes()[0].draws, painted);
    }
}
