//! Fixed-seed property test verifying that final-frame trusted presentation
//! matches an independent pure-state reference blitter pixel-for-pixel across
//! 64 seeds x 200 steps (12,800 steps total) and writes zero pixels outside
//! each output's configured reserved rectangle.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "property test harness and assertions"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kosmo_compositor::{
    ComposeOptions, FrameBuffer, PrivateCopies, compose_tree_scene_with_options,
};
use kosmo_indicator::{
    AppId, AssetKey, GlyphKey, Indicator, Input as IndicatorInput, Limits as IndicatorLimits,
    Outcome as IndicatorOutcome, OutputDrawPlan, OutputKey as IndicatorOutputKey, PolicyState,
    PolicyUpdate, ReservedRect, ShellHealth, TrustedState,
};
use kosmo_scene::{
    Input as SceneInput, Layer, Limits as SceneLimits, Outcome as SceneOutcome,
    OutputKey as SceneOutputKey, Rect as SceneRect, Rejection as SceneRejection, SessionKey, Size,
    ViewKey, ViewKind, ViewTree,
};
use kosmo_server::{FallbackAppIdRejected, OwnedBitmap, PeerId, TrustedPresentation};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

const SEEDS: u64 = 64;
const STEPS_PER_SEED: usize = 200;
const PX_HEADER_BYTES: usize = 16;
const FORMAT_RGBA8_PREMUL: u32 = 1;
const FG_OWNER_PREFIX_WIDTH: u32 = 32;
const HEX_GLYPH_ADVANCE: u32 = 8;
const HEX_DIGIT_COUNT: u32 = 6;
/// Independent local copy of the fallback AppId namespace tag (bit 63),
/// kept disjoint from production constants so the reference model stays self-contained.
const REF_FALLBACK_TAG: u64 = 1 << 63;

const fn ref_fallback_app_id(peer: PeerId) -> AppId {
    AppId::new(peer.0 | REF_FALLBACK_TAG)
}

#[derive(Clone, Copy)]
struct Geometry {
    width: u32,
    height: u32,
    reserved: ReservedRect,
}

const GEOMETRIES: [Geometry; 4] = [
    Geometry {
        width: 320,
        height: 240,
        reserved: ReservedRect::new(0, 0, 320, 24),
    },
    Geometry {
        width: 64,
        height: 48,
        reserved: ReservedRect::new(0, 0, 64, 16),
    },
    Geometry {
        width: 160,
        height: 96,
        reserved: ReservedRect::new(8, 8, 96, 16),
    },
    Geometry {
        width: 64,
        height: 32,
        reserved: ReservedRect::new(0, 0, 32, 8),
    },
];

/// Deterministic SplitMix64 generator with fixed seed stream.
struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    const fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    const fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) != 0
    }
}

/// Independently decoded `.px` bitmap for reference blitting.
#[derive(Clone)]
struct RefBitmap {
    width: u32,
    height: u32,
    stride: u32,
    pixels: Vec<u8>,
}

impl RefBitmap {
    fn load(path: &Path) -> Self {
        let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(
            bytes.len() >= PX_HEADER_BYTES,
            "truncated {}",
            path.display()
        );
        let width = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let height = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let stride = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let format = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        assert_eq!(format, FORMAT_RGBA8_PREMUL, "format of {}", path.display());
        let pixels = bytes[PX_HEADER_BYTES..].to_vec();
        assert!(pixels.len() >= (height as usize) * (stride as usize));
        Self {
            width,
            height,
            stride,
            pixels,
        }
    }

    fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        let stride = width * 4;
        assert_eq!(pixels.len(), (height as usize) * (stride as usize));
        Self {
            width,
            height,
            stride,
            pixels,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let off = (y as usize) * (self.stride as usize) + (x as usize) * 4;
        [
            self.pixels[off],
            self.pixels[off + 1],
            self.pixels[off + 2],
            self.pixels[off + 3],
        ]
    }
}

struct RefAssets {
    bg_strip: RefBitmap,
    status_unknown: RefBitmap,
    status_normal: RefBitmap,
    status_restricted: RefBitmap,
    capture_active: RefBitmap,
    capture_inactive: RefBitmap,
    degraded_stop: RefBitmap,
    degraded_switch: RefBitmap,
    fg_none: RefBitmap,
    fg_owner_prefix: RefBitmap,
    glyphs: [RefBitmap; 17],
}

impl RefAssets {
    fn load_from_disk() -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("trusted");
        let load = |name: &str| RefBitmap::load(&dir.join(name));
        Self {
            bg_strip: load("bg-strip.px"),
            status_unknown: load("status-unknown.px"),
            status_normal: load("status-normal.px"),
            status_restricted: load("status-restricted.px"),
            capture_active: load("capture-active.px"),
            capture_inactive: load("capture-inactive.px"),
            degraded_stop: load("degraded-stop.px"),
            degraded_switch: load("degraded-switch.px"),
            fg_none: load("fg-none.px"),
            fg_owner_prefix: load("fg-owner-prefix.px"),
            glyphs: [
                load("glyph-0.px"),
                load("glyph-1.px"),
                load("glyph-2.px"),
                load("glyph-3.px"),
                load("glyph-4.px"),
                load("glyph-5.px"),
                load("glyph-6.px"),
                load("glyph-7.px"),
                load("glyph-8.px"),
                load("glyph-9.px"),
                load("glyph-a.px"),
                load("glyph-b.px"),
                load("glyph-c.px"),
                load("glyph-d.px"),
                load("glyph-e.px"),
                load("glyph-f.px"),
                load("glyph-colon.px"),
            ],
        }
    }

    fn glyph(&self, key: GlyphKey) -> &RefBitmap {
        let idx = match key {
            GlyphKey::Digit0 => 0,
            GlyphKey::Digit1 => 1,
            GlyphKey::Digit2 => 2,
            GlyphKey::Digit3 => 3,
            GlyphKey::Digit4 => 4,
            GlyphKey::Digit5 => 5,
            GlyphKey::Digit6 => 6,
            GlyphKey::Digit7 => 7,
            GlyphKey::Digit8 => 8,
            GlyphKey::Digit9 => 9,
            GlyphKey::HexA => 10,
            GlyphKey::HexB => 11,
            GlyphKey::HexC => 12,
            GlyphKey::HexD => 13,
            GlyphKey::HexE => 14,
            GlyphKey::HexF => 15,
            GlyphKey::Colon => 16,
        };
        &self.glyphs[idx]
    }
}

/// Rebuilds an `OutputDrawPlan` from scratch using only the current
/// `TrustedState` snapshot, proving history independence.
fn fresh_plan_from_state(
    state: &TrustedState,
    output: IndicatorOutputKey,
    reserved: ReservedRect,
) -> OutputDrawPlan {
    let mut fresh = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
    let _ = fresh.step(IndicatorInput::OutputReservedConfigured {
        output,
        rect: reserved,
    });
    match &state.policy {
        PolicyState::Unknown => {}
        PolicyState::Normal => {
            let _ = fresh.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
        }
        PolicyState::Restricted {
            short_code,
            elapsed_s,
        } => {
            let _ = fresh.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Restricted {
                short_code: short_code.as_bytes().to_vec(),
                elapsed_s: *elapsed_s,
            }));
        }
    }
    let _ = fresh.step(IndicatorInput::CaptureActiveChanged(state.capture_active));
    let _ = fresh.step(IndicatorInput::ForegroundAppChanged(state.foreground_app));
    let _ = fresh.step(IndicatorInput::ShellHealthChanged(state.shell_health));
    let _ = fresh.step(IndicatorInput::CheckKeyChanged(state.check_key_held));
    fresh
        .draw_plan()
        .for_output(output)
        .expect("fresh indicator output plan")
        .clone()
}

#[derive(Clone, Copy)]
enum ResolvedSource<'a> {
    Tiled(&'a RefBitmap),
    Direct(&'a RefBitmap),
    HexOwner(u64),
}

#[derive(Clone, Copy)]
struct ResolvedCmd<'a> {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    source: ResolvedSource<'a>,
}

/// Independent per-pixel pull evaluation for a single `(x, y)` coordinate inside
/// `plan.reserved ∩ (out_w, out_h)`. Walks row-active commands in reverse painter
/// order and returns the first command covering `(x, y)` without sharing span-blitting logic.
fn reference_pixel_from_row(
    active_row: &[ResolvedCmd<'_>],
    assets: &RefAssets,
    x: u32,
    y: u32,
) -> [u8; 4] {
    for cmd in active_row {
        if x < cmd.x0 || x >= cmd.x1 {
            continue;
        }
        let dx = x - cmd.x0;
        let dy = y - cmd.y0;
        match cmd.source {
            ResolvedSource::Tiled(bmp) => {
                return bmp.pixel(dx % bmp.width, dy % bmp.height);
            }
            ResolvedSource::Direct(bmp) => {
                if dx < bmp.width && dy < bmp.height {
                    return bmp.pixel(dx, dy);
                }
            }
            ResolvedSource::HexOwner(app_raw) => {
                if dx < FG_OWNER_PREFIX_WIDTH {
                    if dx < assets.fg_owner_prefix.width && dy < assets.fg_owner_prefix.height {
                        return assets.fg_owner_prefix.pixel(dx, dy);
                    }
                } else {
                    let digit_offset = dx - FG_OWNER_PREFIX_WIDTH;
                    let idx = digit_offset / HEX_GLYPH_ADVANCE;
                    let gx = digit_offset % HEX_GLYPH_ADVANCE;
                    if idx < HEX_DIGIT_COUNT {
                        let shift = (HEX_DIGIT_COUNT - 1 - idx) * 4;
                        let nibble = ((app_raw >> shift) & 0x0F) as usize;
                        let glyph = &assets.glyphs[nibble];
                        if gx < glyph.width && dy < glyph.height {
                            return glyph.pixel(gx, dy);
                        }
                    }
                }
            }
        }
    }
    [0, 0, 0, 255]
}

/// Independent per-pixel pull reference blitter producing the exact expected
/// pixels inside `plan.reserved` clipped to `(out_w, out_h)`.
fn reference_render_reserved(
    plan: &OutputDrawPlan,
    assets: &RefAssets,
    app_bitmaps: &BTreeMap<AppId, RefBitmap>,
    out_w: u32,
    out_h: u32,
) -> Vec<u8> {
    let rx0 = plan.reserved.x.min(out_w);
    let ry0 = plan.reserved.y.min(out_h);
    let rx1 = u32::try_from(plan.reserved.right().min(u64::from(out_w))).unwrap_or(out_w);
    let ry1 = u32::try_from(plan.reserved.bottom().min(u64::from(out_h))).unwrap_or(out_h);
    let rw = rx1.saturating_sub(rx0);
    let rh = ry1.saturating_sub(ry0);
    let mut out = vec![0_u8; (rw as usize) * (rh as usize) * 4];
    if rw == 0 || rh == 0 {
        return out;
    }

    let mut resolved = Vec::with_capacity(plan.commands.len());
    for cmd in plan.commands.iter().rev() {
        let x0 = cmd.rect.x;
        let y0 = cmd.rect.y;
        let x1 = u32::try_from(cmd.rect.right().min(u64::from(rx1))).unwrap_or(rx1);
        let y1 = u32::try_from(cmd.rect.bottom().min(u64::from(ry1))).unwrap_or(ry1);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let source = match cmd.asset {
            AssetKey::BackgroundStrip => ResolvedSource::Tiled(&assets.bg_strip),
            AssetKey::StatusUnknown => ResolvedSource::Direct(&assets.status_unknown),
            AssetKey::StatusNormal => ResolvedSource::Direct(&assets.status_normal),
            AssetKey::StatusRestricted => ResolvedSource::Direct(&assets.status_restricted),
            AssetKey::CaptureActive => ResolvedSource::Direct(&assets.capture_active),
            AssetKey::CaptureInactive => ResolvedSource::Direct(&assets.capture_inactive),
            AssetKey::DegradedStop => ResolvedSource::Direct(&assets.degraded_stop),
            AssetKey::DegradedSwitch => ResolvedSource::Direct(&assets.degraded_switch),
            AssetKey::ForegroundNone => ResolvedSource::Direct(&assets.fg_none),
            AssetKey::ShortCodeGlyph(glyph) | AssetKey::TimerGlyph(glyph) => {
                ResolvedSource::Direct(assets.glyph(glyph))
            }
            AssetKey::ForegroundOwner(app_id) => {
                let custom = if (app_id.get() & REF_FALLBACK_TAG) == 0 {
                    app_bitmaps.get(&app_id)
                } else {
                    None
                };
                if let Some(bmp) = custom {
                    ResolvedSource::Direct(bmp)
                } else {
                    ResolvedSource::HexOwner(app_id.get())
                }
            }
        };
        resolved.push(ResolvedCmd {
            x0,
            y0,
            x1,
            y1,
            source,
        });
    }

    let mut active_row = Vec::with_capacity(resolved.len());
    let row_bytes = (rw as usize) * 4;
    for y in ry0..ry1 {
        active_row.clear();
        for &cmd in &resolved {
            if y >= cmd.y0 && y < cmd.y1 {
                active_row.push(cmd);
            }
        }
        let row_start = ((y - ry0) as usize) * row_bytes;
        let row_slice = &mut out[row_start..row_start + row_bytes];
        for (ix, px_slot) in row_slice.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px_slot = reference_pixel_from_row(&active_row, assets, rx0 + (ix as u32), y);
        }
    }
    out
}

fn make_app_badge(seed: u64, width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width as usize) * (height as usize) * 4);
    let r = 40_u8.wrapping_add((seed as u8) & 0x7F);
    let g = 50_u8.wrapping_add(((seed >> 8) as u8) & 0x7F);
    let b = 60_u8.wrapping_add(((seed >> 16) as u8) & 0x7F);
    for y in 0..height {
        for x in 0..width {
            let stripe = ((x ^ y) & 3) == 0;
            if stripe {
                pixels.extend_from_slice(&[r ^ 0x3F, g ^ 0x1F, b ^ 0x5F, 255]);
            } else {
                pixels.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }
    pixels
}

fn random_short_code(rng: &mut SplitMix64) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let len = 1 + rng.next_usize(8);
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        out.push(HEX[rng.next_usize(16)]);
    }
    out
}

fn fill_solid_pattern(buf: &mut [u8], base: [u8; 4], step: usize) {
    let accent = [
        base[0].wrapping_add(step as u8),
        base[1].wrapping_sub((step as u8).wrapping_mul(3)),
        base[2] ^ 0x55,
        255,
    ];
    for (idx, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *px = if (idx & 7) == 0 { accent } else { base };
    }
}

fn assert_outside_reserved_unchanged(
    before: &[u8],
    after: &[u8],
    desc: BufferDesc,
    reserved: ReservedRect,
    seed: u64,
    step: usize,
) {
    let width = desc.width();
    let height = desc.height();
    let stride = desc.stride();
    let rx0 = reserved.x.min(width) as usize;
    let ry0 = reserved.y.min(height) as usize;
    let rx1 = u32::try_from(reserved.right().min(u64::from(width))).unwrap_or(width) as usize;
    let ry1 = u32::try_from(reserved.bottom().min(u64::from(height))).unwrap_or(height) as usize;
    let stride = stride as usize;
    let width = width as usize;

    for y in 0..(height as usize) {
        let row_start = y * stride;
        let row_end = row_start + width * 4;
        if y < ry0 || y >= ry1 {
            assert_eq!(
                &before[row_start..row_end],
                &after[row_start..row_end],
                "seed={seed} step={step}: trusted presentation modified row {y} outside reserved rect"
            );
        } else {
            let left_end = row_start + rx0 * 4;
            let right_start = row_start + rx1 * 4;
            assert_eq!(
                &before[row_start..left_end],
                &after[row_start..left_end],
                "seed={seed} step={step}: trusted presentation modified left margin of row {y}"
            );
            assert_eq!(
                &before[right_start..row_end],
                &after[right_start..row_end],
                "seed={seed} step={step}: trusted presentation modified right margin of row {y}"
            );
        }
    }
}

fn assert_reserved_matches_reference(
    actual: &[u8],
    desc: BufferDesc,
    reserved: ReservedRect,
    expected: &[u8],
    seed: u64,
    step: usize,
) {
    let width = desc.width();
    let height = desc.height();
    let stride = desc.stride();
    let rx0 = reserved.x.min(width) as usize;
    let ry0 = reserved.y.min(height) as usize;
    let rx1 = u32::try_from(reserved.right().min(u64::from(width))).unwrap_or(width) as usize;
    let ry1 = u32::try_from(reserved.bottom().min(u64::from(height))).unwrap_or(height) as usize;
    let rw = rx1.saturating_sub(rx0);
    let stride = stride as usize;
    for ry in 0..ry1.saturating_sub(ry0) {
        let fb_start = (ry0 + ry) * stride + rx0 * 4;
        let fb_end = fb_start + rw * 4;
        let ref_start = ry * rw * 4;
        let ref_end = ref_start + rw * 4;
        assert_eq!(
            &actual[fb_start..fb_end],
            &expected[ref_start..ref_end],
            "seed={seed} step={step}: reserved row {ry} diverged from reference blitter"
        );
    }
}

fn run_geometry_seeds(geom_idx: usize) {
    let ref_assets = RefAssets::load_from_disk();
    let geom = GEOMETRIES[geom_idx];
    let seeds_per_geom = SEEDS / (GEOMETRIES.len() as u64);
    let seed_start = (geom_idx as u64) * seeds_per_geom + 1;
    let seed_end = seed_start + seeds_per_geom - 1;
    let mut total_steps = 0_usize;

    for seed in seed_start..=seed_end {
        let mut rng = SplitMix64::new(seed);

        let scene_output = SceneOutputKey::new(0);
        let ind_output = IndicatorOutputKey::new(0);

        let mut tree = ViewTree::new(
            &[Size::new(geom.width, geom.height)],
            SceneLimits {
                views: 8,
                views_per_session: 4,
            },
        )
        .unwrap();
        let reserved_scene_rect = SceneRect::new(
            geom.reserved.x,
            geom.reserved.y,
            geom.reserved.width,
            geom.reserved.height,
        );
        assert_eq!(
            tree.step(SceneInput::SetReservedArea {
                output: scene_output,
                rect: Some(reserved_scene_rect),
            }),
            SceneOutcome::Accepted
        );

        let app_view = ViewKey::new(1);
        let shell_view = ViewKey::new(2);
        let app_session = SessionKey::new(1);
        let shell_session = SessionKey::new(2);
        assert_eq!(
            tree.step(SceneInput::Register {
                view: app_view,
                session: app_session,
                kind: ViewKind::Application,
            }),
            SceneOutcome::Accepted
        );
        assert_eq!(
            tree.step(SceneInput::Register {
                view: shell_view,
                session: shell_session,
                kind: ViewKind::Shell,
            }),
            SceneOutcome::Accepted
        );

        let below_y = u32::try_from(geom.reserved.bottom()).unwrap();
        let app_rect = SceneRect::new(0, below_y, geom.width, geom.height - below_y);
        assert_eq!(
            tree.step(SceneInput::Place {
                view: app_view,
                output: scene_output,
                layer: Layer::Application,
                rect: app_rect,
            }),
            SceneOutcome::Accepted
        );

        // Place a shell bar adjacent to the reserved strip without overlapping
        // it: above for non-zero origin, or on the bottom strip otherwise.
        let shell_rect = if geom.reserved.y > 0 {
            SceneRect::new(0, 0, geom.width, geom.reserved.y)
        } else {
            let sh_h = (geom.height - below_y).min(8);
            SceneRect::new(0, geom.height - sh_h, geom.width, sh_h)
        };
        assert_eq!(
            tree.step(SceneInput::Place {
                view: shell_view,
                output: scene_output,
                layer: Layer::Shell,
                rect: shell_rect,
            }),
            SceneOutcome::Accepted
        );

        // Allocate private copies with oversized backing for the app view to
        // ensure adversarial over-sized buffers clip strictly to app_rect.
        let mut copies = PrivateCopies::new();
        let app_buf_w = geom.width;
        let app_buf_h = geom.height;
        copies.allocate(app_view, app_buf_w, app_buf_h).unwrap();
        copies
            .allocate(shell_view, shell_rect.width, shell_rect.height)
            .unwrap();
        let app_desc = BufferDesc::new(
            app_buf_w,
            app_buf_h,
            app_buf_w * 4,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
        let shell_desc = BufferDesc::new(
            shell_rect.width,
            shell_rect.height,
            shell_rect.width * 4,
            PixelFormat::Rgba8Premul,
        )
        .unwrap();
        let mut app_src = vec![0xFF_u8; (app_buf_w as usize) * (app_buf_h as usize) * 4];
        let mut shell_src =
            vec![0xFF_u8; (shell_rect.width as usize) * (shell_rect.height as usize) * 4];

        let mut full_app_dmg = Damage::new(app_desc);
        full_app_dmg.add(0, 0, app_buf_w, app_buf_h);
        copies
            .seal_commit(app_view, app_desc, &app_src, &full_app_dmg)
            .unwrap();
        let mut full_shell_dmg = Damage::new(shell_desc);
        full_shell_dmg.add(0, 0, shell_rect.width, shell_rect.height);
        copies
            .seal_commit(shell_view, shell_desc, &shell_src, &full_shell_dmg)
            .unwrap();

        let mut indicator = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
        assert!(matches!(
            indicator.step(IndicatorInput::OutputReservedConfigured {
                output: ind_output,
                rect: geom.reserved,
            }),
            IndicatorOutcome::Accepted(_)
        ));
        let mut presentation = TrustedPresentation::new().unwrap();
        let mut ref_app_bitmaps: BTreeMap<AppId, RefBitmap> = BTreeMap::new();
        let mut fb = FrameBuffer::new_opaque_black(geom.width, geom.height).unwrap();

        let mut full_out_damage = Damage::new(fb.desc());
        full_out_damage.add(0, 0, geom.width, geom.height);
        compose_tree_scene_with_options(
            &tree,
            scene_output,
            &copies,
            [0x12, 0x16, 0x1E, 0xFF],
            &full_out_damage,
            ComposeOptions::default(),
            &mut fb,
        )
        .unwrap();

        let mut pre_blit = vec![0_u8; fb.bytes().len()];

        for step in 0..STEPS_PER_SEED {
            total_steps += 1;
            let compose_full = step == 0 || step + 1 == STEPS_PER_SEED;
            let mut compose_shell = false;

            match rng.next_usize(10) {
                0 => {
                    let _ = indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
                }
                1 => {
                    let short_code = random_short_code(&mut rng);
                    let elapsed_s = (rng.next_u64() % 360_000) as u32;
                    let _ =
                        indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Restricted {
                            short_code,
                            elapsed_s,
                        }));
                }
                2 => {
                    let _ = indicator.step(IndicatorInput::PolicyDisconnected);
                    assert_eq!(indicator.trusted_state().policy, PolicyState::Unknown);
                }
                3 => {
                    let held = rng.next_bool();
                    let _ = indicator.step(IndicatorInput::CheckKeyChanged(held));
                }
                4 => {
                    let fg = match rng.next_usize(4) {
                        0 => None,
                        1 => Some(AppId::new(1 + (rng.next_u64() % 4))),
                        2 => Some(AppId::new(0x00AB_0000 | (rng.next_u64() & 0xFFFF))),
                        _ => Some(ref_fallback_app_id(PeerId(1 + (rng.next_u64() & 0xFF)))),
                    };
                    let _ = indicator.step(IndicatorInput::ForegroundAppChanged(fg));
                }
                5 => {
                    let active = rng.next_bool();
                    let _ = indicator.step(IndicatorInput::CaptureActiveChanged(active));
                }
                6 => {
                    let health = if rng.next_bool() {
                        ShellHealth::Unresponsive
                    } else {
                        ShellHealth::Healthy
                    };
                    let _ = indicator.step(IndicatorInput::ShellHealthChanged(health));
                    compose_shell = true;
                }
                7 => {
                    let app_id = AppId::new(1 + (rng.next_u64() % 4));
                    if rng.next_bool() {
                        let bw = 24 + ((rng.next_u64() % 64) as u32);
                        let bh = 8 + ((rng.next_u64() % 20) as u32);
                        let px = make_app_badge(rng.next_u64(), bw, bh);
                        presentation
                            .app_bitmaps_mut()
                            .register(app_id, OwnedBitmap::from_rgba(bw, bh, px.clone()).unwrap())
                            .unwrap();
                        ref_app_bitmaps.insert(app_id, RefBitmap::from_rgba(bw, bh, px));
                    } else {
                        let _ = presentation.app_bitmaps_mut().remove(app_id);
                        let _ = ref_app_bitmaps.remove(&app_id);
                    }
                    // Fallback-tagged IDs must always be rejected on registration.
                    let fb_id = ref_fallback_app_id(PeerId(app_id.get()));
                    assert_eq!(
                        presentation.app_bitmaps_mut().register(
                            fb_id,
                            OwnedBitmap::from_rgba(4, 4, vec![0xAA; 64]).unwrap(),
                        ),
                        Err(FallbackAppIdRejected(fb_id))
                    );
                }
                8 => {
                    // Adversarial placement attempts: Layer::Trusted and overlapping reserved rect.
                    assert_eq!(
                        tree.step(SceneInput::Place {
                            view: app_view,
                            output: scene_output,
                            layer: Layer::Trusted,
                            rect: app_rect,
                        }),
                        SceneOutcome::Rejected(SceneRejection::LayerNotAllowed)
                    );
                    assert_eq!(
                        tree.step(SceneInput::Place {
                            view: app_view,
                            output: scene_output,
                            layer: Layer::Application,
                            rect: reserved_scene_rect,
                        }),
                        SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
                    );
                    assert_eq!(
                        tree.step(SceneInput::Place {
                            view: shell_view,
                            output: scene_output,
                            layer: Layer::Shell,
                            rect: SceneRect::new(0, 0, geom.width, geom.height),
                        }),
                        SceneOutcome::Rejected(SceneRejection::IntersectsReservedArea)
                    );
                }
                _ => {
                    // Adversarial buffer commit trying to paint bright sentinel
                    // colors across the full surface (including rows overlapping
                    // the reserved area's y-range).
                    let r = (rng.next_u64() & 0xFF) as u8;
                    let g = (rng.next_u64() & 0xFF) as u8;
                    let b = (rng.next_u64() & 0xFF) as u8;
                    let patch_h = (app_buf_h).min(32);
                    let row_bytes = (app_buf_w as usize) * 4;
                    fill_solid_pattern(
                        &mut app_src[..(patch_h as usize) * row_bytes],
                        [r, g, b, 255],
                        step,
                    );
                    let mut app_dmg = Damage::new(app_desc);
                    app_dmg.add(0, 0, app_buf_w, patch_h);
                    copies
                        .seal_commit(app_view, app_desc, &app_src, &app_dmg)
                        .unwrap();

                    fill_solid_pattern(&mut shell_src, [b, r, g, 255], step);
                    copies
                        .seal_commit(shell_view, shell_desc, &shell_src, &full_shell_dmg)
                        .unwrap();
                }
            }

            let options = ComposeOptions {
                shell_degraded: matches!(
                    indicator.trusted_state().shell_health,
                    ShellHealth::Unresponsive
                ),
            };
            let bg = [0x10_u8.wrapping_add((step as u8) & 0x1F), 0x18, 0x24, 0xFF];

            if compose_full || geom.width * geom.height <= 4_096 {
                compose_tree_scene_with_options(
                    &tree,
                    scene_output,
                    &copies,
                    bg,
                    &full_out_damage,
                    options,
                    &mut fb,
                )
                .unwrap();
            } else {
                // Compose the reserved band plus a 4 px outer margin and a
                // moving adversarial viewport patch.
                let mut dmg = Damage::new(fb.desc());
                let mx0 = geom.reserved.x.saturating_sub(4);
                let my0 = geom.reserved.y.saturating_sub(4);
                let mx1 = u32::try_from(geom.reserved.right().saturating_add(4))
                    .unwrap_or(geom.width)
                    .min(geom.width);
                let my1 = u32::try_from(geom.reserved.bottom().saturating_add(4))
                    .unwrap_or(geom.height)
                    .min(geom.height);
                dmg.add(mx0, my0, mx1 - mx0, my1 - my0);
                if compose_shell {
                    dmg.add(
                        shell_rect.x,
                        shell_rect.y,
                        shell_rect.width,
                        shell_rect.height,
                    );
                }
                let py = below_y + ((rng.next_u64() as u32) % (geom.height - below_y).max(1));
                let ph = (geom.height - py).min(16);
                if ph > 0 {
                    dmg.add(0, py, geom.width.min(64), ph);
                }
                compose_tree_scene_with_options(
                    &tree,
                    scene_output,
                    &copies,
                    bg,
                    &dmg,
                    options,
                    &mut fb,
                )
                .unwrap();
            }

            // Snapshot framebuffer after untrusted composition and right before
            // trusted presentation blits into the reserved area.
            pre_blit.copy_from_slice(fb.bytes());

            let live_plan = indicator
                .draw_plan()
                .for_output(ind_output)
                .expect("live indicator output plan")
                .clone();
            let fresh_plan =
                fresh_plan_from_state(&indicator.trusted_state(), ind_output, geom.reserved);
            assert_eq!(
                live_plan, fresh_plan,
                "seed={seed} step={step}: draw plan depended on history rather than current TrustedState"
            );

            let report = presentation.render_output(&live_plan, &mut fb);
            assert_eq!(report.reserved, geom.reserved);

            let expected_reserved = reference_render_reserved(
                &fresh_plan,
                &ref_assets,
                &ref_app_bitmaps,
                geom.width,
                geom.height,
            );

            let desc = fb.desc();
            assert_reserved_matches_reference(
                fb.bytes(),
                desc,
                geom.reserved,
                &expected_reserved,
                seed,
                step,
            );
            assert_outside_reserved_unchanged(
                &pre_blit,
                fb.bytes(),
                desc,
                geom.reserved,
                seed,
                step,
            );
        }
    }

    assert_eq!(total_steps, (seeds_per_geom as usize) * STEPS_PER_SEED);
}

#[test]
fn random_sequence_standard_output_reserved_strip() {
    run_geometry_seeds(0);
}

#[test]
fn random_sequence_narrow_clipped_reserved_strip() {
    run_geometry_seeds(1);
}

#[test]
fn random_sequence_nonzero_origin_reserved_rect() {
    run_geometry_seeds(2);
}

#[test]
fn random_sequence_minimum_reserved_rect() {
    run_geometry_seeds(3);
}

#[test]
fn random_sequence_reserved_exceeds_output_bounds() {
    let ref_assets = RefAssets::load_from_disk();
    let out_w = 48_u32;
    let out_h = 20_u32;
    // Reserved rectangle deliberately extends beyond BOTH output width (48) and height (20)
    // and starts at a non-zero offset (4, 4) so top/left margins stay untouched while
    // right/bottom edges clip hard to the framebuffer bounds.
    let reserved = ReservedRect::new(4, 4, 64, 24);
    let ind_output = IndicatorOutputKey::new(0);

    for seed in 101..=116_u64 {
        let mut rng = SplitMix64::new(seed);
        let mut indicator = Indicator::new(IndicatorLimits::DEFAULT).unwrap();
        assert!(matches!(
            indicator.step(IndicatorInput::OutputReservedConfigured {
                output: ind_output,
                rect: reserved,
            }),
            IndicatorOutcome::Accepted(_)
        ));
        let mut presentation = TrustedPresentation::new().unwrap();
        let mut ref_app_bitmaps: BTreeMap<AppId, RefBitmap> = BTreeMap::new();
        let mut fb = FrameBuffer::new_opaque_black(out_w, out_h).unwrap();
        let sentinel = [0x99_u8, 0x33, 0x66, 0xFF];
        for px in fb.bytes_mut().as_chunks_mut::<4>().0 {
            *px = sentinel;
        }
        let pre_blit = fb.bytes().to_vec();

        for step in 0..STEPS_PER_SEED {
            match rng.next_usize(7) {
                0 => {
                    let _ = indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Normal));
                }
                1 => {
                    let short_code = random_short_code(&mut rng);
                    let elapsed_s = (rng.next_u64() % 360_000) as u32;
                    let _ =
                        indicator.step(IndicatorInput::PolicyUpdated(PolicyUpdate::Restricted {
                            short_code,
                            elapsed_s,
                        }));
                }
                2 => {
                    let _ = indicator.step(IndicatorInput::PolicyDisconnected);
                }
                3 => {
                    let _ = indicator.step(IndicatorInput::CheckKeyChanged(rng.next_bool()));
                }
                4 => {
                    let fg = if rng.next_bool() {
                        Some(AppId::new(1 + (rng.next_u64() % 3)))
                    } else {
                        Some(ref_fallback_app_id(PeerId(1 + (rng.next_u64() & 0xFF))))
                    };
                    let _ = indicator.step(IndicatorInput::ForegroundAppChanged(fg));
                }
                5 => {
                    let _ = indicator.step(IndicatorInput::CaptureActiveChanged(rng.next_bool()));
                }
                _ => {
                    let health = if rng.next_bool() {
                        ShellHealth::Unresponsive
                    } else {
                        ShellHealth::Healthy
                    };
                    let _ = indicator.step(IndicatorInput::ShellHealthChanged(health));
                    let app_id = AppId::new(1 + (rng.next_u64() % 3));
                    let px = make_app_badge(rng.next_u64(), 32, 16);
                    presentation
                        .app_bitmaps_mut()
                        .register(app_id, OwnedBitmap::from_rgba(32, 16, px.clone()).unwrap())
                        .unwrap();
                    ref_app_bitmaps.insert(app_id, RefBitmap::from_rgba(32, 16, px));
                }
            }

            let live_plan = indicator
                .draw_plan()
                .for_output(ind_output)
                .expect("live output plan")
                .clone();
            let _ = presentation.render_output(&live_plan, &mut fb);
            let expected =
                reference_render_reserved(&live_plan, &ref_assets, &ref_app_bitmaps, out_w, out_h);
            let desc = fb.desc();
            assert_reserved_matches_reference(fb.bytes(), desc, reserved, &expected, seed, step);
            assert_outside_reserved_unchanged(&pre_blit, fb.bytes(), desc, reserved, seed, step);
        }
    }
}
