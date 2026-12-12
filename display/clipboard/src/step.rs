//! Step inputs, outputs, clear reasons and denial outcomes of
//! [`Clipboard`](crate::Clipboard).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::keys::{InputSerial, SessionKey, SnapshotVersion};
use crate::types::TypeTag;

/// Formats a payload slice as `<N bytes>` so `Debug` output never prints raw
/// clipboard secrets into logs or assertion messages.
struct RedactedPayload<'a>(&'a [u8]);

impl fmt::Debug for RedactedPayload<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

/// One input to [`Clipboard::step`](crate::Clipboard::step).
///
/// All inputs are plain values supplied by the outer display server or tests.
/// The core holds no callbacks, no trait objects and no clock. `Debug`
/// formatting redacts raw payload bytes.
#[derive(Clone, PartialEq, Eq)]
pub enum Input {
    /// Copies a bounded, typed payload into the clipboard as an eagerly sealed
    /// immutable snapshot.
    ///
    /// Succeeds only when `focused_session == Some(session)`,
    /// `input_serial >= min_fresh_serial`, all payload/type/quota bounds hold
    /// and the monotonic version counter has not reached `u64::MAX`. Focus and
    /// fresh-serial gates are checked first so unfocused or stale callers
    /// cannot probe capacity or version state.
    SetSnapshot {
        /// The requesting client session.
        session: SessionKey,
        /// The session that currently holds input focus, if any.
        focused_session: Option<SessionKey>,
        /// The input serial carried by the client request.
        input_serial: InputSerial,
        /// The minimum input serial currently accepted as fresh.
        min_fresh_serial: InputSerial,
        /// The non-empty list of distinct offered media type tags.
        types: Vec<String>,
        /// The payload bytes to seal eagerly into the immutable snapshot.
        payload: Vec<u8>,
    },
    /// Reads the current sealed snapshot for `wanted_type`.
    ///
    /// Succeeds only when `focused_session == Some(session)`,
    /// `input_serial >= min_fresh_serial`, `wanted_type` is valid and offered
    /// by the current snapshot, `expected_version` (if given) matches the
    /// current snapshot version, and total pending reads are below
    /// `Limits::max_pending_reads`. Checks execute in exact order:
    /// `NotFocused`, `StaleInputSerial`, `TypeTagTooLong`/`InvalidTypeTag`,
    /// `PendingReadsExceeded`, `Empty`, `VersionMismatch`, `TypeNotOffered`.
    /// Focus and fresh-serial gates come first so unfocused or stale callers
    /// cannot probe clipboard contents, offered types, versions or
    /// backpressure state.
    ReadSnapshot {
        /// The requesting client session.
        session: SessionKey,
        /// The session that currently holds input focus, if any.
        focused_session: Option<SessionKey>,
        /// The input serial carried by the client request.
        input_serial: InputSerial,
        /// The minimum input serial currently accepted as fresh.
        min_fresh_serial: InputSerial,
        /// The requested media type tag.
        wanted_type: String,
        /// Optional snapshot version expected by the caller.
        expected_version: Option<SnapshotVersion>,
    },
    /// Reports that the outer server finished (or failed/abandoned) delivering
    /// one pending `SnapshotDelivered` reply to `session`, freeing one
    /// pending-read slot.
    ///
    /// The outer server must emit `CompleteRead` exactly once for every
    /// `SnapshotDelivered` (enforcing a delivery timeout so a stalled reader
    /// cannot exhaust `Limits::max_pending_reads`), and must never emit
    /// `CompleteRead` for a delivery issued prior to a
    /// `Cleared(RestrictedModeEntered | RestrictedModeExited)` or prior to
    /// that session's `ProviderExit`.
    CompleteRead {
        /// The session whose in-flight read completed.
        session: SessionKey,
    },
    /// Reports that `session` disconnected or exited.
    ///
    /// Any pending reads belonging to `session` are dropped. If `session`
    /// currently owns the sealed snapshot, its quota charge is refunded and
    /// the snapshot becomes detached (`provider = None`), remaining readable
    /// by future focused clients until overwritten, revoked or cleared.
    ProviderExit {
        /// The exiting session.
        session: SessionKey,
    },
    /// Explicitly revokes and clears the current sealed snapshot on behalf of
    /// its live owning provider session.
    ///
    /// Any session other than the current live owner receives
    /// [`DenyReason::NotProvider`] whether the clipboard is empty, detached or
    /// owned by another session, so unfocused callers cannot probe clipboard
    /// occupancy via revocation.
    ProviderRevoke {
        /// The session asking to revoke its own snapshot.
        session: SessionKey,
    },
    /// Reports the current restricted-mode state from the policy service.
    ///
    /// Transitions (`false -> true` and `true -> false`) unconditionally clear
    /// the current snapshot and all pending reads, refunding any live
    /// provider's quota. Repeated notifications carrying the same state are
    /// idempotent no-ops.
    RestrictedModeChanged {
        /// `true` when restricted mode is entered, `false` when exited.
        entered: bool,
    },
}

/// Why the clipboard was cleared by [`Output::Cleared`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClearReason {
    /// The live owning provider explicitly revoked its snapshot.
    ProviderRevoked,
    /// The system transitioned into restricted mode.
    RestrictedModeEntered,
    /// The system transitioned out of restricted mode.
    RestrictedModeExited,
}

/// One output emitted by an accepted [`Clipboard::step`](crate::Clipboard::step).
///
/// `Debug` formatting redacts raw payload bytes.
#[derive(Clone, PartialEq, Eq)]
pub enum Output {
    /// A new immutable snapshot was sealed and stored at `version`, charging
    /// `charged_bytes` against its provider's quota.
    SnapshotStored {
        /// Monotonically increasing version tag assigned to the snapshot.
        version: SnapshotVersion,
        /// Sealed payload size in bytes.
        charged_bytes: u64,
    },
    /// A copy of the sealed immutable snapshot payload was delivered for the
    /// negotiated `type_tag`.
    SnapshotDelivered {
        /// The receiving client session.
        session: SessionKey,
        /// The negotiated media type tag present in the snapshot's type set.
        type_tag: TypeTag,
        /// The version tag of the delivered snapshot.
        version: SnapshotVersion,
        /// A copy of the sealed immutable payload bytes.
        payload: Vec<u8>,
    },
    /// A non-zero change in clipboard byte quota charged to `session`.
    ///
    /// Positive values charge bytes on storage; negative values refund bytes
    /// on overwrite, revocation, provider exit or restricted-mode clear.
    /// Refunds are always emitted before any new charge in the same step.
    QuotaDelta {
        /// The affected provider session.
        session: SessionKey,
        /// Signed byte delta (always non-zero).
        delta_bytes: i64,
    },
    /// The clipboard snapshot was cleared for `reason`.
    Cleared {
        /// Why the clipboard was cleared.
        reason: ClearReason,
    },
}

/// Why [`Clipboard::step`](crate::Clipboard::step) denied an input without
/// mutating state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DenyReason {
    /// The caller does not hold input focus (or no session holds focus).
    NotFocused,
    /// The caller's `input_serial` was strictly less than `min_fresh_serial`.
    StaleInputSerial,
    /// The payload exceeded `Limits::max_payload_bytes`.
    PayloadTooLarge,
    /// The offered type list in `SetSnapshot` was empty.
    EmptyTypes,
    /// The offered type list exceeded `Limits::max_types`.
    TooManyTypes,
    /// A type tag exceeded `Limits::max_type_len` bytes.
    TypeTagTooLong,
    /// A type tag was empty or contained whitespace, control or non-ASCII bytes.
    InvalidTypeTag,
    /// The offered type list contained duplicate type tags.
    DuplicateTypeTag,
    /// Storing the payload would exceed `Limits::provider_quota_bytes`.
    QuotaExceeded,
    /// The monotonic snapshot version counter already reached `u64::MAX`.
    VersionExhausted,
    /// Global concurrent pending reads reached `Limits::max_pending_reads`.
    PendingReadsExceeded,
    /// No snapshot is currently stored in the clipboard.
    Empty,
    /// `ReadSnapshot::expected_version` did not match the current snapshot.
    VersionMismatch,
    /// `ReadSnapshot::wanted_type` is not in the snapshot's offered type set.
    TypeNotOffered,
    /// `ProviderRevoke` was issued by a session that is not the live provider
    /// of the current snapshot (including after the provider exited).
    NotProvider,
    /// `CompleteRead` was issued for a session with zero pending reads.
    NoPendingRead,
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Input::SetSnapshot {
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                types,
                payload,
            } => f
                .debug_struct("SetSnapshot")
                .field("session", session)
                .field("focused_session", focused_session)
                .field("input_serial", input_serial)
                .field("min_fresh_serial", min_fresh_serial)
                .field("types", types)
                .field("payload", &RedactedPayload(payload))
                .finish(),
            Input::ReadSnapshot {
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                wanted_type,
                expected_version,
            } => f
                .debug_struct("ReadSnapshot")
                .field("session", session)
                .field("focused_session", focused_session)
                .field("input_serial", input_serial)
                .field("min_fresh_serial", min_fresh_serial)
                .field("wanted_type", wanted_type)
                .field("expected_version", expected_version)
                .finish(),
            Input::CompleteRead { session } => f
                .debug_struct("CompleteRead")
                .field("session", session)
                .finish(),
            Input::ProviderExit { session } => f
                .debug_struct("ProviderExit")
                .field("session", session)
                .finish(),
            Input::ProviderRevoke { session } => f
                .debug_struct("ProviderRevoke")
                .field("session", session)
                .finish(),
            Input::RestrictedModeChanged { entered } => f
                .debug_struct("RestrictedModeChanged")
                .field("entered", entered)
                .finish(),
        }
    }
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Output::SnapshotStored {
                version,
                charged_bytes,
            } => f
                .debug_struct("SnapshotStored")
                .field("version", version)
                .field("charged_bytes", charged_bytes)
                .finish(),
            Output::SnapshotDelivered {
                session,
                type_tag,
                version,
                payload,
            } => f
                .debug_struct("SnapshotDelivered")
                .field("session", session)
                .field("type_tag", type_tag)
                .field("version", version)
                .field("payload", &RedactedPayload(payload))
                .finish(),
            Output::QuotaDelta {
                session,
                delta_bytes,
            } => f
                .debug_struct("QuotaDelta")
                .field("session", session)
                .field("delta_bytes", delta_bytes)
                .finish(),
            Output::Cleared { reason } => {
                f.debug_struct("Cleared").field("reason", reason).finish()
            }
        }
    }
}

/// The result of [`Clipboard::step`](crate::Clipboard::step).
///
/// Denied inputs always leave the core state bit-for-bit unchanged.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The input was accepted and produced these outputs in deterministic order.
    Accepted(Vec<Output>),
    /// The input was denied for `reason`, leaving the core state unchanged.
    Denied {
        /// The session associated with the denied input, if any.
        session: Option<SessionKey>,
        /// Why the input was denied.
        reason: DenyReason,
    },
}
