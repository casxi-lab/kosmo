//! Standalone frame-time measurement binary for the eight calculator work-count
//! scenarios across both window sizes (`480x200` and `2400x1080`).
//!
//! Compiles with default features of `kosmo-calc` (neither `call-probes` nor
//! `test-hooks`), reuses the shared plain-text scenario scripts and headless
//! driver in `tests/work_scripts/mod.rs`, and prints machine-readable TSV rows
//! reporting four metrics per `(scenario, size)`:
//! - `cold_frame`: fresh `FontSet` + `VelloRasterizer` + `RenderTarget`, glyph
//!   prepare + whole-surface rasterization of the captured frame(s);
//! - `raster_full`: warm `VelloRasterizer` whole-surface rasterization of the
//!   captured frame(s);
//! - `raster_cutout`: warm `VelloRasterizer` cut-out partial redraw clipped to
//!   the captured frame's actual `Damage` rectangles (identical to
//!   `raster_full` on scenario 08 because every font-tier change redraws the
//!   entire surface);
//! - `e2e_measured`: full headless execution (`Shell` + `HeadlessBackend` +
//!   `CalcProgressAnimation` + `step_animated_round`) over the entire measured
//!   segment to quiescence (scenarios 01..=07), or over each individual
//!   font-tier switch across the script's `cycle-font-tiers` step (scenario 08,
//!   ignoring `--e2e-samples`).
//!
//! Each metric reports sample count `n` and nearest-rank `p50`, `p95`, and
//! `max` in milliseconds (microsecond resolution, integer arithmetic only).
//! Debug builds refuse to run unless `--allow-debug` is passed explicitly.

#[path = "../tests/work_scripts/mod.rs"]
mod work_scripts;

use std::env;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use kosmo_sdk::kosmo_platform::{Clock as _, PixelSize, SurfaceId};
use kosmo_sdk::kosmo_render::{
    DisplayList, ImageStore, Rasterizer as _, RenderTarget, VelloRasterizer,
};
use kosmo_sdk::kosmo_text::{FontSet, MATH_BYTES, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{BufferDesc, Damage, PixelFormat};
use kosmo_sdk::kosmo_ui::{CYCLE_FONT_TIER, Command, FontTier, RoundEnd};

use work_scripts::{
    Hooks, SCENARIOS, SIZES, Scenario, Session, Step, WorkScript, golden_name, run_script,
    scenario_by_number,
};

const FORMAT_VERSION: u32 = 1;
const DEFAULT_COLD_SAMPLES: usize = 30;
const DEFAULT_RASTER_WARMUP: usize = 3;
const DEFAULT_RASTER_SAMPLES: usize = 30;
const DEFAULT_E2E_SAMPLES: usize = 30;

struct Config {
    scripts_dir: PathBuf,
    scenario_filter: Option<usize>,
    size_filter: Option<(u32, u32)>,
    cold_samples: usize,
    raster_warmup: usize,
    raster_samples: usize,
    e2e_samples: usize,
    allow_debug: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scripts_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/work-counts"),
            scenario_filter: None,
            size_filter: None,
            cold_samples: DEFAULT_COLD_SAMPLES,
            raster_warmup: DEFAULT_RASTER_WARMUP,
            raster_samples: DEFAULT_RASTER_SAMPLES,
            e2e_samples: DEFAULT_E2E_SAMPLES,
            allow_debug: false,
        }
    }
}

fn parse_size_arg(raw: &str) -> Result<(u32, u32), String> {
    let Some((w, h)) = raw.split_once('x') else {
        return Err(format!("invalid --size {raw:?}: expected WxH"));
    };
    let width: u32 = w
        .parse()
        .map_err(|_| format!("invalid --size width in {raw:?}"))?;
    let height: u32 = h
        .parse()
        .map_err(|_| format!("invalid --size height in {raw:?}"))?;
    if width == 0 || height == 0 {
        return Err(format!("invalid --size {raw:?}: dimensions must be > 0"));
    }
    Ok((width, height))
}

fn parse_positive(flag: &str, raw: &str) -> Result<usize, String> {
    let value: usize = raw
        .parse()
        .map_err(|_| format!("invalid integer for {flag}: {raw:?}"))?;
    if value == 0 {
        return Err(format!("{flag} must be >= 1"));
    }
    Ok(value)
}

enum Action {
    Run(Config),
    Help,
}

const USAGE: &str = "usage: frame_times [--scripts-dir DIR] [--scenario 1..=8] [--size WxH] \
                     [--cold-samples N] [--raster-samples N] [--e2e-samples N] [--allow-debug]\n\
                     defaults: --cold-samples 30 --raster-samples 30 --e2e-samples 30 \
                     (raster warmup: 3; scenario 08 e2e_measured ignores --e2e-samples and times \
                     all switches of its cycle-font-tiers step)";

fn parse_args() -> Result<Action, String> {
    let mut cfg = Config::default();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--scripts-dir" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--scripts-dir requires a path".to_string())?;
                cfg.scripts_dir = PathBuf::from(value);
            }
            "--scenario" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--scenario requires 1..=8".to_string())?;
                let num = parse_positive("--scenario", &value)?;
                if scenario_by_number(num).is_none() {
                    return Err(format!("--scenario out of range 1..=8: {num}"));
                }
                cfg.scenario_filter = Some(num);
            }
            "--size" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--size requires WxH".to_string())?;
                cfg.size_filter = Some(parse_size_arg(&value)?);
            }
            "--cold-samples" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--cold-samples requires N".to_string())?;
                cfg.cold_samples = parse_positive("--cold-samples", &value)?;
            }
            "--raster-samples" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--raster-samples requires N".to_string())?;
                cfg.raster_samples = parse_positive("--raster-samples", &value)?;
            }
            "--e2e-samples" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--e2e-samples requires N".to_string())?;
                cfg.e2e_samples = parse_positive("--e2e-samples", &value)?;
            }
            "--allow-debug" => {
                cfg.allow_debug = true;
            }
            "--help" | "-h" => return Ok(Action::Help),
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    Ok(Action::Run(cfg))
}

#[derive(Clone)]
struct CapturedFrame {
    surface_role: &'static str,
    surface_size: PixelSize,
    list: DisplayList,
    damage_rects: Vec<[u32; 4]>,
}

struct CapturedMeasured {
    total_frames: usize,
    frames: Vec<CapturedFrame>,
}

fn surface_role_name(session: &Session, surface: SurfaceId) -> &'static str {
    if surface == session.main {
        "main"
    } else if session.palette_surface() == Some(surface) {
        "palette"
    } else if session.popup_surface() == Some(surface) {
        "popup"
    } else {
        "aux"
    }
}

impl CapturedFrame {
    fn surface_label(&self) -> String {
        format!(
            "{}@{}x{}",
            self.surface_role,
            self.surface_size.width(),
            self.surface_size.height()
        )
    }

    fn surface_pixels(&self) -> u64 {
        u64::from(self.surface_size.width()) * u64::from(self.surface_size.height())
    }

    fn damage_pixels(&self) -> u64 {
        self.damage_rects
            .iter()
            .map(|&[_, _, w, h]| u64::from(w) * u64::from(h))
            .sum()
    }

    fn rgba_desc(&self) -> Result<BufferDesc, String> {
        let width = self.surface_size.width();
        let height = self.surface_size.height();
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| format!("stride overflow for {width}x{height}"))?;
        BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
            .map_err(|err| format!("invalid Rgba8Premul desc {width}x{height}: {err:?}"))
    }

    fn cutout_damage(&self, desc: BufferDesc) -> Damage {
        let mut damage = Damage::new(desc);
        for &[x, y, w, h] in &self.damage_rects {
            damage.add(x, y, w, h);
        }
        damage
    }
}

/// Runs `script` once at `size` and captures presented frames in the measured
/// section (first frame for scenarios 1..=7; first 4 frames covering all 4 font
/// tiers for scenario 8), while also counting every presented frame in the
/// measured section.
fn capture_measured_frames(
    scenario: Scenario,
    script: &WorkScript,
    size: (u32, u32),
) -> Result<CapturedMeasured, String> {
    struct CaptureHooks {
        limit: usize,
        total_frames: usize,
        frames: Vec<CapturedFrame>,
        error: Option<String>,
    }

    impl Hooks for CaptureHooks {
        fn on_measured_round(&mut self, session: &Session, end: &RoundEnd) {
            self.total_frames = self.total_frames.saturating_add(end.output.frames.len());
            if self.error.is_some() || self.frames.len() >= self.limit {
                return;
            }
            for (surface, list, damage) in &end.output.frames {
                if self.frames.len() >= self.limit {
                    break;
                }
                let Some(surface_size) = session.shell.size(*surface) else {
                    self.error = Some(format!("missing size for surface {surface:?}"));
                    return;
                };
                let surface_role = surface_role_name(session, *surface);
                let damage_rects = damage
                    .rects()
                    .iter()
                    .map(|r| [r.x(), r.y(), r.width(), r.height()])
                    .collect();
                self.frames.push(CapturedFrame {
                    surface_role,
                    surface_size,
                    list: list.clone(),
                    damage_rects,
                });
            }
        }

        fn on_end_measure(&mut self, _session: &Session) -> Result<(), String> {
            if let Some(err) = self.error.take() {
                return Err(err);
            }
            Ok(())
        }
    }

    let limit = if scenario.number == 8 { 4 } else { 1 };
    let mut hooks = CaptureHooks {
        limit,
        total_frames: 0,
        frames: Vec::new(),
        error: None,
    };
    let _ = run_script(script, size, &mut hooks)?;
    if hooks.frames.is_empty() {
        return Err(format!(
            "scenario {} ({}) {}x{} presented zero frames in measured section",
            scenario.number, scenario.slug, size.0, size.1
        ));
    }
    if scenario.number == 8 {
        if hooks.frames.len() != 4 {
            return Err(format!(
                "scenario 8 {}x{} expected 4 captured font-tier frames, got {}",
                size.0,
                size.1,
                hooks.frames.len()
            ));
        }
        let first = &hooks.frames[0];
        for (idx, frame) in hooks.frames.iter().enumerate().skip(1) {
            if frame.surface_role != first.surface_role
                || frame.surface_size != first.surface_size
                || frame.damage_rects != first.damage_rects
            {
                return Err(format!(
                    "scenario 8 {}x{} captured frame {idx} diverged in surface or damage metadata",
                    size.0, size.1
                ));
            }
        }
    }
    Ok(CapturedMeasured {
        total_frames: hooks.total_frames,
        frames: hooks.frames,
    })
}

fn duration_ns(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn measure_cold_frames(frames: &[CapturedFrame], samples: usize) -> Result<Vec<u64>, String> {
    let mut out = Vec::with_capacity(samples);
    for i in 0..samples {
        let frame = &frames[i % frames.len()];
        let desc = frame.rgba_desc()?;
        let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES)
            .map_err(|err| format!("build FontSet: {err}"))?;
        let mut rasterizer = VelloRasterizer::new();
        let mut target = RenderTarget::new(desc).ok_or("allocate cold RenderTarget")?;
        let whole = target.whole();

        let start = Instant::now();
        fonts
            .prepare(&frame.list, &mut rasterizer)
            .map_err(|err| format!("cold prepare glyphs: {err}"))?;
        let work = rasterizer
            .render(
                &frame.list,
                &whole,
                fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("cold render: {err:?}"))?;
        let elapsed = duration_ns(start);
        black_box((work, target.bytes().first().copied()));
        out.push(elapsed);
    }
    Ok(out)
}

fn measure_warm_raster(
    frames: &[CapturedFrame],
    warmup: usize,
    samples: usize,
    cutout: bool,
) -> Result<Vec<u64>, String> {
    let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES)
        .map_err(|err| format!("build FontSet: {err}"))?;
    let mut rasterizer = VelloRasterizer::new();
    let desc = frames[0].rgba_desc()?;
    let mut target = RenderTarget::new(desc).ok_or("allocate warm RenderTarget")?;
    let whole = target.whole();

    // Prepare every glyph run and populate the target once before timing.
    let mut damages = Vec::with_capacity(frames.len());
    for frame in frames {
        let frame_desc = frame.rgba_desc()?;
        if frame_desc != desc {
            return Err("captured frames had mismatched surface sizes".to_string());
        }
        fonts
            .prepare(&frame.list, &mut rasterizer)
            .map_err(|err| format!("warm prepare glyphs: {err}"))?;
        let _ = rasterizer
            .render(
                &frame.list,
                &whole,
                fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("warm seed render: {err:?}"))?;
        damages.push(if cutout {
            frame.cutout_damage(desc)
        } else {
            whole
        });
    }

    for i in 0..warmup {
        let idx = i % frames.len();
        let work = rasterizer
            .render(
                &frames[idx].list,
                &damages[idx],
                fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("warm warmup render: {err:?}"))?;
        black_box((work, target.bytes().first().copied()));
    }

    let mut out = Vec::with_capacity(samples);
    for i in 0..samples {
        let idx = i % frames.len();
        let start = Instant::now();
        let work = rasterizer
            .render(
                &frames[idx].list,
                &damages[idx],
                fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .map_err(|err| format!("warm render: {err:?}"))?;
        let elapsed = duration_ns(start);
        black_box((work, target.bytes().first().copied()));
        out.push(elapsed);
    }
    Ok(out)
}

fn measure_e2e_measured(
    scenario: Scenario,
    script: &WorkScript,
    size: (u32, u32),
    samples: usize,
) -> Result<Vec<u64>, String> {
    if scenario.number == 8 {
        // Time each individual font-tier switch across the script's
        // `cycle-font-tiers N` step (80 switches for N = 20) after running the
        // warmup section unmeasured.
        struct NoopHooks;
        impl Hooks for NoopHooks {}

        let warmup_only = WorkScript {
            warmup: script.warmup.clone(),
            measured: vec![Step::Settle],
        };
        let mut hooks = NoopHooks;
        let mut session = run_script(&warmup_only, size, &mut hooks)?;
        let cycles = match script.measured.as_slice() {
            [Step::CycleFontTiers(n)] => *n,
            _ => {
                return Err(
                    "scenario 8 measured section must be a single `cycle-font-tiers N` step"
                        .to_string(),
                );
            }
        };
        let tiers = [
            FontTier::Large,
            FontTier::ExtraLarge,
            FontTier::Double,
            FontTier::Standard,
        ];
        let mut out = Vec::with_capacity(cycles * tiers.len());
        for cycle in 1..=cycles {
            for expected in tiers {
                let next = session.backend.now().saturating_add_nanos(1_000_000);
                session
                    .backend
                    .advance_to(next)
                    .map_err(|err| format!("advance clock: {err}"))?;
                let start = Instant::now();
                let accepted = session.shell.dispatch_command(
                    &Command {
                        id: CYCLE_FONT_TIER,
                        text: None,
                    },
                    next,
                );
                if !accepted {
                    return Err(format!("cycle {cycle}: CYCLE_FONT_TIER rejected"));
                }
                let ends = session.settle_with(&mut |_, _| {})?;
                let elapsed = duration_ns(start);
                black_box(ends.len());
                let actual = session.shell.app().appearance().font_tier;
                if actual != expected {
                    return Err(format!(
                        "cycle {cycle}: expected {expected:?}, got {actual:?}"
                    ));
                }
                out.push(elapsed);
            }
        }
        return Ok(out);
    }

    struct TimingHooks {
        started: Option<Instant>,
        elapsed_ns: Option<u64>,
    }

    impl Hooks for TimingHooks {
        fn on_begin_measure(&mut self, _session: &mut Session) -> Result<(), String> {
            self.started = Some(Instant::now());
            Ok(())
        }

        fn on_end_measure(&mut self, _session: &Session) -> Result<(), String> {
            let started = self
                .started
                .ok_or_else(|| "missing on_begin_measure timestamp".to_string())?;
            self.elapsed_ns = Some(duration_ns(started));
            Ok(())
        }
    }

    let mut out = Vec::with_capacity(samples);
    for _ in 0..samples {
        let mut hooks = TimingHooks {
            started: None,
            elapsed_ns: None,
        };
        let session = run_script(script, size, &mut hooks)?;
        let elapsed = hooks
            .elapsed_ns
            .ok_or_else(|| "missing measured elapsed duration".to_string())?;
        black_box(session.shell.size(session.main));
        out.push(elapsed);
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Stats {
    n: usize,
    p50_ns: u64,
    p95_ns: u64,
    max_ns: u64,
}

fn summarize(mut samples: Vec<u64>) -> Result<Stats, String> {
    if samples.is_empty() {
        return Err("cannot summarize empty sample vector".to_string());
    }
    samples.sort_unstable();
    let n = samples.len();
    let pick = |pct: usize| -> u64 {
        let idx = (n.saturating_mul(pct))
            .div_ceil(100)
            .saturating_sub(1)
            .min(n - 1);
        samples[idx]
    };
    Ok(Stats {
        n,
        p50_ns: pick(50),
        p95_ns: pick(95),
        max_ns: samples[n - 1],
    })
}

fn fmt_ms(ns: u64) -> String {
    let us = ns / 1_000;
    format!("{}.{:03}", us / 1_000, us % 1_000)
}

fn run(cfg: &Config) -> Result<(), String> {
    if cfg!(debug_assertions) && !cfg.allow_debug {
        return Err(
            "refusing to report timings from a debug build; rebuild with --release \
             (or pass --allow-debug for an unrecorded smoke test)"
                .to_string(),
        );
    }
    let profile = if cfg!(debug_assertions) {
        "debug (UNOPTIMIZED; NOT FOR RECORDING)"
    } else {
        "release"
    };
    println!("# format_version={FORMAT_VERSION}");
    println!(
        "# profile={profile} os={} arch={}",
        env::consts::OS,
        env::consts::ARCH
    );
    println!(
        "# config cold_samples={} raster_warmup={} raster_samples={} e2e_samples={} \
         (scenario 08 e2e_measured ignores --e2e-samples and times all switches of its \
         cycle-font-tiers step, 80 for 20 cycles)",
        cfg.cold_samples, cfg.raster_warmup, cfg.raster_samples, cfg.e2e_samples
    );
    println!(
        "# metrics: nearest-rank p50/p95/max in ms (1 us resolution, integer arithmetic); \
         cold_frame and raster_full rasterize the whole surface, while raster_cutout clips to \
         damage_rects; raster metrics time the first presented frame of the measured segment \
         (or the first 4 font-tier frames for scenario 08), while e2e_measured times the entire \
         measured segment to quiescence (scenarios 01..07) or each individual font-tier switch \
         (scenario 08)"
    );
    println!(
        "# note: in scenario 08 (font-tier-cycle), every font-tier change redraws the entire \
         surface, so raster_cutout and raster_full measure the same full-surface area"
    );
    println!(
        "case\tmetric\tn\tp50_ms\tp95_ms\tmax_ms\tsurface\tmeasured_frames\tframe_scope\t\
         damage_rects\tdamage_pixels\tsurface_pixels"
    );

    for scenario in SCENARIOS {
        if cfg
            .scenario_filter
            .is_some_and(|want| want != scenario.number)
        {
            continue;
        }
        let script_file = cfg.scripts_dir.join(scenario.file);
        let script = WorkScript::read(&script_file)?;
        for size in SIZES {
            if cfg.size_filter.is_some_and(|want| want != size) {
                continue;
            }
            let case = golden_name(scenario, size);
            let captured = capture_measured_frames(scenario, &script, size)?;
            let first = &captured.frames[0];
            let surf_label = first.surface_label();
            let measured_frames = captured.total_frames;
            let rects = first.damage_rects.len();
            let dmg_px = first.damage_pixels();
            let surf_px = first.surface_pixels();
            let raster_scope = if scenario.number == 8 {
                "first_4_tiers"
            } else {
                "first_frame"
            };
            let e2e_scope = if scenario.number == 8 {
                "per_switch"
            } else {
                "full_segment"
            };

            let metrics = [
                (
                    "cold_frame",
                    raster_scope,
                    summarize(measure_cold_frames(&captured.frames, cfg.cold_samples)?)?,
                ),
                (
                    "raster_full",
                    raster_scope,
                    summarize(measure_warm_raster(
                        &captured.frames,
                        cfg.raster_warmup,
                        cfg.raster_samples,
                        false,
                    )?)?,
                ),
                (
                    "raster_cutout",
                    raster_scope,
                    summarize(measure_warm_raster(
                        &captured.frames,
                        cfg.raster_warmup,
                        cfg.raster_samples,
                        true,
                    )?)?,
                ),
                (
                    "e2e_measured",
                    e2e_scope,
                    summarize(measure_e2e_measured(
                        scenario,
                        &script,
                        size,
                        cfg.e2e_samples,
                    )?)?,
                ),
            ];

            for (metric, scope, st) in metrics {
                println!(
                    "{case}\t{metric}\t{}\t{}\t{}\t{}\t{surf_label}\t{measured_frames}\t{scope}\t\
                     {rects}\t{dmg_px}\t{surf_px}",
                    st.n,
                    fmt_ms(st.p50_ns),
                    fmt_ms(st.p95_ns),
                    fmt_ms(st.max_ns),
                );
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(Action::Run(cfg)) => cfg,
        Ok(Action::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };
    match run(&cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
