//! D2 cross-process integration tests (`HC01`–`HC06`, `HD01`, `HE01`) driving
//! `kosmo-client` against the real `kosmo-server-headless` step-mode binary.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test harness and assertions"
)]

use std::fs::remove_file;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use kosmo_client::channel::ChannelTransport;
use kosmo_client::conformance::HostPipeRig;
use kosmo_client::host::HostClientTransport;
use kosmo_client::reconnect::{ReconnectLoop, ReconnectPolicy};
use kosmo_client::session::{ClientError, ClientEvent, ClientSession, ClipboardOffer};
use kosmo_client::transport::{ClientTransport, TransportError, WaitEnd};
use kosmo_proto::{
    CallError, DamageRectList, Event, InterfaceId, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TYPE_LEN,
    MAX_CLIPBOARD_TYPES, MAX_FRAME, ObjectId, ObjectTable, RawDamageRect, ReplyStatus, Request,
    SHELL_MANAGER_VERSION, ShellLayer, ShellSurfaceRole, decode_event, encode_event,
    encode_request,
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
const CMD_EMIT_LOST: u8 = 11;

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

struct DoneGuard(Arc<AtomicBool>);

impl Drop for DoneGuard {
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
    fn spawn(width: u32, height: u32, epoch: u64) -> Self {
        Self::spawn_with_mode(width, height, epoch, false)
    }

    fn spawn_v2(width: u32, height: u32, epoch: u64) -> Self {
        Self::spawn_with_mode(width, height, epoch, true)
    }

    fn spawn_with_mode(width: u32, height: u32, epoch: u64, v2: bool) -> Self {
        let seq = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir();
        let sock = dir.join(format!("kosmo-client-{pid}-{seq}.sock"));
        let ctrl = dir.join(format!("kosmo-client-{pid}-{seq}.ctrl"));
        let sock_path = sock.to_str().expect("utf8 sock path").to_owned();
        let ctrl_path = ctrl.to_str().expect("utf8 ctrl path").to_owned();
        Self::spawn_on_paths(sock_path, ctrl_path, width, height, epoch, v2)
    }

    fn spawn_on_paths(
        sock_path: String,
        ctrl_path: String,
        width: u32,
        height: u32,
        epoch: u64,
        v2: bool,
    ) -> Self {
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
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn kosmo-server-headless");

        // Construct ServerProcess before connecting to the control socket so Drop
        // kills/reaps the child and unlinks socket paths if connection fails or panics.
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
        proc.ctrl = Some(ctrl_stream.expect("timed out connecting to server control socket"));
        proc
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
        let mut total_reqs = 0_u64;
        while !done.load(Ordering::Acquire) {
            let (reqs, evts) = self.step(0);
            total_reqs = total_reqs.saturating_add(reqs);
            if reqs == 0 && evts == 0 {
                std::thread::yield_now();
            }
        }
        let (tail_reqs, _) = self.step(0);
        total_reqs.saturating_add(tail_reqs)
    }

    fn emit_lost(&mut self, epoch: u64) -> u32 {
        let mut cmd = [0_u8; 9];
        cmd[0] = CMD_EMIT_LOST;
        cmd[1..9].copy_from_slice(&epoch.to_le_bytes());
        self.ctrl_mut()
            .write_all(&cmd)
            .expect("write CMD_EMIT_LOST");
        let mut rep = [0_u8; 5];
        self.ctrl_mut()
            .read_exact(&mut rep)
            .expect("read CMD_EMIT_LOST reply");
        assert_eq!(rep[0], 0);
        u32::from_le_bytes(rep[1..5].try_into().unwrap())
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

fn drain_until<F>(
    session: &mut ClientSession<HostClientTransport>,
    collected: &mut Vec<ClientEvent>,
    mut predicate: F,
) where
    F: FnMut(&[ClientEvent]) -> bool,
{
    while let Some(ev) = session.pop_event() {
        collected.push(ev);
    }
    while !predicate(collected) {
        session.wait_events(None).unwrap();
        while let Some(ev) = session.pop_event() {
            collected.push(ev);
        }
    }
}

#[test]
fn hc05_input_inject_focus_in_key_stamp_and_focus_out() {
    let mut srv = ServerProcess::spawn(32, 32, 3);
    let sock1 = srv.sock_path.clone();
    let sock2 = srv.sock_path.clone();
    let clock1 = Arc::new(AtomicU64::new(100));
    let clock2 = Arc::new(AtomicU64::new(100));

    let (surf, evs) = std::thread::scope(|scope| {
        let (tx_c1_entered, rx_c1_entered) = std::sync::mpsc::channel::<()>();
        let (tx_keys_injected, rx_keys_injected) = std::sync::mpsc::channel::<()>();
        let (tx_c1_keys_drained, rx_c1_keys_drained) = std::sync::mpsc::channel::<()>();
        let (tx_c2_focused, rx_c2_focused) = std::sync::mpsc::channel::<()>();
        let c1_setup_done = Arc::new(AtomicBool::new(false));
        let c1_setup_flag = Arc::clone(&c1_setup_done);

        let h1 = scope.spawn(move || {
            let _setup_guard = DoneGuard(Arc::clone(&c1_setup_flag));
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
            c1_setup_flag.store(true, Ordering::Release);

            let mut collected = Vec::new();
            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardEnter { .. }))
            });
            tx_c1_entered.send(()).unwrap();
            rx_keys_injected.recv().unwrap();

            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .filter(|e| matches!(e, ClientEvent::KeyboardKey { .. }))
                    .count()
                    >= 2
            });
            tx_c1_keys_drained.send(()).unwrap();
            rx_c2_focused.recv().unwrap();

            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardLeave { .. }))
            });
            (surf, collected)
        });

        srv.step_until_done(&c1_setup_done);
        rx_c1_entered.recv().unwrap();

        srv.advance_time(5_000_000);
        srv.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 5_000_000);
        srv.advance_time(6_000_000);
        srv.inject_key(0, 6_000_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 6_000_000);
        let _ = srv.step(0);
        tx_keys_injected.send(()).unwrap();
        rx_c1_keys_drained.recv().unwrap();

        // Connect second client and create second AppView so FullscreenPolicy shifts focus out.
        // Hold c2 open until c1 finishes observing KeyboardLeave so c2's disconnect does not
        // return focus to c1 before assertions run.
        let c2_done = Arc::new(AtomicBool::new(false));
        let c2_done_flag = Arc::clone(&c2_done);
        let (tx_c2_release, rx_c2_release) = std::sync::mpsc::channel::<()>();
        let h2 = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&c2_done_flag));
            let t2 = connect_host(&sock2, clock2);
            let mut s2 = ClientSession::connect(t2, 1, None).unwrap();
            let surf2 = s2.create_surface(None).unwrap();
            let _view2 = s2.create_app_view(surf2, None).unwrap();
            c2_done_flag.store(true, Ordering::Release);
            let _ = rx_c2_release.recv();
            drop(s2);
        });
        srv.step_until_done(&c2_done);
        tx_c2_focused.send(()).unwrap();

        let res = h1.join().unwrap();
        let _ = tx_c2_release.send(());
        h2.join().unwrap();
        res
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

#[test]
fn hc05_coalesced_leave_and_concurrent_ack_regression() {
    // Part A: deterministic zero-sleep channel-barrier reproducer forcing c1's
    // second drain to execute strictly after the server has already flushed
    // KeyboardLeave alongside Press and Release.
    // Under the old fixed 3-round wait_events(None) sequence, the 2nd wait
    // coalesces Press + Release + Leave so the 3rd wait_events(None) blocks
    // forever; predicate-based drain_until completes cleanly without blocking.
    let mut srv = ServerProcess::spawn(32, 32, 3);
    let sock1 = srv.sock_path.clone();
    let sock2 = srv.sock_path.clone();
    let clock1 = Arc::new(AtomicU64::new(100));
    let clock2 = Arc::new(AtomicU64::new(100));

    let (coalesced_in_second_wait, third_wait_empty, kbd_count) = std::thread::scope(|scope| {
        let (tx_c1_entered, rx_c1_entered) = std::sync::mpsc::channel::<()>();
        let (tx_leave_flushed, rx_leave_flushed) = std::sync::mpsc::channel::<()>();
        let c1_setup_done = Arc::new(AtomicBool::new(false));
        let c1_setup_flag = Arc::clone(&c1_setup_done);
        let clock1_h = Arc::clone(&clock1);

        let h1 = scope.spawn(move || {
            let _setup_guard = DoneGuard(Arc::clone(&c1_setup_flag));
            let t = connect_host(&sock1, Arc::clone(&clock1_h));
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let seat = session.bind_global(InterfaceId::Seat, 1, None).unwrap();
            let _kb = session.get_keyboard(seat, None).unwrap();
            let desc = BufferDesc::new(32, 32, 128, PixelFormat::Xrgb8888).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let _view = session.create_app_view(surf, None).unwrap();
            session.buffer_pixels_mut(buf).unwrap().fill(0x20);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 32, 32));
            session.commit(surf, buf, dmg).unwrap();
            c1_setup_flag.store(true, Ordering::Release);

            let mut collected = Vec::new();
            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardEnter { .. }))
            });
            tx_c1_entered.send(()).unwrap();

            // Barrier: wait until BOTH keys AND c2-triggered KeyboardLeave are flushed.
            rx_leave_flushed.recv().unwrap();

            // Observe the exact coalescing that deadlocked the old 3-round wait:
            // a single wait_events(None) drains Press + Release + Leave together.
            let before = collected.len();
            session.wait_events(None).unwrap();
            while let Some(ev) = session.pop_event() {
                collected.push(ev);
            }
            let second_batch = &collected[before..];
            let has_press = second_batch.iter().any(|e| {
                matches!(
                    e,
                    ClientEvent::KeyboardKey { event, .. } if event.action == KeyAction::Press
                )
            });
            let has_release = second_batch.iter().any(|e| {
                matches!(
                    e,
                    ClientEvent::KeyboardKey { event, .. } if event.action == KeyAction::Release
                )
            });
            let has_leave = second_batch
                .iter()
                .any(|e| matches!(e, ClientEvent::KeyboardLeave { .. }));
            let coalesced = has_press && has_release && has_leave;

            // A naive third wait_events(None) would block forever here; prove zero
            // events remain by using an expired virtual deadline (0 ms wait, 0 sleep).
            let third_end = session
                .wait_events(Some(MonoTime::from_nanos(100)))
                .unwrap();
            let third_empty = third_end == WaitEnd::Deadline;

            // Predicate-based drain_until sees KeyboardLeave already collected and returns immediately.
            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardLeave { .. }))
            });
            let kbd_total = collected
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        ClientEvent::KeyboardEnter { .. }
                            | ClientEvent::KeyboardKey { .. }
                            | ClientEvent::KeyboardLeave { .. }
                    )
                })
                .count();
            (coalesced, third_empty, kbd_total)
        });

        srv.step_until_done(&c1_setup_done);
        rx_c1_entered.recv().unwrap();

        // Inject Press + Release and flush, then immediately connect c2 so the server
        // flushes KeyboardLeave into c1's socket BEFORE releasing rx_leave_flushed.
        srv.advance_time(5_000_000);
        srv.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 5_000_000);
        srv.advance_time(6_000_000);
        srv.inject_key(0, 6_000_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 6_000_000);
        let _ = srv.step(0);

        let c2_done = Arc::new(AtomicBool::new(false));
        let c2_done_flag = Arc::clone(&c2_done);
        let (tx_c2_release, rx_c2_release) = std::sync::mpsc::channel::<()>();
        let h2 = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&c2_done_flag));
            let t2 = connect_host(&sock2, clock2);
            let mut s2 = ClientSession::connect(t2, 1, None).unwrap();
            let surf2 = s2.create_surface(None).unwrap();
            let _view2 = s2.create_app_view(surf2, None).unwrap();
            c2_done_flag.store(true, Ordering::Release);
            let _ = rx_c2_release.recv();
            drop(s2);
        });
        srv.step_until_done(&c2_done);
        tx_leave_flushed.send(()).unwrap();

        let res = h1.join().unwrap();
        let _ = tx_c2_release.send(());
        h2.join().unwrap();
        res
    });
    assert!(
        coalesced_in_second_wait,
        "forced interleaving must coalesce Press, Release, and KeyboardLeave into one drain"
    );
    assert!(
        third_wait_empty,
        "confirming a naive third wait_events(None) would have blocked forever"
    );
    assert_eq!(kbd_count, 4);
    assert!(srv.stop().success());

    // Part B: concurrent KIND_CLIENT_ACK emission while a second client sets up
    // never stalls demand-stepped server coordination.
    let mut srv_ack = ServerProcess::spawn(32, 32, 4);
    let sock_a = srv_ack.sock_path.clone();
    let sock_b = srv_ack.sock_path.clone();
    let clk_a = Arc::new(AtomicU64::new(200));
    let clk_b = Arc::new(AtomicU64::new(200));

    let leave_seen = std::thread::scope(|scope| {
        let (tx_a_entered, rx_a_entered) = std::sync::mpsc::channel::<()>();
        let (tx_send_ack_now, rx_send_ack_now) = std::sync::mpsc::channel::<()>();
        let (tx_ack_sent, rx_ack_sent) = std::sync::mpsc::channel::<()>();
        let (tx_b_done, rx_b_done) = std::sync::mpsc::channel::<()>();
        let a_setup_done = Arc::new(AtomicBool::new(false));
        let a_setup_flag = Arc::clone(&a_setup_done);
        let clk_a_h = Arc::clone(&clk_a);

        let h_a = scope.spawn(move || {
            let _setup_guard = DoneGuard(Arc::clone(&a_setup_flag));
            let t = connect_host(&sock_a, Arc::clone(&clk_a_h));
            let mut session = ClientSession::connect(t, 1, None).unwrap();
            let seat = session.bind_global(InterfaceId::Seat, 1, None).unwrap();
            let _kb = session.get_keyboard(seat, None).unwrap();
            let desc = BufferDesc::new(32, 32, 128, PixelFormat::Xrgb8888).unwrap();
            let buf = session.create_buffer(desc, None).unwrap();
            let surf = session.create_surface(None).unwrap();
            let _view = session.create_app_view(surf, None).unwrap();
            session.buffer_pixels_mut(buf).unwrap().fill(0x40);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 32, 32));
            session.commit(surf, buf, dmg).unwrap();
            a_setup_flag.store(true, Ordering::Release);

            let mut collected = Vec::new();
            // Drain KeyboardEnter AND BufferReleased strictly via non-blocking
            // drain_events() (never calling wait_events/HostClientTransport::wait)
            // so ZERO KIND_CLIENT_ACK frames are emitted before Part B's explicit wait.
            let mut drained_initial = false;
            for _ in 0..5_000_000 {
                let _ = session.drain_events().unwrap();
                while let Some(ev) = session.pop_event() {
                    collected.push(ev);
                }
                if collected
                    .iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardEnter { .. }))
                    && collected
                        .iter()
                        .any(|e| matches!(e, ClientEvent::BufferReleased { .. }))
                {
                    drained_initial = true;
                    break;
                }
                std::thread::yield_now();
            }
            assert!(
                drained_initial,
                "expected KeyboardEnter and BufferReleased via non-blocking drain_events, got {collected:?}"
            );
            assert_eq!(
                session.transport().messages_sent(),
                7,
                "zero KIND_CLIENT_ACK must be sent before Part B's explicit wait_events"
            );
            tx_a_entered.send(()).unwrap();
            rx_send_ack_now.recv().unwrap();
            // HostClientTransport::wait is invoked exactly once here with an
            // immediate virtual deadline, emitting the sole KIND_CLIENT_ACK (#8).
            let end = session
                .wait_events(Some(MonoTime::from_nanos(200)))
                .unwrap();
            assert_eq!(end, WaitEnd::Deadline);
            assert_eq!(
                session.transport().messages_sent(),
                8,
                "Part B's single wait_events call must emit exactly one KIND_CLIENT_ACK"
            );
            tx_ack_sent.send(()).unwrap();
            if rx_b_done.recv().is_err() {
                return false;
            }

            drain_until(&mut session, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardLeave { .. }))
            });
            collected
                .iter()
                .any(|e| matches!(e, ClientEvent::KeyboardLeave { .. }))
        });

        let a_phase_reqs = srv_ack.step_until_done(&a_setup_done);
        assert_eq!(
            a_phase_reqs, 7,
            "client A setup sends exactly 7 protocol requests (Hello..Commit)"
        );
        rx_a_entered.recv().unwrap();
        let _ = srv_ack.step(0);
        tx_send_ack_now.send(()).unwrap();
        rx_ack_sent.recv().unwrap();
        // Proves KIND_CLIENT_ACK genuinely reached the server and incremented
        // total_inbound_msgs to 8 (7 requests + 1 ACK) while carrying 0 protocol requests:
        // a hardcoded expected_msgs count would miscount this ACK as a client request.
        let (ack_req_delta, _) = srv_ack.step(8);
        assert_eq!(
            ack_req_delta, 0,
            "inbound message #8 must be client A's KIND_CLIENT_ACK (0 protocol requests)"
        );

        let b_done = Arc::new(AtomicBool::new(false));
        let b_done_flag = Arc::clone(&b_done);
        let h_b = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&b_done_flag));
            let tb = connect_host(&sock_b, clk_b);
            let mut sb = ClientSession::connect(tb, 1, None).unwrap();
            let surf_b = sb.create_surface(None).unwrap();
            let _view_b = sb.create_app_view(surf_b, None).unwrap();
            b_done_flag.store(true, Ordering::Release);
        });
        let b_phase_reqs = srv_ack.step_until_done(&b_done);
        assert_eq!(
            b_phase_reqs, 3,
            "demand-stepped coordination must drive all 3 client B calls after client A's ACK"
        );
        h_b.join().unwrap();
        let _ = tx_b_done.send(());

        h_a.join().unwrap()
    });
    assert!(leave_seen);
    assert!(srv_ack.stop().success());
}

#[test]
fn hr01_cmd_emit_lost_and_client_reconnect_cross_process() {
    let mut srv1 = ServerProcess::spawn_v2(32, 32, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock_v2 = Arc::new(AtomicU64::new(100));
    let clock_v1 = Arc::new(AtomicU64::new(100));

    let (s_v2_lost, surf1, pre_sha, last_id_e1) = std::thread::scope(|scope| {
        let v2_ready = Arc::new(AtomicBool::new(false));
        let v1_ready = Arc::new(AtomicBool::new(false));
        let (tx_lost_emitted, rx_lost_emitted) = std::sync::mpsc::channel::<()>();
        let (tx_v1_checked, rx_v1_checked) = std::sync::mpsc::channel::<()>();

        let v2_ready_f = Arc::clone(&v2_ready);
        let sock_v2 = sock_path.clone();
        let clk_v2 = Arc::clone(&clock_v2);
        let h_v2 = scope.spawn(move || {
            let _ready_guard = DoneGuard(Arc::clone(&v2_ready_f));
            let t = connect_host(&sock_v2, clk_v2);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            assert_eq!(s.welcome().epoch, Epoch::new(1));
            assert_eq!(s.welcome().session_version, 2);
            let desc = BufferDesc::new(32, 32, 128, PixelFormat::Xrgb8888).unwrap();
            let buf = s.create_buffer(desc, None).unwrap();
            let surf = s.create_surface(None).unwrap();
            let _view = s.create_app_view(surf, None).unwrap();
            s.buffer_pixels_mut(buf).unwrap().fill(0x5A);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 32, 32));
            let _ = s.commit_v2(surf, buf, dmg, 1).unwrap();
            let mut init_evs = Vec::new();
            drain_until(&mut s, &mut init_evs, |es| {
                es.iter()
                    .any(|e| matches!(e, ClientEvent::BufferReleased { commit_seq: 1, .. }))
            });
            let last_id = s.next_id().saturating_sub(1);
            v2_ready_f.store(true, Ordering::Release);

            rx_lost_emitted.recv().unwrap();
            let mut evs = Vec::new();
            drain_until(&mut s, &mut evs, |es| {
                es.iter()
                    .any(|e| matches!(e, ClientEvent::SessionLost { .. }))
            });
            assert!(s.is_closed());
            assert_eq!(s.lost_epoch(), Some(Epoch::new(1)));
            assert_eq!(s.create_surface(None), Err(ClientError::Closed));
            (s, surf, last_id)
        });

        let v1_ready_f = Arc::clone(&v1_ready);
        let sock_v1 = sock_path.clone();
        let clk_v1 = Arc::clone(&clock_v1);
        let h_v1 = scope.spawn(move || {
            let _ready_guard = DoneGuard(Arc::clone(&v1_ready_f));
            let t = connect_host(&sock_v1, clk_v1);
            let mut s = ClientSession::connect(t, 1, None).unwrap();
            assert_eq!(s.welcome().session_version, 1);
            v1_ready_f.store(true, Ordering::Release);
            rx_v1_checked.recv().unwrap();
            assert!(!s.is_closed());
            assert_eq!(s.drain_events().unwrap(), 0);
        });

        srv1.step_until_done(&v2_ready);
        srv1.step_until_done(&v1_ready);
        let pre_sha = srv1.read_back(0, 0).expect("pre-kill scanout").4;

        // Epoch 0 and mismatched epochs are rejected (0 sessions notified).
        assert_eq!(srv1.emit_lost(0), 0);
        assert_eq!(srv1.emit_lost(99), 0);
        // Matching current epoch broadcasts only to the open v2 session (skipping v1).
        assert_eq!(srv1.emit_lost(1), 1);
        // Repeated emit on already-notified v2 session is idempotent (0 sessions notified).
        assert_eq!(srv1.emit_lost(1), 0);
        tx_lost_emitted.send(()).unwrap();
        tx_v1_checked.send(()).unwrap();

        let (s_v2_lost, surf1, last_id_e1) = h_v2.join().unwrap();
        h_v1.join().unwrap();
        (s_v2_lost, surf1, pre_sha, last_id_e1)
    });

    // SIGKILL server 1 and respawn server 2 on the same socket path with epoch 2.
    srv1.kill_now();
    drop(srv1);
    let mut srv2 = ServerProcess::spawn_on_paths(sock_path.clone(), ctrl_path, 32, 32, 2, true);

    let post_sha = std::thread::scope(|scope| {
        let done2 = Arc::new(AtomicBool::new(false));
        let done2_f = Arc::clone(&done2);
        let (tx_readback_done, rx_readback_done) = std::sync::mpsc::channel::<()>();
        let sock2 = sock_path.clone();
        let clk2 = Arc::clone(&clock_v2);
        let h = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&done2_f));
            let mut rloop =
                ReconnectLoop::from_session(&s_v2_lost, ReconnectPolicy::host_default());
            let outcome = rloop
                .reconnect_from(
                    &s_v2_lost,
                    || {
                        let clk = Arc::clone(&clk2);
                        HostClientTransport::connect(&sock2, move || {
                            MonoTime::from_nanos(clk.load(Ordering::Relaxed))
                        })
                        .map_err(|_| TransportError::Closed)
                    },
                    || MonoTime::from_nanos(clk2.load(Ordering::Relaxed)),
                    |d| {
                        clk2.fetch_add(d, Ordering::Relaxed);
                    },
                )
                .expect("reconnect to epoch 2 server");
            assert_eq!(outcome.old_epoch, Epoch::new(1));
            assert_eq!(outcome.new_epoch, Epoch::new(2));
            let mut s2 = outcome.session;
            // Old epoch-1 handle rejected locally without hitting the server.
            assert_eq!(s2.destroy_surface(surf1), Err(ClientError::InvalidState));
            let desc = BufferDesc::new(32, 32, 128, PixelFormat::Xrgb8888).unwrap();
            let buf2 = s2.create_buffer(desc, None).unwrap();
            assert_eq!(buf2.get(), last_id_e1 + 1);
            let surf2 = s2.create_surface(None).unwrap();
            let _view2 = s2.create_app_view(surf2, None).unwrap();
            s2.buffer_pixels_mut(buf2).unwrap().fill(0x5A);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 32, 32));
            assert_eq!(s2.commit_v2(surf2, buf2, dmg, 2).unwrap(), 1);
            let mut post_evs = Vec::new();
            drain_until(&mut s2, &mut post_evs, |es| {
                es.iter()
                    .any(|e| matches!(e, ClientEvent::BufferReleased { commit_seq: 1, .. }))
            });
            done2_f.store(true, Ordering::Release);
            let _ = rx_readback_done.recv();
            drop(s2);
        });
        srv2.step_until_done(&done2);
        let sha = srv2.read_back(0, 0).expect("post-reconnect scanout").4;
        let _ = tx_readback_done.send(());
        h.join().unwrap();
        sha
    });

    assert_eq!(post_sha, pre_sha);
    assert!(srv2.stop().success());
}

#[test]
fn hr02_handshake_flap_backoff_and_recovery_cross_process() {
    let mut srv1 = ServerProcess::spawn_v2(32, 32, 1);
    let sock_path = srv1.sock_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock = Arc::new(AtomicU64::new(500));

    let s1 = std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_f = Arc::clone(&done);
        let sock = sock_path.clone();
        let clk = Arc::clone(&clock);
        let h = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&done_f));
            let t = connect_host(&sock, clk);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            let _surf = s.create_surface(None).unwrap();
            done_f.store(true, Ordering::Release);
            s
        });
        srv1.step_until_done(&done);
        h.join().unwrap()
    });

    srv1.kill_now();
    drop(srv1);

    // Bind a flapping socket on the exact same path that accepts 1 connection and
    // drops it before sending Welcome, then hand off to real epoch-3 server.
    let _ = remove_file(&sock_path);
    let flap_listener = UnixListener::bind(&sock_path).expect("bind flap listener");

    let policy = ReconnectPolicy {
        initial_backoff_ns: 10_000_000,
        max_backoff_ns: 40_000_000,
        max_attempts: 4,
        max_restarts: 2,
        handshake_timeout_ns: None,
    };

    let (attempts, delays, new_epoch, elapsed_ns) = std::thread::scope(|scope| {
        let (tx_srv3_up, rx_srv3_up) = std::sync::mpsc::channel::<()>();
        let client_done = Arc::new(AtomicBool::new(false));
        let client_done_f = Arc::clone(&client_done);
        let sock_c = sock_path.clone();
        let clk_c = Arc::clone(&clock);

        let h_client = scope.spawn(move || {
            let _done_guard = DoneGuard(Arc::clone(&client_done_f));
            let mut rloop = ReconnectLoop::from_session(&s1, policy);
            let mut recorded_delays = Vec::new();
            let attempt_no = Arc::new(AtomicU64::new(0));
            let outcome = rloop
                .reconnect_from(
                    &s1,
                    || {
                        let idx = attempt_no.fetch_add(1, Ordering::Relaxed);
                        if idx == 1 {
                            rx_srv3_up.recv().unwrap();
                        }
                        let clk = Arc::clone(&clk_c);
                        HostClientTransport::connect(&sock_c, move || {
                            MonoTime::from_nanos(clk.load(Ordering::Relaxed))
                        })
                        .map_err(|_| TransportError::Closed)
                    },
                    || MonoTime::from_nanos(clk_c.load(Ordering::Relaxed)),
                    |delay| {
                        recorded_delays.push(delay);
                        clk_c.fetch_add(delay, Ordering::Relaxed);
                    },
                )
                .expect("recovery on epoch 3 after handshake flap");
            assert_eq!(outcome.session.welcome().epoch, Epoch::new(3));
            client_done_f.store(true, Ordering::Release);
            (
                outcome.attempts,
                recorded_delays,
                outcome.new_epoch,
                outcome.elapsed_ns,
            )
        });

        // Attempt 1 connects to flap_listener and is immediately closed before Welcome.
        // Non-blocking accept checks client_done so a client panic never hangs the test.
        flap_listener
            .set_nonblocking(true)
            .expect("set flap_listener nonblocking");
        loop {
            match flap_listener.accept() {
                Ok((flap_conn, _)) => {
                    drop(flap_conn);
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if client_done.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::yield_now();
                }
                Err(err) => {
                    panic!("flap_listener accept failed: {err:?}");
                }
            }
        }
        drop(flap_listener);

        let mut srv3 = ServerProcess::spawn_on_paths(sock_path.clone(), ctrl_path, 32, 32, 3, true);
        let _ = tx_srv3_up.send(());
        srv3.step_until_done(&client_done);
        let res = h_client.join().unwrap();
        assert!(srv3.stop().success());
        res
    });

    assert_eq!(attempts, 2);
    assert_eq!(delays, vec![10_000_000]);
    assert_eq!(new_epoch, Epoch::new(3));
    assert_eq!(elapsed_ns, 10_000_000);
}

#[test]
fn hr03_shell_socket_reconnect_reauth_and_app_denial_cross_process() {
    let mut srv1 = ServerProcess::spawn_v2(64, 48, 1);
    let sock_path = srv1.sock_path.clone();
    let shell_path = srv1.shell_path.clone();
    let ctrl_path = srv1.ctrl_path.clone();
    let clock_shell = Arc::new(AtomicU64::new(100));
    let clock_app = Arc::new(AtomicU64::new(100));

    let (
        shell_s1,
        old_mgr,
        old_shell_surf,
        old_shell_role,
        shell_last_id_e1,
        app_s1,
        app_last_id_e1,
    ) = std::thread::scope(|scope| {
        let shell_ready = Arc::new(AtomicBool::new(false));
        let app_ready = Arc::new(AtomicBool::new(false));
        let (tx_killed, rx_killed) = std::sync::mpsc::channel::<()>();

        let shell_ready_f = Arc::clone(&shell_ready);
        let sh_path = shell_path.clone();
        let clk_sh = Arc::clone(&clock_shell);
        let h_shell = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&shell_ready_f));
            let t = connect_host(&sh_path, clk_sh);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            assert_eq!(s.welcome().epoch, Epoch::new(1));
            let shell_ver = s
                .welcome()
                .has_shell_manager()
                .expect("privileged .shell endpoint must offer ShellManager");
            assert!(shell_ver >= SHELL_MANAGER_VERSION);
            let mgr = s.bind_shell_manager(shell_ver, None).unwrap();
            let surf = s.create_surface(None).unwrap();
            let role = s
                .create_shell_surface(mgr, surf, ShellSurfaceRole::StatusBar, None)
                .unwrap();
            s.set_shell_surface_placement(role, ShellLayer::Shell, 0, 0, 64, 16, None)
                .unwrap();
            let last_id = role.get();
            shell_ready_f.store(true, Ordering::Release);
            let _ = rx_killed.recv();
            let _ = s.wait_events(None);
            (s, mgr, surf, role, last_id)
        });

        srv1.step_until_done(&shell_ready);

        let app_ready_f = Arc::clone(&app_ready);
        let ap_path = sock_path.clone();
        let clk_ap = Arc::clone(&clock_app);
        let h_app = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&app_ready_f));
            let t = connect_host(&ap_path, clk_ap);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            assert_eq!(s.welcome().epoch, Epoch::new(1));
            assert_eq!(s.welcome().has_shell_manager(), None);
            assert_eq!(
                s.bind_shell_manager(SHELL_MANAGER_VERSION, None),
                Err(ClientError::UnsupportedInterface)
            );
            let surf = s.create_surface(None).unwrap();
            let last_id = surf.get();
            app_ready_f.store(true, Ordering::Release);
            (s, last_id)
        });

        srv1.step_until_done(&app_ready);
        srv1.kill_now();
        let _ = tx_killed.send(());

        let (sh_s, mgr, surf, role, sh_last) = h_shell.join().unwrap();
        let (ap_s, ap_last) = h_app.join().unwrap();
        (sh_s, mgr, surf, role, sh_last, ap_s, ap_last)
    });

    // Respawn fresh server on the same .sock and .sock.shell paths with epoch 2.
    let mut srv2 = ServerProcess::spawn_on_paths(sock_path.clone(), ctrl_path, 64, 48, 2, true);
    let policy = ReconnectPolicy {
        initial_backoff_ns: 10_000_000,
        max_backoff_ns: 10_000_000,
        max_attempts: 4,
        max_restarts: 2,
        handshake_timeout_ns: Some(2_000_000_000),
    };

    std::thread::scope(|scope| {
        let shell_e2_done = Arc::new(AtomicBool::new(false));
        let shell_e2_f = Arc::clone(&shell_e2_done);
        let sh_path = shell_path.clone();
        let clk_sh = Arc::clone(&clock_shell);
        let h_shell2 = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&shell_e2_f));
            let mut rloop = ReconnectLoop::from_session(&shell_s1, policy);
            let outcome = rloop
                .reconnect_from(
                    &shell_s1,
                    || {
                        let c = Arc::clone(&clk_sh);
                        HostClientTransport::connect(&sh_path, move || {
                            MonoTime::from_nanos(c.load(Ordering::Relaxed))
                        })
                        .map_err(|_| TransportError::Closed)
                    },
                    || MonoTime::from_nanos(clk_sh.load(Ordering::Relaxed)),
                    |ns| {
                        clk_sh.fetch_add(ns, Ordering::Relaxed);
                    },
                )
                .unwrap();
            assert_eq!(outcome.old_epoch, Epoch::new(1));
            assert_eq!(outcome.new_epoch, Epoch::new(2));
            let mut s2 = outcome.session;
            let shell_ver2 = s2
                .welcome()
                .has_shell_manager()
                .expect("reconnected .shell endpoint must re-offer ShellManager");
            assert!(shell_ver2 >= SHELL_MANAGER_VERSION);

            // Old epoch-1 shell handles must fail locally with InvalidState and zero wire frames.
            let sent_before = s2.transport().messages_sent();
            assert_eq!(
                s2.activate_view(old_mgr, 1, None),
                Err(ClientError::InvalidState)
            );
            assert_eq!(
                s2.create_shell_surface(old_mgr, old_shell_surf, ShellSurfaceRole::StatusBar, None),
                Err(ClientError::InvalidState)
            );
            assert_eq!(
                s2.set_shell_surface_placement(
                    old_shell_role,
                    ShellLayer::Shell,
                    0,
                    0,
                    64,
                    16,
                    None
                ),
                Err(ClientError::InvalidState)
            );
            assert_eq!(
                s2.transport().messages_sent(),
                sent_before,
                "stale shell handles must emit zero wire frames on reconnected epoch-2 session"
            );

            // Re-authenticated shell binds new non-regressing handles on epoch 2.
            let mgr2 = s2.bind_shell_manager(shell_ver2, None).unwrap();
            assert!(mgr2.get() > shell_last_id_e1);
            let surf2 = s2.create_surface(None).unwrap();
            assert!(surf2.get() > mgr2.get());
            let role2 = s2
                .create_shell_surface(mgr2, surf2, ShellSurfaceRole::StatusBar, None)
                .unwrap();
            assert!(role2.get() > surf2.get());
            s2.set_shell_surface_placement(role2, ShellLayer::Shell, 0, 0, 64, 16, None)
                .unwrap();
            let desc = BufferDesc::new(64, 16, 256, PixelFormat::Rgba8Premul).unwrap();
            let buf2 = s2.create_buffer(desc, None).unwrap();
            s2.buffer_pixels_mut(buf2).unwrap().fill(0x90);
            let mut dmg = DamageRectList::new();
            let _ = dmg.push(RawDamageRect::new(0, 0, 64, 16));
            let _ = s2.commit_v2(surf2, buf2, dmg, 1).unwrap();
            shell_e2_f.store(true, Ordering::Release);
        });

        srv2.step_until_done(&shell_e2_done);
        h_shell2.join().unwrap();

        let app_e2_done = Arc::new(AtomicBool::new(false));
        let app_e2_f = Arc::clone(&app_e2_done);
        let ap_path = sock_path.clone();
        let clk_ap = Arc::clone(&clock_app);
        let h_app2 = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&app_e2_f));
            let mut rloop = ReconnectLoop::from_session(&app_s1, policy);
            let outcome = rloop
                .reconnect_from(
                    &app_s1,
                    || {
                        let c = Arc::clone(&clk_ap);
                        HostClientTransport::connect(&ap_path, move || {
                            MonoTime::from_nanos(c.load(Ordering::Relaxed))
                        })
                        .map_err(|_| TransportError::Closed)
                    },
                    || MonoTime::from_nanos(clk_ap.load(Ordering::Relaxed)),
                    |ns| {
                        clk_ap.fetch_add(ns, Ordering::Relaxed);
                    },
                )
                .unwrap();
            assert_eq!(outcome.new_epoch, Epoch::new(2));
            let mut s2 = outcome.session;
            assert_eq!(s2.welcome().has_shell_manager(), None);
            assert_eq!(
                s2.bind_shell_manager(SHELL_MANAGER_VERSION, None),
                Err(ClientError::UnsupportedInterface)
            );
            // Send raw wire Session.Bind(ShellManager) on the non-privileged .sock
            // endpoint and prove the real server rejects it with PermissionDenied(3)
            // without closing the application session.
            let probe_id = ObjectId::new(s2.next_id()).unwrap();
            let queued_before = s2.queued_sent();
            let mut req_buf = [0_u8; MAX_FRAME];
            let req_len = encode_request(
                ObjectId::SESSION,
                &Request::Bind {
                    queued_before,
                    interface: InterfaceId::ShellManager.number(),
                    version: SHELL_MANAGER_VERSION,
                    new_id: probe_id,
                },
                &mut req_buf,
            )
            .unwrap();
            let mut rep_buf = [0_u8; MAX_FRAME];
            let rep_len = s2
                .transport_mut()
                .call(&req_buf[..req_len], None, &mut rep_buf, None)
                .unwrap();
            let tbl = ObjectTable::with_session(2).unwrap();
            let decoded = decode_event(&rep_buf[..rep_len], &tbl).unwrap();
            assert_eq!(
                decoded.event,
                Event::Reply {
                    status: ReplyStatus::Error(CallError::PermissionDenied),
                    detail: u32::from(InterfaceId::ShellManager.number()),
                }
            );
            assert!(
                !s2.is_closed(),
                "PermissionDenied on non-shell Bind(0x0100) must not close application session"
            );
            let surf2 = s2.create_surface(None).unwrap();
            assert!(surf2.get() > app_last_id_e1);
            app_e2_f.store(true, Ordering::Release);
        });

        srv2.step_until_done(&app_e2_done);
        h_app2.join().unwrap();
    });

    assert!(srv2.stop().success());
}

#[test]
fn v2_clipboard_max_bounds_roundtrip_clear_destroy_and_v1_unsupported() {
    // Part 1: Session v1 server does not advertise Clipboard -> UnsupportedInterface without closing.
    let mut srv_v1 = ServerProcess::spawn(64, 64, 1);
    let sock_v1 = srv_v1.sock_path.clone();
    std::thread::scope(|scope| {
        let done = Arc::new(AtomicBool::new(false));
        let done_flag = Arc::clone(&done);
        let h = scope.spawn(move || {
            let _guard = DoneGuard(Arc::clone(&done_flag));
            let clock = Arc::new(AtomicU64::new(0));
            let t = connect_host(&sock_v1, clock);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            assert_eq!(s.welcome().session_version, 1);
            assert_eq!(s.welcome().has_clipboard(), None);
            assert_eq!(
                s.bind_clipboard(None),
                Err(ClientError::UnsupportedInterface)
            );
            assert!(!s.is_closed());
            done_flag.store(true, Ordering::Release);
        });
        srv_v1.step_until_done(&done);
        h.join().unwrap();
    });
    assert!(srv_v1.stop().success());

    // Part 2: Session v2 server mediates exact max-bounds clipboard snapshot (4096 B, 8x64 B tags),
    // OfferAvailable, stale serial rejection, Clear, and Destroy over Unix sockets.
    let mut srv = ServerProcess::spawn_v2(64, 64, 1);
    let sock = srv.sock_path.clone();
    std::thread::scope(|scope| {
        let setup_done = Arc::new(AtomicBool::new(false));
        let setup_flag = Arc::clone(&setup_done);
        let op_done = Arc::new(AtomicBool::new(false));
        let op_flag = Arc::clone(&op_done);
        let (tx_entered, rx_entered) = std::sync::mpsc::channel::<()>();
        let (tx_keys_injected, rx_keys_injected) = std::sync::mpsc::channel::<()>();

        let h = scope.spawn(move || {
            let _setup_guard = DoneGuard(Arc::clone(&setup_flag));
            let _op_guard = DoneGuard(Arc::clone(&op_flag));
            let clock = Arc::new(AtomicU64::new(0));
            let t = connect_host(&sock, clock);
            let mut s = ClientSession::connect(t, 2, None).unwrap();
            assert_eq!(s.welcome().session_version, 2);
            assert_eq!(s.welcome().has_clipboard(), Some(1));

            let seat = s.bind_global(InterfaceId::Seat, 2, None).unwrap();
            let _kbd = s.get_keyboard(seat, None).unwrap();
            let clip = s.bind_clipboard(None).unwrap();
            let surf = s.create_surface(None).unwrap();
            let _view = s.create_app_view_v2(surf, None).unwrap();
            setup_flag.store(true, Ordering::Release);

            let mut collected = Vec::new();
            drain_until(&mut s, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::KeyboardEnter { .. }))
            });
            tx_entered.send(()).unwrap();
            rx_keys_injected.recv().unwrap();

            drain_until(&mut s, &mut collected, |evs| {
                evs.iter()
                    .filter(|e| matches!(e, ClientEvent::KeyboardKeyV2 { .. }))
                    .count()
                    >= 2
            });
            let latest_trace = collected
                .iter()
                .rev()
                .find_map(|e| match e {
                    ClientEvent::KeyboardKeyV2 { trace, .. } if *trace != 0 => Some(*trace),
                    _ => None,
                })
                .expect("non-zero trace on routed KeyboardKeyV2");

            let max_tags: Vec<String> = (0..MAX_CLIPBOARD_TYPES)
                .map(|i| {
                    let prefix = format!("application/x-kosmo-v2-{i}-");
                    format!(
                        "{prefix}{}",
                        "q".repeat(MAX_CLIPBOARD_TYPE_LEN - prefix.len())
                    )
                })
                .collect();
            let max_payload: Vec<u8> = (0..MAX_CLIPBOARD_BYTES)
                .map(|i| u8::try_from((i * 7 + 3) % 251).unwrap())
                .collect();

            s.clipboard_set_snapshot(clip, surf, latest_trace, &max_tags, &max_payload, None)
                .unwrap();
            collected.clear();
            drain_until(&mut s, &mut collected, |evs| {
                evs.iter()
                    .any(|e| matches!(e, ClientEvent::ClipboardOfferAvailable { .. }))
            });
            assert_eq!(
                s.clipboard_offer(),
                Some(&ClipboardOffer {
                    version: 1,
                    types: max_tags.clone(),
                })
            );

            let target_tag = &max_tags[MAX_CLIPBOARD_TYPES - 1];
            let got = s
                .clipboard_read_snapshot(clip, surf, latest_trace, 1, target_tag, None)
                .unwrap()
                .expect("snapshot payload");
            assert_eq!(got.version, 1);
            assert_eq!(got.type_tag, *target_tag);
            assert_eq!(got.payload, max_payload);

            // Unmatched type and mismatched version return Ok(None).
            assert_eq!(
                s.clipboard_read_snapshot(clip, surf, latest_trace, 0, "text/missing", None)
                    .unwrap(),
                None
            );
            assert_eq!(
                s.clipboard_read_snapshot(clip, surf, latest_trace, 99, target_tag, None)
                    .unwrap(),
                None
            );

            // Stale (0 < min_fresh_serial) and forged (> last_routed_input_serial) serials are
            // rejected with PermissionDenied without closing the session.
            for bad_serial in [0_u64, latest_trace.saturating_add(1)] {
                assert_eq!(
                    s.clipboard_read_snapshot(clip, surf, bad_serial, 0, target_tag, None),
                    Err(ClientError::CallRejected {
                        status: ReplyStatus::Error(CallError::PermissionDenied),
                        detail: u32::from(InterfaceId::Clipboard.number()),
                    })
                );
            }
            assert!(!s.is_closed());

            // Clear emits empty OfferAvailable and subsequent reads return Ok(None).
            s.clipboard_clear(clip, None).unwrap();
            collected.clear();
            drain_until(&mut s, &mut collected, |evs| {
                evs.iter().any(|e| {
                    matches!(
                        e,
                        ClientEvent::ClipboardOfferAvailable { types, .. } if types.is_empty()
                    )
                })
            });
            assert_eq!(
                s.clipboard_offer(),
                Some(&ClipboardOffer {
                    version: 1,
                    types: Vec::new(),
                })
            );
            assert_eq!(
                s.clipboard_read_snapshot(clip, surf, latest_trace, 0, target_tag, None)
                    .unwrap(),
                None
            );

            // Destroy retires handle cleanly, and synchronous rebind proves server processed Destroy.
            s.destroy_clipboard(clip).unwrap();
            assert_eq!(s.clipboard(), None);
            let clip2 = s.bind_clipboard(None).unwrap();
            assert!(clip2.get() > clip.get());
            assert_eq!(s.clipboard(), Some(clip2));
            assert!(!s.is_closed());
            op_flag.store(true, Ordering::Release);
        });

        srv.step_until_done(&setup_done);
        rx_entered.recv().unwrap();

        srv.advance_time(5_000_000);
        srv.inject_key(0, 5_000_000, KEY_A_PAGE, KEY_A_USAGE, true);
        srv.inject_packet_end(0, 5_000_000);
        srv.advance_time(6_000_000);
        srv.inject_key(0, 6_000_000, KEY_A_PAGE, KEY_A_USAGE, false);
        srv.inject_packet_end(0, 6_000_000);
        let _ = srv.step(0);
        tx_keys_injected.send(()).unwrap();

        srv.step_until_done(&op_done);
        h.join().unwrap();
    });
    assert!(srv.stop().success());
}
