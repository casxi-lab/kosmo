//! Shared plain-text work-count scenario scripts and headless driver.
//!
//! Each scenario script in `tests/scripts/work-counts/` is run directly through
//! `Shell` + `HeadlessBackend` + `CalcProgressAnimation` + `step_animated_round`
//! without `test-hooks` or `call-probes`, so the same module is shared by
//! `tests/work_counts.rs`, `tests/palette.rs`, and `examples/frame_times.rs`.

#![allow(
    dead_code,
    reason = "work_counts, palette, and frame_times each use a subset of these helpers"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kosmo_calc::{
    CalcAuxSurfaces, CalcProgressAnimation, Calculator, Jobs, MAX_ROUNDS, SURFACE_FORMAT,
    SURFACE_HEIGHT, SURFACE_WIDTH, resources, step_animated_round,
};
use kosmo_sdk::kosmo_backend_headless::HeadlessBackend;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::{
    Clock as _, PixelSize, PlatformCaps, PlatformEvent, SurfaceId, SurfacePort as _,
    SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_render::{
    DisplayList, ImageStore, Rasterizer as _, RenderTarget, VelloRasterizer,
};
use kosmo_sdk::kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    BufferDesc, Damage, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, NamedKey, PixelFormat,
};
use kosmo_sdk::kosmo_ui::{
    CYCLE_FONT_TIER, Command, CommandId, FontTier, RoundEnd, SCROLL_DOWN, Shell, Stamp,
};
use sha2::{Digest as _, Sha256};

/// The two window sizes measured for every work-count scenario: the standard
/// standalone calculator window and a landscape 2400x1080 window.
pub const SIZES: [(u32, u32); 2] = [(SURFACE_WIDTH, SURFACE_HEIGHT), (2400, 1080)];

/// One named work-count scenario and its script file under
/// `tests/scripts/work-counts/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scenario {
    /// One-based scenario number (1 through 8).
    pub number: usize,
    /// Stable lowercase slug used in `.count` golden names and reports.
    pub slug: &'static str,
    /// File name inside `tests/scripts/work-counts/`.
    pub file: &'static str,
}

/// All eight work-count scenarios in canonical order.
pub const SCENARIOS: [Scenario; 8] = [
    Scenario {
        number: 1,
        slug: "input-key",
        file: "01-input-key.script",
    },
    Scenario {
        number: 2,
        slug: "denominator-char",
        file: "02-denominator-char.script",
    },
    Scenario {
        number: 3,
        slug: "nested-64",
        file: "03-nested-64.script",
    },
    Scenario {
        number: 4,
        slug: "piecewise-cell",
        file: "04-piecewise-cell.script",
    },
    Scenario {
        number: 5,
        slug: "history-scroll",
        file: "05-history-scroll.script",
    },
    Scenario {
        number: 6,
        slug: "result-appears",
        file: "06-result-appears.script",
    },
    Scenario {
        number: 7,
        slug: "palette-caret-blink",
        file: "07-palette-caret-blink.script",
    },
    Scenario {
        number: 8,
        slug: "font-tier-cycle",
        file: "08-font-tier-cycle.script",
    },
];

/// Returns the `.count` golden stem `<slug>-<width>x<height>` for `scenario`
/// and `size`.
pub fn golden_name(scenario: Scenario, (width, height): (u32, u32)) -> String {
    format!("{}-{width}x{height}", scenario.slug)
}

/// Returns the path of `scenario`'s plain-text script file.
pub fn script_path(scenario: Scenario) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts/work-counts")
        .join(scenario.file)
}

/// Finds a scenario by its one-based number (1..=8).
pub fn scenario_by_number(number: usize) -> Option<Scenario> {
    SCENARIOS.iter().copied().find(|s| s.number == number)
}

/// Surface addressed by a key or focus step in a work script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetSurface {
    Main,
    Popup,
    Palette,
}

/// Named command dispatched via `Shell::dispatch_command`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptCommand {
    ScrollDown,
    CycleFontTier,
}

impl ScriptCommand {
    fn id(self) -> CommandId {
        match self {
            ScriptCommand::ScrollDown => SCROLL_DOWN,
            ScriptCommand::CycleFontTier => CYCLE_FONT_TIER,
        }
    }
}

/// One executable instruction in a `work-script 1` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key {
        target: TargetSurface,
        meaning: KeyMeaning,
        mods: ModSet,
    },
    Type {
        target: TargetSurface,
        text: String,
    },
    Repeat {
        count: usize,
        step: Box<Step>,
    },
    ForSize {
        width: u32,
        height: u32,
        step: Box<Step>,
    },
    Settle,
    Rounds(usize),
    FocusIn(TargetSurface),
    PlanValue {
        expr: String,
        gate: Option<Gate>,
    },
    SubmitValue(String),
    Release {
        job: usize,
        gate: Gate,
    },
    AdvanceNs(u64),
    Dispatch(ScriptCommand),
    CycleFontTiers(usize),
}

/// A parsed `work-script 1` split into warmup and measured sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkScript {
    pub warmup: Vec<Step>,
    pub measured: Vec<Step>,
}

impl WorkScript {
    /// Reads and parses the script at `path`.
    pub fn read(path: &Path) -> Result<WorkScript, String> {
        let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        WorkScript::parse(&text).map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Parses a `work-script 1` text.
    pub fn parse(text: &str) -> Result<WorkScript, String> {
        let mut lines = text.lines().enumerate();
        let header = loop {
            let Some((idx, raw)) = lines.next() else {
                return Err("empty work script".to_string());
            };
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            break (idx + 1, line);
        };
        if header.1 != "work-script 1" {
            return Err(format!(
                "line {}: expected `work-script 1`, found {:?}",
                header.0, header.1
            ));
        }

        let mut warmup = Vec::new();
        let mut measured = Vec::new();
        let mut in_measured = false;

        for (idx, raw) in lines {
            let line_no = idx + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "measure" {
                if in_measured {
                    return Err(format!("line {line_no}: duplicate `measure` directive"));
                }
                in_measured = true;
                continue;
            }
            let step = parse_step(line).map_err(|err| format!("line {line_no}: {err}"))?;
            if in_measured {
                measured.push(step);
            } else {
                warmup.push(step);
            }
        }

        if !in_measured {
            return Err("missing `measure` boundary directive".to_string());
        }
        if measured.is_empty() {
            return Err("measured section has no steps".to_string());
        }
        Ok(WorkScript { warmup, measured })
    }
}

fn parse_step(line: &str) -> Result<Step, String> {
    let mut parts = line.split_whitespace();
    let Some(verb) = parts.next() else {
        return Err("empty step".to_string());
    };
    match verb {
        "key" => {
            let target = parse_target(parts.next().ok_or("`key` missing target")?)?;
            let meaning = parse_meaning(parts.next().ok_or("`key` missing meaning")?)?;
            let mods = match parts.next() {
                Some(tok) => {
                    let value = tok
                        .strip_prefix("mods=")
                        .ok_or_else(|| format!("unexpected `key` token {tok:?}"))?;
                    parse_mods(value)?
                }
                None => ModSet::EMPTY,
            };
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected trailing token {extra:?}"));
            }
            Ok(Step::Key {
                target,
                meaning,
                mods,
            })
        }
        "type" => {
            let rest = line
                .strip_prefix("type")
                .map(str::trim_start)
                .ok_or("`type` missing arguments")?;
            let Some((target_tok, text)) = rest.split_once(' ') else {
                return Err("`type` missing text".to_string());
            };
            if text.is_empty() {
                return Err("`type` text must not be empty".to_string());
            }
            Ok(Step::Type {
                target: parse_target(target_tok)?,
                text: text.to_string(),
            })
        }
        "repeat" => {
            let count_tok = parts.next().ok_or("`repeat` missing count")?;
            let count: usize = count_tok
                .parse()
                .map_err(|_| format!("invalid repeat count {count_tok:?}"))?;
            if count == 0 {
                return Err("`repeat` count must be positive".to_string());
            }
            let after_verb = line
                .strip_prefix("repeat")
                .map(str::trim_start)
                .and_then(|s| s.strip_prefix(count_tok))
                .map(str::trim_start)
                .ok_or("`repeat` missing nested step")?;
            let inner = parse_step(after_verb)?;
            Ok(Step::Repeat {
                count,
                step: Box::new(inner),
            })
        }
        "for-size" => {
            let size_tok = parts.next().ok_or("`for-size` missing WxH")?;
            let (width, height) = parse_size(size_tok)?;
            let after_size = line
                .strip_prefix("for-size")
                .map(str::trim_start)
                .and_then(|s| s.strip_prefix(size_tok))
                .map(str::trim_start)
                .ok_or("`for-size` missing nested step")?;
            let inner = parse_step(after_size)?;
            Ok(Step::ForSize {
                width,
                height,
                step: Box::new(inner),
            })
        }
        "settle" => {
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `settle`: {extra:?}"));
            }
            Ok(Step::Settle)
        }
        "step-rounds" => {
            let count_tok = parts.next().ok_or("`step-rounds` missing count")?;
            let count: usize = count_tok
                .parse()
                .map_err(|_| format!("invalid `step-rounds` count {count_tok:?}"))?;
            if count == 0 {
                return Err("`step-rounds` count must be positive".to_string());
            }
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `step-rounds`: {extra:?}"));
            }
            Ok(Step::Rounds(count))
        }
        "focus-in" => {
            let target = parse_target(parts.next().ok_or("`focus-in` missing target")?)?;
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `focus-in`: {extra:?}"));
            }
            Ok(Step::FocusIn(target))
        }
        "plan-value" => {
            let expr = line
                .strip_prefix("plan-value")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("`plan-value` missing expression")?;
            Ok(Step::PlanValue {
                expr: expr.to_string(),
                gate: None,
            })
        }
        "plan-value-gated" => {
            let gate_tok = parts.next().ok_or("`plan-value-gated` missing gate")?;
            let gate = parse_gate(gate_tok)?;
            let expr = line
                .strip_prefix("plan-value-gated")
                .map(str::trim_start)
                .and_then(|s| s.strip_prefix(gate_tok))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("`plan-value-gated` missing expression")?;
            Ok(Step::PlanValue {
                expr: expr.to_string(),
                gate: Some(gate),
            })
        }
        "submit-value" => {
            let expr = line
                .strip_prefix("submit-value")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("`submit-value` missing expression")?;
            Ok(Step::SubmitValue(expr.to_string()))
        }
        "release" => {
            let job_tok = parts.next().ok_or("`release` missing job index")?;
            let job: usize = job_tok
                .parse()
                .map_err(|_| format!("invalid job index {job_tok:?}"))?;
            let gate = parse_gate(parts.next().ok_or("`release` missing gate")?)?;
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `release`: {extra:?}"));
            }
            Ok(Step::Release { job, gate })
        }
        "advance-ns" => {
            let nanos_tok = parts.next().ok_or("`advance-ns` missing nanoseconds")?;
            let nanos: u64 = nanos_tok
                .parse()
                .map_err(|_| format!("invalid nanoseconds {nanos_tok:?}"))?;
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `advance-ns`: {extra:?}"));
            }
            Ok(Step::AdvanceNs(nanos))
        }
        "dispatch" => {
            let cmd_tok = parts.next().ok_or("`dispatch` missing command")?;
            let cmd = match cmd_tok {
                "scroll-down" => ScriptCommand::ScrollDown,
                "cycle-font-tier" => ScriptCommand::CycleFontTier,
                other => return Err(format!("unknown dispatch command {other:?}")),
            };
            if let Some(extra) = parts.next() {
                return Err(format!("unexpected token after `dispatch`: {extra:?}"));
            }
            Ok(Step::Dispatch(cmd))
        }
        "cycle-font-tiers" => {
            let count_tok = parts.next().ok_or("`cycle-font-tiers` missing count")?;
            let count: usize = count_tok
                .parse()
                .map_err(|_| format!("invalid cycle count {count_tok:?}"))?;
            if count == 0 {
                return Err("`cycle-font-tiers` count must be positive".to_string());
            }
            if let Some(extra) = parts.next() {
                return Err(format!(
                    "unexpected token after `cycle-font-tiers`: {extra:?}"
                ));
            }
            Ok(Step::CycleFontTiers(count))
        }
        other => Err(format!("unknown step verb {other:?}")),
    }
}

fn parse_target(token: &str) -> Result<TargetSurface, String> {
    match token {
        "main" => Ok(TargetSurface::Main),
        "popup" => Ok(TargetSurface::Popup),
        "palette" => Ok(TargetSurface::Palette),
        other => Err(format!("unknown target surface {other:?}")),
    }
}

fn parse_meaning(token: &str) -> Result<KeyMeaning, String> {
    if let Some(ch) = token.strip_prefix("char:") {
        let mut chars = ch.chars();
        let Some(c) = chars.next() else {
            return Err("empty `char:` meaning".to_string());
        };
        if chars.next().is_some() {
            return Err(format!("multi-char `char:` meaning {token:?}"));
        }
        return Ok(KeyMeaning::Char(c));
    }
    if let Some(name) = token.strip_prefix("named:") {
        let key = match name {
            "left" => NamedKey::LEFT,
            "right" => NamedKey::RIGHT,
            "up" => NamedKey::UP,
            "down" => NamedKey::DOWN,
            "execute" => NamedKey::EXECUTE,
            "cancel" => NamedKey::CANCEL,
            "delete" => NamedKey::DELETE,
            "page-up" => NamedKey::PAGE_UP,
            "page-down" => NamedKey::PAGE_DOWN,
            other => return Err(format!("unknown named key {other:?}")),
        };
        return Ok(KeyMeaning::Named(key));
    }
    Err(format!("invalid key meaning {token:?}"))
}

fn parse_mods(token: &str) -> Result<ModSet, String> {
    let mut bits = 0u16;
    if token == "none" {
        return Ok(ModSet::EMPTY);
    }
    for part in token.split('+') {
        match part {
            "ctrl" => bits |= 0x01,
            "shift" => bits |= 0x02,
            "alt" => bits |= 0x04,
            other => return Err(format!("unknown modifier {other:?}")),
        }
    }
    Ok(ModSet::from_bits(bits))
}

fn parse_gate(token: &str) -> Result<Gate, String> {
    match token {
        "finished" => Ok(Gate::Finished),
        other => Err(format!("unknown gate {other:?}")),
    }
}

fn parse_size(token: &str) -> Result<(u32, u32), String> {
    let Some((w, h)) = token.split_once('x') else {
        return Err(format!("invalid size {token:?}"));
    };
    let width: u32 = w
        .parse()
        .map_err(|_| format!("invalid width in {token:?}"))?;
    let height: u32 = h
        .parse()
        .map_err(|_| format!("invalid height in {token:?}"))?;
    Ok((width, height))
}

fn hid_usage(meaning: KeyMeaning) -> u16 {
    match meaning {
        KeyMeaning::Char(c) => match c {
            'a'..='z' => 0x04 + u16::from(c as u8 - b'a'),
            'A'..='Z' => 0x04 + u16::from(c as u8 - b'A'),
            '1'..='9' => 0x1e + u16::from(c as u8 - b'1'),
            '0' => 0x27,
            ' ' => 0x2c,
            '-' => 0x2d,
            '+' | '=' => 0x2e,
            '(' => 0x26,
            ')' => 0x27,
            '*' => 0x25,
            '^' => 0x23,
            '/' => 0x38,
            ',' | '<' => 0x36,
            '.' | '>' => 0x37,
            _ => 0x04,
        },
        KeyMeaning::Named(named) => match named {
            NamedKey::EXECUTE => 0x28,
            NamedKey::CANCEL => 0x29,
            NamedKey::DELETE => 0x2a,
            NamedKey::PAGE_UP => 0x4b,
            NamedKey::PAGE_DOWN => 0x4e,
            NamedKey::RIGHT => 0x4f,
            NamedKey::LEFT => 0x50,
            NamedKey::DOWN => 0x51,
            NamedKey::UP => 0x52,
            _ => 0x04,
        },
    }
}

struct ZeroClock;

impl JobClock for ZeroClock {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(ZeroClock)
    }
}

/// Live headless calculator session driven by a [`WorkScript`].
pub struct Session {
    pub shell: Shell<Calculator<ControllableBackend>>,
    pub backend: HeadlessBackend,
    pub progress: CalcProgressAnimation,
    pub main: SurfaceId,
    pub size: (u32, u32),
    next_focus_gen: u64,
}

impl Session {
    /// Creates a fresh calculator session with main window `size = (width, height)`.
    pub fn new(size: (u32, u32)) -> Result<Session, String> {
        let output = PixelSize::new(size.0, size.1)
            .ok_or_else(|| format!("invalid surface size {}x{}", size.0, size.1))?;
        let caps = PlatformCaps::new(vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul], output);
        let mut backend = HeadlessBackend::new(caps, resources());
        let main = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: output,
                format: SURFACE_FORMAT,
            })
            .map_err(|err| format!("create main surface: {err}"))?;
        let layer = JobLayer::new(ControllableBackend::new(), Box::new(ZeroClock));
        let jobs = Jobs::new(layer).map_err(|err| format!("open jobs session: {err:?}"))?;
        let shell = Shell::new(Calculator::new(jobs.session()), jobs);
        let mut session = Session {
            shell,
            backend,
            progress: CalcProgressAnimation::new(),
            main,
            size,
            next_focus_gen: 2,
        };
        session.settle_with(&mut |_, _| {})?;
        let Some((stamp, holds)) = session.shell.runtime().focus(session.main) else {
            return Err("main surface never received focus".to_string());
        };
        if !holds {
            return Err("main surface does not hold focus after startup".to_string());
        }
        session.next_focus_gen = stamp.generation.get().saturating_add(1);
        Ok(session)
    }

    /// Returns the currently open context-menu popup surface, if any.
    pub fn popup_surface(&self) -> Option<SurfaceId> {
        self.progress.aux().and_then(CalcAuxSurfaces::popup_surface)
    }

    /// Returns the currently open command-palette surface, if any.
    pub fn palette_surface(&self) -> Option<SurfaceId> {
        self.progress
            .aux()
            .and_then(CalcAuxSurfaces::palette_surface)
    }

    /// Returns every live surface managed by this session, sorted by ID.
    pub fn live_surfaces(&self) -> Vec<SurfaceId> {
        let mut surfaces = vec![self.main];
        if let Some(aux) = self.progress.aux() {
            for sid in [
                aux.popup_surface(),
                aux.palette_surface(),
                aux.panel_surface(),
                aux.dialog_surface(),
            ]
            .into_iter()
            .flatten()
            {
                if !surfaces.contains(&sid) {
                    surfaces.push(sid);
                }
            }
        }
        surfaces.sort_by_key(|s| s.get());
        surfaces
    }

    fn resolve_target(&self, target: TargetSurface) -> Result<SurfaceId, String> {
        match target {
            TargetSurface::Main => Ok(self.main),
            TargetSurface::Popup => self
                .popup_surface()
                .ok_or_else(|| "no open context-menu popup surface".to_string()),
            TargetSurface::Palette => self
                .palette_surface()
                .ok_or_else(|| "no open command-palette surface".to_string()),
        }
    }

    fn advance_tick(&mut self) -> Result<MonoTime, String> {
        let next = self.backend.now().saturating_add_nanos(1_000_000);
        self.backend
            .advance_to(next)
            .map_err(|err| format!("advance clock: {err}"))?;
        Ok(next)
    }

    fn inject_key(
        &mut self,
        target: TargetSurface,
        meaning: KeyMeaning,
        mods: ModSet,
    ) -> Result<(), String> {
        let surface = self.resolve_target(target)?;
        let (stamp, holds) = self
            .shell
            .runtime()
            .focus(surface)
            .ok_or_else(|| format!("surface {surface:?} has no focus stamp"))?;
        if !holds {
            return Err(format!("surface {surface:?} does not hold focus"));
        }
        let time = self.advance_tick()?;
        let event = KeyEvent {
            usage: HidUsage::new(0x07, hid_usage(meaning)),
            meaning,
            mods,
            action: KeyAction::Press,
            time,
            synthetic: false,
        };
        self.backend
            .inject(PlatformEvent::Key {
                surface,
                stamp,
                event,
            })
            .map_err(|err| format!("inject key: {err}"))
    }

    fn inject_focus_in(&mut self, target: TargetSurface) -> Result<(), String> {
        let surface = self.resolve_target(target)?;
        let epoch = self
            .shell
            .runtime()
            .focus(self.main)
            .map_or(Epoch::new(1), |(stamp, _)| stamp.epoch);
        let focus_gen = FocusGen::new(self.next_focus_gen);
        self.next_focus_gen = self.next_focus_gen.saturating_add(1);
        self.backend
            .inject(PlatformEvent::FocusIn {
                surface,
                stamp: Stamp::new(epoch, focus_gen),
            })
            .map_err(|err| format!("inject focus-in: {err}"))
    }

    fn plan_value(&mut self, expr: &str, gate: Option<Gate>) {
        let versions = self.shell.app().scratchpad().versions();
        let (source, context, settings) = (
            versions.source.get(),
            versions.context.get(),
            versions.settings.get(),
        );
        let payload = format!("value\t{source}\t{context}\t{settings}\t{expr}\n");
        let report = RequestReport::new(
            OutcomeKind::Value,
            ErrorClass::NoError,
            Some(payload.into_bytes()),
            EchoedVersions::new(source, context, settings),
        );
        let mut plan = Plan::new().request(report);
        if let Some(gate) = gate {
            plan = plan.gate(gate, Release::Manual);
        }
        let backend = self.shell.port_mut().layer_mut().controllable();
        let order = backend.received();
        backend.plan(order, plan);
    }

    fn step_one_round(&mut self) -> Result<RoundEnd, String> {
        let deadline = self.shell.next_deadline();
        step_animated_round(
            &mut self.shell,
            &mut self.backend,
            self.main,
            deadline,
            &mut self.progress,
        )
        .map_err(|err| format!("step_animated_round: {err}"))
    }

    fn is_due(&self) -> bool {
        self.shell
            .next_deadline()
            .is_some_and(|deadline| deadline <= self.backend.now())
    }

    /// Runs animated rounds until the calculator is completely idle.
    pub fn settle_with(
        &mut self,
        on_round: &mut dyn FnMut(&Session, &RoundEnd),
    ) -> Result<Vec<RoundEnd>, String> {
        let mut ends = Vec::new();
        for _ in 0..MAX_ROUNDS {
            let quiet = !self.shell.has_receipts() && !self.is_due();
            let end = self.step_one_round()?;
            on_round(self, &end);
            let done = end.wait == WaitEnd::Idle
                && end.output.frames.is_empty()
                && !self.shell.has_receipts()
                && !self.is_due()
                && self.shell.port().unfinished() == 0;
            ends.push(end);
            if quiet && done {
                return Ok(ends);
            }
        }
        Err(format!(
            "calculator did not settle within {MAX_ROUNDS} rounds"
        ))
    }
}

/// Optional lifecycle hooks invoked while running a [`WorkScript`].
pub trait Hooks {
    /// Called immediately before each round of a warmup `step-rounds N` step
    /// (`step_1_based` in `1..=N`).
    fn on_before_warmup_step_round(&mut self, _step_1_based: usize, _session: &Session) {}

    /// Called immediately after each round of a warmup `step-rounds N` step
    /// (`step_1_based` in `1..=N`).
    fn on_after_warmup_step_round(
        &mut self,
        _step_1_based: usize,
        _session: &Session,
        _end: &RoundEnd,
    ) {
    }

    /// Called at the `measure` boundary, after warmup completes and before any
    /// measured step executes.
    fn on_begin_measure(&mut self, _session: &mut Session) -> Result<(), String> {
        Ok(())
    }

    /// Called after every `step_animated_round` executed during the measured
    /// section.
    fn on_measured_round(&mut self, _session: &Session, _end: &RoundEnd) {}

    /// Called after each completed 4-tier cycle in `cycle-font-tiers N`
    /// (`cycle_1_based` in `1..=N`).
    fn on_cycle_done(&mut self, _cycle_1_based: usize, _session: &Session) {}

    /// Called immediately after the last step of the measured section finishes.
    fn on_end_measure(&mut self, _session: &Session) -> Result<(), String> {
        Ok(())
    }
}

/// No-op hooks implementation.
pub struct NoHooks;

impl Hooks for NoHooks {}

/// Runs `script` on a fresh session of `size`, invoking `hooks` at the
/// measurement boundaries and rounds, and returns the settled session.
pub fn run_script(
    script: &WorkScript,
    size: (u32, u32),
    hooks: &mut dyn Hooks,
) -> Result<Session, String> {
    let mut session = Session::new(size)?;
    for step in &script.warmup {
        exec_step(&mut session, step, false, hooks)?;
    }
    hooks.on_begin_measure(&mut session)?;
    for step in &script.measured {
        exec_step(&mut session, step, true, hooks)?;
    }
    hooks.on_end_measure(&session)?;
    Ok(session)
}

/// Loads `scenario`'s script from disk and runs it at `size` with `hooks`.
pub fn run_scenario(
    scenario: Scenario,
    size: (u32, u32),
    hooks: &mut dyn Hooks,
) -> Result<Session, String> {
    let script = WorkScript::read(&script_path(scenario))?;
    run_script(&script, size, hooks)
}

fn exec_step(
    session: &mut Session,
    step: &Step,
    measured: bool,
    hooks: &mut dyn Hooks,
) -> Result<(), String> {
    match step {
        Step::Key {
            target,
            meaning,
            mods,
        } => session.inject_key(*target, *meaning, *mods),
        Step::Type { target, text } => {
            // Inject in modest chunks so the headless backend event queue never overflows.
            const CHUNK: usize = 32;
            let chars: Vec<char> = text.chars().collect();
            for chunk in chars.chunks(CHUNK) {
                for &ch in chunk {
                    session.inject_key(*target, KeyMeaning::Char(ch), ModSet::EMPTY)?;
                }
                if chars.len() > CHUNK {
                    settle_step(session, measured, hooks)?;
                }
            }
            Ok(())
        }
        Step::Repeat { count, step } => {
            for _ in 0..*count {
                exec_step(session, step, measured, hooks)?;
            }
            Ok(())
        }
        Step::ForSize {
            width,
            height,
            step,
        } => {
            if session.size == (*width, *height) {
                exec_step(session, step, measured, hooks)?;
            }
            Ok(())
        }
        Step::Settle => settle_step(session, measured, hooks),
        Step::Rounds(count) => {
            for i in 1..=*count {
                if !measured {
                    hooks.on_before_warmup_step_round(i, session);
                }
                let end = session.step_one_round()?;
                if measured {
                    hooks.on_measured_round(session, &end);
                } else {
                    hooks.on_after_warmup_step_round(i, session, &end);
                }
            }
            Ok(())
        }
        Step::FocusIn(target) => session.inject_focus_in(*target),
        Step::PlanValue { expr, gate } => {
            session.plan_value(expr, *gate);
            Ok(())
        }
        Step::SubmitValue(expr) => {
            session.plan_value(expr, None);
            session.inject_key(
                TargetSurface::Main,
                KeyMeaning::Named(NamedKey::EXECUTE),
                ModSet::EMPTY,
            )?;
            settle_step(session, measured, hooks)
        }
        Step::Release { job, gate } => {
            session
                .shell
                .port_mut()
                .layer_mut()
                .controllable()
                .release(*job, *gate);
            Ok(())
        }
        Step::AdvanceNs(nanos) => {
            let next = session.backend.now().saturating_add_nanos(*nanos);
            session
                .backend
                .advance_to(next)
                .map_err(|err| format!("advance clock by {nanos} ns: {err}"))
        }
        Step::Dispatch(cmd) => {
            let now = session.backend.now();
            if !session.shell.dispatch_command(
                &Command {
                    id: cmd.id(),
                    text: None,
                },
                now,
            ) {
                return Err(format!("dispatch_command({cmd:?}) was rejected"));
            }
            settle_step(session, measured, hooks)
        }
        Step::CycleFontTiers(cycles) => {
            const TIERS: [FontTier; 4] = [
                FontTier::Large,
                FontTier::ExtraLarge,
                FontTier::Double,
                FontTier::Standard,
            ];
            for cycle in 1..=*cycles {
                for expected in TIERS {
                    let now = session.advance_tick()?;
                    if !session.shell.dispatch_command(
                        &Command {
                            id: CYCLE_FONT_TIER,
                            text: None,
                        },
                        now,
                    ) {
                        return Err("CYCLE_FONT_TIER was rejected".to_string());
                    }
                    settle_step(session, measured, hooks)?;
                    let actual = session.shell.app().appearance().font_tier;
                    if actual != expected {
                        return Err(format!(
                            "cycle {cycle}: expected font tier {expected:?}, got {actual:?}"
                        ));
                    }
                }
                if measured {
                    hooks.on_cycle_done(cycle, session);
                }
            }
            Ok(())
        }
    }
}

fn settle_step(session: &mut Session, measured: bool, hooks: &mut dyn Hooks) -> Result<(), String> {
    if measured {
        let _ = session.settle_with(&mut |s, end| hooks.on_measured_round(s, end))?;
    } else {
        let _ = session.settle_with(&mut |_, _| {})?;
    }
    Ok(())
}

/// Format code matching `kosmo-testkit::pixels::format_code` for the 16-byte
/// pixel buffer digest header.
pub fn format_code(format: PixelFormat) -> Option<u32> {
    match format {
        PixelFormat::Rgba8Premul => Some(1),
        PixelFormat::Xrgb8888 => Some(2),
        PixelFormat::Rgb565 => Some(3),
        PixelFormat::Argb8888Premul => Some(4),
        _ => None,
    }
}

/// Computes the SHA-256 of a pixel buffer encoded with the 16-byte
/// little-endian `[width, height, stride, format_code]` header followed by
/// `bytes`, matching `kosmo-testkit::pixels::PixelDigest`.
pub fn pixel_digest(desc: BufferDesc, bytes: &[u8]) -> Option<[u8; 32]> {
    let code = format_code(desc.format())?;
    let mut hasher = Sha256::new();
    for field in [desc.width(), desc.height(), desc.stride(), code] {
        hasher.update(field.to_le_bytes());
    }
    hasher.update(bytes);
    Some(hasher.finalize().into())
}

/// Encodes `bytes` as lowercase hexadecimal.
pub fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Rasterizes a whole display list on a fresh `Rgba8Premul` render target of
/// `size` using `fonts` and `rasterizer`, returning its [`pixel_digest`].
pub fn render_frame_digest(
    fonts: &mut FontSet,
    rasterizer: &mut VelloRasterizer,
    list: &DisplayList,
    size: PixelSize,
) -> Result<[u8; 32], String> {
    let (width, height) = (size.width(), size.height());
    let stride = width
        .checked_mul(4)
        .ok_or_else(|| format!("stride overflow for {width}x{height}"))?;
    let desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
        .map_err(|err| format!("invalid buffer desc {width}x{height}: {err:?}"))?;
    let mut target = RenderTarget::new(desc)
        .ok_or_else(|| format!("allocate render target {width}x{height}"))?;
    let whole = target.whole();
    fonts
        .prepare(list, rasterizer)
        .map_err(|err| format!("prepare glyphs: {err}"))?;
    rasterizer
        .render(
            list,
            &whole,
            fonts.glyphs(),
            &ImageStore::EMPTY,
            &mut target,
        )
        .map_err(|err| format!("render frame: {err:?}"))?;
    pixel_digest(desc, target.bytes()).ok_or_else(|| "unknown Rgba8Premul format code".to_string())
}

/// Runs `scenario` at `size`, collects every presented frame in
/// `[begin_measure, end_measure]` rendered with `VelloRasterizer + FontSet` and
/// every live surface's `LayoutTree::text()` at `end_measure`, and returns the
/// combined 64-character lowercase SHA-256 hex digest.
pub fn scenario_layout_and_pixel_digest(
    scenario: Scenario,
    size: (u32, u32),
) -> Result<String, String> {
    type RecordedFrame = (Vec<[u32; 4]>, [u8; 32]);

    struct Collector {
        fonts: FontSet,
        rasterizer: VelloRasterizer,
        frames: BTreeMap<u32, Vec<RecordedFrame>>,
        layouts: Vec<(u32, String)>,
        error: Option<String>,
    }

    impl Hooks for Collector {
        fn on_measured_round(&mut self, session: &Session, end: &RoundEnd) {
            if self.error.is_some() {
                return;
            }
            for (surface, list, damage) in &end.output.frames {
                let Some(surface_size) = session.shell.size(*surface) else {
                    self.error = Some(format!("missing size for presented surface {surface:?}"));
                    return;
                };
                let digest = match render_frame_digest(
                    &mut self.fonts,
                    &mut self.rasterizer,
                    list,
                    surface_size,
                ) {
                    Ok(d) => d,
                    Err(err) => {
                        self.error = Some(err);
                        return;
                    }
                };
                let rects: Vec<[u32; 4]> = damage
                    .rects()
                    .iter()
                    .map(|r| [r.x(), r.y(), r.width(), r.height()])
                    .collect();
                self.frames
                    .entry(surface.get())
                    .or_default()
                    .push((rects, digest));
            }
        }

        fn on_end_measure(&mut self, session: &Session) -> Result<(), String> {
            if let Some(err) = self.error.take() {
                return Err(err);
            }
            for surface in session.live_surfaces() {
                let tree =
                    session.shell.runtime().layout(surface).ok_or_else(|| {
                        format!("missing layout tree for live surface {surface:?}")
                    })?;
                self.layouts.push((surface.get(), tree.text()));
            }
            Ok(())
        }
    }

    let fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES)
        .map_err(|err| format!("build FontSet: {err}"))?;
    let mut collector = Collector {
        fonts,
        rasterizer: VelloRasterizer::new(),
        frames: BTreeMap::new(),
        layouts: Vec::new(),
        error: None,
    };
    let _ = run_scenario(scenario, size, &mut collector)?;

    let mut hasher = Sha256::new();
    hasher.update(b"kosmo-calc-work-digest-v1\n");
    hasher.update(format!("size={}x{}\n", size.0, size.1).as_bytes());

    for (surface_id, text) in &collector.layouts {
        hasher.update(format!("layout surface={surface_id} len={}\n", text.len()).as_bytes());
        hasher.update(text.as_bytes());
        hasher.update(b"\n");
    }

    for (surface_id, surface_frames) in &collector.frames {
        for (frame_index, (rects, pixel_sha)) in surface_frames.iter().enumerate() {
            hasher.update(
                format!(
                    "frame surface={surface_id} index={frame_index} rects={} pixel={}\n",
                    rects.len(),
                    hex_lower(pixel_sha),
                )
                .as_bytes(),
            );
            for [x, y, w, h] in rects {
                hasher.update(format!("rect {x} {y} {w} {h}\n").as_bytes());
            }
        }
    }

    Ok(hex_lower(&hasher.finalize()))
}

/// Helper to check whether `damage` is empty (kept for callers inspecting frame
/// damage).
pub fn damage_pixels(damage: &Damage) -> u64 {
    damage
        .rects()
        .iter()
        .map(|r| u64::from(r.width()) * u64::from(r.height()))
        .sum()
}
