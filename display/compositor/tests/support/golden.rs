//! Pixel goldens for `kosmo-compositor`: `.px` encoding, byte-for-byte
//! comparison and golden file writers.
//!
//! Each golden `<name>` is stored at `tests/golden/<name>.px` with a 16-byte
//! header `[width, height, stride, format_code]` as little-endian `u32`s
//! followed by the raw buffer bytes (`1` = `Rgba8Premul`, `2` = `Xrgb8888`,
//! `3` = `Rgb565`, `4` = `Argb8888Premul`).

use std::fs;

use kosmo_types::{BufferDesc, PixelFormat};

use super::scenes;
use super::{Checked, failed};

/// The directory of the committed goldens.
pub const GOLDENS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");

/// The directory into which `cargo xtask golden --verify` redraws goldens.
pub const REDRAWN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/golden/kosmo-compositor"
);

const HEADER: usize = 16;

const FORMAT_CODES: [(PixelFormat, u32); 4] = [
    (PixelFormat::Rgba8Premul, 1),
    (PixelFormat::Xrgb8888, 2),
    (PixelFormat::Rgb565, 3),
    (PixelFormat::Argb8888Premul, 4),
];

/// Returns the `.px` format code for `format`.
pub fn format_code(format: PixelFormat) -> Checked<u32> {
    FORMAT_CODES
        .iter()
        .find(|&&(known, _)| known == format)
        .map(|&(_, code)| code)
        .ok_or_else(|| format!("{format:?} has no format code"))
}

fn format_of(code: u32) -> Checked<PixelFormat> {
    FORMAT_CODES
        .iter()
        .find(|&&(_, known)| known == code)
        .map(|&(format, _)| format)
        .ok_or_else(|| format!("format code {code} is unknown"))
}

/// Encodes `desc` and `pixels` in the `.px` format.
pub fn encode(desc: BufferDesc, pixels: &[u8]) -> Checked<Vec<u8>> {
    let code = format_code(desc.format())?;
    let mut bytes = Vec::with_capacity(HEADER + pixels.len());
    for field in [desc.width(), desc.height(), desc.stride(), code] {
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

fn shown(bytes: &[u8]) -> String {
    match description(bytes) {
        Some([width, height, stride, code]) => {
            format!("{width}x{height}, stride {stride}, format {code}")
        }
        None => format!("{} bytes, shorter than a description", bytes.len()),
    }
}

/// Compares `drawn` with `golden` byte for byte, reporting the first mismatch.
pub fn compare(name: &str, golden: &[u8], drawn: &[u8]) -> Checked {
    if golden == drawn {
        return Ok(());
    }
    let Some([width, _, stride, code]) =
        description(drawn).filter(|_| shown(golden) == shown(drawn))
    else {
        let (drawn, golden) = (shown(drawn), shown(golden));
        return Err(format!("{name}: drawn {drawn}, but the golden is {golden}"));
    };
    let lengths = (drawn.len(), golden.len());
    let (golden, drawn) = (&golden[HEADER..], &drawn[HEADER..]);
    let Some(at) = golden.iter().zip(drawn).position(|(a, b)| a != b) else {
        let (drawn, golden) = lengths;
        return Err(format!(
            "{name}: {drawn} bytes drawn, but the golden has {golden}"
        ));
    };
    let bpp = format_of(code)
        .map_err(|error| format!("{name}: {error}"))?
        .bytes_per_pixel() as usize;
    let stride = (stride as usize).max(1);
    let (y, column) = (at / stride, at % stride);
    if column >= width as usize * bpp {
        let (new, old) = (drawn[at], golden[at]);
        return Err(format!(
            "{name}: byte {column} of row {y}, after its pixels, is {new:#04x} drawn and {old:#04x} in the golden"
        ));
    }
    let x = column / bpp;
    let start = y * stride + x * bpp;
    let pixel = |bytes: &[u8]| match bytes.get(start..start + bpp) {
        Some(pixel) => format!("{pixel:02x?}"),
        None => "cut off".to_string(),
    };
    let (new, old) = (pixel(drawn), pixel(golden));
    Err(format!(
        "{name}: pixel ({x}, {y}) is {new} drawn and {old} in the golden"
    ))
}

/// Returns the encoded `.px` buffers for all 10 compositor goldens.
pub fn drawings() -> Checked<Vec<(&'static str, Vec<u8>)>> {
    let mut drawings = Vec::new();
    for scene in scenes::all()? {
        let (desc, bytes) = scene.render()?;
        drawings.push((scene.name, encode(desc, &bytes)?));
    }
    Ok(drawings)
}

/// Compares the rendered golden `name` against `tests/golden/<name>.px`.
pub fn matches_golden(name: &str) -> Checked {
    matches_file_in(GOLDENS, name)
}

/// Compares the rendered golden `name` against `<dir>/<name>.px`.
pub fn matches_file_in(dir: &str, name: &str) -> Checked {
    let scene = scenes::all()?
        .into_iter()
        .find(|scene| scene.name == name)
        .ok_or_else(|| format!("no scene is named {name}"))?;
    let (desc, bytes) = scene.render()?;
    let drawn = encode(desc, &bytes)?;
    let path = format!("{dir}/{name}.px");
    let golden = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
    compare(name, &golden, &drawn)
}

/// Writes all golden `.px` files into `dir`.
pub fn write(dir: &str) -> Checked {
    fs::create_dir_all(dir).map_err(failed)?;
    for (name, bytes) in drawings()? {
        fs::write(format!("{dir}/{name}.px"), bytes).map_err(failed)?;
    }
    Ok(())
}
