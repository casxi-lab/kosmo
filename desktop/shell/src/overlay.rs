//! Privileged shell overlay surfaces for interactive context menus, 1-level
//! submenus, command palettes, and capability-gated system modal dialogs
//! (`Dialog::system`).

use kosmo_client::{
    ClientSession, ClientTransport, DamageRectList, ObjectId, RawDamageRect, ShellExtensionEvent,
    ShellLayer, ShellSurfaceRole, ShellViewRole,
};
use kosmo_sdk::kosmo_controls::{
    Button, CommandPalette, Dialog, Flex, GroupBox, Label, Menu, MenuRow, PaletteList,
    PaletteOption, ScrollView, Separator, Stack, State as ControlState, Submenu, TextEdit,
    TextInput,
};
use kosmo_sdk::kosmo_platform::accesskit::{self, TreeUpdate};
use kosmo_sdk::kosmo_platform::{
    PixelSize, PlatformError, Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_sdk::kosmo_render::DisplayList;
use kosmo_sdk::kosmo_types::{
    BufferDesc, Damage, Epoch, FocusGen, Fx, KeyEvent, MonoTime, PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    App, Appearance, Axis, Binding, Catalog, ColorToken, Command, CommandId, CommandPaletteModel,
    Context, Control, DIALOG_ACTIVATE, DISMISS_OVERLAY, DrawContext, EffectiveGen, Event,
    FocusManager, FocusNode, FocusTree, FontSize, Handling, Input, JobPort, Key, KeyMapProfile,
    Kind, LayoutInput, LayoutTree, Locale, MENU_ACTIVATE, MENU_NAV_BINDINGS, MENU_NEXT, MENU_PREV,
    MenuExecError, MenuItem, MenuNavOutcome, MenuTarget, Message, MessageId, ModalFocusTrap, Node,
    OVERLAY_BINDINGS, OpenMenu, OpenPalette, Out, PageId, PaletteNavOutcome, Phase, RegionId,
    Runtime, ScopeId, Space, SurfaceManager, SystemDialogCap, TextModel, TextRunA11y, TimerLabel,
    Tokens, View, WidgetId, resolve,
};

use crate::runtime::{ShellError, allocate_pool};
use crate::view::{ShellRenderer, layout_has_overflow};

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

/// Outcome of stepping the shell's interactive command palette overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellPaletteStep {
    /// Query text or highlighted option updated and redrawn on the overlay.
    Updated,
    /// Command palette dismissed without executing a command.
    Closed,
    /// Executed an enabled command from the palette and closed the overlay.
    Executed {
        /// Command executed from the palette model.
        command: CommandId,
        /// Target application identifier when activating a switch command.
        target_app: Option<String>,
    },
    /// Command execution was rejected (disabled item or stale focus generation).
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

/// Why the deadline of a key's round is never the time of that round. It is
/// when a control puts the key off, and no control of the overlays does; the
/// caret's timer is due half a second after the round that sets it. With such
/// a control, `dispatch_key` has to run the next round at once, since no later
/// event tells the shell that a key waits.
const KEY_WAITS: &str = "a control of an overlay put a key off, and nothing runs the next round";

/// Server-side `ShellSurfaceRole::Overlay` backing one shell menu, command
/// palette, or system dialog.
pub(crate) struct OverlaySurface {
    surface: ObjectId,
    shell_surface: ObjectId,
    server_view_id: Option<u64>,
    buffers: [ObjectId; 2],
    next_buf: usize,
    origin: (u32, u32),
    size: (u32, u32),
    last_commit_seq: Option<u64>,
    /// The newest display list that a round gave and no commit has shown.
    unpresented: Option<DisplayList>,
}

impl OverlaySurface {
    pub(crate) fn open<T: ClientTransport>(
        session: &mut ClientSession<T>,
        manager: ObjectId,
        origin: (u32, u32),
        size: (u32, u32),
        deadline: Option<MonoTime>,
    ) -> Result<(Self, Vec<ShellExtensionEvent>), ShellError> {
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
        let _ = session.drain_events();
        let mut captured = Vec::new();
        let mut server_view_id = None;
        while let Some(ev) = session.pop_shell_event() {
            if let ShellExtensionEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Shell,
                ..
            } = ev
            {
                server_view_id = Some(view_id);
            }
            captured.push(ev);
        }
        Ok((
            Self {
                surface,
                shell_surface,
                server_view_id,
                buffers,
                next_buf: 0,
                origin,
                size,
                last_commit_seq: None,
                unpresented: None,
            },
            captured,
        ))
    }

    pub(crate) const fn surface(&self) -> ObjectId {
        self.surface
    }

    pub(crate) const fn shell_surface(&self) -> ObjectId {
        self.shell_surface
    }

    pub(crate) const fn server_view_id(&self) -> Option<u64> {
        self.server_view_id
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

    /// Keeps the display list of `surface` in the `frames` of a round for
    /// `commit_kept`. A round gives a frame only when the picture changed,
    /// so a list that is dropped here comes back in no later round.
    fn keep_frame(&mut self, surface: SurfaceId, frames: Vec<(SurfaceId, DisplayList, Damage)>) {
        if let Some((_, list, _)) = frames.into_iter().find(|(id, _, _)| *id == surface) {
            self.unpresented = Some(list);
        }
    }

    /// Draws and commits the kept display list, if there is one. The list
    /// stays kept for the next call until a commit takes it: while every
    /// buffer of the overlay is busy, and after an error.
    fn commit_kept<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
    ) -> Result<(), ShellError> {
        let Some(list) = &self.unpresented else {
            return Ok(());
        };
        let (width, height) = self.size;
        let stride = width.checked_mul(4).ok_or(ShellError::InvalidDimensions)?;
        let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
            .map_err(|_| ShellError::InvalidDimensions)?;
        let byte_len =
            usize::try_from(desc.byte_len()).map_err(|_| ShellError::InvalidDimensions)?;
        let mut pixels = vec![0_u8; byte_len];
        renderer
            .rasterize_list(width, height, list, &mut pixels)
            .map_err(ShellError::Render)?;
        if self.commit_pixels(session, &pixels)? {
            self.unpresented = None;
        }
        Ok(())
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
    Scroll(ScrollView),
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
            OverlayPart::Scroll($c) => $call,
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
    let inner = match row.reason_label() {
        Some(reason) => View::new(Key::new(0), OverlayPart::Flex(Flex::column()))
            .child(inner)
            .child(View::new(Key::new(1), OverlayPart::Label(reason))),
        None => inner,
    };
    View::new(Key::new(key), OverlayPart::MenuRow(row)).child(inner)
}

fn fx_unit() -> i32 {
    Fx::from_pixels(1).map_or(64, Fx::units).max(1)
}

fn box_surface_px_rect(tree: &LayoutTree, idx: usize) -> Option<(i32, i32, i32, i32)> {
    let boxes = tree.boxes();
    let b = boxes.get(idx)?;
    let unit = fx_unit();
    let mut x = b.position.x.units();
    let mut y = b.position.y.units();
    let mut cur = idx;
    while let Some(parent_idx) = boxes[cur].parent {
        let p = boxes.get(parent_idx)?;
        x = x
            .saturating_add(p.position.x.units())
            .saturating_sub(p.scroll.x.units());
        y = y
            .saturating_add(p.position.y.units())
            .saturating_sub(p.scroll.y.units());
        cur = parent_idx;
    }
    let x0 = x.div_euclid(unit);
    let y0 = y.div_euclid(unit);
    let x1 = x
        .saturating_add(b.size.width().units())
        .saturating_add(unit - 1)
        .div_euclid(unit);
    let y1 = y
        .saturating_add(b.size.height().units())
        .saturating_add(unit - 1)
        .div_euclid(unit);
    Some((x0, y0, x1, y1))
}

/// A box in the content of the scroll container that holds it, along `y` and
/// in layout units.
struct ScrollExtent {
    top: i32,
    bottom: i32,
    /// The container's offset.
    offset: i32,
    /// The container's height.
    viewport: i32,
}

impl ScrollExtent {
    /// The box at `idx`, or `None` when no scroll container holds it.
    fn of_box(tree: &LayoutTree, idx: usize) -> Option<ScrollExtent> {
        let boxes = tree.boxes();
        let target = boxes.get(idx)?;
        let mut top = target.position.y.units();
        let mut ancestor = target.parent;
        while let Some(parent) = ancestor.and_then(|parent_idx| boxes.get(parent_idx)) {
            if parent.kind.name() == "scroll" {
                return Some(ScrollExtent {
                    top,
                    bottom: top.saturating_add(target.size.height().units()),
                    offset: parent.scroll.y.units(),
                    viewport: parent.size.height().units(),
                });
            }
            top = top.saturating_add(parent.position.y.units());
            ancestor = parent.parent;
        }
        None
    }

    /// The offset, in whole pixels, that shows the box down to its bottom, or
    /// from its top when it is taller than the container.
    fn offset_to_bottom(&self) -> Option<Fx> {
        let unit = fx_unit();
        let need_px = self
            .bottom
            .saturating_sub(self.viewport)
            .saturating_add(unit - 1)
            .div_euclid(unit);
        Fx::from_pixels(need_px.min(self.top.div_euclid(unit)).max(0))
    }
}

fn scroll_offset_to_reveal_box(tree: &LayoutTree, idx: usize) -> Fx {
    ScrollExtent::of_box(tree, idx)
        .filter(|extent| extent.bottom > extent.viewport)
        .and_then(|extent| extent.offset_to_bottom())
        .unwrap_or(Fx::ZERO)
}

/// The offset that brings the box at `idx` into view with the smallest move
/// from the one that `tree` has, or `None` when the whole box is in view.
fn scroll_offset_to_uncover_box(tree: &LayoutTree, idx: usize) -> Option<Fx> {
    let extent = ScrollExtent::of_box(tree, idx)?;
    if extent.top < extent.offset {
        Fx::from_pixels(extent.top.div_euclid(fx_unit()).max(0))
    } else if extent.bottom > extent.offset.saturating_add(extent.viewport) {
        extent.offset_to_bottom()
    } else {
        None
    }
}

fn nth_descendant_of_kind(
    tree: &LayoutTree,
    container_kind: &str,
    child_kind: &str,
    nth: usize,
) -> Option<usize> {
    let boxes = tree.boxes();
    let container_idx = boxes.iter().position(|b| b.kind.name() == container_kind)?;
    let mut seen = 0_usize;
    for (idx, b) in boxes.iter().enumerate() {
        if b.kind.name() != child_kind {
            continue;
        }
        let mut cur = b.parent;
        let mut inside = false;
        while let Some(p) = cur {
            if p == container_idx {
                inside = true;
                break;
            }
            cur = boxes.get(p).and_then(|pb| pb.parent);
        }
        if inside {
            if seen == nth {
                return Some(idx);
            }
            seen = seen.saturating_add(1);
        }
    }
    None
}

fn nth_menu_row_for_model_index(items: &[MenuItem], selected_idx: Option<usize>) -> Option<usize> {
    let target = selected_idx?;
    let mut row_nth = 0_usize;
    for (idx, item) in items.iter().enumerate() {
        if matches!(item, MenuItem::Separator) {
            continue;
        }
        if idx == target {
            return Some(row_nth);
        }
        row_nth = row_nth.saturating_add(1);
    }
    None
}

fn measure_menu_layout(tree: &LayoutTree, open: &OpenMenu) -> (Option<(i32, i32)>, Option<bool>) {
    let side_by_side = if open.open_submenu().is_some() {
        let boxes = tree.boxes();
        let root_idx = boxes.iter().position(|b| b.kind.name() == "menu");
        let sub_idx = boxes.iter().position(|b| b.kind.name() == "submenu");
        match (
            root_idx.and_then(|i| box_surface_px_rect(tree, i)),
            sub_idx.and_then(|i| box_surface_px_rect(tree, i)),
        ) {
            (Some((rx0, ry0, rx1, ry1)), Some((sx0, sy0, _sx1, sy1))) => {
                let horizontal_apart = sx0 >= rx1 || sx0 > rx0;
                let vertical_overlap = sy0 < ry1 && ry0 < sy1;
                Some(horizontal_apart && vertical_overlap)
            }
            _ => Some(false),
        }
    } else {
        None
    };

    let selected_box = if let Some((sub_idx, sub_sel)) = open.open_submenu()
        && let Some(MenuItem::Submenu { items, .. }) = open.model().items().get(sub_idx)
        && let Some(nth) = nth_menu_row_for_model_index(items, sub_sel)
    {
        nth_descendant_of_kind(tree, "submenu", "menu-row", nth)
    } else if let Some(nth) =
        nth_menu_row_for_model_index(open.model().items(), open.selected_root())
    {
        nth_descendant_of_kind(tree, "menu", "menu-row", nth)
    } else {
        None
    };
    let y_range = selected_box
        .and_then(|idx| box_surface_px_rect(tree, idx))
        .map(|(_, y0, _, y1)| (y0, y1));
    (y_range, side_by_side)
}

fn build_shell_menu_view(
    open: &OpenMenu,
    scroll_root: Option<Fx>,
    scroll_sub: Option<Fx>,
) -> View<OverlayPart> {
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
        let root_pane = match scroll_root {
            Some(offset) => View::new(
                Key::new(0),
                OverlayPart::Scroll(ScrollView::new(Axis::Y, "Menu scroll").request(offset)),
            )
            .child(root_menu),
            None => root_menu,
        };
        let sub_pane = match scroll_sub {
            Some(offset) => View::new(
                Key::new(1),
                OverlayPart::Scroll(ScrollView::new(Axis::Y, "Submenu scroll").request(offset)),
            )
            .child(sub_view.focused()),
            None => sub_view.focused(),
        };
        return View::new(
            Key::new(0),
            OverlayPart::Flex(
                Flex::row()
                    .weights([1, 1])
                    .spacing(Space::S)
                    .padding(Space::Xs),
            ),
        )
        .child(root_pane)
        .child(sub_pane)
        .region();
    }
    if let Some(offset) = scroll_root {
        return View::new(
            Key::new(0),
            OverlayPart::Scroll(ScrollView::new(Axis::Y, "Menu scroll").request(offset)),
        )
        .child(root_menu.focused())
        .region();
    }
    root_menu.region().focused()
}

pub(crate) struct ActiveShellMenu {
    overlay: OverlaySurface,
    open: OpenMenu,
    profile: KeyMapProfile,
    opener_session: Option<u64>,
    server_focused: bool,
    server_keys_received: u64,
    last_layout_overflow: bool,
    last_selected_y_range: Option<(i32, i32)>,
    last_submenu_side_by_side: Option<bool>,
}

impl ActiveShellMenu {
    #[allow(
        clippy::too_many_arguments,
        reason = "coordinates privileged overlay creation, menu model capture, and initial render"
    )]
    pub(crate) fn from_overlay<T: ClientTransport>(
        overlay: OverlaySurface,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        model: kosmo_sdk::kosmo_ui::MenuModel,
        profile: KeyMapProfile,
        appearance: Appearance,
        opener_session: Option<u64>,
        server_epoch: Epoch,
        focus_gen: u64,
        server_focused: bool,
    ) -> Result<Self, ShellError> {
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
            opener_session,
            server_focused,
            server_keys_received: 0,
            last_layout_overflow: false,
            last_selected_y_range: None,
            last_submenu_side_by_side: None,
        };
        if let Err(err) = menu.render_and_commit(session, renderer, appearance) {
            let mut retired = Vec::new();
            menu.overlay.destroy(session, &mut retired);
            return Err(err);
        }
        Ok(menu)
    }

    pub(crate) const fn server_focused(&self) -> bool {
        self.server_focused
    }

    pub(crate) const fn server_keys_received(&self) -> u64 {
        self.server_keys_received
    }

    pub(crate) const fn last_layout_overflow(&self) -> bool {
        self.last_layout_overflow
    }

    pub(crate) const fn last_selected_y_range(&self) -> Option<(i32, i32)> {
        self.last_selected_y_range
    }

    pub(crate) const fn last_submenu_side_by_side(&self) -> Option<bool> {
        self.last_submenu_side_by_side
    }

    pub(crate) fn on_server_focus(&mut self, holds: bool) {
        self.server_focused = holds;
    }

    pub(crate) fn note_server_key(&mut self) {
        self.server_keys_received = self.server_keys_received.saturating_add(1);
    }

    /// Resolves a server-routed key event using the profile-independent menu
    /// navigation and overlay dismissal binding tables.
    pub(crate) fn resolve_key(&self, event: KeyEvent) -> Option<CommandId> {
        resolve(&event, [MENU_NAV_BINDINGS, OVERLAY_BINDINGS]).map(|cmd| cmd.id)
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

    pub(crate) const fn opener_session(&self) -> Option<u64> {
        self.opener_session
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
        appearance: Appearance,
    ) -> Result<bool, ShellError> {
        let (width, height) = self.overlay.size();
        let (pixels, overflow, y_range, side_by_side) =
            render_overlay_menu(renderer, &self.open, appearance, width, height)?;
        self.last_layout_overflow = overflow;
        self.last_selected_y_range = y_range;
        self.last_submenu_side_by_side = side_by_side;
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

type MenuRenderOutcome = (Vec<u8>, bool, Option<(i32, i32)>, Option<bool>);

fn run_menu_layout_round(
    renderer: &mut ShellRenderer,
    open: &OpenMenu,
    appearance: Appearance,
    width: u32,
    height: u32,
    scroll_root: Option<Fx>,
    scroll_sub: Option<Fx>,
) -> Result<(Runtime<ShellMenuApp>, kosmo_sdk::kosmo_ui::Output), ShellError> {
    let pixel_size = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
    let surface_id = open.target().surface;
    let mut app = ShellMenuApp {
        view: build_shell_menu_view(open, scroll_root, scroll_sub),
    };
    let mut rt = Runtime::new();
    let tokens = Tokens::for_appearance(appearance);
    let out = rt.round(&mut app, Input::new(MonoTime::ZERO)).finish_with(
        &app,
        LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(surface_id, pixel_size),
    );
    Ok((rt, out))
}

fn render_overlay_menu(
    renderer: &mut ShellRenderer,
    open: &OpenMenu,
    appearance: Appearance,
    width: u32,
    height: u32,
) -> Result<MenuRenderOutcome, ShellError> {
    let surface_id = open.target().surface;
    let (mut rt, mut out) =
        run_menu_layout_round(renderer, open, appearance, width, height, None, None)?;
    let mut overflow = rt
        .layout(surface_id)
        .is_none_or(|tree| layout_has_overflow(tree, width, height));
    if overflow {
        let has_sub = open.open_submenu().is_some();
        let (probe_rt, probe_out) = run_menu_layout_round(
            renderer,
            open,
            appearance,
            width,
            height,
            Some(Fx::ZERO),
            has_sub.then_some(Fx::ZERO),
        )?;
        let (req_root, req_sub) = if let Some(tree) = probe_rt.layout(surface_id) {
            let root_off = nth_menu_row_for_model_index(open.model().items(), open.selected_root())
                .and_then(|nth| nth_descendant_of_kind(tree, "menu", "menu-row", nth))
                .map_or(Fx::ZERO, |idx| scroll_offset_to_reveal_box(tree, idx));
            let sub_off = if let Some((sub_idx, sub_sel)) = open.open_submenu()
                && let Some(MenuItem::Submenu { items, .. }) = open.model().items().get(sub_idx)
            {
                nth_menu_row_for_model_index(items, sub_sel)
                    .and_then(|nth| nth_descendant_of_kind(tree, "submenu", "menu-row", nth))
                    .map_or(Fx::ZERO, |idx| scroll_offset_to_reveal_box(tree, idx))
            } else {
                Fx::ZERO
            };
            (root_off, sub_off)
        } else {
            (Fx::ZERO, Fx::ZERO)
        };
        if req_root > Fx::ZERO || req_sub > Fx::ZERO {
            let (scrolled_rt, scrolled_out) = run_menu_layout_round(
                renderer,
                open,
                appearance,
                width,
                height,
                Some(req_root),
                has_sub.then_some(req_sub),
            )?;
            rt = scrolled_rt;
            out = scrolled_out;
        } else {
            rt = probe_rt;
            out = probe_out;
        }
        overflow = rt
            .layout(surface_id)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
    }
    let (y_range, side_by_side) = rt
        .layout(surface_id)
        .map_or((None, None), |tree| measure_menu_layout(tree, open));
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
    Ok((pixels, overflow, y_range, side_by_side))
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
    scroll_wrap: bool,
    scroll_y: Fx,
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
        let dialog_view = View::new(Key::new(0), OverlayPart::Dialog(self.dialog.clone()))
            .child(group)
            .child(sep)
            .child(actions);
        if self.scroll_wrap {
            View::new(
                Key::new(0),
                OverlayPart::Scroll(
                    ScrollView::new(Axis::Y, "Dialog scroll").request(self.scroll_y),
                ),
            )
            .child(dialog_view)
            .region()
        } else {
            dialog_view.region()
        }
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
    server_focused: bool,
    server_keys_received: u64,
    last_a11y: Option<TreeUpdate>,
    last_layout_overflow: bool,
    last_focused_button_y_range: Option<(i32, i32)>,
}

fn measure_dialog_button_y_range(tree: &LayoutTree, button_idx: usize) -> Option<(i32, i32)> {
    let idx = nth_descendant_of_kind(tree, "dialog", "button", button_idx)?;
    box_surface_px_rect(tree, idx).map(|(_, y0, _, y1)| (y0, y1))
}

fn dialog_scroll_offset_for_button(tree: &LayoutTree, button_idx: usize) -> Fx {
    nth_descendant_of_kind(tree, "dialog", "button", button_idx)
        .map_or(Fx::ZERO, |idx| scroll_offset_to_reveal_box(tree, idx))
}

impl ActiveShellDialog {
    #[allow(
        clippy::too_many_arguments,
        reason = "coordinates privileged overlay creation, capability minting, and initial render"
    )]
    pub(crate) fn from_overlay<T: ClientTransport>(
        mut overlay: OverlaySurface,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        output_size: (u32, u32),
        appearance: Appearance,
        title: &str,
        detail: &str,
        initial_stamp: Stamp,
        server_focused: bool,
    ) -> Result<Self, ShellError> {
        let origin = overlay.origin();
        let size = overlay.size();
        let out_px =
            PixelSize::new(output_size.0, output_size.1).ok_or(ShellError::InvalidDimensions)?;
        let dlg_px = PixelSize::new(size.0, size.1).ok_or(ShellError::InvalidDimensions)?;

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
            last_layout_overflow: bool,
            last_focused_button_y_range: Option<(i32, i32)>,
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
                scroll_wrap: false,
                scroll_y: Fx::ZERO,
                commands: Vec::new(),
            };
            let mut runtime = Runtime::new();
            let stamp = initial_stamp;
            let tokens = Tokens::for_appearance(appearance);
            let mut init = Input::new(MonoTime::ZERO);
            init.events.push(Event::FocusIn {
                surface: opened_id,
                stamp,
            });
            let mut init_out = runtime.round(&mut app, init).finish_with(
                &app,
                LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(opened_id, dlg_px),
            );
            overlay.keep_frame(opened_id, std::mem::take(&mut init_out.frames));
            let mut last_layout_overflow = runtime
                .layout(opened_id)
                .is_none_or(|tree| layout_has_overflow(tree, size.0, size.1));
            if last_layout_overflow {
                app.scroll_wrap = true;
                app.scroll_y = Fx::ZERO;
                runtime.mark_view_dirty();
                init_out = runtime
                    .round(&mut app, Input::new(MonoTime::ZERO))
                    .finish_with(
                        &app,
                        LayoutInput::new(renderer.fonts_mut(), 0, tokens)
                            .surface(opened_id, dlg_px),
                    );
                overlay.keep_frame(opened_id, std::mem::take(&mut init_out.frames));
                let req_y = runtime.layout(opened_id).map_or(Fx::ZERO, |tree| {
                    dialog_scroll_offset_for_button(tree, app.focused_button)
                });
                if req_y > Fx::ZERO {
                    app.scroll_y = req_y;
                    runtime.mark_view_dirty();
                    init_out = runtime
                        .round(&mut app, Input::new(MonoTime::ZERO))
                        .finish_with(
                            &app,
                            LayoutInput::new(renderer.fonts_mut(), 0, tokens)
                                .surface(opened_id, dlg_px),
                        );
                    overlay.keep_frame(opened_id, std::mem::take(&mut init_out.frames));
                }
                last_layout_overflow = runtime
                    .layout(opened_id)
                    .is_none_or(|tree| layout_has_overflow(tree, size.0, size.1));
            }
            let last_focused_button_y_range = runtime
                .layout(opened_id)
                .and_then(|tree| measure_dialog_button_y_range(tree, app.focused_button));
            if let Some((_, err)) = init_out.paint_errors.first() {
                return Err(ShellError::Render(format!(
                    "shell system dialog paint failed: {err:?}"
                )));
            }

            let top = runtime
                .tree()
                .root()
                .ok_or_else(|| ShellError::Render("missing dialog root widget".to_owned()))?;
            let root = if app.scroll_wrap {
                *runtime.tree().children(top).first().ok_or_else(|| {
                    ShellError::Render("missing scrolled dialog widget".to_owned())
                })?
            } else {
                top
            };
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

            overlay.commit_kept(session, renderer)?;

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
                last_layout_overflow,
                last_focused_button_y_range,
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
                server_focused,
                server_keys_received: 0,
                last_a11y: parts.last_a11y,
                last_layout_overflow: parts.last_layout_overflow,
                last_focused_button_y_range: parts.last_focused_button_y_range,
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

    pub(crate) const fn server_focused(&self) -> bool {
        self.server_focused
    }

    pub(crate) const fn server_keys_received(&self) -> u64 {
        self.server_keys_received
    }

    pub(crate) const fn last_layout_overflow(&self) -> bool {
        self.last_layout_overflow
    }

    pub(crate) const fn last_focused_button_y_range(&self) -> Option<(i32, i32)> {
        self.last_focused_button_y_range
    }

    pub(crate) fn on_server_focus(&mut self, holds: bool, stamp: Stamp) {
        self.server_focused = holds;
        if holds {
            self.stamp = stamp;
        }
    }

    pub(crate) fn note_server_key(&mut self) {
        self.server_keys_received = self.server_keys_received.saturating_add(1);
    }

    pub(crate) fn last_accessibility(&self) -> Option<&TreeUpdate> {
        self.last_a11y.as_ref()
    }

    pub(crate) fn dispatch_key<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        appearance: Appearance,
        event: KeyEvent,
    ) -> Result<ShellDialogStep, ShellError> {
        let (width, height) = self.overlay.size();
        let dlg_px = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
        let tokens = Tokens::for_appearance(appearance);
        self.app.commands.clear();
        let mut inp = Input::new(event.time);
        inp.events.push(Event::Key {
            surface: self.surface_id,
            stamp: self.stamp,
            event,
        });
        let out = self.runtime.round(&mut self.app, inp).finish_with(
            &self.app,
            LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(self.surface_id, dlg_px),
        );
        debug_assert_ne!(out.next_deadline, Some(event.time), "{KEY_WAITS}");
        self.overlay.keep_frame(self.surface_id, out.frames);
        self.last_layout_overflow = self
            .runtime
            .layout(self.surface_id)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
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
            if self.app.scroll_wrap
                && let Some(tree) = self.runtime.layout(self.surface_id)
            {
                self.app.scroll_y = dialog_scroll_offset_for_button(tree, next_btn);
            }
            self.runtime.mark_view_dirty();
            let redraw = self
                .runtime
                .round(&mut self.app, Input::new(event.time))
                .finish_with(
                    &self.app,
                    LayoutInput::new(renderer.fonts_mut(), 0, tokens)
                        .surface(self.surface_id, dlg_px),
                );
            self.overlay.keep_frame(self.surface_id, redraw.frames);
            self.last_layout_overflow = self
                .runtime
                .layout(self.surface_id)
                .is_none_or(|tree| layout_has_overflow(tree, width, height));
            self.last_focused_button_y_range = self
                .runtime
                .layout(self.surface_id)
                .and_then(|tree| measure_dialog_button_y_range(tree, self.app.focused_button));
            self.overlay.commit_kept(session, renderer)?;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteMsg {
    Edit(TextEdit),
    Nav(CommandId),
}

#[derive(Clone)]
enum PalettePart {
    Scroll(ScrollView),
    Dialog(CommandPalette),
    Query(TextInput),
    List(PaletteList),
    Option(PaletteOption),
    Flex(Flex),
    Label(Label),
}

macro_rules! each_palette {
    ($part:expr, $c:ident => $call:expr) => {
        match $part {
            PalettePart::Scroll($c) => $call,
            PalettePart::Dialog($c) => $call,
            PalettePart::Query($c) => $call,
            PalettePart::List($c) => $call,
            PalettePart::Option($c) => $call,
            PalettePart::Flex($c) => $call,
            PalettePart::Label($c) => $call,
        }
    };
}

impl Control<ShellPaletteApp> for PalettePart {
    type State = ControlState;

    fn kind(&self) -> Kind {
        each_palette!(self, c => Control::<ShellPaletteApp>::kind(c))
    }

    fn bindings(&self) -> &'static [Binding] {
        each_palette!(self, c => Control::<ShellPaletteApp>::bindings(c))
    }

    fn accepts_text_input(&self) -> bool {
        each_palette!(self, c => Control::<ShellPaletteApp>::accepts_text_input(c))
    }

    fn handle(
        &self,
        phase: Phase,
        command: &Command,
        cx: &mut Context<'_, ShellPaletteApp, ControlState>,
    ) -> Handling {
        if let PalettePart::Query(input) = self {
            return input.handle_with(phase, command, cx, PaletteMsg::Edit);
        }
        each_palette!(self, c => Control::<ShellPaletteApp>::handle(c, phase, command, cx))
    }

    fn receives_focused_notifications(&self) -> bool {
        each_palette!(self, c => Control::<ShellPaletteApp>::receives_focused_notifications(c))
    }

    fn focus(&self, holds: bool, cx: &mut Context<'_, ShellPaletteApp, ControlState>) {
        each_palette!(self, c => Control::<ShellPaletteApp>::focus(c, holds, cx));
    }

    fn timer(&self, label: TimerLabel, cx: &mut Context<'_, ShellPaletteApp, ControlState>) {
        each_palette!(self, c => Control::<ShellPaletteApp>::timer(c, label, cx));
    }

    fn isolates_background_commands(&self) -> bool {
        each_palette!(self, c => Control::<ShellPaletteApp>::isolates_background_commands(c))
    }

    fn layout(&self, state: &ControlState) -> Node<'_> {
        each_palette!(self, c => Control::<ShellPaletteApp>::layout(c, state))
    }

    fn scrolled(&self, offset: Fx, state: &mut ControlState) {
        each_palette!(self, c => Control::<ShellPaletteApp>::scrolled(c, offset, state));
    }

    fn scrolled_metrics(&self, offset: Fx, viewport: Fx, range: Fx, state: &mut ControlState) {
        each_palette!(self, c => Control::<ShellPaletteApp>::scrolled_metrics(c, offset, viewport, range, state));
    }

    fn accessibility(&self, state: &ControlState, node: &mut accesskit::Node) {
        each_palette!(self, c => Control::<ShellPaletteApp>::accessibility(c, state, node));
    }

    fn accessibility_text_run(&self, state: &ControlState) -> Option<TextRunA11y> {
        each_palette!(self, c => Control::<ShellPaletteApp>::accessibility_text_run(c, state))
    }

    fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
        each_palette!(self, c => Control::<ShellPaletteApp>::draw(c, cx));
    }
}

struct ShellPaletteApp {
    open: OpenPalette,
    query: TextModel,
    appearance: Appearance,
    locale: Locale,
    viewport_height: u32,
    /// The offset measured by [`reveal_highlighted_option`], which replaces
    /// the estimate until the highlight or the appearance changes.
    measured_scroll: Option<Fx>,
    activate_requested: bool,
    dismissed: bool,
    changed: bool,
}

impl ShellPaletteApp {
    fn set_appearance(&mut self, appearance: Appearance) {
        if self.appearance != appearance {
            self.appearance = appearance;
            self.measured_scroll = None;
        }
    }
}

impl App for ShellPaletteApp {
    type Message = PaletteMsg;
    type Control = PalettePart;
    type Port = NoJobs;

    fn update(&mut self, message: Message<Self>, out: &mut Out<Self>) {
        let time = out.time();
        match message {
            Message::Own(PaletteMsg::Edit(edit)) => {
                if edit.apply(&mut self.query, time) {
                    self.open.set_query(self.query.text());
                    self.measured_scroll = None;
                    self.changed = true;
                }
            }
            Message::Own(PaletteMsg::Nav(cmd)) => match self.open.handle_nav(cmd) {
                PaletteNavOutcome::Moved => {
                    self.measured_scroll = None;
                    self.changed = true;
                }
                PaletteNavOutcome::Activate(_) => {
                    self.activate_requested = true;
                }
                PaletteNavOutcome::Dismissed(_) => {
                    self.dismissed = true;
                }
                PaletteNavOutcome::Unchanged => {}
            },
            _ => {}
        }
    }

    fn view(&self) -> View<PalettePart> {
        let selected = self.open.selected_index();
        let (placeholder, empty_text) = match Catalog::builtin(self.locale) {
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
        let query_input = TextInput::from_model("Command query", &self.query)
            .placeholder(placeholder)
            .focused(true);
        let mut list = View::new(
            Key::new(1),
            PalettePart::List(PaletteList::new("Matching commands")),
        );
        if self.open.matches().is_empty() {
            list.push(View::new(
                Key::new(0),
                PalettePart::Label(Label::new(empty_text).color(ColorToken::TextSecondary)),
            ));
        } else {
            for (idx, matched) in self.open.matches().iter().enumerate() {
                let opt = PaletteOption::from_command_state(&matched.state)
                    .highlighted(selected == Some(idx));
                let title = opt.title_label();
                let shortcut = opt.shortcut_label();
                let inner = match shortcut {
                    Some(sc) => View::new(
                        Key::new(0),
                        PalettePart::Flex(Flex::row().weights([1, 0]).spacing(Space::M)),
                    )
                    .child(View::new(Key::new(0), PalettePart::Label(title)))
                    .child(View::new(Key::new(1), PalettePart::Label(sc))),
                    None => View::new(Key::new(0), PalettePart::Flex(Flex::row().weights([1])))
                        .child(View::new(Key::new(0), PalettePart::Label(title))),
                };
                let inner = match opt.reason_label() {
                    Some(reason) => View::new(Key::new(0), PalettePart::Flex(Flex::column()))
                        .child(inner)
                        .child(View::new(Key::new(1), PalettePart::Label(reason))),
                    None => inner,
                };
                list.push(View::new(Key::new(idx as u64), PalettePart::Option(opt)).child(inner));
            }
        }
        let dialog = View::new(
            Key::new(0),
            PalettePart::Dialog(CommandPalette::new(self.open.model().title())),
        )
        .child(View::new(Key::new(0), PalettePart::Query(query_input)).focused())
        .child(list);
        let scroll_y = self.measured_scroll.unwrap_or_else(|| {
            shell_palette_scroll_offset(&self.open, self.appearance, self.viewport_height)
        });
        View::new(
            Key::new(0),
            PalettePart::Scroll(
                ScrollView::new(Axis::Y, "Command palette scroll").request(scroll_y),
            ),
        )
        .child(dialog)
        .region()
    }

    fn command(&self, command: &Command) -> Option<PaletteMsg> {
        match command.id {
            MENU_PREV | MENU_NEXT | MENU_ACTIVATE | DISMISS_OVERLAY => {
                Some(PaletteMsg::Nav(command.id))
            }
            _ => None,
        }
    }

    fn appearance(&self) -> Appearance {
        self.appearance
    }
}

/// The offset that shows the highlighted option, estimated before there is a
/// layout to measure: each label counts as one line.
fn shell_palette_scroll_offset(open: &OpenPalette, appearance: Appearance, viewport_h: u32) -> Fx {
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
    let reasons = open
        .matches()
        .iter()
        .take(sel.saturating_add(1))
        .filter(|matched| {
            PaletteOption::from_command_state(&matched.state)
                .reason_label()
                .is_some()
        })
        .count();
    let reasons_i32 = i32::try_from(reasons).unwrap_or(0);
    let row_bottom = header_px
        .saturating_add(sel_i32.saturating_add(1).saturating_mul(row_stride))
        .saturating_add(reasons_i32.saturating_mul(small_h))
        .saturating_add(pad_s);
    let vp_i32 = i32::try_from(viewport_h).unwrap_or(i32::MAX);
    let offset_px = row_bottom.saturating_sub(vp_i32).max(0);
    Fx::from_pixels(offset_px).unwrap_or(Fx::ZERO)
}

/// Replaces the estimated offset by a measured one, for the next round, when
/// the latest layout cuts the highlighted option off, as it does below labels
/// that wrap. Returns whether it did.
///
/// It is for the round that follows a change of the highlight and no other, so
/// that an offset the user scrolls to afterwards stays.
fn reveal_highlighted_option(
    runtime: &mut Runtime<ShellPaletteApp>,
    app: &mut ShellPaletteApp,
    surface_id: SurfaceId,
) -> bool {
    let measured = app.open.selected_index().and_then(|selected| {
        let tree = runtime.layout(surface_id)?;
        let idx = nth_descendant_of_kind(tree, "palette-list", "palette-option", selected)?;
        scroll_offset_to_uncover_box(tree, idx)
    });
    if measured.is_none() {
        return false;
    }
    app.measured_scroll = measured;
    runtime.mark_view_dirty();
    // The next round's accessibility update takes the place of this round's,
    // so it has to hold the whole tree.
    runtime.push_failed(surface_id);
    true
}

pub(crate) struct ActiveShellPalette {
    overlay: OverlaySurface,
    surface_id: SurfaceId,
    runtime: Runtime<ShellPaletteApp>,
    app: ShellPaletteApp,
    profile: KeyMapProfile,
    opener_session: Option<u64>,
    stamp: Stamp,
    server_focused: bool,
    server_keys_received: u64,
    last_a11y: Option<TreeUpdate>,
    last_layout_overflow: bool,
}

impl ActiveShellPalette {
    #[allow(
        clippy::too_many_arguments,
        reason = "coordinates privileged overlay creation, palette model capture, and initial render"
    )]
    pub(crate) fn from_overlay<T: ClientTransport>(
        mut overlay: OverlaySurface,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        model: CommandPaletteModel,
        profile: KeyMapProfile,
        appearance: Appearance,
        locale: Locale,
        opener_session: Option<u64>,
        initial_stamp: Stamp,
        server_focused: bool,
    ) -> Result<Self, ShellError> {
        let (width, height) = overlay.size();
        let px = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
        let surface_id = SurfaceId::new(overlay.shell_surface().get());
        let effective = EffectiveGen::from_stamp(initial_stamp, Default::default());
        let open = OpenPalette::open(model, MenuTarget::new(surface_id, None, effective));
        let mut app = ShellPaletteApp {
            open,
            query: TextModel::new(),
            appearance,
            locale,
            viewport_height: height,
            measured_scroll: None,
            activate_requested: false,
            dismissed: false,
            changed: false,
        };
        let mut runtime = Runtime::new();
        runtime.set_keymap_profile(profile);
        let tokens = Tokens::for_appearance(appearance);
        let mut init = Input::new(MonoTime::ZERO);
        init.events.push(Event::FocusIn {
            surface: surface_id,
            stamp: initial_stamp,
        });
        let mut out = runtime.round(&mut app, init).finish_with(
            &app,
            LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(surface_id, px),
        );
        // Each round's frame is kept: the second round has none when the
        // measured offset is the one that the first round drew with.
        overlay.keep_frame(surface_id, std::mem::take(&mut out.frames));
        if reveal_highlighted_option(&mut runtime, &mut app, surface_id) {
            out = runtime
                .round(&mut app, Input::new(MonoTime::ZERO))
                .finish_with(
                    &app,
                    LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(surface_id, px),
                );
            overlay.keep_frame(surface_id, std::mem::take(&mut out.frames));
        }
        let last_layout_overflow = runtime
            .layout(surface_id)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
        if let Some((_, err)) = out.paint_errors.first() {
            let mut retired = Vec::new();
            overlay.destroy(session, &mut retired);
            return Err(ShellError::Render(format!(
                "shell command palette paint failed: {err:?}"
            )));
        }
        let last_a11y = out
            .accessibility
            .into_iter()
            .find(|(s, _)| *s == surface_id)
            .map(|(_, u)| u);
        if let Err(err) = overlay.commit_kept(session, renderer) {
            let mut retired = Vec::new();
            overlay.destroy(session, &mut retired);
            return Err(err);
        }
        Ok(Self {
            overlay,
            surface_id,
            runtime,
            app,
            profile,
            opener_session,
            stamp: initial_stamp,
            server_focused,
            server_keys_received: 0,
            last_a11y,
            last_layout_overflow,
        })
    }

    pub(crate) const fn overlay(&self) -> &OverlaySurface {
        &self.overlay
    }

    pub(crate) const fn open_palette(&self) -> &OpenPalette {
        &self.app.open
    }

    pub(crate) fn query_text(&self) -> &str {
        self.app.open.query()
    }

    pub(crate) const fn profile(&self) -> KeyMapProfile {
        self.profile
    }

    pub(crate) const fn opener_session(&self) -> Option<u64> {
        self.opener_session
    }

    pub(crate) const fn server_focused(&self) -> bool {
        self.server_focused
    }

    pub(crate) const fn server_keys_received(&self) -> u64 {
        self.server_keys_received
    }

    pub(crate) const fn last_layout_overflow(&self) -> bool {
        self.last_layout_overflow
    }

    pub(crate) fn last_accessibility(&self) -> Option<&TreeUpdate> {
        self.last_a11y.as_ref()
    }

    pub(crate) fn on_server_focus<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        appearance: Appearance,
        holds: bool,
        stamp: Stamp,
    ) -> Result<(), ShellError> {
        self.server_focused = holds;
        if holds {
            self.stamp = stamp;
        }
        self.app.set_appearance(appearance);
        let (width, height) = self.overlay.size();
        let px = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
        let tokens = Tokens::for_appearance(appearance);
        let mut inp = Input::new(MonoTime::ZERO);
        inp.events.push(if holds {
            Event::FocusIn {
                surface: self.surface_id,
                stamp,
            }
        } else {
            Event::FocusOut {
                surface: self.surface_id,
                stamp,
            }
        });
        let out = self.runtime.round(&mut self.app, inp).finish_with(
            &self.app,
            LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(self.surface_id, px),
        );
        self.overlay.keep_frame(self.surface_id, out.frames);
        self.last_layout_overflow = self
            .runtime
            .layout(self.surface_id)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
        self.overlay.commit_kept(session, renderer)
    }

    pub(crate) fn sync_focus(&mut self, current_epoch: Epoch, current_focus_gen: u64) -> bool {
        let surface = self.app.open.target().surface;
        let current_gen = EffectiveGen::from_stamp(
            Stamp::new(current_epoch, FocusGen::new(current_focus_gen)),
            Default::default(),
        );
        self.app.open.sync_focus(surface, current_gen)
    }

    pub(crate) fn note_server_key(&mut self) {
        self.server_keys_received = self.server_keys_received.saturating_add(1);
    }

    pub(crate) fn dispatch_key<T: ClientTransport>(
        &mut self,
        session: &mut ClientSession<T>,
        renderer: &mut ShellRenderer,
        appearance: Appearance,
        current_epoch: Epoch,
        current_focus_gen: u64,
        event: KeyEvent,
    ) -> Result<ShellPaletteStep, ShellError> {
        let (width, height) = self.overlay.size();
        let px = PixelSize::new(width, height).ok_or(ShellError::InvalidDimensions)?;
        self.app.set_appearance(appearance);
        self.app.activate_requested = false;
        self.app.dismissed = false;
        self.app.changed = false;
        let tokens = Tokens::for_appearance(appearance);
        let mut inp = Input::new(event.time);
        inp.events.push(Event::Key {
            surface: self.surface_id,
            stamp: self.stamp,
            event,
        });
        let out = self.runtime.round(&mut self.app, inp).finish_with(
            &self.app,
            LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(self.surface_id, px),
        );
        debug_assert_ne!(out.next_deadline, Some(event.time), "{KEY_WAITS}");
        self.overlay.keep_frame(self.surface_id, out.frames);
        self.last_layout_overflow = self
            .runtime
            .layout(self.surface_id)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
        if let Some(update) = out
            .accessibility
            .into_iter()
            .find(|(s, _)| *s == self.surface_id)
            .map(|(_, u)| u)
        {
            self.last_a11y = Some(update);
        }

        if self.app.dismissed {
            return Ok(ShellPaletteStep::Closed);
        }
        if self.app.activate_requested {
            let target_label = self.app.open.selected_state().map(|st| st.label.clone());
            let surface = self.app.open.target().surface;
            let current_gen = EffectiveGen::from_stamp(
                Stamp::new(current_epoch, FocusGen::new(current_focus_gen)),
                Default::default(),
            );
            return match self.app.open.execute_selected(surface, current_gen) {
                Ok((cmd, _)) => Ok(ShellPaletteStep::Executed {
                    command: cmd,
                    target_app: target_label,
                }),
                Err(err) => Ok(ShellPaletteStep::Rejected(err)),
            };
        }

        if self.app.changed {
            reveal_highlighted_option(&mut self.runtime, &mut self.app, self.surface_id);
            self.runtime.mark_view_dirty();
            let redraw = self
                .runtime
                .round(&mut self.app, Input::new(event.time))
                .finish_with(
                    &self.app,
                    LayoutInput::new(renderer.fonts_mut(), 0, tokens).surface(self.surface_id, px),
                );
            self.overlay.keep_frame(self.surface_id, redraw.frames);
            self.last_layout_overflow = self
                .runtime
                .layout(self.surface_id)
                .is_some_and(|tree| layout_has_overflow(tree, width, height));
            if let Some(update) = redraw
                .accessibility
                .into_iter()
                .find(|(s, _)| *s == self.surface_id)
                .map(|(_, u)| u)
            {
                self.last_a11y = Some(update);
            }
        }
        // A key that scrolls has a frame although the application is as before.
        self.overlay.commit_kept(session, renderer)?;
        Ok(ShellPaletteStep::Updated)
    }

    pub(crate) fn destroy<T: ClientTransport>(
        self,
        session: &mut ClientSession<T>,
        retired_buffers: &mut Vec<ObjectId>,
    ) {
        self.overlay.destroy(session, retired_buffers);
    }
}

#[cfg(test)]
mod tests {
    use kosmo_client::{ChannelServerEnd, ChannelTransport};
    use kosmo_sdk::kosmo_types::{HidUsage, KeyAction, KeyMeaning, ModSet, NamedKey};
    use kosmo_sdk::kosmo_ui::{CommandState, FontTier, MENU_OPEN_SUBMENU, MenuModel, UNDO};

    use super::*;

    /// Each font size with the height of a menu row and of a palette option
    /// whose title and reason take one line each, in pixels rounded up: the
    /// padding of 4 or 2 above and below, 1.2 times 16 and 1.2 times 12, both
    /// scaled.
    const ROW_HEIGHTS: [(FontTier, i32, i32); 4] = [
        (FontTier::Standard, 42, 38),
        (FontTier::Large, 50, 46),
        (FontTier::ExtraLarge, 59, 55),
        (FontTier::Double, 76, 72),
    ];

    /// Eight commands in the order of their identifiers. The first, the sixth
    /// and the last are disabled with a reason; the second is enabled again
    /// after it was given one, and the third is disabled without one.
    fn commands(locale: Locale) -> Vec<CommandState> {
        let catalog = Catalog::builtin(locale).expect("built-in catalog");
        let blocked = |name, label: &str, reason| {
            let reason = catalog.format(reason, &[]).expect("reason text");
            CommandState::new(CommandId::new("test", name, false), label).disabled_because(reason)
        };
        vec![
            blocked("1", "First", MessageId::ReasonNoJob),
            blocked("2", "Second", MessageId::ReasonLineEmpty).enabled(true),
            CommandState::new(CommandId::new("test", "3", false), "Third").enabled(false),
            blocked("4", "Fourth", MessageId::ReasonLineEmpty),
            blocked("5", "Fifth", MessageId::ReasonNothingToRedo),
            blocked("6", "Sixth", MessageId::ReasonLineIncomplete),
            blocked("7", "Seventh", MessageId::ReasonNothingToUndo),
            blocked("8", "Eighth", MessageId::ReasonLineIncomplete),
        ]
    }

    /// The commands of [`commands`], all disabled with the longest reason.
    fn long_reasons(locale: Locale) -> Vec<CommandState> {
        let reason = Catalog::builtin(locale)
            .and_then(|catalog| catalog.format(MessageId::ReasonLineIncomplete, &[]))
            .expect("reason text");
        commands(locale)
            .into_iter()
            .map(|state| state.disabled_because(reason.as_str()))
            .collect()
    }

    /// A shell session with a display server that accepts every request.
    struct Stage {
        session: ClientSession<ChannelTransport>,
        manager: ObjectId,
        renderer: ShellRenderer,
        now: u64,
        server: ChannelServerEnd,
    }

    impl Stage {
        fn new() -> Stage {
            let (transport, server, _) =
                crate::tests::mock_shell_transport_with_version(640, 480, 2);
            let mut session = ClientSession::connect(transport, 2, None).expect("connect");
            let manager = session.bind_shell_manager(2, None).expect("shell manager");
            Stage {
                session,
                manager,
                renderer: ShellRenderer::new().expect("renderer"),
                now: 0,
                server,
            }
        }

        fn overlay(&mut self, size: (u32, u32)) -> OverlaySurface {
            OverlaySurface::open(&mut self.session, self.manager, (0, 0), size, None)
                .expect("overlay")
                .0
        }

        fn open_menu(
            &mut self,
            items: Vec<MenuItem>,
            size: (u32, u32),
            appearance: Appearance,
        ) -> ActiveShellMenu {
            let overlay = self.overlay(size);
            ActiveShellMenu::from_overlay(
                overlay,
                &mut self.session,
                &mut self.renderer,
                MenuModel::new("Test menu", items).expect("menu model"),
                KeyMapProfile::Host,
                appearance,
                None,
                Epoch::new(1),
                1,
                false,
            )
            .expect("menu")
        }

        /// Moves the highlight down `rows` times and draws the menu.
        fn step_menu(&mut self, menu: &mut ActiveShellMenu, rows: usize, appearance: Appearance) {
            for _ in 0..rows {
                assert_eq!(menu.handle_nav(MENU_NEXT), MenuNavOutcome::Moved);
            }
            menu.render_and_commit(&mut self.session, &mut self.renderer, appearance)
                .expect("draw menu");
        }

        fn open_palette(
            &mut self,
            commands: Vec<CommandState>,
            size: (u32, u32),
            appearance: Appearance,
        ) -> ActiveShellPalette {
            let overlay = self.overlay(size);
            ActiveShellPalette::from_overlay(
                overlay,
                &mut self.session,
                &mut self.renderer,
                CommandPaletteModel::new("Test palette", commands),
                KeyMapProfile::Host,
                appearance,
                Locale::En,
                None,
                Stamp::new(Epoch::new(1), FocusGen::new(1)),
                false,
            )
            .expect("palette")
        }

        fn press(&mut self, palette: &mut ActiveShellPalette, key: NamedKey) -> ShellPaletteStep {
            self.now += 1_000_000;
            let event = KeyEvent {
                usage: HidUsage::new(0x07, 0x51),
                meaning: KeyMeaning::Named(key),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(self.now),
                synthetic: false,
            };
            let appearance = palette.app.appearance;
            palette
                .dispatch_key(
                    &mut self.session,
                    &mut self.renderer,
                    appearance,
                    Epoch::new(1),
                    1,
                    event,
                )
                .expect("key")
        }
    }

    impl Stage {
        /// The pixels that the latest commit of `palette` shows. The server
        /// gives their buffer back first.
        fn committed(&mut self, palette: &ActiveShellPalette) -> Vec<u8> {
            let overlay = &palette.overlay;
            let seq = overlay.last_commit_seq().expect("a commit");
            let buffer = overlay.buffers[(overlay.next_buf + 1) % overlay.buffers.len()];
            let mut released = [0_u8; 16];
            released[0..4].copy_from_slice(&buffer.get().to_le_bytes());
            released[6..8].copy_from_slice(&16_u16.to_le_bytes());
            released[8..16].copy_from_slice(&seq.to_le_bytes());
            self.server.post(&released).expect("post Buffer.Released");
            self.session.drain_events().expect("events");
            let pixels = self.session.buffer_pixels_mut(buffer);
            pixels.expect("a free buffer").to_vec()
        }

        /// The pixels of a whole redraw of what `palette` shows now.
        fn redrawn(&mut self, palette: &mut ActiveShellPalette) -> Vec<u8> {
            let (width, height) = palette.overlay.size();
            let px = PixelSize::new(width, height).expect("palette size");
            let tokens = Tokens::for_appearance(palette.app.appearance);
            // Another number of the font set has the surface drawn whole.
            let out = palette
                .runtime
                .round(&mut palette.app, Input::new(MonoTime::ZERO))
                .finish_with(
                    &palette.app,
                    LayoutInput::new(self.renderer.fonts_mut(), 1, tokens)
                        .surface(palette.surface_id, px),
                );
            let [(_, list, _)] = out.frames.as_slice() else {
                panic!("one frame, not {}", out.frames.len());
            };
            let mut pixels = vec![0_u8; (width * height * 4) as usize];
            self.renderer
                .rasterize_list(width, height, list, &mut pixels)
                .expect("the redraw");
            pixels
        }
    }

    /// The first and the last row of pixels of the highlighted option, the
    /// last one excluded.
    fn highlighted_option(palette: &ActiveShellPalette) -> (i32, i32) {
        let tree = palette
            .runtime
            .layout(palette.surface_id)
            .expect("palette layout");
        let idx = tree
            .boxes()
            .iter()
            .position(|laid| {
                matches!(
                    palette.runtime.tree().control(laid.widget),
                    Some(PalettePart::Option(option)) if option.is_highlighted()
                )
            })
            .expect("highlighted option");
        let (_, top, _, bottom) = box_surface_px_rect(tree, idx).expect("option rectangle");
        (top, bottom)
    }

    /// The controls of `view` as text: a label as its text, any other control
    /// as its kind, with its children in parentheses.
    fn outline<C>(view: &View<C>, name: &impl Fn(&C) -> String) -> String {
        let own = name(view.control());
        if view.children().is_empty() {
            return own;
        }
        let children: Vec<String> = view
            .children()
            .iter()
            .map(|child| outline(child, name))
            .collect();
        format!("{own}({})", children.join(", "))
    }

    /// One command in each of the four states a row can be in, with a
    /// shortcut, and the outline of what stands inside its row.
    fn rows_and_outlines() -> Vec<(CommandState, &'static str)> {
        let undo = || CommandState::new(UNDO, "Undo").shortcut(Some("Z".to_owned()));
        vec![
            (undo(), r#"flex("Undo", "Z")"#),
            (undo().enabled(false), r#"flex("Undo", "Z")"#),
            (
                undo().disabled_because("Nothing to undo"),
                r#"flex(flex("Undo", "Z"), "Nothing to undo")"#,
            ),
            (
                undo().disabled_because("Nothing to undo").enabled(true),
                r#"flex("Undo", "Z")"#,
            ),
        ]
    }

    #[test]
    fn menu_row_puts_the_reason_of_a_disabled_command_under_an_otherwise_unchanged_row() {
        let name = |part: &OverlayPart| match part {
            OverlayPart::Label(label) => format!("{:?}", label.text()),
            other => Control::<ShellMenuApp>::kind(other).name().to_owned(),
        };
        for (state, inside) in rows_and_outlines() {
            let row = overlay_menu_row(0, MenuRow::from_command_state(&state));
            assert_eq!(outline(&row, &name), format!("menu-row({inside})"));
        }
        let trigger = overlay_menu_row(0, MenuRow::submenu_trigger("More", false));
        assert_eq!(outline(&trigger, &name), r#"menu-row(flex("More", ">"))"#);
    }

    #[test]
    fn palette_puts_the_reason_of_a_disabled_command_under_an_otherwise_unchanged_option() {
        let name = |part: &PalettePart| match part {
            PalettePart::Label(label) => format!("{:?}", label.text()),
            other => Control::<ShellPaletteApp>::kind(other).name().to_owned(),
        };
        let mut stage = Stage::new();
        for (state, inside) in rows_and_outlines() {
            let mut palette =
                stage.open_palette(vec![state.clone()], (480, 160), Appearance::STANDARD);
            assert_eq!(
                outline(&palette.app.view(), &name),
                format!(
                    "scroll(command-palette(text-input, palette-list(palette-option({inside}))))"
                )
            );
            let step = stage.press(&mut palette, NamedKey::EXECUTE);
            if state.enabled {
                assert!(matches!(step, ShellPaletteStep::Executed { .. }));
            } else {
                assert_eq!(
                    step,
                    ShellPaletteStep::Rejected(MenuExecError::Disabled(state.id))
                );
            }
        }
    }

    #[test]
    fn menu_shows_the_whole_highlighted_row_with_its_reason_at_every_font_size() {
        let mut stage = Stage::new();
        for locale in [Locale::En, Locale::De] {
            for (tier, height, _) in ROW_HEIGHTS {
                let appearance = Appearance::STANDARD.font_tier(tier);
                let actions = commands(locale).into_iter().map(MenuItem::action);
                let mut items: Vec<MenuItem> = actions.collect();
                items.insert(3, MenuItem::Separator);
                let mut menu = stage.open_menu(items, (480, 160), appearance);
                for (rows, label) in [(0, "First"), (5, "Sixth"), (2, "Eighth")] {
                    stage.step_menu(&mut menu, rows, appearance);
                    let selected = menu.open_menu().selected_state().expect("command");
                    assert_eq!(selected.label, label);
                    let (top, bottom) = menu.last_selected_y_range().expect("row");
                    assert!(
                        top >= 0 && bottom <= 160,
                        "{label} in {locale:?} at {tier:?} covers {top}..{bottom} of 0..160"
                    );
                    assert!(
                        (height..=height + 1).contains(&(bottom - top)),
                        "{label} in {locale:?} at {tier:?} covers {top}..{bottom}, not {height}"
                    );
                    assert!(!menu.last_layout_overflow());
                }
            }
        }
    }

    #[test]
    fn submenu_shows_the_whole_highlighted_row_where_its_reason_wraps() {
        let mut stage = Stage::new();
        // The pane of the submenu leaves 160 pixels for the text of a row, so
        // the reason takes two lines at the first size and three at the other.
        for (tier, height) in [(FontTier::Standard, 56), (FontTier::Double, 133)] {
            let appearance = Appearance::STANDARD.font_tier(tier);
            let children = long_reasons(Locale::De)
                .into_iter()
                .map(MenuItem::action)
                .collect();
            let items = vec![MenuItem::submenu("More", true, children)];
            let mut menu = stage.open_menu(items, (360, 180), appearance);
            assert_eq!(
                menu.handle_nav(MENU_OPEN_SUBMENU),
                MenuNavOutcome::SubmenuOpened(0)
            );
            for (rows, label) in [(0, "First"), (5, "Sixth"), (2, "Eighth")] {
                stage.step_menu(&mut menu, rows, appearance);
                let selected = menu.open_menu().selected_state().expect("command");
                assert_eq!(selected.label, label);
                let (top, bottom) = menu.last_selected_y_range().expect("row");
                assert!(
                    top >= 0 && bottom <= 180,
                    "{label} at {tier:?} covers {top}..{bottom} of 0..180"
                );
                // Whole pixels add up to two to a height with a fraction.
                assert!(
                    (height..=height + 2).contains(&(bottom - top)),
                    "{label} at {tier:?} covers {top}..{bottom}, not {height}"
                );
            }
        }
    }

    #[test]
    fn palette_shows_the_whole_highlighted_option_with_its_reason_at_every_font_size() {
        let mut stage = Stage::new();
        for locale in [Locale::En, Locale::De] {
            for (tier, _, height) in ROW_HEIGHTS {
                let appearance = Appearance::STANDARD.font_tier(tier);
                let mut palette = stage.open_palette(commands(locale), (480, 160), appearance);
                for (presses, label) in [(0, "First"), (5, "Sixth"), (2, "Eighth")] {
                    for _ in 0..presses {
                        stage.press(&mut palette, NamedKey::DOWN);
                    }
                    let selected = palette.open_palette().selected_state().expect("command");
                    assert_eq!(selected.label, label);
                    let (top, bottom) = highlighted_option(&palette);
                    assert!(
                        top >= 0 && bottom <= 160,
                        "{label} in {locale:?} at {tier:?} covers {top}..{bottom} of 0..160"
                    );
                    assert!(
                        (height..=height + 1).contains(&(bottom - top)),
                        "{label} in {locale:?} at {tier:?} covers {top}..{bottom}, not {height}"
                    );
                    assert!(!palette.last_layout_overflow());
                    // Without a label that wraps, the estimate suffices.
                    assert_eq!(palette.app.measured_scroll, None);
                }
            }
        }
    }

    #[test]
    fn palette_measures_the_offset_where_a_reason_wraps() {
        let mut stage = Stage::new();
        for tier in [FontTier::Standard, FontTier::Double] {
            let appearance = Appearance::STANDARD.font_tier(tier);
            let mut palette = stage.open_palette(long_reasons(Locale::De), (200, 160), appearance);
            for (presses, label) in [(0, "First"), (5, "Sixth"), (2, "Eighth")] {
                for _ in 0..presses {
                    stage.press(&mut palette, NamedKey::DOWN);
                }
                let selected = palette.open_palette().selected_state().expect("command");
                assert_eq!(selected.label, label);
                let (top, bottom) = highlighted_option(&palette);
                assert!(
                    top >= 0 && bottom <= 160,
                    "{label} at {tier:?} covers {top}..{bottom} of 0..160"
                );
                let update = palette.last_accessibility().expect("accessibility update");
                assert!(
                    update.tree.is_some(),
                    "the update for {label} at {tier:?} does not hold the whole tree"
                );
            }
        }

        // An option of 129 pixels in an overlay of 120 shows from its top.
        let mut palette = stage.open_palette(
            long_reasons(Locale::De),
            (200, 120),
            Appearance::STANDARD.font_tier(FontTier::Double),
        );
        let assert_from_the_top = |palette: &ActiveShellPalette| {
            let (top, bottom) = highlighted_option(palette);
            assert_eq!(top, 0);
            assert!(bottom > 120, "the option ends at {bottom}");
        };
        assert_from_the_top(&palette);
        for key in [NamedKey::DOWN, NamedKey::DOWN, NamedKey::UP] {
            stage.press(&mut palette, key);
            assert_from_the_top(&palette);
        }
    }

    #[test]
    fn palette_opens_with_the_picture_of_its_last_round() {
        let appearance = Appearance::STANDARD.font_tier(FontTier::Double);
        let mut stage = Stage::new();
        // The estimate cuts the option off, and the second round scrolls to it.
        let mut palette = stage.open_palette(long_reasons(Locale::De), (200, 120), appearance);
        let estimate = |height| shell_palette_scroll_offset(&palette.app.open, appearance, height);
        let top = palette.app.measured_scroll.expect("a measured offset");
        assert!(estimate(120) < top);
        // The estimate of an overlay of this height is already the measured
        // offset, so that its second round changes nothing and has no frame.
        let height = (estimate(0).units() - top.units()) / fx_unit();
        let height = u32::try_from(height).expect("a height");
        assert_eq!(estimate(height), top);
        assert!(stage.committed(&palette) == stage.redrawn(&mut palette));

        let mut palette = stage.open_palette(long_reasons(Locale::De), (200, height), appearance);
        assert_eq!(palette.app.measured_scroll, Some(top));
        assert!(stage.committed(&palette) == stage.redrawn(&mut palette));
    }

    #[test]
    fn palette_keeps_an_offset_scrolled_to_by_hand_until_the_highlight_moves() {
        let mut stage = Stage::new();
        let mut palette =
            stage.open_palette(commands(Locale::En), (480, 160), Appearance::STANDARD);
        let hidden = |(top, bottom): (i32, i32)| bottom <= 0 || top >= 160;
        let shown = |(top, bottom): (i32, i32)| top >= 0 && bottom <= 160;

        // The estimate is zero for the first two options, so the scroll view
        // keeps the offset that it was scrolled to, and only a measured one
        // brings the second option back.
        stage.press(&mut palette, NamedKey::PAGE_DOWN);
        assert!(hidden(highlighted_option(&palette)));
        stage.press(&mut palette, NamedKey::DOWN);
        assert!(shown(highlighted_option(&palette)));

        for _ in 0..4 {
            stage.press(&mut palette, NamedKey::DOWN);
        }
        assert!(shown(highlighted_option(&palette)));
        stage.press(&mut palette, NamedKey::PAGE_UP);
        assert!(hidden(highlighted_option(&palette)));
        stage.press(&mut palette, NamedKey::DOWN);
        assert!(shown(highlighted_option(&palette)));
    }

    #[test]
    fn palette_commits_the_picture_that_a_page_key_scrolls_to() {
        let mut stage = Stage::new();
        let mut palette =
            stage.open_palette(commands(Locale::En), (480, 160), Appearance::STANDARD);
        let opened = stage.committed(&palette);
        stage.press(&mut palette, NamedKey::PAGE_DOWN);
        let scrolled = stage.committed(&palette);
        assert!(scrolled != opened);
        stage.press(&mut palette, NamedKey::PAGE_UP);
        assert!(stage.committed(&palette) == opened);

        // At the top the key changes nothing, so there is nothing to commit.
        let last = palette.overlay.last_commit_seq();
        stage.press(&mut palette, NamedKey::PAGE_UP);
        assert_eq!(palette.overlay.last_commit_seq(), last);

        stage.press(&mut palette, NamedKey::PAGE_DOWN);
        assert!(stage.committed(&palette) == scrolled);
        assert!(stage.redrawn(&mut palette) == scrolled);
    }

    #[test]
    fn palette_estimate_adds_a_line_for_each_reason_down_to_the_highlight() {
        let sixth_of = |commands: Vec<CommandState>| {
            let effective = EffectiveGen::from_stamp(
                Stamp::new(Epoch::new(1), FocusGen::new(1)),
                Default::default(),
            );
            let mut open = OpenPalette::open(
                CommandPaletteModel::new("Test palette", commands),
                MenuTarget::new(SurfaceId::new(1), None, effective),
            );
            for _ in 0..5 {
                assert_eq!(open.handle_nav(MENU_NEXT), PaletteNavOutcome::Moved);
            }
            open
        };
        let with_reasons = sixth_of(commands(Locale::En));
        let without = sixth_of(
            commands(Locale::En)
                .into_iter()
                .map(|state| state.enabled(true))
                .collect(),
        );
        // 51 pixels to the first option, 26 for each option and 4 below, less
        // the 160 of the overlay; at the double size 84, 45 and 4. A reason
        // adds 15 or 29, and four of the first six commands have one.
        for (tier, plain, reasons) in [(FontTier::Standard, 51, 111), (FontTier::Double, 198, 314)]
        {
            let appearance = Appearance::STANDARD.font_tier(tier);
            let offset = |open: &OpenPalette| shell_palette_scroll_offset(open, appearance, 160);
            assert_eq!(Some(offset(&without)), Fx::from_pixels(plain));
            assert_eq!(Some(offset(&with_reasons)), Fx::from_pixels(reasons));
        }
    }
}
