//! Call relations across the display stack: driving `tests/scripts/calls.script`
//! on the one-line calculator over `DisplayBackend<HostClientTransport>` against
//! the step-mode `kosmo-server-headless` binary built with call probes reaches
//! all 12 display-stack entries (10 server-side, 2 client-side) as well as the
//! framework entries that the calculator exercises, and no other entry with a
//! probe in the client process.
//!
//! Because probe records are process-wide on both the client and server sides,
//! this test owns its test binary: it is the only test in this file.

// The test needs the call probes and the test hooks, which only the
// command line turns on, as `--features call-probes,test-hooks`; without
// them this file compiles empty.
#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod support;

use std::collections::BTreeSet;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kosmo_calc::{Calculator, Jobs, SURFACE_FORMAT, main_surface, resources};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::HostClientTransport;
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Plan};
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer};
use kosmo_sdk::kosmo_platform::{Platform, SurfaceId, SurfacePort, WaitEnd};
use kosmo_sdk::kosmo_testkit::probes;
use kosmo_sdk::kosmo_testkit::script::{Line, Script};
use kosmo_sdk::kosmo_types::{KeyAction, MonoTime};
use kosmo_sdk::kosmo_ui::Shell;
use support::{OLD_LINE, reporting};

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_GET_PROBES: u8 = 7;

const XRGB8888_FORMAT_CODE: u32 = 2;

/// The 10 server-side display-stack call probes, in lexicographical order.
const SERVER_DISPLAY_ENTRIES: [&str; 10] = [
    "kosmo-compositor::step_slice",
    "kosmo-focus::step",
    "kosmo-scene::step",
    "kosmo-server-headless::display_commit",
    "kosmo-server-headless::input_take_records",
    "kosmo-server-headless::run_until_idle",
    "kosmo-server::keymap_lookup",
    "kosmo-server::open_session",
    "kosmo-server::tick_timers",
    "kosmo-surface::step",
];

/// The 2 client-side display-stack call probes, in lexicographical order.
const CLIENT_DISPLAY_ENTRIES: [&str; 2] = ["kosmo-backend-display::present", "kosmo-client::call"];

/// All 12 display-stack call probes combined, in lexicographical order.
const ALL_DISPLAY_ENTRIES: [&str; 12] = [
    "kosmo-backend-display::present",
    "kosmo-client::call",
    "kosmo-compositor::step_slice",
    "kosmo-focus::step",
    "kosmo-scene::step",
    "kosmo-server-headless::display_commit",
    "kosmo-server-headless::input_take_records",
    "kosmo-server-headless::run_until_idle",
    "kosmo-server::keymap_lookup",
    "kosmo-server::open_session",
    "kosmo-server::tick_timers",
    "kosmo-surface::step",
];

/// The framework call probes exercised by the calculator over the display
/// server, in lexicographical order.
const CLIENT_FRAMEWORK_ENTRIES: [&str; 39] = [
    "kosmo-jobs::open_session",
    "kosmo-jobs::poll",
    "kosmo-jobs::submit_group",
    "kosmo-jobs::take",
    "kosmo-math-controls::argument_hint",
    "kosmo-math-controls::formula",
    "kosmo-math-controls::math_view",
    "kosmo-math-controls::result_view",
    "kosmo-math-controls::settings_line",
    "kosmo-math-kalyx::convert",
    "kosmo-math-kalyx::read_output_line",
    "kosmo-math-layout::caret",
    "kosmo-math-layout::fit",
    "kosmo-math-layout::layout",
    "kosmo-math-model::edit",
    "kosmo-math-model::judge",
    "kosmo-math-model::linear_text",
    "kosmo-math-model::of_line",
    "kosmo-math-model::of_structure",
    "kosmo-math-model::parse",
    "kosmo-math-model::parts",
    "kosmo-math-model::render",
    "kosmo-math-model::shorten",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::edit",
    "kosmo-scratchpad::prepare",
    "kosmo-text::math",
    "kosmo-text::prepare",
    "kosmo-ui::deliver",
    "kosmo-ui::finish_with",
    "kosmo-ui::focus_check",
    "kosmo-ui::grid",
    "kosmo-ui::l10n_format",
    "kosmo-ui::measured_leaf",
    "kosmo-ui::run_round",
    "kosmo-ui::scroll_list",
];

/// All client-side call probes, those of the display stack and of the
/// framework, in lexicographical order.
const ALL_CLIENT_ENTRIES: [&str; 41] = [
    "kosmo-backend-display::present",
    "kosmo-client::call",
    "kosmo-jobs::open_session",
    "kosmo-jobs::poll",
    "kosmo-jobs::submit_group",
    "kosmo-jobs::take",
    "kosmo-math-controls::argument_hint",
    "kosmo-math-controls::formula",
    "kosmo-math-controls::math_view",
    "kosmo-math-controls::result_view",
    "kosmo-math-controls::settings_line",
    "kosmo-math-kalyx::convert",
    "kosmo-math-kalyx::read_output_line",
    "kosmo-math-layout::caret",
    "kosmo-math-layout::fit",
    "kosmo-math-layout::layout",
    "kosmo-math-model::edit",
    "kosmo-math-model::judge",
    "kosmo-math-model::linear_text",
    "kosmo-math-model::of_line",
    "kosmo-math-model::of_structure",
    "kosmo-math-model::parse",
    "kosmo-math-model::parts",
    "kosmo-math-model::render",
    "kosmo-math-model::shorten",
    "kosmo-render::finish",
    "kosmo-render::render",
    "kosmo-scratchpad::accept",
    "kosmo-scratchpad::deliver",
    "kosmo-scratchpad::edit",
    "kosmo-scratchpad::prepare",
    "kosmo-text::math",
    "kosmo-text::prepare",
    "kosmo-ui::deliver",
    "kosmo-ui::finish_with",
    "kosmo-ui::focus_check",
    "kosmo-ui::grid",
    "kosmo-ui::l10n_format",
    "kosmo-ui::measured_leaf",
    "kosmo-ui::run_round",
    "kosmo-ui::scroll_list",
];

/// What the calculator shows at the checkpoint: the derivative of `x^2`
/// in the result view and in the entry of the submission.
const VIEW: [&str; 5] = [
    "operation diff x",
    "input x^2 cursor 1.exponent.1",
    "result value (source 3, settings 0): 2*x",
    "history 1",
    "entry 1 job 1: diff x x^2 => value (source 3, settings 0): 2*x",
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

fn wait_for_duration(dur: Duration) {
    if dur.is_zero() {
        return;
    }
    let gate = (Mutex::new(()), Condvar::new());
    let guard = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = gate.1.wait_timeout(guard, dur);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServerPixels {
    width: u32,
    height: u32,
    stride: u32,
    format_code: u32,
    sha256: [u8; 32],
}

struct ChildGuard {
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ChildGuard {
    fn spawn(bin: &Path, width: u32, height: u32, epoch: u64) -> Self {
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-dcr-{pid}.sock"));
        let ctrl = dir.join(format!("k-dcr-{pid}.ctrl"));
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

        let child = Command::new(bin)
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
                &epoch.to_string(),
                "--format",
                "xrgb8888",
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
        let ctrl_stream = ctrl_stream.expect("timed out connecting to server control socket");
        ctrl_stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("set control socket read timeout");
        ctrl_stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .expect("set control socket write timeout");
        server.ctrl = Some(ctrl_stream);
        server
    }

    fn ctrl_mut(&mut self) -> &mut UnixStream {
        self.ctrl.as_mut().expect("control socket closed")
    }

    fn step(&mut self, expected_client_msgs: u64) -> (u64, u64) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_STEP;
        cmd[1..9].copy_from_slice(&expected_client_msgs.to_le_bytes());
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

impl Drop for ChildGuard {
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

struct ClientHarness {
    backend: DisplayBackend<HostClientTransport>,
    shell: Shell<Calculator<ControllableBackend>>,
    surface: SurfaceId,
    clock_ns: Arc<AtomicU64>,
    applied_reports: usize,
}

impl ClientHarness {
    fn connect(server: &Arc<Mutex<ChildGuard>>, sock_path: &str, plans: Vec<Plan>) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock_ns);
        let mut transport = HostClientTransport::connect(sock_path, move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        })
        .expect("connect HostClientTransport");

        let sync_mode = Arc::new(AtomicBool::new(true));
        let sync_expected = Arc::new(AtomicU64::new(0));
        let srv_hook = Arc::clone(server);
        let sync_flag = Arc::clone(&sync_mode);
        let sync_counter = Arc::clone(&sync_expected);
        transport.set_step_hook(move || {
            if sync_flag.load(Ordering::Acquire) {
                let target = sync_counter.fetch_add(1, Ordering::AcqRel) + 1;
                srv_hook.lock().unwrap().step(target);
            }
        });

        let mut backend = DisplayBackend::from_transport_with_virtual_clock(
            transport,
            Arc::clone(&clock_ns),
            resources(),
        )
        .expect("DisplayBackend::from_transport_with_virtual_clock");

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
            applied_reports: 0,
        }
    }

    fn messages_sent(&self) -> u64 {
        self.backend.session().transport().messages_sent()
    }

    fn set_clock(&self, ns: u64) {
        self.clock_ns.store(ns, Ordering::Relaxed);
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
}

fn drive_quiescent(server: &Arc<Mutex<ChildGuard>>, client: &mut ClientHarness) {
    for _ in 0..1024 {
        let live_msgs = client.messages_sent();
        let (req_delta, evt_delta) = server.lock().unwrap().step(live_msgs);
        let progressed = client.step_round();
        let live_msgs_after = client.messages_sent();
        if req_delta == 0 && evt_delta == 0 && !progressed && live_msgs_after == live_msgs {
            return;
        }
    }
    panic!("server and client did not reach quiescence within 1024 rounds");
}

#[test]
fn a_calculation_over_the_display_server_reaches_all_twelve_display_probes() {
    // 1. Before running, neither client probes nor server probes are recorded.
    assert!(
        probes::recorded().is_empty(),
        "client process must start with no recorded probes"
    );
    let before = probes::check(&ALL_CLIENT_ENTRIES).unwrap_err();
    assert_eq!(before.entries, ALL_CLIENT_ENTRIES);

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/calls.script");
    let script = Script::read(&path).expect("read calls.script");
    let header = script.header();
    let surface = main_surface().expect("main surface");
    assert_eq!((header.size, header.format), (surface.size, SURFACE_FORMAT));

    let bin = build_probed_headless_server();
    let srv = Arc::new(Mutex::new(ChildGuard::spawn(
        &bin,
        header.size.width(),
        header.size.height(),
        1,
    )));
    assert!(
        srv.lock().unwrap().get_probes().is_empty(),
        "unstepped server must report no recorded probes"
    );

    // 2. Replay calls.script over the headless display server.
    let sock_path = srv.lock().unwrap().sock_path.clone();
    let mut client = ClientHarness::connect(&srv, &sock_path, vec![reporting(OLD_LINE).unwrap()]);
    drive_quiescent(&srv, &mut client);

    let script_lines = script.lines();
    let mut idx = 0_usize;
    let mut saw_checkpoint = false;
    while idx < script_lines.len() {
        match &script_lines[idx].1 {
            Line::Key { event, .. } => {
                let time_ns = event.time.as_nanos();
                let mut packet = Vec::new();
                while idx < script_lines.len() {
                    if let Line::Key {
                        event: next_event, ..
                    } = &script_lines[idx].1
                        && next_event.time.as_nanos() == time_ns
                    {
                        let pressed = match next_event.action {
                            KeyAction::Press => true,
                            KeyAction::Release => false,
                            other => panic!("unexpected key action in calls.script: {other:?}"),
                        };
                        packet.push((next_event.usage.page, next_event.usage.id, pressed));
                        idx += 1;
                    } else {
                        break;
                    }
                }
                {
                    let mut server = srv.lock().unwrap();
                    server.advance_time(time_ns);
                    for &(page, id, pressed) in &packet {
                        server.inject_key(0, time_ns, page, id, pressed);
                    }
                    server.inject_packet_end(0, time_ns);
                }
                client.set_clock(time_ns);
                drive_quiescent(&srv, &mut client);
            }
            Line::Checkpoint => {
                drive_quiescent(&srv, &mut client);
                assert_eq!(client.shell.app().record(), VIEW);
                let pixels = srv
                    .lock()
                    .unwrap()
                    .read_back(0, 0)
                    .expect("server composited scanout at checkpoint");
                assert_eq!(pixels.width, header.size.width());
                assert_eq!(pixels.height, header.size.height());
                assert_eq!(pixels.stride, header.size.width() * 4);
                assert_eq!(pixels.format_code, XRGB8888_FORMAT_CODE);
                assert_ne!(pixels.sha256, [0_u8; 32]);
                saw_checkpoint = true;
                idx += 1;
            }
            other => panic!("unexpected script line: {other:?}"),
        }
    }
    assert!(saw_checkpoint, "calls.script must contain a checkpoint");

    let _ = client.backend.destroy_surface(client.surface);
    let _ = client.backend.shutdown();
    let final_msgs = client.messages_sent();
    srv.lock().unwrap().step(final_msgs);

    // 3. Query server probes and verify exact 10-entry match.
    let server_probes = srv.lock().unwrap().get_probes();
    assert_eq!(server_probes, SERVER_DISPLAY_ENTRIES);
    assert!(srv.lock().unwrap().stop().success());

    // 4. Verify the client probes (display stack and framework) and all 12
    //    display-stack probes combined.
    assert_eq!(probes::check(&CLIENT_DISPLAY_ENTRIES), Ok(()));
    assert_eq!(probes::check(&CLIENT_FRAMEWORK_ENTRIES), Ok(()));
    let client_probes = probes::recorded();
    assert_eq!(client_probes, ALL_CLIENT_ENTRIES);

    let mut combined: BTreeSet<String> = server_probes.into_iter().collect();
    for entry in client_probes {
        if CLIENT_DISPLAY_ENTRIES.contains(&entry) {
            combined.insert(entry.to_owned());
        }
    }
    let combined_vec: Vec<String> = combined.into_iter().collect();
    assert_eq!(combined_vec, ALL_DISPLAY_ENTRIES);
}
