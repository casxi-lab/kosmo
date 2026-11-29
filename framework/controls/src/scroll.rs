//! The scroll view: a named scroll container over one child.

use kosmo_platform::accesskit;
use kosmo_types::Fx;
use kosmo_ui::{App, Axis, Control, DrawContext, Kind, Node, Scroll};

use crate::State;

/// A scroll view: a named viewport along one axis onto its first child,
/// the content, which the view's request moves.
///
/// Its layout node is a scroll container: the content is laid out with a
/// length from zero to `MAX_LAYOUT_INPUT` along the axis and up to the
/// view's own largest size across it, the view takes the content's size
/// within its own constraint, and the offset is the request brought into
/// the range from zero to the content's length less the view's, or zero
/// when the content is not longer. A row or a column does not limit its
/// children along its own axis, so a view under a column, for `Axis::Y`,
/// or under a row, for `Axis::X`, is as long as its content and keeps the
/// offset zero: it scrolls where its parent limits its length, as at the
/// root of a surface or under a stack of the other axis: a row for
/// `Axis::Y`, a column for `Axis::X`. Further children take no room. After
/// the layout pass of a round, the view keeps the offset in its
/// presentation state, where [`State::offset`] reads it, so the state
/// holds the offset that the container shows, also for a request beyond
/// the range. A request whose absolute value exceeds `MAX_LAYOUT_INPUT`
/// makes the layout of the whole surface fail with
/// `LayoutError::InputOutOfRange`.
///
/// Its accessibility node is the default of a scroll container, a
/// `Role::ScrollView`, named by its name; the accessibility pass gives it
/// its offset and range and makes it clip its children.
///
/// ```
/// use kosmo_controls::ScrollView;
/// use kosmo_types::Fx;
/// use kosmo_ui::Axis;
///
/// let history = ScrollView::new(Axis::Y, "History").request(Fx::from_units(30 * 64));
/// assert_eq!(history.name(), "History");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScrollView {
    axis: Axis,
    name: String,
    request: Fx,
}

impl ScrollView {
    /// The scroll view along `axis` named `name`, asking for the offset
    /// zero.
    pub fn new(axis: Axis, name: impl Into<String>) -> ScrollView {
        ScrollView {
            axis,
            name: name.into(),
            request: Fx::ZERO,
        }
    }

    /// The scroll view asking for the offset `request` along its axis.
    pub fn request(self, request: Fx) -> ScrollView {
        ScrollView { request, ..self }
    }

    /// The scroll view's name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<A: App> Control<A> for ScrollView {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("scroll")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Scroll(Scroll::new(self.axis, self.request))
    }

    fn scrolled(&self, offset: Fx, state: &mut State) {
        state.offset = offset;
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_label(self.name.as_str());
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
