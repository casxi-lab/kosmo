//! The application and control interfaces: what `update`, `view`, the
//! event handlers of controls and the drawing entry receive.

use kosmo_platform::{SurfaceId, accesskit};
use kosmo_render::{Cap, Color, Join, ListBuilder, ListError, Path};
use kosmo_types::{Fx, MonoTime, Point, Rect, Size};

use crate::access::TextRunA11y;
use crate::command::{Binding, Command};
use crate::layout::{LaidText, ListPlace, Node, TreeBox};
use crate::measure::Measure;
use crate::meter::{Reading, StoreClass};
use crate::nav::{PageId, ScopeId};
use crate::paint::PaintError;
use crate::port::{Effect, JobPort};
use crate::timer::{Requester, TimerLabel, TimerRequest};
use crate::tokens::{Appearance, ColorToken, FontSize, SizeToken, Space, Tokens};
use crate::tree::{Kind, View, WidgetId};

/// The request type of an application's execution port.
pub(crate) type RequestOf<A> = <<A as App>::Port as JobPort>::Request;
/// The submission identity of an application's execution port.
pub(crate) type SubmissionOf<A> = <<A as App>::Port as JobPort>::Submission;
/// The presentation state of an application's controls.
pub(crate) type StateOf<A> = <<A as App>::Control as Control<A>>::State;

/// An application: a model with `update` and `view`.
///
/// `update` is called once for each message of a round, in order, and is
/// the only place that changes the model. It writes effects and timer
/// requests into its [`Out`]. `view` reads the model and returns the view
/// tree; the framework calls it once in a round that handled a message,
/// and in each round until a view tree has been applied. Neither reaches
/// the platform, the execution port or the control tree.
///
/// The application is also the last handler of a command that no control
/// handled, and its binding table comes after the tables of the focused
/// control and its ancestors.
pub trait App: Sized {
    /// The application's own messages, which controls and
    /// [`App::command`] output.
    type Message;
    /// The controls of the application's view trees.
    type Control: Control<Self>;
    /// The execution port whose requests, submission identities, receipts
    /// and reports the application uses. The application never holds it.
    type Port: JobPort;

    /// Handles one message.
    fn update(&mut self, message: Message<Self>, out: &mut Out<Self>);

    /// The view tree of the model.
    fn view(&self) -> View<Self::Control>;

    /// Optional view tree for an auxiliary surface (`Popup`, `Dialog`, or
    /// `Overlay`). Returning `None` (the default) uses [`App::view`].
    fn surface_view(&self, surface: SurfaceId) -> Option<View<Self::Control>> {
        let _ = surface;
        None
    }

    /// The application's binding table, constant data that the framework
    /// looks up after the tables of the focus chain and before the active
    /// profile key map ([`HOST_KEY_MAP`](crate::HOST_KEY_MAP) by default).
    /// None by default.
    fn bindings(&self) -> &'static [Binding] {
        &[]
    }

    /// Handles a command that no control handled: a message when the
    /// application handles it, `None` when it does not. Handles none by
    /// default.
    fn command(&self, command: &Command) -> Option<Self::Message> {
        let _ = command;
        None
    }

    /// The application's active appearance (contrast mode and font-size tier).
    /// [`Shell::step_frame_round`](crate::Shell::step_frame_round) resolves
    /// [`Tokens::for_appearance`](crate::Tokens::for_appearance) from this
    /// value and repaints every configured surface whenever the resulting token
    /// table changes. Defaults to [`Appearance::STANDARD`].
    fn appearance(&self) -> Appearance {
        Appearance::STANDARD
    }

    /// What the application itself keeps of `class`, such as its history, with
    /// the bounds. [`Shell::readings`](crate::Shell::readings) adds it to what
    /// the shell keeps. The application keeps nothing by default.
    fn reading(&self, class: StoreClass) -> Reading {
        let _ = class;
        Reading::default()
    }
}

/// A control of a view tree: the value that the view gives it, compared
/// by its kind and key with the control in the tree.
///
/// The framework keeps the control and its presentation state; the
/// control's methods get the state through their context. Controls receive
/// commands, never raw key events. The drawing entry [`Control::draw`]
/// takes only the control and a [`DrawContext`], which holds only the
/// control's identity and presentation state: it reaches neither the model,
/// nor the execution port, nor the platform.
///
/// The three examples that follow fail to compile because the drawing
/// entry tries to reach the model, the execution port and a platform port
/// through its parameters; the three after them are the same code without
/// that line, and compile.
///
/// ```compile_fail
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Port;
/// # impl JobPort for Port {
/// #     type Request = u32;
/// #     type Submission = u32;
/// #     type Rejection = ();
/// #     type CancelAnswer = ();
/// #     type Report = ();
/// #     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
/// #     fn cancel(&mut self, _: &u32) {}
/// #     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// # }
/// struct Model { count: u32 }
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///         cx.model_mut().count += 1;
///     }
/// }
/// ```
///
/// ```compile_fail
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Model;
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// struct Port;
/// impl JobPort for Port {
///     type Request = u32;
///     type Submission = u32;
///     type Rejection = ();
///     type CancelAnswer = ();
///     type Report = ();
///     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
///     fn cancel(&mut self, _: &u32) {}
///     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// }
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///         let _ = JobPort::submit(cx.job_port(), 7);
///     }
/// }
/// ```
///
/// ```compile_fail
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Port;
/// # impl JobPort for Port {
/// #     type Request = u32;
/// #     type Submission = u32;
/// #     type Rejection = ();
/// #     type CancelAnswer = ();
/// #     type Report = ();
/// #     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
/// #     fn cancel(&mut self, _: &u32) {}
/// #     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// # }
/// # struct Model;
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// use kosmo_platform::{SurfaceId, SurfacePort};
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///         let _ = SurfacePort::destroy_surface(cx.platform(), SurfaceId::new(1));
///     }
/// }
/// ```
///
/// ```
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Port;
/// # impl JobPort for Port {
/// #     type Request = u32;
/// #     type Submission = u32;
/// #     type Rejection = ();
/// #     type CancelAnswer = ();
/// #     type Report = ();
/// #     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
/// #     fn cancel(&mut self, _: &u32) {}
/// #     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// # }
/// struct Model { count: u32 }
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///     }
/// }
/// ```
///
/// ```
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Model;
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// struct Port;
/// impl JobPort for Port {
///     type Request = u32;
///     type Submission = u32;
///     type Rejection = ();
///     type CancelAnswer = ();
///     type Report = ();
///     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
///     fn cancel(&mut self, _: &u32) {}
///     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// }
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///     }
/// }
/// ```
///
/// ```
/// # use kosmo_ui::{App, Control, DrawContext, JobPort, Key, Kind, Message, Out, View};
/// # struct Port;
/// # impl JobPort for Port {
/// #     type Request = u32;
/// #     type Submission = u32;
/// #     type Rejection = ();
/// #     type CancelAnswer = ();
/// #     type Report = ();
/// #     fn submit(&mut self, request: u32) -> Result<u32, ()> { Ok(request) }
/// #     fn cancel(&mut self, _: &u32) {}
/// #     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
/// # }
/// # struct Model;
/// # impl App for Model {
/// #     type Message = ();
/// #     type Control = Label;
/// #     type Port = Port;
/// #     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
/// #     fn view(&self) -> View<Label> { View::new(Key::new(0), Label) }
/// # }
/// use kosmo_platform::{SurfaceId, SurfacePort};
/// #[derive(Clone)]
/// struct Label;
/// impl Control<Model> for Label {
///     type State = ();
///     fn kind(&self) -> Kind { Kind::new("label") }
///     fn draw(&self, cx: &mut DrawContext<'_, ()>) {
///         let _ = cx.id();
///     }
/// }
/// ```
pub trait Control<A: App>: Clone {
    /// The control's presentation state, such as a scroll offset. A new
    /// control starts with the default, and the state stays while the
    /// control keeps its identity.
    type State: Default;

    /// The kind of the control. A control of the tree keeps its identity
    /// only while the view gives a control of the same kind with the same
    /// key under the same parent.
    fn kind(&self) -> Kind;

    /// The control's binding table, constant data that the framework looks
    /// up when the control is the focused control or one of its ancestors.
    /// None by default.
    fn bindings(&self) -> &'static [Binding] {
        &[]
    }

    /// Handles a command in a phase of dispatch. A control that does not
    /// handle the command, or that does not know the phase, returns
    /// [`Handling::Unhandled`]; that is the default.
    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, A, Self::State>,
    ) -> Handling {
        let _ = (phase, command, cx);
        Handling::Unhandled
    }

    /// Learns that the control gained focus, when `holds` is true, or lost it.
    /// Surface `FocusIn` / `FocusOut` events are always delivered to the
    /// region's root; a distinct focused descendant also receives them (and
    /// intra-surface focus changes) when its
    /// [`Control::receives_focused_notifications`] returns `true`. Does
    /// nothing by default.
    fn focus(&self, holds: bool, cx: &mut Context<'_, A, Self::State>) {
        let _ = (holds, cx);
    }

    /// Whether this control opts into receiving [`Control::focus`]
    /// notifications when it is marked focused under a distinct region root
    /// (for example a single-line text input inside a command palette dialog).
    /// Returns `false` by default so region-root focus listeners never receive
    /// duplicate surface focus events.
    fn receives_focused_notifications(&self) -> bool {
        false
    }

    /// Whether this control accepts single-line text editing commands when
    /// focused.
    ///
    /// When `true`, [`Runtime`](crate::Runtime) automatically appends the
    /// active [`KeyMapProfile::text_edit_bindings`](crate::KeyMapProfile::text_edit_bindings)
    /// to isolated focus chains so character input, horizontal caret movement,
    /// deletion, and profile-appropriate undo/redo stay synchronized with
    /// [`Runtime::set_keymap_profile`](crate::Runtime::set_keymap_profile)
    /// without leaking background bindings. Returns `false` by default.
    fn accepts_text_input(&self) -> bool {
        false
    }

    /// Receives a timer that the control requested and that is due. Does
    /// nothing by default.
    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, A, Self::State>) {
        let _ = (label, cx);
    }

    /// The control's layout node, from its value and its presentation
    /// state `state`: a row, a column, a scroll container or a scroll list,
    /// which lays out the control's children, or a leaf, such as a text or content
    /// that measures itself. [`layout`](crate::layout())
    /// calls it once for each control it lays out. By default the control
    /// is [`Node::Empty`], a leaf of size zero without a baseline, which
    /// draws nothing.
    fn layout(&self, state: &Self::State) -> Node<'_> {
        let _ = state;
        Node::Empty
    }

    /// Learns the offset that the layout pass of a round gave the
    /// control's scroll container along its axis: the request of its node
    /// brought into the range of its content. A control that keeps its
    /// request in its presentation state writes the offset there, so that
    /// requests beyond the range do not add up. When several surfaces lay
    /// the container out, the offset is the smallest of theirs, which is
    /// within the range of each. Does nothing by default.
    fn scrolled(&self, offset: Fx, state: &mut Self::State) {
        let _ = (offset, state);
    }

    /// Learns the clamped scroll `offset`, laid-out `viewport` main-axis
    /// extent, and scroll `range` (`(content - viewport).max(0)`) produced by
    /// the layout pass of a round.
    ///
    /// Defaults to forwarding `offset` to [`Control::scrolled`] so existing
    /// control implementations remain source-compatible.
    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut Self::State) {
        let _ = (viewport, range);
        self.scrolled(offset, state);
    }

    /// Learns the `place` that the layout pass of a round gave the control's
    /// [scroll list](crate::ScrollList). A control that keeps the place in its
    /// presentation state asks for it again in its next layout, so that the list
    /// stays where it is and requests beyond its ends do not add up. When several
    /// surfaces show the main tree, the place is that of the first one that has
    /// the list. Does nothing by default.
    fn listed(&self, place: ListPlace, state: &mut Self::State) {
        let _ = (place, state);
    }

    /// Asks the control of a scroll container for the offset `offset`, at
    /// which a [place](crate::Measure::reveal) in its content is in view. A
    /// control that keeps its request in its presentation state writes the
    /// offset there. Does nothing by default, and then the container stays
    /// where it is.
    fn reveal(&self, offset: Fx, state: &mut Self::State) {
        let _ = (offset, state);
    }

    /// Optional surface identity this control is authorized to paint onto.
    ///
    /// Capability-gated controls such as system modal dialogs return
    /// `Some(overlay_surface)` so [`Runtime`](crate::Runtime) refuses to draw
    /// them onto an unauthorized surface (for example a `Main` window).
    /// Returns `None` by default.
    fn authorized_surface(&self) -> Option<kosmo_platform::SurfaceId> {
        None
    }

    /// Whether this control isolates its focus chain from background
    /// application and default key-map commands while active in the focus
    /// chain (for example open menus, submenus, and modal dialogs).
    /// Returns `false` by default.
    fn isolates_background_commands(&self) -> bool {
        false
    }

    /// The control's accessibility node, from its value and its
    /// presentation state `state`. The accessibility pass of a round in
    /// which at least one surface has a layout calls it once for each
    /// control, with `node` filled from the control's layout node: a text
    /// leaf is a `Role::Label` named by its text, a
    /// scroll container a `Role::ScrollView`, and any other control a
    /// `Role::GenericContainer` without a name. The control may change the
    /// role, the name (`label`), the value, the description and the state
    /// flags of `node`, such as `disabled`. Afterwards the pass sets the
    /// children, the bounding box, the scroll offset and range and whether
    /// the node clips its children, and clears the transform, the actions
    /// and child actions and the tree identifier, whatever the control
    /// wrote there: there are no action requests and no subtrees. Changes
    /// nothing by default.
    fn accessibility(&self, state: &Self::State, node: &mut accesskit::Node) {
        let _ = (state, node);
    }

    /// Optional text-run accessibility data for a
    /// [`Role::TextInput`](accesskit::Role::TextInput) control.
    ///
    /// When [`Control::accessibility`] sets the node's role to `Role::TextInput`
    /// and this method returns `Some(run)`, the accessibility pass emits one
    /// deterministic synthetic [`Role::TextRun`](accesskit::Role::TextRun) child
    /// (with identifier [`text_run_node_id`](crate::text_run_node_id)), populates
    /// its `value` and chunked `character_lengths`, and sets `text_selection` on
    /// the `Role::TextInput` node pointing at that child. Returns `None` by
    /// default.
    fn accessibility_text_run(&self, state: &Self::State) -> Option<TextRunA11y> {
        let _ = state;
        None
    }

    /// The drawing entry. The drawing pass calls it in preorder; its
    /// context holds only the control's identity and presentation state,
    /// the size of its box, the text that the layout pass laid out for a
    /// text leaf or the boxes that it keeps of a measured leaf, the colours
    /// of the design tokens and the display list that it draws into.
    fn draw(&self, cx: &mut DrawContext<'_, Self::State>);
}

/// A message of a round, which `update` handles.
///
/// The event pass queues the messages of a round in this order: the
/// receipts of the previous round's effects, the messages that key events
/// give through dispatch, the messages of other platform events, the job
/// reports and the due timers.
#[non_exhaustive]
pub enum Message<A: App> {
    /// A message that a control or [`App::command`] output.
    Own(A::Message),
    /// The execution port accepted a submission and gave it this identity.
    Accepted(SubmissionOf<A>),
    /// The execution port refused a submission. A refused submission is
    /// never the region's latest submission.
    Rejected(<A::Port as JobPort>::Rejection),
    /// A job report, which `update` hands to the region's result slot.
    Report(<A::Port as JobPort>::Report),
    /// A timer that the application requested is due.
    Timer(TimerLabel),
}

/// Where `update` writes its effects and timer requests, and reads the
/// round's injected clock time.
pub struct Out<A: App> {
    pub(crate) time: MonoTime,
    pub(crate) effects: Vec<Effect<A::Port>>,
    pub(crate) timers: Vec<TimerRequest>,
}

impl<A: App> Out<A> {
    pub(crate) fn new(time: MonoTime) -> Out<A> {
        Out {
            time,
            effects: Vec::new(),
            timers: Vec::new(),
        }
    }

    /// The round's injected clock reading, taken once at the start of the
    /// round.
    pub const fn time(&self) -> MonoTime {
        self.time
    }

    /// Submits `request`, of one job or of several together.
    pub fn submit(&mut self, request: RequestOf<A>) {
        self.effects.push(Effect::Submit(request));
    }

    /// Cancels every job of `submission`, the identity of its acceptance.
    pub fn cancel(&mut self, submission: SubmissionOf<A>) {
        self.effects.push(Effect::Cancel(submission));
    }

    /// Requests a timer that fires once, in the first round whose time is
    /// not earlier than `deadline`, as a [`Message::Timer`] with `label`.
    /// A request to a full timer table is refused and recorded, and
    /// `update` receives no message for the refusal.
    pub fn timer(&mut self, deadline: MonoTime, label: TimerLabel) {
        self.timers.push(TimerRequest {
            deadline,
            label,
            requester: Requester::App,
        });
    }
}

/// What the event handlers of a control reach: its identity and
/// presentation state, and the messages, effects and timer requests that it
/// outputs as values.
///
/// A handler reads the presentation state with [`Context::state`] and
/// changes it through [`Context::state_mut`]; only taking it through
/// `state_mut` counts as a change of the presentation state, after which
/// the next drawing pass of the rounds looks on every surface that has a
/// layout for what changed.
pub struct Context<'a, A: App, S> {
    pub(crate) id: WidgetId,
    pub(crate) state: &'a mut S,
    pub(crate) messages: &'a mut Vec<Message<A>>,
    pub(crate) out: &'a mut Out<A>,
    /// Whether the handler took the presentation state through
    /// [`Context::state_mut`].
    pub(crate) state_taken: bool,
    /// Whether the handler requested a frame through
    /// [`Context::request_frame`].
    pub(crate) frame_requested: bool,
    /// Whether the active surface's [`RegionGen`](crate::RegionGen) can still
    /// advance (is below `u64::MAX`).
    pub(crate) can_advance_region: bool,
    /// Whether this invocation runs on a key-dispatch path whose surface has
    /// an attached [`FocusManager`](crate::FocusManager).
    pub(crate) can_switch_page: bool,
    /// Whether the handler moved intra-surface region focus through
    /// [`Context::advance_region_focus`].
    pub(crate) region_focus_moved: bool,
    /// Optional page switch requested through [`Context::request_page_switch`].
    pub(crate) pending_page_switch: Option<(PageId, ScopeId)>,
    /// Whether the handler requested closing the active modal focus trap via
    /// [`Context::dismiss_modal_dialog`].
    pub(crate) pending_modal_dismiss: bool,
    /// The control's box in the last layout of the surface of this
    /// invocation, unless that layout may be out of date.
    pub(crate) laid: Option<&'a TreeBox>,
    /// Whether that layout may be out of date.
    pub(crate) is_outdated: bool,
    /// Whether the handler put its key off through [`Context::defer`].
    pub(crate) deferred: bool,
}

impl<A: App, S> Context<'_, A, S> {
    /// The control's identity.
    pub fn id(&self) -> WidgetId {
        self.id
    }

    /// The round's injected clock reading.
    pub const fn time(&self) -> MonoTime {
        self.out.time
    }

    /// The control's presentation state. Reading it is no change of it.
    pub fn state(&self) -> &S {
        self.state
    }

    /// The content of the control's measured leaf and its boxes, as the last
    /// layout of the surface of this invocation keeps them, for a handler
    /// that needs to know where something is, such as one that moves a caret
    /// up or down.
    ///
    /// It is `None` while the boxes may be out of date: when an earlier key
    /// of this round has already produced a message, which `update` handles
    /// only after the keys, or when the view is to be rebuilt because of
    /// something that happened between the rounds. It is also `None` when
    /// the control has no layout yet, and when its leaf holds no `T`. A
    /// handler that cannot go on without the boxes puts the key off with
    /// [`Context::defer`].
    ///
    /// Some changes are not noticed here. After an earlier key that changed
    /// only a presentation state, a control whose content depends on that
    /// state compares it with the content that this gives. A frame tick
    /// changes the application before the keys of its round, and may come in
    /// every round while something moves; the control still holds the
    /// content of the last view, so it cannot see that. Where a tick or a
    /// receipt can change the content, the message of the key says for which
    /// content it was made, and `update` compares that with the model. The
    /// messages of a focus change need no such care, also when an earlier
    /// key of the round moved the focus: `update` handles them after the
    /// messages of the keys. A new size of the surface that arrives with the
    /// key is not noticed either: the boxes are those of the size before, in
    /// which the key was pressed.
    pub fn measured<T: Measure>(&self) -> Option<(&T, &T::Boxes)> {
        self.laid?.measured.as_ref()?.get()
    }

    /// Whether the last layout may be out of date, because an earlier key of the
    /// round has output a message or the view has been rebuilt since.
    /// [`Context::measured`] gives nothing then. A control without a measured
    /// leaf whose keys depend on what is in view, or on where the messages of the
    /// earlier keys move the focus, asks this and [puts its key
    /// off](Context::defer).
    pub const fn is_outdated(&self) -> bool {
        self.is_outdated
    }

    /// Puts the key of this invocation off: it and the later keys of the
    /// round, those of other surfaces included, wait for the next round,
    /// where they come first, in their order. The return value of the
    /// handler does not matter then, and the messages, effects and timers
    /// that this key has output so far are discarded, since the key is
    /// dispatched anew. A change of a presentation state and a request for a
    /// frame are not taken back, so a handler calls this before it changes
    /// or outputs anything.
    ///
    /// A key that has waited and now comes first is not put off again: it
    /// goes on as one that the control did not handle, to the control's
    /// ancestors, the default navigation and [`App::command`], and what the
    /// handler has output stays, as for a control that returns
    /// [`Handling::Unhandled`]. The one exception is a round that starts with
    /// the view marked to be rebuilt, as
    /// [`Runtime::mark_view_dirty`](crate::Runtime::mark_view_dirty) does
    /// after a paste: its boxes are out of date until it ends, so the key may
    /// wait for the next one.
    ///
    /// A key that waits keeps its stamp and its region, and is dropped like
    /// any other key when its surface has lost focus or its region has
    /// changed meanwhile. Outside [`Control::handle`] this does nothing.
    pub fn defer(&mut self) {
        self.deferred = true;
    }

    /// The control's presentation state, to change it.
    ///
    /// Taking it counts as a change of the presentation state, also when
    /// the handler leaves its value as it was: the next drawing pass of the
    /// rounds builds the display list of every surface that has a layout and
    /// draws what differs from the one before. A control that changes its
    /// state through interior mutability without taking it here gives no
    /// frame.
    pub fn state_mut(&mut self) -> &mut S {
        self.state_taken = true;
        self.state
    }

    /// The messages that the earlier keys of the round and this one have output for
    /// `update`, in their order, for a handler whose key depends on what an earlier
    /// one does: `update` handles them only after the keys. This is for
    /// [`Control::handle`]; in the other functions of a control the messages are not
    /// those of the keys alone, or not all of them.
    pub fn messages(&self) -> impl Iterator<Item = &A::Message> {
        self.messages.iter().filter_map(|message| match message {
            Message::Own(message) => Some(message),
            _ => None,
        })
    }

    /// Outputs a message for `update`, queued after the messages already
    /// output in this round.
    pub fn message(&mut self, message: A::Message) {
        self.messages.push(Message::Own(message));
    }

    /// Submits `request`, of one job or of several together.
    pub fn submit(&mut self, request: RequestOf<A>) {
        self.out.submit(request);
    }

    /// Cancels every job of `submission`.
    pub fn cancel(&mut self, submission: SubmissionOf<A>) {
        self.out.cancel(submission);
    }

    /// Requests a timer for the control, which its [`Control::timer`]
    /// receives when it is due; it is dropped if the control no longer
    /// exists then. A request to a full timer table is refused and
    /// recorded, and the control receives nothing for the refusal.
    pub fn timer(&mut self, deadline: MonoTime, label: TimerLabel) {
        self.out.timers.push(TimerRequest {
            deadline,
            label,
            requester: Requester::Control(self.id),
        });
    }

    /// Requests one paced frame through the shell's
    /// [`FrameClock`](crate::FrameClock).
    ///
    /// When driven by [`Shell::step_frame_round`](crate::Shell::step_frame_round),
    /// the runtime forwards this request as a one-shot
    /// [`AnimationSpec::once`](crate::AnimationSpec::once) pulse of duration `0`
    /// so the surface produces one frame on the next frame hint and then the
    /// frame clock returns to idle.
    pub fn request_frame(&mut self) {
        self.frame_requested = true;
    }

    /// Provisional: marks that this handler moved focus to another region
    /// within the surface associated with this invocation.
    ///
    /// Returns `true` when the handler has an associated surface (the key
    /// target surface, the surface gaining or losing focus in
    /// [`Control::focus`], or the currently active surface during
    /// [`Control::timer`]) and that surface's [`RegionGen`](crate::RegionGen)
    /// is below `u64::MAX`, causing the runtime to increment the counter after
    /// the handler completes and drop any remaining buffered key events for
    /// that surface in the same round. Returns `false` when no associated
    /// surface exists (for example, a timer firing while no surface holds
    /// focus) or the counter has saturated at `u64::MAX`, allowing the handler
    /// to decline the focus move without wrapping.
    ///
    /// This hook is provisional until multi-region focus management replaces
    /// manual region-generation signalling.
    pub fn advance_region_focus(&mut self) -> bool {
        if !self.can_advance_region {
            return false;
        }
        self.region_focus_moved = true;
        true
    }

    /// Requests switching the active surface's page and focus scope to
    /// `(page, scope)` when a [`FocusManager`](crate::FocusManager) is
    /// attached to the runtime on a key-dispatch path.
    ///
    /// Returns `true` when invoked from a key handler on a surface with an
    /// attached [`FocusManager`](crate::FocusManager) whose
    /// [`RegionGen`](crate::RegionGen) is below `u64::MAX`, causing the
    /// runtime to switch pages immediately after this handler completes,
    /// advance the surface's [`RegionGen`](crate::RegionGen), release held
    /// keys, and drop any trailing buffered keys in the same round. Returns
    /// `false` outside key dispatch, when no focus manager is attached, or
    /// when `RegionGen` has saturated at `u64::MAX`.
    pub fn request_page_switch(&mut self, page: PageId, scope: ScopeId) -> bool {
        if !self.can_advance_region || !self.can_switch_page {
            return false;
        }
        self.pending_page_switch = Some((page, scope));
        true
    }

    /// Requests exiting the active modal dialog focus trap on the surface
    /// receiving this key event, restoring focus to the pre-modal opener and
    /// advancing [`RegionGen`](crate::RegionGen).
    ///
    /// Returns `true` when invoked from a key handler on a surface with an
    /// attached [`FocusManager`](crate::FocusManager) whose
    /// [`RegionGen`](crate::RegionGen) can still advance.
    pub fn dismiss_modal_dialog(&mut self) -> bool {
        if !self.can_advance_region || !self.can_switch_page {
            return false;
        }
        self.pending_modal_dismiss = true;
        true
    }
}

/// What the drawing entry of a control reaches: the control's identity and
/// its presentation state, which it can only read, the size of its box, the
/// text or the boxes that the layout laid out for it, the colours of the
/// design tokens, and the display list of the drawing pass, to which it
/// appends commands.
pub struct DrawContext<'a, S> {
    id: WidgetId,
    state: &'a S,
    size: Size,
    laid: Option<&'a TreeBox>,
    canvas: Canvas<'a>,
}

impl<'a, S> DrawContext<'a, S> {
    /// The context for drawing the control `id` with `state` into `canvas`,
    /// with a box of `size`, which is `laid` in the round's layout tree.
    pub(crate) fn new(
        id: WidgetId,
        state: &'a S,
        size: Size,
        laid: Option<&'a TreeBox>,
        canvas: Canvas<'a>,
    ) -> DrawContext<'a, S> {
        DrawContext {
            id,
            state,
            size,
            laid,
            canvas,
        }
    }

    /// The control's identity.
    pub fn id(&self) -> WidgetId {
        self.id
    }

    /// The control's presentation state.
    pub fn state(&self) -> &S {
        self.state
    }

    /// The size of the control's box.
    pub fn size(&self) -> Size {
        self.size
    }

    /// The text of the control's text leaf or titled [`Frame`](crate::Frame)
    /// as the layout pass of a round laid it out, in the coordinates of its
    /// box, with its colour token. It is `None` for any other control, and for
    /// every control that [`paint`](crate::paint()) draws from a layout result,
    /// which holds no text.
    pub fn text(&self) -> Option<&'a LaidText> {
        self.laid?.text.as_ref()
    }

    /// The boxes of the control's measured leaf as the layout pass of a
    /// round keeps them, so that drawing computes nothing again. It is
    /// `None` for any other control, for a leaf whose content is not a `T`,
    /// and for every control that [`paint`](crate::paint()) draws from a
    /// layout result, which holds no boxes of leaves.
    pub fn measured<T: Measure>(&self) -> Option<&'a T::Boxes> {
        let (_, boxes) = self.laid?.measured.as_ref()?.get::<T>()?;
        Some(boxes)
    }

    /// The colour of the colour token `token` in the table of design
    /// tokens that the drawing pass checks the commands against.
    pub fn color(&self, token: ColorToken) -> Color {
        self.canvas.tokens.color(token)
    }

    /// The spacing value of `token` in the round's table of design tokens.
    pub fn space(&self, token: Space) -> Fx {
        self.canvas.tokens.space(token)
    }

    /// The size value of `token` in the round's table of design tokens.
    pub fn size_token(&self, token: SizeToken) -> Fx {
        self.canvas.tokens.size(token)
    }

    /// The font size value of `token` in the round's table of design tokens.
    pub fn font_size(&self, token: FontSize) -> Fx {
        self.canvas.tokens.font_size(token)
    }

    /// The token-derived line height of `token` in the round's table of design
    /// tokens, falling back to [`DrawContext::font_size`] if arithmetic
    /// overflows.
    pub fn line_height(&self, token: FontSize) -> Fx {
        self.canvas
            .tokens
            .line_height(token)
            .unwrap_or_else(|| self.canvas.tokens.font_size(token))
    }

    /// Scales a non-negative `length` by the integer ratio `numerator / denominator`,
    /// returning `Fx::ZERO` when `denominator == 0` or `length <= Fx::ZERO`.
    pub const fn scale_ratio(length: Fx, numerator: u32, denominator: u32) -> Fx {
        let units = length.units();
        if denominator == 0 || units <= 0 {
            return Fx::ZERO;
        }
        let scaled = (units as i64) * (numerator as i64) / (denominator as i64);
        if scaled > i32::MAX as i64 {
            Fx::from_units(i32::MAX)
        } else {
            Fx::from_units(scaled as i32)
        }
    }

    /// Fills `rect` with the colour of `color`.
    pub fn fill_rect(&mut self, rect: Rect, color: ColorToken) {
        let color = self.color(color);
        self.draw(kosmo_render::Command::FillRect { rect, color });
    }

    /// Fills `rect` with rounded corners of `radius` and the colour of `color`.
    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: SizeToken, color: ColorToken) {
        let radius = self.size_token(radius);
        let color = self.color(color);
        self.draw(kosmo_render::Command::FillRoundedRect {
            rect,
            radius,
            color,
        });
    }

    /// Returns `rect` inset on all four sides by the size token `inset`, or
    /// `None` if the resulting width or height would be zero or negative.
    pub fn inset_rect(&self, rect: Rect, inset: SizeToken) -> Option<Rect> {
        let d = self.size_token(inset);
        if d <= Fx::ZERO {
            return Some(rect);
        }
        let both = d.checked_add(d)?;
        let w = rect.size().width().checked_sub(both)?;
        let h = rect.size().height().checked_sub(both)?;
        if w <= Fx::ZERO || h <= Fx::ZERO {
            return None;
        }
        let x = rect.origin().x.checked_add(d)?;
        let y = rect.origin().y.checked_add(d)?;
        let size = Size::new(w, h)?;
        Some(Rect::new(Point::new(x, y), size))
    }

    /// Strokes the inset rectangular border of `rect` with stroke width `width`
    /// and the colour of `color`. Falls back to filling `rect` when `width`
    /// covers the entire width or height, and does nothing when `rect` has zero
    /// area or `width` is zero.
    pub fn stroke_rect(&mut self, rect: Rect, width: SizeToken, color: ColorToken) {
        let stroke_w = self.size_token(width);
        let (w, h) = (rect.size().width(), rect.size().height());
        if stroke_w <= Fx::ZERO || w <= Fx::ZERO || h <= Fx::ZERO {
            return;
        }
        if w <= stroke_w || h <= stroke_w {
            self.fill_rect(rect, color);
            return;
        }
        let half = Fx::from_units(stroke_w.units() / 2);
        let (x0, y0) = (rect.origin().x, rect.origin().y);
        let Some(left) = x0.checked_add(half) else {
            return;
        };
        let Some(right) = x0.checked_add(w).and_then(|v| v.checked_sub(half)) else {
            return;
        };
        let Some(top) = y0.checked_add(half) else {
            return;
        };
        let Some(bottom) = y0.checked_add(h).and_then(|v| v.checked_sub(half)) else {
            return;
        };
        let mut path = Path::new(Point::new(left, top));
        path.line_to(Point::new(right, top))
            .line_to(Point::new(right, bottom))
            .line_to(Point::new(left, bottom))
            .close();
        let color = self.color(color);
        self.draw(kosmo_render::Command::StrokePath {
            path,
            width: stroke_w,
            join: Join::Miter,
            cap: Cap::Butt,
            color,
        });
    }

    /// Strokes the inset rounded rectangular border of `rect` with corner
    /// radius `radius`, stroke width `width`, and the colour of `color`.
    /// Falls back to [`fill_rounded_rect`](Self::fill_rounded_rect) when
    /// `width` covers the entire width or height, and does nothing when `rect`
    /// has zero area or `width` is zero.
    pub fn stroke_rounded_rect(
        &mut self,
        rect: Rect,
        radius: SizeToken,
        width: SizeToken,
        color: ColorToken,
    ) {
        let stroke_w = self.size_token(width);
        let (w, h) = (rect.size().width(), rect.size().height());
        if stroke_w <= Fx::ZERO || w <= Fx::ZERO || h <= Fx::ZERO {
            return;
        }
        if w <= stroke_w || h <= stroke_w {
            self.fill_rounded_rect(rect, radius, color);
            return;
        }
        let half = Fx::from_units(stroke_w.units() / 2);
        let (x0, y0) = (rect.origin().x, rect.origin().y);
        let Some(left) = x0.checked_add(half) else {
            return;
        };
        let Some(right) = x0.checked_add(w).and_then(|v| v.checked_sub(half)) else {
            return;
        };
        let Some(top) = y0.checked_add(half) else {
            return;
        };
        let Some(bottom) = y0.checked_add(h).and_then(|v| v.checked_sub(half)) else {
            return;
        };
        let inner_w = right.units() - left.units();
        let inner_h = bottom.units() - top.units();
        let max_r = inner_w.min(inner_h) / 2;
        let outer_r = self.size_token(radius).units();
        let r_units = (outer_r - half.units()).clamp(0, max_r);
        if r_units == 0 {
            self.stroke_rect(rect, width, color);
            return;
        }
        let r = Fx::from_units(r_units);
        // Quarter-circle cubic Bezier handle ratio: 4 * (sqrt(2) - 1) / 3.
        let k = Fx::from_units(((r_units as i64 * 55_228) / 100_000) as i32);
        let Some(lx) = left.checked_add(r) else {
            return;
        };
        let Some(rx) = right.checked_sub(r) else {
            return;
        };
        let Some(ty) = top.checked_add(r) else {
            return;
        };
        let Some(by) = bottom.checked_sub(r) else {
            return;
        };
        let Some(rx_k) = rx.checked_add(k) else {
            return;
        };
        let Some(ty_k) = ty.checked_sub(k) else {
            return;
        };
        let Some(by_k) = by.checked_add(k) else {
            return;
        };
        let Some(lx_k) = lx.checked_sub(k) else {
            return;
        };
        let mut path = Path::new(Point::new(lx, top));
        path.line_to(Point::new(rx, top))
            .cubic_to(
                Point::new(rx_k, top),
                Point::new(right, ty_k),
                Point::new(right, ty),
            )
            .line_to(Point::new(right, by))
            .cubic_to(
                Point::new(right, by_k),
                Point::new(rx_k, bottom),
                Point::new(rx, bottom),
            )
            .line_to(Point::new(lx, bottom))
            .cubic_to(
                Point::new(lx_k, bottom),
                Point::new(left, by_k),
                Point::new(left, by),
            )
            .line_to(Point::new(left, ty))
            .cubic_to(
                Point::new(left, ty_k),
                Point::new(lx_k, top),
                Point::new(lx, top),
            )
            .close();
        let color = self.color(color);
        self.draw(kosmo_render::Command::StrokePath {
            path,
            width: stroke_w,
            join: Join::Round,
            cap: Cap::Butt,
            color,
        });
    }

    /// Pushes a local clip rectangle (without translating coordinates) onto
    /// the control's display list. Every call must be paired with
    /// [`DrawContext::pop_clip`] before `Control::draw` returns.
    pub fn push_clip(&mut self, rect: Rect) {
        self.draw(kosmo_render::Command::PushClip {
            rect,
            offset: Point::default(),
        });
    }

    /// Pops the most recently pushed local clip rectangle.
    pub fn pop_clip(&mut self) {
        self.draw(kosmo_render::Command::PopClip);
    }

    /// Appends `command` to the display list, relative to the control's box:
    /// (0, 0) is the box's top-left corner, and drawing is clipped to the
    /// box. In a round, the drawing of a text leaf whose text fits is clipped
    /// half an em behind the end of its longest line instead, where that is to
    /// the right of the box, so that its last glyph is whole. The drawing of a
    /// measured leaf is moved by at most half a pixel, so that its baseline and
    /// its left edge are on whole pixels, and is clipped at the whole pixels
    /// around its box there. A [`PopClip`](kosmo_render::Command::PopClip) ends
    /// only a group that the control started, and the control ends each group
    /// that it starts. Its colours are values of the table of design tokens,
    /// which [`DrawContext::color`] gives, and the size of a glyph run is the
    /// value of a font size token. In a round, the control of a measured
    /// leaf also draws glyph runs at the reduced sizes that
    /// [`MeasureContext::reduced_size`](crate::MeasureContext::reduced_size)
    /// gives. A command with another colour or size, a command that the
    /// list refuses, or a group left open, makes the drawing pass return
    /// the error, and the control's later commands are dropped.
    pub fn draw(&mut self, command: kosmo_render::Command) {
        self.canvas.push(command);
    }

    /// The canvas, to end the control's drawing.
    pub(crate) fn into_canvas(self) -> Canvas<'a> {
        self.canvas
    }
}

/// The display list as the drawing entry of one control reaches it: the
/// control's commands go into a group that clips them to its box and moves
/// them to the box's position, started with the control's first command.
pub(crate) struct Canvas<'a> {
    list: &'a mut ListBuilder,
    /// The table of design tokens that the commands are checked against.
    tokens: &'a Tokens,
    /// Whether glyph runs can have the reduced sizes of `tokens`.
    reduced: bool,
    /// The control.
    id: WidgetId,
    /// What the group of the box is clipped to, in the coordinates of the
    /// group around it.
    clip: Rect,
    /// How far the commands of the group are moved.
    offset: Point,
    /// Whether the group of the box is started.
    started: bool,
    /// The groups that the control started and has not ended.
    depth: usize,
    /// The first command that the check or the list refused.
    error: Option<PaintError>,
}

impl<'a> Canvas<'a> {
    /// The canvas of the control `id`, whose commands are clipped to `rect` in
    /// the coordinates of the group around it: its box, or for a text what is
    /// drawn of it. They are checked against `tokens` without their reduced sizes.
    pub(crate) fn new(
        list: &'a mut ListBuilder,
        tokens: &'a Tokens,
        id: WidgetId,
        rect: Rect,
    ) -> Canvas<'a> {
        Canvas {
            list,
            tokens,
            reduced: false,
            id,
            clip: rect,
            offset: rect.origin(),
            started: false,
            depth: 0,
            error: None,
        }
    }

    /// The canvas with the reduced sizes of its tokens admitted when
    /// `reduced`. The drawing pass passes whether the box holds a measured
    /// leaf, which it reads from the layout tree; a control cannot change
    /// it.
    pub(crate) fn with_reduced_sizes(self, reduced: bool) -> Canvas<'a> {
        Canvas { reduced, ..self }
    }

    /// The canvas with a group that clips to `clip` and moves by `offset`
    /// instead of one for the box, both in the coordinates of the group
    /// around it.
    pub(crate) fn with_group(self, (clip, offset): (Rect, Point)) -> Canvas<'a> {
        Canvas {
            clip,
            offset,
            ..self
        }
    }

    fn push(&mut self, command: kosmo_render::Command) {
        if self.error.is_some() {
            return;
        }
        if !self.tokens.admits(&command, self.reduced) {
            self.error = Some(PaintError::Untokened(self.id));
            return;
        }
        if let Err(error) = self.append(command) {
            self.error = Some(PaintError::List(error));
        }
    }

    fn append(&mut self, command: kosmo_render::Command) -> Result<(), ListError> {
        let depth = match command {
            kosmo_render::Command::PushClip { .. } => self.depth + 1,
            kosmo_render::Command::PopClip => self
                .depth
                .checked_sub(1)
                .ok_or(ListError::UnpairedPopClip)?,
            _ => self.depth,
        };
        if !self.started {
            self.list.push(kosmo_render::Command::PushClip {
                rect: self.clip,
                offset: self.offset,
            })?;
            self.started = true;
        }
        self.list.push(command)?;
        self.depth = depth;
        Ok(())
    }

    /// Ends the control's drawing: the first error, a group that the
    /// control left open, or the end of the group of its box.
    pub(crate) fn finish(self) -> Result<(), PaintError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.depth > 0 {
            return Err(ListError::UnclosedClip.into());
        }
        if self.started {
            self.list.push(kosmo_render::Command::PopClip)?;
        }
        Ok(())
    }
}

/// A phase of dispatch. A new phase is a new variant; a control that does
/// not know a phase returns [`Handling::Unhandled`] for it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// The command reaches the focused control.
    Target,
    /// The command reaches an ancestor of the focused control, up to the
    /// region's root, after the controls below it did not handle it.
    Bubble,
}

/// Whether a handler handled a command. The first handler that handles it
/// ends dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handling {
    /// The handler handled the command.
    Handled,
    /// The handler did not handle the command.
    Unhandled,
}

#[cfg(test)]
mod tests {
    use kosmo_render::{Command, ListBuilder};
    use kosmo_types::{Fx, Point, Rect, Size};

    use super::{Canvas, DrawContext};
    use crate::tokens::{ColorToken, SizeToken, TOKENS};
    use crate::tree::WidgetId;

    fn px(v: i32) -> Fx {
        Fx::from_pixels(v).unwrap()
    }

    fn rect_px(w: i32, h: i32) -> Rect {
        Rect::new(Point::default(), Size::new(px(w), px(h)).unwrap())
    }

    #[test]
    fn scale_ratio_handles_zero_negative_and_saturation() {
        assert_eq!(DrawContext::<()>::scale_ratio(px(100), 1, 0), Fx::ZERO);
        assert_eq!(DrawContext::<()>::scale_ratio(Fx::ZERO, 50, 100), Fx::ZERO);
        assert_eq!(
            DrawContext::<()>::scale_ratio(Fx::from_units(-64), 50, 100),
            Fx::ZERO
        );
        assert_eq!(DrawContext::<()>::scale_ratio(px(100), 60, 100), px(60));
        assert_eq!(
            DrawContext::<()>::scale_ratio(Fx::from_units(i32::MAX), u32::MAX, 1),
            Fx::from_units(i32::MAX)
        );
    }

    #[test]
    fn inset_rect_and_stroke_helpers_handle_normal_and_small_rects() {
        let mut list = ListBuilder::new();
        let id = WidgetId::for_test(0);
        let box_rect = rect_px(40, 20);
        let canvas = Canvas::new(&mut list, &TOKENS, id, box_rect);
        let mut cx = DrawContext::new(id, &(), box_rect.size(), None, canvas);

        // Inset by FocusRingWidth (2 px) yields 36 x 16 at (2, 2).
        let inset = cx.inset_rect(box_rect, SizeToken::FocusRingWidth).unwrap();
        assert_eq!(inset.origin(), Point::new(px(2), px(2)));
        assert_eq!(inset.size(), Size::new(px(36), px(16)).unwrap());
        // Inset on 4x4 rect by FocusRingWidth (2 px) leaves zero area -> None.
        assert!(
            cx.inset_rect(rect_px(4, 4), SizeToken::FocusRingWidth)
                .is_none()
        );

        // Zero-area rect emits no commands.
        let zero = Rect::new(Point::default(), Size::ZERO);
        cx.stroke_rect(zero, SizeToken::BorderWidth, ColorToken::Border);
        cx.stroke_rounded_rect(
            zero,
            SizeToken::CornerRadius,
            SizeToken::BorderWidth,
            ColorToken::Border,
        );

        // Small rect (w <= stroke_w) falls back to fill rather than degenerate stroke.
        cx.stroke_rect(rect_px(1, 10), SizeToken::BorderWidth, ColorToken::Border);
        cx.stroke_rounded_rect(
            rect_px(2, 10),
            SizeToken::CornerRadius,
            SizeToken::FocusRingWidth,
            ColorToken::FocusRing,
        );

        // Normal rect emits StrokePath (4 lines for stroke_rect, 4 cubic arcs for rounded).
        cx.stroke_rect(box_rect, SizeToken::BorderWidth, ColorToken::Border);
        cx.stroke_rounded_rect(
            box_rect,
            SizeToken::CornerRadius,
            SizeToken::BorderWidth,
            ColorToken::Border,
        );
        cx.canvas.finish().unwrap();

        let dl = list.finish().unwrap();
        // PushClip + FillRect + FillRoundedRect + StrokePath + StrokePath + PopClip
        assert_eq!(dl.commands().len(), 6);
        assert!(matches!(dl.commands()[1], Command::FillRect { .. }));
        assert!(matches!(dl.commands()[2], Command::FillRoundedRect { .. }));
        assert!(matches!(dl.commands()[3], Command::StrokePath { .. }));
        assert!(matches!(dl.commands()[4], Command::StrokePath { .. }));
    }
}
