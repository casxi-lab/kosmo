//! The result view: the display value of a result slot, a value as a leaf that
//! sets its formulas in two dimensions and anything else as a text leaf.

use std::fmt::Write as _;

use kosmo_controls::State;
use kosmo_math_layout::MathBoxes;
use kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_math_model::presentation::{NodeKind, PresentationTree};
use kosmo_platform::accesskit::{self, Role};
use kosmo_text::{Paragraph, SANS, TextStyle};
use kosmo_types::{Fx, Point, Size};
use kosmo_ui::{
    App, ColorToken, Control, DrawContext, Font, FontSize, Kind, Leaf, Measure, MeasureContext,
    Measured, MessageId, Node, Shown, Text,
};

use crate::math_view::{
    Drawing, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_MATH_NODES, Overhang, typeset,
};

/// The most bytes that the result view shows of the texts of a result: of
/// its value, its condition and its assumptions together, each after the
/// colon of its line. A longer text keeps its longest beginning that ends on
/// a UTF-8 character boundary within its part of the bound, followed by
/// ` ... (L bytes)` with its length `L`, as `DisplayItem::lines_within`
/// writes it. The bound applies to the result's own texts before escaping,
/// and `L` is their length.
///
/// The bound is smaller than the display model's `MAX_DISPLAY_BYTES`, so
/// that every glyph of a result fits one display list: a rendering of
/// 65,536 bytes of text lays out as about as many glyphs, more than the
/// items that a display list holds.
pub const MAX_VIEW_BYTES: usize = 4_096;

/// The result view: the display value that a result slot gives, empty,
/// current or stale, at `FontSize::Body`.
///
/// A value, its condition and its assumptions each start with the head of
/// their line in Fira Sans, and the formula stands behind it in two
/// dimensions, or below it where there is no room beside it. A part that has
/// no structure in two dimensions, such as a value that is not read back, is a
/// line of text, and so is one that is wider than the view, that nests deeper
/// than 64 levels or that the engine does not set: text is broken into lines,
/// a formula is not. When everything together is beyond [`MAX_MATH_NODES`],
/// [`MAX_MATH_COMMANDS`] or [`MAX_MATH_ITEMS`], the whole result is text. A
/// state and an error are text always.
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
/// draws nothing and takes no room. The place of an error is shown only as
/// the text of the rendering, such as ` at items 3..6`, and never marked on
/// the line being edited.
///
/// Its accessibility node is a `Role::Status` named by its name, whose
/// value is the text of the view, whether or not it is drawn in two
/// dimensions, and which has no value for an empty slot. The view has no presentation state of its own and handles no
/// command; it shares `kosmo_controls::State` with the basic controls so
/// that one control enum of an application holds both.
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

/// The lines of a result.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Lines {
    /// The lines as text, separated by line feeds.
    text: String,
    color: ColorToken,
    /// The leaf that sets the lines of a value, `None` for a result that is no
    /// value, which is drawn as `text`.
    leaf: Option<Leaf>,
}

impl ResultView {
    /// The view named `name` of the display value `shown` of a result
    /// slot.
    pub fn new(name: impl Into<String>, shown: Shown<'_, DisplayItem>) -> ResultView {
        let (item, freshness) = match shown {
            Shown::Empty => (None, Freshness::Current),
            Shown::Current(item) => (Some(item), Freshness::Current),
            Shown::Stale(item) => (Some(item), Freshness::Stale),
        };
        ResultView {
            name: name.into(),
            shown: item.map(|item| {
                let is_value = matches!(item.content, Content::Value(_) | Content::Answer(_));
                Lines {
                    text: lines_of(item, freshness).join("\n"),
                    color: match freshness {
                        Freshness::Current => current_color(&item.content),
                        Freshness::Stale => ColorToken::TextSecondary,
                    },
                    leaf: is_value.then(|| {
                        Leaf::new(Value {
                            item: item.clone(),
                            freshness,
                        })
                    }),
                }
            }),
            explanation: item
                .and_then(|item| item.content.error_kind())
                .and_then(explanation_of),
        }
    }

    /// The view with a last line that explains its error, when it shows an
    /// error that [`explanation_of`] explains; otherwise the view as it is.
    /// `text` gives the text of the message in the language of the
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
            shown.text.push('\n');
            shown.text.push_str(&text(id));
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

/// The lines of `item` within [`MAX_VIEW_BYTES`], each escaped.
fn lines_of(item: &DisplayItem, freshness: Freshness) -> Vec<String> {
    let lines = item.lines_within(freshness, MAX_VIEW_BYTES);
    lines.iter().map(|line| escape(line)).collect()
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
    freshness: Freshness,
}

/// What a result view keeps of the layout of a value, in the coordinates of
/// its leaf.
#[derive(Debug, Default, PartialEq, Eq)]
struct Laid {
    /// The formula of each part that is set in two dimensions, `None` for one
    /// that is text.
    formulas: Vec<Option<MathBoxes>>,
    /// The paragraphs with their top left corners.
    texts: Vec<(Point, Paragraph)>,
    drawing: Drawing,
}

impl Measure for Value {
    type Boxes = Laid;

    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Laid> {
        let lines = lines_of(&self.item, self.freshness);
        let laid = self.typeset(&lines, size, cx);
        let mut laid = laid.unwrap_or_else(|| text_alone(&lines.join("\n"), size, cx));
        let width = whole_width(laid.size.width(), cx.max_width());
        laid.size = Size::new(width, laid.size.height()).unwrap_or(laid.size);
        laid
    }
}

impl Value {
    /// The parts of the value below each other, of which `lines` are the
    /// lines, or `None` when no part is set in two dimensions or all together
    /// are beyond a bound.
    fn typeset(
        &self,
        lines: &[String],
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<Measured<Laid>> {
        let parts = self.item.parts().ok()?;
        if parts.len() != lines.len() {
            return None;
        }
        let trees = parts.iter().map(|part| part.tree());
        let trees: Vec<_> = trees
            .map(|tree| has_structure(tree).then_some(tree))
            .collect();
        let nodes = trees.iter().flatten().map(|tree| tree.root().count());
        if nodes.sum::<usize>() > MAX_MATH_NODES {
            return None;
        }
        let previous = cx.previous::<Value>().map(|(_, laid)| laid);
        let mut rows = Rows::default();
        for (index, (line, tree)) in lines.iter().zip(trees).enumerate() {
            let before = previous.and_then(|laid| laid.formulas.get(index)?.as_ref());
            let formula = tree.and_then(|tree| Formula::new(tree, size, before, cx));
            rows.add(line, formula, size, cx)?;
        }
        rows.finish()
    }
}

/// Whether `tree` is more than one text.
fn has_structure(tree: &PresentationTree) -> bool {
    !matches!(tree.root().kind(), NodeKind::Text(_))
}

/// The paragraph `text` as a text leaf at the size `size` lays it out.
fn paragraph(text: &str, size: FontSize, cx: &mut MeasureContext<'_>) -> Option<Paragraph> {
    let most = cx.max_width();
    let style = TextStyle::new(SANS, cx.font_size(size)).ok()?;
    cx.fonts().layout(text, style, Some(most)).ok()
}

/// The first baseline of `paragraph`, from its top.
fn first_baseline(paragraph: &Paragraph) -> Fx {
    let first = paragraph.lines().first();
    first.map_or(Fx::ZERO, |line| line.baseline())
}

/// The leaf with nothing but `text`, which is as large as a text leaf.
fn text_alone(text: &str, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Laid> {
    let paragraph = paragraph(text, size, cx);
    let extent = paragraph
        .as_ref()
        .and_then(|paragraph| Size::new(paragraph.width(), paragraph.height()));
    Measured {
        size: extent.unwrap_or(Size::ZERO),
        baseline: paragraph.as_ref().map_or(Fx::ZERO, first_baseline),
        boxes: Laid {
            texts: paragraph
                .map(|paragraph| (Point::default(), paragraph))
                .into_iter()
                .collect(),
            ..Laid::default()
        },
    }
}

/// A formula that is no wider than the view.
struct Formula {
    boxes: MathBoxes,
    /// How far its ink reaches beyond its left end, in whole pixels.
    left: Fx,
    /// Its width in 1/64 pixel with the ink that reaches beyond its ends.
    width: i32,
}

impl Formula {
    /// The layout of `tree`, which can take over parts of the layout
    /// `previous`, or `None` when it is not set or is wider than the view.
    fn new(
        tree: &PresentationTree,
        size: FontSize,
        previous: Option<&MathBoxes>,
        cx: &mut MeasureContext<'_>,
    ) -> Option<Formula> {
        let boxes = typeset(tree, size, previous, cx)?;
        let overhang = Overhang::of(&boxes, cx);
        let width = boxes.size().width().units() + overhang.left.units() + overhang.right.units();
        (width <= cx.max_width().units()).then_some(Formula {
            boxes,
            left: overhang.left,
            width,
        })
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
    laid: Laid,
    width: i32,
    /// The first baseline, `None` before the first row.
    first: Option<i32>,
    /// The baseline of the last row and how far the row reaches below it.
    baseline: i32,
    below: i32,
}

impl Rows {
    /// Adds the part of the line `line`: its formula behind the head of the
    /// line, or below it when there is no room, or the line when it has no
    /// formula. `None` when a place does not fit the numeric representation or
    /// all formulas together have too many items.
    fn add(
        &mut self,
        line: &str,
        formula: Option<Formula>,
        size: FontSize,
        cx: &mut MeasureContext<'_>,
    ) -> Option<()> {
        // The head ends with the bracket and the colon in front of the text.
        let head = line.find("): ").map(|end| &line[..end + 2]);
        let (Some(formula), Some(head)) = (formula, head) else {
            self.laid.formulas.push(None);
            return self.text(paragraph(line, size, cx)?);
        };
        let head = paragraph(head, size, cx)?;
        let em = cx.font_size(size).units();
        // A little room above and below, so that a line of a fraction does
        // not touch the row next to it.
        let room = em / 8;
        let top = formula.boxes.baseline().units();
        let mut above = top + room;
        let mut below = formula.boxes.size().height().units() - top + room;
        let mut x = to_pixel(head.width().units() + em / 4);
        if head.lines().len() == 1 && x + formula.width <= cx.max_width().units() {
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
        self.laid
            .drawing
            .add(&formula.boxes, at, MAX_MATH_ITEMS, cx)?;
        self.width = self.width.max(x + formula.width);
        self.laid.formulas.push(Some(formula.boxes));
        Some(())
    }

    /// Adds a row that is `paragraph`.
    fn text(&mut self, paragraph: Paragraph) -> Option<()> {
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

    /// Puts `paragraph` at the left edge with its first line on `baseline`.
    fn place(&mut self, paragraph: Paragraph, baseline: i32) -> Option<()> {
        let top = Fx::from_units(baseline).checked_sub(first_baseline(&paragraph))?;
        self.width = self.width.max(paragraph.width().units());
        self.laid.texts.push((Point::new(Fx::ZERO, top), paragraph));
        Some(())
    }

    /// The leaf with all rows, or `None` when none has a formula or all
    /// together are beyond a bound.
    fn finish(self) -> Option<Measured<Laid>> {
        let laid = self.laid;
        let glyphs = laid.texts.iter().flat_map(|(_, text)| text.lines());
        let glyphs: usize = glyphs.map(|line| line.glyphs().len()).sum();
        let bounded = laid.texts.len() + laid.drawing.commands() <= MAX_MATH_COMMANDS
            && glyphs + laid.drawing.items() <= MAX_MATH_ITEMS;
        if !bounded || laid.formulas.iter().all(Option::is_none) {
            return None;
        }
        Some(Measured {
            size: Size::new(
                Fx::from_units(self.width),
                Fx::from_units(self.baseline + self.below),
            )?,
            baseline: Fx::from_units(self.first?),
            boxes: laid,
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
            for (at, text) in &laid.texts {
                // The place was made from the layout of the same text, so the
                // glyphs fit there.
                if let Ok(run) = text.run(*at, color) {
                    cx.draw(run);
                }
            }
            laid.drawing.draw(shown.color, cx);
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
