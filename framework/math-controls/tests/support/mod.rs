//! The application of the integration tests: a model that holds one line,
//! an `EditBuffer`, and the result slot of its region, and a view whose
//! focused control is the formula editing control over the line, to which
//! the application's control enum delegates every entry. `update` applies
//! each edit that the control outputs to the line and keeps it with its
//! outcome. The view can show the result view of the slot instead, or
//! both in a column, or the formula editing control with a focused child
//! below it, and it names both controls by the names that the model holds.
//! Or it shows one formula in two dimensions, the read-only formula control
//! at a place of the surface. While a panel of templates or functions is open, the
//! view shows only the panel, and what is chosen goes into the line.
//! The module also builds lines directly, runs rounds that lay a surface
//! out and draw it with the table of design tokens and the font set of the
//! bundled fonts, and gives key events. The module `script` runs the
//! event scripts, the module `results` builds the results that the result
//! view shows, the module `golden` holds the pixel goldens, and the module
//! `formulas` is the 48 formulas that the tests of `kosmo-math-layout` set.

#![allow(dead_code, reason = "each test file uses part of the support")]

pub mod formulas;
pub mod golden;
pub mod results;
pub mod script;

use kosmo_controls::{
    CommandPalette, Flex, Label, PaletteList, PaletteOption, ScrollStep, ScrollView, Stack, State,
    TextInput,
};
use kosmo_math_controls::{
    DisplaySettings, DrawBounds, Edit, Exact, Formula, InsertPanel, MathView, PanelAction,
    PanelChoice, PanelOutcome, PanelPart, ReadingPlace, ReadingStep, ResultReading, ResultView,
    SettingsLine,
};
use kosmo_math_model::display::DisplayItem;
use kosmo_math_model::presentation::PresentationTree;
use kosmo_math_model::version::{Judgement, Versions};
use kosmo_math_model::{EditBuffer, Place, Rejected, Start, TemplateKind, Writing, linear_text};
use kosmo_platform::{PixelSize, accesskit};
use kosmo_render::Command as Drawn;
use kosmo_text::FontSet;
use kosmo_types::{
    Epoch, FocusGen, Fx, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, Point, Rect,
    Size,
};
use kosmo_ui::{
    App, Axis, Binding, CANCEL_JOB, CURSOR_LINE_BINDINGS, Catalog, ColorToken, Command, CommandId,
    Context, Control, DrawContext, EVALUATE_SELECTION, Event, FontSize, Handling, Input, JobPort,
    Key, Kind, LayoutInput, ListPlace, Locale, MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP, Message,
    Node, OPEN_FUNCTIONS, OPEN_TEMPLATES, Out, Output, Phase, ResultSlot, Runtime, Shown, Space,
    Stamp, SurfaceId, TOKENS, Tagged, TextRunA11y, TimerLabel, Tokens, TreeBox, View, WidgetId,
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

/// The bytes of Fira Math from the asset directory of `kosmo-text`.
pub const MATH_BYTES: &[u8] =
    include_bytes!("../../../text/assets/fonts/firamath/FiraMath-Regular.otf");

/// A font set of the bundled fonts.
pub fn font_set() -> Checked<FontSet> {
    FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).map_err(failed)
}

/// The surface of the rounds.
pub const SURFACE: SurfaceId = SurfaceId::new(1);

/// The width of the surface of the rounds, in pixels.
pub const WIDTH: u32 = 160;

/// The height of the surface of the rounds, in pixels.
pub const HEIGHT: u32 = 24;

/// The size of a formula that is one step smaller than the text around it: 72%
/// of the body size, to the nearest 1/64 pixel.
pub const SMALLER: Fx =
    Fx::from_units((2 * 72 * TOKENS.font_size(FontSize::Body).units() + 100) / 200);

/// The operations that the application can choose in the panel of functions.
pub const OPERATIONS_HERE: [&str; 2] = ["eval", "diff"];

/// A message of the application: an edit that the formula editing control
/// output, a part of the result to select, an action in the open panel, or a command
/// that no control handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    Edit(Edit),
    Read(ReadingPlace),
    Panel(PanelAction),
    Command(CommandId),
}

/// A control of the application: the formula editing control, the result
/// view, the read-only formula control, a blank of a size, a scroll view, the
/// row, column or flex container that holds others, or a control of a panel.
#[derive(Clone, Debug)]
pub enum Part {
    Formula(Formula<Msg>),
    Result(ResultView),
    Math(MathView),
    Blank(Blank),
    Scroll(ScrollView),
    Stack(Stack),
    Flex(Flex),
    Palette(CommandPalette),
    Query(TextInput),
    List(PaletteList),
    Option(PaletteOption),
    Label(Label),
    Settings(SettingsLine),
}

impl From<PanelPart> for Part {
    fn from(part: PanelPart) -> Part {
        match part {
            PanelPart::Palette(control) => Part::Palette(control),
            PanelPart::Query(control) => Part::Query(control),
            PanelPart::List(control) => Part::List(control),
            PanelPart::Option(control) => Part::Option(control),
            PanelPart::Label(control) => Part::Label(control),
        }
    }
}

/// Room of this size, which draws nothing.
#[derive(Clone, Copy, Debug)]
pub struct Blank(pub Size);

impl Control<Calc> for Blank {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("blank")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Fixed(self.0)
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}

/// Evaluates `$call` with the control that `$part` holds bound to
/// `$control`.
macro_rules! each {
    ($part:expr, $control:ident => $call:expr) => {
        match $part {
            Part::Formula($control) => $call,
            Part::Result($control) => $call,
            Part::Math($control) => $call,
            Part::Blank($control) => $call,
            Part::Scroll($control) => $call,
            Part::Stack($control) => $call,
            Part::Flex($control) => $call,
            Part::Palette($control) => $call,
            Part::Query($control) => $call,
            Part::List($control) => $call,
            Part::Option($control) => $call,
            Part::Label($control) => $call,
            Part::Settings($control) => $call,
        }
    };
}

impl Control<Calc> for Part {
    type State = State;

    fn kind(&self) -> Kind {
        each!(self, control => Control::<Calc>::kind(control))
    }

    fn bindings(&self) -> &'static [Binding] {
        if let Part::Result(_) = self {
            return CURSOR_LINE_BINDINGS;
        }
        each!(self, control => Control::<Calc>::bindings(control))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, Calc, State>,
    ) -> Handling {
        if let Part::Query(input) = self {
            let message = |edit| Msg::Panel(PanelAction::Query(edit));
            return input.handle_with(phase, command, cx, message);
        }
        if let Part::Palette(_) = self
            && let Some(action) = PanelAction::of(command)
        {
            if action.waits() && cx.is_outdated() {
                cx.defer();
                return Handling::Unhandled;
            }
            cx.message(Msg::Panel(action));
            return Handling::Handled;
        }
        // The arrow keys go through the parts of a focused result.
        if let Part::Result(result) = self
            && phase == Phase::Target
            && let Some(step) = reading_step(command.id)
        {
            if cx.is_outdated() {
                cx.defer();
                return Handling::Unhandled;
            }
            if let Some(place) = result.step(step, cx) {
                cx.message(Msg::Read(place));
            }
            return Handling::Handled;
        }
        each!(self, control => Control::<Calc>::handle(control, phase, command, cx))
    }

    fn accepts_text_input(&self) -> bool {
        each!(self, control => Control::<Calc>::accepts_text_input(control))
    }

    fn receives_focused_notifications(&self) -> bool {
        each!(self, control => Control::<Calc>::receives_focused_notifications(control))
    }

    fn isolates_background_commands(&self) -> bool {
        each!(self, control => Control::<Calc>::isolates_background_commands(control))
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, Calc, State>) {
        each!(self, control => Control::<Calc>::focus(control, holds, cx));
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, Calc, State>) {
        each!(self, control => Control::<Calc>::timer(control, label, cx));
    }

    fn layout(&self, state: &State) -> Node<'_> {
        each!(self, control => Control::<Calc>::layout(control, state))
    }

    fn listed(&self, place: ListPlace, state: &mut State) {
        each!(self, control => Control::<Calc>::listed(control, place, state));
    }

    fn accessibility_text_run(&self, state: &State) -> Option<TextRunA11y> {
        each!(self, control => Control::<Calc>::accessibility_text_run(control, state))
    }

    fn scrolled(&self, offset: Fx, state: &mut State) {
        each!(self, control => Control::<Calc>::scrolled(control, offset, state));
    }

    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut State) {
        each!(self, control => {
            Control::<Calc>::scrolled_metrics(control, offset, viewport, range, state);
        });
    }

    fn reveal(&self, offset: Fx, state: &mut State) {
        each!(self, control => Control::<Calc>::reveal(control, offset, state));
    }

    fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
        each!(self, control => Control::<Calc>::accessibility(control, state, node))
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        each!(self, control => Control::<Calc>::draw(control, cx))
    }
}

/// Where the command `id` goes in a focused result.
fn reading_step(id: CommandId) -> Option<ReadingStep> {
    Some(match id {
        MOVE_DOWN => ReadingStep::Inner,
        MOVE_UP => ReadingStep::Outer,
        MOVE_RIGHT => ReadingStep::Next,
        MOVE_LEFT => ReadingStep::Previous,
        _ => return None,
    })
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

/// What the view of the application shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shows {
    /// The formula editing control alone, focused.
    #[default]
    Formula,
    /// The result view alone.
    Result,
    /// The result view alone in a row, which gives it as much width as it
    /// takes.
    ResultInRow,
    /// The result view in a scroll view up and down with one to the side in
    /// it, which breaks lines at its width, as a window shows a result.
    ResultInScrolls,
    /// The result view in a scroll view that begins this far below the top.
    ResultBelow(Fx),
    /// The result view as a child of a flex column, which makes its box as wide
    /// as what it shows, itself or in a scroll view, which is as wide as it then.
    ResultInFlex { scrolls: bool },
    /// A column of the focused formula editing control and the result view
    /// below it.
    Both,
    /// The formula editing control with a child below it, an empty column,
    /// which is the focused control.
    FocusedChild,
    /// The formula [`Calc::math`] alone at its place.
    Math,
    /// The formula [`Calc::math`] alone in a row, which gives it as much width as
    /// there can be.
    MathInRow,
    /// The formula [`Calc::math`] alone in a column, which gives it the width of
    /// the surface.
    MathInColumn,
    /// The line with the settings alone in a column, as wide as the surface.
    Settings(DisplaySettings),
}

/// A formula in two dimensions with the top left corner of its box at a
/// place of the surface.
#[derive(Clone, Debug)]
pub struct Placed {
    pub tree: PresentationTree,
    pub at: Point,
}

/// The names that the view gives its controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names {
    /// The name of the formula editing control, `Input` by default.
    pub formula: &'static str,
    /// The name of the result view, `Result` by default.
    pub result: &'static str,
}

impl Default for Names {
    fn default() -> Names {
        Names {
            formula: "Input",
            result: "Result",
        }
    }
}

/// The application: the line, the edits that `update` applied to it with
/// their outcomes, the commands that reached the application, the result
/// slot of the line's region with the region's current versions and its
/// latest accepted submission, the formula in two dimensions, what the view
/// shows and the names of its controls, and the open panel.
#[derive(Debug, Default)]
pub struct Calc {
    pub line: EditBuffer,
    /// The start symbol of the line, `Start::Input` without one.
    pub start: Option<Start>,
    /// The place of an error in the line and its text.
    pub error: Option<(Place, &'static str)>,
    pub edits: Vec<(Edit, Result<(), Rejected>)>,
    pub commands: Vec<CommandId>,
    pub results: ResultSlot<DisplayItem, u64>,
    pub current: Versions,
    pub latest: Option<u64>,
    pub math: Option<Placed>,
    /// What the formula may draw when it is one of many.
    pub most: Option<DrawBounds>,
    pub shows: Shows,
    pub names: Names,
    /// What the reader selected and opened in the result.
    pub reading: ResultReading,
    /// Whether the result has the focus, in scroll views.
    pub reads: bool,
    /// The approximate result below the one of the slot.
    pub approximate: Option<DisplayItem>,
    /// Whether the exact result is not there yet.
    pub waits: bool,
    /// The language of the notes in the result.
    pub locale: Locale,
    /// The scroll steps of the view up and down and of the one to the side.
    pub scrolls: [Vec<(u64, ScrollStep)>; 2],
    /// The open panel.
    pub panel: Option<InsertPanel>,
    /// The operation that was chosen last in a panel.
    pub operation: Option<&'static str>,
}

impl Calc {
    /// The application over `line`, which nothing has edited yet.
    pub fn over(line: EditBuffer) -> Calc {
        Calc {
            line,
            ..Calc::default()
        }
    }

    /// The application whose view shows `shows`, over an empty line and a
    /// slot that holds `item`: the result of submission 1, the latest,
    /// delivered while the region's versions were the item's, after which
    /// the region's versions became `current`.
    pub fn with_result(item: DisplayItem, current: Versions, shows: Shows) -> Checked<Calc> {
        let mut app = Calc {
            shows,
            latest: Some(1),
            ..Calc::default()
        };
        let versions = item.versions;
        let result = Tagged {
            value: item,
            versions,
            submission: 1,
        };
        let delivered = app.results.deliver(result, versions, app.latest.as_ref());
        if delivered.judgement != Judgement::Current {
            return Err(format!("not delivered as current: {delivered:?}"));
        }
        app.current = current;
        Ok(app)
    }

    /// The application whose view shows the formula `tree` at `at`.
    pub fn with_math(tree: PresentationTree, at: Point) -> Calc {
        Calc {
            math: Some(Placed { tree, at }),
            shows: Shows::Math,
            ..Calc::default()
        }
    }

    /// The control that shows the formula of `math`.
    fn formula_view(&self, math: &Placed) -> MathView {
        match self.most {
            Some(most) => {
                let tree = math.tree.clone();
                let name = tree.linear_text();
                MathView::within(tree, name, self.locale, most)
            }
            None => MathView::new(math.tree.clone()),
        }
    }

    /// Opens the panel of the command `id` over the line.
    fn open(&mut self, id: CommandId) {
        let line = Some(&self.line);
        let panel = match id {
            OPEN_TEMPLATES => InsertPanel::templates(self.locale, line),
            _ => InsertPanel::functions(self.locale, line, &OPERATIONS_HERE),
        };
        self.panel = panel.ok();
    }

    /// Does `action` in the open panel, and what is chosen there.
    fn act(&mut self, action: PanelAction) {
        let panel = self.panel.as_mut();
        let Some(outcome) = panel.and_then(|panel| panel.apply(action, MonoTime::ZERO)) else {
            return;
        };
        self.panel = None;
        match outcome {
            PanelOutcome::Chosen(PanelChoice::Insert(insertion)) => {
                let edit = Edit::Insert(insertion);
                self.edits.push((edit, edit.apply(&mut self.line)));
            }
            PanelOutcome::Chosen(PanelChoice::Operation(name)) => self.operation = Some(name),
            PanelOutcome::Closed => {}
        }
    }

    /// Tells the open panel where its list was laid out.
    pub fn tell_panel(&mut self, list: Option<(PaletteList, ListPlace)>) {
        if let (Some(panel), Some((list, place))) = (self.panel.as_mut(), list) {
            panel.laid_out(&list, &place);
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
            Message::Own(Msg::Read(place)) => self.reading.select(place),
            Message::Own(Msg::Panel(action)) => self.act(action),
            Message::Own(Msg::Command(id @ (OPEN_TEMPLATES | OPEN_FUNCTIONS))) => self.open(id),
            Message::Own(Msg::Command(id)) => self.commands.push(id),
            _ => {}
        }
    }

    fn view(&self) -> View<Part> {
        if let Some(panel) = &self.panel {
            return panel.view(Part::from);
        }
        let unfocused = || {
            let start = self.start.unwrap_or(Start::Input);
            let formula = Formula::new(self.names.formula, &self.line, start, Msg::Edit);
            let formula = formula.described(|id| id.key().to_string());
            let formula = match self.error {
                Some((place, text)) => formula.with_error(place, text),
                None => formula,
            };
            View::new(Key::new(0), Part::Formula(formula))
        };
        let formula = || unfocused().focused();
        let result = || {
            let shown = self.results.shown(self.current, self.latest.as_ref());
            let name = self.names.result;
            let view = match (&self.approximate, self.waits) {
                (None, false) => ResultView::reading(name, shown, &self.reading, self.locale),
                (None, true) => ResultView::waiting(name, self.current),
                (Some(near), waits) => {
                    let exact = match waits {
                        true => Exact::Waiting(self.current),
                        false => Exact::Shown(shown),
                    };
                    let near = Shown::Current(near);
                    ResultView::with_approximate(name, exact, near, &self.reading, self.locale)
                }
            };
            let view = View::new(Key::new(1), Part::Result(view));
            if self.reads { view.focused() } else { view }
        };
        match self.shows {
            Shows::Formula => formula().region(),
            Shows::Result => result().region(),
            Shows::ResultInRow => View::new(Key::new(0), Part::Stack(Stack::row()))
                .child(result())
                .region(),
            Shows::ResultInScrolls => {
                let [below, aside] = &self.scrolls;
                let scroll = |axis, name, steps: &[_]| {
                    ScrollView::new(axis, name).steps(steps.iter().copied())
                };
                let below = scroll(Axis::Y, "Result scroll", below);
                let aside = scroll(Axis::X, "To the side", aside).wrapping();
                View::new(Key::new(0), Part::Scroll(below))
                    .child(View::new(Key::new(0), Part::Scroll(aside)).child(result()))
                    .region()
            }
            Shows::ResultBelow(above) => {
                let above = Size::new(Fx::ZERO, above).unwrap_or(Size::ZERO);
                let scroll = ScrollView::new(Axis::Y, "Result scroll");
                View::new(Key::new(0), Part::Stack(Stack::column()))
                    .child(View::new(Key::new(0), Part::Blank(Blank(above))))
                    .child(View::new(Key::new(1), Part::Scroll(scroll)).child(result()))
                    .region()
            }
            Shows::ResultInFlex { scrolls } => {
                let scroll = Part::Scroll(ScrollView::new(Axis::Y, "Result scroll"));
                let child = match scrolls {
                    true => View::new(Key::new(0), scroll).child(result()),
                    false => result(),
                };
                View::new(Key::new(0), Part::Flex(Flex::column()))
                    .child(child)
                    .region()
            }
            Shows::Both => View::new(Key::new(0), Part::Stack(Stack::column()))
                .child(formula())
                .child(result())
                .region(),
            Shows::FocusedChild => unfocused()
                .child(View::new(Key::new(1), Part::Stack(Stack::column())).focused())
                .region(),
            Shows::Settings(settings) => {
                let catalog = Catalog::builtin(self.locale).ok();
                let line = catalog.map(|catalog| SettingsLine::new(settings, &catalog));
                line.map(|line| View::new(Key::new(0), Part::Settings(line)))
                    .into_iter()
                    .fold(
                        View::new(Key::new(0), Part::Stack(Stack::column())),
                        View::child,
                    )
                    .region()
            }
            Shows::Math => {
                let math = self.math.as_ref();
                math.map_or_else(unfocused, |math| placed(math, self.formula_view(math)))
                    .region()
            }
            Shows::MathInRow | Shows::MathInColumn => {
                let stack = match self.shows {
                    Shows::MathInRow => Stack::row(),
                    _ => Stack::column(),
                };
                let formula = self.math.iter().map(|math| self.formula_view(math));
                formula
                    .map(|formula| View::new(Key::new(0), Part::Math(formula)))
                    .fold(View::new(Key::new(0), Part::Stack(stack)), View::child)
                    .region()
            }
        }
    }

    fn command(&self, command: &Command) -> Option<Msg> {
        [
            EVALUATE_SELECTION,
            CANCEL_JOB,
            MOVE_UP,
            MOVE_DOWN,
            OPEN_TEMPLATES,
            OPEN_FUNCTIONS,
        ]
        .contains(&command.id)
        .then_some(Msg::Command(command.id))
    }
}

/// The view of a formula at its place: a row of a blank on its left and a
/// column of a blank above it and the formula. The column has the padding
/// `Space::S` around them, so it does not cut the formula off where it is
/// moved onto whole pixels; the place is at least as far from the corner of
/// the surface.
fn placed(math: &Placed, formula: MathView) -> View<Part> {
    let padding = TOKENS.space(Space::S);
    let blank = |width: Fx, height: Fx| {
        let beyond = |length: Fx| length.checked_sub(padding).unwrap_or(Fx::ZERO);
        let size = Size::new(beyond(width), beyond(height)).unwrap_or(Size::ZERO);
        View::new(Key::new(0), Part::Blank(Blank(size)))
    };
    let formula = View::new(Key::new(1), Part::Math(formula));
    let column = Stack::column().padding(Space::S);
    let column = View::new(Key::new(1), Part::Stack(column))
        .child(blank(padding, math.at.y))
        .child(formula);
    View::new(Key::new(0), Part::Stack(Stack::row()))
        .child(blank(math.at.x, padding))
        .child(column)
}

/// The line in which `keys` were pressed: `←` and `→` move the cursor by one
/// position, `⇐` and `⇒` extend the selection by one, `⇔` selects everything,
/// `⌫` deletes, `S`, `N`, `A` and `P` insert a square root, an nth root, an
/// absolute value and a piecewise value, and any other character is typed as the
/// control does.
pub fn keyed(keys: &str) -> Checked<EditBuffer> {
    let mut line = EditBuffer::new();
    for key in keys.chars() {
        match key {
            '←' => line.move_left(),
            '→' => line.move_right(),
            '⇐' => line.extend_left(),
            '⇒' => line.extend_right(),
            '⇔' => line.select_all(),
            '⌫' => line.delete_backward().map_err(failed)?,
            'S' => insert(&mut line, TemplateKind::SquareRoot)?,
            'N' => insert(&mut line, TemplateKind::NthRoot)?,
            'A' => insert(&mut line, TemplateKind::Absolute)?,
            'P' => insert(&mut line, TemplateKind::Piecewise)?,
            c => {
                // Not with `Edit::apply`, which is what the scripts test.
                line.type_char(c)
                    .map_err(|error| format!("{keys}: {error}"))?;
                if c == '(' {
                    line.complete_function().map_err(failed)?;
                }
            }
        }
    }
    Ok(line)
}

/// The rectangles behind what is selected in the frame of `output`, moved by the
/// clips around them, in the order in which they are drawn.
pub fn grounds(output: &Output, tokens: &Tokens) -> Checked<Vec<Rect>> {
    let [(_, list, _)] = output.frames.as_slice() else {
        return Err(format!("{} frames", output.frames.len()));
    };
    let mut at = vec![Point::default()];
    let mut grounds = Vec::new();
    for command in list.commands() {
        let last = at.last().copied().unwrap_or_default();
        match command {
            Drawn::PushClip { offset, .. } => {
                at.push(last.translated(offset.x, offset.y).ok_or("an offset")?);
            }
            Drawn::PopClip => {
                at.pop();
            }
            Drawn::FillRect { rect, color } if *color == tokens.color(ColorToken::Selection) => {
                let origin = rect.origin().translated(last.x, last.y).ok_or("a place")?;
                grounds.push(Rect::new(origin, rect.size()));
            }
            _ => {}
        }
    }
    Ok(grounds)
}

/// The place in `line` of the last `part` of its linear text.
pub fn place_of(line: &EditBuffer, part: &str) -> Checked<Place> {
    let snapshot = line.snapshot();
    let written = linear_text(&snapshot.content(), Start::Input, Writing::Copied);
    let at = written.text().rfind(part).ok_or("a part of the text")?;
    let place = written.place(&(at..at + part.len()));
    Ok(place.ok_or("a place in the line")?)
}

fn insert(line: &mut EditBuffer, kind: TemplateKind) -> Checked {
    line.insert_template(kind).map_err(failed)
}

/// The linear text of `line`, with U+25A1 for each hole.
pub fn text_of(line: &EditBuffer) -> String {
    linear_text(&line.snapshot().content(), Start::Input, Writing::Shown).into_text()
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

/// The list of the open panel, the last child of the root, and where `runtime`
/// laid it out.
pub fn list_of_panel(runtime: &Runtime<Calc>) -> Option<(PaletteList, ListPlace)> {
    let tree = runtime.tree();
    let id = tree.children(tree.root()?).last().copied()?;
    let Part::List(list) = tree.control(id)? else {
        return None;
    };
    Some((list.clone(), tree.state(id)?.list().place))
}

/// A runtime after its rounds, with the application, the size of the
/// surface in pixels and the table of design tokens.
pub struct Ran {
    pub runtime: Runtime<Calc>,
    pub app: Calc,
    pub width: u32,
    pub height: u32,
    pub tokens: Tokens,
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
        Ran::first_with_tokens(app, width, height, TOKENS, fonts)
    }

    /// The first round as [`Ran::first_on`] runs it, with the table of
    /// design tokens `tokens`.
    pub fn first_with_tokens(
        app: Calc,
        width: u32,
        height: u32,
        tokens: Tokens,
        fonts: &mut FontSet,
    ) -> Checked<(Ran, Output)> {
        let mut ran = Ran {
            runtime: Runtime::new(),
            app,
            width,
            height,
            tokens,
        };
        let output = ran.round(vec![focus_in()], fonts)?;
        Ok((ran, output))
    }

    /// One more round with `events` that lays the surface out and draws
    /// it.
    pub fn round(&mut self, events: Vec<Event>, fonts: &mut FontSet) -> Checked<Output> {
        let size = PixelSize::new(self.width, self.height).ok_or("no surface size")?;
        let layout = LayoutInput::new(fonts, 0, self.tokens).surface(SURFACE, size);
        let mut input = Input::new(MonoTime::ZERO);
        input.events = events;
        let round = self.runtime.round(&mut self.app, input);
        let output = round.finish_with(&self.app, layout);
        self.app.tell_panel(list_of_panel(&self.runtime));
        Ok(output)
    }

    /// The formula editing control, the root of the tree.
    pub fn formula(&self) -> Checked<WidgetId> {
        self.runtime
            .tree()
            .root()
            .ok_or_else(|| "the tree has no root".to_string())
    }

    /// The result view: the root of the tree, or the last child of the
    /// root when the view shows both controls or a row, or in the scroll view
    /// that is this child.
    pub fn result(&self) -> Checked<WidgetId> {
        let tree = self.runtime.tree();
        let root = tree.root().ok_or("the tree has no root")?;
        let last = |parent| {
            let child = tree.children(parent).last().copied();
            child.ok_or_else(|| "it has no child".to_string())
        };
        match self.app.shows {
            Shows::Both | Shows::ResultInRow | Shows::ResultInFlex { scrolls: false } => last(root),
            Shows::ResultBelow(_)
            | Shows::ResultInScrolls
            | Shows::ResultInFlex { scrolls: true } => last(last(root)?),
            Shows::Formula | Shows::Result => Ok(root),
            Shows::FocusedChild
            | Shows::Math
            | Shows::MathInRow
            | Shows::MathInColumn
            | Shows::Settings(_) => Err("the view shows no result view".to_string()),
        }
    }

    /// The box of the formula in two dimensions, the last of the layout, and
    /// where its top left corner is on the surface.
    pub fn math(&self) -> Checked<(&TreeBox, Point)> {
        let laid = self.runtime.layout(SURFACE).ok_or("no layout")?;
        let formula = laid.boxes().last().ok_or("no box")?;
        let mut at = formula.position;
        let mut parent = formula.parent;
        while let Some(index) = parent {
            let outer = laid.boxes().get(index).ok_or("no box of the parent")?;
            at = at
                .translated(outer.position.x, outer.position.y)
                .ok_or("the place does not fit")?;
            parent = outer.parent;
        }
        Ok((formula, at))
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
