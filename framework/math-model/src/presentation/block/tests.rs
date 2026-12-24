use super::*;
use crate::presentation::{NodeKind, PresentationTree, is_invisible, visible_form};
use crate::{OpKind, Origin, Start, parse};

/// The items `start..end` of the block of a result.
fn part(start: usize, end: usize) -> Fragment {
    Fragment::new(NodeId::new(0), start..end).unwrap()
}

#[test]
fn a_text_is_read_by_the_parser_of_lines() {
    let block = DisplayBlock::new("1/2").unwrap();
    let items = block.items();
    let read = parse(&items, Start::Input);
    let numbers = read.children(read.root());
    assert_eq!(numbers.len(), 2);
    assert!(numbers.iter().all(|&n| read.kind(n) == OpKind::Number));
    assert_eq!(read.origin(numbers[1]), Origin::Fragment(part(2, 3)));
    assert_eq!(block.text_of(part(2, 3)), Some("2"));

    // The tree of the whole names the same items.
    let tree = PresentationTree::of_line(&items, Start::Input);
    let NodeKind::Fraction { denominator, .. } = tree.root().kind() else {
        panic!("{tree:?}");
    };
    assert_eq!(denominator.origin(), Origin::Fragment(part(2, 3)));
}

#[test]
fn a_character_that_cannot_be_seen_is_one_item_and_stays() {
    let block = DisplayBlock::new("a\u{202e}b").unwrap();
    assert_eq!(block.text_of(part(0, 3)), Some("a\u{202e}b"));
    assert_eq!(block.text_of(part(1, 2)), Some("\u{202e}"));
    assert_eq!(block.text_of(part(2, 3)), Some("b"));
    assert_eq!(block.text_of(part(3, 3)), Some(""));
    // The tree holds the character too, and whoever draws it shows this.
    let tree = PresentationTree::of_text(&block.items());
    assert_eq!(tree.root().kind(), &NodeKind::Text("a\u{202e}b".into()));
    assert!(is_invisible('\u{202e}'));
    assert_eq!(visible_form('\u{202e}'), "\\u{202e}");
}

#[test]
fn a_control_character_is_an_error() {
    let refused = |text: &str| DisplayBlock::new(text).unwrap_err();
    assert_eq!(refused("a\tb"), DisplayBlockError::Control { byte: 1 });
    // Where a character starts is counted in bytes, and the first counts.
    let far = refused("\u{e9}\u{85}\n");
    assert_eq!(far, DisplayBlockError::Control { byte: 2 });
    assert_eq!(
        far.to_string(),
        "the display text holds a control character at byte 2"
    );
    // The control characters are exactly these.
    let refused = |&c: &char| DisplayBlock::new(c.encode_utf8(&mut [0; 4])).is_err();
    let controls: Vec<char> = ('\0'..=char::MAX).filter(refused).collect();
    let expected: Vec<char> = ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}').collect();
    assert_eq!(controls, expected);
}

#[test]
fn a_text_has_at_most_65536_bytes() {
    let ones = "1".repeat(65_536);
    let block = DisplayBlock::new(&ones).unwrap();
    assert_eq!(block.items().items().len(), 65_536);
    let longer = DisplayBlock::new(&(ones + "1")).unwrap_err();
    assert_eq!(longer, DisplayBlockError::TooLong { bytes: 65_537 });
    assert_eq!(
        longer.to_string(),
        "a display text of 65537 bytes is longer than 65536 bytes"
    );
    // Bytes count, not characters.
    let wide = "\u{e9}".repeat(32_768);
    assert!(DisplayBlock::new(&wide).is_ok());
    let wider = DisplayBlock::new(&(wide + "x")).unwrap_err();
    assert_eq!(wider, DisplayBlockError::TooLong { bytes: 65_537 });
}

#[test]
fn only_items_of_the_block_have_a_text() {
    for text in ["x+1", "\u{e9}+1"] {
        let block = DisplayBlock::new(text).unwrap();
        assert_eq!(block.text(), text);
        assert_eq!(block.text_of(part(0, 3)), Some(text));
        assert_eq!(block.text_of(part(1, 3)), Some("+1"));
        assert_eq!(block.text_of(part(1, 1)), Some(""));
        assert_eq!(block.text_of(part(2, 4)), None);
        assert_eq!(block.text_of(part(4, 4)), None);
        let elsewhere = Fragment::new(NodeId::new(1), 0..1).unwrap();
        assert_eq!(block.text_of(elsewhere), None);
    }
}
