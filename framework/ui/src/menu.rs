//! Menu models, command presentation states, target-and-generation capture,
//! and single-level submenu navigation state.

use std::fmt::{self, Write as _};

use crate::command::{
    Binding, CommandId, DISMISS_OVERLAY, KeyMapProfile, MENU_ACTIVATE, MENU_CLOSE_SUBMENU,
    MENU_NEXT, MENU_OPEN_SUBMENU, MENU_PREV, shortcut_for_profile,
};
use crate::focus::{EffectiveGen, SurfaceId};
use crate::tree::WidgetId;

/// Presentation and execution state of a command entry inside a [`MenuModel`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CommandState {
    /// Command dispatched when this entry executes.
    pub id: CommandId,
    /// Human-readable label without hardcoded shortcut text.
    pub label: String,
    /// Whether the command can execute (disabled entries remain visible).
    pub enabled: bool,
    /// Optional toggle state (`Some(true)` checked, `Some(false)` unchecked).
    pub checked: Option<bool>,
    /// Optional shortcut string derived from the active key map.
    pub shortcut: Option<String>,
    /// Why the command cannot execute, as text for the user. It has a meaning
    /// only while the entry is disabled: an enabled entry that still carries a
    /// reason does not show it. The label never contains the reason.
    pub reason: Option<String>,
}

impl CommandState {
    /// Constructs an enabled, unchecked command state without a reason.
    pub fn new(id: CommandId, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            enabled: true,
            checked: None,
            shortcut: None,
            reason: None,
        }
    }

    /// Sets whether this command is enabled.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Disables this command and keeps `reason` as [`CommandState::reason`],
    /// which menus and palettes show with the label.
    ///
    /// A later [`enabled(true)`](CommandState::enabled) enables the command
    /// again, and the reason is then no longer shown.
    pub fn disabled_because(mut self, reason: impl Into<String>) -> Self {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::disabled_because");
        self.enabled = false;
        self.reason = Some(reason.into());
        self
    }

    /// Marks this command checkable with state `checked`.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Sets an explicit shortcut display string.
    pub fn shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Derives [`CommandState::shortcut`] from `profile` and higher-precedence `extra`.
    pub fn with_profile_shortcut(mut self, profile: KeyMapProfile, extra: &[Binding]) -> Self {
        self.shortcut = shortcut_for_profile(self.id, profile, extra);
        self
    }

    /// The reason to show with this entry: the one it carries while it is
    /// disabled, and none while it is enabled.
    pub(crate) fn shown_reason(&self) -> Option<&str> {
        if self.enabled {
            None
        } else {
            self.reason.as_deref()
        }
    }
}

/// One entry in a [`MenuModel`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MenuItem {
    /// Executable command entry with enabled, checked, and shortcut metadata.
    Action(CommandState),
    /// Single-level nested submenu (maximum nesting depth 1).
    Submenu {
        /// Label displayed on the parent menu trigger row.
        label: String,
        /// Whether the submenu can be opened.
        enabled: bool,
        /// Child entries inside the submenu (must not contain another submenu).
        items: Vec<MenuItem>,
    },
    /// Visual and semantic separator dividing menu groups.
    Separator,
}

impl MenuItem {
    /// Convenience constructor for an action entry.
    pub fn action(state: CommandState) -> Self {
        Self::Action(state)
    }

    /// Convenience constructor for a submenu entry.
    pub fn submenu(label: impl Into<String>, enabled: bool, items: Vec<MenuItem>) -> Self {
        Self::Submenu {
            label: label.into(),
            enabled,
            items,
        }
    }

    /// Returns `true` when this entry is [`MenuItem::Separator`].
    pub const fn is_separator(&self) -> bool {
        matches!(self, Self::Separator)
    }
}

/// Reason a [`MenuModel`] failed structural validation.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuModelError {
    /// A submenu contained another submenu (maximum supported depth is 1).
    SubmenuDepthExceeded,
}

impl fmt::Display for MenuModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SubmenuDepthExceeded => f.write_str("submenu-depth-exceeded"),
        }
    }
}

impl std::error::Error for MenuModelError {}

/// Immutable, validated menu model with at most one level of submenus.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MenuModel {
    title: String,
    items: Vec<MenuItem>,
}

impl MenuModel {
    /// Builds an empty [`MenuModel`] titled `title`.
    pub fn empty(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            items: Vec::new(),
        }
    }

    /// Builds and validates a [`MenuModel`], rejecting submenu nesting deeper than 1.
    pub fn new(title: impl Into<String>, items: Vec<MenuItem>) -> Result<Self, MenuModelError> {
        for item in &items {
            if let MenuItem::Submenu { items: sub, .. } = item
                && sub.iter().any(|c| matches!(c, MenuItem::Submenu { .. }))
            {
                return Err(MenuModelError::SubmenuDepthExceeded);
            }
        }
        Ok(Self {
            title: title.into(),
            items,
        })
    }

    /// Menu title used for accessibility naming and snapshots.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Ordered top-level menu items.
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// Renders a deterministic canonical text snapshot for `profile`.
    pub fn snapshot_text(&self, profile: KeyMapProfile) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "menu {:?} profile={}", self.title, profile.name());
        for item in &self.items {
            write_item_snapshot(&mut out, item, 2);
        }
        out
    }
}

fn write_item_snapshot(out: &mut String, item: &MenuItem, indent: usize) {
    let pad = " ".repeat(indent);
    match item {
        MenuItem::Action(st) => {
            let checked = st
                .checked
                .map_or("none", |b| if b { "true" } else { "false" });
            let shortcut = st.shortcut.as_deref().unwrap_or("none");
            let _ = write!(
                out,
                "{pad}action {} {:?} enabled={} checked={} shortcut={}",
                st.id, st.label, st.enabled, checked, shortcut
            );
            if let Some(reason) = st.shown_reason() {
                let _ = write!(out, " reason={reason:?}");
            }
            out.push('\n');
        }
        MenuItem::Submenu {
            label,
            enabled,
            items,
        } => {
            let _ = writeln!(out, "{pad}submenu {label:?} enabled={enabled}");
            for child in items {
                write_item_snapshot(out, child, indent + 2);
            }
        }
        MenuItem::Separator => {
            let _ = writeln!(out, "{pad}separator");
        }
    }
}

/// Captured focus target and effective generation taken when a menu opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MenuTarget {
    /// Surface that owned focus when the menu opened.
    pub surface: SurfaceId,
    /// Focused control (if any) that owned the menu when it opened.
    pub widget: Option<WidgetId>,
    /// Effective focus generation `(Epoch, FocusGen, RegionGen)` at open time.
    pub effective_gen: EffectiveGen,
}

impl MenuTarget {
    /// Creates a captured target for `surface`, optional `widget`, and `effective_gen`.
    pub const fn new(
        surface: SurfaceId,
        widget: Option<WidgetId>,
        effective_gen: EffectiveGen,
    ) -> Self {
        Self {
            surface,
            widget,
            effective_gen,
        }
    }

    /// Returns `true` only when `surface` and every component of `effective_gen` still match.
    pub fn matches(self, surface: SurfaceId, current_gen: EffectiveGen) -> bool {
        self.surface == surface && self.effective_gen == current_gen
    }
}

/// Index path addressing a root menu item or a single-level submenu child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MenuPath {
    /// Index into [`MenuModel::items`].
    pub root_index: usize,
    /// Optional index into the submenu's `items` slice.
    pub submenu_index: Option<usize>,
}

impl MenuPath {
    /// Addresses top-level item `index`.
    pub const fn root(index: usize) -> Self {
        Self {
            root_index: index,
            submenu_index: None,
        }
    }

    /// Addresses `child_index` inside top-level submenu `root_index`.
    pub const fn submenu(root_index: usize, child_index: usize) -> Self {
        Self {
            root_index,
            submenu_index: Some(child_index),
        }
    }
}

/// Reason a menu command execution was refused.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuExecError {
    /// Targeted command is disabled (`enabled == false`); zero commands dispatched.
    Disabled(CommandId),
    /// Current surface or effective generation no longer matches [`MenuTarget`]; menu closed.
    StaleFocusGen {
        /// Surface captured at menu open.
        expected_surface: SurfaceId,
        /// Generation captured at menu open.
        expected_gen: EffectiveGen,
        /// Surface observed at execution time.
        actual_surface: SurfaceId,
        /// Generation observed at execution time.
        actual_gen: EffectiveGen,
    },
    /// Menu is closed or addressed entry is not an executable action.
    NotExecutable,
}

impl fmt::Display for MenuExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled(id) => write!(f, "disabled:{id}"),
            Self::StaleFocusGen { .. } => f.write_str("stale-focus-gen"),
            Self::NotExecutable => f.write_str("not-executable"),
        }
    }
}

impl std::error::Error for MenuExecError {}

/// Outcome of handling one command from [`MENU_NAV_BINDINGS`](crate::MENU_NAV_BINDINGS).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuNavOutcome {
    /// Highlight moved to another item.
    Moved,
    /// Submenu at `root_index` opened and received highlight.
    SubmenuOpened(usize),
    /// Submenu at `root_index` closed and returned highlight to its trigger.
    SubmenuClosed(usize),
    /// Caller should execute the highlighted entry via [`OpenMenu::execute_selected`].
    Activate(MenuPath),
    /// Open menu closed cleanly via Cancel/dismiss.
    Dismissed,
    /// Command had no effect in the current menu state.
    Unchanged,
}

/// Live session for an open menu (and at most one submenu) anchored to a [`MenuTarget`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenMenu {
    model: MenuModel,
    target: MenuTarget,
    selected_root: Option<usize>,
    open_submenu: Option<(usize, Option<usize>)>,
    closed: bool,
}

impl OpenMenu {
    /// Opens `model` bound to `target`, highlighting the first non-separator entry.
    pub fn open(model: MenuModel, target: MenuTarget) -> Self {
        let selected_root = first_navigable(model.items());
        Self {
            model,
            target,
            selected_root,
            open_submenu: None,
            closed: false,
        }
    }

    /// Underlying validated menu model.
    pub fn model(&self) -> &MenuModel {
        &self.model
    }

    /// Captured target and effective focus generation.
    pub const fn target(&self) -> MenuTarget {
        self.target
    }

    /// Whether the menu has been closed.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Highlighted top-level index, if any.
    pub const fn selected_root(&self) -> Option<usize> {
        self.selected_root
    }

    /// Open submenu index and its highlighted child index, if open.
    pub const fn open_submenu(&self) -> Option<(usize, Option<usize>)> {
        self.open_submenu
    }

    /// Currently highlighted [`MenuPath`].
    pub const fn selected_path(&self) -> Option<MenuPath> {
        if self.closed {
            return None;
        }
        if let Some((r, Some(c))) = self.open_submenu {
            return Some(MenuPath::submenu(r, c));
        }
        match self.selected_root {
            Some(r) => Some(MenuPath::root(r)),
            None => None,
        }
    }

    /// Currently highlighted [`CommandState`] when the highlight points to an
    /// action item in the root menu or open submenu.
    pub fn selected_state(&self) -> Option<&CommandState> {
        let path = self.selected_path()?;
        let item = match (self.model.items().get(path.root_index), path.submenu_index) {
            (Some(item), None) => item,
            (Some(MenuItem::Submenu { items, .. }), Some(c)) => items.get(c)?,
            _ => return None,
        };
        match item {
            MenuItem::Action(st) => Some(st),
            _ => None,
        }
    }

    /// Explicitly closes the root menu and any open submenu.
    pub fn close(&mut self) {
        self.closed = true;
        self.open_submenu = None;
    }

    /// Closes the menu if `(current_surface, current_gen)` no longer matches [`OpenMenu::target`].
    pub fn sync_focus(&mut self, current_surface: SurfaceId, current_gen: EffectiveGen) -> bool {
        if !self.closed && !self.target.matches(current_surface, current_gen) {
            self.close();
            return true;
        }
        false
    }

    /// Steps menu highlight or submenu state for a [`MENU_NAV_BINDINGS`](crate::MENU_NAV_BINDINGS) command.
    pub fn handle_nav(&mut self, command: CommandId) -> MenuNavOutcome {
        if self.closed {
            return MenuNavOutcome::Unchanged;
        }
        match command {
            MENU_PREV => self.move_selection(false),
            MENU_NEXT => self.move_selection(true),
            MENU_OPEN_SUBMENU => self.try_open_selected_submenu(),
            MENU_CLOSE_SUBMENU | DISMISS_OVERLAY => {
                if let Some((idx, _)) = self.open_submenu.take() {
                    self.selected_root = Some(idx);
                    MenuNavOutcome::SubmenuClosed(idx)
                } else if command == DISMISS_OVERLAY {
                    self.close();
                    MenuNavOutcome::Dismissed
                } else {
                    MenuNavOutcome::Unchanged
                }
            }
            MENU_ACTIVATE => {
                if let Some((r, Some(c))) = self.open_submenu {
                    return MenuNavOutcome::Activate(MenuPath::submenu(r, c));
                }
                let Some(idx) = self.selected_root else {
                    return MenuNavOutcome::Unchanged;
                };
                match self.model.items().get(idx) {
                    Some(MenuItem::Submenu { enabled: true, .. }) => {
                        self.try_open_selected_submenu()
                    }
                    Some(_) => MenuNavOutcome::Activate(MenuPath::root(idx)),
                    None => MenuNavOutcome::Unchanged,
                }
            }
            _ => MenuNavOutcome::Unchanged,
        }
    }

    /// Executes the highlighted item after validating `(current_surface, current_gen)`,
    /// returning both the [`CommandId`] and the captured [`MenuTarget`] (including
    /// its `surface` and optional `widget`) so the caller dispatches to the exact
    /// original target.
    pub fn execute_selected(
        &mut self,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<(CommandId, MenuTarget), MenuExecError> {
        self.check_fresh(current_surface, current_gen)?;
        let path = self.selected_path().ok_or(MenuExecError::NotExecutable)?;
        self.execute_at(path, current_surface, current_gen)
    }

    /// Executes the item at `path` after validating `(current_surface, current_gen)`,
    /// returning both the [`CommandId`] and the captured [`MenuTarget`].
    pub fn execute_at(
        &mut self,
        path: MenuPath,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<(CommandId, MenuTarget), MenuExecError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::menu_execute");
        self.check_fresh(current_surface, current_gen)?;
        let item = match (self.model.items().get(path.root_index), path.submenu_index) {
            (Some(item), None) => item,
            (
                Some(MenuItem::Submenu {
                    enabled: true,
                    items,
                    ..
                }),
                Some(c),
            ) => items.get(c).ok_or(MenuExecError::NotExecutable)?,
            _ => return Err(MenuExecError::NotExecutable),
        };
        match item {
            MenuItem::Action(st) if st.enabled => {
                let id = st.id;
                let target = self.target;
                self.close();
                Ok((id, target))
            }
            MenuItem::Action(st) => Err(MenuExecError::Disabled(st.id)),
            MenuItem::Submenu { .. } | MenuItem::Separator => Err(MenuExecError::NotExecutable),
        }
    }

    fn check_fresh(
        &mut self,
        actual_surface: SurfaceId,
        actual_gen: EffectiveGen,
    ) -> Result<(), MenuExecError> {
        if self.closed {
            return Err(MenuExecError::NotExecutable);
        }
        if !self.target.matches(actual_surface, actual_gen) {
            self.close();
            return Err(MenuExecError::StaleFocusGen {
                expected_surface: self.target.surface,
                expected_gen: self.target.effective_gen,
                actual_surface,
                actual_gen,
            });
        }
        Ok(())
    }

    fn move_selection(&mut self, forward: bool) -> MenuNavOutcome {
        if let Some((r, child_sel)) = self.open_submenu {
            let Some(MenuItem::Submenu { items, .. }) = self.model.items().get(r) else {
                return MenuNavOutcome::Unchanged;
            };
            let next = step_navigable(items, child_sel, forward);
            if next != child_sel {
                self.open_submenu = Some((r, next));
                return MenuNavOutcome::Moved;
            }
        } else {
            let next = step_navigable(self.model.items(), self.selected_root, forward);
            if next != self.selected_root {
                self.selected_root = next;
                return MenuNavOutcome::Moved;
            }
        }
        MenuNavOutcome::Unchanged
    }

    fn try_open_selected_submenu(&mut self) -> MenuNavOutcome {
        if self.open_submenu.is_some() {
            return MenuNavOutcome::Unchanged;
        }
        let Some(idx) = self.selected_root else {
            return MenuNavOutcome::Unchanged;
        };
        let Some(MenuItem::Submenu {
            enabled: true,
            items,
            ..
        }) = self.model.items().get(idx)
        else {
            return MenuNavOutcome::Unchanged;
        };
        self.open_submenu = Some((idx, first_navigable(items)));
        MenuNavOutcome::SubmenuOpened(idx)
    }
}

fn first_navigable(items: &[MenuItem]) -> Option<usize> {
    items.iter().position(|item| !item.is_separator())
}

fn step_navigable(items: &[MenuItem], current: Option<usize>, forward: bool) -> Option<usize> {
    let valid: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| (!item.is_separator()).then_some(i))
        .collect();
    let Some(pos) = current.and_then(|c| valid.iter().position(|&i| i == c)) else {
        return if forward {
            valid.first().copied()
        } else {
            valid.last().copied()
        };
    };
    if forward {
        valid.get((pos + 1) % valid.len()).copied()
    } else {
        valid
            .get(if pos == 0 { valid.len() - 1 } else { pos - 1 })
            .copied()
    }
}
