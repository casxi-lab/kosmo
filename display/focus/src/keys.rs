//! The keys of the focus core's objects: views and client sessions, whose
//! keys the outer layer of the display server allocates.

/// The key of a view.
///
/// The outer layer of the display server allocates view keys and maps the
/// protocol's object identifiers of views to them. Within one instance of
/// the focus core, which lives as long as one epoch of the server, a view
/// key names one view and is never used for another. View keys also only
/// grow, by the rule of protocol identifiers: the core accepts a view only
/// with a key greater than every view key registered before, so the key of
/// a destroyed view never comes back, and the core need not remember the
/// keys it has seen.
///
/// ```
/// use kosmo_focus::ViewKey;
///
/// assert_eq!(ViewKey::new(7).get(), 7);
/// assert!(ViewKey::new(7) < ViewKey::new(8));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewKey(u64);

impl ViewKey {
    /// The view key `value`.
    pub const fn new(value: u64) -> ViewKey {
        ViewKey(value)
    }

    /// The value of the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The key of a client session, which owns views.
///
/// The outer layer of the display server allocates session keys. Within one
/// instance of the focus core, which lives as long as one epoch of the
/// server, a session key names one session and is never used for another,
/// not even after the session closes. Session keys only grow too: the core
/// accepts a session only with a key greater than every session key
/// registered before, so a closed session never comes back, and the core
/// need not remember the sessions that have closed.
///
/// ```
/// use kosmo_focus::SessionKey;
///
/// assert_eq!(SessionKey::new(3).get(), 3);
/// assert!(SessionKey::new(3) < SessionKey::new(4));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionKey(u64);

impl SessionKey {
    /// The session key `value`.
    pub const fn new(value: u64) -> SessionKey {
        SessionKey(value)
    }

    /// The value of the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}
