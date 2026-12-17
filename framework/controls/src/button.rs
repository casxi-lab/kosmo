//! The button: a labelled action control with standard, default, cancel,
//! disabled and focused visual states.

use kosmo_platform::accesskit::{self, Role};
use kosmo_types::{Point, Rect};
use kosmo_ui::{
    App, ColorToken, Command, Context, Control, DIALOG_ACTIVATE, DrawContext, Font, FontSize,
    Frame, Handling, Kind, Node, Phase, SizeToken, Space, Text,
};

use crate::State;

/// The visual emphasis of a [`Button`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonKind {
    /// Standard action button on a surface fill.
    #[default]
    Standard,
    /// Primary default action button on an accent fill.
    Default,
    /// Secondary cancel action button on a background fill with secondary text.
    Cancel,
}

/// A button control with standard, default, cancel, disabled and focused
/// states.
///
/// All colours, corner radii, stroke widths and paddings are resolved from
/// design tokens. Its accessibility node has `Role::Button`, named by its
/// label, and sets the disabled flag when disabled.
///
/// Inside a modal [`Dialog`](crate::Dialog), activating an enabled
/// [`ButtonKind::Standard`] or [`ButtonKind::Default`] button dispatches
/// `DIALOG_ACTIVATE` to `App::command` (leaving confirmation and dismissal to
/// the application), whereas activating an enabled [`ButtonKind::Cancel`]
/// button exits the modal focus trap and delivers `DISMISS_OVERLAY`.
///
/// ```
/// use kosmo_controls::{Button, ButtonKind};
///
/// let ok = Button::new("OK").default_action().focused(true);
/// assert_eq!(ok.label(), "OK");
/// assert_eq!(ok.button_kind(), ButtonKind::Default);
/// assert!(ok.is_focused());
/// assert!(!ok.is_disabled());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Button {
    label: String,
    kind: ButtonKind,
    disabled: bool,
    focused: bool,
}

impl Button {
    /// A standard, enabled, unfocused button with `label`.
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            kind: ButtonKind::Standard,
            disabled: false,
            focused: false,
        }
    }

    /// Sets the button emphasis kind.
    pub fn button_kind_of(self, kind: ButtonKind) -> Button {
        Button { kind, ..self }
    }

    /// Marks the button as a primary default action button.
    pub fn default_action(self) -> Button {
        Button {
            kind: ButtonKind::Default,
            ..self
        }
    }

    /// Marks the button as a cancel action button.
    pub fn cancel(self) -> Button {
        Button {
            kind: ButtonKind::Cancel,
            ..self
        }
    }

    /// Sets whether the button is disabled.
    pub fn disabled(self, disabled: bool) -> Button {
        Button { disabled, ..self }
    }

    /// Sets whether the button displays the keyboard focus indicator.
    pub fn focused(self, focused: bool) -> Button {
        Button { focused, ..self }
    }

    /// The button's label.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The button's emphasis kind.
    pub const fn button_kind(&self) -> ButtonKind {
        self.kind
    }

    /// Whether the button is disabled.
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Whether the button displays the keyboard focus indicator.
    pub const fn is_focused(&self) -> bool {
        self.focused
    }

    const fn text_color(&self) -> ColorToken {
        if self.disabled {
            ColorToken::TextDisabled
        } else {
            match self.kind {
                ButtonKind::Default => ColorToken::AccentText,
                ButtonKind::Cancel => ColorToken::TextSecondary,
                ButtonKind::Standard => ColorToken::Text,
            }
        }
    }

    const fn background_color(&self) -> ColorToken {
        if self.disabled {
            ColorToken::Surface
        } else {
            match self.kind {
                ButtonKind::Default => ColorToken::Accent,
                ButtonKind::Cancel => ColorToken::Background,
                ButtonKind::Standard => ColorToken::Surface,
            }
        }
    }

    const fn border_color(&self) -> ColorToken {
        if !self.disabled && matches!(self.kind, ButtonKind::Default) {
            ColorToken::Accent
        } else {
            ColorToken::Border
        }
    }
}

impl<A: App> Control<A> for Button {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("button")
    }

    fn handle(&self, phase: Phase, command: &Command, cx: &mut Context<'_, A, State>) -> Handling {
        if phase == Phase::Target && command.id == DIALOG_ACTIVATE {
            if self.disabled {
                return Handling::Handled;
            }
            cx.state_mut().record_activation();
            if matches!(self.kind, ButtonKind::Cancel) {
                let _ = cx.dismiss_modal_dialog();
            }
        }
        Handling::Unhandled
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let label = Text::new(&self.label, Font::Sans, FontSize::Body).color(self.text_color());
        Node::Frame(Frame::new().title(label).padding(Space::S))
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        node.set_role(Role::Button);
        node.set_label(self.label.as_str());
        if self.disabled {
            node.set_disabled();
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::button");
        let rect = Rect::new(Point::default(), cx.size());
        cx.fill_rounded_rect(rect, SizeToken::CornerRadius, self.background_color());
        if self.focused && !self.disabled {
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::FocusRingWidth,
                ColorToken::FocusRing,
            );
            if matches!(self.kind, ButtonKind::Default)
                && let Some(inner) = cx.inset_rect(rect, SizeToken::FocusRingWidth)
            {
                cx.stroke_rounded_rect(
                    inner,
                    SizeToken::CornerRadius,
                    SizeToken::BorderWidth,
                    ColorToken::AccentText,
                );
            }
        } else {
            cx.stroke_rounded_rect(
                rect,
                SizeToken::CornerRadius,
                SizeToken::BorderWidth,
                self.border_color(),
            );
        }
        let pad = cx.space(Space::S);
        if let Some(text) = cx.text() {
            let color = cx.color(text.color);
            if let Ok(run) = text.paragraph.run(Point::new(pad, pad), color) {
                cx.draw(run);
            }
        }
    }
}
