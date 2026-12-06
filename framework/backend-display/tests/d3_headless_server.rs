//! Cross-process integration tests driving [`DisplayBackend<HostClientTransport>`]
//! via `kosmo-platform` traits against the step-mode `kosmo-server-headless` binary.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test harness and assertions"
)]

use std::collections::BTreeMap;
use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use kosmo_backend_display::DisplayBackend;
use kosmo_platform::{
    Capabilities, Clock, EventSource, PixelSize, Platform, PlatformError, PlatformEvent, Presenter,
    ResourceId, ResourceProvider, SurfacePort, SurfaceRequest, SurfaceRole, WaitEnd,
};
use kosmo_testkit::pixels::PixelDigest;
use kosmo_types::{
    DamageRect, Epoch, FocusGen, HidUsage, KeyAction, KeyMeaning, MonoTime, PixelFormat,
};

const CMD_STEP: u8 = 1;
const CMD_INJECT_INPUT: u8 = 3;
const CMD_READ_BACK: u8 = 4;
const CMD_STOP: u8 = 5;

const KEY_A_PAGE: u16 = 0x07;
const KEY_A_USAGE: u16 = 0x04;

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

    let workspace_tmp = repo_root().join("framework").join("target").join("tmp");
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
    fn spawn(width: u32, height: u32, epoch: u64) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = socket_dir();
        let sock = dir.join(format!("k-db3-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-db3-{pid}-{seq}.ctrl"));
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
            ])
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
