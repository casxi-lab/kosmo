//! The flex container: fixed and proportionally weighted children along an axis.

use kosmo_ui::{
    Align, App, Axis, Control, DrawContext, Flex as FlexNode, HeightSpec, Kind, Node, Space,
};

use crate::State;

/// A flex container along [`Axis::X`] or [`Axis::Y`]: lays out fixed
/// children (`weight == 0`) first and distributes remaining bounded
/// main-axis space proportionally among weighted children (`weight > 0`).
///
/// Inside a vertical flex container, giving a child [`ScrollView`](crate::ScrollView)
/// a positive weight passes it a bounded viewport height so its content
/// scrolls independently of fixed siblings. A scroll view that is a fixed
/// child with a [limit](Flex::limit) is as long as its content and scrolls
/// only when that is too long.
///
/// Its accessibility node is the default `Role::GenericContainer` without
/// a name.
///
/// ```
/// use kosmo_controls::Flex;
/// use kosmo_ui::{Axis, Space};
///
/// let flex = Flex::column().weights([0, 0, 1]).spacing(Space::S);
/// assert_eq!(flex.axis(), Axis::Y);
/// assert_eq!(flex.child_weights(), &[0, 0, 1]);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Flex {
    axis: Axis,
    weights: Vec<u16>,
    limits: Vec<(usize, HeightSpec)>,
    whole: Vec<usize>,
    spacing: Option<Space>,
    padding: Option<Space>,
    align: Align,
}

impl Flex {
    /// A flex container along `axis` without weights, spacing or padding.
    pub const fn new(axis: Axis) -> Flex {
        Flex {
            axis,
            weights: Vec::new(),
            limits: Vec::new(),
            whole: Vec::new(),
            spacing: None,
            padding: None,
            align: Align::Start,
        }
    }

    /// A horizontal flex container (`Axis::X`).
    pub const fn row() -> Flex {
        Flex::new(Axis::X)
    }

    /// A vertical flex container (`Axis::Y`).
    pub const fn column() -> Flex {
        Flex::new(Axis::Y)
    }

    /// Sets per-child flex weights (`0` for intrinsic sizing, `> 0` for
    /// proportional allocation of remaining main-axis space).
    pub fn weights(self, weights: impl Into<Vec<u16>>) -> Flex {
        Flex {
            weights: weights.into(),
            ..self
        }
    }

    /// Limits the length of the fixed child `child`, so that the weighted
    /// children keep the length `rest`, as
    /// [`kosmo_ui::Flex::limits`](FlexNode::limits) describes. Each further call
    /// limits one more child, for which the limited ones before it leave room in
    /// their own `rest`.
    pub fn limit(mut self, child: usize, rest: HeightSpec) -> Flex {
        self.limits.push((child, rest));
        self
    }

    /// Shows the fixed child `child` as a whole when that leaves the length `rest`
    /// for the others, and otherwise not at all, as
    /// [`kosmo_ui::Flex::whole`](FlexNode::whole) describes. It takes its turn among
    /// the children with a [limit](Flex::limit), in the order of the calls. A reader
    /// of the screen comes to the child also when it is not shown.
    pub fn limit_whole(mut self, child: usize, rest: HeightSpec) -> Flex {
        self.whole.push(child);
        self.limit(child, rest)
    }

    /// Sets the spacing token between adjacent children.
    pub fn spacing(self, spacing: Space) -> Flex {
        Flex {
            spacing: Some(spacing),
            ..self
        }
    }

    /// Sets the padding token on all four sides.
    pub fn padding(self, padding: Space) -> Flex {
        Flex {
            padding: Some(padding),
            ..self
        }
    }

    /// Sets the cross-axis alignment of children.
    pub fn align(self, align: Align) -> Flex {
        Flex { align, ..self }
    }

    /// The main axis of this flex container.
    pub const fn axis(&self) -> Axis {
        self.axis
    }

    /// The configured per-child flex weights.
    pub fn child_weights(&self) -> &[u16] {
        &self.weights
    }
}

impl<A: App> Control<A> for Flex {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("flex")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let mut node = FlexNode::new(self.axis)
            .weights(&self.weights)
            .limits(&self.limits)
            .whole(&self.whole)
            .align(self.align);
        if let Some(spacing) = self.spacing {
            node = node.spacing(spacing);
        }
        if let Some(padding) = self.padding {
            node = node.padding(padding);
        }
        Node::Flex(node)
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
