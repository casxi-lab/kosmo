//! Deterministic renderer for the pre-generated static UI label bitmaps used
//! by the display server's trusted presentation strip.
//!
//! `cargo xtask trusted-assets` runs the ignored writer test
//! [`write_trusted_label_assets`] to emit the nine static label `.px` files
//! into `framework/target/trusted-assets`, using the unmodified bundled fonts
//! through `kosmo-text` and `kosmo-render`.

pub mod support;

use std::collections::BTreeSet;
use std::fs;

use kosmo_render::{
    Color, Command, FontId, ImageStore, ListBuilder, Rasterizer, RenderTarget, VelloRasterizer,
};
use kosmo_text::{FontSet, MONO, SANS};
use kosmo_types::{BufferDesc, Fx, PixelFormat, Point, Rect, Size};

use support::golden::encode;
use support::{Checked, failed, font_set, lay_out, px};

/// Output directory in `framework/target/` where the ignored generator writes
/// the rendered static UI label bitmaps for `cargo xtask trusted-assets`.
const OUTPUT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/trusted-assets");

/// Specification for one pre-generated static UI label bitmap.
struct LabelSpec {
    file: &'static str,
    width: u32,
    height: u32,
    text: &'static str,
    font: FontId,
    size_px: i32,
    bg: Color,
    border: Option<Color>,
    fg: Color,
    /// When `true`, center vertically inside the upper half (`height / 2`) so
    /// the text remains intact even when clipped to the restricted top band.
    upper_half: bool,
}

const LABELS: [LabelSpec; 9] = [
    LabelSpec {
        file: "status-unknown.px",
        width: 80,
        height: 24,
        text: "UNKNOWN",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(158, 42, 43),
        border: Some(Color::opaque(235, 160, 160)),
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "status-normal.px",
        width: 80,
        height: 24,
        text: "NORMAL",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(27, 107, 69),
        border: Some(Color::opaque(120, 210, 160)),
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "status-restricted.px",
        width: 80,
        height: 12,
        text: "RESTRICTED",
        font: SANS,
        size_px: 9,
        bg: Color::opaque(184, 98, 10),
        border: None,
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "capture-active.px",
        width: 80,
        height: 24,
        text: "CAP ON",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(185, 28, 28),
        border: Some(Color::opaque(250, 180, 180)),
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "capture-inactive.px",
        width: 80,
        height: 24,
        text: "CAP OFF",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(34, 42, 53),
        border: Some(Color::opaque(72, 86, 104)),
        fg: Color::opaque(184, 196, 212),
        upper_half: false,
    },
    LabelSpec {
        file: "degraded-stop.px",
        width: 40,
        height: 24,
        text: "STOP",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(198, 40, 40),
        border: Some(Color::opaque(255, 200, 200)),
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "degraded-switch.px",
        width: 40,
        height: 24,
        text: "NEXT",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(29, 91, 155),
        border: Some(Color::opaque(160, 210, 255)),
        fg: Color::opaque(255, 255, 255),
        upper_half: false,
    },
    LabelSpec {
        file: "fg-none.px",
        width: 80,
        height: 24,
        text: "NO APP",
        font: SANS,
        size_px: 11,
        bg: Color::opaque(45, 53, 69),
        border: Some(Color::opaque(96, 112, 136)),
        fg: Color::opaque(220, 228, 240),
        upper_half: false,
    },
    LabelSpec {
        file: "fg-owner-prefix.px",
        width: 32,
        height: 24,
        text: "ID:",
        font: MONO,
        size_px: 10,
        bg: Color::opaque(32, 74, 114),
        border: Some(Color::opaque(120, 180, 232)),
        fg: Color::opaque(255, 255, 255),
        upper_half: true,
    },
];

fn fill_rect(x: i32, y: i32, w: i32, h: i32, color: Color) -> Checked<Command> {
    let rect = Rect::new(
        Point::new(px(x)?, px(y)?),
        Size::new(px(w)?, px(h)?).ok_or("invalid rect size")?,
    );
    Ok(Command::FillRect { rect, color })
}

fn render_label(
    set: &mut FontSet,
    rasterizer: &mut dyn Rasterizer,
    spec: &LabelSpec,
) -> Checked<Vec<u8>> {
    let w_i32 = i32::try_from(spec.width).map_err(failed)?;
    let h_i32 = i32::try_from(spec.height).map_err(failed)?;
    let paragraph = lay_out(set, spec.text, spec.font, spec.size_px, None)?;

    let mut builder = ListBuilder::new();
    builder
        .push(fill_rect(0, 0, w_i32, h_i32, spec.bg)?)
        .map_err(failed)?;

    if let Some(border) = spec.border {
        builder
            .push(fill_rect(0, 0, w_i32, 1, border)?)
            .map_err(failed)?;
        builder
            .push(fill_rect(0, h_i32 - 1, w_i32, 1, border)?)
            .map_err(failed)?;
        builder
            .push(fill_rect(0, 0, 1, h_i32, border)?)
            .map_err(failed)?;
        builder
            .push(fill_rect(w_i32 - 1, 0, 1, h_i32, border)?)
            .map_err(failed)?;
    }

    let box_w_units = w_i32 * 64;
    let target_h_units = if spec.upper_half {
        (h_i32 / 2) * 64
    } else {
        h_i32 * 64
    };
    let text_w = paragraph.width().units();
    let text_h = paragraph.height().units();
    let origin_x = ((box_w_units - text_w) / 2).max(64);
    let origin_y = ((target_h_units - text_h) / 2).max(0);
    let origin = Point::new(Fx::from_units(origin_x), Fx::from_units(origin_y));

    let run = paragraph.run(origin, spec.fg).map_err(failed)?;
    builder.push(run).map_err(failed)?;
    let list = builder.finish().map_err(failed)?;

    set.prepare(&list, rasterizer).map_err(failed)?;
    let desc = BufferDesc::new(
        spec.width,
        spec.height,
        spec.width * 4,
        PixelFormat::Rgba8Premul,
    )
    .map_err(failed)?;
    let mut target = RenderTarget::new(desc).ok_or("cannot allocate label target")?;
    let whole = target.whole();
    rasterizer
        .render(&list, &whole, set.glyphs(), &ImageStore::EMPTY, &mut target)
        .map_err(failed)?;

    Ok(encode(target.desc(), target.bytes()))
}

fn render_all_labels() -> Checked<Vec<(&'static str, Vec<u8>)>> {
    let mut set = font_set()?;
    let mut rasterizer = VelloRasterizer::new();
    let mut out = Vec::with_capacity(LABELS.len());
    for spec in &LABELS {
        let bytes = render_label(&mut set, &mut rasterizer, spec)?;
        out.push((spec.file, bytes));
    }
    Ok(out)
}

#[test]
#[ignore = "verifies static trusted UI label rendering determinism on demand; keep default framework test step at +0 s"]
fn trusted_label_assets_render_deterministically_with_exact_bounds() -> Checked {
    let first = render_all_labels()?;
    let second = render_all_labels()?;
    assert_eq!(first, second);
    assert_eq!(first.len(), 9);

    let mut unique_payloads = BTreeSet::new();
    for (spec, (file, bytes)) in LABELS.iter().zip(&first) {
        assert_eq!(*file, spec.file);
        let expected_len = 16 + (spec.width as usize) * (spec.height as usize) * 4;
        assert_eq!(bytes.len(), expected_len, "{}", spec.file);
        let pixels = &bytes[16..];
        let (chunks, rem) = pixels.as_chunks::<4>();
        assert!(
            rem.is_empty(),
            "{} pixel buffer not 4-byte aligned",
            spec.file
        );
        assert!(
            chunks.iter().all(|px| px[3] == 255),
            "{} must be fully opaque",
            spec.file
        );
        // Ensure visible glyphs were actually rasterized onto the background.
        let bg = spec.bg.to_bytes();
        let border = spec.border.map(Color::to_bytes);
        assert!(
            chunks.iter().any(|px| *px != bg && border != Some(*px)),
            "{} contains no foreground text pixels",
            spec.file
        );
        assert!(
            unique_payloads.insert(bytes.clone()),
            "{} duplicated another label payload",
            spec.file
        );
    }
    Ok(())
}

#[test]
#[ignore = "writes the pre-generated static trusted UI label .px files into framework/target/trusted-assets; cargo xtask trusted-assets runs it"]
fn write_trusted_label_assets() -> Checked {
    fs::create_dir_all(OUTPUT_DIR).map_err(failed)?;
    for (file, bytes) in render_all_labels()? {
        fs::write(format!("{OUTPUT_DIR}/{file}"), bytes).map_err(failed)?;
    }
    Ok(())
}
