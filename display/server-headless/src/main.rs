//! Step-mode headless display server binary (`kosmo-server-headless`).
//!
//! CLI:
//!   `kosmo-server-headless --socket <path> --control <path> [--width <u32>] [--height <u32>] [--epoch <u64>] [--format <fmt>] [--trusted-bar <u32>] [--shell-ping-interval <u64>] [--v2]`
//!
//! Test-only control commands on `--control`: `CMD_STEP` (1),
//! `CMD_ADVANCE_TIME` (2), `CMD_INJECT_INPUT` (3), `CMD_READ_BACK` (4),
//! `CMD_STOP` (5), `CMD_QUERY_SESSION` (6), `CMD_GET_PROBES` (7),
//! `CMD_PING_SESSION` (8), `CMD_SET_POLICY` (9), `CMD_READ_BACK_STRIP` (10),
//! `CMD_EMIT_LOST` (11).

#![forbid(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::ExitCode;

use kosmo_proto::ServerConfig;
use kosmo_server::{
    DEFAULT_STOP_KEY, OutputId, PeerId, PixelFormatSet, ServerHost, ServerLoopConfig,
};
use kosmo_server_headless::{
    DEFAULT_HOST_MAX_PEERS, DisplayDeviceConfig, FullscreenPolicy, HostServerHost,
    HostServerTransport, ServerRunner, SocketGuard, format_code, format_named, host_policy_table,
};
use kosmo_types::{Epoch, HidUsage, InputRecord, KeyState, MonoTime, PixelFormat, RecordBody};

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_QUERY_SESSION: u8 = 6;
const CMD_GET_PROBES: u8 = 7;
const CMD_PING_SESSION: u8 = 8;
const CMD_SET_POLICY: u8 = 9;
const CMD_READ_BACK_STRIP: u8 = 10;
const CMD_EMIT_LOST: u8 = 11;

struct CliConfig {
    socket: String,
    control: String,
    width: u32,
    height: u32,
    epoch: u64,
    format: Option<PixelFormat>,
    trusted_bar: u32,
    shell_ping_interval_ns: u64,
    v2: bool,
}

fn parse_args() -> Option<CliConfig> {
    let mut args = std::env::args().skip(1);
    let mut socket: Option<String> = None;
    let mut control: Option<String> = None;
    let mut width: u32 = 800;
    let mut height: u32 = 480;
    let mut epoch: u64 = 1;
    let mut format: Option<PixelFormat> = None;
    let mut trusted_bar: u32 = 0;
    let mut shell_ping_interval_ns: u64 = 0;
    let mut v2 = false;

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--socket" => socket = Some(args.next()?),
            "--control" => control = Some(args.next()?),
            "--width" => width = args.next()?.parse::<u32>().ok()?,
            "--height" => height = args.next()?.parse::<u32>().ok()?,
            "--epoch" => epoch = args.next()?.parse::<u64>().ok()?,
            "--format" => {
                let raw = args.next()?.to_ascii_lowercase();
                format = Some(format_named(&raw)?);
            }
            "--trusted-bar" => trusted_bar = args.next()?.parse::<u32>().ok()?,
            "--shell-ping-interval" => shell_ping_interval_ns = args.next()?.parse::<u64>().ok()?,
            "--v2" => v2 = true,
            _ => return None,
        }
    }

    let socket = socket?;
    let control = control?;
    if width == 0 || height == 0 || epoch == 0 {
        return None;
    }
    Some(CliConfig {
        socket,
        control,
        width,
        height,
        epoch,
        format,
        trusted_bar,
        shell_ping_interval_ns,
        v2,
    })
}

fn read_exact_or_eof(stream: &mut UnixStream, buf: &mut [u8]) -> Option<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => {
                return if filled == 0 { Some(false) } else { None };
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(true)
}

fn write_all_retry(stream: &mut UnixStream, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        match stream.write(data) {
            Ok(0) => return false,
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

fn main() -> ExitCode {
    let Some(cli) = parse_args() else {
        return ExitCode::FAILURE;
    };

    let cleanup = SocketGuard::with_extra(cli.socket.clone(), cli.control.clone());
    cleanup.unlink_now();

    let Ok(transport) = HostServerTransport::bind(&cli.socket) else {
        return ExitCode::FAILURE;
    };
    let Ok(ctrl_listener) = UnixListener::bind(&cli.control) else {
        return ExitCode::FAILURE;
    };

    let mut cfg = ServerLoopConfig::default()
        .with_trusted_bar_height(cli.trusted_bar)
        .with_shell_ping_interval_ns(cli.shell_ping_interval_ns);
    if cli.v2 {
        cfg.base_config = ServerConfig::v0_v2(Epoch::new(cli.epoch));
    } else {
        cfg.base_config.epoch = Epoch::new(cli.epoch);
    }
    cfg.base_config.output_width = cli.width;
    cfg.base_config.output_height = cli.height;

    let policy_table = host_policy_table(cfg.base_config.quotas, DEFAULT_HOST_MAX_PEERS);
    let mut disp_cfg = DisplayDeviceConfig::new(cli.width, cli.height);
    if let Some(epoch) = kosmo_server::DeviceEpoch::new(cli.epoch) {
        disp_cfg.epoch = epoch;
    }
    if let Some(fmt) = cli.format {
        for output in &mut disp_cfg.outputs {
            output.formats = PixelFormatSet::from_format(fmt);
        }
    }
    let host = HostServerHost::with_display_config(disp_cfg, DEFAULT_STOP_KEY, transport, true);
    let policy =
        FullscreenPolicy::new(cli.width, cli.height).with_trusted_reserved_height(cli.trusted_bar);
    let Ok(mut runner) = ServerRunner::with_host(cfg, policy_table, policy, host) else {
        return ExitCode::FAILURE;
    };

    // Accept the single test-driver control connection while servicing client
    // accepts/inbound reads so early client connects never stall.
    if ctrl_listener.set_nonblocking(true).is_err() {
        return ExitCode::FAILURE;
    }
    let mut ctrl_stream = loop {
        match ctrl_listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if runner
                    .host_mut()
                    .transport_mut()
                    .poll_with_extra(Some(ctrl_listener.as_fd()), None)
                    .is_err()
                {
                    return ExitCode::FAILURE;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return ExitCode::FAILURE,
        }
    };
    if ctrl_stream.set_nonblocking(false).is_err() {
        return ExitCode::FAILURE;
    }

    loop {
        // While waiting for the next control command, continue draining
        // client socket buffers into bounded queues without dispatching them.
        loop {
            let ready = runner
                .host_mut()
                .transport_mut()
                .poll_with_extra(Some(ctrl_stream.as_fd()), None);
            match ready {
                Ok(true) => break,
                Ok(false) => continue,
                Err(_) => return ExitCode::FAILURE,
            }
        }

        let mut tag = [0_u8; 1];
        match read_exact_or_eof(&mut ctrl_stream, &mut tag) {
            Some(true) => {}
            Some(false) => return ExitCode::SUCCESS,
            None => return ExitCode::FAILURE,
        }

        match tag[0] {
            CMD_STEP => {
                let mut arg = [0_u8; 8];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let expected_msgs = u64::from_le_bytes(arg);
                runner.host_mut().transport_mut().drain_inbound();
                while runner.host().transport().total_inbound_msgs() < expected_msgs {
                    if runner
                        .host_mut()
                        .transport_mut()
                        .poll_with_extra(None, Some(50_000_000))
                        .is_err()
                    {
                        return ExitCode::FAILURE;
                    }
                }
                let req_before = runner.host().transport().total_requests_taken();
                let evt_before = runner.host().transport().total_events_posted();
                let _ = runner.run_until_idle();
                runner.host_mut().transport_mut().flush_all();
                let req_delta = runner
                    .host()
                    .transport()
                    .total_requests_taken()
                    .saturating_sub(req_before);
                let evt_delta = runner
                    .host()
                    .transport()
                    .total_events_posted()
                    .saturating_sub(evt_before);
                let mut reply = [0_u8; 17];
                reply[0] = 0;
                reply[1..9].copy_from_slice(&req_delta.to_le_bytes());
                reply[9..17].copy_from_slice(&evt_delta.to_le_bytes());
                if !write_all_retry(&mut ctrl_stream, &reply) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_ADVANCE_TIME => {
                let mut arg = [0_u8; 8];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let target_ns = u64::from_le_bytes(arg);
                runner.advance_time(MonoTime::from_nanos(target_ns));
                runner.host_mut().transport_mut().flush_all();
                if !write_all_retry(&mut ctrl_stream, &[0_u8]) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_INJECT_INPUT => {
                let mut hdr = [0_u8; 13];
                if read_exact_or_eof(&mut ctrl_stream, &mut hdr) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let instance = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
                let time_ns = u64::from_le_bytes([
                    hdr[4], hdr[5], hdr[6], hdr[7], hdr[8], hdr[9], hdr[10], hdr[11],
                ]);
                let body = match hdr[12] {
                    0 => {
                        let mut k = [0_u8; 5];
                        if read_exact_or_eof(&mut ctrl_stream, &mut k) != Some(true) {
                            return ExitCode::FAILURE;
                        }
                        let page = u16::from_le_bytes([k[0], k[1]]);
                        let id = u16::from_le_bytes([k[2], k[3]]);
                        let state = match k[4] {
                            0 => KeyState::Release,
                            1 => KeyState::Press,
                            _ => return ExitCode::FAILURE,
                        };
                        RecordBody::Key {
                            usage: HidUsage::new(page, id),
                            state,
                        }
                    }
                    1 => RecordBody::PacketEnd,
                    2 => RecordBody::Dropped,
                    _ => return ExitCode::FAILURE,
                };
                runner.inject_record(
                    instance,
                    InputRecord {
                        time: MonoTime::from_nanos(time_ns),
                        body,
                    },
                );
                if !write_all_retry(&mut ctrl_stream, &[0_u8]) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_READ_BACK => {
                let mut arg = [0_u8; 8];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let display_idx = u32::from_le_bytes([arg[0], arg[1], arg[2], arg[3]]) as usize;
                let output_id = u32::from_le_bytes([arg[4], arg[5], arg[6], arg[7]]);
                if let Some(digest) = runner.pixel_digest(display_idx, OutputId(output_id)) {
                    let desc = digest.desc();
                    let code = format_code(desc.format()).unwrap_or(0);
                    let mut reply = [0_u8; 49];
                    reply[0] = 1;
                    reply[1..5].copy_from_slice(&desc.width().to_le_bytes());
                    reply[5..9].copy_from_slice(&desc.height().to_le_bytes());
                    reply[9..13].copy_from_slice(&desc.stride().to_le_bytes());
                    reply[13..17].copy_from_slice(&code.to_le_bytes());
                    reply[17..49].copy_from_slice(&digest.sha256());
                    if !write_all_retry(&mut ctrl_stream, &reply) {
                        return ExitCode::FAILURE;
                    }
                } else if !write_all_retry(&mut ctrl_stream, &[0_u8]) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_STOP => {
                let _ = write_all_retry(&mut ctrl_stream, &[0_u8]);
                return ExitCode::SUCCESS;
            }
            CMD_QUERY_SESSION => {
                let mut arg = [0_u8; 8];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let peer = PeerId(u64::from_le_bytes(arg));
                let (is_closed, live_child_objects) =
                    match runner.server_loop().core().session_by_peer(peer) {
                        Some(sess) => (
                            u8::from(sess.is_closed()),
                            u32::try_from(sess.live_child_objects()).unwrap_or(u32::MAX),
                        ),
                        None => (1_u8, 0_u32),
                    };
                let live_connections =
                    u32::try_from(runner.server_loop().live_connection_count()).unwrap_or(u32::MAX);
                let buffer_memory_count =
                    u32::try_from(runner.server_loop().buffer_memory_count()).unwrap_or(u32::MAX);
                let mut reply = [0_u8; 13];
                reply[0] = is_closed;
                reply[1..5].copy_from_slice(&live_child_objects.to_le_bytes());
                reply[5..9].copy_from_slice(&live_connections.to_le_bytes());
                reply[9..13].copy_from_slice(&buffer_memory_count.to_le_bytes());
                if !write_all_retry(&mut ctrl_stream, &reply) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_GET_PROBES => {
                #[cfg(not(feature = "call-probes"))]
                {
                    if !write_all_retry(&mut ctrl_stream, &[0_u8; 5]) {
                        return ExitCode::FAILURE;
                    }
                }
                #[cfg(feature = "call-probes")]
                {
                    let entries = kosmo_server::probes::recorded();
                    let Ok(count) = u32::try_from(entries.len()) else {
                        return ExitCode::FAILURE;
                    };
                    let mut reply = Vec::with_capacity(5);
                    reply.push(0_u8);
                    reply.extend_from_slice(&count.to_le_bytes());
                    for entry in entries {
                        let bytes = entry.as_bytes();
                        let Ok(len) = u32::try_from(bytes.len()) else {
                            return ExitCode::FAILURE;
                        };
                        reply.extend_from_slice(&len.to_le_bytes());
                        reply.extend_from_slice(bytes);
                    }
                    if !write_all_retry(&mut ctrl_stream, &reply) {
                        return ExitCode::FAILURE;
                    }
                }
            }
            CMD_PING_SESSION => {
                let mut arg = [0_u8; 9];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let peer = PeerId(u64::from_le_bytes([
                    arg[0], arg[1], arg[2], arg[3], arg[4], arg[5], arg[6], arg[7],
                ]));
                let send = match arg[8] {
                    0 => false,
                    1 => true,
                    _ => return ExitCode::FAILURE,
                };
                let (found, sent, pending_count, oldest_age_ns) =
                    match runner.ping_session(peer, send) {
                        Some((sent, pending_count, oldest_age_ns)) => (
                            1_u8,
                            u8::from(sent),
                            u32::try_from(pending_count).unwrap_or(u32::MAX),
                            oldest_age_ns,
                        ),
                        None => (0_u8, 0_u8, 0_u32, 0_u64),
                    };
                if send {
                    runner.host_mut().transport_mut().flush_all();
                }
                let mut reply = [0_u8; 14];
                reply[0] = found;
                reply[1] = sent;
                reply[2..6].copy_from_slice(&pending_count.to_le_bytes());
                reply[6..14].copy_from_slice(&oldest_age_ns.to_le_bytes());
                if !write_all_retry(&mut ctrl_stream, &reply) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_SET_POLICY => {
                let mut arg = [0_u8; 1];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                match arg[0] {
                    0 => {
                        let _ = runner.server_loop_mut().core_mut().disconnect_policy();
                    }
                    1 => {
                        let _ = runner.server_loop_mut().core_mut().set_policy_normal();
                    }
                    _ => return ExitCode::FAILURE,
                }
                let _ = runner.run_until_idle();
                runner.host_mut().transport_mut().flush_all();
                if !write_all_retry(&mut ctrl_stream, &[0_u8]) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_READ_BACK_STRIP => {
                let mut arg = [0_u8; 12];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let display_idx = u32::from_le_bytes([arg[0], arg[1], arg[2], arg[3]]) as usize;
                let output_id = u32::from_le_bytes([arg[4], arg[5], arg[6], arg[7]]);
                let rows = u32::from_le_bytes([arg[8], arg[9], arg[10], arg[11]]);
                if let Some(digest) =
                    runner.strip_pixel_digest(display_idx, OutputId(output_id), rows)
                {
                    let desc = digest.desc();
                    let code = format_code(desc.format()).unwrap_or(0);
                    let mut reply = [0_u8; 49];
                    reply[0] = 1;
                    reply[1..5].copy_from_slice(&desc.width().to_le_bytes());
                    reply[5..9].copy_from_slice(&desc.height().to_le_bytes());
                    reply[9..13].copy_from_slice(&desc.stride().to_le_bytes());
                    reply[13..17].copy_from_slice(&code.to_le_bytes());
                    reply[17..49].copy_from_slice(&digest.sha256());
                    if !write_all_retry(&mut ctrl_stream, &reply) {
                        return ExitCode::FAILURE;
                    }
                } else if !write_all_retry(&mut ctrl_stream, &[0_u8]) {
                    return ExitCode::FAILURE;
                }
            }
            CMD_EMIT_LOST => {
                let mut arg = [0_u8; 8];
                if read_exact_or_eof(&mut ctrl_stream, &mut arg) != Some(true) {
                    return ExitCode::FAILURE;
                }
                let epoch = Epoch::new(u64::from_le_bytes(arg));
                let notified = runner.broadcast_session_lost(epoch);
                runner.host_mut().transport_mut().flush_all();
                let mut reply = [0_u8; 5];
                reply[0] = 0;
                reply[1..5]
                    .copy_from_slice(&u32::try_from(notified).unwrap_or(u32::MAX).to_le_bytes());
                if !write_all_retry(&mut ctrl_stream, &reply) {
                    return ExitCode::FAILURE;
                }
            }
            _ => return ExitCode::FAILURE,
        }
    }
}
