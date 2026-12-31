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

    /// Measured leaves report sub-part work through `MeasureContext::count_parts`,
    /// which `Runtime::leaf_parts` totals across completed layouts, discards on
    /// failed layouts, and increases when `Runtime::set_skip_leaf_reuse(true)`
    /// hides previous boxes.
    #[test]
    fn leaf_parts_counts_measured_leaves_and_discards_failed_layouts() -> Checked {
        use kosmo_ui::{FontSize, Leaf, Measure, MeasureContext, Measured};

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct CountedLeaf {
            revision: u32,
            full_parts: u64,
        }

        impl Measure for CountedLeaf {
            type Boxes = u32;

            fn measure(
                &self,
                _size: FontSize,
                cx: &mut MeasureContext<'_>,
            ) -> Measured<Self::Boxes> {
                let parts = if cx.previous::<CountedLeaf>().is_some() {
                    1
                } else {
                    self.full_parts
                };
                cx.count_parts(parts);
                Measured {
                    size: Size::new(SIDE, SIDE).unwrap_or_default(),
                    baseline: SIDE,
                    boxes: self.revision,
                }
            }
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Part {
            Column,
            Measured(Leaf),
            Fixed(Size),
        }

        struct LeafApp {
            revision: u32,
            sibling: Size,
        }

        impl Control<LeafApp> for Part {
            type State = ();

            fn kind(&self) -> Kind {
                Kind::new(match self {
                    Part::Column => "column",
                    Part::Measured(_) => "measured",
                    Part::Fixed(_) => "fixed",
                })
            }

            fn layout(&self, _: &()) -> Node<'_> {
                match self {
                    Part::Column => Node::Column(Column::new()),
                    Part::Measured(leaf) => Node::Measured {
                        leaf,
                        size: FontSize::Body,
                    },
                    Part::Fixed(size) => Node::Fixed(*size),
                }
            }

            fn draw(&self, _: &mut DrawContext<'_, ()>) {}
        }

        impl App for LeafApp {
            type Message = ();
            type Control = Part;
            type Port = NoJobs;

            fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

            fn view(&self) -> View<Part> {
                let leaf = Leaf::new(CountedLeaf {
                    revision: self.revision,
                    full_parts: 9,
                });
                View::new(Key::new(0), Part::Column)
                    .child(View::new(Key::new(0), Part::Measured(leaf)))
                    .child(View::new(Key::new(1), Part::Fixed(self.sibling)))
            }
        }

        let mut app = LeafApp {
            revision: 1,
            sibling: Size::new(SIDE, SIDE).ok_or("bad size")?,
        };
        let mut runtime = Runtime::new();
        let mut fonts = font_set()?;
        let surface_size = PixelSize::new(200, 100).ok_or("bad surface")?;
        let run = |runtime: &mut Runtime<LeafApp>, app: &mut LeafApp, fonts: &mut FontSet| {
            let before = runtime.leaf_parts();
            let layout = LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, surface_size);
            runtime
                .round(app, Input::new(MonoTime::ZERO))
                .finish_with(app, layout);
            runtime.leaf_parts() - before
        };

        // First layout has no previous boxes: counts all 9 parts.
        assert_eq!(run(&mut runtime, &mut app, &mut fonts), 9);

        // Unchanged round reuses the whole subtree: 0 parts.
        assert_eq!(run(&mut runtime, &mut app, &mut fonts), 0);

        // Changed revision with leaf reuse active: previous() is Some, counts 1 part.
        app.revision = 2;
        runtime.mark_view_dirty();
        assert_eq!(run(&mut runtime, &mut app, &mut fonts), 1);

        // With skip_leaf_reuse enabled: previous() returns None, counts all 9 parts.
        runtime.set_skip_leaf_reuse(true);
        app.revision = 3;
        runtime.mark_view_dirty();
        assert_eq!(run(&mut runtime, &mut app, &mut fonts), 9);
        runtime.set_skip_leaf_reuse(false);

        // A failing layout discards measured leaf parts, matching layout_visits.
        app.revision = 4;
        app.sibling = Size::new(Fx::from_units(MAX_LAYOUT_INPUT.units() + 1), SIDE)
            .ok_or("bad overflow size")?;
        runtime.mark_view_dirty();
        assert_eq!(run(&mut runtime, &mut app, &mut fonts), 0);
        assert_eq!(runtime.layout(SURFACE), None);
        Ok(())
    }

    /// `Shell::render_work`, `Shell::surface_render_work`, and
    /// `Shell::glyph_counts` accumulate work per surface (matching
    /// `WorkCount::of` on existing buffers and whole-surface on new buffers),
    /// do not count a frame whose `present` failed, stay monotonic across
    /// `forget_surface` and `SurfaceClosed`, and do not count
    /// `discard_caches` (`clear_glyphs`) as evictions.
    #[test]
    fn shell_render_work_and_glyph_counts_accumulate_monotonically() -> Checked {
        use std::collections::{BTreeMap, VecDeque};

        use kosmo_platform::accesskit::TreeUpdate;
        use kosmo_platform::{
            AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot,
            Clock, EventSource, PixelBufferMut, Platform, PlatformCaps, PlatformError,
            PlatformEvent, Presenter, ResourceId, ResourceProvider, SurfacePort, SurfaceRequest,
            WaitEnd,
        };
        use kosmo_render::{
            Color, Command as RenderCommand, Glyph, GlyphId, ListBuilder, WorkCount,
        };
        use kosmo_text::{
            MATH_BYTES, MATH_FILE, MAX_SIZE, MONO_BYTES, MONO_FILE, SANS, SANS_BYTES, SANS_FILE,
        };
        use kosmo_types::{BufferDesc, Damage, DamageRect, PixelFormat, Point, Rect};
        use kosmo_ui::{
            Appearance, ContrastMode, Font, FontSize, FontTier, GlyphCounts, RenderWork, Shell,
            Text,
        };

        struct MiniPlatform {
            batches: VecDeque<Vec<PlatformEvent>>,
            resources: BTreeMap<ResourceId, Vec<u8>>,
            desc: BufferDesc,
            bytes: Vec<u8>,
            fail_next_present: bool,
        }

        impl MiniPlatform {
            fn new(width: u32, height: u32) -> Checked<Self> {
                let format = PixelFormat::Xrgb8888;
                let desc = BufferDesc::new(width, height, width * 4, format)
                    .map_err(|e| format!("bad buffer desc: {e:?}"))?;
                Ok(Self {
                    batches: VecDeque::new(),
                    resources: BTreeMap::from([
                        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
                        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
                        (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
                    ]),
                    desc,
                    bytes: vec![0; desc.byte_len() as usize],
                    fail_next_present: false,
                })
            }
        }

        impl EventSource for MiniPlatform {
            fn wait(
                &mut self,
                _: Option<MonoTime>,
                out: &mut Vec<PlatformEvent>,
            ) -> Result<WaitEnd, PlatformError> {
                if let Some(batch) = self.batches.pop_front() {
                    out.extend(batch);
                    Ok(WaitEnd::Events)
                } else {
                    Ok(WaitEnd::Idle)
                }
            }
        }

        impl Clock for MiniPlatform {
            fn now(&self) -> MonoTime {
                MonoTime::ZERO
            }
        }

        impl SurfacePort for MiniPlatform {
            fn create_surface(&mut self, _: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
                Ok(SURFACE)
            }
            fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        impl Presenter for MiniPlatform {
            fn buffer(&mut self, _: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
                Ok(PixelBufferMut {
                    desc: self.desc,
                    bytes: &mut self.bytes,
                })
            }
            fn present(&mut self, _: SurfaceId, _: &[DamageRect]) -> Result<(), PlatformError> {
                if self.fail_next_present {
                    self.fail_next_present = false;
                    return Err(PlatformError::Busy);
                }
                Ok(())
            }
            fn request_frame(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        impl ClipboardPort for MiniPlatform {
            fn set_clipboard(
                &mut self,
                _: SurfaceId,
                _: ClipboardSnapshot,
            ) -> Result<(), PlatformError> {
                Err(PlatformError::Unsupported)
            }
            fn get_clipboard(
                &mut self,
                _: SurfaceId,
                _: &str,
            ) -> Result<Option<ClipboardData>, PlatformError> {
                Err(PlatformError::Unsupported)
            }
        }

        impl Capabilities for MiniPlatform {
            fn caps(&self) -> PlatformCaps {
                let size = PixelSize::new(self.desc.width(), self.desc.height())
                    .unwrap_or_else(|| PixelSize::new(1, 1).expect("1x1"));
                PlatformCaps::new(vec![self.desc.format()], size)
            }
        }

        impl ResourceProvider for MiniPlatform {
            fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
                self.resources
                    .get(&id)
                    .map(Vec::as_slice)
                    .ok_or(PlatformError::NotFound)
            }
        }

        impl AccessibilitySink for MiniPlatform {
            fn update(&mut self, _: SurfaceId, _: TreeUpdate) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        impl Platform for MiniPlatform {
            fn shutdown(&mut self) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Banner(&'static str);

        struct TextApp {
            text: &'static str,
            appearance: Appearance,
        }

        impl Control<TextApp> for Banner {
            type State = ();

            fn kind(&self) -> Kind {
                Kind::new("banner")
            }

            fn layout(&self, _: &()) -> Node<'_> {
                Node::Text(Text::new(self.0, Font::Sans, FontSize::Body))
            }

            fn draw(&self, cx: &mut DrawContext<'_, ()>) {
                if let Some(text) = cx.text() {
                    let color = cx.color(text.color);
                    if let Ok(run) = text.paragraph.run(Point::default(), color) {
                        cx.draw(run);
                    }
                }
            }
        }

        impl App for TextApp {
            type Message = ();
            type Control = Banner;
            type Port = NoJobs;

            fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

            fn view(&self) -> View<Banner> {
                View::new(Key::new(0), Banner(self.text))
            }

            fn appearance(&self) -> Appearance {
                self.appearance
            }
        }

        let mut platform = MiniPlatform::new(100, 60)?;
        let size = PixelSize::new(100, 60).ok_or("bad size")?;
        let app = TextApp {
            text: "Hello 123",
            appearance: Appearance {
                contrast: ContrastMode::Standard,
                font_tier: FontTier::Standard,
            },
        };
        let mut shell = Shell::new(app, NoJobs);
        assert_eq!(shell.render_work(), RenderWork::default());
        assert_eq!(shell.glyph_counts(), GlyphCounts::default());

        // First frame on a fresh buffer renders the whole 100x60 surface and fills glyphs.
        platform.batches.push_back(vec![PlatformEvent::Configure {
            surface: SURFACE,
            size,
        }]);
        shell
            .run_round(&mut platform, None)
            .map_err(|e| format!("{e}"))?;
        let first_s1 = shell.surface_render_work(SURFACE);
        assert_eq!(first_s1.rects, 1);
        assert_eq!(first_s1.pixels, 100 * 60);
        assert!(first_s1.commands > 0);
        assert_eq!(shell.render_work(), first_s1);
        let glyphs_after_first = shell.glyph_counts();
        assert!(glyphs_after_first.filled > 0);
        assert_eq!(glyphs_after_first.evicted, 0);

        // Release surface 1, then present a partial 10x12 rect on the existing buffer:
        // the delta matches `WorkCount::of(&list, &partial)` exactly.
        platform
            .batches
            .push_back(vec![PlatformEvent::Released { surface: SURFACE }]);
        shell
            .run_round(&mut platform, None)
            .map_err(|e| format!("{e}"))?;
        let mut builder = ListBuilder::new();
        builder
            .push(RenderCommand::FillRect {
                rect: Rect::new(
                    Point::new(Fx::ZERO, Fx::ZERO),
                    Size::new(Fx::from_units(100 * 64), Fx::from_units(60 * 64))
                        .ok_or("rect size")?,
                ),
                color: Color::opaque(0, 0, 0),
            })
            .map_err(|e| format!("{e:?}"))?;
        let list = builder.finish().map_err(|e| format!("{e:?}"))?;
        let mut partial = Damage::new(platform.desc);
        partial.add(4, 6, 10, 12);
        let expected = WorkCount::of(&list, &partial);
        let before = shell.surface_render_work(SURFACE);
        let total_before = shell.render_work();
        // A failing `platform.present` must leave `render_work` unchanged, and
        // retrying once it succeeds must accumulate `expected` exactly once.
        platform.fail_next_present = true;
        assert!(
            shell
                .present(&mut platform, SURFACE, &list, &partial)
                .is_err(),
            "failing platform.present must return an error"
        );
        assert_eq!(shell.surface_render_work(SURFACE), before);
        assert_eq!(shell.render_work(), total_before);
        let returned = shell
            .present(&mut platform, SURFACE, &list, &partial)
            .map_err(|e| format!("{e}"))?;
        assert_eq!(returned, expected);
        let after = shell.surface_render_work(SURFACE);
        assert_eq!(after.rects - before.rects, u64::from(expected.rects));
        assert_eq!(after.commands - before.commands, expected.commands);
        assert_eq!(after.pixels - before.pixels, expected.pixels);

        // Present on a second surface, verify totals sum across surfaces, and
        // confirm `forget_surface` keeps both per-surface and total counts monotonic.
        let s2 = SurfaceId::new(2);
        let returned_s2 = shell
            .present(&mut platform, s2, &list, &partial)
            .map_err(|e| format!("{e}"))?;
        // New buffer on s2 draws whole 100x60 surface.
        assert_eq!(returned_s2.pixels, 100 * 60);
        let work_s2 = shell.surface_render_work(s2);
        assert_eq!(work_s2.pixels, 100 * 60);
        let total_before_forget = shell.render_work();
        assert_eq!(total_before_forget.rects, after.rects + work_s2.rects);
        assert_eq!(
            total_before_forget.commands,
            after.commands + work_s2.commands
        );
        assert_eq!(total_before_forget.pixels, after.pixels + work_s2.pixels);
        shell.forget_surface(s2);
        assert_eq!(shell.surface_render_work(s2), work_s2);
        assert_eq!(shell.render_work(), total_before_forget);

        // Closing a surface via `PlatformEvent::SurfaceClosed` also keeps both
        // per-surface and total render_work monotonic.
        let s3 = SurfaceId::new(3);
        let returned_s3 = shell
            .present(&mut platform, s3, &list, &partial)
            .map_err(|e| format!("{e}"))?;
        assert_eq!(returned_s3.pixels, 100 * 60);
        let work_s3 = shell.surface_render_work(s3);
        assert_eq!(work_s3.pixels, 100 * 60);
        let total_before_close = shell.render_work();
        platform
            .batches
            .push_back(vec![PlatformEvent::SurfaceClosed { surface: s3 }]);
        let end = shell
            .run_round(&mut platform, None)
            .map_err(|e| format!("{e}"))?;
        assert_eq!(end.closed_surfaces, vec![s3]);
        assert_eq!(shell.surface_render_work(s3), work_s3);
        assert_eq!(shell.render_work(), total_before_close);

        // Switching font tier triggers `discard_caches` -> `fonts.clear_glyphs()`:
        // clearing does not count as `evicted`, and redrawing refills the glyph cache.
        platform
            .batches
            .push_back(vec![PlatformEvent::Released { surface: SURFACE }]);
        shell.app_mut().appearance.font_tier = FontTier::Large;
        shell.runtime_mut().mark_view_dirty();
        shell
            .run_round(&mut platform, None)
            .map_err(|e| format!("{e}"))?;
        let glyphs_after_tier = shell.glyph_counts();
        assert_eq!(glyphs_after_tier.evicted, 0);
        assert!(glyphs_after_tier.filled > glyphs_after_first.filled);

        // Present large glyphs across successive frames until `fonts.prepare`
        // exceeds the 4 MiB cache budget and evicts masks from earlier frames.
        let mut evicted_seen = false;
        for step in 0..40_i32 {
            platform
                .batches
                .push_back(vec![PlatformEvent::Released { surface: SURFACE }]);
            shell
                .run_round(&mut platform, None)
                .map_err(|e| format!("{e}"))?;
            let glyph_size = Fx::from_units(MAX_SIZE.units() - step * 64);
            let glyphs: Vec<Glyph> = (0_i32..20)
                .zip(3_u32..23)
                .map(|(i, id)| Glyph {
                    id: GlyphId::new(id),
                    origin: Point::new(Fx::from_units(i * 4 * 64), Fx::from_units(40 * 64)),
                })
                .collect();
            let mut lb = ListBuilder::new();
            lb.push(RenderCommand::Glyphs {
                font: SANS,
                size: glyph_size,
                color: Color::opaque(0, 0, 0),
                glyphs,
            })
            .map_err(|e| format!("{e:?}"))?;
            let gl = lb.finish().map_err(|e| format!("{e:?}"))?;
            shell
                .present(&mut platform, SURFACE, &gl, &partial)
                .map_err(|e| format!("{e}"))?;
            if shell.glyph_counts().evicted > 0 {
                evicted_seen = true;
                break;
            }
        }
        assert!(
            evicted_seen,
            "filling past MAX_GLYPH_BYTES across frames must accumulate glyph_counts().evicted: {:?}",
            shell.glyph_counts()
        );
        Ok(())
    }
}
