//! The grid: a multi-column weighted grid container.

use kosmo_platform::accesskit::{self, Role};
use kosmo_ui::{Align, App, Control, DrawContext, Grid as GridNode, Kind, Node, Space};

use crate::State;

/// A grid container: places its children in rows of weighted columns from
/// left to right and top to bottom, with optional column gap, row gap,
/// padding and vertical cell alignment.
///
/// Its accessibility node has `Role::Grid`, named by its accessible name
/// when one is given.
///
/// ```
/// use kosmo_controls::Grid;
/// use kosmo_ui::Space;
///
/// let grid = Grid::weighted(&[1, 2])
///     .with_name("History")
///     .col_gap(Space::S)
///     .row_gap(Space::Xs);
/// assert_eq!(grid.column_count(), 2);
/// assert_eq!(grid.name(), Some("History"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Grid {
    name: Option<String>,
    grid: GridNode,
}

impl Grid {
    /// A grid with `count` equal-weight columns and no name, gaps or
    /// padding.
    pub const fn columns(count: u8) -> Grid {
        Grid {
            name: None,
            grid: GridNode::columns(count),
        }
    }

    /// A grid whose columns share available width in the integer ratios of
    /// `weights`.
    pub const fn weighted(weights: &[u16]) -> Grid {
        Grid {
            name: None,
            grid: GridNode::weighted(weights),
        }
    }

    /// Sets the accessible name of the grid.
    pub fn with_name(self, name: impl Into<String>) -> Grid {
        Grid {
            name: Some(name.into()),
            ..self
        }
    }

    /// Sets the horizontal gap token between adjacent columns.
    pub fn col_gap(self, gap: Space) -> Grid {
        Grid {
            grid: self.grid.col_gap(gap),
            ..self
        }
    }

    /// Sets the vertical gap token between adjacent rows.
    pub fn row_gap(self, gap: Space) -> Grid {
        Grid {
            grid: self.grid.row_gap(gap),
            ..self
        }
    }

    /// Sets the padding token on all four sides of the grid.
    pub fn padding(self, padding: Space) -> Grid {
        Grid {
            grid: self.grid.padding(padding),
            ..self
        }
    }

    /// Sets the vertical alignment of cells inside each row.
    pub fn align(self, align: Align) -> Grid {
        Grid {
            grid: self.grid.align(align),
            ..self
        }
    }

    /// The declared column count.
    pub const fn column_count(&self) -> u8 {
        self.grid.column_count()
    }

    /// The accessible name, if one was set.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

impl<A: App> Control<A> for Grid {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("grid")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Grid(self.grid)
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Grid);
        if let Some(name) = &self.name {
            node.set_label(name.as_str());
        }
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
