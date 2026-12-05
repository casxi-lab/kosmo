//! Canonical pixel digests matching `kosmo-testkit`: the SHA-256 of a
//! buffer's 16-byte little-endian description (`[width, height, stride, format_code]`)
//! followed by its raw pixel bytes.

use std::fmt;

use kosmo_types::{BufferDesc, PixelFormat};
use sha2::{Digest, Sha256};

const FORMATS: [(PixelFormat, u32, &str); 4] = [
    (PixelFormat::Rgba8Premul, 1, "rgba8-premul"),
    (PixelFormat::Xrgb8888, 2, "xrgb8888"),
    (PixelFormat::Rgb565, 3, "rgb565"),
    (PixelFormat::Argb8888Premul, 4, "argb8888-premul"),
];

/// Returns the canonical wire/golden format code for `format`, or `None` if unknown.
pub fn format_code(format: PixelFormat) -> Option<u32> {
    FORMATS
        .iter()
        .find(|&&(known, _, _)| known == format)
        .map(|&(_, code, _)| code)
}

/// Returns the canonical text name of `format` (`rgba8-premul`, `xrgb8888`,
/// `rgb565`, or `argb8888-premul`).
pub fn format_name(format: PixelFormat) -> Option<&'static str> {
    FORMATS
        .iter()
        .find(|&&(known, _, _)| known == format)
        .map(|&(_, _, name)| name)
}

/// Looks up a [`PixelFormat`] by its canonical text name.
pub fn format_named(name: &str) -> Option<PixelFormat> {
    FORMATS
        .iter()
        .find(|&&(_, _, known)| known == name)
        .map(|&(format, _, _)| format)
}

/// Canonical digest of a pixel buffer: its [`BufferDesc`] and the SHA-256
/// over `[width, height, stride, format_code]` (little-endian `u32`s) and raw bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelDigest {
    desc: BufferDesc,
    sha256: [u8; 32],
}

impl PixelDigest {
    /// Computes the canonical [`PixelDigest`] of `desc` and `bytes`.
    pub fn of(desc: BufferDesc, bytes: &[u8]) -> Option<PixelDigest> {
        let code = format_code(desc.format())?;
        let mut hasher = Sha256::new();
        for field in [desc.width(), desc.height(), desc.stride(), code] {
            hasher.update(field.to_le_bytes());
        }
        hasher.update(bytes);
        Some(PixelDigest {
            desc,
            sha256: hasher.finalize().into(),
        })
    }

    /// Returns the buffer description covered by this digest.
    pub const fn desc(&self) -> BufferDesc {
        self.desc
    }

    /// Returns the raw 32-byte SHA-256 digest.
    pub const fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Returns the SHA-256 digest formatted as 64 lowercase hexadecimal digits.
    pub fn hex(&self) -> String {
        self.sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

impl fmt::Display for PixelDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}x{} stride={} {} sha256={}",
            self.desc.width(),
            self.desc.height(),
            self.desc.stride(),
            format_name(self.desc.format()).unwrap_or("unknown"),
            self.hex()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_canonical_xrgb8888_vector() {
        let desc = BufferDesc::new(2, 1, 8, PixelFormat::Xrgb8888).unwrap();
        let digest = PixelDigest::of(desc, &[0, 0, 255, 255, 0, 0, 255, 255]).unwrap();
        assert_eq!(
            digest.to_string(),
            "2x1 stride=8 xrgb8888 sha256=087d03f6805d1ebdb32a4bd305c90feb463099a1f02a1d3db258d29b2aabb51c"
        );
    }

    #[test]
    fn description_and_format_affect_digest() {
        let bytes = [0x80_u8; 16];
        let wide = BufferDesc::new(4, 1, 16, PixelFormat::Rgba8Premul).unwrap();
        let tall = BufferDesc::new(1, 4, 4, PixelFormat::Rgba8Premul).unwrap();
        let other = BufferDesc::new(4, 1, 16, PixelFormat::Xrgb8888).unwrap();
        let argb = BufferDesc::new(4, 1, 16, PixelFormat::Argb8888Premul).unwrap();
        let digests = [wide, tall, other, argb].map(|desc| PixelDigest::of(desc, &bytes).unwrap());
        assert_ne!(digests[0].sha256(), digests[1].sha256());
        assert_ne!(digests[0].sha256(), digests[2].sha256());
        assert_ne!(digests[0].sha256(), digests[3].sha256());
        assert_ne!(digests[2].sha256(), digests[3].sha256());
    }

    #[test]
    fn format_code_and_name_round_trip() {
        for (format, code, name) in FORMATS {
            assert_eq!(format_code(format), Some(code));
            assert_eq!(format_name(format), Some(name));
            assert_eq!(format_named(name), Some(format));
        }
        assert_eq!(format_named("unknown"), None);
    }
}
