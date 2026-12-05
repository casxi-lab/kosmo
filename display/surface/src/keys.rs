//! The keys of the surface core's objects: sessions, surfaces, buffers
//! and application views, whose keys the outer layer of the display
//! server allocates.

/// The key of a client session, which owns surfaces and buffers.
///
/// Within one instance of [`Surfaces`](crate::Surfaces), which lives as
/// long as one epoch of the server, a session key names one session and
/// is never reused, even after the session closes. Session keys strictly
/// increase: the core accepts a new session only with a key greater than
/// every session key registered before.
///
/// ```
/// use kosmo_surface::SessionKey;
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

/// The key of a surface belonging to a session.
///
/// Surface keys strictly increase across the core within an epoch and are
/// never reused after a surface is destroyed or its session closes.
///
/// ```
/// use kosmo_surface::SurfaceKey;
///
/// assert_eq!(SurfaceKey::new(5).get(), 5);
/// assert!(SurfaceKey::new(5) < SurfaceKey::new(6));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceKey(u64);

impl SurfaceKey {
    /// The surface key `value`.
    pub const fn new(value: u64) -> SurfaceKey {
        SurfaceKey(value)
    }

    /// The value of the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The key of a client buffer belonging to a session.
///
/// Buffer keys strictly increase across the core within an epoch and are
/// never reused after a buffer is destroyed or its session closes.
///
/// ```
/// use kosmo_surface::BufferKey;
///
/// assert_eq!(BufferKey::new(9).get(), 9);
/// assert!(BufferKey::new(9) < BufferKey::new(10));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferKey(u64);

impl BufferKey {
    /// The buffer key `value`.
    pub const fn new(value: u64) -> BufferKey {
        BufferKey(value)
    }

    /// The value of the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The key of an application view attached to a surface.
///
/// View keys strictly increase across the core within an epoch and are
/// never reused after a view is detached, its surface is destroyed or its
/// session closes.
///
/// ```
/// use kosmo_surface::ViewKey;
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
