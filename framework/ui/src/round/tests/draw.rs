//! The drawing pass of a round: the display list of a surface is compared
//! with that of its latest drawing, and the frame holds the whole list and
//! the region in which the two differ; the first frame and the first after
//! another size, other tokens, another font set or a failed drawing are
//! whole; a rebuilt view, a handler or a key that changes no picture gives
//! no frame; a pending region is drawn together with what changed, and a
//! surface that must have a frame gets one of one pixel; and a drawing pass
//! that fails, also beyond the command limit of the display list, gives no
//! frame and is recorded. Glyphs at a reduced font size are drawn for a
//! measured leaf and refused for every other control.

use kosmo_platform::PixelSize;
use kosmo_render::{Color, Command, DisplayList, ListError, MAX_COMMANDS};
use kosmo_text::{FontSet, Paragraph, SANS, TextStyle};
use kosmo_types::{BufferDesc, DamageRect, Fx, MonoTime, NamedKey, PixelFormat, Point, Rect, Size};

use super::super::*;
use crate::app::{Context, DrawContext, Handling, Message, Out, Phase};
use crate::command::{
    CANCEL_JOB, Command as KeyCommand, DELETE_BACKWARD, INSERT_TEXT, MOVE_LEFT, MOVE_RIGHT,
};
use crate::layout::{Column, Font, Node, Row, Text};
use crate::measure::{Leaf, Measure, MeasureContext, Measured};
use crate::testing::{SURFACE, TestPort, font_set, key_event, press, stamp};
use crate::timer::TimerLabel;
use crate::tokens::{
    Appearance, ColorToken, ContrastMode, FontSize, FontTier, Reduction, Space, TOKENS, Tokens,
};
use crate::tree::{Key, Kind, MAX_DEPTH, MAX_WIDGETS, View};

fn px(pixels: i32) -> Fx {
    Fx::from_pixels(pixels).unwrap()
}

/// A control of the scene: a row, which handles `CancelJob` by counting
/// it in its presentation state; a column, which counts each focus
/// change in its presentation state when it is the region's root; both lay
/// their children out apart while the count is odd; a fixed-size leaf of 4
/// by 4 pixels that fills its box with the colour of a token and, while its
/// count is odd, the mark inside it, handles `MoveLeft` by counting it in its presentation
/// state, `MoveRight` by reading the count only, `DeleteBackward` by
/// taking the count mutably and leaving it as it was, and `InsertText`
/// by requesting a timer due at time zero, labelled 2 for the character
/// `t` and 1 for any other but `d`, which it counts and declines, and
/// counts a due timer labelled 2 while it only reads
/// the count for one labelled 1; a text leaf that draws the
/// text that the layout laid out; a caret, a fixed-size leaf of 4 by 4
/// pixels that handles `MoveLeft` by counting it and requesting a frame, and
/// fills its box in the accent or, while the count is odd, in the colour of
/// errors; a fixed-size leaf that fills its box with a colour given as a
/// value; a fixed-size leaf of 1 by 1 pixel that fills its box a number of
/// times; a leaf that measures a [`Small`] and draws its text; a leaf that
/// measures the first or, while its count is odd, the second of two [`Tint`]s,
/// fills its box with its colour and handles `MoveLeft` as the caret does; or a
/// fixed-size leaf of 4 by 4 pixels or a text leaf that draws a glyph run at
/// a size given as a value.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    Row,
    Column,
    Swatch(ColorToken),
    Label(&'static str),
    Caret,
    Literal(Color),
    Many(usize),
    Measured(Leaf),
    Blinks([Leaf; 2]),
    Glyphs(Fx),
    TextGlyphs(Fx),
}

/// The content of a measured leaf: "Ag" in one line at the font size of the
/// leaf reduced by `step`, and `more` units beyond that.
#[derive(Debug, PartialEq, Eq)]
struct Small {
    step: Reduction,
    more: i32,
}

impl Measure for Small {
    type Boxes = Paragraph;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Paragraph> {
        let reduced = cx.reduced_size(size, self.step).units() + self.more;
        let style = TextStyle::new(SANS, Fx::from_units(reduced)).unwrap();
        let text = cx.fonts().layout("Ag", style, None).unwrap();
        Measured {
            size: Size::new(text.width(), text.height()).unwrap(),
            baseline: text.lines()[0].baseline(),
            boxes: text,
        }
    }
}

/// The content of a measured leaf of 4 by 4 pixels in a colour.
#[derive(Debug, PartialEq, Eq)]
struct Tint(ColorToken);

impl Measure for Tint {
    type Boxes = ColorToken;

    fn measure(&self, _: FontSize, _: &mut MeasureContext<'_>) -> Measured<ColorToken> {
        Measured {
            size: Size::new(px(4), px(4)).unwrap(),
            baseline: Fx::ZERO,
            boxes: self.0,
        }
    }
}

impl Control<Scene> for Part {
    type State = u32;

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Part::Row => "row",
            Part::Column => "column",
            Part::Swatch(_) | Part::Literal(_) | Part::Many(_) => "swatch",
            Part::Label(_) => "label",
            Part::Caret => "caret",
            Part::Measured(_) => "measured",
            Part::Blinks(_) => "blinks",
            Part::Glyphs(_) => "glyphs",
            Part::TextGlyphs(_) => "text-glyphs",
        })
    }

    fn handle(&self, _: Phase, command: &KeyCommand, cx: &mut Context<'_, Scene, u32>) -> Handling {
        match (self, command.id) {
            (Part::Swatch(_), MOVE_LEFT) => *cx.state_mut() += 1,
            (Part::Caret | Part::Blinks(_), MOVE_LEFT) => {
                *cx.state_mut() += 1;
                cx.request_frame();
            }
            (Part::Swatch(_), MOVE_RIGHT) => {
                let _count: u32 = *cx.state();
            }
            (Part::Swatch(_), DELETE_BACKWARD) => {
                let _count: &mut u32 = cx.state_mut();
            }
            (Part::Swatch(_), INSERT_TEXT) if command.text == Some('d') => {
                *cx.state_mut() += 1;
                return Handling::Unhandled;
            }
            (Part::Swatch(_), INSERT_TEXT) => {
                let label = if command.text == Some('t') { 2 } else { 1 };
                cx.timer(MonoTime::ZERO, TimerLabel::new(label));
            }
            (Part::Row, CANCEL_JOB) => *cx.state_mut() += 1,
            _ => return Handling::Unhandled,
        }
        Handling::Handled
    }

    fn focus(&self, _: bool, cx: &mut Context<'_, Scene, u32>) {
        if matches!(self, Part::Column) {
            *cx.state_mut() += 1;
        }
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, Scene, u32>) {
        if label.get() == 2 {
            *cx.state_mut() += 1;
        } else {
            let _count: u32 = *cx.state();
        }
    }

    fn layout(&self, count: &u32) -> Node<'_> {
        match self {
            Part::Row if count % 2 == 1 => Node::Row(Row::new().spacing(Space::M)),
            Part::Row => Node::Row(Row::new()),
            Part::Column if count % 2 == 1 => Node::Column(Column::new().padding(Space::M)),
            Part::Column => Node::Column(Column::new()),
            Part::Swatch(_) | Part::Caret | Part::Literal(_) | Part::Glyphs(_) => {
                Node::Fixed(Size::new(px(4), px(4)).unwrap())
            }
            Part::Label(text) => Node::Text(Text::new(text, Font::Sans, FontSize::Body)),
            Part::TextGlyphs(_) => Node::Text(Text::new("Ag", Font::Sans, FontSize::Body)),
            Part::Many(_) => Node::Fixed(Size::new(px(1), px(1)).unwrap()),
            Part::Measured(leaf) => Node::Measured {
                leaf,
                size: FontSize::Body,
            },
            Part::Blinks([even, odd]) => Node::Measured {
                leaf: if count % 2 == 1 { odd } else { even },
                size: FontSize::Body,
            },
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, u32>) {
        let rect = Rect::new(Point::default(), cx.size());
        match self {
            Part::Row | Part::Column => {}
            Part::Swatch(token) => {
                let color = cx.color(*token);
                cx.draw(Command::FillRect { rect, color });
                if cx.state() % 2 == 1 {
                    let mark = Size::new(px(2), px(2)).unwrap();
                    let color = cx.color(ColorToken::Text);
                    cx.draw(Command::FillRect {
                        rect: Rect::new(Point::new(px(1), px(1)), mark),
                        color,
                    });
                }
            }
            Part::Caret => {
                let color = cx.color(match cx.state() % 2 {
                    0 => ColorToken::Accent,
                    _ => ColorToken::Error,
                });
                cx.draw(Command::FillRect { rect, color });
            }
            Part::Label(_) => {
                if let Some(text) = cx.text() {
                    let color = cx.color(text.color);
                    cx.draw(text.paragraph.run(Point::default(), color).unwrap());
                }
            }
            Part::Literal(color) => cx.draw(Command::FillRect {
                rect,
                color: *color,
            }),
            Part::Many(times) => {
                let color = cx.color(ColorToken::Accent);
                for _ in 0..*times {
                    cx.draw(Command::FillRect { rect, color });
                }
            }
            Part::Measured(_) => {
                if let Some(text) = cx.measured::<Small>() {
                    let color = cx.color(ColorToken::Text);
                    cx.draw(text.run(Point::default(), color).unwrap());
                }
            }
            Part::Blinks(_) => {
                if let Some(token) = cx.measured::<Tint>() {
                    let color = cx.color(*token);
                    cx.draw(Command::FillRect { rect, color });
                }
            }
            Part::Glyphs(size) | Part::TextGlyphs(size) => {
                let color = cx.color(ColorToken::Text);
                cx.draw(Command::Glyphs {
                    font: SANS,
                    size: *size,
                    color,
                    glyphs: Vec::new(),
                });
            }
        }
    }
}

/// The scene: its view, and the view of the second surface if that has one
/// of its own, are those that the test gives.
struct Scene {
    view: View<Part>,
    second: Option<View<Part>>,
}

impl Scene {
    /// The scene whose surfaces all show `view`.
    fn new(view: View<Part>) -> Scene {
        Scene { view, second: None }
    }
}

impl App for Scene {
    type Message = ();
    type Control = Part;
    type Port = TestPort;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Part> {
        self.view.clone()
    }

    fn surface_view(&self, surface: SurfaceId) -> Option<View<Part>> {
        self.second.clone().filter(|_| surface == SECOND)
    }
}

/// The second surface of the tests.
const SECOND: SurfaceId = SurfaceId::new(2);

fn size(width: u32, height: u32) -> PixelSize {
    PixelSize::new(width, height).unwrap()
}

/// A row of a swatch in the accent, which is the focused control, and
/// the label "Ag".
fn swatch_and_label() -> View<Part> {
    colored(ColorToken::Accent)
}

/// The row of [`swatch_and_label`] with the swatch in the colour of `token`.
fn colored(token: ColorToken) -> View<Part> {
    View::new(Key::new(0), Part::Row)
        .region()
        .child(View::new(Key::new(1), Part::Swatch(token)).focused())
        .child(View::new(Key::new(2), Part::Label("Ag")))
}

/// Runs a round with `events` whose layout and drawing passes read
/// `input`, and returns its output.
fn drawn(
    runtime: &mut Runtime<Scene>,
    app: &mut Scene,
    events: Vec<Event>,
    input: LayoutInput<'_>,
) -> Output {
    let mut round = Input::new(MonoTime::ZERO);
    round.events = events;
    runtime.round(app, round).finish_with(app, input)
}

/// Runs a round that rebuilds the view, because the application handled a
/// receipt, and whose layout and drawing passes read `input`.
fn rebuilt(runtime: &mut Runtime<Scene>, app: &mut Scene, input: LayoutInput<'_>) -> Output {
    let mut round = Input::new(MonoTime::ZERO);
    round.receipts = vec![Receipt::Accepted(1)];
    let output = runtime.round(app, round).finish_with(app, input);
    assert_eq!(output.view, ViewPass::Rebuilt);
    output
}

/// The input of the test surface alone at `size`.
fn one(fonts: &mut FontSet, size: PixelSize) -> LayoutInput<'_> {
    LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, size)
}

/// The input of the two surfaces at `first` and `second`.
fn both(fonts: &mut FontSet, first: PixelSize, second: PixelSize) -> LayoutInput<'_> {
    LayoutInput::new(fonts, 0, TOKENS)
        .surface(SURFACE, first)
        .surface(SECOND, second)
}

/// The damage region of a surface of `size` with `rects`.
fn damage(size: PixelSize, rects: &[(u32, u32, u32, u32)]) -> Damage {
    let desc = BufferDesc::new(
        size.width(),
        size.height(),
        size.width() * 4,
        PixelFormat::Rgba8Premul,
    )
    .unwrap();
    let mut damage = Damage::new(desc);
    for &(x, y, width, height) in rects {
        damage.add(x, y, width, height);
    }
    damage
}

/// The surfaces and damage regions of the frames of `output`.
fn regions(output: &Output) -> Vec<(SurfaceId, Vec<DamageRect>)> {
    output
        .frames
        .iter()
        .map(|(surface, _, damage)| (*surface, damage.rects().to_vec()))
        .collect()
}

fn rect(x: u32, y: u32, width: u32, height: u32) -> DamageRect {
    DamageRect::new(x, y, width, height).unwrap()
}

/// The place of the swatch in [`swatch_and_label`], and that of its mark.
const SWATCH: (u32, u32, u32, u32) = (0, 0, 4, 4);
const MARK: (u32, u32, u32, u32) = (1, 1, 2, 2);

/// A frame of `surface` with one rectangle in its region.
fn at(
    surface: SurfaceId,
    (x, y, width, height): (u32, u32, u32, u32),
) -> (SurfaceId, Vec<DamageRect>) {
    (surface, vec![rect(x, y, width, height)])
}

/// The display list of the swatch and the label on `surface`: the group of
/// the row's children, the swatch's group with its fill in the accent, and
/// the label's group with the glyph run of the paragraph that the layout
/// pass laid out with the round's font set, in the colour of text. That group
/// reaches half an em behind the text, on the next whole pixel.
fn expected(runtime: &Runtime<Scene>, surface: SurfaceId) -> Vec<Command> {
    let laid = runtime.layout(surface).unwrap();
    let boxes = laid.boxes();
    let place = |index: usize| Rect::new(boxes[index].position, boxes[index].size);
    let text = boxes[2].text.as_ref().unwrap();
    let em = text.paragraph.style().size();
    assert_eq!(em, TOKENS.font_body);
    let label = place(2);
    let start = label.origin().x.units();
    let end = start + text.paragraph.width().units() + em.units() / 2;
    let end = end + (-end).rem_euclid(Fx::UNITS_PER_PIXEL);
    let reach = Size::new(Fx::from_units(end - start), label.size().height()).unwrap();
    vec![
        Command::PushClip {
            rect: place(0),
            offset: Point::default(),
        },
        Command::PushClip {
            rect: place(1),
            offset: place(1).origin(),
        },
        Command::FillRect {
            rect: Rect::new(Point::default(), place(1).size()),
            color: TOKENS.accent,
        },
        Command::PopClip,
        Command::PushClip {
            rect: Rect::new(label.origin(), reach),
            offset: label.origin(),
        },
        text.paragraph.run(Point::default(), TOKENS.text).unwrap(),
        Command::PopClip,
        Command::PopClip,
    ]
}

fn commands(output: &Output, index: usize) -> &[Command] {
    let list: &DisplayList = &output.frames[index].1;
    list.commands()
}

#[test]
fn a_frame_holds_the_whole_list_and_the_region_that_changed() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let (first, second) = (size(40, 20), size(30, 20));

    // The first frame of each surface is whole, in the order of the
    // surfaces, and its controls draw from the layout of their surface.
    let output = drawn(
        &mut runtime,
        &mut app,
        Vec::new(),
        both(&mut fonts, first, second),
    );
    assert_eq!(
        regions(&output),
        [
            (SURFACE, vec![rect(0, 0, 40, 20)]),
            (SECOND, vec![rect(0, 0, 30, 20)])
        ]
    );
    assert_eq!(commands(&output, 0), expected(&runtime, SURFACE));
    assert_eq!(commands(&output, 1), expected(&runtime, SECOND));
    assert!(output.paint_errors.is_empty());

    // Nothing changed: no frame.
    let output = drawn(
        &mut runtime,
        &mut app,
        Vec::new(),
        both(&mut fonts, first, second),
    );
    assert!(output.frames.is_empty());

    // The swatch counts a command and draws its mark, on both surfaces, since
    // they show the same controls: each frame holds the whole list, and its
    // region is the mark.
    let events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        press(NamedKey::LEFT, stamp(1, 1)),
    ];
    let output = drawn(
        &mut runtime,
        &mut app,
        events,
        both(&mut fonts, first, second),
    );
    assert_eq!(regions(&output), [at(SURFACE, MARK), at(SECOND, MARK)]);
    assert_eq!(
        commands(&output, 0).len(),
        expected(&runtime, SURFACE).len() + 1
    );
    assert_eq!(
        runtime.tree().state(runtime.tree().focused().unwrap()),
        Some(&1)
    );

    // Another size of one surface, which alone is drawn, and whole.
    let wider = size(48, 20);
    let output = drawn(
        &mut runtime,
        &mut app,
        Vec::new(),
        both(&mut fonts, wider, second),
    );
    assert_eq!(regions(&output), [(SURFACE, vec![rect(0, 0, 48, 20)])]);

    // A pending region of a surface is drawn by itself, from the whole list.
    let mut input = both(&mut fonts, wider, second);
    input
        .pending
        .insert(SECOND, damage(second, &[(1, 2, 3, 4)]));
    let output = drawn(&mut runtime, &mut app, Vec::new(), input);
    assert_eq!(regions(&output), [at(SECOND, (1, 2, 3, 4))]);
    assert_eq!(
        commands(&output, 0).len(),
        expected(&runtime, SECOND).len() + 1
    );

    // The view is built again with another colour of the swatch, whose box is
    // drawn; the layout stays, and a surface that the input leaves out has no
    // layout and is not drawn.
    app.view = colored(ColorToken::Error);
    let before = runtime.layout(SECOND).unwrap().clone();
    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SECOND, second);
    let output = rebuilt(&mut runtime, &mut app, input);
    assert_eq!(runtime.layout(SECOND), Some(&before));
    assert_eq!(regions(&output), [at(SECOND, SWATCH)]);
    assert!(commands(&output, 0).contains(&Command::FillRect {
        rect: Rect::new(Point::default(), Size::new(px(4), px(4)).unwrap()),
        color: TOKENS.error,
    }));
}

/// The key lines of the record of `output`.
fn keys(output: &Output) -> Vec<&str> {
    output
        .record
        .lines()
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("key "))
        .collect()
}

/// A surface that has a frame, keeps its size and has no pending region
/// gets no frame from a round with only a key that no control handles:
/// the swatch, the focused control, and the row decline its command, the
/// application does not handle it, so the round rebuilds no view, and the
/// layout tree stays as it was.
#[test]
fn a_key_that_no_control_handles_gives_no_frame() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = size(40, 20);
    let focus_in = Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(1, 1),
    };
    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
    let output = drawn(&mut runtime, &mut app, vec![focus_in], input);
    assert_eq!(regions(&output), [(SURFACE, vec![rect(0, 0, 40, 20)])]);
    let before = runtime.layout(SURFACE).unwrap().clone();

    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
    let events = vec![press(NamedKey::EXECUTE, stamp(1, 1))];
    let output = drawn(&mut runtime, &mut app, events, input);
    let unhandled = keys(&output);
    assert_eq!(unhandled.len(), 1);
    assert!(unhandled[0].ends_with(" unhandled kosmo.EvaluateSelection"));
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(runtime.layout(SURFACE), Some(&before));
    assert!(output.frames.is_empty());
    assert!(output.paint_errors.is_empty());
}

/// Handlers that change no picture give no frame: the row's on a focus
/// change, the swatch's on `MoveRight`, which it handles by reading its
/// count, and the swatch's on `DeleteBackward`, which takes its count
/// mutably and leaves it as it was. The next one that changes the count
/// draws the mark alone.
#[test]
fn a_handler_that_changes_no_picture_gives_no_frame() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = size(40, 20);
    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
    let output = drawn(&mut runtime, &mut app, Vec::new(), input);
    assert_eq!(output.frames.len(), 1);

    let events = vec![
        Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        },
        press(NamedKey::RIGHT, stamp(1, 1)),
    ];
    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
    let output = drawn(&mut runtime, &mut app, events, input);
    let swatch = runtime.tree().focused().unwrap();
    assert!(
        output
            .record
            .lines()
            .iter()
            .any(|line| line.starts_with("focus-in ") && !line.ends_with(" no-region"))
    );
    assert!(keys(&output)[0].ends_with(&format!(" handled kosmo.MoveRight by control {swatch}")));
    assert_eq!(output.view, ViewPass::Skipped);
    assert!(output.frames.is_empty());
    assert!(output.paint_errors.is_empty());

    let events = vec![press(NamedKey::DELETE, stamp(1, 1))];
    let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
    let output = drawn(&mut runtime, &mut app, events, input);
    assert!(keys(&output)[0].ends_with(&format!(
        " handled kosmo.DeleteBackward by control {swatch}"
    )));
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(runtime.tree().state(swatch), Some(&0));
    assert!(output.frames.is_empty());
    assert!(output.paint_errors.is_empty());

    let events = vec![press(NamedKey::LEFT, stamp(1, 1))];
    let output = drawn(&mut runtime, &mut app, events, one(&mut fonts, whole));
    assert_eq!(regions(&output), [at(SURFACE, MARK)]);
}

/// A key press of the character `c` on the test surface.
fn typed(c: char) -> Event {
    Event::Key {
        surface: SURFACE,
        stamp: stamp(1, 1),
        event: key_event(KeyMeaning::Char(c), KeyAction::Press),
    }
}

/// Every kind of handler that changes a picture through its state draws what
/// changed: one that takes its state before one that only reads it in the
/// same round, a control's on a command that bubbles to it, a control's that
/// declines the command after taking its state, a control's due timer and a
/// region's root on a focus change; while a request for a timer and a due
/// timer whose handler only reads its state give no frame.
#[test]
fn every_kind_of_handler_that_changes_the_picture_draws_what_changed() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = size(40, 20);
    let mut run = |runtime: &mut Runtime<Scene>, app: &mut Scene, events: Vec<Event>| {
        let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, whole);
        drawn(runtime, app, events, input)
    };
    let all = [(SURFACE, vec![rect(0, 0, 40, 20)])];
    let mark = [at(SURFACE, MARK)];
    let focus_in = Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(1, 1),
    };
    assert_eq!(regions(&run(&mut runtime, &mut app, vec![focus_in])), all);

    // Two handlers that take their states, the first of which changes it,
    // then one that only reads it.
    let output = run(
        &mut runtime,
        &mut app,
        vec![
            press(NamedKey::LEFT, stamp(1, 1)),
            press(NamedKey::DELETE, stamp(1, 1)),
            press(NamedKey::RIGHT, stamp(1, 1)),
        ],
    );
    assert_eq!(keys(&output).len(), 3);
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(regions(&output), mark);

    // The swatch declines `CancelJob`, and the row counts it and moves the
    // label 8 pixels to the right: the region is around both of its places,
    // from the edge of the swatch on.
    let row = runtime.tree().region().unwrap();
    let output = run(
        &mut runtime,
        &mut app,
        vec![press(NamedKey::CANCEL, stamp(1, 1))],
    );
    assert!(keys(&output)[0].ends_with(&format!(" handled kosmo.CancelJob by control {row}")));
    assert_eq!(output.view, ViewPass::Skipped);
    let label = &runtime.layout(SURFACE).unwrap().boxes()[2];
    assert_eq!(label.position.x, px(12));
    let [(SURFACE, region)] = &regions(&output)[..] else {
        panic!("not one frame: {:?}", regions(&output));
    };
    let [moved] = region[..] else {
        panic!("not one rectangle: {region:?}");
    };
    assert_eq!((moved.x(), moved.y()), (4, 0));
    let right = label.position.x.checked_add(label.size.width()).unwrap();
    assert!(Fx::from_pixels((moved.x() + moved.width()) as i32).unwrap() >= right);

    // The swatch counts `d` and declines it, and nothing else handles it:
    // the mark goes all the same.
    let output = run(&mut runtime, &mut app, vec![typed('d')]);
    assert!(keys(&output)[0].ends_with(" unhandled kosmo.InsertText 'd'"));
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(regions(&output), mark);

    // A due timer whose handler only reads its state gives no frame; one
    // whose handler counts draws the mark.
    for (c, expected) in [('r', vec![]), ('t', mark.to_vec())] {
        let output = run(&mut runtime, &mut app, vec![typed(c)]);
        assert!(output.frames.is_empty());
        let output = run(&mut runtime, &mut app, Vec::new());
        assert!(
            output.record.text().contains("timer due"),
            "{}",
            output.record.text()
        );
        assert_eq!(output.view, ViewPass::Skipped);
        assert_eq!(regions(&output), expected);
    }

    // A region's root that counts a focus change and moves its child by its
    // padding of 8 pixels: the region is the two places of the swatch.
    let mut app = Scene::new(
        View::new(Key::new(0), Part::Column)
            .region()
            .child(View::new(Key::new(1), Part::Swatch(ColorToken::Accent)).focused()),
    );
    let mut runtime = Runtime::new();
    assert_eq!(regions(&run(&mut runtime, &mut app, Vec::new())), all);
    let output = run(&mut runtime, &mut app, vec![focus_in]);
    assert_eq!(output.view, ViewPass::Skipped);
    assert_eq!(
        regions(&output),
        [(SURFACE, vec![rect(0, 0, 4, 4), rect(8, 8, 4, 4)])]
    );
}

/// A view that is built again and draws the same gives no frame, and the
/// next one is compared with it: a new colour of the swatch draws its box.
#[test]
fn a_rebuilt_view_with_the_same_picture_gives_no_frame() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = size(40, 20);
    drawn(&mut runtime, &mut app, Vec::new(), one(&mut fonts, whole));

    let output = rebuilt(&mut runtime, &mut app, one(&mut fonts, whole));
    assert!(output.frames.is_empty());
    assert!(output.paint_errors.is_empty());

    app.view = colored(ColorToken::Error);
    let output = rebuilt(&mut runtime, &mut app, one(&mut fonts, whole));
    assert_eq!(regions(&output), [at(SURFACE, SWATCH)]);
}

/// The frame after a round with other tokens or with another font set is
/// whole, also when the display list is equal to the one before.
#[test]
fn other_tokens_and_another_font_set_draw_the_surface_whole() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = [at(SURFACE, (0, 0, 40, 20))];
    let mut run = |fonts_id: u64, tokens: Tokens| {
        let input = LayoutInput::new(&mut fonts, fonts_id, tokens).surface(SURFACE, size(40, 20));
        drawn(&mut runtime, &mut app, Vec::new(), input)
    };
    let first = run(0, TOKENS);
    assert_eq!(regions(&first), whole);

    // A colour that nothing on the surface uses.
    let tokens = Tokens {
        error: TOKENS.accent,
        ..TOKENS
    };
    assert_ne!(tokens, TOKENS);
    let recolored = run(0, tokens);
    assert_eq!(regions(&recolored), whole);
    assert_eq!(commands(&recolored, 0), commands(&first, 0));
    assert!(run(0, tokens).frames.is_empty());

    let refonted = run(1, tokens);
    assert_eq!(regions(&refonted), whole);
    assert_eq!(commands(&refonted, 0), commands(&first, 0));
    assert!(run(1, tokens).frames.is_empty());
}

/// Of two surfaces with views of their own, only the one whose picture
/// changed has a frame.
#[test]
fn only_the_surface_that_changed_has_a_frame() {
    let mut fonts = font_set();
    let mut app = Scene {
        view: swatch_and_label(),
        second: Some(swatch_and_label()),
    };
    let mut runtime = Runtime::new();
    let (first, second) = (size(40, 20), size(30, 20));
    let output = drawn(
        &mut runtime,
        &mut app,
        Vec::new(),
        both(&mut fonts, first, second),
    );
    assert_eq!(output.frames.len(), 2);

    app.second = Some(colored(ColorToken::Error));
    let output = rebuilt(&mut runtime, &mut app, both(&mut fonts, first, second));
    assert_eq!(regions(&output), [at(SECOND, SWATCH)]);

    app.view = colored(ColorToken::Error);
    let output = rebuilt(&mut runtime, &mut app, both(&mut fonts, first, second));
    assert_eq!(regions(&output), [at(SURFACE, SWATCH)]);
}

/// A caret that changes and asks for a paced frame, as the shell drives it:
/// the round draws nothing until the frame clock ticks, but a region that is
/// pending meanwhile is drawn together with the caret, since the frame holds
/// the caret's new state and the tick finds nothing left to draw. The tick
/// must still have a frame, of one pixel. It is the same when the latest frame is
/// dropped for its bytes, but that the frame of both is whole.
#[test]
fn a_pending_region_is_drawn_together_with_a_change_that_waits_for_a_tick() {
    let mut fonts = font_set();
    let whole = size(40, 20);
    let mut most = None;
    let both = vec![rect(0, 0, 4, 4), rect(30, 10, 2, 2)];
    for region in [both, vec![rect(0, 0, 40, 20)]] {
        let caret = View::new(Key::new(0), Part::Row)
            .region()
            .child(View::new(Key::new(1), Part::Caret).focused());
        let mut app = Scene::new(caret);
        let mut runtime = Runtime::new();
        if let Some(most) = most {
            runtime = runtime.with_layout_byte_limit(most);
        }
        let focus_in = Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        };
        drawn(
            &mut runtime,
            &mut app,
            vec![focus_in],
            one(&mut fonts, whole),
        );
        let drawing = runtime.drawn_bytes();
        assert_eq!(drawing == 0, most.is_some());
        // The next runtime has room for the layout alone.
        most = Some(runtime.layout_reading().bytes - drawing);
        // The round of the shell in which a control asked for a paced frame.
        let mut paced = |runtime: &mut Runtime<Scene>, pending: &[(u32, u32, u32, u32)]| {
            let mut round = Input::new(MonoTime::ZERO);
            round.events = vec![press(NamedKey::LEFT, stamp(1, 1))];
            let mut round = runtime.round(&mut app, round);
            let (surfaces, _) = round.take_frame_requests();
            assert!(surfaces.contains(&SURFACE));
            round.clear_paced_changed();
            let mut input = one(&mut fonts, whole);
            if !pending.is_empty() {
                input.pending.insert(SURFACE, damage(whole, pending));
            }
            round.finish_with(&app, input)
        };
        // Without a pending region the change waits.
        assert!(paced(&mut runtime, &[]).frames.is_empty());
        let output = paced(&mut runtime, &[]);
        assert!(output.frames.is_empty());
        // With one, the round draws both.
        let output = paced(&mut runtime, &[(30, 10, 2, 2)]);
        assert_eq!(regions(&output), [(SURFACE, region)]);

        // The tick: the view is built again, and the surface must have a frame.
        let mut tick = || {
            let mut round = runtime.round(&mut app, Input::new(MonoTime::ZERO));
            round.mark_view_dirty();
            let mut input = one(&mut fonts, whole);
            input.present.insert(SURFACE);
            round.finish_with(&app, input)
        };
        assert_eq!(regions(&tick()), [at(SURFACE, (0, 0, 1, 1))]);
    }
}

/// A leaf that gets other content in the same box is drawn with it: in the round
/// that rebuilds the view, and, when the control took its state and asked for a
/// paced frame, by the tick at the latest. The same holds when the latest frame
/// is dropped for its bytes, and when the layout is, although of what was dropped
/// the box is all that tells the two contents apart.
#[test]
fn a_leaf_with_other_content_in_the_same_box_is_drawn_again() {
    let mut fonts = font_set();
    let whole = size(40, 20);
    let tokens = [
        ColorToken::Accent,
        ColorToken::Error,
        ColorToken::TextSecondary,
    ];
    let [first, second, third] = tokens.map(|token| Leaf::new(Tint(token)));
    let blinks = |leaves: [&Leaf; 2]| {
        let blinks = Part::Blinks(leaves.map(Leaf::clone));
        let blinks = View::new(Key::new(1), blinks).focused();
        View::new(Key::new(0), Part::Row).region().child(blinks)
    };
    let shows = |output: &Output, token| {
        let fills = commands(output, 0)
            .iter()
            .filter_map(|command| match command {
                Command::FillRect { color, .. } => Some(*color),
                _ => None,
            });
        assert_eq!(fills.collect::<Vec<_>>(), [TOKENS.color(token)]);
    };
    // Everything is kept, then the layout alone, then nothing.
    let mut limits = vec![usize::MAX];
    while let Some(most) = limits.pop() {
        let mut app = Scene::new(blinks([&first, &second]));
        let mut runtime = Runtime::new().with_layout_byte_limit(most);
        let focus_in = Event::FocusIn {
            surface: SURFACE,
            stamp: stamp(1, 1),
        };
        let input = one(&mut fonts, whole);
        let output = drawn(&mut runtime, &mut app, vec![focus_in], input);
        shows(&output, tokens[0]);
        if most == usize::MAX {
            let layout = runtime.layout_reading().bytes - runtime.drawn_bytes();
            limits = vec![layout, 0];
        }

        app.view = blinks([&second, &third]);
        let output = rebuilt(&mut runtime, &mut app, one(&mut fonts, whole));
        shows(&output, tokens[1]);
        assert!(
            rebuilt(&mut runtime, &mut app, one(&mut fonts, whole))
                .frames
                .is_empty()
        );

        // The key waits one round when the layout was dropped.
        let mut events = vec![press(NamedKey::LEFT, stamp(1, 1))];
        let is_paced = (0..2).any(|_| {
            let mut round = Input::new(MonoTime::ZERO);
            round.events = std::mem::take(&mut events);
            let mut round = runtime.round(&mut app, round);
            let (surfaces, _) = round.take_frame_requests();
            round.clear_paced_changed();
            let _ = round.finish_with(&app, one(&mut fonts, whole));
            surfaces.contains(&SURFACE)
        });
        assert!(is_paced, "{most}");
        let mut round = runtime.round(&mut app, Input::new(MonoTime::ZERO));
        round.mark_view_dirty();
        let mut input = one(&mut fonts, whole);
        input.present.insert(SURFACE);
        shows(&round.finish_with(&app, input), tokens[2]);
    }
}

#[test]
fn a_drawing_pass_that_fails_gives_no_frame_and_is_recorded() {
    let mut fonts = font_set();
    let untokened = Part::Literal(Color::opaque(1, 2, 3));
    let mut app = Scene::new(
        View::new(Key::new(0), Part::Row)
            .child(View::new(Key::new(1), Part::Swatch(ColorToken::Accent)))
            .child(View::new(Key::new(2), untokened)),
    );
    let mut runtime = Runtime::new();
    // A surface whose frame, 4 bytes per pixel, would exceed the buffer
    // limits is not drawn either.
    let input = both(&mut fonts, size(40, 20), size(8_192, 8_192));
    let output = drawn(&mut runtime, &mut app, Vec::new(), input);
    let literal = runtime.tree().children(runtime.tree().root().unwrap())[1];
    assert!(output.frames.is_empty());
    assert_eq!(
        output.paint_errors,
        [
            (SURFACE, PaintError::Untokened(literal)),
            (SECOND, PaintError::Layout(LayoutError::InputOutOfRange))
        ]
    );
    let painted: Vec<&str> = output
        .record
        .lines()
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("paint "))
        .collect();
    assert_eq!(
        painted,
        [
            format!("paint surface 1 failed untokened control {literal}"),
            "paint surface 2 failed input-out-of-range".to_string(),
        ]
    );
    // The failed surface has no frame to keep, so the next round draws it
    // whole again, though nothing changed.
    let output = drawn(
        &mut runtime,
        &mut app,
        Vec::new(),
        LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size(40, 20)),
    );
    assert_eq!(
        output.paint_errors,
        [(SURFACE, PaintError::Untokened(literal))]
    );
}

/// The first frame after a failed drawing is whole, also when it is equal to
/// the latest frame before the failure.
#[test]
fn the_frame_after_a_failed_drawing_is_whole() {
    let mut fonts = font_set();
    let mut app = Scene::new(swatch_and_label());
    let mut runtime = Runtime::new();
    let whole = size(40, 20);
    let first = drawn(&mut runtime, &mut app, Vec::new(), one(&mut fonts, whole));
    assert_eq!(first.frames.len(), 1);

    let untokened = Part::Literal(Color::opaque(1, 2, 3));
    app.view = View::new(Key::new(0), Part::Row).child(View::new(Key::new(1), untokened));
    let failed = rebuilt(&mut runtime, &mut app, one(&mut fonts, whole));
    assert!(failed.frames.is_empty());
    assert_eq!(failed.paint_errors.len(), 1);

    app.view = swatch_and_label();
    let output = rebuilt(&mut runtime, &mut app, one(&mut fonts, whole));
    assert_eq!(regions(&output), [at(SURFACE, (0, 0, 40, 20))]);
    assert_eq!(commands(&output, 0), commands(&first, 0));
}

/// A measured leaf of a [`Small`] with `step` and `more`.
fn small(step: Reduction, more: i32) -> Part {
    Part::Measured(Leaf::new(Small { step, more }))
}

/// The sizes of the glyph runs in the frames of `output`, in 1/64 pixel.
fn glyph_sizes(output: &Output) -> Vec<i32> {
    output
        .frames
        .iter()
        .flat_map(|(_, list, _)| list.commands())
        .filter_map(|command| match command {
            Command::Glyphs { size, .. } => Some(size.units()),
            _ => None,
        })
        .collect()
}

/// The reduced sizes are those of the table of tokens of the round, here
/// of body text in the standard and in the largest font tier.
#[test]
fn a_measured_leaf_that_draws_glyphs_at_its_reduced_sizes_gives_a_frame() {
    let double = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, FontTier::Double));
    let mut fonts = font_set();
    for (tokens, expected) in [(TOKENS, [737, 594]), (double, [1_475, 1_188])] {
        let mut app = Scene::new(
            View::new(Key::new(0), Part::Row)
                .child(View::new(Key::new(1), small(Reduction::First, 0)))
                .child(View::new(Key::new(2), small(Reduction::Second, 0))),
        );
        let mut runtime = Runtime::new();
        let input = LayoutInput::new(&mut fonts, 0, tokens).surface(SURFACE, size(120, 40));
        let output = drawn(&mut runtime, &mut app, Vec::new(), input);
        assert!(output.paint_errors.is_empty());
        assert_eq!(regions(&output), [(SURFACE, vec![rect(0, 0, 120, 40)])]);
        assert_eq!(glyph_sizes(&output), expected);
    }
}

/// Beside a measured leaf that draws glyphs of 737 units, a fixed-size leaf
/// and a text leaf draw glyphs at the font size of body text, and each is
/// refused at 737 units: what a control can draw comes from its own box.
#[test]
fn a_control_that_is_no_measured_leaf_is_refused_at_a_reduced_size() {
    let mut fonts = font_set();
    let mut frame = |part: Part| {
        let mut app = Scene::new(
            View::new(Key::new(0), Part::Row)
                .child(View::new(Key::new(1), small(Reduction::First, 0)))
                .child(View::new(Key::new(2), part)),
        );
        let mut runtime = Runtime::new();
        let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size(120, 40));
        let output = drawn(&mut runtime, &mut app, Vec::new(), input);
        let control = runtime.tree().children(runtime.tree().root().unwrap())[1];
        (output, control)
    };
    for part in [Part::Glyphs as fn(Fx) -> Part, Part::TextGlyphs] {
        let (output, _) = frame(part(TOKENS.font_body));
        assert!(output.paint_errors.is_empty());
        assert_eq!(glyph_sizes(&output), [737, 1_024]);

        let (output, control) = frame(part(Fx::from_units(737)));
        assert!(output.frames.is_empty());
        assert_eq!(
            output.paint_errors,
            [(SURFACE, PaintError::Untokened(control))]
        );
    }
}

/// One unit less and one unit more than a reduced size are sizes of no
/// token, which a measured leaf cannot draw either.
#[test]
fn a_measured_leaf_is_refused_at_a_size_of_no_token() {
    let mut fonts = font_set();
    for more in [-1, 1] {
        let mut app = Scene::new(View::new(Key::new(0), small(Reduction::First, more)));
        let mut runtime = Runtime::new();
        let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size(120, 40));
        let output = drawn(&mut runtime, &mut app, Vec::new(), input);
        let leaf = runtime.tree().root().unwrap();
        assert!(output.frames.is_empty(), "{more}");
        assert_eq!(
            output.paint_errors,
            [(SURFACE, PaintError::Untokened(leaf))],
            "{more}"
        );
    }
}

/// The command count of a frame: in a layout of the layout pass only
/// leaves draw, so 56 chains of 63 levels below a row, 3,529 controls and
/// 64 deep, hold 56 leaves that draw and 3,473 boxes with a child, the row
/// and 62 columns in each chain. Each leaf that draws its rectangle `times`
/// times adds `times` commands and a group of 2, and each box with a child a
/// group of 2: 56 × 168 + 2 × 3,473 = 16,354 commands for 166 rectangles,
/// within the limit, and 56 × 169 + 2 × 3,473 = 16,410 for 167, beyond it,
/// which gives no frame and is recorded.
#[test]
fn a_frame_beyond_the_command_limit_gives_no_frame_and_is_recorded() {
    let chains = |times: usize| {
        let mut row = View::new(Key::new(0), Part::Row);
        for chain in 0..56 {
            // The leaf and 61 columns, below the chain's first column.
            let mut node = View::new(Key::new(0), Part::Many(times));
            for _ in 0..61 {
                node = View::new(Key::new(0), Part::Column).child(node);
            }
            row.push(View::new(Key::new(chain), Part::Column).child(node));
        }
        row
    };
    let frame = |times: usize| {
        let mut fonts = font_set();
        let mut app = Scene::new(chains(times));
        let mut runtime = Runtime::new();
        let input = LayoutInput::new(&mut fonts, 0, TOKENS).surface(SURFACE, size(64, 8));
        let output = drawn(&mut runtime, &mut app, Vec::new(), input);
        assert_eq!(runtime.tree().len(), 3_529);
        assert!(runtime.tree().len() <= MAX_WIDGETS);
        let depth = runtime.layout(SURFACE).unwrap().boxes().iter().fold(
            Vec::new(),
            |mut depths: Vec<usize>, laid| {
                depths.push(laid.parent.map_or(1, |parent| depths[parent] + 1));
                depths
            },
        );
        assert_eq!(depth.iter().max(), Some(&MAX_DEPTH));
        output
    };
    let within = frame(166);
    assert_eq!(within.frames.len(), 1);
    assert_eq!(commands(&within, 0).len(), 56 * 168 + 2 * 3_473);
    assert!(commands(&within, 0).len() <= MAX_COMMANDS);

    // One rectangle more in each of the 56 leaves exceeds the limit.
    assert!(commands(&within, 0).len() + 56 > MAX_COMMANDS);
    let beyond = frame(167);
    assert!(beyond.frames.is_empty());
    assert_eq!(
        beyond.paint_errors,
        [(SURFACE, PaintError::List(ListError::TooManyCommands))]
    );
    assert!(
        beyond
            .record
            .lines()
            .contains(&"paint surface 1 failed too-many-commands".to_string())
    );
}
