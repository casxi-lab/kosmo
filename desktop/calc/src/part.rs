//! The calculator's controls.

use kosmo_sdk::kosmo_controls::{
    Button, CommandPalette, Dialog, Flex, GroupBox, Label, Menu, MenuRow, PaletteList,
    PaletteOption, ProgressIndicator, ScrollView, Separator, Stack, State, Submenu, TextInput,
};
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_math_controls::{
    Formula, MathView, PanelAction, PanelPart, ResultView, SettingsLine,
};
use kosmo_sdk::kosmo_platform::accesskit::{self, Role};
use kosmo_sdk::kosmo_types::Fx;
use kosmo_sdk::kosmo_ui::{
    Binding, Command, CommandId, Context, Control, DELETE_BACKWARD, DrawContext, FOCUS_DOWN,
    FOCUS_LEFT, FOCUS_NEXT, FOCUS_PREV, FOCUS_RIGHT, FOCUS_UP, Handling, INSERT_TEXT, Kind,
    ListPlace, Node, OPEN_COMMAND_PALETTE, OPEN_CONTEXT_MENU, Phase, TextRunA11y, TimerLabel,
};

use crate::app::{Action, Calculator};
use crate::history::{HistoryEntry, HistoryList};
use crate::{CLEAR_HISTORY, WINDOW_NAME};

/// A control of the calculator's view: one of the basic controls of
/// `kosmo-controls`, the math controls of `kosmo-math-controls` or one of its
/// own for the history, to which it delegates its kind, bindings, handling of
/// commands, focus and timer callbacks, layout, the write-back of scroll offsets
/// and places, accessibility node (including `Role::TextRun` data for
/// `TextInput`) and drawing. The root window closes
/// the active undo group when focus leaves the surface. All of them share the
/// presentation state `kosmo_controls::State`, which is the state of this
/// enum too.
#[derive(Clone, Debug)]
pub enum Part {
    /// The window: the vertical flex column at the root of the view. Its
    /// accessibility node is a `Role::Window` named [`WINDOW_NAME`], where a
    /// flex container has no name of its own.
    Window(Flex),
    /// The input line, the focused control unless an entry of the history is
    /// selected, and whether one is.
    Input(Formula<Action>, bool),
    /// The result view.
    Result(ResultView),
    /// The indeterminate progress bar driven by `FrameClock` while a job runs.
    Progress(ProgressIndicator),
    /// The vertical scroll viewport bounding the result view.
    ResultScroll(ScrollView),
    /// The horizontal scroll viewport in it, at whose width the result breaks
    /// its lines.
    ResultSideScroll(ScrollView),
    /// The vertical scroll viewport bounding an interactive context menu popup.
    MenuScroll(ScrollView),
    /// The line that says how results are shown.
    Settings(SettingsLine),
    /// The list of the history.
    History(HistoryList),
    /// An entry in it.
    Entry(HistoryEntry),
    /// A formula of an entry.
    Math(MathView),
    /// Context menu panel rendered on a popup surface.
    Menu(Menu),
    /// Single-level cascading submenu panel rendered beside or below its parent
    /// menu.
    Submenu(Submenu),
    /// Interactive row inside a menu or submenu.
    MenuRow(MenuRow),
    /// Modal application dialog container rendered on a dialog surface.
    Dialog(Dialog),
    /// Titled group box inside a dialog.
    GroupBox(GroupBox),
    /// Visual divider inside a menu or dialog.
    Separator(Separator),
    /// Interactive action button inside a dialog.
    Button(Button),
    /// Plain text label inside a menu row or dialog.
    Label(Label),
    /// Plain flex container inside auxiliary menu or dialog views.
    Flex(Flex),
    /// Plain stack container inside auxiliary dialog views.
    Stack(Stack),
    /// Modal command palette dialog container rendered on a popup surface.
    CommandPalette(CommandPalette),
    /// Result list container inside the command palette.
    PaletteList(PaletteList),
    /// Interactive option row inside the command palette result list.
    PaletteOption(PaletteOption),
    /// Single-line query input inside the command palette.
    PaletteQuery(TextInput),
    /// A panel of templates or functions, which takes the keys that its query does
    /// not take.
    Panel(CommandPalette),
    /// The query in it.
    PanelQuery(TextInput),
}

impl From<PanelPart> for Part {
    fn from(part: PanelPart) -> Part {
        match part {
            PanelPart::Palette(control) => Part::Panel(control),
            PanelPart::Query(control) => Part::PanelQuery(control),
            PanelPart::List(control) => Part::PaletteList(control),
            PanelPart::Option(control) => Part::PaletteOption(control),
            PanelPart::Label(control) => Part::Label(control),
        }
    }
}

/// Calls `$call` with `$control` bound to the control inside `$part`.
macro_rules! each {
    ($part:expr, $control:ident => $call:expr) => {
        match $part {
            Part::Window($control) => $call,
            Part::Input($control, _) => $call,
            Part::Result($control) => $call,
            Part::Progress($control) => $call,
            Part::ResultScroll($control) => $call,
            Part::ResultSideScroll($control) => $call,
            Part::MenuScroll($control) => $call,
            Part::Settings($control) => $call,
            Part::History($control) => $call,
            Part::Entry($control) => $call,
            Part::Math($control) => $call,
            Part::Menu($control) => $call,
            Part::Submenu($control) => $call,
            Part::MenuRow($control) => $call,
            Part::Dialog($control) => $call,
            Part::GroupBox($control) => $call,
            Part::Separator($control) => $call,
            Part::Button($control) => $call,
            Part::Label($control) => $call,
            Part::Flex($control) => $call,
            Part::Stack($control) => $call,
            Part::CommandPalette($control) => $call,
            Part::PaletteList($control) => $call,
            Part::PaletteOption($control) => $call,
            Part::PaletteQuery($control) => $call,
            Part::Panel($control) => $call,
            Part::PanelQuery($control) => $call,
        }
    };
}

/// The commands that move the focus, which they do at once.
const FOCUS_MOVES: [CommandId; 6] = [
    FOCUS_NEXT,
    FOCUS_PREV,
    FOCUS_UP,
    FOCUS_DOWN,
    FOCUS_LEFT,
    FOCUS_RIGHT,
];

impl<B: JobBackend> Control<Calculator<B>> for Part {
    type State = State;

    fn kind(&self) -> Kind {
        each!(self, c => Control::<Calculator<B>>::kind(c))
    }

    fn bindings(&self) -> &'static [Binding] {
        each!(self, c => Control::<Calculator<B>>::bindings(c))
    }

    fn accepts_text_input(&self) -> bool {
        each!(self, c => Control::<Calculator<B>>::accepts_text_input(c))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, Calculator<B>, State>,
    ) -> Handling {
        if let Part::PaletteQuery(input) = self {
            return input.handle_with(phase, command, cx, Action::PaletteQueryEdit);
        }
        if let Part::PanelQuery(input) = self {
            let message = |edit| Action::Panel(PanelAction::Query(edit));
            return input.handle_with(phase, command, cx, message);
        }
        if let Part::Panel(_) = self
            && let Some(action) = PanelAction::of(command)
        {
            if action.waits() && cx.is_outdated() {
                cx.defer();
                return Handling::Unhandled;
            }
            cx.message(Action::Panel(action));
            return Handling::Handled;
        }
        if let Part::Input(_, is_selected) = self {
            // A key goes on from where the earlier keys of the round lead. They can
            // lead to an entry of the history, where the focus is only after the
            // round, and where the key that deletes does another thing and does not
            // repeat. Or the focus came here in this round from the entry that is
            // still selected: then only a character does the same already now. And a
            // submission has its entry only in the next round, for the key that
            // clears the history and those that show what can be done with it.
            let waits = match command.id {
                id if *is_selected => id != INSERT_TEXT,
                DELETE_BACKWARD => cx.messages().any(|key| matches!(key, Action::History(..))),
                CLEAR_HISTORY | OPEN_CONTEXT_MENU | OPEN_COMMAND_PALETTE => {
                    cx.messages().any(|key| matches!(key, Action::Execute))
                }
                id => FOCUS_MOVES.contains(&id) && cx.is_outdated(),
            };
            if waits {
                cx.defer();
                return Handling::Unhandled;
            }
        }
        each!(self, c => Control::<Calculator<B>>::handle(c, phase, command, cx))
    }

    fn receives_focused_notifications(&self) -> bool {
        each!(self, c => Control::<Calculator<B>>::receives_focused_notifications(c))
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, Calculator<B>, State>) {
        if matches!(self, Part::Window(_)) && !holds {
            cx.message(Action::FocusLost);
        }
        if matches!(self, Part::Input(_, true)) && holds {
            cx.message(Action::SelectHistoryEntry(None));
        }
        each!(self, c => Control::<Calculator<B>>::focus(c, holds, cx));
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, Calculator<B>, State>) {
        each!(self, c => Control::<Calculator<B>>::timer(c, label, cx));
    }

    fn layout(&self, state: &State) -> Node<'_> {
        each!(self, c => Control::<Calculator<B>>::layout(c, state))
    }

    fn scrolled(&self, offset: Fx, state: &mut State) {
        each!(self, c => Control::<Calculator<B>>::scrolled(c, offset, state))
    }

    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut State) {
        each!(self, c => Control::<Calculator<B>>::scrolled_metrics(c, offset, viewport, range, state))
    }

    fn listed(&self, place: ListPlace, state: &mut State) {
        each!(self, c => Control::<Calculator<B>>::listed(c, place, state))
    }

    fn reveal(&self, offset: Fx, state: &mut State) {
        each!(self, c => Control::<Calculator<B>>::reveal(c, offset, state))
    }

    fn authorized_surface(&self) -> Option<kosmo_sdk::kosmo_ui::SurfaceId> {
        each!(self, c => Control::<Calculator<B>>::authorized_surface(c))
    }

    fn isolates_background_commands(&self) -> bool {
        each!(self, c => Control::<Calculator<B>>::isolates_background_commands(c))
    }

    fn accessibility(&self, state: &State, node: &mut accesskit::Node) {
        each!(self, c => Control::<Calculator<B>>::accessibility(c, state, node));
        if let Part::Window(_) = self {
            node.set_role(Role::Window);
            node.set_label(WINDOW_NAME);
        }
    }

    fn accessibility_text_run(&self, state: &State) -> Option<TextRunA11y> {
        each!(self, c => Control::<Calculator<B>>::accessibility_text_run(c, state))
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        each!(self, c => Control::<Calculator<B>>::draw(c, cx))
    }
}
