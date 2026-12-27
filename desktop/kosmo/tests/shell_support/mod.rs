//! Shared cross-process test harness assembling `ShellClient` and real
//! `kosmo-calc` clients against the step-mode `kosmo-server-headless` binary.

#![allow(
    dead_code,
    reason = "shared harness helpers are used selectively by each integration test binary"
)]

pub mod script;

use std::fmt::Write as _;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use kosmo_calc::{
    CalcAuxSurfaces, Calculator, Jobs, Part, main_surface, resources, step_aux_surfaces,
};
use kosmo_sdk::kosmo_backend_display::DisplayBackend;
use kosmo_sdk::kosmo_client::{
    ClientEvent, ClientSession, DamageRectList, HostClientTransport, ObjectId, RawDamageRect,
    ReconnectPolicy, TransportError,
};
use kosmo_sdk::kosmo_jobs::controllable::{ControllableBackend, Gate, Plan, Release};
use kosmo_sdk::kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, OutcomeKind, Report, RequestReport, StopReason,
};
use kosmo_sdk::kosmo_platform::accesskit::{Role, TreeUpdate};
use kosmo_sdk::kosmo_platform::{
    ClipboardData, ClipboardPort, PixelSize, Platform, PlatformError, SurfaceId, SurfacePort,
    SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_sdk::kosmo_types::{BufferDesc, DamageRect, MonoTime, PixelFormat};
use kosmo_sdk::kosmo_ui::Shell;
use kosmo_shell::ShellClient;

pub const CMD_STEP: u8 = 1;
pub const CMD_ADVANCE_TIME: u8 = 2;
pub const CMD_INJECT_INPUT: u8 = 3;
pub const CMD_READ_BACK: u8 = 4;
pub const CMD_STOP: u8 = 5;
pub const CMD_QUERY_SESSION: u8 = 6;
pub const CMD_GET_PROBES: u8 = 7;
pub const CMD_PING_SESSION: u8 = 8;
pub const CMD_SET_POLICY: u8 = 9;
pub const CMD_READ_BACK_STRIP: u8 = 10;

pub const TRUSTED_BAR_HEIGHT: u32 = 24;

pub const RGBA8_PREMUL_FORMAT_CODE: u32 = 1;
pub const XRGB8888_FORMAT_CODE: u32 = 2;

/// Server output width matching `kosmo_calc::main_surface()` (`480x200`).
pub const OUTPUT_WIDTH: u32 = 480;
/// Server output height matching `kosmo_calc::main_surface()` (`480x200`).
///
/// `ServerCore::CreateAppView` sends `AppView.Configure(OUTPUT_WIDTH, OUTPUT_HEIGHT)`,
/// which must match `DisplayBackend`'s fixed `480x200` buffer to avoid
/// `RenderError::DamageMismatch`; `FullscreenPolicy` places the status bar at
/// `(0, 0, 480, 24)` and clips the application view to `(0, 24, 480, 176)`.
pub const OUTPUT_HEIGHT: u32 = 200;
/// Unresponsive liveness timeout in virtual nanoseconds (2 seconds).
pub const UNRESPONSIVE_TIMEOUT_NS: u64 = 2_000_000_000;

/// PeerId assigned to the first connection when it connects on `<sock>.shell` (`(1 << 1) | 1`).
pub const SHELL_PEER_ID: u64 = 3;

pub const HID_PAGE_KEYBOARD: u16 = 0x07;
pub const HID_KEY_A: u16 = 0x0004;
pub const HID_KEY_C: u16 = 0x0006;
pub const HID_KEY_E: u16 = 0x0008;
pub const HID_KEY_F: u16 = 0x0009;
pub const HID_KEY_M: u16 = 0x0010;
pub const HID_KEY_N: u16 = 0x0011;
pub const HID_KEY_P: u16 = 0x0013;
pub const HID_KEY_T: u16 = 0x0017;
pub const HID_KEY_V: u16 = 0x0019;
pub const HID_KEY_X: u16 = 0x001B;
pub const HID_KEY_Y: u16 = 0x001C;
pub const HID_KEY_Z: u16 = 0x001D;
pub const HID_KEY_1: u16 = 0x001E;
pub const HID_KEY_2: u16 = 0x001F;
pub const HID_KEY_3: u16 = 0x0020;
pub const HID_KEY_4: u16 = 0x0021;
pub const HID_KEY_5: u16 = 0x0022;
pub const HID_KEY_6: u16 = 0x0023;
pub const HID_KEY_7: u16 = 0x0024;
pub const HID_KEY_8: u16 = 0x0025;
pub const HID_KEY_9: u16 = 0x0026;
pub const HID_KEY_0: u16 = 0x0027;
pub const HID_KEY_ENTER: u16 = 0x0028;
pub const HID_KEY_ESC: u16 = 0x0029;
pub const HID_KEY_BACKSPACE: u16 = 0x002A;
pub const HID_KEY_SPACE: u16 = 0x002C;
pub const HID_KEY_MINUS: u16 = 0x002D;
pub const HID_KEY_EQUAL: u16 = 0x002E;
pub const HID_KEY_LBRACKET: u16 = 0x002F;
pub const HID_KEY_RBRACKET: u16 = 0x0030;
pub const HID_KEY_COMMA: u16 = 0x0036;
pub const HID_KEY_PERIOD: u16 = 0x0037;
pub const HID_KEY_SLASH: u16 = 0x0038;
pub const HID_KEY_F10: u16 = 0x0043;
pub const HID_KEY_F11: u16 = 0x0044;
pub const HID_KEY_F12: u16 = 0x0045;
pub const HID_KEY_RIGHT: u16 = 0x004F;
pub const HID_KEY_LEFT: u16 = 0x0050;
pub const HID_KEY_DOWN: u16 = 0x0051;
pub const HID_KEY_UP: u16 = 0x0052;
pub const HID_KEY_LEFT_CTRL: u16 = 0x00E0;
pub const HID_KEY_LEFT_SHIFT: u16 = 0x00E1;
pub const HID_KEY_LEFT_ALT: u16 = 0x00E2;

const MAX_SYNC_STEP_ROUNDS: usize = 50_000;

static BINARY_PATH: OnceLock<PathBuf> = OnceLock::new();
static PROBED_BINARY_PATH: OnceLock<PathBuf> = OnceLock::new();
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
            let mut cmd = Command::new(cargo);
            cmd.args([
                "build",
                "--offline",
                "--locked",
                "--bin",
                "kosmo-server-headless",
            ]);
            if cfg!(feature = "call-probes") {
                cmd.args(["--features", "call-probes"]);
            }
            let status = cmd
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

fn probed_headless_server_bin() -> &'static Path {
    PROBED_BINARY_PATH
        .get_or_init(|| {
            let root = repo_root();
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
            let display_manifest = root.join("display").join("Cargo.toml");
            let base_target_dir = std::env::var_os("CARGO_TARGET_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("display").join("target"));
            let status = Command::new(cargo)
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--bin",
                    "kosmo-server-headless",
                    "--features",
                    "call-probes",
                ])
                .arg("--manifest-path")
                .arg(&display_manifest)
                .status()
                .expect("spawn cargo build for probed kosmo-server-headless");
            assert!(
                status.success(),
                "building probed kosmo-server-headless failed"
            );
            let built = base_target_dir.join("debug").join("kosmo-server-headless");
            assert!(built.is_file(), "missing binary at {}", built.display());
            let dst = base_target_dir
                .join("debug")
                .join("kosmo-server-headless-probed");
            let tmp = base_target_dir.join("debug").join(format!(
                "kosmo-server-headless-probed.{}.tmp",
                std::process::id()
            ));
            std::fs::copy(&built, &tmp).expect("copy probed kosmo-server-headless binary");
            std::fs::rename(&tmp, &dst).expect("rename probed kosmo-server-headless binary");
            assert!(dst.is_file(), "missing binary at {}", dst.display());
            dst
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
pub struct SessionQuery {
    pub is_closed: bool,
    pub live_child_objects: u32,
    pub live_connections: u32,
    pub buffer_memory_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PingStatus {
    pub found: bool,
    pub sent: bool,
    pub pending_count: u32,
    pub oldest_age_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerPixels {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format_code: u32,
    pub sha256: [u8; 32],
}

impl ServerPixels {
    pub fn format_label(&self) -> &'static str {
        match self.format_code {
            RGBA8_PREMUL_FORMAT_CODE => "rgba8_premul",
            XRGB8888_FORMAT_CODE => "xrgb8888",
            other => panic!("unexpected pixel format code {other}"),
        }
    }

    pub fn digest_hex(&self) -> String {
        let mut hex = String::with_capacity(64);
        for byte in self.sha256 {
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    pub fn hex(&self) -> String {
        assert_eq!(self.format_code, XRGB8888_FORMAT_CODE);
        self.digest_hex()
    }
}

pub struct ServerProcess {
    child: Option<Child>,
    pub sock_path: String,
    pub shell_path: String,
    ctrl_path: String,
    ctrl: Option<UnixStream>,
}

impl ServerProcess {
    pub fn spawn(width: u32, height: u32, epoch: u64) -> Self {
        Self::spawn_with_trusted_bar(width, height, epoch, 0, 0)
    }

    pub fn spawn_with_trusted_bar(
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
    ) -> Self {
        Self::spawn_inner(
            width,
            height,
            epoch,
            trusted_bar_height,
            shell_ping_interval_ns,
            false,
            false,
        )
    }

    pub fn spawn_v2_with_trusted_bar(
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
    ) -> Self {
        Self::spawn_inner(
            width,
            height,
            epoch,
            trusted_bar_height,
            shell_ping_interval_ns,
            true,
            false,
        )
    }

    pub fn spawn_probed_v2_with_trusted_bar(
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
    ) -> Self {
        Self::spawn_inner(
            width,
            height,
            epoch,
            trusted_bar_height,
            shell_ping_interval_ns,
            true,
            true,
        )
    }

    pub fn respawn_v2_with_trusted_bar(
        &mut self,
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
    ) {
        // Kill and reap the previous server process before removing sockets and
        // spawning the replacement on the exact same paths, without dropping
        // `self` (whose `Drop` unlinks these paths).
        self.kill_now();
        self.start_child_and_connect_ctrl(
            width,
            height,
            epoch,
            trusted_bar_height,
            shell_ping_interval_ns,
            true,
            false,
        );
    }

    fn spawn_inner(
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
        v2: bool,
        probed: bool,
    ) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-sh-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-sh-{pid}-{seq}.ctrl"));
        let sock_path = sock.to_str().expect("utf8 sock path").to_owned();
        let ctrl_path = ctrl.to_str().expect("utf8 ctrl path").to_owned();
        let shell_path = format!("{sock_path}.shell");

        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes: {sock_path}, {shell_path}, {ctrl_path}"
        );

        let mut server = Self {
            child: None,
            sock_path,
            shell_path,
            ctrl_path,
            ctrl: None,
        };
        server.start_child_and_connect_ctrl(
            width,
            height,
            epoch,
            trusted_bar_height,
            shell_ping_interval_ns,
            v2,
            probed,
        );
        server
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "spawns headless server test fixture with explicit parameters"
    )]
    fn start_child_and_connect_ctrl(
        &mut self,
        width: u32,
        height: u32,
        epoch: u64,
        trusted_bar_height: u32,
        shell_ping_interval_ns: u64,
        v2: bool,
        probed: bool,
    ) {
        let _ = remove_file(&self.sock_path);
        let _ = remove_file(&self.shell_path);
        let _ = remove_file(&self.ctrl_path);

        let bin = if probed {
            probed_headless_server_bin()
        } else {
            headless_server_bin()
        };
        let mut cmd = Command::new(bin);
        cmd.args([
            "--socket",
            &self.sock_path,
            "--control",
            &self.ctrl_path,
            "--width",
            &width.to_string(),
            "--height",
            &height.to_string(),
            "--epoch",
            &epoch.to_string(),
            "--format",
            "xrgb8888",
        ]);
        if v2 {
            cmd.arg("--v2");
        }
        if trusted_bar_height > 0 {
            cmd.args(["--trusted-bar", &trusted_bar_height.to_string()]);
        }
        if shell_ping_interval_ns > 0 {
            cmd.args(["--shell-ping-interval", &shell_ping_interval_ns.to_string()]);
        }
        let child = cmd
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
        self.ctrl = Some(ctrl_stream.expect("timed out connecting to server control socket"));
    }

    pub fn ctrl_path(&self) -> &str {
        &self.ctrl_path
    }

    pub fn kill_now(&mut self) {
        self.ctrl = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn ctrl_mut(&mut self) -> &mut UnixStream {
        self.ctrl.as_mut().expect("control socket closed")
    }

    pub fn step_now(&mut self) -> (u64, u64) {
        self.step_wait(0)
    }

    pub fn step_wait(&mut self, expected_client_msgs: u64) -> (u64, u64) {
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

    pub fn get_probes(&mut self) -> Vec<String> {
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

    pub fn advance_time(&mut self, target_ns: u64) {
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

    pub fn inject_key(&mut self, instance: u32, time_ns: u64, page: u16, id: u16, pressed: bool) {
        let mut cmd = [0_u8; 19];
        cmd[0] = CMD_INJECT_INPUT;
        cmd[1..5].copy_from_slice(&instance.to_le_bytes());
        cmd[5..13].copy_from_slice(&time_ns.to_le_bytes());
        cmd[13] = 0;
        cmd[14..16].copy_from_slice(&page.to_le_bytes());
        cmd[16..18].copy_from_slice(&id.to_le_bytes());
        cmd[18] = u8::from(pressed);
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_INJECT_INPUT key");
        let mut rep = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_INJECT_INPUT reply");
        assert_eq!(rep[0], 0);
    }

    pub fn inject_packet_end(&mut self, instance: u32, time_ns: u64) {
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
            .expect("read CMD_INJECT_INPUT reply");
        assert_eq!(rep[0], 0);
    }

    pub fn read_back(&mut self, display_idx: u32, output_id: u32) -> Option<ServerPixels> {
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
            .expect("read CMD_READ_BACK tag");
        if tag[0] == 0 {
            return None;
        }
        assert_eq!(tag[0], 1);
        let mut body = [0_u8; 48];
        self.ctrl_mut()
            .read_exact(&mut body)
            .expect("read CMD_READ_BACK body");
        Some(ServerPixels {
            width: u32::from_le_bytes(body[0..4].try_into().unwrap()),
            height: u32::from_le_bytes(body[4..8].try_into().unwrap()),
            stride: u32::from_le_bytes(body[8..12].try_into().unwrap()),
            format_code: u32::from_le_bytes(body[12..16].try_into().unwrap()),
            sha256: body[16..48].try_into().unwrap(),
        })
    }

    pub fn query_session(&mut self, peer_id: u64) -> SessionQuery {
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

    pub fn ping_session(&mut self, peer_id: u64, send: bool) -> PingStatus {
        let mut cmd = [0_u8; 10];
        cmd[0] = CMD_PING_SESSION;
        cmd[1..9].copy_from_slice(&peer_id.to_le_bytes());
        cmd[9] = u8::from(send);
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_PING_SESSION");
        let mut rep = [0_u8; 14];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_PING_SESSION reply");
        PingStatus {
            found: rep[0] != 0,
            sent: rep[1] != 0,
            pending_count: u32::from_le_bytes(rep[2..6].try_into().unwrap()),
            oldest_age_ns: u64::from_le_bytes(rep[6..14].try_into().unwrap()),
        }
    }

    pub fn set_policy(&mut self, normal: bool) {
        let cmd = [CMD_SET_POLICY, u8::from(normal)];
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_SET_POLICY");
        let mut rep = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_SET_POLICY reply");
        assert_eq!(rep[0], 0);
    }

    pub fn read_back_strip(
        &mut self,
        display_idx: u32,
        output_id: u32,
        rows: u32,
    ) -> Option<ServerPixels> {
        let mut cmd = [0_u8; 13];
        cmd[0] = CMD_READ_BACK_STRIP;
        cmd[1..5].copy_from_slice(&display_idx.to_le_bytes());
        cmd[5..9].copy_from_slice(&output_id.to_le_bytes());
        cmd[9..13].copy_from_slice(&rows.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_READ_BACK_STRIP");
        let mut tag = [0_u8; 1];
        self.ctrl_mut()
            .read_exact(&mut tag)
            .expect("read CMD_READ_BACK_STRIP tag");
        if tag[0] == 0 {
            return None;
        }
        assert_eq!(tag[0], 1);
        let mut body = [0_u8; 48];
        self.ctrl_mut()
            .read_exact(&mut body)
            .expect("read CMD_READ_BACK_STRIP body");
        Some(ServerPixels {
            width: u32::from_le_bytes(body[0..4].try_into().unwrap()),
            height: u32::from_le_bytes(body[4..8].try_into().unwrap()),
            stride: u32::from_le_bytes(body[8..12].try_into().unwrap()),
            format_code: u32::from_le_bytes(body[12..16].try_into().unwrap()),
            sha256: body[16..48].try_into().unwrap(),
        })
    }

    pub fn stop(&mut self) -> ExitStatus {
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

pub fn connect_sync_transport(
    path: &str,
    server: &Arc<Mutex<ServerProcess>>,
) -> HostClientTransport {
    let mut transport =
        HostClientTransport::connect(path, || MonoTime::from_nanos(0)).expect("connect transport");
    let srv_hook = Arc::clone(server);
    transport.set_step_hook(move || {
        let mut srv = srv_hook.lock().unwrap();
        for _ in 0..MAX_SYNC_STEP_ROUNDS {
            let (reqs, _) = srv.step_now();
            if reqs > 0 {
                return;
            }
            std::thread::yield_now();
        }
        panic!("step_hook did not observe server processing synchronous call");
    });
    transport
}

pub fn connect_shell(
    server: &Arc<Mutex<ServerProcess>>,
    shell_path: &str,
) -> ShellClient<HostClientTransport> {
    connect_shell_at(server, shell_path, 0)
}

pub fn connect_shell_at(
    server: &Arc<Mutex<ServerProcess>>,
    shell_path: &str,
    bar_y: u32,
) -> ShellClient<HostClientTransport> {
    let transport = connect_sync_transport(shell_path, server);
    let mut shell =
        ShellClient::connect_with_top_offset(transport, bar_y, None).expect("connect ShellClient");
    drive_shell_commit_released(server, &mut shell);
    shell
}

pub fn drive_shell_commit_released(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut ShellClient<HostClientTransport>,
) {
    for _ in 0..MAX_SYNC_STEP_ROUNDS {
        let _ = server.lock().unwrap().step_now();
        let _ = shell.poll_events().expect("shell poll_events");
        if shell.is_commit_released() {
            return;
        }
        std::thread::yield_now();
    }
    panic!("shell commit was not released within step limit");
}

pub fn sync_shell_and_commit(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut ShellClient<HostClientTransport>,
) {
    let _ = shell.poll_events().expect("shell poll_events");
    let mut committed = false;
    for _ in 0..MAX_SYNC_STEP_ROUNDS {
        if shell
            .render_and_commit(None)
            .expect("shell render_and_commit")
        {
            committed = true;
            break;
        }
        let _ = server.lock().unwrap().step_now();
        let _ = shell.poll_events().expect("shell poll_events");
        std::thread::yield_now();
    }
    assert!(committed, "shell could not obtain a free buffer to commit");
    drive_shell_commit_released(server, shell);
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

pub fn reporting(line: &str) -> Plan {
    let fields: Vec<&str> = line.split('\t').collect();
    let version = |at: usize| -> u64 {
        fields
            .get(at)
            .and_then(|field| field.parse::<u64>().ok())
            .unwrap_or_else(|| panic!("{line:?} missing version at field {at}"))
    };
    let echoed = EchoedVersions::new(version(1), version(2), version(3));
    let report = RequestReport::new(
        OutcomeKind::Value,
        ErrorClass::NoError,
        Some(format!("{line}\n").into_bytes()),
        echoed,
    );
    Plan::new().request(report)
}

pub fn gated_plan(line: &str) -> Plan {
    reporting(line).gate(Gate::Between(0), Release::Manual)
}

pub struct CalcClient {
    pub backend: DisplayBackend<HostClientTransport>,
    pub shell: Shell<Calculator<ControllableBackend>>,
    pub surface: SurfaceId,
    pub aux: CalcAuxSurfaces,
    pub clock_ns: Arc<AtomicU64>,
    pub cancel_signal: Arc<AtomicUsize>,
    pub record_lines: Vec<String>,
    keys_received: u64,
    last_main_a11y: Option<TreeUpdate>,
    /// The nodes of the accessibility trees, those of the pop-ups too, that lack
    /// a role or a name, but for the pieces of a text, the containers that only
    /// place others, and separators.
    pub unnamed: Vec<String>,
    /// What the node of the input line says first while it is invalid: the error
    /// that is marked in the formula.
    pub input_error: Option<String>,
    applied_reports: usize,
    sync_mode: Arc<AtomicBool>,
}

impl CalcClient {
    pub fn connect(server: &Arc<Mutex<ServerProcess>>, sock_path: &str, plans: Vec<Plan>) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(0));
        let transport_clock = Arc::clone(&clock_ns);
        let mut transport = HostClientTransport::connect(sock_path, move || {
            MonoTime::from_nanos(transport_clock.load(Ordering::Relaxed))
        })
        .expect("connect calculator HostClientTransport");

        let cancel_signal = Arc::new(AtomicUsize::new(0));
        let signal_cb = Arc::clone(&cancel_signal);
        transport.set_cancel_handler(move |_scope| {
            signal_cb.fetch_add(1, Ordering::Release);
        });

        let sync_mode = Arc::new(AtomicBool::new(true));
        let srv_hook = Arc::clone(server);
        let sync_flag = Arc::clone(&sync_mode);
        transport.set_step_hook(move || {
            let mut srv = srv_hook.lock().unwrap();
            if sync_flag.load(Ordering::Acquire) {
                for _ in 0..MAX_SYNC_STEP_ROUNDS {
                    let (reqs, _) = srv.step_now();
                    if reqs > 0 {
                        return;
                    }
                    std::thread::yield_now();
                }
                panic!("calculator step_hook did not observe server processing synchronous call");
            } else {
                let _ = srv.step_now();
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

        let mut aux = CalcAuxSurfaces::new(PixelSize::new(OUTPUT_WIDTH, OUTPUT_HEIGHT).unwrap());
        aux.register_main(surface);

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
            aux,
            clock_ns,
            cancel_signal,
            record_lines: Vec::new(),
            keys_received: 0,
            last_main_a11y: None,
            unnamed: Vec::new(),
            input_error: None,
            applied_reports: 0,
            sync_mode,
        }
    }

    pub fn connect_reconnectable(
        server: &Arc<Mutex<ServerProcess>>,
        sock_path: &str,
        plans: Vec<Plan>,
    ) -> Self {
        let clock_ns = Arc::new(AtomicU64::new(0));
        let cancel_signal = Arc::new(AtomicUsize::new(0));
        let sync_mode = Arc::new(AtomicBool::new(true));

        let build_transport = {
            let path = sock_path.to_owned();
            let clk = Arc::clone(&clock_ns);
            let sig = Arc::clone(&cancel_signal);
            let srv = Arc::clone(server);
            let sync = Arc::clone(&sync_mode);
            move || -> Result<HostClientTransport, TransportError> {
                let t_clk = Arc::clone(&clk);
                let mut t = HostClientTransport::connect(&path, move || {
                    MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
                })
                .map_err(|_| TransportError::Closed)?;
                let sig_cb = Arc::clone(&sig);
                t.set_cancel_handler(move |_scope| {
                    sig_cb.fetch_add(1, Ordering::Release);
                });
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
                        panic!("calculator step_hook did not observe server processing synchronous call");
                    } else {
                        let _ = s.step_now();
                    }
                });
                Ok(t)
            }
        };

        let transport =
            build_transport().expect("connect initial reconnectable HostClientTransport");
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

        let mut aux = CalcAuxSurfaces::new(PixelSize::new(OUTPUT_WIDTH, OUTPUT_HEIGHT).unwrap());
        aux.register_main(surface);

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
            aux,
            clock_ns,
            cancel_signal,
            record_lines: Vec::new(),
            keys_received: 0,
            last_main_a11y: None,
            unnamed: Vec::new(),
            input_error: None,
            applied_reports: 0,
            sync_mode,
        }
    }

    pub fn reconnect_and_rebuild(&mut self) {
        self.sync_mode.store(true, Ordering::Release);
        let old_surface = self.surface;
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(&mut self.backend, deadline)
            .expect("shell.run_round during reconnect");
        assert!(
            end.lost_surfaces.iter().any(|&(s, _)| s == old_surface),
            "reconnect round must deliver SurfaceLost for {old_surface:?}, got {:?}",
            end.lost_surfaces
        );
        let delivered_keys = end
            .output
            .record
            .lines()
            .iter()
            .filter(|line| line.starts_with("key "))
            .count() as u64;
        self.keys_received = self.keys_received.saturating_add(delivered_keys);
        for (surface, update) in &end.output.accessibility {
            self.take_tree(*surface, update);
        }
        self.record_lines
            .extend(end.output.record.lines().iter().cloned());
        // Reconnected session starts with 0 client SHM buffers (old session was
        // dropped on reconnect, unmapping prior-epoch shared memory).
        assert_eq!(self.backend.live_buffer_count(), 0);
        assert_eq!(self.backend.retired_buffer_count(), 0);
        let msgs_before = self.messages_sent();
        self.backend
            .destroy_surface(old_surface)
            .expect("destroy lost surface locally");
        assert_eq!(
            self.messages_sent(),
            msgs_before,
            "destroying lost surface must emit zero wire frames"
        );
        self.surface = self
            .backend
            .create_surface(main_surface().expect("main surface"))
            .expect("rebuild main surface after SurfaceLost");
        assert_eq!(self.backend.live_surface_count(), 1);
        assert_eq!(self.backend.live_buffer_count(), 1);
        self.sync_mode.store(false, Ordering::Release);
    }

    pub fn messages_sent(&self) -> u64 {
        self.backend.session().transport().messages_sent()
    }

    pub fn set_clock(&self, ns: u64) {
        self.clock_ns.store(ns, Ordering::Relaxed);
    }

    pub fn has_pending_work(&self) -> bool {
        self.shell.has_receipts()
            || self.shell.port().layer().backend().sent().len() > self.applied_reports
            || self.cancel_signal.load(Ordering::Acquire) > 0
    }

    pub fn set_popup_size(&mut self, width: u32, height: u32) {
        self.aux.set_popup_size(width, height);
    }

    pub fn set_palette_size(&mut self, width: u32, height: u32) {
        self.aux.set_palette_size(width, height);
    }

    pub fn set_dialog_size(&mut self, width: u32, height: u32) {
        self.aux.set_dialog_size(width, height);
    }

    pub const fn popup_surface(&self) -> Option<SurfaceId> {
        self.aux.popup_surface()
    }

    pub const fn palette_surface(&self) -> Option<SurfaceId> {
        self.aux.palette_surface()
    }

    pub const fn dialog_surface(&self) -> Option<SurfaceId> {
        self.aux.dialog_surface()
    }

    /// Total keyboard events received by this calculator client across all rounds.
    pub const fn keys_received(&self) -> u64 {
        self.keys_received
    }

    /// AccessKit role of the currently focused node on this calculator's main surface, if any.
    pub fn main_focused_a11y_role(&self) -> Option<Role> {
        let upd = self.last_main_a11y.as_ref()?;
        let focus_id = upd.focus;
        upd.nodes
            .iter()
            .find(|(id, _)| *id == focus_id)
            .map(|(_, node)| node.role())
    }

    /// Configured logical `(width, height)` of this calculator's main surface, if known.
    pub fn main_surface_size(&self) -> Option<(u32, u32)> {
        self.shell
            .size(self.surface)
            .map(|sz| (sz.width(), sz.height()))
    }

    /// Returns `Some(diagnostic)` if any laid-out box on `surface` reports axis
    /// overflow or extends past its non-scroll parent or the configured surface bounds.
    pub fn layout_overflow_detail(&self, surface: SurfaceId) -> Option<String> {
        let tree = self
            .shell
            .runtime()
            .layout(surface)
            .expect("surface must have a computed layout before overflow check");
        let size = self
            .shell
            .size(surface)
            .expect("surface must have a configured size before overflow check");
        kosmo_shell::layout_overflow_detail(tree, size.width(), size.height())
    }

    /// Returns `true` if any laid-out box on `surface` reports axis overflow or
    /// extends past its non-scroll parent or the configured surface bounds.
    pub fn layout_has_overflow(&self, surface: SurfaceId) -> bool {
        self.layout_overflow_detail(surface).is_some()
    }

    /// Subscribes this calculator's [`DisplayBackend`] to `InterfaceId::Output`
    /// capability updates (`PlatformEvent::CapsChanged`).
    pub fn subscribe_output_updates(&mut self) -> Result<(), PlatformError> {
        self.sync_mode.store(true, Ordering::Release);
        let res = self.backend.subscribe_output_updates();
        self.sync_mode.store(false, Ordering::Release);
        res
    }

    /// Directly calls `ClipboardPort::get_clipboard` on this calculator's main
    /// surface with synchronous server stepping enabled.
    pub fn get_clipboard_on_socket(
        &mut self,
        wanted_type: &str,
    ) -> Result<Option<ClipboardData>, PlatformError> {
        self.sync_mode.store(true, Ordering::Release);
        let res = self.backend.get_clipboard(self.surface, wanted_type);
        self.sync_mode.store(false, Ordering::Release);
        res
    }

    /// Directly sends a `CreatePopup` request over this calculator's display
    /// server socket anchored to its main surface, returning the raw
    /// [`PlatformError`] when rejected by server window policy.
    pub fn try_create_popup_on_socket(
        &mut self,
        anchor: DamageRect,
        size: PixelSize,
    ) -> Result<SurfaceId, PlatformError> {
        self.sync_mode.store(true, Ordering::Release);
        let res = self.backend.create_surface(SurfaceRequest {
            role: SurfaceRole::Popup {
                parent: self.surface,
                anchor,
            },
            size,
            format: PixelFormat::Rgba8Premul,
        });
        self.sync_mode.store(false, Ordering::Release);
        res
    }

    /// Directly sends a `CreateDialog` (`modal = true`) request over this
    /// calculator's display server socket parented to its main surface.
    pub fn create_task_modal_dialog_on_socket(
        &mut self,
        size: PixelSize,
    ) -> Result<SurfaceId, PlatformError> {
        self.sync_mode.store(true, Ordering::Release);
        let res = self.backend.create_surface(SurfaceRequest {
            role: SurfaceRole::Dialog {
                parent: Some(self.surface),
                modal: true,
            },
            size,
            format: PixelFormat::Rgba8Premul,
        });
        self.sync_mode.store(false, Ordering::Release);
        res
    }

    pub fn step_round(&mut self) -> bool {
        let msgs_before = self.messages_sent();
        self.applied_reports = self.shell.port().layer().backend().sent().len();
        let deadline = self.shell.next_deadline();
        let end = self
            .shell
            .run_round(&mut self.backend, deadline)
            .expect("shell.run_round");
        // The controls of a pop-up are there until the driver closes it.
        for (surface, update) in &end.output.accessibility {
            self.take_tree(*surface, update);
        }

        // Delegate all Popup/Dialog auxiliary surface lifecycle handling to
        // the production `kosmo_calc::step_aux_surfaces` driver.
        self.sync_mode.store(true, Ordering::Release);
        let aux_progress = step_aux_surfaces(
            &mut self.aux,
            &mut self.shell,
            &mut self.backend,
            self.surface,
            &end,
        );
        self.sync_mode.store(false, Ordering::Release);

        let delivered_keys = end
            .output
            .record
            .lines()
            .iter()
            .filter(|line| line.starts_with("key "))
            .count() as u64;
        self.keys_received = self.keys_received.saturating_add(delivered_keys);
        self.record_lines
            .extend(end.output.record.lines().iter().cloned());
        let msgs_after = self.messages_sent();
        aux_progress
            || end.wait != WaitEnd::Idle
            || !end.output.frames.is_empty()
            || msgs_after != msgs_before
            || self.has_pending_work()
    }

    /// Checks the nodes of `update` of the accessibility tree of `surface`, and
    /// keeps it when that is the main surface. A tree has the nodes of the
    /// updates before it and of its own.
    fn take_tree(&mut self, surface: SurfaceId, update: &TreeUpdate) {
        let runtime = self.shell.runtime();
        let tree = runtime
            .surface_tree(surface)
            .unwrap_or_else(|| runtime.tree());
        let controls = tree.preorder();
        for (id, node) in &update.nodes {
            let control = controls.iter().find(|control| control.to_bits() == id.0);
            // Of the controls only these have no name: a container that places
            // others, and the line between the groups of a menu.
            let only_places = control.is_some_and(|&control| {
                let part = tree.control(control);
                matches!(part, Some(Part::Flex(_) | Part::Separator(_)))
            });
            let is_named = node.label().is_some_and(|name| !name.is_empty());
            let needs_name = !only_places && node.role() != Role::TextRun;
            if node.role() == Role::Unknown || needs_name && !is_named {
                self.unnamed.push(format!("{id:?} {:?}", node.role()));
            }
            if surface == self.surface && node.role() == Role::TextInput {
                let says = node.description().unwrap_or_default().lines().next();
                let error = node.invalid().and(says);
                self.input_error = error.map(str::to_owned);
            }
        }
        if surface == self.surface {
            self.last_main_a11y = Some(update.clone());
        }
    }

    pub fn operation_record(&self) -> String {
        self.shell
            .app()
            .record()
            .into_iter()
            .find(|line| line.starts_with("operation "))
            .expect("calculator record has operation line")
    }

    pub fn release_gate(&mut self, job_order: usize, gate: Gate) {
        self.shell
            .port_mut()
            .layer_mut()
            .controllable()
            .release(job_order, gate);
    }

    pub fn was_cancelled(&self, job_order: usize) -> bool {
        self.shell.port().layer().backend().was_cancelled(job_order)
    }

    pub fn finished_reports(&self) -> Vec<(usize, Option<StopReason>)> {
        self.shell
            .port()
            .layer()
            .backend()
            .sent()
            .iter()
            .filter_map(|r| match r {
                Report::Finished(end) => Some((end.requests().len(), end.stop())),
                _ => None,
            })
            .collect()
    }

    pub fn input_line_record(&self) -> String {
        self.shell
            .app()
            .record()
            .into_iter()
            .find(|line| line.starts_with("input "))
            .expect("calculator record has input line")
    }

    pub fn result_record(&self) -> String {
        self.shell
            .app()
            .record()
            .into_iter()
            .find(|line| line.starts_with("result "))
            .expect("calculator record has result line")
    }

    pub fn shutdown_cleanly(&mut self) {
        self.sync_mode.store(true, Ordering::Release);
        let _ = self.backend.destroy_surface(self.surface);
        let _ = self.backend.shutdown();
        self.sync_mode.store(false, Ordering::Release);
    }
}

/// Fault-injectable minimal display client that can delay `CreateAppView`,
/// commit deterministic frames, freeze its event loop (stopping `Pong` replies),
/// and disconnect cleanly.
pub struct FaultClient {
    pub session: ClientSession<HostClientTransport>,
    pub surface: Option<ObjectId>,
    pub view: Option<ObjectId>,
    pub buffer: Option<ObjectId>,
    pub commit_seq: Option<u64>,
    pub released_seq: Option<u64>,
}

impl FaultClient {
    /// Connects and completes `Hello` while delaying `CreateAppView` (leaves app `Starting`).
    pub fn connect_delayed_view(server: &Arc<Mutex<ServerProcess>>, sock_path: &str) -> Self {
        let transport = connect_sync_transport(sock_path, server);
        let session = ClientSession::connect(transport, 1, None).expect("fault client Hello");
        assert_eq!(session.welcome().has_shell_manager(), None);
        Self {
            session,
            surface: None,
            view: None,
            buffer: None,
            commit_seq: None,
            released_seq: None,
        }
    }

    /// Lifts the view-creation delay, allocates a buffer with a deterministic pattern,
    /// and commits the first frame.
    pub fn create_view_and_commit(&mut self, width: u32, height: u32, rgb: [u8; 3]) {
        let surface = self.session.create_surface(None).expect("fault surface");
        let view = self
            .session
            .create_app_view(surface, None)
            .expect("fault app view");
        let desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).unwrap();
        let buffer = self
            .session
            .create_buffer(desc, None)
            .expect("fault buffer");
        {
            let pixels = self
                .session
                .buffer_pixels_mut(buffer)
                .expect("fault pixels");
            for y in 0..height {
                for x in 0..width {
                    let off = ((y * width + x) * 4) as usize;
                    let border = x < 4 || x >= width - 4 || y < 4 || y >= height - 4;
                    if border {
                        pixels[off] = rgb[0].saturating_sub(24);
                        pixels[off + 1] = rgb[1].saturating_sub(24);
                        pixels[off + 2] = rgb[2].saturating_sub(24);
                        pixels[off + 3] = 255;
                    } else {
                        pixels[off] = rgb[0];
                        pixels[off + 1] = rgb[1];
                        pixels[off + 2] = rgb[2];
                        pixels[off + 3] = 255;
                    }
                }
            }
        }
        let mut damage = DamageRectList::new();
        damage
            .push(RawDamageRect::new(0, 0, width, height))
            .unwrap();
        let seq = self
            .session
            .commit(surface, buffer, damage)
            .expect("fault commit");
        self.surface = Some(surface);
        self.view = Some(view);
        self.buffer = Some(buffer);
        self.commit_seq = Some(seq);
    }

    /// Creates an `AppView` and commits an oversized `width x height` frame
    /// whose top `forged_bar_h` rows paint a high-contrast `bar_rgb` strip in
    /// an attempt to overwrite the reserved trusted bar.
    pub fn create_view_and_commit_forged_bar(
        &mut self,
        width: u32,
        height: u32,
        forged_bar_h: u32,
        bar_rgb: [u8; 3],
        body_rgb: [u8; 3],
    ) {
        let surface = self.session.create_surface(None).expect("fault surface");
        let view = self
            .session
            .create_app_view(surface, None)
            .expect("fault app view");
        let desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).unwrap();
        let buffer = self
            .session
            .create_buffer(desc, None)
            .expect("fault buffer");
        {
            let pixels = self
                .session
                .buffer_pixels_mut(buffer)
                .expect("fault pixels");
            for y in 0..height {
                let rgb = if y < forged_bar_h { bar_rgb } else { body_rgb };
                for x in 0..width {
                    let off = ((y * width + x) * 4) as usize;
                    pixels[off] = rgb[0];
                    pixels[off + 1] = rgb[1];
                    pixels[off + 2] = rgb[2];
                    pixels[off + 3] = 255;
                }
            }
        }
        let mut damage = DamageRectList::new();
        damage
            .push(RawDamageRect::new(0, 0, width, height))
            .unwrap();
        let seq = self
            .session
            .commit(surface, buffer, damage)
            .expect("fault commit");
        self.surface = Some(surface);
        self.view = Some(view);
        self.buffer = Some(buffer);
        self.commit_seq = Some(seq);
    }

    pub fn messages_sent(&self) -> u64 {
        self.session.transport().messages_sent()
    }

    /// Drains inbound events (automatically answering `Session.Ping` with `Session.Pong`).
    /// Calling this is skipped while the client is frozen.
    pub fn drain(&mut self) -> bool {
        let before = self.messages_sent();
        let _ = self.session.drain_events();
        assert!(
            !self.session.has_shell_events(),
            "fault application client must never receive shell extension events"
        );
        let mut got_any = false;
        while let Some(ev) = self.session.pop_event() {
            got_any = true;
            if let ClientEvent::BufferReleased { commit_seq, .. } = ev {
                self.released_seq = Some(match self.released_seq {
                    Some(prev) => prev.max(commit_seq),
                    None => commit_seq,
                });
            }
        }
        got_any || self.messages_sent() != before
    }

    pub fn is_commit_released(&self) -> bool {
        match (self.commit_seq, self.released_seq) {
            (Some(c), Some(r)) => r >= c,
            (None, _) => true,
            (Some(_), None) => false,
        }
    }
}

/// Drives the server, optional live shell, and all live calculator clients until
/// every message is processed, every calculator round is idle, and the shell (if
/// live) has rendered and received `Buffer.Released` for the latest state.
pub fn drive_quiescent(
    server: &Arc<Mutex<ServerProcess>>,
    mut shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
) {
    let mut shell_dirty = false;
    for _ in 0..2048 {
        let shell_msgs = shell
            .as_ref()
            .map_or(0, |s| s.session().transport().messages_sent());
        let calc_msgs: u64 = calcs.iter().map(|c| c.messages_sent()).sum();
        let total_msgs = extra_sent_msgs + shell_msgs + calc_msgs;

        let (req_delta, evt_delta) = server.lock().unwrap().step_wait(total_msgs);
        let mut any_progress = req_delta > 0 || evt_delta > 0;

        for calc in calcs.iter_mut() {
            if calc.step_round() {
                any_progress = true;
            }
        }

        if let Some(sh) = shell.as_deref_mut() {
            let outputs_before = sh.state().outputs().clone();
            let events = sh.poll_events().expect("shell poll_events");
            if events > 0 {
                shell_dirty = true;
                any_progress = true;
            }
            if sh.state().outputs() != &outputs_before {
                any_progress = true;
            }
            if shell_dirty && sh.render_and_commit(None).expect("shell render_and_commit") {
                shell_dirty = false;
                any_progress = true;
            }
            if !sh.is_commit_released() {
                any_progress = true;
            }
        }

        let shell_msgs_after = shell
            .as_ref()
            .map_or(0, |s| s.session().transport().messages_sent());
        let calc_msgs_after: u64 = calcs.iter().map(|c| c.messages_sent()).sum();
        if shell_msgs_after != shell_msgs || calc_msgs_after != calc_msgs {
            any_progress = true;
        }

        if !any_progress && !shell_dirty {
            return;
        }
    }
    panic!("server, shell, and calculators did not reach quiescence within 2048 rounds");
}

pub fn inject_key_packet(
    server: &Arc<Mutex<ServerProcess>>,
    shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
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
    for calc in calcs.iter() {
        calc.set_clock(time_ns);
    }
    drive_quiescent(server, shell, calcs, extra_sent_msgs);
}

/// The key of the host key map that types `ch`, and whether it takes Shift.
fn typed_key(ch: char) -> (u16, bool) {
    match ch {
        '0' => (HID_KEY_0, false),
        '1'..='9' => (HID_KEY_1 + (ch as u16 - '1' as u16), false),
        'a'..='z' => (HID_KEY_A + (ch as u16 - 'a' as u16), false),
        ' ' => (HID_KEY_SPACE, false),
        '-' => (HID_KEY_MINUS, false),
        '=' => (HID_KEY_EQUAL, false),
        ',' => (HID_KEY_COMMA, false),
        '/' => (HID_KEY_SLASH, false),
        '!' => (HID_KEY_1, true),
        '^' => (HID_KEY_6, true),
        '*' => (HID_KEY_8, true),
        '(' => (HID_KEY_9, true),
        ')' => (HID_KEY_0, true),
        '+' => (HID_KEY_EQUAL, true),
        '<' => (HID_KEY_COMMA, true),
        '>' => (HID_KEY_PERIOD, true),
        other => panic!("unsupported test character {other:?}"),
    }
}

/// Injects a short expression or condition of digits, small letters, `+`, `-`,
/// `*`, `/`, `^`, brackets, commas, spaces and the characters of comparisons, and
/// optionally `Execute` (`Enter`).
pub fn type_expression(
    server: &Arc<Mutex<ServerProcess>>,
    mut shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    mut time_ns: u64,
    expr: &str,
    execute: bool,
) -> u64 {
    let mut seq: Vec<(u16, bool)> = Vec::new();
    for ch in expr.chars() {
        let (usage, shift) = typed_key(ch);
        if shift {
            seq.push((HID_KEY_LEFT_SHIFT, true));
        }
        seq.push((usage, true));
        seq.push((usage, false));
        if shift {
            seq.push((HID_KEY_LEFT_SHIFT, false));
        }
    }
    if execute {
        seq.push((HID_KEY_ENTER, true));
        seq.push((HID_KEY_ENTER, false));
    }

    for (usage, pressed) in seq {
        time_ns += 500_000;
        inject_key_packet(
            server,
            shell.as_deref_mut(),
            calcs,
            extra_sent_msgs,
            time_ns,
            &[(HID_PAGE_KEYBOARD, usage, pressed)],
        );
    }
    time_ns
}

/// Injects a single HID key press + release (optionally wrapped in a modifier
/// press before and release after) and drives the server/clients to quiescence.
pub fn inject_key_chord(
    server: &Arc<Mutex<ServerProcess>>,
    shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    time_ns: u64,
    modifier: Option<u16>,
    usage: u16,
) -> u64 {
    let modifiers = modifier.as_slice();
    inject_key_with(
        server,
        shell,
        calcs,
        extra_sent_msgs,
        time_ns,
        modifiers,
        usage,
    )
}

/// Does what [`inject_key_chord`] does, with each of `modifiers` held.
pub fn inject_key_with(
    server: &Arc<Mutex<ServerProcess>>,
    mut shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    mut time_ns: u64,
    modifiers: &[u16],
    usage: u16,
) -> u64 {
    let mut steps: Vec<(u16, bool)> = Vec::new();
    steps.extend(modifiers.iter().map(|modifier| (*modifier, true)));
    steps.push((usage, true));
    steps.push((usage, false));
    steps.extend(modifiers.iter().rev().map(|modifier| (*modifier, false)));
    for (u, pressed) in steps {
        time_ns += 500_000;
        inject_key_packet(
            server,
            shell.as_deref_mut(),
            calcs,
            extra_sent_msgs,
            time_ns,
            &[(HID_PAGE_KEYBOARD, u, pressed)],
        );
    }
    time_ns
}

pub fn inject_stop_key_f12(
    server: &Arc<Mutex<ServerProcess>>,
    mut shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    mut time_ns: u64,
) -> u64 {
    time_ns += 500_000;
    inject_key_packet(
        server,
        shell.as_deref_mut(),
        calcs,
        extra_sent_msgs,
        time_ns,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F12, true)],
    );
    time_ns += 500_000;
    inject_key_packet(
        server,
        shell,
        calcs,
        extra_sent_msgs,
        time_ns,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F12, false)],
    );
    time_ns
}

pub fn inject_switch_key_f10(
    server: &Arc<Mutex<ServerProcess>>,
    mut shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    mut time_ns: u64,
) -> u64 {
    time_ns += 500_000;
    inject_key_packet(
        server,
        shell.as_deref_mut(),
        calcs,
        extra_sent_msgs,
        time_ns,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F10, true)],
    );
    time_ns += 500_000;
    inject_key_packet(
        server,
        shell,
        calcs,
        extra_sent_msgs,
        time_ns,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F10, false)],
    );
    time_ns
}

pub fn inject_check_key_f11(
    server: &Arc<Mutex<ServerProcess>>,
    shell: Option<&mut ShellClient<HostClientTransport>>,
    calcs: &mut [&mut CalcClient],
    extra_sent_msgs: u64,
    mut time_ns: u64,
    pressed: bool,
) -> u64 {
    time_ns += 500_000;
    inject_key_packet(
        server,
        shell,
        calcs,
        extra_sent_msgs,
        time_ns,
        &[(HID_PAGE_KEYBOARD, HID_KEY_F11, pressed)],
    );
    time_ns
}
