//! The scroll view: a named scroll container over one child.

use kosmo_platform::accesskit;
use kosmo_types::Fx;
use kosmo_ui::{
    App, Axis, Binding, Command, Context, Control, DEFAULT_SCROLL_LINE_STEP,
    DEFAULT_SCROLL_PAGE_STEP, DrawContext, Handling, Kind, MAX_LAYOUT_INPUT, Node, Phase,
    SCROLL_BINDINGS, SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Scroll,
};

use crate::State;

/// One relative scroll step applied to a [`ScrollView`], used both for direct
/// keyboard scroll commands and for programmatic forwarding from sibling
/// controls without accumulating offset past the laid-out content bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollStep {
    /// Scroll backward along the axis by one line step.
    LineUp,
    /// Scroll forward along the axis by one line step.
    LineDown,
    /// Scroll backward along the axis by one viewport page step.
    PageUp,
    /// Scroll forward along the axis by one viewport page step.
    PageDown,
    /// Scroll back to the offset zero, as when the content is another one.
    Start,
}

/// A scroll view: a named viewport along one axis onto its first child,
/// the content, which the view's request moves.
///
/// Its layout node is a scroll container: the content is laid out with a
/// length from zero to `MAX_LAYOUT_INPUT` along the axis and up to the
/// view's own largest size across it, the view takes the content's size
/// within its own constraint, and the offset is the request brought into
/// the range from zero to the content's length less the view's, or zero
/// when the content is not longer. A row or a column does not limit its
/// children along its own axis, so a view under a column, for `Axis::Y`,
/// or under a row, for `Axis::X`, is as long as its content and keeps the
/// offset zero: it scrolls where its parent limits its length, as at the
/// root of a surface or under a stack of the other axis: a row for
/// `Axis::Y`, a column for `Axis::X`. Further children take no room. After
/// the layout pass of a round, the view keeps the offset in its
/// presentation state, where [`State::offset`] reads it, so the state
/// holds the offset that the container shows, also for a request beyond
/// the range. A request whose absolute value exceeds `MAX_LAYOUT_INPUT`
/// makes the layout of the whole surface fail with
/// `LayoutError::InputOutOfRange`.
///
/// When the user moved to another place in a leaf of the content, the view
/// scrolls to it, and otherwise stays where it is.
///
/// The scroll view binds [`SCROLL_BINDINGS`] and handles [`SCROLL_UP`],
/// [`SCROLL_DOWN`], [`SCROLL_PAGE_UP`], and [`SCROLL_PAGE_DOWN`], updating its
/// presentation state request and clamping back to the laid-out offset in
/// [`Control::scrolled`] so requests beyond the content bounds never
/// accumulate.
///
/// Its accessibility node is the default of a scroll container, a
/// `Role::ScrollView`, named by its name; the accessibility pass gives it
/// its offset and range and makes it clip its children.
///
/// ```
/// use kosmo_controls::ScrollView;
/// use kosmo_types::Fx;
/// use kosmo_ui::Axis;
///
/// let history = ScrollView::new(Axis::Y, "History").request(Fx::from_units(30 * 64));
/// assert_eq!(history.name(), "History");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScrollView {
    axis: Axis,
    name: String,
    request: Fx,
    steps: Vec<(u64, ScrollStep)>,
    wraps: bool,
}

impl ScrollView {
    /// The scroll view along `axis` named `name`, asking for the offset
    /// zero with [`DEFAULT_SCROLL_LINE_STEP`] line stepping and viewport-derived
    /// page stepping (falling back to [`DEFAULT_SCROLL_PAGE_STEP`] only before
    /// the first layout when the viewport extent is still zero).
    pub fn new(axis: Axis, name: impl Into<String>) -> ScrollView {
        ScrollView {
            axis,
            name: name.into(),
            request: Fx::ZERO,
            steps: Vec::new(),
            wraps: false,
        }
    }

    /// The scroll view, whose content breaks its lines at the width of the
    /// view when it is a text or measures itself, as [`Scroll::wrapping`]
    /// says. A view along `Axis::X` then scrolls only when something in the
    /// content cannot be broken.
    pub fn wrapping(self) -> ScrollView {
        ScrollView {
            wraps: true,
            ..self
        }
    }

    /// The scroll view asking for the offset `request` along its axis.
    pub fn request(self, request: Fx) -> ScrollView {
        ScrollView { request, ..self }
    }

    /// Attaches monotonic `(sequence, ScrollStep)` commands to apply against
    /// the laid-out clamped offset and viewport extent without accumulating
    /// beyond content bounds.
    pub fn steps(mut self, steps: impl IntoIterator<Item = (u64, ScrollStep)>) -> ScrollView {
        self.steps = steps.into_iter().collect();
        self
    }

    /// The scroll view's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Effective page scroll step for `state`: the laid-out viewport main-axis
    /// extent when non-zero, falling back to [`DEFAULT_SCROLL_PAGE_STEP`] only
    /// before the first layout (`viewport == 0`).
    pub fn effective_page_step(&self, state: &State) -> Fx {
        if state.viewport() > Fx::ZERO {
            state.viewport()
        } else {
            DEFAULT_SCROLL_PAGE_STEP
        }
    }

    fn apply_step(&self, current: Fx, step: ScrollStep, state: &State) -> Fx {
        let page = self.effective_page_step(state);
        let delta = match step {
            ScrollStep::Start => return Fx::ZERO,
            ScrollStep::LineUp => Fx::ZERO
                .checked_sub(DEFAULT_SCROLL_LINE_STEP)
                .unwrap_or(Fx::ZERO),
            ScrollStep::LineDown => DEFAULT_SCROLL_LINE_STEP,
            ScrollStep::PageUp => Fx::ZERO.checked_sub(page).unwrap_or(Fx::ZERO),
            ScrollStep::PageDown => page,
        };
        let upper = if state.viewport() > Fx::ZERO {
            state.range()
        } else {
            MAX_LAYOUT_INPUT
        };
        current
            .checked_add(delta)
            .unwrap_or(current)
            .max(Fx::ZERO)
            .min(upper)
    }

    fn latest_step_seq(&self, state: &State) -> u64 {
        self.steps
            .iter()
            .map(|&(seq, _)| seq)
            .max()
            .unwrap_or_else(|| state.applied_scroll_seq().unwrap_or(0))
    }
}

impl<A: App> Control<A> for ScrollView {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("scroll")
    }

    fn bindings(&self) -> &'static [Binding] {
        SCROLL_BINDINGS
    }

    fn handle(&self, _phase: Phase, command: &Command, cx: &mut Context<'_, A, State>) -> Handling {
        let step = match command.id {
            SCROLL_UP => ScrollStep::LineUp,
            SCROLL_DOWN => ScrollStep::LineDown,
            SCROLL_PAGE_UP => ScrollStep::PageUp,
            SCROLL_PAGE_DOWN => ScrollStep::PageDown,
            _ => return Handling::Unhandled,
        };
        let state = cx.state_mut();
        let current = match state.requested() {
            Some(req) if state.view_request() == self.request => req,
            _ => state.offset,
        };
        let next = self.apply_step(current, step, state);
        state.set_requested(Some(next), self.request);
        Handling::Handled
    }

    fn layout(&self, state: &State) -> Node<'_> {
        let applied = state.applied_scroll_seq();
        let has_unapplied =
            applied.is_some_and(|applied| self.steps.iter().any(|&(seq, _)| seq > applied));
        let mut request = if state.view_request() != self.request {
            self.request
        } else if let Some(req) = state.requested() {
            req
        } else if has_unapplied {
            state.offset
        } else {
            self.request
        };
        if let Some(applied) = applied
            && has_unapplied
        {
            for &(seq, step) in &self.steps {
                if seq > applied {
                    request = self.apply_step(request, step, state);
                }
            }
        }
        let node = Scroll::new(self.axis, request);
        Node::Scroll(if self.wraps { node.wrapping() } else { node })
    }

    fn scrolled(&self, offset: Fx, state: &mut State) {
        <Self as Control<A>>::scrolled_metrics(self, offset, state.viewport, state.range, state);
    }

    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut State) {
        let latest = self.latest_step_seq(state);
        let had_steps = match state.applied_scroll_seq() {
            None => {
                // Fresh presentation state adopts the current queue watermark
                // without replaying historical steps from prior sessions.
                state.set_applied_scroll_seq(latest);
                false
            }
            Some(applied) if latest > applied => {
                state.set_applied_scroll_seq(latest);
                true
            }
            Some(_) => false,
        };
        state.offset = offset;
        state.viewport = viewport;
        state.range = range;
        if state.view_request() != self.request {
            if had_steps {
                state.set_requested(Some(offset), self.request);
            } else {
                state.set_requested(None, self.request);
            }
        } else if state.requested().is_some() || had_steps {
            state.set_requested(Some(offset), self.request);
        }
    }

    fn reveal(&self, offset: Fx, state: &mut State) {
        state.offset = offset;
        state.set_requested(Some(offset), self.request);
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_label(self.name.as_str());
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}
