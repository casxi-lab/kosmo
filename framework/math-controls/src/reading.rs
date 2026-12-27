//! What a reader does with one result: the part of it that is selected and the
//! places in its long formulas that are opened. The selected part is found in the
//! layout, and so is the part beside it, with the two queries of the engine.

use core::iter;

use kosmo_math_layout::MathBoxes;
use kosmo_math_model::Origin;
use kosmo_math_model::display::DisplayItem;
use kosmo_math_model::number_format::NumberFormat;
use kosmo_math_model::presentation::{
    Omission, OmissionId, Opened, PresentationTree, ResultPart, ResultRange, ResultRole,
};
use kosmo_types::{Fx, Point, Rect, Size};

use crate::omissions::{OmissionStep, Omissions};

/// Where a reader goes from the selected part of a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReadingStep {
    /// To the first part inside.
    Inner,
    /// To the part around.
    Outer,
    /// To the part after, in reading order. The parts around it stay the same.
    /// After the whole value come its condition and its assumptions.
    Next,
    /// To the part before.
    Previous,
}

/// A part of a result to select, which [`ResultView::step`] gives and
/// [`ResultReading::select`] takes.
///
/// [`ResultView::step`]: crate::ResultView::step
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReadingPlace {
    range: ResultRange,
    /// The name of the place when the part is the mark of an omission.
    omission: Option<OmissionId>,
}

/// How a reader sees one result: in which notation its numbers are written, which
/// part of it is selected, and which places in its long formulas they opened.
///
/// It is presentation state, which the application keeps beside the result and
/// gives to [`ResultView::reading`]. What is selected and opened is about one value:
/// when another one is shown, the application calls [`ResultReading::clear`]. Nothing
/// here changes the text of the result or computes it again: what is copied is the
/// exact text in each notation.
///
/// One thing at most is selected. It is a part of a formula, or the mark that
/// stands for parts that are left out; going to a mark with
/// [`ResultView::step`] and with [`OmissionStep::Next`] is the same.
///
/// ```
/// use kosmo_math_controls::{OmissionStep, ResultReading};
/// use kosmo_math_model::display::{Content, DisplayItem};
/// use kosmo_math_model::version::Versions;
///
/// // A sum of 41 terms shows 10 of them, then 20, then all.
/// let item = DisplayItem {
///     versions: Versions::default(),
///     content: Content::Value(["x"; 41].join(" + ")),
/// };
/// let mut reading = ResultReading::new();
/// assert_eq!(reading.omissions(&item)[0].count(), 31);
/// assert!(reading.step(&item, OmissionStep::More));
/// assert_eq!(reading.omissions(&item)[0].count(), 21);
/// assert!(reading.step(&item, OmissionStep::More));
/// assert!(reading.omissions(&item).is_empty());
/// // Nothing is left to open, and one step takes the last one back.
/// assert!(!reading.step(&item, OmissionStep::More));
/// assert!(reading.step(&item, OmissionStep::Less));
/// assert_eq!(reading.omissions(&item)[0].count(), 21);
/// ```
///
/// [`ResultView::reading`]: crate::ResultView::reading
/// [`ResultView::step`]: crate::ResultView::step
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ResultReading {
    format: NumberFormat,
    omissions: Omissions,
    /// The selected part. When it is a mark, the omissions have its name too.
    selected: Option<ResultRange>,
    /// How often something was selected so far. The views around the result scroll
    /// to the selected part once for each.
    turn: u64,
}

impl ResultReading {
    /// Nothing is opened, and nothing is selected. Numbers are as their exact text
    /// has them.
    pub const fn new() -> ResultReading {
        ResultReading {
            format: NumberFormat::DEFAULT,
            omissions: Omissions::new(),
            selected: None,
            turn: 0,
        }
    }

    /// Closes every place and selects nothing, for another value. It is shown in the
    /// same format.
    pub fn clear(&mut self) {
        // The number of turns stays, so the next one is another one than the
        // views have seen.
        *self = ResultReading {
            turn: self.turn,
            format: self.format,
            ..ResultReading::new()
        };
    }

    /// How a value that is a number is written.
    pub const fn format(&self) -> NumberFormat {
        self.format
    }

    /// Writes a value that is a number in `format` from now on, also that of `item`,
    /// the result that is shown, if there is one.
    ///
    /// When its formula is another one then, every place in it is closed, since the
    /// places are those of one formula, and the smallest part around the selected one
    /// that is still shown is selected: of a numerator the whole number. When it is
    /// the same one, such as that of a sum or that of an integer as a decimal, what is
    /// opened and selected stays.
    ///
    /// ```
    /// use kosmo_math_controls::{OmissionStep, ResultReading};
    /// use kosmo_math_model::display::{Content, DisplayItem};
    /// use kosmo_math_model::number_format::{NumberFormat, NumberNotation};
    /// use kosmo_math_model::version::Versions;
    ///
    /// // An integer of 45 digits, of which 25 are left out.
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value("7".repeat(45)),
    /// };
    /// let mut reading = ResultReading::new();
    /// assert!(reading.step(&item, OmissionStep::More));
    /// assert!(reading.omissions(&item).is_empty());
    /// let format = |notation| NumberFormat { notation, ..NumberFormat::DEFAULT };
    /// // As a decimal it is the same, and with a power of ten it is short.
    /// reading.set_format(Some(&item), format(NumberNotation::Decimal));
    /// assert!(reading.omissions(&item).is_empty());
    /// reading.set_format(Some(&item), format(NumberNotation::Scientific));
    /// reading.set_format(Some(&item), format(NumberNotation::Fraction));
    /// assert_eq!(reading.omissions(&item).len(), 1);
    /// ```
    pub fn set_format(&mut self, item: Option<&DisplayItem>, format: NumberFormat) {
        let value_in = |format| {
            let parts = item?.parts_in(format).ok()?;
            parts.into_iter().find(is_value)
        };
        let earlier = value_in(self.format);
        self.format = format;
        let Some(value) = value_in(format) else {
            return;
        };
        if earlier.is_some_and(|earlier| earlier.tree() == value.tree()) {
            return;
        }
        let before = self.part();
        self.omissions = Omissions::new();
        match item.and_then(|item| self.omissions.shortened(item, format)) {
            Some((role, short)) => self.settle(before, role, short.tree(), short.omissions()),
            None => self.settle(before, value.role(), value.tree(), &[]),
        }
    }

    /// The places where parts of the value of `item` are left out, in reading
    /// order. There are none when its lines are shown as text.
    pub fn omissions(&self, item: &DisplayItem) -> Vec<Omission> {
        self.omissions.of(item, self.format)
    }

    /// The selected part, if there is one.
    pub const fn selected(&self) -> Option<ResultRange> {
        self.selected
    }

    /// The place whose mark is selected, if a mark is.
    pub const fn omission(&self) -> Option<OmissionId> {
        self.omissions.selected()
    }

    /// Selects the part at `place`, which the view of the result gave.
    pub fn select(&mut self, place: ReadingPlace) {
        self.set(Some(place.range), place.omission);
    }

    /// Selects the whole value of `item` and tells whether it has one. A state and
    /// an error have nothing to select, and nothing is selected then.
    ///
    /// When the value is a rounded number of which digits are left out, their mark is
    /// selected with it: the digits are none of its exact text, so the mark has no
    /// part of its own.
    pub fn select_value(&mut self, item: &DisplayItem) -> bool {
        let whole =
            |role, tree: &PresentationTree| range_of(role, *tree.outermost_parts().first()?);
        let (value, mark) = match self.omissions.shortened(item, self.format) {
            Some((role, value)) => {
                let range = whole(role, value.tree());
                let mut marks = value.omissions().iter();
                let mark =
                    marks.find(|own| range.is_some() && range_of(role, own.origin()) == range);
                (range, mark.map(Omission::id))
            }
            None => {
                let parts = item.parts_in(self.format).ok();
                let value = parts.and_then(|parts| parts.into_iter().find(is_value));
                (
                    value.and_then(|value| whole(value.role(), value.tree())),
                    None,
                )
            }
        };
        self.set(value, mark);
        value.is_some()
    }

    /// Selects nothing. What is opened stays open.
    pub fn deselect(&mut self) {
        self.omissions.select(None);
        self.selected = None;
    }

    /// Does `step` with the places of the result `item` where parts are left out,
    /// and tells whether there was a place for it.
    ///
    /// A mark that is selected stays so while anything is left out at its place;
    /// then the next one after it is selected, or without any the smallest part
    /// around what it left out. Another part that is selected stays so when a place
    /// is opened or closed, or gives way to the smallest part around it that is
    /// shown. When that is a rounded number of which digits are still left out, their
    /// mark is selected with it.
    pub fn step(&mut self, item: &DisplayItem, step: OmissionStep) -> bool {
        let part = self.part();
        if !self.omissions.step(item, self.format, step) {
            return false;
        }
        let Some((role, value)) = self.omissions.shortened(item, self.format) else {
            return false;
        };
        let range = |origin| range_of(role, origin);
        let named = self.omission();
        let mark = value.omissions().iter().find(|own| Some(own.id()) == named);
        let mark = mark.and_then(|own| Some((range(own.origin())?, own.id())));
        let is_opening = matches!(step, OmissionStep::More | OmissionStep::Less);
        match mark {
            Some((mark, id)) if part.is_none() || !is_opening => self.set(Some(mark), Some(id)),
            // The view draws a mark at a place that has no more to open.
            None if named.is_some() => self.set(self.selected, named),
            _ => self.settle(part, role, value.tree(), value.omissions()),
        }
        true
    }

    /// The selected part when it is no mark.
    fn part(&self) -> Option<ResultRange> {
        self.selected.filter(|_| self.omission().is_none())
    }

    /// Goes on with the smallest part around what is selected that `tree` shows, after
    /// the part of the role `role` was given another tree for the same text. The marks
    /// in it are those of `omissions`. A part of another role stays selected. The views
    /// around the result do not scroll to a part that stays, which `before` is: what
    /// [`ResultReading::part`] gave for the earlier tree. They do when a mark is
    /// selected with it from now on.
    ///
    /// The earlier tree does not bring back what was selected in it.
    fn settle(
        &mut self,
        before: Option<ResultRange>,
        role: ResultRole,
        tree: &PresentationTree,
        omissions: &[Omission],
    ) {
        let around = self.selected.and_then(|own| {
            if own.role != role {
                return Some(own);
            }
            range_of(role, tree.part_around(own.fragment)?)
        });
        let mut shown = omissions.iter();
        let mark = shown.find(|own| around.is_some() && range_of(role, own.origin()) == around);
        let mark = mark.map(Omission::id);
        // What a mark leaves out can be one part, such as the inner ones of many roots.
        // The mark gives way to it, and it to the mark, with the same range.
        if mark.is_some() || around != before {
            self.set(around, mark);
        } else {
            self.omissions.select(None);
        }
    }

    /// The places that are opened.
    pub(crate) const fn opened(&self) -> &Opened {
        self.omissions.opened()
    }

    /// How often something was selected so far.
    pub(crate) const fn turn(&self) -> u64 {
        self.turn
    }

    /// Selects `selected`, which is the mark of `omission` if there is one.
    fn set(&mut self, selected: Option<ResultRange>, omission: Option<OmissionId>) {
        self.omissions.select(omission);
        self.selected = selected;
        self.turn = self.turn.saturating_add(1);
    }
}

/// Whether `part` is the value.
pub(crate) fn is_value(part: &ResultPart) -> bool {
    matches!(part.role(), ResultRole::Value(_))
}

/// The range of the part of the role `role` that `origin` names.
fn range_of(role: ResultRole, origin: Origin) -> Option<ResultRange> {
    match origin {
        Origin::Fragment(fragment) => Some(ResultRange { role, fragment }),
        // The text of a result has no templates.
        Origin::Template(_) | Origin::Frame => None,
    }
}

/// The parts of a result as they are laid out, from the top.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LaidParts {
    parts: Vec<LaidPart>,
    /// What is selected of them.
    selected: Option<Selected>,
}

/// A value, a condition or assumptions as they are laid out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LaidPart {
    pub(crate) role: ResultRole,
    pub(crate) shown: ShownPart,
}

/// How a part of a result is drawn.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ShownPart {
    Formula {
        /// What the formula shows, with a note beside each mark.
        tree: PresentationTree,
        /// The marks in it.
        marks: Vec<(Origin, OmissionId)>,
        boxes: Box<MathBoxes>,
        /// The top left corner of the formula in the leaf.
        at: Point,
    },
    /// Text, of which nothing but all of it can be selected.
    Text { whole: Option<Origin> },
}

impl LaidPart {
    /// `part` as text.
    pub(crate) fn text(part: &ResultPart) -> LaidPart {
        LaidPart {
            role: part.role(),
            shown: ShownPart::Text {
                whole: part.tree().outermost_parts().first().copied(),
            },
        }
    }

    /// The formula, if the part is one.
    pub(crate) fn boxes(&self) -> Option<&MathBoxes> {
        match &self.shown {
            ShownPart::Formula { boxes, .. } => Some(boxes),
            ShownPart::Text { .. } => None,
        }
    }

    /// The part that shows what `reading` has selected, if it is in here: the one
    /// itself, or the smallest one around it when it is not shown.
    fn selected(&self, reading: &ResultReading) -> Option<Origin> {
        let selected = reading.selected().filter(|own| own.role == self.role)?;
        match &self.shown {
            ShownPart::Text { whole } => *whole,
            ShownPart::Formula { tree, .. } => tree.part_around(selected.fragment),
        }
    }

    /// The outermost parts.
    fn outermost(&self) -> Vec<Origin> {
        match &self.shown {
            ShownPart::Formula { tree, .. } => tree.outermost_parts(),
            ShownPart::Text { whole } => whole.iter().copied().collect(),
        }
    }

    /// The parts inside `part`.
    fn inside(&self, part: Origin) -> Vec<Origin> {
        match &self.shown {
            ShownPart::Formula { tree, .. } => tree.parts_inside(part),
            ShownPart::Text { .. } => Vec::new(),
        }
    }

    /// The part around `part`.
    fn outside(&self, part: Origin) -> Option<Origin> {
        match &self.shown {
            ShownPart::Formula { tree, .. } => tree.part_outside(part),
            ShownPart::Text { .. } => None,
        }
    }

    /// Whether the reader who goes to the box of `part` finds it there. A sign that
    /// is not drawn, such as the product of `2x`, and typed spaces have an empty box
    /// between two others, and are passed over.
    fn is_found(&self, part: Origin) -> bool {
        let ShownPart::Formula { boxes, .. } = &self.shown else {
            return true;
        };
        let at = |rect: &Rect| {
            let half = |length: Fx| Fx::from_units(length.units() / 2);
            let (width, height) = (rect.size().width(), rect.size().height());
            let middle = rect.origin().translated(half(width), half(height))?;
            #[cfg(feature = "call-probes")]
            kosmo_testkit::probe!("kosmo-math-layout::origin_at");
            boxes.origin_at(middle)
        };
        // What is in the middle of the part can be a part of it.
        rects_of(boxes, part).iter().filter_map(at).any(|found| {
            iter::successors(Some(found), |own| self.outside(*own)).any(|own| own == part)
        })
    }

    /// The rectangles behind `part` of a formula in the coordinates of the leaf, one
    /// for each line that it is on. A text has none.
    fn ground(&self, part: Origin) -> Vec<Rect> {
        let ShownPart::Formula { boxes, at, .. } = &self.shown else {
            return Vec::new();
        };
        let moved = |rect: &Rect| {
            let origin = rect.origin().translated(at.x, at.y)?;
            Some(Rect::new(origin, rect.size()))
        };
        rects_of(boxes, part).iter().filter_map(moved).collect()
    }

    /// What selects `part`.
    fn place(&self, part: Origin) -> Option<ReadingPlace> {
        let marks: &[(Origin, OmissionId)] = match &self.shown {
            ShownPart::Formula { marks, .. } => marks,
            ShownPart::Text { .. } => &[],
        };
        let mark = marks.iter().find(|(origin, _)| *origin == part);
        Some(ReadingPlace {
            range: range_of(self.role, part)?,
            omission: mark.map(|(_, id)| *id),
        })
    }
}

/// The boxes of what shows `part` in the formula `boxes`.
fn rects_of(boxes: &MathBoxes, part: Origin) -> Vec<Rect> {
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-math-layout::boxes_of");
    boxes.boxes_of(&part)
}

/// What is selected of the parts of a result.
#[derive(Debug, PartialEq, Eq)]
struct Selected {
    /// The number of the part, and what of it.
    part: usize,
    origin: Origin,
    /// The rectangles behind it in the coordinates of the leaf.
    ground: Vec<Rect>,
}

/// The most rectangles behind the selected part. One that is on more lines has one
/// rectangle behind all lines but the first ones and the last, so that the frame of
/// a window has room for them.
pub(crate) const MAX_GROUND_RECTS: usize = 32;

impl LaidParts {
    /// `parts` with what `reading` has selected of them. The rectangles behind it are
    /// `text` when it is text.
    pub(crate) fn new(parts: Vec<LaidPart>, reading: &ResultReading, text: Vec<Rect>) -> LaidParts {
        let mut found = parts.iter().enumerate();
        let found = found.find_map(|(at, part)| Some((at, part, part.selected(reading)?)));
        let selected = found.map(|(number, part, origin)| {
            let ground = match &part.shown {
                ShownPart::Formula { .. } => part.ground(origin),
                ShownPart::Text { .. } => text,
            };
            Selected {
                part: number,
                origin,
                ground: bounded(ground),
            }
        });
        LaidParts { parts, selected }
    }

    /// The formulas of the parts.
    pub(crate) fn formulas(&self) -> impl Iterator<Item = &MathBoxes> {
        self.parts.iter().filter_map(LaidPart::boxes)
    }

    /// The rectangles behind the selected part.
    pub(crate) fn ground(&self) -> &[Rect] {
        self.selected.as_ref().map_or(&[], |own| &own.ground)
    }

    /// The smallest rectangle around them.
    pub(crate) fn extent(&self) -> Option<Rect> {
        around(self.ground())
    }

    /// Where `step` goes from the selected part. `None` when nothing is there, or
    /// when nothing is selected.
    pub(crate) fn step(&self, step: ReadingStep) -> Option<ReadingPlace> {
        let selected = self.selected.as_ref()?;
        let (part, origin) = self.beside(selected.part, selected.origin, step)?;
        self.parts.get(part)?.place(origin)
    }

    /// Where `step` goes from `origin` in the part `number`: the number of the part
    /// there, and what of it.
    fn beside(&self, number: usize, origin: Origin, step: ReadingStep) -> Option<(usize, Origin)> {
        let own = self.parts.get(number)?;
        let outer = own.outside(origin);
        let here = |parts: Vec<Origin>| parts.into_iter().map(move |part| (number, part));
        let places: Vec<(usize, Origin)> = match (step, outer) {
            (ReadingStep::Outer, _) => return outer.map(|outer| (number, outer)),
            (ReadingStep::Inner, _) => here(own.inside(origin)).collect(),
            (_, Some(outer)) => here(own.inside(outer)).collect(),
            (_, None) => {
                let parts = self.parts.iter().enumerate();
                let all =
                    parts.map(|(at, part)| part.outermost().into_iter().map(move |own| (at, own)));
                all.flatten().collect()
            }
        };
        let is_here = |place: &(usize, Origin)| *place == (number, origin);
        let is_found = |(at, part): &(usize, Origin)| {
            self.parts.get(*at).is_some_and(|own| own.is_found(*part))
        };
        let at = places.iter().position(is_here);
        match step {
            ReadingStep::Previous => places.get(..at?)?.iter().rev().copied().find(is_found),
            ReadingStep::Next => places.get(at? + 1..)?.iter().copied().find(is_found),
            _ => places.into_iter().find(is_found),
        }
    }

    /// About as many bytes as it takes up.
    pub(crate) fn bytes(&self) -> usize {
        let parts = self.parts.iter().map(|part| {
            let own = match &part.shown {
                // The nodes of the tree are those of the boxes.
                ShownPart::Formula { marks, boxes, .. } => {
                    let marks = marks.len() * size_of::<(Origin, OmissionId)>();
                    size_of::<MathBoxes>() + boxes.bytes() + marks
                }
                ShownPart::Text { .. } => 0,
            };
            size_of::<LaidPart>() + own
        });
        parts.sum::<usize>() + size_of_val(self.ground())
    }
}

/// `rects`, which are below each other, with one rectangle around those that are
/// more than [`MAX_GROUND_RECTS`].
fn bounded(mut rects: Vec<Rect>) -> Vec<Rect> {
    if rects.len() > MAX_GROUND_RECTS
        && let Some(last) = rects.pop()
    {
        let middle = around(&rects.split_off(MAX_GROUND_RECTS - 2));
        rects.extend(middle);
        rects.push(last);
    }
    rects
}

/// The smallest rectangle around `rects`, or `None` when there is none or when an
/// edge does not fit.
fn around(rects: &[Rect]) -> Option<Rect> {
    let edges = |rect: &Rect| {
        let (x, y) = (rect.origin().x.units(), rect.origin().y.units());
        let (width, height) = (rect.size().width().units(), rect.size().height().units());
        Some([x, y, x.checked_add(width)?, y.checked_add(height)?])
    };
    let (first, rest) = rects.split_first()?;
    let [left, top, right, bottom] = rest.iter().try_fold(edges(first)?, |around, rect| {
        let own = edges(rect)?;
        Some([
            around[0].min(own[0]),
            around[1].min(own[1]),
            around[2].max(own[2]),
            around[3].max(own[3]),
        ])
    })?;
    let point = Point::new(Fx::from_units(left), Fx::from_units(top));
    let width = Fx::from_units(right.checked_sub(left)?);
    let height = Fx::from_units(bottom.checked_sub(top)?);
    Some(Rect::new(point, Size::new(width, height)?))
}

#[cfg(test)]
mod tests;
