//! Measured leaves: layout leaves whose content measures itself, with the
//! boxes that the layout keeps of them for drawing and for keys.

use std::any::{Any, TypeId};
use std::fmt::{self, Debug};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use kosmo_text::FontSet;
use kosmo_types::{Fx, Rect, Size};

use crate::layout::MAX_LAYOUT_INPUT;
use crate::tokens::{FontSize, Reduction, Tokens};

/// The content of a measured leaf together with the way it is measured.
///
/// A control whose layout node is [`Node::Measured`](crate::Node::Measured)
/// gives the layout pass a [`Leaf`] of such a value; the pass measures it
/// and keeps the result, and the control draws from it through
/// [`DrawContext::measured`](crate::DrawContext::measured) without computing
/// it again.
///
/// The value of the content is its identity: a layout compares it with the
/// content of the layout before and measures again only when they differ, so
/// `Eq` has to see everything of the content that `measure` reads.
pub trait Measure: Debug + Eq + Send + Sync + 'static {
    /// What the layout keeps of the measured content, for drawing and for
    /// the keys of the next round. It is compared by value, as layouts are.
    type Boxes: Debug + Eq + Send + Sync + 'static;

    /// Measures the content at the font size token `size`.
    ///
    /// The result depends only on the content, on `size` and on what `cx`
    /// gives: a measure reads no clock, no state of a control and no
    /// application data, so the same input gives the same boxes. It can be
    /// called with any width from zero to [`MAX_LAYOUT_INPUT`].
    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Self::Boxes>;

    /// The place in the content that the user moved to, if there is one. The
    /// scroll containers around the leaf bring it into view when the number of
    /// its move is another one than the last that the control gave. There is none
    /// by default.
    fn reveal(&self, boxes: &Self::Boxes) -> Option<Reveal> {
        let _ = boxes;
        None
    }

    /// The bytes that the content and `boxes` count where layouts are kept, no
    /// fewer than what they take up. By default they are those of the two
    /// values without anything that these point to.
    fn bytes(&self, boxes: &Self::Boxes) -> usize {
        size_of_val(self) + size_of_val(boxes)
    }
}

/// A place that the scroll containers around a measured leaf bring into view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reveal {
    /// The place, in the coordinates of the leaf's box.
    pub rect: Rect,
    /// The number of the move that led there. The containers scroll once for
    /// each number, so the user can scroll away from the place afterwards, and
    /// a change of the width does not bring it back.
    pub turn: u64,
}

/// What measuring the content of a leaf gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measured<B> {
    /// The natural size of the content. A side beyond [`MAX_LAYOUT_INPUT`]
    /// is cut to it. What the control draws outside its box is clipped, so
    /// the size includes everything that has to be seen. A round draws the leaf
    /// at most half a pixel away from its box, and clips it at the whole pixels
    /// around it there.
    pub size: Size,
    /// The baseline, from the top of the box, by which a row aligns the
    /// leaf. It is cut to [`MAX_LAYOUT_INPUT`] above and below the top. A round
    /// draws the leaf with it and with the left edge on whole pixels.
    pub baseline: Fx,
    /// What the layout keeps for drawing and for keys.
    pub boxes: B,
}

/// A shared [`Measure`] value whose type is erased, which a control holds in
/// its value and gives in [`Node::Measured`](crate::Node::Measured).
///
/// Two leaves are equal when they are the same allocation, or when their
/// contents have the same type and value; the hash covers only the type.
/// Cloning a leaf shares its content.
#[derive(Clone)]
pub struct Leaf(Arc<dyn Content>);

impl Leaf {
    /// The leaf of `content`.
    pub fn new<T: Measure>(content: T) -> Leaf {
        Leaf(Arc::new(content))
    }

    /// The content, if it is a `T`.
    fn content<T: Measure>(&self) -> Option<&T> {
        self.any().downcast_ref()
    }

    fn any(&self) -> &dyn Any {
        &*self.0
    }

    /// Measures the content at `size` with what `cx` gives.
    pub(crate) fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Outcome {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::measured_leaf");
        let (size, baseline, boxes) = self.0.measure_erased(size, cx);
        let lowest = Fx::from_units(-MAX_LAYOUT_INPUT.units());
        Outcome {
            size,
            baseline: baseline.max(lowest).min(MAX_LAYOUT_INPUT),
            laid: LaidLeaf {
                leaf: self.clone(),
                boxes,
            },
        }
    }
}

impl PartialEq for Leaf {
    fn eq(&self, other: &Leaf) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.same(other.any())
    }
}

impl Eq for Leaf {}

impl Hash for Leaf {
    fn hash<H: Hasher>(&self, state: &mut H) {
        type_of(self.any()).hash(state);
    }
}

impl Debug for Leaf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Leaf").field(&self.0).finish()
    }
}

/// The type of the value behind `value`.
fn type_of(value: &dyn Any) -> TypeId {
    value.type_id()
}

/// A [`Measure`] value without its type.
trait Content: Any + Debug + Send + Sync {
    /// Whether `other` has the type and the value of this content.
    fn same(&self, other: &dyn Any) -> bool;

    fn measure_erased(
        &self,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> (Size, Fx, Arc<dyn AnyBoxes>);

    /// The place to bring into view, when `boxes` are those of this content.
    fn reveal_erased(&self, boxes: &dyn Any) -> Option<Reveal>;

    /// The bytes that this content and `boxes` count.
    fn bytes_erased(&self, boxes: &dyn Any) -> usize;
}

impl<T: Measure> Content for T {
    fn same(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<T>() == Some(self)
    }

    fn measure_erased(
        &self,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> (Size, Fx, Arc<dyn AnyBoxes>) {
        let measured = self.measure(size, cx);
        let boxes = BoxesOf::<T>(measured.boxes);
        (measured.size, measured.baseline, Arc::new(boxes))
    }

    fn reveal_erased(&self, boxes: &dyn Any) -> Option<Reveal> {
        let boxes: &BoxesOf<T> = boxes.downcast_ref()?;
        self.reveal(&boxes.0)
    }

    fn bytes_erased(&self, boxes: &dyn Any) -> usize {
        let boxes: Option<&BoxesOf<T>> = boxes.downcast_ref();
        boxes.map_or(0, |boxes| self.bytes(&boxes.0))
    }
}

/// The boxes of content of type `T`. Their type names `T`, so the boxes
/// of one content type are never taken for those of another that keeps the
/// same type of boxes.
#[derive(Debug)]
struct BoxesOf<T: Measure>(T::Boxes);

/// The boxes of content without its type.
trait AnyBoxes: Any + Debug + Send + Sync {
    /// Whether `other` has the type and the value of these boxes.
    fn same(&self, other: &dyn Any) -> bool;
}

impl<T: Measure> AnyBoxes for BoxesOf<T> {
    fn same(&self, other: &dyn Any) -> bool {
        other
            .downcast_ref::<BoxesOf<T>>()
            .is_some_and(|other| other.0 == self.0)
    }
}

/// The result of [`Leaf::measure`]. The constraint of the leaf cuts the
/// size; the baseline is already within its bound.
pub(crate) struct Outcome {
    pub(crate) size: Size,
    pub(crate) baseline: Fx,
    pub(crate) laid: LaidLeaf,
}

/// A measured leaf as a layout tree keeps it: the leaf and its boxes, both
/// shared. It is compared by value and hashed by type, as a [`Leaf`] is.
#[derive(Clone)]
pub(crate) struct LaidLeaf {
    leaf: Leaf,
    boxes: Arc<dyn AnyBoxes>,
}

impl LaidLeaf {
    /// The content and its boxes, if the content is a `T`.
    pub(crate) fn get<T: Measure>(&self) -> Option<(&T, &T::Boxes)> {
        let boxes: &BoxesOf<T> = self.any_boxes().downcast_ref()?;
        Some((self.leaf.content()?, &boxes.0))
    }

    /// The place in the content to bring into view.
    pub(crate) fn reveal(&self) -> Option<Reveal> {
        self.leaf.0.reveal_erased(self.any_boxes())
    }

    /// The bytes that the content and its boxes count.
    pub(crate) fn bytes(&self) -> usize {
        self.leaf.0.bytes_erased(self.any_boxes())
    }

    fn any_boxes(&self) -> &dyn Any {
        &*self.boxes
    }
}

impl PartialEq for LaidLeaf {
    fn eq(&self, other: &LaidLeaf) -> bool {
        self.leaf == other.leaf
            && (Arc::ptr_eq(&self.boxes, &other.boxes) || self.boxes.same(other.any_boxes()))
    }
}

impl Eq for LaidLeaf {}

impl Hash for LaidLeaf {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.leaf.hash(state);
    }
}

impl Debug for LaidLeaf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaidLeaf")
            .field("leaf", &self.leaf)
            .field("boxes", &self.boxes)
            .finish()
    }
}

/// Everything that [`Measure::measure`] reads besides the content and its
/// font size token: the width there is, the table of design tokens, the
/// font set and the leaf of the layout before.
pub struct MeasureContext<'a> {
    max_width: Fx,
    wrap_width: Fx,
    tokens: &'a Tokens,
    fonts: &'a mut FontSet,
    previous: Option<&'a LaidLeaf>,
    #[cfg(feature = "call-probes")]
    parts: u64,
    #[cfg(feature = "call-probes")]
    skip_leaf_reuse: bool,
}

impl<'a> MeasureContext<'a> {
    pub(crate) fn new(
        max_width: Fx,
        wrap_width: Fx,
        tokens: &'a Tokens,
        fonts: &'a mut FontSet,
        previous: Option<&'a LaidLeaf>,
    ) -> MeasureContext<'a> {
        MeasureContext {
            max_width,
            wrap_width,
            tokens,
            fonts,
            previous,
            #[cfg(feature = "call-probes")]
            parts: 0,
            #[cfg(feature = "call-probes")]
            skip_leaf_reuse: false,
        }
    }

    /// The largest width that the leaf's box can take. It is
    /// [`MAX_LAYOUT_INPUT`] where the parent sets no limit, as a row does,
    /// and can be zero. Wider content overflows its box.
    pub fn max_width(&self) -> Fx {
        self.max_width
    }

    /// The width that lines should fit into, which is at most
    /// [`MeasureContext::max_width`]. It is smaller in a scroll container that
    /// [wraps](crate::Scroll::wrapping): that shows this width at a time, and
    /// scrolls to what cannot be broken.
    pub fn wrap_width(&self) -> Fx {
        self.wrap_width
    }

    /// The font set of the round, to lay text out with.
    pub fn fonts(&mut self) -> &mut FontSet {
        self.fonts
    }

    /// The value of the font size token `size`.
    pub fn font_size(&self, size: FontSize) -> Fx {
        self.tokens.font_size(size)
    }

    /// The value of the font size token `size` reduced by `step`: 72% or
    /// 58% of [`MeasureContext::font_size`], rounded to the nearest 1/64
    /// pixel, and at least 8 pixels.
    ///
    /// The control of the leaf can draw glyphs at the reduced size of every
    /// font size token, besides the font sizes themselves; the drawing pass
    /// refuses these sizes from any other control.
    pub fn reduced_size(&self, size: FontSize, step: Reduction) -> Fx {
        self.tokens.reduced_size(size, step)
    }

    /// The leaf that was at this place in the last layout, with its boxes,
    /// if it is of the same type and was measured with the same font set.
    ///
    /// It only saves work: the boxes are the same with it and without it.
    /// The layout before may have had other content, another font size, width
    /// or table of tokens, so content that takes parts of the old boxes over
    /// keeps in its boxes what they were measured from, and compares.
    pub fn previous<T: Measure>(&self) -> Option<(&'a T, &'a T::Boxes)> {
        #[cfg(feature = "call-probes")]
        if self.skip_leaf_reuse {
            return None;
        }
        self.previous.and_then(LaidLeaf::get)
    }

    /// Adds `count` measured sub-parts to the pass total reported by
    /// [`Runtime::leaf_parts`](crate::Runtime::leaf_parts). It exists only with
    /// the feature `call-probes`, which only the command line turns on.
    #[cfg(feature = "call-probes")]
    pub fn count_parts(&mut self, count: u64) {
        self.parts = self.parts.saturating_add(count);
    }

    /// Total sub-parts reported through [`MeasureContext::count_parts`] during
    /// this leaf measurement.
    #[cfg(feature = "call-probes")]
    pub(crate) fn counted_parts(&self) -> u64 {
        self.parts
    }

    /// When `skip` is `true`, [`MeasureContext::previous`] returns `None` so
    /// tests can verify that work-count gates fail without leaf reuse.
    #[cfg(feature = "call-probes")]
    pub(crate) fn set_skip_leaf_reuse(&mut self, skip: bool) {
        self.skip_leaf_reuse = skip;
    }
}

#[cfg(test)]
mod tests;
