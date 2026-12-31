//! The round function: the event and update passes, then the view pass,
//! the layout pass and the drawing pass.

use core::hash::{Hash, Hasher};
use std::collections::{BTreeMap, BTreeSet};

use kosmo_platform::accesskit::TreeUpdate;
use kosmo_platform::{MAX_SURFACES, PixelSize};
use kosmo_render::{DisplayList, ListError, update_region};
use kosmo_text::FontSet;
use kosmo_types::{
    BufferDesc, Damage, Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, MonoTime,
    PixelFormat, Size,
};

use crate::JOB_POLL_INTERVAL;
use crate::access::{self, Pushed};
use crate::app::{App, Context, Control, Handling, Message, Out, Phase};
use crate::command::{
    Command, DISMISS_OVERLAY, FOCUS_DOWN, FOCUS_LEFT, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT,
    FOCUS_UP, KeyMapProfile, OVERLAY_BINDINGS, resolve,
};
use crate::focus::{Dropped, EffectiveGen, Event, FocusTable, RegionGen, Stamp, SurfaceId};
use crate::hit::LayoutError;
use crate::layout::{Constraint, Kept, LayoutTree, ListPlace};
use crate::meter::Reading;
use crate::nav::{
    FocusError, FocusManager, FocusTransition, FocusTree, ModalFocusTrap, NavDirection, PageId,
    ScopeId, filter_focus_chain,
};
use crate::paint::{PaintError, paint_tree};
use crate::port::{Effect, JobPort, Receipt};
use crate::record::Record;
use crate::timer::{Requester, TimerTable};
use crate::tokens::Tokens;
use crate::tree::{MAX_DEPTH, MAX_WIDGETS, RebuildError, Tree, WidgetId};

/// The input of one round, in the order the event pass takes it.
#[non_exhaustive]
pub struct Input<P: JobPort> {
    /// The round's time, the one clock reading that every judgement of the
    /// round uses.
    pub time: MonoTime,
    /// The receipts of the previous round's effects, in the order of the
    /// effects.
    pub receipts: Vec<Receipt<P>>,
    /// The platform events, in the order the platform delivered them.
    pub events: Vec<Event>,
    /// The job reports taken from the execution port.
    pub reports: Vec<P::Report>,
    /// The number of jobs accepted through the execution port for which
    /// another report is to come, as its last take of reports returned it.
    pub unfinished_jobs: usize,
}

impl<P: JobPort> Input<P> {
    /// The input of a round at `time` with nothing else.
    pub fn new(time: MonoTime) -> Input<P> {
        Input {
            time,
            receipts: Vec::new(),
            events: Vec::new(),
            reports: Vec::new(),
            unfinished_jobs: 0,
        }
    }
}

/// What the layout and drawing passes of a round read besides the control
/// tree: the font set that lays text out, the number that names it, the
/// table of design tokens, the size of each surface to lay out and draw,
/// the regions of surfaces that wait to be drawn again, and the surfaces
/// that must have a frame.
///
/// The shell gives its own font set, which it builds once before its first
/// round, the token table derived via
/// [`Tokens::for_appearance`](crate::Tokens::for_appearance) from
/// [`App::appearance`](crate::App::appearance) (defaulting to
/// [`TOKENS`](crate::TOKENS)), the size of each surface's
/// latest `Configure`, and, for each surface whose buffer is not presented,
/// its pending region: the regions of the frames that it could not present,
/// because the buffer was presented or the presentation failed, and the
/// whole surface after a new size or a dropped frame. As those that must
/// have a frame it names the surfaces whose buffer is not presented and
/// where a tick of the frame clock, skipped or not, waits to be presented.
#[non_exhaustive]
pub struct LayoutInput<'f> {
    /// The font set that lays text out.
    pub fonts: &'f mut FontSet,
    /// Which font set `fonts` is. Font sets that do not hold the same three
    /// fonts in the same places need different numbers: a round whose
    /// number equals the round before takes the subtrees that did not
    /// change, their text included, from the layout before, which the font
    /// set before laid out. A round whose number differs from the round
    /// before lays every surface out whole. The shell builds one font set
    /// and always gives it the number 0.
    pub fonts_id: u64,
    /// The table of design tokens.
    pub tokens: Tokens,
    /// The surfaces to lay out and draw, each with its size.
    pub sizes: BTreeMap<SurfaceId, PixelSize>,
    /// For a surface of `sizes`, a region that the drawing pass draws
    /// besides the round's update region of the surface. The next drawing
    /// pass compares with the latest frame that [`Output::frames`] gave, so
    /// a driver that did not show a frame puts its damage region here in a
    /// later round, or shows a later frame whole.
    pub pending: BTreeMap<SurfaceId, Damage>,
    /// The surfaces of `sizes` that must have a frame in this round. One
    /// whose picture did not change and that has no pending region gets a
    /// frame whose damage region is the pixel at (0, 0).
    pub present: BTreeSet<SurfaceId>,
}

impl<'f> LayoutInput<'f> {
    /// The input that lays out with `fonts`, named `fonts_id`, and
    /// `tokens`, without surfaces.
    pub fn new(fonts: &'f mut FontSet, fonts_id: u64, tokens: Tokens) -> LayoutInput<'f> {
        LayoutInput {
            fonts,
            fonts_id,
            tokens,
            sizes: BTreeMap::new(),
            pending: BTreeMap::new(),
            present: BTreeSet::new(),
        }
    }

    /// The input with `surface` of `size` to lay out too.
    pub fn surface(mut self, surface: SurfaceId, size: PixelSize) -> LayoutInput<'f> {
        self.sizes.insert(surface, size);
        self
    }
}

/// What the view pass of a round did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPass {
    /// The round handled no message, so `view` was not called.
    Skipped,
    /// `view` was called and the tree rebuilt from it.
    Rebuilt,
    /// `view` was called, and its tree was rejected; the control tree
    /// stayed as it was.
    Rejected(RebuildError),
}

/// The output of the second step of a round.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// The event handling record of the round.
    pub record: Record,
    /// The time by which the next round should run: the round's own time
    /// while a key waits, which a control put off through
    /// [`Context::defer`](crate::Context::defer) or which came when the layouts
    /// were dropped for their bytes, so that the next round runs without
    /// waiting; otherwise the earlier of the earliest timer
    /// and, while jobs have not ended, the round's time plus
    /// [`JOB_POLL_INTERVAL`]; `None` when there is neither. A driver that
    /// holds receipts of this round's effects runs the next round without
    /// waiting, whatever the deadline.
    pub next_deadline: Option<MonoTime>,
    /// What the view pass did.
    pub view: ViewPass,
    /// The AccessKit tree updates of the round's accessibility pass, which
    /// the shell pushes to the platform: for each surface with a layout
    /// whose tree changed since the latest update that the runtime gave
    /// for it, in the order of the surfaces, the update from that tree to
    /// the new one. The first update of a surface, and the first after
    /// [`Runtime::push_failed`], holds the whole tree with the tree
    /// information. A round without a layout pass gives none.
    pub accessibility: Vec<(SurfaceId, TreeUpdate)>,
    /// The frames of the round: for each surface with something to show, in
    /// the order of the surfaces, the display list of the whole surface and
    /// the damage region in which it differs from the surface's latest
    /// frame or waits to be drawn again, which the shell presents. The
    /// next round takes each frame as shown, as [`LayoutInput::pending`]
    /// states. A round without a layout pass draws nothing.
    pub frames: Vec<(SurfaceId, DisplayList, Damage)>,
    /// The surfaces whose drawing pass failed in the round, in the order
    /// of the surfaces, each with its error; they have no frame.
    pub paint_errors: Vec<(SurfaceId, PaintError)>,
}

/// The counts of what the runtime dropped or refused since it was built.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Key events dropped because their epoch differed.
    pub dropped_epoch: u64,
    /// Key events dropped because their focus generation differed.
    pub dropped_generation: u64,
    /// Key events dropped because their region focus generation differed.
    pub dropped_region_generation: u64,
    /// Key events dropped because their surface did not hold focus.
    pub dropped_no_focus: u64,
    /// Due timers dropped because their control no longer existed.
    pub dropped_missing: u64,
    /// Timer requests refused because the timer table was full.
    pub timers_refused: u64,
}

/// Per-surface navigation state synchronized with [`Runtime`]'s `FocusTable`.
struct SurfaceNav {
    tree: FocusTree,
    manager: FocusManager,
    permitted_root: Option<WidgetId>,
    modal_traps: Vec<ModalFocusTrap>,
}

/// Outcome returned by [`Runtime::with_control`].
struct ControlOutcome<R> {
    value: R,
    region_moved: bool,
    page_switch: Option<(PageId, ScopeId)>,
    modal_dismiss: bool,
    deferred: bool,
}

/// Outcome returned by [`Runtime::dispatch`].
struct DispatchOutcome {
    outcome: String,
    region_moved: bool,
    pending_page_switch: Option<(PageId, ScopeId)>,
    pending_modal_dismiss: bool,
    nav_transition: Option<FocusTransition>,
    nav_refused: Option<FocusError>,
}

impl DispatchOutcome {
    fn unhandled() -> DispatchOutcome {
        DispatchOutcome {
            outcome: "unhandled".to_string(),
            region_moved: false,
            pending_page_switch: None,
            pending_modal_dismiss: false,
            nav_transition: None,
            nav_refused: None,
        }
    }
}

/// The most bytes that the runtime keeps of layouts and of the display lists
/// that were drawn last, of all surfaces together: 16 MiB, counted as
/// [`Runtime::layout_reading`] counts them. Layouts that are more than that stay
/// only while a key waits.
pub const MAX_LAYOUT_BYTES: usize = 16 * 1024 * 1024;

/// What the runtime keeps of a surface's latest drawing, with which the next
/// drawing pass compares its own.
struct LastFrame {
    /// What was drawn.
    picture: Picture,
    /// The size of the surface.
    size: PixelSize,
    /// The tokens that gave the colors and widths.
    tokens: Tokens,
    /// The font set, whose glyphs the list names by their numbers only.
    fonts_id: u64,
    /// Whether a driver has shown a picture of its own since, so that the
    /// surface does not show the list and the next frame is whole.
    foreign: bool,
}

/// What the runtime keeps of what a drawing shows.
enum Picture {
    /// The layout tree that was drawn, and the display list of the whole
    /// surface.
    Whole { laid: LayoutTree, list: DisplayList },
    /// The hashes of both, when they were dropped for their bytes. That of the
    /// list tells whether the next one is the same, so that a surface that shows
    /// it already gets no frame. That of the tree has of a measured leaf only its
    /// type, not its content or its boxes.
    Dropped { laid: u64, list: u64 },
}

impl Picture {
    /// What the picture counts in [`Runtime::layout_reading`].
    fn bytes(&self) -> usize {
        match self {
            Picture::Whole { laid, list } => laid.bytes() + list.bytes(),
            Picture::Dropped { .. } => 0,
        }
    }

    /// Whether the picture is one of `laid`. When the tree was dropped, this does
    /// not tell that a measured leaf has other content in a box of the same size.
    /// So it is asked only in a round with nothing noted as changed: a rebuilt
    /// view and a control that took its state are noted, except for a control
    /// that asked for a paced frame, whose tick draws the surface in any case.
    fn is_of(&self, laid: &LayoutTree) -> bool {
        match self {
            Picture::Whole { laid: before, .. } => before == laid,
            Picture::Dropped { laid: before, .. } => *before == hash_of(laid),
        }
    }

    /// The display list of the picture, if it is there or the same as `next`.
    fn list<'a>(&'a self, next: &'a DisplayList) -> Option<&'a DisplayList> {
        match self {
            Picture::Whole { list, .. } => Some(list),
            Picture::Dropped { list, .. } => (*list == hash_of(next)).then_some(next),
        }
    }

    /// Keeps only the hashes.
    fn drop_rest(&mut self) {
        if let Picture::Whole { laid, list } = self {
            let (laid, list) = (hash_of(laid), hash_of(list));
            *self = Picture::Dropped { laid, list };
        }
    }
}

/// The hash of `value`.
fn hash_of(value: &impl Hash) -> u64 {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    value.hash(&mut hash);
    hash.finish()
}

/// The hash function FNV-1a with 64 bits, from its offset basis on.
struct Fnv(u64);

impl Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// The framework's state between rounds: the control tree, the focus of
/// each surface, the timer table, the counts, and the latest layout and the
/// latest drawing of each surface.
///
/// The runtime never reads a clock, never waits and never calls a port; it
/// creates no threads. Every surface has one region, and every key event
/// that passes the focus check is dispatched in the one control tree.
pub struct Runtime<A: App> {
    tree: Tree<A>,
    surface_trees: BTreeMap<SurfaceId, Tree<A>>,
    auxiliary_surfaces: BTreeSet<SurfaceId>,
    focus: FocusTable,
    nav: BTreeMap<SurfaceId, SurfaceNav>,
    keymap_profile: KeyMapProfile,
    pending_synthetic_releases: Vec<(SurfaceId, HidUsage)>,
    pending_closed: Vec<(SurfaceId, crate::focus::SurfaceClosedOutcome)>,
    timers: TimerTable,
    counts: Counts,
    /// How many controls the layouts of the layout passes visited so far.
    #[cfg(feature = "call-probes")]
    layout_visits: u64,
    /// Total sub-parts reported by measured leaves across completed layouts.
    #[cfg(feature = "call-probes")]
    leaf_parts: u64,
    /// Whether measured leaves skip reusing previous boxes during layout.
    #[cfg(feature = "call-probes")]
    skip_leaf_reuse: bool,
    rounds: u64,
    built: bool,
    layouts: BTreeMap<SurfaceId, Kept>,
    /// The most bytes of `layouts` and `drawn` that stay after a round.
    most_layout_bytes: usize,
    /// Whether the latest layout pass left no layouts because they alone were
    /// more than that.
    layouts_dropped: bool,
    /// The number of the last move of each control whose measured leaf had a
    /// place that was brought into view, with the surface when that has a tree of
    /// its own, whose controls can have the same numbers as those of the main
    /// one.
    revealed: BTreeMap<(Option<SurfaceId>, WidgetId), u64>,
    /// The latest drawing of each surface.
    drawn: BTreeMap<SurfaceId, LastFrame>,
    /// The accessibility tree of each surface as the runtime last gave it
    /// in an update, which the next update starts from.
    pushed: BTreeMap<SurfaceId, Pushed>,
    /// Whether a view rebuilt the tree, or a handler of a control took its
    /// presentation state through `Context::state_mut`, since the latest
    /// drawing pass.
    changed: bool,
    /// Whether a handler took presentation state mutably together with
    /// [`Context::request_frame`], deferring the draw to the shell's
    /// [`FrameClock`](crate::FrameClock) when driven by
    /// [`Shell::step_frame_round`](crate::Shell::step_frame_round).
    paced_changed: bool,
    /// Surfaces for which a control called [`Context::request_frame`] in the
    /// current round.
    frame_request_surfaces: BTreeSet<SurfaceId>,
    /// Whether a control without an associated active surface called
    /// [`Context::request_frame`] in the current round.
    frame_request_any: bool,
    /// Forces a view rebuild on the next round even if no message was handled
    /// (for example after an external driver opens or closes an auxiliary
    /// surface view).
    dirty_view: bool,
    /// The key events that wait for the next round because a control put one
    /// of them off or the layouts were dropped for their bytes, each with the
    /// region generation of its surface when the round that first took it
    /// started.
    waiting: Vec<(Event, RegionGen)>,
    /// Whether the model or the control tree may be newer than the kept
    /// layouts: a key has produced a message, or a view was rebuilt, since
    /// the latest layout pass.
    layouts_stale: bool,
}

impl<A: App> Default for Runtime<A> {
    fn default() -> Self {
        Runtime {
            tree: Tree::new(),
            surface_trees: BTreeMap::new(),
            auxiliary_surfaces: BTreeSet::new(),
            focus: FocusTable::default(),
            nav: BTreeMap::new(),
            keymap_profile: KeyMapProfile::Host,
            pending_synthetic_releases: Vec::new(),
            pending_closed: Vec::new(),
            timers: TimerTable::default(),
            counts: Counts::default(),
            #[cfg(feature = "call-probes")]
            layout_visits: 0,
            #[cfg(feature = "call-probes")]
            leaf_parts: 0,
            #[cfg(feature = "call-probes")]
            skip_leaf_reuse: false,
            rounds: 0,
            built: false,
            layouts: BTreeMap::new(),
            most_layout_bytes: MAX_LAYOUT_BYTES,
            layouts_dropped: false,
            revealed: BTreeMap::new(),
            drawn: BTreeMap::new(),
            pushed: BTreeMap::new(),
            changed: false,
            paced_changed: false,
            frame_request_surfaces: BTreeSet::new(),
            frame_request_any: false,
            dirty_view: false,
            waiting: Vec::new(),
            layouts_stale: false,
        }
    }
}

/// A round between its two steps: the effects of the event and update
/// passes are ready, and [`Round::finish`] runs the view pass.
#[must_use = "a round ends with its second step, `finish`"]
pub struct Round<'r, A: App> {
    runtime: &'r mut Runtime<A>,
    effects: Vec<Effect<A::Port>>,
    record: Record,
    handled: bool,
    time: MonoTime,
    unfinished_jobs: usize,
}

impl<A: App> Round<'_, A> {
    /// The effects of the round, in the order they were produced.
    pub fn effects(&self) -> &[Effect<A::Port>] {
        &self.effects
    }

    /// Takes the effects of the round, to hand them to the execution port.
    pub fn take_effects(&mut self) -> Vec<Effect<A::Port>> {
        std::mem::take(&mut self.effects)
    }

    /// Marks the round as requiring a view-pass rebuild (used by [`Shell`](crate::Shell)
    /// when a coalesced frame-clock tick updates application animation state).
    pub(crate) fn mark_view_dirty(&mut self) {
        self.handled = true;
    }

    /// Takes any control frame requests recorded during the round's event pass
    /// so [`Shell::step_frame_round`](crate::Shell::step_frame_round) can
    /// schedule one-shot [`FrameClock`](crate::FrameClock) pulses.
    pub(crate) fn take_frame_requests(&mut self) -> (BTreeSet<SurfaceId>, bool) {
        let surfaces = std::mem::take(&mut self.runtime.frame_request_surfaces);
        let any = std::mem::take(&mut self.runtime.frame_request_any);
        (surfaces, any)
    }

    /// Drops the layouts and the latest drawings of all surfaces, which
    /// [`Round::finish_with`] then makes again. The accessibility trees, the
    /// offsets of scroll containers and all other state of the controls stay.
    pub(crate) fn discard_layouts(&mut self) {
        self.runtime.layouts.clear();
        self.runtime.drawn.clear();
    }

    /// Clears deferred paced-change state once
    /// [`Shell::step_frame_round`](crate::Shell::step_frame_round) has scheduled
    /// the corresponding one-shot [`FrameClock`](crate::FrameClock) pulse.
    pub(crate) fn clear_paced_changed(&mut self) {
        self.runtime.paced_changed = false;
    }

    /// The second step without a layout pass: calls `view` if the round
    /// handled a message, or if the tree has not been built yet, and
    /// rebuilds the tree from it; then gives the next deadline and the
    /// round's record. The layouts of the surfaces stay as they were,
    /// nothing is drawn, and no accessibility update is given: the tree of
    /// each surface's latest update stays as it was.
    pub fn finish(self, app: &A) -> Output {
        self.end(app, None)
    }

    /// The second step with the layout pass: the view pass of
    /// [`Round::finish`], then the layout pass, which lays out each surface
    /// of `input` in the order of the surfaces, with the size of the surface
    /// as the tight constraint of the root, the tokens and the font set of
    /// `input`; then the next deadline and the round's record.
    ///
    /// The runtime keeps each surface's layout for the next round, which
    /// lays out only dirty subtrees: a control is dirty when it is new,
    /// when its layout node differs other than in its request, or when
    /// its children differ. A subtree without a dirty control under the
    /// constraint of the round before keeps its layout; a box whose control
    /// is not dirty keeps its size and its children's positions while its
    /// children come out with the sizes and baselines of the round before,
    /// so the work goes up from a dirty control only while sizes or
    /// baselines change, and stops at the latest at a box under a tight
    /// constraint, a layout boundary, whose baseline stays. A change of the
    /// request of a scroll container alone moves only the container's
    /// content, and that of a [scroll list](crate::ScrollList) lays out the
    /// children that come into view. Another size, other tokens or another font
    /// set lays the surface out whole. The result is that of [`layout`](crate::layout())
    /// byte for byte.
    ///
    /// After the layout pass, each scroll container learns its offset
    /// through [`Control::scrolled`], and each scroll list its place through
    /// [`Control::listed`]. Then the kept layouts take each
    /// container's offset from the request that its node gives after that,
    /// brought into the range of its content, without laying anything out,
    /// and a surface with a scroll list that asks for another place than the one
    /// that it has there is laid out again, as when another surface that shows
    /// the same tree decided the place. So each is the layout of the tree as
    /// the round leaves it, unless
    /// `scrolled` changes a node in more than its request or to a request
    /// whose absolute value exceeds `MAX_LAYOUT_INPUT`. A surface that
    /// `input` does not list loses its layout, and so does a surface whose
    /// layout fails; the record names the error.
    ///
    /// Then the drawing pass goes through the surfaces that have a layout,
    /// in the order of the surfaces. It builds the display list of a whole
    /// surface, with the tokens of `input`, when its picture may have
    /// changed: when its layout tree differs from that of its latest
    /// drawing, which covers a scroll offset that changed, also through
    /// what [`Control::scrolled`] writes back; when, since the drawing pass
    /// before, a view rebuilt the tree or a handler of a control took its
    /// presentation state through [`Context::state_mut`]; and when the
    /// surface has a pending region or must have a frame. A handler that
    /// only reads its state, or declines a command without taking it,
    /// counts as no change of its presentation state.
    ///
    /// The update region of the surface is that of
    /// [`update_region`](kosmo_render::update_region) from the display
    /// list of its latest drawing to the new one: the boxes of the commands
    /// that changed. It is the whole surface on the first drawing, with
    /// another size, other tokens or another font set than the latest, after a
    /// driver has shown a picture of its own through
    /// [`Shell::present`](crate::Shell::present), and for another display list
    /// after the latest was dropped for its bytes. The frame of the output
    /// holds the whole list, and as its damage region the update region
    /// joined with the pending region of the surface in `input`. A surface
    /// with neither has no frame, or, when `input` says that it must have
    /// one, a frame of the pixel at (0, 0). A drawing pass that fails gives
    /// the surface no frame; the record and [`Output::paint_errors`] name
    /// the error, and the next frame of the surface is whole.
    ///
    /// Last, the accessibility pass builds the AccessKit tree of each
    /// surface that has a layout, in the order of the surfaces: one node
    /// for each control, whose identifier is the control's identity as
    /// [`WidgetId::to_bits`] gives it, with the control tree's root as its
    /// root, and one for the text run of a text input that gives one. A
    /// control's node starts from its layout node and goes through
    /// [`Control::accessibility`], called once for each control; then the
    /// pass sets its children, in the order of the control tree, and its
    /// bounding box, the control's box in the coordinates of the surface,
    /// moved by the scroll offsets of its ancestors and neither clipped nor
    /// transformed, and gives a scroll container its offset and range and
    /// makes it clip its children. The focus is the control that the view
    /// marks as focused, or the root without one. The pass compares the
    /// nodes it built with the surface's tree as of its latest update, and
    /// [`Output::accessibility`] holds an update for each surface where a
    /// node or the focus differs: the nodes that differ, new nodes and
    /// parents whose children changed among them, and the focus. The
    /// first update of a surface, and the first after
    /// [`Runtime::push_failed`], holds the whole tree and the tree
    /// information, and so does an update whose root changed. A surface
    /// without a layout gets no update and keeps its latest tree. The
    /// nodes are compared, not the controls, so a change through interior
    /// mutability is pushed too.
    ///
    /// With the feature `call-probes`, which only the command line turns
    /// on, each call records the call probe `kosmo-ui::finish_with` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn finish_with(self, app: &A, input: LayoutInput<'_>) -> Output {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::finish_with");
        self.end(app, Some(input))
    }

    /// The second step, with the layout pass when there is `input`.
    fn end(self, app: &A, input: Option<LayoutInput<'_>>) -> Output {
        let Round {
            runtime,
            mut record,
            handled,
            time,
            unfinished_jobs,
            ..
        } = self;
        let prev_main_focused = runtime.tree.focused();
        let force_view = std::mem::take(&mut runtime.dirty_view);
        let rebuild_views = handled || force_view || !runtime.built;
        runtime.layouts_stale |= rebuild_views;
        let view = if rebuild_views {
            match runtime.tree.rebuild(&app.view()) {
                Ok(()) => {
                    runtime.built = true;
                    runtime.changed = true;
                    record.push(format!("view rebuilt controls {}", runtime.tree.len()));
                    let new_main_focused = runtime.tree.focused();
                    if prev_main_focused != new_main_focused
                        && let Some(active) = runtime.focus.active_surface()
                        && !runtime.surface_trees.contains_key(&active)
                    {
                        runtime.sync_view_focus_change(
                            active,
                            prev_main_focused,
                            new_main_focused,
                            time,
                            &mut record,
                        );
                    }
                    ViewPass::Rebuilt
                }
                Err(error) => {
                    record.push(format!("view rejected {error}"));
                    ViewPass::Rejected(error)
                }
            }
        } else {
            record.push("view skipped".to_string());
            ViewPass::Skipped
        };
        if std::mem::take(&mut runtime.paced_changed) {
            runtime.changed = true;
        }
        runtime.frame_request_surfaces.clear();
        runtime.frame_request_any = false;
        let mut frames = Vec::new();
        let mut paint_errors = Vec::new();
        let mut accessibility = Vec::new();
        if let Some(input) = input {
            let LayoutInput {
                fonts,
                fonts_id,
                tokens,
                sizes,
                pending,
                present,
            } = input;
            for &surface in sizes.keys() {
                if let Some(surface_view) = app.surface_view(surface) {
                    runtime.auxiliary_surfaces.insert(surface);
                    let existed = runtime.surface_trees.contains_key(&surface);
                    if rebuild_views || !existed {
                        let prev_focused = runtime
                            .surface_trees
                            .get(&surface)
                            .and_then(|tree| tree.focused());
                        let surface_tree = runtime
                            .surface_trees
                            .entry(surface)
                            .or_insert_with(Tree::new);
                        match surface_tree.rebuild(&surface_view) {
                            Ok(()) => {
                                let new_focused = surface_tree.focused();
                                runtime.changed = true;
                                if prev_focused != new_focused
                                    && runtime.focus.active_surface() == Some(surface)
                                {
                                    runtime.sync_view_focus_change(
                                        surface,
                                        prev_focused,
                                        new_focused,
                                        time,
                                        &mut record,
                                    );
                                }
                            }
                            Err(error) => {
                                record.push(format!("view rejected {error}"));
                                runtime.surface_trees.remove(&surface);
                                runtime.changed = true;
                            }
                        }
                    }
                } else if runtime.surface_trees.remove(&surface).is_some() {
                    runtime.changed = true;
                }
            }
            runtime.lay_out(fonts, fonts_id, &tokens, &sizes, &mut record);
            runtime.layouts_stale = false;
            for (surface, drawn) in runtime.draw(&tokens, fonts_id, &sizes, &pending, &present) {
                match drawn {
                    Ok((list, damage)) => frames.push((surface, list, damage)),
                    Err(error) => {
                        record.push(format!(
                            "paint surface {} failed {}",
                            surface.get(),
                            describe_paint_error(error)
                        ));
                        paint_errors.push((surface, error));
                    }
                }
            }
            accessibility = runtime.access();
            runtime.keep_within_bytes();
        }
        let polling = (unfinished_jobs > 0).then(|| time.saturating_add_nanos(JOB_POLL_INTERVAL));
        let next_deadline = match (runtime.timers.next_deadline(), polling) {
            _ if !runtime.waiting.is_empty() => Some(time),
            (Some(timer), Some(polling)) => Some(timer.min(polling)),
            (timer, polling) => timer.or(polling),
        };
        record.push(match next_deadline {
            Some(deadline) => format!("deadline {}", deadline.as_nanos()),
            None => "deadline none".to_string(),
        });
        Output {
            record,
            next_deadline,
            view,
            accessibility,
            frames,
            paint_errors,
        }
    }
}

/// The messages of a round's event pass, in their two groups.
struct Queue<A: App> {
    /// Receipts, then the messages of key events.
    first: Vec<Message<A>>,
    /// The messages of other platform events.
    platform: Vec<Message<A>>,
    /// Whether a control may put the key that is being taken off: any key
    /// but one that has waited and now comes first, unless the view is
    /// marked to be rebuilt in this round.
    may_wait: bool,
}

impl<A: App> Runtime<A> {
    /// A runtime with an empty control tree; its first round builds the
    /// tree.
    pub fn new() -> Runtime<A> {
        Runtime::default()
    }

    /// The active outermost key-map profile ([`KeyMapProfile::Host`] by
    /// default).
    pub const fn keymap_profile(&self) -> KeyMapProfile {
        self.keymap_profile
    }

    /// Selects the outermost key-map profile ([`KeyMapProfile::Host`] or
    /// [`KeyMapProfile::Device`]) used by key dispatch.
    pub fn set_keymap_profile(&mut self, profile: KeyMapProfile) {
        self.keymap_profile = profile;
    }

    /// The control tree.
    pub fn tree(&self) -> &Tree<A> {
        &self.tree
    }

    /// The layout tree of `surface` from the latest layout pass that laid it
    /// out, or `None` when none did, the latest failed, or the layouts alone are
    /// more than [`MAX_LAYOUT_BYTES`]. Its [`LayoutTree::result`] is what hit
    /// testing reads.
    pub fn layout(&self, surface: SurfaceId) -> Option<&LayoutTree> {
        self.layouts.get(&surface).map(Kept::tree)
    }

    /// Tells the runtime that the platform did not take the latest
    /// accessibility update of `surface`, so that the next update for the
    /// surface holds the whole tree with the tree information. The shell
    /// calls it when pushing an update fails, for that update's surface and
    /// for the surfaces of the updates after it; a driver that pushes
    /// [`Output::accessibility`] itself calls it in the same way.
    pub fn push_failed(&mut self, surface: SurfaceId) {
        self.pushed.remove(&surface);
    }

    /// The control tree dedicated to auxiliary `surface`, when [`App::surface_view`]
    /// provided one.
    pub fn surface_tree(&self, surface: SurfaceId) -> Option<&Tree<A>> {
        self.surface_trees.get(&surface)
    }

    /// Marks the runtime so the next round rebuilds main and auxiliary surface
    /// views even if no message was handled during the event pass.
    ///
    /// The boxes of the last layout are out of date in that round, so a key
    /// that needs them waits for the round after it, as
    /// [`Context::defer`](crate::Context::defer) says. So a driver marks the
    /// view only when something changed: if it did so before every round,
    /// such a key would never be decided and the event loop never block.
    pub fn mark_view_dirty(&mut self) {
        self.dirty_view = true;
        self.changed = true;
    }

    /// Dispatches a semantic [`Command`] (for example a command returned by
    /// [`OpenPalette::execute_selected`](crate::OpenPalette::execute_selected))
    /// directly through [`App::command`] and [`App::update`], registering any
    /// timers requested by `update`, marking the view dirty as
    /// [`Runtime::mark_view_dirty`] does, and returning the produced job
    /// [`Effect`]s (`None` when `app.command` declined the command).
    pub fn dispatch_command(
        &mut self,
        app: &mut A,
        command: &crate::command::Command,
        time: MonoTime,
    ) -> Option<Vec<Effect<A::Port>>> {
        let message = app.command(command)?;
        let mut out = Out::new(time);
        app.update(Message::Own(message), &mut out);
        for request in std::mem::take(&mut out.timers) {
            if self.timers.register(request).is_err() {
                self.counts.timers_refused = self.counts.timers_refused.saturating_add(1);
            }
        }
        self.dirty_view = true;
        self.changed = true;
        Some(out.effects)
    }

    fn tree_for(&self, surface: SurfaceId) -> &Tree<A> {
        self.surface_trees.get(&surface).unwrap_or(&self.tree)
    }

    /// Whether `surface` previously received a dedicated view from
    /// [`App::surface_view`] and currently has none (because the auxiliary view
    /// closed or was rejected). Retired auxiliary surfaces skip layout, draw,
    /// accessibility, and key dispatch instead of falling back to `self.tree`.
    fn is_retired_auxiliary(&self, surface: SurfaceId) -> bool {
        self.auxiliary_surfaces.contains(&surface) && !self.surface_trees.contains_key(&surface)
    }

    /// Clears layout, previous-frame and pushed accessibility state for a
    /// closed surface so it does not linger in the runtime.
    pub(crate) fn forget_surface(&mut self, surface: SurfaceId) {
        self.auxiliary_surfaces.remove(&surface);
        self.surface_trees.remove(&surface);
        self.layouts.remove(&surface);
        self.drawn.remove(&surface);
        self.pushed.remove(&surface);
    }

    /// Notes that a driver has shown a picture of its own on `surface`, so
    /// that the next frame of the surface is whole. It asks for no frame.
    pub(crate) fn drew_foreign(&mut self, surface: SurfaceId) {
        if let Some(last) = self.drawn.get_mut(&surface) {
            last.foreign = true;
        }
    }

    /// The runtime with the byte limit `most` instead of [`MAX_LAYOUT_BYTES`].
    pub fn with_layout_byte_limit(self, most: usize) -> Runtime<A> {
        Runtime {
            most_layout_bytes: most,
            ..self
        }
    }

    /// What the runtime keeps of the layouts of its surfaces, with the display
    /// lists that were drawn last: the boxes of all controls, and the bytes
    /// that these, their texts, their measured leaves and the lists count.
    pub fn layout_reading(&self) -> Reading {
        let boxes = self.layouts.values().map(|kept| kept.tree().boxes().len());
        let layouts = self.layouts.values().map(Kept::bytes).sum::<usize>();
        Reading {
            entries: boxes.sum(),
            bytes: layouts + self.drawn_bytes(),
            most_entries: MAX_SURFACES * MAX_WIDGETS,
            most_bytes: self.most_layout_bytes,
        }
    }

    /// The bytes of the latest drawing of each surface.
    fn drawn_bytes(&self) -> usize {
        let drawn = self.drawn.values();
        drawn.map(|last| last.picture.bytes()).sum()
    }

    /// Drops the latest drawings but for their hashes when the layouts and they
    /// count more than the byte limit, and the layouts too when these alone do.
    /// The next round makes again what is missing. While a key waits, the
    /// layouts stay for it: the next round comes at once, and may drop them.
    fn keep_within_bytes(&mut self) {
        let Reading {
            bytes, most_bytes, ..
        } = self.layout_reading();
        if bytes > most_bytes {
            let layouts = bytes - self.drawn_bytes();
            for last in self.drawn.values_mut() {
                last.picture.drop_rest();
            }
            if layouts > most_bytes && self.waiting.is_empty() {
                self.layouts.clear();
                self.layouts_dropped = true;
            }
        }
    }

    /// What the runtime dropped or refused so far.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// How many controls the layout passes of this runtime visited so far,
    /// over all its surfaces. The first layout of a surface visits each of
    /// its controls once, except those in the children that a scroll list does
    /// not come to while it looks for its place. A later one visits a control
    /// when it comes to its box, to lay it out again or to take it from the
    /// layout before; a subtree that it takes whole counts once, for its root.
    /// So the difference over a round tells how far the round's layout pass
    /// went.
    ///
    /// Only layouts that were completed count: the visits of a layout that
    /// failed are lost. The comparison of every control's layout node with
    /// the one before, with which each layout starts, is no visit, and no
    /// runtime counts a call of [`layout`](crate::layout()). The count is
    /// not in the event handling record.
    ///
    /// It exists only with the feature `call-probes`, which only the
    /// command line turns on, for tests; without it nothing is counted.
    #[cfg(feature = "call-probes")]
    pub fn layout_visits(&self) -> u64 {
        self.layout_visits
    }

    /// Total sub-parts reported by measured leaves through
    /// [`MeasureContext::count_parts`](crate::MeasureContext::count_parts)
    /// across completed layout passes of this runtime. Sub-parts from a layout
    /// pass that failed are discarded, matching [`Runtime::layout_visits`].
    ///
    /// It exists only with the feature `call-probes`, which only the command
    /// line turns on, for tests; without it nothing is counted.
    #[cfg(feature = "call-probes")]
    pub fn leaf_parts(&self) -> u64 {
        self.leaf_parts
    }

    /// Controls whether measured leaves skip reusing their previous boxes
    /// during layout passes (`false` by default). Used by tests to verify that
    /// work-count gates fail when reuse is disabled.
    ///
    /// It exists only with the feature `call-probes`, which only the command
    /// line turns on; without it no switch exists.
    #[cfg(feature = "call-probes")]
    pub fn set_skip_leaf_reuse(&mut self, skip: bool) {
        self.skip_leaf_reuse = skip;
    }

    /// The focus stamp of the latest focus in of `surface` that a round
    /// took, and whether the surface holds focus, as the focus check reads
    /// them; `None` before the surface's first focus in.
    pub fn focus(&self, surface: SurfaceId) -> Option<(Stamp, bool)> {
        self.focus.get(surface)
    }

    /// The current monotonic intra-surface [`RegionGen`] of `surface`.
    pub fn region_gen(&self, surface: SurfaceId) -> RegionGen {
        self.focus.region_gen(surface)
    }

    /// The effective focus triple `(Epoch, FocusGen, RegionGen)` of `surface`
    /// and whether it currently holds focus; `None` before its first focus in.
    pub fn effective_focus(
        &self,
        surface: SurfaceId,
    ) -> Option<(Epoch, FocusGen, RegionGen, bool)> {
        self.focus.effective(surface)
    }

    /// The synthesized [`EffectiveGen`] of `surface` and whether it currently
    /// holds focus; `None` before its first focus in.
    pub fn effective_gen(&self, surface: SurfaceId) -> Option<(EffectiveGen, bool)> {
        self.focus.effective_gen(surface)
    }

    /// The physical keys currently tracked as held on `surface`, in sorted
    /// order. Leaving focus clears held keys so no key stays stuck.
    pub fn held_keys(&self, surface: SurfaceId) -> Vec<HidUsage> {
        self.focus.held_keys(surface)
    }

    /// The physical keys currently suppressed on `surface` after a synthetic
    /// release on focus departure (blocking trailing repeats, long-presses, or
    /// orphan releases until a fresh press arrives), in sorted order.
    pub fn suppressed_keys(&self, surface: SurfaceId) -> Vec<HidUsage> {
        self.focus.suppressed_keys(surface)
    }

    /// Closes `surface` in the runtime, immediately clearing its focus record,
    /// held keys, attached navigation state, layout, drawn frame, and pushed
    /// accessibility state and returning focus along any surviving parent
    /// chain. Synthetic key releases, region `Control::focus(false/true)`
    /// notifications, and `surface-closed`/`focus-returned` record entries are
    /// finalized at the start of the next [`Runtime::round`] through the same
    /// path as [`Event::SurfaceClosed`].
    pub fn close_surface(&mut self, surface: SurfaceId) {
        let outcome = self.close_surface_core(surface);
        self.pending_closed.push((surface, outcome));
        self.changed = true;
    }

    fn close_surface_core(&mut self, surface: SurfaceId) -> crate::focus::SurfaceClosedOutcome {
        let outcome = self.focus.surface_closed(surface);
        self.nav.remove(&surface);
        self.forget_surface(surface);
        if let Some(restored) = outcome.restored_surface
            && let Some(next) = outcome.restored_region_gen
            && let Some(nav) = self.nav.get_mut(&restored)
        {
            nav.manager.sync_region_gen(next);
        }
        outcome
    }

    /// Records `parent` as the parent surface of `child` so closing `child`
    /// via [`Event::SurfaceClosed`] while focused returns focus along its
    /// surviving parent chain.
    pub fn register_surface_parent(&mut self, child: SurfaceId, parent: SurfaceId) {
        self.focus.register_parent(child, parent);
    }

    /// Seeds `surface`'s initial [`RegionGen`] when it has not yet advanced
    /// past [`RegionGen::INITIAL`], keeping any attached [`FocusManager`]
    /// synchronized. Calls on a surface whose [`RegionGen`] is already
    /// non-zero have no effect so generation order remains monotonic.
    pub fn seed_region_gen(&mut self, surface: SurfaceId, region: RegionGen) {
        self.focus.seed_region_gen(surface, region);
        let synced = self.focus.region_gen(surface);
        if let Some(nav) = self.nav.get_mut(&surface) {
            nav.manager.sync_region_gen(synced);
        }
    }

    /// Checks whether a key event carrying an explicit [`EffectiveGen`] would
    /// pass the two-level focus gate for `surface`, incrementing the matching
    /// drop counter in [`Runtime::counts`] when dropped without mutating focus
    /// or held-key state.
    ///
    /// Note: this helper has the side effect of incrementing [`Runtime::counts`]
    /// on rejection; it is intended for verification harnesses exercising
    /// explicit effective-generation triples outside [`Runtime::round`].
    #[doc(hidden)]
    pub fn check_effective_key(&mut self, surface: SurfaceId, effective: EffectiveGen) -> bool {
        match self
            .focus
            .check(surface, effective.stamp(), effective.region)
        {
            Ok(()) => true,
            Err(reason) => {
                match reason {
                    Dropped::Epoch => {
                        self.counts.dropped_epoch = self.counts.dropped_epoch.saturating_add(1);
                    }
                    Dropped::Generation => {
                        self.counts.dropped_generation =
                            self.counts.dropped_generation.saturating_add(1);
                    }
                    Dropped::RegionGeneration => {
                        self.counts.dropped_region_generation =
                            self.counts.dropped_region_generation.saturating_add(1);
                    }
                    Dropped::NoFocus => {
                        self.counts.dropped_no_focus =
                            self.counts.dropped_no_focus.saturating_add(1);
                    }
                }
                false
            }
        }
    }

    /// Attaches a [`FocusTree`] and [`FocusManager`] to `surface`, aligning
    /// the manager's stamp and [`RegionGen`] with the runtime's `FocusTable`
    /// so both share a single generation source of truth.
    ///
    /// While navigation state is attached to `surface`:
    /// - Command dispatch builds its focus chain via [`filter_focus_chain`],
    ///   restricting delivery to the active page, active scope, and optional
    ///   permitted root (background pages receive zero commands).
    /// - Unhandled `FOCUS_NEXT`, `FOCUS_PREV`, and `FOCUS_UP/DOWN/LEFT/RIGHT`
    ///   commands are handled by default Tab/spatial navigation before
    ///   bubbling to [`App::command`]; when no target exists, the command
    ///   bubbles outward as unhandled.
    /// - Region/page transitions advance the surface's `FocusTable`
    ///   [`RegionGen`] and clear held keys atomically.
    pub fn attach_focus_nav(
        &mut self,
        surface: SurfaceId,
        tree: FocusTree,
        mut manager: FocusManager,
    ) {
        if let Some((stamp, _)) = self.focus.get(surface) {
            manager.set_stamp(stamp);
        }
        manager.sync_region_gen(self.focus.region_gen(surface));
        self.nav.insert(
            surface,
            SurfaceNav {
                tree,
                manager,
                permitted_root: None,
                modal_traps: Vec::new(),
            },
        );
    }

    /// Configures an optional `permitted_root` for [`filter_focus_chain`] and
    /// [`FocusManager`] on `surface`.
    pub fn set_permitted_root(&mut self, surface: SurfaceId, permitted_root: Option<WidgetId>) {
        if let Some(nav) = self.nav.get_mut(&surface) {
            nav.permitted_root = permitted_root;
            nav.manager.set_permitted_root(permitted_root);
        }
    }

    /// Activates a modal dialog focus trap on `surface`, constraining Tab,
    /// spatial navigation, focus transfer, and focus chains to `dialog_root`
    /// inside `(dialog_page, dialog_scope)` with [`ScopeWrap::Wrap`](crate::ScopeWrap::Wrap)
    /// and advancing [`RegionGen`].
    pub fn enter_modal_dialog(
        &mut self,
        surface: SurfaceId,
        dialog_page: PageId,
        dialog_scope: ScopeId,
        dialog_root: WidgetId,
    ) -> Result<Option<(ModalFocusTrap, FocusTransition)>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let (trap, transition) =
            nav.manager
                .enter_modal_dialog(&nav.tree, dialog_page, dialog_scope, dialog_root)?;
        nav.permitted_root = nav.manager.permitted_root();
        nav.modal_traps.push(trap);
        if transition.region_changed {
            if let Some((_, released)) = self.focus.advance_region(surface) {
                for usage in released {
                    self.pending_synthetic_releases.push((surface, usage));
                }
            }
            nav.manager.sync_region_gen(self.focus.region_gen(surface));
        }
        self.changed = true;
        Ok(Some((trap, transition)))
    }

    /// Exits a modal dialog focus trap on `surface`, restoring the opener
    /// page, scope, `permitted_root`, and focused control while advancing
    /// [`RegionGen`].
    pub fn exit_modal_dialog(
        &mut self,
        surface: SurfaceId,
        trap: ModalFocusTrap,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let transition = nav.manager.exit_modal_dialog(&nav.tree, trap)?;
        nav.permitted_root = nav.manager.permitted_root();
        if nav.modal_traps.last() == Some(&trap) {
            nav.modal_traps.pop();
        }
        if transition.region_changed {
            if let Some((_, released)) = self.focus.advance_region(surface) {
                for usage in released {
                    self.pending_synthetic_releases.push((surface, usage));
                }
            }
            nav.manager.sync_region_gen(self.focus.region_gen(surface));
        }
        self.changed = true;
        Ok(Some(transition))
    }

    /// Returns the attached [`FocusTree`] of `surface`, if any.
    pub fn focus_tree(&self, surface: SurfaceId) -> Option<&FocusTree> {
        self.nav.get(&surface).map(|nav| &nav.tree)
    }

    /// Returns a mutable reference to the attached [`FocusTree`] of `surface`,
    /// if any.
    pub fn focus_tree_mut(&mut self, surface: SurfaceId) -> Option<&mut FocusTree> {
        self.nav.get_mut(&surface).map(|nav| &mut nav.tree)
    }

    /// Returns the attached [`FocusManager`] of `surface`, if any.
    pub fn focus_manager(&self, surface: SurfaceId) -> Option<&FocusManager> {
        self.nav.get(&surface).map(|nav| &nav.manager)
    }

    /// Returns a mutable reference to the attached [`FocusManager`] of
    /// `surface`, if any.
    ///
    /// Intended for configuration such as [`FocusManager::set_region_default`]
    /// and [`FocusManager::set_scope_policy`]. Focus transitions on a
    /// runtime-attached manager should go through [`Runtime::switch_page`],
    /// [`Runtime::request_focus`], or [`Runtime::reconcile_focus`] so
    /// `FocusTable`'s [`RegionGen`] stays synchronized and released keys are
    /// recorded.
    pub fn focus_manager_mut(&mut self, surface: SurfaceId) -> Option<&mut FocusManager> {
        self.nav.get_mut(&surface).map(|nav| &mut nav.manager)
    }

    /// Switches `surface`'s active page and focus scope, keeping
    /// [`FocusManager`] and the runtime's `FocusTable` [`RegionGen`]
    /// synchronized and queueing any released keys for the next round's
    /// record.
    pub fn switch_page(
        &mut self,
        surface: SurfaceId,
        page: PageId,
        scope: ScopeId,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let transition = nav.manager.switch_page(&nav.tree, page, scope)?;
        if transition.region_changed {
            if let Some((_, released)) = self.focus.advance_region(surface) {
                for usage in released {
                    self.pending_synthetic_releases.push((surface, usage));
                }
            }
            nav.manager.sync_region_gen(self.focus.region_gen(surface));
        }
        if transition.previous_widget != transition.current_widget || transition.region_changed {
            self.changed = true;
        }
        Ok(Some(transition))
    }

    /// Requests a permission-checked focus transfer on `surface`, keeping
    /// [`FocusManager`] and the runtime's `FocusTable` [`RegionGen`]
    /// synchronized and queueing any released keys for the next round's
    /// record.
    pub fn request_focus(
        &mut self,
        surface: SurfaceId,
        requester: WidgetId,
        target: WidgetId,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let transition = nav.manager.request_focus(&nav.tree, requester, target)?;
        if transition.region_changed {
            if let Some((_, released)) = self.focus.advance_region(surface) {
                for usage in released {
                    self.pending_synthetic_releases.push((surface, usage));
                }
            }
            nav.manager.sync_region_gen(self.focus.region_gen(surface));
        }
        if transition.previous_widget != transition.current_widget || transition.region_changed {
            self.changed = true;
        }
        Ok(Some(transition))
    }

    /// Reconciles focus on `surface` after mutating its [`FocusTree`],
    /// keeping `FocusTable` [`RegionGen`] synchronized and queueing any
    /// released keys for the next round's record.
    pub fn reconcile_focus(
        &mut self,
        surface: SurfaceId,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let Some(transition) = nav.manager.reconcile(&nav.tree)? else {
            return Ok(None);
        };
        if transition.region_changed {
            if let Some((_, released)) = self.focus.advance_region(surface) {
                for usage in released {
                    self.pending_synthetic_releases.push((surface, usage));
                }
            }
            nav.manager.sync_region_gen(self.focus.region_gen(surface));
        }
        if transition.previous_widget != transition.current_widget || transition.region_changed {
            self.changed = true;
        }
        Ok(Some(transition))
    }

    /// Ends the keys that are held on `surface`, as a focus change to another
    /// region does: the repeats of each do nothing until it is pressed again.
    ///
    /// It is for an application that moves the focus away from a control that is
    /// gone, so that a key that is held there does not go on at another one. The
    /// presses that wait for the next round stay.
    pub fn end_held_keys(&mut self, surface: SurfaceId) {
        let ended = self.focus.clear_held_keys(surface).into_iter();
        self.pending_synthetic_releases
            .extend(ended.map(|usage| (surface, usage)));
    }

    /// Advances `surface`'s intra-surface [`RegionGen`] by 1, returning `None`
    /// without wrapping if it is already at `u64::MAX`.
    #[cfg(test)]
    pub(crate) fn advance_region_gen(&mut self, surface: SurfaceId) -> Option<RegionGen> {
        self.focus.advance_region(surface).map(|(next, _)| next)
    }

    /// The first step of a round: the event pass and the update pass.
    ///
    /// The event pass queues the receipts, checks and dispatches the key
    /// events, hands focus changes to the region's root, queues the job
    /// reports and the due timers; the update pass calls `update` once for
    /// each message, in order. Platform events are taken in their order,
    /// so a focus change applies to the key events after it, and the
    /// messages of key events come before those of other platform events.
    /// The keys that the round before put off come before the platform
    /// events of this one; once a control puts a key off, the later keys of
    /// the round wait with it, and other events do not.
    /// The effects of handlers and of `update` are in the returned round;
    /// timer requests are registered once `update` has run.
    pub fn round(&mut self, app: &mut A, input: Input<A::Port>) -> Round<'_, A> {
        self.frame_request_surfaces.clear();
        self.frame_request_any = false;
        self.rounds = self.rounds.saturating_add(1);
        let mut record = Record::default();
        record.push(format!(
            "round {} time {}",
            self.rounds,
            input.time.as_nanos()
        ));
        for (surface, usage) in self.pending_synthetic_releases.drain(..) {
            record.push(format!(
                "synthetic-release surface {} usage {:x}:{:x}",
                surface.get(),
                usage.page,
                usage.id
            ));
        }
        let mut out = Out::new(input.time);
        let mut queue = Queue {
            first: Vec::new(),
            platform: Vec::new(),
            may_wait: true,
        };
        let pending_closed = std::mem::take(&mut self.pending_closed);
        for (surface, outcome) in pending_closed {
            self.finish_surface_closed(surface, outcome, &mut queue, &mut out, &mut record);
        }

        for receipt in input.receipts {
            match receipt {
                Receipt::Accepted(submission) => {
                    record.push(format!("receipt accepted {submission:?}"));
                    queue.first.push(Message::Accepted(submission));
                }
                Receipt::Rejected(rejection) => {
                    record.push(format!("receipt rejected {rejection:?}"));
                    queue.first.push(Message::Rejected(rejection));
                }
                Receipt::Cancelled(answer) => {
                    record.push(format!("cancel answered {answer:?}"));
                }
            }
        }
        let mut round_start_regions: BTreeMap<SurfaceId, RegionGen> = BTreeMap::new();
        for event in &input.events {
            let surface = event.surface();
            round_start_regions
                .entry(surface)
                .or_insert_with(|| self.focus.region_gen(surface));
        }
        for (index, (key, round_region)) in
            std::mem::take(&mut self.waiting).into_iter().enumerate()
        {
            // The view is rebuilt at the end of this round when it is marked,
            // so a key that waits for that waits once more.
            queue.may_wait = index > 0 || self.dirty_view;
            self.event(app, key, round_region, &mut queue, &mut out, &mut record);
        }
        queue.may_wait = true;
        for event in input.events {
            let round_region = round_start_regions
                .get(&event.surface())
                .copied()
                .unwrap_or(RegionGen::INITIAL);
            self.event(app, event, round_region, &mut queue, &mut out, &mut record);
        }
        let mut messages = queue.first;
        messages.append(&mut queue.platform);
        for report in input.reports {
            record.push(format!("report {report:?}"));
            messages.push(Message::Report(report));
        }
        self.due_timers(input.time, &mut messages, &mut out, &mut record);

        let handled = !messages.is_empty();
        for message in messages {
            app.update(message, &mut out);
        }

        for effect in &out.effects {
            record.push(match effect {
                Effect::Submit(request) => format!("effect submit {request:?}"),
                Effect::Cancel(submission) => format!("effect cancel {submission:?}"),
            });
        }
        for request in std::mem::take(&mut out.timers) {
            let line = format!(
                "{} deadline {} label {}",
                request.requester,
                request.deadline.as_nanos(),
                request.label.get()
            );
            match self.timers.register(request) {
                Ok(()) => record.push(format!("timer set {line}")),
                Err(_) => {
                    self.counts.timers_refused = self.counts.timers_refused.saturating_add(1);
                    record.push(format!("timer refused full {line}"));
                }
            }
        }
        Round {
            runtime: self,
            effects: out.effects,
            record,
            handled,
            time: input.time,
            unfinished_jobs: input.unfinished_jobs,
        }
    }

    /// The layout pass: lays out each surface of `sizes` against its
    /// layout of the round before, keeps the layouts, records each, tells
    /// each scroll container its offset and each scroll list its place, and
    /// lets the kept layouts follow the requests that the controls wrote back.
    fn lay_out(
        &mut self,
        fonts: &mut FontSet,
        fonts_id: u64,
        tokens: &Tokens,
        sizes: &BTreeMap<SurfaceId, PixelSize>,
        record: &mut Record,
    ) {
        let mut before = std::mem::take(&mut self.layouts);
        self.layouts_dropped = false;
        for (&surface, &size) in sizes {
            if self.is_retired_auxiliary(surface) {
                continue;
            }
            let kept = before.remove(&surface);
            self.lay_out_surface(surface, size, tokens, (&mut *fonts, fonts_id), kept, record);
        }
        let mut metrics: BTreeMap<WidgetId, (Fx, Fx, Fx)> = BTreeMap::new();
        let mut places: BTreeMap<WidgetId, ListPlace> = BTreeMap::new();
        for (&surface, kept) in &self.layouts {
            if let Some(surface_tree) = self.surface_trees.get_mut(&surface) {
                for (widget, offset, viewport, range) in kept.scroll_metrics() {
                    if let Some(node) = surface_tree.node_mut(widget) {
                        node.control
                            .scrolled_metrics(offset, viewport, range, &mut node.state);
                    }
                }
                for (widget, place) in kept.list_places() {
                    if let Some(node) = surface_tree.node_mut(widget) {
                        node.control.listed(place, &mut node.state);
                    }
                }
                continue;
            }
            for (widget, place) in kept.list_places() {
                places.entry(widget).or_insert(place);
            }
            for (widget, offset, viewport, range) in kept.scroll_metrics() {
                metrics
                    .entry(widget)
                    .and_modify(|(min_off, min_vp, min_range)| {
                        *min_off = (*min_off).min(offset);
                        *min_vp = (*min_vp).min(viewport);
                        *min_range = (*min_range).min(range);
                    })
                    .or_insert((offset, viewport, range));
            }
        }
        for (widget, (offset, viewport, range)) in metrics {
            if let Some(node) = self.tree.node_mut(widget) {
                node.control
                    .scrolled_metrics(offset, viewport, range, &mut node.state);
            }
        }
        for (widget, place) in places {
            if let Some(node) = self.tree.node_mut(widget) {
                node.control.listed(place, &mut node.state);
            }
        }
        self.reveal();
        // A surface on which a list is not at the place written back, which
        // another surface decided, is laid out again.
        for (&surface, &size) in sizes {
            let tree = self.surface_trees.get(&surface).unwrap_or(&self.tree);
            let kept = self.layouts.get(&surface);
            if kept.is_some_and(|kept| !kept.lists_follow(tree)) {
                let kept = self.layouts.remove(&surface);
                self.lay_out_surface(surface, size, tokens, (&mut *fonts, fonts_id), kept, record);
            }
        }
        // A surface whose range was larger laid a container out with a
        // larger offset than the one written back; its kept layout follows
        // the request now, without laying anything out, so that it is the
        // layout of the tree as the round leaves it.
        for (&surface, kept) in &mut self.layouts {
            let tree = self.surface_trees.get(&surface).unwrap_or(&self.tree);
            kept.follow_requests(tree);
        }
    }

    /// Lays out `surface` at `size` against `kept`, its layout before, with the
    /// font set and its number `fonts`, and keeps and records the layout.
    fn lay_out_surface(
        &mut self,
        surface: SurfaceId,
        size: PixelSize,
        tokens: &Tokens,
        (fonts, fonts_id): (&mut FontSet, u64),
        kept: Option<Kept>,
        record: &mut Record,
    ) {
        let tree = self.surface_trees.get(&surface).unwrap_or(&self.tree);
        let laid = surface_size(size)
            .ok_or(LayoutError::InputOutOfRange)
            .and_then(|size| {
                let constraint = Constraint::tight(size);
                #[cfg(feature = "call-probes")]
                let res = crate::layout::relayout_with_skip(
                    tree,
                    constraint,
                    tokens,
                    fonts,
                    fonts_id,
                    kept.as_ref(),
                    self.skip_leaf_reuse,
                );
                #[cfg(not(feature = "call-probes"))]
                let res = crate::layout::relayout(
                    tree,
                    constraint,
                    tokens,
                    fonts,
                    fonts_id,
                    kept.as_ref(),
                );
                res
            });
        match laid {
            Ok((kept, work)) => {
                #[cfg(feature = "call-probes")]
                {
                    self.layout_visits = self.layout_visits.saturating_add(kept.visits());
                    self.leaf_parts = self.leaf_parts.saturating_add(kept.leaf_parts());
                }
                record.push(format!(
                    "layout surface {} boxes {} laid {} texts {}",
                    surface.get(),
                    kept.tree().boxes().len(),
                    work.laid,
                    work.texts
                ));
                self.layouts.insert(surface, kept);
            }
            Err(error) => record.push(format!(
                "layout surface {} failed {}",
                surface.get(),
                describe_layout_error(error)
            )),
        }
    }

    /// Asks the scroll containers around each measured leaf whose user moved to
    /// another place in it for the offsets at which that place is in view. On
    /// several surfaces that show the main tree the first one that has the leaf
    /// decides. A control that has no layout for now, such as while its surface
    /// is lost, keeps the number of its last move, so that its window does not
    /// scroll back when it is there again.
    fn reveal(&mut self) {
        let mut seen = BTreeSet::new();
        for (&surface, kept) in &self.layouts {
            let (own, tree) = match self.surface_trees.get_mut(&surface) {
                Some(tree) => (Some(surface), tree),
                None => (None, &mut self.tree),
            };
            for (widget, turn) in kept.reveals() {
                let control = (own, widget);
                if !seen.insert(control) || self.revealed.insert(control, turn) == Some(turn) {
                    continue;
                }
                for (container, offset) in kept.revealing(widget) {
                    if let Some(node) = tree.node_mut(container) {
                        node.control.reveal(offset, &mut node.state);
                    }
                }
            }
        }
        let (main, others) = (&self.tree, &self.surface_trees);
        self.revealed.retain(|(own, widget), _| {
            let tree = own.map_or(Some(main), |surface| others.get(&surface));
            tree.is_some_and(|tree| tree.control(*widget).is_some())
        });
    }

    /// Returns the first widget laid out on `surface` whose
    /// [`Control::authorized_surface`] disagrees with `surface`, if any.
    fn first_unauthorized_widget(&self, surface: SurfaceId, laid: &LayoutTree) -> Option<WidgetId> {
        let tree = self.tree_for(surface);
        laid.boxes().iter().find_map(|laid_box| {
            let control = tree.control(laid_box.widget)?;
            control
                .authorized_surface()
                .is_some_and(|expected| expected != surface)
                .then_some(laid_box.widget)
        })
    }

    /// The drawing pass: for each surface that has a layout, in the order of
    /// the surfaces, builds the display list of the whole surface unless
    /// nothing can have changed, compares it with that of the latest
    /// drawing, and keeps it for the next comparison. A surface without an
    /// update region, a pending region and a place in `present` is left
    /// out.
    fn draw(
        &mut self,
        tokens: &Tokens,
        fonts_id: u64,
        sizes: &BTreeMap<SurfaceId, PixelSize>,
        pending: &BTreeMap<SurfaceId, Damage>,
        present: &BTreeSet<SurfaceId>,
    ) -> Vec<(SurfaceId, Drawn)> {
        let changed = std::mem::take(&mut self.changed);
        let mut before = std::mem::take(&mut self.drawn);
        let mut drawn = Vec::new();
        for (&surface, kept) in &self.layouts {
            if self.is_retired_auxiliary(surface) {
                continue;
            }
            let laid = kept.tree();
            let last = before.remove(&surface);
            // The layout pass lays out only the surfaces of `sizes`.
            let Some(&size) = sizes.get(&surface) else {
                continue;
            };
            let Some(buffer) = surface_buffer(size) else {
                drawn.push((surface, Err(LayoutError::InputOutOfRange.into())));
                continue;
            };
            // A list of another size, of other colors or of other glyphs is
            // not compared.
            let last = last.filter(|last| {
                last.size == size && last.tokens == *tokens && last.fonts_id == fonts_id
            });
            let waiting = pending.get(&surface).filter(|region| !region.is_empty());
            let must = present.contains(&surface);
            let last = match last {
                Some(last)
                    if !changed && !must && waiting.is_none() && last.picture.is_of(laid) =>
                {
                    self.drawn.insert(surface, last);
                    continue;
                }
                last => last,
            };
            if let Some(bad_widget) = self.first_unauthorized_widget(surface, laid) {
                drawn.push((surface, Err(PaintError::UnauthorizedSurface(bad_widget))));
                continue;
            }
            let mut whole = Damage::new(buffer);
            whole.add(0, 0, size.width(), size.height());
            let list = match paint_tree(self.tree_for(surface), laid, &whole, tokens) {
                Ok(list) => list,
                Err(error) => {
                    drawn.push((surface, Err(error)));
                    continue;
                }
            };
            let last = last.as_ref().filter(|last| !last.foreign);
            let mut region = match last.and_then(|last| last.picture.list(&list)) {
                Some(before) => {
                    let none = Damage::new(buffer);
                    update_region(before, &list, waiting.unwrap_or(&none), buffer)
                }
                None => whole,
            };
            if region.is_empty() && must {
                region.add(0, 0, 1, 1);
            }
            if !region.is_empty() {
                drawn.push((surface, Ok((list.clone(), region))));
            }
            // Also without a frame: the next drawing is compared with this
            // layout tree and list.
            let laid = laid.clone();
            let last = LastFrame {
                picture: Picture::Whole { laid, list },
                size,
                tokens: *tokens,
                fonts_id,
                foreign: false,
            };
            self.drawn.insert(surface, last);
        }
        drawn
    }

    /// The accessibility pass: builds the tree of each surface that has a
    /// layout, in the order of the surfaces, and gives the update from the
    /// tree last given for it, keeping the new tree for the next update.
    fn access(&mut self) -> Vec<(SurfaceId, TreeUpdate)> {
        if self.layouts.is_empty() {
            return Vec::new();
        }
        let controls = access::controls(&self.tree);
        let mut updates = Vec::new();
        for (&surface, kept) in &self.layouts {
            if self.is_retired_auxiliary(surface) {
                continue;
            }
            if self
                .first_unauthorized_widget(surface, kept.tree())
                .is_some()
            {
                continue;
            }
            let focused_override = self.nav.get(&surface).map(|nav| nav.manager.focused());
            let built = if let Some(surface_tree) = self.surface_trees.get(&surface) {
                let surface_controls = access::controls(surface_tree);
                access::surface_with_focus(
                    surface_tree,
                    &surface_controls,
                    kept.tree(),
                    focused_override,
                )
            } else {
                access::surface_with_focus(&self.tree, &controls, kept.tree(), focused_override)
            };
            let Some(built) = built else {
                continue;
            };
            let (update, pushed) = access::update(self.pushed.get(&surface), built);
            self.pushed.insert(surface, pushed);
            if let Some(update) = update {
                updates.push((surface, update));
            }
        }
        updates
    }

    /// Takes one platform event, tagged with `round_region` captured at the
    /// start of the round.
    fn event(
        &mut self,
        app: &A,
        event: Event,
        round_region: RegionGen,
        queue: &mut Queue<A>,
        out: &mut Out<A>,
        record: &mut Record,
    ) {
        let key = event;
        match event {
            Event::Key {
                surface,
                stamp,
                event,
            } => {
                let line = describe(surface, stamp, &event);
                if !self.waiting.is_empty() {
                    // An earlier key of this round waits, and this one with it.
                    self.wait(key, round_region, &line, record);
                    return;
                }
                let before = (queue.first.len(), out.effects.len(), out.timers.len());
                let mut region_moved = false;
                let mut pending_page_switch = None;
                let mut pending_modal_dismiss = false;
                let mut nav_transition = None;
                let mut nav_refused = None;
                let outcome = match self.focus.check(surface, stamp, round_region) {
                    Ok(()) => {
                        let key_allowed = match event.action {
                            KeyAction::Press => {
                                self.focus.record_key_press(surface, event.usage);
                                true
                            }
                            KeyAction::Repeat => self.focus.is_key_held(surface, event.usage),
                            KeyAction::LongPress => {
                                !self.focus.is_key_suppressed(surface, event.usage)
                            }
                            KeyAction::Release => {
                                if self.focus.consume_suppressed_release(surface, event.usage) {
                                    false
                                } else {
                                    let _ = self.focus.record_key_release(surface, event.usage);
                                    true
                                }
                            }
                            _ => true,
                        };
                        if !key_allowed {
                            self.counts.dropped_region_generation =
                                self.counts.dropped_region_generation.saturating_add(1);
                            format!("dropped {}", Dropped::RegionGeneration)
                        } else {
                            let Some(dispatched) = self.dispatch(app, surface, &event, queue, out)
                            else {
                                // The key is dispatched anew in the next
                                // round, so its output so far is discarded.
                                queue.first.truncate(before.0);
                                out.effects.truncate(before.1);
                                out.timers.truncate(before.2);
                                self.wait(key, round_region, &line, record);
                                return;
                            };
                            self.layouts_stale |= queue.first.len() > before.0;
                            region_moved = dispatched.region_moved;
                            pending_page_switch = dispatched.pending_page_switch;
                            pending_modal_dismiss = dispatched.pending_modal_dismiss;
                            nav_transition = dispatched.nav_transition;
                            nav_refused = dispatched.nav_refused;
                            dispatched.outcome
                        }
                    }
                    Err(reason) => {
                        let count = match reason {
                            Dropped::Epoch => &mut self.counts.dropped_epoch,
                            Dropped::Generation => &mut self.counts.dropped_generation,
                            Dropped::RegionGeneration => &mut self.counts.dropped_region_generation,
                            Dropped::NoFocus => &mut self.counts.dropped_no_focus,
                        };
                        *count = count.saturating_add(1);
                        format!("dropped {reason}")
                    }
                };
                record.push(format!("{line} {outcome}"));
                if let Some(err) = nav_refused {
                    record.push(format!(
                        "framework-nav refused surface {} {}",
                        surface.get(),
                        err
                    ));
                }
                if let Some(transition) = nav_transition {
                    self.deliver_focus_transition(
                        surface,
                        &transition,
                        &mut queue.platform,
                        out,
                        record,
                    );
                }
                if let Some((new_page, new_scope)) = pending_page_switch {
                    let current_gen = self.focus.region_gen(surface);
                    if let Some(nav) = self.nav.get_mut(&surface) {
                        nav.manager.sync_region_gen(current_gen);
                        match nav.manager.switch_page(&nav.tree, new_page, new_scope) {
                            Ok(transition) => {
                                record.push(format!(
                                    "page-switch surface {} page {} scope {}",
                                    surface.get(),
                                    new_page.get(),
                                    new_scope.get()
                                ));
                                if transition.region_changed {
                                    nav.manager.sync_region_gen(current_gen);
                                    region_moved = true;
                                }
                                self.deliver_focus_transition(
                                    surface,
                                    &transition,
                                    &mut queue.platform,
                                    out,
                                    record,
                                );
                            }
                            Err(err) => {
                                record.push(format!(
                                    "page-switch rejected surface {} {}",
                                    surface.get(),
                                    err
                                ));
                            }
                        }
                    }
                }
                if pending_modal_dismiss {
                    let current_gen = self.focus.region_gen(surface);
                    let dismissed = if let Some(nav) = self.nav.get_mut(&surface) {
                        if let Some(trap) = nav.modal_traps.last().copied() {
                            nav.manager.sync_region_gen(current_gen);
                            match nav.manager.exit_modal_dialog(&nav.tree, trap) {
                                Ok(transition) => {
                                    nav.permitted_root = nav.manager.permitted_root();
                                    nav.modal_traps.pop();
                                    if transition.region_changed {
                                        nav.manager.sync_region_gen(current_gen);
                                        region_moved = true;
                                    }
                                    Some(Ok(transition))
                                }
                                Err(err) => Some(Err(err)),
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    match dismissed {
                        Some(Ok(transition)) => {
                            record.push(format!("modal-dismiss surface {}", surface.get()));
                            self.deliver_focus_transition(
                                surface,
                                &transition,
                                &mut queue.platform,
                                out,
                                record,
                            );
                        }
                        Some(Err(err)) => {
                            record.push(format!(
                                "modal-dismiss rejected surface {} {}",
                                surface.get(),
                                err
                            ));
                        }
                        None => {}
                    }
                }
                if region_moved {
                    self.record_region_advance(surface, record);
                }
            }
            Event::FocusIn { surface, stamp } => {
                let released = self.focus.enter(surface, stamp);
                if let Some(nav) = self.nav.get_mut(&surface) {
                    nav.manager.set_stamp(stamp);
                    nav.manager.sync_region_gen(self.focus.region_gen(surface));
                }
                for (prev, usage) in released {
                    record.push(format!(
                        "synthetic-release surface {} usage {:x}:{:x}",
                        prev.get(),
                        usage.page,
                        usage.id
                    ));
                }
                let (reached, region_moved) =
                    self.focus_to_region(surface, true, &mut queue.platform, out);
                record.push(format!(
                    "focus-in {}{}",
                    describe_stamp(surface, stamp),
                    no_region(reached)
                ));
                if region_moved {
                    self.record_region_advance(surface, record);
                }
            }
            Event::FocusOut { surface, stamp } => {
                let (applied, released) = self.focus.leave(surface, stamp);
                if applied {
                    for usage in released {
                        record.push(format!(
                            "synthetic-release surface {} usage {:x}:{:x}",
                            surface.get(),
                            usage.page,
                            usage.id
                        ));
                    }
                    let (reached, region_moved) =
                        self.focus_to_region(surface, false, &mut queue.platform, out);
                    record.push(format!(
                        "focus-out {}{}",
                        describe_stamp(surface, stamp),
                        no_region(reached)
                    ));
                    if region_moved {
                        self.record_region_advance(surface, record);
                    }
                } else {
                    record.push(format!(
                        "focus-out ignored {}",
                        describe_stamp(surface, stamp)
                    ));
                }
            }
            Event::RegionFocusChanged { surface } => {
                self.record_region_advance(surface, record);
            }
            Event::SurfaceLost { surface, new_epoch } => {
                let released = self.focus.surface_lost(surface, new_epoch);
                if let Some(nav) = self.nav.get_mut(&surface) {
                    nav.manager
                        .set_stamp(Stamp::new(new_epoch, FocusGen::new(0)));
                }
                for usage in released {
                    record.push(format!(
                        "synthetic-release surface {} usage {:x}:{:x}",
                        surface.get(),
                        usage.page,
                        usage.id
                    ));
                }
                self.forget_surface(surface);
                record.push(format!(
                    "surface-lost surface {} epoch {}",
                    surface.get(),
                    new_epoch.get()
                ));
            }
            Event::SurfaceClosed { surface } => {
                let outcome = self.close_surface_core(surface);
                self.finish_surface_closed(surface, outcome, queue, out, record);
            }
        }
    }

    fn finish_surface_closed(
        &mut self,
        surface: SurfaceId,
        outcome: crate::focus::SurfaceClosedOutcome,
        queue: &mut Queue<A>,
        out: &mut Out<A>,
        record: &mut Record,
    ) {
        for usage in outcome.released_keys {
            record.push(format!(
                "synthetic-release surface {} usage {:x}:{:x}",
                surface.get(),
                usage.page,
                usage.id
            ));
        }
        if outcome.had_focus {
            let _ = self.focus_to_region(surface, false, &mut queue.platform, out);
        }
        record.push(format!("surface-closed surface {}", surface.get()));
        if let Some(restored) = outcome.restored_surface {
            for usage in outcome.restored_released_keys {
                record.push(format!(
                    "synthetic-release surface {} usage {:x}:{:x}",
                    restored.get(),
                    usage.page,
                    usage.id
                ));
            }
            match outcome.restored_region_gen {
                Some(next) => {
                    record.push(format!(
                        "region-focus surface {} region-gen {}",
                        restored.get(),
                        next.get()
                    ));
                }
                None => {
                    record.push(format!("region-focus saturated surface {}", restored.get()));
                }
            }
            let (_, region_moved) = self.focus_to_region(restored, true, &mut queue.platform, out);
            record.push(format!(
                "focus-returned surface {} region-gen {}",
                restored.get(),
                self.focus.region_gen(restored).get()
            ));
            if region_moved {
                self.record_region_advance(restored, record);
            }
        }
    }

    fn record_region_advance(&mut self, surface: SurfaceId, record: &mut Record) {
        match self.focus.advance_region(surface) {
            Some((next, released)) => {
                if let Some(nav) = self.nav.get_mut(&surface) {
                    nav.manager.sync_region_gen(next);
                }
                for usage in released {
                    record.push(format!(
                        "synthetic-release surface {} usage {:x}:{:x}",
                        surface.get(),
                        usage.page,
                        usage.id
                    ));
                }
                record.push(format!(
                    "region-focus surface {} region-gen {}",
                    surface.get(),
                    next.get()
                ));
            }
            None => record.push(format!("region-focus saturated surface {}", surface.get())),
        }
    }

    /// Delivers synthetic `Control::focus(false)` / `Control::focus(true)`
    /// notifications for a [`FocusTransition`], records `focus-lost` /
    /// `focus-gained`, and marks the runtime changed so the next drawing pass
    /// redraws focus presentation.
    fn deliver_focus_transition(
        &mut self,
        surface: SurfaceId,
        transition: &FocusTransition,
        messages: &mut Vec<Message<A>>,
        out: &mut Out<A>,
        record: &mut Record,
    ) {
        if transition.previous_widget == transition.current_widget && !transition.region_changed {
            return;
        }
        self.changed = true;
        if let Some(prev) = transition.previous_widget {
            let _ = self.with_control(prev, Some(surface), false, messages, out, |control, cx| {
                control.focus(false, cx);
            });
            record.push(format!(
                "focus-lost surface {} widget {}",
                surface.get(),
                prev
            ));
        }
        if let Some(curr) = transition.current_widget {
            let _ = self.with_control(curr, Some(surface), false, messages, out, |control, cx| {
                control.focus(true, cx);
            });
            record.push(format!(
                "focus-gained surface {} widget {}",
                surface.get(),
                curr
            ));
        }
    }

    /// Lets `key`, whose record form is `line`, wait for the next round. Its
    /// record line says no outcome; the round that decides the key records
    /// that.
    fn wait(&mut self, key: Event, round_region: RegionGen, line: &str, record: &mut Record) {
        record.push(format!("deferred {line}"));
        self.waiting.push((key, round_region));
    }

    /// Resolves a key event to a command along the focus chain and
    /// dispatches it, returning its outcome, whether any handler or default
    /// navigation moved intra-surface region focus, any navigation transition
    /// or refusal, and any pending page switch requested by a control; `None`
    /// when a control put the key off and `queue` lets it wait.
    fn dispatch(
        &mut self,
        app: &A,
        surface: SurfaceId,
        event: &KeyEvent,
        queue: &mut Queue<A>,
        out: &mut Out<A>,
    ) -> Option<DispatchOutcome> {
        let may_wait = queue.may_wait;
        let messages = &mut queue.first;
        if self.is_retired_auxiliary(surface) {
            return Some(DispatchOutcome::unhandled());
        }
        let has_nav = self.nav.contains_key(&surface);
        let chain = self.chain_for(surface);
        let modal_active = self
            .nav
            .get(&surface)
            .is_some_and(|nav| nav.permitted_root.is_some());
        let control_isolated = chain.iter().any(|&id| {
            self.tree_for(surface)
                .control(id)
                .is_some_and(Control::isolates_background_commands)
        });
        let command = if modal_active {
            let fallback: [&[crate::command::Binding]; 2] =
                [self.keymap_profile.focus_nav_bindings(), OVERLAY_BINDINGS];
            let tables = chain
                .iter()
                .filter_map(|&id| self.tree_for(surface).control(id))
                .map(|control| control.bindings())
                .chain(fallback);
            resolve(event, tables)
        } else if control_isolated {
            let focused_accepts_text = chain.first().is_some_and(|&id| {
                self.tree_for(surface)
                    .control(id)
                    .is_some_and(Control::accepts_text_input)
            });
            let text_bindings: &[crate::command::Binding] = if focused_accepts_text {
                self.keymap_profile.text_edit_bindings()
            } else {
                &[]
            };
            let fallback: [&[crate::command::Binding]; 2] = [text_bindings, OVERLAY_BINDINGS];
            let tables = chain
                .iter()
                .filter_map(|&id| self.tree_for(surface).control(id))
                .map(|control| control.bindings())
                .chain(fallback);
            resolve(event, tables)
        } else {
            let default_tables: [&[crate::command::Binding]; 2] =
                [app.bindings(), self.keymap_profile.bindings()];
            let tables = chain
                .iter()
                .filter_map(|&id| self.tree_for(surface).control(id))
                .map(|control| control.bindings())
                .chain(default_tables);
            resolve(event, tables)
        };
        let Some(command) = command else {
            return Some(DispatchOutcome::unhandled());
        };
        // A command may need to know where things are, and the layout pass of
        // this round makes the layouts again.
        if may_wait && self.layouts_dropped {
            return None;
        }
        let mut region_moved = false;
        let mut pending_page_switch = None;
        let mut pending_modal_dismiss = false;
        for (index, &id) in chain.iter().enumerate() {
            let phase = if index == 0 {
                Phase::Target
            } else {
                Phase::Bubble
            };
            let handled =
                self.with_control(id, Some(surface), has_nav, messages, out, |control, cx| {
                    control.handle(phase, &command, cx)
                });
            if let Some(ControlOutcome {
                value: handling,
                region_moved: moved,
                page_switch,
                modal_dismiss,
                deferred,
            }) = handled
            {
                if deferred && may_wait {
                    return None;
                }
                region_moved |= moved;
                if page_switch.is_some() {
                    pending_page_switch = page_switch;
                }
                pending_modal_dismiss |= modal_dismiss;
                // A control that would put a key off that may not wait again
                // did not handle it.
                if handling == Handling::Handled && !deferred {
                    return Some(DispatchOutcome {
                        outcome: format!("handled {command} by control {id}"),
                        region_moved,
                        pending_page_switch,
                        pending_modal_dismiss,
                        nav_transition: None,
                        nav_refused: None,
                    });
                }
            }
        }
        // Framework default navigation for FOCUS_* commands when `surface` has
        // an attached FocusManager/FocusTree. Declines (`Unhandled`) and
        // bubbles to `app.command` when no valid candidate exists or when
        // navigation is refused (recording the refusal).
        let mut nav_refused = None;
        if has_nav {
            match self.try_default_nav(surface, command.id) {
                Ok(Some(transition)) => {
                    region_moved |= transition.region_changed;
                    return Some(DispatchOutcome {
                        outcome: format!("handled {command} by framework-nav"),
                        region_moved,
                        pending_page_switch,
                        pending_modal_dismiss,
                        nav_transition: Some(transition),
                        nav_refused: None,
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    nav_refused = Some(err);
                }
            }
        }
        let app_command = if pending_modal_dismiss {
            Command {
                id: DISMISS_OVERLAY,
                text: None,
            }
        } else {
            command
        };
        Some(match app.command(&app_command) {
            Some(message) => {
                messages.push(Message::Own(message));
                DispatchOutcome {
                    outcome: format!("handled {app_command} by app"),
                    region_moved,
                    pending_page_switch,
                    pending_modal_dismiss,
                    nav_transition: None,
                    nav_refused,
                }
            }
            None if pending_modal_dismiss => DispatchOutcome {
                outcome: format!("handled {app_command} by modal-dismiss"),
                region_moved,
                pending_page_switch,
                pending_modal_dismiss,
                nav_transition: None,
                nav_refused,
            },
            None => DispatchOutcome {
                outcome: format!("unhandled {app_command}"),
                region_moved,
                pending_page_switch,
                pending_modal_dismiss,
                nav_transition: None,
                nav_refused,
            },
        })
    }

    /// Runs default framework Tab/spatial navigation for `FOCUS_*` commands on
    /// `surface`. Returns `Ok(Some(transition))` when handled, `Ok(None)` when
    /// `command_id` is not a navigation command or no target exists (normal
    /// bubble), or `Err(err)` when navigation was refused (bubbles with a
    /// record entry).
    fn try_default_nav(
        &mut self,
        surface: SurfaceId,
        command_id: crate::command::CommandId,
    ) -> Result<Option<FocusTransition>, FocusError> {
        let current_gen = self.focus.region_gen(surface);
        let Some(nav) = self.nav.get_mut(&surface) else {
            return Ok(None);
        };
        nav.manager.sync_region_gen(current_gen);
        let transition = match command_id {
            FOCUS_NEXT => nav.manager.focus_tab(&nav.tree, true)?,
            FOCUS_PREV => nav.manager.focus_tab(&nav.tree, false)?,
            FOCUS_UP | FOCUS_DOWN | FOCUS_LEFT | FOCUS_RIGHT => {
                let dir = match command_id {
                    FOCUS_UP => NavDirection::Up,
                    FOCUS_DOWN => NavDirection::Down,
                    FOCUS_LEFT => NavDirection::Left,
                    _ => NavDirection::Right,
                };
                let Some(kept) = self.layouts.get(&surface) else {
                    return Ok(None);
                };
                let layout = kept.tree().result()?;
                nav.manager.focus_spatial(&layout, &nav.tree, dir)?
            }
            _ => return Ok(None),
        };
        let Some(transition) = transition else {
            return Ok(None);
        };
        // Reset manager's region_gen back to `current_gen` when region changed
        // because `record_region_advance` advances `self.focus` and re-syncs
        // `nav.manager` right after `dispatch` returns (single truth source).
        if transition.region_changed {
            nav.manager.sync_region_gen(current_gen);
        }
        Ok(Some(transition))
    }

    /// Returns the focus chain for `surface`: permission- and page/scope-
    /// filtered when navigation state is attached to `surface`, or the
    /// single-region control tree chain otherwise.
    fn chain_for(&self, surface: SurfaceId) -> Vec<WidgetId> {
        if let Some(nav) = self.nav.get(&surface) {
            filter_focus_chain(
                &nav.tree,
                nav.manager.active_page(),
                nav.manager.active_scope(),
                nav.permitted_root,
                nav.manager.focused(),
            )
        } else {
            self.chain_in(self.tree_for(surface))
        }
    }

    /// The focus chain: the focused control and its ancestors up to the
    /// region's root. The view check keeps the focused control at or below
    /// the region's root, so the chain never holds a control outside the
    /// region; it is empty without a focused control.
    fn chain_in(&self, tree: &Tree<A>) -> Vec<WidgetId> {
        let Some(region) = tree.region() else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        let mut next = tree.focused();
        while let Some(id) = next {
            if chain.len() >= MAX_DEPTH {
                break;
            }
            chain.push(id);
            if id == region {
                return chain;
            }
            next = tree.parent(id);
        }
        Vec::new()
    }

    /// Hands a focus change to the region's root and, when a distinct control
    /// is marked focused inside the region, to that focused control as well.
    /// Returns whether a region root received it and whether either receiver
    /// advanced intra-surface region focus: before the first view has been
    /// applied, there is none.
    fn focus_to_region(
        &mut self,
        surface: SurfaceId,
        holds: bool,
        messages: &mut Vec<Message<A>>,
        out: &mut Out<A>,
    ) -> (bool, bool) {
        let (region, focused) = {
            let tree = self.tree_for(surface);
            (tree.region(), tree.focused())
        };
        let Some(region) = region else {
            return (false, false);
        };
        let Some(region_outcome) = self.with_control(
            region,
            Some(surface),
            false,
            messages,
            out,
            |control, cx| {
                control.focus(holds, cx);
            },
        ) else {
            return (false, false);
        };
        let mut region_moved = region_outcome.region_moved;
        let wants_focused = focused.is_some_and(|id| {
            id != region
                && self
                    .tree_for(surface)
                    .control(id)
                    .is_some_and(Control::receives_focused_notifications)
        });
        if wants_focused
            && let Some(focused) = focused
            && let Some(focused_outcome) = self.with_control(
                focused,
                Some(surface),
                false,
                messages,
                out,
                |control, cx| {
                    control.focus(holds, cx);
                },
            )
        {
            region_moved |= focused_outcome.region_moved;
        }
        (true, region_moved)
    }

    /// Notifies the previously and newly focused controls when a view rebuild
    /// moves `.focused()` on a surface that currently holds focus, registering
    /// any timers requested by those focus hooks (for example caret blink).
    fn sync_view_focus_change(
        &mut self,
        surface: SurfaceId,
        previous: Option<WidgetId>,
        current: Option<WidgetId>,
        time: MonoTime,
        record: &mut Record,
    ) {
        let mut messages = Vec::new();
        let mut out = Out::new(time);
        if let Some(prev) = previous
            && self
                .tree_for(surface)
                .control(prev)
                .is_some_and(Control::receives_focused_notifications)
        {
            let _ = self.with_control(
                prev,
                Some(surface),
                false,
                &mut messages,
                &mut out,
                |control, cx| {
                    control.focus(false, cx);
                },
            );
        }
        if let Some(curr) = current
            && self
                .tree_for(surface)
                .control(curr)
                .is_some_and(Control::receives_focused_notifications)
        {
            let _ = self.with_control(
                curr,
                Some(surface),
                false,
                &mut messages,
                &mut out,
                |control, cx| {
                    control.focus(true, cx);
                },
            );
        }
        for request in std::mem::take(&mut out.timers) {
            let line = format!(
                "{} deadline {} label {}",
                request.requester,
                request.deadline.as_nanos(),
                request.label.get()
            );
            match self.timers.register(request) {
                Ok(()) => record.push(format!("timer set {line}")),
                Err(_) => {
                    self.counts.timers_refused = self.counts.timers_refused.saturating_add(1);
                    record.push(format!("timer refused full {line}"));
                }
            }
        }
    }

    /// Takes the due timers: the application's become messages, a
    /// control's go to the control, and those of a control that no longer
    /// exists are dropped and counted.
    fn due_timers(
        &mut self,
        now: MonoTime,
        messages: &mut Vec<Message<A>>,
        out: &mut Out<A>,
        record: &mut Record,
    ) {
        for timer in self.timers.take_due(now) {
            let line = format!(
                "{} deadline {} label {}",
                timer.requester,
                timer.deadline.as_nanos(),
                timer.label.get()
            );
            match timer.requester {
                Requester::App => {
                    record.push(format!("timer due {line}"));
                    messages.push(Message::Timer(timer.label));
                }
                Requester::Control(id) => {
                    let active = self.focus.active_surface();
                    let delivered =
                        self.with_control(id, active, false, messages, out, |control, cx| {
                            #[cfg(feature = "call-probes")]
                            kosmo_testkit::probe!("kosmo-ui::timer_fire");
                            control.timer(timer.label, cx);
                        });
                    if let Some(outcome) = delivered {
                        record.push(format!("timer due {line}"));
                        if let Some(surface) = active.filter(|_| outcome.region_moved) {
                            self.record_region_advance(surface, record);
                        }
                    } else {
                        self.counts.dropped_missing = self.counts.dropped_missing.saturating_add(1);
                        record.push(format!("timer dropped missing {line}"));
                    }
                }
            }
        }
    }

    /// Runs `f` with the control `id` and its context, returning the result,
    /// whether the handler advanced region focus, and any page switch it
    /// requested, or `None` when the control does not exist.
    fn with_control<R>(
        &mut self,
        id: WidgetId,
        active_surface: Option<SurfaceId>,
        can_switch_page: bool,
        messages: &mut Vec<Message<A>>,
        out: &mut Out<A>,
        f: impl FnOnce(&A::Control, &mut Context<'_, A, crate::app::StateOf<A>>) -> R,
    ) -> Option<ControlOutcome<R>> {
        let can_advance_region =
            active_surface.is_some_and(|surface| self.focus.region_gen(surface).next().is_some());
        let is_outdated = self.layouts_stale || self.dirty_view;
        let laid = active_surface
            .filter(|_| !is_outdated)
            .and_then(|surface| self.layouts.get(&surface))
            .and_then(|kept| kept.laid(id));
        let node = match active_surface {
            Some(surface) if self.surface_trees.contains_key(&surface) => self
                .surface_trees
                .get_mut(&surface)
                .and_then(|tree| tree.node_mut(id))?,
            _ => self.tree.node_mut(id)?,
        };
        let mut cx = Context {
            id,
            state: &mut node.state,
            messages,
            out,
            state_taken: false,
            frame_requested: false,
            can_advance_region,
            can_switch_page,
            region_focus_moved: false,
            pending_page_switch: None,
            pending_modal_dismiss: false,
            laid,
            is_outdated,
            deferred: false,
        };
        let value = f(&node.control, &mut cx);
        // Only a handler that took its presentation state mutably counts
        // as a change of it; one that only read it, or declined without
        // taking it, does not. When the handler also requested a paced frame
        // via `Context::request_frame`, defer the redraw to `FrameClock` when
        // driven by `Shell::step_frame_round` so one trigger yields one frame.
        if cx.frame_requested {
            match active_surface {
                Some(surface) => {
                    self.frame_request_surfaces.insert(surface);
                }
                None => {
                    self.frame_request_any = true;
                }
            }
            self.paced_changed |= cx.state_taken;
        } else {
            self.changed |= cx.state_taken;
        }
        Some(ControlOutcome {
            value,
            region_moved: cx.region_focus_moved,
            page_switch: cx.pending_page_switch,
            modal_dismiss: cx.pending_modal_dismiss,
            deferred: cx.deferred,
        })
    }
}

/// The record form of a key event with its surface and stamp.
fn describe(surface: SurfaceId, stamp: Stamp, event: &KeyEvent) -> String {
    let meaning = match event.meaning {
        KeyMeaning::Char(c) => format!("char {c:?}"),
        KeyMeaning::Named(key) => format!("named {}", key.number()),
    };
    let action = match event.action {
        KeyAction::Press => "press",
        KeyAction::Release => "release",
        KeyAction::Repeat => "repeat",
        KeyAction::LongPress => "long-press",
        _ => "other",
    };
    let synthetic = if event.synthetic { " synthetic" } else { "" };
    format!(
        "key {} {meaning} {action}{synthetic} mods {:#06x} time {}",
        describe_stamp(surface, stamp),
        event.mods.bits(),
        event.time.as_nanos()
    )
}

/// The end of the record line of a focus change: ` no-region` when no
/// region's root received it.
fn no_region(reached: bool) -> &'static str {
    if reached { "" } else { " no-region" }
}

/// The size of a surface in `Fx`; `None` for a side that does not fit,
/// which a surface's size never has.
fn surface_size(size: PixelSize) -> Option<Size> {
    let side = |pixels: u32| i32::try_from(pixels).ok().and_then(Fx::from_pixels);
    Size::new(side(size.width())?, side(size.height())?)
}

/// What the drawing pass gave for a surface: its display list and damage
/// region, or why it gave none.
type Drawn = Result<(DisplayList, Damage), PaintError>;

/// The buffer of the frame that the shell keeps for a surface of `size`, 4
/// bytes per pixel; `None` when such a frame would exceed the buffer limits
/// of `kosmo-types`.
fn surface_buffer(size: PixelSize) -> Option<BufferDesc> {
    let stride = size.width().checked_mul(4)?;
    BufferDesc::new(
        size.width(),
        size.height(),
        stride,
        PixelFormat::Rgba8Premul,
    )
    .ok()
}

/// The record form of an error of the drawing pass.
fn describe_paint_error(error: PaintError) -> String {
    match error {
        PaintError::List(error) => match error {
            ListError::TooManyCommands => "too-many-commands",
            ListError::TooManyItems => "too-many-items",
            ListError::NegativeRadius => "negative-radius",
            ListError::NegativeWidth => "negative-width",
            ListError::UnpairedPopClip => "unpaired-pop-clip",
            ListError::UnclosedClip => "unclosed-clip",
            _ => "list",
        }
        .to_string(),
        PaintError::Layout(error) => describe_layout_error(error).to_string(),
        PaintError::MissingControl(id) => format!("missing-control {id}"),
        PaintError::Untokened(id) => format!("untokened control {id}"),
        PaintError::UnauthorizedSurface(id) => format!("unauthorized-surface control {id}"),
    }
}

/// The record form of a layout error.
fn describe_layout_error(error: LayoutError) -> &'static str {
    match error {
        LayoutError::Order => "order",
        LayoutError::TooManyBoxes => "too-many-boxes",
        LayoutError::Overflow => "overflow",
        LayoutError::InputOutOfRange => "input-out-of-range",
    }
}

/// The record form of a surface and a stamp.
fn describe_stamp(surface: SurfaceId, stamp: Stamp) -> String {
    format!(
        "surface {} epoch {} generation {}",
        surface.get(),
        stamp.epoch.get(),
        stamp.generation.get()
    )
}

#[cfg(test)]
mod tests;
