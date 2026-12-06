//! Direct tests for [`SocketGuard`] and [`unlink_socket_pair`].

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};

use kosmo_server_headless::{HostServerTransport, SocketGuard, unlink_socket_pair};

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
