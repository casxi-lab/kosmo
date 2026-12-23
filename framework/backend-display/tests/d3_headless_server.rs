//! Cross-process integration tests driving [`DisplayBackend<HostClientTransport>`]
//! via `kosmo-platform` traits against the step-mode `kosmo-server-headless` binary.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

use std::collections::BTreeMap;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use kosmo_backend_display::DisplayBackend;
use kosmo_client::{HostClientTransport, ReconnectPolicy, TransportError};
use kosmo_platform::accesskit::{NodeId, TreeId, TreeUpdate};
use kosmo_platform::{
    AccessibilitySink, Capabilities, ClipboardData, ClipboardPort, ClipboardSnapshot, Clock,
    EventSource, MAX_CLIPBOARD_BYTES, PixelSize, Platform, PlatformError, PlatformEvent, Presenter,
    ResourceId, ResourceProvider, SurfaceId, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_proto::C_E;
use kosmo_testkit::pixels::PixelDigest;
use kosmo_types::{
    DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyMeaning, MonoTime, PixelFormat,
};

const CMD_STEP: u8 = 1;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;
const CMD_READ_BACK_STRIP: u8 = 10;

const MAX_DRIVER_STEPS: u32 = 100_000;

const KEY_A_PAGE: u16 = 0x07;
const KEY_A_USAGE: u16 = 0x04;
const KEY_B_USAGE: u16 = 0x05;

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

    let workspace_tmp = repo_root().join("framework").join("target").join("tmp");
    let _ = std::fs::create_dir_all(&workspace_tmp);
    let fallback = shortest_for(workspace_tmp);
    if fallback.to_str().is_some_and(|s| s.len() <= 64) {
        return fallback;
    }
    let sys_tmp = std::env::temp_dir();
    if let Ok(canon) = std::fs::canonicalize(&sys_tmp)
        && canon.to_str().is_some_and(|s| s.len() <= 64)
    {
        return canon;
    }
    sys_tmp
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
        Self::spawn_inner(width, height, epoch, false, 0, None)
    }

    fn spawn_v2(width: u32, height: u32, epoch: u64) -> Self {
        Self::spawn_inner(width, height, epoch, true, 0, None)
    }

    fn spawn_v2_with_trusted_bar(width: u32, height: u32, epoch: u64, trusted_bar: u32) -> Self {
        Self::spawn_inner(width, height, epoch, true, trusted_bar, None)
    }

    fn spawn_on_paths_v2(
        sock_path: String,
        ctrl_path: String,
        width: u32,
        height: u32,
        epoch: u64,
    ) -> Self {
        Self::spawn_inner(width, height, epoch, true, 0, Some((sock_path, ctrl_path)))
    }

    fn spawn_inner(
        width: u32,
        height: u32,
        epoch: u64,
        v2: bool,
        trusted_bar: u32,
        reuse_paths: Option<(String, String)>,
    ) -> Self {
        let (sock_path, ctrl_path) = match reuse_paths {
            Some(paths) => paths,
            None => {
                let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
                let pid = std::process::id();
                let dir = socket_dir();
                let sock = dir.join(format!("k-db3-{pid}-{seq}.sock"));
                let ctrl = dir.join(format!("k-db3-{pid}-{seq}.ctrl"));
                (
                    sock.to_str().expect("utf8 sock path").to_owned(),
                    ctrl.to_str().expect("utf8 ctrl path").to_owned(),
                )
            }
        };
        let shell_path = format!("{sock_path}.shell");

        assert!(
            sock_path.len() < 100 && shell_path.len() < 100 && ctrl_path.len() < 100,
            "Unix socket paths must stay below 100 bytes: {sock_path}, {shell_path}, {ctrl_path}"
        );
        let _ = remove_file(&sock_path);
        let _ = remove_file(&shell_path);
        let _ = remove_file(&ctrl_path);

        let bin = headless_server_bin();
        let mut cmd = Command::new(bin);
        cmd.args([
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
        ]);
        if v2 {
            cmd.arg("--v2");
        }
        if trusted_bar > 0 {
            cmd.args(["--trusted-bar", &trusted_bar.to_string()]);
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");

        // Wrap `child` immediately so any panic during startup connect still
        // kills, reaps, and removes socket files via `Drop`.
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
                        assert!(
                            status.success(),
                            "kosmo-server-headless exited prematurely: {status}"
                        );
                        break;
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

    fn step_until_done(&mut self, done: &AtomicBool) -> u64 {
        let mut total = 0_u64;
        while !done.load(Ordering::Acquire) {
            let (reqs, evts) = self.step(0);
            total = total.saturating_add(reqs);
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        let (tail, _) = self.step(0);
        total.saturating_add(tail)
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

    /// Injects a packet of one key.
    fn inject_key_packet(&mut self, time_ns: u64, usage_id: u16, pressed: bool) {
        self.inject_key(0, time_ns, KEY_A_PAGE, usage_id, pressed);
        self.inject_packet_end(0, time_ns);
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

    fn read_back(
        &mut self,
        display_idx: u32,
        output_id: u32,
    ) -> Option<(u32, u32, u32, u32, [u8; 32])> {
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
        let w = u32::from_le_bytes(body[0..4].try_into().unwrap());
        let h = u32::from_le_bytes(body[4..8].try_into().unwrap());
        let s = u32::from_le_bytes(body[8..12].try_into().unwrap());
        let fmt = u32::from_le_bytes(body[12..16].try_into().unwrap());
        let sha: [u8; 32] = body[16..48].try_into().unwrap();
        Some((w, h, s, fmt, sha))
    }

    fn read_back_strip(
        &mut self,
        display_idx: u32,
        output_id: u32,
        rows: u32,
    ) -> Option<(u32, u32, u32, u32, [u8; 32])> {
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
            .expect("read read_back_strip tag");
        if tag[0] == 0 {
            return None;
        }
        assert_eq!(tag[0], 1);
        let mut body = [0_u8; 48];
        self.ctrl_mut()
            .read_exact(&mut body)
            .expect("read read_back_strip body");
        let w = u32::from_le_bytes(body[0..4].try_into().unwrap());
        let h = u32::from_le_bytes(body[4..8].try_into().unwrap());
        let s = u32::from_le_bytes(body[8..12].try_into().unwrap());
        let fmt = u32::from_le_bytes(body[12..16].try_into().unwrap());
        let sha: [u8; 32] = body[16..48].try_into().unwrap();
        Some((w, h, s, fmt, sha))
    }

    fn step_until_recv(&mut self, rx: &std::sync::mpsc::Receiver<()>, label: &str) {
        for _ in 0..MAX_DRIVER_STEPS {
            self.step(0);
            match rx.try_recv() {
                Ok(()) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.kill_now();
                    panic!("worker thread terminated before {label}");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            std::thread::yield_now();
        }
        self.kill_now();
        panic!("exceeded {MAX_DRIVER_STEPS} driver steps waiting for {label}");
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

#[test]
fn db03_surface_present_shm_readback_and_release() {
    let mut srv = ServerProcess::spawn(16, 8, 1);
    let sock = srv.sock_path.clone();
    let clock_ns = Arc::new(AtomicU64::new(500));
    let res_id = ResourceId::new("sample.bin");

    std::thread::scope(|scope| {
        let (tx_present_msgs, rx_present_msgs) = std::sync::mpsc::channel::<u64>();
        let (tx_shutdown_msgs, rx_shutdown_msgs) = std::sync::mpsc::channel::<u64>();

        let handle = scope.spawn(move || {
            let resources = BTreeMap::from([(res_id, b"font-bytes".to_vec())]);
            let mut backend = DisplayBackend::connect(
                &sock,
                move || MonoTime::from_nanos(clock_ns.load(Ordering::Relaxed)),
                resources,
            )
            .expect("DisplayBackend::connect");

            assert_eq!(backend.now(), MonoTime::from_nanos(500));
            assert_eq!(backend.resource(res_id), Ok(b"font-bytes".as_slice()));
            assert_eq!(
                backend.resource(ResourceId::new("missing.bin")),
                Err(PlatformError::NotFound)
            );
            let caps = backend.caps();
            assert_eq!(caps.output(), PixelSize::new(16, 8).unwrap());
            assert!(caps.accepts(PixelFormat::Rgba8Premul));

            let size = PixelSize::new(16, 8).unwrap();
            let surface = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create_surface");

            let mut events = Vec::new();
            assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
            assert!(
                events.contains(&PlatformEvent::Configure { surface, size }),
                "expected Configure event, got {events:?}"
            );

            let expected_sha = {
                let buf = backend.buffer(surface).expect("writable SHM buffer");
                for (idx, byte) in buf.bytes.iter_mut().enumerate() {
                    *byte = if idx % 4 == 3 {
                        0xFF
                    } else {
                        u8::try_from((idx * 17 + 5) & 0xff).unwrap()
                    };
                }
                PixelDigest::of(buf.desc, buf.bytes)
                    .expect("compute digest")
                    .sha256()
            };

            let dmg = [DamageRect::new(0, 0, 16, 8).unwrap()];
            backend.present(surface, &dmg).expect("present");
            assert_eq!(backend.buffer(surface).err(), Some(PlatformError::Busy));

            tx_present_msgs
                .send(backend.session().transport().messages_sent())
                .unwrap();

            let mut released = false;
            while !released {
                events.clear();
                assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
                if events.contains(&PlatformEvent::Released { surface }) {
                    released = true;
                }
            }
            assert!(backend.buffer(surface).is_ok());

            backend.destroy_surface(surface).expect("destroy_surface");
            backend.shutdown().expect("shutdown");
            tx_shutdown_msgs
                .send(backend.session().transport().messages_sent())
                .unwrap();
            expected_sha
        });

        // Hello, Bind(Seat), Seat.GetKeyboard
        srv.step(1);
        srv.step(2);
        srv.step(3);
        // CreateBuffer, CreateSurface, CreateAppView
        srv.step(4);
        srv.step(5);
        srv.step(6);
        // Surface.Commit
        let present_msgs = rx_present_msgs.recv().unwrap();
        srv.step(present_msgs);
        let (w, h, stride, fmt_code, actual_sha) = srv.read_back(0, 0).expect("server read_back");
        // Destroy & shutdown
        let shutdown_msgs = rx_shutdown_msgs.recv().unwrap();
        srv.step(shutdown_msgs);

        let expected_sha = handle.join().unwrap();
        assert_eq!((w, h, stride, fmt_code), (16, 8, 64, 1));
        assert_eq!(actual_sha, expected_sha);
    });

    assert!(srv.stop().success());
}

#[test]
fn db03_event_source_keyboard_and_focus_stamps() {
    let mut srv = ServerProcess::spawn(32, 32, 3);
    let sock1 = srv.sock_path.clone();
    let sock2 = srv.sock_path.clone();

    let (surface_id, collected) = std::thread::scope(|scope| {
        let (tx_c1_ready, rx_c1_ready) = std::sync::mpsc::channel::<u64>();
        let (tx_keys_done, rx_keys_done) = std::sync::mpsc::channel::<()>();
        let (tx_c1_after_keys, rx_c1_after_keys) = std::sync::mpsc::channel::<u64>();
        let (tx_c2_done, rx_c2_done) = std::sync::mpsc::channel::<()>();

        let h1 = scope.spawn(move || {
            let clock = Arc::new(AtomicU64::new(100));
            let mut backend = DisplayBackend::connect(
                &sock1,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("connect c1");
            let size = PixelSize::new(32, 32).unwrap();
            let surf = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Xrgb8888,
                })
                .expect("create surface c1");
            backend.buffer(surf).unwrap().bytes.fill(0x20);
            backend
                .present(surf, &[DamageRect::new(0, 0, 32, 32).unwrap()])
                .expect("present c1");
            tx_c1_ready
                .send(backend.session().transport().messages_sent())
                .unwrap();

            let mut events = Vec::new();
            let mut has_focus_in = false;
            while !has_focus_in {
                assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
                has_focus_in = events
                    .iter()
                    .any(|e| matches!(e, PlatformEvent::FocusIn { .. }));
            }

            rx_keys_done.recv().unwrap();
            let mut key_count = events
                .iter()
                .filter(|e| matches!(e, PlatformEvent::Key { .. }))
                .count();
            while key_count < 2 {
                assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
                key_count = events
                    .iter()
                    .filter(|e| matches!(e, PlatformEvent::Key { .. }))
                    .count();
            }
            tx_c1_after_keys
                .send(backend.session().transport().messages_sent())
                .unwrap();

            rx_c2_done.recv().unwrap();
            let mut has_focus_out = events
                .iter()
                .any(|e| matches!(e, PlatformEvent::FocusOut { .. }));
            while !has_focus_out {
                assert_eq!(backend.wait(None, &mut events), Ok(WaitEnd::Events));
                has_focus_out = events
                    .iter()
                    .any(|e| matches!(e, PlatformEvent::FocusOut { .. }));
            }

            backend.shutdown().expect("shutdown c1");
            (surf, events)
        });

        // Drive c1 connect + create_surface + commit
        for step_n in 1..=6 {
            srv.step(step_n);
        }
        let c1_msgs = rx_c1_ready.recv().unwrap();
        srv.step(c1_msgs);

        // Inject 'a' press + release on input device instance 0 and step
        srv.inject_key(0, 1_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 1_000);
        srv.inject_key(0, 2_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 2_000);
        srv.step(c1_msgs);
        tx_keys_done.send(()).unwrap();

        let c1_after_keys = rx_c1_after_keys.recv().unwrap();

        // Connect second client to steal focus and trigger FocusOut on c1
        let h2 = scope.spawn(move || {
            let clock = Arc::new(AtomicU64::new(100));
            let mut backend = DisplayBackend::connect(
                &sock2,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("connect c2");
            let size = PixelSize::new(32, 32).unwrap();
            let _surf = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Xrgb8888,
                })
                .expect("create surface c2");
            backend.shutdown().expect("shutdown c2");
        });

        // Step c2's Hello, Bind(Seat), GetKeyboard, CreateBuffer, CreateSurface, CreateAppView.
        for delta in 1..=6 {
            srv.step(c1_after_keys + delta);
        }
        h2.join().unwrap();
        tx_c2_done.send(()).unwrap();

        h1.join().unwrap()
    });

    let focus_in = collected
        .iter()
        .find_map(|e| match *e {
            PlatformEvent::FocusIn { surface, stamp } => Some((surface, stamp)),
            _ => None,
        })
        .expect("FocusIn received");
    assert_eq!(focus_in.0, surface_id);
    assert_eq!(focus_in.1.epoch, Epoch::new(3));
    assert!(focus_in.1.generation >= FocusGen::new(1));

    let keys: Vec<_> = collected
        .iter()
        .filter_map(|e| match *e {
            PlatformEvent::Key {
                surface,
                stamp,
                event,
            } => Some((surface, stamp, event)),
            _ => None,
        })
        .collect();
    assert_eq!(keys.len(), 2, "expected Press and Release: {keys:?}");
    assert_eq!(keys[0].0, surface_id);
    assert_eq!(keys[0].1, focus_in.1);
    assert_eq!(keys[0].2.usage, HidUsage::new(KEY_A_PAGE, KEY_A_USAGE));
    assert_eq!(keys[0].2.meaning, KeyMeaning::Char('a'));
    assert_eq!(keys[0].2.action, KeyAction::Press);
    assert_eq!(keys[1].1, focus_in.1);
    assert_eq!(keys[1].2.action, KeyAction::Release);

    let focus_out = collected
        .iter()
        .find_map(|e| match *e {
            PlatformEvent::FocusOut { surface, stamp } => Some((surface, stamp)),
            _ => None,
        })
        .expect("FocusOut received");
    assert_eq!(focus_out, focus_in);

    assert!(srv.stop().success());
}

#[test]
fn db03_server_disconnect_returns_disconnected_without_panic() {
    let mut srv = ServerProcess::spawn(16, 16, 1);
    let sock = srv.sock_path.clone();

    std::thread::scope(|scope| {
        let (tx_connected, rx_connected) = std::sync::mpsc::channel::<()>();
        let (tx_killed, rx_killed) = std::sync::mpsc::channel::<()>();

        let handle = scope.spawn(move || {
            let clock = Arc::new(AtomicU64::new(10));
            let mut backend = DisplayBackend::connect(
                &sock,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("DisplayBackend::connect");
            tx_connected.send(()).unwrap();
            rx_killed.recv().unwrap();

            let mut events = Vec::new();
            let err = backend.wait(None, &mut events).unwrap_err();
            assert_eq!(err, PlatformError::Disconnected);
            assert_eq!(backend.shutdown(), Ok(()));
        });

        srv.step(1);
        srv.step(2);
        srv.step(3);
        rx_connected.recv().unwrap();
        srv.kill_now();
        tx_killed.send(()).unwrap();
        handle.join().unwrap();
    });
}

struct DoneGuard(Arc<AtomicBool>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn db04_reconnect_rebuilds_surface_pixel_identical_and_reclaims_old_handles() {
    let mut srv1 = ServerProcess::spawn_v2(32, 24, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    let fill_pattern = |bytes: &mut [u8]| {
        for (idx, chunk) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = u8::try_from(idx % 251).unwrap_or(0);
            chunk[0] = v;
            chunk[1] = v.wrapping_mul(3);
            chunk[2] = v.wrapping_mul(7);
            chunk[3] = 0xFF;
        }
    };

    let (mut backend, s1, last_id_e1, pre_sha) = std::thread::scope(|scope| {
        let phase1_done = Arc::new(AtomicBool::new(false));
        let phase1_flag = Arc::clone(&phase1_done);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);

        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&phase1_flag));
            let t_clk = Arc::clone(&clk);
            let transport = HostClientTransport::connect(&sock, move || {
                MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
            })
            .expect("connect initial transport");
            let sock_rc = sock.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_wait = Arc::clone(&clk);
            let policy = ReconnectPolicy {
                initial_backoff_ns: 10_000_000,
                max_backoff_ns: 20_000_000,
                max_attempts: 4,
                max_restarts: 2,
                handshake_timeout_ns: Some(2_000_000_000),
            };
            let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport,
                Arc::clone(&clk),
                BTreeMap::new(),
                policy,
                move || {
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock_rc, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |ns| {
                    clk_wait.fetch_add(ns, Ordering::Relaxed);
                },
            )
            .expect("DisplayBackend::from_transport_with_virtual_clock_and_reconnect");
            assert_eq!(backend.current_epoch(), Epoch::new(1));

            let req = SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(32, 24).unwrap(),
                format: PixelFormat::Xrgb8888,
            };
            let s1 = backend.create_surface(req).expect("create s1");
            assert_eq!(backend.live_surface_count(), 1);
            assert_eq!(backend.live_buffer_count(), 1);

            let mut evs = Vec::new();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Configure { surface, .. } if *surface == s1))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }

            {
                let buf = backend.buffer(s1).expect("buffer s1");
                fill_pattern(buf.bytes);
            }
            let dmg = [DamageRect::new(0, 0, 32, 24).unwrap()];
            backend.present(s1, &dmg).expect("present s1");

            evs.clear();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Released { surface } if *surface == s1))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }

            let last_id = backend.session().next_id();
            phase1_flag.store(true, Ordering::Release);
            (backend, s1, last_id)
        });

        srv1.step_until_done(&phase1_done);
        let (backend, s1, last_id) = h.join().unwrap();
        let rb1 = srv1.read_back(0, 0).expect("epoch-1 read_back");
        // Enqueue an unconsumed epoch-1 KeyboardKey onto the client socket right
        // before killing srv1 so reconnect() must clear stale queued events.
        srv1.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv1.inject_packet_end(0, 5_000_000);
        let (_, emitted_evts) = srv1.step(0);
        assert!(
            emitted_evts >= 1,
            "server must emit an epoch-1 key event before kill"
        );
        (backend, s1, last_id, rb1.4)
    });

    // Kill epoch-1 server abruptly and respawn epoch-2 server on the same socket path.
    srv1.kill_now();
    let mut srv2 = ServerProcess::spawn_on_paths_v2(sock_path, ctrl_path, 32, 24, 2);

    let post_sha = std::thread::scope(|scope| {
        let phase2_done = Arc::new(AtomicBool::new(false));
        let phase2_flag = Arc::clone(&phase2_done);

        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&phase2_flag));
            let mut evs = Vec::new();
            let wait_end = backend
                .wait(None, &mut evs)
                .expect("wait triggers reconnect");
            assert_eq!(wait_end, WaitEnd::Events);
            assert_eq!(
                evs,
                vec![PlatformEvent::SurfaceLost {
                    surface: s1,
                    new_epoch: Epoch::new(2),
                }],
                "reconnect must clear stale epoch-1 queued events and emit exactly [SurfaceLost(s1, Epoch(2))]"
            );
            assert_eq!(backend.current_epoch(), Epoch::new(2));
            assert_eq!(backend.reconnect_count(), 1);
            assert_eq!(
                backend.live_surface_count(),
                0,
                "lost surface slot must be cleared"
            );
            assert_eq!(
                backend.live_buffer_count(),
                0,
                "new epoch-2 session starts with zero client SHM buffers (old session dropped on reconnect)"
            );
            assert_eq!(backend.retired_buffer_count(), 0);
            assert!(
                backend.session().next_id() >= last_id_e1,
                "client next_id must never regress across epochs"
            );

            // Reclaiming lost surface s1 must emit zero wire frames on epoch 2,
            // and a second destroy must return StaleHandle.
            let msgs_before = backend.session().transport().messages_sent();
            assert_eq!(backend.destroy_surface(s1), Ok(()));
            assert_eq!(
                backend.session().transport().messages_sent(),
                msgs_before,
                "destroy_surface on lost handle must not emit wire frames on new epoch"
            );
            assert_eq!(backend.destroy_surface(s1), Err(PlatformError::StaleHandle));
            assert!(matches!(
                backend.buffer(s1),
                Err(PlatformError::StaleHandle)
            ));

            // Rebuild s2 on epoch 2 and redraw identical pixels.
            let req = SurfaceRequest {
                role: SurfaceRole::Main,
                size: PixelSize::new(32, 24).unwrap(),
                format: PixelFormat::Xrgb8888,
            };
            let s2 = backend.create_surface(req).expect("create s2 on epoch 2");
            assert_ne!(s2, s1);
            assert_eq!(backend.live_surface_count(), 1);
            assert_eq!(backend.live_buffer_count(), 1);

            evs.clear();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Configure { surface, .. } if *surface == s2))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }

            {
                let buf = backend.buffer(s2).expect("buffer s2");
                fill_pattern(buf.bytes);
            }
            let dmg = [DamageRect::new(0, 0, 32, 24).unwrap()];
            backend.present(s2, &dmg).expect("present s2");

            evs.clear();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Released { surface } if *surface == s2))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }

            phase2_flag.store(true, Ordering::Release);
            (backend, s2)
        });

        srv2.step_until_done(&phase2_done);
        let (mut backend, s2) = h.join().unwrap();
        let rb2 = srv2.read_back(0, 0).expect("epoch-2 read_back");

        let cleanup_done = Arc::new(AtomicBool::new(false));
        let cleanup_flag = Arc::clone(&cleanup_done);
        let hc = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&cleanup_flag));
            backend.destroy_surface(s2).expect("destroy s2");
            backend.shutdown().expect("shutdown backend");
            assert_eq!(
                backend.reconnect(),
                Err(PlatformError::Disconnected),
                "reconnect after shutdown must return Disconnected"
            );
            cleanup_flag.store(true, Ordering::Release);
        });
        srv2.step_until_done(&cleanup_done);
        hc.join().unwrap();
        rb2.4
    });

    assert_eq!(
        pre_sha, post_sha,
        "rebuilt frame pixels after DisplayBackend reconnect must equal pre-restart pixels byte-for-byte"
    );
    assert!(srv2.stop().success());
}

#[test]
fn db05_reconnect_without_connector_returns_disconnected_not_unsupported() {
    let mut srv = ServerProcess::spawn_v2(16, 16, 1);
    let sock = srv.sock_path.clone();

    std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_flag = Arc::clone(&done);

        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_flag));
            let transport = HostClientTransport::connect(&sock, || MonoTime::from_nanos(10))
                .expect("connect transport");
            let mut backend = DisplayBackend::from_transport(
                transport,
                || MonoTime::from_nanos(10),
                BTreeMap::new(),
            )
            .expect("from_transport");
            assert_eq!(
                backend.reconnect(),
                Err(PlatformError::Disconnected),
                "from_transport without reconnect factory must return Disconnected (not Unsupported)"
            );
            // Calling reconnect() without a connector must NOT poison a live session.
            let s1 = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: PixelSize::new(16, 16).unwrap(),
                    format: PixelFormat::Xrgb8888,
                })
                .expect("live session remains usable after unconfigured reconnect()");
            backend.destroy_surface(s1).expect("destroy s1 cleanly");
            let msgs_before_shutdown = backend.session().transport().messages_sent();
            assert_eq!(backend.shutdown(), Ok(()));
            assert!(
                backend.session().transport().messages_sent() > msgs_before_shutdown,
                "shutdown must still perform orderly wire teardown on healthy session"
            );
            assert_eq!(backend.reconnect(), Err(PlatformError::Disconnected));

            // Calling reconnect() on a genuinely healthy live session WITH a
            // reconnect factory must also return Disconnected without invoking
            // the connector or poisoning the live session.
            let clk = Arc::new(AtomicU64::new(10));
            let t_clk = Arc::clone(&clk);
            let transport2 = HostClientTransport::connect(&sock, move || {
                MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
            })
            .expect("connect transport 2");
            let connector_calls = Arc::new(AtomicU64::new(0));
            let calls_clone = Arc::clone(&connector_calls);
            let sock2 = sock.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_w = Arc::clone(&clk);
            let mut backend2 = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport2,
                Arc::clone(&clk),
                BTreeMap::new(),
                ReconnectPolicy::host_default(),
                move || {
                    calls_clone.fetch_add(1, Ordering::Relaxed);
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock2, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |ns| {
                    clk_w.fetch_add(ns, Ordering::Relaxed);
                },
            )
            .expect("from_transport_with_virtual_clock_and_reconnect");
            assert_eq!(
                backend2.reconnect(),
                Err(PlatformError::Disconnected),
                "explicit reconnect() on healthy live session must return Disconnected"
            );
            assert_eq!(
                connector_calls.load(Ordering::Relaxed),
                0,
                "explicit reconnect() on healthy live session must not open spurious connections"
            );
            let s2 = backend2
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: PixelSize::new(16, 16).unwrap(),
                    format: PixelFormat::Xrgb8888,
                })
                .expect("healthy session remains usable after no-op reconnect()");
            backend2.destroy_surface(s2).expect("destroy s2 cleanly");
            assert_eq!(backend2.shutdown(), Ok(()));
            done_flag.store(true, Ordering::Release);
        });

        srv.step_until_done(&done);
        h.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn db06_mid_round_present_reconnect_inert_handles_double_reconnect_and_create_retry() {
    let mut srv1 = ServerProcess::spawn_v2(32, 24, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let req = SurfaceRequest {
        role: SurfaceRole::Main,
        size: PixelSize::new(32, 24).unwrap(),
        format: PixelFormat::Xrgb8888,
    };
    let dmg = [DamageRect::new(0, 0, 32, 24).unwrap()];

    // Phase 1: connect on epoch 1, create s1, bind FrameCredit via request_frame,
    // and write pixels into s1's SHM buffer (just before present()).
    let (mut backend, s1) = std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_f));
            let t_clk = Arc::clone(&clk);
            let transport = HostClientTransport::connect(&sock, move || {
                MonoTime::from_nanos(t_clk.load(Ordering::Relaxed))
            })
            .expect("connect epoch 1");
            let sock_rc = sock.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_w = Arc::clone(&clk);
            let policy = ReconnectPolicy {
                initial_backoff_ns: 10_000_000,
                max_backoff_ns: 20_000_000,
                max_attempts: 4,
                max_restarts: 6,
                handshake_timeout_ns: Some(2_000_000_000),
            };
            let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport,
                Arc::clone(&clk),
                BTreeMap::new(),
                policy,
                move || {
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
            .expect("backend connect");
            let s1 = backend.create_surface(req).expect("create s1");
            let mut evs = Vec::new();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Configure { surface, .. } if *surface == s1))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }
            backend.request_frame(s1).expect("bind FrameCredit on s1");
            backend.buffer(s1).expect("buffer s1").bytes.fill(0x55);
            done_f.store(true, Ordering::Release);
            (backend, s1)
        });
        srv1.step_until_done(&done);
        h.join().unwrap()
    });

    // Kill epoch-1 server mid-round (after buffer(), right before present()) and respawn epoch 2.
    srv1.kill_now();
    let mut srv2 =
        ServerProcess::spawn_on_paths_v2(sock_path.clone(), ctrl_path.clone(), 32, 24, 2);

    // Phase 2: present(s1) triggers mid-round reconnect -> Ok(()), and the rest
    // of the round treating s1 as inert emits zero wire frames until wait().
    let mut backend = std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_f));
            assert_eq!(
                backend.present(s1, &dmg),
                Ok(()),
                "mid-round present() after server kill must reconnect and return Ok(())"
            );
            assert_eq!(backend.current_epoch(), Epoch::new(2));
            assert_eq!(backend.reconnect_count(), 1);

            let msgs_before = backend.session().transport().messages_sent();
            assert_eq!(backend.request_frame(s1), Ok(()));
            assert_eq!(backend.present(s1, &dmg), Ok(()));
            assert_eq!(
                backend.update(
                    s1,
                    TreeUpdate {
                        nodes: Vec::new(),
                        tree: None,
                        tree_id: TreeId::ROOT,
                        focus: NodeId(0),
                    },
                ),
                Ok(())
            );
            assert_eq!(backend.buffer(s1).err(), Some(PlatformError::Busy));
            assert_eq!(
                backend.session().transport().messages_sent(),
                msgs_before,
                "inert lost surface handle must emit zero wire frames before destroy_surface"
            );
            done_f.store(true, Ordering::Release);
            backend
        });
        srv2.step_until_done(&done);
        h.join().unwrap()
    });

    // Phase 3: kill epoch-2 server BEFORE calling wait() and respawn epoch 3.
    // A consecutive reconnect must preserve the undelivered SurfaceLost(s1) with new_epoch = 3.
    srv2.kill_now();
    let mut srv3 =
        ServerProcess::spawn_on_paths_v2(sock_path.clone(), ctrl_path.clone(), 32, 24, 3);

    let mut backend = std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_f));
            let mut evs = Vec::new();
            assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Events));
            assert_eq!(
                evs,
                vec![PlatformEvent::SurfaceLost {
                    surface: s1,
                    new_epoch: Epoch::new(3),
                }],
                "consecutive double reconnect without wait() must preserve SurfaceLost(s1) at epoch 3"
            );
            assert_eq!(backend.current_epoch(), Epoch::new(3));
            assert_eq!(backend.reconnect_count(), 2);
            assert_eq!(backend.destroy_surface(s1), Ok(()));
            done_f.store(true, Ordering::Release);
            backend
        });
        srv3.step_until_done(&done);
        h.join().unwrap()
    });

    // Phase 4: kill epoch-3 server right before create_surface(req) rebuild and
    // respawn epoch 4; create_surface must reconnect and succeed cleanly on epoch 4.
    srv3.kill_now();
    let mut srv4 = ServerProcess::spawn_on_paths_v2(sock_path, ctrl_path, 32, 24, 4);

    std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_f));
            let s2 = backend
                .create_surface(req)
                .expect("create_surface must reconnect on disconnect and rebuild on epoch 4");
            assert_ne!(s2, s1);
            assert_eq!(backend.current_epoch(), Epoch::new(4));
            assert_eq!(backend.reconnect_count(), 3);
            let mut evs = Vec::new();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Configure { surface, .. } if *surface == s2))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }
            backend.buffer(s2).expect("buffer s2").bytes.fill(0xAA);
            backend.present(s2, &dmg).expect("present s2 on epoch 4");
            evs.clear();
            while !evs
                .iter()
                .any(|e| matches!(e, PlatformEvent::Released { surface } if *surface == s2))
            {
                let _ = backend.wait(None, &mut evs).unwrap();
            }
            backend.destroy_surface(s2).expect("destroy s2");
            backend.shutdown().expect("shutdown");
            done_f.store(true, Ordering::Release);
        });
        srv4.step_until_done(&done);
        h.join().unwrap();
    });

    assert!(srv4.read_back(0, 0).is_some());
    assert!(srv4.stop().success());
}

#[test]
fn db07_v2_popup_dialog_shell_overlay_and_shell_kill_survival() {
    let mut srv = ServerProcess::spawn_v2(160, 120, 1);
    let app_sock = srv.sock_path.clone();
    let shell_sock = srv.shell_path.clone();

    std::thread::scope(|scope| {
        let (tx_main_only, rx_main_only) = std::sync::mpsc::channel::<()>();
        let (tx_create_dlg, rx_create_dlg) = std::sync::mpsc::channel::<()>();
        let (tx_app_ready, rx_app_ready) = std::sync::mpsc::channel::<()>();
        let (tx_start_shell, rx_start_shell) = std::sync::mpsc::channel::<()>();
        let (tx_shell_ready, rx_shell_ready) = std::sync::mpsc::channel::<()>();
        let (tx_kill_shell, rx_kill_shell) = std::sync::mpsc::channel::<()>();
        let (tx_shell_dead, rx_shell_dead) = std::sync::mpsc::channel::<()>();
        let (tx_app_post_kill, rx_app_post_kill) = std::sync::mpsc::channel::<()>();
        let (tx_keys_sent, rx_keys_sent) = std::sync::mpsc::channel::<()>();
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();

        let app_handle = scope.spawn(move || {
            let clock = Arc::new(AtomicU64::new(100));
            let mut app = DisplayBackend::connect(
                &app_sock,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("app DisplayBackend::connect");
            assert_eq!(app.welcome().session_version, 2);

            // Non-shell application session requesting Overlay is rejected by permission
            // (PlatformError::Backend, never Unsupported) and keeps the session healthy.
            assert_eq!(
                app.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(32, 24).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::Backend)
            );

            // Present Main first so the driver captures a Main-only baseline digest.
            let main_s = app
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size: PixelSize::new(160, 120).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create Main");
            {
                let buf = app.buffer(main_s).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x20, 0x40, 0x80, 0xFF];
                }
            }
            app.present(main_s, &[DamageRect::new(0, 0, 160, 120).unwrap()])
                .expect("present Main");
            let mut evs = Vec::new();
            let mut main_rel = false;
            for _ in 0..16 {
                evs.clear();
                let _ = app.wait(None, &mut evs).expect("wait Main release");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::Released { surface } if surface == main_s))
                {
                    main_rel = true;
                    break;
                }
            }
            assert!(main_rel, "Main initial commit must release");
            let _ = tx_main_only.send(());
            if rx_create_dlg.recv().is_err() {
                return;
            }

            // Create Dialog (120x72) and Popup (40x30) end-to-end.
            let dlg_s = app
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Dialog {
                        parent: Some(main_s),
                        modal: true,
                    },
                    size: PixelSize::new(120, 72).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create Dialog");
            {
                let buf = app.buffer(dlg_s).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x00, 0x80, 0x40, 0xC0];
                }
            }
            app.present(dlg_s, &[DamageRect::new(0, 0, 120, 72).unwrap()])
                .expect("present Dialog");

            let popup_s = app
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Popup {
                        parent: dlg_s,
                        anchor: DamageRect::new(8, 8, 16, 16).unwrap(),
                    },
                    size: PixelSize::new(40, 30).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create Popup");
            {
                let buf = app.buffer(popup_s).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x80, 0x20, 0x20, 0xC0];
                }
            }
            app.present(popup_s, &[DamageRect::new(0, 0, 40, 30).unwrap()])
                .expect("present Popup");

            // Drain Configure + Released for Dialog and Popup (auto-acking Dialog v2 Configure).
            let mut released = 0_usize;
            let mut popup_cfg = false;
            let mut dlg_cfg = false;
            for _ in 0..32 {
                evs.clear();
                let _ = app.wait(None, &mut evs).expect("app wait dialog/popup");
                for ev in &evs {
                    match *ev {
                        PlatformEvent::Released { .. } => released += 1,
                        PlatformEvent::Configure { surface, .. } if surface == popup_s => {
                            popup_cfg = true;
                        }
                        PlatformEvent::Configure { surface, .. } if surface == dlg_s => {
                            dlg_cfg = true;
                        }
                        _ => {}
                    }
                }
                if released >= 2 && popup_cfg && dlg_cfg {
                    break;
                }
            }
            assert!(released >= 2 && popup_cfg && dlg_cfg);

            // Destroy Popup cleanly, then re-present Main once so PopupDestroy is guaranteed
            // flushed and composited before capturing the pre-shell Main+Dialog baseline digest.
            app.destroy_surface(popup_s).expect("destroy Popup");
            app.present(main_s, &[DamageRect::new(0, 0, 1, 1).unwrap()])
                .expect("sync flush after PopupDestroy");
            for _ in 0..16 {
                evs.clear();
                let _ = app.wait(None, &mut evs).expect("wait sync release");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::Released { surface } if surface == main_s))
                {
                    break;
                }
            }
            let _ = tx_app_ready.send(());

            // Wait for privileged shell to connect, present Overlay, and then be hard-killed.
            if rx_shell_dead.recv().is_err() {
                return;
            }

            // After shell hard-kill: app session & views stay alive; Main accepts a new commit.
            {
                let buf = app.buffer(main_s).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x10, 0x90, 0x30, 0xFF];
                }
            }
            app.present(main_s, &[DamageRect::new(0, 0, 160, 120).unwrap()])
                .expect("present Main after shell kill");
            let mut saw_post_kill_release = false;
            for _ in 0..16 {
                evs.clear();
                let _ = app.wait(None, &mut evs).expect("wait post-kill release");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::Released { surface } if surface == main_s))
                {
                    saw_post_kill_release = true;
                    break;
                }
            }
            assert!(
                saw_post_kill_release,
                "Main commit after shell kill must release"
            );
            let _ = tx_app_post_kill.send(());

            // Verify keyboard input routes specifically to the surviving task-modal Dialog.
            if rx_keys_sent.recv().is_err() {
                return;
            }
            let mut got_press_on_dialog = false;
            for _ in 0..16 {
                evs.clear();
                let _ = app.wait(None, &mut evs).expect("wait post-kill key");
                if evs.iter().any(|e| {
                    matches!(
                        *e,
                        PlatformEvent::Key {
                            surface,
                            event,
                            ..
                        } if surface == dlg_s
                            && event.usage == HidUsage::new(KEY_A_PAGE, KEY_A_USAGE)
                            && event.action == KeyAction::Press
                    )
                }) {
                    got_press_on_dialog = true;
                    break;
                }
            }
            assert!(
                got_press_on_dialog,
                "keyboard input must route specifically to surviving modal Dialog after shell kill"
            );
            app.destroy_surface(dlg_s).expect("destroy Dialog");
            app.destroy_surface(main_s).expect("destroy Main");
            app.shutdown().expect("app shutdown");
            let _ = tx_done.send(());
        });

        let shell_handle = scope.spawn(move || {
            if rx_start_shell.recv().is_err() {
                return;
            }
            let clock = Arc::new(AtomicU64::new(200));
            let mut shell = DisplayBackend::connect(
                &shell_sock,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("shell DisplayBackend::connect");
            assert_eq!(shell.welcome().session_version, 2);

            // Privileged shell creates SurfaceRole::Overlay via 0x0101 ShellSurface v2.
            let overlay = shell
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(160, 40).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("shell create Overlay");
            let mut evs = Vec::new();
            let mut saw_cfg = false;
            for _ in 0..16 {
                evs.clear();
                let _ = shell.wait(None, &mut evs).expect("shell wait configure");
                if evs.iter().any(
                    |e| matches!(*e, PlatformEvent::Configure { surface, .. } if surface == overlay),
                ) {
                    saw_cfg = true;
                    break;
                }
            }
            assert!(saw_cfg, "shell Overlay must receive Configure");
            {
                let buf = shell.buffer(overlay).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x80, 0x60, 0x00, 0x80];
                }
            }
            shell
                .present(overlay, &[DamageRect::new(0, 0, 160, 40).unwrap()])
                .expect("present Overlay");

            let mut saw_rel = false;
            for _ in 0..16 {
                evs.clear();
                let _ = shell.wait(None, &mut evs).expect("shell wait release");
                if evs.iter().any(
                    |e| matches!(*e, PlatformEvent::Released { surface } if surface == overlay),
                ) {
                    saw_rel = true;
                    break;
                }
            }
            assert!(saw_rel, "shell Overlay must Release");
            let _ = tx_shell_ready.send(());
            let _ = rx_kill_shell.recv();
            // Hard-kill shell WITHOUT calling shutdown() or destroy_surface().
            drop(shell);
        });

        srv.step_until_recv(&rx_main_only, "Main-only commit");
        let (_, _, _, _, digest_main_only) = srv.read_back(0, 0).expect("read_back with Main only");
        tx_create_dlg.send(()).unwrap();

        srv.step_until_recv(&rx_app_ready, "Dialog+Popup setup and Popup teardown");
        let (_, _, _, _, digest_before_shell) = srv
            .read_back(0, 0)
            .expect("read_back before shell connects");
        assert_ne!(
            digest_before_shell, digest_main_only,
            "Dialog must visibly change baseline scanout pixels relative to Main alone"
        );
        tx_start_shell.send(()).unwrap();

        srv.step_until_recv(&rx_shell_ready, "shell Overlay present");
        let (_, _, _, _, digest_with_overlay) =
            srv.read_back(0, 0).expect("read_back with shell Overlay");
        assert_ne!(
            digest_with_overlay, digest_before_shell,
            "translucent shell Overlay must change composited scanout"
        );

        // Hard-kill shell and pump server until shell socket EOF is processed and Overlay reclaimed.
        tx_kill_shell.send(()).unwrap();
        shell_handle.join().unwrap();
        let mut digest_after_shell_kill = digest_with_overlay;
        for _ in 0..256 {
            srv.step(0);
            if let Some((_, _, _, _, d)) = srv.read_back(0, 0) {
                digest_after_shell_kill = d;
                if d == digest_before_shell {
                    break;
                }
            }
            std::thread::yield_now();
        }
        assert_eq!(
            digest_after_shell_kill, digest_before_shell,
            "hard-killing shell must reclaim Overlay and restore app Main+Dialog pixels byte-for-byte"
        );

        tx_shell_dead.send(()).unwrap();
        srv.step_until_recv(&rx_app_post_kill, "surviving app post-kill commit");
        let (_, _, _, _, digest_after_app_commit) = srv
            .read_back(0, 0)
            .expect("read_back after surviving app commits new frame");
        assert_ne!(
            digest_after_app_commit, digest_after_shell_kill,
            "surviving app commit after shell kill must update scanout"
        );

        // Inject key press/release and verify delivery to surviving modal Dialog.
        srv.inject_key(0, 500, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 500);
        srv.inject_key(0, 600, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 600);
        tx_keys_sent.send(()).unwrap();
        srv.step_until_recv(&rx_done, "post-kill key delivery to surviving Dialog");
        app_handle.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn db08_trusted_bar_shell_overlay_fallback_and_oversized_rejection() {
    let mut srv = ServerProcess::spawn_v2_with_trusted_bar(160, 120, 1, 24);
    let app_sock = srv.sock_path.clone();
    let shell_sock = srv.shell_path.clone();

    std::thread::scope(|scope| {
        let (tx_app_ready, rx_app_ready) = std::sync::mpsc::channel::<()>();
        let (tx_start_shell, rx_start_shell) = std::sync::mpsc::channel::<()>();
        let (tx_overlay_shown, rx_overlay_shown) = std::sync::mpsc::channel::<()>();
        let (tx_test_oversized, rx_test_oversized) = std::sync::mpsc::channel::<()>();
        let (tx_overlay_gone, rx_overlay_gone) = std::sync::mpsc::channel::<()>();
        let (tx_sync_app, rx_sync_app) = std::sync::mpsc::channel::<()>();
        let (tx_app_synced, rx_app_synced) = std::sync::mpsc::channel::<()>();
        let (tx_app_close, rx_app_close) = std::sync::mpsc::channel::<()>();

        let app_handle =
            scope.spawn(move || {
                let clock = Arc::new(AtomicU64::new(100));
                let mut app = DisplayBackend::connect(
                    &app_sock,
                    move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                    BTreeMap::new(),
                )
                .expect("app connect");
                let main_s = app
                    .create_surface(SurfaceRequest {
                        role: SurfaceRole::Main,
                        size: PixelSize::new(160, 96).unwrap(),
                        format: PixelFormat::Rgba8Premul,
                    })
                    .expect("create Main");
                {
                    let buf = app.buffer(main_s).unwrap();
                    for px in buf.bytes.as_chunks_mut::<4>().0 {
                        *px = [0x20, 0x40, 0x80, 0xFF];
                    }
                }
                app.present(main_s, &[DamageRect::new(0, 0, 160, 96).unwrap()])
                    .expect("present Main");
                let mut evs = Vec::new();
                for _ in 0..16 {
                    evs.clear();
                    let _ = app.wait(None, &mut evs).expect("wait Main release");
                    if evs.iter().any(
                        |e| matches!(*e, PlatformEvent::Released { surface } if surface == main_s),
                    ) {
                        break;
                    }
                }
                let _ = tx_app_ready.send(());

                if rx_sync_app.recv().is_err() {
                    return;
                }
                // Trigger one minimal present so the server composites the post-overlay-destroy frame.
                app.present(main_s, &[DamageRect::new(0, 0, 1, 1).unwrap()])
                    .expect("sync Main");
                for _ in 0..16 {
                    evs.clear();
                    let _ = app.wait(None, &mut evs).expect("wait sync release");
                    if evs.iter().any(
                        |e| matches!(*e, PlatformEvent::Released { surface } if surface == main_s),
                    ) {
                        break;
                    }
                }
                let _ = tx_app_synced.send(());

                // Main stays until the test has read the frame back. Once the server has
                // taken its removal, the frames that follow lack it.
                if rx_app_close.recv().is_err() {
                    return;
                }
                app.destroy_surface(main_s).expect("destroy Main");
                app.shutdown().expect("app shutdown");
            });

        let shell_handle = scope.spawn(move || {
            if rx_start_shell.recv().is_err() {
                return;
            }
            let clock = Arc::new(AtomicU64::new(200));
            let mut shell = DisplayBackend::connect(
                &shell_sock,
                move || MonoTime::from_nanos(clock.load(Ordering::Relaxed)),
                BTreeMap::new(),
            )
            .expect("shell connect");
            assert_eq!(shell.welcome().session_version, 2);

            // (a) Fitting Overlay (160x40): initial (0,0) encroaches on 24 px trusted bar and is
            // rejected by the server; DisplayBackend retries at bottom y = 120 - 40 = 80 and succeeds.
            let overlay = shell
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(160, 40).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("fitting shell Overlay must succeed via bottom fallback");
            let mut evs = Vec::new();
            let mut saw_cfg = false;
            for _ in 0..16 {
                evs.clear();
                let _ = shell.wait(None, &mut evs).expect("shell wait configure");
                if evs.iter().any(
                    |e| matches!(*e, PlatformEvent::Configure { surface, .. } if surface == overlay),
                ) {
                    saw_cfg = true;
                    break;
                }
            }
            assert!(saw_cfg, "fallback shell Overlay must receive Configure");
            {
                let buf = shell.buffer(overlay).unwrap();
                for px in buf.bytes.as_chunks_mut::<4>().0 {
                    *px = [0x80, 0x60, 0x00, 0x80];
                }
            }
            shell
                .present(overlay, &[DamageRect::new(0, 0, 160, 40).unwrap()])
                .expect("present fallback Overlay");
            let mut saw_rel = false;
            for _ in 0..16 {
                evs.clear();
                let _ = shell.wait(None, &mut evs).expect("shell wait release");
                if evs.iter().any(
                    |e| matches!(*e, PlatformEvent::Released { surface } if surface == overlay),
                ) {
                    saw_rel = true;
                    break;
                }
            }
            assert!(saw_rel, "fallback shell Overlay must Release");
            let _ = tx_overlay_shown.send(());

            if rx_test_oversized.recv().is_err() {
                return;
            }
            // (b) Oversized Overlays: 160x100 (retry_y = 20 < 24 still encroaches on trusted bar)
            // and full-height 160x120 (retry_y = 0) must both fail with InvalidArgument, clean up
            // wire objects/buffers, and leave the shell session healthy.
            assert_eq!(
                shell.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(160, 100).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::InvalidArgument)
            );
            assert_eq!(
                shell.create_surface(SurfaceRequest {
                    role: SurfaceRole::Overlay,
                    size: PixelSize::new(160, 120).unwrap(),
                    format: PixelFormat::Rgba8Premul,
                }),
                Err(PlatformError::InvalidArgument)
            );
            assert_eq!(
                shell.live_surface_count(),
                1,
                "failed oversized Overlays must not leak local surfaces"
            );
            assert_eq!(
                shell.live_buffer_count(),
                1,
                "failed oversized Overlays must reclaim SHM buffers"
            );

            // Session remains completely healthy: destroy the live Overlay and shut down cleanly.
            shell
                .destroy_surface(overlay)
                .expect("destroy live Overlay after oversized rejections");
            assert_eq!(shell.live_surface_count(), 0);
            shell.shutdown().expect("shell shutdown");
            let _ = tx_overlay_gone.send(());
        });

        srv.step_until_recv(&rx_app_ready, "app Main under trusted bar");
        let (_, _, _, _, strip_before) = srv
            .read_back_strip(0, 0, 24)
            .expect("strip read_back before Overlay");
        let (_, _, _, _, frame_before) =
            srv.read_back(0, 0).expect("frame read_back before Overlay");
        tx_start_shell.send(()).unwrap();

        srv.step_until_recv(&rx_overlay_shown, "fallback shell Overlay present");
        let (_, _, _, _, strip_with_overlay) = srv
            .read_back_strip(0, 0, 24)
            .expect("strip read_back with Overlay");
        let (_, _, _, _, frame_with_overlay) =
            srv.read_back(0, 0).expect("frame read_back with Overlay");
        assert_ne!(
            frame_with_overlay, frame_before,
            "bottom-fallback shell Overlay must visibly render below the trusted bar"
        );
        assert_eq!(
            strip_with_overlay, strip_before,
            "bottom-fallback shell Overlay must have zero intrusion into the top 24 px trusted bar"
        );
        tx_test_oversized.send(()).unwrap();

        srv.step_until_recv(&rx_overlay_gone, "oversized rejections and clean teardown");
        shell_handle.join().unwrap();
        tx_sync_app.send(()).unwrap();
        srv.step_until_recv(&rx_app_synced, "post-teardown sync frame");
        let (_, _, _, _, strip_after) = srv
            .read_back_strip(0, 0, 24)
            .expect("strip read_back after Overlay destroy");
        let (_, _, _, _, frame_after) = srv
            .read_back(0, 0)
            .expect("frame read_back after Overlay destroy");
        tx_app_close.send(()).unwrap();
        app_handle.join().unwrap();
        assert_eq!(strip_after, strip_before);
        assert_eq!(frame_after, frame_before);
    });

    assert!(srv.stop().success());
}

#[test]
fn db09_clipboard_v1_unsupported_and_v2_reconnect_rebind() {
    let mut srv1 = ServerProcess::spawn(64, 48, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock_ns = Arc::new(AtomicU64::new(1_000));

    let (tx_v1_done, rx_v1_done) = std::sync::mpsc::channel::<()>();
    let (tx_v2_up, rx_v2_up) = std::sync::mpsc::channel::<()>();
    let (tx_v2_focused, rx_v2_focused) = std::sync::mpsc::channel::<()>();
    let (tx_key_injected, rx_key_injected) = std::sync::mpsc::channel::<()>();
    let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();

    let srv2 = std::thread::scope(|scope| {
        let sock_for_client = sock_path.clone();
        let clk = Arc::clone(&clock_ns);
        let handle = scope.spawn(move || {
            let clk_t = Arc::clone(&clk);
            let transport = HostClientTransport::connect(&sock_for_client, move || {
                MonoTime::from_nanos(clk_t.load(Ordering::Relaxed))
            })
            .expect("connect v1 server");
            let sock_rc = sock_for_client.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_wait = Arc::clone(&clk);
            let mut backend = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport,
                Arc::clone(&clk),
                BTreeMap::new(),
                ReconnectPolicy::host_default(),
                move || {
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock_rc, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |delay_ns| {
                    clk_wait.fetch_add(delay_ns, Ordering::Relaxed);
                },
            )
            .expect("v1 DisplayBackend");

            assert_eq!(backend.welcome().session_version, 1);
            assert_eq!(backend.current_epoch(), Epoch::new(1));
            let size = PixelSize::new(64, 48).unwrap();
            let s1 = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create v1 surface");
            let mut evs = Vec::new();
            let mut focused = false;
            for _ in 0..16 {
                evs.clear();
                let _ = backend.wait(None, &mut evs).expect("wait v1 focus");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s1))
                {
                    focused = true;
                    break;
                }
            }
            assert!(focused, "v1 main surface must receive FocusIn");
            assert!(backend.clipboard_offer_types().is_empty());
            assert_eq!(
                backend.set_clipboard(
                    s1,
                    ClipboardSnapshot::new(vec!["text/plain".into()], b"v1".to_vec()),
                ),
                Err(PlatformError::Unsupported)
            );
            assert_eq!(
                backend.get_clipboard(s1, "text/plain"),
                Err(PlatformError::Unsupported)
            );
            tx_v1_done.send(()).unwrap();
            rx_v2_up.recv().unwrap();

            // Reconnect transparently onto v2 server (epoch 2), rebinding Clipboard and clearing state.
            evs.clear();
            assert_eq!(backend.wait(None, &mut evs), Ok(WaitEnd::Events));
            assert!(
                evs.contains(&PlatformEvent::SurfaceLost {
                    surface: s1,
                    new_epoch: Epoch::new(2),
                }),
                "expected SurfaceLost on epoch 2, got {evs:?}"
            );
            assert_eq!(backend.current_epoch(), Epoch::new(2));
            assert_eq!(backend.welcome().session_version, 2);
            assert_eq!(backend.welcome().has_clipboard(), Some(1));
            assert!(backend.clipboard_offer_types().is_empty());

            backend
                .destroy_surface(s1)
                .expect("destroy lost v1 surface");
            let s2 = backend
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("create v2 surface");
            let mut focused_v2 = false;
            for _ in 0..16 {
                evs.clear();
                let _ = backend.wait(None, &mut evs).expect("wait v2 focus");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s2))
                {
                    focused_v2 = true;
                    break;
                }
            }
            assert!(focused_v2, "v2 rebuilt surface must receive FocusIn");
            tx_v2_focused.send(()).unwrap();
            rx_key_injected.recv().unwrap();

            let mut routed_count = 0_usize;
            for _ in 0..16 {
                evs.clear();
                let _ = backend.wait(None, &mut evs).expect("wait v2 keys");
                routed_count += evs
                    .iter()
                    .filter(|e| matches!(**e, PlatformEvent::Key { surface, .. } if surface == s2))
                    .count();
                if routed_count >= 2 {
                    break;
                }
            }
            assert!(routed_count >= 2, "expected Press+Release after reconnect");

            backend
                .set_clipboard(
                    s2,
                    ClipboardSnapshot::new(vec!["text/plain".into()], b"after-reconnect".to_vec()),
                )
                .expect("v2 set_clipboard after reconnect");

            // Clipboard.OfferAvailable updates cached offer metadata without emitting a
            // PlatformEvent, so wait with a short blocking poll deadline if not yet cached.
            let mut offer_seen = backend.clipboard_offer_types() == ["text/plain"];
            for _ in 0..64 {
                if offer_seen {
                    break;
                }
                evs.clear();
                let dl = backend.now().saturating_add_nanos(5_000_000);
                let _ = backend.wait(Some(dl), &mut evs).expect("wait offer");
                if backend.clipboard_offer_types() == ["text/plain"] {
                    offer_seen = true;
                    break;
                }
            }
            assert!(offer_seen, "expected OfferAvailable after v2 set_clipboard");
            assert_eq!(
                backend.get_clipboard(s2, "text/plain"),
                Ok(Some(ClipboardData::new(
                    "text/plain".into(),
                    b"after-reconnect".to_vec(),
                )))
            );
            backend.shutdown().expect("shutdown");
            tx_done.send(()).unwrap();
        });

        srv1.step_until_recv(&rx_v1_done, "v1 unsupported checks");
        srv1.kill_now();
        let mut srv2 = ServerProcess::spawn_on_paths_v2(sock_path, ctrl_path, 64, 48, 2);
        tx_v2_up.send(()).unwrap();

        srv2.step_until_recv(&rx_v2_focused, "v2 reconnect and focus");
        srv2.inject_key(0, 10_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv2.inject_packet_end(0, 10_000);
        srv2.inject_key(0, 20_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv2.inject_packet_end(0, 20_000);
        let _ = srv2.step(0);
        tx_key_injected.send(()).unwrap();

        srv2.step_until_recv(&rx_done, "v2 post-reconnect clipboard mediation");
        handle.join().unwrap();
        srv2
    });

    assert!(srv2.stop().success());
}

#[test]
fn db10_clipboard_two_client_cross_process_mediation_and_restart() {
    let mut srv1 = ServerProcess::spawn_v2(64, 48, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();

    let payload_4096: Vec<u8> = (0..MAX_CLIPBOARD_BYTES)
        .map(|i| u8::try_from((i * 13 + 7) % 251).unwrap())
        .collect();
    let expected_types = vec![
        "application/x-kosmo-math;v=1".to_owned(),
        "text/plain".to_owned(),
    ];

    let (tx_c1_ready, rx_c1_ready) = std::sync::mpsc::channel::<()>();
    let (tx_c1_keys, rx_c1_keys) = std::sync::mpsc::channel::<()>();
    let (tx_c1_copied, rx_c1_copied) = std::sync::mpsc::channel::<()>();
    let (tx_c2_start, rx_c2_start) = std::sync::mpsc::channel::<()>();
    let (tx_c2_focused, rx_c2_focused) = std::sync::mpsc::channel::<()>();
    let (tx_c1_check_unfocused, rx_c1_check_unfocused) = std::sync::mpsc::channel::<()>();
    let (tx_c1_done, rx_c1_done) = std::sync::mpsc::channel::<()>();
    let (tx_c2_keys, rx_c2_keys) = std::sync::mpsc::channel::<()>();
    let (tx_c2_pasted, rx_c2_pasted) = std::sync::mpsc::channel::<()>();
    let (tx_srv2_up, rx_srv2_up) = std::sync::mpsc::channel::<()>();
    let (tx_c2_rebuilt, rx_c2_rebuilt) = std::sync::mpsc::channel::<()>();
    let (tx_srv2_keys, rx_srv2_keys) = std::sync::mpsc::channel::<()>();
    let (tx_c2_done, rx_c2_done) = std::sync::mpsc::channel::<()>();

    let srv2 = std::thread::scope(|scope| {
        let sock_c1 = sock_path.clone();
        let types_c1 = expected_types.clone();
        let bytes_c1 = payload_4096.clone();
        let h1 =
            scope.spawn(move || {
                let clk = Arc::new(AtomicU64::new(100));
                let mut c1 = DisplayBackend::connect(
                    &sock_c1,
                    move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)),
                    BTreeMap::new(),
                )
                .expect("connect c1");
                let size = PixelSize::new(64, 48).unwrap();
                let s1 = c1
                    .create_surface(SurfaceRequest {
                        role: SurfaceRole::Main,
                        size,
                        format: PixelFormat::Rgba8Premul,
                    })
                    .expect("c1 create_surface");

                let mut evs = Vec::new();
                let mut focused = false;
                for _ in 0..16 {
                    evs.clear();
                    let _ = c1.wait(None, &mut evs).expect("c1 wait focus");
                    if evs.iter().any(
                        |e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s1),
                    ) {
                        focused = true;
                        break;
                    }
                }
                assert!(focused, "c1 must receive FocusIn");
                tx_c1_ready.send(()).unwrap();
                rx_c1_keys.recv().unwrap();

                // Drain Press + Release so Press->Release->Copy carries the Release trace serial.
                let mut saw_press = false;
                let mut saw_release = false;
                for _ in 0..16 {
                    evs.clear();
                    let _ = c1.wait(None, &mut evs).expect("c1 wait keys");
                    for ev in &evs {
                        if let PlatformEvent::Key { surface, event, .. } = *ev
                            && surface == s1
                        {
                            if event.action == KeyAction::Press {
                                saw_press = true;
                            } else if event.action == KeyAction::Release {
                                saw_release = true;
                            }
                        }
                    }
                    if saw_press && saw_release {
                        break;
                    }
                }
                assert!(saw_press && saw_release, "c1 must receive Press+Release");

                c1.set_clipboard(s1, ClipboardSnapshot::new(types_c1, bytes_c1))
                    .expect("c1 set_clipboard 4096 B");
                tx_c1_copied.send(()).unwrap();

                // After c2 takes focus, verify server-side AND client-side unfocused rejection.
                rx_c1_check_unfocused.recv().unwrap();
                assert_eq!(
                    c1.get_clipboard(s1, "text/plain"),
                    Err(PlatformError::InvalidArgument),
                    "server must reject unfocused c1 read as PermissionDenied -> InvalidArgument"
                );
                assert_eq!(
                    c1.set_clipboard(
                        s1,
                        ClipboardSnapshot::new(vec!["text/plain".into()], b"hijack".to_vec()),
                    ),
                    Err(PlatformError::InvalidArgument),
                    "server must reject unfocused c1 write as PermissionDenied -> InvalidArgument"
                );

                let mut saw_focus_out = false;
                for _ in 0..16 {
                    evs.clear();
                    let _ = c1.wait(None, &mut evs).expect("c1 wait focus_out");
                    if evs.iter().any(
                        |e| matches!(*e, PlatformEvent::FocusOut { surface, .. } if surface == s1),
                    ) {
                        saw_focus_out = true;
                        break;
                    }
                }
                assert!(saw_focus_out, "c1 must receive FocusOut when c2 focuses");
                assert!(c1.clipboard_offer_types().is_empty());
                assert_eq!(
                    c1.get_clipboard(s1, "text/plain"),
                    Err(PlatformError::InvalidArgument),
                    "local focus gate must reject unfocused c1 after FocusOut"
                );
                c1.shutdown().expect("c1 shutdown");
                tx_c1_done.send(()).unwrap();
            });

        let sock_c2 = sock_path.clone();
        let types_c2 = expected_types.clone();
        let bytes_c2 = payload_4096.clone();
        let h2 = scope.spawn(move || {
            rx_c2_start.recv().unwrap();
            let clk = Arc::new(AtomicU64::new(200));
            let clk_t = Arc::clone(&clk);
            let transport = HostClientTransport::connect(&sock_c2, move || {
                MonoTime::from_nanos(clk_t.load(Ordering::Relaxed))
            })
            .expect("connect c2");
            let sock_rc = sock_c2.clone();
            let clk_rc = Arc::clone(&clk);
            let clk_wait = Arc::clone(&clk);
            let mut c2 = DisplayBackend::from_transport_with_virtual_clock_and_reconnect(
                transport,
                Arc::clone(&clk),
                BTreeMap::new(),
                ReconnectPolicy::host_default(),
                move || {
                    let c = Arc::clone(&clk_rc);
                    HostClientTransport::connect(&sock_rc, move || {
                        MonoTime::from_nanos(c.load(Ordering::Relaxed))
                    })
                    .map_err(|_| TransportError::Closed)
                },
                move |delay_ns| {
                    clk_wait.fetch_add(delay_ns, Ordering::Relaxed);
                },
            )
            .expect("c2 DisplayBackend");

            let size = PixelSize::new(64, 48).unwrap();
            let s2 = c2
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("c2 create_surface");

            let mut evs = Vec::new();
            let mut focused = false;
            for _ in 0..16 {
                evs.clear();
                let _ = c2.wait(None, &mut evs).expect("c2 wait focus");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s2))
                {
                    focused = true;
                    break;
                }
            }
            assert!(focused, "c2 must receive FocusIn");

            // Clipboard.OfferAvailable updates cached offer metadata without emitting a
            // PlatformEvent, so check cache first and otherwise wait with a short blocking deadline.
            let mut offer_matched = c2.clipboard_offer_types() == types_c2.as_slice();
            for _ in 0..64 {
                if offer_matched {
                    break;
                }
                evs.clear();
                let dl = c2.now().saturating_add_nanos(5_000_000);
                let _ = c2.wait(Some(dl), &mut evs).expect("c2 wait offer");
                if c2.clipboard_offer_types() == types_c2.as_slice() {
                    offer_matched = true;
                    break;
                }
            }
            assert!(
                offer_matched,
                "c2 must receive OfferAvailable upon focus gain, got {:?}",
                c2.clipboard_offer_types()
            );

            // Stale serial (0 < server min_fresh_serial from c1 Press) must be rejected as InvalidArgument.
            assert_eq!(
                c2.get_clipboard(s2, "text/plain"),
                Err(PlatformError::InvalidArgument),
                "read before fresh input serial on c2 must fail with InvalidArgument"
            );
            tx_c2_focused.send(()).unwrap();
            rx_c2_keys.recv().unwrap();

            // Press->Release->Paste: receive fresh input on c2 and read full 4096 B snapshot.
            let mut saw_press = false;
            let mut saw_release = false;
            for _ in 0..16 {
                evs.clear();
                let _ = c2.wait(None, &mut evs).expect("c2 wait keys");
                for ev in &evs {
                    if let PlatformEvent::Key { surface, event, .. } = *ev
                        && surface == s2
                    {
                        if event.action == KeyAction::Press {
                            saw_press = true;
                        } else if event.action == KeyAction::Release {
                            saw_release = true;
                        }
                    }
                }
                if saw_press && saw_release {
                    break;
                }
            }
            assert!(saw_press && saw_release, "c2 must receive Press+Release");

            let math_data = c2
                .get_clipboard(s2, "application/x-kosmo-math;v=1")
                .expect("c2 get math")
                .expect("math snapshot present");
            assert_eq!(math_data.media_type, "application/x-kosmo-math;v=1");
            assert_eq!(math_data.bytes, bytes_c2);

            let plain_data = c2
                .get_clipboard(s2, "text/plain")
                .expect("c2 get plain")
                .expect("plain snapshot present");
            assert_eq!(plain_data.media_type, "text/plain");
            assert_eq!(plain_data.bytes, bytes_c2);
            assert_eq!(c2.get_clipboard(s2, "text/html"), Ok(None));

            tx_c2_pasted.send(()).unwrap();
            rx_srv2_up.recv().unwrap();

            // After server restart (epoch 2), clipboard must start empty.
            evs.clear();
            assert_eq!(c2.wait(None, &mut evs), Ok(WaitEnd::Events));
            assert!(evs.contains(&PlatformEvent::SurfaceLost {
                surface: s2,
                new_epoch: Epoch::new(2),
            }));
            assert!(c2.clipboard_offer_types().is_empty());
            c2.destroy_surface(s2).expect("destroy lost s2");
            let s3 = c2
                .create_surface(SurfaceRequest {
                    role: SurfaceRole::Main,
                    size,
                    format: PixelFormat::Rgba8Premul,
                })
                .expect("c2 rebuild s3");
            let mut focused_e2 = false;
            for _ in 0..16 {
                evs.clear();
                let _ = c2.wait(None, &mut evs).expect("c2 wait e2 focus");
                if evs
                    .iter()
                    .any(|e| matches!(*e, PlatformEvent::FocusIn { surface, .. } if surface == s3))
                {
                    focused_e2 = true;
                    break;
                }
            }
            assert!(focused_e2, "c2 rebuilt s3 must receive FocusIn");
            tx_c2_rebuilt.send(()).unwrap();
            rx_srv2_keys.recv().unwrap();

            let mut routed_count = 0_usize;
            for _ in 0..16 {
                evs.clear();
                let _ = c2.wait(None, &mut evs).expect("c2 wait e2 keys");
                routed_count += evs
                    .iter()
                    .filter(|e| matches!(**e, PlatformEvent::Key { surface, .. } if surface == s3))
                    .count();
                if routed_count >= 2 {
                    break;
                }
            }
            assert!(routed_count >= 2, "c2 must receive fresh e2 input");
            assert!(c2.clipboard_offer_types().is_empty());
            assert_eq!(
                c2.get_clipboard(s3, "text/plain"),
                Ok(None),
                "clipboard must be empty after server restart"
            );
            c2.shutdown().expect("c2 shutdown");

            #[cfg(feature = "call-probes")]
            assert_eq!(
                kosmo_testkit::probes::check(&[
                    "kosmo-backend-display::set_clipboard",
                    "kosmo-backend-display::get_clipboard",
                    "kosmo-client::clipboard_set",
                    "kosmo-client::clipboard_read",
                ]),
                Ok(())
            );

            tx_c2_done.send(()).unwrap();
        });

        srv1.step_until_recv(&rx_c1_ready, "c1 focus");
        srv1.inject_key(0, 10_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv1.inject_packet_end(0, 10_000);
        srv1.inject_key(0, 20_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv1.inject_packet_end(0, 20_000);
        let _ = srv1.step(0);
        tx_c1_keys.send(()).unwrap();

        srv1.step_until_recv(&rx_c1_copied, "c1 4096 B set_clipboard");
        tx_c2_start.send(()).unwrap();
        srv1.step_until_recv(&rx_c2_focused, "c2 focus, offer, and stale serial reject");

        tx_c1_check_unfocused.send(()).unwrap();
        srv1.step_until_recv(&rx_c1_done, "c1 unfocused rejection and shutdown");
        h1.join().unwrap();

        srv1.inject_key(0, 30_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv1.inject_packet_end(0, 30_000);
        srv1.inject_key(0, 40_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv1.inject_packet_end(0, 40_000);
        let _ = srv1.step(0);
        tx_c2_keys.send(()).unwrap();

        srv1.step_until_recv(&rx_c2_pasted, "c2 cross-client 4096 B paste");
        srv1.kill_now();
        let mut srv2 = ServerProcess::spawn_on_paths_v2(sock_path, ctrl_path, 64, 48, 2);
        tx_srv2_up.send(()).unwrap();

        srv2.step_until_recv(&rx_c2_rebuilt, "c2 reconnect on restarted server");
        srv2.inject_key(0, 50_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv2.inject_packet_end(0, 50_000);
        srv2.inject_key(0, 60_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv2.inject_packet_end(0, 60_000);
        let _ = srv2.step(0);
        tx_srv2_keys.send(()).unwrap();

        srv2.step_until_recv(&rx_c2_done, "c2 empty clipboard check after restart");
        h2.join().unwrap();
        srv2
    });

    assert!(srv2.stop().success());
}

/// Connects a client in this thread. The server takes one step after each call
/// of the client and in each wait that finds nothing to take.
fn stepped_client(server: &Arc<Mutex<ServerProcess>>) -> DisplayBackend<HostClientTransport> {
    let sock_path = server.lock().unwrap().sock_path.clone();
    let mut transport =
        HostClientTransport::connect(&sock_path, || MonoTime::ZERO).expect("connect");
    let stepped = Arc::clone(server);
    transport.set_step_hook(move || {
        stepped.lock().unwrap().step(0);
    });
    DisplayBackend::from_transport(transport, || MonoTime::ZERO, BTreeMap::new())
        .expect("handshake")
}

fn main_surface(client: &mut DisplayBackend<HostClientTransport>) -> SurfaceId {
    client
        .create_surface(SurfaceRequest {
            role: SurfaceRole::Main,
            size: PixelSize::new(32, 32).unwrap(),
            format: PixelFormat::Xrgb8888,
        })
        .expect("create surface")
}

/// Takes events until a wait gives none. That wait has told the server how far
/// the client has read, and the server has answered.
fn settle(client: &mut DisplayBackend<HostClientTransport>) -> Vec<PlatformEvent> {
    let mut events = Vec::new();
    for _ in 0..64 {
        let end = client.wait(Some(MonoTime::ZERO), &mut events);
        if end.expect("wait") != WaitEnd::Events {
            return events;
        }
    }
    panic!("the client did not settle: {events:?}");
}

#[test]
fn db11_overflow_leaves_the_focus_once_when_it_moved_to_another_client() {
    let server = Arc::new(Mutex::new(ServerProcess::spawn_v2(32, 32, 1)));
    let mut first = stepped_client(&server);
    let surface = main_surface(&mut first);
    let stamp = settle(&mut first)
        .iter()
        .find_map(|event| match *event {
            PlatformEvent::FocusIn { surface: of, stamp } if of == surface => Some(stamp),
            _ => None,
        })
        .expect("the first client has the focus");

    // The client takes the press of 'a' and then no event for a while.
    server
        .lock()
        .unwrap()
        .inject_key_packet(1_000, KEY_A_USAGE, true);
    let held = settle(&mut first);
    assert!(
        matches!(held[..], [PlatformEvent::Key { event, .. }]
            if event.usage == HidUsage::new(KEY_A_PAGE, KEY_A_USAGE)
                && event.action == KeyAction::Press),
        "{held:?}"
    );

    // 40 presses and releases of 'b' are 80 events: 64 of them fill the queue,
    // the next one makes it an overflow, and the rest are dropped.
    {
        let mut server = server.lock().unwrap();
        for pair in 0..40 {
            let time_ns = 2_000 + pair * 200;
            server.inject_key_packet(time_ns, KEY_B_USAGE, true);
            server.inject_key_packet(time_ns + 100, KEY_B_USAGE, false);
        }
        assert_eq!(server.step(0), (0, C_E as u64 + 1), "64 keys, an overflow");
        // So the release of 'a' never arrives.
        server.inject_key_packet(20_000, KEY_A_USAGE, false);
        assert_eq!(server.step(0), (0, 0), "still in overflow");
    }

    // Neither does the leave when the focus goes to a second client.
    let mut second = stepped_client(&server);
    let _ = main_surface(&mut second);
    assert!(
        settle(&mut second)
            .iter()
            .any(|event| matches!(event, PlatformEvent::FocusIn { .. })),
        "the second client has the focus"
    );

    let after = settle(&mut first);
    let (keys, rest) = after.split_at(C_E);
    assert!(
        keys.iter().all(|event| matches!(
            *event,
            PlatformEvent::Key { surface: of, stamp: with, event }
                if of == surface
                    && with == stamp
                    && event.usage == HidUsage::new(KEY_A_PAGE, KEY_B_USAGE)
                    && !event.synthetic
        )),
        "{keys:?}"
    );
    let focus_and_keys: Vec<_> = rest
        .iter()
        .filter(|event| {
            matches!(
                event,
                PlatformEvent::FocusIn { .. }
                    | PlatformEvent::FocusOut { .. }
                    | PlatformEvent::Key { .. }
            )
        })
        .collect();
    assert_eq!(
        focus_and_keys,
        [&PlatformEvent::FocusOut { surface, stamp }]
    );
    assert!(settle(&mut first).is_empty(), "no enter follows");

    second.shutdown().expect("shutdown");
    first.shutdown().expect("shutdown");
    drop((first, second));
    let Ok(server) = Arc::try_unwrap(server) else {
        panic!("a client still holds the server");
    };
    assert!(server.into_inner().unwrap().stop().success());
}
