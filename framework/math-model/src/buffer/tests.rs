use super::*;
use crate::TemplateKind;

fn line(text: &str) -> EditBuffer {
    let mut buffer = EditBuffer::new();
    buffer.insert_text(text).unwrap();
    buffer
}

fn text(buffer: &EditBuffer) -> String {
    buffer
        .items()
        .iter()
        .map(|item| match *item {
            Item::Char(c) => c,
            Item::Template(..) => panic!("{item:?} is no character"),
        })
        .collect()
}

/// Applies `edit` to a copy of `buffer`, expects it to be rejected with
/// `reason` and the copy to be unchanged.
fn assert_rejected(
    buffer: &EditBuffer,
    reason: Rejected,
    edit: impl FnOnce(&mut EditBuffer) -> Result<(), Rejected>,
) {
    let mut edited = buffer.clone();
    assert_eq!(edit(&mut edited), Err(reason));
    assert_eq!(&edited, buffer);
}

#[test]
fn the_character_set_has_77_characters() {
    let ascii: Vec<char> = (0u8..=127).map(char::from).collect();
    let set: String = ascii.iter().filter(|&&c| in_character_set(c)).collect();
    assert_eq!(set.len(), 77);
    assert_eq!(
        set,
        " !()*+,-./0123456789<=>ABCDEFGHIJKLMNOPQRSTUVWXYZ^_abcdefghijklmnopqrstuvwxyz"
    );
    for outside in ['\t', '\n', ';', ':', '[', '□', 'λ', '\u{a0}'] {
        assert!(!in_character_set(outside), "{outside:?}");
    }
}

#[test]
fn text_of_the_byte_limit_is_accepted_and_longer_text_is_rejected() {
    let mut buffer = EditBuffer::new();
    let longest = "1".repeat(MAX_INSERT_BYTES);
    assert_rejected(&buffer, Rejected::InsertTooLong, |b| {
        b.insert_text(&format!("{longest}1"))
    });
    // The byte limit comes before the character set.
    assert_rejected(&buffer, Rejected::InsertTooLong, |b| {
        b.insert_text(&";".repeat(MAX_INSERT_BYTES + 1))
    });
    buffer.insert_text(&longest).unwrap();
    assert_eq!(buffer.items().len(), MAX_INSERT_BYTES);
}

#[test]
fn text_that_would_overfill_the_line_is_rejected_whole() {
    let buffer = line(&"1".repeat(MAX_ITEMS - 2));
    assert_rejected(&buffer, Rejected::TooManyItems, |b| b.insert_text("+x+"));
    let mut buffer = buffer;
    buffer.insert_text("+x").unwrap();
    assert_eq!(buffer.items().len(), MAX_ITEMS);
}

#[test]
fn replacing_a_selection_counts_the_items_that_remain() {
    let mut buffer = line(&"1".repeat(MAX_ITEMS));
    buffer.extend_left();
    buffer.extend_left();
    buffer.insert_text("+x").unwrap();
    assert_eq!(buffer.items().len(), MAX_ITEMS);
    assert!(text(&buffer).ends_with("1+x"));
}

#[test]
fn a_fragment_of_the_byte_limit_is_accepted() {
    let snapshot = line(&"1".repeat(MAX_INSERT_BYTES)).snapshot();
    let mut buffer = EditBuffer::new();
    buffer.insert_fragment(&snapshot, snapshot.line()).unwrap();
    assert_eq!(buffer.items().len(), MAX_INSERT_BYTES);
}

#[test]
fn a_fragment_longer_than_the_byte_limit_is_rejected() {
    // A snapshot never holds more than the item limit, so this one is built
    // directly.
    let snapshot = Snapshot {
        content: Content::of_root(vec![Item::Char('1'); MAX_INSERT_BYTES + 1]),
        version: SourceVersion::default(),
    };
    assert_rejected(&EditBuffer::new(), Rejected::InsertTooLong, |b| {
        b.insert_fragment(&snapshot, snapshot.line())
    });
}

#[test]
fn added_brackets_count_toward_the_item_limit() {
    let fragment_source = line("x+1").snapshot();
    let buffer = line(&format!("{}*", "1".repeat(MAX_ITEMS - 5)));
    assert_rejected(&buffer, Rejected::TooManyItems, |b| {
        b.insert_fragment(&fragment_source, fragment_source.line())
    });
    let mut buffer = line(&format!("{}*", "1".repeat(MAX_ITEMS - 6)));
    buffer
        .insert_fragment(&fragment_source, fragment_source.line())
        .unwrap();
    assert_eq!(buffer.items().len(), MAX_ITEMS);
    assert!(text(&buffer).ends_with("*(x+1)"));
}

#[test]
fn brackets_nest_up_to_the_depth_limit() {
    let mut buffer = line(&"(".repeat(MAX_PARSE_DEPTH));
    assert_rejected(&buffer, Rejected::TooDeep, |b| b.insert_char('('));
    assert_rejected(&buffer, Rejected::TooDeep, |b| b.insert_char('-'));
    buffer.insert_char('1').unwrap();
    assert_eq!(buffer.items().len(), MAX_PARSE_DEPTH + 1);
}

#[test]
fn unary_minus_signs_nest_up_to_the_depth_limit() {
    let buffer = line(&"-".repeat(MAX_PARSE_DEPTH));
    assert_rejected(&buffer, Rejected::TooDeep, |b| b.insert_char('-'));
    assert_rejected(&buffer, Rejected::TooDeep, |b| b.insert_text("(1)"));
    // A binary minus after an operand ends the chain.
    let mut buffer = line(&format!("1{}", "-".repeat(MAX_PARSE_DEPTH + 1)));
    buffer.insert_char('1').unwrap();
}

#[test]
fn exponent_towers_and_long_sums_are_within_the_depth_limit() {
    let tower = format!("2{}", "^2".repeat((MAX_ITEMS - 1) / 2));
    assert_eq!(line(&tower).completeness(), Completeness::Complete);
    let sum = format!("1{}", "+1".repeat((MAX_ITEMS - 1) / 2));
    assert_eq!(line(&sum).completeness(), Completeness::Complete);
}

#[test]
fn a_deletion_that_would_deepen_the_line_past_the_limit_is_rejected() {
    // A binary minus and 64 unary ones; deleting the `1` turns the binary
    // minus into a unary one, which makes a chain of 65.
    let mut buffer = line(&format!("1{}", "-".repeat(MAX_PARSE_DEPTH + 1)));
    buffer.move_to_start();
    assert_rejected(&buffer, Rejected::TooDeep, EditBuffer::delete_forward);
    buffer.move_right();
    assert_rejected(&buffer, Rejected::TooDeep, EditBuffer::delete_backward);
    buffer.select_all();
    buffer.delete_backward().unwrap();
    assert!(buffer.items().is_empty());
}

#[test]
fn an_edit_past_the_maximum_version_is_rejected() {
    let mut buffer = line("1+");
    buffer.version = SourceVersion::at(u64::MAX - 1);
    buffer.insert_char('2').unwrap();
    assert_eq!(buffer.version().get(), u64::MAX);
    for edit in [
        (|b: &mut EditBuffer| b.insert_char('3')) as fn(&mut EditBuffer) -> Result<(), Rejected>,
        |b| b.insert_text("3"),
        EditBuffer::delete_backward,
        EditBuffer::clear,
        |b| {
            let snapshot = b.snapshot();
            b.insert_fragment(&snapshot, snapshot.line())
        },
    ] {
        assert_rejected(&buffer, Rejected::VersionExhausted, edit);
    }
    // Edits that change no content are not rejected.
    buffer.delete_forward().unwrap();
    buffer.insert_text("").unwrap();
    buffer.move_left();
    buffer.select_all();
    assert_eq!(buffer.version().get(), u64::MAX);
    assert_eq!(text(&buffer), "1+2");
}

#[test]
fn clearing_keeps_the_root_and_the_identity_counter() {
    let mut buffer = line("x+1");
    let before = (buffer.root(), buffer.structure.next_identity());
    buffer.clear().unwrap();
    assert!(buffer.items().is_empty());
    assert_eq!((buffer.root(), buffer.structure.next_identity()), before);
}

#[test]
fn rejections_have_messages() {
    assert_eq!(
        Rejected::Character(';').to_string(),
        "the character ';' cannot be typed"
    );
    assert_eq!(
        Rejected::TooManyItems.to_string(),
        "a line holds at most 4096 items"
    );
}

#[test]
fn restoring_an_edit_state_recovers_content_cursor_and_selection_and_advances_version() {
    let mut buffer = line("x+1");
    buffer.move_to_start();
    buffer.extend_right();
    buffer.extend_right();
    let captured = buffer.state();
    assert_eq!(captured.cursor().index, 2);
    assert_eq!(captured.selection(), buffer.selection());

    let v_before_edit = buffer.version().get();
    buffer.insert_text("y").unwrap();
    assert_eq!(text(&buffer), "y1");
    assert_eq!(buffer.version().get(), v_before_edit + 1);
    let after_edit = buffer.state();

    // Restoring the prior state recovers items, cursor and selection, and
    // strictly increases the source version rather than rolling it back.
    let v_before_restore = buffer.version().get();
    assert_eq!(buffer.restore(&captured), Ok(true));
    assert_eq!(text(&buffer), "x+1");
    assert_eq!(buffer.cursor().index, 2);
    assert_eq!(
        buffer
            .selection()
            .map(|s| (s.anchor().index, s.active().index)),
        Some((0, 2))
    );
    assert_eq!(buffer.version().get(), v_before_restore + 1);

    // Re-applying the post-edit state strictly increases the version again.
    let v_before_redo = buffer.version().get();
    assert_eq!(buffer.restore(&after_edit), Ok(true));
    assert_eq!(text(&buffer), "y1");
    assert_eq!(buffer.cursor().index, 1);
    assert_eq!(buffer.selection(), None);
    assert_eq!(buffer.version().get(), v_before_redo + 1);

    // Restoring identical items updates only cursor/selection without bumping version.
    buffer.move_to_end();
    let v_same = buffer.version().get();
    assert_eq!(buffer.restore(&after_edit), Ok(false));
    assert_eq!(buffer.cursor().index, 1);
    assert_eq!(buffer.version().get(), v_same);
}

#[test]
fn restoring_keeps_root_identity_and_monotonic_identity_counter() {
    let mut buffer = line("2*x");
    let before_ids = (buffer.root(), buffer.structure.next_identity());
    let saved = buffer.state();
    buffer.clear().unwrap();
    buffer.restore(&saved).unwrap();
    assert_eq!(
        (buffer.root(), buffer.structure.next_identity()),
        before_ids
    );
    assert_eq!(text(&buffer), "2*x");
}

#[test]
fn restoring_at_maximum_version_is_rejected_without_change() {
    let mut buffer = line("1+2");
    let prior = buffer.state();
    buffer.insert_text("+3").unwrap();
    buffer.version = SourceVersion::at(u64::MAX);
    let frozen = buffer.clone();

    assert_eq!(buffer.restore(&prior), Err(Rejected::VersionExhausted));
    assert_eq!(buffer, frozen);

    // Content-identical restore at maximum version still succeeds.
    let mut same_items = buffer.state();
    buffer.move_to_start();
    same_items.cursor.index = buffer.items().len();
    assert_eq!(buffer.restore(&same_items), Ok(false));
    assert_eq!(buffer.version().get(), u64::MAX);
    assert_eq!(buffer.cursor().index, buffer.items().len());
}

#[test]
fn edit_state_new_and_restore_enforce_limits_and_invariants() {
    let ok_items = vec![Item::Char('a'), Item::Char('b')];
    assert!(EditState::new(ok_items.clone(), 3, None).is_none());
    assert!(EditState::new(ok_items.clone(), 1, Some(3)).is_none());
    assert!(EditState::new(ok_items.clone(), 1, Some(1)).is_none());
    assert!(EditState::new(ok_items.clone(), 2, Some(0)).is_some());

    let mut buffer = line("x+1");
    let before = buffer.clone();

    let bad_char = EditState::new(vec![Item::Char(';')], 1, None).unwrap();
    assert_eq!(buffer.restore(&bad_char), Err(Rejected::Character(';')));
    assert_eq!(buffer, before);

    let too_long = EditState::new(vec![Item::Char('1'); MAX_ITEMS + 1], 0, None).unwrap();
    assert_eq!(buffer.restore(&too_long), Err(Rejected::TooManyItems));
    assert_eq!(buffer, before);

    let too_deep = EditState::new(vec![Item::Char('('); MAX_PARSE_DEPTH + 1], 0, None).unwrap();
    assert_eq!(buffer.restore(&too_deep), Err(Rejected::TooDeep));
    assert_eq!(buffer, before);

    // Even if an internal state had clamped cursor/anchor, restore preserves invariants.
    let raw = EditState {
        content: Content::of_root(ok_items),
        cursor: Position {
            block: NodeId::ROOT,
            index: 99,
        },
        anchor: Some(2),
    };
    assert_eq!(buffer.restore(&raw), Ok(true));
    assert_eq!(buffer.cursor().index, 2);
    assert_eq!(buffer.selection(), None);
}

/// The line that `text` is with its divisions and powers as templates.
fn templates(text: &str) -> Snapshot {
    Snapshot::read_templates(text, Start::Input)
        .unwrap()
        .unwrap()
}

#[test]
fn a_fragment_with_templates_is_copied_with_new_identities() {
    let source = templates("1/x^2");
    let mut buffer = line("2*");
    buffer.insert_fragment(&source, source.line()).unwrap();
    // The first copy is one operand and takes the identities 1 to 5.
    assert_eq!(buffer.items().len(), 3);
    assert_eq!(buffer.structure.next_identity(), 6);
    assert_eq!((buffer.version().get(), buffer.cursor().index), (2, 3));
    buffer.insert_fragment(&source, source.line()).unwrap();
    let kind = TemplateKind::Fraction;
    let copies = [1, 6].map(|id| Item::Template(NodeId::new(id), kind));
    assert_eq!(buffer.items()[2..], copies);
    assert_eq!(buffer.structure.next_identity(), 11);
    // Two templates, their slots and the two characters before them.
    assert_eq!(buffer.structure.content().count(), 12);

    // More than one operand is put in brackets where a value is missing.
    let sum = templates("1/2+x");
    let mut buffer = line("2*");
    buffer.insert_fragment(&sum, sum.line()).unwrap();
    assert_eq!(buffer.items().len(), 7);
    assert_eq!(buffer.items()[2], Item::Char('('));
    // A part of a slot is copied like any other.
    let [Item::Template(fraction, _), ..] = *source.items() else {
        panic!("the line starts with a fraction");
    };
    let below = source.content().slots(fraction).nth(1).unwrap();
    let whole = Fragment::new(below.block(), 0..2).unwrap();
    let mut buffer = line("");
    buffer.insert_fragment(&source, whole).unwrap();
    assert_eq!(buffer.items().len(), 2);
    assert_eq!(buffer.items()[0], Item::Char('x'));
}

#[test]
fn deleting_and_restoring_a_template_keeps_its_identities() {
    let source = templates("1/x^2");
    let mut buffer = line("");
    buffer.insert_fragment(&source, source.line()).unwrap();
    let before = buffer.state();
    buffer.extend_left();
    buffer.delete_backward().unwrap();
    assert!(buffer.items().is_empty());
    assert_eq!(buffer.structure.content().count(), 0);
    buffer.insert_fragment(&source, source.line()).unwrap();
    assert_eq!(buffer.structure.next_identity(), 11);
    assert_eq!(buffer.restore(&before), Ok(true));
    assert_eq!(buffer.state(), before);
    assert_eq!(
        buffer.items(),
        [Item::Template(NodeId::new(1), TemplateKind::Fraction)]
    );
    assert_eq!(buffer.structure.next_identity(), 11);
    assert_eq!(buffer.version().get(), 4);
}

#[test]
fn the_items_of_every_slot_count_toward_the_limit() {
    // One fraction with a denominator of `MAX_ITEMS - 4` items: with its own
    // item and the numerator, two items are left.
    let long = "1".repeat(MAX_ITEMS - 4);
    let source = templates(&format!("1/{long}"));
    let mut buffer = line("");
    buffer.insert_fragment(&source, source.line()).unwrap();
    buffer.insert_text("+x").unwrap();
    assert_eq!(buffer.structure.content().count(), MAX_ITEMS);
    assert_rejected(&buffer, Rejected::TooManyItems, |b| b.insert_char('1'));
    assert_rejected(&buffer, Rejected::TooManyItems, |b| {
        b.insert_fragment(&source, source.line())
    });
}

#[test]
fn slots_nest_up_to_the_depth_limit() {
    let nest = |[before, behind]: [&str; 2], depth: usize| {
        let formula = format!("{}1{}", before.repeat(depth), behind.repeat(depth));
        Snapshot::read_templates(&formula, Start::Input)
    };
    for around in [
        ["sqrt(", ")"],
        ["rootn(", ", 3)"],
        ["rootn(8, ", ")"],
        ["abs(", ")"],
        ["piecewise(", " > 0, 1, 2)"],
        ["piecewise(x > 0, ", ", 2)"],
        ["piecewise(x > 0, 1, ", ")"],
    ] {
        let deepest = nest(around, MAX_PARSE_DEPTH).unwrap();
        assert!(deepest.is_some(), "{around:?}");
        let deeper = nest(around, MAX_PARSE_DEPTH + 1);
        assert_eq!(deeper, Err(Rejected::TooDeep), "{around:?}");
    }
    let nested = |depth: usize| {
        let inside = "1/(".repeat(depth - 1);
        Snapshot::read_templates(
            &format!("{inside}1/2{}", ")".repeat(depth - 1)),
            Start::Input,
        )
    };
    let deepest = nested(MAX_PARSE_DEPTH).unwrap().unwrap();
    assert_eq!(nested(MAX_PARSE_DEPTH + 1), Err(Rejected::TooDeep));
    let mut buffer = line("");
    buffer.insert_fragment(&deepest, deepest.line()).unwrap();
    let mut buffer = line("-");
    assert_rejected(&buffer, Rejected::TooDeep, |b| {
        b.insert_fragment(&deepest, deepest.line())
    });
    buffer.clear().unwrap();
    buffer.insert_fragment(&deepest, deepest.line()).unwrap();
    buffer.move_to_start();
    assert_rejected(&buffer, Rejected::TooDeep, |b| b.insert_char('('));
    assert_eq!(
        Rejected::TooDeep.to_string(),
        "templates, brackets and unary minus signs nest at most 64 deep"
    );
}

#[test]
fn a_state_with_a_template_comes_only_from_a_buffer() {
    let fraction = Item::Template(NodeId::new(1), TemplateKind::Fraction);
    assert_eq!(EditState::new(vec![fraction], 0, None), None);
}

#[test]
fn text_that_is_not_complete_is_not_read_into_templates() {
    let read = |text| Snapshot::read_templates(text, Start::Input);
    for text in ["", "1/", "2x", "1)", "x > 0"] {
        assert_eq!(read(text), Ok(None), "{text}");
    }
    assert_eq!(read("1/;"), Err(Rejected::Character(';')));
    let long = "1".repeat(MAX_INSERT_BYTES + 1);
    assert_eq!(read(&long), Err(Rejected::InsertTooLong));
    assert!(matches!(
        Snapshot::read_templates("x/2 > 0", Start::Condition),
        Ok(Some(_))
    ));
}
