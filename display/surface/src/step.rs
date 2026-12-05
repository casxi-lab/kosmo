//! The values of a step of the surface core: its inputs, its outputs
//! and the outcome that tells accepted steps apart from rejections.

use alloc::vec::Vec;

use kosmo_types::{BufferDesc, Damage};

use crate::keys::{BufferKey, SessionKey, SurfaceKey, ViewKey};
use crate::limits::{QuotaKind, SessionQuotas};

/// One input of [`Surfaces::step`](crate::Surfaces::step).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Damage is an inline fixed-size Copy type and keeping Input Copy avoids heap allocation per step"
)]
pub enum Input {
    /// Registers an open client session with optional per-session quotas.
    CreateSession {
        /// The new session's key, strictly greater than every session key
        /// registered before.
        session: SessionKey,
        /// Optional per-session quotas; `None` uses `Limits::default_quotas`.
        quotas: Option<SessionQuotas>,
    },
    /// Registers a client buffer in `session`, starting in `Writable`.
    CreateBuffer {
        /// The owning session.
        session: SessionKey,
        /// The new buffer's key, strictly greater than every buffer key
        /// registered before.
        buffer: BufferKey,
        /// The validated buffer description.
        desc: BufferDesc,
    },
    /// Creates a surface in `session`, starting in `NoRole`.
    CreateSurface {
        /// The owning session.
        session: SessionKey,
        /// The new surface's key, strictly greater than every surface key
        /// registered before.
        surface: SurfaceKey,
    },
    /// Attaches an application view of logical size `width` by `height`
    /// to a `NoRole` surface, charging `width * height * 4` private copy
    /// bytes against the session's `buffer_bytes` quota.
    AttachAppView {
        /// The owning session.
        session: SessionKey,
        /// The surface receiving the role.
        surface: SurfaceKey,
        /// The new view's key, strictly greater than every view key
        /// registered before.
        view: ViewKey,
        /// Logical view width in pixels.
        width: u32,
        /// Logical view height in pixels.
        height: u32,
    },
    /// Commits `buffer` with `damage` and commit sequence `seq` to
    /// `surface`. If `surface` already holds a pending unread `Committed`
    /// buffer, that buffer is superseded, released unread and its damage
    /// merged into this commit.
    Commit {
        /// The owning session.
        session: SessionKey,
        /// The target surface, which must hold an `AppView` role.
        surface: SurfaceKey,
        /// Strictly increasing commit sequence number (starting at 1).
        seq: u64,
        /// The `Writable` buffer of `session` being committed.
        buffer: BufferKey,
        /// Damage region matching `buffer`'s description.
        damage: Damage,
    },
    /// Latches `surface`'s pending `Committed` buffer for copying into its
    /// view's private copy, transitioning the buffer to `Reading`.
    Latch {
        /// The surface to latch.
        surface: SurfaceKey,
    },
    /// Completes the in-flight `Reading` copy of `buffer`, returning it to
    /// `Writable` and emitting `CopyCompleted` and `Released`.
    CompleteCopy {
        /// The buffer whose copy finished.
        buffer: BufferKey,
    },
    /// Reports that reading `buffer` failed during `Reading`, emitting
    /// `BufferFault` (code `72`) and closing its entire session.
    FailCopy {
        /// The buffer whose copy failed.
        buffer: BufferKey,
    },
    /// Detaches the application view of `surface`, transitioning it
    /// permanently to `RoleLost`, refunding its private copy bytes,
    /// releasing any pending unread `Committed` buffer, and invalidating
    /// the target view of any in-flight `Reading` buffer.
    DetachAppView {
        /// The owning session.
        session: SessionKey,
        /// The surface whose view is detached.
        surface: SurfaceKey,
    },
    /// Destroys a `Writable` buffer of `session`, refunding its buffer
    /// count and byte quota.
    DestroyBuffer {
        /// The owning session.
        session: SessionKey,
        /// The buffer to destroy.
        buffer: BufferKey,
    },
    /// Destroys `surface` in any role. If an `AppView` is attached, it
    /// refunds its private copy bytes and releases any pending `Committed`
    /// buffer unread; any in-flight `Reading` buffer remains tracked until
    /// `CompleteCopy` or `FailCopy`, with its view marked invalid.
    DestroySurface {
        /// The owning session.
        session: SessionKey,
        /// The surface to destroy.
        surface: SurfaceKey,
    },
    /// Closes `session` and clears all its surfaces, buffers, views and
    /// pending/reading obligations with no further `Released` outputs.
    CloseSession {
        /// The session to close.
        session: SessionKey,
    },
}

/// One output emitted by an accepted [`Surfaces::step`](crate::Surfaces::step).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// A buffer is returned to `Writable` and released back to its
    /// session, either after a copy finished or unread after being
    /// superseded, detached or having its surface destroyed.
    Released {
        /// The session owning the buffer.
        session: SessionKey,
        /// The released buffer.
        buffer: BufferKey,
        /// The commit sequence number of the released commit.
        seq: u64,
    },
    /// A latched buffer is ready to be copied into its view's private
    /// copy.
    CopyTask {
        /// The session owning the surface and buffer.
        session: SessionKey,
        /// The latched surface.
        surface: SurfaceKey,
        /// The application view that owns the private copy target.
        view: ViewKey,
        /// The `Reading` client buffer to copy from.
        buffer: BufferKey,
        /// The description of `buffer`.
        desc: BufferDesc,
        /// The merged damage region to copy.
        damage: Damage,
    },
    /// A `Reading` copy finished. `view` is `None` if the view was
    /// detached or the surface was destroyed while the copy was in flight,
    /// telling the compositor not to compose the result.
    CopyCompleted {
        /// The session owning the buffer.
        session: SessionKey,
        /// The surface that latched the buffer.
        surface: SurfaceKey,
        /// The still-attached view to compose, or `None` if invalidated.
        view: Option<ViewKey>,
        /// The buffer that was copied.
        buffer: BufferKey,
        /// The damage that was copied.
        damage: Damage,
    },
    /// Reading a `Reading` buffer failed; the owning session has been
    /// closed with fault code `72`.
    BufferFault {
        /// The violating session that was closed.
        session: SessionKey,
        /// The buffer whose copy failed.
        buffer: BufferKey,
        /// Protocol violation code (`72`).
        code: u16,
    },
}

/// What [`Surfaces::step`](crate::Surfaces::step) did with an input.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The input was carried out, giving these outputs in order.
    Accepted(Vec<Output>),
    /// The input was rejected for the reason given, leaving the core
    /// unchanged.
    Rejected(Rejection),
}

/// Why [`Surfaces::step`](crate::Surfaces::step) rejected an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rejection {
    /// A session key is not greater than every session key registered
    /// before.
    SessionKeyNotGreater,
    /// The core already holds as many open sessions as `Limits::sessions`.
    SessionsFull,
    /// Custom per-session quotas contained a zero limit.
    InvalidQuotas,
    /// Custom per-session quotas exceeded `Limits::max_quotas`.
    QuotaExceedsCeiling,
    /// A buffer key is not greater than every buffer key registered before.
    BufferKeyNotGreater,
    /// A surface key is not greater than every surface key registered
    /// before.
    SurfaceKeyNotGreater,
    /// A view key is not greater than every view key registered before.
    ViewKeyNotGreater,
    /// The session is not open: it was never created or has closed.
    UnknownSession,
    /// The surface is not registered: it was never created, was destroyed,
    /// or its session closed.
    UnknownSurface,
    /// The buffer is not registered: it was never created, was destroyed,
    /// or its session closed.
    UnknownBuffer,
    /// The surface or buffer belongs to another open session.
    WrongSession,
    /// The operation would exceed a per-session quota.
    QuotaExceeded(QuotaKind),
    /// The surface already has an attached `AppView`.
    SurfaceAlreadyHasRole,
    /// The surface's role has expired (`RoleLost`) and cannot attach a
    /// role or accept commits.
    SurfaceRoleLost,
    /// The surface has no role (`NoRole`).
    SurfaceHasNoRole,
    /// The logical view width or height failed buffer description bounds.
    InvalidViewSize,
    /// The commit sequence number is not strictly greater than the
    /// surface's previous commit sequence (or is 0 on the first commit).
    SeqNotGreater,
    /// The buffer is not in `Writable` state (it is `Committed` or
    /// `Reading`).
    BufferNotWritable,
    /// The commit's `Damage` dimensions or clipped rectangles do not match
    /// the buffer's `BufferDesc`.
    DamageMismatch,
    /// The surface already has a `Reading` buffer in flight and cannot
    /// latch another yet.
    CopyInFlight,
    /// The surface has no pending `Committed` buffer to latch.
    NoPendingCommit,
    /// The buffer is not in `Reading` state.
    BufferNotReading,
}
