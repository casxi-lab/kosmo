//! The separator: a non-interactive horizontal or vertical divider rule.

use kosmo_platform::accesskit::{self, Orientation, Role};
use kosmo_types::{Point, Rect};
use kosmo_ui::{App, Axis, Band, ColorToken, Control, DrawContext, Kind, Node, SizeToken};

use crate::State;

/// A non-interactive divider line spanning horizontally ([`Axis::X`]) or
/// vertically ([`Axis::Y`]).
///
/// Its thickness comes from [`SizeToken::SeparatorThickness`] and its
/// colour from [`ColorToken::Border`]. Its accessibility node has
/// `Role::Splitter` without a name.
///
/// ```
/// use kosmo_controls::Separator;
/// use kosmo_ui::Axis;
///
/// assert_eq!(Separator::horizontal().axis(), Axis::X);
/// assert_eq!(Separator::vertical().axis(), Axis::Y);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Separator {
    axis: Axis,
}

impl Separator {
    /// A separator spanning along `axis`.
    pub const fn new(axis: Axis) -> Separator {
        Separator { axis }
    }

    /// A horizontal separator (`Axis::X`).
    pub const fn horizontal() -> Separator {
        Separator { axis: Axis::X }
    }

    /// A vertical separator (`Axis::Y`).
    pub const fn vertical() -> Separator {
        Separator { axis: Axis::Y }
    }

    /// The axis along which the separator spans.
    pub const fn axis(self) -> Axis {
        self.axis
    }
}

impl<A: App> Control<A> for Separator {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("separator")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Band(Band::new(self.axis, SizeToken::SeparatorThickness))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Splitter);
        node.set_orientation(match self.axis {
            Axis::X => Orientation::Horizontal,
            Axis::Y => Orientation::Vertical,
        });
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::separator");
        cx.fill_rect(Rect::new(Point::default(), cx.size()), ColorToken::Border);
    }
}
