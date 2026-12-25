//! What rounds do with the controls: a scroll view keeps the offset that
//! the layout pass gave its container, also for a request beyond the range
//! of its content, and takes each step once; and a round with only a key
//! that no control handles gives no frame.

mod support;

use kosmo_controls::{Label, ScrollStep, ScrollView, Stack};
use kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_ui::{Axis, Event, Output, Stamp, ViewPass};
use support::{
    Checked, HEIGHT, Piece, Ran, SIX, SURFACE, WIDTH, font_set, history, node, px, scrolled_history,
};

/// The offset of the scroll view at the root of `ran`: in its presentation
/// state and in the layout tree.
fn offsets(ran: &Ran) -> Checked<(Fx, Fx)> {
    let scroll = ran.control(&[])?;
    let state = ran
        .runtime
        .tree()
        .state(scroll)
        .ok_or("the scroll view has no state")?;
    let laid = ran.laid()?.boxes().first().ok_or("no box")?.scroll.y;
    Ok((state.offset(), laid))
}

#[test]
fn a_scroll_view_keeps_the_offset_of_a_request_in_range() -> Checked {
    let mut fonts = font_set()?;
    let (ran, _) = Ran::first(scrolled_history(px(30)), 100, 50, Vec::new(), &mut fonts)?;
    assert_eq!(offsets(&ran)?, (px(30), px(30)));
    Ok(())
}

#[test]
fn a_request_beyond_the_content_scrolls_to_the_end_of_its_range() -> Checked {
    // Six text leaves of 1,229 units each and five spacings of 256 units
    // make the content 8,654 units long, and the viewport is 50 pixels,
    // 3,200 units, so a request of 500 pixels gives the largest offset,
    // 5,454 units, about 85.2 pixels, which the scroll view writes back.
    let mut fonts = font_set()?;
    let (ran, _) = Ran::first(scrolled_history(px(500)), 100, 50, Vec::new(), &mut fonts)?;
    let laid = ran.laid()?;
    let content = laid.boxes().get(1).ok_or("no content")?;
    assert_eq!(content.size.height(), Fx::from_units(8_654));
    assert_eq!(laid.boxes()[0].size.height(), Fx::from_units(3_200));
    let end = Fx::from_units(5_454);
    assert_eq!(offsets(&ran)?, (end, end));
    Ok(())
}

#[test]
fn each_step_moves_the_offset_once_and_the_one_to_the_start_takes_it_back() -> Checked {
    use ScrollStep::{LineDown, LineUp, PageDown, Start};
    let view = |steps: &[(u64, ScrollStep)]| {
        let scroll = ScrollView::new(Axis::Y, "History").steps(steps.iter().copied());
        node(0, Piece::Scroll(scroll)).child(history(&SIX))
    };
    let mut fonts = font_set()?;
    // The viewport is 50 pixels high, a line step 16.
    let (mut ran, _) = Ran::first(view(&[]), 100, 50, Vec::new(), &mut fonts)?;
    let cases: [(&[(u64, ScrollStep)], i32); 7] = [
        (&[(1, LineDown)], 16),
        (&[(1, LineDown)], 16),
        (&[(1, LineDown), (2, PageDown)], 66),
        (&[(2, PageDown), (3, LineUp)], 50),
        (&[(4, Start)], 0),
        (&[(4, Start), (5, LineDown)], 16),
        // Steps of one round: the one to the start undoes those before it.
        (&[(6, PageDown), (7, Start), (8, LineDown)], 16),
    ];
    for (steps, offset) in cases {
        ran.app.view = view(steps);
        ran.runtime.mark_view_dirty();
        ran.round(100, 50, Vec::new(), &mut fonts)?;
        assert_eq!(offsets(&ran)?, (px(offset), px(offset)), "{steps:?}");
    }
    Ok(())
}

/// The stamp of the focus of the tests.
fn stamp() -> Stamp {
    Stamp::new(Epoch::new(1), FocusGen::new(1))
}

/// The lines of the record of `output` about key events.
fn keys(output: &Output) -> Vec<String> {
    output
        .record
        .lines()
        .iter()
        .filter(|line| line.starts_with("key "))
        .cloned()
        .collect()
}

#[test]
fn a_key_that_no_control_handles_gives_no_frame() -> Checked {
    // A column of a label, a row of two labels and a scroll view over a
    // list of two items: the five controls. None of them handles a
    // command, and neither does the application.
    let scroll = ScrollView::new(Axis::Y, "History");
    let view = node(0, Piece::Stack(Stack::column()))
        .child(node(0, Piece::Label(Label::new("History"))))
        .child(
            node(1, Piece::Stack(Stack::row()))
                .child(node(0, Piece::Label(Label::new("1+2"))))
                .child(node(1, Piece::Label(Label::new("= 3")))),
        )
        .child(node(2, Piece::Scroll(scroll)).child(history(&["1+2 = 3", "2*3 = 6"])));
    let mut fonts = font_set()?;
    let focus_in = Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(),
    };
    let (mut ran, first) = Ran::first(view, WIDTH, HEIGHT, vec![focus_in], &mut fonts)?;
    assert_eq!(first.frames.len(), 1);
    let before = ran.laid()?.clone();

    let execute = KeyEvent {
        usage: HidUsage::new(0x07, 0x28),
        meaning: KeyMeaning::Named(NamedKey::EXECUTE),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::ZERO,
        synthetic: false,
    };
    let key = Event::Key {
        surface: SURFACE,
        stamp: stamp(),
        event: execute,
    };
    let second = ran.round(WIDTH, HEIGHT, vec![key], &mut fonts)?;
    let unhandled = keys(&second);
    assert_eq!(unhandled.len(), 1, "{unhandled:?}");
    assert!(
        unhandled[0].ends_with(" unhandled kosmo.EvaluateSelection"),
        "{unhandled:?}"
    );
    assert_eq!(second.view, ViewPass::Skipped);
    assert_eq!(ran.laid()?, &before);
    assert!(second.frames.is_empty());
    assert!(second.paint_errors.is_empty());
    Ok(())
}
