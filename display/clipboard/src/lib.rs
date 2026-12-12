//! Clipboard mediation pure core of kosmo's display server: eager immutable
//! snapshots sealed on copy, focus and fresh-serial gating, type negotiation,
//! monotonic version tags, provider quota accounting, pending-read bounds and
//! restricted-mode boundary clearing.
//!
//! The outer display server turns client requests, session exits and policy
//! notifications into [`Input`] values, drives [`Clipboard::step`], applies
//! [`Output::QuotaDelta`] to per-session quotas in emitted order (refund
//! before charge) and forwards [`Output::SnapshotDelivered`] replies.
//!
//! Trust-boundary and confidentiality contract:
//!
//! - `&self` metadata queries never return raw payload bytes, and `Debug`
//!   formatting on [`Clipboard`], [`Input`] and [`Output`] redacts payload
//!   bytes (printing only lengths) so logs cannot leak clipboard secrets.
//! - Because [`Clipboard`] derives `Clone` (for deterministic state
//!   exploration) and [`Clipboard::step`] trusts caller-supplied focus and
//!   input-serial fields, any module holding `&Clipboard` or `&mut Clipboard`
//!   is inside the trusted computing base. Untrusted modules must receive
//!   only [`SnapshotMeta`] values, never a reference to [`Clipboard`].
//! - Metadata obtained from `&self` queries (version, offered type tags, byte
//!   length, provider identity and pending-read counts) must be disclosed only
//!   to the currently focused session (for example, announcing offered types
//!   upon focus gain) and never broadcast to unfocused background sessions.
//! - Populate `focused_session` and `min_fresh_serial` strictly from the
//!   trusted focus and input pipeline, never from client-supplied fields.
//! - Forward [`Input::ProviderExit`] whenever a client session disconnects.
//!   Forward [`Input::CompleteRead`] exactly once for every
//!   [`Output::SnapshotDelivered`] whether delivery completes, fails or is
//!   abandoned under a delivery timeout (so a stalled reader cannot starve
//!   the global pending-read cap), and never forward [`Input::CompleteRead`]
//!   for a delivery issued prior to a
//!   [`Output::Cleared`] (`RestrictedModeEntered` / `RestrictedModeExited`) or
//!   prior to that session's [`Input::ProviderExit`] (for example, by tagging
//!   outer-layer deliveries with a generation counter).
//! - Forward [`Input::RestrictedModeChanged`] directly from the trusted policy
//!   service regardless of shell health, and discard any outer-layer queued
//!   delivery buffers upon
//!   `Cleared(RestrictedModeEntered | RestrictedModeExited)`.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code, build
//! script, interior mutability or external dependencies. It depends only on
//! `kosmo-types` (for [`Epoch`](kosmo_types::Epoch)), reads no clock, uses no
//! randomness, no floating point and only ordered collections, keeps no
//! historical counters and never panics.
//!
//! ```
//! use kosmo_clipboard::{
//!     Clipboard, Input, InputSerial, Limits, Outcome, Output, SessionKey, SnapshotVersion,
//!     TypeTag,
//! };
//! use kosmo_types::Epoch;
//!
//! let mut core = Clipboard::new(Epoch::new(1), Limits::DEFAULT).unwrap();
//! let (s1, s2) = (SessionKey::new(1), SessionKey::new(2));
//!
//! let set = core.step(Input::SetSnapshot {
//!     session: s1,
//!     focused_session: Some(s1),
//!     input_serial: InputSerial::new(10),
//!     min_fresh_serial: InputSerial::new(10),
//!     types: vec!["text/plain".to_string()],
//!     payload: b"2*x".to_vec(),
//! });
//! assert_eq!(
//!     set,
//!     Outcome::Accepted(vec![
//!         Output::QuotaDelta { session: s1, delta_bytes: 3 },
//!         Output::SnapshotStored { version: SnapshotVersion::new(1), charged_bytes: 3 },
//!     ])
//! );
//!
//! let read = core.step(Input::ReadSnapshot {
//!     session: s2,
//!     focused_session: Some(s2),
//!     input_serial: InputSerial::new(11),
//!     min_fresh_serial: InputSerial::new(11),
//!     wanted_type: "text/plain".to_string(),
//!     expected_version: Some(SnapshotVersion::new(1)),
//! });
//! assert_eq!(
//!     read,
//!     Outcome::Accepted(vec![Output::SnapshotDelivered {
//!         session: s2,
//!         type_tag: TypeTag::parse("text/plain").unwrap(),
//!         version: SnapshotVersion::new(1),
//!         payload: b"2*x".to_vec(),
//!     }])
//! );
//! assert_eq!(core.pending_reads(), 1);
//! assert_eq!(
//!     core.step(Input::CompleteRead { session: s2 }),
//!     Outcome::Accepted(vec![])
//! );
//! assert_eq!(core.pending_reads(), 0);
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod clipboard;
mod keys;
mod limits;
mod step;
mod types;

pub use clipboard::{Clipboard, SnapshotMeta};
pub use keys::{InputSerial, SessionKey, SnapshotVersion};
pub use limits::{
    ConfigError, DEFAULT_MAX_PENDING_READS, DEFAULT_PROVIDER_QUOTA_BYTES, Limits,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES,
};
pub use step::{ClearReason, DenyReason, Input, Outcome, Output};
pub use types::{TypeTag, TypeTagError};
