//! The reserved key table: the keys that the display server recognizes by
//! their physical usage before the key maps, and that no client ever gets.

use kosmo_types::HidUsage;

/// What a reserved key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReservedKind {
    /// The stop key: the press of its device record is one short press,
    /// which stops the jobs of the foreground session.
    Stop,
    /// A system key other than the stop key, such as a switch or home key:
    /// the core reports the press and release of its device records to the
    /// window policy as a global key.
    System,
}

/// An entry of the reserved key table: a usage and what the key does.
///
/// The table is given when the focus core is built and never changes: no
/// input of the core adds, removes or changes an entry, so no client can
/// register, grab or change a reserved key. On the device the entries come
/// from the reserved keys that the input device services register; on a
/// host from the server's configuration.
///
/// ```
/// use kosmo_focus::{ReservedKey, ReservedKind};
/// use kosmo_types::HidUsage;
///
/// // F12, the default stop key of a host.
/// let stop = ReservedKey { usage: HidUsage::new(0x07, 0x45), kind: ReservedKind::Stop };
/// assert_eq!(stop.kind, ReservedKind::Stop);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReservedKey {
    /// The physical usage of the key.
    pub usage: HidUsage,
    /// What the key does.
    pub kind: ReservedKind,
}
