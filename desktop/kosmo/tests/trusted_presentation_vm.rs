//! Cross-process scripted end-to-end tests for reserved trusted-area isolation,
//! verification-key ownership reveal, fail-closed policy disconnect, and
//! stuck-shell periodic-ping degradation with hardware F12 stop and F10 switch.
//!
//! Each script executes in two fresh independent `kosmo-server-headless`
//! processes and verifies byte-for-byte reproducibility against committed
//! `.record` and `.pixels` fixtures as well as an independent pure-state
//! reserved-strip reference renderer.

#![cfg(all(feature = "test-hooks", feature = "call-probes"))]
#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness and assertions"
)]

mod shell_support;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kosmo_sdk::kosmo_client::{ClientError, HostClientTransport, ShellLayer};
use kosmo_sdk::kosmo_jobs::StopReason;
use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_types::{BufferDesc, DamageRect, PixelFormat, convert};
use kosmo_shell::{ShellAction, ShellActionOutcome, ShellClient, ShellError, ShellPanelMode};

use shell_support::{
    CalcClient, FaultClient, ServerPixels, ServerProcess, connect_shell_at, drive_quiescent,
    gated_plan, inject_check_key_f11, inject_stop_key_f12, inject_switch_key_f10,
    sync_shell_and_commit, type_expression,
};

const PX_HEADER_BYTES: usize = 16;
const FORMAT_RGBA8_PREMUL: u32 = 1;
const FIRST_APP_PEER_ID: u64 = 4;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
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
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for (idx, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[idx] = u32::from_be_bytes(*word);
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
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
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

    let mut digest = [0_u8; 32];
    for (idx, word) in h.iter().enumerate() {
        digest[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn hex_digest(bytes: [u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

struct PxBitmap {
    width: u32,
    height: u32,
    stride: u32,
    pixels: Vec<u8>,
}

impl PxBitmap {
    fn load(name: &str) -> Self {
        let path = repo_root()
            .join("display")
            .join("server")
            .join("assets")
            .join("trusted")
            .join(name);
        let raw = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(raw.len() >= PX_HEADER_BYTES);
        let width = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let height = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let stride = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let format = u32::from_le_bytes(raw[12..16].try_into().unwrap());
        assert_eq!(format, FORMAT_RGBA8_PREMUL);
        Self {
            width,
            height,
            stride,
            pixels: raw[PX_HEADER_BYTES..].to_vec(),
        }
    }

    fn blit_onto(&self, dst: &mut [u8], dst_w: u32, dst_h: u32, ox: u32, oy: u32) {
        let x1 = ox.saturating_add(self.width).min(dst_w);
        let y1 = oy.saturating_add(self.height).min(dst_h);
        if ox >= x1 || oy >= y1 {
            return;
        }
        let span_bytes = ((x1 - ox) as usize) * 4;
        for y in oy..y1 {
            let sy = (y - oy) as usize;
            let s0 = sy * (self.stride as usize);
            let d0 = ((y * dst_w + ox) as usize) * 4;
            dst[d0..d0 + span_bytes].copy_from_slice(&self.pixels[s0..s0 + span_bytes]);
        }
    }
}

#[derive(Clone, Copy)]
enum RefPolicy {
    Unknown,
    Normal,
}

/// Computes the independent reference Xrgb8888 SHA-256 digest of the reserved
/// top strip (`width x height`) directly from the committed `.px` bitmaps.
fn reference_strip_sha256(
    width: u32,
    height: u32,
    policy: RefPolicy,
    shell_unresponsive: bool,
    check_key_peer: Option<u64>,
) -> [u8; 32] {
    let mut rgba = vec![0_u8; (width as usize) * (height as usize) * 4];
    let bg = PxBitmap::load("bg-strip.px");
    for y in 0..height {
        let sy = (y % bg.height) as usize;
        for x in 0..width {
            let sx = (x % bg.width) as usize;
            let s0 = sy * (bg.stride as usize) + sx * 4;
            let d0 = ((y * width + x) as usize) * 4;
            rgba[d0..d0 + 4].copy_from_slice(&bg.pixels[s0..s0 + 4]);
        }
    }

    let band = width / 4;
    let status = match policy {
        RefPolicy::Unknown => PxBitmap::load("status-unknown.px"),
        RefPolicy::Normal => PxBitmap::load("status-normal.px"),
    };
    status.blit_onto(&mut rgba, width, height, 0, 0);

    let capture = PxBitmap::load("capture-inactive.px");
    capture.blit_onto(&mut rgba, width, height, band, 0);

    if shell_unresponsive {
        let stop_w = band / 2;
        PxBitmap::load("degraded-stop.px").blit_onto(&mut rgba, width, height, band * 2, 0);
        PxBitmap::load("degraded-switch.px").blit_onto(
            &mut rgba,
            width,
            height,
            band * 2 + stop_w,
            0,
        );
    }

    if let Some(peer_id) = check_key_peer {
        let check_x = band * 3;
        PxBitmap::load("fg-owner-prefix.px").blit_onto(&mut rgba, width, height, check_x, 0);
        const HEX_FILES: [&str; 16] = [
            "glyph-0.px",
            "glyph-1.px",
            "glyph-2.px",
            "glyph-3.px",
            "glyph-4.px",
            "glyph-5.px",
            "glyph-6.px",
            "glyph-7.px",
            "glyph-8.px",
            "glyph-9.px",
            "glyph-a.px",
            "glyph-b.px",
            "glyph-c.px",
            "glyph-d.px",
            "glyph-e.px",
            "glyph-f.px",
        ];
        for idx in 0..6_u32 {
            let shift = (5 - idx) * 4;
            let nibble = ((peer_id >> shift) & 0x0F) as usize;
            PxBitmap::load(HEX_FILES[nibble]).blit_onto(
                &mut rgba,
                width,
                height,
                check_x + 32 + idx * 8,
                0,
            );
        }
    }

    let src_desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).unwrap();
    let dst_desc = BufferDesc::new(width, height, width * 4, PixelFormat::Xrgb8888).unwrap();
    let mut xrgb = vec![0_u8; dst_desc.byte_len() as usize];
    let rect = DamageRect::new(0, 0, width, height).unwrap();
    convert(src_desc, &rgba, rect, dst_desc, &mut xrgb, 0, 0).unwrap();
    let mut framed = Vec::with_capacity(PX_HEADER_BYTES + xrgb.len());
    for field in [
        dst_desc.width(),
        dst_desc.height(),
        dst_desc.stride(),
        2_u32,
    ] {
        framed.extend_from_slice(&field.to_le_bytes());
    }
    framed.extend_from_slice(&xrgb);
    sha256_bytes(&framed)
}

#[derive(Debug, PartialEq, Eq)]
struct ScriptRun {
    record_text: String,
    pixels_text: String,
    checkpoints: BTreeMap<String, CheckpointData>,
}

#[derive(Debug, PartialEq, Eq)]
struct CheckpointData {
    frame: ServerPixels,
    strip: ServerPixels,
    focus_gen: u64,
    calc_inputs: BTreeMap<String, String>,
    calc_results: BTreeMap<String, String>,
    calc_cancelled: BTreeMap<String, bool>,
    calc_unfinished: BTreeMap<String, usize>,
    calc_finished: BTreeMap<String, Vec<(usize, Option<StopReason>)>>,
}

fn parse_dims(field: &str) -> (u32, u32) {
    let (w, h) = field
        .split_once('x')
        .unwrap_or_else(|| panic!("invalid dimensions {field:?}"));
    (w.parse().unwrap(), h.parse().unwrap())
}

fn parse_kv_u64(field: &str, key: &str) -> u64 {
    let rest = field
        .strip_prefix(&format!("{key}="))
        .unwrap_or_else(|| panic!("expected {key}=... in {field:?}"));
    rest.parse().unwrap()
}

fn parse_kv_rgb(field: &str, key: &str) -> [u8; 3] {
    let rest = field
        .strip_prefix(&format!("{key}="))
        .unwrap_or_else(|| panic!("expected {key}=r,g,b in {field:?}"));
    let parts: Vec<u8> = rest.split(',').map(|p| p.parse().unwrap()).collect();
    assert_eq!(parts.len(), 3, "expected 3 RGB components in {field:?}");
    [parts[0], parts[1], parts[2]]
}

fn execute_script(script_text: &str) -> ScriptRun {
    let mut width = 0_u32;
    let mut height = 0_u32;
    let mut bar_h = 0_u32;
    let mut server: Option<Arc<Mutex<ServerProcess>>> = None;
    let mut sock_path = String::new();
    let mut shell_path = String::new();
    let mut shell: Option<ShellClient<HostClientTransport>> = None;
    let mut frozen_shell: Option<ShellClient<HostClientTransport>> = None;
    let mut frozen_shell_msgs = 0_u64;
    let mut calcs: Vec<(String, CalcClient)> = Vec::new();
    let mut faults: Vec<(String, FaultClient)> = Vec::new();
    let mut time_ns = 0_u64;

    let mut record_lines = Vec::new();
    let mut pixel_lines = Vec::new();
    let mut checkpoints = BTreeMap::new();

    for raw_line in script_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "output" => {
                assert_eq!(tokens.len(), 5, "invalid output line: {line}");
                let (w, h) = parse_dims(tokens[1]);
                assert_eq!(tokens[2], "xrgb8888");
                width = w;
                height = h;
                bar_h = parse_kv_u64(tokens[3], "trusted_bar") as u32;
                let ping_interval = parse_kv_u64(tokens[4], "shell_ping_interval_ns");
                let proc = ServerProcess::spawn_with_trusted_bar(w, h, 1, bar_h, ping_interval);
                sock_path = proc.sock_path.clone();
                shell_path = proc.shell_path.clone();
                server = Some(Arc::new(Mutex::new(proc)));
            }
            "connect_shell" => {
                let bar_y = parse_kv_u64(tokens[1], "bar_y") as u32;
                let srv = server.as_ref().expect("server spawned");
                shell = Some(connect_shell_at(srv, &shell_path, bar_y));
            }
            "policy" => {
                let srv = server.as_ref().expect("server spawned");
                match tokens[1] {
                    "normal" => srv.lock().unwrap().set_policy(true),
                    "disconnect" => srv.lock().unwrap().set_policy(false),
                    other => panic!("unknown policy command {other:?}"),
                }
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
            }
            "launch_calc" => {
                let name = tokens[1].to_owned();
                let srv = server.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(srv, sh);
                }
                let calc = CalcClient::connect(srv, &sock_path, Vec::new());
                calcs.push((name, calc));
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
            }
            "launch_calc_gated" => {
                let name = tokens[1].to_owned();
                let plan_line = tokens[2].replace("\\t", "\t");
                let srv = server.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(srv, sh);
                }
                let calc = CalcClient::connect(srv, &sock_path, vec![gated_plan(&plan_line)]);
                calcs.push((name, calc));
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
            }
            "type" | "type_exec" => {
                let execute = tokens[0] == "type_exec";
                let _target = tokens[1];
                let expr = tokens[2];
                let srv = server.as_ref().expect("server spawned");
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                time_ns = type_expression(
                    srv,
                    shell.as_mut(),
                    &mut refs,
                    extra,
                    time_ns,
                    expr,
                    execute,
                );
            }
            "try_shell_place" => {
                let layer = match tokens[1] {
                    "trusted" => ShellLayer::Trusted,
                    "shell" => ShellLayer::Shell,
                    other => panic!("unknown shell layer {other:?}"),
                };
                let x: u32 = tokens[2].parse().unwrap();
                let y: u32 = tokens[3].parse().unwrap();
                let w: u32 = tokens[4].parse().unwrap();
                let h: u32 = tokens[5].parse().unwrap();
                let expected = tokens[6];
                let sh = shell.as_mut().expect("live shell");
                let err = sh
                    .set_placement(layer, x, y, w, h, None)
                    .expect_err("placement into reserved area or trusted layer must fail");
                match (expected, err) {
                    (
                        "expect_permission_denied",
                        ShellError::Client(ClientError::CallRejected { status, .. }),
                    ) => assert_eq!(status.code(), 3, "expected PermissionDenied (3)"),
                    (
                        "expect_invalid_argument",
                        ShellError::Client(ClientError::CallRejected { status, .. }),
                    ) => {
                        assert_eq!(status.code(), 5, "expected InvalidArgument (5)");
                        assert_eq!(format!("{status:?}"), "Error(InvalidArgument)");
                    }
                    (exp, other) => panic!("expected {exp}, got {other:?}"),
                }
            }
            "connect_adversarial" => {
                let name = tokens[1].to_owned();
                let (fw, fh) = parse_dims(tokens[2]);
                let forged_bar = parse_kv_u64(tokens[3], "forged_bar") as u32;
                let bar_rgb = parse_kv_rgb(tokens[4], "bar_rgb");
                let body_rgb = parse_kv_rgb(tokens[5], "body_rgb");
                let srv = server.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(srv, sh);
                }
                let mut client = FaultClient::connect_delayed_view(srv, &sock_path);
                client.create_view_and_commit_forged_bar(fw, fh, forged_bar, bar_rgb, body_rgb);
                faults.push((name, client));
                for _ in 0..256 {
                    let extra = frozen_shell_msgs
                        + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                    let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                    drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
                    let mut drained = false;
                    for (_, f) in &mut faults {
                        if f.drain() {
                            drained = true;
                        }
                    }
                    if !drained && faults.iter().all(|(_, f)| f.is_commit_released()) {
                        break;
                    }
                }
                assert!(
                    faults.iter().all(|(_, f)| f.is_commit_released()),
                    "adversarial client commit was not released"
                );
            }
            "switch_menu" => {
                let target_app = tokens[1];
                let srv = server.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("live shell");
                assert_eq!(
                    sh.dispatch_action(ShellAction::OpenMenu, None).unwrap(),
                    ShellActionOutcome::None
                );
                assert_eq!(
                    sh.dispatch_action(ShellAction::SelectApp(target_app.to_owned()), None)
                        .unwrap(),
                    ShellActionOutcome::None
                );
                assert_eq!(
                    sh.state().panel_mode(),
                    &ShellPanelMode::EntryMenu {
                        selected_app: Some(target_app.to_owned()),
                    }
                );
                let outcome = sh
                    .dispatch_action(ShellAction::ConfirmSwitch, None)
                    .unwrap();
                match outcome {
                    ShellActionOutcome::ActivateView { app_id, .. } => {
                        assert_eq!(app_id, target_app);
                    }
                    other => panic!("expected ActivateView, got {other:?}"),
                }
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, Some(sh), &mut refs, extra);
                sync_shell_and_commit(srv, sh);
            }
            "check_key" => {
                let pressed = match tokens[1] {
                    "press" => true,
                    "release" => false,
                    other => panic!("invalid check_key state {other:?}"),
                };
                let srv = server.as_ref().expect("server spawned");
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                time_ns =
                    inject_check_key_f11(srv, shell.as_mut(), &mut refs, extra, time_ns, pressed);
            }
            "freeze_shell" => {
                let sh = shell.take().expect("shell live before freeze");
                frozen_shell_msgs = sh.session().transport().messages_sent();
                frozen_shell = Some(sh);
            }
            "unfreeze_shell" => {
                let mut sh = frozen_shell.take().expect("shell frozen before unfreeze");
                frozen_shell_msgs = 0;
                let srv = server.as_ref().expect("server spawned");
                let extra = faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, Some(&mut sh), &mut refs, extra);
                sync_shell_and_commit(srv, &mut sh);
                shell = Some(sh);
            }
            "advance_time" => {
                let target_ns: u64 = tokens[1].parse().unwrap();
                time_ns = time_ns.max(target_ns);
                let srv = server.as_ref().expect("server spawned");
                srv.lock().unwrap().advance_time(time_ns);
                for (_, calc) in &calcs {
                    calc.set_clock(time_ns);
                }
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
            }
            "inject_f12" => {
                let srv = server.as_ref().expect("server spawned");
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                time_ns = inject_stop_key_f12(srv, shell.as_mut(), &mut refs, extra, time_ns);
            }
            "inject_f10" => {
                let srv = server.as_ref().expect("server spawned");
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                time_ns = inject_switch_key_f10(srv, shell.as_mut(), &mut refs, extra, time_ns);
            }
            "release_gates" => {
                let srv = server.as_ref().expect("server spawned");
                for (_, calc) in &mut calcs {
                    calc.release_gate(0, Gate::Between(0));
                }
                let extra =
                    frozen_shell_msgs + faults.iter().map(|(_, f)| f.messages_sent()).sum::<u64>();
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, extra);
            }
            "checkpoint" => {
                let label = tokens[1].to_owned();
                let srv = server.as_ref().expect("server spawned");
                let (frame, strip) = {
                    let mut guard = srv.lock().unwrap();
                    let f = guard.read_back(0, 0).expect("full frame scanout");
                    let s = guard
                        .read_back_strip(0, 0, bar_h)
                        .expect("reserved strip scanout");
                    (f, s)
                };
                assert_eq!((frame.width, frame.height), (width, height));
                assert_eq!((strip.width, strip.height), (width, bar_h));

                record_lines.push(format!("checkpoint {label}"));
                let focus_gen = if let Some(sh) = shell.as_ref() {
                    for line in sh.record() {
                        record_lines.push(format!("shell {line}"));
                    }
                    sh.state().focus_gen()
                } else {
                    record_lines.push("shell frozen".to_owned());
                    frozen_shell.as_ref().map_or(0, |sh| sh.state().focus_gen())
                };

                let mut calc_inputs = BTreeMap::new();
                let mut calc_results = BTreeMap::new();
                let mut calc_cancelled = BTreeMap::new();
                let mut calc_unfinished = BTreeMap::new();
                let mut calc_finished = BTreeMap::new();

                for (name, calc) in &calcs {
                    let input = calc.input_line_record();
                    let result = calc.result_record();
                    let cancelled = calc.was_cancelled(0);
                    let unfinished = calc.shell.port().unfinished();
                    let finished = calc.finished_reports();
                    record_lines.push(format!(
                        "calc {name} {input} | {result} | unfinished={unfinished} cancelled={cancelled}"
                    ));
                    calc_inputs.insert(name.clone(), input);
                    calc_results.insert(name.clone(), result);
                    calc_cancelled.insert(name.clone(), cancelled);
                    calc_unfinished.insert(name.clone(), unfinished);
                    calc_finished.insert(name.clone(), finished);
                }

                pixel_lines.push(format!(
                    "checkpoint {label} frame {}x{} stride={} xrgb8888 sha256={}",
                    frame.width,
                    frame.height,
                    frame.stride,
                    frame.hex()
                ));
                pixel_lines.push(format!(
                    "checkpoint {label} strip {}x{} stride={} xrgb8888 sha256={}",
                    strip.width,
                    strip.height,
                    strip.stride,
                    strip.hex()
                ));

                checkpoints.insert(
                    label,
                    CheckpointData {
                        frame,
                        strip,
                        focus_gen,
                        calc_inputs,
                        calc_results,
                        calc_cancelled,
                        calc_unfinished,
                        calc_finished,
                    },
                );
            }
            other => panic!("unknown script instruction {other:?}"),
        }
    }

    let srv = server.expect("server spawned");
    assert!(srv.lock().unwrap().stop().success());
    drop(frozen_shell);

    let mut record_text = record_lines.join("\n");
    record_text.push('\n');
    let mut pixels_text = pixel_lines.join("\n");
    pixels_text.push('\n');
    ScriptRun {
        record_text,
        pixels_text,
        checkpoints,
    }
}

fn script_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("scripts")
}

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
}

#[test]
fn reserved_area_isolation_check_key_and_policy_disconnect_are_reproducible() {
    let script = fs::read_to_string(script_dir().join("trusted-reserved-isolation.script"))
        .expect("read trusted-reserved-isolation.script");

    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(
        run1, run2,
        "two independent server processes must produce byte-identical records and pixel digests"
    );

    let ref_normal = reference_strip_sha256(480, 24, RefPolicy::Normal, false, None);
    let ref_check =
        reference_strip_sha256(480, 24, RefPolicy::Normal, false, Some(FIRST_APP_PEER_ID));
    let ref_unknown = reference_strip_sha256(480, 24, RefPolicy::Unknown, false, None);

    let cp_normal = &run1.checkpoints["policy_normal"];
    let cp_adv = &run1.checkpoints["after_adversarial_commit"];
    let cp_back = &run1.checkpoints["back_to_calc1"];
    let cp_held = &run1.checkpoints["check_key_held"];
    let cp_rel = &run1.checkpoints["check_key_released"];
    let cp_disc = &run1.checkpoints["policy_disconnected"];

    assert_eq!(
        cp_normal.strip.sha256,
        ref_normal,
        "policy_normal strip must match pure-state reference ({})",
        hex_digest(ref_normal)
    );
    assert_eq!(
        cp_adv.strip.sha256, ref_normal,
        "adversarial oversized commit must not alter a single pixel in the reserved strip"
    );
    assert_ne!(
        cp_adv.frame.sha256, cp_normal.frame.sha256,
        "adversarial application surface must still render below the reserved strip"
    );

    assert_eq!(
        cp_held.strip.sha256,
        ref_check,
        "holding F11 must reveal server-owned foreground identity ({})",
        hex_digest(ref_check)
    );
    assert_ne!(cp_held.strip.sha256, ref_normal);
    assert_eq!(
        cp_held.focus_gen, cp_back.focus_gen,
        "F11 verification key must not trigger focus switching"
    );
    assert_eq!(
        cp_held.calc_inputs["calc-1"], cp_back.calc_inputs["calc-1"],
        "F11 verification key must not leak to the focused calculator"
    );

    assert_eq!(
        cp_rel.strip.sha256, ref_normal,
        "releasing F11 must hide foreground ownership reveal"
    );
    assert_eq!(cp_rel.focus_gen, cp_back.focus_gen);
    assert_eq!(cp_rel.calc_inputs["calc-1"], cp_back.calc_inputs["calc-1"]);

    assert_eq!(
        cp_disc.strip.sha256,
        ref_unknown,
        "policy disconnect must fail closed to StatusUnknown ({})",
        hex_digest(ref_unknown)
    );
    assert_ne!(cp_disc.strip.sha256, ref_normal);

    let expected_record = fs::read_to_string(data_dir().join("trusted-reserved-isolation.record"))
        .expect("read trusted-reserved-isolation.record");
    let expected_pixels = fs::read_to_string(data_dir().join("trusted-reserved-isolation.pixels"))
        .expect("read trusted-reserved-isolation.pixels");
    if run1.record_text != expected_record || run1.pixels_text != expected_pixels {
        panic!(
            "trusted presentation fixture mismatch\n=== ACTUAL RECORD ===\n{}\n=== ACTUAL PIXELS ===\n{}",
            run1.record_text, run1.pixels_text
        );
    }
}

#[test]
fn stuck_shell_degrades_and_recovers_stop_and_switch_reproducibly() {
    let script = fs::read_to_string(script_dir().join("stuck-shell-degraded-stop-switch.script"))
        .expect("read stuck-shell-degraded-stop-switch.script");

    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(
        run1, run2,
        "two independent server processes must produce byte-identical records and pixel digests"
    );

    let ref_healthy = reference_strip_sha256(480, 24, RefPolicy::Normal, false, None);
    let ref_degraded = reference_strip_sha256(480, 24, RefPolicy::Normal, true, None);

    let cp_healthy = &run1.checkpoints["both_jobs_running_shell_healthy"];
    let cp_degraded = &run1.checkpoints["shell_unresponsive_degraded"];
    let cp_f12 = &run1.checkpoints["after_f12_stop"];
    let cp_done = &run1.checkpoints["gates_released"];
    let cp_f10 = &run1.checkpoints["after_f10_switch"];
    let cp_rec = &run1.checkpoints["after_shell_recovery"];

    assert_eq!(cp_healthy.strip.sha256, ref_healthy);
    assert_eq!(cp_healthy.calc_unfinished["calc-1"], 1);
    assert_eq!(cp_healthy.calc_unfinished["calc-2"], 1);

    assert_eq!(
        cp_degraded.strip.sha256,
        ref_degraded,
        "periodic shell ping timeout must illuminate degraded stop/switch controls ({})",
        hex_digest(ref_degraded)
    );
    assert_ne!(cp_degraded.strip.sha256, ref_healthy);
    assert_ne!(cp_degraded.frame.sha256, cp_healthy.frame.sha256);

    assert!(
        cp_f12.calc_cancelled["calc-2"],
        "F12 must cancel focused calc-2 even while shell is frozen"
    );
    assert!(
        !cp_f12.calc_cancelled["calc-1"],
        "F12 must not cancel unfocused calc-1"
    );

    assert_eq!(
        cp_done.calc_finished["calc-2"],
        vec![(0, Some(StopReason::Cancellation))]
    );
    assert_eq!(cp_done.calc_results["calc-2"], "result -");
    assert_eq!(cp_done.calc_finished["calc-1"], vec![(1, None)]);
    assert_eq!(
        cp_done.calc_results["calc-1"],
        "result value (source 3, settings 0): 3"
    );

    assert_ne!(
        cp_f10.calc_inputs["calc-1"], cp_done.calc_inputs["calc-1"],
        "F10 degraded switch must route subsequent typing to calc-1"
    );
    assert_eq!(
        cp_f10.calc_inputs["calc-2"], cp_done.calc_inputs["calc-2"],
        "calc-2 must not receive typing after F10 switched focus to calc-1"
    );

    assert_eq!(
        cp_rec.strip.sha256,
        ref_healthy,
        "unfreezing shell and answering Pong must withdraw degraded controls ({})",
        hex_digest(ref_healthy)
    );
    assert_ne!(
        cp_rec.frame.sha256, cp_f10.frame.sha256,
        "shell recovery must restore full Layer::Shell brightness and bar state"
    );

    let expected_record =
        fs::read_to_string(data_dir().join("stuck-shell-degraded-stop-switch.record"))
            .expect("read stuck-shell-degraded-stop-switch.record");
    let expected_pixels =
        fs::read_to_string(data_dir().join("stuck-shell-degraded-stop-switch.pixels"))
            .expect("read stuck-shell-degraded-stop-switch.pixels");
    if run1.record_text != expected_record || run1.pixels_text != expected_pixels {
        panic!(
            "trusted presentation fixture mismatch\n=== ACTUAL RECORD ===\n{}\n=== ACTUAL PIXELS ===\n{}",
            run1.record_text, run1.pixels_text
        );
    }
}
