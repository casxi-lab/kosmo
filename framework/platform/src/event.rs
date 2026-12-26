//! Surface identities, focus stamps and the events that a wait returns.

use kosmo_types::{Epoch, FocusGen, KeyEvent, MonoTime};

use crate::surface::{PixelSize, PlatformCaps};

/// The identity of a surface. A backend gives each surface that it creates
/// an identity that no other surface of the backend has had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId(u32);

impl SurfaceId {
    /// The surface `value`.
    pub const fn new(value: u32) -> SurfaceId {
        SurfaceId(value)
    }

    /// The surface as a number.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The focus stamp that travels beside a key event and a focus change: the
/// epoch of the display server and the focus generation of the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    /// The epoch.
    pub epoch: Epoch,
    /// The focus generation.
    pub generation: FocusGen,
}

impl Stamp {
    /// The stamp of `epoch` and `generation`.
    pub const fn new(epoch: Epoch, generation: FocusGen) -> Stamp {
        Stamp { epoch, generation }
    }
}

/// Timing hint delivered with [`PlatformEvent::Frame`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameHint {
    /// Target presentation time on the framework clock.
    pub target_time: MonoTime,
    /// Nominal refresh interval in nanoseconds (`0` when unspecified).
    pub interval_ns: u64,
}

/// Outcome reported in [`PlatformEvent::PresentationFeedback`].
///
/// The host and device share this portable shape without hardware-specific
/// scan-out fields.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresentationOutcome {
    /// The committed frame was presented at `time`.
    Presented {
        /// Presentation time on the framework clock.
        time: MonoTime,
    },
    /// The committed frame was superseded or dropped before presentation.
    Discarded,
}

/// An event that [`EventSource::wait`](crate::EventSource::wait) returns.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformEvent {
    /// A delivered key event for a surface, with its focus stamp.
    Key {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
        /// The key event.
        event: KeyEvent,
    },
    /// The surface gained focus with this stamp.
    FocusIn {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
    },
    /// The surface lost the focus that it gained with this stamp, or the
    /// backend lost events and no longer knows that the surface has it.
    FocusOut {
        /// The surface.
        surface: SurfaceId,
        /// The focus stamp.
        stamp: Stamp,
    },
    /// The surface has this size in pixels.
    Configure {
        /// The surface.
        surface: SurfaceId,
        /// Its size.
        size: PixelSize,
    },
    /// The buffer that the surface presented last is given back, so
    /// [`Presenter::buffer`](crate::Presenter::buffer) hands it out again.
    Released {
        /// The surface.
        surface: SurfaceId,
    },
    /// The backend is ready for the next frame on `surface`.
    Frame {
        /// The surface.
        surface: SurfaceId,
        /// Timing hint for the frame.
        hint: FrameHint,
    },
    /// Feedback for a completed or discarded presentation of `surface`.
    PresentationFeedback {
        /// The surface.
        surface: SurfaceId,
        /// The number of the commit, which the backend counts for each surface
        /// on its own: the first successful
        /// [`Presenter::present`](crate::Presenter::present) of a surface is
        /// 1, and each later one is 1 more, with no number left out. A
        /// `present` that returns an error takes no number. A `Discarded` with
        /// 0 is about no one commit: the backend lost events and does not know
        /// what the surface shows, so the caller draws it whole again.
        commit_seq: u64,
        /// Whether the frame was presented or discarded.
        outcome: PresentationOutcome,
    },
    /// An auxiliary surface was closed by the platform or its parent.
    SurfaceClosed {
        /// The closed surface.
        surface: SurfaceId,
    },
    /// A surface was lost after a display server restart or reconnection under
    /// `new_epoch`; the caller must destroy the stale handle, recreate the
    /// surface and redraw a full frame.
    SurfaceLost {
        /// The lost surface.
        surface: SurfaceId,
        /// The epoch of the new display server instance.
        new_epoch: Epoch,
    },
    /// The backend's capabilities (accepted pixel formats or output size)
    /// changed.
    CapsChanged {
        /// The updated capabilities.
        caps: PlatformCaps,
    },
}

/// How a wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WaitEnd {
    /// It returned at least one event.
    Events,
    /// It returned no event, and the deadline is not later than the clock.
    Deadline,
    /// It returned no event and has nothing to wait for: the deadline is
    /// later than the clock, or there is none. Only a backend that never
    /// blocks returns it.
    Idle,
}
