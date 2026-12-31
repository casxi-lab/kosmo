//! The math controls of kosmo's framework, on the editing structure, the
//! versions and the display model of `kosmo-math-model` and the control
//! interface of `kosmo-ui`: the formula editing control [`Formula`] with the
//! messages [`Edit`] of its editing operations, the result view [`ResultView`]
//! and the read-only formula control [`MathView`]. They set formulas in two
//! dimensions with the engine `kosmo-math-layout`.
//!
//! The formula editing control shows the line that the application's model
//! holds, an `EditBuffer`, with its holes, its cursor and its selection, and
//! turns the [commands of keys](Formula#keys) into messages of editing
//! operations, keeping no copy of the line: the application applies each
//! [`Edit`] to its line in `update`, and the next view gives the control the
//! edited line. The result view shows the display value that a region's
//! result slot gives: nothing for an empty slot, or the current or the stale
//! result, with its condition and its assumptions, in the colour token of its
//! kind. It sets them in two dimensions behind the heads of their lines, and
//! what it cannot set is text, bounded by [`MAX_VIEW_BYTES`] and escaped.
//! One part of a result can be selected, such as a denominator: a
//! [`ResultReading`] holds which one, and [`ResultView::step`] says where a key
//! goes from there.
//! Below an error that [`explanation_of`] explains it can show the
//! explanation in the language of the interface. It takes only that value, so
//! it reads neither the line nor the region's versions. The read-only formula
//! control shows a presentation tree. [`note_of`] says how many terms,
//! factors, digits or levels a long formula leaves out.
//!
//! The user chooses with [`DisplaySettings`] how a result that is a number is
//! written, such as a decimal of six digits, and a [`SettingsLine`] says what is
//! chosen. The settings change what is drawn and read out, and neither the result nor
//! what is copied. A rounded number stands after ≈, and [`say_rounded`] says so in
//! text.
//!
//! An [`InsertPanel`] offers the templates, or the functions, the constants and
//! the operations of kalyx from the static tables [`FUNCTIONS`], [`CONSTANTS`]
//! and [`OPERATIONS`]. It filters them as a query is typed and says what of them
//! is chosen; [`Edit::Insert`] then puts it into the line. It is no control: its
//! view is made of those of `kosmo-controls`.
//!
//! Like these basic controls, [`Formula`], [`ResultView`] and [`MathView`]
//! implement `kosmo_ui::Control` for every application with the presentation
//! state `kosmo_controls::State`, so an application puts them and the basic
//! controls into one control enum, as the example below does with the formula
//! editing control.
//!
//! ```
//! use kosmo_controls::{Label, Stack, State};
//! use kosmo_math_controls::{Edit, Formula};
//! use kosmo_math_model::{EditBuffer, Start, Writing, linear_text};
//! use kosmo_platform::{PixelSize, accesskit};
//! use kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};
//! use kosmo_types::{
//!     Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
//! };
//! use kosmo_ui::{
//!     App, Binding, Command, Context, Control, DrawContext, Event, Handling, Input, JobPort, Key,
//!     Kind, LayoutInput, Message, Node, Out, Phase, Runtime, Stamp, SurfaceId, TOKENS, View,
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
//!     Stack(Stack),
//!     Label(Label),
//!     Formula(Formula<Edit>),
//! }
//!
//! macro_rules! each {
//!     ($part:expr, $control:ident => $call:expr) => {
//!         match $part {
//!             Part::Stack($control) => $call,
//!             Part::Label($control) => $call,
//!             Part::Formula($control) => $call,
//!         }
//!     };
//! }
//!
//! impl Control<Calc> for Part {
//!     type State = State;
//!     fn kind(&self) -> Kind {
//!         each!(self, c => Control::<Calc>::kind(c))
//!     }
//!     // The formula has keys of its own: `Up` and `Down` move in it.
//!     fn bindings(&self) -> &'static [Binding] {
//!         each!(self, c => Control::<Calc>::bindings(c))
//!     }
//!     fn handle(&self, phase: Phase, command: &Command, cx: &mut Context<'_, Calc, State>) -> Handling {
//!         each!(self, c => Control::<Calc>::handle(c, phase, command, cx))
//!     }
//!     fn layout(&self, state: &State) -> Node<'_> {
//!         each!(self, c => Control::<Calc>::layout(c, state))
//!     }
//!     fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
//!         each!(self, c => Control::<Calc>::accessibility(c, state, node))
//!     }
//!     fn draw(&self, cx: &mut DrawContext<'_, State>) {
//!         each!(self, c => Control::<Calc>::draw(c, cx))
//!     }
//! }
//!
//! // The model holds the line; the control shows it and sends its edits.
//! struct Calc {
//!     line: EditBuffer,
//! }
//! impl App for Calc {
//!     type Message = Edit;
//!     type Control = Part;
//!     type Port = NoJobs;
//!     fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
//!         if let Message::Own(edit) = message {
//!             // A rejected edit changes nothing.
//!             let _ = edit.apply(&mut self.line);
//!         }
//!     }
//!     fn view(&self) -> View<Part> {
//!         let formula = Formula::new("Input", &self.line, Start::Input, |edit| edit);
//!         View::new(Key::new(0), Part::Stack(Stack::row()))
//!             .child(View::new(Key::new(0), Part::Label(Label::new("x ="))))
//!             .child(View::new(Key::new(1), Part::Formula(formula)).focused())
//!             .region()
//!     }
//! }
//!
//! let mut app = Calc { line: EditBuffer::new() };
//! let mut runtime = Runtime::new();
//! let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
//! let size = PixelSize::new(200, 100).unwrap();
//! let surface = SurfaceId::new(1);
//! let mut round = |app: &mut Calc, input| {
//!     let layout = LayoutInput::new(&mut fonts, 0, TOKENS).surface(surface, size);
//!     runtime.round(app, input).finish_with(app, layout);
//! };
//! round(&mut app, Input::new(MonoTime::ZERO));
//!
//! // The surface gains focus, and `1/2` is typed, which is a fraction. `Up` goes
//! // from the denominator to the numerator, where a `3` is typed.
//! let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
//! let mut events = vec![Event::FocusIn { surface, stamp }];
//! for meaning in [
//!     KeyMeaning::Char('1'),
//!     KeyMeaning::Char('/'),
//!     KeyMeaning::Char('2'),
//!     KeyMeaning::Named(NamedKey::UP),
//!     KeyMeaning::Char('3'),
//! ] {
//!     let event = KeyEvent {
//!         usage: HidUsage::new(0x07, 0x1e),
//!         meaning,
//!         mods: ModSet::EMPTY,
//!         action: KeyAction::Press,
//!         time: MonoTime::ZERO,
//!         synthetic: false,
//!     };
//!     let mut input = Input::new(MonoTime::ZERO);
//!     input.events = std::mem::take(&mut events);
//!     input.events.push(Event::Key { surface, stamp, event });
//!     round(&mut app, input);
//! }
//! assert_eq!(app.line.items().len(), 1);
//! let line = app.line.snapshot();
//! let text = linear_text(&line.content(), Start::Input, Writing::Shown);
//! assert_eq!(text.text(), "13/2");
//! ```
//!
//! Rounds lay the controls out and draw them like any other. With the feature
//! `call-probes`, off by default and turned on only from the command line,
//! controls also record call probes of `kosmo-testkit` and report laid-out math
//! node counts through `MeasureContext::count_parts`. The crate depends on
//! neither the job layer `kosmo-jobs` nor kalyx, not even through other crates,
//! which the layout step of `cargo xtask check` checks.

#![forbid(unsafe_code)]

mod catalog;
mod formula;
mod hint;
mod math_view;
mod metrics;
mod omissions;
mod panel;
mod reading;
mod result;
mod settings;

pub use catalog::{CONSTANTS, Constant, FUNCTIONS, Function, OPERATIONS, Operation, Presence};
pub use formula::{
    Edit, Formula, MAX_INPUT_COMMANDS, MAX_INPUT_ITEMS, MAX_INPUT_NODES, explanation_of_invalid,
};
pub use hint::argument_hint;
pub use math_view::{DrawBounds, MAX_MATH_COMMANDS, MAX_MATH_ITEMS, MAX_MATH_NODES, MathView};
pub use omissions::{OmissionStep, note_of};
pub use panel::{
    InsertPanel, PanelAction, PanelChoice, PanelEntry, PanelOutcome, PanelPart,
    message_of_rejection,
};
pub use reading::{ReadingPlace, ReadingStep, ResultReading};
pub use result::{Exact, MAX_VIEW_BYTES, ResultView, explanation_of};
pub use settings::{DisplaySettings, SettingsLine, item_in, say_rounded};
