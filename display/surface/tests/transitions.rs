//! Integration tests for all surface and buffer lifecycle transitions
//! (`CreateSession`, `CreateBuffer`, `CreateSurface`, `AttachAppView`,
//! `Commit`, supersede `Commit`, `Latch`, `CompleteCopy`, `FailCopy`,
//! `DetachAppView`, `DestroyBuffer`, `DestroySurface`, `CloseSession`),
//! verifying both positive paths and rejections with unchanged state.

mod support;

use kosmo_surface::{
    BUFFER_FAULT_CODE, BufferStatus, Limits, Output, QuotaKind, Rejection, SessionQuotas,
    SurfaceRoleKind,
};
use kosmo_types::{BufferDesc, Damage, MAX_BUFFER_SIDE, MAX_DAMAGE_RECTS, PixelFormat};
use support::{
    Checked, accept, accept_all, assert_rejected, attach_view, buffer, close_session, commit,
    complete_copy, core, core_with, create_buffer, create_session, create_session_with,
    create_surface, destroy_buffer, destroy_surface, detach_view, fail_copy, full_damage, latch,
    rect_damage, rgba_desc, session, surface, view,
};

#[test]
fn s01_create_session_positive_initializes_zero_counts() -> Checked {
    let mut c = core()?;
    let outputs = accept(&mut c, create_session(1))?;
    assert!(outputs.is_empty());
    assert!(c.is_open(session(1)));
    let usage = c.session_usage(session(1)).ok_or("missing session 1")?;
    assert_eq!(usage.quotas, SessionQuotas::DEFAULT);
    assert_eq!(
        (
            usage.surfaces,
            usage.views,
            usage.buffers,
            usage.buffer_bytes
        ),
        (0, 0, 0, 0)
    );
    Ok(())
}

#[test]
fn s01_create_session_negative_rejects_duplicate_monotonic_and_full() -> Checked {
    let mut c = core_with(Limits {
        sessions: 1,
        ..Limits::DEFAULT
    })?;
    accept(&mut c, create_session(10))?;
    assert_rejected(&mut c, create_session(10), Rejection::SessionKeyNotGreater)?;
    assert_rejected(&mut c, create_session(5), Rejection::SessionKeyNotGreater)?;
    assert_rejected(&mut c, create_session(11), Rejection::SessionsFull)?;

    let mut c2 = core()?;
    let zero_quotas = SessionQuotas {
        buffers: 0,
        ..SessionQuotas::DEFAULT
    };
    assert_rejected(
        &mut c2,
        create_session_with(1, zero_quotas),
        Rejection::InvalidQuotas,
    )?;
    let too_high = SessionQuotas {
        buffers: SessionQuotas::DEFAULT.buffers + 1,
        ..SessionQuotas::DEFAULT
    };
    assert_rejected(
        &mut c2,
        create_session_with(1, too_high),
        Rejection::QuotaExceedsCeiling,
    )?;
    Ok(())
}

#[test]
fn s02_create_buffer_positive_registers_writable_and_charges_quota() -> Checked {
    let mut c = core()?;
    accept(&mut c, create_session(1))?;
    let desc = BufferDesc::new(8, 4, 32, PixelFormat::Rgba8Premul).map_err(|e| format!("{e:?}"))?;
    let outputs = accept(&mut c, create_buffer(1, 1, desc))?;
    assert!(outputs.is_empty());

    let info = c.buffer(buffer(1)).ok_or("missing buffer 1")?;
    assert_eq!(info.session, session(1));
    assert_eq!(info.desc, desc);
    assert_eq!(info.status, BufferStatus::Writable);

    let usage = c.session_usage(session(1)).ok_or("missing session 1")?;
    assert_eq!(usage.buffers, 1);
    assert_eq!(usage.buffer_bytes, u64::from(desc.byte_len()));
    Ok(())
}

#[test]
fn s02_create_buffer_negative_rejects_bad_key_unknown_session_and_quotas() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(4, 4)?;
    assert_rejected(
        &mut c,
        create_buffer(99, 1, desc),
        Rejection::UnknownSession,
    )?;

    accept(&mut c, create_session(1))?;
    accept(&mut c, create_buffer(1, 5, desc))?;
    assert_rejected(
        &mut c,
        create_buffer(1, 5, desc),
        Rejection::BufferKeyNotGreater,
    )?;
    assert_rejected(
        &mut c,
        create_buffer(1, 4, desc),
        Rejection::BufferKeyNotGreater,
    )?;

    let count_limited = SessionQuotas {
        buffers: 1,
        buffer_bytes: 128,
        ..SessionQuotas::DEFAULT
    };
    accept(&mut c, create_session_with(2, count_limited))?;
    accept(&mut c, create_buffer(2, 6, desc))?;
    assert_rejected(
        &mut c,
        create_buffer(2, 7, desc),
        Rejection::QuotaExceeded(QuotaKind::Buffers),
    )?;

    let byte_limited = SessionQuotas {
        buffers: 4,
        buffer_bytes: 96,
        ..SessionQuotas::DEFAULT
    };
    accept(&mut c, create_session_with(3, byte_limited))?;
    accept(&mut c, create_buffer(3, 8, desc))?;
    assert_rejected(
        &mut c,
        create_buffer(3, 9, desc),
        Rejection::QuotaExceeded(QuotaKind::BufferBytes),
    )?;
    Ok(())
}

#[test]
fn s03_create_surface_positive_starts_with_no_role() -> Checked {
    let mut c = core()?;
    accept(&mut c, create_session(1))?;
    let outputs = accept(&mut c, create_surface(1, 1))?;
    assert!(outputs.is_empty());
    let info = c.surface(surface(1)).ok_or("missing surface 1")?;
    assert_eq!(info.session, session(1));
    assert_eq!(info.role, SurfaceRoleKind::NoRole);
    assert_eq!(info.pending, None);
    assert_eq!(info.reading, None);
    assert_eq!(c.session_usage(session(1)).map(|u| u.surfaces), Some(1));
    Ok(())
}

#[test]
fn s03_create_surface_negative_rejects_bad_key_unknown_session_and_quota() -> Checked {
    let mut c = core()?;
    assert_rejected(&mut c, create_surface(1, 1), Rejection::UnknownSession)?;
    let quotas = SessionQuotas {
        surfaces: 1,
        ..SessionQuotas::DEFAULT
    };
    accept(&mut c, create_session_with(1, quotas))?;
    accept(&mut c, create_surface(1, 3))?;
    assert_rejected(
        &mut c,
        create_surface(1, 3),
        Rejection::SurfaceKeyNotGreater,
    )?;
    assert_rejected(
        &mut c,
        create_surface(1, 2),
        Rejection::SurfaceKeyNotGreater,
    )?;
    assert_rejected(
        &mut c,
        create_surface(1, 4),
        Rejection::QuotaExceeded(QuotaKind::Surfaces),
    )?;
    Ok(())
}

#[test]
fn s04_attach_app_view_positive_transitions_no_role_and_charges_private_bytes() -> Checked {
    let mut c = core()?;
    accept_all(&mut c, [create_session(1), create_surface(1, 1)])?;
    let outputs = accept(&mut c, attach_view(1, 1, 1, 100, 50))?;
    assert!(outputs.is_empty());

    let info = c.surface(surface(1)).ok_or("missing surface 1")?;
    assert_eq!(
        info.role,
        SurfaceRoleKind::AppView {
            view: view(1),
            width: 100,
            height: 50,
            private_copy_bytes: 20_000,
        }
    );
    let usage = c.session_usage(session(1)).ok_or("missing session 1")?;
    assert_eq!(usage.views, 1);
    assert_eq!(usage.buffer_bytes, 20_000);
    Ok(())
}

#[test]
fn s04_attach_app_view_negative_rejects_invalid_roles_sizes_keys_and_quotas() -> Checked {
    let mut c = core()?;
    let quotas = SessionQuotas {
        views: 1,
        ..SessionQuotas::DEFAULT
    };
    accept_all(
        &mut c,
        [
            create_session_with(1, quotas),
            create_session(2),
            create_surface(1, 1),
            create_surface(1, 2),
            create_surface(2, 3),
        ],
    )?;

    // Invalid logical dimensions.
    assert_rejected(
        &mut c,
        attach_view(1, 1, 1, 0, 10),
        Rejection::InvalidViewSize,
    )?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 1, MAX_BUFFER_SIDE + 1, 1),
        Rejection::InvalidViewSize,
    )?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 1, 8_192, 8_192),
        Rejection::InvalidViewSize,
    )?;

    // Wrong session & unknown surface.
    assert_rejected(
        &mut c,
        attach_view(1, 3, 1, 10, 10),
        Rejection::WrongSession,
    )?;
    assert_rejected(
        &mut c,
        attach_view(1, 99, 1, 10, 10),
        Rejection::UnknownSurface,
    )?;

    // Attach to surface 1, then reject re-attach and view quota overflow.
    accept(&mut c, attach_view(1, 1, 5, 10, 10))?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 5, 10, 10),
        Rejection::ViewKeyNotGreater,
    )?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 6, 10, 10),
        Rejection::SurfaceAlreadyHasRole,
    )?;
    assert_rejected(
        &mut c,
        attach_view(1, 2, 6, 10, 10),
        Rejection::QuotaExceeded(QuotaKind::Views),
    )?;

    // Detach surface 1 -> RoleLost, cannot re-attach.
    accept(&mut c, detach_view(1, 1))?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 7, 10, 10),
        Rejection::SurfaceRoleLost,
    )?;
    Ok(())
}

#[test]
fn s05_commit_positive_sets_pending_and_committed_state() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(16, 16)?;
    let dmg = rect_damage(desc, 2, 3, 4, 5);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 16, 16),
            create_buffer(1, 1, desc),
        ],
    )?;
    let outputs = accept(&mut c, commit(1, 1, 1, 1, dmg))?;
    assert!(outputs.is_empty());

    let s_info = c.surface(surface(1)).ok_or("missing surface 1")?;
    assert_eq!(s_info.last_seq, 1);
    assert_eq!(s_info.pending, Some(buffer(1)));
    let b_info = c.buffer(buffer(1)).ok_or("missing buffer 1")?;
    assert_eq!(
        b_info.status,
        BufferStatus::Committed {
            surface: surface(1),
            seq: 1,
        }
    );
    Ok(())
}

#[test]
fn s05_commit_negative_rejects_role_seq_cross_session_non_writable_and_damage_mismatch() -> Checked
{
    let mut c = core()?;
    let desc = rgba_desc(16, 16)?;
    let other_desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    let wrong_dmg = full_damage(other_desc);

    accept_all(
        &mut c,
        [
            create_session(1),
            create_session(2),
            create_surface(1, 1),
            create_surface(1, 2),
            create_buffer(1, 1, desc),
            create_buffer(2, 2, desc),
        ],
    )?;

    // NoRole surface.
    assert_rejected(&mut c, commit(1, 1, 1, 1, dmg), Rejection::SurfaceHasNoRole)?;

    accept(&mut c, attach_view(1, 1, 1, 16, 16))?;
    // seq == 0 rejected.
    assert_rejected(&mut c, commit(1, 1, 0, 1, dmg), Rejection::SeqNotGreater)?;
    // Cross-session buffer.
    assert_rejected(&mut c, commit(1, 1, 1, 2, dmg), Rejection::WrongSession)?;
    // Damage mismatch (dimensions differ from buffer desc).
    assert_rejected(
        &mut c,
        commit(1, 1, 1, 1, wrong_dmg),
        Rejection::DamageMismatch,
    )?;

    // Commit seq 1, then seq 1 again is rejected.
    accept(&mut c, commit(1, 1, 1, 1, dmg))?;
    assert_rejected(&mut c, commit(1, 1, 1, 1, dmg), Rejection::SeqNotGreater)?;

    // RoleLost surface rejected.
    accept(&mut c, attach_view(1, 2, 2, 16, 16))?;
    accept(&mut c, detach_view(1, 2))?;
    assert_rejected(&mut c, commit(1, 2, 1, 1, dmg), Rejection::SurfaceRoleLost)?;
    Ok(())
}

#[test]
fn s06_supersede_commit_positive_releases_unread_and_merges_damage_within_bound() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(64, 64)?;
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 64, 64),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
        ],
    )?;

    // Put MAX_DAMAGE_RECTS rects in first commit, then 1 more in superseding commit.
    let mut dmg1 = Damage::new(desc);
    for i in 0..u32::try_from(MAX_DAMAGE_RECTS).map_err(|e| format!("{e:?}"))? {
        dmg1.add(i * 2, 0, 1, 1);
    }
    let dmg2 = rect_damage(desc, 40, 10, 4, 4);
    accept(&mut c, commit(1, 1, 1, 1, dmg1))?;
    let outputs = accept(&mut c, commit(1, 1, 2, 2, dmg2))?;
    assert_eq!(
        outputs,
        [Output::Released {
            session: session(1),
            buffer: buffer(1),
            seq: 1,
        }]
    );
    assert_eq!(
        c.buffer(buffer(1)).map(|b| b.status),
        Some(BufferStatus::Writable)
    );
    assert_eq!(
        c.buffer(buffer(2)).map(|b| b.status),
        Some(BufferStatus::Committed {
            surface: surface(1),
            seq: 2,
        })
    );

    // Latching reveals the merged damage, collapsed to the bounding box.
    let latch_out = accept(&mut c, latch(1))?;
    assert_eq!(latch_out.len(), 1);
    if let Output::CopyTask { damage, .. } = latch_out[0] {
        assert_eq!(damage.rects().len(), 1);
        let r = damage.rects()[0];
        assert_eq!((r.x(), r.y(), r.width(), r.height()), (0, 0, 44, 14));
    } else {
        return Err("expected CopyTask".to_string());
    }
    Ok(())
}

#[test]
fn s06_supersede_commit_negative_rejects_self_overwrite_of_committed_or_reading_buffer() -> Checked
{
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            commit(1, 1, 1, 1, dmg),
        ],
    )?;

    // Self-supersede while Committed.
    assert_rejected(
        &mut c,
        commit(1, 1, 2, 1, dmg),
        Rejection::BufferNotWritable,
    )?;

    // Self-supersede while Reading.
    accept(&mut c, latch(1))?;
    assert_rejected(
        &mut c,
        commit(1, 1, 2, 1, dmg),
        Rejection::BufferNotWritable,
    )?;
    Ok(())
}

#[test]
fn s07_latch_positive_moves_pending_to_reading_and_emits_copy_task() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(16, 16)?;
    let dmg = rect_damage(desc, 1, 2, 3, 4);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 16, 16),
            create_buffer(1, 1, desc),
            commit(1, 1, 1, 1, dmg),
        ],
    )?;
    let outputs = accept(&mut c, latch(1))?;
    assert_eq!(
        outputs,
        [Output::CopyTask {
            session: session(1),
            surface: surface(1),
            view: view(1),
            buffer: buffer(1),
            desc,
            damage: dmg,
        }]
    );
    let s_info = c.surface(surface(1)).ok_or("missing surface 1")?;
    assert_eq!(s_info.pending, None);
    assert_eq!(s_info.reading, Some(buffer(1)));
    assert_eq!(
        c.buffer(buffer(1)).map(|b| b.status),
        Some(BufferStatus::Reading {
            surface: surface(1),
            view: Some(view(1)),
            seq: 1,
        })
    );
    Ok(())
}

#[test]
fn s07_latch_negative_rejects_empty_pending_or_already_reading() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            create_surface(1, 2),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
        ],
    )?;

    assert_rejected(&mut c, latch(99), Rejection::UnknownSurface)?;
    assert_rejected(&mut c, latch(2), Rejection::SurfaceHasNoRole)?;
    assert_rejected(&mut c, latch(1), Rejection::NoPendingCommit)?;

    accept_all(
        &mut c,
        [commit(1, 1, 1, 1, dmg), latch(1), commit(1, 1, 2, 2, dmg)],
    )?;
    // Already Reading buffer 1; cannot latch buffer 2 until CompleteCopy.
    assert_rejected(&mut c, latch(1), Rejection::CopyInFlight)?;
    Ok(())
}

#[test]
fn s08_complete_copy_positive_releases_buffer_and_reports_view_validity() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            commit(1, 1, 1, 1, dmg),
            latch(1),
        ],
    )?;
    let outputs = accept(&mut c, complete_copy(1))?;
    assert_eq!(
        outputs,
        [
            Output::CopyCompleted {
                session: session(1),
                surface: surface(1),
                view: Some(view(1)),
                buffer: buffer(1),
                damage: dmg,
            },
            Output::Released {
                session: session(1),
                buffer: buffer(1),
                seq: 1,
            },
        ]
    );
    assert_eq!(
        c.buffer(buffer(1)).map(|b| b.status),
        Some(BufferStatus::Writable)
    );
    assert_eq!(c.surface(surface(1)).and_then(|s| s.reading), None);
    Ok(())
}

#[test]
fn s08_complete_copy_negative_rejects_non_reading_or_unknown_buffer() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
        ],
    )?;
    assert_rejected(&mut c, complete_copy(99), Rejection::UnknownBuffer)?;
    assert_rejected(&mut c, complete_copy(1), Rejection::BufferNotReading)?;
    accept(&mut c, commit(1, 1, 1, 1, dmg))?;
    assert_rejected(&mut c, complete_copy(1), Rejection::BufferNotReading)?;
    Ok(())
}

#[test]
fn s09_fail_copy_positive_emits_buffer_fault_72_and_closes_session() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_session(2),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
            create_buffer(2, 3, desc),
            commit(1, 1, 1, 1, dmg),
            latch(1),
            commit(1, 1, 2, 2, dmg),
        ],
    )?;
    let outputs = accept(&mut c, fail_copy(1))?;
    assert_eq!(
        outputs,
        [Output::BufferFault {
            session: session(1),
            buffer: buffer(1),
            code: BUFFER_FAULT_CODE,
        }]
    );
    assert_eq!(BUFFER_FAULT_CODE, 72);
    assert!(!c.is_open(session(1)));
    assert_eq!(c.surface(surface(1)), None);
    assert_eq!(c.buffer(buffer(1)), None);
    assert_eq!(c.buffer(buffer(2)), None);
    assert!(c.is_open(session(2)));
    assert_eq!(c.buffers().count(), 1);
    assert_rejected(&mut c, create_surface(1, 2), Rejection::UnknownSession)?;
    Ok(())
}

#[test]
fn s09_fail_copy_negative_rejects_non_reading_or_unknown_buffer() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
        ],
    )?;
    assert_rejected(&mut c, fail_copy(99), Rejection::UnknownBuffer)?;
    assert_rejected(&mut c, fail_copy(1), Rejection::BufferNotReading)?;
    accept(&mut c, commit(1, 1, 1, 1, dmg))?;
    assert_rejected(&mut c, fail_copy(1), Rejection::BufferNotReading)?;
    Ok(())
}

#[test]
fn s10_detach_app_view_positive_refunds_bytes_releases_pending_and_invalidates_reading() -> Checked
{
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            attach_view(1, 1, 1, 10, 10),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
            commit(1, 1, 1, 1, dmg),
            latch(1),
            commit(1, 1, 2, 2, dmg),
        ],
    )?;
    let outputs = accept(&mut c, detach_view(1, 1))?;
    assert_eq!(
        outputs,
        [Output::Released {
            session: session(1),
            buffer: buffer(2),
            seq: 2,
        }]
    );
    assert_eq!(
        c.surface(surface(1)).map(|s| s.role),
        Some(SurfaceRoleKind::RoleLost)
    );
    let usage = c.session_usage(session(1)).ok_or("missing session 1")?;
    assert_eq!(usage.views, 0);
    // Only the two buffers (2 * 256 = 512 bytes) remain charged.
    assert_eq!(usage.buffer_bytes, 512);

    // Completing the in-flight copy gives view: None and Released.
    let done = accept(&mut c, complete_copy(1))?;
    assert_eq!(
        done,
        [
            Output::CopyCompleted {
                session: session(1),
                surface: surface(1),
                view: None,
                buffer: buffer(1),
                damage: dmg,
            },
            Output::Released {
                session: session(1),
                buffer: buffer(1),
                seq: 1,
            },
        ]
    );
    Ok(())
}

#[test]
fn s10_detach_app_view_negative_rejects_no_role_role_lost_and_reattach() -> Checked {
    let mut c = core()?;
    accept_all(
        &mut c,
        [
            create_session(1),
            create_session(2),
            create_surface(1, 1),
            create_surface(2, 2),
        ],
    )?;
    assert_rejected(&mut c, detach_view(1, 1), Rejection::SurfaceHasNoRole)?;
    assert_rejected(&mut c, detach_view(1, 2), Rejection::WrongSession)?;
    assert_rejected(&mut c, detach_view(1, 99), Rejection::UnknownSurface)?;

    accept_all(&mut c, [attach_view(1, 1, 1, 4, 4), detach_view(1, 1)])?;
    assert_rejected(&mut c, detach_view(1, 1), Rejection::SurfaceRoleLost)?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 2, 4, 4),
        Rejection::SurfaceRoleLost,
    )?;
    Ok(())
}

#[test]
fn s11_destroy_buffer_and_surface_positive_refunds_and_keeps_reading_tracked() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_surface(1, 1),
            create_surface(1, 2),
            attach_view(1, 1, 1, 10, 10),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
            create_buffer(1, 3, desc),
        ],
    )?;

    // Destroy writable buffer 3.
    accept(&mut c, destroy_buffer(1, 3))?;
    assert_eq!(c.buffer(buffer(3)), None);
    assert_eq!(c.session_usage(session(1)).map(|u| u.buffers), Some(2));

    // Destroy NoRole surface 2.
    accept(&mut c, destroy_surface(1, 2))?;
    assert_eq!(c.surface(surface(2)), None);
    assert_eq!(c.session_usage(session(1)).map(|u| u.surfaces), Some(1));

    // Latch buffer 1 and commit buffer 2, then destroy surface 1.
    accept_all(
        &mut c,
        [commit(1, 1, 1, 1, dmg), latch(1), commit(1, 1, 2, 2, dmg)],
    )?;
    let out = accept(&mut c, destroy_surface(1, 1))?;
    assert_eq!(
        out,
        [Output::Released {
            session: session(1),
            buffer: buffer(2),
            seq: 2,
        }]
    );
    assert_eq!(c.surface(surface(1)), None);
    let usage = c.session_usage(session(1)).ok_or("missing session 1")?;
    assert_eq!(
        (
            usage.surfaces,
            usage.views,
            usage.buffers,
            usage.buffer_bytes,
        ),
        (0, 0, 2, 2 * u64::from(desc.byte_len()))
    );

    // Buffer 1 is still Reading until CompleteCopy.
    assert_rejected(&mut c, destroy_buffer(1, 1), Rejection::BufferNotWritable)?;
    let done = accept(&mut c, complete_copy(1))?;
    assert_eq!(
        done,
        [
            Output::CopyCompleted {
                session: session(1),
                surface: surface(1),
                view: None,
                buffer: buffer(1),
                damage: dmg,
            },
            Output::Released {
                session: session(1),
                buffer: buffer(1),
                seq: 1,
            },
        ]
    );
    accept(&mut c, destroy_buffer(1, 1))?;
    Ok(())
}

#[test]
fn s11_destroy_buffer_negative_rejects_committed_and_reading_buffers() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_session(2),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            create_buffer(2, 2, desc),
            commit(1, 1, 1, 1, dmg),
        ],
    )?;
    assert_rejected(&mut c, destroy_buffer(1, 2), Rejection::WrongSession)?;
    assert_rejected(&mut c, destroy_buffer(1, 99), Rejection::UnknownBuffer)?;
    assert_rejected(&mut c, destroy_buffer(1, 1), Rejection::BufferNotWritable)?;

    accept(&mut c, latch(1))?;
    assert_rejected(&mut c, destroy_buffer(1, 1), Rejection::BufferNotWritable)?;
    Ok(())
}

#[test]
fn s12_close_session_positive_clears_all_objects_with_no_released_events() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    let dmg = full_damage(desc);
    accept_all(
        &mut c,
        [
            create_session(1),
            create_session(2),
            create_surface(1, 1),
            attach_view(1, 1, 1, 8, 8),
            create_buffer(1, 1, desc),
            create_buffer(1, 2, desc),
            create_buffer(2, 3, desc),
            commit(1, 1, 1, 1, dmg),
            latch(1),
            commit(1, 1, 2, 2, dmg),
        ],
    )?;
    let out = accept(&mut c, close_session(1))?;
    assert!(out.is_empty());
    assert!(!c.is_open(session(1)));
    assert_eq!(c.surface(surface(1)), None);
    assert_eq!(c.buffer(buffer(1)), None);
    assert_eq!(c.buffer(buffer(2)), None);
    assert!(c.is_open(session(2)));
    assert_eq!(c.buffers().count(), 1);
    Ok(())
}

#[test]
fn s12_close_session_negative_rejects_closed_and_subsequent_ops() -> Checked {
    let mut c = core()?;
    let desc = rgba_desc(8, 8)?;
    assert_rejected(&mut c, close_session(1), Rejection::UnknownSession)?;
    accept_all(&mut c, [create_session(1), close_session(1)])?;
    assert_rejected(&mut c, close_session(1), Rejection::UnknownSession)?;
    assert_rejected(&mut c, create_surface(1, 1), Rejection::UnknownSession)?;
    assert_rejected(&mut c, create_buffer(1, 1, desc), Rejection::UnknownSession)?;
    Ok(())
}
