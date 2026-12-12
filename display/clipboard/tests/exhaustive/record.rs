//! Canonical scope-level representation of outcomes and observable states for
//! bounded exhaustive exploration of `kosmo-clipboard`.
//!
//! Every token is written explicitly from the scope's names (never from Rust's
//! `Debug` representation) so the frozen TSV vectors stay stable and portable
//! for independent replay.

use std::fmt::Write as _;

use kosmo_clipboard::{ClearReason, Clipboard, DenyReason, Outcome, Output, SessionKey, TypeTag};

use crate::{CLIENTS, Checked, TYPE_TAGS};

/// A media type tag in the exhaustive scope (`t0` or `t1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopeType(pub usize);

impl ScopeType {
    /// Returns the short vector token (`t0` or `t1`).
    pub fn token(self) -> String {
        format!("t{}", self.0)
    }
}

/// Why the clipboard was cleared, in scope form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearKind {
    ProviderRevoked,
    RestrictedEntered,
    RestrictedExited,
}

impl ClearKind {
    /// Returns the lowercase kebab-case token.
    pub const fn token(self) -> &'static str {
        match self {
            ClearKind::ProviderRevoked => "provider-revoked",
            ClearKind::RestrictedEntered => "restricted-entered",
            ClearKind::RestrictedExited => "restricted-exited",
        }
    }
}

/// One output of an accepted step, projected into scope names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    SnapshotStored {
        version: u64,
        charged_bytes: u64,
    },
    SnapshotDelivered {
        session: usize,
        type_tag: ScopeType,
        version: u64,
        payload: Vec<u8>,
    },
    QuotaDelta {
        session: usize,
        delta_bytes: i64,
    },
    Cleared(ClearKind),
}

impl Event {
    /// Formats one output token.
    pub fn token(&self) -> String {
        match self {
            Event::SnapshotStored {
                version,
                charged_bytes,
            } => format!("stored:{version}:{charged_bytes}"),
            Event::SnapshotDelivered {
                session,
                type_tag,
                version,
                payload,
            } => format!(
                "delivered:s{session}:{}:{version}:{}",
                type_tag.token(),
                hex_bytes(payload)
            ),
            Event::QuotaDelta {
                session,
                delta_bytes,
            } => {
                if *delta_bytes >= 0 {
                    format!("quota:s{session}:+{delta_bytes}")
                } else {
                    format!("quota:s{session}:{delta_bytes}")
                }
            }
            Event::Cleared(kind) => format!("cleared:{}", kind.token()),
        }
    }
}

/// The projected outcome of one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Accepted(Vec<Event>),
    Denied {
        session: Option<usize>,
        reason: &'static str,
    },
}

impl Seen {
    /// Formats the `outputs` column token.
    pub fn tokens(&self) -> String {
        match self {
            Seen::Accepted(events) if events.is_empty() => "-".to_string(),
            Seen::Accepted(events) => events
                .iter()
                .map(Event::token)
                .collect::<Vec<_>>()
                .join(";"),
            Seen::Denied { session, reason } => match session {
                Some(index) => format!("denied:s{index}:{reason}"),
                None => format!("denied:none:{reason}"),
            },
        }
    }
}

/// Projected snapshot metadata in observable state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedSnap {
    pub version: u64,
    pub provider: Option<usize>,
    pub types: Vec<ScopeType>,
    pub byte_len: usize,
}

/// The observable state of the core, read strictly through `&self` queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub version: u64,
    pub restricted: bool,
    pub snapshot: Option<ObservedSnap>,
    pub quota: [usize; CLIENTS],
    pub pending: [usize; CLIENTS],
}

impl Observed {
    /// Formats the `observed` column token:
    /// `<version>/<mode>/<snap>/<q0>.<q1>/<p0>.<p1>`.
    pub fn tokens(&self) -> String {
        let mode = if self.restricted { "r" } else { "n" };
        let snap = match &self.snapshot {
            None => "none".to_string(),
            Some(meta) => {
                let owner = meta
                    .provider
                    .map_or_else(|| "none".to_string(), |s| format!("s{s}"));
                let tags = meta
                    .types
                    .iter()
                    .map(|t| t.token())
                    .collect::<Vec<_>>()
                    .join("+");
                format!("{owner}.{tags}.{}", meta.byte_len)
            }
        };
        format!(
            "{}/{mode}/{snap}/{}.{}/{}.{}",
            self.version, self.quota[0], self.quota[1], self.pending[0], self.pending[1]
        )
    }
}

/// Converts a `SessionKey` into its scope index (`0` or `1`).
pub fn session_index(session: SessionKey) -> Checked<usize> {
    usize::try_from(session.get())
        .ok()
        .filter(|index| *index < CLIENTS)
        .ok_or_else(|| format!("session {session:?} is outside the scope"))
}

/// Converts a `TypeTag` into its scope index (`0` or `1`).
pub fn type_index(tag: &TypeTag) -> Checked<ScopeType> {
    TYPE_TAGS
        .iter()
        .position(|known| *known == tag.as_str())
        .map(ScopeType)
        .ok_or_else(|| format!("type tag `{}` is outside the scope", tag.as_str()))
}

/// Lowercase kebab-case token for a [`DenyReason`].
pub const fn deny_name(reason: DenyReason) -> &'static str {
    match reason {
        DenyReason::NotFocused => "not-focused",
        DenyReason::StaleInputSerial => "stale-input-serial",
        DenyReason::PayloadTooLarge => "payload-too-large",
        DenyReason::EmptyTypes => "empty-types",
        DenyReason::TooManyTypes => "too-many-types",
        DenyReason::TypeTagTooLong => "type-tag-too-long",
        DenyReason::InvalidTypeTag => "invalid-type-tag",
        DenyReason::DuplicateTypeTag => "duplicate-type-tag",
        DenyReason::QuotaExceeded => "quota-exceeded",
        DenyReason::VersionExhausted => "version-exhausted",
        DenyReason::PendingReadsExceeded => "pending-reads-exceeded",
        DenyReason::Empty => "empty",
        DenyReason::VersionMismatch => "version-mismatch",
        DenyReason::TypeNotOffered => "type-not-offered",
        DenyReason::NotProvider => "not-provider",
        DenyReason::NoPendingRead => "no-pending-read",
    }
}

fn clear_kind(reason: ClearReason) -> ClearKind {
    match reason {
        ClearReason::ProviderRevoked => ClearKind::ProviderRevoked,
        ClearReason::RestrictedModeEntered => ClearKind::RestrictedEntered,
        ClearReason::RestrictedModeExited => ClearKind::RestrictedExited,
    }
}

/// Projects one core [`Output`] into a scope [`Event`].
pub fn event(output: &Output) -> Checked<Event> {
    Ok(match output {
        Output::SnapshotStored {
            version,
            charged_bytes,
        } => Event::SnapshotStored {
            version: version.get(),
            charged_bytes: *charged_bytes,
        },
        Output::SnapshotDelivered {
            session,
            type_tag,
            version,
            payload,
        } => Event::SnapshotDelivered {
            session: session_index(*session)?,
            type_tag: type_index(type_tag)?,
            version: version.get(),
            payload: payload.clone(),
        },
        Output::QuotaDelta {
            session,
            delta_bytes,
        } => Event::QuotaDelta {
            session: session_index(*session)?,
            delta_bytes: *delta_bytes,
        },
        Output::Cleared { reason } => Event::Cleared(clear_kind(*reason)),
    })
}

/// Projects a core [`Outcome`] into [`Seen`].
pub fn seen(outcome: &Outcome) -> Checked<Seen> {
    Ok(match outcome {
        Outcome::Accepted(outputs) => {
            Seen::Accepted(outputs.iter().map(event).collect::<Checked<_>>()?)
        }
        Outcome::Denied { session, reason } => Seen::Denied {
            session: session.map(session_index).transpose()?,
            reason: deny_name(*reason),
        },
    })
}

/// Projects `core` through its `&self` read-only queries into [`Observed`].
pub fn observed(core: &Clipboard) -> Checked<Observed> {
    let snapshot = match core.snapshot_meta() {
        None => None,
        Some(meta) => Some(ObservedSnap {
            version: meta.version.get(),
            provider: meta.provider.map(session_index).transpose()?,
            types: meta.types.iter().map(type_index).collect::<Checked<_>>()?,
            byte_len: meta.byte_len,
        }),
    };
    let mut quota = [0_usize; CLIENTS];
    let mut pending = [0_usize; CLIENTS];
    for idx in 0..CLIENTS {
        let key = SessionKey::new(idx as u64);
        quota[idx] = core.provider_quota_used(key);
        pending[idx] = core.pending_reads_for(key);
    }
    Ok(Observed {
        version: core.version().get(),
        restricted: core.is_restricted(),
        snapshot,
        quota,
        pending,
    })
}

fn hex_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "-".to_string();
    }
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
