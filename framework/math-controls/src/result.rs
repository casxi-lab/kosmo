//! The result view: the display value of a result slot, a value as a leaf that
//! sets its formulas in two dimensions and anything else as a text leaf.

use core::ops::Range;
use std::fmt::Write as _;

use kosmo_controls::State;
use kosmo_math_layout::MathBoxes;
use kosmo_math_model::Origin;
use kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_math_model::number_format::NumberFormat;
use kosmo_math_model::presentation::{
    NodeKind, OmissionId, Opened, PresentationTree, ResultPart, Shortened, shorten_value,
};
use kosmo_math_model::version::Versions;
use kosmo_platform::accesskit::{self, Role};
use kosmo_text::{Line, Paragraph, SANS, TextStyle};
use kosmo_types::{Fx, Point, Rect, Size};
use kosmo_ui::{
    App, Catalog, ColorToken, Context, Control, DrawContext, Font, FontSize, Kind, Leaf, Locale,
    Measure, MeasureContext, Measured, MessageId, Node, Reveal, Shown, Text,
};

use crate::math_view::{
    Drawing, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, Overhang, noted, typeset, width_of,
};
use crate::reading::{
    LaidPart, LaidParts, ReadingPlace, ReadingStep, ResultReading, ShownPart, is_value,
};
use crate::settings::{item_in, say_rounded};

/// The most bytes that the result view shows of the texts of a result: of
/// its value, its condition and its assumptions together, each after the
/// colon of its line. A longer text keeps its longest beginning that ends on
/// a UTF-8 character boundary within its part of the bound, followed by
/// ` ... (L bytes)` with its length `L`, as `DisplayItem::lines_within`
/// writes it. The bound applies to the result's own texts before escaping,
/// and `L` is their length. That of a number in another notation is the text of the
/// number as it is shown there.
///
/// The bound is smaller than the display model's `MAX_DISPLAY_BYTES`, so
/// that every glyph of a result fits one display list: a rendering of
/// 65,536 bytes of text lays out as about as many glyphs, more than the
/// items that a display list holds.
pub const MAX_VIEW_BYTES: usize = 4_096;

/// The most bytes that the view shows of the text of an approximate result. The
/// glyphs of both results fit in what a result draws.
const MAX_APPROXIMATE_BYTES: usize = 256;

/// The result view: the display value that a result slot gives, empty,
/// current or stale, at `FontSize::Body`.
///
/// A value, its condition and its assumptions each start with the head of
/// their line in Fira Sans, and the formula stands behind it in two
/// dimensions, or below it where there is no room beside it. A part that has
/// no structure in two dimensions, such as a value that is not read back, is a
/// line of text, and so is one that nests deeper than 64 levels or that the
/// engine does not set. A state and an error are text always.
///
/// Parts of a long value are left out: many terms, factors or digits between
/// those at both ends, and the inner ones of many levels. A mark stands in
/// their place, with the number of them beside it. A condition and assumptions
/// are always whole.
///
/// One part of the result can be selected: the whole value, its condition or its
/// assumptions, or a part of a formula, down to a single number, name or sign, or
/// the mark that stands for parts that are left out. A part that is a line of text
/// is selected as a whole. What is selected, and what the reader opened, is in the
/// [`ResultReading`] that the application gives with [`ResultView::reading`], and
/// [`ResultView::step`] says where an arrow key goes from there. The selected part
/// has a ground in `ColorToken::Selection`, a rectangle on each line that it is on,
/// but one behind all lines in the middle when there are more than 32. The scroll
/// views around the control show it once after each step.
///
/// A formula that is wider than the view is broken into lines, and when a line
/// is too wide even then, all formulas of the result are set one step smaller.
/// What cannot be broken and is still too wide is seen by scrolling to the
/// side, in a scroll view that [wraps]. When everything together is beyond
/// [`MAX_MATH_NODES`], [`MAX_MATH_COMMANDS`] or [`MAX_MATH_ITEMS`], less of the
/// value is shown, and an opened place that does not fit says so. A result that
/// is beyond them with as little of its value as can be shown is text.
///
/// [wraps]: kosmo_controls::ScrollView::wrapping
/// [`MAX_MATH_NODES`]: crate::MAX_MATH_NODES
///
/// The view takes nothing but the display value of the slot, and it reads
/// neither the editing structure nor the versions of the region: the slot
/// has judged the result. A current or stale result shows its lines, the
/// first with the value, the state or the error and one each for a condition
/// and for assumptions, with ` (source S, settings T[, stale])` after their
/// heads, their texts bounded by [`MAX_VIEW_BYTES`] and every character
/// outside 0x20 to 0x7E written as `\u{h}`, its code point in lowercase
/// hexadecimal digits, as the line-mode terminal writes its lines. An error
/// that [`explanation_of`] explains gets a last line with the explanation
/// when the application gives it one with [`ResultView::explained`]. These
/// lines are the text of the view, which its accessibility node has and which
/// it draws where it sets no formula. A formula shows its characters as they
/// are and is not cut at that bound. A current value or state is drawn
/// in `ColorToken::Text`, a current error or an output line that could not
/// be read in `ColorToken::Error`, and any stale result in
/// `ColorToken::TextSecondary`. An empty slot gives an empty leaf, which
/// draws nothing and takes no room. A result that is not there yet is the line
/// `pending (source S, settings T)` in `ColorToken::TextSecondary`, for when
/// there is no older result to show: see [`ResultView::waiting`]. The place of
/// an error is shown only as the text of the rendering, such as
/// ` at items 3..6`, and never marked on the line being edited.
///
/// A value that is a number is written in the notation of the
/// [`ResultReading`], as [`DisplayItem::parts_in`] does. A rounded number stands
/// after ≈, and the text of the view has the word `approximately` before it, in the
/// language of the view. An exact number has neither, in no notation.
///
/// Its accessibility node is a `Role::Status` named by its name, whose
/// value is the text of the view, whether or not it is drawn in two
/// dimensions and whatever is left out, and which has no value for an empty
/// slot. The view has no presentation state of its own and handles no
/// command, so the control enum of an application that wants keys to go
/// through a result handles them itself. It shares `kosmo_controls::State`
/// with the basic controls so that one control enum of an application holds
/// both.
///
/// ```
/// use kosmo_math_controls::ResultView;
/// use kosmo_math_model::display::{Content, DisplayItem};
/// use kosmo_math_model::version::{SettingsVersion, Versions};
/// use kosmo_ui::{ColorToken, ResultSlot, Shown, Tagged};
///
/// let item = DisplayItem {
///     versions: Versions::default(),
///     content: Content::Value("1/2".to_string()),
/// };
/// let versions = item.versions;
/// let mut slot: ResultSlot<DisplayItem, u64> = ResultSlot::new();
/// let _ = slot.deliver(Tagged { value: item, versions, submission: 1 }, versions, Some(&1));
///
/// let view = ResultView::new("Result", slot.shown(versions, Some(&1)));
/// assert_eq!(view.text(), Some("value (source 0, settings 0): 1/2"));
/// assert_eq!(view.color(), Some(ColorToken::Text));
///
/// // After the settings changed, the same result is shown as stale.
/// let changed = Versions { settings: SettingsVersion::new(1), ..versions };
/// let view = ResultView::new("Result", slot.shown(changed, Some(&1)));
/// assert_eq!(view.text(), Some("value (source 0, settings 0, stale): 1/2"));
/// assert_eq!(view.color(), Some(ColorToken::TextSecondary));
///
/// assert_eq!(ResultView::new("Result", Shown::Empty).text(), None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResultView {
    name: String,
    /// What the view shows, or `None` for an empty slot.
    shown: Option<Lines>,
    /// The message that explains the error that the view shows.
    explanation: Option<MessageId>,
}

/// The exact result of a request, which can have an approximate one below it: see
/// [`ResultView::with_approximate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exact<'a> {
    /// It is not there yet, and no older one is. The versions are those of the
    /// request.
    Waiting(Versions),
    /// It is what the result slot gives.
    Shown(Shown<'a, DisplayItem>),
}

/// The lines of a result.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Lines {
    /// The lines as text, separated by line feeds, those of an approximate result
    /// last.
    text: String,
    /// Where the lines of the exact result end in it.
    end: usize,
    color: ColorToken,
    /// The leaf that sets the lines of a value, `None` for a result that is no
    /// value, which is drawn as `text`.
    leaf: Option<Leaf>,
}

impl ResultView {
    /// The view named `name` of the display value `shown` of a result
    /// slot, with nothing opened and the numbers beside the marks in English.
    pub fn new(name: impl Into<String>, shown: Shown<'_, DisplayItem>) -> ResultView {
        ResultView::reading(name, shown, &ResultReading::new(), Locale::En)
    }

    /// The view named `name` of the display value `shown` of a result slot, with
    /// what `reading` opened and selected in it, and the numbers beside the marks in
    /// the language `locale`.
    ///
    /// ```
    /// use kosmo_math_controls::{OmissionStep, ResultReading, ResultView};
    /// use kosmo_math_model::display::{Content, DisplayItem};
    /// use kosmo_math_model::version::Versions;
    /// use kosmo_ui::{Locale, Shown};
    ///
    /// let sum = ["x"; 41].join(" + ");
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value(sum.clone()),
    /// };
    /// let mut reading = ResultReading::new();
    /// reading.step(&item, OmissionStep::More);
    /// let shown = Shown::Current(&item);
    /// let view = ResultView::reading("Result", shown, &reading, Locale::De);
    /// // What is left out is not drawn, but the text has all of it.
    /// assert_eq!(view.text(), Some(&*format!("value (source 0, settings 0): {sum}")));
    /// ```
    pub fn reading(
        name: impl Into<String>,
        shown: Shown<'_, DisplayItem>,
        reading: &ResultReading,
        locale: Locale,
    ) -> ResultView {
        ResultView::of(
            name.into(),
            Exact::Shown(shown),
            Shown::Empty,
            reading,
            locale,
        )
    }

    /// The view named `name` of a result that is not there yet, with the versions
    /// `versions` of its request. Nothing in it can be selected. While an older
    /// result is there, the application shows that one, as a stale result.
    ///
    /// ```
    /// use kosmo_math_controls::ResultView;
    /// use kosmo_math_model::version::Versions;
    /// use kosmo_ui::ColorToken;
    ///
    /// let view = ResultView::waiting("Result", Versions::default());
    /// assert_eq!(view.text(), Some("pending (source 0, settings 0)"));
    /// assert_eq!(view.color(), Some(ColorToken::TextSecondary));
    /// ```
    pub fn waiting(name: impl Into<String>, versions: Versions) -> ResultView {
        let exact = Exact::Waiting(versions);
        ResultView::of(
            name.into(),
            exact,
            Shown::Empty,
            &ResultReading::new(),
            Locale::En,
        )
    }

    /// The view named `name` of the exact result `exact` with the approximate one
    /// `approximate` of the same request below it, always in this order. The line of
    /// the approximate one begins with `approximate` in place of what it is, has the
    /// colour of the lines above it, shows at most 256 bytes of its text and cannot
    /// be selected. `reading` and `locale` are about the exact one, as in
    /// [`ResultView::reading`].
    ///
    /// ```
    /// use kosmo_math_controls::{Exact, ResultReading, ResultView};
    /// use kosmo_math_model::display::{Content, DisplayItem};
    /// use kosmo_math_model::version::Versions;
    /// use kosmo_ui::{Locale, Shown};
    ///
    /// let value = |text: &str| DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Value(text.to_string()),
    /// };
    /// let (third, near) = (value("1/3"), value("0.333"));
    /// let view = |exact| {
    ///     let near = Shown::Current(&near);
    ///     ResultView::with_approximate("Result", exact, near, &ResultReading::new(), Locale::En)
    /// };
    /// assert_eq!(
    ///     view(Exact::Shown(Shown::Current(&third))).text(),
    ///     Some("value (source 0, settings 0): 1/3\napproximate (source 0, settings 0): 0.333")
    /// );
    /// // The approximate one can be there first.
    /// assert_eq!(
    ///     view(Exact::Waiting(Versions::default())).text(),
    ///     Some("pending (source 0, settings 0)\napproximate (source 0, settings 0): 0.333")
    /// );
    /// ```
    pub fn with_approximate(
        name: impl Into<String>,
        exact: Exact<'_>,
        approximate: Shown<'_, DisplayItem>,
        reading: &ResultReading,
        locale: Locale,
    ) -> ResultView {
        ResultView::of(name.into(), exact, approximate, reading, locale)
    }

    /// The view named `name` of both results.
    fn of(
        name: String,
        exact: Exact<'_>,
        approximate: Shown<'_, DisplayItem>,
        reading: &ResultReading,
        locale: Locale,
    ) -> ResultView {
        let approximate = item_of(approximate);
        let below = approximate.map_or_else(Vec::new, |(item, freshness)| {
            approximate_lines(item, freshness)
        });
        let color_of = |content, freshness| match freshness {
            Freshness::Current => current_color(content),
            Freshness::Stale => ColorToken::TextSecondary,
        };
        let shown = match exact {
            Exact::Waiting(versions) => {
                let (source, settings) = (versions.source.get(), versions.settings.get());
                let text = format!("pending (source {source}, settings {settings})");
                Some((vec![text], ColorToken::TextSecondary, None))
            }
            Exact::Shown(shown) => item_of(shown).map(|(item, freshness)| {
                let color = color_of(&item.content, freshness);
                let lines = lines_of(item, freshness, reading.format(), locale);
                (lines, color, Some((item, freshness)))
            }),
        };
        let shown = shown.or_else(|| {
            let (item, freshness) = approximate?;
            Some((Vec::new(), color_of(&item.content, freshness), None))
        });
        let exact = shown.as_ref().and_then(|(_, _, exact)| *exact);
        ResultView {
            name,
            explanation: exact
                .and_then(|(item, _)| item.content.error_kind())
                .and_then(explanation_of),
            shown: shown.map(|(mut lines, color, exact)| {
                let end = lines.join("\n").len();
                let own = lines.clone();
                lines.extend_from_slice(&below);
                let is_value = |item: &DisplayItem| {
                    matches!(item.content, Content::Value(_) | Content::Answer(_))
                };
                let value = exact.filter(|(item, _)| is_value(item));
                Lines {
                    text: lines.join("\n"),
                    end,
                    color,
                    leaf: value.map(|(item, _)| {
                        Leaf::new(Value {
                            item: item.clone(),
                            lines: own,
                            below,
                            reading: reading.clone(),
                            locale,
                        })
                    }),
                }
            }),
        }
    }

    /// Where `step` goes from the part that is selected, in the layout of the last
    /// round, for [`ResultReading::select`]. A sign that is not drawn, such as the product
    /// of `2x`, and typed spaces are passed over. `None` when nothing is there, when
    /// nothing is selected, and when the layout [is out of date], where a control that
    /// handles a key [puts it off].
    ///
    /// [is out of date]: Context::is_outdated
    /// [puts it off]: Context::defer
    pub fn step<A: App>(
        &self,
        step: ReadingStep,
        cx: &Context<'_, A, State>,
    ) -> Option<ReadingPlace> {
        let (_, laid) = cx.measured::<Value>()?;
        laid.parts.step(step)
    }

    /// The view with a line that explains its error behind the one with the error,
    /// when it shows an error that [`explanation_of`] explains; otherwise the view
    /// as it is. `text` gives the text of the message in the language of the
    /// interface, which is shown as it is.
    ///
    /// ```
    /// use kosmo_math_controls::ResultView;
    /// use kosmo_math_model::Place;
    /// use kosmo_math_model::display::{Content, DisplayItem, ErrorKind};
    /// use kosmo_math_model::version::Versions;
    /// use kosmo_ui::{Catalog, Locale, Shown};
    ///
    /// let catalog = Catalog::builtin(Locale::En)?;
    /// let item = DisplayItem {
    ///     versions: Versions::default(),
    ///     content: Content::Error {
    ///         kind: ErrorKind::OutsideDomain,
    ///         place: Place::Line,
    ///         characters: None,
    ///     },
    /// };
    /// let view = ResultView::new("Result", Shown::Current(&item))
    ///     .explained(|id| catalog.format(id, &[]).unwrap_or_default());
    /// assert_eq!(
    ///     view.text(),
    ///     Some(
    ///         "error (source 0, settings 0): OutsideDomain on the whole line\n\
    ///          A function or the operation is not defined for this input"
    ///     )
    /// );
    /// # Ok::<(), kosmo_ui::L10nError>(())
    /// ```
    pub fn explained(mut self, text: impl FnOnce(MessageId) -> String) -> ResultView {
        if let (Some(shown), Some(id)) = (&mut self.shown, self.explanation.take()) {
            shown.text.insert_str(shown.end, &format!("\n{}", text(id)));
        }
        self
    }

    /// The view's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text of the view, its lines separated by line feeds, or `None` for
    /// an empty slot.
    pub fn text(&self) -> Option<&str> {
        self.shown.as_ref().map(|shown| shown.text.as_str())
    }

    /// The colour token in which the view draws its text, or `None` for an
    /// empty slot.
    pub fn color(&self) -> Option<ColorToken> {
        self.shown.as_ref().map(|shown| shown.color)
    }
}

/// The message that explains an error of the kind `kind` to a user, for the
/// kinds that have one: `OutsideDomain`, `VariableMismatch`,
/// `InvalidInterval`, `ContradictoryAssumptions` and `InvalidBinding`.
pub fn explanation_of(kind: &ErrorKind) -> Option<MessageId> {
    match kind {
        ErrorKind::OutsideDomain => Some(MessageId::ErrorOutsideDomain),
        ErrorKind::VariableMismatch => Some(MessageId::ErrorVariableMismatch),
        ErrorKind::InvalidInterval => Some(MessageId::ErrorInvalidInterval),
        ErrorKind::ContradictoryAssumptions => Some(MessageId::ErrorContradictoryAssumptions),
        ErrorKind::InvalidBinding => Some(MessageId::ErrorInvalidBinding),
        _ => None,
    }
}

/// The lines of `item` with its number in `format` within [`MAX_VIEW_BYTES`], each
/// escaped. The word before a rounded number is in the language `locale`, and is not
/// escaped.
fn lines_of(
    item: &DisplayItem,
    freshness: Freshness,
    format: NumberFormat,
    locale: Locale,
) -> Vec<String> {
    let written = item_in(item, format);
    let (item, is_rounded) = match &written {
        Some((written, is_rounded)) => (written, *is_rounded),
        None => (item, false),
    };
    let lines = item.lines_within(freshness, MAX_VIEW_BYTES);
    let mut lines: Vec<String> = lines.iter().map(|line| escape(line)).collect();
    if let Some(first) = lines.first_mut().filter(|_| is_rounded) {
        *first = say_rounded(first, &approximately(locale));
    }
    lines
}

/// The word before a rounded number in the language `locale`.
fn approximately(locale: Locale) -> String {
    // The built-in catalogs are whole, which their tests check.
    let catalog = Catalog::builtin(locale).ok();
    let word = catalog.and_then(|catalog| catalog.format(MessageId::CalcApproximately, &[]).ok());
    word.unwrap_or_else(|| "approximately".to_string())
}

/// The lines of the approximate result `item`, each escaped. The first begins with
/// `approximate` and says nothing about what kind of result it is.
fn approximate_lines(item: &DisplayItem, freshness: Freshness) -> Vec<String> {
    let mut lines = item.lines_within(freshness, MAX_APPROXIMATE_BYTES);
    if let Some(first) = lines.first_mut()
        && let Some(end) = first.find(" (")
    {
        first.replace_range(..end, "approximate");
    }
    lines.iter().map(|line| escape(line)).collect()
}

/// The result that a slot shows, if there is one.
fn item_of(shown: Shown<'_, DisplayItem>) -> Option<(&DisplayItem, Freshness)> {
    match shown {
        Shown::Empty => None,
        Shown::Current(item) => Some((item, Freshness::Current)),
        Shown::Stale(item) => Some((item, Freshness::Stale)),
    }
}

/// The colour token of a current result of `content`.
fn current_color(content: &Content) -> ColorToken {
    match content {
        Content::Error { .. } | Content::ErrorAt { .. } | Content::Unreadable(_) => {
            ColorToken::Error
        }
        // A value, a state, and a kind that a later release adds.
        _ => ColorToken::Text,
    }
}

/// `text` with every character outside 0x20 to 0x7E written as `\u{h}`.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if (' '..='~').contains(&c) {
            escaped.push(c);
        } else {
            // Writing into a `String` does not fail.
            let _ = write!(escaped, "\\u{{{:x}}}", u32::from(c));
        }
    }
    escaped
}

/// The content of the leaf of a value.
#[derive(Debug, PartialEq, Eq)]
struct Value {
    item: DisplayItem,
    /// Its lines, as many as it has parts.
    lines: Vec<String>,
    /// The lines of the approximate result below it.
    below: Vec<String>,
    reading: ResultReading,
    /// The language of the numbers beside the marks.
    locale: Locale,
}

/// What a result view keeps of the layout of a value, in the coordinates of
/// its leaf.
#[derive(Debug, Default, PartialEq, Eq)]
struct Laid {
    /// The value, its condition and its assumptions, with what is selected of them.
    parts: LaidParts,
    /// The paragraphs with their top left corners.
    texts: Vec<(Point, Paragraph)>,
    drawing: Drawing,
}

impl Measure for Value {
    type Boxes = Laid;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Laid> {
        let laid = self.typeset(size, cx);
        let mut laid = laid.unwrap_or_else(|| self.text_alone(size, cx));
        // What is wider than the room for lines is seen by scrolling there, so
        // its width has no limit but that of the leaf.
        let width = laid.size.width();
        let room = if width <= cx.wrap_width() {
            cx.wrap_width()
        } else {
            cx.max_width()
        };
        laid.size = Size::new(whole_width(width, room), laid.size.height()).unwrap_or(laid.size);
        laid
    }

    fn reveal(&self, laid: &Laid) -> Option<Reveal> {
        Some(Reveal {
            rect: laid.parts.extent()?,
            turn: self.reading.turn(),
        })
    }

    fn bytes(&self, laid: &Laid) -> usize {
        let texts = match &self.item.content {
            Content::Value(text) => text.len(),
            Content::Answer(answer) => {
                let others = [&answer.condition, &answer.assumptions];
                let others = others.into_iter().flatten().map(String::len);
                answer.text.len() + others.sum::<usize>()
            }
            // Nothing else has a leaf.
            _ => 0,
        };
        let paragraphs = laid.texts.iter().map(|(_, text)| text.bytes());
        size_of::<Value>()
            + size_of::<Laid>()
            + texts
            + self.lines.iter().map(String::len).sum::<usize>()
            + self.below.iter().map(String::len).sum::<usize>()
            + laid.parts.bytes()
            + paragraphs.sum::<usize>()
            + laid.drawing.bytes()
    }
}

impl Value {
    /// The parts of the value below each other, or `None` when no part is set in two
    /// dimensions or all together are beyond a bound.
    fn typeset(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Measured<Laid>> {
        let parts = self.item.parts_in(self.reading.format()).ok()?;
        if parts.len() != self.lines.len() {
            return None;
        }
        // The value with these steps, and the parts with it if they can be drawn.
        let mut set = |opened: &Opened| {
            let value = shorten_value(&parts, opened)?;
            let can_show_less = opened.refusing_last(&value).is_some();
            let laid = self.set(&parts, &value, can_show_less, size, cx);
            Some((value, laid))
        };
        let mut opened = self.reading.opened().clone();
        let (_, mut laid) = set(&opened)?;
        if laid.is_none() {
            // Without any step it is drawn, or never.
            set(&Opened::new())?.1?;
        }
        while laid.is_none() {
            // The bounds of the presentation tree hold for each value here, but
            // the drawing is too long. As with those bounds, the first step that
            // is too much for the ones before it is refused, and the steps after
            // it stay. Every step shows more, so the search halves them.
            let (mut fits, mut beyond) = (0, opened.steps());
            while beyond - fits > 1 {
                let middle = fits.midpoint(beyond);
                match set(&opened.first(middle))?.1 {
                    Some(_) => fits = middle,
                    None => beyond = middle,
                }
            }
            let (value, _) = set(&opened.first(beyond))?;
            // The note that no more fits is longer. When it is too much as well,
            // the value is drawn as before the step.
            opened = match opened.refusing_last(&value) {
                Some(refused) if set(&refused.first(beyond))?.1.is_some() => refused,
                _ => opened.first(fits),
            };
            laid = set(&opened)?.1;
        }
        laid
    }

    /// The `parts` below each other with `value` for the value among them.
    /// `None` when no part is set in two dimensions, when all together are
    /// beyond a bound, and when the value is not set although less of it `can`
    /// be shown.
    fn set(
        &self,
        parts: &[ResultPart],
        value: &Shortened,
        can_show_less: bool,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<Measured<Laid>> {
        let tree = noted(value, self.locale);
        let trees = parts.iter().map(|part| match is_value(part) {
            true => &tree,
            false => part.tree(),
        });
        let trees: Vec<_> = trees
            .map(|tree| has_structure(tree).then_some(tree))
            .collect();
        let previous = cx.previous::<Value>().map(|(_, laid)| &laid.parts);
        let previous: Vec<&MathBoxes> =
            previous.into_iter().flat_map(LaidParts::formulas).collect();
        let formulas = set_each(&trees, size, &previous, cx);
        let is_missing = |(part, formula): (&ResultPart, &Option<MathBoxes>)| {
            is_value(part) && formula.is_none() && has_structure(part.tree())
        };
        if can_show_less && parts.iter().zip(&formulas).any(is_missing) {
            return None;
        }
        let marks = value.omissions().iter();
        let marks: Vec<_> = marks.map(|own| (own.origin(), own.id())).collect();
        let mut rows = Rows::default();
        let rows_of = parts.iter().zip(&trees).zip(&self.lines).zip(formulas);
        for (((part, tree), line), formula) in rows_of {
            let formula = formula.zip(*tree).map(|(boxes, tree)| {
                let marks = if is_value(part) {
                    marks.clone()
                } else {
                    Vec::new()
                };
                Formula::new(boxes, tree, marks, cx)
            });
            let is_selected = self.is_selected(part);
            rows.add(part, line, formula, is_selected, size, cx)?;
        }
        for line in &self.below {
            rows.text(paragraph(line, size, cx)?)?;
        }
        rows.finish(&self.reading)
    }

    /// Whether `part` is what is selected, or holds it.
    fn is_selected(&self, part: &ResultPart) -> bool {
        self.reading
            .selected()
            .is_some_and(|own| own.role == part.role())
    }

    /// The leaf with nothing but text, its lines and those of the approximate
    /// result, which is as large as a text leaf.
    fn text_alone(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Laid> {
        let all: Vec<&str> = self
            .lines
            .iter()
            .chain(&self.below)
            .map(String::as_str)
            .collect();
        let text = all.join("\n");
        let paragraph = paragraph(&text, size, cx);
        let extent = paragraph
            .as_ref()
            .and_then(|paragraph| Size::new(paragraph.width(), paragraph.height()));
        let parts = self.item.parts_in(self.reading.format()).ok();
        let parts = parts
            .filter(|parts| parts.len() == self.lines.len())
            .unwrap_or_default();
        let mut ground = Vec::new();
        let mut start = 0;
        for (part, line) in parts.iter().zip(&self.lines) {
            if let Some(paragraph) = paragraph.as_ref().filter(|_| self.is_selected(part)) {
                let range = start + head_of(line).len()..start + line.len();
                ground = behind(&text, range, paragraph, Point::default(), cx);
            }
            start += line.len() + 1;
        }
        let parts = parts.iter().map(LaidPart::text).collect();
        Measured {
            size: extent.unwrap_or(Size::ZERO),
            baseline: paragraph.as_ref().map_or(Fx::ZERO, first_baseline),
            boxes: Laid {
                parts: LaidParts::new(parts, &self.reading, ground),
                texts: paragraph
                    .map(|paragraph| (Point::default(), paragraph))
                    .into_iter()
                    .collect(),
                drawing: Drawing::default(),
            },
        }
    }
}

/// The layout of each of `trees`, as [`typeset`] sets them together, `None` for
/// a part without a formula and for one that the engine does not set.
fn set_each(
    trees: &[Option<&PresentationTree>],
    size: FontSize,
    previous: &[&MathBoxes],
    cx: &mut MeasureContext<'_>,
) -> Vec<Option<MathBoxes>> {
    let mut trees = trees.to_vec();
    let all = |trees: &[Option<&PresentationTree>], cx: &mut MeasureContext<'_>| {
        let formulas: Vec<_> = trees.iter().flatten().copied().collect();
        typeset(&formulas, size, previous, cx)
    };
    let formulas = all(&trees, cx).or_else(|| {
        // One that is not set must not take the others with it.
        for tree in &mut trees {
            *tree = tree.filter(|tree| typeset(&[tree], size, &[], cx).is_some());
        }
        all(&trees, cx)
    });
    let mut formulas = formulas.into_iter().flatten();
    let formulas = trees.iter().map(|tree| tree.and_then(|_| formulas.next()));
    formulas.collect()
}

/// Whether `tree` is more than one text.
fn has_structure(tree: &PresentationTree) -> bool {
    !matches!(tree.root().kind(), NodeKind::Text(_))
}

/// The paragraph `text` as a text leaf at the size `size` lays it out.
fn paragraph(text: &str, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Paragraph> {
    let most = cx.wrap_width();
    let style = TextStyle::new(SANS, cx.font_size(size)).ok()?;
    cx.fonts().layout(text, style, Some(most)).ok()
}

/// The first baseline of `paragraph`, from its top.
fn first_baseline(paragraph: &Paragraph) -> Fx {
    let first = paragraph.lines().first();
    first.map_or(Fx::ZERO, |line| line.baseline())
}

/// The head of `line` with the space behind it: everything in front of the text of
/// a value, a condition or assumptions.
pub(crate) fn head_of(line: &str) -> &str {
    let end = line.find("): ").map_or(0, |end| end + 3);
    &line[..end]
}

/// The rectangles behind the bytes `range` of `text`, which `paragraph` shows with
/// its top left corner at `at`: one for each line that shows any of them, as high as
/// the line and without the spaces at its end.
fn behind(
    text: &str,
    range: Range<usize>,
    paragraph: &Paragraph,
    at: Point,
    cx: &mut MeasureContext<'_>,
) -> Vec<Rect> {
    let lines = paragraph.lines();
    let count = i32::try_from(lines.len()).unwrap_or(i32::MAX).max(1);
    let height = Fx::from_units(paragraph.height().units() / count);
    let first = first_baseline(paragraph);
    let mut behind = |line: &Line| {
        let start = line.text().start;
        let shown = text.get(line.text())?.trim_end();
        let from = range.start.max(start) - start;
        let to = range.end.min(start + shown.len()).checked_sub(start)?;
        if from >= to {
            return None;
        }
        let mut x = |byte| cx.fonts().caret_x(shown, paragraph.style(), byte).ok();
        let (left, right) = (x(from)?, x(to)?);
        let top = line.baseline().checked_sub(first)?;
        let size = Size::new(right.checked_sub(left)?, height)?;
        Some(Rect::new(at.translated(left, top)?, size))
    };
    lines.iter().filter_map(&mut behind).collect()
}

/// A formula and the room that it needs.
struct Formula {
    boxes: MathBoxes,
    /// What it shows.
    tree: PresentationTree,
    /// The marks of what is left out of it.
    marks: Vec<(Origin, OmissionId)>,
    /// How far its ink reaches beyond its left end, in whole pixels.
    left: Fx,
    /// Its width in 1/64 pixel with the ink that reaches beyond its ends.
    width: i32,
}

impl Formula {
    /// The formula `boxes`, which shows `tree` with the marks `marks`.
    fn new(
        boxes: MathBoxes,
        tree: &PresentationTree,
        marks: Vec<(Origin, OmissionId)>,
        cx: &mut MeasureContext<'_>,
    ) -> Formula {
        let overhang = Overhang::of(&boxes, cx);
        Formula {
            left: overhang.left,
            width: width_of(&boxes, overhang),
            boxes,
            tree: tree.clone(),
            marks,
        }
    }
}

/// The parts of a value below each other. Every baseline is a number of whole
/// pixels below the first one, and every left edge is on a whole pixel, so all
/// of them are on whole pixels when the leaf is drawn.
///
/// The lengths are in 1/64 pixel and far from the largest of their type: a
/// value has at most three parts, a formula is at most 2^18 pixels high, and a
/// text has fewer than 2^16 lines.
#[derive(Debug, Default)]
struct Rows {
    parts: Vec<LaidPart>,
    texts: Vec<(Point, Paragraph)>,
    drawing: Drawing,
    /// The rectangles behind the selected part when it is text.
    ground: Vec<Rect>,
    width: i32,
    /// The first baseline, `None` before the first row.
    first: Option<i32>,
    /// The baseline of the last row and how far the row reaches below it.
    baseline: i32,
    below: i32,
}

impl Rows {
    /// Adds `part`, which has the line `line`: its formula behind the head of the
    /// line, or below it when there is no room, or the line when it has no
    /// formula, with the place of its text when it `is_selected`. `None` when a place
    /// does not fit the numeric representation or all formulas together have too many
    /// items.
    fn add(
        &mut self,
        part: &ResultPart,
        line: &str,
        formula: Option<Formula>,
        is_selected: bool,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<()> {
        let head = head_of(line);
        let Some(formula) = formula.filter(|_| !head.is_empty()) else {
            self.parts.push(LaidPart::text(part));
            let at = self.text(paragraph(line, size, cx)?)?;
            if let Some((_, paragraph)) = self.texts.last().filter(|_| is_selected) {
                self.ground = behind(line, head.len()..line.len(), paragraph, at, cx);
            }
            return Some(());
        };
        let head = paragraph(head.trim_end(), size, cx)?;
        let em = cx.font_size(size).units();
        // A little room above and below, so that a line of a fraction does
        // not touch the row next to it.
        let room = em / 8;
        let top = formula.boxes.baseline().units();
        let mut above = top + room;
        let mut below = formula.boxes.size().height().units() - top + room;
        let mut x = to_pixel(head.width().units() + em / 4);
        // A formula in several lines uses the whole width, below its head.
        let is_beside = head.lines().len() == 1
            && formula.boxes.breaks() == 0
            && x + formula.width <= cx.wrap_width().units();
        if is_beside {
            let line = first_baseline(&head).units();
            above = above.max(line);
            below = below.max(head.height().units() - line);
            let baseline = self.start(above, below);
            self.place(head, baseline)?;
        } else {
            x = 0;
            self.text(head)?;
            self.start(above, below);
        }
        let at = Point::new(
            Fx::from_units(x).checked_add(formula.left)?,
            Fx::from_units(self.baseline - top),
        );
        self.drawing.add(&formula.boxes, at, MAX_MATH_ITEMS, cx)?;
        self.width = self.width.max(x + formula.width);
        self.parts.push(LaidPart {
            role: part.role(),
            shown: ShownPart::Formula {
                tree: formula.tree,
                marks: formula.marks,
                boxes: Box::new(formula.boxes),
                at,
            },
        });
        Some(())
    }

    /// Adds a row that is `paragraph`, and gives its top left corner.
    fn text(&mut self, paragraph: Paragraph) -> Option<Point> {
        let above = first_baseline(&paragraph).units();
        let baseline = self.start(above, paragraph.height().units() - above);
        self.place(paragraph, baseline)
    }

    /// Starts a row that reaches `above` above its baseline and `below` below
    /// it, and gives the baseline.
    fn start(&mut self, above: i32, below: i32) -> i32 {
        self.baseline = match self.first {
            Some(_) => self.baseline + to_pixel(self.below + above),
            None => above,
        };
        self.first.get_or_insert(above);
        self.below = below;
        self.baseline
    }

    /// Puts `paragraph` at the left edge with its first line on `baseline`, and gives
    /// its top left corner.
    fn place(&mut self, paragraph: Paragraph, baseline: i32) -> Option<Point> {
        let top = Fx::from_units(baseline).checked_sub(first_baseline(&paragraph))?;
        self.width = self.width.max(paragraph.width().units());
        let at = Point::new(Fx::ZERO, top);
        self.texts.push((at, paragraph));
        Some(at)
    }

    /// The leaf with all rows, or `None` when none has a formula or all
    /// together are beyond a bound. What `reading` has selected is in it.
    fn finish(self, reading: &ResultReading) -> Option<Measured<Laid>> {
        let glyphs = self.texts.iter().flat_map(|(_, text)| text.lines());
        let glyphs: usize = glyphs.map(|line| line.glyphs().len()).sum();
        let bounded = self.texts.len() + self.drawing.commands() <= MAX_MATH_COMMANDS
            && glyphs + self.drawing.items() <= MAX_MATH_ITEMS;
        if !bounded || self.parts.iter().all(|part| part.boxes().is_none()) {
            return None;
        }
        Some(Measured {
            size: Size::new(
                Fx::from_units(self.width),
                Fx::from_units(self.baseline + self.below),
            )?,
            baseline: Fx::from_units(self.first?),
            boxes: Laid {
                parts: LaidParts::new(self.parts, reading, self.ground),
                texts: self.texts,
                drawing: self.drawing,
            },
        })
    }
}

/// The width of a leaf that takes `width`: up to the next whole pixel, as far as
/// `room` goes. A scroll view is as wide as the leaf in it and clips there, and
/// an edge inside a pixel would dim what the leaf draws in this pixel.
fn whole_width(width: Fx, room: Fx) -> Fx {
    let whole = Fx::from_units(to_pixel(width.units()));
    whole.min(room).max(width)
}

/// `length` in 1/64 pixel, up to the next whole pixel.
fn to_pixel(length: i32) -> i32 {
    let pixel = Fx::UNITS_PER_PIXEL;
    (length + pixel - 1).div_euclid(pixel) * pixel
}

impl<A: App> Control<A> for ResultView {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("result")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        match &self.shown {
            None => Node::Empty,
            Some(Lines {
                leaf: Some(leaf), ..
            }) => Node::Measured {
                leaf,
                size: FontSize::Body,
            },
            Some(Lines { text, color, .. }) => {
                Node::Text(Text::new(text, Font::Sans, FontSize::Body).color(*color))
            }
        }
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Status);
        node.set_label(self.name.as_str());
        if let Some(text) = self.text() {
            node.set_value(text);
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::result_view");
        let Some(shown) = &self.shown else {
            return;
        };
        let color = cx.color(shown.color);
        if let Some(laid) = cx.measured::<Value>() {
            for rect in laid.parts.ground() {
                cx.fill_rect(*rect, ColorToken::Selection);
            }
            for (at, text) in &laid.texts {
                // The place was made from the layout of the same text, so the
                // glyphs fit there.
                if let Ok(run) = text.run(*at, color) {
                    cx.draw(run);
                }
            }
            laid.drawing.draw(shown.color, ColorToken::Error, cx);
        } else if let Some(text) = cx.text() {
            // The run starts at the box's origin, which moves no glyph, so its
            // positions stay those that the layout pass gave the paragraph and
            // the run cannot fail.
            if let Ok(run) = text.paragraph.run(Point::default(), color) {
                cx.draw(run);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_width_goes_up_to_a_whole_pixel_within_the_room() {
        let whole = |width, room| {
            let [width, room] = [width, room].map(Fx::from_units);
            whole_width(width, room).units()
        };
        assert_eq!([whole(65, 640), whole(127, 640), whole(128, 640)], [128; 3]);
        // The room can end inside a pixel, and what does not fit stays as wide
        // as it is, so that its overflow shows.
        assert_eq!([whole(100, 110), whole(110, 110)], [110; 2]);
        assert_eq!(whole(120, 110), 120);
    }

    #[test]
    fn characters_outside_printable_ascii_are_escaped() {
        assert_eq!(escape("1/2 + x^2"), "1/2 + x^2");
        assert_eq!(escape(" ~"), " ~");
        assert_eq!(
            escape("a\u{1f}b\u{7f}c\u{85}d\u{202e}e\u{e9}\u{1f600}\n"),
            "a\\u{1f}b\\u{7f}c\\u{85}d\\u{202e}e\\u{e9}\\u{1f600}\\u{a}"
        );
    }
}
