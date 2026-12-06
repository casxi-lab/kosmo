//! D2 cross-process integration tests (`HC01`–`HC06`, `HD01`, `HE01`) driving
//! `kosmo-client` against the real `kosmo-server-headless` step-mode binary.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test harness and assertions"
)]

use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use kosmo_client::channel::ChannelTransport;
use kosmo_client::host::HostClientTransport;
use kosmo_client::session::{ClientError, ClientEvent, ClientSession};
use kosmo_client::transport::ClientTransport;
use kosmo_proto::{
    DamageRectList, Event, InterfaceId, MAX_FRAME, ObjectId, ObjectTable, RawDamageRect, Request,
    encode_event, encode_request,
};
use kosmo_types::{
    BufferDesc, Epoch, FocusGen, HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime,
    PixelFormat,
};

const CMD_STEP: u8 = 1;
const CMD_ADVANCE_TIME: u8 = 2;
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
            let bin = root
                .join("display")
                .join("target")
                .join("debug")
                .join("kosmo-server-headless");
            assert!(bin.is_file(), "missing binary at {}", bin.display());
            bin
        })
        .as_path()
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
        let dir = std::env::temp_dir();
        let sock = dir.join(format!("k-t04-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("k-t04-{pid}-{seq}.ctrl"));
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
        let mut child = Command::new(bin)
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

        let mut ctrl_stream = None;
        for _ in 0..5_000_000 {
            match UnixStream::connect(&ctrl_path) {
                Ok(s) => {
                    ctrl_stream = Some(s);
                    break;
                }
                Err(_) => {
                    if let Ok(Some(status)) = child.try_wait() {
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
        let ctrl_stream = ctrl_stream.expect("timed out connecting to server control socket");
        Self {
            child: Some(child),
            sock_path,
            shell_path,
            ctrl_path,
            ctrl: Some(ctrl_stream),
        }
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
            .expect("read CMD_ADVANCE_TIME");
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

fn connect_host(path: &str, clock_ns: Arc<AtomicU64>) -> HostClientTransport {
    HostClientTransport::connect(path, move || {
        MonoTime::from_nanos(clock_ns.load(Ordering::Relaxed))
    })
    .expect("connect to kosmo-server-headless")
}

#[test]
fn hc01_handshake_bind_and_ping_pong() {
    let mut srv = ServerProcess::spawn(800, 480, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    let welcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).expect("Hello/Welcome");
            let w = session.welcome().clone();
            let seat = session
                .bind_global(InterfaceId::Seat, 1, None)
                .expect("Bind Seat");
            let _kb = session.get_keyboard(seat, None).expect("GetKeyboard");
            w
        });
        srv.step(1);
        srv.step(2);
        srv.step(3);
        handle.join().unwrap()
    });

    assert_eq!(welcome.epoch, Epoch::new(1));
    assert_eq!(welcome.output_width, 800);
    assert_eq!(welcome.output_height, 480);
    assert!(welcome.session_version >= 1);
    let status = srv.stop();
    assert!(status.success());

    let clock_c = Arc::new(AtomicU64::new(100));
    let (mut ct, mut srv_end) =
        ChannelTransport::new_pair(move || MonoTime::from_nanos(clock_c.load(Ordering::Relaxed)));
    let table = ObjectTable::with_session(1).unwrap();
    ct.set_step_hook({
        let mut srv_end = srv_end.clone();
        move |_| {
            let mut buf = [0_u8; MAX_FRAME];
            if srv_end.take_call(&mut buf).is_some() {
                let ev = Event::Welcome {
                    epoch: Epoch::new(5),
                    formats: kosmo_proto::FormatSet::EMPTY,
                    output_width: 640,
                    output_height: 480,
                    session_version: 1,
                    interfaces: kosmo_proto::InterfaceList::new(),
                };
                let mut rep = [0_u8; MAX_FRAME];
                let n = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
                srv_end.reply(&rep[..n]).unwrap();
            }
        }
    });
    let mut session = ClientSession::connect(ct, 1, None).unwrap();
    let mut ping_buf = [0_u8; MAX_FRAME];
    let ping_len = encode_event(
        ObjectId::SESSION,
        &Event::Ping { serial: 42 },
        &mut ping_buf,
    )
    .unwrap();
    srv_end.post(&ping_buf[..ping_len]).unwrap();
    let _ = session.drain_events().unwrap();
    assert_eq!(session.queued_sent(), 1);
    let mut qbuf = [0_u8; MAX_FRAME];
    let qn = srv_end.take_queued(&mut qbuf).expect("Pong queued");
    let decoded = kosmo_proto::decode_request(&qbuf[..qn], &table).unwrap();
    assert_eq!(decoded.request, Request::Pong { serial: 42 });
}

#[test]
fn hc02_shared_memory_commit_release_and_reuse() {
    let mut srv = ServerProcess::spawn(16, 8, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let desc = BufferDesc::new(16, 8, 64, PixelFormat::Rgba8Premul).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let view = session.create_app_view(surf, None).unwrap();

            session.buffer_pixels_mut(buf).unwrap().fill(0x22);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 16, 8));
            let seq1 = session.commit(surf, buf, dmg).unwrap();
            assert_eq!(seq1, 1);
            assert!(session.is_buffer_busy(buf));
            assert_eq!(
                session.buffer_pixels_mut(buf).err(),
                Some(ClientError::BufferBusy)
            );

            session.wait_events(None).unwrap();
            let mut got_configure = false;
            let mut got_released = false;
            while let Some(ev) = session.pop_event() {
                match ev {
                    ClientEvent::Configure {
                        view: v,
                        width,
                        height,
                    } => {
                        assert_eq!((v, width, height), (view, 16, 8));
                        got_configure = true;
                    }
                    ClientEvent::BufferReleased {
                        buffer: b,
                        commit_seq,
                    } => {
                        assert_eq!((b, commit_seq), (buf, 1));
                        got_released = true;
                    }
                    _ => {}
                }
            }
            if !got_configure || !got_released {
                let _ = session.wait_events(None);
                while let Some(ev) = session.pop_event() {
                    match ev {
                        ClientEvent::Configure { .. } => got_configure = true,
                        ClientEvent::BufferReleased {
                            buffer: b,
                            commit_seq,
                        } if b == buf && commit_seq == 1 => {
                            got_released = true;
                        }
                        _ => {}
                    }
                }
            }
            assert!(got_configure && got_released);
            assert!(!session.is_buffer_busy(buf));
            session.buffer_pixels_mut(buf).unwrap().fill(0x55);
            let mut dmg2 = DamageRectList::new();
            let _ = dmg2.push(RawDamageRect::new(0, 0, 16, 8));
            let seq2 = session.commit(surf, buf, dmg2).unwrap();
            assert_eq!(seq2, 2);
        });

        srv.step(1); // Hello
        srv.step(2); // CreateBuffer
        srv.step(3); // CreateSurface
        srv.step(4); // CreateAppView
        srv.step(5); // Commit #1 -> draws + BufferReleased + Configure
        srv.step(6); // Commit #2 (or Ack + Commit #2)
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn hc03_deterministic_readback_digest() {
    let run_once = || {
        let mut srv = ServerProcess::spawn(8, 4, 1);
        let sock = srv.sock_path.clone();
        let clock = Arc::new(AtomicU64::new(100));
        std::thread::scope(|scope| {
            let handle = scope.spawn(move || {
                let t = connect_host(&sock, clock);
                let mut session = ClientSession::connect(t, 1, None).unwrap();
                let desc = BufferDesc::new(8, 4, 32, PixelFormat::Xrgb8888).unwrap();
                let buf = session.create_buffer(desc, None).unwrap();
                let surf = session.create_surface(None).unwrap();
                let _view = session.create_app_view(surf, None).unwrap();
                {
                    let pixels = session.buffer_pixels_mut(buf).unwrap();
                    for (idx, byte) in pixels.iter_mut().enumerate() {
                        *byte = if idx % 4 == 3 {
                            0xFF
                        } else {
                            u8::try_from((idx * 13) & 0xff).unwrap()
                        };
                    }
                }
                let mut dmg = DamageRectList::new();
                let _ = dmg.push(RawDamageRect::new(0, 0, 8, 4));
                session.commit(surf, buf, dmg).unwrap();
                session.wait_events(None).unwrap();
            });
            srv.step(1);
            srv.step(2);
            srv.step(3);
            srv.step(4);
            srv.step(5);
            handle.join().unwrap();
            let digest = srv.read_back(0, 0).expect("read_back Some");
            assert!(srv.stop().success());
            digest
        })
    };

    let d1 = run_once();
    let d2 = run_once();
    assert_eq!(d1, d2);
    assert_eq!(d1.0, 8);
    assert_eq!(d1.1, 4);
    assert_ne!(d1.4, [0_u8; 32]);
}

#[test]
fn hc04_keyboard_focus_and_input_injection() {
    let mut srv = ServerProcess::spawn(32, 32, 3);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    let events = std::thread::scope(|scope| {
        let (tx_ready, rx_ready) = std::sync::mpsc::channel::<()>();
        let (tx_done, rx_done) = std::sync::mpsc::channel::<()>();
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let seat = session.bind_global(InterfaceId::Seat, 1, None).unwrap();
            let _kb = session.get_keyboard(seat, None).unwrap();
            let desc = BufferDesc::new(32, 32, 128, PixelFormat::Xrgb8888).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let _view = session.create_app_view(surf, None).unwrap();
            session.buffer_pixels_mut(buf).unwrap().fill(0x10);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 32, 32));
            session.commit(surf, buf, dmg).unwrap();
            session.wait_events(None).unwrap();
            tx_ready.send(()).unwrap();
            rx_done.recv().unwrap();
            session.wait_events(None).unwrap();
            let mut collected = Vec::new();
            while let Some(ev) = session.pop_event() {
                collected.push(ev);
            }
            (surf, collected)
        });

        srv.step(1); // Hello
        srv.step(2); // Bind
        srv.step(3); // GetKeyboard
        srv.step(4); // CreateBuffer
        srv.step(5); // CreateSurface
        srv.step(6); // CreateAppView
        srv.step(7); // Commit -> View mapped + focused
        rx_ready.recv().unwrap();

        srv.advance_time(5_000_000);
        srv.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 5_000_000);
        srv.step(7);
        tx_done.send(()).unwrap();
        handle.join().unwrap()
    });

    let (surf, evs) = events;
    let has_enter = evs.iter().any(|e| {
        matches!(
            e,
            ClientEvent::KeyboardEnter { surface, epoch, .. }
                if *surface == surf && *epoch == Epoch::new(3)
        )
    });
    let has_key = evs.iter().any(|e| {
        matches!(
            e,
            ClientEvent::KeyboardKey { surface, epoch, .. }
                if *surface == surf && *epoch == Epoch::new(3)
        )
    });
    assert!(has_enter, "missing KeyboardEnter: {evs:?}");
    assert!(has_key, "missing KeyboardKey: {evs:?}");
    assert!(srv.stop().success());
}

#[test]
fn hc05_multiple_clients_and_shell_socket_isolation() {
    let mut srv = ServerProcess::spawn(64, 64, 1);
    let app_sock = srv.sock_path.clone();
    let shell_sock = srv.shell_path.clone();
    let clock1 = Arc::new(AtomicU64::new(100));
    let clock2 = Arc::new(AtomicU64::new(100));

    let (e1, e2) = std::thread::scope(|scope| {
        let h1 = scope.spawn(move || {
            let t1 = connect_host(&app_sock, clock1);
            let s1 = ClientSession::connect(t1, 1, None).unwrap();
            s1.welcome().clone()
        });
        let h2 = scope.spawn(move || {
            let t2 = connect_host(&shell_sock, clock2);
            let s2 = ClientSession::connect(t2, 1, None).unwrap();
            s2.welcome().clone()
        });
        srv.step(2);
        (h1.join().unwrap(), h2.join().unwrap())
    });

    assert_eq!(e1.epoch, e2.epoch);
    assert_eq!(e1.output_width, 64);
    assert!(srv.stop().success());
}

#[test]
fn hc06_negative_protocol_violation_isolation() {
    let mut srv = ServerProcess::spawn(16, 16, 1);
    let sock_bad = srv.sock_path.clone();
    let sock_good = srv.sock_path.clone();
    let clock_bad = Arc::new(AtomicU64::new(100));
    let clock_good = Arc::new(AtomicU64::new(100));

    let (bad_res, good_ok) = std::thread::scope(|scope| {
        let h_bad = scope.spawn(move || {
            let mut t = connect_host(&sock_bad, clock_bad);
            let mut req_buf = [0_u8; MAX_FRAME];
            let req_len = encode_request(
                ObjectId::SESSION,
                &Request::Hello {
                    queued_before: 0,
                    major: 99,
                    session_version: 1,
                },
                &mut req_buf,
            )
            .unwrap();
            let mut rep_buf = [0_u8; MAX_FRAME];
            let n = t
                .call(&req_buf[..req_len], None, &mut rep_buf, None)
                .unwrap();
            let table = ObjectTable::with_session(1).unwrap();
            kosmo_proto::decode_event(&rep_buf[..n], &table)
                .unwrap()
                .event
        });
        srv.step(1);
        let bad_res = h_bad.join().unwrap();

        let h_good = scope.spawn(move || {
            let t = connect_host(&sock_good, clock_good);
            let s = ClientSession::connect(t, 1, None).unwrap();
            s.welcome().output_width
        });
        srv.step(2);
        let good_ok = h_good.join().unwrap();
        (bad_res, good_ok)
    });

    assert!(
        matches!(
            bad_res,
            Event::Reply {
                status: kosmo_proto::ReplyStatus::Error(kosmo_proto::CallError::VersionMismatch),
                ..
            }
        ),
        "got {bad_res:?}"
    );
    assert_eq!(good_ok, 16);
    assert!(srv.stop().success());
}

#[test]
fn hd01_full_clean_lifecycle_and_stop() {
    let mut srv = ServerProcess::spawn(16, 16, 2);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let seat = session.bind_global(InterfaceId::Seat, 1, None).unwrap();
            let kb = session.get_keyboard(seat, None).unwrap();
            let desc = BufferDesc::new(16, 16, 64, PixelFormat::Rgba8Premul).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let view = session.create_app_view(surf, None).unwrap();

            session.buffer_pixels_mut(buf).unwrap().fill(0x7F);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 16, 16));
            session.commit(surf, buf, dmg).unwrap();
            session.wait_events(None).unwrap();
            while session.is_buffer_busy(buf) {
                session.wait_events(None).unwrap();
            }

            session.destroy_app_view(view).unwrap();
            session.destroy_surface(surf).unwrap();
            session.destroy_buffer(buf).unwrap();
            session.destroy_keyboard(kb).unwrap();
            session.destroy_seat(seat).unwrap();
        });
        for expected in 1..=12 {
            srv.step(expected);
        }
        handle.join().unwrap();
    });

    assert!(srv.read_back(0, 0).is_some());
    let sock_copy = PathBuf::from(&srv.sock_path);
    let status = srv.stop();
    assert!(status.success());
    assert!(!sock_copy.exists());
}

#[test]
fn he01_stale_epoch_filtering_and_extension_hook() {
    let clock_ns = Arc::new(AtomicU64::new(100));
    let clk = Arc::clone(&clock_ns);
    let (mut ct, mut srv_end) =
        ChannelTransport::new_pair(move || MonoTime::from_nanos(clk.load(Ordering::Relaxed)));
    ct.set_step_hook({
        let mut srv = srv_end.clone();
        move |_| {
            let mut buf = [0_u8; MAX_FRAME];
            if let Some((n, None)) = srv.take_call(&mut buf) {
                let mut tbl = ObjectTable::with_session(1).unwrap();
                tbl.insert_client(ObjectId::new(2).unwrap(), InterfaceId::Seat, 1)
                    .unwrap();
                tbl.insert_client(ObjectId::new(3).unwrap(), InterfaceId::Keyboard, 1)
                    .unwrap();
                tbl.insert_client(ObjectId::new(4).unwrap(), InterfaceId::Surface, 1)
                    .unwrap();
                let decoded = kosmo_proto::decode_request(&buf[..n], &tbl).unwrap();
                let mut rep = [0_u8; MAX_FRAME];
                let rlen = match decoded.request {
                    Request::Hello { .. } => {
                        let mut interfaces = kosmo_proto::InterfaceList::new();
                        let _ = interfaces
                            .push(kosmo_proto::InterfaceOffer::new(InterfaceId::Seat, 1).unwrap());
                        let ev = Event::Welcome {
                            epoch: Epoch::new(7),
                            formats: kosmo_proto::FormatSet::EMPTY,
                            output_width: 100,
                            output_height: 100,
                            session_version: 1,
                            interfaces,
                        };
                        encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap()
                    }
                    _ => {
                        let ev = Event::Reply {
                            status: kosmo_proto::ReplyStatus::Ok,
                            detail: 0,
                        };
                        encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap()
                    }
                };
                srv.reply(&rep[..rlen]).unwrap();
            }
        }
    });

    let mut session = ClientSession::connect(ct, 1, None).unwrap();
    let seat = session.bind_global(InterfaceId::Seat, 1, None).unwrap();
    let kb = session.get_keyboard(seat, None).unwrap();
    let surf = session.create_surface(None).unwrap();

    let ext_seen = Arc::new(AtomicU64::new(0));
    let ext_cap = Arc::clone(&ext_seen);
    session.set_extension_event_hook(move |obj, opcode, payload| {
        if obj == ObjectId::SESSION && opcode == 0x0200 && payload == b"ext!" {
            ext_cap.fetch_add(1, Ordering::Relaxed);
        }
    });

    let post_ev = |srv: &mut kosmo_client::ChannelServerEnd, obj: ObjectId, ev: Event| {
        let mut out = [0_u8; MAX_FRAME];
        let n = encode_event(obj, &ev, &mut out).unwrap();
        srv.post(&out[..n]).unwrap();
    };

    post_ev(
        &mut srv_end,
        kb,
        Event::KeyboardEnter {
            surface: surf,
            epoch: Epoch::new(6),
            focus_gen: FocusGen::new(1),
        },
    );
    post_ev(
        &mut srv_end,
        kb,
        Event::KeyboardKey {
            surface: surf,
            epoch: Epoch::new(6),
            focus_gen: FocusGen::new(1),
            event: KeyEvent {
                usage: HidUsage::new(0x07, 0x04),
                meaning: KeyMeaning::Char('a'),
                mods: ModSet::EMPTY,
                action: KeyAction::Press,
                time: MonoTime::from_nanos(1),
                synthetic: false,
            },
        },
    );
    post_ev(
        &mut srv_end,
        kb,
        Event::KeyboardLeave {
            surface: surf,
            epoch: Epoch::new(6),
            focus_gen: FocusGen::new(1),
        },
    );

    // Raw extension opcode (`0x0200`) on `ObjectId::SESSION`: 8-byte FrameHeader + `b"ext!"`.
    let mut ext_frame = [0_u8; kosmo_proto::HEADER_LEN + 4];
    kosmo_proto::FrameHeader {
        object: ObjectId::SESSION.get(),
        opcode: 0x0200,
        length: 12,
    }
    .write(&mut ext_frame)
    .unwrap();
    ext_frame[kosmo_proto::HEADER_LEN..].copy_from_slice(b"ext!");
    srv_end.post(&ext_frame).unwrap();

    let active_key = KeyEvent {
        usage: HidUsage::new(0x07, 0x04),
        meaning: KeyMeaning::Char('a'),
        mods: ModSet::EMPTY,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(2),
        synthetic: false,
    };
    post_ev(
        &mut srv_end,
        kb,
        Event::KeyboardKey {
            surface: surf,
            epoch: Epoch::new(7),
            focus_gen: FocusGen::new(2),
            event: active_key,
        },
    );

    let added = session.drain_events().unwrap();
    assert_eq!(added, 1);
    assert_eq!(ext_seen.load(Ordering::Relaxed), 1);
    let ev = session.pop_event().unwrap();
    assert!(matches!(
        ev,
        ClientEvent::KeyboardKey { epoch, .. } if epoch == Epoch::new(7)
    ));
    assert!(session.pop_event().is_none());
}
