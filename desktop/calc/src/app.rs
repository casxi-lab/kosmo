//! The calculator's model, its messages and its view.

use std::collections::VecDeque;
use std::marker::PhantomData;

use kosmo_sdk::kosmo_controls::{
    Button, CommandPalette, Dialog, Flex, GroupBox, Label, Menu, MenuRow, PaletteList,
    PaletteOption, ProgressIndicator, ScrollStep, ScrollView, Separator, Stack, Submenu, TextEdit,
    TextInput,
};
use kosmo_sdk::kosmo_jobs::{JobBackend, Limits, SessionId, Terminal};
use kosmo_sdk::kosmo_math_controls::{
    DisplaySettings, Edit, Formula, OmissionStep, PanelAction, ReadingPlace, ResultReading,
    ResultView, SettingsLine, argument_hint, explanation_of, explanation_of_invalid,
    message_of_rejection,
};
use kosmo_sdk::kosmo_math_kalyx::{NotConverted, convert_from, input_start};
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem, ErrorKind, TextPlace, ValueKind};
use kosmo_sdk::kosmo_math_model::presentation::{Omission, ResultRange, ResultRole};
use kosmo_sdk::kosmo_math_model::version::{Judgement, SourceVersion};
use kosmo_sdk::kosmo_math_model::{
    Completeness, Fragment, HoleKind, Invalid, Items, OpKind, Origin, Place, Position, Rejected,
    Snapshot, Start, Writing, linear_text, parse,
};
use kosmo_sdk::kosmo_platform::{
    ClipboardData, ClipboardSnapshot, MAX_CLIPBOARD_BYTES, PlatformError,
};
use kosmo_sdk::kosmo_scratchpad::{
    Change, Entry, GroupId, GroupRequest, NotReused, Part as EntryPart, Pending, Prepared,
    Scratchpad,
};
use kosmo_sdk::kosmo_types::{Fx, MonoTime};
use kosmo_sdk::kosmo_ui::{
    self, App, Appearance, Axis, Binding, CANCEL_JOB, COPY, CUT, CYCLE_FONT_TIER, Catalog,
    ClipboardOfferState, ColorToken, Command, CommandId, CommandPaletteModel, CommandState,
    ContrastMode, CopyError, DIALOG_ACTIVATE, DISMISS_OVERLAY, EVALUATE_SELECTION, EffectiveGen,
    FontSize, HeightSpec, Key, KeyMapProfile, ListPlace, Locale, MENU_ACTIVATE, MENU_CLOSE_SUBMENU,
    MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN, MenuExecError,
    MenuItem, MenuModel, MenuNavOutcome, MenuTarget, MessageId, OPEN_COMMAND_PALETTE,
    OPEN_CONTEXT_MENU, OPEN_FUNCTIONS, OPEN_TEMPLATES, OpenMenu, OpenPalette, Out, PASTE,
    PaletteNavOutcome, PasteError, REDO, Reading, ResultSlot, SCROLL_DOWN, SCROLL_PAGE_DOWN,
    SCROLL_PAGE_UP, SCROLL_UP, Shown, Space, StoreClass, SurfaceId, TOGGLE_HIGH_CONTRAST, Tagged,
    TextModel, TextSelection, TextVersion, Tokens, UNDO, View, commit_text_model_cut,
    negotiate_paste_type, text_model_copy_snapshot,
};

use crate::entry::{self, shown_item};
use crate::history::{self, FocusPlace, HistoryList, Selection, ShownEntry, history_move};
use crate::part::Part;
use crate::port::{JobReport, Jobs};
use panel::Panels;
pub use panel::{ActivePanel, PanelKind};

mod display;
mod panel;

use crate::{
    BINDINGS, CLEAR_HISTORY, CLEAR_LINE, DELETE_ENTRY, HISTORY_ENTRY_BINDINGS, INPUT_NAME,
    NEXT_OMISSION, OP_DIFF, OP_EVAL, OP_EXPAND, OP_FACTOR, OP_FEXPR, OP_INEQ, OP_ROOTS,
    PREVIOUS_OMISSION, PROGRESS_NAME, RESULT_NAME, RESULT_SCROLL_NAME, RESULT_SIDE_SCROLL_NAME,
    REUSE_INPUT, REUSE_RESULT, SCROLL_RESULT_DOWN, SCROLL_RESULT_LEFT, SCROLL_RESULT_PAGE_DOWN,
    SCROLL_RESULT_PAGE_UP, SCROLL_RESULT_RIGHT, SCROLL_RESULT_UP, SHOW_LESS, SHOW_MORE,
    SWITCH_OPERATION,
};

/// Maximum queued relative scroll steps of the list of the history, or of a
/// [`ScrollView`] of the result.
const MAX_PENDING_SCROLL_STEPS: usize = 32;

/// The number of jobs of every submission, for all of which there has to be a
/// place: the exact job alone, because kalyx 0.2.0 has no approximation. With
/// one, the number depends on the line: only a line that can be approximated
/// directly is submitted as a pair.
const JOBS: usize = 1;

/// How a command moves in the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResultMove {
    /// Scrolls it by one step along an axis.
    Scroll(Axis, ScrollStep),
    /// Selects, opens or closes a place where parts of it are left out.
    Omission(OmissionStep),
}

/// How a key moves in the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HistoryMove {
    /// Selects the next older entry, or the first one in view when none is
    /// selected. A selected entry that is higher than the list first scrolls to
    /// its end.
    Older,
    /// Selects the next newer entry, and goes back to the input line from the
    /// newest one. A selected entry that is higher than the list first scrolls
    /// to its start.
    Newer,
    /// Scrolls the history by one step, after which no entry is selected.
    Scroll(ScrollStep),
}

/// What Execute submits the line for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Evaluate the line.
    #[default]
    Eval,
    /// Differentiate the line with respect to `x`.
    DiffX,
    /// Find the real roots of the line as a polynomial in `x`.
    RootsX,
    /// Factor the line as a polynomial in `x`.
    FactorX,
    /// Expand the line as a polynomial in `x`.
    ExpandX,
    /// Read the line as a function, and give the condition under which the
    /// result equals it.
    Fexpr,
    /// Solve the line as an inequality or an equation in `x` over the reals.
    IneqX,
}

impl Operation {
    /// Every operation, in the order of the menus.
    pub const ALL: [Operation; 7] = [
        Operation::Eval,
        Operation::DiffX,
        Operation::RootsX,
        Operation::FactorX,
        Operation::ExpandX,
        Operation::Fexpr,
        Operation::IneqX,
    ];

    /// The operation that `Ctrl+D` switches to: from evaluating to
    /// differentiating with respect to `x`, and from any other back to
    /// evaluating.
    pub const fn switched(self) -> Operation {
        match self {
            Operation::Eval => Operation::DiffX,
            _ => Operation::Eval,
        }
    }

    /// The operation as the view model record writes it, such as `eval` or
    /// `diff x`: its name in the job layer and the variable that it reads.
    pub const fn name(self) -> &'static str {
        match self {
            Operation::Eval => "eval",
            Operation::DiffX => "diff x",
            Operation::RootsX => "roots x",
            Operation::FactorX => "factor x",
            Operation::ExpandX => "expand x",
            Operation::Fexpr => "fexpr",
            Operation::IneqX => "ineq x",
        }
    }

    /// The operation of the job layer and the variable of the request.
    const fn request(self) -> (kosmo_sdk::kosmo_jobs::Operation, &'static str) {
        use kosmo_sdk::kosmo_jobs::Operation as Job;
        match self {
            Operation::Eval => (Job::Eval, ""),
            Operation::DiffX => (Job::Diff, "x"),
            Operation::RootsX => (Job::Roots, "x"),
            Operation::FactorX => (Job::Factor, "x"),
            Operation::ExpandX => (Job::Expand, "x"),
            Operation::Fexpr => (Job::Fexpr, ""),
            Operation::IneqX => (Job::Ineq, "x"),
        }
    }

    /// The start symbol that the operation reads the line from: that of a
    /// condition for [`Operation::IneqX`] and of an expression for the others.
    /// It says which lines are complete, and where one goes on that is not.
    pub const fn start(self) -> Start {
        input_start(self.request().0)
    }

    /// The command that selects the operation.
    pub const fn command(self) -> CommandId {
        match self {
            Operation::Eval => OP_EVAL,
            Operation::DiffX => OP_DIFF,
            Operation::RootsX => OP_ROOTS,
            Operation::FactorX => OP_FACTOR,
            Operation::ExpandX => OP_EXPAND,
            Operation::Fexpr => OP_FEXPR,
            Operation::IneqX => OP_INEQ,
        }
    }

    /// The operation that the command `id` selects.
    fn selected_by(id: CommandId) -> Option<Operation> {
        Operation::ALL
            .into_iter()
            .find(|operation| operation.command() == id)
    }

    /// The operation of `entry`, if it is one of these.
    pub(crate) fn of(entry: &Entry) -> Option<Operation> {
        let request = (entry.operation(), entry.variable());
        let mut all = Operation::ALL.into_iter();
        all.find(|operation| operation.request() == request)
    }

    /// The message that names the operation in the menus, the palette and the
    /// history, with its English text.
    pub(crate) const fn label(self) -> (MessageId, &'static str) {
        match self {
            Operation::Eval => (MessageId::CmdEvaluate, "Evaluate"),
            Operation::DiffX => (MessageId::CmdDifferentiateX, "Differentiate x"),
            Operation::RootsX => (MessageId::CmdRootsX, "Find Roots in x"),
            Operation::FactorX => (MessageId::CmdFactorX, "Factor in x"),
            Operation::ExpandX => (MessageId::CmdExpandX, "Expand in x"),
            Operation::Fexpr => (MessageId::CmdShowCondition, "Show Condition"),
            Operation::IneqX => (MessageId::CmdSolveInequalityX, "Solve Inequality in x"),
        }
    }
}

/// A message of the calculator, which its controls and its command
/// handler output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// An editing operation of the input line.
    Edit(Edit),
    /// `Ctrl+D`: [switch](Operation::switched) the operation.
    SwitchOperation,
    /// Execute: submit the line with the operation.
    Execute,
    /// Cancel: cancel the latest submission while its job runs, or else the
    /// back-computations, or else the newest of the older submissions that still run.
    Cancel,
    /// Undo: take back the last edit of the input line, with the operation when an
    /// input came back with one, or the last deletion of entries.
    Undo,
    /// Redo: make again what was undone last.
    Redo,
    /// Focus left the window: close the active undo grouping window.
    FocusLost,
    /// Move in the history, by a key that was pressed at an entry, in the result or
    /// at the input line.
    History(FocusPlace, HistoryMove),
    /// Run a command of an entry of the history, by a key that was pressed at
    /// this entry.
    AtEntry(GroupId, CommandId),
    /// Go back to the calculation of the selected entry, by a key that was
    /// pressed at the input line.
    ReuseInput,
    /// Delete every entry of the history.
    ClearHistory,
    /// Move in the result.
    MoveInResult(ResultMove),
    /// Open the calculator's context menu on a popup surface.
    OpenContextMenu,
    /// Move context menu selection upward.
    MenuPrev,
    /// Move context menu selection downward.
    MenuNext,
    /// Open the highlighted 1-level submenu.
    MenuOpenSubmenu,
    /// Close the open 1-level submenu.
    MenuCloseSubmenu,
    /// Activate the highlighted menu or submenu item.
    MenuActivate,
    /// Dismiss the active overlay (submenu, root menu, or modal dialog).
    DismissOverlay,
    /// Confirm the active modal dialog's focused action button.
    DialogActivate,
    /// Clear the current input line.
    ClearLine,
    /// Select an operation.
    SelectOperation(Operation),
    /// Change how results are shown, by one of the commands for it.
    ChangeDisplay(CommandId),
    /// Toggle between standard and high-contrast appearance tokens.
    ToggleHighContrast,
    /// Advance the font-size scaling tier by one step.
    CycleFontTier,
    /// Open the calculator's command palette on a popup surface.
    OpenCommandPalette,
    /// An editing operation applied to the active command palette query input.
    PaletteQueryEdit(TextEdit),
    /// Open the panel of templates or that of functions on a popup surface.
    OpenPanel(PanelKind),
    /// What a key in the open panel of templates or functions asks for.
    Panel(PanelAction),
    /// Copy the active focused control's selection or value to the clipboard.
    Copy,
    /// Cut the active editable control's selection or content to the clipboard.
    Cut,
    /// Paste negotiated clipboard content into the active editable control.
    Paste,
    /// The focus came to a history entry, which is selected with it, to the result, of
    /// which the whole value is, or to the input line.
    FocusCame(FocusPlace),
    /// Select this part of the result, to which an arrow key went, or stay when there
    /// is none that way.
    ReadResult(Option<ReadingPlace>),
    /// Put the selected part of the result into the line at its cursor.
    ReusePart,
}

/// Control participating in a calculator clipboard operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardTarget {
    /// The formula input control of the main surface.
    Formula,
    /// The query of the open command palette, or of the open panel of templates or
    /// functions.
    PaletteQuery,
    /// Read-only current `ResultView` exact value.
    ResultView,
    /// Immutable Scratchpad history row identified by its group.
    HistoryEntry(GroupId),
}

/// Version and selection/cursor snapshot captured when a deferred clipboard
/// write or paste is queued so same-round trailing edits cannot corrupt a cut
/// range or invert key order on paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardSourceGuard {
    /// Formula input line `SourceVersion`, optional selected [`Fragment`], and
    /// caret [`Position`] at command time.
    Formula {
        /// Formula `SourceVersion` at command time.
        version: SourceVersion,
        /// Active selected fragment, if any.
        selection: Option<Fragment>,
        /// Caret position at command time.
        cursor: Position,
    },
    /// Command palette query [`TextVersion`] and [`TextSelection`] at command
    /// time.
    PaletteQuery {
        /// Query text version at command time.
        version: TextVersion,
        /// Query selection (anchor and focus) at command time.
        selection: TextSelection,
    },
}

/// Pending clipboard write emitted by `Copy` or `Cut` for synchronous
/// execution against `ClipboardPort::set_clipboard`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardWriteRequest {
    /// Source control that produced the snapshot.
    pub target: ClipboardTarget,
    /// Sealed immutable snapshot to send to the display server or backend.
    pub snapshot: ClipboardSnapshot,
    /// When `true`, delete the cut source range as a single atomic undoable
    /// edit ONLY after `set_clipboard` returns `Ok(())` and `guard` still
    /// matches the source control.
    pub cut_on_success: bool,
    /// Source state guard captured when the write was queued (`Some` for
    /// editable controls, `None` for read-only controls).
    pub guard: Option<ClipboardSourceGuard>,
    /// Monotonic timestamp of the triggering command.
    pub time: MonoTime,
}

/// Pending clipboard paste queued during `update` awaiting offer sync,
/// media-type negotiation, and `ClipboardPort::get_clipboard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardPasteRequest {
    /// Destination editable control receiving the pasted content.
    pub target: ClipboardTarget,
    /// Destination state guard captured when `PASTE` was triggered.
    pub guard: ClipboardSourceGuard,
    /// Monotonic timestamp of the triggering command.
    pub time: MonoTime,
}

/// Pending negotiated clipboard read for synchronous execution against
/// `ClipboardPort::get_clipboard`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardReadRequest {
    /// Destination editable control receiving the pasted content.
    pub target: ClipboardTarget,
    /// Destination state guard captured when `PASTE` was triggered.
    pub guard: ClipboardSourceGuard,
    /// Media type chosen by `negotiate_paste_type`.
    pub wanted_type: String,
    /// Monotonic timestamp of the triggering command.
    pub time: MonoTime,
}

/// Why the calculator does not take a command now.
///
/// [`Calculator::blocked`] is the only place that decides it, for the menus and
/// the palette, which show the command disabled, and for its key, which then
/// does not run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Blocked {
    /// No job runs that could be cancelled.
    NoJob,
    /// Every job that runs has a request to cancel already.
    Cancelling,
    /// The job layer has no place for another job.
    NoRoom,
    /// The undo stack is empty.
    NothingToUndo,
    /// The redo stack is empty.
    NothingToRedo,
    /// The line holds no item.
    LineEmpty,
    /// The line has a hole or an invalid part, so it has no text to submit.
    LineIncomplete,
    /// No entry of the history is selected.
    NoEntry,
    /// The entry has no result, or none yet.
    NoResult,
    /// Its result is an error.
    ResultError,
    /// Its result is a state.
    ResultState,
    /// The line takes no result of its kind.
    ResultKind,
    /// The line takes no such part of a result, such as a sign or a condition.
    PartKind,
    /// The line does not take it, for example because it would be too long.
    Refused(Rejected),
    /// The history has no entry.
    HistoryEmpty,
    /// The kalyx of this release does not support it.
    NotSupported,
}

impl Blocked {
    /// The message that tells the user why, with its English text.
    const fn reason(self) -> (MessageId, &'static str) {
        match self {
            Blocked::NoJob => (MessageId::ReasonNoJob, "No calculation is running"),
            Blocked::Cancelling => (
                MessageId::ReasonCancelling,
                "The calculation is being cancelled",
            ),
            Blocked::NoRoom => (MessageId::ReasonNoRoom, "Too many calculations at once"),
            Blocked::NothingToUndo => (MessageId::ReasonNothingToUndo, "Nothing to undo"),
            Blocked::NothingToRedo => (MessageId::ReasonNothingToRedo, "Nothing to redo"),
            Blocked::LineEmpty => (MessageId::ReasonLineEmpty, "The line is empty"),
            Blocked::LineIncomplete => (
                MessageId::ReasonLineIncomplete,
                "The line is incomplete or invalid",
            ),
            Blocked::NoEntry => (MessageId::ReasonNoEntry, "No entry is selected"),
            Blocked::NoResult => (MessageId::ReasonNoResult, "There is no result"),
            Blocked::ResultError => (MessageId::ReasonResultError, "The result is an error"),
            Blocked::ResultState => (MessageId::ReasonResultState, "The result is not a value"),
            Blocked::ResultKind => (
                MessageId::ReasonResultKind,
                "The line cannot take this result",
            ),
            Blocked::PartKind => (MessageId::ReasonPartKind, "The line cannot take this part"),
            Blocked::Refused(rejected) => (
                message_of_rejection(rejected),
                "The line cannot be changed in this way",
            ),
            Blocked::HistoryEmpty => (MessageId::ReasonHistoryEmpty, "The history is empty"),
            Blocked::NotSupported => (
                MessageId::ReasonNotSupported,
                "Not supported by this version of kalyx",
            ),
        }
    }

    /// Why an entry is not reused, as the Scratchpad says it.
    const fn from_reuse(reason: &NotReused) -> Blocked {
        match reason {
            NotReused::NotFound(_) | NotReused::Evicted(_) | NotReused::Deleted(_) => {
                Blocked::NoEntry
            }
            NotReused::NoResultYet | NotReused::NoLine(_) => Blocked::NoResult,
            NotReused::Error => Blocked::ResultError,
            NotReused::State => Blocked::ResultState,
            NotReused::Rejected(rejected) => Blocked::Refused(*rejected),
            // A result that is not read, or not read back, and the reasons that a
            // later release adds.
            _ => Blocked::ResultKind,
        }
    }
}

/// The one line that the window shows below the input line. A new one takes the
/// place of the one before.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    /// Why the line rejected the last edit, until the next key.
    Refused(Rejected),
    /// The conditions of the value of this entry, which was put into the line
    /// without them, until the next key.
    LeftOut(GroupId),
    /// The conditions of this result, of which a part was put into the line without
    /// them, until the next key.
    LeftOutOfResult(Box<DisplayItem>),
    /// Why the key that puts a part of the result into the line did nothing, until the
    /// next key.
    Blocked(Blocked),
    /// The current operation, which came back with an input or was chosen in the
    /// panel of functions, as long as it stays and the line has this version.
    Operation(SourceVersion),
    /// The result was copied with what its formula leaves out on the screen, until the
    /// next key.
    CopiedWhole,
    /// Nothing was copied or cut because the text has this many bytes and the clipboard
    /// takes no more than that many, until the next key.
    NotCopiedLong { bytes: usize, limit: usize },
    /// Nothing was copied or cut because something is missing in it, until the next key.
    NotCopiedHole,
}

/// An input that came back with its operation: the step of the line that undo
/// takes back, and the operations before it and after it.
#[derive(Clone, Copy, Debug)]
struct Recall {
    step: u64,
    before: Operation,
    after: Operation,
}

/// What the layout said about the scroll offset of a list that follows its
/// selection.
///
/// The view is built before the layout, so it scrolls by an estimate that
/// counts one line for each text, and a text that wraps makes it too small.
/// The driver compares the selected row with the layout once for each value of
/// `S`, which holds all that the offset follows. After that the list stays
/// where it is, so that the driver never undoes the user's own scrolling.
#[derive(Clone, Debug)]
struct Reveal<S> {
    /// What was compared, with the offset that shows the whole row, or `None`
    /// when the estimate shows it.
    compared: Option<(S, Option<Fx>)>,
}

impl<S: PartialEq> Reveal<S> {
    const fn new() -> Reveal<S> {
        Reveal { compared: None }
    }

    /// Whether the row at `place` has not been compared yet.
    fn is_due(&self, place: &S) -> bool {
        self.compared
            .as_ref()
            .is_none_or(|(compared, _)| compared != place)
    }

    /// The offset that replaces the estimate at `place`.
    fn offset(&self, place: &S) -> Option<Fx> {
        self.compared
            .as_ref()
            .filter(|(compared, _)| compared == place)?
            .1
    }
}

/// What the offset of the context menu follows: the highlighted root row,
/// whether an open submenu takes a part of the popup, the size of the popup,
/// and the appearance.
type MenuPlace = (Option<usize>, bool, (u32, u32), Appearance);

/// What the offset of the open submenu follows: which one it is, its
/// highlighted row, the size of the popup, and the appearance.
type SubmenuPlace = (Option<usize>, Option<usize>, (u32, u32), Appearance);

/// Active interactive context menu bound to a popup surface.
#[derive(Clone, Debug)]
pub struct ActiveMenu {
    surface: SurfaceId,
    open: OpenMenu,
    profile: KeyMapProfile,
    /// The width and the height of the popup in pixels.
    viewport: (u32, u32),
    reveal: Reveal<MenuPlace>,
    submenu_reveal: Reveal<SubmenuPlace>,
}

impl ActiveMenu {
    fn place(&self, appearance: Appearance) -> MenuPlace {
        (
            self.open.selected_root(),
            self.open.open_submenu().is_some(),
            self.viewport,
            appearance,
        )
    }

    fn submenu_place(&self, appearance: Appearance) -> SubmenuPlace {
        let open = self.open.open_submenu();
        (
            open.map(|(submenu, _)| submenu),
            open.and_then(|(_, row)| row),
            self.viewport,
            appearance,
        )
    }

    /// Whether an open submenu is below the menu and not beside it: when the
    /// popup is narrower than the menu [asks for](crate::menu_popup_width), the
    /// halves of its width have no room for the words of the menu.
    fn stacks_submenu(&self, appearance: Appearance) -> bool {
        self.viewport.0 < crate::menu_popup_width(appearance)
    }

    /// The heights in pixels in which the menu and an open submenu show their
    /// rows. A submenu below the menu gets two thirds of the popup.
    fn panel_heights(&self, appearance: Appearance) -> (u32, u32) {
        let height = self.viewport.1;
        if self.open.open_submenu().is_none() || !self.stacks_submenu(appearance) {
            return (height, height);
        }
        let tokens = Tokens::for_appearance(appearance);
        let padding = whole_px(tokens.space(Space::Xs)).saturating_mul(2);
        let around = padding.saturating_add(whole_px(tokens.space(Space::S)));
        let both = height.saturating_sub(around);
        (both / 3, both.saturating_mul(2) / 3)
    }

    /// Popup surface rendering this menu.
    pub const fn surface(&self) -> SurfaceId {
        self.surface
    }

    /// Underlying [`OpenMenu`] state machine.
    pub const fn open(&self) -> &OpenMenu {
        &self.open
    }

    /// Key-map profile used to build shortcuts for this menu.
    pub const fn profile(&self) -> KeyMapProfile {
        self.profile
    }

    /// Current popup viewport `(width, height)` in logical pixels, which says
    /// where an open submenu is and how far long menus scroll.
    pub const fn viewport(&self) -> (u32, u32) {
        self.viewport
    }
}

/// Active interactive command palette bound to a popup surface.
#[derive(Clone, Debug)]
pub struct ActivePalette {
    surface: SurfaceId,
    open: OpenPalette,
    query: TextModel,
    profile: KeyMapProfile,
    viewport_height: u32,
    reveal: Reveal<(Option<usize>, String, u32, Appearance)>,
}

impl ActivePalette {
    /// The highlighted option, the query that chose the options, the height of
    /// the viewport, and the appearance.
    fn place(&self, appearance: Appearance) -> (Option<usize>, String, u32, Appearance) {
        (
            self.open.selected_index(),
            self.open.query().to_owned(),
            self.viewport_height,
            appearance,
        )
    }

    /// Popup surface rendering this command palette.
    pub const fn surface(&self) -> SurfaceId {
        self.surface
    }

    /// Underlying [`OpenPalette`] session state.
    pub const fn open(&self) -> &OpenPalette {
        &self.open
    }

    /// Underlying single-line query [`TextModel`].
    pub const fn query(&self) -> &TextModel {
        &self.query
    }

    /// Key-map profile used to build shortcuts for this palette.
    pub const fn profile(&self) -> KeyMapProfile {
        self.profile
    }

    /// Current popup viewport height in logical pixels used to scroll long lists.
    pub const fn viewport_height(&self) -> u32 {
        self.viewport_height
    }
}

/// Active modal application dialog bound to a dialog surface.
#[derive(Clone, Debug)]
pub struct ActiveDialog {
    surface: SurfaceId,
    title: String,
    detail: String,
    focused_button: usize,
}

impl ActiveDialog {
    /// Dialog surface rendering this modal dialog.
    pub const fn surface(&self) -> SurfaceId {
        self.surface
    }

    /// Dialog title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Dialog body detail message.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// Index of the currently focused dialog button (`0` = Clear, `1` = Cancel).
    pub const fn focused_button(&self) -> usize {
        self.focused_button
    }
}

/// The last scroll steps of a viewport, numbered in their order, at most
/// [`MAX_PENDING_SCROLL_STEPS`]. Its [`ScrollView`], or the [`HistoryList`],
/// applies those that are new to it against where its last layout left it.
#[derive(Debug, Default)]
struct ScrollSteps {
    /// The number of the last step.
    last: u64,
    steps: VecDeque<(u64, ScrollStep)>,
}

impl ScrollSteps {
    /// Adds a step, and drops the oldest when there are too many.
    fn push(&mut self, step: ScrollStep) {
        self.last = self.last.saturating_add(1);
        if self.steps.len() >= MAX_PENDING_SCROLL_STEPS {
            self.steps.pop_front();
        }
        self.steps.push_back((self.last, step));
    }

    /// The scroll view along `axis` named `name` that applies the steps.
    fn view(&self, axis: Axis, name: &str) -> ScrollView {
        ScrollView::new(axis, name).steps(self.steps.iter().copied())
    }
}

/// The calculator: the Scratchpad, which holds the input line with its
/// versions and the history, the result slot of the region beside it, the
/// operation, the session of its job layer and the submissions that the
/// execution port has not answered yet.
///
/// It is generic over the backend `B` of the job layer of its execution
/// port, [`Jobs`]. `update` is the only place that changes it:
///
/// - an edit of the formula editing control goes to the Scratchpad's
///   method of the same operation with the round's injected clock time; a
///   rejected edit changes nothing, and a line below the input says why until
///   the next key;
/// - Undo and Redo step through the edits of the input line and the deletions of
///   history entries, as the Scratchpad orders them, and change the operation with
///   the step that brought an input back; losing focus closes the active undo
///   grouping window;
/// - Execute prepares the line with the operation, kosmo's default limits and
///   no time limit, and submits it; a line that is empty, incomplete or
///   invalid is not submitted, and the formula editing control shows its
///   holes. The cursor goes to the first hole of an incomplete line; in an
///   invalid one the first invalid part is marked, and a line below the input
///   says what is wrong with it. While the job layer has no place for another
///   job, no line is submitted;
/// - the receipt of a submission hands the identity of its group, or the
///   refusal, to the Scratchpad, which adds an entry for an accepted one;
/// - Cancel cancels what the Scratchpad gives as the target of a
///   cancellation, which is the latest accepted submission while a job of it
///   runs, or else the back-computation that runs with those that wait, or else
///   the newest of the older submissions that still run. It does nothing
///   when there is none, or when all of them are being cancelled;
/// - the terminal state of a job goes to the Scratchpad, which writes the
///   outcome into the entry of its submission. The result that the entry then
///   shows goes to the result slot when it is current for the Scratchpad's
///   versions and latest submission; one that is not takes the place only of an
///   earlier result of the same entry. A job without a result, such as a
///   cancelled one, goes only to its entry. Neither changes the line or its
///   cursor;
/// - a command that the menus and the command palette show disabled does
///   not run, also when its key is pressed.
pub struct Calculator<B> {
    pad: Scratchpad,
    slot: ResultSlot<DisplayItem, GroupId>,
    operation: Operation,
    session: SessionId,
    /// The submissions handed to the execution port, oldest first, whose
    /// receipts have not come yet.
    pending: VecDeque<Pending>,
    /// Current indeterminate progress bar phase (`0..=100`) driven by the
    /// framework frame clock while a job runs, or `None` when idle or un-animated.
    progress_phase: Option<u8>,
    /// The scroll steps of the history.
    history_scroll: ScrollSteps,
    /// The scroll steps of the result.
    result_scroll: ScrollSteps,
    /// Its scroll steps to the side.
    result_side_scroll: ScrollSteps,
    /// How results are shown. The format of numbers is in `result_reading` too, for
    /// the view; [`Calculator::set_settings`] alone changes both.
    settings: DisplaySettings,
    /// What the user opened in the long formulas of the result, and what of the
    /// result is selected.
    result_reading: ResultReading,
    /// The submission whose result was the last to start at its top.
    result_from_top: Option<GroupId>,
    /// Latest main-surface `(SurfaceId, EffectiveGen)` synced by the host driver.
    observed_focus: Option<(SurfaceId, EffectiveGen)>,
    /// Active interactive context menu mounted on a popup surface, if any.
    active_menu: Option<ActiveMenu>,
    /// Set when `OpenContextMenu` is triggered so the host driver opens a popup surface.
    menu_open_requested: bool,
    /// Popup surface awaiting teardown after menu execution, dismissal, or focus invalidation.
    menu_close_request: Option<SurfaceId>,
    /// Most recent menu execution error (for example `Disabled` or `StaleFocusGen`).
    last_menu_error: Option<MenuExecError>,
    /// Most recent command executed through the interactive context menu.
    last_menu_command: Option<CommandId>,
    /// Active interactive command palette mounted on a popup surface, if any.
    active_palette: Option<ActivePalette>,
    /// Set when `OPEN_COMMAND_PALETTE` is triggered so the host driver opens a popup surface.
    palette_open_requested: bool,
    /// Popup surface awaiting teardown after palette execution, dismissal, or invalidation.
    palette_close_request: Option<SurfaceId>,
    /// Most recent command palette execution error.
    last_palette_error: Option<MenuExecError>,
    /// Most recent command executed through the interactive command palette.
    last_palette_command: Option<CommandId>,
    /// The panel of templates or functions.
    panels: Panels,
    /// Active modal application dialog mounted on a dialog surface, if any.
    active_dialog: Option<ActiveDialog>,
    /// Set when `CLEAR_LINE` requests opening the modal Clear Input dialog.
    dialog_open_requested: bool,
    /// Dialog surface awaiting teardown after confirmation or cancellation.
    dialog_close_request: Option<SurfaceId>,
    /// Outcome label of the most recently completed modal dialog (`"confirmed"` or `"cancelled"`).
    last_dialog_outcome: Option<&'static str>,
    /// Active in-application appearance (contrast mode and font-size tier).
    appearance: Appearance,
    /// Active UI localization locale used for externalized command labels.
    locale: Locale,
    /// The messages of the locale, because every view asks for many of them.
    messages: Option<Catalog>,
    /// The texts about the functions, for the line about the argument at the
    /// cursor.
    functions: Option<Catalog>,
    /// Where the user is: at an entry of the history, which is selected then, in the
    /// result or at the input line.
    selection: Selection,
    /// What the window shows of the entries of the history, the newest first.
    entries: Vec<ShownEntry>,
    /// Live mirror of advertised clipboard media types synced from the platform.
    clipboard_offer: ClipboardOfferState,
    /// Pending clipboard write awaiting `ClipboardPort::set_clipboard`.
    pending_clipboard_write: Option<ClipboardWriteRequest>,
    /// Pending clipboard paste awaiting offer sync, negotiation, and `get_clipboard`.
    pending_clipboard_paste: Option<ClipboardPasteRequest>,
    /// Most recent clipboard copy/cut error observed by the calculator.
    last_copy_error: Option<CopyError>,
    /// Most recent clipboard paste error observed by the calculator.
    last_paste_error: Option<PasteError>,
    /// Most recently negotiated clipboard media type used on paste.
    last_clipboard_media_type: Option<String>,
    /// What the window shows below the input line.
    notice: Option<Notice>,
    /// The inputs that came back with another operation, for undo and redo, the
    /// oldest first. They end when the user changes the operation.
    recalls: VecDeque<Recall>,
    /// What was wrong with the line when it was to be calculated last, and the
    /// version of it that was not submitted for this.
    wrong: Option<(SourceVersion, Invalid)>,
    backend: PhantomData<fn() -> B>,
}

impl<B: JobBackend> Calculator<B> {
    /// A calculator with an empty line, an empty history and an empty
    /// result slot, which evaluates and submits its jobs in `session`, a
    /// session of the job layer of its execution port, as
    /// [`Jobs::session`] gives it.
    pub fn new(session: SessionId) -> Calculator<B> {
        Calculator {
            pad: Scratchpad::new(),
            slot: ResultSlot::new(),
            operation: Operation::default(),
            session,
            pending: VecDeque::new(),
            progress_phase: None,
            history_scroll: ScrollSteps::default(),
            result_scroll: ScrollSteps::default(),
            result_side_scroll: ScrollSteps::default(),
            settings: DisplaySettings::default(),
            result_reading: ResultReading::new(),
            result_from_top: None,
            observed_focus: None,
            active_menu: None,
            menu_open_requested: false,
            menu_close_request: None,
            last_menu_error: None,
            last_menu_command: None,
            active_palette: None,
            palette_open_requested: false,
            palette_close_request: None,
            panels: Panels::default(),
            last_palette_error: None,
            last_palette_command: None,
            active_dialog: None,
            dialog_open_requested: false,
            dialog_close_request: None,
            last_dialog_outcome: None,
            appearance: Appearance::STANDARD,
            locale: Locale::En,
            messages: Catalog::builtin(Locale::En).ok(),
            functions: Catalog::functions(Locale::En).ok(),
            selection: Selection::default(),
            entries: Vec::new(),
            clipboard_offer: ClipboardOfferState::new(),
            pending_clipboard_write: None,
            pending_clipboard_paste: None,
            last_copy_error: None,
            last_paste_error: None,
            last_clipboard_media_type: None,
            notice: None,
            recalls: VecDeque::new(),
            wrong: None,
            backend: PhantomData,
        }
    }

    /// Active appearance (contrast mode and font-size scaling tier).
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// Sets the active appearance.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
    }

    /// Toggles between standard and high-contrast appearance and returns the new value.
    pub fn toggle_high_contrast(&mut self) -> Appearance {
        self.appearance = self.appearance.toggle_high_contrast();
        self.appearance
    }

    /// Advances the font-size tier through `FontTier::ALL` and returns the new value.
    pub fn cycle_font_tier(&mut self) -> Appearance {
        self.appearance = self.appearance.cycle_font_tier();
        self.appearance
    }

    /// Active UI locale used for externalized labels.
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Sets the active UI locale used for externalized labels.
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.messages = Catalog::builtin(locale).ok();
        self.functions = Catalog::functions(locale).ok();
        self.show_entries();
    }

    /// How results are shown. The user chooses it for as long as the calculator runs.
    pub const fn settings(&self) -> DisplaySettings {
        self.settings
    }

    /// Shows the result, the history and every later result with `settings`. Nothing is
    /// submitted, and no version changes.
    pub fn set_settings(&mut self, settings: DisplaySettings) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        let mut reading = self.result_reading.clone();
        reading.set_format(self.shown_result(), settings.numbers());
        self.go_on_with(reading);
        self.show_entries();
    }

    /// The text of the message `id`, or `english` when the catalog does not give it.
    fn text(&self, id: MessageId, english: &str) -> String {
        text_of(self.messages.as_ref(), id, english)
    }

    /// Takes any pending request to open the context menu popup surface.
    pub fn take_menu_open_request(&mut self) -> bool {
        std::mem::take(&mut self.menu_open_requested)
    }

    /// Takes any pending request to open the command palette popup surface.
    pub fn take_palette_open_request(&mut self) -> bool {
        std::mem::take(&mut self.palette_open_requested)
    }

    /// Takes any pending request to open the modal Clear Input dialog surface.
    pub fn take_dialog_open_request(&mut self) -> bool {
        std::mem::take(&mut self.dialog_open_requested)
    }

    /// Clears active popup, palette, or dialog state when `lost` was invalidated
    /// by `PlatformEvent::SurfaceLost` (without queueing a teardown RPC for the
    /// already-lost surface). Returns `true` if any auxiliary state was cleared.
    pub fn clear_lost_surface(&mut self, lost: SurfaceId) -> bool {
        let mut cleared = self.forget_panel_on(lost);
        if self.active_menu.as_ref().is_some_and(|m| m.surface == lost) {
            self.active_menu = None;
            self.menu_open_requested = false;
            if self.menu_close_request == Some(lost) {
                self.menu_close_request = None;
            }
            cleared = true;
        }
        if self
            .active_palette
            .as_ref()
            .is_some_and(|p| p.surface == lost)
        {
            self.active_palette = None;
            self.palette_open_requested = false;
            if self.palette_close_request == Some(lost) {
                self.palette_close_request = None;
            }
            self.forget_clipboard_of_query();
            cleared = true;
        }
        if self
            .active_dialog
            .as_ref()
            .is_some_and(|d| d.surface == lost)
        {
            self.active_dialog = None;
            self.dialog_open_requested = false;
            if self.dialog_close_request == Some(lost) {
                self.dialog_close_request = None;
            }
            cleared = true;
        }
        cleared
    }

    /// Drops what is still to be copied from the query of a palette or a panel, or
    /// to be pasted into it, because its surface is gone.
    fn forget_clipboard_of_query(&mut self) {
        let write = self.pending_clipboard_write.as_ref();
        if write.is_some_and(|write| write.target == ClipboardTarget::PaletteQuery) {
            self.pending_clipboard_write = None;
        }
        let paste = self.pending_clipboard_paste;
        if paste.is_some_and(|paste| paste.target == ClipboardTarget::PaletteQuery) {
            self.pending_clipboard_paste = None;
        }
    }

    /// Clears all auxiliary menu, palette, and dialog state when the main
    /// surface itself is lost across a display-server restart.
    pub fn clear_all_aux_on_main_lost(&mut self) {
        self.active_menu = None;
        self.menu_open_requested = false;
        self.menu_close_request = None;
        self.active_palette = None;
        self.palette_open_requested = false;
        self.palette_close_request = None;
        self.panels = Panels::default();
        self.active_dialog = None;
        self.dialog_open_requested = false;
        self.dialog_close_request = None;
        let before = self.selection.place();
        self.selection.clear();
        self.follow_place(before);
        self.clipboard_offer.clear();
        self.pending_clipboard_write = None;
        self.pending_clipboard_paste = None;
    }

    /// Popup surface currently awaiting teardown for a context menu, without
    /// consuming the request.
    pub const fn pending_menu_close_request(&self) -> Option<SurfaceId> {
        self.menu_close_request
    }

    /// Popup surface currently awaiting teardown for a command palette, without
    /// consuming the request.
    pub const fn pending_palette_close_request(&self) -> Option<SurfaceId> {
        self.palette_close_request
    }

    /// Dialog surface currently awaiting teardown, without consuming the request.
    pub const fn pending_dialog_close_request(&self) -> Option<SurfaceId> {
        self.dialog_close_request
    }

    /// Takes any popup surface awaiting teardown after menu close or invalidation.
    pub fn take_menu_close_request(&mut self) -> Option<SurfaceId> {
        self.menu_close_request.take()
    }

    /// Takes any popup surface awaiting teardown after command palette close or
    /// invalidation.
    pub fn take_palette_close_request(&mut self) -> Option<SurfaceId> {
        self.palette_close_request.take()
    }

    /// Takes any dialog surface awaiting teardown after confirmation or cancellation.
    pub fn take_dialog_close_request(&mut self) -> Option<SurfaceId> {
        self.dialog_close_request.take()
    }

    /// Updates the popup viewport in logical pixels used to place an open
    /// submenu and to keep the highlighted menu item scrolled into view. Returns
    /// `true` if changed.
    pub fn set_menu_viewport(&mut self, width: u32, height: u32) -> bool {
        let clamped = (width.max(1), height.max(1));
        if let Some(menu) = self.active_menu.as_mut()
            && menu.viewport != clamped
        {
            menu.viewport = clamped;
            return true;
        }
        false
    }

    /// Updates the popup viewport height in logical pixels used to keep the
    /// highlighted command palette option scrolled into view. Returns `true`
    /// if changed.
    pub fn set_palette_viewport_height(&mut self, height: u32) -> bool {
        let clamped = height.max(1);
        if let Some(palette) = self.active_palette.as_mut()
            && palette.viewport_height != clamped
        {
            palette.viewport_height = clamped;
            return true;
        }
        false
    }

    /// The highlighted root row of the context menu, until the driver has
    /// compared it with the layout.
    pub(crate) fn menu_row_to_compare(&self) -> Option<usize> {
        let menu = self.active_menu.as_ref()?;
        if menu.reveal.is_due(&menu.place(self.appearance)) {
            menu.open.selected_root()
        } else {
            None
        }
    }

    /// Keeps the offset that shows the whole of that row, or `None` when the
    /// layout shows it already. Returns `true` if the menu has to scroll.
    pub(crate) fn menu_row_compared(&mut self, offset: Option<Fx>) -> bool {
        let Some(menu) = self.active_menu.as_mut() else {
            return false;
        };
        menu.reveal.compared = Some((menu.place(self.appearance), offset));
        offset.is_some()
    }

    /// The highlighted row of the open submenu, until the driver has compared it
    /// with the layout.
    pub(crate) fn submenu_row_to_compare(&self) -> Option<usize> {
        let menu = self.active_menu.as_ref()?;
        let (_, row) = menu.open.open_submenu()?;
        if menu
            .submenu_reveal
            .is_due(&menu.submenu_place(self.appearance))
        {
            row
        } else {
            None
        }
    }

    /// Keeps the offset that shows the whole of that row, or `None` when the
    /// layout shows it already. Returns `true` if the submenu has to scroll.
    pub(crate) fn submenu_row_compared(&mut self, offset: Option<Fx>) -> bool {
        let Some(menu) = self.active_menu.as_mut() else {
            return false;
        };
        menu.submenu_reveal.compared = Some((menu.submenu_place(self.appearance), offset));
        offset.is_some()
    }

    /// The highlighted option of the command palette, until the driver has
    /// compared it with the layout.
    pub(crate) fn palette_row_to_compare(&self) -> Option<usize> {
        let palette = self.active_palette.as_ref()?;
        if palette.reveal.is_due(&palette.place(self.appearance)) {
            palette.open.selected_index()
        } else {
            None
        }
    }

    /// Keeps the offset that shows the whole of that option, or `None` when
    /// the layout shows it already. Returns `true` if the palette has to
    /// scroll.
    pub(crate) fn palette_row_compared(&mut self, offset: Option<Fx>) -> bool {
        let Some(palette) = self.active_palette.as_mut() else {
            return false;
        };
        palette.reveal.compared = Some((palette.place(self.appearance), offset));
        offset.is_some()
    }

    /// Currently open interactive context menu, if any.
    pub const fn active_menu(&self) -> Option<&ActiveMenu> {
        self.active_menu.as_ref()
    }

    /// Most recent menu execution error observed by the calculator.
    pub const fn last_menu_error(&self) -> Option<MenuExecError> {
        self.last_menu_error
    }

    /// Most recent command executed through the interactive context menu.
    pub const fn last_menu_command(&self) -> Option<CommandId> {
        self.last_menu_command
    }

    /// Currently open interactive command palette, if any.
    pub const fn active_palette(&self) -> Option<&ActivePalette> {
        self.active_palette.as_ref()
    }

    /// Most recent command palette execution error observed by the calculator.
    pub const fn last_palette_error(&self) -> Option<MenuExecError> {
        self.last_palette_error
    }

    /// Most recent command executed through the interactive command palette.
    pub const fn last_palette_command(&self) -> Option<CommandId> {
        self.last_palette_command
    }

    /// Currently open modal application dialog, if any.
    pub const fn active_dialog(&self) -> Option<&ActiveDialog> {
        self.active_dialog.as_ref()
    }

    /// Most recent modal dialog outcome (`"confirmed"` or `"cancelled"`).
    pub const fn last_dialog_outcome(&self) -> Option<&'static str> {
        self.last_dialog_outcome
    }

    /// Updates the observed main-surface focus generation and immediately
    /// closes any open context menu, command palette or panel whose captured
    /// [`MenuTarget`] is now stale. Returns `true` when any open overlay was
    /// closed by focus invalidation.
    pub fn sync_focus(&mut self, surface: SurfaceId, effective_gen: EffectiveGen) -> bool {
        self.observed_focus = Some((surface, effective_gen));
        let mut invalidated = false;
        if let Some(menu) = self.active_menu.as_mut() {
            let target = menu.open.target();
            if menu.open.sync_focus(surface, effective_gen) {
                let closed_surface = menu.surface;
                self.active_menu = None;
                self.menu_close_request = Some(closed_surface);
                self.last_menu_error = Some(MenuExecError::StaleFocusGen {
                    expected_surface: target.surface,
                    expected_gen: target.effective_gen,
                    actual_surface: surface,
                    actual_gen: effective_gen,
                });
                invalidated = true;
            }
        }
        if let Some(palette) = self.active_palette.as_mut() {
            let target = palette.open.target();
            if palette.open.sync_focus(surface, effective_gen) {
                let closed_surface = palette.surface;
                self.active_palette = None;
                self.palette_close_request = Some(closed_surface);
                self.last_palette_error = Some(MenuExecError::StaleFocusGen {
                    expected_surface: target.surface,
                    expected_gen: target.effective_gen,
                    actual_surface: surface,
                    actual_gen: effective_gen,
                });
                invalidated = true;
            }
        }
        if self
            .active_panel()
            .is_some_and(|active| active.is_stale(surface, effective_gen))
        {
            self.close_panel();
            invalidated = true;
        }
        invalidated
    }

    /// Attaches a live command palette to `popup_surface`, capturing `target`
    /// and building its [`Self::palette_model`] for `profile`.
    pub fn attach_command_palette(
        &mut self,
        popup_surface: SurfaceId,
        target: MenuTarget,
        profile: KeyMapProfile,
    ) {
        self.observed_focus = Some((target.surface, target.effective_gen));
        self.last_palette_error = None;
        let open = OpenPalette::open(self.palette_model(profile), target);
        self.active_palette = Some(ActivePalette {
            surface: popup_surface,
            open,
            query: TextModel::new(),
            profile,
            viewport_height: crate::DEFAULT_PALETTE_SIZE.1,
            reveal: Reveal::new(),
        });
    }

    /// Closes any active command palette (for example after `SurfaceClosed` /
    /// server `PopupDismissed`) without executing a command.
    pub fn close_command_palette(&mut self) {
        if let Some(palette) = self.active_palette.take() {
            self.palette_close_request = Some(palette.surface);
        }
    }

    /// Whether a menu, a palette, a panel or a dialog is open over the window.
    fn has_overlay(&self) -> bool {
        self.active_menu.is_some()
            || self.active_palette.is_some()
            || self.active_panel().is_some()
            || self.active_dialog.is_some()
    }

    /// The query of the open command palette or panel.
    fn open_query(&self) -> Option<&TextModel> {
        let palette = self.active_palette.as_ref().map(|palette| &palette.query);
        palette.or_else(|| Some(self.active_panel()?.panel().query()))
    }

    /// Edits this query with `edit`, which says whether it changed anything, and
    /// filters with the new one. `None` when no query is open.
    fn edit_open_query(&mut self, edit: impl FnOnce(&mut TextModel) -> bool) -> Option<bool> {
        if let Some(palette) = self.active_palette.as_mut() {
            let changed = edit(&mut palette.query);
            if changed {
                palette.open.set_query(palette.query.text());
            }
            return Some(changed);
        }
        self.panels.edit_query(edit)
    }

    /// Asks the driver to copy, cut or paste in this query.
    fn use_clipboard_in_query(&mut self, edit: TextEdit, time: MonoTime) {
        if edit == TextEdit::Paste {
            if let Some(guard) = self.capture_clipboard_guard(ClipboardTarget::PaletteQuery) {
                self.pending_clipboard_paste = Some(ClipboardPasteRequest {
                    target: ClipboardTarget::PaletteQuery,
                    guard,
                    time,
                });
            }
            return;
        }
        match self.build_clipboard_write(edit == TextEdit::Cut, true, time) {
            Ok(request) => {
                self.pending_clipboard_write = Some(request);
                self.last_copy_error = None;
            }
            Err(error) => self.last_copy_error = Some(error),
        }
    }

    /// Attempts to execute the currently highlighted command palette option
    /// against `(current_surface, current_gen)` directly, returning any
    /// [`MenuExecError`] (such as `StaleFocusGen` or `Disabled`).
    pub fn try_execute_palette_at(
        &mut self,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<CommandId, MenuExecError> {
        let Some(palette) = self.active_palette.as_mut() else {
            return Err(MenuExecError::NotExecutable);
        };
        match palette.open.execute_selected(current_surface, current_gen) {
            Ok((cmd_id, _target)) => {
                let surface = palette.surface;
                self.active_palette = None;
                self.palette_close_request = Some(surface);
                self.last_palette_error = None;
                self.last_palette_command = Some(cmd_id);
                Ok(cmd_id)
            }
            Err(err) => {
                self.last_palette_error = Some(err);
                if matches!(err, MenuExecError::StaleFocusGen { .. }) {
                    let surface = palette.surface;
                    self.active_palette = None;
                    self.palette_close_request = Some(surface);
                }
                Err(err)
            }
        }
    }

    /// Attaches a live context menu to `popup_surface`, capturing `target` and
    /// building its [`Self::context_menu_model`] for `profile`.
    pub fn attach_context_menu(
        &mut self,
        popup_surface: SurfaceId,
        target: MenuTarget,
        profile: KeyMapProfile,
    ) {
        self.observed_focus = Some((target.surface, target.effective_gen));
        self.last_menu_error = None;
        let open = OpenMenu::open(self.context_menu_model(profile), target);
        self.active_menu = Some(ActiveMenu {
            surface: popup_surface,
            open,
            profile,
            viewport: crate::DEFAULT_POPUP_SIZE,
            reveal: Reveal::new(),
            submenu_reveal: Reveal::new(),
        });
    }

    /// Closes any active context menu (for example after `SurfaceClosed` /
    /// server `PopupDismissed`) without executing a command.
    pub fn close_context_menu(&mut self) {
        if let Some(menu) = self.active_menu.take() {
            self.menu_close_request = Some(menu.surface);
        }
    }

    /// Attempts to execute the currently highlighted menu item against
    /// `(current_surface, current_gen)` directly, returning any
    /// [`MenuExecError`] (such as `StaleFocusGen` or `Disabled`).
    pub fn try_execute_menu_at(
        &mut self,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<CommandId, MenuExecError> {
        let Some(menu) = self.active_menu.as_mut() else {
            return Err(MenuExecError::NotExecutable);
        };
        match menu.open.execute_selected(current_surface, current_gen) {
            Ok((cmd_id, _target)) => {
                let surface = menu.surface;
                self.active_menu = None;
                self.menu_close_request = Some(surface);
                self.last_menu_error = None;
                self.last_menu_command = Some(cmd_id);
                Ok(cmd_id)
            }
            Err(err) => {
                self.last_menu_error = Some(err);
                if matches!(err, MenuExecError::StaleFocusGen { .. }) {
                    let surface = menu.surface;
                    self.active_menu = None;
                    self.menu_close_request = Some(surface);
                }
                Err(err)
            }
        }
    }

    /// Opens the modal "Clear Input" application dialog on `dialog_surface`.
    pub fn open_clear_dialog(&mut self, dialog_surface: SurfaceId) {
        let detail = format!("Clear expression {}?", self.input().value());
        self.last_dialog_outcome = None;
        self.active_dialog = Some(ActiveDialog {
            surface: dialog_surface,
            title: "Clear Input".to_owned(),
            detail,
            focused_button: 0,
        });
    }

    /// Synchronizes which modal dialog button displays the visual focus ring
    /// (`0` = Clear, `1` = Cancel).
    pub fn set_dialog_focused_button(&mut self, index: usize) {
        if let Some(dlg) = self.active_dialog.as_mut() {
            dlg.focused_button = index.min(1);
        }
    }

    /// Closes any active modal application dialog without modifying the input line.
    pub fn close_dialog(&mut self) {
        if let Some(dlg) = self.active_dialog.take() {
            self.dialog_close_request = Some(dlg.surface);
        }
    }

    /// Where the user is: in the input line, in the result or at an entry of the
    /// history. The focus is there, and copying takes from there.
    pub const fn focused_place(&self) -> FocusPlace {
        self.selection.place()
    }

    /// Whether the result has parts that can be selected. A state and an error have
    /// none.
    pub(crate) fn result_has_parts(&self) -> bool {
        self.shown_result()
            .is_some_and(|item| matches!(item.content, Content::Value(_) | Content::Answer(_)))
    }

    /// The selected entry of the history, if any. It has the focus, and copying
    /// takes from it.
    pub const fn focused_history_entry(&self) -> Option<GroupId> {
        self.selection.entry()
    }

    /// Selects the entry `entry` of the history, to which the focus came, or
    /// none when it came to the input line. An entry that the history no longer
    /// has is as none.
    pub fn set_focused_history_entry(&mut self, entry: Option<GroupId>) {
        self.focus_came(entry.map_or(FocusPlace::Line, FocusPlace::Entry));
    }

    /// Learns that the focus came to `place`. An entry that the history no longer
    /// has is as the input line.
    fn focus_came(&mut self, place: FocusPlace) {
        let before = self.selection.place();
        let place = match place {
            FocusPlace::Entry(id) if self.pad.entry(id).is_none() => FocusPlace::Line,
            place => place,
        };
        self.selection.focus_came(place);
        self.follow_place(before);
    }

    /// Selects the whole value when the user is in the result and nothing of it is
    /// selected, and nothing when they have left it, from the place `before`. A result
    /// without parts sends them to the input line.
    fn follow_place(&mut self, before: FocusPlace) {
        if self.selection.place() != FocusPlace::Result {
            if before == FocusPlace::Result {
                self.result_reading.deselect();
            }
            return;
        }
        if self.result_reading.selected().is_none() {
            let mut reading = self.result_reading.clone();
            let shown = self.shown_result();
            if shown.is_some_and(|item| reading.select_value(item)) {
                self.result_reading = reading;
            } else {
                self.selection.clear();
            }
        }
    }

    /// Learns that the focus is where the selection is, so that the next key
    /// counts where it is pressed.
    pub(crate) fn focus_followed(&mut self) {
        self.selection.focus_followed();
    }

    /// Learns that the history was laid out at `place`, with the entry
    /// `selected` in view.
    pub(crate) fn history_laid_out(&mut self, place: &ListPlace, selected: Option<GroupId>) {
        self.selection.laid_out(place, selected, self.pad.history());
    }

    /// Moves in the history after a key that was pressed at `place`.
    fn move_in_history(&mut self, place: FocusPlace, to: HistoryMove) {
        let at = self.selection.at(place);
        let inside = at.entry();
        let inside = inside.and_then(|id| self.selection.step_inside(id, to));
        if let Some(step) = inside {
            self.history_scroll.push(step);
            return;
        }
        let next = match (at, to) {
            (_, HistoryMove::Scroll(step)) => {
                self.history_scroll.push(step);
                None
            }
            (FocusPlace::Line, HistoryMove::Older) => {
                self.selection.first_in_view(self.pad.history())
            }
            (FocusPlace::Entry(id), HistoryMove::Older) => self.pad.entry_before(id).or(Some(id)),
            (FocusPlace::Entry(id), HistoryMove::Newer) => self.pad.entry_after(id),
            (FocusPlace::Line, HistoryMove::Newer) | (FocusPlace::Result, _) => None,
        };
        // The part of the result stays selected while the history scrolls.
        let next = match at {
            FocusPlace::Result => at,
            _ => next.map_or(FocusPlace::Line, FocusPlace::Entry),
        };
        self.selection.go(at, next);
    }

    /// Scrolls the history by `step`, chosen in a menu or the palette.
    fn scroll_history(&mut self, step: ScrollStep) {
        self.move_in_history(self.selection.place(), HistoryMove::Scroll(step));
    }

    /// Makes what the window shows of the entries that are new, or that ended,
    /// since the last time, and selects none when the selected one is gone.
    fn show_entries(&mut self) {
        let before = std::mem::take(&mut self.entries);
        let format = self.settings.numbers();
        self.entries = history::shown_entries(self.pad.history(), self.locale, format, before);
        let selected = self.selection.entry();
        if selected.is_some_and(|id| self.pad.entry(id).is_none()) {
            self.selection.clear();
        }
    }

    /// Live mirror of advertised clipboard media types synced from the platform.
    pub const fn clipboard_offer(&self) -> &ClipboardOfferState {
        &self.clipboard_offer
    }

    /// Updates the cached clipboard offer media types from the platform driver,
    /// returning `true` if the offered list changed.
    pub fn sync_clipboard_offer(&mut self, offered: &[String]) -> bool {
        self.clipboard_offer.update(offered)
    }

    /// Most recent clipboard copy/cut error observed by the calculator.
    pub const fn last_copy_error(&self) -> Option<CopyError> {
        self.last_copy_error
    }

    /// Most recent clipboard paste error observed by the calculator.
    pub const fn last_paste_error(&self) -> Option<PasteError> {
        self.last_paste_error
    }

    /// Most recently negotiated clipboard media type applied on paste.
    pub fn last_clipboard_media_type(&self) -> Option<&str> {
        self.last_clipboard_media_type.as_deref()
    }

    /// Takes any pending clipboard write emitted by `Copy` or `Cut`.
    pub fn take_clipboard_write_request(&mut self) -> Option<ClipboardWriteRequest> {
        self.pending_clipboard_write.take()
    }

    /// Takes any pending clipboard paste request queued during `update`.
    pub fn take_clipboard_paste_request(&mut self) -> Option<ClipboardPasteRequest> {
        self.pending_clipboard_paste.take()
    }

    /// Captures the current editable-buffer version and selection/cursor guard
    /// for `target`, or `None` when the target is not currently mounted.
    fn capture_clipboard_guard(&self, target: ClipboardTarget) -> Option<ClipboardSourceGuard> {
        match target {
            ClipboardTarget::Formula => Some(ClipboardSourceGuard::Formula {
                version: self.pad.line().version(),
                selection: self.pad.line().selection().map(|s| s.fragment()),
                cursor: self.pad.line().cursor(),
            }),
            ClipboardTarget::PaletteQuery => {
                self.open_query()
                    .map(|query| ClipboardSourceGuard::PaletteQuery {
                        version: query.version(),
                        selection: query.selection(),
                    })
            }
            ClipboardTarget::ResultView | ClipboardTarget::HistoryEntry(_) => None,
        }
    }

    /// Returns whether `target` still matches the version and selection/cursor
    /// snapshot in `guard`.
    pub fn clipboard_guard_matches(
        &self,
        target: ClipboardTarget,
        guard: Option<ClipboardSourceGuard>,
    ) -> bool {
        match (target, guard) {
            (
                ClipboardTarget::Formula,
                Some(ClipboardSourceGuard::Formula {
                    version,
                    selection,
                    cursor,
                }),
            ) => {
                self.pad.line().version() == version
                    && self.pad.line().selection().map(|s| s.fragment()) == selection
                    && self.pad.line().cursor() == cursor
            }
            (
                ClipboardTarget::PaletteQuery,
                Some(ClipboardSourceGuard::PaletteQuery { version, selection }),
            ) => self
                .open_query()
                .is_some_and(|query| query.version() == version && query.selection() == selection),
            (ClipboardTarget::ResultView | ClipboardTarget::HistoryEntry(_), None) => true,
            _ => false,
        }
    }

    /// Validates a queued [`ClipboardWriteRequest`] immediately before calling
    /// `ClipboardPort::set_clipboard`: for `Cut`, rejects if the source
    /// buffer/selection mutated later in the same event batch.
    pub fn validate_clipboard_write(
        &mut self,
        request: &ClipboardWriteRequest,
    ) -> Result<(), CopyError> {
        if request.cut_on_success && !self.clipboard_guard_matches(request.target, request.guard) {
            self.last_copy_error = Some(CopyError::Stale);
            return Err(CopyError::Stale);
        }
        Ok(())
    }

    /// The copy of the selected part when the user is in the result, and else of the
    /// exact value that the `ResultView` shows. A line that was changed after its
    /// result is copied itself then, and the stale result only when the line is empty.
    fn result_copy(&self) -> Option<Copied> {
        if self.selection.place() == FocusPlace::Result {
            let part = self.result_reading.selected()?;
            return part_copy(self.shown_result()?, &self.result_reading, part);
        }
        let item = match self
            .slot
            .shown(self.pad.versions(), self.pad.latest().as_ref())
        {
            Shown::Current(item) => item,
            Shown::Stale(item) if self.pad.line().items().is_empty() => item,
            _ => return None,
        };
        value_copy(item, &self.result_reading)
    }

    /// The copy of the history entry `id`: its exact value, or its submitted input
    /// expression when it has none.
    fn history_entry_copy(&self, id: GroupId) -> Option<Copied> {
        if let Some(copied) = self.history_value_copy(id) {
            return Some(copied);
        }
        let entry = self.pad.entry(id)?;
        let start = input_start(entry.operation());
        let text = formula_items_text(&entry.input().content(), start);
        (!text.is_empty()).then(|| Copied {
            is_formula: is_formula(&text, start),
            text,
            is_shortened: false,
        })
    }

    /// The copy of the value of the history entry `id`, which leaves out at least what a
    /// result with nothing opened does in the notation that is chosen.
    fn history_value_copy(&self, id: GroupId) -> Option<Copied> {
        let item = shown_item(self.pad.entry(id)?)?;
        let mut reading = ResultReading::new();
        reading.set_format(None, self.settings.numbers());
        value_copy(&item, &reading)
    }

    /// Learns that the clipboard took the copy of the history entry `id`, whose lines
    /// were `laid` out as [`ShownEntry::is_shortened`] reads them, and says below the line
    /// that it is whole when the entry shows it in part. Returns whether it says so.
    pub(crate) fn history_entry_was_copied(&mut self, id: GroupId, laid: &[Option<bool>]) -> bool {
        let value = self.history_value_copy(id);
        let shown = self.entries.iter().find(|shown| shown.id() == id);
        let is_shortened = shown
            .and_then(|shown| shown.is_shortened(value.is_some(), laid))
            // An entry that is not in view is not laid out.
            .unwrap_or_else(|| value.is_some_and(|value| value.is_shortened));
        if is_shortened {
            self.notice = Some(Notice::CopiedWhole);
        }
        is_shortened
    }

    /// Whether `COPY` is currently enabled for the active source control.
    pub fn can_copy(&self) -> bool {
        if let Some(query) = self.open_query() {
            return !query.is_empty();
        }
        if let Some(id) = self.selection.entry()
            && self.pad.entry(id).is_some()
        {
            return self.history_entry_copy(id).is_some();
        }
        if self
            .pad
            .line()
            .selection()
            .is_some_and(|sel| !sel.fragment().is_empty())
        {
            return true;
        }
        if self.result_copy().is_some() {
            return true;
        }
        !self.pad.line().items().is_empty()
    }

    /// Whether `CUT` is currently enabled (active source is editable and
    /// non-empty).
    pub fn can_cut(&self) -> bool {
        if let Some(query) = self.open_query() {
            return !query.is_empty();
        }
        if let Some(id) = self.selection.entry()
            && self.pad.entry(id).is_some()
        {
            return false;
        }
        if self.selection.place() == FocusPlace::Result {
            return false;
        }
        if self
            .pad
            .line()
            .selection()
            .is_some_and(|sel| !sel.fragment().is_empty())
        {
            return true;
        }
        if self.result_copy().is_some() {
            return false;
        }
        !self.pad.line().items().is_empty()
    }

    /// Whether `PASTE` is currently enabled (the live clipboard offer includes
    /// a media type supported by the active target control).
    pub fn can_paste(&self) -> bool {
        if self.open_query().is_some() {
            self.clipboard_offer.supports_any(&[MIME_TEXT_PLAIN])
        } else {
            self.clipboard_offer
                .supports_any(&[MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN])
        }
    }

    fn build_clipboard_write(
        &self,
        cut: bool,
        explicit_palette: bool,
        time: MonoTime,
    ) -> Result<ClipboardWriteRequest, CopyError> {
        if explicit_palette || self.open_query().is_some() {
            let Some(query) = self.open_query() else {
                return Err(CopyError::NothingToCopy);
            };
            let snapshot = text_model_copy_snapshot(query)?;
            let guard = Some(ClipboardSourceGuard::PaletteQuery {
                version: query.version(),
                selection: query.selection(),
            });
            return Ok(ClipboardWriteRequest {
                target: ClipboardTarget::PaletteQuery,
                snapshot,
                cut_on_success: cut,
                guard,
                time,
            });
        }
        if let Some(id) = self.selection.entry()
            && self.pad.entry(id).is_some()
        {
            if cut {
                return Err(CopyError::ReadOnly);
            }
            let copied = self.history_entry_copy(id);
            return Ok(ClipboardWriteRequest {
                target: ClipboardTarget::HistoryEntry(id),
                snapshot: snapshot_of(&copied.ok_or(CopyError::NothingToCopy)?)?,
                cut_on_success: false,
                guard: None,
                time,
            });
        }
        let is_in_result = self.selection.place() == FocusPlace::Result;
        if !is_in_result
            && let Some(sel) = self.pad.line().selection()
            && !sel.fragment().is_empty()
        {
            return self.line_write_request(sel.fragment(), self.start_at_cursor(), cut, time);
        }
        if let Some(copied) = self.result_copy() {
            if cut {
                return Err(CopyError::ReadOnly);
            }
            return Ok(ClipboardWriteRequest {
                target: ClipboardTarget::ResultView,
                snapshot: snapshot_of(&copied)?,
                cut_on_success: false,
                guard: None,
                time,
            });
        }
        if !self.pad.line().items().is_empty() {
            let whole = self.pad.line().snapshot().line();
            return self.line_write_request(whole, self.operation.start(), cut, time);
        }
        Err(CopyError::NothingToCopy)
    }

    /// The write of the part `fragment` of the line, which is read from `start`, or
    /// why it is not written: it has a hole of the line, or its text is too long.
    fn line_write_request(
        &self,
        fragment: Fragment,
        start: Start,
        cut: bool,
        time: MonoTime,
    ) -> Result<ClipboardWriteRequest, CopyError> {
        let line = self.pad.line().snapshot();
        let items = line.content_of(fragment).ok_or(CopyError::NothingToCopy)?;
        let text = formula_items_text(&items, start);
        // The text has nothing that shows a hole, and can be that of another formula: `x`
        // beside a fraction misses a sign, and its text is a call.
        if has_hole_of(&line, self.operation.start(), fragment, start) {
            return Err(CopyError::HasHole);
        }
        Ok(ClipboardWriteRequest {
            target: ClipboardTarget::Formula,
            snapshot: snapshot_of(&Copied {
                is_formula: is_formula(&text, start),
                text,
                is_shortened: false,
            })?,
            cut_on_success: cut,
            guard: self.capture_clipboard_guard(ClipboardTarget::Formula),
            time,
        })
    }

    /// Queues the write of the active source to the clipboard, or says below the line
    /// why nothing is copied.
    fn copy_or_cut(&mut self, cut: bool, time: MonoTime) {
        let request = self.build_clipboard_write(cut, false, time);
        self.last_copy_error = request.as_ref().err().copied();
        let is_shortened = |copied: Option<Copied>| copied.is_some_and(|own| own.is_shortened);
        let notice = match &request {
            Ok(request) => match request.target {
                ClipboardTarget::ResultView => is_shortened(self.result_copy()),
                // What an entry leaves out is known when it is laid out.
                ClipboardTarget::HistoryEntry(_)
                | ClipboardTarget::Formula
                | ClipboardTarget::PaletteQuery => false,
            }
            .then_some(Notice::CopiedWhole),
            Err(CopyError::TooLarge { bytes, limit }) => Some(Notice::NotCopiedLong {
                bytes: *bytes,
                limit: *limit,
            }),
            Err(CopyError::HasHole) => Some(Notice::NotCopiedHole),
            Err(_) => None,
        };
        self.notice = notice.or(self.notice.take());
        if let Ok(request) = request {
            self.pending_clipboard_write = Some(request);
        }
    }

    /// Completes a clipboard write after `ClipboardPort::set_clipboard` returns.
    ///
    /// For `Cut` (`cut_on_success == true`), deletes the source range as a
    /// single atomic undoable edit ONLY when `result` is `Ok(())` and `guard`
    /// still matches the source buffer/selection captured when `Cut` was
    /// queued. Any error or mismatch records `last_copy_error` and leaves source
    /// text intact. Returns `true` when the window shows something else then:
    /// the source range is gone, or the line refused to lose it.
    pub fn commit_clipboard_write(
        &mut self,
        target: ClipboardTarget,
        guard: Option<ClipboardSourceGuard>,
        result: Result<(), PlatformError>,
        cut_on_success: bool,
        time: MonoTime,
    ) -> bool {
        if let Err(err) = result {
            self.last_copy_error = Some(CopyError::Platform(err));
            // Nothing was copied, neither in full nor in part.
            let said = self
                .notice
                .take_if(|notice| matches!(notice, Notice::CopiedWhole));
            return said.is_some();
        }
        if !cut_on_success {
            self.last_copy_error = None;
            return false;
        }
        if !self.clipboard_guard_matches(target, guard) {
            self.last_copy_error = Some(CopyError::Stale);
            return false;
        }
        self.last_copy_error = None;
        match target {
            ClipboardTarget::Formula => {
                let before = self.pad.line().version();
                let done = if self.pad.line().selection().is_some() {
                    self.pad.delete_backward_at(time)
                } else {
                    self.pad.clear_at(time)
                };
                let refused = done.is_err();
                self.show_refusal(done);
                refused || self.pad.line().version() != before
            }
            ClipboardTarget::PaletteQuery => {
                let cut = |query: &mut TextModel| {
                    let had_selection = query.has_selection();
                    commit_text_model_cut(query, had_selection, time)
                };
                let Some(changed) = self.edit_open_query(cut) else {
                    self.last_copy_error = Some(CopyError::Stale);
                    return false;
                };
                changed
            }
            ClipboardTarget::ResultView | ClipboardTarget::HistoryEntry(_) => false,
        }
    }

    /// Negotiates the clipboard media type for a pending paste against the
    /// freshly synced [`Self::clipboard_offer`], rejecting stale targets whose
    /// buffer or selection mutated later in the same event batch.
    pub fn prepare_clipboard_read(
        &mut self,
        request: ClipboardPasteRequest,
    ) -> Result<ClipboardReadRequest, PasteError> {
        if !self.clipboard_guard_matches(request.target, Some(request.guard)) {
            self.last_paste_error = Some(PasteError::Stale);
            return Err(PasteError::Stale);
        }
        let offered = self.clipboard_offer.types();
        if offered.is_empty() {
            self.last_paste_error = Some(PasteError::Empty);
            return Err(PasteError::Empty);
        }
        let preferred: &[&str] = match request.target {
            ClipboardTarget::PaletteQuery => &[MIME_TEXT_PLAIN],
            _ => &[MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN],
        };
        let Some(wanted) = negotiate_paste_type(offered, preferred) else {
            self.last_paste_error = Some(PasteError::UnknownFormat);
            return Err(PasteError::UnknownFormat);
        };
        Ok(ClipboardReadRequest {
            target: request.target,
            guard: request.guard,
            wanted_type: wanted.to_owned(),
            time: request.time,
        })
    }

    /// Applies the `ClipboardPort::get_clipboard` result to `target`, recording
    /// an atomic undo step on success and leaving target state untouched on any
    /// staleness, validation, or platform error.
    pub fn apply_clipboard_paste(
        &mut self,
        target: ClipboardTarget,
        guard: ClipboardSourceGuard,
        wanted_type: &str,
        result: Result<Option<ClipboardData>, PlatformError>,
        time: MonoTime,
    ) -> Result<bool, PasteError> {
        if !self.clipboard_guard_matches(target, Some(guard)) {
            self.last_paste_error = Some(PasteError::Stale);
            return Err(PasteError::Stale);
        }
        let data = match result {
            Ok(Some(data)) => data,
            Ok(None) => {
                self.last_paste_error = Some(PasteError::Empty);
                return Err(PasteError::Empty);
            }
            Err(err) => {
                self.last_paste_error = Some(PasteError::Platform(err));
                return Err(PasteError::Platform(err));
            }
        };
        let Ok(text) = std::str::from_utf8(&data.bytes) else {
            self.last_paste_error = Some(PasteError::InvalidUtf8);
            return Err(PasteError::InvalidUtf8);
        };
        match target {
            ClipboardTarget::PaletteQuery => {
                let mut is_taken = true;
                let pasted = self.edit_open_query(|query| {
                    let done = query.try_replace_selection(text, time);
                    is_taken = done.is_ok();
                    done.unwrap_or(false)
                });
                let Some(changed) = pasted else {
                    self.last_paste_error = Some(PasteError::Stale);
                    return Err(PasteError::Stale);
                };
                if !is_taken {
                    self.last_paste_error = Some(PasteError::Rejected);
                    return Err(PasteError::Rejected);
                }
                self.last_paste_error = None;
                self.last_clipboard_media_type = Some(wanted_type.to_owned());
                Ok(changed)
            }
            ClipboardTarget::Formula
            | ClipboardTarget::ResultView
            | ClipboardTarget::HistoryEntry(_) => {
                let before = self.pad.line().version();
                let inserted = read_line(text, self.start_at_cursor()).and_then(|line| {
                    let inserted = self.pad.insert_fragment_at(&line, line.line(), time);
                    inserted.map_err(NotPasted::Rejected)
                });
                if let Err(reason) = inserted {
                    let error = match reason {
                        NotPasted::Incomplete => PasteError::ReadBackFailed,
                        NotPasted::Rejected(rejected) => {
                            self.notice = Some(Notice::Refused(rejected));
                            PasteError::Rejected
                        }
                    };
                    self.last_paste_error = Some(error);
                    return Err(error);
                }
                self.last_paste_error = None;
                self.last_clipboard_media_type = Some(wanted_type.to_owned());
                Ok(self.pad.line().version() != before)
            }
        }
    }

    /// Why the command `id` cannot run now, or `None` when it can.
    ///
    /// A running job blocks no command while the job layer has a place left,
    /// because the line can be edited and submitted again while it runs. The
    /// commands of the clipboard have conditions of their own, which depend on
    /// their source or target. The commands of a history entry are for the one at
    /// `place`.
    fn blocked(&self, id: CommandId, place: FocusPlace) -> Option<Blocked> {
        let line = self.pad.line();
        let entry = place.entry();
        match id {
            EVALUATE_SELECTION | CLEAR_LINE if line.items().is_empty() => Some(Blocked::LineEmpty),
            EVALUATE_SELECTION
                if convert_from(&line.snapshot(), self.operation.start()).is_err() =>
            {
                Some(Blocked::LineIncomplete)
            }
            EVALUATE_SELECTION if !self.pad.has_room(JOBS, self.unanswered()) => {
                Some(Blocked::NoRoom)
            }
            CANCEL_JOB if self.pad.is_cancelling() => Some(Blocked::Cancelling),
            CANCEL_JOB if self.pad.cancel_target().is_none() => Some(Blocked::NoJob),
            UNDO if !self.pad.can_undo() => Some(Blocked::NothingToUndo),
            REDO if !self.pad.can_redo() => Some(Blocked::NothingToRedo),
            CLEAR_HISTORY if self.pad.history().is_empty() => Some(Blocked::HistoryEmpty),
            REUSE_RESULT if place == FocusPlace::Result => self.part_to_reuse().err(),
            id if display::Change::of(id) == Some(display::Change::NotSupported) => {
                Some(Blocked::NotSupported)
            }
            REUSE_RESULT => entry.map_or(Some(Blocked::NoEntry), |entry| {
                let refused = self.pad.can_reuse(entry, EntryPart::Result).err()?;
                Some(Blocked::from_reuse(&refused))
            }),
            REUSE_INPUT | DELETE_ENTRY if entry.is_none_or(|id| self.pad.entry(id).is_none()) => {
                Some(Blocked::NoEntry)
            }
            _ => None,
        }
    }

    /// Whether the current input line can be submitted for evaluation right
    /// now. A running job does not prevent it, because several jobs can run at
    /// once, up to the places of the job layer.
    pub fn can_evaluate(&self) -> bool {
        self.blocked(EVALUATE_SELECTION, FocusPlace::Line).is_none()
    }

    /// The number of jobs that were submitted and have no answer yet.
    fn unanswered(&self) -> usize {
        self.pending.iter().map(Pending::jobs).sum()
    }

    /// Whether the user can go back to the calculation of the entry `id` of the
    /// history.
    pub fn can_reuse_input(&self, id: GroupId) -> bool {
        self.blocked(REUSE_INPUT, FocusPlace::Entry(id)).is_none()
    }

    /// Whether the line takes the result of the entry `id` of the history at its
    /// cursor now.
    pub fn can_reuse_result(&self, id: GroupId) -> bool {
        self.blocked(REUSE_RESULT, FocusPlace::Entry(id)).is_none()
    }

    /// Derives the live [`CommandState`] table of the calculator for `profile`
    /// directly from the current Scratchpad, job, and operation state, with the
    /// names of the commands and the reasons of the disabled ones in the active
    /// [`Locale`].
    ///
    /// This table is the single source of truth consumed by [`Self::menu_model`],
    /// [`Self::edit_menu_model`], [`Self::operation_menu_model`], and
    /// [`Self::history_entry_menu_model`]. The commands of a history entry are for
    /// the selected one.
    pub fn command_states(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        self.command_states_at(self.selection.place(), profile)
    }

    /// The table with the commands of a history entry or of the result for `place`.
    fn command_states_at(&self, place: FocusPlace, profile: KeyMapProfile) -> Vec<CommandState> {
        let text = |id, english: &str| self.text(id, english);
        let state = |id: CommandId, label: String| {
            let keys = match id {
                REUSE_RESULT | DELETE_ENTRY => HISTORY_ENTRY_BINDINGS,
                _ => BINDINGS,
            };
            let state = CommandState::new(id, label).with_profile_shortcut(profile, keys);
            match self.blocked(id, place).map(Blocked::reason) {
                Some((message, english)) => state.disabled_because(text(message, english)),
                None => state,
            }
        };
        let (undo, undo_english) = undo_label(self.pad.next_undo());
        let (redo, redo_english) = redo_label(self.pad.next_redo());
        let mut states = vec![
            state(EVALUATE_SELECTION, text(MessageId::CmdEvaluate, "Evaluate")),
            state(CANCEL_JOB, text(MessageId::CmdCancel, "Cancel")),
            state(UNDO, text(undo, undo_english)),
            state(REDO, text(redo, redo_english)),
            state(COPY, text(MessageId::CmdCopy, "Copy")).enabled(self.can_copy()),
            state(CUT, text(MessageId::CmdCut, "Cut")).enabled(self.can_cut()),
            state(PASTE, text(MessageId::CmdPaste, "Paste")).enabled(self.can_paste()),
            state(
                OPEN_CONTEXT_MENU,
                text(MessageId::CmdContextMenu, "Context Menu"),
            ),
            state(
                SWITCH_OPERATION,
                text(MessageId::CmdSwitchOperation, "Switch Operation"),
            ),
            state(CLEAR_LINE, text(MessageId::CmdClearLine, "Clear Line")),
            state(
                OPEN_TEMPLATES,
                text(MessageId::CmdInsertTemplate, "Insert Template"),
            ),
            state(
                OPEN_FUNCTIONS,
                text(MessageId::CmdInsertFunction, "Insert Function"),
            ),
            state(
                REUSE_RESULT,
                text(MessageId::CmdReuseResult, "Reuse Result"),
            ),
            state(REUSE_INPUT, text(MessageId::CmdReuseInput, "Reuse Input")),
            state(
                DELETE_ENTRY,
                text(MessageId::CmdDeleteEntry, "Delete Entry"),
            ),
            state(
                CLEAR_HISTORY,
                text(MessageId::CmdClearHistory, "Clear History"),
            ),
            // The keys of these two select an entry of the history instead.
            state(SCROLL_UP, text(MessageId::CmdScrollUp, "Scroll Up")).shortcut(None),
            state(SCROLL_DOWN, text(MessageId::CmdScrollDown, "Scroll Down")).shortcut(None),
            state(SCROLL_PAGE_UP, text(MessageId::CmdPageUp, "Page Up")),
            state(SCROLL_PAGE_DOWN, text(MessageId::CmdPageDown, "Page Down")),
            state(
                SCROLL_RESULT_UP,
                text(MessageId::CmdScrollResultUp, "Scroll Result Up"),
            ),
            state(
                SCROLL_RESULT_DOWN,
                text(MessageId::CmdScrollResultDown, "Scroll Result Down"),
            ),
            state(
                SCROLL_RESULT_PAGE_UP,
                text(MessageId::CmdScrollResultPageUp, "Scroll Result Page Up"),
            ),
            state(
                SCROLL_RESULT_PAGE_DOWN,
                text(
                    MessageId::CmdScrollResultPageDown,
                    "Scroll Result Page Down",
                ),
            ),
            state(
                SCROLL_RESULT_LEFT,
                text(MessageId::CmdScrollResultLeft, "Scroll Result Left"),
            ),
            state(
                SCROLL_RESULT_RIGHT,
                text(MessageId::CmdScrollResultRight, "Scroll Result Right"),
            ),
            state(
                NEXT_OMISSION,
                text(MessageId::CmdNextOmission, "Next Omission"),
            ),
            state(
                PREVIOUS_OMISSION,
                text(MessageId::CmdPreviousOmission, "Previous Omission"),
            ),
            state(SHOW_MORE, text(MessageId::CmdShowMore, "Show More")),
            state(SHOW_LESS, text(MessageId::CmdShowLess, "Show Less")),
            state(
                TOGGLE_HIGH_CONTRAST,
                text(MessageId::CmdToggleHighContrast, "Toggle High Contrast"),
            )
            .checked(self.appearance.contrast == ContrastMode::HighContrast),
            state(
                CYCLE_FONT_TIER,
                text(MessageId::CmdCycleFontTier, "Next Font Size"),
            ),
        ];
        states.extend(Operation::ALL.map(|operation| {
            let (message, english) = operation.label();
            state(operation.command(), text(message, english)).checked(self.operation == operation)
        }));
        states.extend(display::states(self.settings, |id, message, english| {
            state(id, text(message, english))
        }));
        states
    }

    /// Returns the command-palette entries of the calculator for `profile`,
    /// sourced directly from [`Self::command_states`] so palette and menu
    /// states stay identical.
    ///
    /// Includes the calculator's user-invocable semantic commands, with those of
    /// the selected entry of the history, the commands that move in the result, those
    /// that choose how it is shown, those that open the panels of templates and
    /// functions and the appearance commands,
    /// excluding the openers of menus and of the palette, the scroll commands of the
    /// history, and shell commands.
    pub fn palette_commands(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        self.command_states(profile)
            .into_iter()
            .filter(|st| {
                Operation::selected_by(st.id).is_some()
                    || result_move(st.id).is_some()
                    || display::Change::of(st.id).is_some()
                    || matches!(
                        st.id,
                        EVALUATE_SELECTION
                            | CANCEL_JOB
                            | UNDO
                            | REDO
                            | SWITCH_OPERATION
                            | CLEAR_LINE
                            | OPEN_TEMPLATES
                            | OPEN_FUNCTIONS
                            | REUSE_RESULT
                            | REUSE_INPUT
                            | DELETE_ENTRY
                            | CLEAR_HISTORY
                            | TOGGLE_HIGH_CONTRAST
                            | CYCLE_FONT_TIER
                    )
            })
            .collect()
    }

    /// Builds the calculator's [`CommandPaletteModel`] for `profile` with the
    /// localized palette title from the active [`Locale`]. The commands that
    /// remove something are the last ones, so that `Enter` right after the palette
    /// opened does not run one.
    pub fn palette_model(&self, profile: KeyMapProfile) -> CommandPaletteModel {
        let title = self.text(MessageId::PaletteTitle, "Command Palette");
        let commands = self.palette_commands(profile);
        CommandPaletteModel::new(title, commands).with_last(&[
            DELETE_ENTRY,
            CLEAR_LINE,
            CLEAR_HISTORY,
        ])
    }

    /// Builds the primary context [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`.
    pub fn menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            act(CANCEL_JOB),
            act(UNDO),
            act(REDO),
            act(OPEN_CONTEXT_MENU),
            MenuItem::Separator,
            operation_submenu(text(MessageId::MenuOperation, "Operation"), &states),
            display::submenu(text(MessageId::MenuDisplay, "Display"), &states),
            act(OPEN_TEMPLATES),
            act(OPEN_FUNCTIONS),
            MenuItem::Separator,
            act(SCROLL_UP),
            act(SCROLL_DOWN),
            MenuItem::Separator,
            act(CLEAR_HISTORY),
        ];
        titled_menu(text(MessageId::CalcWindowTitle, "Calculator"), items)
    }

    /// Builds the interactive popup context [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`, replacing the redundant
    /// `Context Menu` action with `Clear Line` (which opens the modal
    /// `"Clear Input"` dialog).
    pub fn popup_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            act(CANCEL_JOB),
            act(UNDO),
            act(REDO),
            act(CLEAR_LINE),
            MenuItem::Separator,
            operation_submenu(text(MessageId::MenuOperation, "Operation"), &states),
            display::submenu(text(MessageId::MenuDisplay, "Display"), &states),
            act(OPEN_TEMPLATES),
            act(OPEN_FUNCTIONS),
            MenuItem::Separator,
            act(SCROLL_UP),
            act(SCROLL_DOWN),
            MenuItem::Separator,
            act(CLEAR_HISTORY),
        ];
        titled_menu(text(MessageId::CalcWindowTitle, "Calculator"), items)
    }

    /// Builds the clipboard [`MenuModel`] (`Copy`, `Cut`, `Paste`) directly
    /// from [`Self::command_states`] for `profile`.
    pub fn clipboard_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        titled_menu(
            text(MessageId::MenuClipboard, "Clipboard"),
            vec![act(COPY), act(CUT), act(PASTE)],
        )
    }

    /// Builds the edit [`MenuModel`] (Evaluate, Cancel, Undo, Redo, Clear Line)
    /// directly from [`Self::command_states`] for `profile`.
    pub fn edit_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            act(CANCEL_JOB),
            act(UNDO),
            act(REDO),
            act(CLEAR_LINE),
        ];
        titled_menu(text(MessageId::CalcWindowTitle, "Calculator"), items)
    }

    /// Builds the operation-selector [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`.
    pub fn operation_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            MenuItem::Separator,
            operation_submenu(text(MessageId::MenuOperation, "Operation"), &states),
        ];
        titled_menu(text(MessageId::CalcWindowTitle, "Calculator"), items)
    }

    /// The menu that [`OPEN_CONTEXT_MENU`] opens now: that of the result while a part
    /// of it is selected, that of the selected entry of the history, or without either
    /// [`Self::popup_menu_model`].
    pub fn context_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        match self.selection.place() {
            FocusPlace::Line => self.popup_menu_model(profile),
            FocusPlace::Result => self.result_menu_model(profile),
            FocusPlace::Entry(entry) => self.history_entry_menu_model(entry, profile),
        }
    }

    /// Builds the context [`MenuModel`] of the result, with the states of
    /// [`Self::command_states`] for the selected part of it.
    fn result_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let states = self.command_states_at(FocusPlace::Result, profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(REUSE_RESULT),
            MenuItem::Separator,
            act(SHOW_MORE),
            act(SHOW_LESS),
            act(NEXT_OMISSION),
            act(PREVIOUS_OMISSION),
            MenuItem::Separator,
            act(UNDO),
            act(REDO),
        ];
        titled_menu(self.text(MessageId::CalcResultLabel, "Result"), items)
    }

    /// Builds the context [`MenuModel`] of the entry `entry_id` of the history,
    /// with the states of [`Self::command_states`] for this entry.
    pub fn history_entry_menu_model(&self, entry_id: GroupId, profile: KeyMapProfile) -> MenuModel {
        let text = |id, english: &str| self.text(id, english);
        let states = self.command_states_at(FocusPlace::Entry(entry_id), profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(REUSE_RESULT),
            act(REUSE_INPUT),
            act(DELETE_ENTRY),
            act(CLEAR_HISTORY),
            MenuItem::Separator,
            act(UNDO),
            act(REDO),
            MenuItem::Separator,
            MenuItem::submenu(
                text(MessageId::MenuScroll, "Scroll"),
                true,
                vec![
                    act(SCROLL_UP),
                    act(SCROLL_DOWN),
                    act(SCROLL_PAGE_UP),
                    act(SCROLL_PAGE_DOWN),
                ],
            ),
        ];
        titled_menu(text(MessageId::MenuHistoryEntry, "History Entry"), items)
    }

    /// Whether a job of any submission has not ended, also when its entry has
    /// left the history.
    pub fn has_running_job(&self) -> bool {
        self.pad.has_running_job()
    }

    /// Current indeterminate progress indicator phase (`0..=100`) driven by
    /// `FrameClock`, or `None` when idle or un-animated.
    pub const fn progress_phase(&self) -> Option<u8> {
        self.progress_phase
    }

    /// Updates the indeterminate progress indicator phase (`0..=100`) from a
    /// `FrameClock` tick, or clears it with `None` when no job is running.
    pub fn set_progress_phase(&mut self, phase: Option<u8>) {
        self.progress_phase = phase.map(|p| p.min(100));
    }

    /// The Scratchpad, with the input line and the history.
    pub fn scratchpad(&self) -> &Scratchpad {
        &self.pad
    }

    /// The operation that Execute submits the line for.
    pub fn operation(&self) -> Operation {
        self.operation
    }

    /// The view model record: what the calculator shows, each line of a
    /// result or an entry on a line of its own, as the
    /// [crate documentation](crate) describes.
    pub fn record(&self) -> Vec<String> {
        let input = self.input();
        let entries = self.pad.history();
        let mut lines = vec![
            format!("operation {}", self.operation.name()),
            format!(
                "input {} cursor {}",
                input.value(),
                self.pad.line().cursor_path()
            ),
        ];
        lines.extend(display::record(self.settings));
        // One line for each line that a result or an entry shows.
        let result = self.result();
        let shown = result.text().unwrap_or("-");
        lines.extend(shown.lines().map(|line| format!("result {line}")));
        lines.push(format!("history {}", entries.len()));
        let word = history::approximately(self.locale);
        for (k, entry) in (1..).zip(entries.iter().rev()) {
            let text = entry::text(entry, self.settings.numbers(), &word);
            lines.extend(text.lines().map(|line| format!("entry {k} {line}")));
        }
        let selected = self.selection.entry();
        let selected = entries.iter().rev().position(|e| Some(e.id()) == selected);
        lines.extend(selected.map(|at| format!("selected {}", at.saturating_add(1))));
        lines.extend(self.selected_part().map(|part| format!("selected {part}")));
        lines
    }

    /// The selected part while the user is in the result: what it is a part of, and
    /// its text.
    fn selected_part(&self) -> Option<String> {
        if self.selection.place() != FocusPlace::Result {
            return None;
        }
        let range = self.result_reading.selected()?;
        let parts = self.shown_result()?.parts().ok()?;
        let part = parts.iter().find(|part| part.role() == range.role)?;
        let of = match range.role {
            ResultRole::Value(_) => "value",
            ResultRole::Condition => "condition",
            ResultRole::Assumptions => "assumptions",
            // A part that a later release adds.
            _ => return None,
        };
        let text = part.block().text_of(range.fragment)?;
        Some(format!("{of} {}", entry::escape(text)))
    }

    /// The start symbol from which what stands at the cursor is read: in a slot
    /// that of the slot, and else that of the current operation.
    fn start_at_cursor(&self) -> Start {
        let line = self.pad.line();
        line.start_at_cursor(self.operation.start())
    }

    /// The formula editing control over the input line.
    fn input(&self) -> Formula<Action> {
        let start = self.operation.start();
        let input = Formula::new(INPUT_NAME, self.pad.line(), start, Action::Edit)
            .described(|id| self.text(id, ""));
        match self.error_in_line() {
            Some((place, text)) => input.with_error(place, text),
            None => input,
        }
    }

    /// The line below the input: the latest notice, or else what is wrong with the
    /// line, or else which argument of a function is written at the cursor. The
    /// last one takes no more than one line of the window.
    fn below_input(&self) -> Option<Label> {
        let wrong = || {
            let wrong = explanation_of_invalid(self.wrong()?.kind);
            Some((self.text(wrong, ""), ColorToken::Error))
        };
        if let Some((text, color)) = self.notice().or_else(wrong) {
            return Some(Label::new(text).color(color));
        }
        let (messages, functions) = (self.messages.as_ref()?, self.functions.as_ref()?);
        let hint = argument_hint(self.pad.line(), messages, functions);
        let hint = Label::new(hint.ok()??).first_line();
        Some(hint.color(ColorToken::TextSecondary))
    }

    /// The text of the latest notice, if it still holds, and its color.
    fn notice(&self) -> Option<(String, ColorToken)> {
        let text = |id| self.text(id, "");
        let catalog = self.messages.as_ref()?;
        let with = |id, name, value: &str| catalog.format(id, &[(name, value)]).ok();
        Some(match self.notice.as_ref()? {
            Notice::Refused(rejected) => (text(message_of_rejection(*rejected)), ColorToken::Error),
            Notice::LeftOut(entry) => {
                let item = shown_item(self.pad.kept_entry(*entry)?)?;
                let conditions = history::conditions_of(&item, self.locale)?;
                (
                    with(MessageId::NoteLeftOut, "conditions", &conditions)?,
                    ColorToken::Text,
                )
            }
            Notice::LeftOutOfResult(item) => {
                let conditions = history::conditions_of(item, self.locale)?;
                (
                    with(MessageId::NoteLeftOut, "conditions", &conditions)?,
                    ColorToken::Text,
                )
            }
            Notice::Blocked(blocked) => (text(blocked.reason().0), ColorToken::Error),
            Notice::CopiedWhole => (text(MessageId::NoteCopiedWhole), ColorToken::Text),
            Notice::NotCopiedHole => (text(MessageId::NoteNotCopiedHole), ColorToken::Error),
            Notice::NotCopiedLong { bytes, limit } => {
                let sizes = [
                    ("bytes", &*bytes.to_string()),
                    ("limit", &*limit.to_string()),
                ];
                let long = catalog.format(MessageId::NoteNotCopiedLong, &sizes);
                (long.ok()?, ColorToken::Error)
            }
            Notice::Operation(version) => {
                if *version != self.pad.line().version() {
                    return None;
                }
                let (message, english) = self.operation.label();
                (
                    with(
                        MessageId::NoteOperation,
                        "operation",
                        &self.text(message, english),
                    )?,
                    ColorToken::Text,
                )
            }
        })
    }

    /// Shows why the line rejected an edit, if it did.
    fn show_refusal(&mut self, done: Result<impl Sized, Rejected>) {
        if let Err(rejected) = done {
            self.notice = Some(Notice::Refused(rejected));
        }
    }

    /// The first thing that is wrong with the line as it is now, if that is why
    /// it was not submitted.
    fn wrong(&self) -> Option<Invalid> {
        let (version, invalid) = self.wrong?;
        (version == self.pad.line().version()).then_some(invalid)
    }

    /// The error that the input marks, by its place in the line and its text: what
    /// is wrong with the line, or else the error that is the current result.
    fn error_in_line(&self) -> Option<(Place, String)> {
        let text = |id| self.text(id, "");
        if let Some(Invalid { kind, fragment }) = self.wrong() {
            return Some((
                Place::Fragment(fragment),
                text(explanation_of_invalid(kind)),
            ));
        }
        let shown = self
            .slot
            .shown(self.pad.versions(), self.pad.latest().as_ref());
        let Shown::Current(item) = shown else {
            return None;
        };
        let (kind, place) = place_of_error(&item.content)?;
        let text = match explanation_of(kind) {
            Some(id) => format!("{}: {}", kind.name(), text(id)),
            None => kind.name().to_owned(),
        };
        Some((place, text))
    }

    /// The result view of the slot's display value, or without one that of the result
    /// that is waited for.
    fn result(&self) -> ResultView {
        let versions = self.pad.versions();
        let latest = self.pad.latest();
        let shown = self.slot.shown(versions, latest.as_ref());
        if shown == Shown::Empty && self.is_waiting() {
            return ResultView::waiting(RESULT_NAME, versions);
        }
        ResultView::reading(RESULT_NAME, shown, &self.result_reading, self.locale)
            .explained(|id| self.text(id, ""))
    }

    /// Whether the job of the line as it is has not ended. The result of any other job
    /// goes only to its entry.
    fn is_waiting(&self) -> bool {
        let latest = self.pad.latest();
        let entry = latest.and_then(|id| self.pad.kept_entry(id));
        entry.is_some_and(|entry| {
            entry.versions() == self.pad.versions() && entry.outcome().is_none()
        })
    }

    /// What the user opened in the result that is shown, and what of it is
    /// selected.
    pub const fn result_reading(&self) -> &ResultReading {
        &self.result_reading
    }

    /// The result that the slot shows, if there is one.
    pub fn shown_result(&self) -> Option<&DisplayItem> {
        let shown = self
            .slot
            .shown(self.pad.versions(), self.pad.latest().as_ref());
        match shown {
            Shown::Current(item) | Shown::Stale(item) => Some(item),
            Shown::Empty => None,
        }
    }

    /// Moves in the result: scrolls it, or selects, opens or closes a place
    /// where parts of it are left out. Nothing is computed again.
    fn move_in_result(&mut self, to: ResultMove) {
        match to {
            ResultMove::Scroll(Axis::X, step) => self.result_side_scroll.push(step),
            ResultMove::Scroll(Axis::Y, step) => self.result_scroll.push(step),
            ResultMove::Omission(step) => {
                let mut reading = self.result_reading.clone();
                if self
                    .shown_result()
                    .is_some_and(|item| reading.step(item, step))
                {
                    self.go_on_with(reading);
                }
            }
        }
    }

    /// Goes on with `reading`, of which only a mark stays selected while the focus is not
    /// in the result.
    fn go_on_with(&mut self, mut reading: ResultReading) {
        if reading.omission().is_none() && self.selection.place() != FocusPlace::Result {
            reading.deselect();
        }
        self.result_reading = reading;
    }

    /// Applies `edit` to the input line at the round's injected clock `time`.
    fn edit(&mut self, edit: Edit, time: MonoTime) {
        let pad = &mut self.pad;
        // A rejected edit changes nothing, as the Scratchpad states.
        let done = match edit {
            Edit::TypeChar(c) => pad.type_char_at(c, time),
            Edit::DeleteBackward => pad.delete_backward_at(time),
            moving => {
                match moving {
                    Edit::MoveLeft => pad.move_left(),
                    Edit::MoveRight => pad.move_right(),
                    Edit::MoveTo(place) => _ = pad.move_to(place),
                    Edit::MoveToStart => pad.move_to_start(),
                    Edit::MoveToEnd => pad.move_to_end(),
                    Edit::ExtendLeft => pad.extend_left(),
                    Edit::ExtendRight => pad.extend_right(),
                    Edit::SelectAll => pad.select_all(),
                    Edit::MoveToPreviousHole(start) => _ = pad.move_to_previous_hole(start),
                    Edit::MoveToNextHole(start) => _ = pad.move_to_next_hole(start),
                    // An operation that a later release adds.
                    _ => {}
                }
                Ok(())
            }
        };
        self.show_refusal(done);
    }

    /// Submits the line, or shows where an unfinished one goes on, and in one that
    /// is wrong the first thing that is.
    fn execute(&mut self, time: MonoTime, out: &mut Out<Self>) {
        let start = self.operation.start();
        let line = self.pad.line();
        let version = line.version();
        match convert_from(&line.snapshot(), start) {
            Err(NotConverted::Incomplete(_)) => _ = self.pad.move_to_first_hole(start),
            Err(NotConverted::Invalid(invalid)) => {
                // What is wrong is newer than the name of the operation.
                self.notice = None;
                self.wrong = Some((version, invalid));
            }
            _ => {}
        }
        self.dispatch_menu_command(EVALUATE_SELECTION, time, out);
    }

    /// Runs `command`, one of the commands of a history entry, for the entry
    /// `id`. One that is [blocked](Self::blocked) changes nothing.
    fn run_at_entry(&mut self, command: CommandId, id: GroupId, time: MonoTime) {
        match command {
            REUSE_RESULT => self.reuse_result(id, time),
            REUSE_INPUT => self.recall(id, time),
            DELETE_ENTRY => self.delete_entry(id),
            _ => {}
        }
    }

    /// The selected part of the result as a line, and what of that line goes into
    /// the input line, or why the input line does not take it.
    fn part_to_reuse(&self) -> Result<(Snapshot, Fragment), Blocked> {
        let item = self.shown_result().ok_or(Blocked::NoResult)?;
        let kind = match &item.content {
            Content::Value(_) => ValueKind::Term,
            Content::Answer(answer) => answer.kind,
            Content::Error { .. } | Content::ErrorAt { .. } => return Err(Blocked::ResultError),
            Content::State(_) => return Err(Blocked::ResultState),
            _ => return Err(Blocked::ResultKind),
        };
        if kind.start() != Some(Start::Input) {
            return Err(Blocked::ResultKind);
        }
        let part = self.result_reading.selected().ok_or(Blocked::PartKind)?;
        // The conditions stay behind, and are named below the line.
        let mut value = item.clone();
        if let Content::Answer(answer) = &mut value.content {
            (answer.condition, answer.assumptions) = (None, None);
        }
        let copy = value.copied_part(part).ok_or(Blocked::PartKind)?;
        // The whole value is refused as that of an entry of the history is.
        let whole = value.copied();
        let refused = match whole.is_some_and(|whole| whole.text() == copy.text()) {
            true => Blocked::ResultKind,
            false => Blocked::PartKind,
        };
        if copy.start() != Some(Start::Input) {
            return Err(refused);
        }
        let line = Snapshot::read_templates(copy.text(), Start::Input);
        let line = line.ok().flatten().ok_or(refused)?;
        // The line puts brackets around the part where it needs them.
        let tree = parse(&line.content(), Start::Input);
        let inside = match tree.kind(tree.root()) {
            OpKind::Group => tree.children(tree.root()).first(),
            _ => None,
        };
        let fragment = inside.and_then(|&node| tree.range(node));
        let fragment = fragment.unwrap_or_else(|| line.line());
        let mut trial = self.pad.line().clone();
        let done = trial.insert_fragment(&line, fragment);
        done.map_err(Blocked::Refused)?;
        Ok((line, fragment))
    }

    /// Puts the selected part of the result into the line at its cursor and goes
    /// there, or says why the line does not take it. The conditions of the result, which
    /// are not in the line, are named.
    fn reuse_part(&mut self, time: MonoTime) {
        let (line, fragment) = match self.part_to_reuse() {
            Ok(part) => part,
            Err(blocked) => {
                self.notice = Some(Notice::Blocked(blocked));
                return;
            }
        };
        let item = self.shown_result().cloned();
        match self.pad.insert_fragment_at(&line, fragment, time) {
            Ok(()) => {
                self.notice = item.map(|item| Notice::LeftOutOfResult(Box::new(item)));
                self.selection.go(FocusPlace::Result, FocusPlace::Line);
            }
            Err(rejected) => self.notice = Some(Notice::Refused(rejected)),
        }
    }

    /// Inserts the result of the entry `id` at the cursor, and names the
    /// conditions of the value, which are not in the line.
    fn reuse_result(&mut self, id: GroupId, time: MonoTime) {
        match self.pad.reuse_whole_at(id, EntryPart::Result, time) {
            Ok(()) => {
                self.notice = Some(Notice::LeftOut(id));
                self.selection.go(FocusPlace::Entry(id), FocusPlace::Line);
            }
            Err(NotReused::Rejected(rejected)) => self.notice = Some(Notice::Refused(rejected)),
            Err(_) => {}
        }
    }

    /// Goes back to the calculation of the entry `id`: its input replaces the line,
    /// and its operation is the current one. One undo takes both back.
    fn recall(&mut self, id: GroupId, time: MonoTime) {
        let operation = self.pad.entry(id).and_then(Operation::of);
        let last = self.pad.next_undo_step();
        match self.pad.recall_at(id, time) {
            Ok(step) => {
                self.selection.go(FocusPlace::Entry(id), FocusPlace::Line);
                let (before, after) = (self.operation, operation.unwrap_or(self.operation));
                if before != after {
                    // What was undone cannot be made again after this step.
                    self.recalls.retain(|recall| Some(recall.step) <= last);
                    if self.recalls.len() >= self.pad.undo_capacity() {
                        self.recalls.pop_front();
                    }
                    self.recalls.push_back(Recall {
                        step,
                        before,
                        after,
                    });
                    self.come_back_with(after);
                }
            }
            Err(NotReused::Rejected(rejected)) => self.notice = Some(Notice::Refused(rejected)),
            Err(_) => {}
        }
    }

    /// Makes `operation` the current one, with the line that is there now, and
    /// names it, because nothing else in the window does.
    fn come_back_with(&mut self, operation: Operation) {
        self.change_operation(operation);
        self.notice = Some(Notice::Operation(self.pad.line().version()));
    }

    /// Undoes the last change of the line or of the history, and the change of the
    /// operation with it.
    fn undo(&mut self) {
        let step = self.pad.next_undo_step();
        let done = self.pad.undo();
        let recall = self.recalls.iter().find(|recall| Some(recall.step) == step);
        if let Some(before) = recall.filter(|_| done.is_ok()).map(|recall| recall.before) {
            self.change_operation(before);
        }
        self.show_refusal(done);
        self.show_entries();
    }

    /// Makes the change again that was undone last.
    fn redo(&mut self) {
        let step = self.pad.next_redo_step();
        let done = self.pad.redo();
        let recall = self.recalls.iter().find(|recall| Some(recall.step) == step);
        if let Some(after) = recall.filter(|_| done.is_ok()).map(|recall| recall.after) {
            self.come_back_with(after);
        }
        self.show_refusal(done);
        self.show_entries();
    }

    /// Deletes the entry `id` and selects the next older one, or else the next
    /// newer one.
    fn delete_entry(&mut self, id: GroupId) {
        let next = self.pad.entry_before(id).or(self.pad.entry_after(id));
        if self.pad.delete_entry(id) {
            let next = next.map_or(FocusPlace::Line, FocusPlace::Entry);
            self.selection.go(FocusPlace::Entry(id), next);
            self.show_entries();
        }
    }

    /// The submission of the line with the operation, which waits for its
    /// receipt; `None` for a line that is not submitted.
    fn submission(&mut self) -> Option<GroupRequest> {
        let (job, variable) = self.operation.request();
        let Prepared { group, pending } = self
            .pad
            .prepare(self.session, job, variable, Limits::new(), None)
            .ok()?;
        self.pending.push_back(pending);
        Some(group)
    }

    /// The receipt of the oldest submission that waits for one: its group,
    /// or its refusal.
    fn receipt(&mut self, answer: Result<GroupId, kosmo_sdk::kosmo_jobs::Rejected>) {
        if let Some(pending) = self.pending.pop_front() {
            // A refused submission changes nothing. An accepted one that
            // does not come after the last accepted job, of a submission or of
            // a back-computation, has no entry, and its terminal state counts
            // toward the discard count.
            let _ = self.pad.accept(pending, answer);
            self.show_entries();
        }
    }

    /// Takes a report of the execution port.
    fn report(&mut self, report: &JobReport) {
        match report {
            JobReport::Ended(terminal) => {
                self.deliver(terminal);
                self.show_entries();
            }
            JobReport::Unreported(jobs) => self.pad.set_unreported(*jobs),
        }
    }

    /// Delivers the terminal state of a job.
    fn deliver(&mut self, terminal: &Terminal) {
        // The Scratchpad writes the outcome into the entry of the group, or
        // counts it toward the discard count.
        let delivery = self.pad.deliver(terminal);
        if !self.has_running_job() {
            self.progress_phase = None;
        }
        // The user may have deleted the entry, and the result view follows it all
        // the same.
        let entry = delivery.entry.and_then(|id| self.pad.kept_entry(id));
        let Some(entry) = entry else {
            return;
        };
        let Some(value) = shown_item(entry) else {
            return;
        };
        let submission = entry.id();
        let before = self.shown_result().map(|item| item.content.clone());
        if delivery.judgement != Judgement::Current {
            self.slot.replace(&submission, value);
            self.keep_reading_of(before.as_ref());
            return;
        }
        let result = Tagged {
            value,
            versions: entry.versions(),
            submission,
        };
        // The entry holds the result already.
        let _ = self
            .slot
            .deliver(result, self.pad.versions(), self.pad.latest().as_ref());
        // The results of one submission can arrive one after another, and only
        // the first starts at its top.
        if self.result_from_top != Some(submission) {
            self.result_from_top = Some(submission);
            self.result_scroll.push(ScrollStep::Start);
            self.result_side_scroll.push(ScrollStep::Start);
            self.result_reading.clear();
        }
        self.keep_reading_of(before.as_ref());
    }

    /// Forgets what the user opened and selected when the slot no longer shows
    /// `before`, a value with its condition and its assumptions: the places are those
    /// of one result.
    fn keep_reading_of(&mut self, before: Option<&Content>) {
        if self.shown_result().map(|item| &item.content) != before {
            self.result_reading.clear();
        }
    }
}

impl<B: JobBackend> App for Calculator<B> {
    type Message = Action;
    type Control = Part;
    type Port = Jobs<B>;

    fn update(&mut self, message: kosmo_ui::Message<Self>, out: &mut Out<Self>) {
        let time = out.time();
        let place_before = self.selection.place();
        if let kosmo_ui::Message::Own(action) = &message {
            // The window loses the focus without a key.
            let is_key = !matches!(action, Action::FocusLost);
            let stays = matches!(self.notice, Some(Notice::Operation(_)));
            if is_key && !stays {
                self.notice = None;
            }
        }
        match message {
            kosmo_ui::Message::Own(Action::Edit(edit)) => {
                // When an earlier key of the round selected an entry, only typing goes
                // to the line.
                let is_in_line = self.selection.at(FocusPlace::Line) == FocusPlace::Line;
                if is_in_line || matches!(edit, Edit::TypeChar(_)) {
                    self.selection.clear();
                    self.edit(edit, time);
                }
            }
            kosmo_ui::Message::Own(Action::AtEntry(place, command)) => {
                // No earlier key of the round has led away from the entry, because
                // it puts off a key that comes after another one.
                self.run_at_entry(command, place, time);
            }
            kosmo_ui::Message::Own(Action::ReuseInput) => {
                if let Some(entry) = self.selection.at(FocusPlace::Line).entry() {
                    self.run_at_entry(REUSE_INPUT, entry, time);
                }
            }
            kosmo_ui::Message::Own(Action::ClearHistory) => {
                self.dispatch_menu_command(CLEAR_HISTORY, time, out);
            }
            kosmo_ui::Message::Own(Action::SwitchOperation) => {
                self.dispatch_menu_command(SWITCH_OPERATION, time, out);
            }
            kosmo_ui::Message::Own(Action::Execute) => match self.selection.at(FocusPlace::Line) {
                FocusPlace::Entry(entry) => self.run_at_entry(REUSE_RESULT, entry, time),
                // No key of the line leads to the result: the focus goes there, and
                // the later keys go with it.
                FocusPlace::Line | FocusPlace::Result => self.execute(time, out),
            },
            kosmo_ui::Message::Own(Action::ReusePart) => self.reuse_part(time),
            kosmo_ui::Message::Own(Action::ReadResult(Some(place))) => {
                self.result_reading.select(place);
            }
            // Nothing is that way, and what is selected stays so.
            kosmo_ui::Message::Own(Action::ReadResult(None)) => {}
            kosmo_ui::Message::Own(Action::Cancel) => {
                self.dispatch_menu_command(CANCEL_JOB, time, out);
            }
            kosmo_ui::Message::Own(Action::Undo) => {
                self.dispatch_menu_command(UNDO, time, out);
            }
            kosmo_ui::Message::Own(Action::Redo) => {
                self.dispatch_menu_command(REDO, time, out);
            }
            kosmo_ui::Message::Own(Action::FocusLost) => {
                self.pad.close_undo_group();
            }
            kosmo_ui::Message::Own(Action::History(place, to)) => {
                self.move_in_history(place, to);
            }
            kosmo_ui::Message::Own(Action::MoveInResult(to)) => {
                self.move_in_result(to);
            }
            kosmo_ui::Message::Own(Action::OpenContextMenu) => {
                self.dispatch_menu_command(OPEN_CONTEXT_MENU, time, out);
            }
            kosmo_ui::Message::Own(Action::OpenCommandPalette) => {
                if !self.has_overlay() {
                    self.palette_open_requested = true;
                }
            }
            kosmo_ui::Message::Own(Action::PaletteQueryEdit(edit)) => match edit {
                TextEdit::Copy | TextEdit::Cut | TextEdit::Paste => {
                    self.use_clipboard_in_query(edit, time);
                }
                other => {
                    if self.active_palette.is_some() {
                        self.edit_open_query(|query| other.apply(query, time));
                        self.last_palette_error = None;
                    }
                }
            },
            kosmo_ui::Message::Own(Action::OpenPanel(kind)) => self.request_panel(kind),
            kosmo_ui::Message::Own(Action::Panel(action)) => self.act_in_panel(action, time),
            kosmo_ui::Message::Own(Action::Copy) => self.copy_or_cut(false, time),
            kosmo_ui::Message::Own(Action::Cut) => self.copy_or_cut(true, time),
            kosmo_ui::Message::Own(Action::Paste) => {
                let target = if self.open_query().is_some() {
                    ClipboardTarget::PaletteQuery
                } else {
                    // What is pasted goes into the input line, as what is typed.
                    self.selection.clear();
                    ClipboardTarget::Formula
                };
                if let Some(guard) = self.capture_clipboard_guard(target) {
                    self.pending_clipboard_paste = Some(ClipboardPasteRequest {
                        target,
                        guard,
                        time,
                    });
                }
            }
            kosmo_ui::Message::Own(Action::FocusCame(place)) => self.focus_came(place),
            kosmo_ui::Message::Own(Action::MenuPrev) => {
                if let Some(palette) = self.active_palette.as_mut() {
                    let _ = palette.open.handle_nav(MENU_PREV);
                    self.last_palette_error = None;
                } else if let Some(menu) = self.active_menu.as_mut() {
                    let _ = menu.open.handle_nav(MENU_PREV);
                    self.last_menu_error = None;
                }
            }
            kosmo_ui::Message::Own(Action::MenuNext) => {
                if let Some(palette) = self.active_palette.as_mut() {
                    let _ = palette.open.handle_nav(MENU_NEXT);
                    self.last_palette_error = None;
                } else if let Some(menu) = self.active_menu.as_mut() {
                    let _ = menu.open.handle_nav(MENU_NEXT);
                    self.last_menu_error = None;
                }
            }
            kosmo_ui::Message::Own(Action::MenuOpenSubmenu) => {
                if let Some(menu) = self.active_menu.as_mut() {
                    let _ = menu.open.handle_nav(MENU_OPEN_SUBMENU);
                    self.last_menu_error = None;
                }
            }
            kosmo_ui::Message::Own(Action::MenuCloseSubmenu) => {
                if let Some(menu) = self.active_menu.as_mut() {
                    let _ = menu.open.handle_nav(MENU_CLOSE_SUBMENU);
                    self.last_menu_error = None;
                }
            }
            kosmo_ui::Message::Own(Action::MenuActivate) => {
                if self.active_palette.is_some() {
                    let outcome = self
                        .active_palette
                        .as_mut()
                        .map(|palette| palette.open.handle_nav(MENU_ACTIVATE));
                    if let Some(PaletteNavOutcome::Activate(_)) = outcome {
                        let target = self.active_palette.as_ref().map(|p| p.open.target());
                        if let Some((obs_surface, obs_gen)) = self
                            .observed_focus
                            .or_else(|| target.map(|t| (t.surface, t.effective_gen)))
                            && let Ok(cmd_id) = self.try_execute_palette_at(obs_surface, obs_gen)
                        {
                            self.dispatch_menu_command(cmd_id, time, out);
                        }
                    }
                } else {
                    let outcome = self
                        .active_menu
                        .as_mut()
                        .map(|menu| menu.open.handle_nav(MENU_ACTIVATE));
                    if let Some(MenuNavOutcome::Activate(_)) = outcome {
                        let target = self.active_menu.as_ref().map(|m| m.open.target());
                        if let Some((obs_surface, obs_gen)) = self
                            .observed_focus
                            .or_else(|| target.map(|t| (t.surface, t.effective_gen)))
                            && let Ok(cmd_id) = self.try_execute_menu_at(obs_surface, obs_gen)
                        {
                            self.dispatch_menu_command(cmd_id, time, out);
                        }
                    }
                }
            }
            kosmo_ui::Message::Own(Action::DismissOverlay) => {
                if let Some(palette) = self.active_palette.as_mut() {
                    if matches!(
                        palette.open.handle_nav(DISMISS_OVERLAY),
                        PaletteNavOutcome::Dismissed(_)
                    ) {
                        let surface = palette.surface;
                        self.active_palette = None;
                        self.palette_close_request = Some(surface);
                    }
                } else if let Some(menu) = self.active_menu.as_mut() {
                    if matches!(
                        menu.open.handle_nav(DISMISS_OVERLAY),
                        MenuNavOutcome::Dismissed
                    ) {
                        let surface = menu.surface;
                        self.active_menu = None;
                        self.menu_close_request = Some(surface);
                    }
                } else if let Some(dlg) = self.active_dialog.take() {
                    self.dialog_close_request = Some(dlg.surface);
                    self.last_dialog_outcome = Some("cancelled");
                }
            }
            kosmo_ui::Message::Own(Action::DialogActivate) => {
                self.selection.clear();
                // `ButtonKind::Cancel` intercepts `DIALOG_ACTIVATE` and emits
                // `DISMISS_OVERLAY`, so `DialogActivate` reaching the app
                // unconditionally confirms the Clear action without relying on
                // 1-round-lagged visual focus button state.
                if let Some(dlg) = self.active_dialog.take() {
                    let _ = self.pad.clear_at(time);
                    self.last_dialog_outcome = Some("confirmed");
                    self.dialog_close_request = Some(dlg.surface);
                }
            }
            kosmo_ui::Message::Own(Action::ClearLine) => {
                self.dispatch_menu_command(CLEAR_LINE, time, out);
            }
            kosmo_ui::Message::Own(Action::SelectOperation(op)) => {
                self.dispatch_menu_command(op.command(), time, out);
            }
            kosmo_ui::Message::Own(Action::ChangeDisplay(id)) => {
                self.dispatch_menu_command(id, time, out);
            }
            kosmo_ui::Message::Own(Action::ToggleHighContrast) => {
                self.dispatch_menu_command(TOGGLE_HIGH_CONTRAST, time, out);
            }
            kosmo_ui::Message::Own(Action::CycleFontTier) => {
                self.dispatch_menu_command(CYCLE_FONT_TIER, time, out);
            }
            kosmo_ui::Message::Accepted(id) => self.receipt(Ok(id)),
            kosmo_ui::Message::Rejected(rejected) => self.receipt(Err(rejected)),
            kosmo_ui::Message::Report(report) => self.report(&report),
            // The calculator requests no timer, and kinds of messages that
            // later releases add change nothing.
            _ => {}
        }
        for id in self.pad.take_cancels() {
            out.cancel(id);
        }
        self.follow_place(place_before);
    }

    fn view(&self) -> View<Part> {
        let selected = self.selection.entry();
        let steps = self.history_scroll.steps.iter().copied();
        let list = HistoryList::new(self.entries.len(), selected, steps);
        let mut history = View::new(Key::new(2), Part::History(list));
        for (position, entry) in self.entries.iter().enumerate() {
            let is_selected = selected == Some(entry.id());
            history.push(entry.view(position, is_selected));
        }
        // The input is as high as its formula, and beyond that follows its cursor,
        // so that three lines are left for what is below it. The result is as high
        // as it needs too, and beyond that scrolls, so that at least one line of
        // the history shows. Its lines are as long as the window is wide, and what
        // cannot be broken scrolls to the side.
        let side = &self.result_side_scroll;
        let side = side.view(Axis::X, RESULT_SIDE_SCROLL_NAME).wrapping();
        let is_in_result = self.selection.place() == FocusPlace::Result;
        let result =
            View::new(
                Key::new(1),
                Part::ResultScroll(self.result_scroll.view(Axis::Y, RESULT_SCROLL_NAME)),
            )
            .child(View::new(Key::new(0), Part::ResultSideScroll(side)).child(
                View::new(Key::new(0), Part::Result(self.result(), is_in_result)),
            ));
        let lines = |count| HeightSpec::Lines {
            size: FontSize::Body,
            count,
        };
        let is_elsewhere = self.selection.place() != FocusPlace::Line;
        let input = View::new(Key::new(0), Part::Input(self.input(), is_elsewhere)).focused();
        let mut children = vec![input];
        if let Some(text) = self.below_input() {
            children.push(View::new(Key::new(4), Part::Label(text)));
        }
        let result_at = children.len();
        children.push(result);
        if self.has_running_job()
            && let Some(phase) = self.progress_phase
        {
            let progress = ProgressIndicator::indeterminate(PROGRESS_NAME, phase);
            children.push(View::new(Key::new(3), Part::Progress(progress)));
        }
        // The line is there also with the settings of the start, so that a change moves
        // nothing else.
        let settings_at = children.len();
        if let Some(catalog) = &self.messages {
            let line = SettingsLine::new(self.settings, catalog);
            children.push(View::new(Key::new(5), Part::Settings(line)));
        }
        let mut weights = vec![0; children.len()];
        weights.push(1);
        children.push(history);
        // The settings are not shown when that would leave less than a line for the
        // result and one for the history.
        let column = Flex::column()
            .weights(weights)
            .limit(0, lines(3))
            .limit_whole(settings_at, lines(2))
            .limit(result_at, lines(1))
            .spacing(Space::S)
            .padding(Space::M);
        let window = View::new(Key::new(0), Part::Window(column));
        children.into_iter().fold(window, View::child).region()
    }

    fn surface_view(&self, surface: SurfaceId) -> Option<View<Part>> {
        if let Some(palette) = self.active_palette.as_ref()
            && palette.surface == surface
        {
            return Some(build_palette_view(palette, self.appearance, self.locale));
        }
        if let Some(active) = self.active_panel()
            && active.surface() == surface
        {
            return Some(active.panel().view(Part::from));
        }
        if let Some(menu) = self.active_menu.as_ref()
            && menu.surface == surface
        {
            return Some(build_menu_view(menu, self.appearance, self.locale));
        }
        if let Some(dlg) = self.active_dialog.as_ref()
            && dlg.surface == surface
        {
            return Some(build_dialog_view(dlg));
        }
        None
    }

    fn bindings(&self) -> &'static [Binding] {
        BINDINGS
    }

    fn command(&self, command: &Command) -> Option<Action> {
        match command.id {
            EVALUATE_SELECTION => Some(Action::Execute),
            CANCEL_JOB => Some(Action::Cancel),
            UNDO => Some(Action::Undo),
            REDO => Some(Action::Redo),
            SWITCH_OPERATION => Some(Action::SwitchOperation),
            OPEN_CONTEXT_MENU => Some(Action::OpenContextMenu),
            OPEN_COMMAND_PALETTE => Some(Action::OpenCommandPalette),
            OPEN_TEMPLATES => Some(Action::OpenPanel(PanelKind::Templates)),
            OPEN_FUNCTIONS => Some(Action::OpenPanel(PanelKind::Functions)),
            MENU_PREV => Some(Action::MenuPrev),
            MENU_NEXT => Some(Action::MenuNext),
            MENU_OPEN_SUBMENU => Some(Action::MenuOpenSubmenu),
            MENU_CLOSE_SUBMENU => Some(Action::MenuCloseSubmenu),
            MENU_ACTIVATE => Some(Action::MenuActivate),
            DISMISS_OVERLAY => Some(Action::DismissOverlay),
            DIALOG_ACTIVATE => Some(Action::DialogActivate),
            CLEAR_LINE => Some(Action::ClearLine),
            TOGGLE_HIGH_CONTRAST => Some(Action::ToggleHighContrast),
            CYCLE_FONT_TIER => Some(Action::CycleFontTier),
            COPY => Some(Action::Copy),
            CUT => Some(Action::Cut),
            PASTE => Some(Action::Paste),
            REUSE_INPUT => Some(Action::ReuseInput),
            CLEAR_HISTORY => Some(Action::ClearHistory),
            // The input line leaves `Up` and `Down` to the history when its cursor
            // has no line above or below it.
            id => history_move(command)
                .map(|to| Action::History(FocusPlace::Line, to))
                .or_else(|| result_move(id).map(Action::MoveInResult))
                .or_else(|| display::Change::of(id).map(|_| Action::ChangeDisplay(id)))
                .or_else(|| Operation::selected_by(id).map(Action::SelectOperation)),
        }
    }

    fn appearance(&self) -> Appearance {
        self.appearance
    }

    fn reading(&self, class: StoreClass) -> Reading {
        match class {
            StoreClass::History => self.pad.history_reading(),
            StoreClass::Undo => {
                // The bounds are those of both stacks also while no palette and no
                // panel is open.
                let query = self.open_query().map(TextModel::undo_reading);
                let query = query.unwrap_or_else(|| {
                    let empty: TextModel = TextModel::new();
                    empty.undo_reading()
                });
                self.pad.undo_reading().plus(query)
            }
            // The shell keeps these.
            StoreClass::Glyphs | StoreClass::Layouts => Reading::default(),
        }
    }
}

impl<B: JobBackend> Calculator<B> {
    /// Runs `cmd_id`, chosen in a menu or the palette or by its key, unless it
    /// is [blocked](Calculator::blocked).
    fn dispatch_menu_command(&mut self, cmd_id: CommandId, time: MonoTime, out: &mut Out<Self>) {
        let place = self.selection.place();
        // These return the focus to the line, also when they cannot run.
        if matches!(cmd_id, EVALUATE_SELECTION | UNDO | REDO | CLEAR_LINE) {
            self.selection.clear();
        }
        if self.blocked(cmd_id, place).is_some() {
            return;
        }
        match cmd_id {
            EVALUATE_SELECTION => {
                self.notice = None;
                if let Some(group) = self.submission() {
                    out.submit(group);
                }
            }
            CANCEL_JOB => {
                self.pad.cancel();
            }
            UNDO => self.undo(),
            REDO => self.redo(),
            REUSE_RESULT if place == FocusPlace::Result => self.reuse_part(time),
            REUSE_RESULT | REUSE_INPUT | DELETE_ENTRY => {
                if let Some(entry) = place.entry() {
                    self.run_at_entry(cmd_id, entry, time);
                }
            }
            CLEAR_HISTORY => {
                self.pad.clear_history();
                self.show_entries();
            }
            SWITCH_OPERATION => self.switch_to(self.operation.switched()),
            CLEAR_LINE => {
                if self.active_dialog.is_none() {
                    self.dialog_open_requested = true;
                }
            }
            OPEN_CONTEXT_MENU => {
                if !self.has_overlay() {
                    self.menu_open_requested = true;
                }
            }
            OPEN_TEMPLATES => self.request_panel(PanelKind::Templates),
            OPEN_FUNCTIONS => self.request_panel(PanelKind::Functions),
            SCROLL_UP => self.scroll_history(ScrollStep::LineUp),
            SCROLL_DOWN => self.scroll_history(ScrollStep::LineDown),
            SCROLL_PAGE_UP => self.scroll_history(ScrollStep::PageUp),
            SCROLL_PAGE_DOWN => self.scroll_history(ScrollStep::PageDown),
            TOGGLE_HIGH_CONTRAST => {
                self.toggle_high_contrast();
            }
            CYCLE_FONT_TIER => {
                self.cycle_font_tier();
            }
            id => {
                if let Some(to) = result_move(id) {
                    self.move_in_result(to);
                }
                if let Some(operation) = Operation::selected_by(id) {
                    self.switch_to(operation);
                }
                if let Some(change) = display::Change::of(id) {
                    self.set_settings(change.apply(self.settings));
                }
            }
        }
    }

    /// Makes `operation`, which the user chose, the current one. Undo leaves it as
    /// it is.
    fn switch_to(&mut self, operation: Operation) {
        if self.operation != operation {
            self.recalls.clear();
            self.change_operation(operation);
        }
    }

    /// Makes `operation`, which is another one, the current one. What was wrong with
    /// the line for the one before can be right for it, and nothing names it yet.
    fn change_operation(&mut self, operation: Operation) {
        self.operation = operation;
        self.wrong = None;
        if matches!(self.notice, Some(Notice::Operation(_))) {
            self.notice = None;
        }
    }
}

/// How the command `id` moves in the result, if it does.
fn result_move(id: CommandId) -> Option<ResultMove> {
    Some(match id {
        SCROLL_RESULT_UP => ResultMove::Scroll(Axis::Y, ScrollStep::LineUp),
        SCROLL_RESULT_DOWN => ResultMove::Scroll(Axis::Y, ScrollStep::LineDown),
        SCROLL_RESULT_PAGE_UP => ResultMove::Scroll(Axis::Y, ScrollStep::PageUp),
        SCROLL_RESULT_PAGE_DOWN => ResultMove::Scroll(Axis::Y, ScrollStep::PageDown),
        SCROLL_RESULT_LEFT => ResultMove::Scroll(Axis::X, ScrollStep::LineUp),
        SCROLL_RESULT_RIGHT => ResultMove::Scroll(Axis::X, ScrollStep::LineDown),
        NEXT_OMISSION => ResultMove::Omission(OmissionStep::Next),
        PREVIOUS_OMISSION => ResultMove::Omission(OmissionStep::Previous),
        SHOW_MORE => ResultMove::Omission(OmissionStep::More),
        SHOW_LESS => ResultMove::Omission(OmissionStep::Less),
        _ => return None,
    })
}

fn menu_row_part(key: u64, row: MenuRow) -> View<Part> {
    let title = row.title_label();
    let shortcut = row.shortcut_label();
    let is_below = shortcut
        .as_ref()
        .is_some_and(|keys| is_below_title(title.text(), keys.text()));
    let (beside, below) = if is_below {
        (None, shortcut)
    } else {
        (shortcut, None)
    };
    let inner = match beside {
        Some(sc) => View::new(
            Key::new(0),
            Part::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
        )
        .child(View::new(Key::new(0), Part::Label(title)))
        .child(View::new(Key::new(1), Part::Label(sc))),
        None => View::new(Key::new(0), Part::Flex(Flex::row().weights([1])))
            .child(View::new(Key::new(0), Part::Label(title))),
    };
    let reason = row.reason_label();
    let inner = if below.is_none() && reason.is_none() {
        inner
    } else {
        let mut lines = View::new(Key::new(0), Part::Flex(Flex::column())).child(inner);
        for (key, line) in [(2, below), (1, reason)] {
            if let Some(line) = line {
                lines.push(View::new(Key::new(key), Part::Label(line)));
            }
        }
        lines
    };
    View::new(Key::new(key), Part::MenuRow(row)).child(inner)
}

/// The most characters of the longest word of a title and of the shortcut beside it
/// in a menu that shares the width of its popup with an open submenu.
const MOST_BESIDE: usize = 18;

/// Whether the `shortcut` of a menu row stands on a line below the `title`, because
/// it leaves the title no room beside it, as `Ctrl+Shift+Backspace` does.
fn is_below_title(title: &str, shortcut: &str) -> bool {
    let words = title.split_whitespace().map(|word| word.chars().count());
    words.max().unwrap_or(0) + shortcut.chars().count() > MOST_BESIDE
}

/// `length` in whole pixels, rounded up.
fn whole_px(length: Fx) -> u32 {
    let unit = Fx::from_pixels(1).map_or(64, Fx::units).max(1);
    let px = length.units().saturating_add(unit - 1) / unit;
    u32::try_from(px).unwrap_or(0)
}

/// Whether the row of `state` has a line that says why the command is disabled.
fn shows_reason(state: &CommandState) -> bool {
    !state.enabled && state.reason.is_some()
}

/// The number of lines below the title in the menu row of `state`: a long
/// shortcut, and why the command is disabled.
fn lines_below(state: &CommandState) -> u32 {
    let shortcut = state.shortcut.as_deref();
    let shortcut = shortcut.is_some_and(|keys| is_below_title(&state.label, keys));
    u32::from(shortcut) + u32::from(shows_reason(state))
}

/// Heights of the context menu in whole pixels, each rounded up and with one
/// line for each text. The size and the scroll offset of its popup are needed
/// before the layout, so they are estimated from these.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MenuHeights {
    /// From the top edge of the menu to its first row.
    pub(crate) header: u32,
    /// A row with its title alone, and the gap after it.
    row: u32,
    /// Each line below the title.
    small: u32,
    /// A separator, of at most 2 pixels, and the gap after it.
    separator: u32,
    /// The bottom padding.
    pub(crate) footer: u32,
}

impl MenuHeights {
    pub(crate) fn new(appearance: Appearance) -> MenuHeights {
        let tokens = Tokens::for_appearance(appearance);
        let padding = whole_px(tokens.space(Space::S));
        let gap = whole_px(tokens.space(Space::Xs));
        let small = tokens.line_height(FontSize::Small).map_or(15, whole_px);
        let body = tokens.line_height(FontSize::Body).map_or(20, whole_px);
        MenuHeights {
            header: padding + small + gap,
            row: body + 2 * padding + gap,
            small,
            separator: 2 + gap,
            footer: padding,
        }
    }

    /// The height that `item` takes, with the gap after it.
    pub(crate) fn item(self, item: &MenuItem) -> u32 {
        match item {
            MenuItem::Separator => self.separator,
            MenuItem::Action(state) => self.row + self.small * lines_below(state),
            MenuItem::Submenu { .. } => self.row,
        }
    }
}

/// The estimated offset that shows the whole row `selected` in a viewport of
/// the height `viewport_h`.
fn menu_scroll_offset(
    items: &[MenuItem],
    selected: Option<usize>,
    appearance: Appearance,
    viewport_h: u32,
) -> Fx {
    let Some(sel) = selected else {
        return Fx::ZERO;
    };
    let heights = MenuHeights::new(appearance);
    let mut bottom_px = heights.header.saturating_add(heights.footer);
    for item in items.iter().take(sel.saturating_add(1)) {
        bottom_px = bottom_px.saturating_add(heights.item(item));
    }
    let offset_px = bottom_px.saturating_sub(viewport_h);
    Fx::from_pixels(i32::try_from(offset_px).unwrap_or(0)).unwrap_or(Fx::ZERO)
}

fn build_menu_view(menu: &ActiveMenu, appearance: Appearance, locale: Locale) -> View<Part> {
    let open = &menu.open;
    let model = open.model();
    let selected_root = open.selected_root();
    let open_sub = open.open_submenu();
    let (root_height, submenu_height) = menu.panel_heights(appearance);
    let scroll_y = menu
        .reveal
        .offset(&menu.place(appearance))
        .unwrap_or_else(|| {
            menu_scroll_offset(model.items(), selected_root, appearance, root_height)
        });
    let name = texts(locale)(MessageId::MenuCalculator, "Calculator menu");
    let mut root_menu = View::new(Key::new(0), Part::Menu(Menu::new(model.title())));
    for (idx, item) in model.items().iter().enumerate() {
        let key = idx as u64;
        let hl = selected_root == Some(idx);
        match item {
            MenuItem::Action(st) => {
                root_menu.push(menu_row_part(
                    key,
                    MenuRow::from_command_state(st).highlighted(hl),
                ));
            }
            MenuItem::Submenu { label, enabled, .. } => {
                root_menu.push(menu_row_part(
                    key,
                    MenuRow::submenu_trigger(label.as_str(), *enabled).highlighted(hl),
                ));
            }
            MenuItem::Separator => {
                root_menu.push(View::new(
                    Key::new(key),
                    Part::Separator(Separator::horizontal()),
                ));
            }
        }
    }
    let root_scroll = View::new(
        Key::new(0),
        Part::MenuScroll(ScrollView::new(Axis::Y, name).request(scroll_y)),
    )
    .child(if open_sub.is_some() {
        root_menu
    } else {
        root_menu.focused()
    });
    if let Some((sub_idx, sub_sel)) = open_sub
        && let Some(MenuItem::Submenu { label, items, .. }) = model.items().get(sub_idx)
    {
        let sub_scroll_y = menu
            .submenu_reveal
            .offset(&menu.submenu_place(appearance))
            .unwrap_or_else(|| menu_scroll_offset(items, sub_sel, appearance, submenu_height));
        let mut sub_view = View::new(Key::new(0), Part::Submenu(Submenu::new(label.as_str())));
        for (idx, item) in items.iter().enumerate() {
            let key = idx as u64;
            let hl = sub_sel == Some(idx);
            match item {
                MenuItem::Action(st) => {
                    sub_view.push(menu_row_part(
                        key,
                        MenuRow::from_command_state(st).highlighted(hl),
                    ));
                }
                MenuItem::Separator => {
                    sub_view.push(View::new(
                        Key::new(key),
                        Part::Separator(Separator::horizontal()),
                    ));
                }
                MenuItem::Submenu { .. } => {}
            }
        }
        let panels = if menu.stacks_submenu(appearance) {
            Flex::column().weights([1, 2])
        } else {
            Flex::row().weights([1, 1])
        };
        return View::new(
            Key::new(0),
            Part::Flex(panels.spacing(Space::S).padding(Space::Xs)),
        )
        .child(root_scroll)
        .child(
            View::new(
                Key::new(1),
                Part::MenuScroll(ScrollView::new(Axis::Y, label.as_str()).request(sub_scroll_y)),
            )
            .child(sub_view.focused()),
        )
        .region();
    }
    root_scroll.region()
}

fn palette_option_part(key: u64, option: PaletteOption) -> View<Part> {
    let title = option.title_label();
    let shortcut = option.shortcut_label();
    let inner = match shortcut {
        Some(sc) => View::new(
            Key::new(0),
            Part::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
        )
        .child(View::new(Key::new(0), Part::Label(title)))
        .child(View::new(Key::new(1), Part::Label(sc))),
        None => View::new(Key::new(0), Part::Flex(Flex::row().weights([1])))
            .child(View::new(Key::new(0), Part::Label(title))),
    };
    let inner = match option.reason_label() {
        Some(reason) => View::new(Key::new(0), Part::Flex(Flex::column()))
            .child(inner)
            .child(View::new(Key::new(1), Part::Label(reason))),
        None => inner,
    };
    View::new(Key::new(key), Part::PaletteOption(option)).child(inner)
}

fn palette_scroll_offset(open: &OpenPalette, appearance: Appearance, viewport_h: u32) -> Fx {
    let Some(sel) = open.selected_index() else {
        return Fx::ZERO;
    };
    let tokens = Tokens::for_appearance(appearance);
    let pad_s = whole_px(tokens.space(Space::S));
    let gap_xs = whole_px(tokens.space(Space::Xs));
    let small_h = tokens.line_height(FontSize::Small).map_or(16, whole_px);
    let body_h = tokens.line_height(FontSize::Body).map_or(20, whole_px);
    let header_px = pad_s
        .saturating_add(small_h)
        .saturating_add(gap_xs)
        .saturating_add(body_h)
        .saturating_add(pad_s.saturating_mul(2))
        .saturating_add(gap_xs);
    let row_stride = body_h.saturating_add(gap_xs.saturating_mul(3)).max(24);
    let mut bottom_px = header_px.saturating_add(pad_s);
    for matched in open.matches().iter().take(sel.saturating_add(1)) {
        bottom_px = bottom_px.saturating_add(row_stride);
        if shows_reason(&matched.state) {
            bottom_px = bottom_px.saturating_add(small_h);
        }
    }
    let offset_px = bottom_px.saturating_sub(viewport_h);
    Fx::from_pixels(i32::try_from(offset_px).unwrap_or(0)).unwrap_or(Fx::ZERO)
}

fn build_palette_view(
    palette: &ActivePalette,
    appearance: Appearance,
    locale: Locale,
) -> View<Part> {
    let open = &palette.open;
    let selected = open.selected_index();
    let text = texts(locale);
    let placeholder = text(MessageId::PaletteQueryPlaceholder, "Type a command...");
    let empty_text = text(MessageId::PaletteNoMatches, "No matching commands");
    let query_input = TextInput::from_model("Command query", &palette.query)
        .placeholder(placeholder)
        .focused(true);
    let mut list = View::new(
        Key::new(1),
        Part::PaletteList(PaletteList::new("Matching commands")),
    );
    if open.matches().is_empty() {
        list.push(View::new(
            Key::new(0),
            Part::Label(Label::new(empty_text).color(ColorToken::TextSecondary)),
        ));
    } else {
        for (idx, matched) in open.matches().iter().enumerate() {
            let opt = PaletteOption::from_command_state(&matched.state)
                .highlighted(selected == Some(idx));
            list.push(palette_option_part(idx as u64, opt));
        }
    }
    let dialog = View::new(
        Key::new(0),
        Part::CommandPalette(CommandPalette::new(open.model().title())),
    )
    .child(View::new(Key::new(0), Part::PaletteQuery(query_input)).focused())
    .child(list);
    let scroll_y = palette
        .reveal
        .offset(&palette.place(appearance))
        .unwrap_or_else(|| palette_scroll_offset(open, appearance, palette.viewport_height));
    View::new(
        Key::new(0),
        Part::MenuScroll(ScrollView::new(Axis::Y, "Command palette scroll").request(scroll_y)),
    )
    .child(dialog)
    .region()
}

fn build_dialog_view(dlg: &ActiveDialog) -> View<Part> {
    let group = View::new(Key::new(1), Part::GroupBox(GroupBox::new("Details")))
        .child(View::new(Key::new(0), Part::Label(Label::new(&dlg.detail))));
    let sep = View::new(Key::new(2), Part::Separator(Separator::horizontal()));
    let mut btn_clear = View::new(
        Key::new(4),
        Part::Button(
            Button::new("Clear")
                .default_action()
                .focused(dlg.focused_button == 0),
        ),
    );
    let mut btn_cancel = View::new(
        Key::new(5),
        Part::Button(
            Button::new("Cancel")
                .cancel()
                .focused(dlg.focused_button == 1),
        ),
    );
    if dlg.focused_button == 0 {
        btn_clear = btn_clear.focused();
    } else {
        btn_cancel = btn_cancel.focused();
    }
    let actions = View::new(Key::new(3), Part::Stack(Stack::row().spacing(Space::S)))
        .child(btn_clear)
        .child(btn_cancel);
    View::new(Key::new(0), Part::Dialog(Dialog::application(&dlg.title)))
        .child(group)
        .child(sep)
        .child(actions)
        .region()
}

/// The text that a part of a line read from `start` is copied as: its
/// characters, with its templates as the characters that they stand for.
fn formula_items_text(items: &Items<'_>, start: Start) -> String {
    linear_text(items, start, Writing::Copied).into_text()
}

/// Why a text does not go into the line.
enum NotPasted {
    /// It is no complete formula.
    Incomplete,
    /// It is more than a line holds.
    Rejected(Rejected),
}

/// The line that `text` is, with a template for each division, power, root,
/// absolute value and piecewise value, read from `start` or else as an
/// expression, which can be a part of every line.
fn read_line(text: &str, start: Start) -> Result<Snapshot, NotPasted> {
    let mut reason = NotPasted::Incomplete;
    for start in [start, Start::Input] {
        match Snapshot::read_templates(text, start) {
            Ok(Some(line)) => return Ok(line),
            // Nothing with such a character is a formula.
            Ok(None) | Err(Rejected::Character(_)) => {}
            Err(rejected) => reason = NotPasted::Rejected(rejected),
        }
    }
    Err(reason)
}

/// The kind of the error that `content` is, and the place in the line that it is
/// about: all of it for an error in another text than the line, such as a
/// condition that kalyx made. None for an error that nothing in the line is the
/// cause of.
fn place_of_error(content: &Content) -> Option<(&ErrorKind, Place)> {
    let (kind, place) = match content {
        Content::Error { kind, place, .. }
        | Content::ErrorAt {
            kind,
            place: TextPlace::Input(place),
            ..
        } => (kind, *place),
        Content::ErrorAt { kind, .. } => (kind, Place::Line),
        _ => return None,
    };
    let is_of_the_line = !matches!(
        kind,
        ErrorKind::Cancelled | ErrorKind::DeadlineExceeded | ErrorKind::Internal
    );
    (is_of_the_line || place != Place::Line).then_some((kind, place))
}

/// The name of an undo that takes `change` back, with its English text.
const fn undo_label(change: Option<Change>) -> (MessageId, &'static str) {
    match change {
        Some(Change::Edit) => (MessageId::CmdUndoEdit, "Undo Edit"),
        Some(Change::Deletion(_)) => (MessageId::CmdUndoDeletion, "Undo Delete Entry"),
        Some(Change::Clearing(_)) => (MessageId::CmdUndoClearing, "Undo Clear History"),
        _ => (MessageId::CmdUndo, "Undo"),
    }
}

/// The name of a redo that makes `change` again, with its English text.
const fn redo_label(change: Option<Change>) -> (MessageId, &'static str) {
    match change {
        Some(Change::Edit) => (MessageId::CmdRedoEdit, "Redo Edit"),
        Some(Change::Deletion(_)) => (MessageId::CmdRedoDeletion, "Redo Delete Entry"),
        Some(Change::Clearing(_)) => (MessageId::CmdRedoClearing, "Redo Clear History"),
        _ => (MessageId::CmdRedo, "Redo"),
    }
}

/// What is copied.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Copied {
    text: String,
    /// Whether the text is offered as mathematics too, for a paste that reads it.
    is_formula: bool,
    /// Whether the screen leaves out some of it.
    is_shortened: bool,
}

/// Whether a paste where a line is read from `start` reads `text`.
fn is_formula(text: &str, start: Start) -> bool {
    read_line(text, start).is_ok()
}

/// What the clipboard gets of `copied`, or why it gets nothing: never a part of the
/// text.
fn snapshot_of(copied: &Copied) -> Result<ClipboardSnapshot, CopyError> {
    let bytes = copied.text.as_bytes();
    if bytes.is_empty() {
        return Err(CopyError::NothingToCopy);
    }
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        return Err(CopyError::TooLarge {
            bytes: bytes.len(),
            limit: MAX_CLIPBOARD_BYTES,
        });
    }
    let math = copied.is_formula.then(|| MIME_KOSMO_MATH_V1.to_owned());
    let types = math.into_iter().chain([MIME_TEXT_PLAIN.to_owned()]);
    Ok(ClipboardSnapshot::new(types.collect(), bytes.to_vec()))
}

/// The copy of the whole result `item`, which is shown with what `reading` opened, or
/// `None` when it is no value.
fn value_copy(item: &DisplayItem, reading: &ResultReading) -> Option<Copied> {
    let copied = item.copied()?;
    Some(Copied {
        is_formula: copied.start().is_some(),
        text: copied.into_text(),
        is_shortened: !reading.omissions(item).is_empty(),
    })
}

/// The copy of the part `part` of the result `item`, which is shown with what
/// `reading` opened.
fn part_copy(item: &DisplayItem, reading: &ResultReading, part: ResultRange) -> Option<Copied> {
    let copied = item.copied_part(part)?;
    let is_inside = |omission: &Omission| match omission.origin() {
        Origin::Fragment(left_out) => {
            let (own, all) = (left_out.range(), part.fragment.range());
            all.start <= own.start && own.end <= all.end
        }
        _ => false,
    };
    let is_value = matches!(part.role, ResultRole::Value(_));
    Some(Copied {
        is_formula: copied.start().is_some(),
        text: copied.into_text(),
        is_shortened: is_value && reading.omissions(item).iter().any(is_inside),
    })
}

/// Whether the part `fragment` of `line` has a hole of the line, which is read from
/// `start`: one between its ends, or one at an end where the part, read from
/// `part_start`, misses the same. A part that ends beside a hole misses nothing by
/// itself, such as the `2` of `2x`, or it misses something else, such as the `(2` of
/// `(2x)`. The comparison that is missing at the end of a part counts only when the part
/// begins its block.
fn has_hole_of(line: &Snapshot, start: Start, fragment: Fragment, part_start: Start) -> bool {
    let Some(part) = line.content_of(fragment) else {
        return false;
    };
    let whole = parse(&line.content(), start);
    let holes = whole.holes();
    let is_inside = |at: Position| {
        at.block == fragment.block() && fragment.start() < at.index && at.index < fragment.end()
    };
    if holes.iter().any(|own| is_inside(own.position)) {
        return true;
    }
    // An inequality without its comparison is an expression, and misses nothing as one.
    if parse(&part, Start::Input).completeness() == Completeness::Complete {
        return false;
    }
    let kind = |kind| match kind {
        // A part of spaces has no token, and the line misses an operand there.
        HoleKind::EmptyLine => HoleKind::MissingOperand,
        kind => kind,
    };
    parse(&part, part_start).holes().iter().any(|hole| {
        let mut at = hole.position;
        if at.block == fragment.block() {
            at.index += fragment.start();
            // The comparison can be that of what stands before the part, as behind the
            // `+1` of `x+1`.
            if hole.kind == HoleKind::MissingRelation && fragment.start() > 0 {
                return false;
            }
        }
        holes
            .iter()
            .any(|own| own.position == at && kind(own.kind) == kind(hole.kind))
    })
}

/// The texts of the message catalog of `locale`, each with the English text
/// that stands in when the catalog does not give it.
pub(crate) fn texts(locale: Locale) -> impl Fn(MessageId, &str) -> String {
    let catalog = Catalog::builtin(locale).ok();
    move |id: MessageId, english: &str| text_of(catalog.as_ref(), id, english)
}

/// The text of the message `id` in `catalog`, or else `english`.
fn text_of(catalog: Option<&Catalog>, id: MessageId, english: &str) -> String {
    catalog
        .and_then(|catalog| catalog.format(id, &[]).ok())
        .unwrap_or_else(|| english.to_owned())
}

/// The menu of `items`, or an empty one of the same title when a submenu
/// holds another submenu.
fn titled_menu(title: String, items: Vec<MenuItem>) -> MenuModel {
    MenuModel::new(title.clone(), items).unwrap_or_else(|_| MenuModel::empty(title))
}

/// The submenu named `label` that selects the operation, with every operation
/// in its state of `states`.
fn operation_submenu(label: String, states: &[CommandState]) -> MenuItem {
    let select =
        |operation: Operation| MenuItem::action(take_command_state(states, operation.command()));
    MenuItem::submenu(label, true, Operation::ALL.map(select).to_vec())
}

fn take_command_state(states: &[CommandState], id: CommandId) -> CommandState {
    states
        .iter()
        .find(|st| st.id == id)
        .cloned()
        .unwrap_or_else(|| CommandState::new(id, "").enabled(false))
}

#[cfg(test)]
mod clipboard_tests;
#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod result_tests;
#[cfg(test)]
mod tests;
