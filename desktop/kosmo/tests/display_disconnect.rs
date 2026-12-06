//! Cross-process tests verifying `kosmo calc --display <path>` disconnects
//! cleanly without panicking and exits with code 1 when the display server is
//! killed or unreachable.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const CMD_STEP: u8 = 1;
const CMD_QUERY_SESSION: u8 = 6;

static SERVER_BIN: OnceLock<PathBuf> = OnceLock::new();
static SOCKET_SEQ: AtomicU64 = AtomicU64::new(1);

fn wait_for_duration(dur: Duration) {
    if dur.is_zero() {
        return;
    }
    let gate = (Mutex::new(()), Condvar::new());
    let guard = gate
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = gate.1.wait_timeout(guard, dur);
}

fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
}

fn headless_server_bin() -> &'static Path {
    SERVER_BIN
        .get_or_init(|| {
            let root = repo_root();
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
            let display_manifest = root.join("display").join("Cargo.toml");
            let status = Command::new(cargo)
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--bin",
                    "kosmo-server-headless",
                ])
                .arg("--manifest-path")
                .arg(&display_manifest)
                .status()
                .expect("spawn cargo build for kosmo-server-headless");
            assert!(status.success(), "building kosmo-server-headless failed");
            let target_dir = std::env::var_os("CARGO_TARGET_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("display").join("target"));
            let bin = target_dir.join("debug").join("kosmo-server-headless");
            assert!(bin.is_file(), "missing binary at {}", bin.display());
            bin
        })
        .as_path()
}

fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let from_comps: Vec<Component<'_>> = from.components().collect();
    let to_comps: Vec<Component<'_>> = to.components().collect();
    if from_comps.first() != to_comps.first() {
        return None;
    }
    let common = from_comps
        .iter()
        .zip(to_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = PathBuf::new();
    for _ in common..from_comps.len() {
        rel.push("..");
    }
    for comp in &to_comps[common..] {
        rel.push(comp.as_os_str());
    }
    Some(rel)
}

fn socket_dir() -> PathBuf {
    let target_tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let _ = std::fs::create_dir_all(&target_tmp);
    let cwd = std::env::current_dir().ok();

    let shortest_for = |dir: PathBuf| -> PathBuf {
        if let Some(ref cwd) = cwd
            && let Some(rel) = relative_path(cwd, &dir)
            && rel.to_str().map_or(usize::MAX, str::len) < dir.to_str().map_or(usize::MAX, str::len)
        {
            return rel;
        }
        dir
    };

    let primary = shortest_for(target_tmp);
    if primary.to_str().is_some_and(|s| s.len() <= 64) {
        return primary;
    }

    let workspace_tmp = repo_root().join("desktop").join("target").join("tmp");
    let _ = std::fs::create_dir_all(&workspace_tmp);
    shortest_for(workspace_tmp)
}

struct ServerProcess {
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerProcess {
    fn spawn(width: u32, height: u32) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-disc-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-disc-{pid}-{seq}.ctrl"));
        let sock_path = sock.to_str().expect("utf8 sock path").to_owned();
        let shell_path = format!("{sock_path}.shell");
        let ctrl_path = ctrl.to_str().expect("utf8 ctrl path").to_owned();

        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes: {sock_path}, {shell_path}, {ctrl_path}"
        );
        let _ = remove_file(&sock_path);
        let _ = remove_file(&shell_path);
        let _ = remove_file(&ctrl_path);

        let child = Command::new(headless_server_bin())
            .args([
                "--socket",
                &sock_path,
                "--control",
                &ctrl_path,
                "--width",
                &width.to_string(),
                "--height",
                &height.to_string(),
                "--epoch",
                "1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");

        let mut server = Self {
            child: Some(child),
            sock_path,
            shell_path,
            ctrl_path,
            ctrl: None,
        };

        let mut ctrl_stream = None;
        let connect_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < connect_deadline {
            match UnixStream::connect(&server.ctrl_path) {
                Ok(s) => {
                    ctrl_stream = Some(s);
                    break;
                }
                Err(_) => {
                    if let Some(child) = server.child.as_mut()
                        && let Ok(Some(status)) = child.try_wait()
                    {
                        panic!("kosmo-server-headless exited prematurely: {status}");
                    }
                    wait_for_duration(Duration::from_millis(5));
                }
            }
        }
        server.ctrl = Some(ctrl_stream.expect("timed out connecting to server control socket"));
        server
    }

    fn ctrl_mut(&mut self) -> &mut UnixStream {
        self.ctrl.as_mut().expect("control socket closed")
    }

    fn step_now(&mut self) -> (u64, u64) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_STEP;
        self.ctrl_mut().write_all(&cmd).expect("write CMD_STEP");
        let mut rep = [0_u8; 17];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_STEP reply");
        assert_eq!(rep[0], 0);
        let req_delta = u64::from_le_bytes(rep[1..9].try_into().unwrap());
        let evt_delta = u64::from_le_bytes(rep[9..17].try_into().unwrap());
        (req_delta, evt_delta)
    }

    fn query_session(&mut self, peer_id: u64) -> (bool, u32, u32) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_QUERY_SESSION;
        cmd[1..9].copy_from_slice(&peer_id.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_QUERY_SESSION");
        let mut rep = [0_u8; 13];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_QUERY_SESSION reply");
        let is_closed = rep[0] != 0;
        let live_child_objects = u32::from_le_bytes(rep[1..5].try_into().unwrap());
        let live_connections = u32::from_le_bytes(rep[5..9].try_into().unwrap());
        (is_closed, live_child_objects, live_connections)
    }

    fn kill_now(&mut self) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = remove_file(&self.sock_path);
        let _ = remove_file(&self.shell_path);
        let _ = remove_file(&self.ctrl_path);
    }
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn as_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("child already taken")
    }

    fn into_inner(mut self) -> Child {
        self.child.take().expect("child already taken")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn kosmo_calc_display_exits_with_one_without_panic_when_server_is_killed() {
    let mut srv = ServerProcess::spawn(480, 200);
    let mut client = ChildGuard::new(
        Command::new(env!("CARGO_BIN_EXE_kosmo"))
            .args(["calc", "--display", &srv.sock_path])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn kosmo calc --display"),
    );

    // Step the server until the client finishes handshake and creates its main
    // surface, view, buffer, seat, and keyboard (5 live child objects).
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut established = false;
    while Instant::now() < deadline {
        let (reqs, evts) = srv.step_now();
        let (is_closed, child_objs, live_conns) = srv.query_session(2);
        if !is_closed && child_objs >= 5 && live_conns == 1 {
            // Drain one more round so Configure/FocusIn and initial commit settle.
            let _ = srv.step_now();
            established = true;
            break;
        }
        if let Ok(Some(status)) = client.as_mut().try_wait() {
            let out = client
                .into_inner()
                .wait_with_output()
                .expect("collect exited client");
            panic!(
                "kosmo calc exited prematurely with {status}: stderr={}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        if reqs == 0 && evts == 0 {
            wait_for_duration(Duration::from_millis(2));
        }
    }
    assert!(established, "client did not complete display session setup");

    // Kill the display server abruptly with SIGKILL.
    srv.kill_now();

    let output = client
        .into_inner()
        .wait_with_output()
        .expect("wait for kosmo calc after server kill");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "unexpected panic: {stderr}");
    assert_eq!(stderr, "kosmo: display server disconnected\n");
}

#[test]
fn kosmo_calc_display_exits_with_one_when_socket_cannot_be_reached() {
    let missing = socket_dir().join(format!("k-missing-{}.sock", std::process::id()));
    let _ = remove_file(&missing);
    let output = Command::new(env!("CARGO_BIN_EXE_kosmo"))
        .args([
            "calc",
            "--display",
            missing.to_str().expect("utf8 missing path"),
        ])
        .output()
        .expect("run kosmo calc --display on missing socket");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "unexpected panic: {stderr}");
    assert!(
        stderr.starts_with("kosmo: could not connect to display server:"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn display_backend_run_returns_disconnected_when_server_is_killed() {
    use kosmo_calc::{Calculator, Jobs, main_surface, resources};
    use kosmo_sdk::kosmo_backend_display::DisplayBackend;
    use kosmo_sdk::kosmo_jobs::controllable::ControllableBackend;
    use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
    use kosmo_sdk::kosmo_types::MonoTime;
    use kosmo_sdk::kosmo_ui::{ExitReason, run};

    struct Still;
    impl JobClock for Still {
        fn now(&mut self) -> u64 {
            0
        }
        fn fork(&self) -> Box<dyn JobClock> {
            Box::new(Still)
        }
    }

    let status = std::thread::scope(|scope| {
        // Keep `srv` owned inside the scope closure so an assertion panic
        // during setup drops `srv` (killing the server and unblocking `handle`)
        // before `std::thread::scope` joins `handle`.
        let mut srv = ServerProcess::spawn(480, 200);
        let sock = srv.sock_path.clone();

        let handle = scope.spawn(move || {
            let mut backend =
                DisplayBackend::connect(&sock, || MonoTime::ZERO, resources()).expect("connect");
            let layer = JobLayer::new(ControllableBackend::new(), Box::new(Still));
            let jobs = Jobs::new(layer).expect("open session");
            let surface = main_surface().expect("main surface");
            run(&mut backend, Calculator::new(jobs.session()), jobs, surface)
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut established = false;
        while Instant::now() < deadline {
            let (reqs, evts) = srv.step_now();
            let (is_closed, child_objs, live_conns) = srv.query_session(2);
            if !is_closed && child_objs >= 5 && live_conns == 1 {
                let _ = srv.step_now();
                established = true;
                break;
            }
            if reqs == 0 && evts == 0 {
                wait_for_duration(Duration::from_millis(2));
            }
        }
        assert!(established, "direct DisplayBackend session did not settle");

        srv.kill_now();
        handle.join().expect("run thread did not panic")
    });

    assert_eq!(status.reason, ExitReason::Disconnected);
    assert_eq!(status.shutdown, Ok(()));
}
