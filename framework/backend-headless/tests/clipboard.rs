//! Clipboard round-trip, boundary and shutdown tests on `HeadlessBackend`.

#![allow(clippy::unwrap_used, reason = "test setup builds known valid values")]

use std::collections::BTreeMap;

use kosmo_backend_headless::{HEADLESS_EPOCH, HeadlessBackend};
use kosmo_platform::{
    ClipboardData, ClipboardPort, ClipboardSnapshot, EventSource, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_TYPE_LEN, MAX_CLIPBOARD_TYPES, PixelSize, Platform, PlatformCaps, PlatformError,
    PlatformEvent, Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_types::{Epoch, FocusGen, PixelFormat};

fn new_backend() -> HeadlessBackend {
    let caps = PlatformCaps::new(
        vec![PixelFormat::Rgba8Premul, PixelFormat::Xrgb8888],
        PixelSize::new(64, 48).unwrap(),
    );
    HeadlessBackend::new(caps, BTreeMap::new())
}

fn create_focused_main(backend: &mut HeadlessBackend) -> (SurfaceId, Stamp) {
    let main = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(64, 48).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let mut events = Vec::new();
    backend.wait(None, &mut events).unwrap();
    let stamp = events
        .into_iter()
        .find_map(|event| match event {
            PlatformEvent::FocusIn { surface, stamp } if surface == main => Some(stamp),
            _ => None,
        })
        .unwrap();
    (main, stamp)
}

#[test]
fn clipboard_roundtrip_sealing_and_mime_negotiation() {
    let mut backend = new_backend();
    let (main, _) = create_focused_main(&mut backend);

    // Empty clipboard returns Ok(None).
    assert_eq!(backend.get_clipboard(main, "text/plain"), Ok(None));

    // Mutating caller-owned buffers after sealing cannot alter stored bytes.
    let mut payload = b"sin(x) + 1".to_vec();
    let mut offered = vec![
        "application/x-kosmo-expr".to_owned(),
        "text/plain;charset=utf-8".to_owned(),
    ];
    let snapshot = ClipboardSnapshot::new(offered.clone(), payload.clone());
    backend.set_clipboard(main, snapshot).unwrap();
    payload.fill(b'!');
    offered.clear();

    assert_eq!(
        backend.get_clipboard(main, "application/x-kosmo-expr"),
        Ok(Some(ClipboardData::new(
            "application/x-kosmo-expr".to_owned(),
            b"sin(x) + 1".to_vec(),
        )))
    );
    assert_eq!(
        backend.get_clipboard(main, "text/plain;charset=utf-8"),
        Ok(Some(ClipboardData::new(
            "text/plain;charset=utf-8".to_owned(),
            b"sin(x) + 1".to_vec(),
        )))
    );
    // Unmatched MIME returns Ok(None).
    assert_eq!(backend.get_clipboard(main, "text/html"), Ok(None));

    // Replacing the snapshot supersedes previously offered MIME types.
    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"42".to_vec()),
        )
        .unwrap();
    assert_eq!(
        backend.get_clipboard(main, "application/x-kosmo-expr"),
        Ok(None)
    );
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Ok(Some(ClipboardData::new(
            "text/plain".to_owned(),
            b"42".to_vec(),
        )))
    );
}

#[test]
fn clipboard_payload_byte_limit_accepts_max_and_rejects_one_over() {
    assert_eq!(MAX_CLIPBOARD_BYTES, 4_096);
    let mut backend = new_backend();
    let (main, _) = create_focused_main(&mut backend);

    let max_bytes: Vec<u8> = (0..MAX_CLIPBOARD_BYTES)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(
                vec!["application/octet-stream".to_owned()],
                max_bytes.clone(),
            ),
        )
        .unwrap();
    assert_eq!(
        backend.get_clipboard(main, "application/octet-stream"),
        Ok(Some(ClipboardData::new(
            "application/octet-stream".to_owned(),
            max_bytes.clone(),
        )))
    );

    // 4,097 bytes must fail with Exhausted and leave the prior 4,096-byte snapshot intact.
    let over_bytes = vec![0x55; MAX_CLIPBOARD_BYTES + 1];
    assert_eq!(
        backend.set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], over_bytes),
        ),
        Err(PlatformError::Exhausted)
    );
    assert_eq!(
        backend.get_clipboard(main, "application/octet-stream"),
        Ok(Some(ClipboardData::new(
            "application/octet-stream".to_owned(),
            max_bytes,
        )))
    );
    assert_eq!(backend.get_clipboard(main, "text/plain"), Ok(None));
}

#[test]
fn clipboard_type_count_and_tag_length_boundaries_preserve_state() {
    assert_eq!(MAX_CLIPBOARD_TYPES, 8);
    assert_eq!(MAX_CLIPBOARD_TYPE_LEN, 64);
    let mut backend = new_backend();
    let (main, _) = create_focused_main(&mut backend);

    // Exact maximum: 8 distinct tags, each exactly 64 graphic ASCII bytes.
    let max_types: Vec<String> = (0..MAX_CLIPBOARD_TYPES)
        .map(|i| format!("t/{i:02}/{}", "x".repeat(MAX_CLIPBOARD_TYPE_LEN - 5)))
        .collect();
    assert_eq!(max_types.len(), MAX_CLIPBOARD_TYPES);
    assert!(max_types.iter().all(|t| t.len() == MAX_CLIPBOARD_TYPE_LEN));

    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(max_types.clone(), b"ok".to_vec()),
        )
        .unwrap();
    for tag in &max_types {
        assert_eq!(
            backend.get_clipboard(main, tag),
            Ok(Some(ClipboardData::new(tag.clone(), b"ok".to_vec())))
        );
    }

    // 9 types -> Exhausted; prior snapshot unchanged.
    let mut nine_types = max_types.clone();
    nine_types.push("text/extra".to_owned());
    assert_eq!(
        backend.set_clipboard(main, ClipboardSnapshot::new(nine_types, b"bad".to_vec())),
        Err(PlatformError::Exhausted)
    );

    // 65-byte MIME tag -> Exhausted on both set and get; prior snapshot unchanged.
    let over_len = "a".repeat(MAX_CLIPBOARD_TYPE_LEN + 1);
    assert_eq!(
        backend.set_clipboard(
            main,
            ClipboardSnapshot::new(vec![over_len.clone()], b"bad".to_vec()),
        ),
        Err(PlatformError::Exhausted)
    );
    assert_eq!(
        backend.get_clipboard(main, &over_len),
        Err(PlatformError::Exhausted)
    );

    // Prior snapshot remains readable with original bytes.
    assert_eq!(
        backend.get_clipboard(main, &max_types[0]),
        Ok(Some(ClipboardData::new(
            max_types[0].clone(),
            b"ok".to_vec()
        )))
    );
}

#[test]
fn clipboard_rejects_unfocused_stale_and_invalid_requests_without_mutation() {
    let mut backend = new_backend();
    let (main, stamp) = create_focused_main(&mut backend);

    // Seed a baseline snapshot on the focused surface.
    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"seed".to_vec()),
        )
        .unwrap();

    // Create a second surface (unfocused dialog).
    let dialog = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(main),
                modal: false,
            },
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let mut drain = Vec::new();
    backend.wait(None, &mut drain).unwrap();

    // Unfocused surface is rejected for both set and get.
    assert_eq!(
        backend.set_clipboard(
            dialog,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"hijack".to_vec()),
        ),
        Err(PlatformError::InvalidArgument)
    );
    assert_eq!(
        backend.get_clipboard(dialog, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );

    // Invalid MIME inputs (empty, whitespace, control char, non-ASCII, duplicate, empty type list).
    assert_eq!(
        backend.set_clipboard(main, ClipboardSnapshot::new(vec![], b"x".to_vec())),
        Err(PlatformError::InvalidArgument)
    );
    for bad in ["", "text plain", "text\nplain", "text/\u{00e9}"] {
        assert_eq!(
            backend.set_clipboard(
                main,
                ClipboardSnapshot::new(vec![bad.to_owned()], b"x".to_vec()),
            ),
            Err(PlatformError::InvalidArgument)
        );
        assert_eq!(
            backend.get_clipboard(main, bad),
            Err(PlatformError::InvalidArgument)
        );
    }
    assert_eq!(
        backend.set_clipboard(
            main,
            ClipboardSnapshot::new(
                vec!["text/plain".to_owned(), "text/plain".to_owned()],
                b"dup".to_vec(),
            ),
        ),
        Err(PlatformError::InvalidArgument)
    );

    // Destroyed surface returns StaleHandle.
    backend.destroy_surface(dialog).unwrap();
    assert_eq!(
        backend.set_clipboard(
            dialog,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"stale".to_vec()),
        ),
        Err(PlatformError::StaleHandle)
    );
    assert_eq!(
        backend.get_clipboard(dialog, "text/plain"),
        Err(PlatformError::StaleHandle)
    );

    // FocusOut revokes clipboard access until focus returns with a fresh stamp.
    backend
        .inject(PlatformEvent::FocusOut {
            surface: main,
            stamp,
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"unfocused".to_vec()),
        ),
        Err(PlatformError::InvalidArgument)
    );
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );

    // Re-focusing with a fresh stamp restores access and confirms seed survived every rejection.
    let fresh = Stamp::new(HEADLESS_EPOCH, FocusGen::new(stamp.generation.get() + 1));
    backend
        .inject(PlatformEvent::FocusIn {
            surface: main,
            stamp: fresh,
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Ok(Some(ClipboardData::new(
            "text/plain".to_owned(),
            b"seed".to_vec(),
        )))
    );

    // SurfaceLost under a newer epoch also revokes focus on the lost surface.
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: main,
            new_epoch: Epoch::new(HEADLESS_EPOCH.get() + 1),
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );
}

#[test]
fn shutdown_clears_clipboard_and_returns_disconnected() {
    let mut backend = new_backend();
    let (main, _) = create_focused_main(&mut backend);

    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"secret".to_vec()),
        )
        .unwrap();
    assert!(backend.get_clipboard(main, "text/plain").unwrap().is_some());

    backend.shutdown().unwrap();

    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"after".to_vec()),
        ),
        Err(PlatformError::Disconnected)
    );
    assert_eq!(
        backend.destroy_surface(main),
        Err(PlatformError::Disconnected)
    );
    // Repeated shutdown remains idempotent.
    assert_eq!(backend.shutdown(), Ok(()));
}

#[test]
fn surface_lost_on_focused_surface_revokes_focus_for_equal_and_older_epoch() {
    let mut backend = new_backend();
    let (main, stamp) = create_focused_main(&mut backend);
    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"pinned".to_vec()),
        )
        .unwrap();

    // Equal epoch SurfaceLost on the focused surface itself revokes focus (`id == surface`).
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: main,
            new_epoch: HEADLESS_EPOCH,
        })
        .unwrap();
    let mut drain = Vec::new();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );

    // Re-focus main, then inject a strictly older epoch SurfaceLost on main itself.
    let next_stamp = Stamp::new(HEADLESS_EPOCH, FocusGen::new(stamp.generation.get() + 1));
    backend
        .inject(PlatformEvent::FocusIn {
            surface: main,
            stamp: next_stamp,
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert!(backend.get_clipboard(main, "text/plain").unwrap().is_some());

    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: main,
            new_epoch: Epoch::new(0),
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );
}

#[test]
fn surface_lost_on_other_surface_revokes_focus_only_on_strictly_greater_epoch() {
    let mut backend = new_backend();
    let (main, _) = create_focused_main(&mut backend);
    let other = backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(main),
                modal: false,
            },
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .unwrap();
    let mut drain = Vec::new();
    backend.wait(None, &mut drain).unwrap();

    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"keep".to_vec()),
        )
        .unwrap();

    // Equal epoch SurfaceLost on another surface leaves focused main intact (`<`, not `<=`).
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: other,
            new_epoch: HEADLESS_EPOCH,
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Ok(Some(ClipboardData::new(
            "text/plain".to_owned(),
            b"keep".to_vec(),
        )))
    );

    // Strictly greater epoch SurfaceLost on another surface invalidates main's older epoch focus.
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: other,
            new_epoch: Epoch::new(HEADLESS_EPOCH.get() + 1),
        })
        .unwrap();
    backend.wait(None, &mut drain).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );
}

#[test]
fn stale_epoch_focus_in_after_surface_lost_does_not_grant_clipboard_focus() {
    let mut backend = new_backend();
    let (main, stamp) = create_focused_main(&mut backend);
    backend
        .set_clipboard(
            main,
            ClipboardSnapshot::new(vec!["text/plain".to_owned()], b"guarded".to_vec()),
        )
        .unwrap();

    let new_epoch = Epoch::new(HEADLESS_EPOCH.get() + 1);
    backend
        .inject(PlatformEvent::SurfaceLost {
            surface: main,
            new_epoch,
        })
        .unwrap();
    let mut events = Vec::new();
    backend.wait(None, &mut events).unwrap();

    // Injecting FocusIn with a stale older epoch returns the event unchanged
    // but must not re-grant clipboard focus under the newer backend epoch.
    let stale_focus = PlatformEvent::FocusIn {
        surface: main,
        stamp: Stamp::new(HEADLESS_EPOCH, FocusGen::new(stamp.generation.get() + 1)),
    };
    backend.inject(stale_focus).unwrap();
    events.clear();
    backend.wait(None, &mut events).unwrap();
    assert_eq!(events, vec![stale_focus]);
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::InvalidArgument)
    );

    // FocusIn carrying the current epoch restores clipboard access.
    backend
        .inject(PlatformEvent::FocusIn {
            surface: main,
            stamp: Stamp::new(new_epoch, FocusGen::new(stamp.generation.get() + 2)),
        })
        .unwrap();
    events.clear();
    backend.wait(None, &mut events).unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Ok(Some(ClipboardData::new(
            "text/plain".to_owned(),
            b"guarded".to_vec(),
        )))
    );
}
