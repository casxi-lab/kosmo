//! Deterministic draw plans emitted by the trusted indicator pure core.
//!
//! Draw plans reference only fixed asset keys, glyph keys, application
//! identifiers and integer pixel rectangles inside each output's reserved area.
//! The pure core holds no pixel buffers, bitmap bytes or font data.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::keys::{AppId, OutputKey};
use crate::rect::{MIN_RESERVED_WIDTH, ReservedRect};
use crate::state::{MAX_SHORT_CODE_LEN_CAP, PolicyState, ShellHealth, TrustedState};

/// Worst-case number of glyphs emitted by [`push_timer_glyphs`] (`71582788:15`
/// for `u32::MAX` seconds).
const MAX_TIMER_GLYPHS: usize = 11;

const _: () = assert!(
    MAX_SHORT_CODE_LEN_CAP + MAX_TIMER_GLYPHS <= MIN_RESERVED_WIDTH as usize,
    "minimum reserved width must accommodate the longest restricted short code and timer"
);

/// A fixed glyph identifier for restricted-mode short codes and elapsed timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GlyphKey {
    /// Decimal digit `0`.
    Digit0,
    /// Decimal digit `1`.
    Digit1,
    /// Decimal digit `2`.
    Digit2,
    /// Decimal digit `3`.
    Digit3,
    /// Decimal digit `4`.
    Digit4,
    /// Decimal digit `5`.
    Digit5,
    /// Decimal digit `6`.
    Digit6,
    /// Decimal digit `7`.
    Digit7,
    /// Decimal digit `8`.
    Digit8,
    /// Decimal digit `9`.
    Digit9,
    /// Uppercase hexadecimal digit `A`.
    HexA,
    /// Uppercase hexadecimal digit `B`.
    HexB,
    /// Uppercase hexadecimal digit `C`.
    HexC,
    /// Uppercase hexadecimal digit `D`.
    HexD,
    /// Uppercase hexadecimal digit `E`.
    HexE,
    /// Uppercase hexadecimal digit `F`.
    HexF,
    /// Timer separator `:`.
    Colon,
}

impl GlyphKey {
    /// Converts a validated ASCII digit or uppercase hexadecimal byte into a
    /// [`GlyphKey`].
    pub const fn from_short_code_byte(byte: u8) -> Option<GlyphKey> {
        match byte {
            b'0' => Some(GlyphKey::Digit0),
            b'1' => Some(GlyphKey::Digit1),
            b'2' => Some(GlyphKey::Digit2),
            b'3' => Some(GlyphKey::Digit3),
            b'4' => Some(GlyphKey::Digit4),
            b'5' => Some(GlyphKey::Digit5),
            b'6' => Some(GlyphKey::Digit6),
            b'7' => Some(GlyphKey::Digit7),
            b'8' => Some(GlyphKey::Digit8),
            b'9' => Some(GlyphKey::Digit9),
            b'A' => Some(GlyphKey::HexA),
            b'B' => Some(GlyphKey::HexB),
            b'C' => Some(GlyphKey::HexC),
            b'D' => Some(GlyphKey::HexD),
            b'E' => Some(GlyphKey::HexE),
            b'F' => Some(GlyphKey::HexF),
            _ => None,
        }
    }

    const fn from_decimal(digit: u32) -> GlyphKey {
        match digit {
            0 => GlyphKey::Digit0,
            1 => GlyphKey::Digit1,
            2 => GlyphKey::Digit2,
            3 => GlyphKey::Digit3,
            4 => GlyphKey::Digit4,
            5 => GlyphKey::Digit5,
            6 => GlyphKey::Digit6,
            7 => GlyphKey::Digit7,
            8 => GlyphKey::Digit8,
            _ => GlyphKey::Digit9,
        }
    }
}

/// A fixed asset reference blitted by the server's outer trusted-presentation
/// module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetKey {
    /// Background fill covering the output's full reserved indicator strip.
    BackgroundStrip,
    /// Fail-closed warning badge shown whenever policy state is `Unknown`.
    StatusUnknown,
    /// Normal status badge shown only when policy state is `Normal`.
    StatusNormal,
    /// Restricted-mode status badge shown when policy state is `Restricted`.
    StatusRestricted,
    /// Single fixed-advance glyph of a restricted-mode short code.
    ShortCodeGlyph(GlyphKey),
    /// Single fixed-advance glyph of a restricted-mode elapsed timer.
    TimerGlyph(GlyphKey),
    /// Active screen-capture indicator icon (present if and only if capture is
    /// active).
    CaptureActive,
    /// Inactive screen-capture indicator icon (present if and only if capture
    /// is inactive).
    CaptureInactive,
    /// Server-drawn stop control shown while the graphical shell is
    /// unresponsive.
    DegradedStop,
    /// Server-drawn switch control shown while the graphical shell is
    /// unresponsive.
    DegradedSwitch,
    /// Registered foreground application identity badge revealed only while the
    /// verification key is held.
    ForegroundOwner(AppId),
    /// Explicit "no foreground application" badge revealed while the
    /// verification key is held and no application is in the foreground.
    ForegroundNone,
}

/// One deterministic draw command inside an output's reserved indicator area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawCommand {
    /// Destination pixel rectangle, strictly non-empty and confined within the
    /// output's reserved area.
    pub rect: ReservedRect,
    /// Fixed asset key to blit into `rect`.
    pub asset: AssetKey,
}

/// Ordered draw commands for one configured logical output.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputDrawPlan {
    /// Target output key.
    pub output: OutputKey,
    /// Configured reserved area of this output.
    pub reserved: ReservedRect,
    /// Ordered draw commands, every target rectangle strictly within `reserved`.
    pub commands: Vec<DrawCommand>,
}

/// Deterministic draw plan across all configured outputs, ordered by ascending
/// [`OutputKey`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndicatorDrawPlan {
    /// Per-output draw plans in ascending [`OutputKey`] order.
    pub outputs: Vec<OutputDrawPlan>,
}

impl IndicatorDrawPlan {
    /// Returns the draw plan for `output`, if configured.
    pub fn for_output(&self, output: OutputKey) -> Option<&OutputDrawPlan> {
        self.outputs.iter().find(|plan| plan.output == output)
    }
}

/// Builds the complete draw plan across all outputs as a pure function of
/// `state` and `outputs`.
pub(crate) fn build_plan(
    state: TrustedState,
    outputs: &BTreeMap<OutputKey, ReservedRect>,
) -> IndicatorDrawPlan {
    let mut plans = Vec::with_capacity(outputs.len());
    for (&output, &reserved) in outputs {
        plans.push(build_output_plan(output, reserved, state));
    }
    IndicatorDrawPlan { outputs: plans }
}

/// Builds the draw plan for a single output as a pure function of `state` and
/// its validated `reserved` rectangle.
pub(crate) fn build_output_plan(
    output: OutputKey,
    reserved: ReservedRect,
    state: TrustedState,
) -> OutputDrawPlan {
    let mut commands = Vec::new();
    commands.push(DrawCommand {
        rect: reserved,
        asset: AssetKey::BackgroundStrip,
    });

    let top_height = reserved.height / 2;
    let bottom_height = reserved.height - top_height;
    let bottom_y = reserved.y + top_height;
    let band_width = reserved.width / 4;
    let band3_width = reserved.width - band_width * 3;
    let main_height = match state.policy {
        PolicyState::Restricted { .. } => top_height,
        PolicyState::Unknown | PolicyState::Normal => reserved.height,
    };

    let status_rect = ReservedRect::new(reserved.x, reserved.y, band_width, main_height);
    let capture_rect =
        ReservedRect::new(reserved.x + band_width, reserved.y, band_width, main_height);
    let shell_x = reserved.x + band_width * 2;
    let stop_width = band_width / 2;
    let switch_width = band_width - stop_width;
    let stop_rect = ReservedRect::new(shell_x, reserved.y, stop_width, main_height);
    let switch_rect =
        ReservedRect::new(shell_x + stop_width, reserved.y, switch_width, main_height);
    let check_rect = ReservedRect::new(
        reserved.x + band_width * 3,
        reserved.y,
        band3_width,
        main_height,
    );

    match state.policy {
        PolicyState::Unknown => {
            commands.push(DrawCommand {
                rect: status_rect,
                asset: AssetKey::StatusUnknown,
            });
        }
        PolicyState::Normal => {
            commands.push(DrawCommand {
                rect: status_rect,
                asset: AssetKey::StatusNormal,
            });
        }
        PolicyState::Restricted {
            short_code,
            elapsed_s,
        } => {
            commands.push(DrawCommand {
                rect: status_rect,
                asset: AssetKey::StatusRestricted,
            });

            let mut glyph_assets = Vec::new();
            for &byte in short_code.as_bytes() {
                if let Some(glyph) = GlyphKey::from_short_code_byte(byte) {
                    glyph_assets.push(AssetKey::ShortCodeGlyph(glyph));
                }
            }
            push_timer_glyphs(elapsed_s, &mut glyph_assets);

            if let Ok(count) = u32::try_from(glyph_assets.len())
                && count > 0
            {
                let glyph_width = reserved.width / count;
                if glyph_width > 0 {
                    for (index, asset) in glyph_assets.into_iter().enumerate() {
                        if let Ok(idx) = u32::try_from(index) {
                            let gx = reserved.x + idx * glyph_width;
                            commands.push(DrawCommand {
                                rect: ReservedRect::new(gx, bottom_y, glyph_width, bottom_height),
                                asset,
                            });
                        }
                    }
                }
            }
        }
    }

    let capture_asset = if state.capture_active {
        AssetKey::CaptureActive
    } else {
        AssetKey::CaptureInactive
    };
    commands.push(DrawCommand {
        rect: capture_rect,
        asset: capture_asset,
    });

    if state.shell_health == ShellHealth::Unresponsive {
        commands.push(DrawCommand {
            rect: stop_rect,
            asset: AssetKey::DegradedStop,
        });
        commands.push(DrawCommand {
            rect: switch_rect,
            asset: AssetKey::DegradedSwitch,
        });
    }

    if state.check_key_held {
        let owner_asset = match state.foreground_app {
            Some(app) => AssetKey::ForegroundOwner(app),
            None => AssetKey::ForegroundNone,
        };
        commands.push(DrawCommand {
            rect: check_rect,
            asset: owner_asset,
        });
    }

    OutputDrawPlan {
        output,
        reserved,
        commands,
    }
}

/// Formats `elapsed_s` as zero-padded `MM:SS` fixed glyph keys (at least two
/// minute digits, `:` separator, and two second digits; at most 11 glyphs even
/// at `u32::MAX`).
fn push_timer_glyphs(elapsed_s: u32, out: &mut Vec<AssetKey>) {
    let minutes = elapsed_s / 60;
    let seconds = elapsed_s % 60;

    let mut min_digits = [0_u32; 10];
    let mut len = 0_usize;
    let mut value = minutes;
    loop {
        if let Some(slot) = min_digits.get_mut(len) {
            *slot = value % 10;
            len += 1;
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
    if len < 2
        && let Some(slot) = min_digits.get_mut(len)
    {
        *slot = 0;
        len += 1;
    }
    for i in (0..len).rev() {
        if let Some(&digit) = min_digits.get(i) {
            out.push(AssetKey::TimerGlyph(GlyphKey::from_decimal(digit)));
        }
    }
    out.push(AssetKey::TimerGlyph(GlyphKey::Colon));
    out.push(AssetKey::TimerGlyph(GlyphKey::from_decimal(seconds / 10)));
    out.push(AssetKey::TimerGlyph(GlyphKey::from_decimal(seconds % 10)));
}
