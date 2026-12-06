//! D1 transport conformance tests (`CT01`–`CT10`) verifying parity between
//! `ChannelTransport` and `HostClientTransport`.

#![allow(
    clippy::unwrap_used,
    reason = "integration test conformance assertions"
)]

use kosmo_client::conformance::{
    ChannelRig, ConformanceRig, HostMockServer, HostPipeRig, ct01_sync_call_reply,
    ct02_shared_memory_attachment, ct03_async_send_and_fifo_events, ct04_client_send_queue_full,
    ct05_server_event_backpressure, ct06_wait_outcomes, ct07_call_timeout_closes,
    ct08_frame_bounds, ct09_peer_close_drains_then_closed, ct10_channel_edge_checks,
    ct10_host_wire_checks,
};
use kosmo_client::transport::ClientTransport;
use kosmo_proto::{C_E, C_R, MAX_FRAME};

fn make_channel_rig() -> ChannelRig {
    ChannelRig::with_capacities(C_R, C_E)
}

fn make_host_rig() -> HostPipeRig {
    HostPipeRig::with_event_cap(C_E).unwrap()
}

#[test]
fn ct01_channel_sync_call_reply() {
    let mut rig = make_channel_rig();
    ct01_sync_call_reply(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut req = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut req) {
                let mut out = b"reply:".to_vec();
                out.extend_from_slice(&req[..n]);
                srv.reply(&out).unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct01_host_sync_call_reply() {
    let mut rig = make_host_rig();
    ct01_sync_call_reply(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut req = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut req) {
                let mut out = b"reply:".to_vec();
                out.extend_from_slice(&req[..n]);
                srv.reply(&out).unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct02_channel_shared_memory_attachment() {
    let mut rig = make_channel_rig();
    let mut foreign = rig.foreign_transport();
    let foreign_mem = foreign.create_memory(64).unwrap();
    ct02_shared_memory_attachment(
        &mut rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if let Some((n, Some(mem))) = srv.take_call(&mut req) {
                    assert_eq!(&req[..n], b"shm-check");
                    let mut dst = vec![0_u8; 4096];
                    srv.read_memory(&mem, &mut dst).unwrap();
                    let expected: Vec<u8> = (0..4096).map(|i| ((i * 7 + 3) & 0xff) as u8).collect();
                    assert_eq!(dst, expected);
                    srv.drop_memory(mem);
                    srv.reply(b"shm-ok").unwrap();
                }
            });
        },
        foreign_mem,
    )
    .unwrap();
}

#[test]
fn ct02_host_shared_memory_attachment() {
    let mut rig = make_host_rig();
    let mut foreign = rig.foreign_transport().unwrap();
    let foreign_mem = foreign.create_memory(64).unwrap();
    ct02_shared_memory_attachment(
        &mut rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if let Some((n, Some(fd))) = srv.take_call(&mut req) {
                    assert_eq!(&req[..n], b"shm-check");
                    let mut view = vec![0_u8; 4096];
                    HostMockServer::read_fd(fd, &mut view).unwrap();
                    let expected: Vec<u8> = (0..4096).map(|i| ((i * 7 + 3) & 0xff) as u8).collect();
                    assert_eq!(view, expected);
                    srv.reply(b"shm-ok").unwrap();
                }
            });
        },
        foreign_mem,
    )
    .unwrap();
}

#[test]
fn ct03_channel_async_send_and_fifo_events() {
    let mut rig = make_channel_rig();
    ct03_async_send_and_fifo_events(&mut rig).unwrap();
}

#[test]
fn ct03_host_async_send_and_fifo_events() {
    let mut rig = make_host_rig();
    ct03_async_send_and_fifo_events(&mut rig).unwrap();
}

#[test]
fn ct04_channel_send_queue_full() {
    let mut rig = make_channel_rig();
    ct04_client_send_queue_full(&mut rig, |r| {
        let mut buf = [0_u8; MAX_FRAME];
        let mut count = 0;
        while r.server_take_queued(&mut buf).is_some() {
            count += 1;
        }
        assert_eq!(count, C_R);
    })
    .unwrap();
}

#[test]
fn ct04_host_send_queue_full() {
    let mut rig = make_host_rig();
    ct04_client_send_queue_full(&mut rig, |r| {
        let mut buf = [0_u8; MAX_FRAME];
        let mut count = 0;
        while r.server_take_queued(&mut buf).is_some() {
            count += 1;
        }
        assert_eq!(count, C_R);
        r.with_server(|srv| srv.send_ack().unwrap()).unwrap();
    })
    .unwrap();
}

#[test]
fn ct05_channel_server_event_backpressure() {
    let mut rig = make_channel_rig();
    ct05_server_event_backpressure(&mut rig, C_E).unwrap();
}

#[test]
fn ct05_host_server_event_backpressure() {
    let mut rig = make_host_rig();
    ct05_server_event_backpressure(&mut rig, C_E).unwrap();
}

#[test]
fn ct06_channel_wait_outcomes() {
    let mut rig = make_channel_rig();
    ct06_wait_outcomes(&mut rig, true).unwrap();
}

#[test]
fn ct06_host_wait_outcomes() {
    let mut rig = make_host_rig();
    ct06_wait_outcomes(&mut rig, false).unwrap();
}

#[test]
fn ct07_channel_call_timeout_closes() {
    let mut rig = make_channel_rig();
    ct07_call_timeout_closes(&mut rig).unwrap();
}

#[test]
fn ct07_host_call_timeout_closes() {
    let mut rig = make_host_rig();
    ct07_call_timeout_closes(&mut rig).unwrap();
}

#[test]
fn ct08_channel_frame_bounds() {
    let mut rig = make_channel_rig();
    ct08_frame_bounds(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(n, MAX_FRAME);
                srv.reply(b"ok").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct08_host_frame_bounds() {
    let mut rig = make_host_rig();
    ct08_frame_bounds(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(n, MAX_FRAME);
                srv.reply(b"ok").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct09_channel_peer_close_drains_then_closed() {
    let mut rig = make_channel_rig();
    ct09_peer_close_drains_then_closed(&mut rig).unwrap();
}

#[test]
fn ct09_host_peer_close_drains_then_closed() {
    let mut rig = make_host_rig();
    ct09_peer_close_drains_then_closed(&mut rig).unwrap();
}

#[test]
fn ct10_channel_edge_checks_pass() {
    let mut rig = make_channel_rig();
    ct10_channel_edge_checks(&mut rig).unwrap();
}

#[test]
fn ct10_host_wire_checks_pass() {
    let mut rig = make_host_rig();
    ct10_host_wire_checks(&mut rig).unwrap();
}
