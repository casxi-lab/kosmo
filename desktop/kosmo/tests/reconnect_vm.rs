//! Cross-process scripted end-to-end tests for display-server crash recovery
//! across the graphical shell and calculator clients.
//!
//! Each script executes in two fresh independent `kosmo-server-headless`
//! process lineages and verifies byte-for-byte reproducibility against
//! committed `.record` and `.pixels` fixtures, pre/post-restart pixel identity,
//! and trusted-indicator restoration strictly before any client reconnects.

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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kosmo_sdk::kosmo_client::{HostClientTransport, TransportError};
use kosmo_sdk::kosmo_jobs::StopReason;
use kosmo_sdk::kosmo_jobs::controllable::Gate;
use kosmo_sdk::kosmo_testkit::pixels::PixelDigest;
use kosmo_sdk::kosmo_types::{BufferDesc, DamageRect, Epoch, MonoTime, PixelFormat, convert};
use kosmo_shell::{ShellAction, ShellActionOutcome, ShellClient, ShellPanelMode};

use shell_support::{
    CalcClient, ServerPixels, ServerProcess, connect_shell_at, connect_sync_transport,
    drive_quiescent, drive_shell_commit_released, gated_plan, sync_shell_and_commit,
    type_expression,
};

const PX_HEADER_BYTES: usize = 16;
const FORMAT_RGBA8_PREMUL: u32 = 1;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace parent")
        .to_path_buf()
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

fn render_reference_strip_rgba(width: u32, bar_h: u32, policy: RefPolicy) -> Vec<u8> {
    let mut rgba = vec![0_u8; (width as usize) * (bar_h as usize) * 4];
    let bg = PxBitmap::load("bg-strip.px");
    for y in 0..bar_h {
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
    status.blit_onto(&mut rgba, width, bar_h, 0, 0);

    let capture = PxBitmap::load("capture-inactive.px");
    capture.blit_onto(&mut rgba, width, bar_h, band, 0);
    rgba
}

fn frame_xrgb_sha256(width: u32, height: u32, rgba: &[u8]) -> [u8; 32] {
    let src_desc = BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul).unwrap();
    let dst_desc = BufferDesc::new(width, height, width * 4, PixelFormat::Xrgb8888).unwrap();
    let mut xrgb = vec![0_u8; dst_desc.byte_len() as usize];
    let rect = DamageRect::new(0, 0, width, height).unwrap();
    convert(src_desc, rgba, rect, dst_desc, &mut xrgb, 0, 0).unwrap();
    PixelDigest::of(dst_desc, &xrgb)
        .expect("compute xrgb8888 PixelDigest")
        .sha256()
}

/// Pure-state reference Xrgb8888 SHA-256 of the reserved top strip (`0..bar_h`).
fn reference_strip_sha256(width: u32, bar_h: u32, policy: RefPolicy) -> [u8; 32] {
    let strip_rgba = render_reference_strip_rgba(width, bar_h, policy);
    frame_xrgb_sha256(width, bar_h, &strip_rgba)
}

/// Pure-state reference Xrgb8888 SHA-256 of the full frame when only the
/// server-owned reserved strip (`0..bar_h`) is composited over an empty
/// opaque-black client region (`bar_h..height`, zero client views).
fn reference_trusted_only_frame_sha256(
    width: u32,
    height: u32,
    bar_h: u32,
    policy: RefPolicy,
) -> [u8; 32] {
    let strip_rgba = render_reference_strip_rgba(width, bar_h, policy);
    let mut full_rgba = vec![0_u8; (width as usize) * (height as usize) * 4];
    for pixel in full_rgba.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    full_rgba[..strip_rgba.len()].copy_from_slice(&strip_rgba);
    frame_xrgb_sha256(width, height, &full_rgba)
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
    live_connections: u32,
    buffer_memory_count: u32,
    focus_gen: u64,
    shell_reconnects: u32,
    shell_bar_y: u32,
    calc_epochs: BTreeMap<String, u64>,
    calc_reconnects: BTreeMap<String, u32>,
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

fn execute_script(script_text: &str) -> ScriptRun {
    let mut width = 0_u32;
    let mut height = 0_u32;
    let mut bar_h = 0_u32;
    let mut ping_interval = 0_u64;
    let mut server: Option<Arc<Mutex<ServerProcess>>> = None;
    let mut sock_path = String::new();
    let mut shell_path = String::new();
    let mut shell: Option<ShellClient<HostClientTransport>> = None;
    let mut shell_connected = false;
    let mut calcs_connected = false;
    let mut calcs: Vec<(String, CalcClient)> = Vec::new();
    let mut time_ns = 0_u64;
    let shell_clock_ns = Arc::new(AtomicU64::new(0));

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
                ping_interval = parse_kv_u64(tokens[4], "shell_ping_interval_ns");
                let proc = ServerProcess::spawn_v2_with_trusted_bar(w, h, 1, bar_h, ping_interval);
                sock_path = proc.sock_path.clone();
                shell_path = proc.shell_path.clone();
                server = Some(Arc::new(Mutex::new(proc)));
            }
            "connect_shell" => {
                let bar_y = parse_kv_u64(tokens[1], "bar_y") as u32;
                let srv = server.as_ref().expect("server spawned");
                shell = Some(connect_shell_at(srv, &shell_path, bar_y));
                shell_connected = true;
            }
            "policy" => {
                let srv = server.as_ref().expect("server spawned");
                match tokens[1] {
                    "normal" => srv.lock().unwrap().set_policy(true),
                    "disconnect" => srv.lock().unwrap().set_policy(false),
                    other => panic!("unknown policy command {other:?}"),
                }
                if shell_connected || calcs_connected {
                    let sh = if shell_connected {
                        shell.as_mut()
                    } else {
                        None
                    };
                    let mut refs: Vec<&mut CalcClient> = if calcs_connected {
                        calcs.iter_mut().map(|(_, c)| c).collect()
                    } else {
                        Vec::new()
                    };
                    drive_quiescent(srv, sh, &mut refs, 0);
                }
            }
            "launch_calc" => {
                let name = tokens[1].to_owned();
                let srv = server.as_ref().expect("server spawned");
                if shell_connected && let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(srv, sh);
                }
                let calc = CalcClient::connect_reconnectable(srv, &sock_path, Vec::new());
                calcs.push((name, calc));
                calcs_connected = true;
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
            }
            "launch_calc_gated" => {
                let name = tokens[1].to_owned();
                let plan_line = tokens[2].replace("\\t", "\t");
                let srv = server.as_ref().expect("server spawned");
                if shell_connected && let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(srv, sh);
                }
                let calc = CalcClient::connect_reconnectable(
                    srv,
                    &sock_path,
                    vec![gated_plan(&plan_line)],
                );
                calcs.push((name, calc));
                calcs_connected = true;
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
            }
            "type" | "type_exec" => {
                let execute = tokens[0] == "type_exec";
                let _target = tokens[1];
                let expr = tokens[2];
                let srv = server.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                time_ns =
                    type_expression(srv, shell.as_mut(), &mut refs, 0, time_ns, expr, execute);
            }
            "kill_and_respawn" => {
                let next_epoch = parse_kv_u64(tokens[1], "epoch");
                let srv = server.as_ref().expect("server spawned");
                {
                    let mut guard = srv.lock().unwrap();
                    guard.respawn_v2_with_trusted_bar(
                        width,
                        height,
                        next_epoch,
                        bar_h,
                        ping_interval,
                    );
                    // Composite the initial fail-closed trusted strip strictly before any client
                    // connects or commits.
                    let _ = guard.step_now();
                    let query = guard.query_session(0);
                    assert_eq!(
                        query.live_connections, 0,
                        "respawned server must have 0 connections before reconnect"
                    );
                    assert_eq!(
                        query.buffer_memory_count, 0,
                        "respawned server must have 0 client buffers before reconnect"
                    );
                }
                shell_connected = false;
                calcs_connected = false;
            }
            "reconnect_shell" => {
                let srv = server.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell existed before kill");
                let old_bar_y = sh.bar_y();
                let old_next_id = sh.session().next_id();
                let srv_clone = Arc::clone(srv);
                let path = shell_path.clone();
                let clk_now = Arc::clone(&shell_clock_ns);
                let clk_wait = Arc::clone(&shell_clock_ns);
                let new_epoch = sh
                    .reconnect(
                        move || Ok::<_, TransportError>(connect_sync_transport(&path, &srv_clone)),
                        move || MonoTime::from_nanos(clk_now.load(Ordering::Relaxed)),
                        move |ns| {
                            clk_wait.fetch_add(ns, Ordering::Relaxed);
                        },
                        None,
                    )
                    .expect("shell reconnect after server respawn");
                assert!(new_epoch.get() >= 2);
                assert_eq!(sh.bar_y(), old_bar_y);
                assert!(sh.manager().get() >= old_next_id);
                assert_eq!(sh.live_buffer_count(), 2);
                drive_shell_commit_released(srv, sh);
                shell_connected = true;
            }
            "reconnect_calcs" => {
                let srv = server.as_ref().expect("server spawned");
                for (_name, calc) in &mut calcs {
                    calc.reconnect_and_rebuild();
                    if shell_connected && let Some(sh) = shell.as_mut() {
                        let _ = srv.lock().unwrap().step_now();
                        let _ = sh
                            .poll_events()
                            .expect("shell poll_events after calc rebuild");
                    }
                }
                calcs_connected = true;
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
                if shell_connected && let Some(sh) = shell.as_mut() {
                    sync_shell_and_commit(srv, sh);
                }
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
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, Some(sh), &mut refs, 0);
                sync_shell_and_commit(srv, sh);
            }
            "release_gates" => {
                let srv = server.as_ref().expect("server spawned");
                for (_, calc) in &mut calcs {
                    calc.release_gate(0, Gate::Between(0));
                }
                let mut refs: Vec<&mut CalcClient> = calcs.iter_mut().map(|(_, c)| c).collect();
                drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
            }
            "checkpoint" => {
                let label = tokens[1].to_owned();
                let srv = server.as_ref().expect("server spawned");
                let (frame, strip, query) = {
                    let mut guard = srv.lock().unwrap();
                    let f = guard.read_back(0, 0).expect("full frame scanout");
                    let s = guard
                        .read_back_strip(0, 0, bar_h)
                        .expect("reserved strip scanout");
                    let q = guard.query_session(0);
                    (f, s, q)
                };
                assert_eq!((frame.width, frame.height), (width, height));
                assert_eq!((strip.width, strip.height), (width, bar_h));

                record_lines.push(format!("checkpoint {label}"));
                record_lines.push(format!(
                    "server live_connections={} buffer_memory_count={}",
                    query.live_connections, query.buffer_memory_count
                ));
                let (focus_gen, shell_reconnects, shell_bar_y) =
                    if shell_connected && let Some(sh) = shell.as_ref() {
                        record_lines.push(format!(
                            "shell reconnects={} bar_y={}",
                            sh.reconnect_count(),
                            sh.bar_y()
                        ));
                        for line in sh.record() {
                            record_lines.push(format!("shell {line}"));
                        }
                        (sh.state().focus_gen(), sh.reconnect_count(), sh.bar_y())
                    } else {
                        record_lines.push("shell disconnected".to_owned());
                        shell
                            .as_ref()
                            .map_or((0, 0, 0), |sh| (0, sh.reconnect_count(), sh.bar_y()))
                    };

                let mut calc_epochs = BTreeMap::new();
                let mut calc_reconnects = BTreeMap::new();
                let mut calc_inputs = BTreeMap::new();
                let mut calc_results = BTreeMap::new();
                let mut calc_cancelled = BTreeMap::new();
                let mut calc_unfinished = BTreeMap::new();
                let mut calc_finished = BTreeMap::new();

                for (name, calc) in &calcs {
                    let epoch = calc.backend.current_epoch().get();
                    let reconnects = calc.backend.reconnect_count();
                    let input = calc.input_line_record();
                    let result = calc.result_record();
                    let cancelled = calc.was_cancelled(0);
                    let unfinished = calc.shell.port().unfinished();
                    let finished = calc.finished_reports();
                    record_lines.push(format!(
                        "calc {name} epoch={epoch} reconnects={reconnects} {input} | {result} | unfinished={unfinished} cancelled={cancelled}"
                    ));
                    calc_epochs.insert(name.clone(), epoch);
                    calc_reconnects.insert(name.clone(), reconnects);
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
                        live_connections: query.live_connections,
                        buffer_memory_count: query.buffer_memory_count,
                        focus_gen,
                        shell_reconnects,
                        shell_bar_y,
                        calc_epochs,
                        calc_reconnects,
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
fn reconnect_calc_shell_recovery_and_trusted_bar_first_are_reproducible() {
    let script = fs::read_to_string(script_dir().join("reconnect-calc-shell-recovery.script"))
        .expect("read reconnect-calc-shell-recovery.script");

    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(
        run1, run2,
        "two independent server lineages must produce byte-identical records and pixel digests"
    );

    let ref_unknown_strip = reference_strip_sha256(480, 24, RefPolicy::Unknown);
    let ref_normal_strip = reference_strip_sha256(480, 24, RefPolicy::Normal);
    let ref_unknown_frame = reference_trusted_only_frame_sha256(480, 200, 24, RefPolicy::Unknown);
    let ref_normal_frame = reference_trusted_only_frame_sha256(480, 200, 24, RefPolicy::Normal);

    let cp_pre = &run1.checkpoints["pre_kill_epoch1"];
    let cp_unk = &run1.checkpoints["trusted_unknown_before_clients_epoch2"];
    let cp_norm = &run1.checkpoints["trusted_normal_before_clients_epoch2"];
    let cp_post = &run1.checkpoints["post_reconnect_epoch2"];
    let cp_resume = &run1.checkpoints["after_resume_epoch2"];

    // Trusted bar restores before any client connects or commits (Unknown -> Normal).
    assert_eq!(cp_unk.live_connections, 0);
    assert_eq!(cp_unk.buffer_memory_count, 0);
    assert_eq!(
        cp_unk.strip.sha256,
        ref_unknown_strip,
        "respawned strip must fail closed to StatusUnknown ({})",
        hex_digest(ref_unknown_strip)
    );
    assert_eq!(
        cp_unk.frame.sha256,
        ref_unknown_frame,
        "client region below y=24 must have 0 client pixels before reconnect ({})",
        hex_digest(ref_unknown_frame)
    );

    assert_eq!(cp_norm.live_connections, 0);
    assert_eq!(cp_norm.buffer_memory_count, 0);
    assert_eq!(
        cp_norm.strip.sha256,
        ref_normal_strip,
        "restored policy strip must match StatusNormal before any client connects ({})",
        hex_digest(ref_normal_strip)
    );
    assert_eq!(
        cp_norm.frame.sha256,
        ref_normal_frame,
        "client region below y=24 must remain empty before reconnect ({})",
        hex_digest(ref_normal_frame)
    );
    assert_ne!(cp_norm.frame.sha256, cp_pre.frame.sha256);

    // Post-reconnect full frame matches pre-kill frame byte-for-byte.
    assert_eq!(cp_post.strip.sha256, ref_normal_strip);
    assert_eq!(
        cp_post.frame.sha256, cp_pre.frame.sha256,
        "rebuilt shell + calculator frame after SIGKILL must match pre-kill pixels byte-for-byte"
    );
    assert_eq!(cp_post.shell_reconnects, 1);
    assert_eq!(cp_post.shell_bar_y, 24);
    assert_eq!(cp_post.calc_epochs["calc-1"], Epoch::new(2).get());
    assert_eq!(cp_post.calc_epochs["calc-2"], Epoch::new(2).get());
    assert_eq!(cp_post.calc_reconnects["calc-1"], 1);
    assert_eq!(cp_post.calc_reconnects["calc-2"], 1);
    assert_eq!(cp_post.calc_inputs["calc-1"], "input 1+2 cursor 3");
    assert_eq!(cp_post.calc_inputs["calc-2"], "input 3*4 cursor 3");

    // Post-reconnect switching and keyboard input continue working on epoch 2.
    assert_eq!(cp_resume.strip.sha256, ref_normal_strip);
    assert_eq!(cp_resume.calc_inputs["calc-1"], "input 1+2+5 cursor 5");
    assert_eq!(cp_resume.calc_inputs["calc-2"], "input 3*4 cursor 3");
    assert_ne!(cp_resume.frame.sha256, cp_post.frame.sha256);
    assert!(cp_resume.focus_gen > cp_post.focus_gen);

    let expected_record =
        fs::read_to_string(data_dir().join("reconnect-calc-shell-recovery.record"))
            .expect("read reconnect-calc-shell-recovery.record");
    let expected_pixels =
        fs::read_to_string(data_dir().join("reconnect-calc-shell-recovery.pixels"))
            .expect("read reconnect-calc-shell-recovery.pixels");
    if run1.record_text != expected_record || run1.pixels_text != expected_pixels {
        panic!(
            "reconnect-calc-shell-recovery fixture mismatch\n=== ACTUAL RECORD ===\n{}\n=== ACTUAL PIXELS ===\n{}",
            run1.record_text, run1.pixels_text
        );
    }
}

#[test]
fn reconnect_mid_job_and_multi_kill_is_reproducible() {
    let script = fs::read_to_string(script_dir().join("reconnect-mid-job-and-multi-kill.script"))
        .expect("read reconnect-mid-job-and-multi-kill.script");

    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(
        run1, run2,
        "two independent server lineages must produce byte-identical records and pixel digests"
    );

    let ref_unknown_strip = reference_strip_sha256(480, 24, RefPolicy::Unknown);
    let ref_normal_strip = reference_strip_sha256(480, 24, RefPolicy::Normal);
    let ref_unknown_frame = reference_trusted_only_frame_sha256(480, 200, 24, RefPolicy::Unknown);

    let cp_mid = &run1.checkpoints["mid_job_epoch1"];
    let cp_tr2 = &run1.checkpoints["trusted_before_clients_epoch2"];
    let cp_k1 = &run1.checkpoints["post_kill1_job_running_epoch2"];
    let cp_done = &run1.checkpoints["job_done_epoch2"];
    let cp_tr3 = &run1.checkpoints["trusted_before_clients_epoch3"];
    let cp_k2 = &run1.checkpoints["post_kill2_epoch3"];

    assert_eq!(cp_mid.calc_unfinished["calc-1"], 1);
    assert!(!cp_mid.calc_cancelled["calc-1"]);

    // First kill (epoch 1 -> 2): trusted strip restores with 0 clients first, then
    // calculator reconnects with the in-flight job still active.
    assert_eq!(cp_tr2.live_connections, 0);
    assert_eq!(cp_tr2.buffer_memory_count, 0);
    assert_eq!(cp_tr2.strip.sha256, ref_unknown_strip);
    assert_eq!(cp_tr2.frame.sha256, ref_unknown_frame);

    assert_eq!(cp_k1.strip.sha256, ref_normal_strip);
    assert_eq!(cp_k1.frame.sha256, cp_mid.frame.sha256);
    assert_eq!(cp_k1.calc_epochs["calc-1"], Epoch::new(2).get());
    assert_eq!(cp_k1.calc_reconnects["calc-1"], 1);
    assert_eq!(cp_k1.shell_reconnects, 1);
    assert_eq!(cp_k1.calc_unfinished["calc-1"], 1);
    assert!(!cp_k1.calc_cancelled["calc-1"]);
    assert_eq!(cp_k1.calc_inputs["calc-1"], "input 1+2 cursor 3");

    // Gated job finishes cleanly on epoch 2 (1 request report, no stop reason).
    assert_eq!(cp_done.calc_unfinished["calc-1"], 0);
    assert_eq!(cp_done.calc_finished["calc-1"], vec![(1, None)]);
    assert_eq!(
        cp_done.calc_results["calc-1"],
        "result value (source 3, settings 0): 3"
    );
    assert_ne!(cp_done.frame.sha256, cp_k1.frame.sha256);

    // Second kill (epoch 2 -> 3): trusted strip restores first, then rebuilt full
    // frame matches pre-second-kill frame byte-for-byte.
    assert_eq!(cp_tr3.live_connections, 0);
    assert_eq!(cp_tr3.buffer_memory_count, 0);
    assert_eq!(cp_tr3.strip.sha256, ref_unknown_strip);
    assert_eq!(cp_tr3.frame.sha256, ref_unknown_frame);

    assert_eq!(cp_k2.strip.sha256, ref_normal_strip);
    assert_eq!(
        cp_k2.frame.sha256, cp_done.frame.sha256,
        "epoch 3 rebuilt full frame must match pre-second-kill frame byte-for-byte"
    );
    assert_eq!(cp_k2.calc_epochs["calc-1"], Epoch::new(3).get());
    assert_eq!(cp_k2.calc_reconnects["calc-1"], 2);
    assert_eq!(cp_k2.shell_reconnects, 2);
    assert_eq!(
        cp_k2.calc_results["calc-1"],
        "result value (source 3, settings 0): 3"
    );

    let expected_record =
        fs::read_to_string(data_dir().join("reconnect-mid-job-and-multi-kill.record"))
            .expect("read reconnect-mid-job-and-multi-kill.record");
    let expected_pixels =
        fs::read_to_string(data_dir().join("reconnect-mid-job-and-multi-kill.pixels"))
            .expect("read reconnect-mid-job-and-multi-kill.pixels");
    if run1.record_text != expected_record || run1.pixels_text != expected_pixels {
        panic!(
            "reconnect-mid-job-and-multi-kill fixture mismatch\n=== ACTUAL RECORD ===\n{}\n=== ACTUAL PIXELS ===\n{}",
            run1.record_text, run1.pixels_text
        );
    }
}
