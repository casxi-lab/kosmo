//! Clipboard snapshot and read-back value types with validation helpers.

use alloc::collections::BTreeSet;

use crate::error::PlatformError;
use crate::{MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES};

/// An eagerly sealed clipboard snapshot offered by a focused surface.
///
/// The snapshot carries one immutable payload and a non-empty list of distinct
/// printable ASCII media type tags describing it. Size and syntax rules
/// ([`MAX_CLIPBOARD_BYTES`], [`MAX_CLIPBOARD_TYPES`],
/// [`MAX_CLIPBOARD_TYPE_LEN`]) are enforced by
/// [`ClipboardPort::set_clipboard`](crate::ClipboardPort::set_clipboard).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClipboardSnapshot {
    /// Offered media type tags in preference order.
    pub types: Vec<String>,
    /// Sealed payload bytes.
    pub bytes: Vec<u8>,
}

impl ClipboardSnapshot {
    /// Builds a clipboard snapshot offering `types` with `bytes`.
    pub fn new(types: Vec<String>, bytes: Vec<u8>) -> ClipboardSnapshot {
        ClipboardSnapshot { types, bytes }
    }

    /// Checks this snapshot against the clipboard payload, type count, tag
    /// length, syntax and uniqueness rules.
    ///
    /// Returns [`PlatformError::Exhausted`] when `bytes.len() >
    /// MAX_CLIPBOARD_BYTES`, `types.len() > MAX_CLIPBOARD_TYPES`, or any tag
    /// exceeds `MAX_CLIPBOARD_TYPE_LEN` bytes. Returns
    /// [`PlatformError::InvalidArgument`] when `types` is empty, contains an
    /// empty or non-graphic ASCII tag, or lists a duplicate tag.
    pub fn validate(&self) -> Result<(), PlatformError> {
        if self.bytes.len() > MAX_CLIPBOARD_BYTES {
            return Err(PlatformError::Exhausted);
        }
        if self.types.is_empty() {
            return Err(PlatformError::InvalidArgument);
        }
        if self.types.len() > MAX_CLIPBOARD_TYPES {
            return Err(PlatformError::Exhausted);
        }
        let mut seen = BTreeSet::new();
        for tag in &self.types {
            validate_clipboard_type(tag)?;
            if !seen.insert(tag.as_str()) {
                return Err(PlatformError::InvalidArgument);
            }
        }
        Ok(())
    }
}

/// Clipboard data returned by
/// [`ClipboardPort::get_clipboard`](crate::ClipboardPort::get_clipboard) for a
/// negotiated media type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClipboardData {
    /// The negotiated media type tag.
    pub media_type: String,
    /// A copy of the sealed payload bytes.
    pub bytes: Vec<u8>,
}

impl ClipboardData {
    /// Builds clipboard read-back data for `media_type` and `bytes`.
    pub fn new(media_type: String, bytes: Vec<u8>) -> ClipboardData {
        ClipboardData { media_type, bytes }
    }
}

/// Validates a single clipboard media type tag against length and ASCII rules.
///
/// Length is checked before scanning bytes so oversized inputs fail with
/// [`PlatformError::Exhausted`] in constant time. Empty tags and tags
/// containing whitespace, control bytes or non-ASCII bytes fail with
/// [`PlatformError::InvalidArgument`].
pub fn validate_clipboard_type(tag: &str) -> Result<(), PlatformError> {
    if tag.len() > MAX_CLIPBOARD_TYPE_LEN {
        return Err(PlatformError::Exhausted);
    }
    if tag.is_empty() || !tag.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(PlatformError::InvalidArgument);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_snapshot_at_exact_bounds_passes() {
        assert_eq!(MAX_CLIPBOARD_BYTES, 4_096);
        assert_eq!(MAX_CLIPBOARD_TYPES, 8);
        assert_eq!(MAX_CLIPBOARD_TYPE_LEN, 64);
        let types: Vec<String> = (0..MAX_CLIPBOARD_TYPES)
            .map(|i| format!("t/{i:02}/{}", "a".repeat(MAX_CLIPBOARD_TYPE_LEN - 5)))
            .collect();
        assert_eq!(types.len(), MAX_CLIPBOARD_TYPES);
        assert!(types.iter().all(|t| t.len() == MAX_CLIPBOARD_TYPE_LEN));
        let snap = ClipboardSnapshot::new(types, vec![0xAB; MAX_CLIPBOARD_BYTES]);
        assert_eq!(snap.validate(), Ok(()));
    }

    #[test]
    fn over_bound_snapshot_returns_exhausted() {
        let too_large =
            ClipboardSnapshot::new(vec!["text/plain".into()], vec![0; MAX_CLIPBOARD_BYTES + 1]);
        assert_eq!(too_large.validate(), Err(PlatformError::Exhausted));

        let too_many: Vec<String> = (0..=MAX_CLIPBOARD_TYPES)
            .map(|i| format!("text/t{i}"))
            .collect();
        assert_eq!(
            ClipboardSnapshot::new(too_many, vec![]).validate(),
            Err(PlatformError::Exhausted)
        );

        let too_long = "a".repeat(MAX_CLIPBOARD_TYPE_LEN + 1);
        assert_eq!(
            ClipboardSnapshot::new(vec![too_long.clone()], vec![]).validate(),
            Err(PlatformError::Exhausted)
        );
        assert_eq!(
            validate_clipboard_type(&too_long),
            Err(PlatformError::Exhausted)
        );
    }

    #[test]
    fn invalid_or_duplicate_types_return_invalid_argument() {
        assert_eq!(
            ClipboardSnapshot::new(vec![], vec![]).validate(),
            Err(PlatformError::InvalidArgument)
        );
        for bad in ["", "text plain", "text\nplain", "text/\u{00e9}"] {
            assert_eq!(
                validate_clipboard_type(bad),
                Err(PlatformError::InvalidArgument)
            );
            assert_eq!(
                ClipboardSnapshot::new(vec![bad.into()], vec![1]).validate(),
                Err(PlatformError::InvalidArgument)
            );
        }
        assert_eq!(
            ClipboardSnapshot::new(vec!["text/plain".into(), "text/plain".into()], vec![1])
                .validate(),
            Err(PlatformError::InvalidArgument)
        );
    }
}
