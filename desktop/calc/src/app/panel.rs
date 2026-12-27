//! The panels of templates and of functions over the input line: which one is
//! open, and what a choice in it does.

use kosmo_sdk::kosmo_controls::{PaletteList, TextEdit};
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_math_controls::{Edit, InsertPanel, PanelAction, PanelChoice, PanelOutcome};
use kosmo_sdk::kosmo_types::MonoTime;
use kosmo_sdk::kosmo_ui::{EffectiveGen, ListPlace, MenuTarget, SurfaceId, TextModel};

use super::{Calculator, Operation};

/// A panel from which the user inserts something into the input line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelKind {
    /// The panel of templates.
    Templates,
    /// The panel of functions, constants and operations.
    Functions,
}

/// An open panel and the popup surface that shows it.
#[derive(Clone, Debug)]
pub struct ActivePanel {
    surface: SurfaceId,
    /// Where the focus was when the panel was opened.
    target: MenuTarget,
    panel: InsertPanel,
}

impl ActivePanel {
    /// The popup surface of the panel.
    pub const fn surface(&self) -> SurfaceId {
        self.surface
    }

    /// The panel: its entries, its query and the selected entry.
    pub const fn panel(&self) -> &InsertPanel {
        &self.panel
    }

    /// Whether the focus, now at `surface` with `now`, is no longer where it was
    /// when the panel was opened.
    pub(super) fn is_stale(&self, surface: SurfaceId, now: EffectiveGen) -> bool {
        !self.target.matches(surface, now)
    }
}

/// The open panel, and what the driver of the surfaces has to do for the panels.
#[derive(Debug, Default)]
pub(super) struct Panels {
    /// The open panel.
    pub(super) active: Option<ActivePanel>,
    /// The panel that needs a surface.
    opens: Option<PanelKind>,
    /// The surface that no panel needs any more.
    closes: Option<SurfaceId>,
}

impl Panels {
    /// Edits the query of the open panel with `edit`.
    pub(super) fn edit_query<T>(&mut self, edit: impl FnOnce(&mut TextModel) -> T) -> Option<T> {
        Some(self.active.as_mut()?.panel.edit_query(edit))
    }
}

impl<B: JobBackend> Calculator<B> {
    /// The open panel of templates or of functions, if any.
    pub const fn active_panel(&self) -> Option<&ActivePanel> {
        self.panels.active.as_ref()
    }

    /// The operation with the name `name` in the panel of functions.
    fn operation_of(name: &str) -> Option<Operation> {
        let mut all = Operation::ALL.into_iter();
        all.find(|operation| operation.request().0.name() == name)
    }

    /// The panel `kind` for the input line as it is now, in the language of the
    /// calculator.
    pub(crate) fn new_panel(&self, kind: PanelKind) -> Option<InsertPanel> {
        let line = Some(self.pad.line());
        let panel = match kind {
            PanelKind::Templates => InsertPanel::templates(self.locale, line),
            PanelKind::Functions => {
                let names = Operation::ALL.map(|operation| operation.request().0.name());
                InsertPanel::functions(self.locale, line, &names)
            }
        };
        panel.ok()
    }

    /// Asks the driver for a surface for the panel `kind`.
    pub(super) fn request_panel(&mut self, kind: PanelKind) {
        if !self.has_overlay() {
            self.panels.opens = Some(kind);
        }
    }

    /// Takes the panel that needs a surface.
    pub fn take_panel_open_request(&mut self) -> Option<PanelKind> {
        self.panels.opens.take()
    }

    /// Opens `panel` on the popup surface `surface`, over the focus `target`. The
    /// focus goes back from a selected entry of the history to the input line, into
    /// which the panel inserts.
    pub(crate) fn attach_panel(
        &mut self,
        surface: SurfaceId,
        target: MenuTarget,
        panel: InsertPanel,
    ) {
        let before = self.selection.place();
        self.selection.clear();
        self.follow_place(before);
        self.panels.active = Some(ActivePanel {
            surface,
            target,
            panel,
        });
    }

    /// Closes the open panel without a choice.
    pub fn close_panel(&mut self) {
        if let Some(active) = self.panels.active.take() {
            self.panels.closes = Some(active.surface);
        }
    }

    /// Forgets the open panel when its surface `lost` is gone, and says whether it
    /// was open there.
    pub(super) fn forget_panel_on(&mut self, lost: SurfaceId) -> bool {
        let is_there = self.panels.active.as_ref().map(ActivePanel::surface) == Some(lost);
        if is_there {
            self.panels = Panels::default();
            self.forget_clipboard_of_query();
        }
        is_there
    }

    /// Takes the request to destroy `surface`, if no panel needs it any more.
    pub(crate) fn take_panel_close_request(&mut self, surface: SurfaceId) -> bool {
        let is_closed = self.panels.closes == Some(surface);
        if is_closed {
            self.panels.closes = None;
        }
        is_closed
    }

    /// Learns where the list of the open panel was laid out.
    pub(crate) fn panel_laid_out(&mut self, list: &PaletteList, place: &ListPlace) {
        if let Some(active) = self.panels.active.as_mut() {
            active.panel.laid_out(list, place);
        }
    }

    /// Does what `action` asks for in the open panel. What is chosen there goes
    /// into the line as one step of undo, or becomes the current operation.
    pub(super) fn act_in_panel(&mut self, action: PanelAction, time: MonoTime) {
        if let PanelAction::Query(edit @ (TextEdit::Copy | TextEdit::Cut | TextEdit::Paste)) =
            action
        {
            self.use_clipboard_in_query(edit, time);
            return;
        }
        let Some(active) = self.panels.active.as_mut() else {
            // An earlier key of the round closed the panel, and the focus follows only
            // after the round. Typing goes on in the line.
            if let PanelAction::Query(TextEdit::InsertChar(typed)) = action {
                self.edit(Edit::TypeChar(typed), time);
            }
            return;
        };
        let Some(outcome) = active.panel.apply(action, time) else {
            return;
        };
        self.close_panel();
        // A key that came together with that of the panel can have selected an
        // entry of the history in the meantime.
        self.selection.clear();
        match outcome {
            PanelOutcome::Chosen(PanelChoice::Insert(insertion)) => {
                let done = self.pad.insert_at(insertion, time);
                self.show_refusal(done);
            }
            PanelOutcome::Chosen(PanelChoice::Operation(name)) => {
                if let Some(operation) = Self::operation_of(name) {
                    self.switch_to(operation);
                    self.come_back_with(operation);
                }
            }
            PanelOutcome::Closed => {}
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
