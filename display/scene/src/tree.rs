//! The view tree: its state, its one step function and its queries.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::ops::Bound;

use crate::geometry::{Point, Rect, Size, fit_into_safe, largest_safe_rect};
use crate::keys::{OutputKey, SessionKey, ViewKey};
use crate::layer::{Layer, ViewKind};

/// The maximum nesting depth of popup views under a non-popup root view.
///
/// A direct popup child of an application or shell view has depth 1; a chain
/// of four nested popups has depth 4 and is accepted, while depth 5 is
/// rejected with [`Rejection::PopupDepthExceeded`].
pub const MAX_POPUP_DEPTH: usize = 4;

/// The default upper bound on simultaneously live logical outputs when a tree
/// is built with [`ViewTree::new`]. If more than `DEFAULT_MAX_OUTPUTS`
/// initial outputs are passed to [`ViewTree::new`], the bound equals the
/// initial output count.
pub const DEFAULT_MAX_OUTPUTS: usize = 4;

/// The bounds of a view tree, given when it is built. Every collection of
/// the tree stays within them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limits {
    /// The most views registered at once, over all sessions.
    pub views: usize,
    /// The most views registered at once for one session: the view quota
    /// of every session.
    pub views_per_session: usize,
}

/// Configuration of one logical output when constructing a [`ViewTree`] via
/// [`ViewTree::new_with_config`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputConfig {
    /// The size of the output in pixels.
    pub size: Size,
    /// Optional trusted reserved area on this output that non-trusted
    /// placements may not intersect.
    pub reserved: Option<Rect>,
}

impl OutputConfig {
    /// Creates an output configuration with `size` and optional `reserved`
    /// area.
    pub const fn new(size: Size, reserved: Option<Rect>) -> OutputConfig {
        OutputConfig { size, reserved }
    }

    /// Creates an output configuration with `size` and no reserved area.
    pub const fn unreserved(size: Size) -> OutputConfig {
        OutputConfig {
            size,
            reserved: None,
        }
    }
}

/// Why [`ViewTree::new`] or [`ViewTree::new_with_config`] refused to build a
/// tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigError {
    /// The list of outputs is empty.
    NoOutput,
    /// The output with this key has a width or a height of 0, so no
    /// rectangle could be placed on it.
    EmptyOutput(OutputKey),
    /// A limit is 0, which would refuse every view.
    ZeroLimit,
    /// The initial reserved area of the output has a width or height of 0.
    EmptyReservedArea(OutputKey),
    /// The initial reserved area of the output does not lie inside the
    /// output's bounds.
    ReservedAreaOutsideOutput(OutputKey),
    /// The configured maximum output count is smaller than the number of
    /// initial outputs (or 0).
    OutputsLimitTooSmall,
}

/// One input of [`ViewTree::step`]: a fact about a client's views, an output
/// change, or a decision of the window policy, which the outer layer of the
/// display server passes on as a plain value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    /// A client created a non-popup view of `kind` in `session`. The view is
    /// registered but not in the scene until it is placed. Popup views must
    /// be registered via [`Input::RegisterPopup`].
    Register {
        /// The new view's key, greater than every view key registered
        /// before in this tree.
        view: ViewKey,
        /// The session that owns the view.
        session: SessionKey,
        /// The kind of the view (`Application` or `Shell`).
        kind: ViewKind,
    },
    /// A client created a popup view in `session` anchored to `parent`.
    RegisterPopup {
        /// The new popup view's key, greater than every view key registered
        /// before in this tree.
        view: ViewKey,
        /// The session that owns both the popup and its parent.
        session: SessionKey,
        /// The live parent view in the same session.
        parent: ViewKey,
    },
    /// The window policy placed `view` into `layer` of `output` at `rect`.
    Place {
        /// The view to place.
        view: ViewKey,
        /// The output to place it on.
        output: OutputKey,
        /// The layer to place it in.
        layer: Layer,
        /// The pixels of the output that it covers.
        rect: Rect,
    },
    /// The window policy moved a placed shell view to `layer` on its current
    /// output without changing its rectangle.
    SetShellLayer {
        /// The placed shell view to move.
        view: ViewKey,
        /// The destination layer (`Background`, `Shell`, or `Overlay`).
        layer: Layer,
    },
    /// The window policy toggled the visibility of a shell view, preserving
    /// its placement and stacking slot while hidden.
    SetVisible {
        /// The shell view whose visibility changes.
        view: ViewKey,
        /// Whether the shell view is visible in scenes and hit tests.
        visible: bool,
    },
    /// The window policy ordered `layer` of `output`: `order` lists its
    /// placed views from the bottom.
    StackingOrder {
        /// The output whose layer is ordered.
        output: OutputKey,
        /// The layer that is ordered.
        layer: Layer,
        /// The views of the layer from the bottom.
        order: Vec<ViewKey>,
    },
    /// Configures or clears the trusted reserved rectangle of `output`.
    SetReservedArea {
        /// The output whose reserved area is updated.
        output: OutputKey,
        /// The new reserved rectangle, or `None` to clear it.
        rect: Option<Rect>,
    },
    /// Adds a new logical output with strictly monotonic key, non-empty size,
    /// and optional reserved area.
    AddOutput {
        /// The new output's key, greater than every output key created so
        /// far in this tree.
        output: OutputKey,
        /// The size of the new output in pixels.
        size: Size,
        /// Optional trusted reserved area on the new output.
        reserved: Option<Rect>,
    },
    /// Removes a logical output and migrates surviving non-popup views to
    /// `migrate_to` (or to the lowest surviving output key when `None`),
    /// while unplacing transient popups on the removed output.
    RemoveOutput {
        /// The live output to remove.
        output: OutputKey,
        /// Explicit surviving destination output, or `None` for the lowest
        /// surviving output key.
        migrate_to: Option<OutputKey>,
    },
    /// A client destroyed `view` (cascade-removing any descendant popups).
    Destroy {
        /// The destroyed view.
        view: ViewKey,
    },
    /// `session` closed, with all its views.
    CloseSession {
        /// The closed session.
        session: SessionKey,
    },
}

/// What [`ViewTree::step`] did with an input. The tree keeps no count of
/// rejections: the outer layer counts the ones it gets back.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// The input was carried out.
    Accepted,
    /// The input was rejected for the reason given, and the tree did not
    /// change.
    Rejected(Rejection),
}

/// Why [`ViewTree::step`] rejected an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// A registration's view key is not greater than every view key
    /// registered before in this tree: it is the key of a live or
    /// destroyed view, or lower than such a key.
    ViewKeyNotGreater,
    /// The session already has as many views as its quota allows.
    SessionQuotaFull,
    /// The tree already holds as many views as its limit allows.
    TreeFull,
    /// The view is not registered: it never was, or it has been destroyed
    /// or its session closed.
    UnknownView,
    /// No live output has this key.
    UnknownOutput,
    /// The layer does not take views of this kind.
    LayerNotAllowed,
    /// The rectangle has a width or a height of 0.
    EmptyRect,
    /// Part of the rectangle lies outside the output. The tree never clips
    /// a rectangle.
    OutsideOutput,
    /// The order is not a permutation of the views placed in the layer of
    /// the output: it leaves out one of them, names another view, or names
    /// a view twice.
    NotAPermutation,
    /// A non-trusted placement intersects the output's trusted reserved
    /// area, or a reserved-area update intersects an already-placed
    /// non-trusted view.
    IntersectsReservedArea,
    /// [`Input::Register`] was called with [`ViewKind::Popup`], which must
    /// instead be registered with [`Input::RegisterPopup`].
    MissingParent,
    /// [`Input::RegisterPopup`] named a parent view that is not registered.
    UnknownParent,
    /// [`Input::RegisterPopup`] named a parent view owned by a different
    /// session.
    ParentSessionMismatch,
    /// [`Input::RegisterPopup`] would exceed [`MAX_POPUP_DEPTH`].
    PopupDepthExceeded,
    /// A popup cannot be placed while its parent view is unplaced or hidden.
    ParentNotPlaced,
    /// A popup cannot be placed on a different output than its parent view.
    ParentOutputMismatch,
    /// A popup rectangle violates its parent or root-ancestor bounds
    /// constraint.
    OutsideParentBounds,
    /// A shell-only operation ([`Input::SetShellLayer`] or
    /// [`Input::SetVisible`]) targeted a non-shell view.
    RoleNotAllowed,
    /// [`Input::SetShellLayer`] targeted a shell view that is not currently
    /// placed.
    ViewNotPlaced,
    /// [`Input::AddOutput`] named an output key not strictly greater than
    /// every output key previously created in this tree.
    OutputKeyNotGreater,
    /// [`Input::AddOutput`] would exceed the tree's maximum live output
    /// count.
    OutputsFull,
    /// [`Input::AddOutput`] specified an output with width or height 0.
    EmptyOutput,
    /// [`Input::RemoveOutput`] tried to remove the sole remaining output.
    LastOutputCannotBeRemoved,
    /// [`Input::RemoveOutput`] specified a migration target equal to the
    /// removed output or not currently live.
    InvalidMigrationTarget,
}

/// Where a view is placed: an output, a layer of it and the pixels it
/// covers there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Placement {
    /// The output.
    pub output: OutputKey,
    /// The layer.
    pub layer: Layer,
    /// The pixels of the output that the view covers.
    pub rect: Rect,
}

/// A registered view, as [`ViewTree::view`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct View {
    /// The session that owns the view.
    pub session: SessionKey,
    /// The kind of the view.
    pub kind: ViewKind,
    /// Where the view is placed, or `None` when not placed.
    pub placement: Option<Placement>,
}

/// A placed visible view in the scene of an output, as [`ViewTree::scene`]
/// lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Placed {
    /// The view.
    pub view: ViewKey,
    /// Its layer.
    pub layer: Layer,
    /// The pixels of the output that it covers.
    pub rect: Rect,
}

/// Internal per-view record including popup parentage and shell visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ViewEntry {
    session: SessionKey,
    kind: ViewKind,
    parent: Option<ViewKey>,
    visible: bool,
    placement: Option<Placement>,
}

/// The view tree of a display server: the logical outputs, each with its
/// optional trusted reserved area and five layers, the registered views, and
/// the order of the placed views within each layer of each output.
///
/// The state changes only through [`step`](ViewTree::step). An input is
/// checked in full before anything changes, so a rejected input leaves the
/// tree exactly as it was; since the tree is `Clone` and `Eq`, a test can
/// compare it with a copy taken before the step.
///
/// The tree holds at most [`Limits::views`] views and at most
/// [`ViewTree::max_outputs`] live logical outputs, and the stacking orders
/// together hold each placed view once, so no collection grows beyond the
/// bounds the tree was built with. Besides those bounds, its outputs, views,
/// placements, visibility, parentage and orders, the tree keeps only the
/// greatest view key and greatest output key seen so far: no counters, no
/// clock and no history.
///
/// ```
/// use kosmo_scene::{
///     Input, Layer, Limits, Outcome, OutputKey, Placed, Point, Rect, Rejection, SessionKey,
///     Size, ViewKey, ViewKind, ViewTree,
/// };
///
/// let limits = Limits { views: 16, views_per_session: 4 };
/// let mut tree = ViewTree::new(&[Size::new(800, 480)], limits).unwrap();
/// let (output, view) = (OutputKey::new(0), ViewKey::new(1));
/// let kind = ViewKind::Application;
/// let register = Input::Register { view, session: SessionKey::new(1), kind };
/// assert_eq!(tree.step(register), Outcome::Accepted);
/// let rect = Rect::new(0, 0, 800, 480);
/// let place = Input::Place { view, output, layer: Layer::Application, rect };
/// assert_eq!(tree.step(place), Outcome::Accepted);
/// let layer = Layer::Application;
/// assert_eq!(tree.scene(output).collect::<Vec<_>>(), [Placed { view, layer, rect }]);
/// assert_eq!(tree.hit_test(output, Point::new(799, 479)), Some(view));
///
/// // An application view never goes into the trusted layer.
/// let before = tree.clone();
/// let place = Input::Place { view, output, layer: Layer::Trusted, rect };
/// assert_eq!(tree.step(place), Outcome::Rejected(Rejection::LayerNotAllowed));
/// assert_eq!(tree, before);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewTree {
    limits: Limits,
    max_outputs: usize,
    outputs: BTreeMap<OutputKey, Output>,
    views: BTreeMap<ViewKey, ViewEntry>,
    /// The greatest view key registered so far.
    last_view: Option<ViewKey>,
    /// The greatest output key created so far.
    last_output: OutputKey,
}

/// An output: its size, optional trusted reserved area, and the order of the
/// views placed in each layer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Output {
    size: Size,
    reserved: Option<Rect>,
    layers: Layers,
}

/// The views placed in each layer of an output, from the bottom. Each
/// placed view is in exactly the order of its placement's output and
/// layer, once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Layers {
    background: Vec<ViewKey>,
    application: Vec<ViewKey>,
    shell: Vec<ViewKey>,
    overlay: Vec<ViewKey>,
    trusted: Vec<ViewKey>,
}

impl Layers {
    fn order(&self, layer: Layer) -> &[ViewKey] {
        match layer {
            Layer::Background => &self.background,
            Layer::Application => &self.application,
            Layer::Shell => &self.shell,
            Layer::Overlay => &self.overlay,
            Layer::Trusted => &self.trusted,
        }
    }

    fn order_mut(&mut self, layer: Layer) -> &mut Vec<ViewKey> {
        match layer {
            Layer::Background => &mut self.background,
            Layer::Application => &mut self.application,
            Layer::Shell => &mut self.shell,
            Layer::Overlay => &mut self.overlay,
            Layer::Trusted => &mut self.trusted,
        }
    }
}

impl ViewTree {
    /// A view tree with the outputs of the sizes in `outputs`, whose keys
    /// are their positions from 0, no reserved areas, all layers empty, no
    /// view, and an output bound of `outputs.len().max(DEFAULT_MAX_OUTPUTS)`,
    /// or the first problem of the arguments in the order of [`ConfigError`]'s
    /// variants.
    ///
    /// ```
    /// use kosmo_scene::{ConfigError, Limits, OutputKey, Size, ViewTree};
    ///
    /// let limits = Limits { views: 16, views_per_session: 4 };
    /// let tree = ViewTree::new(&[Size::new(800, 480)], limits).unwrap();
    /// assert_eq!(tree.output_size(OutputKey::new(0)), Some(Size::new(800, 480)));
    /// let empty = [Size::new(800, 480), Size::new(0, 480)];
    /// assert_eq!(ViewTree::new(&empty, limits), Err(ConfigError::EmptyOutput(OutputKey::new(1))));
    /// ```
    pub fn new(outputs: &[Size], limits: Limits) -> Result<ViewTree, ConfigError> {
        let configs: Vec<OutputConfig> = outputs
            .iter()
            .copied()
            .map(OutputConfig::unreserved)
            .collect();
        let max_outputs = outputs.len().max(DEFAULT_MAX_OUTPUTS);
        Self::new_with_config(&configs, limits, max_outputs)
    }

    /// A view tree built from explicit [`OutputConfig`] entries (including
    /// optional per-output reserved areas), `limits`, and an explicit upper
    /// bound `max_outputs` on simultaneously live logical outputs, or the
    /// first problem of the arguments in the order of [`ConfigError`]'s
    /// variants.
    ///
    /// ```
    /// use kosmo_scene::{ConfigError, Limits, OutputConfig, OutputKey, Rect, Size, ViewTree};
    ///
    /// let limits = Limits { views: 16, views_per_session: 4 };
    /// let bar = Rect::new(0, 0, 800, 24);
    /// let cfg = [OutputConfig::new(Size::new(800, 480), Some(bar))];
    /// let tree = ViewTree::new_with_config(&cfg, limits, 4).unwrap();
    /// assert_eq!(tree.reserved_area(OutputKey::new(0)), Some(bar));
    /// assert_eq!(tree.max_outputs(), 4);
    /// let bad_limits = Limits { views: 0, views_per_session: 4 };
    /// assert_eq!(
    ///     ViewTree::new_with_config(&cfg, bad_limits, 0),
    ///     Err(ConfigError::ZeroLimit)
    /// );
    /// ```
    pub fn new_with_config(
        outputs: &[OutputConfig],
        limits: Limits,
        max_outputs: usize,
    ) -> Result<ViewTree, ConfigError> {
        if outputs.is_empty() {
            return Err(ConfigError::NoOutput);
        }
        // Check arguments strictly in the declaration order of ConfigError:
        // NoOutput -> EmptyOutput -> ZeroLimit -> EmptyReservedArea ->
        // ReservedAreaOutsideOutput -> OutputsLimitTooSmall.
        // A slice has fewer than 2^63 elements, so the positions fit in u64.
        for (cfg, position) in outputs.iter().zip(0_u64..) {
            if cfg.size.is_empty() {
                return Err(ConfigError::EmptyOutput(OutputKey::new(position)));
            }
        }
        if limits.views == 0 || limits.views_per_session == 0 {
            return Err(ConfigError::ZeroLimit);
        }
        for (cfg, position) in outputs.iter().zip(0_u64..) {
            if let Some(res) = cfg.reserved
                && res.is_empty()
            {
                return Err(ConfigError::EmptyReservedArea(OutputKey::new(position)));
            }
        }
        for (cfg, position) in outputs.iter().zip(0_u64..) {
            if let Some(res) = cfg.reserved
                && !res.lies_inside(cfg.size)
            {
                return Err(ConfigError::ReservedAreaOutsideOutput(OutputKey::new(
                    position,
                )));
            }
        }
        if max_outputs < outputs.len() {
            return Err(ConfigError::OutputsLimitTooSmall);
        }
        let mut map = BTreeMap::new();
        let mut last_output = OutputKey::new(0);
        for (cfg, position) in outputs.iter().zip(0_u64..) {
            let key = OutputKey::new(position);
            map.insert(
                key,
                Output {
                    size: cfg.size,
                    reserved: cfg.reserved,
                    layers: Layers::default(),
                },
            );
            last_output = key;
        }
        Ok(ViewTree {
            limits,
            max_outputs,
            outputs: map,
            views: BTreeMap::new(),
            last_view: None,
            last_output,
        })
    }

    /// Carries out `input` if it keeps to the rules, and leaves the tree
    /// unchanged otherwise.
    pub fn step(&mut self, input: Input) -> Outcome {
        let result = match input {
            Input::Register {
                view,
                session,
                kind,
            } => self.register(view, session, kind),
            Input::RegisterPopup {
                view,
                session,
                parent,
            } => self.register_popup(view, session, parent),
            Input::Place {
                view,
                output,
                layer,
                rect,
            } => self.place(
                view,
                Placement {
                    output,
                    layer,
                    rect,
                },
            ),
            Input::SetShellLayer { view, layer } => self.set_shell_layer(view, layer),
            Input::SetVisible { view, visible } => self.set_visible(view, visible),
            Input::StackingOrder {
                output,
                layer,
                order,
            } => self.reorder(output, layer, order),
            Input::SetReservedArea { output, rect } => self.set_reserved_area(output, rect),
            Input::AddOutput {
                output,
                size,
                reserved,
            } => self.add_output(output, size, reserved),
            Input::RemoveOutput { output, migrate_to } => self.remove_output(output, migrate_to),
            Input::Destroy { view } => self.destroy(view),
            Input::CloseSession { session } => {
                self.close_session(session);
                Ok(())
            }
        };
        match result {
            Ok(()) => Outcome::Accepted,
            Err(rejection) => Outcome::Rejected(rejection),
        }
    }

    /// The view limits that the tree was built with.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The maximum number of live logical outputs allowed at once.
    pub fn max_outputs(&self) -> usize {
        self.max_outputs
    }

    /// The number of currently live logical outputs.
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// The keys of all currently live logical outputs in ascending order.
    pub fn outputs(&self) -> impl DoubleEndedIterator<Item = OutputKey> + '_ {
        self.outputs.keys().copied()
    }

    /// The size of `output`, or `None` when no live output has that key.
    pub fn output_size(&self, output: OutputKey) -> Option<Size> {
        self.outputs.get(&output).map(|out| out.size)
    }

    /// The configured trusted reserved rectangle of `output`, or `None` when
    /// no live output has that key or no reserved area is configured on it.
    pub fn reserved_area(&self, output: OutputKey) -> Option<Rect> {
        self.outputs.get(&output).and_then(|out| out.reserved)
    }

    /// The registered view `view`, or `None` when it is not registered.
    pub fn view(&self, view: ViewKey) -> Option<View> {
        self.views.get(&view).map(|entry| View {
            session: entry.session,
            kind: entry.kind,
            placement: entry.placement,
        })
    }

    /// The parent view of popup `view`, or `None` for non-popup or unknown
    /// views.
    pub fn parent(&self, view: ViewKey) -> Option<ViewKey> {
        self.views.get(&view).and_then(|entry| entry.parent)
    }

    /// Whether registered view `view` is currently visible, or `None` when it
    /// is not registered.
    pub fn is_visible(&self, view: ViewKey) -> Option<bool> {
        self.views.get(&view).map(|entry| entry.visible)
    }

    /// The number of registered views, placed or not.
    pub fn view_count(&self) -> usize {
        self.views.len()
    }

    /// The number of registered views of `session`, placed or not.
    pub fn session_view_count(&self, session: SessionKey) -> usize {
        self.views
            .values()
            .filter(|view| view.session == session)
            .count()
    }

    /// The views placed in `layer` of `output` from the bottom (including
    /// hidden shell views whose stacking slot is preserved), or `None` when
    /// no live output has that key.
    pub fn stacking_order(&self, output: OutputKey, layer: Layer) -> Option<&[ViewKey]> {
        self.outputs.get(&output).map(|out| out.layers.order(layer))
    }

    /// The scene of `output` for compositing: its visible placed views with
    /// their layers and rectangles, from the bottom, by layer and within a
    /// layer by the stacking order. Unplaced views and hidden shell views are
    /// omitted, and an unknown output has an empty scene. The same tree
    /// always gives the same scene.
    pub fn scene(&self, output: OutputKey) -> impl DoubleEndedIterator<Item = Placed> {
        self.outputs.get(&output).into_iter().flat_map(move |out| {
            Layer::ALL.into_iter().flat_map(move |layer| {
                out.layers
                    .order(layer)
                    .iter()
                    .filter_map(move |view| self.placed_visible(*view))
            })
        })
    }

    /// The view that receives `point` of `output`: the highest visible placed
    /// view whose rectangle holds the point, or `None` when no visible
    /// rectangle holds it, when the point is outside the output or when no
    /// live output has that key. It reads only rectangles and the order,
    /// never pixels.
    ///
    /// ```
    /// use kosmo_scene::{Input, Layer, Limits, OutputKey, Point, Rect, SessionKey, Size};
    /// use kosmo_scene::{ViewKey, ViewKind, ViewTree};
    ///
    /// let limits = Limits { views: 16, views_per_session: 4 };
    /// let mut tree = ViewTree::new(&[Size::new(800, 480)], limits).unwrap();
    /// let (output, view) = (OutputKey::new(0), ViewKey::new(1));
    /// let kind = ViewKind::Application;
    /// let _ = tree.step(Input::Register { view, session: SessionKey::new(1), kind });
    /// let rect = Rect::new(100, 100, 50, 50);
    /// let _ = tree.step(Input::Place { view, output, layer: Layer::Application, rect });
    /// assert_eq!(tree.hit_test(output, Point::new(100, 149)), Some(view));
    /// assert_eq!(tree.hit_test(output, Point::new(150, 100)), None);
    /// ```
    pub fn hit_test(&self, output: OutputKey, point: Point) -> Option<ViewKey> {
        let size = self.outputs.get(&output)?.size;
        if !size.contains(point) {
            return None;
        }
        self.scene(output)
            .rev()
            .find(|placed| placed.rect.contains(point))
            .map(|placed| placed.view)
    }

    /// Whether `view` is occluded at `point` of its output: whether a visible
    /// view placed higher on the same output, in a higher layer or higher in
    /// the stacking order of its layer, has a rectangle that holds the point.
    /// It reads only rectangles and the order, never pixels or opacity.
    /// Returns `None` when the view is unknown, not placed, or hidden.
    pub fn is_occluded(&self, view: ViewKey, point: Point) -> Option<bool> {
        let entry = self.views.get(&view)?;
        if !entry.visible {
            return None;
        }
        let placement = entry.placement?;
        let mut above = self
            .scene(placement.output)
            .skip_while(|placed| placed.view != view)
            .skip(1);
        Some(above.any(|placed| placed.rect.contains(point)))
    }

    fn placed_visible(&self, view: ViewKey) -> Option<Placed> {
        let entry = self.views.get(&view)?;
        if !entry.visible {
            return None;
        }
        let placement = entry.placement?;
        Some(Placed {
            view,
            layer: placement.layer,
            rect: placement.rect,
        })
    }

    fn register(
        &mut self,
        key: ViewKey,
        session: SessionKey,
        kind: ViewKind,
    ) -> Result<(), Rejection> {
        if kind == ViewKind::Popup {
            return Err(Rejection::MissingParent);
        }
        if self.last_view.is_some_and(|last| key <= last) {
            return Err(Rejection::ViewKeyNotGreater);
        }
        if self.session_view_count(session) >= self.limits.views_per_session {
            return Err(Rejection::SessionQuotaFull);
        }
        if self.views.len() >= self.limits.views {
            return Err(Rejection::TreeFull);
        }
        self.views.insert(
            key,
            ViewEntry {
                session,
                kind,
                parent: None,
                visible: true,
                placement: None,
            },
        );
        self.last_view = Some(key);
        Ok(())
    }

    fn register_popup(
        &mut self,
        key: ViewKey,
        session: SessionKey,
        parent: ViewKey,
    ) -> Result<(), Rejection> {
        if self.last_view.is_some_and(|last| key <= last) {
            return Err(Rejection::ViewKeyNotGreater);
        }
        let parent_entry = self.views.get(&parent).ok_or(Rejection::UnknownParent)?;
        if parent_entry.session != session {
            return Err(Rejection::ParentSessionMismatch);
        }
        let depth = self.popup_depth_of(parent) + 1;
        if depth > MAX_POPUP_DEPTH {
            return Err(Rejection::PopupDepthExceeded);
        }
        if self.session_view_count(session) >= self.limits.views_per_session {
            return Err(Rejection::SessionQuotaFull);
        }
        if self.views.len() >= self.limits.views {
            return Err(Rejection::TreeFull);
        }
        self.views.insert(
            key,
            ViewEntry {
                session,
                kind: ViewKind::Popup,
                parent: Some(parent),
                visible: true,
                placement: None,
            },
        );
        self.last_view = Some(key);
        Ok(())
    }

    /// Returns the popup nesting depth of `key` (0 for a non-popup root view,
    /// 1 for a direct popup child, and so on). Strictly monotonic view keys
    /// guarantee the parent chain is acyclic and bounded by `MAX_POPUP_DEPTH`;
    /// the loop also bounds steps defensively at `MAX_POPUP_DEPTH + 1`.
    fn popup_depth_of(&self, mut key: ViewKey) -> usize {
        let mut depth = 0_usize;
        while depth <= MAX_POPUP_DEPTH
            && let Some(parent) = self.views.get(&key).and_then(|entry| entry.parent)
        {
            depth += 1;
            key = parent;
        }
        depth
    }

    /// Returns the placement rectangle of the visible root non-popup ancestor
    /// of `start`, or `None` if any ancestor is missing, unplaced, or hidden.
    fn root_ancestor_rect(&self, mut current: ViewKey) -> Option<Rect> {
        for _ in 0..=MAX_POPUP_DEPTH {
            let entry = self.views.get(&current)?;
            if let Some(next) = entry.parent {
                current = next;
            } else {
                if !entry.visible {
                    return None;
                }
                return entry.placement.map(|p| p.rect);
            }
        }
        None
    }

    /// Validates popup placement constraints against the popup's parent and
    /// root ancestor.
    fn check_popup_placement(
        &self,
        parent_key: ViewKey,
        output: OutputKey,
        rect: Rect,
    ) -> Result<(), Rejection> {
        let parent_entry = self
            .views
            .get(&parent_key)
            .ok_or(Rejection::UnknownParent)?;
        if !parent_entry.visible {
            return Err(Rejection::ParentNotPlaced);
        }
        let parent_placement = parent_entry.placement.ok_or(Rejection::ParentNotPlaced)?;
        if parent_placement.output != output {
            return Err(Rejection::ParentOutputMismatch);
        }
        if parent_entry.kind != ViewKind::Popup {
            if !rect.lies_inside_rect(parent_placement.rect) {
                return Err(Rejection::OutsideParentBounds);
            }
            return Ok(());
        }
        let root_rect = self
            .root_ancestor_rect(parent_key)
            .ok_or(Rejection::ParentNotPlaced)?;
        if !rect.lies_inside_rect(root_rect) || !rect.touches_or_intersects(parent_placement.rect) {
            return Err(Rejection::OutsideParentBounds);
        }
        Ok(())
    }

    fn place(&mut self, key: ViewKey, to: Placement) -> Result<(), Rejection> {
        let entry = *self.views.get(&key).ok_or(Rejection::UnknownView)?;
        let out = self
            .outputs
            .get(&to.output)
            .ok_or(Rejection::UnknownOutput)?;
        if !entry.kind.allows_layer(to.layer) {
            return Err(Rejection::LayerNotAllowed);
        }
        if to.rect.is_empty() {
            return Err(Rejection::EmptyRect);
        }
        if !to.rect.lies_inside(out.size) {
            return Err(Rejection::OutsideOutput);
        }
        // Layer::Trusted is already excluded by allows_layer above, so every
        // placement reaching this check is non-trusted.
        if out
            .reserved
            .is_some_and(|reserved| to.rect.intersects(reserved))
        {
            return Err(Rejection::IntersectsReservedArea);
        }
        if entry.kind == ViewKind::Popup {
            let parent_key = entry.parent.ok_or(Rejection::MissingParent)?;
            self.check_popup_placement(parent_key, to.output, to.rect)?;
        }

        let stays = entry
            .placement
            .is_some_and(|from| from.output == to.output && from.layer == to.layer);
        if !stays {
            if let Some(from) = entry.placement {
                self.leave_order(key, from);
            }
            if let Some(target_out) = self.outputs.get_mut(&to.output) {
                target_out.layers.order_mut(to.layer).push(key);
            }
        }
        if let Some(slot) = self.views.get_mut(&key) {
            slot.placement = Some(to);
        }
        self.cascade_unplace_invalid_descendants(key);
        Ok(())
    }

    fn set_shell_layer(&mut self, key: ViewKey, layer: Layer) -> Result<(), Rejection> {
        let entry = *self.views.get(&key).ok_or(Rejection::UnknownView)?;
        if entry.kind != ViewKind::Shell {
            return Err(Rejection::RoleNotAllowed);
        }
        let from = entry.placement.ok_or(Rejection::ViewNotPlaced)?;
        if !entry.kind.allows_layer(layer) {
            return Err(Rejection::LayerNotAllowed);
        }
        if from.layer == layer {
            return Ok(());
        }
        self.leave_order(key, from);
        if let Some(out) = self.outputs.get_mut(&from.output) {
            out.layers.order_mut(layer).push(key);
        }
        if let Some(slot) = self.views.get_mut(&key) {
            slot.placement = Some(Placement {
                output: from.output,
                layer,
                rect: from.rect,
            });
        }
        Ok(())
    }

    fn set_visible(&mut self, key: ViewKey, visible: bool) -> Result<(), Rejection> {
        let entry = self.views.get_mut(&key).ok_or(Rejection::UnknownView)?;
        if entry.kind != ViewKind::Shell {
            return Err(Rejection::RoleNotAllowed);
        }
        entry.visible = visible;
        if !visible {
            self.cascade_unplace_invalid_descendants(key);
        }
        Ok(())
    }

    fn set_reserved_area(
        &mut self,
        output: OutputKey,
        rect: Option<Rect>,
    ) -> Result<(), Rejection> {
        let out = self.outputs.get(&output).ok_or(Rejection::UnknownOutput)?;
        if let Some(res) = rect {
            if res.is_empty() {
                return Err(Rejection::EmptyRect);
            }
            if !res.lies_inside(out.size) {
                return Err(Rejection::OutsideOutput);
            }
            // Check every placed non-trusted view on this output (including
            // hidden shell views whose placement is preserved) so re-showing
            // can never expose a view inside the reserved area.
            for layer in Layer::ALL {
                if layer == Layer::Trusted {
                    continue;
                }
                for &view_key in out.layers.order(layer) {
                    if let Some(placement) =
                        self.views.get(&view_key).and_then(|entry| entry.placement)
                        && placement.rect.intersects(res)
                    {
                        return Err(Rejection::IntersectsReservedArea);
                    }
                }
            }
        }
        if let Some(out_mut) = self.outputs.get_mut(&output) {
            out_mut.reserved = rect;
        }
        Ok(())
    }

    fn add_output(
        &mut self,
        output: OutputKey,
        size: Size,
        reserved: Option<Rect>,
    ) -> Result<(), Rejection> {
        if output <= self.last_output {
            return Err(Rejection::OutputKeyNotGreater);
        }
        if self.outputs.len() >= self.max_outputs {
            return Err(Rejection::OutputsFull);
        }
        if size.is_empty() {
            return Err(Rejection::EmptyOutput);
        }
        if let Some(res) = reserved {
            if res.is_empty() {
                return Err(Rejection::EmptyRect);
            }
            if !res.lies_inside(size) {
                return Err(Rejection::OutsideOutput);
            }
        }
        self.outputs.insert(
            output,
            Output {
                size,
                reserved,
                layers: Layers::default(),
            },
        );
        self.last_output = output;
        Ok(())
    }

    fn remove_output(
        &mut self,
        output: OutputKey,
        migrate_to: Option<OutputKey>,
    ) -> Result<(), Rejection> {
        if !self.outputs.contains_key(&output) {
            return Err(Rejection::UnknownOutput);
        }
        if self.outputs.len() <= 1 {
            return Err(Rejection::LastOutputCannotBeRemoved);
        }
        let target = match migrate_to {
            Some(dst) => {
                if dst == output {
                    return Err(Rejection::InvalidMigrationTarget);
                }
                dst
            }
            None => self
                .outputs
                .keys()
                .copied()
                .find(|&key| key != output)
                .ok_or(Rejection::LastOutputCannotBeRemoved)?,
        };

        let (dest_size, dest_reserved) = self
            .outputs
            .get(&target)
            .map(|dest| (dest.size, dest.reserved))
            .ok_or(Rejection::InvalidMigrationTarget)?;
        let Some(removed) = self.outputs.remove(&output) else {
            return Err(Rejection::UnknownOutput);
        };
        let safe = largest_safe_rect(dest_size, dest_reserved);

        for layer in Layer::ALL {
            for &view_key in removed.layers.order(layer) {
                let Some(entry) = self.views.get_mut(&view_key) else {
                    continue;
                };
                if entry.kind == ViewKind::Popup {
                    entry.placement = None;
                    continue;
                }
                let Some(old_placement) = entry.placement else {
                    continue;
                };
                let fits_as_is = old_placement.rect.lies_inside(dest_size)
                    && !dest_reserved
                        .is_some_and(|reserved| old_placement.rect.intersects(reserved));
                let migrated_rect = if fits_as_is {
                    Some(old_placement.rect)
                } else {
                    safe.map(|safe_rect| fit_into_safe(old_placement.rect, safe_rect))
                };
                match migrated_rect {
                    Some(rect) => {
                        entry.placement = Some(Placement {
                            output: target,
                            layer,
                            rect,
                        });
                        if let Some(dest) = self.outputs.get_mut(&target) {
                            dest.layers.order_mut(layer).push(view_key);
                        }
                    }
                    None => {
                        entry.placement = None;
                    }
                }
            }
        }
        Ok(())
    }

    fn reorder(
        &mut self,
        output: OutputKey,
        layer: Layer,
        order: Vec<ViewKey>,
    ) -> Result<(), Rejection> {
        let current = self
            .outputs
            .get_mut(&output)
            .ok_or(Rejection::UnknownOutput)?
            .layers
            .order_mut(layer);
        if !is_permutation(&order, current) {
            return Err(Rejection::NotAPermutation);
        }
        // Copy into the tree's own vector, which already has room for the
        // order, rather than keeping the caller's allocation.
        current.clear();
        current.extend_from_slice(&order);
        Ok(())
    }

    fn destroy(&mut self, key: ViewKey) -> Result<(), Rejection> {
        if !self.views.contains_key(&key) {
            return Err(Rejection::UnknownView);
        }
        // View keys are strictly monotonic, so every descendant popup has a
        // greater key than its parent; one ascending pass finds the entire
        // subtree.
        let mut doomed = BTreeSet::new();
        doomed.insert(key);
        for (&candidate, entry) in self.views.range((Bound::Excluded(key), Bound::Unbounded)) {
            if entry.parent.is_some_and(|parent| doomed.contains(&parent)) {
                doomed.insert(candidate);
            }
        }
        for victim in doomed {
            if let Some(entry) = self.views.remove(&victim)
                && let Some(from) = entry.placement
            {
                self.leave_order(victim, from);
            }
        }
        Ok(())
    }

    fn close_session(&mut self, session: SessionKey) {
        self.views.retain(|_, view| view.session != session);
        let views = &self.views;
        for output in self.outputs.values_mut() {
            for layer in Layer::ALL {
                output
                    .layers
                    .order_mut(layer)
                    .retain(|view| views.contains_key(view));
            }
        }
    }

    /// Unplaces any placed descendant popup of `ancestor` whose placement
    /// constraints no longer hold. Because view keys are strictly monotonic
    /// (`parent < child`), one ascending pass handles arbitrary popup depth.
    fn cascade_unplace_invalid_descendants(&mut self, ancestor: ViewKey) {
        let mut affected = BTreeSet::new();
        affected.insert(ancestor);
        let mut candidates = Vec::new();
        for (&key, entry) in self
            .views
            .range((Bound::Excluded(ancestor), Bound::Unbounded))
        {
            if entry
                .parent
                .is_some_and(|parent| affected.contains(&parent))
            {
                affected.insert(key);
                if entry.placement.is_some() {
                    candidates.push(key);
                }
            }
        }
        for key in candidates {
            let Some(entry) = self.views.get(&key) else {
                continue;
            };
            let Some(parent_key) = entry.parent else {
                continue;
            };
            let Some(placement) = entry.placement else {
                continue;
            };
            if self
                .check_popup_placement(parent_key, placement.output, placement.rect)
                .is_err()
            {
                self.leave_order(key, placement);
                if let Some(slot) = self.views.get_mut(&key) {
                    slot.placement = None;
                }
            }
        }
    }

    /// Takes `key` out of the order of the layer it was placed in.
    fn leave_order(&mut self, key: ViewKey, from: Placement) {
        if let Some(output) = self.outputs.get_mut(&from.output) {
            output
                .layers
                .order_mut(from.layer)
                .retain(|view| *view != key);
        }
    }
}

/// Whether `order` is a permutation of `current`, which holds each view
/// once: both have the same length and, sorted, the same views. The work
/// is bounded by the length of `current`, whatever the length of `order`.
fn is_permutation(order: &[ViewKey], current: &[ViewKey]) -> bool {
    if order.len() != current.len() {
        return false;
    }
    let mut given = order.to_vec();
    given.sort_unstable();
    let mut placed = current.to_vec();
    placed.sort_unstable();
    given == placed
}
