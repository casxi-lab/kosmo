//! The keys of the view tree's objects: views and sessions, whose keys the
//! outer layer of the display server allocates, and outputs, whose keys are
//! their positions in the list that the tree is built with.

/// The key of a view.
///
/// The outer layer of the display server allocates view keys and maps the
/// protocol's object identifiers of views to them. Within one instance of
/// the view tree, which lives as long as one epoch of the server, a view key
/// names one view and is never used for another. View keys also only grow,
/// by the rule of protocol identifiers: the tree accepts a view only with a
/// key greater than every view key registered before, so the key of a
/// destroyed view never comes back, and the tree need not remember the keys
/// it has seen.
///
/// ```
/// use kosmo_scene::ViewKey;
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
/// instance of the view tree, which lives as long as one epoch of the
/// server, a session key names one session and is never used for another,
/// not even after the session closes. The view tree does not register
/// sessions: a session is known to it only through the views registered for
/// it.
///
/// ```
/// use kosmo_scene::SessionKey;
///
/// assert_eq!(SessionKey::new(3).get(), 3);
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

/// The key of an output: its position, from 0, in the list of outputs that
/// the view tree was built with. The outputs are given when the tree is
/// built and never change, so an output key names one output for the life
/// of the tree.
///
/// ```
/// use kosmo_scene::OutputKey;
///
/// assert_eq!(OutputKey::new(0).get(), 0);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputKey(u64);

impl OutputKey {
    /// The output key `value`.
    pub const fn new(value: u64) -> OutputKey {
        OutputKey(value)
    }

    /// The value of the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}
