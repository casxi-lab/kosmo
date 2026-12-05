//! Integration tests for default and per-session quotas, constant bounds,
//! three required overflow negative scenarios, refund and reallocation,
//! multi-session isolation, and configuration validation.

mod support;

use kosmo_surface::{
    ConfigError, DEFAULT_MAX_BUFFER_BYTES_PER_SESSION, DEFAULT_MAX_BUFFERS_PER_SESSION,
    DEFAULT_MAX_SURFACES_PER_SESSION, DEFAULT_MAX_VIEWS_PER_SESSION, DEFAULT_RESERVED_EVENT_SLOTS,
    Limits, QuotaKind, Rejection, SessionQuotas, Surfaces,
};
use kosmo_types::{BufferDesc, MAX_BUFFER_BYTES, PixelFormat};
use support::{
    Checked, accept, accept_all, assert_rejected, attach_view, close_session, core, core_with,
    create_buffer, create_session, create_session_with, create_surface, destroy_buffer,
    detach_view, rgba_desc, session,
};

#[test]
fn default_quota_constants_match_specification() {
    assert_eq!(DEFAULT_MAX_BUFFERS_PER_SESSION, 32);
    assert_eq!(
        DEFAULT_RESERVED_EVENT_SLOTS,
        DEFAULT_MAX_BUFFERS_PER_SESSION + 2
    );
    assert_eq!(DEFAULT_RESERVED_EVENT_SLOTS, 34);
    assert_eq!(DEFAULT_MAX_BUFFER_BYTES_PER_SESSION, 134_217_728);
    assert_eq!(
        DEFAULT_MAX_BUFFER_BYTES_PER_SESSION,
        2 * u64::from(MAX_BUFFER_BYTES)
    );
    assert_eq!(DEFAULT_MAX_SURFACES_PER_SESSION, 32);
    assert_eq!(DEFAULT_MAX_VIEWS_PER_SESSION, 32);
    assert_eq!(QuotaKind::Surfaces.code(), 1);
    assert_eq!(QuotaKind::Views.code(), 2);
    assert_eq!(QuotaKind::Buffers.code(), 3);
    assert_eq!(QuotaKind::BufferBytes.code(), 4);
}

#[test]
fn exceeding_b_max_buffers_is_rejected_without_mutating_state() -> Checked {
    let mut c = core()?;
    accept(&mut c, create_session(1))?;
    let small = rgba_desc(1, 1)?;
    for idx in 1..=u64::try_from(DEFAULT_MAX_BUFFERS_PER_SESSION).map_err(|e| format!("{e:?}"))? {
        accept(&mut c, create_buffer(1, idx, small))?;
    }
    assert_rejected(
        &mut c,
        create_buffer(1, 33, small),
        Rejection::QuotaExceeded(QuotaKind::Buffers),
    )?;
    Ok(())
}

#[test]
fn create_buffer_exceeding_bytes_max_is_rejected_without_mutating_state() -> Checked {
    let mut c = core()?;
    accept(&mut c, create_session(1))?;
    // Two maximum-sized 64 MiB buffers fill 128 MiB exactly.
    let max_buf = BufferDesc::new(4_096, 4_096, 16_384, PixelFormat::Rgba8Premul)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(max_buf.byte_len(), MAX_BUFFER_BYTES);
    accept(&mut c, create_buffer(1, 1, max_buf))?;
    accept(&mut c, create_buffer(1, 2, max_buf))?;

    let tiny = rgba_desc(1, 1)?;
    assert_rejected(
        &mut c,
        create_buffer(1, 3, tiny),
        Rejection::QuotaExceeded(QuotaKind::BufferBytes),
    )?;
    Ok(())
}

#[test]
fn attach_app_view_exceeding_bytes_max_with_private_copy_is_rejected_without_mutating_state()
-> Checked {
    let mut c = core()?;
    accept_all(&mut c, [create_session(1), create_surface(1, 1)])?;
    let max_buf = BufferDesc::new(4_096, 4_096, 16_384, PixelFormat::Rgba8Premul)
        .map_err(|e| format!("{e:?}"))?;
    let tiny = rgba_desc(1, 1)?;
    // 64 MiB + 4 bytes leaves less than 64 MiB for a 4096x4096 private copy.
    accept(&mut c, create_buffer(1, 1, max_buf))?;
    accept(&mut c, create_buffer(1, 2, tiny))?;
    assert_rejected(
        &mut c,
        attach_view(1, 1, 1, 4_096, 4_096),
        Rejection::QuotaExceeded(QuotaKind::BufferBytes),
    )?;

    // One max client buffer + one matching 64 MiB private copy fits when
    // total is exactly 128 MiB.
    accept(&mut c, destroy_buffer(1, 2))?;
    accept(&mut c, attach_view(1, 1, 1, 4_096, 4_096))?;
    assert_eq!(
        c.session_usage(session(1)).map(|u| u.buffer_bytes),
        Some(DEFAULT_MAX_BUFFER_BYTES_PER_SESSION)
    );
    Ok(())
}

#[test]
fn custom_per_session_quotas_and_ceiling_are_enforced() -> Checked {
    let ceiling = SessionQuotas {
        surfaces: 4,
        views: 4,
        buffers: 4,
        buffer_bytes: 4_096,
    };
    let mut c = core_with(Limits {
        sessions: 4,
        default_quotas: SessionQuotas {
            surfaces: 1,
            views: 1,
            buffers: 1,
            buffer_bytes: 64,
        },
        max_quotas: ceiling,
    })?;

    // Session 1 gets tight default quotas.
    accept(&mut c, create_session(1))?;
    // Session 2 gets higher custom quotas within ceiling.
    accept(&mut c, create_session_with(2, ceiling))?;

    let b16 = rgba_desc(2, 2)?; // 16 bytes
    accept(&mut c, create_buffer(1, 1, b16))?;
    assert_rejected(
        &mut c,
        create_buffer(1, 2, b16),
        Rejection::QuotaExceeded(QuotaKind::Buffers),
    )?;

    // Session 2 allows up to 4 buffers.
    accept_all(
        &mut c,
        [
            create_buffer(2, 2, b16),
            create_buffer(2, 3, b16),
            create_buffer(2, 4, b16),
            create_buffer(2, 5, b16),
        ],
    )?;
    assert_rejected(
        &mut c,
        create_buffer(2, 6, b16),
        Rejection::QuotaExceeded(QuotaKind::Buffers),
    )?;
    Ok(())
}

#[test]
fn destroy_and_detach_refund_quotas_and_isolate_sessions() -> Checked {
    let quotas = SessionQuotas {
        surfaces: 1,
        views: 1,
        buffers: 1,
        buffer_bytes: 256,
    };
    let mut c = core()?;
    accept_all(
        &mut c,
        [
            create_session_with(1, quotas),
            create_session_with(2, quotas),
            create_surface(1, 1),
            attach_view(1, 1, 1, 4, 4),            // 64 bytes
            create_buffer(1, 1, rgba_desc(4, 4)?), // 64 bytes -> 128 total
        ],
    )?;

    // Session 1 is full on buffers, surfaces, views; Session 2 is untouched.
    assert_rejected(
        &mut c,
        create_buffer(1, 2, rgba_desc(1, 1)?),
        Rejection::QuotaExceeded(QuotaKind::Buffers),
    )?;
    accept_all(
        &mut c,
        [
            create_surface(2, 2),
            attach_view(2, 2, 2, 4, 4),
            create_buffer(2, 2, rgba_desc(4, 4)?),
        ],
    )?;

    // Refund session 1's buffer and view bytes, then reallocate buffer up to 256 bytes.
    accept(&mut c, destroy_buffer(1, 1))?;
    accept(&mut c, detach_view(1, 1))?;
    assert_eq!(
        c.session_usage(session(1))
            .map(|u| (u.views, u.buffers, u.buffer_bytes)),
        Some((0, 0, 0))
    );
    accept(&mut c, create_buffer(1, 3, rgba_desc(8, 8)?))?; // 256 bytes
    assert_eq!(
        c.session_usage(session(1)).map(|u| u.buffer_bytes),
        Some(256)
    );

    // Closing session 2 leaves session 1 intact.
    accept(&mut c, close_session(2))?;
    assert_eq!(
        c.session_usage(session(1)).map(|u| u.buffer_bytes),
        Some(256)
    );
    Ok(())
}

#[test]
fn constructor_rejects_zero_or_over_ceiling_defaults() {
    assert_eq!(
        Surfaces::new(Limits {
            sessions: 0,
            ..Limits::DEFAULT
        }),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        Surfaces::new(Limits {
            default_quotas: SessionQuotas {
                buffer_bytes: 0,
                ..SessionQuotas::DEFAULT
            },
            ..Limits::DEFAULT
        }),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        Surfaces::new(Limits {
            max_quotas: SessionQuotas {
                views: 0,
                ..SessionQuotas::DEFAULT
            },
            ..Limits::DEFAULT
        }),
        Err(ConfigError::ZeroLimit)
    );
    assert_eq!(
        Surfaces::new(Limits {
            default_quotas: SessionQuotas {
                surfaces: 64,
                ..SessionQuotas::DEFAULT
            },
            ..Limits::DEFAULT
        }),
        Err(ConfigError::DefaultExceedsMax)
    );
}
