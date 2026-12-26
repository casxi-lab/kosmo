//! Leaves and the boxes that a layout keeps of them: when two are equal and
//! what their hash covers, which content is given the boxes, the bounds of
//! the baseline, the debug form, and the font sizes that content reads.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::testing::font_set;
use crate::tokens::{Appearance, ContrastMode, FontTier, TOKENS};

/// A leaf and what a layout keeps of it can move to another thread and be
/// shared by threads: this does not compile otherwise.
const _: fn() = || {
    fn moved_and_shared<T: Send + Sync>() {}
    moved_and_shared::<Leaf>();
    moved_and_shared::<LaidLeaf>();
};

/// Content of a number of units: a square with sides of that length,
/// without the sign, and with its baseline at the number.
#[derive(Debug, PartialEq, Eq)]
struct Note(i32);

/// Other content with the same field, which measures as [`Note`] does and
/// keeps the same type of boxes.
#[derive(Debug, PartialEq, Eq)]
struct Card(i32);

/// The boxes of both: the width there was, and the width that the leaf of
/// the layout before had, when the content was given one. The content of a
/// control does not keep the latter; the tests read from it which leaf the
/// content was given.
#[derive(Debug, PartialEq, Eq)]
struct Widths {
    now: Fx,
    before: Option<Fx>,
}

/// Measures the content `units` of the type `T`.
fn square<T: Measure<Boxes = Widths>>(units: i32, cx: &MeasureContext<'_>) -> Measured<Widths> {
    let side = Fx::from_units(units.saturating_abs());
    Measured {
        size: Size::new(side, side).unwrap(),
        baseline: Fx::from_units(units),
        boxes: Widths {
            now: cx.max_width(),
            before: cx.previous::<T>().map(|(_, widths)| widths.now),
        },
    }
}

impl Measure for Note {
    type Boxes = Widths;

    fn measure(&self, _: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Widths> {
        square::<Note>(self.0, cx)
    }
}

impl Measure for Card {
    type Boxes = Widths;

    fn measure(&self, _: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Widths> {
        square::<Card>(self.0, cx)
    }
}

/// Content that counts in `compared` how often it is compared.
#[derive(Debug)]
struct Counted {
    value: i32,
    compared: Arc<AtomicUsize>,
}

impl PartialEq for Counted {
    fn eq(&self, other: &Counted) -> bool {
        self.compared.fetch_add(1, Ordering::Relaxed);
        self.value == other.value
    }
}

impl Eq for Counted {}

impl Measure for Counted {
    type Boxes = ();

    fn measure(&self, _: FontSize, _: &mut MeasureContext<'_>) -> Measured<()> {
        Measured {
            size: Size::ZERO,
            baseline: Fx::ZERO,
            boxes: (),
        }
    }
}

/// A hasher that keeps what is written to it.
#[derive(Default)]
struct Written(Vec<u8>);

impl Hasher for Written {
    fn finish(&self) -> u64 {
        0
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
}

/// What the hash of `value` covers.
fn hashed(value: &impl Hash) -> Vec<u8> {
    let mut hasher = Written::default();
    value.hash(&mut hasher);
    hasher.0
}

/// Measures `leaf` in a width of `width` units, with `previous` as the leaf
/// of the layout before.
fn measured(leaf: &Leaf, width: i32, previous: Option<&LaidLeaf>) -> Outcome {
    let mut fonts = font_set();
    let mut cx = MeasureContext::new(
        Fx::from_units(width),
        Fx::from_units(width),
        &TOKENS,
        &mut fonts,
        previous,
    );
    leaf.measure(FontSize::Body, &mut cx)
}

/// A leaf and its clone are one allocation, which is equal to itself
/// without a comparison of the content; two allocations are compared by
/// their contents.
#[test]
fn leaves_of_one_allocation_are_equal_without_comparing_the_content() {
    let compared = Arc::new(AtomicUsize::new(0));
    let leaf = |value| {
        Leaf::new(Counted {
            value,
            compared: Arc::clone(&compared),
        })
    };
    let first = leaf(1);
    let copy = first.clone();
    assert_eq!(first, copy);
    assert_eq!(compared.load(Ordering::Relaxed), 0);
    assert_eq!(first, leaf(1));
    assert_eq!(compared.load(Ordering::Relaxed), 1);
    assert_ne!(first, leaf(2));
    assert_eq!(compared.load(Ordering::Relaxed), 2);
}

/// Leaves in two allocations are equal when their contents have the same
/// type and the same value, and not when only the fields are alike.
#[test]
fn leaves_are_equal_when_their_contents_have_the_same_type_and_value() {
    assert_eq!(Leaf::new(Note(7)), Leaf::new(Note(7)));
    assert_ne!(Leaf::new(Note(7)), Leaf::new(Note(8)));
    assert_ne!(Leaf::new(Note(7)), Leaf::new(Card(7)));
    assert_ne!(Leaf::new(Card(7)), Leaf::new(Note(7)));
}

/// The hash of a leaf is that of the type of its content, so equal leaves
/// have equal hashes, and leaves that differ only in value do too.
#[test]
fn the_hash_of_a_leaf_covers_only_the_type_of_its_content() {
    let note = hashed(&TypeId::of::<Note>());
    assert_eq!(hashed(&Leaf::new(Note(7))), note);
    assert_eq!(hashed(&Leaf::new(Note(8))), note);
    let card = hashed(&TypeId::of::<Card>());
    assert_eq!(hashed(&Leaf::new(Card(7))), card);
    assert_ne!(note, card);
    // What a layout keeps of a leaf has the hash of the leaf.
    let laid = measured(&Leaf::new(Note(7)), 640, None).laid;
    assert_eq!(hashed(&laid), note);
}

/// A clone of a leaf, and what a layout keeps of it, hold the content of
/// the leaf and not a copy.
#[test]
fn a_clone_of_a_leaf_shares_its_content() {
    let leaf = Leaf::new(Note(7));
    let copy = leaf.clone();
    assert!(Arc::ptr_eq(&leaf.0, &copy.0));
    let laid = measured(&leaf, 640, None).laid;
    assert!(Arc::ptr_eq(&leaf.0, &laid.leaf.0));
}

/// What a layout keeps of a leaf is equal when both the content and the
/// boxes are, whatever their allocations.
#[test]
fn laid_leaves_are_equal_when_their_contents_and_boxes_are() {
    let leaf = Leaf::new(Note(7));
    let laid = measured(&leaf, 640, None).laid;
    assert_eq!(laid, laid.clone());
    assert_eq!(laid, measured(&leaf, 640, None).laid);
    assert_eq!(laid, measured(&Leaf::new(Note(7)), 640, None).laid);
    // The same content in another width, and other content in the same.
    assert_ne!(laid, measured(&leaf, 320, None).laid);
    assert_ne!(laid, measured(&Leaf::new(Note(8)), 640, None).laid);
    assert_ne!(laid, measured(&Leaf::new(Card(7)), 640, None).laid);
}

/// The boxes of content are given for its own type and not for another
/// one that keeps the same type of boxes, both to a reader of the layout and
/// to the content that is measured next.
#[test]
fn boxes_are_given_only_for_the_type_of_their_content() {
    let laid = measured(&Leaf::new(Note(7)), 640, None).laid;
    let widths = Widths {
        now: Fx::from_units(640),
        before: None,
    };
    assert_eq!(laid.get::<Note>(), Some((&Note(7), &widths)));
    assert_eq!(laid.get::<Card>(), None);
    let note = measured(&Leaf::new(Note(8)), 320, Some(&laid)).laid;
    let widths = Widths {
        now: Fx::from_units(320),
        before: Some(Fx::from_units(640)),
    };
    assert_eq!(note.get::<Note>(), Some((&Note(8), &widths)));
    let card = measured(&Leaf::new(Card(7)), 320, Some(&laid)).laid;
    let widths = Widths {
        now: Fx::from_units(320),
        before: None,
    };
    assert_eq!(card.get::<Card>(), Some((&Card(7), &widths)));
}

/// The baseline is cut to the largest layout input above and below the top
/// of the box. The size is handed on as the content gave it, for the
/// constraint to cut it and mark the overflow.
#[test]
fn the_baseline_is_cut_at_both_bounds_and_the_size_is_not() {
    let limit = MAX_LAYOUT_INPUT.units();
    for (units, baseline) in [
        (0, 0),
        (7, 7),
        (-7, -7),
        (limit, limit),
        (limit + 1, limit),
        (i32::MAX, limit),
        (-limit, -limit),
        (-limit - 1, -limit),
        (i32::MIN, -limit),
    ] {
        let outcome = measured(&Leaf::new(Note(units)), 640, None);
        assert_eq!(outcome.baseline.units(), baseline, "{units}");
        let side = Fx::from_units(units.saturating_abs());
        assert_eq!(outcome.size, Size::new(side, side).unwrap(), "{units}");
    }
}

/// The debug form of a leaf shows its content, and that of what a layout
/// keeps of it the content and the boxes.
#[test]
fn the_debug_form_shows_the_content_and_the_boxes() {
    let leaf = Leaf::new(Note(7));
    assert_eq!(format!("{leaf:?}"), "Leaf(Note(7))");
    let laid = measured(&leaf, 640, None).laid;
    assert_eq!(
        format!("{laid:?}"),
        "LaidLeaf { leaf: Leaf(Note(7)), \
         boxes: BoxesOf(Widths { now: Fx(640), before: None }) }"
    );
}

/// Content that keeps the sizes of text that it can use, in 1/64 pixel: the
/// font size and its two reductions, for small, body and large text.
#[derive(Debug, PartialEq, Eq)]
struct Sizes;

impl Measure for Sizes {
    type Boxes = [[i32; 3]; 3];

    fn measure(&self, _: FontSize, cx: &mut MeasureContext<'_>) -> Measured<[[i32; 3]; 3]> {
        Measured {
            size: Size::ZERO,
            baseline: Fx::ZERO,
            boxes: [FontSize::Small, FontSize::Body, FontSize::Large].map(|size| {
                [
                    cx.font_size(size),
                    cx.reduced_size(size, Reduction::First),
                    cx.reduced_size(size, Reduction::Second),
                ]
                .map(Fx::units)
            }),
        }
    }
}

/// The font sizes and the reduced sizes that content reads are those of the
/// table of tokens that the layout has, in a larger font tier too.
#[test]
fn content_reads_the_reduced_sizes_of_the_table_of_the_layout() {
    let large = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, FontTier::Large));
    for (tokens, sizes) in [
        (
            TOKENS,
            [[768, 553, 512], [1024, 737, 594], [1536, 1106, 891]],
        ),
        (
            large,
            [[960, 691, 557], [1280, 922, 742], [1920, 1382, 1114]],
        ),
    ] {
        let mut fonts = font_set();
        let mut cx = MeasureContext::new(
            Fx::from_units(640),
            Fx::from_units(640),
            &tokens,
            &mut fonts,
            None,
        );
        let laid = Leaf::new(Sizes).measure(FontSize::Body, &mut cx).laid;
        assert_eq!(laid.get::<Sizes>(), Some((&Sizes, &sizes)));
    }
}
