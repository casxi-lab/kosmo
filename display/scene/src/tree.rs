//! The view tree: its state, its one step function and its queries.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::geometry::{Point, Rect, Size};
use crate::keys::{OutputKey, SessionKey, ViewKey};
use crate::layer::{Layer, ViewKind};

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

/// Why [`ViewTree::new`] refused to build a tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigError {
    /// The list of outputs is empty.
    NoOutput,
    /// The output with this key has a width or a height of 0, so no
    /// rectangle could be placed on it.
    EmptyOutput(OutputKey),
    /// A limit is 0, which would refuse every view.
    ZeroLimit,
}

/// One input of [`ViewTree::step`]: a fact about a client's views or a
/// decision of the window policy, which the outer layer of the display
/// server passes on as a plain value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    /// A client created a view of `kind` in `session`. The view is
    /// registered but not in the scene until it is placed.
    Register {
        /// The new view's key, greater than every view key registered
        /// before in this tree.
        view: ViewKey,
        /// The session that owns the view.
        session: SessionKey,
        /// The kind of the view, which fixes its layer.
        kind: ViewKind,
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
    /// A client destroyed `view`.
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
    /// No output has this key.
    UnknownOutput,
    /// The layer does not take views of this kind: application views go
    /// only into the application layer and the shell's views only into the
    /// shell layer.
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
    /// Where the view is placed, or `None` before its first placement.
    pub placement: Option<Placement>,
}

/// A placed view in the scene of an output, as [`ViewTree::scene`] lists
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Placed {
    /// The view.
    pub view: ViewKey,
    /// Its layer.
    pub layer: Layer,
    /// The pixels of the output that it covers.
    pub rect: Rect,
}

/// The view tree of a display server: the outputs, each with its five
/// layers, the registered views, and the order of the placed views within
/// each layer of each output.
///
/// The state changes only through [`step`](ViewTree::step). An input is
/// checked in full before anything changes, so a rejected input leaves the
/// tree exactly as it was; since the tree is `Clone` and `Eq`, a test can
/// compare it with a copy taken before the step.
///
/// The tree holds at most [`Limits::views`] views, and the stacking orders
/// together hold each placed view once, so no collection grows beyond the
/// outputs and the limits it was built with; the work of a step is bounded
/// by them too, whatever the length of a stacking order in the input.
/// Besides the outputs and limits it was built with, its views, their
/// placements and the orders, the tree keeps only the greatest view key
/// registered so far: no counters, no clock and no history.
///
/// The checks of each input, in the order in which they give the reason of
/// a rejection:
///
/// - [`Input::Register`]: the key is greater than every view key
///   registered before in this tree, which also keeps the key of a
///   destroyed view from coming back
///   ([`Rejection::ViewKeyNotGreater`]); the session has fewer views than
///   its quota ([`Rejection::SessionQuotaFull`]); the tree has fewer views
///   than its limit ([`Rejection::TreeFull`]). A rejected registration
///   does not count as using its key.
/// - [`Input::Place`]: the view is registered ([`Rejection::UnknownView`]);
///   the output exists ([`Rejection::UnknownOutput`]); the layer is the
///   one of the view's kind ([`Rejection::LayerNotAllowed`]); the
///   rectangle is not empty ([`Rejection::EmptyRect`]) and lies entirely
///   inside the output ([`Rejection::OutsideOutput`]). A view placed for
///   the first time, or moved to another output, goes on top of its layer
///   there; a view's kind fixes its layer, so a view never moves to
///   another layer. A view placed again in the same layer of the same
///   output keeps its place in the stacking order and only takes the new
///   rectangle.
/// - [`Input::StackingOrder`]: the output exists
///   ([`Rejection::UnknownOutput`]); the order is a permutation of the
///   views placed in that layer of that output
///   ([`Rejection::NotAPermutation`]). An empty order is the permutation
///   of an empty layer.
/// - [`Input::Destroy`]: the view is registered
///   ([`Rejection::UnknownView`]). The view leaves the tree, and later
///   inputs about it are rejected as about an unknown view.
/// - [`Input::CloseSession`]: always accepted. The session's views leave
///   the tree, placed or not; a session without views changes nothing,
///   since the tree does not register sessions and the outer layer passes
///   every session close on. The tree does not remember closed sessions
///   either, so it accepts a view registered for the key of a session that
///   has closed: it trusts the outer layer, which never uses the key of a
///   closed session again within an epoch.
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
    outputs: Vec<Output>,
    views: BTreeMap<ViewKey, View>,
    /// The greatest view key registered so far.
    last_view: Option<ViewKey>,
}

/// An output: its size and the order of the views placed in each layer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Output {
    size: Size,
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
    /// are their positions from 0, all layers empty and no view, or the
    /// first problem of the arguments in the order of [`ConfigError`]'s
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
        if outputs.is_empty() {
            return Err(ConfigError::NoOutput);
        }
        let mut list = Vec::new();
        // A slice has fewer than 2^63 elements, so the positions fit.
        for (size, position) in outputs.iter().zip(0_u64..) {
            if size.is_empty() {
                return Err(ConfigError::EmptyOutput(OutputKey::new(position)));
            }
            list.push(Output {
                size: *size,
                layers: Layers::default(),
            });
        }
        if limits.views == 0 || limits.views_per_session == 0 {
            return Err(ConfigError::ZeroLimit);
        }
        Ok(ViewTree {
            limits,
            outputs: list,
            views: BTreeMap::new(),
            last_view: None,
        })
    }

    /// Carries out `input` if it keeps to the rules, which the type's
    /// documentation lists, and leaves the tree unchanged otherwise.
    pub fn step(&mut self, input: Input) -> Outcome {
        let result = match input {
            Input::Register {
                view,
                session,
                kind,
            } => self.register(view, session, kind),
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
            Input::StackingOrder {
                output,
                layer,
                order,
            } => self.reorder(output, layer, order),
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

    /// The bounds that the tree was built with.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The size of `output`, or `None` when no output has that key.
    pub fn output_size(&self, output: OutputKey) -> Option<Size> {
        self.output(output).map(|output| output.size)
    }

    /// The registered view `view`, or `None` when it is not registered.
    pub fn view(&self, view: ViewKey) -> Option<View> {
        self.views.get(&view).copied()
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

    /// The views placed in `layer` of `output` from the bottom, or `None`
    /// when no output has that key.
    pub fn stacking_order(&self, output: OutputKey, layer: Layer) -> Option<&[ViewKey]> {
        self.output(output).map(|output| output.layers.order(layer))
    }

    /// The scene of `output` for compositing: its placed views with their
    /// layers and rectangles, from the bottom, by layer and within a layer
    /// by the stacking order. Registered views that are not placed are not
    /// in it, and an unknown output has an empty scene. The same tree
    /// always gives the same scene.
    pub fn scene(&self, output: OutputKey) -> impl DoubleEndedIterator<Item = Placed> {
        self.output(output).into_iter().flat_map(move |output| {
            Layer::ALL.into_iter().flat_map(move |layer| {
                output
                    .layers
                    .order(layer)
                    .iter()
                    .filter_map(move |view| self.placed(*view))
            })
        })
    }

    /// The view that receives `point` of `output`: the highest placed view
    /// whose rectangle holds the point, or `None` when no rectangle holds
    /// it, when the point is outside the output or when no output has that
    /// key. It reads only rectangles and the order, never pixels.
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
        let size = self.output(output)?.size;
        if !size.contains(point) {
            return None;
        }
        self.scene(output)
            .rev()
            .find(|placed| placed.rect.contains(point))
            .map(|placed| placed.view)
    }

    /// Whether `view` is occluded at `point` of its output: whether a view
    /// placed higher on the same output, in a higher layer or higher in the
    /// stacking order of its layer, has a rectangle that holds the point.
    /// It reads only rectangles and the order, never pixels or opacity.
    /// `None` when the view is not placed.
    pub fn is_occluded(&self, view: ViewKey, point: Point) -> Option<bool> {
        let placement = self.views.get(&view)?.placement?;
        let mut above = self
            .scene(placement.output)
            .skip_while(|placed| placed.view != view)
            .skip(1);
        Some(above.any(|placed| placed.rect.contains(point)))
    }

    fn output(&self, output: OutputKey) -> Option<&Output> {
        let position = usize::try_from(output.get()).ok()?;
        self.outputs.get(position)
    }

    fn output_mut(&mut self, output: OutputKey) -> Option<&mut Output> {
        let position = usize::try_from(output.get()).ok()?;
        self.outputs.get_mut(position)
    }

    fn placed(&self, view: ViewKey) -> Option<Placed> {
        let placement = self.views.get(&view)?.placement?;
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
            View {
                session,
                kind,
                placement: None,
            },
        );
        self.last_view = Some(key);
        Ok(())
    }

    fn place(&mut self, key: ViewKey, to: Placement) -> Result<(), Rejection> {
        let view = self.view(key).ok_or(Rejection::UnknownView)?;
        let size = self
            .output_size(to.output)
            .ok_or(Rejection::UnknownOutput)?;
        if to.layer != view.kind.layer() {
            return Err(Rejection::LayerNotAllowed);
        }
        if to.rect.is_empty() {
            return Err(Rejection::EmptyRect);
        }
        if !to.rect.lies_inside(size) {
            return Err(Rejection::OutsideOutput);
        }
        // The kind of a view fixes its layer, so only the output can differ;
        // the layers are compared only to guard against that changing.
        let stays = view
            .placement
            .is_some_and(|from| from.output == to.output && from.layer == to.layer);
        if !stays {
            if let Some(from) = view.placement {
                self.leave_order(key, from);
            }
            if let Some(output) = self.output_mut(to.output) {
                output.layers.order_mut(to.layer).push(key);
            }
        }
        if let Some(view) = self.views.get_mut(&key) {
            view.placement = Some(to);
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
            .output_mut(output)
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
        let view = self.views.remove(&key).ok_or(Rejection::UnknownView)?;
        if let Some(from) = view.placement {
            self.leave_order(key, from);
        }
        Ok(())
    }

    fn close_session(&mut self, session: SessionKey) {
        self.views.retain(|_, view| view.session != session);
        let views = &self.views;
        for output in &mut self.outputs {
            for layer in Layer::ALL {
                output
                    .layers
                    .order_mut(layer)
                    .retain(|view| views.contains_key(view));
            }
        }
    }

    /// Takes `key` out of the order of the layer it was placed in.
    fn leave_order(&mut self, key: ViewKey, from: Placement) {
        if let Some(output) = self.output_mut(from.output) {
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
