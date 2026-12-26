//! Deterministic status-bar rendering built directly on the `kosmo-sdk`
//! framework controls, text, layout, and CPU rasterization pipeline.

use kosmo_client::ShellStopOutcome;
use kosmo_sdk::kosmo_controls::{Label, Stack, State as ControlState};
use kosmo_sdk::kosmo_platform::PixelSize;
use kosmo_sdk::kosmo_platform::accesskit;
use kosmo_sdk::kosmo_render::{
    Color, Command, DisplayList, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_sdk::kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{BufferDesc, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_sdk::kosmo_ui::{
    App, Appearance, ColorToken, ContrastMode, Control, DrawContext, Font, FontSize, FontTier,
    Input, JobPort, Key, Kind, LayoutInput, LayoutTree, Message, Node, Out, Runtime, Space,
    SurfaceId, Tokens, View,
};

use crate::model::{
    DEFAULT_STATUS_BAR_HEIGHT, ShellPanelMode, ShellState, StatusPresentation,
    clamped_status_bar_height,
};

const STATUS_SURFACE: SurfaceId = SurfaceId::new(1);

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
enum BarControl {
    Stack(Stack),
    Label(Label),
}

impl Control<StatusBarApp> for BarControl {
    type State = ControlState;

    fn kind(&self) -> Kind {
        match self {
            Self::Stack(c) => Control::<StatusBarApp>::kind(c),
            Self::Label(c) => Control::<StatusBarApp>::kind(c),
        }
    }

    fn layout(&self, state: &ControlState) -> Node<'_> {
        match self {
            Self::Stack(c) => Control::<StatusBarApp>::layout(c, state),
            Self::Label(c) => Control::<StatusBarApp>::layout(c, state),
        }
    }

    fn scrolled(&self, offset: Fx, state: &mut ControlState) {
        match self {
            Self::Stack(c) => Control::<StatusBarApp>::scrolled(c, offset, state),
            Self::Label(c) => Control::<StatusBarApp>::scrolled(c, offset, state),
        }
    }

    fn accessibility(&self, state: &ControlState, node: &mut accesskit::Node) {
        match self {
            Self::Stack(c) => Control::<StatusBarApp>::accessibility(c, state, node),
            Self::Label(c) => Control::<StatusBarApp>::accessibility(c, state, node),
        }
    }

    fn draw(&self, cx: &mut DrawContext<'_, ControlState>) {
        match self {
            Self::Stack(c) => Control::<StatusBarApp>::draw(c, cx),
            Self::Label(c) => Control::<StatusBarApp>::draw(c, cx),
        }
    }
}

struct StatusBarApp {
    text: String,
    text_color: ColorToken,
}

impl App for StatusBarApp {
    type Message = ();
    type Control = BarControl;
    type Port = NoJobs;

    fn update(&mut self, _: Message<Self>, _: &mut Out<Self>) {}

    fn view(&self) -> View<BarControl> {
        let label = Label::new(self.text.as_str())
            .font(Font::Sans)
            .size(FontSize::Small)
            .color(self.text_color);
        let row = Stack::row().padding(Space::S);
        View::new(Key::new(0), BarControl::Stack(row))
            .child(View::new(Key::new(1), BarControl::Label(label)))
    }
}

const fn palette_for(presentation: StatusPresentation) -> (Color, Color, ColorToken) {
    match presentation {
        StatusPresentation::Empty => (
            Color::opaque(0xEA, 0xEE, 0xF2),
            Color::opaque(0xB8, 0xC2, 0xCC),
            ColorToken::TextSecondary,
        ),
        StatusPresentation::Starting => (
            Color::opaque(0xDC, 0xEA, 0xFC),
            Color::opaque(0x1F, 0x5F, 0xBF),
            ColorToken::Accent,
        ),
        StatusPresentation::Running => (
            Color::opaque(0xF4, 0xF6, 0xF8),
            Color::opaque(0x9A, 0xA5, 0xB1),
            ColorToken::Text,
        ),
        StatusPresentation::Unresponsive => (
            Color::opaque(0xFC, 0xDC, 0xDC),
            Color::opaque(0xB3, 0x26, 0x1E),
            ColorToken::Error,
        ),
        StatusPresentation::Exited => (
            Color::opaque(0xF5, 0xEC, 0xD7),
            Color::opaque(0xB0, 0x89, 0x3A),
            ColorToken::TextSecondary,
        ),
    }
}

/// Computes the status-bar logical height in pixels for `appearance` on an
/// output of `output_height` pixels.
///
/// At [`FontTier::Standard`] this matches [`clamped_status_bar_height`]
/// (`24` px on standard outputs). Larger font tiers expand the bar height
/// cleanly from [`Tokens::for_appearance`] so status text fits with zero
/// vertical overflow through [`FontTier::Double`] (`200%`).
pub fn status_bar_height_for_appearance(appearance: Appearance, output_height: u32) -> u32 {
    if output_height <= 1 {
        return output_height;
    }
    let max_bar = output_height - 1;
    if appearance.font_tier == FontTier::Standard {
        return clamped_status_bar_height(output_height);
    }
    let tokens = Tokens::for_appearance(appearance);
    let unit = Fx::from_pixels(1).map_or(64, Fx::units).max(1);
    let to_px = |fx: Fx| u32::try_from(fx.units().saturating_add(unit - 1) / unit).unwrap_or(0);
    let line_h = tokens.line_height(FontSize::Small).map_or(16, to_px);
    let pad = to_px(tokens.space(Space::S));
    let desired = line_h
        .saturating_add(pad.saturating_mul(2))
        .saturating_add(2)
        .max(DEFAULT_STATUS_BAR_HEIGHT);
    desired.min(max_bar)
}

/// Computes a token-scaled size for a shell system dialog under `appearance`,
/// keeping `base_size` exact at [`FontTier::Standard`] while expanding larger
/// tiers, clamped inside the output area below `bar_y`. When the unwrapped
/// dialog layout overflows the clamped viewport, the dialog wraps itself in a
/// vertical `ScrollView` scrolled to keep the focused button visible with zero
/// overflow through [`FontTier::Double`] (`200%`).
pub fn preferred_system_dialog_size(
    appearance: Appearance,
    base_size: (u32, u32),
    output_size: (u32, u32),
    bar_y: u32,
) -> (u32, u32) {
    let max_w = output_size.0.saturating_sub(16).max(1);
    let max_h = output_size
        .1
        .saturating_sub(bar_y)
        .saturating_sub(16)
        .max(1);
    if appearance.font_tier == FontTier::Standard {
        return (base_size.0.min(max_w), base_size.1.min(max_h));
    }
    let scale = u32::from(appearance.font_tier.percent());
    let scaled_w = base_size.0.saturating_mul(scale).saturating_add(99) / 100;
    let scaled_h = base_size.1.saturating_mul(scale).saturating_add(99) / 100;
    (
        scaled_w.max(base_size.0).min(max_w),
        scaled_h.max(base_size.1).min(max_h),
    )
}

/// Computes a token-scaled size for a shell context-menu overlay under
/// `appearance`, keeping `base_size` exact at [`FontTier::Standard`] while
/// expanding larger tiers, clamped inside the output area below `bar_y`. When
/// the unwrapped side-by-side menu layout overflows the clamped viewport, each
/// pane wraps itself in a vertical `ScrollView` scrolled to keep the selected
/// row visible with zero overflow through [`FontTier::Double`] (`200%`).
pub fn preferred_menu_size(
    appearance: Appearance,
    base_size: (u32, u32),
    output_size: (u32, u32),
    bar_y: u32,
) -> (u32, u32) {
    preferred_system_dialog_size(appearance, base_size, output_size, bar_y)
}

/// Returns a diagnostic string when any box in `layout` reports axis overflow
/// or extends beyond its non-scroll parent or `(surface_w, surface_h)`, or
/// `None` when the entire layout fits cleanly.
pub fn layout_overflow_detail(
    layout: &LayoutTree,
    surface_w: u32,
    surface_h: u32,
) -> Option<String> {
    let surf_w = Fx::from_pixels(i32::try_from(surface_w).unwrap_or(i32::MAX)).unwrap_or(Fx::ZERO);
    let surf_h = Fx::from_pixels(i32::try_from(surface_h).unwrap_or(i32::MAX)).unwrap_or(Fx::ZERO);
    let boxes = layout.boxes();
    for (idx, b) in boxes.iter().enumerate() {
        if b.overflow.x || b.overflow.y {
            return Some(format!(
                "box[{idx}] kind={} overflow=({},{})",
                b.kind.name(),
                b.overflow.x,
                b.overflow.y
            ));
        }
        let Some(right) = b.position.x.checked_add(b.size.width()) else {
            return Some(format!("box[{idx}] kind={} right overflow", b.kind.name()));
        };
        let Some(bottom) = b.position.y.checked_add(b.size.height()) else {
            return Some(format!("box[{idx}] kind={} bottom overflow", b.kind.name()));
        };
        if let Some(parent_idx) = b.parent
            && let Some(parent) = boxes.get(parent_idx)
        {
            // The history of the calculator scrolls too.
            let is_scroll = matches!(parent.kind.name(), "scroll" | "history");
            if !is_scroll {
                if b.position.x < Fx::ZERO
                    || b.position.y < Fx::ZERO
                    || right > parent.size.width()
                    || bottom > parent.size.height()
                {
                    return Some(format!(
                        "box[{idx}] kind={} pos=({:?},{:?}) size=({:?},{:?}) exceeds parent[{parent_idx}] kind={} size=({:?},{:?})",
                        b.kind.name(),
                        b.position.x,
                        b.position.y,
                        b.size.width(),
                        b.size.height(),
                        parent.kind.name(),
                        parent.size.width(),
                        parent.size.height(),
                    ));
                }
            } else if b.position.x < Fx::ZERO || right > parent.size.width() {
                return Some(format!(
                    "box[{idx}] kind={} pos.x={:?} right={:?} exceeds scroll parent[{parent_idx}] width={:?}",
                    b.kind.name(),
                    b.position.x,
                    right,
                    parent.size.width(),
                ));
            }
        } else if b.position.x < Fx::ZERO
            || b.position.y < Fx::ZERO
            || right > surf_w
            || bottom > surf_h
        {
            return Some(format!(
                "root box[{idx}] kind={} pos=({:?},{:?}) size=({:?},{:?}) exceeds surface ({surface_w}x{surface_h})",
                b.kind.name(),
                b.position.x,
                b.position.y,
                b.size.width(),
                b.size.height(),
            ));
        }
    }
    None
}

/// Returns `true` when any box in `layout` reports axis overflow or extends
/// beyond its non-scroll parent or `(surface_w, surface_h)`.
pub fn layout_has_overflow(layout: &LayoutTree, surface_w: u32, surface_h: u32) -> bool {
    layout_overflow_detail(layout, surface_w, surface_h).is_some()
}

/// Deterministic CPU renderer for the shell's status-bar surface.
pub struct ShellRenderer {
    fonts: FontSet,
    rasterizer: VelloRasterizer,
    last_status_overflow: bool,
}

impl ShellRenderer {
    /// Initializes the renderer with the bundled framework fonts.
    pub fn new() -> Result<Self, String> {
        let fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES)
            .map_err(|err| format!("failed to initialize bundled font set: {err:?}"))?;
        Ok(Self {
            fonts,
            rasterizer: VelloRasterizer::new(),
            last_status_overflow: false,
        })
    }

    /// Whether the most recently rendered status-bar frame reported any layout overflow.
    pub const fn last_status_overflow(&self) -> bool {
        self.last_status_overflow
    }

    pub(crate) fn fonts_mut(&mut self) -> &mut FontSet {
        &mut self.fonts
    }

    pub(crate) fn rasterize_list(
        &mut self,
        width: u32,
        height: u32,
        display_list: &DisplayList,
        out_pixels: &mut [u8],
    ) -> Result<(), String> {
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "overlay stride overflow".to_owned())?;
        let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
            .map_err(|err| format!("invalid overlay buffer descriptor: {err:?}"))?;
        let expected_len = usize::try_from(desc.byte_len())
            .map_err(|_| "overlay byte length exceeds address space".to_owned())?;
        if out_pixels.len() < expected_len {
            return Err(format!(
                "destination buffer too small: got {}, need {expected_len}",
                out_pixels.len()
            ));
        }
        self.fonts
            .prepare(display_list, &mut self.rasterizer)
            .map_err(|err| format!("failed to prepare overlay glyphs: {err:?}"))?;
        let mut target = RenderTarget::new(desc)
            .ok_or_else(|| "failed to allocate overlay render target".to_owned())?;
        let whole = target.whole();
        self.rasterizer
            .render(
                display_list,
                &whole,
                self.fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("failed to rasterize overlay: {err:?}"))?;
        out_pixels[..expected_len].copy_from_slice(target.bytes());
        Ok(())
    }

    /// Renders the current [`ShellState`] into a tightly-packed
    /// `Rgba8Premul` pixel buffer sized for
    /// `(state.surface_width(), state.surface_height())`.
    pub fn render(&mut self, state: &ShellState, out_pixels: &mut [u8]) -> Result<(), String> {
        #[cfg(feature = "call-probes")]
        kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::render");
        let width = state.surface_width();
        let height = state.surface_height();
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "status bar stride overflow".to_owned())?;
        let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
            .map_err(|err| format!("invalid status bar buffer descriptor: {err:?}"))?;
        let expected_len = usize::try_from(desc.byte_len())
            .map_err(|_| "status bar byte length exceeds address space".to_owned())?;
        if out_pixels.len() < expected_len {
            return Err(format!(
                "destination buffer too small: got {}, need {expected_len}",
                out_pixels.len()
            ));
        }

        let presentation = state.presentation();
        let appearance = state.appearance();
        let tokens = Tokens::for_appearance(appearance);
        let (bg_color, divider_color, text_color) =
            if appearance.contrast == ContrastMode::HighContrast {
                let divider = match state.panel_mode() {
                    ShellPanelMode::EntryMenu { .. } => tokens.color(ColorToken::FocusRing),
                    ShellPanelMode::Idle => match presentation {
                        StatusPresentation::Unresponsive => tokens.color(ColorToken::Error),
                        _ => tokens.color(ColorToken::Border),
                    },
                };
                let fg = match presentation {
                    StatusPresentation::Unresponsive => ColorToken::Error,
                    _ => ColorToken::Text,
                };
                (tokens.color(ColorToken::Surface), divider, fg)
            } else {
                match state.panel_mode() {
                    ShellPanelMode::EntryMenu { .. } => (
                        Color::opaque(0xE8, 0xEE, 0xFC),
                        Color::opaque(0x2B, 0x57, 0x9A),
                        ColorToken::Accent,
                    ),
                    ShellPanelMode::Idle => match state.last_stop() {
                        Some((_, ShellStopOutcome::Accepted))
                            if matches!(
                                presentation,
                                StatusPresentation::Running | StatusPresentation::Empty
                            ) =>
                        {
                            (
                                Color::opaque(0xE6, 0xF4, 0xEA),
                                Color::opaque(0x1E, 0x7E, 0x34),
                                ColorToken::Text,
                            )
                        }
                        Some(_)
                            if matches!(
                                presentation,
                                StatusPresentation::Running | StatusPresentation::Empty
                            ) =>
                        {
                            (
                                Color::opaque(0xFC, 0xEC, 0xDC),
                                Color::opaque(0xB8, 0x5C, 0x00),
                                ColorToken::Error,
                            )
                        }
                        _ => palette_for(presentation),
                    },
                }
            };
        let mut app = StatusBarApp {
            text: state.status_text(),
            text_color,
        };

        let mut runtime = Runtime::new();
        let pixel_size = PixelSize::new(width, height)
            .ok_or_else(|| "invalid status bar pixel size".to_owned())?;
        let layout_input =
            LayoutInput::new(&mut self.fonts, 0, tokens).surface(STATUS_SURFACE, pixel_size);
        let output = runtime
            .round(&mut app, Input::new(MonoTime::ZERO))
            .finish_with(&app, layout_input);
        self.last_status_overflow = runtime
            .layout(STATUS_SURFACE)
            .is_none_or(|tree| layout_has_overflow(tree, width, height));
        if let Some((_, err)) = output.paint_errors.first() {
            return Err(format!("shell status bar paint failed: {err:?}"));
        }

        let mut builder = ListBuilder::new();
        let w_fx = Fx::from_pixels(i32::try_from(width).map_err(|_| "width overflow".to_owned())?)
            .ok_or_else(|| "width fixed-point conversion failed".to_owned())?;
        let h_fx =
            Fx::from_pixels(i32::try_from(height).map_err(|_| "height overflow".to_owned())?)
                .ok_or_else(|| "height fixed-point conversion failed".to_owned())?;
        let full_size = Size::new(w_fx, h_fx).ok_or_else(|| "invalid bar size".to_owned())?;
        builder
            .push(Command::FillRect {
                rect: Rect::new(Point::default(), full_size),
                color: bg_color,
            })
            .map_err(|err| format!("failed to record background fill: {err:?}"))?;

        if height >= 2 {
            let y_div = Fx::from_pixels(
                i32::try_from(height - 1).map_err(|_| "divider y overflow".to_owned())?,
            )
            .ok_or_else(|| "divider y conversion failed".to_owned())?;
            let one_px = Fx::from_pixels(1).ok_or_else(|| "1px conversion failed".to_owned())?;
            let div_size =
                Size::new(w_fx, one_px).ok_or_else(|| "invalid divider size".to_owned())?;
            builder
                .push(Command::FillRect {
                    rect: Rect::new(Point::new(Fx::ZERO, y_div), div_size),
                    color: divider_color,
                })
                .map_err(|err| format!("failed to record divider fill: {err:?}"))?;
        }

        if let Some((_, controls_list, _)) = output.frames.first() {
            for cmd in controls_list.commands() {
                builder
                    .push(cmd.clone())
                    .map_err(|err| format!("failed to append control command: {err:?}"))?;
            }
        }

        let display_list = builder
            .finish()
            .map_err(|err| format!("failed to finish status bar display list: {err:?}"))?;
        self.fonts
            .prepare(&display_list, &mut self.rasterizer)
            .map_err(|err| format!("failed to prepare glyphs: {err:?}"))?;

        let mut target =
            RenderTarget::new(desc).ok_or_else(|| "failed to allocate render target".to_owned())?;
        let whole = target.whole();
        self.rasterizer
            .render(
                &display_list,
                &whole,
                self.fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("failed to rasterize status bar: {err:?}"))?;

        out_pixels[..expected_len].copy_from_slice(target.bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_has_overflow_detects_deliberate_overflow_and_clean_fit() {
        let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).expect("bundled fonts");
        let tokens = Tokens::for_appearance(Appearance::STANDARD);
        let mut app = StatusBarApp {
            text: "kosmo | deliberate overflow test string that is much wider than 32 pixels"
                .to_owned(),
            text_color: ColorToken::Text,
        };
        let mut runtime = Runtime::new();
        let tiny = PixelSize::new(32, 10).expect("non-zero pixel size");
        let _ = runtime
            .round(&mut app, Input::new(MonoTime::ZERO))
            .finish_with(
                &app,
                LayoutInput::new(&mut fonts, 0, tokens).surface(STATUS_SURFACE, tiny),
            );
        let tiny_tree = runtime.layout(STATUS_SURFACE).expect("tiny layout");
        assert!(
            layout_has_overflow(tiny_tree, 32, 10),
            "deliberately tiny 32x10 status bar must report overflow"
        );
        assert!(layout_overflow_detail(tiny_tree, 32, 10).is_some());

        let roomy = PixelSize::new(640, 24).expect("non-zero pixel size");
        let _ = runtime
            .round(&mut app, Input::new(MonoTime::ZERO))
            .finish_with(
                &app,
                LayoutInput::new(&mut fonts, 0, tokens).surface(STATUS_SURFACE, roomy),
            );
        let roomy_tree = runtime.layout(STATUS_SURFACE).expect("roomy layout");
        assert!(
            !layout_has_overflow(roomy_tree, 640, 24),
            "640x24 status bar should fit cleanly: {:?}",
            layout_overflow_detail(roomy_tree, 640, 24)
        );
    }
}
