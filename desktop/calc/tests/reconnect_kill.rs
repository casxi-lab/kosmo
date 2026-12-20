//! Cross-process server-kill recovery tests covering six interruption moments:
//! 1. Idle after initial frame (`kill_idle_after_initial_frame`)
//! 2. Mid-buffer in-flight / busy (`kill_mid_buffer_in_flight`)
//! 3. Mid-typing with a held key (`kill_mid_typing_held_key`)
//! 4. Mid-running gated calculation job and progress animation (`kill_mid_running_job_and_animation`)
//! 5. During a flapping reconnect handshake (`kill_during_reconnect_handshake_flap`)
//! 6. Consecutive multi-restart (`epoch 1 -> 2 -> 3`) (`kill_consecutive_multi_restart`)
//!
//! Each test drives a real `kosmo-server-headless --v2` child process, terminates
//! it with `SIGKILL`, respawns a fresh server on the same socket path with a
//! strictly newer `--epoch`, and verifies that the calculator survives, delivers
//! zero stale-epoch input events, preserves view model and in-flight job state,
//! and redraws cleanly. Wall-clock recovery elapsed time is logged strictly for
//! reference alongside deterministic virtual-clock recovery time.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use std::collections::{BTreeMap, VecDeque};
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use kosmo_calc::{
    CalcProgressAnimation, Calculator, Jobs, SURFACE_FORMAT, SURFACE_HEIGHT, SURFACE_WIDTH,
    main_surface, resources, run_animated, step_animated_round,
};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::{
    ChannelTransport, ClientError, ClientSession, DamageRectList, HostClientTransport, ObjectId,
    RawDamageRect, ReconnectPolicy, TransportError, ViolationReason,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobBackend, JobClock, JobId, JobLayer, JobRequest, OutcomeKind,
    Report, RequestReport,
};
use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
use kosmo_sdk::kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, PixelBufferMut, Platform, PlatformCaps, PlatformError, PlatformEvent, Presenter,
    ResourceId, ResourceProvider, Stamp, SurfaceId, SurfacePort, SurfaceRequest, WaitEnd,
};
use kosmo_sdk::kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::{ExitReason, Shell};

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_QUERY_SESSION: u8 = 6;

const HID_PAGE_KEYBOARD: u16 = 0x07;
const HID_KEY_2: u16 = 0x001F;
const HID_KEY_6: u16 = 0x0023;
const HID_KEY_9: u16 = 0x0026;
const HID_KEY_ENTER: u16 = 0x0028;
const HID_KEY_EQUAL: u16 = 0x002E;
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
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)));
    let shortest = |dir: PathBuf| -> PathBuf {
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
    let primary = shortest(target_tmp);
    if primary.to_str().is_some_and(|s| s.len() <= 64) {
        return primary;
    }
    let workspace_tmp = repo_root().join("desktop").join("target").join("tmp");
    let _ = std::fs::create_dir_all(&workspace_tmp);
    let secondary = shortest(workspace_tmp);
    if secondary.to_str().is_some_and(|s| s.len() <= 64) {
        return secondary;
    }
    std::env::temp_dir()
}

struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct ServerProcess {
    child: Option<Child>,
    sock_path: String,
    shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerProcess {
    fn alloc_paths() -> (String, String) {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-rk-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-rk-{pid}-{seq}.ctrl"));
        (
            sock.to_str().expect("utf8 sock").to_owned(),
            ctrl.to_str().expect("utf8 ctrl").to_owned(),
        )
    }

    fn spawn(sock_path: String, ctrl_path: String, epoch: u64) -> Self {
        let shell_path = format!("{sock_path}.shell");
        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes"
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
                &SURFACE_WIDTH.to_string(),
                "--height",
                &SURFACE_HEIGHT.to_string(),
                "--epoch",
                &epoch.to_string(),
                "--v2",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");

        // Construct ServerProcess before connecting to the control socket so Drop
        // kills/reaps the child and removes socket paths if connection fails or panics.
        let mut proc = Self {
            child: Some(child),
            sock_path,
            shell_path,
            ctrl_path: ctrl_path.clone(),
            ctrl: None,
        };

        let mut ctrl_stream = None;
        for _ in 0..5_000_000 {
            match UnixStream::connect(&ctrl_path) {
                Ok(s) => {
                    ctrl_stream = Some(s);
                    break;
                }
                Err(_) => {
                    if let Some(child) = proc.child.as_mut()
                        && let Ok(Some(status)) = child.try_wait()
                    {
                        panic!("kosmo-server-headless exited prematurely: {status}");
                    }
                    std::thread::yield_now();
                }
            }
        }
        proc.ctrl = Some(ctrl_stream.expect("connect to headless control socket"));
        proc
    }

    fn ctrl_mut(&mut self) -> &mut UnixStream {
        self.ctrl.as_mut().expect("control socket open")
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
        let reqs = u64::from_le_bytes(rep[1..9].try_into().unwrap());
        let evts = u64::from_le_bytes(rep[9..17].try_into().unwrap());
        (reqs, evts)
    }

    fn step_until_done(&mut self, done: &AtomicBool) {
        while !done.load(Ordering::Acquire) {
            let (reqs, evts) = self.step_now();
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        let _ = self.step_now();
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
            .expect("read advance_time reply");
        assert_eq!(rep[0], 0);
    }

    fn inject_key(&mut self, time_ns: u64, usage_id: u16, pressed: bool) {
        let mut cmd = [0_u8; 19];
        cmd[0] = CMD_INJECT_INPUT;
        cmd[1..5].copy_from_slice(&0_u32.to_le_bytes());
        cmd[5..13].copy_from_slice(&time_ns.to_le_bytes());
        cmd[13] = 0;
        cmd[14..16].copy_from_slice(&HID_PAGE_KEYBOARD.to_le_bytes());
        cmd[16..18].copy_from_slice(&usage_id.to_le_bytes());
        cmd[18] = u8::from(pressed);
        self.ctrl_mut().write_all(&cmd).expect("write key");
        let mut rep = [0_u8; 1];
        self.ctrl_mut().read_exact(&mut rep).expect("read key ack");
        assert_eq!(rep[0], 0);

        let mut end = [0_u8; 14];
        end[0] = CMD_INJECT_INPUT;
        end[1..5].copy_from_slice(&0_u32.to_le_bytes());
        end[5..13].copy_from_slice(&time_ns.to_le_bytes());
        end[13] = 1;
        self.ctrl_mut().write_all(&end).expect("write packet_end");
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read packet_end ack");
        assert_eq!(rep[0], 0);
    }

    fn read_back(&mut self) -> Option<[u8; 32]> {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_READ_BACK;
        self.ctrl_mut().write_all(&cmd).expect("write read_back");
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
        Some(body[16..48].try_into().unwrap())
    }

    fn query_session(&mut self, peer: u64) -> (bool, u32, u32, u32) {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_QUERY_SESSION;
        cmd[1..9].copy_from_slice(&peer.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write query_session");
        let mut rep = [0_u8; 13];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read query_session");
        (
            rep[0] != 0,
            u32::from_le_bytes(rep[1..5].try_into().unwrap()),
            u32::from_le_bytes(rep[5..9].try_into().unwrap()),
            u32::from_le_bytes(rep[9..13].try_into().unwrap()),
        )
    }

    fn kill_now(&mut self) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop(mut self) -> std::process::ExitStatus {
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

fn plan_value(line: &str) -> Plan {
    let fields: Vec<&str> = line.split('\t').collect();
    let v = |i: usize| fields[i].parse::<u64>().unwrap();
    let report = RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(format!("{line}\n").into_bytes()),
        EchoedVersions::new(v(1), v(2), v(3)),
    );
    Plan::new().request(report)
}

/// Thin pass-through test wrapper around production
/// [`DisplayBackend<HostClientTransport>`].
///
/// Every `Platform` operation (including `HostClientTransport`, `ClientSession`,
/// `ReconnectLoop`, `SurfaceLost` emission, client SHM allocation/unmap,
/// `FrameCredit`, and `PresentationFeedback`) executes through the real
/// `DisplayBackend`. `injected` is used strictly to feed synthetic positive-
/// control and stale-epoch `PlatformEvent`s into `Shell::FocusTable`.
struct DisplayBackendDriver {
    backend: DisplayBackend<HostClientTransport>,
    injected: VecDeque<PlatformEvent>,
    present_counts: BTreeMap<SurfaceId, u64>,
    released_counts: BTreeMap<SurfaceId, u64>,
}

impl DisplayBackendDriver {
    fn connect_default(sock_path: &str, clock_ns: Arc<AtomicU64>, policy: ReconnectPolicy) -> Self {
        let owned = sock_path.to_owned();
        let clk_conn = Arc::clone(&clock_ns);
        let clk_wait = Arc::clone(&clock_ns);
        Self::connect_with(
            sock_path,
            clock_ns,
            policy,
            move || {
                let c = Arc::clone(&clk_conn);
                HostClientTransport::connect(&owned, move || {
                    MonoTime::from_nanos(c.load(Ordering::Relaxed))
                })
                .map_err(|_| TransportError::Closed)
            },
            move |delay_ns| {
                clk_wait.fetch_add(delay_ns, Ordering::Relaxed);
            },
        )
    }

    fn connect_with<F, W>(
        sock_path: &str,
        clock_ns: Arc<AtomicU64>,
        policy: ReconnectPolicy,
        connector: F,
        wait: W,
    ) -> Self
    where
        F: FnMut() -> Result<HostClientTransport, TransportError> + Send + 'static,
        W: FnMut(u64) + Send + 'static,
    {
        let clk = Arc::clone(&clock_ns);
        let mut transport = None;
        for _ in 0..5_000_000 {
            let clk_try = Arc::clone(&clk);
            match HostClientTransport::connect(sock_path, move || {
                MonoTime::from_nanos(clk_try.load(Ordering::Relaxed))
            }) {
                Ok(t) => {
                    transport = Some(t);
                    break;
                }
                Err(_) => std::thread::yield_now(),
            }
        }
        let t = transport.expect("connect HostClientTransport");
        let backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
            t,
            clock_ns,
            resources(),
            policy,
            connector,
            wait,
        )
        .expect("DisplayBackend::from_transport_with_virtual_clock_and_reconnect");
        Self {
            backend,
            injected: VecDeque::new(),
            present_counts: BTreeMap::new(),
            released_counts: BTreeMap::new(),
        }
    }

    fn current_epoch(&self) -> Epoch {
        self.backend.current_epoch()
    }

    fn present_count(&self, s: SurfaceId) -> u64 {
        self.present_counts.get(&s).copied().unwrap_or(0)
    }

    fn has_busy_surface(&self, s: SurfaceId) -> bool {
        self.present_count(s) > self.released_counts.get(&s).copied().unwrap_or(0)
    }

    fn push_event(&mut self, ev: PlatformEvent) {
        self.injected.push_back(ev);
    }
}

impl Clock for DisplayBackendDriver {
    fn now(&self) -> MonoTime {
        self.backend.now()
    }
}

impl Capabilities for DisplayBackendDriver {
    fn caps(&self) -> PlatformCaps {
        self.backend.caps()
    }
}

impl ResourceProvider for DisplayBackendDriver {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.backend.resource(id)
    }
}

impl AccessibilitySink for DisplayBackendDriver {
    fn update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError> {
        self.backend.update(surface, update)
    }
}

impl ClipboardPort for DisplayBackendDriver {
    fn set_clipboard(
        &mut self,
        surface: SurfaceId,
        snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        self.backend.set_clipboard(surface, snapshot)
    }

    fn get_clipboard(
        &mut self,
        surface: SurfaceId,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        self.backend.get_clipboard(surface, wanted_type)
    }
}

impl kosmo_calc::ClipboardOfferSource for DisplayBackendDriver {
    fn clipboard_offer_types(&self) -> &[String] {
        self.backend.clipboard_offer_types()
    }
}

impl SurfacePort for DisplayBackendDriver {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        self.backend.create_surface(req)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.backend.destroy_surface(s)
    }
}

impl Presenter for DisplayBackendDriver {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        self.backend.buffer(s)
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        self.backend.present(s, damage)?;
        *self.present_counts.entry(s).or_default() += 1;
        Ok(())
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        self.backend.request_frame(s)
    }
}

impl EventSource for DisplayBackendDriver {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        if !self.injected.is_empty() {
            while let Some(ev) = self.injected.pop_front() {
                out.push(ev);
            }
            return Ok(WaitEnd::Events);
        }
        let start_len = out.len();
        let end = self.backend.wait(deadline, out)?;
        for ev in &out[start_len..] {
            if let PlatformEvent::Released { surface } = *ev {
                *self.released_counts.entry(surface).or_default() += 1;
            }
        }
        Ok(end)
    }
}

impl Platform for DisplayBackendDriver {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.backend.shutdown()
    }
}

fn drive_until_released(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut DisplayBackendDriver,
    surface: SurfaceId,
    progress: &mut CalcProgressAnimation,
) {
    let start_presents = platform.present_count(surface);
    while !(platform.present_count(surface) > start_presents
        && !platform.has_busy_surface(surface)
        && shell.size(surface).is_some())
    {
        let dl = shell.next_deadline();
        let _ = step_animated_round(shell, platform, surface, dl, progress).unwrap();
    }
}

fn rebuild_after_surface_lost(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut DisplayBackendDriver,
    old_surface: SurfaceId,
    expected_epoch: Epoch,
    progress: &mut CalcProgressAnimation,
) -> (SurfaceId, Vec<String>) {
    // Waiting on the killed connection invokes DisplayBackend::reconnect()
    // automatically, drops old client SHM mappings, and delivers SurfaceLost.
    let lost_end = shell.run_round(platform, None).unwrap();
    assert_eq!(
        lost_end.lost_surfaces,
        vec![(old_surface, expected_epoch)],
        "DisplayBackend reconnect must deliver SurfaceLost({old_surface:?}, {expected_epoch:?})"
    );
    assert_eq!(platform.current_epoch(), expected_epoch);
    assert_eq!(
        platform.backend.live_surface_count(),
        0,
        "prior-epoch surface slots must be cleared on reconnect"
    );
    assert_eq!(
        platform.backend.live_buffer_count(),
        0,
        "new epoch session starts with zero client SHM buffers (old session dropped on reconnect)"
    );
    assert_eq!(platform.backend.retired_buffer_count(), 0);
    let lost_record = lost_end.output.record.lines().to_vec();

    // Destroying the lost surface cleans up locally with zero wire frames on the new epoch.
    let msgs_before = platform.backend.session().transport().messages_sent();
    platform.destroy_surface(old_surface).unwrap();
    assert_eq!(
        platform.backend.session().transport().messages_sent(),
        msgs_before,
        "destroying a lost surface must emit zero wire frames on the new epoch"
    );
    assert_eq!(
        platform.destroy_surface(old_surface),
        Err(PlatformError::StaleHandle)
    );

    let new_surface = platform
        .create_surface(main_surface().unwrap())
        .expect("recreate main surface");
    assert_eq!(platform.backend.live_surface_count(), 1);
    assert_eq!(platform.backend.live_buffer_count(), 1);
    drive_until_released(shell, platform, new_surface, progress);
    (new_surface, lost_record)
}

fn stale_key(ch: char, action: KeyAction) -> KeyEvent {
    KeyEvent {
        usage: HidUsage::new(HID_PAGE_KEYBOARD, HID_KEY_2),
        action,
        meaning: KeyMeaning::Char(ch),
        mods: ModSet::EMPTY,
        time: MonoTime::from_nanos(999),
        synthetic: false,
    }
}

fn calc_input(calc: &Calculator<ControllableBackend>) -> String {
    let rec = calc.record();
    let line = rec.get(1).map_or("", String::as_str);
    let after_prefix = line.strip_prefix("input ").unwrap_or(line);
    match after_prefix.rsplit_once(" cursor ") {
        Some((val, _)) => val.to_owned(),
        None => after_prefix.to_owned(),
    }
}

/// Verifies at the wire-to-`DisplayBackend` layer that stale-epoch
/// `Keyboard.Enter` and `Keyboard.Leave` frames are dropped before reaching
/// `PlatformEvent::FocusIn` / `PlatformEvent::FocusOut`, while a trailing
/// `current_epoch` `Keyboard.Enter` arrives cleanly.
fn verify_wire_stale_epoch_enter_and_leave_dropped(stale_epoch: Epoch, current_epoch: Epoch) {
    let (mut transport, mut server_end) = ChannelTransport::new_pair(|| MonoTime::from_nanos(100));
    let epoch_val = current_epoch.get();
    transport.set_step_hook(move |srv| {
        let mut req_buf = [0_u8; 4096];
        while let Some((n, _mem)) = srv.take_call(&mut req_buf) {
            assert!(n >= 8);
            let obj = u32::from_le_bytes([req_buf[0], req_buf[1], req_buf[2], req_buf[3]]);
            let opcode = u16::from_le_bytes([req_buf[4], req_buf[5]]);
            if obj == 1 && opcode == 0 {
                // Session.Hello -> v2 Welcome(epoch = current_epoch, Buffer/Surface/AppView/Seat/Keyboard).
                let mut w = Vec::with_capacity(76);
                w.extend_from_slice(&1_u32.to_le_bytes()); // ObjectId::SESSION
                w.extend_from_slice(&0_u16.to_le_bytes()); // session_evt::WELCOME
                w.extend_from_slice(&76_u16.to_le_bytes());
                w.extend_from_slice(&epoch_val.to_le_bytes());
                w.extend_from_slice(&0x1E_u32.to_le_bytes()); // FormatSet::ALL
                w.extend_from_slice(&SURFACE_WIDTH.to_le_bytes());
                w.extend_from_slice(&SURFACE_HEIGHT.to_le_bytes());
                w.extend_from_slice(&2_u32.to_le_bytes()); // session_version = 2
                w.extend_from_slice(&5_u32.to_le_bytes()); // 5 interface offers
                for (iface, ver) in [
                    (2_u32, 1_u32),
                    (3_u32, 2_u32),
                    (4_u32, 1_u32),
                    (5_u32, 1_u32),
                    (6_u32, 1_u32),
                ] {
                    w.extend_from_slice(&iface.to_le_bytes());
                    w.extend_from_slice(&ver.to_le_bytes());
                }
                assert_eq!(w.len(), 76);
                let _ = srv.reply(&w);
            } else {
                let mut r = Vec::with_capacity(16);
                r.extend_from_slice(&1_u32.to_le_bytes());
                r.extend_from_slice(&1_u16.to_le_bytes()); // session_evt::REPLY
                r.extend_from_slice(&16_u16.to_le_bytes());
                r.extend_from_slice(&0_u32.to_le_bytes()); // ReplyStatus::Ok
                r.extend_from_slice(&0_u32.to_le_bytes());
                let _ = srv.reply(&r);
            }
        }
        while srv.take_queued(&mut req_buf).is_some() {}
    });

    let mut backend =
        DisplayBackend::from_transport(transport, || MonoTime::from_nanos(100), BTreeMap::new())
            .expect("wire check DisplayBackend");
    let surf = backend
        .create_surface(main_surface().unwrap())
        .expect("create surface for wire check");
    // Seat(2), Keyboard(3), Buffer(4), Surface(5), AppView(6).
    let encode_focus = |opcode: u16, epoch: Epoch, fg: u64| -> [u8; 28] {
        let mut frame = [0_u8; 28];
        frame[0..4].copy_from_slice(&3_u32.to_le_bytes()); // Keyboard = ObjectId(3)
        frame[4..6].copy_from_slice(&opcode.to_le_bytes());
        frame[6..8].copy_from_slice(&28_u16.to_le_bytes());
        frame[8..12].copy_from_slice(&5_u32.to_le_bytes()); // Surface = ObjectId(5)
        frame[12..20].copy_from_slice(&epoch.get().to_le_bytes());
        frame[20..28].copy_from_slice(&fg.to_le_bytes());
        frame
    };
    server_end
        .post(&encode_focus(0, stale_epoch, 1))
        .expect("post stale Keyboard.Enter");
    server_end
        .post(&encode_focus(1, stale_epoch, 1))
        .expect("post stale Keyboard.Leave");
    server_end
        .post(&encode_focus(0, current_epoch, 2))
        .expect("post current Keyboard.Enter");

    let mut evs = Vec::new();
    assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Events));
    assert_eq!(
        evs,
        vec![PlatformEvent::FocusIn {
            surface: surf,
            stamp: Stamp::new(current_epoch, FocusGen::new(2)),
        }],
        "stale-epoch Keyboard.Enter and Keyboard.Leave must be dropped before DisplayBackend delivers FocusIn"
    );
}

/// Verifies stale-epoch input suppression at both layers:
/// 1. Wire-to-`DisplayBackend` layer (`ClientSession`): stale-epoch
///    `Keyboard.Enter` and `Keyboard.Leave` are dropped before `FocusIn`/`FocusOut`.
/// 2. Production `Shell::FocusTable`: positive control confirms focus at
///    `current_epoch`, then stale-epoch `Key` and `FocusOut` events are dropped
///    with `Dropped::Epoch` and produce `0` changes to the calculator or running job.
///
/// Returns the measured count of stale-epoch deliveries observed (`0` on pass).
fn verify_zero_stale_epoch_delivery(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut DisplayBackendDriver,
    surface: SurfaceId,
    stale_epoch: Epoch,
    progress: &mut CalcProgressAnimation,
) -> usize {
    let line_before = calc_input(shell.app());
    let job_before = shell.app().has_running_job();
    let current_epoch = platform.current_epoch();
    assert!(
        current_epoch.get() > stale_epoch.get(),
        "current epoch {current_epoch:?} must exceed stale epoch {stale_epoch:?}"
    );
    verify_wire_stale_epoch_enter_and_leave_dropped(stale_epoch, current_epoch);

    // Positive control: confirm Shell::FocusTable genuinely holds focus at current_epoch
    // using a non-destructive NamedKey::RIGHT press+release (leaves line & jobs untouched).
    let current_stamp = Stamp::new(current_epoch, FocusGen::new(1));
    for action in [KeyAction::Press, KeyAction::Release] {
        platform.push_event(PlatformEvent::Key {
            surface,
            stamp: current_stamp,
            event: KeyEvent {
                usage: HidUsage::new(HID_PAGE_KEYBOARD, 0x4F),
                action,
                meaning: KeyMeaning::Named(NamedKey::RIGHT),
                mods: ModSet::EMPTY,
                time: MonoTime::from_nanos(998),
                synthetic: false,
            },
        });
    }
    let pos_end = step_animated_round(shell, platform, surface, None, progress).unwrap();
    let pos_delivered = pos_end
        .output
        .record
        .lines()
        .iter()
        .filter(|l| l.starts_with("key ") && !l.contains(" dropped "))
        .count();
    assert!(
        pos_delivered >= 1,
        "positive control failed: surface must hold focus at current {current_epoch:?}, record={:?}",
        pos_end.output.record.lines()
    );
    assert_eq!(calc_input(shell.app()), line_before);
    assert_eq!(shell.app().has_running_job(), job_before);

    // Production Shell::FocusTable independently drops stale-epoch Key and FocusOut stamps
    // with Dropped::Epoch while focused at current_epoch.
    let stale_stamp = Stamp::new(stale_epoch, FocusGen::new(1));
    platform.push_event(PlatformEvent::Key {
        surface,
        stamp: stale_stamp,
        event: stale_key('7', KeyAction::Press),
    });
    platform.push_event(PlatformEvent::Key {
        surface,
        stamp: stale_stamp,
        event: KeyEvent {
            usage: HidUsage::new(HID_PAGE_KEYBOARD, 0x29),
            action: KeyAction::Press,
            meaning: KeyMeaning::Named(NamedKey::CANCEL),
            mods: ModSet::EMPTY,
            time: MonoTime::from_nanos(1000),
            synthetic: false,
        },
    });
    platform.push_event(PlatformEvent::FocusOut {
        surface,
        stamp: stale_stamp,
    });
    let stale_end = step_animated_round(shell, platform, surface, None, progress).unwrap();
    let delivered_stale = stale_end
        .output
        .record
        .lines()
        .iter()
        .filter(|l| l.starts_with("key ") && !l.contains(" dropped "))
        .count();
    let dropped_epoch = stale_end
        .output
        .record
        .lines()
        .iter()
        .filter(|l| l.starts_with("key ") && l.ends_with(" dropped epoch"))
        .count();
    assert_eq!(
        dropped_epoch,
        2,
        "both stale-epoch keys must record Dropped::Epoch: {:?}",
        stale_end.output.record.lines()
    );
    assert_eq!(
        delivered_stale, 0,
        "stale epoch {stale_epoch:?} keys must deliver 0 events"
    );
    assert_eq!(
        calc_input(shell.app()),
        line_before,
        "stale epoch {stale_epoch:?} input must deliver 0 changes"
    );
    assert_eq!(
        shell.app().has_running_job(),
        job_before,
        "stale epoch {stale_epoch:?} cancel key must not affect running job"
    );
    delivered_stale
}

/// Injects a raw wire `Buffer.Released` frame addressed to `old_buf_obj` onto a
/// fresh epoch-2 `ClientSession` whose own `buf2` is committed and in-flight
/// busy, proving the unknown ID triggers `ClientError::Decode`, closes the
/// violated session, and NEVER unlocks `buf2`.
fn verify_raw_wire_old_buffer_released_rejected(old_buf_obj: ObjectId, min_next_id: u32) {
    let (mut transport, mut server_end) = ChannelTransport::new_pair(|| MonoTime::from_nanos(100));
    transport.set_step_hook(|srv| {
        let mut req_buf = [0_u8; 4096];
        while let Some((n, _mem)) = srv.take_call(&mut req_buf) {
            assert!(n >= 8);
            let obj = u32::from_le_bytes([req_buf[0], req_buf[1], req_buf[2], req_buf[3]]);
            let opcode = u16::from_le_bytes([req_buf[4], req_buf[5]]);
            if obj == 1 && opcode == 0 {
                // Session.Hello -> v2 Welcome(epoch = 2, formats = 0x03, 800x480, Buffer/Surface/AppView).
                let mut w = Vec::with_capacity(60);
                w.extend_from_slice(&1_u32.to_le_bytes()); // ObjectId::SESSION
                w.extend_from_slice(&0_u16.to_le_bytes()); // session_evt::WELCOME
                w.extend_from_slice(&60_u16.to_le_bytes());
                w.extend_from_slice(&2_u64.to_le_bytes()); // epoch = 2
                w.extend_from_slice(&0x1E_u32.to_le_bytes()); // FormatSet::ALL (bits 1..=4)
                w.extend_from_slice(&SURFACE_WIDTH.to_le_bytes());
                w.extend_from_slice(&SURFACE_HEIGHT.to_le_bytes());
                w.extend_from_slice(&2_u32.to_le_bytes()); // session_version = 2
                w.extend_from_slice(&3_u32.to_le_bytes()); // 3 interface offers
                for (iface, ver) in [(2_u32, 1_u32), (3_u32, 2_u32), (4_u32, 1_u32)] {
                    w.extend_from_slice(&iface.to_le_bytes());
                    w.extend_from_slice(&ver.to_le_bytes());
                }
                assert_eq!(w.len(), 60);
                let _ = srv.reply(&w);
            } else {
                // Session.Reply(Ok, 0).
                let mut r = Vec::with_capacity(16);
                r.extend_from_slice(&1_u32.to_le_bytes());
                r.extend_from_slice(&1_u16.to_le_bytes()); // session_evt::REPLY
                r.extend_from_slice(&16_u16.to_le_bytes());
                r.extend_from_slice(&0_u32.to_le_bytes()); // ReplyStatus::Ok
                r.extend_from_slice(&0_u32.to_le_bytes()); // detail = 0
                let _ = srv.reply(&r);
            }
        }
        while srv.take_queued(&mut req_buf).is_some() {}
    });

    let mut s2 =
        ClientSession::connect_with_next_id(transport, 2, min_next_id, Some(Epoch::new(1)), None)
            .expect("raw epoch-2 ClientSession connect");
    let desc = BufferDesc::new(8, 8, 32, SURFACE_FORMAT).unwrap();
    let buf2 = s2.create_buffer(desc, None).unwrap();
    assert!(buf2.get() > old_buf_obj.get());
    let surf2 = s2.create_surface(None).unwrap();
    let _view2 = s2.create_app_view(surf2, None).unwrap();
    let mut dmg = DamageRectList::new();
    let _ = dmg.push(RawDamageRect::new(0, 0, 8, 8));
    let _ = s2.commit_v2(surf2, buf2, dmg, 1).unwrap();
    assert!(
        s2.is_buffer_busy(buf2),
        "epoch-2 buffer must start in-flight Busy"
    );

    // Raw 16-byte Event::BufferReleased { commit_seq: 1 } addressed to old epoch-1 buffer ID.
    let mut stale_release = [0_u8; 16];
    stale_release[0..4].copy_from_slice(&old_buf_obj.get().to_le_bytes());
    stale_release[4..6].copy_from_slice(&0_u16.to_le_bytes()); // buffer_evt::RELEASED
    stale_release[6..8].copy_from_slice(&16_u16.to_le_bytes());
    stale_release[8..16].copy_from_slice(&1_u64.to_le_bytes());
    server_end.post(&stale_release).unwrap();

    assert_eq!(
        s2.drain_events(),
        Err(ClientError::Decode(ViolationReason::UnknownObject)),
        "raw wire Buffer.Released targeting old-epoch buffer ID must fail decode with UnknownObject"
    );
    assert!(
        s2.is_closed(),
        "decode violation from unknown old-epoch Buffer.Released must close session"
    );
    assert!(
        s2.is_buffer_busy(buf2),
        "old epoch-1 raw wire Buffer.Released must never unlock epoch-2 buffer"
    );
}

fn make_calc_shell(
    plans: Vec<Plan>,
) -> (
    Shell<Calculator<ControllableBackend>>,
    CalcProgressAnimation,
) {
    let mut jb = ControllableBackend::new();
    for (idx, plan) in plans.into_iter().enumerate() {
        jb.plan(idx, plan);
    }
    let layer = JobLayer::new(jb, Box::new(NoTimeLimits));
    let jobs = Jobs::new(layer).expect("Jobs::new");
    let shell = Shell::new(Calculator::new(jobs.session()), jobs);
    (shell, CalcProgressAnimation::new())
}

#[test]
fn kill_idle_after_initial_frame() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let (mut shell, mut progress, mut platform, surf1, pre_sha) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb_done, rx_rb_done) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let mut platform =
                DisplayBackendDriver::connect_default(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(Vec::new());
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);
            let _ = rx_rb_done.recv();
            (shell, progress, platform, surf)
        });
        srv1.step_until_done(&ready);
        let sha = srv1.read_back().expect("pre-kill scanout");
        let _ = tx_rb_done.send(());
        let (shell, progress, platform, surf) = h.join().unwrap();
        (shell, progress, platform, surf, sha)
    });

    // SIGKILL server 1 while client is idle after initial released frame.
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn(sock_path, ctrl_path, 2);

    let (post_sha, virt_ns, old_epoch_deliveries) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let virt_before = clk.load(Ordering::Relaxed);
            let (surf2, _) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf1,
                Epoch::new(2),
                &mut progress,
            );
            assert_eq!(platform.backend.reconnect_count(), 1);
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            ready_f.store(true, Ordering::Release);
            let _ = rx_done.recv();
            (virt_elapsed, deliveries)
        });
        srv2.step_until_done(&ready);
        let sha = srv2.read_back().expect("post-kill scanout");
        let _ = tx_done.send(());
        let (virt, deliveries) = h.join().unwrap();
        (sha, virt, deliveries)
    });

    let wall_us = wall_start.elapsed().as_micros();
    assert_eq!(
        post_sha, pre_sha,
        "rebuilt frame after idle kill must match pre-kill pixel digest"
    );
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=idle_after_initial_frame virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
    assert!(srv2.stop().success());
}

#[test]
fn kill_mid_buffer_in_flight() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let (mut shell, mut progress, mut platform, surf1, old_buf_obj, old_next_id) =
        std::thread::scope(|scope| {
            let busy_ready = Arc::new(AtomicBool::new(false));
            let busy_ready_f = Arc::clone(&busy_ready);
            let sock = sock_path.clone();
            let clk = Arc::clone(&clock);
            let h = scope.spawn(move || {
                let _busy_guard = SetOnDrop(Arc::clone(&busy_ready_f));
                let mut platform = DisplayBackendDriver::connect_default(
                    &sock,
                    clk,
                    ReconnectPolicy::host_default(),
                );
                let (mut shell, mut progress) = make_calc_shell(Vec::new());
                let surf = platform.create_surface(main_surface().unwrap()).unwrap();
                drive_until_released(&mut shell, &mut platform, surf, &mut progress);
                // DisplayBackend allocates Seat(2), Keyboard(3), Buffer(4) on epoch 1.
                let old_buf = ObjectId::new(4).unwrap();
                assert!(
                    platform.backend.session().buffer_desc(old_buf).is_some(),
                    "ObjectId(4) must be epoch-1 live SHM buffer"
                );

                // Drive one commit so DisplayBackend marks surface in_flight=true (Busy)
                // before any Buffer.Released is consumed, then signal SIGKILL immediately.
                platform.push_event(PlatformEvent::Key {
                    surface: surf,
                    stamp: Stamp::new(Epoch::new(1), FocusGen::new(1)),
                    event: KeyEvent {
                        usage: HidUsage::new(HID_PAGE_KEYBOARD, HID_KEY_2),
                        action: KeyAction::Press,
                        meaning: KeyMeaning::Char('2'),
                        mods: ModSet::EMPTY,
                        time: MonoTime::from_nanos(2_000),
                        synthetic: false,
                    },
                });
                let _ = step_animated_round(&mut shell, &mut platform, surf, None, &mut progress)
                    .unwrap();
                assert!(
                    platform.has_busy_surface(surf),
                    "surface must be in-flight Busy at SIGKILL"
                );
                assert!(
                    matches!(platform.buffer(surf), Err(PlatformError::Busy)),
                    "production DisplayBackend::buffer must report Busy while in flight"
                );
                let next_id = platform.backend.session().next_id();
                busy_ready_f.store(true, Ordering::Release);
                (shell, progress, platform, surf, old_buf, next_id)
            });
            srv1.step_until_done(&busy_ready);
            h.join().unwrap()
        });

    // SIGKILL server 1 while DisplayBackend holds SHM buffer in_flight=true (Busy).
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn(sock_path, ctrl_path, 2);

    let (virt_ns, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let virt_before = clk.load(Ordering::Relaxed);
            let (surf2, _) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf1,
                Epoch::new(2),
                &mut progress,
            );
            assert_eq!(platform.backend.reconnect_count(), 1);
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            assert!(
                !platform.has_busy_surface(surf2),
                "rebuilt epoch-2 surface must release cleanly without Busy stall"
            );
            assert!(
                platform.buffer(surf2).is_ok(),
                "rebuilt epoch-2 buffer must be writable (not stuck Busy)"
            );
            assert_eq!(calc_input(shell.app()), "2");
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );

            // Commit a follow-up edit ('+') on epoch 2 and confirm clean release.
            platform.push_event(PlatformEvent::Key {
                surface: surf2,
                stamp: Stamp::new(Epoch::new(2), FocusGen::new(1)),
                event: KeyEvent {
                    usage: HidUsage::new(HID_PAGE_KEYBOARD, HID_KEY_EQUAL),
                    action: KeyAction::Press,
                    meaning: KeyMeaning::Char('+'),
                    mods: ModSet::EMPTY,
                    time: MonoTime::from_nanos(3_000),
                    synthetic: false,
                },
            });
            drive_until_released(&mut shell, &mut platform, surf2, &mut progress);
            assert_eq!(calc_input(shell.app()), "2+\u{25a1}");
            assert!(!platform.has_busy_surface(surf2));
            ready_f.store(true, Ordering::Release);
            let _ = rx_done.recv();
            (virt_elapsed, deliveries)
        });
        srv2.step_until_done(&ready);
        let sha = srv2.read_back().expect("post-reconnect scanout");
        let _ = tx_done.send(());
        let (virt, deliveries) = h.join().unwrap();
        (virt, deliveries, sha)
    });

    // Verify raw-wire old epoch-1 Buffer.Released targeting old_buf_obj on a fresh
    // epoch-2 ClientSession fails with Decode(UnknownObject), closes, and never unlocks buf2.
    verify_raw_wire_old_buffer_released_rejected(old_buf_obj, old_next_id);

    let wall_us = wall_start.elapsed().as_micros();
    assert_ne!(post_sha, [0_u8; 32]);
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=mid_buffer_in_flight virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
    assert!(srv2.stop().success());
}

#[test]
fn kill_mid_typing_held_key() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let (mut shell, mut progress, mut platform, surf1) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_keys_sent, rx_keys_sent) = std::sync::mpsc::channel::<()>();
        let keys_drained = Arc::new(AtomicBool::new(false));
        let keys_drained_f = Arc::clone(&keys_drained);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let _keys_guard = SetOnDrop(Arc::clone(&keys_drained_f));
            let mut platform =
                DisplayBackendDriver::connect_default(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(Vec::new());
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);

            rx_keys_sent.recv().unwrap();
            while calc_input(shell.app()) != "2+69" {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf, dl, &mut progress)
                    .unwrap();
            }
            assert_eq!(calc_input(shell.app()), "2+69");
            keys_drained_f.store(true, Ordering::Release);
            (shell, progress, platform, surf)
        });

        srv1.step_until_done(&ready);
        // Type '2', '+', '6', then Press '9' WITHOUT Release (key held at SIGKILL!).
        srv1.advance_time(2_000_000);
        srv1.inject_key(2_000_000, HID_KEY_2, true);
        srv1.advance_time(3_000_000);
        srv1.inject_key(3_000_000, HID_KEY_2, false);
        srv1.advance_time(4_000_000);
        srv1.inject_key(4_000_000, HID_KEY_LEFT_SHIFT, true);
        srv1.advance_time(5_000_000);
        srv1.inject_key(5_000_000, HID_KEY_EQUAL, true);
        srv1.advance_time(6_000_000);
        srv1.inject_key(6_000_000, HID_KEY_EQUAL, false);
        srv1.advance_time(7_000_000);
        srv1.inject_key(7_000_000, HID_KEY_LEFT_SHIFT, false);
        srv1.advance_time(8_000_000);
        srv1.inject_key(8_000_000, HID_KEY_6, true);
        srv1.advance_time(9_000_000);
        srv1.inject_key(9_000_000, HID_KEY_6, false);
        srv1.advance_time(10_000_000);
        srv1.inject_key(10_000_000, HID_KEY_9, true); // Held! No Release!
        let _ = srv1.step_now();
        let _ = tx_keys_sent.send(());
        srv1.step_until_done(&keys_drained);
        h.join().unwrap()
    });

    // SIGKILL server 1 while key '9' is held in FocusTable.
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn(sock_path, ctrl_path, 2);

    let (virt_ns, old_epoch_deliveries) = std::thread::scope(|scope| {
        let rebuilt = Arc::new(AtomicBool::new(false));
        let rebuilt_f = Arc::clone(&rebuilt);
        let (tx_epoch2_typed, rx_epoch2_typed) = std::sync::mpsc::channel::<()>();
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _rebuilt_guard = SetOnDrop(Arc::clone(&rebuilt_f));
            let _done_guard = SetOnDrop(Arc::clone(&done_f));
            let virt_before = clk.load(Ordering::Relaxed);
            let (surf2, lost_record) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf1,
                Epoch::new(2),
                &mut progress,
            );
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            // Explicitly assert SurfaceLost synthetically released held key '9' (0x07:0x26).
            let expected_release = format!(
                "synthetic-release surface {} usage {:x}:{:x}",
                surf1.get(),
                HID_PAGE_KEYBOARD,
                HID_KEY_9
            );
            assert!(
                lost_record.iter().any(|l| l == &expected_release),
                "SurfaceLost must synthetically release held key '9' ({expected_release}): {lost_record:?}"
            );
            // EditBuffer intact and stale epoch-1 Release/Press dropped with 0 effect.
            assert_eq!(calc_input(shell.app()), "2+69");
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            rebuilt_f.store(true, Ordering::Release);

            // Resume typing '2' on epoch 2 -> EditBuffer becomes "2+692" cleanly without stuck key.
            rx_epoch2_typed.recv().unwrap();
            while calc_input(shell.app()) != "2+692" {
                let dl = shell.next_deadline();
                let _ =
                    step_animated_round(&mut shell, &mut platform, surf2, dl, &mut progress)
                        .unwrap();
            }
            assert_eq!(calc_input(shell.app()), "2+692");
            done_f.store(true, Ordering::Release);
            (virt_elapsed, deliveries)
        });

        srv2.step_until_done(&rebuilt);
        srv2.advance_time(20_000_000);
        srv2.inject_key(20_000_000, HID_KEY_2, true);
        srv2.advance_time(21_000_000);
        srv2.inject_key(21_000_000, HID_KEY_2, false);
        let _ = srv2.step_now();
        let _ = tx_epoch2_typed.send(());
        srv2.step_until_done(&done);
        h.join().unwrap()
    });

    let wall_us = wall_start.elapsed().as_micros();
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=mid_typing_held_key virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
    assert!(srv2.stop().success());
}

#[test]
fn kill_mid_running_job_and_animation() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let gated_plan = plan_value("value\t3\t0\t0\t8").gate(Gate::Between(0), Release::Manual);

    let (mut shell, mut progress, mut platform, surf1) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_submit, rx_submit) = std::sync::mpsc::channel::<()>();
        let job_running = Arc::new(AtomicBool::new(false));
        let job_running_f = Arc::clone(&job_running);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let _job_guard = SetOnDrop(Arc::clone(&job_running_f));
            let mut platform =
                DisplayBackendDriver::connect_default(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(vec![gated_plan]);
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);

            rx_submit.recv().unwrap();
            while !(shell.app().has_running_job() && progress.active_id().is_some()) {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf, dl, &mut progress)
                    .unwrap();
            }
            assert!(
                shell.app().has_running_job(),
                "gated job must be running on epoch 1"
            );
            assert!(
                progress.active_id().is_some(),
                "progress animation must be active on epoch 1"
            );
            job_running_f.store(true, Ordering::Release);
            (shell, progress, platform, surf)
        });

        srv1.step_until_done(&ready);
        // Type "2+6" + Enter to start the gated job.
        srv1.advance_time(2_000_000);
        srv1.inject_key(2_000_000, HID_KEY_2, true);
        srv1.advance_time(3_000_000);
        srv1.inject_key(3_000_000, HID_KEY_2, false);
        srv1.advance_time(4_000_000);
        srv1.inject_key(4_000_000, HID_KEY_LEFT_SHIFT, true);
        srv1.advance_time(5_000_000);
        srv1.inject_key(5_000_000, HID_KEY_EQUAL, true);
        srv1.advance_time(6_000_000);
        srv1.inject_key(6_000_000, HID_KEY_EQUAL, false);
        srv1.advance_time(7_000_000);
        srv1.inject_key(7_000_000, HID_KEY_LEFT_SHIFT, false);
        srv1.advance_time(8_000_000);
        srv1.inject_key(8_000_000, HID_KEY_6, true);
        srv1.advance_time(9_000_000);
        srv1.inject_key(9_000_000, HID_KEY_6, false);
        srv1.advance_time(10_000_000);
        srv1.inject_key(10_000_000, HID_KEY_ENTER, true);
        srv1.advance_time(11_000_000);
        srv1.inject_key(11_000_000, HID_KEY_ENTER, false);
        let _ = srv1.step_now();
        let _ = tx_submit.send(());
        srv1.step_until_done(&job_running);
        h.join().unwrap()
    });

    // SIGKILL server 1 mid-job and mid-animation!
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);

    let (virt_ns, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        // Keep `srv2` owned inside the scope so any panic in the main thread
        // drops `srv2` (killing the child) and closes `tx_vsync_done` BEFORE
        // `scope` joins `h`, preventing any hang on failure.
        let mut srv2 = ServerProcess::spawn(sock_path, ctrl_path, 2);
        let rebuilt = Arc::new(AtomicBool::new(false));
        let rebuilt_f = Arc::clone(&rebuilt);
        let (tx_vsync_done, rx_vsync_done) = std::sync::mpsc::channel::<()>();
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _rebuilt_guard = SetOnDrop(Arc::clone(&rebuilt_f));
            let _done_guard = SetOnDrop(Arc::clone(&done_f));
            let virt_before = clk.load(Ordering::Relaxed);
            // Job survives across SIGKILL; DisplayBackend auto-reconnects, SurfaceLost
            // clears old animation & rebuild re-syncs it onto surf2.
            assert!(shell.app().has_running_job());
            let (surf2, _) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf1,
                Epoch::new(2),
                &mut progress,
            );
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            assert!(
                shell.app().has_running_job(),
                "job must still be running after reconnect"
            );
            assert!(
                progress.active_id().is_some(),
                "CalcProgressAnimation must re-sync onto rebuilt surface"
            );
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            assert!(shell.app().has_running_job());
            rebuilt_f.store(true, Ordering::Release);
            if rx_vsync_done.recv().is_err() {
                panic!("main thread exited before vsync barrier");
            }

            // Release the gated job and consume the server-routed non-destructive
            // RIGHT key so the completed result commit carries a valid input trace
            // and is genuinely Presented (not zero-credit Discarded) on epoch 2.
            let presents_before_release = platform.present_count(surf2);
            shell
                .port_mut()
                .layer_mut()
                .controllable()
                .release(0, Gate::Between(0));
            let _ =
                step_animated_round(&mut shell, &mut platform, surf2, None, &mut progress).unwrap();
            assert!(!shell.app().has_running_job(), "job must finish on epoch 2");
            while !(platform.present_count(surf2) > presents_before_release
                && !platform.has_busy_surface(surf2))
            {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf2, dl, &mut progress)
                    .unwrap();
            }
            assert_eq!(
                progress.active_id(),
                None,
                "progress animation cancels once idle"
            );
            assert!(
                shell.app().record().iter().any(|l| l.contains('8')),
                "rendered calculator record must hold completed result '8': {:?}",
                shell.app().record()
            );
            done_f.store(true, Ordering::Release);
            let _ = rx_rb.recv();
            (virt_elapsed, deliveries)
        });

        srv2.step_until_done(&rebuilt);
        let rebuilt_sha = srv2.read_back().expect("epoch 2 mid-job scanout");
        // Inject a non-destructive server-routed key (RIGHT at end of line) so
        // the completed result commit carries a valid input trace on epoch 2.
        srv2.advance_time(20_000_000);
        srv2.inject_key(20_000_000, 0x4F, true);
        srv2.advance_time(21_000_000);
        srv2.inject_key(21_000_000, 0x4F, false);
        let _ = srv2.step_now();
        let _ = tx_vsync_done.send(());
        srv2.step_until_done(&done);
        let sha = srv2.read_back().expect("epoch 2 result scanout");
        assert_ne!(
            sha, rebuilt_sha,
            "completed result '8' frame must be Presented on epoch 2 (distinct from mid-job scanout)"
        );
        let _ = tx_rb.send(());
        let (virt, deliveries) = h.join().unwrap();
        assert!(srv2.stop().success());
        (virt, deliveries, sha)
    });

    let wall_us = wall_start.elapsed().as_micros();
    assert_ne!(post_sha, [0_u8; 32]);
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=mid_running_job_and_animation virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
}

#[test]
fn kill_during_reconnect_handshake_flap() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));
    let policy = ReconnectPolicy {
        initial_backoff_ns: 10_000_000,
        max_backoff_ns: 40_000_000,
        max_attempts: 4,
        max_restarts: 2,
        handshake_timeout_ns: None,
    };

    let (tx_srv3_up, rx_srv3_up) = std::sync::mpsc::channel::<()>();
    let rx_srv3_up = Arc::new(Mutex::new(rx_srv3_up));
    let recorded_delays = Arc::new(Mutex::new(Vec::<u64>::new()));
    let attempt_count = Arc::new(AtomicU64::new(0));

    let (mut shell, mut progress, mut platform, surf1, pre_sha) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let rx_srv3 = Arc::clone(&rx_srv3_up);
        let delays_rec = Arc::clone(&recorded_delays);
        let attempts_rec = Arc::clone(&attempt_count);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let sock_rc = sock.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_w = Arc::clone(&clk);
            let mut platform = DisplayBackendDriver::connect_with(
                &sock,
                clk,
                policy,
                move || {
                    let idx = attempts_rec.fetch_add(1, Ordering::Relaxed);
                    if idx == 1 && rx_srv3.lock().unwrap().recv().is_err() {
                        return Err(TransportError::Closed);
                    }
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock_rc, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |delay| {
                    delays_rec.lock().unwrap().push(delay);
                    clk_w.fetch_add(delay, Ordering::Relaxed);
                },
            );
            let (mut shell, mut progress) = make_calc_shell(Vec::new());
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);
            let _ = rx_rb.recv();
            (shell, progress, platform, surf)
        });
        srv1.step_until_done(&ready);
        let sha = srv1.read_back().expect("pre-kill scanout");
        let _ = tx_rb.send(());
        let (shell, progress, platform, surf) = h.join().unwrap();
        (shell, progress, platform, surf, sha)
    });

    // SIGKILL server 1, bind flapping listener that closes before Welcome, then spawn epoch 3.
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let _ = remove_file(&sock_path);
    let flap_listener = UnixListener::bind(&sock_path).expect("bind flap socket");

    let (virt_ns, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        // Move `tx_srv3_up` inside this scope so any panic in the main thread
        // drops the sender before `scope` joins `h`, avoiding a deadlock.
        let tx_srv3_up = tx_srv3_up;
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let clk = Arc::clone(&clock);

        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let virt_before = clk.load(Ordering::Relaxed);
            let (surf2, _) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf1,
                Epoch::new(3),
                &mut progress,
            );
            assert_eq!(platform.backend.reconnect_count(), 1);
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            let mut deliveries = 0_usize;
            deliveries += verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            deliveries += verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(2),
                &mut progress,
            );
            ready_f.store(true, Ordering::Release);
            let _ = rx_rb.recv();
            (virt_elapsed, deliveries)
        });

        // Non-blocking accept checks ready so a client panic never hangs the test.
        flap_listener
            .set_nonblocking(true)
            .expect("set flap_listener nonblocking");
        loop {
            match flap_listener.accept() {
                Ok((conn, _)) => {
                    drop(conn);
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if ready.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::yield_now();
                }
                Err(err) => panic!("flap_listener accept failed: {err}"),
            }
        }
        drop(flap_listener);

        let mut srv3 = ServerProcess::spawn(sock_path, ctrl_path, 3);
        let _ = tx_srv3_up.send(());
        srv3.step_until_done(&ready);
        let sha = srv3.read_back().expect("epoch 3 scanout");
        let _ = tx_rb.send(());
        let (virt_ns, deliveries) = h.join().unwrap();
        assert!(srv3.stop().success());
        (virt_ns, deliveries, sha)
    });

    let wall_us = wall_start.elapsed().as_micros();
    let attempts = attempt_count.load(Ordering::Relaxed);
    let delays = recorded_delays.lock().unwrap().clone();
    assert_eq!(attempts, 2);
    assert_eq!(delays, vec![10_000_000]);
    assert_eq!(virt_ns, 10_000_000);
    assert_eq!(post_sha, pre_sha);
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=during_reconnect_handshake_flap virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
}

#[test]
fn kill_consecutive_multi_restart() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let mut srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let (mut shell, mut progress, mut platform, surf1, sha_e1) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let mut platform =
                DisplayBackendDriver::connect_default(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(Vec::new());
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);
            let _ = rx_rb.recv();
            (shell, progress, platform, surf)
        });
        srv1.step_until_done(&ready);
        let sha = srv1.read_back().expect("epoch 1 baseline");
        let _ = tx_rb.send(());
        let (shell, progress, platform, surf) = h.join().unwrap();
        (shell, progress, platform, surf, sha)
    });

    // SIGKILL #1: epoch 1 -> epoch 2.
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 2);

    let (mut shell, mut progress, mut platform, surf2, sha_e2, virt_1) =
        std::thread::scope(|scope| {
            let ready = Arc::new(AtomicBool::new(false));
            let ready_f = Arc::clone(&ready);
            let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
            let clk = Arc::clone(&clock);
            let h = scope.spawn(move || {
                let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
                let virt_before = clk.load(Ordering::Relaxed);
                let (surf2, _) = rebuild_after_surface_lost(
                    &mut shell,
                    &mut platform,
                    surf1,
                    Epoch::new(2),
                    &mut progress,
                );
                let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
                assert_eq!(platform.backend.reconnect_count(), 1);
                assert_eq!(platform.backend.live_surface_count(), 1);
                assert_eq!(platform.backend.live_buffer_count(), 1);
                ready_f.store(true, Ordering::Release);
                let _ = rx_rb.recv();
                (shell, progress, platform, surf2, virt_elapsed)
            });
            srv2.step_until_done(&ready);
            let sha = srv2.read_back().expect("epoch 2 scanout");
            let _ = tx_rb.send(());
            let (shell, progress, platform, surf2, virt) = h.join().unwrap();
            (shell, progress, platform, surf2, sha, virt)
        });
    assert_eq!(sha_e2, sha_e1);

    // SIGKILL #2: epoch 2 -> epoch 3.
    srv2.kill_now();
    drop(srv2);
    let mut srv3 = ServerProcess::spawn(sock_path, ctrl_path, 3);

    let (sha_e3, virt_2, old_epoch_deliveries, srv3_query) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let virt_before = clk.load(Ordering::Relaxed);
            let (surf3, _) = rebuild_after_surface_lost(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(3),
                &mut progress,
            );
            let virt_elapsed = clk.load(Ordering::Relaxed).saturating_sub(virt_before);
            assert_eq!(platform.backend.reconnect_count(), 2);
            assert_eq!(
                platform.backend.live_surface_count(),
                1,
                "lost surface slots must be reclaimed (0 MAX_SURFACES leak)"
            );
            assert_eq!(
                platform.backend.live_buffer_count(),
                1,
                "client SHM buffers must be reclaimed across multi-restart"
            );
            assert_eq!(platform.backend.retired_buffer_count(), 0);
            let mut deliveries = 0_usize;
            deliveries += verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf3,
                Epoch::new(1),
                &mut progress,
            );
            deliveries += verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf3,
                Epoch::new(2),
                &mut progress,
            );
            ready_f.store(true, Ordering::Release);
            let _ = rx_rb.recv();
            (virt_elapsed, deliveries)
        });
        srv3.step_until_done(&ready);
        let sha = srv3.read_back().expect("epoch 3 scanout");
        let q = srv3.query_session(2);
        let _ = tx_rb.send(());
        let (virt, deliveries) = h.join().unwrap();
        (sha, virt, deliveries, q)
    });

    let wall_us = wall_start.elapsed().as_micros();
    assert_eq!(
        sha_e3, sha_e1,
        "epoch 3 frame must be pixel-identical to epoch 1 baseline"
    );
    assert_eq!(srv3_query.2, 1, "1 live server connection");
    assert_eq!(srv3_query.3, 1, "1 live SHM buffer memory (0 SHM leak)");
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=consecutive_multi_restart virtual_ns={} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}",
        virt_1.saturating_add(virt_2)
    );
    assert!(srv3.stop().success());
}

struct SharedControllableBackend {
    inner: Arc<Mutex<ControllableBackend>>,
    submitted: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl JobBackend for SharedControllableBackend {
    fn submit(&mut self, request: JobRequest) {
        self.inner.lock().unwrap().submit(request);
        self.submitted.store(true, Ordering::Release);
    }

    fn cancel(&mut self, id: JobId) {
        self.inner.lock().unwrap().cancel(id);
    }

    fn try_report(&mut self) -> Option<Report> {
        let report = self.inner.lock().unwrap().try_report();
        if matches!(report, Some(Report::Finished(_))) {
            self.finished.store(true, Ordering::Release);
        }
        report
    }

    fn wait_report(&mut self) -> Option<Report> {
        let report = self.inner.lock().unwrap().wait_report();
        if matches!(report, Some(Report::Finished(_))) {
            self.finished.store(true, Ordering::Release);
        }
        report
    }

    fn shutdown(&mut self) {
        self.inner.lock().unwrap().shutdown();
    }
}

/// Drives the production [`kosmo_calc::run_animated`] event loop directly on
/// real [`DisplayBackend<HostClientTransport>`] against real
/// `kosmo-server-headless --v2`, kills the server while a gated calculation
/// job and its `CalcProgressAnimation` are active, respawns epoch 2, verifies
/// `run_animated` survives without `StaleHandle`/`Failed`, rebuilds the surface
/// and re-syncs animation, finishes the job on epoch 2, and exits cleanly with
/// `ExitReason::Disconnected` only when epoch 2 is terminated without respawn.
#[test]
fn production_run_animated_survives_mid_job_kill_over_real_display_backend() {
    let (sock_path, ctrl_path) = ServerProcess::alloc_paths();
    let srv1 = ServerProcess::spawn(sock_path.clone(), ctrl_path.clone(), 1);
    let clock = Arc::new(AtomicU64::new(1_000));

    let mut controllable = ControllableBackend::new();
    controllable.plan(
        0,
        plan_value("value\t3\t0\t0\t8").gate(Gate::Between(0), Release::Manual),
    );
    let shared_jobs = Arc::new(Mutex::new(controllable));
    let job_submitted = Arc::new(AtomicBool::new(false));
    let job_finished = Arc::new(AtomicBool::new(false));

    let (tx_srv2_ready, rx_srv2_ready) = std::sync::mpsc::channel::<()>();
    let rx_srv2_ready = Arc::new(Mutex::new(rx_srv2_ready));
    let allow_reconnect = Arc::new(AtomicBool::new(true));
    let reconnect_attempts = Arc::new(AtomicU64::new(0));

    std::thread::scope(|scope| {
        // Move `srv1` and `tx_srv2_ready` inside the scope so any panic in the
        // main thread kills the server and closes the channel BEFORE `scope`
        // joins `h`, preventing any deadlock on failure.
        let mut srv1 = srv1;
        let tx_srv2_ready = tx_srv2_ready;
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let shared_b = Arc::clone(&shared_jobs);
        let sub_flag = Arc::clone(&job_submitted);
        let fin_flag = Arc::clone(&job_finished);
        let rx_s2 = Arc::clone(&rx_srv2_ready);
        let allow_rc = Arc::clone(&allow_reconnect);
        let rc_attempts = Arc::clone(&reconnect_attempts);

        let h = scope.spawn(move || {
            let t_clk = Arc::clone(&clk);
            let transport = HostClientTransport::connect(&sock, move || {
                MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
            })
            .expect("connect initial DisplayBackend");
            let sock_rc = sock.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_w = Arc::clone(&clk);
            let policy = ReconnectPolicy {
                initial_backoff_ns: 10_000_000,
                max_backoff_ns: 20_000_000,
                max_attempts: 3,
                max_restarts: 2,
                handshake_timeout_ns: Some(2_000_000_000),
            };
            let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport,
                Arc::clone(&clk),
                resources(),
                policy,
                move || {
                    if !allow_rc.load(Ordering::Acquire) {
                        return Err(TransportError::Closed);
                    }
                    let attempt = rc_attempts.fetch_add(1, Ordering::Relaxed);
                    if attempt == 0 && rx_s2.lock().unwrap().recv().is_err() {
                        return Err(TransportError::Closed);
                    }
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock_rc, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |ns| {
                    clk_w.fetch_add(ns, Ordering::Relaxed);
                },
            )
            .expect("create reconnectable DisplayBackend");

            let layer = JobLayer::new(
                SharedControllableBackend {
                    inner: shared_b,
                    submitted: sub_flag,
                    finished: fin_flag,
                },
                Box::new(NoTimeLimits),
            );
            let jobs = Jobs::new(layer).expect("Jobs::new");
            let app = Calculator::new(jobs.session());
            let status = run_animated(&mut backend, app, jobs, main_surface().unwrap());
            (status, backend.current_epoch(), backend.reconnect_count())
        });

        let wait_for_new_frame =
            |label: &str, srv: &mut ServerProcess, prev: Option<[u8; 32]>| -> [u8; 32] {
                for iter in 0..50_000 {
                    let (reqs, evts) = srv.step_now();
                    if (iter == 0 || reqs > 0 || evts > 0)
                        && let Some(sha) = srv.read_back()
                        && Some(sha) != prev
                    {
                        return sha;
                    }
                    if reqs == 0 && evts == 0 {
                        std::thread::yield_now();
                    }
                }
                panic!(
                    "timed out at {label} waiting for new server frame (prev={prev:?}, cur={:?})",
                    srv.read_back()
                );
            };

        // `CreateAppView` triggers an initial blank scanout before the client's
        // first `Surface.Commit`; wait past that blank scanout for the real
        // initial calculator frame.
        let blank_sha = wait_for_new_frame("e1_blank", &mut srv1, None);
        let initial_sha = wait_for_new_frame("e1_initial", &mut srv1, Some(blank_sha));
        // Step briefly so initial FocusIn from FullscreenPolicy settles before typing.
        for _ in 0..100 {
            let _ = srv1.step_now();
            std::thread::yield_now();
        }
        let settled_initial = srv1.read_back().unwrap_or(initial_sha);

        // Type "2", "+", "6" one token at a time (waiting for each rendered frame)
        // so the frame after Enter is guaranteed to be the focused mid-job frame.
        srv1.advance_time(2_000_000);
        srv1.inject_key(2_000_000, HID_KEY_2, true);
        srv1.advance_time(3_000_000);
        srv1.inject_key(3_000_000, HID_KEY_2, false);
        let sha_2 = wait_for_new_frame("e1_key_2", &mut srv1, Some(settled_initial));

        srv1.advance_time(4_000_000);
        srv1.inject_key(4_000_000, HID_KEY_LEFT_SHIFT, true);
        srv1.advance_time(5_000_000);
        srv1.inject_key(5_000_000, HID_KEY_EQUAL, true);
        srv1.advance_time(6_000_000);
        srv1.inject_key(6_000_000, HID_KEY_EQUAL, false);
        srv1.advance_time(7_000_000);
        srv1.inject_key(7_000_000, HID_KEY_LEFT_SHIFT, false);
        let sha_plus = wait_for_new_frame("e1_key_plus", &mut srv1, Some(sha_2));

        srv1.advance_time(8_000_000);
        srv1.inject_key(8_000_000, HID_KEY_6, true);
        srv1.advance_time(9_000_000);
        srv1.inject_key(9_000_000, HID_KEY_6, false);
        let pre_enter_sha = wait_for_new_frame("e1_key_6", &mut srv1, Some(sha_plus));

        srv1.advance_time(10_000_000);
        srv1.inject_key(10_000_000, HID_KEY_ENTER, true);
        srv1.advance_time(11_000_000);
        srv1.inject_key(11_000_000, HID_KEY_ENTER, false);

        // Step epoch-1 server until the gated job is submitted and the busy
        // progress frame is composited on epoch 1.
        let mut running_sha = None;
        for iter in 0..50_000 {
            let (reqs, evts) = srv1.step_now();
            if job_submitted.load(Ordering::Acquire)
                && (iter == 0 || reqs > 0 || evts > 0)
                && let Some(sha) = srv1.read_back()
                && sha != pre_enter_sha
            {
                running_sha = Some(sha);
                break;
            }
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        let running_sha = running_sha.expect("mid-job progress frame on epoch 1");
        assert!(
            !job_finished.load(Ordering::Acquire),
            "gated job must still be running at SIGKILL"
        );

        // SIGKILL epoch-1 server mid-job and respawn epoch 2!
        srv1.kill_now();
        drop(srv1);
        let mut srv2 = ServerProcess::spawn(sock_path, ctrl_path, 2);
        let _ = tx_srv2_ready.send(());

        // Step epoch-2 server past the initial blank scanout until run_animated
        // reconnects, rebuilds the surface without StaleHandle, and composites
        // the rebuilt mid-job frame on epoch 2.
        let rebuilt_sha = wait_for_new_frame("e2_rebuilt", &mut srv2, Some(blank_sha));
        assert_ne!(
            rebuilt_sha, initial_sha,
            "rebuilt mid-job frame on epoch 2 must preserve calculator state (not reset to initial)"
        );
        assert_ne!(
            rebuilt_sha, pre_enter_sha,
            "rebuilt mid-job frame on epoch 2 must still show active progress state"
        );
        // Settle FocusIn and verify animation stays alive on epoch 2 without exiting.
        for _ in 0..100 {
            let _ = srv2.step_now();
            std::thread::yield_now();
        }
        let settled_rebuilt = srv2.read_back().unwrap_or(rebuilt_sha);
        assert!(
            !job_finished.load(Ordering::Acquire),
            "gated job must still be running before gate release on epoch 2"
        );

        // Release the gated job and nudge epoch-2 server with a non-destructive
        // key so run_animated drains the finished job report and presents the
        // completed result frame ('8').
        shared_jobs.lock().unwrap().release(0, Gate::Between(0));
        srv2.advance_time(20_000_000);
        srv2.inject_key(20_000_000, 0x4F, true); // NamedKey::RIGHT (no-op on buffer)
        srv2.advance_time(21_000_000);
        srv2.inject_key(21_000_000, 0x4F, false);

        let mut completed_sha = None;
        for iter in 0..50_000 {
            let (reqs, evts) = srv2.step_now();
            if job_finished.load(Ordering::Acquire)
                && (iter == 0 || reqs > 0 || evts > 0)
                && let Some(sha) = srv2.read_back()
                && sha != settled_rebuilt
            {
                completed_sha = Some(sha);
                break;
            }
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        assert!(
            completed_sha.is_some(),
            "completed result frame must be presented on epoch 2 after gate release (running_sha={running_sha:?})"
        );

        // Terminate epoch-2 server with reconnects disabled -> run_animated must
        // exit cleanly with ExitReason::Disconnected (never Failed / StaleHandle).
        allow_reconnect.store(false, Ordering::Release);
        srv2.kill_now();
        drop(srv2);

        let (status, final_epoch, reconnects) = h.join().unwrap();
        assert_eq!(
            status.reason,
            ExitReason::Disconnected,
            "production run_animated must survive mid-job kill and only exit Disconnected after final shutdown: {status:?}"
        );
        assert_eq!(status.shutdown, Ok(()));
        assert_eq!(final_epoch, Epoch::new(2));
        assert_eq!(reconnects, 1);
    });
}
