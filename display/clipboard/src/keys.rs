//! Keys and monotonic identifiers of the clipboard core.
//!
//! Session keys and input serials are allocated by the outer layer of the
//! display server and passed in as plain `u64` newtypes. Snapshot versions
//! are minted monotonically by [`Clipboard`](crate::Clipboard) itself.

/// The key of a client session participating in clipboard mediation.
///
/// Within one server epoch, each session key identifies one client session.
///
/// ```
/// use kosmo_clipboard::SessionKey;
///
/// assert_eq!(SessionKey::new(3).get(), 3);
/// assert!(SessionKey::new(3) < SessionKey::new(4));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionKey(u64);

impl SessionKey {
    /// Creates a session key with `value`.
    pub const fn new(value: u64) -> SessionKey {
        SessionKey(value)
    }

    /// Returns the raw numeric key.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// An input serial supplied by the outer server to prove recent user input.
///
/// Both set and read requests require `input_serial >= min_fresh_serial`.
///
/// ```
/// use kosmo_clipboard::InputSerial;
///
/// assert_eq!(InputSerial::new(10).get(), 10);
/// assert!(InputSerial::new(10) < InputSerial::new(11));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputSerial(u64);

impl InputSerial {
    /// Creates an input serial with `value`.
    pub const fn new(value: u64) -> InputSerial {
        InputSerial(value)
    }

    /// Returns the raw numeric serial.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A monotonic version tag assigned to each sealed clipboard snapshot.
///
/// A fresh core starts at version `0` (before any snapshot is stored) and
/// increments by `1` on each accepted `SetSnapshot`. Clearing or revoking
/// never decreases the version, and the counter never wraps past `u64::MAX`.
///
/// ```
/// use kosmo_clipboard::SnapshotVersion;
///
/// assert_eq!(SnapshotVersion::new(1).get(), 1);
/// assert!(SnapshotVersion::new(1) < SnapshotVersion::new(2));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SnapshotVersion(u64);

impl SnapshotVersion {
    /// Creates a snapshot version with `value`.
    pub const fn new(value: u64) -> SnapshotVersion {
        SnapshotVersion(value)
    }

    /// Returns the raw numeric version.
    pub const fn get(self) -> u64 {
        self.0
    }
}
