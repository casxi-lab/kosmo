//! Cross-process scripted end-to-end tests over `kosmo-server-headless` for
//! Calculator and Shell command palettes, in-application appearance switching
//! (`ContrastMode::HighContrast` and `FontTier` scaling through `Double` 200%),
//! and server-side shell overlay keyboard focus routing and isolation.
//!
//! Each script executes in two fresh independent `kosmo-server-headless`
//! processes and verifies byte-for-byte reproducibility against committed
//! `.record` and `.pixels` fixtures alongside zero-overflow layout assertions,
//! AccessKit role checks, and real socket isolation checks.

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

use kosmo_sdk::kosmo_client::{
    DamageRectList, HostClientTransport, ObjectId, RawDamageRect, ShellLayer, ShellSurfaceRole,
};
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_platform::{Capabilities, PixelSize, PlatformError, SurfaceId, SurfacePort};
use kosmo_sdk::kosmo_types::{BufferDesc, DamageRect, PixelFormat};
use kosmo_sdk::kosmo_ui::{ContrastMode, FontTier, KeyMapProfile, MENU_NEXT, MENU_OPEN_SUBMENU};
use kosmo_shell::{ShellClient, ShellDialogStep, ShellPaletteStep};

use shell_support::{
    CalcClient, HID_KEY_DOWN, HID_KEY_ENTER, HID_KEY_ESC, HID_KEY_LEFT_CTRL, HID_KEY_UP,
    ServerPixels, ServerProcess, connect_shell_at, drive_quiescent, inject_key_chord,
    sync_shell_and_commit, type_expression,
};

const HID_KEY_A: u16 = 0x0004;
const HID_KEY_B: u16 = 0x0005;
const HID_KEY_D: u16 = 0x0007;
const HID_KEY_E: u16 = 0x0008;
const HID_KEY_F: u16 = 0x0009;
const HID_KEY_G: u16 = 0x000A;
const HID_KEY_H: u16 = 0x000B;
const HID_KEY_I: u16 = 0x000C;
const HID_KEY_M: u16 = 0x0010;
const HID_KEY_N: u16 = 0x0011;
const HID_KEY_O: u16 = 0x0012;
const HID_KEY_P: u16 = 0x0013;
const HID_KEY_R: u16 = 0x0015;
const HID_KEY_T: u16 = 0x0017;
const HID_KEY_U: u16 = 0x0018;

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

fn parse_dim(spec: &str) -> (u32, u32) {
    let (w, h) = spec
        .split_once('x')
        .unwrap_or_else(|| panic!("invalid WxH dimension {spec:?}"));
    (
        w.parse::<u32>().expect("width u32"),
        h.parse::<u32>().expect("height u32"),
    )
}

fn parse_chord(spec: &str) -> (Option<u16>, u16) {
    match spec {
        "ctrl+p" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_P),
        "down" => (None, HID_KEY_DOWN),
        "up" => (None, HID_KEY_UP),
        "enter" => (None, HID_KEY_ENTER),
        "esc" => (None, HID_KEY_ESC),
        "a" => (None, HID_KEY_A),
        "b" => (None, HID_KEY_B),
        "d" => (None, HID_KEY_D),
        "e" => (None, HID_KEY_E),
        "f" => (None, HID_KEY_F),
        "g" => (None, HID_KEY_G),
        "h" => (None, HID_KEY_H),
        "i" => (None, HID_KEY_I),
        "m" => (None, HID_KEY_M),
        "n" => (None, HID_KEY_N),
        "o" => (None, HID_KEY_O),
        "r" => (None, HID_KEY_R),
        "t" => (None, HID_KEY_T),
        "u" => (None, HID_KEY_U),
        other => panic!("unsupported key chord {other:?}"),
    }
}

fn contrast_label(mode: ContrastMode) -> &'static str {
    match mode {
        ContrastMode::Standard => "Standard",
        ContrastMode::HighContrast => "HighContrast",
    }
}

fn tier_label(tier: FontTier) -> &'static str {
    match tier {
        FontTier::Standard => "Standard",
        FontTier::Large => "Large",
        FontTier::ExtraLarge => "ExtraLarge",
        FontTier::Double => "Double",
    }
}

fn calc_summary(calc: &CalcClient) -> String {
    let app = calc.shell.app();
    let mut parts = Vec::new();
    let appearance = app.appearance();
    parts.push(format!(
        "appearance={}/{}",
        contrast_label(appearance.contrast),
        tier_label(appearance.font_tier)
    ));
    if let Some(palette) = app.active_palette() {
        let open = palette.open();
        parts.push(format!("palette=open query={:?}", open.query()));
        if let Some(st) = open.selected_state() {
            parts.push(format!("selected={}", st.label));
        }
        parts.push(format!("matches={}", open.matches().len()));
    } else {
        parts.push("palette=closed".to_owned());
    }
    if let Some(cmd) = app.last_palette_command() {
        parts.push(format!("last_palette_cmd={cmd}"));
    }
    if let Some(dlg) = app.active_dialog() {
        parts.push(format!("dialog=open btn={}", dlg.focused_button()));
    } else {
        parts.push("dialog=closed".to_owned());
    }
    if let Some(outcome) = app.last_dialog_outcome() {
        parts.push(format!("dialog_outcome={outcome}"));
    }
    parts.join(" ")
}

fn shell_overlay_summary(shell: &ShellClient<HostClientTransport>) -> String {
    let mut parts = Vec::new();
    let appearance = shell.state().appearance();
    parts.push(format!(
        "appearance={}/{}",
        contrast_label(appearance.contrast),
        tier_label(appearance.font_tier)
    ));
    if let Some(open) = shell.open_palette() {
        parts.push(format!(
            "shell_palette=open query={:?} server_focused={} keys={}",
            open.query(),
            shell.palette_server_focused(),
            shell.palette_server_keys_received()
        ));
        if let Some(st) = open.selected_state() {
            parts.push(format!("selected={}", st.label));
        }
    } else {
        parts.push("shell_palette=closed".to_owned());
    }
    if let Some(step) = shell.last_palette_step() {
        match step {
            ShellPaletteStep::Updated => parts.push("palette_step=updated".to_owned()),
            ShellPaletteStep::Closed => parts.push("palette_step=closed".to_owned()),
            ShellPaletteStep::Executed { command, .. } => {
                parts.push(format!("palette_step=executed({command})"));
            }
            ShellPaletteStep::Rejected(err) => parts.push(format!("palette_step=rejected({err})")),
        }
    }
    if let Some(btn) = shell.dialog_focused_button() {
        parts.push(format!(
            "shell_dialog=open btn={btn} server_focused={}",
            shell.dialog_server_focused()
        ));
    } else {
        parts.push("shell_dialog=closed".to_owned());
    }
    if let Some(step) = shell.last_dialog_step() {
        match step {
            ShellDialogStep::Active { focused_button } => {
                parts.push(format!("dialog_step=active({focused_button})"));
            }
            ShellDialogStep::Confirmed => parts.push("dialog_step=confirmed".to_owned()),
            ShellDialogStep::Dismissed => parts.push("dialog_step=dismissed".to_owned()),
        }
    }
    if let Some(((x, y), (w, h))) = shell.active_overlay_rect() {
        parts.push(format!("overlay_rect={x},{y},{w}x{h}"));
    }
    parts.join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckpointData {
    frame: ServerPixels,
    strip: Option<ServerPixels>,
    calc_main_overflow: Option<String>,
    calc_palette_overflow: Option<String>,
    shell_status_overflow: bool,
    shell_palette_overflow: bool,
    shell_dialog_overflow: bool,
    shell_overlay_rect: Option<((u32, u32), (u32, u32))>,
    shell_dialog_alert_role: bool,
    shell_palette_roles_ok: bool,
    shell_total_focus_ins: u64,
    shell_total_server_keys: u64,
    shell_focus_gen: u64,
    calc_main_has_focus: bool,
    calc_main_focused_role: Option<Role>,
    calc_keys_received: u64,
    calc_modal_has_focus: bool,
    calc_modal_focus_gen: Option<u64>,
    calc_palette_matches: Vec<String>,
    calc_palette_selected: Option<(usize, String)>,
    shell_status_bar_height: u32,
    shell_palette_selected_disabled: bool,
    shell_output_ids: Vec<u32>,
    calc_caps_changed: u64,
    calc_known_outputs: usize,
    extra_outputs: BTreeMap<u32, (ServerPixels, Option<ServerPixels>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScriptRun {
    record_text: String,
    pixels_text: String,
    checkpoints: BTreeMap<String, CheckpointData>,
    popup_rejection: Option<PlatformError>,
    post_modal_popup_ok: Option<bool>,
}

fn drive_all(
    srv: &Arc<Mutex<ServerProcess>>,
    shell: &mut Option<ShellClient<HostClientTransport>>,
    calcs: &mut BTreeMap<String, CalcClient>,
) {
    let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
    drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
}

fn execute_script(script: &str) -> ScriptRun {
    let mut srv: Option<Arc<Mutex<ServerProcess>>> = None;
    let mut sock_path = String::new();
    let mut shell_path = String::new();
    let mut trusted_bar_h: u32 = 0;
    let mut shell: Option<ShellClient<HostClientTransport>> = None;
    let mut calcs: BTreeMap<String, CalcClient> = BTreeMap::new();
    let mut time_ns: u64 = 1_000_000;
    let mut popup_rejection: Option<PlatformError> = None;
    let mut raw_modal_surface: Option<(String, SurfaceId)> = None;
    let mut track_outputs = false;
    let mut secondary_shell_surfaces: Vec<(ObjectId, ObjectId, ObjectId)> = Vec::new();
    let mut record_text = String::new();
    let mut pixels_text = String::new();
    let mut checkpoints = BTreeMap::new();

    for raw in script.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "output" => {
                let (w, h) = parse_dim(tokens[1]);
                for tok in &tokens[2..] {
                    if let Some(v) = tok.strip_prefix("trusted_bar=") {
                        trusted_bar_h = v.parse::<u32>().expect("trusted_bar u32");
                    }
                }
                let s = ServerProcess::spawn_v2_with_trusted_bar(w, h, 1, trusted_bar_h, 0);
                sock_path = s.sock_path.clone();
                shell_path = s.shell_path.clone();
                srv = Some(Arc::new(Mutex::new(s)));
            }
            "connect_shell" => {
                let mut bar_y = trusted_bar_h;
                for tok in &tokens[1..] {
                    if let Some(v) = tok.strip_prefix("bar_y=") {
                        bar_y = v.parse::<u32>().expect("bar_y u32");
                    }
                }
                let s = srv.as_ref().expect("server spawned");
                shell = Some(connect_shell_at(s, &shell_path, bar_y));
            }
            "launch_calc" => {
                let name = tokens[1].to_owned();
                let s = srv.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(s, sh);
                }
                let client = CalcClient::connect(s, &sock_path, Vec::new());
                calcs.insert(name, client);
                drive_all(s, &mut shell, &mut calcs);
                if let Some(sh) = shell.as_mut() {
                    sync_shell_and_commit(s, sh);
                }
                drive_all(s, &mut shell, &mut calcs);
            }
            "type" => {
                let expr = tokens[2];
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns = type_expression(s, shell.as_mut(), &mut refs, 0, time_ns, expr, false);
                drive_all(s, &mut shell, &mut calcs);
            }
            "pause_ms" => {
                let ms = tokens[1].parse::<u64>().expect("pause_ms u64");
                time_ns = time_ns.saturating_add(ms.saturating_mul(1_000_000));
                let s = srv.as_ref().expect("server spawned");
                s.lock().unwrap().advance_time(time_ns);
                for calc in calcs.values() {
                    calc.set_clock(time_ns);
                }
            }
            "key" => {
                let (modifier, key) = parse_chord(tokens[1]);
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns = inject_key_chord(s, shell.as_mut(), &mut refs, 0, time_ns, modifier, key);
                if let Some((ref name, dlg_surface)) = raw_modal_surface
                    && let Some(calc) = calcs.get_mut(name)
                    && calc.shell.app().pending_dialog_close_request() == Some(dlg_surface)
                {
                    let _ = calc.shell.app_mut().take_dialog_close_request();
                    let _ = calc.backend.destroy_surface(dlg_surface);
                    calc.shell.forget_surface(dlg_surface);
                    raw_modal_surface = None;
                }
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_open_palette" => {
                let x = tokens[1].parse::<u32>().expect("palette x");
                let y = tokens[2].parse::<u32>().expect("palette y");
                let (w, h) = parse_dim(tokens[3]);
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                sh.open_command_palette(KeyMapProfile::Host, (x, y), (w, h), None)
                    .expect("shell open_command_palette");
                drive_all(s, &mut shell, &mut calcs);
            }
            "calc_subscribe_outputs" => {
                let name = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                let calc = calcs.get_mut(name).expect("calc exists");
                calc.subscribe_output_updates()
                    .expect("calc subscribe_output_updates");
                track_outputs = true;
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_place_secondary_on_output" => {
                let out_id = tokens[1].parse::<u32>().expect("output id u32");
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                let bar_y = sh.bar_y();
                let mgr = sh.manager();
                let sec_w = 160_u32;
                let sec_h = 24_u32;
                let desc = BufferDesc::new(sec_w, sec_h, sec_w * 4, PixelFormat::Rgba8Premul)
                    .expect("secondary buffer desc");
                let (surf, ss, buf) = {
                    let sess = sh.session_mut();
                    let surf = sess.create_surface(None).expect("secondary surface");
                    let ss = sess
                        .create_shell_surface(mgr, surf, ShellSurfaceRole::StatusBar, None)
                        .expect("secondary shell surface");
                    let buf = sess.create_buffer(desc, None).expect("secondary buffer");
                    let px = sess
                        .buffer_pixels_mut(buf)
                        .expect("secondary buffer pixels");
                    for chunk in px.as_chunks_mut::<4>().0 {
                        *chunk = [40, 210, 210, 255];
                    }
                    sess.set_shell_surface_placement_v2(
                        ss,
                        ShellLayer::Shell,
                        0,
                        bar_y,
                        sec_w,
                        sec_h,
                        out_id,
                        None,
                    )
                    .expect("place secondary shell surface on target output");
                    let mut dmg = DamageRectList::new();
                    dmg.push(RawDamageRect::new(0, 0, sec_w, sec_h)).unwrap();
                    let _ = sess
                        .commit(surf, buf, dmg)
                        .expect("commit secondary surface");
                    (surf, ss, buf)
                };
                secondary_shell_surfaces.push((ss, surf, buf));
                drive_all(s, &mut shell, &mut calcs);
            }
            "calc_socket_create_popup_expect_rejected" => {
                let name = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                let calc = calcs.get_mut(name).expect("calc exists");
                let err = calc
                    .try_create_popup_on_socket(
                        DamageRect::new(8, 8, 40, 8).unwrap(),
                        PixelSize::new(160, 80).unwrap(),
                    )
                    .expect_err("popup creation while shell overlay holds focus must fail");
                popup_rejection = Some(err);
                drive_all(s, &mut shell, &mut calcs);
            }
            "calc_socket_create_task_modal" => {
                let name = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                let calc = calcs.get_mut(name).expect("calc exists");
                let dlg_surface = calc
                    .create_task_modal_dialog_on_socket(PixelSize::new(320, 120).unwrap())
                    .expect("background task-modal dialog creation must succeed");
                calc.shell.app_mut().open_clear_dialog(dlg_surface);
                calc.shell.runtime_mut().mark_view_dirty();
                raw_modal_surface = Some((name.to_owned(), dlg_surface));
                drive_all(s, &mut shell, &mut calcs);
            }
            "checkpoint" => {
                let label = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                drive_all(s, &mut shell, &mut calcs);
                let frame = s
                    .lock()
                    .unwrap()
                    .read_back(0, 0)
                    .expect("server read_back frame");
                let strip = if trusted_bar_h > 0 {
                    Some(
                        s.lock()
                            .unwrap()
                            .read_back_strip(0, 0, trusted_bar_h)
                            .expect("server read_back_strip"),
                    )
                } else {
                    None
                };

                let _ = writeln!(&mut record_text, "checkpoint {label}");
                if let Some(sh) = shell.as_ref() {
                    for rline in sh.record() {
                        let _ = writeln!(&mut record_text, "shell {rline}");
                    }
                    let _ = writeln!(&mut record_text, "shell {}", shell_overlay_summary(sh));
                    if track_outputs {
                        let out_desc: Vec<String> = sh
                            .state()
                            .outputs()
                            .values()
                            .map(|o| {
                                format!(
                                    "{}:({},{},{}x{})",
                                    o.output_id, o.x, o.y, o.logical_width, o.logical_height
                                )
                            })
                            .collect();
                        let _ = writeln!(
                            &mut record_text,
                            "shell outputs {} [{}]",
                            sh.state().output_count(),
                            out_desc.join(" ")
                        );
                    }
                }

                let mut calc_main_overflow = None;
                let mut calc_palette_overflow = None;
                let mut calc_main_has_focus = false;
                let mut calc_main_focused_role = None;
                let mut calc_keys_received = 0_u64;
                let mut calc_modal_has_focus = false;
                let mut calc_modal_focus_gen = None;
                let mut calc_palette_matches = Vec::new();
                let mut calc_palette_selected = None;
                let mut calc_caps_changed = 0_u64;
                let mut calc_known_outputs = 0_usize;

                for (name, calc) in &calcs {
                    let _ = writeln!(
                        &mut record_text,
                        "calc {name} {} | {} | {} | {}",
                        calc.operation_record(),
                        calc.input_line_record(),
                        calc.result_record(),
                        calc_summary(calc),
                    );
                    if track_outputs {
                        let cap_out = calc.backend.caps().output();
                        let _ = writeln!(
                            &mut record_text,
                            "calc {name} caps_changed={} known_outputs={} caps={}x{}",
                            calc.backend.caps_changed_delivered(),
                            calc.backend.known_output_count(),
                            cap_out.width(),
                            cap_out.height(),
                        );
                        calc_caps_changed = calc.backend.caps_changed_delivered();
                        calc_known_outputs = calc.backend.known_output_count();
                    }
                    if let Some(detail) = calc.layout_overflow_detail(calc.surface) {
                        calc_main_overflow = Some(detail);
                    }
                    if let Some(pal_id) = calc.palette_surface()
                        && let Some(detail) = calc.layout_overflow_detail(pal_id)
                    {
                        calc_palette_overflow = Some(detail);
                    }
                    if let Some((_, holds)) = calc.shell.runtime().effective_gen(calc.surface)
                        && holds
                    {
                        calc_main_has_focus = true;
                    }
                    calc_main_focused_role = calc.main_focused_a11y_role();
                    calc_keys_received = calc_keys_received.saturating_add(calc.keys_received());
                    if let Some((ref target_name, dlg_surface)) = raw_modal_surface
                        && target_name == name
                        && let Some((stamp, holds)) = calc.shell.runtime().focus(dlg_surface)
                    {
                        calc_modal_has_focus = holds;
                        calc_modal_focus_gen = Some(stamp.generation.get());
                    }
                    if let Some(pal) = calc.shell.app().active_palette() {
                        calc_palette_matches = pal
                            .open()
                            .matches()
                            .iter()
                            .map(|m| m.state.label.clone())
                            .collect();
                        calc_palette_selected = pal
                            .open()
                            .selected_index()
                            .zip(pal.open().selected_state().map(|s| s.label.clone()));
                    }
                }

                let shell_status_overflow = shell
                    .as_ref()
                    .is_some_and(ShellClient::last_status_overflow);
                let shell_palette_overflow = shell
                    .as_ref()
                    .is_some_and(ShellClient::palette_layout_overflow);
                let shell_dialog_overflow = shell
                    .as_ref()
                    .is_some_and(ShellClient::dialog_layout_overflow);
                let shell_overlay_rect = shell.as_ref().and_then(ShellClient::active_overlay_rect);
                let shell_dialog_alert_role = shell
                    .as_ref()
                    .and_then(|sh| sh.dialog_accessibility())
                    .is_some_and(|upd| {
                        upd.nodes.iter().any(|(_, node)| {
                            node.role() == Role::AlertDialog
                                && node.is_modal()
                                && node.role_description() == Some("system dialog")
                        })
                    });
                let shell_palette_roles_ok = shell
                    .as_ref()
                    .and_then(|sh| sh.palette_accessibility())
                    .is_some_and(|upd| {
                        let has_dialog = upd
                            .nodes
                            .iter()
                            .any(|(_, n)| n.role() == Role::Dialog && n.is_modal());
                        let has_input = upd.nodes.iter().any(|(_, n)| n.role() == Role::TextInput);
                        let has_listbox = upd.nodes.iter().any(|(_, n)| n.role() == Role::ListBox);
                        has_dialog && has_input && has_listbox
                    });
                let shell_total_focus_ins = shell
                    .as_ref()
                    .map_or(0, ShellClient::total_overlay_focus_ins);
                let shell_total_server_keys = shell
                    .as_ref()
                    .map_or(0, ShellClient::total_overlay_server_keys);
                let shell_focus_gen = shell.as_ref().map_or(0, |sh| sh.state().focus_gen());
                let shell_status_bar_height =
                    shell.as_ref().map_or(0, |sh| sh.state().surface_height());
                let shell_palette_selected_disabled = shell
                    .as_ref()
                    .and_then(|sh| sh.open_palette())
                    .and_then(|p| p.selected_state())
                    .is_some_and(|st| !st.enabled);
                let shell_output_ids: Vec<u32> = shell
                    .as_ref()
                    .map(|sh| sh.state().outputs().keys().copied().collect())
                    .unwrap_or_default();
                let mut extra_outputs = BTreeMap::new();

                let _ = writeln!(
                    &mut pixels_text,
                    "checkpoint {label} frame {}x{} stride={} xrgb8888 sha256={}",
                    frame.width,
                    frame.height,
                    frame.stride,
                    frame.hex()
                );
                if let Some(st) = strip {
                    let _ = writeln!(
                        &mut pixels_text,
                        "checkpoint {label} strip {}x{} stride={} xrgb8888 sha256={}",
                        st.width,
                        st.height,
                        st.stride,
                        st.hex()
                    );
                }
                if track_outputs {
                    for &out_id in &shell_output_ids {
                        if out_id == 0 {
                            continue;
                        }
                        let out_frame = s
                            .lock()
                            .unwrap()
                            .read_back(0, out_id)
                            .unwrap_or_else(|| panic!("server read_back for output {out_id}"));
                        let out_strip = if trusted_bar_h > 0 {
                            Some(
                                s.lock()
                                    .unwrap()
                                    .read_back_strip(0, out_id, trusted_bar_h)
                                    .unwrap_or_else(|| {
                                        panic!("server read_back_strip for output {out_id}")
                                    }),
                            )
                        } else {
                            None
                        };
                        let _ = writeln!(
                            &mut pixels_text,
                            "checkpoint {label} output={out_id} frame {}x{} stride={} {} sha256={}",
                            out_frame.width,
                            out_frame.height,
                            out_frame.stride,
                            out_frame.format_label(),
                            out_frame.digest_hex()
                        );
                        if let Some(ost) = out_strip {
                            let _ = writeln!(
                                &mut pixels_text,
                                "checkpoint {label} output={out_id} strip {}x{} stride={} {} sha256={}",
                                ost.width,
                                ost.height,
                                ost.stride,
                                ost.format_label(),
                                ost.digest_hex()
                            );
                        }
                        extra_outputs.insert(out_id, (out_frame, out_strip));
                    }
                }

                checkpoints.insert(
                    label.to_owned(),
                    CheckpointData {
                        frame,
                        strip,
                        calc_main_overflow,
                        calc_palette_overflow,
                        shell_status_overflow,
                        shell_palette_overflow,
                        shell_dialog_overflow,
                        shell_overlay_rect,
                        shell_dialog_alert_role,
                        shell_palette_roles_ok,
                        shell_total_focus_ins,
                        shell_total_server_keys,
                        shell_focus_gen,
                        calc_main_has_focus,
                        calc_main_focused_role,
                        calc_keys_received,
                        calc_modal_has_focus,
                        calc_modal_focus_gen,
                        calc_palette_matches,
                        calc_palette_selected,
                        shell_status_bar_height,
                        shell_palette_selected_disabled,
                        shell_output_ids,
                        calc_caps_changed,
                        calc_known_outputs,
                        extra_outputs,
                    },
                );
            }
            other => panic!("unknown script instruction {other:?}"),
        }
    }

    let mut post_modal_popup_ok = None;
    if popup_rejection.is_some()
        && let Some(calc) = calcs.values_mut().next()
    {
        let anchor = DamageRect::new(8, 8, 40, 8).unwrap();
        let size = PixelSize::new(160, 80).unwrap();
        match calc.try_create_popup_on_socket(anchor, size) {
            Ok(pop_id) => {
                post_modal_popup_ok = Some(true);
                let _ = calc.backend.destroy_surface(pop_id);
            }
            Err(_) => {
                post_modal_popup_ok = Some(false);
            }
        }
    }

    if let Some((ref name, dlg_surface)) = raw_modal_surface
        && let Some(calc) = calcs.get_mut(name)
        && calc.shell.app().active_dialog().is_some()
    {
        calc.shell.app_mut().close_dialog();
        let _ = dlg_surface;
    }
    if let Some(mut sh) = shell.take() {
        for (ss, surf, buf) in secondary_shell_surfaces {
            let _ = sh.session_mut().destroy_shell_surface(ss);
            let _ = sh.session_mut().destroy_surface(surf);
            if !sh.session().is_buffer_busy(buf) {
                let _ = sh.session_mut().destroy_buffer(buf);
            }
        }
        sh.close_command_palette();
        sh.close_context_menu();
        sh.close_system_dialog();
        drop(sh);
    }
    for calc in calcs.values_mut() {
        calc.shutdown_cleanly();
    }
    if let Some(s) = srv {
        assert!(s.lock().unwrap().stop().success());
    }

    ScriptRun {
        record_text,
        pixels_text,
        checkpoints,
        popup_rejection,
        post_modal_popup_ok,
    }
}

fn verify_fixture(stem: &str, run1: &ScriptRun) {
    let expected_record = fs::read_to_string(data_dir().join(format!("{stem}.record")))
        .unwrap_or_else(|e| panic!("read {stem}.record: {e}"));
    let expected_pixels = fs::read_to_string(data_dir().join(format!("{stem}.pixels")))
        .unwrap_or_else(|e| panic!("read {stem}.pixels: {e}"));
    if run1.record_text != expected_record || run1.pixels_text != expected_pixels {
        panic!(
            "fixture mismatch for {stem}\n=== ACTUAL RECORD ===\n{}\n=== ACTUAL PIXELS ===\n{}",
            run1.record_text, run1.pixels_text
        );
    }
}

const ALL_SCRIPTS: [&str; 8] = [
    "calc-palette-query-exec",
    "calc-palette-high-contrast",
    "calc-palette-font-tier",
    "shell-palette-server-focus",
    "shell-palette-appearance",
    "shell-overlay-focus-isolation",
    "shell-palette-add-remove-output",
    "shell-palette-output-limit-and-migration",
];

#[test]
#[ignore = "writes canonical command palette and appearance VM fixtures under tests/data/"]
fn write_palette_vm_fixtures() {
    for stem in ALL_SCRIPTS {
        let script = fs::read_to_string(script_dir().join(format!("{stem}.script"))).unwrap();
        let run1 = execute_script(&script);
        let run2 = execute_script(&script);
        assert_eq!(run1, run2, "two independent runs of {stem} must match");
        fs::write(data_dir().join(format!("{stem}.record")), &run1.record_text).unwrap();
        fs::write(data_dir().join(format!("{stem}.pixels")), &run1.pixels_text).unwrap();
    }
}

#[test]
fn calc_palette_query_exec_filters_executes_undo_and_returns_focus() {
    let script = fs::read_to_string(script_dir().join("calc-palette-query-exec.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_query = &run1.checkpoints["palette_query_u"];
    let cp_down1 = &run1.checkpoints["palette_down_1"];
    let cp_down2 = &run1.checkpoints["palette_down_2"];
    let cp_undo = &run1.checkpoints["palette_selected_undo"];
    let cp_done = &run1.checkpoints["after_exec_and_return"];
    assert!(cp_query.calc_main_overflow.is_none() && cp_query.calc_palette_overflow.is_none());
    assert_eq!(
        cp_query.calc_palette_selected,
        Some((0, "Undo Edit".to_owned())),
        "initial query 'u' match must select Undo at index 0"
    );
    assert_eq!(
        cp_down1.calc_palette_selected,
        Some((1, "Scroll Result Up".to_owned())),
        "first Down must advance selection away from Undo to index 1 (Scroll Result Up)"
    );
    assert_eq!(
        cp_down2.calc_palette_selected,
        Some((2, "Scroll Result Page Up".to_owned())),
        "second Down must advance selection to index 2 (Scroll Result Page Up)"
    );
    assert_eq!(
        cp_undo.calc_palette_selected,
        Some((0, "Undo Edit".to_owned())),
        "the last Down must wrap back to index 0 (Undo)"
    );
    assert_ne!(
        cp_query.frame.sha256, cp_down1.frame.sha256,
        "moving highlight from Undo to Evaluate must visibly update pixels"
    );
    assert!(
        cp_query
            .calc_palette_matches
            .iter()
            .filter(|l| l.as_str() == "Evaluate")
            .count()
            == 2,
        "query 'u' must match both Evaluate entries, got {:?}",
        cp_query.calc_palette_matches
    );
    assert!(
        cp_query
            .calc_palette_matches
            .iter()
            .any(|l| l == "Undo Edit"),
        "query 'u' must match Undo, got {:?}",
        cp_query.calc_palette_matches
    );
    assert_ne!(cp_query.frame.sha256, cp_done.frame.sha256);
    assert!(cp_done.calc_main_has_focus);
    assert_eq!(
        cp_done.calc_main_focused_role,
        Some(Role::TextInput),
        "focus must return specifically to the calculator's Role::TextInput opener"
    );
    assert!(cp_done.calc_main_overflow.is_none());
    assert!(run1.record_text.contains("selected=Undo Edit"));
    assert!(run1.record_text.contains("last_palette_cmd=kosmo.Undo"));
    assert!(run1.record_text.contains("input 1+2+5 cursor 5"));
    assert!(cp_undo.calc_palette_overflow.is_none());
    verify_fixture("calc-palette-query-exec", &run1);
}

#[test]
fn calc_palette_high_contrast_switches_tokens_without_overflow() {
    let script =
        fs::read_to_string(script_dir().join("calc-palette-high-contrast.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_std = &run1.checkpoints["standard_contrast"];
    let cp_pal = &run1.checkpoints["palette_high_contrast_query"];
    let cp_hc = &run1.checkpoints["high_contrast_active"];
    let cp_ret = &run1.checkpoints["after_focus_return"];
    assert_ne!(
        cp_std.frame.sha256, cp_hc.frame.sha256,
        "HighContrast appearance must visibly change Calculator pixels"
    );
    assert!(cp_std.calc_main_overflow.is_none());
    assert!(cp_pal.calc_main_overflow.is_none() && cp_pal.calc_palette_overflow.is_none());
    assert!(cp_hc.calc_main_overflow.is_none());
    assert!(cp_ret.calc_main_overflow.is_none());
    assert!(cp_hc.calc_main_has_focus);
    assert!(cp_ret.calc_main_has_focus);
    assert!(
        run1.record_text
            .contains("appearance=HighContrast/Standard")
    );
    assert!(
        run1.record_text
            .contains("last_palette_cmd=kosmo.ToggleHighContrast")
    );
    assert!(run1.record_text.contains("input 2+3+4 cursor 5"));
    verify_fixture("calc-palette-high-contrast", &run1);
}

#[test]
fn calc_palette_font_tier_scales_through_double_with_zero_overflow() {
    let script = fs::read_to_string(script_dir().join("calc-palette-font-tier.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_std = &run1.checkpoints["tier_standard"];
    let cp_lg = &run1.checkpoints["tier_large"];
    let cp_pal_lg = &run1.checkpoints["palette_at_large"];
    let cp_xl = &run1.checkpoints["tier_extra_large"];
    let cp_dbl = &run1.checkpoints["tier_double"];
    let cp_pal_dbl = &run1.checkpoints["palette_at_double"];
    let cp_ret = &run1.checkpoints["after_double_return"];

    assert_ne!(cp_std.frame.sha256, cp_lg.frame.sha256);
    assert_ne!(cp_lg.frame.sha256, cp_xl.frame.sha256);
    assert_ne!(cp_xl.frame.sha256, cp_dbl.frame.sha256);
    for (name, cp) in [
        ("tier_standard", cp_std),
        ("tier_large", cp_lg),
        ("palette_at_large", cp_pal_lg),
        ("tier_extra_large", cp_xl),
        ("tier_double", cp_dbl),
        ("palette_at_double", cp_pal_dbl),
        ("after_double_return", cp_ret),
    ] {
        assert_eq!(
            cp.calc_main_overflow, None,
            "main surface overflowed at {name}"
        );
        assert_eq!(
            cp.calc_palette_overflow, None,
            "palette popup overflowed at {name}"
        );
    }
    assert!(cp_ret.calc_main_has_focus);
    assert!(run1.record_text.contains("appearance=Standard/Large"));
    assert!(run1.record_text.contains("appearance=Standard/ExtraLarge"));
    assert!(run1.record_text.contains("appearance=Standard/Double"));
    assert!(run1.record_text.contains("input 3*4+1 cursor 5"));
    verify_fixture("calc-palette-font-tier", &run1);
}

#[test]
fn shell_palette_server_focus_routes_keys_hands_off_to_about_and_restores_opener() {
    let script =
        fs::read_to_string(script_dir().join("shell-palette-server-focus.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_base = &run1.checkpoints["baseline_calc_focused"];
    let cp_pal = &run1.checkpoints["shell_palette_focused"];
    let cp_typed = &run1.checkpoints["shell_palette_typed_abo"];
    let cp_about = &run1.checkpoints["about_dialog_server_focused"];
    let cp_ret = &run1.checkpoints["returned_to_calc"];

    assert_eq!(
        cp_pal.shell_overlay_rect,
        Some(((40, 24), (360, 160))),
        "shell command palette must clamp strictly below trusted strip"
    );
    assert!(cp_pal.shell_palette_roles_ok);
    assert!(!cp_pal.shell_palette_overflow && !cp_pal.shell_status_overflow);
    assert_eq!(
        cp_typed.shell_total_server_keys, 6,
        "typing 'a', 'b', 'o' (3 press + 3 release) must deliver exactly 6 server key events to the shell palette"
    );
    assert_eq!(
        cp_about.calc_keys_received, cp_base.calc_keys_received,
        "background calculator must receive 0 server key events while Shell CommandPalette and About dialog hold server focus"
    );
    assert!(cp_about.shell_dialog_alert_role);
    assert!(!cp_about.shell_dialog_overflow);
    assert!(
        cp_about.shell_total_focus_ins >= 2,
        "Shell must receive real server FocusIn for both CommandPalette and About dialog"
    );
    assert!(cp_ret.calc_main_has_focus);
    assert!(
        cp_ret.shell_focus_gen > cp_about.shell_focus_gen,
        "dismissing About dialog must restore focus with a bumped FocusGen"
    );
    for cp in [cp_pal, cp_typed, cp_about, cp_ret] {
        assert_eq!(
            cp_base.strip.unwrap().sha256,
            cp.strip.unwrap().sha256,
            "trusted strip must stay completely unobstructed"
        );
    }
    assert!(
        run1.record_text
            .contains("shell_palette=open query=\"abo\" server_focused=true")
    );
    assert!(run1.record_text.contains("selected=About..."));
    assert!(
        run1.record_text
            .contains("shell_dialog=open btn=0 server_focused=true")
    );
    assert!(run1.record_text.contains("input 1+2+9 cursor 5"));
    verify_fixture("shell-palette-server-focus", &run1);
}

/// Keys change the picture of the shell's palette on the output: the
/// selection that they move, and the query that they type.
#[test]
fn shell_palette_shows_a_moved_selection_and_a_typed_character() {
    let trusted_bar_h = 24_u32;
    let srv = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        480,
        200,
        1,
        trusted_bar_h,
        0,
    )));
    let shell_path = srv.lock().unwrap().shell_path.clone();
    let mut shell = connect_shell_at(&srv, &shell_path, trusted_bar_h);
    sync_shell_and_commit(&srv, &mut shell);
    shell
        .open_command_palette(KeyMapProfile::Host, (40, 0), (360, 160), None)
        .expect("open shell palette");
    drive_quiescent(&srv, Some(&mut shell), &mut [], 0);
    assert!(shell.palette_server_focused());

    let screen = || srv.lock().unwrap().read_back(0, 0).unwrap().sha256;
    let selected = |shell: &ShellClient<HostClientTransport>| {
        shell.open_palette().and_then(|open| open.selected_index())
    };
    // All keys come within one blink of the caret, so it never changes the
    // picture.
    let mut time = 1_000_000;
    let mut press = |shell: &mut ShellClient<HostClientTransport>, key| {
        time = inject_key_chord(&srv, Some(shell), &mut [], 0, time, None, key);
    };

    let (opened, first) = (screen(), selected(&shell));
    press(&mut shell, HID_KEY_DOWN);
    assert_ne!(selected(&shell), first);
    assert_ne!(screen(), opened);
    press(&mut shell, HID_KEY_UP);
    assert_eq!(selected(&shell), first);
    assert_eq!(screen(), opened);

    press(&mut shell, HID_KEY_A);
    assert_eq!(shell.palette_query(), Some("a"));
    assert_ne!(screen(), opened);

    shell.close_command_palette();
    drop(shell);
    assert!(srv.lock().unwrap().stop().success());
}

#[test]
fn shell_palette_appearance_switches_contrast_and_font_tier_without_overflow() {
    let script = fs::read_to_string(script_dir().join("shell-palette-appearance.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_std = &run1.checkpoints["baseline_standard"];
    let cp_hc = &run1.checkpoints["shell_high_contrast"];
    let cp_pal_hc = &run1.checkpoints["palette_in_high_contrast"];
    let cp_hc_lg = &run1.checkpoints["shell_high_contrast_large"];
    let cp_pal_lg = &run1.checkpoints["palette_in_large_tier"];
    let cp_ret = &run1.checkpoints["after_focus_return"];

    assert_ne!(cp_std.frame.sha256, cp_hc.frame.sha256);
    assert_ne!(cp_hc.frame.sha256, cp_hc_lg.frame.sha256);
    assert!(
        cp_pal_lg.shell_palette_roles_ok,
        "shell command palette reopened at Large tier must keep valid AccessKit roles"
    );
    assert!(
        cp_hc_lg.shell_status_bar_height > cp_hc.shell_status_bar_height,
        "CycleFontTier to Large must expand the shell status bar height"
    );
    for (name, cp) in [
        ("baseline_standard", cp_std),
        ("shell_high_contrast", cp_hc),
        ("palette_in_high_contrast", cp_pal_hc),
        ("shell_high_contrast_large", cp_hc_lg),
        ("palette_in_large_tier", cp_pal_lg),
        ("after_focus_return", cp_ret),
    ] {
        assert!(!cp.shell_status_overflow, "status bar overflowed at {name}");
        assert!(
            !cp.shell_palette_overflow,
            "shell palette overflowed at {name}"
        );
        assert_eq!(
            cp_std.strip.unwrap().sha256,
            cp.strip.unwrap().sha256,
            "trusted strip must remain unobstructed at {name}"
        );
    }
    assert!(cp_ret.calc_main_has_focus);
    assert!(
        run1.record_text
            .contains("appearance=HighContrast/Standard")
    );
    assert!(run1.record_text.contains("appearance=HighContrast/Large"));
    assert!(run1.record_text.contains("input 4+5+1 cursor 5"));
    verify_fixture("shell-palette-appearance", &run1);

    // Non-fixture verification of:
    // 1. Real server-routed keyboard navigation & Esc dismissal on Shell context menu.
    // 2. Shell status bar, command palette, About dialog, context menu, and submenu
    //    zero-overflow through FontTier::Double (200%) on both roomy (640x480) and
    //    compact (480x200) outputs (status-bar/app placement reflow is verified by
    //    `d4_shell_extension::status_bar_height_resize_repositions_running_app_views_without_overlap`).
    verify_shell_double_tier_overlays_and_menu_server_keys();
}

fn verify_shell_double_tier_overlays_and_menu_server_keys() {
    // Part 1: Real server-routed Down + Esc keys drive & dismiss Shell context menu
    // without leaking any keys to background calc-1 (480x200 matches calc main_surface).
    let trusted_bar_h = 24_u32;
    let srv = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        480,
        200,
        1,
        trusted_bar_h,
        0,
    )));
    let (sock_path, shell_path) = {
        let s = srv.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };
    let mut shell = connect_shell_at(&srv, &shell_path, trusted_bar_h);
    shell.register_launch("calc-1");
    sync_shell_and_commit(&srv, &mut shell);
    let mut calc1 = CalcClient::connect(&srv, &sock_path, Vec::new());
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);

    let calc_keys_before = calc1.keys_received();
    shell
        .open_context_menu(KeyMapProfile::Host, (20, 24), (240, 140), None)
        .expect("open shell context menu");
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(shell.has_open_menu());
    assert!(shell.menu_server_focused());
    assert!(!shell.menu_layout_overflow());
    let sel_before = shell
        .open_menu()
        .and_then(|m| m.selected_state().map(|s| s.label.clone()));
    let t = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        1_000_000,
        None,
        HID_KEY_DOWN,
    );
    let sel_after_down = shell
        .open_menu()
        .and_then(|m| m.selected_state().map(|s| s.label.clone()));
    assert_ne!(
        sel_after_down, sel_before,
        "server-injected Down key must move selection in the Shell context menu"
    );
    assert!(shell.menu_server_keys_received() >= 2);
    let _ = inject_key_chord(
        &srv,
        Some(&mut shell),
        &mut [&mut calc1],
        0,
        t,
        None,
        HID_KEY_ESC,
    );
    drive_quiescent(&srv, Some(&mut shell), &mut [&mut calc1], 0);
    assert!(
        !shell.has_open_menu(),
        "server-injected Esc key must dismiss the Shell context menu"
    );
    assert_eq!(
        calc1.keys_received(),
        calc_keys_before,
        "keys routed to the Shell context menu must not leak to calc-1"
    );

    shell.close_context_menu();
    drop(shell);
    calc1.shutdown_cleanly();
    assert!(srv.lock().unwrap().stop().success());

    // Part 2: Cycle Shell through Large, ExtraLarge, and Double (200%) on a 640x480
    // desktop output verifying 0 layout overflow on status bar, command palette,
    // About system dialog, and context menu at FontTier::Double.
    let srv2 = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        640,
        480,
        1,
        trusted_bar_h,
        0,
    )));
    let shell_path2 = srv2.lock().unwrap().shell_path.clone();
    let mut shell2 = connect_shell_at(&srv2, &shell_path2, trusted_bar_h);
    sync_shell_and_commit(&srv2, &mut shell2);

    let mut prev_h = shell2.state().surface_height();
    for expected_tier in [FontTier::Large, FontTier::ExtraLarge, FontTier::Double] {
        let next = shell2.cycle_font_tier(None).expect("cycle_font_tier");
        assert_eq!(next.font_tier, expected_tier);
        sync_shell_and_commit(&srv2, &mut shell2);
        assert!(
            !shell2.last_status_overflow(),
            "status bar overflowed at {expected_tier:?}"
        );
        let cur_h = shell2.state().surface_height();
        assert!(
            cur_h > prev_h,
            "status bar height must grow at {expected_tier:?} ({prev_h} -> {cur_h})"
        );
        prev_h = cur_h;
    }

    shell2
        .open_command_palette(KeyMapProfile::Host, (40, 24), (360, 160), None)
        .expect("open shell palette at Double");
    sync_shell_and_commit(&srv2, &mut shell2);
    assert!(
        !shell2.palette_layout_overflow(),
        "shell command palette must have 0 overflow at FontTier::Double"
    );

    shell2
        .open_system_dialog(
            "About Kosmo",
            "System status and active session",
            (60, 52),
            (360, 140),
            None,
        )
        .expect("open About dialog at Double");
    sync_shell_and_commit(&srv2, &mut shell2);
    assert!(
        !shell2.dialog_layout_overflow(),
        "shell About system dialog must have 0 overflow at FontTier::Double"
    );

    shell2
        .open_context_menu(KeyMapProfile::Host, (20, 24), (240, 180), None)
        .expect("open context menu at Double");
    sync_shell_and_commit(&srv2, &mut shell2);
    assert!(
        !shell2.menu_layout_overflow(),
        "shell context menu must have 0 overflow at FontTier::Double"
    );

    shell2.close_context_menu();
    shell2.close_command_palette();
    shell2.close_system_dialog();
    drop(shell2);
    assert!(srv2.lock().unwrap().stop().success());

    // Part 3: Compact 480x200 output at Large, ExtraLarge, and Double (200%) must
    // have 0 overflow AND keep the selected row / focused button strictly visible
    // inside `0..overlay_h` on Shell status bar, command palette, About dialog,
    // context menu, and side-by-side Switch App submenu (with 3 apps, row 2 selected).
    let srv3 = Arc::new(Mutex::new(ServerProcess::spawn_v2_with_trusted_bar(
        480,
        200,
        1,
        trusted_bar_h,
        0,
    )));
    let (sock_path3, shell_path3) = {
        let s = srv3.lock().unwrap();
        (s.sock_path.clone(), s.shell_path.clone())
    };
    let mut shell3 = connect_shell_at(&srv3, &shell_path3, trusted_bar_h);
    for app_name in ["calc-1", "calc-2", "calc-3"] {
        shell3.register_launch(app_name);
    }
    sync_shell_and_commit(&srv3, &mut shell3);
    let mut calc3a = CalcClient::connect(&srv3, &sock_path3, Vec::new());
    let mut calc3b = CalcClient::connect(&srv3, &sock_path3, Vec::new());
    let mut calc3c = CalcClient::connect(&srv3, &sock_path3, Vec::new());
    drive_quiescent(
        &srv3,
        Some(&mut shell3),
        &mut [&mut calc3a, &mut calc3b, &mut calc3c],
        0,
    );

    let assert_visible =
        |label: &str, y_range: Option<(i32, i32)>, ov_rect: Option<((u32, u32), (u32, u32))>| {
            let (y0, y1) = y_range.unwrap_or_else(|| panic!("{label}: missing laid-out y range"));
            let ov_h =
                i32::try_from(ov_rect.expect("overlay rect").1.1).expect("overlay height fits i32");
            assert!(
                y0 >= 0 && y1 <= ov_h && y1 > y0,
                "{label}: expected visible range within 0..{ov_h}, got {y0}..{y1}"
            );
        };

    for expected_tier in [FontTier::Large, FontTier::ExtraLarge, FontTier::Double] {
        let next = shell3.cycle_font_tier(None).expect("cycle_font_tier");
        assert_eq!(next.font_tier, expected_tier);
        drive_quiescent(
            &srv3,
            Some(&mut shell3),
            &mut [&mut calc3a, &mut calc3b, &mut calc3c],
            0,
        );
        sync_shell_and_commit(&srv3, &mut shell3);
        assert!(
            !shell3.last_status_overflow(),
            "compact 480x200 status bar overflowed at {expected_tier:?}"
        );

        shell3
            .open_command_palette(KeyMapProfile::Host, (40, 24), (360, 160), None)
            .expect("open compact shell palette");
        drive_quiescent(
            &srv3,
            Some(&mut shell3),
            &mut [&mut calc3a, &mut calc3b, &mut calc3c],
            0,
        );
        assert!(
            !shell3.palette_layout_overflow(),
            "compact 480x200 command palette overflowed at {expected_tier:?}"
        );

        shell3
            .open_system_dialog(
                "About Kosmo",
                "System status and active session",
                (60, 52),
                (360, 140),
                None,
            )
            .expect("open compact About dialog");
        drive_quiescent(
            &srv3,
            Some(&mut shell3),
            &mut [&mut calc3a, &mut calc3b, &mut calc3c],
            0,
        );
        assert!(
            !shell3.dialog_layout_overflow(),
            "compact 480x200 About dialog overflowed at {expected_tier:?}"
        );
        assert_visible(
            &format!("compact 480x200 About focused button at {expected_tier:?}"),
            shell3.dialog_focused_button_y_range(),
            shell3.active_overlay_rect(),
        );

        for menu_size in [(240, 140), (240, 180)] {
            shell3
                .open_context_menu(KeyMapProfile::Host, (20, 24), menu_size, None)
                .expect("open compact context menu");
            drive_quiescent(
                &srv3,
                Some(&mut shell3),
                &mut [&mut calc3a, &mut calc3b, &mut calc3c],
                0,
            );
            assert!(
                !shell3.menu_layout_overflow(),
                "compact 480x200 context menu ({menu_size:?}) overflowed at {expected_tier:?}"
            );
            assert_visible(
                &format!("compact 480x200 menu row 0 ({menu_size:?}) at {expected_tier:?}"),
                shell3.menu_selected_row_y_range(),
                shell3.active_overlay_rect(),
            );
            // Move down in root menu to row 2 (About...) and check visibility, then return to row 0.
            let _ = shell3
                .step_context_menu(MENU_NEXT, None)
                .expect("menu next 1");
            let _ = shell3
                .step_context_menu(MENU_NEXT, None)
                .expect("menu next 2");
            assert!(
                !shell3.menu_layout_overflow(),
                "compact 480x200 context menu row 2 ({menu_size:?}) overflowed at {expected_tier:?}"
            );
            assert_visible(
                &format!("compact 480x200 menu row 2 ({menu_size:?}) at {expected_tier:?}"),
                shell3.menu_selected_row_y_range(),
                shell3.active_overlay_rect(),
            );

            // Reopen fresh at row 0 (Switch App) and open the side-by-side submenu with 3 apps.
            shell3
                .open_context_menu(KeyMapProfile::Host, (20, 24), menu_size, None)
                .expect("reopen compact context menu");
            let _ = shell3
                .step_context_menu(MENU_OPEN_SUBMENU, None)
                .expect("open Switch App submenu");
            drive_quiescent(
                &srv3,
                Some(&mut shell3),
                &mut [&mut calc3a, &mut calc3b, &mut calc3c],
                0,
            );
            assert!(
                shell3
                    .open_menu()
                    .is_some_and(|m| m.open_submenu().is_some()),
                "Switch App submenu must open at {expected_tier:?}"
            );
            assert_eq!(
                shell3.menu_submenu_is_side_by_side(),
                Some(true),
                "Switch App submenu ({menu_size:?}) must stay side-by-side at {expected_tier:?}"
            );
            assert!(
                !shell3.menu_layout_overflow(),
                "compact 480x200 submenu row 0 ({menu_size:?}) overflowed at {expected_tier:?}"
            );
            assert_visible(
                &format!("compact 480x200 submenu row 0 ({menu_size:?}) at {expected_tier:?}"),
                shell3.menu_selected_row_y_range(),
                shell3.active_overlay_rect(),
            );
            // Select submenu row 2 (3rd app) and assert it scrolls into view cleanly.
            let _ = shell3
                .step_context_menu(MENU_NEXT, None)
                .expect("submenu next 1");
            let _ = shell3
                .step_context_menu(MENU_NEXT, None)
                .expect("submenu next 2");
            assert!(
                !shell3.menu_layout_overflow(),
                "compact 480x200 submenu row 2 ({menu_size:?}) overflowed at {expected_tier:?}"
            );
            assert_visible(
                &format!("compact 480x200 submenu row 2 ({menu_size:?}) at {expected_tier:?}"),
                shell3.menu_selected_row_y_range(),
                shell3.active_overlay_rect(),
            );
        }
        shell3.close_context_menu();
        shell3.close_command_palette();
        shell3.close_system_dialog();
    }

    drop(shell3);
    calc3a.shutdown_cleanly();
    calc3b.shutdown_cleanly();
    calc3c.shutdown_cleanly();
    assert!(srv3.lock().unwrap().stop().success());
}

#[test]
fn shell_overlay_focus_isolation_rejects_app_popup_and_restores_pending_task_modal() {
    let script =
        fs::read_to_string(script_dir().join("shell-overlay-focus-isolation.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    assert_eq!(
        run1.popup_rejection,
        Some(PlatformError::InvalidArgument),
        "app CreatePopup while Shell overlay holds server focus must be rejected"
    );
    assert_eq!(
        run1.post_modal_popup_ok,
        Some(true),
        "after focus returns to calc-1, the exact same app CreatePopup request must succeed"
    );

    let cp_pal = &run1.checkpoints["shell_palette_focused"];
    let cp_iso = &run1.checkpoints["during_overlay_isolation"];
    let cp_restored = &run1.checkpoints["restored_to_task_modal"];
    let cp_done = &run1.checkpoints["after_modal_confirmed"];

    assert_eq!(
        cp_pal.shell_focus_gen, cp_iso.shell_focus_gen,
        "background TaskModal creation must not steal server focus or bump FocusGen"
    );
    assert!(
        !cp_iso.calc_modal_has_focus,
        "background TaskModal dialog must not hold focus while Shell overlay is active"
    );
    assert!(
        cp_restored.calc_modal_has_focus,
        "closing Shell overlay must restore server focus directly to pending TaskModal dialog"
    );
    assert!(
        cp_restored.calc_modal_focus_gen.unwrap_or(0) > cp_iso.shell_focus_gen,
        "restoring focus to pending TaskModal dialog must bump FocusGen"
    );
    assert!(cp_done.calc_main_has_focus);
    assert!(run1.record_text.contains("dialog_outcome=confirmed"));
    assert!(run1.record_text.contains("input \u{25a1} cursor 0"));
    verify_fixture("shell-overlay-focus-isolation", &run1);
}

#[test]
fn shell_palette_add_remove_output_delivers_caps_changed_and_preserves_strips() {
    let script =
        fs::read_to_string(script_dir().join("shell-palette-add-remove-output.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2, "two independent runs must be byte-identical");

    let cp0 = &run1.checkpoints["baseline_single_output"];
    let cp1 = &run1.checkpoints["after_add_output_1"];
    let cp2 = &run1.checkpoints["after_remove_output_1"];

    assert_eq!(cp0.shell_output_ids, vec![0]);
    assert_eq!(cp0.calc_known_outputs, 1);
    assert_eq!(cp0.calc_caps_changed, 0);

    assert_eq!(cp1.shell_output_ids, vec![0, 1]);
    assert_eq!(cp1.calc_known_outputs, 2);
    assert_eq!(cp1.calc_caps_changed, 1);
    let (out1_frame, out1_strip) = &cp1.extra_outputs[&1];
    assert_eq!((out1_frame.width, out1_frame.height), (480, 200));
    let out1_strip = out1_strip.expect("output 1 must have a trusted strip");
    assert_eq!((out1_strip.width, out1_strip.height), (480, 24));
    assert_eq!(
        cp1.strip, cp0.strip,
        "output 0 trusted strip must stay byte-identical after adding output 1"
    );
    assert!(!cp1.shell_status_overflow && !cp1.shell_palette_overflow);

    assert_eq!(cp2.shell_output_ids, vec![0]);
    assert_eq!(cp2.calc_known_outputs, 1);
    assert_eq!(cp2.calc_caps_changed, 2);
    assert!(cp2.calc_main_has_focus);
    assert_eq!(cp2.strip, cp0.strip);
    assert!(run1.record_text.contains("input 1+2+3 cursor 5"));
    assert!(
        run1.record_text
            .contains("palette_step=executed(shell.AddLogicalOutput)")
    );
    assert!(
        run1.record_text
            .contains("palette_step=executed(shell.RemoveLogicalOutput)")
    );
    verify_fixture("shell-palette-add-remove-output", &run1);
}

#[test]
fn shell_palette_output_limit_and_secondary_surface_migration_are_deterministic() {
    let script =
        fs::read_to_string(script_dir().join("shell-palette-output-limit-and-migration.script"))
            .unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2, "two independent runs must be byte-identical");

    let cp_cap = &run1.checkpoints["at_max_outputs_4"];
    let cp_disabled = &run1.checkpoints["add_disabled_at_cap"];
    let cp_sec = &run1.checkpoints["secondary_surface_on_out3"];
    let cp_mig = &run1.checkpoints["after_remove_out3_migrated"];
    let cp_mono = &run1.checkpoints["after_monotonic_add_out4"];

    assert_eq!(cp_cap.shell_output_ids, vec![0, 1, 2, 3]);
    assert_eq!(cp_cap.calc_known_outputs, 4);
    assert_eq!(cp_cap.calc_caps_changed, 3);
    let ref_virtual_strip = cp_cap.extra_outputs[&1].1.expect("output 1 trusted strip");
    assert_eq!(
        (ref_virtual_strip.width, ref_virtual_strip.height),
        (480, 24)
    );
    for out_id in [1_u32, 2, 3] {
        let (_, st) = &cp_cap.extra_outputs[&out_id];
        assert_eq!(
            *st,
            Some(ref_virtual_strip),
            "output {out_id} trusted strip must match virtual reference strip at MAX_OUTPUTS=4"
        );
    }

    // At cap=4, Add Logical Output stays disabled and refuses execution without mutating outputs.
    assert_eq!(cp_disabled.shell_output_ids, vec![0, 1, 2, 3]);
    assert_eq!(cp_disabled.calc_caps_changed, 3);
    assert!(
        cp_disabled.shell_palette_selected_disabled,
        "Add Logical Output must be disabled in palette at MAX_OUTPUTS=4"
    );
    assert!(!cp_disabled.shell_palette_overflow && !cp_disabled.shell_status_overflow);
    assert!(
        run1.record_text.contains(
            "shell_palette=open query=\"add\" server_focused=true keys=8 selected=Add Logical Output"
        ),
        "disabled Add Logical Output must keep palette open after Enter without executing"
    );

    // Secondary shell surface rendered onto output 3 without disturbing its trusted strip.
    assert_ne!(
        cp_sec.extra_outputs[&3].0.sha256, cp_cap.extra_outputs[&3].0.sha256,
        "secondary shell surface must render visibly onto output 3"
    );
    assert_eq!(cp_sec.extra_outputs[&3].1, Some(ref_virtual_strip));

    // Removing output 3 migrates secondary shell surface onto output 0 while preserving output 0's trusted strip.
    assert_eq!(cp_mig.shell_output_ids, vec![0, 1, 2]);
    assert_eq!(cp_mig.calc_known_outputs, 3);
    assert_eq!(cp_mig.calc_caps_changed, 4);
    assert_eq!(
        cp_mig.strip, cp_cap.strip,
        "output 0 trusted strip unchanged after migration (safe-area rect.y >= 24 clamping is verified in server migration & property tests)"
    );
    assert_ne!(
        cp_mig.frame.sha256, cp_sec.frame.sha256,
        "migrated secondary shell surface must composite visibly onto output 0"
    );

    // Re-adding assigns strictly monotonic output_id=4 (never reusing 3) with intact trusted strip.
    assert_eq!(cp_mono.shell_output_ids, vec![0, 1, 2, 4]);
    assert_eq!(cp_mono.calc_known_outputs, 4);
    assert_eq!(cp_mono.calc_caps_changed, 5);
    assert_eq!(cp_mono.extra_outputs[&4].1, Some(ref_virtual_strip));
    assert!(!cp_mono.shell_status_overflow && !cp_mono.shell_palette_overflow);
    verify_fixture("shell-palette-output-limit-and-migration", &run1);
}
