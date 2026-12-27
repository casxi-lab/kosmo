//! The label: a text leaf in a font, a font size token and a colour token.

use kosmo_ui::{App, ColorToken, Control, DrawContext, Font, FontSize, Kind, Node, Text};

use crate::{State, draw_text};

/// A label: text in one of the two interface fonts at a font size token,
/// drawn in a colour token.
///
/// Its layout node is a text leaf, broken into lines at the largest width
/// that its parent allows, with the baseline of its first line. Its
/// accessibility node is the default of a text leaf, a `Role::Label` named
/// by its text.
///
/// ```
/// use kosmo_controls::Label;
/// use kosmo_ui::{ColorToken, Font, FontSize};
///
/// let label = Label::new("x = 1/3").font(Font::Mono).size(FontSize::Large).color(ColorToken::Accent);
/// assert_eq!(label.text(), "x = 1/3");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Label {
    text: String,
    font: Font,
    size: FontSize,
    color: ColorToken,
    first_line: bool,
}

impl Label {
    /// The label `text` in Fira Sans at `FontSize::Body`, in
    /// `ColorToken::Text`.
    pub fn new(text: impl Into<String>) -> Label {
        Label {
            text: text.into(),
            font: Font::Sans,
            size: FontSize::Body,
            color: ColorToken::Text,
            first_line: false,
        }
    }

    /// The label in `font`.
    pub fn font(self, font: Font) -> Label {
        Label { font, ..self }
    }

    /// The label at the font size token `size`.
    pub fn size(self, size: FontSize) -> Label {
        Label { size, ..self }
    }

    /// The label in the colour token `color`.
    pub fn color(self, color: ColorToken) -> Label {
        Label { color, ..self }
    }

    /// The label that shows only the first line of its text, and leaves out the
    /// words that do not fit on it. Its accessibility node still has the whole
    /// text.
    pub fn first_line(self) -> Label {
        Label {
            first_line: true,
            ..self
        }
    }

    /// The label's text.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl<A: App> Control<A> for Label {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("label")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let text = Text::new(&self.text, self.font, self.size).color(self.color);
        Node::Text(if self.first_line {
            text.first_line()
        } else {
            text
        })
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        draw_text(cx);
    }
}
