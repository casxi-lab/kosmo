//! Pre-generated pure-MIT trusted-presentation bitmap assets for
//! `kosmo-server`: generation (`cargo xtask trusted-assets`), byte-for-byte
//! verification (`cargo xtask trusted-assets --verify`), and tracked-tree
//! validation during the `goldens` step of `cargo xtask check`.
//!
//! `display/server/assets/trusted/` stores:
//!
//! - `MANIFEST.toml`, listing all 27 `.px` files sorted by `file` together with
//!   their dimensions, pixel format (`Rgba8Premul`), generator tag, MIT
//!   license, byte length, SHA-256 digest, and the digest/size of `LICENSE`;
//! - `LICENSE`, an exact copy of the repository root MIT `LICENSE`;
//! - 18 custom-drawn MIT `.px` bitmaps (`glyph-0.px`..`glyph-9.px`,
//!   `glyph-a.px`..`glyph-f.px`, `glyph-colon.px`, and `bg-strip.px`);
//! - 9 static UI label `.px` bitmaps rendered via `framework/text`'s ignored
//!   generator test `tests/trusted_assets.rs`.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use serde::Deserialize;
use toml::Spanned;

use crate::check::{self, Cmd};
use crate::golden::{self, Problems};
use crate::layout;
use crate::repo::{Entry, Tree};

/// Tracked directory holding the pre-generated trusted-presentation assets.
pub const DIR: &str = "display/server/assets/trusted";

/// Manifest file name inside [`DIR`].
pub const MANIFEST: &str = "MANIFEST.toml";

/// MIT license copy inside [`DIR`] (exact match of the repository root `LICENSE`).
pub const LICENSE_FILE: &str = "LICENSE";

/// License identifier required for every trusted-presentation asset.
pub const LICENSE: &str = "MIT";

/// Pixel format name recorded in [`MANIFEST`].
pub const FORMAT: &str = "Rgba8Premul";

/// Pixel format code for `Rgba8Premul` in the 16-byte `.px` header.
const FORMAT_CODE_RGBA8_PREMUL: u32 = 1;

/// Byte length of the `.px` header (`[width, height, stride, format_code]` LE `u32`s).
const PX_HEADER_BYTES: usize = 16;

/// Staging directory inside `framework/target/` used by
/// `cargo xtask trusted-assets` and `cargo xtask trusted-assets --verify`.
pub const STAGING_DIR: &str = "framework/target/trusted-assets";

/// Generator tag for the 18 custom-drawn pure-MIT bitmaps produced directly by
/// `xtask`.
pub const GENERATOR_CUSTOM: &str = "xtask-custom-mit";

/// Generator tag for the 9 static UI labels rendered by `framework/text`.
pub const GENERATOR_TEXT: &str = "kosmo-text-render-x10";

/// Ignored integration test target in `framework/text`.
const TEXT_TEST_TARGET: &str = "trusted_assets";

/// Exact ignored test function in `framework/text/tests/trusted_assets.rs`.
const TEXT_WRITER_TEST: &str = "write_trusted_label_assets";

/// Specification of one required trusted-presentation `.px` asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetSpec {
    /// File name inside [`DIR`].
    pub file: &'static str,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Generator tag (`GENERATOR_CUSTOM` or `GENERATOR_TEXT`).
    pub generator: &'static str,
}

impl AssetSpec {
    /// Exact encoded `.px` size in bytes (`16 + width * height * 4`).
    pub const fn expected_bytes(self) -> u64 {
        PX_HEADER_BYTES as u64 + (self.width as u64) * (self.height as u64) * 4
    }
}

/// Exact sorted set of all 27 trusted-presentation `.px` assets.
pub const SPECS: [AssetSpec; 27] = [
    AssetSpec {
        file: "bg-strip.px",
        width: 16,
        height: 24,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "capture-active.px",
        width: 80,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "capture-inactive.px",
        width: 80,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "degraded-stop.px",
        width: 40,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "degraded-switch.px",
        width: 40,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "fg-none.px",
        width: 80,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "fg-owner-prefix.px",
        width: 32,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "glyph-0.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-1.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-2.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-3.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-4.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-5.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-6.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-7.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-8.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-9.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-a.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-b.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-c.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-colon.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-d.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-e.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "glyph-f.px",
        width: 8,
        height: 12,
        generator: GENERATOR_CUSTOM,
    },
    AssetSpec {
        file: "status-normal.px",
        width: 80,
        height: 24,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "status-restricted.px",
        width: 80,
        height: 12,
        generator: GENERATOR_TEXT,
    },
    AssetSpec {
        file: "status-unknown.px",
        width: 80,
        height: 24,
        generator: GENERATOR_TEXT,
    },
];

/// Parsed `display/server/assets/trusted/MANIFEST.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Manifest {
    license: String,
    license_file: String,
    license_bytes: u64,
    license_sha256: String,
    #[serde(default)]
    asset: Vec<Spanned<AssetEntry>>,
}

/// One `[[asset]]` table in [`MANIFEST`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct AssetEntry {
    file: String,
    width: u32,
    height: u32,
    format: String,
    generator: String,
    license: String,
    bytes: u64,
    sha256: String,
}

fn spec_for(file: &str) -> Option<AssetSpec> {
    SPECS.iter().copied().find(|spec| spec.file == file)
}

/// Encodes tightly packed `Rgba8Premul` pixels with the 16-byte LE `.px` header.
fn encode_px(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let stride = width * 4;
    let mut out = Vec::with_capacity(PX_HEADER_BYTES + pixels.len());
    for word in [width, height, stride, FORMAT_CODE_RGBA8_PREMUL] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(pixels);
    out
}

/// Decodes the 16-byte LE `.px` header `[width, height, stride, format_code]`.
fn px_header(bytes: &[u8]) -> Option<[u32; 4]> {
    let header = bytes.get(..PX_HEADER_BYTES)?;
    let (chunks, _) = header.as_chunks::<4>();
    Some([
        u32::from_le_bytes(*chunks.first()?),
        u32::from_le_bytes(*chunks.get(1)?),
        u32::from_le_bytes(*chunks.get(2)?),
        u32::from_le_bytes(*chunks.get(3)?),
    ])
}

/// Original MIT 8x12 monochrome bitmap masks (`1` = foreground, `0` = tile background)
/// for hexadecimal digits `0`–`9`, `A`–`F`, and timer separator `:`.
const GLYPH_MASKS: [(&str, [u8; 12]); 17] = [
    (
        "glyph-0.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_1110,
            0b0111_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-1.px",
        [
            0b0000_0000,
            0b0001_1000,
            0b0011_1000,
            0b0111_1000,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0111_1110,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-2.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0000_0110,
            0b0000_1100,
            0b0001_1000,
            0b0011_0000,
            0b0110_0000,
            0b0110_0110,
            0b0111_1110,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-3.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0000_0110,
            0b0001_1100,
            0b0000_0110,
            0b0000_0110,
            0b0000_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-4.px",
        [
            0b0000_0000,
            0b0000_1100,
            0b0001_1100,
            0b0011_1100,
            0b0110_1100,
            0b0110_1100,
            0b0111_1110,
            0b0000_1100,
            0b0000_1100,
            0b0000_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-5.px",
        [
            0b0000_0000,
            0b0111_1110,
            0b0110_0000,
            0b0110_0000,
            0b0111_1100,
            0b0000_0110,
            0b0000_0110,
            0b0000_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-6.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0000,
            0b0111_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-7.px",
        [
            0b0000_0000,
            0b0111_1110,
            0b0110_0110,
            0b0000_0110,
            0b0000_1100,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0001_1000,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-8.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0110,
            0b0011_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-9.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0011_1110,
            0b0000_0110,
            0b0000_0110,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-a.px",
        [
            0b0000_0000,
            0b0001_1000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0110,
            0b0111_1110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-b.px",
        [
            0b0000_0000,
            0b0111_1100,
            0b0110_0110,
            0b0110_0110,
            0b0111_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0111_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-c.px",
        [
            0b0000_0000,
            0b0011_1100,
            0b0110_0110,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0110,
            0b0011_1100,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-d.px",
        [
            0b0000_0000,
            0b0111_1000,
            0b0110_1100,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_0110,
            0b0110_1100,
            0b0111_1000,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-e.px",
        [
            0b0000_0000,
            0b0111_1110,
            0b0110_0000,
            0b0110_0000,
            0b0111_1100,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0111_1110,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-f.px",
        [
            0b0000_0000,
            0b0111_1110,
            0b0110_0000,
            0b0110_0000,
            0b0111_1100,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0110_0000,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
    (
        "glyph-colon.px",
        [
            0b0000_0000,
            0b0000_0000,
            0b0001_1000,
            0b0001_1000,
            0b0000_0000,
            0b0000_0000,
            0b0000_0000,
            0b0001_1000,
            0b0001_1000,
            0b0000_0000,
            0b0000_0000,
            0b0000_0000,
        ],
    ),
];

/// Renders all 18 custom-drawn pure-MIT `.px` files (17 glyphs + `bg-strip.px`).
fn render_custom_assets() -> BTreeMap<&'static str, Vec<u8>> {
    let mut out = BTreeMap::new();

    const GLYPH_BG: [u8; 4] = [0x1C, 0x24, 0x30, 0xFF];
    const GLYPH_FG: [u8; 4] = [0xF4, 0xF6, 0xFA, 0xFF];
    for (file, rows) in GLYPH_MASKS {
        let mut pixels = Vec::with_capacity(8 * 12 * 4);
        for row_bits in rows {
            for x in 0..8_u8 {
                let bit = (row_bits >> (7 - x)) & 1;
                let px = if bit != 0 { GLYPH_FG } else { GLYPH_BG };
                pixels.extend_from_slice(&px);
            }
        }
        out.insert(file, encode_px(8, 12, &pixels));
    }

    const STRIP_TOP: [u8; 4] = [0x24, 0x2C, 0x38, 0xFF];
    const STRIP_MID: [u8; 4] = [0x16, 0x1B, 0x22, 0xFF];
    const STRIP_BOT: [u8; 4] = [0x3B, 0x46, 0x56, 0xFF];
    let mut strip = Vec::with_capacity(16 * 24 * 4);
    for y in 0..24_u32 {
        let color = match y {
            0 => STRIP_TOP,
            23 => STRIP_BOT,
            _ => STRIP_MID,
        };
        for _ in 0..16_u32 {
            strip.extend_from_slice(&color);
        }
    }
    out.insert("bg-strip.px", encode_px(16, 24, &strip));

    out
}

/// Command invoking `framework/text`'s ignored writer for the 9 static UI labels.
pub fn text_writer_cmd() -> Cmd {
    let args = [
        "test",
        "--locked",
        "--manifest-path",
        "framework/Cargo.toml",
        "-p",
        "kosmo-text",
        "--features",
        "trusted-asset-gen",
        "--test",
        TEXT_TEST_TARGET,
        "--",
        "--ignored",
        "--exact",
        TEXT_WRITER_TEST,
    ];
    Cmd {
        program: check::cargo(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env: Vec::new(),
        timing: "kosmo-text_trusted_assets_ms".to_string(),
    }
}

/// Generates all 27 `.px` files and copies `LICENSE` into `root/STAGING_DIR`.
fn generate_into_staging<F>(root: &Path, mut run_writer: F) -> Result<(), String>
where
    F: FnMut(&Path, &Cmd) -> Result<(), String>,
{
    let staging = root.join(STAGING_DIR);
    match fs::remove_dir_all(&staging) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("cannot remove {STAGING_DIR}: {error}"));
        }
        _ => {}
    }
    fs::create_dir_all(&staging)
        .map_err(|error| format!("cannot create {STAGING_DIR}: {error}"))?;

    run_writer(root, &text_writer_cmd())?;

    for (file, bytes) in render_custom_assets() {
        fs::write(staging.join(file), bytes)
            .map_err(|error| format!("cannot write {STAGING_DIR}/{file}: {error}"))?;
    }

    let root_license = fs::read(root.join(LICENSE_FILE))
        .map_err(|error| format!("cannot read {LICENSE_FILE}: {error}"))?;
    fs::write(staging.join(LICENSE_FILE), root_license)
        .map_err(|error| format!("cannot write {STAGING_DIR}/{LICENSE_FILE}: {error}"))?;

    // Confirm staging holds exactly the 27 expected `.px` files plus `LICENSE`.
    let mut actual = BTreeSet::new();
    let entries =
        fs::read_dir(&staging).map_err(|error| format!("cannot read {STAGING_DIR}: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {STAGING_DIR}: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return Err(format!("{STAGING_DIR}/{name} is not a regular file"));
        }
        actual.insert(name);
    }
    let mut expected: BTreeSet<String> = SPECS.iter().map(|spec| spec.file.to_string()).collect();
    expected.insert(LICENSE_FILE.to_string());
    if actual != expected {
        let missing: Vec<&str> = expected.difference(&actual).map(String::as_str).collect();
        let extra: Vec<&str> = actual.difference(&expected).map(String::as_str).collect();
        return Err(format!(
            "{STAGING_DIR}: generated files mismatch (missing: [{}], extra: [{}])",
            missing.join(", "),
            extra.join(", ")
        ));
    }
    Ok(())
}

/// Renders the canonical `MANIFEST.toml` text from the files in `dir`.
fn render_manifest(dir: &Path) -> Result<String, String> {
    let license_bytes = fs::read(dir.join(LICENSE_FILE))
        .map_err(|error| format!("cannot read {}/{LICENSE_FILE}: {error}", dir.display()))?;
    let license_sha256 = golden::digest(&license_bytes);

    let mut text = String::new();
    text.push_str("# Pre-generated pure-MIT trusted-presentation bitmaps for kosmo-server,\n");
    text.push_str("# sorted by `file`. Regenerated via `cargo xtask trusted-assets` and\n");
    text.push_str(
        "# verified by `cargo xtask trusted-assets --verify` and `cargo xtask check`.\n\n",
    );
    text.push_str(&format!("license = \"{LICENSE}\"\n"));
    text.push_str(&format!("license-file = \"{LICENSE_FILE}\"\n"));
    text.push_str(&format!("license-bytes = {}\n", license_bytes.len()));
    text.push_str(&format!("license-sha256 = \"{license_sha256}\"\n"));

    for spec in SPECS {
        let path = dir.join(spec.file);
        let bytes =
            fs::read(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let Some([w, h, stride, fmt]) = px_header(&bytes) else {
            return Err(format!(
                "{}: shorter than 16-byte .px header",
                path.display()
            ));
        };
        if (w, h, stride, fmt)
            != (
                spec.width,
                spec.height,
                spec.width * 4,
                FORMAT_CODE_RGBA8_PREMUL,
            )
            || bytes.len() as u64 != spec.expected_bytes()
        {
            return Err(format!(
                "{}: header ({w}x{h}, stride {stride}, format {fmt}, {} bytes) does not match spec ({}x{}, {} bytes)",
                path.display(),
                bytes.len(),
                spec.width,
                spec.height,
                spec.expected_bytes()
            ));
        }
        let sha256 = golden::digest(&bytes);
        text.push_str("\n[[asset]]\n");
        text.push_str(&format!("file = \"{}\"\n", spec.file));
        text.push_str(&format!("width = {}\n", spec.width));
        text.push_str(&format!("height = {}\n", spec.height));
        text.push_str(&format!("format = \"{FORMAT}\"\n"));
        text.push_str(&format!("generator = \"{}\"\n", spec.generator));
        text.push_str(&format!("license = \"{LICENSE}\"\n"));
        text.push_str(&format!("bytes = {}\n", bytes.len()));
        text.push_str(&format!("sha256 = \"{sha256}\"\n"));
    }

    Ok(text)
}

/// `cargo xtask trusted-assets`: regenerates all 27 `.px` assets, copies root
/// `LICENSE`, and writes `display/server/assets/trusted/MANIFEST.toml`.
pub fn update(root: &Path) -> ExitCode {
    finish(update_with(root, check::run_command))
}

fn update_with<F>(root: &Path, run_writer: F) -> Result<(), String>
where
    F: FnMut(&Path, &Cmd) -> Result<(), String>,
{
    generate_into_staging(root, run_writer)?;
    let staging = root.join(STAGING_DIR);
    let dest = root.join(DIR);
    fs::create_dir_all(&dest).map_err(|error| format!("cannot create {DIR}: {error}"))?;

    // Remove stale files in destination before copying fresh outputs.
    for entry in fs::read_dir(&dest).map_err(|error| format!("cannot read {DIR}: {error}"))? {
        let entry = entry.map_err(|error| format!("cannot read {DIR}: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = dest.join(&name);
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            fs::remove_dir_all(&path)
                .map_err(|error| format!("cannot remove {DIR}/{name}: {error}"))?;
        } else {
            fs::remove_file(&path)
                .map_err(|error| format!("cannot remove {DIR}/{name}: {error}"))?;
        }
    }

    for spec in SPECS {
        let bytes = fs::read(staging.join(spec.file))
            .map_err(|error| format!("cannot read {STAGING_DIR}/{}: {error}", spec.file))?;
        fs::write(dest.join(spec.file), bytes)
            .map_err(|error| format!("cannot write {DIR}/{}: {error}", spec.file))?;
    }
    let license = fs::read(staging.join(LICENSE_FILE))
        .map_err(|error| format!("cannot read {STAGING_DIR}/{LICENSE_FILE}: {error}"))?;
    fs::write(dest.join(LICENSE_FILE), license)
        .map_err(|error| format!("cannot write {DIR}/{LICENSE_FILE}: {error}"))?;

    let manifest = render_manifest(&dest)?;
    fs::write(dest.join(MANIFEST), manifest)
        .map_err(|error| format!("cannot write {DIR}/{MANIFEST}: {error}"))?;

    println!(
        "trusted-assets: wrote {DIR}/{MANIFEST} with {} assets",
        SPECS.len()
    );
    Ok(())
}

/// `cargo xtask trusted-assets --verify`: regenerates all 27 `.px` assets into
/// `framework/target/trusted-assets` and compares every file and digest against
/// `display/server/assets/trusted/` and its `MANIFEST.toml`.
pub fn verify(root: &Path) -> ExitCode {
    finish(verify_with(root, check::run_command))
}

fn verify_with<F>(root: &Path, run_writer: F) -> Result<(), String>
where
    F: FnMut(&Path, &Cmd) -> Result<(), String>,
{
    generate_into_staging(root, run_writer)?;
    let staging = root.join(STAGING_DIR);
    let dest = root.join(DIR);

    let manifest_path = format!("{DIR}/{MANIFEST}");
    let manifest_text = fs::read_to_string(root.join(&manifest_path))
        .map_err(|error| format!("cannot read {manifest_path}: {error}"))?;
    let manifest: Manifest = toml::from_str(&manifest_text)
        .map_err(|error| format!("{manifest_path}: {}", error.message()))?;

    let mut listed = BTreeMap::new();
    for entry in &manifest.asset {
        let inner = entry.get_ref();
        listed.insert(inner.file.clone(), (inner.bytes, inner.sha256.clone()));
    }

    let mut problems = Vec::new();
    // Verify no extra files exist in destination on disk.
    let mut on_disk = BTreeSet::new();
    for entry in fs::read_dir(&dest).map_err(|error| format!("cannot read {DIR}: {error}"))? {
        let entry = entry.map_err(|error| format!("cannot read {DIR}: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        on_disk.insert(name);
    }
    let mut expected_disk: BTreeSet<String> =
        SPECS.iter().map(|spec| spec.file.to_string()).collect();
    expected_disk.insert(LICENSE_FILE.to_string());
    expected_disk.insert(MANIFEST.to_string());
    for extra in on_disk.difference(&expected_disk) {
        problems.push(format!("{DIR}/{extra}: unexpected extra file"));
    }
    for missing in expected_disk.difference(&on_disk) {
        problems.push(format!("{DIR}/{missing}: missing file"));
    }

    // Compare each `.px` asset: regenerated vs committed vs MANIFEST.toml.
    for spec in SPECS {
        let regenerated = fs::read(staging.join(spec.file))
            .map_err(|error| format!("cannot read {STAGING_DIR}/{}: {error}", spec.file))?;
        let regen_sha = golden::digest(&regenerated);
        let committed = match fs::read(dest.join(spec.file)) {
            Ok(bytes) => bytes,
            Err(error) => {
                problems.push(format!("{DIR}/{}: cannot read: {error}", spec.file));
                continue;
            }
        };
        let commit_sha = golden::digest(&committed);
        let manifest_entry = listed.get(spec.file);
        let matches_commit = committed == regenerated;
        let matches_manifest = manifest_entry
            .is_some_and(|(bytes, sha)| *bytes == regenerated.len() as u64 && *sha == regen_sha);
        let status = if matches_commit && matches_manifest {
            "same"
        } else {
            "differs"
        };
        println!(
            "{}: regenerated {regen_sha} ({} B), committed {commit_sha} ({} B): {status}",
            spec.file,
            regenerated.len(),
            committed.len()
        );
        if !matches_commit {
            problems.push(format!(
                "{DIR}/{}: committed bytes differ from regenerated {STAGING_DIR}/{}",
                spec.file, spec.file
            ));
        }
        if !matches_manifest {
            problems.push(format!(
                "{DIR}/{}: MANIFEST.toml entry differs from regenerated {regen_sha} ({} B)",
                spec.file,
                regenerated.len()
            ));
        }
    }

    // Compare LICENSE copy against root LICENSE and MANIFEST.toml.
    let regen_license = fs::read(staging.join(LICENSE_FILE))
        .map_err(|error| format!("cannot read {STAGING_DIR}/{LICENSE_FILE}: {error}"))?;
    let regen_license_sha = golden::digest(&regen_license);
    match fs::read(dest.join(LICENSE_FILE)) {
        Ok(committed_license) => {
            if committed_license != regen_license {
                problems.push(format!(
                    "{DIR}/{LICENSE_FILE}: differs from repository root {LICENSE_FILE}"
                ));
            }
            if manifest.license != LICENSE
                || manifest.license_file != LICENSE_FILE
                || manifest.license_bytes != regen_license.len() as u64
                || manifest.license_sha256 != regen_license_sha
            {
                problems.push(format!(
                    "{manifest_path}: license metadata differs from {LICENSE_FILE} ({regen_license_sha}, {} B)",
                    regen_license.len()
                ));
            }
        }
        Err(error) => {
            problems.push(format!("{DIR}/{LICENSE_FILE}: cannot read: {error}"));
        }
    }

    if problems.is_empty() {
        println!(
            "trusted-assets: verified {} assets and {LICENSE_FILE} against {DIR}/{MANIFEST}",
            SPECS.len()
        );
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Parses `MANIFEST.toml` from `tree` at `path`.
fn read_manifest(tree: &Tree, path: &str, problems: &mut Problems) -> Option<Manifest> {
    let text = match tree.entry(path) {
        None => {
            problems.add(
                path,
                0,
                "is missing; the manifest lists the pre-generated trusted-presentation assets"
                    .to_string(),
            );
            return None;
        }
        Some(Entry::File(bytes)) => match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                problems.add(path, 0, "is not UTF-8".to_string());
                return None;
            }
        },
        Some(_) => {
            problems.add(path, 0, "is not a regular file".to_string());
            return None;
        }
    };
    match toml::from_str::<Manifest>(text) {
        Ok(manifest) => Some(manifest),
        Err(error) => {
            let line = error
                .span()
                .map_or(0, |span| layout::line_of(text, span.start));
            problems.add(path, line, error.message().to_string());
            None
        }
    }
}

/// Checks `display/server/assets/trusted/` in the tracked Git `tree` against
/// its `MANIFEST.toml` and the repository root `LICENSE`. Called by the
/// `goldens` step of `cargo xtask check` without running Cargo.
/// Returns how many assets `MANIFEST.toml` lists.
pub fn check(tree: &Tree, problems: &mut Problems) -> usize {
    let manifest_path = format!("{DIR}/{MANIFEST}");
    let Some(manifest_text) = tree.text(&manifest_path) else {
        let _ = read_manifest(tree, &manifest_path, problems);
        return 0;
    };
    let Some(manifest) = read_manifest(tree, &manifest_path, problems) else {
        return 0;
    };

    if manifest.license != LICENSE {
        problems.add(
            &manifest_path,
            0,
            format!(
                "manifest license is `{}`; trusted-presentation assets must be {LICENSE}",
                manifest.license
            ),
        );
    }
    if manifest.license_file != LICENSE_FILE {
        problems.add(
            &manifest_path,
            0,
            format!(
                "manifest license-file is `{}`; expected `{LICENSE_FILE}`",
                manifest.license_file
            ),
        );
    }
    if !golden::is_digest(&manifest.license_sha256) {
        problems.add(
            &manifest_path,
            0,
            format!(
                "license-sha256 `{}` is not 64 lowercase hexadecimal digits",
                manifest.license_sha256
            ),
        );
    }

    let mut listed: BTreeMap<String, (usize, AssetEntry)> = BTreeMap::new();
    let mut last: Option<&str> = None;
    for spanned in &manifest.asset {
        let line = layout::line_of(manifest_text, spanned.span().start);
        let entry = spanned.get_ref();
        let file = entry.file.as_str();
        if let Some(before) = last.filter(|before| *before > file) {
            problems.add(
                &manifest_path,
                line,
                format!("`{file}` follows `{before}`; assets are sorted by `file`"),
            );
        }
        last = Some(file);

        if let Some((first_line, _)) = listed.get(file) {
            problems.add(
                &manifest_path,
                line,
                format!("`{file}` is listed twice, first on line {first_line}"),
            );
            continue;
        }

        match spec_for(file) {
            None => {
                problems.add(
                    &manifest_path,
                    line,
                    format!(
                        "`{file}` is not one of the {} required trusted-presentation assets",
                        SPECS.len()
                    ),
                );
            }
            Some(spec) => {
                if (entry.width, entry.height) != (spec.width, spec.height) {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "`{file}` lists {}x{}; expected {}x{}",
                            entry.width, entry.height, spec.width, spec.height
                        ),
                    );
                }
                if entry.format != FORMAT {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "`{file}` lists format `{}`; expected `{FORMAT}`",
                            entry.format
                        ),
                    );
                }
                if entry.generator != spec.generator {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "`{file}` lists generator `{}`; expected `{}`",
                            entry.generator, spec.generator
                        ),
                    );
                }
                if entry.license != LICENSE {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "`{file}` lists license `{}`; trusted-presentation assets must be {LICENSE}",
                            entry.license
                        ),
                    );
                }
                if entry.bytes != spec.expected_bytes() {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "`{file}` lists {} bytes; expected {}",
                            entry.bytes,
                            spec.expected_bytes()
                        ),
                    );
                }
                if !golden::is_digest(&entry.sha256) {
                    problems.add(
                        &manifest_path,
                        line,
                        format!(
                            "sha256 `{}` of `{file}` is not 64 lowercase hexadecimal digits",
                            entry.sha256
                        ),
                    );
                }
            }
        }

        listed.insert(
            file.to_string(),
            (
                line,
                AssetEntry {
                    file: entry.file.clone(),
                    width: entry.width,
                    height: entry.height,
                    format: entry.format.clone(),
                    generator: entry.generator.clone(),
                    license: entry.license.clone(),
                    bytes: entry.bytes,
                    sha256: entry.sha256.clone(),
                },
            ),
        );
    }

    for spec in SPECS {
        if !listed.contains_key(spec.file) {
            problems.add(
                &manifest_path,
                0,
                format!("does not list required asset `{}`", spec.file),
            );
        }
    }

    // Check every tracked file under DIR, including exact in-memory comparison
    // for the 18 pure-MIT custom bitmap assets.
    let custom_expected = render_custom_assets();
    let license_path = format!("{DIR}/{LICENSE_FILE}");
    for (path, entry) in tree.entries() {
        let Some(file) = path
            .strip_prefix(DIR)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            continue;
        };
        if path == manifest_path {
            continue;
        }
        if path == license_path {
            let Entry::File(bytes) = entry else {
                problems.add(path, 0, "is not a regular file".to_string());
                continue;
            };
            let actual_sha = golden::digest(bytes);
            if actual_sha != manifest.license_sha256 {
                problems.add(
                    path,
                    0,
                    format!(
                        "SHA-256 {actual_sha} differs from {}, which {MANIFEST} lists",
                        manifest.license_sha256
                    ),
                );
            }
            if bytes.len() as u64 != manifest.license_bytes {
                problems.add(
                    path,
                    0,
                    format!(
                        "is {} bytes; {MANIFEST} lists {}",
                        bytes.len(),
                        manifest.license_bytes
                    ),
                );
            }
            if let Some(Entry::File(root_bytes)) = tree.entry(LICENSE_FILE)
                && bytes != root_bytes
            {
                problems.add(
                    path,
                    0,
                    format!("differs from repository root {LICENSE_FILE}"),
                );
            }
            continue;
        }

        let Some((_, expected)) = listed.get(file) else {
            problems.add(
                path,
                0,
                format!(
                    "is not listed in {MANIFEST}; {DIR} holds only {MANIFEST}, {LICENSE_FILE}, and the 27 listed .px assets"
                ),
            );
            continue;
        };
        let Entry::File(bytes) = entry else {
            problems.add(path, 0, "is not a regular file".to_string());
            continue;
        };
        let actual_sha = golden::digest(bytes);
        if actual_sha != expected.sha256 {
            problems.add(
                path,
                0,
                format!(
                    "SHA-256 {actual_sha} differs from {}, which {MANIFEST} lists; regenerate via cargo xtask trusted-assets",
                    expected.sha256
                ),
            );
        }
        if bytes.len() as u64 != expected.bytes {
            problems.add(
                path,
                0,
                format!(
                    "is {} bytes; {MANIFEST} lists {}",
                    bytes.len(),
                    expected.bytes
                ),
            );
        }
        if let Some(expected_custom) = custom_expected.get(file)
            && bytes != expected_custom
        {
            problems.add(
                path,
                0,
                format!(
                    "bytes differ from in-memory {GENERATOR_CUSTOM} generator; regenerate via cargo xtask trusted-assets"
                ),
            );
        }
        match px_header(bytes) {
            None => {
                problems.add(
                    path,
                    0,
                    "is shorter than the 16-byte .px header".to_string(),
                );
            }
            Some([w, h, stride, fmt]) => {
                if (w, h, stride, fmt)
                    != (
                        expected.width,
                        expected.height,
                        expected.width * 4,
                        FORMAT_CODE_RGBA8_PREMUL,
                    )
                {
                    problems.add(
                        path,
                        0,
                        format!(
                            ".px header ({w}x{h}, stride {stride}, format {fmt}) does not match {}x{} {FORMAT}",
                            expected.width, expected.height
                        ),
                    );
                }
            }
        }
    }

    if tree.entry(&license_path).is_none() {
        problems.add(
            &manifest_path,
            0,
            format!("`{LICENSE_FILE}` has no file in {DIR}"),
        );
    }
    for (file, (line, _)) in &listed {
        if tree.entry(&format!("{DIR}/{file}")).is_none() {
            problems.add(&manifest_path, *line, format!("`{file}` has no file"));
        }
    }

    manifest.asset.len()
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
