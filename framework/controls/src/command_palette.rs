//! Token-driven command palette container, result list, and option row
//! controls.

use kosmo_platform::accesskit::{self, Role, Toggled};
use kosmo_types::{Fx, Point, Rect};
use kosmo_ui::{
    App, Binding, ColorToken, Column, CommandState, Control, DrawContext, Flex, Font, FontSize,
    Frame, Key, Kind, ListAnchor, ListPlace, Node, PALETTE_NAV_BINDINGS, PALETTE_PAGE_BINDINGS,
    ScrollList, SizeToken, Space, Text,
};

use crate::{Label, ListState, State, reason_label, shown_reason};

/// A token-driven command palette dialog container hosting a query
/// [`TextInput`](crate::TextInput) and a [`PaletteList`] of [`PaletteOption`]
/// rows.
///
/// Mounts [`PALETTE_NAV_BINDINGS`] (`Up`/`Down`/`Enter`/`Esc` only, leaving
/// horizontal caret motion and editing keys to the query input), isolates
/// background commands while open, and exposes AccessKit `Role::Dialog` with
/// `set_modal()`.
///
/// It is as high as its children. With a [scrolling](CommandPalette::scrolling)
/// list it keeps to the height that it gets, and only the list moves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CommandPalette {
    title: String,
    padding: Space,
    spacing: Space,
    scrolling: bool,
}

impl CommandPalette {
    /// Creates a command palette dialog titled `title` with default padding
    /// (`Space::S`) and vertical spacing (`Space::Xs`).
    pub fn new(title: impl Into<String>) -> CommandPalette {
        CommandPalette {
            title: title.into(),
            padding: Space::S,
            spacing: Space::Xs,
            scrolling: false,
        }
    }

    /// The palette whose list scrolls below the query. Its children are the
    /// [label of its title](CommandPalette::title_label), the query and a
    /// [scrolling](PaletteList::scrolling) list, which takes the height that the
    /// others leave. It mounts [`PALETTE_PAGE_BINDINGS`].
    pub fn scrolling(self) -> CommandPalette {
        CommandPalette {
            scrolling: true,
            ..self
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

    /// The title as the first child of a palette whose list scrolls, which does
    /// not draw it itself.
    pub fn title_label(&self) -> Label {
        Label::new(self.title.as_str())
            .size(FontSize::Small)
            .color(ColorToken::TextSecondary)
    }
}

impl<A: App> Control<A> for CommandPalette {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("command-palette")
    }

    fn bindings(&self) -> &'static [Binding] {
        if self.scrolling {
            PALETTE_PAGE_BINDINGS
        } else {
            PALETTE_NAV_BINDINGS
        }
    }

    fn isolates_background_commands(&self) -> bool {
        true
    }

    fn layout(&self, _: &State) -> Node<'_> {
        if self.scrolling {
            let flex = Flex::column().weights(&[0, 0, 1]).painted();
            return Node::Flex(flex.padding(self.padding).spacing(self.spacing));
        }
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
    count: Option<usize>,
    scrolling: Option<Scrolling>,
}

/// What a scrolling list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Scrolling {
    /// The key of the option that is in view.
    shown: Option<Key>,
    /// How far the top of this option is below that of the list, or `None` for
    /// where the list is.
    top: Option<Fx>,
}

impl PaletteList {
    /// Creates a result list named `name` with default spacing (`Space::Xs`).
    pub fn new(name: impl Into<String>) -> PaletteList {
        PaletteList {
            name: name.into(),
            spacing: Space::Xs,
            count: None,
            scrolling: None,
        }
    }

    /// The list as a [scroll list](kosmo_ui::ScrollList), which lays out only
    /// the options in view and brings the one with the key `shown` into view.
    /// That option starts `top` below the top of the list, or above it, as far as
    /// the list keeps to its options. A view gives it to show the start or the end
    /// of an option, or to scroll through one that is higher than the list;
    /// without `top` the list moves no further than it has to.
    ///
    /// The place of the list is in its presentation state, `State::list`.
    pub fn scrolling(self, shown: Option<Key>, top: Option<Fx>) -> PaletteList {
        PaletteList {
            scrolling: Some(Scrolling { shown, top }),
            ..self
        }
    }

    /// Sets vertical spacing between result rows.
    pub fn spacing(self, spacing: Space) -> PaletteList {
        PaletteList { spacing, ..self }
    }

    /// The key of the option that a scrolling list keeps in view.
    pub fn shown(&self) -> Option<Key> {
        self.scrolling?.shown
    }

    /// Sets how many options the list has, for a reader that says which one of
    /// how many an option is.
    pub fn count(self, count: usize) -> PaletteList {
        PaletteList {
            count: Some(count),
            ..self
        }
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

    fn layout(&self, state: &State) -> Node<'_> {
        let Some(Scrolling { shown, top }) = self.scrolling else {
            return Node::Column(Column::new().spacing(self.spacing));
        };
        let mut anchor = state.list().place.anchor;
        if let (Some(_), Some(offset)) = (shown, top) {
            anchor = ListAnchor {
                key: shown,
                offset,
                ..anchor
            };
        }
        Node::ScrollList(ScrollList::new(anchor).spacing(self.spacing).reveal(shown))
    }

    fn listed(&self, place: ListPlace, state: &mut State) {
        state.set_list(ListState {
            place,
            ..state.list()
        });
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListBox);
        node.set_label(self.name.as_str());
        if let Some(count) = self.count {
            node.set_size_of_set(count);
        }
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
///
/// An option can have [details](PaletteOption::details), such as an explanation,
/// whether it is disabled or not. Its view puts
/// [`PaletteOption::detail_labels`] between the title and the reason, and they
/// come before the reason in the description.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaletteOption {
    label: String,
    font: Font,
    details: Vec<String>,
    place: Option<usize>,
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
            font: Font::Sans,
            details: Vec::new(),
            place: None,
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
            disabled: !state.enabled,
            checked: state.checked,
            shortcut: state.shortcut.clone(),
            reason: state.reason.clone(),
            ..PaletteOption::new(state.label.as_str())
        }
    }

    /// Sets the font of the title.
    pub fn font(self, font: Font) -> PaletteOption {
        PaletteOption { font, ..self }
    }

    /// Sets the texts below the title, each on lines of its own. An option with
    /// details is as wide as its list.
    pub fn details(self, details: Vec<String>) -> PaletteOption {
        PaletteOption { details, ..self }
    }

    /// Sets which option of its list it is, from 0. The list has their
    /// [count](PaletteList::count).
    pub fn place(self, place: usize) -> PaletteOption {
        PaletteOption {
            place: Some(place),
            ..self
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
        Label::new(text).font(self.font).color(color)
    }

    /// The labels of the details, at `FontSize::Small`.
    pub fn detail_labels(&self) -> impl Iterator<Item = Label> {
        let color = if self.highlighted && !self.disabled {
            ColorToken::AccentText
        } else {
            ColorToken::TextSecondary
        };
        let label = move |text: &String| Label::new(text).size(FontSize::Small).color(color);
        self.details.iter().map(label)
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
        Node::Frame(if self.details.is_empty() {
            Frame::new().padding(Space::Xs)
        } else {
            // The lines of details are small, so the two borders of the
            // highlight stay clear of them.
            Frame::new().padding(Space::S).fill_width()
        })
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::ListBoxOption);
        node.set_label(self.label.as_str());
        node.set_selected(self.highlighted);
        if self.disabled {
            node.set_disabled();
        }
        let reason = shown_reason(self.disabled, self.reason.as_deref());
        let description: Vec<&str> = self
            .details
            .iter()
            .map(String::as_str)
            .chain(reason)
            .collect();
        if !description.is_empty() {
            node.set_description(description.join(". "));
        }
        if let Some(place) = self.place {
            node.set_position_in_set(place);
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
