//! Scroll lists: which children a layout lays out, where it puts them, and
//! that a list at the place that it got stays there.

use super::*;
use crate::layout::{ListAnchor, ListPlace, ScrollList};

/// The seed of the random lists.
const SEED: u64 = 0x6b6f_736d_6f00_0305;

/// A list of `children` that asks for `list`.
fn list(list: ScrollList, children: Vec<Spec>) -> Spec {
    Spec {
        part: Part::List(list),
        children,
    }
}

/// The place `offset` pixels below the top of the list for the child `index`,
/// whose key is its index.
fn at(index: usize, offset: i32) -> ListAnchor {
    ListAnchor {
        key: Some(Key::new(index as u64)),
        index,
        offset: px(offset),
    }
}

/// The place of the one list of `kept`.
fn place(kept: &Kept) -> ListPlace {
    let places: Vec<_> = kept.list_places().map(|(_, place)| place).collect();
    assert_eq!(places.len(), 1);
    places[0]
}

/// The index and the top, in pixels, of each child of the root of `kept` that
/// is laid out.
fn laid_children(kept: &Kept) -> Vec<(usize, i32)> {
    let boxes = kept.tree.boxes();
    let children = boxes.iter().filter(|laid| laid.parent == Some(0));
    let laid = children.enumerate().filter(|(_, laid)| !laid.skipped);
    laid.map(|(index, laid)| (index, laid.position.y.units() / 64))
        .collect()
}

/// Lays out ten rows of 30 pixels in a list of 100 pixels that asks for
/// `asked`.
fn ten_rows(asked: ScrollList) -> (Kept, Work) {
    let tree = build(&list(asked, vec![fixed(50, 30); 10]));
    let window = constraint(100, 100, 100, 100);
    relayout(&tree, window, &TOKENS, &mut fonts(), 0, None).unwrap()
}

#[test]
fn a_list_lays_out_only_its_children_in_view() {
    let (kept, work) = ten_rows(ScrollList::default());
    assert_eq!(laid_children(&kept), [(0, 0), (1, 30), (2, 60), (3, 90)]);
    // The list and four of its children.
    assert_eq!(work, Work { laid: 5, texts: 0 });
    let start = place(&kept);
    assert_eq!(start.anchor, at(0, 0));
    assert_eq!(start.viewport, px(100));
    assert!(start.at_start && !start.at_end);
    assert_eq!(kept.tree.boxes()[0].size, size_px(100, 100));
    // The others have empty boxes, which the text of the tree marks.
    let skipped = &kept.tree.boxes()[5];
    assert!(skipped.skipped && !skipped.draws);
    // The list itself draws nothing, so nothing hits it.
    assert!(!kept.tree.boxes()[0].draws);
    assert_eq!(rect(skipped), [0, 0, 0, 0]);
    let text = kept.tree.text();
    let marked = text.lines().filter(|line| line.ends_with(" skipped"));
    assert_eq!(marked.count(), 6);
}

#[test]
fn a_list_puts_the_child_that_it_asks_for_at_its_place_and_the_others_around_it() {
    let (kept, _) = ten_rows(ScrollList::new(at(4, 20)));
    assert_eq!(
        laid_children(&kept),
        [(3, -10), (4, 20), (5, 50), (6, 80)],
        "the child above is in view too"
    );
    // The place names the first child in view.
    assert_eq!(place(&kept).anchor, at(3, -10));
    assert!(!place(&kept).at_start && !place(&kept).at_end);
    // A child whose top is at the top of the list.
    let (kept, _) = ten_rows(ScrollList::new(at(4, 0)));
    assert_eq!(laid_children(&kept), [(4, 0), (5, 30), (6, 60), (7, 90)]);
    // Without its key, the index counts.
    let gone = ListAnchor {
        key: Some(Key::new(77)),
        ..at(4, 0)
    };
    let (kept, _) = ten_rows(ScrollList::new(gone));
    assert_eq!(place(&kept).anchor, at(4, 0));
}

#[test]
fn a_list_leaves_no_room_at_its_ends() {
    // Above the first child.
    let (kept, _) = ten_rows(ScrollList::new(at(1, 80)));
    assert_eq!(place(&kept).anchor, at(0, 0));
    let (kept, _) = ten_rows(ScrollList::new(at(9, 5_000)));
    assert_eq!(place(&kept).anchor, at(0, 0));
    // Below the last child, which ends at the end of the list.
    for asked in [at(8, 0), at(9, 0), at(9, -5_000), at(0, -5_000)] {
        let (kept, _) = ten_rows(ScrollList::new(asked));
        assert_eq!(
            laid_children(&kept),
            [(6, -20), (7, 10), (8, 40), (9, 70)],
            "{asked:?}"
        );
        assert!(place(&kept).at_end && !place(&kept).at_start, "{asked:?}");
    }
    // Children that all fit start at the top, and the list is as high as they
    // are.
    let tree = build(&list(ScrollList::new(at(1, -40)), vec![fixed(50, 30); 2]));
    let up_to = constraint(0, 0, 100, 100);
    let (kept, _) = relayout(&tree, up_to, &TOKENS, &mut fonts(), 0, None).unwrap();
    assert_eq!(laid_children(&kept), [(0, 0), (1, 30)]);
    assert_eq!(kept.tree.boxes()[0].size, size_px(100, 60));
}

#[test]
fn a_list_reveals_a_child_with_the_least_move() {
    let reveal = |anchor, child| {
        let asked = ScrollList::new(anchor).reveal(Some(Key::new(child)));
        let (kept, _) = ten_rows(asked);
        place(&kept)
    };
    // In view already: nothing moves.
    let place = reveal(at(4, 20), 5);
    assert_eq!(place.anchor, at(3, -10));
    assert_eq!(place.revealed, Some((px(50), px(30))));
    // Partly in view, or out of view on the side of the start: its top.
    assert_eq!(reveal(at(4, 20), 3).anchor, at(3, 0));
    assert_eq!(reveal(at(6, 0), 1).anchor, at(1, 0));
    // Partly in view, or out of view on the side of the end: its end, which is
    // as far from the top as the list is high.
    let place = reveal(at(4, 20), 6);
    assert_eq!(place.revealed, Some((px(70), px(30))));
    assert_eq!(reveal(at(0, 0), 9).revealed, Some((px(70), px(30))));
    // A child that the list does not have changes nothing.
    let place = reveal(at(4, 20), 77);
    assert_eq!((place.anchor, place.revealed), (at(3, -10), None));
    // A child that is asked for far from where it can be is put there at once, so
    // that only the children in view are laid out, and the list.
    for (offset, rows) in [
        (5_000, [(1, -20), (2, 10), (3, 40), (4, 70)]),
        (-5_000, [(4, 0), (5, 30), (6, 60), (7, 90)]),
    ] {
        let asked = ScrollList::new(at(4, offset)).reveal(Some(Key::new(4)));
        let (kept, work) = ten_rows(asked);
        assert_eq!(laid_children(&kept), rows, "{offset}");
        assert_eq!(work, Work { laid: 5, texts: 0 }, "{offset}");
    }
}

#[test]
fn a_child_that_does_not_fit_fills_the_list_and_scrolls_to_its_end() {
    let rows = || vec![fixed(50, 30), fixed(50, 250), fixed(50, 30)];
    let lay = |anchor| {
        let asked = ScrollList::new(anchor).reveal(Some(Key::new(1)));
        let window = constraint(100, 100, 100, 100);
        let tree = build(&list(asked, rows()));
        let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts(), 0, None).unwrap();
        place(&kept).revealed.unwrap()
    };
    // From above, its start comes first, and from below its end.
    assert_eq!(lay(at(0, 0)), (px(0), px(250)));
    assert_eq!(lay(at(2, 0)), (px(-150), px(250)));
    // In between, it moves as asked, and no further than to its ends.
    assert_eq!(lay(at(1, -16)), (px(-16), px(250)));
    assert_eq!(lay(at(1, -150)), (px(-150), px(250)));
    assert_eq!(lay(at(1, -166)), (px(-150), px(250)));
    assert_eq!(lay(at(1, 16)), (px(0), px(250)));
}

#[test]
fn a_child_keeps_its_place_when_others_come_and_go_above_it() {
    let mut fonts = fonts();
    let window = constraint(100, 100, 100, 100);
    // The keys are not the indices here: a new child comes first.
    let view = |keys: &[u64], asked: ScrollList| {
        let mut view = View::new(Key::new(0), Part::List(asked));
        for &key in keys {
            let height = 20 + 7 * key as i32;
            view.push(View::new(Key::new(key), Part::Fixed(size_px(50, height))));
        }
        view
    };
    let mut tree: Tree<Layouts> = Tree::new();
    let asked = ScrollList::new(at(4, -10));
    tree.rebuild(&view(&[6, 5, 4, 3, 2, 1], asked)).unwrap();
    let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    let before = place(&kept);
    let key = |key: u64, index| ListAnchor {
        key: Some(Key::new(key)),
        index,
        offset: px(-10),
    };
    assert_eq!(before.anchor, key(4, 2));
    let asked = ScrollList::new(before.anchor);
    tree.rebuild(&view(&[7, 6, 5, 4, 3, 2, 1], asked)).unwrap();
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(place(&kept).anchor, key(4, 3));
    tree.rebuild(&view(&[4, 3, 2, 1], asked)).unwrap();
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(place(&kept).anchor, key(4, 0));
    // At the start, a new child is in view.
    let start = ScrollList::default();
    tree.rebuild(&view(&[8, 4, 3, 2, 1], start)).unwrap();
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(place(&kept).anchor.key, Some(Key::new(8)));
    // When the child itself goes, the one after it comes to its place.
    let asked = ScrollList::new(key(4, 1));
    tree.rebuild(&view(&[8, 3, 2, 1, 0], asked)).unwrap();
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(place(&kept).anchor, key(3, 1));
}

#[test]
fn another_place_lays_out_only_the_children_that_come_into_view() {
    let mut fonts = fonts();
    let window = constraint(200, 100, 200, 100);
    let case = |asked| {
        let texts = (0..20).map(|n| text(&n.to_string(), Font::Sans, FontSize::Body));
        let aside = text("aside", Font::Sans, FontSize::Body);
        column(Column::new(), vec![aside, list(asked, texts.collect())])
    };
    // A column does not limit its height, so the list lays out all there.
    let tree = build(&case(ScrollList::default()));
    let (kept, work) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(work.texts, 21);
    assert!(kept.tree.boxes().iter().all(|laid| !laid.skipped));

    let texts = |asked| {
        let texts = (0..20).map(|n| text(&n.to_string(), Font::Sans, FontSize::Body));
        list(asked, texts.collect())
    };
    let mut tree = build(&texts(ScrollList::default()));
    let (kept, work) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    let line = TOKENS.line_height(FontSize::Body).unwrap();
    let line = (line.units() + 63) / 64;
    let shown = usize::try_from((100 + line - 1) / line).unwrap();
    assert_eq!(work.texts, shown);
    // The place that it got, and the start: nothing is laid out.
    for asked in [ScrollList::new(place(&kept).anchor), ScrollList::default()] {
        rebuild(&mut tree, &texts(asked));
        let (_, work) = again(&tree, window, &kept, &mut fonts);
        assert_eq!(work, Work::default(), "{asked:?}");
    }
    // One line further: one more child, or two when its end shows too.
    let mut kept = kept;
    for step in 1..=12 {
        let anchor = place(&kept).anchor.moved_up(px(line));
        rebuild(&mut tree, &texts(ScrollList::new(anchor)));
        let before = laid_children(&kept);
        let (next, work) = again(&tree, window, &kept, &mut fonts);
        let new = laid_children(&next)
            .iter()
            .filter(|(child, _)| before.iter().all(|(old, _)| old != child))
            .count();
        assert_eq!(work.texts, new, "step {step}");
        assert_eq!(new, 1, "step {step}");
        kept = next;
    }
    // Back to where all is known but what went out of view.
    rebuild(&mut tree, &texts(ScrollList::default()));
    let (kept, work) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(work.texts, shown);
    assert!(place(&kept).at_start);
}

#[test]
fn a_list_without_room_keeps_the_place_that_it_asks_for() {
    let asked = ScrollList::new(at(4, 20)).reveal(Some(Key::new(9)));
    let tree = build(&list(asked, vec![fixed(50, 30); 10]));
    let nothing = size_px(0, 0);
    let less_than_a_pixel = Size::new(px(100), Fx::from_units(63)).unwrap();
    let no_width = size_px(0, 100);
    for size in [nothing, less_than_a_pixel, no_width] {
        let tight = Constraint::tight(size);
        let (kept, _) = relayout(&tree, tight, &TOKENS, &mut fonts(), 0, None).unwrap();
        assert_eq!(laid_children(&kept), [], "{size:?}");
        assert_eq!(place(&kept).anchor, at(4, 20), "{size:?}");
        assert!(!place(&kept).at_start && !place(&kept).at_end);
    }
}

#[test]
fn a_list_without_children_is_at_its_start_and_shows_the_next_one_from_there() {
    let mut fonts = fonts();
    let asked = ScrollList::new(at(4, -200)).reveal(Some(Key::new(9)));
    let mut tree = build(&list(asked, Vec::new()));
    let up_to = constraint(0, 0, 100, 100);
    let (kept, _) = relayout(&tree, up_to, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(kept.tree.boxes()[0].size, size_px(100, 0));
    let empty = place(&kept);
    assert_eq!(empty.anchor, ListAnchor::default());
    assert!(empty.at_start && empty.at_end);
    // A child that is higher than the list.
    let asked = ScrollList::new(empty.anchor);
    rebuild(&mut tree, &list(asked, vec![fixed(50, 300)]));
    let (kept, _) = again(&tree, up_to, &kept, &mut fonts);
    assert_eq!(laid_children(&kept), [(0, 0)]);
}

#[test]
fn a_list_that_stays_where_it_is_tells_which_child_it_reveals_now() {
    let mut fonts = fonts();
    let window = constraint(100, 100, 100, 100);
    let rows = |asked| list(asked, vec![fixed(50, 30); 10]);
    let reveal = |anchor, child: Option<u64>| ScrollList::new(anchor).reveal(child.map(Key::new));
    let mut tree = build(&rows(reveal(at(0, 0), Some(5))));
    let (mut kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    let anchor = place(&kept).anchor;
    // Without a child to reveal, with the same one again, and with another one,
    // in view and out of view: always as a whole layout has it.
    for child in [
        None,
        None,
        Some(5),
        Some(4),
        Some(5),
        Some(9),
        None,
        Some(0),
    ] {
        rebuild(&mut tree, &rows(reveal(anchor, child)));
        kept = again(&tree, window, &kept, &mut fonts).0;
        let (whole, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
        assert_eq!(place(&kept), place(&whole), "{child:?}");
        assert_eq!(kept.tree, whole.tree, "{child:?}");
        assert_eq!(place(&kept).revealed.is_some(), child.is_some());
    }
}

#[test]
fn a_list_in_a_child_that_is_skipped_has_no_place() {
    let mut fonts = fonts();
    let window = constraint(100, 100, 100, 100);
    let inner = list(ScrollList::default(), vec![fixed(10, 30)]);
    let children = || {
        let mut children = vec![fixed(50, 30); 10];
        children[5] = inner.clone();
        children
    };
    let mut tree = build(&list(ScrollList::new(at(4, 0)), children()));
    let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(kept.list_places().count(), 2);
    // Out of view, and also when the list comes to it while it looks for its
    // place, from far below upwards.
    for (offset, laid) in [(at(0, 0), 5), (at(9, 5_000), 11)] {
        rebuild(&mut tree, &list(ScrollList::new(offset), children()));
        let (kept, _) = again(&tree, window, &kept, &mut fonts);
        assert!(kept.tree.boxes()[6].skipped);
        assert_eq!(place(&kept).anchor, at(0, 0));
        let (_, work) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
        assert!(work.laid >= laid, "{work:?}");
    }
}

#[test]
fn a_child_that_the_list_comes_to_on_its_way_can_fail_the_layout() {
    // The list looks for its place upwards from the last child and comes to the
    // one that is too wide, which is not in view in the end.
    let mut children = vec![fixed(50, 30); 10];
    children[5] = fixed((1 << 18) + 1, 30);
    let window = constraint(100, 100, 100, 100);
    let lay = |anchor| {
        let tree = build(&list(ScrollList::new(anchor), children.clone()));
        relayout(&tree, window, &TOKENS, &mut fonts(), 0, None).map(|(kept, _)| kept)
    };
    assert_eq!(lay(at(9, 5_000)).err(), Some(LayoutError::InputOutOfRange));
    assert_eq!(laid_children(&lay(at(0, 0)).unwrap()).len(), 4);
}

#[test]
fn a_skipped_child_neither_fails_a_layout_nor_gives_an_offset() {
    let mut fonts = fonts();
    let window = constraint(100, 100, 100, 100);
    let wide = fixed(500, 20);
    let children = |request| {
        let mut children = vec![fixed(50, 60); 3];
        children.push(scroll(Axis::X, request, wide.clone()));
        children
    };
    let mut tree = build(&list(ScrollList::default(), children(40)));
    let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    assert_eq!(kept.scroll_metrics().count(), 0);
    // In view, it has its offset.
    rebuild(&mut tree, &list(ScrollList::new(at(3, 0)), children(40)));
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    let metrics: Vec<_> = kept.scroll_metrics().map(|(_, at, ..)| at).collect();
    assert_eq!(metrics, [px(40)]);
    // Out of view again, a request out of its range is not looked at, whether
    // the list is laid out again or taken whole.
    rebuild(&mut tree, &list(ScrollList::default(), children(40)));
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    let id = tree.preorder()[4];
    tree.node_mut(id).unwrap().state = Fx::from_units((1 << 24) + 1);
    let (kept, work) = again(&tree, window, &kept, &mut fonts);
    assert_eq!(work, Work::default());
    // In view, it fails the layout.
    let asked = list(ScrollList::new(at(3, 0)), children(40));
    tree.rebuild(&view(&asked, 0)).unwrap();
    let failed = relayout(&tree, window, &TOKENS, &mut fonts, 0, Some(&kept));
    assert_eq!(failed.err(), Some(LayoutError::InputOutOfRange));
}

#[test]
fn a_control_that_was_skipped_is_laid_out_under_the_same_constraint() {
    // A list turns into a row under which the control gets the constraint of
    // size zero that its skipped box has.
    let mut fonts = fonts();
    let window = constraint(100, 10, 100, 10);
    let children = || vec![fixed(50, 30), column(Column::new(), vec![fixed(5, 5)])];
    let mut tree = build(&list(ScrollList::default(), children()));
    let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
    assert!(kept.tree.boxes()[2].skipped);
    let scrolls = Spec {
        part: Part::List(ScrollList::default()),
        children: children(),
    };
    let scrolls = Spec {
        part: Part::Scroll(Axis::Y, Fx::ZERO),
        ..scrolls
    };
    rebuild(&mut tree, &scrolls);
    let (kept, _) = again(&tree, window, &kept, &mut fonts);
    assert!(kept.tree.boxes().iter().all(|laid| !laid.skipped));
}

#[test]
fn a_place_beyond_its_range_is_refused() {
    let past = Fx::from_units(MAX_LAYOUT_INPUT.units() + 1);
    let asked = |offset| {
        ScrollList::new(ListAnchor {
            offset,
            ..ListAnchor::default()
        })
    };
    let lay = |offset| {
        let tree = build(&list(asked(offset), vec![fixed(1, 1)]));
        let window = constraint(10, 10, 10, 10);
        layout(&tree, window, &TOKENS, &mut fonts()).err()
    };
    assert_eq!(lay(past), Some(LayoutError::InputOutOfRange));
    assert_eq!(
        lay(Fx::from_units(-past.units())),
        Some(LayoutError::InputOutOfRange)
    );
    assert_eq!(lay(MAX_LAYOUT_INPUT), None);
    // A place that moves stops at the ends of the range.
    let far = at(3, 0).moved_up(MAX_LAYOUT_INPUT).moved_up(px(1));
    assert_eq!(far.offset.units(), -MAX_LAYOUT_INPUT.units());
    assert_eq!(at(3, 5).moved_up(px(-7)), at(3, 12));
}

/// Where the list puts its children, worked out from the heights of all of
/// them: the top of each, the end of each, and whether each is in view.
fn expected(
    heights: &[i64],
    gap: i64,
    height: i64,
    asked: (usize, i64),
    reveal: Option<usize>,
) -> Vec<(i64, i64, bool)> {
    let whole = |length: i64| (length + 63).div_euclid(64) * 64;
    let mut starts = Vec::new();
    let mut next = 0;
    for &height in heights {
        starts.push(next);
        next += whole(height).max(64) + gap;
    }
    let room = height.div_euclid(64) * 64;
    let range = (next - gap - room).max(0);
    let length = |at: usize| whole(heights[at]).max(64);
    let (anchor, offset) = asked;
    let mut scrolled = (starts[anchor] - offset.div_euclid(64) * 64).clamp(0, range);
    if let Some(at) = reveal {
        let spare = room - length(at);
        let top = (starts[at] - scrolled).clamp(spare.min(0), spare.max(0));
        scrolled = starts[at] - top;
        assert!((0..=range).contains(&scrolled));
    }
    let places = (0..heights.len()).map(|at| {
        let top = starts[at] - scrolled;
        let end = top + length(at);
        (top, end, end > 0 && top < height)
    });
    places.collect()
}

#[test]
fn random_lists_are_laid_out_as_if_all_children_were_and_stay_at_their_place() {
    let mut fonts = fonts();
    let mut rng = SplitMix64::new(SEED);
    let (mut moved, mut revealed, mut tall) = (0, 0, 0);
    for case in 0..4_000 {
        let count = 1 + rng.below(12);
        let heights: Vec<i64> = (0..count)
            .map(|_| match rng.below(5) {
                0 => 0,
                1 => rng.below(64 * 300) as i64,
                2 => 64 * rng.below(40) as i64,
                _ => rng.below(64 * 60) as i64,
            })
            .collect();
        let height = 64 + rng.below(64 * 160) as i32;
        let spacing = [None, Some(Space::Xs), Some(Space::M)][rng.below(3)];
        let gap = spacing.map_or(0, |space| i64::from(TOKENS.space(space).units()));
        assert_eq!(gap % 64, 0);
        let anchor = ListAnchor {
            key: Some(Key::new(rng.below(count) as u64)),
            index: 0,
            offset: Fx::from_units(rng.below(64 * 400) as i32 - 64 * 200),
        };
        let child = (rng.below(2) == 0).then(|| rng.below(count));
        let mut asked = ScrollList::new(anchor).reveal(child.map(|at| Key::new(at as u64)));
        asked.spacing = spacing;
        let children: Vec<Spec> = heights
            .iter()
            .map(|&height| Spec {
                part: Part::Fixed(Size::new(px(10), Fx::from_units(height as i32)).unwrap()),
                children: Vec::new(),
            })
            .collect();
        let window = Constraint::tight(Size::new(px(100), Fx::from_units(height)).unwrap());
        let mut tree = build(&list(asked, children.clone()));
        let (kept, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
        let anchor = (
            anchor.key.unwrap().get() as usize,
            i64::from(anchor.offset.units()),
        );
        let wanted = expected(&heights, gap, i64::from(height), anchor, child);
        let in_view = wanted.iter().filter(|(.., in_view)| *in_view).count();
        for (at, &(top, _, shows)) in wanted.iter().enumerate() {
            let laid = &kept.tree.boxes()[at + 1];
            if in_view > 0 {
                assert_eq!(!laid.skipped, shows, "case {case}, child {at}");
            }
            if !laid.skipped {
                assert_eq!(i64::from(laid.position.y.units()), top, "case {case}, {at}");
            }
        }
        let got = place(&kept);
        let first = wanted[0].0;
        assert_eq!(got.at_start, first == 0, "case {case}");
        let last = wanted.last().unwrap();
        let ends = last.1 <= whole_down(Fx::from_units(height));
        assert_eq!(got.at_end, ends && last.2, "case {case}");
        let fits = first == 0 && ends;
        moved += usize::from(first != 0);
        revealed += usize::from(child.is_some());
        tall += usize::from(child.is_some_and(|at| heights[at] > i64::from(height)));
        assert!(!fits || kept.tree.boxes().iter().all(|laid| !laid.skipped));
        // At the place that it got, with the child revealed or without, the list
        // is laid out as it is.
        for reveal in [None, child.map(|at| Key::new(at as u64))] {
            let mut stays = ScrollList::new(got.anchor).reveal(reveal);
            stays.spacing = spacing;
            rebuild(&mut tree, &list(stays, children.clone()));
            let (same, work) = again(&tree, window, &kept, &mut fonts);
            assert_eq!(same.tree, kept.tree, "case {case}");
            assert_eq!(work, Work::default(), "case {case}");
            let (whole, _) = relayout(&tree, window, &TOKENS, &mut fonts, 0, None).unwrap();
            assert_eq!(place(&whole), place(&same), "case {case}");
            assert_eq!(place(&whole).anchor, got.anchor, "case {case}");
        }
    }
    assert!(moved > 1_000 && revealed > 1_000 && tall > 100);
}
