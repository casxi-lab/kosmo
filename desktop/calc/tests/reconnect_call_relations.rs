//! Call relations across the display reconnect path: driving the one-line
//! calculator over `DisplayBackend<HostClientTransport>` across a real
//! `kosmo-server-headless` `SIGKILL` and respawn reaches both reconnect probes
//! (`kosmo-client::reconnect`, `kosmo-backend-display::reconnect`) together with
//! the client transport, presentation, and UI round probes.
//!
//! Because probe records are process-wide, this test owns its test binary:
//! it is the only test in this file.

// The test needs the call probes and test hooks, which only the command line
// turns on, as `--features call-probes,test-hooks`; without them this file
// compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod support;

use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kosmo_calc::{Calculator, Jobs, SURFACE_FORMAT, main_surface, resources};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::{HostClientTransport, ReconnectPolicy, TransportError};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Plan};
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
use kosmo_sdk::kosmo_platform::{Platform, SurfaceId, SurfacePort, WaitEnd};
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_types::{Epoch, MonoTime};
use kosmo_sdk::kosmo_ui::Shell;
use support::reporting;

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_GET_PROBES: u8 = 7;

const XRGB8888_FORMAT_CODE: u32 = 2;
const MAX_SYNC_STEP_ROUNDS: usize = 50_000;

const HID_PAGE_KEYBOARD: u16 = 0x07;
const HID_KEY_1: u16 = 0x001E;
const HID_KEY_2: u16 = 0x001F;
const HID_KEY_4: u16 = 0x0021;
const HID_KEY_ENTER: u16 = 0x0028;
const HID_KEY_EQUAL: u16 = 0x002E;
const HID_KEY_LEFT_SHIFT: u16 = 0x00E1;

/// Required client-side probes exercised along the calculator reconnect path,
/// in lexicographical order.
const RECONNECT_CLIENT_ENTRIES: [&str; 5] = [
    "kosmo-backend-display::present",
    "kosmo-backend-display::reconnect",
    "kosmo-client::call",
    "kosmo-client::reconnect",
    "kosmo-ui::run_round",
];

/// Reconnect-only probes that must not fire before a server disconnect.
const RECONNECT_ONLY_ENTRIES: [&str; 2] = [
    "kosmo-backend-display::reconnect",
    "kosmo-client::reconnect",
];

fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
}

fn build_probed_headless_server() -> PathBuf {
    let root = repo_root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let display_manifest = root.join("display").join("Cargo.toml");
    let status = Command::new(cargo)
        .args(["build", "--offline", "--locked", "--manifest-path"])
        .arg(&display_manifest)
        .args([
            "--bin",
            "kosmo-server-headless",
            "--features",
            "kosmo-server-headless/call-probes",
        ])
        .status()
        .expect("spawn cargo build for probed kosmo-server-headless");
    assert!(
        status.success(),
        "building probed kosmo-server-headless failed"
    );
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("display").join("target"));
    let bin = target_dir.join("debug").join("kosmo-server-headless");
    assert!(bin.is_file(), "missing binary at {}", bin.display());
    bin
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
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)));

    let shortest_for = |dir: PathBuf| -> PathBuf {
        let resolved = std::fs::canonicalize(&dir).unwrap_or(dir);
        if let Some(ref cwd) = cwd
            && let Some(rel) = relative_path(cwd, &resolved)
            && rel.to_str().map_or(usize::MAX, str::len)
                < resolved.to_str().map_or(usize::MAX, str::len)
        {
            return rel;
        }
        resolved
    };

    let primary = shortest_for(target_tmp);
    if primary.to_str().is_some_and(|s| s.len() <= 64) {
        return primary;
    }

    let workspace_tmp = repo_root().join("desktop").join("target").join("tmp");
    let _ = std::fs::create_dir_all(&workspace_tmp);
    let secondary = shortest_for(workspace_tmp);
    if secondary.to_str().is_some_and(|s| s.len() <= 64) {
        return secondary;
    }

    std::env::temp_dir()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServerPixels {
    width: u32,
    height: u32,
    stride: u32,
    format_code: u32,
    sha256: [u8; 32],
}

struct ServerGuard {
    bin: PathBuf,
    width: u32,
    height: u32,
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerGuard {
    fn spawn(bin: PathBuf, width: u32, height: u32, epoch: u64) -> Self {
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-rcr-{pid}.sock"));
        let ctrl = dir.join(format!("k-rcr-{pid}.ctrl"));
        let sock_path = sock.to_str().expect("utf8 sock path").to_owned();
        let shell_path = format!("{sock_path}.shell");
        let ctrl_path = ctrl.to_str().expect("utf8 ctrl path").to_owned();

        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes: {sock_path}, {shell_path}, {ctrl_path}"
        );

        let mut server = Self {
            bin,
            width,
            height,
            child: None,
            sock_path,
            shell_path,
            ctrl_path,
            ctrl: None,
        };
        server.start_epoch(epoch);
        server
    }

    fn kill_and_respawn(&mut self, epoch: u64) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.start_epoch(epoch);
    }

    fn start_epoch(&mut self, epoch: u64) {
        let _ = remove_file(&self.sock_path);
        let _ = remove_file(&self.shell_path);
        let _ = remove_file(&self.ctrl_path);

        let child = Command::new(&self.bin)
            .args([
                "--socket",
                &self.sock_path,
                "--control",
                &self.ctrl_path,
                "--width",
                &self.width.to_string(),
                "--height",
                &self.height.to_string(),
                "--epoch",
                &epoch.to_string(),
                "--format",
                "xrgb8888",
                "--v2",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");
        self.child = Some(child);

        let mut ctrl_stream = None;
        for _ in 0..5_000_000 {
            match UnixStream::connect(&self.ctrl_path) {
                Ok(s) => {
                    ctrl_stream = Some(s);
                    break;
                }
                Err(_) => {
                    if let Some(child) = self.child.as_mut()
                        && let Ok(Some(status)) = child.try_wait()
                    {
                        panic!("kosmo-server-headless exited prematurely: {status}");
                    }
                    std::thread::yield_now();
                }
            }
        }
        let ctrl_stream = ctrl_stream.expect("timed out connecting to server control socket");
        ctrl_stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("set control socket read timeout");
        ctrl_stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .expect("set control socket write timeout");
        self.ctrl = Some(ctrl_stream);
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

    fn advance_time(&mut self, target_ns: u64) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_ADVANCE_TIME;
        cmd[1..9].copy_from_slice(&target_ns.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_ADVANCE_TIME");
        let mut rep = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_ADVANCE_TIME reply");
        assert_eq!(rep[0], 0);
    }

    fn inject_key(
        &mut self,
        instance: u32,
        time_ns: u64,
        usage_page: u16,
        usage_id: u16,
        pressed: bool,
    ) {
        let mut cmd = [0_u8; 19];
        cmd[0] = CMD_INJECT_INPUT;
        cmd[1..5].copy_from_slice(&instance.to_le_bytes());
        cmd[5..13].copy_from_slice(&time_ns.to_le_bytes());
        cmd[13] = 0;
        cmd[14..16].copy_from_slice(&usage_page.to_le_bytes());
        cmd[16..18].copy_from_slice(&usage_id.to_le_bytes());
        cmd[18] = u8::from(pressed);
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_INJECT_INPUT key");
        let mut rep = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read key reply");
        assert_eq!(rep[0], 0);
    }

    fn inject_packet_end(&mut self, instance: u32, time_ns: u64) {
        let mut cmd = [0_u8; 14];
        cmd[0] = CMD_INJECT_INPUT;
        cmd[1..5].copy_from_slice(&instance.to_le_bytes());
        cmd[5..13].copy_from_slice(&time_ns.to_le_bytes());
        cmd[13] = 1;
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_INJECT_INPUT packet_end");
        let mut rep = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read packet_end reply");
        assert_eq!(rep[0], 0);
    }

    fn read_back(&mut self, display_idx: u32, output_id: u32) -> Option<ServerPixels> {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_READ_BACK;
        cmd[1..5].copy_from_slice(&display_idx.to_le_bytes());
        cmd[5..9].copy_from_slice(&output_id.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_READ_BACK");
        let mut tag = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut tag)
            .expect("read read_back tag");
        if tag[0] == 0 {
            return None;
        }
        assert_eq!(tag[0], 1);
        let mut body = [0_u8; 48];
        self.ctrl_mut()
            .read_exact(&mut body)
            .expect("read read_back body");
        Some(ServerPixels {
            width: u32::from_le_bytes(body[0..4].try_into().unwrap()),
            height: u32::from_le_bytes(body[4..8].try_into().unwrap()),
            stride: u32::from_le_bytes(body[8..12].try_into().unwrap()),
            format_code: u32::from_le_bytes(body[12..16].try_into().unwrap()),
            sha256: body[16..48].try_into().unwrap(),
        })
    }

    fn get_probes(&mut self) -> Vec<String> {
        self.ctrl_mut()
            .write_all(&[CMD_GET_PROBES])
            .expect("write CMD_GET_PROBES");
        let mut hdr = [0_u8; 5];
        self.ctrl_mut()
            .read_exact(&mut hdr)
            .expect("read CMD_GET_PROBES header");
        assert_eq!(hdr[0], 0);
        let count = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let mut len_bytes = [0_u8; 4];
            self.ctrl_mut()
                .read_exact(&mut len_bytes)
                .expect("read probe length");
            let len = u32::from_le_bytes(len_bytes) as usize;
            let mut buf = vec![0_u8; len];
            self.ctrl_mut()
                .read_exact(&mut buf)
                .expect("read probe name");
            entries.push(String::from_utf8(buf).expect("probe name is UTF-8"));
        }
        entries
    }

    fn stop(&mut self) -> std::process::ExitStatus {
        let _ = self.ctrl_mut().write_all(&[CMD_STOP]);
        let mut rep = [0_u8; 1];
        let _ = self.ctrl_mut().read_exact(&mut rep);
        self.ctrl = None;
        let mut child = self.child.take().expect("child present");
        child.wait().expect("wait child exit")
    }
}

impl Drop for ServerGuard {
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

struct NoTimeLimits;

impl JobClock for NoTimeLimits {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(NoTimeLimits)
    }
}

struct ReconnectCalcHarness {
    backend: DisplayBackend<HostClientTransport>,
    shell: Shell<Calculator<ControllableBackend>>,
    surface: SurfaceId,
    clock_ns: Arc<AtomicU64>,
    sync_mode: Arc<AtomicBool>,
    applied_reports: usize,
}

impl ReconnectCalcHarness {
    fn connect(server: &Arc<Mutex<ServerGuard>>, sock_path: &str, plans: Vec<Plan>) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(0));
        let sync_mode = Arc::new(AtomicBool::new(true));

        let build_transport = {
            let path = sock_path.to_owned();
            let clk = Arc::clone(&clock_ns);
            let srv = Arc::clone(server);
            let sync = Arc::clone(&sync_mode);
            move || -> Result<HostClientTransport, TransportError> {
                let t_clk = Arc::clone(&clk);
                let mut t = HostClientTransport::connect(&path, move || {
                    MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
                })
                .map_err(|_| TransportError::Closed)?;
                let srv_hook = Arc::clone(&srv);
                let sync_flag = Arc::clone(&sync);
                t.set_step_hook(move || {
                    let mut s = srv_hook.lock().unwrap();
                    if sync_flag.load(Ordering::Acquire) {
                        for _ in 0..MAX_SYNC_STEP_ROUNDS {
                            let (reqs, _) = s.step_now();
                            if reqs > 0 {
                                return;
                            }
                            std::thread::yield_now();
                        }
                        panic!("step_hook did not observe server processing synchronous call");
                    } else {
                        let _ = s.step_now();
                    }
                });
                Ok(t)
            }
        };

        let transport = build_transport().expect("connect initial HostClientTransport");
        let clk_wait = Arc::clone(&clock_ns);
        let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
            transport,
            Arc::clone(&clock_ns),
            resources(),
            ReconnectPolicy::host_default(),
            build_transport,
            move |ns| {
                clk_wait.fetch_add(ns, Ordering::Relaxed);
            },
        )
        .expect("DisplayBackend::from_transport_with_virtual_clock_and_reconnect");

        let surface = backend
            .create_surface(main_surface().expect("main surface"))
            .expect("create_surface");
        sync_mode.store(false, Ordering::Release);

        let mut job_backend = ControllableBackend::new();
        for (order, plan) in plans.into_iter().enumerate() {
            job_backend.plan(order, plan);
        }
        let layer = JobLayer::new(job_backend, Box::new(NoTimeLimits));
        let jobs = Jobs::new(layer).expect("Jobs::new");
        let shell = Shell::new(Calculator::new(jobs.session()), jobs);

        Self {
            backend,
            shell,
            surface,
            clock_ns,
            sync_mode,
            applied_reports: 0,
        }
    }

    fn messages_sent(&self) -> u64 {
        self.backend.session().transport().messages_sent()
    }

    fn has_pending_work(&self) -> bool {
        self.shell.has_receipts()
            || self.shell.port().layer().backend().sent().len() > self.applied_reports
    }

    fn step_round(&mut self) -> bool {
        let msgs_before = self.messages_sent();
        self.applied_reports = self.shell.port().layer().backend().sent().len();
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(&mut self.backend, deadline)
            .expect("shell.run_round");
        let msgs_after = self.messages_sent();
        end.wait != WaitEnd::Idle
            || !end.output.frames.is_empty()
            || msgs_after != msgs_before
            || self.has_pending_work()
    }

    fn reconnect_and_rebuild(&mut self) {
        self.sync_mode.store(true, Ordering::Release);
        let old_surface = self.surface;
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(&mut self.backend, deadline)
            .expect("shell.run_round during reconnect");
        assert!(
            end.lost_surfaces.iter().any(|&(s, _)| s == old_surface),
            "reconnect round must deliver SurfaceLost for {old_surface:?}"
        );
        let msgs_before = self.messages_sent();
        self.backend
            .destroy_surface(old_surface)
            .expect("destroy lost surface locally");
        assert_eq!(self.messages_sent(), msgs_before);
        self.surface = self
            .backend
            .create_surface(main_surface().expect("main surface"))
            .expect("recreate main surface after reconnect");
        self.sync_mode.store(false, Ordering::Release);
    }
}

fn drive_quiescent(server: &Arc<Mutex<ServerGuard>>, client: &mut ReconnectCalcHarness) {
    for _ in 0..1024 {
        let msgs_before = client.messages_sent();
        let (req_delta, evt_delta) = server.lock().unwrap().step_now();
        let progressed = client.step_round();
        let msgs_after = client.messages_sent();
        if req_delta == 0 && evt_delta == 0 && !progressed && msgs_after == msgs_before {
            return;
        }
    }
    panic!("server and client did not reach quiescence within 1024 rounds");
}

fn type_key(
    server: &Arc<Mutex<ServerGuard>>,
    client: &mut ReconnectCalcHarness,
    time_ns: &mut u64,
    usage_id: u16,
    shifted: bool,
) {
    *time_ns += 10_000_000;
    let t_press = *time_ns;
    {
        let mut s = server.lock().unwrap();
        s.advance_time(t_press);
        if shifted {
            s.inject_key(0, t_press, HID_PAGE_KEYBOARD, HID_KEY_LEFT_SHIFT, true);
        }
        s.inject_key(0, t_press, HID_PAGE_KEYBOARD, usage_id, true);
        s.inject_packet_end(0, t_press);
    }
    client.clock_ns.store(t_press, Ordering::Relaxed);
    drive_quiescent(server, client);

    *time_ns += 10_000_000;
    let t_rel = *time_ns;
    {
        let mut s = server.lock().unwrap();
        s.advance_time(t_rel);
        s.inject_key(0, t_rel, HID_PAGE_KEYBOARD, usage_id, false);
        if shifted {
            s.inject_key(0, t_rel, HID_PAGE_KEYBOARD, HID_KEY_LEFT_SHIFT, false);
        }
        s.inject_packet_end(0, t_rel);
    }
    client.clock_ns.store(t_rel, Ordering::Relaxed);
    drive_quiescent(server, client);
}

#[test]
fn calculator_reconnect_across_server_kill_reaches_reconnect_probes() {
    // 1. Before running, no probes are recorded in this dedicated binary.
    assert!(probes::recorded().is_empty());
    let before = probes::check(&RECONNECT_CLIENT_ENTRIES).unwrap_err();
    assert_eq!(before.entries, RECONNECT_CLIENT_ENTRIES);

    let spec = main_surface().expect("main surface");
    assert_eq!(spec.format, SURFACE_FORMAT);

    let bin = build_probed_headless_server();
    let srv = Arc::new(Mutex::new(ServerGuard::spawn(
        bin,
        spec.size.width(),
        spec.size.height(),
        1,
    )));
    let sock_path = srv.lock().unwrap().sock_path.clone();

    // 2. Drive "1+2" + Enter on epoch 1 and verify pre-kill output & probes.
    let mut client = ReconnectCalcHarness::connect(
        &srv,
        &sock_path,
        vec![reporting("value\t3\t0\t0\t3").expect("reporting plan")],
    );
    drive_quiescent(&srv, &mut client);

    let mut time_ns = 0_u64;
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_1, false);
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_EQUAL, true);
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_2, false);
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_ENTER, false);

    assert_eq!(
        client.shell.app().record(),
        [
            "operation eval",
            "input 1+2 cursor 3",
            "result value (source 3, settings 0): 3",
            "history 1",
            "entry 1 job 1: eval 1+2 => value (source 3, settings 0): 3",
        ]
    );
    let pre_pixels = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("pre-kill composited scanout");
    assert_eq!(pre_pixels.format_code, XRGB8888_FORMAT_CODE);
    assert_ne!(pre_pixels.sha256, [0_u8; 32]);

    // Neither reconnect probe has fired prior to the server kill.
    let pre_reconnect = probes::check(&RECONNECT_ONLY_ENTRIES).unwrap_err();
    assert_eq!(pre_reconnect.entries, RECONNECT_ONLY_ENTRIES);

    // 3. SIGKILL epoch-1 server and respawn epoch-2 server on the same socket.
    srv.lock().unwrap().kill_and_respawn(2);
    client.reconnect_and_rebuild();
    drive_quiescent(&srv, &mut client);

    assert_eq!(client.backend.current_epoch(), Epoch::new(2));
    assert_eq!(client.backend.reconnect_count(), 1);
    assert_eq!(
        client.shell.app().record(),
        [
            "operation eval",
            "input 1+2 cursor 3",
            "result value (source 3, settings 0): 3",
            "history 1",
            "entry 1 job 1: eval 1+2 => value (source 3, settings 0): 3",
        ]
    );

    let post_pixels = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("post-reconnect composited scanout");
    assert_eq!(
        post_pixels, pre_pixels,
        "rebuilt frame after SIGKILL must match pre-kill pixels byte-for-byte"
    );

    // 4. Continue interacting with the calculator on epoch 2 ("+4").
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_EQUAL, true);
    type_key(&srv, &mut client, &mut time_ns, HID_KEY_4, false);
    assert_eq!(client.shell.app().record()[1], "input 1+2+4 cursor 5");

    let _ = client.backend.destroy_surface(client.surface);
    let _ = client.backend.shutdown();
    let _ = srv.lock().unwrap().step_now();

    let server_probes = srv.lock().unwrap().get_probes();
    assert!(
        server_probes
            .iter()
            .any(|p| p == "kosmo-server::open_session")
    );
    assert!(
        server_probes
            .iter()
            .any(|p| p == "kosmo-compositor::step_slice")
    );
    assert!(srv.lock().unwrap().stop().success());

    // 5. Assert all 5 required reconnect-path client probes fired.
    assert_eq!(probes::check(&RECONNECT_CLIENT_ENTRIES), Ok(()));
    let recorded = probes::recorded();
    for expected in RECONNECT_CLIENT_ENTRIES {
        assert!(
            recorded.contains(&expected),
            "missing probe {expected} in {recorded:?}"
        );
    }
}
