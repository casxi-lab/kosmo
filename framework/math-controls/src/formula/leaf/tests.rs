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
