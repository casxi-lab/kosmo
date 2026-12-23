//! The count of the controls that the layout passes of a runtime visit,
//! which exists only with the feature `call-probes`, and the check that the
//! feature changes no layout and no pixel.
//!
//! The comparison with the goldens is compiled with the feature and without
//! it, and `cargo xtask check` runs it both ways. Both runs read the same
//! files, so the layouts and the drawings are the same with the count and
//! without it.

mod support;

use support::golden::{matches_golden, names};
use support::layout::Checked;

/// `tests/golden.rs` checks that `names` has every file of the directory.
/// It does not run with call probes, so this test compares them all again.
#[test]
fn the_layouts_and_the_pixels_are_the_goldens_with_the_count_and_without_it() -> Checked {
    for name in names() {
        matches_golden(name)?;
    }
    Ok(())
}

/// The tests of the count itself.
#[cfg(feature = "call-probes")]
mod count {
    use kosmo_platform::PixelSize;
    use kosmo_text::FontSet;
    use kosmo_types::{Fx, MonoTime, Size};
    use kosmo_ui::{
        App, Column, Control, DrawContext, Input, Key, Kind, LayoutInput, MAX_LAYOUT_INPUT,
        Message, Node, Out, Row, Runtime, SurfaceId, TOKENS, View,
    };

    use super::support::SURFACE;
    use super::support::layout::{Checked, NoJobs, font_set};

    /// A control of the tree: a column, a row, or a leaf of this size.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Tile {
        Column,
        Row,
        Leaf(Size),
    }

    impl Control<Board> for Tile {
        type State = ();

        fn kind(&self) -> Kind {
            Kind::new(match self {
                Tile::Column => "column",
                Tile::Row => "row",
                Tile::Leaf(_) => "leaf",
            })
        }

        fn layout(&self, _: &()) -> Node<'_> {
            match self {
                Tile::Column => Node::Column(Column::new()),
                Tile::Row => Node::Row(Row::new()),
                Tile::Leaf(size) => Node::Fixed(*size),
            }
        }

        fn draw(&self, _: &mut DrawContext<'_, ()>) {}
    }

    /// The application, whose view is the one that the test gives.
    struct Board {
        view: View<Tile>,
    }

    impl App for Board {
        type Message = ();
        type Control = Tile;
        type Port = NoJobs;

        fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

        fn view(&self) -> View<Tile> {
            self.view.clone()
        }
    }

    /// The side of the leaves that do not change, 10 pixels.
    const SIDE: Fx = Fx::from_units(10 * 64);

    /// Another side for the leaf that changes, 20 pixels.
    const OTHER: Fx = Fx::from_units(20 * 64);

    fn node(key: u64, tile: Tile) -> View<Tile> {
        View::new(Key::new(key), tile)
    }

    /// A square leaf with sides of length `side`.
    fn leaf(key: u64, side: Fx) -> Checked<View<Tile>> {
        let size = Size::new(side, side).ok_or("a side is negative")?;
        Ok(node(key, Tile::Leaf(size)))
    }

    /// The tree of the tests. Its first leaf, which is the one that the
    /// tests change, has sides of length `side`:
    ///
    /// ```text
    /// column
    ///   row
    ///     column
    ///       leaf, which changes
    ///       leaf
    ///     column
    ///       leaf
    ///       leaf
    ///   row
    ///     leaf
    ///     leaf
    ///     leaf
    /// ```
    fn board(side: Fx) -> Checked<View<Tile>> {
        let changing = node(0, Tile::Column)
            .child(leaf(0, side)?)
            .child(leaf(1, SIDE)?);
        let beside = node(1, Tile::Column)
            .child(leaf(0, SIDE)?)
            .child(leaf(1, SIDE)?);
        let below = node(1, Tile::Row)
            .child(leaf(0, SIDE)?)
            .child(leaf(1, SIDE)?)
            .child(leaf(2, SIDE)?);
        Ok(node(0, Tile::Column)
            .child(node(0, Tile::Row).child(changing).child(beside))
            .child(below))
    }

    /// The controls of [`board`]: the root, the first row with two columns
    /// of two leaves each, which are 7, and the second row with three
    /// leaves, which are 4.
    const CONTROLS: u64 = 1 + 7 + 4;

    /// The test surface, 200 pixels wide.
    const ONE: &[(SurfaceId, u32)] = &[(SURFACE, 200)];

    /// A runtime with the application and the font set, driven round by
    /// round.
    struct Stage {
        runtime: Runtime<Board>,
        app: Board,
        fonts: FontSet,
    }

    impl Stage {
        /// A new runtime whose application shows [`board`] with `side`.
        fn new(side: Fx) -> Checked<Stage> {
            Ok(Stage {
                runtime: Runtime::new(),
                app: Board { view: board(side)? },
                fonts: font_set()?,
            })
        }

        /// Lets the application show [`board`] with `side`, from which the
        /// next round builds the control tree.
        fn show(&mut self, side: Fx) -> Checked {
            self.app.view = board(side)?;
            self.runtime.mark_view_dirty();
            Ok(())
        }

        /// Runs a round without events that lays out `surfaces`, each with
        /// its width in pixels and 100 pixels high, and returns how many
        /// visits it added to the count.
        fn round(&mut self, surfaces: &[(SurfaceId, u32)]) -> Checked<u64> {
            let before = self.runtime.layout_visits();
            let mut layout = LayoutInput::new(&mut self.fonts, 0, TOKENS);
            for &(surface, width) in surfaces {
                let size = PixelSize::new(width, 100).ok_or("no surface size")?;
                layout = layout.surface(surface, size);
            }
            self.runtime
                .round(&mut self.app, Input::new(MonoTime::ZERO))
                .finish_with(&self.app, layout);
            Ok(self.runtime.layout_visits() - before)
        }

        /// The number of boxes in the layout that the latest round kept for
        /// the test surface.
        fn boxes(&self) -> Option<u64> {
            let laid = self.runtime.layout(SURFACE)?;
            Some(laid.boxes().len() as u64)
        }
    }

    /// Without a layout before, no subtree can be taken from it, so the
    /// layout comes to each control of the tree, and to none twice, since
    /// each has one parent that lays it out.
    #[test]
    fn a_first_layout_visits_every_box_once() -> Checked {
        let mut stage = Stage::new(SIDE)?;
        assert_eq!(stage.round(ONE)?, CONTROLS);
        assert_eq!(stage.boxes(), Some(CONTROLS));
        Ok(())
    }

    /// The layout pass runs in each round that has layout input. It comes
    /// to the root, finds the constraint of the round before and nothing
    /// changed below, and takes the whole tree, which is one visit. That is
    /// so when the view pass is skipped, and when it builds the same tree
    /// again. A round without layout input has no layout pass.
    #[test]
    fn a_round_in_which_nothing_changed_visits_only_the_root() -> Checked {
        let mut stage = Stage::new(SIDE)?;
        stage.round(ONE)?;
        assert_eq!(stage.round(ONE)?, 1);
        stage.show(SIDE)?;
        assert_eq!(stage.round(ONE)?, 1);
        let before = stage.runtime.layout_visits();
        stage
            .runtime
            .round(&mut stage.app, Input::new(MonoTime::ZERO))
            .finish(&stage.app);
        assert_eq!(stage.runtime.layout_visits(), before);
        Ok(())
    }

    /// The path to the leaf is the root, the first row, its first column
    /// and the leaf. Each of the three containers lays out its children
    /// again, under the constraint of the round before, since the
    /// constraint of a child in a row or a column does not depend on the
    /// other children. So the leaf beside the changed one, the second
    /// column and the second row are taken whole, each with one visit: the
    /// two leaves of that column and the three of that row are not visited.
    #[test]
    fn a_changed_leaf_visits_the_path_to_it_and_the_roots_of_the_subtrees_beside_it() -> Checked {
        let mut stage = Stage::new(SIDE)?;
        stage.round(ONE)?;
        stage.show(OTHER)?;
        let (path, beside) = (4, 3);
        assert_eq!(stage.round(ONE)?, path + beside);
        // The round after it has the changed layout to take over.
        assert_eq!(stage.round(ONE)?, 1);
        Ok(())
    }

    /// The size of the surface is the constraint of the root, and with
    /// another one the layout takes nothing from the one before.
    #[test]
    fn a_surface_of_another_width_visits_every_box_again() -> Checked {
        let mut stage = Stage::new(SIDE)?;
        stage.round(ONE)?;
        assert_eq!(stage.round(&[(SURFACE, 300)])?, CONTROLS);
        Ok(())
    }

    /// Two surfaces show the one control tree of the application, each with
    /// a layout of its own.
    #[test]
    fn the_count_adds_up_the_surfaces_of_a_round() -> Checked {
        let two = [(SURFACE, 200), (SurfaceId::new(2), 300)];
        let mut stage = Stage::new(SIDE)?;
        assert_eq!(stage.round(&two)?, 2 * CONTROLS);
        assert_eq!(stage.round(&two)?, 2);
        Ok(())
    }

    /// A leaf with a side beyond the largest layout input fails the layout
    /// when the layout comes to it, after the root, the row and the column
    /// above it. Those visits are not counted. The surface then has no
    /// layout, so the next one visits every control.
    #[test]
    fn a_layout_that_fails_adds_nothing_to_the_count() -> Checked {
        let mut stage = Stage::new(SIDE)?;
        stage.round(ONE)?;
        stage.show(Fx::from_units(MAX_LAYOUT_INPUT.units() + 1))?;
        assert_eq!(stage.round(ONE)?, 0);
        assert_eq!(stage.boxes(), None);
        stage.show(SIDE)?;
        assert_eq!(stage.round(ONE)?, CONTROLS);
        Ok(())
    }

    /// The count belongs to a runtime and not to the process: the layouts
    /// of one runtime leave the count of another as it is.
    #[test]
    fn a_second_runtime_starts_at_zero() -> Checked {
        let mut first = Stage::new(SIDE)?;
        first.round(ONE)?;
        let mut second = Stage::new(SIDE)?;
        assert_eq!(second.runtime.layout_visits(), 0);
        second.round(ONE)?;
        assert_eq!(second.runtime.layout_visits(), CONTROLS);
        assert_eq!(first.runtime.layout_visits(), CONTROLS);
        Ok(())
    }
}
