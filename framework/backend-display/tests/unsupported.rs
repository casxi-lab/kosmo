//! Explicit `PlatformError::Unsupported` coverage for new platform interface
//! kinds not yet wired to the display server protocol in [`DisplayBackend`].

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kosmo_backend_display::DisplayBackend;
use kosmo_client::{ChannelServerEnd, ChannelTransport};
use kosmo_platform::{
    ClipboardPort, ClipboardSnapshot, PixelSize, Platform, PlatformError, Presenter, SurfaceId,
    SurfacePort, SurfaceRequest, SurfaceRole,
};
use kosmo_proto::{
    Event, FormatSet, InterfaceId, InterfaceList, InterfaceOffer, MAX_FRAME, ObjectId, ObjectTable,
    ReplyStatus, Request, decode_request, encode_event,
};
use kosmo_types::{DamageRect, Epoch, MonoTime, PixelFormat};

fn connected_backend() -> (DisplayBackend<ChannelTransport>, ChannelServerEnd) {
    let clock = Arc::new(AtomicU64::new(0));
    let transport_clock = Arc::clone(&clock);
    let (mut transport, server) = ChannelTransport::new_pair(move || {
        MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
    });
    let mut table = ObjectTable::with_session(1).expect("initial object table");

    transport.set_step_hook(move |srv| {
        let mut frame = [0_u8; MAX_FRAME];
        let mut reply = [0_u8; MAX_FRAME];
        while let Some((len, _shm)) = srv.take_call(&mut frame) {
            let decoded = decode_request(&frame[..len], &table).expect("decode call");
            match decoded.request {
                Request::Hello {
                    session_version, ..
                } => {
                    let mut interfaces = InterfaceList::new();
                    let _ = interfaces.push(InterfaceOffer {
                        interface: InterfaceId::Seat,
                        version: 1,
                    });
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Welcome {
                            epoch: Epoch::new(1),
                            formats: FormatSet::EMPTY.with(PixelFormat::Rgba8Premul),
                            output_width: 64,
                            output_height: 48,
                            session_version: session_version.min(1),
                            interfaces,
                        },
                        &mut reply,
                    )
                    .expect("encode Welcome");
                    srv.reply(&reply[..n]).expect("send Welcome");
                }
                Request::Bind {
                    interface,
                    version,
                    new_id,
                    ..
                } => {
                    let iface = InterfaceId::from_raw(interface).expect("known interface");
                    table
                        .insert_client(new_id, iface, version)
                        .expect("insert global");
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        &mut reply,
                    )
                    .expect("encode Reply");
                    srv.reply(&reply[..n]).expect("send Reply");
                }
                Request::SeatGetKeyboard {
                    new_id, version, ..
                } => {
                    table
                        .insert_client(new_id, InterfaceId::Keyboard, version)
                        .expect("insert keyboard");
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        &mut reply,
                    )
                    .expect("encode Reply");
                    srv.reply(&reply[..n]).expect("send Reply");
                }
                Request::CreateBuffer {
                    new_id, version, ..
                } => {
                    table
                        .insert_client(new_id, InterfaceId::Buffer, version)
                        .expect("insert buffer");
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        &mut reply,
                    )
                    .expect("encode Reply");
                    srv.reply(&reply[..n]).expect("send Reply");
                }
                Request::CreateSurface {
                    new_id, version, ..
                } => {
                    table
                        .insert_client(new_id, InterfaceId::Surface, version)
                        .expect("insert surface");
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        &mut reply,
                    )
                    .expect("encode Reply");
                    srv.reply(&reply[..n]).expect("send Reply");
                }
                Request::CreateAppView {
                    new_id, version, ..
                } => {
                    table
                        .insert_client(new_id, InterfaceId::AppView, version)
                        .expect("insert app view");
                    let n = encode_event(
                        ObjectId::SESSION,
                        &Event::Reply {
                            status: ReplyStatus::Ok,
                            detail: 0,
                        },
                        &mut reply,
                    )
                    .expect("encode Reply");
                    srv.reply(&reply[..n]).expect("send Reply");
                }
                other => panic!("unexpected call: {other:?}"),
            }
        }
    });

    let backend =
        DisplayBackend::from_transport_with_virtual_clock(transport, clock, BTreeMap::new())
            .expect("connect");
    (backend, server)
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
