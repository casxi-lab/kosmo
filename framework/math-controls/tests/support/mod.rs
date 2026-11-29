//! The application of the integration tests: a model that holds one line,
//! an `EditBuffer`, and a view whose focused control is the formula
//! editing control over it, to which the application's control enum
//! delegates every entry. `update` applies each edit that the control
//! outputs to the line and keeps it with its outcome. The module also
//! builds lines directly, runs rounds that lay a surface out and draw it
//! with the table of design tokens and the font set of the two bundled
//! fonts, and gives key events. The module `script` runs the event
//! scripts, and the module `golden` holds the pixel goldens.

#![allow(dead_code, reason = "each test file uses part of the support")]

pub mod golden;
pub mod script;

use kosmo_controls::State;
use kosmo_math_controls::{Edit, Formula};
use kosmo_math_model::{EditBuffer, Item, Rejected};
use kosmo_platform::{PixelSize, accesskit};
use kosmo_text::FontSet;
use kosmo_types::{Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime};
use kosmo_ui::{
    App, CANCEL_JOB, Command, CommandId, Context, Control, DrawContext, EVALUATE_SELECTION, Event,
    Handling, Input, JobPort, Key, Kind, LayoutInput, Message, Node, Out, Output, Phase, Runtime,
    Stamp, SurfaceId, TOKENS, View, WidgetId,
};

/// The result of a helper; the error says what went wrong.
pub type Checked<T = ()> = Result<T, String>;

/// `error` as the error of a helper.
pub fn failed(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

/// The bytes of Fira Sans from the asset directory of `kosmo-text`.
pub const SANS_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firasans/FiraSans-Regular.ttf");

/// The bytes of Fira Mono from the asset directory of `kosmo-text`.
pub const MONO_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamono/FiraMono-Regular.ttf");

/// A font set of the two bundled fonts.
pub fn font_set() -> Checked<FontSet> {
    FontSet::new(SANS_BYTES, MONO_BYTES).map_err(failed)
}

/// The surface of the rounds.
pub const SURFACE: SurfaceId = SurfaceId::new(1);

/// The width of the surface of the rounds, in pixels.
pub const WIDTH: u32 = 160;

/// The height of the surface of the rounds, in pixels.
pub const HEIGHT: u32 = 24;

/// A message of the application: an edit that the formula editing control
/// output, or a command that no control handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    Edit(Edit),
    Command(CommandId),
}

/// A control of the application: the formula editing control.
#[derive(Clone, Debug)]
pub enum Part {
    Formula(Formula<Msg>),
}

/// Evaluates `$call` with the control that `$part` holds bound to
/// `$control`.
macro_rules! each {
    ($part:expr, $control:ident => $call:expr) => {
        match $part {
            Part::Formula($control) => $call,
        }
    };
}

impl Control<Calc> for Part {
    type State = State;

    fn kind(&self) -> Kind {
        each!(self, control => Control::<Calc>::kind(control))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, Calc, State>,
    ) -> Handling {
        each!(self, control => Control::<Calc>::handle(control, phase, command, cx))
    }

    fn layout(&self, state: &State) -> Node<'_> {
        each!(self, control => Control::<Calc>::layout(control, state))
    }

    fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
        each!(self, control => Control::<Calc>::accessibility(control, state, node))
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        each!(self, control => Control::<Calc>::draw(control, cx))
    }
}

/// A port that takes no request: the application submits no job.
pub struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Err(())
    }

    fn cancel(&mut self, _: &()) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

/// The application: the line, the edits that `update` applied to it with
/// their outcomes, and the commands that reached the application.
#[derive(Debug, Default)]
pub struct Calc {
    pub line: EditBuffer,
    pub edits: Vec<(Edit, Result<(), Rejected>)>,
    pub commands: Vec<CommandId>,
}

impl Calc {
    /// The application over `line`, which nothing has edited yet.
    pub fn over(line: EditBuffer) -> Calc {
        Calc {
            line,
            ..Calc::default()
        }
    }

    /// The edits that `update` applied, without their outcomes.
    pub fn edits(&self) -> Vec<Edit> {
        self.edits.iter().map(|(edit, _)| *edit).collect()
    }
}

impl App for Calc {
    type Message = Msg;
    type Control = Part;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        match message {
            Message::Own(Msg::Edit(edit)) => {
                let outcome = edit.apply(&mut self.line);
                self.edits.push((edit, outcome));
            }
            Message::Own(Msg::Command(id)) => self.commands.push(id),
            _ => {}
        }
    }

    fn view(&self) -> View<Part> {
        let formula = Formula::new("Input", &self.line, Msg::Edit);
        View::new(Key::new(0), Part::Formula(formula))
            .focused()
            .region()
    }

    fn command(&self, command: &Command) -> Option<Msg> {
        [EVALUATE_SELECTION, CANCEL_JOB]
            .contains(&command.id)
            .then_some(Msg::Command(command.id))
    }
}

/// The line of `text` typed one character at a time, each with
/// `EditBuffer::insert_char`, so the source version is the number of
/// characters.
pub fn typed(text: &str) -> Checked<EditBuffer> {
    let mut line = EditBuffer::new();
    for c in text.chars() {
        line.insert_char(c).map_err(failed)?;
    }
    Ok(line)
}

/// The characters of `items`, with U+FFFD for an item without one.
pub fn text_of(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| match item {
            Item::Char(c) => *c,
            _ => '\u{fffd}',
        })
        .collect()
}

/// The stamp of the focus of the rounds.
pub fn stamp() -> Stamp {
    Stamp::new(Epoch::new(1), FocusGen::new(1))
}

/// The surface gains focus.
pub fn focus_in() -> Event {
    Event::FocusIn {
        surface: SURFACE,
        stamp: stamp(),
    }
}

/// The key event of `meaning` with the HID modifier bits `mods` and
/// `action`, delivered for the surface with the focus of the rounds.
pub fn key(meaning: KeyMeaning, mods: u16, action: KeyAction) -> Event {
    Event::Key {
        surface: SURFACE,
        stamp: stamp(),
        event: KeyEvent {
            usage: HidUsage::new(0x07, 0x04),
            meaning,
            mods: ModSet::from_bits(mods),
            action,
            time: MonoTime::ZERO,
            synthetic: false,
        },
    }
}

/// A press of `meaning` without modifiers.
pub fn press(meaning: KeyMeaning) -> Event {
    key(meaning, 0, KeyAction::Press)
}

/// A runtime after its rounds, with the application and the size of the
/// surface in pixels.
pub struct Ran {
    pub runtime: Runtime<Calc>,
    pub app: Calc,
    pub width: u32,
    pub height: u32,
}

impl Ran {
    /// The first round of a new runtime over `app`, with the surface's
    /// focus, which lays the surface of [`WIDTH`] × [`HEIGHT`] pixels out
    /// with `fonts` and draws it, and the round's output.
    pub fn first(app: Calc, fonts: &mut FontSet) -> Checked<(Ran, Output)> {
        Ran::first_on(app, WIDTH, HEIGHT, fonts)
    }

    /// The first round as [`Ran::first`] runs it, on a surface of `width`
    /// × `height` pixels.
    pub fn first_on(
        app: Calc,
        width: u32,
        height: u32,
        fonts: &mut FontSet,
    ) -> Checked<(Ran, Output)> {
        let mut ran = Ran {
            runtime: Runtime::new(),
            app,
            width,
            height,
        };
        let output = ran.round(vec![focus_in()], fonts)?;
        Ok((ran, output))
    }

    /// One more round with `events` that lays the surface out and draws
    /// it.
    pub fn round(&mut self, events: Vec<Event>, fonts: &mut FontSet) -> Checked<Output> {
        let size = PixelSize::new(self.width, self.height).ok_or("no surface size")?;
        let layout = LayoutInput::new(fonts, 0, TOKENS).surface(SURFACE, size);
        let mut input = Input::new(MonoTime::ZERO);
        input.events = events;
        Ok(self
            .runtime
            .round(&mut self.app, input)
            .finish_with(&self.app, layout))
    }

    /// The formula editing control, the root of the tree.
    pub fn formula(&self) -> Checked<WidgetId> {
        self.runtime
            .tree()
            .root()
            .ok_or_else(|| "the tree has no root".to_string())
    }
}

/// The lines of the record of `output` about key events.
pub fn keys(output: &Output) -> Vec<String> {
    output
        .record
        .lines()
        .iter()
        .filter(|line| line.starts_with("key "))
        .cloned()
        .collect()
}
