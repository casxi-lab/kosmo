//! Deterministic status-bar rendering built directly on the `kosmo-sdk`
//! framework controls, text, layout, and CPU rasterization pipeline.

use kosmo_client::ShellStopOutcome;
use kosmo_sdk::kosmo_controls::{Label, Stack, State as ControlState};
use kosmo_sdk::kosmo_platform::PixelSize;
use kosmo_sdk::kosmo_platform::accesskit;
use kosmo_sdk::kosmo_render::{
    Color, Command, DisplayList, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_sdk::kosmo_text::{FontSet, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{BufferDesc, Fx, MonoTime, PixelFormat, Point, Rect, Size};
use kosmo_sdk::kosmo_ui::{
    App, ColorToken, Control, DrawContext, Font, FontSize, Input, JobPort, Key, Kind, LayoutInput,
    Message, Node, Out, Runtime, Space, SurfaceId, TOKENS, View,
};

use crate::model::{ShellPanelMode, ShellState, StatusPresentation};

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

/// Deterministic CPU renderer for the shell's status-bar surface.
pub struct ShellRenderer {
    fonts: FontSet,
    rasterizer: VelloRasterizer,
}

impl ShellRenderer {
    /// Initializes the renderer with the two bundled framework fonts.
    pub fn new() -> Result<Self, String> {
        let fonts = FontSet::new(SANS_BYTES, MONO_BYTES)
            .map_err(|err| format!("failed to initialize bundled font set: {err:?}"))?;
        Ok(Self {
            fonts,
            rasterizer: VelloRasterizer::new(),
        })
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
        let (bg_color, divider_color, text_color) = match state.panel_mode() {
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
        };
        let mut app = StatusBarApp {
            text: state.status_text(),
            text_color,
        };

        let mut runtime = Runtime::new();
        let pixel_size = PixelSize::new(width, height)
            .ok_or_else(|| "invalid status bar pixel size".to_owned())?;
        let layout_input =
            LayoutInput::new(&mut self.fonts, 0, TOKENS).surface(STATUS_SURFACE, pixel_size);
        let output = runtime
            .round(&mut app, Input::new(MonoTime::ZERO))
            .finish_with(&app, layout_input);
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
