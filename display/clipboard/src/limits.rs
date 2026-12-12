//! Resource bounds, protocol ceilings and configuration validation for
//! [`Clipboard`](crate::Clipboard).

/// Hard upper bound on a single sealed clipboard snapshot payload in bytes
/// (`4 KiB`).
pub const MAX_CLIPBOARD_BYTES: usize = 4_096;

/// Hard upper bound on the number of distinct type tags offered by a single
/// clipboard snapshot (`8`).
pub const MAX_CLIPBOARD_TYPES: usize = 8;

/// Hard upper bound on the byte length of each clipboard type tag (`64`).
pub const MAX_CLIPBOARD_TYPE_LEN: usize = 64;

/// Default upper bound on concurrent in-flight outer-layer clipboard reads
/// across all sessions (`16`).
pub const DEFAULT_MAX_PENDING_READS: usize = 16;

/// Default per-provider clipboard byte quota (`4 KiB`).
pub const DEFAULT_PROVIDER_QUOTA_BYTES: usize = MAX_CLIPBOARD_BYTES;

const _: () = assert!(MAX_CLIPBOARD_BYTES > 0 && MAX_CLIPBOARD_BYTES <= i64::MAX as usize);
const _: () = assert!(MAX_CLIPBOARD_TYPES > 0);
const _: () = assert!(MAX_CLIPBOARD_TYPE_LEN > 0);
const _: () = assert!(DEFAULT_MAX_PENDING_READS > 0);
const _: () = assert!(DEFAULT_PROVIDER_QUOTA_BYTES <= MAX_CLIPBOARD_BYTES);

/// Constructor-supplied capacity bounds enforced by
/// [`Clipboard`](crate::Clipboard).
///
/// Every bound must be non-zero. Payload bytes, type count, type tag length
/// and provider quota bytes may be narrowed below the hard ceilings
/// (`MAX_CLIPBOARD_BYTES`, `MAX_CLIPBOARD_TYPES`, `MAX_CLIPBOARD_TYPE_LEN`),
/// and are rejected at construction if they exceed them.
///
/// ```
/// use kosmo_clipboard::{
///     DEFAULT_MAX_PENDING_READS, DEFAULT_PROVIDER_QUOTA_BYTES, Limits, MAX_CLIPBOARD_BYTES,
///     MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES,
/// };
///
/// let limits = Limits::DEFAULT;
/// assert_eq!(limits.max_payload_bytes, MAX_CLIPBOARD_BYTES);
/// assert_eq!(limits.max_types, MAX_CLIPBOARD_TYPES);
/// assert_eq!(limits.max_type_len, MAX_CLIPBOARD_TYPE_LEN);
/// assert_eq!(limits.max_pending_reads, DEFAULT_MAX_PENDING_READS);
/// assert_eq!(limits.provider_quota_bytes, DEFAULT_PROVIDER_QUOTA_BYTES);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Limits {
    /// Maximum payload bytes accepted in a single `SetSnapshot`.
    pub max_payload_bytes: usize,
    /// Maximum number of distinct type tags in a single `SetSnapshot`.
    pub max_types: usize,
    /// Maximum byte length of any type tag in `SetSnapshot` or `ReadSnapshot`.
    pub max_type_len: usize,
    /// Maximum number of concurrent pending reads tracked across all sessions.
    ///
    /// Outer-layer concurrent delivery memory scales as
    /// `max_pending_reads * max_payload_bytes` (`64 KiB` at the default
    /// `16 * 4_096 B`), so production servers should keep this bound small.
    pub max_pending_reads: usize,
    /// Maximum clipboard payload bytes charged to a single provider session.
    pub provider_quota_bytes: usize,
}

impl Limits {
    /// Default bounds aligned with the clipboard protocol ceilings.
    pub const DEFAULT: Limits = Limits {
        max_payload_bytes: MAX_CLIPBOARD_BYTES,
        max_types: MAX_CLIPBOARD_TYPES,
        max_type_len: MAX_CLIPBOARD_TYPE_LEN,
        max_pending_reads: DEFAULT_MAX_PENDING_READS,
        provider_quota_bytes: DEFAULT_PROVIDER_QUOTA_BYTES,
    };

    /// Validates all bounds against zero and hard ceiling constraints.
    pub(crate) const fn validate(self) -> Result<(), ConfigError> {
        if self.max_payload_bytes == 0
            || self.max_types == 0
            || self.max_type_len == 0
            || self.max_pending_reads == 0
            || self.provider_quota_bytes == 0
        {
            return Err(ConfigError::ZeroLimit);
        }
        if self.max_payload_bytes > MAX_CLIPBOARD_BYTES {
            return Err(ConfigError::PayloadLimitExceedsCeiling);
        }
        if self.max_types > MAX_CLIPBOARD_TYPES {
            return Err(ConfigError::TypeCountExceedsCeiling);
        }
        if self.max_type_len > MAX_CLIPBOARD_TYPE_LEN {
            return Err(ConfigError::TypeLenExceedsCeiling);
        }
        if self.provider_quota_bytes > MAX_CLIPBOARD_BYTES {
            return Err(ConfigError::QuotaExceedsCeiling);
        }
        Ok(())
    }
}

/// Why [`Clipboard::new`](crate::Clipboard::new) (or an initial-version
/// constructor) refused to construct a core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigError {
    /// The supplied server epoch was `0`, which is never a valid epoch.
    ZeroEpoch,
    /// One or more fields of [`Limits`] were `0`.
    ZeroLimit,
    /// `Limits::max_payload_bytes` exceeded [`MAX_CLIPBOARD_BYTES`].
    PayloadLimitExceedsCeiling,
    /// `Limits::max_types` exceeded [`MAX_CLIPBOARD_TYPES`].
    TypeCountExceedsCeiling,
    /// `Limits::max_type_len` exceeded [`MAX_CLIPBOARD_TYPE_LEN`].
    TypeLenExceedsCeiling,
    /// `Limits::provider_quota_bytes` exceeded [`MAX_CLIPBOARD_BYTES`].
    QuotaExceedsCeiling,
}
