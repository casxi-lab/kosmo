use kosmo_render::{Cap, Color, Command, FontId, Glyph, GlyphId, Join, MAX_COMMANDS, Path};
use kosmo_text::FontSet;
use kosmo_types::{BufferDesc, PixelFormat};

use super::*;
use crate::app::{Message, Out};
use crate::layout::{self, Axis, Column, Constraint, Flex, Font, Node, Row, Scroll, Text};
use crate::testing::TestPort;
use crate::tokens::{ColorToken, FontSize, Reduction, TOKENS};
use crate::tree::{Key, Kind, View};

/// A control that fills its box with the colour of a token, fills it a
/// number of times, draws nothing, misuses groups, fills its box with a
/// colour given as a value, draws a glyph run at a size or a line of text, or
/// holds others, with a ground behind them or scrolled.
#[derive(Clone, Debug, PartialEq)]
enum Painter {
    Fill(ColorToken),
    Many(usize),
    Nothing,
    Pops,
    Opens,
    Literal(Color),
    Glyphs(Fx),
    /// A line of text, which the layout lays out.
    Line(&'static str),
    /// A column around other controls.
    Holds,
    /// A row around other controls.
    HoldsBeside,
    /// A flex container around other controls that fills its box behind them.
    Backs(ColorToken),
    /// Another control, scrolled to its right end.
    ScrollsToEnd,
}

/// The colour of a line of text.
const INK: Color = TOKENS.color(ColorToken::Text);

struct Painting;

impl App for Painting {
    type Message = ();
    type Control = Painter;
    type Port = TestPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Painter> {
        View::new(Key::new(0), Painter::Nothing)
    }
}

impl Control<Painting> for Painter {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("painter")
    }

    fn layout(&self, (): &()) -> Node<'_> {
        match self {
            Painter::Line(line) => Node::Text(Text::new(line, Font::Sans, FontSize::Body)),
            Painter::Holds => Node::Column(Column::new()),
            Painter::Backs(_) => Node::Flex(Flex::column().painted()),
            Painter::ScrollsToEnd => Node::Scroll(Scroll::new(Axis::X, px(1_000))),
            Painter::HoldsBeside => Node::Row(Row::new()),
            _ => Node::Empty,
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        match *self {
            Painter::Line(_) => {
                let run = cx.text().unwrap().paragraph.run(Point::default(), INK);
                cx.draw(run.unwrap());
            }
            Painter::Holds | Painter::HoldsBeside | Painter::ScrollsToEnd => {}
            Painter::Fill(token) | Painter::Backs(token) => cx.draw(Command::FillRect {
                rect: Rect::new(Point::default(), cx.size()),
                color: cx.color(token),
            }),
            Painter::Many(times) => {
                for _ in 0..times {
                    cx.draw(Command::FillRect {
                        rect: Rect::new(Point::default(), cx.size()),
                        color: cx.color(ColorToken::Accent),
                    });
                }
            }
            Painter::Nothing => {}
            Painter::Pops => cx.draw(Command::PopClip),
            Painter::Opens => cx.draw(Command::PushClip {
                rect: Rect::new(Point::default(), cx.size()),
                offset: Point::default(),
            }),
            Painter::Literal(color) => cx.draw(Command::FillRect {
                rect: Rect::new(Point::default(), cx.size()),
                color,
            }),
            Painter::Glyphs(size) => cx.draw(Command::Glyphs {
                font: FontId::new(0),
                size,
                color: cx.color(ColorToken::Text),
                glyphs: vec![Glyph {
                    id: GlyphId::new(3),
                    origin: Point::default(),
                }],
            }),
        }
    }
}

fn px(pixels: i32) -> Fx {
    Fx::from_pixels(pixels).unwrap()
}

fn point(x: i32, y: i32) -> Point {
    Point::new(px(x), px(y))
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new(point(x, y), Size::new(px(width), px(height)).unwrap())
}

/// A tree of a root with the children `a` and `b`, and `a` with the child
/// `a1`, of the controls `controls` in preorder, and their identities in
/// preorder.
fn build(controls: [Painter; 4]) -> (Tree<Painting>, [WidgetId; 4]) {
    let [root, a, a1, b] = controls;
    let view = View::new(Key::new(0), root)
        .child(View::new(Key::new(1), a).child(View::new(Key::new(2), a1)))
        .child(View::new(Key::new(3), b));
    let mut tree = Tree::new();
    tree.rebuild(&view).unwrap();
    let ids = tree.preorder();
    (tree, [ids[0], ids[1], ids[2], ids[3]])
}

/// The colour tokens that `filling` fills the four boxes with.
const FILLS: [ColorToken; 4] = [
    ColorToken::Background,
    ColorToken::Accent,
    ColorToken::Text,
    ColorToken::Error,
];

fn filling() -> (Tree<Painting>, [WidgetId; 4]) {
    build(FILLS.map(Painter::Fill))
}

/// The boxes: the root of 100 by 80 pixels, `a` at 10, 10 scrolled down by
/// 5 pixels, `a1` at the top left of `a`'s content and `b` at 60, 10.
fn boxes(ids: [WidgetId; 4]) -> [LayoutBox; 4] {
    let at = |widget, parent, rect, scroll| LayoutBox {
        widget,
        parent,
        rect,
        scroll,
        draws: true,
    };
    [
        at(ids[0], None, rect(0, 0, 100, 80), Point::default()),
        at(ids[1], Some(0), rect(10, 10, 40, 30), point(0, 5)),
        at(ids[2], Some(1), rect(0, 0, 20, 10), Point::default()),
        at(ids[3], Some(0), rect(60, 10, 30, 30), Point::default()),
    ]
}

fn layout(boxes: &[LayoutBox]) -> LayoutResult {
    let mut layout = LayoutResult::new();
    for &layout_box in boxes {
        layout.push(layout_box).unwrap();
    }
    layout
}

/// The damage region of a surface of 100 by 80 pixels with `rects`.
fn damage(rects: &[(u32, u32, u32, u32)]) -> Damage {
    let desc = BufferDesc::new(100, 80, 400, PixelFormat::Rgba8Premul).unwrap();
    let mut damage = Damage::new(desc);
    for &(x, y, width, height) in rects {
        damage.add(x, y, width, height);
    }
    damage
}

fn clip(rect: Rect, offset: Point) -> Command {
    Command::PushClip { rect, offset }
}

/// The commands of a control that fills its box `rect` with the colour of
/// `token`.
fn filled(rect: Rect, token: ColorToken) -> [Command; 3] {
    [
        clip(rect, rect.origin()),
        Command::FillRect {
            rect: Rect::new(Point::default(), rect.size()),
            color: TOKENS.color(token),
        },
        Command::PopClip,
    ]
}

/// The drawing pass with `TOKENS`.
fn paint<A: App>(
    tree: &Tree<A>,
    layout: &LayoutResult,
    damage: &Damage,
) -> Result<DisplayList, PaintError> {
    super::paint(tree, layout, damage, &TOKENS)
}

#[test]
fn every_control_draws_in_preorder_relative_to_its_box() {
    let (tree, ids) = filling();
    let list = paint(&tree, &layout(&boxes(ids)), &damage(&[(0, 0, 100, 80)])).unwrap();
    let mut expected = Vec::new();
    expected.extend(filled(rect(0, 0, 100, 80), FILLS[0]));
    expected.push(clip(rect(0, 0, 100, 80), point(0, 0)));
    expected.extend(filled(rect(10, 10, 40, 30), FILLS[1]));
    // The children of `a` are moved by its position and its scroll offset.
    expected.push(clip(rect(10, 10, 40, 30), point(10, 5)));
    expected.extend(filled(rect(0, 0, 20, 10), FILLS[2]));
    expected.push(Command::PopClip);
    expected.extend(filled(rect(60, 10, 30, 30), FILLS[3]));
    expected.push(Command::PopClip);
    assert_eq!(list.commands(), expected);
}

#[test]
fn controls_outside_the_damage_are_skipped_with_their_descendants() {
    let (tree, ids) = filling();
    let layout = layout(&boxes(ids));
    // Only the root and `b`.
    let list = paint(&tree, &layout, &damage(&[(70, 20, 5, 5)])).unwrap();
    let mut expected = Vec::new();
    expected.extend(filled(rect(0, 0, 100, 80), FILLS[0]));
    expected.push(clip(rect(0, 0, 100, 80), point(0, 0)));
    expected.extend(filled(rect(60, 10, 30, 30), FILLS[3]));
    expected.push(Command::PopClip);
    assert_eq!(list.commands(), expected);
    // `a1` is visible from 10, 10 to 30, 15 on the surface; below it only
    // `a` is.
    let list = paint(&tree, &layout, &damage(&[(29, 14, 1, 1)])).unwrap();
    assert_eq!(list.commands().len(), 13);
    let list = paint(&tree, &layout, &damage(&[(20, 15, 1, 1)])).unwrap();
    assert_eq!(list.commands().len(), 8);
    assert!(
        !list
            .commands()
            .contains(&clip(rect(10, 10, 40, 30), point(10, 5)))
    );
    let list = paint(&tree, &layout, &damage(&[])).unwrap();
    assert!(list.commands().is_empty());
}

#[test]
fn a_control_that_draws_nothing_adds_no_group() {
    let (tree, ids) = build([
        Painter::Nothing,
        Painter::Fill(FILLS[1]),
        Painter::Nothing,
        Painter::Fill(FILLS[3]),
    ]);
    let mut boxes = boxes(ids);
    boxes[1].draws = false;
    let list = paint(&tree, &layout(&boxes), &damage(&[(0, 0, 100, 80)])).unwrap();
    let mut expected = vec![
        clip(rect(0, 0, 100, 80), point(0, 0)),
        clip(rect(10, 10, 40, 30), point(10, 5)),
        Command::PopClip,
    ];
    expected.extend(filled(rect(60, 10, 30, 30), FILLS[3]));
    expected.push(Command::PopClip);
    // `a` does not draw, `a1` draws nothing, and the group of `a`'s
    // children holds no command.
    assert_eq!(list.commands(), expected);
}

/// The tree of `view` and its layout in a surface of 100 by 80 pixels.
fn laid_out(view: &View<Painter>) -> (Tree<Painting>, LayoutTree) {
    let mut tree: Tree<Painting> = Tree::new();
    tree.rebuild(view).unwrap();
    let fonts = [
        &include_bytes!("../../../text/assets/fonts/firasans/FiraSans-Regular.ttf")[..],
        include_bytes!("../../../text/assets/fonts/firamono/FiraMono-Regular.ttf"),
        include_bytes!("../../../text/assets/fonts/firamath/FiraMath-Regular.otf"),
    ];
    let mut fonts = FontSet::new(fonts[0], fonts[1], fonts[2]).unwrap();
    let most = Size::new(px(100), px(80)).unwrap();
    let most = Constraint::new(Size::ZERO, most);
    let laid = layout::layout(&tree, most, &TOKENS, &mut fonts).unwrap();
    (tree, laid)
}

#[test]
fn a_text_that_starts_inside_a_pixel_is_drawn_up_to_a_whole_pixel() {
    let line = || View::new(Key::new(1), Painter::Line("f"));
    let held = View::new(Key::new(2), Painter::Holds).child(line());
    let view = View::new(Key::new(0), Painter::HoldsBeside);
    let (tree, laid) = laid_out(&view.child(line()).child(held));
    // The box around the second line starts where the first line ends.
    let start = laid.boxes()[2].position.x;
    assert_ne!(start.units() % Fx::UNITS_PER_PIXEL, 0);
    let list = paint_tree(&tree, &laid, &damage(&[(0, 0, 100, 80)]), &TOKENS).unwrap();
    let clips = list.commands().iter().filter_map(|command| match command {
        Command::PushClip { rect, .. } => Some(*rect),
        _ => None,
    });
    let [.., around, text] = clips.collect::<Vec<Rect>>()[..] else {
        panic!("fewer than two clips");
    };
    assert_eq!((around.origin().x, text.origin().x), (start, Fx::ZERO));
    for clip in [around, text] {
        let end = start.units() + clip.size().width().units();
        assert_eq!(end % Fx::UNITS_PER_PIXEL, 0);
    }
}

#[test]
fn a_text_that_is_scrolled_by_a_part_of_a_pixel_is_drawn_up_to_a_whole_pixel() {
    let line = View::new(Key::new(1), Painter::Line("WWWWWWWWWW"));
    let view = View::new(Key::new(0), Painter::ScrollsToEnd).child(line);
    let (tree, laid) = laid_out(&view);
    let scrolled = laid.boxes()[0].scroll.x;
    assert_ne!(scrolled.units() % Fx::UNITS_PER_PIXEL, 0);
    let list = paint_tree(&tree, &laid, &damage(&[(0, 0, 100, 80)]), &TOKENS).unwrap();
    // The view is as wide as the surface, and the text ends where it does.
    let [
        Command::PushClip { rect: around, .. },
        Command::PushClip { rect: text, .. },
        ..,
    ] = list.commands()
    else {
        panic!("fewer than two clips");
    };
    assert_eq!(around.size().width(), px(108));
    let end = text.size().width().checked_sub(scrolled).unwrap();
    assert_eq!((text.origin().x, end), (Fx::ZERO, px(108)));
}

#[test]
fn a_text_does_not_widen_what_the_box_around_it_draws_itself() {
    let line = View::new(Key::new(1), Painter::Line("f"));
    let view = View::new(Key::new(0), Painter::Backs(ColorToken::Accent)).child(line);
    let (tree, laid) = laid_out(&view);
    let width = laid.boxes()[0].size.width();
    let list = paint_tree(&tree, &laid, &damage(&[(0, 0, 100, 80)]), &TOKENS).unwrap();
    let clips = list.commands().iter().filter_map(|command| match command {
        Command::PushClip { rect, .. } => Some(rect.size().width()),
        _ => None,
    });
    // The ground, what is in the box, and the text.
    let [ground, inside, text] = clips.collect::<Vec<Fx>>()[..] else {
        panic!("not three clips");
    };
    assert_eq!(ground, width);
    assert_eq!(inside, text);
    assert!(inside > width);
}

#[test]
fn the_end_of_a_text_is_drawn_when_only_what_is_behind_its_box_is_damaged() {
    let line = View::new(Key::new(1), Painter::Line("f"));
    let (tree, laid) = laid_out(&View::new(Key::new(0), Painter::Holds).child(line));
    // The letter is a fraction of a pixel wider than its box.
    let width = laid.boxes()[1].size.width();
    assert_eq!(laid.boxes()[0].size.width(), width);
    let (inside, rest) = (width.units() / 64, width.units() % 64);
    assert!(rest > 0);
    let drawn = |x: i32| {
        let damage = damage(&[(x as u32, 0, 1, 80)]);
        let list = paint_tree(&tree, &laid, &damage, &TOKENS).unwrap();
        list.commands().to_vec()
    };
    // Half an em is 8 pixels, and the clip ends on the whole pixel after that.
    let whole = drawn(0);
    let clips: Vec<Fx> = whole
        .iter()
        .filter_map(|command| match command {
            Command::PushClip { rect, .. } => Some(rect.size().width()),
            _ => None,
        })
        .collect();
    assert_eq!(clips, [px(inside + 9); 2]);
    assert_eq!(drawn(inside + 8), whole);
    assert_eq!(drawn(inside + 9), []);
}

#[test]
fn a_box_out_of_preorder_is_refused() {
    let (tree, ids) = filling();
    let [root, a, a1, b] = boxes(ids);
    let out_of_order = layout(&[
        root,
        a,
        b,
        LayoutBox {
            parent: Some(1),
            ..a1
        },
    ]);
    assert_eq!(
        paint(&tree, &out_of_order, &damage(&[(0, 0, 100, 80)])),
        Err(PaintError::Layout(LayoutError::Order))
    );
}

#[test]
fn a_box_of_a_control_that_does_not_exist_is_refused() {
    let (tree, ids) = filling();
    let mut boxes = boxes(ids);
    boxes[3].widget = WidgetId::for_test(99);
    assert_eq!(
        paint(&tree, &layout(&boxes), &damage(&[(0, 0, 100, 80)])),
        Err(PaintError::MissingControl(WidgetId::for_test(99)))
    );
}

#[test]
fn a_control_ends_only_the_groups_it_starts() {
    let (tree, ids) = build([
        Painter::Fill(FILLS[0]),
        Painter::Pops,
        Painter::Nothing,
        Painter::Nothing,
    ]);
    assert_eq!(
        paint(&tree, &layout(&boxes(ids)), &damage(&[(0, 0, 100, 80)])),
        Err(PaintError::List(ListError::UnpairedPopClip))
    );
    let (tree, ids) = build([
        Painter::Fill(FILLS[0]),
        Painter::Nothing,
        Painter::Opens,
        Painter::Nothing,
    ]);
    assert_eq!(
        paint(&tree, &layout(&boxes(ids)), &damage(&[(0, 0, 100, 80)])),
        Err(PaintError::List(ListError::UnclosedClip))
    );
}

/// The group around a control's commands counts toward the limit of the
/// display list: with the root's box alone, the start of the root's group
/// and its 16,383 commands fill the list, and the end of the group is
/// refused.
#[test]
fn the_groups_count_toward_the_limit_of_the_list() {
    let (tree, ids) = build([
        Painter::Many(MAX_COMMANDS - 1),
        Painter::Nothing,
        Painter::Nothing,
        Painter::Nothing,
    ]);
    assert_eq!(
        paint(
            &tree,
            &layout(&boxes(ids)[..1]),
            &damage(&[(0, 0, 100, 80)])
        ),
        Err(PaintError::List(ListError::TooManyCommands))
    );
}

/// A colour that is the value of no colour token makes the pass return a
/// distinct error and no display list; a control that takes its colour
/// from a token beside it does not hide it.
#[test]
fn a_colour_outside_the_table_of_tokens_is_refused() {
    let untokened = Color::opaque(1, 2, 3);
    let (tree, ids) = build([
        Painter::Fill(ColorToken::Background),
        Painter::Literal(untokened),
        Painter::Nothing,
        Painter::Fill(ColorToken::Accent),
    ]);
    assert_eq!(
        paint(&tree, &layout(&boxes(ids)), &damage(&[(0, 0, 100, 80)])),
        Err(PaintError::Untokened(ids[1]))
    );
}

/// A glyph run at a size that is the value of no font size token is
/// refused like a colour outside the table; the sizes of the tokens pass.
/// A layout result does not say that a box is a measured leaf, so a reduced
/// size is refused too.
#[test]
fn a_glyph_run_at_a_size_outside_the_font_size_tokens_is_refused() {
    let glyphs = |size| {
        let (tree, ids) = build([
            Painter::Glyphs(size),
            Painter::Nothing,
            Painter::Nothing,
            Painter::Nothing,
        ]);
        paint(
            &tree,
            &layout(&boxes(ids)[..1]),
            &damage(&[(0, 0, 100, 80)]),
        )
        .map(|_| ids[0])
    };
    let root = glyphs(TOKENS.font_body).unwrap();
    for size in [TOKENS.font_small, TOKENS.font_large] {
        assert_eq!(glyphs(size), Ok(root));
    }
    for size in [
        px(10),
        px(14),
        Fx::from_units(TOKENS.font_body.units() + 1),
        TOKENS.reduced_size(FontSize::Body, Reduction::First),
    ] {
        assert_eq!(glyphs(size), Err(PaintError::Untokened(root)));
    }
}

/// [`on_pixels`] in 1/64 pixel, of a box of 100 × 200 at `rect` in its group
/// and at `at` on the surface with the baseline `baseline`: the left, top,
/// right and bottom edge of the clip and the offset.
fn moved(rect: (i32, i32), at: (i32, i32), baseline: i32) -> ([i32; 4], (i32, i32)) {
    let point = |(x, y): (i32, i32)| Point::new(Fx::from_units(x), Fx::from_units(y));
    let size = Size::new(Fx::from_units(100), Fx::from_units(200)).unwrap();
    let laid = Rect::new(point(rect), size);
    let (clip, offset) = on_pixels(laid, point(at), Fx::from_units(baseline)).unwrap();
    let (left, top) = (clip.origin().x.units(), clip.origin().y.units());
    let edges = [
        left,
        top,
        left + clip.size().width().units(),
        top + clip.size().height().units(),
    ];
    (edges, (offset.x.units(), offset.y.units()))
}

#[test]
fn a_measured_leaf_goes_to_the_nearest_whole_pixels_and_from_the_middle_forward() {
    // On whole pixels nothing moves, and the clip only gets whole pixels.
    assert_eq!(moved((0, 0), (0, 0), 64), ([0, 0, 128, 256], (0, 0)));
    // The baseline at 64 + 31 goes back and the left edge at 33 forward.
    assert_eq!(moved((33, 31), (33, 31), 64), ([64, 0, 192, 256], (64, 0)));
    // From the middle between two pixels, at 32 and at 64 + 32, both go
    // forward.
    assert_eq!(
        moved((32, 32), (32, 32), 64),
        ([64, 64, 192, 320], (64, 64))
    );
    // With the baseline on a whole pixel the box starts at 16 inside one.
    assert_eq!(moved((0, 20), (0, 20), 48), ([0, 0, 128, 256], (0, 16)));
    // The place in the group is apart from the place on the surface.
    assert_eq!(
        moved((1_000, 7), (1_050, 40), 0),
        ([974, 31, 1_102, 287], (974, 31))
    );
}

#[test]
fn a_measured_leaf_left_of_and_above_the_surface_goes_forward_from_the_middle_too() {
    // At −32 the nearest pixels are −64 and 0, and 0 is forward.
    assert_eq!(
        moved((-32, -96), (-32, -96), 64),
        ([0, -64, 128, 192], (0, -64))
    );
    // −33 is nearer to −64.
    assert_eq!(
        moved((-33, -97), (-33, -97), 64),
        ([-64, -128, 64, 128], (-64, -128))
    );
}

/// The check compares values: a literal equal to the value of a token
/// passes, and a table with another value refuses the literal.
#[test]
fn the_check_compares_values_not_where_they_come_from() {
    let (tree, ids) = build([
        Painter::Literal(Color::opaque(0x1F, 0x5F, 0xBF)),
        Painter::Nothing,
        Painter::Nothing,
        Painter::Nothing,
    ]);
    let layout = layout(&boxes(ids)[..1]);
    let whole = damage(&[(0, 0, 100, 80)]);
    let list = paint(&tree, &layout, &whole).unwrap();
    assert_eq!(
        list.commands(),
        filled(rect(0, 0, 100, 80), ColorToken::Accent)
    );
    let other = Tokens {
        accent: Color::opaque(0xC0, 0, 0),
        focus_ring: Color::opaque(0xC0, 0, 0),
        ..TOKENS
    };
    assert_eq!(
        super::paint(&tree, &layout, &whole, &other),
        Err(PaintError::Untokened(ids[0]))
    );
}

/// A control that draws the command it holds.
#[derive(Clone, Debug, PartialEq)]
struct Draws(Command);

/// An application of controls that draw the commands they hold.
struct Kinds;

impl Control<Kinds> for Draws {
    type State = ();

    fn kind(&self) -> Kind {
        Kind::new("draws")
    }

    fn draw(&self, cx: &mut DrawContext<'_, ()>) {
        cx.draw(self.0.clone());
    }
}

impl App for Kinds {
    type Message = ();
    type Control = Draws;
    type Port = TestPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Draws> {
        unreachable!()
    }
}

/// The drawing pass over a tree of one control that draws `command` in a
/// box of 100 by 80 pixels, which gives that control when it passes.
fn painted(command: Command) -> Result<WidgetId, PaintError> {
    let mut tree: Tree<Kinds> = Tree::new();
    tree.rebuild(&View::new(Key::new(0), Draws(command)))
        .unwrap();
    let id = tree.preorder()[0];
    let at = LayoutBox {
        widget: id,
        parent: None,
        rect: rect(0, 0, 100, 80),
        scroll: Point::default(),
        draws: true,
    };
    paint(&tree, &layout(&[at]), &damage(&[(0, 0, 100, 80)])).map(|_| id)
}

/// A command of each kind that has a colour, in `color`; the glyph run
/// is at a size of the tokens.
fn kinds(color: Color) -> [Command; 5] {
    let mut path = Path::new(point(1, 1));
    path.line_to(point(9, 1)).line_to(point(9, 9)).close();
    [
        Command::FillRoundedRect {
            rect: rect(0, 0, 10, 10),
            radius: px(2),
            color,
        },
        Command::FillPath {
            path: path.clone(),
            color,
        },
        Command::StrokePath {
            path,
            width: px(1),
            join: Join::Miter,
            cap: Cap::Butt,
            color,
        },
        Command::Glyphs {
            font: FontId::new(0),
            size: TOKENS.font_body,
            color,
            glyphs: vec![Glyph {
                id: GlyphId::new(3),
                origin: Point::default(),
            }],
        },
        Command::FillRect {
            rect: rect(0, 0, 10, 10),
            color,
        },
    ]
}

/// Each kind of command with a colour passes in the colour of a token and
/// is refused in a colour of no token, the glyph run at a size of the
/// tokens too.
#[test]
fn every_kind_of_command_with_a_colour_is_checked() {
    for command in kinds(TOKENS.accent) {
        assert!(painted(command.clone()).is_ok(), "{command:?}");
    }
    for command in kinds(Color::opaque(1, 2, 3)) {
        let refused = painted(command.clone());
        assert!(
            matches!(refused, Err(PaintError::Untokened(_))),
            "{command:?}: {refused:?}"
        );
    }
}
