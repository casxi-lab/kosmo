//! Privileged shell overlay surfaces for interactive context menus, 1-level
//! submenus, and capability-gated system modal dialogs (`Dialog::system`).

use kosmo_client::{
    ClientSession, ClientTransport, DamageRectList, ObjectId, RawDamageRect, ShellLayer,
    ShellSurfaceRole,
};
use kosmo_sdk::kosmo_controls::{
    Button, Dialog, Flex, GroupBox, Label, Menu, MenuRow, Separator, Stack, State as ControlState,
    Submenu,
};
use kosmo_sdk::kosmo_platform::accesskit::{self, TreeUpdate};
use kosmo_sdk::kosmo_platform::{
    PixelSize, PlatformError, Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_sdk::kosmo_types::{BufferDesc, Epoch, FocusGen, Fx, KeyEvent, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    App, Binding, Command, CommandId, Context, Control, DIALOG_ACTIVATE, DISMISS_OVERLAY,
    DrawContext, EffectiveGen, Event, FocusManager, FocusNode, FocusTree, Handling, Input, JobPort,
    Key, KeyMapProfile, Kind, LayoutInput, MenuExecError, MenuItem, MenuNavOutcome, MenuTarget,
    Message, ModalFocusTrap, Node, OpenMenu, Out, PageId, Phase, RegionId, Runtime, ScopeId, Space,
    SurfaceManager, SystemDialogCap, TOKENS, View, WidgetId,
};

use crate::runtime::{ShellError, allocate_pool};
use crate::view::ShellRenderer;

/// Outcome of stepping the shell's interactive overlay context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellMenuStep {
    /// Menu or submenu selection/state updated and redrawn on the overlay.
    Updated,
    /// Menu dismissed without executing a command.
    Closed,
    /// Executed an enabled menu item and closed the overlay.
    Executed {
        /// Command executed from the menu model.
        command: CommandId,
        /// Target application identifier when activating a `Switch App` entry.
        target_app: Option<String>,
    },
    /// Menu execution was rejected (disabled item or stale focus generation).
    Rejected(MenuExecError),
}

/// Outcome of dispatching one keyboard event to the shell's modal system dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellDialogStep {
    /// Dialog remains open (focus moved or background key isolated).
    Active {
        /// Currently focused button index (`0` = OK, `1` = Close).
        focused_button: usize,
    },
    /// Dialog confirmed via `DIALOG_ACTIVATE` and closed cleanly.
    Confirmed,
    /// Dialog dismissed via `DISMISS_OVERLAY` (`Esc` or `Close` button) and closed cleanly.
    Dismissed,
}

/// Server-side `ShellSurfaceRole::Overlay` backing one shell menu or dialog.
pub(crate) struct OverlaySurface {
    surface: ObjectId,
    shell_surface: ObjectId,
    buffers: [ObjectId; 2],
    next_buf: usize,
    origin: (u32, u32),
    size: (u32, u32),
    last_commit_seq: Option<u64>,
}

impl OverlaySurface {
    pub(crate) fn open<T: ClientTransport>(
        session: &mut ClientSession<T>,
        manager: ObjectId,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<Self, ShellError> {
        if size.0 == 0 || size.1 == 0 {
            return Err(ShellError::InvalidDimensions);
        }
        let surface = session.create_surface(deadline)?;
        let shell_surface = match session.create_shell_surface(
            manager,
            surface,
            ShellSurfaceRole::Overlay,
            deadline,
        ) {
            Ok(id) => id,
            Err(err) => {
                let _ = session.destroy_surface(surface);
                return Err(err.into());
            }
        };
        if let Err(err) = session.set_shell_surface_placement_v2(
            shell_surface,
            ShellLayer::Overlay,
            origin.0,
            origin.1,
            size.0,
            size.1,
            0,
            deadline,
        ) {
            let _ = session.destroy_shell_surface(shell_surface);
            let _ = session.destroy_surface(surface);
            return Err(err.into());
        }
        let buffers = match allocate_pool(session, size.0, size.1, deadline) {
            Ok(pool) => pool,
            Err(err) => {
                let _ = session.destroy_shell_surface(shell_surface);
                let _ = session.destroy_surface(surface);
                return Err(err);
            }
        };
        Ok(Self {
            surface,
            shell_surface,
            buffers,
            next_buf: 0,
            origin,
            size,
            last_commit_seq: None,
        })
    }

    pub(crate) const fn shell_surface(&self) -> ObjectId {
        self.shell_surface
    }

    pub(crate) const fn origin(&self) -> (u32, u32) {
        self.origin
    }

    pub(crate) const fn size(&self) -> (u32, u32) {
        self.size
    }

    pub(crate) const fn last_commit_seq(&self) -> Option<u64> {
        self.last_commit_seq
    }

    pub(crate) fn commit_pixels<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        pixels: &[u8],
    ) -> Result<bool, ShellError> {
        let mut chosen = None;
        for offset in 0..self.buffers.len() {
            let idx = (self.next_buf + offset) % self.buffers.len();
            let id = self.buffers[idx];
            if !session.is_buffer_busy(id) {
                chosen = Some((idx, id));
                break;
            }
        }
        let Some((slot, buf)) = chosen else {
            return Ok(false);
        };
        {
            let dst = session.buffer_pixels_mut(buf)?;
            if dst.len() < pixels.len() {
                return Err(ShellError::InvalidDimensions);
            }
            dst[..pixels.len()].copy_from_slice(pixels);
        }
        let mut damage = DamageRectList::new();
        let _ = damage.push(RawDamageRect::new(0, 0, self.size.0, self.size.1));
        let seq = session.commit(self.surface, buf, damage)?;
        self.last_commit_seq = Some(seq);
        self.next_buf = (slot + 1) % self.buffers.len();
        Ok(true)
    }

    pub(crate) fn destroy<T: ClientTransport>(
        self,
        session: &mut ClientSession<T>,
        retired_buffers: &mut Vec<ObjectId>,
    ) {
        let _ = session.destroy_shell_surface(self.shell_surface);
        let _ = session.destroy_surface(self.surface);
        for buf in self.buffers {
            if session.is_buffer_busy(buf) {
                retired_buffers.push(buf);
            } else {
                let _ = session.destroy_buffer(buf);
            }
        }
    }
}

struct NoJobs;

impl JobPort for NoJobs {
    type Request = ();
    type Submission = ();
    type Rejection = ();
    type CancelAnswer = ();
    type Report = ();

    fn submit(&mut self, _: ()) -> Result<(), ()> {
        Err(())
    }

    fn cancel(&mut self, _: &()) {}

    fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
        0
    }
}

#[derive(Clone)]
enum OverlayPart {
    Menu(Menu),
    Submenu(Submenu),
    MenuRow(MenuRow),
    Dialog(Dialog),
    GroupBox(GroupBox),
    Separator(Separator),
    Button(Button),
    Label(Label),
    Flex(Flex),
    Stack(Stack),
}

macro_rules! each_overlay {
    ($part:expr, $c:ident => $call:expr) => {
        match $part {
            OverlayPart::Menu($c) => $call,
            OverlayPart::Submenu($c) => $call,
            OverlayPart::MenuRow($c) => $call,
            OverlayPart::Dialog($c) => $call,
            OverlayPart::GroupBox($c) => $call,
            OverlayPart::Separator($c) => $call,
            OverlayPart::Button($c) => $call,
            OverlayPart::Label($c) => $call,
            OverlayPart::Flex($c) => $call,
            OverlayPart::Stack($c) => $call,
        }
    };
}

impl<A: App<Control = OverlayPart>> Control<A> for OverlayPart {
    type State = ControlState;

    fn kind(&self) -> Kind {
        each_overlay!(self, c => Control::<A>::kind(c))
    }

    fn bindings(&self) -> &'static [Binding] {
        each_overlay!(self, c => Control::<A>::bindings(c))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, A, ControlState>,
    ) -> Handling {
        each_overlay!(self, c => Control::<A>::handle(c, phase, command, cx))
    }

    fn authorized_surface(&self) -> Option<SurfaceId> {
        each_overlay!(self, c => Control::<A>::authorized_surface(c))
    }

    fn isolates_background_commands(&self) -> bool {
        each_overlay!(self, c => Control::<A>::isolates_background_commands(c))
    }

    fn layout(&self, state: &ControlState) -> Node<'_> {
        each_overlay!(self, c => Control::<A>::layout(c, state))
    }

    fn scrolled(&self, offset: Fx, state: &mut ControlState) {
        each_overlay!(self, c => Control::<A>::scrolled(c, offset, state))
    }

    fn accessibility(&self, state: &ControlState, node: &mut accesskit::Node) {
        each_overlay!(self, c => Control::<A>::accessibility(c, state, node))
    }

    fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
        each_overlay!(self, c => Control::<A>::draw(c, cx))
    }
}

struct ShellMenuApp {
    view: View<OverlayPart>,
}

impl App for ShellMenuApp {
    type Message = ();
    type Control = OverlayPart;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<OverlayPart> {
        self.view.clone()
    }
}

fn overlay_menu_row(key: u64, row: MenuRow) -> View<OverlayPart> {
    let title = row.title_label();
    let shortcut = row.shortcut_label();
    let inner = match shortcut {
        Some(sc) => View::new(
            Key::new(0),
            OverlayPart::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
        )
        .child(View::new(Key::new(0), OverlayPart::Label(title)))
        .child(View::new(Key::new(1), OverlayPart::Label(sc))),
        None => View::new(Key::new(0), OverlayPart::Flex(Flex::row().weights([1])))
            .child(View::new(Key::new(0), OverlayPart::Label(title))),
    };
    View::new(Key::new(key), OverlayPart::MenuRow(row)).child(inner)
}

fn build_shell_menu_view(open: &OpenMenu) -> View<OverlayPart> {
    let model = open.model();
    let selected_root = open.selected_root();
    let open_sub = open.open_submenu();
    let mut root_menu = View::new(Key::new(0), OverlayPart::Menu(Menu::new(model.title())));
    for (idx, item) in model.items().iter().enumerate() {
        let key = idx as u64;
        let hl = selected_root == Some(idx);
        match item {
            MenuItem::Action(st) => {
                root_menu.push(overlay_menu_row(
                    key,
                    MenuRow::from_command_state(st).highlighted(hl),
                ));
            }
            MenuItem::Submenu { label, enabled, .. } => {
                root_menu.push(overlay_menu_row(
                    key,
                    MenuRow::submenu_trigger(label.as_str(), *enabled).highlighted(hl),
                ));
            }
            MenuItem::Separator => {
                root_menu.push(View::new(
                    Key::new(key),
                    OverlayPart::Separator(Separator::horizontal()),
                ));
            }
        }
    }
    if let Some((sub_idx, sub_sel)) = open_sub
        && let Some(MenuItem::Submenu { label, items, .. }) = model.items().get(sub_idx)
    {
        let mut sub_view = View::new(
            Key::new(1),
            OverlayPart::Submenu(Submenu::new(label.as_str())),
        );
        for (idx, item) in items.iter().enumerate() {
            let key = idx as u64;
            let hl = sub_sel == Some(idx);
            match item {
                MenuItem::Action(st) => {
                    sub_view.push(overlay_menu_row(
                        key,
                        MenuRow::from_command_state(st).highlighted(hl),
                    ));
                }
                MenuItem::Separator => {
                    sub_view.push(View::new(
                        Key::new(key),
                        OverlayPart::Separator(Separator::horizontal()),
                    ));
                }
                MenuItem::Submenu { .. } => {}
            }
        }
        return View::new(
            Key::new(0),
            OverlayPart::Flex(
                Flex::row()
                    .weights([1, 1])
                    .spacing(Space::S)
                    .padding(Space::Xs),
            ),
        )
        .child(root_menu)
        .child(sub_view.focused())
        .region();
    }
    root_menu.region().focused()
}

pub(crate) struct ActiveShellMenu {
    overlay: OverlaySurface,
    open: OpenMenu,
    profile: KeyMapProfile,
}

impl ActiveShellMenu {
    #[allow(
        clippy::too_many_arguments,
        reason = "coordinates privileged overlay creation, menu model capture, and initial render"
    )]
    pub(crate) fn open<T: ClientTransport>(
        session: &mut ClientSession<T>,
        manager: ObjectId,
        renderer: &mut ShellRenderer,
        model: kosmo_sdk::kosmo_ui::MenuModel,
        profile: KeyMapProfile,
        server_epoch: Epoch,
        focus_gen: u64,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<Self, ShellError> {
        let overlay = OverlaySurface::open(session, manager, origin, size, deadline)?;
        let surface_id = SurfaceId::new(overlay.shell_surface().get());
        let effective = EffectiveGen::from_stamp(
            Stamp::new(server_epoch, FocusGen::new(focus_gen)),
            Default::default(),
        );
        let open = OpenMenu::open(model, MenuTarget::new(surface_id, None, effective));
        let mut menu = Self {
            overlay,
            open,
            profile,
        };
        if let Err(err) = menu.render_and_commit(session, renderer) {
            let mut retired = Vec::new();
            menu.overlay.destroy(session, &mut retired);
            return Err(err);
        }
        Ok(menu)
    }

    pub(crate) const fn overlay(&self) -> &OverlaySurface {
        &self.overlay
    }

    pub(crate) const fn open_menu(&self) -> &OpenMenu {
        &self.open
    }

    pub(crate) const fn profile(&self) -> KeyMapProfile {
        self.profile
    }

    pub(crate) fn handle_nav(&mut self, command: CommandId) -> MenuNavOutcome {
        self.open.handle_nav(command)
    }

    pub(crate) fn sync_focus(&mut self, current_epoch: Epoch, current_focus_gen: u64) -> bool {
        let surface = self.open.target().surface;
        let current_gen = EffectiveGen::from_stamp(
            Stamp::new(current_epoch, FocusGen::new(current_focus_gen)),
            Default::default(),
        );
        self.open.sync_focus(surface, current_gen)
    }

    pub(crate) fn execute_selected(
        &mut self,
        current_epoch: Epoch,
        current_focus_gen: u64,
    ) -> Result<(CommandId, Option<String>), MenuExecError> {
        let target_label = self.open.selected_state().map(|st| st.label.clone());
        let surface = self.open.target().surface;
        let current_gen = EffectiveGen::from_stamp(
            Stamp::new(current_epoch, FocusGen::new(current_focus_gen)),
            Default::default(),
        );
        let (cmd, _) = self.open.execute_selected(surface, current_gen)?;
        Ok((cmd, target_label))
    }

    pub(crate) fn render_and_commit<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
    ) -> Result<bool, ShellError> {
        let (width, height) = self.overlay.size();
        let pixels = render_overlay_menu(renderer, &self.open, width, height)?;
        self.overlay.commit_pixels(session, &pixels)
    }

    pub(crate) fn destroy<T: ClientTransport>(
        self,
        session: &mut ClientSession<T>,
        retired_buffers: &mut Vec<ObjectId>,
    ) {
        self.overlay.destroy(session, retired_buffers);
    }
}

fn render_overlay_menu(
    renderer: &mut ShellRenderer,
    open: &OpenMenu,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, ShellError> {
    let pixel_size = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
    let surface_id = open.target().surface;
    let mut app = ShellMenuApp {
        view: build_shell_menu_view(open),
    };
    let mut rt = Runtime::new();
    let out = rt.round(&mut app, Input::new(MonoTime::ZERO)).finish_with(
        &app,
        LayoutInput::new(renderer.fonts_mut(), 0, TOKENS).surface(surface_id, pixel_size),
    );
    if let Some((_, err)) = out.paint_errors.first() {
        return Err(ShellError::Render(format!(
            "shell menu paint failed: {err:?}"
        )));
    }
    let Some((_, list, _)) = out.frames.first() else {
        return Err(ShellError::Render(
            "shell menu produced no frame".to_owned(),
        ));
    };
    let stride = width.checked_mul(4).ok_or(ShellError::InvalidDimensions)?;
    let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
        .map_err(|_| ShellError::InvalidDimensions)?;
    let byte_len = usize::try_from(desc.byte_len()).map_err(|_| ShellError::InvalidDimensions)?;
    let mut pixels = vec![0_u8; byte_len];
    renderer
        .rasterize_list(width, height, list, &mut pixels)
        .map_err(ShellError::Render)?;
    Ok(pixels)
}

/// Thin `SurfacePort` adapter registering the privileged server `Overlay`
/// surface in `SurfaceManager` so `SurfaceManager::open_overlay` mints a
/// genuine non-`Copy` [`SystemDialogCap`] and revokes it on close.
struct PrivilegedOverlayPort {
    surface_id: SurfaceId,
}

impl SurfacePort for PrivilegedOverlayPort {
    fn create_surface(&mut self, request: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        if !matches!(request.role, SurfaceRole::Overlay) {
            return Err(PlatformError::InvalidArgument);
        }
        Ok(self.surface_id)
    }

    fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), PlatformError> {
        Ok(())
    }
}

struct ShellDialogApp {
    dialog: Dialog,
    detail: String,
    focused_button: usize,
    commands: Vec<CommandId>,
}

impl App for ShellDialogApp {
    type Message = CommandId;
    type Control = OverlayPart;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
        if let Message::Own(id) = message {
            self.commands.push(id);
        }
    }

    fn view(&self) -> View<OverlayPart> {
        let group = View::new(Key::new(1), OverlayPart::GroupBox(GroupBox::new("Details"))).child(
            View::new(Key::new(0), OverlayPart::Label(Label::new(&self.detail))),
        );
        let sep = View::new(Key::new(2), OverlayPart::Separator(Separator::horizontal()));
        let mut btn_ok = View::new(
            Key::new(4),
            OverlayPart::Button(
                Button::new("OK")
                    .default_action()
                    .focused(self.focused_button == 0),
            ),
        );
        let mut btn_close = View::new(
            Key::new(5),
            OverlayPart::Button(
                Button::new("Close")
                    .cancel()
                    .focused(self.focused_button == 1),
            ),
        );
        if self.focused_button == 0 {
            btn_ok = btn_ok.focused();
        } else {
            btn_close = btn_close.focused();
        }
        let actions = View::new(
            Key::new(3),
            OverlayPart::Stack(Stack::row().spacing(Space::S)),
        )
        .child(btn_ok)
        .child(btn_close);
        View::new(Key::new(0), OverlayPart::Dialog(self.dialog.clone()))
            .child(group)
            .child(sep)
            .child(actions)
            .region()
    }

    fn command(&self, command: &Command) -> Option<CommandId> {
        Some(command.id)
    }
}

pub(crate) struct ActiveShellDialog {
    overlay: OverlaySurface,
    surface_manager: SurfaceManager,
    cap: SystemDialogCap,
    surface_id: SurfaceId,
    runtime: Runtime<ShellDialogApp>,
    app: ShellDialogApp,
    btn_ok: WidgetId,
    btn_close: WidgetId,
    modal_trap: Option<ModalFocusTrap>,
    stamp: Stamp,
    last_a11y: Option<TreeUpdate>,
}

impl ActiveShellDialog {
    #[allow(
        clippy::too_many_arguments,
        reason = "coordinates privileged overlay creation, capability minting, and initial render"
    )]
    pub(crate) fn open<T: ClientTransport>(
        session: &mut ClientSession<T>,
        manager: ObjectId,
        renderer: &mut ShellRenderer,
        output_size: (u32, u32),
        title: &str,
        detail: &str,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<Self, ShellError> {
        let out_px =
            PixelSize::new(output_size.0, output_size.1).ok_or(ShellError::InvalidDimensions)?;
        let dlg_px = PixelSize::new(size.0, size.1).ok_or(ShellError::InvalidDimensions)?;
        let mut overlay = OverlaySurface::open(session, manager, origin, size, deadline)?;

        struct DialogParts {
            surface_manager: SurfaceManager,
            cap: SystemDialogCap,
            surface_id: SurfaceId,
            runtime: Runtime<ShellDialogApp>,
            app: ShellDialogApp,
            btn_ok: WidgetId,
            btn_close: WidgetId,
            modal_trap: ModalFocusTrap,
            stamp: Stamp,
            last_a11y: Option<TreeUpdate>,
        }

        let init_result = (|| -> Result<DialogParts, ShellError> {
            let surface_id = SurfaceId::new(overlay.shell_surface().get());

            let mut surface_manager = SurfaceManager::new(out_px);
            let mut port = PrivilegedOverlayPort { surface_id };
            let opened_id = surface_manager
                .open_overlay(&mut port, origin, dlg_px, PixelFormat::Rgba8Premul)
                .map_err(|err| ShellError::Render(format!("open_overlay failed: {err}")))?;
            let cap = surface_manager
                .request_system_dialog_cap(opened_id)
                .map_err(|err| {
                    ShellError::Render(format!("request_system_dialog_cap failed: {err}"))
                })?;
            let dialog = Dialog::system(&cap, title);
            dialog
                .validate_mount(opened_id, &surface_manager, Some(&cap))
                .map_err(|err| ShellError::Render(format!("validate_mount failed: {err}")))?;

            let mut app = ShellDialogApp {
                dialog,
                detail: detail.to_owned(),
                focused_button: 0,
                commands: Vec::new(),
            };
            let mut runtime = Runtime::new();
            let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
            let mut init = Input::new(MonoTime::ZERO);
            init.events.push(Event::FocusIn {
                surface: opened_id,
                stamp,
            });
            let init_out = runtime.round(&mut app, init).finish_with(
                &app,
                LayoutInput::new(renderer.fonts_mut(), 0, TOKENS).surface(opened_id, dlg_px),
            );
            if let Some((_, err)) = init_out.paint_errors.first() {
                return Err(ShellError::Render(format!(
                    "shell system dialog paint failed: {err:?}"
                )));
            }

            let root = runtime
                .tree()
                .root()
                .ok_or_else(|| ShellError::Render("missing dialog root widget".to_owned()))?;
            let root_children = runtime.tree().children(root).to_vec();
            let actions_row = *root_children
                .get(2)
                .ok_or_else(|| ShellError::Render("missing dialog actions row".to_owned()))?;
            let action_btns = runtime.tree().children(actions_row).to_vec();
            let btn_ok = *action_btns
                .first()
                .ok_or_else(|| ShellError::Render("missing dialog OK button".to_owned()))?;
            let btn_close = *action_btns
                .get(1)
                .ok_or_else(|| ShellError::Render("missing dialog Close button".to_owned()))?;

            let (page, scope, region) = (PageId::new(1), ScopeId::new(1), RegionId::new(1));
            let mut ftree = FocusTree::new();
            let _ = ftree.push(
                FocusNode::new(root, Key::new(0), None, page, region, scope).with_focusable(false),
            );
            let _ = ftree.push(FocusNode::new(
                btn_ok,
                Key::new(4),
                Some(root),
                page,
                region,
                scope,
            ));
            let _ = ftree.push(FocusNode::new(
                btn_close,
                Key::new(5),
                Some(root),
                page,
                region,
                scope,
            ));
            let fmgr = FocusManager::new(page, scope, stamp);
            runtime.attach_focus_nav(opened_id, ftree, fmgr);
            let (modal_trap, _) = runtime
                .enter_modal_dialog(opened_id, page, scope, root)
                .map_err(|err| ShellError::Render(format!("enter_modal_dialog failed: {err}")))?
                .ok_or_else(|| ShellError::Render("enter_modal_dialog returned None".to_owned()))?;

            let last_a11y = init_out
                .accessibility
                .into_iter()
                .find(|(s, _)| *s == opened_id)
                .map(|(_, u)| u);

            if let Some((_, list, _)) = init_out.frames.first() {
                let stride = size.0.checked_mul(4).ok_or(ShellError::InvalidDimensions)?;
                let desc = BufferDesc::new(size.0, size.1, stride, PixelFormat::Rgba8Premul)
                    .map_err(|_| ShellError::InvalidDimensions)?;
                let byte_len =
                    usize::try_from(desc.byte_len()).map_err(|_| ShellError::InvalidDimensions)?;
                let mut pixels = vec![0_u8; byte_len];
                renderer
                    .rasterize_list(size.0, size.1, list, &mut pixels)
                    .map_err(ShellError::Render)?;
                let _ = overlay.commit_pixels(session, &pixels)?;
            }

            Ok(DialogParts {
                surface_manager,
                cap,
                surface_id: opened_id,
                runtime,
                app,
                btn_ok,
                btn_close,
                modal_trap,
                stamp,
                last_a11y,
            })
        })();

        match init_result {
            Ok(parts) => Ok(Self {
                overlay,
                surface_manager: parts.surface_manager,
                cap: parts.cap,
                surface_id: parts.surface_id,
                runtime: parts.runtime,
                app: parts.app,
                btn_ok: parts.btn_ok,
                btn_close: parts.btn_close,
                modal_trap: Some(parts.modal_trap),
                stamp: parts.stamp,
                last_a11y: parts.last_a11y,
            }),
            Err(err) => {
                let mut retired = Vec::new();
                overlay.destroy(session, &mut retired);
                Err(err)
            }
        }
    }

    pub(crate) const fn overlay(&self) -> &OverlaySurface {
        &self.overlay
    }

    pub(crate) const fn focused_button(&self) -> usize {
        self.app.focused_button
    }

    pub(crate) fn last_accessibility(&self) -> Option<&TreeUpdate> {
        self.last_a11y.as_ref()
    }

    pub(crate) fn dispatch_key<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        event: KeyEvent,
    ) -> Result<ShellDialogStep, ShellError> {
        let (width, height) = self.overlay.size();
        let dlg_px = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
        self.app.commands.clear();
        let mut inp = Input::new(event.time);
        inp.events.push(Event::Key {
            surface: self.surface_id,
            stamp: self.stamp,
            event,
        });
        let out = self.runtime.round(&mut self.app, inp).finish_with(
            &self.app,
            LayoutInput::new(renderer.fonts_mut(), 0, TOKENS).surface(self.surface_id, dlg_px),
        );
        if let Some(update) = out
            .accessibility
            .into_iter()
            .find(|(s, _)| *s == self.surface_id)
            .map(|(_, u)| u)
        {
            self.last_a11y = Some(update);
        }

        if self.app.commands.contains(&DISMISS_OVERLAY) {
            return Ok(ShellDialogStep::Dismissed);
        }
        if self.app.commands.contains(&DIALOG_ACTIVATE) {
            return Ok(if self.app.focused_button == 0 {
                ShellDialogStep::Confirmed
            } else {
                ShellDialogStep::Dismissed
            });
        }

        let focused = self
            .runtime
            .focus_manager(self.surface_id)
            .and_then(|mgr| mgr.focused());
        let next_btn = if focused == Some(self.btn_close) {
            1
        } else {
            let _ = self.btn_ok;
            0
        };
        if self.app.focused_button != next_btn {
            self.app.focused_button = next_btn;
            self.runtime.mark_view_dirty();
            let redraw = self
                .runtime
                .round(&mut self.app, Input::new(event.time))
                .finish_with(
                    &self.app,
                    LayoutInput::new(renderer.fonts_mut(), 0, TOKENS)
                        .surface(self.surface_id, dlg_px),
                );
            if let Some((_, list, _)) = redraw.frames.first() {
                let stride = width.checked_mul(4).ok_or(ShellError::InvalidDimensions)?;
                let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
                    .map_err(|_| ShellError::InvalidDimensions)?;
                let byte_len =
                    usize::try_from(desc.byte_len()).map_err(|_| ShellError::InvalidDimensions)?;
                let mut pixels = vec![0_u8; byte_len];
                renderer
                    .rasterize_list(width, height, list, &mut pixels)
                    .map_err(ShellError::Render)?;
                let _ = self.overlay.commit_pixels(session, &pixels)?;
            }
        }
        Ok(ShellDialogStep::Active {
            focused_button: self.app.focused_button,
        })
    }

    pub(crate) fn destroy<T: ClientTransport>(
        mut self,
        session: &mut ClientSession<T>,
        retired_buffers: &mut Vec<ObjectId>,
    ) {
        if let Some(trap) = self.modal_trap.take() {
            let _ = self.runtime.exit_modal_dialog(self.surface_id, trap);
        }
        let mut port = PrivilegedOverlayPort {
            surface_id: self.surface_id,
        };
        let _ = self
            .surface_manager
            .destroy_surface(&mut port, &mut self.runtime, self.surface_id);
        // Verify capability is revoked upon overlay teardown.
        debug_assert!(
            self.surface_manager
                .validate_system_dialog_cap(&self.cap)
                .is_err()
        );
        self.overlay.destroy(session, retired_buffers);
    }
}
