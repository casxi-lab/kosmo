//! The stack: a row or a column of its children.

use kosmo_ui::{App, Axis, Column, Control, DrawContext, Kind, Node, Row, Space};

use crate::State;

/// A stack: its children in a row, from left to right, or in a column,
/// from top to bottom, each at its own size, with a spacing token between
/// them and a padding token around them, or none, and at the start across
/// it.
///
/// Its accessibility node is the default of a row or a column, a
/// `Role::GenericContainer` without a name.
///
/// ```
/// use kosmo_controls::Stack;
/// use kosmo_ui::{Axis, Space};
///
/// let row = Stack::row().spacing(Space::S).padding(Space::M);
/// assert_eq!(row.axis(), Axis::X);
/// assert_eq!(Stack::column().axis(), Axis::Y);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stack {
    axis: Axis,
    spacing: Option<Space>,
    padding: Option<Space>,
}

impl Stack {
    /// A row, along `Axis::X`, without spacing or padding.
    pub const fn row() -> Stack {
        Stack {
            axis: Axis::X,
            spacing: None,
            padding: None,
        }
    }

    /// A column, along `Axis::Y`, without spacing or padding.
    pub const fn column() -> Stack {
        Stack {
            axis: Axis::Y,
            spacing: None,
            padding: None,
        }
    }

    /// The stack with the spacing token `spacing` between its children.
    pub const fn spacing(self, spacing: Space) -> Stack {
        Stack {
            spacing: Some(spacing),
            ..self
        }
    }

    /// The stack with the padding token `padding` around its children, on
    /// all four sides.
    pub const fn padding(self, padding: Space) -> Stack {
        Stack {
            padding: Some(padding),
            ..self
        }
    }

    /// The axis along which the stack places its children.
    pub const fn axis(self) -> Axis {
        self.axis
    }
}

impl<A: App> Control<A> for Stack {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("stack")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        match self.axis {
            Axis::X => {
                let row = self
                    .spacing
                    .map_or(Row::new(), |space| Row::new().spacing(space));
                Node::Row(self.padding.map_or(row, |space| row.padding(space)))
            }
            Axis::Y => {
                let column = self
                    .spacing
                    .map_or(Column::new(), |space| Column::new().spacing(space));
                Node::Column(self.padding.map_or(column, |space| column.padding(space)))
            }
        }
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
