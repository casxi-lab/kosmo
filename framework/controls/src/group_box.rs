//! The group box: a titled, bordered non-interactive grouping container.

use kosmo_platform::accesskit::{self, Role};
use kosmo_types::{Point, Rect};
use kosmo_ui::{
    App, ColorToken, Control, DrawContext, Font, FontSize, Frame, Kind, Node, SizeToken, Space,
    Text,
};

use crate::State;

/// A titled, bordered non-interactive grouping container that stacks its
/// children vertically beneath its title.
///
/// Background fill, border stroke, corner radius, padding and spacing all
/// come from design tokens. Its accessibility node has `Role::Group` named
/// by its title.
///
/// ```
/// use kosmo_controls::GroupBox;
/// use kosmo_ui::Space;
///
/// let group = GroupBox::new("Display").padding(Space::M).spacing(Space::S);
/// assert_eq!(group.title(), "Display");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GroupBox {
    title: String,
    padding: Space,
    spacing: Space,
}

impl GroupBox {
    /// A group box titled `title` with default padding (`Space::M`) and
    /// child spacing (`Space::S`).
    pub fn new(title: impl Into<String>) -> GroupBox {
        GroupBox {
            title: title.into(),
            padding: Space::M,
            spacing: Space::S,
        }
    }

    /// Sets the padding token on all four sides.
    pub fn padding(self, padding: Space) -> GroupBox {
        GroupBox { padding, ..self }
    }

    /// Sets the spacing token between the title and children and between
    /// adjacent children.
    pub fn spacing(self, spacing: Space) -> GroupBox {
        GroupBox { spacing, ..self }
    }

    /// The group box's title.
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl<A: App> Control<A> for GroupBox {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("group-box")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let title =
            Text::new(&self.title, Font::Sans, FontSize::Small).color(ColorToken::TextSecondary);
        Node::Frame(
            Frame::new()
                .title(title)
                .padding(self.padding)
                .spacing(self.spacing),
        )
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Group);
        node.set_label(self.title.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::group_box");
        let rect = Rect::new(Point::default(), cx.size());
        cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Surface);
        cx.stroke_rounded_rect(
            rect,
            SizeToken::CornerRadius,
            SizeToken::BorderWidth,
            ColorToken::Border,
        );
        let pad = cx.space(self.padding);
        if let Some(text) = cx.text() {
            let color = cx.color(text.color);
            if let Ok(run) = text.paragraph.run(Point::new(pad, pad), color) {
                cx.draw(run);
            }
        }
    }
}
