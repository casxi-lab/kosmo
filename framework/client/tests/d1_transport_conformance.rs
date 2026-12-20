//! D1 transport conformance tests (`CT01`–`CT10`) verifying parity between
//! `ChannelTransport` and `HostClientTransport`.

#![allow(
    clippy::unwrap_used,
    reason = "integration test conformance assertions"
)]

use kosmo_client::conformance::{
    ChannelRig, ConformanceRig, HostMockServer, HostPipeRig, ct01_memory_allocation_and_view,
    ct02_sync_call_reply_without_memory, ct03_call_with_memory, ct04_queued_fifo_and_capacity,
    ct05_event_fifo_and_events_taken, ct06_reply_event_demux_and_backpressure, ct07_wait_outcomes,
    ct08_frame_bounds_and_undersized_event, ct08_host_wire_guards,
    ct09_disconnect_and_timeout_close, ct10_repeated_memory_lifecycle, extra_host_cancel_dispatch,
    extra_host_pipelined_non_fd_and_fd,
};
use kosmo_client::transport::ClientTransport;
use kosmo_proto::{C_E, C_R, MAX_FRAME, MAX_FRAME_V2};

fn make_channel_rig() -> ChannelRig {
    ChannelRig::with_capacities(C_R, C_E)
}

fn make_host_rig() -> HostPipeRig {
    HostPipeRig::with_event_cap(C_E).unwrap()
}

#[test]
fn ct01_channel_create_memory_and_view() {
    let mut rig = make_channel_rig();
    let mut foreign = rig.foreign_transport();
    let mut foreign_mem = foreign.create_memory(64).unwrap();
    ct01_memory_allocation_and_view(&mut rig, &mut foreign_mem).unwrap();
}

#[test]
fn ct01_host_create_memory_and_view() {
    let mut rig = make_host_rig();
    let mut foreign = rig.foreign_transport().unwrap();
    let mut foreign_mem = foreign.create_memory(64).unwrap();
    ct01_memory_allocation_and_view(&mut rig, &mut foreign_mem).unwrap();
}

#[test]
fn ct02_channel_sync_call_reply() {
    let mut rig = make_channel_rig();
    let empty_rig = make_channel_rig();
    let unmatched_rig = make_channel_rig();
    ct02_sync_call_reply_without_memory(
        &mut rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if let Some((n, None)) = srv.take_call(&mut req) {
                    let mut out = b"reply:".to_vec();
                    out.extend_from_slice(&req[..n]);
                    srv.reply(&out).unwrap();
                }
            });
        },
        empty_rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if srv.take_call(&mut req).is_some() {
                    srv.reply(&[]).unwrap();
                }
            });
        },
        unmatched_rig,
    )
    .unwrap();
}

#[test]
fn ct02_host_sync_call_reply() {
    let mut rig = make_host_rig();
    let empty_rig = make_host_rig();
    let unmatched_rig = make_host_rig();
    ct02_sync_call_reply_without_memory(
        &mut rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if let Some((n, None)) = srv.take_call(&mut req) {
                    let mut out = b"reply:".to_vec();
                    out.extend_from_slice(&req[..n]);
                    srv.reply(&out).unwrap();
                }
            });
        },
        empty_rig,
        |r| {
            r.set_step_hook(|srv| {
                let mut req = [0_u8; MAX_FRAME];
                if srv.take_call(&mut req).is_some() {
                    srv.reply(&[]).unwrap();
                }
            });
        },
        unmatched_rig,
    )
    .unwrap();
}

#[test]
fn ct03_channel_call_with_memory() {
    let mut rig = make_channel_rig();
    let mut foreign = rig.foreign_transport();
    let foreign_mem = foreign.create_memory(64).unwrap();
    let closed_rig = make_channel_rig();
    ct03_call_with_memory(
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
        &foreign_mem,
        closed_rig,
    )
    .unwrap();
}

#[test]
fn ct03_host_call_with_memory() {
    let mut rig = make_host_rig();
    let mut foreign = rig.foreign_transport().unwrap();
    let foreign_mem = foreign.create_memory(64).unwrap();
    let closed_rig = make_host_rig();
    ct03_call_with_memory(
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
        &foreign_mem,
        closed_rig,
    )
    .unwrap();
}

#[test]
fn ct04_channel_send_fifo_and_queue_full() {
    let mut rig = make_channel_rig();
    ct04_queued_fifo_and_capacity(&mut rig, |r| {
        let mut buf = [0_u8; MAX_FRAME];
        let mut out = Vec::new();
        while let Some(n) = r.server_take_queued(&mut buf) {
            out.push(buf[..n].to_vec());
        }
        out
    })
    .unwrap();
}

#[test]
fn ct04_host_send_fifo_and_queue_full() {
    let mut rig = make_host_rig();
    ct04_queued_fifo_and_capacity(&mut rig, |r| {
        let mut buf = [0_u8; MAX_FRAME];
        let mut out = Vec::new();
        while let Some(n) = r.server_take_queued(&mut buf) {
            out.push(buf[..n].to_vec());
        }
        r.with_server(|srv| srv.send_ack().unwrap()).unwrap();
        out
    })
    .unwrap();
}

#[test]
fn ct05_channel_event_fifo_and_events_taken() {
    let mut rig = make_channel_rig();
    ct05_event_fifo_and_events_taken(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if srv.take_call(&mut buf).is_some() {
                srv.reply(b"pong").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct05_host_event_fifo_and_events_taken() {
    let mut rig = make_host_rig();
    ct05_event_fifo_and_events_taken(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if srv.take_call(&mut buf).is_some() {
                srv.reply(b"pong").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct06_channel_reply_event_demux_and_backpressure() {
    let mut rig = make_channel_rig();
    ct06_reply_event_demux_and_backpressure(&mut rig, C_E, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(&buf[..n], b"sync-req");
                srv.post(b"ev-during").unwrap();
                srv.reply(b"sync-rep").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct06_host_reply_event_demux_and_backpressure() {
    let mut rig = make_host_rig();
    ct06_reply_event_demux_and_backpressure(&mut rig, C_E, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(&buf[..n], b"sync-req");
                srv.post(b"ev-during").unwrap();
                srv.reply(b"sync-rep").unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct07_channel_wait_outcomes() {
    let mut rig = make_channel_rig();
    ct07_wait_outcomes(&mut rig, true).unwrap();
}

#[test]
fn ct07_host_wait_outcomes() {
    let mut rig = make_host_rig();
    ct07_wait_outcomes(&mut rig, false).unwrap();
}

#[test]
fn ct08_channel_frame_bounds_and_undersized_event() {
    let mut rig = make_channel_rig();
    ct08_frame_bounds_and_undersized_event(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(n, MAX_FRAME_V2);
                srv.reply(&buf[..n]).unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct08_host_frame_bounds_and_wire_guards() {
    let mut rig = make_host_rig();
    ct08_frame_bounds_and_undersized_event(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut buf = [0_u8; MAX_FRAME_V2];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                assert_eq!(n, MAX_FRAME_V2);
                srv.reply(&buf[..n]).unwrap();
            }
        });
    })
    .unwrap();
    ct08_host_wire_guards().unwrap();
}

#[test]
fn ct09_channel_disconnect_and_timeout_close() {
    let mut rig = make_channel_rig();
    let timeout_rig = make_channel_rig();
    ct09_disconnect_and_timeout_close(&mut rig, timeout_rig).unwrap();
}

#[test]
fn ct09_host_disconnect_and_timeout_close() {
    let mut rig = make_host_rig();
    let timeout_rig = make_host_rig();
    ct09_disconnect_and_timeout_close(&mut rig, timeout_rig).unwrap();
}

#[test]
fn ct10_channel_repeated_memory_lifecycle() {
    let mut rig = make_channel_rig();
    ct10_repeated_memory_lifecycle(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut req = [0_u8; MAX_FRAME];
            if let Some((n, Some(mem))) = srv.take_call(&mut req) {
                assert_eq!(n, 8);
                let round = u32::from_le_bytes(req[0..4].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(req[4..8].try_into().unwrap()) as usize;
                let mut dst = vec![0_u8; len];
                srv.read_memory(&mem, &mut dst).unwrap();
                for (idx, &b) in dst.iter().enumerate() {
                    assert_eq!(b, ((idx + round * 37 + 1) & 0xff) as u8);
                }
                srv.drop_memory(mem);
                srv.reply(&req[0..4]).unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn ct10_host_repeated_memory_lifecycle() {
    let mut rig = make_host_rig();
    ct10_repeated_memory_lifecycle(&mut rig, |r| {
        r.set_step_hook(|srv| {
            let mut req = [0_u8; MAX_FRAME];
            if let Some((n, Some(fd))) = srv.take_call(&mut req) {
                assert_eq!(n, 8);
                let round = u32::from_le_bytes(req[0..4].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(req[4..8].try_into().unwrap()) as usize;
                let mut dst = vec![0_u8; len];
                HostMockServer::read_fd(fd, &mut dst).unwrap();
                for (idx, &b) in dst.iter().enumerate() {
                    assert_eq!(b, ((idx + round * 37 + 1) & 0xff) as u8);
                }
                srv.reply(&req[0..4]).unwrap();
            }
        });
    })
    .unwrap();
}

#[test]
fn extra_host_cancel_dispatch_passes() {
    let mut rig = make_host_rig();
    extra_host_cancel_dispatch(&mut rig).unwrap();
}

#[test]
fn extra_host_pipelined_non_fd_and_fd_passes() {
    let mut rig = make_host_rig();
    extra_host_pipelined_non_fd_and_fd(&mut rig).unwrap();
}
