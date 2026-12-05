//! Independent mathematical reference model for `kosmo-surface`.
//!
//! Written directly from the protocol and quota rules without sharing
//! code with `kosmo-surface`. Every step compares outcome, outputs, and
//! observable state against `Surfaces::step`.

use std::collections::BTreeMap;

use crate::record::{
    Action, CommitKind, Event, ObsBuffer, ObsBufferStatus, ObsRole, ObsSession, ObsSurface,
    Observed, Seen,
};
use crate::{
    BUFFER_BYTES_PER_UNIT, BUFFERS_QUOTA, BYTES_QUOTA, Checked, SESSIONS, SURFACES_QUOTA,
    VIEWS_QUOTA,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SessionModel {
    surfaces: usize,
    views: usize,
    buffers: usize,
    buffer_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RoleModel {
    NoRole,
    AppView { view: usize, last_seq: u64 },
    RoleLost { last_seq: u64 },
}

type DamageRects = Vec<(u32, u32, u32, u32)>;
type PendingInfo = (usize, u64, DamageRects);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SurfaceModel {
    session: usize,
    role: RoleModel,
    pending: Option<PendingInfo>,
    reading: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BufStateModel {
    Writable,
    Committed {
        surface: usize,
        seq: u64,
        damage: DamageRects,
    },
    Reading {
        surface: usize,
        view: Option<usize>,
        seq: u64,
        damage: DamageRects,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BufferModel {
    session: usize,
    state: BufStateModel,
}

/// Mathematical reference state for bounded exhaustive verification.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    sessions: BTreeMap<usize, SessionModel>,
    surfaces: BTreeMap<usize, SurfaceModel>,
    buffers: BTreeMap<usize, BufferModel>,
    last_session: Option<usize>,
    last_surface: Option<usize>,
    last_buffer: Option<usize>,
    last_view: Option<usize>,
}

impl Model {
    pub fn empty() -> Model {
        Model {
            sessions: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            buffers: BTreeMap::new(),
            last_session: None,
            last_surface: None,
            last_buffer: None,
            last_view: None,
        }
    }

    pub fn observed(&self) -> Observed {
        let sessions = self
            .sessions
            .iter()
            .map(|(&index, s)| ObsSession {
                index,
                surfaces: s.surfaces,
                views: s.views,
                buffers: s.buffers,
                buffer_bytes: s.buffer_bytes,
            })
            .collect();
        let surfaces = self
            .surfaces
            .iter()
            .map(|(&index, u)| ObsSurface {
                index,
                session: u.session,
                role: match u.role {
                    RoleModel::NoRole => ObsRole::NoRole,
                    RoleModel::AppView { view, last_seq } => ObsRole::AppView { view, last_seq },
                    RoleModel::RoleLost { last_seq } => ObsRole::RoleLost { last_seq },
                },
                pending: u.pending.as_ref().map(|(b, _, _)| *b),
                reading: u.reading,
            })
            .collect();
        let buffers = self
            .buffers
            .iter()
            .map(|(&index, b)| ObsBuffer {
                index,
                session: b.session,
                status: match b.state {
                    BufStateModel::Writable => ObsBufferStatus::Writable,
                    BufStateModel::Committed { surface, seq, .. } => {
                        ObsBufferStatus::Committed { surface, seq }
                    }
                    BufStateModel::Reading {
                        surface, view, seq, ..
                    } => ObsBufferStatus::Reading { surface, view, seq },
                },
            })
            .collect();
        Observed {
            sessions,
            surfaces,
            buffers,
        }
    }

    pub fn step(&mut self, action: Action) -> Checked<Seen> {
        Ok(match action {
            Action::CreateSession(s) => {
                if self.last_session.is_some_and(|last| s <= last) {
                    return Ok(Seen::Rejected("session-key-not-greater"));
                }
                if self.sessions.len() >= SESSIONS {
                    return Ok(Seen::Rejected("sessions-full"));
                }
                self.sessions.insert(
                    s,
                    SessionModel {
                        surfaces: 0,
                        views: 0,
                        buffers: 0,
                        buffer_bytes: 0,
                    },
                );
                self.last_session = Some(s);
                Seen::Accepted(Vec::new())
            }
            Action::CreateBuffer { session, buffer } => {
                if self.last_buffer.is_some_and(|last| buffer <= last) {
                    return Ok(Seen::Rejected("buffer-key-not-greater"));
                }
                let Some(s) = self.sessions.get_mut(&session) else {
                    return Ok(Seen::Rejected("unknown-session"));
                };
                if s.buffers >= BUFFERS_QUOTA {
                    return Ok(Seen::Rejected("quota-exceeded-buffers"));
                }
                if s.buffer_bytes + BUFFER_BYTES_PER_UNIT > BYTES_QUOTA {
                    return Ok(Seen::Rejected("quota-exceeded-buffer-bytes"));
                }
                s.buffers += 1;
                s.buffer_bytes += BUFFER_BYTES_PER_UNIT;
                self.buffers.insert(
                    buffer,
                    BufferModel {
                        session,
                        state: BufStateModel::Writable,
                    },
                );
                self.last_buffer = Some(buffer);
                Seen::Accepted(Vec::new())
            }
            Action::CreateSurface { session, surface } => {
                if self.last_surface.is_some_and(|last| surface <= last) {
                    return Ok(Seen::Rejected("surface-key-not-greater"));
                }
                let Some(s) = self.sessions.get_mut(&session) else {
                    return Ok(Seen::Rejected("unknown-session"));
                };
                if s.surfaces >= SURFACES_QUOTA {
                    return Ok(Seen::Rejected("quota-exceeded-surfaces"));
                }
                s.surfaces += 1;
                self.surfaces.insert(
                    surface,
                    SurfaceModel {
                        session,
                        role: RoleModel::NoRole,
                        pending: None,
                        reading: None,
                    },
                );
                self.last_surface = Some(surface);
                Seen::Accepted(Vec::new())
            }
            Action::AttachAppView {
                session,
                surface,
                view,
            } => {
                if self.last_view.is_some_and(|last| view <= last) {
                    return Ok(Seen::Rejected("view-key-not-greater"));
                }
                let Some(s) = self.sessions.get(&session) else {
                    return Ok(Seen::Rejected("unknown-session"));
                };
                let Some(u) = self.surfaces.get(&surface) else {
                    return Ok(Seen::Rejected("unknown-surface"));
                };
                if u.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                match u.role {
                    RoleModel::NoRole => {}
                    RoleModel::AppView { .. } => {
                        return Ok(Seen::Rejected("surface-already-has-role"));
                    }
                    RoleModel::RoleLost { .. } => {
                        return Ok(Seen::Rejected("surface-role-lost"));
                    }
                }
                if s.views >= VIEWS_QUOTA {
                    return Ok(Seen::Rejected("quota-exceeded-views"));
                }
                if s.buffer_bytes + BUFFER_BYTES_PER_UNIT > BYTES_QUOTA {
                    return Ok(Seen::Rejected("quota-exceeded-buffer-bytes"));
                }
                let s = self.sessions.get_mut(&session).ok_or("session")?;
                s.views += 1;
                s.buffer_bytes += BUFFER_BYTES_PER_UNIT;
                let u = self.surfaces.get_mut(&surface).ok_or("surface")?;
                u.role = RoleModel::AppView { view, last_seq: 0 };
                self.last_view = Some(view);
                Seen::Accepted(Vec::new())
            }
            Action::Commit {
                session,
                surface,
                buffer,
                kind,
            } => {
                if !self.sessions.contains_key(&session) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                let Some(u) = self.surfaces.get(&surface) else {
                    return Ok(Seen::Rejected("unknown-surface"));
                };
                if u.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                let last_seq = match u.role {
                    RoleModel::AppView { last_seq, .. } => last_seq,
                    RoleModel::NoRole => return Ok(Seen::Rejected("surface-has-no-role")),
                    RoleModel::RoleLost { .. } => return Ok(Seen::Rejected("surface-role-lost")),
                };
                let seq = match kind {
                    CommitKind::Stale => last_seq,
                    CommitKind::Next | CommitKind::BadDamage => last_seq + 1,
                };
                if seq <= last_seq {
                    return Ok(Seen::Rejected("seq-not-greater"));
                }
                let Some(b) = self.buffers.get(&buffer) else {
                    return Ok(Seen::Rejected("unknown-buffer"));
                };
                if b.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                if b.state != BufStateModel::Writable {
                    return Ok(Seen::Rejected("buffer-not-writable"));
                }
                if kind == CommitKind::BadDamage {
                    return Ok(Seen::Rejected("damage-mismatch"));
                }

                let mut events = Vec::new();
                let mut merged_damage = Vec::new();
                let old_pending = self
                    .surfaces
                    .get_mut(&surface)
                    .and_then(|u| u.pending.take());
                if let Some((old_b, old_seq, old_dmg)) = old_pending {
                    if let Some(old_entry) = self.buffers.get_mut(&old_b) {
                        old_entry.state = BufStateModel::Writable;
                    }
                    events.push(Event::Released {
                        session,
                        buffer: old_b,
                        seq: old_seq,
                    });
                    merged_damage.extend(old_dmg);
                }
                merged_damage.push((0, 0, 4, 4));
                if merged_damage.len() > 16 {
                    merged_damage = vec![(0, 0, 4, 4)];
                }
                if let Some(b_entry) = self.buffers.get_mut(&buffer) {
                    b_entry.state = BufStateModel::Committed {
                        surface,
                        seq,
                        damage: merged_damage.clone(),
                    };
                }
                if let Some(u_entry) = self.surfaces.get_mut(&surface) {
                    if let RoleModel::AppView {
                        last_seq: ref mut ls,
                        ..
                    } = u_entry.role
                    {
                        *ls = seq;
                    }
                    u_entry.pending = Some((buffer, seq, merged_damage));
                }
                Seen::Accepted(events)
            }
            Action::Latch(surface) => {
                let Some(u) = self.surfaces.get(&surface) else {
                    return Ok(Seen::Rejected("unknown-surface"));
                };
                let session = u.session;
                let view = match u.role {
                    RoleModel::AppView { view, .. } => view,
                    RoleModel::NoRole => return Ok(Seen::Rejected("surface-has-no-role")),
                    RoleModel::RoleLost { .. } => return Ok(Seen::Rejected("surface-role-lost")),
                };
                if u.reading.is_some() {
                    return Ok(Seen::Rejected("copy-in-flight"));
                }
                let Some((buffer, seq, damage)) = u.pending.clone() else {
                    return Ok(Seen::Rejected("no-pending-commit"));
                };
                let u_mut = self.surfaces.get_mut(&surface).ok_or("surface")?;
                u_mut.pending = None;
                u_mut.reading = Some(buffer);
                let b_mut = self.buffers.get_mut(&buffer).ok_or("buffer")?;
                b_mut.state = BufStateModel::Reading {
                    surface,
                    view: Some(view),
                    seq,
                    damage,
                };
                Seen::Accepted(vec![Event::CopyTask {
                    session,
                    surface,
                    view,
                    buffer,
                }])
            }
            Action::CompleteCopy(buffer) => {
                let Some(b) = self.buffers.get(&buffer) else {
                    return Ok(Seen::Rejected("unknown-buffer"));
                };
                let session = b.session;
                let (surface, view, seq) = match b.state {
                    BufStateModel::Reading {
                        surface, view, seq, ..
                    } => (surface, view, seq),
                    _ => return Ok(Seen::Rejected("buffer-not-reading")),
                };
                if let Some(b_mut) = self.buffers.get_mut(&buffer) {
                    b_mut.state = BufStateModel::Writable;
                }
                if let Some(u_mut) = self.surfaces.get_mut(&surface) {
                    u_mut.reading = None;
                }
                Seen::Accepted(vec![
                    Event::CopyCompleted {
                        session,
                        surface,
                        view,
                        buffer,
                    },
                    Event::Released {
                        session,
                        buffer,
                        seq,
                    },
                ])
            }
            Action::FailCopy(buffer) => {
                let Some(b) = self.buffers.get(&buffer) else {
                    return Ok(Seen::Rejected("unknown-buffer"));
                };
                let session = b.session;
                if !matches!(b.state, BufStateModel::Reading { .. }) {
                    return Ok(Seen::Rejected("buffer-not-reading"));
                }
                self.teardown_session(session);
                Seen::Accepted(vec![Event::BufferFault {
                    session,
                    buffer,
                    code: 72,
                }])
            }
            Action::DetachAppView { session, surface } => {
                if !self.sessions.contains_key(&session) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                let Some(u) = self.surfaces.get(&surface) else {
                    return Ok(Seen::Rejected("unknown-surface"));
                };
                if u.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                let last_seq = match u.role {
                    RoleModel::AppView { last_seq, .. } => last_seq,
                    RoleModel::NoRole => return Ok(Seen::Rejected("surface-has-no-role")),
                    RoleModel::RoleLost { .. } => return Ok(Seen::Rejected("surface-role-lost")),
                };
                let pending = u.pending.clone();
                let reading = u.reading;

                let mut events = Vec::new();
                if let Some(s) = self.sessions.get_mut(&session) {
                    s.views -= 1;
                    s.buffer_bytes -= BUFFER_BYTES_PER_UNIT;
                }
                if let Some((b, seq, _)) = pending {
                    if let Some(b_mut) = self.buffers.get_mut(&b) {
                        b_mut.state = BufStateModel::Writable;
                    }
                    events.push(Event::Released {
                        session,
                        buffer: b,
                        seq,
                    });
                }
                if let Some(rb) = reading
                    && let Some(b_mut) = self.buffers.get_mut(&rb)
                    && let BufStateModel::Reading { ref mut view, .. } = b_mut.state
                {
                    *view = None;
                }
                if let Some(u_mut) = self.surfaces.get_mut(&surface) {
                    u_mut.role = RoleModel::RoleLost { last_seq };
                    u_mut.pending = None;
                }
                Seen::Accepted(events)
            }
            Action::DestroyBuffer { session, buffer } => {
                if !self.sessions.contains_key(&session) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                let Some(b) = self.buffers.get(&buffer) else {
                    return Ok(Seen::Rejected("unknown-buffer"));
                };
                if b.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                if b.state != BufStateModel::Writable {
                    return Ok(Seen::Rejected("buffer-not-writable"));
                }
                self.buffers.remove(&buffer);
                if let Some(s) = self.sessions.get_mut(&session) {
                    s.buffers -= 1;
                    s.buffer_bytes -= BUFFER_BYTES_PER_UNIT;
                }
                Seen::Accepted(Vec::new())
            }
            Action::DestroySurface { session, surface } => {
                if !self.sessions.contains_key(&session) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                let Some(u) = self.surfaces.get(&surface) else {
                    return Ok(Seen::Rejected("unknown-surface"));
                };
                if u.session != session {
                    return Ok(Seen::Rejected("wrong-session"));
                }
                let u = self.surfaces.remove(&surface).ok_or("surface")?;
                if let Some(s) = self.sessions.get_mut(&session) {
                    s.surfaces -= 1;
                }
                let mut events = Vec::new();
                if let RoleModel::AppView { .. } = u.role {
                    if let Some(s) = self.sessions.get_mut(&session) {
                        s.views -= 1;
                        s.buffer_bytes -= BUFFER_BYTES_PER_UNIT;
                    }
                    if let Some((b, seq, _)) = u.pending {
                        if let Some(b_mut) = self.buffers.get_mut(&b) {
                            b_mut.state = BufStateModel::Writable;
                        }
                        events.push(Event::Released {
                            session,
                            buffer: b,
                            seq,
                        });
                    }
                }
                if let Some(rb) = u.reading
                    && let Some(b_mut) = self.buffers.get_mut(&rb)
                    && let BufStateModel::Reading { ref mut view, .. } = b_mut.state
                {
                    *view = None;
                }
                Seen::Accepted(events)
            }
            Action::CloseSession(session) => {
                if !self.sessions.contains_key(&session) {
                    return Ok(Seen::Rejected("unknown-session"));
                }
                self.teardown_session(session);
                Seen::Accepted(Vec::new())
            }
        })
    }

    fn teardown_session(&mut self, session: usize) {
        self.surfaces.retain(|_, u| u.session != session);
        self.buffers.retain(|_, b| b.session != session);
        self.sessions.remove(&session);
    }
}
