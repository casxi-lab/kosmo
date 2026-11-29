//! What the values of the controls do in a round, beyond the scenes of the
//! goldens: the spacing and padding of a stack, or none, place its children,
//! and the font, font size and colour of a label lay its text out and draw it.

mod support;

use kosmo_controls::{Label, List, ListItem, Stack};
use kosmo_render::{Color, Command};
use kosmo_text::FontSet;
use kosmo_types::{Fx, Point, Size};
use kosmo_ui::{ColorToken, Font, FontSize, Space, TOKENS, View};
use support::{Checked, HEIGHT, Piece, Ran, WIDTH, font_set, node};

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
