//! The basic controls of kosmo's framework: [`Button`], [`CommandPalette`],
//! [`Dialog`], [`FixedBox`], [`Flex`], [`Grid`], [`GroupBox`], [`Label`],
//! [`List`] with its [`ListItem`]s, [`Menu`], [`MenuRow`], [`PaletteList`],
//! [`PaletteOption`], [`ProgressIndicator`], [`ScrollView`], [`Separator`],
//! [`Stack`], [`Submenu`], and [`TextInput`].
//!
//! Each control is a value that an application's view gives, built with a
//! constructor and builder methods, and implements `kosmo_ui::Control` for
//! every application. An application has one control type, so it puts
//! these controls into its own control enum, whose presentation state is
//! this crate's [`State`], and delegates the entries to them, as the
//! example below does. [`Menu`], [`Submenu`], [`Dialog`], and [`ScrollView`]
//! also expose binding tables (`MENU_NAV_BINDINGS`, `DIALOG_BINDINGS`, and
//! `SCROLL_BINDINGS`), and [`ScrollView`] handles scroll commands and records
//! clamped offsets through `Control::scrolled`.
//!
//! | Control | Kind | Layout node | Accessibility node |
//! | --- | --- | --- | --- |
//! | [`Button`] | `button` | A padded painted frame over its label | `Role::Button`, named by its label (with disabled state) |
//! | [`CommandPalette`] | `command-palette` | A titled, bordered modal palette container | `Role::Dialog`, modal, named by its title |
//! | [`Dialog`] | `dialog` | A titled, bordered modal frame (`Application` or capability-gated `System`) | `Role::Dialog` (`"application dialog"`) or `Role::AlertDialog` (`"system dialog"`), modal |
//! | [`FixedBox`] | `fixed-box` | A token-derived fixed-height container over its first child | `Role::GenericContainer`, without a name |
//! | [`Flex`] | `flex` | A main-axis flex container of fixed and weighted children | `Role::GenericContainer`, without a name |
//! | [`Grid`] | `grid` | A weighted multi-column grid of its children | `Role::Grid`, optionally named |
//! | [`GroupBox`] | `group-box` | A titled, bordered painted frame over its children | `Role::Group`, named by its title |
//! | [`Label`] | `label` | A text leaf | `Role::Label`, named by its text |
//! | [`List`] | `list` | A column of its children | `Role::List`, named by its name |
//! | [`ListItem`] | `list-item` | A text leaf in Fira Sans at `FontSize::Body` | `Role::ListItem`, named by its text |
//! | [`Menu`] | `menu` | A titled, bordered menu panel | `Role::Menu`, named by its title |
//! | [`MenuRow`] | `menu-row` | A padded painted menu-item frame with highlight chrome | `Role::MenuItem` or `Role::MenuItemCheckBox` (with disabled, toggled, popup, and shortcut state, and described by the reason of a disabled row) |
//! | [`PaletteList`] | `palette-list` | A column of matched [`PaletteOption`] rows | `Role::ListBox`, named by its title |
//! | [`PaletteOption`] | `palette-option` | A padded painted command row with highlight chrome | `Role::ListBoxOption` (with selected, disabled, toggled, and shortcut state, and described by the reason of a disabled option) |
//! | [`ProgressIndicator`] | `progress-indicator` | A horizontal painted band sized by `SizeToken::ProgressHeight` | `Role::ProgressIndicator`, named (with numeric bounds when determinate) |
//! | [`ScrollView`] | `scroll` | A scroll container over its first child | `Role::ScrollView`, named by its name |
//! | [`Separator`] | `separator` | A painted band sized by `SizeToken::SeparatorThickness` | `Role::Splitter`, without a name |
//! | [`Stack`] | `stack` | A row or a column of its children | `Role::GenericContainer`, without a name |
//! | [`Submenu`] | `submenu` | A single-level cascading submenu panel | `Role::Menu`, named by its title |
//! | [`TextInput`] | `text-input` | A width-filling single-line padded frame with caret, selection, and horizontal scroll clipping | `Role::TextInput` with synthetic `Role::TextRun` child and `text_selection` |
//!
//! The roles of the label, the scroll view and the stack, and the names of
//! the label and the list item, are the default that the accessibility
//! pass gives their layout nodes; the other parts are written by the
//! controls' accessibility entries. [`Label`] and [`ListItem`] draw their
//! laid-out text in its colour token, while [`Button`], [`GroupBox`],
//! [`ProgressIndicator`] and [`Separator`] draw their token-driven surfaces,
//! borders, fills and headers; the pure layout containers draw nothing
//! themselves, and their children draw themselves.
//!
//! ```
//! use kosmo_controls::{Label, List, ListItem, ScrollView, Stack, State};
//! use kosmo_platform::accesskit;
//! use kosmo_types::{Fx, MonoTime};
//! use kosmo_ui::{
//!     App, Axis, Control, DrawContext, Input, JobPort, Key, Kind, Message, Node, Out, Runtime,
//!     Space, View,
//! };
//!
//! // A port that takes no request.
//! struct NoJobs;
//! impl JobPort for NoJobs {
//!     type Request = ();
//!     type Submission = ();
//!     type Rejection = ();
//!     type CancelAnswer = ();
//!     type Report = ();
//!     fn submit(&mut self, _: ()) -> Result<(), ()> { Err(()) }
//!     fn cancel(&mut self, _: &()) {}
//!     fn take_reports(&mut self, _: &mut Vec<()>) -> usize { 0 }
//! }
//!
//! // The application's controls, which delegate every entry.
//! #[derive(Clone)]
//! enum Part {
//!     Label(Label),
//!     List(List),
//!     Item(ListItem),
//!     Scroll(ScrollView),
//!     Stack(Stack),
//! }
//!
//! macro_rules! each {
//!     ($part:expr, $control:ident => $call:expr) => {
//!         match $part {
//!             Part::Label($control) => $call,
//!             Part::List($control) => $call,
//!             Part::Item($control) => $call,
//!             Part::Scroll($control) => $call,
//!             Part::Stack($control) => $call,
//!         }
//!     };
//! }
//!
//! impl Control<History> for Part {
//!     type State = State;
//!     fn kind(&self) -> Kind {
//!         each!(self, c => Control::<History>::kind(c))
//!     }
//!     fn layout(&self, state: &State) -> Node<'_> {
//!         each!(self, c => Control::<History>::layout(c, state))
//!     }
//!     fn scrolled(&self, offset: Fx, state: &mut State) {
//!         each!(self, c => Control::<History>::scrolled(c, offset, state))
//!     }
//!     fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
//!         each!(self, c => Control::<History>::accessibility(c, state, node))
//!     }
//!     fn draw(&self, cx: &mut DrawContext<'_, State>) {
//!         each!(self, c => Control::<History>::draw(c, cx))
//!     }
//! }
//!
//! // A scroll view over a title and the list of past results.
//! struct History {
//!     entries: Vec<String>,
//! }
//! impl App for History {
//!     type Message = ();
//!     type Control = Part;
//!     type Port = NoJobs;
//!     fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}
//!     fn view(&self) -> View<Part> {
//!         let mut list = View::new(Key::new(1), Part::List(List::new("History").spacing(Space::S)));
//!         for (key, entry) in (0..).zip(&self.entries) {
//!             list.push(View::new(Key::new(key), Part::Item(ListItem::new(entry.as_str()))));
//!         }
//!         let column = View::new(Key::new(0), Part::Stack(Stack::column().spacing(Space::M)))
//!             .child(View::new(Key::new(0), Part::Label(Label::new("Results"))))
//!             .child(list);
//!         let scroll = ScrollView::new(Axis::Y, "History").request(Fx::from_units(1920));
//!         View::new(Key::new(0), Part::Scroll(scroll)).child(column)
//!     }
//! }
//!
//! let mut app = History { entries: vec!["1+2 = 3".to_string(), "2*3 = 6".to_string()] };
//! let mut runtime = Runtime::new();
//! runtime.round(&mut app, Input::new(MonoTime::ZERO)).finish(&app);
//! // The scroll view, the stack, the label, the list and its two items.
//! assert_eq!(runtime.tree().len(), 6);
//! ```
//!
//! Rounds lay these controls out and draw them like any other: a test
//! lays a scene out and draws it with the table of design tokens `TOKENS`
//! and the font set of the bundled fonts through
//! `Round::finish_with`, and the crate's goldens hold the layout tree and
//! the drawing of a scene of each control.

#![forbid(unsafe_code)]

mod button;
mod command_palette;
mod dialog;
mod fixed_box;
mod flex;
mod grid;
mod group_box;
mod label;
mod list;
mod menu;
mod progress;
mod scroll;
mod separator;
mod stack;
mod text_input;

pub use button::{Button, ButtonKind};
pub use command_palette::{CommandPalette, PaletteList, PaletteOption};
pub use dialog::{Dialog, DialogKind};
pub use fixed_box::FixedBox;
pub use flex::Flex;
pub use grid::Grid;
pub use group_box::GroupBox;
pub use label::Label;
pub use list::{List, ListItem};
pub use menu::{Menu, MenuRow, Submenu};
pub use progress::{ProgressIndicator, ProgressValue};
pub use scroll::{ScrollStep, ScrollView};
pub use separator::Separator;
pub use stack::Stack;
pub use text_input::{CARET_BLINK_PERIOD_NS, TextEdit, TextInput, TextInputMetrics};

use kosmo_types::{Fx, Point};
use kosmo_ui::{ColorToken, DrawContext, FontSize, ListPlace};

/// Where a control aims whose cursor moves up and down: it stays as close as it
/// can to the place across the line at which it started, also behind a line that
/// ends before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Goal {
    /// How far to the right that place is, in the coordinates of what the
    /// control shows.
    pub x: Fx,
    /// Where the cursor went with this goal, in numbers that the control
    /// chooses. The goal holds while the cursor is still there.
    pub at: [u64; 3],
}

/// What a control keeps that is a [scroll list](kosmo_ui::ScrollList).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ListState {
    /// Where the latest layout pass put the children of the list.
    pub place: ListPlace,
    /// The number of the last scroll step that is in this place, or `None`
    /// before the first layout pass.
    pub last_step: Option<u64>,
}

/// The presentation state of the controls of this crate.
///
/// A scroll view keeps in it the offset that the latest layout pass of a
/// round gave its container, which a round writes back through
/// `Control::scrolled`, and the controls that take input keep what their next
/// key or their next frame needs; the others keep nothing in it. The controls
/// share this one type so that an application's control enum, whose
/// presentation state is this type, can delegate every entry to them,
/// the drawing entry with its `DrawContext` included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct State {
    offset: Fx,
    viewport: Fx,
    range: Fx,
    requested: Option<Fx>,
    view_request: Fx,
    applied_scroll_seq: Option<u64>,
    activations: u32,
    dismissals: u32,
    caret_hidden: bool,
    blink_suppressed: bool,
    blink_gen: u64,
    goal: Option<Goal>,
    list: ListState,
}

impl State {
    /// The offset of a scroll view's container along its axis, as the
    /// latest layout pass gave it: the view's request brought into the
    /// range of its content. It is zero before the first layout pass, and
    /// for the other controls.
    pub const fn offset(self) -> Fx {
        self.offset
    }

    /// The laid-out main-axis viewport extent of a scroll view, or zero before
    /// the first layout pass and for other controls.
    pub const fn viewport(self) -> Fx {
        self.viewport
    }

    /// The laid-out maximum scroll offset `(content - viewport).max(0)` of a
    /// scroll view, or zero before the first layout pass and for other
    /// controls.
    pub const fn range(self) -> Fx {
        self.range
    }

    /// Number of keyboard activations recorded on a [`Button`] control.
    pub const fn activations(self) -> u32 {
        self.activations
    }

    /// Number of overlay/dialog dismissals recorded on a [`Dialog`] control.
    pub const fn dismissals(self) -> u32 {
        self.dismissals
    }

    /// Where a cursor that moves up and down aims, as
    /// [`set_goal`](State::set_goal) wrote it last.
    pub const fn goal(self) -> Option<Goal> {
        self.goal
    }

    /// Keeps `goal` for the next key that moves the cursor up or down, or
    /// forgets the one that is there.
    pub const fn set_goal(&mut self, goal: Option<Goal>) {
        self.goal = goal;
    }

    /// What a scroll list keeps, as [`set_list`](State::set_list) wrote it last.
    pub const fn list(self) -> ListState {
        self.list
    }

    /// Keeps `list` for the next layout of a scroll list.
    pub const fn set_list(&mut self, list: ListState) {
        self.list = list;
    }

    /// Pending scroll request written by [`ScrollView`] command handling
    /// before or after layout clamping, if any.
    pub(crate) const fn requested(self) -> Option<Fx> {
        self.requested
    }

    /// The view-provided scroll request observed when [`State::requested`] was
    /// last written.
    pub(crate) const fn view_request(self) -> Fx {
        self.view_request
    }

    /// Last programmatic scroll step sequence adopted by [`ScrollView`], or
    /// `None` before the first layout pass of this presentation state.
    pub(crate) const fn applied_scroll_seq(self) -> Option<u64> {
        self.applied_scroll_seq
    }

    /// Updates the pending scroll request and records `view_request`.
    pub(crate) fn set_requested(&mut self, request: Option<Fx>, view_request: Fx) {
        self.requested = request;
        self.view_request = view_request;
    }

    /// Records the latest adopted programmatic scroll step sequence.
    pub(crate) fn set_applied_scroll_seq(&mut self, seq: u64) {
        self.applied_scroll_seq = Some(seq);
    }

    /// Increments the activation counter for a [`Button`].
    pub(crate) fn record_activation(&mut self) {
        self.activations = self.activations.saturating_add(1);
    }

    /// Whether a focused [`TextInput`] currently hides its caret during the
    /// off phase of a blink cycle (or after losing focus).
    pub const fn caret_hidden(self) -> bool {
        self.caret_hidden
    }

    /// Whether a [`TextInput`] blink lifecycle has been armed or disarmed at
    /// least once by focus notifications.
    pub(crate) const fn blink_active(self) -> bool {
        self.blink_gen != 0
    }

    /// Immediately makes the caret visible when a focused [`TextInput`]
    /// receives a local text-editing command.
    pub(crate) fn wake_caret_on_edit(&mut self) {
        self.caret_hidden = false;
    }

    /// Arms caret blink on focus gain, showing the caret and returning the new
    /// timer generation tag.
    pub(crate) fn arm_caret_blink(&mut self) -> u64 {
        self.blink_suppressed = false;
        self.caret_hidden = false;
        self.blink_gen = self.blink_gen.wrapping_add(1);
        self.blink_gen
    }

    /// Disarms caret blink on focus loss, hiding the caret immediately and
    /// invalidating any queued blink timer.
    pub(crate) fn disarm_caret_blink(&mut self) {
        self.blink_suppressed = true;
        self.caret_hidden = true;
        self.blink_gen = self.blink_gen.wrapping_add(1);
    }

    /// Returns whether a fired timer `label` matches the live caret blink cycle.
    pub(crate) const fn matches_caret_blink(self, label: u64) -> bool {
        !self.blink_suppressed && self.blink_gen != 0 && label == self.blink_gen
    }

    /// Toggles caret visibility for a live blink tick and returns the next
    /// timer generation tag.
    pub(crate) fn toggle_caret_blink(&mut self) -> u64 {
        self.caret_hidden = !self.caret_hidden;
        self.blink_gen = self.blink_gen.wrapping_add(1);
        self.blink_gen
    }

    /// Increments the dismissal counter for a [`Dialog`].
    pub(crate) fn record_dismissal(&mut self) {
        self.dismissals = self.dismissals.saturating_add(1);
    }
}

/// Draws the text of a text leaf, as the layout pass laid it out, in its
/// colour token. A control that is not a text leaf has no text and draws
/// nothing.
fn draw_text(cx: &mut DrawContext<'_, State>) {
    let Some(text) = cx.text() else {
        return;
    };
    let color = cx.color(text.color);
    // The run starts at the box's origin, which moves no glyph, so its
    // positions stay those that the layout pass gave the paragraph and the
    // run cannot fail.
    if let Ok(run) = text.paragraph.run(Point::default(), color) {
        cx.draw(run);
    }
}

/// The reason that a row for a command shows, of the `reason` that it holds:
/// a row that is not disabled shows none.
fn shown_reason(disabled: bool, reason: Option<&str>) -> Option<&str> {
    reason.filter(|_| disabled)
}

/// The label of the reason that a row for a command shows. It has one colour,
/// also in the highlighted row, because a disabled row is never filled with
/// `ColorToken::Accent`.
fn reason_label(disabled: bool, reason: Option<&str>) -> Option<Label> {
    let reason = shown_reason(disabled, reason)?;
    #[cfg(feature = "call-probes")]
    kosmo_testkit::probe!("kosmo-controls::command_reason");
    Some(
        Label::new(reason)
            .size(FontSize::Small)
            .color(ColorToken::TextSecondary),
    )
}
