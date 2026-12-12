//! The basic controls of kosmo's framework: [`Button`], [`FixedBox`],
//! [`Flex`], [`Grid`], [`GroupBox`], [`Label`], [`List`] with its
//! [`ListItem`]s, [`ProgressIndicator`], [`ScrollView`], [`Separator`] and
//! [`Stack`].
//!
//! Each control is a value that an application's view gives, built with a
//! constructor and builder methods, and implements `kosmo_ui::Control` for
//! every application. An application has one control type, so it puts
//! these controls into its own control enum, whose presentation state is
//! this crate's [`State`], and delegates the entries to them, as the
//! example below does. The controls use only the layout, accessibility and
//! drawing entries, and the scroll view also `Control::scrolled`: they
//! handle no command, bind no key and request no timer, and their
//! presentation state changes only when a round writes back the offset of
//! a scroll view.
//!
//! | Control | Kind | Layout node | Accessibility node |
//! | --- | --- | --- | --- |
//! | [`Button`] | `button` | A padded painted frame over its label | `Role::Button`, named by its label (with disabled state) |
//! | [`FixedBox`] | `fixed-box` | A token-derived fixed-height container over its first child | `Role::GenericContainer`, without a name |
//! | [`Flex`] | `flex` | A main-axis flex container of fixed and weighted children | `Role::GenericContainer`, without a name |
//! | [`Grid`] | `grid` | A weighted multi-column grid of its children | `Role::Grid`, optionally named |
//! | [`GroupBox`] | `group-box` | A titled, bordered painted frame over its children | `Role::Group`, named by its title |
//! | [`Label`] | `label` | A text leaf | `Role::Label`, named by its text |
//! | [`List`] | `list` | A column of its children | `Role::List`, named by its name |
//! | [`ListItem`] | `list-item` | A text leaf in Fira Sans at `FontSize::Body` | `Role::ListItem`, named by its text |
//! | [`ProgressIndicator`] | `progress-indicator` | A horizontal painted band sized by `SizeToken::ProgressHeight` | `Role::ProgressIndicator`, named (with numeric bounds when determinate) |
//! | [`ScrollView`] | `scroll` | A scroll container over its first child | `Role::ScrollView`, named by its name |
//! | [`Separator`] | `separator` | A painted band sized by `SizeToken::SeparatorThickness` | `Role::Splitter`, without a name |
//! | [`Stack`] | `stack` | A row or a column of its children | `Role::GenericContainer`, without a name |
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
//! and the font set of the two bundled fonts through
//! `Round::finish_with`, and the crate's goldens hold the layout tree and
//! the drawing of a scene of each control.

#![forbid(unsafe_code)]

mod button;
mod fixed_box;
mod flex;
mod grid;
mod group_box;
mod label;
mod list;
mod progress;
mod scroll;
mod separator;
mod stack;

pub use button::{Button, ButtonKind};
pub use fixed_box::FixedBox;
pub use flex::Flex;
pub use grid::Grid;
pub use group_box::GroupBox;
pub use label::Label;
pub use list::{List, ListItem};
pub use progress::{ProgressIndicator, ProgressValue};
pub use scroll::ScrollView;
pub use separator::Separator;
pub use stack::Stack;

use kosmo_types::{Fx, Point};
use kosmo_ui::DrawContext;

/// The presentation state of the controls of this crate.
///
/// A scroll view keeps in it the offset that the latest layout pass of a
/// round gave its container, which a round writes back through
/// `Control::scrolled`; the other controls keep nothing in it. The controls
/// share this one type so that an application's control enum, whose
/// presentation state is this type, can delegate every entry to them,
/// the drawing entry with its `DrawContext` included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct State {
    offset: Fx,
}

impl State {
    /// The offset of a scroll view's container along its axis, as the
    /// latest layout pass gave it: the view's request brought into the
    /// range of its content. It is zero before the first layout pass, and
    /// for the other controls.
    pub const fn offset(self) -> Fx {
        self.offset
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
