//! Token-driven menu, single-level submenu, and menu-row controls.

use kosmo_platform::accesskit::{self, HasPopup, Role, Toggled};
use kosmo_types::{Point, Rect};
use kosmo_ui::{
    App, Binding, ColorToken, CommandState, Control, DrawContext, Font, FontSize, Frame, Kind,
    MENU_NAV_BINDINGS, Node, SizeToken, Space, Text,
};

use crate::{Label, State, reason_label, shown_reason};

fn menu_frame_layout(title: &str, padding: Space, spacing: Space) -> Node<'_> {
    let title = Text::new(title, Font::Sans, FontSize::Small).color(ColorToken::TextSecondary);
    Node::Frame(Frame::new().title(title).padding(padding).spacing(spacing))
}

fn draw_menu_panel(
    cx: &mut DrawContext<'_, State>,
    padding: Space,
    bg: ColorToken,
    border: ColorToken,
) {
    let rect = Rect::new(Point::default(), cx.size());
    cx.fill_rounded_rect(rect, SizeToken::CornerRadius, bg);
    cx.stroke_rounded_rect(
        rect,
        SizeToken::CornerRadius,
        SizeToken::BorderWidth,
        border,
    );
    let pad = cx.space(padding);
    if let Some(text) = cx.text() {
        let color = cx.color(text.color);
        if let Ok(run) = text.paragraph.run(Point::new(pad, pad), color) {
            cx.draw(run);
        }
    }
}

/// A token-driven context or application menu container rendering a vertical
/// list of [`MenuRow`] and [`Separator`](crate::Separator) children.
///
/// Binds [`MENU_NAV_BINDINGS`] and exposes `Role::Menu` named by its title.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Menu {
    title: String,
    padding: Space,
    spacing: Space,
}

impl Menu {
    /// A menu titled `title` with default padding (`Space::S`) and spacing (`Space::Xs`).
    pub fn new(title: impl Into<String>) -> Menu {
        Menu {
            title: title.into(),
            padding: Space::S,
            spacing: Space::Xs,
        }
    }

    /// Sets the padding token around menu rows.
    pub fn padding(self, padding: Space) -> Menu {
        Menu { padding, ..self }
    }

    /// Sets the vertical spacing token between menu rows.
    pub fn spacing(self, spacing: Space) -> Menu {
        Menu { spacing, ..self }
    }

    /// The menu's accessible title.
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl<A: App> Control<A> for Menu {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("menu")
    }

    fn bindings(&self) -> &'static [Binding] {
        MENU_NAV_BINDINGS
    }

    fn isolates_background_commands(&self) -> bool {
        true
    }

    fn layout(&self, _: &State) -> Node<'_> {
        menu_frame_layout(&self.title, self.padding, self.spacing)
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Menu);
        node.set_label(self.title.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::menu");
        draw_menu_panel(cx, self.padding, ColorToken::Surface, ColorToken::Border);
    }
}

/// A single-level cascading submenu panel anchored to a parent [`Menu`]
/// trigger item. Binds [`MENU_NAV_BINDINGS`] and exposes `Role::Menu`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Submenu {
    title: String,
    padding: Space,
    spacing: Space,
}

impl Submenu {
    /// A cascading submenu titled `title` with default padding (`Space::S`)
    /// and spacing (`Space::Xs`).
    pub fn new(title: impl Into<String>) -> Submenu {
        Submenu {
            title: title.into(),
            padding: Space::S,
            spacing: Space::Xs,
        }
    }

    /// Sets the padding token around submenu rows.
    pub fn padding(self, padding: Space) -> Submenu {
        Submenu { padding, ..self }
    }

    /// Sets the vertical spacing token between submenu rows.
    pub fn spacing(self, spacing: Space) -> Submenu {
        Submenu { spacing, ..self }
    }

    /// The submenu's accessible title.
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl<A: App> Control<A> for Submenu {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("submenu")
    }

    fn bindings(&self) -> &'static [Binding] {
        MENU_NAV_BINDINGS
    }

    fn isolates_background_commands(&self) -> bool {
        true
    }

    fn layout(&self, _: &State) -> Node<'_> {
        menu_frame_layout(&self.title, self.padding, self.spacing)
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Menu);
        node.set_label(self.title.as_str());
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::submenu");
        draw_menu_panel(
            cx,
            self.padding,
            ColorToken::Background,
            ColorToken::FocusRing,
        );
    }
}

/// One interactive row inside a [`Menu`] or [`Submenu`] rendering enabled,
/// disabled, checked/unchecked, shortcut, and submenu-trigger states with
/// AccessKit `Role::MenuItem` / `Role::MenuItemCheckBox`.
///
/// A disabled row with a [reason](MenuRow::reason) says why its command cannot
/// execute: its view puts [`MenuRow::reason_label`] on a line under the title
/// and the shortcut, and its accessibility node, still named by the label
/// alone, has the reason as its description.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MenuRow {
    label: String,
    disabled: bool,
    checked: Option<bool>,
    shortcut: Option<String>,
    reason: Option<String>,
    submenu_trigger: bool,
    highlighted: bool,
}

impl MenuRow {
    /// An enabled, unhighlighted menu row labelled `label`.
    pub fn new(label: impl Into<String>) -> MenuRow {
        MenuRow {
            label: label.into(),
            disabled: false,
            checked: None,
            shortcut: None,
            reason: None,
            submenu_trigger: false,
            highlighted: false,
        }
    }

    /// Constructs a [`MenuRow`] directly from a [`CommandState`].
    pub fn from_command_state(state: &CommandState) -> MenuRow {
        MenuRow {
            label: state.label.clone(),
            disabled: !state.enabled,
            checked: state.checked,
            shortcut: state.shortcut.clone(),
            reason: state.reason.clone(),
            submenu_trigger: false,
            highlighted: false,
        }
    }

    /// Constructs a submenu trigger row labelled `label`.
    pub fn submenu_trigger(label: impl Into<String>, enabled: bool) -> MenuRow {
        MenuRow {
            label: label.into(),
            disabled: !enabled,
            checked: None,
            shortcut: None,
            reason: None,
            submenu_trigger: true,
            highlighted: false,
        }
    }

    /// Sets whether this row is disabled.
    pub fn disabled(self, disabled: bool) -> MenuRow {
        MenuRow { disabled, ..self }
    }

    /// Sets the check state (`Some(true)` checked, `Some(false)` unchecked).
    pub fn checked(self, checked: Option<bool>) -> MenuRow {
        MenuRow { checked, ..self }
    }

    /// Sets the formatted shortcut display string derived from the key map.
    pub fn shortcut(self, shortcut: Option<String>) -> MenuRow {
        MenuRow { shortcut, ..self }
    }

    /// Sets why the command cannot execute, as text for the user. A row that is
    /// not disabled keeps the reason and does not show it.
    pub fn reason(self, reason: Option<String>) -> MenuRow {
        MenuRow { reason, ..self }
    }

    /// Sets whether this row currently holds keyboard menu highlight.
    pub fn highlighted(self, highlighted: bool) -> MenuRow {
        MenuRow {
            highlighted,
            ..self
        }
    }

    /// The row's accessible label (without shortcut suffix).
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether this row is disabled.
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Primary label child styled with tokens, prefixing `[x] ` / `[ ] ` for
    /// checkable entries.
    pub fn title_label(&self) -> Label {
        let text = match self.checked {
            Some(true) => format!("[x] {}", self.label),
            Some(false) => format!("[ ] {}", self.label),
            None => self.label.clone(),
        };
        let color = if self.disabled {
            ColorToken::TextDisabled
        } else if self.highlighted {
            ColorToken::AccentText
        } else {
            ColorToken::Text
        };
        Label::new(text).color(color)
    }

    /// Secondary child label for the shortcut (`ColorToken::TextSecondary`
    /// when unhighlighted) or submenu arrow (`">"`), if any.
    pub fn shortcut_label(&self) -> Option<Label> {
        let text = if self.submenu_trigger {
            ">"
        } else {
            self.shortcut.as_deref()?
        };
        let color = if self.disabled {
            ColorToken::TextDisabled
        } else if self.highlighted {
            ColorToken::AccentText
        } else {
            ColorToken::TextSecondary
        };
        Some(Label::new(text).size(FontSize::Small).color(color))
    }

    /// Child label for the reason, at `FontSize::Small` in
    /// `ColorToken::TextSecondary`, for a line of its own under the title and
    /// the shortcut. It is `None` for a row without a reason and for one that
    /// is not disabled.
    pub fn reason_label(&self) -> Option<Label> {
        reason_label(self.disabled, self.reason.as_deref())
    }
}

impl<A: App> Control<A> for MenuRow {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("menu-row")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Frame(Frame::new().padding(Space::S))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        if let Some(checked) = self.checked {
            node.set_role(Role::MenuItemCheckBox);
            node.set_toggled(Toggled::from(checked));
        } else {
            node.set_role(Role::MenuItem);
        }
        node.set_label(self.label.as_str());
        if self.disabled {
            node.set_disabled();
        }
        if let Some(reason) = shown_reason(self.disabled, self.reason.as_deref()) {
            node.set_description(reason);
        }
        if self.submenu_trigger {
            node.set_has_popup(HasPopup::Menu);
        }
        if let Some(ref shortcut) = self.shortcut {
            node.set_keyboard_shortcut(shortcut.as_str());
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        let rect = Rect::new(Point::default(), cx.size());
        if self.highlighted && !self.disabled {
            cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Accent);
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::FocusRingWidth,
                ColorToken::FocusRing,
            );
            if let Some(inner) = cx.inset_rect(rect, SizeToken::FocusRingWidth) {
                cx.stroke_rounded_rect(
                    inner,
                    SizeToken::CornerRadius,
                    SizeToken::BorderWidth,
                    ColorToken::AccentText,
                );
            }
        } else if self.highlighted {
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::BorderWidth,
                ColorToken::Border,
            );
        }
    }
}
