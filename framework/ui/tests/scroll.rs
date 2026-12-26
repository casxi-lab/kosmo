//! Scrolling and hit testing: a vertical scroll container of 100 × 50
//! pixels over a column of six rows of 100 × 20 pixels brings the offset
//! that its control requests into the range of its content, from 0 to 70
//! pixels, and hit testing on the layout result finds the row under a
//! point of the viewport, both after the layout function and after the
//! layout pass of rounds in which a bound command moves the request. In two
//! containers around a leaf, content breaks its lines at the width of a
//! container that wraps, and a place that the user moves to comes into view.

mod support;

use kosmo_platform::PixelSize;
use kosmo_render::Command;
use kosmo_text::FontSet;
use kosmo_types::{Fx, MonoTime, Point, Rect, Size};
use kosmo_ui::{
    App, Axis, Binding, ColorToken, Column, CommandId, Constraint, Context, Control, DrawContext,
    Event, Font, FontSize, Handling, Input, Key, Kind, LayoutInput, LayoutTree, Leaf,
    MAX_LAYOUT_INPUT, Measure, MeasureContext, Measured, Message, Mods, Node, Out, Output, Phase,
    Reveal, Row, Runtime, Scroll, SurfaceId, TOKENS, Text, Trigger, View, ViewPass, WidgetId,
    hit_test, layout,
};
use support::layout::{Checked, NoJobs, failed, font_set};
use support::{SURFACE, char_press, focus_in, stamp};

/// A command of the tests that moves a scroll container 30 pixels down.
const SCROLL_DOWN: CommandId = CommandId::new("test", "ScrollDown", true);

/// A command of the tests that moves a scroll container 500 pixels down.
const SCROLL_FAR: CommandId = CommandId::new("test", "ScrollFar", false);

/// The binding table of the container that scrolls by commands: `j` moves
/// it down by 30 pixels and `f` by 500.
const BINDINGS: &[Binding] = &[
    Binding {
        trigger: Trigger::Char('j'),
        mods: Mods::NONE,
        command: SCROLL_DOWN,
    },
    Binding {
        trigger: Trigger::Char('f'),
        mods: Mods::NONE,
        command: SCROLL_FAR,
    },
];

const fn px(pixels: i32) -> Fx {
    Fx::from_units(pixels * 64)
}

/// A control of the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    /// A vertical scroll container that asks for the offset of its value.
    Asks(Fx),
    /// A vertical scroll container that asks for the offset of its
    /// presentation state, which its bound commands move down and to which
    /// it writes back the offset that the layout pass gives it.
    Scrolls,
    /// A column.
    Column,
    /// A row.
    Row,
    /// A row of 100 × 20 pixels, which fills its box with the accent colour
    /// when it is true, for an even key, and with the background colour
    /// otherwise.
    Line(bool),
    /// A scroll container along this axis, which wraps when the second value is
    /// set. It takes the offset of a place in its content into its presentation
    /// state.
    Window(Axis, bool),
    /// This text.
    Words(&'static str),
    /// A leaf with a [`Sheet`].
    Sheet(Leaf),
}

/// Content of 300 × 400 pixels, or as wide as its lines can be when that is
/// more, in which the user moved to a place, unless there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sheet(Option<Reveal>);

impl Measure for Sheet {
    type Boxes = ();

    #[allow(
        clippy::expect_used,
        reason = "the width is at most the largest layout input"
    )]
    fn measure(&self, _: FontSize, cx: &mut MeasureContext<'_>) -> Measured<()> {
        // Beside a row of 100 pixels there is as much less.
        assert!(cx.max_width() >= Fx::from_units(MAX_LAYOUT_INPUT.units() - 100 * 64));
        Measured {
            size: Size::new(cx.wrap_width().max(px(300)), px(400)).expect("a sheet has a size"),
            baseline: Fx::ZERO,
            boxes: (),
        }
    }

    fn reveal(&self, (): &()) -> Option<Reveal> {
        self.0
    }
}

impl Control<Rows> for Piece {
    type State = Fx;

    fn kind(&self) -> Kind {
        Kind::new(match self {
            Piece::Asks(_) | Piece::Scrolls => "scroll",
            Piece::Column => "column",
            Piece::Row => "row",
            Piece::Line(_) => "line",
            Piece::Window(..) => "window",
            Piece::Words(_) => "words",
            Piece::Sheet(_) => "sheet",
        })
    }

    fn bindings(&self) -> &'static [Binding] {
        match self {
            Piece::Scrolls => BINDINGS,
            _ => &[],
        }
    }

    fn handle(
        &self,
        _: Phase,
        command: &kosmo_ui::Command,
        cx: &mut Context<'_, Rows, Fx>,
    ) -> Handling {
        let step = match (self, command.id) {
            (Piece::Scrolls, SCROLL_DOWN) => px(30),
            (Piece::Scrolls, SCROLL_FAR) => px(500),
            _ => return Handling::Unhandled,
        };
        match cx.state().checked_add(step) {
            Some(request) => {
                *cx.state_mut() = request;
                Handling::Handled
            }
            None => Handling::Unhandled,
        }
    }

    #[allow(
        clippy::expect_used,
        reason = "the size of a row is a small, positive constant"
    )]
    fn layout(&self, request: &Fx) -> Node<'_> {
        match self {
            Piece::Asks(asked) => Node::Scroll(Scroll::new(Axis::Y, *asked)),
            Piece::Scrolls => Node::Scroll(Scroll::new(Axis::Y, *request)),
            Piece::Column => Node::Column(Column::new()),
            Piece::Row => Node::Row(Row::new()),
            Piece::Line(_) => Node::Fixed(Size::new(px(100), px(20)).expect("a row has a size")),
            Piece::Window(axis, wraps) => {
                let scroll = Scroll::new(*axis, *request);
                Node::Scroll(if *wraps { scroll.wrapping() } else { scroll })
            }
            Piece::Words(text) => Node::Text(Text::new(text, Font::Sans, FontSize::Body)),
            Piece::Sheet(leaf) => Node::Measured {
                leaf,
                size: FontSize::Body,
            },
        }
    }

    fn reveal(&self, offset: Fx, request: &mut Fx) {
        if let Piece::Window(..) = self {
            *request = offset;
        }
    }

    fn scrolled(&self, offset: Fx, request: &mut Fx) {
        if let Piece::Scrolls = self {
            *request = offset;
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, Fx>) {
        if let Piece::Line(even) = self {
            let token = if *even {
                ColorToken::Accent
            } else {
                ColorToken::Background
            };
            let rect = Rect::new(Point::default(), cx.size());
            let color = cx.color(token);
            cx.draw(Command::FillRect { rect, color });
        }
    }
}

/// The application whose view is the scroll container over the rows, with
/// another view for a second surface, if any.
struct Rows {
    view: View<Piece>,
    other: Option<View<Piece>>,
}

impl App for Rows {
    type Message = ();
    type Control = Piece;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<Piece> {
        self.view.clone()
    }

    fn surface_view(&self, surface: SurfaceId) -> Option<View<Piece>> {
        self.other.clone().filter(|_| surface != SURFACE)
    }
}

/// The view of `scroll` over a column of six rows with the keys 0 to 5.
fn rows(scroll: View<Piece>) -> View<Piece> {
    let mut column = View::new(Key::new(0), Piece::Column);
    for key in 0..6 {
        column.push(View::new(Key::new(key), Piece::Line(key % 2 == 0)));
    }
    scroll.child(column)
}

/// The identities of the scroll container, the column and the six rows.
struct Ids {
    scroll: WidgetId,
    column: WidgetId,
    rows: Vec<WidgetId>,
}

impl Ids {
    fn of(runtime: &Runtime<Rows>) -> Checked<Ids> {
        let tree = runtime.tree();
        let scroll = tree.root().ok_or("no tree")?;
        let column = *tree.children(scroll).first().ok_or("no column")?;
        let rows = tree.children(column).to_vec();
        Ok(Ids {
            scroll,
            column,
            rows,
        })
    }

    /// The path of hit testing to the row `row`.
    fn path(&self, row: usize) -> Option<Vec<WidgetId>> {
        Some(vec![self.scroll, self.column, self.rows[row]])
    }
}

/// The rows below a scroll container that asks for `request` pixels, laid
/// out by the layout function under the tight constraint of 100 ×
/// `height` pixels, with the identities of their controls.
fn laid_out(request: i32, height: i32) -> Checked<(LayoutTree, Ids)> {
    let mut app = Rows {
        view: rows(View::new(Key::new(0), Piece::Asks(px(request)))),
        other: None,
    };
    let mut runtime = Runtime::new();
    let output = runtime
        .round(&mut app, Input::new(MonoTime::ZERO))
        .finish(&app);
    if output.view != ViewPass::Rebuilt {
        return Err(format!("the view was not applied: {:?}", output.view));
    }
    let size = Size::new(px(100), px(height)).ok_or("no size")?;
    let laid = layout(
        runtime.tree(),
        Constraint::tight(size),
        &TOKENS,
        &mut font_set()?,
    )
    .map_err(failed)?;
    Ok((laid, Ids::of(&runtime)?))
}

/// What hit testing finds at (`x`, `y`) in `laid`.
fn hit(laid: &LayoutTree, x: i32, y: i32) -> Checked<Option<Vec<WidgetId>>> {
    hit_test(&laid.result().map_err(failed)?, Point::new(px(x), px(y))).map_err(failed)
}

/// The scroll offset of the scroll container of `laid`.
fn offset(laid: &LayoutTree) -> Option<Point> {
    laid.boxes().first().map(|scroll| scroll.scroll)
}

/// The offset of `pixels` along `y`.
fn down(pixels: i32) -> Option<Point> {
    Some(Point::new(Fx::ZERO, px(pixels)))
}

#[test]
fn after_a_request_within_the_range_points_of_the_viewport_hit_the_rows_under_them() -> Checked {
    let (laid, ids) = laid_out(30, 50)?;
    assert_eq!(offset(&laid), down(30));
    // 5 pixels into the viewport is 35 pixels into the content, row 1, and
    // 45 pixels is 75, row 3.
    assert_eq!(hit(&laid, 10, 5)?, ids.path(1));
    assert_eq!(hit(&laid, 10, 45)?, ids.path(3));
    Ok(())
}

#[test]
fn a_request_beyond_the_range_scrolls_to_its_end_where_points_hit_the_last_rows() -> Checked {
    let (laid, ids) = laid_out(500, 50)?;
    // The content of 120 pixels in a viewport of 50 ends at 70.
    assert_eq!(offset(&laid), down(70));
    assert_eq!(hit(&laid, 10, 45)?, ids.path(5));
    assert_eq!(hit(&laid, 10, 0)?, ids.path(3));
    Ok(())
}

#[test]
fn a_negative_request_scrolls_to_the_start() -> Checked {
    let (laid, ids) = laid_out(-30, 50)?;
    assert_eq!(offset(&laid), down(0));
    assert_eq!(hit(&laid, 10, 5)?, ids.path(0));
    Ok(())
}

#[test]
fn content_that_fits_its_viewport_does_not_scroll() -> Checked {
    for request in [30, 500, -30] {
        let (laid, ids) = laid_out(request, 200)?;
        assert_eq!(offset(&laid), down(0));
        assert_eq!(hit(&laid, 10, 5)?, ids.path(0));
    }
    Ok(())
}

#[test]
fn a_point_below_the_viewport_hits_no_row() -> Checked {
    let (laid, ids) = laid_out(30, 50)?;
    // The bottom edge of the viewport is outside it, and the row below
    // it is clipped, while the last line of pixels inside it hits.
    assert_eq!(hit(&laid, 10, 50)?, None);
    assert_eq!(hit(&laid, 10, 49)?, ids.path(3));
    Ok(())
}

/// Runs a round with `events` that lays out and draws the test surface of
/// 100 × 50 pixels with `fonts`, and returns its output.
fn round(
    runtime: &mut Runtime<Rows>,
    app: &mut Rows,
    fonts: &mut FontSet,
    events: Vec<Event>,
) -> Checked<Output> {
    let mut input = Input::new(MonoTime::ZERO);
    input.events = events;
    let size = PixelSize::new(100, 50).ok_or("no size")?;
    let layout = LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, size);
    let output = runtime.round(app, input).finish_with(app, layout);
    if !output.paint_errors.is_empty() {
        return Err(format!("{:?}", output.paint_errors));
    }
    Ok(output)
}

#[test]
fn bound_commands_scroll_in_rounds_and_hit_testing_reads_the_layout_of_the_round() -> Checked {
    // The press of `j` asks for 30 pixels, and the press of `f` for 500.
    for (key, request, end, points) in [
        ('j', 30, 30, [(5, 1), (45, 3)]),
        ('f', 500, 70, [(45, 5), (0, 3)]),
    ] {
        let mut fonts = font_set()?;
        let mut app = Rows {
            view: rows(View::new(Key::new(0), Piece::Scrolls).focused()),
            other: None,
        };
        let mut runtime = Runtime::new();
        round(
            &mut runtime,
            &mut app,
            &mut fonts,
            vec![focus_in(stamp(1, 1))],
        )?;
        let output = round(
            &mut runtime,
            &mut app,
            &mut fonts,
            vec![char_press(key, stamp(1, 1))],
        )?;
        let ids = Ids::of(&runtime)?;
        assert!(output.record.text().contains(&format!(
            "handled test.{} by control {}",
            if key == 'j' {
                "ScrollDown"
            } else {
                "ScrollFar"
            },
            ids.scroll
        )));
        // The round laid the rows out with the request, wrote the offset
        // back and drew the surface once.
        let kept = runtime.layout(SURFACE).unwrap();
        assert_eq!(offset(kept), down(end));
        assert_eq!(runtime.tree().state(ids.scroll), Some(&px(end)));
        assert_eq!(output.frames.len(), 1);
        // The layout of the round is that of the layout function for the
        // request, and hit testing finds the same rows in both.
        let (direct, direct_ids) = laid_out(request, 50)?;
        assert_eq!(kept.text(), direct.text());
        for (y, row) in points {
            assert_eq!(hit(kept, 10, y)?, ids.path(row));
            assert_eq!(hit(&direct, 10, y)?, direct_ids.path(row));
        }
        // Another press of `f` asks for 500 pixels beyond the request
        // written back, which stays at the end of the range.
        round(
            &mut runtime,
            &mut app,
            &mut fonts,
            vec![char_press('f', stamp(1, 1))],
        )?;
        assert_eq!(offset(runtime.layout(SURFACE).unwrap()), down(70));
        assert_eq!(runtime.tree().state(ids.scroll), Some(&px(70)));
        // A round in which nothing changed writes the same offset back
        // through `Control::scrolled` and draws nothing.
        let idle = round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
        assert!(idle.frames.is_empty());
        assert_eq!(runtime.tree().state(ids.scroll), Some(&px(70)));
    }
    Ok(())
}

/// The view of `content` in a container along `x`, which wraps when `wraps` is
/// set, in one along `y`.
fn in_windows(wraps: bool, content: Piece) -> View<Piece> {
    let content = View::new(Key::new(0), content);
    let across = View::new(Key::new(0), Piece::Window(Axis::X, wraps)).child(content);
    View::new(Key::new(0), Piece::Window(Axis::Y, false)).child(across)
}

#[test]
fn content_breaks_its_lines_at_the_width_of_a_container_that_wraps() -> Checked {
    let mut fonts = font_set()?;
    let mut size_of = |wraps, content| -> Checked<Size> {
        let mut app = Rows {
            view: in_windows(wraps, content),
            other: None,
        };
        let mut runtime = Runtime::new();
        round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
        let laid = runtime.layout(SURFACE).ok_or("no layout")?;
        Ok(laid.boxes().last().ok_or("no content")?.size)
    };
    let words = || Piece::Words("a text of a few short words that needs some lines");
    let line = size_of(false, words())?;
    let lines = size_of(true, words())?;
    assert!(line.width() > px(300), "{line:?}");
    assert!(lines.width() <= px(100), "{lines:?}");
    assert!(
        lines.height().units() >= 4 * line.height().units(),
        "{lines:?}"
    );

    // A leaf can be wider than the container also in one that wraps, but knows
    // how wide its lines should be.
    let sheet = || Piece::Sheet(Leaf::new(Sheet(None)));
    assert_eq!(size_of(false, sheet())?.width(), MAX_LAYOUT_INPUT);
    assert_eq!(size_of(true, sheet())?.width(), px(300));
    Ok(())
}

#[test]
fn a_place_in_a_leaf_comes_into_view_once_for_each_move() -> Checked {
    let place = |x: i32, y: i32, width: i32, height: i32, turn| {
        let size = Size::new(px(width), px(height)).ok_or("no size")?;
        let rect = Rect::new(Point::new(Fx::from_units(x), Fx::from_units(y)), size);
        Checked::Ok(Some(Reveal { rect, turn }))
    };
    let mut fonts = font_set()?;
    let mut app = Rows {
        view: in_windows(true, Piece::Sheet(Leaf::new(Sheet(None)))),
        other: None,
    };
    let mut runtime = Runtime::new();
    round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
    // The window shows 100 × 50 pixels.
    for (place, offsets) in [
        // To the right and below: just as far as needed.
        (place(150 * 64, 200 * 64, 20, 10, 1)?, (70, 200 + 10 - 50)),
        // The same move again, now to a place elsewhere.
        (place(0, 0, 20, 10, 1)?, (70, 160)),
        // To the left, in view along `y`.
        (place(60 * 64, 165 * 64, 10, 10, 2)?, (60, 160)),
        // Longer than the window: its start is in view.
        (place(100 * 64, 300 * 64, 150, 80, 3)?, (100, 300)),
        // Between two pixels, all of it is in view at a whole offset.
        (place(10 * 64 + 32, 32, 20, 10, 4)?, (10, 0)),
        // No place: everything stays.
        (None, (10, 0)),
    ] {
        app.view = in_windows(true, Piece::Sheet(Leaf::new(Sheet(place))));
        runtime.mark_view_dirty();
        round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
        let laid = runtime.layout(SURFACE).ok_or("no layout")?;
        let [down, across, _] = laid.boxes() else {
            return Err("three boxes".into());
        };
        let found = (across.scroll.x, down.scroll.y);
        assert_eq!(found, (px(offsets.0), px(offsets.1)), "{place:?}");
    }

    // The surface is lost, so a round lays nothing out, and there is a new one:
    // the containers stay where they are, not where the place of the last move
    // would be in view.
    let offsets = |runtime: &Runtime<Rows>, surface| {
        let laid = runtime.layout(surface)?;
        let [down, across, _] = laid.boxes() else {
            return None;
        };
        Some((across.scroll.x, down.scroll.y))
    };
    for place in [
        place(150 * 64, 200 * 64, 20, 10, 5)?,
        place(0, 0, 20, 10, 5)?,
    ] {
        app.view = in_windows(true, Piece::Sheet(Leaf::new(Sheet(place))));
        runtime.mark_view_dirty();
        round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
        assert_eq!(offsets(&runtime, SURFACE), Some((px(70), px(160))));
    }
    let nothing = LayoutInput::new(&mut fonts, 0, TOKENS);
    let input = Input::new(MonoTime::ZERO);
    let _ = runtime.round(&mut app, input).finish_with(&app, nothing);
    assert_eq!(offsets(&runtime, SURFACE), None);
    round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
    assert_eq!(offsets(&runtime, SURFACE), Some((px(70), px(160))));

    // A second surface has a tree of its own, whose controls have the numbers
    // of those of the first one. Both users make their first move.
    let other = SurfaceId::new(2);
    let sheet = |place| in_windows(true, Piece::Sheet(Leaf::new(Sheet(place))));
    let mut app = Rows {
        view: sheet(place(150 * 64, 200 * 64, 20, 10, 1)?),
        other: Some(sheet(place(100 * 64, 300 * 64, 20, 10, 1)?)),
    };
    let mut runtime = Runtime::new();
    let size = PixelSize::new(100, 50).ok_or("no size")?;
    let layout = LayoutInput::new(&mut fonts, 0, TOKENS);
    let layout = layout.surface(SURFACE, size).surface(other, size);
    let input = Input::new(MonoTime::ZERO);
    let _ = runtime.round(&mut app, input).finish_with(&app, layout);
    assert_eq!(offsets(&runtime, SURFACE), Some((px(70), px(160))));
    assert_eq!(offsets(&runtime, other), Some((px(20), px(260))));

    // A surface that closed is forgotten: the first move of one with the same
    // number that opens later comes into view.
    let closed = vec![Event::SurfaceClosed { surface: other }];
    round(&mut runtime, &mut app, &mut fonts, closed)?;
    assert!(runtime.surface_tree(other).is_none());
    let layout = LayoutInput::new(&mut fonts, 0, TOKENS);
    let layout = layout.surface(SURFACE, size).surface(other, size);
    let input = Input::new(MonoTime::ZERO);
    let _ = runtime.round(&mut app, input).finish_with(&app, layout);
    assert_eq!(offsets(&runtime, other), Some((px(20), px(260))));
    Ok(())
}

/// The leaf stands below and to the right of other content, in both containers
/// or in the inner one alone.
#[test]
fn a_place_in_a_leaf_behind_other_content_comes_into_view() -> Checked {
    let mut fonts = font_set()?;
    let size = Size::new(px(20), px(10)).ok_or("no size")?;
    let rect = Rect::new(Point::new(px(150), px(200)), size);
    let leaf = Piece::Sheet(Leaf::new(Sheet(Some(Reveal { rect, turn: 1 }))));
    // A row of 100 × 20 pixels in front of `content`.
    let behind = |piece, content: View<Piece>| {
        let line = View::new(Key::new(1), Piece::Line(true));
        View::new(Key::new(0), piece).child(line).child(content)
    };
    let window = |axis, content| View::new(Key::new(0), Piece::Window(axis, true)).child(content);
    let sheet = || View::new(Key::new(0), leaf.clone());
    let across = window(Axis::X, behind(Piece::Row, sheet()));
    for (view, x) in [
        (
            window(Axis::Y, behind(Piece::Column, window(Axis::X, sheet()))),
            70,
        ),
        (window(Axis::Y, behind(Piece::Column, across)), 170),
    ] {
        let mut app = Rows { view, other: None };
        let mut runtime = Runtime::new();
        round(&mut runtime, &mut app, &mut fonts, Vec::new())?;
        let laid = runtime.layout(SURFACE).ok_or("no layout")?;
        let offsets: Vec<Point> = laid.boxes().iter().map(|laid| laid.scroll).collect();
        let x = offsets
            .iter()
            .any(|offset| *offset == Point::new(px(x), Fx::ZERO));
        assert!(x, "{offsets:?}");
        assert_eq!(offsets[0], Point::new(Fx::ZERO, px(20 + 200 + 10 - 50)));
    }
    Ok(())
}
