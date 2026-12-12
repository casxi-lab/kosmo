//! Canonical representation and tokenization of `kosmo-indicator` outcomes and
//! observable states for bounded exhaustive verification and frozen vectors.
//!
//! Tokens use only fixed domain names, never `Debug` output, so vectors remain
//! deterministic and replayable outside Rust.

use kosmo_indicator::{
    AssetKey, GlyphKey, Indicator, IndicatorDrawPlan, Outcome, OutputKey, PolicyState, Rejection,
    ShellHealth, ShortCodeError,
};

use crate::{APPS, Checked, OUTPUTS};

/// Policy state reduced to the finite scope's tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopePolicy {
    Unknown,
    Normal,
    Restricted7F3A42,
}

/// Shell health reduced to the finite scope's tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopeShell {
    Healthy,
    Unresponsive,
}

/// Summary of one configured output's ordered draw commands.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OutputSummary {
    pub output: usize,
    pub assets: Vec<AssetToken>,
}

/// Canonical asset token emitted for a draw command inside an output plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssetToken {
    BackgroundStrip,
    StatusUnknown,
    StatusNormal,
    StatusRestricted,
    ShortGlyph(char),
    TimerGlyph(char),
    CaptureActive,
    CaptureInactive,
    DegradedStop,
    DegradedSwitch,
    ForegroundOwner(usize),
    ForegroundNone,
}

/// Canonical outcome of one `Indicator::step`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Accepted(Vec<OutputSummary>),
    Rejected(&'static str),
}

/// Canonical observable state read through `Indicator`'s public queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub policy: ScopePolicy,
    pub capture_active: bool,
    pub foreground_app: Option<usize>,
    pub shell_health: ScopeShell,
    pub check_key_held: bool,
    pub outputs: Vec<usize>,
}

/// Maps an output key to its index in `0..OUTPUTS`.
pub fn output_index(key: OutputKey) -> Checked<usize> {
    usize::try_from(key.get())
        .ok()
        .filter(|index| *index < OUTPUTS)
        .ok_or_else(|| format!("output key {key:?} is outside the exhaustive scope"))
}

/// Maps a foreground app key (`1..=APPS`) to its zero-based index in `0..APPS`.
pub fn app_index(id: kosmo_indicator::AppId) -> Checked<usize> {
    let raw = id.get();
    if raw == 0 {
        return Err("app id 0 is outside the exhaustive scope".to_string());
    }
    usize::try_from(raw - 1)
        .ok()
        .filter(|index| *index < APPS)
        .ok_or_else(|| format!("app id {id:?} is outside the exhaustive scope"))
}

fn glyph_char(glyph: GlyphKey) -> char {
    match glyph {
        GlyphKey::Digit0 => '0',
        GlyphKey::Digit1 => '1',
        GlyphKey::Digit2 => '2',
        GlyphKey::Digit3 => '3',
        GlyphKey::Digit4 => '4',
        GlyphKey::Digit5 => '5',
        GlyphKey::Digit6 => '6',
        GlyphKey::Digit7 => '7',
        GlyphKey::Digit8 => '8',
        GlyphKey::Digit9 => '9',
        GlyphKey::HexA => 'A',
        GlyphKey::HexB => 'B',
        GlyphKey::HexC => 'C',
        GlyphKey::HexD => 'D',
        GlyphKey::HexE => 'E',
        GlyphKey::HexF => 'F',
        GlyphKey::Colon => ':',
    }
}

/// Canonical rejection token name.
pub fn rejection_name(rejection: Rejection) -> &'static str {
    match rejection {
        Rejection::InvalidShortCode(ShortCodeError::Empty) => "invalid-short-code-empty",
        Rejection::InvalidShortCode(ShortCodeError::TooLong) => "invalid-short-code-too-long",
        Rejection::InvalidShortCode(ShortCodeError::InvalidCharacter) => "invalid-short-code-char",
        Rejection::EmptyRect => "empty-rect",
        Rejection::RectOverflow => "rect-overflow",
        Rejection::RectTooSmall => "rect-too-small",
        Rejection::OutputsFull => "outputs-full",
        Rejection::UnknownOutput => "unknown-output",
    }
}

/// Projects a draw plan into canonical per-output asset sequences.
pub fn plan_summary(plan: &IndicatorDrawPlan) -> Checked<Vec<OutputSummary>> {
    let mut out = Vec::with_capacity(plan.outputs.len());
    for output_plan in &plan.outputs {
        let output = output_index(output_plan.output)?;
        let mut assets = Vec::with_capacity(output_plan.commands.len());
        for cmd in &output_plan.commands {
            let token = match cmd.asset {
                AssetKey::BackgroundStrip => AssetToken::BackgroundStrip,
                AssetKey::StatusUnknown => AssetToken::StatusUnknown,
                AssetKey::StatusNormal => AssetToken::StatusNormal,
                AssetKey::StatusRestricted => AssetToken::StatusRestricted,
                AssetKey::ShortCodeGlyph(g) => AssetToken::ShortGlyph(glyph_char(g)),
                AssetKey::TimerGlyph(g) => AssetToken::TimerGlyph(glyph_char(g)),
                AssetKey::CaptureActive => AssetToken::CaptureActive,
                AssetKey::CaptureInactive => AssetToken::CaptureInactive,
                AssetKey::DegradedStop => AssetToken::DegradedStop,
                AssetKey::DegradedSwitch => AssetToken::DegradedSwitch,
                AssetKey::ForegroundOwner(app) => AssetToken::ForegroundOwner(app_index(app)?),
                AssetKey::ForegroundNone => AssetToken::ForegroundNone,
            };
            assets.push(token);
        }
        out.push(OutputSummary { output, assets });
    }
    Ok(out)
}

/// Projects a core step outcome into canonical [`Seen`].
pub fn seen(outcome: &Outcome) -> Checked<Seen> {
    match outcome {
        Outcome::Accepted(plan) => Ok(Seen::Accepted(plan_summary(plan)?)),
        Outcome::Rejected(rejection) => Ok(Seen::Rejected(rejection_name(*rejection))),
    }
}

/// Projects the core's queryable state into canonical [`Observed`].
pub fn observed(core: &Indicator) -> Checked<Observed> {
    let state = core.trusted_state();
    let policy = match state.policy {
        PolicyState::Unknown => ScopePolicy::Unknown,
        PolicyState::Normal => ScopePolicy::Normal,
        PolicyState::Restricted {
            short_code,
            elapsed_s,
        } if short_code.as_bytes() == b"7F3A" && elapsed_s == 42 => ScopePolicy::Restricted7F3A42,
        other => return Err(format!("unexpected restricted policy state {other:?}")),
    };
    let foreground_app = match state.foreground_app {
        Some(app) => Some(app_index(app)?),
        None => None,
    };
    let shell_health = match state.shell_health {
        ShellHealth::Healthy => ScopeShell::Healthy,
        ShellHealth::Unresponsive => ScopeShell::Unresponsive,
    };
    let mut outputs = Vec::with_capacity(core.output_count());
    for &key in core.outputs().keys() {
        outputs.push(output_index(key)?);
    }
    Ok(Observed {
        policy,
        capture_active: state.capture_active,
        foreground_app,
        shell_health,
        check_key_held: state.check_key_held,
        outputs,
    })
}

impl OutputSummary {
    /// Formats one output's asset list into compact canonical tokens.
    ///
    /// Adjacent short-code glyphs are grouped as `sc:<hex>` and adjacent timer
    /// glyphs as `tm:<MM:SS>` while preserving exact order of every command.
    pub fn token(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut idx = 0;
        while idx < self.assets.len() {
            match self.assets[idx] {
                AssetToken::BackgroundStrip => {
                    parts.push("bg".to_string());
                    idx += 1;
                }
                AssetToken::StatusUnknown => {
                    parts.push("st:unk".to_string());
                    idx += 1;
                }
                AssetToken::StatusNormal => {
                    parts.push("st:norm".to_string());
                    idx += 1;
                }
                AssetToken::StatusRestricted => {
                    parts.push("st:rest".to_string());
                    idx += 1;
                }
                AssetToken::ShortGlyph(_) => {
                    let mut text = String::from("sc:");
                    while let Some(AssetToken::ShortGlyph(ch)) = self.assets.get(idx) {
                        text.push(*ch);
                        idx += 1;
                    }
                    parts.push(text);
                }
                AssetToken::TimerGlyph(_) => {
                    let mut text = String::from("tm:");
                    while let Some(AssetToken::TimerGlyph(ch)) = self.assets.get(idx) {
                        text.push(*ch);
                        idx += 1;
                    }
                    parts.push(text);
                }
                AssetToken::CaptureActive => {
                    parts.push("cap:on".to_string());
                    idx += 1;
                }
                AssetToken::CaptureInactive => {
                    parts.push("cap:off".to_string());
                    idx += 1;
                }
                AssetToken::DegradedStop => {
                    parts.push("deg:stop".to_string());
                    idx += 1;
                }
                AssetToken::DegradedSwitch => {
                    parts.push("deg:switch".to_string());
                    idx += 1;
                }
                AssetToken::ForegroundOwner(app) => {
                    parts.push(format!("fg:a{app}"));
                    idx += 1;
                }
                AssetToken::ForegroundNone => {
                    parts.push("fg:none".to_string());
                    idx += 1;
                }
            }
        }
        format!("o{}:{}", self.output, parts.join("+"))
    }
}

impl Seen {
    /// Serializes the step outcome to its canonical TSV column string.
    pub fn tokens(&self) -> String {
        match self {
            Seen::Accepted(plans) if plans.is_empty() => "-".to_string(),
            Seen::Accepted(plans) => plans
                .iter()
                .map(OutputSummary::token)
                .collect::<Vec<_>>()
                .join(";"),
            Seen::Rejected(reason) => format!("rejected:{reason}"),
        }
    }
}

impl Observed {
    /// Serializes observable state as
    /// `<policy>:<capture>:<foreground>:<shell>:<check>:<outputs>`.
    pub fn tokens(&self) -> String {
        let policy = match self.policy {
            ScopePolicy::Unknown => "unk",
            ScopePolicy::Normal => "norm",
            ScopePolicy::Restricted7F3A42 => "rest",
        };
        let capture = if self.capture_active { "on" } else { "off" };
        let fg = self
            .foreground_app
            .map_or_else(|| "none".to_string(), |app| format!("a{app}"));
        let shell = match self.shell_health {
            ScopeShell::Healthy => "ok",
            ScopeShell::Unresponsive => "deg",
        };
        let check = if self.check_key_held { "held" } else { "up" };
        let outputs = if self.outputs.is_empty() {
            "none".to_string()
        } else {
            self.outputs
                .iter()
                .map(|o| format!("o{o}"))
                .collect::<Vec<_>>()
                .join("+")
        };
        format!("{policy}:{capture}:{fg}:{shell}:{check}:{outputs}")
    }
}
