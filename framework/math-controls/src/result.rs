//! The result view: the display value of a result slot as one text leaf.

use std::fmt::Write as _;

use kosmo_controls::State;
use kosmo_math_model::display::{Content, DisplayItem, Freshness};
use kosmo_platform::accesskit::{self, Role};
use kosmo_types::Point;
use kosmo_ui::{App, ColorToken, Control, DrawContext, Font, FontSize, Kind, Node, Shown, Text};

/// The most bytes of the text of a result after the colon of its rendering
/// that the result view shows. A longer text keeps its longest beginning
/// that ends on a UTF-8 character boundary within that many bytes,
/// followed by ` ... (L bytes)` with its length `L`, as
/// `DisplayItem::render_within` renders it. The bound applies to the
/// result's own text before escaping, and `L` is its length.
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
/// has judged the result. A current or stale result shows its rendering,
/// with ` (source S, settings T[, stale])` after its head, its text bounded
/// by [`MAX_VIEW_BYTES`] and every character outside 0x20 to 0x7E written
/// as `\u{h}`, its code point in lowercase hexadecimal digits, as the
/// line-mode terminal writes its lines. A current value or state is drawn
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
}

impl ResultView {
    /// The view named `name` of the display value `shown` of a result
    /// slot.
    pub fn new(name: impl Into<String>, shown: Shown<'_, DisplayItem>) -> ResultView {
        let shown = match shown {
            Shown::Empty => None,
            Shown::Current(item) => Some((
                text_of(item, Freshness::Current),
                current_color(&item.content),
            )),
            Shown::Stale(item) => {
                Some((text_of(item, Freshness::Stale), ColorToken::TextSecondary))
            }
        };
        ResultView {
            name: name.into(),
            shown,
        }
    }

    /// The view's name, the name of its accessibility node.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text that the view shows, or `None` for an empty slot.
    pub fn text(&self) -> Option<&str> {
        self.shown.as_ref().map(|(text, _)| text.as_str())
    }

    /// The colour token in which the view draws its text, or `None` for an
    /// empty slot.
    pub fn color(&self) -> Option<ColorToken> {
        self.shown.as_ref().map(|(_, color)| *color)
    }
}

/// The text that the view shows of `item`: its rendering within
/// [`MAX_VIEW_BYTES`], escaped.
fn text_of(item: &DisplayItem, freshness: Freshness) -> String {
    escape(&item.render_within(freshness, MAX_VIEW_BYTES))
}

/// The colour token of a current result of `content`.
fn current_color(content: &Content) -> ColorToken {
    match content {
        Content::Error { .. } | Content::Unreadable(_) => ColorToken::Error,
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
