//! Integration tests verifying that default and release builds of
//! `kosmo-server` expose zero grantable screenshot-capture roles, keep the
//! capture indicator inactive, and unconditionally reject protocol `Bind(17)`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers and assertions"
)]

pub mod support;

use kosmo_capture::{CaptureAuth, Limits, RELEASE_GRANTABLE_ROLES};
use kosmo_proto::{
    CallError, Event, InterfaceId, ObjectId, PROTOCOL_MAJOR, ReplyStatus, Request, SessionRole,
};
use kosmo_server::{DEFAULT_TRUSTED_BAR_HEIGHT, PeerId};

use support::harness::{decode_evt, encode_req, make_server, oid};

#[test]
fn release_profile_exposes_zero_grantable_capture_roles_and_rejects_bind_17() {
    let release_core = CaptureAuth::for_release(Limits::DEFAULT).expect("release CaptureAuth");
    assert_eq!(release_core.grantable_roles(), RELEASE_GRANTABLE_ROLES);
    assert_eq!(release_core.grantable_roles(), 0);
    assert!(!release_core.capture_active());

    let peer = PeerId(1);
    let (mut server, mut host) = make_server(
        320,
        96,
        DEFAULT_TRUSTED_BAR_HEIGHT,
        &[(peer, SessionRole::APPLICATION)],
    );

    #[cfg(not(feature = "test-capture"))]
    {
        assert_eq!(server.core().capture_grantable_roles(), 0);
        assert!(!server.core().capture_active());
    }

    let conn = host.transport.connect(peer);
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Hello {
                queued_before: 0,
                major: PROTOCOL_MAJOR,
                session_version: 2,
            },
        ),
        None,
    );
    host.transport.send_call(
        conn,
        encode_req(
            ObjectId::SESSION,
            Request::Bind {
                queued_before: 0,
                interface: InterfaceId::Capture.number(),
                new_id: oid(2),
                version: 1,
            },
        ),
        None,
    );
    server.run_until_idle(&mut host, 128);

    let (replies, _) = host.transport.drain_replies_and_events(conn);
    assert_eq!(replies.len(), 2);
    assert_eq!(
        decode_evt(&replies[1], InterfaceId::Session),
        Event::Reply {
            status: ReplyStatus::Error(CallError::Unsupported),
            detail: u32::from(InterfaceId::Capture.number()),
        }
    );
    assert!(!server.core().capture_active());
}
