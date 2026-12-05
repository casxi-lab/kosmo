//! What one step shows: the outcome with its outputs, and the observable
//! state after it, as values of the scope's own names.

use kosmo_surface::{
    BufferKey, BufferStatus, Outcome, Output, QuotaKind, Rejection, SessionKey, SurfaceKey,
    SurfaceRoleKind, Surfaces, ViewKey,
};

use crate::{BUFFERS, Checked, SESSIONS, SURFACES, VIEWS};

/// What a `Commit` action carries for its sequence number and damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitKind {
    /// `last_seq + 1` and valid `Damage` matching the buffer.
    Next,
    /// `last_seq` (or `0` when `last_seq == 0`), testing `SeqNotGreater`.
    Stale,
    /// `last_seq + 1` with mismatched `Damage` dimensions, testing
    /// `DamageMismatch`.
    BadDamage,
}

/// One action in the bounded exhaustive exploration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CreateSession(usize),
    CreateBuffer {
        session: usize,
        buffer: usize,
    },
    CreateSurface {
        session: usize,
        surface: usize,
    },
    AttachAppView {
        session: usize,
        surface: usize,
        view: usize,
    },
    Commit {
        session: usize,
        surface: usize,
        buffer: usize,
        kind: CommitKind,
    },
    Latch(usize),
    CompleteCopy(usize),
    FailCopy(usize),
    DetachAppView {
        session: usize,
        surface: usize,
    },
    DestroyBuffer {
        session: usize,
        buffer: usize,
    },
    DestroySurface {
        session: usize,
        surface: usize,
    },
    CloseSession(usize),
}

/// One output of an accepted input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Released {
        session: usize,
        buffer: usize,
        seq: u64,
    },
    CopyTask {
        session: usize,
        surface: usize,
        view: usize,
        buffer: usize,
    },
    CopyCompleted {
        session: usize,
        surface: usize,
        view: Option<usize>,
        buffer: usize,
    },
    BufferFault {
        session: usize,
        buffer: usize,
        code: u16,
    },
}

/// The outcome of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Accepted(Vec<Event>),
    Rejected(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObsRole {
    NoRole,
    AppView { view: usize, last_seq: u64 },
    RoleLost { last_seq: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObsSession {
    pub index: usize,
    pub surfaces: usize,
    pub views: usize,
    pub buffers: usize,
    pub buffer_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObsSurface {
    pub index: usize,
    pub session: usize,
    pub role: ObsRole,
    pub pending: Option<usize>,
    pub reading: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObsBufferStatus {
    Writable,
    Committed {
        surface: usize,
        seq: u64,
    },
    Reading {
        surface: usize,
        view: Option<usize>,
        seq: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObsBuffer {
    pub index: usize,
    pub session: usize,
    pub status: ObsBufferStatus,
}

/// The observable state projection after a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub sessions: Vec<ObsSession>,
    pub surfaces: Vec<ObsSurface>,
    pub buffers: Vec<ObsBuffer>,
}

pub fn session_index(key: SessionKey) -> Checked<usize> {
    let raw = usize::try_from(key.get()).map_err(|_| format!("bad session {key:?}"))?;
    raw.checked_sub(1)
        .filter(|&i| i < SESSIONS)
        .ok_or_else(|| format!("session {key:?} out of scope"))
}

pub fn surface_index(key: SurfaceKey) -> Checked<usize> {
    let raw = usize::try_from(key.get()).map_err(|_| format!("bad surface {key:?}"))?;
    raw.checked_sub(1)
        .filter(|&i| i < SURFACES)
        .ok_or_else(|| format!("surface {key:?} out of scope"))
}

pub fn buffer_index(key: BufferKey) -> Checked<usize> {
    let raw = usize::try_from(key.get()).map_err(|_| format!("bad buffer {key:?}"))?;
    raw.checked_sub(1)
        .filter(|&i| i < BUFFERS)
        .ok_or_else(|| format!("buffer {key:?} out of scope"))
}

pub fn view_index(key: ViewKey) -> Checked<usize> {
    let raw = usize::try_from(key.get()).map_err(|_| format!("bad view {key:?}"))?;
    raw.checked_sub(1)
        .filter(|&i| i < VIEWS)
        .ok_or_else(|| format!("view {key:?} out of scope"))
}

pub fn rejection_name(rejection: Rejection) -> &'static str {
    match rejection {
        Rejection::SessionKeyNotGreater => "session-key-not-greater",
        Rejection::SessionsFull => "sessions-full",
        Rejection::InvalidQuotas => "invalid-quotas",
        Rejection::QuotaExceedsCeiling => "quota-exceeds-ceiling",
        Rejection::BufferKeyNotGreater => "buffer-key-not-greater",
        Rejection::SurfaceKeyNotGreater => "surface-key-not-greater",
        Rejection::ViewKeyNotGreater => "view-key-not-greater",
        Rejection::UnknownSession => "unknown-session",
        Rejection::UnknownSurface => "unknown-surface",
        Rejection::UnknownBuffer => "unknown-buffer",
        Rejection::WrongSession => "wrong-session",
        Rejection::QuotaExceeded(QuotaKind::Surfaces) => "quota-exceeded-surfaces",
        Rejection::QuotaExceeded(QuotaKind::Views) => "quota-exceeded-views",
        Rejection::QuotaExceeded(QuotaKind::Buffers) => "quota-exceeded-buffers",
        Rejection::QuotaExceeded(QuotaKind::BufferBytes) => "quota-exceeded-buffer-bytes",
        Rejection::SurfaceAlreadyHasRole => "surface-already-has-role",
        Rejection::SurfaceRoleLost => "surface-role-lost",
        Rejection::SurfaceHasNoRole => "surface-has-no-role",
        Rejection::InvalidViewSize => "invalid-view-size",
        Rejection::SeqNotGreater => "seq-not-greater",
        Rejection::BufferNotWritable => "buffer-not-writable",
        Rejection::DamageMismatch => "damage-mismatch",
        Rejection::CopyInFlight => "copy-in-flight",
        Rejection::NoPendingCommit => "no-pending-commit",
        Rejection::BufferNotReading => "buffer-not-reading",
    }
}

pub fn event(output: &Output) -> Checked<Event> {
    Ok(match *output {
        Output::Released {
            session,
            buffer,
            seq,
        } => Event::Released {
            session: session_index(session)?,
            buffer: buffer_index(buffer)?,
            seq,
        },
        Output::CopyTask {
            session,
            surface,
            view,
            buffer,
            ..
        } => Event::CopyTask {
            session: session_index(session)?,
            surface: surface_index(surface)?,
            view: view_index(view)?,
            buffer: buffer_index(buffer)?,
        },
        Output::CopyCompleted {
            session,
            surface,
            view,
            buffer,
            ..
        } => Event::CopyCompleted {
            session: session_index(session)?,
            surface: surface_index(surface)?,
            view: view.map(view_index).transpose()?,
            buffer: buffer_index(buffer)?,
        },
        Output::BufferFault {
            session,
            buffer,
            code,
        } => Event::BufferFault {
            session: session_index(session)?,
            buffer: buffer_index(buffer)?,
            code,
        },
    })
}

pub fn seen(outcome: &Outcome) -> Checked<Seen> {
    Ok(match outcome {
        Outcome::Accepted(outputs) => {
            Seen::Accepted(outputs.iter().map(event).collect::<Checked<_>>()?)
        }
        Outcome::Rejected(rejection) => Seen::Rejected(rejection_name(*rejection)),
    })
}

pub fn observed(core: &Surfaces) -> Checked<Observed> {
    let mut sessions = Vec::new();
    for key in core.sessions() {
        let idx = session_index(key)?;
        let usage = core
            .session_usage(key)
            .ok_or_else(|| format!("missing usage for {key:?}"))?;
        sessions.push(ObsSession {
            index: idx,
            surfaces: usage.surfaces,
            views: usage.views,
            buffers: usage.buffers,
            buffer_bytes: usage.buffer_bytes,
        });
    }
    let mut surfaces = Vec::new();
    for (key, info) in core.surfaces() {
        let role = match info.role {
            SurfaceRoleKind::NoRole => ObsRole::NoRole,
            SurfaceRoleKind::AppView { view, .. } => ObsRole::AppView {
                view: view_index(view)?,
                last_seq: info.last_seq,
            },
            SurfaceRoleKind::RoleLost => ObsRole::RoleLost {
                last_seq: info.last_seq,
            },
        };
        surfaces.push(ObsSurface {
            index: surface_index(key)?,
            session: session_index(info.session)?,
            role,
            pending: info.pending.map(buffer_index).transpose()?,
            reading: info.reading.map(buffer_index).transpose()?,
        });
    }
    let mut buffers = Vec::new();
    for (key, info) in core.buffers() {
        let status = match info.status {
            BufferStatus::Writable => ObsBufferStatus::Writable,
            BufferStatus::Committed { surface, seq } => ObsBufferStatus::Committed {
                surface: surface_index(surface)?,
                seq,
            },
            BufferStatus::Reading { surface, view, seq } => ObsBufferStatus::Reading {
                surface: surface_index(surface)?,
                view: view.map(view_index).transpose()?,
                seq,
            },
        };
        buffers.push(ObsBuffer {
            index: buffer_index(key)?,
            session: session_index(info.session)?,
            status,
        });
    }
    Ok(Observed {
        sessions,
        surfaces,
        buffers,
    })
}

pub fn action_token(action: Action) -> String {
    match action {
        Action::CreateSession(s) => format!("create-session:s{s}"),
        Action::CreateBuffer { session, buffer } => format!("create-buffer:s{session}:b{buffer}"),
        Action::CreateSurface { session, surface } => {
            format!("create-surface:s{session}:u{surface}")
        }
        Action::AttachAppView {
            session,
            surface,
            view,
        } => format!("attach-view:s{session}:u{surface}:v{view}"),
        Action::Commit {
            session,
            surface,
            buffer,
            kind,
        } => {
            let suffix = match kind {
                CommitKind::Next => "next",
                CommitKind::Stale => "stale",
                CommitKind::BadDamage => "bad-damage",
            };
            format!("commit:s{session}:u{surface}:b{buffer}:{suffix}")
        }
        Action::Latch(u) => format!("latch:u{u}"),
        Action::CompleteCopy(b) => format!("complete-copy:b{b}"),
        Action::FailCopy(b) => format!("fail-copy:b{b}"),
        Action::DetachAppView { session, surface } => {
            format!("detach-view:s{session}:u{surface}")
        }
        Action::DestroyBuffer { session, buffer } => {
            format!("destroy-buffer:s{session}:b{buffer}")
        }
        Action::DestroySurface { session, surface } => {
            format!("destroy-surface:s{session}:u{surface}")
        }
        Action::CloseSession(s) => format!("close-session:s{s}"),
    }
}

impl Event {
    pub fn token(&self) -> String {
        match *self {
            Event::Released {
                session,
                buffer,
                seq,
            } => format!("released:s{session}:b{buffer}:{seq}"),
            Event::CopyTask {
                session,
                surface,
                view,
                buffer,
            } => format!("copy-task:s{session}:u{surface}:v{view}:b{buffer}"),
            Event::CopyCompleted {
                session,
                surface,
                view,
                buffer,
            } => {
                let v = view.map_or("none".to_string(), |v| format!("v{v}"));
                format!("copy-completed:s{session}:u{surface}:{v}:b{buffer}")
            }
            Event::BufferFault {
                session,
                buffer,
                code,
            } => format!("buffer-fault:s{session}:b{buffer}:{code}"),
        }
    }
}

impl Seen {
    pub fn tokens(&self) -> String {
        match self {
            Seen::Accepted(events) if events.is_empty() => "-".to_string(),
            Seen::Accepted(events) => events
                .iter()
                .map(Event::token)
                .collect::<Vec<_>>()
                .join(";"),
            Seen::Rejected(reason) => format!("rejected:{reason}"),
        }
    }
}

impl Observed {
    pub fn tokens(&self) -> String {
        let sessions = if self.sessions.is_empty() {
            "none".to_string()
        } else {
            self.sessions
                .iter()
                .map(|s| {
                    format!(
                        "s{}:{}.{}.{}.{}",
                        s.index, s.surfaces, s.views, s.buffers, s.buffer_bytes
                    )
                })
                .collect::<Vec<_>>()
                .join("+")
        };
        let surfaces = if self.surfaces.is_empty() {
            "none".to_string()
        } else {
            self.surfaces
                .iter()
                .map(|u| {
                    let mut tag = match u.role {
                        ObsRole::NoRole => format!("u{}:n", u.index),
                        ObsRole::AppView { view, last_seq } => {
                            format!("u{}:v{view}.{last_seq}", u.index)
                        }
                        ObsRole::RoleLost { last_seq } => format!("u{}:x.{last_seq}", u.index),
                    };
                    if let Some(p) = u.pending {
                        tag.push_str(&format!(".p{p}"));
                    }
                    if let Some(r) = u.reading {
                        tag.push_str(&format!(".r{r}"));
                    }
                    tag
                })
                .collect::<Vec<_>>()
                .join("+")
        };
        let buffers = if self.buffers.is_empty() {
            "none".to_string()
        } else {
            self.buffers
                .iter()
                .map(|b| match b.status {
                    ObsBufferStatus::Writable => format!("b{}:w", b.index),
                    ObsBufferStatus::Committed { surface, seq } => {
                        format!("b{}:c.u{surface}.{seq}", b.index)
                    }
                    ObsBufferStatus::Reading { surface, view, seq } => {
                        let v = view.map_or("none".to_string(), |v| format!("v{v}"));
                        format!("b{}:r.u{surface}.{v}.{seq}", b.index)
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        };
        format!("{sessions}/{surfaces}/{buffers}")
    }
}
