//! The clipboard mediation state machine, its step transitions and its
//! read-only metadata queries.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use kosmo_types::Epoch;

use crate::keys::{InputSerial, SessionKey, SnapshotVersion};
use crate::limits::{ConfigError, Limits};
use crate::step::{ClearReason, DenyReason, Input, Outcome, Output};
use crate::types::{TypeTag, TypeTagError};

/// An eagerly sealed, immutable clipboard snapshot stored inside
/// [`Clipboard`].
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SealedSnapshot {
    version: SnapshotVersion,
    /// Live provider session currently charged for this snapshot's bytes, or
    /// `None` if the provider exited after sealing the snapshot.
    provider: Option<SessionKey>,
    types: Vec<TypeTag>,
    payload: Vec<u8>,
}

impl fmt::Debug for SealedSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedSnapshot")
            .field("version", &self.version)
            .field("provider", &self.provider)
            .field("types", &self.types)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// Read-only metadata view of the currently sealed clipboard snapshot.
///
/// Raw payload bytes are deliberately omitted from `SnapshotMeta` and `&self`
/// queries. Because [`Clipboard`] is `Clone` and [`Clipboard::step`] trusts
/// caller-supplied focus and serial fields, untrusted modules must receive
/// only `SnapshotMeta` values and never a reference to [`Clipboard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotMeta<'a> {
    /// The monotonic version tag assigned when this snapshot was sealed.
    pub version: SnapshotVersion,
    /// The live provider session charged for this snapshot, or `None` if the
    /// provider has exited.
    pub provider: Option<SessionKey>,
    /// The validated media type tags offered by this snapshot.
    pub types: &'a [TypeTag],
    /// The sealed payload length in bytes.
    pub byte_len: usize,
}

/// The clipboard mediation pure core of kosmo's display server.
///
/// The core implements eager immutable snapshot sealing on copy:
///
/// - `SetSnapshot` and `ReadSnapshot` succeed only for the currently focused
///   session carrying an input serial at or above `min_fresh_serial`.
/// - On copy, the bounded typed payload is sealed immediately into an
///   immutable snapshot and assigned a strictly increasing [`SnapshotVersion`]
///   (never wrapping past `u64::MAX`).
/// - On paste, `ReadSnapshot` delivers a copy of the sealed snapshot
///   synchronously without calling back into the provider.
/// - `ProviderExit` refunds the exiting provider's byte quota and drops its
///   pending reads while preserving the sealed snapshot (with
///   `provider = None`) for legitimate reads by other focused clients.
/// - `ProviderRevoke` allows only the live owning provider to clear its
///   snapshot and receive a quota refund.
/// - `RestrictedModeChanged` clears the snapshot and all pending reads (and
///   refunds any live provider's quota) on every entry or exit transition,
///   while ignoring idempotent repeated notifications of the same state.
///
/// State changes only through [`step`](Clipboard::step). Every input is
/// validated completely before any state mutation so denied steps leave the
/// core unchanged (`after == before`). Because `Clipboard` derives `Clone`,
/// `Eq` and `Ord` and keeps no historical counters, state equality and
/// bounded exhaustive exploration stay exact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Clipboard {
    epoch: Epoch,
    limits: Limits,
    version: SnapshotVersion,
    restricted_mode: bool,
    snapshot: Option<SealedSnapshot>,
    /// Per-session in-flight outer-layer read counts. Every stored value is at
    /// least `1`, and the sum of all values never exceeds
    /// `limits.max_pending_reads`.
    pending_reads_by_session: BTreeMap<SessionKey, usize>,
}

impl Clipboard {
    /// Constructs an empty clipboard core for server instance `epoch` with
    /// initial version `0` and capacity bounds `limits`.
    ///
    /// Fails with [`ConfigError::ZeroEpoch`] when `epoch.get() == 0`, or with
    /// the corresponding [`ConfigError`] when any bound is `0` or exceeds its
    /// hard ceiling.
    pub fn new(epoch: Epoch, limits: Limits) -> Result<Clipboard, ConfigError> {
        Self::with_initial_version(epoch, SnapshotVersion::new(0), limits)
    }

    /// Constructs an empty clipboard core starting at `initial_version`.
    ///
    /// # Security
    ///
    /// Production servers must use [`Clipboard::new`] (starting at version
    /// `0`). Supplying `SnapshotVersion::new(u64::MAX)` produces a core that
    /// permanently denies every `SetSnapshot` with
    /// [`DenyReason::VersionExhausted`], and restarting at an arbitrary
    /// version can cause stale `expected_version` values to match across
    /// reconstructed cores. This constructor exists solely for tests and
    /// bounded exhaustive exploration near `u64::MAX`.
    #[doc(hidden)]
    pub fn with_initial_version(
        epoch: Epoch,
        initial_version: SnapshotVersion,
        limits: Limits,
    ) -> Result<Clipboard, ConfigError> {
        if epoch.get() == 0 {
            return Err(ConfigError::ZeroEpoch);
        }
        limits.validate()?;
        Ok(Clipboard {
            epoch,
            limits,
            version: initial_version,
            restricted_mode: false,
            snapshot: None,
            pending_reads_by_session: BTreeMap::new(),
        })
    }

    /// Returns the server instance epoch fixed at construction.
    pub const fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Returns the capacity bounds fixed at construction.
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Returns the latest monotonically assigned snapshot version (`0` before
    /// any snapshot has been stored in a default core).
    pub const fn version(&self) -> SnapshotVersion {
        self.version
    }

    /// Returns whether the core is currently in restricted mode.
    pub const fn is_restricted(&self) -> bool {
        self.restricted_mode
    }

    /// Returns whether a sealed snapshot is currently stored.
    pub const fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }

    /// Returns read-only metadata for the currently sealed snapshot, if any.
    ///
    /// Raw payload bytes are omitted; untrusted modules should receive only
    /// this `SnapshotMeta` value (never `&Clipboard`), and metadata must only
    /// be exposed to the currently focused session.
    pub fn snapshot_meta(&self) -> Option<SnapshotMeta<'_>> {
        self.snapshot.as_ref().map(|snap| SnapshotMeta {
            version: snap.version,
            provider: snap.provider,
            types: &snap.types,
            byte_len: snap.payload.len(),
        })
    }

    /// Returns the clipboard payload bytes currently charged to `session`.
    pub fn provider_quota_used(&self, session: SessionKey) -> usize {
        match &self.snapshot {
            Some(snap) if snap.provider == Some(session) => snap.payload.len(),
            _ => 0,
        }
    }

    /// Returns the total clipboard payload bytes currently charged to any live
    /// provider session.
    pub fn total_quota_used(&self) -> usize {
        match &self.snapshot {
            Some(snap) if snap.provider.is_some() => snap.payload.len(),
            _ => 0,
        }
    }

    /// Returns the total number of in-flight pending reads across all sessions.
    pub fn pending_reads(&self) -> usize {
        self.pending_reads_by_session
            .values()
            .fold(0_usize, |acc, &count| acc.saturating_add(count))
    }

    /// Returns the number of in-flight pending reads tracked for `session`.
    pub fn pending_reads_for(&self, session: SessionKey) -> usize {
        self.pending_reads_by_session
            .get(&session)
            .copied()
            .unwrap_or(0)
    }

    /// Iterates over `(session, count)` pairs with active pending reads in
    /// ascending [`SessionKey`] order.
    pub fn pending_read_sessions(&self) -> impl Iterator<Item = (SessionKey, usize)> + '_ {
        self.pending_reads_by_session
            .iter()
            .map(|(&session, &count)| (session, count))
    }

    /// Executes one deterministic state-machine transition for `input`.
    pub fn step(&mut self, input: Input) -> Outcome {
        match input {
            Input::SetSnapshot {
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                types,
                payload,
            } => self.step_set_snapshot(
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                types,
                payload,
            ),
            Input::ReadSnapshot {
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                wanted_type,
                expected_version,
            } => self.step_read_snapshot(
                session,
                focused_session,
                input_serial,
                min_fresh_serial,
                &wanted_type,
                expected_version,
            ),
            Input::CompleteRead { session } => self.step_complete_read(session),
            Input::ProviderExit { session } => self.step_provider_exit(session),
            Input::ProviderRevoke { session } => self.step_provider_revoke(session),
            Input::RestrictedModeChanged { entered } => self.step_restricted_mode_changed(entered),
        }
    }

    fn step_set_snapshot(
        &mut self,
        session: SessionKey,
        focused_session: Option<SessionKey>,
        input_serial: InputSerial,
        min_fresh_serial: InputSerial,
        types: Vec<String>,
        payload: Vec<u8>,
    ) -> Outcome {
        if focused_session != Some(session) {
            return deny(session, DenyReason::NotFocused);
        }
        if input_serial < min_fresh_serial {
            return deny(session, DenyReason::StaleInputSerial);
        }
        if payload.len() > self.limits.max_payload_bytes {
            return deny(session, DenyReason::PayloadTooLarge);
        }
        if types.is_empty() {
            return deny(session, DenyReason::EmptyTypes);
        }
        if types.len() > self.limits.max_types {
            return deny(session, DenyReason::TooManyTypes);
        }

        let mut validated_types = Vec::with_capacity(types.len());
        let mut seen_tags = BTreeSet::new();
        for raw in &types {
            let tag = match TypeTag::parse_bounded(raw, self.limits.max_type_len) {
                Ok(tag) => tag,
                Err(TypeTagError::TooLong) => return deny(session, DenyReason::TypeTagTooLong),
                Err(TypeTagError::Invalid) => return deny(session, DenyReason::InvalidTypeTag),
            };
            if !seen_tags.insert(raw.as_str()) {
                return deny(session, DenyReason::DuplicateTypeTag);
            }
            validated_types.push(tag);
        }

        let new_bytes = payload.len();
        if new_bytes > self.limits.provider_quota_bytes {
            return deny(session, DenyReason::QuotaExceeded);
        }

        let Some(next_version_raw) = self.version.get().checked_add(1) else {
            return deny(session, DenyReason::VersionExhausted);
        };
        let next_version = SnapshotVersion::new(next_version_raw);

        let mut outputs = Vec::with_capacity(3);
        if let Some(old_snap) = self.snapshot.take()
            && let Some(old_provider) = old_snap.provider
            && !old_snap.payload.is_empty()
        {
            outputs.push(Output::QuotaDelta {
                session: old_provider,
                delta_bytes: neg_bytes(old_snap.payload.len()),
            });
        }

        if new_bytes > 0 {
            outputs.push(Output::QuotaDelta {
                session,
                delta_bytes: pos_bytes(new_bytes),
            });
        }

        self.version = next_version;
        self.snapshot = Some(SealedSnapshot {
            version: next_version,
            provider: Some(session),
            types: validated_types,
            payload,
        });

        outputs.push(Output::SnapshotStored {
            version: next_version,
            charged_bytes: u64::try_from(new_bytes).unwrap_or(u64::MAX),
        });
        Outcome::Accepted(outputs)
    }

    fn step_read_snapshot(
        &mut self,
        session: SessionKey,
        focused_session: Option<SessionKey>,
        input_serial: InputSerial,
        min_fresh_serial: InputSerial,
        wanted_type: &str,
        expected_version: Option<SnapshotVersion>,
    ) -> Outcome {
        if focused_session != Some(session) {
            return deny(session, DenyReason::NotFocused);
        }
        if input_serial < min_fresh_serial {
            return deny(session, DenyReason::StaleInputSerial);
        }
        let wanted_tag = match TypeTag::parse_bounded(wanted_type, self.limits.max_type_len) {
            Ok(tag) => tag,
            Err(TypeTagError::TooLong) => return deny(session, DenyReason::TypeTagTooLong),
            Err(TypeTagError::Invalid) => return deny(session, DenyReason::InvalidTypeTag),
        };
        if self.pending_reads() >= self.limits.max_pending_reads {
            return deny(session, DenyReason::PendingReadsExceeded);
        }
        let Some(snapshot) = &self.snapshot else {
            return deny(session, DenyReason::Empty);
        };
        if let Some(expected) = expected_version
            && expected != snapshot.version
        {
            return deny(session, DenyReason::VersionMismatch);
        }
        if !snapshot.types.contains(&wanted_tag) {
            return deny(session, DenyReason::TypeNotOffered);
        }

        let next_for_session = self.pending_reads_for(session).saturating_add(1);
        let delivered = Output::SnapshotDelivered {
            session,
            type_tag: wanted_tag,
            version: snapshot.version,
            payload: snapshot.payload.clone(),
        };
        self.pending_reads_by_session
            .insert(session, next_for_session);

        Outcome::Accepted(alloc::vec![delivered])
    }

    fn step_complete_read(&mut self, session: SessionKey) -> Outcome {
        let Some(&count) = self.pending_reads_by_session.get(&session) else {
            return deny(session, DenyReason::NoPendingRead);
        };
        if count <= 1 {
            self.pending_reads_by_session.remove(&session);
        } else {
            self.pending_reads_by_session.insert(session, count - 1);
        }
        Outcome::Accepted(Vec::new())
    }

    fn step_provider_exit(&mut self, session: SessionKey) -> Outcome {
        self.pending_reads_by_session.remove(&session);

        let mut outputs = Vec::new();
        if let Some(snapshot) = &mut self.snapshot
            && snapshot.provider == Some(session)
        {
            snapshot.provider = None;
            if !snapshot.payload.is_empty() {
                outputs.push(Output::QuotaDelta {
                    session,
                    delta_bytes: neg_bytes(snapshot.payload.len()),
                });
            }
        }
        Outcome::Accepted(outputs)
    }

    fn step_provider_revoke(&mut self, session: SessionKey) -> Outcome {
        let old_bytes = match &self.snapshot {
            Some(snapshot) if snapshot.provider == Some(session) => snapshot.payload.len(),
            _ => return deny(session, DenyReason::NotProvider),
        };
        self.snapshot = None;

        let mut outputs = Vec::with_capacity(2);
        if old_bytes > 0 {
            outputs.push(Output::QuotaDelta {
                session,
                delta_bytes: neg_bytes(old_bytes),
            });
        }
        outputs.push(Output::Cleared {
            reason: ClearReason::ProviderRevoked,
        });
        Outcome::Accepted(outputs)
    }

    fn step_restricted_mode_changed(&mut self, entered: bool) -> Outcome {
        if self.restricted_mode == entered {
            return Outcome::Accepted(Vec::new());
        }
        self.restricted_mode = entered;
        self.pending_reads_by_session.clear();

        let mut outputs = Vec::with_capacity(2);
        if let Some(cleared) = self.snapshot.take()
            && let Some(provider) = cleared.provider
            && !cleared.payload.is_empty()
        {
            outputs.push(Output::QuotaDelta {
                session: provider,
                delta_bytes: neg_bytes(cleared.payload.len()),
            });
        }
        let reason = if entered {
            ClearReason::RestrictedModeEntered
        } else {
            ClearReason::RestrictedModeExited
        };
        outputs.push(Output::Cleared { reason });
        Outcome::Accepted(outputs)
    }
}

fn deny(session: SessionKey, reason: DenyReason) -> Outcome {
    Outcome::Denied {
        session: Some(session),
        reason,
    }
}

fn pos_bytes(bytes: usize) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

fn neg_bytes(bytes: usize) -> i64 {
    pos_bytes(bytes).checked_neg().unwrap_or(i64::MIN)
}
