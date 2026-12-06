//! Direct tests for [`SocketGuard`], [`unlink_socket_pair`], `HostStopPort`,
//! and step-mode `CMD_GET_PROBES`.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kosmo_server::{
    PeerId, SessionTransport, StopError, StopPort, StopProgress, StopRejected, StopReport,
    StopRequest, StopScope,
};
use kosmo_server_headless::{
    HostServerTransport, SocketGuard, TRANSPORT_HEADER_LEN, unlink_socket_pair,
};

fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    let from_comps: Vec<Component<'_>> = from.components().collect();
    let to_comps: Vec<Component<'_>> = to.components().collect();
    let mut common = 0;
    while common < from_comps.len()
        && common < to_comps.len()
        && from_comps[common] == to_comps[common]
    {
        common += 1;
    }
    if common == 0 {
        return None;
    }
    let mut rel = PathBuf::new();
    for _ in common..from_comps.len() {
        rel.push("..");
    }
    for comp in &to_comps[common..] {
        rel.push(comp.as_os_str());
    }
    Some(rel)
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper builds short socket directory under CARGO_TARGET_TMPDIR"
)]
fn socket_dir() -> PathBuf {
    let target_tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&target_tmp).unwrap();
    if let Ok(cwd) = std::env::current_dir()
        && let Some(rel) = relative_path(&cwd, &target_tmp)
        && rel.to_str().map_or(usize::MAX, str::len)
            < target_tmp.to_str().map_or(usize::MAX, str::len)
    {
        return rel;
    }
    target_tmp
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper formats UTF-8 socket path under CARGO_TARGET_TMPDIR"
)]
fn socket_path(tag: &str) -> String {
    socket_dir()
        .join(format!("sg-{}-{tag}.sock", std::process::id()))
        .to_str()
        .unwrap()
        .to_string()
}

#[test]
fn socket_guard_new_unlinks_pair_on_drop_and_ignores_missing() {
    let primary = socket_path("drop");
    let shell = format!("{primary}.shell");

    // Pre-cleanup on non-existent paths must succeed silently.
    unlink_socket_pair(&primary);
    assert!(!Path::new(&primary).exists());
    assert!(!Path::new(&shell).exists());

    {
        let guard = SocketGuard::new(primary.clone());
        let _transport = HostServerTransport::bind(&primary).unwrap();
        assert!(Path::new(&primary).exists());
        assert!(Path::new(&shell).exists());
        assert!(UnixStream::connect(&primary).is_ok());
        assert!(UnixStream::connect(&shell).is_ok());
        drop(guard);
    }

    assert!(!Path::new(&primary).exists());
    assert!(!Path::new(&shell).exists());
    assert!(UnixStream::connect(&primary).is_err());
    assert!(UnixStream::connect(&shell).is_err());

    // Dropping a guard when paths are already absent must not fail.
    drop(SocketGuard::new(primary));
}

#[test]
fn socket_guard_with_extra_and_unlink_socket_pair_clean_all_paths() {
    let primary = socket_path("extra");
    let shell = format!("{primary}.shell");
    let extra = socket_path("ctrl");

    let guard = SocketGuard::with_extra(primary.clone(), extra.clone());
    guard.unlink_now();

    let _transport = HostServerTransport::bind(&primary).unwrap();
    let _ctrl = UnixListener::bind(&extra).unwrap();
    assert!(Path::new(&primary).exists());
    assert!(Path::new(&shell).exists());
    assert!(Path::new(&extra).exists());

    guard.unlink_now();
    assert!(!Path::new(&primary).exists());
    assert!(!Path::new(&shell).exists());
    assert!(!Path::new(&extra).exists());
    drop(guard);

    // Direct unlink_socket_pair removes both primary and companion shell sockets.
    let direct = socket_path("pair");
    let direct_shell = format!("{direct}.shell");
    unlink_socket_pair(&direct);

    let _transport2 = HostServerTransport::bind(&direct).unwrap();
    assert!(Path::new(&direct).exists());
    assert!(Path::new(&direct_shell).exists());

    unlink_socket_pair(&direct);
    assert!(!Path::new(&direct).exists());
    assert!(!Path::new(&direct_shell).exists());

    // Calling unlink_socket_pair a second time ignores missing files cleanly.
    unlink_socket_pair(&direct);
}

#[test]
fn host_stop_port_delivers_wire_cancel_frame_over_transport() {
    let sock_str = socket_path("stop");
    let _guard = SocketGuard::new(sock_str.clone());
    unlink_socket_pair(&sock_str);

    let mut transport = HostServerTransport::bind(&sock_str).unwrap();
    let mut stop_port = transport.stop_port_with_capacity(2);

    let id_unknown = stop_port
        .request(StopRequest {
            peer: PeerId(999),
            scope: StopScope::FocusedJobs,
        })
        .unwrap();
    let mut reports = Vec::new();
    assert_eq!(stop_port.take_reports(&mut reports), 1);
    assert_eq!(
        reports,
        vec![StopReport {
            id: id_unknown,
            progress: StopProgress::Rejected(StopRejected::UnknownPeer),
        }]
    );

    let mut client = UnixStream::connect(&sock_str).unwrap();
    transport.poll_nonblocking().unwrap();
    let accepted = transport.accept().unwrap();

    let id1 = stop_port
        .request(StopRequest {
            peer: accepted.peer,
            scope: StopScope::FocusedJobs,
        })
        .unwrap();
    let id2 = stop_port
        .request(StopRequest {
            peer: accepted.peer,
            scope: StopScope::FocusedJobs,
        })
        .unwrap();
    assert_eq!(
        stop_port.request(StopRequest {
            peer: accepted.peer,
            scope: StopScope::FocusedJobs,
        }),
        Err(StopError::Full)
    );
    assert!(transport.has_pending_server_work());

    reports.clear();
    assert_eq!(stop_port.take_reports(&mut reports), 2);
    assert_eq!(
        reports,
        vec![
            StopReport {
                id: id1,
                progress: StopProgress::Accepted,
            },
            StopReport {
                id: id2,
                progress: StopProgress::Accepted,
            },
        ]
    );

    transport.flush_all();
    let mut wire = [0_u8; TRANSPORT_HEADER_LEN + 4];
    client.read_exact(&mut wire).unwrap();
    assert_eq!(wire[0], 7);
    assert_eq!(wire[1], 0);
    assert_eq!(u16::from_le_bytes([wire[2], wire[3]]), 4);
    assert_eq!(
        u32::from_le_bytes([wire[12], wire[13], wire[14], wire[15]]),
        1
    );

    transport.close(accepted.conn);
    let id_after_close = stop_port
        .request(StopRequest {
            peer: accepted.peer,
            scope: StopScope::FocusedJobs,
        })
        .unwrap();
    reports.clear();
    assert_eq!(stop_port.take_reports(&mut reports), 1);
    assert_eq!(
        reports,
        vec![StopReport {
            id: id_after_close,
            progress: StopProgress::Rejected(StopRejected::UnknownPeer),
        }]
    );
}

fn wait_briefly(dur: Duration) {
    let gate = (Mutex::new(()), Condvar::new());
    let guard = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = gate.1.wait_timeout(guard, dur);
}

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper queries CMD_GET_PROBES over the control socket"
)]
fn query_probes(ctrl: &mut UnixStream) -> Vec<String> {
    const CMD_GET_PROBES: u8 = 7;
    ctrl.write_all(&[CMD_GET_PROBES]).unwrap();
    let mut header = [0_u8; 5];
    ctrl.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 0);
    let count = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let mut len_bytes = [0_u8; 4];
        ctrl.read_exact(&mut len_bytes).unwrap();
        let len = u32::from_le_bytes(len_bytes) as usize;
        let mut buf = vec![0_u8; len];
        ctrl.read_exact(&mut buf).unwrap();
        entries.push(String::from_utf8(buf).unwrap());
    }
    entries
}

#[test]
fn step_mode_get_probes_reflects_call_probes_feature() {
    const CMD_STEP: u8 = 1;
    const CMD_STOP: u8 = 5;

    let sock = socket_path("probes");
    let ctrl = socket_path("probes-ctrl");
    let _guard = SocketGuard::with_extra(sock.clone(), ctrl.clone());
    _guard.unlink_now();

    let bin = env!("CARGO_BIN_EXE_kosmo-server-headless");
    let mut child = ChildGuard(Some(
        Command::new(bin)
            .args([
                "--socket",
                &sock,
                "--control",
                &ctrl,
                "--width",
                "64",
                "--height",
                "64",
                "--epoch",
                "1",
                "--format",
                "xrgb8888",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    ));

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match UnixStream::connect(&ctrl) {
            Ok(s) => break s,
            Err(_) if Instant::now() < deadline => {
                if let Some(proc) = child.0.as_mut()
                    && let Ok(Some(status)) = proc.try_wait()
                {
                    panic!("kosmo-server-headless exited prematurely: {status}");
                }
                wait_briefly(Duration::from_millis(5));
            }
            Err(err) => panic!("timed out connecting to control socket: {err}"),
        }
    };

    // Before stepping, no probes have fired regardless of build features.
    assert!(query_probes(&mut stream).is_empty());

    // Step the server once with zero expected client messages.
    let mut step_cmd = [0_u8; 9];
    step_cmd[0] = CMD_STEP;
    stream.write_all(&step_cmd).unwrap();
    let mut step_reply = [0_u8; 17];
    stream.read_exact(&mut step_reply).unwrap();
    assert_eq!(step_reply[0], 0);

    let after_step = query_probes(&mut stream);

    #[cfg(not(feature = "call-probes"))]
    assert!(after_step.is_empty());

    #[cfg(feature = "call-probes")]
    {
        assert!(
            after_step
                .iter()
                .any(|entry| entry == "kosmo-server-headless::run_until_idle"),
            "expected run_until_idle probe after CMD_STEP, got {after_step:?}"
        );
        let mut sorted = after_step.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(after_step, sorted);
    }

    stream.write_all(&[CMD_STOP]).unwrap();
    let mut stop_reply = [0_u8; 1];
    stream.read_exact(&mut stop_reply).unwrap();
    assert_eq!(stop_reply[0], 0);
    let status = child.0.take().unwrap().wait().unwrap();
    assert!(status.success());
}
