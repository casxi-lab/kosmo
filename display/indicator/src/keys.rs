//! Keys used by the trusted indicator pure core: outputs and registered
//! applications, allocated by the outer layer of the display server.

/// The key of a logical output whose reserved area carries trusted
/// indicators.
///
/// ```
/// use kosmo_indicator::OutputKey;
///
/// assert_eq!(OutputKey::new(2).get(), 2);
/// assert!(OutputKey::new(1) < OutputKey::new(2));
/// ```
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

/// The registered identifier of a foreground application recorded by the
/// trusted core and revealed only while the verification key is held.
///
/// ```
/// use kosmo_indicator::AppId;
///
/// assert_eq!(AppId::new(42).get(), 42);
/// assert!(AppId::new(1) < AppId::new(42));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppId(u64);

impl AppId {
    /// Creates a registered application identifier.
    pub const fn new(value: u64) -> AppId {
        AppId(value)
    }

    /// Returns the raw integer identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}
