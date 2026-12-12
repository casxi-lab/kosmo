//! The fixed-height box: constrains its first child to a token-derived height.

use kosmo_ui::{
    App, Control, DrawContext, FixedHeight, FontSize, HeightSpec, Kind, Node, SizeToken,
};

use crate::State;

/// A container that bounds its first child to a height derived from the
/// active design tokens (either a count of nominal line heights for a
/// [`FontSize`] token or a [`SizeToken`]), while passing its own maximum
/// width through.
///
/// Inside an unbounded vertical [`Stack`](crate::Stack), wrapping a
/// [`ScrollView`](crate::ScrollView) in `FixedBox` gives the scroll view a
/// bounded viewport height so its content scrolls independently.
///
/// Its accessibility node is the default `Role::GenericContainer` without
/// a name.
///
/// ```
/// use kosmo_controls::FixedBox;
/// use kosmo_ui::{FontSize, HeightSpec};
///
/// let region = FixedBox::lines(FontSize::Body, 4);
/// assert_eq!(region.spec(), HeightSpec::Lines { size: FontSize::Body, count: 4 });
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FixedBox {
    fixed: FixedHeight,
}

impl FixedBox {
    /// A fixed-height box whose height is `count` nominal line heights of
    /// `size`.
    pub const fn lines(size: FontSize, count: u16) -> FixedBox {
        FixedBox {
            fixed: FixedHeight::lines(size, count),
        }
    }

    /// A fixed-height box whose height is the value of `token`.
    pub const fn token(token: SizeToken) -> FixedBox {
        FixedBox {
            fixed: FixedHeight::token(token),
        }
    }

    /// The height specification of this box.
    pub const fn spec(self) -> HeightSpec {
        self.fixed.spec()
    }
}

impl<A: App> Control<A> for FixedBox {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("fixed-box")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::FixedHeight(self.fixed)
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
