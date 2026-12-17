//! The calculator's model, its messages and its view.

use std::collections::VecDeque;
use std::marker::PhantomData;

use kosmo_sdk::kosmo_controls::{Flex, Grid, ListItem, ProgressIndicator, ScrollStep, ScrollView};
use kosmo_sdk::kosmo_jobs::{JobBackend, JobId, Limits, SessionId, Submission, Terminal};
use kosmo_sdk::kosmo_math_controls::{Edit, Formula, ResultView};
use kosmo_sdk::kosmo_math_kalyx::{convert, read_back};
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem};
use kosmo_sdk::kosmo_scratchpad::{Pending, Scratchpad};
use kosmo_sdk::kosmo_types::MonoTime;
use kosmo_sdk::kosmo_ui::{
    self, App, Axis, Binding, CANCEL_JOB, Command, CommandId, CommandState, EVALUATE_SELECTION,
    Key, KeyMapProfile, MenuItem, MenuModel, OPEN_CONTEXT_MENU, Out, REDO, ResultSlot, SCROLL_DOWN,
    SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Space, Tagged, UNDO, View,
};

use crate::entry::{shown_entries, shown_item};
use crate::part::Part;
use crate::port::Jobs;
use crate::{
    BINDINGS, CLEAR_LINE, HISTORY_NAME, HISTORY_SCROLL_NAME, INPUT_NAME, OP_DIFF, OP_EVAL,
    PROGRESS_NAME, RESULT_NAME, REUSE_INPUT, REUSE_RESULT, SWITCH_OPERATION,
};

/// Maximum queued relative scroll steps forwarded to the history [`ScrollView`].
const MAX_PENDING_SCROLL_STEPS: usize = 32;

/// What Execute submits the line for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Evaluate the line.
    #[default]
    Eval,
    /// Differentiate the line with respect to `x`.
    DiffX,
}

impl Operation {
    /// The other operation, which `Ctrl+D` switches to.
    pub const fn switched(self) -> Operation {
        match self {
            Operation::Eval => Operation::DiffX,
            Operation::DiffX => Operation::Eval,
        }
    }

    /// The operation as the view model record writes it: `eval` or
    /// `diff x`.
    pub const fn name(self) -> &'static str {
        match self {
            Operation::Eval => "eval",
            Operation::DiffX => "diff x",
        }
    }

    /// The operation of the job layer and the variable of the request.
    const fn request(self) -> (kosmo_sdk::kosmo_jobs::Operation, &'static str) {
        match self {
            Operation::Eval => (kosmo_sdk::kosmo_jobs::Operation::Eval, ""),
            Operation::DiffX => (kosmo_sdk::kosmo_jobs::Operation::Diff, "x"),
        }
    }
}

/// A message of the calculator, which its controls and its command
/// handler output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// An editing operation of the input line.
    Edit(Edit),
    /// `Ctrl+D`: switch the operation.
    SwitchOperation,
    /// Execute: submit the line with the operation.
    Execute,
    /// Cancel: cancel the latest submission while its job runs.
    Cancel,
    /// Undo: revert the most recent local edit group on the input line.
    Undo,
    /// Redo: reapply the most recently undone local edit group on the input line.
    Redo,
    /// Focus left the window: close the active undo grouping window.
    FocusLost,
    /// Scroll the history viewport upward by one line step.
    ScrollHistoryUp,
    /// Scroll the history viewport downward by one line step.
    ScrollHistoryDown,
    /// Scroll the history viewport upward by one page step.
    ScrollHistoryPageUp,
    /// Scroll the history viewport downward by one page step.
    ScrollHistoryPageDown,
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
///   rejected edit changes nothing;
/// - Undo and Redo step the Scratchpad's local undo/redo stack for the
///   input line, leaving submitted history entries untouched; losing focus
///   closes the active undo grouping window;
/// - Execute prepares the line with the operation, the default limits and
///   no time limit, and submits it; a line that is empty, incomplete or
///   invalid is not submitted, and the formula editing control shows its
///   holes;
/// - the receipt of a submission hands the job's identity, or the refusal,
///   to the Scratchpad, which adds an entry for an accepted one;
/// - Cancel cancels the latest accepted submission while its job has not
///   ended, and does nothing otherwise;
/// - a job report goes to the Scratchpad, which writes the outcome into the
///   entry of its job, and the result of the outcome goes to the result
///   slot, judged against the Scratchpad's versions and latest submission,
///   so that only a current result replaces the one that the result view
///   shows. A job without a result, such as a cancelled one, goes only to
///   its entry. Neither changes the line or its cursor.
pub struct Calculator<B> {
    pad: Scratchpad,
    slot: ResultSlot<DisplayItem, JobId>,
    operation: Operation,
    session: SessionId,
    /// The submissions handed to the execution port, oldest first, whose
    /// receipts have not come yet.
    pending: VecDeque<Pending>,
    /// Current indeterminate progress bar phase (`0..=100`) driven by the
    /// framework frame clock while a job runs, or `None` when idle or un-animated.
    progress_phase: Option<u8>,
    /// Monotonic sequence number for relative history scroll steps forwarded
    /// to the history [`ScrollView`].
    history_scroll_seq: u64,
    /// Bounded queue of relative history scroll steps applied by
    /// [`ScrollView`] against its laid-out clamped offset and viewport extent.
    history_scroll_steps: VecDeque<(u64, ScrollStep)>,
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
            history_scroll_seq: 0,
            history_scroll_steps: VecDeque::new(),
            backend: PhantomData,
        }
    }

    fn push_history_scroll_step(&mut self, step: ScrollStep) {
        self.history_scroll_seq = self.history_scroll_seq.saturating_add(1);
        if self.history_scroll_steps.len() >= MAX_PENDING_SCROLL_STEPS {
            self.history_scroll_steps.pop_front();
        }
        self.history_scroll_steps
            .push_back((self.history_scroll_seq, step));
    }

    /// Whether the current input line can be submitted for evaluation right now.
    pub fn can_evaluate(&self) -> bool {
        !self.has_running_job()
            && !self.pad.line().items().is_empty()
            && convert(&self.pad.line().snapshot()).is_ok()
    }

    /// Whether the input expression of history entry `id` is non-empty and reusable.
    pub fn can_reuse_input(&self, id: JobId) -> bool {
        self.pad
            .entry(id)
            .is_some_and(|entry| !entry.input().items().is_empty())
    }

    /// Whether the result of history entry `id` is a value that
    /// [`kosmo_math_kalyx::read_back`](read_back) accepts for reuse.
    pub fn can_reuse_result(&self, id: JobId) -> bool {
        let Some(entry) = self.pad.entry(id) else {
            return false;
        };
        let Some(item) = shown_item(entry) else {
            return false;
        };
        match item.content {
            Content::Value(ref text) => read_back(text).is_ok(),
            _ => false,
        }
    }

    /// Derives the live [`CommandState`] table of the calculator for `profile`
    /// directly from the current Scratchpad, job, and operation state.
    ///
    /// This table is the single source of truth consumed by [`Self::menu_model`],
    /// [`Self::edit_menu_model`], [`Self::operation_menu_model`], and the scroll
    /// submenu of [`Self::history_entry_menu_model`].
    pub fn command_states(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        let running = self.has_running_job();
        let line_non_empty = !self.pad.line().items().is_empty();
        let with_sc = |st: CommandState| st.with_profile_shortcut(profile, BINDINGS);
        vec![
            with_sc(CommandState::new(EVALUATE_SELECTION, "Evaluate").enabled(self.can_evaluate())),
            with_sc(CommandState::new(CANCEL_JOB, "Cancel").enabled(running)),
            with_sc(CommandState::new(UNDO, "Undo").enabled(!running && self.pad.can_undo())),
            with_sc(CommandState::new(REDO, "Redo").enabled(!running && self.pad.can_redo())),
            with_sc(CommandState::new(OPEN_CONTEXT_MENU, "Context Menu").enabled(!running)),
            with_sc(CommandState::new(SWITCH_OPERATION, "Switch Operation").enabled(!running)),
            with_sc(
                CommandState::new(CLEAR_LINE, "Clear Line").enabled(!running && line_non_empty),
            ),
            with_sc(
                CommandState::new(OP_EVAL, "Evaluate")
                    .enabled(!running)
                    .checked(self.operation == Operation::Eval),
            ),
            with_sc(
                CommandState::new(OP_DIFF, "Differentiate x")
                    .enabled(!running)
                    .checked(self.operation == Operation::DiffX),
            ),
            with_sc(CommandState::new(SCROLL_UP, "Scroll Up").enabled(true)),
            with_sc(CommandState::new(SCROLL_DOWN, "Scroll Down").enabled(true)),
            with_sc(CommandState::new(SCROLL_PAGE_UP, "Page Up").enabled(true)),
            with_sc(CommandState::new(SCROLL_PAGE_DOWN, "Page Down").enabled(true)),
        ]
    }

    /// Builds the primary context [`MenuModel`] directly from
    /// [`Self::command_states`] (idle or running job) for `profile`.
    pub fn menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let running = self.has_running_job();
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = if running {
            vec![
                act(EVALUATE_SELECTION),
                act(CANCEL_JOB),
                act(UNDO),
                act(REDO),
                act(SWITCH_OPERATION),
                MenuItem::Separator,
                act(SCROLL_UP),
                act(SCROLL_DOWN),
            ]
        } else {
            vec![
                act(EVALUATE_SELECTION),
                act(CANCEL_JOB),
                act(UNDO),
                act(REDO),
                act(OPEN_CONTEXT_MENU),
                MenuItem::Separator,
                MenuItem::submenu("Operation", true, vec![act(OP_EVAL), act(OP_DIFF)]),
                MenuItem::Separator,
                act(SCROLL_UP),
                act(SCROLL_DOWN),
            ]
        };
        MenuModel::new("Calculator", items).unwrap_or_else(|_| MenuModel::empty("Calculator"))
    }

    /// Builds the edit [`MenuModel`] (Evaluate, Cancel, Undo, Redo, Clear Line)
    /// directly from [`Self::command_states`] for `profile`.
    pub fn edit_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            act(CANCEL_JOB),
            act(UNDO),
            act(REDO),
            act(CLEAR_LINE),
        ];
        MenuModel::new("Calculator", items).unwrap_or_else(|_| MenuModel::empty("Calculator"))
    }

    /// Builds the operation-selector [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`.
    pub fn operation_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            MenuItem::Separator,
            MenuItem::submenu(
                "Operation",
                !self.has_running_job(),
                vec![act(OP_EVAL), act(OP_DIFF)],
            ),
        ];
        MenuModel::new("Calculator", items).unwrap_or_else(|_| MenuModel::empty("Calculator"))
    }

    /// Builds the history-entry context [`MenuModel`] for `entry_id`, deriving
    /// `ReuseInput` and `ReuseResult` (via [`read_back`]) from the real history
    /// entry alongside the `Scroll` submenu sourced from [`Self::command_states`].
    pub fn history_entry_menu_model(&self, entry_id: JobId, profile: KeyMapProfile) -> MenuModel {
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let entry_act = |id, label, enabled| {
            MenuItem::action(
                CommandState::new(id, label)
                    .enabled(enabled)
                    .with_profile_shortcut(profile, BINDINGS),
            )
        };
        let items = vec![
            entry_act(REUSE_INPUT, "Reuse Input", self.can_reuse_input(entry_id)),
            entry_act(
                REUSE_RESULT,
                "Reuse Result",
                self.can_reuse_result(entry_id),
            ),
            MenuItem::Separator,
            MenuItem::submenu(
                "Scroll",
                true,
                vec![
                    act(SCROLL_UP),
                    act(SCROLL_DOWN),
                    act(SCROLL_PAGE_UP),
                    act(SCROLL_PAGE_DOWN),
                ],
            ),
        ];
        MenuModel::new("History Entry", items).unwrap_or_else(|_| MenuModel::empty("History Entry"))
    }

    /// Whether any accepted job is still awaiting its terminal outcome.
    pub fn has_running_job(&self) -> bool {
        self.pad
            .history()
            .iter()
            .any(|entry| entry.outcome().is_none())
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

    /// The view model record: what the calculator shows, one entry per
    /// line, as the [crate documentation](crate) describes.
    pub fn record(&self) -> Vec<String> {
        let input = self.input();
        let entries = shown_entries(self.pad.history());
        let mut lines = vec![
            format!("operation {}", self.operation.name()),
            format!(
                "input {} cursor {}",
                input.value(),
                self.pad.line().cursor().index
            ),
            match self.result().text() {
                Some(text) => format!("result {text}"),
                None => "result -".to_string(),
            },
            format!("history {}", entries.len()),
        ];
        lines.extend(
            (1..)
                .zip(&entries)
                .map(|(k, (_, text))| format!("entry {k} {text}")),
        );
        lines
    }

    /// The formula editing control over the input line.
    fn input(&self) -> Formula<Action> {
        Formula::new(INPUT_NAME, self.pad.line(), Action::Edit)
    }

    /// The result view of the slot's display value.
    fn result(&self) -> ResultView {
        let shown = self
            .slot
            .shown(self.pad.versions(), self.pad.latest().as_ref());
        ResultView::new(RESULT_NAME, shown)
    }

    /// Applies `edit` to the input line at the round's injected clock `time`.
    fn edit(&mut self, edit: Edit, time: MonoTime) {
        // A rejected edit changes nothing, as the Scratchpad states.
        let _ = match edit {
            Edit::InsertChar(c) => self.pad.insert_char_at(c, time),
            Edit::DeleteBackward => self.pad.delete_backward_at(time),
            Edit::MoveLeft => {
                self.pad.move_left();
                Ok(())
            }
            Edit::MoveRight => {
                self.pad.move_right();
                Ok(())
            }
            // An operation that a later release adds.
            _ => Ok(()),
        };
    }

    /// The submission of the line with the operation, which waits for its
    /// receipt; `None` for a line that is not submitted.
    fn submission(&mut self) -> Option<Submission> {
        let (job, variable) = self.operation.request();
        let (submission, pending) = self
            .pad
            .prepare(self.session, job, variable, Limits::new(), None)
            .ok()?;
        self.pending.push_back(pending);
        Some(submission)
    }

    /// The latest accepted submission while its job has not ended.
    fn running(&self) -> Option<JobId> {
        let id = self.pad.latest()?;
        let entry = self.pad.entry(id)?;
        entry.outcome().is_none().then_some(id)
    }

    /// The receipt of the oldest submission that waits for one: its job,
    /// or its refusal.
    fn receipt(&mut self, answer: Result<JobId, kosmo_sdk::kosmo_jobs::Rejected>) {
        if let Some(pending) = self.pending.pop_front() {
            // A refused submission changes nothing. An accepted one that
            // does not come after the latest has no entry, and its terminal
            // state counts toward the discard count.
            let _ = self.pad.accept(pending, answer);
        }
    }

    /// Delivers the terminal state of a job.
    fn deliver(&mut self, terminal: &Terminal) {
        let id = terminal.id();
        // The Scratchpad writes the outcome into the entry of the job, or
        // counts it toward the discard count.
        let _ = self.pad.deliver(terminal);
        if !self.has_running_job() {
            self.progress_phase = None;
        }
        let Some(value) = self.pad.entry(id).and_then(shown_item) else {
            return;
        };
        let result = Tagged {
            value,
            versions: terminal.versions(),
            submission: id,
        };
        // The entry of the job holds the result already, current or not.
        let _ = self
            .slot
            .deliver(result, self.pad.versions(), self.pad.latest().as_ref());
    }
}

impl<B: JobBackend> App for Calculator<B> {
    type Message = Action;
    type Control = Part;
    type Port = Jobs<B>;

    fn update(&mut self, message: kosmo_ui::Message<Self>, out: &mut Out<Self>) {
        let time = out.time();
        match message {
            kosmo_ui::Message::Own(Action::Edit(edit)) => self.edit(edit, time),
            kosmo_ui::Message::Own(Action::SwitchOperation) => {
                self.operation = self.operation.switched();
            }
            kosmo_ui::Message::Own(Action::Execute) => {
                if let Some(submission) = self.submission() {
                    out.submit(submission);
                }
            }
            kosmo_ui::Message::Own(Action::Cancel) => {
                if let Some(id) = self.running() {
                    out.cancel(id);
                }
            }
            kosmo_ui::Message::Own(Action::Undo) => {
                let _ = self.pad.undo();
            }
            kosmo_ui::Message::Own(Action::Redo) => {
                let _ = self.pad.redo();
            }
            kosmo_ui::Message::Own(Action::FocusLost) => {
                self.pad.close_undo_group();
            }
            kosmo_ui::Message::Own(Action::ScrollHistoryUp) => {
                self.push_history_scroll_step(ScrollStep::LineUp);
            }
            kosmo_ui::Message::Own(Action::ScrollHistoryDown) => {
                self.push_history_scroll_step(ScrollStep::LineDown);
            }
            kosmo_ui::Message::Own(Action::ScrollHistoryPageUp) => {
                self.push_history_scroll_step(ScrollStep::PageUp);
            }
            kosmo_ui::Message::Own(Action::ScrollHistoryPageDown) => {
                self.push_history_scroll_step(ScrollStep::PageDown);
            }
            kosmo_ui::Message::Accepted(id) => self.receipt(Ok(id)),
            kosmo_ui::Message::Rejected(rejected) => self.receipt(Err(rejected)),
            kosmo_ui::Message::Report(terminal) => self.deliver(&terminal),
            // The calculator requests no timer, and kinds of messages that
            // later releases add change nothing.
            _ => {}
        }
    }

    fn view(&self) -> View<Part> {
        let mut grid = View::new(
            Key::new(0),
            Part::History(
                Grid::weighted(&[1])
                    .with_name(HISTORY_NAME)
                    .row_gap(Space::Xs),
            ),
        );
        for (id, text) in shown_entries(self.pad.history()) {
            grid.push(View::new(
                Key::new(id.get()),
                Part::Entry(ListItem::new(text)),
            ));
        }
        let scroll = View::new(
            Key::new(2),
            Part::HistoryScroll(
                ScrollView::new(Axis::Y, HISTORY_SCROLL_NAME)
                    .steps(self.history_scroll_steps.iter().copied()),
            ),
        )
        .child(grid);
        if self.has_running_job()
            && let Some(phase) = self.progress_phase
        {
            let column = Flex::column()
                .weights([0, 0, 0, 1])
                .spacing(Space::S)
                .padding(Space::M);
            return View::new(Key::new(0), Part::Window(column))
                .child(View::new(Key::new(0), Part::Input(self.input())).focused())
                .child(View::new(Key::new(1), Part::Result(self.result())))
                .child(View::new(
                    Key::new(3),
                    Part::Progress(ProgressIndicator::indeterminate(PROGRESS_NAME, phase)),
                ))
                .child(scroll)
                .region();
        }
        let column = Flex::column()
            .weights([0, 0, 1])
            .spacing(Space::S)
            .padding(Space::M);
        View::new(Key::new(0), Part::Window(column))
            .child(View::new(Key::new(0), Part::Input(self.input())).focused())
            .child(View::new(Key::new(1), Part::Result(self.result())))
            .child(scroll)
            .region()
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
            SCROLL_UP => Some(Action::ScrollHistoryUp),
            SCROLL_DOWN => Some(Action::ScrollHistoryDown),
            SCROLL_PAGE_UP => Some(Action::ScrollHistoryPageUp),
            SCROLL_PAGE_DOWN => Some(Action::ScrollHistoryPageDown),
            _ => None,
        }
    }
}

fn take_command_state(states: &[CommandState], id: CommandId) -> CommandState {
    states
        .iter()
        .find(|st| st.id == id)
        .cloned()
        .unwrap_or_else(|| CommandState::new(id, "").enabled(false))
}

#[cfg(test)]
mod tests;
