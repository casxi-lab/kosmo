//! Cross-process headless shell script tests driving `kosmo-shell` over
//! `HostClientTransport` against the step-mode `kosmo-server-headless` binary.
//!
//! Each checked-in script under `tests/scripts/` is executed twice in two
//! independent fresh `kosmo-server-headless` child processes (`<sock>` for
//! application clients and `<sock>.shell` for the privileged shell client) and
//! verified byte-for-byte against its checked-in view model record and
//! server-composited scanout pixel digests.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use kosmo_client::{
    ClientEvent, ClientSession, DamageRectList, HostClientTransport, ObjectId, RawDamageRect,
};
use kosmo_sdk::kosmo_types::{BufferDesc, MonoTime, PixelFormat};
use kosmo_shell::{
    AppLifecycleState, ClockDisplay, MockStatusSource, NoticePriority, NotificationInput,
    PowerPlaceholder, ShellClient,
};

const CMD_STEP: u8 = 1;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;

const XRGB8888_FORMAT_CODE: u32 = 2;
const MAX_STEP_ROUNDS: usize = 50_000;

static BINARY_PATH: OnceLock<PathBuf> = OnceLock::new();
static SOCKET_SEQ: AtomicU64 = AtomicU64::new(1);

const FIRST_SCREEN_SCRIPT: &str = include_str!("scripts/first-screen-launch.script");
const FIRST_SCREEN_RECORD: &str = include_str!("data/first-screen-launch.record");
const FIRST_SCREEN_PIXELS: &str = include_str!("data/first-screen-launch.pixels");

const MULTI_APP_SCRIPT: &str = include_str!("scripts/multi-app-switch.script");
const MULTI_APP_RECORD: &str = include_str!("data/multi-app-switch.record");
const MULTI_APP_PIXELS: &str = include_str!("data/multi-app-switch.pixels");

const LIFECYCLE_SCRIPT: &str = include_str!("scripts/lifecycle-transitions.script");
const LIFECYCLE_RECORD: &str = include_str!("data/lifecycle-transitions.record");
const LIFECYCLE_PIXELS: &str = include_str!("data/lifecycle-transitions.pixels");

const STATUS_AREA_SCRIPT: &str = include_str!("scripts/status-area-updates.script");
const STATUS_AREA_RECORD: &str = include_str!("data/status-area-updates.record");
const STATUS_AREA_PIXELS: &str = include_str!("data/status-area-updates.pixels");

const NOTIFICATIONS_SCRIPT: &str = include_str!("scripts/notifications-lifecycle.script");
const NOTIFICATIONS_RECORD: &str = include_str!("data/notifications-lifecycle.record");
const NOTIFICATIONS_PIXELS: &str = include_str!("data/notifications-lifecycle.pixels");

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
struct ServerPixels {
    width: u32,
    height: u32,
    stride: u32,
    format_code: u32,
    sha256: [u8; 32],
}

impl ServerPixels {
    fn format_line(self, checkpoint: &str) -> String {
        assert_eq!(self.format_code, XRGB8888_FORMAT_CODE);
        let mut hex = String::with_capacity(64);
        for byte in self.sha256 {
            let _ = write!(&mut hex, "{byte:02x}");
        }
        format!(
            "checkpoint {checkpoint} pixels {}x{} stride={} xrgb8888 sha256={hex}",
            self.width, self.height, self.stride
        )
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
    fn spawn(width: u32, height: u32, epoch: u64, format: &str) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-shs-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-shs-{pid}-{seq}.ctrl"));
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
                format,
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
        for _ in 0..5_000_000 {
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
                    std::thread::yield_now();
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

fn connect_transport(path: &str, server: &Arc<Mutex<ServerProcess>>) -> HostClientTransport {
    let mut transport =
        HostClientTransport::connect(path, || MonoTime::from_nanos(0)).expect("connect transport");
    let srv_hook = Arc::clone(server);
    transport.set_step_hook(move || {
        let mut srv = srv_hook.lock().unwrap();
        for _ in 0..MAX_STEP_ROUNDS {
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

struct AppClient {
    session: ClientSession<HostClientTransport>,
    _surface: ObjectId,
    _view: ObjectId,
    _buffer: ObjectId,
    commit_seq: u64,
    released_seq: Option<u64>,
}

impl AppClient {
    fn connect_and_commit(
        sock_path: &str,
        server: &Arc<Mutex<ServerProcess>>,
        width: u32,
        height: u32,
        rgb: [u8; 3],
    ) -> Self {
        let transport = connect_transport(sock_path, server);
        let mut session = ClientSession::connect(transport, 1, None).expect("app Hello");
        assert_eq!(session.welcome().has_shell_manager(), None);

        let surface = session.create_surface(None).expect("app surface");
        let view = session.create_app_view(surface, None).expect("app view");
        let desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).unwrap();
        let buffer = session.create_buffer(desc, None).expect("app buffer");

        {
            let pixels = session.buffer_pixels_mut(buffer).expect("app pixels");
            for y in 0..height {
                for x in 0..width {
                    let offset = ((y * width + x) * 4) as usize;
                    let is_border = x < 4 || x >= width - 4 || y < 4 || y >= height - 4;
                    if is_border {
                        pixels[offset] = rgb[0].saturating_sub(24);
                        pixels[offset + 1] = rgb[1].saturating_sub(24);
                        pixels[offset + 2] = rgb[2].saturating_sub(24);
                        pixels[offset + 3] = 255;
                    } else {
                        pixels[offset] = rgb[0];
                        pixels[offset + 1] = rgb[1];
                        pixels[offset + 2] = rgb[2];
                        pixels[offset + 3] = 255;
                    }
                }
            }
        }

        let mut damage = DamageRectList::new();
        damage
            .push(RawDamageRect::new(0, 0, width, height))
            .unwrap();
        let commit_seq = session.commit(surface, buffer, damage).expect("app commit");

        Self {
            session,
            _surface: surface,
            _view: view,
            _buffer: buffer,
            commit_seq,
            released_seq: None,
        }
    }

    fn drain(&mut self) {
        let _ = self.session.drain_events();
        assert!(
            !self.session.has_shell_events(),
            "application client must never receive shell extension events"
        );
        while let Some(ev) = self.session.pop_event() {
            if let ClientEvent::BufferReleased { commit_seq, .. } = ev {
                self.released_seq = Some(match self.released_seq {
                    Some(prev) => prev.max(commit_seq),
                    None => commit_seq,
                });
            }
        }
    }

    fn is_released(&self) -> bool {
        self.released_seq.is_some_and(|r| r >= self.commit_seq)
    }
}

#[derive(Debug)]
enum ScriptCommand {
    Launch(String),
    ConnectApp {
        id: String,
        rgb: [u8; 3],
    },
    Activate(String),
    MarkUnresponsive(String),
    DisconnectApp(String),
    StatusClock(ClockDisplay),
    StatusJobs(u32),
    StatusPower(PowerPlaceholder),
    Notify {
        priority: NoticePriority,
        timestamp_ns: u64,
        source: String,
        title: String,
        body: String,
    },
    DismissNotice {
        id: u64,
        expected: bool,
    },
    Checkpoint(String),
}

struct ParsedScript {
    width: u32,
    height: u32,
    format: String,
    commands: Vec<ScriptCommand>,
}

fn parse_script(source: &str) -> ParsedScript {
    let mut width = None;
    let mut height = None;
    let mut format = None;
    let mut commands = Vec::new();

    for (line_no, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("notify ") {
            let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
            assert_eq!(
                fields.len(),
                3,
                "notify expects '<priority> <ts_ns> <source> | <title> | <body>' at line {}",
                line_no + 1
            );
            let header: Vec<&str> = fields[0].split_whitespace().collect();
            assert_eq!(
                header.len(),
                3,
                "notify header expects '<priority> <ts_ns> <source>' at line {}",
                line_no + 1
            );
            let priority = match header[0] {
                "info" => NoticePriority::Info,
                "warning" => NoticePriority::Warning,
                "urgent" => NoticePriority::Urgent,
                other => panic!("unknown notify priority {other:?} at line {}", line_no + 1),
            };
            let timestamp_ns = header[1].parse::<u64>().expect("notify timestamp_ns");
            commands.push(ScriptCommand::Notify {
                priority,
                timestamp_ns,
                source: header[2].to_owned(),
                title: fields[1].to_owned(),
                body: fields[2].to_owned(),
            });
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        match parts.as_slice() {
            ["output", dims, fmt] => {
                let (w, h) = dims
                    .split_once('x')
                    .unwrap_or_else(|| panic!("invalid output dims at line {}", line_no + 1));
                width = Some(w.parse::<u32>().expect("width"));
                height = Some(h.parse::<u32>().expect("height"));
                format = Some((*fmt).to_owned());
            }
            ["launch", app_id] => commands.push(ScriptCommand::Launch((*app_id).to_owned())),
            ["connect_app", app_id, r, g, b] => commands.push(ScriptCommand::ConnectApp {
                id: (*app_id).to_owned(),
                rgb: [
                    r.parse::<u8>().expect("r"),
                    g.parse::<u8>().expect("g"),
                    b.parse::<u8>().expect("b"),
                ],
            }),
            ["activate", app_id] => commands.push(ScriptCommand::Activate((*app_id).to_owned())),
            ["mark_unresponsive", app_id] => {
                commands.push(ScriptCommand::MarkUnresponsive((*app_id).to_owned()))
            }
            ["disconnect_app", app_id] => {
                commands.push(ScriptCommand::DisconnectApp((*app_id).to_owned()))
            }
            ["status_clock", "unset"] => {
                commands.push(ScriptCommand::StatusClock(ClockDisplay::Unset))
            }
            ["status_clock", hhmm] => {
                let (h, m) = hhmm
                    .split_once(':')
                    .unwrap_or_else(|| panic!("invalid HH:MM at line {}", line_no + 1));
                let clock = ClockDisplay::from_hm(
                    h.parse::<u8>().expect("clock hour"),
                    m.parse::<u8>().expect("clock minute"),
                )
                .expect("valid clock reading");
                commands.push(ScriptCommand::StatusClock(clock));
            }
            ["status_jobs", count] => {
                commands.push(ScriptCommand::StatusJobs(
                    count.parse::<u32>().expect("running jobs"),
                ));
            }
            ["status_power", "unset"] => {
                commands.push(ScriptCommand::StatusPower(PowerPlaceholder::Unset))
            }
            ["status_power", percent, mode] => {
                let charging = match *mode {
                    "charging" => true,
                    "discharging" => false,
                    other => panic!("invalid power mode {other:?} at line {}", line_no + 1),
                };
                let power = PowerPlaceholder::from_reading(
                    percent.parse::<u8>().expect("power percent"),
                    charging,
                )
                .expect("valid power reading");
                commands.push(ScriptCommand::StatusPower(power));
            }
            ["dismiss_notice", id, expected] => commands.push(ScriptCommand::DismissNotice {
                id: id.parse::<u64>().expect("notice id"),
                expected: expected.parse::<bool>().expect("expected dismiss bool"),
            }),
            ["checkpoint", name] => commands.push(ScriptCommand::Checkpoint((*name).to_owned())),
            _ => panic!(
                "unexpected script command at line {}: {trimmed}",
                line_no + 1
            ),
        }
    }

    ParsedScript {
        width: width.expect("script missing output width"),
        height: height.expect("script missing output height"),
        format: format.expect("script missing output format"),
        commands,
    }
}

fn step_until(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut ShellClient<HostClientTransport>,
    apps: &mut BTreeMap<String, AppClient>,
    mut condition: impl FnMut(&ShellClient<HostClientTransport>, &BTreeMap<String, AppClient>) -> bool,
) {
    for _ in 0..MAX_STEP_ROUNDS {
        let (reqs, evts) = server.lock().unwrap().step_now();
        let _ = shell.poll_events().expect("shell poll_events");
        for app in apps.values_mut() {
            app.drain();
        }
        if condition(shell, apps) {
            return;
        }
        if reqs == 0 && evts == 0 {
            std::thread::yield_now();
        }
    }
    panic!("server did not reach completion condition within {MAX_STEP_ROUNDS} rounds");
}

fn commit_shell_and_wait(
    server: &Arc<Mutex<ServerProcess>>,
    shell: &mut ShellClient<HostClientTransport>,
    apps: &mut BTreeMap<String, AppClient>,
) {
    assert!(
        shell
            .render_and_commit(None)
            .expect("shell render_and_commit"),
        "shell buffer pool must have a free buffer before commit"
    );
    step_until(server, shell, apps, |sh, _| sh.is_commit_released());
}

struct ScriptOutcome {
    record: String,
    pixels: String,
    digests: Vec<[u8; 32]>,
}

fn run_script(source: &str) -> ScriptOutcome {
    let script = parse_script(source);
    let server = Arc::new(Mutex::new(ServerProcess::spawn(
        script.width,
        script.height,
        1,
        &script.format,
    )));
    let (sock_path, shell_path) = {
        let srv = server.lock().unwrap();
        (srv.sock_path.clone(), srv.shell_path.clone())
    };

    let shell_transport = connect_transport(&shell_path, &server);
    let mut shell = ShellClient::connect(shell_transport, None).expect("ShellClient::connect");
    let mut apps: BTreeMap<String, AppClient> = BTreeMap::new();

    // Wait for the initial cold-start status bar commit to be latched and released.
    step_until(&server, &mut shell, &mut apps, |sh, _| {
        sh.is_commit_released()
    });

    let mut record = String::new();
    let mut pixels = String::new();
    let mut digests = Vec::new();

    for cmd in script.commands {
        match cmd {
            ScriptCommand::Launch(app_id) => {
                shell.register_launch(app_id);
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::ConnectApp { id, rgb } => {
                let prev_gen = shell.state().focus_gen();
                let app_height = script.height.saturating_sub(shell.state().surface_height());
                let app = AppClient::connect_and_commit(
                    &sock_path,
                    &server,
                    script.width,
                    app_height,
                    rgb,
                );
                apps.insert(id.clone(), app);
                step_until(&server, &mut shell, &mut apps, |sh, app_map| {
                    let app_released = app_map.get(&id).is_some_and(AppClient::is_released);
                    let app_running = sh.state().app(&id).is_some_and(|entry| {
                        entry.state == AppLifecycleState::Running && entry.view_id.is_some()
                    });
                    let focused_on_app = sh.state().active_view().is_some()
                        && sh.state().active_view() == sh.state().app_view_id(&id)
                        && sh.state().focus_gen() > prev_gen;
                    app_released && app_running && focused_on_app
                });
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::Activate(app_id) => {
                let prev_gen = shell.state().focus_gen();
                let target_view = shell
                    .state()
                    .app_view_id(&app_id)
                    .expect("target app must have a live view");
                assert!(
                    shell
                        .activate_app(&app_id, None)
                        .expect("shell activate_app")
                );
                step_until(&server, &mut shell, &mut apps, |sh, _| {
                    sh.state().active_view() == Some(target_view)
                        && sh.state().focus_gen() > prev_gen
                });
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::MarkUnresponsive(app_id) => {
                assert!(shell.mark_unresponsive(&app_id));
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::DisconnectApp(app_id) => {
                let prev_gen = shell.state().focus_gen();
                let removed = apps.remove(&app_id);
                assert!(removed.is_some(), "app {app_id} must be connected");
                drop(removed);
                step_until(&server, &mut shell, &mut apps, |sh, _| {
                    let exited = sh
                        .state()
                        .app(&app_id)
                        .is_some_and(|entry| entry.state == AppLifecycleState::Exited);
                    exited && sh.state().focus_gen() > prev_gen
                });
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::StatusClock(clock) => {
                let mut src = MockStatusSource::new();
                src.push_clock(clock);
                let _ = shell
                    .poll_status_source(&mut src)
                    .expect("apply status clock");
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::StatusJobs(running) => {
                let mut src = MockStatusSource::new();
                src.push_jobs(running);
                let _ = shell
                    .poll_status_source(&mut src)
                    .expect("apply status jobs");
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::StatusPower(power) => {
                let mut src = MockStatusSource::new();
                src.push_power(power);
                let _ = shell
                    .poll_status_source(&mut src)
                    .expect("apply status power");
                commit_shell_and_wait(&server, &mut shell, &mut apps);
            }
            ScriptCommand::Notify {
                priority,
                timestamp_ns,
                source,
                title,
                body,
            } => {
                let before_focus = (
                    shell.state().active_view(),
                    shell.state().active_session(),
                    shell.state().focus_gen(),
                );
                let _ = shell.push_notification(
                    NotificationInput::new(source, title, body, priority),
                    MonoTime::from_nanos(timestamp_ns),
                );
                commit_shell_and_wait(&server, &mut shell, &mut apps);
                assert_eq!(
                    (
                        shell.state().active_view(),
                        shell.state().active_session(),
                        shell.state().focus_gen(),
                    ),
                    before_focus,
                    "pushing a notification must not alter focus state"
                );
            }
            ScriptCommand::DismissNotice { id, expected } => {
                let before_focus = (
                    shell.state().active_view(),
                    shell.state().active_session(),
                    shell.state().focus_gen(),
                );
                assert_eq!(
                    shell.dismiss_notification(id),
                    expected,
                    "unexpected dismiss result for notification id {id}"
                );
                if expected {
                    commit_shell_and_wait(&server, &mut shell, &mut apps);
                }
                assert_eq!(
                    (
                        shell.state().active_view(),
                        shell.state().active_session(),
                        shell.state().focus_gen(),
                    ),
                    before_focus,
                    "dismissing a notification must not alter focus state"
                );
            }
            ScriptCommand::Checkpoint(name) => {
                // Settle until the latest status-bar commit is released and the
                // server has no remaining queued work, then read back directly.
                for _ in 0..MAX_STEP_ROUNDS {
                    let (reqs, evts) = server.lock().unwrap().step_now();
                    let shell_evts = shell.poll_events().expect("checkpoint poll");
                    for app in apps.values_mut() {
                        app.drain();
                    }
                    if shell.is_commit_released() && shell_evts == 0 && reqs == 0 && evts == 0 {
                        break;
                    }
                    if reqs == 0 && evts == 0 {
                        std::thread::yield_now();
                    }
                }

                // Verify zero leftover shell events and zero leaked core events.
                assert_eq!(shell.session_mut().pop_event(), None);
                assert!(!shell.session().has_shell_events());
                assert!(shell.is_commit_released());

                let _ = writeln!(&mut record, "checkpoint {name}");
                for line in shell.record() {
                    let _ = writeln!(&mut record, "{line}");
                }

                let readback = server
                    .lock()
                    .unwrap()
                    .read_back(0, 0)
                    .expect("composited scanout readback present");
                let _ = writeln!(&mut pixels, "{}", readback.format_line(&name));
                digests.push(readback.sha256);
            }
        }
    }

    drop(apps);
    drop(shell);
    assert!(server.lock().unwrap().stop().success());

    ScriptOutcome {
        record,
        pixels,
        digests,
    }
}

fn verify_script_twice(
    name: &str,
    script: &str,
    expected_record: &str,
    expected_pixels: &str,
    expected_checkpoints: usize,
) {
    let run1 = run_script(script);
    let run2 = run_script(script);

    assert_eq!(
        run1.record, run2.record,
        "{name}: view model records differed across two independent server processes"
    );
    assert_eq!(
        run1.pixels, run2.pixels,
        "{name}: server pixel digests differed across two independent server processes"
    );
    assert_eq!(
        run1.digests.len(),
        expected_checkpoints,
        "{name}: unexpected checkpoint count"
    );
    let unique: BTreeSet<[u8; 32]> = run1.digests.iter().copied().collect();
    assert_eq!(
        unique.len(),
        expected_checkpoints,
        "{name}: distinct visual checkpoints must produce distinct pixel digests"
    );

    assert_eq!(
        run1.record, expected_record,
        "{name}: view model record drifted from checked-in data"
    );
    assert_eq!(
        run1.pixels, expected_pixels,
        "{name}: pixel digests drifted from checked-in data"
    );
}

#[test]
fn script_first_screen_launch_is_deterministic_across_processes() {
    verify_script_twice(
        "first-screen-launch",
        FIRST_SCREEN_SCRIPT,
        FIRST_SCREEN_RECORD,
        FIRST_SCREEN_PIXELS,
        3,
    );
}

#[test]
fn script_multi_app_switch_is_deterministic_across_processes() {
    verify_script_twice(
        "multi-app-switch",
        MULTI_APP_SCRIPT,
        MULTI_APP_RECORD,
        MULTI_APP_PIXELS,
        4,
    );
}

#[test]
fn script_lifecycle_transitions_is_deterministic_across_processes() {
    verify_script_twice(
        "lifecycle-transitions",
        LIFECYCLE_SCRIPT,
        LIFECYCLE_RECORD,
        LIFECYCLE_PIXELS,
        4,
    );
}

#[test]
fn script_status_area_updates_is_deterministic_across_processes() {
    verify_script_twice(
        "status-area-updates",
        STATUS_AREA_SCRIPT,
        STATUS_AREA_RECORD,
        STATUS_AREA_PIXELS,
        7,
    );
}

#[test]
fn script_notifications_lifecycle_is_deterministic_across_processes() {
    verify_script_twice(
        "notifications-lifecycle",
        NOTIFICATIONS_SCRIPT,
        NOTIFICATIONS_RECORD,
        NOTIFICATIONS_PIXELS,
        5,
    );
}
