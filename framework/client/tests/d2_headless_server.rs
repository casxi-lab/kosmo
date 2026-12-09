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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use kosmo_client::channel::ChannelTransport;
use kosmo_client::conformance::HostPipeRig;
use kosmo_client::host::HostClientTransport;
use kosmo_client::session::{ClientError, ClientEvent, ClientSession};
use kosmo_client::transport::{ClientTransport, TransportError};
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

fn connect_host(path: &str, clock_ns: Arc<AtomicU64>) -> HostClientTransport {
    HostClientTransport::connect(path, move || {
        MonoTime::from_nanos(clock_ns.load(Ordering::Relaxed))
    })
    .expect("connect to kosmo-server-headless")
}

fn sha256_digest(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            let off = i * 4;
            *word =
                u32::from_be_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (i, &wi) in w.iter().enumerate() {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0_u8; 32];
    for (i, word) in h.into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn format_code(fmt: PixelFormat) -> u32 {
    match fmt {
        PixelFormat::Rgba8Premul => 1,
        PixelFormat::Xrgb8888 => 2,
        PixelFormat::Rgb565 => 3,
        PixelFormat::Argb8888Premul => 4,
        _ => unreachable!("unsupported pixel format: {fmt:?}"),
    }
}

fn expected_pixel_digest(desc: BufferDesc, pixels: &[u8]) -> [u8; 32] {
    let mut input = Vec::with_capacity(16 + pixels.len());
    for field in [
        desc.width(),
        desc.height(),
        desc.stride(),
        format_code(desc.format()),
    ] {
        input.extend_from_slice(&field.to_le_bytes());
    }
    input.extend_from_slice(pixels);
    sha256_digest(&input)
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
    assert!(welcome.formats.contains(PixelFormat::Rgba8Premul));
    assert!(welcome.formats.contains(PixelFormat::Xrgb8888));
    assert!(
        welcome
            .interfaces
            .as_slice()
            .iter()
            .any(|offer| offer.interface == InterfaceId::Seat)
    );
    let status = srv.stop();
    assert!(status.success());

    // Ping/Pong over HostClientTransport (Unix socket pair)
    let mut pipe_rig = HostPipeRig::with_event_cap(kosmo_proto::C_E).unwrap();
    pipe_rig.set_step_hook(|srv_end| {
        let mut buf = [0_u8; MAX_FRAME];
        if srv_end.take_call(&mut buf).is_some() {
            let ev = Event::Welcome {
                epoch: Epoch::new(5),
                formats: kosmo_proto::FormatSet::EMPTY,
                output_width: 800,
                output_height: 480,
                session_version: 1,
                interfaces: kosmo_proto::InterfaceList::new(),
            };
            let mut rep = [0_u8; MAX_FRAME];
            let n = encode_event(ObjectId::SESSION, &ev, &mut rep).unwrap();
            srv_end.reply(&rep[..n]).unwrap();
        }
    });
    let (host_client, host_srv) = pipe_rig.into_parts();
    let mut host_session = ClientSession::connect(host_client, 1, None).unwrap();
    let mut ping_buf = [0_u8; MAX_FRAME];
    let ping_len = encode_event(
        ObjectId::SESSION,
        &Event::Ping { serial: 77 },
        &mut ping_buf,
    )
    .unwrap();
    host_srv
        .lock()
        .unwrap()
        .post(&ping_buf[..ping_len])
        .unwrap();
    let _ = host_session.drain_events().unwrap();
    assert_eq!(host_session.queued_sent(), 1);
    let mut qbuf = [0_u8; MAX_FRAME];
    let qn = host_srv
        .lock()
        .unwrap()
        .take_queued(&mut qbuf)
        .expect("Pong queued on HostClientTransport");
    let table = ObjectTable::with_session(1).unwrap();
    let decoded = kosmo_proto::decode_request(&qbuf[..qn], &table).unwrap();
    assert_eq!(decoded.request, Request::Pong { serial: 77 });

    // Ping/Pong over ChannelTransport
    let clock_c = Arc::new(AtomicU64::new(100));
    let (mut ct, mut srv_end) =
        ChannelTransport::new_pair(move || MonoTime::from_nanos(clock_c.load(Ordering::Relaxed)));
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
    let ping_len = encode_event(
        ObjectId::SESSION,
        &Event::Ping { serial: 42 },
        &mut ping_buf,
    )
    .unwrap();
    srv_end.post(&ping_buf[..ping_len]).unwrap();
    let _ = session.drain_events().unwrap();
    assert_eq!(session.queued_sent(), 1);
    let qn = srv_end.take_queued(&mut qbuf).expect("Pong queued");
    let decoded = kosmo_proto::decode_request(&qbuf[..qn], &table).unwrap();
    assert_eq!(decoded.request, Request::Pong { serial: 42 });
}

#[test]
fn hc02_shm_buffer_surface_app_view_and_configure() {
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

            session.wait_events(None).unwrap();
            let mut got_configure = false;
            while let Some(ev) = session.pop_event() {
                if let ClientEvent::Configure {
                    view: v,
                    width,
                    height,
                } = ev
                {
                    assert_eq!((v, width, height), (view, 16, 8));
                    got_configure = true;
                }
            }
            assert!(got_configure, "expected initial Configure(view, 16, 8)");

            session.buffer_pixels_mut(buf).unwrap().fill(0x22);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 16, 8));
            let seq1 = session.commit(surf, buf, dmg).unwrap();
            assert_eq!(seq1, 1);
            assert!(session.is_buffer_busy(buf));

            session.wait_events(None).unwrap();
            let mut got_released = false;
            while let Some(ev) = session.pop_event() {
                if let ClientEvent::BufferReleased {
                    buffer: b,
                    commit_seq,
                } = ev
                {
                    assert_eq!((b, commit_seq), (buf, 1));
                    got_released = true;
                }
            }
            assert!(got_released, "expected BufferReleased after Commit");
            assert!(!session.is_buffer_busy(buf));
        });

        srv.step(1); // Hello
        srv.step(2); // CreateBuffer
        srv.step(3); // CreateSurface
        srv.step(4); // CreateAppView -> Configure
        srv.step(5); // Commit -> BufferReleased
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}

#[test]
fn hc03_commit_readback_digest_and_released() {
    let mut srv = ServerProcess::spawn(8, 4, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let desc = BufferDesc::new(8, 4, 32, PixelFormat::Rgba8Premul).unwrap();

    let (expected_sha, got_released) = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let view = session.create_app_view(surf, None).unwrap();
            let expected_sha = {
                let pixels = session.buffer_pixels_mut(buf).unwrap();
                for (idx, byte) in pixels.iter_mut().enumerate() {
                    *byte = if idx % 4 == 3 {
                        0xFF
                    } else {
                        u8::try_from((idx * 13 + 7) & 0xff).unwrap()
                    };
                }
                expected_pixel_digest(desc, pixels)
            };
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 8, 4));
            let seq = session.commit(surf, buf, dmg).unwrap();
            session.wait_events(None).unwrap();
            let mut released = false;
            while let Some(ev) = session.pop_event() {
                match ev {
                    ClientEvent::Configure {
                        view: v,
                        width,
                        height,
                    } => {
                        assert_eq!((v, width, height), (view, 8, 4));
                    }
                    ClientEvent::BufferReleased { buffer, commit_seq }
                        if buffer == buf && commit_seq == seq =>
                    {
                        released = true;
                    }
                    _ => {}
                }
            }
            if !released {
                session.wait_events(None).unwrap();
                while let Some(ev) = session.pop_event() {
                    if let ClientEvent::BufferReleased { buffer, commit_seq } = ev
                        && buffer == buf
                        && commit_seq == seq
                    {
                        released = true;
                    }
                }
            }
            (expected_sha, released)
        });
        srv.step(1);
        srv.step(2);
        srv.step(3);
        srv.step(4);
        srv.step(5);
        handle.join().unwrap()
    });

    assert!(got_released, "expected BufferReleased for committed buffer");
    let (w, h, stride, fmt_code, actual_sha) = srv.read_back(0, 0).expect("read_back Some");
    assert_eq!((w, h, stride, fmt_code), (8, 4, 32, 1));
    assert_eq!(actual_sha, expected_sha);
    assert!(srv.stop().success());
}

#[test]
fn hc04_busy_buffer_commit_rejected_without_corrupting_surface() {
    let mut srv = ServerProcess::spawn(8, 4, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let desc = BufferDesc::new(8, 4, 32, PixelFormat::Rgba8Premul).unwrap();

    let mut pat1 = [0_u8; 128];
    let mut pat2 = [0_u8; 128];
    for i in 0..32 {
        pat1[i * 4..i * 4 + 4].copy_from_slice(&[0x22, 0x33, 0x44, 0xFF]);
        pat2[i * 4..i * 4 + 4].copy_from_slice(&[0x77, 0x88, 0x99, 0xFF]);
    }
    let sha1 = expected_pixel_digest(desc, &pat1);
    let sha2 = expected_pixel_digest(desc, &pat2);
    let (tx_commit1, rx_commit1) = std::sync::mpsc::channel::<u64>();
    let (tx_commit2, rx_commit2) = std::sync::mpsc::channel::<u64>();

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let buf1 = session.create_buffer(desc, None).unwrap();
            let buf2 = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let _view = session.create_app_view(surf, None).unwrap();

            session
                .buffer_pixels_mut(buf1)
                .unwrap()
                .copy_from_slice(&pat1);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 8, 4));
            let seq1 = session.commit(surf, buf1, dmg).unwrap();
            assert_eq!(seq1, 1);
            assert!(session.is_buffer_busy(buf1));

            // Before Buffer.Released: writing, re-committing, or destroying busy buffer must fail.
            assert_eq!(
                session.buffer_pixels_mut(buf1).err(),
                Some(ClientError::BufferBusy)
            );
            assert_eq!(
                session.commit(surf, buf1, dmg).err(),
                Some(ClientError::BufferBusy)
            );
            assert_eq!(
                session.destroy_buffer(buf1).err(),
                Some(ClientError::BufferBusy)
            );
            tx_commit1
                .send(session.transport().messages_sent())
                .unwrap();

            while session.is_buffer_busy(buf1) {
                session.wait_events(None).unwrap();
                while session.pop_event().is_some() {}
            }

            session
                .buffer_pixels_mut(buf2)
                .unwrap()
                .copy_from_slice(&pat2);
            let seq2 = session.commit(surf, buf2, dmg).unwrap();
            assert_eq!(seq2, 2);
            tx_commit2
                .send(session.transport().messages_sent())
                .unwrap();
            while session.is_buffer_busy(buf2) {
                session.wait_events(None).unwrap();
                while session.pop_event().is_some() {}
            }
        });

        srv.step(1); // Hello
        srv.step(2); // CreateBuffer 1
        srv.step(3); // CreateBuffer 2
        srv.step(4); // CreateSurface
        srv.step(5); // CreateAppView
        let msgs1 = rx_commit1.recv().unwrap();
        srv.step(msgs1); // Commit buf1 -> surface undamaged, read_back == sha1
        let rb1 = srv.read_back(0, 0).expect("read_back after buf1");
        assert_eq!(rb1.4, sha1);
        let msgs2 = rx_commit2.recv().unwrap();
        srv.step(msgs2); // Commit buf2
        handle.join().unwrap();
    });

    let rb2 = srv.read_back(0, 0).expect("read_back after buf2");
    assert_eq!(rb2.4, sha2);
    assert!(srv.stop().success());
}

#[test]
fn hc05_input_inject_focus_in_key_stamp_and_focus_out() {
    let mut srv = ServerProcess::spawn(32, 32, 3);
    let sock1 = srv.sock_path.clone();
    let sock2 = srv.sock_path.clone();
    let clock1 = Arc::new(AtomicU64::new(100));
    let clock2 = Arc::new(AtomicU64::new(100));

    let (surf, evs) = std::thread::scope(|scope| {
        let (tx_c1_committed, rx_c1_committed) = std::sync::mpsc::channel::<()>();
        let (tx_keys_injected, rx_keys_injected) = std::sync::mpsc::channel::<()>();
        let (tx_c2_focused, rx_c2_focused) = std::sync::mpsc::channel::<()>();

        let h1 = scope.spawn(move || {
            let t = connect_host(&sock1, clock1);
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

            let mut collected = Vec::new();
            session.wait_events(None).unwrap();
            while let Some(ev) = session.pop_event() {
                collected.push(ev);
            }
            tx_c1_committed.send(()).unwrap();
            rx_keys_injected.recv().unwrap();

            session.wait_events(None).unwrap();
            while let Some(ev) = session.pop_event() {
                collected.push(ev);
            }
            rx_c2_focused.recv().unwrap();

            session.wait_events(None).unwrap();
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
        srv.step(7); // Commit -> View mapped + KeyboardEnter
        rx_c1_committed.recv().unwrap();

        srv.advance_time(5_000_000);
        srv.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 5_000_000);
        srv.advance_time(6_000_000);
        srv.inject_key(0, 6_000_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 6_000_000);
        srv.step(7);
        tx_keys_injected.send(()).unwrap();

        // Connect second client and create second AppView so FullscreenPolicy shifts focus out.
        let h2 = scope.spawn(move || {
            let t2 = connect_host(&sock2, clock2);
            let mut s2 = ClientSession::connect(t2, 1, None).unwrap();
            let surf2 = s2.create_surface(None).unwrap();
            let _view2 = s2.create_app_view(surf2, None).unwrap();
        });
        srv.step(8); // c2 Hello
        srv.step(9); // c2 CreateSurface
        srv.step(10); // c2 CreateAppView -> KeyboardLeave on c1
        h2.join().unwrap();
        tx_c2_focused.send(()).unwrap();

        h1.join().unwrap()
    });

    let kbd_evs: Vec<&ClientEvent> = evs
        .iter()
        .filter(|e| {
            matches!(
                e,
                ClientEvent::KeyboardEnter { .. }
                    | ClientEvent::KeyboardKey { .. }
                    | ClientEvent::KeyboardLeave { .. }
            )
        })
        .collect();
    assert_eq!(
        kbd_evs.len(),
        4,
        "expected Enter, Press, Release, Leave: {kbd_evs:?}"
    );

    let fg = match kbd_evs[0] {
        ClientEvent::KeyboardEnter {
            surface,
            epoch,
            focus_gen,
        } => {
            assert_eq!(*surface, surf);
            assert_eq!(*epoch, Epoch::new(3));
            *focus_gen
        }
        other => panic!("expected KeyboardEnter first, got {other:?}"),
    };
    match kbd_evs[1] {
        ClientEvent::KeyboardKey {
            surface,
            epoch,
            focus_gen,
            event,
        } => {
            assert_eq!(*surface, surf);
            assert_eq!(*epoch, Epoch::new(3));
            assert_eq!(*focus_gen, fg);
            assert_eq!(event.usage, HidUsage::new(KEY_A_PAGE, KEY_A_USAGE));
            assert_eq!(event.action, KeyAction::Press);
            assert_eq!(event.time, MonoTime::from_nanos(5_000_000));
        }
        other => panic!("expected KeyboardKey Press second, got {other:?}"),
    }
    match kbd_evs[2] {
        ClientEvent::KeyboardKey {
            surface,
            epoch,
            focus_gen,
            event,
        } => {
            assert_eq!(*surface, surf);
            assert_eq!(*epoch, Epoch::new(3));
            assert_eq!(*focus_gen, fg);
            assert_eq!(event.usage, HidUsage::new(KEY_A_PAGE, KEY_A_USAGE));
            assert_eq!(event.action, KeyAction::Release);
            assert_eq!(event.time, MonoTime::from_nanos(6_000_000));
        }
        other => panic!("expected KeyboardKey Release third, got {other:?}"),
    }
    match kbd_evs[3] {
        ClientEvent::KeyboardLeave {
            surface,
            epoch,
            focus_gen,
        } => {
            assert_eq!(*surface, surf);
            assert_eq!(*epoch, Epoch::new(3));
            assert_eq!(*focus_gen, fg);
        }
        other => panic!("expected KeyboardLeave fourth, got {other:?}"),
    }

    assert!(srv.stop().success());
}

#[test]
fn hc06_reverse_destroy_and_clean_stop() {
    struct DoneGuard(Arc<AtomicBool>);
    impl Drop for DoneGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let mut srv = ServerProcess::spawn(16, 16, 2);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let done = Arc::new(AtomicBool::new(false));
    let client_done = Arc::clone(&done);

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _done_guard = DoneGuard(client_done);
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
            while session.is_buffer_busy(buf) {
                session.wait_events(None).unwrap();
                while session.pop_event().is_some() {}
            }

            session.destroy_keyboard(kb).unwrap();
            session.destroy_seat(seat).unwrap();
            session.destroy_app_view(view).unwrap();
            session.destroy_surface(surf).unwrap();
            session.destroy_buffer(buf).unwrap();
            session
        });
        while !done.load(Ordering::Acquire) {
            let (req, evt) = srv.step(0);
            if req == 0 && evt == 0 {
                std::thread::yield_now();
            }
        }
        let session = handle.join().unwrap();
        while srv.step(0) != (0, 0) {}
        drop(session);
        srv.step(0);
    });

    assert!(srv.read_back(0, 0).is_some());
    let sock_copy = PathBuf::from(&srv.sock_path);
    let shell_copy = PathBuf::from(&srv.shell_path);
    let ctrl_copy = PathBuf::from(&srv.ctrl_path);
    let status = srv.stop();
    assert!(status.success());
    assert!(!sock_copy.exists());
    assert!(!shell_copy.exists());
    assert!(!ctrl_copy.exists());
}

#[test]
fn hd01_server_abnormal_disconnect_returns_error_without_panic() {
    let mut srv = ServerProcess::spawn(16, 16, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    let (mut session, mut raw_transport) = std::thread::scope(|scope| {
        let sock_raw = sock.clone();
        let clock_raw = Arc::clone(&clock);
        let h1 = scope.spawn(move || {
            let t = connect_host(&sock, clock);
            let mut s = ClientSession::connect(t, 1, None).unwrap();
            let seat = s.bind_global(InterfaceId::Seat, 1, None).unwrap();
            let _kb = s.get_keyboard(seat, None).unwrap();
            s
        });
        let h2 = scope.spawn(move || connect_host(&sock_raw, clock_raw));
        srv.step(1);
        srv.step(2);
        srv.step(3);
        (h1.join().unwrap(), h2.join().unwrap())
    });

    // Kill headless server abruptly mid-session.
    srv.kill_now();

    assert_eq!(
        session.create_surface(None).err(),
        Some(ClientError::Closed)
    );
    assert_eq!(session.wait_events(None).err(), Some(ClientError::Closed));
    assert_eq!(session.drain_events().err(), Some(ClientError::Closed));

    let mut buf = [0_u8; MAX_FRAME];
    assert_eq!(raw_transport.wait(None).err(), Some(TransportError::Closed));
    assert_eq!(
        raw_transport.take_event(&mut buf).err(),
        Some(TransportError::Closed)
    );
    assert_eq!(raw_transport.send(b"x").err(), Some(TransportError::Closed));
}

#[test]
fn he01_stale_epoch_events_dropped() {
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

#[test]
fn extra_multiple_clients_and_shell_socket_isolation() {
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
fn extra_negative_protocol_violation_isolation() {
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
fn extra_pipelined_queued_and_shm_call_cross_process() {
    let mut srv = ServerProcess::spawn(8, 4, 1);
    let sock = srv.sock_path.clone();
    let clock = Arc::new(AtomicU64::new(100));

    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let mut t = connect_host(&sock, clock);
            let table = ObjectTable::with_session(1).unwrap();
            // Send Hello first
            let mut req_buf = [0_u8; MAX_FRAME];
            let hello_len = encode_request(
                ObjectId::SESSION,
                &Request::Hello {
                    queued_before: 0,
                    major: kosmo_proto::PROTOCOL_MAJOR,
                    session_version: 1,
                },
                &mut req_buf,
            )
            .unwrap();
            let mut rep_buf = [0_u8; MAX_FRAME];
            let rep_len = t
                .call(&req_buf[..hello_len], None, &mut rep_buf, None)
                .unwrap();
            assert!(matches!(
                kosmo_proto::decode_event(&rep_buf[..rep_len], &table)
                    .unwrap()
                    .event,
                Event::Welcome { .. }
            ));

            // Pipeline CreateSurface (call) + CreateBuffer (call with FD) after a queued Pong?
            // Note: send a valid queued CreateSurface? No, CreateSurface is a call, BufferDestroy is queued.
            // Pipeline CreateSurface -> SurfaceDestroy (queued) immediately followed by CreateBuffer (with FD)!
            let surf_id = ObjectId::new(2).unwrap();
            let cs_len = encode_request(
                ObjectId::SESSION,
                &Request::CreateSurface {
                    queued_before: 0,
                    new_id: surf_id,
                    version: 1,
                },
                &mut req_buf,
            )
            .unwrap();
            let rlen = t
                .call(&req_buf[..cs_len], None, &mut rep_buf, None)
                .unwrap();
            assert!(matches!(
                kosmo_proto::decode_event(&rep_buf[..rlen], &table)
                    .unwrap()
                    .event,
                Event::Reply {
                    status: kosmo_proto::ReplyStatus::Ok,
                    ..
                }
            ));

            // Now pipeline a non-FD queued frame (SurfaceDestroy) followed immediately by CreateBuffer (with FD)!
            let sd_len = encode_request(surf_id, &Request::SurfaceDestroy, &mut req_buf).unwrap();
            t.send(&req_buf[..sd_len]).unwrap();

            let buf_id = ObjectId::new(3).unwrap();
            let mut mem = t.create_memory(128).unwrap();
            t.memory_mut(&mut mem).unwrap().fill(0x33);
            let cb_len = encode_request(
                ObjectId::SESSION,
                &Request::CreateBuffer {
                    queued_before: 1,
                    new_id: buf_id,
                    version: 1,
                    width: 8,
                    height: 4,
                    stride: 32,
                    format: PixelFormat::Rgba8Premul,
                },
                &mut req_buf,
            )
            .unwrap();
            let cb_rlen = t
                .call(&req_buf[..cb_len], Some(&mem), &mut rep_buf, None)
                .unwrap();
            assert!(matches!(
                kosmo_proto::decode_event(&rep_buf[..cb_rlen], &table)
                    .unwrap()
                    .event,
                Event::Reply {
                    status: kosmo_proto::ReplyStatus::Ok,
                    ..
                }
            ));
        });

        srv.step(1); // Hello
        srv.step(2); // CreateSurface
        srv.step(4); // Pipelined SurfaceDestroy (queued) + CreateBuffer (FD call)
        handle.join().unwrap();
    });

    assert!(srv.stop().success());
}
