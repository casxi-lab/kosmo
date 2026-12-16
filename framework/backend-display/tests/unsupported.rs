//! Explicit `PlatformError::Unsupported` coverage for new platform interface
//! kinds not yet wired to the display server protocol in [`DisplayBackend`].

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod support;

use std::collections::BTreeMap;

use kosmo_backend_display::DisplayBackend;
use kosmo_client::{ChannelServerEnd, ChannelTransport};
use kosmo_platform::{
    ClipboardPort, ClipboardSnapshot, PixelSize, Platform, PlatformCaps, PlatformError, Presenter,
    SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_types::{DamageRect, PixelFormat};

fn connected_backend() -> (DisplayBackend<ChannelTransport>, ChannelServerEnd) {
    let caps = PlatformCaps::new(
        vec![PixelFormat::Rgba8Premul],
        PixelSize::new(64, 48).unwrap(),
    );
    support::connected_backend(caps, BTreeMap::new())
}

fn create_main(backend: &mut DisplayBackend<ChannelTransport>) -> SurfaceId {
    backend
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(32, 24).unwrap(),
            format: PixelFormat::Rgba8Premul,
        })
        .expect("create main surface")
}

#[test]
fn display_backend_request_frame_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let main = create_main(&mut backend);
    assert_eq!(backend.request_frame(main), Err(PlatformError::Unsupported));
    backend.shutdown().unwrap();
    assert_eq!(
        backend.request_frame(main),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_set_clipboard_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let main = create_main(&mut backend);
    let snapshot = ClipboardSnapshot::new(vec!["text/plain".into()], b"value".to_vec());
    assert_eq!(
        backend.set_clipboard(main, snapshot.clone()),
        Err(PlatformError::Unsupported)
    );
    backend.shutdown().unwrap();
    assert_eq!(
        backend.set_clipboard(main, snapshot),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_get_clipboard_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let main = create_main(&mut backend);
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::Unsupported)
    );
    backend.shutdown().unwrap();
    assert_eq!(
        backend.get_clipboard(main, "text/plain"),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_popup_role_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let main = create_main(&mut backend);
    let req = SurfaceRequest {
        role: SurfaceRole::Popup {
            parent: main,
            anchor: DamageRect::new(0, 0, 8, 8).unwrap(),
        },
        size: PixelSize::new(16, 12).unwrap(),
        format: PixelFormat::Rgba8Premul,
    };
    assert_eq!(backend.create_surface(req), Err(PlatformError::Unsupported));
    backend.shutdown().unwrap();
    assert_eq!(
        backend.create_surface(req),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_dialog_role_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let main = create_main(&mut backend);
    let reqs = [
        SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(main),
                modal: true,
            },
            size: PixelSize::new(16, 12).unwrap(),
            format: PixelFormat::Rgba8Premul,
        },
        SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: None,
                modal: false,
            },
            size: PixelSize::new(16, 12).unwrap(),
            format: PixelFormat::Rgba8Premul,
        },
    ];
    for req in reqs {
        assert_eq!(backend.create_surface(req), Err(PlatformError::Unsupported));
    }
    backend.shutdown().unwrap();
    assert_eq!(
        backend.create_surface(reqs[0]),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_overlay_role_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    let req = SurfaceRequest {
        role: SurfaceRole::Overlay,
        size: PixelSize::new(16, 12).unwrap(),
        format: PixelFormat::Rgba8Premul,
    };
    assert_eq!(backend.create_surface(req), Err(PlatformError::Unsupported));
    backend.shutdown().unwrap();
    assert_eq!(
        backend.create_surface(req),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_output_updates_returns_unsupported() {
    let (mut backend, _server) = connected_backend();
    assert_eq!(
        backend.subscribe_output_updates(),
        Err(PlatformError::Unsupported)
    );
    backend.shutdown().unwrap();
    assert_eq!(
        backend.subscribe_output_updates(),
        Err(PlatformError::Disconnected)
    );
}

#[test]
fn display_backend_reconnect_session_returns_unsupported() {
    let (mut backend, mut server) = connected_backend();
    assert_eq!(backend.reconnect(), Err(PlatformError::Unsupported));
    server.close_server();
    assert_eq!(backend.reconnect(), Err(PlatformError::Unsupported));
    backend.shutdown().unwrap();
    assert_eq!(backend.reconnect(), Err(PlatformError::Disconnected));
}
