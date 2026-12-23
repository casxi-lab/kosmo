//! The design tokens: the named spacings, font sizes, component sizes and
//! colours that controls take their values from, parameterised by
//! [`ContrastMode`] and [`FontTier`].

use kosmo_render::{Color, Command};
use kosmo_types::Fx;

/// A spacing token: the gap between the children of a container, or the
/// padding around them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Space {
    /// 2 pixels.
    Xs,
    /// 4 pixels.
    S,
    /// 8 pixels.
    M,
    /// 16 pixels.
    L,
}

/// A font size token: the pixels per em of a text leaf.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontSize {
    /// Small text: 12, 15, 18 or 24 pixels across the four font tiers.
    Small,
    /// Body text: 16, 20, 24 or 32 pixels across the four font tiers.
    Body,
    /// Large text: 24, 30, 36 or 48 pixels across the four font tiers.
    Large,
}

/// A step by which a measured leaf makes text smaller than a font size
/// token.
///
/// The reduced size is a percentage of the value of the token, rounded to
/// the nearest 1/64 pixel with ties rounded up, and at least 8 pixels.
/// [`MeasureContext::reduced_size`](crate::MeasureContext::reduced_size)
/// gives it, and the drawing pass accepts it from a measured leaf only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reduction {
    /// 72% of the font size.
    First,
    /// 58% of the font size.
    Second,
}

/// A colour token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorToken {
    /// The background (`#FFFFFF` standard, `#000000` high contrast).
    Background,
    /// Primary text (`#1A1A1A` standard, `#FFFFFF` high contrast), the
    /// colour of a text leaf unless it names another.
    Text,
    /// Secondary text (`#595959` standard, `#E0E0E0` high contrast).
    TextSecondary,
    /// The accent (`#1F5FBF` standard, `#66D9FF` high contrast).
    Accent,
    /// Errors (`#B3261E` standard, `#FF8080` high contrast).
    Error,
    /// Elevated control surface (`#F2F4F7` standard, `#141414` high contrast).
    Surface,
    /// Control borders and separators (`#595959` standard, `#FFFFFF` high contrast).
    Border,
    /// Keyboard focus indicator (`#1F5FBF` standard, `#FFE600` high contrast).
    FocusRing,
    /// Disabled control text (`#737373` standard, `#A6A6A6` high contrast).
    TextDisabled,
    /// Foreground text over [`ColorToken::Accent`] (`#FFFFFF` standard, `#000000` high contrast).
    AccentText,
    /// The background of selected content (`#CCE0FF` standard, `#003A8C`
    /// high contrast). Text over it uses only [`ColorToken::Text`] and
    /// [`ColorToken::TextSecondary`].
    Selection,
}

/// A size token for control strokes, radii and heights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SizeToken {
    /// Border stroke width: 1 pixel standard, 2 pixels high contrast.
    BorderWidth,
    /// Keyboard focus ring stroke width: 2 pixels standard, 3 pixels high contrast.
    FocusRingWidth,
    /// Separator line thickness: 1 pixel standard, 2 pixels high contrast.
    SeparatorThickness,
    /// Progress bar track height: scales with [`FontTier`] and widens by 2 pixels in high contrast.
    ProgressHeight,
    /// Control corner radius: 4 pixels standard, 2 pixels high contrast.
    CornerRadius,
}

/// The contrast theme of a surface's design tokens, switched in-application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContrastMode {
    /// Standard light palette meeting WCAG 2.2 AA contrast thresholds.
    #[default]
    Standard,
    /// High-contrast dark palette meeting WCAG 2.2 AAA thresholds for text
    /// and non-text UI indicators.
    HighContrast,
}

impl ContrastMode {
    /// Returns the opposite contrast mode (`Standard` <-> `HighContrast`).
    pub const fn toggled(self) -> ContrastMode {
        match self {
            ContrastMode::Standard => ContrastMode::HighContrast,
            ContrastMode::HighContrast => ContrastMode::Standard,
        }
    }
}

/// The discrete font-size scaling tier of a surface's design tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontTier {
    /// 100% scale: 12 / 16 / 24 px.
    #[default]
    Standard,
    /// 125% scale: 15 / 20 / 30 px.
    Large,
    /// 150% scale: 18 / 24 / 36 px.
    ExtraLarge,
    /// 200% scale: 24 / 32 / 48 px.
    Double,
}

impl FontTier {
    /// All four font tiers in ascending order.
    pub const ALL: [FontTier; 4] = [
        FontTier::Standard,
        FontTier::Large,
        FontTier::ExtraLarge,
        FontTier::Double,
    ];

    /// The scale percentage of this tier: 100, 125, 150 or 200.
    pub const fn percent(self) -> u16 {
        match self {
            FontTier::Standard => 100,
            FontTier::Large => 125,
            FontTier::ExtraLarge => 150,
            FontTier::Double => 200,
        }
    }

    /// Advances to the next font tier in [`FontTier::ALL`] order, wrapping
    /// from [`FontTier::Double`] back to [`FontTier::Standard`].
    pub const fn next(self) -> FontTier {
        match self {
            FontTier::Standard => FontTier::Large,
            FontTier::Large => FontTier::ExtraLarge,
            FontTier::ExtraLarge => FontTier::Double,
            FontTier::Double => FontTier::Standard,
        }
    }
}

/// The in-application appearance configuration: a [`ContrastMode`] and a
/// [`FontTier`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Appearance {
    /// The contrast palette.
    pub contrast: ContrastMode,
    /// The font scaling tier.
    pub font_tier: FontTier,
}

impl Appearance {
    /// The default appearance: standard contrast and 100% font tier.
    pub const STANDARD: Appearance = Appearance {
        contrast: ContrastMode::Standard,
        font_tier: FontTier::Standard,
    };

    /// Creates an appearance with `contrast` and `font_tier`.
    pub const fn new(contrast: ContrastMode, font_tier: FontTier) -> Appearance {
        Appearance {
            contrast,
            font_tier,
        }
    }

    /// Returns this appearance with `contrast`.
    pub const fn contrast(self, contrast: ContrastMode) -> Appearance {
        Appearance { contrast, ..self }
    }

    /// Returns this appearance with `font_tier`.
    pub const fn font_tier(self, font_tier: FontTier) -> Appearance {
        Appearance { font_tier, ..self }
    }

    /// Returns this appearance with its [`ContrastMode`] toggled.
    pub const fn toggle_high_contrast(self) -> Appearance {
        Appearance {
            contrast: self.contrast.toggled(),
            ..self
        }
    }

    /// Returns this appearance with its [`FontTier`] advanced by one step.
    pub const fn cycle_font_tier(self) -> Appearance {
        Appearance {
            font_tier: self.font_tier.next(),
            ..self
        }
    }
}

/// A table of design tokens: the value of each spacing, font size,
/// component size and colour token.
///
/// [`TOKENS`] is the standard table (`ContrastMode::Standard`,
/// `FontTier::Standard`), and [`Tokens::for_appearance`] builds the table
/// for any combination of [`ContrastMode`] and [`FontTier`]. The table of
/// a round comes from its `LayoutInput`, so that applications can switch
/// contrast mode or font tier and tests can lay out with a changed copy.
/// The fields are public, so such a copy is written as
/// `Tokens { space_m: Fx::from_units(640), ..TOKENS }`. Spacings, font
/// sizes and component sizes are `Fx` values in 1/64 pixel, and colours
/// are opaque 8-bit sRGB constants. The reduced sizes of measured leaves
/// (see [`Reduction`]) are computed from the font sizes and have no fields
/// of their own.
///
/// ```
/// use kosmo_ui::{
///     Appearance, ColorToken, ContrastMode, FontSize, FontTier, SizeToken, Space, TOKENS, Tokens,
/// };
/// use kosmo_render::Color;
///
/// assert_eq!(TOKENS.space(Space::M).units(), 8 * 64);
/// assert_eq!(TOKENS.font_size(FontSize::Body).units(), 16 * 64);
/// assert_eq!(TOKENS.color(ColorToken::Accent), Color::opaque(0x1F, 0x5F, 0xBF));
/// let hc = Tokens::for_appearance(Appearance::new(ContrastMode::HighContrast, FontTier::Double));
/// assert_eq!(hc.font_size(FontSize::Body).units(), 32 * 64);
/// assert_eq!(hc.size(SizeToken::BorderWidth).units(), 2 * 64);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tokens {
    /// The value of [`Space::Xs`].
    pub space_xs: Fx,
    /// The value of [`Space::S`].
    pub space_s: Fx,
    /// The value of [`Space::M`].
    pub space_m: Fx,
    /// The value of [`Space::L`].
    pub space_l: Fx,
    /// The value of [`FontSize::Small`].
    pub font_small: Fx,
    /// The value of [`FontSize::Body`].
    pub font_body: Fx,
    /// The value of [`FontSize::Large`].
    pub font_large: Fx,
    /// The value of [`ColorToken::Background`].
    pub background: Color,
    /// The value of [`ColorToken::Text`].
    pub text: Color,
    /// The value of [`ColorToken::TextSecondary`].
    pub text_secondary: Color,
    /// The value of [`ColorToken::Accent`].
    pub accent: Color,
    /// The value of [`ColorToken::Error`].
    pub error: Color,
    /// The value of [`ColorToken::Surface`].
    pub surface: Color,
    /// The value of [`ColorToken::Border`].
    pub border: Color,
    /// The value of [`ColorToken::FocusRing`].
    pub focus_ring: Color,
    /// The value of [`ColorToken::TextDisabled`].
    pub text_disabled: Color,
    /// The value of [`ColorToken::AccentText`].
    pub accent_text: Color,
    /// The value of [`ColorToken::Selection`].
    pub selection: Color,
    /// The value of [`SizeToken::BorderWidth`].
    pub border_width: Fx,
    /// The value of [`SizeToken::FocusRingWidth`].
    pub focus_ring_width: Fx,
    /// The value of [`SizeToken::SeparatorThickness`].
    pub separator_thickness: Fx,
    /// The value of [`SizeToken::ProgressHeight`].
    pub progress_height: Fx,
    /// The value of [`SizeToken::CornerRadius`].
    pub corner_radius: Fx,
}

/// The default design tokens of kosmo's framework: standard contrast and
/// 100% font tier.
pub const TOKENS: Tokens = Tokens::for_appearance(Appearance::STANDARD);

/// Default single-line scroll increment along a scroll container's axis
/// (16 pixels, matching the standard body font scale).
pub const DEFAULT_SCROLL_LINE_STEP: Fx = px(16);

/// Default page scroll increment along a scroll container's axis
/// (64 pixels, four standard line steps).
pub const DEFAULT_SCROLL_PAGE_STEP: Fx = px(64);

/// The smallest size that a [`Reduction`] gives: 8 pixels.
const MIN_REDUCED_SIZE: Fx = px(8);

/// Converts whole pixels to `Fx` units in const contexts.
const fn px(pixels: i32) -> Fx {
    Fx::from_units(pixels * 64)
}

impl Tokens {
    /// Returns the design token table for `appearance`.
    pub const fn for_appearance(appearance: Appearance) -> Tokens {
        let (font_small, font_body, font_large, base_progress) = match appearance.font_tier {
            FontTier::Standard => (px(12), px(16), px(24), 8),
            FontTier::Large => (px(15), px(20), px(30), 10),
            FontTier::ExtraLarge => (px(18), px(24), px(36), 12),
            FontTier::Double => (px(24), px(32), px(48), 16),
        };
        match appearance.contrast {
            ContrastMode::Standard => Tokens {
                space_xs: px(2),
                space_s: px(4),
                space_m: px(8),
                space_l: px(16),
                font_small,
                font_body,
                font_large,
                background: Color::opaque(0xFF, 0xFF, 0xFF),
                text: Color::opaque(0x1A, 0x1A, 0x1A),
                text_secondary: Color::opaque(0x59, 0x59, 0x59),
                accent: Color::opaque(0x1F, 0x5F, 0xBF),
                error: Color::opaque(0xB3, 0x26, 0x1E),
                surface: Color::opaque(0xF2, 0xF4, 0xF7),
                border: Color::opaque(0x59, 0x59, 0x59),
                focus_ring: Color::opaque(0x1F, 0x5F, 0xBF),
                text_disabled: Color::opaque(0x73, 0x73, 0x73),
                accent_text: Color::opaque(0xFF, 0xFF, 0xFF),
                selection: Color::opaque(0xCC, 0xE0, 0xFF),
                border_width: px(1),
                focus_ring_width: px(2),
                separator_thickness: px(1),
                progress_height: px(base_progress),
                corner_radius: px(4),
            },
            ContrastMode::HighContrast => Tokens {
                space_xs: px(2),
                space_s: px(4),
                space_m: px(8),
                space_l: px(16),
                font_small,
                font_body,
                font_large,
                background: Color::opaque(0x00, 0x00, 0x00),
                text: Color::opaque(0xFF, 0xFF, 0xFF),
                text_secondary: Color::opaque(0xE0, 0xE0, 0xE0),
                accent: Color::opaque(0x66, 0xD9, 0xFF),
                error: Color::opaque(0xFF, 0x80, 0x80),
                surface: Color::opaque(0x14, 0x14, 0x14),
                border: Color::opaque(0xFF, 0xFF, 0xFF),
                focus_ring: Color::opaque(0xFF, 0xE6, 0x00),
                text_disabled: Color::opaque(0xA6, 0xA6, 0xA6),
                accent_text: Color::opaque(0x00, 0x00, 0x00),
                selection: Color::opaque(0x00, 0x3A, 0x8C),
                border_width: px(2),
                focus_ring_width: px(3),
                separator_thickness: px(2),
                progress_height: px(base_progress + 2),
                corner_radius: px(2),
            },
        }
    }

    /// The value of the spacing token `space`.
    pub const fn space(&self, space: Space) -> Fx {
        match space {
            Space::Xs => self.space_xs,
            Space::S => self.space_s,
            Space::M => self.space_m,
            Space::L => self.space_l,
        }
    }

    /// The value of the font size token `size`.
    pub const fn font_size(&self, size: FontSize) -> Fx {
        match size {
            FontSize::Small => self.font_small,
            FontSize::Body => self.font_body,
            FontSize::Large => self.font_large,
        }
    }

    /// The value of the font size token `size` reduced by `step`: 72% or
    /// 58% of it, rounded to the nearest 1/64 pixel with ties rounded up,
    /// and at least [`MIN_REDUCED_SIZE`].
    pub(crate) const fn reduced_size(&self, size: FontSize, step: Reduction) -> Fx {
        let percent: i64 = match step {
            Reduction::First => 72,
            Reduction::Second => 58,
        };
        let full = self.font_size(size).units() as i64;
        // The floor of `percent * full / 100 + 1 / 2`.
        let units = (2 * percent * full + 100).div_euclid(200);
        if units < MIN_REDUCED_SIZE.units() as i64 {
            return MIN_REDUCED_SIZE;
        }
        // It is positive and less than `full`, so it fits.
        Fx::from_units(units as i32)
    }

    /// The nominal line height (`1.20 * font_size`, rounded to the nearest
    /// 1/64 pixel using exact integer arithmetic) for `size`, or `None` if
    /// the font size is negative or overflows `Fx`.
    pub const fn line_height(&self, size: FontSize) -> Option<Fx> {
        let units = self.font_size(size).units();
        if units < 0 {
            return None;
        }
        let scaled = (units as i64) * 6 + 2;
        let rounded = scaled / 5;
        if rounded > i32::MAX as i64 {
            return None;
        }
        Some(Fx::from_units(rounded as i32))
    }

    /// The value of the colour token `color`.
    pub const fn color(&self, color: ColorToken) -> Color {
        match color {
            ColorToken::Background => self.background,
            ColorToken::Text => self.text,
            ColorToken::TextSecondary => self.text_secondary,
            ColorToken::Accent => self.accent,
            ColorToken::Error => self.error,
            ColorToken::Surface => self.surface,
            ColorToken::Border => self.border,
            ColorToken::FocusRing => self.focus_ring,
            ColorToken::TextDisabled => self.text_disabled,
            ColorToken::AccentText => self.accent_text,
            ColorToken::Selection => self.selection,
        }
    }

    /// The value of the size token `size`.
    pub const fn size(&self, size: SizeToken) -> Fx {
        match size {
            SizeToken::BorderWidth => self.border_width,
            SizeToken::FocusRingWidth => self.focus_ring_width,
            SizeToken::SeparatorThickness => self.separator_thickness,
            SizeToken::ProgressHeight => self.progress_height,
            SizeToken::CornerRadius => self.corner_radius,
        }
    }

    /// Whether every colour of `command` is the value of a colour token
    /// and the size of a glyph run the value of a font size token or, with
    /// `reduced`, which the drawing pass sets for a measured leaf, a reduced
    /// size of any of them. Groups have neither; a kind of command that a
    /// later version adds is not admitted until this check knows it. Only
    /// values are compared, so a literal equal to a token's value is
    /// admitted.
    pub(crate) fn admits(&self, command: &Command, reduced: bool) -> bool {
        let color = |color: &Color| {
            [
                self.background,
                self.text,
                self.text_secondary,
                self.accent,
                self.error,
                self.surface,
                self.border,
                self.focus_ring,
                self.text_disabled,
                self.accent_text,
                self.selection,
            ]
            .contains(color)
        };
        match command {
            Command::FillRect { color: c, .. }
            | Command::FillRoundedRect { color: c, .. }
            | Command::FillPath { color: c, .. }
            | Command::StrokePath { color: c, .. } => color(c),
            Command::Glyphs { size, color: c, .. } => color(c) && self.admits_size(*size, reduced),
            Command::PushClip { .. } | Command::PopClip => true,
            _ => false,
        }
    }

    /// Whether `value` is the value of a font size token or, with
    /// `reduced`, a reduced size of one. A measured leaf can read every
    /// font size, so its own font size token does not limit the sizes.
    fn admits_size(&self, value: Fx, reduced: bool) -> bool {
        let sizes = [FontSize::Small, FontSize::Body, FontSize::Large];
        let steps = [Reduction::First, Reduction::Second];
        sizes.into_iter().any(|size| {
            let is_reduced = |step| self.reduced_size(size, step) == value;
            self.font_size(size) == value || (reduced && steps.into_iter().any(is_reduced))
        })
    }
}

/// Exact linearized sRGB channel values for 8-bit sRGB codes `0..=255`,
/// per WCAG 2.2 (`c <= 0.04045 => c / 12.92`, else `((c + 0.055) / 1.055)^2.4`).
const SRGB_LINEAR: [f64; 256] = [
    0.0,
    0.0003035269835488375,
    0.000607053967097675,
    0.0009105809506465125,
    0.00121410793419535,
    0.0015176349177441874,
    0.001821161901293025,
    0.0021246888848418626,
    0.0024282158683907,
    0.0027317428519395373,
    0.003035269835488375,
    0.003346535763899161,
    0.003676507324047436,
    0.004024717018496307,
    0.004391442037410293,
    0.004776953480693729,
    0.005181516702338386,
    0.005605391624202723,
    0.006048833022857054,
    0.006512090792594475,
    0.006995410187265387,
    0.007499032043226175,
    0.008023192985384994,
    0.008568125618069307,
    0.009134058702220787,
    0.00972121732023785,
    0.010329823029626936,
    0.010960094006488246,
    0.011612245179743885,
    0.012286488356915872,
    0.012983032342173012,
    0.013702083047289686,
    0.014443843596092545,
    0.01520851442291271,
    0.01599629336550963,
    0.016807375752887384,
    0.017641954488384078,
    0.018500220128379697,
    0.019382360956935723,
    0.0202885630566524,
    0.021219010376003555,
    0.02217388479338738,
    0.02315336617811041,
    0.024157632448504756,
    0.02518685962736163,
    0.026241221894849898,
    0.027320891639074894,
    0.028426039504420793,
    0.0295568344378088,
    0.030713443732993635,
    0.03189603307301153,
    0.033104766570885055,
    0.03433980680868217,
    0.03560131487502034,
    0.03688945040110004,
    0.0382043715953465,
    0.03954623527673284,
    0.04091519690685319,
    0.042311410620809675,
    0.043735029256973465,
    0.04518620438567554,
    0.046665086336880095,
    0.04817182422688942,
    0.04970656598412723,
    0.05126945837404324,
    0.052860647023180246,
    0.05448027644244237,
    0.05612849004960009,
    0.05780543019106723,
    0.0595112381629812,
    0.06124605423161761,
    0.06301001765316767,
    0.06480326669290577,
    0.06662593864377289,
    0.06847816984440017,
    0.07036009569659588,
    0.07227185068231748,
    0.07421356838014963,
    0.07618538148130785,
    0.07818742180518633,
    0.08021982031446832,
    0.0822827071298148,
    0.08437621154414882,
    0.08650046203654976,
    0.08865558628577294,
    0.09084171118340768,
    0.09305896284668745,
    0.0953074666309647,
    0.09758734714186246,
    0.09989872824711389,
    0.10224173308810132,
    0.10461648409110419,
    0.10702310297826761,
    0.10946171077829933,
    0.1119324278369056,
    0.11443537382697373,
    0.11697066775851084,
    0.11953842798834562,
    0.12213877222960187,
    0.12477181756095049,
    0.12743768043564743,
    0.1301364766903643,
    0.13286832155381798,
    0.13563332965520566,
    0.13843161503245183,
    0.14126329114027164,
    0.14412847085805777,
    0.14702726649759498,
    0.14995978981060856,
    0.15292615199615017,
    0.1559264637078274,
    0.1589608350608804,
    0.162029375639111,
    0.1651321945016676,
    0.16826940018969075,
    0.1714411007328226,
    0.17464740365558504,
    0.17788841598362912,
    0.18116424424986022,
    0.184474994500441,
    0.18782077230067787,
    0.19120168274079138,
    0.1946178304415758,
    0.19806931955994886,
    0.20155625379439707,
    0.20507873639031693,
    0.20863687014525575,
    0.21223075741405523,
    0.21586050011389926,
    0.2195261997292692,
    0.2232279573168085,
    0.22696587351009836,
    0.23074004852434915,
    0.23455058216100522,
    0.238397573812271,
    0.24228112246555486,
    0.24620132670783548,
    0.25015828472995344,
    0.25415209433082675,
    0.2581828529215958,
    0.26225065752969623,
    0.26635560480286247,
    0.2704977910130658,
    0.27467731206038465,
    0.2788942634768104,
    0.2831487404299921,
    0.2874408377269175,
    0.29177064981753587,
    0.2961382707983211,
    0.3005437944157765,
    0.3049873140698863,
    0.30946892281750854,
    0.31398871337571754,
    0.31854677812509186,
    0.32314320911295075,
    0.3277780980565422,
    0.33245153634617935,
    0.33716361504833037,
    0.3419144249086609,
    0.3467040563550296,
    0.35153259950043936,
    0.3564001441459435,
    0.3613067797835095,
    0.3662525955988395,
    0.3712376804741491,
    0.3762621229909065,
    0.38132601143253014,
    0.386429433787049,
    0.39157247774972326,
    0.39675523072562685,
    0.4019777798321958,
    0.4072402119017367,
    0.41254261348390375,
    0.4178850708481375,
    0.4232676699860717,
    0.4286904966139066,
    0.43415363617474895,
    0.4396571738409188,
    0.44520119451622786,
    0.45078578283822346,
    0.45641102318040466,
    0.4620769996544071,
    0.467783796112159,
    0.47353149614800955,
    0.4793201831008268,
    0.4851499400560704,
    0.4910208498478356,
    0.4969329950608704,
    0.5028864580325687,
    0.5088813208549338,
    0.5149176653765214,
    0.5209955732043543,
    0.5271151257058131,
    0.5332764040105052,
    0.5394794890121072,
    0.5457244613701866,
    0.5520114015120001,
    0.5583403896342679,
    0.5647115057049292,
    0.5711248294648731,
    0.5775804404296506,
    0.5840784178911641,
    0.5906188409193369,
    0.5972017883637634,
    0.6038273388553378,
    0.6104955708078648,
    0.6172065624196511,
    0.6239603916750761,
    0.6307571363461468,
    0.6375968739940326,
    0.6444796819705821,
    0.6514056374198242,
    0.6583748172794485,
    0.665387298282272,
    0.6724431569576875,
    0.6795424696330938,
    0.6866853124353135,
    0.6938717612919899,
    0.7011018919329731,
    0.7083757798916868,
    0.7156935005064807,
    0.7230551289219693,
    0.7304607400903537,
    0.7379104087727308,
    0.7454042095403874,
    0.7529422167760779,
    0.7605245046752924,
    0.768151147247507,
    0.7758222183174236,
    0.7835377915261935,
    0.7912979403326302,
    0.799102738014409,
    0.8069522576692516,
    0.8148465722161012,
    0.8227857543962835,
    0.8307698767746546,
    0.83879901174074,
    0.846873231509858,
    0.8549926081242338,
    0.8631572134541023,
    0.8713671191987972,
    0.8796223968878317,
    0.8879231178819663,
    0.8962693533742664,
    0.9046611743911496,
    0.9130986517934192,
    0.9215818562772946,
    0.9301108583754237,
    0.938685728457888,
    0.9473065367331999,
    0.9559733532492861,
    0.9646862478944651,
    0.9734452903984125,
    0.9822505503331171,
    0.9911020971138298,
    1.0,
];

/// The WCAG 2.2 relative luminance of `color` in `0.0..=1.0`, computed
/// deterministically from its 8-bit sRGB channels.
pub const fn relative_luminance(color: Color) -> f64 {
    let [r, g, b, _] = color.to_bytes();
    0.2126 * SRGB_LINEAR[r as usize]
        + 0.7152 * SRGB_LINEAR[g as usize]
        + 0.0722 * SRGB_LINEAR[b as usize]
}

/// The WCAG 2.2 contrast ratio `(lighter + 0.05) / (darker + 0.05)`
/// between `a` and `b`, in `1.0..=21.0`.
pub const fn contrast_ratio(a: Color, b: Color) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reduced sizes of the font tiers in 1/64 pixel: for small, body
    /// and large text, those of the first and the second step.
    const REDUCED: [(FontTier, [[i32; 2]; 3]); 4] = [
        (FontTier::Standard, [[553, 512], [737, 594], [1106, 891]]),
        (FontTier::Large, [[691, 557], [922, 742], [1382, 1114]]),
        (
            FontTier::ExtraLarge,
            [[829, 668], [1106, 891], [1659, 1336]],
        ),
        (FontTier::Double, [[1106, 891], [1475, 1188], [2212, 1782]]),
    ];

    /// The reduced sizes of `table` in the order of [`REDUCED`].
    fn reduced_sizes(table: &Tokens) -> [[Fx; 2]; 3] {
        [FontSize::Small, FontSize::Body, FontSize::Large].map(|size| {
            [Reduction::First, Reduction::Second].map(|step| table.reduced_size(size, step))
        })
    }

    /// A glyph run at `size` in the colour of text of `table`.
    fn glyphs(table: &Tokens, size: Fx) -> Command {
        Command::Glyphs {
            font: kosmo_render::FontId::new(0),
            size,
            color: table.color(ColorToken::Text),
            glyphs: Vec::new(),
        }
    }

    #[test]
    fn the_table_holds_the_values_of_the_tokens() {
        let spaces = [Space::Xs, Space::S, Space::M, Space::L].map(|space| TOKENS.space(space));
        assert_eq!(spaces.map(Fx::units), [128, 256, 512, 1024]);
        let sizes =
            [FontSize::Small, FontSize::Body, FontSize::Large].map(|size| TOKENS.font_size(size));
        assert_eq!(sizes.map(Fx::units), [768, 1024, 1536]);
        let colors = [
            ColorToken::Background,
            ColorToken::Text,
            ColorToken::TextSecondary,
            ColorToken::Accent,
            ColorToken::Error,
            ColorToken::Surface,
            ColorToken::Border,
            ColorToken::FocusRing,
            ColorToken::TextDisabled,
            ColorToken::AccentText,
            ColorToken::Selection,
        ]
        .map(|color| TOKENS.color(color).to_bytes());
        assert_eq!(
            colors,
            [
                [0xFF, 0xFF, 0xFF, 0xFF],
                [0x1A, 0x1A, 0x1A, 0xFF],
                [0x59, 0x59, 0x59, 0xFF],
                [0x1F, 0x5F, 0xBF, 0xFF],
                [0xB3, 0x26, 0x1E, 0xFF],
                [0xF2, 0xF4, 0xF7, 0xFF],
                [0x59, 0x59, 0x59, 0xFF],
                [0x1F, 0x5F, 0xBF, 0xFF],
                [0x73, 0x73, 0x73, 0xFF],
                [0xFF, 0xFF, 0xFF, 0xFF],
                [0xCC, 0xE0, 0xFF, 0xFF],
            ]
        );
        let metrics = [
            SizeToken::BorderWidth,
            SizeToken::FocusRingWidth,
            SizeToken::SeparatorThickness,
            SizeToken::ProgressHeight,
            SizeToken::CornerRadius,
        ]
        .map(|metric| TOKENS.size(metric).units());
        assert_eq!(metrics, [64, 128, 64, 512, 256]);
    }

    #[test]
    fn high_contrast_and_font_tiers_produce_expected_tokens() {
        let expected_fonts = [
            (FontTier::Standard, [768, 1024, 1536], 8, 10),
            (FontTier::Large, [960, 1280, 1920], 10, 12),
            (FontTier::ExtraLarge, [1152, 1536, 2304], 12, 14),
            (FontTier::Double, [1536, 2048, 3072], 16, 18),
        ];
        for (tier, fonts, std_prog, hc_prog) in expected_fonts {
            let std = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
            let hc = Tokens::for_appearance(Appearance::new(ContrastMode::HighContrast, tier));
            for table in [std, hc] {
                assert_eq!(
                    [
                        table.font_size(FontSize::Small).units(),
                        table.font_size(FontSize::Body).units(),
                        table.font_size(FontSize::Large).units(),
                    ],
                    fonts
                );
                assert_eq!(
                    [
                        table.space(Space::Xs).units(),
                        table.space(Space::S).units(),
                        table.space(Space::M).units(),
                        table.space(Space::L).units(),
                    ],
                    [128, 256, 512, 1024]
                );
            }
            assert_eq!(std.size(SizeToken::ProgressHeight).units(), std_prog * 64);
            assert_eq!(hc.size(SizeToken::ProgressHeight).units(), hc_prog * 64);
            assert_eq!(hc.size(SizeToken::BorderWidth).units(), 128);
            assert_eq!(hc.size(SizeToken::FocusRingWidth).units(), 192);
            assert_eq!(hc.size(SizeToken::SeparatorThickness).units(), 128);
            assert_eq!(hc.size(SizeToken::CornerRadius).units(), 128);
        }
        let hc = Tokens::for_appearance(Appearance::new(
            ContrastMode::HighContrast,
            FontTier::Standard,
        ));
        let colors = [
            ColorToken::Background,
            ColorToken::Text,
            ColorToken::TextSecondary,
            ColorToken::Accent,
            ColorToken::Error,
            ColorToken::Surface,
            ColorToken::Border,
            ColorToken::FocusRing,
            ColorToken::TextDisabled,
            ColorToken::AccentText,
            ColorToken::Selection,
        ]
        .map(|color| hc.color(color).to_bytes());
        assert_eq!(
            colors,
            [
                [0x00, 0x00, 0x00, 0xFF],
                [0xFF, 0xFF, 0xFF, 0xFF],
                [0xE0, 0xE0, 0xE0, 0xFF],
                [0x66, 0xD9, 0xFF, 0xFF],
                [0xFF, 0x80, 0x80, 0xFF],
                [0x14, 0x14, 0x14, 0xFF],
                [0xFF, 0xFF, 0xFF, 0xFF],
                [0xFF, 0xE6, 0x00, 0xFF],
                [0xA6, 0xA6, 0xA6, 0xFF],
                [0x00, 0x00, 0x00, 0xFF],
                [0x00, 0x3A, 0x8C, 0xFF],
            ]
        );
    }

    #[test]
    fn line_heights_round_deterministically_across_font_tiers() {
        let body_heights: Vec<i32> = FontTier::ALL
            .into_iter()
            .map(|tier| {
                Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier))
                    .line_height(FontSize::Body)
                    .unwrap()
                    .units()
            })
            .collect();
        assert_eq!(body_heights, [1229, 1536, 1843, 2458]);
    }

    /// The reduced sizes are those of [`REDUCED`], whatever the contrast.
    #[test]
    fn the_reduced_sizes_have_the_same_values_in_both_themes() {
        for (tier, expected) in REDUCED {
            for mode in [ContrastMode::Standard, ContrastMode::HighContrast] {
                let table = Tokens::for_appearance(Appearance::new(mode, tier));
                let units = reduced_sizes(&table).map(|steps| steps.map(Fx::units));
                assert_eq!(units, expected, "{mode:?} {tier:?}");
            }
        }
    }

    /// 58% of 1,025 units is 594.5, which is rounded up. A result below 8
    /// pixels is raised to 8 pixels, also for a font size that a layout
    /// refuses, and the largest `Fx` does not overflow.
    #[test]
    fn a_reduced_size_is_rounded_to_the_nearest_unit_and_not_below_the_smallest_one() {
        for (full, expected) in [
            (1_025, [738, 595]),
            (kosmo_text::MIN_SIZE.units(), [512, 512]),
            (0, [512, 512]),
            (i32::MIN, [512, 512]),
            (i32::MAX, [1_546_188_226, 1_245_540_515]),
        ] {
            let table = Tokens {
                font_body: Fx::from_units(full),
                ..TOKENS
            };
            let [_, body, _] = reduced_sizes(&table);
            assert_eq!(body.map(Fx::units), expected, "{full}");
        }
    }

    /// So are the reduced sizes, those of every font tier and those of the
    /// smallest and the largest font size that a layout accepts.
    #[test]
    fn the_font_sizes_are_sizes_that_kosmo_text_lays_out() {
        let lays_out = |value: Fx| kosmo_text::MIN_SIZE <= value && value <= kosmo_text::MAX_SIZE;
        for tier in FontTier::ALL {
            let table = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
            for size in [FontSize::Small, FontSize::Body, FontSize::Large] {
                assert!(lays_out(table.font_size(size)), "{tier:?} {size:?}");
            }
            for value in reduced_sizes(&table).into_iter().flatten() {
                assert!(lays_out(value), "{tier:?} {value:?}");
            }
        }
        let bounds = Tokens {
            font_small: kosmo_text::MIN_SIZE,
            font_large: kosmo_text::MAX_SIZE,
            ..TOKENS
        };
        for value in reduced_sizes(&bounds).into_iter().flatten() {
            assert!(lays_out(value), "{value:?}");
        }
    }

    #[test]
    fn the_color_pairs_meet_wcag_contrast_thresholds() {
        let pairs: [(ColorToken, ColorToken, f64, f64); 16] = [
            // Text pairs: AA >= 4.5:1 standard, AAA >= 7.0:1 high contrast.
            (ColorToken::Text, ColorToken::Background, 4.5, 7.0),
            (ColorToken::Text, ColorToken::Surface, 4.5, 7.0),
            (ColorToken::TextSecondary, ColorToken::Background, 4.5, 7.0),
            (ColorToken::TextSecondary, ColorToken::Surface, 4.5, 7.0),
            (ColorToken::Accent, ColorToken::Background, 4.5, 7.0),
            (ColorToken::AccentText, ColorToken::Accent, 4.5, 7.0),
            (ColorToken::Error, ColorToken::Background, 4.5, 7.0),
            (ColorToken::Error, ColorToken::Surface, 4.5, 7.0),
            // `Selection` lies only behind these two. `Error` on it would
            // have 4.36:1 in high contrast, so an error in a selection
            // keeps its underline and not its colour.
            (ColorToken::Text, ColorToken::Selection, 4.5, 7.0),
            (ColorToken::TextSecondary, ColorToken::Selection, 4.5, 7.0),
            // Non-text UI pairs: >= 3.0:1 standard, >= 7.0:1 high contrast.
            (ColorToken::Border, ColorToken::Background, 3.0, 7.0),
            (ColorToken::Border, ColorToken::Surface, 3.0, 7.0),
            (ColorToken::FocusRing, ColorToken::Background, 3.0, 7.0),
            (ColorToken::FocusRing, ColorToken::Surface, 3.0, 7.0),
            // Disabled text pairs: >= 3.0:1 standard, >= 4.5:1 high contrast.
            (ColorToken::TextDisabled, ColorToken::Background, 3.0, 4.5),
            (ColorToken::TextDisabled, ColorToken::Surface, 3.0, 4.5),
        ];
        let standard = Tokens::for_appearance(Appearance::STANDARD);
        let high_contrast = Tokens::for_appearance(Appearance::new(
            ContrastMode::HighContrast,
            FontTier::Standard,
        ));
        for (fg, bg, std_min, hc_min) in pairs {
            let std_ratio = contrast_ratio(standard.color(fg), standard.color(bg));
            assert!(
                std_ratio >= std_min,
                "standard {fg:?} on {bg:?}: {std_ratio:.2} < {std_min:.1}"
            );
            let hc_ratio = contrast_ratio(high_contrast.color(fg), high_contrast.color(bg));
            assert!(
                hc_ratio >= hc_min,
                "high contrast {fg:?} on {bg:?}: {hc_ratio:.2} < {hc_min:.1}"
            );
        }
        // Black on white is 21:1, identical colours are 1:1.
        let bw = contrast_ratio(Color::opaque(0, 0, 0), Color::opaque(255, 255, 255));
        assert!((bw - 21.0).abs() < 1e-12);
        let same = contrast_ratio(Color::opaque(128, 64, 32), Color::opaque(128, 64, 32));
        assert!((same - 1.0).abs() < 1e-12);
    }

    #[test]
    fn admits_accepts_the_values_of_the_tokens_and_rejects_untokened_values() {
        let rect = kosmo_types::Rect::new(
            kosmo_types::Point::default(),
            kosmo_types::Size::new(Fx::from_units(64), Fx::from_units(64)).unwrap(),
        );
        for mode in [ContrastMode::Standard, ContrastMode::HighContrast] {
            let table = Tokens::for_appearance(Appearance::new(mode, FontTier::Standard));
            for token in [
                ColorToken::Background,
                ColorToken::Text,
                ColorToken::TextSecondary,
                ColorToken::Accent,
                ColorToken::Error,
                ColorToken::Surface,
                ColorToken::Border,
                ColorToken::FocusRing,
                ColorToken::TextDisabled,
                ColorToken::AccentText,
                ColorToken::Selection,
            ] {
                let cmd = Command::FillRect {
                    rect,
                    color: table.color(token),
                };
                assert!(
                    table.admits(&cmd, false),
                    "{mode:?} did not admit {token:?}"
                );
            }
            // A measured leaf takes its colours from the tokens too.
            let untokened = Command::FillRect {
                rect,
                color: Color::opaque(0x12, 0x34, 0x56),
            };
            assert!(!table.admits(&untokened, false));
            assert!(!table.admits(&untokened, true));
        }
        // Check glyph font-size admission across all four font tiers and
        // rejection of another tier's font size.
        for tier in FontTier::ALL {
            let table = Tokens::for_appearance(Appearance::new(ContrastMode::Standard, tier));
            for size in [FontSize::Small, FontSize::Body, FontSize::Large] {
                let run = glyphs(&table, table.font_size(size));
                for reduced in [false, true] {
                    assert!(
                        table.admits(&run, reduced),
                        "{tier:?} did not admit {size:?}"
                    );
                }
            }
        }
        let double =
            Tokens::for_appearance(Appearance::new(ContrastMode::Standard, FontTier::Double));
        let standard_small = glyphs(&double, TOKENS.font_size(FontSize::Small));
        assert!(!double.admits(&standard_small, false));
    }

    /// Without the flag every reduced size is refused, since none equals a
    /// font size of its tier.
    #[test]
    fn a_reduced_size_is_admitted_only_when_reduced_sizes_are_allowed() {
        for (tier, expected) in REDUCED {
            for mode in [ContrastMode::Standard, ContrastMode::HighContrast] {
                let table = Tokens::for_appearance(Appearance::new(mode, tier));
                for units in expected.into_iter().flatten() {
                    let run = glyphs(&table, Fx::from_units(units));
                    assert!(!table.admits(&run, false), "{mode:?} {tier:?} {units}");
                    assert!(table.admits(&run, true), "{mode:?} {tier:?} {units}");
                }
            }
        }
    }

    /// 737 units is the first reduced size of body text. The units beside it
    /// and a reduced size of the next font tier are sizes of no token.
    #[test]
    fn a_size_beside_a_reduced_size_is_refused_when_reduced_sizes_are_allowed() {
        assert!(TOKENS.admits(&glyphs(&TOKENS, Fx::from_units(737)), true));
        for units in [736, 738, 691] {
            let run = glyphs(&TOKENS, Fx::from_units(units));
            assert!(!TOKENS.admits(&run, true), "{units}");
        }
    }
}
