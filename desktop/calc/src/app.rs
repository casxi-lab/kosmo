//! The calculator's model, its messages and its view.

use std::collections::VecDeque;
use std::marker::PhantomData;

use kosmo_sdk::kosmo_controls::{
    Button, CommandPalette, Dialog, Flex, Grid, GroupBox, Label, ListItem, Menu, MenuRow,
    PaletteList, PaletteOption, ProgressIndicator, ScrollStep, ScrollView, Separator, Stack,
    Submenu, TextEdit, TextInput,
};
use kosmo_sdk::kosmo_jobs::{JobBackend, JobId, Limits, SessionId, Submission, Terminal};
use kosmo_sdk::kosmo_math_controls::{Edit, Formula, ResultView};
use kosmo_sdk::kosmo_math_kalyx::{convert, read_back};
use kosmo_sdk::kosmo_math_model::display::{Content, DisplayItem};
use kosmo_sdk::kosmo_scratchpad::{Pending, Scratchpad};
use kosmo_sdk::kosmo_types::{Fx, MonoTime};
use kosmo_sdk::kosmo_ui::{
    self, App, Appearance, Axis, Binding, CANCEL_JOB, CYCLE_FONT_TIER, Catalog, ColorToken,
    Command, CommandId, CommandPaletteModel, CommandState, ContrastMode, DIALOG_ACTIVATE,
    DISMISS_OVERLAY, EVALUATE_SELECTION, EffectiveGen, FontSize, Key, KeyMapProfile, Locale,
    MENU_ACTIVATE, MENU_CLOSE_SUBMENU, MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, MenuExecError,
    MenuItem, MenuModel, MenuNavOutcome, MenuTarget, MessageId, OPEN_COMMAND_PALETTE,
    OPEN_CONTEXT_MENU, OpenMenu, OpenPalette, Out, PaletteNavOutcome, REDO, ResultSlot,
    SCROLL_DOWN, SCROLL_PAGE_DOWN, SCROLL_PAGE_UP, SCROLL_UP, Space, SurfaceId,
    TOGGLE_HIGH_CONTRAST, Tagged, TextModel, Tokens, UNDO, View,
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
    /// Explicitly select `Operation::Eval` or `Operation::DiffX`.
    SelectOperation(Operation),
    /// Toggle between standard and high-contrast appearance tokens.
    ToggleHighContrast,
    /// Advance the font-size scaling tier by one step.
    CycleFontTier,
    /// Open the calculator's command palette on a popup surface.
    OpenCommandPalette,
    /// An editing operation applied to the active command palette query input.
    PaletteQueryEdit(TextEdit),
}

/// Active interactive context menu bound to a popup surface.
#[derive(Clone, Debug)]
pub struct ActiveMenu {
    surface: SurfaceId,
    open: OpenMenu,
    profile: KeyMapProfile,
    viewport_height: u32,
}

impl ActiveMenu {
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

    /// Current popup viewport height in logical pixels used to scroll long menus.
    pub const fn viewport_height(&self) -> u32 {
        self.viewport_height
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
}

impl ActivePalette {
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
            observed_focus: None,
            active_menu: None,
            menu_open_requested: false,
            menu_close_request: None,
            last_menu_error: None,
            last_menu_command: None,
            active_palette: None,
            palette_open_requested: false,
            palette_close_request: None,
            last_palette_error: None,
            last_palette_command: None,
            active_dialog: None,
            dialog_open_requested: false,
            dialog_close_request: None,
            last_dialog_outcome: None,
            appearance: Appearance::STANDARD,
            locale: Locale::En,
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
        let mut cleared = false;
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

    /// Clears all auxiliary menu, palette, and dialog state when the main
    /// surface itself is lost across a display-server restart.
    pub fn clear_all_aux_on_main_lost(&mut self) {
        self.active_menu = None;
        self.menu_open_requested = false;
        self.menu_close_request = None;
        self.active_palette = None;
        self.palette_open_requested = false;
        self.palette_close_request = None;
        self.active_dialog = None;
        self.dialog_open_requested = false;
        self.dialog_close_request = None;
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

    /// Updates the popup viewport height in logical pixels used to keep the
    /// highlighted menu item scrolled into view. Returns `true` if changed.
    pub fn set_menu_viewport_height(&mut self, height: u32) -> bool {
        let clamped = height.max(1);
        if let Some(menu) = self.active_menu.as_mut()
            && menu.viewport_height != clamped
        {
            menu.viewport_height = clamped;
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
    /// closes any open context menu or command palette whose captured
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
        });
    }

    /// Closes any active command palette (for example after `SurfaceClosed` /
    /// server `PopupDismissed`) without executing a command.
    pub fn close_command_palette(&mut self) {
        if let Some(palette) = self.active_palette.take() {
            self.palette_close_request = Some(palette.surface);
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
    /// building its [`Self::popup_menu_model`] for `profile`.
    pub fn attach_context_menu(
        &mut self,
        popup_surface: SurfaceId,
        target: MenuTarget,
        profile: KeyMapProfile,
    ) {
        self.observed_focus = Some((target.surface, target.effective_gen));
        self.last_menu_error = None;
        let open = OpenMenu::open(self.popup_menu_model(profile), target);
        self.active_menu = Some(ActiveMenu {
            surface: popup_surface,
            open,
            profile,
            viewport_height: crate::DEFAULT_POPUP_SIZE.1,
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
        let (toggle_hc_label, cycle_font_label) = match Catalog::builtin(self.locale) {
            Ok(cat) => (
                cat.format(MessageId::CmdToggleHighContrast, &[])
                    .unwrap_or_else(|_| "Toggle High Contrast".to_owned()),
                cat.format(MessageId::CmdCycleFontTier, &[])
                    .unwrap_or_else(|_| "Next Font Size".to_owned()),
            ),
            Err(_) => (
                "Toggle High Contrast".to_owned(),
                "Next Font Size".to_owned(),
            ),
        };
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
            with_sc(
                CommandState::new(TOGGLE_HIGH_CONTRAST, toggle_hc_label)
                    .enabled(true)
                    .checked(self.appearance.contrast == ContrastMode::HighContrast),
            ),
            with_sc(CommandState::new(CYCLE_FONT_TIER, cycle_font_label).enabled(true)),
        ]
    }

    /// Returns the command-palette entries of the calculator for `profile`,
    /// sourced directly from [`Self::command_states`] so palette and menu
    /// states stay identical.
    ///
    /// Includes the calculator's user-invocable semantic commands plus the
    /// appearance commands, excluding opener/viewport-navigation meta-commands,
    /// row-bound history actions, and shell commands.
    pub fn palette_commands(&self, profile: KeyMapProfile) -> Vec<CommandState> {
        self.command_states(profile)
            .into_iter()
            .filter(|st| {
                matches!(
                    st.id,
                    EVALUATE_SELECTION
                        | CANCEL_JOB
                        | UNDO
                        | REDO
                        | SWITCH_OPERATION
                        | CLEAR_LINE
                        | OP_EVAL
                        | OP_DIFF
                        | TOGGLE_HIGH_CONTRAST
                        | CYCLE_FONT_TIER
                )
            })
            .collect()
    }

    /// Builds the calculator's [`CommandPaletteModel`] for `profile` with the
    /// localized palette title from the active [`Locale`].
    pub fn palette_model(&self, profile: KeyMapProfile) -> CommandPaletteModel {
        let title = Catalog::builtin(self.locale)
            .and_then(|cat| cat.format(MessageId::PaletteTitle, &[]))
            .unwrap_or_else(|_| "Command Palette".to_owned());
        CommandPaletteModel::new(title, self.palette_commands(profile))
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

    /// Builds the interactive popup context [`MenuModel`] directly from
    /// [`Self::command_states`] for `profile`, replacing the redundant
    /// `Context Menu` action with `Clear Line` (which opens the modal
    /// `"Clear Input"` dialog) when idle.
    pub fn popup_menu_model(&self, profile: KeyMapProfile) -> MenuModel {
        let running = self.has_running_job();
        if running {
            return self.menu_model(profile);
        }
        let states = self.command_states(profile);
        let act = |id: CommandId| MenuItem::action(take_command_state(&states, id));
        let items = vec![
            act(EVALUATE_SELECTION),
            act(CANCEL_JOB),
            act(UNDO),
            act(REDO),
            act(CLEAR_LINE),
            MenuItem::Separator,
            MenuItem::submenu("Operation", true, vec![act(OP_EVAL), act(OP_DIFF)]),
            MenuItem::Separator,
            act(SCROLL_UP),
            act(SCROLL_DOWN),
        ];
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
            kosmo_ui::Message::Own(Action::OpenContextMenu) => {
                if !self.has_running_job()
                    && self.active_menu.is_none()
                    && self.active_palette.is_none()
                    && self.active_dialog.is_none()
                {
                    self.menu_open_requested = true;
                }
            }
            kosmo_ui::Message::Own(Action::OpenCommandPalette) => {
                if self.active_palette.is_none()
                    && self.active_menu.is_none()
                    && self.active_dialog.is_none()
                {
                    self.palette_open_requested = true;
                }
            }
            kosmo_ui::Message::Own(Action::PaletteQueryEdit(edit)) => {
                if let Some(palette) = self.active_palette.as_mut() {
                    if edit.apply(&mut palette.query, time) {
                        palette.open.set_query(palette.query.text());
                    }
                    self.last_palette_error = None;
                }
            }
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
                if !self.has_running_job()
                    && !self.pad.line().items().is_empty()
                    && self.active_dialog.is_none()
                {
                    self.dialog_open_requested = true;
                }
            }
            kosmo_ui::Message::Own(Action::SelectOperation(op)) => {
                self.operation = op;
            }
            kosmo_ui::Message::Own(Action::ToggleHighContrast) => {
                self.dispatch_menu_command(TOGGLE_HIGH_CONTRAST, time, out);
            }
            kosmo_ui::Message::Own(Action::CycleFontTier) => {
                self.dispatch_menu_command(CYCLE_FONT_TIER, time, out);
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

    fn surface_view(&self, surface: SurfaceId) -> Option<View<Part>> {
        if let Some(palette) = self.active_palette.as_ref()
            && palette.surface == surface
        {
            return Some(build_palette_view(palette, self.appearance, self.locale));
        }
        if let Some(menu) = self.active_menu.as_ref()
            && menu.surface == surface
        {
            return Some(build_menu_view(menu));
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
            SCROLL_UP => Some(Action::ScrollHistoryUp),
            SCROLL_DOWN => Some(Action::ScrollHistoryDown),
            SCROLL_PAGE_UP => Some(Action::ScrollHistoryPageUp),
            SCROLL_PAGE_DOWN => Some(Action::ScrollHistoryPageDown),
            OPEN_CONTEXT_MENU => Some(Action::OpenContextMenu),
            OPEN_COMMAND_PALETTE => Some(Action::OpenCommandPalette),
            MENU_PREV => Some(Action::MenuPrev),
            MENU_NEXT => Some(Action::MenuNext),
            MENU_OPEN_SUBMENU => Some(Action::MenuOpenSubmenu),
            MENU_CLOSE_SUBMENU => Some(Action::MenuCloseSubmenu),
            MENU_ACTIVATE => Some(Action::MenuActivate),
            DISMISS_OVERLAY => Some(Action::DismissOverlay),
            DIALOG_ACTIVATE => Some(Action::DialogActivate),
            CLEAR_LINE => Some(Action::ClearLine),
            OP_EVAL => Some(Action::SelectOperation(Operation::Eval)),
            OP_DIFF => Some(Action::SelectOperation(Operation::DiffX)),
            TOGGLE_HIGH_CONTRAST => Some(Action::ToggleHighContrast),
            CYCLE_FONT_TIER => Some(Action::CycleFontTier),
            _ => None,
        }
    }

    fn appearance(&self) -> Appearance {
        self.appearance
    }
}

impl<B: JobBackend> Calculator<B> {
    fn dispatch_menu_command(&mut self, cmd_id: CommandId, _time: MonoTime, out: &mut Out<Self>) {
        match cmd_id {
            EVALUATE_SELECTION => {
                if let Some(submission) = self.submission() {
                    out.submit(submission);
                }
            }
            CANCEL_JOB => {
                if let Some(id) = self.running() {
                    out.cancel(id);
                }
            }
            UNDO => {
                let _ = self.pad.undo();
            }
            REDO => {
                let _ = self.pad.redo();
            }
            SWITCH_OPERATION => {
                self.operation = self.operation.switched();
            }
            OP_EVAL => {
                self.operation = Operation::Eval;
            }
            OP_DIFF => {
                self.operation = Operation::DiffX;
            }
            CLEAR_LINE => {
                if !self.has_running_job()
                    && !self.pad.line().items().is_empty()
                    && self.active_dialog.is_none()
                {
                    self.dialog_open_requested = true;
                }
            }
            OPEN_CONTEXT_MENU => {
                if !self.has_running_job() {
                    self.menu_open_requested = true;
                }
            }
            SCROLL_UP => self.push_history_scroll_step(ScrollStep::LineUp),
            SCROLL_DOWN => self.push_history_scroll_step(ScrollStep::LineDown),
            SCROLL_PAGE_UP => self.push_history_scroll_step(ScrollStep::PageUp),
            SCROLL_PAGE_DOWN => self.push_history_scroll_step(ScrollStep::PageDown),
            TOGGLE_HIGH_CONTRAST => {
                self.toggle_high_contrast();
            }
            CYCLE_FONT_TIER => {
                self.cycle_font_tier();
            }
            _ => {}
        }
    }
}

fn menu_row_part(key: u64, row: MenuRow) -> View<Part> {
    let title = row.title_label();
    let shortcut = row.shortcut_label();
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
    View::new(Key::new(key), Part::MenuRow(row)).child(inner)
}

fn menu_scroll_offset(model: &MenuModel, selected: Option<usize>, viewport_h: u32) -> Fx {
    let Some(sel) = selected else {
        return Fx::ZERO;
    };
    // Conservative layout metrics matching `Menu` (`Space::S` padding,
    // `Space::Xs` spacing, small title ~21 px, row height ~27.2 px / stride ~29.2 px,
    // separator stride ~3 px).
    let mut y_px: u32 = 21;
    for (idx, item) in model.items().iter().enumerate() {
        if idx == sel {
            let row_bottom_px = y_px.saturating_add(34);
            let offset_px = row_bottom_px.saturating_sub(viewport_h);
            return Fx::from_pixels(i32::try_from(offset_px).unwrap_or(0)).unwrap_or(Fx::ZERO);
        }
        y_px = y_px.saturating_add(match item {
            MenuItem::Separator => 4,
            MenuItem::Action(_) | MenuItem::Submenu { .. } => 30,
        });
    }
    Fx::ZERO
}

fn build_menu_view(menu: &ActiveMenu) -> View<Part> {
    let open = &menu.open;
    let model = open.model();
    let selected_root = open.selected_root();
    let open_sub = open.open_submenu();
    let scroll_y = menu_scroll_offset(model, selected_root, menu.viewport_height);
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
        Part::MenuScroll(ScrollView::new(Axis::Y, "Calculator menu").request(scroll_y)),
    )
    .child(if open_sub.is_some() {
        root_menu
    } else {
        root_menu.focused()
    });
    if let Some((sub_idx, sub_sel)) = open_sub
        && let Some(MenuItem::Submenu { label, items, .. }) = model.items().get(sub_idx)
    {
        let mut sub_view = View::new(Key::new(1), Part::Submenu(Submenu::new(label.as_str())));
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
        return View::new(
            Key::new(0),
            Part::Flex(
                Flex::row()
                    .weights([1, 1])
                    .spacing(Space::S)
                    .padding(Space::Xs),
            ),
        )
        .child(root_scroll)
        .child(sub_view.focused())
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
    View::new(Key::new(key), Part::PaletteOption(option)).child(inner)
}

fn palette_scroll_offset(open: &OpenPalette, appearance: Appearance, viewport_h: u32) -> Fx {
    let Some(sel) = open.selected_index() else {
        return Fx::ZERO;
    };
    let tokens = Tokens::for_appearance(appearance);
    let unit = Fx::from_pixels(1).map_or(64, Fx::units).max(1);
    let to_px = |fx: Fx| fx.units().saturating_add(unit - 1) / unit;
    let pad_s = to_px(tokens.space(Space::S));
    let gap_xs = to_px(tokens.space(Space::Xs));
    let small_h = tokens.line_height(FontSize::Small).map_or(16, to_px);
    let body_h = tokens.line_height(FontSize::Body).map_or(20, to_px);
    let header_px = pad_s
        .saturating_add(small_h)
        .saturating_add(gap_xs)
        .saturating_add(body_h)
        .saturating_add(pad_s.saturating_mul(2))
        .saturating_add(gap_xs);
    let row_stride = body_h.saturating_add(gap_xs.saturating_mul(3)).max(24);
    let sel_i32 = i32::try_from(sel).unwrap_or(0);
    let row_bottom = header_px
        .saturating_add(sel_i32.saturating_add(1).saturating_mul(row_stride))
        .saturating_add(pad_s);
    let vp_i32 = i32::try_from(viewport_h).unwrap_or(i32::MAX);
    let offset_px = row_bottom.saturating_sub(vp_i32).max(0);
    Fx::from_pixels(offset_px).unwrap_or(Fx::ZERO)
}

fn build_palette_view(
    palette: &ActivePalette,
    appearance: Appearance,
    locale: Locale,
) -> View<Part> {
    let open = &palette.open;
    let selected = open.selected_index();
    let (placeholder, empty_text) = match Catalog::builtin(locale) {
        Ok(cat) => (
            cat.format(MessageId::PaletteQueryPlaceholder, &[])
                .unwrap_or_else(|_| "Type a command...".to_owned()),
            cat.format(MessageId::PaletteNoMatches, &[])
                .unwrap_or_else(|_| "No matching commands".to_owned()),
        ),
        Err(_) => (
            "Type a command...".to_owned(),
            "No matching commands".to_owned(),
        ),
    };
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
    let scroll_y = palette_scroll_offset(open, appearance, palette.viewport_height);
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

fn take_command_state(states: &[CommandState], id: CommandId) -> CommandState {
    states
        .iter()
        .find(|st| st.id == id)
        .cloned()
        .unwrap_or_else(|| CommandState::new(id, "").enabled(false))
}

#[cfg(test)]
mod tests;
