//! Keys used by the screenshot authorization pure core: sessions, outputs,
//! surfaces and monotonic capture identifiers.

/// Key identifying a client session in the display server.
///
/// ```
/// use kosmo_capture::SessionKey;
///
/// assert_eq!(SessionKey::new(3).get(), 3);
/// assert!(SessionKey::new(1) < SessionKey::new(3));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionKey(u64);

impl SessionKey {
    /// Creates a session key from its integer identifier.
    pub const fn new(value: u64) -> SessionKey {
        SessionKey(value)
    }

    /// Returns the raw integer identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Key identifying a logical output targeted by a capture grant or request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputKey(u64);

impl OutputKey {
    /// Creates an output key from its integer identifier.
    pub const fn new(value: u64) -> OutputKey {
        OutputKey(value)
    }

    /// Returns the raw integer identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Key identifying a surface that may be captured or marked uncapturable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceKey(u64);

impl SurfaceKey {
    /// Creates a surface key from its integer identifier.
    pub const fn new(value: u64) -> SurfaceKey {
        SurfaceKey(value)
    }

    /// Returns the raw integer identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Strictly monotonic identifier allocated by [`CaptureAuth`](crate::CaptureAuth)
/// for each permitted capture session.
///
/// Identifiers start at `1` and are never reused after a capture stops,
/// expires, or closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureId(u64);

impl CaptureId {
    /// First capture identifier allocated by a fresh [`CaptureAuth`](crate::CaptureAuth).
    pub const FIRST: CaptureId = CaptureId(1);

    /// Exhaustion sentinel (`u64::MAX`), never allocated to an active capture.
    pub const MAX: CaptureId = CaptureId(u64::MAX);

    /// Creates a capture identifier from its raw `u64` value.
    pub const fn new(value: u64) -> CaptureId {
        CaptureId(value)
    }

    /// Returns the raw `u64` identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}
