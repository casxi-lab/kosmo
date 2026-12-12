//! Validated clipboard media type tags.

use alloc::string::{String, ToString};

use crate::limits::MAX_CLIPBOARD_TYPE_LEN;

/// Why a raw string was not accepted as a [`TypeTag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeTagError {
    /// The tag exceeded the allowed byte length.
    TooLong,
    /// The tag was empty or contained whitespace, control bytes or non-ASCII
    /// bytes.
    Invalid,
}

/// A validated, non-empty ASCII clipboard type tag (such as `text/plain` or
/// `application/x-kosmo-math`).
///
/// Every `TypeTag` contains between `1` and [`MAX_CLIPBOARD_TYPE_LEN`] bytes
/// (inclusive), and every byte is printable non-whitespace ASCII
/// (`0x21..=0x7E`). Tag comparison, duplicate detection and negotiation are
/// byte-exact and case-sensitive; callers or outer layers that want
/// case-insensitive media-type matching should canonicalize tags to lower case
/// before calling [`Clipboard::step`](crate::Clipboard::step).
///
/// ```
/// use kosmo_clipboard::TypeTag;
///
/// let tag = TypeTag::parse("text/plain;charset=utf-8").unwrap();
/// assert_eq!(tag.as_str(), "text/plain;charset=utf-8");
/// assert!(TypeTag::parse("").is_err());
/// assert!(TypeTag::parse("text/plain; charset=utf-8").is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeTag(String);

impl TypeTag {
    /// Validates `raw` against the protocol hard ceiling
    /// [`MAX_CLIPBOARD_TYPE_LEN`] and printable non-whitespace ASCII rules.
    pub fn parse(raw: &str) -> Result<TypeTag, TypeTagError> {
        Self::parse_bounded(raw, MAX_CLIPBOARD_TYPE_LEN)
    }

    /// Validates `raw` against a caller-specified maximum byte length
    /// `max_len` (which must not exceed [`MAX_CLIPBOARD_TYPE_LEN`]).
    ///
    /// Length is checked before scanning bytes so oversized untrusted inputs
    /// are rejected in constant time.
    pub(crate) fn parse_bounded(raw: &str, max_len: usize) -> Result<TypeTag, TypeTagError> {
        if raw.len() > max_len {
            return Err(TypeTagError::TooLong);
        }
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(TypeTagError::Invalid);
        }
        Ok(TypeTag(raw.to_string()))
    }

    /// Returns the validated type tag as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TypeTag {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
