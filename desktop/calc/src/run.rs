//! The calculator on the headless backend: the backend with its resources,
//! the main surface and the rounds that run it until it is idle.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_client::ClientTransport;
use kosmo_sdk::kosmo_controls::PaletteList;
use kosmo_sdk::kosmo_jobs::JobBackend;
use kosmo_sdk::kosmo_math_controls::MathView;
use kosmo_sdk::kosmo_platform::{
    PixelSize, Platform, PlatformCaps, PlatformError, ResourceId, SurfaceId, SurfaceRequest,
    SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_scratchpad::GroupId;
use kosmo_sdk::kosmo_text::{MATH_BYTES, MATH_FILE, MONO_BYTES, MONO_FILE, SANS_BYTES, SANS_FILE};
use kosmo_sdk::kosmo_types::{DamageRect, Fx, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::{
    AnimationId, AnimationSpec, Appearance, ExitReason, ExitStatus, FocusManager, FocusNode,
    FocusTree, FontTier, Key, LayoutTree, ListPlace, MenuItem, MenuModel, MenuTarget, PageId,
    PasteError, RegionId, RoundEnd, ScopeId, Shell, ShellError, SurfaceManager, Tree, WidgetId,
};

use crate::app::{Calculator, ClipboardTarget, MenuHeights};
use crate::history::FocusPlace;
use crate::part::Part;
use crate::port::Jobs;

/// Read-only clipboard offer query backed by platform backends and test
/// wrappers so [`step_aux_surfaces`] can keep `PASTE` enablement synchronized
/// with live clipboard availability without issuing unauthorized background
/// reads or modifying `kosmo-platform`.
pub trait ClipboardOfferSource {
    /// Currently advertised clipboard media types (empty when no snapshot is
    /// available or before focus disclosure).
    fn clipboard_offer_types(&self) -> &[String];
}

impl<T: ClientTransport> ClipboardOfferSource for DisplayBackend<T> {
    fn clipboard_offer_types(&self) -> &[String] {
        DisplayBackend::clipboard_offer_types(self)
    }
}

impl ClipboardOfferSource for HeadlessBackend {
    fn clipboard_offer_types(&self) -> &[String] {
        HeadlessBackend::clipboard_offer_types(self)
    }
}

/// The width of the calculator's main surface in pixels.
pub const SURFACE_WIDTH: u32 = 480;

/// The height of the calculator's main surface in pixels.
pub const SURFACE_HEIGHT: u32 = 200;

/// The pixel format of the buffer of the calculator's main surface.
pub const SURFACE_FORMAT: PixelFormat = PixelFormat::Xrgb8888;

/// The most rounds that [`run_to_idle`] runs: 65,536, as many as the
/// script runner of `kosmo-testkit` runs for one line of a script.
pub const MAX_ROUNDS: usize = 65_536;

/// The resources of a backend for the calculator: the bytes of the three
/// fonts of `kosmo-text`, which its constants embed, named by their files
/// in its asset manifest, as the shell fetches them before its first round.
pub fn resources() -> BTreeMap<ResourceId, Vec<u8>> {
    BTreeMap::from([
        (ResourceId::new(SANS_FILE), SANS_BYTES.to_vec()),
        (ResourceId::new(MONO_FILE), MONO_BYTES.to_vec()),
        (ResourceId::new(MATH_FILE), MATH_BYTES.to_vec()),
    ])
}

/// A headless backend for the calculator: an output of the size of the
/// main surface, the pixel format [`SURFACE_FORMAT`] and the
/// [`resources`]. `None` only if the size were not a valid pixel size.
pub fn headless_backend() -> Option<HeadlessBackend> {
    let output = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?;
    let caps = PlatformCaps::new(vec![SURFACE_FORMAT], output);
    Some(HeadlessBackend::new(caps, resources()))
}

/// The request of the calculator's main surface: the role `Main`, the
/// size [`SURFACE_WIDTH`] by [`SURFACE_HEIGHT`] and the format
/// [`SURFACE_FORMAT`]. `None` only if the size were not a valid pixel size.
pub fn main_surface() -> Option<SurfaceRequest> {
    Some(SurfaceRequest {
        role: SurfaceRole::Main,
        size: PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT)?,
        format: SURFACE_FORMAT,
    })
}

/// Why [`run_to_idle`] stopped before the calculator was idle.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotIdle {
    /// A round failed with this error.
    Failed(ShellError),
    /// The calculator was not idle after [`MAX_ROUNDS`] rounds.
    TooManyRounds,
}

impl fmt::Display for NotIdle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotIdle::Failed(error) => write!(f, "a round failed: {error}"),
            NotIdle::TooManyRounds => {
                write!(f, "the calculator was not idle after {MAX_ROUNDS} rounds")
            }
        }
    }
}

impl Error for NotIdle {}

/// Default logical dimensions `(width, height)` in pixels for the calculator's
/// context menu popup surface on the standalone 480×200 calculator output at the
/// standard font tier (wide enough for the side-by-side `Operation` submenu and
/// tall enough to sit below the 16 px anchor while showing `Evaluate` through
/// `Clear Line` unclipped when none of them says why it is disabled).
pub const DEFAULT_POPUP_SIZE: (u32, u32) = (320, 184);

/// Default logical dimensions `(width, height)` in pixels for the calculator's
/// command palette popup surface.
pub const DEFAULT_PALETTE_SIZE: (u32, u32) = (360, 260);

/// Default logical dimensions `(width, height)` in pixels for the calculator's
/// modal Clear Input dialog surface.
pub const DEFAULT_DIALOG_SIZE: (u32, u32) = (360, 120);

/// Computes the preferred logical `(width, height)` for the calculator's
/// command palette popup bounded cleanly to `bounds` and scaled by `appearance`
/// so labels and shortcuts stay readable without overflowing at larger tiers.
pub fn preferred_palette_size(appearance: Appearance, bounds: PixelSize) -> (u32, u32) {
    let scale_pct = match appearance.font_tier {
        FontTier::Standard => 100u32,
        FontTier::Large => 115,
        FontTier::ExtraLarge => 130,
        FontTier::Double => 150,
    };
    let desired_w = DEFAULT_PALETTE_SIZE.0.saturating_mul(scale_pct) / 100;
    let desired_h = DEFAULT_PALETTE_SIZE.1.saturating_mul(scale_pct) / 100;
    let max_w = bounds.width().saturating_sub(16).max(1).min(bounds.width());
    let max_h = bounds
        .height()
        .saturating_sub(16)
        .max(1)
        .min(bounds.height());
    (desired_w.min(max_w).max(1), desired_h.min(max_h).max(1))
}

/// `width` at the font tier of `appearance`, which scales it as it does the
/// texts.
fn at_font_tier(width: u32, appearance: Appearance) -> u32 {
    width * u32::from(appearance.font_tier.percent()) / 100
}

/// The logical width that the context menu with its `Operation` submenu asks
/// for, in which the submenu opens beside the menu. In a narrower popup, as on
/// an output that is not as wide, it opens below it.
pub fn menu_popup_width(appearance: Appearance) -> u32 {
    at_font_tier(DEFAULT_POPUP_SIZE.0, appearance)
}

/// Computes the preferred logical `(width, height)` for a calculator context
/// menu `model`, with the lines below the titles of its rows, a long shortcut and
/// the reason of a disabled entry, at the font tier of `appearance`, which scales
/// the width as it does the texts. It is bounded cleanly to the parent surface (or
/// output) `bounds`, reserving 16 px for the popup anchor so the server never
/// clamps the popup smaller than its allocated buffer while allowing larger
/// surfaces to show the full menu without scrolling.
pub fn preferred_popup_size(
    model: &MenuModel,
    appearance: Appearance,
    bounds: PixelSize,
) -> (u32, u32) {
    let has_submenu = model
        .items()
        .iter()
        .any(|item| matches!(item, MenuItem::Submenu { .. }));
    let desired_w = if has_submenu {
        menu_popup_width(appearance)
    } else {
        at_font_tier(240, appearance)
    };
    let heights = MenuHeights::new(appearance);
    let mut desired_h = heights
        .header
        .saturating_add(heights.footer)
        .saturating_add(1);
    for item in model.items() {
        desired_h = desired_h.saturating_add(heights.item(item));
    }
    let max_h = bounds
        .height()
        .saturating_sub(16)
        .max(1)
        .min(bounds.height());
    let w = desired_w.min(bounds.width()).max(1);
    let h = desired_h.min(max_h).max(1);
    (w, h)
}

/// Production auxiliary surface driver coordinating the calculator's context
/// menu (`Popup`), command palette (`Popup`), and modal `"Clear Input"`
/// (`Dialog`) surfaces across [`run_to_idle`], [`step_animated_round`],
/// [`run_animated`], and display server clients.
#[derive(Debug)]
pub struct CalcAuxSurfaces {
    surface_manager: SurfaceManager,
    registered_main: Option<SurfaceId>,
    popup_surface: Option<SurfaceId>,
    palette_surface: Option<SurfaceId>,
    panel_surface: Option<SurfaceId>,
    dialog_surface: Option<SurfaceId>,
    dialog_buttons: Option<(WidgetId, WidgetId)>,
    focus_places: Option<FocusPlaces>,
    popup_size_override: Option<(u32, u32)>,
    palette_size_override: Option<(u32, u32)>,
    dialog_size: (u32, u32),
}

impl CalcAuxSurfaces {
    /// Creates an auxiliary surface driver for an output of `output_size`.
    pub fn new(output_size: PixelSize) -> Self {
        Self {
            surface_manager: SurfaceManager::new(output_size),
            registered_main: None,
            popup_surface: None,
            palette_surface: None,
            panel_surface: None,
            dialog_surface: None,
            dialog_buttons: None,
            focus_places: None,
            popup_size_override: None,
            palette_size_override: None,
            dialog_size: DEFAULT_DIALOG_SIZE,
        }
    }

    /// Overrides the pixel size requested when opening a context menu popup.
    pub fn set_popup_size(&mut self, width: u32, height: u32) {
        self.popup_size_override = Some((width, height));
    }

    /// Overrides the pixel size requested when opening the popup of a command
    /// palette or of a panel of templates or functions.
    pub fn set_palette_size(&mut self, width: u32, height: u32) {
        self.palette_size_override = Some((width, height));
    }

    /// Overrides the pixel size requested when opening a modal application dialog.
    pub fn set_dialog_size(&mut self, width: u32, height: u32) {
        self.dialog_size = (width, height);
    }

    /// Currently active context menu popup surface, if any.
    pub const fn popup_surface(&self) -> Option<SurfaceId> {
        self.popup_surface
    }

    /// Currently active command palette popup surface, if any.
    pub const fn palette_surface(&self) -> Option<SurfaceId> {
        self.palette_surface
    }

    /// The popup surface of the open panel of templates or functions, if any.
    pub const fn panel_surface(&self) -> Option<SurfaceId> {
        self.panel_surface
    }

    /// Currently active modal application dialog surface, if any.
    pub const fn dialog_surface(&self) -> Option<SurfaceId> {
        self.dialog_surface
    }

    /// The surface with an open query: that of the palette or of the panel.
    fn query_surface(&self) -> Option<SurfaceId> {
        self.palette_surface.or(self.panel_surface)
    }

    /// Registers `main` in the internal [`SurfaceManager`] if not already tracked.
    pub fn register_main(&mut self, main: SurfaceId) {
        if self.registered_main != Some(main) {
            if let Some(prev) = self.registered_main.take() {
                let _ = self.surface_manager.on_surface_lost(prev);
            }
            let out = self.surface_manager.output();
            let _ = self.surface_manager.track_created(
                main,
                SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: out,
                    format: SURFACE_FORMAT,
                },
                None,
            );
            self.registered_main = Some(main);
        }
    }

    /// Destroys any live auxiliary popup or dialog surfaces before shutdown.
    pub fn destroy_all<B: JobBackend, P: Platform>(
        &mut self,
        shell: &mut Shell<Calculator<B>>,
        platform: &mut P,
    ) {
        if let Some(popup_id) = self.popup_surface.take() {
            let _ = self
                .surface_manager
                .destroy_surface(platform, shell.runtime_mut(), popup_id);
            shell.forget_surface(popup_id);
        }
        if let Some(palette_id) = self.palette_surface.take() {
            let _ = self
                .surface_manager
                .destroy_surface(platform, shell.runtime_mut(), palette_id);
            shell.forget_surface(palette_id);
        }
        if let Some(panel_id) = self.panel_surface.take() {
            let _ = self
                .surface_manager
                .destroy_surface(platform, shell.runtime_mut(), panel_id);
            shell.forget_surface(panel_id);
        }
        if let Some(dlg_id) = self.dialog_surface.take() {
            let _ = self
                .surface_manager
                .destroy_surface(platform, shell.runtime_mut(), dlg_id);
            shell.forget_surface(dlg_id);
        }
        self.dialog_buttons = None;
    }
}

/// Synchronizes the calculator's auxiliary `Popup` (context menu / submenu)
/// and modal `Dialog` (`"Clear Input"`) surfaces for one completed round `end`.
///
/// Handles:
/// - `PlatformEvent::SurfaceLost` teardown (preventing permanent menu/dialog
///   lockout when a popup, dialog, or main surface is invalidated);
/// - `PlatformEvent::SurfaceClosed` teardown (such as server `PopupDismissed`);
/// - main-surface `EffectiveGen` freshness checks via [`Calculator::sync_focus`];
/// - opening and destroying context menu `Popup` surfaces (`OPEN_CONTEXT_MENU`);
/// - opening and destroying the popup of a panel of templates or functions;
/// - opening, modal focus-tree attaching, button focus-ring syncing, and
///   destroying modal `"Clear Input"` `Dialog` surfaces (`CLEAR_LINE`);
/// - moving the focus of the main surface to the result, to the selected entry of
///   the history or back to the input line;
/// - scrolling an open menu or palette, once for each selection, when the
///   layout does not show the whole selected row.
///
/// Returns `true` when any auxiliary surface state changed or the focus of the main
/// surface moved, and another round should be driven to render or settle it.
pub fn step_aux_surfaces<B: JobBackend, P: Platform + ClipboardOfferSource>(
    aux: &mut CalcAuxSurfaces,
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
    main_surface: SurfaceId,
    end: &RoundEnd,
) -> bool {
    aux.surface_manager.set_output(platform.caps().output());
    aux.register_main(main_surface);
    let mut progress = false;

    // 1. Handle `SurfaceLost` on main or auxiliary surfaces without issuing
    //    wire destroys on already-invalidated handles.
    for &(lost, _) in &end.lost_surfaces {
        if lost == main_surface {
            let _ = aux.surface_manager.on_surface_lost(main_surface);
            if let Some(popup_id) = aux.popup_surface.take() {
                shell.forget_surface(popup_id);
            }
            if let Some(palette_id) = aux.palette_surface.take() {
                shell.forget_surface(palette_id);
            }
            if let Some(panel_id) = aux.panel_surface.take() {
                shell.forget_surface(panel_id);
            }
            if let Some(dlg_id) = aux.dialog_surface.take() {
                shell.forget_surface(dlg_id);
            }
            aux.dialog_buttons = None;
            aux.focus_places = None;
            aux.registered_main = None;
            shell.app_mut().clear_all_aux_on_main_lost();
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.popup_surface == Some(lost) {
            let _ = aux.surface_manager.on_surface_lost(lost);
            shell.forget_surface(lost);
            let _ = shell.app_mut().clear_lost_surface(lost);
            aux.popup_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.palette_surface == Some(lost) {
            let _ = aux.surface_manager.on_surface_lost(lost);
            shell.forget_surface(lost);
            let _ = shell.app_mut().clear_lost_surface(lost);
            aux.palette_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.panel_surface == Some(lost) {
            let _ = aux.surface_manager.on_surface_lost(lost);
            shell.forget_surface(lost);
            let _ = shell.app_mut().clear_lost_surface(lost);
            aux.panel_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.dialog_surface == Some(lost) {
            let _ = aux.surface_manager.on_surface_lost(lost);
            shell.forget_surface(lost);
            let _ = shell.app_mut().clear_lost_surface(lost);
            aux.dialog_surface = None;
            aux.dialog_buttons = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // 2. Detect server-dismissed or closed auxiliary surfaces (`SurfaceClosed`).
    for &closed in &end.closed_surfaces {
        if aux.popup_surface == Some(closed) {
            let _ = aux.surface_manager.on_surface_closed(closed);
            shell.forget_surface(closed);
            shell.app_mut().close_context_menu();
            if shell.app().pending_menu_close_request() == Some(closed) {
                let _ = shell.app_mut().take_menu_close_request();
            }
            aux.popup_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.palette_surface == Some(closed) {
            let _ = aux.surface_manager.on_surface_closed(closed);
            shell.forget_surface(closed);
            shell.app_mut().close_command_palette();
            if shell.app().pending_palette_close_request() == Some(closed) {
                let _ = shell.app_mut().take_palette_close_request();
            }
            aux.palette_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.panel_surface == Some(closed) {
            let _ = aux.surface_manager.on_surface_closed(closed);
            shell.forget_surface(closed);
            shell.app_mut().close_panel();
            let _ = shell.app_mut().take_panel_close_request(closed);
            aux.panel_surface = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        } else if aux.dialog_surface == Some(closed) {
            let _ = aux.surface_manager.on_surface_closed(closed);
            shell.forget_surface(closed);
            shell.app_mut().close_dialog();
            if shell.app().pending_dialog_close_request() == Some(closed) {
                let _ = shell.app_mut().take_dialog_close_request();
            }
            aux.dialog_surface = None;
            aux.dialog_buttons = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // 3. Synchronize main-surface `EffectiveGen` whenever main holds focus so
    //    any stale open context menu is invalidated immediately.
    if let Some((eff, holds)) = shell.runtime().effective_gen(main_surface)
        && holds
        && shell.app_mut().sync_focus(main_surface, eff)
    {
        progress = true;
    }

    // 3b. Synchronize live clipboard offer metadata and execute any pending
    //     Copy/Cut/Paste against `ClipboardPort` on the active focused surface
    //     (that of the open query when a palette or a panel holds the focus, else
    //     `main_surface`).
    let _ = shell
        .app_mut()
        .sync_clipboard_offer(platform.clipboard_offer_types());

    if let Some(write_req) = shell.app_mut().take_clipboard_write_request()
        && shell.app_mut().validate_clipboard_write(&write_req).is_ok()
    {
        let target_surface = match write_req.target {
            ClipboardTarget::PaletteQuery => aux.query_surface().unwrap_or(main_surface),
            _ => main_surface,
        };
        let res = platform.set_clipboard(target_surface, write_req.snapshot);
        let is_taken = res.is_ok();
        let mut is_changed = shell.app_mut().commit_clipboard_write(
            write_req.target,
            write_req.guard,
            res,
            write_req.cut_on_success,
            write_req.time,
        );
        if let ClipboardTarget::HistoryEntry(id) = write_req.target
            && is_taken
        {
            let laid = shortened_lines(shell, main_surface, id);
            is_changed |= shell.app_mut().history_entry_was_copied(id, &laid);
        }
        if is_changed {
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
        let _ = shell
            .app_mut()
            .sync_clipboard_offer(platform.clipboard_offer_types());
    }

    if let Some(paste_req) = shell.app_mut().take_clipboard_paste_request()
        && let Ok(read_req) = shell.app_mut().prepare_clipboard_read(paste_req)
    {
        let target_surface = match read_req.target {
            ClipboardTarget::PaletteQuery => aux.query_surface().unwrap_or(main_surface),
            _ => main_surface,
        };
        let res = platform.get_clipboard(target_surface, &read_req.wanted_type);
        // The window shows why the line refused the text.
        if matches!(
            shell.app_mut().apply_clipboard_paste(
                read_req.target,
                read_req.guard,
                &read_req.wanted_type,
                res,
                read_req.time,
            ),
            Ok(true) | Err(PasteError::Rejected)
        ) {
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // 3c. Let the focus follow the user to the result, to an entry of the history or
    //     back to the input line.
    progress |= follow_selection(aux, shell, main_surface);

    // 4. Open a Popup surface when `OPEN_CONTEXT_MENU` was triggered.
    if shell.app_mut().take_menu_open_request()
        && aux.popup_surface.is_none()
        && aux.query_surface().is_none()
        && let Some((main_eff, _)) = shell.runtime().effective_gen(main_surface)
    {
        let input_widget = shell
            .runtime()
            .tree()
            .root()
            .and_then(|root| shell.runtime().tree().children(root).first().copied());
        let target = MenuTarget::new(main_surface, input_widget, main_eff);
        let profile = shell.runtime().keymap_profile();
        let model = shell.app().context_menu_model(profile);
        let parent_bounds = shell
            .size(main_surface)
            .unwrap_or_else(|| platform.caps().output());
        let (pw, ph) = aux.popup_size_override.unwrap_or_else(|| {
            preferred_popup_size(&model, shell.app().appearance(), parent_bounds)
        });
        if let (Some(anchor), Some(popup_px)) =
            (DamageRect::new(8, 8, 80, 8), PixelSize::new(pw, ph))
            && let Ok(popup_id) = aux.surface_manager.open_popup(
                platform,
                shell.runtime_mut(),
                main_surface,
                anchor,
                popup_px,
                PixelFormat::Rgba8Premul,
            )
        {
            shell
                .app_mut()
                .attach_context_menu(popup_id, target, profile);
            let _ = shell.app_mut().set_menu_viewport(pw, ph);
            aux.popup_surface = Some(popup_id);
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // Keep popup menu viewport synced to the platform's configured size.
    if let Some(popup_id) = aux.popup_surface
        && let Some(configured) = shell.size(popup_id)
        && shell
            .app_mut()
            .set_menu_viewport(configured.width(), configured.height())
    {
        shell.runtime_mut().mark_view_dirty();
        progress = true;
    }

    // 5. Close Popup surface when menu executed, dismissed, or invalidated.
    //    Check surface match BEFORE taking the close request so an unmatched
    //    driver never silently drops another driver's close request.
    if let Some(popup_id) = aux.popup_surface
        && shell.app().pending_menu_close_request() == Some(popup_id)
    {
        let _ = shell.app_mut().take_menu_close_request();
        let _ = aux
            .surface_manager
            .destroy_surface(platform, shell.runtime_mut(), popup_id);
        shell.forget_surface(popup_id);
        aux.popup_surface = None;
        shell.runtime_mut().mark_view_dirty();
        progress = true;
    }

    // 5b. Open a Popup surface when `OPEN_COMMAND_PALETTE` was triggered.
    if shell.app_mut().take_palette_open_request()
        && aux.query_surface().is_none()
        && aux.popup_surface.is_none()
        && let Some((main_eff, _)) = shell.runtime().effective_gen(main_surface)
    {
        let input_widget = shell
            .runtime()
            .tree()
            .root()
            .and_then(|root| shell.runtime().tree().children(root).first().copied());
        let target = MenuTarget::new(main_surface, input_widget, main_eff);
        let profile = shell.runtime().keymap_profile();
        let parent_bounds = shell
            .size(main_surface)
            .unwrap_or_else(|| platform.caps().output());
        let (pw, ph) = aux
            .palette_size_override
            .unwrap_or_else(|| preferred_palette_size(shell.app().appearance(), parent_bounds));
        if let (Some(anchor), Some(palette_px)) =
            (DamageRect::new(8, 8, 80, 8), PixelSize::new(pw, ph))
            && let Ok(palette_id) = aux.surface_manager.open_popup(
                platform,
                shell.runtime_mut(),
                main_surface,
                anchor,
                palette_px,
                PixelFormat::Rgba8Premul,
            )
        {
            shell
                .app_mut()
                .attach_command_palette(palette_id, target, profile);
            let _ = shell.app_mut().set_palette_viewport_height(ph);
            aux.palette_surface = Some(palette_id);
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // Keep command palette scroll viewport synced to the platform's configured size.
    if let Some(palette_id) = aux.palette_surface
        && let Some(configured) = shell.size(palette_id)
        && shell
            .app_mut()
            .set_palette_viewport_height(configured.height())
    {
        shell.runtime_mut().mark_view_dirty();
        progress = true;
    }

    // 5c. Close Popup surface when command palette executed, dismissed, or invalidated.
    if let Some(palette_id) = aux.palette_surface
        && shell.app().pending_palette_close_request() == Some(palette_id)
    {
        let _ = shell.app_mut().take_palette_close_request();
        let _ = aux
            .surface_manager
            .destroy_surface(platform, shell.runtime_mut(), palette_id);
        shell.forget_surface(palette_id);
        aux.palette_surface = None;
        shell.runtime_mut().mark_view_dirty();
        progress = true;
    }

    // 5d. Open and close the popup of a panel of templates or functions, and tell
    //     the panel where its list is.
    progress |= step_panel(aux, shell, platform, main_surface);

    // 6. Open modal `"Clear Input"` Dialog surface when `CLEAR_LINE` was triggered.
    if shell.app_mut().take_dialog_open_request() && aux.dialog_surface.is_none() {
        let (dw, dh) = aux.dialog_size;
        if let Some(dlg_px) = PixelSize::new(dw, dh)
            && let Ok(dlg_id) = aux.surface_manager.open_dialog(
                platform,
                shell.runtime_mut(),
                Some(main_surface),
                true,
                dlg_px,
                PixelFormat::Rgba8Premul,
            )
        {
            shell.app_mut().open_clear_dialog(dlg_id);
            aux.dialog_surface = Some(dlg_id);
            aux.dialog_buttons = None;
            shell.runtime_mut().mark_view_dirty();
            progress = true;
        }
    }

    // 7. Close Dialog surface or attach/sync its modal `FocusTree`.
    //    Check surface match BEFORE taking the close request.
    if let Some(dlg_id) = aux.dialog_surface
        && shell.app().pending_dialog_close_request() == Some(dlg_id)
    {
        let _ = shell.app_mut().take_dialog_close_request();
        let _ = aux
            .surface_manager
            .destroy_surface(platform, shell.runtime_mut(), dlg_id);
        shell.forget_surface(dlg_id);
        aux.dialog_surface = None;
        aux.dialog_buttons = None;
        shell.runtime_mut().mark_view_dirty();
        progress = true;
    } else if let Some(dlg_id) = aux.dialog_surface {
        if aux.dialog_buttons.is_none()
            && let Some((root, btn_clear, btn_cancel, stamp)) =
                shell.runtime().surface_tree(dlg_id).and_then(|st| {
                    let root = st.root()?;
                    let row = *st.children(root).get(2)?;
                    let btns = st.children(row);
                    let (stamp, _) = shell.runtime().focus(dlg_id)?;
                    Some((root, *btns.first()?, *btns.get(1)?, stamp))
                })
        {
            let (dp, ds, dr) = (PageId::new(2), ScopeId::new(2), RegionId::new(2));
            let mut ftree = FocusTree::new();
            let ok_root = ftree
                .push(FocusNode::new(root, Key::new(0), None, dp, dr, ds).with_focusable(false))
                .is_ok();
            let ok_clear = ftree
                .push(FocusNode::new(
                    btn_clear,
                    Key::new(4),
                    Some(root),
                    dp,
                    dr,
                    ds,
                ))
                .is_ok();
            let ok_cancel = ftree
                .push(FocusNode::new(
                    btn_cancel,
                    Key::new(5),
                    Some(root),
                    dp,
                    dr,
                    ds,
                ))
                .is_ok();
            if ok_root && ok_clear && ok_cancel {
                let fmgr = FocusManager::new(dp, ds, stamp);
                shell.runtime_mut().attach_focus_nav(dlg_id, ftree, fmgr);
                if shell
                    .runtime_mut()
                    .enter_modal_dialog(dlg_id, dp, ds, root)
                    .is_ok()
                {
                    aux.dialog_buttons = Some((btn_clear, btn_cancel));
                    progress = true;
                }
            }
        } else if let Some((_btn_clear, btn_cancel)) = aux.dialog_buttons {
            let focused = shell
                .runtime()
                .focus_manager(dlg_id)
                .and_then(|m| m.focused());
            let idx = usize::from(focused == Some(btn_cancel));
            if shell
                .app()
                .active_dialog()
                .is_some_and(|d| d.focused_button() != idx)
            {
                shell.app_mut().set_dialog_focused_button(idx);
                shell.runtime_mut().mark_view_dirty();
                progress = true;
            }
        }
    }

    // 8. Compare the selected row of an open menu, of its open submenu and of an
    //    open palette with the layout. After a change above, the layout is older
    //    than the view that comes next, so the comparison waits for the round
    //    that shows it.
    if !progress {
        let popup = aux.popup_surface;
        let row = shell.app().menu_row_to_compare();
        if let Some(offset) = compare_row(shell, popup, "menu", row) {
            progress |= shell.app_mut().menu_row_compared(offset);
        }
        let row = shell.app().submenu_row_to_compare();
        if let Some(offset) = compare_row(shell, popup, "submenu", row) {
            progress |= shell.app_mut().submenu_row_compared(offset);
        }
        let palette = aux.palette_surface;
        let row = shell.app().palette_row_to_compare();
        if let Some(offset) = compare_row(shell, palette, "palette-list", row) {
            progress |= shell.app_mut().palette_row_compared(offset);
        }
        if progress {
            shell.runtime_mut().mark_view_dirty();
        }
    }

    progress
}

/// Opens the popup of the panel of templates or functions that the calculator
/// asks for, destroys that of a closed one, and tells the open one where its list
/// was laid out. Returns `true` when a surface came or went.
fn step_panel<B: JobBackend, P: Platform>(
    aux: &mut CalcAuxSurfaces,
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
    main_surface: SurfaceId,
) -> bool {
    let mut progress = false;
    if let Some(surface) = aux.panel_surface
        && shell.app_mut().take_panel_close_request(surface)
    {
        let _ = aux
            .surface_manager
            .destroy_surface(platform, shell.runtime_mut(), surface);
        shell.forget_surface(surface);
        aux.panel_surface = None;
        progress = true;
    }
    if let Some(kind) = shell.app_mut().take_panel_open_request()
        && aux.query_surface().is_none()
        && aux.popup_surface.is_none()
        && let Some((focus, _)) = shell.runtime().effective_gen(main_surface)
        && let Some(panel) = shell.app().new_panel(kind)
    {
        let tree = shell.runtime().tree();
        let input = tree.root().and_then(|root| tree.children(root).first());
        let target = MenuTarget::new(main_surface, input.copied(), focus);
        let bounds = shell.size(main_surface);
        let bounds = bounds.unwrap_or_else(|| platform.caps().output());
        let appearance = shell.app().appearance();
        let (width, height) = aux
            .palette_size_override
            .unwrap_or_else(|| preferred_palette_size(appearance, bounds));
        if let (Some(anchor), Some(size)) =
            (DamageRect::new(8, 8, 80, 8), PixelSize::new(width, height))
            && let Ok(surface) = aux.surface_manager.open_popup(
                platform,
                shell.runtime_mut(),
                main_surface,
                anchor,
                size,
                PixelFormat::Rgba8Premul,
            )
        {
            shell.app_mut().attach_panel(surface, target, panel);
            aux.panel_surface = Some(surface);
            progress = true;
        }
    }
    if progress {
        shell.runtime_mut().mark_view_dirty();
    } else if let Some((list, place)) = panel_list(aux, shell) {
        shell.app_mut().panel_laid_out(&list, &place);
    }
    progress
}

/// The list of the open panel, and where the latest layout put it.
fn panel_list<B: JobBackend>(
    aux: &CalcAuxSurfaces,
    shell: &Shell<Calculator<B>>,
) -> Option<(PaletteList, ListPlace)> {
    let tree = shell.runtime().surface_tree(aux.panel_surface?)?;
    tree.children(tree.root()?).iter().find_map(|&id| {
        let Part::PaletteList(list) = tree.control(id)? else {
            return None;
        };
        Some((list.clone(), tree.state(id)?.list().place))
    })
}

/// The controls of the main surface that can have the focus: the input line, the
/// result while it has parts to select, and the entries of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FocusPlaces {
    root: WidgetId,
    input: WidgetId,
    result: Option<WidgetId>,
    list: WidgetId,
    entries: Vec<(WidgetId, GroupId)>,
}

impl FocusPlaces {
    /// The places in `tree`, with the result when it `has_parts`.
    fn of<B: JobBackend>(tree: &Tree<Calculator<B>>, has_parts: bool) -> Option<FocusPlaces> {
        let root = tree.root()?;
        let children = tree.children(root);
        let is_list = |id: &WidgetId| matches!(tree.control(*id), Some(Part::History(_)));
        let list = children.iter().copied().find(is_list)?;
        let entries = tree.children(list).iter();
        let entries = entries.filter_map(|&id| match tree.control(id) {
            Some(Part::Entry(entry)) => Some((id, entry.id())),
            _ => None,
        });
        // The result is in its two scroll views.
        let result = children.iter().find_map(|&id| {
            let side = *tree.children(id).first()?;
            let result = *tree.children(side).first()?;
            matches!(tree.control(result), Some(Part::Result(..))).then_some(result)
        });
        Some(FocusPlaces {
            root,
            input: *children.first()?,
            result: result.filter(|_| has_parts),
            list,
            entries: entries.collect(),
        })
    }

    /// Whether the focus can be at the control `widget`.
    fn has(&self, widget: WidgetId) -> bool {
        widget == self.input
            || Some(widget) == self.result
            || self.entries.iter().any(|(entry, _)| *entry == widget)
    }

    /// The control at `place`, or the input line when it is not there.
    fn of_selection(&self, place: FocusPlace) -> WidgetId {
        let control = match place {
            FocusPlace::Line => None,
            FocusPlace::Result => self.result,
            FocusPlace::Entry(selected) => {
                let mut entries = self.entries.iter();
                let entry = entries.find(|(_, id)| *id == selected);
                entry.map(|(widget, _)| *widget)
            }
        };
        control.unwrap_or(self.input)
    }

    /// The focus tree with these places, all in `page`, `region` and `scope`.
    fn tree(&self, page: PageId, region: RegionId, scope: ScopeId) -> Option<FocusTree> {
        let mut tree = FocusTree::new();
        let node = |widget, key, parent| {
            FocusNode::new(widget, Key::new(key), parent, page, region, scope)
        };
        let around = |node: FocusNode| node.with_focusable(false);
        tree.push(around(node(self.root, 0, None))).ok()?;
        tree.push(node(self.input, 0, Some(self.root))).ok()?;
        if let Some(result) = self.result {
            tree.push(node(result, 1, Some(self.root))).ok()?;
        }
        tree.push(around(node(self.list, 2, Some(self.root))))
            .ok()?;
        for &(widget, id) in &self.entries {
            let key = id.first().get().saturating_add(1);
            tree.push(node(widget, key, Some(self.list))).ok()?;
        }
        Some(tree)
    }
}

/// Keeps the focus tree of the main surface as the entries of the history and the
/// parts of the result come and go, moves the focus to where the user is, and tells
/// the calculator where the history was laid out. Returns whether the focus moved,
/// which the next round draws.
fn follow_selection<B: JobBackend>(
    aux: &mut CalcAuxSurfaces,
    shell: &mut Shell<Calculator<B>>,
    main_surface: SurfaceId,
) -> bool {
    let runtime = shell.runtime();
    let has_parts = shell.app().result_has_parts();
    let Some(places) = FocusPlaces::of(runtime.tree(), has_parts) else {
        return false;
    };
    if let Some(Part::History(list)) = runtime.tree().control(places.list)
        && let Some(state) = runtime.tree().state(places.list)
    {
        let (place, selected) = (state.list().place, list.selected());
        shell.app_mut().history_laid_out(&place, selected);
    }
    let Some((stamp, _)) = shell.runtime().focus(main_surface) else {
        return false;
    };
    let manager = shell.runtime().focus_manager(main_surface);
    let is_attached = manager.is_some();
    let before = manager.and_then(FocusManager::focused);
    let wanted = places.of_selection(shell.app().focused_place());
    if before.is_some_and(|focused| !places.has(focused)) {
        // The focus leaves an entry that is gone before the tree loses it, so that
        // the keys that wait for the next round are not lost. A key that is held
        // there does not go on in the input line.
        let runtime = shell.runtime_mut();
        let _ = runtime.request_focus(main_surface, places.root, wanted);
        if wanted == places.input {
            runtime.end_held_keys(main_surface);
        }
    }
    if aux.focus_places.as_ref() != Some(&places) || !is_attached {
        // Without another place the input line has the focus as it is.
        if places.entries.is_empty() && places.result.is_none() && !is_attached {
            return false;
        }
        let (page, scope, region) = (PageId::new(1), ScopeId::new(1), RegionId::new(1));
        let Some(tree) = places.tree(page, region, scope) else {
            return false;
        };
        if let Some(attached) = shell.runtime_mut().focus_tree_mut(main_surface) {
            *attached = tree;
            let _ = shell.runtime_mut().reconcile_focus(main_surface);
        } else {
            let mut manager = FocusManager::new(page, scope, stamp);
            let _ = manager.reconcile(&tree);
            let runtime = shell.runtime_mut();
            runtime.attach_focus_nav(main_surface, tree, manager);
        }
        aux.focus_places = Some(places.clone());
    }
    let manager = shell.runtime().focus_manager(main_surface);
    if manager.and_then(FocusManager::focused) != Some(wanted) {
        let runtime = shell.runtime_mut();
        let _ = runtime.request_focus(main_surface, places.root, wanted);
    }
    shell.app_mut().focus_followed();
    before.is_some_and(|before| before != wanted)
}

/// For each line of the entry `id` of the history whether `surface` shows the formula
/// in it [in part](MathView::is_shortened).
fn shortened_lines<B: JobBackend>(
    shell: &Shell<Calculator<B>>,
    surface: SurfaceId,
    id: GroupId,
) -> Vec<Option<bool>> {
    let runtime = shell.runtime();
    let places = FocusPlaces::of(runtime.tree(), false);
    let entry = places.map(|places| places.of_selection(FocusPlace::Entry(id)));
    let lines = entry.map_or(&[][..], |entry| runtime.tree().children(entry));
    let boxes = runtime.layout(surface).map_or(&[][..], LayoutTree::boxes);
    let laid = |line: &WidgetId| boxes.iter().find(|laid| laid.widget == *line);
    let lines = lines.iter().map(|line| MathView::is_shortened(laid(line)?));
    lines.collect()
}

/// Compares the child `row` of the control of the kind `list` with the layout
/// of `surface`: the offset that shows the whole row, or `None` in it when the
/// layout shows it already. `None` when there is nothing to compare.
fn compare_row<B: JobBackend>(
    shell: &Shell<Calculator<B>>,
    surface: Option<SurfaceId>,
    list: &str,
    row: Option<usize>,
) -> Option<Option<Fx>> {
    let layout = shell.runtime().layout(surface?)?;
    let at = row_box(layout, list, row?)?;
    Some(offset_showing(layout, at))
}

/// The index of the box of child `nth` of the first control of the kind
/// `list`.
fn row_box(layout: &LayoutTree, list: &str, nth: usize) -> Option<usize> {
    let boxes = layout.boxes();
    let list = boxes.iter().position(|b| b.kind.name() == list)?;
    boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| b.parent == Some(list))
        .nth(nth)
        .map(|(at, _)| at)
}

/// The offset at which the scroll view above the box `at` shows the whole box,
/// or the upper edge of a box that is higher than the view. `None` when it does
/// so already.
fn offset_showing(layout: &LayoutTree, at: usize) -> Option<Fx> {
    let boxes = layout.boxes();
    let row = boxes.get(at)?;
    let mut top = row.position.y.units();
    let mut parent = boxes.get(row.parent?)?;
    while parent.kind.name() != "scroll" {
        top = top.saturating_add(parent.position.y.units());
        parent = boxes.get(parent.parent?)?;
    }
    let bottom = top.saturating_add(row.size.height().units());
    let shown_top = parent.scroll.y.units();
    let view = parent.size.height().units();
    let offset = if top >= shown_top && bottom <= shown_top.saturating_add(view) {
        shown_top
    } else if top < shown_top {
        top
    } else {
        bottom.saturating_sub(view).min(top)
    };
    (offset != shown_top).then(|| Fx::from_units(offset))
}

/// Runs rounds of `shell` on `platform` through the single-round entry,
/// each with the shell's deadline, until the calculator is idle.
///
/// Drives [`step_aux_surfaces`] with the caller's persistent `aux` and
/// `main_surface` after each round so context menus and modal dialogs opened
/// in one `run_to_idle` call stay tracked and close cleanly in later calls.
///
/// The calculator is idle when a round that starts with no receipt
/// waiting and no deadline due finds no platform event, its wait returning
/// `Idle`, produces no auxiliary-surface progress, and leaves no receipt
/// waiting, no deadline due and no job accepted through the execution port
/// whose terminal state has not been taken. Only a driver advances the clock
/// of the headless backend, and this function does not, so a deadline in the
/// future is never due here.
///
/// It is only for a calculator with no job running on a thread, as when
/// `kosmo calc` runs it: that subcommand submits no job. The rounds do not
/// wait for a job, and the wait of the headless backend never blocks, so
/// while a job of the host stub runs on its worker thread, each round ends
/// at once with the calculator not idle, and the rounds go on until the
/// job ends or [`MAX_ROUNDS`] have run, depending on how fast the thread
/// is.
///
/// # Errors
///
/// [`NotIdle::Failed`] with the error of a round, and
/// [`NotIdle::TooManyRounds`] when the calculator is not idle after
/// [`MAX_ROUNDS`] rounds.
pub fn run_to_idle<B: JobBackend, P: Platform + ClipboardOfferSource>(
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
    main_surface: SurfaceId,
    aux: &mut CalcAuxSurfaces,
) -> Result<(), NotIdle> {
    for _ in 0..MAX_ROUNDS {
        let quiet = !shell.has_receipts() && !due(shell, platform);
        let deadline = shell.next_deadline();
        let end = shell
            .run_round(platform, deadline)
            .map_err(NotIdle::Failed)?;
        let aux_progress = step_aux_surfaces(aux, shell, platform, main_surface, &end);
        let done = !aux_progress
            && !shell.has_receipts()
            && !due(shell, platform)
            && shell.port().unfinished() == 0;
        if quiet && end.wait == WaitEnd::Idle && done {
            return Ok(());
        }
    }
    Err(NotIdle::TooManyRounds)
}

/// Period of one indeterminate progress indicator sweep in nanoseconds (1 second).
pub const PROGRESS_CYCLE_NS: u64 = 1_000_000_000;

/// Tracks the [`FrameClock`](kosmo_sdk::kosmo_ui::FrameClock) animation driving
/// the calculator's running-job progress indicator and auxiliary popup/dialog
/// surfaces on a main surface.
///
/// The animation starts when a job begins running, advances
/// [`Calculator::progress_phase`] on every coalesced frame tick, and cancels
/// itself immediately once all running jobs complete or cancel so the
/// framework returns to zero-frame idle.
#[derive(Debug, Default)]
pub struct CalcProgressAnimation {
    active: Option<AnimationId>,
    aux: Option<CalcAuxSurfaces>,
}

impl CalcProgressAnimation {
    /// Creates an idle tracker with no active animation or auxiliary surfaces.
    pub const fn new() -> Self {
        Self {
            active: None,
            aux: None,
        }
    }

    /// Returns the currently registered [`AnimationId`], if a job is running.
    pub const fn active_id(&self) -> Option<AnimationId> {
        self.active
    }

    /// Borrows the production auxiliary-surface driver once initialized.
    pub const fn aux(&self) -> Option<&CalcAuxSurfaces> {
        self.aux.as_ref()
    }

    /// Ensures the auxiliary-surface driver is initialized for `output_size`
    /// and returns a mutable reference to it.
    pub fn aux_mut(&mut self, output_size: PixelSize) -> &mut CalcAuxSurfaces {
        self.aux
            .get_or_insert_with(|| CalcAuxSurfaces::new(output_size))
    }

    /// Destroys any live auxiliary popup or dialog surfaces before shutdown.
    pub fn destroy_aux<B: JobBackend, P: Platform>(
        &mut self,
        shell: &mut Shell<Calculator<B>>,
        platform: &mut P,
    ) {
        if let Some(aux) = self.aux.as_mut() {
            aux.destroy_all(shell, platform);
        }
    }

    /// Synchronizes `shell.frame_clock_mut()` with `shell.app().has_running_job()`.
    ///
    /// Starts a repeating linear progress animation on `surface` when a job is
    /// running and none is active, or cancels the active animation and clears
    /// [`Calculator::progress_phase`] as soon as no job is running.
    pub fn sync<B: JobBackend>(
        &mut self,
        shell: &mut Shell<Calculator<B>>,
        surface: SurfaceId,
        now: MonoTime,
    ) {
        let running = shell.app().has_running_job();
        // If the surface was lost or closed (`FrameClock::remove_surface`), discard any
        // stale `AnimationId` so a running job re-registers a fresh animation on `surface`.
        if self.active.is_some() && !shell.frame_clock().has_active_on(surface) {
            self.active = None;
        }
        match (running, self.active) {
            (true, None) => {
                // Only start animation (and thus bind server `FrameCredit`) once
                // `surface` has been configured; requesting a frame before the
                // initial rebuilt `Configure` + `present` puts the surface into
                // strict credit-paced mode with zero credits and causes the
                // server to discard the first rebuilt commit.
                if shell.size(surface).is_some() {
                    let spec = AnimationSpec::repeating(now, PROGRESS_CYCLE_NS);
                    if let Ok(id) = shell.frame_clock_mut().start(surface, spec) {
                        self.active = Some(id);
                    }
                }
            }
            (false, Some(id)) => {
                let _ = shell.frame_clock_mut().cancel(id);
                self.active = None;
                shell.app_mut().set_progress_phase(None);
            }
            (false, None) => {
                if shell.app().progress_phase().is_some() {
                    shell.app_mut().set_progress_phase(None);
                }
            }
            (true, Some(_)) => {}
        }
    }
}

/// Runs one frame-clock-aware round of the calculator on `platform`.
///
/// Synchronizes `progress` before and after [`Shell::step_frame_round`] so a
/// newly accepted job starts its [`ProgressIndicator`](kosmo_sdk::kosmo_controls::ProgressIndicator)
/// animation immediately (issuing a coalesced `Presenter::request_frame`) and
/// a completed or cancelled job cancels the animation, clears the progress bar,
/// and returns [`FrameClock`](kosmo_sdk::kosmo_ui::FrameClock) to idle with
/// zero frames rendered when idle.
pub fn step_animated_round<B: JobBackend, P: Platform + ClipboardOfferSource>(
    shell: &mut Shell<Calculator<B>>,
    platform: &mut P,
    surface: SurfaceId,
    deadline: Option<MonoTime>,
    progress: &mut CalcProgressAnimation,
) -> Result<RoundEnd, ShellError> {
    let now = platform.now();
    progress.sync(shell, surface, now);
    let active_id = progress.active_id();
    let end = shell.step_frame_round(platform, deadline, |app, ticks| {
        if !app.has_running_job() {
            app.set_progress_phase(None);
            return;
        }
        for tick in ticks {
            if tick.surface != surface {
                continue;
            }
            for sample in &tick.samples {
                if active_id.is_none_or(|id| id == sample.id) {
                    let phase =
                        u8::try_from((sample.progress_ppm / 10_000).min(100)).unwrap_or(100);
                    app.set_progress_phase(Some(phase));
                }
            }
        }
    })?;
    if end.lost_surfaces.iter().any(|&(lost, _)| lost == surface) {
        // `step_frame_round` already removed `surface` from `FrameClock`; drop
        // the stale animation handle without re-registering on the lost ID.
        progress.active = None;
    } else {
        let after = platform.now();
        let was_active = progress.active_id().is_some();
        progress.sync(shell, surface, after);
        if !was_active && progress.active_id().is_some() {
            let _ = shell.schedule_frame_requests(platform)?;
        }
    }
    let aux = progress.aux_mut(platform.caps().output());
    let _ = step_aux_surfaces(aux, shell, platform, surface, &end);
    Ok(end)
}

/// Runs the calculator on `platform` through the frame-clock-aware round loop
/// until the platform disconnects or a fatal error occurs.
///
/// Mirrors `kosmo_ui::run` for surface creation, cleanup, and platform
/// shutdown while using [`CalcProgressAnimation`] and [`step_animated_round`]
/// so running jobs drive `ProgressIndicator` through `FrameClock` and return
/// to zero-frame idle on completion or cancellation.
pub fn run_animated<B: JobBackend, P: Platform + ClipboardOfferSource>(
    platform: &mut P,
    app: Calculator<B>,
    port: Jobs<B>,
    main: SurfaceRequest,
) -> ExitStatus {
    let mut surface = match platform.create_surface(main) {
        Ok(surface) => surface,
        Err(PlatformError::Disconnected) => {
            return ExitStatus::new(ExitReason::Disconnected, platform.shutdown());
        }
        Err(error) => {
            return ExitStatus::new(
                ExitReason::Failed(ShellError::Platform(error)),
                platform.shutdown(),
            );
        }
    };
    let mut shell = Shell::new(app, port);
    let mut progress = CalcProgressAnimation::new();
    let reason = loop {
        let deadline = shell.next_deadline();
        match step_animated_round(&mut shell, platform, surface, deadline, &mut progress) {
            Ok(end) => {
                if end.lost_surfaces.iter().any(|&(lost, _)| lost == surface) {
                    shell.frame_clock_mut().remove_surface(surface);
                    let _ = platform.destroy_surface(surface);
                    match platform.create_surface(main) {
                        Ok(rebuilt) => {
                            surface = rebuilt;
                        }
                        Err(PlatformError::Disconnected) => {
                            break ExitReason::Disconnected;
                        }
                        Err(error) => {
                            break ExitReason::Failed(ShellError::Platform(error));
                        }
                    }
                }
            }
            Err(ShellError::Platform(PlatformError::Disconnected)) => {
                break ExitReason::Disconnected;
            }
            Err(ShellError::MissingResource(id)) => break ExitReason::MissingResource(id),
            Err(error) => break ExitReason::Failed(error),
        }
    };
    progress.destroy_aux(&mut shell, platform);
    let _ = platform.destroy_surface(surface);
    ExitStatus::new(reason, platform.shutdown())
}

/// Whether the shell's deadline is not later than the platform's clock.
fn due<B: JobBackend, P: Platform>(shell: &Shell<Calculator<B>>, platform: &P) -> bool {
    shell
        .next_deadline()
        .is_some_and(|deadline| deadline <= platform.now())
}

#[cfg(test)]
mod tests {
    use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
    use kosmo_sdk::kosmo_jobs::{
        EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
    };
    use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
    use kosmo_sdk::kosmo_platform::{
        AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
        EventSource, PixelBufferMut, Platform, PlatformCaps, PlatformError, PlatformEvent,
        Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest,
        WaitEnd,
    };
    use kosmo_sdk::kosmo_types::{
        BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
        MonoTime, NamedKey,
    };
    use kosmo_sdk::kosmo_ui::{CommandState, ContrastMode, Locale, UNDO};

    use super::*;

    struct StillClock;

    impl JobClock for StillClock {
        fn now(&mut self) -> u64 {
            0
        }

        fn fork(&self) -> Box<dyn JobClock> {
            Box::new(StillClock)
        }
    }

    struct SurfaceLostPlatform {
        caps: PlatformCaps,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        now: MonoTime,
        desc: BufferDesc,
        buffers: BTreeMap<SurfaceId, Vec<u8>>,
        next_surface: u32,
        live_surface: Option<SurfaceId>,
        destroyed: Vec<SurfaceId>,
        created: Vec<SurfaceId>,
        presents: Vec<(SurfaceId, Vec<u8>)>,
        frame_requests: Vec<SurfaceId>,
        frame_requested_before_post_rebuild_wait: bool,
        post_lost_old_surface_frame_request: bool,
        saw_surface_lost: bool,
        stage: usize,
    }

    impl Capabilities for SurfaceLostPlatform {
        fn caps(&self) -> PlatformCaps {
            self.caps
        }
    }

    impl Clock for SurfaceLostPlatform {
        fn now(&self) -> MonoTime {
            self.now
        }
    }

    impl ResourceProvider for SurfaceLostPlatform {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            self.resources
                .get(&id)
                .map(Vec::as_slice)
                .ok_or(PlatformError::NotFound)
        }
    }

    impl SurfacePort for SurfaceLostPlatform {
        fn create_surface(&mut self, _req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            let sid = SurfaceId::new(self.next_surface);
            self.next_surface = self.next_surface.saturating_add(1);
            self.live_surface = Some(sid);
            self.buffers.insert(
                sid,
                vec![0; usize::try_from(self.desc.byte_len()).expect("len")],
            );
            self.created.push(sid);
            Ok(sid)
        }

        fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            if self.buffers.remove(&surface).is_none() {
                return Err(PlatformError::StaleHandle);
            }
            self.destroyed.push(surface);
            if self.live_surface == Some(surface) {
                self.live_surface = None;
            }
            Ok(())
        }
    }

    impl Presenter for SurfaceLostPlatform {
        fn buffer(&mut self, surface: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            let bytes = self
                .buffers
                .get_mut(&surface)
                .ok_or(PlatformError::StaleHandle)?;
            Ok(PixelBufferMut {
                desc: self.desc,
                bytes,
            })
        }

        fn present(
            &mut self,
            surface: SurfaceId,
            _damage: &[DamageRect],
        ) -> Result<(), PlatformError> {
            let bytes = self
                .buffers
                .get(&surface)
                .ok_or(PlatformError::StaleHandle)?;
            self.presents.push((surface, bytes.clone()));
            Ok(())
        }

        fn request_frame(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            if !self.buffers.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            if self.saw_surface_lost && surface == SurfaceId::new(1) {
                self.post_lost_old_surface_frame_request = true;
                return Err(PlatformError::StaleHandle);
            }
            self.frame_requests.push(surface);
            Ok(())
        }
    }

    impl ClipboardPort for SurfaceLostPlatform {
        fn set_clipboard(
            &mut self,
            _surface: SurfaceId,
            _snapshot: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }

        fn get_clipboard(
            &mut self,
            _surface: SurfaceId,
            _wanted_type: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl AccessibilitySink for SurfaceLostPlatform {
        fn update(&mut self, surface: SurfaceId, _update: TreeUpdate) -> Result<(), PlatformError> {
            if !self.buffers.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            Ok(())
        }
    }

    impl EventSource for SurfaceLostPlatform {
        fn wait(
            &mut self,
            _deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            let surface = self.live_surface.ok_or(PlatformError::Disconnected)?;
            let step = self.stage;
            self.stage = self.stage.saturating_add(1);
            match step {
                0 => {
                    out.push(PlatformEvent::Configure {
                        surface,
                        size: self.caps.output(),
                    });
                    out.push(PlatformEvent::FocusIn {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                    });
                    Ok(WaitEnd::Events)
                }
                1 => {
                    out.push(PlatformEvent::Released { surface });
                    out.push(PlatformEvent::Key {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                        event: KeyEvent {
                            usage: HidUsage::new(0x07, 0x1E),
                            meaning: KeyMeaning::Char('1'),
                            mods: ModSet::EMPTY,
                            action: KeyAction::Press,
                            time: self.now,
                            synthetic: false,
                        },
                    });
                    out.push(PlatformEvent::Key {
                        surface,
                        stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                        event: KeyEvent {
                            usage: HidUsage::new(0x07, 0x28),
                            meaning: KeyMeaning::Named(NamedKey::EXECUTE),
                            mods: ModSet::EMPTY,
                            action: KeyAction::Press,
                            time: self.now,
                            synthetic: false,
                        },
                    });
                    Ok(WaitEnd::Events)
                }
                2 => {
                    // Let surface 1 present the running-job frame with the progress indicator
                    // before SurfaceLost arrives on step 3.
                    out.push(PlatformEvent::Released { surface });
                    Ok(WaitEnd::Events)
                }
                3 => {
                    self.saw_surface_lost = true;
                    out.push(PlatformEvent::Released { surface });
                    out.push(PlatformEvent::SurfaceLost {
                        surface,
                        new_epoch: Epoch::new(2),
                    });
                    Ok(WaitEnd::Events)
                }
                4 => {
                    self.frame_requested_before_post_rebuild_wait =
                        self.frame_requests.contains(&SurfaceId::new(2));
                    out.push(PlatformEvent::Configure {
                        surface,
                        size: self.caps.output(),
                    });
                    out.push(PlatformEvent::FocusIn {
                        surface,
                        stamp: Stamp::new(Epoch::new(2), FocusGen::new(1)),
                    });
                    Ok(WaitEnd::Events)
                }
                _ => Err(PlatformError::Disconnected),
            }
        }
    }

    impl Platform for SurfaceLostPlatform {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl ClipboardOfferSource for SurfaceLostPlatform {
        fn clipboard_offer_types(&self) -> &[String] {
            &[]
        }
    }

    /// The job of the submission `1` as the first line, which ends with its value.
    fn one() -> Plan {
        Plan::new().request(RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(b"value\t1\t0\t0\t1\n".to_vec()),
            EchoedVersions::new(1, 0, 0),
        ))
    }

    #[test]
    fn run_animated_rebuilds_surface_on_surface_lost_and_resyncs_progress() {
        let mut controllable = ControllableBackend::new();
        controllable.plan(0, one().gate(Gate::Between(0), Release::OnCancel));
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());

        let size = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("valid size");
        let desc = BufferDesc::new(
            SURFACE_WIDTH,
            SURFACE_HEIGHT,
            SURFACE_WIDTH * 4,
            SURFACE_FORMAT,
        )
        .expect("valid desc");
        let mut platform = SurfaceLostPlatform {
            caps: PlatformCaps::new(vec![SURFACE_FORMAT], size),
            resources: resources(),
            now: MonoTime::ZERO,
            desc,
            buffers: BTreeMap::new(),
            next_surface: 1,
            live_surface: None,
            destroyed: Vec::new(),
            created: Vec::new(),
            presents: Vec::new(),
            frame_requests: Vec::new(),
            frame_requested_before_post_rebuild_wait: false,
            post_lost_old_surface_frame_request: false,
            saw_surface_lost: false,
            stage: 0,
        };

        let status = run_animated(
            &mut platform,
            app,
            jobs,
            main_surface().expect("main surface"),
        );
        assert_eq!(status.reason, ExitReason::Disconnected);
        assert_eq!(status.shutdown, Ok(()));
        assert!(
            !platform.post_lost_old_surface_frame_request,
            "run_animated must never request_frame on the lost surface ID after SurfaceLost"
        );
        assert_eq!(platform.created, vec![SurfaceId::new(1), SurfaceId::new(2)]);
        assert!(platform.destroyed.contains(&SurfaceId::new(1)));
        assert!(platform.destroyed.contains(&SurfaceId::new(2)));
        assert!(
            !platform.frame_requested_before_post_rebuild_wait,
            "run_animated must not bind FrameCredit on the rebuilt surface before its initial Configure + present"
        );
        assert!(
            platform
                .frame_requests
                .iter()
                .any(|&sid| sid == SurfaceId::new(2)),
            "rebuilt surface must re-sync CalcProgressAnimation frame requests on its Configure round: {:?}",
            platform.frame_requests
        );
        let pre_lost = platform
            .presents
            .iter()
            .rev()
            .find(|(sid, _)| *sid == SurfaceId::new(1))
            .map(|(_, bytes)| bytes)
            .expect("present on surface 1 before SurfaceLost");
        let rebuilt = platform
            .presents
            .iter()
            .find(|(sid, _)| *sid == SurfaceId::new(2))
            .map(|(_, bytes)| bytes)
            .expect("whole-frame redraw on rebuilt surface 2");
        assert!(
            rebuilt == pre_lost,
            "rebuilt frame on surface 2 must match pre-SurfaceLost frame byte-for-byte (len {} vs {})",
            rebuilt.len(),
            pre_lost.len()
        );
    }

    struct AuxTestPlatform {
        caps: PlatformCaps,
        resources: BTreeMap<ResourceId, Vec<u8>>,
        now: MonoTime,
        next_surface: u32,
        surfaces: BTreeMap<SurfaceId, (BufferDesc, Vec<u8>)>,
        queued: std::collections::VecDeque<PlatformEvent>,
        created: Vec<(SurfaceId, SurfaceRole)>,
        destroyed: Vec<SurfaceId>,
    }

    impl AuxTestPlatform {
        fn new() -> Self {
            let output = PixelSize::new(SURFACE_WIDTH, SURFACE_HEIGHT).expect("valid output");
            Self {
                caps: PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output),
                resources: resources(),
                now: MonoTime::ZERO,
                next_surface: 1,
                surfaces: BTreeMap::new(),
                queued: std::collections::VecDeque::new(),
                created: Vec::new(),
                destroyed: Vec::new(),
            }
        }

        fn push(&mut self, ev: PlatformEvent) {
            self.queued.push_back(ev);
        }

        fn push_key(
            &mut self,
            surface: SurfaceId,
            stamp: Stamp,
            usage: u16,
            meaning: KeyMeaning,
            mods: ModSet,
        ) {
            self.now = self.now.saturating_add_nanos(1_000_000);
            self.push(PlatformEvent::Key {
                surface,
                stamp,
                event: KeyEvent {
                    usage: HidUsage::new(0x07, usage),
                    meaning,
                    mods,
                    action: KeyAction::Press,
                    time: self.now,
                    synthetic: false,
                },
            });
        }
    }

    impl Capabilities for AuxTestPlatform {
        fn caps(&self) -> PlatformCaps {
            self.caps
        }
    }

    impl Clock for AuxTestPlatform {
        fn now(&self) -> MonoTime {
            self.now
        }
    }

    impl ResourceProvider for AuxTestPlatform {
        fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
            self.resources
                .get(&id)
                .map(Vec::as_slice)
                .ok_or(PlatformError::NotFound)
        }
    }

    impl SurfacePort for AuxTestPlatform {
        fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
            let sid = SurfaceId::new(self.next_surface);
            self.next_surface = self.next_surface.saturating_add(1);
            let w = req.size.width();
            let h = req.size.height();
            let desc = BufferDesc::new(w, h, w * 4, req.format).expect("valid desc");
            self.surfaces.insert(
                sid,
                (
                    desc,
                    vec![0; usize::try_from(desc.byte_len()).expect("len")],
                ),
            );
            self.created.push((sid, req.role));
            self.queued.push_back(PlatformEvent::Configure {
                surface: sid,
                size: req.size,
            });
            Ok(sid)
        }

        fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), PlatformError> {
            if self.surfaces.remove(&surface).is_none() {
                return Err(PlatformError::StaleHandle);
            }
            self.destroyed.push(surface);
            Ok(())
        }
    }

    impl Presenter for AuxTestPlatform {
        fn buffer(&mut self, surface: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
            let (desc, bytes) = self
                .surfaces
                .get_mut(&surface)
                .ok_or(PlatformError::StaleHandle)?;
            Ok(PixelBufferMut { desc: *desc, bytes })
        }

        fn present(
            &mut self,
            surface: SurfaceId,
            _damage: &[DamageRect],
        ) -> Result<(), PlatformError> {
            if !self.surfaces.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            self.queued.push_back(PlatformEvent::Released { surface });
            Ok(())
        }

        fn request_frame(&mut self, _surface: SurfaceId) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl ClipboardPort for AuxTestPlatform {
        fn set_clipboard(
            &mut self,
            _surface: SurfaceId,
            _snapshot: ClipboardSnapshot,
        ) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported)
        }

        fn get_clipboard(
            &mut self,
            _surface: SurfaceId,
            _wanted_type: &str,
        ) -> Result<Option<ClipboardData>, PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }

    impl AccessibilitySink for AuxTestPlatform {
        fn update(&mut self, surface: SurfaceId, _update: TreeUpdate) -> Result<(), PlatformError> {
            if !self.surfaces.contains_key(&surface) {
                return Err(PlatformError::StaleHandle);
            }
            Ok(())
        }
    }

    impl EventSource for AuxTestPlatform {
        fn wait(
            &mut self,
            _deadline: Option<MonoTime>,
            out: &mut Vec<PlatformEvent>,
        ) -> Result<WaitEnd, PlatformError> {
            if self.queued.is_empty() {
                return Ok(WaitEnd::Idle);
            }
            while let Some(ev) = self.queued.pop_front() {
                out.push(ev);
            }
            Ok(WaitEnd::Events)
        }
    }

    impl Platform for AuxTestPlatform {
        fn shutdown(&mut self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl ClipboardOfferSource for AuxTestPlatform {
        fn clipboard_offer_types(&self) -> &[String] {
            &[]
        }
    }

    #[test]
    fn production_aux_driver_recovers_from_popup_surface_lost_and_reopens_menu() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));
        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        let mut progress = CalcProgressAnimation::new();
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("initial round");

        // Trigger Ctrl+M to open Popup via production step_animated_round.
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("open popup round");
        let popup1 = progress
            .aux()
            .and_then(CalcAuxSurfaces::popup_surface)
            .expect("Ctrl+M must open a Popup surface in production");
        assert!(shell.app().active_menu().is_some());

        // Deliver SurfaceLost on the open Popup: active_menu and popup_surface must clear.
        platform.push(PlatformEvent::SurfaceLost {
            surface: popup1,
            new_epoch: Epoch::new(2),
        });
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("surface lost round");
        assert!(shell.app().active_menu().is_none());
        assert_eq!(
            progress.aux().and_then(CalcAuxSurfaces::popup_surface),
            None
        );

        // Pressing Ctrl+M again must open a fresh Popup (no permanent lockout).
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("reopen popup round");
        let popup2 = progress
            .aux()
            .and_then(CalcAuxSurfaces::popup_surface)
            .expect("Ctrl+M must reopen a fresh Popup after SurfaceLost");
        assert_ne!(popup1, popup2);
        assert!(shell.app().active_menu().is_some());
    }

    #[test]
    fn production_aux_driver_opens_clear_dialog_from_menu_and_handles_stale_focus_gen() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));
        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        let mut progress = CalcProgressAnimation::new();
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("initial round builds view");
        platform.push_key(main, stamp1, 0x1E, KeyMeaning::Char('1'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x2E, KeyMeaning::Char('+'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x1F, KeyMeaning::Char('2'), ModSet::EMPTY);
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("type round");

        // Open Popup via Ctrl+M, navigate 4x Down to Clear Line, activate -> modal Clear Input dialog!
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("open menu");
        let popup = progress
            .aux()
            .and_then(CalcAuxSurfaces::popup_surface)
            .expect("popup opened");
        let popup_stamp = Stamp::new(Epoch::new(1), FocusGen::new(2));
        platform.push(PlatformEvent::FocusIn {
            surface: popup,
            stamp: popup_stamp,
        });
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("popup focused");
        for _ in 0..4 {
            platform.push_key(
                popup,
                popup_stamp,
                0x51,
                KeyMeaning::Named(NamedKey::DOWN),
                ModSet::EMPTY,
            );
        }
        platform.push_key(
            popup,
            popup_stamp,
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("activate Clear Line");
        let dlg = progress
            .aux()
            .and_then(CalcAuxSurfaces::dialog_surface)
            .expect("Clear Line must open modal Clear Input dialog in production");
        assert!(shell.app().active_menu().is_none());
        assert!(shell.app().active_dialog().is_some());

        // Focus dialog, verify 2x Tab wraps 0 -> 1 -> 0, then Confirm clears input.
        let dlg_stamp = Stamp::new(Epoch::new(1), FocusGen::new(3));
        platform.push(PlatformEvent::FocusIn {
            surface: dlg,
            stamp: dlg_stamp,
        });
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("dialog focus + attach modal focus tree");
        platform.push_key(
            dlg,
            dlg_stamp,
            0x30,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("tab 1");
        assert_eq!(
            shell.app().active_dialog().map(|d| d.focused_button()),
            Some(1)
        );
        platform.push_key(
            dlg,
            dlg_stamp,
            0x30,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("tab 2 wrap");
        assert_eq!(
            shell.app().active_dialog().map(|d| d.focused_button()),
            Some(0)
        );
        platform.push_key(
            dlg,
            dlg_stamp,
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("confirm clear");
        assert!(shell.app().active_dialog().is_none());
        assert_eq!(shell.app().last_dialog_outcome(), Some("confirmed"));
        assert!(shell.app().scratchpad().line().items().is_empty());

        // Re-focus main at FocusGen(4), open menu, then advance main FocusGen(5):
        // production sync_focus must invalidate and close the stale menu with StaleFocusGen.
        let stamp4 = Stamp::new(Epoch::new(1), FocusGen::new(4));
        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp4,
        });
        platform.push_key(
            main,
            stamp4,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("reopen menu at gen 4");
        assert!(shell.app().active_menu().is_some());

        let stamp5 = Stamp::new(Epoch::new(1), FocusGen::new(5));
        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp5,
        });
        let _ = step_animated_round(&mut shell, &mut platform, main, None, &mut progress)
            .expect("focus gen advance invalidates menu");
        assert!(shell.app().active_menu().is_none());
        assert!(matches!(
            shell.app().last_menu_error(),
            Some(kosmo_sdk::kosmo_ui::MenuExecError::StaleFocusGen { .. })
        ));
    }

    #[test]
    fn run_to_idle_persists_popup_across_calls_and_closes_on_execute() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let mut aux = CalcAuxSurfaces::new(platform.caps().output());
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));

        // Call 1: focus main, type `1+2`, open context menu via Ctrl+M and settle idle.
        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("initial settle");
        platform.push_key(main, stamp1, 0x1E, KeyMeaning::Char('1'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x2E, KeyMeaning::Char('+'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x1F, KeyMeaning::Char('2'), ModSet::EMPTY);
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("call 1 opens popup");
        let popup = aux
            .popup_surface()
            .expect("call 1 must leave Popup tracked in persistent CalcAuxSurfaces");
        assert!(shell.app().active_menu().is_some());
        assert!(!platform.destroyed.contains(&popup));

        // Call 2: focus popup, navigate 2x Down to Undo, press Enter; Popup must
        // be destroyed cleanly and active_menu cleared.
        let popup_stamp = Stamp::new(Epoch::new(1), FocusGen::new(2));
        platform.push(PlatformEvent::FocusIn {
            surface: popup,
            stamp: popup_stamp,
        });
        platform.push_key(
            popup,
            popup_stamp,
            0x51,
            KeyMeaning::Named(NamedKey::DOWN),
            ModSet::EMPTY,
        );
        platform.push_key(
            popup,
            popup_stamp,
            0x51,
            KeyMeaning::Named(NamedKey::DOWN),
            ModSet::EMPTY,
        );
        platform.push_key(
            popup,
            popup_stamp,
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux)
            .expect("call 2 executes and closes popup");
        assert_eq!(aux.popup_surface(), None);
        assert!(shell.app().active_menu().is_none());
        assert_eq!(
            shell.app().last_menu_command(),
            Some(kosmo_sdk::kosmo_ui::UNDO)
        );
        assert!(
            platform.destroyed.contains(&popup),
            "persistent CalcAuxSurfaces must destroy Popup surface on call 2"
        );
    }

    #[test]
    fn step_aux_surfaces_preserves_unmatched_close_requests_and_uses_exact_closed_ids() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let mut owner_aux = CalcAuxSurfaces::new(platform.caps().output());
        let mut foreign_aux = CalcAuxSurfaces::new(platform.caps().output());
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));

        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        run_to_idle(&mut shell, &mut platform, main, &mut owner_aux).expect("initial settle");
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        run_to_idle(&mut shell, &mut platform, main, &mut owner_aux).expect("open popup");
        let popup = owner_aux.popup_surface().expect("popup surface 2");
        assert_eq!(popup.get(), 2);

        // A `SurfaceClosed` for surface 20 must NEVER prefix-match popup surface 2.
        platform.push(PlatformEvent::SurfaceClosed {
            surface: SurfaceId::new(20),
        });
        let end_20 = shell.run_round(&mut platform, None).expect("close 20");
        assert!(end_20.closed_surfaces.contains(&SurfaceId::new(20)));
        assert!(!step_aux_surfaces(
            &mut owner_aux,
            &mut shell,
            &mut platform,
            main,
            &end_20
        ));
        assert_eq!(owner_aux.popup_surface(), Some(popup));
        assert!(shell.app().active_menu().is_some());

        // Queue a close request for `popup`, run an unmatched `foreign_aux`,
        // and assert the close request is NOT dropped before `owner_aux` runs.
        shell.app_mut().close_context_menu();
        assert_eq!(shell.app().pending_menu_close_request(), Some(popup));
        let idle_end = shell.run_round(&mut platform, None).expect("idle round");
        let _ = step_aux_surfaces(&mut foreign_aux, &mut shell, &mut platform, main, &idle_end);
        assert_eq!(
            shell.app().pending_menu_close_request(),
            Some(popup),
            "unmatched CalcAuxSurfaces must not silently consume menu close request"
        );
        assert!(step_aux_surfaces(
            &mut owner_aux,
            &mut shell,
            &mut platform,
            main,
            &idle_end
        ));
        assert_eq!(owner_aux.popup_surface(), None);
        assert!(platform.destroyed.contains(&popup));
    }

    #[test]
    fn same_batch_tab_and_enter_on_clear_dialog_confirms_and_cancels_without_lag() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let mut aux = CalcAuxSurfaces::new(platform.caps().output());
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));

        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("initial");
        platform.push_key(main, stamp1, 0x1E, KeyMeaning::Char('1'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x2E, KeyMeaning::Char('+'), ModSet::EMPTY);
        platform.push_key(main, stamp1, 0x1F, KeyMeaning::Char('2'), ModSet::EMPTY);
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("type 1+2");

        // Helper closure: open Clear Input dialog via Ctrl+M -> 4x Down -> Enter.
        let open_dialog = |shell: &mut Shell<Calculator<ControllableBackend>>,
                           platform: &mut AuxTestPlatform,
                           aux: &mut CalcAuxSurfaces,
                           main_gen: u64,
                           popup_gen: u64,
                           dlg_gen: u64| {
            let m_stamp = Stamp::new(Epoch::new(1), FocusGen::new(main_gen));
            platform.push(PlatformEvent::FocusIn {
                surface: main,
                stamp: m_stamp,
            });
            platform.push_key(
                main,
                m_stamp,
                0x10,
                KeyMeaning::Char('m'),
                ModSet::from_bits(0x01),
            );
            run_to_idle(shell, platform, main, aux).expect("open popup");
            let popup = aux.popup_surface().expect("popup");
            let p_stamp = Stamp::new(Epoch::new(1), FocusGen::new(popup_gen));
            platform.push(PlatformEvent::FocusIn {
                surface: popup,
                stamp: p_stamp,
            });
            for _ in 0..4 {
                platform.push_key(
                    popup,
                    p_stamp,
                    0x51,
                    KeyMeaning::Named(NamedKey::DOWN),
                    ModSet::EMPTY,
                );
            }
            platform.push_key(
                popup,
                p_stamp,
                0x28,
                KeyMeaning::Named(NamedKey::EXECUTE),
                ModSet::EMPTY,
            );
            run_to_idle(shell, platform, main, aux).expect("open clear dialog");
            let dlg = aux.dialog_surface().expect("dialog");
            let d_stamp = Stamp::new(Epoch::new(1), FocusGen::new(dlg_gen));
            platform.push(PlatformEvent::FocusIn {
                surface: dlg,
                stamp: d_stamp,
            });
            run_to_idle(shell, platform, main, aux).expect("focus dialog");
            (dlg, d_stamp)
        };

        // Case A: starting on Clear (btn=0), send [Tab, Enter] in the SAME batch ->
        // focus moves to Cancel and activates Cancel (`DISMISS_OVERLAY`), preserving `1+2`.
        let (dlg1, d1_stamp) = open_dialog(&mut shell, &mut platform, &mut aux, 2, 3, 4);
        assert_eq!(
            shell.app().active_dialog().map(|d| d.focused_button()),
            Some(0)
        );
        platform.push_key(
            dlg1,
            d1_stamp,
            0x30,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        );
        platform.push_key(
            dlg1,
            d1_stamp,
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("same-batch cancel");
        assert_eq!(shell.app().last_dialog_outcome(), Some("cancelled"));
        assert!(!shell.app().scratchpad().line().items().is_empty());

        // Case B: move to Cancel (btn=1) in round 1, then send [Tab, Enter] in the
        // SAME batch in round 2 -> focus wraps back to Clear and confirms without 1-round lag!
        let (dlg2, d2_stamp) = open_dialog(&mut shell, &mut platform, &mut aux, 5, 6, 7);
        platform.push_key(
            dlg2,
            d2_stamp,
            0x30,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("tab to cancel");
        assert_eq!(
            shell.app().active_dialog().map(|d| d.focused_button()),
            Some(1)
        );
        platform.push_key(
            dlg2,
            d2_stamp,
            0x30,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        );
        platform.push_key(
            dlg2,
            d2_stamp,
            0x28,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("same-batch confirm");
        assert_eq!(shell.app().last_dialog_outcome(), Some("confirmed"));
        assert!(shell.app().scratchpad().line().items().is_empty());
    }

    #[test]
    fn default_popup_size_and_scroll_keep_every_menu_row_inside_viewport() {
        let controllable = ControllableBackend::new();
        let layer = JobLayer::new(controllable, Box::new(StillClock));
        let jobs = Jobs::new(layer).expect("open job session");
        let app = Calculator::new(jobs.session());
        let mut shell = Shell::new(app, jobs);
        let mut platform = AuxTestPlatform::new();
        let main = platform
            .create_surface(main_surface().expect("main surface"))
            .expect("create main");
        let mut aux = CalcAuxSurfaces::new(platform.caps().output());
        let stamp1 = Stamp::new(Epoch::new(1), FocusGen::new(1));

        platform.push(PlatformEvent::FocusIn {
            surface: main,
            stamp: stamp1,
        });
        platform.push_key(main, stamp1, 0x1E, KeyMeaning::Char('1'), ModSet::EMPTY);
        platform.push_key(
            main,
            stamp1,
            0x10,
            KeyMeaning::Char('m'),
            ModSet::from_bits(0x01),
        );
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("open default popup");
        let popup = aux.popup_surface().expect("popup");
        let sz = shell.size(popup).expect("configured popup size");
        assert_eq!((sz.width(), sz.height()), DEFAULT_POPUP_SIZE);

        let popup_stamp = Stamp::new(Epoch::new(1), FocusGen::new(2));
        platform.push(PlatformEvent::FocusIn {
            surface: popup,
            stamp: popup_stamp,
        });
        run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("focus popup");

        // Step across all interactive items (Evaluate..Clear History) and verify
        // the highlighted row's scrolled bounds always sit inside [0, sz.height()].
        let menu = shell.app().active_menu().expect("open menu").open().model();
        let items = menu.items().iter().filter(|item| !item.is_separator());
        let count = items.count();
        assert_eq!(count, 12);
        for step in 0..count {
            if step > 0 {
                platform.push_key(
                    popup,
                    popup_stamp,
                    0x51,
                    KeyMeaning::Named(NamedKey::DOWN),
                    ModSet::EMPTY,
                );
                run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("step down");
            }
            let sel = shell
                .app()
                .active_menu()
                .and_then(|m| m.open().selected_root())
                .expect("selected root");
            let st = shell.runtime().surface_tree(popup).expect("popup tree");
            let layout = shell.runtime().layout(popup).expect("popup layout");
            let scroll_root = st.root().expect("scroll root");
            let menu_node = st.children(scroll_root)[0];
            let row_widget = st.children(menu_node)[sel];
            let boxes = layout.boxes();
            let mut idx = boxes
                .iter()
                .position(|b| b.widget == row_widget)
                .expect("row box");
            let row_h = boxes[idx].size.height().units();
            let mut abs_y = boxes[idx].position.y.units();
            while let Some(p) = boxes[idx].parent {
                abs_y = abs_y
                    .saturating_add(boxes[p].position.y.units())
                    .saturating_sub(boxes[p].scroll.y.units());
                idx = p;
            }
            let y0 = abs_y >> 6;
            let y1 = (abs_y + row_h) >> 6;
            assert!(
                y0 >= 0 && y1 <= sz.height() as i32,
                "row index {sel} clipped outside default popup height {}: [{y0}..{y1}]",
                sz.height()
            );
        }
    }

    /// The lists of commands: the context menu, its submenus that select the
    /// operation and how results are shown, and the palette. The menu of an entry has
    /// one submenu, which is the first of them here.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum List {
        Menu,
        Submenu,
        Display,
        Palette,
    }

    /// A new calculator with one of its lists open and focused.
    struct Opened {
        shell: Shell<Calculator<ControllableBackend>>,
        platform: AuxTestPlatform,
        aux: CalcAuxSurfaces,
        main: SurfaceId,
        list: List,
        popup: SurfaceId,
    }

    impl Opened {
        /// Opens `list` in a popup of its own size, or of `size`.
        fn new(list: List, tier: FontTier, locale: Locale, size: Option<(u32, u32)>) -> Opened {
            Opened::with_entry(false, list, tier, locale, size)
        }

        /// The same with an entry of the history selected if `is_selected`, so
        /// that the menu is that of the entry.
        fn with_entry(
            is_selected: bool,
            list: List,
            tier: FontTier,
            locale: Locale,
            size: Option<(u32, u32)>,
        ) -> Opened {
            let mut backend = ControllableBackend::new();
            backend.plan(0, one());
            let layer = JobLayer::new(backend, Box::new(StillClock));
            let jobs = Jobs::new(layer).expect("open job session");
            let mut app = Calculator::new(jobs.session());
            app.set_locale(locale);
            app.set_appearance(Appearance::new(ContrastMode::Standard, tier));
            let mut shell = Shell::new(app, jobs);
            let mut platform = AuxTestPlatform::new();
            let main = platform
                .create_surface(main_surface().expect("main surface"))
                .expect("create main");
            let mut aux = CalcAuxSurfaces::new(platform.caps().output());
            if let Some((width, height)) = size {
                aux.set_popup_size(width, height);
                aux.set_palette_size(width, height);
            }
            let stamp = Stamp::new(Epoch::new(1), FocusGen::new(1));
            platform.push(PlatformEvent::FocusIn {
                surface: main,
                stamp,
            });
            if is_selected {
                run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("the first view");
                let named = KeyMeaning::Named;
                for (usage, key) in [
                    (0x1e, KeyMeaning::Char('1')),
                    (0x28, named(NamedKey::EXECUTE)),
                    (0x51, named(NamedKey::DOWN)),
                ] {
                    platform.push_key(main, stamp, usage, key, ModSet::EMPTY);
                    // The shell asks for the end of the job at its next deadline.
                    for _ in 0..4 {
                        let deadline = shell.next_deadline();
                        platform.now = platform.now.max(deadline.unwrap_or(MonoTime::ZERO));
                        let end = shell.run_round(&mut platform, deadline).expect("a round");
                        let _ = step_aux_surfaces(&mut aux, &mut shell, &mut platform, main, &end);
                    }
                }
            }
            assert_eq!(shell.app().focused_history_entry().is_some(), is_selected);
            let (usage, letter) = match list {
                List::Menu | List::Submenu | List::Display => (0x10, 'm'),
                List::Palette => (0x13, 'p'),
            };
            platform.push_key(
                main,
                stamp,
                usage,
                KeyMeaning::Char(letter),
                ModSet::from_bits(0x01),
            );
            run_to_idle(&mut shell, &mut platform, main, &mut aux).expect("open the popup");
            let popup = match list {
                List::Menu | List::Submenu | List::Display => aux.popup_surface(),
                List::Palette => aux.palette_surface(),
            }
            .expect("popup");
            platform.push(PlatformEvent::FocusIn {
                surface: popup,
                stamp: Stamp::new(Epoch::new(1), FocusGen::new(2)),
            });
            let mut opened = Opened {
                shell,
                platform,
                aux,
                main,
                list,
                popup,
            };
            if matches!(list, List::Submenu | List::Display) {
                let is_first = list == List::Submenu && !is_selected;
                opened.press(0x51, NamedKey::DOWN, if is_first { 5 } else { 6 });
                opened.press(0x4f, NamedKey::RIGHT, 1);
            }
            opened.settle();
            opened
        }

        /// Queues `times` presses of `key`, which one round takes together.
        fn press(&mut self, usage: u16, key: NamedKey, times: usize) {
            for _ in 0..times {
                self.platform.push_key(
                    self.popup,
                    Stamp::new(Epoch::new(1), FocusGen::new(2)),
                    usage,
                    KeyMeaning::Named(key),
                    ModSet::EMPTY,
                );
            }
        }

        fn settle(&mut self) {
            run_to_idle(
                &mut self.shell,
                &mut self.platform,
                self.main,
                &mut self.aux,
            )
            .expect("idle");
        }

        /// Runs one round and the step of the driver after it.
        fn round(&mut self) {
            let deadline = self.shell.next_deadline();
            let end = self
                .shell
                .run_round(&mut self.platform, deadline)
                .expect("a round");
            let _ = step_aux_surfaces(
                &mut self.aux,
                &mut self.shell,
                &mut self.platform,
                self.main,
                &end,
            );
        }

        /// The index of the selected entry among those of the list.
        fn selected(&self) -> Option<usize> {
            self.selected_in(self.list)
        }

        fn selected_in(&self, list: List) -> Option<usize> {
            let app = self.shell.app();
            match list {
                List::Menu => app.active_menu()?.open().selected_root(),
                List::Submenu | List::Display => app.active_menu()?.open().open_submenu()?.1,
                List::Palette => app.active_palette()?.open().selected_index(),
            }
        }

        /// The box of the scroll view of `list`, by its index.
        fn scroll_view(&self, list: List) -> usize {
            let tree = self.shell.runtime().surface_tree(self.popup).expect("tree");
            let layout = self.shell.runtime().layout(self.popup).expect("layout");
            let root = tree.root().expect("root");
            // Beside or above an open submenu, the menu is not the root.
            let widget = match list {
                List::Menu if matches!(tree.control(root), Some(Part::Flex(_))) => {
                    tree.children(root)[0]
                }
                List::Menu | List::Palette => root,
                List::Submenu | List::Display => tree.children(root)[1],
            };
            let mut boxes = layout.boxes().iter();
            boxes.position(|b| b.widget == widget).expect("box")
        }

        /// The scroll view of the list: its name, and its offset and its height
        /// in 1/64 pixels.
        fn scroll(&self) -> (&str, i32, i32) {
            let tree = self.shell.runtime().surface_tree(self.popup).expect("tree");
            let layout = self.shell.runtime().layout(self.popup).expect("layout");
            let found = &layout.boxes()[self.scroll_view(self.list)];
            let Some(Part::MenuScroll(view)) = tree.control(found.widget) else {
                panic!("the list is in no scroll view");
            };
            let height = found.size.height().units();
            (view.name(), found.scroll.y.units(), height)
        }

        /// Whether the open submenu is below the menu; otherwise it is beside it.
        fn submenu_is_below(&self) -> bool {
            let layout = self.shell.runtime().layout(self.popup).expect("layout");
            let place = |list| layout.boxes()[self.scroll_view(list)].position;
            let (menu, submenu) = (place(List::Menu), place(List::Submenu));
            assert_ne!(menu.x == submenu.x, menu.y == submenu.y);
            menu.x == submenu.x
        }

        /// The texts of the popup with a word that is wider than their place,
        /// which cuts off its end.
        fn cut_off(&self) -> Vec<&str> {
            let tree = self.shell.runtime().surface_tree(self.popup).expect("tree");
            let layout = self.shell.runtime().layout(self.popup).expect("layout");
            let wide = layout.boxes().iter().filter(|b| b.overflow.x);
            wide.filter_map(|b| match tree.control(b.widget) {
                Some(Part::Label(label)) => Some(label.text()),
                _ => None,
            })
            .collect()
        }

        /// Gives the popup another size, as a platform does.
        fn resize(&mut self, width: u32, height: u32) {
            let desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul)
                .expect("valid desc");
            let bytes = vec![0; usize::try_from(desc.byte_len()).expect("len")];
            self.platform.surfaces.insert(self.popup, (desc, bytes));
            self.platform.push(PlatformEvent::Configure {
                surface: self.popup,
                size: PixelSize::new(width, height).expect("valid size"),
            });
        }

        /// The upper and lower edges in the popup, in 1/64 pixels, of the row of
        /// the selected entry, or of the label `text` in it.
        fn edges(&self, text: Option<&str>) -> Option<(i32, i32)> {
            self.edges_in(self.list, text)
        }

        fn edges_in(&self, list: List, text: Option<&str>) -> Option<(i32, i32)> {
            let tree = self.shell.runtime().surface_tree(self.popup)?;
            let boxes = self.shell.runtime().layout(self.popup)?.boxes();
            let panel = *tree
                .children(boxes[self.scroll_view(list)].widget)
                .first()?;
            let rows = match list {
                List::Menu | List::Submenu | List::Display => panel,
                List::Palette => *tree.children(panel).get(1)?,
            };
            let mut found = *tree.children(rows).get(self.selected_in(list)?)?;
            if let Some(text) = text {
                let mut open = vec![found];
                found = loop {
                    let widget = open.pop()?;
                    if matches!(tree.control(widget), Some(Part::Label(l)) if l.text() == text) {
                        break widget;
                    }
                    open.extend(tree.children(widget).iter().copied());
                };
            }
            let mut at = boxes.iter().position(|b| b.widget == found)?;
            let height = boxes[at].size.height().units();
            let mut top = boxes[at].position.y.units();
            while let Some(parent) = boxes[at].parent {
                top += boxes[parent].position.y.units() - boxes[parent].scroll.y.units();
                at = parent;
            }
            Some((top, top + height))
        }

        /// Whether these edges are both in the popup, and in the part of it that
        /// shows the list.
        fn shows(&self, edges: (i32, i32)) -> bool {
            self.shows_in(self.list, edges)
        }

        fn shows_in(&self, list: List, (top, bottom): (i32, i32)) -> bool {
            let size = self.shell.size(self.popup).expect("configured popup size");
            let boxes = self.shell.runtime().layout(self.popup).expect("layout");
            let view = &boxes.boxes()[self.scroll_view(list)];
            let start = view.position.y.units();
            let end = start + view.size.height().units();
            top >= start && bottom <= end && end <= size.height() as i32 * 64
        }
    }

    #[test]
    fn a_selected_row_is_whole_in_the_popup_at_each_font_tier_and_in_both_languages() {
        // Three entries, of which the last is the last that can be selected: how
        // many steps down from the one before, its index, and why it is disabled.
        let mut cut_off = Vec::new();
        let empty = Some(("The line is empty", "Die Zeile ist leer"));
        let no_entry = Some(("No entry is selected", "Kein Eintrag ist ausgewählt"));
        let no_history = Some(("The history is empty", "Der Verlauf ist leer"));
        let not_supported = Some((
            "Not supported by this version of kalyx",
            "Diese Version von kalyx unterstützt das nicht",
        ));
        for (at_entry, list, rows) in [
            (
                false,
                List::Menu,
                [(0, 0, empty), (5, 6, None), (6, 14, no_history)],
            ),
            (
                false,
                List::Submenu,
                [(0, 0, None), (3, 3, None), (3, 6, None)],
            ),
            (
                false,
                List::Display,
                [(0, 0, None), (8, 9, None), (6, 16, not_supported)],
            ),
            (true, List::Menu, [(0, 0, None), (3, 3, None), (3, 8, None)]),
            (
                true,
                List::Submenu,
                [(0, 0, None), (2, 2, None), (1, 3, None)],
            ),
            (
                false,
                List::Palette,
                [(0, 0, None), (5, 5, None), (40, 45, no_entry)],
            ),
        ] {
            for tier in FontTier::ALL {
                for locale in [Locale::En, Locale::De] {
                    let mut opened = Opened::with_entry(at_entry, list, tier, locale, None);
                    let case = format!("{at_entry} {list:?} {tier:?} {locale:?}");
                    let german = locale == Locale::De;
                    let texts = opened.cut_off().into_iter().map(str::to_owned);
                    cut_off.extend(texts.map(|text| (at_entry, list, tier, locale, text)));
                    if list == List::Menu {
                        let name = if german {
                            "Rechnermenü"
                        } else {
                            "Calculator menu"
                        };
                        assert_eq!(opened.scroll().0, name);
                    }
                    if matches!(list, List::Submenu | List::Display) {
                        // The popup grows with the font as far as the window
                        // goes, which is 480 pixels wide here. At the largest
                        // tier half of that is too narrow for the German names.
                        assert_eq!(
                            opened.submenu_is_below(),
                            tier == FontTier::Double,
                            "{case}"
                        );
                        let row = opened.edges_in(List::Menu, None).expect("the row");
                        assert!(opened.shows_in(List::Menu, row), "{case}: {row:?}");
                    }
                    for (steps, index, reason) in rows {
                        opened.press(0x51, NamedKey::DOWN, steps);
                        opened.settle();
                        assert_eq!(opened.selected(), Some(index), "{case}");
                        let row = opened.edges(None).expect("the row");
                        assert!(opened.shows(row), "{case}: row {index} at {row:?}");
                        if let Some((en, de)) = reason {
                            let text = if german { de } else { en };
                            let line = opened.edges(Some(text)).expect(text);
                            assert!(opened.shows(line), "{case}: {text} at {line:?}");
                        }
                        // `Clear History` has its long shortcut below it.
                        if list == List::Menu && index == if at_entry { 3 } else { 14 } {
                            let line = opened.edges(Some("Ctrl+Shift+Backspace"));
                            assert!(opened.shows(line.expect("a shortcut")), "{case}");
                        }
                    }
                }
            }
        }
        assert_eq!(cut_off, Vec::new());
    }

    #[test]
    fn an_open_submenu_goes_below_the_menu_while_the_popup_is_too_narrow() {
        let size = |width| Some((width, 184));
        for tier in FontTier::ALL {
            let appearance = Appearance::new(ContrastMode::Standard, tier);
            let wide = menu_popup_width(appearance);
            let mut opened = Opened::new(List::Submenu, tier, Locale::De, size(wide));
            opened.press(0x51, NamedKey::DOWN, 6);
            opened.settle();
            for (width, below) in [(wide, false), (wide - 1, true), (wide, false)] {
                opened.resize(width, 184);
                opened.settle();
                assert_eq!(opened.submenu_is_below(), below, "{tier:?} {width}");
                assert_eq!(opened.cut_off(), Vec::<&str>::new(), "{tier:?} {width}");
                // Both lists show their selection after each change.
                for list in [List::Menu, List::Submenu] {
                    let row = opened.edges_in(list, None).expect("the row");
                    let shown = opened.shows_in(list, row);
                    assert!(shown, "{tier:?} {width} {list:?}: {row:?}");
                }
            }
        }
    }

    #[test]
    fn the_first_view_of_a_submenu_below_the_menu_shows_the_selected_row() {
        // No English name wraps over the whole width, so the estimate counts the
        // lines of each row right.
        let size = Some((480, 184));
        let mut opened = Opened::new(List::Submenu, FontTier::Double, Locale::En, size);
        assert!(opened.submenu_is_below());
        for step in 0..7 {
            if step > 0 {
                opened.press(0x51, NamedKey::DOWN, 1);
                opened.round();
            }
            assert_eq!(opened.selected(), Some(step));
            let estimate = opened.scroll().1;
            let row = opened.edges(None).expect("the row");
            assert!(opened.shows(row), "row {step}: {row:?}");
            opened.settle();
            assert_eq!(opened.scroll().1, estimate, "row {step}");
        }
    }

    #[test]
    fn a_text_that_wraps_above_the_selection_scrolls_the_list_once_more_and_only_then() {
        // At the largest tier the German reason of Undo takes two lines in the
        // menu, and so do the names of two operations in a palette that is as
        // narrow, and those of some in the submenu. The estimate counts one line
        // for each.
        for (list, steps) in [(List::Menu, 5), (List::Submenu, 3), (List::Palette, 5)] {
            let mut opened = Opened::new(list, FontTier::Double, Locale::De, Some((320, 184)));
            opened.press(0x51, NamedKey::DOWN, steps);
            let mut seen: Vec<(i32, bool)> = Vec::new();
            for _ in 0..6 {
                opened.round();
                let row = opened.edges(None).expect("the row");
                let now = (opened.scroll().1, opened.shows(row));
                if seen.last() != Some(&now) {
                    seen.push(now);
                }
            }
            let [(estimate, false), (corrected, true)] = seen[..] else {
                panic!("{list:?}: {seen:?}");
            };
            assert!(estimate < corrected, "{list:?}: {seen:?}");

            // The driver leaves the list where the user scrolls it to, also when
            // the view is built again.
            opened.press(0x4b, NamedKey::PAGE_UP, 1);
            opened.settle();
            opened.shell.runtime_mut().mark_view_dirty();
            opened.settle();
            let (_, scrolled, page) = opened.scroll();
            assert_eq!(scrolled, (corrected - page).max(0), "{list:?}");
            let row = opened.edges(None).expect("the row");
            assert!(!opened.shows(row), "{list:?}");

            // The next selection is shown whole again.
            opened.press(0x51, NamedKey::DOWN, 1);
            opened.settle();
            let row = opened.edges(None).expect("the row");
            assert!(opened.shows(row), "{list:?}: {row:?}");
        }
    }

    #[test]
    fn a_row_higher_than_the_popup_shows_its_beginning() {
        // At the largest tier a row with a reason is 76 pixels high, and more
        // where the reason wraps, as that of the third row does in German. On a
        // new calculator the first five rows have one.
        let size = Some((320, 70));
        let mut opened = Opened::new(List::Menu, FontTier::Double, Locale::De, size);
        for index in 0..5 {
            assert_eq!(opened.selected(), Some(index));
            let (top, bottom) = opened.edges(None).expect("the row");
            assert_eq!(top, 0, "row {index}");
            assert!(bottom > 70 * 64, "row {index} ends at {bottom}");
            opened.press(0x51, NamedKey::DOWN, 1);
            opened.settle();
        }
    }

    #[test]
    fn a_list_shows_its_selection_when_the_font_tier_or_its_size_changes_while_it_is_open() {
        // At the largest tier more texts above the selection wrap than at the
        // standard one.
        for list in [List::Menu, List::Submenu, List::Palette] {
            let size = Some((320, 184));
            let mut opened = Opened::new(list, FontTier::Standard, Locale::De, size);
            opened.press(0x51, NamedKey::DOWN, 5);
            opened.settle();
            let row = opened.edges(None).expect("the row");
            assert!(opened.shows(row), "{list:?}: {row:?}");

            let largest = Appearance::new(ContrastMode::Standard, FontTier::Double);
            opened.shell.app_mut().set_appearance(largest);
            opened.shell.runtime_mut().mark_view_dirty();
            opened.settle();
            let changed = opened.edges(None).expect("the row");
            assert!(changed.1 - changed.0 > row.1 - row.0, "{list:?}");
            assert!(opened.shows(changed), "{list:?}: {changed:?}");

            opened.resize(320, 150);
            opened.settle();
            let lower = opened.edges(None).expect("the row");
            assert!(opened.shows(lower), "{list:?}: {lower:?}");
        }
    }

    #[test]
    fn the_menu_popup_is_as_high_as_its_rows_and_as_wide_as_the_font_asks() {
        let bounds = PixelSize::new(1_024, 768).expect("valid size");
        let size = |long: usize, reasons: usize, tier: FontTier| {
            let command = |nth: usize| {
                let key = if nth < long {
                    "Ctrl+Shift+Backspace"
                } else {
                    "Ctrl+Z"
                };
                let state = CommandState::new(UNDO, "Undo").shortcut(Some(key.to_owned()));
                if nth < reasons {
                    MenuItem::action(state.disabled_because("Nothing to undo"))
                } else {
                    MenuItem::action(state)
                }
            };
            let mut items: Vec<MenuItem> = (0..7).map(command).collect();
            items.extend([
                MenuItem::Separator,
                MenuItem::submenu("Operation", true, Vec::new()),
                MenuItem::Separator,
            ]);
            let model = MenuModel::new("Calculator", items).expect("one level of submenus");
            let appearance = Appearance::new(ContrastMode::Standard, tier);
            preferred_popup_size(&model, appearance, bounds)
        };
        // 26 pixels around the rows, 30 for each of the eight, 4 for each of the
        // two separators, and 15 for each reason and each long shortcut.
        assert_eq!(size(0, 0, FontTier::Standard), (320, 274));
        assert_eq!(size(0, 4, FontTier::Standard), (320, 334));
        assert_eq!(size(5, 4, FontTier::Standard), (320, 409));
        // At twice the font size these are 40, 49, 4 and 29, and the popup is
        // twice as wide.
        assert_eq!(size(0, 0, FontTier::Double), (640, 440));
        assert_eq!(size(0, 4, FontTier::Double), (640, 556));
        assert_eq!(size(1, 4, FontTier::Double), (640, 585));
    }
}
