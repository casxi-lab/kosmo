//! The surface core: its state, its one step function and its queries.

use core::cmp::Ordering;

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use kosmo_types::{BufferDesc, Damage, PixelFormat};

use crate::keys::{BufferKey, SessionKey, SurfaceKey, ViewKey};
use crate::limits::{BUFFER_FAULT_CODE, ConfigError, Limits, QuotaKind, SessionQuotas};
use crate::step::{Input, Outcome, Output, Rejection};

/// Live resource usage and quotas of an open session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionUsage {
    /// Quotas enforced on this session.
    pub quotas: SessionQuotas,
    /// Number of live surfaces owned by this session.
    pub surfaces: usize,
    /// Number of live application views owned by this session.
    pub views: usize,
    /// Number of live client buffers owned by this session.
    pub buffers: usize,
    /// Combined bytes of live client buffers and live application view
    /// private copies owned by this session.
    pub buffer_bytes: u64,
}

/// The lifecycle role of a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceRoleKind {
    /// Newly created surface with no role yet.
    NoRole,
    /// Surface attached to an application view.
    AppView {
        /// Key of the attached application view.
        view: ViewKey,
        /// Logical width of the view in pixels.
        width: u32,
        /// Logical height of the view in pixels.
        height: u32,
        /// Private `Rgba8Premul` copy bytes charged to the session.
        private_copy_bytes: u64,
    },
    /// Surface whose application view was detached; permanent until
    /// destroyed.
    RoleLost,
}

/// Read-only snapshot of a live surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceInfo {
    /// The session owning this surface.
    pub session: SessionKey,
    /// Current lifecycle role of the surface.
    pub role: SurfaceRoleKind,
    /// Most recent accepted commit sequence number (0 before first commit).
    pub last_seq: u64,
    /// Pending `Committed` buffer awaiting `Latch`, if any.
    pub pending: Option<BufferKey>,
    /// In-flight `Reading` buffer latched from this surface, if any.
    pub reading: Option<BufferKey>,
}

/// Lifecycle state of a live buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BufferStatus {
    /// Available for the client to write and commit or destroy.
    Writable,
    /// Held in a surface's pending slot awaiting `Latch`.
    Committed {
        /// Surface holding this pending commit.
        surface: SurfaceKey,
        /// Sequence number of the commit.
        seq: u64,
    },
    /// Latched for copying into a view's private copy.
    Reading {
        /// Surface from which the buffer was latched.
        surface: SurfaceKey,
        /// Target view if still attached and live, or `None` if detached
        /// or destroyed while reading.
        view: Option<ViewKey>,
        /// Sequence number of the latched commit.
        seq: u64,
    },
}

/// Read-only snapshot of a live buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferInfo {
    /// The session owning this buffer.
    pub session: SessionKey,
    /// Description of the client buffer.
    pub desc: BufferDesc,
    /// Current lifecycle status of the buffer.
    pub status: BufferStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingCommit {
    buffer: BufferKey,
    seq: u64,
    width: u32,
    height: u32,
    damage: Damage,
}

impl PendingCommit {
    fn new(buffer: BufferKey, seq: u64, desc: BufferDesc, damage: Damage) -> PendingCommit {
        PendingCommit {
            buffer,
            seq,
            width: desc.width(),
            height: desc.height(),
            damage,
        }
    }
}

impl Ord for PendingCommit {
    fn cmp(&self, other: &Self) -> Ordering {
        self.buffer
            .cmp(&other.buffer)
            .then_with(|| self.seq.cmp(&other.seq))
            .then_with(|| self.width.cmp(&other.width))
            .then_with(|| self.height.cmp(&other.height))
            .then_with(|| cmp_damage(&self.damage, &other.damage))
    }
}

impl PartialOrd for PendingCommit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BufferState {
    Writable,
    Committed {
        surface: SurfaceKey,
        seq: u64,
        width: u32,
        height: u32,
        damage: Damage,
    },
    Reading {
        surface: SurfaceKey,
        view: Option<ViewKey>,
        seq: u64,
        width: u32,
        height: u32,
        damage: Damage,
    },
}

impl Ord for BufferState {
    fn cmp(&self, other: &Self) -> Ordering {
        let rank = |s: &BufferState| -> u8 {
            match s {
                BufferState::Writable => 0,
                BufferState::Committed { .. } => 1,
                BufferState::Reading { .. } => 2,
            }
        };
        rank(self)
            .cmp(&rank(other))
            .then_with(|| match (self, other) {
                (BufferState::Writable, BufferState::Writable) => Ordering::Equal,
                (
                    BufferState::Committed {
                        surface: s1,
                        seq: q1,
                        width: w1,
                        height: h1,
                        damage: d1,
                    },
                    BufferState::Committed {
                        surface: s2,
                        seq: q2,
                        width: w2,
                        height: h2,
                        damage: d2,
                    },
                ) => s1
                    .cmp(s2)
                    .then_with(|| q1.cmp(q2))
                    .then_with(|| w1.cmp(w2))
                    .then_with(|| h1.cmp(h2))
                    .then_with(|| cmp_damage(d1, d2)),
                (
                    BufferState::Reading {
                        surface: s1,
                        view: v1,
                        seq: q1,
                        width: w1,
                        height: h1,
                        damage: d1,
                    },
                    BufferState::Reading {
                        surface: s2,
                        view: v2,
                        seq: q2,
                        width: w2,
                        height: h2,
                        damage: d2,
                    },
                ) => s1
                    .cmp(s2)
                    .then_with(|| v1.cmp(v2))
                    .then_with(|| q1.cmp(q2))
                    .then_with(|| w1.cmp(w2))
                    .then_with(|| h1.cmp(h2))
                    .then_with(|| cmp_damage(d1, d2)),
                _ => Ordering::Equal,
            })
    }
}

impl PartialOrd for BufferState {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BufferEntry {
    session: SessionKey,
    desc: BufferDesc,
    state: BufferState,
}

impl Ord for BufferEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.session
            .cmp(&other.session)
            .then_with(|| cmp_desc(self.desc, other.desc))
            .then_with(|| self.state.cmp(&other.state))
    }
}

impl PartialOrd for BufferEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SurfaceRole {
    NoRole,
    AppView {
        view: ViewKey,
        width: u32,
        height: u32,
        private_copy_bytes: u64,
        last_seq: u64,
    },
    RoleLost {
        last_seq: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SurfaceEntry {
    session: SessionKey,
    role: SurfaceRole,
    pending: Option<PendingCommit>,
    reading: Option<BufferKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SessionEntry {
    quotas: SessionQuotas,
    surfaces: usize,
    views: usize,
    buffers: usize,
    buffer_bytes: u64,
}

/// The surface and buffer lifecycle core of the display server.
///
/// State changes only through [`step`](Surfaces::step). Every input is
/// validated in full before mutating any field, so every rejected input
/// leaves the core equal to a clone taken before the step.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Surfaces {
    limits: Limits,
    sessions: BTreeMap<SessionKey, SessionEntry>,
    surfaces: BTreeMap<SurfaceKey, SurfaceEntry>,
    buffers: BTreeMap<BufferKey, BufferEntry>,
    last_session: Option<SessionKey>,
    last_surface: Option<SurfaceKey>,
    last_buffer: Option<BufferKey>,
    last_view: Option<ViewKey>,
}

impl Surfaces {
    /// Builds an empty surface core with `limits`.
    ///
    /// Returns [`ConfigError::ZeroLimit`] when `sessions` or any quota
    /// field is zero, or [`ConfigError::DefaultExceedsMax`] when any field
    /// of `default_quotas` exceeds `max_quotas`.
    ///
    /// ```
    /// use kosmo_surface::{ConfigError, Limits, SessionQuotas, Surfaces};
    ///
    /// assert!(Surfaces::new(Limits::DEFAULT).is_ok());
    /// assert_eq!(
    ///     Surfaces::new(Limits { sessions: 0, ..Limits::DEFAULT }),
    ///     Err(ConfigError::ZeroLimit)
    /// );
    /// assert_eq!(
    ///     Surfaces::new(Limits {
    ///         default_quotas: SessionQuotas { buffers: 64, ..SessionQuotas::DEFAULT },
    ///         ..Limits::DEFAULT
    ///     }),
    ///     Err(ConfigError::DefaultExceedsMax)
    /// );
    /// ```
    pub fn new(limits: Limits) -> Result<Surfaces, ConfigError> {
        if limits.sessions == 0 || limits.default_quotas.has_zero() || limits.max_quotas.has_zero()
        {
            return Err(ConfigError::ZeroLimit);
        }
        if !limits.default_quotas.fits_within(limits.max_quotas) {
            return Err(ConfigError::DefaultExceedsMax);
        }
        Ok(Surfaces {
            limits,
            sessions: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            buffers: BTreeMap::new(),
            last_session: None,
            last_surface: None,
            last_buffer: None,
            last_view: None,
        })
    }

    /// Carries out `input` if it satisfies all protocol and quota rules,
    /// leaving the core unchanged when rejected.
    pub fn step(&mut self, input: Input) -> Outcome {
        let result = match input {
            Input::CreateSession { session, quotas } => self.create_session(session, quotas),
            Input::CreateBuffer {
                session,
                buffer,
                desc,
            } => self.create_buffer(session, buffer, desc),
            Input::CreateSurface { session, surface } => self.create_surface(session, surface),
            Input::AttachAppView {
                session,
                surface,
                view,
                width,
                height,
            } => self.attach_app_view(session, surface, view, width, height),
            Input::Commit {
                session,
                surface,
                seq,
                buffer,
                damage,
            } => self.commit(session, surface, seq, buffer, damage),
            Input::Latch { surface } => self.latch(surface),
            Input::CompleteCopy { buffer } => self.complete_copy(buffer),
            Input::FailCopy { buffer } => self.fail_copy(buffer),
            Input::DetachAppView { session, surface } => self.detach_app_view(session, surface),
            Input::DestroyBuffer { session, buffer } => self.destroy_buffer(session, buffer),
            Input::DestroySurface { session, surface } => self.destroy_surface(session, surface),
            Input::CloseSession { session } => self.close_session(session),
        };
        match result {
            Ok(outputs) => Outcome::Accepted(outputs),
            Err(rejection) => Outcome::Rejected(rejection),
        }
    }

    /// The bounds this core was built with.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Whether `session` is currently open.
    pub fn is_open(&self, session: SessionKey) -> bool {
        self.sessions.contains_key(&session)
    }

    /// Open sessions in ascending order of key.
    pub fn sessions(&self) -> impl DoubleEndedIterator<Item = SessionKey> + '_ {
        self.sessions.keys().copied()
    }

    /// Current quotas and live usage for `session`, or `None` if closed.
    pub fn session_usage(&self, session: SessionKey) -> Option<SessionUsage> {
        self.sessions.get(&session).map(|s| SessionUsage {
            quotas: s.quotas,
            surfaces: s.surfaces,
            views: s.views,
            buffers: s.buffers,
            buffer_bytes: s.buffer_bytes,
        })
    }

    /// Read-only snapshot of `surface`, or `None` if not live.
    pub fn surface(&self, surface: SurfaceKey) -> Option<SurfaceInfo> {
        self.surfaces.get(&surface).map(surface_info)
    }

    /// Live surfaces in ascending order of key.
    pub fn surfaces(&self) -> impl DoubleEndedIterator<Item = (SurfaceKey, SurfaceInfo)> + '_ {
        self.surfaces
            .iter()
            .map(|(&key, entry)| (key, surface_info(entry)))
    }

    /// Read-only snapshot of `buffer`, or `None` if not live.
    pub fn buffer(&self, buffer: BufferKey) -> Option<BufferInfo> {
        self.buffers.get(&buffer).map(buffer_info)
    }

    /// Live buffers in ascending order of key.
    pub fn buffers(&self) -> impl DoubleEndedIterator<Item = (BufferKey, BufferInfo)> + '_ {
        self.buffers
            .iter()
            .map(|(&key, entry)| (key, buffer_info(entry)))
    }

    fn create_session(
        &mut self,
        session: SessionKey,
        quotas: Option<SessionQuotas>,
    ) -> Result<Vec<Output>, Rejection> {
        if self.last_session.is_some_and(|last| session <= last) {
            return Err(Rejection::SessionKeyNotGreater);
        }
        if self.sessions.len() >= self.limits.sessions {
            return Err(Rejection::SessionsFull);
        }
        let quotas = match quotas {
            Some(q) => {
                if q.has_zero() {
                    return Err(Rejection::InvalidQuotas);
                }
                if !q.fits_within(self.limits.max_quotas) {
                    return Err(Rejection::QuotaExceedsCeiling);
                }
                q
            }
            None => self.limits.default_quotas,
        };
        self.sessions.insert(
            session,
            SessionEntry {
                quotas,
                surfaces: 0,
                views: 0,
                buffers: 0,
                buffer_bytes: 0,
            },
        );
        self.last_session = Some(session);
        Ok(Vec::new())
    }

    fn create_buffer(
        &mut self,
        session: SessionKey,
        buffer: BufferKey,
        desc: BufferDesc,
    ) -> Result<Vec<Output>, Rejection> {
        if self.last_buffer.is_some_and(|last| buffer <= last) {
            return Err(Rejection::BufferKeyNotGreater);
        }
        let entry = self
            .sessions
            .get_mut(&session)
            .ok_or(Rejection::UnknownSession)?;
        if entry.buffers >= entry.quotas.buffers {
            return Err(Rejection::QuotaExceeded(QuotaKind::Buffers));
        }
        let next_bytes = entry
            .buffer_bytes
            .checked_add(u64::from(desc.byte_len()))
            .filter(|&bytes| bytes <= entry.quotas.buffer_bytes)
            .ok_or(Rejection::QuotaExceeded(QuotaKind::BufferBytes))?;
        let next_buffers = entry
            .buffers
            .checked_add(1)
            .ok_or(Rejection::QuotaExceeded(QuotaKind::Buffers))?;
        entry.buffers = next_buffers;
        entry.buffer_bytes = next_bytes;
        self.buffers.insert(
            buffer,
            BufferEntry {
                session,
                desc,
                state: BufferState::Writable,
            },
        );
        self.last_buffer = Some(buffer);
        Ok(Vec::new())
    }

    fn create_surface(
        &mut self,
        session: SessionKey,
        surface: SurfaceKey,
    ) -> Result<Vec<Output>, Rejection> {
        if self.last_surface.is_some_and(|last| surface <= last) {
            return Err(Rejection::SurfaceKeyNotGreater);
        }
        let entry = self
            .sessions
            .get_mut(&session)
            .ok_or(Rejection::UnknownSession)?;
        if entry.surfaces >= entry.quotas.surfaces {
            return Err(Rejection::QuotaExceeded(QuotaKind::Surfaces));
        }
        let next_surfaces = entry
            .surfaces
            .checked_add(1)
            .ok_or(Rejection::QuotaExceeded(QuotaKind::Surfaces))?;
        entry.surfaces = next_surfaces;
        self.surfaces.insert(
            surface,
            SurfaceEntry {
                session,
                role: SurfaceRole::NoRole,
                pending: None,
                reading: None,
            },
        );
        self.last_surface = Some(surface);
        Ok(Vec::new())
    }

    fn attach_app_view(
        &mut self,
        session: SessionKey,
        surface: SurfaceKey,
        view: ViewKey,
        width: u32,
        height: u32,
    ) -> Result<Vec<Output>, Rejection> {
        if self.last_view.is_some_and(|last| view <= last) {
            return Err(Rejection::ViewKeyNotGreater);
        }
        let session_entry = self
            .sessions
            .get(&session)
            .ok_or(Rejection::UnknownSession)?;
        let surface_entry = self
            .surfaces
            .get(&surface)
            .ok_or(Rejection::UnknownSurface)?;
        if surface_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        match surface_entry.role {
            SurfaceRole::NoRole => {}
            SurfaceRole::AppView { .. } => return Err(Rejection::SurfaceAlreadyHasRole),
            SurfaceRole::RoleLost { .. } => return Err(Rejection::SurfaceRoleLost),
        }
        let stride = width.checked_mul(4).ok_or(Rejection::InvalidViewSize)?;
        let view_desc = BufferDesc::new(width, height, stride, PixelFormat::Rgba8Premul)
            .map_err(|_| Rejection::InvalidViewSize)?;
        let private_copy_bytes = u64::from(view_desc.byte_len());
        if session_entry.views >= session_entry.quotas.views {
            return Err(Rejection::QuotaExceeded(QuotaKind::Views));
        }
        let next_bytes = session_entry
            .buffer_bytes
            .checked_add(private_copy_bytes)
            .filter(|&bytes| bytes <= session_entry.quotas.buffer_bytes)
            .ok_or(Rejection::QuotaExceeded(QuotaKind::BufferBytes))?;
        let next_views = session_entry
            .views
            .checked_add(1)
            .ok_or(Rejection::QuotaExceeded(QuotaKind::Views))?;

        if let Some(s) = self.sessions.get_mut(&session) {
            s.views = next_views;
            s.buffer_bytes = next_bytes;
        }
        if let Some(u) = self.surfaces.get_mut(&surface) {
            u.role = SurfaceRole::AppView {
                view,
                width,
                height,
                private_copy_bytes,
                last_seq: 0,
            };
            u.pending = None;
        }
        self.last_view = Some(view);
        Ok(Vec::new())
    }

    fn commit(
        &mut self,
        session: SessionKey,
        surface: SurfaceKey,
        seq: u64,
        buffer: BufferKey,
        damage: Damage,
    ) -> Result<Vec<Output>, Rejection> {
        if !self.sessions.contains_key(&session) {
            return Err(Rejection::UnknownSession);
        }
        let surface_entry = self
            .surfaces
            .get(&surface)
            .ok_or(Rejection::UnknownSurface)?;
        if surface_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        let last_seq = match surface_entry.role {
            SurfaceRole::AppView { last_seq, .. } => last_seq,
            SurfaceRole::NoRole => return Err(Rejection::SurfaceHasNoRole),
            SurfaceRole::RoleLost { .. } => return Err(Rejection::SurfaceRoleLost),
        };
        let old_pending = surface_entry.pending;
        if seq <= last_seq {
            return Err(Rejection::SeqNotGreater);
        }
        let buf_entry = self.buffers.get(&buffer).ok_or(Rejection::UnknownBuffer)?;
        if buf_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        if buf_entry.state != BufferState::Writable {
            return Err(Rejection::BufferNotWritable);
        }
        let desc = buf_entry.desc;
        if !damage_matches_desc(desc, &damage) {
            return Err(Rejection::DamageMismatch);
        }

        let mut outputs = Vec::new();
        let merged_damage = if let Some(old) = old_pending {
            if let Some(old_buf) = self.buffers.get_mut(&old.buffer) {
                old_buf.state = BufferState::Writable;
            }
            outputs.push(Output::Released {
                session,
                buffer: old.buffer,
                seq: old.seq,
            });
            merge_damage(desc, &old.damage, &damage)
        } else {
            damage
        };

        if let Some(buf) = self.buffers.get_mut(&buffer) {
            buf.state = BufferState::Committed {
                surface,
                seq,
                width: desc.width(),
                height: desc.height(),
                damage: merged_damage,
            };
        }
        if let Some(u) = self.surfaces.get_mut(&surface) {
            if let SurfaceRole::AppView {
                last_seq: ref mut s_seq,
                ..
            } = u.role
            {
                *s_seq = seq;
            }
            u.pending = Some(PendingCommit::new(buffer, seq, desc, merged_damage));
        }
        Ok(outputs)
    }

    fn latch(&mut self, surface: SurfaceKey) -> Result<Vec<Output>, Rejection> {
        let surface_entry = self
            .surfaces
            .get(&surface)
            .ok_or(Rejection::UnknownSurface)?;
        let session = surface_entry.session;
        let view = match surface_entry.role {
            SurfaceRole::AppView { view, .. } => view,
            SurfaceRole::NoRole => return Err(Rejection::SurfaceHasNoRole),
            SurfaceRole::RoleLost { .. } => return Err(Rejection::SurfaceRoleLost),
        };
        if surface_entry.reading.is_some() {
            return Err(Rejection::CopyInFlight);
        }
        let pending = surface_entry.pending.ok_or(Rejection::NoPendingCommit)?;
        let desc = self
            .buffers
            .get(&pending.buffer)
            .ok_or(Rejection::UnknownBuffer)?
            .desc;

        if let Some(u) = self.surfaces.get_mut(&surface) {
            u.pending = None;
            u.reading = Some(pending.buffer);
        }
        if let Some(buf) = self.buffers.get_mut(&pending.buffer) {
            buf.state = BufferState::Reading {
                surface,
                view: Some(view),
                seq: pending.seq,
                width: desc.width(),
                height: desc.height(),
                damage: pending.damage,
            };
        }
        Ok(vec![Output::CopyTask {
            session,
            surface,
            view,
            buffer: pending.buffer,
            desc,
            damage: pending.damage,
        }])
    }

    fn complete_copy(&mut self, buffer: BufferKey) -> Result<Vec<Output>, Rejection> {
        let buf_entry = self.buffers.get(&buffer).ok_or(Rejection::UnknownBuffer)?;
        let session = buf_entry.session;
        let (surface, view, seq, damage) = match buf_entry.state {
            BufferState::Reading {
                surface,
                view,
                seq,
                damage,
                ..
            } => (surface, view, seq, damage),
            BufferState::Writable | BufferState::Committed { .. } => {
                return Err(Rejection::BufferNotReading);
            }
        };

        if let Some(buf) = self.buffers.get_mut(&buffer) {
            buf.state = BufferState::Writable;
        }
        if let Some(u) = self.surfaces.get_mut(&surface) {
            u.reading = None;
        }
        Ok(vec![
            Output::CopyCompleted {
                session,
                surface,
                view,
                buffer,
                damage,
            },
            Output::Released {
                session,
                buffer,
                seq,
            },
        ])
    }

    fn fail_copy(&mut self, buffer: BufferKey) -> Result<Vec<Output>, Rejection> {
        let buf_entry = self.buffers.get(&buffer).ok_or(Rejection::UnknownBuffer)?;
        let session = buf_entry.session;
        if !matches!(buf_entry.state, BufferState::Reading { .. }) {
            return Err(Rejection::BufferNotReading);
        }
        self.teardown_session(session);
        Ok(vec![Output::BufferFault {
            session,
            buffer,
            code: BUFFER_FAULT_CODE,
        }])
    }

    fn detach_app_view(
        &mut self,
        session: SessionKey,
        surface: SurfaceKey,
    ) -> Result<Vec<Output>, Rejection> {
        if !self.sessions.contains_key(&session) {
            return Err(Rejection::UnknownSession);
        }
        let surface_entry = self
            .surfaces
            .get(&surface)
            .ok_or(Rejection::UnknownSurface)?;
        if surface_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        let (private_copy_bytes, last_seq) = match surface_entry.role {
            SurfaceRole::AppView {
                private_copy_bytes,
                last_seq,
                ..
            } => (private_copy_bytes, last_seq),
            SurfaceRole::NoRole => return Err(Rejection::SurfaceHasNoRole),
            SurfaceRole::RoleLost { .. } => return Err(Rejection::SurfaceRoleLost),
        };
        let pending = surface_entry.pending;
        let reading = surface_entry.reading;

        let mut outputs = Vec::new();
        self.refund_view_quota(session, private_copy_bytes);
        if let Some(p) = pending {
            if let Some(buf) = self.buffers.get_mut(&p.buffer) {
                buf.state = BufferState::Writable;
            }
            outputs.push(Output::Released {
                session,
                buffer: p.buffer,
                seq: p.seq,
            });
        }
        if let Some(reading_buf) = reading {
            self.invalidate_reading_view(reading_buf);
        }
        if let Some(u) = self.surfaces.get_mut(&surface) {
            u.role = SurfaceRole::RoleLost { last_seq };
            u.pending = None;
        }
        Ok(outputs)
    }

    fn destroy_buffer(
        &mut self,
        session: SessionKey,
        buffer: BufferKey,
    ) -> Result<Vec<Output>, Rejection> {
        if !self.sessions.contains_key(&session) {
            return Err(Rejection::UnknownSession);
        }
        let buf_entry = self.buffers.get(&buffer).ok_or(Rejection::UnknownBuffer)?;
        if buf_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        if buf_entry.state != BufferState::Writable {
            return Err(Rejection::BufferNotWritable);
        }
        let byte_len = u64::from(buf_entry.desc.byte_len());
        self.buffers.remove(&buffer);
        if let Some(s) = self.sessions.get_mut(&session) {
            if let Some(b) = s.buffers.checked_sub(1) {
                s.buffers = b;
            }
            if let Some(bytes) = s.buffer_bytes.checked_sub(byte_len) {
                s.buffer_bytes = bytes;
            }
        }
        Ok(Vec::new())
    }

    fn destroy_surface(
        &mut self,
        session: SessionKey,
        surface: SurfaceKey,
    ) -> Result<Vec<Output>, Rejection> {
        if !self.sessions.contains_key(&session) {
            return Err(Rejection::UnknownSession);
        }
        let surface_entry = self
            .surfaces
            .get(&surface)
            .ok_or(Rejection::UnknownSurface)?;
        if surface_entry.session != session {
            return Err(Rejection::WrongSession);
        }
        let surface_entry = match self.surfaces.remove(&surface) {
            Some(entry) => entry,
            None => return Err(Rejection::UnknownSurface),
        };
        if let Some(s) = self.sessions.get_mut(&session)
            && let Some(count) = s.surfaces.checked_sub(1)
        {
            s.surfaces = count;
        }
        let mut outputs = Vec::new();
        if let SurfaceRole::AppView {
            private_copy_bytes, ..
        } = surface_entry.role
        {
            self.refund_view_quota(session, private_copy_bytes);
            if let Some(p) = surface_entry.pending {
                if let Some(buf) = self.buffers.get_mut(&p.buffer) {
                    buf.state = BufferState::Writable;
                }
                outputs.push(Output::Released {
                    session,
                    buffer: p.buffer,
                    seq: p.seq,
                });
            }
        }
        if let Some(reading_buf) = surface_entry.reading {
            self.invalidate_reading_view(reading_buf);
        }
        Ok(outputs)
    }

    fn close_session(&mut self, session: SessionKey) -> Result<Vec<Output>, Rejection> {
        if !self.sessions.contains_key(&session) {
            return Err(Rejection::UnknownSession);
        }
        self.teardown_session(session);
        Ok(Vec::new())
    }

    fn teardown_session(&mut self, session: SessionKey) {
        self.surfaces.retain(|_, entry| entry.session != session);
        self.buffers.retain(|_, entry| entry.session != session);
        self.sessions.remove(&session);
    }

    fn refund_view_quota(&mut self, session: SessionKey, private_copy_bytes: u64) {
        if let Some(s) = self.sessions.get_mut(&session) {
            if let Some(views) = s.views.checked_sub(1) {
                s.views = views;
            }
            if let Some(bytes) = s.buffer_bytes.checked_sub(private_copy_bytes) {
                s.buffer_bytes = bytes;
            }
        }
    }

    fn invalidate_reading_view(&mut self, reading_buf: BufferKey) {
        if let Some(buf) = self.buffers.get_mut(&reading_buf)
            && let BufferState::Reading { ref mut view, .. } = buf.state
        {
            *view = None;
        }
    }
}

fn surface_info(entry: &SurfaceEntry) -> SurfaceInfo {
    let (role, last_seq) = match entry.role {
        SurfaceRole::NoRole => (SurfaceRoleKind::NoRole, 0),
        SurfaceRole::AppView {
            view,
            width,
            height,
            private_copy_bytes,
            last_seq,
        } => (
            SurfaceRoleKind::AppView {
                view,
                width,
                height,
                private_copy_bytes,
            },
            last_seq,
        ),
        SurfaceRole::RoleLost { last_seq } => (SurfaceRoleKind::RoleLost, last_seq),
    };
    SurfaceInfo {
        session: entry.session,
        role,
        last_seq,
        pending: entry.pending.map(|p| p.buffer),
        reading: entry.reading,
    }
}

fn buffer_info(entry: &BufferEntry) -> BufferInfo {
    let status = match entry.state {
        BufferState::Writable => BufferStatus::Writable,
        BufferState::Committed { surface, seq, .. } => BufferStatus::Committed { surface, seq },
        BufferState::Reading {
            surface, view, seq, ..
        } => BufferStatus::Reading { surface, view, seq },
    };
    BufferInfo {
        session: entry.session,
        desc: entry.desc,
        status,
    }
}

fn damage_matches_desc(desc: BufferDesc, damage: &Damage) -> bool {
    let mut checked = Damage::new(desc);
    for rect in damage.rects() {
        checked.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    &checked == damage
}

fn merge_damage(desc: BufferDesc, old: &Damage, new: &Damage) -> Damage {
    let mut merged = Damage::new(desc);
    for rect in old.rects() {
        merged.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    for rect in new.rects() {
        merged.add(rect.x(), rect.y(), rect.width(), rect.height());
    }
    merged
}

fn format_ord(format: PixelFormat) -> u8 {
    match format {
        PixelFormat::Rgba8Premul => 0,
        PixelFormat::Xrgb8888 => 1,
        PixelFormat::Rgb565 => 2,
        PixelFormat::Argb8888Premul => 3,
        _ => 255,
    }
}

fn cmp_desc(a: BufferDesc, b: BufferDesc) -> Ordering {
    a.width()
        .cmp(&b.width())
        .then_with(|| a.height().cmp(&b.height()))
        .then_with(|| a.stride().cmp(&b.stride()))
        .then_with(|| format_ord(a.format()).cmp(&format_ord(b.format())))
}

fn cmp_damage(a: &Damage, b: &Damage) -> Ordering {
    for (xa, xb) in a.rects().iter().zip(b.rects().iter()) {
        let ord = xa
            .x()
            .cmp(&xb.x())
            .then_with(|| xa.y().cmp(&xb.y()))
            .then_with(|| xa.width().cmp(&xb.width()))
            .then_with(|| xa.height().cmp(&xb.height()));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.rects().len().cmp(&b.rects().len())
}
