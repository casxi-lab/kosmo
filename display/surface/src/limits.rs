//! Quotas, bounds and protocol constants of the surface core.

use kosmo_types::MAX_BUFFER_BYTES;

/// The default maximum number of buffers a single session may hold at
/// once (`B_max`): 32.
pub const DEFAULT_MAX_BUFFERS_PER_SESSION: usize = 32;

/// The default number of reserved event slots per session (`R = B_max + 2`):
/// 34, keeping room for every live buffer's `Released` event alongside
/// control events such as `Violation`.
pub const DEFAULT_RESERVED_EVENT_SLOTS: usize = DEFAULT_MAX_BUFFERS_PER_SESSION + 2;

/// The default maximum total buffer bytes per session (`128 MiB`):
/// twice [`MAX_BUFFER_BYTES`], allowing one maximum-sized 64 MiB client
/// buffer and a matching `Rgba8Premul` private copy to coexist.
pub const DEFAULT_MAX_BUFFER_BYTES_PER_SESSION: u64 = 134_217_728;

const _: () = assert!(DEFAULT_MAX_BUFFER_BYTES_PER_SESSION == 2 * (MAX_BUFFER_BYTES as u64));

/// The default maximum number of surfaces a single session may hold at
/// once: 32.
pub const DEFAULT_MAX_SURFACES_PER_SESSION: usize = 32;

/// The default maximum number of application views a single session may
/// hold at once: 32.
pub const DEFAULT_MAX_VIEWS_PER_SESSION: usize = 32;

/// The violation code reported in [`Output::BufferFault`](crate::Output::BufferFault)
/// when copying a client buffer fails: `72`.
pub const BUFFER_FAULT_CODE: u16 = 72;

/// Per-session resource quotas enforced by [`Surfaces`](crate::Surfaces).
///
/// Both live client buffers and the `width * height * 4` bytes of each
/// live application view's private `Rgba8Premul` copy count toward
/// `buffer_bytes`.
///
/// ```
/// use kosmo_surface::{
///     DEFAULT_MAX_BUFFER_BYTES_PER_SESSION, DEFAULT_MAX_BUFFERS_PER_SESSION,
///     DEFAULT_MAX_SURFACES_PER_SESSION, DEFAULT_MAX_VIEWS_PER_SESSION, SessionQuotas,
/// };
///
/// let quotas = SessionQuotas::DEFAULT;
/// assert_eq!(quotas.surfaces, DEFAULT_MAX_SURFACES_PER_SESSION);
/// assert_eq!(quotas.views, DEFAULT_MAX_VIEWS_PER_SESSION);
/// assert_eq!(quotas.buffers, DEFAULT_MAX_BUFFERS_PER_SESSION);
/// assert_eq!(quotas.buffer_bytes, DEFAULT_MAX_BUFFER_BYTES_PER_SESSION);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionQuotas {
    /// Maximum number of live surfaces in the session.
    pub surfaces: usize,
    /// Maximum number of live application views in the session.
    pub views: usize,
    /// Maximum number of live buffers in the session.
    pub buffers: usize,
    /// Maximum combined bytes of live buffers and live application view
    /// private copies in the session.
    pub buffer_bytes: u64,
}

impl SessionQuotas {
    /// The default per-session quotas: 32 surfaces, 32 views, 32 buffers
    /// and 128 MiB of buffer bytes.
    pub const DEFAULT: SessionQuotas = SessionQuotas {
        surfaces: DEFAULT_MAX_SURFACES_PER_SESSION,
        views: DEFAULT_MAX_VIEWS_PER_SESSION,
        buffers: DEFAULT_MAX_BUFFERS_PER_SESSION,
        buffer_bytes: DEFAULT_MAX_BUFFER_BYTES_PER_SESSION,
    };

    /// Whether any limit in these quotas is zero.
    pub(crate) const fn has_zero(self) -> bool {
        self.surfaces == 0 || self.views == 0 || self.buffers == 0 || self.buffer_bytes == 0
    }

    /// Whether every limit in `self` is at most the corresponding field in
    /// `ceiling`.
    pub(crate) const fn fits_within(self, ceiling: SessionQuotas) -> bool {
        self.surfaces <= ceiling.surfaces
            && self.views <= ceiling.views
            && self.buffers <= ceiling.buffers
            && self.buffer_bytes <= ceiling.buffer_bytes
    }
}

/// The bounds of a [`Surfaces`](crate::Surfaces) core, given when it is
/// built.
///
/// Every collection of the core stays bounded by `sessions` and
/// `max_quotas`. When [`Input::CreateSession`](crate::Input::CreateSession)
/// omits custom quotas, the session receives `default_quotas`; when it
/// provides custom quotas, each field must be non-zero and at most
/// `max_quotas`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Limits {
    /// Maximum number of open sessions at once.
    pub sessions: usize,
    /// Default quotas assigned when `CreateSession` passes `None`.
    pub default_quotas: SessionQuotas,
    /// Ceiling for per-session quotas passed to `CreateSession`.
    pub max_quotas: SessionQuotas,
}

impl Limits {
    /// Default bounds allowing up to 64 open sessions with
    /// [`SessionQuotas::DEFAULT`] as both default and ceiling.
    pub const DEFAULT: Limits = Limits {
        sessions: 64,
        default_quotas: SessionQuotas::DEFAULT,
        max_quotas: SessionQuotas::DEFAULT,
    };
}

/// Which quota was exceeded by an operation.
///
/// The numeric [`code`](QuotaKind::code) matches the `QuotaExceeded`
/// detail code of the display protocol (`1` through `4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum QuotaKind {
    /// The session's live surface count reached its limit (`1`).
    Surfaces = 1,
    /// The session's live view count reached its limit (`2`).
    Views = 2,
    /// The session's live buffer count reached its limit (`3`).
    Buffers = 3,
    /// The session's combined client buffer and private copy bytes would
    /// exceed its limit (`4`).
    BufferBytes = 4,
}

impl QuotaKind {
    /// The protocol detail code (`1..=4`) for this quota kind.
    pub const fn code(self) -> u32 {
        self as u32
    }
}

/// Why [`Surfaces::new`](crate::Surfaces::new) refused to build a core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigError {
    /// `sessions` or one of the quota limits is 0.
    ZeroLimit,
    /// A field in `default_quotas` exceeds `max_quotas`.
    DefaultExceedsMax,
}
