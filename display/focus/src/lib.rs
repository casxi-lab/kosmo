//! Focus routing of kosmo's display server, one of the pure cores of its
//! trusted core: which view holds focus, the focus generation, the keys
//! the holder has pressed, the foreground session, the reserved key table
//! and the server's part of the stop key's short press.
//!
//! The window policy decides where focus goes; the focus core carries out
//! its decisions under the rules of generations and releases and rejects
//! the ones that break them, leaving its state unchanged. The outer layer
//! of the server registers sessions and views as clients set them up,
//! turns each fact, decision, request, key event and device record into an
//! [`Input`], passes it to [`Focus::step`], sends the outputs that come
//! back and counts the rejections, the dropped key events and the presses
//! of the stop key without a foreground session. Other modules read the
//! core only through queries of `&self`.
//!
//! - Focus: one view holds focus, or none. The holder changes only for a
//!   decision of the window policy, a request or privileged shell transfer
//!   that carries the current generation, or the disappearance of the
//!   holder's view or session (when a focused popup view is destroyed and
//!   an ancestor survives below `u64::MAX`, focus returns to the nearest
//!   surviving ancestor in the same step).
//! - Generation: each change of holder adds 1 to the [`FocusGen`]; every
//!   `Enter`, `Leave` and key that the core gives carries the
//!   [`Epoch`] and the generation as a [`Stamp`]. The generation never
//!   wraps: only the holder's disappearance may take it to `u64::MAX`.
//! - Releases: when focus leaves a view, the view gets a synthetic release
//!   for each key it has pressed and then `Leave`, before the new holder
//!   gets `Enter`; a key pressed before a change never reaches the new
//!   holder.
//! - Reserved keys: the reserved key table, given when the core is built
//!   and never changed by any input, lists the stop key and other system
//!   keys by their physical usage. Their device records are looked up
//!   before the key map engine and never reach a client: the press of a
//!   stop key gives a [`StopDecision`] for the foreground session at once,
//!   with no timing, and the records of other system keys give global key
//!   reports for the window policy.
//! - Keys: sessions and views have keys of this crate's own types, which
//!   the outer layer allocates and which only grow, as [`ViewKey`] and
//!   [`SessionKey`] describe.
//!
//! [`Focus`] lists every rule with the checks of each input.
//!
//! The crate is pure core: `no_std` with `alloc`, without unsafe code,
//! without interior mutability and depending only on `kosmo-types`. It
//! reads no clock, sets no timer, takes no random numbers, uses no
//! floating point and only ordered collections, so the same inputs always
//! give the same outcomes and the same state. Its collections and the
//! outputs of each step are bounded by the reserved key table and the
//! [`Limits`] that the core is built with, and no input makes it panic.
//!
//! [`FocusGen`]: kosmo_types::FocusGen
//! [`Epoch`]: kosmo_types::Epoch

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod focus;
mod keys;
mod reserved;
mod step;

pub use focus::{ConfigError, Focus, Limits, MAX_POPUP_DEPTH};
pub use keys::{SessionKey, ViewKey};
pub use reserved::{ReservedKey, ReservedKind};
pub use step::{DropReason, Input, Outcome, Output, Rejection, Stamp, StopDecision, StopScope};
