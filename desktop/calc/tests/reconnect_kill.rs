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
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use kosmo_calc::{
    CalcProgressAnimation, Calculator, Jobs, SURFACE_FORMAT, SURFACE_HEIGHT, SURFACE_WIDTH,
    main_surface, resources, step_animated_round,
};
use kosmo_sdk::kosmo_client::{
    ChannelTransport, ClientError, ClientEvent, ClientSession, DamageRectList, HostClientTransport,
    InterfaceId, ObjectId, RawDamageRect, ReconnectLoop, ReconnectOutcome, ReconnectPolicy,
    TransportError,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, RequestReport,
};
use kosmo_sdk::kosmo_platform::accesskit::TreeUpdate;
use kosmo_sdk::kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, FrameHint, MAX_SURFACES, PixelBufferMut, PixelSize, Platform, PlatformCaps,
    PlatformError, PlatformEvent, PresentationOutcome, Presenter, ResourceId, ResourceProvider,
    Stamp, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_types::{
    BufferDesc, DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet,
    MonoTime, NamedKey, PixelFormat,
};
use kosmo_sdk::kosmo_ui::Shell;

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
    let cwd = std::env::current_dir().ok();
    let shortest = |dir: PathBuf| -> PathBuf {
        if let Some(ref cwd) = cwd
            && let Some(rel) = relative_path(cwd, &dir)
            && rel.to_str().map_or(usize::MAX, str::len) < dir.to_str().map_or(usize::MAX, str::len)
        {
            return rel;
        }
        dir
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

struct SurfaceSlot {
    surface_obj: ObjectId,
    view_obj: ObjectId,
    buffer_obj: ObjectId,
    desc: BufferDesc,
    frame_credit: Option<ObjectId>,
    frame_requested: bool,
    busy: bool,
    present_count: u64,
}

/// Surviving test-harness `Platform` backed directly by `kosmo-client`'s
/// `ClientSession<HostClientTransport>` and `ReconnectLoop`.
struct ReconnectCalcPlatform {
    session: ClientSession<HostClientTransport>,
    reconnect_loop: ReconnectLoop,
    clock_ns: Arc<AtomicU64>,
    resources: BTreeMap<ResourceId, Vec<u8>>,
    caps: PlatformCaps,
    surfaces: BTreeMap<SurfaceId, SurfaceSlot>,
    surface_by_obj: BTreeMap<ObjectId, SurfaceId>,
    surface_by_view: BTreeMap<ObjectId, SurfaceId>,
    surface_by_buf: BTreeMap<ObjectId, SurfaceId>,
    surface_by_credit: BTreeMap<ObjectId, SurfaceId>,
    surface_by_feedback: BTreeMap<ObjectId, SurfaceId>,
    lost_surfaces: Vec<SurfaceId>,
    next_surface: u32,
    queue: VecDeque<PlatformEvent>,
    request_feedback_enabled: bool,
    blocking_wait: bool,
    shut_down: bool,
}

impl ReconnectCalcPlatform {
    fn connect(sock_path: &str, clock_ns: Arc<AtomicU64>, policy: ReconnectPolicy) -> Self {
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
        let mut session = ClientSession::connect(t, 2, None).expect("ClientSession::connect v2");
        let seat = session
            .bind_global(InterfaceId::Seat, 2, None)
            .expect("bind Seat");
        let _kb = session.get_keyboard(seat, None).expect("get_keyboard");
        let w = session.welcome();
        let caps = PlatformCaps::new(
            vec![SURFACE_FORMAT, PixelFormat::Rgba8Premul],
            PixelSize::new(w.output_width, w.output_height).unwrap(),
        );
        let reconnect_loop = ReconnectLoop::from_session(&session, policy);
        Self {
            session,
            reconnect_loop,
            clock_ns,
            resources: resources(),
            caps,
            surfaces: BTreeMap::new(),
            surface_by_obj: BTreeMap::new(),
            surface_by_view: BTreeMap::new(),
            surface_by_buf: BTreeMap::new(),
            surface_by_credit: BTreeMap::new(),
            surface_by_feedback: BTreeMap::new(),
            lost_surfaces: Vec::new(),
            next_surface: 1,
            queue: VecDeque::new(),
            request_feedback_enabled: true,
            blocking_wait: false,
            shut_down: false,
        }
    }

    fn set_request_feedback(&mut self, enabled: bool) {
        self.request_feedback_enabled = enabled;
    }

    fn set_blocking_wait(&mut self, enabled: bool) {
        self.blocking_wait = enabled;
    }

    fn current_epoch(&self) -> Epoch {
        self.session.welcome().epoch
    }

    fn buffer_obj(&self, s: SurfaceId) -> Option<ObjectId> {
        self.surfaces.get(&s).map(|slot| slot.buffer_obj)
    }

    fn live_surface_count(&self) -> usize {
        self.surfaces.len()
    }

    fn has_busy_surface(&self, s: SurfaceId) -> bool {
        self.surfaces.get(&s).is_some_and(|slot| slot.busy)
    }

    fn present_count(&self, s: SurfaceId) -> u64 {
        self.surfaces.get(&s).map_or(0, |slot| slot.present_count)
    }

    fn has_frame_credit(&self, s: SurfaceId) -> bool {
        self.surfaces
            .get(&s)
            .is_some_and(|slot| slot.frame_credit.is_some())
    }

    fn release_frame_credit(&mut self, s: SurfaceId) {
        if let Some(slot) = self.surfaces.get_mut(&s)
            && let Some(fc) = slot.frame_credit.take()
        {
            slot.frame_requested = false;
            self.surface_by_credit.remove(&fc);
            let _ = self.session.destroy_frame_credit(fc);
        }
    }

    fn pending_feedback_count(&self) -> usize {
        self.surface_by_feedback.len()
    }

    fn push_event(&mut self, ev: PlatformEvent) {
        self.queue.push_back(ev);
    }

    fn old_handles_snapshot(&self) -> Vec<ObjectId> {
        let mut ids = Vec::new();
        for slot in self.surfaces.values() {
            ids.push(slot.surface_obj);
            ids.push(slot.view_obj);
            ids.push(slot.buffer_obj);
            if let Some(fc) = slot.frame_credit {
                ids.push(fc);
            }
        }
        ids
    }

    fn reconnect_with<F, W>(
        &mut self,
        connector: F,
        wait: W,
    ) -> ReconnectOutcome<HostClientTransport>
    where
        F: FnMut() -> Result<HostClientTransport, TransportError>,
        W: FnMut(u64),
    {
        let clk = Arc::clone(&self.clock_ns);
        let outcome = self
            .reconnect_loop
            .reconnect_from(
                &self.session,
                connector,
                move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)),
                wait,
            )
            .expect("ReconnectLoop::reconnect_from succeeded");

        let new_epoch = outcome.new_epoch;
        let old_handles = self.old_handles_snapshot();
        let old_surface_ids: Vec<SurfaceId> = self.surfaces.keys().copied().collect();

        let mut new_session = outcome.session;
        for old_id in &old_handles {
            assert_eq!(
                new_session.destroy_surface(*old_id),
                Err(ClientError::InvalidState),
                "old handle must fail locally with InvalidState on new session"
            );
        }
        let seat = new_session
            .bind_global(InterfaceId::Seat, 2, None)
            .expect("re-bind Seat");
        let _kb = new_session
            .get_keyboard(seat, None)
            .expect("re-acquire Keyboard");

        self.surfaces.clear();
        self.surface_by_obj.clear();
        self.surface_by_view.clear();
        self.surface_by_buf.clear();
        self.surface_by_credit.clear();
        self.surface_by_feedback.clear();
        self.queue.clear();

        for sid in old_surface_ids {
            self.lost_surfaces.push(sid);
            self.queue.push_back(PlatformEvent::SurfaceLost {
                surface: sid,
                new_epoch,
            });
        }

        let old_session = std::mem::replace(&mut self.session, new_session);
        ReconnectOutcome {
            session: old_session,
            old_epoch: outcome.old_epoch,
            new_epoch,
            attempts: outcome.attempts,
            restart_count: outcome.restart_count,
            elapsed_ns: outcome.elapsed_ns,
        }
    }

    fn surface_obj(&self, s: SurfaceId) -> Option<ObjectId> {
        self.surfaces.get(&s).map(|slot| slot.surface_obj)
    }

    fn translate_client_events(&mut self) {
        while let Some(ev) = self.session.pop_event() {
            let _ = self.translate_event(ev);
        }
    }

    fn translate_event(&mut self, ev: ClientEvent) -> bool {
        let before = self.queue.len();
        match ev {
            ClientEvent::Configure {
                view,
                width,
                height,
            } => {
                if let Some(&surface) = self.surface_by_view.get(&view)
                    && let Some(size) = PixelSize::new(width, height)
                {
                    self.queue
                        .push_back(PlatformEvent::Configure { surface, size });
                }
            }
            ClientEvent::BufferReleased { buffer, .. } => {
                if let Some(&surface) = self.surface_by_buf.get(&buffer) {
                    if let Some(slot) = self.surfaces.get_mut(&surface) {
                        slot.busy = false;
                    }
                    self.queue.push_back(PlatformEvent::Released { surface });
                }
            }
            ClientEvent::KeyboardEnter {
                surface,
                epoch,
                focus_gen,
            } => {
                if epoch == self.session.welcome().epoch
                    && let Some(&sid) = self.surface_by_obj.get(&surface)
                {
                    self.queue.push_back(PlatformEvent::FocusIn {
                        surface: sid,
                        stamp: Stamp::new(epoch, focus_gen),
                    });
                }
            }
            ClientEvent::KeyboardLeave {
                surface,
                epoch,
                focus_gen,
            } => {
                if epoch == self.session.welcome().epoch
                    && let Some(&sid) = self.surface_by_obj.get(&surface)
                {
                    self.queue.push_back(PlatformEvent::FocusOut {
                        surface: sid,
                        stamp: Stamp::new(epoch, focus_gen),
                    });
                }
            }
            ClientEvent::KeyboardKey {
                surface,
                epoch,
                focus_gen,
                event,
            }
            | ClientEvent::KeyboardKeyV2 {
                surface,
                epoch,
                focus_gen,
                event,
                ..
            } => {
                if epoch == self.session.welcome().epoch
                    && let Some(&sid) = self.surface_by_obj.get(&surface)
                {
                    self.queue.push_back(PlatformEvent::Key {
                        surface: sid,
                        stamp: Stamp::new(epoch, focus_gen),
                        event,
                    });
                }
            }
            ClientEvent::FrameCredit {
                credit,
                target_time,
                interval_ns,
            } => {
                if let Some(&surface) = self.surface_by_credit.get(&credit) {
                    if let Some(slot) = self.surfaces.get_mut(&surface) {
                        slot.frame_requested = false;
                    }
                    self.queue.push_back(PlatformEvent::Frame {
                        surface,
                        hint: FrameHint {
                            target_time: MonoTime::from_nanos(target_time),
                            interval_ns,
                        },
                    });
                }
            }
            ClientEvent::PresentationPresented {
                feedback,
                commit_seq,
                time,
                ..
            } => {
                if let Some(surface) = self.surface_by_feedback.remove(&feedback) {
                    self.queue.push_back(PlatformEvent::PresentationFeedback {
                        surface,
                        commit_seq,
                        outcome: PresentationOutcome::Presented {
                            time: MonoTime::from_nanos(time),
                        },
                    });
                }
            }
            ClientEvent::PresentationDiscarded {
                feedback,
                commit_seq,
                ..
            } => {
                if let Some(surface) = self.surface_by_feedback.remove(&feedback) {
                    self.queue.push_back(PlatformEvent::PresentationFeedback {
                        surface,
                        commit_seq,
                        outcome: PresentationOutcome::Discarded,
                    });
                }
            }
            _ => {}
        }
        self.queue.len() > before
    }
}

impl Clock for ReconnectCalcPlatform {
    fn now(&self) -> MonoTime {
        MonoTime::from_nanos(self.clock_ns.load(Ordering::Relaxed))
    }
}

impl Capabilities for ReconnectCalcPlatform {
    fn caps(&self) -> PlatformCaps {
        self.caps
    }
}

impl ResourceProvider for ReconnectCalcPlatform {
    fn resource(&self, id: ResourceId) -> Result<&[u8], PlatformError> {
        self.resources
            .get(&id)
            .map(Vec::as_slice)
            .ok_or(PlatformError::NotFound)
    }
}

impl AccessibilitySink for ReconnectCalcPlatform {
    fn update(&mut self, _surface: SurfaceId, _update: TreeUpdate) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl ClipboardPort for ReconnectCalcPlatform {
    fn set_clipboard(
        &mut self,
        _surface: SurfaceId,
        _snapshot: ClipboardSnapshot,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    fn get_clipboard(
        &mut self,
        _surface: SurfaceId,
        _wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        Ok(None)
    }
}

impl SurfacePort for ReconnectCalcPlatform {
    fn create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError> {
        if self.shut_down {
            return Err(PlatformError::Disconnected);
        }
        if self.surfaces.len() >= MAX_SURFACES {
            return Err(PlatformError::Exhausted);
        }
        if req.role != SurfaceRole::Main {
            return Err(PlatformError::Unsupported);
        }
        let stride = req.size.width().saturating_mul(4);
        let desc = BufferDesc::new(req.size.width(), req.size.height(), stride, req.format)
            .map_err(|_| PlatformError::InvalidArgument)?;
        let buffer_obj = self
            .session
            .create_buffer(desc, None)
            .map_err(|_| PlatformError::Disconnected)?;
        let surface_obj = self
            .session
            .create_surface(None)
            .map_err(|_| PlatformError::Disconnected)?;
        let view_obj = self
            .session
            .create_app_view(surface_obj, None)
            .map_err(|_| PlatformError::Disconnected)?;
        let sid = SurfaceId::new(self.next_surface);
        self.next_surface = self.next_surface.saturating_add(1);
        self.surfaces.insert(
            sid,
            SurfaceSlot {
                surface_obj,
                view_obj,
                buffer_obj,
                desc,
                frame_credit: None,
                frame_requested: false,
                busy: false,
                present_count: 0,
            },
        );
        self.surface_by_obj.insert(surface_obj, sid);
        self.surface_by_view.insert(view_obj, sid);
        self.surface_by_buf.insert(buffer_obj, sid);
        let _ = self.session.drain_events();
        self.translate_client_events();
        Ok(sid)
    }

    fn destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        if let Some(pos) = self.lost_surfaces.iter().position(|&id| id == s) {
            self.lost_surfaces.swap_remove(pos);
            return Ok(());
        }
        let slot = self.surfaces.remove(&s).ok_or(PlatformError::StaleHandle)?;
        self.surface_by_obj.remove(&slot.surface_obj);
        self.surface_by_view.remove(&slot.view_obj);
        self.surface_by_buf.remove(&slot.buffer_obj);
        if let Some(fc) = slot.frame_credit {
            self.surface_by_credit.remove(&fc);
            let _ = self.session.destroy_frame_credit(fc);
        }
        let _ = self.session.destroy_app_view(slot.view_obj);
        let _ = self.session.destroy_surface(slot.surface_obj);
        if !slot.busy {
            let _ = self.session.destroy_buffer(slot.buffer_obj);
        }
        Ok(())
    }
}

impl Presenter for ReconnectCalcPlatform {
    fn buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError> {
        let (buf_obj, desc, busy) = self
            .surfaces
            .get(&s)
            .map(|slot| (slot.buffer_obj, slot.desc, slot.busy))
            .ok_or(PlatformError::StaleHandle)?;
        if busy {
            return Err(PlatformError::Busy);
        }
        let bytes = self
            .session
            .buffer_pixels_mut(buf_obj)
            .map_err(|err| match err {
                ClientError::BufferBusy => PlatformError::Busy,
                _ => PlatformError::Disconnected,
            })?;
        Ok(PixelBufferMut { desc, bytes })
    }

    fn present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError> {
        let (surf_obj, buf_obj, busy) = self
            .surfaces
            .get(&s)
            .map(|slot| (slot.surface_obj, slot.buffer_obj, slot.busy))
            .ok_or(PlatformError::StaleHandle)?;
        if busy {
            return Err(PlatformError::Busy);
        }
        let mut dmg = DamageRectList::new();
        for r in damage {
            let _ = dmg.push(RawDamageRect::new(r.x(), r.y(), r.width(), r.height()));
        }
        if self.request_feedback_enabled && self.session.welcome().session_version >= 2 {
            let next_seq = self.session.next_commit_seq();
            if let Ok(fb) = self.session.request_feedback(surf_obj, next_seq, None) {
                self.surface_by_feedback.insert(fb, s);
            }
        }
        let _seq = self
            .session
            .commit_v2(surf_obj, buf_obj, dmg, 1)
            .map_err(|_| PlatformError::Disconnected)?;
        if let Some(slot) = self.surfaces.get_mut(&s) {
            slot.busy = true;
            slot.present_count = slot.present_count.saturating_add(1);
        }
        Ok(())
    }

    fn request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError> {
        let (surf_obj, existing_fc, already_requested) = self
            .surfaces
            .get(&s)
            .map(|slot| (slot.surface_obj, slot.frame_credit, slot.frame_requested))
            .ok_or(PlatformError::StaleHandle)?;
        if already_requested {
            return Ok(());
        }
        if existing_fc.is_none() && self.session.welcome().session_version >= 2 {
            let fc = self
                .session
                .request_frame(surf_obj, None)
                .map_err(|_| PlatformError::Disconnected)?;
            if let Some(slot) = self.surfaces.get_mut(&s) {
                slot.frame_credit = Some(fc);
            }
            self.surface_by_credit.insert(fc, s);
        }
        if let Some(slot) = self.surfaces.get_mut(&s) {
            slot.frame_requested = true;
        }
        Ok(())
    }
}

impl EventSource for ReconnectCalcPlatform {
    fn wait(
        &mut self,
        deadline: Option<MonoTime>,
        out: &mut Vec<PlatformEvent>,
    ) -> Result<WaitEnd, PlatformError> {
        if self.shut_down {
            return Err(PlatformError::Disconnected);
        }
        if !self.session.is_closed() {
            match self.session.drain_events() {
                Ok(_) => self.translate_client_events(),
                Err(ClientError::Closed) => {
                    if self.queue.is_empty() {
                        return Err(PlatformError::Disconnected);
                    }
                }
                Err(_) => return Err(PlatformError::Disconnected),
            }
        }
        if !self.queue.is_empty() {
            while let Some(ev) = self.queue.pop_front() {
                out.push(ev);
            }
            return Ok(WaitEnd::Events);
        }
        if let Some(limit) = deadline
            && limit <= self.now()
        {
            return Ok(WaitEnd::Deadline);
        }
        if self.blocking_wait && !self.session.is_closed() {
            match self.session.wait_events(None) {
                Ok(_) => {
                    self.translate_client_events();
                    if !self.queue.is_empty() {
                        while let Some(ev) = self.queue.pop_front() {
                            out.push(ev);
                        }
                        return Ok(WaitEnd::Events);
                    }
                }
                Err(_) => return Err(PlatformError::Disconnected),
            }
        }
        Ok(WaitEnd::Idle)
    }
}

impl Platform for ReconnectCalcPlatform {
    fn shutdown(&mut self) -> Result<(), PlatformError> {
        self.shut_down = true;
        Ok(())
    }
}

fn drive_until_released(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut ReconnectCalcPlatform,
    surface: SurfaceId,
    progress: &mut CalcProgressAnimation,
) {
    let start_presents = platform.present_count(surface);
    platform.set_blocking_wait(true);
    while !(platform.present_count(surface) > start_presents
        && !platform.has_busy_surface(surface)
        && shell.size(surface).is_some())
    {
        let dl = shell.next_deadline();
        let _ = step_animated_round(shell, platform, surface, dl, progress).unwrap();
    }
    platform.set_blocking_wait(false);
}

fn rebuild_after_surface_lost(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut ReconnectCalcPlatform,
    old_surface: SurfaceId,
    progress: &mut CalcProgressAnimation,
) -> (SurfaceId, Vec<String>) {
    // Process queued PlatformEvent::SurfaceLost (clears FocusTable, FrameClock, surfaces)
    // without requesting frames on the already-lost surface handle.
    let lost_end = shell.run_round(platform, None).unwrap();
    let lost_record = lost_end.output.record.lines().to_vec();
    platform.destroy_surface(old_surface).unwrap();
    let new_surface = platform
        .create_surface(main_surface().unwrap())
        .expect("recreate main surface");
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

/// Verifies that:
/// 1. The test platform adapter drops stale-epoch client keyboard events (production
///    `ClientSession` wire-level epoch filtering is independently tested in
///    `kosmo_client::reconnect::tests`).
/// 2. Production `Shell::FocusTable` holds focus on `surface` at `current_epoch`
///    (positive control: a current-epoch `NamedKey::RIGHT` press+release is delivered).
/// 3. Production `Shell::FocusTable` drops stale-epoch `Key` and `FocusOut` events
///    with `Dropped::Epoch` and delivers `0` changes to the calculator or running job.
///
/// Returns the measured count of stale-epoch deliveries observed (`0` on pass).
fn verify_zero_stale_epoch_delivery(
    shell: &mut Shell<Calculator<ControllableBackend>>,
    platform: &mut ReconnectCalcPlatform,
    surface: SurfaceId,
    stale_epoch: Epoch,
    progress: &mut CalcProgressAnimation,
) -> usize {
    let line_before = calc_input(shell.app());
    let job_before = shell.app().has_running_job();
    let surf_obj = platform.surface_obj(surface).expect("live rebuilt surface");
    let current_epoch = platform.current_epoch();
    assert!(
        current_epoch.get() > stale_epoch.get(),
        "current epoch {current_epoch:?} must exceed stale epoch {stale_epoch:?}"
    );

    // 1. Test-adapter self-check: stale-epoch client keyboard events never enter PlatformEvent queue
    //    (production ClientSession wire filtering is covered by kosmo_client::reconnect::tests).
    assert!(
        !platform.translate_event(ClientEvent::KeyboardEnter {
            surface: surf_obj,
            epoch: stale_epoch,
            focus_gen: FocusGen::new(1),
        }),
        "stale epoch KeyboardEnter must be dropped before entering PlatformEvent queue"
    );
    assert!(
        !platform.translate_event(ClientEvent::KeyboardKeyV2 {
            surface: surf_obj,
            epoch: stale_epoch,
            focus_gen: FocusGen::new(1),
            event: stale_key('7', KeyAction::Press),
            trace: 0,
        }),
        "stale epoch KeyboardKeyV2 must be dropped before entering PlatformEvent queue"
    );
    assert!(
        !platform.translate_event(ClientEvent::KeyboardLeave {
            surface: surf_obj,
            epoch: stale_epoch,
            focus_gen: FocusGen::new(1),
        }),
        "stale epoch KeyboardLeave must be dropped before entering PlatformEvent queue"
    );

    // 2. Positive control: confirm Shell::FocusTable genuinely holds focus at current_epoch
    //    using a non-destructive NamedKey::RIGHT press+release (leaves line & jobs untouched).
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

    // 3. Production Shell::FocusTable independently drops stale-epoch Key and FocusOut stamps
    //    with Dropped::Epoch while focused at current_epoch.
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
            let opcode = u16::from_le_bytes([req_buf[4], req_buf[5]]);
            if opcode == 0 {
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

    assert!(
        matches!(s2.drain_events(), Err(ClientError::Decode(_))),
        "raw wire Buffer.Released targeting old-epoch buffer ID must fail decode"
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
                ReconnectCalcPlatform::connect(&sock, clk, ReconnectPolicy::host_default());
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
    let mut srv2 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 2);

    let (post_sha, virt_ns, old_epoch_deliveries) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |d| {
                    clk_w.fetch_add(d, Ordering::Relaxed);
                },
            );
            assert_eq!(outcome.old_epoch, Epoch::new(1));
            assert_eq!(outcome.new_epoch, Epoch::new(2));
            let (surf2, _) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            ready_f.store(true, Ordering::Release);
            let _ = rx_done.recv();
            (outcome.elapsed_ns, deliveries)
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
            let ready = Arc::new(AtomicBool::new(false));
            let ready_f = Arc::clone(&ready);
            let (tx_busy_commit, rx_busy_commit) = std::sync::mpsc::channel::<()>();
            let sock = sock_path.clone();
            let clk = Arc::clone(&clock);
            let h = scope.spawn(move || {
                let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
                let mut platform =
                    ReconnectCalcPlatform::connect(&sock, clk, ReconnectPolicy::host_default());
                let (mut shell, mut progress) = make_calc_shell(Vec::new());
                let surf = platform.create_surface(main_surface().unwrap()).unwrap();
                drive_until_released(&mut shell, &mut platform, surf, &mut progress);
                let old_buf = platform.buffer_obj(surf).expect("epoch-1 buffer_obj");
                ready_f.store(true, Ordering::Release);
                rx_busy_commit.recv().unwrap();

                // Trigger a commit while the server is no longer stepping so SHM stays in-flight Busy.
                // Disable synchronous PresentationFeedback creation for this unstepped commit so the
                // queued Surface.Commit stays in flight on the wire when SIGKILL lands.
                platform.set_request_feedback(false);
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
                let next_id = platform.session.next_id();
                (shell, progress, platform, surf, old_buf, next_id)
            });
            srv1.step_until_done(&ready);
            let _ = tx_busy_commit.send(());
            h.join().unwrap()
        });

    // SIGKILL server 1 while SHM buffer is in_flight=true (Busy, no Buffer.Released received).
    let wall_start = Instant::now();
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 2);

    let (virt_ns, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        let phase_a_done = Arc::new(AtomicBool::new(false));
        let phase_a_f = Arc::clone(&phase_a_done);
        let (tx_srv2_paused, rx_srv2_paused) = std::sync::mpsc::channel::<()>();
        let (tx_stale_buf_checked, rx_stale_buf_checked) = std::sync::mpsc::channel::<()>();
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _phase_a_guard = SetOnDrop(Arc::clone(&phase_a_f));
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |d| {
                    clk_w.fetch_add(d, Ordering::Relaxed);
                },
            );
            let (surf2, _) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
            assert!(!platform.has_busy_surface(surf2));
            assert_eq!(calc_input(shell.app()), "2");
            let deliveries = verify_zero_stale_epoch_delivery(
                &mut shell,
                &mut platform,
                surf2,
                Epoch::new(1),
                &mut progress,
            );
            phase_a_f.store(true, Ordering::Release);

            // While srv2 is paused, put surf2 into in-flight Busy and verify an old epoch-1
            // Buffer.Released addressed to old_buf_obj NEVER unlocks epoch-2's busy buffer.
            rx_srv2_paused.recv().unwrap();
            platform.set_request_feedback(false);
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
            let _ =
                step_animated_round(&mut shell, &mut platform, surf2, None, &mut progress).unwrap();
            assert!(
                platform.has_busy_surface(surf2),
                "epoch-2 surface must be in-flight Busy before stale Buffer.Released check"
            );
            assert!(
                !platform.translate_event(ClientEvent::BufferReleased {
                    buffer: old_buf_obj,
                    commit_seq: 1,
                }),
                "old epoch-1 Buffer.Released must be ignored by epoch-2 platform"
            );
            assert!(
                platform.has_busy_surface(surf2),
                "old epoch-1 Buffer.Released must NEVER unlock epoch-2 busy buffer"
            );
            let _ = tx_stale_buf_checked.send(());

            // Resume srv2 stepping so the real epoch-2 Buffer.Released unlocks surf2 cleanly.
            platform.set_blocking_wait(true);
            while platform.has_busy_surface(surf2) {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf2, dl, &mut progress)
                    .unwrap();
            }
            platform.set_blocking_wait(false);
            assert!(!platform.has_busy_surface(surf2));
            ready_f.store(true, Ordering::Release);
            let _ = rx_done.recv();
            (outcome.elapsed_ns, deliveries)
        });
        srv2.step_until_done(&phase_a_done);
        let _ = tx_srv2_paused.send(());
        let _ = rx_stale_buf_checked.recv();
        srv2.step_until_done(&ready);
        let sha = srv2.read_back().expect("post-reconnect scanout");
        let _ = tx_done.send(());
        let (virt, deliveries) = h.join().unwrap();
        (virt, deliveries, sha)
    });

    // Also verify raw-wire old epoch-1 Buffer.Released targeting old_buf_obj on a fresh
    // epoch-2 ClientSession closes on unknown ID and never unlocks epoch-2's in-flight buffer.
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
                ReconnectCalcPlatform::connect(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(Vec::new());
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);

            rx_keys_sent.recv().unwrap();
            // Block on socket events until held '9' Press has reached the calculator EditBuffer.
            platform.set_blocking_wait(true);
            while calc_input(shell.app()) != "2+69" {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf, dl, &mut progress)
                    .unwrap();
            }
            platform.set_blocking_wait(false);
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
    let mut srv2 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 2);

    let (virt_ns, old_epoch_deliveries) = std::thread::scope(|scope| {
        let rebuilt = Arc::new(AtomicBool::new(false));
        let rebuilt_f = Arc::clone(&rebuilt);
        let (tx_epoch2_typed, rx_epoch2_typed) = std::sync::mpsc::channel::<()>();
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _rebuilt_guard = SetOnDrop(Arc::clone(&rebuilt_f));
            let _done_guard = SetOnDrop(Arc::clone(&done_f));
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |d| {
                    clk_w.fetch_add(d, Ordering::Relaxed);
                },
            );
            let (surf2, lost_record) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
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
            platform.set_blocking_wait(true);
            while calc_input(shell.app()) != "2+692" {
                let dl = shell.next_deadline();
                let _ =
                    step_animated_round(&mut shell, &mut platform, surf2, dl, &mut progress)
                        .unwrap();
            }
            platform.set_blocking_wait(false);
            assert_eq!(calc_input(shell.app()), "2+692");
            done_f.store(true, Ordering::Release);
            (outcome.elapsed_ns, deliveries)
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
                ReconnectCalcPlatform::connect(&sock, clk, ReconnectPolicy::host_default());
            let (mut shell, mut progress) = make_calc_shell(vec![gated_plan]);
            let surf = platform.create_surface(main_surface().unwrap()).unwrap();
            drive_until_released(&mut shell, &mut platform, surf, &mut progress);
            ready_f.store(true, Ordering::Release);

            rx_submit.recv().unwrap();
            platform.set_blocking_wait(true);
            while !(shell.app().has_running_job() && progress.active_id().is_some()) {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf, dl, &mut progress)
                    .unwrap();
            }
            platform.set_blocking_wait(false);
            assert!(
                shell.app().has_running_job(),
                "gated job must be running on epoch 1"
            );
            assert!(
                progress.active_id().is_some(),
                "progress animation must be active on epoch 1"
            );
            assert!(
                platform.has_frame_credit(surf),
                "v2 FrameCredit must be live on epoch 1"
            );
            let _ = platform.pending_feedback_count();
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
    let mut srv2 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 2);

    let (virt_ns, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _done_guard = SetOnDrop(Arc::clone(&done_f));
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |d| {
                    clk_w.fetch_add(d, Ordering::Relaxed);
                },
            );
            // Job survives across SIGKILL; SurfaceLost clears old animation & rebuild re-syncs it.
            assert!(shell.app().has_running_job());
            let (surf2, _) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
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

            // Release the gated job -> completes and renders result on epoch 2!
            let presents_before_release = platform.present_count(surf2);
            shell
                .port_mut()
                .layer_mut()
                .controllable()
                .release(0, Gate::Between(0));
            // First non-blocking step delivers the completed job report immediately.
            let now = platform.now();
            let _ = step_animated_round(&mut shell, &mut platform, surf2, Some(now), &mut progress)
                .unwrap();
            assert!(!shell.app().has_running_job(), "job must finish on epoch 2");
            platform.release_frame_credit(surf2);
            // Block on socket events until the completed result frame is presented and released.
            platform.set_blocking_wait(true);
            while !(platform.present_count(surf2) > presents_before_release
                && !platform.has_busy_surface(surf2))
            {
                let dl = shell.next_deadline();
                let _ = step_animated_round(&mut shell, &mut platform, surf2, dl, &mut progress)
                    .unwrap();
            }
            platform.set_blocking_wait(false);
            assert!(!shell.app().has_running_job(), "job must finish on epoch 2");
            assert!(
                platform.present_count(surf2) > presents_before_release,
                "completed result frame must be presented on epoch 2"
            );
            assert!(
                !platform.has_busy_surface(surf2),
                "completed result frame must be released by server on epoch 2"
            );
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
            (outcome.elapsed_ns, deliveries)
        });

        srv2.step_until_done(&done);
        let sha = srv2.read_back().expect("epoch 2 result scanout");
        let _ = tx_rb.send(());
        let (virt, deliveries) = h.join().unwrap();
        (virt, deliveries, sha)
    });

    let wall_us = wall_start.elapsed().as_micros();
    assert_ne!(post_sha, [0_u8; 32]);
    assert_eq!(old_epoch_deliveries, 0);
    println!(
        "RECONNECT_RECOVERY scenario=mid_running_job_and_animation virtual_ns={virt_ns} wall_us={wall_us} old_epoch_deliveries={old_epoch_deliveries}"
    );
    assert!(srv2.stop().success());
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

    let (mut shell, mut progress, mut platform, surf1, pre_sha) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let mut platform = ReconnectCalcPlatform::connect(&sock, clk, policy);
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

    let (attempts, virt_ns, delays, old_epoch_deliveries, post_sha) = std::thread::scope(|scope| {
        let (tx_srv3_up, rx_srv3_up) = std::sync::mpsc::channel::<()>();
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);

        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let attempt_idx = Arc::new(AtomicU64::new(0));
            let mut delays = Vec::new();
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let idx = attempt_idx.fetch_add(1, Ordering::Relaxed);
                    if idx == 1 {
                        rx_srv3_up.recv().unwrap();
                    }
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |delay| {
                    delays.push(delay);
                    clk_w.fetch_add(delay, Ordering::Relaxed);
                },
            );
            assert_eq!(outcome.new_epoch, Epoch::new(3));
            let (surf2, _) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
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
            (outcome.attempts, outcome.elapsed_ns, delays, deliveries)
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

        let mut srv3 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 3);
        let _ = tx_srv3_up.send(());
        srv3.step_until_done(&ready);
        let sha = srv3.read_back().expect("epoch 3 scanout");
        let _ = tx_rb.send(());
        let (attempts, virt_ns, delays, deliveries) = h.join().unwrap();
        assert!(srv3.stop().success());
        (attempts, virt_ns, delays, deliveries, sha)
    });

    let wall_us = wall_start.elapsed().as_micros();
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
                ReconnectCalcPlatform::connect(&sock, clk, ReconnectPolicy::host_default());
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
            let sock = sock_path.clone();
            let clk = Arc::clone(&clock);
            let h = scope.spawn(move || {
                let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
                let clk_w = Arc::clone(&clk);
                platform.set_request_feedback(true);
                let outcome = platform.reconnect_with(
                    || {
                        let c = Arc::clone(&clk);
                        HostClientTransport::connect(&sock, move || {
                            MonoTime::from_nanos(c.load(Ordering::Relaxed))
                        })
                        .map_err(|_| TransportError::Closed)
                    },
                    |d| {
                        clk_w.fetch_add(d, Ordering::Relaxed);
                    },
                );
                assert_eq!(outcome.restart_count, 1);
                let (surf2, _) =
                    rebuild_after_surface_lost(&mut shell, &mut platform, surf1, &mut progress);
                assert_eq!(platform.live_surface_count(), 1);
                ready_f.store(true, Ordering::Release);
                let _ = rx_rb.recv();
                (shell, progress, platform, surf2, outcome.elapsed_ns)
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
    let mut srv3 = ServerProcess::spawn(sock_path.clone(), ctrl_path, 3);

    let (sha_e3, virt_2, old_epoch_deliveries, srv3_query) = std::thread::scope(|scope| {
        let ready = Arc::new(AtomicBool::new(false));
        let ready_f = Arc::clone(&ready);
        let (tx_rb, rx_rb) = std::sync::mpsc::channel::<()>();
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _ready_guard = SetOnDrop(Arc::clone(&ready_f));
            let clk_w = Arc::clone(&clk);
            platform.set_request_feedback(true);
            let outcome = platform.reconnect_with(
                || {
                    let c = Arc::clone(&clk);
                    HostClientTransport::connect(&sock, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                |d| {
                    clk_w.fetch_add(d, Ordering::Relaxed);
                },
            );
            assert_eq!(outcome.restart_count, 2);
            assert_eq!(outcome.new_epoch, Epoch::new(3));
            let (surf3, _) =
                rebuild_after_surface_lost(&mut shell, &mut platform, surf2, &mut progress);
            assert_eq!(
                platform.live_surface_count(),
                1,
                "lost surface slots must be reclaimed (0 MAX_SURFACES leak)"
            );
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
            (outcome.elapsed_ns, deliveries)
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
