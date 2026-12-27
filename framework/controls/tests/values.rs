//! What the values of the controls do in a round, beyond the scenes of the
//! goldens: the spacing and padding of a stack, or none, place its children,
//! the font, font size and colour of a label lay its text out and draw it, and
//! the reason of a disabled command adds lines to its menu row and its palette
//! option.

mod support;

use kosmo_controls::{
    Button, FixedBox, Flex, Grid, GroupBox, Label, List, ListItem, Menu, MenuRow, PaletteList,
    PaletteOption, ProgressIndicator, ScrollView, Separator, Stack,
};
use kosmo_render::{Color, Command, Path, PathElement};
use kosmo_text::{FontSet, Paragraph};
use kosmo_types::{Fx, Point, Size};
use kosmo_ui::{
    Appearance, Axis, ColorToken, CommandState, ContrastMode, EVALUATE_SELECTION, Font, FontSize,
    FontTier, HeightSpec, Overflow, REDO, SizeToken, Space, TOKENS, Tokens, TreeBox, UNDO, View,
    WidgetId, hit_test,
};
use support::{
    Checked, HEIGHT, Piece, Ran, WIDTH, failed, font_set, menu_row_view, node, palette_option_view,
};

/// The labels "1+2" and "= 3" in `stack`.
fn two_labels(stack: Stack) -> View<Piece> {
    node(0, Piece::Stack(stack))
        .child(node(0, Piece::Label(Label::new("1+2"))))
        .child(node(1, Piece::Label(Label::new("= 3"))))
}

#[test]
fn a_stack_places_its_children_with_its_spacing_and_padding() -> Checked {
    // `Space::M` is 8 pixels, 512 units, and `Space::S` 4 pixels, 256
    // units; a label in Fira Sans at `FontSize::Body` is 1,229 units high.
    let mut fonts = font_set()?;
    let column = Stack::column().spacing(Space::S).padding(Space::M);
    let (ran, _) = Ran::first(two_labels(column), WIDTH, HEIGHT, Vec::new(), &mut fonts)?;
    let boxes = ran.laid()?.boxes();
    assert_eq!(
        boxes[1].position,
        Point::new(Fx::from_units(512), Fx::from_units(512))
    );
    assert_eq!(boxes[2].position.y, Fx::from_units(512 + 1_229 + 256));
    let row = Stack::row().padding(Space::M);
    let (ran, _) = Ran::first(two_labels(row), WIDTH, HEIGHT, Vec::new(), &mut fonts)?;
    assert_eq!(
        ran.laid()?.boxes()[1].position,
        Point::new(Fx::from_units(512), Fx::from_units(512))
    );
    Ok(())
}

/// `label` under a row, where it takes its own size, laid out and drawn by
/// the first round of a new runtime with `fonts`: the size of its box and
/// the colours of the glyph commands of the round's one frame.
fn in_a_row(label: Label, fonts: &mut FontSet) -> Checked<(Size, Vec<Color>)> {
    let view = node(0, Piece::Stack(Stack::row())).child(node(0, Piece::Label(label)));
    let (ran, output) = Ran::first(view, WIDTH, HEIGHT, Vec::new(), fonts)?;
    let size = ran.laid()?.boxes().get(1).ok_or("no label")?.size;
    let [(_, frame, _)] = output.frames.as_slice() else {
        return Err(format!("not one frame: {:?}", output.record.lines()));
    };
    let colors = frame
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Glyphs { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    Ok((size, colors))
}

#[test]
fn a_label_lays_out_and_draws_in_its_font_size_and_colour() -> Checked {
    let mut fonts = font_set()?;
    let styled = Label::new("1+2 = 3")
        .font(Font::Mono)
        .size(FontSize::Large)
        .color(ColorToken::Accent);
    let (size, colors) = in_a_row(styled, &mut fonts)?;
    assert_eq!(colors, [TOKENS.color(ColorToken::Accent)]);
    // The font and the font size each change the box: the label in Fira
    // Mono at `FontSize::Body` is as high as the default and narrower than
    // the styled one, and the label in Fira Sans at `FontSize::Large` is as
    // high as the styled one and narrower.
    let (mono, _) = in_a_row(Label::new("1+2 = 3").font(Font::Mono), &mut fonts)?;
    let (large, _) = in_a_row(Label::new("1+2 = 3").size(FontSize::Large), &mut fonts)?;
    assert_ne!(size, mono, "the font size of the label has no effect");
    assert_ne!(size, large, "the font of the label has no effect");
    Ok(())
}

#[test]
fn a_label_of_the_first_line_leaves_out_the_words_that_do_not_fit_on_it() -> Checked {
    let mut fonts = font_set()?;
    let mut laid = |label: Label| -> Checked<Paragraph> {
        let view = node(0, Piece::Label(label));
        let (ran, _) = Ran::first(view, WIDTH, HEIGHT, Vec::new(), &mut fonts)?;
        let text = ran.laid()?.boxes()[0].text.clone().ok_or("no text")?;
        Ok(text.paragraph)
    };
    let text = "sin(x): The sine of an angle";
    let all = laid(Label::new(text))?;
    assert!(all.lines().len() > 1);
    let first = text[all.lines()[0].text()].trim_end();
    assert!(first.starts_with("sin(x): The"), "{first}");
    let one = laid(Label::new(text).first_line())?;
    assert_eq!(one, laid(Label::new(first))?);
    // A text that fits is as it is without this.
    assert_eq!(
        laid(Label::new("1+2").first_line())?,
        laid(Label::new("1+2"))?
    );
    Ok(())
}

#[test]
fn a_stack_or_a_list_without_spacing_or_padding_places_its_children_edge_to_edge() -> Checked {
    // A label in Fira Sans at `FontSize::Body` is 1,229 units high, and the
    // label "1+2" is 1,399 units wide.
    let mut fonts = font_set()?;
    let (ran, _) = Ran::first(
        two_labels(Stack::column()),
        WIDTH,
        HEIGHT,
        Vec::new(),
        &mut fonts,
    )?;
    let boxes = ran.laid()?.boxes();
    assert_eq!(boxes[1].position, Point::default());
    assert_eq!(
        boxes[2].position,
        Point::new(Fx::ZERO, Fx::from_units(1_229))
    );
    let (ran, _) = Ran::first(
        two_labels(Stack::row()),
        WIDTH,
        HEIGHT,
        Vec::new(),
        &mut fonts,
    )?;
    let boxes = ran.laid()?.boxes();
    assert_eq!(boxes[1].position, Point::default());
    assert_eq!(
        boxes[2].position,
        Point::new(Fx::from_units(1_399), Fx::ZERO)
    );
    let list = node(0, Piece::List(List::new("History")))
        .child(node(0, Piece::Item(ListItem::new("1+2 = 3"))))
        .child(node(1, Piece::Item(ListItem::new("2*3 = 6"))));
    let (ran, _) = Ran::first(list, WIDTH, HEIGHT, Vec::new(), &mut fonts)?;
    assert_eq!(
        ran.laid()?.boxes()[2].position,
        Point::new(Fx::ZERO, Fx::from_units(1_229))
    );
    Ok(())
}

#[test]
fn flex_and_fixed_box_bound_vertical_scroll_views_for_independent_scrolling() -> Checked {
    let mut fonts = font_set()?;
    // Under a vertical Flex, the weighted ScrollView gets the remaining height and scrolls.
    let scroll = ScrollView::new(Axis::Y, "History").request(support::px(24));
    let flex_view = node(
        0,
        Piece::Flex(Flex::column().weights([0, 1]).spacing(Space::S)),
    )
    .child(node(0, Piece::Label(Label::new("Header"))))
    .child(node(1, Piece::Scroll(scroll)).child(support::history(&support::SIX)));
    let (ran, _) = Ran::first(flex_view, 120, 80, Vec::new(), &mut fonts)?;
    let scroll_id = ran.control(&[1])?;
    let scroll_state = ran
        .runtime
        .tree()
        .state(scroll_id)
        .ok_or("missing scroll state")?;
    assert_eq!(scroll_state.offset(), support::px(24));

    // A ScrollView that is a fixed child is as high as its content, 8,654 units,
    // and with a limit it leaves a line to the weighted child, 1,229 units.
    let limited = |limit: Option<HeightSpec>| {
        let column = Flex::column().weights([0, 1]);
        let column = match limit {
            Some(rest) => column.limit(0, rest),
            None => column,
        };
        let scroll = ScrollView::new(Axis::Y, "Result").request(support::px(24));
        node(0, Piece::Flex(column))
            .child(node(0, Piece::Scroll(scroll)).child(support::history(&support::SIX)))
            .child(node(1, Piece::Stack(Stack::column())))
    };
    let line = HeightSpec::Lines {
        size: FontSize::Body,
        count: 1,
    };
    for (limit, height, offset) in [(None, 8_654, 0), (Some(line), 5_120 - 1_229, 24)] {
        let (ran, _) = Ran::first(limited(limit), 120, 80, Vec::new(), &mut fonts)?;
        let scroll = ran.control(&[0])?;
        let state = ran.runtime.tree().state(scroll).ok_or("no scroll state")?;
        assert_eq!(state.offset(), support::px(offset), "{limit:?}");
        assert_eq!(state.viewport(), Fx::from_units(height), "{limit:?}");
    }

    // Under a Stack::column, FixedBox bounds the nested ScrollView so it scrolls.
    let fixed_view = node(0, Piece::Stack(Stack::column().spacing(Space::S)))
        .child(node(0, Piece::Label(Label::new("Header"))))
        .child(
            node(1, Piece::FixedBox(FixedBox::lines(FontSize::Body, 2)))
                .child(support::scrolled_history(support::px(16))),
        );
    let (ran, _) = Ran::first(fixed_view, 120, 120, Vec::new(), &mut fonts)?;
    let scroll_id = ran.control(&[1, 0])?;
    let scroll_state = ran
        .runtime
        .tree()
        .state(scroll_id)
        .ok_or("missing scroll state")?;
    assert_eq!(scroll_state.offset(), support::px(16));

    // Grid aligns columns across weighted tracks.
    let grid_view = node(0, Piece::Grid(Grid::weighted(&[1, 2]).col_gap(Space::S)))
        .child(node(0, Piece::Label(Label::new("a"))))
        .child(node(1, Piece::Label(Label::new("b"))));
    let (ran, _) = Ran::first(grid_view, 100, 40, Vec::new(), &mut fonts)?;
    let boxes = ran.laid()?.boxes();
    // 100 px - 4 px gap = 96 px -> 32 px and 64 px; second column starts at 36 px.
    assert_eq!(boxes[1].position.x, support::px(0));
    assert_eq!(boxes[2].position.x, support::px(36));
    Ok(())
}

#[test]
fn new_controls_consume_contrast_and_font_tier_tokens_without_paint_errors() -> Checked {
    let mut fonts = font_set()?;
    for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
        for tier in FontTier::ALL {
            let tokens = Tokens::for_appearance(Appearance::new(contrast, tier));
            let view = node(
                0,
                Piece::Stack(Stack::column().spacing(Space::S).padding(Space::S)),
            )
            .child(
                node(0, Piece::GroupBox(GroupBox::new("Actions")))
                    .child(node(
                        0,
                        Piece::Button(Button::new("OK").default_action().focused(true)),
                    ))
                    .child(node(1, Piece::Button(Button::new("Cancel").cancel())))
                    .child(node(
                        2,
                        Piece::Button(Button::new("Disabled").disabled(true)),
                    )),
            )
            .child(node(1, Piece::Separator(Separator::horizontal())))
            .child(
                node(2, Piece::Stack(Stack::row().spacing(Space::S)))
                    .child(node(0, Piece::Label(Label::new("Left"))))
                    .child(node(1, Piece::Separator(Separator::vertical())))
                    .child(node(2, Piece::Label(Label::new("Right")))),
            )
            .child(node(
                3,
                Piece::Progress(ProgressIndicator::steps("Step", 2, 5)),
            ))
            .child(node(
                4,
                Piece::Progress(ProgressIndicator::indeterminate("Running", 40)),
            ));
            let (ran, output) =
                Ran::first_with_tokens(view, 320, 400, tokens, Vec::new(), &mut fonts)?;
            assert!(
                output.paint_errors.is_empty(),
                "{contrast:?}/{tier:?} paint errors: {:?}",
                output.paint_errors
            );
            let boxes = ran.laid()?.boxes();
            assert_eq!(
                boxes[0].overflow,
                kosmo_ui::Overflow::default(),
                "{contrast:?}/{tier:?} root overflowed: {:?}",
                boxes[0].overflow
            );
            let sep_box = boxes
                .iter()
                .find(|b| b.kind.name() == "separator")
                .ok_or("missing separator")?;
            assert_eq!(
                sep_box.size.height(),
                tokens.size(SizeToken::SeparatorThickness)
            );
            let prog_boxes: Vec<_> = boxes
                .iter()
                .filter(|b| b.kind.name() == "progress-indicator")
                .collect();
            assert_eq!(prog_boxes.len(), 2);
            for prog_box in prog_boxes {
                assert_eq!(
                    prog_box.size.height(),
                    tokens.size(SizeToken::ProgressHeight)
                );
                assert!(
                    prog_box
                        .position
                        .y
                        .checked_add(prog_box.size.height())
                        .ok_or("y overflow")?
                        <= support::px(400),
                    "{contrast:?}/{tier:?} progress indicator pushed offscreen at y={:?}",
                    prog_box.position.y
                );
            }
            let [(_, frame, _)] = output.frames.as_slice() else {
                return Err(format!(
                    "{contrast:?}/{tier:?} expected 1 frame, got {}",
                    output.frames.len()
                ));
            };
            let drawn = frame.commands();
            assert!(
                drawn.len() > 20,
                "{contrast:?}/{tier:?} expected all controls to emit draw commands, got {}",
                drawn.len()
            );
        }
    }
    // Vertical separator inside an unbounded row takes SeparatorThickness width
    // and finite body-line-height length without overflowing.
    let vertical = node(0, Piece::Stack(Stack::row()))
        .child(node(0, Piece::Label(Label::new("L"))))
        .child(node(1, Piece::Separator(Separator::vertical())))
        .child(node(2, Piece::Label(Label::new("R"))));
    let hc = Tokens::for_appearance(Appearance::new(
        ContrastMode::HighContrast,
        FontTier::Standard,
    ));
    let (ran, output) = Ran::first_with_tokens(vertical, 120, 40, hc, Vec::new(), &mut fonts)?;
    assert!(output.paint_errors.is_empty());
    assert_eq!(
        ran.laid()?.boxes()[0].overflow,
        kosmo_ui::Overflow::default()
    );
    assert_eq!(
        ran.laid()?.boxes()[2].size.width(),
        hc.size(SizeToken::SeparatorThickness)
    );
    Ok(())
}

#[test]
fn button_states_and_focused_default_produce_distinct_frames() -> Checked {
    let mut fonts = font_set()?;
    let variants = [
        ("standard", Button::new("Apply")),
        ("default", Button::new("Apply").default_action()),
        ("cancel", Button::new("Apply").cancel()),
        ("disabled", Button::new("Apply").disabled(true)),
        ("focused-standard", Button::new("Apply").focused(true)),
        (
            "focused-default",
            Button::new("Apply").default_action().focused(true),
        ),
    ];

    let std_tokens =
        Tokens::for_appearance(Appearance::new(ContrastMode::Standard, FontTier::Standard));
    let mut rendered: Vec<(&str, Vec<u8>)> = Vec::new();
    for (name, button) in &variants {
        let view = node(0, Piece::Button(button.clone()));
        let (_, output) =
            Ran::first_with_tokens(view, 100, 40, std_tokens, Vec::new(), &mut fonts)?;
        assert!(output.paint_errors.is_empty());
        let pixels = support::draw(&output, 100, 40, &mut fonts)?;
        for (other_name, other_pixels) in &rendered {
            assert_ne!(
                &pixels, other_pixels,
                "button states {name} and {other_name} rendered identically in Standard mode"
            );
        }
        rendered.push((name, pixels));
    }

    // Focused vs unfocused Default button must remain visually distinct in both
    // Standard and HighContrast modes.
    for contrast in [ContrastMode::Standard, ContrastMode::HighContrast] {
        let tokens = Tokens::for_appearance(Appearance::new(contrast, FontTier::Standard));
        let (_, out1) = Ran::first_with_tokens(
            node(0, Piece::Button(Button::new("OK").default_action())),
            80,
            40,
            tokens,
            Vec::new(),
            &mut fonts,
        )?;
        let (_, out2) = Ran::first_with_tokens(
            node(
                0,
                Piece::Button(Button::new("OK").default_action().focused(true)),
            ),
            80,
            40,
            tokens,
            Vec::new(),
            &mut fonts,
        )?;
        assert!(out1.paint_errors.is_empty() && out2.paint_errors.is_empty());
        assert_ne!(
            support::draw(&out1, 80, 40, &mut fonts)?,
            support::draw(&out2, 80, 40, &mut fonts)?,
            "focused and unfocused Default buttons rendered identically under {contrast:?}"
        );
    }
    Ok(())
}

#[test]
fn progress_indicator_clamps_boundary_values_without_errors() -> Checked {
    let mut fonts = font_set()?;
    let cases = [
        ProgressIndicator::determinate("Zero", 0),
        ProgressIndicator::determinate("Full", 100),
        ProgressIndicator::determinate("Over", 250),
        ProgressIndicator::steps("ZeroTotal", 0, 0),
        ProgressIndicator::steps("OverSteps", 9, 4),
        ProgressIndicator::indeterminate("PhaseStart", 0),
        ProgressIndicator::indeterminate("PhaseEnd", 100),
        ProgressIndicator::indeterminate("PhaseOver", 250),
    ];
    for indicator in cases {
        let view = node(0, Piece::Progress(indicator));
        let (ran, output) = Ran::first(view, 120, 20, Vec::new(), &mut fonts)?;
        assert!(output.paint_errors.is_empty());
        assert_eq!(
            ran.laid()?.boxes()[0].overflow,
            kosmo_ui::Overflow::default()
        );
        let _ = support::draw(&output, 120, 20, &mut fonts)?;
    }
    Ok(())
}

/// A list of rows that show commands: a menu of menu rows, or the list of a
/// palette with its options.
struct CommandRows {
    /// The kind of a row.
    kind: &'static str,
    /// The padding of a row, in 1/64 pixel: `Space::S` or `Space::Xs`.
    padding: i32,
    /// The view of one row for each state, the second of them highlighted.
    view: fn(&[CommandState]) -> View<Piece>,
}

const COMMAND_ROWS: [CommandRows; 2] = [
    CommandRows {
        kind: "menu-row",
        padding: 256,
        view: menu_rows,
    },
    CommandRows {
        kind: "palette-option",
        padding: 128,
        view: palette_options,
    },
];

fn menu_rows(states: &[CommandState]) -> View<Piece> {
    let mut menu = node(0, Piece::Menu(Menu::new("Edit")));
    for (key, state) in (0..).zip(states) {
        let row = MenuRow::from_command_state(state).highlighted(key == 1);
        menu.push(menu_row_view(key, row));
    }
    menu
}

fn palette_options(states: &[CommandState]) -> View<Piece> {
    let mut list = node(0, Piece::PaletteList(PaletteList::new("Commands")));
    for (key, state) in (0..).zip(states) {
        let option = PaletteOption::from_command_state(state).highlighted(key == 1);
        list.push(palette_option_view(key, option));
    }
    list
}

#[test]
fn the_details_of_an_option_are_small_lines_in_the_colour_of_its_ground() {
    let option = |is_highlighted, is_disabled| {
        PaletteOption::new("sin(z)")
            .details(vec!["The sine".to_owned(), "Every number".to_owned()])
            .highlighted(is_highlighted)
            .disabled(is_disabled)
    };
    // The highlight of a disabled option is a border alone.
    for (option, color) in [
        (option(false, false), ColorToken::TextSecondary),
        (option(true, false), ColorToken::AccentText),
        (option(true, true), ColorToken::TextSecondary),
    ] {
        let line = |text| Label::new(text).size(FontSize::Small).color(color);
        let labels: Vec<Label> = option.detail_labels().collect();
        assert_eq!(labels, [line("The sine"), line("Every number")]);
    }
}

/// A font tier with what it makes of the lines of a row, in 1/64 pixel. A line
/// is 1.2 times as high as its font size, and the height of several lines is
/// rounded once.
struct Tier {
    tier: FontTier,
    /// The value of `FontSize::Small`.
    small: i32,
    /// The height of a line at `FontSize::Body`.
    body_line: i32,
    /// The height of a line at `FontSize::Small`.
    small_line: i32,
    /// The height of three lines at `FontSize::Small`.
    three_small_lines: i32,
    /// The width of a surface, in pixels, whose rows are about 8 times as
    /// wide inside as `FontSize::Small`.
    narrow: u32,
}

const TIERS: [Tier; 4] = [
    Tier {
        tier: FontTier::Standard,
        small: 768,
        body_line: 1_229,
        small_line: 922,
        three_small_lines: 2_765,
        narrow: 106,
    },
    Tier {
        tier: FontTier::Large,
        small: 960,
        body_line: 1_536,
        small_line: 1_152,
        three_small_lines: 3_456,
        narrow: 130,
    },
    Tier {
        tier: FontTier::ExtraLarge,
        small: 1_152,
        body_line: 1_843,
        small_line: 1_382,
        three_small_lines: 4_147,
        narrow: 154,
    },
    Tier {
        tier: FontTier::Double,
        small: 1_536,
        body_line: 2_458,
        small_line: 1_843,
        three_small_lines: 5_530,
        narrow: 202,
    },
];

/// An enabled command, one that is disabled because of `reason`, and one that
/// is disabled without a reason.
fn commands(reason: &str) -> [CommandState; 3] {
    [
        CommandState::new(EVALUATE_SELECTION, "Evaluate"),
        CommandState::new(UNDO, "Undo")
            .shortcut(Some("Ctrl+Z".to_string()))
            .disabled_because(reason),
        CommandState::new(REDO, "Redo").enabled(false),
    ]
}

/// The rows of `states`, laid out with `tokens` on a surface of `width` × 400
/// pixels, and the commands of the frame that draws them.
fn lay_rows(
    rows: &CommandRows,
    states: &[CommandState],
    width: u32,
    tokens: Tokens,
    fonts: &mut FontSet,
) -> Checked<(Ran, Vec<Command>)> {
    let view = (rows.view)(states);
    let (ran, output) = Ran::first_with_tokens(view, width, 400, tokens, Vec::new(), fonts)?;
    let errors = &output.paint_errors;
    assert!(errors.is_empty(), "{errors:?}");
    let [(_, frame, _)] = output.frames.as_slice() else {
        return Err(format!("not one frame: {:?}", output.record.lines()));
    };
    let drawn = frame.commands().to_vec();
    Ok((ran, drawn))
}

/// The box of the control at `path` in the latest layout of `ran`.
fn box_of<'a>(ran: &'a Ran, path: &[usize]) -> Checked<&'a TreeBox> {
    let id = ran.control(path)?;
    let mut boxes = ran.laid()?.boxes().iter();
    boxes
        .find(|laid| laid.widget == id)
        .ok_or_else(|| format!("no box of the control at {path:?}"))
}

/// The left, top, right and bottom edges on the surface of the box of the
/// control at `path`, none of whose ancestors scrolls, in 1/64 pixel.
fn edges(ran: &Ran, path: &[usize]) -> Checked<[i32; 4]> {
    let (mut x, mut y) = (0, 0);
    for depth in 0..=path.len() {
        let position = box_of(ran, &path[..depth])?.position;
        x += position.x.units();
        y += position.y.units();
    }
    let size = box_of(ran, path)?.size;
    Ok([x, y, x + size.width().units(), y + size.height().units()])
}

/// The left, top, right and bottom ends of the points of `path`, in 1/64
/// pixel.
fn ends(path: &Path) -> [i32; 4] {
    let (mut left, mut top) = (i32::MAX, i32::MAX);
    let (mut right, mut bottom) = (i32::MIN, i32::MIN);
    for element in path.elements() {
        let points = match *element {
            PathElement::MoveTo(to) | PathElement::LineTo(to) => vec![to],
            PathElement::QuadTo(control, to) => vec![control, to],
            PathElement::CubicTo(first, second, to) => vec![first, second, to],
            PathElement::Close => Vec::new(),
        };
        for point in points {
            left = left.min(point.x.units());
            top = top.min(point.y.units());
            right = right.max(point.x.units());
            bottom = bottom.max(point.y.units());
        }
    }
    [left, top, right, bottom]
}

/// The path from the root to the control that a hit at `x` and `y`, in 1/64
/// pixel, reaches in the latest layout of `ran`.
fn hit(ran: &Ran, x: i32, y: i32) -> Checked<Vec<WidgetId>> {
    let laid = ran.laid()?.result().map_err(failed)?;
    let point = Point::new(Fx::from_units(x), Fx::from_units(y));
    let path = hit_test(&laid, point).map_err(failed)?;
    path.ok_or_else(|| format!("no control is hit at {point:?}"))
}

#[test]
fn a_row_has_the_label_of_its_reason_only_while_it_is_disabled() {
    let reason = Some("Nothing to undo".to_string());
    let label = Label::new("Nothing to undo")
        .size(FontSize::Small)
        .color(ColorToken::TextSecondary);

    let row = MenuRow::new("Undo").reason(reason.clone());
    assert_eq!(row.reason_label(), None);
    let row = row.disabled(true);
    assert_eq!(row.reason_label(), Some(label.clone()));
    assert_eq!(row.reason(None).reason_label(), None);
    let trigger = MenuRow::submenu_trigger("Operation", false);
    assert_eq!(trigger.reason_label(), None);

    let option = PaletteOption::new("Undo").reason(reason);
    assert_eq!(option.reason_label(), None);
    let option = option.disabled(true);
    assert_eq!(option.reason_label(), Some(label));
    assert_eq!(option.reason(None).reason_label(), None);
}

#[test]
fn a_reason_is_a_line_of_small_secondary_text_under_the_name_of_its_command() -> Checked {
    let mut fonts = font_set()?;
    let secondary_text = [
        (ContrastMode::Standard, Color::opaque(0x59, 0x59, 0x59)),
        (ContrastMode::HighContrast, Color::opaque(0xE0, 0xE0, 0xE0)),
    ];
    for rows in &COMMAND_ROWS {
        for at in &TIERS {
            for (contrast, secondary) in secondary_text {
                let case = format!("{} {:?} {contrast:?}", rows.kind, at.tier);
                let tokens = Tokens::for_appearance(Appearance::new(contrast, at.tier));
                let states = commands("Nothing to undo");
                let (ran, drawn) = lay_rows(rows, &states, 320, tokens, &mut fonts)?;

                // The row with the reason is higher by its line, the rows
                // around it are not, and `Space::Xs` stays between them.
                let one_line = 2 * rows.padding + at.body_line;
                let [_, first_top, _, first_bottom] = edges(&ran, &[0])?;
                let [left, top, _, bottom] = edges(&ran, &[1])?;
                let [_, last_top, _, last_bottom] = edges(&ran, &[2])?;
                assert_eq!(first_bottom - first_top, one_line, "{case}");
                assert_eq!(bottom - top, one_line + at.small_line, "{case}");
                assert_eq!(last_bottom - last_top, one_line, "{case}");
                assert_eq!(top - first_bottom, 128, "{case}");
                assert_eq!(last_top - bottom, 128, "{case}");

                let [title_left, title_top, _, title_bottom] = edges(&ran, &[1, 0, 0, 0])?;
                assert_eq!(title_left, left + rows.padding, "{case}");
                assert_eq!(title_top, top + rows.padding, "{case}");
                let [reason_left, reason_top, _, reason_bottom] = edges(&ran, &[1, 0, 1])?;
                assert_eq!(reason_left, title_left, "{case}");
                assert_eq!(reason_top, title_bottom, "{case}");
                assert_eq!(reason_bottom, bottom - rows.padding, "{case}");

                let line = box_of(&ran, &[1, 0, 1])?;
                let text = line.text.as_ref().ok_or("the reason has no text")?;
                assert_eq!(text.paragraph.style().size().units(), at.small, "{case}");
                assert_eq!(text.color, ColorToken::TextSecondary, "{case}");

                let runs: Vec<(Fx, Color)> = drawn
                    .iter()
                    .filter_map(|command| match command {
                        Command::Glyphs { size, color, .. } => Some((*size, *color)),
                        _ => None,
                    })
                    .collect();
                let body = tokens.font_size(FontSize::Body);
                let small = Fx::from_units(at.small);
                let disabled = tokens.color(ColorToken::TextDisabled);
                let expected = [
                    (body, tokens.color(ColorToken::Text)),
                    (body, disabled),
                    (small, disabled),
                    (small, secondary),
                    (body, disabled),
                ];
                assert!(runs.ends_with(&expected), "{case}: {runs:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn the_highlight_and_the_hits_of_a_row_take_in_the_line_of_its_reason() -> Checked {
    let mut fonts = font_set()?;
    for rows in &COMMAND_ROWS {
        for at in &TIERS {
            let case = format!("{} {:?}", rows.kind, at.tier);
            let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, at.tier));
            let states = commands("Nothing to undo");
            let (ran, drawn) = lay_rows(rows, &states, 320, tokens, &mut fonts)?;
            let [left, _, right, _] = edges(&ran, &[1])?;

            // A disabled row has a ring for its highlight, a stroke of 1 pixel
            // whose middle lies half a pixel inside the row, in the
            // coordinates of the row. The rows after it have none.
            let ring = drawn
                .iter()
                .rev()
                .find_map(|command| match command {
                    Command::StrokePath { path, .. } => Some(ends(path)),
                    _ => None,
                })
                .ok_or("the highlighted row has no ring")?;
            let height = 2 * rows.padding + at.body_line + at.small_line;
            assert_eq!(ring, [32, 32, right - left - 32, height - 32], "{case}");

            let (root, row) = (ran.control(&[])?, ran.control(&[1])?);
            let lines: [&[usize]; 3] = [&[1, 0, 0, 0], &[1, 0, 0, 1], &[1, 0, 1]];
            for line in lines {
                let [left, top, right, bottom] = edges(&ran, line)?;
                let path = hit(&ran, (left + right) / 2, (top + bottom) / 2)?;
                assert_eq!(path[..2], [root, row], "{case} {line:?}");
                let label = ran.control(line)?;
                assert_eq!(path.last(), Some(&label), "{case} {line:?}");
            }
            // The line of the reason belongs to the row past its text too.
            let [_, top, text_end, bottom] = edges(&ran, &[1, 0, 1])?;
            let line_end = right - rows.padding - 1;
            assert!(text_end < line_end, "{case}");
            let path = hit(&ran, line_end, (top + bottom) / 2)?;
            assert_eq!(path, [root, row], "{case}");
        }
    }
    Ok(())
}

#[test]
fn a_command_without_a_reason_to_show_keeps_a_row_of_one_line() -> Checked {
    let mut fonts = font_set()?;
    let undo = CommandState::new(UNDO, "Undo").shortcut(Some("Ctrl+Z".to_string()));
    let states = [
        undo.clone(),
        undo.clone().enabled(false),
        // An enabled command keeps its reason and does not show it.
        undo.disabled_because("Nothing to undo").enabled(true),
    ];
    for rows in &COMMAND_ROWS {
        for at in &TIERS {
            let case = format!("{} {:?}", rows.kind, at.tier);
            let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, at.tier));
            let (ran, _) = lay_rows(rows, &states, 320, tokens, &mut fonts)?;
            let boxes = ran.laid()?.boxes().iter().skip(1);
            let kinds: Vec<&str> = boxes.map(|laid| laid.kind.name()).collect();
            let one_row = [rows.kind, "flex", "label", "label"];
            assert_eq!(kinds, one_row.repeat(3), "{case}");
            for row in 0..3 {
                let [_, top, _, bottom] = edges(&ran, &[row])?;
                assert_eq!(bottom - top, 2 * rows.padding + at.body_line, "{case}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_reason_wider_than_its_row_wraps_and_loses_no_text() -> Checked {
    const REASON: &str = "The line is incomplete or invalid";
    let mut fonts = font_set()?;
    for rows in &COMMAND_ROWS {
        for at in &TIERS {
            let case = format!("{} {:?}", rows.kind, at.tier);
            let tokens = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, at.tier));
            let states = commands(REASON);
            let (ran, _) = lay_rows(rows, &states, at.narrow, tokens, &mut fonts)?;
            for laid in ran.laid()?.boxes() {
                assert_eq!(laid.overflow, Overflow::default(), "{case}: {laid:?}");
            }

            let reason = box_of(&ran, &[1, 0, 1])?;
            let text = reason.text.as_ref().ok_or("the reason has no text")?;
            let lines: Vec<&str> = text
                .paragraph
                .lines()
                .iter()
                .map(|line| &REASON[line.text()])
                .collect();
            let expected = ["The line is ", "incomplete or ", "invalid"];
            assert_eq!(lines, expected, "{case}");

            // The row takes in the three lines, and the next row lies below
            // them with `Space::Xs` between the two.
            let [_, top, right, bottom] = edges(&ran, &[1])?;
            let [_, reason_top, reason_right, reason_bottom] = edges(&ran, &[1, 0, 1])?;
            let height = reason_bottom - reason_top;
            assert_eq!(height, at.three_small_lines, "{case}");
            assert_eq!(reason_top, top + rows.padding + at.body_line, "{case}");
            assert_eq!(reason_bottom, bottom - rows.padding, "{case}");
            assert!(reason_right <= right - rows.padding, "{case}");
            let [_, last_top, _, _] = edges(&ran, &[2])?;
            assert_eq!(last_top, bottom + 128, "{case}");
        }
    }
    Ok(())
}
