//! Cross-process scripted end-to-end tests over `kosmo-server-headless` for
//! two-calculator clipboard mediation: copying an exact result from one
//! calculator into another calculator's formula line and command-palette
//! single-line text input, snapshot immutability across source edits, atomic
//! cut+paste, and empty clipboard state after display-server restart.
//!
//! Each script executes twice against fresh independent `kosmo-server-headless`
//! processes and verifies byte-for-byte reproducibility against committed
//! `.record` and `.pixels` fixtures.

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
use kosmo_sdk::kosmo_ui::{COPY, CUT, KeyMapProfile, MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN, PASTE};
use kosmo_shell::{ShellAction, ShellActionOutcome, ShellClient};

use shell_support::{
    CalcClient, HID_KEY_C, HID_KEY_ESC, HID_KEY_LEFT_CTRL, HID_KEY_P, HID_KEY_V, HID_KEY_X,
    ServerPixels, ServerProcess, connect_shell_at, drive_quiescent, inject_key_chord, reporting,
    sync_shell_and_commit, type_expression,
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
        "ctrl+c" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_C),
        "ctrl+x" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_X),
        "ctrl+v" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_V),
        "ctrl+p" => (Some(HID_KEY_LEFT_CTRL), HID_KEY_P),
        "esc" => (None, HID_KEY_ESC),
        other => panic!("unsupported chord {other:?}"),
    }
}

fn drive_all(
    srv: &Arc<Mutex<ServerProcess>>,
    shell: &mut Option<ShellClient<HostClientTransport>>,
    calcs: &mut BTreeMap<String, CalcClient>,
) {
    let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
    drive_quiescent(srv, shell.as_mut(), &mut refs, 0);
}

fn switch_app_via_shell(
    srv: &Arc<Mutex<ServerProcess>>,
    shell: &mut ShellClient<HostClientTransport>,
    calcs: &mut BTreeMap<String, CalcClient>,
    target: &str,
) {
    assert_eq!(
        shell
            .dispatch_action(ShellAction::OpenMenu, None)
            .expect("open shell entry menu"),
        ShellActionOutcome::None
    );
    assert_eq!(
        shell
            .dispatch_action(ShellAction::SelectApp(target.to_owned()), None)
            .expect("select target app"),
        ShellActionOutcome::None
    );
    match shell
        .dispatch_action(ShellAction::ConfirmSwitch, None)
        .expect("confirm switch")
    {
        ShellActionOutcome::ActivateView { app_id, .. } => assert_eq!(app_id, target),
        other => panic!("expected ActivateView for {target}, got {other:?}"),
    }
    let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
    drive_quiescent(srv, Some(shell), &mut refs, 0);
    sync_shell_and_commit(srv, shell);
    let mut refs2: Vec<&mut CalcClient> = calcs.values_mut().collect();
    drive_quiescent(srv, Some(shell), &mut refs2, 0);
}

fn calc_clip_summary(calc: &CalcClient) -> String {
    let app = calc.shell.app();
    let states = app.command_states(KeyMapProfile::Host);
    let enabled = |id| {
        states
            .iter()
            .find(|s| s.id == id)
            .is_some_and(|s| s.enabled)
    };
    let palette = match app.active_palette() {
        Some(p) => format!("palette=open query={:?}", p.query().text()),
        None => "palette=closed".to_owned(),
    };
    format!(
        "copy={} cut={} paste={} offer=[{}] {palette}",
        enabled(COPY),
        enabled(CUT),
        enabled(PASTE),
        app.clipboard_offer().types().join(",")
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckpointSnapshot {
    frame: ServerPixels,
    strip: Option<ServerPixels>,
    inputs: BTreeMap<String, String>,
    results: BTreeMap<String, String>,
    palette_queries: BTreeMap<String, Option<String>>,
    paste_enabled: BTreeMap<String, bool>,
    offers: BTreeMap<String, Vec<String>>,
    history_lens: BTreeMap<String, usize>,
    history_entries: BTreeMap<String, Vec<String>>,
    empty_get_after_restart: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScriptRun {
    record_text: String,
    pixels_text: String,
    checkpoints: BTreeMap<String, CheckpointSnapshot>,
}

fn execute_script(script: &str) -> ScriptRun {
    let mut srv: Option<Arc<Mutex<ServerProcess>>> = None;
    let mut sock_path = String::new();
    let mut shell_path = String::new();
    let mut out_w: u32 = 480;
    let mut out_h: u32 = 200;
    let mut trusted_bar_h: u32 = 0;
    let mut bar_y: u32 = 0;
    let mut shell: Option<ShellClient<HostClientTransport>> = None;
    let mut calcs: BTreeMap<String, CalcClient> = BTreeMap::new();
    let mut time_ns: u64 = 1_000_000;
    let mut record_text = String::new();
    let mut pixels_text = String::new();
    let mut checkpoints = BTreeMap::new();
    let mut restarted = false;

    for raw in script.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "output" => {
                (out_w, out_h) = parse_dim(tokens[1]);
                for tok in &tokens[2..] {
                    if let Some(v) = tok.strip_prefix("trusted_bar=") {
                        trusted_bar_h = v.parse::<u32>().expect("trusted_bar u32");
                    }
                }
                let s = ServerProcess::spawn_v2_with_trusted_bar(out_w, out_h, 1, trusted_bar_h, 0);
                sock_path = s.sock_path.clone();
                shell_path = s.shell_path.clone();
                srv = Some(Arc::new(Mutex::new(s)));
            }
            "connect_shell" => {
                bar_y = trusted_bar_h;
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
                let mut plans = Vec::new();
                for tok in &tokens[2..] {
                    if let Some(spec) = tok.strip_prefix("value=") {
                        let (src_ver, val) = spec.split_once(':').expect("value=ver:text");
                        plans.push(reporting(&format!("value\t{src_ver}\t0\t0\t{val}")));
                    }
                }
                let s = srv.as_ref().expect("server spawned");
                if let Some(sh) = shell.as_mut() {
                    sh.register_launch(&name);
                    sync_shell_and_commit(s, sh);
                }
                let client = CalcClient::connect(s, &sock_path, plans);
                calcs.insert(name, client);
                drive_all(s, &mut shell, &mut calcs);
                if let Some(sh) = shell.as_mut() {
                    sync_shell_and_commit(s, sh);
                }
                drive_all(s, &mut shell, &mut calcs);
            }
            "switch_app" => {
                let target = tokens[1];
                let s = srv.as_ref().expect("server spawned");
                let sh = shell.as_mut().expect("shell connected");
                switch_app_via_shell(s, sh, &mut calcs, target);
            }
            "type" | "type_exec" => {
                let expr = tokens[2];
                let execute = tokens[0] == "type_exec";
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns = type_expression(s, shell.as_mut(), &mut refs, 0, time_ns, expr, execute);
                drive_all(s, &mut shell, &mut calcs);
            }
            "key" => {
                let (modifier, usage) = parse_chord(tokens[1]);
                let s = srv.as_ref().expect("server spawned");
                let mut refs: Vec<&mut CalcClient> = calcs.values_mut().collect();
                time_ns =
                    inject_key_chord(s, shell.as_mut(), &mut refs, 0, time_ns, modifier, usage);
                drive_all(s, &mut shell, &mut calcs);
            }
            "restart_server" => {
                let epoch = tokens
                    .get(1)
                    .and_then(|t| t.strip_prefix("epoch="))
                    .map_or(2, |v| v.parse::<u64>().expect("epoch u64"));
                if let Some(mut sh) = shell.take() {
                    sh.close_command_palette();
                    sh.close_context_menu();
                    sh.close_system_dialog();
                    drop(sh);
                }
                for calc in calcs.values_mut() {
                    calc.shutdown_cleanly();
                }
                calcs.clear();
                if let Some(old_srv) = srv.take() {
                    assert!(old_srv.lock().unwrap().stop().success());
                }
                let fresh =
                    ServerProcess::spawn_v2_with_trusted_bar(out_w, out_h, epoch, trusted_bar_h, 0);
                sock_path = fresh.sock_path.clone();
                shell_path = fresh.shell_path.clone();
                let s = Arc::new(Mutex::new(fresh));
                shell = Some(connect_shell_at(&s, &shell_path, bar_y));
                srv = Some(s);
                time_ns = 1_000_000;
                restarted = true;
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
                }

                let mut inputs = BTreeMap::new();
                let mut results = BTreeMap::new();
                let mut palette_queries = BTreeMap::new();
                let mut paste_enabled = BTreeMap::new();
                let mut offers = BTreeMap::new();
                let mut history_lens = BTreeMap::new();
                let mut history_entries = BTreeMap::new();
                let mut empty_get_after_restart = None;

                for (name, calc) in &mut calcs {
                    let inp = calc.input_line_record();
                    let res = calc.result_record();
                    let _ = writeln!(
                        &mut record_text,
                        "calc {name} {} | {inp} | {res} | {}",
                        calc.operation_record(),
                        calc_clip_summary(calc),
                    );
                    inputs.insert(name.clone(), inp);
                    results.insert(name.clone(), res);
                    palette_queries.insert(
                        name.clone(),
                        calc.shell
                            .app()
                            .active_palette()
                            .map(|p| p.query().text().into_owned()),
                    );
                    paste_enabled.insert(name.clone(), calc.shell.app().can_paste());
                    offers.insert(
                        name.clone(),
                        calc.shell.app().clipboard_offer().types().to_vec(),
                    );
                    history_lens
                        .insert(name.clone(), calc.shell.app().scratchpad().history().len());
                    let entries: Vec<String> = calc
                        .shell
                        .app()
                        .record()
                        .into_iter()
                        .filter(|line| line.starts_with("entry "))
                        .collect();
                    history_entries.insert(name.clone(), entries);

                    if restarted && name == "calc-2" {
                        let got = calc
                            .get_clipboard_on_socket(MIME_TEXT_PLAIN)
                            .expect("post-restart get_clipboard succeeds");
                        empty_get_after_restart = Some(got.is_none());
                    }
                }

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
                    CheckpointSnapshot {
                        frame,
                        strip,
                        inputs,
                        results,
                        palette_queries,
                        paste_enabled,
                        offers,
                        history_lens,
                        history_entries,
                        empty_get_after_restart,
                    },
                );
            }
            other => panic!("unknown script instruction {other:?}"),
        }
    }

    if let Some(mut sh) = shell.take() {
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

const ALL_SCRIPTS: [&str; 2] = [
    "calc-clipboard-cross-client",
    "calc-clipboard-restart-and-cut",
];

#[test]
#[ignore = "writes canonical two-calculator clipboard VM fixtures under tests/data/"]
fn write_clipboard_vm_fixtures() {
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
fn two_calc_cross_client_copy_paste_formula_palette_and_immutability() {
    let stem = "calc-clipboard-cross-client";
    let script = fs::read_to_string(script_dir().join(format!("{stem}.script"))).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2, "double run must be byte-identical");
    verify_fixture(stem, &run1);

    let after_copy = &run1.checkpoints["after_calc1_copy"];
    assert_eq!(after_copy.inputs["calc-1"], "input 6*7 cursor 3");
    assert_eq!(
        after_copy.results["calc-1"],
        "result value (source 3, settings 0): 42"
    );

    let after_copy = &run1.checkpoints["after_calc1_copy"];
    assert_eq!(after_copy.history_lens["calc-1"], 1);
    assert_eq!(after_copy.history_entries["calc-1"].len(), 1);

    let after_switch = &run1.checkpoints["after_switch_calc2"];
    assert!(
        after_switch.paste_enabled["calc-2"],
        "PASTE must be enabled on calc-2 immediately via OfferAvailable"
    );
    assert_eq!(
        after_switch.offers["calc-2"],
        [MIME_KOSMO_MATH_V1, MIME_TEXT_PLAIN]
    );

    let after_formula = &run1.checkpoints["after_calc2_formula_paste"];
    assert_eq!(after_formula.inputs["calc-2"], "input 10+42 cursor 5");

    let after_palette = &run1.checkpoints["after_calc2_palette_paste"];
    assert_eq!(
        after_palette.palette_queries["calc-2"].as_deref(),
        Some("42")
    );

    let back_calc1 = &run1.checkpoints["after_return_calc1"];
    assert_eq!(back_calc1.inputs["calc-1"], "input 6*7 cursor 3");
    assert_eq!(
        back_calc1.results["calc-1"],
        "result value (source 3, settings 0): 42"
    );
    assert_eq!(back_calc1.history_lens["calc-1"], 1);
    assert_eq!(
        back_calc1.history_entries["calc-1"], after_copy.history_entries["calc-1"],
        "calc-1 history entry content must remain identical after cross-client paste"
    );

    let after_repaste = &run1.checkpoints["after_calc1_mutate_and_repaste"];
    assert_eq!(after_repaste.inputs["calc-1"], "input 6*7+1 cursor 5");
    assert_eq!(after_repaste.inputs["calc-2"], "input 10+42+42 cursor 8");
    assert_eq!(
        after_repaste.history_entries["calc-1"], after_copy.history_entries["calc-1"],
        "calc-1 history entry content must stay unchanged after source line mutation"
    );
}

#[test]
fn two_calc_atomic_cut_paste_and_empty_clipboard_after_server_restart() {
    let stem = "calc-clipboard-restart-and-cut";
    let script = fs::read_to_string(script_dir().join(format!("{stem}.script"))).unwrap();
    let run1 = execute_script(&script);
    let run2 = execute_script(&script);
    assert_eq!(run1, run2, "double run must be byte-identical");
    verify_fixture(stem, &run1);

    let after_cut = &run1.checkpoints["after_calc1_cut"];
    assert_eq!(after_cut.inputs["calc-1"], "input \u{25a1} cursor 0");

    let after_paste = &run1.checkpoints["after_calc2_paste"];
    assert_eq!(after_paste.inputs["calc-2"], "input 3+4 cursor 3");

    let after_restart = &run1.checkpoints["after_server_restart_empty"];
    assert!(!after_restart.paste_enabled["calc-2"]);
    assert!(after_restart.offers["calc-2"].is_empty());
    assert_eq!(after_restart.empty_get_after_restart, Some(true));
    assert_eq!(after_restart.inputs["calc-2"], "input 5+6 cursor 3");
}
