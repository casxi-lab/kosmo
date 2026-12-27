use kosmo_math_model::{EditBuffer, Start, Writing, linear_text};

use super::*;

/// The content and the marks of `line`.
fn content(line: &EditBuffer) -> (Content, Marks) {
    let snapshot = line.snapshot();
    let items = snapshot.content();
    let written = linear_text(&items, Start::Input, Writing::Shown);
    let tree = PresentationTree::of_structure(&items, Start::Input);
    let selection = line.selection().map(|selection| selection.fragment());
    Content::new(tree, &written, line.cursor(), selection, None)
}

#[test]
fn the_window_holds_the_cursor_and_moves_only_with_every_half_of_it() {
    for length in [0, 1, 4_095, 4_096, 4_097, 6_144, 9_999, 20_000] {
        let mut starts = Vec::new();
        for cell in 0..=length {
            let shown = window(cell, length);
            assert_eq!(shown.len(), length.min(WINDOW), "{cell} of {length}");
            assert!(shown.start <= cell && cell <= shown.end, "{cell}");
            // What a surface shows around the cursor is laid out too.
            let quarter = WINDOW / 4;
            assert!(shown.start == 0 || shown.start + quarter <= cell, "{cell}");
            assert!(shown.end == length || cell + quarter <= shown.end, "{cell}");
            starts.push(shown.start);
        }
        starts.dedup();
        assert!(starts.len() <= length / (WINDOW / 2) + 1, "{length}");
    }
}

#[test]
fn moving_the_cursor_and_selecting_leave_the_content_as_it_is() {
    let mut line = EditBuffer::new();
    for key in "x+1/2".chars() {
        assert_eq!(line.type_char(key), Ok(()));
    }
    let (at_the_end, mut before) = content(&line);
    for step in [
        EditBuffer::move_left,
        EditBuffer::move_left,
        EditBuffer::extend_right,
        EditBuffer::select_all,
    ] {
        step(&mut line);
        let (moved, marks) = content(&line);
        assert_eq!(moved, at_the_end);
        assert_ne!(marks, before);
        before = marks;
    }
}

/// The holes in front of the items of an error are not marked with them. The
/// text of `1+)` is `1+□)`, and the operand that is missing is not part of the
/// bracket.
#[test]
fn a_hole_before_an_error_is_not_marked_with_it() {
    // The keys, the text, the items of the error and its characters.
    for (keys, text, items, cells) in [
        ("1+)", "1+□)", 2..3, 3..4),
        ("1+)", "1+□)", 1..3, 1..4),
        ("+)", "□+□)", 0..1, 1..2),
        ("2*,3", "2*□,3", 2..4, 3..5),
        ("12", "12", 0..2, 0..2),
        // The holes of the slots belong to the fraction.
        ("1+/", "1+□/□", 2..3, 2..5),
        ("/", "□/□", 0..1, 0..3),
        // Two holes at one place, and one that is not next to the error.
        ("not(x+,y)", "not(x+□□,y)", 6..7, 8..9),
        ("+x)", "□+x)", 2..3, 3..4),
        // The base that is missing is within the brackets of the superscript.
        (
            "derivative(x,^2→^3",
            "derivative(x,(□^2)^3□□",
            13..14,
            13..18,
        ),
    ] {
        let mut line = EditBuffer::new();
        for key in keys.chars() {
            match key {
                '→' => line.move_right(),
                _ => assert_eq!(line.type_char(key), Ok(())),
            }
        }
        let written = linear_text(&line.snapshot().content(), Start::Input, Writing::Shown);
        assert_eq!(written.text(), text);
        let place = Place::Fragment(Fragment::new(line.root(), items.clone()).unwrap());
        assert_eq!(cells_of(&written, place), cells, "{text} {items:?}");
    }
}
