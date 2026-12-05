//! Surface and buffer lifecycle of kosmo's display server, one of the
//! pure cores of its trusted core: client sessions, surfaces and their
//! application views, buffer states, damage merging, copy-on-latch
//! sealing and per-session quotas.
//!
//! Each surface begins without a role (`NoRole`), acquires at most one
//! application view (`AppView`) in its lifetime and moves permanently to
//! `RoleLost` when that view is detached, after which it can only be
//! destroyed. Each client buffer begins `Writable`, enters `Committed`
//! when a `Commit` places it in its surface's pending slot, moves to
//! `Reading` when a `Latch` hands it to the compositor for copying, and
//! returns to `Writable` with `Released` when the copy finishes or when
//! an unread commit is superseded, detached or destroyed.
//!
//! - Sealing by copy: `Latch` yields a [`Output::CopyTask`] with the
//!   surface's merged damage; [`copy_rows`] (or the outer transport)
//!   copies the damaged pixels into the view's private `Rgba8Premul`
//!   copy; [`Input::CompleteCopy`] returns the buffer to `Writable` with
//!   `Released`; and [`Input::FailCopy`] emits [`Output::BufferFault`]
//!   with code [`BUFFER_FAULT_CODE`] (`72`) and closes the session.
//! - Quotas: each session counts its live surfaces, live application
//!   views, live buffers and total buffer bytes, which include both live
//!   client buffers and the `width * height * 4` bytes of each live
//!   application view's private copy. Per-session overrides passed to
//!   `CreateSession` stay within the ceiling of [`Limits`].
//! - Keys: sessions, surfaces, buffers and views use this crate's own
//!   `u64` newtypes, allocated by the outer layer and strictly increasing
//!   within an epoch.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code,
//! interior mutability and depending only on `kosmo-types`. It reads no
//! clock, sets no timer, takes no random numbers, uses no floating point
//! and only ordered collections, keeps no counters of historical events,
//! and never panics.
//!
//! ```
//! use kosmo_surface::{
//!     BufferKey, Input, Limits, Outcome, Output, SessionKey, SurfaceKey, Surfaces, ViewKey,
//!     copy_rows,
//! };
//! use kosmo_types::{BufferDesc, Damage, PixelFormat};
//!
//! let mut core = Surfaces::new(Limits::DEFAULT).unwrap();
//! let (s, u, b, v) = (
//!     SessionKey::new(1),
//!     SurfaceKey::new(1),
//!     BufferKey::new(1),
//!     ViewKey::new(1),
//! );
//! let desc = BufferDesc::new(2, 2, 8, PixelFormat::Rgba8Premul).unwrap();
//! assert_eq!(
//!     core.step(Input::CreateSession { session: s, quotas: None }),
//!     Outcome::Accepted(vec![])
//! );
//! assert_eq!(
//!     core.step(Input::CreateSurface { session: s, surface: u }),
//!     Outcome::Accepted(vec![])
//! );
//! assert_eq!(
//!     core.step(Input::AttachAppView { session: s, surface: u, view: v, width: 2, height: 2 }),
//!     Outcome::Accepted(vec![])
//! );
//! assert_eq!(
//!     core.step(Input::CreateBuffer { session: s, buffer: b, desc }),
//!     Outcome::Accepted(vec![])
//! );
//!
//! let mut damage = Damage::new(desc);
//! damage.add(0, 0, 2, 2);
//! assert_eq!(
//!     core.step(Input::Commit { session: s, surface: u, seq: 1, buffer: b, damage }),
//!     Outcome::Accepted(vec![])
//! );
//! assert_eq!(
//!     core.step(Input::Latch { surface: u }),
//!     Outcome::Accepted(vec![Output::CopyTask {
//!         session: s,
//!         surface: u,
//!         view: v,
//!         buffer: b,
//!         desc,
//!         damage,
//!     }])
//! );
//!
//! let src = [0xAA_u8; 16];
//! let mut private_copy = [0_u8; 16];
//! copy_rows(desc, &src, &damage, desc, &mut private_copy).unwrap();
//! assert_eq!(private_copy, src);
//! assert_eq!(
//!     core.step(Input::CompleteCopy { buffer: b }),
//!     Outcome::Accepted(vec![
//!         Output::CopyCompleted { session: s, surface: u, view: Some(v), buffer: b, damage },
//!         Output::Released { session: s, buffer: b, seq: 1 },
//!     ])
//! );
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod copy;
mod keys;
mod limits;
mod step;
mod surface;

pub use copy::{CopyError, copy_rect_rows, copy_rows};
pub use keys::{BufferKey, SessionKey, SurfaceKey, ViewKey};
pub use limits::{
    BUFFER_FAULT_CODE, ConfigError, DEFAULT_MAX_BUFFER_BYTES_PER_SESSION,
    DEFAULT_MAX_BUFFERS_PER_SESSION, DEFAULT_MAX_SURFACES_PER_SESSION,
    DEFAULT_MAX_VIEWS_PER_SESSION, DEFAULT_RESERVED_EVENT_SLOTS, Limits, QuotaKind, SessionQuotas,
};
pub use step::{Input, Outcome, Output, Rejection};
pub use surface::{BufferInfo, BufferStatus, SessionUsage, SurfaceInfo, SurfaceRoleKind, Surfaces};
