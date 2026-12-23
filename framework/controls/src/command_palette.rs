//! Token-driven command palette container, result list, and option row
//! controls.

use kosmo_platform::accesskit::{self, Role, Toggled};
use kosmo_types::{Point, Rect};
use kosmo_ui::{
    App, Binding, ColorToken, Column, CommandState, Control, DrawContext, Font, FontSize, Frame,
    Kind, Node, PALETTE_NAV_BINDINGS, SizeToken, Space, Text,
};

use crate::{Label, State, reason_label, shown_reason};

/// A token-driven command palette dialog container hosting a query
/// [`TextInput`](crate::TextInput) and a [`PaletteList`] of [`PaletteOption`]
/// rows.
///
/// Mounts [`PALETTE_NAV_BINDINGS`] (`Up`/`Down`/`Enter`/`Esc` only, leaving
/// horizontal caret motion and editing keys to the query input), isolates
/// background commands while open, and exposes AccessKit `Role::Dialog` with
/// `set_modal()`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CommandPalette {
    title: String,
    padding: Space,
    spacing: Space,
}

impl CommandPalette {
    /// Creates a command palette dialog titled `title` with default padding
    /// (`Space::S`) and vertical spacing (`Space::Xs`).
    pub fn new(title: impl Into<String>) -> CommandPalette {
        CommandPalette {
            title: title.into(),
            padding: Space::S,
            spacing: Space::Xs,
        }
    }

    /// Sets the padding token around palette children.
    pub fn padding(self, padding: Space) -> CommandPalette {
        CommandPalette { padding, ..self }
    }

    /// Sets the vertical spacing token between palette sections.
    pub fn spacing(self, spacing: Space) -> CommandPalette {
        CommandPalette { spacing, ..self }
    }

    /// The palette's accessible title.
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl<A: App> Control<A> for CommandPalette {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("command-palette")
    }

    fn bindings(&self) -> &'static [Binding] {
        PALETTE_NAV_BINDINGS
    }

    fn isolates_background_commands(&self) -> bool {
        true
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let title =
            Text::new(&self.title, Font::Sans, FontSize::Small).color(ColorToken::TextSecondary);
        Node::Frame(
            Frame::new()
                .title(title)
                .padding(self.padding)
                .spacing(self.spacing),
        )
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Dialog);
        node.set_label(self.title.as_str());
        node.set_modal();
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::command_palette");
        let rect = Rect::new(Point::default(), cx.size());
        cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Surface);
        cx.stroke_rounded_rect(
            rect,
            SizeToken::CornerRadius,
            SizeToken::FocusRingWidth,
            ColorToken::FocusRing,
        );
        let pad = cx.space(self.padding);
        if let Some(text) = cx.text() {
            let color = cx.color(text.color);
            if let Ok(run) = text.paragraph.run(Point::new(pad, pad), color) {
                cx.draw(run);
            }
        }
    }
}

/// The command-results list container inside a [`CommandPalette`], exposing
/// AccessKit `Role::ListBox` over its [`PaletteOption`] children.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaletteList {
    name: String,
    spacing: Space,
}

impl PaletteList {
    /// Creates a result list named `name` with default spacing (`Space::Xs`).
    pub fn new(name: impl Into<String>) -> PaletteList {
        PaletteList {
            name: name.into(),
            spacing: Space::Xs,
        }
    }

    /// Sets vertical spacing between result rows.
    pub fn spacing(self, spacing: Space) -> PaletteList {
        PaletteList { spacing, ..self }
    }

    /// Accessible name of the list box.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<A: App> Control<A> for PaletteList {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("palette-list")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Column(Column::new().spacing(self.spacing))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListBox);
        node.set_label(self.name.as_str());
    }

    fn draw(&self, _: &mut DrawContext<'_, State>) {}
}

/// One matched command row inside a [`PaletteList`], exposing AccessKit
/// `Role::ListBoxOption` with `selected`, `disabled`, `toggled`, and
/// `keyboard_shortcut` attributes derived from [`CommandState`].
///
/// A disabled option with a [reason](PaletteOption::reason) says why its
/// command cannot execute: its view puts [`PaletteOption::reason_label`] on a
/// line under the title and the shortcut, and its accessibility node, still
/// named by the label alone, has the reason as its description.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaletteOption {
    label: String,
    disabled: bool,
    checked: Option<bool>,
    shortcut: Option<String>,
    reason: Option<String>,
    highlighted: bool,
}

impl PaletteOption {
    /// Creates an enabled, unselected option labelled `label`.
    pub fn new(label: impl Into<String>) -> PaletteOption {
        PaletteOption {
            label: label.into(),
            disabled: false,
            checked: None,
            shortcut: None,
            reason: None,
            highlighted: false,
        }
    }

    /// Builds a [`PaletteOption`] directly from a [`CommandState`].
    pub fn from_command_state(state: &CommandState) -> PaletteOption {
        PaletteOption {
            label: state.label.clone(),
            disabled: !state.enabled,
            checked: state.checked,
            shortcut: state.shortcut.clone(),
            reason: state.reason.clone(),
            highlighted: false,
        }
    }

    /// Sets whether this option is disabled.
    pub fn disabled(self, disabled: bool) -> PaletteOption {
        PaletteOption { disabled, ..self }
    }

    /// Sets the check state (`Some(true)` checked, `Some(false)` unchecked).
    pub fn checked(self, checked: Option<bool>) -> PaletteOption {
        PaletteOption { checked, ..self }
    }

    /// Sets the formatted shortcut hint string.
    pub fn shortcut(self, shortcut: Option<String>) -> PaletteOption {
        PaletteOption { shortcut, ..self }
    }

    /// Sets why the command cannot execute, as text for the user. An option
    /// that is not disabled keeps the reason and does not show it.
    pub fn reason(self, reason: Option<String>) -> PaletteOption {
        PaletteOption { reason, ..self }
    }

    /// Sets whether this option is the currently highlighted palette selection.
    pub fn highlighted(self, highlighted: bool) -> PaletteOption {
        PaletteOption {
            highlighted,
            ..self
        }
    }

    /// Accessible label of the option.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether this option is disabled.
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Whether this option is highlighted/selected.
    pub const fn is_highlighted(&self) -> bool {
        self.highlighted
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

    /// Secondary child label for the shortcut hint (`ColorToken::TextSecondary`
    /// when unhighlighted), if present.
    pub fn shortcut_label(&self) -> Option<Label> {
        let text = self.shortcut.as_deref()?;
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
    /// the shortcut. It is `None` for an option without a reason and for one
    /// that is not disabled.
    pub fn reason_label(&self) -> Option<Label> {
        reason_label(self.disabled, self.reason.as_deref())
    }
}

impl<A: App> Control<A> for PaletteOption {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("palette-option")
    }

    fn layout(&self, _: &State) -> Node<'_> {
        Node::Frame(Frame::new().padding(Space::Xs))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListBoxOption);
        node.set_label(self.label.as_str());
        node.set_selected(self.highlighted);
        if self.disabled {
            node.set_disabled();
        }
        if let Some(reason) = shown_reason(self.disabled, self.reason.as_deref()) {
            node.set_description(reason);
        }
        if let Some(checked) = self.checked {
            node.set_toggled(Toggled::from(checked));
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
