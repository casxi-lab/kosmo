//! The result view: the display value of a result slot as one text leaf.

use std::fmt::Write as _;

use kosmo_controls::State;
use kosmo_math_model::display::{Content, DisplayItem, ErrorKind, Freshness};
use kosmo_platform::accesskit::{self, Role};
use kosmo_types::Point;
use kosmo_ui::{
    App, ColorToken, Control, DrawContext, Font, FontSize, Kind, MessageId, Node, Shown, Text,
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
/// current or stale, as a text leaf in Fira Sans at `FontSize::Body`.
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
/// when the application gives it one with [`ResultView::explained`]. A
/// current value or state is drawn
/// in `ColorToken::Text`, a current error or an output line that could not
/// be read in `ColorToken::Error`, and any stale result in
/// `ColorToken::TextSecondary`. An empty slot gives an empty leaf, which
/// draws nothing and takes no room. The place of an error is shown only as
/// the text of the rendering, such as ` at items 3..6`, and never marked on
/// the line being edited.
///
/// Its accessibility node is a `Role::Status` named by its name, whose
/// value is the text that it shows, and which has no value for an empty
/// slot. The view has no presentation state of its own and handles no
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
    /// The text that the view shows and its colour token, or `None` for an
    /// empty slot.
    shown: Option<(String, ColorToken)>,
    /// The message that explains the error that the view shows.
    explanation: Option<MessageId>,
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
                let color = match freshness {
                    Freshness::Current => current_color(&item.content),
                    Freshness::Stale => ColorToken::TextSecondary,
                };
                (text_of(item, freshness), color)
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
        if let (Some((shown, _)), Some(id)) = (&mut self.shown, self.explanation.take()) {
            shown.push('\n');
            shown.push_str(&text(id));
        }
        self
    }

    /// The view's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text that the view shows, its lines separated by line feeds, or
    /// `None` for an empty slot.
    pub fn text(&self) -> Option<&str> {
        self.shown.as_ref().map(|(text, _)| text.as_str())
    }

    /// The colour token in which the view draws its text, or `None` for an
    /// empty slot.
    pub fn color(&self) -> Option<ColorToken> {
        self.shown.as_ref().map(|(_, color)| *color)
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

/// The text that the view shows of `item`: its lines within
/// [`MAX_VIEW_BYTES`], each escaped.
fn text_of(item: &DisplayItem, freshness: Freshness) -> String {
    let lines: Vec<String> = item
        .lines_within(freshness, MAX_VIEW_BYTES)
        .iter()
        .map(|line| escape(line))
        .collect();
    lines.join("\n")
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

impl<A: App> Control<A> for ResultView {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("result")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        match &self.shown {
            None => Node::Empty,
            Some((text, color)) => {
                Node::Text(Text::new(text, Font::Sans, FontSize::Body).color(*color))
            }
        }
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Status);
        node.set_label(self.name.as_str());
        if let Some((text, _)) = &self.shown {
            node.set_value(text.as_str());
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-controls::result_view");
        let Some(text) = cx.text() else {
            return;
        };
        let color = cx.color(text.color);
        // The run starts at the box's origin, which moves no glyph, so its
        // positions stay those that the layout pass gave the paragraph and
        // the run cannot fail.
        if let Ok(run) = text.paragraph.run(Point::default(), color) {
            cx.draw(run);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
