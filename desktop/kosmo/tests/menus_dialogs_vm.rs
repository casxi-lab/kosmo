//! Cross-process scripted end-to-end tests over `kosmo-server-headless` for
//! interactive Calculator and Shell context menus, 1-level submenus, modal
//! application and system dialogs, and FocusGen-change menu invalidation.
//!
//! Each script executes in two fresh independent `kosmo-server-headless`
//! processes and verifies byte-for-byte reproducibility against committed
//! `.record` and `.pixels` fixtures alongside highlighted-row inset pixel
//! checks (`Accent` fill + `AccentText` glyph pixels), `bar_y` overlay
//! clamping, AccessKit role/modal checks, and unobstructed trusted-strip
//! verification.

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

use kosmo_sdk::kosmo_client::HostClientTransport;
use kosmo_sdk::kosmo_platform::PlatformTestHooks;
use kosmo_sdk::kosmo_platform::accesskit::Role;
use kosmo_sdk::kosmo_types::{
    HidUsage, KeyAction, KeyEvent, KeyMeaning, ModSet, MonoTime, NamedKey,
};
use kosmo_sdk::kosmo_ui::{
    DISMISS_OVERLAY, KeyMapProfile, MENU_ACTIVATE, MENU_CLOSE_SUBMENU, MENU_NEXT,
    MENU_OPEN_SUBMENU, MENU_PREV, MenuItem,
};
use kosmo_shell::{ShellClient, ShellDialogStep, ShellMenuStep};

use shell_support::{
    CalcClient, HID_KEY_9, HID_KEY_DOWN, HID_KEY_ENTER, HID_KEY_ESC, HID_KEY_LBRACKET,
    HID_KEY_LEFT, HID_KEY_LEFT_CTRL, HID_KEY_M, HID_KEY_RBRACKET, HID_KEY_RIGHT, HID_KEY_UP,
    HID_KEY_Z, ServerPixels, ServerProcess, connect_shell_at, drive_quiescent, inject_key_chord,
    reporting, sync_shell_and_commit, type_expression,
};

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
        "ctrl+m" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_M),
        "ctrl+z" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_Z),
        "ctrl+]" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_RBRACKET),
        "ctrl+[" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_LBRACKET),
        "down" => (None, HID_KEY_DOWN),
        "up" => (None, HID_KEY_UP),
        "right" => (None, HID_KEY_RIGHT),
        "left" => (None, HID_KEY_LEFT),
        "enter" => (None, HID_KEY_ENTER),
        "esc" => (None, HID_KEY_ESC),
        "9" => (None, HID_KEY_9),
        other => panic!("unsupported key chord {other:?}"),
    }
}

fn parse_dialog_key(spec: &str, time_ns: u64) -> KeyEvent {
    let (usage, meaning, mods) = match spec {
        "ctrl+]" => (
            HID_KEY_RBRACKET,
            KeyMeaning::Char(']'),
            ModSet::from_bits(0x01),
        ),
        "ctrl+[" => (
            HID_KEY_LBRACKET,
            KeyMeaning::Char('['),
            ModSet::from_bits(0x01),
        ),
        "enter" => (
            HID_KEY_ENTER,
            KeyMeaning::Named(NamedKey::EXECUTE),
            ModSet::EMPTY,
        ),
        "esc" => (
            HID_KEY_ESC,
            KeyMeaning::Named(NamedKey::CANCEL),
            ModSet::EMPTY,
        ),
        "z" => (HID_KEY_Z, KeyMeaning::Char('z'), ModSet::EMPTY),
        other => panic!("unsupported shell dialog key {other:?}"),
    };
    KeyEvent {
        usage: HidUsage::new(0x07, usage),
        meaning,
        mods,
        action: KeyAction::Press,
        time: MonoTime::from_nanos(time_ns),
        synthetic: false,
    }
}

fn menu_summary(calc: &CalcClient) -> String {
    let app = calc.shell.app();
    let mut parts = Vec::new();
    if let Some(menu) = app.active_menu() {
        let open = menu.open();
        parts.push("menu=open".to_owned());
        if let Some((sub_idx, _)) = open.open_submenu()
            && let Some(MenuItem::Submenu { label, .. }) = open.model().items().get(sub_idx)
        {
            parts.push(format!("submenu={label}"));
        }
        if let Some(st) = open.selected_state() {
            parts.push(format!("selected={}", st.label));
            if let Some(checked) = st.checked {
                parts.push(format!("checked={checked}"));
            }
        } else if let Some(idx) = open.selected_root()
            && let Some(MenuItem::Submenu { label, .. }) = open.model().items().get(idx)
        {
            parts.push(format!("selected={label}"));
        }
    } else {
        parts.push("menu=closed".to_owned());
    }
    if let Some(err) = app.last_menu_error() {
        parts.push(format!("menu_err={err}"));
    }
    if let Some(cmd) = app.last_menu_command() {
        parts.push(format!("last_cmd={cmd}"));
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

fn describe_dialog_step(step: &ShellDialogStep) -> String {
    match step {
        ShellDialogStep::Active { focused_button } => format!("active({focused_button})"),
        ShellDialogStep::Confirmed => "confirmed".to_owned(),
        ShellDialogStep::Dismissed => "dismissed".to_owned(),
    }
}

fn shell_overlay_summary(
    shell: &ShellClient<HostClientTransport>,
    last_dialog_step: Option<&ShellDialogStep>,
) -> String {
    let mut parts = Vec::new();
    if let Some(open) = shell.open_menu() {
        parts.push("shell_menu=open".to_owned());
        if let Some((sub_idx, _)) = open.open_submenu()
            && let Some(MenuItem::Submenu { label, items, .. }) = open.model().items().get(sub_idx)
        {
            parts.push(format!("submenu={label}"));
            let checked_labels: Vec<&str> = items
                .iter()
                .filter_map(|it| match it {
                    MenuItem::Action(st) if st.checked == Some(true) => Some(st.label.as_str()),
                    _ => None,
                })
                .collect();
            if !checked_labels.is_empty() {
                parts.push(format!("active_checked={}", checked_labels.join(",")));
            }
        }
        if let Some(st) = open.selected_state() {
            parts.push(format!("selected={}", st.label));
            if let Some(checked) = st.checked {
                parts.push(format!("checked={checked}"));
            }
        } else if let Some(idx) = open.selected_root()
            && let Some(MenuItem::Submenu { label, .. }) = open.model().items().get(idx)
        {
            parts.push(format!("selected={label}"));
        }
    } else {
        parts.push("shell_menu=closed".to_owned());
    }
    if shell.has_open_dialog() {
        parts.push(format!(
            "shell_dialog=open btn={}",
            shell.dialog_focused_button().unwrap_or(0)
        ));
    } else {
        parts.push("shell_dialog=closed".to_owned());
    }
    if let Some(step) = last_dialog_step {
        parts.push(format!("shell_dialog_step={}", describe_dialog_step(step)));
    }
    if let Some(((ox, oy), (ow, oh))) = shell.active_overlay_rect() {
        parts.push(format!("overlay_rect={ox},{oy},{ow}x{oh}"));
    }
    parts.join(" ")
}

/// Counts `ColorToken::Accent` background pixels and `ColorToken::AccentText`
/// glyph pixels strictly inside the 2-pixel-inset interior of the currently
/// highlighted `MenuRow` (never counting outer borders or `FocusRing` frames).
fn measure_highlighted_row_pixels(calc: &CalcClient) -> (usize, usize) {
    let Some(popup_id) = calc.popup_surface() else {
        return (0, 0);
    };
    let Some(menu) = calc.shell.app().active_menu() else {
        return (0, 0);
    };
    let Some(st) = calc.shell.runtime().surface_tree(popup_id) else {
        return (0, 0);
    };
    let Some(layout) = calc.shell.runtime().layout(popup_id) else {
        return (0, 0);
    };
    let Ok(Some(rb)) = calc.backend.read_back(popup_id) else {
        return (0, 0);
    };

    let open = menu.open();
    let Some(root) = st.root() else {
        return (0, 0);
    };
    let row_widget = if let Some((_, Some(sub_sel))) = open.open_submenu() {
        // `MenuScroll(ScrollView)` wraps the submenu too.
        st.children(root)
            .get(1)
            .and_then(|&sub_scroll| st.children(sub_scroll).first())
            .and_then(|&sub_panel| st.children(sub_panel).get(sub_sel).copied())
    } else if let Some(sel) = open.selected_root() {
        // Root of the single-panel menu view is `MenuScroll(ScrollView)` wrapping `Menu`.
        st.children(root)
            .first()
            .and_then(|&menu_panel| st.children(menu_panel).get(sel).copied())
    } else {
        None
    };
    let Some(row_widget) = row_widget else {
        return (0, 0);
    };

    let boxes = layout.boxes();
    let Some(mut cur_idx) = boxes.iter().position(|b| b.widget == row_widget) else {
        return (0, 0);
    };
    let row_size = boxes[cur_idx].size;
    let mut abs_x = boxes[cur_idx].position.x.units();
    let mut abs_y = boxes[cur_idx].position.y.units();
    while let Some(parent_idx) = boxes[cur_idx].parent {
        abs_x = abs_x
            .saturating_add(boxes[parent_idx].position.x.units())
            .saturating_sub(boxes[parent_idx].scroll.x.units());
        abs_y = abs_y
            .saturating_add(boxes[parent_idx].position.y.units())
            .saturating_sub(boxes[parent_idx].scroll.y.units());
        cur_idx = parent_idx;
    }

    let x0 = (abs_x >> 6).max(0) as u32;
    let y0 = (abs_y >> 6).max(0) as u32;
    let rw = (row_size.width().units() >> 6).max(0) as u32;
    let rh = (row_size.height().units() >> 6).max(0) as u32;
    if rw <= 4 || rh <= 4 {
        return (0, 0);
    }

    let width = rb.desc.width();
    let height = rb.desc.height();
    let stride = rb.desc.stride() as usize;
    let ix0 = x0.saturating_add(2).min(width);
    let iy0 = y0.saturating_add(2).min(height);
    let ix1 = x0.saturating_add(rw).saturating_sub(2).min(width);
    let iy1 = y0.saturating_add(rh).saturating_sub(2).min(height);

    let mut accent = 0_usize;
    let mut accent_text = 0_usize;
    for y in iy0..iy1 {
        let row_off = (y as usize) * stride;
        for x in ix0..ix1 {
            let off = row_off + (x as usize) * 4;
            if off + 4 > rb.bytes.len() {
                continue;
            }
            let px = [
                rb.bytes[off],
                rb.bytes[off + 1],
                rb.bytes[off + 2],
                rb.bytes[off + 3],
            ];
            if px == [0x1F, 0x5F, 0xBF, 0xFF] {
                accent += 1;
            } else if px[3] == 0xFF && px[0] > 0x80 && px[1] > 0x90 && px[2] > 0xC8 {
                accent_text += 1;
            }
        }
    }
    (accent, accent_text)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckpointData {
    frame: ServerPixels,
    strip: Option<ServerPixels>,
    popup_row_accent_pixels: usize,
    popup_row_accent_text_pixels: usize,
    dialog_non_zero_pixels: usize,
    shell_dialog_alert_role: bool,
    shell_overlay_rect: Option<((u32, u32), (u32, u32))>,
    shell_total_server_keys: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScriptRun {
    record_text: String,
    pixels_text: String,
    checkpoints: BTreeMap<String, CheckpointData>,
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
    let mut last_shell_dialog_step: Option<ShellDialogStep> = None;
    let mut calcs: BTreeMap<String, CalcClient> = BTreeMap::new();
    let mut time_ns: u64 = 1_000_000;
    let mut record_text = String::new();
    let mut pixels_text = String::new();
    let mut checkpoints: BTreeMap<String, CheckpointData> = BTreeMap::new();

    for raw_line in script.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "output" => {
                let (w, h) = parse_dim(tokens[1]);
                assert_eq!(tokens[2], "xrgb8888");
                trusted_bar_h = tokens[3]
                    .strip_prefix("trusted_bar=")
                    .expect("trusted_bar=")
                    .parse::<u32>()
                    .expect("trusted_bar u32");
                let process = ServerProcess::spawn_v2_with_trusted_bar(w, h, 1, trusted_bar_h, 0);
                sock_path = process.sock_path.clone();
                shell_path = process.shell_path.clone();
                srv = Some(Arc::new(Mutex::new(process)));
            }
            "connect_shell" => {
                let bar_y = tokens[1]
                    .strip_prefix("bar_y=")
                    .expect("bar_y=")
                    .parse::<u32>()
                    .expect("bar_y u32");
                let s = srv.as_ref().expect("server spawned");
                shell = Some(connect_shell_at(s, &shell_path, bar_y));
            }
            "launch_calc" => {
                let name = tokens[1].to_owned();
                let plans = if tokens.get(2).copied() == Some("plan") {
                    let plan_raw = tokens[3..].join(" ").replace("\\t", "\t");
                    vec![reporting(&plan_raw)]
                } else {
                    Vec::new()
                };
                let s = srv.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(s, sh);
                }
                let calc = CalcClient::connect(s, &sock_path, plans);
                calcs.insert(name, calc);
                drive_all(s, &mut shell, &mut calcs);
            }
            "popup_size" => {
                let (w, h) = parse_dim(tokens[2]);
                calcs
                    .get_mut(tokens[1])
                    .expect("calc exists")
                    .set_popup_size(w, h);
            }
            "advance_ns" => {
                let delta = tokens[1].parse::<u64>().expect("advance_ns u64");
                time_ns = time_ns.saturating_add(delta);
                let s = srv.as_ref().expect("server spawned");
                s.lock().unwrap().advance_time(time_ns);
                for calc in calcs.values() {
                    calc.set_clock(time_ns);
                }
            }
            "type" => {
                let expr = tokens[2];
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns = type_expression(s, shell.as_mut(), &mut refs, 0, time_ns, expr, false);
            }
            "key" => {
                let (modifier, usage) = parse_chord(tokens[1]);
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns =
                    inject_key_chord(s, shell.as_mut(), &mut refs, 0, time_ns, modifier, usage);
            }
            "shell_open_menu" => {
                let x = tokens[1].parse::<u32>().expect("menu x");
                let y = tokens[2].parse::<u32>().expect("menu y");
                let (w, h) = parse_dim(tokens[3]);
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                sh.open_context_menu(KeyMapProfile::Host, (x, y), (w, h), None)
                    .expect("shell open_context_menu");
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_menu_cmd" => {
                let cmd = match tokens[1] {
                    "next" => MENU_NEXT,
                    "prev" => MENU_PREV,
                    "open_sub" => MENU_OPEN_SUBMENU,
                    "close_sub" => MENU_CLOSE_SUBMENU,
                    "activate" => MENU_ACTIVATE,
                    "dismiss" => DISMISS_OVERLAY,
                    other => panic!("unsupported shell_menu_cmd {other:?}"),
                };
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                let step = sh
                    .step_context_menu(cmd, None)
                    .expect("shell step_context_menu");
                assert!(
                    !matches!(step, ShellMenuStep::Rejected(_)),
                    "unexpected shell menu rejection: {step:?}"
                );
                drive_all(s, &mut shell, &mut calcs);
                if let Some(sh2) = shell.as_mut() {
                    sync_shell_and_commit(s, sh2);
                }
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_open_dialog" => {
                let spec = line
                    .strip_prefix("shell_open_dialog ")
                    .expect("shell_open_dialog prefix");
                let parts: Vec<&str> = spec.rsplitn(4, ' ').collect();
                assert_eq!(parts.len(), 4);
                let (w, h) = parse_dim(parts[0]);
                let y = parts[1].parse::<u32>().expect("dialog y");
                let x = parts[2].parse::<u32>().expect("dialog x");
                let (title, detail) = parts[3]
                    .split_once('|')
                    .expect("shell_open_dialog title|detail");
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                sh.open_system_dialog(title, detail, (x, y), (w, h), None)
                    .expect("shell open_system_dialog");
                last_shell_dialog_step = Some(ShellDialogStep::Active { focused_button: 0 });
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_dialog_key" => {
                time_ns += 500_000;
                let ev = parse_dialog_key(tokens[1], time_ns);
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                let step = sh
                    .dispatch_dialog_key(ev)
                    .expect("shell dispatch_dialog_key");
                last_shell_dialog_step = Some(step);
                drive_all(s, &mut shell, &mut calcs);
            }
            "shell_activate" => {
                let target_app = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                assert!(
                    sh.activate_app(target_app, None)
                        .expect("shell activate_app"),
                    "target app {target_app} must have a live view"
                );
                drive_all(s, &mut shell, &mut calcs);
                if let Some(sh2) = shell.as_mut() {
                    sync_shell_and_commit(s, sh2);
                }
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
                    let _ = writeln!(
                        &mut record_text,
                        "shell {}",
                        shell_overlay_summary(sh, last_shell_dialog_step.as_ref())
                    );
                }
                let mut popup_row_accent_pixels = 0_usize;
                let mut popup_row_accent_text_pixels = 0_usize;
                let mut dialog_non_zero_pixels = 0_usize;
                for (name, calc) in &calcs {
                    let _ = writeln!(
                        &mut record_text,
                        "calc {name} {} | {} | {} | {}",
                        calc.operation_record(),
                        calc.input_line_record(),
                        calc.result_record(),
                        menu_summary(calc),
                    );
                    let (acc, acc_txt) = measure_highlighted_row_pixels(calc);
                    popup_row_accent_pixels = popup_row_accent_pixels.max(acc);
                    popup_row_accent_text_pixels = popup_row_accent_text_pixels.max(acc_txt);
                    if let Some(dlg_id) = calc.dialog_surface()
                        && let Ok(Some(rb)) = calc.backend.read_back(dlg_id)
                    {
                        dialog_non_zero_pixels = dialog_non_zero_pixels.max(
                            rb.bytes
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .filter(|px| px[3] > 0)
                                .count(),
                        );
                    }
                }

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
                let shell_overlay_rect = shell.as_ref().and_then(ShellClient::active_overlay_rect);
                let shell_total_server_keys = shell
                    .as_ref()
                    .map_or(0, ShellClient::total_overlay_server_keys);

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

                checkpoints.insert(
                    label.to_owned(),
                    CheckpointData {
                        frame,
                        strip,
                        popup_row_accent_pixels,
                        popup_row_accent_text_pixels,
                        dialog_non_zero_pixels,
                        shell_dialog_alert_role,
                        shell_overlay_rect,
                        shell_total_server_keys,
                    },
                );
            }
            other => panic!("unknown script instruction {other:?}"),
        }
    }

    if let Some(mut sh) = shell.take() {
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

const ALL_SCRIPTS: [&str; 6] = [
    "calc-context-menu-exec",
    "calc-submenu-exec",
    "calc-modal-dialog-trap-return",
    "shell-context-menu-submenu",
    "shell-dialog-focus-return",
    "menu-closes-on-focus-gen-change",
];

#[test]
#[ignore = "writes canonical menus/dialogs VM fixtures under tests/data/"]
fn write_vm_fixtures() {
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
fn calc_context_menu_exec_is_deterministic_and_returns_focus() {
    let script = fs::read_to_string(script_dir().join("calc-context-menu-exec.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_open = &run1.checkpoints["menu_open"];
    let cp_dis = &run1.checkpoints["disabled_refused"];
    let cp_done = &run1.checkpoints["after_exec_and_return"];
    assert!(
        cp_open.popup_row_accent_pixels > 50,
        "highlighted menu row interior must render Accent fill pixels"
    );
    assert!(
        cp_open.popup_row_accent_text_pixels > 0,
        "highlighted menu row interior must render visible AccentText glyph pixels"
    );
    assert_ne!(cp_open.frame.sha256, cp_dis.frame.sha256);
    assert_ne!(cp_open.frame.sha256, cp_done.frame.sha256);
    assert!(
        run1.record_text
            .contains("menu_err=disabled:kosmo.CancelJob")
    );
    assert!(run1.record_text.contains("last_cmd=kosmo.Undo"));
    assert!(run1.record_text.contains("input 1+5 cursor 3"));
    verify_fixture("calc-context-menu-exec", &run1);
}

#[test]
fn calc_submenu_exec_is_deterministic_and_updates_operation() {
    let script = fs::read_to_string(script_dir().join("calc-submenu-exec.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_sub = &run1.checkpoints["submenu_open"];
    let cp_done = &run1.checkpoints["after_submenu_exec"];
    assert!(
        cp_sub.popup_row_accent_pixels > 50,
        "highlighted submenu row interior must render Accent fill pixels (distinct from FocusRing border)"
    );
    assert!(
        cp_sub.popup_row_accent_text_pixels > 0,
        "highlighted submenu row interior must render visible AccentText glyph pixels"
    );
    assert_ne!(cp_sub.frame.sha256, cp_done.frame.sha256);
    assert!(run1.record_text.contains("submenu=Operation"));
    assert!(run1.record_text.contains("operation diff x"));
    assert!(
        run1.record_text
            .contains("result value (source 3, settings 0): 2*x")
    );
    verify_fixture("calc-submenu-exec", &run1);
}

#[test]
fn calc_modal_dialog_trap_return_is_deterministic_and_blocks_background() {
    let script =
        fs::read_to_string(script_dir().join("calc-modal-dialog-trap-return.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_open = &run1.checkpoints["dialog_open"];
    let cp_wrap = &run1.checkpoints["dialog_wrapped"];
    let cp_tab = &run1.checkpoints["dialog_tabbed"];
    let cp_cancel = &run1.checkpoints["dialog_cancelled_and_returned"];
    let cp_confirm = &run1.checkpoints["dialog_confirmed_and_returned"];
    assert!(cp_open.dialog_non_zero_pixels > 1000);
    assert_eq!(
        cp_open.frame.sha256, cp_wrap.frame.sha256,
        "two Tabs in a 2-button modal dialog must wrap 0 -> 1 -> 0"
    );
    assert_ne!(cp_wrap.frame.sha256, cp_tab.frame.sha256);
    assert_ne!(cp_tab.frame.sha256, cp_cancel.frame.sha256);
    assert_ne!(cp_cancel.frame.sha256, cp_confirm.frame.sha256);
    assert!(
        run1.record_text
            .contains("checkpoint dialog_wrapped\ncalc calc-1 operation eval | input 1+2 cursor 3 | result - | menu=closed last_cmd=calc.ClearLine dialog=open btn=0")
    );
    assert!(run1.record_text.contains("dialog=open btn=1"));
    assert!(run1.record_text.contains("input 1+2+3 cursor 5"));
    assert!(run1.record_text.contains("dialog_outcome=cancelled"));
    assert!(run1.record_text.contains("dialog_outcome=confirmed"));
    assert!(run1.record_text.contains("input 4+5 cursor 3"));
    verify_fixture("calc-modal-dialog-trap-return", &run1);
}

#[test]
fn shell_context_menu_submenu_switches_active_app_below_trusted_strip() {
    let script =
        fs::read_to_string(script_dir().join("shell-context-menu-submenu.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_base = &run1.checkpoints["baseline_no_overlay"];
    let cp_menu = &run1.checkpoints["shell_menu_open"];
    let cp_sub = &run1.checkpoints["shell_submenu_open"];
    let cp_done = &run1.checkpoints["shell_switched_to_calc1"];
    let cp_focus = &run1.checkpoints["shell_menu_closed_on_focus_advance"];
    assert_eq!(
        cp_menu.shell_overlay_rect,
        Some(((8, 24), (360, 144))),
        "shell menu requested at y=0 must clamp strictly to bar_y=24"
    );
    assert_eq!(
        cp_base.strip.unwrap().sha256,
        cp_menu.strip.unwrap().sha256,
        "trusted strip must match overlay-free baseline while shell menu is open"
    );
    assert_eq!(
        cp_menu.strip.unwrap().sha256,
        cp_sub.strip.unwrap().sha256,
        "trusted strip must stay unobstructed when shell submenu opens"
    );
    assert_eq!(
        cp_sub.strip.unwrap().sha256,
        cp_done.strip.unwrap().sha256,
        "trusted strip must stay unobstructed after shell menu closes"
    );
    assert_eq!(
        cp_done.strip.unwrap().sha256,
        cp_focus.strip.unwrap().sha256,
        "trusted strip must stay unobstructed after focus advance closes shell menu"
    );
    assert_ne!(cp_menu.frame.sha256, cp_sub.frame.sha256);
    assert_ne!(cp_sub.frame.sha256, cp_done.frame.sha256);
    assert!(run1.record_text.contains("submenu=Switch App"));
    assert!(run1.record_text.contains("active_checked=calc-2"));
    assert!(
        run1.record_text
            .contains("calc calc-1 operation eval | input 1+2+5 cursor 5")
    );
    assert!(
        run1.record_text
            .contains("calc calc-2 operation eval | input 3*4 cursor 3")
    );
    assert_eq!(
        cp_focus.shell_overlay_rect, None,
        "FocusGen advance via ActivateView must close open shell menu"
    );
    verify_fixture("shell-context-menu-submenu", &run1);
}

#[test]
fn shell_dialog_focus_return_exposes_alert_role_and_keeps_trusted_strip_unobstructed() {
    let script = fs::read_to_string(script_dir().join("shell-dialog-focus-return.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_base = &run1.checkpoints["baseline_no_overlay"];
    let cp_open = &run1.checkpoints["shell_dialog_open"];
    let cp_wrap = &run1.checkpoints["shell_dialog_wrapped"];
    let cp_conf = &run1.checkpoints["shell_dialog_confirmed"];
    let cp_about = &run1.checkpoints["shell_about_dialog_open"];
    let cp_dism = &run1.checkpoints["shell_dialog_dismissed"];
    assert_eq!(
        cp_open.shell_overlay_rect,
        Some(((60, 24), (360, 140))),
        "shell system dialog requested at y=0 must clamp strictly to bar_y=24"
    );
    assert!(
        cp_open.shell_dialog_alert_role,
        "shell system dialog must expose Role::AlertDialog + modal + 'system dialog'"
    );
    assert_eq!(
        cp_about.shell_overlay_rect,
        Some(((60, 52), (360, 140))),
        "About... menu command must open a real shell system dialog overlay at (60, 52, 360x140)"
    );
    assert!(
        cp_about.shell_dialog_alert_role,
        "About... system dialog must expose Role::AlertDialog + modal + 'system dialog'"
    );
    assert_eq!(
        cp_base.strip.unwrap().sha256,
        cp_open.strip.unwrap().sha256,
        "trusted strip must match overlay-free baseline while shell dialog is open"
    );
    assert_eq!(
        cp_open.strip.unwrap().sha256,
        cp_wrap.strip.unwrap().sha256,
        "trusted strip must remain unobstructed during in-process dialog wrap"
    );
    assert_eq!(
        cp_wrap.strip.unwrap().sha256,
        cp_conf.strip.unwrap().sha256,
        "trusted strip must remain unobstructed after Confirmed close"
    );
    assert_eq!(
        cp_conf.strip.unwrap().sha256,
        cp_about.strip.unwrap().sha256,
        "trusted strip must remain unobstructed while About... dialog is open"
    );
    assert_eq!(
        cp_about.strip.unwrap().sha256,
        cp_dism.strip.unwrap().sha256,
        "trusted strip must remain unobstructed after About...->Dismissed close"
    );
    assert_eq!(
        cp_open.frame.sha256, cp_wrap.frame.sha256,
        "two Tabs in 2-button system dialog must wrap 0 -> 1 -> 0"
    );
    assert_ne!(cp_wrap.frame.sha256, cp_conf.frame.sha256);
    assert_ne!(
        cp_conf.frame.sha256, cp_about.frame.sha256,
        "About... must visibly paint the system dialog overlay"
    );
    assert_ne!(
        cp_about.frame.sha256, cp_dism.frame.sha256,
        "Esc must dismiss the About... system dialog overlay"
    );
    assert!(run1.record_text.contains("shell_dialog=open btn=0"));
    let about_section = run1
        .record_text
        .split("checkpoint shell_about_dialog_open\n")
        .nth(1)
        .and_then(|s| s.split("checkpoint shell_dialog_dismissed").next())
        .expect("record must contain shell_about_dialog_open section");
    assert!(
        about_section.contains("shell_dialog=open btn=0")
            && about_section.contains("overlay_rect=60,52,360x140"),
        "shell_about_dialog_open section must record open dialog & rect, got:\n{about_section}"
    );
    assert!(run1.record_text.contains("shell_dialog_step=confirmed"));
    assert!(run1.record_text.contains("shell_dialog_step=dismissed"));
    // Server-side shell overlay focus routing delivers `9` to the focused
    // shell dialog overlay rather than leaking it to background `calc-1`.
    let confirmed_section = run1
        .record_text
        .split("checkpoint shell_dialog_confirmed\n")
        .nth(1)
        .and_then(|s| s.split("checkpoint shell_about_dialog_open").next())
        .expect("record must contain shell_dialog_confirmed section");
    assert!(
        confirmed_section.contains("input 1+2 cursor 3"),
        "calc-1 input must stay `1+2` after key 9 during dialog, got:\n{confirmed_section}"
    );
    assert!(
        cp_conf.shell_total_server_keys > cp_wrap.shell_total_server_keys,
        "server-injected key 9 must be delivered to the focused shell dialog overlay (wrap={}, conf={})",
        cp_wrap.shell_total_server_keys,
        cp_conf.shell_total_server_keys
    );
    assert!(!run1.record_text.contains("input 1+29"));
    assert!(run1.record_text.contains("input 1+2+3 cursor 5"));
    verify_fixture("shell-dialog-focus-return", &run1);
}

#[test]
fn menu_closes_on_focus_gen_change_and_rejects_stale_execution() {
    let script =
        fs::read_to_string(script_dir().join("menu-closes-on-focus-gen-change.script")).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2);

    let cp_open = &run1.checkpoints["calc1_menu_open"];
    let cp_after = &run1.checkpoints["after_focus_gen_change"];
    assert!(
        cp_open.popup_row_accent_pixels > 50,
        "highlighted menu row interior must render Accent pixels"
    );
    assert!(
        cp_open.popup_row_accent_text_pixels > 0,
        "highlighted menu row interior must render AccentText glyph pixels"
    );
    assert_eq!(
        cp_open.strip.unwrap().sha256,
        cp_after.strip.unwrap().sha256
    );
    assert_ne!(cp_open.frame.sha256, cp_after.frame.sha256);
    // Zero ghost apps: shell tracks only calc-1 and calc-2, and status bar stays on calc-1 while popup is open.
    assert!(run1.record_text.contains("shell apps 2"));
    assert!(!run1.record_text.contains("app-"));
    assert!(
        run1.record_text
            .contains("shell status kosmo | calc-1 [running] view=2")
    );
    assert!(run1.record_text.contains(
        "calc calc-1 operation eval | input 1+2 cursor 3 | result - | menu=closed dialog=closed"
    ));
    assert!(
        !run1.record_text.contains("last_cmd="),
        "FocusGen change must close calc-1 menu with zero stale execution"
    );
    assert!(
        run1.record_text
            .contains("calc calc-2 operation eval | input 3*4+9 cursor 5")
    );
    verify_fixture("menu-closes-on-focus-gen-change", &run1);
}

/// A move of the focus between the buttons of the shell's dialog shows on
/// the output: one press changes the picture, and the next, which goes back
/// to the first button, brings the first picture back.
#[test]
fn shell_dialog_shows_a_moved_focus() {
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
        .open_system_dialog(
            "About Kosmo",
            "System status and active session",
            (60, 0),
            (360, 140),
            None,
        )
        .expect("open shell dialog");
    drive_quiescent(&srv, Some(&mut shell), &mut [], 0);

    let screen = || srv.lock().unwrap().read_back(0, 0).unwrap().sha256;
    let press = |shell: &mut ShellClient<HostClientTransport>, time| {
        let step = shell
            .dispatch_dialog_key(parse_dialog_key("ctrl+]", time))
            .expect("move the focus");
        drive_quiescent(&srv, Some(shell), &mut [], 0);
        step
    };
    let opened = screen();
    assert_eq!(
        press(&mut shell, 1_000_000),
        ShellDialogStep::Active { focused_button: 1 }
    );
    assert_ne!(screen(), opened);
    assert_eq!(
        press(&mut shell, 2_000_000),
        ShellDialogStep::Active { focused_button: 0 }
    );
    assert_eq!(screen(), opened);

    shell.close_system_dialog();
    drop(shell);
    assert!(srv.lock().unwrap().stop().success());
}
