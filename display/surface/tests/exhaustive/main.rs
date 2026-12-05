//! Bounded exhaustive exploration of `kosmo-surface` against an
//! independent reference model and properties P1–P5.
//!
//! Two roots are explored by BFS up to depth `STEPS = 6`:
//! - `exhaustive.tsv`: starting from the empty core (`Surfaces::new`),
//!   covering session/surface/buffer/view creation, monotonic key
//!   rejections, quota limits, and early lifecycle transitions.
//! - `lifecycle.tsv`: starting from a seeded active 2-session state
//!   (`s0` with `u0`/`v0`, `u1` (`NoRole`), `b0`, `b1`; `s1` with `u2`/`v1`,
//!   `b2`), deeply covering `Commit`, supersede `Commit`, `Latch`,
//!   `CompleteCopy`, `FailCopy`, `DetachAppView` and `DestroySurface`
//!   while `Committed`/`Reading`, `DestroyBuffer` rejections, quota
//!   overflows, and `CloseSession`.
//!
//! Run `write_vectors` when changing the core or scope:
//! ```sh
//! cargo test --locked --manifest-path display/Cargo.toml -p kosmo-surface --test exhaustive -- --ignored write_vectors
//! ```

mod model;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::time::Instant;

use kosmo_surface::{
    BufferKey, BufferStatus, Input, Limits, Outcome, Output, SessionKey, SessionQuotas, SurfaceKey,
    SurfaceRoleKind, Surfaces, ViewKey,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

use model::Model;
use record::{Action, CommitKind, Observed, Seen, action_token};

pub type Checked<T = ()> = Result<T, String>;

/// Number of client sessions in the bounded scope.
pub const SESSIONS: usize = 2;
/// Maximum surfaces per session in the scope (`1–2` surfaces/session:
/// `u0, u1` on `s0`; `u2` on `s1`).
pub const SURFACES_PER_SESSION: usize = 2;
/// Total distinct surface keys (`u0`, `u1`, `u2`).
pub const SURFACES: usize = 3;
/// Total distinct view keys (`v0`, `v1`, `v2`).
pub const VIEWS: usize = 3;
/// Maximum buffers per session in the quota (`1–3` buffer keys per
/// session: `b0, b1, b3` on `s0`; `b2` on `s1`).
pub const BUFFERS_QUOTA: usize = 2;
/// Total distinct buffer keys (`b0, b1, b2, b3`).
pub const BUFFERS: usize = 4;
/// Per-session surface quota.
pub const SURFACES_QUOTA: usize = 2;
/// Per-session view quota.
pub const VIEWS_QUOTA: usize = 2;
/// Size of each 8x8 `Rgba8Premul` client buffer and private copy: 256 B.
pub const BUFFER_BYTES_PER_UNIT: u64 = 256;
/// Per-session byte quota (`768` B): fits 1 view (256 B) + 2 buffers
/// (512 B), so attaching a 2nd view with 2 live buffers hits
/// `QuotaExceeded(BufferBytes)` until a buffer is destroyed.
pub const BYTES_QUOTA: u64 = 768;
/// Maximum BFS depth.
pub const STEPS: usize = 6;
/// Maximum combined transitions budget.
pub const MAX_COMBINED_TRANSITIONS: usize = 50_000;
/// Maximum combined TSV byte size budget (2 MB).
pub const MAX_COMBINED_BYTES: usize = 2_000_000;
/// States and transitions reached from the empty root.
pub const EXHAUSTIVE_STATES: usize = 497;
pub const EXHAUSTIVE_TRANSITIONS: usize = 7_656;
/// States and transitions reached from the seeded active 2-session root.
pub const LIFECYCLE_STATES: usize = 900;
pub const LIFECYCLE_TRANSITIONS: usize = 10_560;

const LIMITS: Limits = Limits {
    sessions: SESSIONS,
    default_quotas: SessionQuotas {
        surfaces: SURFACES_QUOTA,
        views: VIEWS_QUOTA,
        buffers: BUFFERS_QUOTA,
        buffer_bytes: BYTES_QUOTA,
    },
    max_quotas: SessionQuotas {
        surfaces: SURFACES_QUOTA,
        views: VIEWS_QUOTA,
        buffers: BUFFERS_QUOTA,
        buffer_bytes: BYTES_QUOTA,
    },
};

fn unit_desc() -> Checked<BufferDesc> {
    BufferDesc::new(8, 8, 32, PixelFormat::Rgba8Premul).map_err(|e| format!("{e:?}"))
}

fn wrong_desc() -> Checked<BufferDesc> {
    BufferDesc::new(4, 4, 16, PixelFormat::Rgba8Premul).map_err(|e| format!("{e:?}"))
}

fn unit_damage() -> Checked<Damage> {
    let desc = unit_desc()?;
    let mut d = Damage::new(desc);
    d.add(0, 0, 4, 4);
    Ok(d)
}

fn wrong_damage() -> Checked<Damage> {
    let desc = wrong_desc()?;
    let mut d = Damage::new(desc);
    d.add(0, 0, 2, 2);
    Ok(d)
}

fn session_key(idx: usize) -> SessionKey {
    SessionKey::new((idx + 1) as u64)
}

fn surface_key(idx: usize) -> SurfaceKey {
    SurfaceKey::new((idx + 1) as u64)
}

fn buffer_key(idx: usize) -> BufferKey {
    BufferKey::new((idx + 1) as u64)
}

fn view_key(idx: usize) -> ViewKey {
    ViewKey::new((idx + 1) as u64)
}

/// Fixed ordered action set for the empty-root exhaustive BFS.
pub fn exhaustive_actions() -> Vec<Action> {
    vec![
        Action::CreateSession(0),
        Action::CreateSession(1),
        Action::CreateSurface {
            session: 0,
            surface: 0,
        },
        Action::CreateSurface {
            session: 0,
            surface: 1,
        },
        Action::CreateSurface {
            session: 1,
            surface: 2,
        },
        Action::AttachAppView {
            session: 0,
            surface: 0,
            view: 0,
        },
        Action::AttachAppView {
            session: 1,
            surface: 2,
            view: 1,
        },
        Action::AttachAppView {
            session: 0,
            surface: 1,
            view: 2,
        },
        Action::CreateBuffer {
            session: 0,
            buffer: 0,
        },
        Action::CreateBuffer {
            session: 0,
            buffer: 1,
        },
        Action::CreateBuffer {
            session: 1,
            buffer: 2,
        },
        Action::CreateBuffer {
            session: 0,
            buffer: 3,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::Next,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 1,
            kind: CommitKind::Next,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::Stale,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::BadDamage,
        },
        Action::Commit {
            session: 1,
            surface: 2,
            buffer: 2,
            kind: CommitKind::Next,
        },
        Action::Latch(0),
        Action::Latch(2),
        Action::CompleteCopy(0),
        Action::CompleteCopy(1),
        Action::CompleteCopy(2),
        Action::FailCopy(0),
        Action::FailCopy(2),
        Action::DetachAppView {
            session: 0,
            surface: 0,
        },
        Action::DestroyBuffer {
            session: 0,
            buffer: 0,
        },
        Action::DestroySurface {
            session: 0,
            surface: 0,
        },
        Action::CloseSession(0),
        Action::CloseSession(1),
    ]
}

/// Fixed ordered action set for the seeded active 2-session lifecycle BFS.
pub fn lifecycle_actions() -> Vec<Action> {
    vec![
        Action::CreateBuffer {
            session: 0,
            buffer: 3,
        },
        Action::AttachAppView {
            session: 0,
            surface: 1,
            view: 2,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::Next,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 1,
            kind: CommitKind::Next,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::Stale,
        },
        Action::Commit {
            session: 0,
            surface: 0,
            buffer: 0,
            kind: CommitKind::BadDamage,
        },
        Action::Commit {
            session: 1,
            surface: 2,
            buffer: 2,
            kind: CommitKind::Next,
        },
        Action::Latch(0),
        Action::Latch(2),
        Action::CompleteCopy(0),
        Action::CompleteCopy(1),
        Action::CompleteCopy(2),
        Action::FailCopy(0),
        Action::FailCopy(2),
        Action::DetachAppView {
            session: 0,
            surface: 0,
        },
        Action::DestroyBuffer {
            session: 0,
            buffer: 0,
        },
        Action::DestroyBuffer {
            session: 0,
            buffer: 1,
        },
        Action::DestroySurface {
            session: 0,
            surface: 0,
        },
        Action::CloseSession(0),
        Action::CloseSession(1),
    ]
}

fn input_for(action: Action, core: &Surfaces) -> Checked<Input> {
    Ok(match action {
        Action::CreateSession(s) => Input::CreateSession {
            session: session_key(s),
            quotas: None,
        },
        Action::CreateBuffer { session, buffer } => Input::CreateBuffer {
            session: session_key(session),
            buffer: buffer_key(buffer),
            desc: unit_desc()?,
        },
        Action::CreateSurface { session, surface } => Input::CreateSurface {
            session: session_key(session),
            surface: surface_key(surface),
        },
        Action::AttachAppView {
            session,
            surface,
            view,
        } => Input::AttachAppView {
            session: session_key(session),
            surface: surface_key(surface),
            view: view_key(view),
            width: 8,
            height: 8,
        },
        Action::Commit {
            session,
            surface,
            buffer,
            kind,
        } => {
            let last_seq = core.surface(surface_key(surface)).map_or(0, |s| s.last_seq);
            let seq = match kind {
                CommitKind::Stale => last_seq,
                CommitKind::Next | CommitKind::BadDamage => last_seq + 1,
            };
            let damage = match kind {
                CommitKind::BadDamage => wrong_damage()?,
                CommitKind::Next | CommitKind::Stale => unit_damage()?,
            };
            Input::Commit {
                session: session_key(session),
                surface: surface_key(surface),
                seq,
                buffer: buffer_key(buffer),
                damage,
            }
        }
        Action::Latch(u) => Input::Latch {
            surface: surface_key(u),
        },
        Action::CompleteCopy(b) => Input::CompleteCopy {
            buffer: buffer_key(b),
        },
        Action::FailCopy(b) => Input::FailCopy {
            buffer: buffer_key(b),
        },
        Action::DetachAppView { session, surface } => Input::DetachAppView {
            session: session_key(session),
            surface: surface_key(surface),
        },
        Action::DestroyBuffer { session, buffer } => Input::DestroyBuffer {
            session: session_key(session),
            buffer: buffer_key(buffer),
        },
        Action::DestroySurface { session, surface } => Input::DestroySurface {
            session: session_key(session),
            surface: surface_key(surface),
        },
        Action::CloseSession(s) => Input::CloseSession {
            session: session_key(s),
        },
    })
}

fn empty_root() -> Checked<(Surfaces, Model)> {
    let core = Surfaces::new(LIMITS).map_err(|e| format!("{e:?}"))?;
    let model = Model::empty();
    Ok((core, model))
}

fn lifecycle_root() -> Checked<(Surfaces, Model)> {
    let (mut core, mut model) = empty_root()?;
    let setup = [
        Action::CreateSession(0),
        Action::CreateSession(1),
        Action::CreateSurface {
            session: 0,
            surface: 0,
        },
        Action::CreateSurface {
            session: 0,
            surface: 1,
        },
        Action::CreateSurface {
            session: 1,
            surface: 2,
        },
        Action::AttachAppView {
            session: 0,
            surface: 0,
            view: 0,
        },
        Action::AttachAppView {
            session: 1,
            surface: 2,
            view: 1,
        },
        Action::CreateBuffer {
            session: 0,
            buffer: 0,
        },
        Action::CreateBuffer {
            session: 0,
            buffer: 1,
        },
        Action::CreateBuffer {
            session: 1,
            buffer: 2,
        },
    ];
    for act in setup {
        let inp = input_for(act, &core)?;
        let out = core.step(inp);
        let m_out = model.step(act)?;
        if record::seen(&out)? != m_out || !matches!(out, Outcome::Accepted(_)) {
            return Err(format!("lifecycle setup failed on {act:?}: {out:?}"));
        }
    }
    Ok((core, model))
}

/// P1: Every successful `Commit` yields exactly one `Released` (via
/// supersede, detach, surface destroy, or `CompleteCopy`) or becomes void
/// on `CloseSession` / `FailCopy` (zero lost, zero duplicate).
fn check_p1_commit_release_accounting(
    before: &Surfaces,
    action: Action,
    input: Input,
    outcome: &Outcome,
    after: &Surfaces,
) -> Checked {
    let mut outstanding: BTreeMap<BufferKey, (SessionKey, SurfaceKey, u64)> = BTreeMap::new();
    for (b, info) in before.buffers() {
        match info.status {
            BufferStatus::Committed { surface, seq }
            | BufferStatus::Reading { surface, seq, .. } => {
                outstanding.insert(b, (info.session, surface, seq));
            }
            BufferStatus::Writable => {}
        }
    }

    if let Outcome::Accepted(outputs) = outcome {
        for out in outputs {
            if let Output::Released {
                session,
                buffer,
                seq,
            } = *out
            {
                let removed = outstanding.remove(&buffer);
                if removed != Some((session, removed.map_or(SurfaceKey::new(0), |x| x.1), seq)) {
                    return Err(format!(
                        "P1: unexpected or duplicate Released {out:?} (had {removed:?})"
                    ));
                }
            }
        }
        match input {
            Input::Commit {
                session,
                surface,
                seq,
                buffer,
                ..
            } => {
                if outstanding
                    .insert(buffer, (session, surface, seq))
                    .is_some()
                {
                    return Err(format!(
                        "P1: committed buffer {buffer:?} was already outstanding"
                    ));
                }
            }
            Input::CloseSession { session } => {
                outstanding.retain(|_, (s, _, _)| *s != session);
            }
            Input::FailCopy { .. } => {
                if let Some(Output::BufferFault { session, .. }) = outputs.first() {
                    outstanding.retain(|_, (s, _, _)| *s != *session);
                }
            }
            _ => {}
        }
    } else if after != before {
        return Err(format!("rejected {action:?} mutated state"));
    }

    let mut actual: BTreeMap<BufferKey, (SessionKey, SurfaceKey, u64)> = BTreeMap::new();
    for (b, info) in after.buffers() {
        match info.status {
            BufferStatus::Committed { surface, seq }
            | BufferStatus::Reading { surface, seq, .. } => {
                actual.insert(b, (info.session, surface, seq));
            }
            BufferStatus::Writable => {}
        }
    }
    if outstanding != actual {
        return Err(format!(
            "P1: outstanding commit accounting mismatch: expected {outstanding:?}, actual {actual:?}"
        ));
    }
    Ok(())
}

fn check_session_teardown_complete(session: SessionKey, after: &Surfaces, label: &str) -> Checked {
    if after.is_open(session) {
        return Err(format!("P2: {label} session {session:?} remained open"));
    }
    for (u, s_info) in after.surfaces() {
        if s_info.session == session {
            return Err(format!("P2: {label} session surface {u:?} remained"));
        }
    }
    for (b, b_info) in after.buffers() {
        if b_info.session == session {
            return Err(format!("P2: {label} session buffer {b:?} remained"));
        }
    }
    Ok(())
}

/// P2: After `Released` or session teardown, buffer is nowhere in `Reading`
/// or pending slots (and `after` holds no objects of a closed session).
fn check_p2_no_access_after_release_or_close(
    input: Input,
    outcome: &Outcome,
    after: &Surfaces,
) -> Checked {
    let Outcome::Accepted(outputs) = outcome else {
        return Ok(());
    };
    if let Input::CloseSession { session } = input {
        check_session_teardown_complete(session, after, "closed")?;
    }
    for out in outputs {
        match *out {
            Output::Released { buffer, .. } => {
                let info = after
                    .buffer(buffer)
                    .ok_or_else(|| format!("P2: released buffer {buffer:?} vanished"))?;
                if info.status != BufferStatus::Writable {
                    return Err(format!(
                        "P2: released buffer {buffer:?} not Writable: {:?}",
                        info.status
                    ));
                }
                for (u, s_info) in after.surfaces() {
                    if s_info.pending == Some(buffer) || s_info.reading == Some(buffer) {
                        return Err(format!(
                            "P2: released buffer {buffer:?} still referenced on surface {u:?}"
                        ));
                    }
                }
            }
            Output::BufferFault { session, .. } => {
                check_session_teardown_complete(session, after, "faulted")?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// P3: At any step, any buffer is held by at most 1 pending `Committed`
/// slot OR 1 `Reading` step (never both, never two surfaces).
fn check_p3_single_exclusive_holder(after: &Surfaces) -> Checked {
    let mut holders: BTreeMap<BufferKey, (SurfaceKey, bool)> = BTreeMap::new();
    for (u, s_info) in after.surfaces() {
        if let Some(p) = s_info.pending {
            if holders.insert(p, (u, false)).is_some() {
                return Err(format!("P3: buffer {p:?} held by multiple surfaces"));
            }
            let b_info = after
                .buffer(p)
                .ok_or_else(|| format!("P3: pending buffer {p:?} missing"))?;
            if !matches!(b_info.status, BufferStatus::Committed { surface, .. } if surface == u) {
                return Err(format!(
                    "P3: pending {p:?} status mismatch {:?}",
                    b_info.status
                ));
            }
        }
        if let Some(r) = s_info.reading {
            if holders.insert(r, (u, true)).is_some() {
                return Err(format!("P3: buffer {r:?} both pending and reading"));
            }
            let b_info = after
                .buffer(r)
                .ok_or_else(|| format!("P3: reading buffer {r:?} missing"))?;
            if !matches!(b_info.status, BufferStatus::Reading { surface, .. } if surface == u) {
                return Err(format!(
                    "P3: reading {r:?} status mismatch {:?}",
                    b_info.status
                ));
            }
        }
    }
    for (b, b_info) in after.buffers() {
        match b_info.status {
            BufferStatus::Writable => {
                if holders.contains_key(&b) {
                    return Err(format!("P3: writable buffer {b:?} still in surface slot"));
                }
            }
            BufferStatus::Committed { surface, .. } => {
                if holders.get(&b) != Some(&(surface, false)) {
                    return Err(format!(
                        "P3: committed buffer {b:?} missing from {surface:?}"
                    ));
                }
            }
            BufferStatus::Reading { surface, .. } => {
                // Note: if `surface` was destroyed mid-read, `surface` is gone
                // from `after.surfaces()` while `b` remains `Reading` until
                // `CompleteCopy`/`FailCopy`.
                if after.surface(surface).is_some() && holders.get(&b) != Some(&(surface, true)) {
                    return Err(format!("P3: reading buffer {b:?} missing from {surface:?}"));
                }
            }
        }
    }
    Ok(())
}

/// P4: Per-session counts and byte totals match live objects + private
/// copies, are within quotas, and sessions are isolated.
fn check_p4_quota_conservation(
    before: &Surfaces,
    input: Input,
    outcome: &Outcome,
    after: &Surfaces,
) -> Checked {
    for session in after.sessions() {
        let usage = after
            .session_usage(session)
            .ok_or_else(|| format!("P4: missing usage for {session:?}"))?;
        let mut live_surfaces = 0_usize;
        let mut live_views = 0_usize;
        let mut view_bytes = 0_u64;
        for (_, u) in after.surfaces() {
            if u.session == session {
                live_surfaces += 1;
                if let SurfaceRoleKind::AppView {
                    private_copy_bytes, ..
                } = u.role
                {
                    live_views += 1;
                    view_bytes += private_copy_bytes;
                }
            }
        }
        let mut live_buffers = 0_usize;
        let mut buf_bytes = 0_u64;
        for (_, b) in after.buffers() {
            if b.session == session {
                live_buffers += 1;
                buf_bytes += u64::from(b.desc.byte_len());
            }
        }
        let total_bytes = buf_bytes + view_bytes;
        if usage.surfaces != live_surfaces
            || usage.views != live_views
            || usage.buffers != live_buffers
            || usage.buffer_bytes != total_bytes
        {
            return Err(format!(
                "P4: usage mismatch for {session:?}: {usage:?} vs ({live_surfaces}, {live_views}, {live_buffers}, {total_bytes})"
            ));
        }
        if usage.surfaces > usage.quotas.surfaces
            || usage.views > usage.quotas.views
            || usage.buffers > usage.quotas.buffers
            || usage.buffer_bytes > usage.quotas.buffer_bytes
        {
            return Err(format!("P4: quota exceeded in live state: {usage:?}"));
        }
    }

    // Session isolation check: modifying session A leaves session B intact.
    if let Outcome::Accepted(outputs) = outcome {
        let affected_session = match input {
            Input::CreateSession { session, .. }
            | Input::CreateBuffer { session, .. }
            | Input::CreateSurface { session, .. }
            | Input::AttachAppView { session, .. }
            | Input::Commit { session, .. }
            | Input::DetachAppView { session, .. }
            | Input::DestroyBuffer { session, .. }
            | Input::DestroySurface { session, .. }
            | Input::CloseSession { session } => Some(session),
            Input::Latch { surface } => before.surface(surface).map(|u| u.session),
            Input::CompleteCopy { buffer } | Input::FailCopy { buffer } => {
                before.buffer(buffer).map(|b| b.session)
            }
        };
        if let Some(target) = affected_session {
            for s in before.sessions() {
                if s != target {
                    if after.session_usage(s) != before.session_usage(s) {
                        return Err(format!(
                            "P4: session {s:?} usage changed by op on {target:?}"
                        ));
                    }
                    let before_s: Vec<_> =
                        before.surfaces().filter(|(_, u)| u.session == s).collect();
                    let after_s: Vec<_> =
                        after.surfaces().filter(|(_, u)| u.session == s).collect();
                    if before_s != after_s {
                        return Err(format!(
                            "P4: session {s:?} surfaces changed by op on {target:?}"
                        ));
                    }
                    let before_b: Vec<_> =
                        before.buffers().filter(|(_, b)| b.session == s).collect();
                    let after_b: Vec<_> = after.buffers().filter(|(_, b)| b.session == s).collect();
                    if before_b != after_b {
                        return Err(format!(
                            "P4: session {s:?} buffers changed by op on {target:?}"
                        ));
                    }
                }
            }
        }
        let _ = outputs;
    }
    Ok(())
}

struct Transition {
    from: usize,
    action: Action,
    seen: Seen,
    to: usize,
    observed: Observed,
}

struct Exploration {
    states: Vec<Surfaces>,
    transitions: Vec<Transition>,
}

fn explore(name: &str, root: (Surfaces, Model), actions: &[Action]) -> Checked<Exploration> {
    let (first, first_model) = root;
    if record::observed(&first)? != first_model.observed() {
        return Err(format!("{name}: root core and model differ"));
    }
    check_p3_single_exclusive_holder(&first)?;
    let mut known = BTreeMap::from([(first.clone(), 0)]);
    let mut known_models = BTreeMap::from([(first_model.clone(), 0)]);
    let mut states = vec![first];
    let mut models = vec![first_model];
    let mut transitions = Vec::new();
    let mut layer = vec![0];

    for _ in 0..STEPS {
        let mut next = Vec::new();
        for from in layer {
            for &action in actions {
                let before = states[from].clone();
                let mut after = before.clone();
                let input = input_for(action, &after)?;
                let outcome = after.step(input);

                check_p1_commit_release_accounting(&before, action, input, &outcome, &after)?;
                check_p2_no_access_after_release_or_close(input, &outcome, &after)?;
                check_p3_single_exclusive_holder(&after)?;
                check_p4_quota_conservation(&before, input, &outcome, &after)?;

                // P5: reference model step and projection match element-for-element.
                let seen = record::seen(&outcome)?;
                let observed = record::observed(&after)?;
                let mut model = models[from].clone();
                let expected = model.step(action)?;
                if seen != expected {
                    return Err(format!(
                        "{name} from {from} on {action:?}: core gave {} vs model {}",
                        seen.tokens(),
                        expected.tokens()
                    ));
                }
                if observed != model.observed() {
                    return Err(format!(
                        "{name} from {from} on {action:?}: core at {} vs model at {}",
                        observed.tokens(),
                        model.observed().tokens()
                    ));
                }

                let to = match known.get(&after) {
                    Some(&to) => {
                        if models[to] != model {
                            return Err(format!(
                                "{name} from {from} on {action:?}: core reached {to}, model did not"
                            ));
                        }
                        to
                    }
                    None => {
                        let to = states.len();
                        if known_models.insert(model.clone(), to).is_some() {
                            return Err(format!(
                                "{name} from {from} on {action:?}: model reached existing state, core did not"
                            ));
                        }
                        known.insert(after.clone(), to);
                        states.push(after);
                        models.push(model);
                        next.push(to);
                        to
                    }
                };
                transitions.push(Transition {
                    from,
                    action,
                    seen,
                    to,
                    observed,
                });
            }
        }
        layer = next;
    }

    Ok(Exploration {
        states,
        transitions,
    })
}

const HEADER: &str = "id\tfrom\tinput\toutputs\tto\tobserved";
const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
const EXHAUSTIVE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/exhaustive.tsv");
const LIFECYCLE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/lifecycle.tsv");

fn render_tsv(exploration: &Exploration) -> Checked<String> {
    let mut text = format!("{HEADER}\n");
    for (idx, tr) in exploration.transitions.iter().enumerate() {
        let id = idx + 1;
        writeln!(
            text,
            "{id}\t{}\t{}\t{}\t{}\t{}",
            tr.from,
            action_token(tr.action),
            tr.seen.tokens(),
            tr.to,
            tr.observed.tokens()
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(text)
}

fn compare_tsv(path: &str, file: &[u8], computed: &str) -> Checked {
    if file == computed.as_bytes() {
        return Ok(());
    }
    let file_str = String::from_utf8_lossy(file);
    let mut old = file_str.split_inclusive('\n');
    let mut new = computed.split_inclusive('\n');
    for line_no in 1.. {
        match (new.next(), old.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                return Err(format!(
                    "{path}: line {line_no} differs: computed {a:?}, file {b:?}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn scope_constants_are_consistent() {
    assert_eq!(SESSIONS, 2);
    assert_eq!(SURFACES_PER_SESSION, 2);
    assert_eq!(BUFFERS_QUOTA, 2);
    assert_eq!(STEPS, 6);
    assert_eq!(BYTES_QUOTA, 768);
    assert_eq!(
        BTreeSet::from_iter(exhaustive_actions().into_iter().map(action_token)).len(),
        exhaustive_actions().len()
    );
    assert_eq!(
        BTreeSet::from_iter(lifecycle_actions().into_iter().map(action_token)).len(),
        lifecycle_actions().len()
    );
}

#[test]
fn exhaustive_and_lifecycle_keep_p1_to_p5_and_match_vectors() -> Checked {
    let start = Instant::now();
    let exh = explore("exhaustive", empty_root()?, &exhaustive_actions())?;
    let life = explore("lifecycle", lifecycle_root()?, &lifecycle_actions())?;
    let elapsed = start.elapsed();

    assert_eq!(exh.states.len(), EXHAUSTIVE_STATES);
    assert_eq!(exh.transitions.len(), EXHAUSTIVE_TRANSITIONS);
    assert_eq!(life.states.len(), LIFECYCLE_STATES);
    assert_eq!(life.transitions.len(), LIFECYCLE_TRANSITIONS);

    let combined_transitions = exh.transitions.len() + life.transitions.len();
    assert!(
        combined_transitions <= MAX_COMBINED_TRANSITIONS,
        "combined transitions {combined_transitions} > {MAX_COMBINED_TRANSITIONS}"
    );

    let exh_tsv = render_tsv(&exh)?;
    let life_tsv = render_tsv(&life)?;
    let combined_bytes = exh_tsv.len() + life_tsv.len();
    assert!(
        combined_bytes < MAX_COMBINED_BYTES,
        "combined TSV size {combined_bytes} >= {MAX_COMBINED_BYTES}"
    );
    assert!(
        elapsed.as_secs_f64() < 10.0,
        "exhaustive BFS took {:.2}s (budget < 10s)",
        elapsed.as_secs_f64()
    );

    let exh_file = fs::read(EXHAUSTIVE_PATH)
        .map_err(|e| format!("{EXHAUSTIVE_PATH}: {e}; run `write_vectors` to generate"))?;
    let life_file = fs::read(LIFECYCLE_PATH)
        .map_err(|e| format!("{LIFECYCLE_PATH}: {e}; run `write_vectors` to generate"))?;
    compare_tsv(EXHAUSTIVE_PATH, &exh_file, &exh_tsv)?;
    compare_tsv(LIFECYCLE_PATH, &life_file, &life_tsv)?;
    Ok(())
}

#[test]
#[ignore = "writes exhaustive.tsv and lifecycle.tsv; run after changing kosmo-surface or scope"]
fn write_vectors() -> Checked {
    let exh = explore("exhaustive", empty_root()?, &exhaustive_actions())?;
    let life = explore("lifecycle", lifecycle_root()?, &lifecycle_actions())?;
    let exh_tsv = render_tsv(&exh)?;
    let life_tsv = render_tsv(&life)?;
    fs::create_dir_all(VECTOR_DIR).map_err(|e| format!("{VECTOR_DIR}: {e}"))?;
    fs::write(EXHAUSTIVE_PATH, &exh_tsv).map_err(|e| format!("{EXHAUSTIVE_PATH}: {e}"))?;
    fs::write(LIFECYCLE_PATH, &life_tsv).map_err(|e| format!("{LIFECYCLE_PATH}: {e}"))?;
    println!(
        "exhaustive: {} states, {} transitions, {} bytes",
        exh.states.len(),
        exh.transitions.len(),
        exh_tsv.len()
    );
    println!(
        "lifecycle: {} states, {} transitions, {} bytes",
        life.states.len(),
        life.transitions.len(),
        life_tsv.len()
    );
    Ok(())
}
