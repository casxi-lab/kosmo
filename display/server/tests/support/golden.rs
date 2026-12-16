//! Pixel golden encoding, comparison, and file writers for `kosmo-server`.

use std::fs;

use kosmo_types::{BufferDesc, PixelFormat};

use super::{Checked, failed, scenes};

/// Committed golden directory for `kosmo-server`.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// Redrawn golden output directory used by `cargo xtask golden --verify`.
pub const REDRAWN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/golden/kosmo-server");

const HEADER: usize = 16;
const FORMAT_RGBA8_PREMUL: u32 = 1;

/// Encodes `desc` and `pixels` in the canonical `.px` format.
pub fn encode(desc: BufferDesc, pixels: &[u8]) -> Checked<Vec<u8>> {
    if desc.format() != PixelFormat::Rgba8Premul {
        return Err(format!("unsupported golden format {:?}", desc.format()));
    }
    let mut bytes = Vec::with_capacity(HEADER + pixels.len());
    for field in [
        desc.width(),
        desc.height(),
        desc.stride(),
        FORMAT_RGBA8_PREMUL,
    ] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(pixels);
    Ok(bytes)
}

fn description(bytes: &[u8]) -> Option<[u32; 4]> {
    let (words, _) = bytes.get(..HEADER)?.as_chunks::<4>();
    let field = |at: usize| words.get(at).map(|word| u32::from_le_bytes(*word));
    Some([field(0)?, field(1)?, field(2)?, field(3)?])
}

/// Compares `drawn` against `golden` byte-for-byte with zero tolerance.
pub fn compare(name: &str, golden: &[u8], drawn: &[u8]) -> Checked {
    if golden == drawn {
        return Ok(());
    }
    let (shown_d, shown_g) = (description(drawn), description(golden));
    let Some([width, _, stride, _]) = shown_d.filter(|_| shown_d == shown_g) else {
        return Err(format!(
            "{name}: drawn header {shown_d:?} differs from golden header {shown_g:?}"
        ));
    };
    let (g_px, d_px) = (&golden[HEADER..], &drawn[HEADER..]);
    let Some(at) = g_px.iter().zip(d_px).position(|(a, b)| a != b) else {
        return Err(format!(
            "{name}: {} bytes drawn, golden has {}",
            drawn.len(),
            golden.len()
        ));
    };
    let stride = (stride as usize).max(1);
    let (y, col) = (at / stride, at % stride);
    let x = (col / 4).min(width as usize);
    let start = y * stride + x * 4;
    let new = d_px.get(start..start + 4);
    let old = g_px.get(start..start + 4);
    Err(format!(
        "{name}: pixel ({x}, {y}) is {new:02x?} drawn and {old:02x?} in the golden"
    ))
}

/// Renders all `kosmo-server` golden scenes.
pub fn drawings() -> Checked<Vec<(&'static str, Vec<u8>)>> {
    let mut out = Vec::new();
    for scene in scenes::all() {
        let (desc, bytes) = scene.render()?;
        out.push((scene.name, encode(desc, &bytes)?));
    }
    Ok(out)
}

/// Compares rendered scene `name` against `tests/golden/<name>.px`.
pub fn matches_golden(name: &str) -> Checked {
    matches_file_in(GOLDENS, name)
}

/// Compares rendered scene `name` against `<dir>/<name>.px`.
pub fn matches_file_in(dir: &str, name: &str) -> Checked {
    let scene = scenes::all()
        .into_iter()
        .find(|scene| scene.name == name)
        .ok_or_else(|| format!("no scene is named {name}"))?;
    let (desc, bytes) = scene.render()?;
    let drawn = encode(desc, &bytes)?;
    let path = format!("{dir}/{name}.px");
    let golden = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, &golden, &drawn)
}

/// Writes every golden `.px` file into `dir`.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for (name, bytes) in drawings()? {
        fs::write(format!("{dir}/{name}.px"), bytes).map_err(failed)?;
    }
    Ok(())
}
