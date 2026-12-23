//! Cross-process end-to-end tests driving the calculator over
//! `DisplayBackend<HostClientTransport>` against the step-mode
//! `kosmo-server-headless` binary.
//!
//! Covers:
//! - End-to-end replay of `tests/scripts/cancel.script`,
//!   `tests/scripts/late.script`, and `tests/scripts/undo.script` projected
//!   to raw input records, verified field-for-field against delivered key
//!   events, checkpoint view records, and server-composited scanout pixel
//!   digests across two independent runs. After each presentation of these
//!   and of the next script, the buffer is what drawing the whole display
//!   list gives, byte for byte.
//! - End-to-end replay of `tests/scripts/undo-isolation.script` across two
//!   independent calculator clients with focus switching via `ActivateView`,
//!   verifying per-line undo/redo isolation, focus-out group boundaries,
//!   and submitted history immutability across two independent runs.
//! - Stop-key (`F12`) short-press cancelling only the focused client's job
//!   while an unfocused client's job finishes normally.
//! - Focus migration and stale-generation input rejection leaving the
//!   previously focused client's `EditBuffer` unchanged.
//! - Client disconnect clearing all surviving server-side child objects for
//!   that session while leaving another connected client unaffected.
//! - A frame that the server discards while the client's event queue
//!   overflows, which the client draws again whole once it takes events again.

#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod support;

use std::fmt::Write as _;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kosmo_calc::{
    Calculator, INPUT_NAME, Jobs, RESULT_NAME, SURFACE_FORMAT, WINDOW_NAME, main_surface, resources,
};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::{
    ClientSession, HostClientTransport, ObjectId, ShellExtensionEvent, ShellViewRole,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{JobClock, JobLayer, Report, StopReason};
use kosmo_sdk::kosmo_platform::accesskit::{Role, TreeUpdate};
use kosmo_sdk::kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, PixelBufferMut, Platform, PlatformCaps, PlatformError, PlatformEvent,
    PlatformTestHooks, Presenter, ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort,
    SurfaceRequest, WaitEnd,
};
use kosmo_sdk::kosmo_render::{
    DisplayList, ImageStore, Rasterizer as _, RenderTarget, VelloRasterizer,
};
use kosmo_sdk::kosmo_testkit::query::find;
use kosmo_sdk::kosmo_testkit::script::{Line, Script};
use kosmo_sdk::kosmo_text::{FontSet, MONO_BYTES, SANS_BYTES};
use kosmo_sdk::kosmo_types::{
    BufferDesc, DamageRect, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};
use kosmo_sdk::kosmo_ui::Shell;
use support::{CalcDriver, MAIN, NEW_LINE, OLD_LINE, Step, backend, reporting};

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_QUERY_SESSION: u8 = 6;

const XRGB8888_FORMAT_CODE: u32 = 2;

const CANCEL_RECORD: &[u8] = include_bytes!("data/cancel.record");
const LATE_RECORD: &[u8] = include_bytes!("data/late.record");
const UNDO_RECORD: &[u8] = include_bytes!("data/undo.record");
const UNDO_ISOLATION_RECORD: &[u8] = include_bytes!("data/undo-isolation.record");
const CANCEL_SERVER_PIXELS: &str = include_str!("data/cancel-server.pixels");
const LATE_SERVER_PIXELS: &str = include_str!("data/late-server.pixels");
const UNDO_SERVER_PIXELS: &str = include_str!("data/undo-server.pixels");
const UNDO_ISOLATION_SERVER_PIXELS: &str = include_str!("data/undo-isolation-server.pixels");

const UNDO_SUM_LINE: &str = "value\t9\t0\t0\t6";
const ISOLATION_SUM_LINE: &str = "value\t3\t0\t0\t3";

const CANCEL_PRESSED: usize = 19;
const SHIFT_PRESSED: usize = 23;

const HID_PAGE_KEYBOARD: u16 = 0x07;
const HID_KEY_B: u16 = 0x0005;
const HID_KEY_D: u16 = 0x0007;
const HID_KEY_X: u16 = 0x001B;
const HID_KEY_2: u16 = 0x001F;
const HID_KEY_6: u16 = 0x0023;
const HID_KEY_9: u16 = 0x0026;
const HID_KEY_ENTER: u16 = 0x0028;
const HID_KEY_F12: u16 = 0x0045;
const HID_KEY_LEFT_CTRL: u16 = 0x00E0;
const HID_KEY_LEFT_SHIFT: u16 = 0x00E1;

static BINARY_PATH: OnceLock<PathBuf> = OnceLock::new();
static SOCKET_SEQ: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
}

fn headless_server_bin() -> &'static Path {
    BINARY_PATH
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SessionQuery {
    is_closed: bool,
    live_child_objects: u32,
    live_connections: u32,
    buffer_memory_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServerPixels {
    width: u32,
    height: u32,
    stride: u32,
    format_code: u32,
    sha256: [u8; 32],
}

impl ServerPixels {
    fn format_line(self) -> String {
        assert_eq!(self.format_code, XRGB8888_FORMAT_CODE);
        let mut hex = String::with_capacity(64);
        for byte in self.sha256 {
            let _ = write!(&mut hex, "{byte:02x}");
        }
        format!(
            "pixels {}x{} stride={} xrgb8888 sha256={hex}",
            self.width, self.height, self.stride
        )
    }
}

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

struct ServerProcess {
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerProcess {
    fn spawn(width: u32, height: u32, epoch: u64) -> Self {
        Self::spawn_with(width, height, epoch, &[])
    }

    fn spawn_with(width: u32, height: u32, epoch: u64, options: &[&str]) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-ce2e-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-ce2e-{pid}-{seq}.ctrl"));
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

        let bin = headless_server_bin();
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
            .args(options)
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

    fn query_session(&mut self, peer_id: u64) -> SessionQuery {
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
        SessionQuery {
            is_closed: rep[0] != 0,
            live_child_objects: u32::from_le_bytes(rep[1..5].try_into().unwrap()),
            live_connections: u32::from_le_bytes(rep[5..9].try_into().unwrap()),
            buffer_memory_count: u32::from_le_bytes(rep[9..13].try_into().unwrap()),
        }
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

struct NoTimeLimits;

impl JobClock for NoTimeLimits {
    fn now(&mut self) -> u64 {
        0
    }

    fn fork(&self) -> Box<dyn JobClock> {
        Box::new(NoTimeLimits)
    }
}

/// A buffer as a client presented it.
struct PresentedBuffer {
    surface: SurfaceId,
    desc: BufferDesc,
    bytes: Vec<u8>,
    /// Whether the presentation named only a part of the surface.
    partial: bool,
}

/// Draws whole display lists, to compare presented buffers with.
struct WholeRedraw {
    fonts: FontSet,
    rasterizer: VelloRasterizer,
}

impl WholeRedraw {
    fn new() -> Self {
        Self {
            fonts: FontSet::new(SANS_BYTES, MONO_BYTES).expect("font set"),
            rasterizer: VelloRasterizer::new(),
        }
    }

    /// The bytes of a buffer of `desc` into which all of `list` was drawn.
    fn bytes(&mut self, list: &DisplayList, desc: BufferDesc) -> Vec<u8> {
        let (width, height) = (desc.width(), desc.height());
        let frame = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul);
        let mut target = RenderTarget::new(frame.expect("frame desc")).expect("frame");
        let whole = target.whole();
        self.fonts
            .prepare(list, &mut self.rasterizer)
            .expect("prepare glyphs");
        self.rasterizer
            .render(
                list,
                &whole,
                self.fonts.glyphs(),
                &ImageStore::EMPTY,
                &mut target,
            )
            .expect("render");
        let mut bytes = vec![0; usize::try_from(desc.byte_len()).unwrap()];
        target
            .convert_into(&whole, desc, &mut bytes)
            .expect("convert");
        bytes
    }
}

/// Observing wrapper around `DisplayBackend<HostClientTransport>` that records
/// every `PlatformEvent::Key` delivered by the server verbatim, and every
/// buffer as it is presented.
struct ObservingPlatform<'a> {
    inner: &'a mut DisplayBackend<HostClientTransport>,
    observed_keys: &'a mut Vec<KeyEvent>,
    presented: Vec<PresentedBuffer>,
}

impl Platform for ObservingPlatform<'_> {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.inner.shutdown()
    }
}

impl EventSource for ObservingPlatform<'_> {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        let before = out.len();
        let end = self.inner.wait(deadline, out)?;
        for event in &out[before..] {
            if let PlatformEvent::Key { event, .. } = *event {
                self.observed_keys.push(event);
            }
        }
        Ok(end)
    }
}

impl Clock for ObservingPlatform<'_> {
    fn now(&self) -> MonoTime {
        self.inner.now()
    }
}

impl SurfacePort for ObservingPlatform<'_> {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.inner.create_surface(req)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.inner.destroy_surface(s)
    }
}

impl Presenter for ObservingPlatform<'_> {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.inner.buffer(s)
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        let buffer = self.inner.buffer(s)?;
        let named: u32 = damage.iter().map(|r| r.width() * r.height()).sum();
        self.presented.push(PresentedBuffer {
            surface: s,
            desc: buffer.desc,
            bytes: buffer.bytes.to_vec(),
            partial: named < buffer.desc.width() * buffer.desc.height(),
        });
        self.inner.present(s, damage)
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.inner.request_frame(s)
    }
}

impl ClipboardPort for ObservingPlatform<'_> {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        self.inner.set_clipboard(surface, snapshot)
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        self.inner.get_clipboard(surface, wanted_type)
    }
}

impl kosmo_calc::ClipboardOfferSource for ObservingPlatform<'_> {
    fn clipboard_offer_types(&self) -> &[String] {
        self.inner.clipboard_offer_types()
    }
}

impl Capabilities for ObservingPlatform<'_> {
    fn caps(&self) -> PlatformCaps {
        self.inner.caps()
    }
}

impl ResourceProvider for ObservingPlatform<'_> {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.inner.resource(id)
    }
}

impl AccessibilitySink for ObservingPlatform<'_> {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.inner.update(surface, update)
    }
}

struct ClientHarness {
    backend: DisplayBackend<HostClientTransport>,
    shell: Shell<Calculator<ControllableBackend>>,
    surface: SurfaceId,
    clock_ns: Arc<AtomicU64>,
    cancel_signal: Arc<AtomicUsize>,
    observed_keys: Vec<KeyEvent>,
    release: Vec<(Step, bool)>,
    keys_handled: usize,
    applied_reports: usize,
    deliveries_kept_line: Vec<bool>,
    record_lines: Vec<String>,
    whole_redraw: WholeRedraw,
    partial_presentations: usize,
}

impl ClientHarness {
    fn connect(
        server: &Arc<Mutex<ServerProcess>>,
        sock_path: &str,
        prior_msgs: u64,
        plans: Vec<Plan>,
        release: Vec<Step>,
    ) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock_ns);
        let mut transport = HostClientTransport::connect(sock_path, move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        })
        .expect("connect HostClientTransport");

        let cancel_signal = Arc::new(AtomicUsize::new(0));
        let signal_cb = Arc::clone(&cancel_signal);
        transport.set_cancel_handler(move |_scope| {
            signal_cb.fetch_add(1, Ordering::Release);
        });

        let sync_mode = Arc::new(AtomicBool::new(true));
        let sync_expected = Arc::new(AtomicU64::new(prior_msgs));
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
        let jobs = Jobs::with_cancel_signal(layer, Arc::clone(&cancel_signal))
            .expect("Jobs::with_cancel_signal");
        let shell = Shell::new(Calculator::new(jobs.session()), jobs);

        Self {
            backend,
            shell,
            surface,
            clock_ns,
            cancel_signal,
            observed_keys: Vec::new(),
            release: release.into_iter().map(|s| (s, false)).collect(),
            keys_handled: 0,
            applied_reports: 0,
            deliveries_kept_line: Vec::new(),
            record_lines: Vec::new(),
            whole_redraw: WholeRedraw::new(),
            partial_presentations: 0,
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
            || self.cancel_signal.load(Ordering::Acquire) > 0
    }

    fn step_round(&mut self) -> bool {
        let msgs_before = self.messages_sent();
        self.applied_reports = self.shell.port().layer().backend().sent().len();
        let line_before = self.shell.app().scratchpad().line().clone();
        let deadline = self.shell.next_deadline();
        let mut platform = ObservingPlatform {
            inner: &mut self.backend,
            observed_keys: &mut self.observed_keys,
            presented: Vec::new(),
        };
        let end = self
            .shell
            .run_round(&mut platform, deadline)
            .expect("shell.run_round");
        for buffer in platform.presented {
            let (_, list, _) = end
                .output
                .frames
                .iter()
                .find(|(surface, ..)| *surface == buffer.surface)
                .expect("a presentation shows a frame of its round");
            let whole = self.whole_redraw.bytes(list, buffer.desc);
            let differs = buffer.bytes.iter().zip(&whole).position(|(a, b)| a != b);
            assert_eq!(differs, None, "the buffer is not a whole redraw");
            self.partial_presentations += usize::from(buffer.partial);
        }
        let lines = end.output.record.lines();
        self.record_lines.extend(lines.iter().cloned());
        self.keys_handled += lines.iter().filter(|l| l.starts_with("key ")).count();
        if lines.iter().any(|l| l.starts_with("report ")) {
            let line_after = self.shell.app().scratchpad().line().clone();
            self.deliveries_kept_line.push(line_before == line_after);
        }

        let keys = self.keys_handled;
        let job_backend = self.shell.port_mut().layer_mut().controllable();
        let mut released_any = false;
        for (step, done) in &mut self.release {
            if !*done && keys >= step.keys && job_backend.received() > step.job {
                job_backend.release(step.job, step.gate);
                *done = true;
                released_any = true;
            }
        }

        let msgs_after = self.messages_sent();
        end.wait != WaitEnd::Idle
            || !end.output.frames.is_empty()
            || msgs_after != msgs_before
            || released_any
            || self.has_pending_work()
    }
}

fn drive_quiescent(
    server: &Arc<Mutex<ServerProcess>>,
    clients: &mut [&mut ClientHarness],
    closed_msgs: u64,
) {
    let mut last_state = String::new();
    for _ in 0..1024 {
        let live_msgs: u64 = clients.iter().map(|c| c.messages_sent()).sum();
        let (req_delta, evt_delta) = server.lock().unwrap().step(closed_msgs + live_msgs);
        let mut any_progress = req_delta > 0 || evt_delta > 0;
        let mut client_progress = Vec::new();
        for client in clients.iter_mut() {
            let progressed = client.step_round();
            client_progress.push((
                progressed,
                client.messages_sent(),
                client.shell.next_deadline(),
                client.shell.has_receipts(),
                client.shell.port().layer().backend().sent().len(),
                client.applied_reports,
            ));
            if progressed {
                any_progress = true;
            }
        }
        let live_msgs_after: u64 = clients.iter().map(|c| c.messages_sent()).sum();
        if live_msgs_after != live_msgs {
            any_progress = true;
        }
        last_state = format!(
            "req_delta={req_delta} evt_delta={evt_delta} live_msgs={live_msgs}->{live_msgs_after} clients={client_progress:?}"
        );
        if !any_progress {
            return;
        }
    }
    panic!("server and clients did not reach quiescence within 1024 rounds: {last_state}");
}

fn parse_expected_views(record_bytes: &[u8]) -> Vec<Vec<String>> {
    let text = std::str::from_utf8(record_bytes).expect("utf8 expected record");
    let mut lines = text.lines().peekable();
    let mut sections = Vec::new();
    while let Some(line) = lines.next() {
        if line.starts_with("checkpoint ") {
            let view_hdr = lines.next().expect("view header");
            let count: usize = view_hdr
                .strip_prefix("view ")
                .expect("view prefix")
                .parse()
                .expect("view count");
            let mut view = Vec::with_capacity(count);
            for _ in 0..count {
                view.push(lines.next().expect("view line").to_owned());
            }
            sections.push(view);
        }
    }
    sections
}

fn inject_key_packet(
    server: &Arc<Mutex<ServerProcess>>,
    clients: &mut [&mut ClientHarness],
    closed_msgs: u64,
    time_ns: u64,
    keys: &[(u16, u16, bool)],
) {
    {
        let mut srv = server.lock().unwrap();
        srv.advance_time(time_ns);
        for &(page, id, pressed) in keys {
            srv.inject_key(0, time_ns, page, id, pressed);
        }
        srv.inject_packet_end(0, time_ns);
    }
    for client in clients.iter() {
        client.set_clock(time_ns);
    }
    drive_quiescent(server, clients, closed_msgs);
}

struct E2eRunOutcome {
    views: Vec<Vec<String>>,
    pixels_text: String,
    deliveries_kept_line: Vec<bool>,
}

fn run_script_over_server(
    script_name: &str,
    plans: Vec<Plan>,
    release: Vec<Step>,
) -> E2eRunOutcome {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(script_name);
    let script = Script::read(&path).expect("read script");
    let header = script.header();
    let surface = main_surface().expect("main surface");
    assert_eq!((header.size, header.format), (surface.size, SURFACE_FORMAT));

    let srv = Arc::new(Mutex::new(ServerProcess::spawn(
        header.size.width(),
        header.size.height(),
        1,
    )));
    let sock_path = srv.lock().unwrap().sock_path.clone();

    let mut client = ClientHarness::connect(&srv, &sock_path, 0, plans, release);
    drive_quiescent(&srv, &mut [&mut client], 0);

    let mut expected_keys = Vec::new();
    let mut views = Vec::new();
    let mut pixels_text = String::new();
    let mut checkpoint_idx = 0_usize;
    let mut last_time_ns = 0_u64;

    let script_lines = script.lines();
    let mut idx = 0_usize;
    while idx < script_lines.len() {
        match &script_lines[idx].1 {
            Line::Key { event, .. } => {
                let time_ns = event.time.as_nanos();
                last_time_ns = time_ns;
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
                            other => panic!(
                                "dual-run script must only contain press/release, got {other:?}"
                            ),
                        };
                        expected_keys.push(*next_event);
                        packet.push((next_event.usage.page, next_event.usage.id, pressed));
                        idx += 1;
                    } else {
                        break;
                    }
                }
                inject_key_packet(&srv, &mut [&mut client], 0, time_ns, &packet);
            }
            Line::Time(time) => {
                let time_ns = time.as_nanos();
                last_time_ns = time_ns;
                srv.lock().unwrap().advance_time(time_ns);
                client.set_clock(time_ns);
                drive_quiescent(&srv, &mut [&mut client], 0);
                idx += 1;
            }
            Line::Checkpoint => {
                checkpoint_idx += 1;
                drive_quiescent(&srv, &mut [&mut client], 0);
                views.push(client.shell.app().record());
                let pixels = srv
                    .lock()
                    .unwrap()
                    .read_back(0, 0)
                    .expect("server composited scanout at checkpoint");
                assert_eq!(pixels.width, header.size.width());
                assert_eq!(pixels.height, header.size.height());
                assert_eq!(pixels.stride, header.size.width() * 4);
                assert_eq!(pixels.format_code, XRGB8888_FORMAT_CODE);
                let _ = writeln!(
                    &mut pixels_text,
                    "checkpoint {checkpoint_idx} at {last_time_ns}\n{}",
                    pixels.format_line()
                );
                idx += 1;
            }
            other => panic!("unexpected script line: {other:?}"),
        }
    }

    // Verify every server-delivered KeyEvent matches the script field-for-field.
    assert_eq!(
        client.observed_keys.len(),
        expected_keys.len(),
        "key event count mismatch for {script_name}"
    );
    for (i, (actual, expected)) in client
        .observed_keys
        .iter()
        .zip(expected_keys.iter())
        .enumerate()
    {
        assert_eq!(
            (actual.usage, actual.meaning, actual.mods, actual.action),
            (
                expected.usage,
                expected.meaning,
                expected.mods,
                expected.action
            ),
            "key event {i} mismatch in {script_name}: actual={actual:?}, expected={expected:?}"
        );
    }
    assert!(client.partial_presentations > 0);

    let _ = client.backend.destroy_surface(client.surface);
    let _ = client.backend.shutdown();
    let final_msgs = client.messages_sent();
    srv.lock().unwrap().step(final_msgs);
    assert!(srv.lock().unwrap().stop().success());

    E2eRunOutcome {
        views,
        pixels_text,
        deliveries_kept_line: client.deliveries_kept_line,
    }
}

#[test]
fn cancel_script_end_to_end_over_headless_server_is_deterministic() {
    let expected_views = parse_expected_views(CANCEL_RECORD);
    let mut first_run: Option<E2eRunOutcome> = None;

    for _ in 0..2 {
        let plans = vec![
            reporting(OLD_LINE)
                .unwrap()
                .gate(Gate::Between(0), Release::Manual),
            reporting(NEW_LINE).unwrap(),
        ];
        let release = vec![Step {
            job: 0,
            gate: Gate::Between(0),
            keys: CANCEL_PRESSED,
        }];
        let outcome = run_script_over_server("cancel.script", plans, release);
        assert_eq!(outcome.views, expected_views);
        assert_eq!(outcome.pixels_text, CANCEL_SERVER_PIXELS);
        if let Some(ref prev) = first_run {
            assert_eq!(outcome.views, prev.views);
            assert_eq!(outcome.pixels_text, prev.pixels_text);
        } else {
            first_run = Some(outcome);
        }
    }
}

#[test]
fn late_script_end_to_end_over_headless_server_is_deterministic() {
    let expected_views = parse_expected_views(LATE_RECORD);
    let mut first_run: Option<E2eRunOutcome> = None;

    for _ in 0..2 {
        let plans = vec![
            reporting(OLD_LINE)
                .unwrap()
                .gate(Gate::Finished, Release::Manual),
            reporting(NEW_LINE).unwrap(),
        ];
        let release = vec![Step {
            job: 0,
            gate: Gate::Finished,
            keys: SHIFT_PRESSED,
        }];
        let outcome = run_script_over_server("late.script", plans, release);
        assert_eq!(outcome.views, expected_views);
        assert_eq!(outcome.pixels_text, LATE_SERVER_PIXELS);
        assert_eq!(outcome.deliveries_kept_line, vec![true, true]);
        if let Some(ref prev) = first_run {
            assert_eq!(outcome.views, prev.views);
            assert_eq!(outcome.pixels_text, prev.pixels_text);
        } else {
            first_run = Some(outcome);
        }
    }
}

fn type_diff_x_squared_and_execute(
    server: &Arc<Mutex<ServerProcess>>,
    clients: &mut [&mut ClientHarness],
    closed_msgs: u64,
    start_ns: u64,
) -> u64 {
    let sequence = [
        (HID_KEY_LEFT_CTRL, true),
        (HID_KEY_D, true),
        (HID_KEY_D, false),
        (HID_KEY_LEFT_CTRL, false),
        (HID_KEY_X, true),
        (HID_KEY_X, false),
        (HID_KEY_LEFT_SHIFT, true),
        (HID_KEY_6, true),
        (HID_KEY_6, false),
        (HID_KEY_LEFT_SHIFT, false),
        (HID_KEY_2, true),
        (HID_KEY_2, false),
        (HID_KEY_ENTER, true),
        (HID_KEY_ENTER, false),
    ];
    let mut t = start_ns;
    for (usage, pressed) in sequence {
        t += 500_000;
        inject_key_packet(
            server,
            clients,
            closed_msgs,
            t,
            &[(HID_PAGE_KEYBOARD, usage, pressed)],
        );
    }
    t
}

#[test]
fn stop_key_short_press_cancels_only_focused_client_job() {
    let srv = Arc::new(Mutex::new(ServerProcess::spawn(480, 200, 1)));
    let sock_path = srv.lock().unwrap().sock_path.clone();

    let plan_gated = || {
        vec![
            reporting(OLD_LINE)
                .unwrap()
                .gate(Gate::Between(0), Release::Manual),
        ]
    };

    // Connect client 1, give it focus, and submit a gated job.
    let mut c1 = ClientHarness::connect(&srv, &sock_path, 0, plan_gated(), Vec::new());
    drive_quiescent(&srv, &mut [&mut c1], 0);
    let mut t = type_diff_x_squared_and_execute(&srv, &mut [&mut c1], 0, 0);
    assert_eq!(c1.shell.port().unfinished(), 1);
    assert!(!c1.shell.port().layer().backend().was_cancelled(0));

    // Connect client 2; FullscreenPolicy shifts focus to client 2. Submit its gated job.
    let c1_msgs = c1.messages_sent();
    let mut c2 = ClientHarness::connect(&srv, &sock_path, c1_msgs, plan_gated(), Vec::new());
    drive_quiescent(&srv, &mut [&mut c1, &mut c2], 0);
    t = type_diff_x_squared_and_execute(&srv, &mut [&mut c1, &mut c2], 0, t);
    assert_eq!(c2.shell.port().unfinished(), 1);
    assert!(!c2.shell.port().layer().backend().was_cancelled(0));

    // Inject F12 stop-key press + release while client 2 holds focus.
    t += 500_000;
    inject_key_packet(
        &srv,
        &mut [&mut c1, &mut c2],
        0,
        t,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F12, true)],
    );
    t += 500_000;
    inject_key_packet(
        &srv,
        &mut [&mut c1, &mut c2],
        0,
        t,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F12, false)],
    );

    assert!(c2.shell.port().layer().backend().was_cancelled(0));
    assert!(!c1.shell.port().layer().backend().was_cancelled(0));

    // Release both gates and drive both clients to completion.
    c1.shell
        .port_mut()
        .layer_mut()
        .controllable()
        .release(0, Gate::Between(0));
    c2.shell
        .port_mut()
        .layer_mut()
        .controllable()
        .release(0, Gate::Between(0));
    drive_quiescent(&srv, &mut [&mut c1, &mut c2], 0);

    // Client 2's job ended Cancelled with no result shown.
    let c2_ends: Vec<_> = c2
        .shell
        .port()
        .layer()
        .backend()
        .sent()
        .iter()
        .filter_map(|r| match r {
            Report::Finished(end) => Some((end.requests().len(), end.stop())),
            _ => None,
        })
        .collect();
    assert_eq!(c2_ends, vec![(0, Some(StopReason::Cancellation))]);
    assert!(c2.shell.app().record().iter().any(|l| l == "result -"));
    assert!(
        c2.shell
            .app()
            .record()
            .iter()
            .any(|l| l.contains("the job was cancelled"))
    );

    // Client 1's job finished normally with 2*x.
    let c1_ends: Vec<_> = c1
        .shell
        .port()
        .layer()
        .backend()
        .sent()
        .iter()
        .filter_map(|r| match r {
            Report::Finished(end) => Some((end.requests().len(), end.stop())),
            _ => None,
        })
        .collect();
    assert_eq!(c1_ends, vec![(1, None)]);
    assert!(
        c1.shell
            .app()
            .record()
            .iter()
            .any(|l| l == "result value (source 3, settings 0): 2*x")
    );

    assert!(srv.lock().unwrap().stop().success());
}

#[test]
fn stale_generation_input_after_focus_change_leaves_edit_buffer_unchanged() {
    let srv = Arc::new(Mutex::new(ServerProcess::spawn(480, 200, 1)));
    let sock_path = srv.lock().unwrap().sock_path.clone();

    let mut c1 = ClientHarness::connect(&srv, &sock_path, 0, Vec::new(), Vec::new());
    drive_quiescent(&srv, &mut [&mut c1], 0);

    let (g1_stamp, g1_holds) = c1
        .shell
        .runtime()
        .focus(c1.surface)
        .expect("c1 initial focus");
    assert!(g1_holds);

    // Type x^2 into client 1 and snapshot its EditBuffer.
    let mut t = 0_u64;
    for (usage, pressed) in [
        (HID_KEY_X, true),
        (HID_KEY_X, false),
        (HID_KEY_LEFT_SHIFT, true),
        (HID_KEY_6, true),
        (HID_KEY_6, false),
        (HID_KEY_LEFT_SHIFT, false),
        (HID_KEY_2, true),
        (HID_KEY_2, false),
    ] {
        t += 500_000;
        inject_key_packet(
            &srv,
            &mut [&mut c1],
            0,
            t,
            &[(HID_PAGE_KEYBOARD, usage, pressed)],
        );
    }
    let snapshot_c1 = c1.shell.app().scratchpad().line().clone();
    assert!(
        c1.shell
            .app()
            .record()
            .iter()
            .any(|l| l == "input x^2 cursor 3")
    );

    // Connect client 2 -> focus moves to client 2 (g2 > g1) and client 1 loses focus.
    let c1_msgs = c1.messages_sent();
    let mut c2 = ClientHarness::connect(&srv, &sock_path, c1_msgs, Vec::new(), Vec::new());
    drive_quiescent(&srv, &mut [&mut c1, &mut c2], 0);

    let (c1_after_leave_stamp, c1_after_leave_holds) = c1
        .shell
        .runtime()
        .focus(c1.surface)
        .expect("c1 focus record after leave");
    assert_eq!(c1_after_leave_stamp, g1_stamp);
    assert!(!c1_after_leave_holds);

    let (g2_stamp, g2_holds) = c2
        .shell
        .runtime()
        .focus(c2.surface)
        .expect("c2 focus record");
    assert!(g2_holds);
    assert!(g2_stamp.generation > g1_stamp.generation);

    // Server-injected keystrokes route exclusively to client 2.
    t += 500_000;
    inject_key_packet(
        &srv,
        &mut [&mut c1, &mut c2],
        0,
        t,
        &[(HID_PAGE_KEYBOARD, HID_KEY_9, true)],
    );
    t += 500_000;
    inject_key_packet(
        &srv,
        &mut [&mut c1, &mut c2],
        0,
        t,
        &[(HID_PAGE_KEYBOARD, HID_KEY_9, false)],
    );
    assert!(
        c2.shell
            .app()
            .record()
            .iter()
            .any(|l| l == "input 9 cursor 1")
    );
    assert_eq!(*c1.shell.app().scratchpad().line(), snapshot_c1);

    // Disconnect client 2 so focus returns to client 1 at generation g3 > g2 > g1.
    let _ = c2.backend.destroy_surface(c2.surface);
    let _ = c2.backend.shutdown();
    let closed_msgs = c2.messages_sent();
    drop(c2);
    drive_quiescent(&srv, &mut [&mut c1], closed_msgs);

    let (g3_stamp, g3_holds) = c1
        .shell
        .runtime()
        .focus(c1.surface)
        .expect("c1 focus after return");
    assert!(g3_holds);
    assert!(g3_stamp.generation > g2_stamp.generation);
    assert!(g3_stamp.generation > FocusGen::new(1));

    // Inject a stale-generation PlatformEvent::Key carrying old stamp g1 into client 1.
    let stale_stamp = Stamp::new(g1_stamp.epoch, g1_stamp.generation);
    let stale_key = KeyEvent {
        usage: HidUsage::new(HID_PAGE_KEYBOARD, HID_KEY_9),
        meaning: KeyMeaning::Char('9'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(t + 500_000),
        synthetic: false,
    };
    c1.backend
        .inject(PlatformEvent::Key {
            surface: c1.surface,
            stamp: stale_stamp,
            event: stale_key,
        })
        .expect("inject stale-generation key");
    c1.record_lines.clear();
    drive_quiescent(&srv, &mut [&mut c1], closed_msgs);

    // Focus-generation guard dropped the stale key and left EditBuffer identical.
    assert_eq!(*c1.shell.app().scratchpad().line(), snapshot_c1);
    assert_eq!(c1.shell.runtime().counts().dropped_generation, 1);
    assert!(
        c1.record_lines
            .iter()
            .any(|line| line.contains("dropped generation")),
        "expected generation drop in record lines: {:?}",
        c1.record_lines
    );

    assert!(srv.lock().unwrap().stop().success());
}

#[test]
fn client_disconnect_leaves_zero_child_objects_and_other_client_unaffected() {
    let srv = Arc::new(Mutex::new(ServerProcess::spawn(480, 200, 1)));
    let sock_path = srv.lock().unwrap().sock_path.clone();

    // Client 1 gets PeerId(2), Client 2 gets PeerId(4).
    let mut c1 = ClientHarness::connect(&srv, &sock_path, 0, Vec::new(), Vec::new());
    drive_quiescent(&srv, &mut [&mut c1], 0);

    let c1_msgs = c1.messages_sent();
    let mut c2 = ClientHarness::connect(
        &srv,
        &sock_path,
        c1_msgs,
        vec![reporting(OLD_LINE).unwrap()],
        Vec::new(),
    );
    drive_quiescent(&srv, &mut [&mut c1, &mut c2], 0);

    let before_c1 = srv.lock().unwrap().query_session(2);
    assert!(!before_c1.is_closed);
    assert!(before_c1.live_child_objects >= 5, "{before_c1:?}");
    assert_eq!(before_c1.live_connections, 2);

    let initial_pixels = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("initial composited frame");

    // Disconnect client 1 and close its socket.
    let _ = c1.backend.shutdown();
    let closed_msgs = c1.messages_sent();
    drop(c1);

    let mut after_c1 = srv.lock().unwrap().query_session(2);
    for _ in 0..100 {
        drive_quiescent(&srv, &mut [&mut c2], closed_msgs);
        after_c1 = srv.lock().unwrap().query_session(2);
        if after_c1.is_closed {
            break;
        }
        std::thread::yield_now();
    }
    assert!(after_c1.is_closed, "expected c1 closed: {after_c1:?}");
    assert_eq!(after_c1.live_child_objects, 0);
    assert_eq!(after_c1.live_connections, 1);

    let live_c2 = srv.lock().unwrap().query_session(4);
    assert!(!live_c2.is_closed);
    assert!(live_c2.live_child_objects >= 5, "{live_c2:?}");

    // Client 2 continues editing, computing, and compositing a new frame.
    let _ = type_diff_x_squared_and_execute(&srv, &mut [&mut c2], closed_msgs, 0);
    assert!(
        c2.shell
            .app()
            .record()
            .iter()
            .any(|l| l == "input x^2 cursor 3")
    );
    assert!(
        c2.shell
            .app()
            .record()
            .iter()
            .any(|l| l == "result value (source 3, settings 0): 2*x")
    );
    let updated_pixels = srv
        .lock()
        .unwrap()
        .read_back(0, 0)
        .expect("updated composited frame");
    assert_ne!(updated_pixels.sha256, initial_pixels.sha256);

    assert!(srv.lock().unwrap().stop().success());
}

fn record_mismatch(diffs: &mut Vec<String>, label: &str, actual: &str, expected: &str) {
    if actual == expected {
        return;
    }
    let first = actual
        .lines()
        .zip(expected.lines())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| actual.lines().count().min(expected.lines().count()));
    diffs.push(format!(
        "{label} differs from checked-in expected text at line {}:\n--- ACTUAL BEGIN ({label}) ---\n{actual}--- ACTUAL END ({label}) ---",
        first + 1
    ));
}

#[test]
fn undo_script_end_to_end_over_headless_server_is_deterministic() {
    let expected_record = std::str::from_utf8(UNDO_RECORD).expect("utf8 undo.record");
    let expected_views = parse_expected_views(UNDO_RECORD);
    assert_eq!(expected_views.len(), 6);
    let mut diffs = Vec::new();

    // 1. Two independent runs on the framework's headless backend match undo.record byte for byte.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/undo.script");
    let script = Script::read(&path).expect("read undo.script");
    let mut first_headless: Option<String> = None;
    for _ in 0..2 {
        let mut hbackend = backend().expect("headless backend");
        let mut driver =
            CalcDriver::new(vec![reporting(UNDO_SUM_LINE).unwrap()], Vec::new()).unwrap();
        let record = script
            .run(&mut hbackend, &mut driver)
            .expect("run undo.script");
        let text = record.text();
        record_mismatch(&mut diffs, "undo.record", &text, expected_record);
        if let Some(ref prev) = first_headless {
            assert_eq!(&text, prev);
        } else {
            let tree = hbackend.a11y_tree(MAIN).unwrap().unwrap();
            find(tree, Role::Window, WINDOW_NAME).unwrap();
            let input_id = find(tree, Role::TextInput, INPUT_NAME).unwrap();
            assert_eq!(tree.node(input_id).unwrap().value(), Some("1+2+3"));
            let result_id = find(tree, Role::Status, RESULT_NAME).unwrap();
            assert_eq!(
                tree.node(result_id).unwrap().value(),
                Some("value (source 9, settings 0): 6")
            );
            first_headless = Some(text);
        }
    }

    // 2. Two independent runs over kosmo-server-headless match undo.record views and undo-server.pixels.
    let mut first_server: Option<E2eRunOutcome> = None;
    for _ in 0..2 {
        let plans = vec![reporting(UNDO_SUM_LINE).unwrap()];
        let outcome = run_script_over_server("undo.script", plans, Vec::new());
        assert_eq!(outcome.views, expected_views);
        record_mismatch(
            &mut diffs,
            "undo-server.pixels",
            &outcome.pixels_text,
            UNDO_SERVER_PIXELS,
        );
        if let Some(ref prev) = first_server {
            assert_eq!(outcome.views, prev.views);
            assert_eq!(outcome.pixels_text, prev.pixels_text);
        } else {
            first_server = Some(outcome);
        }
    }

    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

struct ShellFocusController {
    session: ClientSession<HostClientTransport>,
    manager: ObjectId,
    sync_mode: Arc<AtomicBool>,
    registered_views: Vec<u64>,
}

impl ShellFocusController {
    fn connect(server: &Arc<Mutex<ServerProcess>>, shell_path: &str) -> Self {
        let mut transport = HostClientTransport::connect(shell_path, || MonoTime::ZERO)
            .expect("connect shell transport");
        let sync_mode = Arc::new(AtomicBool::new(true));
        let sync_flag = Arc::clone(&sync_mode);
        let srv_hook = Arc::clone(server);
        transport.set_step_hook(move || {
            if !sync_flag.load(Ordering::Acquire) {
                return;
            }
            let mut srv = srv_hook.lock().unwrap();
            for _ in 0..10_000 {
                let (reqs, _) = srv.step(0);
                if reqs > 0 {
                    return;
                }
                std::thread::yield_now();
            }
            panic!("shell step_hook timed out waiting for server");
        });
        let mut session =
            ClientSession::connect(transport, 1, None).expect("connect shell session");
        let version = session
            .welcome()
            .has_shell_manager()
            .expect("server must advertise ShellManager on .shell socket");
        let manager = session
            .bind_shell_manager(version, None)
            .expect("bind ShellManager");
        sync_mode.store(false, Ordering::Release);
        Self {
            session,
            manager,
            sync_mode,
            registered_views: Vec::new(),
        }
    }

    fn messages_sent(&self) -> u64 {
        self.session.transport().messages_sent()
    }

    fn drain_registrations(&mut self) {
        // Keep `sync_mode` false while polling so an empty queue returns Idle
        // immediately without invoking the synchronous-RPC step hook.
        let _ = self
            .session
            .wait_any_events(Some(MonoTime::ZERO))
            .expect("poll shell events");
        while let Some(evt) = self.session.pop_shell_event() {
            if let ShellExtensionEvent::ViewAppeared {
                view_id,
                role: ShellViewRole::Application,
                ..
            } = evt
                && !self.registered_views.contains(&view_id)
            {
                self.registered_views.push(view_id);
            }
        }
    }

    fn activate(&mut self, view_id: u64) {
        self.sync_mode.store(true, Ordering::Release);
        let res = self.session.activate_view(self.manager, view_id, None);
        self.sync_mode.store(false, Ordering::Release);
        res.expect("activate_view");
    }
}

fn run_undo_isolation_over_server() -> (String, String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/undo-isolation.script");
    let script = Script::read(&path).expect("read undo-isolation.script");
    let header = script.header();
    let surface = main_surface().expect("main surface");
    assert_eq!((header.size, header.format), (surface.size, SURFACE_FORMAT));

    let srv = Arc::new(Mutex::new(ServerProcess::spawn(
        header.size.width(),
        header.size.height(),
        1,
    )));
    let (sock_path, shell_path) = {
        let s = srv.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };

    let mut shell_ctrl = ShellFocusController::connect(&srv, &shell_path);
    let mut c1 = ClientHarness::connect(
        &srv,
        &sock_path,
        shell_ctrl.messages_sent(),
        vec![reporting(ISOLATION_SUM_LINE).unwrap()],
        Vec::new(),
    );
    drive_quiescent(&srv, &mut [&mut c1], shell_ctrl.messages_sent());
    shell_ctrl.drain_registrations();

    let mut c2 = ClientHarness::connect(
        &srv,
        &sock_path,
        shell_ctrl.messages_sent() + c1.messages_sent(),
        Vec::new(),
        Vec::new(),
    );
    drive_quiescent(&srv, &mut [&mut c1, &mut c2], shell_ctrl.messages_sent());
    shell_ctrl.drain_registrations();
    assert_eq!(
        shell_ctrl.registered_views.len(),
        2,
        "expected 2 registered app views, got {:?}",
        shell_ctrl.registered_views
    );
    let views = [
        shell_ctrl.registered_views[0],
        shell_ctrl.registered_views[1],
    ];

    let mut active_client = 1_usize;
    let mut expected_keys: [Vec<KeyEvent>; 2] = [Vec::new(), Vec::new()];
    let mut record_text = String::new();
    let mut pixels_text = String::new();
    let mut checkpoint_idx = 0_usize;
    let mut last_time_ns = 0_u64;

    let script_lines = script.lines();
    let mut idx = 0_usize;
    while idx < script_lines.len() {
        match &script_lines[idx].1 {
            Line::Focus {
                enter: true,
                surface,
                stamp,
            } => {
                let target_idx = surface
                    .get()
                    .checked_sub(1)
                    .and_then(|i| usize::try_from(i).ok())
                    .expect("surface index");
                assert!(target_idx < 2, "unexpected surface index {target_idx}");
                let prev_idx = active_client;
                shell_ctrl.activate(views[target_idx]);
                active_client = target_idx;
                drive_quiescent(&srv, &mut [&mut c1, &mut c2], shell_ctrl.messages_sent());
                shell_ctrl.drain_registrations();
                let clients = [&c1, &c2];
                let target = clients[target_idx];
                assert_eq!(
                    target.shell.runtime().focus(target.surface),
                    Some((*stamp, true)),
                    "client {} did not receive expected focus stamp {stamp:?}",
                    target_idx + 1
                );
                if prev_idx != target_idx {
                    let prev = clients[prev_idx];
                    assert!(
                        prev.shell
                            .runtime()
                            .focus(prev.surface)
                            .is_some_and(|(_, holds)| !holds),
                        "previous client {} still holds focus",
                        prev_idx + 1
                    );
                    assert!(
                        !prev.shell.app().scratchpad().is_undo_group_open(),
                        "FocusOut must close active undo group on client {}",
                        prev_idx + 1
                    );
                }
                idx += 1;
            }
            Line::Key { event, .. } => {
                let time_ns = event.time.as_nanos();
                last_time_ns = time_ns;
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
                            other => panic!(
                                "undo-isolation script must only contain press/release, got {other:?}"
                            ),
                        };
                        expected_keys[active_client].push(*next_event);
                        packet.push((next_event.usage.page, next_event.usage.id, pressed));
                        idx += 1;
                    } else {
                        break;
                    }
                }
                inject_key_packet(
                    &srv,
                    &mut [&mut c1, &mut c2],
                    shell_ctrl.messages_sent(),
                    time_ns,
                    &packet,
                );
            }
            Line::Time(time) => {
                let time_ns = time.as_nanos();
                last_time_ns = time_ns;
                srv.lock().unwrap().advance_time(time_ns);
                c1.set_clock(time_ns);
                c2.set_clock(time_ns);
                drive_quiescent(&srv, &mut [&mut c1, &mut c2], shell_ctrl.messages_sent());
                idx += 1;
            }
            Line::Checkpoint => {
                checkpoint_idx += 1;
                drive_quiescent(&srv, &mut [&mut c1, &mut c2], shell_ctrl.messages_sent());
                let _ = writeln!(
                    &mut record_text,
                    "checkpoint {checkpoint_idx} at {last_time_ns}"
                );
                for (client_num, client) in [(1_usize, &c1), (2_usize, &c2)] {
                    let view = client.shell.app().record();
                    let _ = writeln!(&mut record_text, "client {client_num}");
                    let _ = writeln!(&mut record_text, "view {}", view.len());
                    for line in view {
                        let _ = writeln!(&mut record_text, "{line}");
                    }
                }
                let pixels = srv
                    .lock()
                    .unwrap()
                    .read_back(0, 0)
                    .expect("server composited scanout at checkpoint");
                assert_eq!(pixels.width, header.size.width());
                assert_eq!(pixels.height, header.size.height());
                assert_eq!(pixels.stride, header.size.width() * 4);
                assert_eq!(pixels.format_code, XRGB8888_FORMAT_CODE);
                let _ = writeln!(
                    &mut pixels_text,
                    "checkpoint {checkpoint_idx} at {last_time_ns}\n{}",
                    pixels.format_line()
                );
                idx += 1;
            }
            other => panic!("unexpected line in undo-isolation.script: {other:?}"),
        }
    }

    // Verify every server-delivered KeyEvent on both clients matches the script field-for-field.
    for (client_idx, client) in [&c1, &c2].into_iter().enumerate() {
        assert_eq!(
            client.observed_keys.len(),
            expected_keys[client_idx].len(),
            "key event count mismatch for client {}",
            client_idx + 1
        );
        for (i, (actual, expected)) in client
            .observed_keys
            .iter()
            .zip(expected_keys[client_idx].iter())
            .enumerate()
        {
            assert_eq!(
                (actual.usage, actual.meaning, actual.mods, actual.action),
                (
                    expected.usage,
                    expected.meaning,
                    expected.mods,
                    expected.action
                ),
                "client {} key event {i} mismatch: actual={actual:?}, expected={expected:?}",
                client_idx + 1
            );
        }
    }

    assert!(c1.partial_presentations > 0);
    assert!(c2.partial_presentations > 0);

    // Verify Client 1's submitted history entry stayed immutable while Client 2 kept empty history.
    assert_eq!(c1.shell.app().scratchpad().history().len(), 1);
    assert_eq!(c2.shell.app().scratchpad().history().len(), 0);
    assert_eq!(
        c1.shell.app().scratchpad().history()[0]
            .input()
            .version()
            .get(),
        3
    );

    let _ = c1.backend.destroy_surface(c1.surface);
    let _ = c1.backend.shutdown();
    let _ = c2.backend.destroy_surface(c2.surface);
    let _ = c2.backend.shutdown();
    let final_msgs = shell_ctrl.messages_sent() + c1.messages_sent() + c2.messages_sent();
    srv.lock().unwrap().step(final_msgs);
    assert!(srv.lock().unwrap().stop().success());

    (record_text, pixels_text)
}

#[test]
fn undo_isolation_script_over_headless_server_is_deterministic() {
    let expected_record =
        std::str::from_utf8(UNDO_ISOLATION_RECORD).expect("utf8 undo-isolation.record");
    let mut first_run: Option<(String, String)> = None;
    let mut diffs = Vec::new();

    for _ in 0..2 {
        let (record_text, pixels_text) = run_undo_isolation_over_server();
        record_mismatch(
            &mut diffs,
            "undo-isolation.record",
            &record_text,
            expected_record,
        );
        record_mismatch(
            &mut diffs,
            "undo-isolation-server.pixels",
            &pixels_text,
            UNDO_ISOLATION_SERVER_PIXELS,
        );
        if let Some(ref prev) = first_run {
            assert_eq!((&record_text, &pixels_text), (&prev.0, &prev.1));
        } else {
            first_run = Some((record_text, pixels_text));
        }
    }

    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

/// A frame that the server discards during an overflow. The notice is lost, so
/// only the overflow itself can make the client draw the frame again. The
/// calculator would hide that, because each key makes it draw.
mod discarded_during_overflow {
    use kosmo_sdk::kosmo_platform::{PixelSize, SurfaceRole};
    use kosmo_sdk::kosmo_types::{Fx, PixelFormat, Point, Rect, Size};
    use kosmo_sdk::kosmo_ui::{
        App, ColorToken, Command as UiCommand, CommandId, Control, DrawContext, JobPort, Key, Kind,
        Message, Node, Out, View,
    };

    use super::*;

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 48;
    const FLIP: CommandId = CommandId::new("kosmo-test", "Flip", false);

    fn size() -> Size {
        let pixels = |length: u32| Fx::from_pixels(i32::try_from(length).unwrap()).unwrap();
        Size::new(pixels(WIDTH), pixels(HEIGHT)).unwrap()
    }

    /// Fills the window with one of two colors.
    #[derive(Clone, PartialEq)]
    struct Fill {
        flipped: bool,
    }

    impl Control<Flip> for Fill {
        type State = ();

        fn kind(&self) -> Kind {
            Kind::new("fill")
        }

        fn layout(&self, _: &()) -> Node<'_> {
            Node::Fixed(size())
        }

        fn draw(&self, ctx: &mut DrawContext<'_, ()>) {
            let color = if self.flipped {
                ColorToken::Accent
            } else {
                ColorToken::Background
            };
            ctx.fill_rect(Rect::new(Point::new(Fx::ZERO, Fx::ZERO), size()), color);
        }
    }

    /// Changes its color with [`FLIP`] and handles no key.
    #[derive(Default)]
    struct Flip {
        flipped: bool,
    }

    impl App for Flip {
        type Message = ();
        type Control = Fill;
        type Port = FloodPort;

        fn update(&mut self, message: Message<Self>, _: &mut Out<Self>) {
            if matches!(message, Message::Own(())) {
                self.flipped = !self.flipped;
            }
        }

        fn view(&self) -> View<Fill> {
            View::new(
                Key::new(1),
                Fill {
                    flipped: self.flipped,
                },
            )
        }

        fn command(&self, command: &UiCommand) -> Option<()> {
            (command.id == FLIP).then_some(())
        }
    }

    /// A port without jobs. The shell asks it for reports after a round has
    /// taken its events and before it presents, and there, once armed, it
    /// makes the client's event queue overflow.
    struct FloodPort {
        server: Arc<Mutex<ServerProcess>>,
        armed: bool,
    }

    impl JobPort for FloodPort {
        type Request = ();
        type Submission = ();
        type Rejection = ();
        type CancelAnswer = ();
        type Report = ();

        fn submit(&mut self, (): ()) -> Result<(), ()> {
            Ok(())
        }

        fn cancel(&mut self, (): &()) {}

        /// 33 presses and releases are 66 events, two more than the queue
        /// takes. The server knows the last 32 keys, so it still knows the
        /// last one that the client gets, and accepts the frame that answers
        /// it without a frame credit.
        fn take_reports(&mut self, _: &mut Vec<()>) -> usize {
            if std::mem::take(&mut self.armed) {
                let mut server = self.server.lock().unwrap();
                for pair in 0..33 {
                    for (pressed, time_ns) in
                        [(true, 1_000 + pair * 200), (false, 1_100 + pair * 200)]
                    {
                        server.inject_key(0, time_ns, HID_PAGE_KEYBOARD, HID_KEY_B, pressed);
                        server.inject_packet_end(0, time_ns);
                    }
                }
                assert_eq!(server.step(0), (0, 65), "64 keys and the overflow");
            }
            0
        }
    }

    struct Client {
        backend: DisplayBackend<HostClientTransport>,
        shell: Shell<Flip>,
    }

    impl Client {
        /// Runs one round and returns the region of each frame.
        fn round(&mut self) -> (WaitEnd, Vec<Vec<DamageRect>>) {
            let end = self
                .shell
                .run_round(&mut self.backend, Some(MonoTime::ZERO))
                .expect("round");
            let regions = end
                .output
                .frames
                .iter()
                .map(|(_, _, damage)| damage.rects().to_vec())
                .collect();
            (end.wait, regions)
        }

        /// Runs rounds until one takes no event and draws nothing. Its wait has
        /// told the server how far the client has read.
        fn run_until_quiet(&mut self) -> Vec<Vec<DamageRect>> {
            let mut drawn = Vec::new();
            for _ in 0..16 {
                let (wait, regions) = self.round();
                if wait != WaitEnd::Events && regions.is_empty() {
                    return drawn;
                }
                drawn.extend(regions);
            }
            panic!("the rounds do not end: {drawn:?}");
        }

        fn flip(&mut self) {
            let flip = UiCommand {
                id: FLIP,
                text: None,
            };
            assert!(self.shell.dispatch_command(&flip, MonoTime::ZERO));
        }
    }

    /// A scratch case, not for merging: the window is smaller than the output.
    #[test]
    fn scratch_a_window_smaller_than_the_output() {
        for (width, height) in [(WIDTH, HEIGHT), (32, 24)] {
            let server = Arc::new(Mutex::new(ServerProcess::spawn_with(
                WIDTH,
                HEIGHT,
                1,
                &["--v2"],
            )));
            let sock_path = server.lock().unwrap().sock_path.clone();
            let mut transport =
                HostClientTransport::connect(&sock_path, || MonoTime::ZERO).expect("connect");
            let stepped = Arc::clone(&server);
            transport.set_step_hook(move || {
                stepped.lock().unwrap().step(0);
            });
            let mut backend =
                DisplayBackend::from_transport(transport, || MonoTime::ZERO, resources())
                    .expect("handshake");
            backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: PixelSize::new(width, height).unwrap(),
                    format: PixelFormat::Xrgb8888,
                })
                .expect("surface");
            let port = FloodPort {
                server: Arc::clone(&server),
                armed: false,
            };
            let mut shell = Shell::new(Flip::default(), port);
            for round in 0..6 {
                if round == 3 {
                    let flip = UiCommand {
                        id: FLIP,
                        text: None,
                    };
                    assert!(shell.dispatch_command(&flip, MonoTime::ZERO));
                }
                let end = shell
                    .run_round(&mut backend, Some(MonoTime::ZERO))
                    .map(|end| end.output.frames.len());
                println!("WINDOW {width}x{height} on {WIDTH}x{HEIGHT}, round {round}: {end:?}");
            }
        }
    }

    #[test]
    fn a_frame_discarded_during_an_overflow_is_drawn_again_whole() {
        let server = Arc::new(Mutex::new(ServerProcess::spawn_with(
            WIDTH,
            HEIGHT,
            1,
            &["--v2"],
        )));
        let sock_path = server.lock().unwrap().sock_path.clone();
        let mut transport =
            HostClientTransport::connect(&sock_path, || MonoTime::ZERO).expect("connect");
        let stepped = Arc::clone(&server);
        transport.set_step_hook(move || {
            stepped.lock().unwrap().step(0);
        });
        let mut backend = DisplayBackend::from_transport(transport, || MonoTime::ZERO, resources())
            .expect("handshake");
        let surface = backend
            .create_surface(SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(WIDTH, HEIGHT).unwrap(),
                format: PixelFormat::Xrgb8888,
            })
            .expect("surface");
        let port = FloodPort {
            server: Arc::clone(&server),
            armed: false,
        };
        let mut client = Client {
            backend,
            shell: Shell::new(Flip::default(), port),
        };
        let screen = || server.lock().unwrap().read_back(0, 0).expect("pixels");
        let whole = vec![DamageRect::new(0, 0, WIDTH, HEIGHT).unwrap()];

        // A first frame is always drawn whole: this is what a whole redraw of
        // the unflipped window looks like.
        assert_eq!(client.run_until_quiet(), std::slice::from_ref(&whole));
        let unflipped = screen();
        client.flip();
        assert_eq!(client.run_until_quiet().len(), 1);
        let flipped = screen();
        assert_ne!(flipped, unflipped);

        // From its first request for a frame on, a surface needs a credit for
        // each frame that answers no key, and this server never gives one.
        client.backend.request_frame(surface).expect("request");
        assert!(client.run_until_quiet().is_empty());

        // The frame that turns the window back is discarded. The server takes
        // one request, the commit, and posts one event, the release of the
        // buffer: the notice of the discarded frame is lost in the overflow.
        client.flip();
        client.shell.port_mut().armed = true;
        assert_eq!(client.round().1.len(), 1);
        assert_eq!(server.lock().unwrap().step(0), (1, 1));
        assert_eq!(screen(), flipped);

        // The client takes events again. Nothing else changes the window.
        assert_eq!(client.run_until_quiet(), [whole]);
        assert_eq!(screen(), unflipped);
        assert_eq!(client.backend.pending_feedback_count(), 0);

        client.backend.shutdown().expect("shutdown");
        drop(client);
        assert!(server.lock().unwrap().stop().success());
    }
}
