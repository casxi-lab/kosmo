//! Tests of the layout step.
//!
//! Most tests change one thing in a valid layout that has crates in all
//! three product workspaces and expect exactly the problems that the change
//! causes. A few change a second valid layout instead, where only `desktop/`
//! has a crate, the program `kosmo`. This repository's own tree is checked
//! as it is.

use std::collections::BTreeMap;

use super::*;

/// The workspaces and tools of the valid layout, as in `layout.toml`.
const WORKSPACES_TABLE: &str = r#"[workspaces.display]
path = "display"
uses = []
targets = ["aarch64-unknown-linux-gnu", "aarch64-apple-darwin"]
lock-allowlist = "display/allowlist.toml"
layers = [
    { id = "D0", name = "exports" },
    { id = "D1", name = "pure core" },
    { id = "D2", name = "server libraries" },
    { id = "D3", name = "server programs and backends" },
    { id = "D4", name = "conformance tests", publish = false },
]

[workspaces.framework]
path = "framework"
uses = ["display"]
targets = ["aarch64-unknown-linux-gnu", "aarch64-apple-darwin"]
lock-allowlist = "framework/allowlist.toml"
layers = [
    { id = "F0", name = "foundations and models" },
    { id = "F1", name = "core, adapters and backends" },
    { id = "F2", name = "controls" },
    { id = "F3", name = "composition and the facade" },
    { id = "F4", name = "integration tests", publish = false },
]

[workspaces.desktop]
path = "desktop"
uses = ["framework"]
targets = ["aarch64-unknown-linux-gnu", "aarch64-apple-darwin"]
lock-allowlist = "desktop/allowlist.toml"
layers = [
    { id = "S0", name = "shell and system interface" },
    { id = "S1", name = "first-party applications", facade-only = true },
    { id = "S2", name = "the program kosmo" },
]

[tools.xtask]
path = "xtask"
targets = ["aarch64-unknown-linux-gnu", "aarch64-apple-darwin"]
lock-allowlist = "xtask/allowlist.toml"
"#;

/// A crate of the valid layout: its name, workspace and layer, the marks
/// it has besides `export = false`, `pure-core = false` and
/// `publish = false`, and the crates it depends on.
type Spec = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

/// The crates of the valid layout. The kalyx adapter `kosmo-math-kalyx`
/// also depends on kalyx, which the root of `framework/` declares. As in
/// this repository, `kosmo-jobs` is registered for threads and `kosmo` for
/// the standard streams, arguments, exit code and real clock, and
/// `kosmo-types`, `kosmo-render` and `kosmo-ui` are on the deterministic
/// path.
const CRATES: [Spec; 14] = [
    (
        "kosmo-types",
        "display",
        "D0",
        "export = true\npure-core = true\ndeterministic = true\n",
        &[],
    ),
    (
        "kosmo-proto",
        "display",
        "D0",
        "export = true\npure-core = true\nprovisional = \"until the protocol is reviewed\"\n",
        &[],
    ),
    (
        "kosmo-scene",
        "display",
        "D1",
        "pure-core = true\n",
        &["kosmo-types"],
    ),
    (
        "kosmo-server",
        "display",
        "D3",
        "",
        &["kosmo-scene", "kosmo-proto"],
    ),
    ("kosmo-math-model", "framework", "F0", "", &[]),
    (
        "kosmo-jobs",
        "framework",
        "F0",
        "same-layer = [\"kosmo-math-model\"]\nplatform = [\"threads\"]\n",
        &["kosmo-math-model"],
    ),
    (
        "kosmo-render",
        "framework",
        "F0",
        "deterministic = true\n",
        &[],
    ),
    (
        "kosmo-client",
        "framework",
        "F0",
        "export = true\n",
        &["kosmo-proto"],
    ),
    (
        "kosmo-ui",
        "framework",
        "F1",
        "deterministic = true\n",
        &["kosmo-render", "kosmo-types"],
    ),
    (
        "kosmo-math-kalyx",
        "framework",
        "F1",
        "",
        &["kosmo-math-model", "kalyx"],
    ),
    (
        "kosmo-sdk",
        "framework",
        "F3",
        "export = true\nfacade = true\n",
        &["kosmo-ui"],
    ),
    (
        "kosmo-shell",
        "desktop",
        "S0",
        "",
        &["kosmo-sdk", "kosmo-client"],
    ),
    ("kosmo-calc", "desktop", "S1", "", &["kosmo-sdk"]),
    (
        "kosmo",
        "desktop",
        "S2",
        "platform = [\"standard-streams\", \"arguments\", \"exit-code\", \"real-clock\"]\n",
        &["kosmo-calc"],
    ),
];

/// The `[workspace.dependencies]` of each root: names and paths.
const DECLARED: [(&str, &[(&str, &str)]); 3] = [
    (
        "display",
        &[
            ("kosmo-types", "types"),
            ("kosmo-proto", "proto"),
            ("kosmo-scene", "scene"),
        ],
    ),
    (
        "framework",
        &[
            ("kosmo-math-model", "math-model"),
            ("kosmo-render", "render"),
            ("kosmo-ui", "ui"),
            ("kosmo-proto", "../display/proto"),
            ("kosmo-types", "../display/types"),
        ],
    ),
    (
        "desktop",
        &[
            ("kosmo-calc", "calc"),
            ("kosmo-sdk", "../framework/sdk"),
            ("kosmo-client", "../framework/client"),
        ],
    ),
];

/// The library root of each pure-core crate. Its comments and strings name
/// a type of interior mutability without using it, and it uses `alloc`.
const PURE_LIB: &str = "//! A pure-core crate. Comments and strings may name RefCell.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
/// The name of a type, not a use of it.
pub const NAME: &str = \"RefCell\";
";

/// The covered workspaces of the valid layout.
const ALL: [&str; 4] = ["xtask", "display", "framework", "desktop"];

/// The crate of the valid layout with only `desktop/`.
const DESKTOP_CRATES: [Spec; 1] = [("kosmo", "desktop", "S2", "", &[])];

/// The covered workspaces of the valid layout with only `desktop/`.
const DESKTOP_ONLY: [&str; 2] = ["xtask", "desktop"];

/// Files by path.
type Files = BTreeMap<String, String>;

/// The directory of the crate `name` inside its workspace: the name without
/// the prefix `kosmo-`, or the name itself when it has no such prefix.
fn dir_of(name: &str) -> &str {
    name.strip_prefix("kosmo-").unwrap_or(name)
}

fn root_manifest(workspace: &str, crates: &[Spec], declared: &[(&str, &[(&str, &str)])]) -> String {
    let members: Vec<String> = crates
        .iter()
        .filter(|(_, owner, ..)| *owner == workspace)
        .map(|(name, ..)| format!("\"{}\"", dir_of(name)))
        .collect();
    let declared = declared
        .iter()
        .find(|(owner, _)| *owner == workspace)
        .map(|(_, entries)| *entries)
        .unwrap_or_default();
    let mut text = format!(
        "[workspace]\nresolver = \"3\"\nmembers = [{}]\n\n[workspace.package]\nversion = \"0.1.0-dev.1\"\nedition = \"2024\"\nlicense = \"MIT\"\n\n[workspace.dependencies]\n",
        members.join(", ")
    );
    for (name, path) in declared {
        text.push_str(&format!(
            "{name} = {{ path = \"{path}\", version = \"=0.1.0-dev.1\" }}\n"
        ));
    }
    text.push_str("\n[workspace.lints.clippy]\n");
    for lint in DENIED_LINTS {
        text.push_str(&format!("{lint} = \"deny\"\n"));
    }
    text.push_str("\n[profile.release]\noverflow-checks = true\n");
    text
}

fn crate_manifest(name: &str, dependencies: &[&str]) -> String {
    let mut text = format!(
        "[package]\nname = \"{name}\"\nversion.workspace = true\nedition.workspace = true\nlicense.workspace = true\npublish = false\n\n[lints]\nworkspace = true\n"
    );
    if !dependencies.is_empty() {
        text.push_str("\n[dependencies]\n");
        for dependency in dependencies {
            text.push_str(&format!("{dependency}.workspace = true\n"));
        }
    }
    text
}

/// A valid layout with `crates`, whose roots declare `declared`.
fn layout_of(crates: &[Spec], declared: &[(&str, &[(&str, &str)])]) -> Files {
    let mut files = Files::new();
    let mut table = WORKSPACES_TABLE.to_string();
    for &(name, workspace, layer, marks, dependencies) in crates {
        let pure = marks.contains("pure-core = true");
        let dir = format!("{workspace}/{}", dir_of(name));
        let mut entry = format!("\n[crates.{name}]\npath = \"{dir}\"\nlayer = \"{layer}\"\n");
        if !marks.contains("export = true") {
            entry.push_str("export = false\n");
        }
        if !pure {
            entry.push_str("pure-core = false\n");
        }
        entry.push_str("publish = false\n");
        entry.push_str(marks);
        table.push_str(&entry);
        files.insert(
            format!("{dir}/Cargo.toml"),
            crate_manifest(name, dependencies),
        );
        let (source, text) = if name == PROGRAM {
            (
                "src/main.rs",
                "#![forbid(unsafe_code)] fn main() {}\n".to_string(),
            )
        } else if pure {
            ("src/lib.rs", PURE_LIB.to_string())
        } else if name == "kosmo-client" || name == "kosmo-server-headless" {
            ("src/lib.rs", format!("#![deny(unsafe_code)] // {name}\n"))
        } else {
            ("src/lib.rs", format!("#![forbid(unsafe_code)] // {name}\n"))
        };
        files.insert(format!("{dir}/{source}"), text);
        if name == PROGRAM {
            // As in this repository, the program also has a library target.
            files.insert(
                format!("{dir}/src/lib.rs"),
                format!("#![forbid(unsafe_code)] // {name}\n"),
            );
        }
    }
    files.insert(TABLE.to_string(), table);
    for workspace in ["display", "framework", "desktop"] {
        if !crates.iter().any(|(_, owner, ..)| *owner == workspace) {
            continue;
        }
        files.insert(
            format!("{workspace}/Cargo.toml"),
            root_manifest(workspace, crates, declared),
        );
        files.insert(
            format!("{workspace}/Cargo.lock"),
            "version = 4\n".to_string(),
        );
    }
    files.insert(
        "xtask/Cargo.toml".to_string(),
        "[package]\nname = \"xtask\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nyaml-rust2 = { version = \"=0.13.0\", default-features = false }\n".to_string(),
    );
    files.insert("xtask/Cargo.lock".to_string(), "version = 4\n".to_string());
    files.insert(
        CARGO_CONFIG.to_string(),
        "[alias]\nxtask = \"run --quiet --locked --manifest-path xtask/Cargo.toml --\"\n"
            .to_string(),
    );
    files
}

/// The valid layout with crates in every product workspace.
fn valid() -> Files {
    valid_of(&CRATES)
}

/// The valid layout with `crates`.
fn valid_of(crates: &[Spec]) -> Files {
    let mut files = layout_of(crates, &DECLARED);
    declare(&mut files, "framework", "kalyx = \"=0.1.0\"");
    // A pure-core crate may use the standard library in its tests.
    edit(
        &mut files,
        "display/types/src/lib.rs",
        "extern crate alloc;\n",
        "extern crate alloc;\n#[cfg(test)]\nextern crate std;\n",
    );
    files
}

/// The valid layout in which only `desktop/` has a crate, the program
/// `kosmo`, as in this repository so far.
fn valid_desktop_only() -> Files {
    layout_of(&DESKTOP_CRATES, &[])
}

/// Replaces the one occurrence of `from` in `text`.
#[track_caller]
fn replace(text: &mut String, from: &str, to: &str) {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    *text = text.replacen(from, to, 1);
}

/// Replaces the one occurrence of `from` in the file at `path`.
#[track_caller]
fn edit(files: &mut Files, path: &str, from: &str, to: &str) {
    replace(files.get_mut(path).expect("the file exists"), from, to);
}

/// Appends `text` to the file at `path`.
fn append(files: &mut Files, path: &str, text: &str) {
    files.get_mut(path).expect("the file exists").push_str(text);
}

/// Moves the files under the directory `from` to the directory `to` and
/// changes the path of the crate in the table from `from` to `to`.
fn move_crate(files: &mut Files, from: &str, to: &str) {
    let inside = format!("{from}/");
    let moved: Vec<String> = files
        .keys()
        .filter(|path| path.starts_with(&inside))
        .cloned()
        .collect();
    for path in moved {
        let text = files.remove(&path).expect("the file exists");
        let rest = path.strip_prefix(from).expect("the file is inside `from`");
        files.insert(format!("{to}{rest}"), text);
    }
    edit(
        files,
        TABLE,
        &format!("path = \"{from}\"\n"),
        &format!("path = \"{to}\"\n"),
    );
}

/// Adds `entry` at the start of the `[workspace.dependencies]` of the root
/// of `workspace`.
fn declare(files: &mut Files, workspace: &str, entry: &str) {
    edit(
        files,
        &format!("{workspace}/Cargo.toml"),
        "[workspace.dependencies]\n",
        &format!("[workspace.dependencies]\n{entry}\n"),
    );
}

fn tree(files: &Files) -> Tree {
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    Tree::from_files(&borrowed)
}

/// The problems of the valid layout after `change`.
fn problems_with(change: impl FnOnce(&mut Files)) -> Vec<String> {
    let mut files = valid();
    change(&mut files);
    check(&tree(&files), &ALL)
}

/// Asserts that `found` has one problem for each of `expected`, each
/// containing its fragment.
#[track_caller]
fn assert_problems(found: &[String], expected: &[&str]) {
    assert_eq!(found.len(), expected.len(), "{found:#?}");
    let mut unmatched: Vec<&String> = found.iter().collect();
    for fragment in expected {
        let at = unmatched
            .iter()
            .position(|problem| problem.contains(fragment))
            .unwrap_or_else(|| panic!("no problem contains `{fragment}`: {found:#?}"));
        unmatched.remove(at);
    }
}

/// The problems of the valid layout with only `desktop/` after `change`.
fn desktop_only_with(change: impl FnOnce(&mut Files)) -> Vec<String> {
    let mut files = valid_desktop_only();
    change(&mut files);
    check(&tree(&files), &DESKTOP_ONLY)
}

#[test]
fn the_valid_layout_passes() {
    assert_eq!(problems_with(|_| {}), Vec::<String>::new());
}

#[test]
fn the_valid_layout_with_only_the_desktop_passes() {
    assert_eq!(desktop_only_with(|_| {}), Vec::<String>::new());
}

#[test]
fn this_repository_passes() {
    let tree = Tree::load(&repo::root()).expect("the repository is a Git working copy");
    let report = inspect(
        &tree,
        &check::WORKSPACES,
        &check::PROBE_TEST_TARGETS,
        Some(&std_paths::HOST_ONLY),
    );
    assert_eq!(report.problems, Vec::<String>::new());
}

/// The valid layout with the crate `name` of `display/` added, in the
/// layer of server libraries with the marks `marks`, as in this repository.
fn valid_with_server_library(name: &'static str, marks: &'static str) -> Files {
    let mut crates = CRATES.to_vec();
    crates.push((name, "display", "D2", marks, &["kosmo-types"]));
    valid_of(&crates)
}

#[test]
fn rejects_kosmo_client_depending_on_kosmo_compositor() {
    let mut files = valid_with_server_library("kosmo-compositor", "deterministic = true\n");
    declare(
        &mut files,
        "framework",
        "kosmo-compositor = { path = \"../display/compositor\", version = \"=0.1.0-dev.1\" }",
    );
    append(
        &mut files,
        "framework/client/Cargo.toml",
        "kosmo-compositor.workspace = true\n",
    );
    assert_eq!(
        check(&tree(&files), &ALL),
        [
            "framework/client/Cargo.toml: [dependencies] kosmo-compositor: kosmo-compositor is not an export crate of the workspace display"
        ]
    );
}

#[test]
fn rejects_kosmo_shell_depending_on_kosmo_server_or_kosmo_wm() {
    for (dep_name, dep_path) in [
        ("kosmo-server", "../display/server"),
        ("kosmo-wm", "../display/wm"),
    ] {
        let mut files = valid_with_server_library("kosmo-wm", "");
        declare(
            &mut files,
            "desktop",
            &format!("{dep_name} = {{ path = \"{dep_path}\", version = \"=0.1.0-dev.1\" }}"),
        );
        append(
            &mut files,
            "desktop/shell/Cargo.toml",
            &format!("{dep_name}.workspace = true\n"),
        );
        assert_eq!(
            check(&tree(&files), &ALL),
            [format!(
                "desktop/shell/Cargo.toml: [dependencies] {dep_name}: crates of desktop may not depend on crates of display"
            )]
        );
    }
}

// The eight cases below are the main failures that the layout step exists
// to catch: a dependency against the layer order, a dependency against the
// workspace direction, interior mutability in a pure-core crate, a
// pure-core crate that depends on a provisional crate, a crate that the
// layout table does not list, a crate other than the kalyx adapter that
// declares kalyx, a core library that uses the standard streams, and a
// crate whose directory keeps the prefix kosmo- of its name.

#[test]
fn rejects_a_dependency_on_a_higher_layer() {
    let found = problems_with(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\nkosmo-ui.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/math-model/Cargo.toml: [dependencies] kosmo-ui: a crate of layer F0 may not depend on kosmo-ui of the higher layer F1"
        ]
    );
}

#[test]
fn rejects_a_display_pure_core_depending_on_compositor() {
    let mut files = valid();
    append(
        &mut files,
        TABLE,
        "\n[crates.kosmo-surface]\npath = \"display/surface\"\nlayer = \"D1\"\nexport = false\npublish = false\npure-core = true\n\n[crates.kosmo-compositor]\npath = \"display/compositor\"\nlayer = \"D2\"\nexport = false\npure-core = false\npublish = false\ndeterministic = true\n",
    );
    edit(
        &mut files,
        "display/Cargo.toml",
        "members = [\"types\", \"proto\", \"scene\", \"server\"]",
        "members = [\"types\", \"proto\", \"scene\", \"surface\", \"compositor\", \"server\"]",
    );
    declare(
        &mut files,
        "display",
        "kosmo-compositor = { path = \"compositor\", version = \"=0.1.0-dev.1\" }",
    );
    files.insert(
        "display/surface/Cargo.toml".to_string(),
        crate_manifest("kosmo-surface", &["kosmo-types", "kosmo-compositor"]),
    );
    files.insert(
        "display/surface/src/lib.rs".to_string(),
        PURE_LIB.to_string(),
    );
    files.insert(
        "display/compositor/Cargo.toml".to_string(),
        crate_manifest("kosmo-compositor", &["kosmo-types"]),
    );
    files.insert(
        "display/compositor/src/lib.rs".to_string(),
        "#![forbid(unsafe_code)]\n//! The crate kosmo-compositor.\n".to_string(),
    );
    let found = check(&tree(&files), &ALL);
    assert_eq!(
        found,
        [
            "display/surface/Cargo.toml: [dependencies] kosmo-compositor: a crate of layer D1 may not depend on kosmo-compositor of the higher layer D2"
        ]
    );
}

#[test]
fn rejects_a_dependency_against_the_workspace_direction() {
    let found = problems_with(|files| {
        declare(
            files,
            "display",
            "kosmo-ui = { path = \"../framework/ui\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "display/server/Cargo.toml",
            "kosmo-ui.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "display/server/Cargo.toml: [dependencies] kosmo-ui: crates of display may not depend on crates of framework"
        ]
    );
}

#[test]
fn rejects_interior_mutability_in_a_pure_core_crate() {
    let found = problems_with(|files| {
        edit(
            files,
            "display/scene/src/lib.rs",
            "extern crate alloc;\n",
            "use core::cell::RefCell;\nextern crate alloc;\n",
        );
    });
    assert_eq!(
        found,
        ["display/scene/src/lib.rs:4: the pure-core crate kosmo-scene may not use cell, RefCell"]
    );
}

#[test]
fn rejects_a_pure_core_dependency_on_a_provisional_crate() {
    let found = problems_with(|files| {
        append(
            files,
            "display/scene/Cargo.toml",
            "kosmo-proto.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "display/scene/Cargo.toml: [dependencies] kosmo-proto: the pure-core crate kosmo-scene may not depend on the provisional crate kosmo-proto"
        ]
    );
}

#[test]
fn rejects_a_crate_missing_from_the_layout_table() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/extra/Cargo.toml".to_string(),
            crate_manifest("kosmo-extra", &[]),
        );
    });
    assert_eq!(
        found,
        ["desktop/extra/Cargo.toml: kosmo-extra is not a crate of the layout table"]
    );
}

#[test]
fn rejects_kalyx_in_the_dev_dependencies_of_the_math_model() {
    let found = problems_with(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dev-dependencies]\nkalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/math-model/Cargo.toml: [dev-dependencies] kalyx: declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare"
        ]
    );
}

/// The two control crates, as in this repository: the basic controls on
/// the framework core, and the math controls on the math model and the
/// framework core, both on the deterministic path.
const CONTROL_CRATES: [Spec; 2] = [
    (
        "kosmo-controls",
        "framework",
        "F2",
        "deterministic = true\n",
        &["kosmo-ui"],
    ),
    (
        "kosmo-math-controls",
        "framework",
        "F2",
        "deterministic = true\n",
        &["kosmo-math-model", "kosmo-ui"],
    ),
];

/// The valid layout with the two control crates. As in this repository,
/// the framework core depends on the math model, and the root of
/// `framework/` also declares the job layer, the kalyx adapter and the
/// control crates.
fn valid_with_controls() -> Files {
    let crates: Vec<Spec> = CRATES.iter().chain(&CONTROL_CRATES).copied().collect();
    let mut files = valid_of(&crates);
    for (name, dir) in [
        ("kosmo-jobs", "jobs"),
        ("kosmo-math-kalyx", "math-kalyx"),
        ("kosmo-controls", "controls"),
        ("kosmo-math-controls", "math-controls"),
    ] {
        declare(
            &mut files,
            "framework",
            &format!("{name} = {{ path = \"{dir}\", version = \"=0.1.0-dev.1\" }}"),
        );
    }
    append(
        &mut files,
        "framework/ui/Cargo.toml",
        "kosmo-math-model.workspace = true\n",
    );
    files
}

/// The problems of the valid layout with the control crates after
/// `change`.
fn controls_with(change: impl FnOnce(&mut Files)) -> Vec<String> {
    let mut files = valid_with_controls();
    change(&mut files);
    check(&tree(&files), &ALL)
}

/// The problem of an entry of the math controls through which they reach
/// the job layer, the kalyx adapter or kalyx along `path`.
fn reaches(entry: &str, path: &str) -> String {
    format!(
        "framework/math-controls/Cargo.toml: {entry}: the math controls kosmo-math-controls may not depend on kosmo-jobs, kosmo-math-kalyx or the package kalyx, directly or through other crates: {path}"
    )
}

/// The problems of the valid layout with the layout engine, as in this
/// repository, after `change`.
fn layout_engine_after(change: impl FnOnce(&mut Files)) -> Vec<String> {
    let engine: Spec = (
        "kosmo-math-layout",
        "framework",
        "F0",
        "same-layer = [\"kosmo-math-model\"]\ndeterministic = true\n",
        &["kosmo-math-model", "kosmo-types"],
    );
    let crates: Vec<Spec> = CRATES.iter().copied().chain([engine]).collect();
    let mut files = valid_of(&crates);
    declare(
        &mut files,
        "framework",
        "kosmo-jobs = { path = \"jobs\", version = \"=0.1.0-dev.1\" }",
    );
    change(&mut files);
    check(&tree(&files), &ALL)
}

/// The same after `more` is appended to the manifest of the engine.
fn layout_engine_with(more: &str) -> Vec<String> {
    layout_engine_after(|files| append(files, "framework/math-layout/Cargo.toml", more))
}

#[test]
fn the_layout_engine_may_depend_on_the_math_model_and_the_shared_types() {
    assert_eq!(layout_engine_with(""), Vec::<String>::new());
}

#[test]
fn rejects_a_higher_layer_in_the_dependencies_of_the_layout_engine() {
    let found = layout_engine_with("kosmo-ui.workspace = true\n");
    assert_eq!(
        found,
        [
            "framework/math-layout/Cargo.toml: [dependencies] kosmo-ui: a crate of layer F0 may not depend on kosmo-ui of the higher layer F1"
        ]
    );
}

#[test]
fn rejects_kalyx_in_the_dependencies_of_the_layout_engine() {
    let found = layout_engine_with("kalyx.workspace = true\n");
    assert_eq!(
        found,
        [
            "framework/math-layout/Cargo.toml: [dependencies] kalyx: declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare",
            "framework/math-layout/Cargo.toml: [dependencies] kalyx: the layout engine kosmo-math-layout may not depend on kosmo-jobs, kosmo-math-kalyx or the package kalyx, directly or through other crates: kosmo-math-layout -> kalyx",
        ]
    );
}

#[test]
fn rejects_the_job_layer_in_the_dependencies_of_the_layout_engine() {
    // The job layer is in the same layer. Listing it in `same-layer` would
    // remove the first of the problems, but not the second.
    let found = layout_engine_with("kosmo-jobs.workspace = true\n");
    assert_eq!(
        found,
        [
            "framework/math-layout/Cargo.toml: [dependencies] kosmo-jobs: kosmo-jobs is in the same layer F0 and is not listed in same-layer of kosmo-math-layout",
            "framework/math-layout/Cargo.toml: [dependencies] kosmo-jobs: the layout engine kosmo-math-layout may not depend on kosmo-jobs, kosmo-math-kalyx or the package kalyx, directly or through other crates: kosmo-math-layout -> kosmo-jobs",
        ]
    );
}

#[test]
fn rejects_kalyx_reached_by_the_layout_engine_through_the_math_model() {
    let found = layout_engine_after(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\nkalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/math-layout/Cargo.toml: [dependencies] kosmo-math-model: the layout engine kosmo-math-layout may not depend on kosmo-jobs, kosmo-math-kalyx or the package kalyx, directly or through other crates: kosmo-math-layout -> kosmo-math-model -> kalyx",
            "framework/math-model/Cargo.toml: [dependencies] kalyx: declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare",
        ]
    );
}

#[test]
fn the_layout_engine_is_marked_as_on_the_deterministic_path() {
    let found = layout_engine_after(|files| {
        edit(
            files,
            TABLE,
            "same-layer = [\"kosmo-math-model\"]\ndeterministic = true\n",
            "same-layer = [\"kosmo-math-model\"]\n",
        );
    });
    assert_eq!(
        found,
        [
            "layout.toml: crates.kosmo-math-layout: must set deterministic = true; the architecture puts it on the deterministic path"
        ]
    );
}

/// The problem of an entry of the basic controls that names a math crate.
fn names_a_math_crate(entry: &str) -> String {
    format!(
        "framework/controls/Cargo.toml: {entry}: the basic controls kosmo-controls may not depend directly on a crate whose name starts with kosmo-math-; they reach the versions of kosmo-math-model through kosmo-ui"
    )
}

#[test]
fn the_basic_controls_may_reach_the_math_model_through_the_framework_core() {
    // kosmo-controls -> kosmo-ui -> kosmo-math-model, and the math
    // controls on both.
    let files = valid_with_controls();
    assert!(files["framework/controls/Cargo.toml"].contains("kosmo-ui.workspace = true"));
    assert!(files["framework/ui/Cargo.toml"].contains("kosmo-math-model.workspace = true"));
    assert_eq!(check(&tree(&files), &ALL), Vec::<String>::new());
}

#[test]
fn rejects_the_job_layer_in_the_dependencies_of_the_math_controls() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "kosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [reaches(
            "[dependencies] kosmo-jobs",
            "kosmo-math-controls -> kosmo-jobs"
        )]
    );
}

#[test]
fn rejects_the_kalyx_adapter_in_the_dependencies_of_the_math_controls() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "kosmo-math-kalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [reaches(
            "[dependencies] kosmo-math-kalyx",
            "kosmo-math-controls -> kosmo-math-kalyx"
        )]
    );
}

#[test]
fn rejects_a_math_crate_declared_by_the_basic_controls_for_tests_or_a_target() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/controls/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-math-model.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [names_a_math_crate("[dev-dependencies] kosmo-math-model")]
    );
    let found = controls_with(|files| {
        append(
            files,
            "framework/controls/Cargo.toml",
            "\n[target.'cfg(unix)'.dependencies]\nkosmo-math-kalyx = { workspace = true, optional = true }\n",
        );
    });
    assert_eq!(
        found,
        [names_a_math_crate(
            "[target.'cfg(unix)'.dependencies] kosmo-math-kalyx"
        )]
    );
}

#[test]
fn rejects_the_job_layer_reached_by_the_math_controls_through_the_basic_controls() {
    let found = controls_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/math-controls\"\n",
            "path = \"framework/math-controls\"\nsame-layer = [\"kosmo-controls\"]\n",
        );
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "kosmo-controls.workspace = true\n",
        );
        append(
            files,
            "framework/controls/Cargo.toml",
            "kosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [reaches(
            "[dependencies] kosmo-controls",
            "kosmo-math-controls -> kosmo-controls -> kosmo-jobs"
        )]
    );
}

#[test]
fn the_math_controls_reach_through_optional_and_build_dependencies_but_not_dev_ones() {
    // An optional dependency of the framework core counts, and so does a
    // build dependency.
    for table in ["", "\n[build-dependencies]\n"] {
        let found = controls_with(|files| {
            append(
                files,
                "framework/ui/Cargo.toml",
                &format!("{table}kosmo-jobs = {{ workspace = true, optional = true }}\n"),
            );
        });
        assert_eq!(
            found,
            [reaches(
                "[dependencies] kosmo-ui",
                "kosmo-math-controls -> kosmo-ui -> kosmo-jobs"
            )],
            "{table:?}"
        );
    }
    // Cargo does not build the dev-dependencies of a dependency, but the
    // math controls' own dev-dependencies count.
    let found = controls_with(|files| {
        append(
            files,
            "framework/ui/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
    let found = controls_with(|files| {
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [reaches(
            "[dev-dependencies] kosmo-jobs",
            "kosmo-math-controls -> kosmo-jobs"
        )]
    );
}

#[test]
fn rejects_kalyx_declared_by_the_math_controls_under_both_rules() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/math-controls/Cargo.toml: [dependencies] kalyx: declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare".to_string(),
            reaches("[dependencies] kalyx", "kosmo-math-controls -> kalyx"),
        ]
    );
}

#[test]
fn rejects_a_math_crate_in_the_build_dependencies_of_the_basic_controls() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/controls/Cargo.toml",
            "\n[build-dependencies]\nkosmo-math-model.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [names_a_math_crate("[build-dependencies] kosmo-math-model")]
    );
}

#[test]
fn rejects_a_math_crate_in_the_dependencies_of_the_basic_controls() {
    let found = controls_with(|files| {
        append(
            files,
            "framework/controls/Cargo.toml",
            "kosmo-math-model.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [names_a_math_crate("[dependencies] kosmo-math-model")]
    );
}

#[test]
fn reports_the_whole_shortest_path_from_each_entry_of_the_math_controls() {
    let found = controls_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/math-controls\"\n",
            "path = \"framework/math-controls\"\nsame-layer = [\"kosmo-controls\"]\n",
        );
        append(
            files,
            "framework/math-controls/Cargo.toml",
            "kosmo-controls.workspace = true\n",
        );
        append(
            files,
            "framework/ui/Cargo.toml",
            "kosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            reaches(
                "[dependencies] kosmo-controls",
                "kosmo-math-controls -> kosmo-controls -> kosmo-ui -> kosmo-jobs"
            ),
            reaches(
                "[dependencies] kosmo-ui",
                "kosmo-math-controls -> kosmo-ui -> kosmo-jobs"
            ),
        ]
    );
}

/// The problem of `form`, a colour or a length written as a literal at
/// `place` in the math controls or the calculator.
fn writes_a_literal(place: &str, form: &str) -> String {
    format!(
        "{place}: forbidden `{form}`; colours and sizes come from design tokens, and CONVERSIONS in xtask/src/layout/tokens.rs lists each literal that only converts between pixels and units, for one use"
    )
}

#[test]
fn rejects_a_literal_colour_in_the_basic_controls() {
    let path = "framework/controls/src/lib.rs";
    let found = controls_with(|files| {
        append(
            files,
            path,
            "fn f() { let _ = kosmo_render::Color::opaque(1, 2, 3); }\n",
        );
    });
    assert_eq!(
        found,
        [format!(
            "{path}:2: forbidden `Color::opaque` in control source; basic controls must read colours and sizes from design tokens"
        )]
    );
}

#[test]
fn rejects_a_literal_colour_in_the_math_controls() {
    let path = "framework/math-controls/src/lib.rs";
    let found = controls_with(|files| {
        append(
            files,
            path,
            "fn f() { let _ = kosmo_render::Color::opaque(1, 2, 3); }\n",
        );
    });
    assert_eq!(
        found,
        [writes_a_literal(&format!("{path}:2"), "Color::opaque")]
    );
}

#[test]
fn rejects_a_literal_length_in_the_calculator() {
    let path = "desktop/calc/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            path,
            "fn f() { let _ = kosmo_types::Fx::from_pixels(12); }\n",
        );
    });
    assert_eq!(
        found,
        [writes_a_literal(
            &format!("{path}:2"),
            "Fx::from_pixels(12)"
        )]
    );
}

#[test]
fn a_core_library_may_not_use_standard_io() {
    let found = problems_with(|files| append(files, RENDER_LIB, "use std::io::stdin;\n"));
    assert_eq!(
        found,
        [
            "framework/render/src/lib.rs:2: the core library kosmo-render may not use std::io; only a crate registered for the platform category standard-streams may"
        ]
    );
}

#[test]
fn rejects_a_crate_directory_that_keeps_the_prefix() {
    let found = problems_with(|files| {
        move_crate(files, "framework/render", "framework/kosmo-render");
        edit(
            files,
            "framework/Cargo.toml",
            "\"jobs\", \"render\"",
            "\"jobs\", \"kosmo-render\"",
        );
        edit(
            files,
            "framework/Cargo.toml",
            "path = \"render\"",
            "path = \"kosmo-render\"",
        );
    });
    assert_eq!(
        found,
        [
            "layout.toml: crates.kosmo-render: the crate belongs in the directory framework/render, its name without the prefix kosmo-, not framework/kosmo-render"
        ]
    );
}

// The layout table itself.

#[test]
fn a_table_that_does_not_parse_leaves_only_the_checks_without_a_table() {
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "layer = \"S2\"\nexport = false\npure-core = false\n",
            "layer = \"S2\"\nexport = false\npure_core = false\n",
        );
        files.insert("Cargo.toml".to_string(), "[workspace]\n".to_string());
    });
    assert_problems(
        &found,
        &[
            "unknown field `pure_core`",
            "Cargo.toml: the repository root has no Cargo.toml",
        ],
    );
    assert!(found[1].starts_with("layout.toml:"), "{found:#?}");
}

#[test]
fn rejects_unknown_and_repeated_layers() {
    let unknown = problems_with(|files| {
        edit(files, TABLE, "layer = \"S2\"", "layer = \"S9\"");
    });
    assert_eq!(unknown, ["layout.toml: crates.kosmo: unknown layer S9"]);
    let repeated = problems_with(|files| {
        edit(
            files,
            TABLE,
            "    { id = \"D1\", name = \"pure core\" },\n",
            "    { id = \"D1\", name = \"pure core\" },\n    { id = \"D0\", name = \"again\" },\n",
        );
    });
    assert_eq!(
        repeated,
        ["layout.toml: workspaces.display: layer D0 is defined twice"]
    );
}

#[test]
fn rejects_crate_paths_outside_their_workspace_or_shared() {
    let outside = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"desktop/kosmo\"\n",
            "path = \"framework/kosmo\"\n",
        );
    });
    assert_eq!(
        outside,
        ["layout.toml: crates.kosmo: the path framework/kosmo is not inside the workspace desktop"]
    );
    let shared = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/render\"\n",
            "path = \"framework/math-model\"\n",
        );
    });
    assert_problems(
        &shared,
        &[
            "layout.toml: crates.kosmo-math-model and crates.kosmo-render share the path framework/math-model",
            "layout.toml: crates.kosmo-render: the crate belongs in the directory framework/render, its name without the prefix kosmo-, not framework/math-model",
        ],
    );
}

#[test]
fn a_crate_directory_is_its_name_without_the_prefix() {
    for (name, directory) in [
        ("kosmo-types", "types"),
        ("kosmo-math-kalyx", "math-kalyx"),
        ("kosmo", "kosmo"),
        ("kosmonaut", "kosmonaut"),
        ("kosmo-kosmo-ui", "kosmo-ui"),
        ("extra-kosmo-ui", "extra-kosmo-ui"),
        ("Kosmo-ui", "Kosmo-ui"),
    ] {
        assert_eq!(directory_name(name), directory, "{name}");
    }
}

#[test]
fn rejects_a_crate_directory_other_than_the_one_its_name_gives() {
    let program = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"desktop/kosmo\"\n",
            "path = \"desktop/program\"\n",
        );
    });
    assert_eq!(
        program,
        [
            "layout.toml: crates.kosmo: the crate belongs in the directory desktop/kosmo, its name, not desktop/program"
        ]
    );
    let renamed = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/render\"\n",
            "path = \"framework/renderer\"\n",
        );
    });
    assert_eq!(
        renamed,
        [
            "layout.toml: crates.kosmo-render: the crate belongs in the directory framework/render, its name without the prefix kosmo-, not framework/renderer"
        ]
    );
    // The directory is the last part of the path, also below a subdirectory
    // of the workspace, and its case counts.
    for (path, directory) in [
        ("framework/extra/kosmo-render", "framework/extra/render"),
        ("framework/Render", "framework/render"),
    ] {
        let found = problems_with(|files| {
            edit(
                files,
                TABLE,
                "path = \"framework/render\"\n",
                &format!("path = \"{path}\"\n"),
            );
        });
        assert_eq!(
            found,
            [format!(
                "layout.toml: crates.kosmo-render: the crate belongs in the directory {directory}, its name without the prefix kosmo-, not {path}"
            )]
        );
    }
    // A path without a parent directory is only outside its workspace.
    for path in ["", "desktop"] {
        let found = problems_with(|files| {
            edit(
                files,
                TABLE,
                "path = \"desktop/kosmo\"\n",
                &format!("path = \"{path}\"\n"),
            );
        });
        assert_eq!(
            found,
            [format!(
                "layout.toml: crates.kosmo: the path {path} is not inside the workspace desktop"
            )]
        );
    }
}

#[test]
fn a_wrong_crate_directory_is_reported_with_the_other_problems_of_the_table() {
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"display/scene\"\n",
            "path = \"display/kosmo-scene\"\n",
        );
        edit(
            files,
            TABLE,
            "provisional = \"until the protocol is reviewed\"\n",
            "provisional = \"\"\n",
        );
        edit(
            files,
            TABLE,
            "path = \"framework/render\"\n",
            "path = \"framework/render/\"\n",
        );
    });
    // The table is not consistent, so the crates are not checked further;
    // a path that is not normalized is not checked for its directory.
    assert_problems(
        &found,
        &[
            "layout.toml: crates.kosmo-scene: the crate belongs in the directory display/scene, its name without the prefix kosmo-, not display/kosmo-scene",
            "layout.toml: crates.kosmo-proto: the provisional condition is empty",
            "layout.toml: crates.kosmo-render: the path framework/render/ is not a normalized path inside the repository",
        ],
    );
}

#[test]
fn only_the_last_part_of_a_crate_path_is_its_directory() {
    let found = problems_with(|files| {
        move_crate(files, "framework/render", "framework/extra/render");
        edit(
            files,
            "framework/Cargo.toml",
            "\"jobs\", \"render\"",
            "\"jobs\", \"extra/render\"",
        );
        edit(
            files,
            "framework/Cargo.toml",
            "path = \"render\"",
            "path = \"extra/render\"",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn rejects_unknown_workspaces_empty_conditions_and_outside_allowlists() {
    let found = problems_with(|files| {
        edit(files, TABLE, "uses = []\n", "uses = [\"dispaly\"]\n");
        edit(
            files,
            TABLE,
            "provisional = \"until the protocol is reviewed\"\n",
            "provisional = \"\"\n",
        );
        edit(
            files,
            TABLE,
            "lock-allowlist = \"display/allowlist.toml\"\n",
            "lock-allowlist = \"display-allowlist.toml\"\n",
        );
    });
    assert_problems(
        &found,
        &[
            "layout.toml: workspaces.display: uses names the unknown workspace dispaly",
            "layout.toml: crates.kosmo-proto: the provisional condition is empty",
            "layout.toml: workspaces.display: the lock-allowlist display-allowlist.toml is not inside display/",
        ],
    );
    let blank = problems_with(|files| {
        edit(
            files,
            TABLE,
            "provisional = \"until the protocol is reviewed\"\n",
            "provisional = \" \"\n",
        );
    });
    assert_eq!(
        blank,
        ["layout.toml: crates.kosmo-proto: the provisional condition is empty"]
    );
}

#[test]
fn table_paths_are_normalized() {
    for path in [
        "./framework",
        "/framework",
        "framework/",
        "desktop/../framework",
    ] {
        let found = desktop_only_with(|files| {
            edit(
                files,
                TABLE,
                "path = \"framework\"\n",
                &format!("path = \"{path}\"\n"),
            );
        });
        assert_eq!(
            found,
            [format!(
                "layout.toml: workspaces.framework: the path {path} is not a normalized path inside the repository"
            )]
        );
    }
    let krate = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"desktop/kosmo\"\n",
            "path = \"desktop/../desktop/kosmo\"\n",
        );
    });
    assert_eq!(
        krate,
        [
            "layout.toml: crates.kosmo: the path desktop/../desktop/kosmo is not a normalized path inside the repository"
        ]
    );
    let allowlist = problems_with(|files| {
        edit(
            files,
            TABLE,
            "lock-allowlist = \"display/allowlist.toml\"\n",
            "lock-allowlist = \"display/./allowlist.toml\"\n",
        );
    });
    assert_eq!(
        allowlist,
        [
            "layout.toml: workspaces.display: the lock-allowlist display/./allowlist.toml is not a normalized path inside the repository"
        ]
    );
}

#[test]
fn the_table_keeps_the_rules_of_the_source_layout() {
    let uses = problems_with(|files| {
        edit(files, TABLE, "uses = []\n", "uses = [\"framework\"]\n");
    });
    assert_eq!(
        uses,
        [
            "layout.toml: workspaces.display: uses must be []; the source layout fixes the directions between the workspaces"
        ]
    );
    let marks = problems_with(|files| {
        edit(
            files,
            TABLE,
            "\"conformance tests\", publish = false",
            "\"conformance tests\"",
        );
        edit(
            files,
            TABLE,
            "\"first-party applications\", facade-only = true",
            "\"first-party applications\"",
        );
    });
    assert_problems(
        &marks,
        &[
            "layout.toml: workspaces.display: the source layout requires layer D4 with publish = false",
            "layout.toml: workspaces.desktop: the source layout requires layer S1 with facade-only = true",
        ],
    );
    let targets = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"desktop\"\nuses = [\"framework\"]\ntargets = [\"aarch64-unknown-linux-gnu\", \"aarch64-apple-darwin\"]\n",
            "path = \"desktop\"\nuses = [\"framework\"]\ntargets = []\n",
        );
        edit(
            files,
            TABLE,
            "path = \"xtask\"\ntargets = [\"aarch64-unknown-linux-gnu\", \"aarch64-apple-darwin\"]\n",
            "path = \"xtask\"\ntargets = [\"aarch64-apple-darwin\", \"aarch64-apple-darwin\"]\n",
        );
    });
    assert_problems(
        &targets,
        &[
            "layout.toml: workspaces.desktop: targets lists no target platform",
            "layout.toml: tools.xtask: targets lists aarch64-apple-darwin twice",
        ],
    );
}

#[test]
fn the_table_keeps_the_layers_of_the_source_layout_in_order() {
    let rule = "the source layout fixes the layers and their order";
    let removed = problems_with(|files| {
        edit(
            files,
            TABLE,
            "    { id = \"D2\", name = \"server libraries\" },\n",
            "",
        );
    });
    assert_eq!(
        removed,
        [format!(
            "layout.toml: workspaces.display: the layers must be D0, D1, D2, D3, D4, from the lowest; {rule}"
        )]
    );
    let swapped = problems_with(|files| {
        edit(
            files,
            TABLE,
            "    { id = \"F1\", name = \"core, adapters and backends\" },\n    { id = \"F2\", name = \"controls\" },\n",
            "    { id = \"F2\", name = \"controls\" },\n    { id = \"F1\", name = \"core, adapters and backends\" },\n",
        );
    });
    assert_eq!(
        swapped,
        [format!(
            "layout.toml: workspaces.framework: the layers must be F0, F1, F2, F3, F4, from the lowest; {rule}"
        )]
    );
    // The marks of a layer are checked once the layers are right.
    let desktop = desktop_only_with(|files| {
        edit(
            files,
            TABLE,
            "    { id = \"S1\", name = \"first-party applications\", facade-only = true },\n    { id = \"S2\", name = \"the program kosmo\" },\n",
            "    { id = \"S2\", name = \"the program kosmo\" },\n    { id = \"S1\", name = \"first-party applications\" },\n",
        );
    });
    assert_eq!(
        desktop,
        [format!(
            "layout.toml: workspaces.desktop: the layers must be S0, S1, S2, from the lowest; {rule}"
        )]
    );
    let program = desktop_only_with(|files| {
        edit(files, TABLE, "layer = \"S2\"", "layer = \"S1\"");
    });
    assert_eq!(
        program,
        [
            "layout.toml: crates.kosmo: the program crate kosmo belongs in layer S2, the layer of the program, not S1"
        ]
    );
}

#[test]
fn a_table_that_is_not_a_regular_file_is_reported_as_such() {
    let mut tree = tree(&valid());
    tree.insert(TABLE, Entry::Symlink("other.toml".to_string()));
    assert_eq!(
        check(&tree, &ALL),
        ["layout.toml: not a UTF-8 regular file; the layout step reads it"]
    );
}

// Workspace roots.

#[test]
fn rejects_a_manifest_at_the_repository_root() {
    let found = problems_with(|files| {
        files.insert(
            "Cargo.toml".to_string(),
            "[workspace]\nmembers = [\"desktop/kosmo\"]\n".to_string(),
        );
    });
    assert_eq!(
        found,
        ["Cargo.toml: the repository root has no Cargo.toml; each workspace has its own root"]
    );
}

#[test]
fn a_workspace_with_crates_needs_a_virtual_root() {
    let missing = problems_with(|files| {
        files.remove("desktop/Cargo.toml");
    });
    assert_eq!(
        missing,
        ["desktop/Cargo.toml: missing; the workspace desktop has crates in the layout table"]
    );
    let package = problems_with(|files| {
        files.insert(
            "desktop/Cargo.toml".to_string(),
            "[package]\nname = \"desktop\"\nversion = \"0.1.0-dev.1\"\n".to_string(),
        );
    });
    assert_problems(
        &package,
        &[
            "desktop/Cargo.toml: the workspace root must declare [workspace]",
            "desktop/Cargo.toml: the workspace root must not declare [package]",
        ],
    );
}

#[test]
fn workspaces_do_not_contain_one_another_or_the_root() {
    for (path, expected) in [
        (
            "desktop/fw",
            "layout.toml: workspaces.framework: the workspace framework lies inside the workspace desktop",
        ),
        (
            "",
            "layout.toml: workspaces.framework: the path of the workspace framework is the repository root",
        ),
        (
            "xtask/framework",
            "layout.toml: workspaces.framework: the workspace framework lies inside xtask/",
        ),
    ] {
        let found = desktop_only_with(|files| {
            edit(
                files,
                TABLE,
                "path = \"framework\"\n",
                &format!("path = \"{path}\"\n"),
            );
            let allowlist = repo::join(path, "allowlist.toml").unwrap_or_default();
            edit(
                files,
                TABLE,
                "lock-allowlist = \"framework/allowlist.toml\"\n",
                &format!("lock-allowlist = \"{allowlist}\"\n"),
            );
        });
        assert_eq!(found, [expected]);
    }
}

#[test]
fn a_workspace_without_crates_has_no_root_manifest() {
    let found = desktop_only_with(|files| {
        files.insert(
            "framework/Cargo.toml".to_string(),
            "[workspace]\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            "framework/Cargo.toml: the workspace framework has no crate in the layout table, so it has no root manifest yet"
        ]
    );
}

#[test]
fn only_workspace_roots_have_a_lock_file() {
    let found = problems_with(|files| {
        files.remove("desktop/Cargo.lock");
        files.insert(
            "desktop/kosmo/Cargo.lock".to_string(),
            "version = 4\n".to_string(),
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.lock: missing",
            "desktop/kosmo/Cargo.lock: only workspace roots have a Cargo.lock",
        ],
    );
}

// The shape of the workspace roots.

#[test]
fn a_root_uses_resolver_3_and_keeps_overflow_checks() {
    let found = problems_with(|files| {
        edit(
            files,
            "desktop/Cargo.toml",
            "resolver = \"3\"",
            "resolver = \"2\"",
        );
        append(
            files,
            "desktop/Cargo.toml",
            "\n[profile.dev]\noverflow-checks = false\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace] resolver must be \"3\"",
            "desktop/Cargo.toml: [profile.dev] may not set overflow-checks = false",
        ],
    );
}

#[test]
fn a_root_denies_the_lints_for_members_that_inherit_them() {
    let found = problems_with(|files| {
        edit(files, "desktop/Cargo.toml", "unwrap_used = \"deny\"\n", "");
        edit(
            files,
            "desktop/shell/Cargo.toml",
            "\n[lints]\nworkspace = true\n",
            "",
        );
        edit(
            files,
            "desktop/Cargo.toml",
            "resolver = \"3\"\n",
            "resolver = \"3\"\nexclude = [\"old\"]\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.lints.clippy] unwrap_used must be \"deny\"",
            "desktop/shell/Cargo.toml: must set [lints] workspace = true",
            "desktop/Cargo.toml: the workspace root may not have workspace.exclude",
        ],
    );
}

#[test]
fn no_profile_setting_turns_off_overflow_checks() {
    let found = problems_with(|files| {
        append(
            files,
            "desktop/Cargo.toml",
            "\n[profile.release.package.kosmo]\noverflow-checks = false\n\n[profile.release.package.\"*\"]\noverflow-checks = false\n\n[profile.dev.build-override]\noverflow-checks = false\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [profile.release.package.kosmo] may not set overflow-checks = false",
            "desktop/Cargo.toml: [profile.release.package.\"*\"] may not set overflow-checks = false",
            "desktop/Cargo.toml: [profile.dev.build-override] may not set overflow-checks = false",
        ],
    );
}

#[test]
fn the_denied_lints_may_be_forbidden_but_not_lowered() {
    let forbidden = problems_with(|files| {
        edit(
            files,
            "desktop/Cargo.toml",
            "unwrap_used = \"deny\"\n",
            "unwrap_used = \"forbid\"\n",
        );
    });
    assert_eq!(forbidden, Vec::<String>::new());
    let lowered = problems_with(|files| {
        append(
            files,
            "desktop/Cargo.toml",
            "\n[workspace.lints.clippy.restriction]\nlevel = \"allow\"\npriority = 1\n",
        );
    });
    assert_eq!(
        lowered,
        [
            "desktop/Cargo.toml: [workspace.lints.clippy] restriction may not be \"allow\"; the group holds the denied lints"
        ]
    );
}

#[test]
fn the_determinism_lints_are_denied_and_their_groups_not_lowered() {
    let found = problems_with(|files| {
        edit(
            files,
            "framework/Cargo.toml",
            "disallowed_methods = \"deny\"\n",
            "disallowed_methods = \"warn\"\n",
        );
        edit(
            files,
            "display/Cargo.toml",
            "disallowed_types = \"deny\"\n",
            "",
        );
        append(
            files,
            "desktop/Cargo.toml",
            "\n[workspace.lints.clippy.style]\nlevel = \"allow\"\npriority = 1\n",
        );
        edit(
            files,
            "framework/Cargo.toml",
            "[workspace.lints.clippy]\n",
            "[workspace.lints.clippy]\nall = \"warn\"\n",
        );
    });
    assert_problems(
        &found,
        &[
            "framework/Cargo.toml: [workspace.lints.clippy] disallowed_methods must be \"deny\" or \"forbid\"",
            "display/Cargo.toml: [workspace.lints.clippy] disallowed_types must be \"deny\" or \"forbid\"",
            "desktop/Cargo.toml: [workspace.lints.clippy] style may not be \"allow\"; the group holds the denied lints",
            "framework/Cargo.toml: [workspace.lints.clippy] all may not be \"warn\"; the group holds the denied lints",
        ],
    );
}

#[test]
fn a_lint_key_with_a_hyphen_or_a_former_name_is_reported() {
    let found = problems_with(|files| {
        edit(
            files,
            "framework/Cargo.toml",
            "[workspace.lints.clippy]\n",
            "[workspace.lints.clippy]\ndisallowed-methods = \"allow\"\n",
        );
        edit(
            files,
            "display/Cargo.toml",
            "[workspace.lints.clippy]\n",
            "[workspace.lints.clippy]\ndisallowed_type = \"allow\"\n",
        );
        append(
            files,
            "desktop/Cargo.toml",
            "\n[workspace.lints.clippy.unwrap-used]\nlevel = \"allow\"\npriority = 1\n",
        );
        edit(
            files,
            "desktop/Cargo.toml",
            "[workspace.lints.clippy]\n",
            "[workspace.lints.clippy]\noption_unwrap_used = \"allow\"\n",
        );
    });
    let message = |manifest: &str, key: &str| {
        format!(
            "{manifest}: [workspace.lints.clippy] {key}: lints are written with _ and under their current names; Clippy reads - as _ and a former name as the current one, so the key could set a lint of the table a second time"
        )
    };
    assert_problems(
        &found,
        &[
            message("framework/Cargo.toml", "disallowed-methods").as_str(),
            message("display/Cargo.toml", "disallowed_type").as_str(),
            message("desktop/Cargo.toml", "unwrap-used").as_str(),
            message("desktop/Cargo.toml", "option_unwrap_used").as_str(),
        ],
    );
}

// Members.

#[test]
fn every_crate_of_the_table_has_a_manifest_with_its_name() {
    let untracked = problems_with(|files| {
        files.remove("desktop/calc/Cargo.toml");
    });
    assert_eq!(
        untracked,
        ["desktop/calc/Cargo.toml: is not tracked; the layout table lists the crate kosmo-calc"]
    );
    let renamed = problems_with(|files| {
        edit(
            files,
            "desktop/calc/Cargo.toml",
            "name = \"kosmo-calc\"",
            "name = \"calc\"",
        );
    });
    assert_eq!(
        renamed,
        ["desktop/calc/Cargo.toml: the package is named calc, not kosmo-calc"]
    );
}

#[test]
fn a_crate_of_the_table_belongs_to_the_root_of_its_workspace() {
    // A workspace of its own would declare kalyx where the kalyx rule
    // does not look.
    let own = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[workspace]\n\n[workspace.dependencies]\nkalyx = \"=0.1.0\"\n",
        );
    });
    assert_eq!(
        own,
        [
            "framework/render/Cargo.toml: the crate kosmo-render may not declare [workspace]; it is a member of the root of its workspace"
        ]
    );
    let named = problems_with(|files| {
        edit(
            files,
            "framework/render/Cargo.toml",
            "publish = false\n",
            "publish = false\nworkspace = \"..\"\n",
        );
    });
    assert_eq!(
        named,
        [
            "framework/render/Cargo.toml: the crate kosmo-render may not set package.workspace; it is a member of the root of its workspace"
        ]
    );
}

#[test]
fn members_list_exactly_the_crates_of_the_workspace() {
    let missing = problems_with(|files| {
        edit(
            files,
            "desktop/Cargo.toml",
            "members = [\"shell\", \"calc\", \"kosmo\"]",
            "members = [\"shell\", \"kosmo\"]",
        );
    });
    assert_eq!(
        missing,
        [
            "desktop/Cargo.toml: members must be exactly the crates of the workspace in the layout table: calc, kosmo, shell"
        ]
    );
    let pattern = problems_with(|files| {
        edit(
            files,
            "desktop/Cargo.toml",
            "members = [\"shell\", \"calc\", \"kosmo\"]",
            "members = [\"*\"]",
        );
    });
    assert_eq!(
        pattern,
        ["desktop/Cargo.toml: members may not use patterns; list each crate"]
    );
}

#[test]
fn a_manifest_in_any_letter_case_must_be_a_crate_of_the_table() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/x/cargo.toml".to_string(),
            crate_manifest("kosmo-x", &[]),
        );
    });
    assert_eq!(
        found,
        ["desktop/x/cargo.toml: kosmo-x is not a crate of the layout table"]
    );
}

// The form of the manifests.

#[test]
fn members_inherit_external_dependencies() {
    let found = problems_with(|files| {
        append(files, "desktop/kosmo/Cargo.toml", "foo = \"=1.0.0\"\n");
    });
    assert_eq!(
        found,
        [
            "desktop/kosmo/Cargo.toml: [dependencies] foo: must be inherited with workspace = true from the workspace root"
        ]
    );
}

#[test]
fn external_versions_are_exact() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "a = \"1.2.3\"\nb = \"^1.2.3\"\nc = { version = \"=1.2\" }\nd = \"=1.2.3-rc.1+build.5\"",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] a: the version must be exact (=x.y.z), not 1.2.3",
            "desktop/Cargo.toml: [workspace.dependencies] b: the version must be exact (=x.y.z), not ^1.2.3",
            "desktop/Cargo.toml: [workspace.dependencies] c: the version must be exact (=x.y.z), not =1.2",
        ],
    );
}

#[test]
fn rejects_git_and_registry_sources() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "g = { git = \"https://example.org/g\", version = \"=1.0.0\" }\nr = { registry = \"other\", version = \"=1.0.0\" }",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] g: may not use git",
            "desktop/Cargo.toml: [workspace.dependencies] r: may not use registry",
        ],
    );
}

#[test]
fn rejects_patch_and_replace_sections() {
    let found = problems_with(|files| {
        append(
            files,
            "desktop/Cargo.toml",
            "\n[patch.crates-io]\nfoo = { path = \"vendor/foo\" }\n\n[replace]\n\"foo:1.0.0\" = { path = \"vendor/foo\" }\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [patch] is not allowed",
            "desktop/Cargo.toml: [replace] is not allowed",
        ],
    );
}

#[test]
fn internal_dependencies_have_the_common_version() {
    let found = problems_with(|files| {
        edit(
            files,
            "framework/Cargo.toml",
            "kosmo-render = { path = \"render\", version = \"=0.1.0-dev.1\" }",
            "kosmo-render = { path = \"render\" }",
        );
        edit(
            files,
            "framework/Cargo.toml",
            "kosmo-math-model = { path = \"math-model\", version = \"=0.1.0-dev.1\" }",
            "kosmo-math-model = { path = \"math-model\", version = \"=0.1.0\" }",
        );
    });
    assert_problems(
        &found,
        &[
            "framework/Cargo.toml: [workspace.dependencies] kosmo-render: an internal dependency must have version = \"=0.1.0-dev.1\"",
            "framework/Cargo.toml: [workspace.dependencies] kosmo-math-model: an internal dependency must have version = \"=0.1.0-dev.1\"",
        ],
    );
}

#[test]
fn paths_name_crates_of_the_table() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "docs = { path = \"../docs\", version = \"=0.1.0-dev.1\" }\ntasks = { path = \"../xtask\", version = \"=0.1.0-dev.1\" }",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] docs: the path ../docs is not a crate of the layout table",
            "desktop/Cargo.toml: [workspace.dependencies] tasks: the path ../xtask is not a crate of the layout table",
        ],
    );
}

#[test]
fn rejects_renamed_dependencies_and_underscore_keys() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "other = { version = \"=1.0.0\", package = \"real\" }",
        );
        append(
            files,
            "desktop/kosmo/Cargo.toml",
            "\n[dev_dependencies]\n\n[build_dependencies]\n\n[target.'cfg(unix)'.dev_dependencies]\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] other: may not rename a dependency",
            "desktop/kosmo/Cargo.toml: [dev_dependencies] is not allowed; write dev-dependencies",
            "desktop/kosmo/Cargo.toml: [build_dependencies] is not allowed; write build-dependencies",
            "desktop/kosmo/Cargo.toml: [target.'cfg(unix)'.dev_dependencies] is not allowed; write dev-dependencies",
        ],
    );
}

#[test]
fn tool_versions_are_exact() {
    let found = problems_with(|files| {
        edit(
            files,
            "xtask/Cargo.toml",
            "yaml-rust2 = { version = \"=0.13.0\", default-features = false }",
            "yaml-rust2 = \"0.13\"",
        );
    });
    assert_eq!(
        found,
        [
            "xtask/Cargo.toml: [dependencies] yaml-rust2: the version must be exact (=x.y.z), not 0.13"
        ]
    );
}

#[test]
fn crates_of_the_table_are_declared_only_with_their_path() {
    let found = problems_with(|files| {
        declare(files, "desktop", "kosmo-server = \"=0.1.0-dev.1\"");
        append(
            files,
            "desktop/shell/Cargo.toml",
            "kosmo-server.workspace = true\n",
        );
        append(files, "xtask/Cargo.toml", "kosmo = \"=0.1.0-dev.1\"\n");
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] kosmo-server: a crate of the layout table is declared with its path, not from a registry",
            "xtask/Cargo.toml: [dependencies] kosmo: xtask may not depend on crates of the layout table",
        ],
    );
}

/// The problems of the valid layout in which `kosmo-render` declares
/// skrifa, as an optional dependency when `optional` holds, and has the
/// feature table `features`. As for `kosmo-text` in this repository, other
/// packages may already turn on skrifa's `autohint_shaping`, so its
/// resolved features stay the same when a member turns it on.
fn external_features_with(features: &str, optional: bool) -> Vec<String> {
    problems_with(|files| {
        declare(
            files,
            "framework",
            "skrifa = { version = \"=0.49.0\", default-features = false, features = [\"libm\"] }",
        );
        let entry = if optional {
            "skrifa = { workspace = true, optional = true }"
        } else {
            "skrifa.workspace = true"
        };
        append(
            files,
            "framework/render/Cargo.toml",
            &format!("\n[features]\n{features}\n\n[dependencies]\n{entry}\n"),
        );
    })
}

#[test]
fn features_of_members_name_no_external_dependency() {
    let names = |feature: &str, value: &str| {
        format!(
            "framework/render/Cargo.toml: the feature {feature} names the external dependency skrifa in {value}; features of a member name only crates of the layout table, so that the features of external packages come only from declarations, which the allow entries compare"
        )
    };
    // A default feature and a feature that is off by default, each turning
    // on a feature of skrifa that its declaration leaves off.
    assert_eq!(
        external_features_with("default = [\"skrifa/autohint_shaping\"]", false),
        [names("default", "skrifa/autohint_shaping")]
    );
    assert_eq!(
        external_features_with("hint = [\"skrifa/autohint_shaping\"]", false),
        [names("hint", "skrifa/autohint_shaping")]
    );
    // The weak form, and the two forms that turn on an optional dependency.
    assert_eq!(
        external_features_with(
            "hint = [\"skrifa?/autohint_shaping\"]\nfonts = [\"dep:skrifa\"]",
            true
        ),
        [
            names("fonts", "dep:skrifa"),
            names("hint", "skrifa?/autohint_shaping"),
        ]
    );
    assert_eq!(
        external_features_with("fonts = [\"skrifa\"]", true),
        [names("fonts", "skrifa")]
    );
}

#[test]
fn features_of_members_name_no_external_dependency_of_any_table() {
    let names = |feature: &str, value: &str| {
        format!(
            "framework/render/Cargo.toml: the feature {feature} names the external dependency skrifa in {value}; features of a member name only crates of the layout table, so that the features of external packages come only from declarations, which the allow entries compare"
        )
    };
    let skrifa =
        "skrifa = { version = \"=0.49.0\", default-features = false, features = [\"libm\"] }";
    // skrifa between two other external dependencies, named by the second
    // value of a feature.
    let found = problems_with(|files| {
        declare(files, "framework", skrifa);
        declare(
            files,
            "framework",
            "libm = { version = \"=0.2.16\", default-features = false }",
        );
        declare(
            files,
            "framework",
            "vello_cpu = { version = \"=0.4.0\", default-features = false }",
        );
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[features]\nhint = []\ndefault = [\"hint\", \"skrifa/autohint_shaping\"]\n\n[dependencies]\nlibm.workspace = true\nskrifa.workspace = true\nvello_cpu.workspace = true\n",
        );
    });
    assert_eq!(found, [names("default", "skrifa/autohint_shaping")]);
    // skrifa in each of the other dependency tables.
    for table in [
        "[dev-dependencies]",
        "[build-dependencies]",
        "[target.'cfg(unix)'.dependencies]",
    ] {
        let found = problems_with(|files| {
            declare(files, "framework", skrifa);
            append(
                files,
                "framework/render/Cargo.toml",
                &format!(
                    "\n[features]\nhint = [\"skrifa/autohint_shaping\"]\n\n{table}\nskrifa.workspace = true\n"
                ),
            );
        });
        assert_eq!(found, [names("hint", "skrifa/autohint_shaping")], "{table}");
    }
}

#[test]
fn features_of_members_of_another_product_workspace_name_no_external_dependency() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "skrifa = { version = \"=0.49.0\", default-features = false, features = [\"libm\"] }",
        );
        append(
            files,
            "desktop/kosmo/Cargo.toml",
            "\n[features]\nhint = [\"skrifa/autohint_shaping\"]\n\n[target.'cfg(unix)'.dependencies]\nskrifa.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "desktop/kosmo/Cargo.toml: the feature hint names the external dependency skrifa in skrifa/autohint_shaping; features of a member name only crates of the layout table, so that the features of external packages come only from declarations, which the allow entries compare"
        ]
    );
}

#[test]
fn features_of_members_may_name_crates_of_the_table_and_their_own_features() {
    // A bare value that names a feature of the crate is that feature, also
    // when a dependency has the same name.
    let found = problems_with(|files| {
        declare(
            files,
            "framework",
            "skrifa = { version = \"=0.49.0\", default-features = false, features = [\"libm\"] }",
        );
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[features]\nskrifa = []\nhint = [\"skrifa\"]\n\n[dependencies]\nskrifa.workspace = true\n",
        );
        append(
            files,
            "framework/ui/Cargo.toml",
            "\n[features]\nhint = [\"kosmo-render/hint\", \"kosmo-types/x\", \"kosmo-render?/skrifa\"]\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

// Directions.

#[test]
fn same_layer_dependencies_are_listed_and_used() {
    let unlisted = problems_with(|files| {
        edit(files, TABLE, "same-layer = [\"kosmo-math-model\"]\n", "");
    });
    assert_eq!(
        unlisted,
        [
            "framework/jobs/Cargo.toml: [dependencies] kosmo-math-model: kosmo-math-model is in the same layer F0 and is not listed in same-layer of kosmo-jobs"
        ]
    );
    let unused = problems_with(|files| {
        edit(
            files,
            TABLE,
            "same-layer = [\"kosmo-math-model\"]\n",
            "same-layer = [\"kosmo-math-model\", \"kosmo-render\"]\n",
        );
    });
    assert_eq!(
        unused,
        [
            "layout.toml: crates.kosmo-jobs: lists kosmo-render in same-layer but does not depend on it"
        ]
    );
}

#[test]
fn other_workspaces_are_reached_only_through_export_crates() {
    let found = problems_with(|files| {
        declare(
            files,
            "framework",
            "kosmo-server = { path = \"../display/server\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "framework/ui/Cargo.toml",
            "kosmo-server.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/ui/Cargo.toml: [dependencies] kosmo-server: kosmo-server is not an export crate of the workspace display"
        ]
    );
}

#[test]
fn the_desktop_reaches_only_export_crates_of_the_framework() {
    for (dependency, path, expected) in [
        (
            "kosmo-ui",
            "../framework/ui",
            "desktop/calc/Cargo.toml: [dependencies] kosmo-ui: kosmo-ui is not an export crate of the workspace framework",
        ),
        (
            "kosmo-types",
            "../display/types",
            "desktop/calc/Cargo.toml: [dependencies] kosmo-types: crates of desktop may not depend on crates of display",
        ),
    ] {
        let found = problems_with(|files| {
            declare(
                files,
                "desktop",
                &format!("{dependency} = {{ path = \"{path}\", version = \"=0.1.0-dev.1\" }}"),
            );
            append(
                files,
                "desktop/calc/Cargo.toml",
                &format!("{dependency}.workspace = true\n"),
            );
        });
        assert_eq!(found, [expected]);
    }
}

#[test]
fn pure_core_crates_depend_only_on_pure_core_crates() {
    let found = problems_with(|files| {
        append(
            files,
            TABLE,
            "\n[crates.kosmo-d0]\npath = \"display/d0\"\nlayer = \"D0\"\nexport = false\npure-core = false\npublish = false\n",
        );
        edit(
            files,
            "display/Cargo.toml",
            "members = [",
            "members = [\"d0\", ",
        );
        declare(
            files,
            "display",
            "kosmo-d0 = { path = \"d0\", version = \"=0.1.0-dev.1\" }",
        );
        files.insert(
            "display/d0/Cargo.toml".to_string(),
            crate_manifest("kosmo-d0", &[]),
        );
        files.insert(
            "display/d0/src/lib.rs".to_string(),
            "#![forbid(unsafe_code)]\n//! A crate that is not pure core.\n".to_string(),
        );
        append(
            files,
            "display/scene/Cargo.toml",
            "kosmo-d0.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "display/scene/Cargo.toml: [dependencies] kosmo-d0: the pure-core crate kosmo-scene may depend only on pure-core crates; kosmo-d0 is not one"
        ]
    );
}

#[test]
fn rejects_a_cycle_through_a_dev_dependency() {
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-math-model]\npath = \"framework/math-model\"\nlayer = \"F0\"\nexport = false\npure-core = false\npublish = false\n",
            "[crates.kosmo-math-model]\npath = \"framework/math-model\"\nlayer = \"F0\"\nexport = false\npure-core = false\npublish = false\nsame-layer = [\"kosmo-jobs\"]\n",
        );
        declare(
            files,
            "framework",
            "kosmo-jobs = { path = \"jobs\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-jobs.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/jobs/Cargo.toml: the internal dependency graph has a cycle: kosmo-jobs -> kosmo-math-model -> kosmo-jobs"
        ]
    );
}

#[test]
fn target_and_build_dependencies_follow_the_directions() {
    for table in ["target.'cfg(unix)'.dev-dependencies", "build-dependencies"] {
        let found = problems_with(|files| {
            append(
                files,
                "framework/math-model/Cargo.toml",
                &format!("\n[{table}]\nkosmo-ui.workspace = true\n"),
            );
        });
        assert_eq!(
            found,
            [format!(
                "framework/math-model/Cargo.toml: [{table}] kosmo-ui: a crate of layer F0 may not depend on kosmo-ui of the higher layer F1"
            )]
        );
    }
}

#[test]
fn tools_have_no_path_dependencies() {
    let found = problems_with(|files| {
        append(
            files,
            "xtask/Cargo.toml",
            "kosmo = { path = \"../desktop/kosmo\" }\n",
        );
    });
    assert_eq!(
        found,
        ["xtask/Cargo.toml: [dependencies] kosmo: xtask may not have path dependencies"]
    );
}

// The repository boundary.

#[test]
fn rejects_krepi_packages() {
    let found = problems_with(|files| {
        declare(files, "desktop", "krepi-abi = \"=0.1.0\"");
        append(
            files,
            "desktop/shell/Cargo.toml",
            "krepi-abi.workspace = true\n",
        );
        append(files, "xtask/Cargo.toml", "krepi_sys = \"=0.1.0\"\n");
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] krepi-abi: kosmo does not depend on krepi: no package is named krepi or starts with krepi- or krepi_",
            "xtask/Cargo.toml: [dependencies] krepi_sys: kosmo does not depend on krepi: no package is named krepi or starts with krepi- or krepi_",
        ],
    );
}

#[test]
fn paths_leaving_the_repository_report_only_that() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "outside = { path = \"../../outside\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "xtask/Cargo.toml",
            "outside = { path = \"../../outside\" }\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/Cargo.toml: [workspace.dependencies] outside: the path ../../outside leaves the repository",
            "xtask/Cargo.toml: [dependencies] outside: the path ../../outside leaves the repository",
        ],
    );
}

#[test]
fn rejects_submodules() {
    let mut tree = tree(&valid());
    tree.insert("desktop/vendor", Entry::Submodule);
    assert_eq!(
        check(&tree, &ALL),
        ["desktop/vendor: submodules are not allowed"]
    );
}

#[test]
fn symbolic_links_stay_inside_their_workspace_or_the_repository() {
    let mut tree = tree(&valid());
    tree.insert(
        "desktop/kosmo/link",
        Entry::Symlink("../../framework".to_string()),
    );
    tree.insert("docs/out", Entry::Symlink("../../x".to_string()));
    tree.insert("docs/in", Entry::Symlink("../desktop".to_string()));
    assert_problems(
        &check(&tree, &ALL),
        &[
            "desktop/kosmo/link: the symbolic link to ../../framework leaves desktop/",
            "docs/out: the symbolic link to ../../x leaves the repository",
        ],
    );
}

#[test]
fn source_and_target_paths_stay_inside_their_workspace() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/kosmo/src/main.rs".to_string(),
            "#![forbid(unsafe_code)] fn main() {\n    let _ = include_str!(\n        \"../../../framework/notes.txt\"\n    );\n}\n#[path = \"../../../display/shared.rs\"]\nmod shared;\n".to_string(),
        );
        append(
            files,
            "desktop/kosmo/Cargo.toml",
            "\n[lib]\npath = \"../../framework/lib.rs\"\n",
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/kosmo/src/main.rs:3: the source path ../../../framework/notes.txt leaves desktop/",
            "desktop/kosmo/src/main.rs:6: the source path ../../../display/shared.rs leaves desktop/",
            "desktop/kosmo/Cargo.toml: the target path ../../framework/lib.rs leaves desktop/",
        ],
    );
}

#[test]
fn paths_in_cfg_attr_and_inline_modules_stay_inside_their_workspace() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/kosmo/src/main.rs".to_string(),
            "#[cfg_attr(unix, path = \"../../../display/shared.rs\")]\nmod shared;\nmod inline {\n    #[path = \"../../../../framework/x.rs\"]\n    mod x;\n}\n#![forbid(unsafe_code)] fn main() {}\n".to_string(),
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/kosmo/src/main.rs:1: the source path ../../../display/shared.rs leaves desktop/",
            "desktop/kosmo/src/main.rs:4: the source path ../../../../framework/x.rs leaves desktop/",
        ],
    );
}

#[test]
fn paths_behind_raw_identifiers_stay_inside_their_workspace() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/kosmo/src/main.rs".to_string(),
            "#[r#path = \"../../../display/shared.rs\"]\nmod shared;\n#[r#cfg_attr(unix, path = \"../../../display/other.rs\")]\nmod other;\nr#include!(\"../../../framework/code.rs\");\nconst S: &str = r#include_str!(\"../../../framework/notes.txt\");\n#![forbid(unsafe_code)] fn main() {}\n".to_string(),
        );
    });
    assert_problems(
        &found,
        &[
            "desktop/kosmo/src/main.rs:1: the source path ../../../display/shared.rs leaves desktop/",
            "desktop/kosmo/src/main.rs:3: the source path ../../../display/other.rs leaves desktop/",
            "desktop/kosmo/src/main.rs:5: the source path ../../../framework/code.rs leaves desktop/",
            "desktop/kosmo/src/main.rs:6: the source path ../../../framework/notes.txt leaves desktop/",
        ],
    );
}

#[test]
fn inner_paths_of_inline_modules_stay_inside_their_workspace() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/kosmo/src/main.rs".to_string(),
            "mod m {\n    #![path = \"../../../display\"]\n    mod n;\n}\nmod c {\n    #![cfg_attr(unix, path = \"../..\")]\n    #[path = \"../framework/x.rs\"]\n    mod x;\n}\n#![forbid(unsafe_code)] fn main() {}\n".to_string(),
        );
    });
    // The directory ../.. of c stays inside desktop/, but x.rs, read from
    // it, does not.
    assert_problems(
        &found,
        &[
            "desktop/kosmo/src/main.rs:2: the source path ../../../display leaves desktop/",
            "desktop/kosmo/src/main.rs:7: the source path ../framework/x.rs leaves desktop/",
        ],
    );
}

#[test]
fn paths_do_not_pass_through_symbolic_links() {
    let mut files = valid();
    files.insert(
        "desktop/kosmo/src/main.rs".to_string(),
        "const S: &str = include_str!(\"up/../../outside.txt\");\nconst A: &str = include_str!(\"/up/x.txt\");\nfn main() {}\n".to_string(),
    );
    append(
        &mut files,
        "desktop/kosmo/Cargo.toml",
        "\n[[bin]]\nname = \"other\"\npath = \"src/up/../other.rs\"\n",
    );
    edit(
        &mut files,
        "desktop/Cargo.toml",
        "kosmo-calc = { path = \"calc\"",
        "kosmo-calc = { path = \"kosmo/src/up/calc\"",
    );
    let mut tree = tree(&files);
    // The link itself stays inside desktop/.
    tree.insert("desktop/kosmo/src/up", Entry::Symlink("../..".to_string()));
    tree.insert(
        "desktop/kosmo/far",
        Entry::Symlink("src/up/../x".to_string()),
    );
    let rule = "passes through the symbolic link desktop/kosmo/src/up, which the layout step does not follow";
    assert_eq!(
        check(&tree, &ALL),
        [
            format!(
                "desktop/Cargo.toml: [workspace.dependencies] kosmo-calc: the path kosmo/src/up/calc {rule}"
            ),
            format!("desktop/kosmo/Cargo.toml: the target path src/up/../other.rs {rule}"),
            format!("desktop/kosmo/far: the symbolic link to src/up/../x {rule}"),
            format!("desktop/kosmo/src/main.rs:1: the source path up/../../outside.txt {rule}"),
            // An absolute path leaves the repository before any link.
            "desktop/kosmo/src/main.rs:2: the source path /up/x.txt leaves the repository"
                .to_string(),
        ]
    );
}

#[test]
fn manifest_paths_stay_inside_the_repository() {
    let found = problems_with(|files| {
        edit(
            files,
            "desktop/kosmo/Cargo.toml",
            "name = \"kosmo\"\n",
            "name = \"kosmo\"\nworkspace = \"../../../outside\"\nreadme = \"../../../outside/README.md\"\n",
        );
        edit(
            files,
            "desktop/Cargo.toml",
            "license = \"MIT\"\n",
            "license = \"MIT\"\nlicense-file = \"../../LICENSE\"\n",
        );
    });
    assert_problems(
        &found,
        &[
            // A crate of the table sets no package.workspace at all.
            "desktop/kosmo/Cargo.toml: the crate kosmo may not set package.workspace; it is a member of the root of its workspace",
            "desktop/kosmo/Cargo.toml: the path ../../../outside of package.workspace leaves the repository",
            "desktop/kosmo/Cargo.toml: the path ../../../outside/README.md of package.readme leaves the repository",
            "desktop/Cargo.toml: the path ../../LICENSE of workspace.package.license-file leaves the repository",
        ],
    );
}

#[test]
fn a_rust_file_that_is_not_rust_tokens_is_reported_with_its_line() {
    let found = problems_with(|files| {
        files.insert(
            "docs/example.rs".to_string(),
            "fn f() {}\nconst S: &str = \"open;\n".to_string(),
        );
    });
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0].starts_with("docs/example.rs:2: cannot be read as Rust tokens"),
        "{found:#?}"
    );
}

// The Cargo configuration.

#[test]
fn the_cargo_configuration_holds_only_the_xtask_alias() {
    let found = problems_with(|files| {
        append(
            files,
            CARGO_CONFIG,
            "b = \"build\"\n\n[build]\nrustflags = [\"-Ctarget-cpu=native\"]\n",
        );
    });
    assert_problems(
        &found,
        &[
            ".cargo/config.toml: may hold only [alias], not [build]",
            ".cargo/config.toml: may define only the alias xtask, not b",
        ],
    );
}

#[test]
fn there_is_no_other_cargo_configuration() {
    let found = problems_with(|files| {
        for path in [
            "desktop/.cargo/config.toml",
            ".cargo/config",
            ".CARGO/Config.toml",
        ] {
            files.insert(path.to_string(), "[alias]\n".to_string());
        }
    });
    assert_problems(
        &found,
        &[
            "desktop/.cargo/config.toml: the only Cargo configuration is .cargo/config.toml, a regular file",
            ".cargo/config: the only Cargo configuration is .cargo/config.toml, a regular file",
            ".CARGO/Config.toml: the only Cargo configuration is .cargo/config.toml, a regular file",
        ],
    );
}

// The Clippy configuration.

#[test]
fn rejects_a_clippy_configuration_beside_the_root_one() {
    let found = problems_with(|files| {
        files.insert(
            "framework/render/clippy.toml".to_string(),
            "disallowed-methods = []\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            "framework/render/clippy.toml: the only Clippy configuration is clippy.toml at the repository root, a regular file"
        ]
    );
}

#[test]
fn the_only_clippy_configuration_is_the_regular_root_file() {
    let mut files = valid();
    files.insert("clippy.toml".to_string(), "msrv = \"1.99\"\n".to_string());
    assert_eq!(check(&tree(&files), &ALL), Vec::<String>::new());
    for path in [".clippy.toml", "display/Clippy.TOML", "xtask/.CLIPPY.toml"] {
        files.insert(path.to_string(), "msrv = \"1.99\"\n".to_string());
    }
    let mut linked = tree(&files);
    linked.insert(
        "clippy.toml",
        Entry::Symlink("xtask/.CLIPPY.toml".to_string()),
    );
    assert_problems(
        &check(&linked, &ALL),
        &[
            ".clippy.toml: the only Clippy configuration is clippy.toml at the repository root, a regular file",
            "clippy.toml: the only Clippy configuration is clippy.toml at the repository root, a regular file",
            "display/Clippy.TOML: the only Clippy configuration is clippy.toml at the repository root, a regular file",
            "xtask/.CLIPPY.toml: the only Clippy configuration is clippy.toml at the repository root, a regular file",
        ],
    );
}

// The determinism lints on the deterministic path.

/// The wrapper module of `kosmo-render`.
const WRAPPER: &str = "framework/render/src/det_math.rs";

/// The problem of a lowering of `lint` with `level` at `at` in the
/// deterministic crate `name`.
fn lowered(at: &str, name: &str, level: &str, lint: &str) -> String {
    format!(
        "{at}: the deterministic crate {name} may not {level} clippy::{lint}; only one allow or expect of clippy::disallowed_methods in src/det_math.rs of kosmo-render, the wrapper module, may"
    )
}

#[test]
fn the_crates_that_the_architecture_names_on_the_deterministic_path_are_marked() {
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-ui]\npath = \"framework/ui\"\nlayer = \"F1\"\nexport = false\npure-core = false\npublish = false\ndeterministic = true\n",
            "[crates.kosmo-ui]\npath = \"framework/ui\"\nlayer = \"F1\"\nexport = false\npure-core = false\npublish = false\n",
        );
    });
    assert_eq!(
        found,
        [
            "layout.toml: crates.kosmo-ui: must set deterministic = true; the architecture puts it on the deterministic path"
        ]
    );
}

#[test]
fn rejects_an_allowance_of_the_methods_lint_outside_the_wrapper_module() {
    let found = problems_with(|files| {
        append(
            files,
            RENDER_LIB,
            "#[allow(clippy::disallowed_methods, reason = \"calls libm\")]\nfn sine(x: f32) -> f32 { x }\n",
        );
    });
    assert_eq!(
        found,
        [lowered(
            "framework/render/src/lib.rs:2",
            "kosmo-render",
            "allow",
            "disallowed_methods"
        )]
    );
}

#[test]
fn rejects_an_allowance_of_the_methods_lint_written_with_a_raw_identifier() {
    let found = problems_with(|files| {
        append(
            files,
            RENDER_LIB,
            "#[allow(clippy::r#disallowed_methods, reason = \"calls libm\")]\nfn sine(x: f32) -> f32 { x }\n",
        );
    });
    assert_eq!(
        found,
        [lowered(
            "framework/render/src/lib.rs:2",
            "kosmo-render",
            "allow",
            "disallowed_methods"
        )]
    );
}

#[test]
fn the_wrapper_module_may_allow_or_expect_the_methods_lint_once() {
    let expect = "#![expect(clippy::disallowed_methods, reason = \"calls libm\")]\n";
    for first in [
        expect,
        "#![allow(clippy::disallowed_methods, reason = \"calls libm\")]\n",
    ] {
        let found = problems_with(|files| {
            files.insert(WRAPPER.to_string(), first.to_string());
        });
        assert_eq!(found, Vec::<String>::new(), "{first}");
    }
    let found = problems_with(|files| {
        files.insert(
            WRAPPER.to_string(),
            format!("{expect}#[allow(clippy::disallowed_methods)]\nfn f() {{}}\n"),
        );
    });
    assert_eq!(
        found,
        [lowered(
            &format!("{WRAPPER}:2"),
            "kosmo-render",
            "allow",
            "disallowed_methods"
        )]
    );
    // Neither the types lint, nor a group, nor a conditional or lower
    // attribute is the wrapper's one exception.
    for (attribute, level, lint) in [
        (
            "#![allow(clippy::disallowed_types)]\n",
            "allow",
            "disallowed_types",
        ),
        ("#![allow(clippy::style)]\n", "allow", "style"),
        (
            "#![cfg_attr(test, expect(clippy::disallowed_methods))]\n",
            "expect",
            "disallowed_methods",
        ),
        (
            "#![warn(clippy::disallowed_methods)]\n",
            "warn",
            "disallowed_methods",
        ),
    ] {
        let found = problems_with(|files| {
            files.insert(WRAPPER.to_string(), attribute.to_string());
        });
        assert_eq!(
            found,
            [lowered(
                &format!("{WRAPPER}:1"),
                "kosmo-render",
                level,
                lint
            )],
            "{attribute}"
        );
    }
}

#[test]
fn only_an_inner_attribute_at_the_start_of_the_wrapper_module_is_its_exception() {
    for (text, line) in [
        (
            "#[expect(clippy::disallowed_methods)]\npub fn sinf(x: f32) -> f32 {\n    libm::sinf(x)\n}\n",
            1,
        ),
        (
            "mod inner {\n    #![expect(clippy::disallowed_methods)]\n}\n",
            2,
        ),
        (
            "#[macro_export]\nmacro_rules! sine {\n    ($x:expr) => {{\n        #[expect(clippy::disallowed_methods)]\n        let y = $x.sin();\n        y\n    }};\n}\n",
            4,
        ),
    ] {
        let found = problems_with(|files| {
            files.insert(WRAPPER.to_string(), text.to_string());
        });
        assert_eq!(
            found,
            [lowered(
                &format!("{WRAPPER}:{line}"),
                "kosmo-render",
                "expect",
                "disallowed_methods"
            )],
            "{text}"
        );
    }
}

#[test]
fn the_wrapper_module_declares_no_module_in_another_file_and_includes_no_file() {
    let expect = "#![expect(clippy::disallowed_methods, reason = \"calls libm\")]\n";
    let larger = "pub fn larger(a: f32, b: f32) -> f32 {\n    a.max(b)\n}\n";
    let inline = problems_with(|files| {
        files.insert(
            WRAPPER.to_string(),
            format!("{expect}mod inner {{\n    pub fn f() {{}}\n}}\n"),
        );
    });
    assert_eq!(inline, Vec::<String>::new());
    let rule = "the wrapper module det_math of kosmo-render declares no module in another file and includes no file; its exception covers every module inside it";
    let module = problems_with(|files| {
        files.insert(WRAPPER.to_string(), format!("{expect}pub mod extra;\n"));
        files.insert(
            "framework/render/src/det_math/extra.rs".to_string(),
            larger.to_string(),
        );
    });
    assert_eq!(module, [format!("{WRAPPER}:2: {rule}")]);
    let included = problems_with(|files| {
        files.insert(
            WRAPPER.to_string(),
            format!("{expect}include!(\"extra.rs\");\n"),
        );
        files.insert(
            "framework/render/src/extra.rs".to_string(),
            larger.to_string(),
        );
    });
    assert_eq!(included, [format!("{WRAPPER}:2: {rule}")]);
}

#[test]
fn every_target_of_a_deterministic_crate_is_checked() {
    let found = problems_with(|files| {
        files.insert(
            "framework/ui/tests/scene.rs".to_string(),
            "#[expect(clippy::disallowed_types)]\nfn f() {}\n".to_string(),
        );
        files.insert(
            "framework/ui/src/det_math.rs".to_string(),
            "#![allow(clippy::disallowed_method)]\n".to_string(),
        );
        append(
            files,
            "display/types/src/lib.rs",
            "#[allow(clippy::all, reason = \"a test\")]\nfn f() {}\n",
        );
    });
    assert_problems(
        &found,
        &[
            &lowered(
                "framework/ui/tests/scene.rs:1",
                "kosmo-ui",
                "expect",
                "disallowed_types",
            ),
            &lowered(
                "framework/ui/src/det_math.rs:1",
                "kosmo-ui",
                "allow",
                "disallowed_method",
            ),
            "display/types/src/lib.rs:",
        ],
    );
}

/// The problem of a literal path `literal` at `at` that brings code into
/// `kosmo-render` from where it may not come.
fn brought_in(at: &str, literal: &str) -> String {
    brought_into("render", at, literal)
}

/// [`brought_in`] for the crate `kosmo-<dir>` of `framework/`.
fn brought_into(dir: &str, at: &str, literal: &str) -> String {
    format!(
        "{at}: the deterministic crate kosmo-{dir} brings in Rust code only from .rs files under framework/{dir}/ and, in its tests, from those under tests/ of deterministic crates of its workspace that it may depend on, not {literal}"
    )
}

#[test]
fn a_deterministic_crate_brings_in_code_only_from_its_rust_files() {
    let lowering = "#![allow(clippy::disallowed_methods, reason = \"a test\")]\n";
    let found = problems_with(|files| {
        append(
            files,
            RENDER_LIB,
            "#[path = \"lowered.in\"]\npub mod lowered;\ninclude!(\"included.in\");\n#[path = \"../tests/common.rs\"]\nmod common;\npub const DATA: &[u8] = include_bytes!(\"../tests/golden/MANIFEST\");\n",
        );
        for file in ["lowered.in", "included.in"] {
            files.insert(format!("framework/render/src/{file}"), lowering.to_string());
        }
        files.insert(
            "framework/render/tests/common.rs".to_string(),
            String::new(),
        );
    });
    assert_eq!(
        found,
        [
            brought_in("framework/render/src/lib.rs:2", "lowered.in"),
            not_rust("framework/render/src/lib.rs:2", "lowered.in"),
            brought_in("framework/render/src/lib.rs:4", "included.in"),
            not_rust("framework/render/src/lib.rs:4", "included.in"),
        ]
    );
}

/// The problem of a literal path `literal` at `at` that brings in code from
/// a file that is not a `.rs` file.
fn not_rust(at: &str, literal: &str) -> String {
    format!(
        "{at}: the source path {literal} brings in code from a file without the ending .rs, which the check does not read"
    )
}

#[test]
fn code_comes_only_from_rust_files() {
    let found = problems_with(|files| {
        files.insert(
            "desktop/kosmo/src/main.rs".to_string(),
            "#![forbid(unsafe_code)] fn main() {}\ninclude!(\"code.inc\");\n#[path = \"module.in\"]\nmod module;\n#[cfg_attr(unix, path = \"unix\")]\nmod os;\nconst DATA: &str = include_str!(\"data.txt\");\n#[path = \"dir\"]\nmod inline {\n    #[path = \"other.rs\"]\n    mod other;\n}\n".to_string(),
        );
    });
    let at = |line: usize| format!("desktop/kosmo/src/main.rs:{line}");
    assert_eq!(
        found,
        [
            not_rust(&at(2), "code.inc"),
            not_rust(&at(3), "module.in"),
            not_rust(&at(5), "unix"),
        ]
    );
}

#[test]
fn the_product_code_of_a_deterministic_crate_brings_in_no_rust_file_of_another() {
    let found = problems_with(|files| {
        append(
            files,
            RENDER_LIB,
            "#[path = \"../../math-model/src/lowered.rs\"]\nmod lowered;\n",
        );
        files.insert(
            "framework/math-model/src/lowered.rs".to_string(),
            "#![allow(clippy::disallowed_methods, reason = \"a test\")]\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [brought_in(
            "framework/render/src/lib.rs:2",
            "../../math-model/src/lowered.rs"
        )]
    );
}

/// The problems of the valid layout with the file `at` that holds `code`,
/// and with a file `shared.rs` in `tests/`, in `src/` and in directories with
/// similar names of each crate that the cases below bring one in from.
fn with_shared_files(at: &str, code: &str) -> Vec<String> {
    problems_with(|files| {
        for krate in ["render", "ui", "math-model"] {
            for dir in ["tests", "src", "src/tests", "tests-more"] {
                let path = format!("framework/{krate}/{dir}/shared.rs");
                files.insert(path, "pub const SHARED: u8 = 0;\n".to_string());
            }
        }
        files.insert(at.to_string(), code.to_string());
    })
}

#[test]
fn the_tests_of_a_deterministic_crate_share_files_with_those_of_another() {
    let literal = "../../render/tests/shared.rs";
    for code in [
        format!("#[path = \"{literal}\"]\nmod shared;\n"),
        format!("include!(\"{literal}\");\n"),
    ] {
        let found = with_shared_files("framework/ui/tests/sharing.rs", &code);
        assert_eq!(found, Vec::<String>::new(), "{code}");
    }
    let deeper = "#[path = \"../../../render/tests/shared.rs\"]\nmod shared;\n";
    let found = with_shared_files("framework/ui/tests/support/mod.rs", deeper);
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn code_that_is_shared_otherwise_is_refused() {
    for (at, krate, literal) in [
        // Product code brings nothing in, not even from tests, and neither do
        // the tests in it.
        ("ui/src/sharing.rs", "ui", "../../render/tests/shared.rs"),
        (
            "ui/src/tests/sharing.rs",
            "ui",
            "../../../render/tests/shared.rs",
        ),
        (
            "ui/tests-more/sharing.rs",
            "ui",
            "../../render/tests/shared.rs",
        ),
        // Product code is not brought in, also by a path through `tests/`.
        ("ui/tests/sharing.rs", "ui", "../../render/src/shared.rs"),
        (
            "ui/tests/sharing.rs",
            "ui",
            "../../render/tests/../src/shared.rs",
        ),
        (
            "ui/tests/sharing.rs",
            "ui",
            "../../render/src/tests/shared.rs",
        ),
        (
            "ui/tests/sharing.rs",
            "ui",
            "../../render/tests-more/shared.rs",
        ),
        // `kosmo-math-model` is not on the deterministic path.
        (
            "ui/tests/sharing.rs",
            "ui",
            "../../math-model/tests/shared.rs",
        ),
        // `kosmo-ui` is in a higher layer.
        (
            "render/tests/sharing.rs",
            "render",
            "../../ui/tests/shared.rs",
        ),
    ] {
        let at = format!("framework/{at}");
        for (line, code) in [
            (1, format!("#[path = \"{literal}\"]\nmod shared;\n")),
            (2, format!("// A comment.\ninclude!(\"{literal}\");\n")),
        ] {
            let found = with_shared_files(&at, &code);
            assert_eq!(
                found,
                [brought_into(krate, &format!("{at}:{line}"), literal)],
                "{at}: {code}"
            );
        }
    }
}

#[test]
fn a_shared_file_leaves_its_workspace_for_no_other() {
    // `kosmo-types` is on the deterministic path too, but in `display/`.
    let literal = "../../../display/types/tests/shared.rs";
    let found = problems_with(|files| {
        files.insert(
            "display/types/tests/shared.rs".to_string(),
            "pub const SHARED: u8 = 0;\n".to_string(),
        );
        files.insert(
            "framework/ui/tests/sharing.rs".to_string(),
            format!("#[path = \"{literal}\"]\nmod shared;\n"),
        );
    });
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("framework/ui/tests/sharing.rs:1: ") && found[0].contains(literal),
        "{found:?}"
    );
}

#[test]
fn a_shared_file_is_read_with_the_crate_that_has_it() {
    let shared = "framework/render/tests/shared.rs";
    let lowering = "#![allow(clippy::disallowed_methods, reason = \"a test\")]\n";
    // What the shared file brings in follows the rule of its own crate.
    let out = "#[path = \"../../math-model/tests/more.rs\"]\nmod more;\n";
    for (code, expected) in [
        (
            lowering,
            lowered(
                &format!("{shared}:1"),
                "kosmo-render",
                "allow",
                "disallowed_methods",
            ),
        ),
        (
            out,
            brought_in(&format!("{shared}:1"), "../../math-model/tests/more.rs"),
        ),
    ] {
        let found = problems_with(|files| {
            files.insert(shared.to_string(), code.to_string());
            files.insert(
                "framework/math-model/tests/more.rs".to_string(),
                String::new(),
            );
            files.insert(
                "framework/ui/tests/sharing.rs".to_string(),
                "#[path = \"../../render/tests/shared.rs\"]\nmod shared;\n".to_string(),
            );
        });
        assert_eq!(found, [expected], "{code}");
    }
}

#[test]
fn a_deterministic_crate_has_the_roots_of_its_targets_in_its_rust_files() {
    let lowering = "#![allow(clippy::disallowed_methods, reason = \"a test\")]\n";
    let found = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[[test]]\nname = \"lowered\"\npath = \"tests/lowered.in\"\n\n[[test]]\nname = \"outside\"\npath = \"../lowered.rs\"\n",
        );
        files.insert(
            "framework/render/tests/lowered.in".to_string(),
            lowering.to_string(),
        );
        files.insert("framework/lowered.rs".to_string(), lowering.to_string());
    });
    let message = |target: &str| {
        format!(
            "framework/render/Cargo.toml: the deterministic crate kosmo-render has the roots of its targets in .rs files under framework/render/, not {target}"
        )
    };
    assert_problems(
        &found,
        &[
            message("tests/lowered.in").as_str(),
            message("../lowered.rs").as_str(),
            not_its_file("framework/render", "tests/lowered.in").as_str(),
            not_its_file("framework/render", "../lowered.rs").as_str(),
        ],
    );
}

#[test]
fn a_deterministic_crate_has_no_build_script_even_when_marked() {
    let found = problems_with(|files| {
        files.insert(
            "framework/render/build.rs".to_string(),
            "fn main() {}\n".to_string(),
        );
        edit(
            files,
            TABLE,
            "[crates.kosmo-render]\npath = \"framework/render\"\n",
            "[crates.kosmo-render]\npath = \"framework/render\"\nbuild-script = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/render/Cargo.toml: the deterministic crate kosmo-render may not have a build script"
        ]
    );
}

#[test]
fn a_deterministic_crate_keeps_its_files_as_regular_files() {
    let mut files = valid();
    append(&mut files, RENDER_LIB, "pub mod linked;\n");
    files.insert(
        "framework/render/src/linked.txt".to_string(),
        "#![allow(clippy::disallowed_methods, reason = \"a test\")]\n".to_string(),
    );
    let mut linked = tree(&files);
    linked.insert(
        "framework/render/src/linked.rs",
        Entry::Symlink("linked.txt".to_string()),
    );
    assert_eq!(
        check(&linked, &ALL),
        [
            "framework/render/src/linked.rs: the deterministic crate kosmo-render keeps its files under framework/render/ as regular files, not symbolic links"
        ]
    );
}

#[test]
fn a_crate_off_the_deterministic_path_may_allow_the_lints() {
    let found = problems_with(|files| {
        files.insert(
            "framework/jobs/src/det_math.rs".to_string(),
            "#![allow(clippy::disallowed_methods, clippy::disallowed_types)]\n".to_string(),
        );
        append(
            files,
            "framework/math-model/src/lib.rs",
            "#[allow(clippy::disallowed_types, reason = \"a test\")]\nfn f() {}\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

// Pure-core crates.

#[test]
fn a_pure_core_crate_is_unconditionally_no_std() {
    let found = problems_with(|files| {
        edit(
            files,
            "display/types/src/lib.rs",
            "#![no_std]",
            "#![cfg_attr(not(test), no_std)]",
        );
    });
    assert_eq!(
        found,
        [
            "display/types/src/lib.rs: the pure-core crate kosmo-types must have an unconditional #![no_std]"
        ]
    );
}

#[test]
fn a_pure_core_crate_forbids_unsafe_code() {
    let found = problems_with(|files| {
        edit(
            files,
            "display/types/src/lib.rs",
            "#![forbid(unsafe_code)]\n",
            "",
        );
    });
    assert_eq!(
        found,
        [
            "display/types/src/lib.rs: the pure-core crate kosmo-types must have #![forbid(unsafe_code)]"
        ]
    );
}

#[test]
fn a_pure_core_crate_has_no_build_script_even_when_marked() {
    let found = problems_with(|files| {
        files.insert(
            "display/types/build.rs".to_string(),
            "fn main() {}\n".to_string(),
        );
        edit(
            files,
            TABLE,
            "[crates.kosmo-types]\npath = \"display/types\"\n",
            "[crates.kosmo-types]\npath = \"display/types\"\nbuild-script = true\n",
        );
    });
    assert_eq!(
        found,
        ["display/types/Cargo.toml: the pure-core crate kosmo-types may not have a build script"]
    );
}

#[test]
fn a_pure_core_crate_has_no_external_dependencies() {
    let found = problems_with(|files| {
        declare(files, "display", "foo = \"=1.0.0\"");
        append(
            files,
            "display/scene/Cargo.toml",
            "\n[dev-dependencies]\nfoo.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "display/scene/Cargo.toml: [dev-dependencies] foo: the pure-core crate kosmo-scene may not have external dependencies"
        ]
    );
}

#[test]
fn interior_mutability_is_found_in_macros_and_raw_identifiers() {
    let found = problems_with(|files| {
        append(
            files,
            "display/scene/src/lib.rs",
            "use core::sync::atomic;\nm!(Cell::new(1));\npub fn f(r#OnceCell: u8) {}\npub type U = UnsafeCell<u8>;\n",
        );
    });
    let rule = "the pure-core crate kosmo-scene may not use";
    assert_eq!(
        found,
        [
            format!("display/scene/src/lib.rs:7: {rule} atomic"),
            format!("display/scene/src/lib.rs:8: {rule} Cell"),
            format!("display/scene/src/lib.rs:9: {rule} OnceCell"),
            format!("display/scene/src/lib.rs:10: {rule} UnsafeCell"),
        ]
    );
}

#[test]
fn a_pure_core_crate_uses_std_only_in_tests() {
    let found = problems_with(|files| {
        append(files, "display/scene/src/lib.rs", "extern crate std;\n");
    });
    assert_eq!(
        found,
        [
            "display/scene/src/lib.rs:7: the pure-core crate kosmo-scene may not use extern crate std outside #[cfg(test)]; the attribute stands directly on the extern crate item"
        ]
    );
}

#[test]
fn a_pure_core_crate_keeps_its_code_under_src() {
    let root = problems_with(|files| {
        append(
            files,
            "display/scene/Cargo.toml",
            "\n[lib]\npath = \"lib.rs\"\n",
        );
        let text = files
            .remove("display/scene/src/lib.rs")
            .expect("the library root exists");
        files.insert(
            "display/scene/lib.rs".to_string(),
            format!("{text}use core::cell::RefCell;\n"),
        );
    });
    assert_eq!(
        root,
        [
            "display/scene/Cargo.toml: the library root display/scene/lib.rs of the pure-core crate kosmo-scene is not a .rs file under display/scene/src/"
        ]
    );
    let included = problems_with(|files| {
        append(
            files,
            "display/scene/src/lib.rs",
            "#[path = \"../imp.rs\"]\nmod imp;\ninclude!(\"../more.rs\");\n#[path = \"inner.rs\"]\nmod inner;\npub const DATA: &str = include_str!(\"../data.txt\");\n",
        );
    });
    let rule = "the pure-core crate kosmo-scene brings in Rust code only from .rs files under display/scene/src/";
    assert_eq!(
        included,
        [
            format!("display/scene/src/lib.rs:7: {rule}, not ../imp.rs"),
            format!("display/scene/src/lib.rs:9: {rule}, not ../more.rs"),
        ]
    );
    // A #[path] inside an inline module starts from the module's
    // directory, and a #[path] on an inline module gives the directory of
    // the modules inside it; one inside cfg_attr counts as well.
    let modules = problems_with(|files| {
        append(
            files,
            "display/scene/src/lib.rs",
            "mod a {\n    #[path = \"../b.rs\"]\n    mod b;\n}\n#[cfg_attr(all(), path = \"../imp.rs\")]\nmod imp;\n#[path = \"..\"]\nmod up {\n    mod hidden;\n}\n",
        );
        files.insert("display/scene/src/b.rs".to_string(), String::new());
    });
    assert_eq!(
        modules,
        [
            format!("display/scene/src/lib.rs:11: {rule}, not ../imp.rs"),
            format!("display/scene/src/lib.rs:13: {rule}, not .."),
        ]
    );
    // A library root outside the workspace is reported only as that.
    let outside = problems_with(|files| {
        append(
            files,
            "display/scene/Cargo.toml",
            "\n[lib]\npath = \"../../framework/ui/src/lib.rs\"\n",
        );
    });
    assert_eq!(
        outside,
        ["display/scene/Cargo.toml: the target path ../../framework/ui/src/lib.rs leaves display/"]
    );
}

#[test]
fn a_pure_core_crate_keeps_code_behind_raw_identifiers_under_src() {
    let found = problems_with(|files| {
        append(
            files,
            "display/scene/src/lib.rs",
            "#[r#path = \"../imp.rs\"]\nmod imp;\nr#include!(\"../more.rs\");\n#[cfg_attr(all(), r#path = \"../cfg.rs\")]\nmod cfg;\n#[r#cfg_attr(all(), path = \"..\")]\nmod up {\n    mod hidden;\n}\n",
        );
    });
    let rule = "the pure-core crate kosmo-scene brings in Rust code only from .rs files under display/scene/src/";
    assert_eq!(
        found,
        [
            format!("display/scene/src/lib.rs:7: {rule}, not ../imp.rs"),
            format!("display/scene/src/lib.rs:9: {rule}, not ../more.rs"),
            format!("display/scene/src/lib.rs:10: {rule}, not ../cfg.rs"),
            format!("display/scene/src/lib.rs:12: {rule}, not .."),
        ]
    );
}

#[test]
fn a_pure_core_crate_keeps_the_inner_paths_of_inline_modules_under_src() {
    let found = problems_with(|files| {
        append(
            files,
            "display/scene/src/lib.rs",
            "mod a {\n    #![path = \"..\"]\n    mod hidden;\n}\nmod b {\n    #![cfg_attr(all(), path = \"../..\")]\n    mod c {\n        #[path = \"d.rs\"]\n        mod d;\n    }\n}\nmod e {\n    #![path = \"f/h\"]\n    #[path = \"../../g.rs\"]\n    mod g;\n}\n",
        );
    });
    // Under its condition, b reads c from display/, so d.rs may be
    // display/c/d.rs. The unconditional f/h replaces the name e, so g.rs is
    // src/g.rs.
    let rule = "the pure-core crate kosmo-scene brings in Rust code only from .rs files under display/scene/src/";
    assert_eq!(
        found,
        [
            format!("display/scene/src/lib.rs:8: {rule}, not .."),
            format!("display/scene/src/lib.rs:12: {rule}, not ../.."),
            format!("display/scene/src/lib.rs:14: {rule}, not d.rs"),
        ]
    );
}

#[test]
fn a_pure_core_crate_keeps_its_sources_as_regular_files() {
    let rule = "the pure-core crate kosmo-scene keeps its sources under display/scene/src/ as regular files, not symbolic links";
    let mut files = valid();
    files.insert(
        "display/server/src/cells.rs".to_string(),
        "use core::cell::RefCell;\npub type R = RefCell<u8>;\n".to_string(),
    );
    append(&mut files, "display/scene/src/lib.rs", "mod imp;\n");
    let mut module = tree(&files);
    module.insert(
        "display/scene/src/imp.rs",
        Entry::Symlink("../../server/src/cells.rs".to_string()),
    );
    assert_eq!(
        check(&module, &ALL),
        [format!("display/scene/src/imp.rs: {rule}")]
    );
    let mut files = valid();
    let text = files
        .remove("display/scene/src/lib.rs")
        .expect("the library root exists");
    files.insert("display/server/src/core.rs".to_string(), text);
    let mut root = tree(&files);
    root.insert(
        "display/scene/src/lib.rs",
        Entry::Symlink("../../server/src/core.rs".to_string()),
    );
    assert_eq!(
        check(&root, &ALL),
        [format!("display/scene/src/lib.rs: {rule}")]
    );
    let mut files = valid();
    files.remove("display/scene/src/lib.rs");
    let mut directory = tree(&files);
    directory.insert(
        "display/scene/src",
        Entry::Symlink("../server/src".to_string()),
    );
    assert_eq!(
        check(&directory, &ALL),
        [format!("display/scene/src: {rule}")]
    );
}

// Build scripts and procedural macros.

#[test]
fn build_scripts_need_the_mark() {
    let file = problems_with(|files| {
        files.insert(
            "display/server/build.rs".to_string(),
            "fn main() {}\n".to_string(),
        );
    });
    let key = problems_with(|files| {
        edit(
            files,
            "display/server/Cargo.toml",
            "name = \"kosmo-server\"\n",
            "name = \"kosmo-server\"\nbuild = \"gen.rs\"\n",
        );
    });
    for found in [file, key] {
        assert_eq!(
            found,
            [
                "display/server/Cargo.toml: the crate kosmo-server has a build script, which the layout table does not allow"
            ]
        );
    }
}

#[test]
fn procedural_macros_need_the_mark_and_marks_need_their_target() {
    let proc_macro = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[lib]\nproc-macro = true\n",
        );
    });
    assert_eq!(
        proc_macro,
        [
            "framework/render/Cargo.toml: the crate kosmo-render is a procedural-macro library, which the layout table does not allow"
        ]
    );
    // The crate type makes a procedural-macro library as well.
    let crate_type = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[lib]\ncrate-type = [\"rlib\", \"proc-macro\"]\n",
        );
    });
    assert_eq!(crate_type, proc_macro);
    let underscore = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[lib]\ncrate_type = [\"rlib\"]\n",
        );
    });
    assert_eq!(
        underscore,
        ["framework/render/Cargo.toml: [lib] crate_type is not allowed; write crate-type"]
    );
    let unused = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-render]\npath = \"framework/render\"\n",
            "[crates.kosmo-render]\npath = \"framework/render\"\nbuild-script = true\n",
        );
    });
    assert_eq!(
        unused,
        [
            "framework/render/Cargo.toml: the crate kosmo-render is marked build-script but has no build script"
        ]
    );
}

#[test]
fn tool_workspaces_have_no_build_script_or_procedural_macro() {
    let found = problems_with(|files| {
        files.insert("xtask/build.rs".to_string(), "fn main() {}\n".to_string());
        append(files, "xtask/Cargo.toml", "\n[lib]\nproc-macro = true\n");
    });
    assert_problems(
        &found,
        &[
            "xtask/Cargo.toml: the tool workspace xtask may not have a build script",
            "xtask/Cargo.toml: the tool workspace xtask may not be a procedural-macro library",
        ],
    );
    let crate_type = problems_with(|files| {
        append(
            files,
            "xtask/Cargo.toml",
            "\n[lib]\ncrate-type = [\"proc-macro\"]\n",
        );
    });
    assert_eq!(
        crate_type,
        ["xtask/Cargo.toml: the tool workspace xtask may not be a procedural-macro library"]
    );
}

#[test]
fn tool_workspaces_check_the_dependencies_they_inherit_where_declared() {
    let found = problems_with(|files| {
        append(
            files,
            "xtask/Cargo.toml",
            "g.workspace = true\n\n[workspace.dependencies]\ng = { git = \"https://example.org/g\" }\n",
        );
    });
    assert_problems(
        &found,
        &[
            "xtask/Cargo.toml: [workspace.dependencies] g: may not use git",
            "xtask/Cargo.toml: [workspace.dependencies] g: the version must be exact (=x.y.z), not missing",
        ],
    );
}

// Versions and publishing.

#[test]
fn every_crate_has_the_version_of_the_program() {
    let other = problems_with(|files| {
        edit(
            files,
            "desktop/calc/Cargo.toml",
            "version.workspace = true",
            "version = \"0.1.0\"",
        );
    });
    assert_eq!(
        other,
        ["desktop/calc/Cargo.toml: the version 0.1.0 differs from 0.1.0-dev.1 of kosmo"]
    );
    let without_program = problems_with(|files| {
        edit(
            files,
            TABLE,
            "\n[crates.kosmo]\npath = \"desktop/kosmo\"\nlayer = \"S2\"\nexport = false\npure-core = false\npublish = false\n",
            "",
        );
        files.remove("desktop/kosmo/Cargo.toml");
        files.remove("desktop/kosmo/src/main.rs");
        edit(files, "desktop/Cargo.toml", ", \"kosmo\"]", "]");
    });
    assert_eq!(
        without_program,
        ["layout.toml: the program crate kosmo is not in the layout table"]
    );
}

#[test]
fn the_program_crate_has_a_version() {
    let expected = "desktop/kosmo/Cargo.toml: the program crate kosmo has no version; every crate has the version of kosmo";
    let removed = problems_with(|files| {
        edit(
            files,
            "desktop/kosmo/Cargo.toml",
            "version.workspace = true\n",
            "",
        );
    });
    assert_eq!(removed, [expected]);
    let number = problems_with(|files| {
        edit(
            files,
            "desktop/kosmo/Cargo.toml",
            "version.workspace = true",
            "version = 1",
        );
    });
    assert_eq!(number, [expected]);
    let not_inherited = problems_with(|files| {
        edit(
            files,
            "desktop/Cargo.toml",
            "version = \"0.1.0-dev.1\"\nedition",
            "edition",
        );
    });
    assert_eq!(not_inherited, [expected]);
}

#[test]
fn publish_agrees_with_the_table() {
    let unset = problems_with(|files| {
        edit(files, "desktop/shell/Cargo.toml", "publish = false\n", "");
    });
    assert_eq!(
        unset,
        ["desktop/shell/Cargo.toml: publish must be false, as the layout table marks the crate"]
    );
    let publishable = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-types]\npath = \"display/types\"\nlayer = \"D0\"\npublish = false\n",
            "[crates.kosmo-types]\npath = \"display/types\"\nlayer = \"D0\"\npublish = true\n",
        );
    });
    assert_eq!(
        publishable,
        [
            "display/types/Cargo.toml: publish may not be false; the layout table marks the crate publishable"
        ]
    );
    let never = problems_with(|files| {
        edit(
            files,
            TABLE,
            "layer = \"D3\"\nexport = false\npure-core = false\npublish = false\n",
            "layer = \"D4\"\nexport = false\npure-core = false\npublish = true\n",
        );
    });
    assert_eq!(
        never,
        ["layout.toml: crates.kosmo-server: layer D4 is never published"]
    );
}

// Provisional crates.

#[test]
fn a_pure_core_crate_does_not_test_with_a_provisional_crate() {
    let found = problems_with(|files| {
        append(
            files,
            "display/scene/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-proto.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "display/scene/Cargo.toml: [dev-dependencies] kosmo-proto: the pure-core crate kosmo-scene may not depend on the provisional crate kosmo-proto"
        ]
    );
}

// The platform boundary.

/// The problem of a forbidden item at `line` of `file`, which `who` may not
/// use and the platform category `allowed_by` allows, if one does.
fn forbidden(file: &str, line: usize, who: &str, item: &str, allowed_by: Option<&str>) -> String {
    let allowed_by = match allowed_by {
        Some(category) => {
            format!("only a crate registered for the platform category {category} may")
        }
        None => "no platform category allows it".to_string(),
    };
    format!("{file}:{line}: {who} may not use {item}; {allowed_by}")
}

/// The library root of the core library `kosmo-render`, whose first line is
/// its documentation.
const RENDER_LIB: &str = "framework/render/src/lib.rs";

/// The problems of `kosmo-render` with `code` after the first line of its
/// library root, as (line, item, category) of the expected problems.
#[track_caller]
fn assert_render_uses(code: &str, expected: &[(usize, &str, Option<&str>)]) {
    let found = problems_with(|files| append(files, RENDER_LIB, code));
    let expected: Vec<String> = expected
        .iter()
        .map(|&(line, item, category)| {
            forbidden(
                RENDER_LIB,
                line,
                "the core library kosmo-render",
                item,
                category,
            )
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn use_trees_renames_and_paths_from_the_root_are_expanded() {
    assert_render_uses(
        "use std::{fs, io::stdin};\n",
        &[
            (2, "std::fs", Some("files")),
            (2, "std::io", Some("standard-streams")),
        ],
    );
    assert_render_uses(
        "use std::fs as files;\npub fn f() {\n    let _ = files::read(\"x\");\n}\n",
        &[(2, "std::fs", Some("files")), (4, "std::fs", Some("files"))],
    );
    assert_render_uses(
        "pub fn f() -> bool {\n    ::std::path::Path::new(\"x\").is_absolute()\n}\n",
        &[(3, "std::path", Some("files"))],
    );
    assert_render_uses(
        "pub fn f(a: &[u8]) {\n    for _ in 0..std::env::args().count() {}\n    let _ = &a[..std::fs::read(\"x\").map_or(0, |b| b.len())];\n    let _ = a.std::<u8>();\n}\n",
        &[
            (3, "std::env::args", Some("arguments")),
            (4, "std::fs", Some("files")),
        ],
    );
    assert_render_uses("use std::net::*;\n", &[(2, "std::net", None)]);
    assert_render_uses(
        "use std as s;\npub fn f() {\n    s::thread::spawn(|| {});\n}\n",
        &[(4, "std::thread", Some("threads"))],
    );
    assert_render_uses(
        "use std::os::unix::net::UnixStream;\n",
        &[(2, "std::os::unix::net", Some("local-sockets"))],
    );
    assert_render_uses("use std::os::unix::fs::symlink;\n", &[(2, "std::os", None)]);
}

#[test]
fn unit_tests_and_inline_modules_count() {
    assert_render_uses(
        "#[cfg(test)]\nmod tests {\n    use std::time::Instant;\n}\n",
        &[(4, "std::time::Instant", Some("real-clock"))],
    );
    assert_render_uses(
        "mod inner {\n    use std::process::Command;\n}\n",
        &[(3, "std::process::Command", Some("child-processes"))],
    );
}

#[test]
fn forbidden_macros_types_and_functions_are_found() {
    assert_render_uses(
        "pub fn f() {\n    println!(\"a\");\n    eprint!(\"b\");\n    dbg!(1);\n}\n",
        &[
            (3, "println!", Some("standard-streams")),
            (4, "eprint!", Some("standard-streams")),
            (5, "dbg!", Some("standard-streams")),
        ],
    );
    assert_render_uses(
        "thread_local! {\n    static N: u8 = 0;\n}\n",
        &[(2, "thread_local!", Some("threads"))],
    );
    assert_render_uses(
        "pub fn f() -> bool {\n    std::env::var(\"X\").is_ok()\n}\n",
        &[(3, "std::env::var", Some("environment"))],
    );
    assert_render_uses(
        "use std::ffi::{OsStr, OsString};\n",
        &[
            (2, "std::ffi::OsStr", Some("arguments")),
            (2, "std::ffi::OsString", Some("arguments")),
        ],
    );
    assert_render_uses(
        "pub fn f() {\n    let _ = std::time::SystemTime::now();\n    let _ = std::time::UNIX_EPOCH;\n}\n",
        &[
            (3, "std::time::SystemTime", Some("real-clock")),
            (4, "std::time::UNIX_EPOCH", Some("real-clock")),
        ],
    );
}

#[test]
fn kalyx_clocks_are_found() {
    let lib = "framework/math-kalyx/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "use kalyx::MonotonicClock;\npub fn f() {\n    let _ = kalyx::Context::new(limits, cancel);\n    let _ = kalyx::Context::with_observers(limits, cancel);\n}\n",
        );
    });
    let who = "the core library kosmo-math-kalyx";
    assert_eq!(
        found,
        [
            forbidden(lib, 2, who, "kalyx::MonotonicClock", Some("real-clock")),
            forbidden(lib, 4, who, "kalyx::Context::new", Some("real-clock")),
        ]
    );
}

#[test]
fn a_registered_crate_uses_only_what_its_categories_allow() {
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "use std::thread::Builder;\npub fn f() {\n    let _ = std::fs::read(\"x\");\n    let _ = Builder::new();\n}\n",
        );
    });
    assert_eq!(
        found,
        [forbidden(
            lib,
            4,
            "the crate kosmo-jobs, registered for threads,",
            "std::fs",
            Some("files")
        )]
    );
    let lib = "desktop/kosmo/src/lib.rs";
    let found = problems_with(|files| {
        files.insert(
            lib.to_string(),
            "#![forbid(unsafe_code)] use std::io::{self, Write};\nuse std::process::ExitCode;\nuse std::time::Instant;\npub fn f() -> ExitCode {\n    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();\n    let _ = (args, Instant::now(), io::stdout().flush());\n    std::process::exit(0)\n}\n".to_string(),
        );
    });
    assert_eq!(found, Vec::<String>::new());
    let found = problems_with(|files| {
        files.insert(
            lib.to_string(),
            "#![forbid(unsafe_code)] pub fn f() {\n    let _ = std::env::var(\"X\");\n    std::thread::yield_now();\n}\n"
                .to_string(),
        );
    });
    let who = "the crate kosmo, registered for standard-streams, arguments, exit-code, real-clock,";
    assert_eq!(
        found,
        [
            forbidden(lib, 2, who, "std::env::var", Some("environment")),
            forbidden(lib, 3, who, "std::thread", Some("threads")),
        ]
    );
}

#[test]
fn the_files_category_allows_files_and_paths_but_not_input_and_output() {
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "platform = [\"threads\"]\n",
            "platform = [\"threads\", \"files\"]\n",
        );
        append(
            files,
            lib,
            "use std::path::Path;\npub fn f(path: &Path) -> Result<Vec<u8>, String> {\n    std::fs::read(path).map_err(|error| error.to_string())\n}\npub fn g() {\n    let _ = std::io::stdin();\n}\n",
        );
    });
    assert_eq!(
        found,
        [forbidden(
            lib,
            7,
            "the crate kosmo-jobs, registered for threads, files,",
            "std::io",
            Some("standard-streams")
        )]
    );
}

#[test]
fn compile_time_env_comments_and_strings_are_not_uses() {
    assert_render_uses(
        "//! Mentions std::fs and println! in a comment.\n/// ```compile_fail\n/// let _ = std::fs::read(\"x\");\n/// ```\npub const NAME: &str = env!(\"CARGO_PKG_VERSION\");\npub const PATH: &str = \"std::fs::read\";\npub const ALSO: Option<&str> = core::option_env!(\"X\");\n",
        &[],
    );
}

#[test]
fn core_alloc_and_allowed_std_items_are_not_uses() {
    assert_render_uses(
        "use core::cell::Cell;\nuse std::collections::BTreeMap;\nuse std::sync::Arc;\nextern crate alloc;\nuse alloc::vec::Vec;\npub struct Instant;\nmod thread {\n    pub fn spawn() {}\n}\npub fn f() {\n    let _ = Instant;\n    thread::spawn();\n    let _: Option<(Cell<u8>, BTreeMap<u8, u8>, Arc<u8>, Vec<u8>)> = None;\n}\n",
        &[],
    );
}

#[test]
fn a_crate_without_a_library_is_not_checked() {
    let found = problems_with(|files| {
        files.remove("desktop/calc/src/lib.rs");
        files.insert(
            "desktop/calc/src/main.rs".to_string(),
            "#![forbid(unsafe_code)]\nfn main() {\n    println!(\"{:?}\", std::fs::read(\"x\"));\n}\n".to_string(),
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn a_crate_without_a_library_registers_no_platform_category() {
    let registered = problems_with(|files| {
        files.remove("desktop/calc/src/lib.rs");
        files.insert(
            "desktop/calc/src/main.rs".to_string(),
            "#![forbid(unsafe_code)]\nfn main() {}\n".to_string(),
        );
        edit(
            files,
            TABLE,
            "[crates.kosmo-calc]\npath = \"desktop/calc\"\n",
            "[crates.kosmo-calc]\npath = \"desktop/calc\"\nplatform = [\"threads\"]\n",
        );
    });
    assert_eq!(
        registered,
        [
            "desktop/calc/Cargo.toml: the crate kosmo-calc lists platform categories but has no library target; only a library crate registers them"
        ]
    );
}

#[test]
fn the_platform_column_names_known_categories_for_crates_that_are_not_pure_core() {
    let unknown = problems_with(|files| {
        edit(
            files,
            TABLE,
            "platform = [\"threads\"]\n",
            "platform = [\"threads\", \"windows\", \"threads\"]\n",
        );
    });
    assert_problems(
        &unknown,
        &[
            "layout.toml: crates.kosmo-jobs: platform lists the unknown category windows; the categories are standard-streams, arguments, exit-code, real-clock, threads, files, local-sockets, shared-memory, window-library, environment, child-processes",
            "layout.toml: crates.kosmo-jobs: platform lists threads twice",
        ],
    );
    let pure = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-types]\npath = \"display/types\"\n",
            "[crates.kosmo-types]\npath = \"display/types\"\nplatform = [\"threads\"]\n",
        );
    });
    assert_eq!(
        pure,
        [
            "layout.toml: crates.kosmo-types: a pure-core crate is a core library and registers no platform category"
        ]
    );
    let empty = problems_with(|files| {
        edit(
            files,
            TABLE,
            "platform = [\"threads\"]\n",
            "platform = []\n",
        );
    });
    assert_eq!(
        empty,
        [
            "layout.toml: crates.kosmo-jobs: platform lists no category; a core library leaves it out"
        ]
    );
}

// Coverage.

#[test]
fn the_steps_run_in_every_workspace_with_crates() {
    assert_eq!(
        check(&tree(&valid()), &["xtask", "desktop"]),
        [
            "xtask/src/check.rs: the fmt, clippy and test steps do not run in the workspace display",
            "xtask/src/check.rs: the fmt, clippy and test steps do not run in the workspace framework",
        ]
    );
}

// Reporting.

#[test]
fn reports_every_problem_sorted_by_path() {
    let found = problems_with(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\nkosmo-ui.workspace = true\n",
        );
        edit(
            files,
            "display/scene/src/lib.rs",
            "extern crate alloc;\n",
            "use core::cell::RefCell;\nextern crate alloc;\n",
        );
        files.insert(
            "desktop/extra/Cargo.toml".to_string(),
            crate_manifest("kosmo-extra", &[]),
        );
    });
    assert_eq!(
        found,
        [
            "desktop/extra/Cargo.toml: kosmo-extra is not a crate of the layout table",
            "display/scene/src/lib.rs:4: the pure-core crate kosmo-scene may not use cell, RefCell",
            "framework/math-model/Cargo.toml: [dependencies] kosmo-ui: a crate of layer F0 may not depend on kosmo-ui of the higher layer F1",
        ]
    );
}

#[test]
fn reports_are_ordered_by_path_then_line_number() {
    let mut problems = vec!["b.rs: x", "a.rs:10: y", "a.rs:9: z", "a.rs: w", "a.rs/c: v"];
    problems.sort_by(|a, b| report_order(a).cmp(&report_order(b)));
    assert_eq!(
        problems,
        ["a.rs: w", "a.rs:9: z", "a.rs:10: y", "a.rs/c: v", "b.rs: x"]
    );
}

// Facades.

#[test]
fn first_party_applications_reach_other_workspaces_only_through_facades() {
    let client = problems_with(|files| {
        append(
            files,
            "desktop/calc/Cargo.toml",
            "kosmo-client.workspace = true\n",
        );
    });
    assert_eq!(
        client,
        [
            "desktop/calc/Cargo.toml: [dependencies] kosmo-client: a crate of layer S1 depends on other workspaces only through facade crates; kosmo-client is not one"
        ]
    );
    let facade = problems_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo-ui]\npath = \"framework/ui\"\n",
            "[crates.kosmo-ui]\npath = \"framework/ui\"\nfacade = true\n",
        );
    });
    assert_eq!(
        facade,
        ["layout.toml: crates.kosmo-ui: a facade must be an export crate"]
    );
}

// Export crates.

#[test]
fn an_export_crate_has_no_external_dependencies() {
    let found = problems_with(|files| {
        declare(files, "framework", "foo = \"=1.0.0\"");
        append(
            files,
            "framework/client/Cargo.toml",
            "foo.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/client/Cargo.toml: [dependencies] foo: the export crate kosmo-client may not have external dependencies"
        ]
    );
}

// kalyx.

/// The problem of a crate or tool other than the kalyx adapter whose
/// manifest declares kalyx in `table` under the key `key`.
fn declares_kalyx(manifest: &str, table: &str, key: &str) -> String {
    format!(
        "{manifest}: [{table}] {key}: declares the package kalyx, which only the kalyx adapter kosmo-math-kalyx may declare"
    )
}

#[test]
fn the_kalyx_adapter_may_declare_kalyx_in_any_table() {
    let found = problems_with(|files| {
        append(
            files,
            "framework/math-kalyx/Cargo.toml",
            "\n[dev-dependencies]\nkalyx.workspace = true\n\n[target.'cfg(unix)'.build-dependencies]\nkalyx.workspace = true\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn no_other_crate_declares_kalyx_in_any_table() {
    // kosmo-ui is in layer F1, the layer of the kalyx adapter, and already
    // has a [dependencies] table.
    for manifest in ["framework/render/Cargo.toml", "framework/ui/Cargo.toml"] {
        for table in [
            "dependencies",
            "dev-dependencies",
            "build-dependencies",
            "target.'cfg(unix)'.dependencies",
            "target.'cfg(windows)'.dev-dependencies",
        ] {
            let found = problems_with(|files| {
                let header = format!("\n[{table}]\n");
                let declaration = format!("{header}kalyx.workspace = true\n");
                if files[manifest].contains(&header) {
                    edit(files, manifest, &header, &declaration);
                } else {
                    append(files, manifest, &declaration);
                }
            });
            assert_eq!(found, [declares_kalyx(manifest, table, "kalyx")]);
        }
    }
}

#[test]
fn an_export_crate_may_not_declare_kalyx_either() {
    // Two rules fail here; the kalyx rule must not lean on the rule for
    // external dependencies of export crates.
    let found = problems_with(|files| {
        append(
            files,
            "framework/client/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_problems(
        &found,
        &[
            &declares_kalyx("framework/client/Cargo.toml", "dependencies", "kalyx"),
            "framework/client/Cargo.toml: [dependencies] kalyx: the export crate kosmo-client may not have external dependencies",
        ],
    );
}

#[test]
fn crates_of_other_workspaces_may_not_declare_kalyx() {
    let found = problems_with(|files| {
        declare(files, "desktop", "kalyx = \"=0.1.0\"");
        append(
            files,
            "desktop/shell/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [declares_kalyx(
            "desktop/shell/Cargo.toml",
            "dependencies",
            "kalyx"
        )]
    );
}

#[test]
fn kalyx_is_found_by_its_package_name_when_renamed() {
    let in_the_root = problems_with(|files| {
        declare(
            files,
            "framework",
            "calc = { version = \"=0.1.0\", package = \"kalyx\" }",
        );
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\ncalc.workspace = true\n",
        );
    });
    assert_problems(
        &in_the_root,
        &[
            "framework/Cargo.toml: [workspace.dependencies] calc: may not rename a dependency",
            &declares_kalyx("framework/math-model/Cargo.toml", "dependencies", "calc"),
        ],
    );
    let in_the_crate = problems_with(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\ncalc = { version = \"=0.1.0\", package = \"kalyx\" }\n",
        );
    });
    assert_problems(
        &in_the_crate,
        &[
            "framework/math-model/Cargo.toml: [dependencies] calc: may not rename a dependency",
            "framework/math-model/Cargo.toml: [dependencies] calc: must be inherited with workspace = true from the workspace root",
            &declares_kalyx("framework/math-model/Cargo.toml", "dependencies", "calc"),
        ],
    );
}

#[test]
fn an_entry_that_is_not_inherited_is_not_named_by_the_root() {
    let found = problems_with(|files| {
        declare(
            files,
            "framework",
            "calc = { version = \"=0.1.0\", package = \"kalyx\" }",
        );
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\ncalc = \"=1.0.0\"\n",
        );
    });
    assert_problems(
        &found,
        &[
            "framework/Cargo.toml: [workspace.dependencies] calc: may not rename a dependency",
            "framework/math-model/Cargo.toml: [dependencies] calc: must be inherited with workspace = true from the workspace root",
        ],
    );
}

#[test]
fn a_package_with_a_name_like_kalyx_is_not_kalyx() {
    let found = problems_with(|files| {
        declare(files, "framework", "kalyx-extra = \"=1.0.0\"");
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[dependencies]\nkalyx-extra.workspace = true\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn a_key_named_kalyx_that_renames_another_package_is_not_kalyx() {
    let found = problems_with(|files| {
        declare(
            files,
            "desktop",
            "kalyx = { version = \"=1.0.0\", package = \"other\" }",
        );
        append(
            files,
            "desktop/shell/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        ["desktop/Cargo.toml: [workspace.dependencies] kalyx: may not rename a dependency"]
    );
}

#[test]
fn an_inherited_kalyx_is_kalyx_whatever_package_the_entry_names() {
    // Cargo takes the package of an inherited entry from the root and
    // ignores a `package` of the entry itself.
    let found = problems_with(|files| {
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\nkalyx = { workspace = true, package = \"other\" }\n",
        );
    });
    assert_problems(
        &found,
        &[
            "framework/math-model/Cargo.toml: [dependencies] kalyx: may not rename a dependency",
            &declares_kalyx("framework/math-model/Cargo.toml", "dependencies", "kalyx"),
        ],
    );
}

#[test]
fn an_inherited_entry_naming_kalyx_is_not_kalyx_when_its_root_declares_another() {
    let found = problems_with(|files| {
        declare(files, "framework", "calc = \"=1.0.0\"");
        append(
            files,
            "framework/math-model/Cargo.toml",
            "\n[dependencies]\ncalc = { workspace = true, package = \"kalyx\" }\n",
        );
    });
    assert_eq!(
        found,
        ["framework/math-model/Cargo.toml: [dependencies] calc: may not rename a dependency"]
    );
}

#[test]
fn xtask_may_not_declare_kalyx() {
    let found = problems_with(|files| {
        append(
            files,
            "xtask/Cargo.toml",
            "kalyx = \"=0.1.0\"\nalgebra.workspace = true\n",
        );
        append(
            files,
            "xtask/Cargo.toml",
            "\n[target.'cfg(unix)'.dev-dependencies]\ncalc = { version = \"=0.1.0\", package = \"kalyx\" }\n\n[workspace.dependencies]\nkalyx = \"=0.1.0\"\nalgebra = { version = \"=0.1.0\", package = \"kalyx\" }\n",
        );
    });
    assert_problems(
        &found,
        &[
            &declares_kalyx("xtask/Cargo.toml", "dependencies", "kalyx"),
            &declares_kalyx(
                "xtask/Cargo.toml",
                "target.'cfg(unix)'.dev-dependencies",
                "calc",
            ),
            "xtask/Cargo.toml: [target.'cfg(unix)'.dev-dependencies] calc: may not rename a dependency",
            &declares_kalyx("xtask/Cargo.toml", "workspace.dependencies", "kalyx"),
            // `algebra`, inherited from the renaming declaration in the
            // `[workspace.dependencies]` of xtask itself.
            &declares_kalyx("xtask/Cargo.toml", "dependencies", "algebra"),
            &declares_kalyx("xtask/Cargo.toml", "workspace.dependencies", "algebra"),
            "xtask/Cargo.toml: [workspace.dependencies] algebra: may not rename a dependency",
        ],
    );
}

#[test]
fn an_optional_kalyx_is_still_kalyx() {
    let found = problems_with(|files| {
        // kosmo-ui already has a [dependencies] table.
        edit(
            files,
            "framework/ui/Cargo.toml",
            "\n[dependencies]\n",
            "\n[dependencies]\nkalyx = { workspace = true, optional = true }\n",
        );
    });
    assert_problems(
        &found,
        &[&declares_kalyx(
            "framework/ui/Cargo.toml",
            "dependencies",
            "kalyx",
        )],
    );
}

#[test]
fn an_inherited_kalyx_that_no_root_declares_is_still_kalyx() {
    // With no declaration to inherit from, the key names the package.
    let found = problems_with(|files| {
        append(files, "xtask/Cargo.toml", "kalyx.workspace = true\n");
    });
    assert_eq!(
        found,
        [declares_kalyx("xtask/Cargo.toml", "dependencies", "kalyx")]
    );
}

#[test]
fn an_inherited_kalyx_that_its_root_does_not_declare_is_still_kalyx() {
    // The root has a [workspace.dependencies] table, without kalyx in it.
    let found = problems_with(|files| {
        append(
            files,
            "desktop/shell/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_problems(
        &found,
        &[
            &declares_kalyx("desktop/shell/Cargo.toml", "dependencies", "kalyx"),
            "desktop/shell/Cargo.toml: [dependencies] kalyx: desktop/Cargo.toml does not declare it",
        ],
    );
}

#[test]
fn kalyx_is_found_in_every_target_table_of_a_manifest() {
    // The first table, in the order in which the rule reads them, is
    // valid; the second declares kalyx.
    let found = problems_with(|files| {
        append(
            files,
            "framework/render/Cargo.toml",
            "\n[target.'cfg(unix)'.dependencies]\nkosmo-types.workspace = true\n\n[target.'cfg(windows)'.dependencies]\nkalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [declares_kalyx(
            "framework/render/Cargo.toml",
            "target.'cfg(windows)'.dependencies",
            "kalyx"
        )]
    );
}

#[test]
fn a_crate_named_like_the_kalyx_adapter_may_not_declare_kalyx() {
    // Names that end with the adapter's name, or with which it ends. In
    // `framework/`, `math-kalyx` would have the adapter's directory, so it is
    // a crate of `display/`.
    for (name, workspace, layer) in [
        ("extra-kosmo-math-kalyx", "framework", "F1"),
        ("math-kalyx", "display", "D3"),
    ] {
        let mut crates = CRATES.to_vec();
        crates.push((name, workspace, layer, "", &["kalyx"]));
        let mut files = layout_of(&crates, &DECLARED);
        declare(&mut files, "framework", "kalyx = \"=0.1.0\"");
        if workspace != "framework" {
            declare(&mut files, workspace, "kalyx = \"=0.1.0\"");
        }
        assert_eq!(
            check(&tree(&files), &ALL),
            [declares_kalyx(
                &format!("{workspace}/{}/Cargo.toml", dir_of(name)),
                "dependencies",
                "kalyx"
            )]
        );
    }
}

#[test]
fn crates_of_the_display_workspace_may_not_declare_kalyx() {
    let found = problems_with(|files| {
        declare(files, "display", "kalyx = \"=0.1.0\"");
        append(
            files,
            "display/server/Cargo.toml",
            "kalyx.workspace = true\n",
        );
    });
    assert_eq!(
        found,
        [declares_kalyx(
            "display/server/Cargo.toml",
            "dependencies",
            "kalyx"
        )]
    );
}

#[test]
fn crates_may_reach_kalyx_through_the_adapter() {
    let found = problems_with(|files| {
        declare(
            files,
            "framework",
            "kosmo-math-kalyx = { path = \"math-kalyx\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "framework/sdk/Cargo.toml",
            "kosmo-math-kalyx.workspace = true\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

// The test clock.

/// The problem of `item` at `path` and `line` in test code.
fn clock_read(path: &str, line: usize, item: &str) -> String {
    format!("{path}:{line}: {item} in test code; tests take time from an injected clock")
}

/// Adds the crate `name` of the layer `layer` in `workspace`, with `marks`
/// besides those of the valid layout, to the table, the members of its
/// root and the tracked files.
fn add_crate(files: &mut Files, name: &str, workspace: &str, layer: &str, marks: &str) {
    let dir = dir_of(name);
    append(
        files,
        TABLE,
        &format!(
            "\n[crates.{name}]\npath = \"{workspace}/{dir}\"\nlayer = \"{layer}\"\nexport = false\npure-core = false\npublish = false\n{marks}"
        ),
    );
    edit(
        files,
        &format!("{workspace}/Cargo.toml"),
        "members = [",
        &format!("members = [\"{dir}\", "),
    );
    files.insert(
        format!("{workspace}/{dir}/Cargo.toml"),
        crate_manifest(name, &[]),
    );
    files.insert(
        format!("{workspace}/{dir}/src/lib.rs"),
        format!("#![forbid(unsafe_code)] // {name}\n"),
    );
}

#[test]
fn local_sockets_and_shared_memory_categories_allow_their_boundary_items() {
    let found = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/client\"\n",
            "path = \"framework/client\"\nplatform = [\"local-sockets\", \"shared-memory\"]\n",
        );
        append(
            files,
            "framework/client/src/lib.rs",
            "use std::io::{Error, ErrorKind, IoSlice, IoSliceMut, Read, Result, Write};\nuse std::os::fd::{AsFd, OwnedFd};\nuse std::os::unix::io::FromRawFd;\nuse std::os::unix::net::UnixStream;\npub fn f(s: &UnixStream, fd: OwnedFd) -> Result<()> {\n    let _ = (s, fd.as_fd(), Error::last_os_error(), ErrorKind::WouldBlock);\n    Ok(())\n}\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());

    let bad = problems_with(|files| {
        edit(
            files,
            TABLE,
            "path = \"framework/client\"\n",
            "path = \"framework/client\"\nplatform = [\"local-sockets\", \"shared-memory\"]\n",
        );
        append(
            files,
            "framework/client/src/lib.rs",
            "pub fn f() {\n    let _ = std::io::stdout();\n}\n",
        );
    });
    assert_eq!(
        bad,
        [forbidden(
            "framework/client/src/lib.rs",
            3,
            "the crate kosmo-client, registered for local-sockets, shared-memory,",
            "std::io",
            Some("standard-streams")
        )]
    );

    let multi = problems_with(|files| {
        append(
            files,
            RENDER_LIB,
            "pub fn f() -> std::io::Result<()> {\n    Ok(())\n}\n",
        );
    });
    assert_eq!(
        multi,
        [
            "framework/render/src/lib.rs:2: the core library kosmo-render may not use std::io::Result; only a crate registered for one of the platform categories standard-streams, local-sockets may"
        ]
    );
}

#[test]
fn missing_forbid_unsafe_code_on_a_normal_crate_is_rejected() {
    let found = problems_with(|files| {
        files.insert(
            RENDER_LIB.to_string(),
            "//! Missing forbid.\npub fn ok() {}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        ["framework/render/src/lib.rs: the crate kosmo-render must have #![forbid(unsafe_code)]"]
    );
}

#[test]
fn unsafe_code_in_unauthorized_module_of_host_transport_crate_is_rejected() {
    let found = problems_with(|files| {
        files.insert(
            "framework/client/src/lib.rs".to_string(),
            "#![deny(unsafe_code)]\nmod bad;\n".to_string(),
        );
        files.insert(
            "framework/client/src/bad.rs".to_string(),
            "#[allow(unsafe_code, reason = \"not allowed here\")]\npub fn nope() {}\n".to_string(),
        );
        files.insert(
            "framework/client/src/host_sys.rs".to_string(),
            "#[allow(unsafe_code, reason = \"allowed in host_sys\")]\npub fn ok() {\n    unsafe {}\n}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            "framework/client/src/bad.rs:1: only the host-transport modules of kosmo-client may use allow(unsafe_code)"
        ]
    );
}

#[test]
fn unsafe_code_in_integration_tests_of_normal_crate_is_rejected() {
    let found = problems_with(|files| {
        files.insert(
            "framework/render/tests/bad_unsafe.rs".to_string(),
            "#[allow(unsafe_code, reason = \"tests must not use unsafe\")]\n#[test]\nfn t() {\n    unsafe {}\n}\n"
                .to_string(),
        );
    });
    assert_eq!(
        found,
        [
            "framework/render/tests/bad_unsafe.rs:1: integration tests of kosmo-render may not use allow(unsafe_code)",
            "framework/render/tests/bad_unsafe.rs:4: integration tests of kosmo-render may not use unsafe",
        ]
    );
}

#[test]
fn rejects_sleeps_and_wall_clock_reads_in_tests() {
    let path = "framework/math-model/tests/wait.rs";
    let found = problems_with(|files| {
        files.insert(
            path.to_string(),
            "#[test]\nfn waits() {\n    std::thread::sleep(core::time::Duration::from_millis(1));\n    let _ = std::time::SystemTime::now();\n}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            clock_read(path, 3, "std::thread::sleep"),
            clock_read(path, 4, "std::time::SystemTime::now"),
        ]
    );
}

#[test]
fn test_modules_are_read_through_their_imports() {
    // kosmo-jobs is registered for threads, so only the test clock reports.
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "#[cfg(test)]\nmod tests {\n    use std::thread;\n    fn waits(d: core::time::Duration) {\n        thread::sleep(d);\n    }\n}\n",
        );
    });
    assert_eq!(found, [clock_read(lib, 6, "std::thread::sleep")]);
}

#[test]
fn the_files_of_test_modules_are_test_code() {
    let found = problems_with(|files| {
        append(files, "framework/jobs/src/lib.rs", "mod x;\n");
        files.insert(
            "framework/jobs/src/x.rs".to_string(),
            "#[cfg(test)]\nmod tests;\n".to_string(),
        );
        files.insert(
            "framework/jobs/src/x/tests.rs".to_string(),
            "mod support;\nfn waits(d: core::time::Duration) {\n    std::thread::sleep(d);\n}\n"
                .to_string(),
        );
        // The modules of a test module are test code too.
        files.insert(
            "framework/jobs/src/x/tests/support.rs".to_string(),
            "use std::thread::*;\nfn waits(d: core::time::Duration) {\n    sleep(d);\n}\n"
                .to_string(),
        );
    });
    assert_eq!(
        found,
        [
            clock_read("framework/jobs/src/x/tests.rs", 3, "std::thread::sleep"),
            clock_read(
                "framework/jobs/src/x/tests/support.rs",
                3,
                "std::thread::sleep"
            ),
        ]
    );
}

/// Each item, field or statement ends before the word `next`.
#[test]
fn an_item_ends_with_its_last_token() {
    for text in [
        "if a < b { 1 } next;",
        "if a { 1 } else if let S { c } = d { 2 } else { 3 } next;",
        "if let S { a } | T { a } = b { a } next;",
        "match a { 1 => {}, _ => {} } next;",
        "match a { _ => b }.run(|| {}); next;",
        "match a { _ => b }?; next { c }",
        "for S { a } in b { a } next;",
        "while a { b } next;",
        "'name: loop { break } next;",
        "'name: { a } next;",
        "{ a; b } next;",
        "unsafe { a } next;",
        "const { a } next;",
        "async { a }; next;",
        "if unsafe { a } < b { c } next;",
        "if a && const { b } { c } next;",
        "if { a } { b } else if unsafe { c } { d } next;",
        "while { a } != b { c } next;",
        "match { a } { _ => {} } next;",
        "while let S { a } = { b } { c } next;",
        "if a && { b } { c } next;",
        "if a? { b } next;",
        "for a in 0.. { b } next;",
        "for a in { b } { c } next;",
        "for a in unsafe { b }.c() { d } next;",
        "if a == None::<u8> { b } next;",
        "if a == None::<S<u8, u8>> { b } next;",
        "if a > { b } { c } next;",
        "if a < b && c > { d } { e } next;",
        "if a >> { b } == c { d } next;",
        "if a::<u8>() > { b } { c } next;",
        "if a as s<u8, u8> == b { c } next;",
        "if <T<u8, u8> as S>::A { b } next;",
        "if MAX < a && b > { c } { d } next;",
        "if a == None::<fn() -> u8> { b } next;",
        "S { a } if a < b => { c } next => {}",
        "S { a } if a < b => c, next => {}",
        "S { a } if a <= b => if c { d } else { e } next => {}",
        "S { a } => unsafe { a } next => {}",
        "S { a } => { b }.c(), next => if d { e }",
        "S { a } => { b }?, next => {}",
        "S { a } => { b }.c() < d, next => if e { f }",
        "S { a } => { b }.c() == 0 && MAX < d, next => if e { f }",
        "S { a } => { b }.c() as u8 <= d, next => if e { f }",
        "S { a } => { b }.c() as a::s<u8, u8>, next => if e { f }",
        "S { a } => { b }.c::<fn() -> u8, u8>(), next => if e { f }",
        "S { a } => match b { _ => c }.d::<u8, u8>(), next => if e { f }",
        "S { a } => b < c, next => {}",
        "S { a } => |b: S<u8, u8>| b, next => {}",
        "S { a } => |b: &S<u8, u8>| b, next => {}",
        "S { a } => |b: &'c mut ::s::S<u8, u8>| b, next => {}",
        "S { a } => |b| -> a::S<u8, u8> { b }, next => {}",
        "S { a } => <S<u8, u8>>::f(), next => {}",
        "S { a } => b == <S<u8, u8> as T>::A, next => {}",
        "S { a } => |b| -> <S<u8, u8> as T>::A { b }, next => {}",
        "S { a } => b? < c, next => {}",
        "S { a } => b::<u8> < c, next => {}",
        "S { a } => 1 << b, next => {}",
        "S { a } => b as u8 * c < d, next => {}",
        "S { a } => b > c && d < e, next => {}",
        "S { a } => ::b::C < d, next => {}",
        "if a == b as *const S<u8> { c } next;",
        "if a == b as ::s::S<u8> { c } next;",
        "if a == b as &dyn S<u8> { c } next;",
        "if a == b as fn(u8) -> S<u8> { c } next;",
        "S { a } => b as fn(u8) -> u8, next => {}",
        "S { a } if b == c as fn(u8) => d, next => {}",
        "S { a } => T { a }, next => {}",
        "a: b > { c }, next: d",
        "#[allow(x)] #[allow(y)] { a } next;",
        "unsafe fn f<T>() -> S<T> { a } next",
        "pub(crate) struct A { a: u8 } next",
        "impl a::B for C { a } next",
        "const A: S = S { a: 1 }; next",
        "let a = if b { 1 } else { 2 }; next;",
        "vec! { 1 } next;",
        "a: fn(u8) -> S<u8, u8>, next: u8",
        "a: Box<dyn Fn(u8)>, next: u8",
        "a: S<fn() -> u8, u8>, next: u8",
    ] {
        let trees: Vec<_> = source::tokens(text).into_iter().flatten().collect();
        let next = trees.get(clock::item_end(&trees, 0) + 1);
        assert_eq!(
            next.map(ToString::to_string).as_deref(),
            Some("next"),
            "{text}"
        );
    }
}

#[test]
fn files_that_tests_bring_in_by_path_are_test_code() {
    let found = problems_with(|files| {
        append(
            files,
            "framework/jobs/src/lib.rs",
            "#[cfg(test)]\n#[path = \"fixtures/clock.rs\"]\nmod clock;\n#[path = \"fixtures/timer.rs\"]\n#[cfg(test)]\nmod timer;\n#[test]\nfn waits() {\n    include!(\"waits.rs\");\n}\n",
        );
        for name in ["fixtures/clock.rs", "fixtures/timer.rs", "waits.rs"] {
            files.insert(
                format!("framework/jobs/src/{name}"),
                "std::thread::sleep(core::time::Duration::ZERO);\n".to_string(),
            );
        }
    });
    assert_eq!(
        found,
        [
            clock_read(
                "framework/jobs/src/fixtures/clock.rs",
                1,
                "std::thread::sleep"
            ),
            clock_read(
                "framework/jobs/src/fixtures/timer.rs",
                1,
                "std::thread::sleep"
            ),
            clock_read("framework/jobs/src/waits.rs", 1, "std::thread::sleep"),
        ]
    );
}

#[test]
fn test_functions_and_cfg_conditions_with_test_are_test_code() {
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "pub fn pause(d: core::time::Duration) {\n    std::thread::sleep(d);\n}\n#[test]\nfn waits() {\n    pause(core::time::Duration::ZERO);\n    std::thread::sleep(core::time::Duration::ZERO);\n}\n#[cfg(not(test))]\nfn never() {\n    std::thread::sleep(core::time::Duration::ZERO);\n}\n",
        );
        // kosmo is registered for the real clock.
        append(
            files,
            "desktop/kosmo/src/lib.rs",
            "pub fn now() -> std::time::SystemTime {\n    std::time::SystemTime::now()\n}\n#[cfg(all(test, unix))]\nfn also() -> std::time::SystemTime {\n    std::time::SystemTime::now()\n}\n",
        );
    });
    // Code outside tests is left to the platform boundary, which allows
    // threads to kosmo-jobs.
    assert_eq!(
        found,
        [
            clock_read("desktop/kosmo/src/lib.rs", 7, "std::time::SystemTime::now"),
            clock_read(lib, 8, "std::thread::sleep"),
        ]
    );
}

#[test]
fn a_let_statement_with_a_test_attribute_ends_at_its_semicolon() {
    // kosmo-jobs is registered for threads, so only the test clock reports.
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "pub fn outer() {\n    #[cfg(test)]\n    let f = |a: u8,\n             d: core::time::Duration| std::thread::sleep(d);\n    #[cfg(test)]\n    let n = vec! {\n        0\n    }\n    .iter()\n    .map(|_| std::thread::sleep(core::time::Duration::ZERO))\n    .count();\n    std::thread::sleep(core::time::Duration::ZERO);\n}\n",
        );
    });
    assert_eq!(
        found,
        [
            clock_read(lib, 5, "std::thread::sleep"),
            clock_read(lib, 11, "std::thread::sleep"),
        ]
    );
}

#[test]
fn an_inner_cfg_test_makes_a_module_test_code() {
    let found = problems_with(|files| {
        append(files, "framework/jobs/src/lib.rs", "mod checks;\n");
        files.insert(
            "framework/jobs/src/checks.rs".to_string(),
            "//! Checks.\n#![cfg(test)]\nfn waits(d: core::time::Duration) {\n    std::thread::sleep(d);\n}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [clock_read(
            "framework/jobs/src/checks.rs",
            4,
            "std::thread::sleep"
        )]
    );
}

#[test]
fn the_sources_of_the_testkit_and_of_test_layers_are_test_code() {
    let found = problems_with(|files| {
        add_crate(
            files,
            "kosmo-testkit",
            "framework",
            "F0",
            "platform = [\"real-clock\"]\n",
        );
        append(
            files,
            "framework/testkit/src/lib.rs",
            "use std::time::SystemTime;\npub fn now() -> SystemTime {\n    SystemTime::now()\n}\n",
        );
        add_crate(
            files,
            "kosmo-integration",
            "framework",
            "F4",
            "platform = [\"threads\"]\n",
        );
        append(
            files,
            "framework/integration/src/lib.rs",
            "pub fn pause(d: core::time::Duration) {\n    std::thread::sleep(d);\n}\n",
        );
    });
    assert_eq!(
        found,
        [
            clock_read("framework/integration/src/lib.rs", 3, "std::thread::sleep"),
            clock_read(
                "framework/testkit/src/lib.rs",
                4,
                "std::time::SystemTime::now"
            ),
        ]
    );
}

#[test]
fn types_comments_and_strings_are_not_clock_reads() {
    let found = problems_with(|files| {
        files.insert(
            "framework/math-model/tests/files.rs".to_string(),
            "//! std::thread::sleep(d) in a comment.\nuse std::time::SystemTime;\n/// ```\n/// std::thread::sleep(d);\n/// ```\nfn modified(at: Option<SystemTime>) -> &'static str {\n    // let _ = std::time::SystemTime::now();\n    let _ = (at, SystemTime::UNIX_EPOCH);\n    \"std::time::SystemTime::now()\"\n}\n".to_string(),
        );
        append(
            files,
            "framework/math-model/src/lib.rs",
            "/// Not a doc test: std::thread::sleep(d).\n///\n/// ```text\n/// std::thread::sleep(d);\n/// ```\n///\n/// ```ignore\n/// std::thread::sleep(d);\n/// ```\npub const NAME: &str = \"std::thread::sleep\";\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn doc_tests_are_test_code() {
    let lib = "framework/math-model/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "//! ```\n//! # use std::thread;\n//! thread::sleep(d);\n//! ```\n/// ```compile_fail\n/// let _ = std::time::SystemTime::now();\n/// ```\n///\n/// ```no_run\n/// std::thread::sleep(d);\n/// ```\n#[doc = \"```should_panic,edition2024\\nstd::thread::sleep(d);\\n```\"]\npub fn f() {}\n/**\n * ```rust\n * std::thread::sleep(d);\n * ```\n */\npub fn g() {}\n",
        );
    });
    assert_eq!(
        found,
        [
            clock_read(lib, 4, "std::thread::sleep"),
            clock_read(lib, 7, "std::time::SystemTime::now"),
            clock_read(lib, 11, "std::thread::sleep"),
            clock_read(lib, 13, "std::thread::sleep"),
            clock_read(lib, 17, "std::thread::sleep"),
        ]
    );
}

#[test]
fn doc_tests_are_read_by_their_tags_classes_and_cfg_attr() {
    let lib = "framework/math-model/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            r##"/// ```should_panic,text
/// std::thread::sleep(d);
/// ```
///
/// ```no_run,foo
/// std::thread::sleep(d);
/// ```
///
/// ```rust2021
/// std::thread::sleep(d);
/// ```
///
/// ```{.rust}
/// std::thread::sleep(d);
/// ```
///
/// ```{class="a b"}
/// std::thread::sleep(d);
/// ```
///
/// ```ignore,ignore-x86_64
/// std::thread::sleep(d);
/// ```
///
/// ```ignore-x86_64,text
/// std::thread::sleep(d);
/// ```
///
/// ```E0277
/// std::thread::sleep(d);
/// ```
#[cfg_attr(unix, cfg_attr(all(), doc = "```\nstd::thread::sleep(d);\n```"))]
pub fn f() {}
/// ```custom,rust
/// std::thread::sleep(d);
/// ```
///
/// ```text {.rust}
/// std::thread::sleep(d);
/// ```
///
/// ```ignore,rust
/// std::thread::sleep(d);
/// ```
pub fn g() {}
"##,
        );
    });
    // Only `custom`, other tags and `ignore` alone keep a block out.
    assert_eq!(
        found,
        [3, 7, 11, 15, 19, 23, 27, 31, 33].map(|line| clock_read(lib, line, "std::thread::sleep"))
    );
}

#[test]
fn doc_tests_with_an_edition_a_harness_or_spaces_are_rust() {
    let lib = "framework/math-model/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "/// ```edition2021\n/// std::thread::sleep(d);\n/// ```\n///\n/// ```test_harness,text\n/// std::thread::sleep(d);\n/// ```\n///\n/// ```standalone_crate,text\n/// std::thread::sleep(d);\n/// ```\n///\n/// ```should_panic text\n/// std::thread::sleep(d);\n/// ```\npub fn f() {}\n",
        );
    });
    assert_eq!(
        found,
        [3, 7, 11, 15].map(|line| clock_read(lib, line, "std::thread::sleep"))
    );
}
#[test]
fn a_doc_test_that_is_not_rust_tokens_is_reported() {
    let lib = "framework/math-model/src/lib.rs";
    let found = problems_with(|files| {
        append(
            files,
            lib,
            "/// ```\n/// let a = 1;\n/// let s = \"open;\n/// ```\npub fn f() {}\n",
        );
    });
    // The line in the file is that of the string in the block.
    assert_problems(
        &found,
        &[&format!(
            "{lib}:4: the doc test cannot be read as Rust tokens"
        )],
    );
}

#[test]
fn benches_examples_and_nested_items_are_test_code() {
    // kosmo-jobs is registered for threads, so only the test clock reports.
    let lib = "framework/jobs/src/lib.rs";
    let found = problems_with(|files| {
        files.insert(
            "framework/math-model/benches/b.rs".to_string(),
            "fn main() { std::thread::sleep(core::time::Duration::ZERO); }\n".to_string(),
        );
        files.insert(
            "framework/math-model/examples/e.rs".to_string(),
            "fn main() { let _ = std::time::SystemTime::now(); }\n".to_string(),
        );
        append(
            files,
            lib,
            r##"pub struct S;
impl S {
    /// ```
    /// std::thread::sleep(d);
    /// ```
    pub fn f() {}
    /// A block that is not closed ends with the document.
    ///
    /// ```
    /// std::thread::sleep(d);
    pub fn h() {}
    #[cfg(test)]
    fn g()
    where
        u8: Copy,
        u16: Copy,
    {
        std::thread::sleep(core::time::Duration::ZERO);
    }
}
mod inner {
    #![cfg(test)]
    fn a() {}
    fn waits(d: core::time::Duration) {
        std::thread::sleep(d);
    }
}
"##,
        );
    });
    assert_eq!(
        found,
        [
            clock_read(lib, 5, "std::thread::sleep"),
            clock_read(lib, 11, "std::thread::sleep"),
            clock_read(lib, 19, "std::thread::sleep"),
            clock_read(lib, 26, "std::thread::sleep"),
            clock_read("framework/math-model/benches/b.rs", 1, "std::thread::sleep"),
            clock_read(
                "framework/math-model/examples/e.rs",
                1,
                "std::time::SystemTime::now"
            ),
        ]
    );
}

#[test]
fn the_tests_of_tools_are_test_code() {
    let found = problems_with(|files| {
        files.insert(
            "xtask/src/main.rs".to_string(),
            "fn main() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn waits() {\n        std::thread::sleep(core::time::Duration::ZERO);\n    }\n}\n".to_string(),
        );
        files.insert(
            "xtask/tests/run.rs".to_string(),
            "use std::time::SystemTime as Wall;\n#[test]\nfn reads() {\n    let _ = Wall::now();\n}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            clock_read("xtask/src/main.rs", 6, "std::thread::sleep"),
            clock_read("xtask/tests/run.rs", 4, "std::time::SystemTime::now"),
        ]
    );
}

// Call probes and test hooks.

/// The valid layout with the platform interface and the testkit in layer
/// F0, the headless backend in F1 as in this repository, and a crate
/// kosmo-x in F1 without dependencies.
fn with_probes(files: &mut Files) {
    add_crate(files, "kosmo-platform", "framework", "F0", "");
    add_crate(
        files,
        "kosmo-testkit",
        "framework",
        "F0",
        "same-layer = [\"kosmo-platform\"]\n",
    );
    add_crate(files, "kosmo-backend-headless", "framework", "F1", "");
    add_crate(files, "kosmo-x", "framework", "F1", "");
    declare(
        files,
        "framework",
        "kosmo-platform = { path = \"platform\", version = \"=0.1.0-dev.1\" }\nkosmo-testkit = { path = \"testkit\", version = \"=0.1.0-dev.1\" }",
    );
    append(
        files,
        "framework/platform/Cargo.toml",
        "\n[features]\ntest-hooks = []\n",
    );
    append(
        files,
        "framework/testkit/Cargo.toml",
        "\n[dependencies]\nkosmo-platform = { workspace = true, features = [\"test-hooks\"] }\n",
    );
    append(
        files,
        "framework/backend-headless/Cargo.toml",
        "\n[features]\ntest-hooks = [\"kosmo-platform/test-hooks\"]\n\n[dependencies]\nkosmo-platform.workspace = true\n\n[dev-dependencies]\nkosmo-testkit.workspace = true\n",
    );
}

/// The problems of the layout of [`with_probes`] after `change`.
fn probes_with(change: impl FnOnce(&mut Files)) -> Vec<String> {
    problems_with(|files| {
        with_probes(files);
        change(files);
    })
}

#[test]
fn rejects_a_normal_dependency_on_the_testkit() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[dependencies]\nkosmo-testkit = { workspace = true }\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/x/Cargo.toml: [dependencies] kosmo-testkit: is a normal dependency; only the feature call-probes may turn it on, as an optional dependency"
        ]
    );
}

#[test]
fn an_optional_testkit_that_only_call_probes_turns_on_passes() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ncall-probes = [\"dep:kosmo-testkit\"]\nother = [\"kosmo-testkit?/x\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn only_call_probes_turns_on_the_testkit() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\nextra = [\"dep:kosmo-testkit\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\n",
        );
    });
    let at = "framework/x/Cargo.toml: [dependencies] kosmo-testkit:";
    assert_eq!(
        found,
        [
            format!(
                "{at} the feature call-probes must turn it on with \"dep:kosmo-testkit\", the only feature that does"
            ),
            format!("{at} the feature extra turns it on; only call-probes may"),
        ]
    );
}

#[test]
fn default_features_do_not_turn_on_call_probes() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ndefault = [\"call-probes\"]\ncall-probes = [\"dep:kosmo-testkit\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\n",
        );
    });
    assert_eq!(
        found,
        [
            "framework/x/Cargo.toml: the default features turn on call-probes; call probes and test hooks stay off by default"
        ]
    );
}

#[test]
fn default_features_are_expanded_through_the_feature_table() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/sdk/Cargo.toml",
            "\n[features]\ndefault = [\"probes\"]\nprobes = [\"kosmo-ui/call-probes\", \"hooks\"]\nhooks = [\"kosmo-x?/test-hooks\", \"test-hooks\"]\ntest-hooks = []\n",
        );
    });
    let at = "framework/sdk/Cargo.toml: the default features turn on";
    let off = "call probes and test hooks stay off by default";
    // probes and hooks are features of their own as well.
    let other = "framework/sdk/Cargo.toml: the feature";
    let only = "only call-probes and test-hooks turn them on";
    assert_eq!(
        found,
        [
            format!("{at} kosmo-ui/call-probes through probes; {off}"),
            format!("{at} kosmo-x?/test-hooks through probes; {off}"),
            format!("{at} test-hooks through probes; {off}"),
            format!("{other} hooks turns on kosmo-x?/test-hooks; {only}"),
            format!("{other} hooks turns on test-hooks; {only}"),
            format!("{other} probes turns on kosmo-ui/call-probes; {only}"),
            format!("{other} probes turns on kosmo-x?/test-hooks through hooks; {only}"),
            format!("{other} probes turns on test-hooks through hooks; {only}"),
        ]
    );
}

#[test]
fn features_other_than_call_probes_and_test_hooks_do_not_turn_them_on() {
    let found = probes_with(|files| {
        // A dependency that turns on another feature of the platform
        // interface, which turns on its test hooks.
        append(
            files,
            "framework/platform/Cargo.toml",
            "all = [\"test-hooks\"]\n",
        );
        // A program that turns on a feature of the facade, which turns on
        // features of kosmo-x that turn on its call probes and the test
        // hooks of the platform interface.
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ncall-probes = [\"dep:kosmo-testkit\"]\nextra = [\"call-probes\"]\nhooks = [\"kosmo-platform/test-hooks\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\nkosmo-platform = { workspace = true, features = [\"all\"] }\n",
        );
        declare(
            files,
            "framework",
            "kosmo-x = { path = \"x\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            "framework/sdk/Cargo.toml",
            "[dependencies]\n",
            "[dependencies]\nkosmo-x.workspace = true\n",
        );
        append(
            files,
            "framework/sdk/Cargo.toml",
            "\n[features]\nextra = [\"kosmo-x/extra\", \"kosmo-x/hooks\"]\n",
        );
        edit(
            files,
            "desktop/calc/Cargo.toml",
            "kosmo-sdk.workspace = true\n",
            "kosmo-sdk = { workspace = true, features = [\"extra\"] }\n",
        );
    });
    let only = "only call-probes and test-hooks turn them on";
    assert_eq!(
        found,
        [
            format!("framework/platform/Cargo.toml: the feature all turns on test-hooks; {only}"),
            format!("framework/x/Cargo.toml: the feature extra turns on call-probes; {only}"),
            format!(
                "framework/x/Cargo.toml: the feature hooks turns on kosmo-platform/test-hooks; {only}"
            ),
        ]
    );
}

#[test]
fn test_hooks_turn_on_no_call_probes_and_only_tests_turn_them_on() {
    let crate_x = "kosmo-x = { path = \"x\", version = \"=0.1.0-dev.1\" }";
    // A crate other than the platform interface or a backend with test
    // hooks of its own that an ordinary dependency turns on.
    let ordinary = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ntest-hooks = [\"kosmo-platform/test-hooks\"]\n\n[dependencies]\nkosmo-platform.workspace = true\n",
        );
        declare(files, "framework", crate_x);
        edit(
            files,
            "framework/sdk/Cargo.toml",
            "[dependencies]\n",
            "[dependencies]\nkosmo-x = { workspace = true, features = [\"test-hooks\"] }\n",
        );
    });
    // Test hooks that turn on the crate's own call probes.
    let own = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ncall-probes = [\"dep:kosmo-testkit\"]\ntest-hooks = [\"call-probes\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\n",
        );
        declare(files, "framework", crate_x);
        edit(
            files,
            "framework/sdk/Cargo.toml",
            "[dependencies]\n",
            "[dependencies]\nkosmo-x = { workspace = true, features = [\"test-hooks\"] }\n",
        );
    });
    // The test hooks of a backend, which a dev-dependency may turn on,
    // that turn on the call probes of a dependency.
    let backend = probes_with(|files| {
        edit(
            files,
            "framework/backend-headless/Cargo.toml",
            "test-hooks = [\"kosmo-platform/test-hooks\"]\n",
            "test-hooks = [\"kosmo-platform/test-hooks\", \"kosmo-x/call-probes\"]\n",
        );
        edit(
            files,
            "framework/backend-headless/Cargo.toml",
            "kosmo-platform.workspace = true\n",
            "kosmo-platform.workspace = true\nkosmo-x.workspace = true\n",
        );
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[features]\ncall-probes = [\"dep:kosmo-testkit\"]\n\n[dependencies]\nkosmo-testkit = { workspace = true, optional = true }\n",
        );
        declare(
            files,
            "framework",
            "kosmo-x = { path = \"x\", version = \"=0.1.0-dev.1\" }\nkosmo-backend-headless = { path = \"backend-headless\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            TABLE,
            "path = \"framework/backend-headless\"\n",
            "path = \"framework/backend-headless\"\nsame-layer = [\"kosmo-x\"]\n",
        );
        edit(
            files,
            "framework/sdk/Cargo.toml",
            "[dependencies]\n",
            "[dev-dependencies]\nkosmo-backend-headless = { workspace = true, features = [\"test-hooks\"] }\n\n[dependencies]\n",
        );
    });
    let declared = "framework/sdk/Cargo.toml: [dependencies] kosmo-x: turns on kosmo-x/test-hooks; only dev-dependencies and the dependency of kosmo-testkit on kosmo-platform turn on test hooks";
    let command_line = "only the command line turns on call probes";
    assert_eq!(ordinary, [declared.to_string()]);
    assert_eq!(
        own,
        [
            declared.to_string(),
            format!(
                "framework/x/Cargo.toml: the feature test-hooks turns on call-probes; {command_line}"
            ),
        ]
    );
    assert_eq!(
        backend,
        [format!(
            "framework/backend-headless/Cargo.toml: the feature test-hooks turns on kosmo-x/call-probes; {command_line}"
        )]
    );
}

#[test]
fn no_dependency_declaration_turns_on_call_probes() {
    let found = probes_with(|files| {
        edit(
            files,
            "desktop/calc/Cargo.toml",
            "kosmo-sdk.workspace = true\n",
            "kosmo-sdk = { workspace = true, features = [\"kosmo-ui/call-probes\"] }\n",
        );
        append(
            files,
            "framework/sdk/Cargo.toml",
            "\n[dev-dependencies]\nkosmo-ui = { workspace = true, features = [\"call-probes\"] }\n",
        );
        edit(
            files,
            "framework/Cargo.toml",
            "kosmo-render = { path = \"render\", version = \"=0.1.0-dev.1\" }",
            "kosmo-render = { path = \"render\", version = \"=0.1.0-dev.1\", features = [\"call-probes\"] }",
        );
    });
    let only = "only the command line turns on call probes";
    assert_eq!(
        found,
        [
            format!(
                "desktop/calc/Cargo.toml: [dependencies] kosmo-sdk: turns on kosmo-ui/call-probes; {only}"
            ),
            format!(
                "framework/Cargo.toml: [workspace.dependencies] kosmo-render: turns on kosmo-render/call-probes; {only}"
            ),
            format!(
                "framework/sdk/Cargo.toml: [dev-dependencies] kosmo-ui: turns on kosmo-ui/call-probes; {only}"
            ),
        ]
    );
}

#[test]
fn only_dev_dependencies_and_the_testkit_turn_on_test_hooks() {
    let found = probes_with(|files| {
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[dependencies]\nkosmo-platform = { workspace = true, features = [\"test-hooks\"] }\n\n[target.'cfg(unix)'.dependencies]\nkosmo-backend-headless = { workspace = true, features = [\"test-hooks\"] }\n\n[dev-dependencies]\nkosmo-backend-headless = { workspace = true, features = [\"test-hooks\"] }\n",
        );
        declare(
            files,
            "framework",
            "kosmo-backend-headless = { path = \"backend-headless\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            TABLE,
            "path = \"framework/x\"\n",
            "path = \"framework/x\"\nsame-layer = [\"kosmo-backend-headless\"]\n",
        );
    });
    let hooks = "only dev-dependencies and the dependency of kosmo-testkit on kosmo-platform turn on test hooks";
    assert_eq!(
        found,
        [
            format!(
                "framework/x/Cargo.toml: [dependencies] kosmo-platform: turns on kosmo-platform/test-hooks; {hooks}"
            ),
            format!(
                "framework/x/Cargo.toml: [target.'cfg(unix)'.dependencies] kosmo-backend-headless: turns on kosmo-backend-headless/test-hooks; {hooks}"
            ),
        ]
    );
}

#[test]
fn feature_gated_integration_tests_must_be_covered_by_check_passes() {
    // Covered passes: single feature, multi-line all(...) with leading comments,
    // and non-feature OS gates all pass.
    let ok = probes_with(|files| {
        files.insert(
            "framework/backend-headless/tests/covered_single.rs".to_string(),
            "//! Doc comment.\n// Regular comment.\n#![cfg(feature = \"test-hooks\")]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/backend-headless/tests/covered_multi.rs".to_string(),
            "//! Multi-line gate.\n#![cfg(\n    all(\n        feature = \"test-hooks\",\n        feature = \"call-probes\",\n    )\n)]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/x/tests/os_only_gate.rs".to_string(),
            "#![cfg(any(target_os = \"linux\", target_os = \"macos\"))]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/x/tests/negated_any_os_gate.rs".to_string(),
            "#![cfg(not(any(feature = \"extra\", target_os = \"windows\")))]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/backend-headless/tests/covered_mixed_negation.rs".to_string(),
            "#![cfg(all(feature = \"test-hooks\", not(any(feature = \"extra\", target_os = \"windows\"))))]\n#[test] fn t() {}\n"
                .to_string(),
        );
    });
    assert_eq!(ok, Vec::<String>::new());

    // Uncovered feature gates (single feature on an uncovered crate,
    // multi-line all(...) requiring a feature not turned on in any pass,
    // any(feature, non-ci-os) not covered by any pass, and malformed cfg).
    let found = probes_with(|files| {
        files.insert(
            "framework/x/tests/uncovered_single.rs".to_string(),
            "//! Leading doc.\n\n#![cfg(feature = \"test-hooks\")]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/backend-headless/tests/uncovered_all.rs".to_string(),
            "// Comment\n#![cfg(\n    all(\n        feature = \"test-hooks\",\n        feature = \"extra-feature\",\n    )\n)]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/backend-headless/tests/uncovered_any_os.rs".to_string(),
            "#![cfg(any(feature = \"extra-feature\", target_os = \"windows\"))]\n#[test] fn t() {}\n"
                .to_string(),
        );
        files.insert(
            "framework/x/tests/malformed_cfg.rs".to_string(),
            "#![cfg(not(feature = \"a\", feature = \"b\"))]\n#[test] fn t() {}\n".to_string(),
        );
    });
    assert_eq!(found.len(), 4, "got {found:?}");
    assert_eq!(
        found[0],
        "framework/backend-headless/tests/uncovered_all.rs:2: #![cfg(...)] gates this integration test on features (extra-feature, test-hooks) that neither check::FEATURE_PASSES nor check::PROBE_PASSES turns on for kosmo-backend-headless in framework"
    );
    assert_eq!(
        found[1],
        "framework/backend-headless/tests/uncovered_any_os.rs:1: #![cfg(...)] gates this integration test on features (extra-feature) that neither check::FEATURE_PASSES nor check::PROBE_PASSES turns on for kosmo-backend-headless in framework"
    );
    assert!(
        found[2].starts_with(
            "framework/x/tests/malformed_cfg.rs: cannot parse Rust file: line 1: invalid #![cfg(...)] predicate:"
        ),
        "unexpected malformed_cfg diagnostic: {}",
        found[2]
    );
    assert_eq!(
        found[3],
        "framework/x/tests/uncovered_single.rs:3: #![cfg(...)] gates this integration test on features (test-hooks) that neither check::FEATURE_PASSES nor check::PROBE_PASSES turns on for kosmo-x in framework"
    );
}

// The tests of the narrowed probe passes.

/// The problems of the layout of [`with_probes`] after `change`, when the
/// probe pass of `framework/` runs only the integration tests `listed`.
fn narrowed_with(listed: &[&str], change: impl FnOnce(&mut Files)) -> Vec<String> {
    let mut files = valid();
    with_probes(&mut files);
    change(&mut files);
    inspect(&tree(&files), &ALL, &[("framework", listed)], None).problems
}

/// Adds the file `path` with `text`.
fn add(files: &mut Files, path: &str, text: &str) {
    files.insert(path.to_string(), text.to_string());
}

/// The problem of a file at `at` that names the feature and that integration
/// tests share.
fn in_shared_file(at: &str) -> String {
    format!(
        "{at}: depends on call-probes in a file that integration tests share; only the file of a test may, so that check::PROBE_TEST_TARGETS can list the test"
    )
}

/// The problem of a unit test or a doc test that names the feature, at `at`.
fn in_test_code(at: &str) -> String {
    format!(
        "{at}: a unit test or a doc test depends on call-probes; the probe pass of framework runs only the integration tests that check::PROBE_TEST_TARGETS lists"
    )
}

/// The problem of a condition at `at` that leaves tests out.
fn leaves_out(at: &str) -> String {
    format!(
        "{at}: leaves tests out of builds without call-probes; the probe pass of framework runs only the integration tests that check::PROBE_TEST_TARGETS lists"
    )
}

/// A test under a `cfg` with the feature, on line 3.
const PROBED_TEST: &str =
    "#[test]\nfn t() {\n    #[cfg(feature = \"call-probes\")]\n    assert!(true);\n}\n";

/// A function whose value the feature changes, on line 2.
const PROBED_HELPER: &str = "pub fn on() -> bool {\n    cfg!(feature = \"call-probes\")\n}\n";

#[test]
fn the_listed_tests_that_depend_on_call_probes_pass() {
    let found = narrowed_with(&["steps", "whole", "without"], |files| {
        add(files, "framework/x/tests/steps.rs", PROBED_TEST);
        add(
            files,
            "framework/backend-headless/tests/whole/main.rs",
            "#![cfg(all(feature = \"test-hooks\", feature = \"call-probes\"))]\n#[test]\nfn t() {}\n",
        );
        add(
            files,
            "framework/x/tests/without.rs",
            "#[test]\nfn t() {\n    assert!(!cfg!(not(feature = r\"call-probes\")));\n}\n",
        );
        // Neither comments nor other strings and features name the feature.
        add(
            files,
            "framework/x/tests/other.rs",
            "//! #[cfg(feature = \"call-probes\")]\n// feature = \"call-probes\"\n#[doc(alias = \"call-probes\")]\nconst NAME: &str = \"call-probes\";\n#[test]\nfn t() {\n    let feature = \"call-probes\";\n    let _ = (feature, \"feature = \\\"call-probes\\\"\");\n    #[cfg(not(feature = \"call-probes-2\"))]\n    assert!(true);\n}\n",
        );
        // A workspace that is not listed runs all its tests with probes.
        add(files, "desktop/calc/tests/steps.rs", PROBED_TEST);
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn call_probes_outside_test_code_pass() {
    let found = narrowed_with(&[], |files| {
        append(
            files,
            "framework/x/src/lib.rs",
            "/// ```\n/// assert!(true);\n/// ```\npub fn entry() {\n    #[cfg(feature = \"call-probes\")]\n    record();\n    #[cfg(not(feature = \"call-probes\"))]\n    let _ = 0;\n}\n#[cfg(feature = \"call-probes\")]\nfn record() {}\n#[cfg(any(test, feature = \"call-probes\"))]\npub mod probes;\n#[cfg(not(feature = \"call-probes\"))]\nmod ordinary {\n    #[test]\n    fn t() {}\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
        );
        add(
            files,
            "framework/x/src/probes.rs",
            "//! The feature `call-probes`:\n//!\n//! ```toml\n//! feature = \"call-probes\"\n//! ```\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn an_integration_test_that_depends_on_call_probes_must_be_listed() {
    let found = narrowed_with(&["listed"], |files| {
        for test in ["listed.rs", "missing.rs", "nested/main.rs"] {
            add(files, &format!("framework/x/tests/{test}"), PROBED_TEST);
        }
    });
    let message = |at: &str, test: &str| {
        format!(
            "framework/x/tests/{at}: the integration test {test} depends on call-probes, but check::PROBE_TEST_TARGETS does not list it for framework, so no step runs it with probes"
        )
    };
    assert_eq!(
        found,
        [
            message("missing.rs:3", "missing"),
            message("nested/main.rs:3", "nested"),
        ]
    );
}

#[test]
fn a_listed_test_exists_and_depends_on_call_probes() {
    let found = narrowed_with(&["absent", "ordinary", "steps"], |files| {
        add(files, "framework/x/tests/steps.rs", PROBED_TEST);
        add(
            files,
            "framework/x/tests/ordinary.rs",
            "// feature = \"call-probes\"\n#[test]\nfn t() {}\n",
        );
        // Neither a file of another workspace nor one outside `tests/`
        // stands for a listed test.
        add(files, "desktop/calc/tests/absent.rs", PROBED_TEST);
        add(
            files,
            "framework/x/benches/absent.rs",
            "#[cfg(feature = \"call-probes\")]\nfn b() {}\n",
        );
    });
    let message = |test: &str| {
        format!(
            "xtask/src/check.rs: PROBE_TEST_TARGETS lists {test} for framework, where no integration test of that name depends on call-probes"
        )
    };
    assert_eq!(found, [message("absent"), message("ordinary")]);
}

#[test]
fn only_workspaces_with_a_probe_pass_list_tests_for_it() {
    let found = inspect(&tree(&valid()), &ALL, &[("xtask", &["steps"])], None).problems;
    assert_eq!(
        found,
        [
            "xtask/src/check.rs: PROBE_TEST_TARGETS lists tests for xtask, for which PROBE_PASSES has no pass"
        ]
    );
}

#[test]
fn a_file_that_integration_tests_share_does_not_depend_on_call_probes() {
    let found = narrowed_with(&["steps", "layout", "borrowed"], |files| {
        add(
            files,
            "framework/x/tests/steps.rs",
            &format!("mod support;\n{PROBED_TEST}"),
        );
        add(files, "framework/x/tests/support/mod.rs", PROBED_HELPER);
        add(files, "framework/x/tests/support/spare.rs", PROBED_HELPER);
        // A test that is listed, or that a problem would ask to list, does
        // not stand for the tests that bring its file in.
        add(files, "framework/x/tests/layout.rs", PROBED_TEST);
        add(files, "framework/x/tests/common.rs", PROBED_HELPER);
        add(
            files,
            "framework/x/tests/other.rs",
            "mod common;\nmod layout;\n#[test]\nfn t() {}\n",
        );
        add(files, "framework/x/tests/other/layout.rs", "");
        add(
            files,
            "framework/x/tests/another.rs",
            "mod other;\n#[test]\nfn t() {}\n",
        );
        // A test may bring in any file of the workspace.
        add(files, "framework/x/shared/on.rs", PROBED_HELPER);
        add(
            files,
            "framework/backend-headless/tests/far.rs",
            "#[path = \"../../x/shared/on.rs\"]\nmod on;\n#[test]\nfn t() {}\n",
        );
        // Nor does it stand for the unit tests that do.
        add(files, "framework/x/tests/borrowed.rs", PROBED_TEST);
        add(
            files,
            "framework/x/src/borrows.rs",
            "#[cfg(test)]\n#[path = \"../tests/borrowed.rs\"]\nmod borrowed;\n",
        );
    });
    assert_eq!(
        found,
        [
            in_shared_file("framework/x/shared/on.rs:2"),
            in_test_code("framework/x/tests/borrowed.rs:3"),
            in_shared_file("framework/x/tests/common.rs:2"),
            in_shared_file("framework/x/tests/layout.rs:3"),
            in_shared_file("framework/x/tests/support/mod.rs:2"),
            in_shared_file("framework/x/tests/support/spare.rs:2"),
        ]
    );
}

#[test]
fn unit_tests_and_doc_tests_do_not_depend_on_call_probes() {
    let found = narrowed_with(&[], |files| {
        append(
            files,
            "framework/x/src/lib.rs",
            "#[cfg(test)]\nmod tests {\n    mod more;\n    #[test]\n    fn t() {\n        #[cfg(feature = \"call-probes\")]\n        assert!(true);\n    }\n}\n#[cfg(all(test, feature = \"call-probes\"))]\nmod probed {}\n#[cfg_attr(not(feature = \"call-probes\"), ignore)]\n#[test]\nfn ignored() {}\n#[cfg_attr(feature = \"call-probes\", test)]\nfn sometimes() {}\n/// ```\n/// let _ = 0;\n/// assert!(cfg!(feature = \"call-probes\"));\n/// ```\npub fn documented() {}\npub mod shared;\n",
        );
        add(files, "framework/x/src/tests/more.rs", PROBED_HELPER);
        // An integration test brings this file in.
        add(files, "framework/x/src/shared.rs", PROBED_HELPER);
        add(
            files,
            "framework/x/tests/ordinary.rs",
            "#[path = \"../src/shared.rs\"]\nmod shared;\n#[test]\nfn t() {}\n",
        );
        add(
            files,
            "framework/x/src/added.rs",
            "#[cfg_attr(unix, cfg_attr(feature = \"call-probes\", test))]\nfn t() {}\n#[cfg_attr(all(), cfg(test))]\nmod helpers {\n    const ON: bool = cfg!(feature = \"call-probes\");\n}\n",
        );
        add(
            files,
            "framework/x/src/selected.rs",
            "cfg_select! {\n    windows => {}\n    test => {\n        const ON: bool = cfg!(feature = \"call-probes\");\n    }\n    _ => {\n        pub const ON: bool = cfg!(feature = \"call-probes\");\n    }\n}\n",
        );
        // Unit tests may lie outside `src/`.
        add(
            files,
            "framework/x/src/outside.rs",
            "#[cfg(test)]\n#[path = \"../unit/helper.rs\"]\nmod helper;\n",
        );
        add(files, "framework/x/unit/helper.rs", PROBED_HELPER);
        add(files, "framework/x/examples/demo.rs", PROBED_TEST);
    });
    let mut expected = vec![
        in_test_code("framework/x/examples/demo.rs:3"),
        in_test_code("framework/x/src/added.rs:1"),
        in_test_code("framework/x/src/added.rs:5"),
    ];
    for line in [7, 11, 13, 16, 19] {
        expected.push(in_test_code(&format!("framework/x/src/lib.rs:{line}")));
    }
    expected.push(in_test_code("framework/x/src/selected.rs:4"));
    expected.push(in_shared_file("framework/x/src/shared.rs:2"));
    expected.push(in_test_code("framework/x/src/tests/more.rs:2"));
    expected.push(in_test_code("framework/x/unit/helper.rs:2"));
    assert_eq!(found, expected);
}

#[test]
fn no_cfg_with_call_probes_leaves_tests_out() {
    let found = narrowed_with(&[], |files| {
        append(
            files,
            "framework/x/src/lib.rs",
            "#[cfg(feature = \"call-probes\")]\nmod inline {\n    #[test]\n    fn t() {}\n}\n#[cfg(feature = \"call-probes\")]\nmod filed;\n#[cfg_attr(unix, cfg(feature = \"call-probes\"))]\nmod added {\n    #[cfg(test)]\n    mod tests {}\n}\n#[cfg(any(windows, feature = \"call-probes\"))]\nmod sometimes {\n    #[test]\n    fn t() {}\n}\n/// ```\n/// assert!(true);\n/// ```\n#[cfg(any(test, feature = \"call-probes\"))]\npub fn documented() {}\nmod inner;\n",
        );
        add(files, "framework/x/src/filed.rs", "mod deeper;\n");
        add(
            files,
            "framework/x/src/filed/deeper.rs",
            "#[cfg(test)]\nmod tests {}\n",
        );
        add(
            files,
            "framework/x/src/inner.rs",
            "#![cfg(feature = \"call-probes\")]\n#[test]\nfn t() {}\n",
        );
    });
    let mut expected = vec![leaves_out("framework/x/src/inner.rs:1")];
    for line in [2, 7, 9, 14, 22] {
        expected.push(leaves_out(&format!("framework/x/src/lib.rs:{line}")));
    }
    assert_eq!(found, expected);
}

/// The problems of a file `src/case.rs` with `text`, next to a file
/// `src/tested.rs` with a unit test and a file `src/documented.rs` with a
/// doc test.
fn narrowed_case(text: &str) -> Vec<String> {
    narrowed_with(&[], |files| {
        add(files, "framework/x/src/case.rs", text);
        add(files, "framework/x/src/tested.rs", "#[test]\nfn t() {}\n");
        add(
            files,
            "framework/x/src/documented.rs",
            "/// ```\n/// assert!(true);\n/// ```\npub fn documented() {}\n",
        );
    })
}

#[test]
fn no_other_condition_with_call_probes_leaves_tests_out() {
    let module = "mod m {\n    #[test]\n    fn t() {}\n}\n";
    let documented = "/// assert!(true);\n/// ```\npub fn documented() {}\n";
    for (line, text) in [
        // Conditions that `syn` does not read as they are, or not at all.
        (
            1,
            format!("#[cfg(any(false, feature = \"call-probes\"))]\n{module}"),
        ),
        (
            1,
            format!("#[cfg(not(all(true, not(feature = \"call-probes\"))))]\n{module}"),
        ),
        (1, format!("#[r#cfg(feature = \"call-probes\")]\n{module}")),
        (
            1,
            format!("#[cfg(any(feature = \"call-probes\", 3))]\n{module}"),
        ),
        (
            1,
            format!("#[cfg(all(unix, any(windows, feature = \"call-probes\")))]\n{module}"),
        ),
        // A `cfg` that a `cfg_attr` adds.
        (
            1,
            format!("#[cfg_attr(not(feature = \"call-probes\"), cfg(windows))]\n{module}"),
        ),
        (
            1,
            format!(
                "#[cfg_attr(unix, cfg(any(test, feature = \"call-probes\")))]\n/// ```\n{documented}"
            ),
        ),
        // Another file for a module.
        (
            1,
            "#[cfg_attr(feature = \"call-probes\", path = \"tested.rs\")]\nmod state;\n".to_string(),
        ),
        (
            1,
            "#[cfg_attr(feature = \"call-probes\", path = \"documented.rs\")]\nmod state;\n".to_string(),
        ),
        (
            1,
            "#[cfg_attr(not(feature = \"call-probes\"), path = \"other.rs\")]\nmod tested;\n".to_string(),
        ),
        // Docs that hold a doc test, or that make one of others.
        (
            3,
            "#[cfg_attr(\n    feature = \"call-probes\",\n    doc = \"```rust\\nassert!(true);\\n```\"\n)]\npub fn documented() {}\n".to_string(),
        ),
        (
            2,
            format!("#[cfg_attr(feature = \"call-probes\", doc = \"```\")]\n{documented}"),
        ),
        // rustdoc builds the doc tests without `test`.
        (
            2,
            format!(
                "#[cfg_attr(any(test, feature = \"call-probes\"), doc = \"```\")]\n{documented}"
            ),
        ),
        (
            3,
            format!(
                "#[cfg_attr(not(feature = \"call-probes\"), doc = \"```text\")]\n#[cfg_attr(feature = \"call-probes\", doc = \"```\")]\n{documented}"
            ),
        ),
        (
            1,
            "#[cfg_attr(any(windows, feature = \"call-probes\"), doc = \"```\\nassert!(true);\\n```\")]\npub fn documented() {}\n".to_string(),
        ),
        (
            1,
            "#[cfg_attr(all(windows, feature = \"call-probes\"), doc = \"```\\nassert!(true);\\n```\")]\npub fn documented() {}\n".to_string(),
        ),
        (
            3,
            "#[cfg_attr(\n    any(unix, not(feature = \"call-probes\")),\n    cfg_attr(feature = \"call-probes\", doc = \"```\\nassert!(true);\\n```\")\n)]\npub fn documented() {}\n".to_string(),
        ),
        // Docs whose condition never holds.
        (
            3,
            format!(
                "#[cfg_attr(any(), doc = \"```text\")]\n#[cfg_attr(feature = \"call-probes\", doc = \"```\")]\n{documented}"
            ),
        ),
        // The arms of `cfg_select!`, the later ones where no earlier one
        // holds.
        (
            2,
            format!("cfg_select! {{\nfeature = \"call-probes\" => {{\n{module}}}\n_ => {{}}\n}}\n"),
        ),
        (
            3,
            format!("cfg_select! {{\nnot(feature = \"call-probes\") => {{}}\n_ => {{\n{module}}}\n}}\n"),
        ),
        (
            3,
            format!("cfg_select! {{\nwindows => one(1, 2),\nfeature = \"call-probes\" => {{\n{module}}}\n_ => two(),\n}}\n"),
        ),
        (
            2,
            format!("cfg_select! {{\nany(feature = \"call-probes\", 3) => {{\n{module}}}\n_ => {{}}\n}}\n"),
        ),
    ] {
        assert_eq!(
            narrowed_case(&text),
            [leaves_out(&format!("framework/x/src/case.rs:{line}"))],
            "{text}"
        );
    }
}

#[test]
fn conditions_with_call_probes_that_leave_no_tests_out_pass() {
    let module = "mod m {\n    #[test]\n    fn t() {}\n}\n";
    let probed = "#[cfg(feature = \"call-probes\")]\nfn record() {}\n";
    let probe = "#[cfg(feature = \"call-probes\")]\n    kosmo_testkit::probe!(\"kosmo-x::entry\");";
    for text in [
        // Other conditions, in a file that names the feature.
        format!("#[cfg(unix)]\n{module}{probed}"),
        format!("#[cfg(feature = \"test-hooks\")]\n{module}{probed}"),
        format!("#[cfg(any(unix, 3))]\n{module}{probed}"),
        format!("#[cfg_attr(unix, path = \"tested.rs\")]\nmod state;\n{probed}"),
        format!(
            "#[cfg_attr(unix, doc = \"```\\nassert!(true);\\n```\")]\npub fn documented() {{}}\n{probed}"
        ),
        format!("#[cfg(any(true, feature = \"call-probes\"))]\n{module}"),
        format!("#[cfg(all(unix, not(feature = \"call-probes\")))]\n{module}"),
        format!("#[cfg(all(unix, any(test, feature = \"call-probes\")))]\n{module}"),
        format!("#[cfg_attr(any(), cfg(feature = \"call-probes\"))]\n{module}"),
        format!("#[cfg_attr(any(), cfg_attr(unix, cfg(feature = \"call-probes\")))]\n{module}"),
        "#[cfg_attr(any(), cfg_attr(feature = \"call-probes\", doc = \"```\\nassert!(true);\\n```\"))]\npub fn documented() {}\n".to_string(),
        "#[cfg_attr(not(feature = \"call-probes\"), cfg_attr(feature = \"call-probes\", doc = \"```\\nassert!(true);\\n```\"))]\npub fn documented() {}\n".to_string(),
        "#[cfg_attr(feature = \"call-probes\", path = \"case/other.rs\")]\nmod state;\n".to_string(),
        // Attributes at the end of a pattern.
        format!("macro_rules! pair {{\n    (#[$a:meta] #![$b:meta]) => {{}};\n}}\n{probed}"),
        // Test code ends with its block, before the probe.
        format!("pub fn entry(flag: bool) {{\n    #[cfg(test)]\n    if flag {{\n        debug_assert!(flag);\n    }}\n    {probe}\n}}\n"),
        format!("pub fn entry() {{\n    #[cfg(test)]\n    {{\n        debug_assert!(true);\n    }}\n    {probe}\n}}\n"),
        "pub struct Entry {\n    #[cfg(test)]\n    hook: fn() -> u32,\n    #[cfg(feature = \"call-probes\")]\n    calls: u32,\n}\n".to_string(),
        // Docs that only a build with the feature has, but no doc test, and
        // a doc test that only a build without it has.
        "/// ```\n/// assert!(true);\n/// ```\n#[cfg_attr(feature = \"call-probes\", doc = \"It records its calls.\")]\npub fn documented() {}\n".to_string(),
        "#[cfg_attr(\n    not(feature = \"call-probes\"),\n    doc = \"```rust\\nassert!(true);\\n```\"\n)]\npub fn documented() {}\n".to_string(),
        "#[cfg_attr(all(unix, any(windows, not(feature = \"call-probes\"))), doc = \"```\\nassert!(true);\\n```\")]\npub fn documented() {}\n".to_string(),
        format!("cfg_select! {{\nfeature = \"call-probes\" => {{\nfn record() {{}}\n}}\nany(windows, not(feature = \"call-probes\")) => {{\n{module}}}\n_ => {{}}\n}}\n"),
        format!("cfg_select! {{\nwindows => {{}}\nfeature = \"call-probes\" => {{}}\n_ => {{\n{module}}}\n}}\n"),
    ] {
        assert_eq!(narrowed_case(&text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn a_module_of_the_same_name_is_not_test_code() {
    let found = narrowed_with(&[], |files| {
        add(
            files,
            "framework/x/src/round.rs",
            "mod layout;\n#[cfg(test)]\nmod tests;\n",
        );
        add(files, "framework/x/src/round/layout.rs", PROBED_HELPER);
        add(files, "framework/x/src/round/tests.rs", "mod layout;\n");
        add(files, "framework/x/src/round/tests/layout.rs", PROBED_TEST);
        // The modules of a file that a `#[path]` names lie next to it.
        add(
            files,
            "framework/x/src/named.rs",
            "#[cfg(test)]\n#[path = \"named/cases.rs\"]\nmod tests;\nmod cases;\n",
        );
        add(files, "framework/x/src/named/cases.rs", "mod layout;\n");
        add(files, "framework/x/src/named/cases/layout.rs", "");
        add(files, "framework/x/src/named/layout.rs", PROBED_HELPER);
        // So do those of a crate root.
        append(
            files,
            "framework/x/src/lib.rs",
            "#[cfg(test)]\nmod checks;\n",
        );
        add(files, "framework/x/src/checks.rs", PROBED_HELPER);
        add(files, "framework/x/src/lib/checks.rs", "");
        // A module whose file a `#[path]` names has no other, unless only
        // some targets have the `#[path]`.
        add(
            files,
            "framework/x/src/faked.rs",
            "#[cfg(test)]\n#[path = \"fake_clock.rs\"]\npub(crate) mod clock;\n#[path = \"fake_clock.rs\"]\n#[cfg(test)]\npub mod timer;\n#[cfg(test)]\n#[cfg_attr(unix, path = \"fake_clock.rs\")]\nmod watch;\n",
        );
        add(files, "framework/x/src/fake_clock.rs", "");
        for file in ["clock", "timer", "watch"] {
            add(files, &format!("framework/x/src/{file}.rs"), PROBED_HELPER);
        }
    });
    assert_eq!(
        found,
        [
            in_test_code("framework/x/src/checks.rs:2"),
            in_test_code("framework/x/src/named/layout.rs:2"),
            in_test_code("framework/x/src/round/tests/layout.rs:3"),
            in_test_code("framework/x/src/watch.rs:2"),
        ]
    );
}

#[test]
fn no_target_but_a_test_requires_call_probes() {
    let found = problems_with(|files| {
        with_probes(files);
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[[bin]]\nname = \"dump\"\npath = \"src/bin/dump.rs\"\nrequired-features = [\"call-probes\"]\n\n[[example]]\nname = \"demo\"\nrequired-features = [\"other\", \"call-probes\"]\n\n[[bench]]\nname = \"speed\"\nrequired-features = [\"kosmo-ui/call-probes\"]\n\n[[bench]]\nname = \"size\"\nrequired-features = [\"other\"]\n",
        );
    });
    let message = |target: &str| {
        format!(
            "framework/x/Cargo.toml: {target}: required-features may not name call-probes, since a probe pass that runs only listed integration tests runs none of its tests"
        )
    };
    assert_eq!(
        found,
        [
            message("[[bench]] speed"),
            message("[[bin]] dump"),
            message("[[example]] demo"),
        ]
    );
}

#[test]
fn no_example_or_benchmark_has_tests() {
    let found = problems_with(|files| {
        with_probes(files);
        append(
            files,
            "framework/x/Cargo.toml",
            "\n[[bin]]\nname = \"dump\"\npath = \"src/bin/dump.rs\"\ntest = true\n\n[[example]]\nname = \"demo\"\ntest = true\n\n[[example]]\nname = \"plain\"\n\n[[bench]]\nname = \"speed\"\ntest = true\n\n[[bench]]\nname = \"size\"\ntest = false\n",
        );
    });
    let message = |target: &str| {
        format!(
            "framework/x/Cargo.toml: {target}: test may not be true, since the parts of a split test command run no tests of an example or a benchmark"
        )
    };
    assert_eq!(
        found,
        [message("[[bench]] speed"), message("[[example]] demo")]
    );
}

#[test]
fn a_narrowed_probe_pass_covers_no_test_without_call_probes() {
    let gated = |feature: &str| format!("#![cfg({feature})]\n#[test]\nfn t() {{}}\n");
    let mut files = valid();
    add(
        &mut files,
        "desktop/calc/tests/hooks.rs",
        &gated("feature = \"test-hooks\""),
    );
    add(
        &mut files,
        "desktop/calc/tests/both.rs",
        &gated("all(feature = \"test-hooks\", feature = \"call-probes\")"),
    );
    // The pass runs a listed test whatever its gate names.
    add(
        &mut files,
        "desktop/calc/tests/inside.rs",
        &format!("#![cfg(feature = \"test-hooks\")]\n{PROBED_TEST}"),
    );
    // One that depends on call probes and is not listed is reported once.
    add(
        &mut files,
        "desktop/calc/tests/missing.rs",
        &gated("all(feature = \"test-hooks\", feature = \"call-probes\")"),
    );
    let tree = tree(&files);
    assert_eq!(check(&tree, &ALL), Vec::<String>::new());
    let other = inspect(&tree, &ALL, &[("framework", &[])], None).problems;
    assert_eq!(other, Vec::<String>::new());
    assert_eq!(
        inspect(&tree, &ALL, &[("desktop", &["both", "inside"])], None).problems,
        [
            "desktop/calc/tests/hooks.rs:1: #![cfg(...)] gates this integration test on features (test-hooks) that only the probe pass of desktop turns on, which runs only tests that depend on call-probes; check::FEATURE_PASSES must turn them on for kosmo-calc",
            "desktop/calc/tests/missing.rs:1: the integration test missing depends on call-probes, but check::PROBE_TEST_TARGETS does not list it for desktop, so no step runs it with probes",
        ]
    );
}

// The number of integration tests.

/// The problem of the `[[test]]` with `path` of the crate in `dir`.
fn not_its_file(dir: &str, path: &str) -> String {
    format!(
        "{dir}/Cargo.toml: [[test]] {path}: an integration test is the file tests/<name>.rs or tests/<name>/main.rs of its name"
    )
}

/// The valid layout with `tests` integration tests in `workspace`, spread
/// over two of its crates in both forms, and files that are none.
fn with_integration_tests(workspace: &str, crates: [&str; 2], tests: usize) -> Files {
    let mut files = valid();
    for test in 0..tests {
        let krate = crates[test % 2];
        let file = match test % 3 {
            0 => format!("t{test}/main.rs"),
            _ => format!("t{test}.rs"),
        };
        let path = format!("{workspace}/{krate}/tests/{file}");
        add(&mut files, &path, "#[test]\nfn t() {}\n");
    }
    let krate = crates[0];
    for other in [
        "tests/support/mod.rs",
        "tests/t0/more.rs",
        "tests/t0/more/main.rs",
        "tests/data.txt",
        "src/tests/more.rs",
    ] {
        add(&mut files, &format!("{workspace}/{krate}/{other}"), "");
    }
    files
}

#[test]
fn each_workspace_has_at_most_its_integration_tests() {
    for (workspace, crates, most) in [
        ("framework", ["ui", "sdk"], 147),
        ("desktop", ["shell", "calc"], 49),
    ] {
        let files = with_integration_tests(workspace, crates, most);
        assert_eq!(check(&tree(&files), &ALL), Vec::<String>::new());
        let files = with_integration_tests(workspace, crates, most + 1);
        assert_eq!(
            check(&tree(&files), &ALL),
            [format!(
                "{workspace}: has {} integration tests, each a test binary of its own; the time budget of the check allows {most}",
                most + 1
            )]
        );
    }
    // The tests of `display/` are only counted.
    let files = with_integration_tests("display", ["server", "scene"], 200);
    assert_eq!(check(&tree(&files), &ALL), Vec::<String>::new());
}

#[test]
fn the_step_records_the_integration_tests_of_each_workspace() {
    let mut files = with_integration_tests("desktop", ["shell", "calc"], 3);
    add(
        &mut files,
        "framework/ui/tests/draw.rs",
        "#[test]\nfn t() {}\n",
    );
    let summary = inspect(&tree(&files), &ALL, &[], None).summary;
    assert_eq!(
        summary.map(|summary| summary.integration_tests).as_deref(),
        Some("display 0, framework 1, desktop 3")
    );
}

#[test]
fn an_integration_test_of_a_manifest_is_the_file_of_its_name() {
    let target =
        |name: &str, path: &str| format!("\n[[test]]\nname = \"{name}\"\npath = \"{path}\"\n");
    let found = problems_with(|files| {
        let targets = [
            target("draw", "tests/draw.rs"),
            target("layout", "tests/layout/main.rs"),
            "\n[[test]]\nname = \"implied\"\n".to_string(),
            target("renamed", "tests/other.rs"),
            target("deep", "tests/deep/deep.rs"),
            target("hidden", "src/hidden.rs"),
            "\n[[test]]\npath = \"src/nameless.rs\"\n".to_string(),
        ];
        append(files, "framework/sdk/Cargo.toml", &targets.concat());
    });
    assert_problems(
        &found,
        &[
            not_its_file("framework/sdk", "tests/other.rs").as_str(),
            not_its_file("framework/sdk", "tests/deep/deep.rs").as_str(),
            not_its_file("framework/sdk", "src/hidden.rs").as_str(),
            not_its_file("framework/sdk", "src/nameless.rs").as_str(),
        ],
    );
}

// Window libraries and nested host backend isolation.

fn add_nested_backend(files: &mut Files) {
    declare(
        files,
        "display",
        "kosmo-server = { path = \"server\", version = \"=0.1.0-dev.1\" }",
    );
    declare(files, "display", "winit = \"=0.30.13\"");
    declare(files, "display", "softbuffer = \"=0.4.8\"");
    edit(
        files,
        "display/Cargo.toml",
        "members = [\"types\", \"proto\", \"scene\", \"server\"]",
        "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\"]",
    );
    append(
        files,
        TABLE,
        "\n[crates.kosmo-server-host]\npath = \"display/server-host\"\nlayer = \"D3\"\nexport = false\npure-core = false\npublish = false\nsame-layer = [\"kosmo-server\"]\nplatform = [\"window-library\", \"environment\", \"child-processes\"]\n",
    );
    files.insert(
        "display/server-host/Cargo.toml".to_string(),
        crate_manifest(
            "kosmo-server-host",
            &["kosmo-server", "winit", "softbuffer"],
        ),
    );
    files.insert(
        "display/server-host/src/lib.rs".to_string(),
        "#![forbid(unsafe_code)]\nuse winit::keyboard::KeyCode;\nuse softbuffer::Context;\npub fn env_and_proc() {\n    let _ = (KeyCode::KeyA, Context::new);\n    let _ = std::env::var(\"X\");\n    let _ = std::env::var_os(\"Y\");\n    let _ = std::process::id();\n    let _ = std::process::Command::new(\"true\");\n}\n"
            .to_string(),
    );
}

#[test]
fn only_the_nested_backend_may_declare_window_libraries() {
    // Positive case: kosmo-server-host declares both winit and softbuffer and
    // uses window-library, environment, and child-processes items cleanly.
    let ok = problems_with(add_nested_backend);
    assert_eq!(ok, Vec::<String>::new());

    // Negative case 1: another display crate (kosmo-server) declares winit.
    let server_winit = problems_with(|files| {
        add_nested_backend(files);
        append(
            files,
            "display/server/Cargo.toml",
            "winit.workspace = true\n",
        );
    });
    assert_eq!(
        server_winit,
        [
            "display/server/Cargo.toml: [dependencies] winit: declares the window library winit, which only the nested backend kosmo-server-host may declare"
        ]
    );

    // Negative case 2: another display crate declares softbuffer (in dev/build/target tables too).
    let headless_softbuffer = problems_with(|files| {
        add_nested_backend(files);
        declare(
            files,
            "display",
            "kosmo-server-headless = { path = \"server-headless\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            "display/Cargo.toml",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\"]",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-headless\", \"server-host\"]",
        );
        append(
            files,
            TABLE,
            "\n[crates.kosmo-server-headless]\npath = \"display/server-headless\"\nlayer = \"D3\"\nexport = false\npure-core = false\npublish = false\n",
        );
        files.insert(
            "display/server-headless/Cargo.toml".to_string(),
            format!(
                "{}\n[target.'cfg(unix)'.dev-dependencies]\nsoftbuffer.workspace = true\n",
                crate_manifest("kosmo-server-headless", &[])
            ),
        );
        files.insert(
            "display/server-headless/src/lib.rs".to_string(),
            "#![deny(unsafe_code)]\n".to_string(),
        );
    });
    assert_eq!(
        headless_softbuffer,
        [
            "display/server-headless/Cargo.toml: [target.'cfg(unix)'.dev-dependencies] softbuffer: declares the window library softbuffer, which only the nested backend kosmo-server-host may declare"
        ]
    );

    // Negative case 3: renamed package = "winit" and tool workspace xtask declaring softbuffer.
    let renamed_and_xtask = problems_with(|files| {
        declare(
            files,
            "display",
            "win = { package = \"winit\", version = \"=0.30.13\" }",
        );
        append(files, "display/server/Cargo.toml", "win.workspace = true\n");
        append(files, "xtask/Cargo.toml", "softbuffer = \"=0.4.8\"\n");
    });
    assert_problems(
        &renamed_and_xtask,
        &[
            "display/Cargo.toml: [workspace.dependencies] win: may not rename a dependency",
            "display/server/Cargo.toml: [dependencies] win: declares the window library winit, which only the nested backend kosmo-server-host may declare",
            "xtask/Cargo.toml: [dependencies] softbuffer: declares the window library softbuffer, which only the nested backend kosmo-server-host may declare",
        ],
    );
}

#[test]
fn no_crate_may_depend_on_the_nested_backend() {
    // Cyclic same-layer edge: kosmo-server -> kosmo-server-host -> kosmo-server.
    let cyclic = problems_with(|files| {
        add_nested_backend(files);
        declare(
            files,
            "display",
            "kosmo-server-host = { path = \"server-host\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            TABLE,
            "[crates.kosmo-server]\npath = \"display/server\"\nlayer = \"D3\"\nexport = false\npure-core = false\npublish = false\n",
            "[crates.kosmo-server]\npath = \"display/server\"\nlayer = \"D3\"\nexport = false\npure-core = false\npublish = false\nsame-layer = [\"kosmo-server-host\"]\n",
        );
        append(
            files,
            "display/server/Cargo.toml",
            "kosmo-server-host.workspace = true\n",
        );
    });
    assert_eq!(
        cyclic,
        [
            "display/server/Cargo.toml: [dependencies] kosmo-server-host: no crate may depend on the nested backend kosmo-server-host",
            "display/server/Cargo.toml: the internal dependency graph has a cycle: kosmo-server -> kosmo-server-host -> kosmo-server",
        ]
    );

    // Non-cyclic higher-layer edge (D4 -> D3): only the dedicated nested-backend rule fires.
    let non_cyclic = problems_with(|files| {
        add_nested_backend(files);
        declare(
            files,
            "display",
            "kosmo-server-host = { path = \"server-host\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            "display/Cargo.toml",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\"]",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\", \"conformance\"]",
        );
        append(
            files,
            TABLE,
            "\n[crates.kosmo-conformance]\npath = \"display/conformance\"\nlayer = \"D4\"\nexport = false\npure-core = false\npublish = false\n",
        );
        files.insert(
            "display/conformance/Cargo.toml".to_string(),
            crate_manifest("kosmo-conformance", &["kosmo-server-host"]),
        );
        files.insert(
            "display/conformance/src/lib.rs".to_string(),
            "#![forbid(unsafe_code)]\n".to_string(),
        );
    });
    assert_eq!(
        non_cyclic,
        [
            "display/conformance/Cargo.toml: [dependencies] kosmo-server-host: no crate may depend on the nested backend kosmo-server-host",
        ]
    );

    // Non-cyclic target dev-dependency via renamed workspace package entry.
    let non_cyclic_renamed = problems_with(|files| {
        add_nested_backend(files);
        declare(
            files,
            "display",
            "host = { package = \"kosmo-server-host\", path = \"server-host\", version = \"=0.1.0-dev.1\" }",
        );
        edit(
            files,
            "display/Cargo.toml",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\"]",
            "members = [\"types\", \"proto\", \"scene\", \"server\", \"server-host\", \"conformance\"]",
        );
        append(
            files,
            TABLE,
            "\n[crates.kosmo-conformance]\npath = \"display/conformance\"\nlayer = \"D4\"\nexport = false\npure-core = false\npublish = false\n",
        );
        files.insert(
            "display/conformance/Cargo.toml".to_string(),
            format!(
                "{}\n[target.'cfg(unix)'.dev-dependencies]\nhost.workspace = true\n",
                crate_manifest("kosmo-conformance", &[])
            ),
        );
        files.insert(
            "display/conformance/src/lib.rs".to_string(),
            "#![forbid(unsafe_code)]\n".to_string(),
        );
    });
    assert_eq!(
        non_cyclic_renamed,
        [
            "display/Cargo.toml: [workspace.dependencies] host: may not rename a dependency",
            "display/conformance/Cargo.toml: [target.'cfg(unix)'.dev-dependencies] kosmo-server-host: no crate may depend on the nested backend kosmo-server-host",
        ]
    );
}

#[test]
fn core_library_may_not_use_window_library_environment_or_child_processes() {
    let found = problems_with(|files| {
        append(
            files,
            "display/server/src/lib.rs",
            "use winit::keyboard::KeyCode;\nfn f() {\n    let _ = KeyCode::KeyA;\n    let _ = softbuffer::Context::new;\n    let _ = std::env::var(\"X\");\n    let _ = std::process::Command::new(\"true\");\n}\n",
        );
    });
    assert_problems(
        &found,
        &[
            "display/server/src/lib.rs:2: the core library kosmo-server may not use winit; only a crate registered for the platform category window-library may",
            "display/server/src/lib.rs:4: the core library kosmo-server may not use winit; only a crate registered for the platform category window-library may",
            "display/server/src/lib.rs:5: the core library kosmo-server may not use softbuffer; only a crate registered for the platform category window-library may",
            "display/server/src/lib.rs:6: the core library kosmo-server may not use std::env::var; only a crate registered for the platform category environment may",
            "display/server/src/lib.rs:7: the core library kosmo-server may not use std::process::Command; only a crate registered for the platform category child-processes may",
        ],
    );
}

#[test]
fn display_crates_and_trusted_presentation_may_not_depend_on_text_or_render_crates() {
    // Negative case 1: kosmo-server declares kosmo-render via display/Cargo.toml.
    let server_render = problems_with(|files| {
        declare(
            files,
            "display",
            "kosmo-render = { path = \"../framework/render\", version = \"=0.1.0-dev.1\" }",
        );
        append(
            files,
            "display/server/Cargo.toml",
            "kosmo-render.workspace = true\n",
        );
    });
    assert_problems(
        &server_render,
        &[
            "display/Cargo.toml: [workspace.dependencies] kosmo-render: declares the text or rendering crate kosmo-render, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/server/Cargo.toml: [dependencies] kosmo-render: crates of display may not depend on crates of framework",
            "display/server/Cargo.toml: [dependencies] kosmo-render: declares the text or rendering crate kosmo-render, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
        ],
    );

    // Negative case 2: kosmo-server declares renamed kosmo-text and external parley/skrifa/vello_cpu.
    let server_text_and_externals = problems_with(|files| {
        declare(
            files,
            "display",
            "txt = { package = \"kosmo-text\", path = \"../framework/text\", version = \"=0.1.0-dev.1\" }",
        );
        declare(files, "display", "parley = \"=0.13.0\"");
        declare(
            files,
            "display",
            "sk = { package = \"skrifa\", version = \"=0.49.0\" }",
        );
        declare(files, "display", "vello_cpu = \"=0.4.0\"");
        append(
            files,
            "display/server/Cargo.toml",
            "txt.workspace = true\nparley.workspace = true\n[dev-dependencies]\nsk.workspace = true\n[build-dependencies]\nvello_cpu.workspace = true\n",
        );
    });
    assert_problems(
        &server_text_and_externals,
        &[
            "display/Cargo.toml: [workspace.dependencies] parley: declares the text or rendering crate parley, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/Cargo.toml: [workspace.dependencies] sk: declares the text or rendering crate skrifa, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/Cargo.toml: [workspace.dependencies] sk: may not rename a dependency",
            "display/Cargo.toml: [workspace.dependencies] txt: declares the text or rendering crate kosmo-text, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/Cargo.toml: [workspace.dependencies] txt: may not rename a dependency",
            "display/Cargo.toml: [workspace.dependencies] txt: the path ../framework/text is not a crate of the layout table",
            "display/Cargo.toml: [workspace.dependencies] vello_cpu: declares the text or rendering crate vello_cpu, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/server/Cargo.toml: [build-dependencies] vello_cpu: declares the text or rendering crate vello_cpu, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/server/Cargo.toml: [dependencies] parley: declares the text or rendering crate parley, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/server/Cargo.toml: [dependencies] txt: declares the text or rendering crate kosmo-text, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
            "display/server/Cargo.toml: [dev-dependencies] sk: declares the text or rendering crate skrifa, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps",
        ],
    );

    // Negative case 3: target-specific dependencies and direct member path dependency.
    let server_target_and_direct_path = problems_with(|files| {
        append(
            files,
            "display/server/Cargo.toml",
            "kosmo-render = { path = \"../../framework/render\", version = \"=0.1.0-dev.1\" }\n\
             [target.'cfg(target_os = \"linux\")'.dependencies]\n\
             parley = \"=0.13.0\"\n",
        );
    });
    assert!(
        server_target_and_direct_path.iter().any(|msg| msg
            == "display/server/Cargo.toml: [dependencies] kosmo-render: declares the text or rendering crate kosmo-render, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps"),
        "{server_target_and_direct_path:?}"
    );
    assert!(
        server_target_and_direct_path.iter().any(|msg| msg
            == "display/server/Cargo.toml: [target.'cfg(target_os = \"linux\")'.dependencies] parley: declares the text or rendering crate parley, which no crate in workspace display may depend on; trusted presentation blits only pre-generated bitmaps"),
        "{server_target_and_direct_path:?}"
    );
}

#[test]
fn test_capture_stays_off_by_default_and_never_enabled_by_product_crates() {
    // Combined negative check covering default/extra/call-probes features on kosmo-server,
    // workspace/dev-dependency/feature enabling from other crates, unauthorized [[test]]
    // required-features, and unlisted #![cfg(feature = "test-capture")] integration tests
    // in a single layout pass.
    let found = problems_with(|files| {
        declare(
            files,
            "display",
            "kosmo-server = { path = \"server\", version = \"=0.1.0-dev.1\", features = [\"test-capture\"] }",
        );
        append(
            files,
            "display/server/Cargo.toml",
            "\n[features]\ndefault = [\"test-capture\"]\nextra = [\"test-capture\"]\ncall-probes = [\"test-capture\"]\ntest-capture = []\n\n[[test]]\nname = \"hidden\"\npath = \"tests/hidden.rs\"\nrequired-features = [\"test-capture\"]\n",
        );
        append(
            files,
            "display/scene/Cargo.toml",
            "\n[features]\ntest-capture = []\nextra = [\"kosmo-server/test-capture\"]\ncall-probes = [\"kosmo-server/test-capture\"]\n\n[dev-dependencies]\nkosmo-server = { workspace = true, features = [\"test-capture\"] }\n",
        );
        files.insert(
            "display/server/tests/extra_capture.rs".to_string(),
            "#![cfg(feature = \"test-capture\")]\n#[test]\nfn placeholder() {}\n".to_string(),
        );
    });
    for expected in [
        "display/server/Cargo.toml: the default features turn on test-capture; only the command line turns on test-capture",
        "display/server/Cargo.toml: the feature extra turns on test-capture; only the command line turns on test-capture",
        "display/server/Cargo.toml: the feature call-probes turns on test-capture; only the command line turns on test-capture",
        "display/Cargo.toml: [workspace.dependencies] kosmo-server: turns on kosmo-server/test-capture; only the command line turns on test-capture",
        "display/scene/Cargo.toml: the feature test-capture may be declared only by kosmo-server",
        "display/scene/Cargo.toml: the feature extra turns on kosmo-server/test-capture; only the command line turns on test-capture",
        "display/scene/Cargo.toml: the feature call-probes turns on kosmo-server/test-capture; only the command line turns on test-capture",
        "display/scene/Cargo.toml: [dev-dependencies] kosmo-server: turns on kosmo-server/test-capture; only the command line turns on test-capture",
        "display/server/Cargo.toml: [[test]] hidden: required-features (test-capture) is not on the layout allowlist",
        "display/server/tests/extra_capture.rs:1: #![cfg(...)] feature-gated integration test extra_capture is not listed in check::FEATURE_TEST_TARGETS for kosmo-server",
    ] {
        assert!(
            found.iter().any(|msg| msg == expected),
            "missing expected diagnostic `{expected}` in {found:?}"
        );
    }
}

// Decoding without allocation.

/// The function of the library root of `kosmo-proto` that may allocate, on
/// the lines 7 to 12 of a root that ends with it.
const ENCODING: &str = "/// Encodes `message` into a new `Vec`.
pub fn encode_message_vec(message: &Message) -> Result<alloc::vec::Vec<u8>, EncodeError> {
    let mut scratch = alloc::vec![0_u8; 512];
    let len = encode_message(message, &mut scratch)?;
    Ok(scratch.get(..len).unwrap_or(&[]).to_vec())
}
";

/// The problem of the names `names` at `at` under the `src/` of
/// `kosmo-proto`.
fn allocates(at: &str, names: &str) -> String {
    format!(
        "display/proto/src/{at}: may not use {names}; kosmo-proto decodes without allocating, and only `extern crate alloc;` and the function encode_message_vec in display/proto/src/lib.rs are exempt"
    )
}

/// The problems of the valid layout where the library root of `kosmo-proto`
/// ends with `text`.
fn protocol_root_with(text: &str) -> Vec<String> {
    problems_with(|files| append(files, "display/proto/src/lib.rs", text))
}

/// The problems of the valid layout where `kosmo-proto` has [`ENCODING`] and
/// a file `src/codec.rs` with `text`.
fn protocol_codec_with(text: &str) -> Vec<String> {
    problems_with(|files| {
        append(files, "display/proto/src/lib.rs", ENCODING);
        add(files, "display/proto/src/codec.rs", text);
    })
}

#[test]
fn a_decoder_that_does_not_allocate_passes() {
    let found = protocol_codec_with(
        "//! Decodes into no `Vec`, with no `format!` and no `.to_vec()`.
/* use alloc::vec::Vec; */
/// Adds a tag to `list`, which is no `String`.
pub fn decode(reader: &mut WireReader<'_>, list: &mut TypeList) -> Result<(), CallError> {
    list.push(reader.read()?)?;
    // A field and an operator, not the macro `format!`.
    if list.format != FORMAT {
        return Err(CallError::new(concat!(\"alloc::vec::Vec\", \".collect()\")));
    }
    list.last = core::mem::take(&mut list.next);
    Ok(())
}
",
    );
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn a_decoder_with_a_vec_is_rejected() {
    let found = protocol_codec_with(
        "use alloc::vec::Vec;
pub fn decode(bytes: &[u8]) -> Vec<u8> {
    let mut copy = Vec::new();
    copy.extend_from_slice(bytes);
    copy
}
",
    );
    assert_eq!(
        found,
        [
            "display/proto/src/codec.rs:1: may not use alloc, Vec; kosmo-proto decodes without allocating, and only `extern crate alloc;` and the function encode_message_vec in display/proto/src/lib.rs are exempt",
            "display/proto/src/codec.rs:2: may not use Vec; kosmo-proto decodes without allocating, and only `extern crate alloc;` and the function encode_message_vec in display/proto/src/lib.rs are exempt",
            "display/proto/src/codec.rs:3: may not use Vec; kosmo-proto decodes without allocating, and only `extern crate alloc;` and the function encode_message_vec in display/proto/src/lib.rs are exempt",
        ]
    );
}

#[test]
fn every_name_that_may_allocate_is_rejected() {
    let items = [
        "alloc",
        "std",
        "Vec",
        "VecDeque",
        "String",
        "Box",
        "Rc",
        "Arc",
        "BTreeMap",
        "BTreeSet",
        "BinaryHeap",
        "LinkedList",
        "Cow",
    ]
    .map(|name| (format!("use m::{name};\n"), name.to_string()));
    let macros = ["vec", "format", "include"]
        .map(|name| (format!("const M: M = {name}!(x);\n"), format!("{name}!")));
    let methods = [
        "sort",
        "sort_by",
        "sort_by_key",
        "sort_by_cached_key",
        "to_vec",
        "to_vec_in",
        "into_vec",
        "repeat",
        "concat",
        "join",
        "connect",
        "replace",
        "replacen",
        "to_lowercase",
        "to_uppercase",
        "to_ascii_lowercase",
        "to_ascii_uppercase",
        "word_to_titlecase",
        "to_casefold_unnormalized",
        "to_owned",
        "clone_into",
        "into_owned",
        "to_string",
        "to_string_lossy",
        "into_string",
        "into_c_string",
        "into_boxed_slice",
        "into_boxed_str",
        "into_boxed_bytes",
        "collect",
        "collect_into",
        "try_collect",
        "partition",
        "unzip",
        "from_iter",
        "extend",
    ]
    .map(|name| (format!("const F: F = x.{name}();\n"), name.to_string()));
    let uses: Vec<(String, String)> = items.into_iter().chain(macros).chain(methods).collect();
    let text: String = uses.iter().map(|(line, _)| line.as_str()).collect();
    let expected: Vec<String> = uses
        .iter()
        .enumerate()
        .map(|(at, (_, name))| allocates(&format!("codec.rs:{}", at + 1), name))
        .collect();
    assert_eq!(protocol_codec_with(&text), expected);
}

#[test]
fn no_other_form_hides_an_allocation() {
    for (text, names) in [
        // Renames and glob imports.
        ("use alloc::vec as v;", "alloc"),
        ("use alloc::*;", "alloc"),
        ("use crate::{alloc as heap};", "alloc"),
        ("extern crate alloc as heap;", "alloc"),
        ("use core::include as bring;", "include"),
        // Paths from the root and raw identifiers.
        ("type Bytes = ::alloc::vec::Vec<u8>;", "alloc, Vec"),
        ("type Bytes = r#alloc::vec::r#Vec<u8>;", "alloc, Vec"),
        // A name that a line holds twice is reported once.
        ("pub fn decode(bytes: Vec<u8>) -> Vec<u8> {}", "Vec"),
        // Methods as functions and with their type arguments.
        ("const F: F = <[u8]>::to_vec;", "to_vec"),
        ("const F: F = ToOwned::to_owned;", "to_owned"),
        ("const F: F = bytes.iter().collect::<Bytes>();", "collect"),
        // The bodies and the arguments of macros.
        (
            "macro_rules! copy { ($x:expr) => { $x.to_vec() }; }",
            "to_vec",
        ),
        ("const F: F = call!(bytes, to_vec);", "to_vec"),
        ("const F: F = call!(alloc ! (), bytes);", "alloc!"),
        ("#[macro_use] mod macros {}", "macro_use"),
        // Unit tests, which other pure-core crates may build with `std`.
        ("#[cfg(test)] extern crate std;", "std"),
        (
            "#[cfg(test)] mod tests { use std::string::String; }",
            "std, String",
        ),
        // A path that is no literal, which no other check finds.
        ("include!(concat!(\"../\", \"tests/copy.rs\"));", "include!"),
    ] {
        assert_eq!(
            protocol_codec_with(text),
            [allocates("codec.rs:1", names)],
            "{text}"
        );
    }
}

#[test]
fn only_two_parts_of_the_protocol_root_may_allocate() {
    assert_eq!(protocol_root_with(ENCODING), Vec::<String>::new());
    let second = "encode_message_vec, alloc, Vec";
    for (text, line, names) in [
        ("extern crate alloc as heap;\n", 13, "alloc"),
        ("mod inner {\n    extern crate alloc;\n}\n", 14, "alloc"),
        (
            "pub fn decode() {\n    let _ = alloc::vec![0_u8; 4];\n}\n",
            14,
            "alloc, vec!",
        ),
        // The function has no caller and no other name in the crate.
        (
            "pub fn decode() {\n    let _ = encode_message_vec(&MESSAGE);\n}\n",
            14,
            "encode_message_vec",
        ),
        (
            "pub use self::encode_message_vec as encode;\n",
            13,
            "encode_message_vec",
        ),
        // Only the first function of the name outside modules is exempt.
        (
            "#[cfg(unix)]\npub fn encode_message_vec() -> alloc::vec::Vec<u8> {}\n",
            14,
            second,
        ),
        (
            "mod inner {\n    pub fn encode_message_vec() -> alloc::vec::Vec<u8> {}\n}\n",
            14,
            second,
        ),
    ] {
        assert_eq!(
            protocol_root_with(&format!("{ENCODING}{text}")),
            [allocates(&format!("lib.rs:{line}"), names)],
            "{text}"
        );
    }
}

#[test]
fn a_renamed_moved_or_open_encoder_may_not_allocate() {
    let renamed = ENCODING.replace("encode_message_vec", "encode_to_vec");
    assert_eq!(
        protocol_root_with(&renamed),
        [
            allocates("lib.rs:8", "alloc, Vec"),
            allocates("lib.rs:9", "alloc, vec!"),
            allocates("lib.rs:11", "to_vec"),
        ]
    );
    let moved = problems_with(|files| add(files, "display/proto/src/codec.rs", ENCODING));
    assert_eq!(
        moved,
        [
            allocates("codec.rs:2", "encode_message_vec, alloc, Vec"),
            allocates("codec.rs:3", "alloc, vec!"),
            allocates("codec.rs:5", "to_vec"),
        ]
    );
    // Other code can call the methods of an `impl` inside the function.
    let open = "pub fn encode_message_vec() {
    impl Decoder {
        fn copy(&self) -> Bytes {
            self.0.to_vec()
        }
    }
}
";
    assert_eq!(
        protocol_root_with(open),
        [
            allocates("lib.rs:7", "encode_message_vec"),
            allocates("lib.rs:10", "to_vec"),
        ]
    );
    // So it can a macro that the function defines and exports.
    let open = "pub fn encode_message_vec() {
    #[macro_export]
    macro_rules! copy {
        ($bytes:expr) => { $bytes.to_vec() };
    }
}
";
    assert_eq!(
        protocol_root_with(open),
        [
            allocates("lib.rs:7", "encode_message_vec"),
            allocates("lib.rs:10", "to_vec"),
        ]
    );
    // And what the function brings in from a file that the check does not read.
    let open = "pub fn encode_message_vec() {
    include!(concat!(\"../tests/\", \"copy.rs\"));
}
";
    assert_eq!(
        protocol_root_with(open),
        [
            allocates("lib.rs:7", "encode_message_vec"),
            allocates("lib.rs:8", "include!"),
        ]
    );
}

#[test]
fn a_renamed_crate_alloc_is_rejected() {
    let found = problems_with(|files| {
        edit(
            files,
            "display/proto/src/lib.rs",
            "extern crate alloc;\n",
            "extern crate alloc as heap;\n",
        );
    });
    assert_eq!(found, [allocates("lib.rs:4", "alloc")]);
}

#[test]
fn the_crate_of_the_decoder_is_pure_core() {
    let outside = protocol_codec_with("#[path = \"../tests/copy.rs\"]\nmod copy;\n");
    assert_eq!(
        outside,
        [
            "display/proto/src/codec.rs:1: the pure-core crate kosmo-proto brings in Rust code only from .rs files under display/proto/src/, not ../tests/copy.rs"
        ]
    );
    let unmarked = problems_with(|files| {
        edit(
            files,
            TABLE,
            "pure-core = true\nprovisional = ",
            "pure-core = false\nprovisional = ",
        );
    });
    assert_eq!(
        unmarked,
        [
            "layout.toml: crates.kosmo-proto: must set pure-core = true; the check that it decodes without allocating relies on the rules of pure-core crates"
        ]
    );
}

// The standard library on the device.

/// What runs only on the host in the layout of [`with_device`].
const HOST_ONLY: std_paths::HostOnly = std_paths::HostOnly {
    crates: &["kosmo", "kosmo-server-headless"],
    modules: &[("kosmo-jobs", &["stub"])],
};

/// The library root of `kosmo-ui`, a crate that runs on the device.
const UI_LIB: &str = "framework/ui/src/lib.rs";

/// The library root of `kosmo-jobs`, whose module `stub` runs only on the
/// host.
const JOBS_LIB: &str = "framework/jobs/src/lib.rs";

/// The valid layout with a table of the paths of `std`, whose one row
/// `kosmo-ui` uses, and with the marks of [`HOST_ONLY`]: the program
/// `kosmo`, and the module `stub` of `kosmo-jobs`, which uses threads.
fn with_device(files: &mut Files) {
    edit(
        files,
        TABLE,
        "[crates.kosmo]\n",
        "[crates.kosmo]\nhost-only = true\n",
    );
    edit(
        files,
        TABLE,
        "[crates.kosmo-jobs]\n",
        "[crates.kosmo-jobs]\nhost-only-modules = [\"stub\"]\n",
    );
    append(
        files,
        JOBS_LIB,
        "#[cfg(any(target_os = \"linux\", target_os = \"macos\"))]\npub mod stub;\n",
    );
    files.insert(
        "framework/jobs/src/stub.rs".to_string(),
        "use std::thread::Builder;\npub fn f() {\n    let _ = Builder::new();\n}\n".to_string(),
    );
    append(files, UI_LIB, "use std::collections::BTreeMap;\n");
    files.insert(
        std_paths::TABLE.to_string(),
        "[[paths]]\npath = \"std::collections::BTreeMap\"\ncrates = [\"kosmo-ui\"]\npurpose = \"maps in a fixed order\"\ndevice = \"the heap\"\n".to_string(),
    );
}

/// The problems of the layout of [`with_device`] after `change`.
fn device_with(change: impl FnOnce(&mut Files)) -> Vec<String> {
    let mut files = valid();
    with_device(&mut files);
    change(&mut files);
    inspect(&tree(&files), &ALL, &[], Some(&HOST_ONLY)).problems
}

/// The problem of the path `path`, first used at `at` by the crate `name`,
/// which the table does not list for it.
fn unlisted(at: &str, path: &str, name: &str) -> String {
    format!(
        "{at}: {path} is not in xtask/std-paths.toml for {name}, which runs on the device; use the path of core or alloc if one of them has the item, and otherwise list it"
    )
}

/// The problem of the item `item` of the platform boundary at `at`.
fn boundary(at: &str, item: &str) -> String {
    format!(
        "{at}: {item} in code that runs on the device; only what the layout table marks host-only may use the platform boundary"
    )
}

/// The problem of `used`, which runs only on the host, at `at`.
fn on_the_host(at: &str, used: &str) -> String {
    format!(
        "{at}: {used} runs only on the host; code that runs on the device names it only under #[cfg(any(target_os = \"linux\", target_os = \"macos\"))]"
    )
}

/// The condition of the host-only modules.
const HOST: &str = "#[cfg(any(target_os = \"linux\", target_os = \"macos\"))]\n";

/// A row of the table for `path` and `crates`.
fn row(path: &str, crates: &str) -> String {
    format!(
        "\n[[paths]]\npath = \"{path}\"\ncrates = [{crates}]\npurpose = \"a purpose\"\ndevice = \"the heap\"\n"
    )
}

#[test]
fn a_layout_with_listed_paths_of_std_passes() {
    assert_eq!(device_with(|_| {}), Vec::<String>::new());
}

// The six cases below are the main failures that the rule on `std` exists
// to catch: a path that the table does not list, a thread or a file, a
// dependency on a host-only crate, a row that nothing uses, a path behind a
// rename or a nested `use`, and a path in a macro call.

#[test]
fn rejects_a_path_of_std_that_the_table_does_not_list() {
    let found = device_with(|files| append(files, UI_LIB, "use std::rc::Rc;\n"));
    assert_eq!(
        found,
        [unlisted(
            "framework/ui/src/lib.rs:3",
            "std::rc::Rc",
            "kosmo-ui"
        )]
    );
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "pub fn f(a: &[u8]) -> &[u8] {\n    &a[..std::cmp::min(1, a.len())]\n}\n",
        );
    });
    assert_eq!(
        found,
        [unlisted(
            "framework/ui/src/lib.rs:4",
            "std::cmp::min",
            "kosmo-ui"
        )]
    );
    // The table lists the path only for kosmo-ui.
    let found = device_with(|files| {
        append(
            files,
            "framework/render/src/lib.rs",
            "use std::collections::BTreeMap;\n",
        );
    });
    assert_eq!(
        found,
        [unlisted(
            "framework/render/src/lib.rs:2",
            "std::collections::BTreeMap",
            "kosmo-render"
        )]
    );
}

#[test]
fn rejects_threads_and_files_on_the_device_even_in_the_table() {
    // The categories of kosmo-jobs stand for its module `stub` only.
    let found = device_with(|files| {
        edit(
            files,
            TABLE,
            "platform = [\"threads\"]\n",
            "platform = [\"threads\", \"files\"]\n",
        );
        append(
            files,
            JOBS_LIB,
            "pub fn f() {\n    std::thread::yield_now();\n    let _ = std::fs::read(\"x\");\n}\n",
        );
        append(
            files,
            std_paths::TABLE,
            &row("std::thread::yield_now", "\"kosmo-jobs\""),
        );
    });
    assert_eq!(
        found,
        [
            boundary("framework/jobs/src/lib.rs:5", "std::thread"),
            boundary("framework/jobs/src/lib.rs:6", "std::fs"),
            "xtask/std-paths.toml:8: std::thread::yield_now: belongs to the platform boundary, which code that runs on the device never uses".to_string(),
            "xtask/std-paths.toml:8: std::thread::yield_now: no crate of the row writes it in code that runs on the device; remove the row".to_string(),
        ]
    );
}

#[test]
fn rejects_a_device_crate_that_depends_on_a_host_only_crate() {
    let depends = |kind: &str| {
        device_with(|files| {
            add_crate(
                files,
                "kosmo-server-headless",
                "display",
                "D3",
                "host-only = true\n",
            );
            edit(
                files,
                "display/server-headless/src/lib.rs",
                "forbid",
                "deny",
            );
            declare(
                files,
                "display",
                "kosmo-server-headless = { path = \"server-headless\", version = \"=0.1.0-dev.1\" }",
            );
            edit(
                files,
                TABLE,
                "[crates.kosmo-server]\n",
                "[crates.kosmo-server]\nsame-layer = [\"kosmo-server-headless\"]\n",
            );
            append(
                files,
                "display/server/Cargo.toml",
                &format!("\n[{kind}]\nkosmo-server-headless.workspace = true\n"),
            );
        })
    };
    for kind in ["target.'cfg(unix)'.dependencies", "build-dependencies"] {
        assert_eq!(
            depends(kind),
            [format!(
                "display/server/Cargo.toml: [{kind}] kosmo-server-headless: is host-only; a crate that runs on the device depends on it only for its tests"
            )]
        );
    }
    assert_eq!(depends("dev-dependencies"), Vec::<String>::new());
}

#[test]
fn rejects_a_row_or_a_crate_of_a_row_that_nothing_uses() {
    let found = device_with(|files| {
        append(files, std_paths::TABLE, &row("std::rc::Rc", "\"kosmo-ui\""));
    });
    assert_eq!(
        found,
        [
            "xtask/std-paths.toml:8: std::rc::Rc: no crate of the row writes it in code that runs on the device; remove the row"
        ]
    );
    let found = device_with(|files| {
        edit(
            files,
            std_paths::TABLE,
            "crates = [\"kosmo-ui\"]",
            "crates = [\"kosmo-render\", \"kosmo-ui\"]",
        );
    });
    assert_eq!(
        found,
        [
            "xtask/std-paths.toml:2: std::collections::BTreeMap: kosmo-render does not write it in code that runs on the device; remove the crate from the row"
        ]
    );
}

#[test]
fn rejects_paths_of_std_behind_renames_and_nested_imports() {
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "use std::{cell::{self, RefCell as Shared}, rc as counted};\npub fn f(a: &Shared<u8>, b: cell::Cell<u8>, c: counted::Rc<u8>) {}\n",
        );
    });
    let at = |line: usize, path: &str| {
        unlisted(&format!("framework/ui/src/lib.rs:{line}"), path, "kosmo-ui")
    };
    assert_eq!(
        found,
        [
            at(3, "std::cell::RefCell"),
            at(4, "std::cell::Cell"),
            at(4, "std::rc::Rc"),
        ]
    );
}

#[test]
fn rejects_paths_of_std_in_macro_calls() {
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "macro_rules! made {\n    ($value:expr) => {\n        std::rc::Rc::new($value)\n    };\n}\npub fn f() {\n    let _ = made!(std::cell::Cell::new(1));\n    let _ = std::format!(\"{}\", 1);\n    let _ = format!(\"{}\", 1);\n}\n",
        );
    });
    let at = |line: usize, path: &str| {
        unlisted(&format!("framework/ui/src/lib.rs:{line}"), path, "kosmo-ui")
    };
    assert_eq!(
        found,
        [
            at(5, "std::rc::Rc"),
            at(9, "std::cell::Cell"),
            at(10, "std::format!"),
        ]
    );
}

#[test]
fn a_macro_of_std_counts_once_and_one_of_the_boundary_never() {
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "use std::format as text;\nuse std::println;\npub fn f() {\n    let _ = text!(\"x\");\n}\n",
        );
        append(
            files,
            std_paths::TABLE,
            &row("std::println", "\"kosmo-ui\""),
        );
    });
    assert_eq!(
        found,
        [
            boundary("framework/ui/src/lib.rs:4", "println!"),
            unlisted("framework/ui/src/lib.rs:6", "std::format!", "kosmo-ui"),
            "xtask/std-paths.toml:8: std::println: belongs to the platform boundary, which code that runs on the device never uses".to_string(),
            "xtask/std-paths.toml:8: std::println: no crate of the row writes it in code that runs on the device; remove the row".to_string(),
        ]
    );
    // What only tests define hides nothing on the device.
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "#[cfg(test)]\nmacro_rules! println {\n    ($($any:tt)*) => {};\n}\npub fn f() {\n    println!(\"x\");\n}\n",
        );
    });
    assert_eq!(found, [boundary("framework/ui/src/lib.rs:8", "println!")]);
}

#[test]
fn code_that_never_compiles_without_tests_and_features_is_not_device_code() {
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "#[cfg(test)]\nmod tests;\n#[cfg(feature = \"call-probes\")]\nmod probes {\n    use std::rc::Rc;\n}\n#[cfg(any(test, feature = \"test-hooks\"))]\npub fn hook() -> Result<std::rc::Rc<u8>, ()> {\n    Err(())\n}\n#[test]\nfn t() { std::mem::drop(1) }\n#[bench]\nfn b() { std::mem::forget(1) }\n#[allow(dead_code)]\n#[cfg(test)]\nfn u() { std::mem::needs_drop::<u8>(); }\nmod kept;\n",
        );
        files.insert(
            "framework/ui/src/tests.rs".to_string(),
            "mod deep;\nuse std::rc::Rc;\n".to_string(),
        );
        files.insert(
            "framework/ui/src/tests/deep.rs".to_string(),
            "use std::rc::Rc;\n".to_string(),
        );
        files.insert(
            "framework/ui/src/kept.rs".to_string(),
            "//! Kept.\n#[cfg(test)]\nuse std::rc::Weak;\n#[cfg(not(test))]\nuse std::rc::Rc;\n#[cfg(unix)]\nuse std::cell::Cell;\n#[cfg(not(feature = \"call-probes\"))]\nuse std::cell::RefCell;\npub fn f() {\n    #[cfg(test)]\n    std::any::type_name::<u8>();\n}\n".to_string(),
        );
        // No file brings this one in, so it counts.
        files.insert(
            "framework/ui/src/alone.rs".to_string(),
            "use std::sync::Mutex;\n".to_string(),
        );
        files.insert(
            "framework/ui/src/whole.rs".to_string(),
            "#![cfg(test)]\nuse std::sync::RwLock;\n".to_string(),
        );
    });
    let at = |file: &str, line: usize, path: &str| {
        unlisted(&format!("framework/ui/src/{file}:{line}"), path, "kosmo-ui")
    };
    assert_eq!(
        found,
        [
            at("alone.rs", 1, "std::sync::Mutex"),
            at("kept.rs", 5, "std::rc::Rc"),
            at("kept.rs", 7, "std::cell::Cell"),
            at("kept.rs", 9, "std::cell::RefCell"),
        ]
    );
}

#[test]
fn a_crate_without_a_library_runs_on_the_device_too() {
    let found = device_with(|files| {
        files.remove("desktop/calc/src/lib.rs");
        files.insert(
            "desktop/calc/src/main.rs".to_string(),
            "#![forbid(unsafe_code)]\nuse std::rc::Rc;\nfn main() {\n    let _: Option<Rc<u8>> = None;\n    let _ = std::fs::read(\"x\");\n}\n".to_string(),
        );
    });
    assert_eq!(
        found,
        [
            unlisted("desktop/calc/src/main.rs:2", "std::rc::Rc", "kosmo-calc"),
            boundary("desktop/calc/src/main.rs:5", "std::fs"),
        ]
    );
    // Nor do marks without a library root pass.
    let found = device_with(|files| {
        let root = files.remove(JOBS_LIB).unwrap_or_default();
        files.insert(
            "framework/jobs/src/main.rs".to_string(),
            format!("{root}fn main() {{}}\n"),
        );
    });
    let undeclared = "layout.toml: crates.kosmo-jobs: host-only-modules lists stub, which framework/jobs/src/lib.rs does not declare";
    assert!(
        found.iter().any(|problem| problem == undeclared),
        "{found:#?}"
    );
}

#[test]
fn a_path_of_std_ends_with_its_item() {
    let found = device_with(|files| {
        append(
            files,
            UI_LIB,
            "use std::fmt;\nuse std::mem;\nuse std::cmp::Ordering::*;\nuse std::hash;\npub fn f(w: &mut fmt::Formatter) -> f64 {\n    let _ = std::sync::atomic::Ordering::Relaxed;\n    let _ = mem::take(w);\n    std::f64::consts::PI\n}\n",
        );
    });
    let at = |line: usize, path: &str| {
        unlisted(&format!("framework/ui/src/lib.rs:{line}"), path, "kosmo-ui")
    };
    assert_eq!(
        found,
        [
            at(5, "std::cmp::Ordering"),
            at(6, "std::hash"),
            at(7, "std::fmt::Formatter"),
            at(8, "std::sync::atomic::Ordering"),
            at(9, "std::mem::take"),
            at(10, "std::f64::consts::PI"),
        ]
    );
}

#[test]
fn a_glob_import_of_a_module_of_std_is_rejected_on_the_device() {
    let found = device_with(|files| append(files, UI_LIB, "use std::rc::*;\nfn f(a: Rc<u8>) {}\n"));
    assert_eq!(
        found,
        [
            "framework/ui/src/lib.rs:3: a glob import of std::rc in code that runs on the device; name the items, which xtask/std-paths.toml lists"
        ]
    );
}

#[test]
fn the_marks_of_the_layout_table_are_those_that_the_check_fixes() {
    let fixed = "HOST_ONLY in xtask/src/layout/std_paths.rs";
    let found = device_with(|files| {
        edit(
            files,
            TABLE,
            "[crates.kosmo]\nhost-only = true\n",
            "[crates.kosmo]\n",
        );
        edit(
            files,
            TABLE,
            "[crates.kosmo-calc]\n",
            "[crates.kosmo-calc]\nhost-only = true\nhost-only-modules = [\"run\"]\n",
        );
        edit(
            files,
            TABLE,
            "host-only-modules = [\"stub\"]\n",
            "host-only-modules = [\"stub\", \"more\"]\n",
        );
    });
    assert_eq!(
        found,
        [
            "desktop/kosmo/Cargo.toml: [dependencies] kosmo-calc: is host-only; a crate that runs on the device depends on it only for its tests".to_string(),
            "layout.toml: crates.kosmo-calc: a host-only crate lists no host-only-modules; all of it runs only on the host".to_string(),
            format!("layout.toml: crates.kosmo-calc: host-only-modules lists [run], against {fixed}, which fixes []"),
            format!("layout.toml: crates.kosmo-calc: is marked host-only, against {fixed}, which fixes what runs only on the host"),
            format!("layout.toml: crates.kosmo-jobs: host-only-modules lists [stub, more], against {fixed}, which fixes [stub]"),
            "layout.toml: crates.kosmo-jobs: host-only-modules lists more, which framework/jobs/src/lib.rs does not declare".to_string(),
            format!("layout.toml: crates.kosmo: is not marked host-only, against {fixed}, which fixes what runs only on the host"),
        ]
    );
}

#[test]
fn a_host_only_module_stands_under_the_condition_of_the_host() {
    for condition in ["", "#[cfg(unix)]\n", "#[cfg(target_os = \"linux\")]\n"] {
        let found = device_with(|files| {
            edit(
                files,
                JOBS_LIB,
                "#[cfg(any(target_os = \"linux\", target_os = \"macos\"))]\n",
                condition,
            );
        });
        let line = if condition.is_empty() { 2 } else { 3 };
        assert_eq!(
            found,
            [format!(
                "framework/jobs/src/lib.rs:{line}: the host-only module stub is not under #[cfg(any(target_os = \"linux\", target_os = \"macos\"))]"
            )]
        );
    }
    for declaration in [
        "mod stub;",
        "pub(crate) mod stub;",
        "pub(in crate) mod stub;",
        "pub mod r#stub;",
    ] {
        let found = device_with(|files| edit(files, JOBS_LIB, "pub mod stub;", declaration));
        assert_eq!(found, Vec::<String>::new());
    }
    let inline = device_with(|files| {
        files.remove("framework/jobs/src/stub.rs");
        edit(
            files,
            JOBS_LIB,
            "pub mod stub;",
            "pub mod stub {\n    pub fn f() {\n        std::thread::yield_now();\n    }\n}",
        );
    });
    assert_eq!(inline, Vec::<String>::new());
    let ungated = |line: usize| {
        format!(
            "framework/jobs/src/lib.rs:{line}: the host-only module stub is not under #[cfg(any(target_os = \"linux\", target_os = \"macos\"))]"
        )
    };
    let twice = device_with(|files| {
        append(
            files,
            JOBS_LIB,
            "#[cfg(not(any(target_os = \"linux\", target_os = \"macos\")))]\npub mod stub;\n",
        );
    });
    assert_eq!(twice, [ungated(5)]);
    // The condition of the whole file is not that of the module.
    let whole = device_with(|files| {
        let root = files.remove(JOBS_LIB).unwrap_or_default();
        let inner = HOST.replace("#[", "#![");
        files.insert(
            JOBS_LIB.to_string(),
            format!("{inner}{}", root.replace(HOST, "")),
        );
    });
    assert_eq!(whole, [ungated(3)]);
}

#[test]
fn a_name_that_a_gated_import_brings_in_counts_outside_the_gate() {
    let found = device_with(|files| {
        append(
            files,
            JOBS_LIB,
            &format!(
                "{HOST}pub use stub::f as run;\npub fn a() {{\n    run()\n}}\n{HOST}pub fn b() {{\n    run()\n}}\n{HOST}pub use stub as host;\n"
            ),
        );
        append(
            files,
            "framework/math-kalyx/src/lib.rs",
            &format!(
                "{HOST}use kosmo_jobs::{{stub, run as go}};\npub fn a() {{\n    go();\n    stub::f()\n}}\n{HOST}impl S {{\n    pub fn b() {{\n        go()\n    }}\n}}\npub fn c() {{\n    kosmo_jobs::host::f()\n}}\n#[cfg(unix)]\npub fn d() {{\n    go()\n}}\n"
            ),
        );
    });
    assert_eq!(
        found,
        [
            on_the_host("framework/jobs/src/lib.rs:7", "kosmo_jobs::stub"),
            on_the_host("framework/math-kalyx/src/lib.rs:5", "kosmo_jobs::run"),
            on_the_host("framework/math-kalyx/src/lib.rs:6", "kosmo_jobs::stub"),
            on_the_host("framework/math-kalyx/src/lib.rs:15", "kosmo_jobs::host"),
            on_the_host("framework/math-kalyx/src/lib.rs:19", "kosmo_jobs::run"),
        ]
    );
}

#[test]
fn a_file_that_only_gated_items_bring_in_may_name_host_only_modules() {
    let with = |more: &str| {
        device_with(|files| {
            let src = "framework/math-kalyx/src";
            append(
                files,
                &format!("{src}/lib.rs"),
                &format!("{HOST}mod wire;\n#[cfg(unix)]\nmod other;\n{more}"),
            );
            for (file, text) in [
                (
                    "wire.rs",
                    "mod deep;\nuse kosmo_jobs::stub;\nuse std::rc::Rc;\npub fn f() { stub::f() }\n",
                ),
                ("wire/deep.rs", "pub fn f() { kosmo_jobs::stub::f() }\n"),
                ("other.rs", "pub fn f() { kosmo_jobs::stub::f() }\n"),
            ] {
                files.insert(format!("{src}/{file}"), text.to_string());
            }
        })
    };
    let other = on_the_host("framework/math-kalyx/src/other.rs:1", "kosmo_jobs::stub");
    let listed = unlisted(
        "framework/math-kalyx/src/wire.rs:3",
        "std::rc::Rc",
        "kosmo-math-kalyx",
    );
    assert_eq!(with(""), [other.clone(), listed.clone()]);
    // Another item brings the file in on every target.
    let wire = |at: &str| {
        on_the_host(
            &format!("framework/math-kalyx/src/{at}"),
            "kosmo_jobs::stub",
        )
    };
    assert_eq!(
        with("#[path = \"wire.rs\"]\nmod again;\n"),
        [
            other,
            wire("wire.rs:2"),
            listed,
            wire("wire.rs:4"),
            wire("wire/deep.rs:1"),
        ]
    );
}

#[test]
fn a_glob_import_from_a_host_only_module_is_rejected() {
    let found = device_with(|files| append(files, JOBS_LIB, &format!("{HOST}pub use stub::*;\n")));
    assert_eq!(
        found,
        [
            "framework/jobs/src/lib.rs:5: a glob import from kosmo_jobs::stub, which runs only on the host; name the items"
        ]
    );
    let found = device_with(|files| {
        append(files, JOBS_LIB, &format!("{HOST}pub use stub::f as run;\n"));
        append(
            files,
            "framework/math-kalyx/src/lib.rs",
            &format!(
                "{HOST}use kosmo_jobs::stub::*;\nuse kosmo_jobs::*;\npub fn a(b: Vec<u8>) {{\n    run()\n}}\n"
            ),
        );
    });
    assert_eq!(
        found,
        [
            "framework/math-kalyx/src/lib.rs:3: a glob import from kosmo_jobs::stub, which runs only on the host; name the items".to_string(),
            on_the_host("framework/math-kalyx/src/lib.rs:6", "kosmo_jobs::run"),
        ]
    );
    // What only tests import is not on the device.
    let found = device_with(|files| {
        append(
            files,
            JOBS_LIB,
            "#[cfg(test)]\nuse stub::*;\n#[cfg(test)]\npub use stub::f as run;\n#[cfg(not(test))]\npub fn run() {}\n",
        );
        append(
            files,
            "framework/math-kalyx/src/lib.rs",
            "pub fn a() {\n    kosmo_jobs::run()\n}\n",
        );
    });
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn device_code_names_no_host_only_module() {
    let found = device_with(|files| {
        append(
            files,
            JOBS_LIB,
            &format!(
                "{HOST}pub use stub::{{f as run, g}};\nmod layer;\npub use stub::f;\nfn a(stub: u8) -> u8 {{ stub }}\n"
            ),
        );
        files.insert(
            "framework/jobs/src/layer.rs".to_string(),
            format!(
                "use crate::stub::f;\nuse super::stub;\n{HOST}use crate::stub::g;\nfn a() {{ crate::run() }}\nfn b() {{ self::stub::g() }}\nfn c(stub: u8) -> u8 {{ stub }}\n"
            ),
        );
        append(
            files,
            "framework/math-kalyx/src/lib.rs",
            "use kosmo_jobs as jobs;\nfn a() { jobs::stub::f() }\nfn b() { kosmo_jobs::g() }\nfn c() { kosmo_jobs::layer::a() }\n",
        );
        append(
            files,
            "desktop/shell/src/lib.rs",
            "use kosmo_sdk::kosmo_jobs::{self, stub::f};\nfn a() { kosmo_jobs::stub::g() }\n",
        );
    });
    assert_eq!(
        found,
        [
            on_the_host("desktop/shell/src/lib.rs:2", "kosmo_jobs::stub"),
            on_the_host("desktop/shell/src/lib.rs:3", "kosmo_jobs::stub"),
            on_the_host("framework/jobs/src/layer.rs:1", "kosmo_jobs::stub"),
            on_the_host("framework/jobs/src/layer.rs:2", "kosmo_jobs::stub"),
            on_the_host("framework/jobs/src/layer.rs:5", "kosmo_jobs::run"),
            on_the_host("framework/jobs/src/layer.rs:6", "kosmo_jobs::stub"),
            on_the_host("framework/jobs/src/lib.rs:7", "kosmo_jobs::stub"),
            on_the_host("framework/math-kalyx/src/lib.rs:3", "kosmo_jobs::stub"),
            on_the_host("framework/math-kalyx/src/lib.rs:4", "kosmo_jobs::g"),
        ]
    );
}

#[test]
fn the_table_of_std_is_read_and_its_rows_are_well_formed() {
    let found = device_with(|files| {
        files.remove(std_paths::TABLE);
    });
    assert_eq!(
        found,
        ["xtask/std-paths.toml: missing or not a UTF-8 regular file; the layout step reads it"]
    );
    let found = device_with(|files| append(files, std_paths::TABLE, "note = \"x\"\n"));
    assert_problems(&found, &["xtask/std-paths.toml:6: unknown field `note`"]);
    let found = device_with(|files| {
        append(files, UI_LIB, "use std::rc::Rc;\nuse std::cell::Cell;\n");
        for row in [
            row("std::cell::Cell", "\"kosmo-ui\", \"kosmo\", \"kosmo-none\""),
            row("std::rc::Rc::new", "\"kosmo-ui\""),
            row("std::rc::Rc", "\"kosmo-ui\""),
            row("std::rc::Rc", "\"kosmo-ui\", \"kosmo-ui\""),
            row("core::rc::Rc", ""),
        ] {
            append(files, std_paths::TABLE, &row);
        }
        edit(
            files,
            std_paths::TABLE,
            "purpose = \"maps in a fixed order\"\ndevice = \"the heap\"\n",
            "purpose = \"\"\ndevice = \" \"\n",
        );
    });
    let at = |line: usize, wrong: &str| format!("xtask/std-paths.toml:{line}: {wrong}");
    assert_eq!(
        found,
        [
            at(2, "std::collections::BTreeMap: device is empty"),
            at(2, "std::collections::BTreeMap: purpose is empty"),
            at(
                8,
                "std::cell::Cell comes after std::collections::BTreeMap; the paths are in ascending order"
            ),
            at(
                8,
                "std::cell::Cell: crates is not in ascending order without repeats"
            ),
            at(
                8,
                "std::cell::Cell: kosmo is host-only; the table lists what runs on the device"
            ),
            at(8, "std::cell::Cell: layout.toml has no crate kosmo-none"),
            at(14, "std::rc::Rc::new: list std::rc::Rc instead"),
            at(
                14,
                "std::rc::Rc::new: no crate of the row writes it in code that runs on the device; remove the row"
            ),
            at(
                20,
                "std::rc::Rc comes after std::rc::Rc::new; the paths are in ascending order"
            ),
            at(26, "std::rc::Rc is listed twice"),
            at(
                26,
                "std::rc::Rc: crates is not in ascending order without repeats"
            ),
            at(
                32,
                "core::rc::Rc comes after std::rc::Rc; the paths are in ascending order"
            ),
            at(32, "core::rc::Rc: crates is empty"),
            at(32, "core::rc::Rc: is not a path of std to an item"),
        ]
    );
}
