//! Modal dialog control with enforced application vs system visual and
//! accessibility separation.

use kosmo_platform::SurfaceId;
use kosmo_platform::accesskit::{self, Role};
use kosmo_types::{Point, Rect, Size};
use kosmo_ui::{
    App, Binding, ColorToken, Command, Context, Control, DIALOG_BINDINGS, DISMISS_OVERLAY,
    DrawContext, Font, FontSize, Frame, Handling, Kind, Node, Phase, SizeToken, Space,
    SurfaceError, SurfaceManager, SystemDialogCap, Text,
};

use crate::State;

/// Visual and semantic authority level of a modal [`Dialog`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogKind {
    /// Application-owned modal dialog (`Role::Dialog`, `"application dialog"`).
    Application,
    /// Shell-owned system modal dialog (`Role::AlertDialog`, `"system dialog"`),
    /// constructible only with a sealed [`SystemDialogCap`].
    System,
}

/// A token-driven modal dialog container composing child controls such as
/// [`GroupBox`](crate::GroupBox), [`Separator`](crate::Separator), and
/// [`Button`](crate::Button).
///
/// [`Dialog::application`] constructs an application-styled dialog.
/// [`Dialog::system`] requires a non-`Copy` [`SystemDialogCap`] minted by
/// [`SurfaceManager::request_system_dialog_cap`](kosmo_ui::SurfaceManager::request_system_dialog_cap)
/// for an overlay surface tracked by that manager and records that surface in
/// [`Dialog::authorized_surface`], which `Runtime` checks during both drawing
/// and accessibility emission.
///
/// Trust boundary note: the real OS/IPC privilege boundary is the display
/// server returning `PermissionDenied` on unprivileged `Overlay` surface
/// creation (and shell-manager binding). Because `SurfacePort` is a public
/// trait and capability revocation is checked via [`Dialog::validate_mount`]
/// and `SurfaceManager::validate_system_dialog_cap` rather than during paint,
/// the in-process `SystemDialogCap` / `authorized_surface` checks are advisory
/// API-level safety guards against accidental wrong-surface or non-overlay
/// misuse.
///
/// Keyboard behavior: `Dialog` mounts [`DIALOG_BINDINGS`] (`Enter` ->
/// `DIALOG_ACTIVATE`, `Esc` -> `DISMISS_OVERLAY`). `Esc` dismisses the modal
/// focus trap and dispatches `DISMISS_OVERLAY` to `App::command`. Pressing
/// `Enter` on a focused [`ButtonKind::Cancel`](crate::ButtonKind::Cancel)
/// button also exits the modal focus trap and translates the application
/// command to `DISMISS_OVERLAY`; pressing `Enter` on a `Standard` or `Default`
/// button dispatches `DIALOG_ACTIVATE` so the host application decides whether
/// to confirm and dismiss.
///
/// Application dialogs paint with [`ColorToken::Surface`] and
/// [`ColorToken::Border`] (`SizeToken::BorderWidth`), and expose AccessKit
/// `Role::Dialog` with `set_modal()` and role description
/// `"application dialog"`. System dialogs paint with
/// [`ColorToken::Background`], an accent title header (`ColorToken::Accent`
/// with `ColorToken::AccentText`), and a [`ColorToken::FocusRing`] outer
/// frame (`SizeToken::FocusRingWidth`), and expose `Role::AlertDialog` with
/// `set_modal()` and role description `"system dialog"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Dialog {
    title: String,
    kind: DialogKind,
    authorized_surface: Option<SurfaceId>,
    padding: Space,
    spacing: Space,
}

impl Dialog {
    /// Constructs an application modal dialog titled `title`.
    pub fn application(title: impl Into<String>) -> Dialog {
        Dialog {
            title: title.into(),
            kind: DialogKind::Application,
            authorized_surface: None,
            padding: Space::M,
            spacing: Space::S,
        }
    }

    /// Constructs a shell-privileged system modal dialog titled `title`,
    /// bound to the live overlay surface of `cap`.
    pub fn system(cap: &SystemDialogCap, title: impl Into<String>) -> Dialog {
        Dialog {
            title: title.into(),
            kind: DialogKind::System,
            authorized_surface: Some(cap.surface()),
            padding: Space::M,
            spacing: Space::S,
        }
    }

    /// Overlay surface this dialog is authorized to paint onto (`Some` for
    /// system dialogs, `None` for application dialogs).
    pub const fn authorized_surface(&self) -> Option<SurfaceId> {
        self.authorized_surface
    }

    /// Validates that this dialog is permitted to mount onto `surface` under
    /// `manager` and optional live `cap`.
    ///
    /// For system dialogs, checks that `cap` is present, still live and
    /// unrevoked in `manager`, and matches both `self.authorized_surface()`
    /// and `surface` (rejecting mounting onto a `Main` surface with
    /// [`SurfaceError::WrongRole`] and revoked capabilities with
    /// [`SurfaceError::PrivilegeRequired`]).
    pub fn validate_mount(
        &self,
        surface: SurfaceId,
        manager: &SurfaceManager,
        cap: Option<&SystemDialogCap>,
    ) -> Result<(), SurfaceError> {
        match self.kind {
            DialogKind::Application => Ok(()),
            DialogKind::System => {
                let Some(cap) = cap else {
                    return Err(SurfaceError::PrivilegeRequired);
                };
                let granted_surface = manager.validate_system_dialog_cap(cap)?;
                if self.authorized_surface != Some(granted_surface) || granted_surface != surface {
                    return Err(SurfaceError::WrongRole);
                }
                Ok(())
            }
        }
    }

    /// Sets the padding token on all four sides.
    pub fn padding(self, padding: Space) -> Dialog {
        Dialog { padding, ..self }
    }

    /// Sets the vertical spacing token between the title and dialog content.
    pub fn spacing(self, spacing: Space) -> Dialog {
        Dialog { spacing, ..self }
    }

    /// The dialog's title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The dialog's authority kind (`Application` or `System`).
    pub const fn dialog_kind(&self) -> DialogKind {
        self.kind
    }

    const fn title_color(&self) -> ColorToken {
        match self.kind {
            DialogKind::Application => ColorToken::Text,
            DialogKind::System => ColorToken::AccentText,
        }
    }
}

impl<A: App> Control<A> for Dialog {
    type State = State;

    fn kind(&self) -> Kind {
        Kind::new("dialog")
    }

    fn bindings(&self) -> &'static [Binding] {
        DIALOG_BINDINGS
    }

    fn handle(&self, _phase: Phase, command: &Command, cx: &mut Context<'_, A, State>) -> Handling {
        if command.id == DISMISS_OVERLAY {
            cx.state_mut().record_dismissal();
            let _ = cx.dismiss_modal_dialog();
        }
        Handling::Unhandled
    }

    fn authorized_surface(&self) -> Option<SurfaceId> {
        self.authorized_surface
    }

    fn isolates_background_commands(&self) -> bool {
        true
    }

    fn layout(&self, _: &State) -> Node<'_> {
        let title = Text::new(&self.title, Font::Sans, FontSize::Body).color(self.title_color());
        Node::Frame(
            Frame::new()
                .title(title)
                .padding(self.padding)
                .spacing(self.spacing),
        )
    }

    fn accessibility(&self, _: &State, node: &mut accesskit::Node) {
        match self.kind {
            DialogKind::Application => {
                node.set_role(Role::Dialog);
                node.set_role_description("application dialog");
            }
            DialogKind::System => {
                node.set_role(Role::AlertDialog);
                node.set_role_description("system dialog");
            }
        }
        node.set_label(self.title.as_str());
        node.set_modal();
    }

    fn draw(&self, cx: &mut DrawContext<'_, State>) {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-controls::dialog");
        let rect = Rect::new(Point::default(), cx.size());
        let pad = cx.space(self.padding);
        match self.kind {
            DialogKind::Application => {
                cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Surface);
                cx.stroke_rounded_rect(
                    rect,
                    SizeToken::CornerRadius,
                    SizeToken::BorderWidth,
                    ColorToken::Border,
                );
            }
            DialogKind::System => {
                cx.fill_rounded_rect(rect, SizeToken::CornerRadius, ColorToken::Background);
                let title_h = cx
                    .text()
                    .map_or_else(|| cx.font_size(FontSize::Body), |t| t.paragraph.height());
                let header_h = pad
                    .checked_add(title_h)
                    .and_then(|h| h.checked_add(pad))
                    .unwrap_or(cx.size().height())
                    .min(cx.size().height());
                if let Some(header_size) = Size::new(cx.size().width(), header_h) {
                    cx.fill_rect(Rect::new(Point::default(), header_size), ColorToken::Accent);
                }
                cx.stroke_rounded_rect(
                    rect,
                    SizeToken::CornerRadius,
                    SizeToken::FocusRingWidth,
                    ColorToken::FocusRing,
                );
            }
        }
        if let Some(text) = cx.text() {
            let color = cx.color(text.color);
            if let Ok(run) = text.paragraph.run(Point::new(pad, pad), color) {
                cx.draw(run);
            }
        }
    }
}
