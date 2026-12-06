//! Direct tests for [`SocketGuard`] and [`unlink_socket_pair`].

use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};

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
